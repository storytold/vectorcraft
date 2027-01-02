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

    if !crate::tests::in_own_process("cmd::fileio::tests_freehand::shapes_in_freehand_text_stay_on_the_baseline_in_a_font_beside_the_drawing") {
        return;
    }
    let dir = vectorcraft_testkit::TempDir::new("freehand-shapes-beside-font");
    std::fs::create_dir(dir.join("Fonts")).unwrap();
    std::fs::write(dir.join("Fonts").join("Tall.ttf"), height_font(true).unwrap()).unwrap();
    let path = dir.join("label.fh9");
    std::fs::write(&path, shapes_in_text_of(HEIGHT_FAMILY, 9, false, ShapeDamage::None)).unwrap();
    let mut s = Session::new();
    crate::tests::stop_font_search_clock();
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

/// A 3 by 2 pixel PNG at `path`: red in the top-left corner, white elsewhere.
fn write_picture(path: &std::path::Path) {
    let mut pixels = image::RgbImage::from_pixel(3, 2, image::Rgb([255; 3]));
    pixels.put_pixel(0, 0, image::Rgb([255, 0, 0]));
    pixels.save_with_format(path, image::ImageFormat::Png).unwrap();
}

/// Writes a drawing to `file` that shows one picture twice, linked to `name` on a disk that no system
/// here can have → its path.
fn write_linked(file: std::path::PathBuf, name: &str) -> String {
    let path = format!("Disk:art:{name}");
    std::fs::write(&file, vectorcraft_freehand::synth::linked_image(name, path.as_bytes(), 9)).unwrap();
    file.to_string_lossy().into_owned()
}

fn linked_images(s: &Session) -> Vec<vectorcraft_doc::ImageObject> {
    let mut found = vec![];
    s.doc().unwrap().doc.visit_images(|_, image| found.push(image.clone()));
    found
}

/// Both pictures are turned a quarter to the left, so their top edges run up the page.
fn assert_in_place(images: &[vectorcraft_doc::ImageObject]) {
    let [first, second] = images else { panic!("{} images", images.len()) };
    for (image, x) in [(first, 50.0), (second, 110.0)] {
        let (w, h) = (f64::from(image.width), f64::from(image.height));
        for (pixel, page) in [((0.0, 0.0), (x, 170.0)), ((w, 0.0), (x, 130.0)), ((0.0, h), (x + 30.0, 170.0))] {
            let at = image.xf * kurbo::Point::from(pixel);
            assert!((at - kurbo::Point::from(page)).hypot() < 1e-3, "{pixel:?} at {at:?}");
        }
    }
}

#[test]
fn a_linked_picture_opens_from_the_file_beside_the_drawing() {
    let dir = vectorcraft_testkit::TempDir::new("freehand-linked");
    write_picture(&dir.join("logo.png"));
    let drawing = write_linked(dir.join("mark.fh9"), "logo.png");
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"path": drawing})).unwrap();
    assert_eq!((&r["missingLinks"], &r["warnings"]), (&json!([]), &json!([])), "{r}");
    let images = linked_images(&s);
    assert_in_place(&images);
    assert!(images.iter().all(|image| (image.width, image.height) == (3, 2) && image.link.as_ref().unwrap().name() == "logo.png"));
    assert_eq!(images[0].key, images[1].key, "both show one stored picture");
    let blob = s.doc().unwrap().doc.image_blob(&images[0]).unwrap();
    let pixels = image::load_from_memory(&blob.bytes).unwrap().into_rgba8();
    assert_eq!((pixels.get_pixel(0, 0).0, pixels.get_pixel(0, 1).0), ([255, 0, 0, 255], [255; 4]));
}

#[test]
fn a_missing_linked_picture_is_named_and_keeps_its_place_when_it_is_relinked() {
    let dir = vectorcraft_testkit::TempDir::new("freehand-missing");
    let drawing = write_linked(dir.join("mark.fh9"), "logo.png");
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"path": drawing})).unwrap();
    let missing = r["missingLinks"].as_array().unwrap();
    assert_eq!(missing.iter().map(|row| row["name"].as_str()).collect::<Vec<_>>(), [Some("logo.png")], "{r}");
    let ids = missing[0]["ids"].clone();
    assert_eq!(ids.as_array().unwrap().len(), 2, "{r}");
    let warnings: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(serde_json::Value::as_str).collect();
    assert!(matches!(warnings[..], [w] if w.contains("'logo.png' wasn't found")), "{warnings:?}");
    assert_in_place(&linked_images(&s));

    let other = dir.join("other.png");
    write_picture(&other);
    s.execute("links.relink", &json!({"ids": ids, "path": other.to_string_lossy()})).unwrap();
    let images = linked_images(&s);
    assert!(images.iter().all(|image| (image.width, image.height) == (3, 2)));
    assert_in_place(&images);
}

/// The color of each linked picture and whether its white is solid.
fn picture_colors(s: &Session) -> Vec<(Option<vectorcraft_color::Paint>, bool)> {
    let mut found = vec![];
    s.doc().unwrap().doc.visit_images(|n, _| found.push((n.extras().colorize.as_deref().cloned(), n.extras().colorize_opaque)));
    found
}

/// Writes a drawing to `file` with a picture whose white is see-through, linked to `logo.png` → its path.
fn write_see_through(file: std::path::PathBuf) -> String {
    std::fs::write(&file, vectorcraft_freehand::synth::linked_image_with("logo.png", b"Disk:art:logo.png", 9, true)).unwrap();
    file.to_string_lossy().into_owned()
}

/// A kind of picture, what writes a file of it, and whether it takes the color.
type PictureKind<'a> = (&'a str, &'a dyn Fn(&std::path::Path), bool);

/// A picture is read when its drawing opens, when it turns up later (Update Links), or from another
/// file (Relink).
#[test]
fn a_linked_gray_picture_takes_the_see_through_white_of_the_drawing_and_a_color_one_does_not() {
    let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
    let grays = |file: &std::path::Path| {
        image::GrayImage::from_fn(3, 2, |x, _| image::Luma([if x == 0 { 0 } else { 255 }])).save_with_format(file, image::ImageFormat::Png).unwrap();
    };
    let group3 = |file: &std::path::Path| {
        use vectorcraft_testkit::tiff::{Group3, group3};
        let fax = group3(&Group3 {
            rows: &[vec![true, false, false], vec![false, true, false]],
            compression: 3,
            t4_options: 0,
            photometric: 0,
            fill_order: 1,
            rows_per_strip: 2,
            tile: None,
            rtc: true,
        });
        std::fs::write(file, fax).unwrap();
    };
    let gray_tiff = |file: &std::path::Path| {
        let channels = [vec![0, 255, 255, 0, 255, 255], vec![255; 6]];
        let tiff =
            vectorcraft_testkit::tiff::Tiff { width: 3, height: 2, photometric: 1, bits: 8, extra: &[2], channels: &channels, ..Default::default() };
        std::fs::write(file, vectorcraft_testkit::tiff::tiff(&tiff)).unwrap();
    };
    let files: [PictureKind; _] = [
        ("gray", &grays, true),
        ("Group 3 fax", &group3, true),
        ("gray TIFF with alpha", &gray_tiff, true),
        ("palette of grays", &write_gray_palette, false),
        ("color", &write_picture, false),
    ];
    for (what, write, takes) in files {
        for how in ["open", "links.update", "links.relink"] {
            let case = format!("{what}, {how}");
            let dir = vectorcraft_testkit::TempDir::new("freehand-linked-gray");
            let drawing = write_see_through(dir.join("mark.fh9"));
            let name = if how == "links.relink" { "other.png" } else { "logo.png" };
            let file = dir.join(name);
            let mut s = Session::new();
            let r = if how == "open" {
                write(&file);
                s.execute("document.open", &json!({"path": drawing})).unwrap()
            } else {
                s.execute("document.open", &json!({"path": drawing})).unwrap();
                assert_eq!(picture_colors(&s), vec![(Some(black.clone()), false); 2], "{case}: kept for the file");
                let ids: Vec<u64> = linked_ids(&s);
                write(&file);
                let params = if how == "links.update" { json!({}) } else { json!({"ids": ids, "path": file.to_string_lossy()}) };
                s.execute(how, &params).unwrap()
            };
            let sizes: Vec<_> = linked_images(&s).iter().map(|image| (image.width, image.height)).collect();
            assert_eq!(sizes, [(3, 2); 2], "{case}: read");
            assert_eq!(picture_colors(&s), vec![(takes.then(|| black.clone()), false); 2], "{case}");
            assert_eq!(notes_of(&r, name), usize::from(what == "palette of grays"), "{case}: {r}");
        }
    }
}

fn linked_ids(s: &Session) -> Vec<u64> {
    let mut ids = vec![];
    s.doc().unwrap().doc.visit_images(|n, _| ids.push(n.id.0));
    ids
}

/// A process color can't color a gray image with an alpha channel. See-through white then leaves the
/// picture black, and solid white leaves it as it is.
#[test]
fn a_linked_gray_picture_with_an_alpha_channel_leaves_the_color_off_with_a_warning() {
    let red = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(255, 0, 0));
    let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
    let opaque_gray = |file: &std::path::Path| {
        image::GrayImage::from_pixel(3, 2, image::Luma([90])).save_with_format(file, image::ImageFormat::Png).unwrap();
    };
    let big_tiff = |file: &std::path::Path| {
        use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, encode};
        let samples = [30_000u16, 40_000].repeat(6).into_iter().flat_map(u16::to_ne_bytes).collect::<Vec<u8>>();
        let picture = Image::from_raw(3, 2, ChannelLayout::GrayA, SampleType::U16, samples).unwrap();
        let options = EncodeOptions { tiff_bigtiff: true, ..Default::default() };
        std::fs::write(file, encode(&picture, Format::Tiff, &options).unwrap()).unwrap();
    };
    let files: [PictureKind; _] =
        [("alpha", &write_gray_with_alpha, false), ("BigTIFF with alpha", &big_tiff, false), ("opaque", &opaque_gray, true)];
    for (what, write, takes) in files {
        for solid in [false, true] {
            let case = format!("{what}, solid white {solid}");
            let dir = vectorcraft_testkit::TempDir::new("freehand-linked-alpha");
            let mut s = open_colored(&dir, &red, solid);
            let file = dir.join("other.png");
            write(&file);
            let r = s.execute("links.relink", &json!({"ids": linked_ids(&s), "path": file.to_string_lossy()})).unwrap();
            let kept = if takes { Some(red.clone()) } else { (!solid).then(|| black.clone()) };
            assert_eq!(picture_colors(&s), vec![(kept, solid); 2], "{case}");
            assert_eq!(notes_of(&r, "other.png"), usize::from(!takes), "{case}: {r}");
        }
    }
}

#[test]
fn an_unreadable_link_keeps_its_color_until_a_gray_file_is_read() {
    use vectorcraft_color::{Color, Paint};

    let dir = vectorcraft_testkit::TempDir::new("freehand-corrupt-link");
    let red = Paint::solid(Color::rgb8(255, 0, 0));
    let mut s = open_colored(&dir, &red, false);
    let file = dir.join("logo.png");
    std::fs::write(&file, b"corrupt PNG").unwrap();
    let r = s.execute("links.update", &json!({"ids": linked_ids(&s)})).unwrap();
    assert_eq!(r["missing"], json!(linked_ids(&s)));
    assert_eq!(picture_colors(&s), vec![(Some(red.clone()), false); 2]);

    image::GrayImage::from_pixel(3, 2, image::Luma([90])).save(&file).unwrap();
    for _ in 0..2 {
        let ids = linked_ids(&s);
        let r = s.execute("links.update", &json!({"ids": ids})).unwrap();
        assert_eq!(r["updated"], json!(ids));
        let read: Vec<_> = linked_images(&s).iter().map(|im| im.link.as_ref().unwrap().hash.is_some()).collect();
        assert_eq!(read, [true; 2]);
        assert_eq!(picture_colors(&s), vec![(Some(red.clone()), false); 2]);
    }
}

#[test]
fn relink_keeps_the_spot_color_of_a_gray_picture_with_an_alpha_channel() {
    use vectorcraft_color::{Color, Paint, swatch::Swatch};

    let dir = vectorcraft_testkit::TempDir::new("freehand-spot-link");
    let color = Color::rgb8(255, 0, 0);
    let paint = Paint::Solid { color, swatch: Some("Ink".into()), tint: 1.0 };
    let mut s = open_colored(&dir, &paint, false);
    s.edit("Add Spot Swatch", |d, _| {
        d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(color), global: true, spot: true });
        Ok(())
    })
    .unwrap();

    let file = dir.join("other.png");
    write_gray_with_alpha(&file);
    let r = s.execute("links.relink", &json!({"ids": linked_ids(&s), "path": file})).unwrap();
    assert_eq!(picture_colors(&s), vec![(Some(paint), false); 2]);
    assert_eq!(notes_of(&r, "other.png"), 0, "{r}");
}

#[test]
fn relink_settles_the_color_of_a_distorted_placeholder_and_keeps_its_corners() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::NodeId;

    let dir = vectorcraft_testkit::TempDir::new("freehand-distorted-link");
    let red = Paint::solid(Color::rgb8(255, 0, 0));
    let mut s = open_colored(&dir, &red, false);
    let id = linked_ids(&s)[0];
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("object.distort", &json!({"corners": [[50, 100], [80, 105], [90, 160], [45, 150]]})).unwrap();
    let corners = |s: &Session| {
        let n = s.doc().unwrap().doc.node(NodeId(id)).unwrap();
        assert!(n.is_distorted_image());
        n.image_corners().unwrap()
    };
    let before = corners(&s);
    let file = dir.join("other.png");
    write_gray_with_alpha(&file);
    let r = s.execute("links.relink", &json!({"ids": [id], "path": file})).unwrap();
    assert_eq!(corners(&s), before);
    assert_eq!(picture_colors(&s)[0], (Some(Paint::solid(Color::BLACK)), false));
    assert_eq!(notes_of(&r, "other.png"), 1, "{r}");
}

#[test]
fn embed_warns_and_leaves_the_black_fallback_when_a_gray_file_turns_up() {
    use vectorcraft_color::{Color, Paint};

    let dir = vectorcraft_testkit::TempDir::new("freehand-embed-alpha");
    let red = Paint::solid(Color::rgb8(255, 0, 0));
    let mut s = open_colored(&dir, &red, false);
    write_gray_with_alpha(&dir.join("logo.png"));
    let r = s.execute("links.embed", &json!({"ids": linked_ids(&s)})).unwrap();
    assert_eq!(notes_of(&r, "logo.png"), 1, "{r}");
    assert_eq!(picture_colors(&s), vec![(Some(Paint::solid(Color::BLACK)), false); 2]);
    let images = linked_images(&s);
    assert_eq!(images.len(), 2);
    assert!(images.iter().all(|im| im.link.is_none()));
}

#[test]
fn selecting_a_data_set_warns_of_the_gray_file_that_refuses_the_color() {
    use vectorcraft_color::{Color, Paint};

    let dir = vectorcraft_testkit::TempDir::new("freehand-dataset-alpha");
    let red = Paint::solid(Color::rgb8(255, 0, 0));
    let mut s = open_colored(&dir, &red, false);
    let file = dir.join("other.png");
    write_gray_with_alpha(&file);
    s.execute("variable.define", &json!({"name": "Picture", "kind": "image"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Picture", "ids": [linked_ids(&s)[0]]})).unwrap();
    s.execute("dataset.new", &json!({"name": "Gray", "values": {"Picture": file}})).unwrap();

    let r = s.execute("dataset.select", &json!({"name": "Gray"})).unwrap();
    assert_eq!(r["applied"], 1, "{r}");
    assert_eq!(notes_of(&r, "other.png"), 1, "{r}");
}

#[test]
fn updating_a_canvas_picture_settles_the_color_of_a_distorted_picture_in_a_symbol() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::NodeId;

    let dir = vectorcraft_testkit::TempDir::new("freehand-symbol-alpha");
    let red = Paint::solid(Color::rgb8(255, 0, 0));
    let mut s = open_colored(&dir, &red, false);
    let ids = linked_ids(&s);
    s.execute("select.set", &json!({"ids": [ids[1]]})).unwrap();
    s.execute("object.distort", &json!({"corners": [[50, 100], [80, 105], [90, 160], [45, 150]]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Mark", "ids": [ids[1]]})).unwrap();
    s.edit("Clear Color", |d, _| {
        d.node_mut(NodeId(ids[0])).unwrap().extras_mut().colorize = None;
        Ok(())
    })
    .unwrap();
    let corners = |s: &Session| s.doc().unwrap().doc.symbols.iter().find(|sym| sym.name == "Mark").unwrap().art.image_quad().unwrap();
    let before = corners(&s);

    write_gray_with_alpha(&dir.join("logo.png"));
    let r = s.execute("links.update", &json!({"ids": [ids[0]]})).unwrap();
    assert_eq!(r["updated"], json!([ids[0]]));
    assert_eq!(notes_of(&r, "logo.png"), 1, "{r}");
    assert_eq!(picture_colors(&s)[1], (Some(Paint::solid(Color::BLACK)), false));
    assert_eq!(corners(&s), before);
}

#[test]
fn replacing_a_missing_picture_with_gray_pixels_that_refuse_its_color_warns() {
    let dir = vectorcraft_testkit::TempDir::new("freehand-replace-embedded");
    let red = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(255, 0, 0));
    let mut s = open_colored(&dir, &red, true);
    let file = dir.join("other.png");
    write_gray_with_alpha(&file);
    let data = vectorcraft_format::base64_encode(&std::fs::read(&file).unwrap());
    let r = s.execute("links.replaceEmbedded", &json!({"ids": linked_ids(&s), "dataBase64": data})).unwrap();
    assert_eq!(picture_colors(&s), [(None, true), (None, true)]);
    assert_eq!(r["warnings"].as_array().map(Vec::len), Some(1), "{r}");
}

/// A gray picture with a palette.
fn write_gray_palette(file: &std::path::Path) {
    let level = |x| if x == 0 { 0 } else { 255 };
    let frame = image::Frame::new(image::RgbaImage::from_fn(3, 2, |x, _| image::Rgba([level(x), level(x), level(x), 255])));
    image::codecs::gif::GifEncoder::new(std::fs::File::create(file).unwrap()).encode_frames([frame]).unwrap();
}

#[test]
fn a_gray_palette_with_solid_white_warns_when_black_is_a_spot_color() {
    use vectorcraft_color::{Color, Paint, swatch::Swatch};

    for (color, spot) in [(Color::Gray { k: 1.0 }, false), (Color::cmyk(0.0, 0.0, 0.0, 1.0), false), (Color::BLACK, true)] {
        let dir = vectorcraft_testkit::TempDir::new("freehand-gray-palette");
        let paint = Paint::Solid { color, swatch: spot.then(|| "Ink".into()), tint: 1.0 };
        let mut s = open_colored(&dir, &paint, true);
        if spot {
            s.edit("Add Spot Swatch", |d, _| {
                d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(color), global: true, spot });
                Ok(())
            })
            .unwrap();
        }
        write_gray_palette(&dir.join("logo.png"));
        let r = s.execute("links.update", &json!({})).unwrap();
        assert_eq!(notes_of(&r, "logo.png"), usize::from(spot), "{r}");
        assert_eq!(picture_colors(&s), vec![(None, true); 2]);
    }
}

#[test]
fn updating_gray_pictures_of_one_name_warns_by_path() {
    let dir = vectorcraft_testkit::TempDir::new("freehand-alpha-one-name");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    for folder in ["one", "two"] {
        std::fs::create_dir(dir.join(folder)).unwrap();
        let drawing = write_see_through(dir.join(folder).join("mark.fh9"));
        s.execute("file.place", &json!({"path": drawing})).unwrap();
    }
    let paths: std::collections::BTreeSet<_> = linked_images(&s).into_iter().map(|im| im.link.unwrap().path).collect();
    assert_eq!(paths.len(), 2);
    for path in &paths {
        write_gray_palette(path.as_ref());
    }
    let r = s.execute("links.update", &json!({})).unwrap();
    for path in paths {
        assert_eq!(notes_of(&r, &path), 1, "{r}");
    }
}

/// A gray picture with an alpha channel.
fn write_gray_with_alpha(file: &std::path::Path) {
    image::GrayAlphaImage::from_pixel(3, 2, image::LumaA([90, 120])).save_with_format(file, image::ImageFormat::Png).unwrap();
}

/// A drawing in `dir` opened without its linked file, its pictures in `paint`, with solid white or not.
fn open_colored(dir: &vectorcraft_testkit::TempDir, paint: &vectorcraft_color::Paint, solid: bool) -> Session {
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": write_see_through(dir.join("mark.fh9"))})).unwrap();
    let ids = linked_ids(&s);
    s.edit("Color", |d, _| {
        for id in ids {
            let mut extras = d.node_mut(vectorcraft_doc::NodeId(id)).unwrap().extras_mut();
            extras.colorize = Some(Box::new(paint.clone()));
            extras.colorize_opaque = solid;
        }
        Ok(())
    })
    .unwrap();
    s
}

/// How many warnings of reply `r` are about the file `name`.
fn notes_of(r: &serde_json::Value, name: &str) -> usize {
    let warnings = r["warnings"].as_array().into_iter().flatten().filter_map(serde_json::Value::as_str);
    warnings.filter(|w| w.starts_with(&format!("{name}: "))).count()
}

#[test]
fn an_export_warns_of_a_color_that_a_picture_found_later_does_not_take() {
    let dir = vectorcraft_testkit::TempDir::new("freehand-export-alpha");
    let red = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(255, 0, 0));
    let mut s = open_colored(&dir, &red, false);
    write_gray_with_alpha(&dir.join("logo.png"));
    let r = s.execute("document.export", &json!({"format": "png", "path": dir.join("out.png").to_string_lossy()})).unwrap();
    assert_eq!(notes_of(&r, "logo.png"), 1, "{r}");
}

#[test]
fn an_export_warns_once_of_color_left_off_inside_a_placed_document() {
    let dir = vectorcraft_testkit::TempDir::new("freehand-placed-export-alpha");
    let red = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(255, 0, 0));
    let mut s = open_colored(&dir, &red, false);
    let placed = dir.join("mark.vectorcraft");
    s.execute("document.save", &json!({"path": placed})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let r = s.execute("file.place", &json!({"path": placed, "link": true})).unwrap();
    assert_eq!(r["linked"], true, "{r}");
    write_gray_with_alpha(&dir.join("logo.png"));
    let r = s.execute("document.export", &json!({"format": "png", "path": dir.join("out.png")})).unwrap();
    assert_eq!(notes_of(&r, "logo.png"), 1, "{r}");
}

#[test]
fn printing_warns_once_of_a_color_that_a_picture_found_later_does_not_take() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_engine::cmd::print::{PreviewArtCache, preview_with_art};

    let dir = vectorcraft_testkit::TempDir::new("freehand-print-alpha");
    let red = Paint::solid(Color::rgb8(255, 0, 0));
    let mut s = open_colored(&dir, &red, false);
    write_gray_with_alpha(&dir.join("logo.png"));
    let r = s.execute("print.preview", &json!({})).unwrap();
    assert_eq!(notes_of(&r, "logo.png"), 1, "{r}");
    let mut cache = PreviewArtCache::default();
    for format in ["pdf", "postscript"] {
        let params = json!({"format": format});
        let r = s.execute("file.print", &params).unwrap();
        assert_eq!(notes_of(&r, "logo.png"), 1, "{r}");
        let preview = preview_with_art(&s, &params, &mut cache).unwrap();
        assert_eq!(notes_of(&preview.0, "logo.png"), 1, "{}", preview.0);
        let r = s.execute_print_preview(&params, &preview).unwrap();
        assert_eq!(notes_of(&r, "logo.png"), 1, "{r}");
    }
}

/// Two pictures show one file. The one whose color the file does not take gives a warning only when it
/// is printed.
#[test]
fn printing_does_not_warn_of_the_color_of_a_hidden_picture() {
    let red = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(255, 0, 0));
    for distorted in [false, true] {
        let dir = vectorcraft_testkit::TempDir::new("freehand-print-hidden");
        let mut s = open_colored(&dir, &red, false);
        let ids = linked_ids(&s);
        assert_eq!(ids.len(), 2);
        if distorted {
            s.execute("select.set", &json!({"ids": [ids[1]]})).unwrap();
            s.execute("object.distort", &json!({"corners": [[50, 100], [80, 105], [90, 160], [45, 150]]})).unwrap();
        }
        write_gray_with_alpha(&dir.join("logo.png"));
        for visible in [true, false] {
            let case = format!("distorted {distorted}, visible {visible}");
            s.edit("Hide", |d, _| {
                d.node_mut(vectorcraft_doc::NodeId(ids[0])).unwrap().extras_mut().colorize = None;
                d.node_mut(vectorcraft_doc::NodeId(ids[1])).unwrap().visible = visible;
                Ok(())
            })
            .unwrap();
            let r = s.execute("print.preview", &json!({})).unwrap();
            assert_eq!(notes_of(&r, "logo.png"), usize::from(visible), "{case}: {r}");
            let r = s.execute("file.print", &json!({"format": "pdf"})).unwrap();
            assert_eq!(notes_of(&r, "logo.png"), usize::from(visible), "{case}: {r}");
        }
    }
}

/// Moves the last picture of `s` into the art of a scatter brush and deletes the other one. A short line in
/// the place of the picture has a plain stroke. → The id of the line.
fn colored_picture_in_a_brush(s: &mut Session) -> vectorcraft_doc::NodeId {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node, NodeId};

    let [plain, colored] = linked_ids(s)[..] else { panic!("two pictures") };
    let mut line = NodeId(0);
    s.edit("Brush", |d, _| {
        let parent = d.parent_of(NodeId(colored));
        d.remove(NodeId(plain)).unwrap();
        let art = d.remove(NodeId(colored)).unwrap();
        let center = art.geometric_bounds().unwrap().center();
        let scatter = Scatter { art: Node::clone(&art), ..Default::default() };
        vectorcraft_brush::store(d, &[Brush { name: "Logos".into(), kind: BrushKind::Scatter(scatter) }]);
        line = d.alloc_id();
        let path = craft_geom::shapes::line((center.x - 10.0, center.y).into(), (center.x + 10.0, center.y).into());
        let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        d.insert(parent, 0, Node::path(line, path, look)).unwrap();
        Ok(())
    })
    .unwrap();
    line
}

/// Gives the stroke of `line` the brush of [`colored_picture_in_a_brush`].
fn draw_with_the_brush(s: &mut Session, line: vectorcraft_doc::NodeId) {
    s.edit("Use Brush", |d, _| {
        d.node_mut(line).unwrap().appearance.stroke_mut().unwrap().brush = Some("Logos".into());
        Ok(())
    })
    .unwrap();
}

/// A picture in a brush whose color its file does not take gives a warning only when a stroke on a printed
/// sheet draws it. The preflight of a print job gives the same warning.
#[test]
fn printing_warns_of_the_color_of_a_picture_in_a_brush_only_where_a_stroke_prints_it() {
    let red = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(255, 0, 0));
    let dir = vectorcraft_testkit::TempDir::new("freehand-print-brush");
    let mut s = open_colored(&dir, &red, false);
    let line = colored_picture_in_a_brush(&mut s);
    write_gray_with_alpha(&dir.join("logo.png"));
    for (case, expected) in [("unused", 0), ("on the sheet", 1), ("off the sheet", 0)] {
        match case {
            "on the sheet" => draw_with_the_brush(&mut s, line),
            "off the sheet" => {
                s.execute("select.set", &json!({"ids": [line.0]})).unwrap();
                s.execute("object.move", &json!({"dx": 4000, "dy": 0})).unwrap();
            }
            _ => {}
        }
        let jobs = [("print.preview", json!({})), ("file.print", json!({"format": "pdf"})), ("file.print", json!({"format": "postscript"}))];
        for (command, params) in jobs {
            let r = s.execute(command, &params).unwrap();
            assert_eq!(notes_of(&r, "logo.png"), expected, "{command} {params}, {case}: {r}");
        }
        let r = s.execute("document.preflight", &json!({"output": "print"})).unwrap();
        let notes = notes_of(&json!({"warnings": r["outputWarnings"]}), "logo.png");
        assert_eq!(notes, expected, "preflight, {case}: {r}");
    }
}

/// A picture in a brush of a placed document gives the warning only when a stroke of that document draws it,
/// also where an effect moves the placed document.
#[test]
fn printing_warns_of_the_color_of_a_picture_in_a_placed_documents_brush_only_when_it_is_used() {
    let red = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(255, 0, 0));
    for (used, moved) in [(false, false), (true, false), (false, true), (true, true)] {
        let case = format!("used {used}, moved {moved}");
        let dir = vectorcraft_testkit::TempDir::new("freehand-print-placed-brush");
        let mut s = open_colored(&dir, &red, false);
        let line = colored_picture_in_a_brush(&mut s);
        if used {
            draw_with_the_brush(&mut s, line);
        }
        let placed = dir.join("mark.vectorcraft");
        s.execute("document.save", &json!({"path": placed})).unwrap();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let r = s.execute("file.place", &json!({"path": placed, "link": true})).unwrap();
        assert_eq!(r["linked"], true, "{case}: {r}");
        if moved {
            let effect = json!({"ids": r["ids"], "item": null, "effect": "distort.transform", "params": {"moveH": 10}});
            s.execute("effect.apply", &effect).unwrap();
        }
        write_gray_with_alpha(&dir.join("logo.png"));
        for (command, params) in [("print.preview", json!({})), ("file.print", json!({"format": "pdf"}))] {
            let r = s.execute(command, &params).unwrap();
            assert_eq!(notes_of(&r, "logo.png"), usize::from(used), "{command}, {case}: {r}");
        }
    }
}

/// A picture whose color its file does not take gives a warning only when it is on a printed sheet, also where
/// another picture of the same file prints. The preflight of a print job gives the same warning.
#[test]
fn printing_warns_only_of_the_color_of_pictures_on_its_sheets() {
    let red = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(255, 0, 0));
    let dir = vectorcraft_testkit::TempDir::new("freehand-print-off-sheet");
    let mut s = open_colored(&dir, &red, false);
    let [plain, colored] = linked_ids(&s)[..] else { panic!("two pictures") };
    s.edit("Plain", |d, _| {
        d.node_mut(vectorcraft_doc::NodeId(plain)).unwrap().extras_mut().colorize = None;
        Ok(())
    })
    .unwrap();
    write_gray_with_alpha(&dir.join("logo.png"));
    for on_sheet in [true, false] {
        if !on_sheet {
            s.execute("select.set", &json!({"ids": [colored]})).unwrap();
            s.execute("object.move", &json!({"dx": 4000, "dy": 0})).unwrap();
        }
        let jobs = [("print.preview", json!({})), ("file.print", json!({"format": "pdf"})), ("file.print", json!({"format": "postscript"}))];
        for (command, params) in jobs {
            let r = s.execute(command, &params).unwrap();
            assert_eq!(notes_of(&r, "logo.png"), usize::from(on_sheet), "{command} {params}, on the sheet: {on_sheet}: {r}");
        }
        let r = s.execute("document.preflight", &json!({"output": "print"})).unwrap();
        let notes = notes_of(&json!({"warnings": r["outputWarnings"]}), "logo.png");
        assert_eq!(notes, usize::from(on_sheet), "preflight, on the sheet: {on_sheet}: {r}");
    }
}

/// A picture in a placed document that prints gives the warning too. One on no sheet gives none, also when
/// printed objects of the document have the same ids as the pictures in the file.
#[test]
fn printing_warns_once_of_color_left_off_inside_a_placed_document() {
    let red = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(255, 0, 0));
    // Placed in the document itself, and in another placed document.
    for files in [&["mark.vectorcraft"][..], &["mark.vectorcraft", "around.vectorcraft"]] {
        let dir = vectorcraft_testkit::TempDir::new("freehand-placed-print-alpha");
        let mut s = open_colored(&dir, &red, false);
        let pictures = linked_ids(&s);
        for file in files {
            let placed = dir.join(file);
            s.execute("document.save", &json!({"path": placed})).unwrap();
            s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
            let r = s.execute("file.place", &json!({"path": placed, "link": true})).unwrap();
            assert_eq!(r["linked"], true, "{r}");
        }
        let placement = s.doc().unwrap().selection.objects.clone();
        write_gray_with_alpha(&dir.join("logo.png"));
        for on_sheet in [true, false] {
            if !on_sheet {
                s.execute("object.move", &json!({"dx": 4000, "dy": 0})).unwrap();
                s.edit("Same ids", |d, _| {
                    let layer = d.default_layer();
                    for id in pictures.iter().map(|id| vectorcraft_doc::NodeId(*id)).filter(|id| !placement.contains(id)) {
                        assert!(d.node(id).is_none(), "{id:?} is free");
                        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 60.0, 60.0));
                        d.insert(layer, 0, vectorcraft_doc::Node::path(id, square, vectorcraft_doc::Appearance::default_art()))?;
                    }
                    Ok(())
                })
                .unwrap();
                let doc = &s.doc().unwrap().doc;
                assert!(pictures.iter().any(|id| doc.node(vectorcraft_doc::NodeId(*id)).is_some_and(|n| n.path_data().is_some())));
            }
            for (command, params) in [("print.preview", json!({})), ("file.print", json!({"format": "pdf"}))] {
                let r = s.execute(command, &params).unwrap();
                assert_eq!(notes_of(&r, "logo.png"), usize::from(on_sheet), "{command}, {files:?}, on the sheet: {on_sheet}: {r}");
            }
        }
    }
}

/// Export reads a file that turned up after the drawing was opened, before Update Links does.
#[test]
fn an_export_draws_a_color_picture_that_turned_up_later_in_its_own_colors() {
    let dir = vectorcraft_testkit::TempDir::new("freehand-export-later");
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": write_see_through(dir.join("mark.fh9"))})).unwrap();
    write_picture(&dir.join("logo.png"));
    let out = dir.join("out.png");
    s.execute("document.export", &json!({"format": "png", "path": out.to_string_lossy()})).unwrap();
    let pixels = image::open(&out).unwrap().into_rgba8();
    // The red pixel of the turned picture is at its lower left, on a page 200 pt wide.
    let at = |points: u32| points * pixels.width() / 200;
    let [r, g, b, a] = pixels.get_pixel(at(57), at(163)).0;
    assert!(r > 200 && g < 60 && b < 60 && a == 255, "{:?}", [r, g, b, a]);
}

/// The files all get one link path, because the folders of stored paths of another system are left off.
#[test]
fn relinking_all_instances_keeps_apart_files_of_one_name_from_different_folders() {
    let dir = vectorcraft_testkit::TempDir::new("freehand-one-name");
    let place = dir.join("logo.png");
    let here = place.to_string_lossy().into_owned();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    // Each file is in two drawings, and each drawing shows its file twice. Two files are written in
    // another case the second time. The third one is beside the drawings, named with its path and without.
    let mut first = vec!["Disk:one:logo.png", "Disk:two:logo.png", here.as_str()];
    let mut second = vec!["disk:One:logo.png", "Disk:two:logo.png", ""];
    // These are places of their own on Windows.
    if !cfg!(windows) {
        first.extend([r"C:\one\logo.png", "C:/two/logo.png"]);
        second.extend([r"c:\One\logo.png", "c:/Two/logo.png"]);
    }
    let mut files = vec![std::collections::BTreeSet::new(); first.len()];
    let mut placed = std::collections::BTreeSet::new();
    for (file, path) in first.iter().chain(&second).enumerate() {
        let drawing = dir.join("mark.fh9");
        std::fs::write(&drawing, vectorcraft_freehand::synth::linked_image("logo.png", path.as_bytes(), 9)).unwrap();
        s.execute("file.place", &json!({"path": drawing.to_string_lossy()})).unwrap();
        s.doc().unwrap().doc.visit_stored(|n, _| {
            if let vectorcraft_doc::NodeKind::Image(image) = &n.kind
                && placed.insert(n.id.0)
            {
                assert_eq!(std::path::Path::new(&image.link.as_ref().unwrap().path), place);
                files[file % first.len()].insert(n.id.0);
            }
        });
    }
    let other = dir.join("other.png");
    write_picture(&other);
    for ids in files {
        assert_eq!(ids.len(), 4);
        let r = s.execute("links.relink", &json!({"ids": [ids.first()], "path": other.to_string_lossy(), "scope": "all"})).unwrap();
        let changed: std::collections::BTreeSet<u64> = r["relinked"].as_array().unwrap().iter().filter_map(serde_json::Value::as_u64).collect();
        assert_eq!(changed, ids, "the file in both of its drawings: {r}");
    }
}

/// The missing picture of a drawing in each of two folders is looked for beside its drawing, but both
/// have the same stored path.
#[test]
fn relinking_all_instances_takes_one_missing_file_of_drawings_in_two_folders() {
    let dir = vectorcraft_testkit::TempDir::new("freehand-two-folders");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    for folder in ["one", "two"] {
        std::fs::create_dir(dir.join(folder)).unwrap();
        let drawing = write_linked(dir.join(folder).join("mark.fh9"), "logo.png");
        s.execute("file.place", &json!({"path": drawing})).unwrap();
    }
    let paths: std::collections::BTreeSet<_> = linked_images(&s).into_iter().map(|image| image.link.unwrap().path).collect();
    assert_eq!(paths.len(), 2, "{paths:?}");
    let mut ids = vec![];
    s.doc().unwrap().doc.visit_images(|n, _| ids.push(n.id.0));
    let other = dir.join("other.png");
    write_picture(&other);
    s.execute("links.relink", &json!({"ids": [ids[0]], "path": other.to_string_lossy(), "scope": "all"})).unwrap();
    let widths: Vec<_> = linked_images(&s).iter().map(|image| image.width).collect();
    assert_eq!(widths, [3; 4]);
}

/// A picture that was missing when its drawing was placed and one read since then are linked to one path.
#[test]
fn relinking_all_instances_takes_a_missing_picture_and_one_read_later() {
    let dir = vectorcraft_testkit::TempDir::new("freehand-read-later");
    let drawing = write_linked(dir.join("mark.fh9"), "logo.png");
    let other = dir.join("other.png");
    image::RgbImage::from_pixel(5, 4, image::Rgb([0, 0, 255])).save_with_format(&other, image::ImageFormat::Png).unwrap();
    for pick in 0..4 {
        let _ = std::fs::remove_file(dir.join("logo.png"));
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
        s.execute("file.place", &json!({"path": drawing})).unwrap();
        write_picture(&dir.join("logo.png"));
        s.execute("file.place", &json!({"path": drawing})).unwrap();
        let mut ids = vec![];
        s.doc().unwrap().doc.visit_stored(|n, _| {
            if matches!(n.kind, vectorcraft_doc::NodeKind::Image(_)) {
                ids.push(n.id.0);
            }
        });
        assert_eq!(linked_images(&s).iter().filter(|image| image.width == 3).count(), 2, "two are read");
        s.execute("links.relink", &json!({"ids": [ids[pick]], "path": other.to_string_lossy(), "scope": "all"})).unwrap();
        assert!(linked_images(&s).iter().all(|image| (image.width, image.height) == (5, 4)), "from image {pick}");
    }
}

/// A link that is only a file name, or a path of another system, would otherwise be looked for in the
/// folder of the document the drawing is placed into.
#[test]
fn a_placed_drawing_keeps_its_missing_picture_linked_to_its_own_folder() {
    let dir = vectorcraft_testkit::TempDir::new("freehand-place");
    let drawing = dir.join("mark.fh9");
    // The last one is a place of its own on Windows.
    let stored: &[&[u8]] = &[b"", b"Disk:art:logo.png", br"C:\art\logo.png"];
    for path in &stored[..if cfg!(windows) { 2 } else { 3 }] {
        std::fs::write(&drawing, vectorcraft_freehand::synth::linked_image("logo.png", path, 9)).unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
        let r = s.execute("file.place", &json!({"path": drawing.to_string_lossy()})).unwrap();
        let warned = r["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("'logo.png' wasn't found"));
        assert!(warned, "{r}");
        let paths: Vec<_> = linked_images(&s).into_iter().map(|image| std::path::PathBuf::from(image.link.unwrap().path)).collect();
        assert_eq!(paths, [dir.join("logo.png"), dir.join("logo.png")]);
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
