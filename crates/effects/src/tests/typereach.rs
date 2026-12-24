//! How far type can paint past the bounds of the objects that hold it ([`type_reach_within`]).

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{
    Appearance, CharStyle, Document, InlineArt, LineJoin, Node, NodeId, NodeKind, PerspectiveAttachment, RepeatKind, RepeatSpec, Symbol, TextKind,
    TextObject, TextRun,
};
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

/// Unstroked type that shows the symbol named `symbol` as an inline graphic at its natural size.
fn inline_graphic(d: &Document, symbol: &str) -> Arc<Node> {
    let size = d.inline_art_bounds(symbol).unwrap().height();
    let mut t = TextObject::point(Point::new(40.0, 100.0), "", CharStyle::default());
    t.runs = vec![TextRun::inline(InlineArt::new(symbol), CharStyle { size, ..Default::default() })];
    assert!(d.resolve_text_inline(&mut t));
    t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds);
    Arc::new(Node::new(NodeId(7), NodeKind::Text(Box::new(t))))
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
        let graphic = inline_graphic(&d, "Wedge");
        d.symbols.push(Symbol { dynamic: false, name: "Label".into(), art: graphic.clone() });
        let label = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Label".into(), xf: Affine::scale(2.0) });
        // The other key shows the graphic at the same size, by a font five times as large. The step
        // halfway takes the mean font size, three times the first key's, and can take its scale.
        let mut far = (*graphic).clone();
        let NodeKind::Text(t) = &mut far.kind else { panic!("expected type") };
        t.xf = Affine::translate((0.0, 200.0)) * t.xf;
        t.runs[0].style.size *= 5.0;
        t.runs[0].inline.as_mut().unwrap().scale = 0.2;
        t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds);
        let blend = NodeKind::Blend { children: vec![graphic.clone(), Arc::new(far)], spec: Default::default() };
        let objects = [
            ("inline graphic", (*graphic).clone(), 1.0),
            ("inline graphic in an inline graphic", (*inline_graphic(&d, "Label")).clone(), 1.0),
            ("symbol with an inline graphic at twice its size", label, 2.0),
            ("blend of inline graphics", Node::new(NodeId(8), blend), 3.0),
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

/// A clip group in a symbol, a repeat or a blend counts only the type it clips by, as one on its own
/// does.
#[test]
fn a_clip_group_in_other_art_counts_only_the_type_it_clips_by() {
    let text = wedge(Point::new(40.0, 100.0), true);
    for (by_type, members) in [(true, vec![text.clone(), square()]), (false, vec![square(), text.clone()])] {
        let mut d = Document::new(200.0, 200.0);
        let group = Arc::new(clip_group(members));
        d.symbols.push(Symbol { dynamic: false, name: "Clipped".into(), art: group.clone() });
        let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Clipped".into(), xf: Affine::IDENTITY });
        let repeat = Node::new(NodeId(6), NodeKind::Repeat(RepeatSpec::grid(vec![group.clone()], 10.0, 10.0)));
        let blend = Node::new(NodeId(7), NodeKind::Blend { children: vec![group.clone(), group], spec: Box::default() });
        for (what, n) in [("symbol", &instance), ("repeat", &repeat), ("blend", &blend)] {
            let reach = type_reach_within(&d.symbol_boxes(), n);
            assert_eq!(reach > 0.0, by_type, "{what}: {reach}");
        }
    }
}

/// An export counts only the type that a clip group in an inline graphic clips by. The canvas counts
/// its members too, as Outline view draws them past the clip.
#[test]
fn a_clip_group_in_an_inline_graphic_counts_its_members_on_the_canvas_only() {
    let text = wedge(Point::new(40.0, 100.0), true);
    let page = Arc::new(Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::default_art()));
    for (by_type, members) in [(true, vec![text.clone(), page.clone()]), (false, vec![page.clone(), text.clone()])] {
        let mut d = Document::new(200.0, 200.0);
        d.symbols.push(Symbol { dynamic: false, name: "Clipped".into(), art: Arc::new(clip_group(members)) });
        let graphic = inline_graphic(&d, "Clipped");
        let symbols = d.symbol_boxes();
        let reach = placed_type_reach(&symbols, &graphic, |_, _| None);
        assert!(reach > 0.0, "canvas, clipped by type: {by_type}");
        let reach = type_reach_within(&symbols, &graphic);
        assert_eq!(reach > 0.0, by_type, "export: {reach}");
    }
}

/// A symbol instance that gives type in the symbol's art a character stroke counts its spikes only
/// where the type is not inside a clip: the clipping path of a clip group counts, and the art it
/// clips does not. Every one counts for Outline view, which draws past the clip.
#[test]
fn type_that_an_instance_strokes_counts_only_outside_a_clip() {
    use vectorcraft_doc::symbol_overrides::SymbolOverride;
    let text = wedge(Point::new(40.0, 100.0), false);
    let clipped = Arc::new(clip_group(vec![square(), text.clone()]));
    let clipping = Arc::new(clip_group(vec![text.clone(), square()]));
    let nested = Node::group(NodeId(5), vec![square(), clipped.clone()]);
    let cases = [
        ("a group", Arc::new(Node::group(NodeId(5), vec![square(), text])), vec![1], true),
        ("the clipping path", clipping, vec![0], true),
        ("clipped art", clipped, vec![1], false),
        ("clipped art in a group", Arc::new(nested), vec![1, 1], false),
    ];
    for (what, art, path, counts) in cases {
        let mut d = Document::new(200.0, 200.0);
        d.symbols.push(Symbol { dynamic: true, name: "Wedge".into(), art });
        let mut n = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Wedge".into(), xf: Affine::IDENTITY });
        let symbols = d.symbol_boxes();
        assert_eq!(type_reach_within(&symbols, &n), 0.0, "{what}, without the stroke");
        n.extras_mut().symbol_overrides = vec![SymbolOverride { path, stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
        let reach = type_reach_within(&symbols, &n);
        assert_eq!(reach > 0.0, counts, "{what}: {reach}");
        let outline = placed_type_reach(&symbols, &n, |_, _| None);
        assert!(outline > 0.0, "{what}, in outline: {outline}");
    }
}

/// The perspective of a symbol instance enlarges what hangs past a type area in it, so the room for
/// it grows too. One that makes the art smaller leaves the room, as strokes keep their weight.
#[test]
fn the_reach_of_type_in_a_symbol_follows_the_perspective_of_its_instance() {
    let mut text = (*wedge(Point::new(40.0, 100.0), false)).clone();
    let NodeKind::Text(t) = &mut text.kind else { panic!("expected type") };
    // The area ends 40 pt short of the glyph's tip.
    let glyphs = t.cached_bounds.unwrap();
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(glyphs.x0, glyphs.y0, glyphs.x1 - 40.0, glyphs.y1)) };
    let mut d = Document::new(200.0, 200.0);
    d.symbols.push(Symbol { dynamic: false, name: "Wedge".into(), art: Arc::new(text) });
    let mut n = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Wedge".into(), xf: Affine::IDENTITY });
    let symbols = d.symbol_boxes();
    let flat = type_reach_within(&symbols, &n);
    assert!((39.0..41.0).contains(&flat), "{flat}");
    for (scale, least) in [(3.0, 2.8 * flat), (0.25, flat)] {
        let mut attachment = PerspectiveAttachment::new("left", 0.0);
        // Less toward the right.
        attachment.projection = Some([scale, 0.0, 0.0, 0.0, scale, 0.0, 0.0001, 0.0, 1.0]);
        n.extras_mut().perspective = Some(Box::new(attachment));
        assert!(n.projection().is_some());
        let reach = type_reach_within(&symbols, &n);
        assert!(reach >= least, "{scale} times: {reach}, not {least}");
    }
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
