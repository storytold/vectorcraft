//! The limit on the anchors of copies of art, and definitions there is no room for.

use craft_geom::{Point, SubPath, Vec2};

use super::*;

/// `f` run with at most `limit` anchors in the copies the writers it makes write.
fn with_copied_anchors<T>(limit: usize, f: impl FnOnce() -> T) -> T {
    writer::COPIED_ANCHOR_LIMIT.with(|c| c.set(limit));
    let out = f();
    writer::COPIED_ANCHOR_LIMIT.with(|c| c.set(writer::MAX_COPIED_ANCHORS));
    out
}

/// A filled polygon of `anchors` anchors, 40 wide, around (20, 20).
fn polygon(doc: &mut Document, anchors: usize) -> Node {
    let at = |i: usize| Point::new(20.0, 20.0) + Vec2::from_angle(i as f64 / anchors as f64 * std::f64::consts::TAU) * 20.0;
    let points: Vec<Point> = (0..anchors).map(at).collect();
    Node::path(doc.alloc_id(), PathData::single(SubPath::polyline(&points, true)), Appearance::basic(solid(Color::BLACK), Paint::None, 0.0))
}

fn add_symbol(doc: &mut Document, name: &str, art: Node) {
    doc.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
}

/// An instance of `symbol` with isolation of its own, which is written as the symbol's art.
fn isolated(doc: &mut Document, symbol: &str, at: f64) -> Node {
    let mut n = instance(doc, symbol, Affine::translate((at, 0.0)));
    n.isolate = true;
    n
}

/// The anchors of each path on the layers of `out` read back, and whether art was left out.
fn anchors_written(out: &AiEditingOutput) -> (Vec<usize>, bool) {
    let mut found = vec![];
    for layer in &crate::ai_alone(&out.program).unwrap().0.layers {
        paths(std::slice::from_ref(layer), &mut found);
    }
    let anchors = found.iter().filter_map(|n| n.path_data()).map(|p| p.subpaths.iter().map(|sp| sp.anchors.len()).sum()).collect();
    (anchors, out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT))
}

/// Six copies of a path of 100 anchors, in instances written as their art because of isolation,
/// knockout or a live effect, fit in a limit of as many anchors as they hold. With room for one anchor
/// less, the last is left out, with the warning. The document's own path, of more anchors than the
/// limit, is written each time.
#[test]
fn copies_of_a_detailed_path_stay_within_the_anchor_limit() {
    // GUARDS: a path counted as one object whatever its anchors, so its copies had no limit on them.
    for kind in ["isolated", "knocked out", "moved by an effect"] {
        let mut doc = Document::new(400.0, 100.0);
        let own = polygon(&mut doc, 1000);
        put(&mut doc, own);
        let art = polygon(&mut doc, 100);
        add_symbol(&mut doc, "Leaf", art);
        for i in 0..6 {
            let mut n = instance(&mut doc, "Leaf", Affine::translate((50.0 * f64::from(i), 0.0)));
            match kind {
                "isolated" => n.isolate = true,
                "knocked out" => n.knockout = Knockout::On,
                _ => n.appearance.effects.push(fx("distort.transform", serde_json::json!({"moveH": 10.0}))),
            }
            put(&mut doc, n);
        }
        let written = |limit: usize| anchors_written(&with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap()));
        let (whole, left_out) = written(writer::MAX_COPIED_ANCHORS);
        assert_eq!((whole.len(), whole[0], left_out), (7, 1000, false), "{kind}: {whole:?}");
        // The effect may split a path where it moves it, the same way in each copy.
        let each = whole[1];
        assert!(each >= 100, "{kind}: {each} anchors in a copy");
        assert_eq!(whole, [vec![1000], vec![each; 6]].concat(), "{kind}");
        assert_eq!(written(6 * each), (whole.clone(), false), "{kind}");
        assert_eq!(written(6 * each - 1), (whole[..6].to_vec(), true), "{kind}");
        assert_eq!(written(each - 1), (vec![1000], true), "{kind}");
    }
}

/// The limit holds 400 copies of a path of 10,000 anchors and 40 of one of 100,000, and 300 copies of
/// a path of 500 anchors are all written.
#[test]
fn hundreds_of_copies_of_detailed_art_are_all_written() {
    assert_eq!((writer::MAX_COPIED_ANCHORS / 10_000, writer::MAX_COPIED_ANCHORS / 100_000), (400, 40));
    let mut doc = Document::new(400.0, 100.0);
    let art = polygon(&mut doc, 500);
    add_symbol(&mut doc, "Leaf", art);
    for i in 0..300 {
        let n = isolated(&mut doc, "Leaf", f64::from(i));
        put(&mut doc, n);
    }
    assert_eq!(anchors_written(&export_ai_editing(&doc, &opts()).unwrap()), (vec![500; 300], false));
}

/// Copies of a path of 500 anchors don't fit in a limit of 400, and are left out without taking the
/// room of the copies of 100 anchors above them. The first is placed to find that out, and the second
/// isn't.
#[test]
fn copies_that_can_not_fit_leave_the_room_to_others() {
    let mut doc = Document::new(400.0, 100.0);
    for (name, anchors) in [("Tree", 500), ("Leaf", 100)] {
        let art = polygon(&mut doc, anchors);
        add_symbol(&mut doc, name, art);
    }
    for (i, name) in ["Tree", "Tree", "Leaf", "Leaf", "Leaf"].into_iter().enumerate() {
        let n = isolated(&mut doc, name, 50.0 * i as f64);
        put(&mut doc, n);
    }
    writer::INSTANCES_PLACED.with(|c| c.set(0));
    let out = with_copied_anchors(400, || export_ai_editing(&doc, &opts()).unwrap());
    assert_eq!(anchors_written(&out), (vec![100; 3], true));
    assert_eq!(writer::INSTANCES_PLACED.with(std::cell::Cell::get), 4);
}

/// Area type wrapped by a plain path stays type when a copy of a symbol's art is left out for its
/// anchors: the path it wraps around is written.
#[test]
fn wrapped_type_stays_type_when_copies_are_left_out() {
    let mut doc = wrapped_body(300.0, 200.0, Rect::new(10.0, 10.0, 290.0, 190.0), |doc| {
        vec![wrapped(square(doc, Rect::new(100.0, 40.0, 160.0, 120.0), Color::gray(0.5)), 4.0, false)]
    });
    let art = polygon(&mut doc, 100);
    add_symbol(&mut doc, "Leaf", art);
    let n = isolated(&mut doc, "Leaf", 0.0);
    put(&mut doc, n);
    for (limit, left_out) in [(100, false), (99, true)] {
        let out = with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap());
        assert_eq!(anchors_written(&out).1, left_out, "room for {limit}");
        assert!(area_type(&crate::ai_alone(&out.program).unwrap().0).is_some(), "room for {limit}: {:?}", out.warnings);
    }
}

/// Once the copies left out hold as many anchors as the limit, art that doesn't fit isn't placed any
/// more. With room for 400 anchors, 4 of 20 copies of 100 are placed and written, and no other is
/// placed. With room for 450, 4 are written, 5 are placed and left out, and the last 11 aren't placed.
#[test]
fn copies_past_the_anchor_limit_are_not_placed() {
    let mut doc = Document::new(400.0, 100.0);
    let art = polygon(&mut doc, 100);
    add_symbol(&mut doc, "Leaf", art);
    for i in 0..20 {
        let n = isolated(&mut doc, "Leaf", f64::from(i));
        put(&mut doc, n);
    }
    for (limit, placed) in [(400, 4), (450, 9)] {
        writer::INSTANCES_PLACED.with(|c| c.set(0));
        let out = with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap());
        assert_eq!(anchors_written(&out), (vec![100; 4], true), "room for {limit}");
        assert_eq!(writer::INSTANCES_PLACED.with(std::cell::Cell::get), placed, "room for {limit}");
    }
}

/// The copies of a scatter brush's art along a stroke stay within the limit. The outlines of a
/// calligraphic stroke are made from the document's own path, so they are all written.
#[test]
fn only_strokes_of_brushes_with_art_are_copies() {
    for (brush, left_out) in [("Dots", true), ("6 pt. Flat", false)] {
        let mut doc = Document::new(400.0, 100.0);
        let line = shapes::line((20.0, 50.0).into(), (180.0, 50.0).into());
        let mut line = Node::path(doc.alloc_id(), line, Appearance::basic(Paint::None, solid(Color::BLACK), 1.0));
        line.appearance.stroke_mut().unwrap().brush = Some(brush.into());
        put(&mut doc, line);
        let out = with_copied_anchors(1, || export_ai_editing(&doc, &opts()).unwrap());
        assert_eq!(anchors_written(&out).1, left_out, "{brush}");
    }
}

/// The tiles of a pattern fill written as its tiles are copies: with room for 200 anchors, no more
/// are written, and the rest of the tiles are left out with the warning.
#[test]
fn tiles_of_detailed_art_stay_within_the_anchor_limit() {
    let mut doc = Document::new(400.0, 400.0);
    let dot = polygon(&mut doc, 50);
    // Rows of bricks aren't a grid, so the fill is written as its tiles.
    doc.patterns.push(vectorcraft_doc::PatternDef {
        tile: Rect::new(0.0, 0.0, 40.0, 40.0),
        tile_type: vectorcraft_doc::TileType::BrickByRow { offset: 0.5 },
        ..vectorcraft_doc::PatternDef::new("Bricks", vec![Arc::new(dot)])
    });
    let fill = Paint::Pattern { pattern: "Bricks".into(), xf: Affine::IDENTITY };
    let filled = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 320.0, 320.0)), Appearance::basic(fill, Paint::None, 0.0));
    put(&mut doc, filled);
    let (whole, warned) = anchors_written(&export_ai_editing(&doc, &opts()).unwrap());
    let whole: usize = whole.iter().sum();
    assert!(whole > 1000 && !warned, "{whole} anchors, left out: {warned}");
    let (cut, warned) = anchors_written(&with_copied_anchors(200, || export_ai_editing(&doc, &opts()).unwrap()));
    let cut: usize = cut.iter().sum();
    assert!((50..=200).contains(&cut) && warned, "{cut} anchors, left out: {warned}");
}

/// The region an image is cut to counts with its anchors in each copy of the image, and not at all
/// for the document's own image.
#[test]
fn regions_of_cut_images_count_their_anchors_in_copies() {
    let cut_image = |doc: &mut Document| {
        let xf = Affine::scale_non_uniform(100.0 / 3.0, 20.0);
        let photo = image_node(doc, ImageBlob::png(rgb_png()), (3, 2), xf, None);
        let squares: Vec<Rect> = (0..5).map(|i| Rect::new(20.0 * f64::from(i), 5.0, 20.0 * f64::from(i) + 10.0, 15.0)).collect();
        cut_by_a_group(doc, &squares, photo)
    };
    // The images on the layers, and whether art is left out, with room for `limit` anchors.
    let images = |doc: &Document, limit: usize| {
        let out = with_copied_anchors(limit, || export_ai_editing(doc, &opts()).unwrap());
        let mut found = vec![];
        paths(&crate::ai_alone(&out.program).unwrap().0.layers, &mut found);
        (found.iter().filter(|n| matches!(n.kind, NodeKind::Image(_))).count(), anchors_written(&out).1)
    };
    let mut own = Document::new(400.0, 100.0);
    let photo = cut_image(&mut own);
    put(&mut own, photo);
    assert_eq!(images(&own, 0), (1, false));
    let mut copies = Document::new(400.0, 100.0);
    let photo = cut_image(&mut copies);
    add_symbol(&mut copies, "Photo", photo);
    for i in 0..3 {
        let n = isolated(&mut copies, "Photo", 110.0 * f64::from(i));
        put(&mut copies, n);
    }
    // Five squares, of at least four anchors each.
    let region = (0..100).find(|limit| images(&copies, *limit).0 == 1).unwrap();
    assert!(region >= 20, "{region} anchors");
    assert_eq!(images(&copies, 3 * region), (3, false));
    assert_eq!(images(&copies, 3 * region - 1), (2, true));
}

/// How many times a definition's art is written for `doc`, with room for `objects` objects and
/// `anchors` anchors of copies, and whether art is left out.
fn definitions_written(doc: &Document, objects: usize, anchors: usize) -> (usize, bool) {
    writer::DEFINITIONS_WRITTEN.with(|c| c.set(0));
    let out = with_copied_anchors(anchors, || export_within(doc, &opts(), objects).unwrap());
    (writer::DEFINITIONS_WRITTEN.with(std::cell::Cell::get), out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT))
}

/// 20 squares in a group, inside (0, 0)-(40, 40).
fn squares(doc: &mut Document) -> Node {
    let squares = (0..20).map(|i| square(doc, Rect::new(f64::from(i), 0.0, f64::from(i) + 1.0, 1.0), Color::BLACK)).collect();
    group(doc, squares, false)
}

/// A symbol whose definition doesn't fit in the object limit is written once, not again for each of
/// the five opacity masks that place it, each of which is left out.
#[test]
fn a_symbol_without_room_for_its_objects_is_written_once() {
    // GUARDS: each later instance wrote the whole definition again and gave it back.
    let mut doc = Document::new(200.0, 100.0);
    let art = squares(&mut doc);
    add_symbol(&mut doc, "Badge", art);
    for _ in 0..5 {
        let mut masked = square(&mut doc, Rect::new(0.0, 0.0, 40.0, 40.0), Color::BLACK);
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(instance(&mut doc, "Badge", Affine::IDENTITY), false)));
        put(&mut doc, masked);
    }
    assert_eq!(definitions_written(&doc, 15, writer::MAX_COPIED_ANCHORS), (1, true));
    assert_eq!(definitions_written(&doc, crate::import::MAX_EDITING_OBJECTS, writer::MAX_COPIED_ANCHORS), (1, false));
}

/// A symbol whose art holds two copies of another's 100 anchors, with room for 150, is written once,
/// not again for each of its five instances. The symbol it copies is defined.
#[test]
fn a_symbol_without_room_for_its_copies_is_written_once() {
    let mut doc = Document::new(400.0, 100.0);
    let leaf = polygon(&mut doc, 100);
    add_symbol(&mut doc, "Leaf", leaf);
    let leaves = vec![isolated(&mut doc, "Leaf", 0.0), isolated(&mut doc, "Leaf", 5.0)];
    let twig = group(&mut doc, leaves, false);
    add_symbol(&mut doc, "Twig", twig);
    for i in 0..5 {
        let n = instance(&mut doc, "Twig", Affine::translate((50.0 * f64::from(i), 0.0)));
        put(&mut doc, n);
    }
    let objects = crate::import::MAX_EDITING_OBJECTS;
    assert_eq!(definitions_written(&doc, objects, 150), (2, true));
    assert_eq!(definitions_written(&doc, objects, 200), (2, false));
}

/// A pattern whose definition doesn't fit in the object limit is written once, not again for each of
/// the five paths it fills.
#[test]
fn a_pattern_without_room_is_written_once() {
    // GUARDS: each later fill wrote the whole definition again and gave it back.
    let mut doc = Document::new(400.0, 100.0);
    let art = squares(&mut doc);
    let tile = Rect::new(0.0, 0.0, 40.0, 40.0);
    doc.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Rows", vec![Arc::new(art)]) });
    for i in 0..5 {
        let fill = Paint::Pattern { pattern: "Rows".into(), xf: Affine::IDENTITY };
        let r = Rect::new(50.0 * f64::from(i), 0.0, 50.0 * f64::from(i) + 40.0, 40.0);
        let filled = Node::path(doc.alloc_id(), shapes::rectangle(r), Appearance::basic(fill, Paint::None, 0.0));
        put(&mut doc, filled);
    }
    assert_eq!(definitions_written(&doc, 15, writer::MAX_COPIED_ANCHORS), (1, true));
    assert_eq!(definitions_written(&doc, crate::import::MAX_EDITING_OBJECTS, writer::MAX_COPIED_ANCHORS), (1, false));
}

/// No region is cut for a copy of a mesh of 256 patches there is no room for: with room for the
/// symbol's own mesh but none of its six copies, the definition's region alone is cut.
#[test]
fn no_region_is_cut_for_a_mesh_without_room() {
    // GUARDS: the region was cut to each copy of the mesh before the room for its patches was checked.
    let mut doc = Document::new(400.0, 100.0);
    let mesh = mesh_node(&mut doc, grid_mesh(Rect::new(0.0, 0.0, 40.0, 30.0), 16, 16, |r, c| Color::rgb(c as f32 / 16.0, 0.2, r as f32 / 16.0)));
    let art = cut_by_a_group(&mut doc, &[Rect::new(5.0, 5.0, 15.0, 15.0), Rect::new(20.0, 5.0, 30.0, 15.0)], mesh);
    add_symbol(&mut doc, "Sheet", art);
    for i in 0..6 {
        let n = isolated(&mut doc, "Sheet", 50.0 * f64::from(i));
        put(&mut doc, n);
    }
    let cut = |objects: usize| {
        writer::REGIONS_CUT.with(|c| c.set(0));
        let out = export_within(&doc, &opts(), objects).unwrap();
        let meshes = String::from_utf8_lossy(&out.program).matches("/Mesh X!").count();
        (writer::REGIONS_CUT.with(std::cell::Cell::get), meshes, out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT))
    };
    assert_eq!(cut(crate::import::MAX_EDITING_OBJECTS), (7, 7, false));
    assert_eq!(cut(200), (1, 1, true));
}

/// A copy of a mesh far from the region it is cut to doesn't show, so without room for its 256
/// patches no art counts as left out, as it does for one that shows.
#[test]
fn a_hidden_mesh_without_room_is_not_left_out() {
    for (region, left_out) in [(Rect::new(300.0, 5.0, 310.0, 15.0), false), (Rect::new(5.0, 5.0, 15.0, 15.0), true)] {
        let mut doc = Document::new(400.0, 100.0);
        let mesh = mesh_node(&mut doc, grid_mesh(Rect::new(0.0, 0.0, 40.0, 30.0), 16, 16, |_, c| Color::gray(c as f32 / 16.0)));
        let art = cut_by_a_group(&mut doc, &[region], mesh);
        add_symbol(&mut doc, "Sheet", art);
        let n = isolated(&mut doc, "Sheet", 0.0);
        put(&mut doc, n);
        let out = export_within(&doc, &opts(), 200).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT), left_out, "{region:?}: {:?}", out.warnings);
    }
}
