//! `.cdr` drawings as documents: artboards, layers, guides, live shapes, solid paint and strokes.

use craft_cdr::synth::{self, V, chunk, list};
use vectorcraft_doc::{Node, NodeKind};

include!("../../engine/src/tests/support/cmd/fileio/tests_cdr_readers.rs");
include!("../../engine/src/tests/support/cmd/fileio/tests_cdr_import.rs");

/// A drawing of version 11 with a rectangle.
#[cfg(not(target_family = "wasm"))]
fn rectangle_drawing() -> Vec<u8> {
    let v = V(1100);
    let rect = synth::object(v, 1, &[(30, v.rect(30.0, 10.0, 0.0))], None);
    let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", vec![rect])]);
    synth::riff(1100, &[chunk(b"vrsn", 1100u16.to_le_bytes().to_vec()), page])
}

/// What the first bytes and the directory of a file say doesn't hold once the file has changed.
#[test]
fn a_file_that_changes_while_it_is_looked_at_is_not_told_apart() {
    use vectorcraft_doc::source::{OpenFile, SourceError};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("archive.zip");
    let mut bytes = b"PK\x03\x04".to_vec();
    bytes.resize(200 << 10, 0);
    std::fs::write(&path, &bytes).unwrap();
    let open = OpenFile::open(&path).unwrap();
    assert!(matches!(super::cdr::is_cdr_file(&open), Ok(false)));
    bytes.push(0);
    std::fs::write(&path, &bytes).unwrap();
    assert!(matches!(super::cdr::is_cdr_file(&open), Err(SourceError::Changed)));
}

/// A `.cmx` file with a square.
#[cfg(not(target_family = "wasm"))]
fn square_exchange_file() -> Vec<u8> {
    use craft_cdr::synth_cmx as cmx;
    exchange_file(cmx::square(&cmx::attrs(Some(1), None, false), 0, 0, 127_000))
}

/// A `.cmx` file with one drawing instruction.
fn exchange_file(drawing: Vec<u8>) -> Vec<u8> {
    use craft_cdr::synth_cmx as cmx;
    let page = [cmx::begin_page(Some((2_540_000, 2_540_000))), cmx::begin_layer("Art", None), drawing, cmx::end_layer(), cmx::end_page()];
    let mut parts = vec![cmx::cont(b'4', 1e-7), cmx::page(&page)];
    parts.extend(cmx::tables());
    cmx::riff(&parts)
}

/// A drawing of many chunks opens as one of one chunk does, from memory and from disk.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_drawing_of_many_chunks_opens_the_same() {
    use vectorcraft_doc::source::{OpenFile, Source, with_free};
    let dir = tempfile::tempdir().unwrap();
    for (name, bytes, whole, in_chunks) in [
        ("a.cdr", rectangle_drawing(), super::cdr::import as fn(&[u8]) -> _, super::cdr::import_in_chunks as fn(Source<'_>, u64) -> _),
        ("a.cmx", square_exchange_file(), super::cdr::import_cmx, super::cdr::import_cmx_in_chunks),
    ] {
        let path = dir.path().join(name);
        std::fs::write(&path, &bytes).unwrap();
        let file = OpenFile::open(&path).unwrap();
        let expected = whole(&bytes).unwrap();
        assert_eq!(paths(&expected.0).len(), 1, "{name}");
        for source in [Source::Borrowed(&bytes), Source::File(&file)] {
            let got = with_free(Some(1 << 40), None, || in_chunks(source, 64)).unwrap();
            assert_eq!(got, expected, "{name}");
        }
    }
}

/// A file longer than the reader's limit for one read opens when it fits in the free memory. The error
/// names the memory when it doesn't, and the size where the free memory isn't known.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_file_past_the_size_of_one_read_needs_the_free_memory_for_it() {
    use vectorcraft_doc::source::{OpenFile, Source, SourceError, with_free};
    let dir = tempfile::tempdir().unwrap();
    for (name, bytes, import) in [
        ("a.cdr", rectangle_drawing(), super::cdr::import_from as fn(Source<'_>) -> _),
        ("a.cmx", square_exchange_file(), super::cdr::import_cmx_from),
    ] {
        let path = dir.path().join(name);
        std::fs::write(&path, &bytes).unwrap();
        // The bytes past the drawing are never written, so they take no time.
        let long = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        long.set_len(craft_cdr::Limits::default().input as u64 + 1).unwrap();
        drop(long);
        let file = OpenFile::open(&path).unwrap();
        let open = |free| with_free(free, None, || import(Source::File(&file)));
        let (doc, _) = open(Some(4 << 30)).unwrap();
        assert_eq!(paths(&doc).len(), 1, "{name}");
        let refused = |free| open(free).unwrap_err().to_string();
        assert!(refused(Some(1 << 29)).contains(&SourceError::Memory.to_string()), "{name}");
        assert!(refused(None).contains("input size"), "{name}");
    }
}

#[test]
fn objects_keep_the_file_order_front_to_back() {
    let v = V(1100);
    let rect =
        |w: f64| synth::object(v, 1, &[(30, [v.coord(w), v.coord(10.0), v.coord(0.0), v.coord(0.0), v.coord(0.0), v.coord(0.0)].concat())], None);
    // The first object listed is the front-most.
    let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", vec![rect(30.0), rect(20.0)])]);
    let file = synth::riff(1100, &[chunk(b"vrsn", 1100u16.to_le_bytes().to_vec()), page]);
    let (doc, _) = super::cdr::import(&file).unwrap();
    let p = paths(&doc);
    let widths: Vec<f64> = p
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Path { path, .. } => path.bounds(),
            _ => None,
        })
        .map(|b| b.width().round())
        .collect();
    assert_eq!(widths, vec![20.0, 30.0], "bottom first");
}

#[test]
fn spot_colors_become_spot_swatches_and_cmyk_drawings_open_in_cmyk() {
    let v = V(1100);
    let spot = synth::color(25, [7, 0, 40, 0]);
    let cmyk = synth::color(2, [0, 100, 0, 0]);
    let doc = list(b"doc ", vec![list(b"filt", vec![chunk(b"fild", v.fill(1, &spot)), chunk(b"fild", v.fill(2, &cmyk))])]);
    let obj = |fill: u32| {
        synth::object(
            v,
            1,
            &[
                (20, fill.to_le_bytes().to_vec()),
                (30, [v.coord(10.0), v.coord(10.0), v.coord(0.0), v.coord(0.0), v.coord(0.0), v.coord(0.0)].concat()),
            ],
            None,
        )
    };
    let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", vec![obj(1), obj(2), obj(2)])]);
    let file = synth::riff(1100, &[chunk(b"vrsn", 1100u16.to_le_bytes().to_vec()), doc, page]);
    let (doc, warnings) = super::cdr::import(&file).unwrap();
    let s = doc.swatches.iter().find(|s| s.name == "Spot 0:7").unwrap();
    assert!(s.spot && s.global);
    assert!(warnings.iter().any(|w| w.contains("library colors")), "{warnings:?}");
    let filled_with_spot = paths(&doc).iter().any(|n| {
        n.appearance.items.iter().any(|i| matches!(i, vectorcraft_doc::appearance::AppearanceItem::Fill(f) if matches!(&f.paint, vectorcraft_color::Paint::Solid { swatch: Some(name), tint, .. } if name == "Spot 0:7" && (*tint - 0.4).abs() < 1e-6)))
    });
    assert!(filled_with_spot);
    assert_eq!(doc.color_mode, vectorcraft_doc::ColorMode::Cmyk);
}

#[test]
fn layers_of_one_name_on_a_page_stay_apart_and_pages_share_them() {
    let v = V(1100);
    let rect = || synth::object(v, 1, &[(30, [v.coord(5.0), v.coord(5.0), v.coord(0.0), v.coord(0.0), v.coord(0.0), v.coord(0.0)].concat())], None);
    let layer = |name: &str| synth::layer(v, [0, 0, 0, 0x98], name, vec![rect()]);
    // Front to back: A, B, A on each of two pages.
    let page = || synth::page(false, vec![layer("A"), layer("B"), layer("A")]);
    let file = synth::riff(1100, &[chunk(b"vrsn", 1100u16.to_le_bytes().to_vec()), page(), page()]);
    let (doc, _) = super::cdr::import(&file).unwrap();
    let names: Vec<String> = doc.layers.iter().map(|l| l.name.clone().unwrap_or_default()).collect();
    assert_eq!(names, ["A", "B", "A"]);
    assert!(doc.layers.iter().all(|l| l.children().unwrap().len() == 2), "one object from each page");
}

/// Pages that stack layers of the same names in another order keep their own order: the later
/// page gets a new layer rather than art under a layer it stacks above. A layer a later page adds
/// below the shared ones goes below them, and a page that shares no layer puts its layers on top.
#[test]
fn each_page_keeps_its_own_layer_order() {
    let v = V(1100);
    let rect = || synth::object(v, 1, &[(30, [v.coord(5.0), v.coord(5.0), v.coord(0.0), v.coord(0.0), v.coord(0.0), v.coord(0.0)].concat())], None);
    let page = |names: &[&str]| synth::page(false, names.iter().map(|n| synth::layer(v, [0, 0, 0, 0x98], n, vec![rect()])).collect());
    // Front to back on each page.
    for (second, want, counts) in [
        (&["A", "B"][..], vec!["A", "B", "A"], vec![1, 2, 1]),
        (&["B", "A", "C"][..], vec!["C", "A", "B"], vec![1, 2, 2]),
        (&["D", "C"][..], vec!["A", "B", "C", "D"], vec![1, 1, 1, 1]),
    ] {
        let file = synth::riff(1100, &[chunk(b"vrsn", 1100u16.to_le_bytes().to_vec()), page(&["B", "A"]), page(second)]);
        let (doc, _) = super::cdr::import(&file).unwrap();
        let names: Vec<String> = doc.layers.iter().map(|l| l.name.clone().unwrap_or_default()).collect();
        assert_eq!(names, want, "bottom to top, second page {second:?}");
        let got: Vec<usize> = doc.layers.iter().map(|l| l.children().unwrap().len()).collect();
        assert_eq!(got, counts, "second page {second:?}");
    }
}

/// Pages that alternate between two orders of the same layers reuse the layers made for each
/// order instead of adding layers page after page.
#[test]
fn pages_in_alternating_layer_orders_reuse_their_layers() {
    let v = V(1100);
    let rect = || synth::object(v, 1, &[(30, [v.coord(5.0), v.coord(5.0), v.coord(0.0), v.coord(0.0), v.coord(0.0), v.coord(0.0)].concat())], None);
    let page = |names: &[&str]| synth::page(false, names.iter().map(|n| synth::layer(v, [0, 0, 0, 0x98], n, vec![rect()])).collect());
    // Front to back on each page.
    let mut kids = vec![chunk(b"vrsn", 1100u16.to_le_bytes().to_vec())];
    kids.extend((0..6).map(|i| if i % 2 == 0 { page(&["B", "A"]) } else { page(&["A", "B"]) }));
    let (doc, _) = super::cdr::import(&synth::riff(1100, &kids)).unwrap();
    let names: Vec<String> = doc.layers.iter().map(|l| l.name.clone().unwrap_or_default()).collect();
    assert_eq!(names, ["A", "B", "A"], "bottom to top");
    let got: Vec<usize> = doc.layers.iter().map(|l| l.children().unwrap().len()).collect();
    assert_eq!(got, [3, 6, 3]);
}

#[test]
fn pages_and_the_guides_copied_onto_them_are_bounded() {
    let v = V(1100);
    let guide = |x: f64| {
        let mut g = vec![0; 12];
        g.extend(90_000_000i32.to_le_bytes());
        g.extend([v.coord(x), v.coord(0.0), v.coord(x), v.coord(10.0), v.coord(x), v.coord(0.0)].concat());
        synth::object(v, 0x16, &[(16000, g)], None)
    };
    let guides: Vec<_> = (0..200).map(|i| guide(f64::from(i))).collect();
    let mut kids = vec![chunk(b"vrsn", 1100u16.to_le_bytes().to_vec()), synth::page(true, vec![synth::layer(v, [0x0a, 0, 1, 0x98], "G", guides)])];
    kids.extend((0..1100).map(|_| synth::page(false, vec![])));
    let (doc, warnings) = super::cdr::import(&synth::riff(1100, &kids)).unwrap();
    assert_eq!(doc.artboards.len(), 1000);
    let guides = doc.ruler_guides().len();
    assert!(guides <= 100_000, "{guides}");
    assert!(warnings.iter().any(|w| w.contains("past the import limits")), "{warnings:?}");
}

/// Layers are held to 10,000, the master page's and the pages' together; at the limit, guide
/// paths of angled guidelines go on the top layer.
#[test]
fn layers_are_bounded() {
    let v = V(1100);
    let rect = || synth::object(v, 1, &[(30, [v.coord(5.0), v.coord(5.0), v.coord(0.0), v.coord(0.0), v.coord(0.0), v.coord(0.0)].concat())], None);
    let mut angled = vec![0; 12];
    angled.extend(45_000_000i32.to_le_bytes());
    angled.extend([v.coord(0.0), v.coord(0.0)].concat());
    let angled = synth::object(v, 0x16, &[(16000, angled)], None);
    let page_layers =
        (0..10_050).map(|i| synth::layer(v, [0, 0, 0, 0x98], &format!("L{i}"), if i == 0 { vec![angled.clone()] } else { vec![] })).collect();
    let master_layers = (0..10_050).map(|i| synth::layer(v, [0, 0, 1, 0x98], &format!("M{i}"), vec![rect()])).collect();
    for (page, guide_paths) in [(synth::page(false, page_layers), 1), (synth::page(true, master_layers), 0)] {
        let file = synth::riff(1100, &[chunk(b"vrsn", 1100u16.to_le_bytes().to_vec()), page, synth::page(false, vec![])]);
        let (doc, warnings) = super::cdr::import(&file).unwrap();
        assert_eq!(doc.layers.len(), 10_000);
        assert!(warnings.iter().any(|w| w.contains("past the import limits")), "{warnings:?}");
        let guides = paths(&doc).iter().filter(|n| matches!(n.kind, NodeKind::Path { guide: true, .. })).count();
        assert_eq!(guides, guide_paths);
    }
}

/// A guide path of an angled guideline runs from edge to edge of its page, so it moves with that
/// page's artboard and not with the page beside it.
#[test]
fn angled_guides_move_with_their_page() {
    let v = V(1100);
    let angled = |deg: i32, x: f64, y: f64| {
        let mut g = vec![0; 12];
        g.extend((deg * 1_000_000).to_le_bytes());
        g.extend([v.coord(x), v.coord(y)].concat());
        synth::object(v, 0x16, &[(16000, g)], None)
    };
    let page = |g| synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "G", vec![g])]);
    let file = synth::riff(1100, &[chunk(b"vrsn", 1100u16.to_le_bytes().to_vec()), page(angled(45, 0.0, 0.0)), page(angled(30, 50.0, -40.0))]);
    let (doc, _) = super::cdr::import(&file).unwrap();
    assert_eq!(doc.artboards.len(), 2);
    let guide = |id: &vectorcraft_doc::NodeId| doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Path { guide: true, .. }));
    let moving: Vec<Vec<_>> = (0..2).map(|i| doc.art_moving_with(i, false).into_iter().filter(guide).collect()).collect();
    assert_eq!(moving[0].len(), 1, "{moving:?}");
    assert_eq!(moving[1].len(), 1, "{moving:?}");
    assert_ne!(moving[0], moving[1]);
}

/// A page longer than the longest artboard opens at that length, and the warnings say so.
#[test]
fn pages_past_the_longest_artboard_are_cut_with_a_warning() {
    let v = V(1100);
    for (w, cut) in [(200_000.0, true), (100_000.0, false)] {
        let doc = list(b"doc ", vec![synth::mcfg(v, w, 792.0)]);
        let file = synth::riff(1100, &[chunk(b"vrsn", 1100u16.to_le_bytes().to_vec()), doc, synth::page(false, vec![])]);
        let (doc, warnings) = super::cdr::import(&file).unwrap();
        assert_eq!(doc.artboards[0].rect.width().round(), if cut { 163_830.0 } else { w }, "{w}");
        assert_eq!(warnings.iter().any(|x| x.contains("longer than 163,830 pt")), cut, "{w}: {warnings:?}");
    }
}

/// A page side shorter than 1 pt opens 1 pt long, and the only warning says so.
#[test]
fn page_sides_under_a_point_are_enlarged_with_a_warning() {
    let v = V(1100);
    for (h, opens, warned) in [(0.5, 1.0, true), (2.0, 2.0, false)] {
        let doc = list(b"doc ", vec![synth::mcfg(v, 612.0, h)]);
        let file = synth::riff(1100, &[chunk(b"vrsn", 1100u16.to_le_bytes().to_vec()), doc, synth::page(false, vec![])]);
        let (doc, warnings) = super::cdr::import(&file).unwrap();
        assert!((doc.artboards[0].rect.height() - opens).abs() < 1e-3, "{h}: {:?}", doc.artboards[0].rect);
        assert_eq!(warnings.iter().any(|x| x.contains("shorter than 1 pt")), warned, "{h}: {warnings:?}");
        assert_eq!(warnings.len(), usize::from(warned), "{h}: {warnings:?}");
    }
}

#[test]
fn fills_and_outlines_keep_their_colors_widths_caps_joins_and_dashes() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::appearance::{AppearanceItem, LineCap, LineJoin};
    let v = V(1300);
    let red = synth::color(5, [0, 0, 255, 0]);
    let black = synth::color(2, [0, 0, 0, 100]);
    // Line type 4: a dashed outline.
    let pen = synth::Pen { line_type: 4, width: 2.0, cap: 1, join: 2 };
    let args = vec![
        (20, 1u32.to_le_bytes().to_vec()),
        (10, 2u32.to_le_bytes().to_vec()),
        (30, v.points(&[(0.0, 0.0, 0x08), (10.0, 0.0, 0x40), (10.0, 10.0, 0x48)])),
    ];
    let styles = list(
        b"doc ",
        vec![list(b"filt", vec![chunk(b"fild", v.fill(1, &red))]), list(b"otlt", vec![chunk(b"outl", v.outline(2, pen, &black, &[3, 1]))])],
    );
    let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", vec![synth::object(v, 3, &args, None)])]);
    let (doc, _) = super::cdr::import(&synth::riff(1300, &[chunk(b"vrsn", 1300u16.to_le_bytes().to_vec()), styles, page])).unwrap();
    let p = paths(&doc);
    let [AppearanceItem::Fill(fill), AppearanceItem::Stroke(stroke)] = p[0].appearance.items.as_slice() else {
        panic!("{:?}", p[0].appearance.items)
    };
    assert_eq!(fill.paint, Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    assert_eq!(stroke.paint, Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)));
    assert!((stroke.width - 2.0).abs() < 0.01, "{}", stroke.width);
    assert_eq!((stroke.cap, stroke.join), (LineCap::Round, LineJoin::Bevel));
    // Dashes are stored in multiples of the width.
    let dash = stroke.dash.as_ref().unwrap();
    assert!(dash.pattern.len() == 2 && (dash.pattern[0] - 6.0).abs() < 0.01 && (dash.pattern[1] - 2.0).abs() < 0.01, "{:?}", dash.pattern);
}

/// An open curve keeps its fill as a hidden one when the drawing doesn't show the fills of open curves,
/// and also, with a warning, when it doesn't say. A closed curve shows its fill, and so does an open
/// curve of a `.cmx` file.
#[test]
fn open_curves_show_their_fills_as_the_drawing_says() {
    use super::cdr::OPEN_FILLS_HIDDEN;
    use craft_cdr::synth_cmx as cmx;
    use vectorcraft_color::{Color, Paint};
    let v = V(1500);
    let curve = |[start, end]: [u8; 2]| {
        let points = v.points(&[(0.0, 0.0, start), (10.0, 0.0, 0x40), (10.0, 10.0, end)]);
        synth::object(v, 3, &[(20, 1u32.to_le_bytes().to_vec()), (30, points)], None)
    };
    let (open, closed) = ([0x00, 0x40], [0x08, 0x48]);
    for (setting, objects, shown, warnings) in [
        (Some("0"), vec![closed, open], vec![false, true], vec![]),
        (Some("1"), vec![closed, open], vec![true, true], vec![]),
        (None, vec![closed, open], vec![false, true], vec![OPEN_FILLS_HIDDEN]),
        (None, vec![closed], vec![true], vec![]),
    ] {
        let mut styles = vec![list(b"filt", vec![chunk(b"fild", v.fill(1, &synth::color(5, [0, 0, 255, 0])))])];
        styles.extend(setting.map(|value| {
            let pair = format!("Display Settings/FillOpenCurve\0{value}\0");
            chunk(b"pref", pair.encode_utf16().flat_map(u16::to_le_bytes).collect())
        }));
        let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", objects.into_iter().map(curve).collect())]);
        let bytes = synth::riff(1500, &[chunk(b"vrsn", 1500u16.to_le_bytes().to_vec()), list(b"doc ", styles), page]);
        let (doc, found) = super::cdr::import(&bytes).unwrap();
        let fills: Vec<(Paint, bool)> = paths(&doc).iter().filter_map(|n| n.appearance.fill()).map(|f| (f.paint.clone(), f.visible)).collect();
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        assert_eq!(fills, shown.iter().map(|&shown| (red.clone(), shown)).collect::<Vec<_>>(), "{setting:?}");
        assert_eq!(found, warnings, "{setting:?}");
    }

    let bytes = exchange_file(cmx::curve(&cmx::attrs(Some(1), None, false), &[(0, 0), (127_000, 0), (127_000, 127_000)], &[0x04, 0x44, 0x44]));
    let (doc, warnings) = super::cdr::import_cmx(&bytes).unwrap();
    let [drawn] = paths(&doc).try_into().unwrap_or_else(|p| panic!("{p:?}"));
    let [contour] = drawn.path_data().unwrap().subpaths.as_slice() else { panic!("{drawn:?}") };
    assert_eq!((contour.closed, drawn.appearance.has_visible_fill()), (false, true));
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// An outline of width 0 opens as a hairline stroke, which draws; a thin outline keeps its width.
#[test]
fn outlines_of_width_0_open_as_hairlines() {
    use vectorcraft_doc::appearance::AppearanceItem;
    let v = V(1100);
    let black = synth::color(2, [0, 0, 0, 100]);
    let doc = list(
        b"doc ",
        vec![list(
            b"otlt",
            vec![
                chunk(b"outl", v.outline(2, synth::Pen { line_type: 2, width: 0.0, cap: 0, join: 0 }, &black, &[])),
                chunk(b"outl", v.outline(3, synth::Pen { line_type: 2, width: 0.1, cap: 0, join: 0 }, &black, &[])),
            ],
        )],
    );
    let rect = |outline: u32| synth::object(v, 1, &[(10, outline.to_le_bytes().to_vec()), (30, v.rect(10.0, 10.0, 0.0))], None);
    let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", vec![rect(2), rect(3)])]);
    let (doc, _) = super::cdr::import(&synth::riff(1100, &[chunk(b"vrsn", 1100u16.to_le_bytes().to_vec()), doc, page])).unwrap();
    let widths: Vec<f64> = paths(&doc)
        .iter()
        .map(|n| match n.appearance.items.as_slice() {
            [AppearanceItem::Stroke(s)] => s.width,
            other => panic!("{other:?}"),
        })
        .collect();
    // Bottom to top: the file lists the 0.1 pt outline last.
    assert!(widths.len() == 2 && (widths[0] - 0.1).abs() < 0.01 && (widths[1] - 0.25).abs() < 1e-9, "{widths:?}");
}

/// An outline behind the fill becomes a stroke painted before the fill.
#[test]
fn outlines_behind_the_fill_paint_first() {
    use vectorcraft_doc::appearance::AppearanceItem;
    let v = V(1100);
    let black = synth::color(2, [0, 0, 0, 100]);
    let doc = list(
        b"doc ",
        vec![
            list(b"filt", vec![chunk(b"fild", v.fill(1, &synth::color(5, [0, 0, 255, 0])))]),
            list(
                b"otlt",
                vec![
                    chunk(b"outl", v.outline(2, synth::Pen { line_type: 0x12, width: 4.0, cap: 0, join: 0 }, &black, &[])),
                    chunk(b"outl", v.outline(3, synth::Pen { line_type: 0x02, width: 4.0, cap: 0, join: 0 }, &black, &[])),
                ],
            ),
        ],
    );
    let rect = |outline: u32| {
        let args = vec![(20, 1u32.to_le_bytes().to_vec()), (10, outline.to_le_bytes().to_vec()), (30, v.rect(10.0, 10.0, 0.0))];
        synth::object(v, 1, &args, None)
    };
    let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", vec![rect(2), rect(3)])]);
    let (doc, _) = super::cdr::import(&synth::riff(1100, &[chunk(b"vrsn", 1100u16.to_le_bytes().to_vec()), doc, page])).unwrap();
    let p = paths(&doc);
    assert_eq!(p.len(), 2);
    // The file lists objects front to back; the document stacks them bottom to top.
    let (behind, over) = (&p[1].appearance.items, &p[0].appearance.items);
    assert!(matches!(behind.as_slice(), [AppearanceItem::Stroke(_), AppearanceItem::Fill(_)]), "{behind:?}");
    assert!(matches!(over.as_slice(), [AppearanceItem::Fill(_), AppearanceItem::Stroke(_)]), "{over:?}");
}

/// A container whose outline is behind its fill opens as a group of that outline below a clipping
/// group whose clipping path keeps only the fill.
#[test]
fn a_container_outline_behind_the_fill_stays_below_its_contents() {
    use vectorcraft_doc::appearance::AppearanceItem;
    let v = V(1100);
    let black = synth::color(2, [0, 0, 0, 100]);
    let rect = |w: f64, extra: Vec<(u32, Vec<u8>)>| {
        let mut args = vec![(20, 1u32.to_le_bytes().to_vec()), (30, v.rect(w, w, 0.0))];
        args.extend(extra);
        synth::object(v, 1, &args, None)
    };
    let doc = list(
        b"doc ",
        vec![
            list(b"filt", vec![chunk(b"fild", v.fill(1, &synth::color(5, [0, 0, 255, 0])))]),
            list(b"otlt", vec![chunk(b"outl", v.outline(2, synth::Pen { line_type: 0x12, width: 4.0, cap: 0, join: 0 }, &black, &[]))]),
            synth::clpt(vec![(5, vec![rect(10.0, vec![])])]),
        ],
    );
    let container = rect(40.0, vec![synth::container(5), (10, 2u32.to_le_bytes().to_vec())]);
    let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", vec![container])]);
    let (doc, _) = super::cdr::import(&synth::riff(1100, &[chunk(b"vrsn", 1100u16.to_le_bytes().to_vec()), doc, page])).unwrap();
    let layer = doc.layers.last().and_then(|l| l.children()).unwrap();
    let [both] = layer.as_slice() else { panic!("{layer:?}") };
    let NodeKind::Group { children: both, clip: false } = &both.kind else { panic!("{:?}", both.kind) };
    let [outline, group] = both.as_slice() else { panic!("{both:?}") };
    assert!(matches!(outline.appearance.items.as_slice(), [AppearanceItem::Stroke(_)]), "{:?}", outline.appearance.items);
    let NodeKind::Group { children, clip: true } = &group.kind else { panic!("{:?}", group.kind) };
    assert!(matches!(children[0].appearance.items.as_slice(), [AppearanceItem::Fill(_)]), "{:?}", children[0].appearance.items);
}

/// A container and the group it clips open as a clipping group: the container's shape first, as
/// the clipping path keeping its fill, then the clipped shapes.
#[test]
fn containers_open_as_clipping_groups() {
    let v = V(1100);
    let rect = |w: f64, extra: Vec<(u32, Vec<u8>)>| {
        let mut args = vec![(20, 1u32.to_le_bytes().to_vec()), (30, v.rect(w, w, 0.0))];
        args.extend(extra);
        synth::object(v, 1, &args, None)
    };
    let doc = list(
        b"doc ",
        vec![
            list(b"filt", vec![chunk(b"fild", v.fill(1, &synth::color(5, [0, 0, 255, 0])))]),
            synth::clpt(vec![(5, vec![rect(10.0, vec![]), rect(20.0, vec![])])]),
        ],
    );
    let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", vec![rect(40.0, vec![synth::container(5)])])]);
    let (doc, warnings) = super::cdr::import(&synth::riff(1100, &[chunk(b"vrsn", 1100u16.to_le_bytes().to_vec()), doc, page])).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let layer = doc.layers.last().and_then(|l| l.children()).unwrap();
    let [group] = layer.as_slice() else { panic!("{layer:?}") };
    let NodeKind::Group { children, clip: true } = &group.kind else { panic!("{:?}", group.kind) };
    assert_eq!(children.len(), 3);
    assert!(matches!(children[0].kind, NodeKind::Path { clipping: true, .. }));
    assert_eq!(children[0].appearance.items.len(), 1, "the container keeps its fill");
    assert!(children[1..].iter().all(|n| matches!(n.kind, NodeKind::Path { clipping: false, .. })));
}

/// The steps of a contour open as a group of editable shapes beside the contoured object, placed by
/// the group's matrix. A blend, whose steps the file does not store, is named in the warnings.
#[test]
fn contours_open_as_groups_and_blends_are_named_in_the_warnings() {
    let v = V(1200);
    let rect = |w: f64| synth::object(v, 1, &[(30, v.rect(w, w, 0.0))], None);
    let open = |linked: synth::Node| {
        let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", vec![linked, rect(40.0)])]);
        super::cdr::import(&synth::file_of(1200, vec![page])).unwrap()
    };
    let matrix = Some([2.0, 0.0, 0.0, 2.0, 100.0, -30.0]);
    let (doc, warnings) = open(synth::linked_group(v, 15, matrix, None, vec![rect(10.0), rect(15.0)]));
    assert!(warnings.is_empty(), "{warnings:?}");
    let layer = doc.layers.last().and_then(|l| l.children()).unwrap();
    assert_eq!(layer.len(), 2, "{layer:?}");
    let steps = layer.iter().find_map(|n| match &n.kind {
        NodeKind::Group { children, clip: false } => Some(children),
        _ => None,
    });
    let mut widths: Vec<f64> = Vec::new();
    for step in steps.expect("the steps open as a group") {
        let NodeKind::Path { live: Some(_), path, .. } = &step.kind else { panic!("{:?}", step.kind) };
        let b = path.bounds().unwrap();
        // 100 pt right of and 30 pt below the page center, y pointing down in the document.
        assert!((b.x0 - 406.0).abs() < 0.2 && (b.y1 - 426.0).abs() < 0.2, "{b:?}");
        widths.push(b.width().round());
    }
    widths.sort_by(f64::total_cmp);
    assert_eq!(widths, [20.0, 30.0]);
    let (doc, warnings) = open(synth::linked_group(v, 7, None, None, vec![]));
    assert_eq!(paths(&doc).len(), 1);
    assert!(warnings.iter().any(|w| w.contains("CDR drop shadows, extrusions")), "{warnings:?}");
}

/// A container whose clipped group holds only objects the reader leaves out (text here), or
/// whose group holds a container of that same group, opens as a plain shape, and the warnings
/// say that such frames opened empty.
#[test]
fn containers_whose_contents_were_left_out_are_named_in_the_warnings() {
    let v = V(1100);
    let rect = |w: f64, extra: Vec<(u32, Vec<u8>)>| {
        let mut args = vec![(30, v.rect(w, w, 0.0))];
        args.extend(extra);
        synth::object(v, 1, &args, None)
    };
    let open = |clipped: Vec<synth::Node>| {
        let doc = list(b"doc ", vec![synth::clpt(vec![(5, clipped)])]);
        let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", vec![rect(40.0, vec![synth::container(5)])])]);
        super::cdr::import(&synth::riff(1100, &[chunk(b"vrsn", 1100u16.to_le_bytes().to_vec()), doc, page])).unwrap()
    };
    let frames = "PowerClip frames whose contents were left out opened empty";
    let (doc, warnings) = open(vec![synth::object(v, 4, &[(30, v.rect(10.0, 10.0, 0.0))], None)]);
    let p = paths(&doc);
    let [frame] = p.as_slice() else { panic!("{p:?}") };
    assert!(matches!(frame.kind, NodeKind::Path { clipping: false, .. }), "{:?}", frame.kind);
    assert!(warnings.iter().any(|w| w.contains("CDR drop shadows, extrusions")), "{warnings:?}");
    assert!(warnings.iter().any(|w| w.contains(frames)), "{warnings:?}");
    // The inner container names the group already being read, so it is left out at the limit.
    let (_, warnings) = open(vec![rect(10.0, vec![synth::container(5)])]);
    assert!(warnings.iter().any(|w| w.contains("past the import limits")), "{warnings:?}");
    assert!(warnings.iter().any(|w| w.contains(frames)), "{warnings:?}");
}

/// A container that keeps what it clips is not said to have opened empty when the reader leaves
/// out something else: an object it does not read, beside the container or in it, or groups nested
/// past its limit.
#[test]
fn a_container_that_keeps_its_contents_is_not_named_empty_for_other_losses() {
    let v = V(1100);
    let rect = |w: f64, extra: Vec<(u32, Vec<u8>)>| {
        let mut args = vec![(30, v.rect(w, w, 0.0))];
        args.extend(extra);
        synth::object(v, 1, &args, None)
    };
    let unread = || synth::object(v, 4, &[(30, v.rect(10.0, 10.0, 0.0))], None);
    let nested = (0..300).fold(rect(5.0, vec![]), |inner, _| list(b"grp ", vec![inner]));
    let unread_line = "CDR drop shadows, extrusions";
    let cases = [
        ("unread beside", vec![], vec![unread()], unread_line),
        ("unread inside", vec![unread()], vec![], unread_line),
        ("nested beside", vec![], vec![nested], "past the import limits"),
    ];
    for (case, inside, beside, loss) in cases {
        let mut clipped = vec![rect(10.0, vec![])];
        clipped.extend(inside);
        let mut objects = vec![rect(40.0, vec![synth::container(5)])];
        objects.extend(beside);
        let doc = list(b"doc ", vec![synth::clpt(vec![(5, clipped)])]);
        let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", objects)]);
        let bytes = synth::riff(1100, &[chunk(b"vrsn", 1100u16.to_le_bytes().to_vec()), doc, page]);
        let (doc, warnings) = super::cdr::import(&bytes).unwrap();
        let kids = doc.layers[0].children().unwrap();
        let [frame] = kids.as_slice() else { panic!("{case}: {kids:?}") };
        let NodeKind::Group { children, clip: true } = &frame.kind else { panic!("{case}: {:?}", frame.kind) };
        assert_eq!(children.len(), 2, "{case}: the frame and the shape in it");
        assert!(warnings.iter().any(|w| w.contains(loss)), "{case}: {warnings:?}");
        assert!(!warnings.iter().any(|w| w.contains("PowerClip")), "{case}: {warnings:?}");
    }
}

/// A container whose only shape lies past the document's range clips nothing, and the warnings say
/// that it opened empty; one that keeps another shape is not named.
#[test]
fn a_container_whose_shapes_lie_past_the_range_is_named_in_the_warnings() {
    let v = V(1100);
    let rect = |w: f64, extra: Vec<(u32, Vec<u8>)>, matrix: Option<[f64; 6]>| {
        let mut args = vec![(30, v.rect(w, w, 0.0))];
        args.extend(extra);
        synth::object(v, 1, &args, matrix)
    };
    for keeps in [false, true] {
        let mut clipped = vec![rect(10.0, vec![], Some([1e9, 0.0, 0.0, 1e9, 0.0, 0.0]))];
        if keeps {
            clipped.push(rect(10.0, vec![], None));
        }
        let doc = list(b"doc ", vec![synth::clpt(vec![(5, clipped)])]);
        let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", vec![rect(40.0, vec![synth::container(5)], None)])]);
        let bytes = synth::riff(1100, &[chunk(b"vrsn", 1100u16.to_le_bytes().to_vec()), doc, page]);
        let (doc, warnings) = super::cdr::import(&bytes).unwrap();
        assert_eq!(paths(&doc).len(), if keeps { 2 } else { 1 }, "{keeps}");
        assert!(warnings.iter().any(|w| w.contains("past the import limits")), "{keeps}: {warnings:?}");
        let named = warnings.iter().any(|w| w.contains("PowerClip frames whose contents were left out opened empty"));
        assert_eq!(named, !keeps, "{keeps}: {warnings:?}");
    }
}

/// A drawing of version 13 holding the `bmpt` list `bitmaps` and one layer of `objects`.
fn bitmap_drawing(bitmaps: Vec<synth::Node>, objects: Vec<synth::Node>) -> Vec<u8> {
    let v = V(1300);
    let body = vec![
        chunk(b"vrsn", 1300u16.to_le_bytes().to_vec()),
        list(b"bmpt", bitmaps),
        synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "Art", objects)]),
    ];
    synth::riff(1300, &body)
}

/// The images of `doc`, bottom to top.
fn images(doc: &vectorcraft_doc::Document) -> Vec<vectorcraft_doc::ImageObject> {
    paths(doc).into_iter().filter_map(|n| if let NodeKind::Image(im) = n.kind { Some(*im) } else { None }).collect()
}

/// The pixels of image `im` of `doc` as RGBA.
fn rgba(doc: &vectorcraft_doc::Document, im: &vectorcraft_doc::ImageObject) -> image::RgbaImage {
    let blob = doc.images.get(&im.key).expect("the image is stored");
    image::load_from_memory(&blob.bytes).expect("a PNG").to_rgba8()
}

/// A bitmap opens as an image over the box its object gives it, above the objects listed after it,
/// with its gray levels; the warnings do not say that objects were left out.
#[test]
fn bitmaps_open_as_images_in_their_boxes() {
    let v = V(1300);
    let gray = bitmap(5, 8, vec![0, 128, 255], vec![1, 2, 3]);
    let rect = synth::object(v, 1, &[(30, v.rect(40.0, 40.0, 0.0))], None);
    let bytes = bitmap_drawing(vec![synth::bmp(v, 1, &gray, None)], vec![synth::bitmap_object(v, 1, (0.0, 20.0), (30.0, 0.0), None), rect]);
    let (doc, warnings) = super::cdr::import(&bytes).unwrap();
    assert!(!warnings.iter().any(|w| w.contains("left out")), "{warnings:?}");
    let art = paths(&doc);
    assert!(matches!(art.last().map(|n| &n.kind), Some(NodeKind::Image(_))), "the bitmap is in front: {art:?}");
    let [im] = images(&doc).try_into().unwrap_or_else(|i| panic!("{i:?}"));
    assert_eq!((im.width, im.height), (3, 2));
    let corners = [(0.0, 0.0), (3.0, 2.0)].map(|(x, y)| im.xf * kurbo::Point::new(x, y));
    let size = corners[1] - corners[0];
    // The file stores the box's coordinates rounded to its own units.
    assert!((size.x - 30.0).abs() < 1e-3 && (size.y - 20.0).abs() < 1e-3, "the first pixel's corner is the box's top left: {corners:?}");
    let px = rgba(&doc, &im);
    let levels: Vec<u8> = px.pixels().map(|p| p[0]).collect();
    assert_eq!(levels, [0, 128, 255, 1, 2, 3]);
    assert!(px.pixels().all(|p| p[3] == 255));
}

/// A 1-bit bitmap's black pixels show in its object's outline color, and its white pixels are
/// clear when the object has no fill.
#[test]
fn a_1_bit_bitmap_shows_its_outline_color_on_a_clear_ground() {
    let v = V(1300);
    let mono = bitmap(6, 1, vec![0b1010_0000], vec![0b0110_0000]);
    let paints = list(
        b"doc ",
        vec![chunk(b"outl", v.outline(3, synth::Pen { line_type: 2, width: 0.5, cap: 0, join: 0 }, &synth::color(5, [0, 0, 255, 0]), &[]))],
    );
    let id = |n: u32| n.to_le_bytes().to_vec();
    let object = synth::bitmap_object_with(v, 1, (0.0, 2.0), (3.0, 0.0), None, &[(20, id(0)), (10, id(3))]);
    let (doc, _) = super::cdr::import(&bitmap_drawing(vec![paints, synth::bmp(v, 1, &mono, None)], vec![object])).unwrap();
    let [im] = images(&doc).try_into().unwrap_or_else(|i| panic!("{i:?}"));
    let px = rgba(&doc, &im);
    let shown: Vec<bool> = px.pixels().map(|p| p[3] == 255).collect();
    // Bits 1 0 1 over 0 1 1: the 0 bits are the foreground.
    assert_eq!(shown, [false, true, false, true, false, false]);
    assert!(px.pixels().all(|p| p[3] == 0 || p[3] == 255));
    let ink: Vec<[u8; 3]> = px.pixels().filter(|p| p[3] == 255).map(|p| [p[0], p[1], p[2]]).collect();
    assert_eq!(ink.len(), 2);
    assert!(ink.iter().all(|c| *c == ink[0] && *c != [255; 3] && *c != [0; 3]), "{ink:?}");
}

/// Objects that show the same bitmap share one stored image; a CMYK bitmap keeps its inks.
#[test]
fn a_bitmap_shown_twice_is_stored_once_and_cmyk_keeps_its_inks() {
    let v = V(1300);
    let cmyk = bitmap(3, 32, (1..=12).collect(), (13..=24).collect());
    let object = |x: f64| synth::bitmap_object(v, 1, (x, 2.0), (x + 3.0, 0.0), None);
    let (doc, _) = super::cdr::import(&bitmap_drawing(vec![synth::bmp(v, 1, &cmyk, None)], vec![object(0.0), object(10.0)])).unwrap();
    let ims = images(&doc);
    assert_eq!(ims.len(), 2);
    assert_eq!(ims[0].key, ims[1].key);
    assert_eq!(doc.images.len(), 1);
    let inks = doc.images.get(&ims[0].key).and_then(|b| b.cmyk()).expect("CMYK inks");
    assert_eq!(inks.data, (1..=24).collect::<Vec<u8>>());
}

/// A container that clips only a bitmap opens as a clipping group holding the image, and the
/// warnings do not say that its contents were left out.
#[test]
fn a_container_that_clips_a_bitmap_holds_the_image() {
    let v = V(1300);
    let gray = bitmap(5, 8, vec![0; 3], vec![0; 3]);
    let clipped = synth::clpt(vec![(0x77, vec![synth::bitmap_object(v, 1, (0.0, 2.0), (3.0, 0.0), None)])]);
    let container = synth::object(v, 1, &[(30, v.rect(40.0, 40.0, 0.0)), synth::container(0x77)], None);
    let (doc, warnings) = super::cdr::import(&bitmap_drawing(vec![synth::bmp(v, 1, &gray, None), clipped], vec![container])).unwrap();
    assert!(!warnings.iter().any(|w| w.contains("opened empty")), "{warnings:?}");
    let kids = doc.layers[0].children().unwrap();
    let [group] = kids.as_slice() else { panic!("{kids:?}") };
    let NodeKind::Group { children, clip: true } = &group.kind else { panic!("{:?}", group.kind) };
    assert!(matches!(children[0].kind, NodeKind::Path { clipping: true, .. }));
    assert!(children[1..].iter().any(|n| matches!(n.kind, NodeKind::Image(_))), "{children:?}");
}

/// A bitmap placed past the document's range is left out with a warning that names bitmaps and
/// the import limits, and without the warning for parts nested too deeply.
#[test]
fn a_bitmap_past_the_document_range_is_left_out() {
    let v = V(1300);
    let gray = bitmap(5, 8, vec![0; 3], vec![0; 3]);
    let far = synth::bitmap_object(v, 1, (0.0, 2.0), (3.0, 0.0), Some([1e9, 0.0, 0.0, 1e9, 0.0, 0.0]));
    let (doc, warnings) = super::cdr::import(&bitmap_drawing(vec![synth::bmp(v, 1, &gray, None)], vec![far])).unwrap();
    assert!(images(&doc).is_empty());
    assert!(warnings.iter().any(|w| w.starts_with("CDR bitmaps past the import limits")), "{warnings:?}");
    assert!(!warnings.iter().any(|w| w.contains("nested too deeply")), "{warnings:?}");
    assert!(!warnings.iter().any(|w| w.contains("opened empty")), "{warnings:?}");
}

/// A container that clips one bitmap in range and one past it keeps the first as an image, and
/// the warnings do not say that its contents were left out.
#[test]
fn a_container_that_keeps_one_of_its_bitmaps_is_not_named_empty() {
    let v = V(1300);
    let gray = bitmap(5, 8, vec![0; 3], vec![0; 3]);
    let near = synth::bitmap_object(v, 1, (0.0, 2.0), (3.0, 0.0), None);
    let far = synth::bitmap_object(v, 1, (0.0, 2.0), (3.0, 0.0), Some([1e9, 0.0, 0.0, 1e9, 0.0, 0.0]));
    let clipped = synth::clpt(vec![(0x77, vec![near, far])]);
    let container = synth::object(v, 1, &[(30, v.rect(40.0, 40.0, 0.0)), synth::container(0x77)], None);
    let (doc, warnings) = super::cdr::import(&bitmap_drawing(vec![synth::bmp(v, 1, &gray, None), clipped], vec![container])).unwrap();
    assert_eq!(images(&doc).len(), 1);
    assert!(warnings.iter().any(|w| w.starts_with("CDR bitmaps past the import limits")), "{warnings:?}");
    assert!(!warnings.iter().any(|w| w.contains("opened empty")), "{warnings:?}");
}

/// A container whose only bitmap is left out opens as a plain shape, and the warnings say that
/// PowerClip contents were left out.
#[test]
fn a_container_whose_bitmap_is_left_out_is_named_in_the_warnings() {
    let v = V(1300);
    let gray = bitmap(5, 8, vec![0; 3], vec![0; 3]);
    let far = synth::bitmap_object(v, 1, (0.0, 2.0), (3.0, 0.0), Some([1e9, 0.0, 0.0, 1e9, 0.0, 0.0]));
    let clipped = synth::clpt(vec![(0x77, vec![far])]);
    let container = synth::object(v, 1, &[(30, v.rect(40.0, 40.0, 0.0)), synth::container(0x77)], None);
    let (doc, warnings) = super::cdr::import(&bitmap_drawing(vec![synth::bmp(v, 1, &gray, None), clipped], vec![container])).unwrap();
    assert!(images(&doc).is_empty());
    assert!(warnings.iter().any(|w| w.contains("PowerClip frames whose contents were left out opened empty")), "{warnings:?}");
}

/// An object with a lens or transparency opens opaque, and the warnings say so.
#[test]
fn lenses_and_transparency_are_named_in_the_warnings() {
    let v = V(1200);
    let args = vec![(30, v.rect(10.0, 10.0, 0.0)), (8000, vec![5, 0, 0, 0])];
    let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", vec![synth::object(v, 1, &args, None)])]);
    let (doc, warnings) = super::cdr::import(&synth::riff(1200, &[chunk(b"vrsn", 1200u16.to_le_bytes().to_vec()), page])).unwrap();
    assert_eq!(paths(&doc).len(), 1);
    assert_eq!(
        warnings,
        [
            "CDR lenses, graded transparency of other kinds or versions or on text or bitmaps, and other object transparency were not applied, and the objects they are on show opaque"
        ]
    );
}

/// The start of the warning that names the fills left out.
const FILLS_LEFT_OUT: &str = "CDR conical or square fountain fills";

/// Magenta for the 0 bits of a two-color pattern and red for its 1 bits.
fn magenta_and_red() -> Option<[[u8; 12]; 2]> {
    Some([synth::color(2, [0, 100, 0, 0]), synth::color(5, [0, 0, 255, 0])])
}

/// Two-color picture 9, 8 pixels wide and 2 high, which no flip or turn leaves as it is.
fn two_color_picture() -> synth::Node {
    synth::bmpf(9, 8, &[vec![0b1010_0000], vec![0b0000_1111]])
}

/// Whether `xf` only moves, to (`x`, `y`).
fn moves_to(xf: craft_geom::Affine, x: f64, y: f64) -> bool {
    xf.as_coeffs().iter().zip([1.0, 0.0, 0.0, 1.0, x, y]).all(|(a, b)| (a - b).abs() < 1e-3)
}

/// A shape filled with a two-color pattern opens filled with a pattern swatch: the first tile
/// starts at the bottom left corner of the shape, its picture is upright, and the tiles repeat
/// upward. The tile is drawn with paths in the file's two colors.
#[test]
fn a_two_color_pattern_opens_as_a_swatch_of_paths() {
    let v = V(1300);
    let bytes = tiled_drawing(vec![v.tiles(1, TILE, magenta_and_red())], vec![two_color_picture()], vec![filled_square(1, None, vec![])]);
    let (doc, warnings) = super::cdr::import(&bytes).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let [square] = paths(&doc).try_into().unwrap_or_else(|p| panic!("{p:?}"));
    let [(name, xf)] = pattern_fills(&square).try_into().unwrap_or_else(|p| panic!("{p:?}"));
    // The page's center, where the square's bottom left corner lies, is at (306, 396).
    assert!(moves_to(xf, 306.0, 378.0), "{xf:?}");
    let [def] = doc.patterns.as_slice() else { panic!("{:?}", doc.patterns) };
    assert_eq!(def.name, name);
    assert!((def.width() - 36.0).abs() < 1e-3 && (def.height() - 18.0).abs() < 1e-3, "{:?}", def.tile);
    assert!(doc.swatches.iter().any(|s| s.name == name && matches!(&s.paint, vectorcraft_color::Paint::Pattern { pattern, .. } if *pattern == name)));
    let colors: Vec<_> = def
        .art
        .iter()
        .filter_map(|n| match n.appearance.items.first()?.paint() {
            vectorcraft_color::Paint::Solid { color, .. } => Some(*color),
            _ => None,
        })
        .collect();
    use vectorcraft_color::Color;
    assert_eq!(colors, [Color::rgb(1.0, 0.0, 0.0), Color::cmyk(0.0, 1.0, 0.0, 0.0)], "the 1 bits below the 0 bits");
    let img = vectorcraft_render::Renderer::new().render_region(&doc, craft_geom::Rect::new(306.0, 356.0, 346.0, 396.0), 1.0, true);
    let px = img.to_straight();
    // The middle of each picture pixel, 4.5 points wide and 9 high: magenta has blue in it, red none.
    let bits = |y: usize| -> Vec<bool> { (0..8).map(|i| px[(y * img.width as usize + (i * 9 + 4) / 2) * 4 + 2] < 60).collect() };
    let rows = [0b1010_0000u8, 0b0000_1111].map(|r| (0..8).map(|i| r >> (7 - i) & 1 == 1).collect::<Vec<bool>>());
    for (y, row) in [(26, 0), (35, 1), (8, 0), (17, 1)] {
        assert_eq!(bits(y), rows[row], "row {y}");
    }
}

/// Texture fills open as tiles of the image their bitmap is stored as: RGB pixels as they are and
/// CMYK pixels with their inks.
#[test]
fn texture_fills_open_as_swatches_of_their_bitmap() {
    let v = V(1300);
    let rgb = bitmap(1, 24, (1..=9).collect(), (10..=18).collect());
    let cmyk = bitmap(3, 32, (1..=12).collect(), (13..=24).collect());
    for (picture, inks) in [(rgb, false), (cmyk, true)] {
        let bytes = tiled_drawing(vec![v.tiles(1, TILE, None)], vec![synth::bmp(v, 9, &picture, None)], vec![filled_square(1, None, vec![])]);
        let (doc, warnings) = super::cdr::import(&bytes).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let [square] = paths(&doc).try_into().unwrap_or_else(|p| panic!("{p:?}"));
        let [(name, xf)] = pattern_fills(&square).try_into().unwrap_or_else(|p| panic!("{p:?}"));
        assert!(moves_to(xf, 306.0, 378.0), "{xf:?}");
        let [art] = doc.pattern(&name).unwrap().art.as_slice() else { panic!("{:?}", doc.patterns) };
        let NodeKind::Image(im) = &art.kind else { panic!("{:?}", art.kind) };
        assert_eq!((im.width, im.height), (3, 2));
        let end = im.xf * craft_geom::Point::new(3.0, 2.0);
        assert!((end.x - 36.0).abs() < 1e-3 && (end.y - 18.0).abs() < 1e-3, "{end:?}");
        if inks {
            let kept = doc.images.get(&im.key).and_then(|b| b.cmyk()).expect("CMYK inks");
            assert_eq!(kept.data, (1..=24).collect::<Vec<u8>>());
        } else {
            // The file stores blue first.
            let px = rgba(&doc, im);
            assert_eq!([px.get_pixel(0, 0).0, px.get_pixel(2, 1).0], [[3, 2, 1, 255], [18, 17, 16, 255]]);
        }
    }
}

/// A container filled with tiles keeps them on its clipping path; one whose outline is behind its
/// fill has them there only, not on the shape that holds the outline.
#[test]
fn a_container_filled_with_tiles_keeps_them_on_its_clipping_path() {
    let v = V(1300);
    let black = synth::color(2, [0, 0, 0, 100]);
    // Line type 0x12 puts the outline behind the fill.
    let outlines = list(b"otlt", vec![chunk(b"outl", v.outline(2, synth::Pen { line_type: 0x12, width: 4.0, cap: 0, join: 0 }, &black, &[]))]);
    for behind in [false, true] {
        let mut extra = vec![synth::container(5)];
        if behind {
            extra.push((10, 2u32.to_le_bytes().to_vec()));
        }
        let pictures = vec![two_color_picture(), synth::clpt(vec![(5, vec![filled_square(0, None, vec![])])]), outlines.clone()];
        let bytes = tiled_drawing(vec![v.tiles(1, TILE, magenta_and_red())], pictures, vec![filled_square(1, None, extra)]);
        let (doc, warnings) = super::cdr::import(&bytes).unwrap();
        assert!(!warnings.iter().any(|w| w.starts_with(FILLS_LEFT_OUT)), "{warnings:?}");
        let art = paths(&doc);
        assert_eq!(art.len(), if behind { 3 } else { 2 }, "{art:?}");
        for n in &art {
            let clips = matches!(n.kind, NodeKind::Path { clipping: true, .. });
            assert_eq!(pattern_fills(n).len(), usize::from(clips), "behind {behind}: {n:?}");
        }
    }
}

/// Tiles far too small for their shape are left out with the warning that names fills, and tiles
/// the file moves along by rows open as plain tiles with it.
#[test]
fn tiles_past_a_limit_are_left_out_and_shifted_ones_open_plain() {
    let v = V(1300);
    let sized = |size| synth::Tile { size, ..TILE };
    // Tiles under 0.01 points, then more than 10,000,000 tiles of 0.0116 points.
    for (tile, fills) in [(sized([1, 1]), 0), (sized([41, 41]), 0), (synth::Tile { stagger: 50, ..TILE }, 1)] {
        let bytes = tiled_drawing(vec![v.tiles(1, tile, magenta_and_red())], vec![two_color_picture()], vec![filled_square(1, None, vec![])]);
        let (doc, warnings) = super::cdr::import(&bytes).unwrap();
        let [square] = paths(&doc).try_into().unwrap_or_else(|p| panic!("{p:?}"));
        assert_eq!(pattern_fills(&square).len(), fills, "{tile:?}");
        assert_eq!(doc.patterns.len(), fills, "{tile:?}");
        let [w] = warnings.as_slice() else { panic!("{warnings:?}") };
        assert!(w.starts_with(FILLS_LEFT_OUT), "{w}");
    }
}

/// A vector pattern fill opens as a pattern swatch: the first tile starts at the bottom left corner
/// of the shape and shows the part of the pattern's drawing upright, here a page with a red square in
/// its upper right quarter.
#[test]
fn a_vector_pattern_opens_as_a_swatch_of_its_drawing() {
    use craft_cdr::synth_cmx as cmx;
    let v = V(1300);
    let mut instructions = vec![cmx::begin_page(Some((2_540_000, 2_540_000))), cmx::begin_layer("Art", None)];
    instructions.push(cmx::square(&cmx::attrs(Some(1), None, false), 0, 0, 127_000));
    instructions.extend([cmx::end_layer(), cmx::end_page()]);
    let mut parts = vec![cmx::cont(b'4', 1e-7), cmx::page(&instructions)];
    parts.extend(cmx::tables());
    let fill = v.vector_pattern(1, TILE, [-127_000, 127_000, 127_000, -127_000], false);
    let paints =
        vec![synth::mcfg(v, 612.0, 792.0), list(b"filt", vec![chunk(b"fild", fill)]), list(b"vect", vec![synth::vpat(9, &cmx::riff(&parts))])];
    let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "Art", vec![filled_square(1, None, vec![])])]);
    let bytes = synth::riff(1300, &[chunk(b"vrsn", 1300u16.to_le_bytes().to_vec()), list(b"doc ", paints), page]);
    let (doc, warnings) = super::cdr::import(&bytes).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let [square] = paths(&doc).try_into().unwrap_or_else(|p| panic!("{p:?}"));
    let [(name, xf)] = pattern_fills(&square).try_into().unwrap_or_else(|p| panic!("{p:?}"));
    let [def] = doc.patterns.as_slice() else { panic!("{:?}", doc.patterns) };
    assert_eq!(def.name, name);
    // The page's center, where the square's bottom left corner lies, is at (306, 396).
    let first = xf.transform_rect_bbox(def.tile);
    let want = craft_geom::Rect::new(306.0, 378.0, 342.0, 396.0);
    assert!((first.origin() - want.origin()).hypot() < 1e-3 && (first.size() - want.size()).to_vec2().hypot() < 1e-3, "{first:?}");
    let img = vectorcraft_render::Renderer::new().render_region(&doc, craft_geom::Rect::new(306.0, 356.0, 346.0, 396.0), 1.0, true);
    let px = img.to_straight();
    let red = |x: usize, y: usize| {
        let at = (y * img.width as usize + x) * 4;
        px[at] > 200 && px[at + 1] < 60 && px[at + 2] < 60 && px[at + 3] > 200
    };
    // The middle of each quarter of the first tile, then of the one above it.
    for (y, right) in [(26, true), (35, false), (8, true), (17, false)] {
        assert_eq!([red(9, y), red(27, y)], [false, right], "row {y}");
    }
}

/// A record of version 1300 holding `body`, as the file nests them: the version, the length, then
/// the body.
fn tagged(body: &[u8]) -> Vec<u8> {
    [1300u32.to_le_bytes().as_slice(), (body.len() as u32).to_le_bytes().as_slice(), body].concat()
}

/// The fill record `id` of version 13 with a linear fountain fill from `from` to `to`.
fn fountain(id: u32, from: [u8; 12], to: [u8; 12]) -> Vec<u8> {
    fountain_of(id, 50, &[(0, from), (100, to)])
}

/// The fountain fill of a square from red to blue, as the reader gives it.
pub(crate) fn two_color_fountain() -> std::sync::Arc<craft_cdr::model::FountainFill> {
    let (red, blue) = (synth::color(5, [0, 0, 255, 0]), synth::color(5, [255, 0, 0, 0]));
    let bytes = tiled_drawing(vec![fountain(1, red, blue)], vec![], vec![filled_square(1, None, vec![])]);
    let drawing = craft_cdr::read(&bytes, Default::default()).unwrap();
    let craft_cdr::model::Object::Shape(shape) = &drawing.pages[0].layers[0].objects[0] else { panic!("{drawing:?}") };
    shape.fountain.clone().unwrap()
}

/// The fill record `id` of version 13 with a linear fountain fill of `stops`, positions in percent,
/// and the midpoint `midpoint`, in percent.
fn fountain_of(id: u32, midpoint: u8, stops: &[(u16, [u8; 12])]) -> Vec<u8> {
    let mut body = vec![0; 42];
    body[0] = 1;
    body[38] = midpoint;
    body[40..42].copy_from_slice(&(stops.len() as u16).to_le_bytes());
    for &(offset, color) in stops {
        body.push(1);
        body.extend(12u32.to_le_bytes());
        body.extend(color);
        body.extend([0; 5]);
        body.extend(offset.to_le_bytes());
    }
    body.extend([0; 8]);
    let fill = [2u16.to_le_bytes().to_vec(), tagged(&body), vec![0; 8]].concat();
    [id.to_le_bytes().to_vec(), tagged(&fill)].concat()
}

/// The argument of a graded transparency of version 13 from (10, 5) to (30, 25), made of the gray
/// fountain fill `fill`.
fn graded_transparency(fill: u32) -> (u32, Vec<u8>) {
    graded_transparency_between(fill, [10.0, 5.0, 30.0, 25.0])
}

/// The argument of a graded transparency of version 13 between the points `ends`, x and y of each,
/// made of the gray fountain fill `fill`.
fn graded_transparency_between(fill: u32, ends: [f64; 4]) -> (u32, Vec<u8>) {
    let v = V(1300);
    let mut body = vec![0u8; 117];
    body[0] = 5;
    body[9..13].copy_from_slice(&1u32.to_le_bytes());
    body[29..33].copy_from_slice(&1u32.to_le_bytes());
    body[37..39].copy_from_slice(&1u16.to_le_bytes());
    body[41..57].copy_from_slice(&ends.map(|c| v.coord(c)).concat());
    body[57..61].copy_from_slice(&125u32.to_le_bytes());
    body[69..77].copy_from_slice(&100f64.to_le_bytes());
    body[81..85].copy_from_slice(&2u32.to_le_bytes());
    body[105..109].copy_from_slice(&fill.to_le_bytes());
    (8000, tagged(&body))
}

/// A fountain fill opens as a gradient and a graded transparency as an opacity mask, both without a
/// warning.
#[test]
fn fountain_fills_and_graded_transparency_open_without_a_warning() {
    use vectorcraft_color::Paint;
    use vectorcraft_doc::appearance::AppearanceItem;
    let (red, blue) = (synth::color(5, [0, 0, 255, 0]), synth::color(5, [255, 0, 0, 0]));
    let (white, black) = (synth::color(9, [255, 0, 0, 0]), synth::color(9, [0; 4]));
    let fills = || vec![fountain(1, red, blue), fountain(2, white, black), V(1300).fill(3, &red)];
    for (fill, extra) in [(1, vec![]), (3, vec![graded_transparency(2)])] {
        let bytes = tiled_drawing(fills(), vec![], vec![filled_square(fill, None, extra)]);
        let (doc, warnings) = super::cdr::import(&bytes).unwrap();
        assert!(warnings.is_empty(), "{fill}: {warnings:?}");
        let [square] = paths(&doc).try_into().unwrap_or_else(|p| panic!("{fill}: {p:?}"));
        let [AppearanceItem::Fill(paint)] = square.appearance.items.as_slice() else { panic!("{fill}: {:?}", square.appearance) };
        assert_eq!((matches!(paint.paint, Paint::Gradient(_)), square.extras().mask.is_some()), (fill == 1, fill == 3), "{fill}");
        assert_eq!(square.opacity, 1.0, "{fill}");
    }
}

/// The mask of a graded transparency takes four anchors and one object from what a saved document
/// may hold, as its square does. When it does not fit, the square opens without it, with a warning.
#[test]
fn a_mask_past_what_a_saved_document_may_hold_is_left_out() {
    use craft_cdr::Warning;
    let red = synth::color(5, [0, 0, 255, 0]);
    let [white, black] = white_and_black();
    let fills = vec![fountain(2, white, black), V(1300).fill(3, &red)];
    let bytes = tiled_drawing(fills, vec![], vec![filled_square(3, None, vec![graded_transparency(2)])]);
    for (anchors, objects, masked) in [(8, 2, true), (7, 2, false), (8, 1, false)] {
        let (doc, notes) = super::cdr::document_within(&bytes, anchors, objects);
        let [square] = paths(&doc).try_into().unwrap_or_else(|p| panic!("{anchors} {objects}: {p:?}"));
        assert_eq!(square.extras().mask.is_some(), masked, "{anchors} {objects}");
        assert_eq!(notes, if masked { vec![] } else { vec![Warning::TooDeep, Warning::Lenses] }, "{anchors} {objects}");
    }
}

/// The gray inks of the opaque and the clear end of a graded transparency.
fn white_and_black() -> [[u8; 12]; 2] {
    [synth::color(9, [255, 0, 0, 0]), synth::color(9, [0; 4])]
}

/// The outline table with outline 2, black, `width` points wide, of line type `line_type`.
fn black_outline(line_type: u16, width: f64) -> synth::Node {
    let black = synth::color(2, [0, 0, 0, 100]);
    list(b"otlt", vec![chunk(b"outl", V(1300).outline(2, synth::Pen { line_type, width, cap: 0, join: 0 }, &black, &[]))])
}

/// A clipping path takes no graded transparency, so neither does its outline behind the fill: the
/// container shows whole, with the warning.
#[test]
fn a_graded_container_with_its_outline_behind_the_fill_shows_whole() {
    use vectorcraft_color::BlendMode;
    use vectorcraft_doc::Knockout;

    let [white, black] = white_and_black();
    let fills = vec![V(1300).fill(1, &synth::color(5, [0, 0, 255, 0])), fountain(2, white, black)];
    // Line type 0x12 puts the outline behind the fill.
    let tables = vec![synth::clpt(vec![(5, vec![filled_square(1, None, vec![])])]), black_outline(0x12, 4.0)];
    let (id, mut mask) = graded_transparency(2);
    mask[8 + 77] = 9; // Multiply.
    let extra = vec![synth::container(5), (10, 2u32.to_le_bytes().to_vec()), (id, mask)];
    let (doc, warnings) = super::cdr::import(&tiled_drawing(fills, tables, vec![filled_square(1, None, extra)])).unwrap();
    let layer = doc.layers.iter().find_map(|l| l.children().filter(|kids| !kids.is_empty())).unwrap();
    let [pair] = layer.as_slice() else { panic!("{layer:?}") };
    let [_, group] = pair.children().unwrap().as_slice() else { panic!("{pair:?}") };
    assert_eq!((pair.knockout, group.knockout), (Knockout::Neutral, Knockout::Neutral));
    let art = paths(&doc);
    let [outline, clip, inside] = art.as_slice() else { panic!("{art:?}") };
    assert!(matches!(clip.kind, NodeKind::Path { clipping: true, .. }), "{:?}", clip.kind);
    for node in [outline, clip] {
        assert_eq!((node.opacity, node.blend), (1.0, BlendMode::Normal));
    }
    assert_eq!([outline, clip, inside].map(|n| n.extras().mask.is_some()), [false; 3]);
    let [w] = warnings.as_slice() else { panic!("{warnings:?}") };
    assert_eq!(w, super::cdr::LENSES);
}

/// The mask of a graded transparency covers all that a hairline outline can paint, miter spikes
/// included.
#[test]
fn a_graded_transparency_covers_a_hairline_outline() {
    use vectorcraft_doc::appearance::AppearanceItem;
    let [white, black] = white_and_black();
    let fills = vec![V(1300).fill(1, &synth::color(5, [0, 0, 255, 0])), fountain(2, white, black)];
    let extra = vec![(10, 2u32.to_le_bytes().to_vec()), graded_transparency(2)];
    let (doc, warnings) = super::cdr::import(&tiled_drawing(fills, vec![black_outline(2, 0.0)], vec![filled_square(1, None, extra)])).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let [square] = paths(&doc).try_into().unwrap_or_else(|p| panic!("{p:?}"));
    let [AppearanceItem::Fill(_), AppearanceItem::Stroke(stroke)] = square.appearance.items.as_slice() else { panic!("{:?}", square.appearance) };
    let painted = square.geometric_bounds().unwrap().inflate(stroke.reach(), stroke.reach());
    let covered = square.extras().mask.as_ref().unwrap().art.geometric_bounds().unwrap();
    assert_eq!(covered.union(painted), covered, "{painted:?}");
}

/// Graded transparencies left out for their far ends use none of the stops that a drawing's
/// gradients share, and their midpoints are not named as approximated.
#[test]
fn graded_transparencies_left_out_leave_the_gradients_their_stops() {
    use vectorcraft_color::Paint;
    use vectorcraft_doc::appearance::AppearanceItem;
    let (red, blue) = (synth::color(5, [0, 0, 255, 0]), synth::color(5, [255, 0, 0, 0]));
    let [white, _] = white_and_black();
    let fills = vec![fountain(1, red, blue), fountain_of(2, 70, &[(0, white); 256]), V(1300).fill(3, &red)];
    // The matrix takes the far end 40,000,000 points away. The file lists objects front to back and
    // they are read from the back, so the gradient comes after 1024 masks of 256 stops.
    let far = filled_square(3, Some([100.0, 0.0, 0.0, 100.0, 0.0, 0.0]), vec![graded_transparency_between(2, [0.0, 0.0, 400_000.0, 0.0])]);
    let mut objects = vec![filled_square(1, None, vec![])];
    objects.extend(vec![far; 1024]);
    let (doc, warnings) = super::cdr::import(&tiled_drawing(fills, vec![], objects)).unwrap();
    let art = paths(&doc);
    assert_eq!(art.len(), 1025);
    assert_eq!(art.iter().filter(|n| n.extras().mask.is_some()).count(), 0);
    let items = &art[1024].appearance.items;
    assert!(matches!(items.as_slice(), [AppearanceItem::Fill(f)] if matches!(f.paint, Paint::Gradient(_))), "{items:?}");
    let [w] = warnings.as_slice() else { panic!("{warnings:?}") };
    assert_eq!(w, super::cdr::LENSES);
}

/// A bitmap that the drawing crops keeps its pixels and is clipped to the crop, without a warning.
#[test]
fn cropped_bitmaps_open_clipped_without_a_warning() {
    let v = V(1300);
    let gray = bitmap(5, 8, vec![0; 3], vec![0; 3]);
    let corner = [(6.0, 2.0, 0x00), (9.0, 2.0, 0x40), (9.0, 8.0, 0x40), (6.0, 8.0, 0x48)];
    let object = synth::cropped_bitmap(v, 1, (0.0, 10.0), (30.0, 0.0), None, &corner);
    let bytes = bitmap_drawing(vec![synth::bmp(v, 1, &gray, None)], vec![object]);
    assert!(craft_cdr::read(&bytes, craft_cdr::Limits::default()).unwrap().warnings.is_empty());
    let (doc, warnings) = super::cdr::import(&bytes).unwrap();
    assert_eq!(images(&doc).iter().map(|im| (im.width, im.height)).collect::<Vec<_>>(), [(3, 2)]);
    assert!(warnings.is_empty(), "{warnings:?}");
    let art = paths(&doc);
    let [clip, _] = art.as_slice() else { panic!("expected the clip and the image: {art:?}") };
    assert!(matches!(clip.kind, NodeKind::Path { clipping: true, .. }), "{:?}", clip.kind);
}

/// Text of versions 16 and later opens as type: text set along a curve as type on the curve where
/// its object places it, 30 pt along and 6 pt to its right, above the curve's own path, and
/// paragraph text in its frame at the size its transform gives the frame, its letters unscaled and
/// its lines 1.5 line heights of the font apart.
#[test]
fn text_of_version_16_opens_on_its_path_and_in_its_frame() {
    use synth::{Tx16Look, Tx16Para, Tx16Text};
    use vectorcraft_doc::TextKind;
    for version in [1600, 2400] {
        let v = V(version);
        let look = Tx16Look { size: Some(20.0), ..Tx16Look::default() };
        let styled = |text: &str, artistic: bool, line_spacing: Option<u32>| {
            let plain = Tx16Text::plain(text, artistic);
            let paras = plain.paras.into_iter().map(|p| Tx16Para { base: look.clone(), line_spacing, ..p }).collect();
            Tx16Text { paras, ..plain }
        };
        let along = Tx16Text { on_path: true, ..styled("along", true, None) };
        let along = synth::numbered(synth::on_path(v, synth::text_object16(v, 4, &[], None, &along), 30.0, -6.0), 1);
        let framed = styled("framed", false, Some(1_500_000));
        let framed = synth::text_object16(v, 6, &[synth::frame_arg(v, 200.0, 100.0)], Some([2.0, 0.0, 0.0, 3.0, 0.0, 0.0]), &framed);
        let points = v.points(&[(0.0, 0.0, 0x00), (50.0, 0.0, 0x40), (50.0, 80.0, 0x40)]);
        let curve = synth::numbered(synth::object(v, 3, &[(30, points)], Some([2.0, 0.0, 0.0, 2.0, 5.0, -5.0])), 2);
        let doc = list(b"doc ", vec![synth::mcfg(v, 612.0, 792.0), synth::link_table(&[[0x40, 1, 2]])]);
        let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", vec![along, curve, framed])]);
        let (doc, warnings) = super::cdr::import(&synth::file_of(version, vec![doc, page])).unwrap();
        assert!(warnings.is_empty(), "{version}: {warnings:?}");
        // Bottom to top.
        let art = paths(&doc);
        let [framed, curve, along] = art.as_slice() else { panic!("{version}: {art:?}") };
        let (NodeKind::Text(framed), NodeKind::Path { path: curve, .. }, NodeKind::Text(along)) = (&framed.kind, &curve.kind, &along.kind) else {
            panic!("{version}: {art:?}")
        };

        assert_eq!(along.plain_text(), "along", "{version}");
        let TextKind::OnPath { path, start, end: None } = &along.kind else { panic!("{version}: {:?}", along.kind) };
        let (b, c) = (along.xf * path.bounds().unwrap().origin(), curve.bounds().unwrap().origin());
        assert!((b - c).hypot() < 1e-6, "{version}: {b:?} {c:?}");
        assert!((path.length() - 260.0).abs() < 0.01, "{version}: {}", path.length());
        // The curve's corner lies past the start of the text, so the way there is as long on both.
        assert!((start * path.length() - 30.0).abs() < 0.01, "{version}: {start}");
        let style = &along.runs[0].style;
        assert!((style.baseline_shift + 6.0).abs() < 0.01 && (style.size - 20.0).abs() < 0.01, "{version}: {style:?}");

        let frame = framed.area_frame().and_then(|f| f.bounds()).unwrap_or_else(|| panic!("{version}: {:?}", framed.kind));
        assert!((frame.width() - 400.0).abs() < 0.01 && (frame.height() - 300.0).abs() < 0.01, "{version}: {frame:?}");
        assert!((framed.xf.determinant().abs() - 1.0).abs() < 1e-6, "{version}: {:?}", framed.xf);
        let style = &framed.runs[0].style;
        let face = vectorcraft_text::FontDb::global().style_face(style).unwrap();
        let (ascent, descent) = face.vertical_metrics();
        let line = style.size * (ascent + descent) / face.units_per_em();
        let leading = style.leading.unwrap_or_else(|| panic!("{version}: automatic leading"));
        assert!((style.size - 20.0).abs() < 0.01 && (leading - 1.5 * line).abs() < 1e-6, "{version}: {leading} for {line}");
    }
}

/// A drawing of `version` with a 72 pt line whose outline of `width` names `ids` as its start and
/// end arrowheads. Arrowhead 7 is a triangle six widths long that reaches three widths to the left
/// of the way the line runs and two to the right, and its line stops five widths from its end.
fn arrowed_line(version: u16, width: f64, ids: [u32; 2]) -> Vec<u8> {
    let v = V(version);
    let triangle = [(0.0, 0.0, 0x0C), (-6.0, 3.0, 0x44), (-6.0, -2.0, 0x44), (0.0, 0.0, 0x48)];
    let pen = synth::Pen { line_type: 2, width, cap: 0, join: 0 };
    let outline = v.arrowed(v.outline(1, pen, &synth::color(5, [0, 0, 255, 0]), &[]), 0, ids);
    let head = chunk(b"arrw", synth::arrow(7, false, 5.0, &triangle, 1));
    let styles = list(b"doc ", vec![list(b"arrt", vec![head]), list(b"otlt", vec![chunk(b"outl", outline)])]);
    let points = v.points(&[(0.0, 0.0, 0x00), (72.0, 0.0, 0x40)]);
    let line = synth::object(v, 3, &[(10, 1u32.to_le_bytes().to_vec()), (30, points)], None);
    let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "Art", vec![line])]);
    synth::file_of(version, vec![styles, page])
}

/// An arrowhead on a line thinner than the least weight arrowheads are drawn at opens with a
/// warning that it is drawn larger.
#[test]
fn an_arrowhead_on_a_thin_line_opens_with_a_warning() {
    let (doc, warnings) = super::cdr::import(&arrowed_line(1300, 0.2, [0, 7])).unwrap();
    assert_eq!(warnings, [super::cdr::THIN_HEADS]);
    let [line] = paths(&doc).try_into().unwrap_or_else(|p| panic!("{p:?}"));
    let stroke = line.appearance.stroke().unwrap();
    assert_eq!((stroke.start_arrow.is_some(), stroke.end_arrow.is_some()), (false, true));
}

/// The arrowheads at the start and the end of a line are arrowheads of its stroke in the size the
/// drawing gives, with their tips on the line's ends and their wider side on the same side of the
/// line at both, and the line stops under them where the drawing says.
#[test]
fn arrowheads_open_on_the_ends_of_the_line() {
    use vectorcraft_doc::arrow::stroke_pieces;
    for version in [600, 1300] {
        for ids in [[7, 0], [0, 7], [7, 7], [0, 0]] {
            let (doc, warnings) = super::cdr::import(&arrowed_line(version, 2.0, ids)).unwrap();
            assert!(warnings.is_empty(), "{version} {ids:?}: {warnings:?}");
            let [line] = paths(&doc).try_into().unwrap_or_else(|p| panic!("{version} {ids:?}: {p:?}"));
            assert_eq!(line.appearance.items.len(), 1, "{version} {ids:?}: {:?}", line.appearance);
            let stroke = line.appearance.stroke().unwrap();
            let path = line.path_data().unwrap().to_bezpath();
            let ends = path.control_box();
            let pieces = stroke_pieces(&path, stroke);
            // The outline is 2 pt wide, and y points down.
            let head = |x0: f64| kurbo::Rect::new(x0, ends.y0 - 6.0, x0 + 12.0, ends.y0 + 4.0);
            let mut expected = Vec::new();
            let mut drawn = (ends.x0, ends.x1);
            if ids[0] != 0 {
                expected.push(head(ends.x0));
                drawn.0 += 10.0;
            }
            if ids[1] != 0 {
                expected.push(head(ends.x1 - 12.0));
                drawn.1 -= 10.0;
            }
            assert_eq!(pieces.heads.len(), expected.len(), "{version} {ids:?}");
            for (arrow, want) in pieces.heads.iter().zip(expected) {
                let got = arrow.outline.control_box();
                assert!(
                    (got.origin() - want.origin()).hypot() < 1e-3 && (got.size() - want.size()).to_vec2().hypot() < 1e-3,
                    "{version} {ids:?}: {got:?} {want:?}"
                );
            }
            let line = pieces.line.control_box();
            assert!((line.x0 - drawn.0).abs() < 1e-3 && (line.x1 - drawn.1).abs() < 1e-3, "{version} {ids:?}: {line:?}");
        }
    }
}

/// A uniform transparency, a winding flag and hidden and locked flags of a drawing of version 16
/// open as the object's opacity, blend mode and fill rule and as hidden and locked nodes, without
/// a warning.
#[test]
fn transparency_winding_and_flags_open_on_the_art() {
    let v = V(1600);
    let args = vec![(30, v.rect(10.0, 10.0, 0.0)), synth::transparency(40.0, 29), (14001, vec![1, 0, 0, 0])];
    let object = synth::flagged(synth::object(v, 1, &args, None), [0x10, 0, 0, 8]);
    let layers = vec![
        synth::layer(v, [0, 0, 0, 0x98], "Shown", vec![object]),
        synth::layer(v, [0, 1, 0, 0x98], "Hidden", vec![synth::object(v, 1, &args[..1], None)]),
    ];
    let file = synth::file_of(1600, vec![synth::page(false, layers)]);
    let (doc, warnings) = super::cdr::import(&file).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    // Bottom to top: "Hidden", then "Shown".
    let states: Vec<(String, bool)> = doc.layers.iter().map(|l| (l.name.clone().unwrap_or_default(), l.visible)).collect();
    assert_eq!(states, [("Hidden".to_string(), false), ("Shown".to_string(), true)]);
    let shown = doc.layers[1].children().unwrap();
    let [n] = shown.as_slice() else { panic!("{shown:?}") };
    assert!(matches!(n.kind, NodeKind::Path { rule: vectorcraft_doc::geom::FillRule::NonZero, .. }), "{:?}", n.kind);
    assert!((n.opacity - 0.6).abs() < 1e-6 && n.blend == vectorcraft_color::BlendMode::Overlay, "{} {:?}", n.opacity, n.blend);
    assert!(n.locked && n.visible);
}

/// A uniform transparency of a drawing of versions 7 to 12, whose record has a layout of its own,
/// opens as the object's opacity and blend mode, without a warning.
#[test]
fn transparency_of_drawings_before_version_13_opens_on_the_art() {
    for version in [700, 1200] {
        let v = V(version);
        let args = vec![(30, v.rect(10.0, 10.0, 0.0)), synth::transparency_of(v, 40.0, 29, 0)];
        let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", vec![synth::object(v, 1, &args, None)])]);
        let (doc, warnings) = super::cdr::import(&synth::file_of(version, vec![page])).unwrap();
        assert!(warnings.is_empty(), "{version}: {warnings:?}");
        let art = doc.layers[0].children().unwrap();
        let [n] = art.as_slice() else { panic!("{version}: {art:?}") };
        assert!((n.opacity - 0.6).abs() < 1e-6 && n.blend == vectorcraft_color::BlendMode::Overlay, "{version}: {} {:?}", n.opacity, n.blend);
    }
}
