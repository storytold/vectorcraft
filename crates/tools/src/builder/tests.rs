use super::*;
use crate::testutil::*;
use craft_geom::shapes;
use vectorcraft_doc::{Appearance, Selection};

fn two_rects() -> (Document, NodeId, NodeId) {
    two_rects_at(0.0)
}

/// Squares A (`x`..`x`+100) and B (`x`+50..`x`+150), 100 pt tall, overlapping by half.
fn two_rects_at(x: f64) -> (Document, NodeId, NodeId) {
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let a = d.alloc_id();
    d.insert(Some(l), 0, Node::path(a, shapes::rectangle(Rect::new(x, 0.0, x + 100.0, 100.0)), Appearance::default_art())).unwrap();
    let b = d.alloc_id();
    d.insert(Some(l), 1, Node::path(b, shapes::rectangle(Rect::new(x + 50.0, 0.0, x + 150.0, 100.0)), Appearance::default_art())).unwrap();
    (d, a, b)
}

fn ev(kind: PointerKind, x: f64, y: f64) -> PointerEvent {
    PointerEvent::new(kind, x, y)
}

#[test]
fn shape_builder_hover_highlights_region() {
    let (d, a, b) = two_rects();
    let mut s = Selection::default();
    s.set([a, b]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    assert!(t.pointer(&cx, &ev(PointerKind::Move, 75.0, 50.0)).is_empty());
    let ov = t.overlays(&cx);
    assert_eq!(ov.len(), 2);
    let Overlay::Path { path, .. } = &ov[1] else { panic!() };
    let bb = path.bounding_box();
    assert!((bb.x0 - 50.0).abs() < 1e-6 && (bb.x1 - 100.0).abs() < 1e-6, "{bb:?}");
    t.pointer(&cx, &ev(PointerKind::Move, 400.0, 400.0));
    assert!(t.overlays(&cx).is_empty());
}

#[test]
fn shape_builder_drag_emits_merge() {
    let (d, a, b) = two_rects();
    let mut s = Selection::default();
    s.set([b, a]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, 25.0, 50.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 75.0, 50.0));
    assert_eq!(t.touched.regions.len(), 2);
    assert!(t.busy());
    let acts = t.pointer(&cx, &ev(PointerKind::Up, 75.0, 50.0));
    let Action::Exec(id, v) = &acts[0] else { panic!("{acts:?}") };
    assert_eq!(id, "shapeBuilder.merge");
    assert_eq!(v["erase"], false);
    assert_eq!(v["ids"], json!([a.0, b.0]), "sorted back to front");
    assert!(v["points"].as_array().unwrap().len() >= 2);
}

/// Escape during a merge drag, an Alt erase drag or a Shift marquee cancels it: the tool takes
/// the key, nothing stays highlighted, and the release merges and deletes nothing. Enter leaves
/// the drag alone, and with no drag Escape is not the tool's.
#[test]
fn escape_cancels_a_shape_builder_drag() {
    let (d, a, b) = two_rects();
    let mut s = Selection::default();
    s.set([a, b]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let alt = Mods { alt: true, ..Mods::default() };
    let shift = Mods { shift: true, ..Mods::default() };
    for (what, mods) in [("merge", Mods::default()), ("erase", alt), ("marquee", shift)] {
        let mut t = ShapeBuilderTool::default();
        t.pointer(&cx, &ev(PointerKind::Down, 25.0, 50.0).with_mods(mods));
        t.pointer(&cx, &ev(PointerKind::Drag, 75.0, 60.0).with_mods(mods));
        assert!(!t.touched.is_empty(), "{what}");
        assert!(t.key(&cx, ToolKey::Enter, Mods::default()).is_empty(), "{what}: Enter leaves the drag alone");
        assert!(t.busy(), "{what}");
        assert!(t.claims_key(&cx, ToolKey::Escape), "{what}: Escape is the tool's during the drag");
        assert!(t.key(&cx, ToolKey::Escape, Mods::default()).is_empty(), "{what}: no interaction began, so none is canceled");
        assert!(!t.busy(), "{what}");
        assert!(t.overlays(&cx).is_empty(), "{what}: nothing stays highlighted");
        assert!(t.pointer(&cx, &ev(PointerKind::Drag, 125.0, 70.0).with_mods(mods)).is_empty(), "{what}");
        assert!(t.pointer(&cx, &ev(PointerKind::Up, 125.0, 70.0).with_mods(mods)).is_empty(), "{what}: the release merges nothing");
        assert!(!t.claims_key(&cx, ToolKey::Escape), "{what}: with no drag, Escape is not the tool's");
        // The next drag merges as before.
        t.pointer(&cx, &ev(PointerKind::Down, 25.0, 50.0));
        t.pointer(&cx, &ev(PointerKind::Drag, 75.0, 50.0));
        let acts = t.pointer(&cx, &ev(PointerKind::Up, 75.0, 50.0));
        assert!(matches!(acts.as_slice(), [Action::Exec(id, _)] if id == "shapeBuilder.merge"), "{what}: {acts:?}");
    }
}

#[test]
fn shape_builder_rebuilds_its_map_for_a_new_revision_at_the_same_address() {
    let (mut d, a, b) = two_rects();
    let mut s = Selection::default();
    s.set([a, b]);
    let p = paint();
    let mut t = ShapeBuilderTool::default();
    let cx1 = ToolContext { revision: (1, 1), ..cx(&d, &s, &p) };
    t.pointer(&cx1, &ev(PointerKind::Move, 75.0, 50.0));
    // A later revision of the document, with the squares 300 pt to the right, at the same address.
    d = two_rects_at(300.0).0;
    let cx2 = ToolContext { revision: (1, 2), ..cx(&d, &s, &p) };
    t.pointer(&cx2, &ev(PointerKind::Down, 325.0, 50.0));
    t.pointer(&cx2, &ev(PointerKind::Drag, 375.0, 50.0));
    let acts = t.pointer(&cx2, &ev(PointerKind::Up, 375.0, 50.0));
    assert!(matches!(acts.as_slice(), [Action::Exec(id, _)] if id == "shapeBuilder.merge"), "{acts:?}");
}

#[test]
fn shape_builder_builds_its_map_once_for_hover_alt_hover_and_a_merge() {
    let (d, s) = corner_rects();
    let p = paint();
    let mut t = ShapeBuilderTool::default();
    let alt = Mods { alt: true, ..Default::default() };
    let cx1 = ToolContext { revision: (1, 1), ..cx(&d, &s, &p) };
    t.pointer(&cx1, &ev(PointerKind::Move, 101.0, 75.0));
    assert!(matches!(t.hover, Some(Hit::Region(_))), "{:?}", t.hover);
    // Alt hovering over an edge uses the same map.
    t.pointer(&cx1, &ev(PointerKind::Move, 101.0, 75.0).with_mods(alt));
    assert!(matches!(t.hover, Some(Hit::Edge(_))), "{:?}", t.hover);
    assert_eq!(t.cache.builds, 1, "a hover then an Alt hover");
    t.pointer(&cx1, &ev(PointerKind::Down, 25.0, 25.0));
    t.pointer(&cx1, &ev(PointerKind::Drag, 75.0, 75.0));
    let acts = t.pointer(&cx1, &ev(PointerKind::Up, 75.0, 75.0));
    assert!(matches!(acts.as_slice(), [Action::Exec(id, _)] if id == "shapeBuilder.merge"), "{acts:?}");
    // The merge left the document as it was (it failed, say): the map still fits it.
    t.pointer(&cx1, &ev(PointerKind::Move, 75.0, 75.0));
    assert_eq!(t.cache.builds, 1, "a hover after a merge that changed nothing");
    // A new revision of the same art (a view setting, a preference) keeps the map.
    let cx2 = ToolContext { revision: (1, 2), ..cx(&d, &s, &p) };
    t.pointer(&cx2, &ev(PointerKind::Move, 75.0, 75.0));
    assert_eq!(t.cache.builds, 1, "a hover on a new revision of the same art");
    assert!(matches!(t.hover, Some(Hit::Region(_))), "{:?}", t.hover);
    // The same objects, one of them moved.
    let mut moved = d.clone();
    let second = s.objects[1];
    moved.node_mut(second).unwrap().transform(craft_geom::Affine::translate((10.0, 0.0)), false);
    let cx3 = ToolContext { revision: (1, 3), ..cx(&moved, &s, &p) };
    t.pointer(&cx3, &ev(PointerKind::Move, 75.0, 75.0));
    assert_eq!(t.cache.builds, 2, "a hover on a new revision of other art");
}

/// A row of `n` selected squares 20 pt wide, each overlapping the next by half: 4 segments each.
fn square_row(n: usize) -> (Document, Selection) {
    square_row_at(n, 0.0)
}

/// [`square_row`] with the squares' tops at `y`: the same objects, moved.
fn square_row_at(n: usize, y: f64) -> (Document, Selection) {
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let mut s = Selection::default();
    for k in 0..n {
        let x = k as f64 * 10.0;
        let id = d.alloc_id();
        d.insert(Some(l), k, Node::path(id, shapes::rectangle(Rect::new(x, y, x + 20.0, y + 20.0)), Appearance::default_art())).unwrap();
        s.add(id);
    }
    (d, s)
}

/// Polls `t`, as the desktop app does each frame, until it stops waiting.
fn poll_until_ready(t: &mut dyn Tool, cx: &ToolContext) {
    poll_actions(t, cx);
}

#[test]
fn shape_builder_hover_builds_a_large_map_on_another_thread() {
    let (d, s) = square_row(40);
    let p = paint();
    let mut t = ShapeBuilderTool::default();
    let cx1 = ToolContext { revision: (1, 1), ..cx(&d, &s, &p) };
    let hover = ev(PointerKind::Move, 15.0, 10.0);
    t.pointer(&cx1, &hover);
    assert_eq!(t.cache.builds, 0, "the first hover returns before the map is built");
    assert!(t.waiting() && t.hover.is_none() && t.overlays(&cx1).is_empty(), "{:?}", t.hover);
    poll_until_ready(&mut t, &cx1);
    assert!(matches!(t.hover, Some(Hit::Region(_))), "{:?}", t.hover);
    assert_eq!((t.cache.builds, t.cache.background), (1, 1));
    assert_eq!(t.overlays(&cx1).len(), 2, "the region's hatch and outline");
    // A new revision while the map of the one before it is being built: only the newer one's
    // map is used. Each revision moves the squares down 1 pt.
    let rows: Vec<Document> = (0..7).map(|k| square_row_at(40, f64::from(k)).0).collect();
    let cx2 = ToolContext { revision: (1, 2), ..cx(&rows[2], &s, &p) };
    let cx3 = ToolContext { revision: (1, 3), ..cx(&rows[3], &s, &p) };
    t.pointer(&cx2, &hover);
    t.pointer(&cx3, &hover);
    poll_until_ready(&mut t, &cx3);
    assert!(matches!(t.hover, Some(Hit::Region(_))), "{:?}", t.hover);
    assert_eq!((t.cache.builds, t.cache.background), (3, 3), "the earlier revision's map, then the newer one's");
    assert_eq!(t.cache.key.as_ref().map(|k| k.1), Some((1, 3)));
    // A host without frames waits for the map.
    let cx4 = ToolContext { revision: (1, 4), ..cx(&rows[4], &s, &p) };
    t.pointer(&cx4, &hover);
    assert!(t.waiting() && t.hover.is_none());
    t.poll(&cx4, true);
    assert!(!t.waiting());
    assert!(matches!(t.hover, Some(Hit::Region(_))), "{:?}", t.hover);
    assert_eq!((t.cache.builds, t.cache.background), (4, 4));
    // A drag while the map is being built is replayed once it is there, and merges (on
    // another thread, see `shape_builder_merges_a_large_selection_on_another_thread` and
    // `shape_builder_gesture_waits_for_the_map_without_holding_the_caller`).
    let cx5 = ToolContext { revision: (1, 5), ..cx(&rows[5], &s, &p) };
    t.pointer(&cx5, &hover);
    t.pointer(&cx5, &ev(PointerKind::Down, 15.0, 10.0));
    t.pointer(&cx5, &ev(PointerKind::Drag, 35.0, 10.0));
    assert!(t.pointer(&cx5, &ev(PointerKind::Up, 35.0, 10.0)).is_empty());
    let acts = t.poll(&cx5, true);
    assert_eq!((t.cache.builds, t.cache.background), (5, 5));
    assert!(matches!(acts.as_slice(), [Action::Exec(id, _)] if id == "shapeBuilder.merge"), "{acts:?}");
    assert!(!t.waiting());
    // Changing an option forgets a map being built with the old one.
    let cx6 = ToolContext { revision: (1, 6), ..cx(&rows[6], &s, &p) };
    t.pointer(&cx6, &hover);
    t.set_option("gapDetection", &json!(true));
    assert!(!t.waiting());
}

/// How long [`poll_actions`] waits for a map build or merge to finish before it fails.
const BACKGROUND_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// Polls `t` until it stops waiting, as the desktop app does each frame, and returns the
/// actions the polls gave. A poll that leaves it waiting is followed by the next one once
/// another map build or merge has finished, since the one it waits on had not finished before
/// that poll.
fn poll_actions(t: &mut dyn Tool, cx: &ToolContext) -> Vec<Action> {
    let finished = background_finished();
    let mut acts = vec![];
    while t.waiting() {
        let seen = finished.seen();
        acts.extend(t.poll(cx, false));
        if t.waiting() {
            assert!(finished.more_than(seen, BACKGROUND_WAIT), "the tool is still waiting, and no map build or merge finished");
        }
    }
    acts
}

/// A Shape Builder over `square_row(40)` (160 segments) that has merged nothing, with its map,
/// after a click at (15, 10) that started a merge on another thread.
fn clicked_row(cx: &ToolContext) -> ShapeBuilderTool {
    let mut t = ShapeBuilderTool::default();
    t.pointer(cx, &ev(PointerKind::Move, 15.0, 10.0));
    poll_until_ready(&mut t, cx);
    t.pointer(cx, &ev(PointerKind::Down, 15.0, 10.0));
    assert!(t.pointer(cx, &ev(PointerKind::Up, 15.0, 10.0)).is_empty(), "the release returns before the merge is computed");
    assert!(t.waiting() && t.editing());
    t
}

#[test]
fn shape_builder_merges_a_large_selection_on_another_thread() {
    let (d, s) = square_row(40);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let computed = merges_computed();
    let mut t = clicked_row(&cx);
    assert_eq!(t.cursor(&cx, Point::new(15.0, 10.0), Mods::default()), Cursor::Busy);
    assert_eq!(t.overlays(&cx).len(), 2, "the clicked region's hatch and outline stay");
    // A press while the merge is being computed starts no gesture.
    assert!(t.pointer(&cx, &ev(PointerKind::Down, 35.0, 10.0)).is_empty());
    assert!(!t.busy());
    assert!(t.pointer(&cx, &ev(PointerKind::Up, 35.0, 10.0)).is_empty());
    let acts = poll_actions(&mut t, &cx);
    assert_eq!(merges_computed(), computed, "the merge was computed on another thread");
    let [Action::Exec(id, params)] = acts.as_slice() else { panic!("{acts:?}") };
    assert_eq!((id.as_str(), &params["points"]), ("shapeBuilder.merge", &json!([[15.0, 10.0]])));
    assert!(!t.waiting() && !t.editing());
    assert_eq!(t.cursor(&cx, Point::new(15.0, 10.0), Mods::default()), Cursor::ShapeBuilder);
    let m = t.shape_builder_merge().expect("the merge the command takes");
    assert!(Arc::ptr_eq(&m.map, &t.cache.built.map));
    assert_eq!((m.touched.regions.len(), m.touched.lines.len(), m.touched.edges.len()), (1, 0, 0));
    assert!(!m.parts.geometry.union.is_empty());
    assert_eq!(m.parts.geometry, merge_geometry(&m.map, &m.touched, m.how.gap, &m.parts.inputs));
    assert_eq!(m.parts.geometry.rests.iter().flatten().count(), 2, "the two squares over the region change");
    // The style and the place of the front-most square under the click.
    assert_eq!((m.parts.style, m.parts.place, m.parts.clip_look), (Some(1), Some(1), None));
    // The next event lets it go.
    t.pointer(&cx, &ev(PointerKind::Move, 15.0, 10.0));
    assert!(t.shape_builder_merge().is_none());
}

/// Three selected squares, as [`square_row`] has them, in a clip group whose clipping path is a group.
fn squares_clipped_by_a_group() -> (Document, Selection) {
    let (mut d, _) = square_row(3);
    let l = d.layers[0].id;
    let outline = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 15.0)), Appearance::default());
    let mask = Node::group(d.alloc_id(), vec![Arc::new(outline)]);
    let mut children = vec![Arc::new(mask)];
    children.append(d.node_mut(l).unwrap().children_mut().unwrap());
    let clip = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
    let mut s = Selection::default();
    s.set([clip.id]);
    d.insert(Some(l), 0, clip).unwrap();
    (d, s)
}

fn art_reads() -> usize {
    super::source::READS.with(std::cell::Cell::get)
}

/// The Shape Builder reads a large selection, and one clipped by a group, on another thread for its hover,
/// its press, its release and its merge.
#[test]
fn shape_builder_reads_no_large_art_on_the_calling_thread() {
    for (what, (d, s)) in [("large", square_row(40)), ("clipped by a group", squares_clipped_by_a_group())] {
        let p = paint();
        let cx = cx(&d, &s, &p);
        let reads = art_reads();
        let mut t = ShapeBuilderTool::default();
        t.pointer(&cx, &ev(PointerKind::Move, 15.0, 10.0));
        assert!(t.waiting(), "{what}");
        assert!(t.pointer(&cx, &ev(PointerKind::Down, 15.0, 10.0)).is_empty(), "{what}");
        assert!(t.pointer(&cx, &ev(PointerKind::Up, 15.0, 10.0)).is_empty(), "{what}");
        let acts = poll_actions(&mut t, &cx);
        assert!(matches!(acts.as_slice(), [Action::Exec(id, _)] if id == "shapeBuilder.merge"), "{what}: {acts:?}");
        let merge = t.shape_builder_merge().expect("the merge the command takes");
        assert_eq!(merge.parts.style, merge.parts.place, "{what}");
        let roots = sorted_roots(&d, &s.objects);
        let leaves = merge.art.leaves_in(&d, &roots, true).expect("the art was read").len();
        assert_eq!(leaves, merge.map.shapes.len(), "{what}");
        assert_eq!(merge.art.leaves_in(&d, &roots, false).map(|l| l.len()), None, "{what}: with other options");
        assert_eq!(art_reads(), reads, "{what}");
    }
}

/// Escape drops a click made while another thread reads the art, before that thread is done, and the tool goes
/// on answering meanwhile.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn escape_drops_a_gesture_while_its_art_is_read() {
    let (d, s) = squares_clipped_by_a_group();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut gate = testing::pause_next_map().unwrap();
    let mut t = ShapeBuilderTool::default();
    t.pointer(&cx, &ev(PointerKind::Move, 15.0, 10.0));
    gate.wait_started().unwrap();
    assert!(t.pointer(&cx, &ev(PointerKind::Down, 15.0, 10.0)).is_empty());
    assert!(t.pointer(&cx, &ev(PointerKind::Up, 15.0, 10.0)).is_empty());
    assert!(t.editing() && t.poll(&cx, false).is_empty());
    assert_eq!(t.cursor(&cx, Point::new(15.0, 10.0), Mods::default()), Cursor::Busy);
    assert!(t.claims_key(&cx, ToolKey::Escape));
    // What the app does for the key over a released gesture.
    assert!(t.cancel_edit() && !t.editing());
    t.pointer(&cx, &ev(PointerKind::Move, 16.0, 10.0));
    gate.release();
    assert!(poll_actions(&mut t, &cx).is_empty(), "the dropped click merges nothing");
    assert!(t.shape_builder_merge().is_none());
    assert_eq!((t.hover, t.cache.builds), (Some(Hit::Region(0)), 1), "the map is there for the next gesture");
}

/// An edit elsewhere in the document keeps the map of a large selection without reading it. A new color of a
/// selected object has the art read, on another thread, and keeps the map too.
#[test]
fn edits_that_change_no_input_keep_a_large_map() {
    let (d, s) = square_row(40);
    let p = paint();
    let cx1 = ToolContext { revision: (1, 1), ..cx(&d, &s, &p) };
    let hover = ev(PointerKind::Move, 15.0, 10.0);
    let reads = art_reads();
    let mut t = ShapeBuilderTool::default();
    t.pointer(&cx1, &hover);
    poll_until_ready(&mut t, &cx1);
    let map = Arc::clone(&t.cache.built.map);
    let mut added = d.clone();
    let other = Node::path(added.alloc_id(), shapes::rectangle(Rect::new(0.0, 300.0, 50.0, 350.0)), Appearance::default_art());
    added.insert(Some(d.layers[0].id), 0, other).unwrap();
    let cx2 = ToolContext { revision: (1, 2), ..cx(&added, &s, &p) };
    t.pointer(&cx2, &hover);
    assert!(!t.waiting() && Arc::ptr_eq(&t.cache.built.map, &map));
    let mut colored = added.clone();
    colored.node_mut(s.objects[0]).unwrap().appearance.set_fill(Paint::solid(vectorcraft_color::Color::BLACK));
    let cx3 = ToolContext { revision: (1, 3), ..cx(&colored, &s, &p) };
    t.pointer(&cx3, &hover);
    assert!(t.waiting());
    poll_until_ready(&mut t, &cx3);
    assert!(Arc::ptr_eq(&t.cache.built.map, &map));
    assert_eq!((t.cache.builds, t.cache.background, art_reads() - reads), (1, 2, 0));
}

/// A change of the fonts, plug-ins or placed files, without an edit, has the next hover read art again that a
/// group clips, as such a clipping path can depend on them, and art of a document with a locked artboard, as
/// what is on it can. Until then nothing is highlighted. Other art keeps its map.
#[test]
fn a_change_outside_the_document_reads_the_art_that_depends_on_it_again() {
    let _held = hold_outside_inputs();
    let p = paint();
    let hover = ev(PointerKind::Move, 15.0, 10.0);
    let mut beside_a_locked_artboard = square_row(40);
    let mut locked = beside_a_locked_artboard.0.artboards[0].clone();
    (locked.id, locked.rect, locked.locked) = (locked.id + 1, Rect::new(1000.0, 0.0, 1500.0, 500.0), true);
    beside_a_locked_artboard.0.artboards.push(locked);
    let cases = [
        ("plain", square_row(40), false),
        ("clipped by a group", squares_clipped_by_a_group(), true),
        ("beside a locked artboard", beside_a_locked_artboard, true),
    ];
    for (what, (d, s), again) in cases {
        let cx = cx(&d, &s, &p);
        let mut t = ShapeBuilderTool::default();
        HELD_OUTSIDE_INPUTS.set(Some((1, 0)));
        t.pointer(&cx, &hover);
        poll_until_ready(&mut t, &cx);
        assert!(!t.overlays(&cx).is_empty() && t.cache.background == 1, "{what}");
        HELD_OUTSIDE_INPUTS.set(Some((2, 0)));
        assert_eq!(t.overlays(&cx).is_empty(), again, "{what}: before the pointer moves");
        t.pointer(&cx, &hover);
        assert_eq!(t.waiting(), again, "{what}");
        poll_until_ready(&mut t, &cx);
        assert_eq!(t.cache.background, if again { 2 } else { 1 }, "{what}");
        assert!(!t.overlays(&cx).is_empty(), "{what}: with the art as it is now");
    }
}

/// The Live Paint Bucket's outline of a region, and its cursor, go with the region map when the fonts,
/// plug-ins or placed files change, and come back once the pointer moves.
#[test]
fn a_change_outside_the_document_takes_the_bucket_highlight_away() {
    let _held = hold_outside_inputs();
    let (d, s) = squares_clipped_by_a_group();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = LivePaintBucketTool::default();
    t.set_option("cursorSwatchPreview", &json!(false));
    let mut shown = |inputs: u64, moves: bool| {
        HELD_OUTSIDE_INPUTS.set(Some((inputs, 0)));
        if moves {
            t.pointer(&cx, &ev(PointerKind::Move, 15.0, 10.0));
            poll_until_ready(&mut t, &cx);
        }
        (t.overlays(&cx).len(), t.cursor(&cx, Point::new(15.0, 10.0), Mods::default()))
    };
    let highlighted = (1, Cursor::LivePaintBucketFace);
    assert_eq!([shown(1, true), shown(2, false), shown(2, true)], [highlighted, (0, Cursor::LivePaintBucket), highlighted]);
}

/// A drag keeps its map through release when the outside inputs change.
#[test]
fn a_drag_keeps_its_map_when_outside_inputs_change() {
    let _held = hold_outside_inputs();
    let (d, s) = squares_clipped_by_a_group();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    HELD_OUTSIDE_INPUTS.set(Some((1, 0)));
    t.pointer(&cx, &ev(PointerKind::Move, 5.0, 10.0));
    poll_until_ready(&mut t, &cx);
    let map = Arc::clone(&t.cache.built.map);
    let reads = art_reads();

    t.pointer(&cx, &ev(PointerKind::Down, 5.0, 10.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 15.0, 10.0));
    HELD_OUTSIDE_INPUTS.set(Some((2, 0)));
    t.pointer(&cx, &ev(PointerKind::Drag, 25.0, 10.0));
    assert!(Arc::ptr_eq(&t.cache.built.map, &map));
    let acts = t.pointer(&cx, &ev(PointerKind::Up, 25.0, 10.0));
    assert_eq!(art_reads(), reads);
    assert!(matches!(acts.as_slice(), [Action::Exec(id, _)] if id == "shapeBuilder.merge"), "{acts:?}");
}

/// When the map for changed outside inputs failed to build on its thread, a press builds it instead of
/// using the map of the inputs before.
#[test]
fn a_press_builds_the_map_that_failed_on_its_thread() {
    let _held = hold_outside_inputs();
    let (d, s) = squares_clipped_by_a_group();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    HELD_OUTSIDE_INPUTS.set(Some((1, 0)));
    t.pointer(&cx, &ev(PointerKind::Move, 5.0, 10.0));
    poll_until_ready(&mut t, &cx);
    HELD_OUTSIDE_INPUTS.set(Some((2, 0)));
    let closed = t.opts.open_filled_as_closed;
    let source = t.cache.source_for(&cx, closed);
    // A thread that panicked has dropped its end of the channel.
    let done = std::sync::mpsc::channel().1;
    t.cache.pending = Some(super::cache::Pending { key: RegionCache::key_for(&cx, closed), source, done });
    let reads = art_reads();
    t.pointer(&cx, &ev(PointerKind::Down, 5.0, 10.0));
    assert_eq!((art_reads() - reads, t.cache.is_current(&cx, closed)), (1, true));
}

/// Art read before stands for the art of another version of the document only when the selected objects and
/// what the groups, layers and artboards around them do to them are the same.
#[test]
fn art_is_the_same_only_with_the_same_objects_and_surroundings() {
    let _held = hold_outside_inputs();
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let mut square = |x: f64| Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 50.0, 50.0)), Appearance::default_art());
    let (mask, art, beside, other) = (square(0.0), square(10.0), square(20.0), square(200.0));
    let (mask_id, art_id, beside_id, other_id) = (mask.id, art.id, beside.id, other.id);
    let clip = Node::new(d.alloc_id(), NodeKind::Group { children: [mask, art, beside].map(Arc::new).to_vec(), clip: true });
    let clip_id = clip.id;
    let outer = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
    let outer_id = outer.id;
    d.insert(Some(l), 0, outer).unwrap();
    d.insert(Some(l), 1, other).unwrap();
    let source = |d: &Document, live: bool, closed: bool| {
        let mut s = Selection::default();
        s.set([art_id]);
        let p = paint();
        ArtSource::new(&cx(d, &s, &p), live, closed)
    };
    let before = source(&d, false, true);
    let same = |change: &dyn Fn(&mut Document)| {
        let mut d = d.clone();
        change(&mut d);
        before.same_art(&source(&d, false, true))
    };
    let shift = |d: &mut Document, id: NodeId| d.node_mut(id).unwrap().transform(craft_geom::Affine::translate((5.0, 0.0)), false);
    assert!(same(&|_| ()), "a copy");
    assert!(same(&|d| shift(d, other_id)), "an object elsewhere");
    assert!(same(&|d| shift(d, beside_id)), "another object the mask clips");
    assert!(!same(&|d| shift(d, art_id)), "the object");
    assert!(!same(&|d| shift(d, mask_id)), "the mask");
    assert!(!same(&|d| d.node_mut(outer_id).unwrap().visible = false), "a group around it is hidden");
    assert!(!same(&|d| d.node_mut(clip_id).unwrap().locked = true), "the clip group is locked");
    assert!(!same(&|d| d.node_mut(l).unwrap().locked = true), "the layer is locked");
    assert!(!same(&|d| d.artboards[0].locked = true), "the artboard is locked");
    assert!(!same(&|d| d.setup.dont_fill_open_paths = !d.setup.dont_fill_open_paths), "Don't Fill Open Paths");
    assert!(!same(&|d| d.remove(art_id).map(|_| ()).unwrap()), "the object is gone");
    assert!(!before.same_art(&source(&d, true, true)), "Live Paint reads other inputs");
    assert!(!before.same_art(&source(&d, false, false)), "open paths stay open");
    // New art on a locked artboard can be edited until it is deselected, which changes the document in place.
    d.artboards[0].locked = true;
    d.new_art.set(Arc::new([outer_id].into()));
    let drawn = source(&d, false, true);
    assert!(drawn.same_art(&source(&d, false, true)), "still selected");
    d.new_art.set(Arc::default());
    assert!(!drawn.same_art(&source(&d, false, true)), "deselected");
}

/// A group that holds a symbol instance comes to lie on a locked artboard when the symbol's art grows onto
/// it. The art read before then does not stand for the group, which gives no inputs any more.
#[test]
fn art_beside_an_instance_that_grows_onto_a_locked_artboard_is_read_again() {
    let _held = hold_outside_inputs();
    let mut d = Document::new(100.0, 100.0);
    let far =
        vectorcraft_doc::Artboard { id: d.next_artboard_id(), rect: Rect::new(300.0, 0.0, 400.0, 100.0), locked: true, ..d.artboards[0].clone() };
    d.artboards.push(far);
    let art = |d: &mut Document, width: f64| {
        Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, width, 20.0)), Appearance::default_art()))
    };
    let narrow = art(&mut d, 20.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Bar".into(), art: narrow });
    let path = art(&mut d, 50.0);
    let bar = NodeKind::SymbolInstance { symbol: "Bar".into(), xf: craft_geom::Affine::IDENTITY };
    let bar = Arc::new(Node::new(d.alloc_id(), bar));
    let group = Node::group(d.alloc_id(), vec![Arc::clone(&path), bar]);
    let mut s = Selection::default();
    s.set([group.id]);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, group).unwrap();
    let p = paint();
    let source = |d: &Document| ArtSource::new(&cx(d, &s, &p), false, true);
    let before = source(&d);
    let mut renamed = d.clone();
    renamed.title = "Other".into();
    assert!(before.same_art(&source(&renamed)), "the symbols are as they were");
    let mut grown = d.clone();
    grown.symbols[0].art = art(&mut grown, 350.0);
    let after = source(&grown);
    assert_eq!([before.read().leaves, after.read().leaves], [vec![path.id], vec![]], "the group is on the locked artboard afterward");
    assert!(!before.same_art(&after));
}

/// A change of the fonts, plug-ins or placed files makes plain art another one only while an artboard is
/// locked, as they decide which objects are on it.
#[test]
fn outside_inputs_change_plain_art_only_with_a_locked_artboard() {
    let _held = hold_outside_inputs();
    let (d, a, b) = two_rects();
    let mut s = Selection::default();
    s.set([a, b]);
    let p = paint();
    let same = |locked: bool, later: u64| {
        let mut d = d.clone();
        d.artboards[0].locked = locked;
        let source = |inputs: u64| {
            HELD_OUTSIDE_INPUTS.set(Some((inputs, 0)));
            ArtSource::new(&cx(&d, &s, &p), false, true)
        };
        source(1).same_art(&source(later))
    };
    assert_eq!([same(false, 2), same(true, 1), same(true, 2)], [true, true, false]);
}

/// With a locked artboard, a small path in a large group is read on another thread, as the whole group is
/// measured to find out whether the path is on that artboard.
#[test]
fn a_path_in_a_large_group_is_heavy_only_with_a_locked_artboard() {
    let _held = hold_outside_inputs();
    let p = paint();
    let heavy = |members: usize, locked: bool| {
        let (mut d, mut s) = (Document::new(500.0, 500.0), Selection::default());
        d.artboards[0].locked = locked;
        let squares: Vec<_> = (0..members)
            .map(|k| Rect::new(k as f64, 600.0, k as f64 + 20.0, 620.0))
            .map(|r| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::default_art())))
            .collect();
        s.set([squares[0].id]);
        let (layer, group) = (d.layers[0].id, Node::group(d.alloc_id(), squares));
        d.insert(Some(layer), 0, group).unwrap();
        ArtSource::new(&cx(&d, &s, &p), false, true).heavy
    };
    assert_eq!([heavy(40, true), heavy(40, false), heavy(2, true)], [true, false, false]);
}

/// Another thread reads the art with the composite fonts of its document, whatever the session has.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn art_is_read_with_the_composite_fonts_of_its_document() {
    let name = "Shape Builder Test Composite";
    let mut d = Document::new(100.0, 100.0);
    d.composite_fonts.push(vectorcraft_doc::CompositeFont::new(name, "Source Sans 3", "Regular"));
    let fonts = || vectorcraft_text::FontDb::global().composite_font(name).map(|f| (*f).clone());
    assert_eq!(super::source::ReadSettings::here().run(&d, fonts), Some(d.composite_fonts[0].clone()));
    assert_eq!(fonts(), None, "only while it reads");
}

/// A Fill Area hover over a large document, or over art clipped by a group, reads the paths on another thread.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn fill_area_hover_reads_no_large_art_on_the_calling_thread() {
    for (what, (d, s)) in [("large", square_row(40)), ("clipped by a group", squares_clipped_by_a_group())] {
        let p = paint();
        let cx = cx(&d, &s, &p);
        let reads = art_reads();
        let mut gate = testing::pause_next_search().unwrap();
        let mut t = FillAreaTool::new();
        t.pointer(&cx, &ev(PointerKind::Move, 15.0, 10.0));
        gate.wait_started().unwrap();
        assert!(t.waiting() && t.overlays(&cx).is_empty(), "{what}");
        gate.release();
        t.poll(&cx, true);
        assert_eq!((t.overlays(&cx).len(), art_reads() - reads), (1, 0), "{what}");
    }
}

#[test]
fn shape_builder_drops_a_merge_the_art_changed_under() {
    let (d, s) = square_row(40);
    let p = paint();
    let mut fewer = Selection::default();
    fewer.set(s.objects.iter().skip(1).copied());
    let cx1 = ToolContext { revision: (1, 1), ..cx(&d, &s, &p) };
    let (moved, _) = square_row_at(40, 5.0);
    let later = [
        // An edit or an undo: the squares moved.
        ToolContext { revision: (1, 2), ..cx(&moved, &s, &p) },
        // Another document.
        ToolContext { revision: (2, 1), ..cx(&d, &s, &p) },
        // Another selection.
        ToolContext { revision: (1, 1), ..cx(&d, &fewer, &p) },
    ];
    for (k, cx2) in later.iter().enumerate() {
        let mut t = clicked_row(&cx1);
        // Dropped at the first poll, before the thread is done.
        assert!(t.poll(cx2, false).is_empty(), "change {k}: the merge is not applied");
        assert!(!t.editing() && !t.waiting() && t.shape_builder_merge().is_none(), "change {k}");
    }
    // Unchanged, the same wait applies it.
    let mut t = clicked_row(&cx1);
    assert_eq!(t.poll(&cx1, true).len(), 1);
    // A copy of the document at the same revision (a save stamps its dates on a copy), and
    // finishing the edit before a command, apply it too.
    let copy = d.clone();
    let cx3 = ToolContext { revision: (1, 1), ..cx(&copy, &s, &p) };
    let mut t = clicked_row(&cx1);
    assert_eq!(t.finish_edit(&cx3).len(), 1);
    assert!(!t.editing() && t.shape_builder_merge().is_some());
    // Switching away applies it.
    let mut t = clicked_row(&cx1);
    assert_eq!(t.deactivate(&cx1).len(), 1);
    assert!(!t.editing());
}

/// A new revision of the document that leaves the selection's inputs as they were (a view
/// setting or a preference that redraws it) keeps the merge being computed, the gesture made
/// while the map is being built and the map itself: the merge applies with the map it was
/// computed over, and no map is built again.
#[test]
fn shape_builder_keeps_its_work_over_a_new_revision_of_the_same_art() {
    let (d, s) = square_row(40);
    let p = paint();
    let cx1 = ToolContext { revision: (1, 1), ..cx(&d, &s, &p) };
    let cx2 = ToolContext { revision: (1, 2), ..cx(&d, &s, &p) };
    // A merge being computed.
    let computed = merges_computed();
    let mut t = clicked_row(&cx1);
    let acts = poll_actions(&mut t, &cx2);
    assert!(matches!(acts.as_slice(), [Action::Exec(id, _)] if id == "shapeBuilder.merge"), "{acts:?}");
    assert_eq!(merges_computed(), computed, "the merge computed on another thread");
    let m = t.shape_builder_merge().expect("the merge the command takes");
    assert!(Arc::ptr_eq(&m.map, &t.cache.built.map), "the map the merge was computed over");
    assert_eq!(t.cache.key.as_ref().map(|k| k.1), Some((1, 2)));
    assert_eq!(t.cache.builds, 1, "no map built again");
    // Finishing it before a command too.
    let mut t = clicked_row(&cx1);
    assert_eq!(t.finish_edit(&cx2).len(), 1);
    // A hover over the new revision builds no map.
    let mut t = ShapeBuilderTool::default();
    let hover = ev(PointerKind::Move, 15.0, 10.0);
    t.pointer(&cx1, &hover);
    poll_until_ready(&mut t, &cx1);
    t.pointer(&cx2, &hover);
    assert!(!t.waiting() && matches!(t.hover, Some(Hit::Region(_))), "{:?}", t.hover);
    assert_eq!(t.cache.builds, 1);
    // A map being built, and a gesture made meanwhile.
    let drag = [ev(PointerKind::Down, 15.0, 10.0), ev(PointerKind::Drag, 35.0, 10.0), ev(PointerKind::Up, 35.0, 10.0)];
    let mut ready = ShapeBuilderTool::default();
    ready.pointer(&cx1, &hover);
    poll_until_ready(&mut ready, &cx1);
    for e in &drag {
        ready.pointer(&cx1, e);
    }
    let want = poll_actions(&mut ready, &cx1);
    let mut t = ShapeBuilderTool::default();
    t.pointer(&cx1, &hover);
    for e in &drag {
        assert!(t.pointer(&cx1, e).is_empty());
    }
    assert!(t.editing() && t.cache.builds == 0, "the gesture waits for the map");
    assert_eq!(poll_actions(&mut t, &cx2), want);
    assert_eq!((t.cache.builds, t.cache.background), (1, 1), "the map built for the first revision");
    // Finishing it before a command waits for the map being built rather than building it again.
    let mut t = ShapeBuilderTool::default();
    t.pointer(&cx1, &hover);
    for e in &drag {
        t.pointer(&cx1, e);
    }
    assert_eq!(t.finish_edit(&cx2), want);
    assert_eq!((t.cache.builds, t.cache.background), (1, 1), "the map built on the other thread");
    // Another document with the same art drops the merge.
    let cx3 = ToolContext { revision: (2, 1), ..cx(&d, &s, &p) };
    let mut t = clicked_row(&cx1);
    assert!(t.poll(&cx3, false).is_empty());
    assert!(!t.editing());
}

/// A press while the map of a large selection is being built on another thread does not wait
/// for it: the gesture is recorded, each event returns at once, and the polls replay it once
/// the map is there, giving the merge the same gesture gives over the map. Finishing the edit
/// waits for the map and the merge; another revision of other art drops the gesture.
#[test]
fn shape_builder_gesture_waits_for_the_map_without_holding_the_caller() {
    let (d, s) = square_row(200);
    let p = paint();
    let cx1 = ToolContext { revision: (1, 1), ..cx(&d, &s, &p) };
    let hover = ev(PointerKind::Move, 15.0, 10.0);
    let drag = [ev(PointerKind::Down, 15.0, 10.0), ev(PointerKind::Drag, 35.0, 10.0), ev(PointerKind::Up, 35.0, 10.0)];
    let mut ready = ShapeBuilderTool::default();
    ready.pointer(&cx1, &hover);
    poll_until_ready(&mut ready, &cx1);
    for e in &drag {
        ready.pointer(&cx1, e);
    }
    let want = poll_actions(&mut ready, &cx1);
    assert!(matches!(want.as_slice(), [Action::Exec(id, _)] if id == "shapeBuilder.merge"), "{want:?}");
    let made_while_building = || {
        let mut t = ShapeBuilderTool::default();
        t.pointer(&cx1, &hover);
        for e in &drag {
            assert!(t.pointer(&cx1, e).is_empty());
        }
        assert_eq!(t.cache.builds, 0, "the gesture did not wait for the map");
        assert!(t.editing() && t.waiting());
        t
    };
    let mut t = made_while_building();
    assert_eq!(t.cursor(&cx1, Point::new(35.0, 10.0), Mods::default()), Cursor::Busy);
    // A press before the gesture is replayed starts nothing.
    assert!(t.pointer(&cx1, &ev(PointerKind::Down, 55.0, 10.0)).is_empty());
    assert!(t.pointer(&cx1, &ev(PointerKind::Up, 55.0, 10.0)).is_empty());
    assert_eq!(poll_actions(&mut t, &cx1), want);
    assert!(!t.editing() && t.shape_builder_merge().is_some());
    // Finishing the edit before a command waits for both.
    let mut t = made_while_building();
    assert_eq!(t.finish_edit(&cx1), want);
    // Another revision of other art before the map is there drops the gesture.
    let mut t = made_while_building();
    let (moved, _) = square_row_at(200, 5.0);
    let cx2 = ToolContext { revision: (1, 2), ..cx(&moved, &s, &p) };
    assert!(t.poll(&cx2, false).is_empty());
    assert!(!t.editing());
}

/// Escape during a drag made while the map of a large selection is being built cancels the
/// recorded gesture too: the release and the polls after it merge nothing, the tool stops
/// waiting once the map is there, and the next drag merges on its own.
#[test]
fn shape_builder_escape_cancels_a_gesture_made_while_the_map_is_built() {
    let (d, s) = square_row(200);
    let p = paint();
    let cx1 = ToolContext { revision: (1, 1), ..cx(&d, &s, &p) };
    let mut t = ShapeBuilderTool::default();
    t.pointer(&cx1, &ev(PointerKind::Move, 15.0, 10.0));
    assert!(t.pointer(&cx1, &ev(PointerKind::Down, 15.0, 10.0)).is_empty());
    assert!(t.pointer(&cx1, &ev(PointerKind::Drag, 35.0, 10.0)).is_empty());
    assert_eq!(t.cache.builds, 0, "the gesture did not wait for the map");
    assert!(t.claims_key(&cx1, ToolKey::Escape));
    assert!(t.key(&cx1, ToolKey::Escape, Mods::default()).is_empty());
    assert!(t.pointer(&cx1, &ev(PointerKind::Up, 35.0, 10.0)).is_empty());
    assert!(poll_actions(&mut t, &cx1).is_empty(), "the canceled gesture merges nothing");
    assert!(!t.waiting() && !t.editing());
    // The next drag merges what it touches, with no event of the canceled one.
    let mut fresh = ShapeBuilderTool::default();
    fresh.pointer(&cx1, &ev(PointerKind::Move, 55.0, 10.0));
    poll_until_ready(&mut fresh, &cx1);
    let next = [ev(PointerKind::Down, 55.0, 10.0), ev(PointerKind::Drag, 75.0, 10.0), ev(PointerKind::Up, 75.0, 10.0)];
    for e in &next {
        fresh.pointer(&cx1, e);
        t.pointer(&cx1, e);
    }
    assert_eq!(poll_actions(&mut t, &cx1), poll_actions(&mut fresh, &cx1));
}

#[test]
fn shape_builder_hover_builds_a_small_map_at_once() {
    let (d, s) = square_row(3);
    let p = paint();
    let mut t = ShapeBuilderTool::default();
    let cx = cx(&d, &s, &p);
    t.pointer(&cx, &ev(PointerKind::Move, 15.0, 10.0));
    assert!(!t.waiting() && matches!(t.hover, Some(Hit::Region(_))), "{:?}", t.hover);
    assert_eq!((t.cache.builds, t.cache.background), (1, 0));
}

fn status(msg: &str) -> Vec<Action> {
    vec![Action::Status(msg.into())]
}

/// A click or drag with nothing selected shows what to select when it is released, and Escape
/// during the press keeps the release quiet.
#[test]
fn shape_builder_with_nothing_selected_says_what_to_select() {
    let (d, _, _) = two_rects();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    assert!(t.pointer(&cx, &ev(PointerKind::Down, 75.0, 50.0)).is_empty());
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 75.0, 50.0)), status(SELECT_PATHS), "a click");
    assert!(t.pointer(&cx, &ev(PointerKind::Down, 25.0, 50.0)).is_empty());
    assert!(t.pointer(&cx, &ev(PointerKind::Drag, 125.0, 50.0)).is_empty());
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 125.0, 50.0)), status(SELECT_PATHS), "a drag");
    assert!(t.pointer(&cx, &ev(PointerKind::Up, 125.0, 50.0)).is_empty(), "a release without a press");
    t.pointer(&cx, &ev(PointerKind::Down, 75.0, 50.0));
    assert!(t.claims_key(&cx, ToolKey::Escape));
    assert!(t.key(&cx, ToolKey::Escape, Mods::default()).is_empty());
    assert!(t.pointer(&cx, &ev(PointerKind::Up, 75.0, 50.0)).is_empty(), "a canceled press");
    assert!(!t.claims_key(&cx, ToolKey::Escape));
}

/// With A of the overlapping squares A and B selected, a click on the part of B outside A builds
/// nothing and says to select every path to merge; a click on empty canvas says there is no
/// region; a click inside A still merges A alone and clears that status, and the click after it
/// gives the merge alone.
#[test]
fn shape_builder_names_the_unselected_path_under_a_release_that_built_nothing() {
    let (d, a, _) = two_rects();
    let mut s = Selection::default();
    s.set([a]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, 125.0, 50.0));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 125.0, 50.0)), status(SELECT_ALL_PATHS));
    t.pointer(&cx, &ev(PointerKind::Down, 300.0, 300.0));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 300.0, 300.0)), status(NO_REGION));
    t.pointer(&cx, &ev(PointerKind::Down, 75.0, 50.0));
    let acts = t.pointer(&cx, &ev(PointerKind::Up, 75.0, 50.0));
    assert!(
        matches!(acts.as_slice(), [Action::Status(m), Action::Exec(id, v)] if m.is_empty() && id == "shapeBuilder.merge" && v["ids"] == json!([a.0])),
        "{acts:?}"
    );
    t.pointer(&cx, &ev(PointerKind::Down, 75.0, 50.0));
    let acts = t.pointer(&cx, &ev(PointerKind::Up, 75.0, 50.0));
    assert!(matches!(acts.as_slice(), [Action::Exec(id, _)] if id == "shapeBuilder.merge"), "{acts:?}");
    // A locked or hidden B cannot be picked, so the release says there is no region.
    for hide in [false, true] {
        let (mut d, a, b) = two_rects();
        let n = d.node_mut(b).unwrap();
        if hide {
            n.visible = false;
        } else {
            n.locked = true;
        }
        let mut s = Selection::default();
        s.set([a]);
        let cx = crate::testutil::cx(&d, &s, &p);
        let mut t = ShapeBuilderTool::default();
        t.pointer(&cx, &ev(PointerKind::Down, 125.0, 50.0));
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 125.0, 50.0)), status(NO_REGION), "hidden: {hide}");
    }
}

/// A selection that holds no path or compound path says to select one.
#[test]
fn shape_builder_with_no_path_selected_says_to_select_paths() {
    let (mut d, a, _) = two_rects();
    d.node_mut(a).unwrap().locked = true;
    let mut s = Selection::default();
    s.set([a]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, 75.0, 50.0));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 75.0, 50.0)), status(SELECT_PATHS));
}

/// A gesture made while the map of a large selection is being built and released over nothing
/// gives its status once, when it is replayed.
#[test]
fn shape_builder_replayed_gesture_over_nothing_gives_its_status_once() {
    let (d, s) = square_row(200);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    t.pointer(&cx, &ev(PointerKind::Move, 15.0, 10.0));
    assert!(t.pointer(&cx, &ev(PointerKind::Down, 450.0, 450.0)).is_empty());
    assert_eq!(t.cache.builds, 0, "the gesture did not wait for the map");
    assert!(t.pointer(&cx, &ev(PointerKind::Up, 450.0, 450.0)).is_empty(), "the gesture waits for the map");
    assert!(t.editing());
    t.pointer(&cx, &ev(PointerKind::Move, 15.0, 10.0));
    assert_eq!(t.finish_edit(&cx), status(NO_REGION));
    assert!(t.finish_edit(&cx).is_empty() && !t.editing());
    assert!(!t.overlays(&cx).is_empty(), "the region the pointer moved to since highlights");
}

#[test]
fn shape_builder_alt_drag_erases_and_empty_drag_does_nothing() {
    let (d, a, b) = two_rects();
    let mut s = Selection::default();
    s.set([a, b]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    let alt = Mods { alt: true, ..Default::default() };
    t.pointer(&cx, &ev(PointerKind::Down, 125.0, 50.0).with_mods(alt));
    let acts = t.pointer(&cx, &ev(PointerKind::Up, 125.0, 50.0).with_mods(alt));
    let Action::Exec(_, v) = &acts[0] else { panic!() };
    assert_eq!(v["erase"], true);
    t.pointer(&cx, &ev(PointerKind::Down, 300.0, 300.0));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 300.0, 300.0)), status(NO_REGION), "the release edits nothing and says why");
}

/// Squares A (0..100) and B (50..150 both ways), overlapping at a corner, selected.
fn corner_rects() -> (Document, Selection) {
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let mut s = Selection::default();
    for (k, r) in [Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(50.0, 50.0, 150.0, 150.0)].into_iter().enumerate() {
        let id = d.alloc_id();
        d.insert(Some(l), k, Node::path(id, shapes::rectangle(r), Appearance::default_art())).unwrap();
        s.add(id);
    }
    (d, s)
}

fn colors(ov: &[Overlay]) -> Vec<[u8; 3]> {
    ov.iter().map(|o| if let Overlay::Path { color, .. } = o { *color } else { panic!("{o:?}") }).collect()
}

#[test]
fn shape_builder_alt_switches_to_erase_mode_while_held() {
    let (d, s) = corner_rects();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    let alt = Mods { alt: true, ..Default::default() };
    let at = Point::new(75.0, 75.0);
    // Merge mode: a grey mesh and the plus pointer.
    t.pointer(&cx, &ev(PointerKind::Move, at.x, at.y));
    assert_eq!(colors(&t.overlays(&cx)), [HATCH; 2]);
    assert_eq!(t.cursor(&cx, at, Mods::default()), Cursor::ShapeBuilder);
    // Alt held: what would go highlights red, and the pointer shows a minus.
    t.pointer(&cx, &ev(PointerKind::Move, at.x, at.y).with_mods(alt));
    assert_eq!(colors(&t.overlays(&cx)), [HIGHLIGHT_RED; 2]);
    assert_eq!(t.cursor(&cx, at, alt), Cursor::ShapeBuilderErase);
    // Released: merge mode again.
    t.pointer(&cx, &ev(PointerKind::Move, at.x, at.y));
    assert_eq!(colors(&t.overlays(&cx)), [HATCH; 2]);
    assert_eq!(t.cursor(&cx, at, Mods::default()), Cursor::ShapeBuilder);
    // A drag keeps the mode it started in.
    t.pointer(&cx, &ev(PointerKind::Down, at.x, at.y).with_mods(alt));
    assert_eq!(t.cursor(&cx, at, Mods::default()), Cursor::ShapeBuilderErase);
    let acts = t.pointer(&cx, &ev(PointerKind::Up, at.x, at.y));
    let Action::Exec(_, v) = &acts[0] else { panic!("{acts:?}") };
    assert_eq!(v["erase"], true);
}

#[test]
fn shape_builder_alt_on_an_edge_highlights_and_deletes_it() {
    let (d, s) = corner_rects();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    let alt = Mods { alt: true, ..Default::default() };
    // A's side inside B, between the points where B's outline crosses it.
    t.pointer(&cx, &ev(PointerKind::Move, 101.0, 75.0).with_mods(alt));
    assert!(matches!(t.hover, Some(Hit::Edge(_))), "{:?}", t.hover);
    let ov = t.overlays(&cx);
    let [Overlay::Path { path, color: HIGHLIGHT_RED, width: 3.0, .. }] = ov.as_slice() else { panic!("{ov:?}") };
    assert_eq!(path.bounding_box(), Rect::new(50.0, 50.0, 100.0, 100.0));
    // Without Alt it's the region under the pointer.
    t.pointer(&cx, &ev(PointerKind::Move, 101.0, 75.0));
    assert!(matches!(t.hover, Some(Hit::Region(_))));
    t.pointer(&cx, &ev(PointerKind::Down, 101.0, 75.0).with_mods(alt));
    assert_eq!(t.touched.edges.len(), 1);
    let acts = t.pointer(&cx, &ev(PointerKind::Up, 101.0, 75.0).with_mods(alt));
    let Action::Exec(id, v) = &acts[0] else { panic!("{acts:?}") };
    assert_eq!((id.as_str(), &v["erase"], &v["tolerance"]), ("shapeBuilder.merge", &json!(true), &json!(4.0)));
}

#[test]
fn shape_builder_erase_drag_into_regions_shows_the_regions_not_the_edges_it_crosses() {
    let (d, s) = corner_rects();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    let alt = Mods { alt: true, ..Default::default() };
    t.pointer(&cx, &ev(PointerKind::Down, 25.0, 25.0).with_mods(alt));
    t.pointer(&cx, &ev(PointerKind::Drag, 75.0, 75.0).with_mods(alt));
    assert_eq!(t.touched.regions.len(), 2);
    assert!(!t.touched.edges.is_empty(), "the drag crossed B's outline");
    assert!(t.cache.built.map.erased_edges(&t.touched).is_empty(), "which goes with the regions");
    // Two regions (mesh + outline each) and the drag's trail, all red.
    assert_eq!(colors(&t.overlays(&cx)), [HIGHLIGHT_RED; 5]);
}

/// Rect A (0..100) and rect B (98..198), both 100 tall, selected: they overlap in a 2 pt strip.
fn sliver_rects() -> (Document, Selection) {
    rects(&[Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(98.0, 0.0, 198.0, 100.0)])
}

/// The rectangles `rs`, back to front, selected.
fn rects(rs: &[Rect]) -> (Document, Selection) {
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let mut s = Selection::default();
    for (k, r) in rs.iter().enumerate() {
        let id = d.alloc_id();
        d.insert(Some(l), k, Node::path(id, shapes::rectangle(*r), Appearance::default_art())).unwrap();
        s.add(id);
    }
    (d, s)
}

fn map_of(d: &Document, s: &Selection) -> BuilderMap {
    BuilderMap::new(d, &sorted_roots(d, &s.objects), true, true).0
}

/// A map of closed paths holds the sweep it was made from, whichever constructor makes it, and
/// merges its regions the same after it lets go of the sweep. An open path leaves the map without one.
#[test]
fn shape_builder_map_holds_the_sweep_its_merges_take() {
    let square = |x: f64, key| po::Shape::new(shapes::rectangle(Rect::new(x, 0.0, x + 100.0, 100.0)), FillRule::NonZero, key);
    let squares = [square(0.0, 0), square(50.0, 1)];
    for mut map in [BuilderMap::of_shapes(squares.to_vec(), true, 0.0), BuilderMap::checked(squares.to_vec(), true, 0.0)] {
        assert!(map.holds_sweep());
        let touched = map.merge_touched(&[Point::new(25.0, 50.0), Point::new(75.0, 50.0)], None, None);
        let inputs: Vec<MergeInput> = squares.iter().map(|s| MergeInput { outline: Some(s.path.clone()), fill_closes: true }).collect();
        let merged = merge_geometry(&map, &touched, 0.0, &inputs);
        assert_eq!(merged.union.bounds(), Some(Rect::new(0.0, 0.0, 100.0, 100.0)));
        map.release_sweep();
        assert!(!map.holds_sweep());
        assert_eq!(merge_geometry(&map, &touched, 0.0, &inputs), merged);
    }
    let line = PathData::single(SubPath::polyline(&[Point::new(-10.0, 50.0), Point::new(160.0, 50.0)], false));
    let cut = [square(0.0, 0), po::Shape::new(line, FillRule::NonZero, 1)];
    let map = BuilderMap::of_shapes(cut.to_vec(), true, 0.0);
    assert_eq!(map.regions.len(), 2);
    assert!(!map.holds_sweep());
}

/// An option that puts the tool's map away takes its sweep too, unless a merge still has the map.
#[test]
fn shape_builder_option_releases_the_sweep_of_the_old_map() {
    let (d, a, b) = two_rects();
    let mut s = Selection::default();
    s.set([a, b]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    for shared in [false, true] {
        t.pointer(&cx, &ev(PointerKind::Move, 75.0, 50.0));
        assert!(t.cache.built.map.holds_sweep());
        let merge = shared.then(|| Arc::clone(&t.cache.built.map));
        t.set_option("highlightFill", &json!(true));
        assert_eq!(t.cache.built.map.holds_sweep(), shared);
        drop(merge);
    }
}

/// Each closed path a merge changes keeps its lines outside the merged region where its curves
/// cross themselves, and gets no lines of the other paths: three rings of six looped curves, each
/// turned from the last, where three clicks one after another each merge a region (#12847).
#[test]
fn shape_builder_merge_keeps_the_loops_of_curves_that_cross_themselves() {
    let ring = |turn: f64| {
        let anchors = (0..6)
            .map(|k| {
                let (sin, cos) = (60.0 * f64::from(k) + turn - 90.0).to_radians().sin_cos();
                let p = Point::new(300.0 + 120.0 * cos, 300.0 + 120.0 * sin);
                craft_geom::Anchor::smooth(p, p + kurbo::Vec2::new(-sin, cos) * 480.0)
            })
            .collect();
        PathData::new(vec![SubPath { anchors, closed: true }])
    };
    let mut paths: Vec<PathData> = [0.0, -15.0, -30.0].map(ring).into();
    // The last region is in all three rings' middles, less what the first two clicks took.
    for (y, changed) in [(529.0, 2), (300.0, 3), (71.0, 2)] {
        let mut d = Document::new(600.0, 600.0);
        let l = d.layers[0].id;
        let mut s = Selection::default();
        for (k, path) in paths.iter().enumerate() {
            let id = d.alloc_id();
            d.insert(Some(l), k, Node::path(id, path.clone(), Appearance::default_art())).unwrap();
            s.add(id);
        }
        let map = map_of(&d, &s);
        let touched = map.merge_touched(&[Point::new(300.0, y)], None, None);
        assert_eq!(touched.regions.len(), 1);
        let inputs: Vec<MergeInput> = paths.iter().map(|p| MergeInput { outline: Some(p.clone()), fill_closes: true }).collect();
        let geometry = merge_geometry(&map, &touched, 0.0, &inputs);
        assert_eq!(geometry.rests.iter().flatten().count(), changed, "the paths the region at {y} is in");
        for (path, rest) in paths.iter_mut().zip(geometry.rests) {
            let Some(rest) = rest else { continue };
            assert_lines_kept(path, &rest, &geometry.union);
            assert_no_lines_added(path, &rest, &geometry.union);
            *path = rest.path;
        }
        paths.push(geometry.union);
    }
}

/// Every point along the outline of `rest` is on the outline of `path` or of `merged`.
#[track_caller]
fn assert_no_lines_added(path: &PathData, rest: &Rest, merged: &PathData) {
    use kurbo::ParamCurve as _;
    for seg in rest.path.to_bezpath().segments() {
        for i in 0..=20 {
            let p = seg.eval(f64::from(i) / 20.0);
            let off = distance_to_outline(path, p).min(distance_to_outline(merged, p));
            assert!(off < 0.01, "{p:?} on the rest's outline is {off} pt from the outlines it came from");
        }
    }
}

/// Every point along `path`'s outline outside `merged` is on the outline of `rest`.
#[track_caller]
fn assert_lines_kept(path: &PathData, rest: &Rest, merged: &PathData) {
    use kurbo::ParamCurve as _;
    let inside = merged.to_bezpath();
    let mut checked = 0;
    for seg in path.to_bezpath().segments() {
        for i in 0..=100 {
            let p = seg.eval(f64::from(i) / 100.0);
            if inside.winding(p) != 0 || distance_to_outline(merged, p) < 0.5 {
                continue;
            }
            checked += 1;
            let off = distance_to_outline(&rest.path, p);
            assert!(off < 0.01, "{p:?} is {off} pt from the rest's outline");
        }
    }
    assert!(checked > 300, "the lines outside the merged shape were checked: {checked}");
}

/// The point `dist` from the middle (200, 200) of [`crossing_star`] towards its point `k` (0 at
/// the top, then clockwise).
fn star_point(k: usize, dist: f64) -> Point {
    let a = (-90.0 + 72.0 * k as f64).to_radians();
    Point::new(200.0 + dist * a.cos(), 200.0 + dist * a.sin())
}

/// A closed five-pointed star, 100 pt from middle to point, drawn in one stroke so its five sides
/// cross around a pentagon.
fn crossing_star() -> PathData {
    PathData::new(vec![SubPath::polyline(&[0, 2, 4, 1, 3].map(|k| star_point(k, 100.0)), true)])
}

/// The middle of the side between the pentagon and point `k` of [`crossing_star`].
fn star_crossing(k: usize) -> Point {
    let [half, tip] = [36f64, 18.0].map(f64::to_radians);
    star_point(k, 100.0 * half.cos() * tip.sin() / (half + tip).sin())
}

/// The distance from `p` to the nearest point of `path`'s outline.
fn distance_to_outline(path: &PathData, p: Point) -> f64 {
    path.nearest(p).map_or(f64::INFINITY, |(.., d)| d)
}

/// What [`merge_geometry`] leaves of [`crossing_star`], filled, behind the shapes `front` when a
/// marquee inside its top point and the points `pts` merge, or with `erase` delete, what they
/// touch; and the merged shape.
fn star_rest(front: &[PathData], pts: &[Point], erase: bool) -> (Rest, PathData) {
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let mut s = Selection::default();
    let paths: Vec<PathData> = std::iter::once(crossing_star()).chain(front.iter().cloned()).collect();
    for (k, path) in paths.iter().enumerate() {
        let id = d.alloc_id();
        d.insert(Some(l), k, Node::path(id, path.clone(), Appearance::default_art())).unwrap();
        s.add(id);
    }
    let map = map_of(&d, &s);
    let top = star_point(0, 70.0);
    let marquee = (Point::new(top.x - 2.0, top.y - 2.0), Point::new(top.x + 2.0, top.y + 2.0));
    let touched = map.merge_touched(pts, Some(marquee), erase.then_some(2.0));
    assert_eq!(touched.regions, [map.region_at(top).unwrap()], "the top point alone");
    assert_eq!(touched.edges.len(), pts.len());
    let inputs: Vec<MergeInput> = paths.into_iter().map(|p| MergeInput { outline: Some(p), fill_closes: true }).collect();
    let mut geometry = merge_geometry(&map, &touched, 0.0, &inputs);
    (geometry.rests.remove(0).unwrap(), geometry.union)
}

/// A closed path that crosses itself keeps its own edges outside the merged region: the lines
/// that cross its middle stay where they were drawn (#12847).
#[test]
fn shape_builder_merge_keeps_the_crossings_of_a_path_outside_the_merged_region() {
    let (rest, union) = star_rest(&[], &[], false);
    let star = crossing_star();
    let [whole, left, merged] = [&star, &rest.path, &union].map(|p| po::area(p, FillRule::NonZero));
    assert!(merged > 0.0 && (left + merged - whole).abs() < 1.0, "the rest fills the other faces: {left} and {merged} of {whole}");
    assert_lines_kept(&star, &rest, &union);
}

/// What a merge leaves of a path that crosses itself is divided by the same lines for the next
/// merge, also where parts of it wind round the other way (#12847).
#[test]
fn shape_builder_merges_one_region_after_another_out_of_a_path_that_crosses_itself() {
    let mut other = crossing_star();
    other.reverse();
    other.transform(kurbo::Affine::translate((250.0, 0.0)));
    let two = PathData::new(crossing_star().subpaths.into_iter().chain(other.subpaths).collect());
    for (mut path, mut regions) in [(crossing_star(), 6), (two, 12)] {
        let whole = po::area(&path, FillRule::NonZero);
        let mut taken = 0.0;
        for k in 0..4 {
            let mut d = Document::new(700.0, 500.0);
            let l = d.layers[0].id;
            let id = d.alloc_id();
            d.insert(Some(l), 0, Node::path(id, path.clone(), Appearance::default_art())).unwrap();
            let mut s = Selection::default();
            s.add(id);
            let map = map_of(&d, &s);
            assert_eq!(map.regions.len(), regions, "before merge {k}");
            let touched = map.merge_touched(&[star_point(k, 60.0)], None, None);
            assert_eq!(touched.regions.len(), 1, "the point {k} alone");
            let geometry = merge_geometry(&map, &touched, 0.0, &[MergeInput { outline: Some(path.clone()), fill_closes: true }]);
            let rest = geometry.rests[0].clone().expect("the rest of the star");
            assert_lines_kept(&path, &rest, &geometry.union);
            taken += po::area(&geometry.union, FillRule::NonZero);
            path = rest.path;
            regions -= 1;
            let left = po::area(&path, FillRule::NonZero);
            assert!((left + taken - whole).abs() < 1.0, "{left} left and {taken} taken of {whole}");
        }
    }
}

/// Neighboring squares of one path drawn opposite ways round stay two regions once a merge takes
/// the square beside them.
#[test]
fn shape_builder_merge_keeps_an_edge_between_parts_that_wind_opposite_ways() {
    let mut path = PathData::default();
    for k in 0..3 {
        let x = f64::from(k) * 50.0;
        let mut square = shapes::rectangle(Rect::new(x, 0.0, x + 50.0, 50.0));
        if k % 2 == 1 {
            square.reverse();
        }
        path.subpaths.extend(square.subpaths);
    }
    let shapes = [po::Shape::new(path, FillRule::NonZero, 0)];
    let regions = po::shape_builder(&shapes, false).regions;
    assert_eq!(regions.len(), 3);
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    d.insert(Some(l), 0, Node::path(id, shapes[0].path.clone(), Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.add(id);
    let map = map_of(&d, &s);
    let touched = map.merge_touched(&[Point::new(25.0, 25.0)], None, None);
    let geometry = merge_geometry(&map, &touched, 0.0, &[MergeInput { outline: Some(shapes[0].path.clone()), fill_closes: true }]);
    let rest = geometry.rests[0].clone().expect("the other two squares").path;
    assert_eq!(po::shape_builder(&[po::Shape::new(rest, FillRule::NonZero, 0)], false).regions.len(), 2);
}

/// The counts of many points are each the outline's winding there, and a point in one part of a
/// compound path is not measured against the parts above, below, or beside it.
#[test]
fn windings_measure_each_point_against_the_segments_level_with_it() {
    use super::map::{WINDING_SEGMENTS, windings};
    let mut star = crossing_star();
    star.subpaths.extend(shapes::ellipse(Rect::new(150.0, 120.0, 280.0, 260.0)).subpaths);
    let mut outline = star.to_bezpath();
    let points: Vec<Option<Point>> = (0..400).map(|i| Some(Point::new(95.0 + f64::from(i % 20) * 10.3, 95.0 + f64::from(i / 20) * 10.7))).collect();
    let counts = windings(&outline, &points);
    assert_eq!(counts, points.iter().map(|p| p.map(|p| outline.winding(p))).collect::<Vec<_>>());
    assert!((0..=3).all(|w| counts.contains(&Some(w))), "points at every depth: {counts:?}");
    assert_eq!(windings(&outline, &[None]), [None]);

    outline.move_to(Point::new(90.0, 100.0));
    outline.line_to(Point::new(90.0, 300.0));
    assert_eq!(windings(&outline, &points), points.iter().map(|p| p.map(|p| outline.winding(p))).collect::<Vec<_>>());

    let n = 500;
    for row in [false, true] {
        let point = |x, y| if row { Point::new(y, x) } else { Point::new(x, y) };
        let squares = PathData::new(
            (0..n)
                .flat_map(|k| {
                    let offset = k as f64 * 20.0;
                    shapes::rectangle(Rect::from_points(point(0.0, offset), point(10.0, offset + 10.0))).subpaths
                })
                .collect(),
        );
        let middles: Vec<Option<Point>> = (0..n).rev().map(|k| Some(point(5.0, k as f64 * 20.0 + 5.0))).collect();
        let before = WINDING_SEGMENTS.with(std::cell::Cell::get);
        let outline = squares.to_bezpath();
        assert_eq!(windings(&outline, &middles), middles.iter().map(|p| p.map(|p| outline.winding(p))).collect::<Vec<_>>());
        let measured = WINDING_SEGMENTS.with(std::cell::Cell::get) - before;
        assert!(measured <= 5 * n, "{measured} candidates for {n} squares (row={row})");
    }
    let side = 24;
    let origins = (0..side).flat_map(|y| (0..side).map(move |x| Point::new(f64::from(x) * 20.0, f64::from(y) * 20.0)));
    let mut squares = PathData::default();
    let mut middles = vec![];
    for p in origins {
        squares.subpaths.extend(shapes::rectangle(Rect::new(p.x, p.y, p.x + 10.0, p.y + 10.0)).subpaths);
        middles.push(Some(Point::new(p.x + 5.0, p.y + 5.0)));
    }
    let outline = squares.to_bezpath();
    let before = WINDING_SEGMENTS.with(std::cell::Cell::get);
    assert_eq!(windings(&outline, &middles), middles.iter().map(|p| p.map(|p| outline.winding(p))).collect::<Vec<_>>());
    let measured = WINDING_SEGMENTS.with(std::cell::Cell::get) - before;
    assert!(measured <= 32 * middles.len(), "{measured} candidates for {} grid squares", middles.len());
}

/// An input keeps the edges between its faces up to a bound on the unions they take, and every
/// face past it stays in the last of them.
#[test]
fn shape_builder_merge_bounds_the_unions_of_nested_loops() {
    let n = super::map::MAX_LEVELS + 4;
    let nested = |k: usize| shapes::rectangle(Rect::new(0.0, 0.0, 600.0, 600.0).inset(-(k as f64)));
    let path = PathData::new((0..n).flat_map(|k| nested(k).subpaths).collect());
    let mut shape = po::Shape::new(path, FillRule::NonZero, 0);
    let regions = po::shape_builder(std::slice::from_ref(&shape), false).regions;
    assert_eq!(regions.len(), n);
    let (groups, limited) = super::map::by_winding(&shape, &regions.iter().collect::<Vec<_>>());
    assert!(limited);
    assert_eq!(groups.len(), super::map::MAX_LEVELS);
    assert_eq!(groups[0].1.len(), n, "every face is in the first");
    assert_eq!(groups.last().unwrap().1.len(), 5, "the faces past the bound are in the last");

    for k in 0..n {
        let mut other = shapes::rectangle(Rect::new(1500.0, 0.0, 2100.0, 600.0).inset(-(k as f64)));
        other.reverse();
        shape.path.subpaths.extend(other.subpaths);
    }
    let regions = po::shape_builder(std::slice::from_ref(&shape), false).regions;
    assert_eq!(regions.len(), 2 * n);
    let (groups, limited) = super::map::by_winding(&shape, &regions.iter().collect::<Vec<_>>());
    assert!(limited);
    assert!(groups.len() <= super::map::MAX_LEVELS + 1);
    assert!(regions.iter().all(|r| groups.iter().any(|(_, group)| group.iter().any(|&f| std::ptr::eq(f, r)))));
}

/// Faces of a path that only another shape's edge divides are still united.
#[test]
fn shape_builder_merge_unites_the_faces_another_shape_divides() {
    // The rectangle's left edge runs through the middle of point 1.
    let on_edge = star_point(1, 60.0);
    let front = shapes::rectangle(Rect::new(on_edge.x, 100.0, 320.0, 300.0));
    let (rest, _) = star_rest(&[front], &[], false);
    let gap = distance_to_outline(&rest.path, on_edge);
    assert!(gap > 5.0, "the star's rest has no edge along the rectangle: {gap} pt");
    let off = distance_to_outline(&rest.path, star_crossing(1));
    assert!(off < 0.01, "the star's own edge stays: {off} pt");
}

/// An open line of a compound path beside some of its faces does not set them apart from the
/// others, so another shape's edge between them is not kept.
#[test]
fn shape_builder_merge_ignores_open_subpaths_when_grouping_faces() {
    let mut path = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
    for x in [-20.0, 120.0] {
        path.subpaths.push(SubPath::polyline(&[Point::new(x, 40.0), Point::new(x, 0.0)], false));
    }
    let shapes =
        [po::Shape::new(path, FillRule::NonZero, 0), po::Shape::new(shapes::rectangle(Rect::new(-50.0, 50.0, 150.0, 150.0)), FillRule::NonZero, 1)];
    let regions = po::shape_builder(&shapes, false).regions;
    let kept: Vec<_> = regions.iter().filter(|r| r.sources.contains(&0)).collect();
    assert_eq!(kept.len(), 2);
    let (groups, limited) = super::map::by_winding(&shapes[0], &kept);
    assert!(!limited);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].1.len(), 2);
}

/// An edge deleted between two faces a path that crosses itself keeps goes from both of them, and
/// the other edges between its faces stay (#12847).
#[test]
fn shape_builder_erase_takes_a_crossing_edge_from_the_faces_on_both_sides() {
    let (rest, _) = star_rest(&[], &[star_crossing(1)], true);
    let gap = distance_to_outline(&rest.path, star_crossing(1));
    assert!(gap > 5.0, "nothing runs along the deleted edge: {gap} pt");
    for k in [2, 3, 4] {
        let off = distance_to_outline(&rest.path, star_crossing(k));
        assert!(off < 0.01, "the edge under point {k} is {off} pt away");
    }
}

#[test]
fn shape_builder_keeps_a_line_under_an_edge_in_front_and_alt_click_there_takes_the_edge() {
    // A line from (0, 50) to (200, 50), then a rectangle in front of it whose bottom edge lies
    // along its left half.
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let mut s = Selection::default();
    let line = PathData::new(vec![SubPath::polyline(&[Point::new(0.0, 50.0), Point::new(200.0, 50.0)], false)]);
    for (k, path) in [line, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0))].into_iter().enumerate() {
        let id = d.alloc_id();
        d.insert(Some(l), k, Node::path(id, path, Appearance::default_art())).unwrap();
        s.add(id);
    }
    let map = map_of(&d, &s);
    let under = map.lines.iter().any(|(piece, b)| piece.key == 0 && b.x1 <= 100.5 && (b.y0 - 50.0).abs() < 1e-6 && b.width() > 99.0);
    assert!(under, "the line keeps its piece under the rectangle's edge: {:?}", map.lines.iter().map(|(_, b)| b).collect::<Vec<_>>());
    assert!(matches!(map.hit(Point::new(50.0, 51.0), Some(4.0)), Some(Hit::Edge(_))), "the rectangle in front is hit");
    assert!(matches!(map.hit(Point::new(150.0, 51.0), Some(4.0)), Some(Hit::Line(_))));
}

#[test]
fn shape_builder_alt_click_on_coincident_lines_takes_the_front_one() {
    // Two lines from (0, 50) to (200, 50), crossed by a line at x = 100: each keeps its own
    // pieces, and a hit where they lie on each other takes the piece of the line in front.
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let mut s = Selection::default();
    let line = |a: (f64, f64), b: (f64, f64)| PathData::new(vec![SubPath::polyline(&[Point::new(a.0, a.1), Point::new(b.0, b.1)], false)]);
    let paths = [line((0.0, 50.0), (200.0, 50.0)), line((0.0, 50.0), (200.0, 50.0)), line((100.0, 0.0), (100.0, 100.0))];
    for (k, path) in paths.into_iter().enumerate() {
        let id = d.alloc_id();
        d.insert(Some(l), k, Node::path(id, path, Appearance::default_art())).unwrap();
        s.add(id);
    }
    let map = map_of(&d, &s);
    for key in [0, 1] {
        assert_eq!(map.lines.iter().filter(|(piece, _)| piece.key == key).count(), 2, "line {key}: {:?}", map.lines);
    }
    for x in [50.0, 150.0] {
        let Some(Hit::Line(i)) = map.hit(Point::new(x, 51.0), Some(4.0)) else { panic!("no line hit at {x}") };
        assert_eq!(map.lines.get(i).map(|(piece, _)| piece.key), Some(1), "at {x}");
    }
}

#[test]
fn shape_builder_erase_drag_across_an_overlap_narrower_than_twice_the_tolerance_touches_it() {
    let (d, s) = sliver_rects();
    let map = map_of(&d, &s);
    let strip = map.region_at(Point::new(99.0, 50.0)).unwrap();
    // Every point of the strip is within 4 pt of its edges.
    let t = map.builder_hits_along(&[Point::new(50.0, 50.0), Point::new(150.0, 50.0)], Some(4.0));
    assert_eq!(t.regions.len(), 3, "{t:?}");
    assert!(t.regions.contains(&strip), "{t:?}");
    assert!(map.erased_edges(&t).is_empty(), "the strip's edges go with it");
    // A drag at a shallow angle goes about 10 pt through the strip and touches it too.
    let t = map.builder_hits_along(&[Point::new(90.0, 10.0), Point::new(106.0, 90.0)], Some(4.0));
    assert_eq!(t.regions.len(), 3, "{t:?}");
    // So does a drag that starts in the strip, and one that goes into it and back out.
    let t = map.builder_hits_along(&[Point::new(99.0, 50.0), Point::new(150.0, 50.0)], Some(4.0));
    assert!(t.regions.contains(&strip), "{t:?}");
    let t = map.builder_hits_along(&[Point::new(50.0, 50.0), Point::new(99.0, 50.0), Point::new(50.0, 51.0)], Some(4.0));
    assert!(t.regions.contains(&strip), "{t:?}");
    // Merging is unchanged, and so is the plain hit test other tools use.
    assert_eq!(map.builder_hit(Point::new(99.0, 50.0), Some(4.0)), Some(Hit::Region(strip)));
    assert!(matches!(map.hit(Point::new(99.0, 50.0), Some(4.0)), Some(Hit::Edge(_))));
    assert_eq!(map.builder_hit(Point::new(99.0, 50.0), None), Some(Hit::Region(strip)));
}

#[test]
fn shape_builder_erase_drag_across_a_thin_bar_touches_it_from_either_side() {
    // A 1.5 pt bar inside a square, and the same bar on its own.
    let bar = Rect::new(49.0, 10.0, 50.5, 90.0);
    for rs in [vec![Rect::new(0.0, 0.0, 100.0, 100.0), bar], vec![bar]] {
        let (d, s) = rects(&rs);
        let map = map_of(&d, &s);
        let inner = map.region_at(Point::new(49.75, 50.0)).unwrap();
        let t = map.builder_hits_along(&[Point::new(20.0, 50.0), Point::new(80.0, 50.0)], Some(4.0));
        assert!(t.regions.contains(&inner), "{rs:?}: {t:?}");
        assert_eq!(t.regions.len(), rs.len(), "{rs:?}: {t:?}");
        // 0.1 pt from an end, the nearest outline is the end, and the bar is still 1.5 pt
        // across from its sides: a click there and a drag across the bar there touch it.
        assert_eq!(map.builder_hit(Point::new(49.75, 10.1), Some(4.0)), Some(Hit::Region(inner)), "{rs:?}");
        assert_eq!(map.builder_hit(Point::new(49.75, 89.9), Some(4.0)), Some(Hit::Region(inner)), "{rs:?}");
        let t = map.builder_hits_along(&[Point::new(20.0, 10.1), Point::new(80.0, 10.1)], Some(4.0));
        assert!(t.regions.contains(&inner), "{rs:?}: {t:?}");
    }
    // Near a corner of the square, both of its edges there are close, and the square is wide
    // across from each: the edge is touched.
    let (d, s) = rects(&[Rect::new(0.0, 0.0, 100.0, 100.0), bar]);
    let map = map_of(&d, &s);
    assert!(matches!(map.builder_hit(Point::new(1.0, 1.0), Some(4.0)), Some(Hit::Edge(_))));
    // So it is when the square's top edge has a point 2 pt from the corner: the end of the
    // segment past that point is not where the square is narrow.
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let pts = [(0.0, 0.0), (2.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)].map(|(x, y)| Point::new(x, y));
    let path = PathData::new(vec![SubPath::polyline(&pts, true)]);
    d.insert(Some(l), 0, Node::path(id, path, Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.add(id);
    let map = map_of(&d, &s);
    let square = map.region_at(Point::new(50.0, 50.0)).unwrap();
    assert_eq!(map.regions[square].1.segments().count(), 5, "the point on the top edge stays");
    assert!(matches!(map.builder_hit(Point::new(1.0, 1.0), Some(4.0)), Some(Hit::Edge(_))));
    // A bar whose sides each have a point level with a click 0.1 pt from its end: the click
    // and a drag across the bar there still touch the bar.
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let pts = [(49.0, 10.0), (50.5, 10.0), (50.5, 10.1), (50.5, 90.0), (49.0, 90.0), (49.0, 10.1)].map(|(x, y)| Point::new(x, y));
    let path = PathData::new(vec![SubPath::polyline(&pts, true)]);
    d.insert(Some(l), 0, Node::path(id, path, Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.add(id);
    let map = map_of(&d, &s);
    let split = map.region_at(Point::new(49.75, 50.0)).unwrap();
    assert_eq!(map.regions[split].1.segments().count(), 6, "the points on the sides stay");
    assert_eq!(map.builder_hit(Point::new(49.75, 10.1), Some(4.0)), Some(Hit::Region(split)));
    let t = map.builder_hits_along(&[Point::new(20.0, 10.1), Point::new(80.0, 10.1)], Some(4.0));
    assert!(t.regions.contains(&split), "{t:?}");
}

#[test]
fn shape_builder_erase_drag_along_an_edge_does_not_touch_the_regions_beside_it() {
    let (d, s) = grid();
    let map = map_of(&d, &s);
    // 1 pt above the edges between the top row and the middle one, through all three squares.
    let t = map.builder_hits_along(&[Point::new(50.0, 99.0), Point::new(250.0, 99.0)], Some(4.0));
    assert!(t.regions.is_empty(), "{t:?}");
    assert!(!t.edges.is_empty());
    // Crossing the edge 2 pt before a junction clips the square below without touching it.
    let pts = [Point::new(50.0, 99.0), Point::new(97.0, 99.0), Point::new(99.0, 101.0), Point::new(150.0, 101.0)];
    let t = map.builder_hits_along(&pts, Some(4.0));
    let clipped = map.region_at(Point::new(99.0, 101.0)).unwrap();
    assert!(!t.regions.contains(&clipped), "{t:?}");
}

#[test]
fn shape_builder_alt_hover_over_a_narrow_overlap_highlights_it() {
    let (d, s) = sliver_rects();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    let alt = Mods { alt: true, ..Default::default() };
    t.pointer(&cx, &ev(PointerKind::Move, 99.0, 50.0).with_mods(alt));
    let strip = t.cache.built.map.region_at(Point::new(99.0, 50.0));
    assert_eq!(t.hover, strip.map(Hit::Region));
    // Beside a wide region, the edge.
    t.pointer(&cx, &ev(PointerKind::Move, 50.0, 99.0).with_mods(alt));
    assert!(matches!(t.hover, Some(Hit::Edge(_))), "{:?}", t.hover);
}

#[test]
fn shape_builder_alt_drag_highlights_an_overlap_it_crosses_over_two_moves() {
    let (d, s) = sliver_rects();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    let alt = Mods { alt: true, ..Default::default() };
    t.pointer(&cx, &ev(PointerKind::Down, 50.0, 50.0).with_mods(alt));
    // One move ends inside the strip, and the next one leaves it.
    t.pointer(&cx, &ev(PointerKind::Drag, 99.0, 50.0).with_mods(alt));
    t.pointer(&cx, &ev(PointerKind::Drag, 150.0, 50.0).with_mods(alt));
    assert_eq!(t.touched.regions.len(), 3, "{:?}", t.touched);
    assert!(t.cache.built.map.erased_edges(&t.touched).is_empty());
    let acts = t.pointer(&cx, &ev(PointerKind::Up, 150.0, 50.0).with_mods(alt));
    let Action::Exec(id, v) = &acts[0] else { panic!("{acts:?}") };
    assert_eq!((id.as_str(), &v["erase"], &v["tolerance"]), ("shapeBuilder.merge", &json!(true), &json!(4.0)));
}

/// A 3×3 grid of touching 100 pt squares from (0, 0) to (300, 300), selected.
fn grid() -> (Document, Selection) {
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let mut s = Selection::default();
    for k in 0..9 {
        let (x, y) = ((k % 3) as f64 * 100.0, (k / 3) as f64 * 100.0);
        let id = d.alloc_id();
        d.insert(Some(l), k, Node::path(id, shapes::rectangle(Rect::new(x, y, x + 100.0, y + 100.0)), Appearance::default_art())).unwrap();
        s.add(id);
    }
    (d, s)
}

/// The paths of an overlay list (a shaded region draws two: its mesh and its outline), and its
/// marquees.
fn paths_and_marquees(ov: &[Overlay]) -> (usize, Vec<Rect>) {
    let paths = ov.iter().filter(|o| matches!(o, Overlay::Path { .. })).count();
    (paths, ov.iter().filter_map(|o| if let Overlay::Marquee(r) = o { Some(*r) } else { None }).collect())
}

#[test]
fn shape_builder_shift_drag_highlights_and_merges_every_region_in_its_marquee() {
    let (d, s) = grid();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    let shift = Mods { shift: true, ..Default::default() };
    t.pointer(&cx, &ev(PointerKind::Down, 250.0, 250.0).with_mods(shift));
    // Shift may be let go once the drag is on.
    t.pointer(&cx, &ev(PointerKind::Drag, 150.0, 150.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 50.0, 50.0));
    assert_eq!(t.touched.regions.len(), 9, "{:?}", t.touched);
    assert_eq!(t.touched.regions[0], t.cache.built.map.region_at(Point::new(250.0, 250.0)).unwrap(), "where the drag started comes first");
    assert_eq!(paths_and_marquees(&t.overlays(&cx)), (18, vec![Rect::new(50.0, 50.0, 250.0, 250.0)]), "nine regions, no trail");
    let acts = t.pointer(&cx, &ev(PointerKind::Up, 50.0, 50.0));
    let Action::Exec(id, v) = &acts[0] else { panic!("{acts:?}") };
    assert_eq!((id.as_str(), &v["rect"], &v["erase"]), ("shapeBuilder.merge", &json!([250.0, 250.0, -200.0, -200.0]), &json!(false)));
    assert!(v.get("points").is_none(), "{v}");
    assert!(t.overlays(&cx).iter().all(|o| !matches!(o, Overlay::Marquee(_))), "the marquee goes with the drag");
}

#[test]
fn shape_builder_alt_shift_drag_marks_the_regions_in_its_marquee_for_deleting() {
    let (d, s) = grid();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    let alt_shift = Mods { alt: true, shift: true, ..Default::default() };
    // A narrow marquee down the middle column.
    t.pointer(&cx, &ev(PointerKind::Down, 140.0, 50.0).with_mods(alt_shift));
    t.pointer(&cx, &ev(PointerKind::Drag, 160.0, 250.0).with_mods(alt_shift));
    assert_eq!(t.touched.regions.len(), 3);
    let ov = t.overlays(&cx);
    assert!(ov.iter().all(|o| matches!(o, Overlay::Marquee(_) | Overlay::Path { color: HIGHLIGHT_RED, .. })), "{ov:?}");
    assert_eq!(paths_and_marquees(&ov).0, 6, "three regions");
    let acts = t.pointer(&cx, &ev(PointerKind::Up, 160.0, 250.0).with_mods(alt_shift));
    let Action::Exec(_, v) = &acts[0] else { panic!("{acts:?}") };
    assert_eq!((&v["rect"], &v["erase"]), (&json!([140.0, 50.0, 20.0, 200.0]), &json!(true)));
}

/// Without Shift a drag still touches what the pointer passes over; a Shift-click that does not
/// move is a click.
#[test]
fn shape_builder_drag_without_shift_and_shift_click_send_points() {
    let (d, s) = grid();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, 250.0, 250.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 150.0, 150.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 50.0, 50.0));
    assert_eq!(t.touched.regions.len(), 3, "the diagonal");
    let (paths, marquees) = paths_and_marquees(&t.overlays(&cx));
    assert_eq!((paths, marquees.len()), (7, 0), "three regions and the trail");
    let acts = t.pointer(&cx, &ev(PointerKind::Up, 50.0, 50.0));
    let Action::Exec(_, v) = &acts[0] else { panic!("{acts:?}") };
    assert_eq!(v["points"], json!([[250.0, 250.0], [150.0, 150.0], [50.0, 50.0]]));
    assert!(v.get("rect").is_none(), "{v}");
    let shift = Mods { shift: true, ..Default::default() };
    t.pointer(&cx, &ev(PointerKind::Down, 150.0, 150.0).with_mods(shift));
    assert_eq!(t.touched.regions.len(), 1);
    let acts = t.pointer(&cx, &ev(PointerKind::Up, 150.0, 150.0).with_mods(shift));
    let Action::Exec(_, v) = &acts[0] else { panic!("{acts:?}") };
    assert_eq!((&v["points"], v.get("rect")), (&json!([[150.0, 150.0]]), None));
}

#[test]
fn marquee_regions_touch_crossed_outlines_held_anchors_and_the_region_around_it() {
    let (d, s) = grid();
    let (map, _) = BuilderMap::new(&d, &sorted_roots(&d, &s.objects), false, true);
    let at = |x: f64, y: f64| map.region_at(Point::new(x, y)).unwrap();
    // Wholly inside the middle square, then crossing into the one to its right.
    assert_eq!(map.regions_in_marquee(Point::new(120.0, 120.0), Point::new(180.0, 180.0)), [at(150.0, 150.0)]);
    assert_eq!(map.regions_in_marquee(Point::new(120.0, 120.0), Point::new(220.0, 180.0)), [at(150.0, 150.0), at(250.0, 150.0)]);
    // Ending on a shared side does not reach the square past it.
    assert_eq!(map.regions_in_marquee(Point::new(120.0, 120.0), Point::new(200.0, 180.0)), [at(150.0, 150.0)]);
    // Around the whole grid, from outside it: every square, with no region under either corner.
    assert_eq!(map.regions_in_marquee(Point::new(-10.0, -10.0), Point::new(310.0, 310.0)).len(), 9);
    assert!(map.regions_in_marquee(Point::new(400.0, 400.0), Point::new(450.0, 450.0)).is_empty());
    // Where the drag started first, then where it ends, whichever way it runs.
    for (a, b) in [((50.0, 50.0), (250.0, 250.0)), ((250.0, 250.0), (50.0, 50.0)), ((250.0, 50.0), (50.0, 250.0))] {
        let got = map.regions_in_marquee(a.into(), b.into());
        assert_eq!((got.len(), got[0], got[1]), (9, at(a.0, a.1), at(b.0, b.1)), "{a:?} to {b:?}");
    }
}

/// With In Merge Mode, Clicking Stroke Splits the Path on, a Shift-drag that starts on a stroke
/// sends its marquee and no split, however little it moves; a Shift-click there splits the
/// stroke as a click does.
#[test]
fn shape_builder_shift_drag_on_a_stroke_merges_and_a_shift_click_splits() {
    let (d, s) = corner_rects();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    t.set_option("clickStrokeSplitsPath", &json!(true));
    let shift = Mods { shift: true, ..Default::default() };
    // 1 pt outside A's left side, a move of less than 3 pixels, and one across the art.
    for (to, rect) in [((0.5, 26.0), json!([-1.0, 25.0, 1.5, 1.0])), ((75.0, 75.0), json!([-1.0, 25.0, 76.0, 50.0]))] {
        t.pointer(&cx, &ev(PointerKind::Move, -1.0, 25.0));
        t.pointer(&cx, &ev(PointerKind::Down, -1.0, 25.0).with_mods(shift));
        t.pointer(&cx, &ev(PointerKind::Drag, to.0, to.1).with_mods(shift));
        let acts = t.pointer(&cx, &ev(PointerKind::Up, to.0, to.1).with_mods(shift));
        let [Action::Exec(_, v)] = acts.as_slice() else { panic!("{acts:?}") };
        assert_eq!((&v["rect"], v.get("points"), v.get("splitStroke")), (&rect, None, None), "{v}");
    }
    t.pointer(&cx, &ev(PointerKind::Move, -1.0, 25.0));
    t.pointer(&cx, &ev(PointerKind::Down, -1.0, 25.0).with_mods(shift));
    let acts = t.pointer(&cx, &ev(PointerKind::Up, -1.0, 25.0).with_mods(shift));
    let [Action::Exec(_, v)] = acts.as_slice() else { panic!("{acts:?}") };
    assert_eq!((&v["splitStroke"], &v["points"], v.get("rect")), (&json!(true), &json!([[-1.0, 25.0]]), None), "{v}");
}

/// While a Shift-drag that started over a stroke a click would split draws its marquee, the
/// pointer shows the Shape Builder, not the scissors, and the stroke is not highlighted.
#[test]
fn shape_builder_shift_drag_shows_no_scissors_or_stroke_highlight() {
    let (d, s) = corner_rects();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    t.set_option("clickStrokeSplitsPath", &json!(true));
    let shift = Mods { shift: true, ..Default::default() };
    let highlighted = |ov: &[Overlay]| ov.iter().any(|o| matches!(o, Overlay::Path { color: STROKE_HIGHLIGHT, width: 3.0, .. }));
    t.pointer(&cx, &ev(PointerKind::Move, -1.0, 25.0));
    assert_eq!(t.cursor(&cx, Point::new(-1.0, 25.0), shift), Cursor::Scissors);
    assert!(highlighted(&t.overlays(&cx)));
    t.pointer(&cx, &ev(PointerKind::Down, -1.0, 25.0).with_mods(shift));
    t.pointer(&cx, &ev(PointerKind::Drag, 75.0, 75.0).with_mods(shift));
    let ov = t.overlays(&cx);
    assert!(ov.iter().any(|o| matches!(o, Overlay::Marquee(_))) && !highlighted(&ov), "{ov:?}");
    assert_eq!(t.cursor(&cx, Point::new(75.0, 75.0), shift), Cursor::ShapeBuilder);
}

/// When the pointer leaves the canvas, the Shape Builder's region or stroke highlight and its
/// cursor swatch preview go.
#[test]
fn shape_builder_hover_ended_drops_the_highlight_and_the_swatch_preview() {
    let (d, s) = corner_rects();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    for (key, v) in [("pickColorFrom", json!("swatches")), ("cursorSwatchPreview", json!(true)), ("clickStrokeSplitsPath", json!(true))] {
        t.set_option(key, &v);
    }
    // Over a region, then over a stroke a click would split.
    for (x, y) in [(25.0, 25.0), (-1.0, 25.0)] {
        t.pointer(&cx, &ev(PointerKind::Move, x, y));
        let ov = t.overlays(&cx);
        assert!(ov.iter().any(|o| matches!(o, Overlay::Swatch { .. })) && ov.iter().any(|o| matches!(o, Overlay::Path { .. })), "{ov:?}");
        t.hover_ended(&cx);
        assert!(t.overlays(&cx).is_empty());
    }
}

/// A map of a large selection that arrives after the pointer leaves the canvas highlights nothing
/// under the point where the pointer was last seen.
#[test]
fn shape_builder_map_arriving_after_hover_ended_highlights_nothing() {
    let (d, s) = square_row(40);
    let p = paint();
    let cx = ToolContext { revision: (1, 1), ..cx(&d, &s, &p) };
    let mut t = ShapeBuilderTool::default();
    t.pointer(&cx, &ev(PointerKind::Move, 15.0, 10.0));
    assert!(t.waiting() && t.hover.is_none(), "the map is built on another thread");
    t.hover_ended(&cx);
    t.poll(&cx, true);
    assert!(!t.waiting());
    assert!(t.hover.is_none() && t.overlays(&cx).is_empty(), "{:?}", t.hover);
}

/// Marks the map the tool has as one whose gap search passed its work limit.
fn limit_gaps(t: &mut ShapeBuilderTool) {
    Arc::get_mut(&mut t.cache.built.map).expect("only the tool holds its map").gaps_limited = std::sync::OnceLock::from(true);
}

/// Holds back the map `t` has on another thread, however soon it is built: it arrives when the
/// returned function runs, as one whose gap search passed its work limit.
#[cfg(not(target_arch = "wasm32"))]
fn hold_map(t: &mut ShapeBuilderTool) -> impl FnOnce() + use<> {
    let (send, done) = std::sync::mpsc::channel();
    let pending = t.cache.pending.as_mut().expect("the map is built on another thread");
    let built = std::mem::replace(&mut pending.done, done);
    move || {
        let mut built = built.recv().unwrap();
        Arc::get_mut(&mut built.map).expect("only the result holds its map").gaps_limited = std::sync::OnceLock::from(true);
        assert!(send.send(built).is_ok());
    }
}

/// Over a map whose gap search passed its work limit, a region, an edge in erase mode and a stroke
/// that a click would split do not highlight: a tooltip at the pointer gives the reason and the
/// pointer shows that a click is refused. Away from them there is neither.
#[test]
fn shape_builder_hover_says_why_a_limited_gap_search_refuses_it() {
    let (d, a, b) = two_rects();
    let mut s = Selection::default();
    s.set([a, b]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    t.set_option("clickStrokeSplitsPath", &json!(true));
    t.pointer(&cx, &ev(PointerKind::Move, 75.0, 50.0));
    limit_gaps(&mut t);
    let alt = Mods { alt: true, ..Default::default() };
    for (what, at, mods) in [
        ("a region", Point::new(75.0, 50.0), Mods::default()),
        ("a stroke to split", Point::new(-1.0, 50.0), Mods::default()),
        ("an edge to erase", Point::new(-1.0, 50.0), alt),
    ] {
        t.pointer(&cx, &ev(PointerKind::Move, at.x, at.y).with_mods(mods));
        assert_eq!(t.overlays(&cx), vec![gaps_limited_tip(&cx, at)], "{what}");
        assert_eq!(t.cursor(&cx, at, mods), Cursor::NotAllowed, "{what}");
    }
    let away = Point::new(300.0, 300.0);
    t.pointer(&cx, &ev(PointerKind::Move, away.x, away.y));
    assert!(t.overlays(&cx).is_empty());
    assert_eq!(t.cursor(&cx, away, Mods::default()), Cursor::ShapeBuilder);
    t.pointer(&cx, &ev(PointerKind::Move, 75.0, 50.0));
    t.hover_ended(&cx);
    assert!(t.overlays(&cx).is_empty(), "the tooltip goes with the hover");
}

/// A drag or a marquee over a map whose gap search passed its work limit highlights no region,
/// runs no command and gives the reason when it is released. A gesture that touches nothing keeps
/// its own status, and the next one that merges clears the reason.
#[test]
fn shape_builder_gesture_over_a_limited_gap_search_gives_the_reason() {
    let (d, a, b) = two_rects();
    let mut s = Selection::default();
    s.set([a, b]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    t.pointer(&cx, &ev(PointerKind::Move, 25.0, 50.0));
    limit_gaps(&mut t);
    let to = Point::new(75.0, 50.0);
    for shift in [false, true] {
        let mods = Mods { shift, ..Default::default() };
        t.pointer(&cx, &ev(PointerKind::Down, 25.0, 40.0).with_mods(mods));
        t.pointer(&cx, &ev(PointerKind::Drag, to.x, to.y).with_mods(mods));
        assert_eq!(t.touched.regions.len(), 2, "shift: {shift}");
        let ov = t.overlays(&cx);
        assert!(matches!(ov.as_slice(), [Overlay::Path { .. } | Overlay::Marquee(_)]), "only the drag's own line or marquee: {ov:?}");
        assert_eq!(t.cursor(&cx, to, mods), Cursor::NotAllowed);
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, to.x, to.y).with_mods(mods)), status(GAPS_LIMITED), "shift: {shift}");
    }
    t.pointer(&cx, &ev(PointerKind::Down, 300.0, 300.0));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 300.0, 300.0)), status(NO_REGION));
    t.pointer(&cx, &ev(PointerKind::Down, to.x, to.y));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, to.x, to.y)), status(GAPS_LIMITED));
    // The map is built again, within the limit.
    t.cache.clear();
    t.pointer(&cx, &ev(PointerKind::Down, to.x, to.y));
    let acts = t.pointer(&cx, &ev(PointerKind::Up, to.x, to.y));
    let [Action::Status(clear), Action::Exec(id, _)] = acts.as_slice() else { panic!("{acts:?}") };
    assert_eq!((clear.as_str(), id.as_str()), ("", "shapeBuilder.merge"));
}

/// Over a map whose gap search passed its work limit, the tooltip and the pointer follow where the
/// pointer is after a refused drag, and go when Escape cancels one or an option puts the map away.
#[test]
fn shape_builder_refusal_goes_with_what_the_pointer_is_over() {
    let (d, a, b) = two_rects();
    let mut s = Selection::default();
    s.set([a, b]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    t.set_option("clickStrokeSplitsPath", &json!(true));
    let (region, stroke, away) = (Point::new(75.0, 50.0), Point::new(-1.0, 50.0), Point::new(300.0, 300.0));
    // Also within the limit, a drag off a stroke that builds nothing leaves no highlight there.
    let off = Point::new(-60.0, 50.0);
    for (kind, at) in [(PointerKind::Move, stroke), (PointerKind::Down, stroke), (PointerKind::Drag, off), (PointerKind::Up, off)] {
        t.pointer(&cx, &ev(kind, at.x, at.y));
    }
    assert!(t.overlays(&cx).is_empty(), "dragged off the stroke");
    t.pointer(&cx, &ev(PointerKind::Move, region.x, region.y));
    limit_gaps(&mut t);
    for (from, to, over) in [(region, away, false), (away, region, true)] {
        // The last drag event is at the release, or still where the drag started.
        for dragged in [to, from] {
            t.pointer(&cx, &ev(PointerKind::Move, from.x, from.y));
            t.pointer(&cx, &ev(PointerKind::Down, from.x, from.y));
            t.pointer(&cx, &ev(PointerKind::Drag, dragged.x, dragged.y));
            assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, to.x, to.y)), status(GAPS_LIMITED));
            assert_eq!(t.overlays(&cx).contains(&gaps_limited_tip(&cx, to)), over, "released at {to:?}, dragged to {dragged:?}");
            assert_eq!(t.cursor(&cx, to, Mods::default()) == Cursor::NotAllowed, over, "released at {to:?}, dragged to {dragged:?}");
        }
    }
    // A press goes with what is under it, and not with the last hover.
    for (hovered, pressed, want) in [(stroke, away, Cursor::ShapeBuilder), (away, stroke, Cursor::NotAllowed)] {
        t.pointer(&cx, &ev(PointerKind::Move, hovered.x, hovered.y));
        t.pointer(&cx, &ev(PointerKind::Down, pressed.x, pressed.y));
        assert_eq!(t.cursor(&cx, pressed, Mods::default()), want, "pressed at {pressed:?}");
        t.key(&cx, ToolKey::Escape, Mods::default());
    }
    // A marquee splits no stroke, however small.
    let shift = Mods { shift: true, ..Mods::default() };
    t.pointer(&cx, &PointerEvent { mods: shift, ..ev(PointerKind::Down, stroke.x, stroke.y) });
    t.pointer(&cx, &PointerEvent { mods: shift, ..ev(PointerKind::Drag, stroke.x - 1.0, stroke.y + 1.0) });
    assert_eq!(t.cursor(&cx, stroke, shift), Cursor::ShapeBuilder, "a small marquee");
    t.key(&cx, ToolKey::Escape, Mods::default());
    t.pointer(&cx, &ev(PointerKind::Move, stroke.x, stroke.y));
    t.pointer(&cx, &ev(PointerKind::Down, stroke.x, stroke.y));
    t.pointer(&cx, &ev(PointerKind::Drag, off.x, off.y));
    assert_eq!(t.cursor(&cx, off, Mods::default()), Cursor::ShapeBuilder, "no longer a click on the stroke");
    t.pointer(&cx, &ev(PointerKind::Drag, away.x, away.y));
    t.key(&cx, ToolKey::Escape, Mods::default());
    assert!(t.overlays(&cx).is_empty(), "Escape");
    assert_eq!(t.cursor(&cx, away, Mods::default()), Cursor::ShapeBuilder);
    t.pointer(&cx, &ev(PointerKind::Move, region.x, region.y));
    assert_eq!(t.cursor(&cx, region, Mods::default()), Cursor::NotAllowed);
    t.set_option("gapDetection", &json!(false));
    assert!(t.overlays(&cx).is_empty(), "an option changed");
    assert_eq!(t.cursor(&cx, region, Mods::default()), Cursor::ShapeBuilder);
    // An option changed during a press: the release is over the map with the new option.
    t.pointer(&cx, &ev(PointerKind::Move, region.x, region.y));
    limit_gaps(&mut t);
    t.pointer(&cx, &ev(PointerKind::Down, region.x, region.y));
    t.set_option("gapDetection", &json!(false));
    let acts = t.pointer(&cx, &ev(PointerKind::Up, region.x, region.y));
    assert!(matches!(acts.last(), Some(Action::Exec(id, _)) if id == "shapeBuilder.merge"), "{acts:?}");
}

/// Under a pointer that does not move, the refusal, the region's highlight and the stroke's go when
/// a command changes the selection or the document, and the next move hovers what is there. A held
/// press keeps its refusal over an edit that leaves the selected paths as they were, as its release
/// is refused then too.
#[test]
fn shape_builder_hover_goes_when_the_selection_or_the_document_changes() {
    let (d, a, b) = two_rects();
    let (mut s, none) = (Selection::default(), Selection::default());
    s.set([a, b]);
    let mut one = Selection::default();
    one.set([a]);
    let p = paint();
    let shown = ToolContext { revision: (1, 1), ..cx(&d, &s, &p) };
    let later = [
        ("nothing selected", ToolContext { revision: (1, 1), ..cx(&d, &none, &p) }),
        ("one path selected", ToolContext { revision: (1, 1), ..cx(&d, &one, &p) }),
        ("an edit", ToolContext { revision: (1, 2), ..cx(&d, &s, &p) }),
    ];
    let (region, stroke) = (Point::new(75.0, 50.0), Point::new(-1.0, 50.0));
    for limited in [false, true] {
        for (at, over) in [(region, Cursor::ShapeBuilder), (stroke, Cursor::Scissors)] {
            for (what, now) in &later {
                let case = format!("{what}, pointer at {at:?}, limited: {limited}");
                let mut t = ShapeBuilderTool::default();
                t.set_option("clickStrokeSplitsPath", &json!(true));
                t.pointer(&shown, &ev(PointerKind::Move, at.x, at.y));
                if limited {
                    limit_gaps(&mut t);
                }
                assert!(!t.overlays(&shown).is_empty(), "{case}");
                assert_eq!(t.cursor(&shown, at, Mods::default()), if limited { Cursor::NotAllowed } else { over }, "{case}");
                assert_eq!(t.overlays(now), vec![], "{case}");
                assert_eq!(t.cursor(now, at, Mods::default()), Cursor::ShapeBuilder, "{case}");
                t.pointer(now, &ev(PointerKind::Move, at.x, at.y));
                assert_eq!(t.overlays(now).is_empty(), now.selection.is_empty(), "{case}, after a move");
            }
        }
    }
    let mut t = ShapeBuilderTool::default();
    t.pointer(&shown, &ev(PointerKind::Move, region.x, region.y));
    limit_gaps(&mut t);
    let copy = d.clone();
    let saved = ToolContext { revision: (1, 1), ..cx(&copy, &s, &p) };
    assert_eq!(t.cursor(&saved, region, Mods::default()), Cursor::NotAllowed, "a copy at the same revision, as a save makes");
    t.pointer(&shown, &ev(PointerKind::Down, region.x, region.y));
    let (_, edited) = &later[2];
    assert_eq!(t.cursor(edited, region, Mods::default()), Cursor::NotAllowed, "a press held over an edit");
    assert_eq!(t.pointer(edited, &ev(PointerKind::Up, region.x, region.y)), status(GAPS_LIMITED));
}

/// A gesture made while the map was being built, over one whose gap search passes its work limit,
/// gives the reason once the map is there; the tooltip is for where the pointer has moved since, or
/// for where the gesture was released.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn shape_builder_refuses_a_gesture_made_while_a_limited_map_was_built() {
    let (d, s) = square_row(200);
    let p = paint();
    let cx1 = ToolContext { revision: (1, 1), ..cx(&d, &s, &p) };
    let away = Point::new(35.0, 300.0);
    for release in [Point::new(35.0, 10.0), away] {
        let mut t = ShapeBuilderTool::default();
        t.pointer(&cx1, &ev(PointerKind::Move, 15.0, 10.0));
        let send_limited = hold_map(&mut t);
        for e in [ev(PointerKind::Down, 15.0, 10.0), ev(PointerKind::Drag, 30.0, 10.0), ev(PointerKind::Up, release.x, release.y)] {
            assert!(t.pointer(&cx1, &e).is_empty());
        }
        assert!(t.deferred_released(), "the gesture waits for the map");
        if release != away {
            t.pointer(&cx1, &ev(PointerKind::Move, away.x, away.y));
        }
        send_limited();
        assert_eq!(t.poll(&cx1, false), status(GAPS_LIMITED), "released at {release:?}");
        assert!(t.overlays(&cx1).is_empty(), "released at {release:?}: the pointer is off the squares");
        assert_eq!(t.cursor(&cx1, away, Mods::default()), Cursor::ShapeBuilder, "released at {release:?}");
    }
}

/// Over a map whose gap search passed its work limit, the tooltip and the pointer after a refused
/// gesture go with Alt as it is held then, and not with the mode the gesture started in: just
/// outside a square, only erase mode is over its edge. The gesture is refused at its release, or
/// once the map it waited for is there, with the key changed by the release or by a move after it.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn shape_builder_refusal_after_a_gesture_follows_the_alt_key() {
    let (d, s) = square_row(200);
    let p = paint();
    let cx1 = ToolContext { revision: (1, 1), ..cx(&d, &s, &p) };
    let (inside, edge) = (Point::new(15.0, 10.0), Point::new(15.0, -1.0));
    let held = |alt: bool| Mods { alt, ..Default::default() };
    for (waits, moved) in [(false, false), (true, false), (true, true)] {
        for (pressed, now) in [(false, true), (true, false)] {
            let case = format!("the map is waited for: {waits}, moved after the release: {moved}, Alt at the press: {pressed}");
            let mut t = ShapeBuilderTool::default();
            t.pointer(&cx1, &ev(PointerKind::Move, inside.x, inside.y).with_mods(held(pressed)));
            let mut send_limited = Some(hold_map(&mut t));
            if !waits && let Some(send) = send_limited.take() {
                send();
                t.poll(&cx1, false);
            }
            t.pointer(&cx1, &ev(PointerKind::Down, inside.x, inside.y).with_mods(held(pressed)));
            let released = ev(PointerKind::Up, edge.x, edge.y).with_mods(held(if moved { pressed } else { now }));
            let mut acts = t.pointer(&cx1, &released);
            if moved {
                t.pointer(&cx1, &ev(PointerKind::Move, edge.x, edge.y).with_mods(held(now)));
            }
            if let Some(send) = send_limited.take() {
                assert!(t.deferred_released(), "{case}");
                send();
                acts.extend(t.poll(&cx1, false));
            }
            assert_eq!(acts, status(GAPS_LIMITED), "{case}");
            let tips = if now { vec![gaps_limited_tip(&cx1, edge)] } else { vec![] };
            assert_eq!(t.overlays(&cx1), tips, "{case}");
            assert_eq!(t.cursor(&cx1, edge, held(now)), if now { Cursor::NotAllowed } else { Cursor::ShapeBuilder }, "{case}");
        }
    }
}

/// A finder that has found an area gives another point of it the same area, and a point of the next
/// region that region's own, as a new finder does.
#[test]
fn area_finder_gives_each_region_its_own_area_after_another() {
    let (d, a, b) = two_rects();
    let new = || AreaFinder::new(&d, &[a, b], None, 0.0, true);
    let mut kept = new();
    let mut found = vec![];
    for x in [25.0, 30.0, 75.0, 125.0, 25.0] {
        let p = Point::new(x, 50.0);
        let area = kept.find(p).expect("the squares enclose it");
        assert_eq!(Some(&area), new().find(p).as_ref(), "{p:?}");
        found.push(area);
    }
    assert_eq!(found[0], found[1]);
    assert_ne!(found[1], found[2]);
    assert_ne!(found[2], found[3]);
}

#[test]
fn shape_builder_stroke_options_round_trip_and_pick_the_side_under_the_pointer() {
    let (d, s) = corner_rects();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ShapeBuilderTool::default();
    let o = t.options();
    assert_eq!((&o["clickStrokeSplitsPath"], &o["highlightStroke"], &o["highlightColor"]), (&json!(false), &json!(true), &json!("#ff4f4f")));
    // With the option off, the pointer 1 pt outside A's left side highlights nothing.
    t.pointer(&cx, &ev(PointerKind::Move, -1.0, 25.0));
    assert!(t.overlays(&cx).is_empty());
    assert_eq!(t.cursor(&cx, Point::new(-1.0, 25.0), Mods::default()), Cursor::ShapeBuilder);
    t.set_option("clickStrokeSplitsPath", &json!(true));
    t.set_option("highlightColor", &json!("#00ff00"));
    // A value that is not a color, a color with an alpha part and a value that is not a switch are ignored.
    t.set_option("highlightColor", &json!("nope"));
    t.set_option("highlightColor", &json!("#ff000080"));
    t.set_option("highlightStroke", &json!("off"));
    let o = t.options();
    assert_eq!((&o["clickStrokeSplitsPath"], &o["highlightStroke"], &o["highlightColor"]), (&json!(true), &json!(true), &json!("#00ff00")));
    // On, the tool draws A's left side from corner to corner in the highlight color and shows the scissors.
    t.pointer(&cx, &ev(PointerKind::Move, -1.0, 25.0));
    let ov = t.overlays(&cx);
    let [Overlay::Path { path, color: [0, 0xff, 0], width: 3.0, .. }] = ov.as_slice() else { panic!("{ov:?}") };
    assert_eq!(path.bounding_box(), Rect::new(0.0, 0.0, 0.0, 100.0));
    assert_eq!(t.cursor(&cx, Point::new(-1.0, 25.0), Mods::default()), Cursor::Scissors);
    // With Alt the tool is in erase mode, which deletes edges and does not split them.
    let alt = Mods { alt: true, ..Default::default() };
    t.pointer(&cx, &ev(PointerKind::Move, -1.0, 25.0).with_mods(alt));
    assert_eq!(t.cursor(&cx, Point::new(-1.0, 25.0), alt), Cursor::ShapeBuilderErase);
    assert!(t.stroke.is_none());
    // A click splits; the command gets the point, the switch and the tolerance.
    t.pointer(&cx, &ev(PointerKind::Down, -1.0, 25.0));
    let acts = t.pointer(&cx, &ev(PointerKind::Up, -1.0, 25.0));
    let [Action::Exec(id, v)] = acts.as_slice() else { panic!("{acts:?}") };
    assert_eq!((id.as_str(), &v["splitStroke"], &v["erase"], &v["tolerance"]), ("shapeBuilder.merge", &json!(true), &json!(false), &json!(4.0)));
    // A release up to 3 pixels from the press is still a click, which splits where the press was.
    t.pointer(&cx, &ev(PointerKind::Down, -1.0, 25.0));
    t.pointer(&cx, &ev(PointerKind::Drag, -1.5, 26.0));
    let acts = t.pointer(&cx, &ev(PointerKind::Up, 0.5, 27.0));
    let [Action::Exec(_, v)] = acts.as_slice() else { panic!("{acts:?}") };
    assert_eq!((&v["splitStroke"], &v["points"]), (&json!(true), &json!([[-1.0, 25.0]])));
    // A release farther away is a drag, which splits nothing and says it touched no region.
    t.pointer(&cx, &ev(PointerKind::Down, -1.0, 25.0));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, -1.0, 30.0)), status(NO_REGION));
    // So is a Straight Line drag that goes away and ends back near the press.
    t.set_option("selection", &json!("straightLine"));
    t.pointer(&cx, &ev(PointerKind::Down, -1.0, 25.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 30.0, 25.0));
    let acts = t.pointer(&cx, &ev(PointerKind::Up, -0.5, 25.5));
    assert!(!acts.iter().any(|a| matches!(a, Action::Exec(_, v) if v.get("splitStroke").is_some())), "{acts:?}");
    t.set_option("selection", &json!("freeform"));
    // A drag merges as before and sends no switch; it clears the status the drag before it gave.
    t.pointer(&cx, &ev(PointerKind::Down, 25.0, 25.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 75.0, 75.0));
    let acts = t.pointer(&cx, &ev(PointerKind::Up, 75.0, 75.0));
    let [Action::Status(m), Action::Exec(_, v)] = acts.as_slice() else { panic!("{acts:?}") };
    assert!(m.is_empty(), "{m}");
    assert!(v.get("splitStroke").is_none(), "{v}");
}

#[test]
fn hatch_stays_inside_region() {
    let bp = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)).to_bezpath();
    let h = hatch(&bp, 4.0);
    let bb = h.bounding_box();
    assert!(bb.x0 >= -1e-6 && bb.y0 >= -1e-6 && bb.x1 <= 40.0 + 1e-6 && bb.y1 <= 20.0 + 1e-6);
    assert!(h.elements().len() > 10);
}

#[test]
fn hatch_far_from_the_origin_ends() {
    // At 1e17 a 4-point gap is below the coordinates' precision: adding it doesn't move the line.
    let bp = shapes::rectangle(Rect::new(0.0, 1e17, 64.0, 1e17 + 64.0)).to_bezpath();
    assert!(hatch(&bp, 4.0).elements().len() <= 2 * 402);
}

/// [`hatch`] as it tested every edge on every scanline, the reference the sweep must match.
fn hatch_every_edge(path: &BezPath, gap: f64) -> BezPath {
    let mut out = BezPath::new();
    let b = path.bounding_box();
    if b.width() <= 0.0 || b.height() <= 0.0 {
        return out;
    }
    let s = std::f64::consts::FRAC_1_SQRT_2;
    let rot = |p: Point| Point::new((p.x + p.y) * s, (p.y - p.x) * s);
    let unrot = |p: Point| Point::new((p.x - p.y) * s, (p.x + p.y) * s);
    let mut edges: Vec<(Point, Point)> = vec![];
    let mut first = Point::ZERO;
    let mut last = Point::ZERO;
    kurbo::flatten(path.iter(), gap.max(1e-3) * 0.1, |el| match el {
        kurbo::PathEl::MoveTo(p) => {
            if last != first {
                edges.push((rot(last), rot(first)));
            }
            first = p;
            last = p;
        }
        kurbo::PathEl::LineTo(p) => {
            edges.push((rot(last), rot(p)));
            last = p;
        }
        kurbo::PathEl::ClosePath => {
            if last != first {
                edges.push((rot(last), rot(first)));
            }
            last = first;
        }
        _ => {}
    });
    if last != first {
        edges.push((rot(last), rot(first)));
    }
    let (mut y0, mut y1) = (f64::INFINITY, f64::NEG_INFINITY);
    for (a, c) in &edges {
        y0 = y0.min(a.y.min(c.y));
        y1 = y1.max(a.y.max(c.y));
    }
    let gap = gap.max((y1 - y0) / 400.0).max(1e-6);
    let start = (y0 / gap).floor() * gap + gap * 0.5;
    let mut xs: Vec<f64> = vec![];
    for i in 0..402u32 {
        let y = start + f64::from(i) * gap;
        if y.partial_cmp(&y1) != Some(std::cmp::Ordering::Less) {
            break;
        }
        xs.clear();
        for (a, c) in &edges {
            if (a.y <= y) != (c.y <= y) {
                xs.push(a.x + (y - a.y) / (c.y - a.y) * (c.x - a.x));
            }
        }
        xs.sort_by(f64::total_cmp);
        for pair in xs.as_chunks::<2>().0 {
            out.move_to(unrot(Point::new(pair[0], y)));
            out.line_to(unrot(Point::new(pair[1], y)));
        }
    }
    out
}

/// A path's elements with every coordinate as its bits, so NaN and -0.0 compare exactly.
fn path_bits(p: &BezPath) -> Vec<(u8, Vec<u64>)> {
    let bits = |pts: &[Point]| pts.iter().flat_map(|p| [p.x.to_bits(), p.y.to_bits()]).collect();
    p.elements()
        .iter()
        .map(|el| match *el {
            kurbo::PathEl::MoveTo(a) => (0, bits(&[a])),
            kurbo::PathEl::LineTo(a) => (1, bits(&[a])),
            kurbo::PathEl::QuadTo(a, b) => (2, bits(&[a, b])),
            kurbo::PathEl::CurveTo(a, b, c) => (3, bits(&[a, b, c])),
            kurbo::PathEl::ClosePath => (4, vec![]),
        })
        .collect()
}

/// A closed polygon through `pts`.
fn polygon(pts: impl IntoIterator<Item = Point>) -> BezPath {
    let mut bp = BezPath::new();
    for (i, p) in pts.into_iter().enumerate() {
        if i == 0 {
            bp.move_to(p);
        } else {
            bp.line_to(p);
        }
    }
    bp.close_path();
    bp
}

/// A polygon of `n` sides inscribed in the circle of radius `r` about the origin.
fn circle_polygon(n: u32, r: f64) -> BezPath {
    polygon((0..n).map(|i| {
        let t = std::f64::consts::TAU * f64::from(i) / f64::from(n);
        Point::new(r * t.cos(), r * t.sin())
    }))
}

/// The paths the hatch is checked on: many edges, a random star, holes, several subpaths, a
/// sliver, curves, edges along the hatch, repeated outlines, an open path, far coordinates, an
/// empty path and NaN and infinite coordinates.
fn hatch_cases() -> Vec<(&'static str, BezPath)> {
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut rand = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    let star = polygon((0..300).map(|i| {
        let t = std::f64::consts::TAU * f64::from(i) / 300.0;
        let r = 100.0 + 300.0 * rand();
        Point::new(r * t.cos(), r * t.sin())
    }));
    let mut holes = shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 200.0)).to_bezpath();
    holes.extend(polygon([(50.0, 50.0), (50.0, 150.0), (120.0, 150.0), (120.0, 50.0)].map(Point::from)));
    holes.extend(polygon([(180.0, 40.0), (260.0, 100.0), (180.0, 160.0)].map(Point::from)));
    holes.extend(circle_polygon(40, 30.0).iter().map(|el| match el {
        kurbo::PathEl::MoveTo(p) => kurbo::PathEl::MoveTo(p + kurbo::Vec2::new(400.0, 100.0)),
        kurbo::PathEl::LineTo(p) => kurbo::PathEl::LineTo(p + kurbo::Vec2::new(400.0, 100.0)),
        other => other,
    }));
    let mut repeated = BezPath::new();
    for _ in 0..7 {
        repeated.extend(shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)).to_bezpath());
    }
    let mut open = BezPath::new();
    open.move_to((0.0, 0.0));
    open.line_to((120.0, 10.0));
    open.line_to((60.0, 90.0));
    vec![
        ("2,000-sided circle", circle_polygon(2000, 500.0)),
        ("300-point star", star),
        ("holes and subpaths", holes),
        ("sliver", polygon([(0.0, 0.0), (900.0, 1.0), (900.0, 1.002)].map(Point::from))),
        ("curves", kurbo::Circle::new((10.0, -20.0), 300.0).to_path(0.01)),
        ("edges along the hatch", polygon([(0.0, 0.0), (10.0, 10.0), (0.0, 20.0), (-10.0, 10.0)].map(Point::from))),
        ("repeated outlines", repeated),
        ("open path", open),
        ("far from the origin", shapes::rectangle(Rect::new(0.0, 1e17, 64.0, 1e17 + 64.0)).to_bezpath()),
        ("empty", BezPath::new()),
        ("NaN", polygon([(0.0, 0.0), (100.0, f64::NAN), (100.0, 100.0), (0.0, 80.0)].map(Point::from))),
        ("infinite", polygon([(0.0, 0.0), (f64::INFINITY, 50.0), (100.0, 100.0)].map(Point::from))),
    ]
}

#[test]
fn hatch_matches_testing_every_edge() {
    for (name, bp) in hatch_cases() {
        for gap in [0.5, 4.0, 40.0] {
            assert_eq!(path_bits(&hatch(&bp, gap)), path_bits(&hatch_every_edge(&bp, gap)), "{name} at gap {gap}");
        }
    }
}

#[test]
fn hatch_tests_only_the_edges_spanning_each_line() {
    let bp = circle_polygon(2000, 500.0);
    let before = map::HATCH_EDGE_TESTS.with(std::cell::Cell::get);
    let h = hatch(&bp, 4.0);
    let tests = map::HATCH_EDGE_TESTS.with(std::cell::Cell::get) - before;
    // Each line crosses the circle once, so it has one segment.
    let lines = h.elements().len() / 2;
    assert!(lines > 200, "{lines}");
    assert!(tests * 20 < lines * 2000, "{tests} edge tests on {lines} lines of 2,000 edges");
}

#[test]
fn hatch_sweep_finds_the_crossings_of_every_edge() {
    let p = Point::new;
    let edges = vec![
        (p(0.0, 0.0), p(1.0, 1.0)),
        (p(1.0, 1.0), p(0.0, 2.0)),
        (p(3.0, 2.0), p(3.0, -1.0)),
        (p(5.0, 1.0), p(9.0, 1.0)),
        (p(2.0, -0.0), p(2.0, 0.0)),
        (p(4.0, -0.0), p(4.0, 3.0)),
        (p(6.0, 0.5), p(6.0, 0.5)),
        (p(7.0, f64::NAN), p(7.0, 2.0)),
        (p(8.0, 0.0), p(8.0, f64::INFINITY)),
        (p(f64::NAN, 0.0), p(1.0, 2.0)),
        (p(3.0, 2.0), p(3.0, -1.0)),
        (p(3.0, 2.0), p(3.0, -1.0)),
    ];
    let mut sweep = map::EdgeSweep::new(edges.clone());
    let mut xs = vec![];
    for y in [-2.0, -1.0, -0.0, 0.0, 0.5, 1.0, 1.0, 1.5, 2.0, 2.5, 3.0, 4.0] {
        let mut old: Vec<f64> =
            edges.iter().filter(|(a, c)| (a.y <= y) != (c.y <= y)).map(|(a, c)| a.x + (y - a.y) / (c.y - a.y) * (c.x - a.x)).collect();
        xs.clear();
        sweep.crossings(y, &mut xs);
        old.sort_by(f64::total_cmp);
        xs.sort_by(f64::total_cmp);
        let bits = |v: &[f64]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(&xs), bits(&old), "at y = {y}");
    }
}

fn thread_cpu() -> Option<std::time::Duration> {
    let stat = std::fs::read_to_string("/proc/thread-self/schedstat").ok()?;
    stat.split_whitespace().next()?.parse().ok().map(std::time::Duration::from_nanos)
}

/// The time `f` takes: this thread's CPU time where Linux reports it, otherwise the wall clock.
fn cpu_time(f: impl FnOnce()) -> std::time::Duration {
    match thread_cpu() {
        Some(before) => {
            f();
            thread_cpu().map_or(std::time::Duration::ZERO, |after| after.saturating_sub(before))
        }
        None => {
            let start = std::time::Instant::now();
            f();
            start.elapsed()
        }
    }
}

/// Timings of 1,000 hatches by the sweep and by testing every edge, on a 2,000-sided circle of
/// radius 500 and on a 40-sided one, run in turn, 7 runs each. Ignored by default; it prints the
/// median, fastest and slowest run and sets no bound on them:
/// `cargo test --release -p vectorcraft-tools --lib hatch_perf -- --ignored --nocapture`.
#[test]
#[ignore = "a benchmark: run with --ignored --nocapture"]
fn hatch_perf() {
    const RUNS: usize = 7;
    let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
    eprintln!("hatch_perf: {}", if thread_cpu().is_some() { "thread CPU time" } else { "wall clock" });
    for (sides, r) in [(2000, 500.0), (2000, 100.0), (40, 100.0)] {
        let bp = circle_polygon(sides, r);
        assert_eq!(path_bits(&hatch(&bp, 4.0)), path_bits(&hatch_every_edge(&bp, 4.0)));
        let (mut old, mut new) = (vec![], vec![]);
        let every = || {
            for _ in 0..1000 {
                std::hint::black_box(hatch_every_edge(std::hint::black_box(&bp), 4.0));
            }
        };
        let sweep = || {
            for _ in 0..1000 {
                std::hint::black_box(hatch(std::hint::black_box(&bp), 4.0));
            }
        };
        for run in 0..RUNS {
            // The two take turns going first.
            if run % 2 == 0 {
                old.push(cpu_time(every));
                new.push(cpu_time(sweep));
            } else {
                new.push(cpu_time(sweep));
                old.push(cpu_time(every));
            }
        }
        old.sort();
        new.sort();
        eprintln!(
            "hatch_perf: {sides:>5} sides r {r:>5}: every edge {:>9.3} ms ({:.3}-{:.3}), sweep {:>9.3} ms ({:.3}-{:.3})",
            ms(old[RUNS / 2]),
            ms(old[0]),
            ms(old[RUNS - 1]),
            ms(new[RUNS / 2]),
            ms(new[0]),
            ms(new[RUNS - 1]),
        );
    }
}

/// An empty hidden sources group for a Live Paint group made in a test.
fn empty_sources(d: &mut Document) -> Arc<Node> {
    let mut g = Node::group(d.alloc_id(), vec![]);
    g.name = Some(SOURCES_NAME.into());
    g.visible = false;
    Arc::new(g)
}

fn live_group_doc() -> (Document, NodeId, NodeId, NodeId) {
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let f1 = d.alloc_id();
    let f2 = d.alloc_id();
    let e = d.alloc_id();
    let mut face1 = Node::path(f1, shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default());
    face1.name = Some(FACE_NAME.into());
    let mut face2 = Node::path(f2, shapes::rectangle(Rect::new(50.0, 0.0, 100.0, 50.0)), Appearance::default());
    face2.name = Some(FACE_NAME.into());
    let mut edge = Node::path(e, shapes::line(Point::new(50.0, 0.0), Point::new(50.0, 50.0)), Appearance::default());
    edge.name = Some(EDGE_NAME.into());
    let gid = d.alloc_id();
    let mut g = Node::group(gid, vec![empty_sources(&mut d), Arc::new(face1), Arc::new(face2), Arc::new(edge)]);
    g.name = Some(LIVE_PAINT_NAME.into());
    d.insert(Some(l), 0, g).unwrap();
    (d, gid, f2, e)
}

/// Adds a Live Paint group of one face `r` with its four sides as edges (left, top, right,
/// bottom) in front of the layer's art; returns the group and the edges.
fn live_square(d: &mut Document, r: Rect) -> (NodeId, [NodeId; 4]) {
    let l = d.layers[0].id;
    let mut face = Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::default());
    face.name = Some(FACE_NAME.into());
    let (a, b, c, e) = (Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1));
    let mut kids = vec![empty_sources(d), Arc::new(face)];
    let mut ids = [NodeId(0); 4];
    for (k, (from, to)) in [(e, a), (a, b), (b, c), (c, e)].into_iter().enumerate() {
        ids[k] = d.alloc_id();
        let mut edge = Node::path(ids[k], shapes::line(from, to), Appearance::default());
        edge.name = Some(EDGE_NAME.into());
        kids.push(Arc::new(edge));
    }
    let gid = d.alloc_id();
    let mut g = Node::group(gid, kids);
    g.name = Some(LIVE_PAINT_NAME.into());
    let at = d.layers[0].children().map_or(0, |c| c.len());
    d.insert(Some(l), at, g).unwrap();
    (gid, ids)
}

#[test]
fn bucket_long_drag_keeps_turns_and_release_after_the_point_limit() {
    let (d, gid, ..) = live_group_doc();
    let s = Selection::default();
    let paint = paint();
    let cx = cx(&d, &s, &paint);
    let mut t = LivePaintBucketTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, 25.0, 25.0));
    for i in 1..4096 {
        t.pointer(&cx, &ev(PointerKind::Drag, 25.0 + f64::from(i) / 10000.0, 25.0));
    }
    t.pointer(&cx, &ev(PointerKind::Drag, 25.0, 100.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 75.0, 100.0));
    let acts = t.pointer(&cx, &ev(PointerKind::Up, 75.0, 25.0));
    let [Action::Preview(id, params), Action::Commit] = acts.as_slice() else { panic!("release must extend the drag before committing") };
    assert_eq!(id, "livePaint.fill");
    assert_eq!(params["group"], gid.0);
}

#[test]
fn bucket_click_fills_face_and_shift_click_strokes_edge() {
    let (d, gid, f2, _e) = live_group_doc();
    assert_eq!(live_paint_at(&d, Point::new(75.0, 25.0)), Some(gid));
    assert_eq!(face_at(d.node(gid).unwrap(), Point::new(75.0, 25.0)).unwrap().id, f2);
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = LivePaintBucketTool::default();
    t.pointer(&cx, &ev(PointerKind::Move, 75.0, 25.0));
    let ov = t.overlays(&cx);
    assert!(matches!(&ov[0], Overlay::Path { color: HIGHLIGHT_RED, .. }));
    let acts = t.pointer(&cx, &ev(PointerKind::Down, 75.0, 25.0));
    let [Action::Begin(_), Action::Preview(id, v)] = acts.as_slice() else { panic!("{acts:?}") };
    assert_eq!(id, "livePaint.fill");
    assert_eq!(v["group"], gid.0);
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 75.0, 25.0)), vec![Action::Commit]);
    let shift = Mods { shift: true, ..Default::default() };
    let acts = t.pointer(&cx, &ev(PointerKind::Down, 51.0, 25.0).with_mods(shift));
    let [Action::Begin(_), Action::Preview(id, _)] = acts.as_slice() else { panic!("{acts:?}") };
    assert_eq!(id, "livePaint.strokeEdge");
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 51.0, 25.0).with_mods(shift)), vec![Action::Commit]);
}

/// A drag reaches the visible edges its path crosses or passes within 0.0001 pt of, including the
/// middle of a curved edge it runs past without crossing; a hidden edge and an edge farther away are
/// not reached.
#[test]
fn visible_edges_along_finds_crossed_and_near_edges() {
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let mut arc = BezPath::new();
    arc.move_to((100.0, 0.0));
    // Farthest right at (130, 50), where it runs straight down.
    arc.curve_to((140.0, 0.0), (140.0, 100.0), (100.0, 100.0));
    let mut kids = vec![empty_sources(&mut d)];
    let mut ids = vec![];
    for (path, visible) in [
        (shapes::line(Point::new(0.0, 0.0), Point::new(0.0, 100.0)), true),
        (shapes::line(Point::new(50.0, 0.0), Point::new(50.0, 100.0)), false),
        (craft_geom::PathData::from_bezpath(&arc), true),
        (shapes::line(Point::new(0.0, 200.0), Point::new(100.0, 200.0)), true),
    ] {
        let id = d.alloc_id();
        let mut edge = Node::path(id, path, Appearance::default());
        edge.name = Some(EDGE_NAME.into());
        edge.visible = visible;
        kids.push(Arc::new(edge));
        ids.push(id);
    }
    let gid = d.alloc_id();
    let mut g = Node::group(gid, kids);
    g.name = Some(LIVE_PAINT_NAME.into());
    d.insert(Some(l), 0, g).unwrap();
    let group = d.node(gid).unwrap();
    let reached = |x: f64| {
        let chunks = vec![
            vec![Point::new(-10.0, 50.0), Point::new(60.0, 50.0), Point::new(60.0, -20.0)],
            vec![Point::new(60.0, -20.0), Point::new(x, -20.0), Point::new(x, 60.0)],
        ];
        visible_edges_along(group, &chunks).iter().map(|e| e.id).collect::<Vec<_>>()
    };
    assert_eq!(reached(130.00005), vec![ids[0], ids[2]]);
    assert_eq!(reached(130.001), vec![ids[0]]);
}

/// A drag that passes 0.0002 pt before the start of a long curved edge does not reach it, although
/// the curve extended a tiny step past its start meets the drag.
#[test]
fn visible_edges_along_skips_an_edge_the_drag_meets_only_past_its_end() {
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let mut curve = BezPath::new();
    curve.move_to((0.0, 0.0));
    curve.curve_to((100000.0, 0.0), (200000.0, 100.0), (300000.0, 100.0));
    let id = d.alloc_id();
    let mut edge = Node::path(id, craft_geom::PathData::from_bezpath(&curve), Appearance::default());
    edge.name = Some(EDGE_NAME.into());
    let gid = d.alloc_id();
    let mut g = Node::group(gid, vec![empty_sources(&mut d), Arc::new(edge)]);
    g.name = Some(LIVE_PAINT_NAME.into());
    d.insert(Some(l), 0, g).unwrap();
    let group = d.node(gid).unwrap();
    let reached = |x: f64| visible_edges_along(group, &[vec![Point::new(x, -1.0), Point::new(x, 1.0)]]).iter().map(|e| e.id).collect::<Vec<_>>();
    assert_eq!(reached(-0.0002), Vec::<NodeId>::new());
    assert_eq!(reached(-0.00005), vec![id]);
    assert_eq!(reached(0.0002), vec![id]);
}

/// A double-click on an edge after a press whose drag stroked another edge of the line joins
/// through that edge as the stroke paint it had before the drag.
#[test]
fn bucket_edge_double_click_joins_through_an_edge_the_first_drag_stroked() {
    let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 0.0));
    let green = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.0, 1.0, 0.0));
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let mut kids = vec![empty_sources(&mut d)];
    let mut ids = vec![];
    for (x0, x1) in [(0.0, 30.0), (30.0, 70.0), (70.0, 100.0)] {
        let id = d.alloc_id();
        let mut a = Appearance::default();
        a.set_stroke(black.clone());
        let mut edge = Node::path(id, shapes::line(Point::new(x0, 100.0), Point::new(x1, 100.0)), a);
        edge.name = Some(EDGE_NAME.into());
        kids.push(Arc::new(edge));
        ids.push(id);
    }
    let gid = d.alloc_id();
    let mut g = Node::group(gid, kids);
    g.name = Some(LIVE_PAINT_NAME.into());
    d.insert(Some(l), 0, g).unwrap();
    let mut later = d.clone();
    for id in &ids[1..] {
        later.node_mut(*id).unwrap().appearance.set_stroke(green.clone());
    }
    let s = Selection::default();
    let p = paint();
    let (cx, later) = (cx(&d, &s, &p), cx(&later, &s, &p));
    let shift = Mods { shift: true, ..Default::default() };
    let mut t = LivePaintBucketTool::default();
    // The first press strokes the right edge and its drag crosses the middle one.
    for (k, x, y) in
        [(PointerKind::Down, 85.0, 100.0), (PointerKind::Drag, 85.0, 110.0), (PointerKind::Drag, 50.0, 110.0), (PointerKind::Up, 50.0, 90.0)]
    {
        t.pointer(&cx, &ev(k, x, y).with_mods(shift));
    }
    t.pointer(&later, &ev(PointerKind::Down, 85.0, 100.0).with_mods(shift));
    t.pointer(&later, &ev(PointerKind::Up, 85.0, 100.0).with_mods(shift));
    let like = serde_json::to_value(&black).unwrap();
    assert_eq!(
        t.pointer(&later, &ev(PointerKind::DoubleClick, 85.0, 100.0).with_mods(shift)),
        vec![Action::Exec(
            "livePaint.strokeEdge".into(),
            json!({ "group": gid.0, "point": [85.0, 100.0], "tolerance": 4.0, "scope": "connected", "through": [ids[1].0], "match": like })
        )]
    );
}

/// A drag from an edge previews `livePaint.strokeEdge` with the drag's path as it goes and commits
/// once on the release; Escape cancels it, and what the drag paints is fixed at the press.
#[test]
fn bucket_edge_drag_previews_points_and_commits_once() {
    let (d, gid, ..) = live_group_doc();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let shift = Mods { shift: true, ..Default::default() };
    let stroke = |points: Value| {
        let mut v = json!({ "group": gid.0, "point": [51.0, 25.0], "tolerance": 4.0 });
        if !points.is_null() {
            v["points"] = points;
        }
        Action::Preview("livePaint.strokeEdge".into(), v)
    };
    let mut t = LivePaintBucketTool::default();
    assert_eq!(
        t.pointer(&cx, &ev(PointerKind::Down, 51.0, 25.0).with_mods(shift)),
        vec![Action::Begin("Live Paint Bucket".into()), stroke(Value::Null)]
    );
    assert!(t.busy());
    // Shift let go during the drag: the drag still paints edges.
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Drag, 75.0, 25.0)), vec![stroke(json!([[51.0, 25.0], [75.0, 25.0]]))]);
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 120.0, 25.0)), vec![stroke(json!([[51.0, 25.0], [75.0, 25.0], [120.0, 25.0]])), Action::Commit]);
    assert!(!t.busy());
    // Escape before the release cancels the drag, and the release then commits nothing.
    assert_eq!(
        t.pointer(&cx, &ev(PointerKind::Down, 51.0, 25.0).with_mods(shift)),
        vec![Action::Begin("Live Paint Bucket".into()), stroke(Value::Null)]
    );
    t.pointer(&cx, &ev(PointerKind::Drag, 75.0, 25.0).with_mods(shift));
    assert!(t.claims_key(&cx, ToolKey::Escape));
    assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Cancel]);
    assert!(t.pointer(&cx, &ev(PointerKind::Up, 120.0, 25.0).with_mods(shift)).is_empty());
    // With both options on, a drag from a face fills faces, even across an edge.
    t.set_option("paintStrokes", &json!(true));
    let acts = t.pointer(&cx, &ev(PointerKind::Down, 75.0, 25.0));
    let [Action::Begin(_), Action::Preview(id, _)] = acts.as_slice() else { panic!("{acts:?}") };
    assert_eq!(id, "livePaint.fill");
    let acts = t.pointer(&cx, &ev(PointerKind::Drag, 51.0, 25.0));
    let [Action::Preview(id, _)] = acts.as_slice() else { panic!("{acts:?}") };
    assert_eq!(id, "livePaint.fill");
    t.pointer(&cx, &ev(PointerKind::Up, 51.0, 25.0));
}

/// A double-click runs a click's command with `scope: "connected"` and a triple-click with
/// `"samePaint"`, matching the paint the face or edge had before the first click there.
#[test]
fn bucket_double_and_triple_click_widen_what_a_click_paints() {
    let (d, gid, f2, e) = live_group_doc();
    let red = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
    let mut painted = d.clone();
    painted.node_mut(f2).unwrap().appearance.set_fill(red.clone());
    painted.node_mut(e).unwrap().appearance.set_stroke(red.clone());
    let s = Selection::default();
    let p = paint();
    let (cx, later) = (cx(&d, &s, &p), cx(&painted, &s, &p));
    let face_before = serde_json::to_value(d.node(f2).unwrap().appearance.fill_paint()).unwrap();
    let edge_before = serde_json::to_value(d.node(e).unwrap().appearance.stroke_paint()).unwrap();
    let red_json = serde_json::to_value(&red).unwrap();
    assert_ne!(face_before, red_json);
    assert_ne!(edge_before, red_json);
    let fill = |scope: &str, like: Option<&Value>| {
        let mut v = json!({ "group": gid.0, "point": [75.0, 25.0], "scope": scope });
        if let Some(like) = like {
            v["match"] = like.clone();
        }
        vec![Action::Exec("livePaint.fill".into(), v)]
    };
    let click = |t: &mut LivePaintBucketTool, cx: &ToolContext, x: f64, m: Mods| {
        t.pointer(cx, &ev(PointerKind::Down, x, 25.0).with_mods(m));
        t.pointer(cx, &ev(PointerKind::Up, x, 25.0).with_mods(m));
    };
    let mut t = LivePaintBucketTool::default();
    // The clicks paint the face as they arrive; the triple-click matches the fill from before them.
    click(&mut t, &cx, 75.0, Mods::default());
    click(&mut t, &later, 75.0, Mods::default());
    assert_eq!(t.pointer(&later, &ev(PointerKind::DoubleClick, 75.0, 25.0)), fill("connected", None));
    click(&mut t, &later, 75.0, Mods::default());
    assert_eq!(t.pointer(&later, &ev(PointerKind::TripleClick, 75.0, 25.0)), fill("samePaint", Some(&face_before)));
    // A new click there starts again from the fill it finds.
    click(&mut t, &later, 75.0, Mods::default());
    assert_eq!(t.pointer(&later, &ev(PointerKind::TripleClick, 75.0, 25.0)), fill("samePaint", Some(&red_json)));
    // A click before the triple-click's own three is not part of it.
    let mut t = LivePaintBucketTool::default();
    click(&mut t, &cx, 75.0, Mods::default());
    for _ in 0..3 {
        click(&mut t, &later, 75.0, Mods::default());
    }
    assert_eq!(t.pointer(&later, &ev(PointerKind::TripleClick, 75.0, 25.0)), fill("samePaint", Some(&red_json)));
    // Shift: the edge, matching its stroke from before the first click.
    let shift = Mods { shift: true, ..Default::default() };
    let stroke = |scope: &str, like: &Value| {
        vec![Action::Exec(
            "livePaint.strokeEdge".into(),
            json!({ "group": gid.0, "point": [51.0, 25.0], "tolerance": 4.0, "scope": scope, "match": like }),
        )]
    };
    click(&mut t, &cx, 51.0, shift);
    click(&mut t, &later, 51.0, shift);
    assert_eq!(t.pointer(&later, &ev(PointerKind::DoubleClick, 51.0, 25.0).with_mods(shift)), stroke("connected", &edge_before));
    click(&mut t, &later, 51.0, shift);
    assert_eq!(t.pointer(&later, &ev(PointerKind::TripleClick, 51.0, 25.0).with_mods(shift)), stroke("samePaint", &edge_before));
    // With Alt or Space held, or with both options off, a double-click or triple-click paints nothing.
    let alt = Mods { alt: true, ..Default::default() };
    let space = Mods { space: true, ..Default::default() };
    for k in [PointerKind::DoubleClick, PointerKind::TripleClick] {
        assert!(t.pointer(&cx, &ev(k, 75.0, 25.0).with_mods(alt)).is_empty(), "{k:?}");
        assert!(t.pointer(&cx, &ev(k, 75.0, 25.0).with_mods(Mods { cmd: true, ..Default::default() })).is_empty(), "{k:?} with Cmd");
        assert!(t.pointer(&cx, &ev(k, 75.0, 25.0).with_mods(space)).is_empty(), "{k:?} with Space");
        assert!(t.pointer(&cx, &ev(k, 51.0, 25.0).with_mods(Mods { shift: true, ..space })).is_empty(), "{k:?} with Shift and Space");
    }
    // A press with Space held paints nothing either.
    for m in [space, Mods { shift: true, ..space }] {
        for (k, x) in [(PointerKind::Down, 75.0), (PointerKind::Up, 75.0), (PointerKind::Down, 51.0), (PointerKind::Up, 51.0)] {
            assert!(t.pointer(&cx, &ev(k, x, 25.0).with_mods(m)).is_empty(), "{k:?} at {x} with {m:?}");
        }
    }
    t.set_option("paintFills", &json!(false));
    for k in [PointerKind::DoubleClick, PointerKind::TripleClick] {
        assert!(t.pointer(&cx, &ev(k, 75.0, 25.0)).is_empty(), "{k:?}");
    }
    // Outside every face, nothing is painted.
    t.set_option("paintFills", &json!(true));
    assert!(t.pointer(&cx, &ev(PointerKind::DoubleClick, 400.0, 400.0)).is_empty());
}

/// A triple-click whose third click lands on a face the double-click's flood filled matches that
/// face's fill from before the double-click.
#[test]
fn bucket_triple_click_on_a_face_the_double_click_flooded_matches_its_earlier_fill() {
    let (mut d, gid, f2, _) = live_group_doc();
    let red = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
    let blue = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0));
    let f1 = crate::builder::face_at(d.node(gid).unwrap(), Point::new(25.0, 25.0)).unwrap().id;
    for f in [f1, f2] {
        d.node_mut(f).unwrap().appearance.set_fill(red.clone());
    }
    let mut first = d.clone();
    first.node_mut(f1).unwrap().appearance.set_fill(blue.clone());
    let mut flooded = first.clone();
    flooded.node_mut(f2).unwrap().appearance.set_fill(blue.clone());
    let s = Selection::default();
    let p = paint();
    let (start, first, flooded) = (cx(&d, &s, &p), cx(&first, &s, &p), cx(&flooded, &s, &p));
    let mut t = LivePaintBucketTool::default();
    let click = |t: &mut LivePaintBucketTool, cx: &ToolContext, x: f64| {
        t.pointer(cx, &ev(PointerKind::Down, x, 25.0));
        t.pointer(cx, &ev(PointerKind::Up, x, 25.0));
    };
    click(&mut t, &start, 25.0);
    click(&mut t, &first, 25.0);
    t.pointer(&first, &ev(PointerKind::DoubleClick, 25.0, 25.0));
    click(&mut t, &flooded, 75.0);
    let like = serde_json::to_value(&red).unwrap();
    assert_eq!(
        t.pointer(&flooded, &ev(PointerKind::TripleClick, 75.0, 25.0)),
        vec![Action::Exec("livePaint.fill".into(), json!({ "group": gid.0, "point": [75.0, 25.0], "scope": "samePaint", "match": like }))]
    );
}

/// On an edge that stores a stroke paint but draws none (its stroke hidden, or the edge fully
/// transparent), a double-click or triple-click matches no paint, with or without the clicks
/// before it.
#[test]
fn bucket_multi_click_on_an_edge_matches_the_paint_it_draws() {
    let (mut d, gid, _, e) = live_group_doc();
    d.node_mut(e).unwrap().appearance.set_stroke(vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 0.0)));
    let mut hidden = d.clone();
    hidden.node_mut(e).unwrap().appearance.stroke_mut().unwrap().visible = false;
    let mut clear = d.clone();
    clear.node_mut(e).unwrap().opacity = 0.0;
    let none = serde_json::to_value(vectorcraft_color::Paint::None).unwrap();
    let s = Selection::default();
    let p = paint();
    let shift = Mods { shift: true, ..Default::default() };
    let stroke = |scope: &str| {
        vec![Action::Exec(
            "livePaint.strokeEdge".into(),
            json!({ "group": gid.0, "point": [51.0, 25.0], "tolerance": 4.0, "scope": scope, "match": none }),
        )]
    };
    for doc in [&hidden, &clear] {
        let cx = cx(doc, &s, &p);
        let mut t = LivePaintBucketTool::default();
        assert_eq!(t.pointer(&cx, &ev(PointerKind::DoubleClick, 51.0, 25.0).with_mods(shift)), stroke("connected"));
        for _ in 0..3 {
            t.pointer(&cx, &ev(PointerKind::Down, 51.0, 25.0).with_mods(shift));
            t.pointer(&cx, &ev(PointerKind::Up, 51.0, 25.0).with_mods(shift));
        }
        assert_eq!(t.pointer(&cx, &ev(PointerKind::TripleClick, 51.0, 25.0).with_mods(shift)), stroke("samePaint"));
    }
}

/// A triple-click whose first click makes the Live Paint group matches the fill of the face the
/// group makes there: an open path in front, whose outline bounds no face, does not give it.
#[test]
fn bucket_triple_click_on_a_made_group_skips_open_paths() {
    use craft_geom::{PathData, SubPath};
    use vectorcraft_color::{Color, Paint};
    let (red, blue) = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let back = d.alloc_id();
    let mut look = Appearance::default_art();
    look.set_fill(red.clone());
    d.insert(Some(l), 0, Node::path(back, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), look)).unwrap();
    // An open U around (75, 25), filled blue.
    let u = [Point::new(60.0, 5.0), Point::new(60.0, 45.0), Point::new(90.0, 45.0), Point::new(90.0, 5.0)];
    let front = d.alloc_id();
    let mut look = Appearance::default_art();
    look.set_fill(blue);
    d.insert(Some(l), 1, Node::path(front, PathData::single(SubPath::polyline(&u, false)), look)).unwrap();
    // The face the planar map makes there takes its fill from the square, as the group's would.
    let shapes: Vec<craft_pathops::Shape> = [back, front]
        .iter()
        .enumerate()
        .filter_map(|(k, id)| node_outline(d.node(*id)?).map(|(path, rule)| craft_pathops::Shape::new(path, rule, k as u64)))
        .collect();
    let (regions, _) = craft_pathops::live_paint(&shapes);
    let face = regions.iter().find(|r| r.contains(Point::new(75.0, 25.0))).expect("a face at (75, 25)");
    assert_eq!(face.top(), Some(0), "the square is the face's top shape");
    let mut s = Selection::default();
    s.set([back, front]);
    let p = paint();
    let (made, ..) = live_group_doc();
    let none = Selection::default();
    let (cx, later) = (cx(&d, &s, &p), cx(&made, &none, &p));
    let mut t = LivePaintBucketTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, 75.0, 25.0));
    t.pointer(&cx, &ev(PointerKind::Up, 75.0, 25.0));
    for _ in 0..2 {
        t.pointer(&later, &ev(PointerKind::Down, 75.0, 25.0));
        t.pointer(&later, &ev(PointerKind::Up, 75.0, 25.0));
    }
    let acts = t.pointer(&later, &ev(PointerKind::TripleClick, 75.0, 25.0));
    let [Action::Exec(id, v)] = acts.as_slice() else { panic!("{acts:?}") };
    assert_eq!(id, "livePaint.fill");
    assert_eq!(v["match"], serde_json::to_value(&red).unwrap());
}

/// A triple-click whose first click makes the Live Paint group on one face and whose other two
/// clicks fill another face matches the fill the second face had before the first click on it,
/// not the fill under the first click or the fill the clicks gave it.
#[test]
fn bucket_triple_click_after_making_the_group_on_another_face_matches_its_own_face() {
    use vectorcraft_color::{Color, Paint};
    let (red, blue) = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let square = d.alloc_id();
    let mut look = Appearance::default_art();
    look.set_fill(red.clone());
    d.insert(Some(l), 0, Node::path(square, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look)).unwrap();
    let mut s = Selection::default();
    s.set([square]);
    let p = paint();
    let (made, _, f2, _) = live_group_doc();
    let mut painted = made.clone();
    painted.node_mut(f2).unwrap().appearance.set_fill(blue.clone());
    let none = Selection::default();
    let (cx, later, after) = (cx(&d, &s, &p), cx(&made, &none, &p), cx(&painted, &none, &p));
    let mut t = LivePaintBucketTool::default();
    // The first click makes the group and fills the face at (25, 25); the next two fill (75, 25),
    // the first of them painting it blue.
    t.pointer(&cx, &ev(PointerKind::Down, 25.0, 25.0));
    t.pointer(&cx, &ev(PointerKind::Up, 25.0, 25.0));
    for ctx in [&later, &after] {
        t.pointer(ctx, &ev(PointerKind::Down, 75.0, 25.0));
        t.pointer(ctx, &ev(PointerKind::Up, 75.0, 25.0));
    }
    let acts = t.pointer(&after, &ev(PointerKind::TripleClick, 75.0, 25.0));
    let [Action::Exec(id, v)] = acts.as_slice() else { panic!("{acts:?}") };
    assert_eq!(id, "livePaint.fill");
    let own = serde_json::to_value(made.node(f2).unwrap().appearance.fill_paint()).unwrap();
    assert_ne!(own, serde_json::to_value(&red).unwrap());
    assert_ne!(own, serde_json::to_value(&blue).unwrap());
    assert_eq!(v["match"], own);
}

/// A triple-click whose clicks land on one face, another face, then the first face again matches
/// the fill the first face had before the first click on it, not the fill that click gave it.
#[test]
fn bucket_triple_click_with_a_click_on_another_face_between_matches_the_first_fill() {
    use vectorcraft_color::{Color, Paint};
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let (d, gid, f2, _) = live_group_doc();
    let mut painted = d.clone();
    painted.node_mut(f2).unwrap().appearance.set_fill(red.clone());
    let s = Selection::default();
    let p = paint();
    let (cx, later) = (cx(&d, &s, &p), cx(&painted, &s, &p));
    let mut t = LivePaintBucketTool::default();
    // The first click paints the face at (75, 25) red; the second fills the face at (25, 25).
    for (ctx, x) in [(&cx, 75.0), (&later, 25.0), (&later, 75.0)] {
        t.pointer(ctx, &ev(PointerKind::Down, x, 25.0));
        t.pointer(ctx, &ev(PointerKind::Up, x, 25.0));
    }
    let acts = t.pointer(&later, &ev(PointerKind::TripleClick, 75.0, 25.0));
    let own = serde_json::to_value(d.node(f2).unwrap().appearance.fill_paint()).unwrap();
    assert_ne!(own, serde_json::to_value(&red).unwrap());
    assert_eq!(
        acts,
        vec![Action::Exec("livePaint.fill".into(), json!({ "group": gid.0, "point": [75.0, 25.0], "scope": "samePaint", "match": own }))]
    );
}

/// A triple-click whose second press the view tools take (held Space) matches the fill the face had
/// before the first click: that press counts as one that paints nothing. The pointer leaving the
/// canvas between three clicks adds no press.
#[test]
fn bucket_triple_click_with_a_view_tool_press_between_matches_the_first_fill() {
    use vectorcraft_color::{Color, Paint};
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let (d, gid, f2, _) = live_group_doc();
    let mut painted = d.clone();
    painted.node_mut(f2).unwrap().appearance.set_fill(red.clone());
    let s = Selection::default();
    let p = paint();
    let (cx, later) = (cx(&d, &s, &p), cx(&painted, &s, &p));
    let own = serde_json::to_value(d.node(f2).unwrap().appearance.fill_paint()).unwrap();
    assert_ne!(own, serde_json::to_value(&red).unwrap());
    let want = vec![Action::Exec("livePaint.fill".into(), json!({ "group": gid.0, "point": [75.0, 25.0], "scope": "samePaint", "match": own }))];
    fn click(t: &mut LivePaintBucketTool, ctx: &ToolContext) {
        t.pointer(ctx, &ev(PointerKind::Down, 75.0, 25.0));
        t.pointer(ctx, &ev(PointerKind::Up, 75.0, 25.0));
    }
    let mut t = LivePaintBucketTool::default();
    click(&mut t, &cx);
    t.press_elsewhere();
    click(&mut t, &later);
    assert_eq!(t.pointer(&later, &ev(PointerKind::TripleClick, 75.0, 25.0)), want, "a view tool's press between");
    let mut t = LivePaintBucketTool::default();
    click(&mut t, &cx);
    click(&mut t, &later);
    t.hover_ended(&later);
    click(&mut t, &later);
    assert_eq!(t.pointer(&later, &ev(PointerKind::TripleClick, 75.0, 25.0)), want, "the pointer leaving between");
}

/// With Space held for the view tools, the pointer outlines no face or edge, as a press there
/// paints nothing.
#[test]
fn bucket_highlights_nothing_with_space_held() {
    let (d, ..) = live_group_doc();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = LivePaintBucketTool::default();
    let outlined = |t: &LivePaintBucketTool| t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Path { .. }));
    let space = Mods { space: true, ..Default::default() };
    for (x, m) in [(75.0, space), (51.0, Mods { shift: true, ..space })] {
        t.pointer(&cx, &ev(PointerKind::Move, x, 25.0).with_mods(m));
        assert!(!outlined(&t), "at {x} with {m:?}");
    }
    t.pointer(&cx, &ev(PointerKind::Move, 75.0, 25.0));
    assert!(outlined(&t));
}

/// After a fill drag, the cursor swatch preview shows at the release point, not where the pointer
/// last moved before the press.
#[test]
fn bucket_swatch_preview_follows_the_release_point() {
    let (d, ..) = live_group_doc();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = LivePaintBucketTool::default();
    let chip_x = |t: &LivePaintBucketTool| {
        t.overlays(&cx).iter().find_map(|o| if let Overlay::Swatch { p, selected: true, .. } = o { Some(p.x) } else { None })
    };
    t.pointer(&cx, &ev(PointerKind::Move, 25.0, 25.0));
    assert_eq!(chip_x(&t), Some(25.0));
    t.pointer(&cx, &ev(PointerKind::Down, 25.0, 25.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 50.0, 25.0));
    assert_eq!(chip_x(&t), None, "no chips during the drag");
    t.pointer(&cx, &ev(PointerKind::Up, 75.0, 25.0));
    assert_eq!(chip_x(&t), Some(75.0));
}

/// When the pointer leaves the canvas, the Live Paint Bucket's swatch preview and highlight go.
#[test]
fn bucket_hover_ended_drops_the_swatch_preview_and_highlight() {
    let (d, ..) = live_group_doc();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = LivePaintBucketTool::default();
    t.pointer(&cx, &ev(PointerKind::Move, 75.0, 25.0));
    let ov = t.overlays(&cx);
    assert!(ov.iter().any(|o| matches!(o, Overlay::Swatch { .. })) && ov.iter().any(|o| matches!(o, Overlay::Path { .. })), "{ov:?}");
    t.hover_ended(&cx);
    assert!(t.overlays(&cx).is_empty());
}

/// Zoomed out so far that 4 screen px are more than the 1000 pt the commands accept, the Shape
/// Builder's split and erase clicks and the Live Paint Bucket's stroke clicks send 1000 pt.
#[test]
fn a_line_tolerance_stays_in_the_commands_range_at_the_smallest_zoom() {
    let p = paint();
    let click = |t: &mut dyn Tool, cx: &ToolContext, at: Point, mods: Mods| {
        let mut acts = t.pointer(cx, &ev(PointerKind::Down, at.x, at.y).with_mods(mods));
        acts.extend(t.pointer(cx, &ev(PointerKind::Up, at.x, at.y).with_mods(mods)));
        acts.into_iter().find_map(|a| match a {
            Action::Exec(id, v) | Action::Preview(id, v) => Some((id, v["tolerance"].clone())),
            _ => None,
        })
    };
    let (d, s) = corner_rects();
    let mut far = cx(&d, &s, &p);
    far.zoom = 0.001;
    let mut t = ShapeBuilderTool::default();
    t.set_option("clickStrokeSplitsPath", &json!(true));
    let side = Point::new(0.0, 25.0);
    let merge = Some(("shapeBuilder.merge".to_owned(), json!(1000.0)));
    assert_eq!(click(&mut t, &far, side, Mods::default()), merge, "split");
    assert_eq!(click(&mut t, &far, side, Mods { alt: true, ..Default::default() }), merge, "erase");

    let (d, ..) = live_group_doc();
    let s = Selection::default();
    let mut far = cx(&d, &s, &p);
    far.zoom = 0.001;
    let mut t = LivePaintBucketTool::default();
    t.set_option("paintFills", &json!(false));
    t.set_option("paintStrokes", &json!(true));
    let edge = Some(("livePaint.strokeEdge".to_owned(), json!(1000.0)));
    assert_eq!(click(&mut t, &far, Point::new(1550.0, 25.0), Mods::default()), None);
    assert_eq!(click(&mut t, &far, Point::new(50.0, 25.0), Mods::default()), edge);
    let acts = t.pointer(&far, &ev(PointerKind::DoubleClick, 50.0, 25.0));
    assert!(
        matches!(&acts[..], [Action::Exec(id, v)] if id == "livePaint.strokeEdge"
        && v["scope"] == json!("connected") && v["tolerance"] == json!(1000.0)),
        "{acts:?}"
    );
}

#[test]
fn bucket_options_choose_what_a_click_paints() {
    let (d, gid, ..) = live_group_doc();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let shift = Mods { shift: true, ..Default::default() };
    let fill = |x: f64| {
        vec![Action::Begin("Live Paint Bucket".into()), Action::Preview("livePaint.fill".into(), json!({ "group": gid.0, "point": [x, 25.0] }))]
    };
    let stroke = |x: f64| {
        vec![
            Action::Begin("Live Paint Bucket".into()),
            Action::Preview("livePaint.strokeEdge".into(), json!({ "group": gid.0, "point": [x, 25.0], "tolerance": 4.0 })),
        ]
    };
    let click = |t: &mut LivePaintBucketTool, x: f64, m: Mods| {
        let acts = t.pointer(&cx, &ev(PointerKind::Down, x, 25.0).with_mods(m));
        t.pointer(&cx, &ev(PointerKind::Up, x, 25.0).with_mods(m));
        acts
    };
    let hovered = |t: &mut LivePaintBucketTool, x: f64, m: Mods| {
        t.pointer(&cx, &ev(PointerKind::Move, x, 25.0).with_mods(m));
        match t.overlays(&cx).as_slice() {
            [] => None,
            [Overlay::Path { path, .. }] => Some(path.bounding_box()),
            ov => panic!("{ov:?}"),
        }
    };
    let (face, edge) = (Some(Rect::new(50.0, 0.0, 100.0, 50.0)), Some(Rect::new(50.0, 0.0, 50.0, 50.0)));
    let mut t = LivePaintBucketTool::default();
    assert_eq!(
        t.options(),
        json!({"paintFills": true, "paintStrokes": false, "cursorSwatchPreview": true, "highlight": true, "color": "#ff2a2a", "width": 4.0})
    );
    // The highlight alone, without the swatch chips.
    t.set_option("cursorSwatchPreview", &json!(false));
    // Paint Fills alone: 1 pt from the edge, a click fills the face and Shift-click strokes the edge.
    assert_eq!((click(&mut t, 51.0, Mods::default()), hovered(&mut t, 51.0, Mods::default())), (fill(51.0), face));
    assert_eq!((click(&mut t, 51.0, shift), hovered(&mut t, 51.0, shift)), (stroke(51.0), edge));
    // Paint Strokes alone: a click strokes the edge in reach and paints nothing farther away;
    // Shift-click fills the face.
    t.set_option("paintFills", &json!(false));
    t.set_option("paintStrokes", &json!(true));
    assert_eq!((click(&mut t, 51.0, Mods::default()), hovered(&mut t, 51.0, Mods::default())), (stroke(51.0), edge));
    assert_eq!((click(&mut t, 75.0, Mods::default()), hovered(&mut t, 75.0, Mods::default())), (vec![], None));
    assert_eq!((click(&mut t, 51.0, shift), hovered(&mut t, 51.0, shift)), (fill(51.0), face));
    // Both: a click strokes the edge in reach, else fills the face; Shift-click fills the face.
    t.set_option("paintFills", &json!(true));
    assert_eq!((click(&mut t, 51.0, Mods::default()), hovered(&mut t, 51.0, Mods::default())), (stroke(51.0), edge));
    assert_eq!((click(&mut t, 75.0, Mods::default()), hovered(&mut t, 75.0, Mods::default())), (fill(75.0), face));
    assert_eq!((click(&mut t, 51.0, shift), hovered(&mut t, 51.0, shift)), (fill(51.0), face));
    // Both off: nothing is painted or highlighted.
    t.set_option("paintFills", &json!(false));
    t.set_option("paintStrokes", &json!(false));
    for m in [Mods::default(), shift] {
        assert_eq!((click(&mut t, 51.0, m), hovered(&mut t, 51.0, m)), (vec![], None));
    }
    // A value that is not true or false is ignored.
    t.set_option("paintFills", &json!("yes"));
    assert_eq!(t.options()["paintFills"], false);
}

/// The cursor says what a click paints: a filled bucket over a face it fills, a brush over an
/// edge it paints, an empty bucket where it paints nothing, under each Paint Fills / Paint Strokes
/// setting and Shift; Alt keeps the Eyedropper, and Use Precise Cursors turns each into the
/// crosshair.
#[test]
fn bucket_cursor_shows_what_a_click_paints() {
    let (d, ..) = live_group_doc();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let shift = Mods { shift: true, ..Default::default() };
    let alt = Mods { alt: true, ..Default::default() };
    let at = |t: &LivePaintBucketTool, x: f64, m: Mods| t.cursor(&cx, Point::new(x, 25.0), m);
    let (face, edge, none) = (Cursor::LivePaintBucketFace, Cursor::LivePaintBucketEdge, Cursor::LivePaintBucket);
    let mut t = LivePaintBucketTool::default();
    // Paint Fills alone: the face, and with Shift the edge in reach.
    assert_eq!([at(&t, 51.0, Mods::default()), at(&t, 75.0, Mods::default()), at(&t, 400.0, Mods::default())], [face, face, none]);
    assert_eq!([at(&t, 51.0, shift), at(&t, 75.0, shift)], [edge, none]);
    assert_eq!([at(&t, 51.0, alt), at(&t, 400.0, alt)], [Cursor::Eyedropper, Cursor::Eyedropper]);
    // Paint Strokes alone: the edge in reach, nothing farther away; Shift fills the face.
    t.set_option("paintFills", &json!(false));
    t.set_option("paintStrokes", &json!(true));
    assert_eq!([at(&t, 51.0, Mods::default()), at(&t, 75.0, Mods::default())], [edge, none]);
    assert_eq!([at(&t, 51.0, shift), at(&t, 75.0, shift)], [face, face]);
    // Both: the edge in reach, else the face; Shift fills the face.
    t.set_option("paintFills", &json!(true));
    assert_eq!([at(&t, 51.0, Mods::default()), at(&t, 75.0, Mods::default()), at(&t, 400.0, Mods::default())], [edge, face, none]);
    assert_eq!(at(&t, 51.0, shift), face);
    // Both off: a click paints nothing.
    t.set_option("paintFills", &json!(false));
    t.set_option("paintStrokes", &json!(false));
    assert_eq!([at(&t, 51.0, Mods::default()), at(&t, 75.0, shift)], [none, none]);
    // Highlight off: the cursor still says what a click paints.
    let mut t = LivePaintBucketTool::default();
    t.set_option("highlight", &json!(false));
    assert_eq!([at(&t, 75.0, Mods::default()), at(&t, 51.0, shift)], [face, edge]);
    for c in [face, edge, none] {
        assert_eq!(c.precise(), Cursor::Crosshair, "{c:?}");
    }
}

/// Over a region of selected ordinary paths the cursor is the filled bucket once the pointer has
/// moved there (the move makes the selection's map), with Highlight on or off; with Paint Strokes
/// alone, a click there paints nothing and the bucket stays empty.
#[test]
fn bucket_cursor_fills_a_region_of_the_selected_paths() {
    let (d, a, b) = two_rects();
    let mut s = Selection::default();
    s.set([a, b]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let pos = Point::new(75.0, 50.0);
    for highlight in [true, false] {
        let mut t = LivePaintBucketTool::default();
        t.set_option("highlight", &json!(highlight));
        assert_eq!(t.cursor(&cx, pos, Mods::default()), Cursor::LivePaintBucket, "no map yet, highlight {highlight}");
        t.pointer(&cx, &ev(PointerKind::Move, 75.0, 50.0));
        t.poll(&cx, true);
        assert_eq!(t.cursor(&cx, pos, Mods::default()), Cursor::LivePaintBucketFace, "highlight {highlight}");
        assert_eq!(t.cursor(&cx, Point::new(400.0, 400.0), Mods::default()), Cursor::LivePaintBucket, "highlight {highlight}");
        t.set_option("paintFills", &json!(false));
        t.set_option("paintStrokes", &json!(true));
        assert_eq!(t.cursor(&cx, pos, Mods::default()), Cursor::LivePaintBucket, "highlight {highlight}");
        assert!(t.pointer(&cx, &ev(PointerKind::Down, 75.0, 50.0)).is_empty());
    }
}

/// With a Live Paint group and ordinary paths selected, a region of the paths outside the group
/// is highlighted and shows the filled bucket, as a click there fills it; with only the group
/// selected, the same point shows the empty bucket.
#[test]
fn bucket_fills_a_region_of_a_selection_that_mixes_a_group_and_paths() {
    let (mut d, a, b) = two_rects_at(200.0);
    let (g, _) = live_square(&mut d, Rect::new(0.0, 0.0, 50.0, 50.0));
    let p = paint();
    let pos = Point::new(275.0, 50.0);
    let mut s = Selection::default();
    s.set([g, a, b]);
    let mixed = cx(&d, &s, &p);
    let mut t = LivePaintBucketTool::default();
    t.pointer(&mixed, &ev(PointerKind::Move, pos.x, pos.y));
    t.poll(&mixed, true);
    assert!(!t.overlays(&mixed).is_empty(), "the region is highlighted");
    assert_eq!(t.cursor(&mixed, pos, Mods::default()), Cursor::LivePaintBucketFace);
    let acts = t.pointer(&mixed, &ev(PointerKind::Down, pos.x, pos.y));
    assert!(matches!(acts.as_slice(), [Action::Begin(_), Action::Preview(id, v)] if id == "livePaint.fill" && v.get("ids").is_some()), "{acts:?}");
    let mut s = Selection::default();
    s.set([g]);
    let live = cx(&d, &s, &p);
    let mut t = LivePaintBucketTool::default();
    t.set_option("cursorSwatchPreview", &json!(false));
    t.pointer(&live, &ev(PointerKind::Move, pos.x, pos.y));
    t.poll(&live, true);
    assert!(t.overlays(&live).is_empty());
    assert_eq!(t.cursor(&live, pos, Mods::default()), Cursor::LivePaintBucket);
}

#[test]
fn bucket_strokes_alone_paints_and_highlights_no_region_of_the_selection() {
    let (d, a, b) = two_rects();
    let mut s = Selection::default();
    s.set([a, b]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = LivePaintBucketTool::default();
    t.set_option("cursorSwatchPreview", &json!(false));
    t.pointer(&cx, &ev(PointerKind::Move, 75.0, 50.0));
    t.poll(&cx, true);
    assert!(!t.overlays(&cx).is_empty(), "Paint Fills highlights the region");
    t.set_option("paintFills", &json!(false));
    t.set_option("paintStrokes", &json!(true));
    t.pointer(&cx, &ev(PointerKind::Move, 75.0, 50.0));
    t.poll(&cx, true);
    assert!(t.overlays(&cx).is_empty());
    assert!(t.pointer(&cx, &ev(PointerKind::Down, 75.0, 50.0)).is_empty());
}

#[test]
fn bucket_options_set_the_highlight() {
    let (d, ..) = live_group_doc();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = LivePaintBucketTool::default();
    t.set_option("cursorSwatchPreview", &json!(false));
    let highlight = |t: &mut LivePaintBucketTool| {
        t.pointer(&cx, &ev(PointerKind::Move, 75.0, 25.0));
        match t.overlays(&cx).as_slice() {
            [] => None,
            [Overlay::Path { color, width, .. }] => Some((*color, *width)),
            ov => panic!("{ov:?}"),
        }
    };
    assert_eq!(highlight(&mut t), Some((HIGHLIGHT_RED, 4.0)));
    t.set_option("color", &json!("#00FF00"));
    t.set_option("width", &json!(9));
    assert_eq!(highlight(&mut t), Some(([0, 0xff, 0], 9.0)));
    t.set_option("color", &json!("light blue"));
    t.set_option("width", &json!("wide"));
    assert_eq!(highlight(&mut t), Some(([0x4f, 0x80, 0xff], 9.0)));
    t.set_option("color", &json!("#ff000080"));
    assert_eq!(t.options()["color"], "#4f80ff");
    t.set_option("width", &json!(100));
    assert_eq!(t.options()["width"], json!(LP_BUCKET_WIDTH_RANGE.1));
    t.set_option("width", &json!(0));
    assert_eq!(t.options()["width"], json!(LP_BUCKET_WIDTH_RANGE.0));
    // Highlight off: nothing is highlighted, and a click still paints.
    t.set_option("highlight", &json!(false));
    assert_eq!(highlight(&mut t), None);
    let acts = t.pointer(&cx, &ev(PointerKind::Down, 75.0, 25.0));
    assert!(matches!(acts.as_slice(), [Action::Begin(_), Action::Preview(id, _)] if id == "livePaint.fill"));
    t.pointer(&cx, &ev(PointerKind::Up, 75.0, 25.0));
    t.set_option("highlight", &json!(true));
    assert!(highlight(&mut t).is_some());
}

#[test]
fn bucket_highlights_an_edge_thinner_than_a_face() {
    let (d, ..) = live_group_doc();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = LivePaintBucketTool::default();
    t.set_option("cursorSwatchPreview", &json!(false));
    let width = |t: &mut LivePaintBucketTool, x: f64, shift: bool| {
        t.pointer(&cx, &ev(PointerKind::Move, x, 25.0).with_mods(Mods { shift, ..Default::default() }));
        match t.overlays(&cx).as_slice() {
            [Overlay::Path { width, .. }] => *width,
            ov => panic!("{ov:?}"),
        }
    };
    // The face at (75, 25) and, with Shift (Paint Strokes), the edge at x = 50.
    assert_eq!((width(&mut t, 75.0, false), width(&mut t, 50.0, true)), (4.0, 2.0));
    t.set_option("width", &json!(9));
    assert_eq!((width(&mut t, 75.0, false), width(&mut t, 50.0, true)), (9.0, 4.5));
    // With both on, the edge a click paints is drawn thin too.
    t.set_option("paintStrokes", &json!(true));
    assert_eq!((width(&mut t, 75.0, false), width(&mut t, 50.0, false)), (9.0, 4.5));
    // The Live Paint Selection tool outlines a face and an edge at its one Width.
    let mut sel = LivePaintSelectionTool::default();
    for x in [75.0, 50.0] {
        sel.pointer(&cx, &ev(PointerKind::Move, x, 25.0));
        let ov = sel.overlays(&cx);
        assert!(matches!(ov.as_slice(), [Overlay::Path { width: 4.0, .. }]), "{ov:?}");
    }
}

#[test]
fn bucket_alt_samples_face_edge_and_selected_region_without_painting() {
    let (mut d, _gid, face, edge) = live_group_doc();
    d.node_mut(face).unwrap().appearance.set_fill(vectorcraft_color::Paint::solid(vectorcraft_color::Color::WHITE));
    d.node_mut(edge).unwrap().appearance.set_stroke(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK));
    let s = Selection::default();
    let p = paint();
    let cx = crate::testutil::cx(&d, &s, &p);
    let mut t = LivePaintBucketTool::default();
    let alt = Mods { alt: true, ..Default::default() };
    assert_eq!(
        t.pointer(&cx, &ev(PointerKind::Down, 75.0, 25.0).with_mods(alt)),
        vec![Action::Exec("appearance.copyFrom".into(), json!({"source": face.0, "defaultsOnly": true}))]
    );
    assert_eq!(
        t.pointer(&cx, &ev(PointerKind::Down, 50.0, 25.0).with_mods(alt)),
        vec![Action::Exec("appearance.copyFrom".into(), json!({"source": edge.0, "defaultsOnly": true}))]
    );

    let (d, a, b) = two_rects();
    let mut s = Selection::default();
    s.set([a, b]);
    let cx = crate::testutil::cx(&d, &s, &p);
    assert_eq!(
        t.pointer(&cx, &ev(PointerKind::Down, 75.0, 50.0).with_mods(alt)),
        vec![Action::Exec("appearance.copyFrom".into(), json!({"source": b.0, "defaultsOnly": true}))]
    );
    assert!(t.pointer(&cx, &ev(PointerKind::Down, 400.0, 400.0).with_mods(alt)).is_empty());
    let (d, _, _, _) = live_group_doc();
    assert!(t.pointer(&crate::testutil::cx(&d, &Selection::default(), &p), &ev(PointerKind::Down, 75.0, 25.0).with_mods(alt)).is_empty());
}

#[test]
fn bucket_alt_shift_samples_only_solid_color_and_restores_hover() {
    let (mut d, _gid, face, _edge) = live_group_doc();
    d.node_mut(face).unwrap().appearance.set_fill(vectorcraft_color::Paint::solid(vectorcraft_color::Color::WHITE));
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = LivePaintBucketTool::default();
    let alt = Mods { alt: true, ..Default::default() };
    let both = Mods { alt: true, shift: true, ..Default::default() };
    let pos = Point::new(75.0, 25.0);
    assert_eq!(t.cursor(&cx, pos, Mods::default()), Cursor::LivePaintBucketFace);
    t.pointer(&cx, &ev(PointerKind::Move, 75.0, 25.0));
    assert!(!t.overlays(&cx).is_empty());
    t.pointer(&cx, &ev(PointerKind::Move, 75.0, 25.0).with_mods(alt));
    assert_eq!(t.cursor(&cx, pos, alt), Cursor::Eyedropper);
    assert_eq!(t.id(), "livePaintBucket");
    assert!(t.overlays(&cx).is_empty());
    assert_eq!(
        t.pointer(&cx, &ev(PointerKind::Down, 75.0, 25.0).with_mods(both)),
        vec![Action::Exec("paint.sampleColor".into(), json!({"color": crate::params::color_json(&vectorcraft_color::Color::WHITE), "ids": []}))]
    );
    assert!(t.pointer(&cx, &ev(PointerKind::Down, 400.0, 400.0).with_mods(both)).is_empty());
    t.pointer(&cx, &ev(PointerKind::Move, 75.0, 25.0));
    assert_eq!(t.cursor(&cx, pos, Mods::default()), Cursor::LivePaintBucketFace);
    assert!(!t.overlays(&cx).is_empty());
}

#[test]
fn bucket_alt_shift_samples_gradient_image_and_stroke_color() {
    let (mut d, _a, b) = two_rects();
    let gradient = vectorcraft_color::Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default())));
    d.node_mut(b).unwrap().appearance.set_fill(gradient.clone());
    let s = Selection::default();
    let p = paint();
    let both = Mods { alt: true, shift: true, ..Default::default() };
    let mut t = LivePaintBucketTool::default();
    assert_eq!(
        t.pointer(&cx(&d, &s, &p), &ev(PointerKind::Down, 100.0, 50.0).with_mods(both)),
        vec![Action::Exec(
            "paint.sampleColor".into(),
            json!({"color": crate::params::color_json(&vectorcraft_color::Color::rgb(0.5, 0.5, 0.5)), "ids": []})
        )]
    );

    let (mut d, _gid, _face, edge) = live_group_doc();
    d.node_mut(edge).unwrap().appearance.set_stroke(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK));
    assert_eq!(
        t.pointer(&cx(&d, &s, &p), &ev(PointerKind::Down, 50.0, 25.0).with_mods(both)),
        vec![Action::Exec("paint.sampleColor".into(), json!({"color": crate::params::color_json(&vectorcraft_color::Color::BLACK), "ids": []}))]
    );

    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let img = craft_image_codecs::Image::from_raw(
        3,
        1,
        craft_image_codecs::ChannelLayout::Rgba,
        craft_image_codecs::SampleType::U8,
        vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255],
    )
    .unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    d.images.insert("px".into(), vectorcraft_doc::ImageBlob::png(png));
    let im = vectorcraft_doc::ImageObject {
        key: "px".into(),
        width: 3,
        height: 1,
        xf: craft_geom::Affine::scale(10.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let id = d.alloc_id();
    d.insert(Some(l), 0, Node::new(id, vectorcraft_doc::NodeKind::Image(Box::new(im)))).unwrap();
    let mut cx = cx(&d, &s, &p);
    cx.raster_sample = 3;
    assert_eq!(
        t.pointer(&cx, &ev(PointerKind::Down, 15.0, 5.0).with_mods(Mods { alt: true, ..Default::default() })),
        vec![Action::Exec(
            "paint.sampleColor".into(),
            json!({"color": crate::params::color_json(&vectorcraft_color::Color::rgb8(85, 85, 85)), "stroke": false, "ids": [], "clearStroke": true})
        )]
    );
    assert_eq!(
        t.pointer(&cx, &ev(PointerKind::Down, 15.0, 5.0).with_mods(both)),
        vec![Action::Exec(
            "paint.sampleColor".into(),
            json!({"color": crate::params::color_json(&vectorcraft_color::Color::rgb8(85, 85, 85)), "ids": []})
        )]
    );
}

#[test]
fn bucket_on_plain_selection_makes_live_paint() {
    let (d, a, b) = two_rects();
    let mut s = Selection::default();
    s.set([a, b]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = LivePaintBucketTool::default();
    let acts = t.pointer(&cx, &ev(PointerKind::Down, 75.0, 50.0));
    let [Action::Begin(_), Action::Preview(id, v)] = acts.as_slice() else { panic!("{acts:?}") };
    assert_eq!(id, "livePaint.fill");
    assert_eq!(v["ids"], json!([a.0, b.0]));
}

#[test]
fn bucket_rebuilds_its_map_for_a_new_revision_at_the_same_address() {
    let (mut d, a, b) = two_rects();
    let mut s = Selection::default();
    s.set([a, b]);
    let p = paint();
    let mut t = LivePaintBucketTool::default();
    let cx1 = ToolContext { revision: (1, 1), ..cx(&d, &s, &p) };
    t.pointer(&cx1, &ev(PointerKind::Move, 75.0, 50.0));
    // A later revision of the document, with the squares 300 pt to the right, at the same address.
    d = two_rects_at(300.0).0;
    let cx2 = ToolContext { revision: (1, 2), ..cx(&d, &s, &p) };
    let acts = t.pointer(&cx2, &ev(PointerKind::Down, 375.0, 50.0));
    assert_eq!(
        acts,
        vec![
            Action::Begin("Live Paint Bucket".into()),
            Action::Preview("livePaint.fill".into(), json!({ "ids": [a.0, b.0], "point": [375.0, 50.0] }))
        ]
    );
}

#[test]
fn bucket_keeps_its_map_while_the_document_is_unchanged() {
    let (d, a, b) = two_rects();
    let mut s = Selection::default();
    s.set([a, b]);
    let p = paint();
    let mut t = LivePaintBucketTool::default();
    let cx1 = ToolContext { revision: (1, 1), ..cx(&d, &s, &p) };
    t.pointer(&cx1, &ev(PointerKind::Move, 75.0, 50.0));
    let acts = t.pointer(&cx1, &ev(PointerKind::Down, 75.0, 50.0));
    assert!(matches!(acts.as_slice(), [Action::Begin(_), Action::Preview(id, _)] if id == "livePaint.fill"), "{acts:?}");
    t.pointer(&cx1, &ev(PointerKind::Up, 75.0, 50.0));
    // The fill left the document as it was: the map still fits it.
    t.pointer(&cx1, &ev(PointerKind::Move, 25.0, 50.0));
    assert_eq!(t.cache.builds, 1, "a hover after a fill that changed nothing");
    // A new revision of the same art keeps the map; one with an object moved builds it again.
    let cx2 = ToolContext { revision: (1, 2), ..cx(&d, &s, &p) };
    t.pointer(&cx2, &ev(PointerKind::Move, 25.0, 50.0));
    assert_eq!(t.cache.builds, 1, "a hover on a new revision of the same art");
    let mut moved = d.clone();
    moved.node_mut(b).unwrap().transform(craft_geom::Affine::translate((10.0, 0.0)), false);
    let cx3 = ToolContext { revision: (1, 3), ..cx(&moved, &s, &p) };
    t.pointer(&cx3, &ev(PointerKind::Move, 25.0, 50.0));
    assert_eq!(t.cache.builds, 2, "a hover on a new revision of other art");
}

#[test]
fn bucket_hover_builds_a_large_map_on_another_thread() {
    let (d, s) = square_row(40);
    let p = paint();
    let mut t = LivePaintBucketTool::default();
    let cx = ToolContext { revision: (1, 1), ..cx(&d, &s, &p) };
    let hover = ev(PointerKind::Move, 15.0, 10.0);
    t.pointer(&cx, &hover);
    assert_eq!(t.cache.builds, 0, "the first hover returns before the map is built");
    assert!(t.waiting() && t.hover == LpHover::None, "{:?}", t.hover);
    poll_until_ready(&mut t, &cx);
    assert!(matches!(t.hover, LpHover::Region(_)), "{:?}", t.hover);
    assert_eq!((t.cache.builds, t.cache.background), (1, 1));
    assert_eq!(t.overlays(&cx).iter().filter(|o| matches!(o, Overlay::Path { .. })).count(), 1);
}

#[test]
fn bucket_takes_the_map_it_waits_for_while_hovering_a_live_paint_group() {
    let (mut d, s) = square_row(40);
    live_square(&mut d, Rect::new(100.0, 100.0, 200.0, 200.0));
    let p = paint();
    let mut t = LivePaintBucketTool::default();
    let cx = cx(&d, &s, &p);
    t.pointer(&cx, &ev(PointerKind::Move, 15.0, 10.0));
    assert!(t.waiting());
    t.pointer(&cx, &ev(PointerKind::Move, 150.0, 150.0));
    assert!(matches!(t.hover, LpHover::Part(_)), "{:?}", t.hover);
    poll_until_ready(&mut t, &cx);
    assert!(matches!(t.hover, LpHover::Part(_)), "{:?}", t.hover);
    assert_eq!((t.cache.builds, t.cache.background), (1, 1));
}

#[test]
fn live_paint_selection_hover_builds_no_map_of_the_selection() {
    let (d, s) = square_row(3);
    let p = paint();
    let mut t = LivePaintSelectionTool::default();
    let cx = cx(&d, &s, &p);
    t.pointer(&cx, &ev(PointerKind::Move, 15.0, 10.0));
    assert_eq!(t.hover, LpHover::None);
    assert_eq!(t.cache.builds, 0);
    assert!(!t.waiting());
}

/// When the pointer leaves the canvas, the Live Paint Selection tool's highlight goes.
#[test]
fn live_paint_selection_hover_ended_drops_the_highlight() {
    let (d, ..) = live_group_doc();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = LivePaintSelectionTool::default();
    t.pointer(&cx, &ev(PointerKind::Move, 75.0, 25.0));
    let ov = t.overlays(&cx);
    assert!(ov.iter().any(|o| matches!(o, Overlay::Path { .. })), "{ov:?}");
    t.hover_ended(&cx);
    assert!(t.overlays(&cx).is_empty());
}

/// A Live Paint Selection click pressed with `down`: the press does nothing, and the release does
/// what is returned.
fn lp_click(t: &mut LivePaintSelectionTool, cx: &ToolContext, down: PointerEvent) -> Vec<Action> {
    assert!(t.pointer(cx, &down).is_empty(), "the press changes nothing");
    t.pointer(cx, &PointerEvent { kind: PointerKind::Up, ..down })
}

#[test]
fn live_paint_selection_sampling_hides_the_part_highlight_and_samples_on_press() {
    let (mut d, _, face, edge) = live_group_doc();
    let layer = d.layers[0].id;
    let source = d.alloc_id();
    d.insert(Some(layer), 0, Node::path(source, shapes::rectangle(Rect::new(200.0, 0.0, 250.0, 50.0)), Appearance::default_art())).unwrap();
    let mut selection = Selection::default();
    selection.set([face, edge]);
    let paint = paint();
    let cx = cx(&d, &selection, &paint);
    let mut tool = LivePaintSelectionTool::default();
    let alt = Mods { alt: true, ..Default::default() };
    let alt_shift = Mods { alt: true, shift: true, ..Default::default() };

    tool.pointer(&cx, &ev(PointerKind::Move, 75.0, 25.0));
    assert!(tool.overlays(&cx).iter().any(|o| matches!(o, Overlay::Path { .. })));
    tool.pointer(&cx, &ev(PointerKind::Move, 75.0, 25.0).with_mods(alt));
    assert_eq!(tool.cursor(&cx, Point::new(75.0, 25.0), alt), Cursor::Eyedropper);
    assert!(tool.overlays(&cx).is_empty(), "the part under the pipette has no selection highlight");

    let color = d.node(source).unwrap().appearance.fill_paint().color().unwrap();
    for (mods, expected) in [
        (alt, Action::Exec("appearance.copyFrom".into(), json!({"source": source.0}))),
        (alt_shift, Action::Exec("paint.sampleColor".into(), json!({"color": crate::params::color_json(&color)}))),
    ] {
        assert_eq!(tool.pointer(&cx, &ev(PointerKind::Down, 225.0, 25.0).with_mods(mods)), vec![expected]);
        // The modifier can be lifted before the pointer button.
        assert_eq!(tool.cursor(&cx, Point::new(75.0, 25.0), Mods::default()), Cursor::Eyedropper);
        assert!(tool.pointer(&cx, &ev(PointerKind::Down, 225.0, 25.0).with_mods(mods)).is_empty());
        assert!(tool.pointer(&cx, &ev(PointerKind::Drag, 75.0, 25.0)).is_empty());
        assert!(tool.overlays(&cx).is_empty());
        assert!(tool.pointer(&cx, &ev(PointerKind::Up, 225.0, 25.0)).is_empty());
        assert_eq!(tool.cursor(&cx, Point::new(75.0, 25.0), Mods::default()), Cursor::LivePaintSelectFace);
        for kind in [PointerKind::DoubleClick, PointerKind::TripleClick] {
            assert!(tool.pointer(&cx, &ev(kind, 75.0, 25.0)).is_empty(), "{kind:?} belongs to the sample press");
        }
    }
    assert!(tool.pointer(&cx, &ev(PointerKind::Down, 400.0, 25.0).with_mods(alt)).is_empty());
    assert!(tool.pointer(&cx, &ev(PointerKind::Up, 400.0, 25.0).with_mods(alt)).is_empty(), "a miss preserves the selection");
    tool.pointer(&cx, &ev(PointerKind::Move, 75.0, 25.0));
    assert!(tool.overlays(&cx).iter().any(|o| matches!(o, Overlay::Path { .. })));
}

#[test]
fn live_paint_selection_sampling_resets_shift_click_history() {
    let (d, _, face, edge) = live_group_doc();
    let selection = Selection::default();
    let paint = paint();
    let cx = cx(&d, &selection, &paint);
    let shift = Mods { shift: true, ..Default::default() };
    let alt_shift = Mods { alt: true, ..shift };

    for double in [false, true] {
        let mut t = LivePaintSelectionTool::default();
        assert_eq!(
            lp_click(&mut t, &cx, ev(PointerKind::Down, 75.0, 25.0).with_mods(shift)),
            vec![Action::Exec("select.toggle".into(), json!({"id": face.0}))]
        );
        // A miss still interrupts the Shift-click sequence.
        assert!(t.pointer(&cx, &ev(PointerKind::Down, 400.0, 25.0).with_mods(alt_shift)).is_empty());
        assert!(t.pointer(&cx, &ev(PointerKind::Up, 400.0, 25.0).with_mods(shift)).is_empty());
        assert_eq!(
            lp_click(&mut t, &cx, ev(PointerKind::Down, 51.0, 25.0).with_mods(shift)),
            vec![Action::Exec("select.toggle".into(), json!({"id": edge.0}))]
        );
        let toggle_edge = vec![Action::Exec("select.toggle".into(), json!({"ids": [edge.0]}))];
        if double {
            assert_eq!(t.pointer(&cx, &ev(PointerKind::DoubleClick, 51.0, 25.0).with_mods(shift)), toggle_edge);
        }
        // The follow-up corrects the edge toggles since sampling. It never toggles the earlier face.
        let expected = if double { toggle_edge } else { vec![] };
        assert_eq!(t.pointer(&cx, &ev(PointerKind::TripleClick, 51.0, 25.0).with_mods(shift)), expected);
    }
}

#[test]
fn live_paint_selection_sampling_ends_on_escape_or_deactivation() {
    let (d, _, face, _) = live_group_doc();
    let selection = Selection::default();
    let paint = paint();
    let cx = cx(&d, &selection, &paint);
    let mut t = LivePaintSelectionTool::default();
    let alt = Mods { alt: true, ..Default::default() };
    for escape in [true, false] {
        assert!(t.pointer(&cx, &ev(PointerKind::Down, 400.0, 25.0).with_mods(alt)).is_empty());
        assert_eq!(t.cursor(&cx, Point::new(75.0, 25.0), Mods::default()), Cursor::Eyedropper);
        if escape {
            t.key(&cx, ToolKey::Escape, Mods::default());
        } else {
            t.deactivate(&cx);
        }
        assert_eq!(t.cursor(&cx, Point::new(75.0, 25.0), Mods::default()), Cursor::LivePaintSelectFace);
        assert!(t.pointer(&cx, &ev(PointerKind::Up, 75.0, 25.0)).is_empty());
        assert_eq!(lp_click(&mut t, &cx, ev(PointerKind::Down, 75.0, 25.0)), vec![Action::Exec("select.set".into(), json!({"ids": [face.0]}))]);
    }
}

#[test]
fn live_paint_selection_sampling_waits_for_an_ordinary_drag_to_end() {
    let (d, ..) = live_group_doc();
    let selection = Selection::default();
    let paint = paint();
    let cx = cx(&d, &selection, &paint);
    let mut tool = LivePaintSelectionTool::default();
    let alt = Mods { alt: true, ..Default::default() };

    assert!(tool.pointer(&cx, &ev(PointerKind::Down, 75.0, 25.0)).is_empty());
    assert!(tool.pointer(&cx, &ev(PointerKind::Drag, 120.0, 35.0).with_mods(alt)).is_empty());
    assert_eq!(tool.cursor(&cx, Point::new(120.0, 35.0), alt), Cursor::LivePaintSelectFace);
    assert!(tool.overlays(&cx).iter().any(|o| matches!(o, Overlay::Marquee(_))));
    let release = tool.pointer(&cx, &ev(PointerKind::Up, 120.0, 35.0).with_mods(alt));
    assert!(matches!(release.as_slice(), [Action::Exec(command, _)] if command == "select.set"), "{release:?}");
    assert_eq!(tool.cursor(&cx, Point::new(120.0, 35.0), alt), Cursor::Eyedropper);
}

/// Ordinary edge focus, click selection and Shift toggling target the same eligible part.
#[test]
fn live_paint_selection_plain_edge_hover_and_click_agree() {
    let (d, _group, face, edge) = live_group_doc();
    let selection = Selection::default();
    let paint = paint();
    let cx = cx(&d, &selection, &paint);
    let mut tool = LivePaintSelectionTool::default();
    tool.pointer(&cx, &ev(PointerKind::Move, 75.0, 25.0));
    assert_eq!(tool.cursor(&cx, Point::new(75.0, 25.0), Mods::default()), Cursor::LivePaintSelectFace);
    assert_eq!(lp_click(&mut tool, &cx, ev(PointerKind::Down, 75.0, 25.0)), vec![Action::Exec("select.set".into(), json!({"ids": [face.0]}))]);
    tool.pointer(&cx, &ev(PointerKind::Move, 51.0, 25.0));
    assert_eq!(tool.cursor(&cx, Point::new(51.0, 25.0), Mods::default()), Cursor::LivePaintSelectEdge);
    let overlays = tool.overlays(&cx);
    let [Overlay::Path { path, .. }] = overlays.as_slice() else { panic!("the focused edge is highlighted: {overlays:?}") };
    assert_eq!(*path, d.node(edge).unwrap().path_data().unwrap().to_bezpath());
    assert_eq!(lp_click(&mut tool, &cx, ev(PointerKind::Down, 51.0, 25.0)), vec![Action::Exec("select.set".into(), json!({"ids": [edge.0]}))]);
    let shift = Mods { shift: true, ..Default::default() };
    assert_eq!(
        lp_click(&mut tool, &cx, ev(PointerKind::Down, 51.0, 25.0).with_mods(shift)),
        vec![Action::Exec("select.toggle".into(), json!({"id": edge.0}))]
    );
}

#[test]
fn live_paint_selection_selects_faces() {
    let (d, _gid, f2, e) = live_group_doc();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = LivePaintSelectionTool::default();
    let acts = lp_click(&mut t, &cx, ev(PointerKind::Down, 75.0, 25.0));
    assert_eq!(acts, vec![Action::Exec("select.set".into(), json!({ "ids": [f2.0] }))]);
    let acts = lp_click(&mut t, &cx, ev(PointerKind::Down, 51.0, 25.0));
    assert_eq!(acts, vec![Action::Exec("select.set".into(), json!({ "ids": [e.0] }))]);
    let acts = lp_click(&mut t, &cx, ev(PointerKind::Down, 300.0, 300.0));
    assert_eq!(acts, vec![Action::Exec("select.none".into(), json!({}))]);
}

#[test]
fn live_paint_selection_options_choose_what_a_click_selects() {
    let (d, _gid, f2, e) = live_group_doc();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let set = |ids: &[NodeId]| vec![Action::Exec("select.set".into(), json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() }))];
    let none = vec![Action::Exec("select.none".into(), json!({}))];
    let mut t = LivePaintSelectionTool::default();
    assert_eq!(t.options(), json!({"selectFills": true, "selectStrokes": true, "color": "#ff2a2a", "width": 4.0}));
    // Select Fills off: a click inside a face selects nothing, and a click by an edge selects it.
    t.set_option("selectFills", &json!(false));
    assert_eq!(lp_click(&mut t, &cx, ev(PointerKind::Down, 75.0, 25.0)), none);
    t.pointer(&cx, &ev(PointerKind::Move, 75.0, 25.0));
    assert!(t.overlays(&cx).is_empty());
    assert_eq!(lp_click(&mut t, &cx, ev(PointerKind::Down, 51.0, 25.0)), set(&[e]));
    assert_eq!(lp_click(&mut t, &cx, ev(PointerKind::Down, 49.0, 25.0)), set(&[e]));
    // Select Strokes off: a click by an edge selects the face under the pointer.
    t.set_option("selectFills", &json!(true));
    t.set_option("selectStrokes", &json!(false));
    assert_eq!(lp_click(&mut t, &cx, ev(PointerKind::Down, 51.0, 25.0)), set(&[f2]));
    t.pointer(&cx, &ev(PointerKind::Move, 51.0, 25.0));
    let ov = t.overlays(&cx);
    let [Overlay::Path { path, .. }] = ov.as_slice() else { panic!("{ov:?}") };
    assert_eq!(path.bounding_box(), Rect::new(50.0, 0.0, 100.0, 50.0), "the face, not the edge");
    // Both off: nothing is selected or highlighted.
    t.set_option("selectFills", &json!(false));
    for x in [51.0, 75.0] {
        assert_eq!(lp_click(&mut t, &cx, ev(PointerKind::Down, x, 25.0)), none);
        t.pointer(&cx, &ev(PointerKind::Move, x, 25.0));
        assert!(t.overlays(&cx).is_empty());
    }
    let shift = Mods { shift: true, ..Default::default() };
    assert!(lp_click(&mut t, &cx, ev(PointerKind::Down, 75.0, 25.0).with_mods(shift)).is_empty());
}

#[test]
fn live_paint_selection_click_outside_the_faces_selects_the_edge_it_highlights() {
    let mut d = Document::new(500.0, 500.0);
    let (_, [_, _, right, _]) = live_square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0));
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = LivePaintSelectionTool::default();
    // With Select Fills on or off, 2 pt right of the square, the pointer
    // highlights the square's right side, and a click selects that side (Shift-click adds it).
    for fills in [true, false] {
        t.set_option("selectFills", &json!(fills));
        t.pointer(&cx, &ev(PointerKind::Move, 102.0, 50.0));
        let ov = t.overlays(&cx);
        let [Overlay::Path { path, .. }] = ov.as_slice() else { panic!("{ov:?}") };
        assert_eq!(path.bounding_box(), Rect::new(100.0, 0.0, 100.0, 100.0));
        let acts = lp_click(&mut t, &cx, ev(PointerKind::Down, 102.0, 50.0));
        assert_eq!(acts, vec![Action::Exec("select.set".into(), json!({ "ids": [right.0] }))]);
        let acts = lp_click(&mut t, &cx, ev(PointerKind::Down, 102.0, 50.0).with_mods(Mods { shift: true, ..Default::default() }));
        assert_eq!(acts, vec![Action::Exec("select.toggle".into(), json!({ "id": right.0 }))]);
    }
    // Farther than 4 pixels from every edge: no highlight, and a click selects nothing.
    t.pointer(&cx, &ev(PointerKind::Move, 106.0, 50.0));
    assert!(t.overlays(&cx).is_empty());
    assert_eq!(lp_click(&mut t, &cx, ev(PointerKind::Down, 106.0, 50.0)), vec![Action::Exec("select.none".into(), json!({}))]);
}

/// A Live Paint group of three faces in a row, A (0..50), B (50..100) and C (100..150), 50 pt tall,
/// with these edges: AB between A and B, with no stroke; BC between B and C, stroked red; the tops
/// of A and B stroked black; the top of C stroked red; and one bottom edge under all three,
/// stroked black. Returns the group, the faces [A, B, C] and the edges [AB, BC, top A, top B,
/// top C, bottom].
fn live_strip(d: &mut Document) -> (NodeId, [NodeId; 3], [NodeId; 6]) {
    let l = d.layers[0].id;
    let black = Paint::solid(vectorcraft_color::Color::BLACK);
    let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
    let mut kids = vec![empty_sources(d)];
    let mut fs = [NodeId(0); 3];
    for (k, x) in [0.0, 50.0, 100.0].into_iter().enumerate() {
        fs[k] = d.alloc_id();
        let mut face = Node::path(fs[k], shapes::rectangle(Rect::new(x, 0.0, x + 50.0, 50.0)), Appearance::default());
        face.name = Some(FACE_NAME.into());
        kids.push(Arc::new(face));
    }
    let pt = Point::new;
    let lines = [
        (pt(50.0, 0.0), pt(50.0, 50.0), None),
        (pt(100.0, 0.0), pt(100.0, 50.0), Some(red.clone())),
        (pt(0.0, 0.0), pt(50.0, 0.0), Some(black.clone())),
        (pt(50.0, 0.0), pt(100.0, 0.0), Some(black.clone())),
        (pt(100.0, 0.0), pt(150.0, 0.0), Some(red)),
        (pt(0.0, 50.0), pt(150.0, 50.0), Some(black)),
    ];
    let mut es = [NodeId(0); 6];
    for (k, (from, to, stroke)) in lines.into_iter().enumerate() {
        es[k] = d.alloc_id();
        let mut a = Appearance::default();
        if let Some(s) = stroke {
            a.set_stroke(s);
        }
        let mut edge = Node::path(es[k], shapes::line(from, to), a);
        edge.name = Some(EDGE_NAME.into());
        kids.push(Arc::new(edge));
    }
    let gid = d.alloc_id();
    let mut g = Node::group(gid, kids);
    g.name = Some(LIVE_PAINT_NAME.into());
    let at = d.layers[0].children().map_or(0, |c| c.len());
    d.insert(Some(l), at, g).unwrap();
    (gid, fs, es)
}

#[test]
fn live_paint_flood_crosses_unstroked_edges_and_stops_at_stroked_ones() {
    let mut d = Document::new(500.0, 500.0);
    let (g, [a, b, c], [ab, bc, ..]) = live_strip(&mut d);
    let group = |d: &Document| d.node(g).unwrap().clone();
    assert_eq!(flood_faces(&group(&d), a), vec![a, b]);
    assert_eq!(flood_faces(&group(&d), b), vec![b, a]);
    assert_eq!(flood_faces(&group(&d), c), vec![c]);
    // A hidden edge does not part the faces either; a hidden face is not reached and does not start
    // a flood; an id that is not a face of the group reaches nothing.
    let mut hidden = d.clone();
    hidden.node_mut(bc).unwrap().visible = false;
    assert_eq!(flood_faces(&group(&hidden), a), vec![a, b, c]);
    hidden.node_mut(b).unwrap().visible = false;
    assert_eq!(flood_faces(&group(&hidden), a), vec![a]);
    assert!(flood_faces(&group(&hidden), b).is_empty());
    assert!(flood_faces(&group(&d), ab).is_empty());
    // An edge whose stroke is hidden, 0 pt wide or fully transparent, or that is itself fully
    // transparent, draws no stroke, so the flood crosses it.
    use vectorcraft_doc::appearance::{AppearanceItem, StrokeLayer};
    let base = d.node(bc).unwrap().appearance.stroke().unwrap().clone();
    let changes: [fn(&mut StrokeLayer); 3] = [|s| s.visible = false, |s| s.width = 0.0, |s| s.opacity = 0.0];
    for change in changes {
        let mut e = d.clone();
        let mut s = base.clone();
        change(&mut s);
        e.node_mut(bc).unwrap().appearance.items.retain(|i| !matches!(i, AppearanceItem::Stroke(_)));
        e.node_mut(bc).unwrap().appearance.items.push(AppearanceItem::Stroke(s));
        assert_eq!(flood_faces(&group(&e), a), vec![a, b, c]);
    }
    let mut e = d.clone();
    e.node_mut(bc).unwrap().opacity = 0.0;
    assert_eq!(flood_faces(&group(&e), a), vec![a, b, c]);
}

/// Faces P (0..50) and Q (50..100) above one edge from (0, 0) to (100, 0) and face R (0..100) below
/// it, with no edge between P and Q (as where a Gap Detection line parts them): P and Q each run
/// along part of the edge, and R along all of it.
#[test]
fn live_paint_flood_measures_faces_along_part_of_an_edge() {
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let mut kids = vec![empty_sources(&mut d)];
    let mut ids = [NodeId(0); 3];
    for (k, r) in [Rect::new(0.0, -50.0, 50.0, 0.0), Rect::new(50.0, -50.0, 100.0, 0.0), Rect::new(0.0, 0.0, 100.0, 50.0)].into_iter().enumerate() {
        ids[k] = d.alloc_id();
        let mut face = Node::path(ids[k], shapes::rectangle(r), Appearance::default());
        face.name = Some(FACE_NAME.into());
        kids.push(Arc::new(face));
    }
    let [p, q, r] = ids;
    let mut edge = Node::path(d.alloc_id(), shapes::line(Point::new(0.0, 0.0), Point::new(100.0, 0.0)), Appearance::default());
    edge.name = Some(EDGE_NAME.into());
    kids.push(Arc::new(edge));
    let gid = d.alloc_id();
    let mut g = Node::group(gid, kids);
    g.name = Some(LIVE_PAINT_NAME.into());
    d.insert(Some(l), 0, g).unwrap();
    let group = d.node(gid).unwrap().clone();
    // P reaches R across the edge, and Q through R; P and Q only touch at (50, 0).
    assert_eq!(flood_faces(&group, p), vec![p, r, q]);
    let mut without_r = d.clone();
    without_r.node_mut(r).unwrap().visible = false;
    assert_eq!(flood_faces(without_r.node(gid).unwrap(), p), vec![p]);
}

/// Face P (0..100) above unstroked edges along y = 0 split at `splits`, whose outline runs along
/// all of them with one segment, and below them one face between each two splits, the faces parted
/// from each other by stroked edges. A flood from any face below reaches P and, through it, the
/// others; this holds when the outline's middle is no edge's middle (30), is the end shared by two
/// edges (50), and is the middle of an edge shorter than the outline (25 and 75).
#[test]
fn live_paint_flood_crosses_an_outline_segment_that_spans_several_edges() {
    for splits in [vec![30.0], vec![50.0], vec![25.0, 75.0]] {
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let mut kids = vec![empty_sources(&mut d)];
        let xs: Vec<f64> = std::iter::once(0.0).chain(splits.iter().copied()).chain(std::iter::once(100.0)).collect();
        let add_face = |d: &mut Document, kids: &mut Vec<Arc<Node>>, r: Rect| {
            let id = d.alloc_id();
            let mut face = Node::path(id, shapes::rectangle(r), Appearance::default());
            face.name = Some(FACE_NAME.into());
            kids.push(Arc::new(face));
            id
        };
        let p = add_face(&mut d, &mut kids, Rect::new(0.0, -50.0, 100.0, 0.0));
        let below: Vec<NodeId> = xs.windows(2).map(|w| add_face(&mut d, &mut kids, Rect::new(w[0], 0.0, w[1], 50.0))).collect();
        let pt = Point::new;
        let lines = xs
            .windows(2)
            .map(|w| (pt(w[0], 0.0), pt(w[1], 0.0), false))
            .chain(splits.iter().map(|&x| (pt(x, 0.0), pt(x, 50.0), true)))
            .collect::<Vec<_>>();
        for (from, to, stroked) in lines {
            let mut a = Appearance::default();
            if stroked {
                a.set_stroke(Paint::solid(vectorcraft_color::Color::BLACK));
            }
            let mut edge = Node::path(d.alloc_id(), shapes::line(from, to), a);
            edge.name = Some(EDGE_NAME.into());
            kids.push(Arc::new(edge));
        }
        let gid = d.alloc_id();
        let mut g = Node::group(gid, kids);
        g.name = Some(LIVE_PAINT_NAME.into());
        d.insert(Some(l), 0, g).unwrap();
        let group = d.node(gid).unwrap().clone();
        let mut all = below.clone();
        all.push(p);
        all.sort();
        for &f in &below {
            let mut got = flood_faces(&group, f);
            assert_eq!(got.first(), Some(&f), "{splits:?}");
            got.sort();
            assert_eq!(got, all, "{splits:?} from {f:?}");
        }
    }
}

/// A Live Paint group built from `paths` as `livePaint.make` builds one, with Gap Detection closing
/// gaps up to `gap` pt when given, and with no stroke on any edge. Returns the group and its faces.
fn live_from_paths(paths: Vec<PathData>, gap: Option<f64>) -> (Node, Vec<NodeId>) {
    let mut d = Document::new(500.0, 500.0);
    let shapes: Vec<po::Shape> = paths.into_iter().enumerate().map(|(k, p)| po::Shape::new(p, FillRule::NonZero, k as u64)).collect();
    let (regions, lines) = match gap {
        Some(g) => {
            let (r, e, _) = po::live_paint_with_gaps(&shapes, g);
            (r, e)
        }
        None => po::live_paint(&shapes),
    };
    let mut kids = vec![empty_sources(&mut d)];
    let mut ids = vec![];
    for r in regions {
        let id = d.alloc_id();
        let mut face = Node::path(id, r.path, Appearance::default());
        face.name = Some(FACE_NAME.into());
        kids.push(Arc::new(face));
        ids.push(id);
    }
    for e in lines {
        let mut edge = Node::path(d.alloc_id(), e.path, Appearance::default());
        edge.name = Some(EDGE_NAME.into());
        kids.push(Arc::new(edge));
    }
    let mut g = Node::group(d.alloc_id(), kids);
    g.name = Some(LIVE_PAINT_NAME.into());
    (g, ids)
}

/// Live Paint groups built from curves, one with a T-junction where lines end inside an ellipse and
/// one with Gap Detection closing the gap between a curve's end and a circle: with no stroke on any
/// edge, a flood from any face reaches every face.
#[test]
fn live_paint_flood_crosses_unstroked_curves_in_built_groups() {
    let pt = Point::new;
    let frame = shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0));
    let t_junction = vec![
        frame,
        shapes::ellipse(Rect::new(50.0, 60.0, 150.0, 140.0)),
        shapes::line(pt(113.0, 0.0), pt(113.0, 80.0)),
        shapes::line(pt(113.0, 200.0), pt(113.0, 120.0)),
    ];
    let a = |p: Point, h_in: Point, h_out: Point| craft_geom::Anchor { p, h_in, h_out, kind: craft_geom::AnchorKind::Smooth };
    let (start, end) = (pt(102.7, 20.0), pt(109.0, 100.0 + (2500.0f64 - 81.0).sqrt() - 2.0));
    let curve = PathData::single(SubPath::new(
        vec![a(start, start, start + kurbo::Vec2::new(40.0, 40.0)), a(end, end + kurbo::Vec2::new(-30.0, -40.0), end)],
        false,
    ));
    let gap = vec![shapes::ellipse(Rect::new(50.0, 50.0, 150.0, 150.0)), curve];
    for (name, paths, max_gap, count) in [("T-junction", t_junction, None, 3), ("Gap Detection", gap, Some(3.0), 2)] {
        let (g, fs) = live_from_paths(paths, max_gap);
        assert_eq!(fs.len(), count, "{name}");
        for &f in &fs {
            let mut got = flood_faces(&g, f);
            got.sort();
            assert_eq!(got, fs, "{name} from {f:?}");
        }
    }
}

/// A closed outline: `curve`, then straight lines through `rest` and back to the curve's start.
fn curve_then_lines(curve: kurbo::CubicBez, rest: &[Point]) -> PathData {
    let a = |p: Point, h_in: Point, h_out: Point| craft_geom::Anchor { p, h_in, h_out, kind: craft_geom::AnchorKind::Corner };
    let mut anchors = vec![a(curve.p0, curve.p0, curve.p1), a(curve.p3, curve.p2, curve.p3)];
    anchors.extend(rest.iter().map(|&p| a(p, p, p)));
    PathData::single(SubPath::new(anchors, true))
}

/// `c` with its two handles moved 0.006 pt along y: its ends stay put and its middle moves 0.0045 pt,
/// as a face outline refit within the planar map's precision can lie off its edge.
fn refit(c: kurbo::CubicBez) -> kurbo::CubicBez {
    let up = kurbo::Vec2::new(0.0, 0.006);
    kurbo::CubicBez::new(c.p0, c.p1 + up, c.p2 + up, c.p3)
}

/// A Live Paint group of `faces` and of `lines`, each line with or without a stroke. Returns the
/// group and the ids of the faces.
fn live_of(faces: Vec<PathData>, lines: Vec<(PathData, bool)>) -> (Node, Vec<NodeId>) {
    let mut d = Document::new(500.0, 500.0);
    let mut kids = vec![empty_sources(&mut d)];
    let mut ids = vec![];
    for pd in faces {
        let id = d.alloc_id();
        let mut face = Node::path(id, pd, Appearance::default());
        face.name = Some(FACE_NAME.into());
        kids.push(Arc::new(face));
        ids.push(id);
    }
    for (pd, stroked) in lines {
        let mut a = Appearance::default();
        if stroked {
            a.set_stroke(Paint::solid(vectorcraft_color::Color::BLACK));
        }
        let mut edge = Node::path(d.alloc_id(), pd, a);
        edge.name = Some(EDGE_NAME.into());
        kids.push(Arc::new(edge));
    }
    let mut g = Node::group(d.alloc_id(), kids);
    g.name = Some(LIVE_PAINT_NAME.into());
    (g, ids)
}

/// Faces whose outlines along an unstroked curved edge lie up to 0.0045 pt off it, as the planar map
/// can leave them when it refits an outline across a T-junction or, with Gap Detection on, builds the
/// faces and the edges from two maps: the flood still crosses the edge. Two faces that a gap parts
/// on the same side of the edge, which only touch, are still not joined.
#[test]
fn live_paint_flood_crosses_curved_edges_that_outlines_lie_slightly_off() {
    use kurbo::ParamCurve;
    let c = kurbo::CubicBez::new(Point::new(0.0, 0.0), Point::new(30.0, 40.0), Point::new(70.0, 40.0), Point::new(100.0, 0.0));
    let edge = |s: kurbo::CubicBez| {
        let a = |p: Point, h_in: Point, h_out: Point| craft_geom::Anchor { p, h_in, h_out, kind: craft_geom::AnchorKind::Corner };
        PathData::single(SubPath::new(vec![a(s.p0, s.p0, s.p1), a(s.p3, s.p2, s.p3)], false))
    };
    // T-junction: a stroked line ends on the curve at t = 0.4 and parts the faces below it (L and R);
    // the curve is two edges, and the face above (U) runs along both with one refit segment.
    let j = c.eval(0.4);
    let (left, right) = (c.subsegment(0.0..0.4), c.subsegment(0.4..1.0));
    let (g, ids) = live_of(
        vec![
            curve_then_lines(left, &[Point::new(j.x, 80.0), Point::new(0.0, 80.0)]),
            curve_then_lines(right, &[Point::new(100.0, 80.0), Point::new(j.x, 80.0)]),
            curve_then_lines(refit(c), &[Point::new(100.0, -50.0), Point::new(0.0, -50.0)]),
        ],
        vec![(edge(left), false), (edge(right), false), (shapes::line(j, Point::new(j.x, 80.0)), true)],
    );
    let [l, r, u] = [ids[0], ids[1], ids[2]];
    assert_eq!(flood_faces(&g, l), vec![l, u, r]);
    let mut from_u = flood_faces(&g, u);
    assert_eq!(from_u.first(), Some(&u));
    from_u.sort();
    assert_eq!(from_u, ids);
    // Gap Detection: a gap line, which is no edge, parts P and Q above the curve at t = 0.5; the curve
    // is one edge, and Q and the face below (B) run along it with refit segments.
    let m = c.eval(0.5);
    let (g, ids) = live_of(
        vec![
            curve_then_lines(c.subsegment(0.0..0.5), &[Point::new(m.x, -50.0), Point::new(0.0, -50.0)]),
            curve_then_lines(refit(c.subsegment(0.5..1.0)), &[Point::new(100.0, -50.0), Point::new(m.x, -50.0)]),
            curve_then_lines(refit(c), &[Point::new(100.0, 80.0), Point::new(0.0, 80.0)]),
        ],
        vec![(edge(c), false)],
    );
    let [p, q, b] = [ids[0], ids[1], ids[2]];
    assert_eq!(flood_faces(&g, p), vec![p, b, q]);
    let mut without_b = g.clone();
    if let Some(kids) = without_b.children_mut()
        && let Some(n) = kids.iter_mut().find(|n| n.id == b)
    {
        Arc::make_mut(n).visible = false;
    }
    assert_eq!(flood_faces(&without_b, p), vec![p]);
}

/// Two large faces whose only shared edge, with no stroke, is 0.005 pt long: the flood crosses it.
#[test]
fn live_paint_flood_crosses_a_shared_edge_shorter_than_the_precision() {
    let pt = Point::new;
    let (a, b) = (pt(50.0, 0.0), pt(50.0, 0.005));
    let (g, ids) = live_of(
        vec![
            PathData::single(SubPath::polyline(&[pt(0.0, -50.0), a, b, pt(0.0, 50.0)], true)),
            PathData::single(SubPath::polyline(&[pt(100.0, -50.0), pt(100.0, 50.0), b, a], true)),
        ],
        vec![(shapes::line(a, b), false)],
    );
    assert_eq!(flood_faces(&g, ids[0]), ids);
}

/// A stroked edge along y = 0 and an edge with no stroke 0.008 pt below it, with a face above the
/// first whose outline ends on it and bows 0.005 pt off it in the middle, nearer the second, and a
/// face below the second: the stroked edge parts the two faces, so the flood does not join them.
#[test]
fn live_paint_flood_stops_where_a_stroked_edge_runs_along_an_unstroked_one() {
    let pt = Point::new;
    let bow = kurbo::CubicBez::new(pt(100.0, 0.0), pt(70.0, 0.02 / 3.0), pt(30.0, 0.02 / 3.0), pt(0.0, 0.0));
    let (g, ids) = live_of(
        vec![
            curve_then_lines(bow, &[pt(0.0, -50.0), pt(100.0, -50.0)]),
            PathData::single(SubPath::polyline(&[pt(0.0, 0.008), pt(0.0, 50.0), pt(100.0, 50.0), pt(100.0, 0.008)], true)),
        ],
        vec![(shapes::line(pt(0.0, 0.0), pt(100.0, 0.0)), true), (shapes::line(pt(0.0, 0.008), pt(100.0, 0.008)), false)],
    );
    assert_eq!(flood_faces(&g, ids[0]), vec![ids[0]]);
    assert_eq!(flood_faces(&g, ids[1]), vec![ids[1]]);
}

/// An edge with no stroke from (10, 0) to (90, 0), and two faces that meet on a line 0.005 pt below
/// it from (0, 0.005) to (100, 0.005) (as a Gap Detection line): neither face runs along the edge, so
/// the flood does not join them.
#[test]
fn live_paint_flood_does_not_cross_an_edge_beside_a_line_two_faces_meet_on() {
    let pt = Point::new;
    let (a, b) = (pt(0.0, 0.005), pt(100.0, 0.005));
    let (g, ids) = live_of(
        vec![
            PathData::single(SubPath::polyline(&[a, b, pt(100.0, -50.0), pt(0.0, -50.0)], true)),
            PathData::single(SubPath::polyline(&[b, a, pt(0.0, 50.0), pt(100.0, 50.0)], true)),
        ],
        vec![(shapes::line(pt(10.0, 0.0), pt(90.0, 0.0)), false)],
    );
    assert_eq!(flood_faces(&g, ids[0]), vec![ids[0]]);
}

/// A stroked edge and an edge with no stroke that leave one point at a slope of 0.01, so they lie
/// within 0.01 pt of each other for their first point or so: the face between them and the face
/// beyond the edge with no stroke share that edge, so the flood joins them.
#[test]
fn live_paint_flood_crosses_an_unstroked_edge_beside_a_stroked_one() {
    let pt = Point::new;
    let (o, a, b) = (pt(0.0, 0.0), pt(100.0, 0.0), pt(100.0, 1.0));
    let (g, ids) = live_of(
        vec![
            PathData::single(SubPath::polyline(&[o, a, b], true)),
            PathData::single(SubPath::polyline(&[o, b, pt(100.0, 50.0), pt(0.0, 50.0)], true)),
        ],
        vec![(shapes::line(o, a), true), (shapes::line(o, b), false), (shapes::line(a, b), true)],
    );
    assert_eq!(flood_faces(&g, ids[0]), ids);
}

/// Two faces on either side of an edge with no stroke whose curve has a cusp at its middle (no
/// direction there): the flood crosses it.
#[test]
fn live_paint_flood_crosses_an_edge_with_a_cusp_at_its_middle() {
    let c = kurbo::CubicBez::new(Point::new(0.0, 0.0), Point::new(100.0, 60.0), Point::new(0.0, 60.0), Point::new(100.0, 0.0));
    let a = |p: Point, h_in: Point, h_out: Point| craft_geom::Anchor { p, h_in, h_out, kind: craft_geom::AnchorKind::Corner };
    let edge = PathData::single(SubPath::new(vec![a(c.p0, c.p0, c.p1), a(c.p3, c.p2, c.p3)], false));
    let (g, ids) = live_of(
        vec![
            curve_then_lines(c, &[Point::new(100.0, -50.0), Point::new(0.0, -50.0)]),
            curve_then_lines(c, &[Point::new(100.0, 100.0), Point::new(0.0, 100.0)]),
        ],
        vec![(edge, false)],
    );
    assert_eq!(flood_faces(&g, ids[0]), ids);
}

/// Two faces parted by a line that is no edge (as a Gap Detection line), which crosses an edge with
/// no stroke: one 0.006 pt long, upright or at a slope of 0.1, and one 1 pt long at a slope of 0.09.
/// The faces only cross the edge and do not run along it, so the flood does not join them.
#[test]
fn live_paint_flood_does_not_cross_an_edge_an_outline_only_crosses() {
    let pt = Point::new;
    let short = pt(0.006, 0.0);
    for (a, b, end) in
        [(pt(0.003, -0.004), pt(0.003, 0.02), short), (pt(-0.037, -0.004), pt(0.043, 0.004), short), (pt(0.1, -0.009), pt(0.3, 0.009), pt(1.0, 0.0))]
    {
        let (g, ids) = live_of(
            vec![
                PathData::single(SubPath::polyline(&[a, b, pt(-50.0, 50.0), pt(-50.0, -50.0)], true)),
                PathData::single(SubPath::polyline(&[b, a, pt(50.0, -50.0), pt(50.0, 50.0)], true)),
            ],
            vec![(shapes::line(pt(0.0, 0.0), end), false)],
        );
        assert_eq!(flood_faces(&g, ids[0]), vec![ids[0]], "{a:?} to {b:?}");
    }
}

#[test]
fn live_paint_connected_edges_follow_the_same_stroke_paint() {
    let mut d = Document::new(500.0, 500.0);
    let (g, [a, ..], [ab, bc, top_a, top_b, top_c, bottom]) = live_strip(&mut d);
    let group = d.node(g).unwrap().clone();
    let black = Paint::solid(vectorcraft_color::Color::BLACK);
    let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
    // Top A and top B join end to end; top C joins them but is red, and the black bottom does not
    // join them.
    assert_eq!(connected_edges(&group, top_a, &black), vec![top_a, top_b]);
    // BC and top C, both red, join at (100, 0).
    assert_eq!(connected_edges(&group, bc, &red), vec![bc, top_c]);
    assert_eq!(connected_edges(&group, bottom, &black), vec![bottom]);
    // The edge started from is taken whatever its paint.
    assert_eq!(connected_edges(&group, ab, &Paint::None), vec![ab]);
    assert!(connected_edges(&group, a, &black).is_empty());
}

/// An edge from (0, 0) through (50, 0) to (100, 0) and a second edge with the same stroke from
/// (50, 0) to (50, 50): the second one ends at an anchor in the middle of the first, not at one of
/// its ends, so the two are not joined end to end. A third edge from (100, 0) is.
#[test]
fn live_paint_connected_edges_join_only_at_path_ends() {
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let black = Paint::solid(vectorcraft_color::Color::BLACK);
    let mut kids = vec![empty_sources(&mut d)];
    let pt = Point::new;
    let paths = [
        PathData::single(SubPath::polyline(&[pt(0.0, 0.0), pt(50.0, 0.0), pt(100.0, 0.0)], false)),
        shapes::line(pt(50.0, 0.0), pt(50.0, 50.0)),
        shapes::line(pt(100.0, 0.0), pt(100.0, 50.0)),
    ];
    let mut ids = vec![];
    for pd in paths {
        let mut a = Appearance::default();
        a.set_stroke(black.clone());
        let id = d.alloc_id();
        let mut edge = Node::path(id, pd, a);
        edge.name = Some(EDGE_NAME.into());
        kids.push(Arc::new(edge));
        ids.push(id);
    }
    let gid = d.alloc_id();
    let mut g = Node::group(gid, kids);
    g.name = Some(LIVE_PAINT_NAME.into());
    d.insert(Some(l), 0, g).unwrap();
    let group = d.node(gid).unwrap().clone();
    assert_eq!(connected_edges(&group, ids[0], &black), vec![ids[0], ids[2]]);
    assert_eq!(connected_edges(&group, ids[1], &black), vec![ids[1]]);
}

/// Three edges end to end along (0, 0) to (150, 0) under one face: a red one, one drawn red with a
/// hidden blue stroke over it, and one drawn blue with a hidden red stroke over it. Edges join by the
/// paint they draw with, not by a hidden stroke's paint, for `connected_edges` and a double-click.
#[test]
fn live_paint_connected_edges_follow_the_stroke_paint_they_draw_with() {
    use vectorcraft_doc::appearance::{AppearanceItem, StrokeLayer};
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
    let blue = Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0));
    let mut kids = vec![empty_sources(&mut d)];
    let fid = d.alloc_id();
    let mut face = Node::path(fid, shapes::rectangle(Rect::new(0.0, 0.0, 150.0, 50.0)), Appearance::default());
    face.name = Some(FACE_NAME.into());
    kids.push(Arc::new(face));
    let pt = Point::new;
    let hidden = |p: &Paint| AppearanceItem::Stroke(StrokeLayer { visible: false, ..StrokeLayer::new(p.clone(), 1.0) });
    let shown = |p: &Paint| AppearanceItem::Stroke(StrokeLayer::new(p.clone(), 1.0));
    let edges = [(0.0, vec![shown(&red)]), (50.0, vec![shown(&red), hidden(&blue)]), (100.0, vec![shown(&blue), hidden(&red)])];
    let mut ids = vec![];
    for (x, items) in edges {
        let id = d.alloc_id();
        let mut edge = Node::path(id, shapes::line(pt(x, 0.0), pt(x + 50.0, 0.0)), Appearance { items, ..Appearance::default() });
        edge.name = Some(EDGE_NAME.into());
        kids.push(Arc::new(edge));
        ids.push(id);
    }
    let gid = d.alloc_id();
    let mut g = Node::group(gid, kids);
    g.name = Some(LIVE_PAINT_NAME.into());
    d.insert(Some(l), 0, g).unwrap();
    let group = d.node(gid).unwrap().clone();
    assert_eq!(connected_edges(&group, ids[0], &red), vec![ids[0], ids[1]]);
    assert_eq!(connected_edges(&group, ids[2], &blue), vec![ids[2]]);
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let set = |ids: &[NodeId]| vec![Action::Exec("select.set".into(), json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() }))];
    let mut t = LivePaintSelectionTool::default();
    let mut dbl = |x: f64| t.pointer(&cx, &ev(PointerKind::DoubleClick, x, 1.0));
    assert_eq!(dbl(75.0), set(&[ids[1], ids[0]]));
    assert_eq!(dbl(125.0), set(&[ids[2]]));
}

#[test]
fn live_paint_selection_double_click_selects_connected_faces_or_edges() {
    let mut d = Document::new(500.0, 500.0);
    let (_, [a, b, c], [_, _, top_a, top_b, ..]) = live_strip(&mut d);
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let set = |ids: &[NodeId]| vec![Action::Exec("select.set".into(), json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() }))];
    let toggle = |ids: &[NodeId]| vec![Action::Exec("select.toggle".into(), json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() }))];
    let shift = Mods { shift: true, ..Default::default() };
    let dbl = |t: &mut LivePaintSelectionTool, x: f64, y: f64, m: Mods| t.pointer(&cx, &ev(PointerKind::DoubleClick, x, y).with_mods(m));
    let mut t = LivePaintSelectionTool::default();
    // A face: the faces not parted from it by a stroked edge.
    assert_eq!(dbl(&mut t, 25.0, 25.0, Mods::default()), set(&[a, b]));
    assert_eq!(dbl(&mut t, 125.0, 25.0, Mods::default()), set(&[c]));
    // An edge: the edges joined to it end to end with its stroke paint.
    assert_eq!(dbl(&mut t, 25.0, 1.0, Mods::default()), set(&[top_a, top_b]));
    // With Shift held, the parts reached leave the selection or join it.
    assert_eq!(dbl(&mut t, 75.0, 25.0, shift), toggle(&[b, a]));
    assert_eq!(dbl(&mut t, 75.0, 1.0, shift), toggle(&[top_b, top_a]));
    // Away from the group, a double-click adds nothing to what its clicks did.
    assert!(dbl(&mut t, 300.0, 300.0, Mods::default()).is_empty());
    // Select Fills off: the double-click picks the edge nearest the pointer as a click does.
    t.set_option("selectFills", &json!(false));
    assert_eq!(dbl(&mut t, 25.0, 1.0, Mods::default()), set(&[top_a, top_b]));
    assert!(dbl(&mut t, 25.0, 25.0, Mods::default()).is_empty());
    // Select Strokes off: a double-click picks the face.
    t.set_option("selectFills", &json!(true));
    t.set_option("selectStrokes", &json!(false));
    assert_eq!(dbl(&mut t, 25.0, 1.0, Mods::default()), set(&[a, b]));
    // Both off: nothing.
    t.set_option("selectFills", &json!(false));
    assert!(dbl(&mut t, 25.0, 25.0, Mods::default()).is_empty());
    assert!(dbl(&mut t, 25.0, 1.0, Mods::default()).is_empty());
}

/// A triple-click on a face selects every face of its group with that face's fill, joined to it or
/// not; on an edge, every edge of its group that draws with that edge's stroke paint. Shift
/// toggles them. Hidden parts, other groups and parts with another paint are left out.
#[test]
fn live_paint_selection_triple_click_selects_every_part_of_the_same_paint() {
    let mut d = Document::new(500.0, 500.0);
    let (_, [a, b, c], [ab, bc, top_a, top_b, top_c, bottom]) = live_strip(&mut d);
    let (other, [_, other_top, ..]) = live_square(&mut d, Rect::new(200.0, 0.0, 300.0, 100.0));
    let other_face = faces(d.node(other).unwrap())[0].id;
    let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
    let blue = Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0));
    // A and C are red and B is blue; the other group's face is red and its top edge black, too.
    for (id, fill) in [(a, &red), (b, &blue), (c, &red), (other_face, &red)] {
        d.node_mut(id).unwrap().appearance.set_fill(fill.clone());
    }
    d.node_mut(other_top).unwrap().appearance.set_stroke(Paint::solid(vectorcraft_color::Color::BLACK));
    let s = Selection::default();
    let p = paint();
    let set = |ids: &[NodeId]| vec![Action::Exec("select.set".into(), json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() }))];
    let toggle = |ids: &[NodeId]| vec![Action::Exec("select.toggle".into(), json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() }))];
    let shift = Mods { shift: true, ..Default::default() };
    let tri = |d: &Document, t: &mut LivePaintSelectionTool, x: f64, y: f64, m: Mods| {
        let cx = cx(d, &s, &p);
        t.pointer(&cx, &ev(PointerKind::TripleClick, x, y).with_mods(m))
    };
    let mut t = LivePaintSelectionTool::default();
    // A face: every face of its group with its fill, even across the stroked edge BC; the clicked face first.
    assert_eq!(tri(&d, &mut t, 125.0, 25.0, Mods::default()), set(&[c, a]));
    assert_eq!(tri(&d, &mut t, 75.0, 25.0, Mods::default()), set(&[b]));
    // An edge: every edge of its group that draws with its stroke paint, joined to it or not.
    assert_eq!(tri(&d, &mut t, 25.0, 1.0, Mods::default()), set(&[top_a, top_b, bottom]));
    assert_eq!(tri(&d, &mut t, 125.0, 1.0, Mods::default()), set(&[top_c, bc]));
    assert_eq!(tri(&d, &mut t, 50.0, 25.0, Mods::default()), set(&[ab]));
    // With Shift held, the parts leave the selection or join it.
    assert_eq!(tri(&d, &mut t, 25.0, 25.0, shift), toggle(&[a, c]));
    assert_eq!(tri(&d, &mut t, 125.0, 1.0, shift), toggle(&[top_c, bc]));
    // Away from the group, a triple-click adds nothing to what its clicks did.
    assert!(tri(&d, &mut t, 400.0, 400.0, Mods::default()).is_empty());
    // A hidden face of the same fill is left out.
    d.node_mut(c).unwrap().visible = false;
    assert_eq!(tri(&d, &mut t, 25.0, 25.0, Mods::default()), set(&[a]));
    // On the other group, a triple-click selects that group's parts alone.
    assert_eq!(tri(&d, &mut t, 250.0, 50.0, Mods::default()), set(&[other_face]));
    assert_eq!(tri(&d, &mut t, 250.0, 1.0, Mods::default()), set(&[other_top]));
    // Where a gradient lies on each face is not compared, and its aspect is.
    let glow = |b: Rect, aspect: f64| {
        let mut g = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default());
        g.pin(b);
        g.geom.as_mut().unwrap().aspect = aspect;
        g
    };
    for (id, x, aspect) in [(a, 0.0, 0.5), (b, 50.0, 0.5), (c, 100.0, 0.25)] {
        let n = d.node_mut(id).unwrap();
        n.visible = true;
        n.appearance.set_fill(Paint::Gradient(Box::new(glow(Rect::new(x, 0.0, x + 50.0, 50.0), aspect))));
    }
    assert_eq!(tri(&d, &mut t, 25.0, 25.0, Mods::default()), set(&[a, b]));
    assert_eq!(tri(&d, &mut t, 125.0, 25.0, Mods::default()), set(&[c]));
    // A gradient turned with its face runs in another direction, so it is another paint.
    let mut turned = glow(Rect::new(50.0, 0.0, 100.0, 50.0), 0.5);
    turned.transform(craft_geom::Affine::rotate(std::f64::consts::FRAC_PI_2));
    d.node_mut(b).unwrap().appearance.set_fill(Paint::Gradient(Box::new(turned)));
    assert_eq!(tri(&d, &mut t, 25.0, 25.0, Mods::default()), set(&[a]));
    // Focal points at the same place in ellipses of different sizes match, at another place not.
    let focal = |x: f64, size: f64, at: f64| {
        let mut g = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default());
        g.gradient.kind = vectorcraft_color::GradientKind::Radial;
        g.pin(Rect::new(x, 0.0, x + size, size));
        let geom = g.geom.as_mut().unwrap();
        geom.focal = Some(geom.start.lerp(geom.end, at));
        Paint::Gradient(Box::new(g))
    };
    assert!(same_lp_paint(&focal(0.0, 50.0, 0.5), &focal(1e6, 5.0, 0.5)));
    assert!(!same_lp_paint(&focal(0.0, 50.0, 0.5), &focal(1e6, 5.0, 0.25)));
    // A radial's negative aspect from a file draws as its size.
    let oval = |aspect: f64, across: f64| {
        let mut g = glow(Rect::new(0.0, 0.0, 50.0, 50.0), aspect);
        g.gradient.kind = vectorcraft_color::GradientKind::Radial;
        let geom = g.geom.as_mut().unwrap();
        (geom.start, geom.end) = (Point::new(25.0, 25.0), Point::new(50.0, 25.0));
        geom.focal = Some(Point::new(30.0, 25.0 + across));
        g
    };
    let paint = |g: vectorcraft_color::GradientPaint| Paint::Gradient(Box::new(g));
    assert!(same_lp_paint(&paint(oval(0.5, 5.0)), &paint(oval(-0.5, 5.0))));
    assert!(!same_lp_paint(&paint(oval(0.5, 5.0)), &paint(oval(-0.5, -5.0))));
    // One without a vector is compared by the aspect and focal point it takes to each box.
    let fitted = |aspect: f64| {
        let g = oval(aspect, 5.0);
        paint(vectorcraft_color::GradientPaint { geom: None, shape: g.own_shape(), ..g })
    };
    assert!(same_lp_paint(&fitted(0.5), &paint(oval(0.5, 5.0))));
    assert!(!same_lp_paint(&fitted(0.5), &fitted(0.25)));
    // A focal point outside the ellipse is drawn just inside it.
    let focus = |x: f64| {
        let shape = vectorcraft_color::GradientGeom { start: Point::ORIGIN, end: Point::new(1.0, 0.0), aspect: 1.0, focal: Some(Point::new(x, 0.0)) };
        paint(vectorcraft_color::GradientPaint { geom: None, shape: Some(shape), ..oval(1.0, 0.0) })
    };
    assert!(same_lp_paint(&focus(2.0), &focus(0.99)));
    assert!(!same_lp_paint(&focus(2.0), &focus(0.5)));
    let conic = |aspect| {
        let mut g = glow(Rect::new(0.0, 0.0, 50.0, 50.0), aspect);
        g.gradient.kind = vectorcraft_color::GradientKind::Conic;
        Paint::Gradient(Box::new(g))
    };
    assert!(!same_lp_paint(&conic(0.0), &conic(-0.0)));
    let ramp = glow(Rect::new(0.0, 0.0, 50.0, 50.0), 0.5);
    let mut collapsed = ramp.clone();
    let geom = collapsed.geom.as_mut().unwrap();
    collapsed.angle = geom.angle_deg();
    geom.end = geom.start;
    assert!(!same_lp_paint(&Paint::Gradient(Box::new(collapsed)), &Paint::Gradient(Box::new(ramp))));
    // Where a pattern lies is not compared either.
    for (id, x) in [(a, 0.0), (b, 50.0)] {
        let xf = craft_geom::Affine::translate((x, 0.0));
        d.node_mut(id).unwrap().appearance.set_fill(Paint::Pattern { pattern: "Dots".into(), xf });
    }
    assert_eq!(tri(&d, &mut t, 25.0, 25.0, Mods::default()), set(&[a, b]));
    // Select Fills off: the triple-click picks the edge nearest the pointer; both off: nothing.
    t.set_option("selectFills", &json!(false));
    assert_eq!(tri(&d, &mut t, 25.0, 1.0, Mods::default()), set(&[top_a, top_b, bottom]));
    t.set_option("selectStrokes", &json!(false));
    assert!(tri(&d, &mut t, 25.0, 25.0, Mods::default()).is_empty());
    assert!(tri(&d, &mut t, 25.0, 1.0, Mods::default()).is_empty());
}

/// The whole event series of a triple-click (three presses and releases, the double-click after
/// the second release and the triple-click after the third), applied to a selection: without
/// Shift the selection ends as the parts with the clicked part's paint, and with Shift as the
/// selection from before the clicks with those parts toggled, whatever the double-click reached.
#[test]
fn live_paint_selection_triple_click_series_ends_with_the_same_paint_parts() {
    let mut d = Document::new(500.0, 500.0);
    let (_, [a, b, c], [_, bc, top_a, top_b, top_c, bottom]) = live_strip(&mut d);
    let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
    let blue = Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0));
    // A and C are red and B is blue; a double-click on A also reaches B across the unstroked edge AB.
    for (id, fill) in [(a, &red), (b, &blue), (c, &red)] {
        d.node_mut(id).unwrap().appearance.set_fill(fill.clone());
    }
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let apply = |sel: &mut Vec<u64>, acts: Vec<Action>| {
        for act in acts {
            let Action::Exec(cmd, args) = act else { panic!("{act:?}") };
            let ids: Vec<u64> = match (args.get("ids"), args.get("id")) {
                (Some(v), _) => v.as_array().unwrap().iter().map(|i| i.as_u64().unwrap()).collect(),
                (None, Some(i)) => vec![i.as_u64().unwrap()],
                (None, None) => vec![],
            };
            match cmd.as_str() {
                "select.set" => *sel = ids,
                "select.none" => sel.clear(),
                "select.toggle" => {
                    for i in ids {
                        match sel.iter().position(|x| *x == i) {
                            Some(k) => {
                                sel.remove(k);
                            }
                            None => sel.push(i),
                        }
                    }
                }
                other => panic!("{other}"),
            }
        }
    };
    // The first click at `first`, every later event at (`x`, `y`).
    let series = |t: &mut LivePaintSelectionTool, sel: &mut Vec<u64>, first: (f64, f64), x: f64, y: f64, m: Mods| {
        for kind in [PointerKind::Down, PointerKind::Up] {
            apply(sel, t.pointer(&cx, &ev(kind, first.0, first.1).with_mods(m)));
        }
        for kind in [PointerKind::Down, PointerKind::Up, PointerKind::DoubleClick, PointerKind::Down, PointerKind::Up, PointerKind::TripleClick] {
            apply(sel, t.pointer(&cx, &ev(kind, x, y).with_mods(m)));
        }
    };
    let sorted = |ids: &[NodeId]| {
        let mut v: Vec<u64> = ids.iter().map(|i| i.0).collect();
        v.sort_unstable();
        v
    };
    let shift = Mods { shift: true, ..Default::default() };
    let mut t = LivePaintSelectionTool::default();
    for (start, first, x, y, m, want) in [
        (vec![], (25.0, 25.0), 25.0, 25.0, Mods::default(), sorted(&[a, c])),
        (vec![top_c.0], (25.0, 25.0), 25.0, 25.0, Mods::default(), sorted(&[a, c])),
        (vec![], (25.0, 25.0), 25.0, 25.0, shift, sorted(&[a, c])),
        (vec![top_c.0, c.0], (25.0, 25.0), 25.0, 25.0, shift, sorted(&[a, top_c])),
        (vec![], (25.0, 1.0), 25.0, 1.0, shift, sorted(&[top_a, top_b, bottom])),
        (vec![bc.0], (125.0, 1.0), 125.0, 1.0, Mods::default(), sorted(&[top_c, bc])),
        // The first click on A and the rest on B are beyond the shared edge's reach.
        (vec![], (45.0, 25.0), 55.0, 25.0, shift, sorted(&[b])),
        (vec![c.0], (45.0, 25.0), 55.0, 25.0, shift, sorted(&[b, c])),
    ] {
        let mut sel = start.clone();
        series(&mut t, &mut sel, first, x, y, m);
        sel.sort_unstable();
        assert_eq!(sel, want, "from {start:?} at {first:?} then ({x}, {y}) with {m:?}");
    }
    // Shift first held at the third click: the two clicks and the double-click select A and B, and
    // the parts with A's fill are toggled from that selection.
    let mut sel = vec![top_c.0];
    for (kind, m) in [
        (PointerKind::Down, Mods::default()),
        (PointerKind::Up, Mods::default()),
        (PointerKind::Down, Mods::default()),
        (PointerKind::Up, Mods::default()),
        (PointerKind::DoubleClick, Mods::default()),
        (PointerKind::Down, shift),
        (PointerKind::Up, shift),
        (PointerKind::TripleClick, shift),
    ] {
        apply(&mut sel, t.pointer(&cx, &ev(kind, 25.0, 25.0).with_mods(m)));
    }
    sel.sort_unstable();
    assert_eq!(sel, sorted(&[b, c]));
    // A Shift-click on C, then a click on A without Shift, which selects A alone, and Shift held
    // from the double-click on: the parts with A's fill are toggled from that selection.
    let mut sel = vec![];
    for (kind, x, m) in [
        (PointerKind::Down, 125.0, shift),
        (PointerKind::Up, 125.0, shift),
        (PointerKind::Down, 25.0, Mods::default()),
        (PointerKind::Up, 25.0, Mods::default()),
        (PointerKind::DoubleClick, 25.0, shift),
        (PointerKind::Down, 25.0, shift),
        (PointerKind::Up, 25.0, shift),
        (PointerKind::TripleClick, 25.0, shift),
    ] {
        apply(&mut sel, t.pointer(&cx, &ev(kind, x, 25.0).with_mods(m)));
    }
    assert_eq!(sel, vec![c.0]);
}

/// A Shift-triple-click on a face whose double-click already reaches a joined face of the same
/// fill selects every face with that fill: the joined face the double-click toggled on is not
/// toggled off again.
#[test]
fn live_paint_selection_shift_triple_click_keeps_joined_faces_of_the_same_fill() {
    let mut d = Document::new(500.0, 500.0);
    let (_, [a, b, c], _) = live_strip(&mut d);
    let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
    // A and B are joined across the unstroked edge AB; C is parted from them by the stroked edge BC.
    for id in [a, b, c] {
        d.node_mut(id).unwrap().appearance.set_fill(red.clone());
    }
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let shift = Mods { shift: true, ..Default::default() };
    let mut t = LivePaintSelectionTool::default();
    let mut sel: Vec<u64> = vec![];
    for kind in [
        PointerKind::Down,
        PointerKind::Up,
        PointerKind::Down,
        PointerKind::Up,
        PointerKind::DoubleClick,
        PointerKind::Down,
        PointerKind::Up,
        PointerKind::TripleClick,
    ] {
        for act in t.pointer(&cx, &ev(kind, 25.0, 25.0).with_mods(shift)) {
            let Action::Exec(cmd, args) = act else { panic!("{act:?}") };
            assert_eq!(cmd, "select.toggle");
            let ids: Vec<u64> = match (args.get("ids"), args.get("id")) {
                (Some(v), _) => v.as_array().unwrap().iter().map(|i| i.as_u64().unwrap()).collect(),
                (None, Some(i)) => vec![i.as_u64().unwrap()],
                (None, None) => vec![],
            };
            for i in ids {
                match sel.iter().position(|x| *x == i) {
                    Some(k) => {
                        sel.remove(k);
                    }
                    None => sel.push(i),
                }
            }
        }
    }
    sel.sort_unstable();
    let mut want = vec![a.0, b.0, c.0];
    want.sort_unstable();
    assert_eq!(sel, want);
}

#[test]
fn live_paint_selection_double_click_skips_locked_groups_and_art_outside_isolation() {
    let mut d = Document::new(500.0, 500.0);
    let (g, _, _) = live_strip(&mut d);
    let (other, _) = live_square(&mut d, Rect::new(200.0, 0.0, 300.0, 100.0));
    let s = Selection::default();
    let p = paint();
    let dbl = |d: &Document, iso: Option<NodeId>, x: f64| {
        let cx = ToolContext { isolation: iso, ..cx(d, &s, &p) };
        LivePaintSelectionTool::default().pointer(&cx, &ev(PointerKind::DoubleClick, x, 25.0))
    };
    assert!(!dbl(&d, None, 25.0).is_empty());
    assert!(dbl(&d, Some(other), 25.0).is_empty(), "outside the isolated art");
    d.node_mut(g).unwrap().locked = true;
    assert!(dbl(&d, None, 25.0).is_empty(), "a locked group");
    assert!(!dbl(&d, None, 250.0).is_empty());
}

/// The Live Paint Selection pointer shows what a click at the point selects, from the point and
/// the modifier keys alone (no move first): a face, an edge, or nothing. Groups the tool does not
/// take (locked, hidden, outside isolation) show nothing to select. A press keeps its look until
/// the release.
#[test]
fn live_paint_selection_cursor_shows_what_a_click_selects() {
    let mut d = Document::new(500.0, 500.0);
    let (g, _) = live_square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0));
    let (other, _) = live_square(&mut d, Rect::new(200.0, 0.0, 300.0, 100.0));
    let s = Selection::default();
    let p = paint();
    let plain = Mods::default();
    let (face, edge, out) = (Cursor::LivePaintSelectFace, Cursor::LivePaintSelectEdge, Cursor::LivePaintSelectOutside);
    let at = |t: &LivePaintSelectionTool, cx: &ToolContext, x: f64, m: Mods| t.cursor(cx, Point::new(x, 50.0), m);
    let mut t = LivePaintSelectionTool::default();
    {
        let cx = cx(&d, &s, &p);
        // Both options on: an edge within reach on either side of the boundary, a face at the
        // center, and nothing away from the group.
        assert_eq!(
            [at(&t, &cx, 50.0, plain), at(&t, &cx, 98.5, plain), at(&t, &cx, 102.0, plain), at(&t, &cx, 150.0, plain)],
            [face, edge, edge, out]
        );
        // The cursor agrees with what a click there selects.
        let face_id = faces(d.node(g).unwrap())[0].id;
        assert_eq!(lp_click(&mut t, &cx, ev(PointerKind::Down, 50.0, 50.0)), vec![Action::Exec("select.set".into(), json!({ "ids": [face_id.0] }))]);
        // Select Fills off: a side on either side of the boundary, never a face.
        t.set_option("selectFills", &json!(false));
        assert_eq!(
            [at(&t, &cx, 98.5, plain), at(&t, &cx, 102.0, plain), at(&t, &cx, 50.0, plain), at(&t, &cx, 150.0, plain)],
            [edge, edge, out, out]
        );
        assert_eq!(lp_click(&mut t, &cx, ev(PointerKind::Down, 50.0, 50.0)), vec![Action::Exec("select.none".into(), json!({}))]);
        // Select Strokes off: a face just inside the boundary, nothing outside.
        t.set_option("selectFills", &json!(true));
        t.set_option("selectStrokes", &json!(false));
        assert_eq!([at(&t, &cx, 98.5, plain), at(&t, &cx, 102.0, plain)], [face, out]);
        // Both off: nothing.
        t.set_option("selectFills", &json!(false));
        assert_eq!([at(&t, &cx, 50.0, plain), at(&t, &cx, 98.5, plain)], [out, out]);
    }
    let mut t = LivePaintSelectionTool::default();
    // A locked group shows nothing to select; the other group still does.
    d.node_mut(g).unwrap().locked = true;
    {
        let cx = cx(&d, &s, &p);
        assert_eq!([at(&t, &cx, 50.0, plain), at(&t, &cx, 98.5, plain), at(&t, &cx, 250.0, plain)], [out, out, face]);
    }
    d.node_mut(g).unwrap().locked = false;
    // In isolation mode, a group outside the isolated art shows nothing to select.
    {
        let cx = ToolContext { isolation: Some(other), ..cx(&d, &s, &p) };
        assert_eq!([at(&t, &cx, 50.0, plain), at(&t, &cx, 250.0, plain)], [out, face]);
    }
    // A hidden group shows nothing to select.
    d.node_mut(g).unwrap().visible = false;
    {
        let cx = cx(&d, &s, &p);
        assert_eq!([at(&t, &cx, 50.0, plain), at(&t, &cx, 98.5, plain)], [out, out]);
    }
    d.node_mut(g).unwrap().visible = true;
    // A press keeps its look while the drag goes elsewhere, and the release lets it follow again.
    let cx = cx(&d, &s, &p);
    t.pointer(&cx, &ev(PointerKind::Down, 50.0, 50.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 150.0, 50.0));
    assert_eq!(at(&t, &cx, 150.0, plain), face);
    t.pointer(&cx, &ev(PointerKind::Up, 150.0, 50.0));
    assert_eq!(at(&t, &cx, 150.0, plain), out);
    t.pointer(&cx, &ev(PointerKind::Down, 150.0, 50.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 50.0, 50.0));
    assert_eq!(at(&t, &cx, 50.0, plain), out);
    t.key(&cx, ToolKey::Escape, plain);
    assert_eq!(at(&t, &cx, 50.0, plain), face, "Escape ends the press");
    for c in [face, edge, out] {
        assert_eq!(c.precise(), Cursor::Crosshair, "{c:?}");
    }
}

/// Presses at `from` with `m`, drags to `to` and releases there; returns what the release does
/// (the press and the drag do nothing).
fn lp_drag(t: &mut LivePaintSelectionTool, cx: &ToolContext, from: (f64, f64), to: (f64, f64), m: Mods) -> Vec<Action> {
    assert!(t.pointer(cx, &ev(PointerKind::Down, from.0, from.1).with_mods(m)).is_empty());
    assert!(t.pointer(cx, &ev(PointerKind::Drag, to.0, to.1).with_mods(m)).is_empty());
    t.pointer(cx, &ev(PointerKind::Up, to.0, to.1).with_mods(m))
}

#[test]
fn live_paint_selection_marquee_selects_the_faces_and_edges_it_touches() {
    let mut d = Document::new(500.0, 500.0);
    let (_, [left, top, right, bottom]) = live_square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0));
    let face = faces(d.node(d.layers[0].children().unwrap()[0].id).unwrap())[0].id;
    live_square(&mut d, Rect::new(200.0, 0.0, 300.0, 100.0));
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let set = |ids: &[NodeId]| vec![Action::Exec("select.set".into(), json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() }))];
    let mut t = LivePaintSelectionTool::default();
    // While the drag is on, the tool is busy and draws the marquee.
    t.pointer(&cx, &ev(PointerKind::Down, -10.0, -10.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 50.0, 50.0));
    assert!(t.busy());
    assert_eq!(t.overlays(&cx), vec![Overlay::Marquee(Rect::new(-10.0, -10.0, 50.0, 50.0))]);
    // Partly inside the marquee: the face and its left and top sides, not the other group.
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 50.0, 50.0)), set(&[face, left, top]));
    assert!(!t.busy());
    // A marquee inside the face takes the face.
    assert_eq!(lp_drag(&mut t, &cx, (20.0, 20.0), (40.0, 40.0), Mods::default()), set(&[face]));
    // Across the right side, which ends outside the marquee, and the bottom-right corner.
    assert_eq!(lp_drag(&mut t, &cx, (90.0, 40.0), (110.0, 150.0), Mods::default()), set(&[face, right, bottom]));
    // A marquee that touches nothing selects nothing.
    assert_eq!(lp_drag(&mut t, &cx, (120.0, 120.0), (180.0, 180.0), Mods::default()), vec![Action::Exec("select.none".into(), json!({}))]);
    // A drag shorter than 3 pixels is a click: the release selects the face under the press.
    assert_eq!(lp_drag(&mut t, &cx, (50.0, 50.0), (52.0, 51.0), Mods::default()), set(&[face]));
    // Select Fills off takes no faces, and Select Strokes off no edges.
    t.set_option("selectFills", &json!(false));
    assert_eq!(lp_drag(&mut t, &cx, (-10.0, -10.0), (50.0, 50.0), Mods::default()), set(&[left, top]));
    t.set_option("selectFills", &json!(true));
    t.set_option("selectStrokes", &json!(false));
    assert_eq!(lp_drag(&mut t, &cx, (-10.0, -10.0), (50.0, 50.0), Mods::default()), set(&[face]));
}

#[test]
fn live_paint_selection_shift_marquee_adds_and_removes() {
    let mut d = Document::new(500.0, 500.0);
    let (_, [left, top, right, _]) = live_square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0));
    let face = faces(d.node(d.layers[0].children().unwrap()[0].id).unwrap())[0].id;
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let toggle = |ids: &[NodeId]| vec![Action::Exec("select.toggle".into(), json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() }))];
    let shift = Mods { shift: true, ..Default::default() };
    let mut t = LivePaintSelectionTool::default();
    // Each face and edge the marquee touches leaves the selection or joins it.
    assert_eq!(lp_drag(&mut t, &cx, (-10.0, -10.0), (50.0, 50.0), shift), toggle(&[face, left, top]));
    // From a press on the face, the face is toggled once, with the rest of what the marquee touches.
    assert_eq!(lp_drag(&mut t, &cx, (50.0, 50.0), (60.0, -10.0), shift), toggle(&[face, top]));
    // From a press by the right side (which a Shift-click there toggles), a marquee that touches
    // nothing changes nothing.
    assert_eq!(lp_drag(&mut t, &cx, (102.0, 50.0), (102.0, 50.0), shift), vec![Action::Exec("select.toggle".into(), json!({ "id": right.0 }))]);
    assert!(lp_drag(&mut t, &cx, (102.0, 50.0), (150.0, 60.0), shift).is_empty());
}

#[test]
fn live_paint_selection_escape_cancels_the_marquee() {
    let mut d = Document::new(500.0, 500.0);
    live_square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0));
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    // Pressed outside the group and on its face, with and without Shift, and then dragged or not.
    for (m, from, to) in [
        (Mods::default(), (-10.0, -10.0), (50.0, 50.0)),
        (Mods { shift: true, ..Default::default() }, (-10.0, -10.0), (50.0, 50.0)),
        (Mods::default(), (50.0, 50.0), (80.0, 80.0)),
        (Mods { shift: true, ..Default::default() }, (50.0, 50.0), (80.0, 80.0)),
        (Mods::default(), (50.0, 50.0), (50.0, 50.0)),
    ] {
        let mut t = LivePaintSelectionTool::default();
        assert!(t.pointer(&cx, &ev(PointerKind::Down, from.0, from.1).with_mods(m)).is_empty());
        assert!(t.pointer(&cx, &ev(PointerKind::Drag, to.0, to.1).with_mods(m)).is_empty());
        assert!(t.key(&cx, ToolKey::Escape, Mods::default()).is_empty());
        assert!(!t.busy());
        assert!(t.overlays(&cx).is_empty(), "no marquee after Escape");
        // The rest of the drag and the release select nothing.
        t.pointer(&cx, &ev(PointerKind::Drag, 60.0, 60.0).with_mods(m));
        assert!(t.overlays(&cx).is_empty());
        assert!(t.pointer(&cx, &ev(PointerKind::Up, 60.0, 60.0).with_mods(m)).is_empty(), "{m:?} {from:?}");
    }
}

#[test]
fn live_paint_selection_skips_locked_groups_and_art_outside_isolation() {
    let mut d = Document::new(500.0, 500.0);
    let (back, [_, _, back_right, back_bottom]) = live_square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0));
    let (front, _) = live_square(&mut d, Rect::new(50.0, 0.0, 150.0, 100.0));
    let face = |d: &Document, g: NodeId| faces(d.node(g).unwrap())[0].id;
    let back_face = face(&d, back);
    d.node_mut(front).unwrap().locked = true;
    let s = Selection::default();
    let p = paint();
    let set = |ids: &[NodeId]| vec![Action::Exec("select.set".into(), json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() }))];
    let none = vec![Action::Exec("select.none".into(), json!({}))];
    let part = |ov: &[Overlay]| match ov {
        [] => None,
        [Overlay::Path { path, .. }] => Some(path.bounding_box()),
        _ => panic!("{ov:?}"),
    };
    let mut t = LivePaintSelectionTool::default();
    {
        let cx = cx(&d, &s, &p);
        // Where the faces overlap, the back group's face under the locked one is highlighted and picked.
        t.pointer(&cx, &ev(PointerKind::Move, 75.0, 50.0));
        assert_eq!(part(&t.overlays(&cx)), Some(Rect::new(0.0, 0.0, 100.0, 100.0)));
        assert_eq!(lp_click(&mut t, &cx, ev(PointerKind::Down, 75.0, 50.0)), set(&[back_face]));
        // Over the locked group alone, nothing is highlighted or picked.
        t.pointer(&cx, &ev(PointerKind::Move, 125.0, 50.0));
        assert_eq!(part(&t.overlays(&cx)), None);
        assert_eq!(lp_click(&mut t, &cx, ev(PointerKind::Down, 125.0, 50.0)), none);
        // A marquee across both groups takes only the back group's face and edges.
        assert_eq!(lp_drag(&mut t, &cx, (90.0, 90.0), (140.0, 110.0), Mods::default()), set(&[back_face, back_right, back_bottom]));
    }
    // With the back group isolated, the front group is not picked either.
    d.node_mut(front).unwrap().locked = false;
    {
        let cx = ToolContext { isolation: Some(back), ..cx(&d, &s, &p) };
        t.pointer(&cx, &ev(PointerKind::Move, 125.0, 50.0));
        assert_eq!(part(&t.overlays(&cx)), None);
        assert_eq!(lp_click(&mut t, &cx, ev(PointerKind::Down, 125.0, 50.0)), none);
        assert_eq!(lp_drag(&mut t, &cx, (90.0, 90.0), (140.0, 110.0), Mods::default()), set(&[back_face, back_right, back_bottom]));
    }
    // On a locked layer, no group is picked.
    let layer = d.layers[0].id;
    d.node_mut(layer).unwrap().locked = true;
    let cx = cx(&d, &s, &p);
    assert_eq!(lp_click(&mut t, &cx, ev(PointerKind::Down, 75.0, 50.0)), none);
    assert_eq!(lp_drag(&mut t, &cx, (-10.0, -10.0), (200.0, 200.0), Mods::default()), none);
}

/// The Live Paint Bucket takes no locked group: it highlights and paints the editable group behind one,
/// and nothing over a locked group alone or on a locked layer.
#[test]
fn live_paint_bucket_skips_locked_groups() {
    let mut d = Document::new(500.0, 500.0);
    let (back, _) = live_square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0));
    let (front, _) = live_square(&mut d, Rect::new(50.0, 0.0, 150.0, 100.0));
    d.node_mut(front).unwrap().locked = true;
    let s = Selection::default();
    let p = paint();
    let shift = Mods { shift: true, ..Default::default() };
    let begin = || Action::Begin("Live Paint Bucket".into());
    let highlight = |ov: &[Overlay]| match ov {
        [] => None,
        [Overlay::Path { path, .. }] => Some(path.bounding_box()),
        _ => panic!("{ov:?}"),
    };
    let bucket = || {
        let mut t = LivePaintBucketTool::default();
        t.set_option("cursorSwatchPreview", &json!(false));
        t
    };
    {
        let cx = cx(&d, &s, &p);
        let mut t = bucket();
        t.pointer(&cx, &ev(PointerKind::Move, 75.0, 50.0));
        assert_eq!(highlight(&t.overlays(&cx)), Some(Rect::new(0.0, 0.0, 100.0, 100.0)));
        let fill = Action::Preview("livePaint.fill".into(), json!({ "group": back.0, "point": [75.0, 50.0] }));
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Down, 75.0, 50.0)), vec![begin(), fill]);
        // The front group's left side is nearer, 1 pt away, and the back group's right side is out of reach.
        assert_eq!(bucket().pointer(&cx, &ev(PointerKind::Down, 51.0, 50.0).with_mods(shift)), vec![]);
        // Over the locked group alone.
        let mut t = bucket();
        t.pointer(&cx, &ev(PointerKind::Move, 125.0, 50.0));
        assert_eq!(highlight(&t.overlays(&cx)), None);
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Down, 125.0, 50.0)), vec![]);
        for kind in [PointerKind::DoubleClick, PointerKind::TripleClick] {
            assert_eq!(bucket().pointer(&cx, &ev(kind, 125.0, 50.0)), vec![], "{kind:?}");
        }
    }
    let layer = d.layers[0].id;
    d.node_mut(layer).unwrap().locked = true;
    let cx = cx(&d, &s, &p);
    assert_eq!(bucket().pointer(&cx, &ev(PointerKind::Down, 25.0, 50.0)), vec![]);
}

#[test]
fn live_paint_edges_outside_the_faces_come_from_the_nearest_visible_group() {
    let mut d = Document::new(500.0, 500.0);
    let (back, [_, _, back_right, _]) = live_square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0));
    let (front, [front_left, ..]) = live_square(&mut d, Rect::new(104.0, 0.0, 204.0, 100.0));
    let s = Selection::default();
    let p = paint();
    let shift = Mods { shift: true, ..Default::default() };
    // 1.5 pt from the back group's right side and 2.5 pt from the front group's left side.
    let (x, y) = (101.5, 50.0);
    let edge_x = |ov: &[Overlay]| match ov {
        [] => None,
        [Overlay::Path { path, .. }] => Some(path.bounding_box().x0),
        _ => panic!("{ov:?}"),
    };
    // Live Paint Selection and Live Paint Bucket (Shift) highlight and pick the same edge.
    let check = |d: &Document, want: Option<(NodeId, NodeId, f64)>| {
        let cx = cx(d, &s, &p);
        let mut sel = LivePaintSelectionTool::default();
        sel.pointer(&cx, &ev(PointerKind::Move, x, y));
        assert_eq!(edge_x(&sel.overlays(&cx)), want.map(|w| w.2));
        let picked = match want {
            Some((_, e, _)) => Action::Exec("select.set".into(), json!({ "ids": [e.0] })),
            None => Action::Exec("select.none".into(), json!({})),
        };
        assert_eq!(lp_click(&mut sel, &cx, ev(PointerKind::Down, x, y)), vec![picked]);
        let mut bucket = LivePaintBucketTool::default();
        bucket.set_option("cursorSwatchPreview", &json!(false));
        bucket.pointer(&cx, &ev(PointerKind::Move, x, y).with_mods(shift));
        assert_eq!(edge_x(&bucket.overlays(&cx)), want.map(|w| w.2));
        let stroked = want.map(|(g, ..)| {
            vec![
                Action::Begin("Live Paint Bucket".into()),
                Action::Preview("livePaint.strokeEdge".into(), json!({ "group": g.0, "point": [x, y], "tolerance": 4.0 })),
            ]
        });
        assert_eq!(bucket.pointer(&cx, &ev(PointerKind::Down, x, y).with_mods(shift)), stroked.unwrap_or_default());
    };
    check(&d, Some((back, back_right, 100.0)));
    // A hidden group's edges are not highlighted or picked.
    d.node_mut(back).unwrap().visible = false;
    check(&d, Some((front, front_left, 104.0)));
    d.node_mut(front).unwrap().visible = false;
    check(&d, None);
}

#[test]
fn live_paint_tools_skip_hidden_edges() {
    let mut d = Document::new(500.0, 500.0);
    let (_, [_, _, back_right, _]) = live_square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0));
    let (front, [front_left, ..]) = live_square(&mut d, Rect::new(104.0, 0.0, 204.0, 100.0));
    // The back group's right side is hidden on its own; both groups stay visible.
    d.node_mut(back_right).unwrap().visible = false;
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let shift = Mods { shift: true, ..Default::default() };
    let edge_x = |ov: &[Overlay]| match ov {
        [] => None,
        [Overlay::Path { path, .. }] => Some(path.bounding_box().x0),
        _ => panic!("{ov:?}"),
    };
    // Outside the faces, 1.5 pt from the hidden side and 2.5 pt from the front group's left
    // side, both tools highlight and pick the visible side. Inside the back face, 1.5 pt from
    // the hidden side, no edge is in reach. Test edge selection with Select Fills off.
    for (x, want) in [(101.5, Some((front, front_left, 104.0))), (98.5, None)] {
        let mut sel = LivePaintSelectionTool::default();
        sel.set_option("selectFills", &json!(false));
        sel.pointer(&cx, &ev(PointerKind::Move, x, 50.0));
        assert_eq!(edge_x(&sel.overlays(&cx)), want.map(|w| w.2), "x {x}");
        let picked = match want {
            Some((_, e, _)) => Action::Exec("select.set".into(), json!({ "ids": [e.0] })),
            None => Action::Exec("select.none".into(), json!({})),
        };
        assert_eq!(lp_click(&mut sel, &cx, ev(PointerKind::Down, x, 50.0)), vec![picked], "x {x}");
        let mut bucket = LivePaintBucketTool::default();
        bucket.set_option("cursorSwatchPreview", &json!(false));
        bucket.pointer(&cx, &ev(PointerKind::Move, x, 50.0).with_mods(shift));
        assert_eq!(edge_x(&bucket.overlays(&cx)), want.map(|w| w.2), "x {x}");
        let stroked = want.map(|(g, ..)| {
            vec![
                Action::Begin("Live Paint Bucket".into()),
                Action::Preview("livePaint.strokeEdge".into(), json!({ "group": g.0, "point": [x, 50.0], "tolerance": 4.0 })),
            ]
        });
        assert_eq!(bucket.pointer(&cx, &ev(PointerKind::Down, x, 50.0).with_mods(shift)), stroked.unwrap_or_default(), "x {x}");
    }
}

#[test]
fn live_paint_tools_skip_hidden_faces() {
    let mut d = Document::new(500.0, 500.0);
    let (back, [_, _, back_right, _]) = live_square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0));
    let (front, _) = live_square(&mut d, Rect::new(50.0, 0.0, 150.0, 100.0));
    let face = |g: NodeId| faces(d.node(g).unwrap())[0].id;
    let (back_face, hidden) = (face(back), face(front));
    // The front group's face is hidden on its own; both groups stay visible.
    d.node_mut(hidden).unwrap().visible = false;
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let part = |ov: &[Overlay]| match ov {
        [] => None,
        [Overlay::Path { path, .. }] => Some(path.bounding_box()),
        _ => panic!("{ov:?}"),
    };
    // Where the faces overlap, both tools take the back group's face under the hidden one.
    let mut bucket = LivePaintBucketTool::default();
    bucket.set_option("cursorSwatchPreview", &json!(false));
    bucket.pointer(&cx, &ev(PointerKind::Move, 75.0, 50.0));
    assert_eq!(part(&bucket.overlays(&cx)), Some(Rect::new(0.0, 0.0, 100.0, 100.0)));
    let fill = Action::Preview("livePaint.fill".into(), json!({ "group": back.0, "point": [75.0, 50.0] }));
    assert_eq!(bucket.pointer(&cx, &ev(PointerKind::Down, 75.0, 50.0)), vec![Action::Begin("Live Paint Bucket".into()), fill]);
    bucket.pointer(&cx, &ev(PointerKind::Up, 75.0, 50.0));
    let mut sel = LivePaintSelectionTool::default();
    sel.pointer(&cx, &ev(PointerKind::Move, 75.0, 50.0));
    assert_eq!(part(&sel.overlays(&cx)), Some(Rect::new(0.0, 0.0, 100.0, 100.0)));
    assert_eq!(lp_click(&mut sel, &cx, ev(PointerKind::Down, 75.0, 50.0)), vec![Action::Exec("select.set".into(), json!({ "ids": [back_face.0] }))]);
    // Over the hidden face alone, neither tool highlights or picks a face.
    bucket.pointer(&cx, &ev(PointerKind::Move, 125.0, 50.0));
    assert_eq!(part(&bucket.overlays(&cx)), None);
    assert!(bucket.pointer(&cx, &ev(PointerKind::Down, 125.0, 50.0)).is_empty());
    sel.pointer(&cx, &ev(PointerKind::Move, 125.0, 50.0));
    assert_eq!(part(&sel.overlays(&cx)), None);
    assert_eq!(lp_click(&mut sel, &cx, ev(PointerKind::Down, 125.0, 50.0)), vec![Action::Exec("select.none".into(), json!({}))]);
    // Inside the hidden face, 1.5 pt from the back group's right side, a click takes that side
    // as it does outside every face.
    sel.pointer(&cx, &ev(PointerKind::Move, 101.5, 50.0));
    assert_eq!(part(&sel.overlays(&cx)), Some(Rect::new(100.0, 0.0, 100.0, 100.0)));
    let picked = lp_click(&mut sel, &cx, ev(PointerKind::Down, 101.5, 50.0));
    assert_eq!(picked, vec![Action::Exec("select.set".into(), json!({ "ids": [back_right.0] }))]);
}

#[test]
fn live_paint_selection_options_set_the_highlight() {
    let (d, ..) = live_group_doc();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = LivePaintSelectionTool::default();
    let highlight = |t: &mut LivePaintSelectionTool| {
        t.pointer(&cx, &ev(PointerKind::Move, 75.0, 25.0));
        match t.overlays(&cx).as_slice() {
            [Overlay::Path { color, width, .. }] => (*color, *width),
            ov => panic!("{ov:?}"),
        }
    };
    assert_eq!(highlight(&mut t), (HIGHLIGHT_RED, 4.0));
    t.set_option("color", &json!("#00FF00"));
    t.set_option("width", &json!(9));
    assert_eq!(highlight(&mut t), ([0, 0xff, 0], 9.0));
    // A layer color's name; a value that is not a color, or a width that is not a number, is ignored.
    t.set_option("color", &json!("light blue"));
    t.set_option("width", &json!("wide"));
    assert_eq!(highlight(&mut t), ([0x4f, 0x80, 0xff], 9.0));
    t.set_option("color", &json!("nope"));
    assert_eq!(t.options()["color"], "#4f80ff");
    t.set_option("color", &json!("#ff000080"));
    assert_eq!(t.options()["color"], "#4f80ff");
    // The width stays within its range.
    t.set_option("width", &json!(100));
    assert_eq!(t.options()["width"], json!(LP_SELECT_WIDTH_RANGE.1));
    t.set_option("width", &json!(0));
    assert_eq!(t.options()["width"], json!(LP_SELECT_WIDTH_RANGE.0));
}

/// A document with a closed path of 200 segments around (300, 300), 100 pt from it: enough for Fill
/// Area to search it on another thread.
#[cfg(not(target_arch = "wasm32"))]
fn polygon_doc() -> Document {
    let mut d = Document::new(800.0, 600.0);
    let l = d.layers[0].id;
    let pts: Vec<Point> = (0..200)
        .map(|k| {
            let a = k as f64 * std::f64::consts::TAU / 200.0;
            Point::new(300.0 + 100.0 * a.cos(), 300.0 + 100.0 * a.sin())
        })
        .collect();
    let poly = d.alloc_id();
    d.insert(Some(l), 0, Node::path(poly, PathData::single(SubPath::polyline(&pts, true)), Appearance::default_art())).unwrap();
    d
}

/// With Gap Detection on, an area answers only for the point it was searched at. The outline stays
/// while the pointer moves where the maps made before answer. At a point of the area that needs
/// another map, the outline and its pointer go while the search for that point runs on another
/// thread. With Gap Detection off the outline stays there too.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn fill_area_shows_no_answer_of_another_point_while_it_searches() {
    let mut d = polygon_doc();
    let l = d.layers[0].id;
    // Near the line that enters the polygon, the search maps the square at its other end too.
    let line = PathData::single(SubPath::polyline(&[Point::new(350.0, 310.3), Point::new(600.0, 310.3)], false));
    for (k, path) in [(1, line), (2, shapes::rectangle(Rect::new(590.0, 300.0, 610.0, 320.0)))] {
        let id = d.alloc_id();
        d.insert(Some(l), k, Node::path(id, path, Appearance::default_art())).unwrap();
    }
    let s = Selection::default();
    let p = paint();
    let cx = ToolContext { revision: (1, 1), ..cx(&d, &s, &p) };
    let (first, beside, by_line) = (Point::new(300.0, 330.0), Point::new(310.0, 330.0), Point::new(370.0, 310.8));
    let (area, none) = ((1, Cursor::LivePaintBucketFace), (0, Cursor::LivePaintBucket));
    for detect in [true, false] {
        let tool = || {
            let mut t = FillAreaTool::new();
            t.set_option("gapDetection", &json!(detect));
            t.set_option("gapLength", &json!(0.05));
            t.set_option("openFilledAsClosed", &json!(false));
            t
        };
        let mut t = tool();
        let shown = |t: &FillAreaTool, at: Point| (t.overlays(&cx).len(), t.cursor(&cx, at, Mods::default()));
        t.pointer(&cx, &ev(PointerKind::Move, first.x, first.y));
        t.poll(&cx, true);
        assert_eq!(shown(&t, first), area, "Gap Detection: {detect}");
        // The pointer is by the line when the first search is done: a second one follows.
        let mut moved = tool();
        moved.pointer(&cx, &ev(PointerKind::Move, first.x, first.y));
        moved.pointer(&cx, &ev(PointerKind::Move, by_line.x, by_line.y));
        moved.settle(&cx, true, true);
        assert_eq!((moved.waiting(), shown(&moved, by_line)), if detect { (true, none) } else { (false, area) }, "Gap Detection: {detect}");
        moved.poll(&cx, true);
        assert_eq!((moved.waiting(), shown(&moved, by_line)), (false, area), "Gap Detection: {detect}");
        t.pointer(&cx, &ev(PointerKind::Move, beside.x, beside.y));
        assert_eq!((t.waiting(), shown(&t, beside)), (false, area), "Gap Detection: {detect}: the same maps answer");
        t.pointer(&cx, &ev(PointerKind::Move, by_line.x, by_line.y));
        assert_eq!((t.waiting(), shown(&t, by_line)), if detect { (true, none) } else { (false, area) }, "Gap Detection: {detect}");
        // The pointer moves back while that search runs, and its map answers there too.
        t.pointer(&cx, &ev(PointerKind::Move, first.x, first.y));
        assert_eq!((t.waiting(), shown(&t, first)), if detect { (true, none) } else { (false, area) }, "Gap Detection: {detect}");
        t.poll(&cx, true);
        assert_eq!((t.waiting(), shown(&t, first)), (false, area), "Gap Detection: {detect}");
    }
}

/// A press while a Fill Area hover search runs on another thread waits for that search only: no
/// search starts for where the pointer moved meanwhile, and the press finds its own area.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn fill_area_press_does_not_search_a_hover_position_it_passed() {
    let d = polygon_doc();
    let s = Selection::default();
    let p = paint();
    let cx = ToolContext { revision: (1, 1), ..cx(&d, &s, &p) };
    let mut t = FillAreaTool::new();
    let started = super::fill_area::hover_searches_started();
    t.pointer(&cx, &ev(PointerKind::Move, 500.0, 500.0));
    assert!(t.waiting());
    t.pointer(&cx, &ev(PointerKind::Move, 510.0, 500.0));
    let acts = t.pointer(&cx, &ev(PointerKind::Down, 300.0, 300.0));
    assert!(matches!(acts.as_slice(), [Action::Begin(_), Action::Preview(id, _)] if id == "shapeBuilder.copyRegion"), "{acts:?}");
    assert!(!t.waiting());
    assert_eq!(super::fill_area::hover_searches_started() - started, 1, "only the search that was running");
}

/// An outline without a fill, cut to a clipping mask, keeps the pieces on the mask's edge: a square
/// clipped by the same square keeps all four sides. A square just outside the mask, and a square on
/// an outline of the mask that bounds no filled area (two copies of the square under even-odd),
/// keep nothing.
#[test]
fn fill_area_clip_keeps_outline_pieces_on_the_mask_edge() {
    let unit = Rect::new(0.0, 0.0, 100.0, 100.0);
    let clip = |shape: PathData, mask: &PathData, rule: FillRule| {
        super::fill_area::clip_to(po::Shape::new(shape, FillRule::NonZero, 1), false, &super::mask::Area::new(mask.clone(), rule), &mut vec![])
    };
    let kept = clip(shapes::rectangle(unit), &shapes::rectangle(unit), FillRule::NonZero).expect("the sides on the mask's edge");
    assert_eq!(kept.path.subpaths.iter().map(|sp| sp.segment_count()).sum::<usize>(), 4, "{:?}", kept.path);
    let outside = shapes::rectangle(Rect::new(-0.005, -0.005, 100.005, 100.005));
    assert!(clip(outside, &shapes::rectangle(unit), FillRule::NonZero).is_none());
    let mut twice = shapes::rectangle(unit);
    let mut back = shapes::rectangle(unit).subpaths;
    back[0].anchors.reverse();
    twice.subpaths.extend(back);
    assert!(clip(shapes::rectangle(unit), &twice, FillRule::EvenOdd).is_none());
    // A top side drawn as a cubic whose tangent vanishes at its middle shows as well.
    let a = |p: Point, h_in: Point, h_out: Point| craft_geom::Anchor { p, h_in, h_out, kind: craft_geom::AnchorKind::Corner };
    let (o, x, xy, y) = (Point::new(0.0, 0.0), Point::new(100.0, 0.0), Point::new(100.0, 100.0), Point::new(0.0, 100.0));
    let cusp = SubPath::new(vec![a(o, o, x), a(x, o, x), a(xy, xy, xy), a(y, y, y)], true);
    let kept = clip(PathData::single(cusp), &shapes::rectangle(unit), FillRule::NonZero).expect("the sides on the mask's edge");
    assert_eq!(kept.path.subpaths.iter().map(|sp| sp.segment_count()).sum::<usize>(), 4, "{:?}", kept.path);
}

/// A fill whose outline crosses itself too often to be cut to a clipping mask is not taken for one that the
/// mask hides: its outline goes to the ones that could not be cut.
#[test]
fn fill_area_clip_reports_a_fill_too_complex_to_cut() {
    // 1,100 bars across and 1,100 down: 4,840,000 pairs of their edges can cross.
    let bars = (0..1100)
        .map(|i| f64::from(i) * 0.5)
        .flat_map(|at| [Rect::new(0.0, at, 550.0, at + 0.25), Rect::new(at, 0.0, at + 0.25, 550.0)])
        .flat_map(|r| shapes::rectangle(r).subpaths)
        .collect();
    let bars = PathData::new(bars);
    let mask = super::mask::Area::new(shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), FillRule::NonZero);
    let mut unresolved = vec![];
    assert!(super::fill_area::clip_to(po::Shape::new(bars.clone(), FillRule::NonZero, 1), true, &mask, &mut unresolved).is_none());
    assert!(unresolved == [bars], "{} outlines", unresolved.len());
    let mut unresolved = vec![];
    let square = shapes::rectangle(Rect::new(150.0, 150.0, 300.0, 300.0));
    let kept = super::fill_area::clip_to(po::Shape::new(square, FillRule::NonZero, 1), true, &mask, &mut unresolved);
    let kept = kept.and_then(|shape| shape.path.bounds()).expect("the part inside the mask");
    assert!((kept.x1 - 200.0).abs() < 1e-6 && (kept.y1 - 200.0).abs() < 1e-6 && unresolved.is_empty(), "{kept:?}");
}

/// Clipped outlines on either side of a narrow ring remain boundaries with samples inside the
/// filled band.
#[test]
fn fill_area_clip_preserves_narrow_mask_bands() {
    for round in [false, true] {
        let outline: fn(Rect) -> PathData = if round { shapes::ellipse } else { shapes::rectangle };
        let outer = outline(Rect::new(0.0, 0.0, 100.0, 100.0));
        for band in [0.00005, 0.00000005] {
            let inner = outline(Rect::new(band, band, 100.0 - band, 100.0 - band));
            let mut ring = outer.clone();
            ring.subpaths.extend(inner.subpaths.clone());
            let ring = super::mask::Area::new(ring, FillRule::EvenOdd);
            for edge in [&outer, &inner] {
                let mut unresolved = vec![];
                let kept = super::fill_area::clip_to(po::Shape::new(edge.clone(), FillRule::NonZero, 1), false, &ring, &mut unresolved)
                    .expect("both contours beside the narrow band stay");
                assert!(
                    (kept.path.length() - edge.length()).abs() < 1e-6,
                    "the whole outline remains: round {round}, band {band}, kept {}, original {}",
                    kept.path.length(),
                    edge.length()
                );
                assert!(unresolved.is_empty());
            }
        }
    }
}

#[test]
fn create_builds_the_three_tools() {
    for id in ["shapeBuilder", "livePaintBucket", "livePaintSelection"] {
        assert_eq!(create(id).unwrap().id(), id);
    }
    assert!(create("pen").is_none());
}
