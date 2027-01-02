//! The limits on the anchors and the names of copies of art, and definitions there is no room for.

use craft_geom::{Point, SubPath, Vec2};

use super::*;

/// `f` run with at most `limit` anchors in the copies the writers it makes write.
fn with_copied_anchors<T>(limit: usize, f: impl FnOnce() -> T) -> T {
    writer::COPIED_ANCHOR_LIMIT.with(|c| c.set(limit));
    let out = f();
    writer::COPIED_ANCHOR_LIMIT.with(|c| c.set(writer::MAX_COPIED_ANCHORS));
    out
}

/// `f` run with at most `limit` bytes of names in the copies the writers it makes write.
fn with_copied_names<T>(limit: usize, f: impl FnOnce() -> T) -> T {
    writer::COPIED_NAME_LIMIT.with(|c| c.set(limit));
    let out = f();
    writer::COPIED_NAME_LIMIT.with(|c| c.set(writer::MAX_COPIED_NAMES));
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

/// The objects without members on the layers of `out` read back, bottom first.
fn leaves(out: &AiEditingOutput) -> Vec<Node> {
    let mut found = vec![];
    for layer in &crate::ai_alone(&out.program).unwrap().0.layers {
        paths(std::slice::from_ref(layer), &mut found);
    }
    found
}

/// The anchors of each path on the layers of `out` read back, and whether art was left out.
fn anchors_written(out: &AiEditingOutput) -> (Vec<usize>, bool) {
    let anchors = leaves(out).iter().filter_map(|n| n.path_data()).map(|p| p.subpaths.iter().map(|sp| sp.anchors.len()).sum()).collect();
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

/// The names of the paths on the layers of `out` read back, the XML ids written, and whether the
/// limit's warning is given.
fn names_written(out: &AiEditingOutput) -> (Vec<Option<String>>, Vec<String>, bool) {
    let text = String::from_utf8_lossy(&out.program).replace("\r\n", "\n");
    let ids = text.lines().filter(|l| l.contains("/XMLUID : (")).map(str::to_string).collect();
    (leaves(out).into_iter().map(|n| n.name).collect(), ids, out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT))
}

#[test]
fn a_wrapper_layer_and_its_object_keep_their_name_without_copy_room() {
    let mut doc = Document::new(400.0, 100.0);
    let object = named(polygon(&mut doc, 4), "Badge");
    doc.layers = vec![Arc::new(object)];
    for limit in [0, writer::MAX_COPIED_NAMES] {
        let out = with_copied_names(limit, || export_ai_editing(&doc, &opts()).unwrap());
        let text = String::from_utf8_lossy(&out.program).replace("\r\n", "\n");
        let (names, _, warned) = names_written(&out);
        assert_eq!(text.matches("\n(Badge) Ln\n").count(), 1);
        assert_eq!((names, warned), (vec![Some("Badge".into())], false));
    }
}

/// A symbol `Leaf` of a square named `name`, in a group.
fn add_named_leaf(doc: &mut Document, name: &str) {
    let leaf = named(polygon(doc, 4), name);
    let art = group(doc, vec![leaf], false);
    add_symbol(doc, "Leaf", art);
}

/// With room for 500 bytes of names, 5 of 20 copies of a square with a name of 100 bytes keep it. The
/// other 15 are written without a name or an XML id, with the warning. The document's own square of
/// that name, written last, keeps it, and no two XML ids are the same. With room for all 20 names,
/// each copy keeps its own, without the warning.
#[test]
fn names_of_objects_in_copies_stay_within_their_limit() {
    // GUARDS: each copy of an object wrote its whole name and kept it as an XML id, without a limit.
    let name = "N".repeat(100);
    let mut doc = Document::new(400.0, 100.0);
    add_named_leaf(&mut doc, &name);
    for i in 0..20 {
        let n = isolated(&mut doc, "Leaf", 10.0 * f64::from(i));
        put(&mut doc, n);
    }
    let own = named(polygon(&mut doc, 4), &name);
    put(&mut doc, own);
    let written = |limit: usize| names_written(&with_copied_names(limit, || export_ai_editing(&doc, &opts()).unwrap()));
    let (whole, whole_ids, warned) = written(20 * name.len());
    assert_eq!(whole, vec![Some(name.clone()); 21]);
    assert!(!warned);
    let (cut, cut_ids, warned) = written(5 * name.len());
    let want = [vec![Some(name.clone()); 5], vec![None; 15], vec![Some(name.clone())]].concat();
    assert_eq!(cut, want);
    assert!(warned);
    assert_eq!(whole_ids.len() - cut_ids.len(), 15);
    for ids in [&whole_ids, &cut_ids] {
        let unique: std::collections::HashSet<&String> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len(), "{ids:?}");
    }
    let (short, _, warned) = written(20 * name.len() - 1);
    assert_eq!((short.iter().flatten().count(), warned), (20, true));
}

/// Three copies keep their names within the limit a save has, and a name that doesn't fit leaves the
/// room to a shorter one after it.
#[test]
fn a_few_copies_keep_their_names() {
    let long = "N".repeat(100);
    let mut doc = Document::new(400.0, 100.0);
    let members = vec![named(polygon(&mut doc, 4), &long), named(polygon(&mut doc, 4), "Stem")];
    let art = group(&mut doc, members, false);
    add_symbol(&mut doc, "Leaf", art);
    for i in 0..3 {
        let n = isolated(&mut doc, "Leaf", 50.0 * f64::from(i));
        put(&mut doc, n);
    }
    let (long, stem) = (Some(long), Some("Stem".to_string()));
    let (names, _, warned) = names_written(&export_ai_editing(&doc, &opts()).unwrap());
    assert_eq!((names, warned), (vec![[long.clone(), stem.clone()]; 3].concat(), false));
    let (names, _, warned) = names_written(&with_copied_names(150, || export_ai_editing(&doc, &opts()).unwrap()));
    assert_eq!((names, warned), (vec![long, stem.clone(), None, stem.clone(), None, stem], true));
}

/// Layers in copies of art count their names too: with room for 2 of 5, the other 3 are named `Layer`.
#[test]
fn names_of_layers_in_copies_stay_within_their_limit() {
    let name = "N".repeat(100);
    let mut doc = Document::new(400.0, 100.0);
    let leaf = polygon(&mut doc, 4);
    let mut layer = Node::layer(doc.alloc_id(), &name, LayerColor::Preset(0));
    if let NodeKind::Layer { children, .. } = &mut layer.kind {
        children.push(Arc::new(leaf));
    }
    let art = group(&mut doc, vec![layer], false);
    add_symbol(&mut doc, "Leaf", art);
    for i in 0..5 {
        let n = isolated(&mut doc, "Leaf", 50.0 * f64::from(i));
        put(&mut doc, n);
    }
    let written = |limit: usize| {
        let out = with_copied_names(limit, || export_ai_editing(&doc, &opts()).unwrap());
        let text = String::from_utf8_lossy(&out.program).replace("\r\n", "\n");
        (text.matches(&format!("({name}) Ln\n")).count(), text.matches("\n(Layer) Ln\n").count())
    };
    let (whole, plain) = written(5 * name.len());
    assert!(whole >= 5, "{whole} layers with their name");
    assert_eq!(written(2 * name.len()), (whole - 3, plain + 3));
}

/// Without room for the names of copies, the document's own objects are still bound to their
/// variables, and an object of a copy keeps its opacity mask.
#[test]
fn variables_and_masks_stay_without_room_for_the_names_of_copies() {
    let mut doc = variables_doc();
    let mut leaf = named(polygon(&mut doc, 4), "Badge");
    leaf.extras_mut().mask = Some(Box::new(OpacityMask::new(polygon(&mut doc, 10), false)));
    let art = group(&mut doc, vec![leaf], false);
    add_symbol(&mut doc, "Leaf", art);
    let layer = doc.layers[0].id;
    let first = isolated(&mut doc, "Leaf", 0.0);
    doc.insert(Some(layer), 0, first).unwrap();
    let written = |limit: usize| {
        let out = with_copied_names(limit, || export_ai_editing(&doc, &opts()).unwrap());
        let masks = String::from_utf8_lossy(&out.program).matches("(AI9_Mask)").count();
        let (names, _, warned) = names_written(&out);
        (names.iter().flatten().filter(|n| *n == "Badge").count(), masks, warned)
    };
    let (badges, masks, warned) = written(writer::MAX_COPIED_NAMES);
    assert!(badges == 2 && masks >= 1 && !warned, "{badges} named, {masks} masks, warned: {warned}");
    assert_eq!(written(0), (1, masks, true));
    let back = with_copied_names(0, || read_back(&doc));
    assert_eq!(bound_objects(&back), bound_objects(&doc));
}

/// The name of the swatch that a path in a copy is painted with counts past its first 64 bytes: with
/// room for 3 of 10 copies of a square of a spot color or a gradient swatch with a long name, 3 are
/// written. The document's own square of that paint is written each time.
#[test]
fn long_swatch_names_in_copies_stay_within_the_anchor_limit() {
    // GUARDS: a copy counted its 4 anchors alone, whatever its swatch's name added to the file.
    let name = "S".repeat(writer::SHORT_TEXT + 100);
    let full = Color::rgb(0.8, 0.1, 0.2);
    let ramp = ramp(GradientKind::Linear, &[(0.0, Color::rgb(1.0, 0.0, 0.0), 1.0, 0.5), (1.0, Color::rgb(0.0, 0.0, 1.0), 1.0, 0.5)]);
    let spot = Swatch { name: name.clone(), paint: solid(full), global: true, spot: true };
    let gradient = Swatch { name: name.clone(), paint: gradient_paint(ramp.clone(), None, None), global: false, spot: false };
    for (what, swatch, paint) in [("spot", spot, linked(&name, full, 1.0)), ("gradient", gradient, gradient_paint(ramp, None, Some(&name)))] {
        let mut doc = Document::new(400.0, 100.0);
        doc.swatches.push(swatch);
        let mut leaf = polygon(&mut doc, 4);
        leaf.appearance = Appearance::basic(paint, Paint::None, 0.0).into();
        let mut own = leaf.clone();
        own.id = doc.alloc_id();
        add_symbol(&mut doc, "Leaf", leaf);
        put(&mut doc, own);
        for i in 0..10 {
            let n = isolated(&mut doc, "Leaf", 10.0 * f64::from(i));
            put(&mut doc, n);
        }
        let written = |limit: usize| anchors_written(&with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap()));
        assert_eq!(written(10 * 104), (vec![4; 11], false), "{what}");
        assert_eq!(written(3 * 104), (vec![4; 4], true), "{what}");
    }
}

/// How many of 5 copies of an image linked by `link` are written as placed files with room for `limit`
/// anchors, and whether art was left out.
fn placed_copies(link: vectorcraft_doc::LinkInfo, limit: usize) -> (usize, bool) {
    let mut doc = Document::new(400.0, 100.0);
    let photo = image_node(&mut doc, ImageBlob::png(rgb_png()), (3, 2), Affine::scale(10.0), Some(link));
    add_symbol(&mut doc, "Photo", photo);
    for i in 0..5 {
        let n = isolated(&mut doc, "Photo", 50.0 * f64::from(i));
        put(&mut doc, n);
    }
    let out = with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap());
    (String::from_utf8_lossy(&out.program).matches("%AI5_BeginPlace").count(), out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT))
}

/// The path of a linked image in a copy, which is written twice, counts past its first 64 bytes: with
/// room for 3 of 5 copies, 3 are written as placed files.
#[test]
fn long_link_paths_in_copies_stay_within_the_anchor_limit() {
    // GUARDS: an image has no anchors, so its copies took no room whatever their paths added.
    let path = format!("/{}.png", "p".repeat(writer::SHORT_TEXT + 45));
    let link = vectorcraft_doc::LinkInfo::new(path.as_str());
    assert_eq!(placed_copies(link.clone(), 5 * 100), (5, false));
    assert_eq!(placed_copies(link, 3 * 100), (3, true));
}

/// Of a linked image's path relative to the document, only the folder counts, as only that is written,
/// and nothing when the path leads to a file of another name.
#[test]
fn relative_link_paths_in_copies_count_by_their_folder() {
    let name = format!("{}.png", "p".repeat(writer::SHORT_TEXT + 46));
    let folder = "f".repeat(writer::SHORT_TEXT + 49);
    let link = |relative: String| {
        let mut link = vectorcraft_doc::LinkInfo::new(name.as_str());
        link.relative = Some(relative);
        link
    };
    // GUARDS: the whole relative path counted, the file's name included, so copies that fit were
    // left out. The path alone counts 100, for the 50 bytes past the first 64 written twice.
    assert_eq!(placed_copies(link(name.clone()), 5 * 100), (5, false), "in the document's folder");
    assert_eq!(placed_copies(link(format!("{folder}/other.png")), 5 * 100), (5, false), "another file");
    // The folder and its slash count 50 more.
    assert_eq!(placed_copies(link(format!("{folder}/{name}")), 5 * 150), (5, false), "in a folder");
    assert_eq!(placed_copies(link(format!("{folder}/{name}")), 5 * 150 - 1), (4, true), "in a folder");
}

/// Of a relative path, no more than the longest file name that can be the image's is read, as a path to
/// a file of another name counts nothing, however long it is.
#[test]
fn the_file_name_of_a_relative_path_is_read_only_as_far_as_it_can_match() {
    let start = writer::file_name_start;
    assert_eq!(start("photo.png", 9), Some(0));
    assert_eq!(start("art/photo.png", 9), Some(4));
    assert_eq!(start("art\\new/photo.png", 9), Some(8));
    assert_eq!(start("art\\photo.png", 9), Some(4));
    // GUARDS: a long file name was read whole for each copy.
    let long = "p".repeat(5 * 9 + 2);
    assert_eq!(start(&long, 9), None, "a longer name than any that matches");
    assert_eq!(start(&format!("/{long}"), 9), None);
    // A Kelvin sign takes 3 bytes, and its lowercase letter 1.
    assert_eq!(start("art/\u{212a}\u{212a}\u{212a}", 3), Some(4));
}

/// The pieces of a brush made of a linked image with a long path are bounded for all strokes together:
/// with a limit of 10, those of the first of 20 alike strokes alone are made. The strokes are on a
/// large canvas, where each is written as its pieces alone.
#[test]
fn pieces_of_a_linked_image_brush_are_made_a_bounded_number_of_times() {
    // GUARDS: images left out for their paths added no objects, so every stroke made all its pieces.
    let mut doc = Document::new(400.0, 400.0);
    let path = format!("/{}.png", "p".repeat(writer::SHORT_TEXT + 45));
    let art = image_node(&mut doc, ImageBlob::png(rgb_png()), (3, 2), Affine::scale(3.0), Some(vectorcraft_doc::LinkInfo::new(path.as_str())));
    let doc = on_large_canvas(brushed(doc, art, 20));
    let made = |limit: usize| {
        writer::PIECES_MADE.with(|c| c.set(0));
        with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap());
        writer::PIECES_MADE.with(std::cell::Cell::get)
    };
    let whole = made(writer::MAX_COPIED_ANCHORS);
    assert!(whole > 120, "{whole} pieces");
    let cut = made(10);
    assert!((1..=whole / 20).contains(&cut), "{cut} of {whole} pieces");
}

/// The changes of a dynamic symbol's instance in a copy count: with room for the changes of some of 30
/// copies, the other instances are written as their art. Small changes need no room: an instance
/// whose opacity alone changes stays live.
#[test]
fn changes_of_instances_in_copies_stay_within_the_anchor_limit() {
    // GUARDS: each copy wrote the changes of the instances in it whole, without a limit on them.
    // The instances written as instances and as paths.
    let written = |change: vectorcraft_doc::SymbolOverride, limit: usize| {
        let mut doc = Document::new(400.0, 100.0);
        let leaf = polygon(&mut doc, 4);
        doc.symbols.push(Symbol { dynamic: true, name: "Leaf".into(), art: Arc::new(leaf) });
        let mut changed = instance(&mut doc, "Leaf", Affine::IDENTITY);
        changed.extras_mut().symbol_overrides = vec![change];
        let twig = group(&mut doc, vec![changed], false);
        add_symbol(&mut doc, "Twig", twig);
        for i in 0..30 {
            let n = isolated(&mut doc, "Twig", 10.0 * f64::from(i));
            put(&mut doc, n);
        }
        let found = leaves(&with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap()));
        let live = found.iter().filter(|n| matches!(n.kind, NodeKind::SymbolInstance { .. })).count();
        (live, found.iter().filter(|n| n.path_data().is_some()).count())
    };
    // A color linked to a name the document has no swatch of: the name is in the changes alone.
    let fill = linked(&"S".repeat(1000), Color::rgb(1.0, 0.0, 0.0), 1.0);
    let long = vectorcraft_doc::SymbolOverride { fill: Some(fill), ..Default::default() };
    assert_eq!(written(long.clone(), writer::MAX_COPIED_ANCHORS), (30, 0));
    // The changes hold the name of 1,000 bytes, written as 2,000 digits.
    let (live, drawn) = written(long, 5000);
    assert!((1..=2).contains(&live) && live + drawn == 30, "{live} instances, {drawn} paths");
    let faint = vectorcraft_doc::SymbolOverride { opacity: Some(0.5), ..Default::default() };
    assert_eq!(written(faint, 0), (30, 0));
}

/// A live instance eight copies deep, where it can't be written as its art, is left out with the
/// limit's warning when its symbol's long name doesn't fit.
#[test]
fn an_instance_too_deep_to_draw_is_left_out_with_a_warning() {
    let name = "B".repeat(writer::SHORT_TEXT + 100);
    let mut doc = Document::new(400.0, 100.0);
    let base = polygon(&mut doc, 4);
    add_symbol(&mut doc, &name, base);
    let mut art = instance(&mut doc, &name, Affine::IDENTITY);
    for i in 0..8 {
        let nested = format!("S{i}");
        add_symbol(&mut doc, &nested, art);
        art = isolated(&mut doc, &nested, 0.0);
    }
    put(&mut doc, art);
    let written = |limit: usize| {
        let out = with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap());
        let live = leaves(&out).iter().filter(|n| matches!(n.kind, NodeKind::SymbolInstance { .. })).count();
        (live, out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT))
    };
    assert_eq!(written(writer::MAX_COPIED_ANCHORS), (1, false));
    assert_eq!(written(99), (0, true));
}

/// An instance with rounded corners linked to a graphic style with a long name stays live with its style,
/// without the limit's warning, where its rounded art fits and a copy with such a name wouldn't: the
/// name, like the instance, is no part of the copy of art in its drawn look. Without room for the art,
/// the style goes with it, with the limit's warning.
#[test]
fn an_instances_long_style_name_takes_no_room_from_its_rounded_art() {
    // GUARDS: the instance was left out, though its art fits.
    let mut doc = Document::new(400.0, 100.0);
    let leaf = polygon(&mut doc, 4);
    add_symbol(&mut doc, "Leaf", leaf);
    let rounded = fx("stylize.roundCorners", serde_json::json!({"radius": 3.0}));
    let mut n = with_effects(instance(&mut doc, "Leaf", Affine::translate((50.0, 0.0))), &[rounded]);
    let mut style = vectorcraft_doc::GraphicStyle::new("S".repeat(writer::SHORT_TEXT + 100), (*n.appearance).clone());
    style.id = 40;
    doc.graphic_styles.push(style);
    n.extras_mut().graphic_style = Some(40);
    put(&mut doc, n);
    // The instances with a style and the paths written, and whether the limit's warning is given.
    let written = |limit: usize| {
        let out = with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap());
        let found = leaves(&out);
        let styled = |n: &&Node| matches!(n.kind, NodeKind::SymbolInstance { .. }) && n.extras().graphic_style.is_some();
        let live = found.iter().filter(styled).count();
        (live, found.iter().filter(|n| n.path_data().is_some()).count(), out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT))
    };
    assert_eq!(written(writer::MAX_COPIED_ANCHORS), (1, 0, false));
    assert_eq!(written(99), (1, 0, false));
    assert_eq!(written(1), (0, 0, true));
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

/// The art baking makes of an instance with a geometry effect is a copy in its art style's drawn look,
/// and the instance itself and its opacity mask are not. With room for the anchors of three looks,
/// three instances keep their effect and mask. With less, the looks that don't fit go with their
/// style: those instances are empty groups with their mask, with the warning.
#[test]
fn an_instance_with_an_art_style_and_its_mask_are_no_part_of_the_copy_in_its_look() {
    // GUARDS: the mask counted as part of the copy, so the style was left out with room for the look.
    let mut doc = Document::new(400.0, 100.0);
    let leaf = polygon(&mut doc, 100);
    add_symbol(&mut doc, "Leaf", leaf);
    for i in 0..3 {
        let mut n = instance(&mut doc, "Leaf", Affine::translate((50.0 * f64::from(i), 0.0)));
        n.appearance = Appearance { effects: vec![fx("stylize.roundCorners", serde_json::json!({"radius": 1.0}))], ..Appearance::default() }.into();
        n.extras_mut().mask = Some(Box::new(OpacityMask::new(polygon(&mut doc, 10), false)));
        put(&mut doc, n);
    }
    // The instances read back with their effect, the masks written, and whether art was left out.
    let written = |limit: usize| {
        let out = with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap());
        let back = crate::ai_alone(&out.program).unwrap().0;
        let kids = back.layers[0].children().unwrap();
        let live = kids.iter().filter(|n| matches!(n.kind, NodeKind::SymbolInstance { .. }) && n.appearance.effects.len() == 1).count();
        let masks = String::from_utf8_lossy(&out.program).matches("(AI9_Mask)").count();
        (live, masks, out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT))
    };
    let all = (1..200).map(|n| 10 * n).find(|&limit| !written(limit).2).expect("room for three looks");
    // Without the masks, the looks take as much room.
    let mut plain = doc.clone();
    for id in doc.layers[0].children().unwrap().iter().map(|n| n.id) {
        plain.node_mut(id).unwrap().extras_mut().mask = None;
    }
    let looks_left_out = |limit: usize| {
        let out = with_copied_anchors(limit, || export_ai_editing(&plain, &opts()).unwrap());
        out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT)
    };
    assert!(looks_left_out(all - 10) && !looks_left_out(all), "room for {all} anchors without the masks");
    assert_eq!(written(all), (3, 3, false));
    assert_eq!(written(all - 10), (2, 3, true));
    assert_eq!(written(1), (0, 3, true));
}

/// An instance with Round Corners in the opacity mask of a styled group's member keeps its art style
/// when the group is written without its own, although the first try left no room for its art.
#[test]
fn an_instance_left_out_of_a_styled_groups_first_try_keeps_its_art_style() {
    // GUARDS: the instance was written without its style from the first try on.
    let make = |effects: Vec<vectorcraft_doc::Effect>| {
        let mut doc = Document::new(400.0, 100.0);
        let leaf = polygon(&mut doc, 100);
        add_symbol(&mut doc, "Leaf", leaf);
        let mut n = instance(&mut doc, "Leaf", Affine::IDENTITY);
        n.appearance = Appearance { effects: vec![fx("stylize.roundCorners", serde_json::json!({"radius": 1.0}))], ..Appearance::default() }.into();
        let member = with_mask(polygon(&mut doc, 4), n);
        let mut g = group(&mut doc, vec![member], false);
        g.appearance.effects = effects;
        put(&mut doc, g);
        doc
    };
    let styles = |doc: &Document, limit: usize| {
        let out = with_copied_anchors(limit, || export_ai_editing(doc, &opts()).unwrap());
        own_styles(&shown(&out.program).replace("%_", ""))
    };
    let (plain, styled) = (make(vec![]), make(vec![drop_shadow()]));
    assert_eq!((styles(&plain, writer::MAX_COPIED_ANCHORS), styles(&styled, writer::MAX_COPIED_ANCHORS)), (1, 2));
    // Room for the art once: the group's look takes it all.
    let once = (1..=400).find(|&limit| styles(&plain, limit) == 1).expect("room for the rounded art");
    assert_eq!(styles(&styled, once), 1, "room for {once} anchors");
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

/// The pieces of brushes made to measure the strokes in an envelope are bounded for all strokes
/// together: with room for ten anchors, 40 strokes make no more pieces than they have number.
#[test]
fn pieces_made_to_measure_an_envelope_are_bounded() {
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
    let mut doc = Document::new(400.0, 100.0);
    let points = [(0.0, 0.0), (400.0, 0.0), (0.0, 100.0), (400.0, 100.0)].map(Point::from).to_vec();
    let mut content = vec![Arc::new(square(&mut doc, Rect::new(0.0, 0.0, 400.0, 100.0), Color::WHITE))];
    for k in 0..40 {
        let y = 30.0 + f64::from(k);
        let line = shapes::line((20.0, y).into(), (180.0, y).into());
        let mut line = Node::path(doc.alloc_id(), line, Appearance::basic(Paint::None, solid(Color::BLACK), 1.0));
        line.appearance.stroke_mut().unwrap().brush = Some("Dots".into());
        content.push(Arc::new(line));
    }
    let kind = Box::new(EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] });
    let kind = NodeKind::Envelope { content, kind, fidelity: 50.0, editing: false, options: EnvelopeOptions::NEW, frame: Box::default() };
    let envelope = Node::new(doc.alloc_id(), kind);
    put(&mut doc, envelope);
    writer::PIECES_MADE.with(|c| c.set(0));
    let out = with_copied_anchors(10, || export_ai_editing(&doc, &opts()).unwrap());
    let made = writer::PIECES_MADE.with(std::cell::Cell::get);
    assert!((1..=40).contains(&made), "{made} pieces");
    assert!(out.warnings.iter().any(|w| w == writer::ENVELOPES), "{:?}", out.warnings);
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

/// Type with a pattern whose repeat has no room for its anchors has tiles written a few times in a save,
/// not again for each type object: neither that repeat nor the tile of a hidden pattern under it.
#[test]
fn a_repeat_past_the_anchor_limit_isnt_written_for_each_type_object() {
    let save = |count: usize| {
        let mut doc = tiled_document(200.0, 40.0 + 20.0 * count as f64, &["Dots", "Rows"]);
        let art = polygon(&mut doc, 50);
        doc.patterns[1] = vectorcraft_doc::PatternDef {
            tile: Rect::new(0.0, 0.0, 40.0, 40.0),
            tile_type: vectorcraft_doc::TileType::BrickByRow { offset: 0.5 },
            ..vectorcraft_doc::PatternDef::new("Rows", vec![Arc::new(art)])
        };
        for i in 0..count {
            let mut n = label(&mut doc, 10.0, 20.0 + 20.0 * i as f64, "Rows");
            let hidden = AppearanceItem::Fill(FillLayer { visible: false, ..FillLayer::new(patterned("Dots", Affine::IDENTITY)) });
            n.appearance = Appearance { items: vec![hidden, tiled_fill("Rows", Affine::IDENTITY)], ..Appearance::default() }.into();
            put(&mut doc, n);
        }
        writer::TILES_WRITTEN.set(0);
        let out = with_copied_anchors(100, || export_ai_editing(&doc, &opts()).unwrap());
        assert!(out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT), "{:?}", out.warnings);
        writer::TILES_WRITTEN.get()
    };
    let few = save(2);
    assert!((1..=4).contains(&few), "{few}");
    assert_eq!(save(8), few);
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

/// Whether a clipping object cuts an instance away is told by where its symbol's 9-slice guides put the
/// art, by the box they cut before the art's effects.
#[test]
fn a_nine_slice_instance_is_cut_away_by_the_box_of_the_art_before_its_effects() {
    // The instance draws from -10 to 50 across. Guides that cut the box of the larger art would put it
    // from -20 to 60.
    let placed = |x: f64| {
        let mut doc = Document::new(400.0, 100.0);
        let polygon = polygon(&mut doc, 100);
        add_symbol(&mut doc, "Polygon", polygon);
        let mut leaf = square(&mut doc, Rect::new(0.0, 0.0, 20.0, 20.0), Color::BLACK);
        leaf.appearance.effects = vec![fx("path.offsetPath", serde_json::json!({"offset": 10.0}))];
        add_symbol(&mut doc, "Leaf", leaf);
        doc.set_symbol_nine_slice("Leaf", Some(vectorcraft_doc::SymbolNineSlice::default()));
        // As many anchors are made as may be written before the last instance is looked at.
        let mut members: Vec<Node> = (0..2).map(|_| isolated(&mut doc, "Polygon", 100.0)).collect();
        let mut sliced = instance(&mut doc, "Leaf", Affine::scale_non_uniform(2.0, 1.0));
        sliced.isolate = true;
        members.push(sliced);
        let members = group(&mut doc, members, false);
        let cut = cut_by_a_group(&mut doc, &[Rect::new(x, 5.0, x + 2.0, 15.0)], members);
        put(&mut doc, cut);
        writer::INSTANCES_PLACED.with(|c| c.set(0));
        with_copied_anchors(150, || export_ai_editing(&doc, &opts()).unwrap());
        writer::INSTANCES_PLACED.with(std::cell::Cell::get)
    };
    assert_eq!([placed(45.0), placed(54.0)], [3, 2], "the art reaches the first square and not the second");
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
    brushed(doc, art, strokes)
}

/// `doc` with `strokes` lines 160 long, each with a scatter brush of `art`.
fn brushed(mut doc: Document, art: Node, strokes: usize) -> Document {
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
/// So do those of a linked image with a long path.
#[test]
fn tiles_of_an_image_stop_at_the_object_limit() {
    // GUARDS: every tile left was made and left out once the objects ran out partway through a fill.
    tiles_stop_at_the_object_limit(None);
    tiles_stop_at_the_object_limit(Some(vectorcraft_doc::LinkInfo::new(format!("/{}.png", "p".repeat(writer::SHORT_TEXT + 45)))));
}

/// The tiles of an image with `link` are no more than objects fit.
fn tiles_stop_at_the_object_limit(link: Option<vectorcraft_doc::LinkInfo>) {
    let mut doc = Document::new(400.0, 400.0);
    let photo = image_node(&mut doc, ImageBlob::png(rgb_png()), (3, 2), Affine::scale(10.0), link);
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

/// The tiles that fill a path of many points are cut to the part of it that they reach, and together
/// they paint all of it.
#[test]
fn the_tiles_of_a_detailed_shape_are_cut_to_the_part_they_reach() {
    // GUARDS: each tile was cut to the whole shape, so the time grew with its points times its tiles.
    const POINTS: usize = 3000;
    const RADIUS: f64 = 200.0;
    let mut doc = Document::new(400.0, 400.0);
    let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
    let art = Node::path(doc.alloc_id(), shapes::rectangle(tile), Appearance::basic(solid(Color::BLACK), Paint::None, 0.0));
    doc.patterns.push(vectorcraft_doc::PatternDef {
        tile,
        tile_type: vectorcraft_doc::TileType::BrickByRow { offset: 0.5 },
        ..vectorcraft_doc::PatternDef::new("Bricks", vec![Arc::new(art)])
    });
    // A disk with a jagged edge.
    let at = |i: usize| {
        let radius = if i.is_multiple_of(2) { RADIUS } else { RADIUS - 5.0 };
        Point::new(RADIUS, RADIUS) + Vec2::from_angle(i as f64 / POINTS as f64 * std::f64::consts::TAU) * radius
    };
    let outline = PathData::single(SubPath::polyline(&(0..POINTS).map(at).collect::<Vec<_>>(), true));
    let whole = outline.to_bezpath().area().abs();
    let fill = Paint::Pattern { pattern: "Bricks".into(), xf: Affine::IDENTITY };
    let disk = Node::path(doc.alloc_id(), outline, Appearance::basic(fill, Paint::None, 0.0));
    put(&mut doc, disk);
    writer::TILES_MADE.with(|c| c.set(0));
    writer::TILE_CLIP_ANCHORS.with(|c| c.set(0));
    let out = as_tiles(|| export_ai_editing(&doc, &opts()).unwrap());
    let (tiles, held) = (writer::TILES_MADE.with(std::cell::Cell::get), writer::TILE_CLIP_ANCHORS.with(std::cell::Cell::get));
    assert!(tiles > 1000, "{tiles} tiles");
    assert!(held < tiles * POINTS / 20, "{held} points for {tiles} tiles");
    let mut painted = 0.0;
    crate::ai_alone(&out.program).unwrap().0.walk(|n| {
        if let NodeKind::Path { path, .. } = &n.kind {
            painted += path.subpaths.iter().map(|sp| PathData::single(sp.clone()).to_bezpath().area().abs()).sum::<f64>();
        }
    });
    assert!((painted / whole - 1.0).abs() < 1e-3, "{painted} painted, not {whole}");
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

/// `doc` written with room for `limit` anchors of copies and read back, and whether art was left out.
fn back_within(doc: &Document, limit: usize) -> (Document, bool) {
    let out = with_copied_anchors(limit, || export_ai_editing(doc, &opts()).unwrap());
    (crate::ai_alone(&out.program).unwrap().0, out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT))
}

/// The anchors on the layers of `doc`, opacity masks included.
fn layer_anchors(doc: &Document) -> usize {
    let none = HashSet::new();
    doc.layers.iter().map(|l| vectorcraft_doc::live::drawn_anchors(l, &none)).sum()
}

/// The anchors on the layers of `doc` written with room for `limit` anchors of copies and read back,
/// opacity masks included, and whether art was left out.
fn drawn_within(doc: &Document, limit: usize) -> (usize, bool) {
    let (back, left_out) = back_within(doc, limit);
    (layer_anchors(&back), left_out)
}

/// [`drawn_within`] with the live effects of the document read back applied: the copies that a path
/// makes with a Transform effect of its own count as copies written as paths do.
fn applied_within(doc: &Document, limit: usize) -> (usize, bool) {
    let (back, left_out) = back_within(doc, limit);
    (layer_anchors(baked(&back).as_ref().unwrap_or(&back)), left_out)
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
            let (whole, left_out) = applied_within(&doc, writer::MAX_COPIED_ANCHORS);
            assert!(!left_out, "{case}");
            let (plain, left_out) = applied_within(&doc, 0);
            assert!(left_out && plain >= 1100, "{case}: {plain} anchors without copies");
            assert!(whole >= plain + 300, "{case}: {whole} anchors, {plain} without copies");
            let copies = whole - plain;
            assert_eq!(applied_within(&doc, copies), (whole, false), "{case}: room for {copies}");
            let (less, left_out) = applied_within(&doc, copies - 1);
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

/// The copies of type that stays type count its text: a repeat of 9 labels of 4 bytes is written whole
/// with room for the 32 bytes of its 8 copies, and as one label with room for one byte less.
#[test]
fn copies_of_type_that_stays_type_count_its_text() {
    // GUARDS: point type held no anchors, so its copies were written without any room.
    let mut doc = Document::new(400.0, 300.0);
    let label = text_node(&mut doc, vectorcraft_doc::TextObject::point(Point::new(5.0, 30.0), "Hill", style(24.0, Color::BLACK)));
    let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(label)], 8.0, 12.0)));
    put(&mut doc, repeat);
    let written = |limit: usize| types_written(&with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap()));
    assert_eq!(written(writer::MAX_COPIED_ANCHORS), (vec![4; 9], false));
    assert_eq!(written(8 * 4), (vec![4; 9], false));
    assert_eq!(written(8 * 4 - 1), (vec![4], true));
}

/// The copies of type that Transform effects of its groups only move share one limit (type keeps such an
/// effect of its own live): with room for the 3 copies of each of two labels of 20 bytes, both are
/// written with them. With room for one byte less, the second is written once, with the warning.
#[test]
fn moved_copies_of_type_share_the_room_of_the_document() {
    // GUARDS: each label was written with its copies, whatever the copies of the others took.
    let mut doc = Document::new(400.0, 300.0);
    for x in [10.0, 200.0] {
        let mut label = type_of(&mut doc, 10.0, &story(20));
        label.transform(Affine::translate((x, 10.0)), false);
        let mut label = group(&mut doc, vec![label], false);
        label.appearance.effects.push(fx("distort.transform", serde_json::json!({"moveV": 30.0, "copies": 3})));
        put(&mut doc, label);
    }
    let written = |limit: usize| types_written(&with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap()));
    assert_eq!(written(2 * 3 * 20), (vec![20; 8], false));
    assert_eq!(written(2 * 3 * 20 - 1), (vec![20; 5], true));
    assert_eq!(written(0), (vec![20; 2], true));
}

/// A square filled with a linear gradient of 100 stops, which 99 lines place: 98 more than for one of
/// two stops.
fn many_stops(doc: &mut Document) -> Node {
    let stops: Vec<(f32, Color, f32, f32)> = (0..100_u8).map(|i| f32::from(i) / 99.0).map(|at| (at, Color::rgb(at, 0.0, 0.0), 1.0, 0.5)).collect();
    let mut n = square(doc, Rect::new(10.0, 10.0, 30.0, 30.0), Color::BLACK);
    n.appearance.set_fill(gradient_paint(ramp(GradientKind::Linear, &stops), None, None));
    n
}

/// A copy of a square with a gradient of 100 stops counts 4 anchors and 98 lines. With room for 10
/// such copies in instances of a symbol, all 10 are written, and with room for one less than that, 9.
/// The document's own square is written each time.
#[test]
fn the_stops_of_gradients_in_copies_of_a_symbol_count() {
    // GUARDS: a copy counted its 4 anchors alone, however many lines placed its gradient.
    let mut doc = Document::new(400.0, 100.0);
    let own = many_stops(&mut doc);
    put(&mut doc, own);
    let art = many_stops(&mut doc);
    add_symbol(&mut doc, "Leaf", art);
    for i in 0..10 {
        let n = isolated(&mut doc, "Leaf", 30.0 * f64::from(i));
        put(&mut doc, n);
    }
    let written = |limit: usize| anchors_written(&with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap()));
    assert_eq!(written(10 * 102), (vec![4; 11], false));
    assert_eq!(written(10 * 102 - 1), (vec![4; 10], true));
}

/// Copies left out for the stops of their gradients stop others from being placed, as those left out for
/// their anchors do. With room for 450, 4 of 20 copies of 102 are written, 5 are placed and left out, and
/// the last 11 aren't placed.
#[test]
fn copies_past_the_limit_for_their_gradients_are_not_placed() {
    // GUARDS: a copy was looked at as its 4 anchors, which fit, so all 20 were placed.
    let mut doc = Document::new(800.0, 100.0);
    let art = many_stops(&mut doc);
    add_symbol(&mut doc, "Leaf", art);
    for i in 0..20 {
        let n = isolated(&mut doc, "Leaf", 30.0 * f64::from(i));
        put(&mut doc, n);
    }
    writer::INSTANCES_PLACED.with(|c| c.set(0));
    let out = with_copied_anchors(450, || export_ai_editing(&doc, &opts()).unwrap());
    assert_eq!(anchors_written(&out), (vec![4; 4], true));
    assert_eq!(writer::INSTANCES_PLACED.with(std::cell::Cell::get), 9);
}

/// The same goes for the 3 copies that a Transform effect makes, which are left out together.
#[test]
fn the_stops_of_gradients_in_copies_of_an_effect_count() {
    // GUARDS: the 3 copies counted 12 anchors in all, however many lines placed their gradients.
    let mut doc = Document::new(400.0, 100.0);
    let n = many_stops(&mut doc);
    let n = copied(n);
    put(&mut doc, n);
    let written = |limit: usize| anchors_written(&with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap()));
    assert_eq!(written(3 * 102), (vec![4; 4], false));
    assert_eq!(written(3 * 102 - 1), (vec![4], true));
}

/// A document with a square named `name`, in a group unless `kind` is an effect, and copies of it that
/// an effect, a Repeater or a blend makes, by `kind`. The blend's other key is a clipping group that shows such a
/// square: the two don't pair, so each of the 3 steps is a copy of the nearer key, in which the square
/// keeps its name. A step between keys that pair is interpolated and has no names.
fn named_copies(kind: &str, name: &str) -> Document {
    let mut doc = Document::new(400.0, 300.0);
    let leaf = square(&mut doc, Rect::new(10.0, 10.0, 30.0, 30.0), Color::BLACK);
    let art = group(&mut doc, vec![named(leaf, name)], false);
    let n = match kind {
        // The effect isn't live on a square with such a gradient, so the copies are objects of their own.
        "effect" => {
            let leaf = many_stops(&mut doc);
            copied(named(leaf, name))
        }
        "repeater" => {
            let boundary = square(&mut doc, Rect::new(0.0, 0.0, 200.0, 200.0), Color::BLACK);
            distorted_repeater(&mut doc, art, boundary)
        }
        "blend" => {
            let place = Rect::new(300.0, 10.0, 320.0, 30.0);
            let (region, leaf) = (square(&mut doc, place, Color::BLACK), square(&mut doc, place, Color::BLACK));
            let last = group(&mut doc, vec![region, named(leaf, name)], true);
            let ease = BlendEase { kind: BlendEaseType::InOut, ramp: 0.5 };
            let spec = BlendSpec { spacing: BlendSpacing::Steps(3), ease, ..Default::default() };
            blend_of(&mut doc, vec![Arc::new(art), Arc::new(last)], spec)
        }
        _ => panic!("{kind}"),
    };
    put(&mut doc, n);
    doc
}

/// The names in the copies that effects and Repeaters make, and in the steps of a blend that copy a
/// key, count toward the limit on the names of copies, and those of the document's own objects don't.
/// With room for just the names of the copies all are written, with room for one byte less one copy
/// goes without its name, with the warning, and without room only the document's own objects keep
/// theirs.
#[test]
fn names_of_copies_made_by_effects_repeaters_and_blends_stay_within_their_limit() {
    // GUARDS: these copies were written with their whole names as the document's own, without a limit.
    let name = "N".repeat(100);
    for (kind, own) in [("effect", 1), ("repeater", 1), ("blend", 2)] {
        let doc = named_copies(kind, &name);
        let written = |limit: usize| {
            let (_, ids, warned) = names_written(&with_copied_names(limit, || export_ai_editing(&doc, &opts()).unwrap()));
            (ids.iter().filter(|id| id.contains(&name)).count(), warned)
        };
        let (whole, warned) = written(writer::MAX_COPIED_NAMES);
        assert!(whole >= own + 3 && !warned, "{kind}: {whole} names, warned: {warned}");
        let copies = whole - own;
        assert_eq!(written(copies * name.len()), (whole, false), "{kind}");
        assert_eq!(written(copies * name.len() - 1), (whole - 1, true), "{kind}");
        assert_eq!(written(0), (own, true), "{kind}");
    }
}

/// The copies of a symbol's art and the pieces of a brush are made without the long names in that
/// art, which are read where they are written: with room for all of them each copy has its name, and
/// with room for 2 the others are written without one.
#[test]
fn copies_are_made_without_the_long_names_of_their_art() {
    // GUARDS: each copy held the whole names of its art, those there was no room to write as well.
    let name = "N".repeat(1000);
    let mut symbols = Document::new(400.0, 100.0);
    add_named_leaf(&mut symbols, &name);
    for i in 0..20 {
        let n = isolated(&mut symbols, "Leaf", 10.0 * f64::from(i));
        put(&mut symbols, n);
    }
    let mut strokes = Document::new(400.0, 100.0);
    let leaf = square(&mut strokes, Rect::new(0.0, 0.0, 8.0, 8.0), Color::BLACK);
    let art = group(&mut strokes, vec![named(leaf, &name)], false);
    let strokes = on_large_canvas(brushed(strokes, art, 1));
    for (what, doc) in [("symbol", symbols), ("brush", strokes)] {
        let written = |limit: usize| {
            for made in [&writer::INSTANCES_PLACED, &writer::PIECES_MADE, &writer::NAMES_COPIED] {
                made.with(|c| c.set(0));
            }
            let out = with_copied_names(limit, || export_ai_editing(&doc, &opts()).unwrap());
            let made = writer::INSTANCES_PLACED.with(std::cell::Cell::get) + writer::PIECES_MADE.with(std::cell::Cell::get);
            let (names, _, warned) = names_written(&out);
            let whole = names.iter().flatten().filter(|n| **n == name).count();
            assert_eq!(names.iter().flatten().count(), whole, "{what}: no other names");
            (made, whole, warned, writer::NAMES_COPIED.with(std::cell::Cell::get))
        };
        let (made, whole, warned, held) = written(writer::MAX_COPIED_NAMES);
        assert!(made >= 10, "{what}: {made} copies");
        assert_eq!((whole, warned, held), (made, false, 0), "{what}");
        assert_eq!(written(2 * name.len()), (made, 2, true, 0), "{what}");
    }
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
        let whole = applied_within(&small, writer::MAX_COPIED_ANCHORS).0;
        let room = whole - applied_within(&small, 0).0;
        let plain = applied_within(&large, 0).0;
        assert_eq!(applied_within(&doc_of(&[500, 100]), room), (plain + whole, true), "{kind}");
        assert_eq!(applied_within(&doc_of(&[100, 100]), 2 * room), (2 * whole, false), "{kind}");
        assert!(applied_within(&doc_of(&[100, 100]), 2 * room - 1).1, "{kind}");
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
        applied_within(&doc, 1000)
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

/// A blend with a shadow draws its steps in its drawn look and in the blend itself: with room for the
/// anchors of one of them it is written live without its shadow, with a warning.
#[test]
fn a_shadowed_blend_without_room_for_its_steps_twice_stays_live_without_its_shadow() {
    let mut doc = Document::new(400.0, 100.0);
    let keys = vec![key_square(&mut doc, 20.0, 20.0, 20.0, Color::BLACK), key_square(&mut doc, 220.0, 20.0, 20.0, Color::BLACK)];
    let mut blend = blend_of(&mut doc, keys, BlendSpec { spacing: BlendSpacing::Steps(3), ..BlendSpec::default() });
    blend.appearance.effects = vec![drop_shadow()];
    put(&mut doc, blend);
    // Three steps of four anchors.
    for (limit, shadows) in [(24, 1), (23, 0), (12, 0)] {
        let out = with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap());
        let back = crate::ai_alone(&out.program).unwrap().0;
        let [n] = back.layers[0].children().unwrap().as_slice() else { panic!("room for {limit}: {:#?}", back.layers[0]) };
        assert!(matches!(n.kind, NodeKind::Blend { .. }), "room for {limit}: {:?}", n.kind);
        assert_eq!(n.appearance.effects.len(), shadows, "room for {limit}");
        let warned = |text: &str| out.warnings.iter().any(|w| w == text);
        assert_eq!((warned(writer::EFFECTS), warned(writer::OBJECT_LIMIT)), (shadows == 0, false), "room for {limit}: {:?}", out.warnings);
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

/// `bytes` letters and spaces, in words of four letters.
fn story(bytes: usize) -> String {
    (0..bytes).map(|i| if i % 5 == 4 && i + 1 < bytes { ' ' } else { 'a' }).collect()
}

/// Point type of one black run, which the data holds as type.
fn type_of(doc: &mut Document, size: f64, text: &str) -> Node {
    text_node(doc, vectorcraft_doc::TextObject::point(Point::new(2.0, 8.0), text, style(size, Color::BLACK)))
}

/// Mirrored point type of a run of 200 bytes and a run of 800 in another color, or of the one run
/// `text`. The data holds it as its outlines.
fn mirrored(doc: &mut Document, text: Option<&str>) -> Node {
    use vectorcraft_doc::{TextObject, TextRun};
    let mut t = TextObject::point(Point::new(20.0, 40.0), text.unwrap_or_default(), style(10.0, Color::BLACK));
    t.xf *= Affine::scale_non_uniform(-1.0, 1.0);
    if text.is_none() {
        t.runs = vec![TextRun::new(story(200), style(10.0, Color::BLACK)), TextRun::new(story(800), style(10.0, BRAND))];
    }
    text_node(doc, t)
}

/// The bytes of each type object on the layers of `out` read back, and whether art was left out.
fn types_written(out: &AiEditingOutput) -> (Vec<usize>, bool) {
    let mut found = vec![];
    for layer in &crate::ai_alone(&out.program).unwrap().0.layers {
        paths(std::slice::from_ref(layer), &mut found);
    }
    let bytes = |n: &Node| match &n.kind {
        NodeKind::Text(t) => Some(t.runs.iter().map(|r| r.text.len()).sum()),
        _ => None,
    };
    (found.iter().filter_map(bytes).collect(), out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT))
}

/// Six copies of type of 1,000 bytes, in instances written as their art, fit in a limit of 6,000
/// anchors. With room for one less, the last is left out, with the warning. The document's own type,
/// of 3,000 bytes, is written each time.
#[test]
fn copies_of_long_type_stay_within_the_anchor_limit() {
    // GUARDS: type counted by the anchors of its frame alone, so copies of long type had no limit.
    let mut doc = Document::new(400.0, 100.0);
    let own = type_of(&mut doc, 10.0, &story(3000));
    put(&mut doc, own);
    let art = type_of(&mut doc, 10.0, &story(1000));
    add_symbol(&mut doc, "Tale", art);
    for i in 0..6 {
        let n = isolated(&mut doc, "Tale", 50.0 * f64::from(i));
        put(&mut doc, n);
    }
    let written = |limit: usize| types_written(&with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap()));
    let whole = vec![3000, 1000, 1000, 1000, 1000, 1000, 1000];
    assert_eq!(written(writer::MAX_COPIED_ANCHORS), (whole.clone(), false));
    assert_eq!(written(6000), (whole.clone(), false));
    assert_eq!(written(5999), (whole[..6].to_vec(), true));
    assert_eq!(written(0), (vec![3000], true));
}

/// 300 copies of a short label are all written as type, without a warning, and the limit holds more
/// than 1,300 copies of a page of 3,000 letters.
#[test]
fn hundreds_of_copies_of_a_label_are_all_written() {
    assert_eq!(writer::MAX_COPIED_ANCHORS / 3000, 1333);
    let mut doc = Document::new(400.0, 100.0);
    let art = type_of(&mut doc, 10.0, "Seat 12");
    add_symbol(&mut doc, "Seat", art);
    for i in 0..300 {
        let n = isolated(&mut doc, "Seat", f64::from(i));
        put(&mut doc, n);
    }
    assert_eq!(types_written(&export_ai_editing(&doc, &opts()).unwrap()), (vec![7; 300], false));
}

/// Type of 1,000 bytes doesn't fit in a limit of 500, and is left out without taking the room of the
/// labels of 20 bytes above it. The first copy is placed to find that out, and the others aren't.
#[test]
fn copies_of_type_that_can_not_fit_leave_the_room_to_others() {
    // GUARDS: a copy of type was placed for each instance, however little room there was.
    let mut doc = Document::new(400.0, 100.0);
    for (name, text) in [("Tale", story(1000)), ("Label", story(20))] {
        let art = type_of(&mut doc, 10.0, &text);
        add_symbol(&mut doc, name, art);
    }
    for (i, name) in ["Tale", "Tale", "Tale", "Tale", "Label", "Label"].into_iter().enumerate() {
        let n = isolated(&mut doc, name, 50.0 * i as f64);
        put(&mut doc, n);
    }
    writer::INSTANCES_PLACED.with(|c| c.set(0));
    let out = with_copied_anchors(500, || export_ai_editing(&doc, &opts()).unwrap());
    assert_eq!(types_written(&out), (vec![20, 20], true));
    assert_eq!(writer::INSTANCES_PLACED.with(std::cell::Cell::get), 3);
}

/// Copies of long type written as its outlines are written whole or not at all: with room for the
/// outlines of two and a half, two of 20 are written, though the short run of the third would fit
/// alone. The label after them is written, and so is the document's own type. Once the copies left out
/// hold as many anchors as the limit, no other is laid out.
#[test]
fn outlined_copies_of_long_type_are_whole_and_soon_not_laid_out() {
    // GUARDS: every copy past the limit was laid out and outlined, and the runs that fit were written.
    let doc = |tales: usize, labels: usize| {
        let mut doc = Document::new(400.0, 100.0);
        let own = mirrored(&mut doc, None);
        put(&mut doc, own);
        let tale = mirrored(&mut doc, None);
        add_symbol(&mut doc, "Tale", tale);
        let label = mirrored(&mut doc, Some("Hi"));
        add_symbol(&mut doc, "Label", label);
        for name in std::iter::repeat_n("Tale", tales).chain(std::iter::repeat_n("Label", labels)) {
            let n = isolated(&mut doc, name, 0.0);
            put(&mut doc, n);
        }
        doc
    };
    let written = |doc: &Document, limit: usize| {
        writer::TYPE_OUTLINED.with(|c| c.set(0));
        let out = with_copied_anchors(limit, || export_ai_editing(doc, &opts()).unwrap());
        let (anchors, left_out) = anchors_written(&out);
        (anchors.iter().sum::<usize>(), left_out, writer::TYPE_OUTLINED.with(std::cell::Cell::get))
    };
    let all = writer::MAX_COPIED_ANCHORS;
    let each = written(&doc(0, 0), all).0;
    let label = written(&doc(0, 1), all).0 - each;
    assert!(each > 4 * 800 && label > 0, "{each} anchors in a copy, {label} in a label");
    let doc = doc(20, 1);
    let (whole, left_out, laid_out) = written(&doc, all);
    assert_eq!((whole, left_out), (21 * each + label, false));
    let (cut, left_out, fewer) = written(&doc, each * 5 / 2);
    assert_eq!((cut, left_out), (3 * each + label, true));
    // Of the 20, two are written, and three are laid out and left out: each counts with all its anchors,
    // so three hold more than the limit. The long run alone would count less, and take a fourth.
    assert_eq!(laid_out - fewer, 15, "{fewer} of {laid_out} type objects laid out");
}

/// `text` on a line `length` long with Dynamic Text, placed by `xf`.
fn dynamic(doc: &mut Document, text: &str, length: f64, xf: Affine) -> Node {
    use vectorcraft_doc::{TextKind, TextObject};
    let mut t = TextObject::point(Point::ZERO, text, style(10.0, Color::BLACK));
    t.kind = TextKind::OnPath { path: shapes::line(Point::new(0.0, 40.0), Point::new(length, 40.0)), start: 0.0, end: None };
    (t.xf, t.dynamic_text) = (xf, true);
    text_node(doc, t)
}

/// Dynamic Text that is written as its outlines, mirrored or cut to a clipping object, isn't laid out
/// for its sizes. Once a copy whose outlines don't fit is left out, the 19 others, whose text alone
/// would fit, are left out without any layout.
#[test]
fn outlined_copies_of_dynamic_text_are_not_laid_out_for_their_sizes() {
    // GUARDS: Dynamic Text was laid out for every copy before the copy was checked against the limit.
    let doc = |clipped: bool| {
        let mut doc = Document::new(400.0, 100.0);
        let xf = if clipped { Affine::IDENTITY } else { Affine::translate((380.0, 0.0)) * Affine::scale_non_uniform(-1.0, 1.0) };
        let mut art = dynamic(&mut doc, &story(100).replace('a', "i"), 360.0, xf);
        if clipped {
            art = cut_by_a_group(&mut doc, &[Rect::new(0.0, 0.0, 200.0, 100.0)], art);
        }
        add_symbol(&mut doc, "Wave", art);
        for _ in 0..20 {
            let n = isolated(&mut doc, "Wave", 0.0);
            put(&mut doc, n);
        }
        doc
    };
    let written = |doc: &Document, limit: usize| {
        writer::TYPE_FITTED.with(|c| c.set(0));
        writer::TYPE_OUTLINED.with(|c| c.set(0));
        let out = with_copied_anchors(limit, || export_ai_editing(doc, &opts()).unwrap());
        let (anchors, left_out) = anchors_written(&out);
        let laid_out = (writer::TYPE_FITTED.with(std::cell::Cell::get), writer::TYPE_OUTLINED.with(std::cell::Cell::get));
        (anchors.iter().sum::<usize>(), left_out, laid_out)
    };
    let all = writer::MAX_COPIED_ANCHORS;
    let (anchors, left_out, (fitted, _)) = written(&doc(true), all);
    assert!(anchors > 0 && !left_out, "{anchors} anchors, left out: {left_out}");
    assert_eq!(fitted, 0, "clipped");
    let doc = doc(false);
    let (anchors, left_out, (fitted, whole)) = written(&doc, all);
    let each = anchors / 20;
    // Many more than the 102 that the text of a copy and its line take, and less than 32 a byte.
    assert!((900..3200).contains(&each) && !left_out, "{each} anchors in a copy, left out: {left_out}");
    assert_eq!(fitted, 0, "mirrored");
    let (anchors, left_out, (fitted, cut)) = written(&doc, each * 7 / 8);
    assert_eq!((anchors, left_out, fitted), (0, true, 0));
    assert_eq!(whole - cut, 19);
}

/// The pieces of a brush of Dynamic Text are written as type and laid out for their sizes only while
/// their text fits: with room for the 8 bytes and 2 anchors of two of them, two are.
#[test]
fn dynamic_text_without_room_is_not_laid_out_for_its_sizes() {
    // GUARDS: Dynamic Text was laid out for every piece made, whether or not the piece fit.
    let mut doc = Document::new(400.0, 100.0);
    let art = dynamic(&mut doc, "abcdefgh", 9.0, Affine::IDENTITY);
    let doc = on_large_canvas(brushed(doc, art, 1));
    let laid_out = |limit: usize| {
        writer::PIECES_MADE.with(|c| c.set(0));
        writer::TYPE_FITTED.with(|c| c.set(0));
        let out = with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap());
        let left_out = out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT);
        (writer::PIECES_MADE.with(std::cell::Cell::get), writer::TYPE_FITTED.with(std::cell::Cell::get), left_out)
    };
    let (pieces, fitted, left_out) = laid_out(writer::MAX_COPIED_ANCHORS);
    assert!(pieces > 10 && !left_out, "{pieces} pieces, left out: {left_out}");
    assert_eq!(fitted, pieces);
    let (pieces, fitted, left_out) = laid_out(25);
    assert!(pieces > 5 && left_out, "{pieces} pieces, left out: {left_out}");
    assert_eq!(fitted, 2);
}

/// Dynamic Text set at 200,000 pt, a size the data doesn't hold, is written as type at the size it is
/// drawn at. Mirrored, it can't be written as type at any size, and isn't laid out to find one.
#[test]
fn dynamic_text_of_a_size_the_data_can_not_hold_is_written_as_type() {
    let mirror = Affine::translate((380.0, 0.0)) * Affine::scale_non_uniform(-1.0, 1.0);
    for (xf, types) in [(Affine::IDENTITY, vec![8]), (mirror, vec![])] {
        let mut doc = Document::new(400.0, 100.0);
        let mut n = dynamic(&mut doc, "abcdefgh", 360.0, xf);
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        t.runs[0].style.size = 200_000.0;
        put(&mut doc, n);
        writer::TYPE_FITTED.with(|c| c.set(0));
        let out = export_ai_editing(&doc, &opts()).unwrap();
        assert_eq!(writer::TYPE_FITTED.with(std::cell::Cell::get), types.len(), "{xf:?}");
        assert_eq!(types_written(&out), (types, false), "{xf:?}");
    }
}

/// Type whose own fill over its characters doesn't fit is taken out with the story of the type in its
/// inline graphic, which was written before that fill.
#[test]
fn type_taken_out_takes_the_stories_of_its_inline_graphics() {
    // GUARDS: the story of the inline graphic's type stayed in the text document, named by no object.
    let mut doc = Document::new(400.0, 100.0);
    let word = type_of(&mut doc, 10.0, "Quill");
    add_symbol(&mut doc, "Word", word);
    let mut t = vectorcraft_doc::TextObject::point(Point::new(10.0, 40.0), "aa", style(10.0, Color::BLACK));
    t.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Word"), style(10.0, Color::BLACK)));
    let mut tale = text_node(&mut doc, t);
    let fill = AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(solid(BRAND)));
    tale.appearance = Appearance { items: vec![fill], contents_index: Some(0), ..Appearance::default() }.into();
    add_symbol(&mut doc, "Tale", tale);
    let n = isolated(&mut doc, "Tale", 0.0);
    put(&mut doc, n);
    let written = |limit: usize| {
        let out = with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap());
        let text = String::from_utf8_lossy(&out.program).replace("\r\n", "\n");
        let stories = (text_document(&text).matches("Quill").count(), text.matches("/AI11Text :").count());
        let (anchors, left_out) = anchors_written(&out);
        (anchors.iter().sum::<usize>(), stories, left_out)
    };
    let (anchors, (stories, stubs), left_out) = written(writer::MAX_COPIED_ANCHORS);
    assert!(anchors > 40 && !left_out, "{anchors} anchors, left out: {left_out}");
    assert!(stories > 0 && stories == stubs, "{stories} stories, {stubs} type objects");
    // The letters take half of the anchors and their fill the other half, so three quarters hold the
    // letters and the graphic's five bytes, but not the fill.
    let (anchors, (stories, stubs), left_out) = written(anchors * 3 / 4);
    assert_eq!((anchors, left_out), (0, true));
    assert_eq!(stories, stubs);
}

/// The story of type taken out goes with it when a symbol defined since holds no type: the graphic
/// in a line of type shows a word and an instance of a symbol of a path, which is defined there first.
#[test]
fn type_taken_out_takes_its_stories_past_a_definition_without_type() {
    // GUARDS: any symbol defined since kept the story in the text document, named by no object.
    let mut doc = Document::new(400.0, 100.0);
    let dot = polygon(&mut doc, 4);
    add_symbol(&mut doc, "Dot", dot);
    let word = type_of(&mut doc, 10.0, "Quill");
    let dot = instance(&mut doc, "Dot", Affine::IDENTITY);
    let art = group(&mut doc, vec![word, dot], false);
    add_symbol(&mut doc, "Word", art);
    let mut t = vectorcraft_doc::TextObject::point(Point::new(10.0, 40.0), "aa", style(10.0, Color::BLACK));
    t.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Word"), style(10.0, Color::BLACK)));
    let mut tale = text_node(&mut doc, t);
    let fill = AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(solid(BRAND)));
    tale.appearance = Appearance { items: vec![fill], contents_index: Some(0), ..Appearance::default() }.into();
    add_symbol(&mut doc, "Tale", tale);
    let n = isolated(&mut doc, "Tale", 0.0);
    put(&mut doc, n);
    // The stories and the type objects that name them, whether the path's symbol is defined, and
    // whether art was left out.
    let written = |limit: usize| {
        let out = with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap());
        let text = String::from_utf8_lossy(&out.program).replace("\r\n", "\n");
        let stories = (text_document(&text).matches("Quill").count(), text.matches("/AI11Text :").count());
        (stories, text.contains("(Dot)"), anchors_written(&out))
    };
    let ((stories, stubs), defined, (anchors, left_out)) = written(writer::MAX_COPIED_ANCHORS);
    assert!(stories > 0 && stories == stubs && defined && !left_out, "{stories} stories, {stubs} type objects, left out: {left_out}");
    // The letters take half of the anchors and their fill the other half, so three quarters hold the
    // letters and the graphic's five bytes, but not the fill.
    let anchors: usize = anchors.iter().sum();
    let ((stories, stubs), defined, (_, left_out)) = written(anchors * 3 / 4);
    assert!(defined && left_out, "defined: {defined}, left out: {left_out}");
    assert_eq!(stories, stubs);
}

/// Type in a pattern's tiles goes whole when the graphic in it doesn't fit: with room for the letter
/// and the graphic of two tiles and the letter of a third, two letters and two graphics are written.
#[test]
fn type_in_a_copy_goes_with_an_inline_graphic_that_does_not_fit() {
    // GUARDS: the letters stayed without their graphic.
    let mut doc = Document::new(400.0, 400.0);
    let mut badge = polygon(&mut doc, 100);
    badge.appearance = Appearance::basic(solid(BRAND), Paint::None, 0.0).into();
    add_symbol(&mut doc, "Badge", badge);
    let mut t = vectorcraft_doc::TextObject::point(Point::new(10.0, 70.0), "l", style(10.0, Color::BLACK));
    t.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Badge"), style(10.0, Color::BLACK)));
    let line = text_node(&mut doc, t);
    doc.patterns.push(vectorcraft_doc::PatternDef {
        tile: Rect::new(0.0, 0.0, 100.0, 100.0),
        tile_type: vectorcraft_doc::TileType::BrickByRow { offset: 0.0 },
        ..vectorcraft_doc::PatternDef::new("Badges", vec![Arc::new(line)])
    });
    let fill = Paint::Pattern { pattern: "Badges".into(), xf: Affine::IDENTITY };
    let filled = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 300.0)), Appearance::basic(fill, Paint::None, 0.0));
    put(&mut doc, filled);
    // The anchors of the letters' paths and of the graphics', and whether art was left out.
    let written = |limit: usize| {
        let out = as_tiles(|| with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap()));
        let (mut found, mut anchors) = (vec![], [vec![], vec![]]);
        paths(&crate::ai_alone(&out.program).unwrap().0.layers, &mut found);
        for n in &found {
            if let (Some(p), Some(Paint::Solid { color, .. })) = (n.path_data(), n.appearance.items.first().map(AppearanceItem::paint)) {
                anchors[usize::from(*color != Color::BLACK)].push(p.subpaths.iter().map(|sp| sp.anchors.len()).sum::<usize>());
            }
        }
        (anchors, anchors_written(&out).1)
    };
    let ([letters, badges], left_out) = written(writer::MAX_COPIED_ANCHORS);
    assert_eq!((letters.len(), badges.len(), left_out), (9, 9, false));
    let (letter, badge) = (letters[0], badges[0]);
    assert!(letter > 0 && badge >= 100, "a letter of {letter} anchors, a graphic of {badge}");
    let ([letters, badges], left_out) = written(2 * (letter + badge) + letter + badge / 2);
    assert_eq!((letters.len(), badges.len(), left_out), (2, 2, true));
}

/// Type whose story is longer than the data holds is written as its outlines in a copy too, and counts
/// by their anchors: a letter and a million spaces fit in a limit of 1,000.
#[test]
fn a_copy_of_a_story_too_long_for_type_counts_by_its_outlines() {
    // GUARDS: the bytes of the story, which isn't written, were counted, and the copy was left out.
    let mut doc = Document::new(400.0, 100.0);
    let art = type_of(&mut doc, 10.0, &format!("A{}", " ".repeat(crate::import::MAX_STORY)));
    add_symbol(&mut doc, "Long", art);
    let n = isolated(&mut doc, "Long", 0.0);
    put(&mut doc, n);
    let (anchors, left_out) = anchors_written(&with_copied_anchors(1000, || export_ai_editing(&doc, &opts()).unwrap()));
    assert!(anchors.iter().sum::<usize>() > 2 && !left_out, "{anchors:?}, left out: {left_out}");
}

/// Copies of type that a clipping object cuts away whole aren't laid out once as many anchors are made
/// as may be written, and aren't counted as left out.
#[test]
fn type_cut_away_is_soon_not_laid_out() {
    // GUARDS: the outlines of type cut away were made again for every copy.
    let mut doc = Document::new(400.0, 400.0);
    let mut far = type_of(&mut doc, 10.0, &story(300));
    let NodeKind::Text(t) = &mut far.kind else { panic!("type") };
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    t.cached_bounds = Some(laid.bounds);
    t.cached_ink = Some((laid.bounds, vectorcraft_effects::preview::laid_out_ink(&laid, t)));
    let art = cut_by_a_group(&mut doc, &[Rect::new(0.0, 300.0, 10.0, 310.0)], far);
    add_symbol(&mut doc, "Away", art);
    for i in 0..20 {
        let n = isolated(&mut doc, "Away", f64::from(i));
        put(&mut doc, n);
    }
    let laid_out = |limit: usize| {
        writer::TYPE_OUTLINED.with(|c| c.set(0));
        let out = with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap());
        (writer::TYPE_OUTLINED.with(std::cell::Cell::get), anchors_written(&out).1)
    };
    let (whole, left_out) = laid_out(writer::MAX_COPIED_ANCHORS);
    assert!(whole >= 20 && !left_out, "{whole} type objects laid out, left out: {left_out}");
    let (cut, left_out) = laid_out(10_000);
    assert!(cut <= 8 && !left_out, "{cut} type objects laid out, left out: {left_out}");
}

/// The tiles of a pattern made of type stop being laid out once they don't fit.
#[test]
fn tiles_of_type_are_soon_not_laid_out() {
    // GUARDS: type in a tile was laid out for every tile of the fill, whatever room there was.
    let mut doc = Document::new(400.0, 400.0);
    let lines = ["aaaaaaaaaa"; 10].join("\n");
    let art = type_of(&mut doc, 3.0, &lines);
    doc.patterns.push(vectorcraft_doc::PatternDef {
        tile: Rect::new(0.0, 0.0, 40.0, 40.0),
        tile_type: vectorcraft_doc::TileType::BrickByRow { offset: 0.5 },
        ..vectorcraft_doc::PatternDef::new("Words", vec![Arc::new(art)])
    });
    let fill = Paint::Pattern { pattern: "Words".into(), xf: Affine::IDENTITY };
    let filled = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 320.0, 320.0)), Appearance::basic(fill, Paint::None, 0.0));
    put(&mut doc, filled);
    let laid_out = |limit: usize| {
        writer::TYPE_OUTLINED.with(|c| c.set(0));
        let out = as_tiles(|| with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap()));
        (writer::TYPE_OUTLINED.with(std::cell::Cell::get), anchors_written(&out).1)
    };
    let (whole, left_out) = laid_out(writer::MAX_COPIED_ANCHORS);
    assert!(whole >= 60 && !left_out, "{whole} tiles laid out, left out: {left_out}");
    let (cut, left_out) = laid_out(3000);
    assert!((1..=20).contains(&cut) && left_out, "{cut} tiles laid out, left out: {left_out}");
}

/// Type whose Transform makes more copies than fit keeps the Transform with all of them in each instance
/// written as its symbol's art. Only its drawn look is written without them, with the warning, and the
/// art beside it and the instances after it are written: the copies are tried in the first instance
/// alone, so six of them leave room for the seventh.
#[test]
fn type_whose_copies_do_not_fit_leaves_the_rest_of_the_instances_art_in_place() {
    let mut doc = Document::new(800.0, 100.0);
    let mut copied = type_of(&mut doc, 12.0, "Hi");
    copied.appearance.effects = vec![fx("distort.transform", serde_json::json!({"moveH": 1.0, "copies": 100}))];
    let beside = square(&mut doc, Rect::new(0.0, 20.0, 10.0, 30.0), SKY);
    let art = group(&mut doc, vec![copied, beside], false);
    add_symbol(&mut doc, "Copied", art);
    let plain = square(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0), SKY);
    add_symbol(&mut doc, "Plain", plain);
    for i in 0..7 {
        let n = isolated(&mut doc, if i < 6 { "Copied" } else { "Plain" }, f64::from(i) * 100.0);
        put(&mut doc, n);
    }
    let out = with_copied_anchors(1000, || export_ai_editing(&doc, &opts()).unwrap());
    assert!(out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT), "{:?}", out.warnings);
    let back = crate::ai_alone(&out.program).unwrap().0;
    let held: Vec<usize> = back.layers[0]
        .children()
        .unwrap()
        .iter()
        .map(|n| {
            let mut all = vec![];
            paths(std::slice::from_ref(n), &mut all);
            all.len()
        })
        .collect();
    assert_eq!(held, [2, 2, 2, 2, 2, 2, 1], "the type and the square beside it, then the plain square");
    let copies: Vec<Option<f64>> = leaves(&out)
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::Text(_)))
        .map(|n| n.appearance.effects.iter().find(|e| e.id == "distort.transform").and_then(|e| e.params["copies"].as_f64()))
        .collect();
    assert_eq!(copies, [Some(100.0); 6], "the type keeps its Transform");

    let drawn_subpaths = |out: &AiEditingOutput| {
        let text = String::from_utf8_lossy(&out.program);
        // Symbol definitions are in the setup, and the live objects in the layers' looks use `%_` lines.
        let layers = text.split_once("%%EndSetup").unwrap().1;
        layers.lines().filter(|line| !line.starts_with('%') && line.ends_with(" m")).count()
    };
    let art = Arc::make_mut(&mut doc.symbols[0].art);
    let text = Arc::make_mut(&mut art.children_mut().unwrap()[0]);
    text.appearance.effects[0].params["copies"] = serde_json::json!(0);
    let no_copies = with_copied_anchors(1000, || export_ai_editing(&doc, &opts()).unwrap());
    let drawn = drawn_subpaths(&out);
    assert!(drawn > 7, "outlines beside the seven squares: {drawn}");
    assert_eq!(drawn, drawn_subpaths(&no_copies), "each instance draws one set of type outlines");
}

/// The pieces of a brush made of type count by their text: with room for one byte, no more than two of
/// 8 bytes are made for five strokes on a large canvas, where each is written as its pieces alone.
#[test]
fn pieces_of_a_brush_of_type_without_room_are_not_made() {
    // GUARDS: a brush of type held no anchors, so its pieces had the room for objects alone.
    let mut doc = Document::new(400.0, 100.0);
    let art = type_of(&mut doc, 1.0, "abcdefgh");
    let doc = on_large_canvas(brushed(doc, art, 5));
    let made = |limit: usize| {
        writer::PIECES_MADE.with(|c| c.set(0));
        let out = with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap());
        (writer::PIECES_MADE.with(std::cell::Cell::get), out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT))
    };
    let (whole, left_out) = made(writer::MAX_COPIED_ANCHORS);
    assert!(whole > 30 && !left_out, "{whole} pieces, left out: {left_out}");
    let (cut, left_out) = made(1);
    assert!((1..=2).contains(&cut) && left_out, "{cut} pieces, left out: {left_out}");
}

/// An instance with a live effect that is written without its style, because no style holds the effect
/// or its opacity mask doesn't fit within the object limit, leaves the copy after it as much room as an
/// instance of a symbol with a short name does.
#[test]
fn an_instance_written_without_its_style_leaves_the_room_of_its_symbols_name() {
    // GUARDS: the length of the symbol's name stayed charged once the style was not written.
    const LONG: usize = 50;
    let make = |name: &str, effect: vectorcraft_doc::Effect| {
        let mut doc = Document::new(400.0, 100.0);
        let square = polygon(&mut doc, 4);
        let art = group(&mut doc, vec![square], false);
        add_symbol(&mut doc, name, art);
        let leaf = polygon(&mut doc, 100);
        add_symbol(&mut doc, "Leaf", leaf);
        let mut n = with_effects(instance(&mut doc, name, Affine::translate((50.0, 0.0))), &[effect]);
        let mask = (0..4).map(|_| polygon(&mut doc, 4)).collect();
        n.extras_mut().mask = Some(Box::new(OpacityMask::new(group(&mut doc, mask, false), false)));
        put(&mut doc, n);
        let after = isolated(&mut doc, "Leaf", 0.0);
        put(&mut doc, after);
        doc
    };
    let long = "L".repeat(writer::SHORT_TEXT + LONG);
    for (effect, objects) in
        [(fx("warp.arc", serde_json::json!({"bend": 30.0})), false), (fx("stylize.roundCorners", serde_json::json!({"radius": 3.0})), true)]
    {
        let docs = ["Short", &long].map(|name| make(name, effect.clone()));
        let all = crate::import::objects_read(&export_ai_editing(&docs[0], &opts()).unwrap().program).unwrap();
        // Whether the instance has a style, and whether the copy after it is written whole.
        let written = |doc: &Document, max: usize, limit: usize| {
            let out = with_copied_anchors(limit, || export_within(doc, &opts(), max).unwrap());
            let styled = String::from_utf8_lossy(&out.program).contains("(Anon 1) XW");
            (styled, anchors_written(&out).0.contains(&100))
        };
        let mut seen = 0;
        for max in if objects { 1..all } else { all..all + 1 } {
            let Some(least) = (100..100 + LONG).find(|&limit| written(&docs[0], max, limit) == (false, true)) else { continue };
            // The symbol's name has room before the copy.
            assert_eq!(written(&docs[1], max, least), (false, true), "{}, room for {max} objects and {least} anchors", effect.id);
            seen += 1;
        }
        assert!(seen > 0, "{}: the copy fits where the instance has no style", effect.id);
    }
}

/// Type in the art of an instance that a Transform moves is written as its outlines, with the limit's
/// warning, where the long name of its graphic style doesn't fit and they do. Without room for the
/// outlines, the copy goes.
#[test]
fn type_in_an_instances_art_is_its_outlines_without_room_for_its_styles_name() {
    let mut doc = Document::new(400.0, 100.0);
    let mut ring = label(&mut doc, 20.0, 50.0, "Ring");
    let offset = fx("path.offsetPath", serde_json::json!({"offset": 3.0}));
    let fill = FillLayer { effects: vec![offset], ..FillLayer::new(solid(SKY)) };
    let look = Appearance { items: vec![AppearanceItem::Fill(fill)], effects: vec![], contents_index: Some(1) };
    ring.appearance = look.clone().into();
    let mut style = vectorcraft_doc::GraphicStyle::new("S".repeat(1000), look);
    style.id = 40;
    doc.graphic_styles.push(style);
    ring.extras_mut().graphic_style = Some(40);
    let art = group(&mut doc, vec![ring], false);
    add_symbol(&mut doc, "Leaf", art);
    let moved = fx("distort.transform", serde_json::json!({"copies": 0, "moveH": 10.0}));
    let n = with_effects(instance(&mut doc, "Leaf", Affine::translate((50.0, 0.0))), &[moved]);
    put(&mut doc, n);
    // The type objects written, whether there are paths, and whether the limit's warning is given.
    let written = |limit: usize| {
        let out = with_copied_anchors(limit, || export_ai_editing(&doc, &opts()).unwrap());
        let found = leaves(&out);
        let typed = found.iter().filter(|n| matches!(n.kind, NodeKind::Text(_))).count();
        (typed, found.iter().any(|n| n.path_data().is_some()), out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT))
    };
    assert_eq!(written(writer::MAX_COPIED_ANCHORS), (1, false, false));
    assert_eq!(written(900), (0, true, true));
    assert_eq!(written(1), (0, false, true));
}

/// Baking copies short names in place of long ones, each of which stands for the name of the object it
/// was copied from. An object can't have such a name of its own.
#[test]
fn effects_copy_short_names_in_place_of_long_ones() {
    let name = "N".repeat(1000);
    let doc = named_copies("effect", &name);
    let (short, stand_ins) = writer::without_long_names(&doc);
    let mut copies = vec![];
    paths(&baked(&short).unwrap().layers, &mut copies);
    let names: Vec<String> = copies.into_iter().filter_map(|n| n.name).collect();
    assert!(names.len() >= 4, "{} named objects", names.len());
    for short in &names {
        assert!(short.len() <= writer::SHORT_TEXT, "{} bytes", short.len());
        assert_eq!(stand_ins.long(short).map(|long| &**long), Some(name.as_str()));
    }
    assert!(stand_ins.long("\u{1}0").is_none());
}

/// Two symbols with art of the same long name still have the same art with short names, so that a copy of
/// a symbol made for a save is told to be alike.
#[test]
fn one_short_name_stands_for_a_long_name_everywhere() {
    let mut doc = Document::new(400.0, 100.0);
    let leaf = named(polygon(&mut doc, 4), &"N".repeat(1000));
    let other = named(polygon(&mut doc, 4), &"M".repeat(1000));
    add_symbol(&mut doc, "Leaf", leaf.clone());
    add_symbol(&mut doc, "Leaf read", leaf);
    add_symbol(&mut doc, "Tree", other);
    let (short, _) = writer::without_long_names(&doc);
    let [leaf, copy, tree] = [0, 1, 2].map(|i| short.symbols[i].art.name.clone());
    assert!(leaf.as_ref().is_some_and(|name| name.len() <= writer::SHORT_TEXT), "{leaf:?}");
    assert_eq!(leaf, copy);
    assert_ne!(leaf, tree);
}

/// The source of a Repeater with a template keeps its long name, which its areas are found by. Without
/// one, a short name stands for it.
#[test]
fn a_source_of_a_repeater_with_a_template_keeps_its_long_name() {
    use vectorcraft_doc::repeater_template::{RepeaterTemplate, TemplateArea};
    let name = "N".repeat(1000);
    for with_template in [false, true] {
        let mut doc = Document::new(400.0, 300.0);
        let leaf = named(square(&mut doc, Rect::new(10.0, 10.0, 30.0, 30.0), Color::BLACK), &name);
        let boundary = square(&mut doc, Rect::new(0.0, 0.0, 200.0, 200.0), Color::BLACK);
        let mut n = distorted_repeater(&mut doc, leaf, boundary);
        let area = TemplateArea { name: name.clone(), bounds: Rect::new(0.0, 0.0, 20.0, 20.0) };
        let NodeKind::Repeat(repeat) = &mut n.kind else { panic!("a repeat") };
        let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
        grid.template = RepeaterTemplate::new(vec![area]).filter(|_| with_template).map(Box::new);
        assert_eq!(grid.template.is_some(), with_template);
        put(&mut doc, n);
        let (short, stand_ins) = writer::without_long_names(&doc);
        let source = &short.layers[0].children().unwrap()[0].children().unwrap()[0];
        let held = source.name.as_deref().unwrap();
        assert_eq!(held == name, with_template);
        assert_eq!(stand_ins.long(held).is_some(), !with_template);
    }
}
