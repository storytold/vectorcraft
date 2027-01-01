//! A document opened or placed with its type as outlines holds no live type in its opacity masks
//! and definitions either, and draws as it did.

use std::collections::BTreeMap;
use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::json;
use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Scatter};
use vectorcraft_color::{Color, Gradient, GradientPaint, Paint};
use vectorcraft_doc::connector::{Binding, Connector, Port, Route};
use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{
    Appearance, AppearanceItem, CharStyle, Document, Effect, GraphDesign, InlineArt, LayerColor, Node, NodeKind, OpacityMask, PatternDef,
    PerspectiveAttachment, RepeatSpec, StrokeLayer, Symbol, SymbolNineSlice, SymbolOverride, TextKind, TextObject, TextRun, TextWrap,
};
use vectorcraft_render::effects::{CROP_MARKS, EXTRUDE};
use vectorcraft_render::{Rendered, Renderer};

use super::load::outlined_if_asked;
use super::*;
use crate::tests_typeclip::same_look;

include!("../../tests/support/cmd/fileio/tests_outlines.rs");

const HELD: &str =
    "type that would look different as outlines, such as type in a repeat, blend, symbol or opacity mask, was not converted to outlines";
const TOO_MANY: &str = "type in a clipping path that makes too many objects was not converted to outlines";

fn group(d: &mut Document, children: Vec<Node>) -> Node {
    Node::group(d.alloc_id(), children.into_iter().map(Arc::new).collect())
}

/// `n` in an envelope that bends it in an arc.
fn bent(d: &mut Document, n: Node) -> Node {
    let arc = EnvelopeKind::Warp { style: "arc".into(), bend: 30.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
    let envelope = NodeKind::Envelope {
        content: vec![Arc::new(n)],
        kind: Box::new(arc),
        fidelity: 50.0,
        editing: false,
        options: EnvelopeOptions::default(),
        frame: Box::new(Affine::IDENTITY),
    };
    Node::new(d.alloc_id(), envelope)
}

/// `d` opened with its type as outlines, and the notes on it.
fn outlined(d: &Document) -> (Document, Vec<String>) {
    let opts = LoadOptions { text_as: vectorcraft_pdf::TextAs::Outlines, ..Default::default() };
    outlined_if_asked(d.clone(), vec![], &opts)
}

/// The page of `d`, 200 × 200 pt, which draws black pixels.
fn page(d: &Document) -> Rendered {
    let picture = Renderer::new().render_region(d, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
    assert!(picture.pixels.as_chunks::<4>().0.iter().any(|p| p[0] < 40 && p[3] == 255), "the page draws nothing");
    picture
}

/// Type in an opacity mask, and in the mask of an object of a mask's art, becomes outlines that
/// mask as it did.
#[test]
fn type_in_opacity_masks_becomes_outlines() {
    let mut d = Document::new(200.0, 200.0);
    let inner = label(&mut d, "IN", (20.0, 170.0), Color::WHITE);
    let shown = square(&mut d, Rect::new(0.0, 100.0, 200.0, 200.0), Color::WHITE);
    let shown = masked(shown, inner);
    let outer = label(&mut d, "OUT", (20.0, 70.0), Color::WHITE);
    let art = group(&mut d, vec![shown, outer]);
    let block = square(&mut d, Rect::new(0.0, 0.0, 200.0, 200.0), Color::BLACK);
    add(&mut d, masked(block, art));
    assert_eq!(count(&d, is_type), 2);

    let (out, warnings) = outlined(&d);
    assert_eq!(count(&out, is_type), 0, "no type left");
    assert_eq!(count(&out, |n| n.extras().type_outlines), 2, "one group of outlines for each text object");
    assert_eq!(count(&out, |n| n.extras().mask.is_some()), 2, "both masks are kept");
    assert_eq!(warnings, Vec::<String>::new());
    same_look("masked", &page(&d), &page(&out)).unwrap();
}

/// The type of a symbol becomes outlines once, in the definition, however many instances and other
/// symbols show it. With type as type, the document stays as it is.
#[test]
fn type_in_symbols_becomes_outlines_once_in_the_definition() {
    let mut d = Document::new(200.0, 200.0);
    let art = label(&mut d, "Hi", (0.0, 40.0), Color::BLACK);
    add_symbol(&mut d, "Word", art);
    let card = square(&mut d, Rect::new(0.0, 0.0, 60.0, 60.0), Color::rgb(0.8, 0.9, 1.0));
    let word = instance(&mut d, "Word", 5.0, 5.0);
    let art = group(&mut d, vec![card, word]);
    add_symbol(&mut d, "Card", art);
    for (name, x, y) in [("Card", 10.0, 10.0), ("Card", 110.0, 10.0), ("Card", 10.0, 110.0), ("Word", 120.0, 120.0)] {
        let n = instance(&mut d, name, x, y);
        add(&mut d, n);
    }

    let names = |d: &Document| d.symbols.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
    let instances = |d: &Document| count(d, |n| matches!(n.kind, NodeKind::SymbolInstance { .. }));
    let (out, warnings) = outlined(&d);
    assert_eq!(count(&d, is_type), 1);
    assert_eq!(count(&out, is_type), 0, "no type left");
    assert_eq!(count(&out, |n| n.extras().type_outlines), 1, "outlined once");
    assert_eq!((names(&out), instances(&out)), (names(&d), instances(&d)));
    assert_eq!(out.layers, d.layers, "the instances are the same");
    assert_eq!(warnings, Vec::<String>::new());
    same_look("symbols", &page(&d), &page(&out)).unwrap();

    let (kept, _) = outlined_if_asked(d.clone(), vec![], &LoadOptions::default());
    assert_eq!(kept, d);
}

/// Type in a pattern's tile, a graph design, a brush's art and an envelope in a symbol becomes
/// outlines, and each definition keeps its name and its size, and the brush what this version can't read
/// of it.
#[test]
fn type_in_patterns_designs_brushes_and_envelopes_becomes_outlines() {
    let mut d = Document::new(200.0, 200.0);
    let back = Rect::new(0.0, 0.0, 100.0, 100.0);
    let card = |d: &mut Document| {
        let (under, over) = (square(d, back, Color::WHITE), label(d, "Hi", (20.0, 60.0), Color::BLACK));
        group(d, vec![under, over])
    };
    let tile = card(&mut d);
    d.patterns.push(PatternDef { tile: back, ..PatternDef::new("Words", vec![Arc::new(tile)]) });
    let art = Arc::new(card(&mut d));
    d.graph_designs.push(GraphDesign { name: "Coin".into(), art });
    let mut under = square(&mut d, back, Color::WHITE);
    // A copy of a connector is attached to nothing.
    under.extras_mut().connector = Some(Connector {
        route: Route::Straight,
        start: Some(Binding { object: d.alloc_id(), port: Port::Left }),
        end: None,
        keep_copied_route: false,
        radius: None,
    });
    let over = label(&mut d, "Hi", (20.0, 60.0), Color::BLACK);
    let scatter = Scatter { art: group(&mut d, vec![under, over]), ..Scatter::default() };
    let brush = Brush { name: "Stamp".into(), kind: BrushKind::Scatter(scatter) };
    // Its entry, its art and the connector in the art have a field that this version doesn't have.
    let mut entry = json!(brush);
    entry["later"] = json!(1);
    entry["art"]["later"] = json!(2);
    entry["art"]["kind"]["children"][0]["later"] = json!(3);
    d.unknown.insert(vectorcraft_brush::DOC_KEY.into(), json!([entry]));
    let word = label(&mut d, "Hi", (0.0, 40.0), Color::BLACK);
    let envelope = bent(&mut d, word);
    add_symbol(&mut d, "Bent", envelope);
    let shown = instance(&mut d, "Bent", 60.0, 60.0);
    add(&mut d, shown);
    assert_eq!(count(&d, is_type), 3, "beside the brush, whose art is stored on its own");

    let (out, warnings) = outlined(&d);
    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(count(&out, is_type), 0, "no type left");
    assert_eq!(count(&out, |n| matches!(n.kind, NodeKind::Envelope { .. })), 1, "the envelope stays live");
    let stored = &out.unknown[vectorcraft_brush::DOC_KEY];
    let library = vectorcraft_brush::parse_library(stored);
    let [stamp] = &library[..] else { panic!("one brush: {library:?}") };
    assert_eq!(stamp.name, "Stamp");
    assert_eq!([&stored[0]["later"], &stored[0]["art"]["later"]], [&json!(1), &json!(2)]);
    assert_eq!(stored[0]["art"]["kind"]["children"][0]["later"], json!(3));
    let mut kinds = BTreeMap::new();
    for art in stamp.art() {
        assert_eq!(art.geometric_bounds(), Some(back));
        art.walk(&mut |n| {
            *kinds.entry(is_type(n)).or_insert(0) += 1;
        });
    }
    assert!(!kinds.contains_key(&true) && kinds[&false] > 2, "the brush draws outlines: {kinds:?}");
    let pattern = out.patterns.iter().find(|p| p.name == "Words").unwrap();
    assert_eq!(pattern.tile, back);
    let design = &out.graph_designs[0];
    assert_eq!((design.name.as_str(), design.art.geometric_bounds()), ("Coin", Some(back)));
    same_look("envelope", &page(&d), &page(&out)).unwrap();
}

/// Type stays type where its outlines would look different: characters an instance of a dynamic
/// symbol paints, and type that sets the box the 9-slice guides of a symbol stand in, also through
/// a symbol in its art. One warning tells of them all, and other type becomes outlines.
#[test]
fn type_that_instances_paint_or_guides_measure_stays_type_with_one_warning() {
    let mut d = Document::new(200.0, 200.0);
    let (painted, plain) = (label(&mut d, "A", (0.0, 40.0), Color::BLACK), label(&mut d, "B", (40.0, 40.0), Color::BLACK));
    let art = group(&mut d, vec![painted, plain]);
    d.symbols.push(Symbol { name: "Pair".into(), art: Arc::new(art), dynamic: true });
    let mut red = instance(&mut d, "Pair", 10.0, 10.0);
    red.extras_mut().symbol_overrides =
        vec![SymbolOverride { path: vec![0], fill: Some(Paint::solid(Color::rgb(1.0, 0.0, 0.0))), ..Default::default() }];
    add(&mut d, red);
    let word = label(&mut d, "Wide", (0.0, 40.0), Color::BLACK);
    add_symbol(&mut d, "Word", word);
    let inside = instance(&mut d, "Word", 0.0, 0.0);
    let art = group(&mut d, vec![inside]);
    add_symbol(&mut d, "Bar", art);
    d.set_symbol_nine_slice("Bar", Some(SymbolNineSlice::default()));
    let mut bar = instance(&mut d, "Bar", 10.0, 110.0);
    if let NodeKind::SymbolInstance { xf, .. } = &mut bar.kind {
        *xf *= Affine::scale_non_uniform(1.5, 1.0);
    }
    add(&mut d, bar);

    let (out, warnings) = outlined(&d);
    assert_eq!(warnings, [HELD]);
    let art = |name: &str| Arc::clone(&out.symbols.iter().find(|s| s.name == name).unwrap().art);
    let pair = art("Pair");
    let kept: Vec<bool> = pair.children().unwrap().iter().map(|n| is_type(n)).collect();
    assert_eq!(kept, [true, false], "the painted characters stay type");
    assert!(is_type(&art("Word")), "the word sets the box of the guides");
    same_look("held", &page(&d), &page(&out)).unwrap();
}

/// `d` with a symbol "Word" of `art`, shown once by `xf`.
fn with_word(mut d: Document, art: Node, xf: Affine) -> Document {
    add_symbol(&mut d, "Word", art);
    let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Word".into(), xf });
    add(&mut d, n);
    d
}

/// Type with a character stroke stays type in a symbol that an instance shows at another size,
/// where the stroke scales with the type, and becomes outlines in one shown at its own size.
#[test]
fn stroked_type_in_a_scaled_symbol_stays_type() {
    let shown = |scale: f64| {
        let mut d = Document::new(200.0, 200.0);
        let mut art = label(&mut d, "Hi", (0.0, 40.0), Color::BLACK);
        let NodeKind::Text(t) = &mut art.kind else { panic!("type") };
        (t.runs[0].style.stroke, t.runs[0].style.stroke_width) = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 1.0);
        with_word(d, art, Affine::translate((20.0, 20.0)) * Affine::scale(scale))
    };
    for (scale, left, notes) in [(1.0, 0, vec![]), (3.0, 1, vec![HELD])] {
        let d = shown(scale);
        let (out, warnings) = outlined(&d);
        assert_eq!(count(&out, is_type), left, "at {scale}");
        assert_eq!(warnings, notes, "at {scale}");
        same_look("stroked", &page(&d), &page(&out)).unwrap();
    }
}

/// Type with a character stroke in a clipping path that paints as its type does stays type in a symbol
/// shown at another size and in an envelope, as such type outside a clipping path does. It becomes
/// outlines in a symbol shown at its own size, and where the clipping path paints nothing.
#[test]
fn stroked_type_that_paints_in_a_clipping_path_stays_type_where_its_stroke_would_change() {
    for (what, scale, bends, paints, left) in
        [("own size", 1.0, false, true, 0), ("scaled, no paint", 3.0, false, false, 0), ("scaled", 3.0, false, true, 1), ("bent", 1.0, true, true, 1)]
    {
        let mut d = Document::new(200.0, 200.0);
        let word = stroked(label(&mut d, "Hi", (4.0, 40.0), Color::BLACK));
        let mut clip = group(&mut d, vec![word]);
        clip.extras_mut().clip_pieces = paints;
        clip.set_clipping_path(true);
        let block = square(&mut d, Rect::new(0.0, 0.0, 60.0, 60.0), Color::BLACK);
        let mut art = group(&mut d, vec![clip, block]);
        art.set_clips(true);
        if bends {
            art = bent(&mut d, art);
        }
        let d = with_word(d, art, Affine::translate((10.0, 10.0)) * Affine::scale(scale));

        let (out, warnings) = outlined(&d);
        assert_eq!(count(&out, is_type), left, "{what}");
        assert_eq!(warnings, if left == 0 { vec![] } else { vec![HELD] }, "{what}");
        same_look(what, &page(&d), &page(&out)).unwrap();
    }
}

/// Stroked type that clips a clip group within a painted clipping path, or is in a layer there, paints
/// nothing, so it becomes outlines in a scaled symbol. Type in a plain group there, or in a clip group or
/// layer with a stroke of its own that the clipping path paints, paints and stays type, as the stroked type
/// beside it does. A stroke of no weight there does not paint beside type that has only a fill.
#[test]
fn stroked_type_that_only_clips_within_a_painted_clipping_path_becomes_outlines() {
    for (what, own_stroke, beside_stroked, left) in [
        ("clip group", None, true, [1, 0]),
        ("layer", None, true, [1, 0]),
        ("plain group", None, true, [1, 1]),
        ("clip group", Some(1.0), true, [1, 1]),
        ("layer", Some(1.0), true, [1, 1]),
        ("clip group", Some(0.0), false, [0, 0]),
        ("layer", Some(0.0), false, [0, 0]),
    ] {
        let mut d = Document::new(200.0, 200.0);
        let mut painting = label(&mut d, "H", (4.0, 40.0), Color::BLACK);
        if beside_stroked {
            painting = stroked(painting);
        }
        let mut inner = stroked(label(&mut d, "I", (40.0, 40.0), Color::BLACK));
        let (painting_id, inner_id) = (painting.id, inner.id);
        let mut within = match what {
            "clip group" => {
                inner.set_clipping_path(true);
                let window = square(&mut d, Rect::new(36.0, 0.0, 60.0, 60.0), Color::BLACK);
                let mut within = group(&mut d, vec![inner, window]);
                within.set_clips(true);
                within
            }
            "layer" => {
                let mut within = Node::layer(d.alloc_id(), "Within", LayerColor::Preset(0));
                within.children_mut().unwrap().push(Arc::new(inner));
                within
            }
            _ => group(&mut d, vec![inner]),
        };
        if let Some(width) = own_stroke {
            let stroke = StrokeLayer::new(Paint::solid(Color::BLACK), width);
            within.appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Appearance::default() }.into();
        }
        let mut clip = group(&mut d, vec![painting, within]);
        clip.extras_mut().clip_pieces = true;
        clip.set_clipping_path(true);
        let block = square(&mut d, Rect::new(0.0, 0.0, 60.0, 60.0), Color::BLACK);
        let mut art = group(&mut d, vec![clip, block]);
        art.set_clips(true);
        let d = with_word(d, art, Affine::translate((10.0, 10.0)) * Affine::scale(3.0));

        let (out, warnings) = outlined(&d);
        let stayed = [painting_id, inner_id].map(|id| count(&out, |n| is_type(n) && n.id == id));
        assert_eq!(stayed, left, "{what}, own stroke: {own_stroke:?}");
        assert_eq!(warnings, if left == [0, 0] { vec![] } else { vec![HELD] }, "{what}, own stroke: {own_stroke:?}");
    }
}

/// In a stroked layer that a painted clipping path paints whole, stroked type that is the clipping path
/// of a clip group paints and stays type. In a group that is that clipping path it gives only its shape,
/// so it becomes outlines. The stroked type that paints beside the layer stays type.
#[test]
fn stroked_type_that_only_clips_in_a_layer_painted_whole_becomes_outlines() {
    for (grouped, left) in [(false, 1), (true, 0)] {
        let mut d = Document::new(200.0, 200.0);
        let painting = stroked(label(&mut d, "H", (4.0, 40.0), Color::BLACK));
        let inner = stroked(label(&mut d, "I", (40.0, 40.0), Color::BLACK));
        let ids = [painting.id, inner.id];
        let mut region = if grouped { group(&mut d, vec![inner]) } else { inner };
        region.set_clipping_path(true);
        let window = square(&mut d, Rect::new(36.0, 0.0, 60.0, 60.0), Color::BLACK);
        let mut nested = group(&mut d, vec![region, window]);
        nested.set_clips(true);
        let mut within = Node::layer(d.alloc_id(), "Within", LayerColor::Preset(0));
        within.children_mut().unwrap().push(Arc::new(nested));
        let stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        within.appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Appearance::default() }.into();
        let mut clip = group(&mut d, vec![painting, within]);
        clip.extras_mut().clip_pieces = true;
        clip.set_clipping_path(true);
        let block = square(&mut d, Rect::new(0.0, 0.0, 60.0, 60.0), Color::BLACK);
        let mut art = group(&mut d, vec![clip, block]);
        art.set_clips(true);
        let d = with_word(d, art, Affine::translate((10.0, 10.0)) * Affine::scale(3.0));

        let (out, warnings) = outlined(&d);
        assert_eq!(ids.map(|id| count(&out, |n| is_type(n) && n.id == id)), [1, left], "in a group: {grouped}");
        assert_eq!(warnings, [HELD], "in a group: {grouped}");
    }
}

/// Clip groups nested in the clipping paths of others, each with a fill and a stroke, are searched once
/// each: a search of both paints at every level would not end.
#[test]
fn nested_painted_clipping_paths_are_searched_once_each() {
    use std::collections::HashSet;
    const LEVELS: usize = 60;
    let mut d = Document::new(200.0, 200.0);
    let block = square(&mut d, Rect::new(0.0, 0.0, 60.0, 60.0), Color::BLACK);
    let (block_id, absent) = (block.id, d.alloc_id());
    let mut art = block;
    for _ in 0..LEVELS {
        let mut region = group(&mut d, vec![art]);
        region.extras_mut().clip_pieces = true;
        region.set_clipping_path(true);
        art = group(&mut d, vec![region]);
        art.set_clips(true);
        art.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0).into();
    }
    let mut searched = HashSet::new();
    assert!(!super::outlines::paints_in(&art, absent, &mut searched));
    assert_eq!(searched.len(), LEVELS);
    assert!(super::outlines::paints_in(&art, block_id, &mut HashSet::new()));
}

/// A group with type of two colors, painted by `ap`, whose fill or stroke at `row` has `effect`.
fn two_colors(d: &mut Document, mut ap: Appearance, row: usize, effect: Effect) -> Node {
    let mut word = label(d, "Hi", (0.0, 40.0), Color::BLACK);
    let NodeKind::Text(t) = &mut word.kind else { panic!("type") };
    let style = CharStyle { fill: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), ..t.runs[0].style.clone() };
    t.runs.push(TextRun::new("lo", style));
    ap.items[row].effects_mut().push(effect);
    let mut art = group(d, vec![word]);
    art.appearance = ap.into();
    art
}

/// The Transform effect that turns by 30 degrees.
fn turn(visible: bool) -> Effect {
    Effect { id: "distort.transform".into(), params: json!({"rotate": 30}), visible }
}

/// Type becomes outlines in a group whose fill has a hidden effect, or whose stroke has an effect and
/// no paint.
#[test]
fn type_under_an_effect_that_draws_nothing_becomes_outlines() {
    for (row, visible) in [(0, false), (1, true)] {
        let mut d = Document::new(200.0, 200.0);
        let art = two_colors(&mut d, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 1.0), row, turn(visible));
        let d = with_word(d, art, Affine::translate((20.0, 20.0)));
        let (out, warnings) = outlined(&d);
        assert_eq!(count(&out, is_type), 0, "row {row}");
        assert!(warnings.is_empty(), "row {row}: {warnings:?}");
        same_look("no effect", &page(&d), &page(&out)).unwrap();
    }
}

/// In a symbol, characters with a pattern, whose tiles move with the type, type under the gradient
/// of a group, which fits its box, type of two colors that an effect of a group's fill or stroke
/// takes as one shape, stroked type in an envelope or in a mask there, type with crop marks and type
/// in a Blend stay type.
#[test]
fn type_that_patterns_gradients_envelopes_and_blends_draw_otherwise_stays_type() {
    let hi = |d: &mut Document, x: f64| label(d, "Hi", (x, 40.0), Color::BLACK);
    let mut cases = vec![];

    let mut d = Document::new(200.0, 200.0);
    let dot = square(&mut d, Rect::new(0.0, 0.0, 5.0, 5.0), Color::BLACK);
    d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 8.0, 8.0), ..PatternDef::new("Dots", vec![Arc::new(dot)]) });
    let mut art = hi(&mut d, 0.0);
    let NodeKind::Text(t) = &mut art.kind else { panic!("type") };
    t.runs[0].style.fill = Paint::Pattern { pattern: "Dots".into(), xf: Default::default() };
    cases.push(("pattern", d, art, 1));

    let mut d = Document::new(200.0, 200.0);
    let word = hi(&mut d, 0.0);
    let mut art = group(&mut d, vec![word]);
    let fade = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    art.appearance = Appearance::basic(fade, Paint::None, 0.0).into();
    cases.push(("gradient", d, art, 1));

    let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true };
    for (what, row, effect) in [("turned fill", 0, turn(true)), ("turned stroke", 1, turn(true)), ("fill with a shadow", 0, shadow)] {
        let mut d = Document::new(200.0, 200.0);
        let black = Paint::solid(Color::BLACK);
        let (fill, stroke) = if row == 0 { (black, Paint::None) } else { (Paint::None, black) };
        let art = two_colors(&mut d, Appearance::basic(fill, stroke, 1.0), row, effect);
        cases.push((what, d, art, 1));
    }

    let mut d = Document::new(200.0, 200.0);
    let mut word = hi(&mut d, 0.0);
    let NodeKind::Text(t) = &mut word.kind else { panic!("type") };
    (t.runs[0].style.stroke, t.runs[0].style.stroke_width) = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 1.0);
    let art = bent(&mut d, word);
    cases.push(("envelope", d, art, 1));

    let mut d = Document::new(200.0, 200.0);
    let mut word = hi(&mut d, 0.0);
    let NodeKind::Text(t) = &mut word.kind else { panic!("type") };
    (t.runs[0].style.stroke, t.runs[0].style.stroke_width) = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 1.0);
    let block = square(&mut d, Rect::new(0.0, 0.0, 60.0, 60.0), Color::BLACK);
    let art = bent(&mut d, masked(block, word));
    cases.push(("mask in an envelope", d, art, 1));

    let mut d = Document::new(200.0, 200.0);
    let mut art = hi(&mut d, 0.0);
    art.appearance.effects.push(Effect { id: CROP_MARKS.into(), params: json!({}), visible: true });
    cases.push(("crop marks", d, art, 1));

    let mut d = Document::new(200.0, 200.0);
    let children = vec![Arc::new(hi(&mut d, 0.0)), Arc::new(hi(&mut d, 80.0))];
    let art = Node::new(d.alloc_id(), NodeKind::Blend { children, spec: Default::default() });
    cases.push(("blend", d, art, 2));

    for (what, d, art, texts) in cases {
        let d = with_word(d, art, Affine::translate((20.0, 20.0)));
        let (out, warnings) = outlined(&d);
        assert_eq!(count(&out, is_type), texts, "{what}");
        assert_eq!(warnings, [HELD], "{what}");
        assert_eq!(out.symbols, d.symbols, "{what}");
    }
}

/// Type `n` with a red character stroke.
fn stroked(mut n: Node) -> Node {
    let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
    (t.runs[0].style.stroke, t.runs[0].style.stroke_width) = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 1.0);
    n
}

/// Type `n` followed by inline graphics of `symbols`.
fn with_graphics(mut n: Node, symbols: &[&str]) -> Node {
    let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
    let style = t.runs[0].style.clone();
    t.runs.extend(symbols.iter().map(|symbol| TextRun::inline(InlineArt::new(*symbol), style.clone())));
    n
}

/// The Transform effect that moves art at random.
fn random() -> Effect {
    Effect { id: "distort.transform".into(), params: json!({"moveH": 20, "moveV": 20, "random": true}), visible: true }
}

/// In a layer, type in a Repeat or a Blend, whose copies and steps stand by its box, type under the
/// gradient of a group, stroked type in an envelope, type with crop marks and type with a random
/// effect stay type and draw as they did, with one warning. The type beside them becomes outlines.
#[test]
fn type_of_a_layer_that_would_draw_otherwise_as_outlines_stays_type() {
    let hi = |d: &mut Document, x: f64| label(d, "ace", (x, 60.0), Color::BLACK);
    let build = |what: &str, d: &mut Document| -> Node {
        match what {
            "repeat" => {
                let word = Arc::new(hi(d, 10.0));
                Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![word], 5.0, 5.0)))
            }
            "blend" => {
                let children = vec![Arc::new(hi(d, 0.0)), Arc::new(hi(d, 90.0))];
                Node::new(d.alloc_id(), NodeKind::Blend { children, spec: Default::default() })
            }
            "gradient" => {
                let word = hi(d, 10.0);
                let mut art = group(d, vec![word]);
                let fade = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
                art.appearance = Appearance::basic(fade, Paint::None, 0.0).into();
                art
            }
            "envelope" => {
                let word = stroked(hi(d, 10.0));
                bent(d, word)
            }
            "crop marks" => {
                let mut word = hi(d, 40.0);
                word.appearance.effects.push(Effect { id: CROP_MARKS.into(), params: json!({}), visible: true });
                word
            }
            "random" => {
                let mut word = hi(d, 40.0);
                word.appearance.effects.push(random());
                word
            }
            _ => panic!("{what}"),
        }
    };
    for (what, held) in [("repeat", 1), ("blend", 2), ("gradient", 1), ("envelope", 1), ("crop marks", 1), ("random", 1)] {
        let mut d = Document::new(200.0, 200.0);
        let art = build(what, &mut d);
        let kept = art.id;
        add(&mut d, art);
        let plain = label(&mut d, "Plain", (20.0, 180.0), Color::BLACK);
        add(&mut d, plain);

        let (out, warnings) = outlined(&d);
        assert_eq!(count(&out, is_type), held, "{what}");
        assert_eq!(out.node(kept), d.node(kept), "{what}: as it was");
        assert_eq!(count(&out, |n| n.extras().type_outlines), 1, "{what}: the type beside it");
        assert_eq!(warnings, [HELD], "{what}");
        same_look(what, &page(&d), &page(&out)).unwrap();
    }
}

/// Type in a Mirror Repeat, which has a fixed axis, becomes outlines. With a pattern, whose tiles its
/// mirrored copy takes along, or an inline graphic, whose effects the copy works out where it stands,
/// it stays type.
#[test]
fn type_in_a_mirror_repeat_becomes_outlines_without_a_pattern() {
    for (patterned, graphic) in [(false, false), (true, false), (false, true)] {
        let mut d = Document::new(200.0, 200.0);
        let dot = square(&mut d, Rect::new(0.0, 0.0, 5.0, 3.0), Color::BLACK);
        d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 8.0, 8.0), ..PatternDef::new("Dots", vec![Arc::new(dot)]) });
        let mut moved = square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
        moved.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 20}), visible: true });
        add_symbol(&mut d, "Moved", moved);
        let word = label(&mut d, "ace", (20.0, 60.0), Color::BLACK);
        let mut word = with_graphics(word, if graphic { &["Moved"] } else { &[] });
        if patterned {
            let NodeKind::Text(t) = &mut word.kind else { panic!("type") };
            t.runs[0].style.fill = Paint::Pattern { pattern: "Dots".into(), xf: Default::default() };
        }
        let copies = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::mirror(vec![Arc::new(word)], 90.0, 10.0)));
        add(&mut d, copies);

        let (out, warnings) = outlined(&d);
        let what = format!("patterned: {patterned}, graphic: {graphic}");
        assert_eq!(warnings.is_empty(), !(patterned || graphic), "{what}: {warnings:?}");
        assert_eq!(count(&out, is_type), usize::from(patterned || graphic), "{what}");
        same_look(&what, &page(&d), &page(&out)).unwrap();
    }
}

/// Area type of `text`, 12 pt, in the frame `r`.
fn area(d: &mut Document, text: &str, r: Rect) -> Node {
    let mut frame = TextObject::point(Point::new(0.0, 0.0), text, CharStyle { size: 12.0, ..CharStyle::default() });
    frame.kind = TextKind::Area { frame: shapes::rectangle(r) };
    Node::new(d.alloc_id(), NodeKind::Text(Box::new(frame)))
}

fn is_area_type(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Text(t) if matches!(t.kind, TextKind::Area { .. }))
}

/// Type with a text wrap stays type when area type does, which goes around its box. Without area type
/// that stays, or when only area type in an envelope does, which goes around nothing, it becomes
/// outlines.
#[test]
fn type_with_a_text_wrap_stays_type_beside_area_type_that_does() {
    for (held, enveloped, types) in [(false, false, 0), (true, false, 2), (true, true, 1)] {
        let mut d = Document::new(200.0, 200.0);
        let mut below = area(&mut d, "The quick brown fox jumps over the lazy dog", Rect::new(10.0, 10.0, 150.0, 150.0));
        if held {
            below.appearance.effects.push(random());
        }
        if enveloped {
            below = bent(&mut d, below);
        }
        add(&mut d, below);
        let mut word = label(&mut d, "Hi", (20.0, 60.0), Color::BLACK);
        word.extras_mut().wrap = Some(TextWrap::default());
        add(&mut d, word);

        let (out, warnings) = outlined(&d);
        assert_eq!(count(&out, is_type), types, "held: {held}, in an envelope: {enveloped}");
        assert_eq!(count(&out, is_area_type), usize::from(held), "the area type, held: {held}, in an envelope: {enveloped}");
        assert_eq!(warnings.is_empty(), !held, "held: {held}, in an envelope: {enveloped}, {warnings:?}");
    }
}

/// A card, area type on it that stays type when `held`, and a word over them that the area type goes
/// around when `wraps`.
fn wrapped_card(d: &mut Document, held: bool, wraps: bool) -> Vec<Node> {
    let card = square(d, Rect::new(0.0, 0.0, 160.0, 160.0), Color::WHITE);
    let mut below = area(d, "The quick brown fox jumps over the lazy dog", Rect::new(10.0, 10.0, 150.0, 150.0));
    if held {
        below.appearance.effects.push(Effect { id: CROP_MARKS.into(), params: json!({}), visible: true });
    }
    let mut word = label(d, "Hi", (20.0, 60.0), Color::BLACK);
    word.extras_mut().wrap = wraps.then(TextWrap::default);
    vec![card, below, word]
}

/// How many objects that `wants` accepts the stored brushes of `d` hold.
fn brush_count(d: &Document, wants: impl Fn(&Node) -> bool) -> usize {
    let mut found = 0;
    for brush in d.unknown.get(vectorcraft_brush::DOC_KEY).map(vectorcraft_brush::parse_library).unwrap_or_default() {
        for art in brush.art() {
            walk_with_masks(art, &mut |n| found += usize::from(wants(n)));
        }
    }
    found
}

/// In a symbol, a symbol that another one shows, an opacity mask of the page and of a symbol, a graph
/// design, a pattern whose tile holds the objects side by side and a brush, type with a text wrap stays
/// type when the area type it is over does. Without a wrap, or over area type that becomes outlines, it
/// becomes outlines.
#[test]
fn type_with_a_text_wrap_in_definitions_and_masks_stays_type_beside_area_type_that_does() {
    for place in ["symbol", "nested symbol", "mask", "mask in a symbol", "design", "pattern", "brush"] {
        for (held, wraps, types) in [(false, true, 0), (true, false, 1), (true, true, 2)] {
            let mut d = Document::new(200.0, 200.0);
            let objects = wrapped_card(&mut d, held, wraps);
            if place == "pattern" {
                let art = objects.into_iter().map(Arc::new).collect();
                d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 160.0, 160.0), ..PatternDef::new("Words", art) });
            } else {
                let art = group(&mut d, objects);
                match place {
                    "symbol" | "nested symbol" => add_symbol(&mut d, "Word", art),
                    "mask" | "mask in a symbol" => {
                        let block = square(&mut d, Rect::new(0.0, 0.0, 200.0, 200.0), Color::BLACK);
                        let block = masked(block, art);
                        if place == "mask" { add(&mut d, block) } else { add_symbol(&mut d, "Word", block) }
                    }
                    "design" => d.graph_designs.push(GraphDesign { name: "Coin".into(), art: Arc::new(art) }),
                    "brush" => {
                        let brush = Brush { name: "Stamp".into(), kind: BrushKind::Scatter(Scatter { art, ..Scatter::default() }) };
                        d.unknown.insert(vectorcraft_brush::DOC_KEY.into(), json!([brush]));
                    }
                    _ => panic!("{place}"),
                }
            }
            if place == "nested symbol" {
                let inside = instance(&mut d, "Word", 0.0, 0.0);
                let art = group(&mut d, vec![inside]);
                add_symbol(&mut d, "Card", art);
                let shown = instance(&mut d, "Card", 10.0, 10.0);
                add(&mut d, shown);
            }

            let (out, warnings) = outlined(&d);
            let what = format!("{place}, held: {held}, wraps: {wraps}");
            assert_eq!(count(&d, is_type) + brush_count(&d, is_type), 2, "{what}");
            assert_eq!(count(&out, is_type) + brush_count(&out, is_type), types, "{what}");
            assert_eq!(count(&out, is_area_type) + brush_count(&out, is_area_type), usize::from(held), "the area type, {what}");
            assert_eq!(warnings, if held { vec![HELD] } else { vec![] }, "{what}");
        }
    }
}

/// In a layer and in a symbol, only type that shapes a text wrap above the area type stays type with
/// it: a word with a wrap below that text, and one that a wrapped clip group or a clip group in its
/// clipping path clips, become outlines, and the clipping path of the clip group stays type.
#[test]
fn only_type_that_shapes_a_text_wrap_above_the_area_type_stays_type() {
    for in_symbol in [false, true] {
        for (place, word_stays) in [("below", false), ("clipped", false), ("clipped in the clipping path", false), ("clipping path", true)] {
            let mut d = Document::new(200.0, 200.0);
            let mut objects = wrapped_card(&mut d, true, place == "below");
            let [area_type, word] = [objects[1].id, objects[2].id];
            if place == "below" {
                objects.swap(1, 2);
            } else {
                let word = objects.pop().unwrap();
                let block = square(&mut d, Rect::new(10.0, 10.0, 100.0, 100.0), Color::BLACK);
                let (mut clip, content) = if word_stays { (word, block) } else { (block, word) };
                clip.set_clipping_path(true);
                let mut art = group(&mut d, vec![clip, content]);
                art.set_clips(true);
                if place == "clipped in the clipping path" {
                    let content = square(&mut d, Rect::new(10.0, 10.0, 100.0, 100.0), Color::BLACK);
                    art = group(&mut d, vec![art, content]);
                    art.set_clips(true);
                }
                art.extras_mut().wrap = Some(TextWrap::default());
                objects.push(art);
            }
            let art = group(&mut d, objects);
            if in_symbol {
                add_symbol(&mut d, "Word", art);
            } else {
                add(&mut d, art);
            }

            let (out, warnings) = outlined(&d);
            let what = format!("{place}, in a symbol: {in_symbol}");
            assert_eq!(count(&d, is_type), 2, "{what}");
            let stays = |id| count(&out, |n| n.id == id && is_type(n));
            assert_eq!(stays(area_type), 1, "the area type, {what}");
            assert_eq!(stays(word), usize::from(word_stays), "the word, {what}");
            assert_eq!(count(&out, is_type), 1 + usize::from(word_stays), "{what}");
            assert_eq!(warnings, [HELD], "{what}");
        }
    }
}

/// In a group with a text wrap of its own, a word with a text wrap stays type when the area type below it
/// in the group does, and becomes outlines when it is below that type.
#[test]
fn type_with_a_text_wrap_in_a_wrapped_group_stays_type_above_area_type_that_does() {
    for above in [true, false] {
        let mut d = Document::new(200.0, 200.0);
        let mut objects = wrapped_card(&mut d, true, true);
        let word = objects[2].id;
        if !above {
            objects.swap(1, 2);
        }
        let mut art = group(&mut d, objects);
        art.extras_mut().wrap = Some(TextWrap::default());
        add(&mut d, art);

        let (out, warnings) = outlined(&d);
        assert_eq!(count(&out, |n| n.id == word && is_type(n)), usize::from(above), "above: {above}");
        assert_eq!(count(&out, is_area_type), 1, "above: {above}");
        assert_eq!(warnings, [HELD], "above: {above}");
    }
}

/// Two words with a text wrap and the same id, one of them alone in a layer above, stay type when the
/// area type below the other one does.
#[test]
fn wrapped_type_with_a_repeated_id_stays_type_beside_area_type_that_does() {
    let mut d = Document::new(200.0, 200.0);
    let objects = wrapped_card(&mut d, true, true);
    let twin = objects[2].clone();
    let art = group(&mut d, objects);
    add(&mut d, art);
    let mut above = d.layers[0].as_ref().clone();
    above.id = d.alloc_id();
    *above.children_mut().unwrap() = vec![Arc::new(twin)];
    d.layers.push(Arc::new(above));

    let (out, warnings) = outlined(&d);
    assert_eq!(count(&out, is_type), 3);
    assert_eq!(warnings, [HELD]);
}

/// A word with a text wrap stays type when the area type below it does, and so does all the type of an
/// envelope that is a clipping path and holds a word with the same id, whichever comes first.
#[test]
fn wrapped_type_with_the_id_of_type_in_a_clipping_envelope_keeps_the_envelope() {
    for envelope_first in [false, true] {
        let mut d = Document::new(200.0, 200.0);
        let objects = wrapped_card(&mut d, true, true);
        let mut twin = label(&mut d, "HO", (10.0, 90.0), Color::BLACK);
        twin.id = objects[2].id;
        let word = label(&mut d, "HI", (10.0, 40.0), Color::BLACK);
        let words = group(&mut d, vec![word, twin]);
        let mut clip = bent(&mut d, words);
        clip.set_clipping_path(true);
        let block = square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), Color::BLACK);
        let mut clipped = group(&mut d, vec![clip, block]);
        clipped.set_clips(true);
        let card = group(&mut d, objects);
        for n in if envelope_first { [clipped, card] } else { [card, clipped] } {
            add(&mut d, n);
        }

        let (out, warnings) = outlined(&d);
        assert_eq!(count(&out, is_type), 4, "the envelope first: {envelope_first}");
        assert_eq!(count(&out, |n| matches!(n.kind, NodeKind::Envelope { .. })), 1, "the envelope first: {envelope_first}");
        assert_eq!(warnings, [HELD], "the envelope first: {envelope_first}");
    }
}

/// Type stays type when another object with its id does, whichever comes first, on the page and in an
/// opacity mask: outlining finds one of them by the id. So it does when the other object is no type, and
/// when the first one, with crop marks, clips, where it could become a region. Two words that can both
/// become outlines do.
#[test]
fn type_with_the_id_of_an_object_that_stays_stays_type() {
    for in_mask in [false, true] {
        for (case, types) in [("random first", 2), ("random last", 2), ("path first", 1), ("path last", 1), ("clipping first", 2), ("same", 0)] {
            let mut d = Document::new(200.0, 200.0);
            let word = label(&mut d, "Hi", (20.0, 60.0), Color::BLACK);
            let mut twin = label(&mut d, "Ho", (20.0, 160.0), Color::BLACK);
            twin.id = word.id;
            let objects = match case {
                "random first" | "random last" => {
                    twin.appearance.effects.push(random());
                    if case == "random first" { vec![twin, word] } else { vec![word, twin] }
                }
                "path first" | "path last" => {
                    let path = Node { id: word.id, ..square(&mut d, Rect::new(100.0, 100.0, 150.0, 150.0), Color::BLACK) };
                    if case == "path first" { vec![path, word] } else { vec![word, path] }
                }
                "clipping first" => {
                    let marks = Effect { id: CROP_MARKS.into(), params: json!({}), visible: true };
                    twin.appearance.effects.push(marks.clone());
                    let mut marked = word;
                    marked.appearance.effects.push(marks);
                    let mut clip = group(&mut d, vec![twin]);
                    clip.set_clipping_path(true);
                    let block = square(&mut d, Rect::new(0.0, 100.0, 100.0, 200.0), Color::BLACK);
                    let mut clipped = group(&mut d, vec![clip, block]);
                    clipped.set_clips(true);
                    vec![clipped, marked]
                }
                _ => vec![word, twin],
            };
            let art = group(&mut d, objects);
            if in_mask {
                let block = square(&mut d, Rect::new(0.0, 0.0, 200.0, 200.0), Color::BLACK);
                add(&mut d, masked(block, art));
            } else {
                add(&mut d, art);
            }

            let (out, warnings) = outlined(&d);
            let what = format!("{case}, in a mask: {in_mask}");
            assert_eq!(count(&out, is_type), types, "{what}");
            assert_eq!(warnings, if types > 0 { vec![HELD] } else { vec![] }, "{what}");
        }
    }
}

/// Area type on a perspective plane with a shape effect and an inline graphic stays type when no
/// objects are left for the graphic, and then so do the type that shapes a text wrap above it and the
/// other frames of its story. While there are, all the type becomes outlines.
#[test]
fn type_that_area_type_past_the_graphics_limit_is_laid_out_by_stays_type() {
    // Which of the other frame, the area type and the word stay type.
    for (graphics, wraps, threaded, stay) in [
        (0, true, false, [false, true, true]),
        (0, false, false, [false, true, false]),
        (0, false, true, [true, true, false]),
        (vectorcraft_doc::MAX_SYMBOL_NODES, true, true, [false; 3]),
    ] {
        let mut d = Document::new(200.0, 200.0);
        let dot = square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
        add_symbol(&mut d, "Dot", dot);
        // The other frame comes first in the paint order, so it would be outlined first.
        let other = area(&mut d, "The quick brown fox", Rect::new(10.0, 160.0, 150.0, 190.0));
        let below = area(&mut d, "The quick brown fox jumps", Rect::new(10.0, 10.0, 150.0, 150.0));
        let below = turned_on_a_plane(with_graphics(below, &["Dot"]));
        let mut word = label(&mut d, "Hi", (20.0, 60.0), Color::BLACK);
        word.extras_mut().wrap = wraps.then(TextWrap::default);
        if threaded {
            d.text_threads = vec![vec![other.id, below.id]];
        }
        let ids = [other.id, below.id, word.id];
        for n in [other, below, word] {
            add(&mut d, n);
        }

        let mut out = d.clone();
        let mut outliner = super::outlines::TypeOutliner::with_graphics(graphics, graphics);
        outliner.document(&mut out);
        let what = format!("{graphics} objects left, wraps: {wraps}, threaded: {threaded}");
        assert_eq!(ids.map(|id| out.node(id).is_some_and(is_type)), stay, "{what}");
        assert_eq!(count(&out, is_type), stay.iter().filter(|stays| **stays).count(), "{what}");
        let warnings: Vec<String> = outliner.warnings().collect();
        assert_eq!(warnings, if stay.contains(&true) { vec![HELD] } else { vec![] }, "{what}");
    }
}

/// Type `n` on a perspective plane, turned by a shape effect.
fn turned_on_a_plane(mut n: Node) -> Node {
    n.appearance.effects.push(turn(true));
    let projection = Some(craft_geom::Homography::from_affine(Affine::IDENTITY).to_array());
    n.extras_mut().perspective = Some(Box::new(PerspectiveAttachment { projection, ..PerspectiveAttachment::new("right", 0.0) }));
    n
}

/// Type on a perspective plane that stays type past the limit on inline graphics leaves the objects of
/// that limit to other type, whose graphics keep their art. When it is hidden, type of that kind that
/// shows becomes outlines.
#[test]
fn type_past_the_graphics_limit_leaves_the_limit_to_other_type() {
    for hidden in [false, true] {
        let mut d = Document::new(200.0, 200.0);
        let dot = square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
        add_symbol(&mut d, "Dot", dot);
        let dots = (0..100).map(|_| square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK)).collect();
        let art = group(&mut d, dots);
        add_symbol(&mut d, "Dots", art);
        let large = label(&mut d, "A", (20.0, 60.0), Color::BLACK);
        let mut large = turned_on_a_plane(with_graphics(large, &["Dots"]));
        large.visible = !hidden;
        let other = with_graphics(label(&mut d, "B", (20.0, 160.0), Color::BLACK), &["Dot"]);
        let other = if hidden { turned_on_a_plane(other) } else { other };
        let large_id = large.id;
        add(&mut d, large);
        add(&mut d, other);

        let mut out = d.clone();
        let shown = if hidden { vectorcraft_doc::MAX_SYMBOL_NODES } else { 50 };
        super::outlines::TypeOutliner::with_graphics(shown, 50).document(&mut out);
        assert_eq!(count(&out, is_type), 1, "hidden: {hidden}");
        assert!(out.node(large_id).is_some_and(is_type), "hidden: {hidden}");
        assert_eq!(count(&out, |n| matches!(n.kind, NodeKind::SymbolInstance { .. })), 0, "the art of the other graphic, hidden: {hidden}");
    }
}

/// The outlines of type with a text wrap on a perspective plane, turned by a shape effect, have the wrap,
/// also when the type has an inline graphic.
#[test]
fn outlines_of_wrapped_type_on_a_plane_keep_the_wrap() {
    for graphic in [false, true] {
        let mut d = Document::new(200.0, 200.0);
        let dot = square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
        add_symbol(&mut d, "Dot", dot);
        let word = label(&mut d, "Hi", (20.0, 60.0), Color::BLACK);
        let mut word = turned_on_a_plane(with_graphics(word, if graphic { &["Dot"] } else { &[] }));
        word.extras_mut().wrap = Some(TextWrap::default());
        add(&mut d, word);

        let (out, warnings) = outlined(&d);
        assert_eq!(count(&out, is_type), 0, "with a graphic: {graphic}, {warnings:?}");
        assert_eq!(count(&out, |n| n.extras().wrap.is_some()), 1, "with a graphic: {graphic}");
    }
}

/// When no objects are left for inline graphics, type with one on a perspective plane, turned by a shape
/// effect, becomes a region where it is a clipping path whose characters paint nothing. With a fill, the
/// letters that paint stay type.
#[test]
fn clipping_type_that_paints_nothing_becomes_a_region_past_the_graphics_limit() {
    for painted in [false, true] {
        let mut d = Document::new(200.0, 200.0);
        let dot = square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
        add_symbol(&mut d, "Dot", dot);
        let past = label(&mut d, "A", (20.0, 60.0), Color::BLACK);
        let past = turned_on_a_plane(with_graphics(past, &["Dot"]));
        let past_id = past.id;
        add(&mut d, past);
        let mut clip = label(&mut d, "B", (20.0, 160.0), Color::BLACK);
        if !painted {
            let NodeKind::Text(t) = &mut clip.kind else { panic!("type") };
            t.runs[0].style.fill = Paint::None;
        }
        let mut clip = turned_on_a_plane(with_graphics(clip, &["Dot"]));
        clip.set_clipping_path(true);
        let block = square(&mut d, Rect::new(10.0, 100.0, 100.0, 180.0), Color::BLACK);
        let mut art = group(&mut d, vec![clip, block]);
        art.set_clips(true);
        add(&mut d, art);

        let mut out = d.clone();
        super::outlines::TypeOutliner::with_graphics(0, 0).document(&mut out);
        assert!(out.node(past_id).is_some_and(is_type), "painted: {painted}");
        assert_eq!(count(&out, is_type), 1 + usize::from(painted), "painted: {painted}");
    }
}

/// Clipping type that paints as a group stays whole when no objects are left for the inline graphic of one
/// frame, on a perspective plane and turned by a shape effect: its other frame stays type too, and no
/// paint moves out of the clipping path. With objects left, both frames become outlines.
#[test]
fn a_painted_clipping_group_stays_whole_past_the_graphics_limit() {
    for left in [0, vectorcraft_doc::MAX_SYMBOL_NODES] {
        let mut d = Document::new(200.0, 200.0);
        let dot = square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
        add_symbol(&mut d, "Dot", dot);
        let plain = label(&mut d, "A", (20.0, 60.0), Color::BLACK);
        let graphic = label(&mut d, "B", (20.0, 160.0), Color::BLACK);
        let graphic = turned_on_a_plane(with_graphics(graphic, &["Dot"]));
        let mut frames = group(&mut d, vec![plain, graphic]);
        frames.extras_mut().clip_pieces = true;
        let block = square(&mut d, Rect::new(10.0, 10.0, 190.0, 190.0), Color::BLACK);
        let mut art = group(&mut d, vec![frames, block]);
        art.set_clips(true);
        add(&mut d, art);

        let mut out = d.clone();
        let mut outliner = super::outlines::TypeOutliner::with_graphics(left, left);
        outliner.document(&mut out);
        let warnings: Vec<String> = outliner.warnings().collect();
        if left == 0 {
            assert_eq!(out.layers, d.layers, "the clip group is the same");
            assert_eq!(warnings, [HELD]);
        } else {
            assert_eq!(count(&out, is_type), 0, "{warnings:?}");
            assert!(warnings.is_empty(), "{warnings:?}");
        }
    }
}

/// A clipping group with one inline graphic in type that shows and one in hidden type, with objects left
/// only for the first: the group stays type, and other type that shows still becomes outlines.
#[test]
fn hidden_clipping_type_past_the_graphics_limit_leaves_the_limit_to_type_that_shows() {
    let clipping = |d: &mut Document, frames: Vec<Node>| {
        let mut frames = group(d, frames);
        frames.extras_mut().clip_pieces = true;
        let block = square(d, Rect::new(10.0, 10.0, 190.0, 190.0), Color::BLACK);
        let mut art = group(d, vec![frames, block]);
        art.set_clips(true);
        art
    };
    // The other type is on its own, or clips as a group too.
    for clips in [false, true] {
        let mut d = Document::new(200.0, 200.0);
        let dot = square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
        add_symbol(&mut d, "Dot", dot);
        let [shown, mut hidden, other] = [60.0, 110.0, 160.0].map(|y| {
            let n = label(&mut d, "A", (20.0, y), Color::BLACK);
            turned_on_a_plane(with_graphics(n, &["Dot"]))
        });
        hidden.visible = false;
        let other_id = other.id;
        let art = clipping(&mut d, vec![shown, hidden]);
        let art_id = art.id;
        add(&mut d, art);
        let other = if clips { clipping(&mut d, vec![other]) } else { other };
        add(&mut d, other);

        // The least limit that is enough for the other type alone, and so for the frame that shows.
        let mut alone = d.clone();
        alone.remove(art_id).unwrap();
        let enough = |shown: &u64| {
            let mut out = alone.clone();
            super::outlines::TypeOutliner::with_graphics(*shown, 0).document(&mut out);
            count(&out, is_type) == 0
        };
        let needed = (1..100).find(enough).expect("100 objects are enough for one letter and one square");

        let mut out = d.clone();
        super::outlines::TypeOutliner::with_graphics(needed, 0).document(&mut out);
        assert_eq!(out.node(art_id), d.node(art_id), "the clip group is the same, the other type clips: {clips}");
        assert!(!out.node(other_id).is_some_and(is_type), "the other type becomes outlines, it clips: {clips}");
    }
}

/// Type with inline graphics in an opacity mask that does not show takes no objects from the limit of the
/// type that shows: the mask of a hidden object, of an object in a hidden group, and of an object in the
/// mask of a hidden object, those of such objects at 0% opacity, and a disabled mask. The type in the
/// mask after it becomes outlines.
#[test]
fn type_in_masks_that_do_not_show_leaves_the_graphics_limit_to_type_that_does() {
    let at_no_opacity = ["object at 0%", "group at 0%", "mask in a mask at 0%"];
    for case in ["object", "group", "mask in a mask", "disabled mask"].into_iter().chain(at_no_opacity) {
        let mut d = Document::new(200.0, 200.0);
        let dot = square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
        add_symbol(&mut d, "Dot", dot);
        let dots = (0..100).map(|_| square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK)).collect();
        let art = group(&mut d, dots);
        add_symbol(&mut d, "Dots", art);
        let large = label(&mut d, "A", (20.0, 60.0), Color::BLACK);
        let large = turned_on_a_plane(with_graphics(large, &["Dots"]));
        let small = label(&mut d, "B", (20.0, 160.0), Color::BLACK);
        let small = turned_on_a_plane(with_graphics(small, &["Dot"]));
        let large_id = large.id;

        let block = square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), Color::BLACK);
        let mut unseen = masked(block, large);
        if case.starts_with("mask in a mask") {
            let block = square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), Color::BLACK);
            unseen = masked(block, unseen);
        }
        if case.starts_with("group") {
            unseen = group(&mut d, vec![unseen]);
        }
        if case == "disabled mask" {
            unseen.extras_mut().mask.as_mut().unwrap().disabled = true;
        } else if at_no_opacity.contains(&case) {
            unseen.opacity = 0.0;
        } else {
            unseen.visible = false;
        }
        add(&mut d, unseen);
        let block = square(&mut d, Rect::new(0.0, 100.0, 100.0, 200.0), Color::BLACK);
        add(&mut d, masked(block, small));

        let mut out = d.clone();
        super::outlines::TypeOutliner::with_graphics(90, 90).document(&mut out);
        assert_eq!(count(&out, |n| is_type(n) && n.id == large_id), 1, "{case}: the type past the limit");
        assert_eq!(count(&out, is_type), 1, "{case}: the type that shows");
    }
}

/// An enabled opacity mask draws the root of its art also when that is hidden, so type with inline
/// graphics that is that root, is in it or is in a mask of it takes from the limit of the type that
/// shows.
#[test]
fn type_in_mask_art_with_a_hidden_root_takes_from_the_limit_of_type_that_shows() {
    for case in ["the root", "in the root", "in a mask of the root"] {
        let mut d = Document::new(200.0, 200.0);
        let dot = square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
        add_symbol(&mut d, "Dot", dot);
        let word = label(&mut d, "A", (20.0, 60.0), Color::BLACK);
        let word = turned_on_a_plane(with_graphics(word, &["Dot"]));
        let mut root = match case {
            "the root" => word,
            "in the root" => group(&mut d, vec![word]),
            _ => {
                let inner = square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), Color::BLACK);
                masked(inner, word)
            }
        };
        root.visible = false;
        let block = square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), Color::BLACK);
        add(&mut d, masked(block, root));

        let mut out = d.clone();
        super::outlines::TypeOutliner::with_graphics(vectorcraft_doc::MAX_SYMBOL_NODES, 0).document(&mut out);
        assert_eq!(count(&d, is_type), 1, "{case}");
        assert_eq!(count(&out, is_type), 0, "{case}");
    }
}

/// The opacity mask of an object at 0% opacity, or of an object in a group that is, takes from the limit of
/// the type that shows only where the mask still changes the page. On a knockout page and in a knockout
/// group, a group at 0% opacity removes the art below it as the masks of its members shape it, and an
/// object without its own mask. The fill of a group takes the shapes of its members without their masks.
/// The art of a pattern that is being edited is drawn apart from a knockout page. With no objects left in
/// that limit, the type stays type.
#[test]
fn type_in_masks_at_no_opacity_shows_where_the_masks_change_the_page() {
    let cases = [
        ("a plain group", [0, 0]),
        ("a knockout page", [0, 1]),
        ("a pattern edited in a knockout page", [0, 0]),
        ("a knockout group", [0, 1]),
        ("a filled group", [0, 0]),
    ];
    for (case, of_member, stays) in cases.into_iter().flat_map(|(case, [own, member])| [(case, false, own), (case, true, member)]) {
        let mut d = Document::new(200.0, 200.0);
        d.page_knockout = case.ends_with("a knockout page");
        if case.starts_with("a pattern") {
            d.patterns.push(PatternDef::new("Tile", vec![]));
            d.pattern_edit = Some(vectorcraft_doc::PatternEdit { pattern: "Tile".into(), layer: d.layers[0].id, original: None });
        }
        let dot = square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
        add_symbol(&mut d, "Dot", dot);
        let word = label(&mut d, "A", (20.0, 60.0), Color::BLACK);
        let word = turned_on_a_plane(with_graphics(word, &["Dot"]));
        let block = square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), Color::BLACK);
        let look = block.appearance.clone();
        let mut unseen = masked(block, word);
        if of_member {
            unseen = group(&mut d, vec![unseen]);
        }
        unseen.opacity = 0.0;
        let mut around = group(&mut d, vec![unseen]);
        match case {
            "a knockout group" => around.knockout = vectorcraft_doc::Knockout::On,
            "a filled group" => around.appearance = look,
            _ => {}
        }
        add(&mut d, around);

        let mut out = d.clone();
        super::outlines::TypeOutliner::with_graphics(0, vectorcraft_doc::MAX_SYMBOL_NODES).document(&mut out);
        assert_eq!(count(&out, is_type), stays, "{case}, the mask of a member: {of_member}");
    }
}

/// On a page that is a knockout group, type at 0% opacity removes the art below it, so with no objects
/// left for the graphics of type that shows it stays type. The art of an opacity mask takes no part in
/// that group, so such type there does not show and becomes outlines. The page keeps its setting.
#[test]
fn type_at_no_opacity_in_mask_art_does_not_show_on_a_knockout_page() {
    for in_mask in [false, true] {
        let mut d = Document::new(200.0, 200.0);
        d.page_knockout = true;
        let dot = square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
        add_symbol(&mut d, "Dot", dot);
        let word = label(&mut d, "A", (20.0, 60.0), Color::BLACK);
        let mut word = turned_on_a_plane(with_graphics(word, &["Dot"]));
        word.opacity = 0.0;
        if in_mask {
            let block = square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), Color::BLACK);
            word = masked(block, word);
        }
        add(&mut d, word);

        let mut out = d.clone();
        super::outlines::TypeOutliner::with_graphics(0, vectorcraft_doc::MAX_SYMBOL_NODES).document(&mut out);
        assert_eq!(count(&out, is_type), usize::from(!in_mask), "in a mask: {in_mask}");
        assert!(out.page_knockout, "in a mask: {in_mask}");
    }
}

/// When the wraps of a symbol are worked out again, as an edit of the symbol does, its area type goes
/// around the same shape as before its type became outlines, also when the group of its objects has a
/// text wrap of its own.
#[test]
fn area_type_of_a_symbol_opened_as_outlines_goes_around_the_same_shape() {
    let around = |d: &Document| {
        let stored = Arc::clone(&d.symbols[0].art);
        let art = vectorcraft_doc::text::resolve_symbol_wrap(&stored, true, |_| {}).unwrap_or(stored);
        let mut found = vec![];
        art.walk(&mut |n| {
            if let NodeKind::Text(t) = &n.kind {
                found.extend(t.wrap.iter().cloned());
            }
        });
        found
    };
    for group_wraps in [false, true] {
        let mut d = Document::new(200.0, 200.0);
        let objects = wrapped_card(&mut d, true, true);
        let mut art = group(&mut d, objects);
        art.extras_mut().wrap = group_wraps.then(TextWrap::default);
        add_symbol(&mut d, "Word", art);
        let before = around(&d);
        assert_eq!(before.len(), 1, "the group wraps: {group_wraps}");

        let (out, warnings) = outlined(&d);
        assert_eq!(around(&out), before, "the group wraps: {group_wraps}");
        assert_eq!(warnings, [HELD], "the group wraps: {group_wraps}");
    }
}

/// Type with an inline graphic stays type in a group with a fill, which paints its letters alone, and in a
/// group that a Pathfinder effect unites in the style of the letters. Without the graphic it becomes
/// outlines there.
#[test]
fn type_with_inline_graphics_in_a_painted_or_united_group_stays_type() {
    for (united, graphic) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut d = Document::new(200.0, 200.0);
        let dot = square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
        add_symbol(&mut d, "Dot", dot);
        let word = label(&mut d, "Hi", (20.0, 60.0), Color::BLACK);
        let word = with_graphics(word, if graphic { &["Dot"] } else { &[] });
        let block = square(&mut d, Rect::new(30.0, 40.0, 60.0, 90.0), Color::BLACK);
        let mut art = group(&mut d, vec![block, word]);
        if united {
            art.appearance.effects.push(Effect { id: "pathfinder.add".into(), params: json!({}), visible: true });
        } else {
            art.appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0).into();
        }
        add(&mut d, art);
        // The fill of the group paints over its members, so black art stands beside it.
        let beside = square(&mut d, Rect::new(150.0, 150.0, 190.0, 190.0), Color::BLACK);
        add(&mut d, beside);

        let (out, warnings) = outlined(&d);
        let what = format!("united: {united}, graphic: {graphic}");
        assert_eq!(count(&out, is_type), usize::from(graphic), "{what}");
        assert_eq!(warnings.is_empty(), !graphic, "{what}: {warnings:?}");
        same_look(&what, &page(&d), &page(&out)).unwrap();
    }
}

/// Area type whose painted frame has a random effect stays type: the id of the type seeds it.
#[test]
fn area_type_with_a_random_effect_on_its_frame_stays_type() {
    let mut d = Document::new(200.0, 200.0);
    let mut word = area(&mut d, "Hello", Rect::new(40.0, 40.0, 120.0, 100.0));
    let NodeKind::Text(t) = &mut word.kind else { panic!("type") };
    let mut paint = Appearance::basic(Paint::solid(Color::rgb(1.0, 1.0, 0.0)), Paint::None, 0.0);
    paint.items[0].effects_mut().push(random());
    t.type_path_paint = Some(Box::new(paint));
    add(&mut d, word);

    let (out, warnings) = outlined(&d);
    assert_eq!(count(&out, is_type), 1);
    assert_eq!(warnings, [HELD]);
}

/// Stroked type in an envelope that is a clipping path becomes the region it clips to, which paints
/// no stroke.
#[test]
fn stroked_type_in_a_clipping_envelope_becomes_its_region() {
    let mut d = Document::new(200.0, 200.0);
    let word = stroked(label(&mut d, "HI", (40.0, 100.0), Color::BLACK));
    let mut clip = bent(&mut d, word);
    clip.set_clipping_path(true);
    let block = square(&mut d, Rect::new(0.0, 0.0, 200.0, 200.0), Color::BLACK);
    let mut art = group(&mut d, vec![clip, block]);
    art.set_clips(true);
    add(&mut d, art);

    let (out, warnings) = outlined(&d);
    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(count(&out, is_type), 0);
    assert_eq!(count(&out, |n| matches!(n.kind, NodeKind::Envelope { .. })), 0, "the region takes the place of the envelope");
    same_look("clipping envelope", &page(&d), &page(&out)).unwrap();
}

/// Type with a random effect or crop marks in a group that is a clipping path becomes its region: the
/// random effect shapes it as it did, and the crop marks take no part in it.
#[test]
fn clipping_type_with_effects_becomes_its_region() {
    for effect in [random(), Effect { id: CROP_MARKS.into(), params: json!({}), visible: true }] {
        let what = effect.id.clone();
        let mut d = Document::new(200.0, 200.0);
        let mut word = label(&mut d, "HI", (60.0, 100.0), Color::BLACK);
        word.appearance.effects.push(effect);
        let mut clip = group(&mut d, vec![word]);
        clip.set_clipping_path(true);
        let block = square(&mut d, Rect::new(0.0, 0.0, 200.0, 200.0), Color::BLACK);
        let mut art = group(&mut d, vec![clip, block]);
        art.set_clips(true);
        add(&mut d, art);

        let (out, warnings) = outlined(&d);
        assert_eq!(warnings, Vec::<String>::new(), "{what}");
        assert_eq!(count(&out, is_type), 0, "{what}");
        same_look(&what, &page(&d), &page(&out)).unwrap();
    }
}

/// In a symbol, type with a shape effect in a clipping path stays type, and so does such type in a
/// clipping path that a Mirror Repeat copies: the effect works on the letters where each copy has
/// them. Without the effect the type becomes its region there.
#[test]
fn clipping_type_with_a_shape_effect_in_copied_art_stays_type() {
    for (in_symbol, shaped) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut d = Document::new(200.0, 200.0);
        let mut word = label(&mut d, "HI", (10.0, 60.0), Color::BLACK);
        if shaped {
            word.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true });
        }
        let mut clip = group(&mut d, vec![word]);
        clip.set_clipping_path(true);
        let block = square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), Color::BLACK);
        let mut art = group(&mut d, vec![clip, block]);
        art.set_clips(true);
        let d = if in_symbol {
            with_word(d, art, Affine::scale(1.5))
        } else {
            let copies = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::mirror(vec![Arc::new(art)], 90.0, 10.0)));
            add(&mut d, copies);
            d
        };

        let (out, warnings) = outlined(&d);
        let what = format!("in a symbol: {in_symbol}, shaped: {shaped}");
        assert_eq!(count(&out, is_type), usize::from(shaped), "{what}");
        assert_eq!(warnings.is_empty(), !shaped, "{what}: {warnings:?}");
        same_look(&what, &page(&d), &page(&out)).unwrap();
    }
}

/// Two words in an envelope that is a clipping path stay type when one of them does, for its shape
/// effect in a symbol or in a Mirror Repeat: the envelope becomes one region with both of them. Without
/// the effect it does.
#[test]
fn type_beside_type_that_stays_in_a_clipping_envelope_stays_type() {
    for (in_symbol, shaped) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut d = Document::new(200.0, 200.0);
        let mut word = label(&mut d, "HI", (10.0, 40.0), Color::BLACK);
        if shaped {
            word.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true });
        }
        let beside = label(&mut d, "HO", (10.0, 90.0), Color::BLACK);
        let words = group(&mut d, vec![word, beside]);
        let mut clip = bent(&mut d, words);
        clip.set_clipping_path(true);
        let block = square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), Color::BLACK);
        let mut art = group(&mut d, vec![clip, block]);
        art.set_clips(true);
        let d = if in_symbol {
            with_word(d, art, Affine::scale(1.5))
        } else {
            let copies = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::mirror(vec![Arc::new(art)], 90.0, 10.0)));
            add(&mut d, copies);
            d
        };

        let (out, warnings) = outlined(&d);
        let what = format!("in a symbol: {in_symbol}, shaped: {shaped}");
        assert_eq!(count(&out, is_type), if shaped { 2 } else { 0 }, "{what}");
        assert_eq!(count(&out, |n| matches!(n.kind, NodeKind::Envelope { .. })), usize::from(shaped), "{what}");
        assert_eq!(warnings.is_empty(), !shaped, "{what}: {warnings:?}");
    }
}

/// In a symbol, words that share an id, each beside another word in an envelope that is a clipping path,
/// tie the two envelopes together: the shape effect of one word keeps all four type, whichever envelope
/// comes first.
#[test]
fn clipping_envelopes_with_type_of_one_id_stay_together() {
    for shaped in [0, 1] {
        let mut d = Document::new(200.0, 200.0);
        let twin = label(&mut d, "HO", (10.0, 90.0), Color::BLACK);
        let mut parts = vec![];
        for i in [0, 1] {
            let mut word = label(&mut d, "HI", (10.0, 40.0), Color::BLACK);
            if i == shaped {
                word.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true });
            }
            let words = group(&mut d, vec![word, twin.clone()]);
            let mut clip = bent(&mut d, words);
            clip.set_clipping_path(true);
            let block = square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), Color::BLACK);
            let mut art = group(&mut d, vec![clip, block]);
            art.set_clips(true);
            parts.push(art);
        }
        let art = group(&mut d, parts);
        let d = with_word(d, art, Affine::IDENTITY);

        let (out, warnings) = outlined(&d);
        assert_eq!(count(&out, is_type), 4, "the shape effect in envelope {shaped}");
        assert_eq!(warnings, [HELD], "the shape effect in envelope {shaped}");
    }
}

/// Type of two colors with a 3D effect, its own or that of the group around it, stays type: the effect
/// paints all of its characters like the first ones.
#[test]
fn type_with_a_3d_effect_stays_type() {
    let extrude = || Effect { id: EXTRUDE.into(), params: json!({"depth": 10}), visible: true };
    for on_group in [false, true] {
        let mut d = Document::new(200.0, 200.0);
        let mut word = label(&mut d, "Hi", (60.0, 100.0), Color::BLACK);
        let NodeKind::Text(t) = &mut word.kind else { panic!("type") };
        let style = CharStyle { fill: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), ..t.runs[0].style.clone() };
        t.runs.push(TextRun::new("lo", style));
        if !on_group {
            word.appearance.effects.push(extrude());
        }
        let mut art = group(&mut d, vec![word]);
        if on_group {
            art.appearance.effects.push(extrude());
        }
        add(&mut d, art);

        let (out, warnings) = outlined(&d);
        assert_eq!(count(&out, is_type), 1, "on the group: {on_group}");
        assert_eq!(warnings, [HELD], "on the group: {on_group}");
    }
}

/// When a frame of a story stays type, the story's other frames do too, and keep their thread. Type
/// outside the story becomes outlines, also where a damaged file gives two objects one id.
#[test]
fn a_story_with_a_frame_that_stays_type_stays_whole() {
    let mut d = Document::new(200.0, 200.0);
    let frames = [10.0, 110.0].map(|x| {
        let mut frame = area(&mut d, "The quick brown fox jumps over the lazy dog", Rect::new(x, 10.0, x + 80.0, 40.0));
        if x > 100.0 {
            frame.appearance.effects.push(random());
        }
        let id = frame.id;
        add(&mut d, frame);
        id
    });
    d.text_threads = vec![frames.to_vec()];
    let plain = label(&mut d, "Plain", (20.0, 180.0), Color::BLACK);
    add(&mut d, plain);

    let (out, warnings) = outlined(&d);
    assert_eq!(count(&out, is_type), 2);
    assert_eq!(out.text_threads, [frames.to_vec()]);
    assert_eq!(count(&out, |n| n.extras().type_outlines), 1, "the type outside the story");
    assert_eq!(warnings, [HELD]);

    let twin = d.layers[0].children().unwrap().last().unwrap().as_ref().clone();
    let children = Arc::make_mut(&mut d.layers[0]).children_mut().unwrap();
    children.push(Arc::new(twin));
    let (out, warnings) = outlined(&d);
    assert_eq!(count(&out, is_type), 2, "the frames, with a repeated id");
    assert!(frames.iter().all(|id| out.node(*id).is_some_and(is_type)), "the frames, with a repeated id");
    assert_eq!(out.text_threads, [frames.to_vec()], "with a repeated id");
    assert_eq!(count(&out, |n| n.extras().type_outlines), 2, "both objects outside the story");
    assert_eq!(warnings, [HELD], "with a repeated id");
}

/// Type with inline graphics, in a layer and in an opacity mask there, becomes outlines with the art
/// of the graphics after its letters, in their order: a symbol with hidden art, and one that shows
/// the first with an effect.
#[test]
fn type_with_inline_graphics_becomes_outlines_with_their_art() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    for in_mask in [false, true] {
        let mut d = Document::new(200.0, 200.0);
        let dot = square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), red);
        let mut hidden = square(&mut d, Rect::new(2.0, 2.0, 8.0, 8.0), Color::WHITE);
        hidden.visible = false;
        let art = group(&mut d, vec![dot, hidden]);
        add_symbol(&mut d, "Dot", art);
        let mut inner = instance(&mut d, "Dot", 0.0, 0.0);
        inner.appearance.effects.push(turn(true));
        let art = group(&mut d, vec![inner]);
        add_symbol(&mut d, "Turned", art);
        let word = with_graphics(label(&mut d, "Hi", (20.0, 100.0), if in_mask { Color::WHITE } else { Color::BLACK }), &["Dot", "Turned"]);
        if in_mask {
            let block = square(&mut d, Rect::new(0.0, 0.0, 200.0, 200.0), Color::BLACK);
            add(&mut d, masked(block, word));
        } else {
            add(&mut d, word);
        }

        let (out, warnings) = outlined(&d);
        assert_eq!(warnings, Vec::<String>::new(), "in a mask: {in_mask}");
        assert_eq!(count(&out, is_type), 0, "in a mask: {in_mask}");
        assert_eq!(out.symbols, d.symbols);
        let mut groups = vec![];
        for layer in &out.layers {
            walk_with_masks(layer, &mut |n| groups.extend(n.extras().type_outlines.then(|| n.clone())));
        }
        let [outlines] = &groups[..] else { panic!("one group of outlines: {groups:?}") };
        // Where the red art of each member starts.
        let mut starts = vec![];
        for member in outlines.children().unwrap() {
            let mut at = None;
            member.walk(&mut |n| {
                assert!(!matches!(n.kind, NodeKind::SymbolInstance { .. }), "the art, not an instance");
                if n.visible && n.appearance.fill().is_some_and(|fill| fill.paint == Paint::solid(red)) {
                    at = n.geometric_bounds().map(|b| b.x0);
                }
            });
            starts.push(at);
        }
        let [.., None, Some(first), Some(second)] = starts[..] else { panic!("the letters, then the graphics: {starts:?}") };
        assert!(first < second, "{starts:?}");
        same_look("graphics", &page(&d), &page(&out)).unwrap();
    }
}

/// Type stays type when the art of its inline graphic has a random effect, also in a symbol that the
/// graphic's symbol shows, and when the type has a shape effect, which leaves the graphic out of the
/// box it works on.
#[test]
fn type_with_random_inline_graphics_or_a_shape_effect_stays_type() {
    for what in ["random", "random in a nested symbol", "shape effect"] {
        let mut d = Document::new(200.0, 200.0);
        let mut dot = square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
        if what != "shape effect" {
            dot.appearance.effects.push(random());
        }
        add_symbol(&mut d, "Dot", dot);
        let inner = instance(&mut d, "Dot", 0.0, 0.0);
        let art = group(&mut d, vec![inner]);
        add_symbol(&mut d, "Nest", art);
        let symbol = if what == "random in a nested symbol" { "Nest" } else { "Dot" };
        let mut word = with_graphics(label(&mut d, "Hi", (60.0, 100.0), Color::BLACK), &[symbol]);
        if what == "shape effect" {
            word.appearance.effects.push(turn(true));
        }
        add(&mut d, word);

        let (out, warnings) = outlined(&d);
        assert_eq!(out.layers, d.layers, "{what}");
        assert_eq!(warnings, [HELD], "{what}");
    }
}

/// An Art brush leaves type out and bends paths, so its type stays type.
#[test]
fn type_in_an_art_brush_stays_type() {
    let mut d = Document::new(200.0, 200.0);
    let art = label(&mut d, "Hi", (0.0, 40.0), Color::BLACK);
    let brush = Brush { name: "Ribbon".into(), kind: BrushKind::Art(ArtBrush { art, ..ArtBrush::default() }) };
    d.unknown.insert(vectorcraft_brush::DOC_KEY.into(), json!([brush]));
    let (out, warnings) = outlined(&d);
    assert_eq!(out.unknown, d.unknown);
    assert_eq!(warnings, [HELD]);
}

/// Type that shows an inline graphic, type in a live Repeat, which spaces its copies by the type's
/// box, and the total of a column design stay type.
#[test]
fn type_with_graphics_repeated_type_and_totals_stay_type() {
    let mut d = Document::new(200.0, 200.0);
    let dot = square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
    add_symbol(&mut d, "Dot", dot);
    let mut art = label(&mut d, "Hi", (0.0, 40.0), Color::BLACK);
    let NodeKind::Text(t) = &mut art.kind else { panic!("type") };
    let style = t.runs[0].style.clone();
    t.runs.push(TextRun::inline(InlineArt { symbol: "Dot".into(), scale: 1.0, baseline_shift: 0.0, bounds: None }, style));
    let graphic = with_word(d, art, Affine::translate((20.0, 20.0)));

    let mut d = Document::new(200.0, 200.0);
    let word = Arc::new(label(&mut d, "ace", (10.0, 40.0), Color::WHITE));
    let copies = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![word], 5.0, 5.0)));
    let block = square(&mut d, Rect::new(0.0, 0.0, 200.0, 200.0), Color::BLACK);
    add(&mut d, masked(block, copies));
    let repeated = d;

    let mut d = Document::new(200.0, 200.0);
    let back = square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), Color::BLACK);
    let total = label(&mut d, "%00", (10.0, 60.0), Color::WHITE);
    let art = Arc::new(group(&mut d, vec![back, total]));
    d.graph_designs.push(GraphDesign { name: "Coin".into(), art });
    let block = square(&mut d, Rect::new(0.0, 0.0, 50.0, 50.0), Color::BLACK);
    add(&mut d, block);
    let design = d;

    for (what, d) in [("graphic", graphic), ("repeat", repeated), ("total", design)] {
        let (out, warnings) = outlined(&d);
        assert_eq!(count(&out, is_type), 1, "{what}");
        assert_eq!(warnings, [HELD], "{what}");
        same_look(what, &page(&d), &page(&out)).unwrap();
    }
}

/// Type in the clipping paths of symbols' art past the limit on live objects stays type, with the
/// one warning the layers' type gives.
#[test]
fn clipping_type_past_the_object_limit_in_symbols_gives_one_warning() {
    let _fonts = crate::adding_fonts();
    let clip = crate::tests_typeclip::type_clips().into_iter().find(|c| c.name.contains("repeat")).unwrap();
    let mut d = clip.session.doc().unwrap().doc.as_ref().clone();
    let art = d.remove(clip.mask).unwrap();
    for name in ["One", "Two"] {
        let art = d.reid(&art);
        add_symbol(&mut d, name, art);
    }
    let (out, warnings) = vectorcraft_doc::live::with_generation_budget(1, || outlined(&d));
    assert_eq!(warnings, [TOO_MANY]);
    assert_eq!(count(&out, is_type), 2, "the repeats keep their type");
}
