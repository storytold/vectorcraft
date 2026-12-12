//! Colour management: document colour mode through the CMS, gamut checks, profiles, proofing,
//! overprint preview, separations and CMYK/spot PDF output.

use std::sync::Mutex;

use craft_geom::Affine;
use serde_json::{Value, json};
use vectorcraft_color::cms::{self, Intent, Lab, delta_e2000};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{ColorMode, Document};
use vectorcraft_render::proof::{ProofSetup, ProofTarget};
use vectorcraft_render::{RenderOptions, Renderer};

use crate::*;

/// Every test here reads or changes the process-wide proof view or colour settings: one at a time.
/// Tests that switch the Color Settings away from the defaults live in `tests/color_settings.rs`
/// (their own process): every colour shown or rendered goes through them, so no lock could cover
/// all the tests that would see the change. A unit test that assigns its front document a profile
/// other than the working space changes the active settings the same way until another document
/// comes to the front: it starts with `crate::tests::in_own_process`, which runs it again in a
/// child process.
pub(crate) static GLOBAL: Mutex<()> = Mutex::new(());

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64, color: Value) -> NodeId {
    let id = NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": color})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [id.0], "none": true})).unwrap();
    id
}

fn fill_of(s: &Session, id: NodeId) -> Paint {
    s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint()
}

fn lab_of_rgb(rgb: [f32; 3]) -> Lab {
    cms::lab::srgb_to_lab(rgb)
}

fn render(doc: &Document, opts: RenderOptions) -> vectorcraft_render::Rendered {
    let mut r = Renderer::new();
    r.threads = 0;
    r.render(doc, 100, 100, Affine::IDENTITY, &RenderOptions { background: Some([255, 255, 255, 255]), ..opts })
}

#[test]
fn document_mode_converts_through_cms() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0, json!("#ff0000"));
    let r = s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
    assert!(r["changed"].as_u64().unwrap() >= 1);
    assert_eq!(s.doc().unwrap().doc.color_mode, ColorMode::Cmyk);
    let Paint::Solid { color: Color::Cmyk { c, m, y, k }, .. } = fill_of(&s, a) else { panic!("{:?}", fill_of(&s, a)) };
    // A press red: lots of M and Y, no cyan or black — not the naive (0, 1, 1, 0) necessarily.
    assert!(m > 0.8 && y > 0.8 && c < 0.05 && k < 0.05, "{c} {m} {y} {k}");
    // Swatches are converted too.
    assert!(s.doc().unwrap().doc.swatches.iter().filter_map(|w| w.paint.color()).all(|c| !matches!(c, Color::Rgb { .. })));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.color_mode, ColorMode::Rgb);
    assert_eq!(fill_of(&s, a), Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    assert!(s.execute("object.convertDocumentColorMode", &json!({"mode": "lab"})).is_err());
}

#[test]
fn document_mode_conversion_is_idempotent() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 10.0, 10.0, json!("#336699"));
    rect(&mut s, 20.0, 0.0, 10.0, 10.0, json!({"gray": 40}));
    s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
    let once = s.doc().unwrap().doc.clone();
    let r = s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
    assert_eq!(r["changed"], 0);
    assert_eq!(*s.doc().unwrap().doc, *once);
    s.execute("object.convertDocumentColorMode", &json!({"mode": "rgb"})).unwrap();
    let twice = s.doc().unwrap().doc.clone();
    assert_eq!(s.execute("object.convertDocumentColorMode", &json!({"mode": "rgb"})).unwrap()["changed"], 0);
    assert_eq!(*s.doc().unwrap().doc, *twice);
}

#[test]
fn rgb_cmyk_rgb_document_roundtrip_within_tolerance() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let cols = ["#cc9980", "#808080", "#4d7359", "#e6d94d"];
    let ids: Vec<NodeId> = cols.iter().enumerate().map(|(i, h)| rect(&mut s, i as f64 * 20.0, 0.0, 10.0, 10.0, json!(h))).collect();
    s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk", "intent": "relative"})).unwrap();
    s.execute("object.convertDocumentColorMode", &json!({"mode": "rgb"})).unwrap();
    for (id, h) in ids.iter().zip(cols) {
        let orig = Color::from_hex(h).unwrap().to_rgb();
        let back = fill_of(&s, *id).color().unwrap().to_rgb();
        let de = delta_e2000(lab_of_rgb(orig), lab_of_rgb(back));
        // Black-point compensation shifts shadows a little; everything stays within ~3 ΔE00.
        assert!(de < 3.0, "{h}: ΔE {de}");
    }
}

#[test]
fn swatch_links_survive_mode_conversion() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "Brand", "color": "#2a6fb0", "global": true})).unwrap();
    let a = NodeId(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"ids": [a.0], "swatch": "Brand"})).unwrap();
    s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
    let Paint::Solid { color, swatch, .. } = fill_of(&s, a) else { panic!() };
    assert_eq!(swatch.as_deref(), Some("Brand"));
    let sw = s.doc().unwrap().doc.swatches.iter().find(|w| w.name == "Brand").unwrap().paint.color().unwrap();
    assert!(matches!(color, Color::Cmyk { .. }));
    assert_eq!(color, sw, "object and swatch converted identically");
}

/// The process color the active color settings give `c` in CMYK (the default intent).
fn to_cmyk(c: Color) -> Color {
    let cms = cms::active();
    cms.convert(&c, cms::Model::Cmyk, cms.settings().intent)
}

/// A document with colors that no 8-bit hex value holds: a plain fill, a three-stop gradient, a
/// pattern fill, a global swatch on one object's fill and at a 50% tint on another's stroke, and a
/// spot swatch on a third object → (session, plain, gradient, patterned, the swatch's two users,
/// the spot user).
fn reusable_paints_document() -> (Session, [NodeId; 6]) {
    let mut s = session();
    let plain = rect(&mut s, 0.0, 0.0, 10.0, 10.0, json!(Color::rgb(0.123_457, 0.765_432, 0.333_333)));
    let grad = rect(&mut s, 20.0, 0.0, 10.0, 10.0, json!("#000000"));
    let stops = json!([
        {"offset": 0, "color": Color::rgb(0.912_345, 0.1, 0.2)},
        {"offset": 0.37, "color": Color::rgb(0.2, 0.876_543, 0.3)},
        {"offset": 1, "color": Color::rgb(0.3, 0.4, 0.654_321)},
    ]);
    s.execute("paint.setFill", &json!({"ids": [grad.0], "gradient": {"kind": "linear", "stops": stops}})).unwrap();
    let tile = rect(&mut s, 40.0, 0.0, 10.0, 10.0, json!(Color::rgb(0.6, 0.111_111, 0.9)));
    s.execute("object.pattern.make", &json!({"ids": [tile.0], "name": "Odd Tile", "edit": false})).unwrap();
    let patterned = rect(&mut s, 60.0, 0.0, 10.0, 10.0, json!("#000000"));
    s.execute("paint.setFill", &json!({"ids": [patterned.0], "swatch": "Odd Tile"})).unwrap();
    s.execute("swatch.new", &json!({"name": "Shared", "color": Color::rgb(0.271_937, 0.314_773, 0.583_119), "global": true})).unwrap();
    let filled = rect(&mut s, 0.0, 20.0, 10.0, 10.0, json!("#000000"));
    s.execute("paint.setFill", &json!({"ids": [filled.0], "swatch": "Shared"})).unwrap();
    let stroked = rect(&mut s, 20.0, 20.0, 10.0, 10.0, json!("#000000"));
    s.execute("paint.setStroke", &json!({"ids": [stroked.0], "swatch": "Shared", "tint": 50})).unwrap();
    s.execute("swatch.new", &json!({"name": "Spot Lab", "color": Color::Lab { l: 61.5, a: 42.25, b: -17.75 }, "global": true})).unwrap();
    s.execute("swatch.setSpot", &json!({"name": "Spot Lab"})).unwrap();
    let spot = rect(&mut s, 40.0, 20.0, 10.0, 10.0, json!("#000000"));
    s.execute("paint.setFill", &json!({"ids": [spot.0], "swatch": "Spot Lab"})).unwrap();
    (s, [plain, grad, patterned, filled, stroked, spot])
}

/// RGB → CMYK → Undo gives back the document bit for bit (no conversion back through the
/// profile), and Redo gives back the converted one.
#[test]
fn rgb_cmyk_undo_restores_every_color_exactly() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let (mut s, _) = reusable_paints_document();
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
    let converted = s.doc().unwrap().doc.clone();
    assert_ne!(*converted, *before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one Undo step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(*s.doc().unwrap().doc, *before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(*s.doc().unwrap().doc, *converted);
}

/// Each stop of a gradient converts on its own and keeps its offset.
#[test]
fn rgb_cmyk_converts_each_gradient_stop() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let (mut s, [_, grad, ..]) = reusable_paints_document();
    let Paint::Gradient(old) = fill_of(&s, grad) else { panic!("not a gradient") };
    s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
    let Paint::Gradient(new) = fill_of(&s, grad) else { panic!("not a gradient") };
    assert_eq!(new.gradient.stops.len(), 3);
    for (o, n) in old.gradient.stops.iter().zip(&new.gradient.stops) {
        assert_eq!(n.offset, o.offset);
        assert!(matches!(n.color, Color::Cmyk { .. }), "{:?}", n.color);
        assert_eq!(n.color, to_cmyk(o.color));
    }
}

/// Each point of a freeform gradient converts on its own, as gradient stops do.
#[test]
fn rgb_cmyk_converts_each_freeform_point() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let id = rect(&mut s, 10.0, 10.0, 50.0, 50.0, json!("#000000"));
    let stops = json!([{"offset": 0, "color": Color::rgb(0.912_345, 0.1, 0.2)}, {"offset": 1, "color": Color::rgb(0.3, 0.4, 0.654_321)}]);
    let points = json!([{"at": [20, 20], "color": Color::rgb(0.2, 0.876_543, 0.3)}, {"at": [50, 50], "color": Color::rgb(0.6, 0.111_111, 0.9)}]);
    let gradient = json!({"kind": "freeform", "stops": stops, "freeform": {"points": points}});
    s.execute("paint.setFill", &json!({"ids": [id.0], "gradient": gradient})).unwrap();
    let points = |s: &Session| match fill_of(s, id) {
        Paint::Gradient(g) => g.freeform.map(|f| f.points.iter().map(|p| p.color).collect::<Vec<_>>()).unwrap_or_default(),
        p => panic!("not a gradient: {p:?}"),
    };
    let old = points(&s);
    assert!(!old.is_empty(), "the freeform fill has points");
    s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
    assert_eq!(points(&s), old.into_iter().map(to_cmyk).collect::<Vec<_>>());
}

/// A pattern's tile art converts, and the art filled with the pattern keeps it.
#[test]
fn rgb_cmyk_converts_a_pattern_tile() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let (mut s, [_, _, patterned, ..]) = reusable_paints_document();
    let tile = |s: &Session| s.doc().unwrap().doc.pattern("Odd Tile").unwrap().art[0].appearance.fill_paint().color().unwrap();
    let old = tile(&s);
    s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
    assert!(matches!(tile(&s), Color::Cmyk { .. }), "{:?}", tile(&s));
    assert_eq!(tile(&s), to_cmyk(old));
    assert!(matches!(fill_of(&s, patterned), Paint::Pattern { ref pattern, .. } if pattern == "Odd Tile"), "{:?}", fill_of(&s, patterned));
}

/// A global swatch used in two places converts once: both uses keep the link and take the
/// converted swatch color (the 50% tint at that tint), not a conversion of their own.
#[test]
fn rgb_cmyk_converts_a_shared_swatch_once() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let (mut s, [.., filled, stroked, _]) = reusable_paints_document();
    let shared = |s: &Session| s.doc().unwrap().doc.swatch("Shared").unwrap().paint.color().unwrap();
    let old = shared(&s);
    s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
    let new = shared(&s);
    assert_eq!(new, to_cmyk(old));
    assert_eq!(fill_of(&s, filled), Paint::Solid { color: new, swatch: Some("Shared".into()), tint: 1.0 });
    let stroke = s.doc().unwrap().doc.node(stroked).unwrap().appearance.stroke_paint();
    assert_eq!(stroke, Paint::Solid { color: new.tinted(0.5), swatch: Some("Shared".into()), tint: 0.5 });
}

/// A spot color defined in Lab stays a spot color: its Lab definition, its link and its own
/// plate are kept.
#[test]
fn rgb_cmyk_keeps_a_spot_color() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let (mut s, [.., spot]) = reusable_paints_document();
    let swatch = |s: &Session| s.doc().unwrap().doc.swatch("Spot Lab").unwrap().clone();
    let (old_swatch, old_fill) = (swatch(&s), fill_of(&s, spot));
    s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
    assert_eq!(swatch(&s), old_swatch);
    assert!(swatch(&s).spot);
    assert_eq!(fill_of(&s, spot), old_fill);
    let plates = s.execute("color.plates", &json!({})).unwrap();
    assert!(plates["plates"].as_array().unwrap().iter().any(|p| p["name"] == "Spot Lab"), "{plates}");
}

/// A spot color defined in RGB stays a spot color with its own plate, and its definition
/// converts like any other swatch: the fill that uses it and a 40% tint stroke both take the
/// converted definition.
#[test]
fn rgb_cmyk_converts_an_rgb_spot_definition() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "Spot RGB", "color": Color::rgb(0.812_345, 0.234_567, 0.456_789), "global": true})).unwrap();
    s.execute("swatch.setSpot", &json!({"name": "Spot RGB"})).unwrap();
    let filled = rect(&mut s, 0.0, 0.0, 10.0, 10.0, json!("#000000"));
    s.execute("paint.setFill", &json!({"ids": [filled.0], "swatch": "Spot RGB"})).unwrap();
    let stroked = rect(&mut s, 20.0, 0.0, 10.0, 10.0, json!("#000000"));
    s.execute("paint.setStroke", &json!({"ids": [stroked.0], "swatch": "Spot RGB", "tint": 40})).unwrap();
    let swatch = |s: &Session| s.doc().unwrap().doc.swatch("Spot RGB").unwrap().clone();
    let old = swatch(&s).paint.color().unwrap();
    s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
    let sw = swatch(&s);
    assert!(sw.spot);
    let new = sw.paint.color().unwrap();
    assert!(matches!(new, Color::Cmyk { .. }), "{new:?}");
    assert_eq!(new, to_cmyk(old));
    assert_eq!(fill_of(&s, filled), Paint::Solid { color: new, swatch: Some("Spot RGB".into()), tint: 1.0 });
    let stroke = s.doc().unwrap().doc.node(stroked).unwrap().appearance.stroke_paint();
    assert_eq!(stroke, Paint::Solid { color: new.tinted(0.4), swatch: Some("Spot RGB".into()), tint: 0.4 });
    let plates = s.execute("color.plates", &json!({})).unwrap();
    assert!(plates["plates"].as_array().unwrap().iter().any(|p| p["name"] == "Spot RGB" && p["spot"] == true), "{plates}");
}

/// The fill of the first leaf object in the subtree of `id`, the object a paste or place reply
/// names.
fn leaf_fill_paint(s: &Session, id: &Value) -> Paint {
    let id = NodeId(id.as_u64().unwrap());
    let mut out = None;
    s.doc().unwrap().doc.node(id).unwrap().walk(&mut |n| {
        if out.is_none() && n.children().is_none() {
            out = Some(n.appearance.fill_paint());
        }
    });
    out.unwrap()
}

/// The color of [`leaf_fill_paint`].
fn leaf_fill(s: &Session, id: &Value) -> Color {
    leaf_fill_paint(s, id).color().unwrap()
}

/// Paste, Paste in Front, Paste on All Artboards and a drop from an RGB document into a document
/// in CMYK mode bring RGB colors in as CMYK, as Document Color Mode converts them: a plain fill,
/// each gradient stop, a global swatch and a tint of it (both linked to the converted swatch). A
/// spot color defined in Lab keeps its Lab definition.
#[test]
fn paste_into_a_cmyk_document_converts_rgb_colors() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let (mut s, [plain, grad, _, filled, stroked, spot]) = reusable_paints_document();
    let old_plain = fill_of(&s, plain).color().unwrap();
    let Paint::Gradient(old_grad) = fill_of(&s, grad) else { panic!("not a gradient") };
    let old_shared = s.doc().unwrap().doc.swatch("Shared").unwrap().paint.color().unwrap();
    let old_spot = fill_of(&s, spot);
    let source = s.documents()[0].uid;
    s.execute("select.set", &json!({"ids": [plain.0]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
    let r = s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(leaf_fill(&s, &r["ids"][0]), to_cmyk(old_plain));
    for cmd in ["edit.pasteInFront", "edit.pasteOnAllArtboards"] {
        let r = s.execute(cmd, &json!({})).unwrap();
        assert_eq!(leaf_fill(&s, &r["ids"][0]), to_cmyk(old_plain), "{cmd}");
    }
    let drop = |s: &mut Session, id: NodeId| {
        let r = s.execute("edit.dropSelection", &json!({"sourceDocument": source, "ids": [id.0], "grab": [5, 5], "at": [50, 50]})).unwrap();
        NodeId(r["ids"][0].as_u64().unwrap())
    };
    let g = drop(&mut s, grad);
    let Paint::Gradient(new_grad) = fill_of(&s, g) else { panic!("not a gradient") };
    let stops = |g: &vectorcraft_color::GradientPaint| g.gradient.stops.iter().map(|st| st.color).collect::<Vec<_>>();
    assert_eq!(stops(&new_grad), stops(&old_grad).into_iter().map(to_cmyk).collect::<Vec<_>>());
    let shared = to_cmyk(old_shared);
    let f = drop(&mut s, filled);
    assert_eq!(fill_of(&s, f), Paint::Solid { color: shared, swatch: Some("Shared".into()), tint: 1.0 });
    assert_eq!(s.doc().unwrap().doc.swatch("Shared").unwrap().paint.color(), Some(shared));
    let t = drop(&mut s, stroked);
    let stroke = s.doc().unwrap().doc.node(t).unwrap().appearance.stroke_paint();
    assert_eq!(stroke, Paint::Solid { color: shared.tinted(0.5), swatch: Some("Shared".into()), tint: 0.5 });
    let p = drop(&mut s, spot);
    assert_eq!(fill_of(&s, p), old_spot, "the spot color keeps its Lab definition");
}

/// Objects pasted back into the CMYK document they were copied from keep an RGB color they hold,
/// and a paste into an RGB document keeps RGB colors.
#[test]
fn paste_keeps_rgb_in_its_own_document_and_in_rgb_documents() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
    let id = rect(&mut s, 0.0, 0.0, 10.0, 10.0, json!("#000000"));
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": "#3366cc", "keepModel": true})).unwrap();
    let blue = Color::from_hex("#3366cc").unwrap();
    assert_eq!(fill_of(&s, id).color(), Some(blue));
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let r = s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(leaf_fill(&s, &r["ids"][0]), blue, "back in its own document");
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let r = s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(leaf_fill(&s, &r["ids"][0]), blue, "in an RGB document");
}

/// Swatch conflicts are listed as the paste brings the swatches: an RGB global swatch pasted into
/// a CMYK document whose swatch of that name holds its CMYK conversion is no conflict.
#[test]
fn swatch_conflicts_compare_the_cmyk_colors_a_paste_brings() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let (mut s, [.., filled, _, _]) = reusable_paints_document();
    let old_shared = s.doc().unwrap().doc.swatch("Shared").unwrap().paint.color().unwrap();
    s.execute("select.set", &json!({"ids": [filled.0]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
    s.execute("swatch.new", &json!({"name": "Shared", "color": to_cmyk(old_shared), "global": true})).unwrap();
    assert_eq!(s.execute("clipboard.conflicts", &json!({})).unwrap()["swatches"], json!([]));
    // The paste agrees: the object links to the document's swatch, and nothing comes in renamed.
    let r = s.execute("edit.paste", &json!({"swatchConflict": "add"})).unwrap();
    assert_eq!(r["renamed"], json!([]), "{r}");
    assert_eq!(leaf_fill_paint(&s, &r["ids"][0]), Paint::Solid { color: to_cmyk(old_shared), swatch: Some("Shared".into()), tint: 1.0 });
    // A swatch of that name with another color still conflicts.
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
    s.execute("swatch.new", &json!({"name": "Shared", "color": {"c": 10, "m": 0, "y": 0, "k": 0}, "global": true})).unwrap();
    assert_eq!(s.execute("clipboard.conflicts", &json!({})).unwrap()["swatches"].as_array().map(Vec::len), Some(1));
}

/// Placing an SVG file or a library graphic into a document in CMYK mode brings its RGB colors in
/// as CMYK; in an RGB document they stay RGB.
#[test]
fn place_into_a_cmyk_document_converts_rgb_colors() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="20" height="20" fill="#3366cc"/></svg>"##;
    let place = json!({"name": "blue.svg", "dataBase64": vectorcraft_format::base64_encode(svg)});
    let blue = Color::from_hex("#3366cc").unwrap();
    let mut s = session();
    let red = rect(&mut s, 0.0, 0.0, 10.0, 10.0, json!("#cc3322"));
    s.execute("select.set", &json!({"ids": [red.0]})).unwrap();
    let item = s.execute("library.add", &json!({"kind": "graphic"})).unwrap()["id"].clone();
    let r = s.execute("file.place", &place).unwrap();
    assert_eq!(leaf_fill(&s, &r["ids"][0]), blue, "an RGB document keeps RGB");
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
    let r = s.execute("file.place", &place).unwrap();
    assert_eq!(leaf_fill(&s, &r["ids"][0]), to_cmyk(blue));
    let r = s.execute("library.use", &json!({"kind": "graphic", "item": item})).unwrap();
    assert_eq!(leaf_fill(&s, &r["ids"][0]), to_cmyk(Color::from_hex("#cc3322").unwrap()));
}

/// A VectorCraft document placed as an editable copy into a document in CMYK mode brings its
/// global swatch as CMYK, and a tint of it stays linked to the converted swatch at its tint.
#[test]
fn place_into_a_cmyk_document_converts_the_swatches_it_brings() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let blue = Color::from_hex("#3366cc").unwrap();
    let mut src = session();
    src.execute("swatch.new", &json!({"name": "Placed Blue", "color": "#3366cc", "global": true})).unwrap();
    let id = rect(&mut src, 0.0, 0.0, 10.0, 10.0, json!("#000000"));
    src.execute("paint.setFill", &json!({"ids": [id.0], "swatch": "Placed Blue", "tint": 50})).unwrap();
    let bytes = vectorcraft_format::save_file(&src.doc().unwrap().doc);
    let place = json!({"name": "art.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&bytes)});
    let mut s = session();
    s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
    let r = s.execute("file.place", &place).unwrap();
    let swatch = to_cmyk(blue);
    assert_eq!(s.doc().unwrap().doc.swatch("Placed Blue").unwrap().paint.color(), Some(swatch));
    let mut fills = vec![];
    s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().walk(&mut |n| {
        if n.children().is_none() && n.appearance.fill_paint() != Paint::None {
            fills.push(n.appearance.fill_paint());
        }
    });
    assert_eq!(fills, [Paint::Solid { color: swatch.tinted(0.5), swatch: Some("Placed Blue".into()), tint: 0.5 }]);
}

/// Brush art uses a linked tint, while the stroke overrides the library's Hue Shift key.
fn tint_key_document() -> (Session, NodeId, Color) {
    let mut s = session();
    let base = Color::rgb(0.2, 0.4, 0.6);
    s.execute("swatch.new", &json!({"name": "Brush Ink", "color": base, "global": true})).unwrap();
    let art = rect(&mut s, 0.0, 0.0, 20.0, 5.0, json!(base));
    s.execute("paint.setFill", &json!({"ids": [art.0], "swatch": "Brush Ink", "tint": 50})).unwrap();
    s.execute("brush.new", &json!({"type": "art", "name": "Tint Bar", "ids": [art.0]})).unwrap();
    let stroke = rect(&mut s, 30.0, 0.0, 20.0, 10.0, json!("#000000"));
    s.execute("select.set", &json!({"ids": [stroke.0]})).unwrap();
    s.execute("brush.apply", &json!({"name": "Tint Bar"})).unwrap();
    s.execute("brush.objectOptions", &json!({"params": {"colorization": {"method": "hueShift", "key": base.tinted(0.5)}}})).unwrap();
    (s, stroke, base)
}

fn stroke_key(a: &vectorcraft_doc::Appearance) -> Color {
    serde_json::from_value(a.stroke().unwrap().brush_options["colorization"]["key"].clone()).unwrap()
}

/// Clipboard conversion keeps overrides aligned with converted brush art.
#[test]
fn pasted_stroke_keys_follow_linked_brush_tints() {
    check_transferred_stroke_keys(false);
}

/// Embedded placement keeps overrides aligned with converted brush art.
#[test]
fn placed_stroke_keys_follow_linked_brush_tints() {
    check_transferred_stroke_keys(true);
}

fn check_transferred_stroke_keys(place: bool) {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let (mut s, stroke, base) = tint_key_document();
    let bytes = vectorcraft_format::save_file(&s.doc().unwrap().doc);
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100, "colorMode": "cmyk"})).unwrap();
    let (cmd, params) = if place {
        ("file.place", json!({"name": "brush.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&bytes)}))
    } else {
        ("edit.paste", json!({}))
    };
    let r = s.execute(cmd, &params).unwrap();
    let mut keys = Vec::new();
    s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().walk(&mut |n| {
        if n.appearance.stroke().is_some_and(|st| st.brush.is_some()) {
            keys.push(stroke_key(&n.appearance));
        }
    });
    assert!(!keys.is_empty(), "{cmd} brings the brushed stroke {stroke:?}");
    assert!(keys.iter().all(|key| *key == to_cmyk(base).tinted(0.5)), "{cmd}: {keys:?}");
}

/// Graphic styles need the same matching pass; unmatched and unreadable overrides remain usable.
#[test]
fn brush_key_conversion_handles_styles_unmatched_and_unreadable_keys() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let (s, stroke, base) = tint_key_document();
    let original = &s.doc().unwrap().doc;
    let independent = Color::rgb(0.9, 0.1, 0.3);
    for (brush, key) in [
        (Some("Tint Bar"), json!(base.tinted(0.5))),
        (Some("Tint Bar"), json!(independent)),
        (Some("Missing"), json!(independent)),
        (None, json!(independent)),
        (Some("Tint Bar"), json!("invalid")),
    ] {
        let mut d = (**original).clone();
        let n = d.node_mut(stroke).unwrap();
        let st = n.appearance.stroke_mut().unwrap();
        st.brush = brush.map(str::to_string);
        st.brush_options.insert("colorization".into(), json!({"method": "hueShift", "key": key}));
        let appearance = (*n.appearance).clone();
        d.graphic_styles.push(vectorcraft_doc::GraphicStyle::new("Brushed", appearance));
        cmd::colormgmt::convert_art_and_style_colors(&mut d, &|c| to_cmyk(*c));
        for appearance in [&d.node(stroke).unwrap().appearance, &d.graphic_styles.last().unwrap().appearance] {
            let actual = &appearance.stroke().unwrap().brush_options["colorization"]["key"];
            if key.is_string() {
                assert_eq!(actual, &key, "unreadable overrides stay unchanged");
            } else {
                let want = if key == json!(base.tinted(0.5)) { to_cmyk(base).tinted(0.5) } else { to_cmyk(independent) };
                assert_eq!(serde_json::from_value::<Color>(actual.clone()).unwrap(), want, "brush: {brush:?}");
            }
        }
    }
}

#[test]
fn gamut_check_flags_unprintable_colours() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 10.0, 10.0, json!("#0000ff"));
    rect(&mut s, 20.0, 0.0, 10.0, 10.0, json!("#cc9980"));
    s.execute("select.set", &json!({"ids": []})).unwrap();
    let r = s.execute("color.gamutCheck", &json!({})).unwrap();
    let hexes: Vec<&str> = r["outOfGamut"].as_array().unwrap().iter().map(|v| v["hex"].as_str().unwrap()).collect();
    assert!(hexes.contains(&"#0000ff"), "{r}");
    assert!(!hexes.contains(&"#cc9980"), "{r}");
    let r = s.execute("color.gamutCheck", &json!({"colors": ["#00ff00", {"c": 100, "m": 0, "y": 0, "k": 0}]})).unwrap();
    assert_eq!(r["checked"], 2);
    assert_eq!(r["outOfGamut"].as_array().unwrap().len(), 1);
    // A color it can't read, a hex color with an alpha part included, is an error, not skipped.
    for bad in ["#0000ff80", "nope"] {
        assert!(s.execute("color.gamutCheck", &json!({"colors": ["#00ff00", bad]})).is_err(), "{bad}");
    }
}

#[test]
fn convert_query_and_intents() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let q = |s: &mut Session, intent: &str| s.execute("color.convert", &json!({"color": "#0000ff", "to": "cmyk", "intent": intent})).unwrap();
    let p = q(&mut s, "perceptual");
    let r = q(&mut s, "relative");
    assert_ne!(p["values"], r["values"], "intents differ");
    assert_eq!(r["outOfGamut"], true);
    let lab = s.execute("color.convert", &json!({"color": "#ff0000", "to": "lab"})).unwrap();
    let l = lab["values"][0].as_f64().unwrap();
    assert!((l - 54.3).abs() < 1.0, "sRGB red L* (D50) ≈ 54.3: {lab}");
    let g = s.execute("color.convert", &json!({"color": "#808080", "to": "gray"})).unwrap();
    assert!((g["values"][0].as_f64().unwrap() - 0.5).abs() < 0.02, "{g}");
    assert!(s.execute("color.convert", &json!({"color": "#808080", "to": "hsv"})).is_err());
    assert!(s.execute("color.convert", &json!({"color": "#808080", "intent": "vivid"})).is_err());
}

/// `to: "oklch"` answers the OKLCH of the color's display sRGB, which converts back to the color;
/// a CMYK color's display color, not its naive separation, sets them.
#[test]
fn convert_to_oklch_answers_lightness_chroma_and_hue() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let r = s.execute("color.convert", &json!({"color": "#ff0000", "to": "oklch"})).unwrap();
    assert_eq!(r["model"], "oklch");
    let v: Vec<f64> = r["values"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    assert!((v[0] - 62.80).abs() < 0.005 && (v[1] - 0.2577).abs() < 5e-5 && (v[2] - 29.23).abs() < 0.005, "{r}");
    let (rgb, lowered) = vectorcraft_color::oklab::from_oklch(v[0] / 100.0, v[1], v[2]);
    assert!(!lowered);
    assert_eq!(Color::rgb(rgb[0], rgb[1], rgb[2]).to_hex(), "#ff0000");
    assert_eq!(r["hex"], "#ff0000");
    let gray = s.execute("color.convert", &json!({"color": "#808080", "to": "oklch"})).unwrap();
    assert_eq!(gray["values"][2], 0.0, "{gray}");
    let ink = json!({"c": 1.0, "m": 0.0, "y": 0.0, "k": 0.0});
    let cyan = s.execute("color.convert", &json!({"color": ink, "to": "oklch"})).unwrap();
    let shown = vectorcraft_color::oklab::to_oklch(cms::active().display_rgb(&Color::cmyk(1.0, 0.0, 0.0, 0.0)));
    let naive = vectorcraft_color::oklab::to_oklch([0.0, 1.0, 1.0]);
    let c: Vec<f64> = cyan["values"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    let got = [c[0] / 100.0, c[1], c[2]];
    assert!((0..3).all(|i| (got[i] - shown[i]).abs() < 1e-9) && shown[1] > 0.05, "{cyan} {shown:?}");
    assert!((got[0] - naive[0]).abs() > 0.02, "{cyan} {naive:?}");
    // A Lab color outside sRGB answers the OKLCH of its color clipped to sRGB.
    let vivid = s.execute("color.convert", &json!({"color": {"l": 50.0, "a": 100.0, "b": 0.0}, "to": "oklch"})).unwrap();
    let w: Vec<f64> = vivid["values"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    let shown = cms::active().display_rgb(&Color::lab(50.0, 100.0, 0.0)).map(|v| v.clamp(0.0, 1.0));
    let clipped = vectorcraft_color::oklab::to_oklch(shown);
    assert!((w[0] / 100.0 - clipped[0]).abs() < 1e-9 && (w[1] - clipped[1]).abs() < 1e-9, "{vivid} {clipped:?}");
    assert!((w[2] - clipped[2]).abs() < 1e-9 && (0.0..360.0).contains(&w[2]), "{vivid} {clipped:?}");
    assert!(vectorcraft_color::oklab::in_srgb(vectorcraft_color::oklab::oklch_to_srgb(w[0] / 100.0, w[1], w[2])), "{vivid}");
    // RGB numbers past 0..1 answer the OKLCH of the clipped color `hex` reports: white.
    let past = s.execute("color.convert", &json!({"color": [2.0, 2.0, 2.0], "to": "oklch"})).unwrap();
    assert_eq!(past["hex"], "#ffffff");
    let l = past["values"][0].as_f64().unwrap();
    assert!((l - 100.0).abs() < 0.01 && past["values"][1].as_f64().unwrap() < 1e-3, "{past}");
}

/// `color.parse` reads each notation into an RGB color, its hex and the alpha as a percentage (null
/// when the text gives none), and answers an error for anything else.
#[test]
fn parse_reads_hex_with_alpha_and_css_colors() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let mut parse = |text: &str| s.execute("color.parse", &json!({ "text": text }));
    for (text, opacity) in [
        ("#33669980", json!(50.2)),
        ("33669980", json!(50.2)),
        ("#3698", json!(53.33)),
        ("#336699", Value::Null),
        ("#369", Value::Null),
        ("rgb(51 102 153 / 50%)", json!(50.0)),
        ("rgba(51, 102, 153, 0.25)", json!(25.0)),
        ("rgb(20% 40% 60%)", Value::Null),
        ("hsl(210 50% 40%)", Value::Null),
        ("hsla(210deg, 50%, 40%, 1)", json!(100.0)),
    ] {
        let r = parse(text).unwrap();
        assert_eq!(r["hex"], "#336699", "{text}: {r}");
        assert_eq!(r["opacity"], opacity, "{text}: {r}");
        let c: Color = serde_json::from_value(r["color"].clone()).unwrap();
        let Color::Rgb { r: red, g, b } = c else { panic!("{text}: {c:?}") };
        assert_eq!([red, g, b].map(|v| (v * 255.0).round() as u8), [0x33, 0x66, 0x99], "{text}");
    }
    let red = parse("oklch(62.8% 0.2577 29.23 / 0.5)").unwrap();
    assert_eq!((&red["hex"], &red["opacity"]), (&json!("#ff0000"), &json!(50.0)), "{red}");
    let message = "`text` must be a hex color (#rgb, #rgba, #rrggbb or #rrggbbaa) or a CSS rgb(), hsl() or oklch() color of at most 48 characters";
    let long = format!("rgb(1 2 3{})", " ".repeat(40));
    for bad in ["", "#12345", "#gggggg", "rgb(1, 2%, 3)", "rgb(1 2)", "oklch(0.5, 0.1, 30)", "cmyk 0 100 100 0", "red", long.as_str()] {
        let e = parse(bad).unwrap_err().to_string();
        assert!(e.ends_with(message), "{bad:?}: {e}");
    }
    assert!(parse_err(&mut s, json!({})).ends_with("missing `text`"));
    assert!(parse_err(&mut s, json!({"text": 5})).ends_with("`text` must be a string"));
}

fn parse_err(s: &mut Session, p: Value) -> String {
    s.execute("color.parse", &p).unwrap_err().to_string()
}

/// `color.format` writes each notation, with the opacity only where it belongs, and `color.parse`
/// reads every notation but CMYK back to the same color and opacity.
#[test]
fn format_writes_each_notation_and_parse_reads_it_back() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let s = &mut s;
    let fmt = |s: &mut Session, color: Value, opacity: Value, notation: &str| {
        let r = s.execute("color.format", &json!({ "color": color, "opacity": opacity, "notation": notation })).unwrap();
        r["text"].as_str().unwrap().to_string()
    };
    let blue = json!("#336699");
    for (notation, at_half, at_full) in [
        ("hex", "#336699", "#336699"),
        ("hexAlpha", "#33669980", "#336699ff"),
        ("rgb", "rgb(51 102 153 / 50%)", "rgb(51 102 153)"),
        ("hsl", "hsl(210 50% 40% / 50%)", "hsl(210 50% 40%)"),
    ] {
        assert_eq!(fmt(s, blue.clone(), json!(50), notation), at_half, "{notation}");
        assert_eq!(fmt(s, blue.clone(), Value::Null, notation), at_full, "{notation}");
    }
    let oklch = fmt(s, blue.clone(), json!(25), "oklch");
    assert!(oklch.starts_with("oklch(") && oklch.ends_with(" / 25%)"), "{oklch}");
    // The working CMYK numbers through the color settings, as color.convert gives them.
    let cmyk = s.execute("color.convert", &json!({ "color": "#336699", "to": "cmyk" })).unwrap();
    let pct: Vec<f64> = cmyk["values"].as_array().unwrap().iter().map(|v| (v.as_f64().unwrap() * 100.0).round() + 0.0).collect();
    let expected = format!("C={} M={} Y={} K={}", pct[0], pct[1], pct[2], pct[3]);
    assert_eq!(expected, "C=87 M=61 Y=19 K=0", "the default color settings, as docs/mcp.md gives them");
    assert_eq!(fmt(s, blue.clone(), json!(50), "cmyk"), expected);
    assert_eq!(fmt(s, json!({"c": 10, "m": 20, "y": 30, "k": 0}), Value::Null, "cmyk"), "C=10 M=20 Y=30 K=0", "a CMYK color keeps its values");
    assert_eq!(fmt(s, json!({"gray": 40}), Value::Null, "cmyk"), "C=0 M=0 Y=0 K=40");
    for color in [json!("#336699"), json!("#0a0b0c"), json!("#ff0000"), json!("#ffffff"), json!({"c": 100, "m": 0, "y": 0, "k": 0})] {
        for (notation, opacity) in [("hex", Value::Null), ("hexAlpha", json!(40)), ("rgb", json!(12.5)), ("hsl", json!(99.99)), ("oklch", json!(0))] {
            let text = fmt(s, color.clone(), opacity.clone(), notation);
            let shown = fmt(s, color.clone(), Value::Null, "hex");
            let r = s.execute("color.parse", &json!({ "text": text })).unwrap();
            assert_eq!(r["hex"], json!(shown), "{color} {notation}: {text}");
            match notation {
                "hex" => assert_eq!(r["opacity"], Value::Null, "{text}"),
                "hexAlpha" => assert_eq!(r["opacity"], json!(40.0), "{text}"),
                _ => assert_eq!(r["opacity"], opacity.as_f64().map_or(Value::Null, |o| json!(o)), "{text}"),
            }
        }
    }
}

/// `color.format` refuses a missing or wrong color, opacity or notation.
#[test]
fn format_refuses_bad_params() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let mut err = |p: Value| s.execute("color.format", &p).unwrap_err().to_string();
    let notation = "`notation` must be hex, hexAlpha, rgb, hsl, oklch or cmyk";
    assert!(err(json!({"color": "#336699"})).ends_with(notation));
    assert!(err(json!({"color": "#336699", "notation": "css"})).ends_with(notation));
    assert!(err(json!({"color": "#336699", "notation": "HEX"})).ends_with(notation));
    assert!(err(json!({"color": "#336699", "notation": 1})).ends_with("`notation` must be a string"));
    assert!(err(json!({"notation": "hex"})).ends_with("missing or invalid `color`"));
    assert!(err(json!({"color": "#33669980", "notation": "hex"})).ends_with("missing or invalid `color`"));
    for opacity in [json!(-1), json!(101), json!("50"), json!(true)] {
        assert!(
            err(json!({"color": "#336699", "opacity": opacity, "notation": "rgb"})).ends_with("`opacity` must be a number from 0 to 100"),
            "{opacity}"
        );
    }
}

#[test]
fn assign_profile_is_stored_and_undoable() {
    if !super::in_own_process("tests::colormgmt::assign_profile_is_stored_and_undoable") {
        return;
    }
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let r = s.execute("edit.assignProfile", &json!({"cmyk": cms::GENERIC_CMYK})).unwrap();
    assert_eq!(r["cmyk"], cms::GENERIC_CMYK);
    assert_eq!(cmd::colormgmt::doc_profiles(&s.doc().unwrap().doc).1.as_deref(), Some(cms::GENERIC_CMYK));
    assert!(s.execute("edit.assignProfile", &json!({"cmyk": "No Such Profile"})).is_err());
    assert!(s.execute("edit.assignProfile", &json!({"rgb": cms::GENERIC_CMYK})).is_err(), "kind must match");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(cmd::colormgmt::doc_profiles(&s.doc().unwrap().doc), (None, None));
}

/// Assigning the working profiles leaves the active color settings and the other documents'
/// revisions unchanged.
#[test]
fn assigning_the_working_profiles_keeps_the_active_color_settings() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let working = cms::active_settings();
    let active = cms::active();
    let other = s.documents()[0].revision;
    let r = s.execute("edit.assignProfile", &json!({"rgb": working.rgb, "cmyk": working.cmyk})).unwrap();
    assert_eq!((r["rgb"].as_str(), r["cmyk"].as_str()), (Some(working.rgb.as_str()), Some(working.cmyk.as_str())));
    assert_eq!(cmd::colormgmt::doc_profiles(&s.doc().unwrap().doc), (Some(working.rgb.clone()), Some(working.cmyk.clone())));
    assert!(std::sync::Arc::ptr_eq(&active, &cms::active()), "the active color settings were replaced");
    assert_eq!(s.documents()[0].revision, other, "the other document's revision changed");
}

/// An RGB color given to a command in a CMYK document converts through the profile the document is
/// assigned, even after another session brought a document without one to the front and so put
/// the working spaces back as the active settings of the process.
#[test]
fn new_colors_convert_through_the_front_documents_own_profile() {
    if !super::in_own_process("tests::colormgmt::new_colors_convert_through_the_front_documents_own_profile") {
        return;
    }
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100, "colorMode": "cmyk"})).unwrap();
    s.execute("edit.assignProfile", &json!({"cmyk": cms::FOGRA51_CMYK})).unwrap();
    let rgb = Color::rgb(51.0 / 255.0, 128.0 / 255.0, 204.0 / 255.0);
    let convert = |c: &cms::Cms| c.convert(&rgb, cms::Model::Cmyk, c.settings().intent);
    let own = convert(&cmd::colormgmt::doc_cms(&s.doc().unwrap().doc));
    let working = convert(&cms::working());
    assert_ne!(own, working, "the assigned profile converts the color differently");
    // Before each command, another session brings a new document without profiles to the front.
    let mut other = Session::new();
    let mut working_in_front = || {
        other.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        assert_eq!(convert(&cms::active()), working, "the other session's document put the working spaces in place");
    };
    let mut swatch = |s: &mut Session, p: Value| {
        working_in_front();
        let name = s.execute("swatch.new", &p).unwrap()["name"].as_str().unwrap().to_string();
        s.doc().unwrap().doc.swatch(&name).and_then(|w| w.paint.color())
    };
    assert_eq!(swatch(&mut s, json!({"name": "Sky", "color": "#3380cc"})), Some(own), "an RGB color stored as CMYK");
    assert_eq!(swatch(&mut s, json!({"name": "Sea", "color": "#3380cc", "mode": "cmyk"})), Some(own), "a color converted to a mode");
}

/// Mixed models use the document profiles before mixing inks; shared RGB points keep their
/// authoring components, even when another document has made the working spaces active.
#[test]
fn mixed_freeform_points_store_through_the_documents_own_profiles() {
    if !super::in_own_process("tests::colormgmt::mixed_freeform_points_store_through_the_documents_own_profiles") {
        return;
    }
    use craft_geom::{Point, Rect};
    use vectorcraft_color::{Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint};
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100, "colorMode": "cmyk"})).unwrap();
    s.execute("edit.assignProfile", &json!({"rgb": cms::WIDE_GAMUT_RGB})).unwrap();
    for second in [Color::cmyk(0.1, 0.7, 0.2, 0.0), Color::rgb(0.8, 0.2, 0.1)] {
        let mut g = GradientPaint::new(Gradient::new(GradientKind::Freeform, vec![]));
        g.set_freeform(Freeform {
            points: vec![FreeformPoint::new((0.0, 0.0).into(), Color::rgb(0.2, 0.6, 0.3)), FreeformPoint::new((20.0, 10.0).into(), second)],
            ..Default::default()
        });
        let bounds = Rect::new(0.0, 0.0, 20.0, 10.0);
        let at = Point::new(10.0, 5.0);
        let d = &s.doc().unwrap().doc;
        let own = cmd::colormgmt::doc_cms(d);
        let green = Color::rgb(0.2, 0.6, 0.3);
        assert_ne!(own.display_rgb(&green), cms::working().display_rgb(&green), "the assigned profile shows RGB differently");
        // Another session's document puts the working spaces in place as the active settings.
        Session::new().execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let (stored, _) = cmd::expand::gradient_sampler(&g, bounds, d)(at);
        if let Color::Rgb { r, g, b } = second {
            let Color::Rgb { r: sr, g: sg, b: sb } = stored else { panic!("shared RGB stays RGB: {stored:?}") };
            assert!(
                (sr - (0.2 + r) / 2.0).abs() < 1e-5 && (sg - (0.6 + g) / 2.0).abs() < 1e-5 && (sb - (0.3 + b) / 2.0).abs() < 1e-5,
                "mixed in the authoring model: {stored:?}"
            );
        } else {
            let Color::Cmyk { c, m, y, k } = stored else { panic!("stored as CMYK: {stored:?}") };
            // Halfway between the two points: the mean of their inks, separated through the
            // document's own profiles.
            let intent = own.settings().intent;
            let [gc, gm, gy, gk] = own.to_cmyk(&green, intent);
            let other = own.to_cmyk(&second, intent);
            let want: [f32; 4] = std::array::from_fn(|i| ([gc, gm, gy, gk][i] + other[i]) / 2.0);
            assert!([c, m, y, k].iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-3), "mixed as inks: {stored:?} vs {want:?}");
            let working = cms::working().to_cmyk(&green, intent);
            assert!(working.iter().zip([gc, gm, gy, gk]).any(|(a, b)| (a - b).abs() > 1e-3), "the working profiles separate green differently");
        }
    }
}

/// A linear gradient from cyan to an RGB green, sampled for a CMYK document whose assigned RGB
/// profile is not the working one, separates the green stop through the document's own profiles
/// and mixes the inks.
#[test]
fn mixed_gradient_stops_separate_through_the_documents_own_profiles() {
    if !super::in_own_process("tests::colormgmt::mixed_gradient_stops_separate_through_the_documents_own_profiles") {
        return;
    }
    use craft_geom::{Point, Rect};
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100, "colorMode": "cmyk"})).unwrap();
    s.execute("edit.assignProfile", &json!({"rgb": cms::WIDE_GAMUT_RGB})).unwrap();
    let (cyan, green) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::rgb(0.2, 0.6, 0.3));
    let g = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, cyan), GradientStop::new(1.0, green)]));
    let bounds = Rect::new(0.0, 0.0, 20.0, 10.0);
    let d = &s.doc().unwrap().doc;
    let own = cmd::colormgmt::doc_cms(d);
    let ink = |cms: &cms::Cms| cms.to_cmyk(&green, cms.settings().intent);
    let (theirs, working) = (ink(&own), ink(&cms::working()));
    assert!(theirs.iter().zip(working).any(|(a, b)| (a - b).abs() > 0.01), "the assigned profile separates green differently");
    // Another session's document puts the working spaces in place as the active settings.
    Session::new().execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let sample = cmd::expand::gradient_sampler(&g, bounds, d);
    let inks = |p: Point| match sample(p).0 {
        Color::Cmyk { c, m, y, k } => [c, m, y, k],
        c => panic!("CMYK expected: {c:?}"),
    };
    let close = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4);
    assert!(close(inks(Point::new(20.0, 5.0)), theirs), "the green stop: {:?} vs {theirs:?}", inks(Point::new(20.0, 5.0)));
    let half: [f32; 4] = std::array::from_fn(|i| ([1.0, 0.0, 0.0, 0.0][i] + theirs[i]) / 2.0);
    assert!(close(inks(Point::new(10.0, 5.0)), half), "halfway, half of each stop's inks: {:?} vs {half:?}", inks(Point::new(10.0, 5.0)));
}

#[test]
fn proof_colors_simulate_press_on_screen() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 100.0, json!("#0000ff"));
    let doc = s.doc().unwrap().doc.clone();
    assert_eq!(render(&doc, RenderOptions::default()).pixel(50, 50), [0, 0, 255, 255]);
    let proofed = render(&doc, RenderOptions { proof: Some(ProofSetup::default()), ..Default::default() }).pixel(50, 50);
    assert_ne!(proofed, [0, 0, 255, 255]);
    assert!(proofed[2] > proofed[0] && proofed[2] > proofed[1], "still blue: {proofed:?}");
    let de = delta_e2000(lab_of_rgb([0.0, 0.0, 1.0]), lab_of_rgb(proofed.map(|v| v as f32 / 255.0)[..3].try_into().unwrap()));
    assert!(de > 5.0, "out-of-gamut blue visibly changes: ΔE {de}");
    // Colour-blindness proof.
    let pr = render(&doc, RenderOptions { proof: Some(ProofSetup { target: ProofTarget::Protanopia, ..Default::default() }), ..Default::default() });
    assert_ne!(pr.pixel(50, 50), [0, 0, 255, 255]);
}

#[test]
fn separation_plates_render_ink_coverage() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 50.0, 100.0, json!({"c": 100, "m": 0, "y": 0, "k": 0}));
    rect(&mut s, 50.0, 0.0, 50.0, 100.0, json!({"c": 0, "m": 50, "y": 0, "k": 0}));
    let doc = s.doc().unwrap().doc.clone();
    let plate = |name: &str| {
        render(&doc, RenderOptions { proof: Some(ProofSetup { separations: Some(vec![name.into()]), ..Default::default() }), ..Default::default() })
    };
    let c = plate("Cyan");
    assert_eq!(c.pixel(25, 50), [0, 0, 0, 255], "100% cyan is solid on the cyan plate");
    assert_eq!(c.pixel(75, 50), [255, 255, 255, 255], "no cyan in the magenta object");
    let m = plate("Magenta");
    assert_eq!(m.pixel(25, 50), [255, 255, 255, 255]);
    let v = m.pixel(75, 50)[0] as i32;
    assert!((v - 128).abs() <= 2, "50% magenta renders as 50% grey: {v}");
    assert_eq!(plate("Black").pixel(25, 50), [255, 255, 255, 255]);
    // Composite of C+M only shows the magenta object in magenta ink.
    let cm = render(
        &doc,
        RenderOptions { proof: Some(ProofSetup { separations: Some(vec!["Magenta".into()]), ..Default::default() }), ..Default::default() },
    );
    assert_eq!(cm.pixel(25, 50)[0], 255);
    let all = render(
        &doc,
        RenderOptions {
            proof: Some(ProofSetup {
                separations: Some(vec!["Cyan".into(), "Magenta".into(), "Yellow".into(), "Black".into()]),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    let p = all.pixel(25, 50);
    assert!(p[0] < 40 && p[2] > 200, "composite cyan: {p:?}");
}

#[test]
fn rgb_art_separates_with_gcr() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 100.0, json!("#000000"));
    let doc = s.doc().unwrap().doc.clone();
    let k = render(
        &doc,
        RenderOptions { proof: Some(ProofSetup { separations: Some(vec!["Black".into()]), ..Default::default() }), ..Default::default() },
    )
    .pixel(50, 50);
    assert!((20..=30).contains(&k[0]), "RGB black carries 90% black: {k:?}");
    let c = render(
        &doc,
        RenderOptions { proof: Some(ProofSetup { separations: Some(vec!["Cyan".into()]), ..Default::default() }), ..Default::default() },
    )
    .pixel(50, 50);
    assert!(c[0] > 40 && c[0] < 200, "rich black has some cyan: {c:?}");
}

#[test]
fn spot_colours_get_their_own_plate() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "Brand Orange", "color": {"c": 0, "m": 60, "y": 100, "k": 0}, "global": true})).unwrap();
    s.execute("swatch.setSpot", &json!({"name": "Brand Orange"})).unwrap();
    assert!(s.execute("swatch.setSpot", &json!({"name": "Nope"})).is_err());
    let a = NodeId(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"ids": [a.0], "swatch": "Brand Orange"})).unwrap();
    let plates = s.execute("color.plates", &json!({})).unwrap();
    let names: Vec<&str> = plates["plates"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Cyan", "Magenta", "Yellow", "Black", "Brand Orange"]);
    let doc = s.doc().unwrap().doc.clone();
    let plate = |n: &str| {
        render(&doc, RenderOptions { proof: Some(ProofSetup { separations: Some(vec![n.into()]), ..Default::default() }), ..Default::default() })
            .pixel(50, 50)
    };
    assert_eq!(plate("Brand Orange"), [0, 0, 0, 255]);
    assert_eq!(plate("Magenta"), [255, 255, 255, 255], "spot ink isn't on the process plates");
    // Panel commands: only / toggle.
    let r = s.execute("view.separationsPreview", &json!({"only": "Brand Orange"})).unwrap();
    let vis: Vec<bool> = r["plates"].as_array().unwrap().iter().map(|p| p["visible"].as_bool().unwrap()).collect();
    assert_eq!(vis, [false, false, false, false, true]);
    let r = s.execute("view.separationsPreview", &json!({"toggle": "Cyan"})).unwrap();
    assert_eq!(r["plates"][0]["visible"], true);
    assert_eq!(vectorcraft_render::proof::active_proof().unwrap().separations.unwrap().len(), 2);
    assert!(vectorcraft_render::proof::overprint_preview_on(), "separations imply overprint preview");
    assert!(s.execute("view.separationsPreview", &json!({"only": "Mauve"})).is_err());
    s.execute("view.separationsPreview", &json!({"on": false})).unwrap();
    assert!(vectorcraft_render::proof::active_proof().is_none_or(|p| p.separations.is_none()));
}

#[test]
fn overprint_black_multiplies_in_preview() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 100.0, json!({"c": 100, "m": 0, "y": 0, "k": 0}));
    let k = rect(&mut s, 25.0, 25.0, 50.0, 50.0, json!({"c": 0, "m": 0, "y": 0, "k": 100}));
    let rgbk = rect(&mut s, 0.0, 0.0, 10.0, 10.0, json!("#000000"));
    s.execute("select.set", &json!({"ids": [k.0, rgbk.0]})).unwrap();
    let r = s.execute("edit.colors.overprintBlack", &json!({})).unwrap();
    assert_eq!(r["changed"], 1, "only the 100% K object (not RGB black) overprints");
    let doc = s.doc().unwrap().doc.clone();
    let knock = render(&doc, RenderOptions::default()).pixel(50, 50);
    let over = render(&doc, RenderOptions { overprint_preview: true, ..Default::default() }).pixel(50, 50);
    assert!((knock[0] as i32 - knock[2] as i32).abs() < 8, "knockout shows plain black: {knock:?}");
    assert!(over[2] as i32 > over[0] as i32 + 10, "overprint lets the cyan through: {over:?}");
    assert!(over[2] < knock[2] + 60 && over[2] <= 128, "and stays dark: {over:?}");
    s.execute("edit.colors.overprintBlack", &json!({"remove": true})).unwrap();
    assert!(!s.doc().unwrap().doc.node(k).unwrap().has_overprint());
}

#[test]
fn view_toggles_redraw_without_dirtying() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let _v = DefaultView::new();
    let mut s = session();
    let rev = s.doc().unwrap().revision;
    let r = s.execute("view.proofColors", &json!({"on": true})).unwrap();
    assert_eq!(r["proofColors"], true);
    assert!(s.doc().unwrap().revision > rev, "canvas redraws");
    assert!(!s.doc().unwrap().is_dirty(), "not marked modified");
    let r = s.execute("view.proofSetup", &json!({"target": "deuteranopia", "intent": "perceptual"})).unwrap();
    assert_eq!(r["target"], "deuteranopia");
    assert_eq!(vectorcraft_render::proof::active_proof().unwrap().target, ProofTarget::Deuteranopia);
    assert!(s.execute("view.proofSetup", &json!({"target": "cmyk:Nope"})).is_err());
    assert!(s.execute("view.proofSetup", &json!({"target": format!("cmyk:{}", cms::WIDE_GAMUT_RGB)})).is_err(), "an RGB profile");
    s.execute("view.proofSetup", &json!({"target": format!("cmyk:{}", cms::DEVICE_CMYK)})).unwrap();
    s.execute("view.proofSetup", &json!({"target": "workingCmyk", "intent": "relative"})).unwrap();
    let r = s.execute("view.proofColors", &json!({"on": false})).unwrap();
    assert_eq!(r["proofColors"], false);
    let r = s.execute("view.overprintPreview", &json!({"on": true})).unwrap();
    assert_eq!(r["overprintPreview"], true);
    s.execute("view.overprintPreview", &json!({"on": false})).unwrap();
}

/// Sets the default proof view when made and again when dropped, also after a failed assertion,
/// so the next test starts from the default view.
pub(crate) struct DefaultView;

impl DefaultView {
    pub(crate) fn new() -> Self {
        vectorcraft_render::proof::set_view(Default::default());
        DefaultView
    }
}

impl Drop for DefaultView {
    fn drop(&mut self) {
        vectorcraft_render::proof::set_view(Default::default());
    }
}

/// Runs `cmd` with `p` twice from the default proof view: the first run changes the view and
/// redraws, and the second asks for the view that is already showing and leaves the revision alone.
fn repeat_keeps_revision(cmd: &str, p: Value) {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let _v = DefaultView::new();
    let mut s = session();
    let rev = s.doc().unwrap().revision;
    s.execute(cmd, &p).unwrap();
    let changed = s.doc().unwrap().revision;
    assert!(changed > rev, "{cmd} {p}: the first run changes the view");
    s.execute(cmd, &p).unwrap();
    assert_eq!(s.doc().unwrap().revision, changed, "{cmd} {p}: the same view again");
}

/// Runs `cmd` with `p` once from the default proof view, which `p` leaves as it is.
fn default_view_keeps_revision(cmd: &str, p: Value) {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let _v = DefaultView::new();
    let mut s = session();
    let rev = s.doc().unwrap().revision;
    s.execute(cmd, &p).unwrap();
    assert_eq!(s.doc().unwrap().revision, rev, "{cmd} {p}");
    assert_eq!(vectorcraft_render::proof::view(), Default::default(), "{cmd} {p}");
}

#[test]
fn proof_setup_with_nothing_changed_keeps_the_revision() {
    repeat_keeps_revision("view.proofSetup", json!({"target": "deuteranopia"}));
    repeat_keeps_revision("view.proofSetup", json!({"simulatePaper": true, "proof": true}));
    default_view_keeps_revision("view.proofSetup", json!({}));
    default_view_keeps_revision("view.proofSetup", json!({"target": "workingCmyk", "proof": false}));
}

#[test]
fn proof_colors_with_nothing_changed_keeps_the_revision() {
    repeat_keeps_revision("view.proofColors", json!({"on": true}));
    default_view_keeps_revision("view.proofColors", json!({"on": false}));
}

#[test]
fn overprint_preview_with_nothing_changed_keeps_the_revision() {
    repeat_keeps_revision("view.overprintPreview", json!({"on": true}));
    default_view_keeps_revision("view.overprintPreview", json!({"on": false}));
}

#[test]
fn separations_preview_with_nothing_changed_keeps_the_revision() {
    repeat_keeps_revision("view.separationsPreview", json!({"on": true}));
    repeat_keeps_revision("view.separationsPreview", json!({"only": "Cyan"}));
    repeat_keeps_revision("view.separationsPreview", json!({"plates": ["Magenta", "Black"]}));
    default_view_keeps_revision("view.separationsPreview", json!({"on": false}));
}

/// Separations Preview's visible plates are a set: the same plates in another order, or with one
/// named twice, leave the revision alone, and a plate named twice hides with one `toggle`.
#[test]
fn separations_preview_compares_the_visible_plates_as_a_set() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let _v = DefaultView::new();
    let mut s = session();
    let sep = |s: &mut Session, p: Value| {
        s.execute("view.separationsPreview", &p).unwrap();
        s.doc().unwrap().revision
    };
    let shown = sep(&mut s, json!({"plates": ["Magenta", "Black"]}));
    assert_eq!(sep(&mut s, json!({"plates": ["Black", "Magenta"]})), shown, "another order");
    assert_eq!(sep(&mut s, json!({"plates": ["Magenta", "Black", "Black"]})), shown, "a plate named twice");
    // Cyan hidden and shown again goes to the end of the list; every plate is shown.
    sep(&mut s, json!({"on": false}));
    sep(&mut s, json!({"on": true}));
    sep(&mut s, json!({"toggle": "Cyan"}));
    let all = sep(&mut s, json!({"toggle": "Cyan"}));
    assert_eq!(sep(&mut s, json!({"plates": ["Cyan", "Magenta", "Yellow", "Black"]})), all, "every plate in plate order");
    sep(&mut s, json!({"plates": ["Cyan", "Cyan"]}));
    let r = s.execute("view.separationsPreview", &json!({"toggle": "Cyan"})).unwrap();
    let plates = r["plates"].as_array().unwrap();
    assert_eq!(plates.len(), 4, "{r}");
    assert!(plates.iter().all(|p| p["visible"] == false), "{r}");
}

/// Each plate's visibility in a `view.separationsPreview` or `color.plates` reply, in plate order.
fn visible_plates(r: &Value) -> Vec<bool> {
    r["plates"].as_array().unwrap().iter().map(|p| p["visible"].as_bool().unwrap()).collect()
}

/// A session whose document has the process plates and the spot plate `Brand Orange`.
fn session_with_spot_plate() -> Session {
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "Brand Orange", "color": {"c": 0, "m": 60, "y": 100, "k": 0}, "global": true})).unwrap();
    s.execute("swatch.setSpot", &json!({"name": "Brand Orange"})).unwrap();
    let a = NodeId(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"ids": [a.0], "swatch": "Brand Orange"})).unwrap();
    s
}

/// `soloToggle` (the panel's Alt-click on a plate's eye) shows that plate alone, and every plate
/// when it already shows alone. A hidden plate, a plate among others, another solo plate and an
/// empty set of plates all give the named plate alone. It leaves the document's undo list and
/// modified state alone.
#[test]
fn separations_preview_solo_toggle_shows_every_plate_the_second_time() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let _v = DefaultView::new();
    let mut s = session_with_spot_plate();
    let undo = s.doc().unwrap().history.undo.len();
    let dirty = s.doc().unwrap().is_dirty();
    let solo = |s: &mut Session, n: &str| visible_plates(&s.execute("view.separationsPreview", &json!({"soloToggle": n})).unwrap());
    // Off: the preview turns on with the plate alone.
    assert_eq!(solo(&mut s, "Cyan"), [true, false, false, false, false]);
    assert_eq!(vectorcraft_render::proof::view().separations, Some(vec!["Cyan".to_string()]));
    // The same plate again: every plate, the spot plate included, and the preview stays on.
    assert_eq!(solo(&mut s, "Cyan"), [true; 5]);
    assert!(vectorcraft_render::proof::view().separations.is_some(), "the preview stays on");
    // A plate shown among others, then another plate while one shows alone.
    assert_eq!(solo(&mut s, "Magenta"), [false, true, false, false, false]);
    assert_eq!(solo(&mut s, "Cyan"), [true, false, false, false, false]);
    // A hidden plate.
    s.execute("view.separationsPreview", &json!({"toggle": "Black"})).unwrap();
    assert_eq!(solo(&mut s, "Yellow"), [false, false, true, false, false]);
    // No plate shown.
    s.execute("view.separationsPreview", &json!({"plates": []})).unwrap();
    assert_eq!(solo(&mut s, "Black"), [false, false, false, true, false]);
    // The spot plate alone, then every plate.
    assert_eq!(solo(&mut s, "Brand Orange"), [false, false, false, false, true]);
    assert_eq!(solo(&mut s, "Brand Orange"), [true; 5]);
    // A plate the document doesn't have is an error and leaves the view as it is.
    let before = vectorcraft_render::proof::view();
    assert!(s.execute("view.separationsPreview", &json!({"soloToggle": "Mauve"})).is_err());
    assert_eq!(vectorcraft_render::proof::view(), before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "no undo step");
    assert_eq!(s.doc().unwrap().is_dirty(), dirty, "not marked modified");
    // `only` stays a setter: the same plate again keeps it alone.
    s.execute("view.separationsPreview", &json!({"only": "Cyan"})).unwrap();
    let r = s.execute("view.separationsPreview", &json!({"only": "Cyan"})).unwrap();
    assert_eq!(visible_plates(&r), [true, false, false, false, false]);
}

/// A plate counts as shown alone when no other plate of the active document shows: names left in
/// the visible set by another document's plates don't count.
#[test]
fn separations_preview_solo_toggle_counts_the_active_documents_plates() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let _v = DefaultView::new();
    let mut s = session_with_spot_plate();
    s.execute("view.separationsPreview", &json!({"plates": ["Cyan", "Brand Orange"]})).unwrap();
    // A new document without the spot plate: Cyan is the only one of its plates shown.
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    assert_eq!(visible_plates(&s.execute("color.plates", &json!({})).unwrap()), [true, false, false, false]);
    let r = s.execute("view.separationsPreview", &json!({"soloToggle": "Cyan"})).unwrap();
    assert_eq!(visible_plates(&r), [true; 4]);
}

#[test]
fn proof_setup_simulates_tritanopia() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 100.0, json!("#0000ff"));
    let r = s.execute("view.proofSetup", &json!({"target": "tritanopia", "proof": true})).unwrap();
    assert_eq!(r["target"], "tritanopia");
    let setup = vectorcraft_render::proof::active_proof().unwrap();
    assert_eq!(setup.target, ProofTarget::Tritanopia);
    let doc = s.doc().unwrap().doc.clone();
    let px = render(&doc, RenderOptions { proof: Some(setup), ..Default::default() }).pixel(50, 50);
    // A tritanope sees blue as a dark teal.
    assert!(px[0] < 8 && px[1] > 80 && px[2] > 110 && px[2] < 150, "{px:?}");
    s.execute("view.proofSetup", &json!({"target": "workingCmyk", "proof": false})).unwrap();
}

/// View › Proof Setup › Customize's settings: an RGB profile as the device, Preserve Numbers and
/// Simulate Black Ink, kept in the proof view, read back and drawn; bad values are refused and
/// leave the view as it was.
#[test]
fn proof_setup_takes_the_custom_proof_settings() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let _v = DefaultView::new();
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 100.0, json!("#000000"));
    let r = s.execute("view.proofSetup", &json!({})).unwrap();
    assert_eq!((r["preserveNumbers"].as_bool(), r["simulateBlack"].as_bool()), (Some(false), Some(false)));
    let device = format!("cmyk:{}", cms::GENERIC_CMYK);
    let r = s.execute("view.proofSetup", &json!({"target": device, "simulateBlack": true, "proof": true})).unwrap();
    assert_eq!((r["target"].as_str(), r["simulateBlack"].as_bool(), r["proofColors"].as_bool()), (Some(device.as_str()), Some(true), Some(true)));
    let setup = vectorcraft_render::proof::active_proof().unwrap();
    assert!(setup.simulate_black && !setup.preserve_numbers);
    let doc = s.doc().unwrap().doc.clone();
    let gray = render(&doc, RenderOptions { proof: Some(setup.clone()), ..Default::default() }).pixel(50, 50);
    let black = render(&doc, RenderOptions { proof: Some(ProofSetup { simulate_black: false, ..setup }), ..Default::default() }).pixel(50, 50);
    assert!(gray[0] > black[0] + 10, "the press black shows as a gray: {gray:?} vs {black:?}");
    let rgb = format!("rgb:{}", cms::DISPLAY_P3);
    let r = s.execute("view.proofSetup", &json!({"target": rgb, "preserveNumbers": true})).unwrap();
    assert_eq!((r["target"].as_str(), r["preserveNumbers"].as_bool()), (Some(rgb.as_str()), Some(true)));
    assert_eq!(vectorcraft_render::proof::view().setup.target, ProofTarget::Rgb(cms::DISPLAY_P3.into()));
    // Unchanged settings leave the revision alone.
    let rev = s.doc().unwrap().revision;
    s.execute("view.proofSetup", &json!({"target": rgb, "preserveNumbers": true, "simulateBlack": true})).unwrap();
    assert_eq!(s.doc().unwrap().revision, rev);
    let view = vectorcraft_render::proof::view();
    refused(&mut s, "view.proofSetup", json!({"target": "rgb:Nope"}), "unknown RGB profile `Nope`");
    refused(&mut s, "view.proofSetup", json!({"target": format!("rgb:{}", cms::GENERIC_CMYK)}), "unknown RGB profile");
    refused(&mut s, "view.proofSetup", json!({"target": "rgb:"}), "unknown RGB profile");
    refused(&mut s, "view.proofSetup", json!({"target": "workingCmyk", "preserveNumbers": "yes"}), "`preserveNumbers` must be true or false");
    refused(&mut s, "view.proofSetup", json!({"simulateBlack": 1}), "`simulateBlack` must be true or false");
    assert_eq!(vectorcraft_render::proof::view(), view, "the proof view is unchanged");
    assert_eq!(s.doc().unwrap().revision, rev, "nothing redraws");
}

/// A custom proof setup saved to a file loads back as the same setup with Proof Colors on; saving
/// leaves the proof view as it is, and `view.proofSetup.read` only reads the file.
#[test]
fn a_saved_proof_setup_loads_back() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let _v = DefaultView::new();
    let dir = vectorcraft_testkit::TempDir::new("proof-setup-file");
    let path = dir.join("press.vcproof").to_string_lossy().to_string();
    let mut s = session();
    let device = format!("cmyk:{}", cms::GENERIC_CMYK);
    let r = s
        .execute(
            "view.proofSetup.save",
            &json!({"path": path, "target": device, "intent": "perceptual", "preserveNumbers": true, "simulateBlack": true}),
        )
        .unwrap();
    assert_eq!((r["path"].as_str(), r["target"].as_str(), r["intent"].as_str()), (Some(path.as_str()), Some(device.as_str()), Some("perceptual")));
    assert_eq!(vectorcraft_render::proof::view(), Default::default(), "saving leaves the proof view alone");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"format\": \"vectorcraft-proof-setup\"") && text.contains("\"version\": 1"), "{text}");
    let r = s.execute("view.proofSetup.read", &json!({"path": path})).unwrap();
    assert_eq!((r["target"].as_str(), r["preserveNumbers"].as_bool(), r["simulateBlack"].as_bool()), (Some(device.as_str()), Some(true), Some(true)));
    assert_eq!(vectorcraft_render::proof::view(), Default::default(), "reading changes nothing");
    assert!(!crate::waits_for_tool_edit("view.proofSetup.read"), "reading does not finish a tool's edit");
    let rev = s.doc().unwrap().revision;
    let r = s.execute("view.proofSetup.load", &json!({"path": path})).unwrap();
    assert_eq!((r["proofColors"].as_bool(), r["path"].as_str()), (Some(true), Some(path.as_str())));
    let v = vectorcraft_render::proof::view();
    assert!(v.proof_colors);
    let want = ProofSetup {
        target: ProofTarget::Cmyk(cms::GENERIC_CMYK.into()),
        intent: Intent::Perceptual,
        simulate_paper: false,
        preserve_numbers: true,
        simulate_black: true,
        ..Default::default()
    };
    assert_eq!(v.setup, want);
    assert!(s.doc().unwrap().revision > rev, "the canvas redraws");
    // Saved from the current setup, the file holds that setup: the round trip keeps every field.
    let again = dir.join("again.vcproof").to_string_lossy().to_string();
    s.execute("view.proofSetup.save", &json!({"path": again, "simulatePaper": true})).unwrap();
    s.execute("view.proofSetup", &json!({"target": "workingCmyk"})).unwrap();
    s.execute("view.proofSetup.load", &json!({"path": again})).unwrap();
    assert_eq!(vectorcraft_render::proof::view().setup, ProofSetup { simulate_paper: true, ..want });
}

/// Saving refuses a target that is not a device, bad params, a bad name and a file larger than
/// loading reads; loading refuses a file
/// that is too large, not a proof setup, newer, or whose device is a profile that is not loaded,
/// and the proof view stays as it was.
#[test]
fn proof_setup_files_refuse_what_they_cannot_use() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let _v = DefaultView::new();
    let dir = vectorcraft_testkit::TempDir::new("proof-setup-refused");
    let file = |n: &str| dir.join(n).to_string_lossy().to_string();
    let mut s = session();
    let path = file("a.vcproof");
    refused(&mut s, "view.proofSetup.save", json!({"path": path, "target": "protanopia"}), "`protanopia` is not a device to simulate");
    refused(&mut s, "view.proofSetup.save", json!({"path": path, "target": "rgb:Nope"}), "unknown RGB profile `Nope`");
    refused(&mut s, "view.proofSetup.save", json!({"path": path, "simulateBlack": "yes"}), "`simulateBlack` must be true or false");
    refused(&mut s, "view.proofSetup.save", json!({}), "missing `path` or `name`");
    refused(&mut s, "view.proofSetup.save", json!({"path": path, "name": "x"}), "not both");
    refused(&mut s, "view.proofSetup.save", json!({"path": " "}), "`path` is empty");
    refused(&mut s, "view.proofSetup.save", json!({"name": "x"}), "need the preferences folder");
    assert!(!std::path::Path::new(&path).exists(), "nothing is written");
    s.attach_proof_setups(dir.join("Proof Setups"));
    for bad_name in ["", "  ", "../up", "a/b", "a\\b", ".hidden", "c:d"] {
        refused(&mut s, "view.proofSetup.save", json!({"name": bad_name}), "`name`");
    }
    refused(&mut s, "view.proofSetup.save", json!({"name": "x".repeat(101)}), "longer than 100 characters");
    // A device whose name makes the file larger than load reads is refused, and nothing is written.
    let long = "Long Profile Name ".repeat(4000);
    cms::register_icc(&cms::icc_bytes(cms::DISPLAY_P3).unwrap(), Some(long.clone())).unwrap();
    let refusal = s.execute("view.proofSetup.save", &json!({"path": path, "target": format!("rgb:{long}")}));
    cms::unregister_icc(&long);
    assert!(refusal.unwrap_err().to_string().contains("larger than 65536 bytes"), "a setup load can't read is refused");
    assert!(!std::path::Path::new(&path).exists(), "nothing is written");
    let before = vectorcraft_render::proof::view();
    let write = |n: &str, text: &str| {
        let p = file(n);
        std::fs::write(&p, text).unwrap();
        p
    };
    let ok = r#"{"format": "vectorcraft-proof-setup", "version": 1, "target": "workingCmyk", "intent": "relative"}"#;
    let cases = [
        (write("big.vcproof", &format!("{ok}{}", " ".repeat(64 << 10))), "larger than 65536 bytes"),
        (write("junk.vcproof", "not json"), "not a proof setup file"),
        (write("other.vcproof", r#"{"format": "other", "version": 1}"#), "not a VectorCraft proof setup file"),
        (write("newer.vcproof", &ok.replace("\"version\": 1", "\"version\": 2")), "made by a newer VectorCraft"),
        (write("missing.vcproof", &ok.replace("workingCmyk", "cmyk:Not Loaded")), "the CMYK profile `Not Loaded`, which is not loaded"),
        (write("blind.vcproof", &ok.replace("workingCmyk", "deuteranopia")), "not a device to simulate"),
        (write("intent.vcproof", &ok.replace("relative", "vivid")), "unknown intent `vivid`"),
        (write("flag.vcproof", &ok.replace("}", r#", "simulatePaper": 1}"#)), "`simulatePaper` must be true or false"),
    ];
    for (p, msg) in cases {
        for cmd in ["view.proofSetup.load", "view.proofSetup.read"] {
            refused(&mut s, cmd, json!({"path": p}), msg);
        }
    }
    refused(&mut s, "view.proofSetup.load", json!({"path": file("gone.vcproof")}), "gone.vcproof");
    assert_eq!(vectorcraft_render::proof::view(), before, "the proof view is unchanged");
    // A file of the limit's size is read.
    let padded = format!("{ok}{}", " ".repeat((64 << 10) - ok.len()));
    s.execute("view.proofSetup.load", &json!({"path": write("limit.vcproof", &padded)})).unwrap();
}

/// Setups saved by name go in the Proof Setups folder, made on the first save, and are listed by
/// name; other files there are left out, and a run without the folder lists none.
#[test]
fn proof_setups_saved_by_name_are_listed() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let _v = DefaultView::new();
    let mut s = session();
    assert_eq!(s.execute("view.proofSetup.list", &json!({})).unwrap(), json!({"folder": null, "setups": [], "truncated": false}));
    let dir = vectorcraft_testkit::TempDir::new("proof-setup-list");
    let folder = dir.join("Proof Setups");
    s.attach_proof_setups(folder.clone());
    let r = s.execute("view.proofSetup.list", &json!({})).unwrap();
    assert_eq!(r["setups"], json!([]), "no folder yet: none saved");
    let r = s.execute("view.proofSetup.save", &json!({"name": " Coated Press ", "target": format!("rgb:{}", cms::DISPLAY_P3)})).unwrap();
    let saved = folder.join("Coated Press.vcproof");
    assert_eq!(r["path"].as_str(), Some(saved.to_string_lossy().as_ref()));
    s.execute("view.proofSetup.save", &json!({"name": "Bright"})).unwrap();
    std::fs::write(folder.join("notes.txt"), "x").unwrap();
    std::fs::create_dir(folder.join("Sub.vcproof")).unwrap();
    let r = s.execute("view.proofSetup.list", &json!({})).unwrap();
    let names: Vec<&str> = r["setups"].as_array().unwrap().iter().filter_map(|e| e["name"].as_str()).collect();
    assert_eq!(names, ["Bright", "Coated Press"]);
    assert_eq!(r["truncated"], false);
    s.execute("view.proofSetup.load", &json!({"name": "Coated Press"})).unwrap();
    assert_eq!(vectorcraft_render::proof::view().setup.target, ProofTarget::Rgb(cms::DISPLAY_P3.into()));
    for i in 0..101 {
        std::fs::write(folder.join(format!("z{i:03}.vcproof")), "x").unwrap();
    }
    let r = s.execute("view.proofSetup.list", &json!({})).unwrap();
    assert_eq!((r["setups"].as_array().unwrap().len(), r["truncated"].as_bool()), (100, Some(true)));
    assert_eq!((r["setups"][0]["name"].as_str(), r["setups"][99]["name"].as_str()), (Some("Bright"), Some("z097")), "the first 100 by name");
}

/// Other files in the Proof Setups folder, however many, do not keep its setups from the listing.
#[test]
fn proof_setups_are_listed_among_many_other_files() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let _v = DefaultView::new();
    let mut s = session();
    let dir = vectorcraft_testkit::TempDir::new("proof-setup-list-crowded");
    let folder = dir.join("Proof Setups");
    std::fs::create_dir_all(&folder).unwrap();
    for i in 0..5000 {
        std::fs::write(folder.join(format!("a{i:04}.txt")), "").unwrap();
    }
    s.attach_proof_setups(folder.clone());
    s.execute("view.proofSetup.save", &json!({"name": "Press"})).unwrap();
    let r = s.execute("view.proofSetup.list", &json!({})).unwrap();
    assert_eq!((r["setups"].as_array().unwrap().len(), r["truncated"].as_bool()), (1, Some(false)));
    assert_eq!(r["setups"][0]["name"], "Press");
}

/// The listing names only files that `name` loads (`<name>.vcproof`, a name `save` can give), in
/// the order of those names, and the limit keeps the first by name; a folder that can't be read is
/// an error, not an empty listing.
#[test]
fn proof_setups_are_listed_by_names_that_load_them() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let _v = DefaultView::new();
    let mut s = session();
    let dir = vectorcraft_testkit::TempDir::new("proof-setup-list-names");
    let folder = dir.join("Proof Setups");
    std::fs::create_dir_all(&folder).unwrap();
    s.attach_proof_setups(folder.clone());
    let ok = r#"{"format": "vectorcraft-proof-setup", "version": 1, "target": "workingCmyk", "intent": "relative"}"#;
    for file in ["Press.vcproof", "Press Matte.vcproof", "Loud.VCPROOF", " Lead.vcproof"] {
        std::fs::write(folder.join(file), ok).unwrap();
    }
    let names = |r: &Value| r["setups"].as_array().unwrap().iter().filter_map(|e| e["name"].as_str().map(str::to_string)).collect::<Vec<_>>();
    let r = s.execute("view.proofSetup.list", &json!({})).unwrap();
    assert_eq!((names(&r), r["truncated"].as_bool()), (vec!["Press".to_string(), "Press Matte".to_string()], Some(false)));
    for name in names(&r) {
        s.execute("view.proofSetup.read", &json!({ "name": name })).unwrap();
    }
    // `Press` and `Press Matte` compete for the last place: the first by name keeps it.
    for i in 0..99 {
        std::fs::write(folder.join(format!("A{i:02}.vcproof")), "x").unwrap();
    }
    let r = s.execute("view.proofSetup.list", &json!({})).unwrap();
    let listed = names(&r);
    assert_eq!((listed.len(), listed.last().map(String::as_str), r["truncated"].as_bool()), (100, Some("Press"), Some(true)));
    // A folder that is not one can't be listed.
    let file = dir.join("not a folder");
    std::fs::write(&file, "x").unwrap();
    s.attach_proof_setups(file);
    refused(&mut s, "view.proofSetup.list", json!({}), "not a folder");
}

/// A file name that is not valid Unicode is left out of the listing, which then says it is
/// incomplete: a path made from a lossy copy of the name would name another file.
#[test]
fn proof_setup_names_that_are_not_unicode_are_left_out() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let _v = DefaultView::new();
    let mut s = session();
    let dir = vectorcraft_testkit::TempDir::new("proof-setup-list-bytes");
    let folder = dir.join("Proof Setups");
    std::fs::create_dir_all(&folder).unwrap();
    #[cfg(unix)]
    let odd = {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec(b"Odd\xff.vcproof".to_vec())
    };
    #[cfg(windows)]
    let odd = {
        use std::os::windows::ffi::OsStringExt;
        std::ffi::OsString::from_wide(&"Odd?.vcproof".encode_utf16().map(|u| if u == u16::from(b'?') { 0xD800 } else { u }).collect::<Vec<_>>())
    };
    // A file system that refuses such a name has nothing to leave out.
    if std::fs::write(folder.join(odd), "x").is_err() {
        return;
    }
    std::fs::write(folder.join("Press.vcproof"), "x").unwrap();
    s.attach_proof_setups(folder);
    let r = s.execute("view.proofSetup.list", &json!({})).unwrap();
    assert_eq!(
        (r["setups"].as_array().map(Vec::len), r["setups"][0]["name"].as_str(), r["truncated"].as_bool()),
        (Some(1), Some("Press"), Some(true))
    );
}

/// Whether the content has a DeviceCMYK fill/stroke operator (`c m y k k` / `K`).
fn has_cmyk_op(pdf: &str) -> bool {
    let toks: Vec<&str> = pdf.split_ascii_whitespace().collect();
    toks.windows(5).any(|w| (w[4] == "k" || w[4] == "K") && w[..4].iter().all(|t| t.parse::<f32>().is_ok()))
}

fn pdf_text(doc: &Document) -> String {
    let bytes =
        vectorcraft_pdf::export(doc, &vectorcraft_pdf::PdfOptions { created: Some(0), ..vectorcraft_pdf::PdfOptions::uncompressed() }).unwrap();
    String::from_utf8_lossy(&bytes).into_owned()
}

#[test]
fn pdf_cmyk_document_writes_device_cmyk() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 10.0, 10.0, json!("#ff0000"));
    let rgb_pdf = pdf_text(&s.doc().unwrap().doc);
    assert!(!has_cmyk_op(&rgb_pdf) && rgb_pdf.contains(" rg"));
    s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
    let pdf = pdf_text(&s.doc().unwrap().doc);
    assert!(has_cmyk_op(&pdf), "CMYK colours are written with the DeviceCMYK `k` operator");
    // RGB colors left in a CMYK document (one set with keepModel) are separated on export.
    let mut s2 = session();
    rect(&mut s2, 0.0, 0.0, 10.0, 10.0, json!("#336699"));
    let mut d = (*s2.doc().unwrap().doc).clone();
    d.color_mode = ColorMode::Cmyk;
    assert!(has_cmyk_op(&pdf_text(&d)));
}

#[test]
fn pdf_spot_colour_is_a_separation() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "PMSish 123", "color": {"c": 0, "m": 20, "y": 90, "k": 0}, "global": true})).unwrap();
    s.execute("swatch.setSpot", &json!({"name": "PMSish 123"})).unwrap();
    let a = NodeId(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"ids": [a.0], "swatch": "PMSish 123"})).unwrap();
    let pdf = pdf_text(&s.doc().unwrap().doc);
    assert!(pdf.contains("/Separation"), "spot → Separation colour space");
    assert!(pdf.contains("PMSish#20123"), "colorant name");
    assert!(pdf.contains("DeviceCMYK"), "CMYK alternate space");
}

#[test]
fn intents_reach_the_document_conversion() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut a = session();
    rect(&mut a, 0.0, 0.0, 10.0, 10.0, json!("#00ff00"));
    let mut b = session();
    rect(&mut b, 0.0, 0.0, 10.0, 10.0, json!("#00ff00"));
    a.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk", "intent": "perceptual"})).unwrap();
    b.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk", "intent": "relative"})).unwrap();
    let first = |s: &Session| {
        let mut out = None;
        s.doc().unwrap().doc.walk(|n| {
            if out.is_none()
                && let Some(c) = n.appearance.fill_paint().color()
                && n.children().is_none()
            {
                out = Some(c);
            }
        });
        out.unwrap()
    };
    assert_ne!(first(&a), first(&b));
    let _ = Intent::Perceptual;
}

/// The error `cmd` gives for `params`: it must name `msg`.
fn refused(s: &mut Session, cmd: &str, params: Value, msg: &str) {
    let e = match s.execute(cmd, &params) {
        Ok(r) => panic!("{cmd} {params} gave {r}"),
        Err(e) => e.to_string(),
    };
    assert!(e.contains(msg), "{cmd} {params}: {e}");
}

#[test]
fn color_settings_refuse_a_param_of_the_wrong_type() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let before = cms::active_settings();
    let rev = s.doc().unwrap().revision;
    let c = "edit.colorSettings";
    refused(&mut s, c, json!({"bpc": "no"}), "`bpc` must be true or false");
    refused(&mut s, c, json!({"rgb": 5}), "`rgb` must be a string");
    refused(&mut s, c, json!({"cmyk": true}), "`cmyk` must be a string");
    refused(&mut s, c, json!({"intent": 2}), "`intent` must be a string");
    assert_eq!(cms::active_settings(), before, "the settings are unchanged");
    assert_eq!(s.doc().unwrap().revision, rev, "nothing redraws");
    // Omitted and null params keep the settings.
    s.execute(c, &json!({"bpc": null, "rgb": null})).unwrap();
    assert_eq!(cms::active_settings(), before);
    refused(&mut s, "color.convert", json!({"color": "#808080", "to": 1}), "`to` must be a string");
    refused(&mut s, "color.convert", json!({"color": "#808080", "intent": ["relative"]}), "`intent` must be a string");
    assert_eq!(s.execute("color.convert", &json!({"color": "#808080", "to": null})).unwrap()["model"], "rgb");
    let profiles = || cms::profiles().into_iter().map(|i| i.name).collect::<Vec<_>>();
    let listed = profiles();
    refused(&mut s, "color.loadProfile", json!({"path": 7}), "`path` must be a string");
    refused(&mut s, "color.removeProfile", json!({"name": 7}), "`name` must be a string");
    assert_eq!(profiles(), listed, "no profile is loaded or removed");
    assert_eq!(cms::active_settings(), before, "the settings are unchanged");
    assert_eq!(s.doc().unwrap().revision, rev, "nothing redraws");
}

#[test]
fn document_color_mode_refuses_a_param_of_the_wrong_type() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0, json!("#ff0000"));
    let fill = fill_of(&s, a);
    let undo = s.doc().unwrap().history.undo.len();
    for c in ["file.documentColorMode", "object.convertDocumentColorMode"] {
        refused(&mut s, c, json!({"mode": "cmyk", "convert": "no"}), "`convert` must be true or false");
        refused(&mut s, c, json!({"mode": "rgb", "convert": 0}), "`convert` must be true or false");
        refused(&mut s, c, json!({"mode": "cmyk", "grays": 1}), "`grays` must be a string");
        refused(&mut s, c, json!({"mode": "cmyk", "intent": false}), "`intent` must be a string");
    }
    let st = s.doc().unwrap();
    assert_eq!(st.doc.color_mode, ColorMode::Rgb);
    assert_eq!(st.history.undo.len(), undo, "no undo step");
    assert_eq!(fill_of(&s, a), fill, "the colors are unchanged");
}

#[test]
fn proof_views_refuse_a_param_of_the_wrong_type() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let view = vectorcraft_render::proof::view();
    let rev = s.doc().unwrap().revision;
    refused(&mut s, "view.proofSetup", json!({"simulatePaper": "yes"}), "`simulatePaper` must be true or false");
    refused(&mut s, "view.proofSetup", json!({"proof": 1}), "`proof` must be true or false");
    refused(&mut s, "view.proofSetup", json!({"target": 3}), "`target` must be a string");
    refused(&mut s, "view.proofColors", json!({"on": "true"}), "`on` must be true or false");
    refused(&mut s, "view.overprintPreview", json!({"on": 1}), "`on` must be true or false");
    refused(&mut s, "view.separationsPreview", json!({"on": "false"}), "`on` must be true or false");
    refused(&mut s, "view.separationsPreview", json!({"plates": "Cyan"}), "`plates` must be an array of these names: Cyan, Magenta");
    refused(&mut s, "view.separationsPreview", json!({"plates": ["Cyan", 2]}), "`plates` must be an array of these names");
    refused(&mut s, "view.separationsPreview", json!({"only": 0}), "`only` must be a string");
    refused(&mut s, "view.separationsPreview", json!({"toggle": ["Cyan"]}), "`toggle` must be a string");
    assert_eq!(vectorcraft_render::proof::view(), view, "the proof view is unchanged");
    assert_eq!(s.doc().unwrap().revision, rev, "nothing redraws");
    // A null `on` toggles, as an omitted one does.
    let r = s.execute("view.proofColors", &json!({"on": null})).unwrap();
    assert_eq!(r["proofColors"], !view.proof_colors);
    s.execute("view.proofColors", &json!({"on": view.proof_colors})).unwrap();
}

#[test]
fn set_spot_refuses_a_param_of_the_wrong_type() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "Ink", "color": {"c": 0, "m": 60, "y": 100, "k": 0}, "global": true})).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    refused(&mut s, "swatch.setSpot", json!({"name": "Ink", "spot": "true"}), "`spot` must be true or false");
    refused(&mut s, "swatch.setSpot", json!({"name": 1}), "`name` must be a string");
    assert!(!s.doc().unwrap().doc.swatch("Ink").unwrap().spot, "the swatch stays a process color");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "no undo step");
    s.execute("swatch.setSpot", &json!({"name": "Ink", "spot": null})).unwrap();
    assert!(s.doc().unwrap().doc.swatch("Ink").unwrap().spot, "a null `spot` is the default, true");
}

#[test]
fn gamut_check_refuses_colors_that_are_not_a_list() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 10.0, 10.0, json!("#0000ff"));
    s.execute("select.set", &json!({"ids": []})).unwrap();
    refused(&mut s, "color.gamutCheck", json!({"colors": "#00ff00"}), "`colors` must be an array of colors, not \"#00ff00\"");
    refused(&mut s, "color.gamutCheck", json!({"colors": 5}), "`colors` must be an array of colors, not 5");
    refused(&mut s, "color.gamutCheck", json!({"colors": {"c": 100, "m": 0, "y": 0, "k": 0}}), "`colors` must be an array of colors");
    // A null list checks the document, as an omitted one does.
    let r = s.execute("color.gamutCheck", &json!({"colors": null})).unwrap();
    assert_eq!(r, s.execute("color.gamutCheck", &json!({})).unwrap());
    assert!(r["outOfGamut"].as_array().unwrap().iter().any(|v| v["hex"] == "#0000ff"), "{r}");
}

fn mode_index_swatch(name: &str, paint: Paint, global: bool) -> vectorcraft_color::Swatch {
    vectorcraft_color::Swatch { name: name.into(), paint, global, spot: false }
}

fn mode_index_link(color: Color, name: &str, tint: f32) -> Paint {
    Paint::Solid { color, swatch: Some(name.into()), tint }
}

fn mode_index_gradient() -> Paint {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(
        GradientKind::Linear,
        vec![GradientStop::new(0.0, Color::rgb(0.1, 0.2, 0.3)), GradientStop::new(1.0, Color::rgb(0.8, 0.7, 0.6))],
    ))))
}

/// A later global cannot replace the first exact-name record, even when that first record
/// cannot supply a global base. These legacy palettes exercise the public conversion command.
#[test]
fn document_mode_index_keeps_ineligible_first_name_shadowing() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let stored = Color::rgb(0.123_457, 0.456_789, 0.789_123);
    let shadows = [
        (Paint::solid(Color::rgb(0.8, 0.1, 0.2)), false),
        (mode_index_link(Color::rgb(0.6, 0.3, 0.4), "Underlying", 0.5), true),
        (mode_index_gradient(), true),
    ];
    for grouped in [false, true] {
        for (paint, global) in &shadows {
            let mut s = session();
            let id = rect(&mut s, 0.0, 0.0, 10.0, 10.0, json!(stored));
            s.edit("legacy duplicate palette", |d, _| {
                let first = mode_index_swatch("Shadow", paint.clone(), *global);
                let later = mode_index_swatch("Shadow", Paint::solid(Color::rgb(0.1, 0.8, 0.2)), true);
                d.swatches = vec![mode_index_swatch("Underlying", Paint::solid(Color::rgb(0.2, 0.4, 0.6)), true)].into();
                d.swatch_groups.clear();
                if grouped {
                    d.swatch_groups.push(vectorcraft_color::SwatchGroup { name: "First".into(), swatches: vec![first] });
                } else {
                    d.swatches.push(first);
                }
                d.swatch_groups.push(vectorcraft_color::SwatchGroup { name: "Later".into(), swatches: vec![later] });
                d.node_mut(id).unwrap().appearance.set_fill(mode_index_link(stored, "Shadow", 0.25));
                Ok(())
            })
            .unwrap();
            assert_eq!(s.doc().unwrap().doc.global_color("Shadow"), None);
            s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
            assert_eq!(fill_of(&s, id), mode_index_link(to_cmyk(stored), "Shadow", 0.25), "grouped={grouped}, first={paint:?}");
        }
    }
}

/// A first eligible record wins over later groups, and its converted base supplies art,
/// gradient-stop and tint-swatch colors. Undo/Redo retain the complete duplicate palette.
#[test]
fn document_mode_index_uses_the_first_global_base_across_groups() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let base = Color::rgb(0.271_937, 0.314_773, 0.583_119);
    let other = Color::rgb(0.812_345, 0.234_567, 0.456_789);
    for grouped in [false, true] {
        let mut s = session();
        let filled = rect(&mut s, 0.0, 0.0, 10.0, 10.0, json!(base));
        let gradient = rect(&mut s, 20.0, 0.0, 10.0, 10.0, json!(other));
        s.edit("legacy grouped palette", |d, _| {
            let first = mode_index_swatch("Shared", Paint::solid(base), true);
            let later = mode_index_swatch("Shared", Paint::solid(other), true);
            d.swatches = vec![mode_index_swatch("Shared tint", mode_index_link(base.tinted(0.3), "Shared", 0.3), false)].into();
            d.swatch_groups.clear();
            if grouped {
                d.swatch_groups.push(vectorcraft_color::SwatchGroup { name: "First".into(), swatches: vec![first] });
            } else {
                d.swatches.push(first);
            }
            d.swatch_groups.push(vectorcraft_color::SwatchGroup { name: "Later".into(), swatches: vec![later] });
            d.node_mut(filled).unwrap().appearance.set_fill(mode_index_link(base.tinted(0.25), "Shared", 0.25));
            let stop = GradientStop { swatch: Some("Shared".into()), tint: 0.6, ..GradientStop::new(0.0, base.tinted(0.6)) };
            d.node_mut(gradient).unwrap().appearance.set_fill(Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(
                GradientKind::Linear,
                vec![stop, GradientStop::new(1.0, other)],
            )))));
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let history = s.doc().unwrap().history.undo.len();
        s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
        let converted = to_cmyk(base);
        assert_eq!(fill_of(&s, filled), mode_index_link(converted.tinted(0.25), "Shared", 0.25));
        assert_eq!(s.doc().unwrap().doc.swatch("Shared").unwrap().paint.color(), Some(converted));
        assert_eq!(s.doc().unwrap().doc.swatch("Shared tint").unwrap().paint, mode_index_link(converted.tinted(0.3), "Shared", 0.3));
        let Paint::Gradient(paint) = fill_of(&s, gradient) else { panic!("gradient lost") };
        assert_eq!(
            (paint.gradient.stops[0].color, paint.gradient.stops[0].swatch.as_deref(), paint.gradient.stops[0].tint),
            (converted.tinted(0.6), Some("Shared"), 0.6)
        );
        assert_eq!(paint.gradient.stops[1].color, to_cmyk(other));
        assert_eq!(s.doc().unwrap().history.undo.len(), history + 1);
        let after = s.doc().unwrap().doc.clone();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(*s.doc().unwrap().doc, *before);
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(*s.doc().unwrap().doc, *after);
    }
}

/// Grouped Lab spots keep their definitions; both Spot Colors choices supply their own linked
/// base to document art, tint swatches and the new-art fill when the document mode changes.
#[test]
fn document_mode_index_keeps_grouped_lab_spot_options_and_new_art() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let lab = Color::Lab { l: 61.5, a: 42.25, b: -17.75 };
    for use_lab in [false, true] {
        let mut s = session();
        s.execute("swatch.new", &json!({"name": "Indexed Lab", "color": lab, "spot": true})).unwrap();
        s.execute("swatch.new", &json!({"swatch": "Indexed Lab", "tint": 70})).unwrap();
        s.edit("group the spot", |d, _| {
            let ink = d.remove_swatch("Indexed Lab").unwrap();
            d.swatch_groups.push(vectorcraft_color::SwatchGroup { name: "Spot group".into(), swatches: vec![ink] });
            Ok(())
        })
        .unwrap();
        s.execute("swatch.spotOptions", &json!({"useLab": use_lab})).unwrap();
        let id = rect(&mut s, 0.0, 0.0, 10.0, 10.0, json!("#000000"));
        s.execute("paint.setFill", &json!({"ids": [id.0], "swatch": "Indexed Lab", "tint": 40})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let old_paint = s.paint.clone();
        let base = if use_lab { lab } else { to_cmyk(lab) };
        s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
        let ink = s.doc().unwrap().doc.swatch("Indexed Lab").unwrap();
        assert!(ink.global && ink.spot);
        assert_eq!(ink.paint, Paint::solid(lab));
        let expected = mode_index_link(base.tinted(0.4), "Indexed Lab", 0.4);
        assert_eq!(fill_of(&s, id), expected);
        assert_eq!(s.paint.fill, expected, "new art follows the same spot choice");
        assert_eq!(s.doc().unwrap().doc.swatch("Indexed Lab 70%").unwrap().paint, mode_index_link(base.tinted(0.7), "Indexed Lab", 0.7));
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(*s.doc().unwrap().doc, *before);
        assert_eq!(s.paint, old_paint);
    }
}

/// The implicit Registration lookup is not a stored palette record. Only an explicit global
/// record supplies its tint base here; an unresolved link keeps conversion of its stored color.
#[test]
fn document_mode_index_keeps_registration_and_missing_link_fallbacks() {
    use vectorcraft_color::swatch::{REGISTRATION, registration};
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let stored = Color::rgb(0.321_987, 0.654_321, 0.876_543);
    for explicit in [false, true] {
        let mut s = session();
        let mark = rect(&mut s, 0.0, 0.0, 10.0, 10.0, json!(stored));
        let missing = rect(&mut s, 20.0, 0.0, 10.0, 10.0, json!(stored));
        s.edit("legacy registration and missing link", |d, _| {
            d.swatches = (if explicit { vec![registration().clone()] } else { vec![] }).into();
            d.swatch_groups.clear();
            d.node_mut(mark).unwrap().appearance.set_fill(mode_index_link(stored, REGISTRATION, 0.25));
            d.node_mut(missing).unwrap().appearance.set_fill(mode_index_link(stored, "Missing", 0.5));
            Ok(())
        })
        .unwrap();
        assert!(s.doc().unwrap().doc.swatch(REGISTRATION).is_some(), "the implicit lookup exists in both fixtures");
        assert_eq!(s.doc().unwrap().doc.swatches_iter().count(), usize::from(explicit));
        s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
        let color = if explicit { Color::cmyk(1.0, 1.0, 1.0, 1.0).tinted(0.25) } else { to_cmyk(stored) };
        assert_eq!(fill_of(&s, mark), mode_index_link(color, REGISTRATION, 0.25));
        assert_eq!(fill_of(&s, missing), mode_index_link(to_cmyk(stored), "Missing", 0.5));
    }
}

/// A deferred preview converts through its own tab even after another tab becomes active.
#[test]
fn batch_deferred_conversion_uses_its_documents_profiles() {
    if !super::in_own_process("tests::colormgmt::batch_deferred_conversion_uses_its_documents_profiles") {
        return;
    }
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    s.execute("edit.assignProfile", &json!({"rgb": cms::WIDE_GAMUT_RGB})).unwrap();
    let own = cmd::colormgmt::doc_cms(&s.doc().unwrap().doc);
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let other = cmd::colormgmt::doc_cms(&s.doc().unwrap().doc);
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#33994d", "keepModel": true})).unwrap();
    let before = s.paint.clone();
    let Paint::Solid { color, .. } = before.fill else { panic!("solid fill expected") };
    let convert = |cms: &cms::Cms| cms.convert(&color, cms::Model::Cmyk, cms.settings().intent);
    let expected = Paint::solid(convert(&own));
    assert_ne!(expected, Paint::solid(convert(&other)), "the assigned profiles produce different inks");
    s.execute(
        "command.batch",
        &json!({"inside": true, "commands": [
            {"command": "file.documentColorMode", "params": {"mode": "cmyk"}},
            {"command": "document.activate", "params": {"index": 1}}
        ]}),
    )
    .unwrap();
    assert_eq!(s.paint.fill, expected, "acceptance uses the preview tab's profiles");
    assert_eq!(s.active, Some(1));
    assert_eq!(cms::active_settings(), other.settings().clone(), "acceptance restores the front tab's profiles");
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.paint.fill, before.fill, "Undo restores the unconverted fill");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.paint.fill, expected, "Redo restores the conversion through the owning tab");
}

/// Visiting tabs without deferred paints, or rolling back a batch, preserves the front CMS.
#[test]
fn batch_paint_finalization_restores_front_profiles() {
    if !super::in_own_process("tests::colormgmt::batch_paint_finalization_restores_front_profiles") {
        return;
    }
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for fail in [false, true] {
        let mut s = session();
        s.execute("edit.assignProfile", &json!({"rgb": cms::WIDE_GAMUT_RGB})).unwrap();
        let expected = cms::active_settings();
        let original_mode = s.doc().unwrap().doc.color_mode;
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        s.execute("document.activate", &json!({"index": 0})).unwrap();
        let before = s.paint.clone();
        let mut commands = vec![json!({"command": "file.documentColorMode", "params": {"mode": "cmyk", "convert": false}})];
        if fail {
            commands.push(json!({"command": "document.activate", "params": {"index": 1}}));
            commands.push(json!({"command": "unknown.review"}));
        }
        let result = s.execute("command.batch", &json!({"inside": true, "commands": commands}));
        assert_eq!(result.is_err(), fail);
        assert_eq!(s.active, Some(0), "success and rollback keep the original active tab");
        assert_eq!(cms::active_settings(), expected, "the front tab's profiles survive finalization and rollback");
        assert_eq!(s.paint, before, "convert: false and rollback leave the new-art paints alone");
        assert_eq!(s.doc().unwrap().doc.color_mode, if fail { original_mode } else { ColorMode::Cmyk });
    }
}

#[test]
fn solo_plate_color_command_changes_the_preview_and_rejects_partial_updates() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let _v = DefaultView::new();
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 100.0, json!("cmyk 100 0 0 0"));
    let ordinary = render(&s.doc().unwrap().doc, RenderOptions::default());
    let reply = s.execute("view.separationsPreview", &json!({"only": "Cyan", "colorSinglePlate": true})).unwrap();
    assert_eq!(reply["colorSinglePlate"], true);
    let preview = |s: &Session| {
        let opts = RenderOptions {
            proof: vectorcraft_render::proof::active_proof(),
            color_single_plate: vectorcraft_render::proof::color_single_plate(),
            overprint_preview: vectorcraft_render::proof::overprint_preview_on(),
            ..Default::default()
        };
        render(&s.doc().unwrap().doc, opts)
    };
    let [r, g, b, _] = preview(&s).pixel(50, 50);
    assert!(r < g && r < b, "the command selects the Cyan ink color");
    let before = vectorcraft_render::proof::view();
    refused(&mut s, "view.separationsPreview", json!({"colorSinglePlate": "false"}), "`colorSinglePlate` must be true or false");
    refused(&mut s, "view.separationsPreview", json!({"colorSinglePlate": false, "only": "Unknown"}), "unknown plate");
    assert_eq!(vectorcraft_render::proof::view(), before, "failed commands leave the view intact");
    s.execute("view.separationsPreview", &json!({"colorSinglePlate": false})).unwrap();
    let [r, g, b, _] = preview(&s).pixel(50, 50);
    assert!(r < 30 && r == g && g == b, "clearing the option restores grayscale coverage");
    assert_eq!(render(&s.doc().unwrap().doc, RenderOptions::default()).pixels, ordinary.pixels, "ordinary output ignores preview state");
}

/// A plain batch does not activate unrelated tabs' profiles during paint finalization.
#[test]
fn review_batch_skips_tabs_without_paint_handoffs() {
    if !super::in_own_process("tests::colormgmt::review_batch_skips_tabs_without_paint_handoffs") {
        return;
    }
    let mut s = session();
    s.execute("edit.assignProfile", &json!({"cmyk": cms::FOGRA51_CMYK})).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let before: Vec<_> = s.documents().iter().map(|st| st.revision).collect();
    s.execute("command.batch", &json!({"commands": [{"command": "document.info"}]})).unwrap();
    assert_eq!(s.documents().iter().map(|st| st.revision).collect::<Vec<_>>(), before);
    assert!(s.execute("command.batch", &json!({"commands": [{"command": "unknown.review"}]})).is_err());
    // A pending conversion still uses the profile of the tab that owns it.
    let expected = cmd::colormgmt::doc_cms(&s.docs[0].doc).convert(&Color::rgb(1.0, 0.0, 0.0), cms::Model::Cmyk, cms::working().settings().intent);
    s.execute("paint.setFill", &json!({"color": "#ff0000", "keepModel": true})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.execute(
        "command.batch",
        &json!({"inside": true, "commands": [
            {"command": "file.documentColorMode", "params": {"mode": "cmyk"}},
            {"command": "document.activate", "params": {"index": 1}}
        ]}),
    )
    .unwrap();
    assert_eq!(s.paint.fill.color(), Some(expected));
}
