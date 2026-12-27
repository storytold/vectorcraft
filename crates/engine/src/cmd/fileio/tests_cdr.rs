//! `.cdr` drawings: Open, Place and New from Template, by extension and by content, mapped to
//! artboards, layers, guides, live shapes, solid paint and strokes.

use super::*;
use craft_cdr::synth::{self, V, chunk, list};
use serde_json::json;
use vectorcraft_doc::{LiveShape, Node, NodeKind};

include!("../../tests/support/cmd/fileio/tests_cdr.rs");
include!("../../tests/support/cmd/fileio/tests_cdr_import.rs");

#[test]
fn versions_3_and_4_open_and_place_as_editable_art() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::appearance::{AppearanceItem, LineCap, LineJoin};
    for version in [300, 400] {
        let bytes = synth::sample(version, false);
        let mut s = Session::new();
        // By its name, and by its content under another name.
        for name in ["drawing.cdr", "renamed.bin"] {
            let r = open_bytes(&mut s, name, &bytes, None).unwrap();
            assert_eq!(r["format"], "cdr", "{version} {name}");
            let w: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(|w| w.as_str()).collect();
            assert!(w.iter().any(|w| w.contains("CDR blends, drop shadows")) && !w.iter().any(|w| w.contains("damaged")), "{version}: {w:?}");
            // The object left out lies in no PowerClip frame.
            assert!(!w.iter().any(|w| w.contains("PowerClip")), "{version}: {w:?}");
        }
        let doc = &s.doc().unwrap().doc;
        assert_eq!((doc.artboards[0].rect.width().round(), doc.artboards[0].rect.height().round()), (612.0, 792.0), "{version}");
        let names: Vec<String> = doc.layers.iter().map(|l| l.name.clone().unwrap_or_default()).collect();
        assert_eq!(names.last().map(String::as_str), Some("Art"), "{version}: {names:?}");
        assert_eq!(paths(doc).len(), 6, "{version}");
        let rect = sample_rect(doc);
        let NodeKind::Path { live: Some(live), path, .. } = &rect.kind else { unreachable_in_test() };
        let LiveShape::Rectangle { radii, .. } = **live else { unreachable_in_test() };
        assert!(radii.iter().all(|r| (r - 5.0).abs() < 0.1), "{version}: {radii:?}");
        // 100 pt left of and above the page centre, y pointing down in the document.
        let b = path.bounds().unwrap();
        assert!((b.x0 - 206.0).abs() < 0.2 && (b.y1 - 296.0).abs() < 0.2, "{version}: {b:?}");
        let [AppearanceItem::Fill(fill), AppearanceItem::Stroke(stroke)] = rect.appearance.items.as_slice() else {
            panic!("{version}: {:?}", rect.appearance.items)
        };
        assert_eq!(fill.paint, Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)), "{version}");
        assert!((stroke.width - 2.0).abs() < 0.05, "{version}: {}", stroke.width);
        assert_eq!((stroke.cap, stroke.join), (LineCap::Round, LineJoin::Round), "{version}");
        s.execute("file.new", &json!({"width":100,"height":100})).unwrap();
        s.execute("file.place", &json!({"name":"art.cdr", "dataBase64":vectorcraft_format::base64_encode(&bytes)})).unwrap();
        assert!(s.doc().unwrap().doc.layers.iter().any(|l| !l.children().unwrap().is_empty()), "{version}");
    }
}

/// Artistic text of a version 8 or 13 drawing opens as point type and paragraph text as area type
/// in its frame, in the font, size and color its style gives, and the warnings do not say that
/// text was left out.
#[test]
fn text_opens_as_point_and_area_type() {
    use synth::{TxPara, TxText};
    let family = "Beside CDR Test Sans";
    let dir = vectorcraft_testkit::TempDir::new("cdr-font-notes");
    std::fs::create_dir(dir.join("Fonts")).unwrap();
    std::fs::write(dir.join("Fonts").join("broken.ttf"), b"not a font").unwrap();
    for version in [800, 1300] {
        let v = V(version);
        let settings = vec![
            synth::mcfg(v, 612.0, 792.0),
            list(b"fntt", vec![synth::font_record(v, 2, 0, family)]),
            list(b"filt", vec![chunk(b"fild", v.fill(7, &synth::color(5, [0, 0, 255, 0])))]),
            synth::stlt_text(
                v,
                &[(0x40, 7)],
                &[synth::FontRow { id: 0x10, font: 2, charset: 0, size: 18.0, style: 0x40 }],
                &[(0x20, 2)],
                &[synth::TextStyle { id: 0x30, parent: 0, fill: 0x40, font: 0x10, align: 0x20 }],
            ),
        ];
        let style = (200, 0x30u32.to_le_bytes().to_vec());
        let artistic = TxText { frame: 9, artistic: true, on_path: false, frame_34: false, paras: vec![TxPara::plain(0x30, "Hi")] };
        let point = synth::text_object(v, 4, std::slice::from_ref(&style), Some([1.0, 0.0, 0.0, 1.0, 10.0, -20.0]), &artistic);
        let flowed = TxText { frame: 10, artistic: false, on_path: false, frame_34: false, paras: vec![TxPara::plain(0x30, "one")] };
        let area = synth::text_object(v, 6, &[style, synth::frame_arg(v, 200.0, 100.0)], None, &flowed);
        let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", vec![point, area])]);
        let bytes = synth::file_of(version, vec![list(b"doc ", settings), page]);
        let (doc, warnings) = super::cdr::import(&bytes).unwrap();
        assert!(!warnings.iter().any(|w| w.contains("left out")), "{version}: {warnings:?}");
        let texts: Vec<vectorcraft_doc::TextObject> =
            paths(&doc).into_iter().filter_map(|n| if let NodeKind::Text(t) = n.kind { Some(*t) } else { None }).collect();
        // Bottom to top: the paragraph text, then the artistic text in front of it.
        let [flowed, artistic] = texts.as_slice() else { panic!("{version}: {texts:?}") };
        assert_eq!((artistic.plain_text(), flowed.plain_text()), ("Hi".to_string(), "one".to_string()), "{version}");
        assert_eq!(artistic.kind, vectorcraft_doc::TextKind::Point, "{version}");
        // 10 pt right of and 20 pt below the centre of the 612 × 792 page.
        let start = artistic.xf * kurbo::Point::ZERO;
        assert!((start.x - 316.0).abs() < 0.01 && (start.y - 416.0).abs() < 0.01, "{version}: {start:?}");
        let frame = flowed.area_frame().and_then(|f| f.bounds()).unwrap_or_else(|| panic!("{version}: {:?}", flowed.kind));
        assert!((frame.width() - 200.0).abs() < 0.01 && (frame.height() - 100.0).abs() < 0.01, "{version}: {frame:?}");
        let style = &artistic.runs[0].style;
        assert_eq!((style.font_family.as_str(), (style.size * 100.0).round() / 100.0), (family, 18.0), "{version}");
        assert_eq!(artistic.para.justify, vectorcraft_doc::Justify::Center, "{version}");
        let vectorcraft_color::Paint::Solid { color, .. } = &style.fill else { panic!("{version}: {:?}", style.fill) };
        let [r, _, b] = color.to_rgb();
        assert!(r > 0.99 && b < 0.01, "{version}: {color:?}");

        let path = dir.join(format!("drawing-{version}.cdr"));
        std::fs::write(&path, &bytes).unwrap();
        let mut s = Session::new();
        // test-lint: allow shared-state the one font file cannot be read, so the fonts stay as they are
        let opened = s.execute("document.open", &json!({"path": path, "loadDocumentFonts": true})).unwrap();
        assert!(opened["warnings"].to_string().contains("broken.ttf wasn't loaded"), "{version}: {opened}");
        assert!(s.doc().unwrap().import_losses.is_empty(), "{version}: {opened}");
    }
}

/// Shapes filled with one picture share its swatch and its stored image, each placing the tiles at
/// its own corner. A turned and scaled shape has upright tiles of the same size at the corner of
/// its box. A fill with tiles of another size scales the swatch.
#[test]
fn shapes_filled_with_one_picture_share_its_swatch_and_image() {
    let v = V(1300);
    let gray = bitmap(5, 8, vec![0, 128, 255], vec![1, 2, 3]);
    let larger = synth::Tile { size: [254_000, 127_000], ..TILE };
    let bytes = tiled_drawing(
        vec![v.tiles(1, TILE, None), v.tiles(2, larger, None)],
        vec![synth::bmp(v, 9, &gray, None)],
        vec![
            filled_square(1, Some([1.0, 0.0, 0.0, 1.0, 100.0, 50.0]), vec![]),
            // Turned a quarter and doubled: a box of 80 points from (-80, 0).
            filled_square(1, Some([0.0, 2.0, -2.0, 0.0, 0.0, 0.0]), vec![]),
            filled_square(2, None, vec![]),
        ],
    );
    let (doc, warnings) = super::cdr::import(&bytes).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let fills: Vec<_> = paths(&doc).iter().flat_map(pattern_fills).collect();
    // Bottom to top.
    let [large, turned, moved] = fills.as_slice() else { panic!("{fills:?}") };
    assert_eq!([&turned.0, &large.0], [&moved.0; 2]);
    // Each fill's first tile, twice as large on the last shape.
    let tile = doc.pattern(&moved.0).unwrap().tile;
    for (fill, at) in [(moved, [406.0, 328.0, 442.0, 346.0]), (turned, [226.0, 378.0, 262.0, 396.0]), (large, [306.0, 360.0, 378.0, 396.0])] {
        let first = fill.1.transform_rect_bbox(tile);
        let got = [first.x0, first.y0, first.x1, first.y1];
        for (a, b) in got.iter().zip(at) {
            assert!((a - b).abs() < 1e-2, "{got:?} is not {at:?}");
        }
    }
    assert_eq!((doc.patterns.len(), doc.images.len()), (1, 1));
    // Placed in another document, the art brings its swatches and the image along.
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":100,"height":100})).unwrap();
    s.execute("file.place", &json!({"name":"art.cdr", "dataBase64":vectorcraft_format::base64_encode(&bytes)})).unwrap();
    let placed = &s.doc().unwrap().doc;
    let used: Vec<_> = paths(placed).iter().flat_map(pattern_fills).collect();
    assert_eq!(used.len(), 3);
    for (name, _) in &used {
        assert!(placed.pattern(name).is_some(), "{name}");
    }
}
