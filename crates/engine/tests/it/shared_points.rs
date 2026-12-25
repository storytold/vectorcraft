//! The Shared Points tool moves the anchors and segments of several shapes that lie on each other
//! together; Direct Selection moves the pressed shape's alone.

use craft_geom::{Anchor, Point};
use serde_json::{Value, json};
use vectorcraft_doc::NodeId;
use vectorcraft_engine::{Session, ViewInfo};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

fn view() -> ViewInfo {
    ViewInfo {
        smart_guides: false,
        guides: false,
        snap_to_point: false,
        snap_to_grid: false,
        snap_to_pixel: false,
        snap_to_glyph: false,
        corner_widgets: false,
        show_bbox: false,
        ..ViewInfo::default()
    }
}

fn run(s: &mut Session, command: &str, params: Value) -> Value {
    s.execute(command, &params).unwrap()
}

/// A closed filled path through `anchors`.
fn shape(s: &mut Session, anchors: Value) -> NodeId {
    NodeId(run(s, "path.create", json!({"anchors": anchors, "closed": true}))["id"].as_u64().unwrap())
}

/// A blank document.
fn session() -> Session {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 900, "height": 700}));
    run(&mut s, "prefs.set", json!({"key": "constrainAngle", "value": 0}));
    s
}

/// Three filled shapes that meet at (200, 200), nothing selected: a left square whose anchor 2 is
/// there, a right square whose anchor 3 is there and whose left edge is the left square's right
/// edge drawn the other way, and a shape below both whose anchor 1 is there. The Shared Points tool
/// is chosen.
fn map() -> (Session, [NodeId; 3]) {
    let mut s = session();
    let left = shape(&mut s, json!([{"x": 100, "y": 100}, {"x": 200, "y": 100}, {"x": 200, "y": 200}, {"x": 100, "y": 200}]));
    let right = shape(&mut s, json!([{"x": 200, "y": 100}, {"x": 300, "y": 100}, {"x": 300, "y": 200}, {"x": 200, "y": 200}]));
    let below = shape(&mut s, json!([{"x": 100, "y": 200}, {"x": 200, "y": 200}, {"x": 300, "y": 200}, {"x": 300, "y": 300}, {"x": 100, "y": 300}]));
    ready(&mut s);
    (s, [left, right, below])
}

/// Deselects everything and chooses the Shared Points tool.
fn ready(s: &mut Session) {
    run(s, "select.none", json!({}));
    s.select_tool("sharedPoints", view()).unwrap();
}

fn anchor(s: &Session, id: NodeId, i: usize) -> Anchor {
    s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors[i]
}

/// The anchors of each of `ids` that are where they were in `before`.
fn stayed(s: &Session, before: &Session, ids: &[NodeId]) -> Vec<Vec<usize>> {
    let anchors = |s: &Session, id| s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors.clone();
    ids.iter()
        .map(|&id| anchors(s, id).iter().zip(anchors(before, id)).enumerate().filter(|(_, (a, b))| **a == *b).map(|(i, _)| i).collect())
        .collect()
}

fn pointer(s: &mut Session, kind: PointerKind, at: (f64, f64), mods: Mods) {
    s.pointer(&PointerEvent::new(kind, at.0, at.1).with_mods(mods), view()).unwrap();
}

fn click(s: &mut Session, at: (f64, f64), mods: Mods) {
    pointer(s, PointerKind::Down, at, mods);
    pointer(s, PointerKind::Up, at, mods);
}

fn drag(s: &mut Session, from: (f64, f64), to: (f64, f64)) {
    pointer(s, PointerKind::Down, from, Mods::default());
    pointer(s, PointerKind::Drag, ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0), Mods::default());
    pointer(s, PointerKind::Drag, to, Mods::default());
    pointer(s, PointerKind::Up, to, Mods::default());
}

fn near(actual: Point, expected: (f64, f64)) {
    assert!(actual.distance(Point::from(expected)) < 1e-6, "point {actual:?}, expected {expected:?}");
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn document(s: &Session) -> Value {
    json!(s.doc().unwrap().doc)
}

/// The direct-selected anchors of each of `ids`.
fn picked(s: &Session, ids: &[NodeId]) -> Vec<Vec<(usize, usize)>> {
    let sel = &s.doc().unwrap().selection;
    ids.iter().map(|id| sel.anchors.get(id).into_iter().flatten().copied().collect()).collect()
}

/// A drag of the corner three filled shapes share moves it in all three, as one undo step.
#[test]
fn a_corner_shared_by_three_shapes_moves_in_all_of_them() {
    let (mut s, ids) = map();
    let (before, undo) = (document(&s), undo_len(&s));
    drag(&mut s, (200.0, 200.0), (220.0, 230.0));
    for (id, i) in ids.into_iter().zip([2, 3, 1]) {
        near(anchor(&s, id, i).p, (220.0, 230.0));
    }
    assert_eq!(stayed(&s, &map().0, &ids), [vec![0, 1, 3], vec![0, 1, 2], vec![0, 2, 3, 4]], "the other corners");
    assert_eq!(picked(&s, &ids), [[(0, 2)], [(0, 3)], [(0, 1)]]);
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(document(&s), before);
}

/// Held Cmd lends the Shared Points tool, chosen last of the selection tools, to a drawing tool and
/// to the Selection tool, and each is the active tool again after the drag.
#[test]
fn cmd_lends_the_tool_for_one_drag() {
    for tool in ["rectangle", "selection"] {
        let (mut s, ids) = map();
        s.select_tool(tool, view()).unwrap();
        let cmd = Mods { cmd: true, ..Mods::default() };
        pointer(&mut s, PointerKind::Down, (200.0, 200.0), cmd);
        pointer(&mut s, PointerKind::Drag, (220.0, 230.0), cmd);
        pointer(&mut s, PointerKind::Up, (220.0, 230.0), cmd);
        for (id, i) in ids.into_iter().zip([2, 3, 1]) {
            near(anchor(&s, id, i).p, (220.0, 230.0));
        }
        assert_eq!(s.tool_id(), tool);
    }
}

/// With Cmd held in the Selection tool, a press on a handle of a point picked in two overlapping shapes drags the
/// handle, with Select Behind armed and Show Handles When Multiple Anchors Are Selected off.
#[test]
fn a_lent_press_on_a_handle_of_a_shared_point_selects_nothing_behind() {
    let mut s = session();
    let curved =
        |corner: f64| json!([{"x": 100, "y": 100, "out": [160, 140]}, {"x": corner, "y": 100}, {"x": corner, "y": corner}, {"x": 100, "y": corner}]);
    let ids = [shape(&mut s, curved(300.0)), shape(&mut s, curved(320.0))];
    ready(&mut s);
    run(&mut s, "prefs.set", json!({"values": {"showHandlesMultipleAnchors": false, "ctrlClickSelectsBehind": true}}));
    s.select_tool("selection", view()).unwrap();
    let cmd = Mods { cmd: true, ..Mods::default() };
    click(&mut s, (100.0, 100.0), cmd);
    assert_eq!(picked(&s, &ids), [[(0, 0)], [(0, 0)]]);
    pointer(&mut s, PointerKind::Down, (160.0, 140.0), cmd);
    pointer(&mut s, PointerKind::Drag, (170.0, 160.0), cmd);
    pointer(&mut s, PointerKind::Up, (170.0, 160.0), cmd);
    assert_eq!(picked(&s, &ids), [[(0, 0)], [(0, 0)]]);
    let moved = ids.map(|id| anchor(&s, id, 0).h_out).iter().filter(|h| h.distance(Point::new(160.0, 140.0)) > 1.0).count();
    assert_eq!(moved, 1, "the handle pressed moves alone");
}

/// Direct Selection moves only the corner pressed.
#[test]
fn direct_selection_moves_the_pressed_corner_alone() {
    let (mut s, ids) = map();
    s.select_tool("directSelection", view()).unwrap();
    drag(&mut s, (200.0, 200.0), (220.0, 230.0));
    near(anchor(&s, ids[2], 1).p, (220.0, 230.0));
    assert_eq!(stayed(&s, &map().0, &ids[..2]), [[0, 1, 2, 3], [0, 1, 2, 3]]);
}

/// A straight edge two shapes draw in opposite directions is picked in both and moves in both, and
/// the corner a third shape has at its end follows.
#[test]
fn a_straight_edge_drawn_both_ways_moves_with_the_corners_at_its_ends() {
    let (mut s, ids) = map();
    click(&mut s, (200.0, 150.0), Mods::default());
    let segments = &s.doc().unwrap().selection.segments;
    assert_eq!((segments.len(), &segments[&ids[0]], &segments[&ids[1]]), (2, &[(0, 1)].into(), &[(0, 3)].into()));
    let undo = undo_len(&s);
    drag(&mut s, (200.0, 150.0), (220.0, 150.0));
    for (id, i, y) in [(ids[0], 1, 100.0), (ids[0], 2, 200.0), (ids[1], 0, 100.0), (ids[1], 3, 200.0), (ids[2], 1, 200.0)] {
        near(anchor(&s, id, i).p, (220.0, y));
    }
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
}

/// A curved edge two shapes share, pressed off its middle, bends alike in both, so it stays one
/// curve; its ends stay.
#[test]
fn a_shared_curve_drawn_both_ways_stays_shared_when_it_bends() {
    let mut s = session();
    let left = shape(
        &mut s,
        json!([{"x": 100, "y": 100}, {"x": 200, "y": 100, "out": [240, 130]}, {"x": 200, "y": 200, "in": [240, 170]}, {"x": 100, "y": 200}]),
    );
    let right = shape(
        &mut s,
        json!([{"x": 200, "y": 100, "in": [240, 130]}, {"x": 300, "y": 100}, {"x": 300, "y": 200}, {"x": 200, "y": 200, "out": [240, 170]}]),
    );
    ready(&mut s);
    let (before, undo) = (document(&s), undo_len(&s));
    // The left square's curve a quarter of the way from (200, 100).
    drag(&mut s, (222.5, 124.0625), (242.5, 124.0625));
    let (top, bottom) = (anchor(&s, left, 1), anchor(&s, left, 2));
    assert!(top.h_out.x > 245.0 && bottom.h_in.x > 245.0, "the curve bends right: {top:?}, {bottom:?}");
    near(anchor(&s, right, 0).h_in, top.h_out.into());
    near(anchor(&s, right, 3).h_out, bottom.h_in.into());
    near(top.p, (200.0, 100.0));
    near(bottom.p, (200.0, 200.0));
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(document(&s), before);
}

/// The corners of locked and hidden shapes stay where they are.
#[test]
fn locked_and_hidden_shapes_stay() {
    let (mut s, ids) = map();
    run(&mut s, "layer.setProps", json!({"id": ids[0], "locked": true}));
    run(&mut s, "layer.setProps", json!({"id": ids[1], "visible": false}));
    ready(&mut s);
    drag(&mut s, (200.0, 200.0), (220.0, 230.0));
    near(anchor(&s, ids[2], 1).p, (220.0, 230.0));
    assert_eq!(stayed(&s, &map().0, &ids[..2]), [[0, 1, 2, 3], [0, 1, 2, 3]]);
}

/// In isolation mode, the shapes outside the isolated group stay.
#[test]
fn shapes_outside_the_isolated_group_stay() {
    let (mut s, ids) = map();
    run(&mut s, "select.set", json!({"ids": [ids[0], ids[1]]}));
    run(&mut s, "object.group", json!({}));
    let group = s.doc().unwrap().selection.objects[0];
    run(&mut s, "object.isolate", json!({"id": group}));
    ready(&mut s);
    drag(&mut s, (200.0, 200.0), (180.0, 170.0));
    near(anchor(&s, ids[0], 2).p, (180.0, 170.0));
    near(anchor(&s, ids[1], 3).p, (180.0, 170.0));
    assert_eq!(stayed(&s, &map().0, &ids[2..]), [[0, 1, 2, 3, 4]]);
}

/// An anchor a hundredth of a point away isn't shared.
#[test]
fn an_anchor_nearby_stays() {
    let mut s = session();
    let beside = shape(&mut s, json!([{"x": 200.01, "y": 200}, {"x": 300, "y": 200}, {"x": 300, "y": 300}]));
    let pressed = shape(&mut s, json!([{"x": 100, "y": 100}, {"x": 200, "y": 200}, {"x": 100, "y": 200}]));
    ready(&mut s);
    drag(&mut s, (200.0, 200.0), (220.0, 230.0));
    near(anchor(&s, pressed, 1).p, (220.0, 230.0));
    near(anchor(&s, beside, 0).p, (200.01, 200.0));
}

/// A Shift-click on a shared corner takes it out of the selection in every shape, and the next one
/// puts it back.
#[test]
fn a_shift_click_toggles_a_shared_corner_in_every_shape() {
    let (mut s, ids) = map();
    let shift = Mods { shift: true, ..Mods::default() };
    click(&mut s, (100.0, 100.0), Mods::default());
    click(&mut s, (200.0, 200.0), shift);
    assert_eq!(picked(&s, &ids), [vec![(0, 0), (0, 2)], vec![(0, 3)], vec![(0, 1)]]);
    click(&mut s, (200.0, 200.0), shift);
    assert_eq!(picked(&s, &ids), [vec![(0, 0)], vec![], vec![]]);
}

/// With the shapes selected whole, a Shift-click on their shared corner deselects it in each and
/// leaves their other corners selected.
#[test]
fn a_shift_click_takes_a_shared_corner_out_of_shapes_selected_whole() {
    let (mut s, ids) = map();
    run(&mut s, "select.set", json!({"ids": ids}));
    click(&mut s, (200.0, 200.0), Mods { shift: true, ..Mods::default() });
    assert_eq!(picked(&s, &ids), [vec![(0, 0), (0, 1), (0, 3)], vec![(0, 0), (0, 1), (0, 2)], vec![(0, 0), (0, 2), (0, 3), (0, 4)]]);
}

/// A Shift-click on a shared edge toggles it in both shapes.
#[test]
fn a_shift_click_toggles_a_shared_edge_in_both_shapes() {
    let (mut s, ids) = map();
    let shift = Mods { shift: true, ..Mods::default() };
    click(&mut s, (100.0, 150.0), Mods::default());
    let edges = |s: &Session| -> Vec<Vec<(usize, usize)>> {
        let segments = &s.doc().unwrap().selection.segments;
        ids.iter().map(|id| segments.get(id).into_iter().flatten().copied().collect()).collect()
    };
    click(&mut s, (200.0, 150.0), shift);
    assert_eq!(edges(&s), [vec![(0, 1), (0, 3)], vec![(0, 3)], vec![]]);
    click(&mut s, (200.0, 150.0), shift);
    assert_eq!(edges(&s), [vec![(0, 3)], vec![], vec![]]);
}

/// With both shapes selected whole, a Shift-click on their shared edge leaves that edge selected in
/// each.
#[test]
fn a_shift_click_picks_a_shared_edge_of_shapes_selected_whole() {
    let (mut s, ids) = map();
    run(&mut s, "select.set", json!({"ids": [ids[0], ids[1]]}));
    click(&mut s, (200.0, 150.0), Mods { shift: true, ..Mods::default() });
    let segments = &s.doc().unwrap().selection.segments;
    assert_eq!((segments.len(), &segments[&ids[0]], &segments[&ids[1]]), (2, &[(0, 1)].into(), &[(0, 3)].into()));
    assert_eq!(picked(&s, &ids), [vec![(0, 1), (0, 2)], vec![(0, 0), (0, 3)], vec![]]);
}

/// A second click on a shared corner keeps it selected in every shape and makes no key anchor.
#[test]
fn a_second_click_on_a_shared_corner_makes_no_key_anchor() {
    let (mut s, ids) = map();
    click(&mut s, (200.0, 200.0), Mods::default());
    click(&mut s, (200.0, 200.0), Mods::default());
    assert_eq!(s.doc().unwrap().selection.key_anchor, None);
    assert_eq!(picked(&s, &ids), [[(0, 2)], [(0, 3)], [(0, 1)]]);
}

/// The source of an envelope isn't drawn where its anchors are, so it doesn't move with them.
#[test]
fn the_source_of_an_envelope_stays() {
    let (mut s, ids) = map();
    run(&mut s, "object.envelope.makeWithWarp", json!({"ids": [ids[0]], "style": "arc", "bend": 50}));
    ready(&mut s);
    let source = json!(s.doc().unwrap().doc.node(ids[0]).unwrap());
    drag(&mut s, (300.0, 200.0), (320.0, 230.0));
    near(anchor(&s, ids[1], 2).p, (320.0, 230.0));
    near(anchor(&s, ids[2], 2).p, (320.0, 230.0));
    drag(&mut s, (200.0, 200.0), (220.0, 230.0));
    assert_eq!(json!(s.doc().unwrap().doc.node(ids[0]).unwrap()), source);
}

/// Escape during the drag puts every shape back and records nothing.
#[test]
fn escape_puts_every_shape_back() {
    let (mut s, _) = map();
    let (before, undo) = (document(&s), undo_len(&s));
    pointer(&mut s, PointerKind::Down, (200.0, 200.0), Mods::default());
    pointer(&mut s, PointerKind::Drag, (220.0, 230.0), Mods::default());
    assert_ne!(document(&s), before, "the drag shows the move");
    s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
    assert_eq!((document(&s), undo_len(&s)), (before, undo));
}

/// Escape, a second finger that drops the press, or Undo after the release takes the corners that
/// joined an edge's drag out of the selection again and leaves the current layer as it was, with
/// Real-time Drawing on and off.
#[test]
fn a_drag_taken_back_deselects_the_corners_that_joined_it() {
    let take_back: [fn(&mut Session); 3] = [
        |s| {
            s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
        },
        |s| s.drop_tool_press(view()).unwrap(),
        |s| {
            pointer(s, PointerKind::Up, (220.0, 150.0), Mods::default());
            assert_eq!(s.doc().unwrap().selection.objects.len(), 3, "the corner below joined");
            run(s, "edit.undo", json!({}));
        },
    ];
    for (i, back) in take_back.into_iter().enumerate() {
        for real_time in [true, false] {
            let (mut s, ids) = map();
            s.prefs.real_time_drawing = real_time;
            run(&mut s, "layer.collectInNew", json!({"ids": [ids[2]]}));
            ready(&mut s);
            click(&mut s, (200.0, 150.0), Mods::default());
            let state = |s: &Session| {
                let st = s.doc().unwrap();
                (json!(st.doc), st.selection.objects.clone(), st.selection.anchors.clone(), st.selection.segments.clone(), st.active_layer)
            };
            let before = state(&s);
            pointer(&mut s, PointerKind::Down, (200.0, 150.0), Mods::default());
            pointer(&mut s, PointerKind::Drag, (220.0, 150.0), Mods::default());
            back(&mut s);
            assert_eq!(state(&s), before, "way {i}, real time {real_time}");
        }
    }
}

/// The [`map`] with the shape below, `id`, reversed and nothing else changed.
fn below_reversed(id: NodeId) -> Session {
    let mut s = map().0;
    run(&mut s, "select.set", json!({"ids": [id]}));
    run(&mut s, "path.reverse", json!({}));
    s
}

/// A command during the drag that numbers a joined shape's anchors anew ends the drag: no other
/// corner of that shape moves.
#[test]
fn reversing_a_joined_shape_during_the_drag_ends_it() {
    let (mut s, ids) = map();
    click(&mut s, (200.0, 150.0), Mods::default());
    pointer(&mut s, PointerKind::Down, (200.0, 150.0), Mods::default());
    pointer(&mut s, PointerKind::Drag, (220.0, 150.0), Mods::default());
    run(&mut s, "path.reverse", json!({"ids": [ids[2]]}));
    pointer(&mut s, PointerKind::Drag, (230.0, 150.0), Mods::default());
    pointer(&mut s, PointerKind::Up, (230.0, 150.0), Mods::default());
    assert_eq!(stayed(&s, &below_reversed(ids[2]), &ids), [vec![0, 1, 2, 3], vec![0, 1, 2, 3], vec![0, 1, 2, 3, 4]]);
}

/// The same while Alt is down and the drag shows a copy, which leaves the joined shapes out: letting
/// Alt go moves no other corner.
#[test]
fn reversing_a_joined_shape_while_alt_is_down_ends_the_drag() {
    let (mut s, ids, _) = map_and_square();
    let alt = Mods { alt: true, ..Mods::default() };
    pointer(&mut s, PointerKind::Down, (530.0, 440.0), Mods::default());
    pointer(&mut s, PointerKind::Drag, (540.0, 450.0), Mods::default());
    pointer(&mut s, PointerKind::Drag, (550.0, 470.0), alt);
    run(&mut s, "path.reverse", json!({"ids": [ids[2]]}));
    pointer(&mut s, PointerKind::Drag, (560.0, 480.0), Mods::default());
    pointer(&mut s, PointerKind::Up, (560.0, 480.0), Mods::default());
    assert_eq!(stayed(&s, &below_reversed(ids[2]), &ids), [vec![0, 1, 2, 3], vec![0, 1, 2, 3], vec![0, 1, 2, 3, 4]]);
}

/// A joined shape that a command locks during the drag stays, and the drag goes on with the others.
#[test]
fn a_joined_shape_locked_during_the_drag_stays() {
    let (mut s, ids) = map();
    click(&mut s, (200.0, 150.0), Mods::default());
    pointer(&mut s, PointerKind::Down, (200.0, 150.0), Mods::default());
    pointer(&mut s, PointerKind::Drag, (220.0, 150.0), Mods::default());
    run(&mut s, "layer.setProps", json!({"id": ids[2], "locked": true}));
    pointer(&mut s, PointerKind::Drag, (230.0, 150.0), Mods::default());
    pointer(&mut s, PointerKind::Up, (230.0, 150.0), Mods::default());
    near(anchor(&s, ids[0], 2).p, (230.0, 200.0));
    near(anchor(&s, ids[1], 3).p, (230.0, 200.0));
    near(anchor(&s, ids[2], 1).p, (200.0, 200.0));
    let (_, params) = s.journal.iter().rfind(|(command, _)| command == "path.moveAnchors").unwrap();
    assert_eq!(params["with"], json!([]), "the journal leaves it out, so the drag replays");
}

/// A shape locked while the curve it shares bends keeps its curve.
#[test]
fn a_curve_of_a_shape_locked_during_the_drag_stays() {
    let mut s = session();
    let left = shape(
        &mut s,
        json!([{"x": 100, "y": 100}, {"x": 200, "y": 100, "out": [240, 130]}, {"x": 200, "y": 200, "in": [240, 170]}, {"x": 100, "y": 200}]),
    );
    let right = shape(
        &mut s,
        json!([{"x": 200, "y": 100, "in": [240, 130]}, {"x": 300, "y": 100}, {"x": 300, "y": 200}, {"x": 200, "y": 200, "out": [240, 170]}]),
    );
    ready(&mut s);
    // The curve a quarter of the way from (200, 100); the right shape is above.
    pointer(&mut s, PointerKind::Down, (222.5, 124.0625), Mods::default());
    pointer(&mut s, PointerKind::Drag, (232.5, 124.0625), Mods::default());
    run(&mut s, "layer.setProps", json!({"id": left, "locked": true}));
    pointer(&mut s, PointerKind::Drag, (242.5, 124.0625), Mods::default());
    pointer(&mut s, PointerKind::Up, (242.5, 124.0625), Mods::default());
    near(anchor(&s, left, 1).h_out, (240.0, 130.0));
    assert!(anchor(&s, right, 0).h_in.x > 245.0, "the pressed curve bends");
}

/// A Shift-click that takes a corner out of the selection leaves the edge picked in a shape whose
/// own corner there isn't selected.
#[test]
fn a_shift_click_on_a_shared_corner_keeps_an_edge_picked_elsewhere() {
    let (mut s, ids) = map();
    run(&mut s, "select.anchors", json!({"id": ids[0], "anchors": [[0, 0], [0, 2]], "mode": "set"}));
    run(&mut s, "select.anchors", json!({"id": ids[2], "anchors": [[0, 1], [0, 3]], "mode": "add"}));
    run(&mut s, "select.segments", json!({"id": ids[1], "segments": [[0, 1]], "mode": "add"}));
    click(&mut s, (200.0, 200.0), Mods { shift: true, ..Mods::default() });
    assert_eq!(picked(&s, &ids), [vec![(0, 0)], vec![(0, 1), (0, 2)], vec![(0, 3)]]);
    assert_eq!(s.doc().unwrap().selection.segments[&ids[1]], [(0, 1)].into());
}

/// `path.moveAnchors` moves the picked edge of a path that `with` lists another anchor of.
#[test]
fn move_anchors_keeps_moving_the_picked_edge_of_a_listed_path() {
    let (mut s, ids) = map();
    run(&mut s, "select.segments", json!({"id": ids[1], "segments": [[0, 1]], "mode": "add"}));
    run(&mut s, "path.moveAnchors", json!({"dx": 20, "dy": 0, "with": [{"id": ids[1], "anchors": [[0, 3]]}]}));
    for (i, at) in [(0, (200.0, 100.0)), (1, (320.0, 100.0)), (2, (320.0, 200.0)), (3, (220.0, 200.0))] {
        near(anchor(&s, ids[1], i).p, at);
    }
}

/// A move so small that the pixel grid takes it back records no undo step and leaves a joined live
/// rectangle one.
#[test]
fn a_move_the_pixel_grid_takes_back_leaves_a_joined_rectangle_alone() {
    let mut s = session();
    let [selected, joined] = [100, 200].map(|x| run(&mut s, "shape.rectangle", json!({"x": x, "y": 100, "width": 100, "height": 100}))["id"].clone());
    run(&mut s, "object.setPixelAligned", json!({"ids": [selected, joined]}));
    // The top edge of each.
    let top = json!([[0, 0], [0, 1]]);
    run(&mut s, "select.anchors", json!({"id": selected, "anchors": top, "mode": "set"}));
    let (before, undo) = (document(&s), undo_len(&s));
    run(&mut s, "path.moveAnchors", json!({"dx": 0, "dy": 0.2, "with": [{"id": joined, "anchors": top}]}));
    assert_eq!((document(&s), undo_len(&s)), (before, undo));
}

/// The [`map`] with a fourth square apart from it, selected whole beside the corner that the left
/// square shares.
fn map_and_square() -> (Session, [NodeId; 3], NodeId) {
    let (mut s, ids) = map();
    let square = shape(&mut s, json!([{"x": 500, "y": 400}, {"x": 600, "y": 400}, {"x": 600, "y": 500}, {"x": 500, "y": 500}]));
    ready(&mut s);
    run(&mut s, "select.anchorsMany", json!({"items": [{"id": ids[0], "anchors": [[0, 2]]}], "mode": "add"}));
    run(&mut s, "select.add", json!({"ids": [square]}));
    assert_eq!((picked(&s, &ids), s.doc().unwrap().selection.objects.len()), (vec![vec![(0, 2)], vec![], vec![]], 2));
    (s, ids, square)
}

/// Alt pressed during a drag copies the shapes that were selected, not those whose corners joined
/// the move as it began.
#[test]
fn alt_during_a_drag_copies_the_selected_shapes_alone() {
    let (mut s, ids, square) = map_and_square();
    let alt = Mods { alt: true, ..Mods::default() };
    pointer(&mut s, PointerKind::Down, (530.0, 440.0), Mods::default());
    pointer(&mut s, PointerKind::Drag, (540.0, 450.0), Mods::default());
    near(anchor(&s, ids[1], 3).p, (210.0, 210.0));
    pointer(&mut s, PointerKind::Drag, (550.0, 470.0), alt);
    pointer(&mut s, PointerKind::Up, (550.0, 470.0), alt);
    let copies = s.doc().unwrap().selection.objects.clone();
    let mut corners: Vec<_> = copies.iter().map(|id| anchor(&s, *id, 0).p).map(|p| (p.x.round(), p.y.round())).collect();
    corners.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(corners, [(120.0, 130.0), (520.0, 430.0)], "copies of the left square and the one apart");
    assert_eq!(stayed(&s, &map_and_square().0, &ids), [vec![0, 1, 2, 3], vec![0, 1, 2, 3], vec![0, 1, 2, 3, 4]]);
    near(anchor(&s, square, 0).p, (500.0, 400.0));
}

/// A drag that begins with Alt down and goes on without it moves the shared corner in every shape.
#[test]
fn alt_released_during_a_drag_moves_the_shared_corner_in_every_shape() {
    let (mut s, ids, square) = map_and_square();
    pointer(&mut s, PointerKind::Down, (530.0, 440.0), Mods { alt: true, ..Mods::default() });
    pointer(&mut s, PointerKind::Drag, (540.0, 450.0), Mods { alt: true, ..Mods::default() });
    pointer(&mut s, PointerKind::Drag, (550.0, 470.0), Mods::default());
    pointer(&mut s, PointerKind::Up, (550.0, 470.0), Mods::default());
    for (id, i) in ids.into_iter().zip([2, 3, 1]) {
        near(anchor(&s, id, i).p, (220.0, 230.0));
    }
    near(anchor(&s, square, 0).p, (520.0, 430.0));
}

/// An edge with a handle a thousandth of a point long moves with the straight edge it lies on: bent,
/// the two would part.
#[test]
fn an_edge_with_a_tiny_handle_moves_with_the_straight_edge_under_it() {
    let mut s = session();
    let left = shape(&mut s, json!([{"x": 100, "y": 100}, {"x": 200, "y": 100}, {"x": 200, "y": 200}, {"x": 100, "y": 200}]));
    let right = shape(&mut s, json!([{"x": 200, "y": 100}, {"x": 300, "y": 100}, {"x": 300, "y": 200}, {"x": 200, "y": 200, "out": [200, 199.999]}]));
    ready(&mut s);
    assert!(anchor(&s, right, 3).has_out());
    drag(&mut s, (200.0, 150.0), (220.0, 150.0));
    for (id, i, y) in [(left, 1, 100.0), (left, 2, 200.0), (right, 0, 100.0), (right, 3, 200.0)] {
        near(anchor(&s, id, i).p, (220.0, y));
    }
    near(anchor(&s, right, 3).h_out, (220.0, 199.999));
}

/// `path.moveAnchors` moves the anchors `with` lists with the selection, which they join, in one
/// undo step.
#[test]
fn move_anchors_moves_the_anchors_listed_with_it() {
    let (mut s, ids) = map();
    run(&mut s, "select.anchors", json!({"id": ids[0], "anchors": [[0, 2]], "mode": "set"}));
    let undo = undo_len(&s);
    run(&mut s, "path.moveAnchors", json!({"dx": 20, "dy": 30, "with": [{"id": ids[1], "anchors": [[0, 3], [0, 0]]}]}));
    for (id, i, at) in [(ids[0], 2, (220.0, 230.0)), (ids[1], 3, (220.0, 230.0)), (ids[1], 0, (220.0, 130.0))] {
        near(anchor(&s, id, i).p, at);
    }
    assert_eq!(picked(&s, &ids), [vec![(0, 2)], vec![(0, 0), (0, 3)], vec![]]);
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
}

/// A bad `with` of `path.moveAnchors` is refused, and nothing changes.
#[test]
fn move_anchors_refuses_a_bad_with() {
    let (mut s, ids) = map();
    run(&mut s, "layer.setProps", json!({"id": ids[2], "locked": true}));
    let guide = shape(&mut s, json!([{"x": 500, "y": 100}, {"x": 600, "y": 100}, {"x": 600, "y": 200}]));
    run(&mut s, "select.set", json!({"ids": [guide]}));
    run(&mut s, "view.guides.make", json!({}));
    run(&mut s, "view.guides.lock", json!({"locked": true}));
    run(&mut s, "select.anchors", json!({"id": ids[0], "anchors": [[0, 2]], "mode": "set"}));
    let (before, undo) = (document(&s), undo_len(&s));
    for (with, message) in [
        (json!({"id": ids[1], "anchors": [[0, 3]]}), "`with` must be an array"),
        (json!([3]), "with[0] must be an object"),
        (json!([{"anchors": [[0, 3]]}]), "with[0]: missing id"),
        (json!([{"id": ids[1]}]), "`anchors` must be an array"),
        (json!([{"id": ids[1], "anchors": [[0, 9]]}]), "with[0]: no such anchor"),
        (json!([{"id": ids[1], "anchors": [[4, 0]]}]), "with[0]: no such anchor"),
        (json!([{"id": ids[2], "anchors": [[0, 1]]}]), "is locked, hidden"),
        (json!([{"id": guide, "anchors": [[0, 0]]}]), "is locked, hidden"),
        (json!([{"id": 9999, "anchors": [[0, 1]]}]), "9999"),
        (json!([{"id": ids[1], "anchor":[[0, 3]]}]), "unknown parameter `with[0].anchor`"),
    ] {
        let p = json!({"dx": 20, "dy": 30, "with": with});
        let error = s.execute("path.moveAnchors", &p).unwrap_err().to_string();
        assert!(error.contains(message), "{p}: {error}");
        assert_eq!((document(&s), undo_len(&s)), (before.clone(), undo), "{p}");
    }
}

/// A command that runs while something else is previewed is refused a locked path in `with`.
#[test]
fn a_locked_path_in_with_is_refused_while_a_preview_is_open() {
    let (mut s, ids) = map();
    run(&mut s, "layer.setProps", json!({"id": ids[2], "locked": true}));
    run(&mut s, "select.anchors", json!({"id": ids[0], "anchors": [[0, 2]], "mode": "set"}));
    let before = document(&s);
    s.begin_interaction("Opacity").unwrap();
    let p = json!({"dx": 20, "dy": 30, "with": [{"id": ids[2], "anchors": [[0, 1]]}]});
    let error = s.execute("path.moveAnchors", &p).unwrap_err().to_string();
    assert!(error.contains("is locked, hidden"), "{error}");
    assert_eq!(document(&s), before);
}

/// An edge picked in one shape with Direct Selection is picked in both by a click with Shared Points.
#[test]
fn a_click_on_an_edge_picked_in_one_shape_picks_it_in_both() {
    let (mut s, ids) = map();
    s.select_tool("directSelection", view()).unwrap();
    click(&mut s, (200.0, 150.0), Mods::default());
    assert_eq!(s.doc().unwrap().selection.segments.len(), 1);
    s.select_tool("sharedPoints", view()).unwrap();
    click(&mut s, (200.0, 150.0), Mods::default());
    let segments = &s.doc().unwrap().selection.segments;
    assert_eq!((segments.get(&ids[0]), segments.get(&ids[1])), (Some(&[(0, 1)].into()), Some(&[(0, 3)].into())));
}

/// `path.reshapeSegment` bends the segments `with` lists with its own, each once, in one undo step.
#[test]
fn reshape_segment_bends_the_segments_listed_once() {
    let (mut s, ids) = map();
    let undo = undo_len(&s);
    let right = json!({"id": ids[1], "segment": 3, "reversed": true});
    let own = json!({"id": ids[0], "segment": 1});
    run(&mut s, "path.reshapeSegment", json!({"id": ids[0], "segment": 1, "t": 0.25, "dx": 20, "dy": 0, "with": [right, right, own]}));
    let (top, bottom) = (anchor(&s, ids[0], 1), anchor(&s, ids[0], 2));
    near(anchor(&s, ids[1], 0).h_in, top.h_out.into());
    near(anchor(&s, ids[1], 3).h_out, bottom.h_in.into());
    let sp = &s.doc().unwrap().doc.node(ids[0]).unwrap().path_data().unwrap().subpaths[0];
    let reach = (0..=100).map(|i| craft_geom::ParamCurve::eval(&sp.segment(1), f64::from(i) / 100.0).x).fold(f64::MIN, f64::max);
    assert!((219.0..240.0).contains(&reach), "bent once by 20: {reach}");
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
}

/// A bad `with` is refused, and nothing changes.
#[test]
fn reshape_segment_refuses_a_bad_with() {
    let (mut s, ids) = map();
    run(&mut s, "layer.setProps", json!({"id": ids[2], "locked": true}));
    let (before, undo) = (document(&s), undo_len(&s));
    for (with, message) in [
        (json!([{"id": ids[2], "segment": 0}]), "is locked, hidden"),
        (json!({"id": ids[1], "segment": 3}), "`with` must be an array"),
        (json!([3]), "with[0] must be an object"),
        (json!([{"segment": 3}]), "with[0]: missing id"),
        (json!([{"id": ids[1]}]), "with[0]: missing segment"),
        (json!([{"id": ids[1], "segment": 3, "reversed": 1}]), "`reversed` must be true or false"),
        (json!([{"id": ids[1], "segment": 9}]), "no such segment"),
        (json!([{"id": ids[1], "segment": 3, "subpath": 4}]), "no such subpath"),
        (json!([{"id": 9999, "segment": 3}]), "9999"),
        (json!([{"id": ids[1], "segment": 3, "reverse": true}]), "unknown parameter `with[0].reverse`"),
    ] {
        let p = json!({"id": ids[0], "segment": 1, "dx": 20, "dy": 0, "with": with});
        let error = s.execute("path.reshapeSegment", &p).unwrap_err().to_string();
        assert!(error.contains(message), "{p}: {error}");
        assert_eq!((document(&s), undo_len(&s)), (before.clone(), undo), "{p}");
    }
}
