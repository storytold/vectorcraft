//! `document.exportPdf {compatibility: "1.3", flattenerPreset?, flattener?}`: a PDF 1.3 file has
//! no transparency (no soft masks, blend modes, constant opacity or transparency groups): it is
//! flattened with the chosen preset, and reads back looking like the canvas.

use serde_json::{Value, json};
use vectorcraft_geom::Rect;
use vectorcraft_render::{Rendered, Renderer};

use super::*;

/// A document with overlapping transparency: a half-opaque rectangle, a Multiply ellipse, a
/// gradient fading out, a drop shadow and a PNG with see-through pixels, in an isolated page.
fn session() -> Session {
    let mut s = Session::new();
    let run = |s: &mut Session, id: &str, p: Value| s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"));
    run(&mut s, "file.new", json!({"width": 200, "height": 160}));
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 90, "height": 70}));
    run(&mut s, "paint.setFill", json!({"color": "#2060e0"}));
    run(&mut s, "shape.rectangle", json!({"x": 50, "y": 40, "width": 90, "height": 70}));
    run(&mut s, "paint.setFill", json!({"color": "#f02010"}));
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    run(&mut s, "shape.ellipse", json!({"x": 90, "y": 20, "width": 80, "height": 80}));
    run(&mut s, "paint.setFill", json!({"color": "#20c040"}));
    run(&mut s, "transparency.set", json!({"blendMode": "multiply"}));
    let shadowed = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 100, "width": 50, "height": 40}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"color": "#e0c020"}));
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "ids": [shadowed]}));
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
    run(&mut s, "file.place", json!({"name": "dots.png", "dataBase64": vectorcraft_format::base64_encode(&png), "at": [150, 120]}));
    s
}

fn export(s: &mut Session, p: Value) -> (Vec<u8>, Vec<String>) {
    let v = s.execute("document.exportPdf", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
    let bytes = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
    (bytes, v["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap().to_string()).collect())
}

/// The transparency `pdf` has, in its dictionaries. Stream data and literal strings are left out:
/// the file ID, in the trailer and in the XMP stream, is base64 that changes with the export time
/// and can spell `/BM`.
fn transparency(pdf: &[u8]) -> Vec<&'static str> {
    let mut text = Vec::with_capacity(pdf.len());
    let mut i = 0;
    while i < pdf.len() {
        let rest = &pdf[i..];
        if rest.starts_with(b"endstream") {
            text.extend_from_slice(b"endstream");
            i += b"endstream".len();
        } else if rest.starts_with(b"stream") {
            // Stream data is the dictionary's `/Length` bytes after the end of line (else it runs to
            // `endstream`); its bytes are not PDF syntax.
            let start = i + b"stream".len() + if rest[b"stream".len()..].starts_with(b"\r\n") { 2 } else { 1 };
            let dict = String::from_utf8_lossy(&text[text.windows(3).rposition(|w| w == b"obj").unwrap_or(0)..]).into_owned();
            let length = dict.rfind("/Length ").and_then(|at| {
                let digits = &dict[at + "/Length ".len()..];
                let (n, after) = digits.split_at(digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len()));
                (!after.trim_start().starts_with(|c: char| c.is_ascii_digit())).then(|| n.parse::<usize>().ok()).flatten()
            });
            i = match length {
                Some(n) => {
                    let mut end = start.checked_add(n).filter(|&end| end <= pdf.len()).expect("stream /Length is inconsistent with endstream");
                    while matches!(pdf.get(end), Some(b'\r' | b'\n')) {
                        end += 1;
                    }
                    assert!(pdf[end..].starts_with(b"endstream"), "stream /Length is inconsistent with endstream");
                    end
                }
                None => i + rest.windows(b"endstream".len()).position(|w| w == b"endstream").unwrap_or(rest.len()),
            };
        } else if rest[0] == b'(' {
            // A literal string: balanced parentheses, with `\` escaping the next byte.
            let mut depth = 0usize;
            while i < pdf.len() {
                match pdf[i] {
                    b'\\' => i += 1,
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    _ => {}
                }
                i += 1;
                if depth == 0 {
                    break;
                }
            }
        } else {
            text.push(rest[0]);
            i += 1;
        }
    }
    let text = String::from_utf8_lossy(&text);
    let mut found = vec![];
    for (what, there) in [
        ("soft masks", text.contains("/SMask") && !text.contains("/SMask/None")),
        ("blend modes", text.contains("/BM") && !text.contains("/BM/Normal")),
        ("transparency groups", text.contains("/S/Transparency")),
        ("opacity", text.contains("/ca 0.") || text.contains("/CA 0.")),
    ] {
        if there {
            found.push(what);
        }
    }
    found
}

fn render(d: &vectorcraft_doc::Document) -> Rendered {
    Renderer::new().render_region(d, Rect::new(0.0, 0.0, 200.0, 160.0), 1.0, true)
}

/// Mean difference of the colour channels of two renders, as a share of full scale.
fn mean_diff(a: &Rendered, b: &Rendered) -> f64 {
    let sum: u64 = a.pixels.iter().zip(&b.pixels).map(|(x, y)| x.abs_diff(*y) as u64).sum();
    sum as f64 / a.pixels.len() as f64 / 255.0
}

#[test]
fn pdf_1_3_flattens_all_transparency_and_looks_the_same() {
    let mut s = session();
    let before = s.doc().unwrap().doc.clone();
    // The same document at PDF 1.4 has transparency.
    let (pdf, _) = export(&mut s, json!({"compatibility": "1.4", "compression": {"compressText": false}, "preserveEditing": false}));
    assert!(transparency(&pdf).len() >= 3, "{:?}", transparency(&pdf));
    let (pdf, warnings) = export(&mut s, json!({"compatibility": "1.3", "compression": {"compressText": false}, "preserveEditing": false}));
    assert!(pdf.starts_with(b"%PDF-1.3"));
    assert!(String::from_utf8_lossy(&pdf).contains("<pdf:PDFVersion>1.3<"), "the metadata says 1.3 too");
    assert_eq!(transparency(&pdf), Vec::<&str>::new());
    assert!(warnings.iter().any(|w| w.contains("flattened") && w.contains("PDF 1.3")), "{warnings:?}");
    // It reads back looking like the canvas.
    let canvas = render(&before);
    let diff = mean_diff(&canvas, &render(&vectorcraft_pdf::import(&pdf).unwrap()));
    assert!(diff < 0.02, "read back {:.2}% off", diff * 100.0);
    // The document itself is untouched.
    assert_eq!(s.doc().unwrap().doc, before);
    // The writer refuses a document that isn't flat; a flat one with isolated page blending gets
    // no page group.
    let opts = vectorcraft_pdf::PdfOptions { settings: serde_json::from_value(json!({"compatibility": "1.3"})).unwrap(), ..Default::default() };
    let e = vectorcraft_pdf::export(&before, &opts).unwrap_err();
    assert!(matches!(&e, vectorcraft_pdf::PdfError::Unsupported(m) if m.contains("PDF 1.3")), "{e}");
    let mut flat = vectorcraft_doc::Document::new(100.0, 100.0);
    flat.page_isolate = true;
    let l = flat.default_layer().unwrap();
    let id = flat.alloc_id();
    let rect = vectorcraft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 50.0));
    let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
    flat.insert(Some(l), 0, vectorcraft_doc::Node::path(id, rect, vectorcraft_doc::Appearance::basic(paint, vectorcraft_color::Paint::None, 0.0)))
        .unwrap();
    assert!(transparency(&vectorcraft_pdf::export(&flat, &opts).unwrap()).is_empty());
}

#[test]
fn the_flattener_preset_and_options_apply() {
    let mut s = session();
    let images = |pdf: &[u8]| String::from_utf8_lossy(pdf).matches("/Subtype/Image").count();
    let p = |extra: Value| {
        let mut p = json!({"compatibility": "1.3", "preserveEditing": false});
        super::pdf::merge(&mut p, &extra);
        p
    };
    let (high, _) = export(&mut s, p(json!({})));
    let (default, _) = export(&mut s, p(json!({"flattenerPreset": "High Resolution"})));
    assert_eq!(high.len(), default.len(), "the default is High Resolution");
    let (low, _) = export(&mut s, p(json!({"flattenerPreset": "low"})));
    assert!(low.len() < high.len(), "lower resolution rasters");
    // All raster: one image a flattened group at most, and still flat.
    let (raster, _) = export(&mut s, p(json!({"flattener": {"balance": 0}})));
    assert!(images(&raster) >= 1 && transparency(&raster).is_empty());
    // A saved preset by name, through every PDF path; an unknown one is refused.
    s.execute("flattener.presets.save", &json!({"name": "All Raster", "preset": "high", "balance": 0})).unwrap();
    let (saved, _) = export(&mut s, p(json!({"flattenerPreset": "All Raster"})));
    assert_eq!(saved.len(), raster.len());
    let v = s
        .execute("document.export", &json!({"format": "pdf", "compatibility": "1.3", "flattenerPreset": "All Raster", "preserveEditing": false}))
        .unwrap();
    assert_eq!(vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap().len(), raster.len());
    s.execute("pdf.preset.save", &json!({"name": "Old Press", "compatibility": "1.3", "flattenerPreset": "All Raster", "preserveEditing": false}))
        .unwrap();
    assert_eq!(export(&mut s, json!({"preset": "Old Press"})).0.len(), raster.len(), "a PDF preset keeps its flattener preset");
    assert!(s.execute("document.exportPdf", &p(json!({"flattenerPreset": "Nope"}))).is_err());
    // Other versions keep their transparency, whatever the preset.
    let (kept, warnings) = export(&mut s, json!({"flattenerPreset": "low", "compression": {"compressText": false}}));
    assert!(!transparency(&kept).is_empty() && !warnings.iter().any(|w| w.contains("flattened")));
}

#[test]
fn pdf_1_3_files_flatten_without_alpha_whatever_the_options() {
    let mut s = session();
    let p = json!({"compatibility": "1.3", "preserveEditing": false, "flattener": {"balance": 0, "preserveAlpha": true}});
    let (pdf, _) = export(&mut s, p);
    assert!(pdf.starts_with(b"%PDF-1.3") && transparency(&pdf).is_empty());
}

#[test]
fn pdf_1_3_files_are_encrypted_with_40_bit_rc4_and_can_be_linearised() {
    let mut s = session();
    let (pdf, warnings) = export(
        &mut s,
        json!({"compatibility": "1.3", "fastWebView": true, "thumbnails": true, "security": {"openPassword": "open", "permissionsPassword": "owner", "plaintextMetadata": false}}),
    );
    assert!(pdf.starts_with(b"%PDF-1.3") && warnings.iter().all(|w| !w.contains("metadata")), "{warnings:?}");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("/V 1/R 2/Length 40") && text.contains("/Linearized 1") && text.contains("/Thumb "));
    for password in ["open", "owner"] {
        s.execute("document.close", &json!({"force": true})).ok();
        s.execute("document.open", &json!({"dataBase64": vectorcraft_format::base64_encode(&pdf), "name": "old.pdf", "password": password})).unwrap();
        assert_eq!(s.doc().unwrap().doc.artboards.len(), 1, "{password}");
    }
    assert!(
        s.execute("document.open", &json!({"dataBase64": vectorcraft_format::base64_encode(&pdf), "name": "old.pdf", "password": "nope"})).is_err()
    );
}

/// The file ID is base64 that changes with the export time, so it can spell `/BM`; the check
/// reads the file's dictionaries only, not its strings or its XMP packet.
#[test]
fn the_transparency_check_skips_strings_and_metadata() {
    let pdf = b"%PDF-1.3\n5 0 obj\n<</Title(a/BM/SMask/CA 0.5)>>\nendobj\n6 0 obj\n<</Type/Metadata>>\nstream\n<?xpacket begin=\"\"?><x>q/BMx/S/Transparency</x><?xpacket end=\"r\"?>\nendstream\nendobj\ntrailer\n<</ID[(hIX/BMcE)(hIX/BMcE)]>>\n";
    assert_eq!(transparency(pdf), Vec::<&str>::new());
    assert_eq!(transparency(b"<</ExtGState<</G<</BM/Multiply/CA 0.5>>>>>>"), vec!["blend modes", "opacity"]);
    // A `(` in image data starts no string, and nested and escaped parentheses end where the
    // string does.
    let pdf = b"<</Length 3>>\nstream\n(\x00(\nendstream\n<</T(a(b)c\\)d)/SMask 9 0 R>>\n<</S/Transparency>>";
    assert_eq!(transparency(pdf), vec!["soft masks", "transparency groups"]);
    // Stream data is skipped by its length, even when it holds `endstream` itself.
    let pdf = b"1 0 obj\n<</Length 15>>\nstream\nendstream (/BM\nendstream\nendobj\n<</BM/Multiply>>";
    assert_eq!(transparency(pdf), vec!["blend modes"]);
    let pdf = b"1 0 obj\n<</Length 13>>\nstream\nendstream /BM\nendstream\nendobj\n";
    assert_eq!(transparency(pdf), Vec::<&str>::new());
    let pdf = b"1 0 obj\n<</Length 3>>\nstream\nabc\r\nendstream\nendobj\n<</SMask 9 0 R>>";
    assert_eq!(transparency(pdf), vec!["soft masks"]);
    let pdf = b"1 0 obj\n<</Length 3>>\nstream\nabcendstream\nendobj\n<</BM/Multiply>>";
    assert_eq!(transparency(pdf), vec!["blend modes"]);
    let pdf = b"1 0 obj\n<</Length 2 0 R>>\nstream\nabc\nendstream\nendobj\n<</SMask 9 0 R>>";
    assert_eq!(transparency(pdf), vec!["soft masks"]);
    for length in [2, 20, 999, usize::MAX] {
        let pdf = format!("1 0 obj\n<</Length {length}>>\nstream\nabc\nendstream\nendobj\n<</SMask 9 0 R/BM/Multiply>>");
        let panic = std::panic::catch_unwind(|| transparency(pdf.as_bytes())).expect_err("an inconsistent stream /Length must panic");
        let message = panic.downcast_ref::<&str>().copied().or_else(|| panic.downcast_ref::<String>().map(String::as_str));
        assert_eq!(message, Some("stream /Length is inconsistent with endstream"), "length {length}");
    }
}
