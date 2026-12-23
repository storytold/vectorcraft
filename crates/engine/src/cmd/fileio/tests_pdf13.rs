//! `document.exportPdf {compatibility: "1.3", flattenerPreset?, flattener?}`: a PDF 1.3 file has
//! no transparency (no soft masks, blend modes, constant opacity or transparency groups): it is
//! flattened with the chosen preset, and reads back looking like the canvas.

use craft_geom::Rect;
use serde_json::{Value, json};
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

/// Whether `b` ends a PDF token: white space or a delimiter.
fn ends_token(b: u8) -> bool {
    b.is_ascii_whitespace() || b"()<>[]{}/%".contains(&b)
}

/// The offset of object `number generation` in the cross-reference tables of `pdf`, starting at the
/// `startxref` at `startxref` and following `/Prev`.
fn xref_offset(pdf: &[u8], number: usize, generation: usize, startxref: usize) -> Option<usize> {
    let mut offset = String::from_utf8_lossy(&pdf[startxref + b"startxref".len()..]).split_ascii_whitespace().next()?.parse::<usize>().ok()?;
    let mut visited = vec![];
    loop {
        if visited.contains(&offset) {
            return None;
        }
        visited.push(offset);
        let table = String::from_utf8_lossy(pdf.get(offset..)?);
        let mut words = table.split_ascii_whitespace();
        if words.next()? != "xref" {
            return None;
        }
        loop {
            let first = words.next()?;
            if first == "trailer" {
                break;
            }
            let first = first.parse::<usize>().ok()?;
            let count = words.next()?.parse::<usize>().ok()?;
            for index in 0..count {
                let at = words.next()?.parse::<usize>().ok()?;
                let entry_generation = words.next()?.parse::<usize>().ok()?;
                let status = words.next()?;
                if first.checked_add(index)? == number {
                    return (status == "n" && entry_generation == generation).then_some(at);
                }
            }
        }
        let trailer = table.split_once("trailer")?.1.split_once(">>")?.0;
        let mut words = trailer.split(|c: char| c.is_ascii_whitespace() || "/<>[]".contains(c)).filter(|w| !w.is_empty());
        words.find(|&w| w == "Prev")?;
        offset = words.next()?.parse().ok()?;
    }
}

/// The `/Length` of the stream dictionary that ends `text`, read from the outermost dictionary
/// after the object's `obj` keyword. The keyword counts only at the start of `text` or after white
/// space, so a name such as `/Tag/obj` is not taken for it. An indirect length is read from its
/// object in `pdf`. `None` when it is missing or cannot be read.
fn stream_length(text: &[u8], pdf: &[u8]) -> Option<usize> {
    let from = text
        .windows(3)
        .enumerate()
        .rev()
        .find(|&(at, w)| w == b"obj" && (at == 0 || matches!(text[at - 1], b'\0' | b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')))
        .map_or(0, |(at, _)| at + 3);
    let dict = &text[from..];
    let mut i = dict.windows(2).position(|w| w == b"<<")? + 2;
    let mut depth = 1usize;
    let mut length = None;
    while i < dict.len() && depth > 0 {
        let rest = &dict[i..];
        if rest.starts_with(b"<<") {
            depth += 1;
            i += 2;
        } else if rest.starts_with(b">>") {
            depth -= 1;
            i += 2;
        } else if rest[0] == b'<' {
            // A hex string.
            i += rest.iter().position(|&b| b == b'>').map_or(rest.len(), |at| at + 1);
        } else if depth == 1 && rest.starts_with(b"/Length") && rest.get(7).is_none_or(|&b| ends_token(b)) {
            let value = String::from_utf8_lossy(&rest[7..]);
            let words: Vec<&str> = value.split(|c: char| c.is_ascii_whitespace() || "/<>[]".contains(c)).filter(|w| !w.is_empty()).take(3).collect();
            length = match words[..] {
                // `n g R` is an indirect length: the integer in object `n g`.
                [n, g, "R", ..] => {
                    let header = format!("{n} {g} obj");
                    let read_length = |at: usize| {
                        let body = String::from_utf8_lossy(&pdf[at + header.len()..]);
                        match body.split_ascii_whitespace().take(2).collect::<Vec<_>>()[..] {
                            [n, "endobj"] => n.parse::<usize>().ok(),
                            _ => None,
                        }
                    };
                    if let Some(startxref) = pdf.windows(b"startxref".len()).rposition(|w| w == b"startxref") {
                        let at =
                            xref_offset(pdf, n.parse().ok()?, g.parse().ok()?, startxref).expect("stream /Length reference is missing from xref");
                        let object = pdf.get(at..).expect("stream /Length xref offset is outside the file");
                        assert!(object.starts_with(header.as_bytes()), "stream /Length xref offset has a different object");
                        read_length(at)
                    } else {
                        pdf.windows(header.len())
                            .enumerate()
                            // An object header starts a line, and the length object holds one integer.
                            .filter(|&(at, w)| w == header.as_bytes() && (at == 0 || matches!(pdf[at - 1], b'\r' | b'\n')))
                            .find_map(|(at, _)| read_length(at))
                    }
                }
                [n, ..] => n.parse::<usize>().ok(),
                [] => None,
            };
            i += 7;
        } else {
            i += 1;
        }
    }
    length
}

/// The transparency `pdf` has, in its dictionaries. Stream data and literal strings are left out:
/// the file ID, in the trailer and in the XMP stream, is base64 that changes with the export time
/// and can spell `/BM`.
fn transparency(pdf: &[u8]) -> Vec<&'static str> {
    let mut text = Vec::with_capacity(pdf.len());
    let mut i = 0;
    while i < pdf.len() {
        let rest = &pdf[i..];
        // A keyword follows white space or a dictionary's `>>`; after `/` it is part of a name.
        let keyword_start = i == 0 || pdf[i - 1].is_ascii_whitespace() || pdf[i - 1] == b'>';
        if keyword_start && rest.starts_with(b"endstream") {
            text.extend_from_slice(b"endstream");
            i += b"endstream".len();
        } else if keyword_start && rest.starts_with(b"stream") && matches!(rest.get(b"stream".len()), Some(b'\r' | b'\n')) {
            // Stream data is the dictionary's `/Length` bytes after the end of line (else it runs to
            // `endstream`); its bytes are not PDF syntax.
            let start = i + b"stream".len() + if rest[b"stream".len()..].starts_with(b"\r\n") { 2 } else { 1 };
            i = match stream_length(&text, pdf) {
                Some(n) => {
                    let mut end = start.checked_add(n).filter(|&end| end <= pdf.len()).expect("stream /Length is inconsistent with endstream");
                    while matches!(pdf.get(end), Some(b'\r' | b'\n')) {
                        end += 1;
                    }
                    assert!(pdf[end..].starts_with(b"endstream"), "stream /Length is inconsistent with endstream");
                    end
                }
                None => i + rest.windows(b"endstream".len()).position(|w| w == b"endstream").expect("stream has no endstream"),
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
    let rect = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 50.0));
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
fn a_selected_pdf13_page_keeps_the_flattener_raster_fringe() {
    use vectorcraft_render::effects::stroke::with_trim_inner_lobes;

    for (x, trim, writes_image) in [(100.5, false, true), (100.5, true, true), (130.0, true, false)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        s.execute("shape.rectangle", &json!({"x": x, "y": 30, "width": 12, "height": 12})).unwrap();
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#406080"})).unwrap();
        s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
        let (pdf, _) = with_trim_inner_lobes(trim, || {
            export(
                &mut s,
                json!({"artboard": 0, "compatibility": "1.3", "preserveEditing": false,
                       "flattener": {"balance": 0, "lineArtPpi": 72, "gradientPpi": 72}}),
            )
        });
        assert_eq!(String::from_utf8_lossy(&pdf).contains("/Subtype/Image"), writes_image, "source x={x}, trim={trim}");
    }
}

/// A 551 × 551 pt document with `paths` in paint order, filled black without a stroke, the last
/// one at 50% opacity, or with `faded`, filled with a gradient that fades out.
fn see_through_over(paths: Vec<craft_geom::PathData>, faded: bool) -> Session {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    use vectorcraft_doc::{Appearance, Node};

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 551, "height": 551})).unwrap();
    s.edit("Add Paths", |doc, _| {
        let layer = doc.default_layer().unwrap();
        let last = paths.len() - 1;
        for (i, path) in paths.into_iter().enumerate() {
            let clear = GradientStop { opacity: 0.0, ..GradientStop::new(1.0, Color::BLACK) };
            let fading = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, Color::BLACK), clear]);
            let fill = if faded && i == last { Paint::Gradient(Box::new(GradientPaint::new(fading))) } else { Paint::solid(Color::BLACK) };
            let mut n = Node::path(doc.alloc_id(), path, Appearance::basic(fill, Paint::None, 0.0));
            n.opacity = if i == last && !faded { 0.5 } else { 1.0 };
            doc.insert(Some(layer), i, n).unwrap();
        }
        Ok(())
    })
    .unwrap();
    s
}

/// The 1,100 bars across a page and the 1,100 down it have 4,840,000 pairs of edges with
/// overlapping bounds, more than an arrangement is built from (4,194,304), so the group has no
/// regions. Its image is opaque and clipped to the bars' outlines.
#[test]
fn art_too_complex_to_divide_is_an_opaque_clipped_image_without_a_soft_mask() {
    use craft_geom::{PathData, shapes};

    let bars = |across: bool| {
        let bar = |i: u32| {
            let at = f64::from(i) * 0.5;
            let r = if across { Rect::new(0.0, at, 550.0, at + 0.25) } else { Rect::new(at, 0.0, at + 0.25, 550.0) };
            shapes::rectangle(r).subpaths
        };
        PathData::new((0..1100).flat_map(bar).collect())
    };
    for (format, faded) in [
        (json!({"compatibility": "1.3"}), false),
        (json!({"compatibility": "1.3"}), true),
        (json!({"standard": "pdfX1a"}), false),
        (json!({"standard": "pdfX1a"}), true),
    ] {
        let mut s = see_through_over(vec![bars(true), bars(false)], faded);
        let mut p = format.clone();
        p["preserveEditing"] = json!(false);
        p["flattener"] = json!({"lineArtPpi": 72, "gradientPpi": 72});
        let (pdf, warnings) = export(&mut s, p);
        assert_eq!(transparency(&pdf), Vec::<&str>::new(), "{format}, faded {faded}");
        assert!(String::from_utf8_lossy(&pdf).contains("/Subtype/Image"), "{format}, faded {faded}: the bars are an image");
        assert_eq!(warnings.iter().any(|w| w == crate::cmd::flatten::GRADIENTS_RASTERIZED), faded, "{format}: {warnings:?}");
        assert!(!warnings.iter().any(|w| w == crate::cmd::flatten::GAPS_COVERED), "{format}: {warnings:?}");
    }
}

/// The bars across and down in one path are too complex to resolve. Bars that wind opposite ways
/// leave the places where they cross open, which the image covers: the export says so. Bars that
/// all wind the same way have no such places.
#[test]
fn an_image_that_covers_gaps_in_its_art_is_noted() {
    use craft_geom::{PathData, shapes};

    for opposed in [true, false] {
        let bar = |i: u32| {
            let at = f64::from(i) * 0.5;
            let mut down = shapes::rectangle(Rect::new(at, 0.0, at + 0.25, 550.0));
            if opposed {
                down.reverse();
            }
            shapes::rectangle(Rect::new(0.0, at, 550.0, at + 0.25)).subpaths.into_iter().chain(down.subpaths)
        };
        let mut s = see_through_over(vec![PathData::new((0..1100).flat_map(bar).collect())], false);
        let (pdf, warnings) = export(&mut s, json!({"compatibility": "1.3", "preserveEditing": false, "flattener": {"lineArtPpi": 72}}));
        assert_eq!(transparency(&pdf), Vec::<&str>::new());
        assert_eq!(warnings.iter().any(|w| w == crate::cmd::flatten::GAPS_COVERED), opposed, "{warnings:?}");
    }
}

/// `r` as a black path of `doc`.
fn black_rect(doc: &mut vectorcraft_doc::Document, r: &[Rect]) -> vectorcraft_doc::Node {
    use vectorcraft_color::{Color, Paint};

    let path = craft_geom::PathData::new(r.iter().flat_map(|r| craft_geom::shapes::rectangle(*r).subpaths).collect());
    vectorcraft_doc::Node::path(doc.alloc_id(), path, vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
}

/// `n` under an opacity mask that shows it inside `r` alone.
fn shown_inside(doc: &mut vectorcraft_doc::Document, n: vectorcraft_doc::Node, r: &[Rect]) -> vectorcraft_doc::Node {
    let mut white = black_rect(doc, r);
    white.appearance.set_fill(vectorcraft_color::Paint::solid(vectorcraft_color::Color::WHITE));
    n.with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(white, true))))
}

/// Art that is drawn as an image and leaves parts of its bounds open: under an opacity mask, with an
/// effect, under a gradient without opacity, with a gradient with a clear middle, a mesh, a clip
/// group with a painted clipping path, a pattern fill, an image with see-through pixels and a
/// clipping path larger than its art, or in a knockout group. The opaque image leaves those parts
/// open too, so what is under it on the page shows.
#[test]
fn an_opaque_image_leaves_the_gaps_in_its_art_open() {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    use vectorcraft_doc::{Effect, GradientMesh, ImageBlob, ImageObject, Knockout, MeshPoint, Node, NodeKind, PatternDef};

    let whole = [Rect::new(10.0, 10.0, 110.0, 50.0)];
    let ends = [Rect::new(10.0, 10.0, 40.0, 50.0), Rect::new(80.0, 10.0, 110.0, 50.0)];
    let png = {
        let raw = (0..64).flat_map(|i| [0, 120, 255, if i % 8 < 4 { 0 } else { 255 }]).collect();
        let layout = craft_image_codecs::ChannelLayout::Rgba;
        let pixels = craft_image_codecs::Image::from_raw(8, 8, layout, craft_image_codecs::SampleType::U8, raw).unwrap();
        craft_image_codecs::encode(&pixels, craft_image_codecs::Format::Png, &Default::default()).unwrap()
    };
    // Each art with a point it paints and a point it leaves open.
    for (what, painted, open) in [
        ("a masked rectangle", (20, 30), (60, 30)),
        ("a knockout group", (20, 30), (60, 30)),
        ("a blurred path", (25, 30), (60, 30)),
        ("a masked rectangle under a clear gradient", (20, 30), (60, 30)),
        ("a gradient with a clear middle", (14, 30), (60, 30)),
        ("a mesh", (60, 30), (14, 12)),
        ("a painted clipping path", (20, 30), (60, 30)),
        ("a pattern", (25, 25), (35, 35)),
        ("a see-through image", (90, 30), (30, 30)),
        ("a clipping path around less art", (20, 30), (60, 30)),
    ] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 120, "height": 60})).unwrap();
        s.edit("Add Art", |doc, _| {
            let mut n = match what {
                "a masked rectangle" => {
                    let n = black_rect(doc, &whole);
                    shown_inside(doc, n, &ends)
                }
                "a knockout group" => {
                    let under = black_rect(doc, &whole);
                    let over = black_rect(doc, &whole);
                    let over = shown_inside(doc, over, &ends);
                    let mut group = Node::group(doc.alloc_id(), vec![under.into(), over.into()]);
                    group.knockout = Knockout::On;
                    group
                }
                "a blurred path" => {
                    let mut n = black_rect(doc, &ends);
                    n.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 1}), visible: true });
                    n
                }
                "a masked rectangle under a clear gradient" => {
                    let masked = black_rect(doc, &whole);
                    let masked = shown_inside(doc, masked, &ends);
                    let clear = |at| GradientStop { opacity: 0.0, ..GradientStop::new(at, Color::BLACK) };
                    let gradient = Gradient::new(GradientKind::Linear, vec![clear(0.0), clear(1.0)]);
                    let mut over = black_rect(doc, &whole);
                    over.appearance.set_fill(Paint::Gradient(Box::new(GradientPaint::new(gradient))));
                    Node::group(doc.alloc_id(), vec![masked.into(), over.into()])
                }
                "a gradient with a clear middle" => {
                    let clear = |at| GradientStop { opacity: 0.0, ..GradientStop::new(at, Color::BLACK) };
                    let gradient = Gradient::new(
                        GradientKind::Linear,
                        vec![GradientStop::new(0.0, Color::BLACK), clear(0.3), clear(0.7), GradientStop::new(1.0, Color::BLACK)],
                    );
                    let mut n = black_rect(doc, &whole);
                    n.appearance.set_fill(Paint::Gradient(Box::new(GradientPaint::new(gradient))));
                    n
                }
                "a mesh" => {
                    // The top, right, left and bottom corners of a diamond.
                    let points = [(60.0, 10.0), (110.0, 30.0), (10.0, 30.0), (60.0, 50.0)]
                        .map(|(x, y)| MeshPoint::new(craft_geom::Point::new(x, y), Color::BLACK, 1.0, Default::default()));
                    Node::new(doc.alloc_id(), NodeKind::Mesh(GradientMesh { rows: 1, cols: 1, points: points.to_vec() }))
                }
                "a painted clipping path" => {
                    let children = vec![black_rect(doc, &ends).into(), black_rect(doc, &whole).into()];
                    Node::new(doc.alloc_id(), NodeKind::Group { children, clip: true })
                }
                "a pattern" => {
                    let mut tile = PatternDef::new("Tile", vec![black_rect(doc, &[Rect::new(0.0, 0.0, 10.0, 10.0)]).into()]);
                    tile.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
                    doc.patterns.push(tile);
                    let mut n = black_rect(doc, &whole);
                    n.appearance.set_fill(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() });
                    n
                }
                "a see-through image" => {
                    doc.images.insert("half".into(), ImageBlob::new("image/png", png.clone()));
                    let image = ImageObject {
                        key: "half".into(),
                        width: 8,
                        height: 8,
                        xf: craft_geom::Affine::translate((10.0, 10.0)) * craft_geom::Affine::scale_non_uniform(12.5, 5.0),
                        link: None,
                        placement: Default::default(),
                        pixels: None,
                    };
                    Node::new(doc.alloc_id(), NodeKind::Image(Box::new(image)))
                }
                _ => {
                    let mut clip = black_rect(doc, &whole);
                    clip.appearance.set_fill(Paint::None);
                    let children = vec![clip.into(), black_rect(doc, &ends).into()];
                    Node::new(doc.alloc_id(), NodeKind::Group { children, clip: true })
                }
            };
            n.opacity = 0.5;
            let layer = doc.default_layer().unwrap();
            doc.insert(Some(layer), 0, n)?;
            Ok(())
        })
        .unwrap();
        for format in [json!({"compatibility": "1.3"}), json!({"standard": "pdfX1a"})] {
            let mut p = format.clone();
            p["preserveEditing"] = json!(false);
            p["flattener"] = json!({"lineArtPpi": 72, "gradientPpi": 72, "balance": 0});
            let (pdf, warnings) = export(&mut s, p);
            assert_eq!(transparency(&pdf), Vec::<&str>::new(), "{what}, {format}");
            assert!(!warnings.iter().any(|w| w == crate::cmd::flatten::GAPS_COVERED), "{what}, {format}: {warnings:?}");
            let mut read = Session::new();
            read.execute("document.open", &json!({"name": "gaps.pdf", "dataBase64": vectorcraft_format::base64_encode(&pdf)})).unwrap();
            let page = Renderer::new().render_region(&read.doc().unwrap().doc, Rect::new(0.0, 0.0, 120.0, 60.0), 1.0, false);
            assert_eq!(page.pixel(painted.0, painted.1)[3], 255, "{what}, {format}: the art is opaque");
            assert_eq!(page.pixel(open.0, open.1)[3], 0, "{what}, {format}: the gap is open");
        }
    }
}

/// A mask that hides all of the art leaves nothing to draw, so the file has no image.
#[test]
fn art_that_its_mask_hides_leaves_no_opaque_image() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 120, "height": 60})).unwrap();
    s.edit("Add Art", |doc, _| {
        let r = [Rect::new(10.0, 10.0, 110.0, 50.0)];
        let mask = black_rect(doc, &r);
        let n = black_rect(doc, &r).with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true))));
        let layer = doc.default_layer().unwrap();
        doc.insert(Some(layer), 0, n)?;
        Ok(())
    })
    .unwrap();
    let (pdf, warnings) = export(&mut s, json!({"compatibility": "1.3", "preserveEditing": false, "flattener": {"lineArtPpi": 72}}));
    assert_eq!(transparency(&pdf), Vec::<&str>::new());
    assert!(!String::from_utf8_lossy(&pdf).contains("/Subtype/Image"), "black in the mask hides the rectangle");
    assert!(!warnings.iter().any(|w| w == crate::cmd::flatten::GAPS_COVERED), "{warnings:?}");
}

/// The 160,000 separate squares under a mask have 640,000 corners, more than the image is clipped to:
/// it covers the gaps between them, and the export says so.
#[test]
fn an_image_with_too_many_gaps_to_leave_open_is_noted() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 1600, "height": 1600})).unwrap();
    s.edit("Add Squares", |doc, _| {
        let at = |i: u32| (f64::from(i % 400) * 4.0, f64::from(i / 400) * 4.0);
        let squares: Vec<Rect> = (0..160_000).map(at).map(|(x, y)| Rect::new(x, y, x + 2.0, y + 2.0)).collect();
        let n = black_rect(doc, &squares);
        let n = shown_inside(doc, n, &[Rect::new(0.0, 0.0, 1600.0, 1600.0)]);
        let layer = doc.default_layer().unwrap();
        doc.insert(Some(layer), 0, n)?;
        Ok(())
    })
    .unwrap();
    let (pdf, warnings) = export(&mut s, json!({"compatibility": "1.3", "preserveEditing": false, "flattener": {"lineArtPpi": 72}}));
    assert_eq!(transparency(&pdf), Vec::<&str>::new());
    assert!(warnings.iter().any(|w| w == crate::cmd::flatten::GAPS_COVERED), "{warnings:?}");
}

/// A line's fill has no area, so there is nothing to divide into regions and nothing to draw: the
/// file has no image, and the square away from the line stays.
#[test]
fn a_half_opaque_fill_without_an_area_leaves_no_soft_mask() {
    use craft_geom::{PathData, Point, SubPath, shapes};

    let square = shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0));
    let line = PathData::single(SubPath::polyline(&[Point::new(200.0, 200.0), Point::new(300.0, 260.0)], false));
    let mut s = see_through_over(vec![square, line], false);
    let (pdf, _) = export(&mut s, json!({"compatibility": "1.3", "preserveEditing": false, "flattener": {"lineArtPpi": 72}}));
    assert_eq!(transparency(&pdf), Vec::<&str>::new());
    assert!(!String::from_utf8_lossy(&pdf).contains("/Subtype/Image"));
    let read = vectorcraft_pdf::import(&pdf).unwrap();
    assert!(render(&read).pixel(30, 30)[..3].iter().max().is_some_and(|v| *v < 60), "the square stays");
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
    // Only the stream dictionary's own `/Length` counts, not one in a nested dictionary.
    let pdf = b"1 0 obj\n<</Length 4/DecodeParms<</Length 1>>>>\nstream\n/BM \nendstream\nendobj\n";
    assert_eq!(transparency(pdf), Vec::<&str>::new());
    // `stream` inside a name is not the keyword.
    let pdf = b"1 0 obj\n<</Type/Upstream\n/BM/Multiply>>\nendobj\n";
    assert_eq!(transparency(pdf), vec!["blend modes"]);
    let pdf = b"1 0 obj\n<</Type/stream\n/SMask 9 0 R>>\nendobj\n";
    assert_eq!(transparency(pdf), vec!["soft masks"]);
    // An indirect length is read from its object, so `endstream` in the data does not end it.
    let pdf = b"1 0 obj\n<</Length 2 0 R>>\nstream\nendstream /BM\nendstream\nendobj\n2 0 obj\n13\nendobj\n";
    assert_eq!(transparency(pdf), Vec::<&str>::new());
    let payload = b"2 0 obj\n13\nendobj\nendstream /BM";
    let mut pdf = b"%PDF-1.3\n".to_vec();
    let stream_at = pdf.len();
    pdf.extend_from_slice(b"1 0 obj\n<</Length 2 0 R>>\nstream\n");
    pdf.extend_from_slice(payload);
    pdf.extend_from_slice(b"\nendstream\nendobj\n");
    let length_at = pdf.len();
    pdf.extend_from_slice(format!("2 0 obj\n{}\nendobj\n", payload.len()).as_bytes());
    let catalog_at = pdf.len();
    pdf.extend_from_slice(b"3 0 obj\n<</Type/Catalog/Pages 4 0 R>>\nendobj\n");
    let pages_at = pdf.len();
    pdf.extend_from_slice(b"4 0 obj\n<</Type/Pages/Kids[]/Count 0>>\nendobj\n");
    let xref_at = pdf.len();
    pdf.extend_from_slice(b"xref\n0 5\n0000000000 65535 f\r\n");
    for at in [stream_at, length_at, catalog_at, pages_at] {
        pdf.extend_from_slice(format!("{at:010} 00000 n\r\n").as_bytes());
    }
    pdf.extend_from_slice(format!("trailer\n<</Size 5/Root 3 0 R>>\nstartxref\n{xref_at}\n%%EOF\n").as_bytes());
    assert_eq!(transparency(&pdf), Vec::<&str>::new());
    // A stream with no length and no `endstream` fails rather than hiding the rest of the file.
    let pdf = b"1 0 obj\n<<>>\nstream\nabc\n<</SMask 9 0 R>>";
    assert!(std::panic::catch_unwind(|| transparency(pdf)).is_err());
    for length in [2, 20, 999, usize::MAX] {
        let pdf = format!("1 0 obj\n<</Length {length}>>\nstream\nabc\nendstream\nendobj\n<</SMask 9 0 R/BM/Multiply>>");
        let panic = std::panic::catch_unwind(|| transparency(pdf.as_bytes())).expect_err("an inconsistent stream /Length must panic");
        let message = panic.downcast_ref::<&str>().copied().or_else(|| panic.downcast_ref::<String>().map(String::as_str));
        assert_eq!(message, Some("stream /Length is inconsistent with endstream"), "length {length}");
    }
}

/// A name that ends in `obj`, such as `/Tag/obj`, is not the object's `obj` keyword, so the
/// stream's `/Length` is still read from the outer dictionary.
#[test]
fn the_stream_length_skips_names_that_end_in_obj() {
    let text = b"1 0 obj\n<</Length 5/Tag/obj>>\nstream\n";
    assert_eq!(stream_length(text, text), Some(5));
    // NUL is PDF white space, so it may separate the generation number from `obj`.
    let text = b"1 0 obj\n<</Length 9>>\nstream\nabc\nendstream\nendobj\n2 0\0obj\n<</Length 5>>\nstream\n";
    assert_eq!(stream_length(text, text), Some(5));
    let pdf = b"1 0 obj\n<</Length 13/Tag/obj>>\nstream\nendstream /BM\nendstream\nendobj\n";
    assert_eq!(transparency(pdf), Vec::<&str>::new());
}
