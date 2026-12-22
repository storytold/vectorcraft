//! Clipboard flavours (M4.57): PNG, PDF and plain text out; bitmaps, plain text and PDF in; the
//! Clipboard Handling preferences.

use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_doc::{NodeKind, TextObject};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

use crate::cmd::clipboard::{AI, AICB, BITMAP, EMF, EPS, FILE_HEAD, PASTE_ORDER, PDF, PNG, SVG, TEXT, file_flavour};
use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// A red 40 × 40 pt square, copied.
fn copy_red_square(s: &mut Session) {
    let id = run(s, "shape.rectangle", json!({"x": 10, "y": 20, "width": 40, "height": 40}))["id"].clone();
    run(s, "paint.setFill", json!({"color": "#ff0000"}));
    run(s, "paint.setStroke", json!({"none": true}));
    run(s, "select.set", json!({"ids": [id]}));
    run(s, "edit.copy", json!({}));
}

fn copy_text(s: &mut Session, texts: &[&str]) {
    let ids: Vec<Value> =
        texts.iter().enumerate().map(|(i, t)| run(s, "text.create", json!({"x": 20, "y": 40 + 30 * i, "text": t}))["id"].clone()).collect();
    run(s, "select.set", json!({ "ids": ids }));
    run(s, "edit.copy", json!({}));
}

fn decode(v: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()
}

/// The pasted objects (the selection after a paste).
fn pasted(s: &Session) -> Vec<vectorcraft_doc::Node> {
    let st = s.doc().unwrap();
    st.selection.objects.iter().map(|id| st.doc.node(*id).unwrap().clone()).collect()
}

fn text_of(n: &vectorcraft_doc::Node) -> &TextObject {
    match &n.kind {
        NodeKind::Text(t) => t,
        k => panic!("not type: {k:?}"),
    }
}

#[test]
fn exported_png_of_a_red_square_is_red() {
    let mut s = session();
    assert!(run(&mut s, "clipboard.exportPng", json!({}))["dataBase64"].is_null(), "nothing copied");
    copy_red_square(&mut s);
    let r = run(&mut s, "clipboard.exportPng", json!({"scale": 2}));
    assert_eq!((r["width"].as_u64(), r["height"].as_u64()), (Some(80), Some(80)));
    let img = craft_image_codecs::decode(&decode(&r))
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
        .unwrap()
        .to_rgba8();
    assert_eq!(img.dimensions(), (80, 80));
    assert_eq!(img.get_pixel(40, 40).0, [255, 0, 0, 255]);
    assert_eq!(img.get_pixel(2, 77).0, [255, 0, 0, 255], "cropped to the square");
    for bad in [json!({"scale": 0}), json!({"scale": -1}), json!({"scale": 65})] {
        assert!(s.execute("clipboard.exportPng", &bad).is_err(), "{bad}");
    }
}

#[test]
fn exported_pdf_pastes_back_as_vectors() {
    let mut s = session();
    assert!(run(&mut s, "clipboard.exportPdf", json!({}))["dataBase64"].is_null());
    copy_red_square(&mut s);
    let pdf = run(&mut s, "clipboard.exportPdf", json!({}));
    assert!(decode(&pdf).starts_with(b"%PDF"));
    // Plain PDF: no native document inside (the default PDF preset embeds one).
    let has_native = |b: &[u8]| b.windows(13).any(|w| w == b"/EmbeddedFile");
    assert!(!has_native(&decode(&pdf)));
    let saved = run(&mut s, "document.exportPdf", json!({}));
    assert!(has_native(&decode(&saved)), "the check finds the native document");
    let mut t = session();
    let r = run(&mut t, "clipboard.importPdf", json!({"dataBase64": pdf["dataBase64"], "center": [200, 150]}));
    assert!(r["count"].as_u64().unwrap() >= 1, "{r}");
    run(&mut t, "edit.pasteInPlace", json!({}));
    let st = t.doc().unwrap();
    let b = st.doc.bounds_of(&st.selection.in_paint_order(&st.doc), false).unwrap();
    assert!((b.center().x - 200.0).abs() < 0.5 && (b.center().y - 150.0).abs() < 0.5, "{b:?}");
    assert!((b.width() - 40.0).abs() < 0.5 && (b.height() - 40.0).abs() < 0.5, "{b:?}");
    let mut red = false;
    for n in pasted(&t) {
        n.walk(&mut |c| red |= c.appearance.fill_paint().color().is_some_and(|c| c.to_hex() == "#ff0000"));
    }
    assert!(red, "the square keeps its red fill");
    assert!(t.execute("clipboard.importPdf", &json!({"dataBase64": vectorcraft_format::base64_encode(b"not a pdf")})).is_err());
    assert!(t.execute("clipboard.importPdf", &json!({})).is_err());
}

#[test]
fn the_png_and_pdf_say_when_an_image_or_a_font_is_missing() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let warnings = |r: &Value| -> Vec<String> { r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).map(str::to_string).collect() };
    let mut s = session();
    copy_red_square(&mut s);
    assert_eq!(run(&mut s, "clipboard.exportPng", json!({}))["warnings"], json!([]));
    assert_eq!(run(&mut s, "clipboard.exportPdf", json!({}))["warnings"], json!([]));
    // Type in a family that isn't installed: the PNG and the PDF each name it.
    let text = run(&mut s, "text.create", json!({"x": 5, "y": 20, "text": "Ab", "font": "Nonexistent Sans Probe"}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [text]}));
    run(&mut s, "edit.copy", json!({}));
    let png = warnings(&run(&mut s, "clipboard.exportPng", json!({})));
    assert!(png.iter().any(|w| w.contains("Nonexistent Sans Probe")), "{png:?}");
    let pdf = warnings(&run(&mut s, "clipboard.exportPdf", json!({})));
    assert!(pdf.iter().any(|w| w.contains("Nonexistent Sans Probe")), "{pdf:?}");
    // Copy's formats carry the notes of both, each once.
    let (flavours, notes) = s.clipboard.flavours_with_warnings(false, true, false);
    assert_eq!(flavours.iter().map(|f| f.mime).collect::<Vec<_>>(), [TEXT, PDF, PNG]);
    for w in png.iter().chain(&pdf) {
        assert_eq!(notes.iter().filter(|n| *n == w).count(), 1, "{w} in {notes:?}");
    }
    // An image the renderer can't decode: the PNG leaves it out and says so.
    let image = crate::tests_menucmds::place_undecodable_png(&mut s);
    run(&mut s, "select.set", json!({"ids": [image.0]}));
    run(&mut s, "edit.copy", json!({}));
    assert_eq!(warnings(&run(&mut s, "clipboard.exportPng", json!({}))), [NOTE]);
    let (flavours, notes) = s.clipboard.flavours_with_warnings(false, false, false);
    assert_eq!(flavours.iter().map(|f| f.mime).collect::<Vec<_>>(), [PNG]);
    assert_eq!(notes, [NOTE]);
}

#[test]
fn import_image_then_paste_gives_an_image() {
    let mut s = session();
    copy_red_square(&mut s);
    let png = run(&mut s, "clipboard.exportPng", json!({}));
    let r = run(&mut s, "clipboard.importImage", json!({"dataBase64": png["dataBase64"], "mime": "image/png", "center": [100, 100]}));
    assert_eq!((r["count"].as_u64(), r["pixelWidth"].as_u64(), r["width"].as_f64()), (Some(1), Some(40), Some(40.0)));
    let r = run(&mut s, "edit.paste", json!({"center": [300, 200]}));
    assert_eq!(r["ids"].as_array().unwrap().len(), 1);
    let n = &pasted(&s)[0];
    let NodeKind::Image(im) = &n.kind else { panic!("not an image: {:?}", n.kind) };
    assert!(im.link.is_none(), "embedded");
    assert!(s.doc().unwrap().doc.images.contains_key(&im.key), "the blob came along");
    let b = n.geometric_bounds().unwrap();
    assert!((b.center().x - 300.0).abs() < 1e-6 && (b.center().y - 200.0).abs() < 1e-6 && (b.width() - 40.0).abs() < 1e-6, "{b:?}");
    // Not a bitmap.
    assert!(s.execute("clipboard.importImage", &json!({"dataBase64": png["dataBase64"], "mime": "image/svg+xml"})).is_err());
    assert!(s.execute("clipboard.importImage", &json!({"dataBase64": vectorcraft_format::base64_encode(b"hello")})).is_err());
    assert!(s.execute("clipboard.importImage", &json!({"dataBase64": "!!"})).is_err());
}

/// An image read apart from the session (off the UI thread in the desktop app) loads as
/// `clipboard.importImage` loads its bytes: the same reply and clipboard, and the same errors.
#[test]
fn an_image_read_apart_loads_as_import_image_loads_it() {
    let mut bmp = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbImage::from_pixel(30, 20, image::Rgb([200, 40, 40]))).into();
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
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Bmp, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| bmp.extend_from_slice(&__b))
    }
    .unwrap();
    let (mut at_once, mut apart) = (session(), session());
    let p = json!({"mime": "image/bmp", "center": [100, 80]});
    let mut with_data = p.clone();
    with_data["dataBase64"] = json!(vectorcraft_format::base64_encode(&bmp));
    let r = run(&mut at_once, "clipboard.importImage", with_data);
    let read = crate::cmd::clipboard::read_image(&bmp).unwrap();
    assert_eq!(apart.import_image_read(read, &p).unwrap(), r);
    assert_eq!(apart.clipboard, at_once.clipboard);
    assert!(apart.image_hand_off.is_none());
    // Errors: bytes that aren't a picture, and a type that isn't a bitmap.
    let not_a_picture = at_once.execute("clipboard.importImage", &json!({"dataBase64": vectorcraft_format::base64_encode(b"hello")})).unwrap_err();
    assert_eq!(crate::cmd::clipboard::read_image(b"hello").err().map(|e| e.to_string()), Some(not_a_picture.to_string()));
    let read = crate::cmd::clipboard::read_image(&bmp).unwrap();
    let svg = apart.import_image_read(read, &json!({"mime": SVG})).unwrap_err();
    assert!(svg.to_string().contains("isn't a bitmap"), "{svg}");
    assert!(apart.image_hand_off.is_none() && apart.clipboard == at_once.clipboard, "nothing loaded");
}

/// A pasted PNG cut to half its length (a copied file still downloading) has a header but not
/// all its pixels: importing it is an error, and the clipboard keeps what it held.
#[test]
fn a_bitmap_whose_pixels_cant_be_read_is_not_pasted() {
    let mut s = session();
    copy_red_square(&mut s);
    let held = s.clipboard.clone();
    let cut = crate::tests_links::cut_png(600, 300);
    let e = s.execute("clipboard.importImage", &json!({"dataBase64": vectorcraft_format::base64_encode(&cut), "mime": "image/png"})).unwrap_err();
    assert!(e.to_string().ends_with("the image's pixels can't be read"), "{e}");
    assert_eq!(crate::cmd::clipboard::read_image(&cut).err().map(|e| e.to_string()), Some(e.to_string()));
    assert_eq!(s.clipboard.nodes, held.nodes);
}

/// The pixels `clipboard.importImage` decodes to check a pasted bitmap are kept in the renderers'
/// image store, so the first render of the pasted image draws them without decoding it again.
#[test]
fn a_pasted_bitmap_is_drawn_without_decoding_it_again() {
    // The image has pixels no other test uses, since every test shares the image store.
    let img = image::RgbImage::from_fn(300, 200, |x, y| image::Rgb([(x % 253) as u8, (y % 233) as u8, 17]));
    let mut png = vec![];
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
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let mut s = session();
    run(&mut s, "clipboard.importImage", json!({"dataBase64": vectorcraft_format::base64_encode(&png), "mime": "image/png"}));
    run(&mut s, "edit.paste", json!({}));
    let n = &pasted(&s)[0];
    let NodeKind::Image(im) = &n.kind else { panic!("not an image: {:?}", n.kind) };
    let d = s.doc().unwrap().doc.clone();
    assert!(vectorcraft_render::image_cached(&d.images[&im.key]), "kept before it is drawn");
    let decodes = vectorcraft_render::image_decodes();
    let r = vectorcraft_render::Renderer::new().render(&d, 400, 300, craft_geom::Affine::IDENTITY, &Default::default());
    assert_eq!(vectorcraft_render::image_decodes(), decodes, "drawn without a decode");
    let at = im.xf * Point::new(150.0, 100.0);
    let px = r.pixel(at.x as u32, at.y as u32);
    assert!(px[3] > 0 && px[2] < 100, "the image is drawn at its middle: {px:?}");
}

#[test]
fn copied_svgz_files_paste_as_svg() {
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"40\" height=\"40\"><rect width=\"40\" height=\"40\" fill=\"#ff0000\"/></svg>";
    let svgz = vectorcraft_svg::compress(svg);
    let of = |name: &str, bytes: &[u8]| file_flavour(name, &bytes[..bytes.len().min(FILE_HEAD)], &PASTE_ORDER);
    assert_eq!(of("art.svgz", &svgz), Some(SVG));
    assert_eq!(of("art.gz", &svgz), Some(SVG), "the content tells");
    assert_eq!(file_flavour("art.svgz", &svgz, &[BITMAP]), None);
    // A file larger than FILE_HEAD: the head is a gzip stream cut short.
    let mut seed = 1u32;
    let mut big = String::from("<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\">");
    for _ in 0..2000 {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        big += &format!("<circle cx=\"{}\" cy=\"{}\" r=\"{}\"/>", seed >> 20, (seed >> 8) & 0xfff, seed & 0xff);
    }
    big += "</svg>";
    // UTF-16 after a byte order mark, as SVG Options' UTF-16 encoding writes it.
    let utf16 =
        |text: &str, unit: fn(u16) -> [u8; 2], bom: [u8; 2]| -> Vec<u8> { bom.into_iter().chain(text.encode_utf16().flat_map(unit)).collect() };
    assert_eq!(of("be.svgz", &vectorcraft_svg::compress_bytes(&utf16(svg, u16::to_be_bytes, [0xfe, 0xff]))), Some(SVG));
    assert_eq!(of("le.svgz", &vectorcraft_svg::compress_bytes(&utf16(svg, u16::to_le_bytes, [0xff, 0xfe]))), Some(SVG));
    // Stored without compression, the head unpacks to fewer than FILE_HEAD bytes (an odd number)
    // before it ends.
    let stored = |bytes: &[u8]| {
        let mut gz = flate2::write::GzEncoder::new(vec![], flate2::Compression::none());
        std::io::Write::write_all(&mut gz, bytes).unwrap();
        gz.finish().unwrap()
    };
    assert_eq!(of("stored.svgz", &stored(big.as_bytes())), Some(SVG));
    assert_eq!(of("stored16.svgz", &stored(&utf16(&big, u16::to_be_bytes, [0xfe, 0xff]))), Some(SVG));
    let big = vectorcraft_svg::compress(&big);
    assert!(big.len() > 2 * FILE_HEAD, "{}", big.len());
    assert_eq!(of("big.svgz", &big), Some(SVG));
    // Other gzip data, whole or cut short, pastes as nothing.
    let notes = vectorcraft_svg::compress("plain text, not SVG");
    assert_eq!(of("notes.txt.gz", &notes), None);
    assert_eq!(of("notes.svgz", &notes), None);
    let mut text = String::new();
    for i in 0..3000 {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        text += &format!("line {i}: {seed}\n");
    }
    let text = vectorcraft_svg::compress(&text);
    assert!(text.len() > FILE_HEAD, "{}", text.len());
    assert_eq!(of("log.gz", &text), None);
    // Cut within the gzip header (10 bytes) or at its end: nothing unpacks.
    for cut in [2, 5, 10] {
        assert_eq!(of("art.svgz", &svgz[..cut]), None, "{cut} bytes");
    }
    // The SVG flavor's command reads the SVGZ bytes: the red square pastes.
    let mut s = session();
    let r = run(&mut s, "clipboard.importSvg", json!({"dataBase64": vectorcraft_format::base64_encode(&svgz), "center": [200, 150]}));
    assert_eq!(r["count"], 1, "{r}");
    run(&mut s, "edit.paste", json!({}));
    let n = &pasted(&s)[0];
    assert_eq!(n.appearance.fill_paint().color().map(|c| c.to_hex()).as_deref(), Some("#ff0000"));
    let b = n.geometric_bounds().unwrap();
    assert!((b.width() - 40.0).abs() < 1e-6 && (b.height() - 40.0).abs() < 1e-6, "{b:?}");
}

#[test]
fn copied_files_paste_by_their_content() {
    let mut s = session();
    copy_red_square(&mut s);
    let png = decode(&run(&mut s, "clipboard.exportPng", json!({})));
    let pdf = decode(&run(&mut s, "clipboard.exportPdf", json!({})));
    let mut jpeg = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbImage::new(2, 2)).into();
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
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Jpeg, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| jpeg.extend_from_slice(&__b))
    }
    .unwrap();
    let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"4\" height=\"4\"/></svg>";
    let of = |name: &str, bytes: &[u8]| file_flavour(name, &bytes[..bytes.len().min(FILE_HEAD)], &PASTE_ORDER);
    assert_eq!(of("red.png", &png), Some(PNG));
    // The content tells, whatever the name says; bitmaps keep their own type.
    assert_eq!(of("photo.txt", &jpeg), Some("image/jpeg"));
    assert_eq!(of("art.svg", svg), Some(SVG));
    assert_eq!(of("doc.pdf", &pdf), Some(PDF));
    // Files that aren't art paste as nothing (not as their path).
    assert_eq!(of("notes.txt", b"hello"), None);
    assert_eq!(of("archive.zip", b"PK\x03\x04"), None);
    // Only what was asked for.
    assert_eq!(file_flavour("red.png", &png, &[TEXT, SVG]), None);
    assert_eq!(file_flavour("art.svg", svg, &[BITMAP]), None);
}

#[test]
fn copied_ai_files_paste_as_the_pdf_or_postscript_inside() {
    let mut s = session();
    copy_red_square(&mut s);
    let pdf = decode(&run(&mut s, "clipboard.exportPdf", json!({})));
    let ps = b"%!PS-Adobe-3.0\n%%BoundingBox: 0 0 40 40\n%%EndComments\n1 0 0 setrgbcolor\nnewpath 0 0 moveto 40 0 lineto 40 40 lineto closepath fill\nshowpage\n";
    let of = |name: &str, bytes: &[u8]| file_flavour(name, &bytes[..bytes.len().min(FILE_HEAD)], &PASTE_ORDER);
    for name in ["art.ai", "art.ait", "ART.AI"] {
        // Asked for as PDF; Paste reads it from its editing data (tests_aiimport).
        assert_eq!(of(name, &pdf), Some(AI), "{name}");
        assert_eq!(of(name, ps), Some(EPS), "{name}");
    }
    // Neither PDF nor PostScript: nothing to paste, whatever the name says.
    assert_eq!(of("art.ai", b"hello"), None);
    // Only what was asked for.
    assert_eq!(file_flavour("art.ai", &pdf, &[EPS]), None);
    assert_eq!(file_flavour("art.ait", ps, &[PDF]), None);
    // clipboard.importEps, the EPS flavor's command, reads the PostScript.
    let r = run(&mut s, "clipboard.importEps", json!({"dataBase64": vectorcraft_format::base64_encode(ps)}));
    assert_eq!(r["count"], 1, "{r}");
}

#[test]
fn import_text_then_paste_gives_point_text() {
    let mut s = session();
    let r = run(&mut s, "clipboard.importText", json!({"text": "Hello\r\nworld\r\n"}));
    assert_eq!(r["count"], 1);
    run(&mut s, "edit.paste", json!({"center": [200, 150]}));
    let n = &pasted(&s)[0];
    let t = text_of(n);
    assert!(matches!(t.kind, vectorcraft_doc::TextKind::Point));
    assert_eq!(t.plain_text(), "Hello\nworld");
    let b = n.geometric_bounds().unwrap();
    assert!((b.center().x - 200.0).abs() < 1.0 && (b.center().y - 150.0).abs() < 1.0, "{b:?}");
    for bad in [json!({}), json!({"text": " \n\n"}), json!({"text": "x".repeat((1 << 20) + 1)})] {
        assert!(s.execute("clipboard.importText", &bad).is_err());
    }
}

#[test]
fn spreadsheet_cells_paste_as_a_table_of_type_over_gridlines() {
    let mut s = session();
    // As Excel puts three rows of two columns on the clipboard, an empty cell included.
    let r = run(&mut s, "clipboard.importText", json!({"text": "Fruit\tQty\r\nApples\t3\r\nPears\t\r\n"}));
    assert_eq!((r["count"].clone(), r["rows"].clone(), r["columns"].clone()), (json!(1), json!(3), json!(2)));
    run(&mut s, "edit.paste", json!({"center": [200, 150]}));
    let first = pasted(&s);
    assert_eq!(first.len(), 1);
    let table = &first[0];
    assert_eq!(table.name.as_deref(), Some("Table"));
    let kids = table.children().unwrap();
    let grid = &kids[0];
    assert_eq!(grid.name.as_deref(), Some("Gridlines"));
    assert_eq!(grid.children().unwrap().len(), 4 + 3, "four row lines, three column lines");
    // One type object a cell that holds text, each inside its own cell.
    let cells: Vec<_> = kids[1..].iter().map(|n| (text_of(n).plain_text(), n.geometric_bounds().unwrap())).collect();
    let texts: Vec<&str> = cells.iter().map(|(t, _)| t.as_str()).collect();
    assert_eq!(texts, ["Fruit", "Qty", "Apples", "3", "Pears"]);
    let at = |t: &str| cells.iter().find(|c| c.0 == t).unwrap().1;
    assert!(at("Qty").x0 > at("Apples").x1, "the second column starts past the widest of the first");
    assert!((at("Qty").x0 - at("3").x0).abs() < 1e-6 && (at("Fruit").x0 - at("Pears").x0).abs() < 1e-6, "columns line up");
    assert!(at("Apples").y0 > at("Fruit").y1 && at("Pears").y0 > at("Apples").y1, "rows go down: {cells:?}");
    let b = table.geometric_bounds().unwrap();
    assert!((b.center().x - 200.0).abs() < 1.0 && (b.center().y - 150.0).abs() < 1.0, "{b:?}");
    // table: false, and text that isn't a spreadsheet's, paste as one point type object.
    for (text, table) in [("a\tb\nc\td", json!(false)), ("\tindented\n\tcode", Value::Null), ("x\ty\nz", Value::Null)] {
        run(&mut s, "clipboard.importText", json!({"text": text, "table": table}));
        run(&mut s, "edit.paste", json!({}));
        let p = pasted(&s);
        assert_eq!((p.len(), text_of(&p[0]).plain_text()), (1, text.to_string()), "{text:?}");
    }
    assert!(s.execute("clipboard.importText", &json!({"text": "a\tb", "table": "yes"})).is_err());
}

#[test]
fn type_only_copies_offer_their_text() {
    let mut s = session();
    assert!(run(&mut s, "clipboard.exportText", json!({}))["text"].is_null());
    copy_text(&mut s, &["One", "Two"]);
    assert_eq!(run(&mut s, "clipboard.exportText", json!({}))["text"], "One\nTwo");
    // A group of type is type.
    run(&mut s, "object.group", json!({}));
    run(&mut s, "edit.copy", json!({}));
    assert_eq!(run(&mut s, "clipboard.exportText", json!({}))["text"], "One\nTwo");
    // Type with a path is not.
    copy_red_square(&mut s);
    run(&mut s, "select.all", json!({}));
    run(&mut s, "edit.copy", json!({}));
    assert!(run(&mut s, "clipboard.exportText", json!({}))["text"].is_null());
}

/// Art too large to fit the clipboard's PNG side at the encoder's smallest scale gets no PNG,
/// instead of a picture hundreds of megabytes large.
#[test]
fn copy_leaves_out_the_png_of_art_too_large_to_scale_down() {
    let mut s = session();
    let id = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 1_000_000, "height": 1_000_000}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [id]}));
    run(&mut s, "edit.copy", json!({}));
    assert!(!s.clipboard.flavour_types(false, false, false).contains(&PNG), "not offered either");
    let (flavours, notes) = s.clipboard.flavours_with_warnings(false, false, false);
    assert!(flavours.iter().all(|f| f.mime != PNG));
    assert!(notes.iter().any(|n| n.contains("too large to copy as a picture")), "{notes:?}");
    // Art that fits at that scale still gets its PNG, at most 4096 pixels a side.
    let id = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 200_000, "height": 100}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [id]}));
    run(&mut s, "edit.copy", json!({}));
    let png = s.clipboard.flavours(false, false, false).into_iter().find(|f| f.mime == PNG).expect("a PNG");
    let img = craft_image_codecs::decode(&png.data)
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
    assert!(img.width() <= 4096 && img.height() <= 4096, "{}x{}", img.width(), img.height());
}

#[test]
fn copy_offers_flavours_by_the_preferences() {
    let mut s = session();
    assert!(s.clipboard_flavours().is_empty());
    assert_eq!(run(&mut s, "clipboard.flavours", json!({}))["flavours"], json!([]));
    copy_red_square(&mut s);
    let mimes = |s: &Session| s.clipboard_flavours().iter().map(|f| f.mime).collect::<Vec<_>>();
    // Defaults: Include SVG Code on, PDF on.
    assert_eq!(mimes(&s), [TEXT, SVG, PDF, PNG]);
    assert_eq!(run(&mut s, "clipboard.flavours", json!({}))["flavours"], json!([TEXT, SVG, PDF, PNG]));
    let f = s.clipboard_flavours();
    assert!(String::from_utf8_lossy(&f[0].data).contains("<svg") && f[0].data == f[1].data);
    assert!(f[2].data.starts_with(b"%PDF"));
    assert!(f[3].data.starts_with(b"\x89PNG"));
    run(&mut s, "prefs.set", json!({"key": "copyAsPdf", "value": false}));
    assert_eq!(mimes(&s), [TEXT, SVG, PNG]);
    run(&mut s, "prefs.set", json!({"values": {"copyAsSvg": false, "copyAsPdf": false}}));
    assert_eq!(mimes(&s), [PNG]);
    // Type only: its text is the plain text, even without SVG.
    copy_text(&mut s, &["Words"]);
    assert_eq!(mimes(&s), [TEXT, PNG]);
    assert_eq!(s.clipboard_flavours()[0].data, b"Words");
    run(&mut s, "prefs.set", json!({"key": "copyAsSvg", "value": true}));
    let f = s.clipboard_flavours();
    assert_eq!((f[0].data.as_slice(), f[1].mime), (b"Words".as_slice(), SVG));
}

/// Where the system clipboard carries enhanced metafiles, Copy offers an EMF of the copied objects
/// after the PDF and before the PNG, and pasting that EMF gives the copied path back, not a picture.
#[test]
fn copy_offers_a_metafile_where_the_system_clipboard_carries_one() {
    let mut s = session();
    copy_red_square(&mut s);
    let mimes = |s: &Session| s.clipboard_flavour_types();
    assert!(!mimes(&s).contains(&EMF), "off by default");
    assert!(!mimes(&s).contains(&AICB));
    s.clipboard_metafile = true;
    run(&mut s, "prefs.set", json!({"key": "copyAsPdf", "value": true}));
    assert_eq!(mimes(&s), [TEXT, SVG, PDF, AICB, EMF, PNG]);
    assert_eq!(run(&mut s, "clipboard.flavours", json!({}))["flavours"], json!([TEXT, SVG, PDF, AICB, EMF, PNG]));
    let emf = s.clipboard_flavours().into_iter().find(|f| f.mime == EMF).expect("an EMF");
    let r = run(&mut s, "clipboard.importEmf", json!({"dataBase64": vectorcraft_format::base64_encode(&emf.data), "center": [200, 150]}));
    assert_eq!(r["count"], 1);
    run(&mut s, "edit.paste", json!({"center": [200, 150]}));
    let pasted = pasted(&s);
    assert_eq!(pasted.len(), 1);
    let node = &pasted[0];
    let (mut paths, mut images) = (0, 0);
    node.walk(&mut |n| match n.kind {
        NodeKind::Path { .. } => paths += 1,
        NodeKind::Image(_) => images += 1,
        _ => {}
    });
    assert_eq!((paths, images), (1, 0), "a path, not a picture");
    let b = node.geometric_bounds().unwrap();
    assert!((b.width() - 40.0).abs() < 0.05 && (b.height() - 40.0).abs() < 0.05, "{b:?}");
}

/// Original synthetic art: a stroked open cubic and a filled ring, grouped away from
/// the origin. Read just the ASCII payload, without any native document alongside it.
#[test]
fn ai3_clipboard_keeps_path_geometry_paint_and_grouping_at_one_to_one() {
    use craft_geom::{BezPath, FillRule, PathData, Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node, NodeId};

    let mut curve = BezPath::new();
    curve.move_to((-80.0, 40.0));
    curve.curve_to((-60.0, 5.0), (-20.0, 70.0), (-8.0, 30.0));
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    let line = Node::path(NodeId(1), PathData::from_bezpath(&curve), Appearance::basic(Paint::None, blue.clone(), 2.5));
    let outer = Node::path(NodeId(2), shapes::rectangle(Rect::new(10.0, 20.0, 50.0, 60.0)), Appearance::default());
    let inner = Node::path(NodeId(3), shapes::ellipse(Rect::new(20.0, 30.0, 40.0, 50.0)), Appearance::default());
    let mut ring = Node::new(NodeId(4), NodeKind::Compound { children: vec![outer.into(), inner.into()], rule: FillRule::EvenOdd });
    let red = Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0));
    ring.appearance = Appearance::basic(red.clone(), Paint::None, 0.0).into();
    let mut s = session();
    s.clipboard_metafile = true;
    s.clipboard.nodes = vec![Node::group(NodeId(5), vec![line.into(), ring.into()])];
    let data = s.clipboard.flavour_data(AICB, || None).0.unwrap();
    assert!(data.is_ascii() && data.starts_with(b"%!PS-") && data.ends_with(b"%%EOF\n"));
    let doc = vectorcraft_eps::import(&data).unwrap().document;
    let group = &doc.layers[0].children().unwrap()[0];
    let NodeKind::Group { children, clip: false } = &group.kind else { panic!("missing group") };
    assert_eq!(children.len(), 2);
    let line = &children[0];
    assert_eq!(line.appearance.stroke_paint().color(), blue.color());
    assert!((line.appearance.stroke().unwrap().width - 2.5).abs() < 0.001);
    let curve = &line.path_data().unwrap().subpaths[0];
    assert!(!curve.closed && curve.anchors.len() == 2);
    let (a, b) = (&curve.anchors[0], &curve.anchors[1]);
    assert!((b.p.x - a.p.x - 72.0).abs() < 0.001 && (b.p.y - a.p.y + 10.0).abs() < 0.001);
    assert!((a.h_out.y - a.p.y + 35.0).abs() < 0.001 && (b.h_in.y - b.p.y - 40.0).abs() < 0.001);
    let ring = &children[1];
    assert_eq!(ring.appearance.fill_paint().color(), red.color());
    let NodeKind::Compound { children, rule: FillRule::EvenOdd } = &ring.kind else { panic!("missing ring") };
    assert_eq!(children.len(), 2);
    assert!(children.iter().all(|n| n.path_data().unwrap().subpaths[0].closed));
    assert!((ring.geometric_bounds().unwrap().x0 - b.p.x - 18.0).abs() < 0.001);
}

#[test]
fn ai3_clipboard_keeps_a_horizontal_path_even_without_a_painted_area() {
    use craft_geom::{BezPath, PathData};
    use vectorcraft_doc::{Appearance, Node, NodeId};

    let mut line = BezPath::new();
    line.move_to((-72.0, 3.0));
    line.line_to((0.0, 3.0));
    let mut s = session();
    s.clipboard_metafile = true;
    s.clipboard.nodes = vec![Node::path(NodeId(1), PathData::from_bezpath(&line), Appearance::default())];
    assert!(s.clipboard_flavour_types().contains(&AICB));
    let data = s.clipboard.flavour_data(AICB, || None).0.unwrap();
    let doc = vectorcraft_eps::import(&data).unwrap().document;
    let path = doc.layers[0].children().unwrap()[0].path_data().unwrap();
    let sp = &path.subpaths[0];
    assert!(!sp.closed && sp.anchors.len() == 2);
    assert!((sp.anchors[1].p.x - sp.anchors[0].p.x - 72.0).abs() < 0.001);
}

#[test]
fn ai3_clipboard_omits_the_whole_format_for_mixed_or_transparent_art() {
    let mut s = session();
    s.clipboard_metafile = true;
    copy_red_square(&mut s);
    assert!(s.clipboard_flavour_types().contains(&AICB));
    let square = s.clipboard.nodes[0].clone();
    copy_text(&mut s, &["Type"]);
    s.clipboard.nodes.push(square.clone());
    assert!(!s.clipboard_flavour_types().contains(&AICB));
    assert!(s.clipboard.flavour_data(AICB, || None).0.is_none());
    s.clipboard.nodes[0] = vectorcraft_doc::Node { opacity: 0.5, ..square };
    assert!(!s.clipboard_flavour_types().contains(&AICB));
    assert!(s.clipboard_flavour_types().contains(&SVG));
}

/// A format listed by clipboard.flavours must also render, and vice versa.
fn legacy_paths_offered(clip: &crate::cmd::clipboard::Clipboard) -> bool {
    let advertised = clip.flavour_types(false, false, true).contains(&AICB);
    assert_eq!(advertised, clip.flavour_data(AICB, || None).0.is_some());
    advertised
}

#[test]
fn ai3_clipboard_does_not_turn_a_compound_shape_into_painted_members() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::{Appearance, Node, NodeId, ShapeMode};

    let square = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), Appearance::default_art());
    let mut hole = Node::path(NodeId(2), shapes::ellipse(Rect::new(10.0, 10.0, 30.0, 30.0)), Appearance::default_art());
    hole.extras_mut().shape_mode = ShapeMode::Subtract;
    let mut clip = crate::cmd::clipboard::Clipboard::default();
    clip.nodes.push(Node::group(NodeId(3), vec![square.into(), hole.into()]));
    assert!(legacy_paths_offered(&clip));
    clip.nodes[0].extras_mut().compound_shape = true;
    assert!(!legacy_paths_offered(&clip));
}

#[test]
fn ai3_clipboard_checks_only_the_spot_names_the_writer_uses() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint, Swatch};
    use vectorcraft_doc::{Appearance, Node, NodeId};

    let mut clip = crate::cmd::clipboard::Clipboard::default();
    let color = Color::lab(50.0, 65.0, 35.0);
    let spot = |name: &str| Swatch { name: name.into(), paint: Paint::solid(color), spot: true, global: true };
    clip.swatches.extend([spot("赤"), spot("Rosé")]);
    let linked = |name: &str| Paint::Solid { color, swatch: Some(name.into()), tint: 1.0 };
    let path = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0));
    clip.nodes.push(Node::path(NodeId(1), path, Appearance::basic(linked("Rosé"), Paint::None, 1.0)));
    assert!(legacy_paths_offered(&clip), "an unrelated swatch cannot veto a representable spot");
    let data = clip.flavour_data(AICB, || None).0.unwrap();
    let doc = vectorcraft_eps::import(&data).unwrap().document;
    assert!(doc.swatch("Rosé").is_some_and(|s| s.spot));
    for (fill, stroke) in [(linked("赤"), Paint::None), (Paint::None, linked("赤"))] {
        clip.nodes[0].appearance = Appearance::basic(fill, stroke, 1.0).into();
        assert!(!legacy_paths_offered(&clip));
    }
    // A named process ink writes just the colour, without the swatch's name.
    clip.swatches[0].spot = false;
    clip.swatches[0].paint = Paint::solid(Color::BLACK);
    let process = Paint::Solid { color: Color::BLACK, swatch: Some("赤".into()), tint: 1.0 };
    clip.nodes[0].appearance = Appearance::basic(process, Paint::None, 1.0).into();
    assert!(legacy_paths_offered(&clip));
}

#[test]
fn ai3_clipboard_refuses_process_lab_and_registration_on_either_paint() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node, NodeId};

    let mut clip = crate::cmd::clipboard::Clipboard::default();
    let path = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0));
    clip.nodes.push(Node::path(NodeId(1), path, Appearance::default_art()));
    assert!(legacy_paths_offered(&clip));
    for paint in [Paint::solid(Color::lab(42.0, 12.0, 7.0)), Paint::registration()] {
        for (fill, stroke) in [(paint.clone(), Paint::None), (Paint::None, paint)] {
            clip.nodes[0].appearance = Appearance::basic(fill, stroke, 2.0).into();
            assert!(!legacy_paths_offered(&clip));
        }
    }
}

/// A PNG of `side` × `side` noise pixels: noise keeps it about `side² × 3` bytes, as a photo.
fn noise_png(side: u32) -> Vec<u8> {
    let mut x: u32 = 0x9e37_79b9;
    let px = (0..side * side * 3)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 24) as u8
        })
        .collect();
    let mut out = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbImage::from_raw(side, side, px).unwrap()).into();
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
    out
}

/// #2213: a placed photo in the plain-text flavour made every paste read megabytes of SVG back
/// through the system clipboard. Past 1 MiB of embedded images the SVG goes out under its own type
/// and the PNG only; a small picture, vector art of any size and type keep their text.
#[test]
fn a_copy_with_a_large_image_offers_no_svg_text() {
    let mut s = session();
    let mimes = |s: &Session| s.clipboard_flavours().iter().map(|f| f.mime).collect::<Vec<_>>();
    for (side, text) in [(700, false), (64, true)] {
        let png = noise_png(side);
        assert_eq!(png.len() > 1 << 20, !text, "{} bytes", png.len());
        run(&mut s, "clipboard.importImage", json!({"dataBase64": vectorcraft_format::base64_encode(&png)}));
        run(&mut s, "edit.paste", json!({}));
        run(&mut s, "edit.copy", json!({}));
        let want: &[&str] = if text { &[TEXT, SVG, PDF, PNG] } else { &[SVG, PDF, PNG] };
        assert_eq!(mimes(&s), want, "{side} px");
        assert_eq!(run(&mut s, "clipboard.flavours", json!({}))["flavours"], json!(want), "{side} px");
        // The SVG still embeds the picture, for apps that read it.
        let svg = s.clipboard_flavours().into_iter().find(|f| f.mime == SVG).unwrap();
        assert!(String::from_utf8_lossy(&svg.data).contains("data:image/png;base64,"));
        run(&mut s, "edit.clear", json!({}));
    }
    // Vector art of more than 1 MiB of SVG keeps its text: only embedded images count.
    let rects: String =
        (0..30_000).map(|i| format!(r##"<rect x="{}.25" y="{}.75" width="3.5" height="3.5" fill="#{:06x}"/>"##, i % 400, i / 100, i * 977)).collect();
    run(&mut s, "clipboard.importSvg", json!({"svg": format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300">{rects}</svg>"#)}));
    run(&mut s, "edit.paste", json!({}));
    run(&mut s, "edit.copy", json!({}));
    let f = s.clipboard_flavours();
    assert!(f[0].mime == TEXT && f[0].data.len() > 1 << 20, "{} bytes of text", f[0].data.len());
}

/// The Type tool pastes the text it copied with its formatting, unless pasted text is kept plain.
fn paste_copied_range(plain: bool) -> f64 {
    let mut s = session();
    let v = ViewInfo::default();
    let id = run(&mut s, "text.create", json!({"x": 100, "y": 100, "text": "Big small", "size": 10}))["id"].clone();
    run(&mut s, "text.setRangeStyle", json!({"id": id, "start": 0, "end": 3, "size": 40}));
    if plain {
        run(&mut s, "prefs.set", json!({"key": "pasteTextFormatting", "value": "plain"}));
    }
    s.select_tool("type", v).unwrap();
    let NodeKind::Text(t) = &s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind else { panic!() };
    let at = t.xf * Point::new(30.0, -3.0);
    for k in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(k, at.x, at.y), v).unwrap();
    }
    s.set_tool_option("select", &json!({"start": 0, "end": 3}));
    let r = run(&mut s, "text.getRange", json!({"id": id, "start": 0, "end": 3}));
    s.set_tool_option("copy", &r["runs"]);
    s.tool_key(ToolKey::End, Mods::default(), v).unwrap();
    s.tool_text("Big", v).unwrap();
    s.tool_key(ToolKey::Escape, Mods::default(), v).unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().clone();
    let t = text_of(&n);
    assert_eq!(t.plain_text(), "Big smallBig");
    t.runs.last().unwrap().style.size
}

#[test]
fn keep_plain_text_preference_drops_pasted_formatting() {
    assert_eq!(paste_copied_range(false), 40.0, "Keep Formatting");
    assert_eq!(paste_copied_range(true), 10.0, "Keep Plain Text");
}

/// #7975: pasted plain text is new type, filled as [Normal Character Style] is, not with the
/// current fill.
#[test]
fn pasted_plain_text_takes_the_normal_character_style_fill() {
    use vectorcraft_color::{Color, Paint};
    let mut s = session();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "clipboard.importText", json!({"text": "Plain"}));
    run(&mut s, "edit.paste", json!({"center": [200, 150]}));
    assert_eq!(text_of(&pasted(&s)[0]).runs[0].style.fill, Paint::solid(Color::BLACK));
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    let attrs = crate::cmd::textstyles::char_attrs(&vectorcraft_doc::CharStyle { fill: blue.clone(), ..Default::default() });
    run(&mut s, "charStyle.setAttrs", json!({"name": "[Normal Character Style]", "attrs": {"fill": attrs["fill"]}}));
    run(&mut s, "clipboard.importText", json!({"text": "Plain"}));
    run(&mut s, "edit.paste", json!({"center": [200, 150]}));
    assert_eq!(text_of(&pasted(&s)[0]).runs[0].style.fill, blue);
}

/// A separated raster carries its spot ink through paste and swatch conflicts.
#[test]
fn separated_raster_pastes_its_spot_plate_and_renames_conflicts() {
    use vectorcraft_doc::separated::{InkPlate, Separated};
    use vectorcraft_doc::{ImageBlob, ImageObject, Node};

    let separated = Separated::new(
        2,
        1,
        vec![
            InkPlate { name: "Black".into(), cmyk: [0.0, 0.0, 0.0, 1.0], data: vec![64, 192] },
            InkPlate { name: "SpotRed".into(), cmyk: [0.0, 1.0, 1.0, 0.0], data: vec![128, 32] },
        ],
    )
    .unwrap();
    let blob = ImageBlob::separated_tiff(&separated, None, &[]).unwrap();
    for conflict in ["blank", "add", "merge", "process"] {
        let mut s = session();
        run(&mut s, "swatch.new", json!({"name": "SpotRed", "color": "#ff0000", "global": true, "spot": true}));
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let id = doc.alloc_id();
        let layer = doc.default_layer().unwrap();
        let key = "ink".to_owned();
        doc.images.insert(key.clone(), blob.clone());
        let node = Node::new(
            id,
            NodeKind::Image(Box::new(ImageObject {
                key,
                width: 2,
                height: 1,
                xf: craft_geom::Affine::scale_non_uniform(40.0, 10.0),
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        );
        doc.insert(Some(layer), 0, node).unwrap();
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        run(&mut s, "edit.copy", json!({}));
        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        if conflict != "blank" {
            run(&mut s, "swatch.new", json!({"name": "SpotRed", "color": "#0000ff", "global": true, "spot": conflict != "process"}));
        }
        let choice = match conflict {
            "blank" => json!({}),
            "process" => json!({"swatchConflict": "merge"}),
            choice => json!({"swatchConflict": choice}),
        };
        let paste = run(&mut s, "edit.paste", choice);
        if conflict == "process" {
            assert!(paste["warnings"][0].as_str().unwrap().contains("process swatch"), "{paste}");
        }
        let d = &s.doc().unwrap().doc;
        let mut names = Vec::new();
        d.walk(|n| {
            if let NodeKind::Image(im) = &n.kind {
                let separated = d.images[&im.key].separated().expect("native separated raster survives paste");
                assert_eq!(separated.plates[0].data, [64, 192]);
                assert_eq!(separated.plates[1].data, [128, 32]);
                let name = &separated.plates[1].name;
                assert_eq!(d.swatch(name).unwrap().spot, conflict != "process", "{conflict}: {name}");
                assert_eq!(vectorcraft_doc::inks::plates(d).iter().any(|p| p.spot && p.name == *name), conflict != "process");
                assert_eq!(name == "SpotRed", conflict != "add", "{conflict}");
                names.push(name.clone());
            }
        });
        assert_eq!(names.len(), 1, "{conflict}");
        if conflict == "process" {
            continue;
        }
        // Copying the pasted image again follows the rewritten dependency too.
        run(&mut s, "edit.copy", json!({}));
        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        run(&mut s, "edit.paste", json!({}));
        let d = &s.doc().unwrap().doc;
        assert!(d.swatch(&names[0]).is_some_and(|s| s.spot));
    }
}
