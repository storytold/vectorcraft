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

/// How many instances of `symbol` of `count` are placed with room for `limit` anchors of copies.
fn placed_of(doc: &mut Document, symbol: &str, count: usize, limit: usize) -> usize {
    for i in 0..count {
        let n = isolated(doc, symbol, i as f64);
        put(doc, n);
    }
    writer::INSTANCES_PLACED.with(|c| c.set(0));
    let out = with_copied_anchors(limit, || export_ai_editing(doc, &opts()).unwrap());
    assert!(anchors_written(&out).1, "{symbol}: art is left out");
    writer::INSTANCES_PLACED.with(std::cell::Cell::get)
}

/// A copy of an image and a path of 100 anchors without room for the path is left out whole, with the
/// image. Of six copies, those that fit are written with both: with the path beside the image, in an
/// instance beside it or in its opacity mask, in instances with isolation of their own or a live
/// effect, and as inline graphics in type.
#[test]
fn copies_without_room_for_all_their_paths_are_left_out_whole() {
    // GUARDS: the rest of a copy stayed in the data when one of its paths was refused.
    for kind in ["beside", "nested", "masked", "moved by an effect", "inline"] {
        let mut doc = Document::new(400.0, 100.0);
        let mut photo = image_node(&mut doc, ImageBlob::png(rgb_png()), (3, 2), Affine::scale(10.0), None);
        let path = polygon(&mut doc, 100);
        let art = match kind {
            "masked" => {
                photo.extras_mut().mask = Some(Box::new(OpacityMask::new(path, false)));
                photo
            }
            "nested" => {
                add_symbol(&mut doc, "Leaf", path);
                let leaf = isolated(&mut doc, "Leaf", 0.0);
                group(&mut doc, vec![photo, leaf], false)
            }
            _ => group(&mut doc, vec![photo, path], false),
        };
        add_symbol(&mut doc, "Card", art);
        if kind == "inline" {
            let style = vectorcraft_doc::CharStyle { size: 18.0, ..vectorcraft_doc::CharStyle::default() };
            let mut t = vectorcraft_doc::TextObject::point(Point::new(10.0, 70.0), "", style.clone());
            t.runs = vec![vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Card"), style); 6];
            let typed = text_node(&mut doc, t);
            put(&mut doc, typed);
        } else {
            for i in 0..6 {
                let n = if kind == "moved by an effect" {
                    let mut n = instance(&mut doc, "Card", Affine::translate((50.0 * f64::from(i), 0.0)));
                    n.appearance.effects.push(fx("distort.transform", serde_json::json!({"moveH": 10.0})));
                    n
                } else {
                    isolated(&mut doc, "Card", 50.0 * f64::from(i))
                };
                put(&mut doc, n);
            }
        }
        // The images and the anchors of paths on the layers, and whether art was left out.
        let written = |limit: usize| {
            let out = with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap());
            let mut found = vec![];
            paths(&crate::ai_alone(&out.program).unwrap().0.layers, &mut found);
            let images = found.iter().filter(|n| matches!(n.kind, NodeKind::Image(_))).count();
            let (anchors, left_out) = anchors_written(&out);
            (images, anchors.iter().sum::<usize>(), left_out)
        };
        let (images, anchors, left_out) = written(writer::MAX_COPIED_ANCHORS);
        assert_eq!((images, left_out), (6, false), "{kind}");
        // The effect may split a path where it moves it, the same way in each copy.
        let each = if kind == "masked" { 100 } else { anchors / 6 };
        assert!(each >= 100 && (kind == "masked") == (anchors == 0), "{kind}: {anchors} anchors");
        assert_eq!(written(4 * each + each / 2), (4, 4 * anchors / 6, true), "{kind}");
    }
}

/// An image beside a path of 100 anchors, or with an opacity mask of one, doesn't keep the copies past
/// the limit being placed: with room for 450 anchors, 4 of 20 are written, 5 are placed and left out,
/// and the last 11 aren't placed.
#[test]
fn copies_with_an_image_past_the_anchor_limit_are_not_placed() {
    // GUARDS: art that isn't made of paths alone was placed again for each instance past the limit.
    for masked in [false, true] {
        let mut doc = Document::new(400.0, 100.0);
        let mut photo = image_node(&mut doc, ImageBlob::png(rgb_png()), (3, 2), Affine::scale(10.0), None);
        let path = polygon(&mut doc, 100);
        let art = if masked {
            photo.extras_mut().mask = Some(Box::new(OpacityMask::new(path, false)));
            photo
        } else {
            group(&mut doc, vec![path, photo], false)
        };
        add_symbol(&mut doc, "Card", art);
        assert_eq!(placed_of(&mut doc, "Card", 20, 450), 9, "masked: {masked}");
    }
}

/// The part of a copy that a clipping object in it cuts away takes no room, so the copy is written once
/// the room is used up: an image beside a path of 10 anchors cut to a square far from it, on its own and
/// in an instance beside another image.
#[test]
fn copies_whose_paths_are_cut_away_are_written_past_the_anchor_limit() {
    // GUARDS: the path that is cut away was counted, so the image was left out with it.
    let mut doc = Document::new(400.0, 100.0);
    let leaf = polygon(&mut doc, 100);
    add_symbol(&mut doc, "Leaf", leaf);
    let photo = image_node(&mut doc, ImageBlob::png(rgb_png()), (3, 2), Affine::scale(10.0), None);
    let path = polygon(&mut doc, 10);
    let away = cut_by_a_group(&mut doc, &[Rect::new(300.0, 0.0, 310.0, 10.0)], path);
    let mixed = group(&mut doc, vec![photo, away], false);
    add_symbol(&mut doc, "Mixed", mixed);
    let photo = image_node(&mut doc, ImageBlob::png(rgb_png()), (3, 2), Affine::scale(10.0), None);
    let inner = isolated(&mut doc, "Mixed", 50.0);
    let card = group(&mut doc, vec![photo, inner], false);
    add_symbol(&mut doc, "Card", card);
    for symbol in ["Leaf"; 10].into_iter().chain(["Mixed", "Card"]) {
        let n = isolated(&mut doc, symbol, 0.0);
        put(&mut doc, n);
    }
    let out = with_copied_anchors(100, || export_ai_editing(&doc, &opts()).unwrap());
    let mut found = vec![];
    paths(&crate::ai_alone(&out.program).unwrap().0.layers, &mut found);
    assert_eq!(found.iter().filter(|n| matches!(n.kind, NodeKind::Image(_))).count(), 3);
}

/// Copies of art that a clipping object in it cuts away whole aren't placed once as many anchors are
/// made as may be written, and aren't left out: with a limit of 100, a path of 100 anchors cut to a
/// square far from it is placed once for 20 instances. Cut to a square it reaches, it is left out once
/// there is no room for it.
#[test]
fn copies_cut_away_are_placed_a_bounded_number_of_times() {
    // GUARDS: art that is cut away was charged nothing, so it was placed for every instance; once it
    // was bounded, the copies past the bound were reported as left out.
    for (square, left_out) in [(Rect::new(300.0, 0.0, 310.0, 10.0), false), (Rect::new(-5.0, -5.0, 45.0, 45.0), true)] {
        let mut doc = Document::new(400.0, 100.0);
        let path = polygon(&mut doc, 100);
        let art = cut_by_a_group(&mut doc, &[square], path);
        add_symbol(&mut doc, "Cut", art);
        for i in 0..20 {
            let n = isolated(&mut doc, "Cut", f64::from(i));
            put(&mut doc, n);
        }
        writer::INSTANCES_PLACED.with(|c| c.set(0));
        let out = with_copied_anchors(100, || export_ai_editing(&doc, &opts()).unwrap());
        assert_eq!(anchors_written(&out).1, left_out, "{square:?}");
        if !left_out {
            assert_eq!(writer::INSTANCES_PLACED.with(std::cell::Cell::get), 1);
        }
    }
}

/// The opacity mask of an instance with a live effect is the document's own: with no room left for
/// anchors of copies it is still written, whether the symbol's art is an image, which has none, or a
/// path, which is left out.
#[test]
fn an_instance_keeps_its_own_opacity_mask_past_the_anchor_limit() {
    // GUARDS: the mask of an instance that baking replaced by its art counted as part of the copy.
    for symbol in ["Photo", "Leaf"] {
        let mut doc = Document::new(400.0, 100.0);
        let leaf = polygon(&mut doc, 100);
        add_symbol(&mut doc, "Leaf", leaf);
        let photo = image_node(&mut doc, ImageBlob::png(rgb_png()), (3, 2), Affine::scale(10.0), None);
        add_symbol(&mut doc, "Photo", photo);
        // This copy takes all the room.
        let first = isolated(&mut doc, "Leaf", 0.0);
        put(&mut doc, first);
        let mut masked = instance(&mut doc, symbol, Affine::translate((50.0, 0.0)));
        masked.appearance.effects.push(fx("distort.transform", serde_json::json!({"moveH": 10.0})));
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(polygon(&mut doc, 10), false)));
        put(&mut doc, masked);
        for limit in [writer::MAX_COPIED_ANCHORS, 100] {
            let out = with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap());
            let masks = String::from_utf8_lossy(&out.program).matches("(AI9_Mask)").count();
            assert_eq!(masks, 1, "{symbol}, room for {limit}");
            if symbol == "Leaf" {
                assert_eq!(anchors_written(&out).1, limit == 100, "room for {limit}");
            }
        }
    }
}

/// The definitions that the art of a clipping object's opacity mask writes stay in the data when the
/// mask is left out, and still count: with room for 100 objects, no more than 4 of 10 symbols of 20
/// squares in a group are defined.
#[test]
fn definitions_first_used_in_a_mask_left_out_count_as_objects() {
    // GUARDS: the objects of those definitions were given back with the path that held the mask.
    let mut doc = Document::new(400.0, 100.0);
    let big = polygon(&mut doc, 50);
    add_symbol(&mut doc, "Big", big);
    for i in 0..10 {
        let name = format!("Badge {i}");
        let art = squares(&mut doc);
        add_symbol(&mut doc, &name, art);
        // The mask's second member doesn't fit, so the whole mask is left out.
        let members = vec![instance(&mut doc, &name, Affine::IDENTITY), isolated(&mut doc, "Big", 0.0)];
        let mask = group(&mut doc, members, false);
        let members = vec![square(&mut doc, Rect::new(0.0, 0.0, 5.0, 5.0), Color::BLACK)];
        let mut clipper = group(&mut doc, members, false);
        clipper.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, false)));
        let photo = image_node(&mut doc, ImageBlob::png(rgb_png()), (3, 2), Affine::scale(10.0), None);
        let cut = group(&mut doc, vec![clipper, photo], true);
        put(&mut doc, cut);
    }
    let written = |objects: usize| {
        let out = with_copied_anchors(10, || export_within(&doc, &opts(), objects).unwrap());
        let badges = String::from_utf8_lossy(&out.program).replace("\r\n", "\n").matches("%AI14_BeginSymbol\n(Badge").count();
        (badges, crate::import::objects_read(&out.program).unwrap())
    };
    assert_eq!(written(crate::import::MAX_EDITING_OBJECTS).0, 10);
    let (badges, objects) = written(100);
    assert!((1..=4).contains(&badges) && objects <= 100, "{badges} symbols, {objects} objects");
}

/// The pieces of a brush's art that are made and left out are bounded for all strokes together: with
/// room for one anchor, no more than 5 are made for three strokes.
#[test]
fn pieces_of_brushes_without_room_are_not_made() {
    // GUARDS: each stroke made as many pieces as there was room for objects.
    let mut doc = Document::new(400.0, 100.0);
    for y in [20.0, 50.0, 80.0] {
        let line = shapes::line((20.0, y).into(), (180.0, y).into());
        let mut line = Node::path(doc.alloc_id(), line, Appearance::basic(Paint::None, solid(Color::BLACK), 1.0));
        line.appearance.stroke_mut().unwrap().brush = Some("Dots".into());
        put(&mut doc, line);
    }
    let made = |limit: usize| {
        writer::PIECES_MADE.with(|c| c.set(0));
        let out = with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap());
        (writer::PIECES_MADE.with(std::cell::Cell::get), anchors_written(&out).1)
    };
    let (whole, left_out) = made(writer::MAX_COPIED_ANCHORS);
    assert!(whole > 30 && !left_out, "{whole} pieces");
    let (cut, left_out) = made(1);
    assert!((1..=5).contains(&cut) && left_out, "{cut} pieces");
}

/// Id 0, which the pieces of brushes have, isn't taken for a symbol instance's.
#[test]
fn id_0_is_no_symbol_instance() {
    let mut doc = Document::new(100.0, 100.0);
    let n = instance(&mut doc, "Leaf", Affine::IDENTITY);
    let id = n.id;
    let zero = Node::new(vectorcraft_doc::NodeId(0), n.kind.clone());
    put(&mut doc, n);
    doc.patterns.push(vectorcraft_doc::PatternDef::new("Leaves", vec![Arc::new(zero)]));
    let ids = writer::instance_ids(&doc);
    assert!(ids.contains(&id) && !ids.contains(&vectorcraft_doc::NodeId(0)));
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
    doc.patterns.push(vectorcraft_doc::PatternDef {
        tile: Rect::new(0.0, 0.0, 40.0, 40.0),
        tile_type: vectorcraft_doc::TileType::BrickByRow { offset: 0.5 },
        ..vectorcraft_doc::PatternDef::new("Bricks", vec![Arc::new(dot)])
    });
    let fill = Paint::Pattern { pattern: "Bricks".into(), xf: Affine::IDENTITY };
    let filled = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 320.0, 320.0)), Appearance::basic(fill, Paint::None, 0.0));
    put(&mut doc, filled);
    let written = |limit: usize| anchors_written(&with_copied_anchors(limit, || as_tiles(|| export_ai_editing(&doc, &opts()).unwrap())));
    let (whole, warned) = written(writer::MAX_COPIED_ANCHORS);
    let whole: usize = whole.iter().sum();
    assert!(whole > 1000 && !warned, "{whole} anchors, left out: {warned}");
    let (cut, warned) = written(200);
    let cut: usize = cut.iter().sum();
    assert!((50..=200).contains(&cut) && warned, "{cut} anchors, left out: {warned}");
}

/// One repeat of a pattern that holds several copies of its art counts their anchors, and the tile of a
/// grid counts none: with room for 100 anchors, rows of bricks of a path of 50 aren't defined, with
/// empty groups beside the path too.
#[test]
fn one_repeat_of_a_pattern_counts_the_copies_in_it() {
    // GUARDS: the copies in one repeat had no limit on their anchors, or none while they were fewer
    // than the objects of the art.
    let bricks = vectorcraft_doc::TileType::BrickByRow { offset: 0.5 };
    for (tile_type, empty, left_out) in [(vectorcraft_doc::TileType::Grid, 0, false), (bricks, 0, true), (bricks, 20, true)] {
        let mut doc = Document::new(400.0, 400.0);
        let mut art = vec![Arc::new(polygon(&mut doc, 50))];
        art.extend((0..empty).map(|_| Arc::new(group(&mut doc, vec![], false))));
        doc.patterns.push(vectorcraft_doc::PatternDef {
            tile: Rect::new(0.0, 0.0, 40.0, 40.0),
            tile_type,
            ..vectorcraft_doc::PatternDef::new("Rows", art)
        });
        let fill = Paint::Pattern { pattern: "Rows".into(), xf: Affine::IDENTITY };
        let filled = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 320.0, 320.0)), Appearance::basic(fill, Paint::None, 0.0));
        put(&mut doc, filled);
        let written = |limit: usize| {
            let out = with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap());
            let defined = String::from_utf8_lossy(&out.program).contains("%AI3_BeginPattern: (Rows)");
            (defined, out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT))
        };
        assert_eq!(written(writer::MAX_COPIED_ANCHORS), (true, false), "{tile_type:?}");
        assert_eq!(written(100), (!left_out, left_out), "{tile_type:?}");
    }
}

/// The small members of a pattern's tiles go on being written, for as long as there is room for them,
/// when a member of 40 squares in one path has no room: the dots take up most of the room.
#[test]
fn small_members_of_tiles_are_written_when_a_large_one_can_not_be() {
    // GUARDS: a fill that ends at the first member without room leaves out the dots after it.
    let mut doc = Document::new(400.0, 400.0);
    let square_at = |i: usize| shapes::rectangle(Rect::new(i as f64, 0.0, i as f64 + 0.5, 1.0)).subpaths;
    let row = PathData::new((0..40).flat_map(square_at).collect());
    let row = Node::path(doc.alloc_id(), row, Appearance::basic(solid(Color::BLACK), Paint::None, 0.0));
    let dot = square(&mut doc, Rect::new(15.0, 15.0, 25.0, 25.0), Color::BLACK);
    doc.patterns.push(vectorcraft_doc::PatternDef {
        tile: Rect::new(0.0, 0.0, 40.0, 40.0),
        tile_type: vectorcraft_doc::TileType::BrickByRow { offset: 0.5 },
        ..vectorcraft_doc::PatternDef::new("Mixed", vec![Arc::new(row), Arc::new(dot)])
    });
    let fill = Paint::Pattern { pattern: "Mixed".into(), xf: Affine::IDENTITY };
    let filled = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 320.0, 320.0)), Appearance::basic(fill, Paint::None, 0.0));
    put(&mut doc, filled);
    let objects = 12;
    let (written, left_out) = anchors_written(&as_tiles(|| export_within(&doc, &opts(), objects).unwrap()));
    assert!(written.len() > objects / 2 && left_out, "{written:?}, left out: {left_out}");
}

/// The tiles of a pattern that a slanted shape cuts away whole take no room and leave no other tile
/// out: the band crosses few of the tiles in its box, which hold many times the anchors that fit.
#[test]
fn tiles_a_shape_cuts_away_leave_no_others_out() {
    // GUARDS: tiles cut away whole counted as made, so the later ones that show were left out.
    let mut doc = Document::new(400.0, 400.0);
    let dot = polygon(&mut doc, 50);
    doc.patterns.push(vectorcraft_doc::PatternDef {
        tile: Rect::new(0.0, 0.0, 40.0, 40.0),
        tile_type: vectorcraft_doc::TileType::BrickByRow { offset: 0.5 },
        ..vectorcraft_doc::PatternDef::new("Bricks", vec![Arc::new(dot)])
    });
    let fill = Paint::Pattern { pattern: "Bricks".into(), xf: Affine::IDENTITY };
    let points = [(0.0, 0.0), (200.0, 0.0), (2400.0, 2200.0), (2400.0, 2400.0), (2200.0, 2400.0), (0.0, 200.0)].map(Point::from);
    let band = PathData::single(SubPath::polyline(&points, true));
    let band = Node::path(doc.alloc_id(), band, Appearance::basic(fill, Paint::None, 0.0));
    put(&mut doc, band);
    let written = |limit: usize| anchors_written(&with_copied_anchors(limit, || as_tiles(|| export_ai_editing(&doc, &opts()).unwrap())));
    let (whole, _) = written(writer::MAX_COPIED_ANCHORS);
    let limit = whole.iter().sum::<usize>() + 2000;
    assert_eq!(written(limit), (whole, false));
}

/// Symbol instances that a clipping object cuts away whole aren't placed once as many anchors are
/// made as may be written, and leave no other out: of 20 far from the square and one in it, two and
/// that one are.
#[test]
fn instances_cut_away_leave_no_others_out() {
    // GUARDS: copies cut away whole counted as made, so the last one was left out.
    let mut doc = Document::new(400.0, 100.0);
    let leaf = polygon(&mut doc, 100);
    add_symbol(&mut doc, "Leaf", leaf);
    let mut members: Vec<Node> = (0..20).map(|i| isolated(&mut doc, "Leaf", 100.0 + f64::from(i))).collect();
    members.push(isolated(&mut doc, "Leaf", 0.0));
    let members = group(&mut doc, members, false);
    let cut = cut_by_a_group(&mut doc, &[Rect::new(-5.0, -5.0, 45.0, 45.0)], members);
    put(&mut doc, cut);
    writer::INSTANCES_PLACED.with(|c| c.set(0));
    let (anchors, left_out) = anchors_written(&with_copied_anchors(150, || export_ai_editing(&doc, &opts()).unwrap()));
    assert!(anchors.iter().sum::<usize>() >= 100 && !left_out, "{anchors:?}, left out: {left_out}");
    assert_eq!(writer::INSTANCES_PLACED.with(std::cell::Cell::get), 3);
}

/// Brushed strokes that a clipping object cuts away whole don't use up the pieces that may be made: a
/// stroke in plain view after 40 of them is written, and nothing is left out.
#[test]
fn brushed_strokes_cut_away_leave_no_others_out() {
    // GUARDS: the pieces of strokes cut away whole counted as made, so the last stroke was left out.
    let mut doc = Document::new(400.0, 100.0);
    let mut dots = |x: f64, y: f64| {
        let line = shapes::line((x, y).into(), (x + 150.0, y).into());
        let mut line = Node::path(doc.alloc_id(), line, Appearance::basic(Paint::None, solid(Color::BLACK), 1.0));
        line.appearance.stroke_mut().unwrap().brush = Some("Dots".into());
        line
    };
    let away: Vec<Node> = (0..40).map(|i| dots(200.0, 10.0 + f64::from(i))).collect();
    let shown = dots(20.0, 80.0);
    let away = group(&mut doc, away, false);
    let cut = cut_by_a_group(&mut doc, &[Rect::new(0.0, 0.0, 40.0, 40.0)], away);
    put(&mut doc, cut);
    put(&mut doc, shown);
    let written = |limit: usize| anchors_written(&with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap()));
    let whole = written(writer::MAX_COPIED_ANCHORS);
    let limit = 2 * whole.0.iter().sum::<usize>();
    assert!(limit > 100 && !whole.1, "{whole:?}");
    assert_eq!(written(limit), whole);
}

/// A document with `strokes` lines 160 long, each with a scatter brush of an image 9 wide.
fn image_brushed(strokes: usize) -> Document {
    let mut doc = Document::new(400.0, 100.0);
    let art = image_node(&mut doc, ImageBlob::png(rgb_png()), (3, 2), Affine::scale(3.0), None);
    let scatter = vectorcraft_brush::Scatter {
        art,
        size: (100.0, 100.0),
        spacing: (100.0, 100.0),
        scatter: (0.0, 0.0),
        rotation: (0.0, 0.0),
        colorization: vectorcraft_brush::Colorization::None,
        ..Default::default()
    };
    vectorcraft_brush::store(&mut doc, &[vectorcraft_brush::Brush { name: "Photos".into(), kind: vectorcraft_brush::BrushKind::Scatter(scatter) }]);
    for i in 0..strokes {
        let y = 10.0 + 10.0 * i as f64;
        let line = shapes::line((20.0, y).into(), (180.0, y).into());
        let mut line = Node::path(doc.alloc_id(), line, Appearance::basic(Paint::None, solid(Color::BLACK), 1.0));
        line.appearance.stroke_mut().unwrap().brush = Some("Photos".into());
        put(&mut doc, line);
    }
    doc
}

/// The pieces of a brush made of an image hold no anchors, so they are all made without room for any.
#[test]
fn pieces_of_an_image_brush_need_no_room_for_anchors() {
    // GUARDS: the room for anchors held an image brush to one piece.
    let doc = image_brushed(1);
    let made = |limit: usize| {
        writer::PIECES_MADE.with(|c| c.set(0));
        with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap());
        writer::PIECES_MADE.with(std::cell::Cell::get)
    };
    let whole = made(writer::MAX_COPIED_ANCHORS);
    assert!(whole > 1, "{whole} pieces");
    assert_eq!(made(0), whole);
}

/// The pieces of a brush made of an image stop at the object limit for all strokes together: with room
/// for 4 objects, the first of five strokes makes no more than 5 pieces, and the others none. The
/// strokes are on a large canvas, where each is written as its pieces alone.
#[test]
fn pieces_of_an_image_brush_stop_at_the_object_limit() {
    // GUARDS: the room for anchors let every stroke make all its pieces when no object fit any more.
    let doc = on_large_canvas(image_brushed(5));
    let made = |objects: usize| {
        writer::PIECES_MADE.with(|c| c.set(0));
        let out = export_within(&doc, &opts(), objects).unwrap();
        (writer::PIECES_MADE.with(std::cell::Cell::get), out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT))
    };
    let (whole, left_out) = made(crate::import::MAX_EDITING_OBJECTS);
    assert!(whole > 30 && !left_out, "{whole} pieces, left out: {left_out}");
    let (cut, left_out) = made(4);
    assert!((1..=5).contains(&cut) && left_out, "{cut} pieces, left out: {left_out}");
}

/// The tiles of a pattern made of an image, which holds no anchors, stop at the object limit too: no
/// more are made than objects fit, whether the last ones fill the room or leave some that is too small.
#[test]
fn tiles_of_an_image_stop_at_the_object_limit() {
    // GUARDS: every tile left was made and left out once the objects ran out partway through a fill.
    let mut doc = Document::new(400.0, 400.0);
    let photo = image_node(&mut doc, ImageBlob::png(rgb_png()), (3, 2), Affine::scale(10.0), None);
    doc.patterns.push(vectorcraft_doc::PatternDef {
        tile: Rect::new(0.0, 0.0, 40.0, 40.0),
        tile_type: vectorcraft_doc::TileType::BrickByRow { offset: 0.5 },
        ..vectorcraft_doc::PatternDef::new("Photos", vec![Arc::new(photo)])
    });
    let fill = Paint::Pattern { pattern: "Photos".into(), xf: Affine::IDENTITY };
    let filled = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 320.0, 320.0)), Appearance::basic(fill, Paint::None, 0.0));
    put(&mut doc, filled);
    let made = |objects: usize| {
        writer::TILES_MADE.with(|c| c.set(0));
        let out = as_tiles(|| export_within(&doc, &opts(), objects).unwrap());
        (writer::TILES_MADE.with(std::cell::Cell::get), out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT))
    };
    let (whole, left_out) = made(crate::import::MAX_EDITING_OBJECTS);
    assert!(whole >= 64 && !left_out, "{whole} tiles, left out: {left_out}");
    for objects in 10..=12 {
        let (cut, left_out) = made(objects);
        assert!((1..=objects).contains(&cut) && left_out, "room for {objects}: {cut} tiles, left out: {left_out}");
    }
}

/// The fill and the stroke of one path too large to fit count as one path left out, so a small copy
/// after it is still written.
#[test]
fn a_fill_and_stroke_that_can_not_fit_leave_the_room_to_others() {
    // GUARDS: the two counted as twice the limit, after which no copy was written.
    let mut doc = Document::new(400.0, 100.0);
    let mut huge = polygon(&mut doc, 150);
    huge.appearance = Appearance::basic(solid(Color::BLACK), solid(Color::BLACK), 1.0).into();
    let art = cut_by_a_group(&mut doc, &[Rect::new(-5.0, -5.0, 45.0, 45.0)], huge);
    add_symbol(&mut doc, "Huge", art);
    let dot = polygon(&mut doc, 10);
    add_symbol(&mut doc, "Dot", dot);
    for (symbol, at) in [("Huge", 0.0), ("Dot", 100.0)] {
        let n = isolated(&mut doc, symbol, at);
        put(&mut doc, n);
    }
    let (anchors, left_out) = anchors_written(&with_copied_anchors(100, || export_ai_editing(&doc, &opts()).unwrap()));
    assert!(anchors.contains(&10) && left_out, "{anchors:?}, left out: {left_out}");
}

/// A symbol that doesn't fit with the art of another in it is defined once that other is, since it
/// then takes little room.
#[test]
fn a_symbol_is_written_again_once_one_it_uses_is_defined() {
    // GUARDS: only the room at the first try counted, so the outer symbol was never defined.
    let mut doc = Document::new(400.0, 100.0);
    let parts = (0..3).map(|_| squares(&mut doc)).collect();
    let part = group(&mut doc, parts, false);
    add_symbol(&mut doc, "Part", part);
    let part = instance(&mut doc, "Part", Affine::IDENTITY);
    let whole = group(&mut doc, vec![part], false);
    add_symbol(&mut doc, "Whole", whole);
    // The mask holds 40 objects before the outer symbol, which it has no room for.
    let members = vec![squares(&mut doc), squares(&mut doc), instance(&mut doc, "Whole", Affine::IDENTITY)];
    let mask = group(&mut doc, members, false);
    let mut masked = square(&mut doc, Rect::new(0.0, 0.0, 40.0, 40.0), Color::BLACK);
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, false)));
    put(&mut doc, masked);
    for symbol in ["Part", "Whole"] {
        let n = instance(&mut doc, symbol, Affine::translate((50.0, 0.0)));
        put(&mut doc, n);
    }
    let mut both = 0;
    for objects in (40..200).step_by(2) {
        let out = export_within(&doc, &opts(), objects).unwrap();
        let defined = |name: &str| String::from_utf8_lossy(&out.program).replace("\r\n", "\n").contains(&format!("%AI14_BeginSymbol\n({name}"));
        let room = objects - crate::import::objects_read(&out.program).unwrap();
        if defined("Part") && room >= 10 {
            assert!(defined("Whole"), "with room for {objects} objects, {room} left");
            both += 1;
        }
    }
    assert!(both > 0);
}

/// A symbol that doesn't fit because the one in it was nested too deep to be defined is defined once it
/// is asked for with fewer symbols around it.
#[test]
fn a_symbol_is_written_again_once_one_it_uses_is_less_deep() {
    // GUARDS: the room at the first try alone counted, so `Outer` was never defined.
    let mut doc = Document::new(400.0, 100.0);
    // Each of seven symbols holds the next, and the last one `Outer`, so `Inner` is the ninth.
    for i in 0..7 {
        let next = if i == 6 { "Outer".to_string() } else { format!("Wrap {}", i + 1) };
        let next = instance(&mut doc, &next, Affine::IDENTITY);
        let art = group(&mut doc, vec![next], false);
        add_symbol(&mut doc, &format!("Wrap {i}"), art);
    }
    let mut parts: Vec<Node> = (0..3).map(|_| squares(&mut doc)).collect();
    parts.extend([0.0, 50.0].map(|x| instance(&mut doc, "Inner", Affine::translate((x, 0.0)))));
    let outer = group(&mut doc, parts, false);
    add_symbol(&mut doc, "Outer", outer);
    let parts = (0..2).map(|_| squares(&mut doc)).collect();
    let inner = group(&mut doc, parts, false);
    add_symbol(&mut doc, "Inner", inner);
    // `Inner` holds 43 objects, and `Outer` 66 with two instances of it, or about 150 with its art twice.
    for objects in [120, 130, 140] {
        let out = export_within(&doc, &opts(), objects).unwrap();
        let defined = |name: &str| String::from_utf8_lossy(&out.program).replace("\r\n", "\n").contains(&format!("%AI14_BeginSymbol\n({name}"));
        assert!(defined("Inner") && defined("Outer"), "with room for {objects} objects");
    }
}

/// A gradient mesh holds no anchors that count, so a copy of one is written when the copies of a path
/// have taken all the room for anchors.
#[test]
fn a_copy_of_a_mesh_is_written_without_room_for_anchors() {
    // GUARDS: the points of a mesh counted against the room for anchors.
    let mut doc = Document::new(400.0, 100.0);
    let leaf = polygon(&mut doc, 100);
    add_symbol(&mut doc, "Leaf", leaf);
    let mesh = mesh_node(&mut doc, grid_mesh(Rect::new(0.0, 0.0, 40.0, 30.0), 4, 4, |r, c| Color::rgb(c as f32 / 4.0, 0.2, r as f32 / 4.0)));
    add_symbol(&mut doc, "Sheet", mesh);
    for (symbol, at) in [("Leaf", 0.0), ("Sheet", 50.0)] {
        let n = isolated(&mut doc, symbol, at);
        put(&mut doc, n);
    }
    writer::INSTANCES_PLACED.with(|c| c.set(0));
    let out = with_copied_anchors(100, || export_ai_editing(&doc, &opts()).unwrap());
    assert!(!anchors_written(&out).1);
    assert_eq!(writer::INSTANCES_PLACED.with(std::cell::Cell::get), 2);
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

/// A copy of a symbol's art whose opacity mask is a group with a Pathfinder effect and a shadow, which
/// writes the group's pieces twice, has room for the anchors of the pieces once: it is written with the
/// pieces and without the shadow. With room for one anchor less, the copy is left out whole.
#[test]
fn a_copy_without_room_for_a_masks_pieces_twice_keeps_them_once() {
    // GUARDS: the anchors left out of the first try left the whole copy out.
    let make = |shadow: bool| {
        let mut doc = Document::new(400.0, 100.0);
        let mut effects = vec![fx("pathfinder.trim", serde_json::json!({}))];
        effects.extend(shadow.then(drop_shadow));
        let mask = stroked_with(&mut doc, true, effects);
        let art = masked_square(&mut doc, mask);
        add_symbol(&mut doc, "Leaf", art);
        let n = isolated(&mut doc, "Leaf", 0.0);
        put(&mut doc, n);
        doc
    };
    let (plain, shadowed) = (make(false), make(true));
    // The pieces of the copy's mask, whether its shadow is live, and whether art was left out.
    let written = |doc: &Document, limit: usize| {
        let out = with_copied_anchors(limit, || export_ai_editing(doc, &opts()).unwrap());
        let mask = mask_art_in(&crate::ai_alone(&out.program).unwrap().0.layers[0]);
        let mask = mask.map(|m| (m.children().map_or(0, Vec::len), !m.appearance.effects.is_empty()));
        (mask, out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT))
    };
    let (Some((pieces, true)), false) = written(&shadowed, writer::MAX_COPIED_ANCHORS) else { panic!("the shadow is live in a copy") };
    assert!(pieces > 1, "{pieces} pieces");
    let once = (1..100).find(|&limit| !written(&plain, limit).1).expect("room for the plain copy");
    assert_eq!(written(&plain, once), (Some((pieces, false)), false));
    assert_eq!(written(&shadowed, once), (Some((pieces, false)), true));
    assert_eq!(written(&shadowed, once - 1), (None, true));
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

/// The anchors on the layers of `doc` written with room for `limit` anchors of copies and read back,
/// opacity masks included, and whether art was left out.
fn drawn_within(doc: &Document, limit: usize) -> (usize, bool) {
    let out = with_copied_anchors(limit, || export_ai_editing(doc, &opts()).unwrap());
    let (none, back) = (HashSet::new(), crate::ai_alone(&out.program).unwrap().0);
    let drawn = back.layers.iter().map(|l| vectorcraft_doc::live::drawn_anchors(l, &none)).sum();
    (drawn, out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT))
}

/// `n` with a Transform effect that makes three copies of it.
fn copied(mut n: Node) -> Node {
    n.appearance.effects.push(fx("distort.transform", serde_json::json!({"moveH": 50.0, "copies": 3})));
    n
}

/// A Repeater of `art` within `boundary`, whose Transform effect moves the copies.
fn distorted_repeater(doc: &mut Document, art: Node, boundary: Node) -> Node {
    let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(art)], Arc::new(boundary));
    let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    (grid.distorted, grid.clipped) = (true, false);
    let effects = vec![fx("distort.transform", serde_json::json!({"moveH": 20.0}))];
    grid.boundary_distortion = Some(Box::new(vectorcraft_doc::repeater::BoundaryDistortion { outline: None, effects }));
    Node::new(doc.alloc_id(), NodeKind::Repeat(spec))
}

/// Art that holds a path of `anchors` anchors, or two, and copies of them, by `kind`.
fn copying(doc: &mut Document, kind: &str, anchors: usize) -> Node {
    let mut art = polygon(doc, anchors);
    let repeat = |doc: &mut Document, art: Node| {
        Node::new(doc.alloc_id(), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(art)], 8.0, 12.0)))
    };
    match kind {
        "path" => copied(art),
        "gradient" => {
            art.appearance.set_fill(gradient_paint(sunset(), None, None));
            copied(art)
        }
        "group" => {
            let group = group(doc, vec![art], false);
            copied(group)
        }
        "repeat" => repeat(doc, art),
        "repeater" => {
            let boundary = square(doc, Rect::new(0.0, 0.0, 200.0, 200.0), Color::BLACK);
            distorted_repeater(doc, art, boundary)
        }
        "blend" => {
            let mut last = polygon(doc, anchors);
            last.transform(Affine::translate((200.0, 0.0)), true);
            let ease = BlendEase { kind: BlendEaseType::InOut, ramp: 0.5 };
            blend_of(doc, vec![Arc::new(art), Arc::new(last)], BlendSpec { spacing: BlendSpacing::Steps(3), ease, ..Default::default() })
        }
        "mask" => {
            let mut masked = square(doc, Rect::new(0.0, 0.0, 200.0, 40.0), Color::BLACK);
            masked.extras_mut().mask = Some(Box::new(OpacityMask::new(copied(art), true)));
            masked
        }
        "styled mask" => {
            let mut masked = copying(doc, "mask", anchors);
            masked.appearance.effects = vec![drop_shadow()];
            masked
        }
        "nested" => {
            let repeat = repeat(doc, art);
            let group = group(doc, vec![repeat], false);
            copied(group)
        }
        _ => panic!("{kind}"),
    }
}

/// The copies that Transform effects, repeats and blends make count toward the limit on the anchors
/// of copies, once each: they are all written when the limit is just what they hold, and with room
/// for one anchor less the object is written without them, with the warning. The document's own art
/// needs no room. The same goes for a large canvas, whose art is scaled, and beside a template
/// sublayer, for which the document is baked twice.
#[test]
fn copies_made_by_effects_repeats_and_blends_stay_within_the_anchor_limit() {
    // GUARDS: these copies written as the document's own art, however many anchors they held.
    for (width, template) in [(400.0, false), (400.0, true), (20000.0, false)] {
        for kind in ["path", "gradient", "group", "repeat", "repeater", "blend", "mask", "styled mask", "nested"] {
            let case = format!("{kind}, {width} wide, template {template}");
            let mut doc = Document::new(width, 300.0);
            let own = polygon(&mut doc, 1000);
            put(&mut doc, own);
            let art = copying(&mut doc, kind, 100);
            put(&mut doc, art);
            if template {
                let traced = copying(&mut doc, "path", 4);
                let mut notes = Node::layer(doc.alloc_id(), "Notes", LayerColor::Preset(1));
                if let NodeKind::Layer { children, template, .. } = &mut notes.kind {
                    *template = true;
                    children.push(Arc::new(traced));
                }
                put(&mut doc, notes);
            }
            let (whole, left_out) = drawn_within(&doc, writer::MAX_COPIED_ANCHORS);
            assert!(!left_out, "{case}");
            let (plain, left_out) = drawn_within(&doc, 0);
            assert!(left_out && plain >= 1100, "{case}: {plain} anchors without copies");
            assert!(whole >= plain + 300, "{case}: {whole} anchors, {plain} without copies");
            let copies = whole - plain;
            assert_eq!(drawn_within(&doc, copies), (whole, false), "{case}: room for {copies}");
            let (less, left_out) = drawn_within(&doc, copies - 1);
            assert!(left_out && less < whole, "{case}: {less} of {whole} anchors");
        }
    }
}

/// A repeat, or a Repeater with distorted copies, of point type in an envelope or of a gradient mesh,
/// which hold no anchors before they are drawn, by `kind`.
fn repeat_of_live_art(doc: &mut Document, kind: &str) -> Node {
    let art = if kind.contains("mesh") {
        let colors = |r: usize, c: usize| Color::rgb(0.5 * c as f32, 0.2, 0.5 * r as f32);
        mesh_node(doc, grid_mesh(Rect::new(0.0, 0.0, 40.0, 30.0), 1, 1, colors))
    } else {
        let type_on = text_node(doc, vectorcraft_doc::TextObject::point(Point::new(5.0, 30.0), "Hill", style(24.0, Color::BLACK)));
        let bent = live_envelope_kinds().into_iter().find(|(name, _)| *name == "arc").map(|(_, kind)| kind).unwrap();
        let envelope = NodeKind::Envelope {
            content: vec![Arc::new(type_on)],
            kind: Box::new(bent),
            fidelity: 50.0,
            editing: false,
            options: vectorcraft_doc::live::EnvelopeOptions::NEW,
            frame: Box::default(),
        };
        Node::new(doc.alloc_id(), envelope)
    };
    if kind.starts_with("repeater") {
        let boundary = square(doc, Rect::new(0.0, 0.0, 200.0, 200.0), Color::BLACK);
        distorted_repeater(doc, art, boundary)
    } else {
        Node::new(doc.alloc_id(), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(art)], 8.0, 12.0)))
    }
}

/// Copies of art that is made of paths only once it is drawn count by those paths: when they don't
/// fit, the object is written without them, with the warning.
#[test]
fn copies_of_warped_type_and_meshes_stay_within_the_anchor_limit() {
    // GUARDS: this art measured before it was drawn, when it holds no anchors, so its copies were
    // written as the document's own art however many anchors they held.
    for kind in ["repeat of type", "repeat of a mesh", "repeater of type"] {
        let mut doc = Document::new(400.0, 300.0);
        let repeat = repeat_of_live_art(&mut doc, kind);
        put(&mut doc, repeat);
        let (whole, left_out) = drawn_within(&doc, writer::MAX_COPIED_ANCHORS);
        assert!(!left_out, "{kind}");
        let (plain, left_out) = drawn_within(&doc, 0);
        assert!(left_out && plain > 0 && whole > 2 * plain, "{kind}: {whole} anchors, {plain} without copies");
        assert_eq!(drawn_within(&doc, 2 * whole), (whole, false), "{kind}");
        assert_eq!(drawn_within(&doc, (whole - plain) / 2), (plain, true), "{kind}");
    }
}

/// The copies of type that stays type take no room: a repeat of it is written whole without any.
#[test]
fn copies_of_type_that_stays_type_need_no_room() {
    let mut doc = Document::new(400.0, 300.0);
    let label = text_node(&mut doc, vectorcraft_doc::TextObject::point(Point::new(5.0, 30.0), "Hill", style(24.0, Color::BLACK)));
    let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(label)], 8.0, 12.0)));
    put(&mut doc, repeat);
    let written = |limit: usize| {
        let out = with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap());
        let mut labels = 0;
        crate::ai_alone(&out.program).unwrap().0.walk(|n| labels += usize::from(matches!(n.kind, NodeKind::Text(_))));
        (labels, out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT))
    };
    assert_eq!(written(writer::MAX_COPIED_ANCHORS), (9, false));
    assert_eq!(written(0), (9, false));
}

/// Copies that don't fit leave the room to those of the objects after them.
#[test]
fn copies_of_one_object_that_can_not_fit_leave_the_room_to_others() {
    for kind in ["path", "repeat", "blend"] {
        let doc_of = |anchors: &[usize]| {
            let mut doc = Document::new(400.0, 300.0);
            for &anchors in anchors {
                let art = copying(&mut doc, kind, anchors);
                put(&mut doc, art);
            }
            doc
        };
        let (large, small) = (doc_of(&[500]), doc_of(&[100]));
        let whole = drawn_within(&small, writer::MAX_COPIED_ANCHORS).0;
        let room = whole - drawn_within(&small, 0).0;
        let plain = drawn_within(&large, 0).0;
        assert_eq!(drawn_within(&doc_of(&[500, 100]), room), (plain + whole, true), "{kind}");
        assert_eq!(drawn_within(&doc_of(&[100, 100]), 2 * room), (2 * whole, false), "{kind}");
        assert!(drawn_within(&doc_of(&[100, 100]), 2 * room - 1).1, "{kind}");
    }
}

/// The copies of an object that fit stay when so many after them don't that no more are tried, and
/// when the document is baked again for its template sublayers.
#[test]
fn copies_that_fit_stay_when_the_document_is_baked_again() {
    // GUARDS: the second bake left out the copies that the first had kept, once enough others had
    // been left out.
    let drawn = |template: bool| {
        let mut doc = Document::new(400.0, 300.0);
        for anchors in [100, 500, 500, 500] {
            let art = copying(&mut doc, "path", anchors);
            put(&mut doc, art);
        }
        if template {
            let traced = square(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
            let mut notes = Node::layer(doc.alloc_id(), "Notes", LayerColor::Preset(1));
            if let NodeKind::Layer { children, template, .. } = &mut notes.kind {
                *template = true;
                children.push(Arc::new(traced));
            }
            put(&mut doc, notes);
        }
        // Room for the copies of the first, and not for those of another.
        drawn_within(&doc, 1000)
    };
    let (once, left_out) = drawn(false);
    assert!(once >= 1900 && left_out, "{once} anchors");
    let (again, left_out) = drawn(true);
    assert!(again >= once && left_out, "{again} anchors, {once} without the template");
}

/// The copies that a layer's effect makes don't need room for those of its template sublayer, which
/// aren't written: they are written when they fit alone. The art of the template sublayer is then
/// where it is without copies, not moved with the farthest copy, so the warning stays.
#[test]
fn copies_of_a_layer_need_no_room_for_its_template_sublayer() {
    // GUARDS: copies that didn't fit with those of the template sublayer were left out for good, and
    // so were those of layers past the ones whose copies were tried in the first bake.
    let doc_of = |layers: usize| {
        let mut doc = Document::new(100.0, 80.0);
        let look = serde_json::json!({"moveH": 5, "copies": 2});
        doc.layers = (0..layers).map(|_| Arc::new(dressed(&mut doc, Some(look.clone()), true))).collect();
        doc
    };
    let (whole, left_out) = drawn_within(&doc_of(1), writer::MAX_COPIED_ANCHORS);
    assert!(!left_out);
    let (plain, left_out) = drawn_within(&doc_of(1), 0);
    assert!(left_out && plain > 0 && whole > plain, "{whole} anchors, {plain} without copies");
    // Room for the layer's own copies alone.
    let room = whole - plain;
    assert_eq!(drawn_within(&doc_of(1), room), (whole, true));
    assert_eq!(drawn_within(&doc_of(1), room - 1), (plain, true));
    assert_eq!(drawn_within(&doc_of(3), room), (whole + 2 * plain, true));
    let back = with_copied_anchors(room, || read_back(&doc_of(1)));
    let (_, kept) = printed_boxes(&back.layers[0]);
    let [notes] = kept.as_slice() else { panic!("{} layers that don't print", kept.len()) };
    let held: Vec<_> = notes.children().unwrap().iter().flat_map(|c| printed_boxes(c).0).collect();
    assert_eq!(held, [[6000, 4000, 8000, 6000]], "the template's art");
}

/// The copies in the art of a template sublayer, which is written as the first bake made it, still
/// count when the layer is baked again without that art.
#[test]
fn copies_in_a_template_sublayer_leave_no_room_to_other_layers() {
    let mut doc = Document::new(100.0, 80.0);
    // 4 anchors of copies of the green square, and 12 of the blue one in the template sublayer.
    let mut art = dressed(&mut doc, Some(serde_json::json!({"moveH": 5})), true);
    let [green, notes] = art.children_mut().unwrap().as_mut_slice() else { panic!("not a square and a layer") };
    let copies = |n: i32| fx("distort.transform", serde_json::json!({"moveV": 5, "copies": n}));
    Arc::make_mut(green).appearance.effects.push(copies(1));
    Arc::make_mut(&mut Arc::make_mut(notes).children_mut().unwrap()[0]).appearance.effects.push(copies(3));
    // 8 anchors of copies of its green square.
    let after = dressed(&mut doc, Some(serde_json::json!({"moveH": 5, "copies": 2})), false);
    doc.layers = vec![Arc::new(art), Arc::new(after)];
    let (whole, left_out) = drawn_within(&doc, 16 + 8);
    assert_eq!((whole, left_out), (drawn_within(&doc, writer::MAX_COPIED_ANCHORS).0, false));
    // GUARDS: the second bake counted 4 anchors for the first layer, so the copies of the other one
    // were written past the limit.
    assert_eq!(drawn_within(&doc, 16 + 7), (whole - 8, true));
}

/// The art of a symbol instance with an effect of its own counts once for each copy, whether its own
/// effect makes the copies or that of the group it is in.
#[test]
fn copies_of_an_instance_count_once() {
    // GUARDS: baking gave the copies of the instance in a group ids of their own, so only one of them
    // was found and counted.
    for grouped in [true, false] {
        let mut doc = Document::new(400.0, 100.0);
        let art = polygon(&mut doc, 100);
        add_symbol(&mut doc, "Leaf", art);
        let n = instance(&mut doc, "Leaf", Affine::IDENTITY);
        let n = if grouped {
            let mut moved = n;
            moved.appearance.effects.push(fx("distort.transform", serde_json::json!({"moveV": 10.0})));
            let group = group(&mut doc, vec![moved], false);
            copied(group)
        } else {
            copied(n)
        };
        put(&mut doc, n);
        let (whole, left_out) = drawn_within(&doc, writer::MAX_COPIED_ANCHORS);
        assert!(whole >= 400 && !left_out, "in a group {grouped}: {whole} anchors");
        assert_eq!(drawn_within(&doc, whole), (whole, false), "in a group {grouped}");
        let (less, left_out) = drawn_within(&doc, whole / 2);
        assert!(left_out && less < whole, "in a group {grouped}: {less} of {whole} anchors");
    }
}

/// A blend stays live while its steps fit, and is written as its key objects otherwise.
#[test]
fn a_live_blend_without_room_for_its_steps_is_written_as_its_keys() {
    let mut doc = Document::new(400.0, 100.0);
    let keys = vec![key_square(&mut doc, 20.0, 20.0, 20.0, Color::BLACK), key_square(&mut doc, 220.0, 20.0, 20.0, Color::BLACK)];
    let blend = blend_of(&mut doc, keys, BlendSpec { spacing: BlendSpacing::Steps(3), ..BlendSpec::default() });
    put(&mut doc, blend);
    for (limit, live) in [(100, true), (5, false)] {
        let out = with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap());
        let mut blends = 0;
        crate::ai_alone(&out.program).unwrap().0.walk(|n| blends += usize::from(matches!(n.kind, NodeKind::Blend { .. })));
        assert_eq!((blends > 0, drawn_within(&doc, limit)), (live, (8, !live)), "room for {limit}");
    }
}

/// Effects that make no copies need no room, however many anchors they reshape.
#[test]
fn art_that_effects_do_not_copy_needs_no_room() {
    let mut doc = Document::new(400.0, 100.0);
    for grouped in [false, true] {
        let art = polygon(&mut doc, 5000);
        let mut n = if grouped { group(&mut doc, vec![art], false) } else { art };
        n.appearance.effects.push(fx("distort.transform", serde_json::json!({"moveH": 10.0})));
        put(&mut doc, n);
    }
    let whole = drawn_within(&doc, writer::MAX_COPIED_ANCHORS);
    assert!(whole.0 >= 10_000 && !whole.1, "{whole:?}");
    assert_eq!(drawn_within(&doc, 0), whole);
}
