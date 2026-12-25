//! A document opened or placed with its type as outlines holds no live type in its opacity masks
//! and definitions either, and draws as it did.

use std::collections::BTreeMap;
use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::json;
use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Scatter};
use vectorcraft_color::{Color, Gradient, GradientPaint, Paint};
use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{
    Appearance, CharStyle, Document, Effect, GraphDesign, InlineArt, Node, NodeId, NodeKind, OpacityMask, PatternDef, RepeatSpec, Symbol,
    SymbolNineSlice, SymbolOverride, TextObject, TextRun,
};
use vectorcraft_render::effects::CROP_MARKS;
use vectorcraft_render::{Rendered, Renderer};

use super::load::outlined_if_asked;
use super::*;
use crate::tests_typeclip::same_look;

const HELD: &str =
    "type in an opacity mask, symbol, graph design, pattern or brush that would look different as outlines was not converted to outlines";
const TOO_MANY: &str = "type in a clipping path that makes too many objects was not converted to outlines";

fn is_type(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Text(_))
}

/// Point type at (`x`, `y`), 40 pt.
fn label(d: &mut Document, text: &str, (x, y): (f64, f64), color: Color) -> Node {
    let style = CharStyle { size: 40.0, fill: Paint::solid(color), ..CharStyle::default() };
    Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(x, y), text, style))))
}

fn square(d: &mut Document, r: Rect, color: Color) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(color), Paint::None, 0.0))
}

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

fn masked(n: Node, art: Node) -> Node {
    n.with_mask(Some(Box::new(OpacityMask::new(art, true))))
}

fn add(d: &mut Document, n: Node) {
    let layer = d.layers[0].id;
    d.insert(Some(layer), usize::MAX, n).unwrap();
}

fn add_symbol(d: &mut Document, name: &str, art: Node) {
    d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
}

fn instance(d: &mut Document, name: &str, x: f64, y: f64) -> Node {
    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::translate((x, y)) })
}

/// `d` opened with its type as outlines, and the notes on it.
fn outlined(d: &Document) -> (Document, Vec<String>) {
    let opts = LoadOptions { text_as: vectorcraft_pdf::TextAs::Outlines, ..Default::default() };
    outlined_if_asked(d.clone(), vec![], &opts)
}

/// How many objects of `d`'s art, opacity masks included, `wants` holds for.
fn count(d: &Document, wants: impl Fn(&Node) -> bool) -> usize {
    let mut found = 0;
    for root in d.art_roots() {
        walk_with_masks(root, &mut |n| found += usize::from(wants(n)));
    }
    found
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
/// outlines, and each definition keeps its name and its size.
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
    let scatter = Scatter { art: card(&mut d), ..Scatter::default() };
    let brush = Brush { name: "Stamp".into(), kind: BrushKind::Scatter(scatter) };
    d.unknown.insert(vectorcraft_brush::DOC_KEY.into(), json!([brush]));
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
    let library = vectorcraft_brush::parse_library(&out.unknown[vectorcraft_brush::DOC_KEY]);
    let [stamp] = &library[..] else { panic!("one brush: {library:?}") };
    assert_eq!(stamp.name, "Stamp");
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

/// A `.ai` saved without PDF compatibility placed with its type as outlines brings no live type
/// in the opacity masks and symbols it uses.
#[test]
fn an_ai_without_pdf_part_places_its_masks_and_symbols_with_type_as_outlines() {
    let mut d = Document::new(200.0, 200.0);
    let art = label(&mut d, "Hi", (0.0, 40.0), Color::BLACK);
    add_symbol(&mut d, "Word", art);
    let word = instance(&mut d, "Word", 20.0, 20.0);
    add(&mut d, word);
    let art = label(&mut d, "MASK", (20.0, 170.0), Color::WHITE);
    let block = square(&mut d, Rect::new(0.0, 100.0, 200.0, 200.0), Color::BLACK);
    add(&mut d, masked(block, art));
    let file = encode_all(&d, "ai", &json!({"pdfCompatible": false})).unwrap().files.remove(0).1;
    let data = vectorcraft_format::base64_encode(&file);

    let place = |text_as: &str| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let r = s.execute("file.place", &json!({"name": "word.ai", "dataBase64": data, "link": false, "textAs": text_as})).unwrap();
        let id = NodeId(r["ids"][0].as_u64().unwrap());
        let doc = Document::clone(&s.doc().unwrap().doc);
        assert!(doc.node(id).is_some(), "{r}");
        doc
    };
    assert_eq!(count(&place("text"), is_type), 2);
    let placed = place("outlines");
    assert_eq!(count(&placed, is_type), 0, "no type left");
    assert_eq!(count(&placed, |n| n.extras().type_outlines), 2, "the outlines are there");
    assert!(placed.symbols.iter().any(|s| s.name == "Word"), "the symbol is still a definition");
}
