//! Raster images: an IMAGE comes in as an image linked to the file its IMAGEDEF names, placed as
//! its corner and pixel vectors say and clipped by its clip boundary; images the export wrote come
//! back where they were.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect};
use vectorcraft_doc::links::{hash_bytes, missing_placeholder, unread_key};
use vectorcraft_doc::{Document, ImageBlob, ImageObject, Node, NodeKind, Unit};

use super::*;
use crate::{DxfOptions, DxfVersion};

/// A DXF file of `entities` and `objects` (each a run of pairs).
fn drawing(entities: &[(i32, &str)], objects: &[(i32, &str)]) -> Vec<u8> {
    with_blocks(&[], entities, objects)
}

/// A DXF file of `blocks`, `entities` and `objects` (each a run of pairs).
fn with_blocks(blocks: &[(i32, &str)], entities: &[(i32, &str)], objects: &[(i32, &str)]) -> Vec<u8> {
    let mut p: Vec<(i32, &str)> = vec![(0, "SECTION"), (2, "HEADER"), (9, "$ACADVER"), (1, "AC1015"), (0, "ENDSEC")];
    p.extend([(0, "SECTION"), (2, "BLOCKS")]);
    p.extend_from_slice(blocks);
    p.extend([(0, "ENDSEC"), (0, "SECTION"), (2, "ENTITIES")]);
    p.extend_from_slice(entities);
    p.extend([(0, "ENDSEC"), (0, "SECTION"), (2, "OBJECTS")]);
    p.extend_from_slice(objects);
    p.extend([(0, "ENDSEC"), (0, "EOF")]);
    p.iter().map(|(c, v)| format!("{c:>3}\n{v}\n")).collect::<String>().into_bytes()
}

/// An IMAGEDEF with handle `handle` naming `file`, 30 × 10 pixels.
fn def<'a>(handle: &'a str, file: &'a str) -> Vec<(i32, &'a str)> {
    vec![(0, "IMAGEDEF"), (5, handle), (100, "AcDbRasterImageDef"), (1, file), (10, "30"), (20, "10")]
}

/// An IMAGE of IMAGEDEF `def` with its lower-left corner at (10, 20) and 2-unit pixels, `size`
/// pixels (none given: `None`), followed by `more` groups.
fn image<'a>(def: &'a str, size: Option<(&'a str, &'a str)>, more: &[(i32, &'a str)]) -> Vec<(i32, &'a str)> {
    let mut e = vec![(0, "IMAGE"), (8, "Photos"), (100, "AcDbRasterImage"), (10, "10"), (20, "20"), (11, "2"), (21, "0"), (12, "0"), (22, "2")];
    if let Some((w, h)) = size {
        e.extend([(13, w), (23, h)]);
    }
    e.push((340, def));
    e.extend_from_slice(more);
    e
}

/// Points at 1:1, not centred: drawing (x, y) lands at document (x, artboard height − y).
fn points() -> ImportOptions {
    ImportOptions { unit: Some(Unit::Points), scale: Some(1.0), center: false, ..ImportOptions::default() }
}

fn nodes(doc: &Document) -> Vec<Node> {
    let mut out = vec![];
    doc.walk(|n| out.push(n.clone()));
    out
}

fn images(doc: &Document) -> Vec<ImageObject> {
    nodes(doc)
        .into_iter()
        .filter_map(|n| match n.kind {
            NodeKind::Image(im) => Some(*im),
            _ => None,
        })
        .collect()
}

/// Where image `im`'s pixel corner `(x, y)` lands.
fn at(im: &ImageObject, x: f64, y: f64) -> Point {
    im.xf * Point::new(x, y)
}

fn near(a: Point, b: Point) -> bool {
    a.distance(b) < 1e-9
}

#[test]
fn an_image_comes_in_linked_to_its_file_with_its_top_left_pixel_at_the_top_left() {
    let bytes = drawing(&image("1F", Some(("30", "10")), &[]), &def("1F", r"photos\scan.png"));
    let r = import(&bytes, &points()).unwrap();
    assert!(!r.warnings.iter().any(|w| w.contains("left out")), "{:?}", r.warnings);
    let doc = &r.document;
    assert_eq!(doc.layers.iter().filter_map(|l| l.name.as_deref()).collect::<Vec<_>>(), ["Photos"]);
    let ims = images(doc);
    assert_eq!(ims.len(), 1);
    let im = &ims[0];
    assert_eq!(im.link.as_ref().map(|l| l.path.as_str()), Some(r"photos\scan.png"));
    assert_eq!((im.width, im.height), (30, 10));
    // The drawing's 60 × 20 units from (10, 20): y up there, y down here.
    let h = doc.artboards[0].rect.height();
    assert!(near(at(im, 0.0, 0.0), Point::new(10.0, h - 40.0)), "{:?}", at(im, 0.0, 0.0));
    assert!(near(at(im, 30.0, 10.0), Point::new(70.0, h - 20.0)), "{:?}", at(im, 30.0, 10.0));
    // Until its file is read it shows the placeholder.
    assert!(doc.images.get(&im.key).is_some_and(ImageBlob::is_proxy));
}

/// A link keeps the path that the drawing stores, and with it the one from the drawing's folder when the path
/// is relative. The image data has the key of a file that was never read.
#[test]
fn an_image_keeps_its_file_s_relative_path_and_the_key_of_an_unread_file() {
    let placeholder = hash_bytes(&missing_placeholder().unwrap());
    for (path, relative) in [
        ("scan.png", Some("scan.png")),
        (r".\photos\scan.png", Some("./photos/scan.png")),
        (r"..\photos/scan.png", Some("../photos/scan.png")),
        ("/photos/scan.png", None),
        (r"C:\photos\scan.png", None),
        (r"\\server\photos\scan.png", None),
    ] {
        let doc = import(&drawing(&image("1F", Some(("30", "10")), &[]), &def("1F", path)), &points()).unwrap().document;
        let ims = images(&doc);
        let links: Vec<_> = ims.iter().filter_map(|im| im.link.as_ref()).map(|l| (l.path.as_str(), l.relative.as_deref())).collect();
        assert_eq!(links, [(path, relative)]);
        assert_eq!(ims[0].key, unread_key(&placeholder, path), "{path}");
        assert_eq!(hash_bytes(&doc.images[&ims[0].key].bytes), placeholder, "{path}");
    }
}

#[test]
fn an_image_without_its_own_size_takes_its_file_s_and_two_images_of_one_file_share_its_data() {
    let mut e = image("1F", None, &[]);
    e.extend(image("1F", Some(("30", "10")), &[]));
    let doc = import(&drawing(&e, &def("1F", "scan.png")), &points()).unwrap().document;
    let ims = images(&doc);
    assert_eq!(ims.iter().map(|im| (im.width, im.height)).collect::<Vec<_>>(), [(30, 10), (30, 10)]);
    assert_eq!(ims[0].key, ims[1].key);
    assert_eq!(doc.images.len(), 1);
}

#[test]
fn a_clip_boundary_clips_the_image_and_the_whole_image_s_boundary_does_not() {
    // Pixels 5 to 14 across and 2 to 6 down: a 20 × 10 unit window.
    let part = image("1F", Some(("30", "10")), &[(280, "1"), (71, "1"), (91, "2"), (14, "4.5"), (24, "1.5"), (14, "14.5"), (24, "6.5")]);
    let r = import(&drawing(&part, &def("1F", "scan.png")), &points()).unwrap();
    let all = nodes(&r.document);
    let group = all.iter().find(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })).expect("a clip group");
    let children = group.children().unwrap();
    assert!(matches!(children[0].kind, NodeKind::Path { clipping: true, .. }));
    assert!(matches!(children[1].kind, NodeKind::Image(_)));
    let h = r.document.artboards[0].rect.height();
    let clip = children[0].geometric_bounds().unwrap();
    // x 10 + 2·5 to 10 + 2·15; y down from the image's top (20 + 2·10) 2·2 to 2·7.
    let want = Rect::new(20.0, h - 40.0 + 4.0, 40.0, h - 40.0 + 14.0);
    assert!([(clip.x0, want.x0), (clip.y0, want.y0), (clip.x1, want.x1), (clip.y1, want.y1)].iter().all(|(a, b)| (a - b).abs() < 1e-9), "{clip:?}");
    // The default boundary, the whole image, makes no group; clipping off ignores a boundary.
    let whole = image("1F", Some(("30", "10")), &[(280, "1"), (71, "1"), (91, "2"), (14, "-0.5"), (24, "-0.5"), (14, "29.5"), (24, "9.5")]);
    let off = image("1F", Some(("30", "10")), &[(280, "0"), (71, "1"), (91, "2"), (14, "4.5"), (24, "1.5"), (14, "14.5"), (24, "6.5")]);
    for e in [whole, off] {
        let doc = import(&drawing(&e, &def("1F", "scan.png")), &points()).unwrap().document;
        assert!(!nodes(&doc).iter().any(|n| matches!(n.kind, NodeKind::Group { .. })), "no clip group");
        assert_eq!(images(&doc).len(), 1);
    }
}

#[test]
fn a_clip_boundary_with_a_repeated_corner_still_clips_the_image() {
    let boundary = image(
        "1F",
        Some(("30", "10")),
        &[
            (280, "1"),
            (71, "2"),
            (91, "4"),
            (14, "-0.5"),
            (24, "-0.5"),
            (14, "29.5"),
            (24, "-0.5"),
            (14, "-0.5"),
            (24, "-0.5"),
            (14, "-0.5"),
            (24, "9.5"),
        ],
    );
    let doc = import(&drawing(&boundary, &def("1F", "scan.png")), &points()).unwrap().document;
    let all = nodes(&doc);
    let group = all.iter().find(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })).expect("a clip group");
    let children = group.children().unwrap();
    assert!(matches!(children[0].kind, NodeKind::Path { clipping: true, .. }));
    assert!(matches!(children[1].kind, NodeKind::Image(_)));
}

#[test]
fn image_display_flags_control_clipping_only_when_present() {
    for (display, clipping, clipped) in [(None, "1", true), (Some("9"), "1", false), (Some("13"), "1", true), (Some("13"), "0", false)] {
        let mut boundary = vec![(280, clipping), (71, "1"), (91, "2"), (14, "4.5"), (24, "1.5"), (14, "14.5"), (24, "6.5")];
        if let Some(flags) = display {
            boundary.push((70, flags));
        }
        let e = image("1F", Some(("30", "10")), &boundary);
        let r = import(&drawing(&e, &def("1F", "scan.png")), &points()).unwrap();
        assert_eq!(images(&r.document).len(), 1);
        assert_eq!(nodes(&r.document).iter().any(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })), clipped, "{display:?}, {clipping}");
    }
}

#[test]
fn images_requested_opaque_warn_once_and_other_images_do_not() {
    for (display, opaque) in [(None, false), (Some("9"), false), (Some("1"), true), (Some("5"), true)] {
        let flags: Vec<_> = display.map(|flags| (70, flags)).into_iter().collect();
        let mut e = image("1F", Some(("30", "10")), &flags);
        e.extend(image("1F", Some(("30", "10")), &flags));
        let r = import(&drawing(&e, &def("1F", "scan.png")), &points()).unwrap();
        assert_eq!(images(&r.document).len(), 2);
        let warnings: Vec<_> = r.warnings.iter().filter(|w| w.contains("opaque") && w.contains("transparency")).collect();
        assert_eq!(warnings.len(), usize::from(opaque), "{display:?}: {:?}", r.warnings);
    }
}

#[test]
fn a_polygon_clip_keeps_its_points_and_an_inverted_clip_shows_the_whole_image_with_a_warning() {
    let tri = image(
        "1F",
        Some(("30", "10")),
        &[(280, "1"), (71, "2"), (91, "3"), (14, "-0.5"), (24, "-0.5"), (14, "29.5"), (24, "-0.5"), (14, "-0.5"), (24, "9.5")],
    );
    let doc = import(&drawing(&tri, &def("1F", "scan.png")), &points()).unwrap().document;
    let clip = nodes(&doc).into_iter().find(|n| matches!(n.kind, NodeKind::Path { clipping: true, .. })).expect("a clip path");
    let NodeKind::Path { path, .. } = &clip.kind else { panic!("not a path") };
    let im = &images(&doc)[0];
    let mut corners: Vec<Point> = path.to_bezpath().elements().iter().filter_map(|el| el.end_point()).collect();
    // The path may draw its closing edge as a line back to the start.
    if corners.len() > 1 && corners.first() == corners.last() {
        corners.pop();
    }
    assert_eq!(corners.len(), 3, "{corners:?}");
    for (c, (x, y)) in corners.iter().zip([(0.0, 0.0), (30.0, 0.0), (0.0, 10.0)]) {
        assert!(near(*c, at(im, x, y)), "{c:?}");
    }
    // The same triangle closed by repeating its first point still clips: three corners of the
    // image's box and a repeat are not the box.
    let closed = image(
        "1F",
        Some(("30", "10")),
        &[
            (280, "1"),
            (71, "2"),
            (91, "4"),
            (14, "-0.5"),
            (24, "-0.5"),
            (14, "29.5"),
            (24, "-0.5"),
            (14, "29.5"),
            (24, "9.5"),
            (14, "-0.5"),
            (24, "-0.5"),
        ],
    );
    let doc = import(&drawing(&closed, &def("1F", "scan.png")), &points()).unwrap().document;
    assert!(nodes(&doc).iter().any(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })), "a clip group");
    // A clip point far out of range leaves the image out.
    let far = image(
        "1F",
        Some(("30", "10")),
        &[(280, "1"), (71, "2"), (91, "3"), (14, "-0.5"), (24, "-0.5"), (14, "1e308"), (24, "-0.5"), (14, "-0.5"), (24, "9.5")],
    );
    let r = import(&drawing(&far, &def("1F", "scan.png")), &points()).unwrap();
    assert!(images(&r.document).is_empty());
    assert!(r.warnings.iter().any(|w| w.contains("clip boundaries reach out of range")), "{:?}", r.warnings);
    let mut inverted = tri.clone();
    inverted.push((290, "1"));
    let r = import(&drawing(&inverted, &def("1F", "scan.png")), &points()).unwrap();
    assert!(!nodes(&r.document).iter().any(|n| matches!(n.kind, NodeKind::Group { .. })));
    assert!(r.warnings.iter().any(|w| w.contains("inverted image clips")), "{:?}", r.warnings);
}

#[test]
fn images_without_usable_file_references_do_not_expand_the_artboard() {
    for objects in [def("1F", "scan.png"), def("2A", "  ")] {
        let mut far = image("2A", Some(("30", "10")), &[]);
        for (code, value) in &mut far {
            if *code == 10 || *code == 20 {
                *value = "100000";
            }
        }
        let mut entities = vec![(0, "LINE"), (10, "0"), (20, "0"), (11, "100"), (21, "50")];
        entities.extend(far);
        let r = import(&drawing(&entities, &objects), &points()).unwrap();
        assert!(images(&r.document).is_empty());
        assert!(r.warnings.iter().any(|w| w.contains("name no image file")), "{:?}", r.warnings);
        assert!(nodes(&r.document).iter().any(|n| matches!(n.kind, NodeKind::Path { .. })));
        let board = r.document.artboards[0].rect;
        assert!(board.width() < 1000.0 && board.height() < 1000.0, "{board:?}");
    }
}

/// Entities, objects, and the warning they give.
type Case<'a> = (Vec<(i32, &'a str)>, Vec<(i32, &'a str)>, &'a str);

#[test]
fn images_that_name_no_file_or_have_no_size_or_area_are_left_out_with_warnings() {
    let cases: [Case; 4] = [
        (image("2A", Some(("30", "10")), &[]), def("1F", "scan.png"), "name no image file"),
        (image("1F", Some(("30", "10")), &[]), def("1F", "  "), "name no image file"),
        (image("1F", Some(("0", "10")), &[]), vec![(0, "IMAGEDEF"), (5, "1F"), (1, "scan.png")], "no size in pixels"),
        (
            vec![(0, "IMAGE"), (10, "10"), (20, "20"), (11, "2"), (21, "0"), (12, "4"), (22, "0"), (13, "30"), (23, "10"), (340, "1F")],
            def("1F", "scan.png"),
            "no width or height",
        ),
    ];
    for (e, o, why) in cases {
        let r = import(&drawing(&e, &o), &points()).unwrap();
        assert!(images(&r.document).is_empty(), "{why}");
        assert!(r.warnings.iter().any(|w| w.contains(why)), "{why}: {:?}", r.warnings);
        assert!(!r.warnings.iter().any(|w| w.contains("of these types")), "an IMAGE is not an unknown entity: {:?}", r.warnings);
    }
    // Brightness, contrast and fade are noted.
    let faded = image("1F", Some(("30", "10")), &[(283, "40")]);
    let r = import(&drawing(&faded, &def("1F", "scan.png")), &points()).unwrap();
    assert_eq!(images(&r.document).len(), 1);
    assert!(r.warnings.iter().any(|w| w.contains("fade")), "{:?}", r.warnings);
}

#[test]
fn an_image_whose_show_image_flag_is_off_is_hidden() {
    let o = def("1F", "scan.png");
    for (flags, shown) in [("3", 1), ("1", 1), ("2", 0), ("0", 0)] {
        let r = import(&drawing(&image("1F", Some(("30", "10")), &[(70, flags)]), &o), &points()).unwrap();
        assert_eq!(images(&r.document).len(), shown, "group 70 = {flags}");
        assert!(!r.warnings.iter().any(|w| w.contains("of these types")), "{:?}", r.warnings);
    }
}

#[test]
fn a_clipped_image_far_out_in_a_named_block_comes_in_when_its_insert_places_it_on_the_canvas() {
    // The block's image sits 10,000,000 units out, and the insert moves it back next to the origin.
    let tri = [(280, "1"), (71, "2"), (91, "3"), (14, "-0.5"), (24, "-0.5"), (14, "29.5"), (24, "-0.5"), (14, "-0.5"), (24, "9.5")];
    let mut far = vec![(0, "IMAGE"), (8, "Photos"), (100, "AcDbRasterImage"), (10, "10000010"), (20, "20")];
    far.extend([(11, "2"), (21, "0"), (12, "0"), (22, "2"), (13, "30"), (23, "10"), (340, "1F")]);
    let head = far.len();
    far.extend_from_slice(&tri);
    let block_of = |image: &[(i32, &'static str)]| {
        let mut block = vec![(0, "BLOCK"), (2, "B"), (70, "0"), (10, "0"), (20, "0")];
        block.extend_from_slice(image);
        block.push((0, "ENDBLK"));
        block
    };
    let insert = [(0, "INSERT"), (8, "Photos"), (2, "B"), (10, "-10000000"), (20, "0")];
    let r = import(&with_blocks(&block_of(&far), &insert, &def("1F", "scan.png")), &points()).unwrap();
    assert!(!r.warnings.iter().any(|w| w.contains("clip boundaries reach out of range")), "{:?}", r.warnings);
    let art = &r.document.symbols.first().expect("a symbol").art;
    assert!(matches!(art.kind, NodeKind::Group { clip: true, .. }), "{:?}", art.kind);
    // A clip point far from its own image in the block still leaves the image out.
    let mut farther = far[..head].to_vec();
    farther.extend([(280, "1"), (71, "2"), (91, "3"), (14, "-0.5"), (24, "-0.5"), (14, "1e308"), (24, "-0.5"), (14, "-0.5"), (24, "9.5")]);
    let r = import(&with_blocks(&block_of(&farther), &insert, &def("1F", "scan.png")), &points()).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("clip boundaries reach out of range")), "{:?}", r.warnings);
    // A wide image whose corner is far out, cropped to a part near the origin, comes in too.
    let mut wide = vec![(0, "IMAGE"), (8, "Photos"), (100, "AcDbRasterImage"), (10, "-5000000"), (20, "0")];
    wide.extend([(11, "1000"), (21, "0"), (12, "0"), (22, "1000"), (13, "10000"), (23, "10"), (340, "1F")]);
    wide.extend([(280, "1"), (71, "2"), (91, "3"), (14, "5200"), (24, "0"), (14, "5400"), (24, "0"), (14, "5200"), (24, "5")]);
    let at_origin = [(0, "INSERT"), (8, "Photos"), (2, "B"), (10, "0"), (20, "0")];
    let r = import(&with_blocks(&block_of(&wide), &at_origin, &def("1F", "scan.png")), &points()).unwrap();
    assert!(!r.warnings.iter().any(|w| w.contains("clip boundaries reach out of range")), "{:?}", r.warnings);
    assert!(r.document.symbols.first().is_some_and(|s| matches!(s.art.kind, NodeKind::Group { clip: true, .. })));
    // A block's image near the origin whose clip reaches out of range where the insert places it
    // is left out with that warning, and the block's other art stays.
    let mut reaching = vec![(0, "IMAGE"), (8, "Photos"), (100, "AcDbRasterImage"), (10, "10"), (20, "20")];
    reaching.extend([(11, "2"), (21, "0"), (12, "0"), (22, "2"), (13, "30"), (23, "10"), (340, "1F")]);
    reaching.extend([(280, "1"), (71, "2"), (91, "3"), (14, "-0.5"), (24, "-0.5"), (14, "2000010"), (24, "-0.5"), (14, "-0.5"), (24, "9.5")]);
    reaching.extend([(0, "LINE"), (8, "Photos"), (10, "0"), (20, "0"), (11, "50"), (21, "50")]);
    let r = import(&with_blocks(&block_of(&reaching), &at_origin, &def("1F", "scan.png")), &points()).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("clip boundaries reach out of range")), "{:?}", r.warnings);
    let placed = nodes(&r.document);
    assert!(!placed.iter().any(|n| matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::Image(_))));
    assert!(placed.iter().any(|n| matches!(n.kind, NodeKind::Path { clipping: false, .. })), "the block's line");
    // The block's symbol has no instance left, so it is not kept with the image it holds.
    assert!(r.document.symbols.is_empty(), "{:?}", r.document.symbols.iter().map(|s| &s.name).collect::<Vec<_>>());
}

#[test]
fn a_symbol_that_only_placements_drawn_as_art_use_is_not_charged_twice() {
    // Block B holds a 600,000-point polyline and an image whose clip reaches out of range where an
    // insert at the origin places it, so that insert draws B's art instead of an instance.
    let mut owned: Vec<(i32, String)> = vec![(0, "BLOCK".into()), (2, "B".into()), (70, "0".into()), (10, "0".into()), (20, "0".into())];
    owned.extend([(0, "IMAGE".into()), (8, "Photos".into()), (100, "AcDbRasterImage".into()), (10, "10".into()), (20, "20".into())]);
    owned.extend([(11, "2".into()), (21, "0".into()), (12, "0".into()), (22, "2".into()), (13, "30".into()), (23, "10".into())]);
    owned.extend([(340, "1F".into()), (280, "1".into()), (71, "2".into()), (91, "3".into()), (14, "-0.5".into()), (24, "-0.5".into())]);
    owned.extend([(14, "2000010".into()), (24, "-0.5".into()), (14, "-0.5".into()), (24, "9.5".into())]);
    owned.extend([(0, "LWPOLYLINE".into()), (8, "Photos".into()), (90, "600000".into()), (70, "0".into())]);
    for i in 0..600_000 {
        owned.extend([(10, format!("{}", i % 100)), (20, format!("{}", i / 100))]);
    }
    owned.push((0, "ENDBLK".into()));
    let block: Vec<(i32, &str)> = owned.iter().map(|(c, v)| (*c, v.as_str())).collect();
    let at_origin = [(0, "INSERT"), (8, "Photos"), (2, "B"), (10, "0"), (20, "0")];
    let r = import(&with_blocks(&block, &at_origin, &def("1F", "scan.png")), &points()).unwrap();
    // 1,200,000 points if the unused symbol stayed charged: past the tests' limit of 1,000,000.
    assert!(!r.warnings.iter().any(|w| w.contains("path points")), "{:?}", r.warnings);
    assert!(nodes(&r.document).iter().any(|n| matches!(n.kind, NodeKind::Path { clipping: false, .. })), "the block's polyline");
    assert!(r.document.symbols.is_empty());
    // A second insert that places B in range makes the symbol again, which is charged again: its
    // polyline no longer fits, and the first insert's stays.
    let both = [(0, "INSERT"), (8, "Photos"), (2, "B"), (10, "0"), (20, "0"), (0, "INSERT"), (8, "Photos"), (2, "B"), (10, "-2000000"), (20, "0")];
    let r = import(&with_blocks(&block, &both, &def("1F", "scan.png")), &points()).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("path points")), "{:?}", r.warnings);
    let placed = nodes(&r.document);
    assert!(placed.iter().any(|n| matches!(n.kind, NodeKind::Path { clipping: false, .. })), "the first insert's polyline");
    assert!(placed.iter().any(|n| matches!(n.kind, NodeKind::SymbolInstance { .. })), "the second insert's instance");
    assert_eq!(r.document.symbols.len(), 1);
}

#[test]
fn a_symbol_that_only_a_removed_symbol_placed_is_removed_with_it() {
    // Block B holds a 600,000-point polyline and an image whose clip reaches out of range where the
    // drawing's insert of block A, which places B, puts it. That insert draws A's art and removes
    // A's symbol; B's symbol, which only A's art placed, goes too, so drawing B's art fits.
    let mut owned: Vec<(i32, String)> = vec![(0, "BLOCK".into()), (2, "B".into()), (70, "0".into()), (10, "0".into()), (20, "0".into())];
    owned.extend([(0, "LWPOLYLINE".into()), (8, "Photos".into()), (90, "600000".into()), (70, "0".into())]);
    for i in 0..600_000 {
        owned.extend([(10, format!("{}", i % 100)), (20, format!("{}", i / 100))]);
    }
    owned.extend([(0, "IMAGE".into()), (8, "Photos".into()), (100, "AcDbRasterImage".into()), (10, "10".into()), (20, "20".into())]);
    owned.extend([(11, "2".into()), (21, "0".into()), (12, "0".into()), (22, "2".into()), (13, "30".into()), (23, "10".into())]);
    owned.extend([(340, "1F".into()), (280, "1".into()), (71, "2".into()), (91, "3".into()), (14, "-0.5".into()), (24, "-0.5".into())]);
    owned.extend([(14, "2000010".into()), (24, "-0.5".into()), (14, "-0.5".into()), (24, "9.5".into()), (0, "ENDBLK".into())]);
    owned.extend([(0, "BLOCK".into()), (2, "A".into()), (70, "0".into()), (10, "0".into()), (20, "0".into())]);
    owned.extend([(0, "INSERT".into()), (8, "Photos".into()), (2, "B".into()), (10, "0".into()), (20, "0".into()), (0, "ENDBLK".into())]);
    let blocks: Vec<(i32, &str)> = owned.iter().map(|(c, v)| (*c, v.as_str())).collect();
    let insert = [(0, "INSERT"), (8, "Photos"), (2, "A"), (10, "0"), (20, "0")];
    let r = import(&with_blocks(&blocks, &insert, &def("1F", "scan.png")), &points()).unwrap();
    assert!(!r.warnings.iter().any(|w| w.contains("path points")), "{:?}", r.warnings);
    assert!(nodes(&r.document).iter().any(|n| matches!(n.kind, NodeKind::Path { clipping: false, .. })), "B's polyline");
    assert!(r.document.symbols.is_empty());
}

/// Block B holds an image clipped by a triangle with a corner at (`far`, −0.5) in pixel space, and
/// block A places B by `inner` beside an image of its own clipped near it; the drawing places A
/// at the origin scaled by `outer`.
fn nested(far: &'static str, inner: &[(i32, &'static str)], outer: &'static str) -> Vec<u8> {
    let clipped = |x: &'static str, corner: &'static str| {
        let mut e = vec![(0, "IMAGE"), (8, "Photos"), (100, "AcDbRasterImage"), (10, x), (20, "20")];
        e.extend([(11, "2"), (21, "0"), (12, "0"), (22, "2"), (13, "30"), (23, "10"), (340, "1F")]);
        e.extend([(280, "1"), (71, "2"), (91, "3"), (14, "-0.5"), (24, "-0.5"), (14, corner), (24, "-0.5"), (14, "-0.5"), (24, "9.5")]);
        e
    };
    let mut blocks = vec![(0, "BLOCK"), (2, "B"), (70, "0"), (10, "0"), (20, "0")];
    blocks.extend(clipped("10", far));
    blocks.extend([(0, "ENDBLK"), (0, "BLOCK"), (2, "A"), (70, "0"), (10, "0"), (20, "0")]);
    blocks.extend([(0, "INSERT"), (8, "Photos"), (2, "B"), (10, "0"), (20, "0")]);
    blocks.extend_from_slice(inner);
    blocks.extend(clipped("100", "29.5"));
    blocks.push((0, "ENDBLK"));
    let insert = [(0, "INSERT"), (8, "Photos"), (2, "A"), (10, "0"), (20, "0"), (41, outer), (42, outer)];
    with_blocks(&blocks, &insert, &def("1F", "scan.png"))
}

#[test]
fn a_block_s_clip_point_beyond_any_usable_range_leaves_its_image_out_even_where_inserts_scale_it_back() {
    // B's clip corner is 2e19 units out in its own space, and two inserts at the smallest scale
    // would bring it back next to the origin.
    let r = import(&nested("1e19", &[(41, "1e-12"), (42, "1e-12")], "1e-12"), &points()).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("clip boundaries reach out of range")), "{:?}", r.warnings);
    let mut held = 0;
    for s in &r.document.symbols {
        s.art.walk(&mut |n: &Node| held += usize::from(matches!(n.kind, NodeKind::Image(_))));
    }
    assert_eq!(held + images(&r.document).len(), 1, "A's own image");
}

#[test]
fn a_clip_reach_placed_by_an_overflowing_transform_is_unbounded() {
    use super::build::placed_reach;
    let out = |b: Rect| ![b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite());
    // Across, the terms of every corner overflow with opposite signs to NaN, which a union with
    // another symbol's reach would drop; the reach is unbounded instead.
    let h = 1e300;
    let xf = Affine::new([h, 1.0, -h, 1.0, 0.0, 0.0]);
    let r = Rect::new(1e10, 1e10, 2e10, 2e10);
    let near = Rect::new(0.0, 0.0, 10.0, 10.0);
    let whole = placed_reach(xf, r);
    assert!(out(whole.union(near)), "{whole:?}");
    // An unbounded reach stays unbounded wherever it is placed.
    assert!(out(placed_reach(Affine::scale(1e-12), whole).union(near)));
    assert!(out(placed_reach(Affine::IDENTITY, whole).union(near)));
    // A placement that stays finite is the box of the placed corners.
    let b = placed_reach(Affine::new([0.0, 1.0, -1.0, 0.0, 5.0, 0.0]), near);
    assert_eq!((b.x0, b.y0, b.x1, b.y1), (-5.0, 0.0, 5.0, 10.0));
}

#[test]
fn clip_paths_count_against_the_path_point_limit() {
    // A 1,000-point clip in an anonymous block placed 1,100 times: 1,001,000 path elements, past
    // the tests' limit of 1,000,000.
    let mut clip: Vec<(i32, String)> = vec![(280, "1".into()), (71, "2".into()), (91, "1000".into())];
    for i in 0..1000 {
        let a = f64::from(i) * std::f64::consts::TAU / 1000.0;
        clip.extend([(14, format!("{}", 14.5 + 10.0 * a.cos())), (24, format!("{}", 4.5 + 4.0 * a.sin()))]);
    }
    let clip: Vec<(i32, &str)> = clip.iter().map(|(c, v)| (*c, v.as_str())).collect();
    let mut block = vec![(0, "BLOCK"), (2, "*U1"), (70, "1"), (10, "0"), (20, "0")];
    block.extend(image("1F", Some(("30", "10")), &clip));
    block.push((0, "ENDBLK"));
    let insert = [(0, "INSERT"), (2, "*U1"), (10, "0"), (20, "0"), (70, "1100"), (44, "100")];
    let r = import(&with_blocks(&block, &insert, &def("1F", "scan.png")), &points()).unwrap();
    let clips = nodes(&r.document).iter().filter(|n| matches!(n.kind, NodeKind::Path { clipping: true, .. })).count();
    assert!((900..1000).contains(&clips), "{clips} clip paths");
    assert!(r.warnings.iter().any(|w| w.contains("path points")), "{:?}", r.warnings);
}

#[test]
fn an_insert_drawn_as_art_gets_back_its_unused_symbol_s_objects_at_the_object_limit() {
    // Block B holds a line and an image whose clip reaches out of range where B's insert places
    // it: 4 objects as a symbol. 99,996 lines before it leave exactly room for that symbol under
    // the tests' limit of 100,000 objects, so its insert draws B's art in the room the unused
    // symbol gives back.
    let mut blocks = vec![(0, "BLOCK"), (2, "*U1"), (70, "1"), (10, "0"), (20, "0")];
    blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "1"), (21, "0")]);
    blocks.extend([(0, "ENDBLK"), (0, "BLOCK"), (2, "B"), (70, "0"), (10, "0"), (20, "0")]);
    blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "50"), (11, "5"), (21, "50")]);
    let reaching = [(280, "1"), (71, "2"), (91, "3"), (14, "-0.5"), (24, "-0.5"), (14, "2000010"), (24, "-0.5"), (14, "-0.5"), (24, "9.5")];
    blocks.extend(image("1F", Some(("30", "10")), &reaching));
    blocks.push((0, "ENDBLK"));
    // An insert makes at most 10,000 copies: nine of 100 × 100 and one of 84 × 119.
    let mut entities = vec![];
    for (cols, rows) in std::iter::repeat_n(("100", "100"), 9).chain([("84", "119")]) {
        entities.extend([(0, "INSERT"), (2, "*U1"), (10, "0"), (20, "0"), (70, cols), (71, rows), (44, "1"), (45, "1")]);
    }
    entities.extend([(0, "INSERT"), (8, "Photos"), (2, "B"), (10, "0"), (20, "0")]);
    let r = import(&with_blocks(&blocks, &entities, &def("1F", "scan.png")), &points()).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("clip boundaries reach out of range")), "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w == super::build::TOO_MANY), "{:?}", r.warnings);
    let lines = nodes(&r.document).iter().filter(|n| matches!(n.kind, NodeKind::Path { clipping: false, .. })).count();
    assert_eq!(lines, 99_997, "the lines and B's line");
    assert!(r.document.symbols.is_empty());
}

#[test]
fn copies_drawn_as_art_past_the_object_limit_stop_without_looking_at_the_block() {
    // Block B: 200 lines and an image whose clip reaches out of range unless its copy sits left of
    // the origin. 99,796 lines, B's symbol and the first copy's instance fill the tests' limit of
    // 100,000 objects; the next 9,999 copies would each look at B's 201 items, past the tests'
    // block-work limit of 1,000,000.
    let mut blocks = vec![(0, "BLOCK"), (2, "*U1"), (70, "1"), (10, "0"), (20, "0")];
    blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "1"), (21, "0")]);
    blocks.extend([(0, "ENDBLK"), (0, "BLOCK"), (2, "B"), (70, "0"), (10, "0"), (20, "0")]);
    for _ in 0..200 {
        blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "50"), (11, "5"), (21, "50")]);
    }
    let reaching = [(280, "1"), (71, "2"), (91, "3"), (14, "-0.5"), (24, "-0.5"), (14, "2000010"), (24, "-0.5"), (14, "-0.5"), (24, "9.5")];
    blocks.extend(image("1F", Some(("30", "10")), &reaching));
    blocks.push((0, "ENDBLK"));
    let mut entities = vec![];
    for (cols, rows) in std::iter::repeat_n(("100", "100"), 9).chain([("79", "124")]) {
        entities.extend([(0, "INSERT"), (2, "*U1"), (10, "0"), (20, "0"), (70, cols), (71, rows), (44, "1"), (45, "1")]);
    }
    entities.extend([(0, "INSERT"), (8, "Photos"), (2, "B"), (10, "-35"), (20, "0"), (70, "10000"), (44, "10")]);
    let r = import(&with_blocks(&blocks, &entities, &def("1F", "scan.png")), &points()).unwrap();
    assert!(r.warnings.iter().any(|w| w == super::build::TOO_MANY), "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("too much work")), "{:?}", r.warnings);
}

#[test]
fn copies_of_a_symbol_taken_out_at_the_object_limit_are_not_drawn_again() {
    // Block B: an image whose clip reaches out of range only for the first copy, and 200 lines.
    // 99,800 lines and the first copy, drawn as art in the room its unused symbol gives back,
    // fill the tests' limit of 100,000 objects; each of the next 9,999 copies would draw the
    // symbol again from B's 201 items, past the tests' block-work limit of 1,000,000.
    let mut blocks = vec![(0, "BLOCK"), (2, "*U1"), (70, "1"), (10, "0"), (20, "0")];
    blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "1"), (21, "0")]);
    blocks.extend([(0, "ENDBLK"), (0, "BLOCK"), (2, "B"), (70, "0"), (10, "0"), (20, "0")]);
    let reaching = [(280, "1"), (71, "2"), (91, "3"), (14, "-0.5"), (24, "-0.5"), (14, "2000010"), (24, "-0.5"), (14, "-0.5"), (24, "9.5")];
    blocks.extend(image("1F", Some(("30", "10")), &reaching));
    for _ in 0..200 {
        blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "50"), (11, "5"), (21, "50")]);
    }
    blocks.push((0, "ENDBLK"));
    let mut entities = vec![];
    for (cols, rows) in std::iter::repeat_n(("100", "100"), 9).chain([("98", "100")]) {
        entities.extend([(0, "INSERT"), (2, "*U1"), (10, "0"), (20, "0"), (70, cols), (71, rows), (44, "1"), (45, "1")]);
    }
    entities.extend([(0, "INSERT"), (8, "Photos"), (2, "B"), (10, "-25"), (20, "0"), (70, "10000"), (44, "-10")]);
    let r = import(&with_blocks(&blocks, &entities, &def("1F", "scan.png")), &points()).unwrap();
    assert!(r.warnings.iter().any(|w| w == super::build::TOO_MANY), "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("too much work")), "{:?}", r.warnings);
}

/// A document with a 4 × 2 pixel image, 5 pt pixels, its top-left corner at (10, 20).
fn image_doc() -> Document {
    let png = craft_image_codecs::encode(
        &craft_image_codecs::Image::from_raw(
            4,
            2,
            craft_image_codecs::ChannelLayout::Rgba,
            craft_image_codecs::SampleType::U8,
            [0u8, 0, 255, 255].repeat(8),
        )
        .unwrap(),
        craft_image_codecs::Format::Png,
        &craft_image_codecs::EncodeOptions::default(),
    )
    .unwrap();
    let mut d = Document::new(200.0, 100.0);
    let layer = d.add_layer(Some("Photos"));
    let im = ImageObject {
        key: "raster-1".into(),
        width: 4,
        height: 2,
        xf: Affine::translate((10.0, 20.0)) * Affine::scale(5.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    d.insert(Some(layer), usize::MAX, n).unwrap();
    d.images.insert("raster-1".into(), ImageBlob { mime: "image/png".into(), bytes: Arc::new(png), proxy: None, file_font: Default::default() });
    d
}

/// Import `bytes`, written from [`image_doc`], and check its one image: linked to `name`, the file
/// the export wrote, and the size and way up it had.
fn written_and_read(bytes: &[u8], name: &str) {
    let doc = import(bytes, &points()).unwrap().document;
    let ims = images(&doc);
    assert_eq!(ims.len(), 1, "{:?}", nodes(&doc).iter().map(|n| &n.kind).collect::<Vec<_>>());
    let im = &ims[0];
    assert_eq!(im.link.as_ref().map(|l| l.path.as_str()), Some(name));
    assert_eq!((im.width, im.height), (4, 2));
    // 20 × 10 pt with the top-left pixel at the top-left, as it was.
    let (tl, br) = (at(im, 0.0, 0.0), at(im, 4.0, 2.0));
    assert!((br.x - tl.x - 20.0).abs() < 1e-6 && (br.y - tl.y - 10.0).abs() < 1e-6, "{tl:?} {br:?}");
}

#[test]
fn an_image_the_export_wrote_comes_back_linked_to_the_file_it_wrote() {
    let d = image_doc();
    let out = crate::export(&d, &DxfOptions { region: d.artboards[0].rect, unit: Unit::Points, ..DxfOptions::default() }).unwrap();
    assert_eq!(out.images.len(), 1);
    written_and_read(&out.bytes, &out.images[0].name);
}

#[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
#[test]
fn an_image_in_a_dwg_drawing_comes_in_as_in_its_dxf() {
    let d = image_doc();
    let o = DxfOptions { version: DxfVersion::R2000, region: d.artboards[0].rect, unit: Unit::Points, ..DxfOptions::default() };
    let out = crate::export(&d, &o).unwrap();
    crate::dwg::allow_in_process();
    let dwg = craft_dwg::dxf_to_dwg_as(&out.bytes, "AC1018").unwrap();
    written_and_read(&dwg, &out.images[0].name);
}
