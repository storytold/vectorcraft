//! How far type can paint past the bounds of the objects that hold it ([`type_reach_within`]).

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, Shape, shapes};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
use vectorcraft_doc::{
    Appearance, CharStyle, Document, InlineArt, LineJoin, Node, NodeId, NodeKind, PerspectiveAttachment, RepeatKind, RepeatSpec, Symbol, TextKind,
    TextObject, TextRun,
};
use vectorcraft_text::test_fonts::wedge_type;

use crate::*;

/// Point type at `origin` with one wedge glyph that points right. With `mitered`, a black stroke
/// extends the tip.
pub(super) fn wedge(origin: Point, mitered: bool) -> Arc<Node> {
    let stroke = if mitered { Paint::solid(Color::BLACK) } else { Paint::None };
    let style = CharStyle { stroke, stroke_width: 8.0, stroke_miter_limit: 10.0, ..Default::default() };
    Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(wedge_type(origin, style).unwrap()))))
}

/// Area type with the glyph of [`wedge`] at (40, 100), which hangs 20 pt past the left of its area, and the boxes of
/// the area and of the glyph.
pub(super) fn hanging() -> (Node, Rect, Rect) {
    let mut text = (*wedge(Point::new(40.0, 100.0), false)).clone();
    let NodeKind::Text(t) = &mut text.kind else { panic!("expected type") };
    let glyphs = t.cached_bounds.unwrap();
    let area = Rect::new(glyphs.x0 + 20.0, glyphs.y0, glyphs.x1 + 20.0, glyphs.y1);
    t.kind = TextKind::Area { frame: shapes::rectangle(area) };
    let [area, glyphs] = [area, glyphs].map(|b| t.xf.transform_rect_bbox(b));
    (text, area, glyphs)
}

fn square() -> Arc<Node> {
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    Arc::new(Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), red))
}

fn clip_group(children: Vec<Arc<Node>>) -> Node {
    Node::new(NodeId(3), NodeKind::Group { children, clip: true })
}

/// `clip` marked as the clipping path of a clip group, on top of the art it clips.
fn clipping_on_top(clip: &Arc<Node>) -> Node {
    let mut clip = (**clip).clone();
    clip.set_clipping_path(true);
    clip_group(vec![square(), Arc::new(clip)])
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
pub(super) fn inline_graphic(d: &Document, symbol: &str) -> Arc<Node> {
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
            ("clipping type over its art", clipping_on_top(&text), 1.0),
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
    let (mut text, ..) = hanging();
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

/// An inline graphic of a symbol drawn at a quarter of its art's size keeps the weight of the art's
/// stroke, which then passes the room the graphic takes. The room for a letter that hangs past the
/// type area in the art starts past that stroke.
#[test]
fn a_letter_past_its_area_in_an_inline_graphic_counts_past_the_stroke_of_the_art() {
    let mut text = (*wedge(Point::new(40.0, 100.0), false)).clone();
    let NodeKind::Text(t) = &mut text.kind else { panic!("expected type") };
    // The area ends 40 pt short of the glyph's tip.
    let glyphs = t.cached_bounds.unwrap();
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(glyphs.x0, glyphs.y0, glyphs.x1 - 40.0, glyphs.y1)) };
    text.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 8.0).into();
    let mut d = Document::new(200.0, 200.0);
    d.symbols.push(Symbol { dynamic: false, name: "Wedge".into(), art: Arc::new(text) });
    // Symbol art is 20 pt wide and high at its own size.
    d.unknown.insert(vectorcraft_doc::SYMBOL_SIZES.into(), serde_json::json!({ "Wedge": [5.0, 5.0] }));
    let graphic = inline_graphic(&d, "Wedge");
    let symbols = d.symbol_boxes();
    let NodeKind::Text(t) = &graphic.kind else { panic!("expected type") };
    let stroke = symbols.inline_outset(t);
    assert!(stroke > 1.0, "the stroke passes the room of the graphic: {stroke}");
    // The visual bounds of the type hold the stroke, and the letter hangs a quarter of 40 pt past it.
    let reach = type_reach_within(&symbols, &graphic);
    assert!((9.5..10.5).contains(&reach), "{reach}");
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
    let on_top = Arc::new(clipping_on_top(&text));
    let nested = Node::group(NodeId(5), vec![square(), clipped.clone()]);
    let cases = [
        ("a group", Arc::new(Node::group(NodeId(5), vec![square(), text])), vec![1], true),
        ("the clipping path", clipping, vec![0], true),
        ("the clipping path over its art", on_top, vec![1], true),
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

/// 40 pt point type at (40, 100) with its layout bounds kept, their ink, and its one underline or
/// strikethrough bar, in text space.
fn barred(text: &str, style: CharStyle) -> (TextObject, Option<Rect>, Rect) {
    let db = vectorcraft_text::FontDb::global();
    let mut t = TextObject::point(Point::new(40.0, 100.0), text, CharStyle { size: 40.0, ..style });
    let (laid, ink) = vectorcraft_text::layout_and_ink(db, &t);
    let bars = vectorcraft_text::decorations(&laid, db, &t);
    assert_eq!(bars.len(), 1, "{text:?}");
    let span = laid.glyphs.iter().map(|g| g.advance).sum::<f64>();
    assert!((bars[0].1.bounding_box().width() - span).abs() < 1e-6);
    t.cached_bounds = Some(laid.bounds);
    (t, ink, bars[0].1.bounding_box())
}

/// The box of type's glyphs holds its underline and strikethrough bars, which follow a baseline
/// shift out of the layout bounds. With the ink kept it lays nothing out, and type without bars
/// keeps its layout bounds.
#[test]
fn the_box_of_types_glyphs_holds_its_bars() {
    let d = Document::new(200.0, 200.0);
    let symbols = d.symbol_boxes();
    let lowered = CharStyle { underline: true, baseline_shift: -80.0, ..Default::default() };
    let raised = CharStyle { strikethrough: true, baseline_shift: 80.0, ..Default::default() };
    let cases = [
        ("a lowered underline", "nnn", lowered.clone(), true),
        ("a lowered underline of scaled letters", "nnn", CharStyle { h_scale: 50.0, v_scale: 200.0, ..lowered.clone() }, true),
        ("a raised strikethrough", ".", raised, true),
        ("a lowered underline of turned letters", "nnn", CharStyle { rotation: 20.0, ..lowered }, false),
        ("an underline of trailing spaces", "n   ", CharStyle { underline: true, ..Default::default() }, false),
    ];
    for (what, text, style, outside) in cases {
        let (mut t, ink, bar) = barred(text, style);
        let bounds = t.cached_bounds.unwrap();
        if outside {
            assert!(!bounds.contains_rect(bar), "{what}: {bar:?} is outside the layout bounds {bounds:?}");
        }
        let drawn = t.xf.transform_rect_bbox(bar);
        for cached in [None, Some((bounds, ink))] {
            t.cached_ink = cached;
            let before = vectorcraft_text::test_fonts::layouts_on_this_thread();
            let b = glyphs_box(&symbols, &t, 0.0).unwrap();
            let layouts = vectorcraft_text::test_fonts::layouts_on_this_thread() - before;
            assert!(b.inflate(1e-6, 1e-6).contains_rect(drawn), "{what}, {cached:?}: {b:?} holds {drawn:?}");
            assert!(cached.is_none() || layouts == 0, "{what}: {layouts} layouts with the ink kept");
        }
        // The same letters without the bar.
        t.runs[0].style.underline = false;
        t.runs[0].style.strikethrough = false;
        t.cached_ink = None;
        let before = vectorcraft_text::test_fonts::layouts_on_this_thread();
        assert_eq!(glyphs_box(&symbols, &t, 0.0), Some(t.xf.transform_rect_bbox(bounds)), "{what}, without the bar");
        assert_eq!(vectorcraft_text::test_fonts::layouts_on_this_thread(), before, "{what}: type without bars is not laid out");
    }
}

/// An underline below its type's layout bounds counts in the type, in a group and in an instance
/// that scales it.
#[test]
fn the_reach_of_type_holds_an_underline_below_its_lines() {
    let (t, _, bar) = barred("nnn", CharStyle { underline: true, baseline_shift: -80.0, ..Default::default() });
    let drawn = t.xf.transform_rect_bbox(bar);
    let text = Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(t))));
    let mut d = Document::new(400.0, 400.0);
    d.symbols.push(Symbol { dynamic: false, name: "Type".into(), art: text.clone() });
    let twice = Affine::scale(2.0);
    let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Type".into(), xf: twice });
    let symbols = d.symbol_boxes();
    let cases = [
        ("type", (*text).clone(), drawn),
        ("a group", Node::group(NodeId(5), vec![text]), drawn),
        ("a symbol instance", instance, twice.transform_rect_bbox(drawn)),
    ];
    for (what, n, drawn) in cases {
        let visual = n.visual_bounds_with(&symbols).unwrap();
        assert!(visual.y1 < drawn.y0, "{what}: the bar {drawn:?} is below {visual:?}");
        let reach = type_reach_within(&symbols, &n);
        assert!(visual.y1 + reach > drawn.y1 - 1e-6, "{what}: {reach} pt past {visual:?} holds {drawn:?}");
    }
}

/// Type clips by its glyphs without their bars, so an underline below its lines counts for a clip
/// group only when a stroke of its characters or of the type paints the bar over the clipped art. The
/// type in a clipping group, repeat, blend or intertwined object paints nothing.
#[test]
fn a_clipping_types_underline_counts_only_where_a_stroke_paints_it() {
    let black = || Paint::solid(Color::BLACK);
    let shifted =
        |stroke| CharStyle { underline: true, baseline_shift: -80.0, stroke, stroke_width: 1.0, stroke_miter_limit: 1.0, ..Default::default() };
    let node = |t: TextObject| Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
    let plain = node(barred("nnn", shifted(Paint::None)).0);
    let characters = node(barred("nnn", shifted(black())).0);
    let mut own = plain.clone();
    own.appearance = Appearance::basic(Paint::None, black(), 1.0).into();
    // Only the characters without the underline have a stroke.
    let mut beside = barred("nnn", shifted(Paint::None)).0;
    let mut run = beside.runs[0].clone();
    (run.style.underline, run.style.baseline_shift, run.style.stroke) = (false, 0.0, black());
    beside.runs.push(run);
    beside.cached_bounds = None;
    let (laid, ink) = vectorcraft_text::layout_and_ink(vectorcraft_text::FontDb::global(), &beside);
    (beside.cached_bounds, beside.cached_ink) = (Some(laid.bounds), Some((laid.bounds, ink)));
    let grouped = Node::group(NodeId(5), vec![Arc::new(characters.clone())]);
    let shared = Arc::new(plain.clone());
    let repeat = Node::new(NodeId(6), NodeKind::Repeat(RepeatSpec::grid(vec![shared.clone()], 10.0, 10.0)));
    let blend = Node::new(NodeId(7), NodeKind::Blend { children: vec![shared.clone(), shared.clone()], spec: Box::default() });
    let intertwined = Node::new(NodeId(8), NodeKind::Intertwine { children: vec![shared.clone(), shared] });
    let cases = [
        ("no stroke", plain, false),
        ("stroked characters", characters, true),
        ("a stroke of the type's own", own, true),
        ("stroked characters beside the underline", node(beside), false),
        ("a group of stroked type", grouped, false),
        ("a repeat of type", repeat, false),
        ("a blend of type", blend, false),
        ("intertwined type", intertwined, false),
    ];
    for (which, clip, counts) in cases {
        let text = Arc::new(clip);
        let mut d = Document::new(400.0, 400.0);
        let group = clip_group(vec![text.clone(), square()]);
        d.symbols.push(Symbol { dynamic: false, name: "Clipped".into(), art: Arc::new(group.clone()) });
        let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Clipped".into(), xf: Affine::IDENTITY });
        let symbols = d.symbol_boxes();
        assert!(type_reach_within(&symbols, &text) > 2.0, "{which}: the art on its own draws its bar more than 2 pt below the letters");
        for (what, n) in [("a clip group", group), ("a symbol instance", instance)] {
            let reach = type_reach_within(&symbols, &n);
            // The strokes reach half a point.
            assert!(if counts { reach > 2.0 } else { reach < 1.0 }, "{what} by {which}: {reach}");
        }
    }
}

/// An envelope bends clipping type as its glyphs without their bars, so the unpainted underline of
/// the clipping path in it does not count, in a symbol instance either, as outside an envelope. An
/// envelope that is the clipping path keeps its bars, as the box of its contents places its shape.
#[test]
fn an_unpainted_underline_of_clipping_type_does_not_count_in_an_envelope() {
    let style = CharStyle { underline: true, baseline_shift: -80.0, ..Default::default() };
    let text = Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(barred("nnn", style).0))));
    let envelope = |content: Arc<Node>| {
        Node::new(
            NodeId(9),
            NodeKind::Envelope {
                content: vec![content],
                kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                frame: Box::new(Affine::IDENTITY),
                options: EnvelopeOptions::default(),
                fidelity: 50.0,
                editing: false,
            },
        )
    };
    let mut d = Document::new(400.0, 400.0);
    let group = clip_group(vec![text.clone(), square()]);
    d.symbols.push(Symbol { dynamic: false, name: "Clipped".into(), art: Arc::new(group.clone()) });
    let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Clipped".into(), xf: Affine::IDENTITY });
    let symbols = d.symbol_boxes();
    let alone = type_reach_within(&symbols, &envelope(text.clone()));
    assert!(alone > 2.0, "type that clips nothing draws its bar in an envelope: {alone}");
    for (what, n) in [("a clip group", group), ("a symbol instance", instance)] {
        let flat = type_reach_within(&symbols, &n);
        assert!(flat < 1.0, "{what}: {flat}");
        let bent = type_reach_within(&symbols, &envelope(Arc::new(n)));
        assert!(bent < 1.0, "{what} in an envelope: {bent}");
    }
    let bent = envelope(text);
    let repeat = Node::new(NodeId(6), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(bent.clone())], 10.0, 10.0)));
    for (what, clip) in [("an envelope", bent), ("a repeat of an envelope", repeat)] {
        assert!(matches!(clipping_type(&clip), std::borrow::Cow::Borrowed(_)), "{what} keeps its bars");
    }
}

/// The strokes of the type in a clipping group, and of that in a compound shape, are not painted, so
/// they do not count in a repeat or an envelope either, nor in a blend of such clip groups. They count
/// where they can be drawn: in a blend of compound shapes, whose steps can be past the limit of a live
/// Pathfinder, around type in a compound shape that a Repeater can stretch, in a clip group whose region
/// a compound shape joins to its area, and in a compound shape with too many members to make its area
/// of, whose members draw as they are, also when an envelope makes the shapes of a path's stroke.
#[test]
fn type_strokes_that_a_clip_or_a_compound_shape_leaves_out_do_not_count_in_live_objects() {
    let compound = |members: Vec<Arc<Node>>| {
        let mut n = Node::group(NodeId(5), members);
        n.extras_mut().compound_shape = true;
        n.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        Arc::new(n)
    };
    let text = wedge(Point::new(40.0, 100.0), true);
    let clipped = Arc::new(clip_group(vec![Arc::new(Node::group(NodeId(5), vec![text.clone()])), square()]));
    let shape = compound(vec![text.clone(), square()]);
    let frame = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
    let framed = compound(vec![text.clone(), Arc::new(frame)]);
    // The area of a shape can take in the strokes of type in the clip group it holds.
    let joined = compound(vec![clipped.clone(), square()]);
    // Each pair of 200 members counts toward the limit.
    let many = compound(std::iter::once(text).chain((0..199).map(|_| square())).collect());
    let node = |kind| Node::new(NodeId(9), kind);
    let blend = |c: &Arc<Node>| node(NodeKind::Blend { children: vec![c.clone(), c.clone()], spec: Box::default() });
    let repeat = |c: &Arc<Node>| node(NodeKind::Repeat(RepeatSpec::grid(vec![c.clone()], 10.0, 10.0)));
    let repeater = |c: &Arc<Node>| {
        let boundary = Node::path(NodeId(6), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::default_art());
        let mut spec = RepeatSpec::repeater(vec![c.clone()], Arc::new(boundary));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.clipped = false;
        node(NodeKind::Repeat(spec))
    };
    let envelope = |c: &Arc<Node>| {
        node(NodeKind::Envelope {
            content: vec![c.clone()],
            kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
            frame: Box::new(Affine::IDENTITY),
            options: EnvelopeOptions::default(),
            fidelity: 50.0,
            editing: false,
        })
    };
    let d = Document::new(400.0, 400.0);
    let symbols = d.symbol_boxes();
    let unpainted = [
        ("the clip group", (*clipped).clone()),
        ("a blend of the clip group", blend(&clipped)),
        ("a repeat of the clip group", repeat(&clipped)),
        ("an envelope of the clip group", envelope(&clipped)),
        ("the compound shape", (*shape).clone()),
        ("a repeat of the compound shape", repeat(&shape)),
        ("an envelope of the compound shape", envelope(&shape)),
        ("a repeat of the compound shape with a stroked path", repeat(&framed)),
    ];
    for (what, n) in unpainted {
        assert_eq!(type_reach_within(&symbols, &n), 0.0, "{what}");
    }
    let painted = [
        ("a blend of the compound shape", blend(&shape)),
        ("a Repeater of the compound shape", repeater(&shape)),
        ("an envelope of the compound shape with a stroked path", envelope(&framed)),
        ("a compound shape of the clip group", (*joined).clone()),
        ("a repeat of a compound shape of the clip group", repeat(&joined)),
        ("a blend of compound shapes of the clip group", blend(&joined)),
        ("the compound shape of many members", (*many).clone()),
        ("a repeat of the compound shape of many members", repeat(&many)),
        ("an envelope of the compound shape of many members", envelope(&many)),
    ];
    for (what, n) in painted {
        let reach = type_reach_within(&symbols, &n);
        assert!(reach > 20.0, "{what}: {reach}");
    }
}

/// A symbol instance beside type in a clipping group adds nothing to the region, but its box stays, as
/// an envelope and a repeat place the type by the box of all they hold.
#[test]
fn an_instance_beside_clipping_type_keeps_its_box_and_shows_no_art() {
    let xf = Affine::translate((300.0, 0.0));
    let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Wedge".into(), xf });
    let clip = Node::group(NodeId(5), vec![wedge(Point::new(40.0, 100.0), true), Arc::new(instance)]);
    let kept = clipping_type(&clip);
    assert_eq!(kept.geometric_bounds(), clip.geometric_bounds());
    assert!(kept.geometric_bounds().unwrap().x1 > 300.0, "the instance is right of the type");
    let shown = kept.children().unwrap().iter().filter(|c| c.visible).count();
    assert_eq!(shown, 1, "the type alone");

    // The strokes of the type in the symbol's art, which the clip leaves out, do not count.
    let mut d = Document::new(400.0, 400.0);
    d.symbols.push(Symbol { dynamic: false, name: "Wedge".into(), art: wedge(Point::new(0.0, 0.0), true) });
    let instance = |id: u64| Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Wedge".into(), xf }));
    let clipped = clip_group(vec![Arc::new(Node::group(NodeId(5), vec![instance(4)])), square()]);
    let symbols = d.symbol_boxes();
    assert!(type_reach_within(&symbols, &instance(6)) > 20.0, "the instance itself");
    assert_eq!(type_reach_within(&symbols, &clipped), 0.0);
    let repeat = NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(clipped)], 10.0, 10.0));
    assert_eq!(type_reach_within(&symbols, &Node::new(NodeId(9), repeat)), 0.0);

    // The steps between hidden keys of a blend are drawn.
    let mut hidden = (*instance(7)).clone();
    hidden.visible = false;
    let key = Arc::new(hidden);
    let blend = NodeKind::Blend { children: vec![key.clone(), key], spec: Box::default() };
    let reach = type_reach_within(&symbols, &Node::new(NodeId(9), blend));
    assert!(reach > 20.0, "a blend of hidden instances: {reach}");
}

/// A step between instances of two symbols shows the art of the nearer key at a size between the keys,
/// so its spikes pass those of both keys. A blend that clips paints none of them.
#[test]
fn a_blend_of_symbol_instances_holds_the_spikes_of_the_steps_that_grow() {
    let mut d = Document::new(400.0, 400.0);
    d.symbols.push(Symbol { dynamic: false, name: "Wedge".into(), art: wedge(Point::new(0.0, 0.0), true) });
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: square() });
    let instance = |symbol: &str, scale: f64| {
        let xf = Affine::scale(scale);
        Arc::new(Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: symbol.into(), xf }))
    };
    let blend = |a: &Arc<Node>, b: &Arc<Node>| {
        let children = vec![a.clone(), b.clone()];
        Arc::new(Node::new(NodeId(9), NodeKind::Blend { children, spec: Box::default() }))
    };
    let (small, large) = (instance("Wedge", 1.0), instance("Square", 3.0));
    let symbols = d.symbol_boxes();
    let own = type_reach_within(&symbols, &small);
    let step = type_reach_within(&symbols, &vectorcraft_doc::blend::lerp_node(&small, &large, 0.4));
    assert!(step > 1.7 * own && own > 20.0, "a step reaches {step}, the key {own}");
    let grouped = |n: &Arc<Node>| Arc::new(Node::group(NodeId(5), vec![n.clone()]));
    for (what, n) in [("instances", blend(&small, &large)), ("groups of instances", blend(&grouped(&small), &grouped(&large)))] {
        let reach = type_reach_within(&symbols, &n);
        assert!(reach >= step, "a blend of {what}: {reach}, a step {step}");
        assert_eq!(type_reach_within(&symbols, &clip_group(vec![n, square()])), 0.0, "clipping by a blend of {what}");
    }
    // Measured first in a blend, the type strokes in a compound shape still count in an instance, which
    // can stretch them.
    let mut shape = Node::group(NodeId(5), vec![wedge(Point::new(0.0, 0.0), true), square()]);
    shape.extras_mut().compound_shape = true;
    shape.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    let mut united = Document::new(400.0, 400.0);
    united.symbols.push(Symbol { dynamic: false, name: "Shape".into(), art: Arc::new(shape) });
    let boxes = united.symbol_boxes();
    let key = instance("Shape", 2.0);
    assert!(type_reach_within(&boxes, &blend(&key, &key)) > 20.0, "a blend of instances of a compound shape");
    assert!(type_reach_within(&boxes, &key) > 20.0, "an instance of the compound shape after the blend");
    // One that only moves the shape needs the room of the shape itself.
    let shape = type_reach_within(&boxes, &united.symbols[0].art);
    assert_eq!(type_reach_within(&boxes, &instance("Shape", 1.0)), shape, "an instance that only moves the compound shape");

    // Keys of one size have steps of that size, which need no more room than the keys.
    let even = type_reach_within(&symbols, &blend(&small, &instance("Square", 1.0)));
    assert!((even - own).abs() < 1e-6, "{even} for keys of one size, {own} for the key");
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

/// Type in the enlarged copies of a symbol instance reaches as many times as far as the 9-slice
/// guides of the symbol stretch it there, which is more than the copies are enlarged.
#[test]
fn a_repeater_counts_the_reach_of_type_that_guides_stretch_in_its_copies() {
    let mut d = Document::new(400.0, 400.0);
    d.symbols.push(Symbol { dynamic: false, name: "Wedge".into(), art: wedge(Point::new(40.0, 100.0), true) });
    let instance = Arc::new(Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Wedge".into(), xf: Affine::IDENTITY }));
    let mut spec = RepeatSpec::repeater(vec![instance], square());
    let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    (grid.clipped, grid.content) = (false, 300.0);
    let repeat = Node::new(NodeId(6), NodeKind::Repeat(spec));
    let plain = type_reach_within(&d.symbol_boxes(), &repeat);
    d.set_symbol_nine_slice("Wedge", Some(Default::default()));
    let symbols = d.symbol_boxes();
    let stretch = symbols.placed_stretch("Wedge", Affine::scale(3.0));
    assert!(plain > 0.0 && stretch > 3.5, "setup: {plain} {stretch}");
    let guided = type_reach_within(&symbols, &repeat);
    assert!((guided - plain * stretch / 3.0).abs() < 1e-6 * guided, "{guided} is {stretch} / 3 times {plain}");
}
