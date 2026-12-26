//! FreeHand documents opened through `document.open`: pages, layers, paths and paints.

use super::*;
use serde_json::json;

include!("../../tests/support/cmd/fileio/tests_freehand.rs");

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
