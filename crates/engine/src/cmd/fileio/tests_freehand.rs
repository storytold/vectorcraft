//! FreeHand documents opened through `document.open`: pages, layers, paths and paints.

use super::*;
use serde_json::json;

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

/// A 24-bit BMP of 3 by 2 pixels: red in the top-left corner, white elsewhere.
fn small_bmp() -> Vec<u8> {
    let mut bmp = b"BM".to_vec();
    bmp.extend(78u32.to_le_bytes());
    bmp.extend([0; 4]);
    bmp.extend(54u32.to_le_bytes());
    bmp.extend(40u32.to_le_bytes());
    bmp.extend(3i32.to_le_bytes());
    bmp.extend(2i32.to_le_bytes());
    bmp.extend([1, 0, 24, 0]);
    bmp.extend([0; 4]);
    bmp.extend(24u32.to_le_bytes());
    bmp.extend([0; 16]);
    // Rows run from the bottom up, in blue, green, red order, each padded to 12 bytes.
    bmp.extend([255; 9]);
    bmp.extend([0; 3]);
    bmp.extend([0, 0, 255]);
    bmp.extend([255; 6]);
    bmp.extend([0; 3]);
    bmp
}

fn images(doc: &vectorcraft_doc::Document) -> Vec<vectorcraft_doc::ImageObject> {
    let mut found = Vec::new();
    for layer in &doc.layers {
        walk(layer, &mut |n| {
            if let vectorcraft_doc::NodeKind::Image(image) = &n.kind {
                found.push((**image).clone());
            }
        });
    }
    found
}

#[test]
fn a_placed_image_opens_embedded_where_the_file_puts_it() {
    use kurbo::Point;

    for version in 8..=11 {
        let bytes = vectorcraft_freehand::synth::placed_image(&small_bmp(), version);
        let before = vectorcraft_doc::decode::decodes();
        let (doc, warnings) = freehand::import(&bytes).unwrap();
        assert_eq!(vectorcraft_doc::decode::decodes() - before, 1, "v{version}: both instances use one decoded file");
        assert!(warnings.is_empty(), "v{version}: {warnings:?}");
        let images = images(&doc);
        let [first, second] = images.as_slice() else { panic!("v{version}: {} images", images.len()) };
        assert_eq!((first.width, first.height), (3, 2), "v{version}");
        assert_eq!(first.key, second.key, "v{version}");
        assert_eq!(doc.images.len(), 1, "v{version}");
        // The picture is turned a quarter to the left, so its top edge runs up the page.
        for (image, x) in [(first, 50.0), (second, 110.0)] {
            for (pixel, page) in [((0.0, 0.0), (x, 170.0)), ((3.0, 0.0), (x, 130.0)), ((0.0, 2.0), (x + 30.0, 170.0))] {
                let at = image.xf * Point::from(pixel);
                assert!((at - Point::from(page)).hypot() < 1e-3, "v{version}: {pixel:?} at {at:?}");
            }
        }
        let blob = doc.image_blob(first).expect("an embedded image");
        let (pixels, _) = vectorcraft_doc::decode::decode_within(&blob.bytes, 1 << 20).unwrap().expect("small");
        let pixels = pixels.into_rgba8();
        assert_eq!(pixels.get_pixel(0, 0).0, [255, 0, 0, 255], "v{version}: the top-left pixel");
        assert_eq!(pixels.get_pixel(0, 1).0, [255; 4], "v{version}: the pixel below it");
    }
}

#[test]
fn a_placed_image_that_cannot_be_decoded_leaves_the_rest_of_the_drawing() {
    let bytes = vectorcraft_freehand::synth::placed_image(b"not an image file", 9);
    let (doc, warnings) = freehand::import(&bytes).unwrap();
    assert_eq!(warnings, ["FreeHand: a placed image that is damaged or in a format that could not be read was left out."]);
    assert!(images(&doc).is_empty() && doc.images.is_empty());
    let mut paths = 0;
    walk(&doc.layers[0], &mut |n| paths += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. })));
    assert_eq!(paths, 1);
}

/// The 100 by 80 page of `doc` at four times its size. Returns the color at a page point.
fn drawn(doc: &vectorcraft_doc::Document) -> impl Fn(f64, f64) -> [u8; 4] {
    let img = vectorcraft_render::Renderer::new().render_region(doc, doc.artboards[0].rect, 4.0, false);
    let (rgba, width) = (img.to_straight(), img.width as usize);
    move |x, y| {
        let at = ((y * 4.0) as usize * width + (x * 4.0) as usize) * 4;
        [rgba[at], rgba[at + 1], rgba[at + 2], rgba[at + 3]]
    }
}

#[test]
fn a_tile_fill_opens_as_a_pattern_swatch_that_repeats_from_the_lower_left_corner() {
    use vectorcraft_color::Paint;
    use vectorcraft_freehand::synth::{Tiling, tile_fill};

    let (doc, warnings) = freehand::import(&tile_fill(Tiling::default(), 11)).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let [pattern] = doc.patterns.as_slice() else { panic!("{:?}", doc.patterns) };
    assert_eq!((pattern.tile.width(), pattern.tile.height()), (10.0, 20.0));
    let swatch = doc.swatches.iter().find(|s| matches!(&s.paint, Paint::Pattern { pattern: name, .. } if *name == pattern.name));
    assert!(swatch.is_some(), "the pattern is in the Swatches panel");

    // The tile is 10 by 20, with a red square of 4 in its lower left corner.
    let color = drawn(&doc);
    for (x, y) in [(2.0, 78.0), (12.0, 78.0), (92.0, 78.0), (2.0, 58.0), (52.0, 18.0)] {
        assert_eq!(color(x, y), [255, 0, 0, 255], "({x}, {y})");
    }
    for (x, y) in [(7.0, 78.0), (2.0, 70.0), (52.0, 10.0)] {
        assert_eq!(color(x, y)[3], 0, "({x}, {y}) is empty in the tile");
    }
}

#[test]
fn a_turned_tile_fill_repeats_along_its_turned_sides_with_a_warning() {
    use vectorcraft_freehand::synth::{Tiling, tile_fill};

    let (doc, warnings) = freehand::import(&tile_fill(Tiling { turn: 90.0, ..Tiling::default() }, 9)).unwrap();
    assert!(matches!(warnings.as_slice(), [w] if w.contains("tile fills that are turned")), "{warnings:?}");
    // The lower side of the tile runs up the page and its left side runs to the left, so the
    // square is in the lower right corner of a tile 20 wide and 10 high.
    let color = drawn(&doc);
    for (x, y) in [(18.0, 78.0), (18.0, 68.0), (38.0, 78.0)] {
        assert_eq!(color(x, y), [255, 0, 0, 255], "({x}, {y})");
    }
    for (x, y) in [(2.0, 78.0), (12.0, 78.0), (18.0, 73.0)] {
        assert_eq!(color(x, y)[3], 0, "({x}, {y}) is empty in the tile");
    }
}

#[test]
fn a_blend_opens_live_with_its_steps_between_its_objects() {
    use vectorcraft_doc::NodeKind;

    let (doc, warnings) = freehand::import(&vectorcraft_freehand::synth::blend_of_groups(9)).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let layer = doc.layers[0].children().unwrap();
    let [blend, triangle] = layer.as_slice() else { panic!("{layer:?}") };
    assert!(matches!(triangle.kind, NodeKind::Path { .. }), "{:?}", triangle.kind);
    let NodeKind::Blend { children, spec } = &blend.kind else { panic!("{:?}", blend.kind) };
    assert_eq!(blend.knockout, vectorcraft_doc::Knockout::On, "translucent steps do not show through each other");
    let boxes: Vec<_> = vectorcraft_doc::live::blend_expand(children, spec).iter().map(|n| n.geometric_bounds().unwrap()).collect();
    let [first, .., last] = boxes.as_slice() else { panic!("{boxes:?}") };
    assert_eq!(boxes.len(), 5, "two groups and three steps");
    assert!(last.x0 > first.x1, "the groups stand apart: {boxes:?}");
    for (i, found) in boxes.iter().enumerate() {
        let wanted = *first + (last.origin() - first.origin()) * (i as f64 / 4.0);
        assert!((found.origin() - wanted.origin()).hypot() < 1e-6 && (found.size() - wanted.size()).to_vec2().hypot() < 1e-6, "step {i}: {found:?}");
    }
}

fn walk(n: &vectorcraft_doc::Node, f: &mut impl FnMut(&vectorcraft_doc::Node)) {
    f(n);
    if let Some(kids) = n.children() {
        for kid in kids {
            walk(kid, f);
        }
    }
}

/// The line and the arrowhead outlines each stroke of `doc` paints, in the order the file stores them.
fn painted_strokes(doc: &vectorcraft_doc::Document) -> Vec<(kurbo::BezPath, Vec<kurbo::BezPath>)> {
    let mut out = Vec::new();
    walk(&doc.layers[0], &mut |n| {
        if let vectorcraft_doc::NodeKind::Path { path, .. } = &n.kind
            && let Some(stroke) = n.appearance.stroke()
        {
            let line = path.to_bezpath();
            let pieces = vectorcraft_doc::arrow::stroke_pieces(&line, stroke);
            out.push((pieces.line.into_owned(), pieces.heads.into_iter().map(|head| head.outline).collect()));
        }
    });
    out
}

/// The art is taller above its middle than below it, so a head that is mirrored, turned the wrong way
/// or measured from the wrong end lands somewhere else.
#[test]
fn freehand_arrowheads_stand_past_the_ends_of_a_line_that_keeps_its_length() {
    use kurbo::{Rect, Shape};

    let bytes = vectorcraft_freehand::synth::arrow_lines(5, &[[-0.25, 0.5], [1.0, 0.0], [-0.25, -0.25]], 9);
    let (doc, warnings) = freehand::import(&bytes).unwrap();
    assert_eq!(
        warnings,
        ["FreeHand: arrowheads were sized by the width of their line, and can be a little larger or smaller than in the drawing (4)."]
    );
    // On lines 2 pt wide, from 20 to 120 across: the tip is 8 pt past the end, and the back 2 pt before it.
    let start = |y: f64| Rect::new(12.0, y - 2.0, 22.0, y + 4.0);
    let end = |y: f64| Rect::new(118.0, y - 4.0, 128.0, y + 2.0);
    let expected = [(80.0, vec![start(80.0)]), (70.0, vec![end(70.0)]), (60.0, vec![start(60.0), end(60.0)]), (50.0, vec![])];
    let painted = painted_strokes(&doc);
    assert_eq!(painted.len(), 5);
    let near = |got: Rect, want: Rect| {
        let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
        assert!(off.iter().all(|d| d.abs() < 1e-3), "{got:?}, not {want:?}");
    };
    for ((line, heads), (y, wanted)) in painted.iter().zip(expected) {
        near(line.bounding_box(), Rect::new(20.0, y, 120.0, y));
        assert_eq!(heads.len(), wanted.len(), "the line at {y}");
        for (head, want) in heads.iter().zip(wanted) {
            near(head.bounding_box(), want);
        }
    }
    assert!(painted[4].1.is_empty(), "a closed path has no ends");
}

#[test]
fn a_freehand_arrowhead_past_the_limits_is_left_off_with_a_warning() {
    // 20 units are 80 line widths, and an arrowhead has room for 64.
    let bytes = vectorcraft_freehand::synth::arrow_lines(5, &[[-0.25, 0.5], [20.0, 0.0], [-0.25, -0.5]], 9);
    let (doc, warnings) = freehand::import(&bytes).unwrap();
    assert_eq!(warnings, ["FreeHand: arrowheads that are too large or have too many points were left off (4)."]);
    let painted = painted_strokes(&doc);
    assert_eq!(painted.len(), 5);
    assert!(painted.iter().all(|(line, heads)| heads.is_empty() && !line.elements().is_empty()));
}

/// Art that lies wholly on the line's side of 0, 0 still ends the line at 0, 0.
#[test]
fn a_freehand_arrowhead_that_ends_before_its_line_leaves_the_line_whole() {
    use kurbo::Shape;

    let bytes = vectorcraft_freehand::synth::arrow_lines(5, &[[-2.0, 0.5], [-1.0, 0.0], [-2.0, -0.5]], 9);
    let (doc, _) = freehand::import(&bytes).unwrap();
    let painted = painted_strokes(&doc);
    let (line, heads) = &painted[1];
    assert!((line.bounding_box().x1 - 120.0).abs() < 1e-3);
    let head = heads.first().expect("an end").bounding_box();
    // One unit is 8 pt on a line 2 pt wide.
    assert!((head.x0 - 104.0).abs() < 1e-3 && (head.x1 - 112.0).abs() < 1e-3, "{head:?}");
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
fn a_freehand_drawing_in_a_macbinary_file_opens_by_any_name() {
    let file = vectorcraft_freehand::synth::macbinary(b"Drawing", &vectorcraft_freehand::synth::demo_at(11));
    for name in ["drawing.fh11", "renamed.bin"] {
        let mut s = Session::new();
        let opened = open_bytes(&mut s, name, &file, None).unwrap();
        assert_eq!(opened["format"], "freehand", "{name}");
    }
    // The same wrapper around something else is not taken for a drawing.
    let other = vectorcraft_freehand::synth::macbinary(b"FreeHand11 notes", b"plain text");
    assert!(detect("renamed.bin", &other).is_none());
}

#[test]
fn incomplete_freehand_tails_stop_at_the_probe_even_with_a_pict_frame() {
    use std::io::Cursor;
    let frame = [0, 0, 0, 0, 0, 0, 0, 100, 0, 100, 0x11, 1, 0xff];
    let bare = vectorcraft_freehand::synth::with_pict_header(&frame).unwrap();
    let offset = u32::from_be_bytes(bare[8..12].try_into().unwrap()) as usize;
    assert!(vectorcraft_metafile::is_pict(&bare));
    // Include every possible cut in the dictionary, type count and type IDs.
    for cut in 512 + frame.len()..bare.len() {
        let mut input = Cursor::new(&bare);
        let result = read_document_stream("drawing.bin", &mut input, cut - 1);
        assert_eq!(input.position(), cut as u64, "read beyond {cut}, dictionary at {offset}");
        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::InvalidData);
    }
    // The same prefix as a complete file can still be a picture.
    assert_eq!(detect("picture.pct", &bare[..=offset]).unwrap().id, "pict");
    let encoded = vectorcraft_format::base64_encode(&bare);
    assert!(check_document_data("drawing.bin", &encoded, offset).is_err());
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

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn place_and_open_refuse_oversized_freehand_before_handing_bytes_to_the_reader() {
    use std::io::Write;
    let dir = vectorcraft_testkit::TempDir::new("freehand-oversized");
    let path = dir.join("renamed.bin");
    let mut file = std::fs::File::create_new(&path).unwrap();
    file.write_all(b"AGD6").unwrap();
    file.set_len(freehand_input_limit() as u64 + 32).unwrap();
    drop(file);
    let name = path.to_str().unwrap();
    let p = json!({"path": name});
    let placed = importer::place_source(&p, "file.place", None).err().unwrap();
    let opened = importer::read_path(name, &p).unwrap_err();
    let scoped = with_read_limit(4, || read_document_file(name)).unwrap_err();
    for error in [placed, opened] {
        assert!(error.to_string().ends_with("the FreeHand file is larger than can be read"), "{error}");
    }
    assert_eq!(scoped.to_string(), READ_TOO_LARGE);
}

#[test]
fn inline_freehand_checks_decoded_bytes_including_padding_and_whitespace() {
    let encoded = |bytes: &[u8]| vectorcraft_format::base64_encode(bytes).replace('Q', " Q\n");
    let data = encoded(b"AGD6.....more");
    let error = check_document_data("renamed.bin", &data, 8).unwrap_err();
    assert_eq!(error.to_string(), "the FreeHand file is larger than can be read");
    assert!(check_document_data("exact.fh11", &encoded(b"AGD6...."), 8).is_ok());
    assert!(check_document_data("renamed.fh11", &encoded(b"%PDF-1.7 data"), 8).is_ok());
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
