//! How far type can paint past the bounds of the objects that hold it ([`type_reach_within`]).

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, CharStyle, Document, LineJoin, Node, NodeId, NodeKind, RepeatKind, RepeatSpec, Symbol, TextKind};
use vectorcraft_text::test_fonts::wedge_type;

use crate::*;

fn wedge(origin: Point, mitered: bool) -> Arc<Node> {
    let stroke = if mitered { Paint::solid(Color::BLACK) } else { Paint::None };
    let style = CharStyle { stroke, stroke_width: 8.0, stroke_miter_limit: 10.0, ..Default::default() };
    Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(wedge_type(origin, style).unwrap()))))
}

fn square() -> Arc<Node> {
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    Arc::new(Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), red))
}

fn clip_group(children: Vec<Arc<Node>>) -> Node {
    Node::new(NodeId(3), NodeKind::Group { children, clip: true })
}

/// A wide stroke of the type's own holds the spikes at the symbol's size, but not in an instance
/// that scales the characters' strokes and keeps that stroke's weight.
#[test]
fn a_scaled_symbol_holds_the_spikes_its_types_own_stroke_covers_at_its_size() {
    for (area, mitered, width) in [(false, true, 100.0), (true, true, 100.0), (true, false, 100.0), (true, false, 0.0)] {
        let mut d = Document::new(200.0, 200.0);
        let mut text = (*wedge(Point::new(40.0, 100.0), mitered)).clone();
        if area {
            let NodeKind::Text(t) = &mut text.kind else { panic!("expected type") };
            // The area frame matches the cached glyph layout bounds.
            t.kind = TextKind::Area { frame: shapes::rectangle(t.cached_bounds.unwrap()) };
            t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), width)));
        } else {
            text.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), width).into();
        }
        assert_eq!(type_reach_within(&d.symbol_boxes(), &text), 0.0, "the glyphs and their strokes stay inside the visual bounds");
        d.symbols.push(Symbol { dynamic: false, name: "Wedge".into(), art: Arc::new(text) });
        let quadruple = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Wedge".into(), xf: Affine::scale(4.0) });
        // The character stroke's reach includes the spike 28.3 pt past the tip and scales by four.
        let reach = type_reach_within(&d.symbol_boxes(), &quadruple);
        if mitered {
            assert!(reach > 113.2, "area={area}: {reach}");
        } else {
            assert_eq!(reach, 0.0, "area={area}, width={width}");
        }
    }
}

/// Each object that shows the type's spike counts it, and a clip group counts only the type it
/// clips by. Type without strokes stays in its box.
#[test]
fn the_reach_of_type_holds_its_miter_spikes_in_every_object() {
    for mitered in [true, false] {
        let mut d = Document::new(200.0, 200.0);
        let text = wedge(Point::new(40.0, 100.0), mitered);
        d.symbols.push(Symbol { dynamic: false, name: "Wedge".into(), art: text.clone() });
        let instance = |xf| Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Wedge".into(), xf });
        let double = instance(Affine::scale(2.0));
        let objects = [
            ("type", (*text).clone(), 1.0),
            ("group", Node::group(NodeId(5), vec![square(), text.clone()]), 1.0),
            ("symbol", instance(Affine::IDENTITY), 1.0),
            ("symbol at twice its size", double.clone(), 2.0),
            ("symbol in a group", Node::group(NodeId(5), vec![Arc::new(double)]), 2.0),
            ("repeat", Node::new(NodeId(6), NodeKind::Repeat(RepeatSpec::radial(vec![text.clone()], 4, Some(40.0)))), 1.0),
            ("clipping type", clip_group(vec![text.clone(), square()]), 1.0),
        ];
        let symbols = d.symbol_boxes();
        // The spike's point is 28 pt past the tip, and the box of the type ends 4 pt past it.
        for (what, n, scale) in &objects {
            let reach = type_reach_within(&symbols, n);
            assert_eq!(reach >= 24.0 * scale, mitered, "{what}: {reach}");
            assert!(mitered || reach == 0.0, "{what}: {reach}");
        }
        assert_eq!(type_reach_within(&symbols, &clip_group(vec![square(), text.clone()])), 0.0, "clipped type stays in the clip");
    }
}

/// Type that hangs 20 pt past the left of its area and has a 1 pt stroke of its own reaches as far
/// past the box of a symbol instance that only moves it, and of a nested one, as past its own: the
/// instance's box holds the stroke's reach already. An instance that turns the art leaves more room.
#[test]
fn an_instance_that_only_moves_type_leaves_the_room_the_type_needs() {
    let mut d = Document::new(200.0, 200.0);
    let mut text = (*wedge(Point::new(40.0, 100.0), false)).clone();
    let NodeKind::Text(t) = &mut text.kind else { panic!("expected type") };
    let glyphs = t.cached_bounds.unwrap();
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(glyphs.x0 + 20.0, glyphs.y0, glyphs.x1 + 20.0, glyphs.y1)) };
    text.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
    let instance = |symbol: &str, xf| Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: symbol.into(), xf });
    d.symbols.push(Symbol { dynamic: false, name: "Type".into(), art: Arc::new(text.clone()) });
    d.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(instance("Type", Affine::translate((5.0, 0.0)))) });
    let symbols = d.symbol_boxes();
    let alone = type_reach_within(&symbols, &text);
    assert!((alone - 20.0).abs() < 1e-6, "{alone}");
    for name in ["Type", "Outer"] {
        let moved = type_reach_within(&symbols, &instance(name, Affine::translate((30.0, 0.0))));
        assert!((moved - alone).abs() < 1e-6, "{name}: {moved}");
        let turned = type_reach_within(&symbols, &instance(name, Affine::rotate(0.5)));
        assert!(turned > alone, "{name}, turned: {turned}");
    }
}

/// An instance that keeps its art's size and scales its strokes to a tenth counts the spike of the
/// character stroke, which the type's own stroke holds only at its full weight.
#[test]
fn an_instance_that_scales_its_arts_strokes_counts_the_spikes_they_held() {
    let mut d = Document::new(200.0, 200.0);
    let mut text = (*wedge(Point::new(40.0, 100.0), true)).clone();
    text.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 100.0).into();
    d.symbols.push(Symbol { dynamic: false, name: "Wedge".into(), art: Arc::new(text) });
    let mut instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Wedge".into(), xf: Affine::IDENTITY });
    assert_eq!(type_reach_within(&d.symbol_boxes(), &instance), 0.0, "the type's own stroke holds the spike");
    instance.extras_mut().art_stroke_scale = Some(0.1);
    // The spike's point is 28 pt past the tip.
    let reach = type_reach_within(&d.symbol_boxes(), &instance);
    assert!(reach >= 28.0, "{reach}");
}

/// A Repeater counts character strokes that fit the source's visual bounds because its copies
/// scale the strokes while its visual bounds keep the source margin.
#[test]
fn a_repeater_counts_the_reach_of_its_scaled_character_strokes() {
    for stroked in [true, false] {
        let mut d = Document::new(400.0, 400.0);
        let stroke = if stroked { Paint::solid(Color::BLACK) } else { Paint::None };
        let style = CharStyle { stroke, stroke_width: 8.0, stroke_join: LineJoin::Round, ..Default::default() };
        let text = Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(wedge_type(Point::new(40.0, 100.0), style).unwrap()))));
        d.symbols.push(Symbol { dynamic: false, name: "Wedge".into(), art: text.clone() });
        let instance = Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Wedge".into(), xf: Affine::IDENTITY }));
        let boundary = Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::default_art()));
        let symbols = d.symbol_boxes();
        let projected: ProjectedBounds = |_, _| None;
        assert_eq!(placed_type_reach(&symbols, &text, projected), 0.0);
        // The ordinary instance measurement populates the cache before the Repeater measures it.
        assert_eq!(placed_type_reach(&symbols, &instance, projected), 0.0);
        for (name, source) in [("type", text), ("symbol", instance.clone())] {
            let mut spec = RepeatSpec::repeater(vec![source], boundary.clone());
            let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
            grid.clipped = false;
            grid.content = 300.0;
            let repeat = Node::new(NodeId(6), NodeKind::Repeat(spec));
            let reach = placed_type_reach(&symbols, &repeat, projected);
            if stroked {
                assert!(reach > 0.0, "{name}: {reach}");
            } else {
                assert_eq!(reach, 0.0, "{name}");
            }
        }
        assert_eq!(placed_type_reach(&symbols, &instance, projected), 0.0);
    }
}
