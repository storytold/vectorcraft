//! Overprint per fill and stroke (`object.setOverprint`, `attributes.info`), its preview, the
//! legacy Overprint Black list, and Edit → Edit Colors → Overprint Black.

use std::sync::Arc;

use craft_geom::Affine;
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeKind};
use vectorcraft_render::{RenderOptions, Renderer};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s
}

/// A CMYK colour param (percentages).
fn ink(c: u8, m: u8, y: u8, k: u8) -> Value {
    json!({"c": c, "m": m, "y": y, "k": k})
}
fn cyan_ink() -> Value {
    ink(100, 0, 0, 0)
}
fn yellow_ink() -> Value {
    ink(0, 0, 100, 0)
}
fn black_ink() -> Value {
    ink(0, 0, 0, 100)
}

/// A rectangle with this fill and stroke (`None`: no stroke) of weight `weight`.
fn rect(s: &mut Session, xywh: [f64; 4], fill: Value, stroke: Option<Value>, weight: f64) -> NodeId {
    let [x, y, width, height] = xywh;
    let id = NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": width, "height": height})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": fill})).unwrap();
    match stroke {
        Some(c) => {
            s.execute("paint.setStroke", &json!({"ids": [id.0], "color": c})).unwrap();
            s.execute("stroke.set", &json!({"ids": [id.0], "weight": weight})).unwrap();
        }
        None => {
            s.execute("paint.setStroke", &json!({"ids": [id.0], "none": true})).unwrap();
        }
    }
    id
}

fn pixel(doc: &Document, preview: bool, x: u32, y: u32) -> [u8; 4] {
    let mut r = Renderer::new();
    r.threads = 0;
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), overprint_preview: preview, ..Default::default() };
    r.render(doc, 100, 100, Affine::IDENTITY, &opts).pixel(x, y)
}

fn green(p: [u8; 4]) -> bool {
    p[1] as i32 > p[0] as i32 + 60 && p[1] as i32 > p[2] as i32 + 60
}

fn cyan(p: [u8; 4]) -> bool {
    p[2] as i32 > p[0] as i32 + 60 && p[2] > 150 && !green(p)
}

fn node(s: &Session, id: NodeId) -> &Node {
    s.doc().unwrap().doc.node(id).unwrap()
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

#[test]
fn cyan_stroke_overprinting_yellow_previews_green_under_the_stroke_only() {
    let mut s = session();
    rect(&mut s, [0.0, 0.0, 100.0, 100.0], yellow_ink(), None, 0.0);
    let c = rect(&mut s, [20.0, 20.0, 60.0, 60.0], cyan_ink(), Some(cyan_ink()), 10.0);
    let r = s.execute("object.setOverprint", &json!({"stroke": true, "ids": [c.0]})).unwrap();
    assert_eq!(r["changed"], 1);
    let a = node(&s, c).appearance.clone();
    assert!(a.stroke().unwrap().overprint && !a.fill().unwrap().overprint);

    let doc = s.doc().unwrap().doc.clone();
    // The outer half of the stroke lies over yellow only; the fill knocks out.
    let (stroke, fill) = ((17, 50), (50, 50));
    assert!(cyan(pixel(&doc, false, stroke.0, stroke.1)), "no preview: the stroke knocks out {:?}", pixel(&doc, false, stroke.0, stroke.1));
    assert!(green(pixel(&doc, true, stroke.0, stroke.1)), "overprint preview: cyan over yellow {:?}", pixel(&doc, true, stroke.0, stroke.1));
    assert!(cyan(pixel(&doc, true, fill.0, fill.1)), "the fill still knocks out {:?}", pixel(&doc, true, fill.0, fill.1));
    // Separations Preview implies overprint preview.
    let mut r = Renderer::new();
    r.threads = 0;
    let seps = vectorcraft_render::proof::ProofSetup { separations: Some(vec!["Yellow".into()]), ..Default::default() };
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), proof: Some(seps), ..Default::default() };
    let px = r.render(&doc, 100, 100, Affine::IDENTITY, &opts).pixel(stroke.0, stroke.1);
    assert!(px[0] < 100, "the yellow plate keeps its ink under the overprinting stroke: {px:?}");
    let px = r.render(&doc, 100, 100, Affine::IDENTITY, &opts).pixel(fill.0, fill.1);
    assert!(px[0] > 200, "and is knocked out under the fill: {px:?}");
}

#[test]
fn set_overprint_is_one_undo_step_and_reports_through_attributes_info() {
    let mut s = session();
    let a = rect(&mut s, [0.0, 0.0, 10.0, 10.0], cyan_ink(), Some(black_ink()), 1.0);
    let b = rect(&mut s, [20.0, 0.0, 10.0, 10.0], cyan_ink(), Some(black_ink()), 1.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let info = s.execute("attributes.info", &json!({})).unwrap();
    assert_eq!((info["overprintFill"].clone(), info["overprintStroke"].clone()), (json!(false), json!(false)));
    assert_eq!(info["ids"], json!([a.0, b.0]));

    let before = undo_len(&s);
    s.execute("object.setOverprint", &json!({"fill": true, "stroke": true, "ids": [a.0]})).unwrap();
    assert_eq!(undo_len(&s), before + 1, "fill and stroke in one step");
    let info = s.execute("attributes.info", &json!({})).unwrap();
    assert_eq!((info["overprintFill"].clone(), info["overprintStroke"].clone()), (Value::Null, Value::Null), "mixed");
    assert_eq!(s.attributes_info().overprint_fill, None);
    let info = s.execute("attributes.info", &json!({"ids": [a.0]})).unwrap();
    assert_eq!((info["overprintFill"].clone(), info["overprintStroke"].clone()), (json!(true), json!(true)));

    let r = s.execute("object.setOverprint", &json!({"fill": true, "ids": [a.0]})).unwrap();
    assert_eq!((r["changed"].clone(), undo_len(&s)), (json!(0), before + 1), "no change, no undo step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!node(&s, a).has_overprint());

    assert!(s.execute("object.setOverprint", &json!({"ids": [a.0]})).is_err(), "needs fill or stroke");
    assert!(s.execute("object.setOverprint", &json!({"fill": "yes", "ids": [a.0]})).is_err());
}

/// The Attributes panel's values tell objects whose overprint settings differ from targets with nothing to overprint:
/// no selection, or an object without a stroke.
#[test]
fn attributes_info_tells_differing_overprint_from_nothing_to_overprint() {
    let mut s = session();
    let a = rect(&mut s, [0.0, 0.0, 10.0, 10.0], cyan_ink(), Some(black_ink()), 1.0);
    let b = rect(&mut s, [20.0, 0.0, 10.0, 10.0], cyan_ink(), Some(black_ink()), 1.0);
    s.execute("object.setOverprint", &json!({"fill": true, "stroke": true, "ids": [a.0]})).unwrap();
    let values = |s: &Session| {
        let i = s.attributes_info();
        [(i.overprint_fill, i.overprint_fill_differs), (i.overprint_stroke, i.overprint_stroke_differs)]
    };
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    assert_eq!(values(&s), [(None, true); 2], "one overprints and the other does not");
    s.execute("select.set", &json!({"ids": []})).unwrap();
    assert_eq!(values(&s), [(None, false); 2], "nothing is selected");
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    assert_eq!(values(&s), [(Some(true), false); 2], "one object has one value");
    let stroke = node(&s, a).appearance.items.iter().position(|i| !i.is_fill()).unwrap();
    s.execute("appearance.removeItem", &json!({"index": stroke, "ids": [a.0]})).unwrap();
    assert_eq!(values(&s), [(Some(true), false), (None, false)], "no stroke is left to overprint");
    // The stroke of the other object is the only one there is, so nothing differs from it.
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    assert_eq!(values(&s), [(None, true), (Some(false), false)]);
}

#[test]
fn set_overprint_reaches_groups_items_and_type() {
    let mut s = session();
    let a = rect(&mut s, [0.0, 0.0, 10.0, 10.0], cyan_ink(), Some(black_ink()), 1.0);
    let b = rect(&mut s, [20.0, 0.0, 10.0, 10.0], cyan_ink(), None, 0.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("object.setOverprint", &json!({"fill": true, "ids": [g.0]})).unwrap();
    assert!(node(&s, a).appearance.fill().unwrap().overprint && node(&s, b).appearance.fill().unwrap().overprint, "a group's contents");

    // An explicit appearance item: only that one.
    s.execute("appearance.addFill", &json!({"ids": [a.0]})).unwrap();
    let items = node(&s, a).appearance.items.len();
    let fills: Vec<usize> = (0..items).filter(|i| node(&s, a).appearance.items[*i].is_fill()).collect();
    s.execute("object.setOverprint", &json!({"fill": false, "ids": [a.0]})).unwrap();
    s.execute("object.setOverprint", &json!({"fill": true, "item": fills[0], "ids": [a.0]})).unwrap();
    let ov: Vec<bool> = fills.iter().map(|i| node(&s, a).appearance.items[*i].overprint()).collect();
    assert_eq!(ov, [true, false]);
    let stroke = (0..items).find(|i| !node(&s, a).appearance.items[*i].is_fill()).unwrap();
    assert!(s.execute("object.setOverprint", &json!({"fill": true, "item": stroke, "ids": [a.0]})).is_err(), "not a fill");

    // Type: its characters.
    let t = NodeId(s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hi"})).unwrap()["id"].as_u64().unwrap());
    s.execute("object.setOverprint", &json!({"fill": true, "ids": [t.0]})).unwrap();
    let NodeKind::Text(tx) = &node(&s, t).kind else { panic!() };
    assert!(tx.runs.iter().all(|r| r.style.overprint_fill && !r.style.overprint_stroke));
    assert_eq!(s.execute("attributes.info", &json!({"ids": [t.0]})).unwrap()["overprintFill"], true);
}

#[test]
fn overprinting_type_previews_through() {
    let mut s = session();
    rect(&mut s, [0.0, 0.0, 100.0, 100.0], yellow_ink(), None, 0.0);
    let t = NodeId(s.execute("text.create", &json!({"x": 5, "y": 90, "text": "H", "size": 90})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"ids": [t.0], "color": cyan_ink()})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let b = vectorcraft_render::Renderer::new().render(&doc, 100, 100, Affine::IDENTITY, &RenderOptions::default());
    // A pixel the glyph covers.
    let (x, y) = (0..100u32).flat_map(|y| (0..100u32).map(move |x| (x, y))).find(|&(x, y)| cyan(b.pixel(x, y))).expect("the glyph draws");
    s.execute("object.setOverprint", &json!({"fill": true, "ids": [t.0]})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    assert!(cyan(pixel(&doc, false, x, y)) && green(pixel(&doc, true, x, y)), "{:?}", pixel(&doc, true, x, y));
}

#[test]
fn old_documents_with_an_overprint_black_list_still_preview() {
    let mut s = session();
    rect(&mut s, [0.0, 0.0, 100.0, 100.0], cyan_ink(), None, 0.0);
    let k = rect(&mut s, [25.0, 25.0, 50.0, 50.0], black_ink(), Some(cyan_ink()), 1.0);
    // How older versions stored Overprint Black.
    let mut old = (*s.doc().unwrap().doc).clone();
    old.unknown.insert("overprintBlack".into(), json!([k.0]));
    let bytes = vectorcraft_format::save(&old, false);
    let text = String::from_utf8(bytes.clone()).unwrap();
    assert!(text.contains("\"overprintBlack\"") && !text.contains("\"overprint\""));

    let doc = vectorcraft_format::load(&bytes).unwrap();
    assert!(!doc.unknown.contains_key("overprintBlack"), "migrated on load");
    let n = doc.node(k).unwrap();
    assert!(n.appearance.fill().unwrap().overprint && !n.appearance.stroke().unwrap().overprint, "the black fill, not the cyan stroke");
    let over = pixel(&doc, true, 50, 50);
    assert!(over[2] as i32 > over[0] as i32 + 10 && over[2] <= 128, "black overprints the cyan: {over:?}");
    let knock = pixel(&doc, false, 50, 50);
    assert!((knock[0] as i32 - knock[2] as i32).abs() < 8, "knockout without the preview: {knock:?}");

    // The flags round-trip through the native format.
    let back = vectorcraft_format::load(&vectorcraft_format::save(&doc, false)).unwrap();
    assert_eq!(back.node(k).unwrap().appearance, n.appearance);
}

fn overprints(s: &Session, id: NodeId) -> (bool, bool) {
    let a = &node(s, id).appearance;
    (a.fill().unwrap().overprint, a.stroke().unwrap().overprint)
}

/// Overprint Black refuses a switch or `percentage` of the wrong type, which it would otherwise
/// replace with the default: `{"fill": "false"}` marked the fills.
#[test]
fn overprint_black_refuses_a_param_of_the_wrong_type() {
    let mut s = session();
    let k = rect(&mut s, [0.0, 0.0, 10.0, 10.0], black_ink(), Some(black_ink()), 1.0);
    let before = undo_len(&s);
    for (p, want) in [
        (json!({"ids": [k.0], "fill": "false"}), "`fill` must be true or false"),
        (json!({"ids": [k.0], "stroke": 0}), "`stroke` must be true or false"),
        (json!({"ids": [k.0], "remove": "true"}), "`remove` must be true or false"),
        (json!({"ids": [k.0], "includeCmyBlacks": "yes"}), "`includeCmyBlacks` must be true or false"),
        (json!({"ids": [k.0], "includeSpotBlacks": 1}), "`includeSpotBlacks` must be true or false"),
        (json!({"ids": [k.0], "percentage": "75"}), "`percentage` must be a number"),
        (json!({"ids": [k.0], "fill": null}), "`fill` must be true or false"),
        (json!({"ids": [k.0], "percentage": null}), "`percentage` must be a number"),
    ] {
        let e = s.execute("edit.colors.overprintBlack", &p).unwrap_err().to_string();
        assert!(e.contains(want), "{p}: {e}");
    }
    assert_eq!((overprints(&s, k), undo_len(&s)), ((false, false), before), "nothing changed, no undo step");
    // A key left out takes its default.
    s.execute("edit.colors.overprintBlack", &json!({"ids": [k.0]})).unwrap();
    assert_eq!(overprints(&s, k), (true, true));
}

#[test]
fn overprint_black_options() {
    let mut s = session();
    let k = rect(&mut s, [0.0, 0.0, 10.0, 10.0], black_ink(), Some(black_ink()), 1.0);
    let rich = rect(&mut s, [20.0, 0.0, 10.0, 10.0], ink(60, 40, 40, 100), Some(ink(0, 0, 0, 80)), 1.0);
    let rgb = rect(&mut s, [40.0, 0.0, 10.0, 10.0], json!("#000000"), Some(cyan_ink()), 1.0);
    let ids = json!([k.0, rich.0, rgb.0]);

    let r = s.execute("edit.colors.overprintBlack", &json!({"ids": ids, "fill": false})).unwrap();
    assert_eq!(r["changed"], 1);
    assert_eq!(overprints(&s, k), (false, true), "fill: false marks strokes only");
    s.execute("edit.colors.overprintBlack", &json!({"ids": ids})).unwrap();
    assert_eq!(overprints(&s, k), (true, true));
    assert_eq!(overprints(&s, rich), (false, false), "rich black and 80% K stay out at 100%");
    assert_eq!(overprints(&s, rgb), (false, false), "RGB black is not black ink");

    let before = undo_len(&s);
    s.execute("edit.colors.overprintBlack", &json!({"ids": ids, "includeCmyBlacks": true})).unwrap();
    assert_eq!(overprints(&s, rich), (true, false), "rich black included with CMY");
    assert_eq!(undo_len(&s), before + 1, "one undo step");
    s.execute("edit.colors.overprintBlack", &json!({"ids": ids, "percentage": 75})).unwrap();
    assert_eq!(overprints(&s, rich), (true, true), "80% K at 75%");

    s.execute("edit.colors.overprintBlack", &json!({"ids": ids, "remove": true, "stroke": false, "includeCmyBlacks": true})).unwrap();
    assert_eq!((overprints(&s, k), overprints(&s, rich)), ((false, true), (false, true)), "remove from fills only");
    let before = undo_len(&s);
    let r = s.execute("edit.colors.overprintBlack", &json!({"ids": ids, "remove": true, "stroke": false})).unwrap();
    assert_eq!((r["changed"].clone(), undo_len(&s)), (json!(0), before), "nothing to change, no undo step");
}

#[test]
fn overprint_black_covers_type_gradients_spots_and_groups() {
    let mut s = session();
    let t = NodeId(s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hi"})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"ids": [t.0], "color": black_ink()})).unwrap();
    let g = rect(&mut s, [0.0, 0.0, 10.0, 10.0], black_ink(), None, 0.0);
    let stops = json!([{"offset": 0, "color": black_ink()}, {"offset": 1, "color": ink(50, 0, 0, 100)}]);
    s.execute("paint.setFill", &json!({"ids": [g.0], "gradient": {"stops": stops}})).unwrap();
    let spot = rect(&mut s, [20.0, 0.0, 10.0, 10.0], black_ink(), None, 0.0);
    let name =
        s.execute("swatch.new", &json!({"name": "Press Black", "color": black_ink(), "spot": true})).unwrap()["name"].as_str().unwrap().to_string();
    s.execute("paint.setFill", &json!({"ids": [spot.0], "swatch": name})).unwrap();
    s.execute("select.set", &json!({"ids": [t.0, g.0, spot.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();

    s.execute("edit.colors.overprintBlack", &json!({})).unwrap();
    let NodeKind::Text(tx) = &node(&s, t).kind else { panic!() };
    assert_eq!(tx.plain_text(), "Hi");
    assert!(!tx.runs.is_empty() && tx.runs.iter().all(|r| r.style.overprint_fill), "type characters, inside the selected group");
    let fill = |s: &Session, id| node(s, id).appearance.fill().unwrap().overprint;
    assert!(!fill(&s, g), "a gradient with a rich-black stop");
    assert!(!fill(&s, spot), "spot blacks need includeSpotBlacks");
    s.execute("edit.colors.overprintBlack", &json!({"includeCmyBlacks": true, "includeSpotBlacks": true})).unwrap();
    assert!(fill(&s, g) && fill(&s, spot));
}

/// The plate `plate` of `doc`, drawn as Separations Preview draws one plate, as one gray value per
/// pixel (0 full ink, 255 none).
fn plate(doc: &Document, plate: &str) -> Vec<u8> {
    let mut r = Renderer::new();
    plate_with_renderer(&mut r, doc, plate)
}

fn plate_with_renderer(r: &mut Renderer, doc: &Document, plate: &str) -> Vec<u8> {
    r.threads = 0;
    let seps = vectorcraft_render::proof::ProofSetup { separations: Some(vec![plate.into()]), ..Default::default() };
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), proof: Some(seps), ..Default::default() };
    let image = r.render(doc, 100, 100, Affine::IDENTITY, &opts);
    (0..100 * 100).map(|i| image.pixel(i % 100, i / 100)[0]).collect()
}

/// 3D (Classic) with the shading color Black Overprint puts the shading on the black plate, shows
/// it as the cyan darkened, and writes it to PDF as fills in Multiply, which keep the cyan below them
/// without an overprint mark.
#[test]
fn classic_3d_black_overprint_shades_on_the_black_plate() {
    let doc = |params: Value| {
        let mut s = session();
        rect(&mut s, [30.0, 30.0, 40.0, 40.0], cyan_ink(), None, 0.0);
        s.execute("effect.apply", &json!({"effect": "threeD.classicExtrude", "item": null, "params": params})).unwrap();
        s
    };
    let over = doc(json!({"surface": "diffuse", "depth": 20, "shadingColor": "blackOverprint"}));
    let flat = doc(json!({"surface": "none", "depth": 20, "shadingColor": "blackOverprint"}));
    let black = doc(json!({"surface": "diffuse", "depth": 20}));
    let (over_doc, flat_doc) = (&over.doc().unwrap().doc, &flat.doc().unwrap().doc);
    let inked = |p: &[u8]| p.iter().filter(|v| **v < 250).count();
    assert!(inked(&plate(over_doc, "Cyan")) > 1000, "the solid is drawn");
    for name in ["Cyan", "Magenta", "Yellow"] {
        let shaded = plate(over_doc, name);
        let unshaded = plate(flat_doc, name);
        let changed = shaded.iter().zip(&unshaded).filter(|(s, u)| s.abs_diff(**u) > 1).count();
        assert_eq!(changed, 0, "Black Overprint changes the {name} plate");
    }
    assert!(inked(&plate(over_doc, "Black")) > 100, "the shading is on the black plate");
    assert_eq!(inked(&plate(flat_doc, "Black")), 0, "No Shading adds no black");
    let mut renderer = Renderer::new();
    let first_cyan = plate_with_renderer(&mut renderer, over_doc, "Cyan");
    assert!(inked(&plate_with_renderer(&mut renderer, over_doc, "Black")) > 100);
    assert_eq!(plate_with_renderer(&mut renderer, over_doc, "Cyan"), first_cyan, "switching plates preserves the Cyan preview");
    // On screen a shaded face is the cyan darkened, not gray: the black multiplies the cyan.
    let image = |d: &Document| {
        let mut r = Renderer::new();
        r.threads = 0;
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
        r.render(d, 100, 100, Affine::IDENTITY, &opts)
    };
    let (shaded, unshaded) = (image(over_doc), image(flat_doc));
    let mut darker = 0;
    for (x, y) in (0..100u32).flat_map(|y| (0..100u32).map(move |x| (x, y))) {
        let (s, u) = (shaded.pixel(x, y), unshaded.pixel(x, y));
        // Inside the solid (no white mixed in at an antialiased edge) where the shading darkens it.
        if u[0] < 30 && (s[1] as i32) + 20 < u[1] as i32 {
            darker += 1;
            assert!(s[2] as i32 > s[0] as i32 + 20, "a shaded face keeps its cyan at ({x}, {y}): {s:?}");
        }
    }
    assert!(darker > 100, "the faces turned from the light are darker");

    let pdf_states = |s: &mut Session| {
        let v = s.execute("document.exportPdf", &json!({"compression": {"compressText": false}, "preserveEditing": false})).unwrap();
        let bytes = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        ["/BM/Multiply", "/OP true/op true/OPM 1"].map(|state| text.matches(state).count())
    };
    let (mut over, mut black) = (over, black);
    let [multiplied, marked] = pdf_states(&mut over);
    assert!(multiplied > 0, "the black is written in Multiply");
    assert_eq!(marked, 0, "a fill that only blends has no overprint mark");
    assert_eq!(pdf_states(&mut black), [0, 0]);
}

/// A 100 pt square CMYK page with the spot inks Red Ink and Blue Ink.
fn spot_page() -> Document {
    let mut d = Document::new_with_mode(100.0, 100.0, vectorcraft_doc::ColorMode::Cmyk);
    for name in ["Red Ink", "Blue Ink"] {
        d.swatches.push(vectorcraft_color::Swatch { name: name.into(), paint: Paint::solid(spot_of(name)), global: true, spot: true });
    }
    d
}

fn spot_of(name: &str) -> Color {
    if name == "Red Ink" { Color::cmyk(0.0, 0.9, 0.8, 0.0) } else { Color::cmyk(1.0, 0.6, 0.0, 0.0) }
}

/// Full spot ink `name` of [`spot_page`].
fn spot(name: &str) -> Paint {
    Paint::Solid { color: spot_of(name), swatch: Some(name.into()), tint: 1.0 }
}

/// A square from (30, 35) to (60, 65) filled with `fill`, and with `effect` when it is given.
fn square(d: &mut Document, fill: Paint, effect: Option<&str>) -> Node {
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(30.0, 35.0, 60.0, 65.0));
    let mut n = Node::path(d.alloc_id(), path, Appearance::basic(fill, Paint::None, 0.0));
    n.appearance.effects.extend(effect.map(|id| Effect { id: id.into(), params: json!({}), visible: true }));
    n
}

fn page_with(mut d: Document, n: Node) -> Document {
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n).unwrap();
    d
}

/// Every plate of `doc` ([`spot_page`]) in Separations Preview is the plate that separations print,
/// and together they show the art. Returns the pixels with ink on each plate.
fn previews_as_printed(doc: &Document, what: &str) -> std::collections::BTreeMap<&'static str, usize> {
    previews_as_printed_by(doc, &vectorcraft_pdf::PrintSettings::default(), what)
}

/// [`previews_as_printed`] with the separations that a job with settings `set` prints.
fn previews_as_printed_by(doc: &Document, set: &vectorcraft_pdf::PrintSettings, what: &str) -> std::collections::BTreeMap<&'static str, usize> {
    let mut inked = std::collections::BTreeMap::new();
    for name in ["Cyan", "Magenta", "Yellow", "Black", "Red Ink", "Blue Ink"] {
        let shown = plate(doc, name);
        let printed = vectorcraft_pdf::plate_document(doc, set, name);
        let mut r = Renderer::new();
        r.threads = 0;
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), overprint_preview: true, ..Default::default() };
        let page = r.render(&printed, 100, 100, Affine::IDENTITY, &opts);
        // The seams between the faces of a solid may round differently.
        let off = shown.iter().enumerate().filter(|(i, v)| v.abs_diff(page.pixel(*i as u32 % 100, *i as u32 / 100)[0]) > 8).count();
        assert!(off < 100, "{what}: {off} pixels of the {name} plate differ from the printed plate");
        inked.insert(name, shown.iter().filter(|v| **v < 250).count());
    }
    assert!(inked.values().any(|n| *n > 300), "{what}: the art is drawn: {inked:?}");
    inked
}

/// A 3D object shades its own inks, which then separate: a spot fill's shaded faces are process
/// mixes, and no ink that the art does not use shows (#15093).
#[test]
fn separations_preview_shows_3d_art_on_the_plates_it_prints_on() {
    for effect in ["threeD.extrude", "threeD.revolve", "threeD.inflate", "threeD.rotate", "threeD.classicExtrude"] {
        let mut d = spot_page();
        let n = square(&mut d, spot("Red Ink"), Some(effect));
        let inked = previews_as_printed(&page_with(d, n), effect);
        assert_eq!(inked["Blue Ink"], 0, "{effect}: the unused ink is blank");
    }
    let mut d = spot_page();
    let n = square(&mut d, Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Some("threeD.extrude"));
    let inked = previews_as_printed(&page_with(d, n), "black ink");
    assert_eq!((inked["Red Ink"], inked["Blue Ink"]), (0, 0), "black art uses no spot ink");
}

/// Art that holds a 3D object separates once its effects or its evaluation have drawn that object
/// in its own inks: a 3D effect on a fill, in a group with an effect, in a blend, and in a symbol
/// whose instance has an effect or a fill of its own.
#[test]
fn separations_preview_separates_3d_art_inside_other_live_art() {
    let extrude = "threeD.extrude";
    let moved = || Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true };
    let symbol = |d: &mut Document| {
        let art = Arc::new(square(d, spot("Red Ink"), Some(extrude)));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Block".into(), art });
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Block".into(), xf: Affine::IDENTITY })
    };
    type Case<'a> = (&'a str, Box<dyn Fn(&mut Document) -> Node + 'a>);
    let cases: [Case<'_>; 5] = [
        (
            "a fill",
            Box::new(|d| {
                let mut n = square(d, spot("Red Ink"), None);
                n.appearance.fill_mut().unwrap().effects.push(Effect { id: extrude.into(), params: json!({}), visible: true });
                n
            }),
        ),
        (
            "a group",
            Box::new(|d| {
                let member = square(d, spot("Red Ink"), Some(extrude));
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(member)]);
                group.appearance.effects.push(moved());
                group
            }),
        ),
        (
            "a blend",
            Box::new(|d| {
                let keys = [square(d, spot("Red Ink"), Some(extrude)), square(d, spot("Red Ink"), Some(extrude))];
                Node::new(d.alloc_id(), NodeKind::Blend { children: keys.map(Arc::new).to_vec(), spec: Default::default() })
            }),
        ),
        (
            "a symbol instance with an effect",
            Box::new(|d| {
                let mut n = symbol(d);
                n.appearance.effects.push(moved());
                n
            }),
        ),
        (
            "a symbol instance with a fill",
            Box::new(|d| {
                let mut n = symbol(d);
                let fill = Some(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)));
                n.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { fill, ..Default::default() }];
                n
            }),
        ),
    ];
    for (what, make) in cases {
        let mut d = spot_page();
        let n = make(&mut d);
        let inked = previews_as_printed(&page_with(d, n), what);
        assert_eq!(inked["Blue Ink"], 0, "{what}: the unused ink is blank");
    }
}

/// The flat art of a symbol that also holds a 3D object is on the plate of the spot ink that stains
/// it.
#[test]
fn separations_preview_keeps_the_spot_ink_of_a_stained_symbol_with_3d_art() {
    let mut d = spot_page();
    let block = square(&mut d, spot("Red Ink"), Some("threeD.extrude"));
    let mut flat = square(&mut d, process(1.0, 0.0, 0.0, 0.0), None);
    flat.transform(Affine::translate((-25.0, -30.0)), vectorcraft_doc::Scaling::default());
    let art = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(block), Arc::new(flat)]));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Block and Square".into(), art });
    let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Block and Square".into(), xf: Affine::IDENTITY });
    instance.appearance = Appearance::basic(spot("Blue Ink"), Paint::None, 0.0).into();

    let doc = page_with(d, instance);
    let at = 15 * 100 + 15;
    assert_eq!(plate(&doc, "Blue Ink")[at], 0);
    assert_eq!(plate(&doc, "Cyan")[at], 255);
}

fn separations() -> vectorcraft_pdf::PrintSettings {
    serde_json::from_value(json!({"output": {"mode": "separations"}})).unwrap()
}

/// An instance of `symbol`, with a fill of Blue Ink at the opacity `stain` when it is given.
fn instance(d: &mut Document, symbol: &str, stain: Option<f32>) -> Node {
    let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
    if let Some(opacity) = stain {
        n.appearance = Appearance::basic(spot("Blue Ink"), Paint::None, 0.0).into();
        n.appearance.fill_mut().unwrap().opacity = opacity;
    }
    n
}

/// Separations Preview shows a stained symbol on the plates a job prints it on. A half stain mixes the
/// colors of the art and the stain into process colors, so neither spot ink holds a part of it. A full
/// stain in a spot ink is on the plate of that ink alone, also when an effect reshapes the instance.
#[test]
fn separations_preview_shows_a_stained_symbol_on_the_plates_it_prints_on() {
    let set = separations();
    // The stain, the stain of the symbol around it if there is one, and whether an effect moves the art.
    for (stain, outer, moved, on_blue) in [
        (0.5, None, false, false),
        (0.5, None, true, false),
        (0.5, Some(None), false, false),
        (0.5, Some(Some(1.0)), false, false),
        (1.0, None, false, true),
        (1.0, None, true, true),
        (1.0, Some(Some(1.0)), false, true),
    ] {
        let what = format!("a stain at {stain} in a symbol {outer:?}, moved {moved}");
        let mut d = spot_page();
        let mark = square(&mut d, spot("Red Ink"), None);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(mark) });
        let mut n = instance(&mut d, "Mark", Some(stain));
        if moved {
            n.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true });
        }
        if let Some(outer) = outer {
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Card".into(), art: Arc::new(n) });
            n = instance(&mut d, "Card", outer);
        }
        let inked = previews_as_printed_by(&page_with(d, n), &set, &what);
        assert_eq!(inked["Red Ink"], 0, "{what}: {inked:?}");
        assert_eq!(inked["Blue Ink"] > 300, on_blue, "{what}: {inked:?}");
        assert_eq!(inked["Cyan"] + inked["Magenta"] + inked["Yellow"] > 300, !on_blue, "{what}: {inked:?}");
    }

    // An instance around a nested one gives the empty half fill of that one a color.
    let mut d = spot_page();
    let mark = square(&mut d, spot("Red Ink"), None);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(mark) });
    let mut nested = instance(&mut d, "Mark", Some(0.5));
    nested.appearance.fill_mut().unwrap().paint = Paint::None;
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Card".into(), art: Arc::new(nested) });
    let mut n = instance(&mut d, "Card", None);
    n.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { fill: Some(spot("Blue Ink")), ..Default::default() }];
    let inked = previews_as_printed_by(&page_with(d, n), &set, "a fill for a nested instance");
    assert_eq!((inked["Red Ink"], inked["Blue Ink"]), (0, 0), "a fill for a nested instance: {inked:?}");
}

fn blended(mut d: Document, keys: [Node; 2], steps: u32) -> Document {
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(steps), ..Default::default() };
    let blend = NodeKind::Blend { children: keys.map(Arc::new).to_vec(), spec: Box::new(spec) };
    let blend = Node::new(d.alloc_id(), blend);
    page_with(d, blend)
}

/// The step between an unstained and a stained instance has half the stain. It is in the spot ink of
/// both keys when they share one, and in process inks alone when the art has another ink.
#[test]
fn separations_preview_shows_the_half_stained_step_of_a_blend_on_the_plates_it_prints_on() {
    for (ink, shared) in [("Blue Ink", true), ("Red Ink", false)] {
        let mut d = spot_page();
        let mark = square(&mut d, spot(ink), None);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(mark) });
        // The keys are at the sides of the step, which is where the symbol is.
        let keys = [(0.0, -32.0), (1.0, 32.0)].map(|(stain, x)| {
            let mut key = instance(&mut d, "Mark", Some(stain));
            key.transform(Affine::translate((x, 0.0)), vectorcraft_doc::Scaling::default());
            key
        });
        let page = blended(d, keys, 1);
        previews_as_printed_by(&page, &separations(), ink);
        let step = |name: &str| plate(&page, name)[50 * 100 + 45];
        let (red, blue, magenta) = (step("Red Ink"), step("Blue Ink"), step("Magenta"));
        let shown = (red > 250, blue < 5, magenta < 200);
        assert_eq!(shown, (true, shared, !shared), "art in {ink}: {red}, {blue} and {magenta}");
        assert_eq!(blue > 250, !shared, "art in {ink} has no half of the stain's ink: {blue}");
    }
}

/// A step between a path and an unstained instance is a copy of the instance with the fill of the path as
/// its stain. A partly opaque fill then mixes with the art's own color into process inks.
#[test]
fn separations_preview_shows_an_instance_that_a_blend_stains_on_the_plates_it_prints_on() {
    let centered = |x: f64| craft_geom::shapes::rectangle(craft_geom::Rect::new(x - 10.0, -10.0, x + 10.0, 10.0));
    for (opacity, full) in [(1.0, true), (0.5, false)] {
        let mut d = spot_page();
        let mark = Node::path(d.alloc_id(), centered(0.0), Appearance::basic(spot("Red Ink"), Paint::None, 0.0));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(mark) });
        let mut path = Node::path(d.alloc_id(), centered(20.0), Appearance::basic(spot("Blue Ink"), Paint::None, 0.0));
        path.appearance.fill_mut().unwrap().opacity = opacity;
        path.transform(Affine::translate((0.0, 50.0)), vectorcraft_doc::Scaling::default());
        let mut key = instance(&mut d, "Mark", None);
        key.transform(Affine::translate((80.0, 50.0)), vectorcraft_doc::Scaling::default());
        let page = blended(d, [path, key], 3);
        let what = format!("a path at {opacity}");
        previews_as_printed_by(&page, &separations(), &what);
        // The last step is around (65, 50), and no other step or key reaches (63, 50).
        let step = |name: &str| plate(&page, name)[50 * 100 + 63];
        let (red, blue, magenta) = (step("Red Ink"), step("Blue Ink"), step("Magenta"));
        assert_eq!((red > 250, blue < 5, magenta < 200), (true, full, !full), "{what}: {red}, {blue} and {magenta}");
        assert_eq!(blue > 250, !full, "{what} leaves no half of its ink: {blue}");
    }
}

/// Asserts that `doc` ([`spot_page`]), whose art uses Blue Ink alone, shows nothing on the Red Ink
/// plate and is drawn on another, and that a renderer that drew one plate draws the next as a new
/// renderer does.
fn leaves_red_ink_blank(doc: &Document, what: &str) {
    let mut r = Renderer::new();
    for name in ["Cyan", "Magenta", "Red Ink"] {
        assert!(plate_with_renderer(&mut r, doc, name) == plate(doc, name), "{what}: the {name} plate after another");
    }
    let inked = |name: &str| plate(doc, name).iter().filter(|v| **v < 250).count();
    assert_eq!(inked("Red Ink"), 0, "{what}: the unused ink is blank");
    let used = ["Cyan", "Magenta", "Blue Ink"].map(inked);
    assert!(used.iter().any(|n| *n > 50), "{what}: the art is drawn: {used:?}");
}

/// A 3D object in a pattern tile that an envelope bends separates with the envelope's art, also when
/// the tile or the envelope shows it through a symbol.
#[test]
fn separations_preview_separates_3d_art_in_the_pattern_tiles_an_envelope_bends() {
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    use vectorcraft_doc::{EnvelopeKind, Symbol};

    let instance = |d: &mut Document, name: &str| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
    for (in_tile, in_envelope) in [(false, false), (true, false), (false, true)] {
        let mut d = spot_page();
        let mut tile = square(&mut d, spot("Blue Ink"), Some("threeD.extrude"));
        if in_tile {
            d.symbols.push(Symbol { dynamic: true, name: "Block".into(), art: Arc::new(tile) });
            tile = instance(&mut d, "Block");
        }
        let mut def = PatternDef::new("Blocks", vec![Arc::new(tile)]);
        def.tile = craft_geom::Rect::new(25.0, 30.0, 65.0, 70.0);
        d.patterns.push(def);
        let mut content = square(&mut d, pattern_paint("Blocks"), None);
        if in_envelope {
            // An envelope bends an instance from the 20 pt square around the symbol's origin.
            content.transform(Affine::translate((-45.0, -50.0)), vectorcraft_doc::Scaling::default());
            d.symbols.push(Symbol { dynamic: true, name: "Tiled".into(), art: Arc::new(content) });
            content = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Tiled".into(), xf: Affine::translate((45.0, 50.0)) });
        }
        let kind = EnvelopeKind::Warp { style: "arc".into(), bend: 30.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
        let options = vectorcraft_doc::live::EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() };
        let envelope = NodeKind::Envelope {
            content: vec![Arc::new(content)],
            kind: Box::new(kind),
            fidelity: 50.0,
            editing: false,
            options,
            frame: Box::new(Affine::IDENTITY),
        };
        let n = Node::new(d.alloc_id(), envelope);
        leaves_red_ink_blank(&page_with(d, n), &format!("in a symbol in the tile: {in_tile}, in the envelope: {in_envelope}"));
    }
}

/// The art of a stained symbol is separated again when a tile that an envelope in it bends gains a
/// 3D effect.
#[test]
fn separations_preview_follows_a_3d_effect_added_to_a_tile_in_symbol_art() {
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    use vectorcraft_doc::{EnvelopeKind, Symbol};

    let magenta = || process(0.0, 1.0, 0.0, 0.0);
    let mut d = spot_page();
    let tile = square(&mut d, magenta(), None);
    let mut turned = tile.clone();
    turned.appearance.effects.push(Effect { id: "threeD.rotate".into(), params: json!({}), visible: true });
    d.patterns.push(PatternDef::new("Tiles", vec![Arc::new(tile)]));
    let mut content = square(&mut d, pattern_paint("Tiles"), None);
    content.appearance = Appearance::basic(pattern_paint("Tiles"), magenta(), 8.0).into();
    let envelope = NodeKind::Envelope {
        content: vec![Arc::new(content)],
        kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 30.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
        fidelity: 50.0,
        editing: false,
        options: vectorcraft_doc::live::EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() },
        frame: Box::new(Affine::IDENTITY),
    };
    let envelope = Node::new(d.alloc_id(), envelope);
    let mut block = square(&mut d, magenta(), Some("threeD.rotate"));
    block.transform(Affine::translate((-25.0, -30.0)), vectorcraft_doc::Scaling::default());
    let art = Node::group(d.alloc_id(), vec![Arc::new(block), Arc::new(envelope)]);
    d.symbols.push(Symbol { dynamic: false, name: "Card".into(), art: Arc::new(art) });
    let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Card".into(), xf: Affine::IDENTITY });
    n.appearance = Appearance::basic(magenta(), Paint::None, 0.0).into();
    let before = page_with(d, n);
    let mut after = before.clone();
    after.patterns[0].art = vec![Arc::new(turned)];
    let mut r = Renderer::new();
    plate_with_renderer(&mut r, &before, "Magenta");
    let reused = plate_with_renderer(&mut r, &after, "Magenta");
    assert!(reused == plate(&after, "Magenta"), "the frame after the edit shows what a new renderer draws");
}

/// Overprinting gray with a blend mode of its own blends over the art below it on the other plates,
/// also when a 3D object is in the same art.
#[test]
fn separations_preview_blends_an_overprinting_gray_beside_3d_art() {
    let mut d = spot_page();
    let block = square(&mut d, spot("Red Ink"), Some("threeD.extrude"));
    let mut cyan = square(&mut d, process(1.0, 0.0, 0.0, 0.0), None);
    let mut gray = square(&mut d, Paint::solid(Color::Gray { k: 0.5 }), None);
    let fill = gray.appearance.fill_mut().unwrap();
    (fill.overprint, fill.blend) = (true, vectorcraft_color::BlendMode::Screen);
    for n in [&mut cyan, &mut gray] {
        n.transform(Affine::translate((-25.0, -30.0)), vectorcraft_doc::Scaling::default());
    }
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(block), Arc::new(cyan), Arc::new(gray)]);
    let plain = plate(&page_with(d.clone(), group.clone()), "Cyan");
    group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 0}), visible: true });
    let through_art = plate(&page_with(d, group), "Cyan");
    // In the two squares, which are from (5, 5) to (35, 35).
    let at = 15 * 100 + 15;
    assert_eq!((plain[at], through_art[at]), (255, 255), "gray has no cyan, so screening it clears the plate");
}

/// The shadow of an overprinting gray fill shows on the plate of its own color, also when a 3D object
/// is in the same art.
#[test]
fn separations_preview_keeps_a_fill_shadow_beside_3d_art() {
    let mut d = spot_page();
    let block = square(&mut d, spot("Red Ink"), Some("threeD.extrude"));
    let mut gray = square(&mut d, Paint::solid(Color::Gray { k: 0.5 }), None);
    gray.transform(Affine::translate((-25.0, -30.0)), vectorcraft_doc::Scaling::default());
    let fill = gray.appearance.fill_mut().unwrap();
    (fill.overprint, fill.blend) = (true, vectorcraft_color::BlendMode::Multiply);
    fill.effects.push(Effect {
        id: "stylize.dropShadow".into(),
        params: json!({"color": Color::cmyk(1.0, 0.0, 0.0, 0.0), "x": -12, "y": 0, "blur": 0, "opacity": 100, "mode": "normal"}),
        visible: true,
    });
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(block), Arc::new(gray)]);
    group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 0}), visible: true });

    let cyan = plate(&page_with(d, group), "Cyan");
    // The shadow extends left of the gray square, whose left edge is at x = 5.
    assert!(cyan[15 * 100 + 2] < 250);
}

/// Stores a scatter brush of `art` named "Marks" in `d` and returns the line from (20, `y`) to
/// (80, `y`) that is painted with it in `paint`.
fn marked_line(d: &mut Document, art: Node, colorization: vectorcraft_brush::Colorization, y: f64, paint: Paint) -> Node {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};

    let kind = BrushKind::Scatter(Scatter { art, colorization, ..Default::default() });
    vectorcraft_brush::store(d, &[Brush { name: "Marks".into(), kind }]);
    let line = craft_geom::shapes::line((20.0, y).into(), (80.0, y).into());
    let mut n = Node::path(d.alloc_id(), line, Appearance::basic(Paint::None, paint, 1.0));
    n.appearance.stroke_mut().unwrap().brush = Some("Marks".into());
    n
}

/// A process ink paint.
fn process(c: f32, m: f32, y: f32, k: f32) -> Paint {
    Paint::solid(Color::cmyk(c, m, y, k))
}

/// The line of [`marked_line`] at `y` with black squares around small ones in `paint`: under Tints
/// and Shades black stays black and the middle gray takes the stroke's color.
fn framed_line(d: &mut Document, y: f64, paint: Paint) -> Node {
    let frame = square(d, process(0.0, 0.0, 0.0, 1.0), None);
    let middle = craft_geom::shapes::rectangle(craft_geom::Rect::new(37.0, 42.0, 53.0, 58.0));
    let middle = Node::path(d.alloc_id(), middle, Appearance::basic(process(0.0, 0.0, 0.0, 0.5), Paint::None, 0.0));
    let art = Node::group(d.alloc_id(), vec![Arc::new(frame), Arc::new(middle)]);
    marked_line(d, art, vectorcraft_brush::Colorization::TintsAndShades, y, paint)
}

/// Brush art that keeps its own colors shows on the plates of its inks, whatever the stroke is
/// painted with, and art in the stroke's color on the plates of that color.
#[test]
fn separations_preview_separates_the_art_of_a_brush() {
    use vectorcraft_brush::Colorization;
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};

    let tiles = || pattern_paint("Tiles");
    for (what, colorization, paint, inks) in [
        ("its own colors", Colorization::None, spot("Red Ink"), ["Blue Ink"]),
        ("its own colors on a pattern stroke", Colorization::None, tiles(), ["Blue Ink"]),
        ("tints of the stroke", Colorization::Tints, spot("Red Ink"), ["Red Ink"]),
    ] {
        let mut d = spot_page();
        let tile = square(&mut d, spot("Red Ink"), None);
        d.patterns.push(PatternDef::new("Tiles", vec![Arc::new(tile)]));
        let art = square(&mut d, spot("Blue Ink"), None);
        let n = marked_line(&mut d, art, colorization, 50.0, paint);
        let d = page_with(d, n);
        let inked = previews_as_printed(&d, what);
        let used: Vec<&str> = inked.iter().filter(|(_, n)| **n > 0).map(|(name, _)| *name).collect();
        assert_eq!(used, inks, "{what}: {inked:?}");
        // The art kept for one plate is not shown on another.
        let mut r = Renderer::new();
        for name in ["Red Ink", "Blue Ink", "Cyan"] {
            assert!(plate_with_renderer(&mut r, &d, name) == plate(&d, name), "{what}: the {name} plate after another");
        }
    }
}

/// A brushed stroke that other art repaints or blends makes its brush art in the color that art
/// gives it: an instance with a stain or with a stroke of its own, and the steps of a blend.
#[test]
fn separations_preview_separates_brush_art_in_the_color_other_art_gives_it() {
    let (cyan, magenta) = (process(1.0, 0.0, 0.0, 0.0), process(0.0, 1.0, 0.0, 0.0));
    let instance = |d: &mut Document| {
        let art = Arc::new(framed_line(d, 50.0, magenta.clone()));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Line".into(), art });
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Line".into(), xf: Affine::IDENTITY })
    };
    let mut d = spot_page();
    let mut n = instance(&mut d);
    n.appearance = Appearance::basic(cyan.clone(), Paint::None, 0.0).into();
    let inked = previews_as_printed(&page_with(d, n), "a stained instance");
    assert!(inked["Cyan"] > 100 && inked["Magenta"] == 0 && inked["Yellow"] == 0, "a stained instance: {inked:?}");

    let mut d = spot_page();
    let mut n = instance(&mut d);
    n.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { stroke: Some(cyan.clone()), ..Default::default() }];
    let inked = previews_as_printed(&page_with(d, n), "an instance with a stroke");
    assert!(inked["Cyan"] > 100 && inked["Magenta"] == 0 && inked["Yellow"] == 0, "an instance with a stroke: {inked:?}");

    // A full stain in a spot ink stays on the plate of that ink.
    let mut d = spot_page();
    let mark = square(&mut d, process(0.0, 0.0, 0.0, 1.0), None);
    let line = marked_line(&mut d, mark, vectorcraft_brush::Colorization::Tints, 50.0, cyan.clone());
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Marks".into(), art: Arc::new(line) });
    let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Marks".into(), xf: Affine::IDENTITY });
    n.appearance = Appearance::basic(spot("Red Ink"), Paint::None, 0.0).into();
    let inked = previews_as_printed(&page_with(d, n), "a stain in a spot ink");
    let printed: Vec<&str> = inked.iter().filter(|(_, n)| **n > 0).map(|(name, _)| *name).collect();
    assert_eq!(printed, ["Red Ink"], "a stain in a spot ink: {inked:?}");

    let mut d = spot_page();
    let blend = blend_beside_a_plain_line(&mut d, cyan, magenta);
    let inked = previews_as_printed(&page_with(d, blend), "a blend");
    assert!(inked["Cyan"] > 100 && inked["Magenta"] > 100 && inked["Yellow"] == 0, "a blend: {inked:?}");
}

/// A new stain that looks like the old one on the visible plate still recolors the brushed strokes in
/// the symbol: Hue Shift turns blue art to other hues for magenta and for yellow, which are both
/// blank on Cyan.
#[test]
fn separations_preview_follows_a_new_stain_with_the_same_plate_gray() {
    let mut d = spot_page();
    let mark = square(&mut d, process(1.0, 0.5, 0.0, 0.0), None);
    let key = Color::cmyk(0.0, 1.0, 1.0, 0.0);
    let line = marked_line(&mut d, mark, vectorcraft_brush::Colorization::HueShift { key }, 50.0, spot("Red Ink"));
    let art = Node::group(d.alloc_id(), vec![Arc::new(line)]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Line".into(), art: Arc::new(art) });
    let mut r = Renderer::new();
    let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Line".into(), xf: Affine::IDENTITY });
    let [magenta, yellow] = [process(0.0, 1.0, 0.0, 0.0), process(0.0, 0.0, 1.0, 0.0)].map(|stain| {
        let mut n = n.clone();
        n.appearance = Appearance::basic(stain.clone(), Paint::None, 0.0).into();
        let page = page_with(d.clone(), n);
        let shown = plate_with_renderer(&mut r, &page, "Cyan");
        assert!(shown == plate(&page, "Cyan"), "{stain:?}");
        shown
    });
    assert!(magenta != yellow, "the stains give the art other amounts of cyan");
}

/// A blend with one step from the line of [`framed_line`] in `brushed` to a plain line in `plain`.
fn blend_beside_a_plain_line(d: &mut Document, plain: Paint, brushed: Paint) -> Node {
    let line = craft_geom::shapes::line((20.0, 70.0).into(), (80.0, 70.0).into());
    let plain = Node::path(d.alloc_id(), line, Appearance::basic(Paint::None, plain, 1.0));
    let brushed = framed_line(d, 30.0, brushed);
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
    Node::new(d.alloc_id(), NodeKind::Blend { children: vec![Arc::new(plain), Arc::new(brushed)], spec: Box::new(spec) })
}

/// A blend whose other key gets a brush between two frames draws its steps as a new renderer does,
/// although its plain key stays the same object.
#[test]
fn separations_preview_follows_a_brush_added_to_a_blend() {
    let mut d = spot_page();
    let brushed = blend_beside_a_plain_line(&mut d, process(1.0, 0.0, 0.0, 0.0), process(0.0, 1.0, 0.0, 0.0));
    let mut plain = brushed.clone();
    let key = &mut plain.children_mut().unwrap()[1];
    Arc::make_mut(key).appearance.stroke_mut().unwrap().brush = None;
    let (before, after) = (page_with(d.clone(), plain), page_with(d, brushed));
    let mut r = Renderer::new();
    let first = plate_with_renderer(&mut r, &before, "Cyan");
    let second = plate_with_renderer(&mut r, &after, "Cyan");
    assert!(first != second, "the brush changes the steps");
    assert!(second == plate(&after, "Cyan"), "the steps take the paint of the plain key");
}

/// A group with a 3D object and an effect separates as a whole. Once the effect is gone, the object
/// beside the 3D one separates on its own, although it stays the same object.
#[test]
fn separations_preview_separates_the_members_of_a_group_whose_effect_is_removed() {
    let mut d = spot_page();
    let block = square(&mut d, spot("Red Ink"), Some("threeD.extrude"));
    let mut beside = square(&mut d, process(1.0, 0.0, 0.0, 0.0), None);
    beside.transform(Affine::translate((-25.0, -30.0)), vectorcraft_doc::Scaling::default());
    let plain = Node::group(d.alloc_id(), vec![Arc::new(block), Arc::new(beside)]);
    let mut moved = plain.clone();
    moved.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true });
    let mut r = Renderer::new();
    plate_with_renderer(&mut r, &page_with(d.clone(), moved), "Magenta");
    let after = plate_with_renderer(&mut r, &page_with(d, plain), "Magenta");
    // In the cyan square, now from (5, 5) to (35, 35).
    assert_eq!(after[15 * 100 + 15], 255, "the cyan square is blank on Magenta");
}

/// A 3D object in the art of a brush separates: in the art itself, in a symbol that an instance or
/// an inline graphic in the art shows, whose colors the stroke does not change, and in a blend or a
/// group with an effect of such instances.
#[test]
fn separations_preview_separates_3d_art_in_brush_art() {
    use vectorcraft_brush::Colorization;
    use vectorcraft_doc::{CharStyle, InlineArt, TextObject, TextRun};

    for (what, colorization) in [
        ("the art", Colorization::None),
        ("the art", Colorization::Tints),
        ("a group with an effect", Colorization::Tints),
        ("a blend", Colorization::Tints),
        ("an instance", Colorization::None),
        ("an instance", Colorization::Tints),
        ("a half stained instance", Colorization::Tints),
        ("an inline graphic", Colorization::Tints),
    ] {
        let mut d = spot_page();
        let block = square(&mut d, spot("Blue Ink"), Some("threeD.extrude"));
        let member = if what == "the art" {
            block
        } else {
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Block".into(), art: Arc::new(block) });
            let instance = || NodeKind::SymbolInstance { symbol: "Block".into(), xf: Affine::IDENTITY };
            let kind = match what {
                "an inline graphic" => {
                    let style = CharStyle { size: 30.0, ..Default::default() };
                    let mut t = TextObject::point(craft_geom::Point::new(30.0, 65.0), "", style.clone());
                    t.runs = vec![TextRun::inline(InlineArt::new("Block"), style)];
                    NodeKind::Text(Box::new(t))
                }
                "a blend" => {
                    let children = vec![Arc::new(Node::new(d.alloc_id(), instance())), Arc::new(Node::new(d.alloc_id(), instance()))];
                    NodeKind::Blend { children, spec: Default::default() }
                }
                "a group with an effect" => NodeKind::Group { children: vec![Arc::new(Node::new(d.alloc_id(), instance()))], clip: false },
                _ => instance(),
            };
            let mut n = Node::new(d.alloc_id(), kind);
            if what.starts_with("a group") {
                n.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true });
            }
            if what.starts_with("a half stained") {
                n.appearance = Appearance::basic(spot("Blue Ink"), Paint::None, 0.0).into();
                n.appearance.fill_mut().unwrap().opacity = 0.5;
            }
            n
        };
        // An unpainted square gives the brush art its size.
        let size = square(&mut d, Paint::None, None);
        let art = Node::group(d.alloc_id(), vec![Arc::new(size), Arc::new(member)]);
        let n = marked_line(&mut d, art, colorization, 50.0, spot("Blue Ink"));
        leaves_red_ink_blank(&page_with(d, n), &format!("{what} with {colorization:?}"));
    }
}

/// The overprinting stroke of a see-through object whose fill has a 3D effect leaves the ink below it
/// on the other plates.
#[test]
fn separations_preview_keeps_the_ink_below_an_overprint_beside_a_3d_fill() {
    let mut d = spot_page();
    let magenta = || Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
    let mut n = square(&mut d, magenta(), None);
    n.appearance = Appearance::basic(magenta(), magenta(), 20.0).into();
    n.appearance.fill_mut().unwrap().effects.push(Effect { id: "threeD.rotate".into(), params: json!({}), visible: true });
    n.appearance.stroke_mut().unwrap().overprint = true;
    n.opacity = 0.5;
    let page = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0));
    let below = Node::path(d.alloc_id(), page, Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0));
    let mut d = page_with(d, below);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, n).unwrap();
    // On the outer part of the stroke's left side, and beside the object.
    let (stroke, beside) = (50 * 100 + 22, 50 * 100 + 5);
    let (cyan, magenta) = (plate(&d, "Cyan"), plate(&d, "Magenta"));
    assert!(magenta[stroke] < 200 && magenta[beside] == 255, "the stroke is drawn");
    assert_eq!(cyan[stroke], cyan[beside], "the cyan below the stroke stays");
}

/// The stroke of a clipping path whose fill has a 3D effect shows on its own plate alone.
#[test]
fn separations_preview_separates_the_paint_beside_a_clipping_paths_3d_fill() {
    let mut d = spot_page();
    let mut clip = square(&mut d, spot("Red Ink"), None);
    clip.appearance = Appearance::basic(spot("Red Ink"), spot("Red Ink"), 6.0).into();
    clip.appearance.fill_mut().unwrap().effects.push(Effect { id: "threeD.extrude".into(), params: json!({}), visible: true });
    let member = square(&mut d, Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), None);
    let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true });
    let d = page_with(d, group);
    // On the left edge of the clipping path.
    let at = 50 * 100 + 30;
    assert_eq!((plate(&d, "Red Ink")[at], plate(&d, "Black")[at]), (0, 255), "the stroke is full Red Ink");
    assert_eq!(plate(&d, "Blue Ink").into_iter().min(), Some(255), "the unused ink is blank");
}

/// The frame of area type that clips a group shows full ink on its plate when its fill has a 3D
/// effect, as the same frame does as a path.
#[test]
fn separations_preview_separates_the_3d_frame_of_clipping_type_once() {
    use vectorcraft_doc::{CharStyle, TextKind, TextObject};

    let magenta = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
    let mut d = spot_page();
    let mut frame = square(&mut d, magenta, None);
    frame.appearance.fill_mut().unwrap().effects.push(Effect { id: "threeD.rotate".into(), params: json!({}), visible: true });
    let NodeKind::Path { path, .. } = &frame.kind else { panic!("square makes a path") };
    let mut t = TextObject::point(craft_geom::Point::ORIGIN, "", CharStyle::default());
    t.kind = TextKind::Area { frame: path.clone() };
    t.type_path_paint = Some(Box::new(Appearance::clone(&frame.appearance)));
    let clip = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip)], clip: true });
    let as_path = plate(&page_with(d.clone(), frame), "Magenta");
    let as_type = plate(&page_with(d.clone(), group.clone()), "Magenta");
    // At the center of the frame.
    let at = 50 * 100 + 45;
    assert!(as_path[at] < 200, "the frame is drawn: {}", as_path[at]);
    assert_eq!(as_type[at], as_path[at]);

    // The step halfway between two of them shows the ink of its keys, and so does the art of a brush.
    let keys = [-30.0, 40.0].map(|x| {
        let mut key = group.clone();
        key.transform(Affine::translate((x, 0.0)), vectorcraft_doc::Scaling::default());
        Arc::new(key)
    });
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
    let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec: Box::new(spec) });
    let in_blend = plate(&page_with(d.clone(), blend), "Magenta");
    assert_eq!([at - 30, at + 5, at + 40].map(|i| in_blend[i]), [as_path[at]; 3], "a key, the step and the other key");
    let mut brushed = d.clone();
    let line = marked_line(&mut brushed, group.clone(), vectorcraft_brush::Colorization::None, 50.0, spot("Blue Ink"));
    let in_brush = plate(&page_with(brushed, line), "Magenta");
    let darkest = |page: &[u8]| page.iter().copied().min();
    assert_eq!(darkest(&in_brush), darkest(&as_path), "the frame in brush art");

    // An instance of a symbol of it draws the frame where the instance is.
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Framed".into(), art: Arc::new(group) });
    let moved = Affine::translate((40.0, 0.0));
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Framed".into(), xf: moved });
    let as_symbol = plate(&page_with(d, instance), "Magenta");
    assert_eq!(as_symbol[at + 40], as_path[at], "the frame moves with the instance");
    // Left of the middle of where the frame was, and outside where it is.
    assert_eq!(as_symbol[50 * 100 + 40], 255, "the frame leaves its place");
}

/// A brushed stroke in overprinting gray keeps its brush art on the plates of the art's inks when an
/// object beside it is drawn through 3D art.
#[test]
fn separations_preview_keeps_the_brush_art_of_an_overprinting_gray_stroke_beside_3d_art() {
    let mut d = spot_page();
    let mark = square(&mut d, spot("Blue Ink"), None);
    let mut line = marked_line(&mut d, mark, vectorcraft_brush::Colorization::None, 50.0, Paint::solid(Color::Gray { k: 1.0 }));
    line.appearance.stroke_mut().unwrap().overprint = true;
    let block = square(&mut d, spot("Red Ink"), Some("threeD.extrude"));
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(block), Arc::new(line)]);
    group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true });
    let blue = plate(&page_with(d, group), "Blue Ink");
    assert!(blue.iter().filter(|v| **v < 5).count() > 300, "the brush art shows full Blue Ink");
}
