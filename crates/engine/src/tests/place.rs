//! File → Place (`file.place`, `file.place.info`, `image.info`) and the place cursor
//! (`file.place.queue` and the `place` tool).

use std::sync::Arc;

use craft_geom::{Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Knockout, LayerColor, Node, NodeKind};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
}

/// A `w`×`h` PNG of one colour (`rgba`), declaring `ppi` when given.
fn png(w: u32, h: u32, rgba: [u8; 4], ppi: Option<f64>) -> Vec<u8> {
    let mut out = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(w, h, image::Rgba(rgba))).into();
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
            .map(|__b| out.extend_from_slice(&__b))
    }
    .unwrap();
    match ppi {
        Some(r) => cmd::fileio::ppi::with_png_resolution(&out, (r, r)),
        None => out,
    }
}

fn file(name: &str, bytes: &[u8]) -> Value {
    json!({ "name": name, "dataBase64": vectorcraft_format::base64_encode(bytes) })
}

/// `file.place` of `bytes` named `name`, with `extra` params.
fn place(s: &mut Session, name: &str, bytes: &[u8], extra: Value) -> Value {
    let mut p = file(name, bytes);
    if let (Some(o), Value::Object(e)) = (p.as_object_mut(), extra) {
        o.extend(e);
    }
    s.execute("file.place", &p).unwrap()
}

fn node(s: &Session, id: &Value) -> Node {
    s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().clone()
}

fn top_children(s: &Session) -> Vec<Arc<Node>> {
    s.doc().unwrap().doc.layers.last().unwrap().children().unwrap().clone()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

fn serialize(s: &mut Session, format: &str) -> Vec<u8> {
    let v = s.execute("document.serialize", &json!({"format": format})).unwrap();
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()
}

fn eps_of(s: &mut Session) -> Vec<u8> {
    let v = s.execute("document.exportEps", &json!({})).unwrap();
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()
}

/// `file.place.info`'s width and height for `bytes` named `name`, with `extra` params.
fn info_size(s: &mut Session, name: &str, bytes: &[u8], extra: Value) -> (f64, f64) {
    let mut p = file(name, bytes);
    if let (Some(o), Value::Object(e)) = (p.as_object_mut(), extra) {
        o.extend(e);
    }
    let r = s.execute("file.place.info", &p).unwrap();
    (r["width"].as_f64().unwrap(), r["height"].as_f64().unwrap())
}

/// The bounds of what the active document's art draws ([`vectorcraft_render::encode::art_bounds`])
/// lie within a millionth of a point of `want`.
fn drawn_at(s: &Session, want: Rect) -> bool {
    let b = vectorcraft_render::encode::art_bounds(&s.doc().unwrap().doc).unwrap_or_default();
    [b.x0 - want.x0, b.y0 - want.y0, b.x1 - want.x1, b.y1 - want.y1].iter().all(|d| d.abs() < 1e-6)
}

/// A 400 × 300 pt document holding one group: a 40 × 40 pt square at (20, 20) and, hidden, a
/// 170 × 42 pt rectangle at (100, 100). Returns it with the square's visual bounds.
fn group_with_a_hidden_member() -> (Session, Rect) {
    let mut s = session();
    let square = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap()["id"].clone();
    let wide = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 170, "height": 42})).unwrap()["id"].clone();
    s.execute("object.group", &json!({"ids": [square, wide]})).unwrap();
    s.execute("object.hide", &json!({"ids": [wide]})).unwrap();
    assert!(!node(&s, &wide).visible);
    let shown = node(&s, &square).visual_bounds().unwrap();
    (s, shown)
}

/// How many of `n` and the objects in it are hidden.
fn hidden_in(n: &Node) -> usize {
    let mut hidden = 0;
    n.walk(&mut |c| hidden += usize::from(!c.visible));
    hidden
}

#[test]
fn malformed_place_coordinates_are_rejected_instead_of_silently_changed() {
    let mut s = session();
    let png = png(4, 2, [20, 40, 60, 255], None);
    let original = s.doc().unwrap().doc.layers.clone();
    // Previously filter_map dropped the string from a five-element rectangle and
    // treated the remaining four values as a different, valid placement.
    for rect in [json!([0, "ignored", 10, 40, 50]), json!([10, 20, 40, null, 50]), json!([10, 20, 40, 50, 60])] {
        let mut params = file("tiny.png", &png);
        params["rect"] = rect;
        assert!(s.execute("file.place", &params).is_err(), "{params}");
        assert_eq!(s.doc().unwrap().doc.layers, original, "failed Place must not add art");
    }
    // An explicitly supplied invalid position formerly behaved as though no
    // position were supplied and centred the image on the artboard.
    for at in [json!(["not-a-number", 20]), json!([10, null]), json!([10, 20, 30]), json!("invalid")] {
        let mut params = file("tiny.png", &png);
        params["at"] = at;
        assert!(s.execute("file.place", &params).is_err(), "{params}");
        assert_eq!(s.doc().unwrap().doc.layers, original);
    }
    let mut params = file("tiny.png", &png);
    params["rect"] = json!([10, 20, 80, 60]);
    let placed = s.execute("file.place", &params).unwrap();
    assert_eq!(placed["ids"].as_array().unwrap().len(), 1);
    // A null position is no position, as for the other optional params.
    let mut params = file("tiny.png", &png);
    params["at"] = Value::Null;
    assert_eq!(s.execute("file.place", &params).unwrap()["ids"].as_array().unwrap().len(), 1);
}

#[test]
fn a_300_px_png_at_300_ppi_places_as_72_pt_centred_selected_and_undoable() {
    let mut s = session();
    let r = place(&mut s, "photo.png", &png(300, 150, [255, 0, 0, 255], Some(300.0)), json!({}));
    assert_eq!((r["format"].as_str(), r["linked"].as_bool()), (Some("png"), Some(false)), "bytes have no path to link");
    assert!(close(r["width"].as_f64().unwrap(), 72.0) && close(r["height"].as_f64().unwrap(), 36.0), "{r}");
    let id = &r["ids"][0];
    let n = node(&s, id);
    assert_eq!(n.name.as_deref(), Some("photo.png"));
    let b = n.geometric_bounds().unwrap();
    assert!(close(b.center().x, 200.0) && close(b.center().y, 150.0), "centred on the artboard: {b:?}");
    let st = s.doc().unwrap();
    assert_eq!(st.selection.objects, [NodeId(id.as_u64().unwrap())]);
    assert_eq!((st.history.undo.len(), st.history.undo[0].label.as_str()), (1, "Place"));
    // No resolution: 72 ppi, one point per pixel; `at` centres it there.
    let r = place(&mut s, "plain.png", &png(30, 20, [0, 0, 255, 255], None), json!({"at": [50, 60]}));
    let b = node(&s, &r["ids"][0]).geometric_bounds().unwrap();
    assert!(close(b.width(), 30.0) && close(b.center().x, 50.0) && close(b.center().y, 60.0), "{b:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(top_children(&s).is_empty(), "each Place is one undo step");
}

/// `parent` names the layer or group the art goes on top of, whatever is isolated; `replace`,
/// `template` and an id that is no layer or group are refused with the document unchanged.
#[test]
fn parent_places_the_art_on_top_of_the_named_layer_or_group() {
    let mut s = session();
    let square = |s: &mut Session, x: f64| s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    let inner = square(&mut s, 10.0);
    s.execute("select.set", &json!({"ids": [inner]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].clone();
    let other = square(&mut s, 40.0);
    s.execute("select.set", &json!({"ids": [other]})).unwrap();
    let isolated = s.execute("object.group", &json!({})).unwrap()["id"].clone();
    s.execute("object.isolate", &json!({"id": isolated})).unwrap();
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#0000ff"/></svg>"##;
    let layer = json!(s.doc().unwrap().doc.layers[0].id.0);
    for parent in [&group, &layer] {
        let r = place(&mut s, "art.svg", svg, json!({"parent": parent}));
        let kids: Vec<u64> = node(&s, parent).children().unwrap().iter().map(|n| n.id.0).collect();
        assert_eq!(kids.last(), r["ids"][0].as_u64().as_ref(), "{parent}");
    }
    assert_eq!(node(&s, &isolated).children().unwrap().len(), 1);
    let before = s.doc().unwrap().doc.clone();
    for (extra, message) in [
        (json!({"parent": group, "template": true}), "drop parent"),
        (json!({"parent": other}), "is not a layer or group"),
        (json!({"parent": 999_999}), "no layer or group 999999"),
    ] {
        let mut p = file("art.svg", svg);
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let e = s.execute("file.place", &p).unwrap_err().to_string();
        assert!(e.contains(message), "{extra}: {e}");
        assert!(s.doc().unwrap().doc == before, "{extra}: the document changed");
    }
}

#[test]
fn rect_fits_the_art_inside_keeping_its_aspect() {
    let mut s = session();
    let r = place(&mut s, "wide.png", &png(40, 20, [0, 0, 0, 255], None), json!({"rect": [10, 10, 100, 100]}));
    let b = node(&s, &r["ids"][0]).geometric_bounds().unwrap();
    assert!(close(b.width(), 100.0) && close(b.height(), 50.0) && close(b.center().y, 60.0), "{b:?}");
}

#[test]
fn svg_with_a_data_png_renders_and_leaves_the_clipboard_alone() {
    let mut s = session();
    let rect = s.execute("shape.rectangle", &json!({"x": 300, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [rect]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let clipboard = s.clipboard.clone();
    let red = vectorcraft_format::base64_encode(&png(4, 2, [255, 0, 0, 255], None));
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><image width="40" height="20" href="data:image/png;base64,{red}"/><rect width="10" height="10" fill="#0000ff"/></svg>"##
    );
    let r = place(&mut s, "art.svg", svg.as_bytes(), json!({"at": [100, 100]}));
    assert_eq!(r["format"], "svg");
    let g = node(&s, &r["ids"][0]);
    let NodeKind::Group { children, clip: false } = &g.kind else { panic!("one group: {:?}", g.kind) };
    assert_eq!(children.len(), 2);
    assert_eq!(g.name.as_deref(), Some("art.svg"));
    assert_eq!(s.clipboard, clipboard, "Place never touches the clipboard");
    let doc = &s.doc().unwrap().doc;
    assert!(doc.images.len() == 1, "the embedded image joined the document");
    // The group spans 80..120 × 90..110: blue square top left, red image elsewhere.
    let img = vectorcraft_testkit::raster::render_region(doc, Rect::new(80.0, 90.0, 120.0, 110.0), 1.0);
    assert_eq!(img.over_white(30, 15), [255, 0, 0]);
    assert_eq!(img.over_white(4, 4), [0, 0, 255]);
}

#[test]
fn replace_keeps_the_transform_and_the_stacking_place() {
    let mut s = session();
    let first = place(&mut s, "a.png", &png(100, 50, [255, 0, 0, 255], None), json!({"at": [150, 150]}))["ids"][0].clone();
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    s.execute("object.scale", &json!({"sx": 50})).unwrap();
    let centre = node(&s, &first).geometric_bounds().unwrap().center();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    s.execute("select.set", &json!({"ids": [first]})).unwrap();
    assert!(s.execute("file.place", &json!({"replace": true, "at": [0, 0], "name": "b.png", "dataBase64": ""})).is_err());
    let r = place(&mut s, "b.png", &png(20, 20, [0, 255, 0, 255], Some(144.0)), json!({"replace": true}));
    let id = &r["ids"][0];
    assert_eq!(top_children(&s)[0].id.0, id.as_u64().unwrap(), "same place in the stacking order");
    assert_eq!(top_children(&s).len(), 2);
    let c = node(&s, id).geometric_bounds().unwrap().center();
    assert!(close(c.x, centre.x) && close(c.y, centre.y), "{c:?} vs {centre:?}");
    // 144 ppi at the old image's 50%: 288 ppi, rotated as it was.
    let info = s.execute("image.info", &json!({})).unwrap();
    assert!(close(info["ppi"][0].as_f64().unwrap(), 288.0) && close(info["ppi"][1].as_f64().unwrap(), 288.0), "{info}");
    let NodeKind::Image(im) = &node(&s, id).kind else { panic!() };
    let [a, b, ..] = im.xf.as_coeffs();
    assert!(close(b.atan2(a).to_degrees(), -30.0), "{:?}", im.xf);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(top_children(&s)[0].id.0, first.as_u64().unwrap(), "one undo step brings the old image back");
}

/// Recoloring an image keeps the resolution its file declares, so replacing the recolored image
/// with the same file keeps its size, whichever kind of file the recolored image is stored as.
#[test]
fn replacing_a_recolored_image_with_its_file_keeps_its_size() {
    let source = png(60, 30, [200, 40, 90, 255], Some(300.0));
    // An RGB PNG, a CMYK TIFF, a CMYK TIFF recolored from its inks, a gray PNG and a palette PNG.
    let cases = [
        &["edit.colors.invert"][..],
        &["edit.colors.toCMYK"],
        &["edit.colors.toCMYK", "edit.colors.invert"],
        &["edit.colors.toGrayscale"],
        &["edit.colors.toIndexed"],
    ];
    for commands in cases {
        let mut s = session();
        let first = place(&mut s, "a.png", &source, json!({"at": [150, 150]}))["ids"][0].clone();
        s.execute("object.scale", &json!({"sx": 50})).unwrap();
        let before = node(&s, &first).geometric_bounds().unwrap();
        for command in commands {
            assert_eq!(s.execute(command, &json!({})).unwrap()["changed"], 1, "{commands:?}: {command} recolors the image");
        }
        let r = place(&mut s, "a.png", &source, json!({"replace": true}));
        let after = node(&s, &r["ids"][0]).geometric_bounds().unwrap();
        assert!(close(after.width(), before.width()) && close(after.height(), before.height()), "{commands:?}: {after:?}, was {before:?}");
        assert!(close(after.center().x, before.center().x) && close(after.center().y, before.center().y), "{commands:?}: {after:?}");
    }
}

/// `image.info` reads a PNG's colour mode from its header without decoding its pixels: a grayscale
/// PNG whose compressed pixel data is unreadable still says Grayscale. The Control bar asks again
/// after every step of a drag, so a decode there redid a large image's whole decode each step.
#[test]
fn image_color_mode_reads_the_header_without_decoding_the_pixels() {
    let raw: Vec<u8> = (0..64u32 * 64).map(|i| (i * 7 % 251) as u8).collect();
    let gray = craft_image_codecs::Image::from_raw(64, 64, craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, raw).unwrap();
    let mut png = craft_image_codecs::encode(&gray, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    assert_eq!(cmd::place::color_mode(&png), "Grayscale");
    // Each IDAT chunk's data zeroed (an invalid zlib stream) under a correct CRC.
    let mut at = 8;
    let mut idat = 0;
    while at + 12 <= png.len() {
        let len = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
        if &png[at + 4..at + 8] == b"IDAT" {
            png[at + 8..at + 8 + len].fill(0);
            let crc = crc32fast::hash(&png[at + 4..at + 8 + len]);
            png[at + 8 + len..at + 12 + len].copy_from_slice(&crc.to_be_bytes());
            idat += 1;
        }
        at += 12 + len;
    }
    assert!(idat > 0, "the PNG has pixel data");
    assert!(craft_image_codecs::decode(&png).is_err(), "the pixels no longer decode");
    assert_eq!(cmd::place::color_mode(&png), "Grayscale", "the header alone gives the colour mode");
}

/// The colour mode read from a file's header is the one its decoded pixels have, in every format
/// and channel layout the codecs write.
#[test]
fn image_color_mode_from_the_header_matches_the_decoded_pixels() {
    use craft_image_codecs::{ChannelLayout as L, Format as F};
    let decoded = |bytes: &[u8]| match craft_image_codecs::decode(bytes).map(|i| i.layout()) {
        Ok(L::Gray | L::GrayA) => "Grayscale",
        Ok(L::Cmyk | L::CmykA) => "CMYK",
        Ok(_) => "RGB",
        Err(e) => panic!("the written file decodes: {e}"),
    };
    let mut seen = std::collections::BTreeSet::new();
    let mut checked = 0;
    for format in [F::Png, F::Jpeg, F::Tiff, F::Gif, F::Bmp, F::WebP] {
        for layout in [L::Gray, L::GrayA, L::Rgb, L::Rgba, L::Cmyk] {
            let n = 16 * 16 * layout.channels();
            let raw: Vec<u8> = (0..n).map(|i| (i * 13 % 256) as u8).collect();
            let img = craft_image_codecs::Image::from_raw(16, 16, layout, craft_image_codecs::SampleType::U8, raw).unwrap();
            let Ok(bytes) = craft_image_codecs::encode(&img, format, &craft_image_codecs::EncodeOptions::default()) else { continue };
            let want = decoded(&bytes);
            assert_eq!(cmd::place::color_mode(&bytes), want, "{format:?} written from {layout:?}");
            seen.insert(want);
            checked += 1;
        }
    }
    assert!(checked >= 12, "{checked} files written");
    assert_eq!(seen.into_iter().collect::<Vec<_>>(), ["CMYK", "Grayscale", "RGB"]);
}

#[test]
fn replace_needs_exactly_one_selected_object() {
    let mut s = session();
    let r = s
        .execute("file.place", &json!({"replace": true, "name": "b.png", "dataBase64": vectorcraft_format::base64_encode(&png(2, 2, [0; 4], None))}));
    assert!(r.unwrap_err().to_string().contains("select the one object"));
}

/// `p` with the members of `extra` added.
fn with(mut p: Value, extra: Value) -> Value {
    if let (Some(o), Value::Object(e)) = (p.as_object_mut(), extra) {
        o.extend(e);
    }
    p
}

/// A file read apart from the session ([`Session::prepare_place`], then [`cmd::place::PlaceJob::read`]
/// on another thread and [`Session::place_read`]), as File › Place reads one off the UI thread, is
/// placed as `file.place` places it: the same reply, document, selection and undo step, and the
/// same journal entry.
#[test]
fn a_file_read_apart_from_the_session_places_as_file_place_does() {
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    src.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 20, "height": 10})).unwrap();
    let (pdf, native, eps) = (serialize(&mut src, "pdf"), serialize(&mut src, "vectorcraft"), eps_of(&mut src));
    // SVG is serialized as text.
    let svg = src.execute("document.serialize", &json!({"format": "svg"})).unwrap()["text"].as_str().unwrap().as_bytes().to_vec();
    let dxf = serialize(&mut src, "dxf");
    let dir = std::env::temp_dir().join(format!("vc-place-apart-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let saved = |name: &str, bytes: &[u8]| {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        // The two places compared below read the file at different times: with an old file time, the
        // links of both keep the same time.
        crate::tests_links::settle(&p);
        p.to_string_lossy().into_owned()
    };
    let (pdf_path, native_path) = (saved("page.pdf", &pdf), saved("art.vectorcraft", &native));
    let words = crate::tests_textimport::docx(r#"<w:p><w:r><w:t>Placed words</w:t></w:r></w:p>"#, crate::tests_textimport::STYLES);
    let cases = [
        with(file("red.png", &png(30, 20, [255, 0, 0, 255], Some(144.0))), json!({"at": [150, 100]})),
        with(file("notes.txt", b"Two lines\nof text"), json!({"text": {}})),
        file("note.rtf", br"{\rtf1\ansi {\b Bold} words\par}"),
        file("words.docx", &words),
        with(file("art.svg", &svg), json!({"rect": [10, 10, 80, 40]})),
        file("art.eps", &eps),
        file("plan.dxf", &dxf),
        json!({"path": pdf_path}),
        json!({"path": pdf_path, "link": false, "crop": "bounding"}),
        json!({"path": native_path}),
        with(file("page.pdf", &pdf), json!({"template": true})),
        with(file("blue.png", &png(8, 8, [0, 0, 255, 255], None)), json!({"replace": true})),
    ];
    for p in cases {
        let name = p["name"].as_str().or(p["path"].as_str()).map(cmd::fileio::file_name).unwrap_or_default();
        let (mut a, mut b) = (session(), session());
        for s in [&mut a, &mut b] {
            let id = s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 30, "height": 30})).unwrap()["id"].clone();
            s.execute("select.set", &json!({"ids": [id]})).unwrap();
        }
        let at_once = a.execute("file.place", &p).map_err(|e| e.to_string());
        assert!(at_once.is_ok(), "{name}: {at_once:?}");
        let job = b.prepare_place(&p).unwrap();
        assert_eq!(job.name(), name);
        let read = std::thread::spawn(move || job.read()).join().unwrap().unwrap();
        assert_eq!(b.place_read(read).map_err(|e| e.to_string()), at_once, "{name}: the same reply");
        let (sa, sb) = (a.doc().unwrap(), b.doc().unwrap());
        // `file.new` stamps each document with the second it was made in, which can differ by one.
        let undated = |d: &vectorcraft_doc::Document| {
            let mut d = d.clone();
            d.metadata.created = None;
            d
        };
        let mut kept = true;
        undated(&sa.doc).update_links(|link| kept &= link.modified.is_some());
        assert!(kept, "{name}: each link keeps its file's time");
        assert!(undated(&sa.doc) == undated(&sb.doc), "{name}: the same document");
        assert_eq!(sa.selection.objects, sb.selection.objects, "{name}");
        assert_eq!(sa.history.undo.len(), sb.history.undo.len(), "{name}: one undo step");
        assert_eq!(a.journal.last(), b.journal.last(), "{name}");
        assert_eq!(b.journal.last().map(|(id, _)| id.as_str()), Some("file.place"), "{name}: journaled as file.place");
    }
    let _ = std::fs::remove_dir_all(&dir);
    // With no document open, the error the commands give.
    let mut none = Session::new();
    let p = file("red.png", &png(2, 2, [0; 4], None));
    let err = |r: Result<Value>| r.err().map(|e| e.to_string());
    assert_eq!(none.prepare_place(&p).err().map(|e| e.to_string()), err(none.execute("file.place", &p)));
    let q = json!({"files": [p]});
    assert_eq!(none.prepare_place_queue(&q).err().map(|e| e.to_string()), err(none.execute("file.place.queue", &q)));
}

/// Replace swaps the object selected when Place started, even when another one is selected by the
/// time the file has been read, and the journal replays the same; when that object was deleted or
/// changed meanwhile, nothing is placed.
#[test]
fn a_file_read_apart_from_the_session_replaces_what_was_selected_when_place_started() {
    let two = || {
        let mut s = session();
        let first = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
        let other = s.execute("shape.rectangle", &json!({"x": 200, "y": 100, "width": 20, "height": 20})).unwrap()["id"].clone();
        (s, first, other)
    };
    let (mut s, first, other) = two();
    let p = with(file("blue.png", &png(8, 8, [0, 0, 255, 255], None)), json!({"replace": true}));
    s.execute("select.set", &json!({"ids": [first]})).unwrap();
    let read = s.prepare_place(&p).unwrap().read().unwrap();
    s.execute("select.set", &json!({"ids": [other]})).unwrap();
    let r = s.place_read(read).unwrap();
    let st = s.doc().unwrap();
    assert!(st.doc.node(NodeId(first.as_u64().unwrap())).is_none(), "the object selected when Place started is replaced");
    assert!(st.doc.node(NodeId(other.as_u64().unwrap())).is_some());
    assert_eq!(st.selection.objects, [NodeId(r["ids"][0].as_u64().unwrap())]);
    // The journal's last two entries, run where the other object is selected, replace the same one.
    let last: Vec<_> = s.journal.iter().rev().take(2).rev().cloned().collect();
    assert_eq!(last.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["select.set", "file.place"]);
    let (mut replay, _, _) = two();
    replay.execute("select.set", &json!({"ids": [other]})).unwrap();
    for (id, p) in &last {
        replay.execute(id, p).unwrap();
    }
    let undated = |s: &Session| {
        let mut d = (*s.doc().unwrap().doc).clone();
        d.metadata.created = None;
        d
    };
    assert!(undated(&replay) == undated(&s), "the replay replaces the same object");
    // The object to replace is deleted before the file has been read.
    let read = s.prepare_place(&p).unwrap().read().unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let (doc, undo, journal) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len(), s.journal.len());
    let err = s.place_read(read).unwrap_err();
    assert!(err.to_string().contains("the object to replace was changed or deleted"), "{err}");
    let st = s.doc().unwrap();
    assert!(*st.doc == *doc && st.history.undo.len() == undo && s.journal.len() == journal, "nothing placed or journaled");
    // The object to replace is moved, or an undo removes it and the next object made takes its id,
    // before the file has been read.
    for undone in [false, true] {
        let mut s = session();
        let id = s.execute("shape.rectangle", &json!({"x": 300, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
        let read = s.prepare_place(&p).unwrap().read().unwrap();
        if undone {
            s.execute("edit.undo", &json!({})).unwrap();
            let next = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 10, "height": 10})).unwrap()["id"].clone();
            assert_eq!(next, id, "the next object takes the id");
        } else {
            s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        }
        let (doc, undo, journal) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len(), s.journal.len());
        let err = s.place_read(read).unwrap_err();
        assert!(err.to_string().contains("the object to replace was changed or deleted"), "undone {undone}: {err}");
        let st = s.doc().unwrap();
        assert!(*st.doc == *doc && st.history.undo.len() == undo && s.journal.len() == journal, "undone {undone}: nothing placed or journaled");
    }
}

/// Opens the art of a new symbol for editing → the layer that shows it.
fn symbol_layer(s: &mut Session) -> Value {
    s.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap();
    let instance = s.execute("symbol.new", &json!({"name": "Box"})).unwrap()["id"].clone();
    s.execute("symbol.edit", &json!({"id": instance})).unwrap()["layer"].clone()
}

/// A blue image read for `parent`.
fn read_for(s: &mut Session, parent: &Value) -> crate::cmd::place::PlaceRead {
    let p = with(file("blue.png", &png(8, 8, [0, 0, 255, 255], None)), json!({"parent": parent}));
    s.prepare_place(&p).unwrap().read().unwrap()
}

/// A file read apart from the session for a `parent` goes into that group, or into the layer of the
/// symbol being edited, after an ordinary drag: its second preview takes back what the first one
/// drew, and the parent stays. So does a group that only a preview had made when the file was read,
/// once that preview is kept.
#[test]
fn a_file_read_for_a_parent_goes_into_it_after_a_drag() {
    for made_by in ["a step", "a preview", "symbol editing"] {
        let mut s = session();
        let parent = match made_by {
            "a step" => s.execute("object.newGroup", &json!({})).unwrap()["id"].clone(),
            "a preview" => {
                s.begin_interaction("Group").unwrap();
                s.preview("object.newGroup", &json!({})).unwrap()["id"].clone()
            }
            _ => symbol_layer(&mut s),
        };
        let read = read_for(&mut s, &parent);
        if made_by == "a preview" {
            s.commit_interaction().unwrap();
        }
        let rollbacks = s.doc().unwrap().rollbacks;
        s.begin_interaction("Rectangle").unwrap();
        for width in [10, 20] {
            s.preview("shape.rectangle", &json!({"x": 50, "y": 50, "width": width, "height": 10})).unwrap();
        }
        s.commit_interaction().unwrap();
        assert!(s.doc().unwrap().rollbacks > rollbacks, "{made_by}");
        let placed = s.place_read(read).unwrap()["ids"][0].clone();
        assert_eq!(node(&s, &parent).children().unwrap().last().map(|n| json!(n.id.0)), Some(placed), "{made_by}");
    }
}

/// An undo, a canceled or replaced preview and symbol editing left with no change take back the group
/// or layer they made: a file read for it goes nowhere, even when a new group has its id.
#[test]
fn a_file_read_for_a_parent_that_was_taken_back_is_not_placed() {
    for made_by in ["a step", "a preview", "a replaced preview", "symbol editing"] {
        let mut s = session();
        let parent = match made_by {
            "a step" => s.execute("object.newGroup", &json!({})).unwrap()["id"].clone(),
            "a preview" | "a replaced preview" => {
                s.begin_interaction("Group").unwrap();
                s.preview("object.newGroup", &json!({})).unwrap()["id"].clone()
            }
            _ => symbol_layer(&mut s),
        };
        let read = read_for(&mut s, &parent);
        match made_by {
            "a step" => drop(s.execute("edit.undo", &json!({})).unwrap()),
            "a preview" => s.cancel_interaction().unwrap(),
            "a replaced preview" => {}
            _ => drop(s.execute("symbol.exitEditing", &json!({})).unwrap()),
        }
        let next = if made_by == "a replaced preview" {
            let group = s.preview("object.newGroup", &json!({})).unwrap()["id"].clone();
            s.commit_interaction().unwrap();
            group
        } else {
            s.execute("object.newGroup", &json!({})).unwrap()["id"].clone()
        };
        assert_eq!(next, parent, "{made_by}: the next group takes the id");
        let before = snapshot(&s);
        let err = s.place_read(read).unwrap_err();
        assert!(err.to_string().contains("the id may name another layer or group"), "{made_by}: {err}");
        assert!(snapshot(&s) == before, "{made_by}: nothing placed, selected or journaled");
    }
}

/// A command that keeps the preview that made the group and then panics brings the preview back. When
/// the next preview fails and the interaction ends with nothing to keep, the group is gone: a file
/// read for it goes nowhere, even when a new group has its id.
#[test]
fn a_file_read_for_a_parent_whose_kept_preview_was_rolled_back_is_not_placed() {
    let mut s = session();
    s.begin_interaction("Group").unwrap();
    let parent = s.preview("object.newGroup", &json!({})).unwrap()["id"].clone();
    let read = read_for(&mut s, &parent);
    let r = s.run_guarded("test.panic", |s| {
        s.commit_interaction()?;
        s.run_nested(|_| panic!("boom"))
    });
    assert!(matches!(r, Err(crate::EngineError::Internal { .. })), "the panic is returned as an internal error");
    assert!(s.in_interaction(), "the preview is back");
    assert!(s.preview("unknown.command", &json!({})).is_err(), "an unknown preview command returns an error");
    s.commit_interaction().unwrap();
    assert_eq!(s.execute("object.newGroup", &json!({})).unwrap()["id"], parent, "the next group takes the id");
    let before = snapshot(&s);
    let err = s.place_read(read).unwrap_err();
    assert!(err.to_string().contains("the id may name another layer or group"), "{err}");
    assert!(snapshot(&s) == before, "nothing placed, selected or journaled");
}

/// A command that draws and then panics puts the preview that made the group back as it was: a file read
/// for the group goes into it once the preview is kept, and nowhere when another preview replaced it.
#[test]
fn a_file_read_for_a_previewed_parent_goes_into_it_after_a_command_panicked() {
    for replaced in [false, true] {
        let mut s = session();
        s.begin_interaction("Group").unwrap();
        let parent = s.preview("object.newGroup", &json!({})).unwrap()["id"].clone();
        let read = read_for(&mut s, &parent);
        let (rollbacks, shown) = (s.doc().unwrap().rollbacks, s.doc().unwrap().doc.clone());
        let r = s.run_guarded("test.panic", |s| {
            s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 10, "height": 10}))?;
            panic!("boom")
        });
        assert!(matches!(r, Err(crate::EngineError::Internal { .. })), "the panic is returned as an internal error");
        let st = s.doc().unwrap();
        assert_eq!(st.rollbacks, rollbacks + 1, "the rectangle was taken back");
        assert!(Arc::ptr_eq(&st.doc, &shown), "the same preview is on show again");
        if replaced {
            assert_eq!(s.preview("object.newGroup", &json!({})).unwrap()["id"], parent, "the next preview's group takes the id");
        }
        s.commit_interaction().unwrap();
        if replaced {
            let before = snapshot(&s);
            let err = s.place_read(read).unwrap_err();
            assert!(err.to_string().contains("the id may name another layer or group"), "{err}");
            assert!(snapshot(&s) == before, "nothing placed, selected or journaled");
        } else {
            let placed = s.place_read(read).unwrap()["ids"][0].clone();
            assert_eq!(node(&s, &parent).children().unwrap().last().map(|n| json!(n.id.0)), Some(placed));
        }
    }
}

/// A command from outside a tool's drag that puts the drag's preview back, keeps it and then panics takes
/// the group the preview made away again: a file read for it goes nowhere, even when a new group has its id.
#[test]
fn a_file_read_for_a_parent_whose_set_aside_preview_was_kept_and_rolled_back_is_not_placed() {
    let mut s = session();
    s.begin_interaction("Group").unwrap();
    s.active_mut().unwrap().interaction.as_mut().unwrap().tool = true;
    let parent = s.preview("object.newGroup", &json!({})).unwrap()["id"].clone();
    let read = read_for(&mut s, &parent);
    let r = s.outside_interaction("test.panic", &json!({}), |s| {
        s.run_guarded("test.panic", |s| {
            s.put_back_interaction();
            s.commit_interaction()?;
            s.run_nested(|_| panic!("boom"))
        })
    });
    assert!(matches!(r, Err(crate::EngineError::Internal { .. })), "the panic is returned as an internal error");
    assert!(!s.in_interaction(), "the command kept the preview before it panicked");
    assert_eq!(s.execute("object.newGroup", &json!({})).unwrap()["id"], parent, "the next group takes the id");
    let before = snapshot(&s);
    let err = s.place_read(read).unwrap_err();
    assert!(err.to_string().contains("the id may name another layer or group"), "{err}");
    assert!(snapshot(&s) == before, "nothing placed, selected or journaled");
}

/// An undo group's one step can enter symbol editing and make a group outside the symbol's layer.
/// Leaving symbol editing with no change takes that step back: a file read for the group goes nowhere,
/// even when a new group has its id.
#[test]
fn a_file_read_for_a_parent_made_in_the_step_that_entered_symbol_editing_is_not_placed_after_leaving() {
    for previewed in [false, true] {
        let mut s = session();
        s.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap();
        let instance = s.execute("symbol.new", &json!({"name": "Box"})).unwrap()["id"].clone();
        let outside = json!({"parent": s.doc().unwrap().doc.default_layer().unwrap().0});
        s.execute("edit.undoGroup.begin", &json!({})).unwrap();
        s.execute("symbol.edit", &json!({"id": instance})).unwrap();
        let parent = if previewed {
            s.begin_interaction("Group").unwrap();
            s.preview("object.newGroup", &outside).unwrap()["id"].clone()
        } else {
            s.execute("object.newGroup", &outside).unwrap()["id"].clone()
        };
        let read = read_for(&mut s, &parent);
        if previewed {
            s.commit_interaction().unwrap();
        }
        s.execute("symbol.exitEditing", &json!({})).unwrap();
        s.execute("edit.undoGroup.end", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.node(NodeId(parent.as_u64().unwrap())).is_none(), "previewed {previewed}: the group is gone");
        let taken = (0..10).any(|_| s.execute("object.newGroup", &json!({})).unwrap()["id"] == parent);
        assert!(taken, "previewed {previewed}: a new group takes the id");
        let before = snapshot(&s);
        let err = s.place_read(read).unwrap_err();
        assert!(err.to_string().contains("the id may name another layer or group"), "previewed {previewed}: {err}");
        assert!(snapshot(&s) == before, "previewed {previewed}: nothing placed, selected or journaled");
    }
}

/// A group made in a step of its own while a symbol is edited, in another layer, stays when symbol
/// editing ends, and when it is entered again and left with no change: a file read for it goes into it.
#[test]
fn a_file_read_for_a_parent_goes_into_it_after_a_later_symbol_editing_is_left() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap();
    let instance = s.execute("symbol.new", &json!({"name": "Box"})).unwrap()["id"].clone();
    let outside = json!({"parent": s.doc().unwrap().doc.default_layer().unwrap().0});
    s.execute("symbol.edit", &json!({"id": instance})).unwrap();
    let parent = s.execute("object.newGroup", &outside).unwrap()["id"].clone();
    let read = read_for(&mut s, &parent);
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    let taken_back = s.doc().unwrap().symbol_entries_taken_back.len();
    s.execute("symbol.edit", &json!({"id": instance})).unwrap();
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().symbol_entries_taken_back.len(), taken_back + 1, "the second entry is taken back");
    let placed = s.place_read(read).unwrap()["ids"][0].clone();
    assert_eq!(node(&s, &parent).children().unwrap().last().map(|n| json!(n.id.0)), Some(placed));
}

/// A file can hold a group whose id is past every id that new nodes get. Entering symbol editing and
/// leaving it with no change frees only the ids that entering took: a file read for that group goes
/// into it.
#[test]
fn a_file_read_for_a_parent_with_an_id_past_the_new_ones_goes_into_it_after_symbol_editing_is_left() {
    let mut s = session();
    let st = s.active_mut().unwrap();
    let layer = st.doc.default_layer();
    let past = NodeId((1 << 62) + 1);
    let group = Node::new(past, NodeKind::Group { children: vec![], clip: false });
    Arc::make_mut(&mut st.doc).insert(layer, usize::MAX, group).unwrap();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap();
    let instance = s.execute("symbol.new", &json!({"name": "Box"})).unwrap()["id"].clone();
    let parent = json!(past.0);
    let read = read_for(&mut s, &parent);
    assert!(s.doc().unwrap().doc.peek_next_id() < past.0, "new nodes get lower ids");
    let taken_back = s.doc().unwrap().symbol_entries_taken_back.len();
    s.execute("symbol.edit", &json!({"id": instance})).unwrap();
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().symbol_entries_taken_back.len(), taken_back + 1, "the entry is taken back");
    let placed = s.place_read(read).unwrap()["ids"][0].clone();
    assert_eq!(node(&s, &parent).children().unwrap().last().map(|n| json!(n.id.0)), Some(placed));
}

/// A command from outside a tool's drag that changes nothing sets the drag's preview aside and puts it
/// back as it was, before and after a file is read for the group the preview made: the file goes into
/// the group once the preview is kept, and nowhere when another preview replaced it.
#[test]
fn a_file_read_for_a_previewed_parent_goes_into_it_after_the_preview_was_set_aside() {
    for replaced in [false, true] {
        let mut s = session();
        s.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap();
        s.begin_interaction("Group").unwrap();
        s.active_mut().unwrap().interaction.as_mut().unwrap().tool = true;
        let parent = s.preview("object.newGroup", &json!({})).unwrap()["id"].clone();
        let set_aside = |s: &mut Session| {
            let (rollbacks, shown) = (s.doc().unwrap().rollbacks, s.doc().unwrap().doc.clone());
            s.execute("css.export", &json!({"scope": "all", "unnamed": true})).unwrap();
            let st = s.doc().unwrap();
            assert_eq!(st.rollbacks, rollbacks + 1, "the export set the preview aside");
            assert!(Arc::ptr_eq(&st.doc, &shown), "the same preview is on show again");
        };
        set_aside(&mut s);
        let read = read_for(&mut s, &parent);
        set_aside(&mut s);
        if replaced {
            assert_eq!(s.preview("object.newGroup", &json!({})).unwrap()["id"], parent, "the next preview's group takes the id");
        }
        s.commit_interaction().unwrap();
        if replaced {
            let before = snapshot(&s);
            let err = s.place_read(read).unwrap_err();
            assert!(err.to_string().contains("the id may name another layer or group"), "{err}");
            assert!(snapshot(&s) == before, "nothing placed, selected or journaled");
        } else {
            let placed = s.place_read(read).unwrap()["ids"][0].clone();
            assert_eq!(node(&s, &parent).children().unwrap().last().map(|n| json!(n.id.0)), Some(placed));
        }
    }
}

/// Every open document with its art, selection and undo steps, and the journal, tool and tool
/// options: what a refused hand-off leaves as it was.
type Snapshot = (Vec<(u64, Arc<vectorcraft_doc::Document>, Vec<NodeId>, usize)>, usize, &'static str, Value);

fn snapshot(s: &Session) -> Snapshot {
    let docs = s.documents().iter().map(|d| (d.uid, d.doc.clone(), d.selection.objects.clone(), d.history.undo.len())).collect();
    (docs, s.journal.len(), s.tool_id(), s.tool_options())
}

/// A file read apart from the session is placed only in the document Place started in: with
/// another document active, Replace included when that document holds the same object under the
/// same id, or after the document closed, nothing changes in any document; with the document
/// active again, the file is placed in it.
#[test]
fn a_file_read_apart_from_the_session_is_placed_only_in_the_document_it_was_read_for() {
    let blue = file("blue.png", &png(8, 8, [0, 0, 255, 255], None));
    let not_active = "the document it was prepared for is no longer active";
    for replace in [false, true] {
        let p = with(blue.clone(), json!({"replace": replace}));
        let mut s = session();
        let square = json!({"x": 10, "y": 10, "width": 20, "height": 20});
        let a = s.execute("shape.rectangle", &square).unwrap()["id"].clone();
        let read = s.prepare_place(&p).unwrap().read().unwrap();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let b = s.execute("shape.rectangle", &square).unwrap()["id"].clone();
        assert_eq!(a, b, "the other document holds an object with the same id");
        assert!(node(&s, &b) == s.documents()[0].doc.node(NodeId(a.as_u64().unwrap())).unwrap().clone(), "and the same content");
        let before = snapshot(&s);
        let err = s.place_read(read).unwrap_err();
        assert!(err.to_string().contains(not_active), "replace {replace}: {err}");
        assert!(snapshot(&s) == before, "replace {replace}: nothing placed, selected or journaled in either document");
        // Active again, the document Place started in takes the file.
        let read = {
            s.execute("document.activate", &json!({"index": 0})).unwrap();
            s.prepare_place(&p).unwrap().read().unwrap()
        };
        s.execute("document.activate", &json!({"index": 1})).unwrap();
        s.execute("document.activate", &json!({"index": 0})).unwrap();
        let r = s.place_read(read).unwrap();
        assert_eq!(s.active_index(), Some(0));
        assert!(s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).is_some(), "replace {replace}: placed in the first document");
        let others = s.documents()[1].doc.layers.last().unwrap().children().unwrap().len();
        assert_eq!(others, 1, "replace {replace}: the other document keeps its one object");
    }
    // The document Place started in closed: refused in the document left open, and with none left.
    let mut s = session();
    let read = s.prepare_place(&blue).unwrap().read().unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("file.close", &json!({"index": 0})).unwrap();
    let before = snapshot(&s);
    assert!(s.place_read(read).unwrap_err().to_string().contains(not_active));
    assert!(snapshot(&s) == before, "nothing placed in the document left open");
    let read = s.prepare_place(&blue).unwrap().read().unwrap();
    s.execute("file.close", &json!({})).unwrap();
    let journal = s.journal.len();
    assert!(s.place_read(read).is_err() && s.journal.len() == journal, "no document left: refused");
}

/// Files read for the place cursor apart from the session load it only in the document they were
/// read for: with another document active, or after that document closed, its tool and queue stay
/// as they were; with the document active again, the cursor is loaded.
#[test]
fn files_read_for_the_place_cursor_apart_from_the_session_load_it_only_in_their_document() {
    let p = json!({"files": [file("a.png", &png(40, 20, [9, 9, 9, 255], None))], "link": false});
    let not_active = "the document it was prepared for is no longer active";
    let mut s = session();
    let read = s.prepare_place_queue(&p).unwrap().read().unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let before = snapshot(&s);
    assert!(s.place_queue_read(read).unwrap_err().to_string().contains(not_active));
    assert!(snapshot(&s) == before && s.tool_id() == "selection", "the other document's tool and queue stay");
    let read = {
        s.execute("document.activate", &json!({"index": 0})).unwrap();
        s.prepare_place_queue(&p).unwrap().read().unwrap()
    };
    s.execute("document.activate", &json!({"index": 1})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    assert_eq!(s.place_queue_read(read).unwrap()["count"], 1);
    assert_eq!(s.tool_id(), "place");
    // The document they were read for closed.
    let mut s = session();
    let read = s.prepare_place_queue(&p).unwrap().read().unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("file.close", &json!({"index": 0})).unwrap();
    let before = snapshot(&s);
    assert!(s.place_queue_read(read).unwrap_err().to_string().contains(not_active));
    assert!(snapshot(&s) == before, "the document left open keeps its tool");
}

#[test]
fn a_queue_read_for_an_old_canvas_limit_must_be_prepared_again() {
    let p = json!({"files": [file("a.png", &png(40, 20, [9, 9, 9, 255], None))], "link": false});
    let mut s = session();
    let read = s.prepare_place_queue(&p).unwrap().read().unwrap();
    s.execute("document.setup", &json!({"canvas": "infinite"})).unwrap();
    let before = snapshot(&s);
    assert!(s.place_queue_read(read).unwrap_err().to_string().contains("destination canvas changed"));
    assert!(snapshot(&s) == before && s.tool_id() == "selection");
    let read = s.prepare_place_queue(&p).unwrap().read().unwrap();
    assert_eq!(s.place_queue_read(read).unwrap()["count"], 1);
}

/// A linked image keeps the preview its file was read with ([`cmd::place::PlaceJob::read`] makes
/// it), so placing the read file does not decode the image again; an embedded image has none.
#[test]
fn a_linked_image_keeps_the_preview_made_when_its_file_was_read() {
    let blob = vectorcraft_doc::ImageBlob::new("image/png", png(600, 300, [9, 9, 9, 255], None)).with_proxy();
    let made = blob.proxy.clone().unwrap();
    let mut d = vectorcraft_doc::Document::new(100.0, 100.0);
    cmd::links::store_image(&mut d, "linked", blob.clone(), true);
    assert!(d.images["linked"].proxy.as_ref().is_some_and(|p| Arc::ptr_eq(p, &made)), "the preview it was read with");
    cmd::links::store_image(&mut d, "embedded", blob, false);
    assert!(d.images["embedded"].proxy.is_none());
}

/// Keeping an image's pixels decodes nothing: a linked image read without a preview keeps none,
/// and pixels already in the document take the preview the file was read with.
#[test]
fn keeping_an_image_decodes_nothing() {
    let bytes = png(600, 300, [9, 9, 9, 255], None);
    let mut d = vectorcraft_doc::Document::new(100.0, 100.0);
    cmd::links::store_image(&mut d, "k", vectorcraft_doc::ImageBlob::new("image/png", bytes.clone()), true);
    assert!(d.images["k"].proxy.is_none(), "no preview is made here");
    let read = vectorcraft_doc::ImageBlob::new("image/png", bytes).with_proxy();
    let made = read.proxy.clone().unwrap();
    cmd::links::store_image(&mut d, "k", read, true);
    assert!(d.images["k"].proxy.as_ref().is_some_and(|p| Arc::ptr_eq(p, &made)), "the preview it was read with");
}

/// `w`×`h` pixels of noise, which compress little, encoded as `format`.
fn noise(w: u32, h: u32, format: craft_image_codecs::Format) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        let v = x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503).rotate_left(13);
        image::Rgb([v as u8, (v >> 8) as u8, (v >> 16) as u8])
    });
    let mut out = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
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
        craft_image_codecs::encode(&__cimg, format, &craft_image_codecs::EncodeOptions::default()).map(|__b| out.extend_from_slice(&__b))
    }
    .unwrap();
    out
}

/// A PNG cut to half its length, as a download or a sync still running leaves it, has a header
/// but not all its pixels: placing it, embedded or linked, is an error and places nothing. A JPEG
/// cut short still decodes, with its missing rows empty, and is placed.
#[test]
fn an_image_whose_pixels_cant_be_read_is_not_placed() {
    let mut cut = noise(600, 300, craft_image_codecs::Format::Png);
    cut.truncate(cut.len() / 2);
    let mut s = session();
    let info = s.execute("file.place.info", &file("cut.png", &cut)).unwrap();
    assert_eq!((info["pixelWidth"].as_u64(), info["pixelHeight"].as_u64()), (Some(600), Some(300)), "its header reads");
    let dir = crate::tests_links::Folder::new("cut-png");
    let path = dir.file("cut.png");
    crate::tests_links::write(&path, &cut);
    for p in [file("cut.png", &cut), json!({"path": path}), json!({"path": path, "link": false})] {
        let (undo, journal) = (s.doc().unwrap().history.undo.len(), s.journal.len());
        let e = s.execute("file.place", &p).unwrap_err();
        assert_eq!(e.to_string(), "the image's pixels can't be read", "{p}");
        assert!(s.prepare_place(&p).unwrap().read().is_err(), "{p}: read apart from the session");
        assert!(top_children(&s).is_empty(), "{p}: nothing placed");
        assert_eq!((s.doc().unwrap().history.undo.len(), s.journal.len()), (undo, journal), "{p}");
    }
    let mut jpeg = noise(600, 300, craft_image_codecs::Format::Jpeg);
    jpeg.truncate(jpeg.len() / 2);
    let r = place(&mut s, "cut.jpg", &jpeg, json!({}));
    assert_eq!(r["format"], "jpg");
    assert_eq!(top_children(&s).len(), 1);
}

/// Type and a DXF drawing fitted to the artboard, read apart from the session while the artboard
/// under `at` changes size, are placed against the artboard as it is when they are placed: as
/// `file.place` places them after the change, which is what a replay of the journal does.
#[test]
fn a_file_read_apart_from_the_session_is_placed_against_the_artboard_as_it_is_then() {
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    src.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 20, "height": 10})).unwrap();
    let dxf = serialize(&mut src, "dxf");
    let text = with(file("notes.txt", b"Words to place"), json!({"text": {}, "at": [100, 150]}));
    for p in [text, with(file("plan.dxf", &dxf), json!({"dxf": {"fit": true}, "at": [100, 150]}))] {
        let (mut a, mut b) = (session(), session());
        let read = b.prepare_place(&p).unwrap().read().unwrap();
        for s in [&mut a, &mut b] {
            s.execute("artboard.setProps", &json!({"index": 0, "width": 200})).unwrap();
        }
        let at_once = a.execute("file.place", &p).unwrap();
        assert_eq!(b.place_read(read).unwrap(), at_once, "{}", at_once["name"]);
        let undated = |s: &Session| {
            let mut d = (*s.doc().unwrap().doc).clone();
            d.metadata.created = None;
            d
        };
        assert!(undated(&a) == undated(&b), "{}", at_once["name"]);
        if at_once["format"] == "txt" {
            // The 200 × 300 pt artboard less a 36 pt margin on each side.
            assert!(close(at_once["width"].as_f64().unwrap(), 128.0) && close(at_once["height"].as_f64().unwrap(), 228.0), "{at_once}");
        }
    }
}

#[test]
fn template_puts_the_art_on_a_locked_template_layer_below_the_current_one() {
    let mut s = session();
    s.execute("layer.new", &json!({})).unwrap();
    let current = s.doc().unwrap().current_layer().unwrap();
    let r = place(&mut s, "sketch.png", &png(10, 10, [0, 0, 0, 255], None), json!({"template": true}));
    let st = s.doc().unwrap();
    let layers = &st.doc.layers;
    assert_eq!(layers.len(), 3);
    let t = layers.iter().position(|l| l.name.as_deref() == Some("Template sketch.png")).unwrap();
    assert_eq!(layers[t + 1].id, current, "right below the current layer");
    assert!(layers[t].locked && matches!(layers[t].kind, NodeKind::Layer { template: true, .. }));
    assert_eq!(st.doc.layer_of(NodeId(r["ids"][0].as_u64().unwrap())), Some(layers[t].id));
    assert!(st.selection.is_empty(), "locked template art isn't selected");
    assert_eq!(st.history.undo.len(), 2, "layer.new, then Place as one step");
}

#[test]
fn pdf_pages_and_native_artboards_place_as_clipped_groups() {
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 100, "height": 50, "artboards": 2})).unwrap();
    src.execute("artboard.setProps", &json!({"index": 1, "width": 40})).unwrap();
    let b1 = src.doc().unwrap().doc.artboards[1].rect;
    src.execute("shape.rectangle", &json!({"x": b1.x0 + 5.0, "y": 5, "width": 20, "height": 10})).unwrap();
    let pdf = serialize(&mut src, "pdf");
    let native = serialize(&mut src, "vectorcraft");
    let mut s = session();
    for (name, bytes) in [("two.pdf", &pdf), ("two.vectorcraft", &native)] {
        let r = place(&mut s, name, bytes, json!({"page": 2}));
        assert!(close(r["width"].as_f64().unwrap(), 40.0) && close(r["height"].as_f64().unwrap(), 50.0), "{name}: {r}");
        let g = node(&s, &r["ids"][0]);
        assert!(matches!(g.kind, NodeKind::Group { clip: true, .. }), "{name}: clipped to the page");
        let r = place(&mut s, name, bytes, json!({"page": 2, "crop": "bounding"}));
        assert!((r["width"].as_f64().unwrap() - 20.0).abs() < 1.5, "{name}: the art's bounds: {r}");
        let err = s.execute("file.place", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes), "page": 3})).unwrap_err();
        assert!(err.to_string().contains("has 2"), "{name}: {err}");
    }
}

/// Place and Set Bounds use the layout of native point type, including its alignment.
#[test]
fn bounding_native_placement_measures_aligned_point_type() {
    for (justify, x) in [("center", 190), ("right", 275)] {
        let mut src = session();
        let square = src.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 180, "height": 180})).unwrap()["id"].clone();
        src.execute("paint.setStroke", &json!({"id": square, "none": true})).unwrap();
        src.execute("text.create", &json!({"text": "Sample test", "x": x, "y": 150, "size": 18, "justify": justify})).unwrap();
        let shown = vectorcraft_render::encode::art_bounds(&src.doc().unwrap().doc).unwrap();
        let width = node(&src, &square).geometric_bounds().unwrap().width();
        assert!(close(shown.width(), width), "the {justify}-aligned text starts inside the square");
        let native = serialize(&mut src, "vectorcraft");

        let mut placed = session();
        let r = place(&mut placed, "aligned.vectorcraft", &native, json!({"crop": "bounding", "link": false}));
        assert!(close(r["width"].as_f64().unwrap(), width), "{justify}: {r}");
        placed.execute("object.setBounds", &json!({"width": width, "proportional": true})).unwrap();
        let after = vectorcraft_render::encode::art_bounds(&placed.doc().unwrap().doc).unwrap();
        assert!(close(after.width(), shown.width()), "{justify}: {shown:?} became {after:?}");
    }
}

/// With crop "bounding", the art's box is the box of what shows, as an export measures it: a hidden
/// member of a group does not count, and is still placed, hidden.
#[test]
fn bounding_box_placement_measures_only_the_art_that_shows() {
    let (mut src, shown) = group_with_a_hidden_member();
    let eps = eps_of(&mut src);
    let native = serialize(&mut src, "vectorcraft");
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300"><g><rect x="20" y="20" width="40" height="40"/><rect x="100" y="100" width="170" height="42" style="display:none"/></g></svg>"#;
    // The sample's group `Pair` has a hidden member 42 pt tall; what shows is 170 × 40 pt.
    let sample = vectorcraft_testkit::ai::eps(&vectorcraft_testkit::ai::sample_data(), vectorcraft_testkit::ai::page_ps());
    let cases: [(&str, &[u8], (f64, f64)); 4] = [
        ("pair.eps", &eps, (shown.width(), shown.height())),
        ("pair.vectorcraft", &native, (shown.width(), shown.height())),
        ("pair.svg", svg, (40.0, 40.0)),
        ("art.eps", &sample, (170.0, 40.0)),
    ];
    for (name, bytes, (w, h)) in cases {
        let mut s = session();
        let (iw, ih) = info_size(&mut s, name, bytes, json!({"crop": "bounding"}));
        assert!(close(iw, w) && close(ih, h), "{name}: {iw} × {ih}, not {w} × {h}");
        // `rect` fits what shows, centered.
        let r = place(&mut s, name, bytes, json!({"crop": "bounding", "rect": [100, 100, 80, 80]}));
        let k = (80.0 / w).min(80.0 / h);
        let want = Rect::from_center_size((140.0, 140.0), (w * k, h * k));
        assert!(drawn_at(&s, want), "{name}: not {want:?}");
        assert_eq!(hidden_in(&node(&s, &r["ids"][0])), 1, "{name}: the hidden member is placed, hidden");
    }
}

/// A clip frame around hidden SVG artwork adds no size. An explicit viewBox crop still defines the
/// frame of the placed art.
#[test]
fn svg_placement_ignores_a_clip_around_hidden_art() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300" viewBox="0 0 400 300">
        <defs>
            <clipPath id="window"><rect x="225" y="155" width="100" height="80"/></clipPath>
            <clipPath id="inner"><rect x="230" y="160" width="60" height="50"/></clipPath>
        </defs>
        <rect x="10" y="10" width="10" height="20"/>
        <g clip-path="url(#window)">
            <g clip-path="url(#inner)"><rect x="240" y="170" width="30" height="40" style="display:none"/></g>
        </g>
    </svg>"#;
    let mut zipped = flate2::write::GzEncoder::new(vec![], flate2::Compression::default());
    std::io::Write::write_all(&mut zipped, svg).unwrap();
    let zipped = zipped.finish().unwrap();
    for (name, bytes) in [("empty-clip.svg", svg.as_slice()), ("empty-clip.svgz", zipped.as_slice())] {
        let mut s = session();
        let natural = place(&mut s, name, bytes, json!({}));
        assert_eq!((natural["width"].as_f64(), natural["height"].as_f64()), (Some(10.0), Some(20.0)), "{name}: {natural}");
        assert_eq!(info_size(&mut s, name, bytes, json!({})), (10.0, 20.0));
        assert_eq!(hidden_in(&node(&s, &natural["ids"][0])), 1, "{name}: editing can still reach the hidden rectangle");
        let fitted = place(&mut s, name, bytes, json!({"crop": "bounding", "rect": [100, 100, 80, 80]}));
        assert_eq!((fitted["width"].as_f64(), fitted["height"].as_f64()), (Some(40.0), Some(80.0)), "{name}: {fitted}");
        let cropped = place(&mut s, name, bytes, json!({"crop": "crop"}));
        assert_eq!((cropped["width"].as_f64(), cropped["height"].as_f64()), (Some(400.0), Some(300.0)), "{name}: {cropped}");
    }
    let shown = std::str::from_utf8(svg).unwrap().replace("display:none", "display:inline");
    let live_clip = place(&mut session(), "visible-clip.svg", shown.as_bytes(), json!({}));
    assert_eq!((live_clip["width"].as_f64(), live_clip["height"].as_f64()), (Some(315.0), Some(225.0)), "{live_clip}");
}

/// With crop "bounding", an effect's reach counts in the art's box, as in an export of the art.
#[test]
fn bounding_box_placement_counts_a_drop_shadow() {
    let mut src = session();
    let id = src.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap()["id"].clone();
    let square = node(&src, &id).visual_bounds().unwrap();
    src.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [id], "params": {"x": 8, "y": 0, "blur": 0}})).unwrap();
    let export = vectorcraft_render::encode::art_bounds(&src.doc().unwrap().doc).unwrap();
    assert!(export.width() > square.width() + 7.0, "{export:?}");
    let eps = eps_of(&mut src);
    let native = serialize(&mut src, "vectorcraft");
    let cases: [(&str, &[u8]); 2] = [("shadow.eps", &eps), ("shadow.vectorcraft", &native)];
    for (name, bytes) in cases {
        let mut s = session();
        let (w, h) = info_size(&mut s, name, bytes, json!({"crop": "bounding"}));
        assert!(close(w, export.width()) && close(h, export.height()), "{name}: {w} × {h}, not {export:?}");
    }
}

/// A symbol instance in the placed art is measured by its symbol's art, for the art's box and for
/// the size `file.place` answers.
#[test]
fn a_placed_symbol_instance_is_measured_by_its_art() {
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="400" height="300"><defs><symbol id="s"><rect width="100" height="10"/></symbol></defs><use xlink:href="#s" x="50" y="50"/></svg>"##;
    let mut s = session();
    assert_eq!(info_size(&mut s, "bar.svg", svg, json!({"crop": "bounding"})), (100.0, 10.0));
    let r = place(&mut s, "bar.svg", svg, json!({"crop": "bounding", "rect": [100, 100, 200, 200]}));
    assert!(close(r["width"].as_f64().unwrap(), 200.0) && close(r["height"].as_f64().unwrap(), 20.0), "{r}");
    assert!(drawn_at(&s, Rect::new(100.0, 190.0, 300.0, 210.0)));
    // Replace centers an image on it and gives a text file its size.
    let r = place(&mut s, "dot.png", &png(10, 10, [0, 0, 0, 255], None), json!({"replace": true}));
    let c = node(&s, &r["ids"][0]).geometric_bounds().unwrap().center();
    assert!(close(c.x, 200.0) && close(c.y, 200.0), "{c:?}");
    let r = place(&mut s, "bar.svg", svg, json!({"crop": "bounding", "rect": [100, 100, 200, 200]}));
    assert!(close(r["width"].as_f64().unwrap(), 200.0), "{r}");
    let r = place(&mut s, "note.txt", b"Hello", json!({"replace": true}));
    let NodeKind::Text(t) = &node(&s, &r["ids"][0]).kind else { panic!("area type") };
    let frame = t.area_frame().and_then(|f| f.bounds()).unwrap();
    assert!(close(frame.width(), 200.0) && close(frame.height(), 20.0), "{frame:?}");
}

/// Crop "crop" still frames the art by its artboard (an SVG by its viewBox), hidden members or not.
#[test]
fn crop_placement_keeps_the_artboard_with_a_hidden_member() {
    let (mut src, _) = group_with_a_hidden_member();
    let eps = eps_of(&mut src);
    let native = serialize(&mut src, "vectorcraft");
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 300"><g><rect x="20" y="20" width="40" height="40"/><rect x="100" y="100" width="170" height="42" style="display:none"/></g></svg>"#;
    let cases: [(&str, &[u8]); 3] = [("pair.eps", &eps), ("pair.vectorcraft", &native), ("pair.svg", svg)];
    for (name, bytes) in cases {
        let mut s = session();
        assert_eq!(info_size(&mut s, name, bytes, json!({"crop": "crop"})), (400.0, 300.0), "{name}");
        let r = place(&mut s, name, bytes, json!({"crop": "crop"}));
        assert_eq!((r["width"].as_f64(), r["height"].as_f64()), (Some(400.0), Some(300.0)), "{name}: {r}");
    }
}

/// A page's or artboard's art is the objects whose visible art lies on it: a group whose only part
/// on the artboard is hidden stays out, and a hidden object on the artboard is still placed, hidden.
#[test]
fn a_group_whose_only_part_on_the_artboard_is_hidden_is_left_out() {
    let mut src = session();
    let off = src.execute("shape.rectangle", &json!({"x": -300, "y": 20, "width": 40, "height": 40})).unwrap()["id"].clone();
    let under = src.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 170, "height": 42})).unwrap()["id"].clone();
    src.execute("object.group", &json!({"ids": [off, under]})).unwrap();
    src.execute("object.hide", &json!({"ids": [under]})).unwrap();
    let dot = src.execute("shape.ellipse", &json!({"x": 50, "y": 50, "width": 30, "height": 30})).unwrap()["id"].clone();
    let shown = node(&src, &dot).visual_bounds().unwrap();
    let ghost = src.execute("shape.rectangle", &json!({"x": 300, "y": 200, "width": 20, "height": 20})).unwrap()["id"].clone();
    src.execute("object.hide", &json!({"ids": [ghost]})).unwrap();
    let eps = eps_of(&mut src);
    let native = serialize(&mut src, "vectorcraft");
    let cases: [(&str, &[u8]); 2] = [("parts.eps", &eps), ("parts.vectorcraft", &native)];
    for (name, bytes) in cases {
        let mut s = session();
        let (w, h) = info_size(&mut s, name, bytes, json!({"crop": "bounding"}));
        assert!(close(w, shown.width()) && close(h, shown.height()), "{name}: {w} × {h}");
        let r = place(&mut s, name, bytes, json!({"crop": "bounding"}));
        let g = node(&s, &r["ids"][0]);
        let kids = g.children().unwrap();
        assert_eq!(kids.len(), 2, "{name}: the circle and the hidden square");
        assert!(kids[0].visible && !kids[1].visible, "{name}");
    }
}

#[test]
fn placed_art_brings_its_symbols_and_swatches_renaming_on_conflict() {
    // The file: a global "Brand" red rectangle and a "Star" symbol instance.
    let mut src = session();
    src.execute("swatch.new", &json!({"name": "Brand", "color": "#ff0000", "global": true})).unwrap();
    src.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    src.execute("paint.setFill", &json!({"swatch": "Brand"})).unwrap();
    src.execute("shape.ellipse", &json!({"x": 50, "y": 10, "width": 20, "height": 20})).unwrap();
    src.execute("symbol.new", &json!({"name": "Star"})).unwrap();
    let bytes = serialize(&mut src, "vectorcraft");
    // The document: its own, different "Brand" and "Star".
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "Brand", "color": "#00ff00", "global": true})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
    s.execute("symbol.new", &json!({"name": "Star"})).unwrap();
    let r = place(&mut s, "logo.vectorcraft", &bytes, json!({"crop": "bounding"}));
    let g = node(&s, &r["ids"][0]);
    let (mut fill, mut symbol) = (None, None);
    g.walk(&mut |n| match &n.kind {
        NodeKind::SymbolInstance { symbol: name, .. } => symbol = Some(name.clone()),
        NodeKind::Path { .. } => {
            fill = n.appearance.items.iter().find_map(|i| if let AppearanceItem::Fill(f) = i { Some(f.paint.clone()) } else { None })
        }
        _ => {}
    });
    assert_eq!(symbol.as_deref(), Some("Star 2"));
    let doc = &s.doc().unwrap().doc;
    assert!(doc.symbols.iter().any(|x| x.name == "Star 2") && doc.symbols.iter().any(|x| x.name == "Star"));
    let Some(Paint::Solid { color, swatch: None, .. }) = fill else { panic!("unlinked: {fill:?}") };
    assert_eq!(color.to_hex(), "#ff0000", "keeps its look");
    assert_eq!(doc.swatch("Brand").and_then(|w| w.paint.color()).map(|c| c.to_hex()).as_deref(), Some("#00ff00"));
    // A document without them gets them as they are.
    let mut fresh = session();
    let r = place(&mut fresh, "logo.vectorcraft", &bytes, json!({}));
    let doc = &fresh.doc().unwrap().doc;
    assert!(doc.symbols.iter().any(|x| x.name == "Star") && doc.swatch("Brand").is_some());
    let mut linked = false;
    node(&fresh, &r["ids"][0]).walk(&mut |n| {
        linked |= n
            .appearance
            .items
            .iter()
            .any(|i| matches!(i, AppearanceItem::Fill(f) if matches!(&f.paint, Paint::Solid { swatch: Some(w), .. } if w == "Brand")));
    });
    assert!(linked, "still linked to the swatch it brought");
}

/// The symbol and pattern art placed art brings takes ids of the document's own: the file's ids
/// already name other objects there, and the Links panel names linked art in symbols by its id.
#[test]
fn placed_art_brings_its_symbols_and_patterns_with_ids_of_the_documents_own() {
    let mut src = session();
    src.execute("shape.ellipse", &json!({"x": 50, "y": 10, "width": 20, "height": 20})).unwrap();
    src.execute("symbol.new", &json!({"name": "Star"})).unwrap();
    src.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 8, "height": 8})).unwrap();
    let tile = src.doc().unwrap().selection.objects[0];
    src.execute("object.pattern.make", &json!({"ids": [tile.0], "edit": false, "name": "Dots"})).unwrap();
    src.execute("paint.setFill", &json!({"ids": [tile.0], "swatch": "Dots"})).unwrap();
    let bytes = serialize(&mut src, "vectorcraft");
    // The document's objects take the same ids the file's do.
    let mut s = session();
    for x in [0, 20, 40, 60] {
        s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 5, "height": 5})).unwrap();
    }
    s.execute("symbol.new", &json!({"name": "Box"})).unwrap();
    place(&mut s, "logo.vectorcraft", &bytes, json!({}));
    let doc = &s.doc().unwrap().doc;
    assert!(doc.symbols.iter().any(|x| x.name == "Star") && doc.pattern("Dots").is_some());
    let mut ids = vec![];
    doc.visit_stored(|n, _| ids.push(n.id.0));
    let unique: std::collections::BTreeSet<u64> = ids.iter().copied().collect();
    assert_eq!(unique.len(), ids.len(), "{ids:?}");
}

/// Placing the same file again shares the symbols and patterns the first placement brought: their
/// art differs from the file's only in its ids, so no `Star 2` or `Dots 2` joins the document.
#[test]
fn placing_the_same_art_again_shares_its_symbols_and_patterns() {
    let mut src = session();
    src.execute("shape.ellipse", &json!({"x": 50, "y": 10, "width": 20, "height": 20})).unwrap();
    src.execute("symbol.new", &json!({"name": "Star"})).unwrap();
    src.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 8, "height": 8})).unwrap();
    let tile = src.doc().unwrap().selection.objects[0];
    src.execute("object.pattern.make", &json!({"ids": [tile.0], "edit": false, "name": "Dots"})).unwrap();
    src.execute("paint.setFill", &json!({"ids": [tile.0], "swatch": "Dots"})).unwrap();
    let bytes = serialize(&mut src, "vectorcraft");
    let mut s = session();
    let counts = |s: &Session| {
        let doc = &s.doc().unwrap().doc;
        (doc.symbols.len(), doc.patterns.len())
    };
    place(&mut s, "logo.vectorcraft", &bytes, json!({}));
    let once = counts(&s);
    for _ in 0..2 {
        place(&mut s, "logo.vectorcraft", &bytes, json!({}));
    }
    assert_eq!(counts(&s), once);
    let doc = &s.doc().unwrap().doc;
    assert!(!doc.symbols.iter().any(|x| x.name == "Star 2") && doc.pattern("Dots 2").is_none());
}

/// A symbol whose art matches the document's own but uses a pattern the document defines
/// differently is not shared: it comes in under a free name, using the pattern it brings.
#[test]
fn placed_art_does_not_share_a_symbol_whose_pattern_moves() {
    let mut src = session();
    src.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 8, "height": 8})).unwrap();
    let tile = src.doc().unwrap().selection.objects[0];
    src.execute("object.pattern.make", &json!({"ids": [tile.0], "edit": false, "name": "Dots"})).unwrap();
    src.execute("paint.setFill", &json!({"ids": [tile.0], "swatch": "Dots"})).unwrap();
    src.execute("symbol.new", &json!({"name": "Star", "ids": [tile.0]})).unwrap();
    let bytes = serialize(&mut src, "vectorcraft");
    let mut s = session();
    place(&mut s, "logo.vectorcraft", &bytes, json!({}));
    // The document's "Dots" changes; its "Star" still matches the file's.
    let st = s.doc_mut().unwrap();
    let d = Arc::make_mut(&mut st.doc);
    let dots = d.pattern_mut("Dots").unwrap();
    dots.tile = Rect::new(0.0, 0.0, 50.0, 50.0);
    let r = place(&mut s, "logo.vectorcraft", &bytes, json!({}));
    let mut symbol = None;
    node(&s, &r["ids"][0]).walk(&mut |n| {
        if let NodeKind::SymbolInstance { symbol: name, .. } = &n.kind {
            symbol = Some(name.clone());
        }
    });
    assert_eq!(symbol.as_deref(), Some("Star 2"));
    let doc = &s.doc().unwrap().doc;
    let star2 = doc.symbols.iter().find(|x| x.name == "Star 2").unwrap();
    let mut fills = vec![];
    star2.art.walk(&mut |n| {
        fills.extend(n.appearance.items.iter().filter_map(|i| match i {
            AppearanceItem::Fill(f) => match &f.paint {
                Paint::Pattern { pattern, .. } => Some(pattern.clone()),
                _ => None,
            },
            _ => None,
        }))
    });
    assert_eq!(fills, ["Dots 2"]);
}

/// The fill, brush and 3D graphic of a type path follow the names that the resources a placed file
/// brings take in the document.
#[test]
fn placed_type_paths_use_the_resources_their_file_brings() {
    let define = |s: &mut Session, size: f64| {
        s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": size, "height": 8})).unwrap();
        let tile = s.doc().unwrap().selection.objects[0].0;
        s.execute("object.pattern.make", &json!({"ids": [tile], "edit": false, "name": "Dots"})).unwrap();
        s.execute("symbol.new", &json!({"name": "Star", "ids": [tile]})).unwrap();
        s.execute("brush.new", &json!({"type": "calligraphic", "name": "Nib", "params": {"angle": 20, "roundness": 30, "size": size}})).unwrap();
    };
    let mut src = session();
    define(&mut src, 8.0);
    src.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let painted = src.doc().unwrap().selection.objects[0];
    src.execute("paint.setFill", &json!({"swatch": "Dots"})).unwrap();
    src.execute("brush.apply", &json!({"name": "Nib"})).unwrap();
    src.execute("effect.apply", &json!({"effect": "threeD.extrude", "item": null})).unwrap();
    src.execute("threeD.mapGraphic", &json!({"symbol": "Star"})).unwrap();
    let area = json!({"x": 50, "y": 50, "area": {"width": 80, "height": 40}, "text": "Ink"});
    let text = NodeId(src.execute("text.create", &area).unwrap()["id"].as_u64().unwrap());
    // The type path alone uses the resources: the file holds no other object.
    let d = Arc::make_mut(&mut src.doc_mut().unwrap().doc);
    let appearance = (*d.node(painted).unwrap().appearance).clone();
    let NodeKind::Text(t) = &mut d.node_mut(text).unwrap().kind else { panic!("not text") };
    t.type_path_paint = Some(Box::new(appearance));
    for layer in &mut d.layers {
        Arc::make_mut(layer).children_mut().unwrap().retain(|child| child.id == text);
    }
    let bytes = serialize(&mut src, "vectorcraft");

    let used = |s: &Session, placed: &Value| {
        let mut found = None;
        node(s, &placed["ids"][0]).walk(&mut |n| {
            if let NodeKind::Text(t) = &n.kind {
                found = t.type_path_paint.as_deref().cloned();
            }
        });
        let appearance = found.expect("the type path's appearance");
        let Paint::Pattern { pattern, .. } = appearance.fill_paint() else { panic!("a pattern fill") };
        let brush = appearance.stroke().and_then(|stroke| stroke.brush.clone()).expect("a brush");
        (pattern, brush, vectorcraft_render::effects::appearance_graphic_symbols(&appearance))
    };
    // A document that defines the three names differently.
    let mut s = session();
    define(&mut s, 30.0);
    // A field and an entry that this version does not read stay in the stored brush library.
    let entries = |s: &Session| s.doc().unwrap().doc.unknown[vectorcraft_brush::DOC_KEY].as_array().unwrap().clone();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let stored = d.unknown.get_mut(vectorcraft_brush::DOC_KEY).unwrap().as_array_mut().unwrap();
    stored[0]["extra"] = json!(7);
    stored.push(json!({"name": "Later", "type": "later"}));
    let before = entries(&s);
    let placed = place(&mut s, "label.vectorcraft", &bytes, json!({"crop": "bounding"}));
    assert_eq!(used(&s, &placed), ("Dots 2".into(), "Nib 2".into(), vec!["Star 2".to_string()]));
    let after = entries(&s);
    assert_eq!(after[..before.len()], before[..], "the stored brushes stay as they were");
    assert_eq!(after[before.len()..].iter().map(|b| &b["name"]).collect::<Vec<_>>(), ["Nib 2"]);
    // A document without them gets the definitions.
    let mut fresh = session();
    let placed = place(&mut fresh, "label.vectorcraft", &bytes, json!({"crop": "bounding"}));
    assert_eq!(used(&fresh, &placed), ("Dots".into(), "Nib".into(), vec!["Star".to_string()]));
    let doc = &fresh.doc().unwrap().doc;
    assert!(doc.pattern("Dots").is_some() && doc.symbols.iter().any(|symbol| symbol.name == "Star"));
    assert_eq!(fresh.execute("brush.get", &json!({"name": "Nib"})).unwrap()["size"], json!(8.0));
}

#[test]
fn placed_art_brings_its_brushes_renaming_on_conflict() {
    // The file: a path with its own brush, and one with a brush the defaults hold.
    let mut src = session();
    src.execute("brush.new", &json!({"type": "calligraphic", "name": "Nib", "params": {"angle": 20, "roundness": 30, "size": 8}})).unwrap();
    src.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    src.execute("brush.apply", &json!({"name": "Nib"})).unwrap();
    src.execute("shape.rectangle", &json!({"x": 50, "y": 10, "width": 20, "height": 20})).unwrap();
    src.execute("brush.apply", &json!({"name": "Charcoal"})).unwrap();
    let bytes = serialize(&mut src, "vectorcraft");
    let brushes = |n: &Node| {
        let mut names = vec![];
        n.walk(&mut |c| names.extend(c.appearance.stroke().and_then(|st| st.brush.clone())));
        names
    };
    // A document with a different "Nib".
    let mut s = session();
    s.execute("brush.new", &json!({"type": "calligraphic", "name": "Nib", "params": {"angle": 90, "roundness": 100, "size": 2}})).unwrap();
    let before = s.execute("brush.list", &json!({})).unwrap()["brushes"].as_array().unwrap().len();
    let r = place(&mut s, "art.vectorcraft", &bytes, json!({"crop": "bounding"}));
    assert_eq!(brushes(&node(&s, &r["ids"][0])), ["Nib 2", "Charcoal"]);
    assert_eq!(s.execute("brush.get", &json!({"name": "Nib"})).unwrap()["size"], json!(2.0), "its own stays");
    assert_eq!(s.execute("brush.get", &json!({"name": "Nib 2"})).unwrap()["size"], json!(8.0));
    assert_eq!(s.execute("brush.list", &json!({})).unwrap()["brushes"].as_array().unwrap().len(), before + 1, "the same Charcoal is shared");
    // A document without it gets it as it is.
    let mut fresh = session();
    let r = place(&mut fresh, "art.vectorcraft", &bytes, json!({"crop": "bounding"}));
    assert_eq!(brushes(&node(&fresh, &r["ids"][0])), ["Nib", "Charcoal"]);
    assert_eq!(fresh.execute("brush.get", &json!({"name": "Nib"})).unwrap()["size"], json!(8.0));
    // The name a conflict would take is not one the art already uses.
    src.execute("brush.new", &json!({"type": "calligraphic", "name": "Nib 2", "params": {"angle": 40, "roundness": 50, "size": 5}})).unwrap();
    src.execute("shape.rectangle", &json!({"x": 90, "y": 10, "width": 20, "height": 20})).unwrap();
    src.execute("brush.apply", &json!({"name": "Nib 2"})).unwrap();
    let bytes = serialize(&mut src, "vectorcraft");
    let mut s = session();
    s.execute("brush.new", &json!({"type": "calligraphic", "name": "Nib", "params": {"angle": 90, "roundness": 100, "size": 2}})).unwrap();
    let r = place(&mut s, "art.vectorcraft", &bytes, json!({"crop": "bounding"}));
    assert_eq!(brushes(&node(&s, &r["ids"][0])), ["Nib 3", "Charcoal", "Nib 2"]);
    assert_eq!(s.execute("brush.get", &json!({"name": "Nib 3"})).unwrap()["size"], json!(8.0));
    assert_eq!(s.execute("brush.get", &json!({"name": "Nib 2"})).unwrap()["size"], json!(5.0));
}

/// A placed brush whose art uses an image the document holds under the same key, with other pixels,
/// isn't the document's brush of that name, though the two brushes read the same.
#[test]
fn a_placed_brush_whose_art_uses_a_renamed_image_is_copied() {
    let file = |pixel: u8| {
        let mut png = vec![];
        {
            let __dyn: image::DynamicImage = (image::GrayImage::from_pixel(2, 1, image::Luma([pixel]))).into();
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
        let mut s = session();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        s.edit("Brush", |d, _| {
            d.images.insert(
                "k".into(),
                vectorcraft_doc::ImageBlob { mime: "image/png".into(), bytes: Arc::new(png), proxy: None, file_font: Default::default() },
            );
            let im = vectorcraft_doc::ImageObject {
                key: "k".into(),
                width: 2,
                height: 1,
                xf: Default::default(),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            let art = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
            let brush = vectorcraft_brush::Scatter { art, ..Default::default() };
            vectorcraft_brush::store(d, &[vectorcraft_brush::Brush { name: "Speck".into(), kind: vectorcraft_brush::BrushKind::Scatter(brush) }]);
            Ok(())
        })
        .unwrap();
        s.execute("brush.apply", &json!({"name": "Speck"})).unwrap();
        serialize(&mut s, "vectorcraft")
    };
    let mut s = session();
    let first = place(&mut s, "one.vectorcraft", &file(0), json!({"crop": "bounding"}));
    let second = place(&mut s, "two.vectorcraft", &file(255), json!({"crop": "bounding"}));
    let brush_of = |r: &Value| {
        let mut name = None;
        node(&s, &r["ids"][0]).walk(&mut |c| name = name.take().or_else(|| c.appearance.stroke().and_then(|st| st.brush.clone())));
        name
    };
    assert_eq!(brush_of(&first).as_deref(), Some("Speck"));
    assert_eq!(brush_of(&second).as_deref(), Some("Speck 2"));
    let doc = &s.doc().unwrap().doc;
    let key = |name: &str| {
        let Some(vectorcraft_brush::Brush { kind: vectorcraft_brush::BrushKind::Scatter(b), .. }) = vectorcraft_brush::find(doc, name) else {
            panic!("{name}")
        };
        let NodeKind::Image(im) = &b.art.kind else { panic!("{name}: {:?}", b.art.kind_label()) };
        im.key.clone()
    };
    assert_eq!((key("Speck"), key("Speck 2")), ("k".to_string(), "k 2".to_string()));
}

#[test]
fn info_reports_size_resolution_colour_mode_and_link() {
    let mut s = session();
    let mut gray = vec![];
    {
        let __dyn: image::DynamicImage = (image::GrayImage::from_pixel(300, 150, image::Luma([128]))).into();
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
            .map(|__b| gray.extend_from_slice(&__b))
    }
    .unwrap();
    let gray = cmd::fileio::ppi::with_png_resolution(&gray, (300.0, 300.0));
    let mut p = file("scan.png", &gray);
    p["thumbnail"] = json!(16);
    let info = s.execute("file.place.info", &p).unwrap();
    assert_eq!((info["colorMode"].as_str(), info["pixelWidth"].as_u64()), (Some("Grayscale"), Some(300)));
    assert_eq!(info["ppi"], json!([300.0, 300.0]));
    assert!(close(info["width"].as_f64().unwrap(), 72.0));
    let thumb = craft_image_codecs::decode(&vectorcraft_format::base64_decode(info["thumbnailBase64"].as_str().unwrap()).unwrap())
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap();
    assert_eq!((thumb.width(), thumb.height()), (16, 8));
    assert!(top_children(&s).is_empty(), "info places nothing");
    // A path is linked by default.
    let path = std::env::temp_dir().join(format!("vectorcraft-place-{}.png", std::process::id()));
    std::fs::write(&path, &gray).unwrap();
    let path = path.to_string_lossy().to_string();
    let r = s.execute("file.place", &json!({"path": path})).unwrap();
    assert_eq!(r["linked"], true);
    let im = s.execute("image.info", &json!({})).unwrap();
    assert_eq!((im["linked"].as_bool(), im["link"].as_str(), im["colorMode"].as_str()), (Some(true), Some(path.as_str()), Some("Grayscale")));
    assert!(close(im["ppi"][0].as_f64().unwrap(), 300.0), "{im}");
    let r = s.execute("file.place", &json!({"path": path, "link": false})).unwrap();
    assert_eq!(r["linked"], false);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_queue_of_3_with_click_drag_and_esc_places_2() {
    let mut s = session();
    let view = ViewInfo::default();
    let files: Vec<Value> = ["a.png", "b.png", "c.png"].iter().map(|n| file(n, &png(40, 20, [9, 9, 9, 255], None))).collect();
    let r = s.execute("file.place.queue", &json!({"files": files, "thumbnail": 8})).unwrap();
    assert_eq!(r["count"], 3);
    assert!(r["files"][0]["thumbnailBase64"].is_string());
    assert_eq!(s.tool_id(), "place");
    assert_eq!(s.tool_options()["name"], "a.png");
    let ev = |kind, x, y| PointerEvent::new(kind, x, y);
    // Click: 100% with its top-left corner at the click.
    s.pointer(&ev(PointerKind::Down, 10.0, 10.0), view).unwrap();
    s.pointer(&ev(PointerKind::Up, 10.0, 10.0), view).unwrap();
    let a = s.doc().unwrap().selection.objects[0];
    assert_eq!(s.doc().unwrap().doc.node(a).unwrap().geometric_bounds(), Some(Rect::new(10.0, 10.0, 50.0, 30.0)));
    // Drag: the dragged size, aspect kept.
    s.pointer(&ev(PointerKind::Down, 100.0, 100.0), view).unwrap();
    s.pointer(&ev(PointerKind::Drag, 180.0, 110.0), view).unwrap();
    s.pointer(&ev(PointerKind::Up, 180.0, 110.0), view).unwrap();
    let b = s.doc().unwrap().selection.objects[0];
    assert_eq!(s.doc().unwrap().doc.node(b).unwrap().name.as_deref(), Some("b.png"));
    assert_eq!(s.doc().unwrap().doc.node(b).unwrap().geometric_bounds(), Some(Rect::new(100.0, 100.0, 180.0, 140.0)));
    // Esc discards the last one and asks for the previous tool back.
    assert!(s.tool_claims_key(ToolKey::Escape, view));
    let reqs = s.tool_key(ToolKey::Escape, Mods::default(), view).unwrap();
    assert_eq!(reqs, vec![UiRequest::SwitchTool("selection".into())]);
    assert_eq!(top_children(&s).len(), 2);
    assert_eq!(s.doc().unwrap().history.undo.len(), 2, "one undo step per placement");
}

/// HP-GL cursor clicks keep native path sizes and canvas limits; drags fit every page.
#[test]
fn hpgl_cursor_click_keeps_native_size_and_drag_keeps_every_page() {
    let pages = format!("IN;SP1;{}", "PA0,0;PD10000000,10000000;PU;PG;".repeat(27));
    let entry = file("pages.plt", pages.as_bytes());
    let mut direct = session();
    let r = direct.execute("file.place", &entry).unwrap();
    let group = node(&direct, &r["ids"][0]);
    let native_width = group.children().unwrap()[0].visual_bounds().unwrap().width();
    assert!((native_width - 708_661.0).abs() < 2.0);

    for drag in [false, true] {
        let mut s = session();
        let queued = s.execute("file.place.queue", &json!({"files": [entry]})).unwrap();
        assert_eq!(queued["count"], 1);
        let view = ViewInfo::default();
        s.pointer(&PointerEvent::new(PointerKind::Down, 10.0, 10.0), view).unwrap();
        let x = if drag { 1010.0 } else { 10.0 };
        if drag {
            s.pointer(&PointerEvent::new(PointerKind::Drag, x, 10.0), view).unwrap();
        }
        s.pointer(&PointerEvent::new(PointerKind::Up, x, 10.0), view).unwrap();
        let st = s.doc().unwrap();
        let group = st.doc.node(st.selection.objects[0]).unwrap();
        let children = group.children().unwrap();
        assert_eq!(children.len(), if drag { 27 } else { 25 });
        for child in children {
            assert!(matches!(child.kind, NodeKind::Path { .. }));
            let b = child.visual_bounds().unwrap();
            assert!([b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.abs() <= vectorcraft_doc::MAX_COORD));
            if drag {
                assert!(b.width() < native_width);
            } else {
                assert!(close(b.width(), native_width), "{b:?}");
            }
        }
        if drag {
            let b = group.visual_bounds().unwrap();
            let height = 1000.0 * queued["files"][0]["height"].as_f64().unwrap() / queued["files"][0]["width"].as_f64().unwrap();
            assert!(close(b.x0, 10.0) && close(b.y0, 10.0) && close(b.width(), 1000.0) && close(b.height(), height), "{b:?}");
        }
    }
}

/// A headless click of the place cursor shows the notes of the HP-GL plot it places, as the
/// `warnings` that `file.place` returns for the pages it leaves out at the canvas edge.
#[test]
fn hpgl_cursor_click_reports_canvas_edge_warning() {
    let pages = format!("IN;SP1;{}", "PA0,0;PD10000000,10000000;PU;PG;".repeat(27));
    let mut entry = file("pages.plt", pages.as_bytes());
    let mut s = session();
    let queued = s.execute("file.place.queue", &json!({"files": [entry]})).unwrap();
    let w = queued["files"][0]["width"].as_f64().unwrap();
    let h = queued["files"][0]["height"].as_f64().unwrap();

    entry["at"] = json!([10.0 + w / 2.0, 10.0 + h / 2.0]);
    let result = session().execute("file.place", &entry).unwrap();
    let warnings = result["warnings"].as_array().unwrap();
    assert!(!warnings.is_empty(), "{result}");
    let expected = warnings.iter().map(|warning| warning.as_str().unwrap()).collect::<Vec<_>>().join("; ");

    let view = ViewInfo::default();
    s.pointer(&PointerEvent::new(PointerKind::Down, 10.0, 10.0), view).unwrap();
    let requests = s.pointer(&PointerEvent::new(PointerKind::Up, 10.0, 10.0), view).unwrap();
    assert!(requests.contains(&UiRequest::Status(expected)), "{requests:?}");
}

/// A plot detected by content keeps native path sizes when clicked without a file extension.
#[test]
fn extensionless_hpgl_cursor_click_keeps_native_size() {
    let pages = format!("IN;SP1;{}", "PA0,0;PD10000000,10000000;PU;PG;".repeat(27));
    let entry = file("pages", pages.as_bytes());
    let mut direct = session();
    let r = direct.execute("file.place", &entry).unwrap();
    let native_width = node(&direct, &r["ids"][0]).children().unwrap()[0].visual_bounds().unwrap().width();

    let mut s = session();
    let queued = s.execute("file.place.queue", &json!({"files": [entry]})).unwrap();
    assert_eq!(queued["count"], 1);
    assert_eq!(queued["files"][0]["format"], "hpgl");
    let view = ViewInfo::default();
    s.pointer(&PointerEvent::new(PointerKind::Down, 10.0, 10.0), view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 10.0, 10.0), view).unwrap();
    let st = s.doc().unwrap();
    let group = st.doc.node(st.selection.objects[0]).unwrap();
    let children = group.children().unwrap();
    assert_eq!(children.len(), 25);
    for child in children {
        assert!(matches!(child.kind, NodeKind::Path { .. }));
        assert!(close(child.visual_bounds().unwrap().width(), native_width));
    }
}

/// Only HP-GL clicks replace their rectangle with its center and preserve other parameters.
#[test]
fn hpgl_cursor_click_params_use_at_only_for_plot_clicks() {
    for key in ["path", "name"] {
        for (name, format, hpgl) in [
            ("pages.plt", None, true),
            ("pages.HPGL", None, true),
            ("pages.hgl", None, true),
            ("pages.hpg", None, true),
            ("pages.png", None, false),
            ("pages", Some("hpgl"), true),
            ("pages.plt", Some("png"), false),
        ] {
            for clicked in [false, true] {
                let mut p = json!({"rect": [10, 20, 30, 40], "link": false, "at": [1, 2]});
                p[key] = json!(name);
                p[vectorcraft_tools::place::CLICK] = json!(clicked);
                p[vectorcraft_tools::place::SOURCE_INDEX] = json!(3);
                if let Some(format) = format {
                    p[vectorcraft_tools::place::FORMAT] = json!(format);
                }
                let mut expected = p.clone();
                if clicked && hpgl {
                    expected.as_object_mut().unwrap().remove("rect");
                    expected["at"] = json!([25.0, 40.0]);
                }
                cmd::place::hpgl_cursor_click_at_full_size(&mut p);
                assert_eq!(p, expected, "{name}, format: {format:?}, clicked: {clicked}");
            }
        }
    }
}

/// A place cursor loaded within automation roots places its files within them, even on a later
/// click outside any roots (the person at the keyboard's): a queued file outside the roots, or
/// one it links to, is not read then. One loaded outside any roots places as before.
#[test]
fn the_place_cursor_places_within_the_roots_it_was_loaded_in() {
    let base = std::env::temp_dir().join(format!("vectorcraft-place-roots-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("in")).unwrap();
    let outside = base.join("outside.png");
    std::fs::write(&outside, png(40, 20, [9, 9, 9, 255], None)).unwrap();
    let entry = json!({"params": {"path": outside.to_string_lossy()}, "name": "outside.png", "width": 40, "height": 20});
    let roots = crate::file_access::AutomationRoots::new(&[&base.join("in")], &[]).unwrap().unwrap();
    let view = ViewInfo::default();
    let click = |s: &mut Session| {
        s.pointer(&PointerEvent::new(PointerKind::Down, 10.0, 10.0), view)?;
        s.pointer(&PointerEvent::new(PointerKind::Up, 10.0, 10.0), view)
    };
    let mut s = session();
    s.select_tool("place", view).unwrap();
    // Loaded within the roots (as a tool option, past the check tool.setOption makes of paths).
    crate::file_access::confine(Some(&roots), || s.set_tool_option("queue", &json!({"entries": [entry]})));
    assert!(s.place_queue_roots().is_some());
    let placed = crate::file_access::unconfined(|| click(&mut s));
    assert!(top_children(&s).is_empty(), "{placed:?}");
    // Loaded outside any roots: the click places it.
    s.select_tool("place", view).unwrap();
    crate::file_access::unconfined(|| s.set_tool_option("queue", &json!({"entries": [entry]})));
    assert!(s.place_queue_roots().is_none());
    crate::file_access::unconfined(|| click(&mut s)).unwrap();
    assert_eq!(top_children(&s).len(), 1);
    let _ = std::fs::remove_dir_all(base);
}

/// With [`Session::place_cursor_requests`] set, a click of the place cursor asks the frontend to
/// place its file ([`UiRequest::Place`]) and places nothing itself; the params it asks with place
/// the file as the click places it without the flag.
#[test]
fn a_click_of_the_place_cursor_asks_the_frontend_to_place_the_file_when_asked_to() {
    let view = ViewInfo::default();
    let files: Vec<Value> = ["a.png", "b.png"].iter().map(|n| file(n, &png(40, 20, [9, 9, 9, 255], None))).collect();
    let (mut at_once, mut s) = (session(), session());
    s.place_cursor_requests = true;
    for s in [&mut at_once, &mut s] {
        s.execute("file.place.queue", &json!({"files": files})).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, 10.0, 10.0), view).unwrap();
    }
    at_once.pointer(&PointerEvent::new(PointerKind::Up, 10.0, 10.0), view).unwrap();
    let reqs = s.pointer(&PointerEvent::new(PointerKind::Up, 10.0, 10.0), view).unwrap();
    let [UiRequest::Place(p)] = &reqs[..] else { panic!("{reqs:?}") };
    assert_eq!(p["rect"], json!([10.0, 10.0, 40.0, 20.0]));
    assert_eq!(p[vectorcraft_tools::place::SOURCE_INDEX], 0);
    assert_eq!(p[vectorcraft_tools::place::CLICK], true);
    assert!(top_children(&s).is_empty(), "the frontend places it");
    assert_eq!(s.tool_options()["names"], json!(["b.png"]), "the cursor goes on to the next file");
    // The frontend consumes the private source identity before placing the file.
    let mut p = p.clone();
    for key in [vectorcraft_tools::place::SOURCE_INDEX, vectorcraft_tools::place::CLICK, vectorcraft_tools::place::FORMAT] {
        p.as_object_mut().unwrap().remove(key);
    }
    s.execute("file.place", &p).unwrap();
    // Left out: the second each document was made in.
    let doc = |s: &Session| {
        let mut d = (*s.doc().unwrap().doc).clone();
        d.metadata.created = None;
        d
    };
    assert!(doc(&s) == doc(&at_once));
    assert_eq!(s.journal.last(), at_once.journal.last());
}

/// A Shift-click of the place cursor asks the frontend for the file's import options
/// (`showImportOptions: true`); headless, with no frontend to ask, it places the file as a click
/// does.
#[test]
fn a_shift_click_of_the_place_cursor_places_headless_as_a_click_does() {
    let view = ViewInfo::default();
    let files: Vec<Value> = ["a.png", "b.png"].iter().map(|n| file(n, &png(40, 20, [9, 9, 9, 255], None))).collect();
    let shift = Mods { shift: true, ..Mods::default() };
    let (mut headless, mut app) = (session(), session());
    app.place_cursor_requests = true;
    let mut reqs = vec![];
    for s in [&mut headless, &mut app] {
        s.execute("file.place.queue", &json!({"files": files})).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, 10.0, 10.0).with_mods(shift), view).unwrap();
        reqs = s.pointer(&PointerEvent::new(PointerKind::Up, 10.0, 10.0).with_mods(shift), view).unwrap();
    }
    let [UiRequest::Place(p)] = &reqs[..] else { panic!("{reqs:?}") };
    assert_eq!(p["showImportOptions"], true);
    let [img] = &top_children(&headless)[..] else { panic!("one image placed") };
    let b = img.geometric_bounds().unwrap();
    assert_eq!([b.x0, b.y0, b.width(), b.height()], [10.0, 10.0, 40.0, 20.0]);
    assert_eq!(headless.tool_options()["names"], json!(["b.png"]));
}

/// Files read for the place cursor apart from the session ([`Session::prepare_place_queue`], then
/// [`cmd::place::QueueJob::read`] on another thread and [`Session::place_queue_read`]) load it as
/// `file.place.queue` loads it: the same reply, with the files that can't be read skipped, and the
/// same tool and queue.
#[test]
fn files_read_for_the_place_cursor_apart_from_the_session_load_it_as_file_place_queue_does() {
    let mut files: Vec<Value> = ["a.png", "b.png"].iter().map(|n| file(n, &png(40, 20, [9, 9, 9, 255], None))).collect();
    files.push(file("notes.xyz", b"hello"));
    let p = json!({"files": files, "thumbnail": 8, "link": false});
    let (mut a, mut b) = (session(), session());
    let at_once = a.execute("file.place.queue", &p).unwrap();
    assert_eq!((at_once["count"].as_u64(), at_once["skipped"][0]["name"].as_str()), (Some(2), Some("notes.xyz")));
    let job = b.prepare_place_queue(&p).unwrap();
    assert_eq!(job.names(), ["a.png", "b.png", "notes.xyz"]);
    let read = std::thread::spawn(move || job.read()).join().unwrap().unwrap();
    assert_eq!(b.place_queue_read(read).unwrap(), at_once);
    assert_eq!((b.tool_id(), b.tool_options()), (a.tool_id(), a.tool_options()));
    // None of the files can be read: an error, and the tool stays.
    let mut c = session();
    let none = json!({"files": [file("notes.xyz", b"hello")]});
    let read = c.prepare_place_queue(&none).unwrap().read().unwrap();
    assert!(c.place_queue_read(read).unwrap_err().to_string().contains("not a format"));
    assert_eq!(c.tool_id(), "selection");
}

#[test]
fn canceling_the_place_queue_keeps_the_existing_cursor() {
    use vectorcraft_doc::cancel::{self, CancelToken};
    use vectorcraft_testkit::pdf::{PdfPage, pdf};

    let mut s = session();
    let png = png(40, 20, [9, 9, 9, 255], None);
    let previous = json!({"files": [file("previous.png", &png)]});
    s.execute("file.place.queue", &previous).unwrap();
    let previous_options = s.tool_options();

    let pdf = pdf(&[PdfPage::new(100.0, 50.0, "0 g 0 0 10 10 re f")], None);
    let params = json!({"files": [file("photo.png", &png), file("page.pdf", &pdf), file("notes.xyz", b"hello")]});
    let token = CancelToken::new();
    token.cancel();

    let result = cancel::scope(&token, None, || s.execute("file.place.queue", &params));
    assert!(matches!(result, Err(EngineError::Cancelled)), "{result:?}");
    assert_eq!(s.tool_options(), previous_options);

    let job = s.prepare_place_queue(&params).unwrap();
    assert!(matches!(cancel::scope(&token, None, || job.read()), Err(EngineError::Cancelled)));
    let read = s.prepare_place_queue(&params).unwrap().read().unwrap();
    let result = cancel::scope(&token, None, || s.place_queue_read(read));
    assert!(matches!(result, Err(EngineError::Cancelled)), "{result:?}");
    assert_eq!(s.tool_options(), previous_options);

    let result = s.execute("file.place.queue", &params).unwrap();
    assert_eq!(s.tool_options()["names"], json!(["photo.png", "page.pdf"]));
    assert_eq!(result["skipped"][0]["name"], "notes.xyz");
}

/// A file whose pixels `file.place` can't read (a PNG cut short) is skipped by the place cursor's
/// queue, read with the session or apart from it.
#[test]
fn the_place_queue_skips_an_image_whose_pixels_cant_be_read() {
    let mut cut = noise(600, 300, craft_image_codecs::Format::Png);
    cut.truncate(cut.len() / 2);
    let p = json!({"files": [file("a.png", &png(40, 20, [9, 9, 9, 255], None)), file("cut.png", &cut)], "link": false});
    let (mut a, mut b) = (session(), session());
    let r = a.execute("file.place.queue", &p).unwrap();
    assert_eq!(r["count"], 1);
    assert_eq!(r["skipped"], json!([{"name": "cut.png", "error": "the image's pixels can't be read"}]));
    let read = b.prepare_place_queue(&p).unwrap().read().unwrap();
    assert_eq!(b.place_queue_read(read).unwrap(), r);
}

/// An encrypted PDF stays in the place cursor's queue, read with the session or apart from it, at
/// a letter page's size with `needsPassword`, so that a click in the app can ask for its password;
/// headless, a click on it places nothing.
#[test]
fn the_place_queue_keeps_an_encrypted_pdf() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let locked = pdf(&[PdfPage::new(100.0, 50.0, "0 g 0 0 10 10 re f")], Some("pw"));
    let p = json!({"files": [file("locked.pdf", &locked), file("a.png", &png(40, 20, [9, 9, 9, 255], None))], "thumbnail": 8});
    let (mut a, mut b) = (session(), session());
    let r = a.execute("file.place.queue", &p).unwrap();
    assert_eq!((&r["count"], &r["skipped"]), (&json!(2), &json!([])), "{r}");
    assert_eq!(r["files"][0], json!({"name": "locked.pdf", "format": "pdf", "width": 612.0, "height": 792.0, "needsPassword": true}));
    assert!(r["files"][1].get("needsPassword").is_none());
    let read = b.prepare_place_queue(&p).unwrap().read().unwrap();
    assert_eq!(b.place_queue_read(read).unwrap(), r);
    let view = ViewInfo::default();
    assert_eq!(a.tool_options()["name"], "locked.pdf");
    let _ = a.pointer(&PointerEvent::new(PointerKind::Down, 10.0, 10.0), view);
    let _ = a.pointer(&PointerEvent::new(PointerKind::Up, 10.0, 10.0), view);
    assert_eq!((top_children(&a).len(), a.doc().unwrap().history.undo.len()), (0, 0), "nothing placed without the password");
    // An encrypted PDF with a bad option is refused for the option, not kept.
    let e = a.execute("file.place.queue", &json!({"files": [file("locked.pdf", &locked)], "page": 0})).unwrap_err().to_string();
    assert!(e.contains("page must be a whole number from 1"), "{e}");
    // A PDF that can't be read for another reason is still skipped.
    let broken = file("broken.pdf", b"%PDF-1.7\nnot a PDF body\n");
    let r = a.execute("file.place.queue", &json!({"files": [broken, file("b.png", &png(4, 4, [0; 4], None))]})).unwrap();
    assert_eq!((&r["count"], &r["skipped"][0]["name"]), (&json!(1), &json!("broken.pdf")), "{r}");
}

/// The place queue's thumbnail of an image is drawn from the pixels its check decoded, so each
/// image is decoded once.
#[test]
fn the_place_queue_draws_a_thumbnail_without_decoding_the_image_again() {
    // Pixels no other test uses, since every test shares the image store.
    let img = image::RgbImage::from_fn(320, 160, |x, y| image::Rgb([(x % 251) as u8, 23, (y % 241) as u8]));
    let mut bytes = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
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
            .map(|__b| bytes.extend_from_slice(&__b))
    }
    .unwrap();
    let p = json!({"files": [file("q.png", &bytes)], "link": false, "thumbnail": 64});
    let decodes = vectorcraft_render::image_decodes();
    let r = session().execute("file.place.queue", &p).unwrap();
    assert!(r["files"][0]["thumbnailBase64"].as_str().is_some_and(|t| !t.is_empty()), "{r}");
    assert_eq!(vectorcraft_render::image_decodes(), decodes, "the thumbnail is drawn without a decode");
}

#[test]
fn bad_place_params_are_errors() {
    let mut s = session();
    let ok = vectorcraft_format::base64_encode(&png(2, 2, [0; 4], None));
    for p in [
        json!({}),
        json!({"name": "x.png", "dataBase64": "%%%"}),
        json!({"name": "notes.xyz", "dataBase64": vectorcraft_format::base64_encode(b"hello")}),
        json!({"name": "x.png", "dataBase64": ok, "rect": [0, 0, 0, 10]}),
        json!({"name": "x.png", "dataBase64": ok, "at": [1e12, 0]}),
        json!({"name": "x.png", "dataBase64": ok, "page": 0}),
        json!({"name": "x.png", "dataBase64": ok, "crop": "trim"}),
        json!({"name": "x.png", "dataBase64": ok, "template": true, "replace": true}),
    ] {
        assert!(s.execute("file.place", &p).is_err(), "{p}");
    }
    assert!(s.execute("file.place.queue", &json!({})).is_err());
    assert!(s.execute("file.place.queue", &json!({"files": [{"name": "notes.txt", "dataBase64": ""}]})).is_err());
    assert_eq!(s.tool_id(), "selection", "a failed queue leaves the tool alone");
    assert!(top_children(&s).is_empty());
}

#[test]
fn place_params_of_the_wrong_type_are_refused_and_one_left_out_keeps_the_default() {
    let mut s = session();
    let ok = png(2, 2, [0; 4], None);
    let with = |extra: Value| {
        let mut p = file("x.png", &ok);
        if let (Some(o), Value::Object(e)) = (p.as_object_mut(), extra) {
            o.extend(e);
        }
        p
    };
    let queue = |extra: Value| {
        let mut p = json!({ "files": [file("x.png", &ok)] });
        if let (Some(o), Value::Object(e)) = (p.as_object_mut(), extra) {
            o.extend(e);
        }
        p
    };
    for (cmd, p, msg) in [
        ("file.place", with(json!({"link": "false"})), "`link` must be true or false"),
        ("file.place", with(json!({"replace": 1})), "`replace` must be true or false"),
        ("file.place", with(json!({"template": "true"})), "`template` must be true or false"),
        ("file.place.queue", queue(json!({"link": "false"})), "`link` must be true or false"),
        ("file.place.queue", queue(json!({"template": 1})), "`template` must be true or false"),
        ("file.place.queue", queue(json!({"thumbnail": "8"})), "`thumbnail` must be a number"),
        ("file.place.info", with(json!({"link": "no"})), "`link` must be true or false"),
        ("file.place.info", with(json!({"thumbnail": "8"})), "`thumbnail` must be a number"),
    ] {
        let e = match s.execute(cmd, &p) {
            Ok(r) => panic!("{cmd} gave {r}"),
            Err(e) => e.to_string(),
        };
        assert!(e.contains(msg), "{cmd}: {e}");
        assert_eq!(s.tool_id(), "selection", "{cmd}: the tool stays");
        assert!(top_children(&s).is_empty(), "{cmd}: nothing placed");
    }
    for (cmd, p) in [("file.place", with(json!({"replace": null}))), ("file.place.info", with(json!({"thumbnail": null})))] {
        assert!(s.execute(cmd, &p).is_err(), "{cmd}: a null is refused");
        assert!(top_children(&s).is_empty(), "{cmd}: nothing placed");
    }
    let placed = s.execute("file.place", &with(json!({}))).unwrap();
    assert_eq!(placed["ids"].as_array().unwrap().len(), 1);
    assert_eq!(top_children(&s).len(), 1, "placed on the current layer, not a template layer");
    let info = s.execute("file.place.info", &with(json!({}))).unwrap();
    assert!(info.get("thumbnailBase64").is_none(), "{info}");
    let r = s.execute("file.place.queue", &queue(json!({}))).unwrap();
    assert_eq!(r["count"], 1, "{r}");
}

/// An SVG placed with `crop: "crop"` given is framed and clipped by its viewBox, as a PDF by its
/// page, so art drawn on a shared canvas keeps its place and scale; by default (and with
/// "bounding") it is fitted by its art's bounds (#788).
#[test]
fn an_svg_placed_with_crop_is_framed_by_its_viewbox() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1000 1000"><path d="M200 300 L600 300 L600 800 L200 800 Z"/></svg>"#;
    let path_bounds = |s: &Session, id: &Value| {
        let mut b = None;
        node(s, id).walk(&mut |n| {
            if let NodeKind::Path { clipping: false, .. } = n.kind {
                b = n.visual_bounds();
            }
        });
        b.unwrap()
    };
    let near = |a: Rect, b: Rect| [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 1e-6);
    let mut s = session();
    let r = place(&mut s, "glyph.svg", svg, json!({"rect": [100, 100, 200, 200], "crop": "crop"}));
    assert_eq!((r["width"].as_f64(), r["height"].as_f64()), (Some(200.0), Some(200.0)), "{r}");
    let id = &r["ids"][0];
    assert!(near(path_bounds(&s, id), Rect::new(140.0, 160.0, 220.0, 260.0)), "{:?}", path_bounds(&s, id));
    assert!(matches!(node(&s, id).kind, NodeKind::Group { clip: true, .. }), "clipped to the viewBox");
    for extra in [json!({"rect": [100, 100, 200, 200]}), json!({"rect": [100, 100, 200, 200], "crop": "bounding"})] {
        let mut s = session();
        let r = place(&mut s, "glyph.svg", svg, extra);
        assert!(near(path_bounds(&s, &r["ids"][0]), Rect::new(120.0, 100.0, 280.0, 300.0)), "{r}");
    }
}

/// An SVG whose top-level group is clipped is placed as one clip group: the clip is kept, and its
/// clipping path is not left behind as a loose path.
#[test]
fn a_clipped_top_level_group_stays_clipped() {
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100" viewBox="0 0 200 100">
  <defs><clipPath id="c"><path d="M0 0 L200 0 L200 100 L0 100 Z"/></clipPath></defs>
  <g id="Layer_1" clip-path="url(#c)"><path d="M100 -20 L250 -20 L250 40 L100 40 Z" fill="#f00"/></g>
</svg>"##;
    let mut s = session();
    let r = place(&mut s, "c.svg", svg, json!({"link": false}));
    assert_eq!((r["width"].as_f64().unwrap(), r["height"].as_f64().unwrap()), (200.0, 100.0), "{r}");
    let placed = node(&s, &r["ids"][0]);
    let NodeKind::Group { children, clip: false } = &placed.kind else { panic!("{:?}", placed.kind) };
    let [inner] = children.as_slice() else { panic!("one object: {children:?}") };
    assert!(matches!(&inner.kind, NodeKind::Group { children, clip: true } if children.len() == 2), "{:?}", inner.kind);
}

/// The knockout setting of an exported layer comes along when Place and `clipboard.importSvg` leave
/// the layer out: its objects arrive in one knockout group, a clip group for a clipping layer. A
/// hidden sublayer, which takes that setting from the layer, arrives in it as a hidden group with
/// Knockout on.
#[test]
fn an_exported_knockout_layer_is_placed_and_pasted_as_a_knockout_group() {
    for clip in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        if clip {
            let unpainted = Appearance::basic(Paint::None, Paint::None, 0.0);
            let path = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(18.0, 18.0, 82.0, 82.0)), unpainted);
            d.insert(Some(layer), usize::MAX, path).unwrap();
        }
        for (inset, color) in [(10.0, Color::rgb(1.0, 0.0, 0.0)), (25.0, Color::rgb(0.0, 0.0, 1.0))] {
            let look = Appearance::basic(Paint::solid(color), Paint::None, 0.0);
            let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(inset, inset, 100.0 - inset, 100.0 - inset)), look);
            n.opacity = 0.5;
            d.insert(Some(layer), usize::MAX, n).unwrap();
        }
        let mut hidden = Node::layer(d.alloc_id(), "Hidden", LayerColor::Preset(0));
        hidden.visible = false;
        let hidden = d.insert(Some(layer), usize::MAX, hidden).unwrap();
        let look = Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0);
        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(30.0, 30.0, 70.0, 70.0)), look);
        d.insert(Some(hidden), usize::MAX, square).unwrap();
        let l = Arc::make_mut(&mut d.layers[0]);
        l.knockout = Knockout::On;
        l.set_clips(clip);
        let svg = vectorcraft_svg::export(&d, &vectorcraft_svg::ExportOptions { hidden_layers: true, ..Default::default() });
        assert!(svg.contains("data-vc-knockout"), "{svg}");

        let mut placed = session();
        place(&mut placed, "glass.svg", svg.as_bytes(), json!({"link": false}));
        let mut pasted = session();
        let count = pasted.execute("clipboard.importSvg", &json!({"svg": svg})).unwrap()["count"].clone();
        assert_eq!(count, 1, "{svg}");
        pasted.execute("edit.pasteInPlace", &json!({})).unwrap();
        for (what, s) in [("placed", &placed), ("pasted", &pasted)] {
            let mut groups = vec![];
            s.doc().unwrap().doc.walk(|n| {
                if n.knockout == Knockout::On {
                    let hidden = n.children().unwrap().iter().filter(|c| !c.visible && matches!(c.kind, NodeKind::Group { .. })).count();
                    let clips = match n.kind {
                        NodeKind::Group { clip, .. } => Some(clip),
                        _ => None,
                    };
                    groups.push((clips, n.visible, n.children().unwrap().len(), hidden));
                }
            });
            let want = [(Some(clip), true, if clip { 4 } else { 3 }, 1), (Some(false), false, 1, 0)];
            assert_eq!(groups, want, "{what}, clip {clip}: {svg}");
        }
    }
}

/// The opacity, blend mode, fill and mask of a layer in an SVG saved with its editing data are
/// placed once, on one group: also for a knockout layer, whose group takes them from the layer.
#[test]
fn a_layer_of_an_svg_is_placed_with_its_look_once() {
    for knockout in [Knockout::Neutral, Knockout::On] {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        let square = |d: &mut Document, inset: f64| {
            let look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
            Node::path(d.alloc_id(), shapes::rectangle(Rect::new(inset, inset, 100.0 - inset, 100.0 - inset)), look)
        };
        for inset in [10.0, 25.0] {
            let art = square(&mut d, inset);
            d.insert(Some(layer), usize::MAX, art).unwrap();
        }
        let mask = vectorcraft_doc::OpacityMask::new(square(&mut d, 20.0), true);
        let l = Arc::make_mut(&mut d.layers[0]);
        (l.opacity, l.blend, l.knockout) = (0.5, vectorcraft_color::BlendMode::Multiply, knockout);
        l.appearance.set_fill(Paint::solid(Color::rgb(0.0, 1.0, 0.0)));
        l.extras_mut().mask = Some(Box::new(mask));
        let native = vectorcraft_format::save(&d, false);
        let opts = vectorcraft_svg::ExportOptions { preserve_editing: true, ..Default::default() };
        let svg = vectorcraft_svg::export_full(&d, &opts, Some(&native)).svg;

        let mut s = session();
        let r = place(&mut s, "sheer.svg", svg.as_bytes(), json!({"link": false}));
        let mut looks = vec![];
        node(&s, &r["ids"][0]).walk(&mut |n| {
            if let NodeKind::Group { children, .. } = &n.kind {
                let own = (n.opacity, n.blend, n.knockout, n.appearance.items.len(), n.extras().mask.is_some());
                looks.push((own, children.len()));
            }
        });
        let plain = (1.0, vectorcraft_color::BlendMode::Normal, Knockout::Neutral, 0, false);
        let dressed = (0.5, vectorcraft_color::BlendMode::Multiply, knockout, 1, true);
        assert_eq!(looks, [(plain, 1), (dressed, 2)], "{knockout:?}: the placed group and that of the layer: {svg}");
    }
}

/// The bounds an SVG saved with its editing data is placed by hold the shadow of its layer, with
/// `crop: "bounding"` too. Those of the same document as a native file hold its objects alone.
#[test]
fn the_shadow_of_a_layer_is_in_the_bounds_of_a_placed_svg() {
    let mut d = Document::new(100.0, 100.0);
    let layer = d.layers[0].id;
    let look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0)), look);
    d.insert(Some(layer), usize::MAX, square).unwrap();
    let params = json!({"mode": "normal", "opacity": 100, "x": 20, "y": 10, "blur": 0, "color": "#000000"});
    let shadow = vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true };
    Arc::make_mut(&mut d.layers[0]).appearance.effects.push(shadow);
    let native = vectorcraft_format::save(&d, false);
    let opts = vectorcraft_svg::ExportOptions { preserve_editing: true, ..Default::default() };
    let svg = vectorcraft_svg::export_full(&d, &opts, Some(&native)).svg;

    let mut s = session();
    for extra in [json!({}), json!({"crop": "bounding"})] {
        let (w, h) = info_size(&mut s, "shadow.svg", svg.as_bytes(), extra.clone());
        assert!(w > 49.0 && h > 39.0, "{extra}: {w} x {h}");
    }
    let (w, h) = info_size(&mut s, "shadow.vectorcraft", &vectorcraft_format::save_file(&d), json!({"crop": "bounding"}));
    assert!(close(w, 30.0) && close(h, 30.0), "{w} x {h}");
}

/// Guides and template sublayers stay out of the group that takes the place of a knockout layer, as
/// they do for other layers: an SVG saved with its editing data brings them back.
#[test]
fn a_placed_knockout_layer_leaves_its_guides_and_template_sublayers_out() {
    let mut d = Document::new(100.0, 100.0);
    let layer = d.layers[0].id;
    let square = |d: &mut Document, inset: f64| {
        let look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        Node::path(d.alloc_id(), shapes::rectangle(Rect::new(inset, inset, 100.0 - inset, 100.0 - inset)), look)
    };
    let sublayer = Node::layer(d.alloc_id(), "Sublayer", LayerColor::Preset(0));
    let mut template = Node::layer(d.alloc_id(), "Template", LayerColor::Preset(0));
    if let NodeKind::Layer { template, .. } = &mut template.kind {
        *template = true;
    }
    let sublayer = d.insert(Some(layer), usize::MAX, sublayer).unwrap();
    let template = d.insert(Some(layer), usize::MAX, template).unwrap();
    for (parent, inset) in [(layer, 10.0), (sublayer, 25.0), (template, 5.0)] {
        let art = square(&mut d, inset);
        d.insert(Some(parent), 0, art).unwrap();
    }
    for parent in [layer, sublayer] {
        let mut made = square(&mut d, 40.0);
        if let NodeKind::Path { guide, .. } = &mut made.kind {
            *guide = true;
        }
        d.insert(Some(parent), usize::MAX, made).unwrap();
    }
    Arc::make_mut(&mut d.layers[0]).knockout = Knockout::On;
    let native = vectorcraft_format::save(&d, false);
    let opts = vectorcraft_svg::ExportOptions { preserve_editing: true, ..Default::default() };
    let svg = vectorcraft_svg::export_full(&d, &opts, Some(&native)).svg;

    let mut s = session();
    place(&mut s, "sketch.svg", svg.as_bytes(), json!({"link": false}));
    let (mut groups, mut paths, mut guides) = (vec![], 0, 0);
    s.doc().unwrap().doc.walk(|n| {
        if n.knockout == Knockout::On {
            groups.push(n.children().unwrap().len());
        }
        paths += usize::from(matches!(n.kind, NodeKind::Path { guide: false, .. }));
        guides += usize::from(n.is_guide());
    });
    assert_eq!(groups, [2], "the square and the group of the sublayer: {svg}");
    assert_eq!((paths, guides), (2, 0), "{svg}");
}

/// The group that takes the place of a knockout layer adds a level: art that was as deep as a
/// document allows is merged to fit, with a warning, so that it can still be pasted.
/// `clipboard.importSvg` lists the warning. Import leaves out paths without paint, and a group that
/// takes the layer's setting is part of the layer's group, so the path is painted and the groups
/// have Knockout off.
#[test]
fn grouping_a_knockout_layer_keeps_its_art_within_the_depth_limit() {
    let mut d = Document::new(100.0, 100.0);
    let look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), look);
    for i in 0..vectorcraft_doc::MAX_DEPTH - 2 {
        art = Node::group(d.alloc_id(), vec![art.into()]);
        art.name = Some(format!("Group {i}"));
        art.knockout = Knockout::Off;
    }
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, art).unwrap();
    Arc::make_mut(&mut d.layers[0]).knockout = Knockout::On;
    assert!(!d.too_deep(None), "as deep as allowed");
    let native = vectorcraft_format::save(&d, false);
    let opts = vectorcraft_svg::ExportOptions { preserve_editing: true, ..Default::default() };
    let svg = vectorcraft_svg::export_full(&d, &opts, Some(&native)).svg;
    let mut warnings = vec![];
    crate::cmd::place::group_knockout_layers(&mut d, false, &mut warnings);
    assert!(!d.too_deep(None));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let [group] = d.layers[0].children().unwrap().as_slice() else { panic!("one group") };
    assert!(matches!(group.kind, NodeKind::Group { clip: false, .. }) && group.knockout == Knockout::On, "{group:?}");

    let mut s = session();
    let loaded = s.execute("clipboard.importSvg", &json!({"svg": svg})).unwrap();
    assert_eq!(loaded, json!({"count": 1, "warnings": warnings}));
    s.execute("edit.pasteInPlace", &json!({})).unwrap();
    let pasted = &s.doc().unwrap().doc;
    let (mut knockouts, mut paths) = (0, 0);
    pasted.walk(|n| {
        knockouts += usize::from(n.knockout == Knockout::On);
        paths += usize::from(matches!(n.kind, NodeKind::Path { .. }));
    });
    assert_eq!((knockouts, paths), (1, 1));
    assert!(!pasted.too_deep(None));
}

/// The objects of a layer arrive without the layer's lock, and pasting takes those of hidden layers
/// too, visible: so does the group that takes the place of a knockout layer. Place leaves a hidden
/// layer out, so its objects stay as they are.
#[test]
fn the_group_of_a_hidden_or_locked_knockout_layer_arrives_as_other_objects_do() {
    for (visible, placed, grouped) in [(true, true, true), (true, false, true), (false, true, false), (false, false, true)] {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        for inset in [10.0, 25.0] {
            let path = shapes::rectangle(Rect::new(inset, inset, 100.0 - inset, 100.0 - inset));
            let n = Node::path(d.alloc_id(), path, Appearance::default());
            d.insert(Some(layer), usize::MAX, n).unwrap();
        }
        let l = Arc::make_mut(&mut d.layers[0]);
        (l.knockout, l.visible, l.locked) = (Knockout::On, visible, true);
        crate::cmd::place::group_knockout_layers(&mut d, placed, &mut vec![]);
        let art: Vec<_> = d.layers[0].children().unwrap().iter().map(|n| (n.knockout, n.visible, n.locked)).collect();
        let want = if grouped { vec![(Knockout::On, true, false)] } else { vec![(Knockout::Neutral, true, false); 2] };
        assert_eq!(art, want, "visible {visible}, placed {placed}");
    }
}

/// Place puts the group that takes the place of a knockout layer in one more group: art one level
/// short of the depth limit, which would then be past it, is merged with a warning, not refused.
#[test]
fn a_knockout_layer_nested_near_the_depth_limit_is_placed() {
    let mut d = Document::new(100.0, 100.0);
    let look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), look);
    for _ in 0..vectorcraft_doc::MAX_DEPTH - 3 {
        art = Node::group(d.alloc_id(), vec![art.into()]);
    }
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, art).unwrap();
    Arc::make_mut(&mut d.layers[0]).knockout = Knockout::On;
    let native = vectorcraft_format::save(&d, false);
    let opts = vectorcraft_svg::ExportOptions { preserve_editing: true, ..Default::default() };
    let svg = vectorcraft_svg::export_full(&d, &opts, Some(&native)).svg;

    let mut s = session();
    let placed = s.execute("file.place", &file("deep.svg", svg.as_bytes())).unwrap();
    let warnings = placed["warnings"].as_array().unwrap();
    assert_eq!(warnings.iter().filter(|w| **w == json!(vectorcraft_doc::depth::merged_note())).count(), 1, "{warnings:?}");
    let doc = &s.doc().unwrap().doc;
    let (mut knockouts, mut paths) = (0, 0);
    doc.walk(|n| {
        knockouts += usize::from(n.knockout == Knockout::On);
        paths += usize::from(matches!(n.kind, NodeKind::Path { .. }));
    });
    assert_eq!((doc.too_deep(None), knockouts, paths), (false, 1, 1));
}

/// A session with a rectangle in a group, both by id.
fn session_with_a_group() -> (Session, Value, Value) {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let group = top_children(&s)[0].clone();
    let square = group.children().unwrap()[0].id;
    (s, json!(group.id.0), json!(square.0))
}

/// Art that fits at the top level is one level deeper in a group, isolated or holding the object
/// Replace swaps: it is merged there with a warning, not refused.
#[test]
fn a_knockout_layer_is_placed_in_a_group_within_the_depth_limit() {
    let mut d = Document::new(100.0, 100.0);
    let look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), look);
    for _ in 0..vectorcraft_doc::MAX_DEPTH - 4 {
        art = Node::group(d.alloc_id(), vec![art.into()]);
    }
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, art).unwrap();
    Arc::make_mut(&mut d.layers[0]).knockout = Knockout::On;
    let native = vectorcraft_format::save(&d, false);
    let opts = vectorcraft_svg::ExportOptions { preserve_editing: true, ..Default::default() };
    let svg = vectorcraft_svg::export_full(&d, &opts, Some(&native)).svg;

    for (how, merged) in [("top level", 0), ("isolated", 1), ("replace", 1)] {
        let (mut s, group, square) = session_with_a_group();
        let extra = match how {
            "top level" => json!({}),
            "isolated" => {
                s.execute("object.isolate", &json!({"id": group})).unwrap();
                json!({})
            }
            _ => {
                s.execute("select.set", &json!({"ids": [square]})).unwrap();
                json!({"replace": true})
            }
        };
        let placed = place(&mut s, "deep.svg", svg.as_bytes(), extra);
        let warnings = placed["warnings"].as_array().unwrap();
        assert_eq!(warnings.iter().filter(|w| **w == json!(vectorcraft_doc::depth::merged_note())).count(), merged, "{how}: {warnings:?}");
        let art = node(&s, &placed["ids"][0]);
        let (mut knockouts, mut paths) = (0, 0);
        art.walk(&mut |n| {
            knockouts += usize::from(n.knockout == Knockout::On);
            paths += usize::from(matches!(n.kind, NodeKind::Path { .. }));
        });
        let doc = &s.doc().unwrap().doc;
        assert_eq!((doc.too_deep(None), knockouts, paths), (false, 1, 1), "{how}");
        assert_eq!(doc.ancestry(art.id).unwrap().len(), 2 + merged, "{how}");
    }
}

/// The group that takes the place of a knockout layer, the group Place makes and the group it goes
/// into count for how deep the art of a symbol draws: an instance too deep there is left out with a
/// warning, and the rest is placed. With nothing else in the art, Place fails and changes nothing.
#[test]
fn a_symbol_a_placed_knockout_layer_draws_too_deep_is_left_out() {
    use vectorcraft_doc::{MAX_DEPTH, Symbol, depth};
    // In the file the instance is 2 deep, placed at the top level 4 and in a group 5.
    for (height, in_group, kept, alone) in
        [(124, false, 1, false), (125, false, 0, false), (123, true, 1, false), (124, true, 0, false), (125, false, 0, true), (124, true, 0, true)]
    {
        let mut d = Document::new(100.0, 100.0);
        let look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        let path = |d: &mut Document| Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), look.clone());
        let instance =
            |d: &mut Document, i: usize| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: format!("s{i}"), xf: Default::default() });
        // Four symbols, each holding the next: three 31 deep and the last as deep as is left.
        for i in 0..4 {
            let (mut art, groups) = if i < 3 { (instance(&mut d, i + 1), 30) } else { (path(&mut d), height - 3 * 31 - 1) };
            assert!(groups < MAX_DEPTH);
            for _ in 0..groups {
                art = Node::group(d.alloc_id(), vec![art.into()]);
            }
            d.symbols.push(Symbol { name: format!("s{i}"), art: art.into(), dynamic: false });
        }
        let layer = d.layers[0].id;
        if !alone {
            let square = path(&mut d);
            d.insert(Some(layer), usize::MAX, square).unwrap();
        }
        let top = instance(&mut d, 0);
        d.insert(Some(layer), usize::MAX, top).unwrap();
        Arc::make_mut(&mut d.layers[0]).knockout = Knockout::On;
        assert!(!d.too_deep(None), "the file is within the limit");
        let native = vectorcraft_format::save(&d, false);
        let opts = vectorcraft_svg::ExportOptions { preserve_editing: true, ..Default::default() };
        let svg = vectorcraft_svg::export_full(&d, &opts, Some(&native)).svg;

        let (mut s, group, _) = session_with_a_group();
        if in_group {
            s.execute("object.isolate", &json!({"id": group})).unwrap();
        }
        if alone {
            let before = Arc::clone(&s.doc().unwrap().doc);
            let error = s.execute("file.place", &file("symbols.svg", svg.as_bytes())).unwrap_err();
            assert!(Arc::ptr_eq(&before, &s.doc().unwrap().doc), "{error}");
            continue;
        }
        let placed = place(&mut s, "symbols.svg", svg.as_bytes(), json!({}));
        let what = format!("{height} deep, in a group: {in_group}: {}", placed["warnings"]);
        let warned = placed["warnings"].as_array().unwrap().iter().filter(|w| **w == json!(depth::symbols_note())).count();
        let (mut paths, mut instances) = (0, 0);
        node(&s, &placed["ids"][0]).walk(&mut |n| {
            paths += usize::from(matches!(n.kind, NodeKind::Path { .. }));
            instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. }));
        });
        assert_eq!((warned, paths, instances), (1 - kept, 1, kept), "{what}");
        assert!(!s.doc().unwrap().doc.too_deep(None), "{what}");
    }
}
