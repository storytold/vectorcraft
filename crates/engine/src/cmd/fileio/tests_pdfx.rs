//! `document.exportPdf {standard}` with the PDF/X standards: choosing one sets its version and
//! turns off what it forbids, PDF/X-1a and PDF/X-3 flatten transparency (images with see-through
//! pixels too) before writing, PDF/X-4 keeps it, and passwords are refused.

use serde_json::{Value, json};

use super::*;

/// A document with a CMYK rectangle under a half-opaque RGB one, and a PNG with see-through
/// pixels over both.
fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 60, "height": 60})).unwrap();
    s.execute("paint.setFill", &json!({"color": {"model": "cmyk", "c": 1.0, "m": 0.0, "y": 0.0, "k": 0.0}})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 40, "y": 30, "width": 60, "height": 60})).unwrap();
    s.execute("paint.setFill", &json!({"color": {"model": "rgb", "r": 1.0, "g": 0.2, "b": 0.0}})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_fn(8, 8, |x, _| image::Rgba([0, 120, 255, if x < 4 { 0 } else { 255 }]))).into();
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
    s.execute("file.place", &json!({"name": "dots.png", "dataBase64": vectorcraft_format::base64_encode(&png), "at": [150, 50]})).unwrap();
    s
}

/// `document.exportPdf` with `p` (content streams readable) → (the file's text, warnings).
fn pdf(s: &mut Session, mut p: Value) -> (String, Vec<String>) {
    p["compression"] = json!({"compressText": false});
    let v = s.execute("document.exportPdf", &p).unwrap();
    let bytes = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
    let warnings = v["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap().to_string()).collect();
    (String::from_utf8_lossy(&bytes).into_owned(), warnings)
}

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

/// A cut line on the trim edge shows where the die cuts the page, so the bleed check leaves out a
/// path whose top stroke carries a fold line role and that paints no fill: a background that fills
/// the bleed and its cut line don't warn. The same line without the role, or with a fill, counts.
#[test]
fn a_fold_line_on_the_trim_edge_is_not_art_short_of_the_bleed() {
    let mut s = bleed_session(json!(9));
    plain_rect(&mut s, [-9.0, -9.0, 209.0, 109.0]);
    let line = plain_rect(&mut s, [0.0, 0.0, 200.0, 100.0]);
    s.execute("paint.setFill", &json!({"ids": [line], "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [line], "color": "#ff00ff"})).unwrap();
    assert_eq!(short_of_bleed(&mut s).len(), 1, "a stroke without a role is art");
    s.execute("addon.packaging.setRole", &json!({"ids": [line], "role": "cut"})).unwrap();
    assert!(short_of_bleed(&mut s).is_empty());
    s.execute("paint.setFill", &json!({"ids": [line], "color": "#ff0000"})).unwrap();
    assert_eq!(short_of_bleed(&mut s).len(), 1, "a fold line that fills is art");
}

/// A fold line is left out only when it paints nothing more than its role's stroke: a stroke under
/// that one and a group's own fill over its members still count where they reach the trim edge but
/// not the bleed. A compound clipping path that is a cut line counts by its fill alone, so one whose
/// fill stays inside the trim doesn't warn ([`a_wide_fold_line_does_not_hide_art_short_of_the_bleed`]
/// has one whose fill reaches the trim edge).
#[test]
fn a_fold_line_with_more_paint_still_counts() {
    // A stroke without a role under the cut line's stroke.
    let mut s = bleed_session(json!(9));
    plain_rect(&mut s, [-9.0, -9.0, 209.0, 109.0]);
    let line = plain_rect(&mut s, [0.0, 0.0, 200.0, 100.0]);
    s.execute("paint.setFill", &json!({"ids": [line], "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [line], "color": "#ff00ff"})).unwrap();
    s.execute("appearance.addStroke", &json!({"ids": [line]})).unwrap();
    s.execute("addon.packaging.setRole", &json!({"ids": [line], "role": "cut"})).unwrap();
    assert_eq!(short_of_bleed(&mut s).len(), 1, "the stroke under the cut line is art");

    // A group whose only member is a cut line, with a fill of its own.
    let mut s = bleed_session(json!(9));
    plain_rect(&mut s, [-9.0, -9.0, 209.0, 109.0]);
    let line = plain_rect(&mut s, [0.0, 0.0, 200.0, 100.0]);
    s.execute("paint.setFill", &json!({"ids": [line], "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [line], "color": "#ff00ff"})).unwrap();
    s.execute("addon.packaging.setRole", &json!({"ids": [line], "role": "cut"})).unwrap();
    let group = s.execute("object.group", &json!({"ids": [line]})).unwrap()["id"].clone();
    assert!(short_of_bleed(&mut s).is_empty(), "a group of a cut line alone");
    s.execute("appearance.addFill", &json!({"ids": [group]})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [group], "item": 0, "color": "#ff0000"})).unwrap();
    assert_eq!(short_of_bleed(&mut s).len(), 1, "the group's own fill is art");

    // A compound clipping path 5 pt inside the trim with a 10 pt cut line stroke: its stroke reaches
    // the trim edge, its fill doesn't, and the stroke is the fold line.
    let mut s = bleed_session(json!(9));
    plain_rect(&mut s, [-9.0, -9.0, 209.0, 109.0]);
    let inner = plain_rect(&mut s, [20.0, 20.0, 60.0, 60.0]);
    let edge = plain_rect(&mut s, [5.0, 5.0, 195.0, 95.0]);
    let clip = s.execute("object.compoundPath.make", &json!({"ids": [edge]})).unwrap()["id"].clone();
    s.execute("object.clippingMask.make", &json!({"ids": [inner, clip]})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [clip], "color": "#ff00ff"})).unwrap();
    s.execute("stroke.set", &json!({"ids": [clip], "weight": 10})).unwrap();
    s.execute("addon.packaging.setRole", &json!({"ids": [clip], "role": "cut"})).unwrap();
    assert!(short_of_bleed(&mut s).is_empty(), "a clipping path that is a cut line alone");
    s.execute("paint.setFill", &json!({"ids": [clip], "color": "#ff0000"})).unwrap();
    assert!(short_of_bleed(&mut s).is_empty(), "a cut line's fill inside the trim");
}

/// The rest of a fold line's paint is measured without its role's stroke: a 20 pt cut line stroke
/// on the trim edge reaches past a 9 pt bleed, and still the 1 pt stroke under it, or the fill of a
/// compound clipping path that is that cut line, warns where it stops at the trim edge.
#[test]
fn a_wide_fold_line_does_not_hide_art_short_of_the_bleed() {
    let mut s = bleed_session(json!(9));
    plain_rect(&mut s, [-9.0, -9.0, 209.0, 109.0]);
    let line = plain_rect(&mut s, [0.0, 0.0, 200.0, 100.0]);
    s.execute("paint.setFill", &json!({"ids": [line], "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [line], "color": "#ff00ff"})).unwrap();
    s.execute("appearance.addStroke", &json!({"ids": [line]})).unwrap();
    s.execute("stroke.set", &json!({"ids": [line], "weight": 20})).unwrap();
    assert!(short_of_bleed(&mut s).is_empty(), "without a role the wide stroke reaches the bleed");
    s.execute("addon.packaging.setRole", &json!({"ids": [line], "role": "cut"})).unwrap();
    assert_eq!(short_of_bleed(&mut s).len(), 1, "the narrow stroke under the wide cut line is art");

    let mut s = bleed_session(json!(9));
    plain_rect(&mut s, [-9.0, -9.0, 209.0, 109.0]);
    let inner = plain_rect(&mut s, [20.0, 20.0, 60.0, 60.0]);
    let edge = plain_rect(&mut s, [0.0, 0.0, 200.0, 100.0]);
    let clip = s.execute("object.compoundPath.make", &json!({"ids": [edge]})).unwrap()["id"].clone();
    s.execute("object.clippingMask.make", &json!({"ids": [inner, clip]})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [clip], "color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [clip], "color": "#ff00ff"})).unwrap();
    s.execute("stroke.set", &json!({"ids": [clip], "weight": 20})).unwrap();
    assert!(short_of_bleed(&mut s).is_empty(), "without a role the clipping path's stroke reaches the bleed");
    s.execute("addon.packaging.setRole", &json!({"ids": [clip], "role": "cut"})).unwrap();
    assert_eq!(short_of_bleed(&mut s).len(), 1, "the fill of a wide cut line clipping path is art");
}

/// A rectangle from (x0, y0) to (x1, y1) with a stroke and no fill, given the Cut role.
fn cut_line(s: &mut Session, rect: [f64; 4]) -> Value {
    let id = plain_rect(s, rect);
    s.execute("paint.setFill", &json!({"ids": [id], "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [id], "color": "#ff00ff"})).unwrap();
    s.execute("addon.packaging.setRole", &json!({"ids": [id], "role": "cut"})).unwrap();
    id
}

/// The own fill of a clip group paints the region it clips to, so a group that holds nothing but a
/// cut line counts where that region stops at the trim edge, whichever size the cut line has, and
/// doesn't where the region fills the bleed. Clipping layers and layers with a fill go by the same rule.
#[test]
fn a_clip_groups_own_paint_counts_around_a_fold_line() {
    const TRIM: [f64; 4] = [0.0, 0.0, 200.0, 100.0];
    const BLEED: [f64; 4] = [-9.0, -9.0, 209.0, 109.0];
    for (region, line, warned) in [(TRIM, TRIM, 1), (TRIM, [20.0, 20.0, 60.0, 60.0], 1), (BLEED, TRIM, 0)] {
        let mut s = bleed_session(json!(9));
        plain_rect(&mut s, BLEED);
        let line = cut_line(&mut s, line);
        let clip = plain_rect(&mut s, region);
        let group = s.execute("object.clippingMask.make", &json!({"ids": [line, clip]})).unwrap()["id"].clone();
        assert!(short_of_bleed(&mut s).is_empty(), "a clipped cut line alone");
        s.execute("appearance.addFill", &json!({"ids": [group]})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [group], "item": 0, "color": "#ff0000"})).unwrap();
        assert_eq!(short_of_bleed(&mut s).len(), warned, "clip region {region:?}");
    }
    // A layer's fill paints the cut line's outline, and a clipping layer's the region it clips to.
    for clips in [false, true] {
        let mut s = bleed_session(json!(9));
        cut_line(&mut s, TRIM);
        let layer = s.doc().unwrap().doc.layers[0].id.0;
        if clips {
            plain_rect(&mut s, TRIM);
            s.execute("layer.clippingMask.toggle", &json!({"id": layer})).unwrap();
        }
        assert!(short_of_bleed(&mut s).is_empty(), "a cut line alone on its layer, clipping {clips}");
        s.execute("appearance.addFill", &json!({"ids": [layer]})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [layer], "item": 0, "color": "#ff0000"})).unwrap();
        assert_eq!(short_of_bleed(&mut s).len(), 1, "the layer's own fill, clipping {clips}");
    }
}

/// A 20 pt cut line stroke on the trim edge reaches past a 9 pt bleed, and still the fill of the
/// group or layer that holds the line warns where it stops at the trim edge.
#[test]
fn a_wide_fold_line_does_not_hide_the_fill_of_what_holds_it() {
    const TRIM: [f64; 4] = [0.0, 0.0, 200.0, 100.0];
    let mut silent = Vec::new();
    for container in ["group", "group of a clip group", "clip group", "layer", "clipping layer"] {
        let mut s = bleed_session(json!(9));
        // The outer group's fill paints the region of the clip group in it, not the smaller cut line.
        let line = cut_line(&mut s, if container == "group of a clip group" { [20.0, 20.0, 60.0, 60.0] } else { TRIM });
        s.execute("stroke.set", &json!({"ids": [line], "weight": 20})).unwrap();
        let layer = json!(s.doc().unwrap().doc.layers[0].id.0);
        let clip = container.contains("clip").then(|| plain_rect(&mut s, TRIM));
        let mut filled = match container {
            "group" => s.execute("object.group", &json!({"ids": [line]})).unwrap()["id"].clone(),
            "layer" | "clipping layer" => layer.clone(),
            _ => s.execute("object.clippingMask.make", &json!({"ids": [line, clip]})).unwrap()["id"].clone(),
        };
        if container == "group of a clip group" {
            filled = s.execute("object.group", &json!({"ids": [filled]})).unwrap()["id"].clone();
        }
        if container == "clipping layer" {
            s.execute("layer.clippingMask.toggle", &json!({"id": layer})).unwrap();
        }
        assert!(short_of_bleed(&mut s).is_empty(), "{container}: the cut line alone");
        s.execute("appearance.addFill", &json!({"ids": [filled]})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [filled], "item": 0, "color": "#ff0000"})).unwrap();
        if short_of_bleed(&mut s).len() != 1 {
            silent.push(container);
        }
    }
    assert!(silent.is_empty(), "no warning for the fill of: {silent:?}");
}

/// The art of another artboard is looked for in a page's bleed by the same rule: a cut line there
/// doesn't warn, the same line without a role or with a fill does.
#[test]
fn a_fold_line_of_a_neighbouring_artboard_in_the_bleed_is_not_art() {
    let mut s = bleed_session(json!(9));
    s.execute("artboard.new", &json!({"x": 0, "y": 120, "width": 200, "height": 100})).unwrap();
    plain_rect(&mut s, [-9.0, -9.0, 209.0, 109.0]);
    let line = plain_rect(&mut s, [20.0, 105.0, 90.0, 155.0]);
    s.execute("paint.setFill", &json!({"ids": [line], "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [line], "color": "#ff00ff"})).unwrap();
    let warns = |s: &mut Session| pdf(s, json!({"bleed": {"useDocument": true}})).1.iter().any(|w| w == super::pdf::NEIGHBOURING_BLEED);
    assert!(warns(&mut s), "a stroke without a role is art");
    s.execute("addon.packaging.setRole", &json!({"ids": [line], "role": "cut"})).unwrap();
    assert!(!warns(&mut s), "a cut line is not");
    s.execute("paint.setFill", &json!({"ids": [line], "color": "#ff0000"})).unwrap();
    assert!(warns(&mut s), "with a fill it is");
}

/// A compound path is one cut line for all its outlines (several labels, a punched hole), by its
/// own appearance. Its fill makes it art only when it shows: none, hidden or at 0% opacity it
/// doesn't, and an opaque white one does, since it covers what is under it.
#[test]
fn a_compound_fold_line_counts_only_with_a_fill_that_shows() {
    let mut s = bleed_session(json!(9));
    plain_rect(&mut s, [-9.0, -9.0, 209.0, 109.0]);
    let outlines = [[0.0, 0.0, 95.0, 100.0], [105.0, 0.0, 200.0, 100.0], [40.0, 40.0, 60.0, 60.0]].map(|r| plain_rect(&mut s, r));
    let cut = s.execute("object.compoundPath.make", &json!({"ids": outlines})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"ids": [cut], "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [cut], "color": "#ff00ff"})).unwrap();
    assert_eq!(short_of_bleed(&mut s).len(), 1, "without a role it is art");
    s.execute("addon.packaging.setRole", &json!({"ids": [cut], "role": "cut"})).unwrap();
    assert!(short_of_bleed(&mut s).is_empty(), "no fill");
    s.execute("paint.setFill", &json!({"ids": [cut], "color": "#ffffff"})).unwrap();
    assert_eq!(short_of_bleed(&mut s).len(), 1, "an opaque white fill");
    let fill =
        s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(cut.as_u64().unwrap())).unwrap().appearance.items.iter().position(|i| i.is_fill()).unwrap();
    s.execute("appearance.setItem", &json!({"ids": [cut], "index": fill, "opacity": 0})).unwrap();
    assert!(short_of_bleed(&mut s).is_empty(), "a fill at 0% opacity");
    s.execute("appearance.setItem", &json!({"ids": [cut], "index": fill, "opacity": 100, "visible": false})).unwrap();
    assert!(short_of_bleed(&mut s).is_empty(), "a hidden fill");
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

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

/// The art a clip group crops in [`cropped`].
#[derive(Clone, Copy)]
pub(super) enum Art {
    /// A 240 × 160 image, with see-through pixels or without.
    Image { see_through: bool },
    /// A rectangle with a conic gradient fill, which the flattener rasterizes where transparency
    /// reaches it.
    Gradient,
    /// A rectangle with a drop shadow.
    Shadow,
}

/// Where [`cropped`] puts the cropped art, [x, y, width, height].
const FRAME: [f64; 4] = [40.0, 40.0, 240.0, 160.0];
/// The part of [`FRAME`] the clipping path of [`cropped`] shows.
pub(super) const CROP: [f64; 4] = [50.0, 50.0, 80.0, 60.0];

/// A `mode` document whose first artboard is `width` wide, with a dark square and, over it, `art`
/// filling [`FRAME`] in a clip group that shows [`CROP`] of it. The square lies inside the frame
/// and outside the crop: only the hidden part of the art covers it. → the session with the clip
/// group selected, and the group's id.
pub(super) fn cropped(mode: &str, width: f64, art: Art) -> (Session, u64) {
    cropped_by(mode, width, art, false)
}

/// [`cropped`], with the art and its clipping path in a clipping layer above the square's layer
/// when `layer`. → the session and the clip group's or the layer's id.
fn cropped_by(mode: &str, width: f64, art: Art, layer: bool) -> (Session, u64) {
    let [x, y, w, h] = FRAME;
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": width, "height": 300, "colorMode": mode}));
    run(&mut s, "shape.rectangle", json!({"x": 180, "y": 90, "width": 60, "height": 60}));
    run(&mut s, "paint.setFill", json!({"color": "#203040"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let layer = layer.then(|| run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap());
    let art = match art {
        Art::Image { see_through } => {
            let mut png = vec![];
            {
                let __dyn: image::DynamicImage = (image::RgbaImage::from_fn(240, 160, |x, y| {
                    image::Rgba([200, (x % 256) as u8, (y % 256) as u8, if see_through && x < 60 { 128 } else { 255 }])
                }))
                .into();
                let (__w, __h) = (__dyn.width(), __dyn.height());
                let (__layout, __sample, __raw) = match __dyn {
                    image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
                    image::DynamicImage::ImageLumaA8(b) => {
                        (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw())
                    }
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
            let placed =
                run(&mut s, "file.place", json!({"name": "photo.png", "dataBase64": vectorcraft_format::base64_encode(&png), "rect": FRAME}));
            placed["ids"][0].clone()
        }
        Art::Gradient | Art::Shadow => {
            let id = run(&mut s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h}))["id"].clone();
            run(&mut s, "paint.setStroke", json!({"none": true}));
            if matches!(art, Art::Gradient) {
                let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
                run(&mut s, "paint.setFill", json!({"gradient": {"kind": "conic", "stops": stops}}));
            } else {
                run(&mut s, "paint.setFill", json!({"color": "#c04020"}));
                run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "ids": [id]}));
            }
            id
        }
    };
    let [x, y, w, h] = CROP;
    let clip = run(&mut s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h}))["id"].clone();
    if let Some(layer) = layer {
        run(&mut s, "layer.clippingMask.toggle", json!({"id": layer}));
        run(&mut s, "select.set", json!({"ids": [art]}));
        return (s, layer);
    }
    run(&mut s, "select.set", json!({"ids": [art, clip]}));
    let group = run(&mut s, "object.clippingMask.make", json!({}))["id"].as_u64().unwrap();
    (s, group)
}

/// `document.exportPdf` with `p`, read back.
fn read_back(s: &mut Session, p: &Value) -> vectorcraft_doc::Document {
    let v = run(s, "document.exportPdf", p.clone());
    vectorcraft_pdf::import(&vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()).unwrap()
}

/// `doc`'s artboards drawn on white at 72 ppi.
pub(super) fn drawn(doc: &vectorcraft_doc::Document) -> vectorcraft_render::Rendered {
    let pages = doc.artboards.iter().map(|a| a.rect).reduce(|a, b| a.union(b)).unwrap();
    vectorcraft_render::Renderer::new().render_region(doc, pages, 1.0, true)
}

/// How many pixels show art in `reference` and are blank in `variant`.
pub(super) fn lost(reference: &vectorcraft_render::Rendered, variant: &vectorcraft_render::Rendered) -> usize {
    assert_eq!((reference.width, reference.height), (variant.width, variant.height));
    let (reference, variant) = (reference.pixels.as_chunks::<4>().0, variant.pixels.as_chunks::<4>().0);
    reference.iter().zip(variant).filter(|(r, v)| r[..3].iter().any(|c| *c < 200) && v[..3].iter().all(|c| *c >= 250)).count()
}

/// How many pixels of `a` and `b` differ by more than 24 in a channel.
fn differ(a: &vectorcraft_render::Rendered, b: &vectorcraft_render::Rendered) -> usize {
    assert_eq!((a.width, a.height), (b.width, b.height));
    let (a, b) = (a.pixels.as_chunks::<4>().0, b.pixels.as_chunks::<4>().0);
    a.iter().zip(b).filter(|(p, q)| p[..3].iter().zip(&q[..3]).any(|(x, y)| x.abs_diff(*y) > 24)).count()
}

/// The width and height of what each of `doc`'s images shows: its frame inside the clipping
/// paths around it.
pub(super) fn shown_image_sizes(doc: &vectorcraft_doc::Document) -> Vec<(f64, f64)> {
    use craft_geom::Rect;
    fn visit(n: &vectorcraft_doc::Node, clip: Option<Rect>, out: &mut Vec<(f64, f64)>) {
        let within = |r: Rect| clip.map_or(r, |c| c.intersect(r));
        if let vectorcraft_doc::NodeKind::Image(im) = &n.kind {
            let frame = im.xf.transform_rect_bbox(Rect::new(0.0, 0.0, im.width as f64, im.height as f64));
            let shown = within(frame);
            out.push((shown.width(), shown.height()));
        }
        let clip = if n.clips() { n.visual_bounds().map(within) } else { clip };
        for c in n.children().into_iter().flatten() {
            visit(c, clip, out);
        }
    }
    let mut out = vec![];
    for l in &doc.layers {
        visit(l, None, &mut out);
    }
    out
}

/// Checks that the PDF/X-1a, PDF/X-3 and PDF 1.3 files of `s` (with `extra` options) show all the
/// art the file with transparency shows, and that no image in them shows more than [`CROP`]. Adds
/// what is wrong to `wrong`.
fn check_flat_files(s: &mut Session, extra: &Value, what: &str, wrong: &mut Vec<String>) {
    let reference = drawn(&read_back(s, extra));
    for flat in [json!({"standard": "pdfX1a"}), json!({"standard": "pdfX3"}), json!({"compatibility": "1.3", "preserveEditing": false})] {
        let mut p = flat.clone();
        super::pdf::merge(&mut p, extra);
        let back = read_back(s, &p);
        let lost = lost(&reference, &drawn(&back));
        if lost > 0 {
            wrong.push(format!("{what}, {flat}: {lost} pixels of art went missing"));
        }
        let sizes = shown_image_sizes(&back);
        // An image reaches a pixel past its regions, and a group rasterized whole a point past
        // its visible bounds.
        if sizes.is_empty() || sizes.iter().any(|(w, h)| *w > CROP[2] + 3.0 || *h > CROP[3] + 3.0) {
            wrong.push(format!("{what}, {flat}: the images show {sizes:?}"));
        }
    }
}

/// Art cropped by a clipping path, in a PDF file without transparency: the part of the art the
/// clipping path hides is not rasterized, so art that lies under the hidden part alone still
/// shows. Each case is one way the cropped art comes to be flattened.
#[test]
fn flattening_cropped_art_for_pdfx_keeps_the_art_under_its_hidden_part() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let opaque = Art::Image { see_through: false };
    type Change = fn(&mut Session, u64);
    let cases: [(&str, Art, Change); 9] = [
        ("an image with see-through pixels", Art::Image { see_through: true }, |_, _| {}),
        ("a clip group with opacity", opaque, |s, _| {
            run(s, "transparency.set", json!({"opacity": 80}));
        }),
        ("a clip group with a blend mode", opaque, |s, _| {
            run(s, "transparency.set", json!({"blendMode": "multiply"}));
        }),
        ("a see-through object over the crop", opaque, |s, _| {
            run(s, "shape.rectangle", json!({"x": 60, "y": 60, "width": 40, "height": 30}));
            run(s, "paint.setFill", json!({"color": "#ffffff"}));
            run(s, "transparency.set", json!({"opacity": 60}));
        }),
        ("a gradient", Art::Gradient, |s, _| {
            run(s, "transparency.set", json!({"opacity": 80}));
        }),
        ("a raster effect", Art::Shadow, |_, _| {}),
        ("a clip group inside a clip group", Art::Image { see_through: true }, |s, group| {
            let outer = run(s, "shape.rectangle", json!({"x": 45, "y": 45, "width": 85, "height": 65}))["id"].clone();
            run(s, "select.set", json!({"ids": [group, outer]}));
            run(s, "object.clippingMask.make", json!({}));
        }),
        ("a clip group inside a group with opacity", opaque, |s, _| {
            run(s, "object.group", json!({}));
            run(s, "transparency.set", json!({"opacity": 80}));
        }),
        ("an even-odd compound clipping path", opaque, |s, group| {
            run(s, "transparency.set", json!({"opacity": 80}));
            let doc = s.doc_mut().unwrap();
            let mut d = (*doc.doc).clone();
            let clip = d.node(vectorcraft_doc::NodeId(group)).unwrap().children().unwrap()[0].id;
            let mut ring = craft_geom::shapes::rectangle(craft_geom::Rect::new(50.0, 50.0, 130.0, 110.0));
            ring.subpaths.extend(craft_geom::shapes::rectangle(craft_geom::Rect::new(70.0, 65.0, 110.0, 95.0)).subpaths);
            if let vectorcraft_doc::NodeKind::Path { path, rule, .. } = &mut d.node_mut(clip).unwrap().kind {
                (*path, *rule) = (ring, craft_geom::FillRule::EvenOdd);
            }
            doc.doc = d.into();
        }),
    ];
    let mut wrong = vec![];
    for mode in ["cmyk", "rgb"] {
        for (what, art, change) in cases {
            let (mut s, group) = cropped(mode, 400.0, art);
            change(&mut s, group);
            check_flat_files(&mut s, &json!({}), &format!("{mode}: {what}"), &mut wrong);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The same with the Medium and Low Resolution presets, and with a balance of 0, which rasterizes
/// the whole group of the cropped art over the group's visible bounds.
#[test]
fn flattening_cropped_art_for_pdfx_keeps_the_art_under_its_hidden_part_with_each_preset() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut wrong = vec![];
    for extra in [json!({"flattenerPreset": "medium"}), json!({"flattenerPreset": "low"}), json!({"flattener": {"balance": 0}})] {
        for (art, name) in [(Art::Image { see_through: true }, "image"), (Art::Gradient, "gradient")] {
            let (mut s, _) = cropped("cmyk", 400.0, art);
            run(&mut s, "transparency.set", json!({"opacity": 80}));
            check_flat_files(&mut s, &extra, &format!("{name}, {extra}"), &mut wrong);
        }
    }
    // A cropped rectangle with a solid fill, rasterized whole.
    let (mut s, group) = cropped("cmyk", 400.0, Art::Gradient);
    let art = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(group)).unwrap().children().unwrap()[1].id.0;
    run(&mut s, "paint.setFill", json!({"ids": [art], "color": "#c04020"}));
    run(&mut s, "transparency.set", json!({"ids": [group], "opacity": 80}));
    check_flat_files(&mut s, &json!({"flattener": {"balance": 0}}), "solid fill, balance 0", &mut wrong);
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A cropped rectangle with a linear gradient, in a clip group at 80%: the files without
/// transparency print the art the file with transparency prints, the gradient as a gradient with
/// no image, in a CMYK and an RGB document.
#[test]
fn flattening_a_cropped_linear_gradient_for_pdfx_keeps_it_a_gradient() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for mode in ["cmyk", "rgb"] {
        let (mut s, group) = cropped(mode, 400.0, Art::Gradient);
        let art = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(group)).unwrap().children().unwrap()[1].id.0;
        let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
        run(&mut s, "paint.setFill", json!({"ids": [art], "gradient": {"kind": "linear", "stops": stops}}));
        run(&mut s, "transparency.set", json!({"ids": [group], "opacity": 80}));
        let reference = drawn(&read_back(&mut s, &json!({})));
        for flat in FLAT_FILES {
            let p: Value = serde_json::from_str(flat).unwrap();
            let back = read_back(&mut s, &p);
            assert_eq!(lost(&reference, &drawn(&back)), 0, "{mode}, {flat}: art went missing");
            assert!(shown_image_sizes(&back).is_empty(), "{mode}, {flat}: {:?}", shown_image_sizes(&back));
            let mut gradient_path = false;
            for layer in &back.layers {
                layer.walk(&mut |n| {
                    gradient_path |= matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. })
                        && n.appearance.items.iter().any(|i| i.is_fill() && matches!(i.paint(), vectorcraft_color::Paint::Gradient(_)));
                });
            }
            assert!(gradient_path, "{mode}, {flat}: no gradient-filled path");
        }
    }
}

/// Two overlapping gradients need an image where transparency reaches them; one gradient alone
/// stays a gradient. Only the former adds the gradient rasterization warning.
#[test]
fn pdfx_warns_only_when_flattening_rasterizes_a_gradient() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let warning = crate::cmd::flatten::GRADIENTS_RASTERIZED;
    for overlapping in [true, false] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 100}));
        let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
        if overlapping {
            run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 60}));
            run(&mut s, "paint.setStroke", json!({"none": true}));
            run(&mut s, "paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}}));
        }
        run(&mut s, "shape.rectangle", json!({"x": 40, "y": 30, "width": 60, "height": 60}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        run(&mut s, "paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}}));
        run(&mut s, "transparency.set", json!({"opacity": 50}));
        let (_, warnings) = pdf(&mut s, json!({"standard": "pdfX1a"}));
        assert!(warnings.iter().any(|w| w.contains("flattened")), "overlapping {overlapping}: {warnings:?}");
        assert_eq!(warnings.iter().any(|w| w == warning), overlapping, "overlapping {overlapping}: {warnings:?}");
    }
}

/// The hidden part of cropped art on one artboard lies over the next artboard: that page keeps
/// its art.
#[test]
fn flattening_cropped_art_for_pdfx_keeps_the_next_page_under_its_hidden_part() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    // The crop is on the first artboard, and the square on the second.
    let (mut s, _) = cropped("cmyk", 150.0, Art::Image { see_through: true });
    run(&mut s, "artboard.new", json!({"x": 170, "y": 0, "width": 230, "height": 300}));
    assert_eq!(read_back(&mut s, &json!({"standard": "pdfX1a"})).artboards.len(), 2);
    let mut wrong = vec![];
    check_flat_files(&mut s, &json!({}), "two artboards", &mut wrong);
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Art cropped by a clipping layer, over a square in the layer below: the square keeps showing,
/// also with a second square in that layer under both the crop and the hidden part, or with a
/// see-through rectangle over both in a layer above.
#[test]
fn flattening_art_of_a_clipping_layer_for_pdfx_keeps_the_art_under_its_hidden_part() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    type Change = fn(&mut Session, u64);
    let cases: [(&str, Change); 3] = [
        ("alone", |_, _| {}),
        ("over a square under the crop's edge", |s, _| {
            let below = s.doc().unwrap().doc.layers[0].id.0;
            run(s, "layer.setCurrent", json!({"id": below}));
            run(s, "shape.rectangle", json!({"x": 110, "y": 60, "width": 50, "height": 30}));
            run(s, "paint.setFill", json!({"color": "#406020"}));
        }),
        ("under a see-through rectangle over the crop's edge", |s, _| {
            run(s, "layer.new", json!({}));
            run(s, "shape.rectangle", json!({"x": 110, "y": 60, "width": 50, "height": 30}));
            run(s, "paint.setFill", json!({"color": "#406020"}));
            run(s, "transparency.set", json!({"opacity": 60}));
        }),
    ];
    let mut wrong = vec![];
    for mode in ["cmyk", "rgb"] {
        for art in [Art::Image { see_through: true }, Art::Gradient] {
            for (what, change) in cases {
                let (mut s, layer) = cropped_by(mode, 400.0, art, true);
                run(&mut s, "transparency.set", json!({"opacity": 80}));
                change(&mut s, layer);
                check_flat_files(&mut s, &json!({}), &format!("{mode}: a clipping layer {what}"), &mut wrong);
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Documents in which no clip group hides art export the same bytes as they did when the
/// flattener rasterized hidden art too.
#[test]
fn flat_pdf_files_of_art_that_no_clip_group_hides_are_unchanged() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    use crate::cmd::flatten::with_clips_ignored as before;
    // Written at one time, so two files differ only by what they draw.
    let bytes = |s: &mut Session, p: &Value| super::pdf::encode_at("document.exportPdf", &s.doc().unwrap().doc, p, Some(1_700_000_000)).unwrap().0;
    let files = [
        json!({"standard": "pdfX1a"}),
        json!({"standard": "pdfX3"}),
        json!({"compatibility": "1.3", "preserveEditing": false}),
        json!({"standard": "pdfX1a", "flattener": {"balance": 0}}),
        json!({"standard": "pdfX1a", "flattenerPreset": "low"}),
    ];
    // Transparency without a clip group.
    let mut plain = session();
    // A clip group at 80% whose clipping path is as large as its art, over the edge of a square.
    let mut fitted = Session::new();
    run(&mut fitted, "file.new", json!({"width": 400, "height": 300, "colorMode": "cmyk"}));
    run(&mut fitted, "shape.rectangle", json!({"x": 180, "y": 90, "width": 160, "height": 160}));
    run(&mut fitted, "paint.setFill", json!({"color": "#203040"}));
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_fn(240, 160, |x, y| image::Rgba([200, x as u8, y as u8, 255]))).into();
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
    let photo =
        run(&mut fitted, "file.place", json!({"name": "photo.png", "dataBase64": vectorcraft_format::base64_encode(&png), "rect": FRAME}))["ids"][0]
            .clone();
    let [x, y, w, h] = FRAME;
    let clip = run(&mut fitted, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h}))["id"].clone();
    run(&mut fitted, "select.set", json!({"ids": [photo, clip]}));
    run(&mut fitted, "object.clippingMask.make", json!({}));
    run(&mut fitted, "transparency.set", json!({"opacity": 80}));
    // Cropped art that is not flattened: nothing on it is see-through.
    let (mut opaque, _) = cropped("cmyk", 400.0, Art::Image { see_through: false });
    for (what, s) in [("no clip group", &mut plain), ("a clipping path as large as its art", &mut fitted), ("opaque cropped art", &mut opaque)] {
        for p in &files {
            assert!(bytes(s, p) == before(|| bytes(s, p)), "{what}, {p}");
        }
    }
    // Art that a clip group hides is what changes.
    let (mut s, _) = cropped("cmyk", 400.0, Art::Image { see_through: true });
    assert!(bytes(&mut s, &files[0]) != before(|| bytes(&mut s, &files[0])));
}

/// The options of the PDF files without transparency.
const FLAT_FILES: [&str; 3] = [r#"{"standard": "pdfX1a"}"#, r#"{"standard": "pdfX3"}"#, r#"{"compatibility": "1.3", "preserveEditing": false}"#];

/// [`cropped_by`]'s clipping layer of a gradient at 80%, with a rectangle in the layer below that
/// crosses the crop's right edge. → the session and the clipping layer's id.
fn clipping_layer_over_a_rectangle(mode: &str) -> (Session, u64) {
    let (mut s, layer) = cropped_by(mode, 400.0, Art::Gradient, true);
    run(&mut s, "transparency.set", json!({"opacity": 80}));
    let below = s.doc().unwrap().doc.layers[0].id.0;
    run(&mut s, "layer.setCurrent", json!({"id": below}));
    run(&mut s, "shape.rectangle", json!({"x": 100, "y": 60, "width": 120, "height": 40}));
    run(&mut s, "paint.setFill", json!({"color": "#406020"}));
    (s, layer)
}

/// A clipping layer over a layer that doesn't print, and a clipping layer that doesn't print
/// over one that does: the files without transparency print what the file with transparency
/// prints, and nothing of the layer that doesn't print.
#[test]
fn flattening_for_pdfx_leaves_out_the_layers_that_do_not_print() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut wrong = vec![];
    for mode in ["cmyk", "rgb"] {
        for clipping_layer_prints in [true, false] {
            let (mut s, layer) = clipping_layer_over_a_rectangle(mode);
            let below = s.doc().unwrap().doc.layers[0].id.0;
            let off = if clipping_layer_prints { below } else { layer };
            run(&mut s, "layer.setProps", json!({"id": off, "printable": false}));
            let reference = drawn(&read_back(&mut s, &json!({})));
            for flat in FLAT_FILES {
                let back = drawn(&read_back(&mut s, &serde_json::from_str(flat).unwrap()));
                let (lost, gained) = (lost(&reference, &back), lost(&back, &reference));
                if lost + gained > 0 {
                    wrong.push(format!("{mode}, clipping layer prints: {clipping_layer_prints}, {flat}: {lost} pixels lost, {gained} gained"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A clipping layer whose clipping path has a fill: the files without transparency show the art
/// over the fill, not the fill over the art.
#[test]
fn flattening_for_pdfx_keeps_the_art_of_a_clipping_layer_over_its_clipping_path_fill() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut wrong = vec![];
    for mode in ["cmyk", "rgb"] {
        let (mut s, layer) = clipping_layer_over_a_rectangle(mode);
        let clip = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(layer)).unwrap().children().unwrap()[0].id.0;
        run(&mut s, "paint.setFill", json!({"ids": [clip], "color": "#ffdd00"}));
        let reference = drawn(&read_back(&mut s, &json!({})));
        for flat in FLAT_FILES {
            let back = drawn(&read_back(&mut s, &serde_json::from_str(flat).unwrap()));
            // PDF/X-1a converts an RGB document's colors to CMYK.
            let converted = mode == "rgb" && flat.contains("pdfX1a");
            let (lost, differ) = (lost(&reference, &back), if converted { 0 } else { differ(&reference, &back) });
            if lost > 0 || differ > 100 {
                wrong.push(format!("{mode}, {flat}: {lost} pixels of art lost, {differ} pixels differ"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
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
            run(&mut s, "transparency.set", json!({"ids": [upper], "blendMode": "multiply"}));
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
    run(&mut s, "transparency.set", json!({"ids": [layer2], "opacity": 50, "blendMode": "multiply"}));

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

#[test]
fn pdf_outlining_does_not_wrap_layer_transparency_into_groups() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 200}));
    let layer1 = s.doc().unwrap().doc.layers[0].id.0;
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 80, "height": 80}));
    run(&mut s, "transparency.set", json!({"ids": [layer1], "opacity": 60}));

    let o = crate::cmd::FlattenOptions { text_to_outlines: true, ..Default::default() };
    let doc = s.doc().unwrap().doc.clone();
    let flattened = crate::cmd::flatten::flatten_expanded(&doc, &o).unwrap();
    let resulting_doc = flattened.as_ref().unwrap_or(&doc);
    assert_eq!(resulting_doc.layers.len(), 1);
    let l = &resulting_doc.layers[0];
    assert_eq!(l.opacity, 0.6);
    assert!(!matches!(l.children().unwrap()[0].kind, vectorcraft_doc::NodeKind::Group { .. }));
}
