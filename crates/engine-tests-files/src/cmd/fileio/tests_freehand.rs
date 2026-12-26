//! FreeHand documents opened through `document.open`: pages, layers, paths and paints.

use super::*;
use serde_json::json;

include!("../../../../engine/src/tests/support/cmd/fileio/tests_freehand.rs");

#[test]
fn a_synthetic_freehand_file_opens_with_its_page_layer_and_paints() {
    let bytes = vectorcraft_freehand::synth::demo();
    let mut s = Session::new();
    let result = open_bytes(&mut s, "mark.fh9", &bytes, None).unwrap();
    assert_eq!(result["format"], "freehand");
    assert!(result["warnings"].as_array().unwrap().is_empty(), "{result}");
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.artboards.len(), 1);
    let page = doc.artboards[0].rect;
    assert!((page.width() - 200.0).abs() < 1e-3 && (page.height() - 100.0).abs() < 1e-3);
    assert_eq!(doc.layers.len(), 1);
    assert_eq!(doc.layers[0].name.as_deref(), Some("Ink"));
    let flat = format!("{:?}", doc.layers);
    assert!(flat.contains("Path"), "{flat}");
    let mut saw_red = false;
    let mut saw_dash = false;
    let mut saw_gradient = false;
    walk(&doc.layers[0], &mut |n| {
        for item in &n.appearance.items {
            match item {
                vectorcraft_doc::AppearanceItem::Fill(fill) => match &fill.paint {
                    vectorcraft_color::Paint::Solid { color: vectorcraft_color::Color::Rgb { r, g, b }, .. } if *r > 0.9 && *g < 0.1 && *b < 0.1 => {
                        saw_red = true;
                    }
                    vectorcraft_color::Paint::Gradient(g) if g.gradient.stops.len() >= 2 => {
                        assert!(!n.appearance.items.iter().any(|i| matches!(i, vectorcraft_doc::AppearanceItem::Stroke(_))));
                        saw_gradient = true;
                    }
                    _ => {}
                },
                vectorcraft_doc::AppearanceItem::Stroke(stroke) => {
                    if (stroke.width - 2.0).abs() < 1e-3
                        && let Some(dash) = &stroke.dash
                        && dash.pattern.len() == 2
                        && dash.pattern.first().is_some_and(|v| (v - 8.0).abs() < 1e-3)
                    {
                        saw_dash = true;
                    }
                }
            }
        }
    });
    assert!(saw_red && saw_dash && saw_gradient, "red {saw_red} dash {saw_dash} gradient {saw_gradient}");
}

#[test]
fn linear_gradient_keeps_its_local_span_after_a_diagonal_transform() {
    let bytes = vectorcraft_freehand::synth::grouped_gradients([1.0, -1.0, 1.0, 1.0], 0.0);
    let mut s = Session::new();
    open_bytes(&mut s, "gradient.fh11", &bytes, None).unwrap();
    let mut spans = Vec::new();
    walk(&s.doc().unwrap().doc.layers[0], &mut |node| {
        for item in &node.appearance.items {
            if let vectorcraft_doc::AppearanceItem::Fill(fill) = item
                && let vectorcraft_color::Paint::Gradient(paint) = &fill.paint
                && paint.gradient.kind == vectorcraft_color::GradientKind::Linear
            {
                let geom = paint.geom.as_ref().expect("explicit gradient placement");
                spans.push((geom.end - geom.start).hypot());
            }
        }
    });
    assert_eq!(spans.len(), 2, "group and reflected symbol");
    for span in spans {
        assert!((span - 10.0 * 2.0_f64.sqrt()).abs() < 1e-6, "span {span}");
    }
}

#[test]
fn freehand_paragraphs_stay_in_one_editable_text_box() {
    use vectorcraft_doc::{NodeKind, TextKind};

    let bytes = vectorcraft_freehand::synth::repeated_paragraph("Two lines", 2);
    let mut s = Session::new();
    open_bytes(&mut s, "type.fh8", &bytes, None).unwrap();
    let doc = &s.doc().unwrap().doc;
    let mut boxes = 0;
    walk(&doc.layers[0], &mut |n| {
        if let NodeKind::Text(text) = &n.kind {
            boxes += 1;
            let TextKind::Area { frame } = &text.kind else { panic!("expected area text") };
            let bounds = frame.bounds().unwrap();
            assert_eq!(bounds.width(), 90.0);
            assert_eq!(bounds.height(), 60.0);
            let content: String = text.runs.iter().map(|r| r.text.as_str()).collect();
            assert_eq!(content, "Two lines\nTwo lines");
        }
    });
    assert_eq!(boxes, 1);
}

/// With the text's own transform applied, the file's path runs from (50, 110) to (150, 110) on
/// the page.
#[test]
fn freehand_text_on_a_path_opens_as_type_on_that_path() {
    use vectorcraft_doc::{NodeKind, TextKind};

    let bytes = vectorcraft_freehand::synth::text_on_path("Curved", 9);
    let mut s = Session::new();
    let result = open_bytes(&mut s, "badge.fh9", &bytes, None).unwrap();
    assert!(result["warnings"].to_string().contains("text on a path was laid out again"), "{result}");
    let mut texts = Vec::new();
    walk(&s.doc().unwrap().doc.layers[0], &mut |n| {
        if let NodeKind::Text(text) = &n.kind {
            texts.push((**text).clone());
        }
    });
    let [text] = texts.as_slice() else { panic!("one text, got {}", texts.len()) };
    assert!(matches!(text.kind, TextKind::OnPath { start: 0.0, end: None, .. }), "{:?}", text.kind);
    let line = text.type_path().unwrap().bounds().unwrap();
    for (got, want) in [(line.x0, 50.0), (line.y0, 110.0), (line.x1, 150.0), (line.y1, 110.0)] {
        assert!((got - want).abs() < 1e-3, "{line:?}");
    }
    let ink = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), text)
        .glyphs
        .iter()
        .filter(|g| !g.outline.elements().is_empty())
        .map(|g| text.xf.transform_rect_bbox(kurbo::Shape::bounding_box(&g.outline)))
        .reduce(|a, b| a.union(b))
        .expect("letters");
    assert!(ink.center().y < line.y0, "the letters stand on the path: {ink:?}");
    assert!(ink.center().x > line.x0 && ink.center().x < line.x1, "{ink:?}");
}

/// The only text of a drawing, and the warnings from opening it.
fn opened_text(bytes: &[u8]) -> (std::sync::Arc<vectorcraft_doc::Document>, vectorcraft_doc::TextObject, String) {
    let mut s = Session::new();
    let result = open_bytes(&mut s, "label.fh9", bytes, None).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let mut texts = Vec::new();
    walk(&doc.layers[0], &mut |n| {
        if let vectorcraft_doc::NodeKind::Text(text) = &n.kind {
            texts.push((**text).clone());
        }
    });
    let [text] = texts.as_slice() else { panic!("one text, got {}", texts.len()) };
    (doc, text.clone(), result["warnings"].to_string())
}

/// The box is 21 points tall for type of 20 points, less than the lines of many fonts, and no wider
/// than its text was in the font of the drawing.
#[test]
fn freehand_text_in_a_box_drawn_around_its_line_is_all_shown() {
    let (_, text, warnings) = opened_text(&vectorcraft_freehand::synth::one_line_box("Wide words", 11, 9));
    assert_eq!(warnings, "[]");
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text);
    assert!(!laid.overflow, "{:?}", text.kind);
    assert_eq!(laid.lines.len(), 1);
    let baseline = text.xf * kurbo::Point::ZERO;
    assert!((baseline.x - 100.0).abs() < 1e-3 && (baseline.y - 116.0).abs() < 1e-3, "{baseline:?}");
}

/// Each shape is a square 15 points wide and tall in the text, and the text moves on by 16 points
/// after it.
#[test]
fn shapes_in_a_line_of_freehand_text_stand_on_its_baseline() {
    use vectorcraft_freehand::synth::{ShapeDamage, shapes_in_text};

    for (on_path, x, y) in [(false, 100.0, 116.0), (true, 50.0, 110.0)] {
        let (doc, text, warnings) = opened_text(&shapes_in_text(9, on_path, ShapeDamage::None));
        assert!(!warnings.contains("shapes in a line of text"), "{warnings}");
        let content: String = text.runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(content, "\u{FFFC}\u{FFFC}-12");
        assert_eq!(doc.symbols.len(), 1, "the two shapes are the same");
        let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text);
        assert!(!laid.overflow);
        let squares: Vec<_> = laid.inlines.iter().map(|art| text.xf.transform_rect_bbox(art.bounds)).collect();
        assert_eq!(squares.len(), 2);
        for (i, square) in squares.iter().enumerate() {
            let left = x + 16.0 * i as f64;
            for (got, want) in [(square.x0, left), (square.x1, left + 15.0), (square.y0, y - 15.0), (square.y1, y)] {
                assert!((got - want).abs() < 0.01, "on a path: {on_path}, shape {i}: {square:?}");
            }
        }
    }
}

/// The font in the folder `Fonts` beside the drawing has taller capitals than the one that stands in
/// for it while the drawing is read.
#[test]
fn shapes_in_freehand_text_stay_on_the_baseline_in_a_font_beside_the_drawing() {
    use vectorcraft_freehand::synth::{ShapeDamage, shapes_in_text_of};
    use vectorcraft_text::test_fonts::{HEIGHT_FAMILY, height_font};

    let dir = vectorcraft_testkit::TempDir::new("freehand-shapes-beside-font");
    std::fs::create_dir(dir.join("Fonts")).unwrap();
    std::fs::write(dir.join("Fonts").join("Tall.ttf"), height_font(true).unwrap()).unwrap();
    let path = dir.join("label.fh9");
    std::fs::write(&path, shapes_in_text_of(HEIGHT_FAMILY, 9, false, ShapeDamage::None)).unwrap();
    let mut s = Session::new();
    s.execute("prefs.set", &json!({"key": "loadDocumentFonts", "value": true})).unwrap();
    s.execute("document.open", &json!({"path": path})).unwrap();
    let fonts = s.execute("text.documentFonts", &json!({})).unwrap();
    assert_eq!(fonts["fonts"][0]["family"], HEIGHT_FAMILY, "{fonts}");
    let mut bottoms = Vec::new();
    walk(&s.doc().unwrap().doc.layers[0], &mut |n| {
        if let vectorcraft_doc::NodeKind::Text(text) = &n.kind {
            let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), text);
            bottoms.extend(laid.inlines.iter().map(|art| text.xf.transform_rect_bbox(art.bounds).y1));
        }
    });
    assert!(bottoms.len() == 2 && bottoms.iter().all(|y| (y - 116.0).abs() < 0.01), "{bottoms:?}");
}

#[test]
fn a_shape_far_too_large_for_its_line_is_left_out_with_a_warning() {
    use vectorcraft_freehand::synth::{ShapeDamage, shapes_in_text};

    let (doc, text, warnings) = opened_text(&shapes_in_text(9, false, ShapeDamage::TooLow));
    assert_eq!(doc.symbols.len(), 1, "only the symbol of the shape that is shown");
    assert!(warnings.contains("shapes in a line of text that could not be drawn were left out"), "{warnings}");
    let content: String = text.runs.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(content, "\u{FFFC}-12");
}

#[test]
fn freehand_open_errors_name_the_problem() {
    let mut s = Session::new();
    let empty = open_bytes(&mut s, "empty.fh9", b"", None).unwrap_err();
    assert_eq!(empty.to_string(), "the FreeHand file is empty");
    let short = open_bytes(&mut s, "short.fh9", b"AG", None).unwrap_err();
    assert_eq!(short.to_string(), "the FreeHand file is cut off in the header");
    let wrong = open_bytes(&mut s, "logo.fh9", b"not a freehand file!!", None).unwrap_err();
    assert_eq!(wrong.to_string(), "not a FreeHand file");
    let old = open_bytes(&mut s, "old.fh3", b"FH31", None).unwrap_err();
    assert!(old.to_string().starts_with("unsupported FreeHand version 3:"), "{old}");
}

#[test]
fn freehand_is_readable_and_not_writable() {
    let f = format("freehand").unwrap();
    assert_eq!(f.label, "FreeHand");
    assert!(f.read && !f.write);
    assert_eq!(f.mime, "application/x-freehand");
    for ext in ["fh", "fh3", "fh4", "fh5", "fh7", "fh8", "fh9", "fh10", "fh11", "ft8", "ft9", "ft10", "ft11"] {
        assert!(OPEN_EXTS.contains(&ext) && PLACE_EXTS.contains(&ext), "{ext}");
        assert_eq!(format(ext).map(|f| f.id), Some("freehand"));
    }
    assert!(!SAVE_FORMATS.contains(&"freehand"));
    let mut s = Session::new();
    assert!(s.execute("document.export", &json!({"format":"freehand"})).is_err());
    let sniffed = open_bytes(&mut s, "renamed.bin", &vectorcraft_freehand::synth::demo(), None).unwrap();
    assert_eq!(sniffed["format"], "freehand");
}

#[test]
fn renamed_cdr_package_can_finish_reading_its_directory_past_the_freehand_limit() {
    use craft_cdr::synth::{Member, sample, zip};
    let limit = 1 << 16;
    let package = zip(
        &[
            Member { name: "content/riffData.cdr".into(), data: sample(1400, true), deflate: false },
            Member { name: "padding".into(), data: vec![0; limit], deflate: false },
        ],
        b"",
    );
    assert_eq!(detect("drawing.fh11", &package[..=limit]).unwrap().id, "freehand");
    for name in ["drawing.fh11", "template.ft11"] {
        let bytes = read_document_stream(name, package.as_slice(), limit).unwrap();
        assert_eq!(bytes.len(), package.len());
        assert_eq!(detect(name, &bytes).unwrap().id, "cdr");
    }
}

#[test]
fn svg_product_names_do_not_select_the_freehand_reader() {
    for version in [10, 11] {
        let svg = format!(r#"<svg id="FreeHand{version}" xmlns="http://www.w3.org/2000/svg"/>"#);
        assert_eq!(super::detect("drawing.svg", svg.as_bytes()).unwrap().id, "svg");
    }
}

#[test]
fn pict_frames_survive_freehand_signatures_in_application_data_or_frame_coordinates() {
    let signatures: &[&[u8]] = &[
        b"acf3",
        b"FHD2",
        b"FH31",
        b"ALDUS LZW",
        b"AGD0",
        b"AGD1",
        b"AGD2",
        b"AGD3",
        b"AGD4",
        b"AGD5",
        b"AGD6",
        b"\x1c\x08\x0a\x00\x04AGD6",
        b"\x1c\x08\x0a\x80\x04\xff\xff\xff\xffAGD3",
        b"AGD3\0\0\0\0\0\0\0\x0c",
        b"AGD6\0\0\0\0\xff\xff\xff\xff",
    ];
    for version in [vec![0x11, 0x01], vec![0, 0x11, 2, 0xff, 0x0c, 0]] {
        let mut frame = vec![0, 0, 0, 0, 0, 0, 0, 100, 0, 100];
        frame.extend(version);
        for &signature in signatures {
            let mut pict = vec![0; 512];
            pict[..signature.len()].copy_from_slice(signature);
            pict.extend(&frame);
            assert!(vectorcraft_freehand::has_header(&pict));
            for name in ["picture.pct", "renamed.bin", "drawing.fh11", "template.ft11"] {
                assert_eq!(detect(name, &pict).unwrap().id, "pict", "{signature:?} in {name}");
            }
        }
        // A bare frame's size and top coordinate can themselves spell AGD6.
        frame[..4].copy_from_slice(b"AGD6");
        frame[6..8].copy_from_slice(&18000i16.to_be_bytes());
        assert!(vectorcraft_metafile::is_pict(&frame));
        assert_eq!(detect("bare.fh11", &frame).unwrap().id, "pict");
    }
}

#[test]
fn freehand_data_does_not_select_the_positional_pict_reader() {
    for version in [vec![0x11, 0x01], vec![0, 0x11, 2, 0xff, 0x0c, 0]] {
        let mut picture = vec![0, 0, 0, 0, 0, 0, 0, 100, 0, 100];
        picture.extend(version);
        for offset in [0, 512] {
            let mut pict = vec![0; offset];
            pict.extend(&picture);
            assert!(vectorcraft_metafile::is_pict(&pict));
            assert!(!vectorcraft_freehand::is_freehand(&pict));
            assert_eq!(super::detect("picture.bin", &pict).unwrap().id, "pict");
        }
        let mut pict = vec![0; 512];
        pict[..4].copy_from_slice(b"<svg");
        assert_eq!(super::detect("prefix.bin", &pict).unwrap().id, "svg");
        pict.extend(&picture);
        assert_eq!(super::detect("picture.svg", &pict).unwrap().id, "pict");
        for product in [b"FreeHand10", b"FreeHand11"] {
            let mut pict = vec![0; 512];
            pict[..product.len()].copy_from_slice(product);
            assert_eq!(super::detect("short.bin", &pict).unwrap().id, "freehand");
            pict.extend(&picture);
            assert!(vectorcraft_freehand::is_freehand(&pict));
            assert_eq!(super::detect("picture.bin", &pict).unwrap().id, "pict");
        }
        for padding in [0, 32] {
            let mut extended = picture.clone();
            extended.resize(picture.len() + padding, 0);
            let freehand = vectorcraft_freehand::synth::with_pict_header(&extended).expect("picture fits Data record");
            assert!(vectorcraft_metafile::is_pict(&freehand), "fixture exercises the ambiguous probe");
            assert!(vectorcraft_freehand::read(&freehand, vectorcraft_freehand::Limits::default()).is_ok());
            assert_eq!(super::detect("drawing.bin", &freehand).unwrap().id, "freehand");
        }
    }
}
