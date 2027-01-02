//! `document.exportPdf {standard}` with the PDF/X standards: choosing one sets its version and
//! turns off what it forbids, PDF/X-1a and PDF/X-3 flatten transparency (images with see-through
//! pixels too) before writing, PDF/X-4 keeps it, and passwords are refused.

use serde_json::{Value, json};

use super::*;

include!("../../../../engine/src/tests/support/cmd/fileio/tests_pdfx.rs");

#[test]
fn pdfx_1a_and_x3_flatten_transparency_and_x4_keeps_it() {
    let mut s = session();
    let before = s.doc().unwrap().doc.clone();
    for (standard, header) in [("pdfX1a", "%PDF-1.3"), ("pdfX3", "%PDF-1.3")] {
        let (text, warnings) = pdf(&mut s, json!({"standard": standard}));
        assert!(text.starts_with(header), "{standard}");
        assert!(warnings.iter().any(|w| w.contains("flattened")), "{standard}: {warnings:?}");
        for no in ["/SMask", "/S/Transparency", "/ca 0.5"] {
            assert!(!text.contains(no), "{standard}: no {no}");
        }
        assert!(text.contains("/S/GTS_PDFX") && text.contains("/GTS_PDFXVersion"), "{standard}");
    }
    // PDF/X-1a: CMYK only, the flattened colours too.
    let (text, _) = pdf(&mut s, json!({"standard": "pdfX1a"}));
    assert!(!text.contains("/DeviceRGB") && !text.contains("/ICCBased"));
    assert!(!text.split_whitespace().any(|t| t == "rg"), "no RGB fills");
    // The document itself is untouched.
    assert_eq!(s.doc().unwrap().doc, before);
    // PDF/X-4 keeps transparency (and the image's soft mask).
    let (text, warnings) = pdf(&mut s, json!({"preset": "PDF/X-4:2010"}));
    assert!(text.starts_with("%PDF-1.6"));
    assert!(text.contains("/SMask") && !warnings.iter().any(|w| w.contains("flattened")), "{warnings:?}");
    assert!(text.contains("<pdfxid:GTS_PDFXVersion"));
}

#[test]
fn pdfx_1a_flattens_an_opacity_mask_in_a_symbol_instance() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let id = |v: Value| v["id"].as_u64().unwrap();
    let art = id(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 90, "height": 70})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#808080"})).unwrap();
    let mask = id(s.execute("shape.rectangle", &json!({"x": 30, "y": 30, "width": 40, "height": 30})).unwrap());
    s.execute("select.set", &json!({"ids": [art, mask]})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [art]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Masked", "keepArt": false})).unwrap();
    let mut p = json!({"standard": "pdfX1a", "compression": {"compressText": false}});
    let v = s.execute("document.exportPdf", &p).unwrap_or_else(|e| panic!("the instance's mask is flattened for PDF/X-1a: {e}"));
    let warnings = v["warnings"].as_array().unwrap();
    assert!(warnings.iter().any(|w| w.as_str().unwrap().contains("flattened")), "{warnings:?}");
    p["standard"] = json!("pdfX3");
    let (text, _) = pdf(&mut s, p);
    assert!(!text.contains("/SMask"), "PDF/X-3 writes no soft mask");
}

#[test]
fn choosing_a_pdfx_standard_sets_its_version_and_turns_off_what_it_forbids() {
    let mut s = session();
    let settings = |s: &mut Session, p: Value| s.execute("document.pdfSettings", &p).unwrap()["settings"].clone();
    // The default preset is PDF 1.7 and keeps editing data.
    let v = settings(&mut s, json!({"standard": "pdfX4"}));
    assert_eq!((&v["compatibility"], &v["preserveEditing"]), (&json!("1.6"), &json!(false)));
    let v = settings(&mut s, json!({"standard": "pdfX1a", "createLayers": null, "preset": "Press Quality"}));
    assert_eq!((&v["compatibility"], &v["createLayers"]), (&json!("1.3"), &json!(false)));
    let v = settings(&mut s, json!({"standard": "pdfX4", "compatibility": "1.5", "createLayers": true}));
    assert_eq!((&v["compatibility"], &v["createLayers"]), (&json!("1.5"), &json!(true)));
    // What is asked for explicitly is checked, not changed.
    for p in [
        json!({"standard": "pdfX4", "compatibility": "1.7"}),
        json!({"standard": "pdfX3", "compatibility": "1.6"}),
        json!({"standard": "pdfX1a", "createLayers": true}),
        json!({"standard": "pdfX3", "preserveEditing": true}),
        json!({"standard": "pdfX4", "security": {"openPassword": "x"}}),
        json!({"standard": "pdfX1a", "security": {"permissionsPassword": "x"}}),
        json!({"standard": "pdfX1a", "output": {"outputIntent": vectorcraft_color::cms::SRGB}}),
        json!({"standard": "pdfX4", "output": {"outputIntent": "No Such Press"}}),
    ] {
        let e = s.execute("document.exportPdf", &p).unwrap_err();
        assert!(matches!(e, crate::EngineError::BadParams { .. }), "{p}: {e}");
    }
    // The built-in PDF/X presets export as they are.
    for preset in ["PDF/X-1a:2001", "PDF/X-3:2002", "PDF/X-4:2010"] {
        assert!(s.execute("document.exportPdf", &json!({"preset": preset})).is_ok(), "{preset}");
    }
}

/// A PDF/X file without the bleed the document sets exports as asked and warns; the presets and
/// options that take the document's bleed, and files that aren't PDF/X files, don't warn.
#[test]
fn a_pdfx_file_that_leaves_out_the_document_bleed_warns() {
    let left_out = |w: &Vec<String>| w.iter().any(|w| w == super::pdf::BLEED_LEFT_OUT);
    let mut s = session();
    s.execute("document.setup", &json!({"bleed": 6})).unwrap();
    for standard in ["pdfX1a", "pdfX3", "pdfX4"] {
        let (_, warnings) = pdf(&mut s, json!({"standard": standard}));
        // First: the status bar shows the first warning, and PDF/X-1a and PDF/X-3 add the flattening note.
        assert_eq!(warnings.first().map(String::as_str), Some(super::pdf::BLEED_LEFT_OUT), "{standard}: {warnings:?}");
        // The page has no bleed, as asked.
        let v = s.execute("document.exportPdf", &json!({"standard": standard})).unwrap();
        let info = s.execute("document.pdfInfo", &json!({"name": "x.pdf", "dataBase64": v["dataBase64"]})).unwrap();
        let boxes = &info["pageInfo"][0]["boxes"];
        assert!(boxes["media"].is_array() && boxes["media"] == boxes["trim"] && boxes["media"] == boxes["bleed"], "{standard}: {info}");
    }
    let v = s.execute("document.export", &json!({"format": "pdf", "standard": "pdfX4"})).unwrap();
    assert!(v["warnings"].as_array().unwrap().iter().any(|w| w == super::pdf::BLEED_LEFT_OUT), "{v}");
    // A side the settings leave out warns, and sides they all keep don't.
    let (_, warnings) = pdf(&mut s, json!({"standard": "pdfX4", "bleed": {"top": 6, "bottom": 6, "left": 6}}));
    assert!(left_out(&warnings), "{warnings:?}");
    for p in [
        json!({"preset": "PDF/X-1a:2001"}),
        json!({"preset": "PDF/X-3:2002"}),
        json!({"preset": "PDF/X-4:2010"}),
        json!({"standard": "pdfX4", "bleed": {"useDocument": true}}),
        json!({"standard": "pdfX4", "bleed": {"top": 1, "bottom": 1, "left": 1, "right": 1}}),
        json!({}),
        json!({"standard": "pdfA2b"}),
    ] {
        let (_, warnings) = pdf(&mut s, p.clone());
        assert!(!left_out(&warnings), "{p}: {warnings:?}");
    }
    // The dialog's Summary exports in memory, so it lists the warning too.
    let v = s.execute("document.pdfSettings", &json!({"standard": "pdfX4", "includeDocument": true})).unwrap();
    assert!(v["warnings"].as_array().unwrap().iter().any(|w| w == super::pdf::BLEED_LEFT_OUT), "{v}");
    // A bleed on the top alone: only that side counts.
    s.execute("document.setup", &json!({"bleed": [6, 0, 0, 0]})).unwrap();
    let (_, warnings) = pdf(&mut s, json!({"standard": "pdfX4", "bleed": {"top": 1}}));
    assert!(!left_out(&warnings), "{warnings:?}");
    let (_, warnings) = pdf(&mut s, json!({"standard": "pdfX4", "bleed": {"bottom": 1}}));
    assert!(left_out(&warnings), "{warnings:?}");
    // A document without a bleed has nothing to leave out.
    s.execute("document.setup", &json!({"bleed": 0})).unwrap();
    let (_, warnings) = pdf(&mut s, json!({"standard": "pdfX4"}));
    assert!(!left_out(&warnings), "{warnings:?}");
}

/// A 200 × 100 pt document with no art, bleed `bleed` (pt).
fn bleed_session(bleed: Value) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("document.setup", &json!({ "bleed": bleed })).unwrap();
    s
}

/// A rectangle from (x0, y0) to (x1, y1) without a stroke, on the current layer.
fn plain_rect(s: &mut Session, [x0, y0, x1, y1]: [f64; 4]) -> Value {
    let id = s.execute("shape.rectangle", &json!({"x": x0, "y": y0, "width": x1 - x0, "height": y1 - y0})).unwrap()["id"].clone();
    s.execute("paint.setStroke", &json!({"ids": [id], "none": true})).unwrap();
    id
}

/// The warnings of a PDF that carries the document's bleed that say art stops short of it.
fn short_of_bleed(s: &mut Session) -> Vec<String> {
    let (_, warnings) = pdf(s, json!({"bleed": {"useDocument": true}}));
    warnings.into_iter().filter(|w| super::pdf::is_short_of_bleed(w)).collect()
}

const MM: f64 = 72.0 / 25.4;

#[test]
fn artwork_from_a_neighbouring_artboard_in_the_bleed_warns() {
    let mut s = bleed_session(json!(9));
    s.execute("artboard.new", &json!({"x": 0, "y": 120, "width": 200, "height": 100})).unwrap();
    // The first page has its own background extending into its bleed. The other page has
    // an object centred inside it whose top edge enters the first page's bleed alone.
    plain_rect(&mut s, [-9.0, -9.0, 209.0, 109.0]);
    let intrusion = plain_rect(&mut s, [20.0, 105.0, 90.0, 155.0]);
    let warn = |warnings: &[String]| warnings.iter().any(|w| w == super::pdf::NEIGHBOURING_BLEED);
    let (_, warnings) = pdf(&mut s, json!({"bleed":{"useDocument":true}}));
    assert!(warn(&warnings), "{warnings:?}");
    let (_, warnings) = pdf(&mut s, json!({"artboard":0,"bleed":{"useDocument":true}}));
    assert!(warn(&warnings), "{warnings:?}");
    let (_, warnings) = pdf(&mut s, json!({"artboard":1,"bleed":{"useDocument":true}}));
    assert!(!warn(&warnings), "{warnings:?}");
    let (_, warnings) = pdf(&mut s, json!({"bleed":{"top":0,"bottom":0,"left":0,"right":0}}));
    assert!(!warn(&warnings), "{warnings:?}");
    s.execute("object.hide", &json!({"ids": [intrusion]})).unwrap();
    let (_, warnings) = pdf(&mut s, json!({"bleed":{"useDocument":true}}));
    assert!(!warn(&warnings), "{warnings:?}");

    plain_rect(&mut s, [20.0, 100.125, 90.0, 155.0]);
    plain_rect(&mut s, [110.0, 80.0, 170.0, 99.625]);
    let (_, warnings) = pdf(&mut s, json!({"artboard": 0, "bleed": {"bottom": 0.25}}));
    assert!(warn(&warnings), "{warnings:?}");
    assert!(!warnings.iter().any(|w| super::pdf::is_short_of_bleed(w)), "{warnings:?}");
}

/// A bleed raised from 2 mm to 5 mm leaves a background that filled the old bleed, and a band
/// placed against the trim edge, short of the new one: the export warns once, counting both.
#[test]
fn art_that_reaches_the_trim_edge_but_stops_short_of_the_bleed_warns() {
    let mut s = bleed_session(json!(2.0 * MM));
    let (b, w, h) = (2.0 * MM, 200.0, 100.0);
    plain_rect(&mut s, [-b, -b, w + b, h + b]);
    plain_rect(&mut s, [0.0, 0.0, w, 20.0]);
    // At 2 mm the background reaches the bleed; the band stops at the trim edge.
    assert_eq!(short_of_bleed(&mut s), ["1 object reaches the trim edge but stops short of the bleed"]);
    s.execute("document.setup", &json!({"bleed": 5.0 * MM})).unwrap();
    assert_eq!(short_of_bleed(&mut s), ["2 objects reach the trim edge but stop short of the bleed"]);
    // The PDF/X presets carry the document's bleed.
    let (_, warnings) = pdf(&mut s, json!({"preset": "PDF/X-4:2010"}));
    assert!(warnings.iter().any(|w| super::pdf::is_short_of_bleed(w)), "{warnings:?}");
    // A PDF/X file with a bleed on the top alone leaves out the rest of the document's bleed, and
    // the background and the band stop short at the top: the warning comes right after
    // BLEED_LEFT_OUT.
    let (_, warnings) = pdf(&mut s, json!({"standard": "pdfX4", "bleed": {"top": 9}}));
    assert_eq!(warnings.first().map(String::as_str), Some(super::pdf::BLEED_LEFT_OUT), "{warnings:?}");
    assert_eq!(warnings.get(1).map(String::as_str), Some("2 objects reach the trim edge but stop short of the bleed"), "{warnings:?}");
    // A page without the bleed (the default preset) doesn't warn, and neither does a page of the art's bounds.
    let (_, warnings) = pdf(&mut s, json!({}));
    assert!(!warnings.iter().any(|w| super::pdf::is_short_of_bleed(w)), "{warnings:?}");
    let (_, warnings) = pdf(&mut s, json!({"bleed": {"useDocument": true}, "useArtboards": false}));
    assert!(!warnings.iter().any(|w| super::pdf::is_short_of_bleed(w)), "{warnings:?}");
    // An explicit bleed counts too, and the Summary lists the warning.
    let (_, warnings) = pdf(&mut s, json!({"bleed": {"top": 9, "bottom": 9, "left": 9, "right": 9}}));
    assert!(warnings.iter().any(|w| super::pdf::is_short_of_bleed(w)), "{warnings:?}");
    let v = s.execute("document.pdfSettings", &json!({"bleed": {"useDocument": true}, "includeDocument": true})).unwrap();
    assert!(v["warnings"].as_array().unwrap().iter().any(|w| super::pdf::is_short_of_bleed(w.as_str().unwrap())), "{v}");
    // A group counts once, measured by its visible members: a hidden member that fills the bleed
    // doesn't hide a visible one at the trim edge.
    let mut s = bleed_session(json!(9));
    let fill = plain_rect(&mut s, [-9.0, -9.0, 209.0, 109.0]);
    let band = plain_rect(&mut s, [0.0, 0.0, 200.0, 20.0]);
    let side = plain_rect(&mut s, [0.0, 40.0, 20.0, 60.0]);
    s.execute("object.group", &json!({"ids": [fill, band, side]})).unwrap();
    s.execute("object.hide", &json!({"ids": [fill]})).unwrap();
    assert_eq!(short_of_bleed(&mut s), ["1 object reaches the trim edge but stops short of the bleed"]);
    // A clip group is measured by the art inside its clipping path, not by a clipping path that
    // reaches the bleed edge.
    let mut s = bleed_session(json!(9));
    let art = plain_rect(&mut s, [0.0, 0.0, 200.0, 20.0]);
    let clip = plain_rect(&mut s, [-9.0, -9.0, 209.0, 109.0]);
    s.execute("select.set", &json!({"ids": [art, clip]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    assert_eq!(short_of_bleed(&mut s).len(), 1);
    // A clipping path that paints a fill reaching the trim edge counts, though the art it clips is
    // inside: in a clip group, and as an object of its own in a clipping layer.
    let mut s = bleed_session(json!(9));
    let art = plain_rect(&mut s, [20.0, 30.0, 60.0, 60.0]);
    let clip = plain_rect(&mut s, [0.0, 0.0, 200.0, 100.0]);
    s.execute("select.set", &json!({"ids": [art, clip]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    assert!(short_of_bleed(&mut s).is_empty());
    s.execute("paint.setFill", &json!({"ids": [clip], "color": "#ff0000"})).unwrap();
    assert_eq!(short_of_bleed(&mut s).len(), 1);
    let mut s = bleed_session(json!(9));
    let clipping = s.execute("layer.new", &json!({})).unwrap()["id"].clone();
    plain_rect(&mut s, [20.0, 30.0, 60.0, 60.0]);
    let clip = plain_rect(&mut s, [0.0, 0.0, 200.0, 100.0]);
    s.execute("layer.clippingMask.toggle", &json!({"id": clipping})).unwrap();
    assert!(short_of_bleed(&mut s).is_empty());
    s.execute("paint.setFill", &json!({"ids": [clip], "color": "#ff0000"})).unwrap();
    assert_eq!(short_of_bleed(&mut s).len(), 1);
    // A hidden brushed member doesn't keep a group's visible art at the trim edge from counting.
    let mut s = bleed_session(json!(9));
    let brushed = plain_rect(&mut s, [-9.0, -9.0, 209.0, 109.0]);
    s.execute("brush.apply", &json!({"ids": [brushed], "name": "Charcoal"})).unwrap();
    let band = plain_rect(&mut s, [0.0, 0.0, 200.0, 20.0]);
    s.execute("object.group", &json!({"ids": [brushed, band]})).unwrap();
    s.execute("object.hide", &json!({"ids": [brushed]})).unwrap();
    assert_eq!(short_of_bleed(&mut s).len(), 1);
    // A clipping layer clips its art to the clipping path's geometry, not to the stroke around it:
    // the stroke reaches the trim edge, but the art it clips stops 5 pt inside.
    let mut s = bleed_session(json!(9));
    let clipping = s.execute("layer.new", &json!({})).unwrap()["id"].clone();
    plain_rect(&mut s, [-9.0, -9.0, 209.0, 109.0]);
    let clip = plain_rect(&mut s, [5.0, 5.0, 195.0, 95.0]);
    s.execute("layer.clippingMask.toggle", &json!({"id": clipping})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [clip], "color": "#ff0000"})).unwrap();
    s.execute("stroke.set", &json!({"ids": [clip], "weight": 10})).unwrap();
    assert_eq!(short_of_bleed(&mut s), ["1 object reaches the trim edge but stops short of the bleed"]);
}

/// No warning for art that already fills the bleed, art inside the trim, a document without a
/// bleed, art on hidden, non-printing or template layers, a side without a bleed, area type, a
/// masked object, or a `.ai` save.
#[test]
fn art_that_fills_the_bleed_or_stays_inside_does_not_warn() {
    let mut s = bleed_session(json!(9));
    plain_rect(&mut s, [-9.0, -9.0, 209.0, 109.0]);
    plain_rect(&mut s, [-20.0, 40.0, 50.0, 60.0]);
    plain_rect(&mut s, [10.0, 10.0, 190.0, 90.0]);
    assert!(short_of_bleed(&mut s).is_empty());
    // A document without a bleed has nothing to fall short of.
    let mut s = bleed_session(json!(0));
    plain_rect(&mut s, [0.0, 0.0, 200.0, 20.0]);
    assert!(short_of_bleed(&mut s).is_empty());
    // Layers that don't print.
    for props in [json!({"visible": false}), json!({"printable": false}), json!({"template": true})] {
        let mut s = bleed_session(json!(9));
        let layer = s.execute("layer.new", &json!({})).unwrap()["id"].clone();
        plain_rect(&mut s, [0.0, 0.0, 200.0, 20.0]);
        let mut p = props.clone();
        p["id"] = layer;
        s.execute("layer.setProps", &p).unwrap();
        assert!(short_of_bleed(&mut s).is_empty(), "{props}");
    }
    // A hidden object, and a group whose hidden member is the one at the trim edge.
    let mut s = bleed_session(json!(9));
    let id = plain_rect(&mut s, [0.0, 0.0, 200.0, 20.0]);
    s.execute("object.hide", &json!({"ids": [id]})).unwrap();
    assert!(short_of_bleed(&mut s).is_empty());
    let mut s = bleed_session(json!(9));
    let edge = plain_rect(&mut s, [0.0, 0.0, 200.0, 20.0]);
    let inside = plain_rect(&mut s, [10.0, 30.0, 50.0, 60.0]);
    s.execute("object.group", &json!({"ids": [edge, inside]})).unwrap();
    s.execute("object.hide", &json!({"ids": [edge]})).unwrap();
    assert!(short_of_bleed(&mut s).is_empty());
    // Art that lies in the bleed alone, away from the trim edge.
    let mut s = bleed_session(json!(9));
    plain_rect(&mut s, [20.0, -5.0, 60.0, -3.0]);
    assert!(short_of_bleed(&mut s).is_empty());
    // A guide in a group at the trim edge.
    let mut s = bleed_session(json!(9));
    let guide = plain_rect(&mut s, [0.0, 0.0, 200.0, 20.0]);
    s.execute("view.guides.make", &json!({})).unwrap();
    let inside = plain_rect(&mut s, [10.0, 30.0, 50.0, 60.0]);
    s.execute("object.group", &json!({"ids": [guide, inside]})).unwrap();
    assert!(short_of_bleed(&mut s).is_empty());
    // A brushed stroke, whose brush art can paint past its visual bounds, is not measured.
    let mut s = bleed_session(json!(9));
    let id = plain_rect(&mut s, [0.0, 0.0, 200.0, 20.0]);
    s.execute("brush.apply", &json!({"ids": [id], "name": "Charcoal"})).unwrap();
    assert!(short_of_bleed(&mut s).is_empty());
    // A path with no fill and no stroke paints nothing.
    let mut s = bleed_session(json!(9));
    let id = plain_rect(&mut s, [0.0, 0.0, 200.0, 20.0]);
    s.execute("paint.setFill", &json!({"ids": [id], "none": true})).unwrap();
    assert!(short_of_bleed(&mut s).is_empty());
    // An object at 0% opacity draws nothing.
    let mut s = bleed_session(json!(9));
    let id = plain_rect(&mut s, [0.0, 0.0, 200.0, 20.0]);
    s.execute("object.setProps", &json!({"ids": [id], "opacity": 0})).unwrap();
    assert!(short_of_bleed(&mut s).is_empty());
    // A clipping layer whose clipping path lies inside the trim draws none of its art at the edge.
    let mut s = bleed_session(json!(9));
    let clipping = s.execute("layer.new", &json!({})).unwrap()["id"].clone();
    plain_rect(&mut s, [0.0, 0.0, 200.0, 20.0]);
    plain_rect(&mut s, [10.0, 10.0, 60.0, 60.0]);
    s.execute("layer.clippingMask.toggle", &json!({"id": clipping})).unwrap();
    assert!(short_of_bleed(&mut s).is_empty());
    // A bleed on the top alone: art short at the left doesn't count, art short at the top does.
    let mut s = bleed_session(json!([9, 0, 0, 0]));
    plain_rect(&mut s, [0.0, 30.0, 40.0, 60.0]);
    assert!(short_of_bleed(&mut s).is_empty());
    plain_rect(&mut s, [60.0, 0.0, 100.0, 40.0]);
    assert_eq!(short_of_bleed(&mut s).len(), 1);
    // Area type is bounded by its frame, not its glyphs: a frame at the trim edge is not measured.
    let mut s = bleed_session(json!(9));
    s.execute("text.create", &json!({"x": 0, "y": 0, "text": "Title", "size": 12, "area": {"width": 200, "height": 40}})).unwrap();
    assert!(short_of_bleed(&mut s).is_empty());
    // An opacity mask decides what shows of the object, so a masked object is not measured.
    let mut s = bleed_session(json!(9));
    let band = plain_rect(&mut s, [0.0, 0.0, 200.0, 20.0]);
    let mask = plain_rect(&mut s, [20.0, 30.0, 60.0, 60.0]);
    s.execute("transparency.makeOpacityMask", &json!({"ids": [band, mask]})).unwrap();
    assert!(short_of_bleed(&mut s).is_empty());
    // A `.ai` save with a bleed doesn't warn: the check is PDF export's.
    let mut s = bleed_session(json!(9));
    plain_rect(&mut s, [0.0, 0.0, 200.0, 20.0]);
    assert_eq!(short_of_bleed(&mut s).len(), 1);
    let r = s.execute("document.export", &json!({"format": "ai", "bleed": {"useDocument": true}})).unwrap();
    assert!(!r["warnings"].to_string().contains("short of the bleed"), "{}", r["warnings"]);
}

/// The warning changes neither the art nor the page boxes.
#[test]
fn the_bleed_warning_changes_no_geometry_and_no_page_box() {
    let mut s = bleed_session(json!(9));
    plain_rect(&mut s, [0.0, 0.0, 200.0, 20.0]);
    let before = s.doc().unwrap().doc.clone();
    let v = s.execute("document.exportPdf", &json!({"bleed": {"useDocument": true}})).unwrap();
    assert!(v["warnings"].as_array().unwrap().iter().any(|w| super::pdf::is_short_of_bleed(w.as_str().unwrap())), "{v}");
    assert_eq!(s.doc().unwrap().doc, before);
    let info = s.execute("document.pdfInfo", &json!({"name": "x.pdf", "dataBase64": v["dataBase64"]})).unwrap();
    let boxes = &info["pageInfo"][0]["boxes"];
    let side = |b: &Value| {
        let n: Vec<f64> = b.as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
        (((n[2] - n[0]) * 100.0).round() / 100.0, ((n[3] - n[1]) * 100.0).round() / 100.0)
    };
    assert_eq!(side(&boxes["trim"]), (200.0, 100.0), "{info}");
    assert_eq!(side(&boxes["bleed"]), (218.0, 118.0), "{info}");
}

/// The ink amounts (0..1) `doc` shows at `p` in its images (the topmost image there).
fn image_inks_at(doc: &vectorcraft_doc::Document, p: craft_geom::Point) -> Option<[f32; 4]> {
    fn visit(n: &vectorcraft_doc::Node, out: &mut Vec<vectorcraft_doc::ImageObject>) {
        if let vectorcraft_doc::NodeKind::Image(im) = &n.kind {
            out.push((**im).clone());
        }
        for c in n.children().into_iter().flatten() {
            visit(c, out);
        }
    }
    let mut images = vec![];
    for l in &doc.layers {
        visit(l, &mut images);
    }
    images.iter().rev().find_map(|im| {
        let q = im.xf.inverse() * p;
        if q.x < 0.0 || q.y < 0.0 || q.x >= im.width as f64 || q.y >= im.height as f64 {
            return None;
        }
        let ink = doc.images.get(&im.key)?.sample_cmyk_object(q.x, q.y, (im.width, im.height), 1)?;
        Some(ink.map(|v| v as f32 / 255.0))
    })
}

#[test]
fn pdfx_1a_flattening_keeps_the_inks_behind_an_image_in_a_cmyk_document() {
    // #2160: a CMYK panel under a PNG with see-through pixels. The flattener rasterizes where the
    // image reaches; the panel there keeps its ink numbers instead of going through RGB.
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "colorMode": "cmyk"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 180, "height": 80})).unwrap();
    let teal = [1.0, 0.06, 0.41, 0.03];
    s.execute("paint.setFill", &json!({"color": {"c": teal[0], "m": teal[1], "y": teal[2], "k": teal[3]}})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_fn(40, 40, |x, _| image::Rgba([0, 120, 255, if x < 20 { 0 } else { 255 }]))).into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    s.execute("file.place", &json!({"name": "logos.png", "dataBase64": vectorcraft_format::base64_encode(&png), "at": [100, 50]})).unwrap();
    let v = s.execute("document.exportPdf", &json!({"standard": "pdfX1a"})).unwrap();
    let bytes = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
    let back = vectorcraft_pdf::import(&bytes).unwrap();
    // Behind the image's see-through half: the panel's own inks, K included.
    let ink = image_inks_at(&back, craft_geom::Point::new(88.0, 50.0)).expect("a CMYK image behind the see-through pixels");
    assert!(ink.iter().zip(teal).all(|(a, b)| (a - b).abs() <= 1.5 / 255.0), "{ink:?} is not {teal:?}");
}

/// How many objects of `d`, a 200 × 200 pt document, stop short of a 9 pt bleed.
fn short_of_9pt(d: &vectorcraft_doc::Document) -> usize {
    super::pdf::short_of_bleed(d, [9.0; 4], None, false)
}

/// A path with the corners `x0`, `x1` (50 to 100 pt down) and appearance `look`.
fn band(d: &mut vectorcraft_doc::Document, [x0, x1]: [f64; 2], look: vectorcraft_doc::Appearance) -> vectorcraft_doc::Node {
    vectorcraft_doc::Node::path(d.alloc_id(), craft_geom::shapes::rectangle(craft_geom::Rect::new(x0, 50.0, x1, 100.0)), look)
}

/// A layer or group that holds `members`, with appearance `look`.
fn holder(
    d: &mut vectorcraft_doc::Document,
    layer: bool,
    members: Vec<vectorcraft_doc::Node>,
    look: vectorcraft_doc::Appearance,
) -> vectorcraft_doc::Node {
    use vectorcraft_doc::{LayerColor, Node};
    let id = d.alloc_id();
    let mut n = if layer { Node::layer(id, "Holder", LayerColor::Preset(2)) } else { Node::group(id, vec![]) };
    *n.children_mut().unwrap() = members.into_iter().map(std::sync::Arc::new).collect();
    n.appearance = look.into();
    n
}

/// Appearances for the holders: a fill, and a stroke of `width` pt.
fn fill_look() -> vectorcraft_doc::Appearance {
    use vectorcraft_color::{Color, Paint};
    vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)
}

fn stroke_look(width: f64) -> vectorcraft_doc::Appearance {
    use vectorcraft_color::{Color, Paint};
    vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), width)
}

/// `d` with `n` as a layer of its own, or in the first layer when it is no layer.
fn put(mut d: vectorcraft_doc::Document, n: vectorcraft_doc::Node) -> vectorcraft_doc::Document {
    if n.is_layer() {
        d.layers.push(n.into());
    } else {
        std::sync::Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(n.into());
    }
    d
}

/// The bleed check measures the fills and strokes of a group or layer along the paths and clipping
/// paths in it that paint nothing themselves.
#[test]
fn the_bleed_check_measures_group_and_layer_paint_along_unpainted_paths() {
    use vectorcraft_doc::{Appearance, Document};
    // An 18 pt stroke reaches 9 pt past the path, to the edge of the bleed.
    let looks = || [("none", Appearance::default(), 0), ("fill", fill_look(), 1), ("2 pt", stroke_look(2.0), 1), ("18 pt", stroke_look(18.0), 0)];
    for layer in [false, true] {
        for in_clip_group in [false, true] {
            for (what, look, count) in looks() {
                let mut d = Document::new(200.0, 200.0);
                let mut member = band(&mut d, [150.0, 200.0], Appearance::default());
                if in_clip_group {
                    member = holder(&mut d, false, vec![member], Appearance::default());
                    member.set_clips(true);
                }
                let n = holder(&mut d, layer, vec![member], look);
                assert_eq!(short_of_9pt(&put(d, n)), count, "{what}, layer: {layer}, clip group: {in_clip_group}");
            }
        }
        // The stroke of a clip group or clipping layer stays inside its clipping path.
        for (what, look, count) in [("none", Appearance::default(), 0), ("18 pt", stroke_look(18.0), 1)] {
            let mut d = Document::new(200.0, 200.0);
            let path = band(&mut d, [150.0, 200.0], Appearance::default());
            let mut n = holder(&mut d, layer, vec![path], look);
            n.set_clips(true);
            assert_eq!(short_of_9pt(&put(d, n)), count, "{what} of the clipping object, layer: {layer}");
        }
    }
}

/// A clip group without a clipping outline supplies no shape for the enclosing group's fill.
#[test]
fn the_bleed_check_skips_clip_groups_without_a_clipping_outline() {
    use vectorcraft_doc::{Appearance, Document, Node, NodeKind, Symbol};
    let mut d = Document::new(200.0, 200.0);
    let mut clipping = holder(&mut d, false, vec![], Appearance::default());
    clipping.set_clips(true);
    let group = holder(&mut d, false, vec![clipping], fill_look());
    assert_eq!(short_of_9pt(&put(d.clone(), group)), 0, "an empty clip group");

    let art = band(&mut d, [150.0, 200.0], fill_look());
    d.symbols.push(Symbol { name: "Band".into(), art: art.into(), dynamic: false });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Band".into(), xf: craft_geom::Affine::IDENTITY });
    let member = band(&mut d, [160.0, 200.0], fill_look());
    let mut clipping = holder(&mut d, false, vec![instance, member], Appearance::default());
    clipping.set_clips(true);
    let group = holder(&mut d, false, vec![clipping], fill_look());
    assert_eq!(short_of_9pt(&put(d, group)), 0, "a symbol instance as the clipping path");
}

/// The bleed check combines the paint of nested layers along their member's path.
#[test]
fn the_bleed_check_combines_paint_from_nested_layers() {
    use vectorcraft_doc::{Appearance, Document};
    // The fill reaches x = 200. The strokes reach x = 201 and x = 209, the bleed edge.
    for (what, inner, outer, count) in [
        ("18 pt outer stroke", fill_look(), stroke_look(18.0), 0),
        ("2 pt outer stroke", fill_look(), stroke_look(2.0), 1),
        ("outer fill only", Appearance::default(), fill_look(), 1),
    ] {
        let mut d = Document::new(200.0, 200.0);
        let member = band(&mut d, [150.0, 200.0], Appearance::default());
        let inner = holder(&mut d, true, vec![member], inner);
        let outer = holder(&mut d, true, vec![inner], outer);
        assert_eq!(short_of_9pt(&put(d, outer)), count, "{what}");
    }
}

/// The stroke of a layer or group follows the shape of a member. It ignores the member's own
/// stroke and skips symbol instances. Enclosing clipping layers limit what the stroke paints.
#[test]
fn the_bleed_check_joins_a_member_with_the_stroke_of_what_holds_it() {
    use vectorcraft_doc::{Appearance, Document, Node, NodeKind, Symbol};
    for layer in [false, true] {
        // The strokes reach 200 and 205 pt, and one around the other would reach 209 pt.
        let mut d = Document::new(200.0, 200.0);
        let member = band(&mut d, [150.0, 196.0], stroke_look(8.0));
        let n = holder(&mut d, layer, vec![member], stroke_look(18.0));
        assert_eq!(short_of_9pt(&put(d, n)), 1, "a stroked member, layer: {layer}");

        let mut d = Document::new(200.0, 200.0);
        let art = band(&mut d, [150.0, 200.0], fill_look());
        d.symbols.push(Symbol { name: "Band".into(), art: art.into(), dynamic: false });
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Band".into(), xf: craft_geom::Affine::IDENTITY });
        let n = holder(&mut d, layer, vec![instance], stroke_look(18.0));
        assert_eq!(short_of_9pt(&put(d, n)), 1, "a symbol instance, layer: {layer}");
    }
    // The outer clipping path ends at 204 pt, inside the bleed, and the inner one past the bleed.
    let mut d = Document::new(200.0, 200.0);
    let path = band(&mut d, [150.0, 250.0], Appearance::default());
    let mut inner = holder(&mut d, true, vec![path], Appearance::default());
    inner.set_clips(true);
    let painted = holder(&mut d, true, vec![inner], stroke_look(18.0));
    let path = band(&mut d, [120.0, 204.0], Appearance::default());
    let mut outer = holder(&mut d, true, vec![path, painted], Appearance::default());
    outer.set_clips(true);
    assert_eq!(short_of_9pt(&put(d, outer)), 1, "a clipping layer in a clipping layer");
}

/// The group's art and the layer's fill fall on opposite sides of the clipping region.
#[test]
fn the_bleed_check_clips_layer_paint_and_member_art_before_joining() {
    use craft_geom::Affine;
    use vectorcraft_doc::{Appearance, Document, Node, NodeKind, Symbol};
    let mut d = Document::new(200.0, 200.0);
    // The symbol paints the band on the right and has no shape for the layer's fill.
    let right = band(&mut d, [210.0, 240.0], fill_look());
    d.symbols.push(Symbol { name: "Band".into(), art: right.into(), dynamic: false });
    let right = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Band".into(), xf: Affine::IDENTITY });
    let left = band(&mut d, [80.0, 130.0], Appearance::default());
    let group = holder(&mut d, false, vec![right, left], Appearance::default());
    let layer = holder(&mut d, true, vec![group], fill_look());
    let path = band(&mut d, [150.0, 200.0], Appearance::default());
    let mut clipping = holder(&mut d, true, vec![path, layer], Appearance::default());
    clipping.set_clips(true);
    assert_eq!(short_of_9pt(&put(d, clipping)), 0);
}

/// The fill of a layer paints the shapes of a sublayer at 0% opacity, the paint of a compound shape its
/// area, and that of a Shaper group its original shapes too. A brushed stroke of a layer has no known bounds.
#[test]
fn the_bleed_check_measures_layer_paint_over_unseen_and_joined_members() {
    use vectorcraft_doc::{Appearance, AppearanceItem, Document};
    for (look, count) in [(Appearance::default(), 0), (fill_look(), 1)] {
        let mut d = Document::new(200.0, 200.0);
        let member = band(&mut d, [150.0, 200.0], fill_look());
        let mut faded = holder(&mut d, true, vec![member], fill_look());
        faded.opacity = 0.0;
        let n = holder(&mut d, true, vec![faded], look.clone());
        assert_eq!(short_of_9pt(&put(d, n)), count, "a sublayer at 0% opacity");

        let mut d = Document::new(200.0, 200.0);
        let member = band(&mut d, [150.0, 200.0], fill_look());
        let mut shape = holder(&mut d, false, vec![member], look.clone());
        shape.extras_mut().compound_shape = true;
        assert_eq!(short_of_9pt(&put(d, shape)), count, "a compound shape");

        // The original shape draws nothing itself, and the drawn one ends inside the trim.
        let mut d = Document::new(200.0, 200.0);
        let members = [200.0, 180.0].map(|x1| band(&mut d, [150.0, x1], fill_look())).into();
        let mut shaper = holder(&mut d, false, members, look);
        shaper.extras_mut().shaper = Some(Box::default());
        assert_eq!(short_of_9pt(&put(d, shaper)), count, "a Shaper group");
    }
    // A brushed stroke at 0% opacity does not draw, and the fill below it does.
    for (brush, opacity, count) in [(None, 1.0, 1), (Some("Charcoal"), 1.0, 0), (Some("Charcoal"), 0.0, 1)] {
        let mut look = stroke_look(2.0);
        look.items.insert(0, fill_look().items.remove(0));
        for item in &mut look.items {
            if let AppearanceItem::Stroke(s) = item {
                s.brush = brush.map(String::from);
                s.opacity = opacity;
            }
        }
        let mut d = Document::new(200.0, 200.0);
        let member = band(&mut d, [150.0, 200.0], fill_look());
        let n = holder(&mut d, true, vec![member], look);
        assert_eq!(short_of_9pt(&put(d, n)), count, "{brush:?}");
    }
}

/// With Don't Fill Open Paths on, the fill of a group or layer paints only the closed subpaths in it.
#[test]
fn the_bleed_check_leaves_open_paths_out_of_group_and_layer_fills() {
    use craft_geom::{PathData, Point, SubPath};
    use vectorcraft_doc::{Appearance, Document, Node};
    let triangle = |x: f64, closed: bool| SubPath::polyline(&[Point::new(x - 40.0, 50.0), Point::new(x, 50.0), Point::new(x, 90.0)], closed);
    for layer in [false, true] {
        for clip in [false, true] {
            // The closed triangle beside the open one ends inside the trim.
            for (what, paths, short) in [
                ("closed", vec![triangle(200.0, true)], [1, 1]),
                ("open", vec![triangle(200.0, false)], [1, 0]),
                ("both", vec![triangle(200.0, false), triangle(100.0, true)], [1, 0]),
            ] {
                for (dont_fill, count) in [false, true].into_iter().zip(short) {
                    let mut d = Document::new(200.0, 200.0);
                    d.setup.dont_fill_open_paths = dont_fill;
                    let mut member = Node::path(d.alloc_id(), PathData::new(paths.clone()), Appearance::default());
                    if clip {
                        member = holder(&mut d, false, vec![member], Appearance::default());
                        member.set_clips(true);
                    }
                    let n = holder(&mut d, layer, vec![member], fill_look());
                    let mut d = put(d, n);
                    assert_eq!(short_of_9pt(&d), count, "{what}, layer: {layer}, clip group: {clip}, setting: {dont_fill}");
                    d.setup.bleed = [9.0; 4];
                    let (_, notes) = super::pdf::encode("document.exportPdf", &d, &json!({"bleed": {"useDocument": true}})).unwrap();
                    let warned = notes.iter().any(|n| super::pdf::is_short_of_bleed(&n.text));
                    assert_eq!(warned, count > 0, "export of {what}, layer: {layer}, clip group: {clip}, setting: {dont_fill}");
                    // The path's own fill.
                    let mut d = Document::new(200.0, 200.0);
                    d.setup.dont_fill_open_paths = dont_fill;
                    let path = Node::path(d.alloc_id(), PathData::new(paths.clone()), fill_look());
                    assert_eq!(short_of_9pt(&put(d, path)), count, "{what} with its own fill, setting: {dont_fill}");
                }
            }
        }
    }
    // The group's fill paints the closed triangle. The clipping path's own fill also paints
    // the open triangle at the trim.
    for (look, count) in [(Appearance::default(), 0), (fill_look(), 1)] {
        let mut d = Document::new(200.0, 200.0);
        d.setup.dont_fill_open_paths = true;
        let path = Node::path(d.alloc_id(), PathData::new(vec![triangle(200.0, false), triangle(100.0, true)]), look);
        let hidden = band(&mut d, [210.0, 260.0], fill_look());
        let mut group = holder(&mut d, false, vec![path, hidden], fill_look());
        group.set_clips(true);
        assert_eq!(short_of_9pt(&put(d, group)), count);
    }
}

/// A plain fill leaves out a lone anchor at the bleed edge.
#[test]
fn the_bleed_check_leaves_lone_anchors_out_of_plain_fills() {
    use craft_geom::{Point, Rect, SubPath, shapes};
    use vectorcraft_doc::{Appearance, Document, Node};
    for in_group in [false, true] {
        let mut d = Document::new(200.0, 200.0);
        let mut path = shapes::rectangle(Rect::new(150.0, 50.0, 200.0, 100.0));
        path.subpaths.push(SubPath::polyline(&[Point::new(209.0, 75.0)], false));
        let look = if in_group { Appearance::default() } else { fill_look() };
        let mut n = Node::path(d.alloc_id(), path, look);
        if in_group {
            n = holder(&mut d, false, vec![n], fill_look());
        }
        assert_eq!(short_of_9pt(&put(d, n)), 1, "group fill: {in_group}");
    }
}

/// With Don't Fill Open Paths on, a stroke still paints the open subpath at the trim edge.
#[test]
fn the_bleed_check_measures_strokes_on_open_parts_of_filled_paths() {
    use craft_geom::{Point, Rect, SubPath, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Node};
    for in_group in [false, true] {
        let mut d = Document::new(200.0, 200.0);
        d.setup.dont_fill_open_paths = true;
        let mut path = shapes::rectangle(Rect::new(50.0, 50.0, 100.0, 100.0));
        path.subpaths.push(SubPath::polyline(&[Point::new(160.0, 50.0), Point::new(200.0, 50.0), Point::new(200.0, 90.0)], false));
        let black = Paint::solid(Color::BLACK);
        let look = Appearance::basic(black.clone(), black, 2.0);
        let n = if in_group {
            let member = Node::path(d.alloc_id(), path, Appearance::default());
            holder(&mut d, false, vec![member], look)
        } else {
            Node::path(d.alloc_id(), path, look)
        };
        assert_eq!(short_of_9pt(&put(d, n)), 1, "group paint: {in_group}");
    }
}

/// The stroke of a layer follows the clipping outline, even when the path is grouped or hidden,
/// or its clipping layer is at 0% opacity. For an overlap or clipping type, the stroke follows
/// the intersection or the glyphs. A clipping path without a shape clips everything away.
#[test]
fn the_bleed_check_measures_layer_paint_along_clipping_paths_that_do_not_show() {
    use vectorcraft_doc::{Appearance, CharStyle, Document, NodeKind, TextKind, TextObject};
    for (what, count) in [("shown", 1), ("hidden", 1), ("faded", 1), ("grouped", 1), ("overlap", 1), ("instance", 0), ("area type", 0)] {
        let mut d = Document::new(200.0, 200.0);
        let mut path = band(&mut d, [150.0, 200.0], Appearance::default());
        match what {
            "hidden" => path.visible = false,
            "grouped" => path = holder(&mut d, false, vec![path], Appearance::default()),
            "overlap" => {
                let other = band(&mut d, [175.0, 220.0], Appearance::default());
                path = holder(&mut d, false, vec![path, other], Appearance::default());
                path.extras_mut().clip_intersect = true;
            }
            "instance" => path.kind = NodeKind::SymbolInstance { symbol: "Dot".into(), xf: craft_geom::Affine::translate((195.0, 75.0)) },
            "area type" => {
                // The glyphs end inside the trim.
                let mut text = TextObject::point((0.0, 0.0).into(), "Ab", CharStyle::default());
                text.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(150.0, 50.0, 200.0, 100.0)) };
                path.kind = NodeKind::Text(Box::new(text));
            }
            _ => {}
        }
        // The clipped object lies inside the trim, and at 0% opacity it does not count.
        let inside = band(&mut d, [160.0, 180.0], fill_look());
        let mut clipping = holder(&mut d, true, vec![path, inside], Appearance::default());
        clipping.set_clips(true);
        clipping.opacity = if what == "faded" { 0.0 } else { 1.0 };
        let n = holder(&mut d, true, vec![clipping], stroke_look(2.0));
        assert_eq!(short_of_9pt(&put(d, n)), count, "{what}");
    }
}

/// A layer in a group is measured as a group is: an unpainted path in it that reaches the bleed does
/// not hide that its art stops at the trim.
#[test]
fn the_bleed_check_measures_layers_in_groups_by_what_they_paint() {
    use vectorcraft_doc::{Appearance, Document};
    let mut d = Document::new(200.0, 200.0);
    let members = vec![band(&mut d, [150.0, 200.0], fill_look()), band(&mut d, [150.0, 209.0], Appearance::default())];
    let layer = holder(&mut d, true, members, Appearance::default());
    let group = holder(&mut d, false, vec![layer], Appearance::default());
    assert_eq!(short_of_9pt(&put(d, group)), 1);
}

/// A non-printing layer supplies shapes for the group's fill only when it is included.
#[test]
fn the_bleed_check_respects_the_print_option_of_layers_in_groups() {
    use vectorcraft_doc::{Appearance, Document, NodeKind};
    let mut d = Document::new(200.0, 200.0);
    let path = band(&mut d, [150.0, 200.0], Appearance::default());
    let mut layer = holder(&mut d, true, vec![path], Appearance::default());
    if let NodeKind::Layer { printable, .. } = &mut layer.kind {
        *printable = false;
    }
    let group = holder(&mut d, false, vec![layer], fill_look());
    let d = put(d, group);
    for (non_printing, count) in [(false, 0), (true, 1)] {
        assert_eq!(super::pdf::short_of_bleed(&d, [9.0; 4], None, non_printing), count, "include non-printing: {non_printing}");
    }
}

/// A visible effect with `params`.
fn effect(id: &str, params: Value) -> vectorcraft_doc::Effect {
    vectorcraft_doc::Effect { id: id.into(), params, visible: true }
}

/// Art that a Transform effect moves is measured where the effect draws it, whether the effect is on a
/// path, on its fill, or on the group or layer around it. The reach of a shadow does not count.
#[test]
fn the_bleed_check_measures_art_after_its_geometry_effects() {
    use vectorcraft_doc::{Appearance, Document};
    for on in ["path", "fill", "group", "layer", "layer fill"] {
        // Moved 9 pt right, the first path ends at the trim and the second one at the bleed edge.
        for (x1, count) in [(191.0, 1), (200.0, 0)] {
            let moved = effect("distort.transform", json!({"moveH": 9}));
            let shadow = effect("stylize.dropShadow", json!({"x": 20, "y": 0, "blur": 5}));
            let (mut path_look, mut holder_look) = (fill_look(), Appearance::default());
            match on {
                "path" => path_look.effects = vec![moved, shadow],
                "fill" => *path_look.items[0].effects_mut() = vec![moved],
                "layer fill" => {
                    (path_look, holder_look) = (Appearance::default(), fill_look());
                    *holder_look.items[0].effects_mut() = vec![moved];
                }
                _ => holder_look.effects = vec![moved, shadow],
            }
            let mut d = Document::new(200.0, 200.0);
            let path = band(&mut d, [100.0, x1], path_look);
            let n = holder(&mut d, on.starts_with("layer"), vec![path], holder_look);
            assert_eq!(short_of_9pt(&put(d, n)), count, "effect on the {on}, path to {x1}");
        }
    }
}

/// A Transform effect on the clipping path moves the edge that clips the art.
#[test]
fn the_bleed_check_uses_the_reshaped_clipping_path() {
    use vectorcraft_doc::{Appearance, Document};
    for (x1, count) in [(191.0, 1), (200.0, 0)] {
        let mut d = Document::new(200.0, 200.0);
        let mut look = Appearance::default();
        look.effects.push(effect("distort.transform", json!({"moveH": 9})));
        let clip = band(&mut d, [100.0, x1], look);
        let art = band(&mut d, [150.0, 209.0], fill_look());
        let mut group = holder(&mut d, false, vec![clip, art], Appearance::default());
        group.set_clips(true);
        // The moved edge reaches the trim at 200 pt or covers the bleed at 209 pt.
        assert_eq!(short_of_9pt(&put(d, group)), count, "clipping path to {x1}");
    }
}

/// Art inside a clipping path that an Offset Path effect leaves without a region does not show.
#[test]
fn the_bleed_check_leaves_out_art_in_a_clip_without_a_region() {
    use vectorcraft_doc::{Appearance, Document};
    for (offset, count) in [(0, 1), (-60, 0)] {
        let mut d = Document::new(200.0, 200.0);
        let mut look = Appearance::default();
        look.effects.push(effect("path.offsetPath", json!({"offset": offset})));
        let clip = band(&mut d, [100.0, 209.0], look);
        let art = band(&mut d, [150.0, 200.0], fill_look());
        let mut group = holder(&mut d, false, vec![clip, art], Appearance::default());
        group.set_clips(true);
        assert_eq!(short_of_9pt(&put(d, group)), count, "offset by {offset} pt");
    }
}

/// The members of a layer with a geometry effect count one by one, as those of other layers do: the one
/// that covers the bleed does not hide the ones that end at the trim.
#[test]
fn the_bleed_check_counts_the_members_of_a_layer_with_an_effect() {
    use vectorcraft_doc::{Appearance, Document};
    for move_h in [0, 9] {
        let look = Appearance { effects: vec![effect("distort.transform", json!({"moveH": move_h}))], ..Appearance::default() };
        let mut d = Document::new(200.0, 200.0);
        let trim = 200.0 - f64::from(move_h);
        let members = [trim, trim, trim + 9.0].map(|x1| band(&mut d, [100.0, x1], fill_look())).into();
        let layer = holder(&mut d, true, members, look);
        assert_eq!(short_of_9pt(&put(d, layer)), 2, "moved {move_h} pt");
    }
}

/// A layer's fill moves 9 pt inward to the trim, but its member's own fill reaches the bleed edge.
#[test]
fn the_bleed_check_counts_a_layers_reshaped_paint_and_members_together() {
    use vectorcraft_doc::Document;
    let mut d = Document::new(200.0, 200.0);
    let path = band(&mut d, [100.0, 209.0], fill_look());
    let mut look = fill_look();
    look.items[0].effects_mut().push(effect("distort.transform", json!({"moveH": -9})));
    let layer = holder(&mut d, true, vec![path], look);
    assert_eq!(short_of_9pt(&put(d, layer)), 0);
}

/// A group's or layer's Transform scales the projected art of a nested member. The 90° turn makes
/// the art 50 pt wide, and scaling it to 40% leaves it 20 pt wide, centered at x = 190.
#[test]
fn the_bleed_check_measures_3d_members_before_the_effects_around_them() {
    use vectorcraft_doc::{Appearance, Document};
    for layer in [false, true] {
        let mut d = Document::new(200.0, 200.0);
        let mut look = fill_look();
        look.effects.push(effect("threeD.rotate", json!({"rotationX": 0, "rotationY": 0, "rotationZ": 90})));
        let member = band(&mut d, [150.0, 230.0], look);
        let nested = holder(&mut d, false, vec![member], Appearance::default());
        let mut look = Appearance::default();
        look.effects.push(effect("distort.transform", json!({"scaleH": 40})));
        let container = holder(&mut d, layer, vec![nested], look);
        assert_eq!(short_of_9pt(&put(d, container)), 1, "on a layer: {layer}");
    }
}

/// A compound shape is measured by the area it draws, for its own fill and for that of the layer it is on.
#[test]
fn the_bleed_check_measures_a_compound_shape_by_its_area() {
    use vectorcraft_doc::{Appearance, Document, ShapeMode};
    for on_layer in [false, true] {
        for (mode, front, count) in
            [(ShapeMode::Add, [100.0, 209.0], 0), (ShapeMode::Intersect, [100.0, 209.0], 1), (ShapeMode::Subtract, [180.0, 209.0], 0)]
        {
            let mut d = Document::new(200.0, 200.0);
            let back = band(&mut d, [100.0, 200.0], fill_look());
            let mut front = band(&mut d, front, fill_look());
            front.extras_mut().shape_mode = mode;
            let (own, around) = if on_layer { (Appearance::default(), fill_look()) } else { (fill_look(), Appearance::default()) };
            let mut shape = holder(&mut d, false, vec![back, front], own);
            shape.extras_mut().compound_shape = true;
            let n = holder(&mut d, true, vec![shape], around);
            assert_eq!(short_of_9pt(&put(d, n)), count, "{mode:?}, fill of the layer: {on_layer}");
        }
    }
}

/// The fill of a layer along a group with a live Add counts the objects that the group combines. A hidden
/// object deeper in the group is none of them, so one that reaches the bleed edge does not count.
#[test]
fn the_bleed_check_leaves_hidden_objects_out_of_a_live_pathfinder_group() {
    use vectorcraft_doc::{Appearance, Document};
    for (visible, count) in [(false, 1), (true, 0)] {
        let mut d = Document::new(200.0, 200.0);
        let plain = Appearance::default;
        let (shown, mut deep) = (band(&mut d, [120.0, 200.0], plain()), band(&mut d, [120.0, 209.0], plain()));
        deep.visible = visible;
        let (left, inner) = (band(&mut d, [100.0, 150.0], plain()), holder(&mut d, false, vec![shown, deep], plain()));
        let look = Appearance { effects: vec![effect("pathfinder.add", json!({}))], ..plain() };
        let joined = holder(&mut d, false, vec![left, inner], look);
        let layer = holder(&mut d, true, vec![joined], fill_look());
        assert_eq!(short_of_9pt(&put(d, layer)), count, "the deep object is visible: {visible}");
    }
}

/// A symbol instance is measured by what its art draws: an open path that Don't Fill Open Paths leaves
/// without a fill does not count. Area type in the art does not keep the rest of it from counting.
#[test]
fn the_bleed_check_measures_an_instance_by_the_art_it_draws() {
    use craft_geom::{Affine, PathData, Point, SubPath, shapes};
    use vectorcraft_doc::{Appearance, CharStyle, Document, Node, NodeKind, Symbol, TextKind, TextObject};
    let placed = |mut d: Document, art: Vec<Node>| {
        let art = holder(&mut d, false, art, Appearance::default());
        d.symbols.push(Symbol { name: "Art".into(), art: std::sync::Arc::new(art), dynamic: false });
        let id = d.alloc_id();
        put(d, Node::new(id, NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::translate((50.0, 0.0)) }))
    };
    for (dont_fill, count) in [(false, 1), (true, 0)] {
        let mut d = Document::new(200.0, 200.0);
        d.setup.dont_fill_open_paths = dont_fill;
        let open = SubPath::polyline(&[Point::new(110.0, 50.0), Point::new(150.0, 50.0), Point::new(150.0, 90.0)], false);
        let open = Node::path(d.alloc_id(), PathData::new(vec![open]), fill_look());
        let closed = band(&mut d, [50.0, 100.0], fill_look());
        assert_eq!(short_of_9pt(&placed(d, vec![closed, open])), count, "Don't Fill Open Paths: {dont_fill}");
    }
    let mut d = Document::new(200.0, 200.0);
    let mut text = TextObject::point((0.0, 0.0).into(), "Ab", CharStyle::default());
    text.kind = TextKind::Area { frame: shapes::rectangle(craft_geom::Rect::new(60.0, 60.0, 90.0, 90.0)) };
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
    let art = band(&mut d, [50.0, 150.0], fill_look());
    assert_eq!(short_of_9pt(&placed(d, vec![art, text])), 1, "area type in the art");
}

/// A gradient whose stops are all at 0% opacity draws nothing. With one stop above it, the fill counts.
#[test]
fn the_bleed_check_leaves_out_fills_of_a_clear_gradient() {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    use vectorcraft_doc::{Appearance, Document};
    for (last, count) in [(0.0, 0), (0.5, 1)] {
        let stops = [(0.0, 0.0), (1.0, last)].map(|(offset, opacity)| GradientStop { opacity, ..GradientStop::new(offset, Color::BLACK) });
        let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops.into()))));
        let mut d = Document::new(200.0, 200.0);
        let path = band(&mut d, [150.0, 200.0], Appearance::basic(paint, Paint::None, 0.0));
        assert_eq!(short_of_9pt(&put(d, path)), count, "last stop at {last}");
    }
}

/// A fill paints nothing along a straight line or between lone anchors; a stroke paints the line.
#[test]
fn the_bleed_check_leaves_shapes_without_area_out_of_fills() {
    use craft_geom::{PathData, Point, SubPath};
    use vectorcraft_doc::{Document, Node};
    let ends = [Point::new(150.0, 50.0), Point::new(200.0, 90.0)];
    let line = || PathData::new(vec![SubPath::polyline(&ends, false)]);
    let anchors = PathData::new(ends.map(|p| SubPath::polyline(&[p], false)).into());
    for (what, path, look, count) in
        [("filled line", line(), fill_look(), 0), ("stroked line", line(), stroke_look(1.0), 1), ("filled anchors", anchors, fill_look(), 0)]
    {
        let mut d = Document::new(200.0, 200.0);
        let n = Node::path(d.alloc_id(), path, look);
        assert_eq!(short_of_9pt(&put(d, n)), count, "{what}");
    }
}

/// createLayers keeps a non-printing sublayer, and the fill of the layer around it paints its shapes on
/// the printed page. The sublayer's own art does not print.
#[test]
fn the_bleed_check_measures_layer_paint_along_kept_non_printing_sublayers() {
    use vectorcraft_doc::{Appearance, Document, NodeKind};
    for (look, create_layers, warned) in [(fill_look(), true, true), (fill_look(), false, false), (Appearance::default(), true, false)] {
        let mut d = Document::new(200.0, 200.0);
        d.setup.bleed = [9.0; 4];
        let path = band(&mut d, [150.0, 200.0], fill_look());
        let mut sublayer = holder(&mut d, true, vec![path], Appearance::default());
        if let NodeKind::Layer { printable, .. } = &mut sublayer.kind {
            *printable = false;
        }
        let filled = !look.items.is_empty();
        let layer = holder(&mut d, true, vec![sublayer], look);
        let options = json!({"bleed": {"useDocument": true}, "createLayers": create_layers});
        let (_, notes) = super::pdf::encode("document.exportPdf", &put(d, layer), &options).unwrap();
        let got = notes.iter().any(|n| super::pdf::is_short_of_bleed(&n.text));
        assert_eq!(got, warned, "layer with a fill: {filled}, createLayers: {create_layers}");
    }
}

/// createLayers writes a layer in a clip group of a layer as a PDF layer, which follows its Print option,
/// and a layer in any other group as ordinary art of the page. PDF 1.4 has no PDF layers.
#[test]
fn the_bleed_check_counts_non_printing_layers_that_are_not_pdf_layers() {
    use vectorcraft_doc::{Appearance, Document, NodeKind};
    for (what, plain_group, clip_group, version, warned) in [
        ("clip group", false, true, "1.7", false),
        ("clip group", false, true, "1.4", true),
        ("group", true, false, "1.7", true),
        ("clip group in a group", true, true, "1.7", true),
    ] {
        let mut d = Document::new(200.0, 200.0);
        d.setup.bleed = [9.0; 4];
        let art = band(&mut d, [150.0, 200.0], fill_look());
        let mut n = holder(&mut d, true, vec![art], Appearance::default());
        if let NodeKind::Layer { printable, .. } = &mut n.kind {
            *printable = false;
        }
        if clip_group {
            let clip = band(&mut d, [100.0, 220.0], Appearance::default());
            n = holder(&mut d, false, vec![clip, n], Appearance::default());
            n.set_clips(true);
        }
        if plain_group {
            n = holder(&mut d, false, vec![n], Appearance::default());
        }
        let options = json!({"bleed": {"useDocument": true}, "createLayers": true, "compatibility": version});
        let (_, notes) = super::pdf::encode("document.exportPdf", &put(d, n), &options).unwrap();
        assert_eq!(notes.iter().any(|n| super::pdf::is_short_of_bleed(&n.text)), warned, "{what}, PDF {version}");
    }
}

/// PDF 1.4 reports a page-size error with Create Acrobat Layers on.
#[test]
fn a_page_too_long_for_pdf_1_4_fails_with_create_layers() {
    let d = vectorcraft_doc::Document::new(40_000.5, 300.0);
    let options = json!({"compatibility": "1.4", "createLayers": true});
    let e = super::pdf::encode("document.exportPdf", &d, &options).unwrap_err();
    assert!(
        e.to_string().contains("PDF 1.4 files hold real numbers up to 32,767, and the page of artboard 1, 40001 pt long, needs larger ones"),
        "{e}"
    );
}

/// An instance in perspective is measured where its projection draws it.
#[test]
fn the_bleed_check_measures_an_instance_in_perspective_as_projected() {
    use craft_geom::{Affine, Homography};
    use vectorcraft_doc::{Document, Node, NodeKind, PerspectiveAttachment, Symbol};
    // Moved 50 pt right, the art ends at the trim.
    let moved = Homography([[1.0, 0.0, 50.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
    for (projection, count) in [(None, 0), (Some(moved.to_array()), 1)] {
        let mut d = Document::new(200.0, 200.0);
        let art = band(&mut d, [50.0, 150.0], fill_look());
        d.symbols.push(Symbol { name: "Art".into(), art: std::sync::Arc::new(art), dynamic: false });
        let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
        n.extras_mut().perspective = Some(Box::new(PerspectiveAttachment { projection, ..PerspectiveAttachment::new("left", 0.0) }));
        assert_eq!(short_of_9pt(&put(d, n)), count, "{projection:?}");
    }
}

/// A non-printing layer in a clip group is left out as it is in another group.
#[test]
fn the_bleed_check_leaves_non_printing_layers_in_clip_groups_out() {
    use vectorcraft_doc::{Appearance, Document, NodeKind};
    let mut d = Document::new(200.0, 200.0);
    let clip = band(&mut d, [100.0, 220.0], Appearance::default());
    let art = band(&mut d, [150.0, 200.0], fill_look());
    let mut layer = holder(&mut d, true, vec![art], Appearance::default());
    if let NodeKind::Layer { printable, .. } = &mut layer.kind {
        *printable = false;
    }
    let mut group = holder(&mut d, false, vec![clip, layer], Appearance::default());
    group.set_clips(true);
    let d = put(d, group);
    for (non_printing, count) in [(false, 0), (true, 1)] {
        assert_eq!(super::pdf::short_of_bleed(&d, [9.0; 4], None, non_printing), count, "include non-printing: {non_printing}");
    }
}

/// The clipping path keeps the shapes of its non-printing members when a non-printing sibling is left out.
#[test]
fn the_bleed_check_keeps_non_printing_shapes_in_the_clipping_path() {
    use vectorcraft_doc::{Appearance, Document, NodeKind};
    let mut d = Document::new(200.0, 200.0);
    let near = band(&mut d, [100.0, 180.0], Appearance::default());
    let far = band(&mut d, [100.0, 209.0], Appearance::default());
    let mut clip_layer = holder(&mut d, true, vec![far], Appearance::default());
    let bleed = band(&mut d, [150.0, 209.0], fill_look());
    let mut sibling = holder(&mut d, true, vec![bleed], Appearance::default());
    for n in [&mut clip_layer, &mut sibling] {
        if let NodeKind::Layer { printable, .. } = &mut n.kind {
            *printable = false;
        }
    }
    let clip = holder(&mut d, false, vec![near, clip_layer], Appearance::default());
    let trim = band(&mut d, [150.0, 200.0], fill_look());
    let mut group = holder(&mut d, false, vec![clip, trim, sibling], Appearance::default());
    group.set_clips(true);
    let d = put(d, group);
    // The clip reaches 209 pt either way. Including the sibling brings the group to the bleed edge.
    for (non_printing, count) in [(false, 1), (true, 0)] {
        assert_eq!(super::pdf::short_of_bleed(&d, [9.0; 4], None, non_printing), count, "include non-printing: {non_printing}");
    }
}

/// Members of a painted group on both sides of a clipping path show nothing inside it.
#[test]
fn the_bleed_check_clips_each_member_of_a_painted_group() {
    use vectorcraft_doc::{Appearance, Document};
    for (right, count) in [(250.0, 0), (150.0, 1)] {
        let mut d = Document::new(200.0, 200.0);
        let members = [[0.0, 50.0], [right, 300.0]].map(|x| band(&mut d, x, Appearance::default())).into();
        let painted = holder(&mut d, false, members, fill_look());
        let clip = band(&mut d, [100.0, 200.0], Appearance::default());
        let mut group = holder(&mut d, false, vec![clip, painted], Appearance::default());
        group.set_clips(true);
        assert_eq!(short_of_9pt(&put(d, group)), count, "right member from {right}");
    }
}

/// An unpainted path enters the neighboring bleed only through the fill of its group or layer.
#[test]
fn group_and_layer_fills_can_reach_the_bleed_of_a_neighboring_artboard() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::{Appearance, Node};
    let mut s = bleed_session(json!(9));
    s.execute("artboard.new", &json!({"x": 0, "y": 120, "width": 200, "height": 100})).unwrap();
    let doc = &*s.doc().unwrap().doc;
    for layer in [false, true] {
        for (look, warned) in [(Appearance::default(), false), (fill_look(), true)] {
            let mut d = doc.clone();
            let path = shapes::rectangle(Rect::new(20.0, 105.0, 90.0, 155.0));
            let member = Node::path(d.alloc_id(), path, Appearance::default());
            let n = holder(&mut d, layer, vec![member], look);
            let (_, notes) = super::pdf::encode("document.exportPdf", &put(d, n), &json!({"bleed": {"useDocument": true}})).unwrap();
            assert_eq!(notes.iter().any(|note| note.text == super::pdf::NEIGHBOURING_BLEED), warned, "layer: {layer}");
        }
    }
}

/// The bleed check measures clipped art inside the shapes that clip it: a symbol instance at the
/// trim edge in the clipping path of a clip group or a clipping layer shows no art there.
#[test]
fn the_bleed_check_leaves_an_instance_in_a_clipping_path_out() {
    use craft_geom::Rect;
    use std::sync::Arc;
    use vectorcraft_doc::{LayerColor, Node, NodeKind};
    for layer in [false, true] {
        let mut d = vectorcraft_doc::Document::new(200.0, 200.0);
        let path = |d: &mut vectorcraft_doc::Document, r: Rect| {
            Arc::new(Node::path(d.alloc_id(), craft_geom::shapes::rectangle(r), vectorcraft_doc::Appearance::default_art()))
        };
        let square = path(&mut d, Rect::new(50.0, 50.0, 100.0, 100.0));
        let xf = craft_geom::Affine::translate((195.0, 75.0));
        let edge = Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf }));
        let mask = Arc::new(Node::group(d.alloc_id(), vec![square, edge]));
        // The art ends at the trim's right edge, short of the bleed.
        let art = path(&mut d, Rect::new(20.0, 20.0, 200.0, 180.0));
        let mut clip = if layer { Node::layer(d.alloc_id(), "Clipped", LayerColor::Preset(2)) } else { Node::group(d.alloc_id(), vec![]) };
        *clip.children_mut().unwrap() = vec![mask, art.clone()];
        clip.set_clips(true);
        let count = |d: &vectorcraft_doc::Document| super::pdf::short_of_bleed(d, [9.0; 4], None, false);
        if layer {
            d.layers.push(Arc::new(clip));
        } else {
            Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(clip));
        }
        assert_eq!(count(&d), 0, "clipping layer: {layer}");
        Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(art);
        assert_eq!(count(&d), 1, "the same art unclipped, clipping layer: {layer}");
    }
}

/// The bleed check measures a blend of clipping paths in symbol art when a fill of the layer around
/// it, or a stroke that the symbol instance gives that layer, paints along them at the trim edge.
/// Without that paint the blend draws nothing.
#[test]
fn the_bleed_check_measures_painted_clipping_paths_in_symbol_art() {
    use craft_geom::{Affine, Rect};
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Node, NodeKind, Symbol, SymbolOverride};
    let black = || Paint::solid(Color::BLACK);
    for (paint, short) in [("no paint", 0), ("a fill of the layer", 1), ("a stroke of the instance", 1)] {
        let mut d = Document::new(200.0, 200.0);
        // The clipping paths end at the trim's right edge.
        let mut clipping_group = || {
            let path = craft_geom::shapes::rectangle(Rect::new(150.0, 50.0, 200.0, 100.0));
            let path = Arc::new(Node::path(d.alloc_id(), path, Appearance::default()));
            let mut group = Node::group(d.alloc_id(), vec![path]);
            group.set_clips(true);
            Arc::new(group)
        };
        let children = vec![clipping_group(), clipping_group()];
        let blend = Node::new(d.alloc_id(), NodeKind::Blend { children, spec: Box::default() });
        let mut around = Node::layer(d.alloc_id(), "Around", vectorcraft_doc::LayerColor::Preset(1));
        around.children_mut().unwrap().push(Arc::new(blend));
        if paint == "a fill of the layer" {
            around.appearance = Appearance::basic(black(), Paint::None, 0.0).into();
        }
        let art = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(around)]));
        d.symbols.push(Symbol { name: "Art".into(), art, dynamic: true });
        let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
        if paint == "a stroke of the instance" {
            let stroke = SymbolOverride { path: vec![0], stroke: Some(black()), ..Default::default() };
            instance.extras_mut().symbol_overrides.push(stroke);
        }
        Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(instance));
        assert_eq!(super::pdf::short_of_bleed(&d, [9.0; 4], None, false), short, "{paint}");
    }
}

/// Transparent art in a clipping layer whose clipping path is area type holding only a space,
/// which hides it: the files without transparency are written, without the art.
#[test]
fn flattening_for_pdfx_removes_transparent_art_that_a_clipping_layer_hides_entirely() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let [x, y, w, h] = FRAME;
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300, "colorMode": "cmyk"}));
    let layer = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h}));
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    run(&mut s, "paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}}));
    run(&mut s, "transparency.set", json!({"opacity": 80}));
    run(&mut s, "text.create", json!({"x": 50, "y": 50, "text": " ", "area": {"width": 80, "height": 60}}));
    run(&mut s, "layer.clippingMask.toggle", json!({"id": layer}));
    let reference = drawn(&read_back(&mut s, &json!({})));
    for flat in FLAT_FILES {
        let p: Value = serde_json::from_str(flat).unwrap();
        let back = match s.execute("document.exportPdf", &p) {
            Ok(v) => vectorcraft_pdf::import(&vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()).unwrap(),
            Err(e) => panic!("{flat}: {e}"),
        };
        assert_eq!(lost(&drawn(&back), &reference), 0, "{flat}: the hidden art prints");
    }
}

/// Object › Flatten Transparency of art in a clipping layer and art in the layer below that
/// reaches past the clipping path: when the layer below doesn't print, the clipping layer has
/// opacity, or the clipping path has a fill (see-through too, flattened keeping alpha, in a layer
/// with opacity or Multiply mode, or
/// over a layer with opacity, overlapping art of a layer with opacity or art an opacity mask
/// hides), the group stays in the clipping layer, the art below stays in its layer, and the page
/// looks the same.
#[test]
fn flattening_keeps_the_group_in_the_clipping_layer_when_the_layer_below_differs() {
    let mut wrong = vec![];
    let cases = [
        "the layer below doesn't print",
        "the clipping path has a fill",
        "the clipping path has a see-through fill, keeping alpha",
        "the clipping path has a see-through fill, in a layer with opacity",
        "the clipping path has a see-through fill, in a layer in Multiply mode",
        "the clipping path has a see-through fill, over a layer with opacity",
        "the clipping path has a see-through fill, over art that an opacity mask hides",
        "the clipping path has a see-through fill, over overlapping art of a layer at 50%",
        "the clipping path has no fill, in a layer with opacity",
    ];
    for case in cases {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 400, "height": 300, "colorMode": "rgb"}));
        let below = s.doc().unwrap().doc.layers[0].id.0;
        let orange = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 200, "height": 150}))["id"].clone();
        run(&mut s, "paint.setFill", json!({"color": "#ff8000"}));
        let upper = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
        let blue = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 80, "width": 200, "height": 150}))["id"].clone();
        run(&mut s, "paint.setFill", json!({"color": "#2040c0"}));
        run(&mut s, "transparency.set", json!({"opacity": 50}));
        let clip = run(&mut s, "shape.rectangle", json!({"x": 60, "y": 40, "width": 300, "height": 220}))["id"].clone();
        run(&mut s, "layer.clippingMask.toggle", json!({"id": upper}));
        if case.starts_with("the layer below") {
            run(&mut s, "layer.setProps", json!({"id": below, "printable": false}));
        } else if !case.contains("no fill") {
            run(&mut s, "paint.setFill", json!({"ids": [clip], "color": "#88ffcc"}));
        }
        let keeping_alpha = case.ends_with("keeping alpha");
        if case.contains("see-through fill") {
            run(&mut s, "transparency.set", json!({"ids": [clip], "opacity": 50}));
        }
        if case.ends_with("in a layer with opacity") {
            run(&mut s, "transparency.set", json!({"ids": [upper], "opacity": 80}));
        }
        if case.ends_with("over a layer with opacity") {
            run(&mut s, "transparency.set", json!({"ids": [below], "opacity": 50}));
        }
        if case.ends_with("an opacity mask hides") {
            run(&mut s, "layer.setCurrent", json!({"id": below}));
            run(&mut s, "select.set", json!({"ids": [orange]}));
            let group = run(&mut s, "object.group", json!({}))["id"].clone();
            let mask = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 200, "height": 150}))["id"].clone();
            run(&mut s, "paint.setFill", json!({"color": "#000000"}));
            run(&mut s, "select.set", json!({"ids": [group, mask]}));
            run(&mut s, "transparency.makeOpacityMask", json!({}));
        }
        if case.ends_with("Multiply mode") {
            run(&mut s, "transparency.set", json!({"ids": [upper], "blend": "multiply"}));
        }
        let mut art = vec![orange.clone()];
        if case.ends_with("a layer at 50%") {
            run(&mut s, "layer.setCurrent", json!({"id": below}));
            art.push(run(&mut s, "shape.rectangle", json!({"x": 80, "y": 60, "width": 120, "height": 120}))["id"].clone());
            run(&mut s, "paint.setFill", json!({"color": "#20a040"}));
            run(&mut s, "transparency.set", json!({"ids": [below], "opacity": 50}));
        }
        art.push(blue.clone());
        // The page as it prints.
        let printed = |d: &vectorcraft_doc::Document| {
            let mut d = d.clone();
            if case.starts_with("the layer below") {
                let mut layer = (*d.layers[0]).clone();
                layer.visible = false;
                d.layers[0] = layer.into();
            }
            drawn(&d)
        };
        let before = printed(&s.doc().unwrap().doc);
        run(&mut s, "select.set", json!({"ids": art}));
        run(&mut s, "object.flattenTransparency", json!({"preserveAlpha": keeping_alpha}));
        let d = &s.doc().unwrap().doc;
        let layer_of = |id: &Value| id.as_u64().and_then(|id| d.ancestry(vectorcraft_doc::NodeId(id))).map(|a| a[0].0);
        if layer_of(&orange) != Some(below) {
            wrong.push(format!("{case}: the art below is in layer {:?}", layer_of(&orange)));
        }
        let upper_art = d.node(vectorcraft_doc::NodeId(upper)).and_then(|l| l.children()).map_or(0, Vec::len);
        if d.node(vectorcraft_doc::NodeId(blue.as_u64().unwrap())).is_some() || upper_art != 2 {
            wrong.push(format!("{case}: the clipping layer holds {upper_art} objects"));
        }
        let after = printed(d);
        // Flat regions differ from see-through art along their antialiased edges.
        let (lost, differ) = (lost(&before, &after), differ(&before, &after));
        if lost > 0 || differ > 1200 {
            wrong.push(format!("{case}: {lost} pixels of art lost, {differ} pixels differ"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// #6861: Layer opacity, blend modes, sublayers with transparency, and empty transparent layers:
/// PDF/X-1a, PDF/X-3, and PDF 1.3 automatically flatten and reduce transparency without failing,
/// and the output contains no transparency dictionary or soft mask.
#[test]
fn pdfx_flattens_layer_and_sublayer_transparency() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"}));

    // Bottom layer: base artwork
    let _layer1 = s.doc().unwrap().doc.layers[0].id.0;
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 80, "height": 80}));
    run(&mut s, "paint.setFill", json!({"color": {"c": 1.0, "m": 0.0, "y": 0.0, "k": 0.0}}));

    // Middle layer with 50% opacity and Multiply blend mode
    let layer2 = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "shape.rectangle", json!({"x": 40, "y": 40, "width": 80, "height": 80}));
    run(&mut s, "paint.setFill", json!({"color": {"c": 0.0, "m": 1.0, "y": 0.0, "k": 0.0}}));
    run(&mut s, "transparency.set", json!({"ids": [layer2], "opacity": 50, "blend": "multiply"}));

    // Sublayer inside layer2 with 70% opacity
    let sublayer = run(&mut s, "layer.newSublayer", json!({"parent": layer2}))["id"].as_u64().unwrap();
    run(&mut s, "shape.rectangle", json!({"x": 60, "y": 60, "width": 80, "height": 80}));
    run(&mut s, "paint.setFill", json!({"color": {"c": 0.0, "m": 0.0, "y": 1.0, "k": 0.0}}));
    run(&mut s, "transparency.set", json!({"ids": [sublayer], "opacity": 70}));

    // Empty layer with opacity (must not leave /CA or /ca in output)
    let empty_layer = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "transparency.set", json!({"ids": [empty_layer], "opacity": 40}));

    for standard in ["pdfX1a", "pdfX3"] {
        let (text, warnings) = pdf(&mut s, json!({"standard": standard}));
        assert!(text.starts_with("%PDF-1.3"), "{standard}");
        assert!(warnings.iter().any(|w| w.contains("flattened")), "{standard}: expected flattening warning");
        for no in ["/SMask", "/S/Transparency", "/ca ", "/CA "] {
            assert!(!text.contains(no), "{standard}: forbidden token '{no}' found in text:\n{text}");
        }
        // Verify it can be imported back and renders artwork
        let v = s.execute("document.exportPdf", &json!({"standard": standard})).unwrap();
        let bytes = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
        let imported = vectorcraft_pdf::import(&bytes).unwrap();
        assert!(!imported.layers.is_empty());
        let rendered = drawn(&imported);
        let non_white = rendered.pixels.as_chunks::<4>().0.iter().filter(|p| p[..3].iter().any(|c| *c < 240)).count();
        assert!(non_white > 1000, "{standard}: flattened artwork failed to render, only {non_white} pixels");
    }

    // PDF 1.3 export with compatibility: 1.3
    let (text, warnings) = pdf(&mut s, json!({"compatibility": "1.3", "preserveEditing": false}));
    assert!(text.starts_with("%PDF-1.3"));
    assert!(warnings.iter().any(|w| w.contains("flattened")));
    for no in ["/SMask", "/S/Transparency", "/ca ", "/CA "] {
        assert!(!text.contains(no), "PDF 1.3: forbidden token '{no}' found in text");
    }
}
