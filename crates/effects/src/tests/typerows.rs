//! The boxes that the raster effects on type's own fills and strokes start from ([`TypeRows`]), and the type
//! that baking keeps beside the geometry effects on them.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{
    Appearance, AppearanceItem, CharStyle, Document, Effect, FillLayer, LineCap, LineJoin, Node, NodeId, NodeKind, StrokeLayer, Symbol,
    SymbolOverride, TextKind, TextObject,
};

use crate::*;

/// Area type of `text` with 8 pt character strokes in a 300 pt frame, laid out, and the box of its
/// letters.
fn framed(text: &str) -> (Node, Rect) {
    let style = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 8.0, ..Default::default() };
    let mut t = TextObject::point(Point::ZERO, text, style);
    t.xf = Affine::IDENTITY;
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(20.0, 20.0, 320.0, 320.0)) };
    let (layout, ink) = vectorcraft_text::layout_and_ink(vectorcraft_text::FontDb::global(), &t);
    t.cached_bounds = Some(layout.bounds);
    t.cached_ink = Some((layout.bounds, ink));
    (Node::new(NodeId(1), NodeKind::Text(Box::new(t))), layout.bounds)
}

/// A black stroke with round caps and joins, which reaches as far on every side.
fn round_stroke(width: f64) -> StrokeLayer {
    let mut s = StrokeLayer::new(Paint::solid(Color::BLACK), width);
    (s.cap, s.join) = (LineCap::Round, LineJoin::Round);
    s
}

#[test]
fn a_fill_and_a_stroke_of_type_are_measured_from_the_letters_and_a_brushed_stroke_by_the_art() {
    let doc = Document::new(400.0, 400.0);
    let symbols = doc.symbol_boxes();
    let art = Rect::new(0.0, 0.0, 340.0, 340.0);
    let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)));
    let (mut n, letters) = framed("HI");
    let brushed = StrokeLayer { brush: Some("Bar".into()), ..round_stroke(6.0) };
    n.appearance.items = vec![fill, AppearanceItem::Stroke(round_stroke(6.0)), AppearanceItem::Stroke(brushed)];
    let rows = TypeRows::of(&symbols, &n).expect("the type is not reshaped");
    let painted: Vec<_> = n.appearance.items.iter().map(|i| rows.painted(i, art)).collect();
    assert_eq!(painted, [Some(letters), Some(letters.inflate(3.0, 3.0)), Some(art)], "a fill, a stroke, a brushed stroke");
}

/// The fills of type whose layout draws nothing give an effect nothing to start from.
#[test]
fn the_fills_of_blanks_have_no_box() {
    let doc = Document::new(400.0, 400.0);
    let symbols = doc.symbol_boxes();
    let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)));
    let boxes = ["I", "   "].map(|text| {
        let (mut n, _) = framed(text);
        n.appearance.items = vec![fill.clone()];
        TypeRows::of(&symbols, &n).and_then(|rows| rows.painted(&fill, Rect::ZERO)).is_some()
    });
    assert_eq!(boxes, [true, false], "a letter, blanks");
}

/// Type that was not laid out yet gives the same answer: a letter has a box and blanks have none, as area type
/// and as point type, whose box is an estimate until then.
#[test]
fn the_fills_of_blanks_without_a_layout_have_no_box() {
    let doc = Document::new(400.0, 400.0);
    let symbols = doc.symbol_boxes();
    let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)));
    let boxes = [("I", false), ("   ", false), ("I", true), ("   ", true)].map(|(text, point)| {
        let (mut n, _) = framed(text);
        n.appearance.items = vec![fill.clone()];
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        (t.cached_bounds, t.cached_ink) = (None, None);
        if point {
            t.kind = TextKind::Point;
        }
        let estimate = t.bounds();
        let painted = TypeRows::of(&symbols, &n).and_then(|rows| rows.painted(&fill, Rect::ZERO));
        // Point type keeps the estimate that its art has.
        (painted.is_some(), !point || painted.is_none_or(|painted| Some(painted) == estimate))
    });
    assert_eq!(boxes, [(true, true), (false, true), (true, true), (false, true)]);
}

fn offset() -> Effect {
    Effect { id: "path.offsetPath".into(), params: json!({"offset": 4}), visible: true }
}

/// A document with `art` in its layer.
fn holding(art: Vec<Node>) -> Document {
    let mut d = Document::new(400.0, 400.0);
    let layer = d.default_layer().expect("a new document has a layer");
    for (i, n) in art.into_iter().enumerate() {
        d.insert(Some(layer), i, n).expect("the layer takes the art");
    }
    d
}

/// A fill of its own with an effect takes the fills further from the characters with it, and the ones between
/// stay on the type. The painted frame is below all of them, and every piece has an id of its own.
#[test]
fn type_stays_between_the_paths_of_its_fills_with_effects() {
    let gray = |level: f32, effects: Vec<Effect>| {
        AppearanceItem::Fill(FillLayer { effects, ..FillLayer::new(Paint::solid(Color::rgb(level, level, level))) })
    };
    let (mut n, _) = framed("HI");
    n.opacity = 0.5;
    n.appearance.items = vec![gray(0.1, vec![]), gray(0.2, vec![offset()]), gray(0.3, vec![]), gray(0.4, vec![]), gray(0.5, vec![offset()])];
    n.appearance.set_contents_at(3);
    let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
    t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::rgb(0.9, 0.9, 0.9)), Paint::None, 0.0)));

    let baked = bake_document(&holding(vec![n])).expect("the effects bake");
    let group = &baked.layers[0].children().expect("a layer")[0];
    assert_eq!((group.id, group.opacity, group.appearance.items.len()), (NodeId(1), 0.5, 0), "the group is the object");
    let (mut paints, mut contents, mut ids) = (vec![], None, std::collections::HashSet::new());
    group.walk(&mut |n| {
        assert!(ids.insert(n.id), "{:?} is there twice", n.id);
        assert!(n.appearance.items.iter().all(|i| i.effects().is_empty()), "the effects are applied");
        if let NodeKind::Text(t) = &n.kind {
            contents = Some((paints.len() + n.appearance.contents_at(), t.plain_text(), t.type_path_paint.is_some(), n.opacity));
        }
        paints.extend(n.appearance.items.iter().map(|i| i.paint().clone()).filter(|p| !p.is_none()));
    });
    let want = [0.9, 0.1, 0.2, 0.3, 0.4, 0.5].map(|level| Paint::solid(Color::rgb(level, level, level)));
    assert_eq!(paints, want, "the order of the frame and the fills");
    assert_eq!(contents, Some((4, "HI".to_string(), false, 1.0)), "the characters are above the third fill");
}

/// The type that effects turn into outlines is counted once each, and none of the type that baking keeps.
#[test]
fn the_type_that_effects_outline_is_counted() {
    let bent = || Effect { id: "warp.arc".into(), params: json!({"bend": 30}), visible: true };
    let moved = || Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true };
    let add = || Effect { id: "pathfinder.add".into(), params: json!({}), visible: true };
    let trap = || Effect { id: "pathfinder.trap".into(), params: json!({}), visible: true };
    let type_of = |id: u64, text: &str, effects: Vec<Effect>| {
        let style = CharStyle { fill: Paint::solid(Color::BLACK), ..Default::default() };
        let mut n = Node::new(NodeId(id), NodeKind::Text(Box::new(TextObject::point(Point::new(50.0, 50.0), text, style))));
        n.appearance.effects = effects;
        n
    };
    let group_of = |effects: Vec<Effect>, members: Vec<Node>| {
        let mut g = Node::group(NodeId(90), members.into_iter().map(Arc::new).collect());
        g.appearance.effects = effects;
        g
    };
    let row = |mut n: Node| {
        n.appearance.items = vec![AppearanceItem::Fill(FillLayer { effects: vec![bent()], ..FillLayer::new(Paint::solid(Color::BLACK)) })];
        n
    };
    for (what, art, want) in [
        ("plain", vec![type_of(50, "A", vec![])], 0),
        ("a fill with an effect", vec![row(type_of(50, "A", vec![]))], 0),
        ("moved", vec![type_of(50, "A", vec![moved()])], 0),
        ("bent", vec![type_of(50, "A", vec![bent()]), type_of(51, "B", vec![])], 1),
        ("combined letters", vec![type_of(50, "AB", vec![add()])], 1),
        ("blanks", vec![type_of(50, "  ", vec![bent()])], 0),
        ("in a bent group", vec![group_of(vec![bent()], vec![type_of(50, "A", vec![]), type_of(51, "B", vec![bent()])])], 2),
        ("in a moved group", vec![group_of(vec![moved()], vec![type_of(50, "A", vec![]), row(type_of(51, "B", vec![]))])], 1),
        ("in a combined group", vec![group_of(vec![add()], vec![type_of(50, "A", vec![])])], 1),
        ("in a plain group", vec![group_of(vec![], vec![type_of(50, "A", vec![]), type_of(51, "B", vec![bent()])])], 1),
        ("in a trapped group", vec![group_of(vec![trap()], vec![type_of(50, "A", vec![]), type_of(51, "B", vec![bent()])])], 1),
    ] {
        let doc = holding(art);
        assert_eq!(type_outlined_by_effects(&doc), want, "{what}");
        // Baking agrees.
        let (mut before, mut after) = (0, 0);
        doc.walk(|n| before += usize::from(matches!(&n.kind, NodeKind::Text(t) if t.plain_text().trim() != "")));
        let baked = bake_document(&doc);
        baked.as_ref().unwrap_or(&doc).walk(|n| after += usize::from(matches!(&n.kind, NodeKind::Text(t) if t.plain_text().trim() != "")));
        assert_eq!(before - after, want, "{what}, baked");
    }
    // Type in a symbol counts once, however many instances reshape it.
    let instance = |id: u64, effects: Vec<Effect>| {
        let mut n = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        n.appearance.effects = effects;
        n
    };
    for (what, art, own, want) in [
        ("instances", vec![instance(60, vec![]), instance(61, vec![])], vec![], 0),
        ("bent instances", vec![instance(60, vec![bent()]), instance(61, vec![bent()]), instance(62, vec![])], vec![], 1),
        ("an instance of bent type in a moved group", vec![group_of(vec![moved()], vec![instance(60, vec![])])], vec![bent()], 1),
    ] {
        let mut doc = holding(art);
        doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(type_of(50, "A", own)) });
        assert_eq!(type_outlined_by_effects(&doc), want, "{what}");
    }
    // Type counts at the opacity that an instance of a dynamic symbol gives it.
    let at_opacity = |id: u64, opacity: f32| {
        let mut n = instance(id, vec![bent()]);
        n.extras_mut().symbol_overrides.push(SymbolOverride { opacity: Some(opacity), ..Default::default() });
        n
    };
    for (what, art, own, want) in [
        ("type at 0% that no instance shows", vec![instance(60, vec![bent()])], 0.0, 0),
        ("type at 0% that an instance shows", vec![at_opacity(60, 1.0)], 0.0, 1),
        ("type at 0% that the second and third instance show", vec![instance(60, vec![bent()]), at_opacity(61, 1.0), at_opacity(62, 0.5)], 0.0, 1),
        ("type that its only instance fades out", vec![at_opacity(60, 0.0)], 1.0, 0),
        ("type that the first of two instances fades out", vec![at_opacity(60, 0.0), instance(61, vec![bent()])], 1.0, 1),
    ] {
        let mut doc = holding(art);
        let mut text = type_of(50, "A", vec![]);
        text.opacity = own;
        doc.symbols.push(Symbol { dynamic: true, name: "S".into(), art: Arc::new(text) });
        assert_eq!(type_outlined_by_effects(&doc), want, "{what}");
    }
    // A 3D effect on a group draws faces in place of its type, and leaves the group flat when it holds what
    // can't become a solid, such as an instance of a missing symbol.
    let square = Node::path(NodeId(61), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    for (what, member, want) in [("a square", square, 0), ("a missing symbol", instance(60, vec![]), 1)] {
        let style = CharStyle { size: 24.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
        let text = vectorcraft_text::test_fonts::crossed_type(Point::new(20.0, 60.0), false, style).expect("the test font builds");
        let mut text = Node::new(NodeId(50), NodeKind::Text(Box::new(text)));
        text.appearance.effects.push(bent());
        let extrude = Effect { id: "threeD.extrude".into(), params: json!({}), visible: true };
        let doc = holding(vec![group_of(vec![extrude], vec![text, member])]);
        assert_eq!(type_outlined_by_effects(&doc), want, "bent type and {what} in a group with a 3D effect");
    }
    // Underlined type is outlined where a group moves it, and an instance that holds it moves as a whole.
    let underlined = || {
        let mut n = type_of(50, "A", vec![]);
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        t.runs[0].style.underline = true;
        n
    };
    let mut doc = holding(vec![group_of(vec![moved()], vec![instance(60, vec![])])]);
    doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(underlined()) });
    assert_eq!(type_outlined_by_effects(&doc), 0, "an instance of underlined type in a moved group");
    let doc = holding(vec![group_of(vec![moved()], vec![underlined()])]);
    assert_eq!(type_outlined_by_effects(&doc), 1, "underlined type in a moved group");
}

/// A plain fill that goes on a path with a stroke further in keeps the contours of the fonts, and the stroke
/// follows the outside of the letters: an `H` of three bars crossed by a bar that runs against them.
#[test]
fn a_fill_beside_a_stroke_with_an_effect_keeps_the_contours_of_its_letters() {
    let style = CharStyle { size: 100.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let t = vectorcraft_text::test_fonts::crossed_type(Point::new(20.0, 200.0), false, style).expect("the test font builds");
    let mut n = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
    let red = || Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let stroke = StrokeLayer { effects: vec![offset()], ..StrokeLayer::new(red(), 2.0) };
    n.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(red())), AppearanceItem::Stroke(stroke)];
    n.appearance.set_contents_at(2);

    let baked = bake_document(&holding(vec![n])).expect("the effect bakes");
    let (mut fills, mut type_objects) = (vec![], 0);
    baked.walk(|n| {
        type_objects += usize::from(matches!(n.kind, NodeKind::Text(_)));
        if n.appearance.items.iter().any(AppearanceItem::is_fill)
            && let Some(path) = n.path_data()
        {
            fills.push(path.to_bezpath().elements().iter().filter(|e| matches!(e, kurbo::PathEl::MoveTo(_))).count());
        }
    });
    assert_eq!((fills, type_objects), (vec![4], 1), "the contours of the fill, and the characters");
}
