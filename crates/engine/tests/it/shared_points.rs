//! The Shared Points tool moves the anchors and segments of several shapes that lie on each other
//! together; Direct Selection moves the pressed shape's alone.

use craft_geom::{Anchor, Point};
use serde_json::{Value, json};
use vectorcraft_doc::NodeId;
use vectorcraft_engine::{Session, UiRequest, ViewInfo};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

mod drift;
mod edges;
mod joined;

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

#[test]
fn cmd_alt_with_the_pen_borrows_shared_points_for_selection() {
    let (mut s, ids) = map();
    let before = counts(&s, ids);
    s.select_tool("pen", view()).unwrap();
    let mods = Mods { cmd: true, alt: true, ..Mods::default() };
    let at = (200.0, 150.0);
    assert_eq!(s.lent_tool_id(&mods), Some("sharedPoints"));
    assert_eq!(s.cursor(Point::from(at), mods, view()), vectorcraft_tools::Cursor::GroupSelection);
    click(&mut s, at, mods);
    assert_eq!(counts(&s, ids), before);
    assert_eq!(s.doc().unwrap().selection.objects.len(), 1);
    assert_eq!(s.tool_id(), "pen");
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
    for id in ids {
        near(anchor(&s, id, 0).h_out, (170.0, 160.0));
    }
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

/// With the corners at both ends of an edge selected in every shape there, a drag of the edge moves them
/// all in one undo step and keeps them selected, and a click selects the edge alone: with Direct
/// Selection in the pressed shape, with Shared Points in both.
#[test]
fn an_edge_between_selected_corners_moves_everything_selected() {
    for (tool, shapes_picked) in [("directSelection", 1), ("sharedPoints", 2)] {
        let (mut s, ids) = map();
        s.select_tool(tool, view()).unwrap();
        drag(&mut s, (190.0, 90.0), (210.0, 210.0));
        let corners = [vec![(0, 1), (0, 2)], vec![(0, 0), (0, 3)], vec![(0, 1)]];
        assert_eq!(picked(&s, &ids), corners, "{tool}: the marquee");
        let (before, undo) = (document(&s), undo_len(&s));
        drag(&mut s, (200.0, 150.0), (220.0, 150.0));
        for (id, i, y) in [(ids[0], 1, 100.0), (ids[0], 2, 200.0), (ids[1], 0, 100.0), (ids[1], 3, 200.0), (ids[2], 1, 200.0)] {
            near(anchor(&s, id, i).p, (220.0, y));
        }
        assert_eq!(picked(&s, &ids), corners, "{tool}: the drag");
        assert_eq!(undo_len(&s), undo + 1, "{tool}: one undo step");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(document(&s), before, "{tool}");

        ready(&mut s);
        s.select_tool(tool, view()).unwrap();
        drag(&mut s, (190.0, 90.0), (210.0, 210.0));
        click(&mut s, (200.0, 150.0), Mods::default());
        assert_eq!(s.doc().unwrap().selection.segments.len(), shapes_picked, "{tool}: the click");
        assert!(picked(&s, &ids[2..])[0].is_empty(), "{tool}: the corner of the shape below");
    }
}

/// A drag of a curved edge whose two ends are selected in both shapes bends the pressed curve alone with
/// Direct Selection.
#[test]
fn a_curve_between_selected_corners_still_bends_alone() {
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
    s.select_tool("directSelection", view()).unwrap();
    drag(&mut s, (190.0, 90.0), (210.0, 210.0));
    assert_eq!(picked(&s, &[left, right]), [[(0, 1), (0, 2)], [(0, 0), (0, 3)]]);
    drag(&mut s, (222.5, 124.0625), (242.5, 124.0625));
    assert!(anchor(&s, right, 0).h_in.x > 245.0, "the pressed curve, in the shape above, bends");
    near(anchor(&s, right, 0).p, (200.0, 100.0));
    near(anchor(&s, left, 1).h_out, (240.0, 130.0));
    near(anchor(&s, left, 1).p, (200.0, 100.0));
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

/// A Shift-click on a selected shared corner deselects it in every shape, also when another edge of one
/// of them is picked.
#[test]
fn a_shift_click_takes_out_a_shared_corner_beside_a_picked_edge() {
    let (mut s, ids) = map();
    click(&mut s, (200.0, 100.0), Mods::default());
    assert_eq!(picked(&s, &ids), [vec![(0, 1)], vec![(0, 0)], vec![]]);
    // The edge of each square away from the corner.
    run(&mut s, "select.segments", json!({"id": ids[0], "segments": [[0, 2]], "mode": "add"}));
    run(&mut s, "select.segments", json!({"id": ids[1], "segments": [[0, 1]], "mode": "add"}));
    click(&mut s, (200.0, 100.0), Mods { shift: true, ..Mods::default() });
    let left = picked(&s, &ids);
    assert!(!left[0].contains(&(0, 1)) && !left[1].contains(&(0, 0)), "{left:?}");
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

/// So does a click whose press enters an edit first, such as a value typed in a panel.
#[test]
fn a_second_click_that_enters_an_edit_makes_no_key_anchor() {
    let (mut s, ids) = map();
    click(&mut s, (200.0, 200.0), Mods::default());
    let shown = s.shown_document();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    s.set_press_shown(shown);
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

/// Escape, a second finger that drops the press, or Undo after the release puts back the corners that an edge's drag
/// took along and leaves the selection and the current layer as they were, with Real-time Drawing on and off.
#[test]
fn a_drag_taken_back_puts_back_the_corners_it_took_along() {
    let take_back: [fn(&mut Session); 3] = [
        |s| {
            s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
        },
        |s| s.drop_tool_press(view()).unwrap(),
        |s| {
            pointer(s, PointerKind::Up, (220.0, 150.0), Mods::default());
            assert_eq!(anchors_at(s, (220.0, 200.0)), 3, "the corner below moved along");
            assert_eq!(s.doc().unwrap().selection.objects.len(), 2, "without joining the selection");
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
/// corner of that shape moves, the rest of the drag shows no message, and the next drag works again.
#[test]
fn reversing_a_joined_shape_during_the_drag_ends_it() {
    let (mut s, ids) = map();
    click(&mut s, (200.0, 150.0), Mods::default());
    pointer(&mut s, PointerKind::Down, (200.0, 150.0), Mods::default());
    pointer(&mut s, PointerKind::Drag, (220.0, 150.0), Mods::default());
    run(&mut s, "path.reverse", json!({"ids": [ids[2]]}));
    for (kind, x) in [(PointerKind::Drag, 230.0), (PointerKind::Drag, 235.0), (PointerKind::Up, 235.0)] {
        let shown = s.pointer(&PointerEvent::new(kind, x, 150.0), view()).unwrap();
        assert!(!shown.iter().any(|r| matches!(r, UiRequest::Status(_))), "{kind:?} at {x}: {shown:?}");
    }
    assert_eq!(stayed(&s, &below_reversed(ids[2]), &ids), [vec![0, 1, 2, 3], vec![0, 1, 2, 3], vec![0, 1, 2, 3, 4]]);
    drag(&mut s, (200.0, 150.0), (230.0, 150.0));
    let kept: Vec<usize> = stayed(&s, &below_reversed(ids[2]), &ids).iter().map(Vec::len).collect();
    assert_eq!(kept, [2, 2, 4], "the edge moves in both squares, and the corner at its end in the shape below");
}

/// The same while Alt is down and the drag shows a copy, which leaves the joined shapes out: letting
/// Alt go moves no other corner.
#[test]
fn reversing_a_joined_shape_while_alt_is_down_ends_the_drag() {
    let (mut s, ids, _) = map_and_square();
    let alt = Mods { alt: true, ..Mods::default() };
    pointer(&mut s, PointerKind::Down, (500.0, 440.0), Mods::default());
    pointer(&mut s, PointerKind::Drag, (510.0, 450.0), Mods::default());
    pointer(&mut s, PointerKind::Drag, (520.0, 470.0), alt);
    run(&mut s, "path.reverse", json!({"ids": [ids[2]]}));
    pointer(&mut s, PointerKind::Drag, (530.0, 480.0), Mods::default());
    pointer(&mut s, PointerKind::Up, (530.0, 480.0), Mods::default());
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
    pointer(&mut s, PointerKind::Down, (500.0, 440.0), Mods::default());
    pointer(&mut s, PointerKind::Drag, (510.0, 450.0), Mods::default());
    near(anchor(&s, ids[1], 3).p, (210.0, 210.0));
    pointer(&mut s, PointerKind::Drag, (520.0, 470.0), alt);
    pointer(&mut s, PointerKind::Up, (520.0, 470.0), alt);
    let copies = s.doc().unwrap().selection.objects.clone();
    let mut corners: Vec<_> = copies.iter().map(|id| anchor(&s, *id, 0).p).map(|p| (p.x.round(), p.y.round())).collect();
    corners.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(corners, [(120.0, 130.0), (520.0, 430.0)], "copies of the left square and the one apart");
    assert_eq!(stayed(&s, &map_and_square().0, &ids), [vec![0, 1, 2, 3], vec![0, 1, 2, 3], vec![0, 1, 2, 3, 4]]);
    near(anchor(&s, square, 0).p, (500.0, 400.0));
}

/// A drag that goes on without the Alt it had at first moves the shared corner in every shape.
#[test]
fn alt_released_during_a_drag_moves_the_shared_corner_in_every_shape() {
    let (mut s, ids, square) = map_and_square();
    pointer(&mut s, PointerKind::Down, (500.0, 440.0), Mods::default());
    pointer(&mut s, PointerKind::Drag, (510.0, 450.0), Mods { alt: true, ..Mods::default() });
    pointer(&mut s, PointerKind::Drag, (520.0, 470.0), Mods::default());
    pointer(&mut s, PointerKind::Up, (520.0, 470.0), Mods::default());
    for (id, i) in ids.into_iter().zip([2, 3, 1]) {
        near(anchor(&s, id, i).p, (220.0, 230.0));
    }
    near(anchor(&s, square, 0).p, (520.0, 430.0));
}

/// With Alt-Drag Keeps the Copy on, Alt released before the button still copies, and the neighbors stay.
#[test]
fn a_kept_copy_leaves_the_neighbors_when_alt_is_released_first() {
    let (mut s, ids, square) = map_and_square();
    run(&mut s, "prefs.set", json!({"key": "altDragKeepsCopy", "value": true}));
    let alt = Mods { alt: true, ..Mods::default() };
    pointer(&mut s, PointerKind::Down, (500.0, 440.0), Mods::default());
    pointer(&mut s, PointerKind::Drag, (510.0, 450.0), alt);
    pointer(&mut s, PointerKind::Drag, (520.0, 470.0), Mods::default());
    pointer(&mut s, PointerKind::Up, (520.0, 470.0), Mods::default());
    assert_eq!(s.doc().unwrap().selection.objects.len(), 2, "the copies are selected");
    assert_eq!(stayed(&s, &map_and_square().0, &ids), [vec![0, 1, 2, 3], vec![0, 1, 2, 3], vec![0, 1, 2, 3, 4]]);
    near(anchor(&s, square, 0).p, (500.0, 400.0));
}

const ALT: Mods = Mods { alt: true, shift: false, cmd: false, ctrl: false, space: false };
const CMD: Mods = Mods { alt: false, shift: false, cmd: true, ctrl: false, space: false };

/// How many anchors the paths of the document have at `at`.
fn anchors_at(s: &Session, at: (f64, f64)) -> usize {
    let mut found = 0;
    s.doc().unwrap().doc.walk(|n| {
        found += n.path_data().map_or(0, |p| p.anchors().filter(|(_, _, a)| a.p.distance(Point::from(at)) < 1e-6).count());
    });
    found
}

/// How many anchors each of `ids` has.
fn counts<const N: usize>(s: &Session, ids: [NodeId; N]) -> [usize; N] {
    ids.map(|id| s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().anchors().count())
}

/// A tall square and a small one whose left edge lies on a part of the tall one's right edge, from (200, 150)
/// to (200, 250).
fn tall_and_small() -> (Session, [NodeId; 2]) {
    let mut s = session();
    let tall = shape(&mut s, json!([{"x": 100, "y": 100}, {"x": 200, "y": 100}, {"x": 200, "y": 400}, {"x": 100, "y": 400}]));
    let small = shape(&mut s, json!([{"x": 200, "y": 150}, {"x": 300, "y": 150}, {"x": 300, "y": 250}, {"x": 200, "y": 250}]));
    ready(&mut s);
    (s, [tall, small])
}

/// An Alt-click on an edge adds an anchor there in every shape that has the edge, the shapes in a nested
/// group and in a compound path included, as one undo step.
#[test]
fn an_alt_click_adds_an_anchor_in_every_shape() {
    let (mut s, ids) = map();
    run(&mut s, "select.set", json!({"ids": [ids[0], ids[2]]}));
    run(&mut s, "object.group", json!({}));
    let hole = shape(&mut s, json!([{"x": 240, "y": 130}, {"x": 260, "y": 130}, {"x": 260, "y": 150}]));
    run(&mut s, "select.set", json!({"ids": [ids[1], hole]}));
    run(&mut s, "object.compoundPath.make", json!({}));
    ready(&mut s);
    let (before, undo) = (document(&s), undo_len(&s));
    click(&mut s, (200.0, 150.0), ALT);
    assert_eq!((anchors_at(&s, (200.0, 150.0)), undo_len(&s)), (2, undo + 1));
    drag(&mut s, (200.0, 150.0), (230.0, 160.0));
    assert_eq!((anchors_at(&s, (200.0, 150.0)), anchors_at(&s, (230.0, 160.0))), (0, 2), "the new anchors move together");
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(document(&s), before);
}

/// A Cmd-click on a point deletes it in every shape, as one undo step.
#[test]
fn a_cmd_click_deletes_the_anchor_in_every_shape() {
    let (mut s, ids) = map();
    let (before, undo) = (document(&s), undo_len(&s));
    click(&mut s, (200.0, 200.0), CMD);
    assert_eq!((counts(&s, ids), anchors_at(&s, (200.0, 200.0))), ([3, 3, 4], 0));
    assert_eq!((undo_len(&s), s.tool_id()), (undo + 1, "sharedPoints"));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(document(&s), before);
}

/// The clicks leave locked shapes alone.
#[test]
fn alt_and_cmd_clicks_leave_locked_shapes_alone() {
    let (mut s, ids) = map();
    run(&mut s, "layer.setProps", json!({"id": ids[1], "locked": true}));
    ready(&mut s);
    click(&mut s, (200.0, 150.0), ALT);
    assert_eq!(counts(&s, ids), [5, 4, 5]);
    click(&mut s, (200.0, 200.0), CMD);
    assert_eq!(counts(&s, ids), [4, 4, 4]);
}

/// Where there is nothing to add to or delete, the clicks change neither the document nor the selection
/// and record no undo step: on the empty canvas, on a fill, at a corner every edge there has, and with Cmd on an edge.
#[test]
fn alt_and_cmd_clicks_that_find_nothing_change_nothing() {
    let (mut s, ids) = map();
    run(&mut s, "select.anchors", json!({"id": ids[0], "anchors": [[0, 0]], "mode": "set"}));
    let (before, undo) = (document(&s), undo_len(&s));
    for (at, mods) in
        [((600.0, 600.0), ALT), ((150.0, 150.0), ALT), ((200.0, 200.0), ALT), ((600.0, 600.0), CMD), ((150.0, 150.0), CMD), ((200.0, 150.0), CMD)]
    {
        click(&mut s, at, mods);
        assert_eq!((document(&s), undo_len(&s)), (before.clone(), undo), "{at:?} {mods:?}");
        assert_eq!(picked(&s, &ids), [vec![(0, 0)], vec![], vec![]], "{at:?} {mods:?}");
    }
}

/// A click picks nothing on the empty canvas.
#[test]
fn a_click_on_the_empty_canvas_picks_nothing() {
    let (mut s, _) = map();
    click(&mut s, (200.0, 200.0), Mods::default());
    assert_eq!(s.doc().unwrap().selection.anchors.len(), 3);
    click(&mut s, (600.0, 600.0), Mods::default());
    assert!(s.doc().unwrap().selection.is_empty());
}

/// Straight edges that lie on each other for a part of their length are picked and move together.
#[test]
fn edges_that_overlap_in_part_move_together() {
    let (mut s, ids) = tall_and_small();
    let undo = undo_len(&s);
    click(&mut s, (200.0, 200.0), Mods::default());
    assert_eq!(picked(&s, &ids), [[(0, 1), (0, 2)], [(0, 0), (0, 3)]]);
    drag(&mut s, (200.0, 200.0), (220.0, 200.0));
    for (id, i, to) in [(ids[0], 1, (220.0, 100.0)), (ids[0], 2, (220.0, 400.0)), (ids[1], 0, (220.0, 150.0)), (ids[1], 3, (220.0, 250.0))] {
        near(anchor(&s, id, i).p, to);
    }
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
}

/// An Alt-click adds an anchor at the same point of edges that overlap in part. One on a corner that touches
/// the middle of another shape's edge adds the point that edge lacks.
#[test]
fn an_alt_click_adds_an_anchor_to_edges_that_overlap_in_part() {
    let (mut s, ids) = tall_and_small();
    click(&mut s, (200.0, 180.0), ALT);
    assert_eq!((counts(&s, ids), anchors_at(&s, (200.0, 180.0))), ([5, 5], 2));
    let undo = undo_len(&s);
    click(&mut s, (200.0, 250.0), ALT);
    assert_eq!((counts(&s, ids), anchors_at(&s, (200.0, 250.0))), ([6, 5], 2));
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
    // Beyond the small square, the tall one's edge is alone.
    click(&mut s, (200.0, 320.0), ALT);
    assert_eq!(counts(&s, ids), [7, 5]);
}

/// An Alt-click on a corner that touches the middle of an edge it does not run along adds the point to that edge.
#[test]
fn an_alt_click_on_a_tip_adds_an_anchor_to_the_edge_it_touches() {
    let mut s = session();
    let square = shape(&mut s, json!([{"x": 100, "y": 100}, {"x": 200, "y": 100}, {"x": 200, "y": 200}, {"x": 100, "y": 200}]));
    let tip = shape(&mut s, json!([{"x": 200, "y": 130}, {"x": 300, "y": 100}, {"x": 300, "y": 160}]));
    ready(&mut s);
    click(&mut s, (200.0, 130.0), ALT);
    assert_eq!((counts(&s, [square, tip]), anchors_at(&s, (200.0, 130.0))), ([5, 3], 2));
}

#[test]
fn an_alt_click_splits_covered_edges_but_leaves_clipped_edges_alone() {
    for on_anchor in [false, true] {
        let mut s = session();
        let square = json!([{"x": 100, "y": 100}, {"x": 200, "y": 100}, {"x": 200, "y": 200}, {"x": 100, "y": 200}]);
        let clipped = shape(&mut s, square.clone());
        let mask = shape(&mut s, json!([{"x": 90, "y": 90}, {"x": 220, "y": 90}, {"x": 220, "y": 125}, {"x": 90, "y": 125}]));
        run(&mut s, "select.set", json!({"ids": [clipped, mask]}));
        run(&mut s, "object.clippingMask.make", json!({}));
        let covered = shape(&mut s, square.clone());
        shape(&mut s, json!([{"x": 150, "y": 90}, {"x": 250, "y": 90}, {"x": 250, "y": 210}, {"x": 150, "y": 210}]));
        let front = shape(&mut s, square);
        if on_anchor {
            shape(&mut s, json!([{"x": 200, "y": 150}, {"x": 300, "y": 125}, {"x": 300, "y": 175}]));
        }
        ready(&mut s);
        click(&mut s, (200.0, 150.0), ALT);
        assert_eq!(counts(&s, [clipped, covered, front]), [4, 5, 5], "on_anchor={on_anchor}");
    }
}

/// The clicks leave a path that is a guide alone.
#[test]
fn alt_and_cmd_clicks_leave_guides_alone() {
    let mut s = session();
    let guide = shape(&mut s, json!([{"x": 100, "y": 100}, {"x": 200, "y": 100}, {"x": 200, "y": 200}]));
    run(&mut s, "view.guides.make", json!({}));
    run(&mut s, "view.guides.lock", json!({"locked": false}));
    ready(&mut s);
    let before = document(&s);
    let view = ViewInfo { guides: true, ..view() };
    for ((x, y), mods) in [((200.0, 100.0), CMD), ((150.0, 100.0), ALT)] {
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, x, y).with_mods(mods), view).unwrap();
        }
    }
    assert_eq!((document(&s), counts(&s, [guide])), (before, [3]));
}

/// Edges on one line that only touch at their ends, or that cross, are not shared.
#[test]
fn edges_that_only_touch_are_not_shared() {
    let mut s = session();
    let first = shape(&mut s, json!([{"x": 100, "y": 100}, {"x": 200, "y": 100}, {"x": 200, "y": 200}]));
    let next = shape(&mut s, json!([{"x": 200, "y": 200}, {"x": 200, "y": 300}, {"x": 300, "y": 300}]));
    let across = shape(&mut s, json!([{"x": 180, "y": 130}, {"x": 230, "y": 131}, {"x": 230, "y": 90}]));
    ready(&mut s);
    click(&mut s, (200.0, 160.0), Mods::default());
    assert_eq!(picked(&s, &[first, next, across]), [vec![(0, 1), (0, 2)], vec![], vec![]]);
}

/// A drag of a handle moves the handle at the same place in every shape, whichever way each is drawn, as one
/// undo step.
#[test]
fn a_shared_handle_moves_in_every_shape() {
    let mut s = session();
    let [left, right] = curved_edge(&mut s);
    ready(&mut s);
    click(&mut s, (200.0, 100.0), Mods::default());
    let (before, undo) = (document(&s), undo_len(&s));
    drag(&mut s, (240.0, 130.0), (260.0, 110.0));
    near(anchor(&s, left, 1).h_out, (260.0, 110.0));
    near(anchor(&s, right, 0).h_in, (260.0, 110.0));
    near(anchor(&s, left, 2).h_in, (240.0, 170.0));
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(document(&s), before);
}

#[test]
fn releasing_space_drops_the_old_shared_anchor_snap_targets() {
    let mut s = session();
    let [left, right] = curved_edge(&mut s);
    ready(&mut s);
    click(&mut s, (200.0, 100.0), Mods::default());
    let view = ViewInfo { snap_to_point: true, ..view() };
    let none = Mods::default();
    let space = Mods { space: true, ..none };
    for (kind, x, y, mods) in [
        (PointerKind::Down, 240.0, 130.0, none),
        (PointerKind::Drag, 300.0, 160.0, space),
        (PointerKind::Drag, 300.0, 160.0, none),
        (PointerKind::Drag, 201.0, 100.0, none),
        (PointerKind::Up, 201.0, 100.0, none),
    ] {
        s.pointer(&PointerEvent::new(kind, x, y).with_mods(mods), view).unwrap();
    }
    let (a, b) = (anchor(&s, left, 1), anchor(&s, right, 0));
    near(a.p, (260.0, 130.0));
    near(b.p, (260.0, 130.0));
    near(a.h_out, (201.0, 100.0));
    near(b.h_in, (201.0, 100.0));
}

/// Pick two handles on the left path. Only the second has a twin on the unselected right path.
fn two_picked_handles() -> (Session, [NodeId; 2]) {
    let mut s = session();
    let ids = curved_edge(&mut s);
    run(&mut s, "path.setHandle", json!({"id": ids[0], "anchor": 0, "x": 130, "y": 70}));
    ready(&mut s);
    run(&mut s, "prefs.set", json!({"key": "showHandlesMultipleAnchors", "value": true}));
    run(&mut s, "select.set", json!({"ids": [ids[0]]}));
    click(&mut s, (130.0, 70.0), Mods::default());
    click(&mut s, (240.0, 130.0), Mods { shift: true, ..Mods::default() });
    assert_eq!(s.doc().unwrap().selection.objects, [ids[0]]);
    (s, ids)
}

#[test]
fn dragging_picked_handles_moves_the_unpressed_handles_twin() {
    let (mut s, [left, right]) = two_picked_handles();
    drag(&mut s, (130.0, 70.0), (140.0, 90.0));
    near(anchor(&s, left, 0).h_out, (140.0, 90.0));
    near(anchor(&s, left, 1).h_out, (250.0, 150.0));
    near(anchor(&s, right, 0).h_in, (250.0, 150.0));
}

#[test]
fn a_shared_handle_stays_when_its_path_is_locked_or_hidden_during_the_drag() {
    for props in [json!({"locked": true}), json!({"visible": false})] {
        let (mut s, [left, right]) = two_picked_handles();
        let mut props = props;
        props["id"] = json!(right);
        pointer(&mut s, PointerKind::Down, (130.0, 70.0), Mods::default());
        pointer(&mut s, PointerKind::Drag, (140.0, 90.0), Mods::default());
        near(anchor(&s, right, 0).h_in, (250.0, 150.0));
        run(&mut s, "layer.setProps", props);
        near(anchor(&s, right, 0).h_in, (240.0, 130.0));
        pointer(&mut s, PointerKind::Drag, (150.0, 90.0), Mods::default());
        pointer(&mut s, PointerKind::Up, (150.0, 90.0), Mods::default());
        near(anchor(&s, left, 0).h_out, (150.0, 90.0));
        near(anchor(&s, left, 1).h_out, (260.0, 150.0));
        near(anchor(&s, right, 0).h_in, (240.0, 130.0));
        let (_, params) = s.journal.iter().rfind(|(command, _)| command == "path.moveHandles").unwrap();
        assert_eq!(params["handles"].as_array().unwrap().len(), 2);
        assert!(params["handles"].as_array().unwrap().iter().all(|h| h["id"] == left.0));
    }
}

/// Shift turns shared handles by the same steps.
#[test]
fn shift_constrains_a_shared_handle_in_every_shape() {
    let mut s = session();
    let [left, right] = curved_edge(&mut s);
    ready(&mut s);
    click(&mut s, (200.0, 100.0), Mods::default());
    let shift = Mods { shift: true, ..Mods::default() };
    pointer(&mut s, PointerKind::Down, (240.0, 130.0), Mods::default());
    pointer(&mut s, PointerKind::Drag, (250.0, 104.0), shift);
    pointer(&mut s, PointerKind::Up, (250.0, 104.0), shift);
    let h = anchor(&s, left, 1).h_out;
    assert!((h.y - 100.0).abs() < 1e-6 && h.x > 240.0, "{h:?}");
    near(anchor(&s, right, 0).h_in, h.into());
}

/// Two lines that share a whole curve stay on each other when one's anchor is smooth and the other's a corner:
/// both handles there end alike after a drag of one.
#[test]
fn a_smooth_and_a_corner_anchor_keep_a_shared_curve() {
    let mut s = session();
    let line = json!([{"x": 100, "y": 200}, {"x": 200, "y": 200, "in": [150, 150], "out": [250, 250]}, {"x": 300, "y": 200}]);
    let back = json!([{"x": 300, "y": 200}, {"x": 200, "y": 200, "in": [250, 250], "out": [150, 150]}, {"x": 100, "y": 200}]);
    let ids = [line, back].map(|a| NodeId(run(&mut s, "path.create", json!({"anchors": a}))["id"].as_u64().unwrap()));
    for smooth in [0, 1] {
        for (i, id) in ids.into_iter().enumerate() {
            let out = if i == 0 { [250, 250] } else { [150, 150] };
            let kind = if i == smooth { "link" } else { "independent" };
            run(&mut s, "path.setHandle", json!({"id": id, "anchor": 1, "which": "out", "x": out[0], "y": out[1], kind: true}));
        }
        let undo = undo_len(&s);
        let with = json!([{"id": ids[1], "anchor": 1, "which": "in"}]);
        run(&mut s, "path.setHandle", json!({"id": ids[0], "anchor": 1, "which": "out", "x": 270, "y": 200, "with": with}));
        let (a, b) = (anchor(&s, ids[0], 1), anchor(&s, ids[1], 1));
        near(a.h_out, (270.0, 200.0));
        near(b.h_in, (270.0, 200.0));
        near(b.h_out, a.h_in.into());
        assert_eq!((a.kind, undo_len(&s)), (b.kind, undo + 1), "one undo step");
        run(&mut s, "edit.undo", json!({}));

        // The same with a handle elsewhere that moves too.
        let handles = json!([
            {"id": ids[1], "anchor": 1, "which": "in"},
            {"id": ids[0], "anchor": 1, "which": "out"},
            {"id": ids[0], "anchor": 0, "which": "out"},
        ]);
        run(&mut s, "path.moveHandles", json!({"handles": handles, "dx": 20, "dy": -50, "shared": true}));
        let (a, b) = (anchor(&s, ids[0], 1), anchor(&s, ids[1], 1));
        near(a.h_out, (270.0, 200.0));
        near(b.h_in, (270.0, 200.0));
        near(b.h_out, a.h_in.into());
        near(anchor(&s, ids[0], 0).h_out, (120.0, 150.0));
        assert_eq!((a.kind, undo_len(&s)), (b.kind, undo + 1), "one undo step");
        run(&mut s, "edit.undo", json!({}));
    }
}

/// Handles of two anchors apart that end at the same places move together, but the other handle stays.
#[test]
fn set_handle_leaves_the_other_handle_of_an_anchor_elsewhere() {
    let mut s = session();
    let line = |y: i32| json!([{"x": 100, "y": 200}, {"x": 200, "y": y, "in": [150, 150], "out": [250, 250]}, {"x": 300, "y": 200}]);
    let ids = [200, 220].map(|y| NodeId(run(&mut s, "path.create", json!({"anchors": line(y)}))["id"].as_u64().unwrap()));
    run(&mut s, "path.setHandle", json!({"id": ids[0], "anchor": 1, "which": "out", "x": 250, "y": 250, "link": true}));
    let kind = anchor(&s, ids[1], 1).kind;
    let with = json!([{"id": ids[1], "anchor": 1, "which": "out"}]);
    run(&mut s, "path.setHandle", json!({"id": ids[0], "anchor": 1, "which": "out", "x": 270, "y": 200, "with": with}));
    let b = anchor(&s, ids[1], 1);
    near(b.h_out, (270.0, 200.0));
    assert_eq!(b.kind, kind);
    assert!(b.h_in.distance(anchor(&s, ids[0], 1).h_in) > 1.0, "{b:?}");
}

#[test]
fn set_handle_places_both_listed_sides_at_the_destination() {
    let mut s = session();
    let [primary, joined] = [false, true].map(|smooth| {
        let line = json!([{"x": 100, "y": 200}, {"x": 200, "y": 200, "in": [150, 150], "out": [250, 250], "smooth": smooth}, {"x": 300, "y": 200}]);
        NodeId(run(&mut s, "path.create", json!({"anchors": line}))["id"].as_u64().unwrap())
    });
    let with = json!([{"id": joined, "anchor": 1, "which": "in"}, {"id": joined, "anchor": 1, "which": "out"}]);
    let undo = undo_len(&s);
    for link in [false, true] {
        run(&mut s, "path.setHandle", json!({"id": primary, "anchor": 1, "which": "out", "x": 270, "y": 200, "link": link, "with": with}));
        let a = anchor(&s, joined, 1);
        near(a.h_in, (270.0, 200.0));
        near(a.h_out, (270.0, 200.0));
        assert_eq!(a.kind, craft_geom::AnchorKind::Corner);
        assert_eq!(undo_len(&s), undo + 1);
        run(&mut s, "edit.undo", json!({}));
    }
}

/// Bad shared edits leave the document unchanged, and a handle put where it is records no undo step.
#[test]
fn set_handle_remove_and_insert_anchor_refuse_a_bad_with() {
    let mut s = session();
    let ids = curved_edge(&mut s);
    let locked = shape(&mut s, json!([{"x": 400, "y": 100}, {"x": 500, "y": 100}, {"x": 500, "y": 200}]));
    run(&mut s, "layer.setProps", json!({"id": locked, "locked": true}));
    let (before, undo) = (document(&s), undo_len(&s));
    let handle = |with: Value| json!({"id": ids[0], "anchor": 1, "which": "out", "x": 260, "y": 110, "with": with});
    let remove = |with: Value| json!({"id": ids[0], "anchor": 1, "with": with});
    let insert = |with: Value| json!({"id": ids[0], "segment": 1, "t": 0.5, "with": with});
    let mut bad_side = handle(json!([{"id": ids[1], "anchor": 0, "which": "in"}]));
    bad_side["which"] = json!("side");
    let mut bad_t = insert(json!([{"id": ids[1], "segment": 3}]));
    bad_t["t"] = json!(1.5);
    for (command, p, message) in [
        ("path.setHandle", bad_side, "`which` must be"),
        ("path.setHandle", handle(json!([{"id": ids[1], "which": "in"}])), "with[0]: missing anchor"),
        ("path.setHandle", handle(json!([{"id": ids[1], "anchor": 9, "which": "in"}])), "with[0]: no such anchor"),
        ("path.setHandle", handle(json!([{"id": ids[1], "anchor": 0}])), "with[0]: `which`"),
        ("path.setHandle", handle(json!([{"id": locked, "anchor": 0, "which": "in"}])), "is locked, hidden"),
        ("path.setHandle", handle(json!([{"id": ids[1], "anchor": 0, "which": "in", "x": 3}])), "unknown parameter `with[0].x`"),
        ("path.removeAnchor", remove(json!([{"id": ids[1], "anchors": [[0, 9]]}])), "with[0]: no such anchor"),
        ("path.removeAnchor", remove(json!([{"id": ids[1]}])), "`anchors` must be an array"),
        ("path.removeAnchor", remove(json!([{"id": locked, "anchors": [[0, 0]]}])), "is locked, hidden"),
        ("path.insertAnchor", bad_t, "`t` must be from 0 to 1, not 1.5"),
        ("path.insertAnchor", insert(json!([{"id": ids[1], "segment": 3, "t": 1.5}])), "with[0]: `t` must be"),
        ("path.insertAnchor", insert(json!([{"id": ids[1], "segment": 3, "t": 0.5, "reversed": true}])), "with[0]: `t` and `reversed`"),
        ("path.insertAnchor", insert(json!([{"id": ids[1]}])), "with[0]: missing segment"),
    ] {
        let error = s.execute(command, &p).unwrap_err().to_string();
        assert!(error.contains(message), "{p}: {error}");
        assert_eq!((document(&s), undo_len(&s)), (before.clone(), undo), "{p}");
    }
    let still = json!({"id": ids[0], "anchor": 1, "which": "out", "x": 240, "y": 130, "with": [{"id": ids[1], "anchor": 0, "which": "in"}]});
    run(&mut s, "path.setHandle", still);
    assert_eq!((document(&s), undo_len(&s)), (before, undo));
}

#[test]
fn proportional_set_handle_rolls_back_when_a_listed_handle_is_retracted() {
    let mut s = session();
    let [left, right] = curved_edge(&mut s);
    run(&mut s, "select.anchors", json!({"id": left, "anchors": [[0, 1]]}));
    let mut params = json!({"id": left, "anchor": 1, "which": "out", "x": 280, "y": 160, "proportional": true});
    run(&mut s, "path.setHandle", params.clone());
    near(anchor(&s, left, 1).h_out, (280.0, 160.0));
    run(&mut s, "edit.undo", json!({}));
    let before = document(&s);
    let selection = s.doc().unwrap().selection.clone();
    let undo = undo_len(&s);
    let redo = s.doc().unwrap().history.redo.len();
    assert!(!anchor(&s, right, 1).has_in());
    params["with"] = json!([{"id": right, "anchor": 1, "which": "in"}]);
    let error = s.execute("path.setHandle", &params).unwrap_err().to_string();
    assert!(error.contains("`proportional` scales a handle that has a length"), "{error}");
    assert_eq!(document(&s), before);
    assert_eq!(s.doc().unwrap().selection, selection);
    assert_eq!((undo_len(&s), s.doc().unwrap().history.redo.len()), (undo, redo));
}

/// `path.removeAnchor` removes every listed anchor of a path once, whatever their order.
#[test]
fn remove_anchor_removes_the_anchors_listed_with_it() {
    let (mut s, ids) = map();
    let with = json!([{"id": ids[2], "anchors": [[0, 3], [0, 1], [0, 1]]}, {"id": ids[0], "anchors": [[0, 2]]}]);
    let gone = run(&mut s, "path.removeAnchor", json!({"id": ids[0], "anchor": 2, "with": with}));
    assert_eq!((counts(&s, ids), gone["removedObject"].as_bool()), ([3, 4, 3], Some(false)));
    near(anchor(&s, ids[2], 1).p, (300.0, 200.0));
    near(anchor(&s, ids[2], 2).p, (100.0, 300.0));
}

/// `select.sharedPoints` selects the anchors or the segments a click there picks; Delete and Set Corners then
/// edit all of them, each as one undo step.
#[test]
fn select_shared_points_picks_the_set_for_delete_and_corners() {
    let (mut s, ids) = map();
    let undo = undo_len(&s);
    let found = run(&mut s, "select.sharedPoints", json!({"x": 200.4, "y": 200}));
    let item = |id: NodeId, i: usize| json!({"id": id, "anchors": [[0, i]]});
    assert_eq!(found, json!({"anchors": [item(ids[0], 2), item(ids[1], 3), item(ids[2], 1)]}));
    assert_eq!((picked(&s, &ids), undo_len(&s)), (vec![vec![(0, 2)], vec![(0, 3)], vec![(0, 1)]], undo));

    // The corner of the shape below is straight, so two of the three can be rounded.
    let cut = run(&mut s, "addon.pathtools.cornerSet", json!({"radius": 10}));
    assert_eq!((cut["corners"].as_u64(), undo_len(&s)), (Some(2), undo + 1));
    run(&mut s, "edit.undo", json!({}));

    run(&mut s, "select.sharedPoints", json!({"x": 200, "y": 200}));
    run(&mut s, "edit.clear", json!({}));
    assert_eq!((anchors_at(&s, (200.0, 200.0)), undo_len(&s)), (0, undo + 1));
    run(&mut s, "edit.undo", json!({}));

    let found = run(&mut s, "select.sharedPoints", json!({"x": 200, "y": 150}));
    assert_eq!(found, json!({"segments": [{"id": ids[0], "segments": [[0, 1]]}, {"id": ids[1], "segments": [[0, 3]]}]}));
    run(&mut s, "select.sharedPoints", json!({"x": 100, "y": 300, "mode": "add"}));
    assert_eq!(picked(&s, &ids), [vec![(0, 1), (0, 2)], vec![(0, 0), (0, 3)], vec![(0, 4)]]);
}

#[test]
fn select_shared_points_add_keeps_a_whole_path_selected() {
    let (mut s, [left, right, _]) = map();
    run(&mut s, "select.set", json!({"ids": [left]}));
    run(&mut s, "select.sharedPoints", json!({"x": 200, "y": 150, "mode": "add"}));
    let sel = &s.doc().unwrap().selection;
    assert_eq!(sel.whole(), [left]);
    assert!(!sel.segments.contains_key(&left));
    assert_eq!(sel.segments.get(&right), Some(&[(0, 3)].into()));
    assert_eq!(picked(&s, &[left, right]), [vec![], vec![(0, 0), (0, 3)]]);
}

/// `select.sharedPoints` passes over an anchor that a clipping mask hides.
#[test]
fn select_shared_points_passes_over_a_masked_anchor() {
    let mut s = session();
    let masked = shape(&mut s, json!([{"x": 100, "y": 100}, {"x": 201, "y": 150}, {"x": 100, "y": 200}]));
    let mask = shape(&mut s, json!([{"x": 90, "y": 90}, {"x": 150, "y": 90}, {"x": 150, "y": 210}, {"x": 90, "y": 210}]));
    run(&mut s, "select.set", json!({"ids": [masked, mask]}));
    run(&mut s, "object.clippingMask.make", json!({}));
    let square = shape(&mut s, json!([{"x": 200, "y": 100}, {"x": 300, "y": 100}, {"x": 300, "y": 200}, {"x": 200, "y": 200}]));
    let found = run(&mut s, "select.sharedPoints", json!({"x": 200.5, "y": 150}));
    assert_eq!(found, json!({"segments": [{"id": square, "segments": [[0, 3]]}]}));
}

#[test]
fn select_shared_points_omits_coincident_anchors_hidden_by_a_mask() {
    let (mut s, [left, right, below]) = map();
    let mask = shape(&mut s, json!([{"x": 90, "y": 210}, {"x": 310, "y": 210}, {"x": 310, "y": 310}, {"x": 90, "y": 310}]));
    run(&mut s, "select.set", json!({"ids": [below, mask]}));
    run(&mut s, "object.clippingMask.make", json!({}));
    ready(&mut s);
    let found = run(&mut s, "select.sharedPoints", json!({"x": 200, "y": 200}));
    assert_eq!(found, json!({"anchors": [{"id": left, "anchors": [[0, 2]]}, {"id": right, "anchors": [[0, 3]]}]}));
    assert_eq!(picked(&s, &[left, right, below]), [vec![(0, 2)], vec![(0, 3)], vec![]]);
}

#[test]
fn cmd_click_leaves_coincident_anchors_hidden_by_a_mask() {
    let mut s = session();
    let masked = shape(&mut s, json!([{"x": 100, "y": 100}, {"x": 201, "y": 150}, {"x": 100, "y": 200}]));
    let mask = shape(&mut s, json!([{"x": 90, "y": 90}, {"x": 150, "y": 90}, {"x": 150, "y": 210}, {"x": 90, "y": 210}]));
    run(&mut s, "select.set", json!({"ids": [masked, mask]}));
    run(&mut s, "object.clippingMask.make", json!({}));
    let corners = json!([{"x": 201, "y": 150}, {"x": 300, "y": 100}, {"x": 350, "y": 200}, {"x": 201, "y": 200}]);
    let covered = shape(&mut s, corners.clone());
    let front = shape(&mut s, corners);
    ready(&mut s);

    let ids = [masked, covered, front];
    let [hidden_count, covered_count, front_count] = counts(&s, ids);
    click(&mut s, (201.0, 150.0), CMD);
    assert_eq!(counts(&s, ids), [hidden_count, covered_count - 1, front_count - 1]);
}

/// The shapes of [`curved_edge`], the right one behind the left one and in a clipping mask with the corners `mask`.
fn curved_edge_in_a_mask(s: &mut Session, mask: Value) -> [NodeId; 2] {
    let right = shape(
        s,
        json!([{"x": 200, "y": 100, "in": [240, 130]}, {"x": 300, "y": 100}, {"x": 300, "y": 200}, {"x": 200, "y": 200, "out": [240, 170]}]),
    );
    let mask = shape(s, mask);
    run(s, "select.set", json!({"ids": [right, mask]}));
    run(s, "object.clippingMask.make", json!({}));
    let left = shape(
        s,
        json!([{"x": 100, "y": 100}, {"x": 200, "y": 100, "out": [240, 130]}, {"x": 200, "y": 200, "in": [240, 170]}, {"x": 100, "y": 200}]),
    );
    [left, right]
}

/// A mask that hides the shared edge, and one that shows it and hides the right shape's far corners.
fn masks() -> [Value; 2] {
    [(250, 310), (190, 270)].map(|(x0, x1)| json!([{"x": x0, "y": 90}, {"x": x1, "y": 90}, {"x": x1, "y": 210}, {"x": x0, "y": 210}]))
}

#[test]
fn select_shared_points_omits_overlapping_segments_hidden_by_a_mask() {
    let [hides, shows] = masks();
    for (mask, shared) in [(hides, false), (shows, true)] {
        let mut s = session();
        let [left, right] = curved_edge_in_a_mask(&mut s, mask);
        run(&mut s, "select.none", json!({}));
        let found = run(&mut s, "select.sharedPoints", json!({"x": 230, "y": 150, "tolerance": 5}));
        let mut expected = vec![json!({"id": left, "segments": [[0, 1]]})];
        if shared {
            expected.insert(0, json!({"id": right, "segments": [[0, 3]]}));
        }
        assert_eq!(found, json!({"segments": expected}), "shared={shared}");
    }
}

/// A straight edge that shows only past the stretch it shares is not selected with it.
#[test]
fn select_shared_points_omits_a_longer_edge_that_shows_elsewhere() {
    let mut s = session();
    let long = shape(&mut s, json!([{"x": 200, "y": 100}, {"x": 300, "y": 100}, {"x": 300, "y": 300}, {"x": 200, "y": 300}]));
    let mask = shape(&mut s, json!([{"x": 190, "y": 220}, {"x": 310, "y": 220}, {"x": 310, "y": 310}, {"x": 190, "y": 310}]));
    run(&mut s, "select.set", json!({"ids": [long, mask]}));
    run(&mut s, "object.clippingMask.make", json!({}));
    let short = shape(&mut s, json!([{"x": 100, "y": 100}, {"x": 200, "y": 100}, {"x": 200, "y": 200}, {"x": 100, "y": 200}]));
    run(&mut s, "select.none", json!({}));
    let found = run(&mut s, "select.sharedPoints", json!({"x": 200, "y": 150}));
    assert_eq!(found, json!({"segments": [{"id": short, "segments": [[0, 1]]}]}));
}

/// Two edges on each other of which the masks show different halves share nothing that shows.
#[test]
fn select_shared_points_omits_an_edge_whose_visible_part_is_elsewhere() {
    let mut s = session();
    let mut masked = |corners: Value, (y0, y1): (i32, i32)| {
        let id = shape(&mut s, corners);
        let mask = shape(&mut s, json!([{"x": 90, "y": y0}, {"x": 310, "y": y0}, {"x": 310, "y": y1}, {"x": 90, "y": y1}]));
        run(&mut s, "select.set", json!({"ids": [id, mask]}));
        run(&mut s, "object.clippingMask.make", json!({}));
        id
    };
    let upper = masked(json!([{"x": 100, "y": 100}, {"x": 200, "y": 100}, {"x": 200, "y": 200}, {"x": 100, "y": 200}]), (90, 140));
    let lower = masked(json!([{"x": 200, "y": 100}, {"x": 300, "y": 100}, {"x": 300, "y": 200}, {"x": 200, "y": 200}]), (160, 210));
    for (y, id, segment) in [(120, upper, 1), (180, lower, 3)] {
        run(&mut s, "select.none", json!({}));
        let found = run(&mut s, "select.sharedPoints", json!({"x": 200, "y": y}));
        assert_eq!(found, json!({"segments": [{"id": id, "segments": [[0, segment]]}]}), "at y {y}");
    }
}

/// A drag of a handle leaves the same handle of an anchor that a clipping mask hides.
#[test]
fn a_handle_drag_leaves_a_handle_hidden_by_a_mask() {
    let [hides, shows] = masks();
    for (mask, expected) in [(hides, (240.0, 130.0)), (shows, (250.0, 120.0))] {
        let mut s = session();
        let [left, right] = curved_edge_in_a_mask(&mut s, mask);
        ready(&mut s);
        run(&mut s, "select.anchors", json!({"id": left, "anchors": [[0, 1]]}));
        drag(&mut s, (240.0, 130.0), (250.0, 120.0));
        near(anchor(&s, left, 1).h_out, (250.0, 120.0));
        near(anchor(&s, right, 0).h_in, expected);
    }
}

/// A dragged handle does not snap to a corner that a clipping mask hides on a shape whose handle moves with it.
#[test]
fn a_shared_handle_does_not_snap_to_a_masked_corner() {
    let [_, mask] = masks();
    let mut s = session();
    let [left, right] = curved_edge_in_a_mask(&mut s, mask);
    ready(&mut s);
    run(&mut s, "select.anchors", json!({"id": left, "anchors": [[0, 1]]}));
    let view = ViewInfo { snap_to_point: true, ..view() };
    for (kind, x, y) in [(PointerKind::Down, 240.0, 130.0), (PointerKind::Drag, 300.5, 101.0), (PointerKind::Up, 300.5, 101.0)] {
        s.pointer(&PointerEvent::new(kind, x, y), view).unwrap();
    }
    near(anchor(&s, left, 1).h_out, (300.5, 101.0));
    near(anchor(&s, right, 0).h_in, (300.5, 101.0));
}

/// With Arrow Keys Move Selected Handles on, an arrow key moves the same handle of the other shape too, also after a
/// press put both on their anchors.
#[test]
fn an_arrow_key_moves_a_picked_handle_in_every_shape() {
    let mut s = session();
    let [left, right] = curved_edge(&mut s);
    for (key, value) in [("keyboardIncrement", json!(10)), ("arrowKeysMoveHandles", json!(true)), ("showHandlesMultipleAnchors", json!(true))] {
        run(&mut s, "prefs.set", json!({"key": key, "value": value}));
    }
    ready(&mut s);
    run(&mut s, "select.set", json!({"ids": [left]}));
    click(&mut s, (240.0, 130.0), Mods::default());
    let keys = [ToolKey::Left; 4].into_iter().chain([ToolKey::Up; 3]).chain([ToolKey::Right]);
    let mut at = Point::new(240.0, 130.0);
    for key in keys {
        at += match key {
            ToolKey::Left => craft_geom::Vec2::new(-10.0, 0.0),
            ToolKey::Up => craft_geom::Vec2::new(0.0, -10.0),
            _ => craft_geom::Vec2::new(10.0, 0.0),
        };
        let undo = undo_len(&s);
        s.tool_key(key, Mods::default(), view()).unwrap();
        near(anchor(&s, left, 1).h_out, at.into());
        near(anchor(&s, right, 0).h_in, at.into());
        assert_eq!(undo_len(&s), undo + 1, "one undo step at {at:?}");
    }
    near(at, (210.0, 100.0));
}

/// Two coincident anchors whose incoming handles are both on the anchor stay alike when that handle is pulled out, also
/// when one is smooth and the other a corner.
#[test]
fn a_smooth_and_a_corner_anchor_with_a_retracted_handle_stay_alike() {
    let line = |smooth: bool| json!([{"x": 100, "y": 200}, {"x": 200, "y": 200, "out": [250, 250], "smooth": smooth}, {"x": 300, "y": 200}]);
    for primary in [0, 1] {
        for command in ["path.setHandle", "path.moveHandles"] {
            let mut s = session();
            let ids = [true, false].map(|smooth| NodeId(run(&mut s, "path.create", json!({"anchors": line(smooth)}))["id"].as_u64().unwrap()));
            let handle = |id: NodeId| json!({"id": id, "anchor": 1, "which": "in"});
            let params = if command == "path.setHandle" {
                json!({"id": ids[primary], "anchor": 1, "which": "in", "x": 150, "y": 180, "with": [handle(ids[1 - primary])]})
            } else {
                json!({"handles": [handle(ids[primary]), handle(ids[1 - primary])], "dx": -50, "dy": -20, "shared": true})
            };
            run(&mut s, command, params);
            let (a, b) = (anchor(&s, ids[0], 1), anchor(&s, ids[1], 1));
            near(a.h_in, (150.0, 180.0));
            near(b.h_in, (150.0, 180.0));
            near(b.h_out, a.h_out.into());
            assert_eq!(a.kind, b.kind, "{command}, primary {primary}");
        }
    }
}

/// A preview of shared handles leaves a locked path out, and refuses an anchor that path does not have and locked type
/// on a path.
#[test]
fn a_shared_handle_preview_refuses_an_unknown_anchor_of_a_locked_path() {
    let mut s = session();
    let [left, right] = curved_edge(&mut s);
    let line = run(&mut s, "path.create", json!({"anchors": [{"x": 400, "y": 400}, {"x": 600, "y": 400}]}))["id"].clone();
    let text = run(&mut s, "text.createInPath", json!({"path": line, "mode": "onPath", "text": "Along", "size": 12}))["id"].as_u64().unwrap();
    for id in [right, NodeId(text)] {
        run(&mut s, "layer.setProps", json!({"id": id, "locked": true}));
    }
    let before = document(&s);
    let params = |id: NodeId, anchor: usize| {
        let handles = json!([{"id": left, "anchor": 1, "which": "out"}, {"id": id, "anchor": anchor, "which": "in"}]);
        json!({"handles": handles, "dx": 10, "dy": 20, "shared": true})
    };
    s.begin_interaction("Reshape").unwrap();
    for (id, anchor) in [(right, 999), (NodeId(text), 0)] {
        s.preview("path.moveHandles", &params(id, anchor)).unwrap_err();
        assert_eq!(document(&s), before, "anchor {anchor} of {id:?}");
    }
    s.preview("path.moveHandles", &params(right, 0)).unwrap();
    near(anchor(&s, left, 1).h_out, (250.0, 150.0));
    near(anchor(&s, right, 0).h_in, (240.0, 130.0));
    s.commit_interaction().unwrap();
}

/// A preview whose shared handles are all on locked paths changes nothing, and still refuses what the command
/// refuses.
#[test]
fn a_shared_handle_preview_of_locked_paths_alone_refuses_bad_params() {
    let mut s = session();
    let [_, right] = curved_edge(&mut s);
    run(&mut s, "layer.setProps", json!({"id": right, "locked": true}));
    let before = document(&s);
    let params = json!({"handles": [{"id": right, "anchor": 0, "which": "in"}], "dx": 10, "dy": 20, "shared": true});
    s.begin_interaction("Reshape").unwrap();
    let follow = |anchor: usize| json!([{"id": right, "anchors": [[0, anchor]]}]);
    for (key, bad) in [
        ("dx", json!("bad")),
        ("dy", Value::Null),
        ("dx", json!(1e12)),
        ("independent", json!(3)),
        ("drawn", json!("maybe")),
        ("follow", follow(999)),
    ] {
        let mut wrong = params.clone();
        wrong[key] = bad;
        s.preview("path.moveHandles", &wrong).unwrap_err();
        assert_eq!(document(&s), before, "{key}: {}", wrong[key]);
    }
    s.preview("path.moveHandles", &params).unwrap();
    assert_eq!(document(&s), before);
    // An anchor of the locked path that would follow stays too.
    let mut followed = params.clone();
    followed["follow"] = follow(1);
    s.preview("path.moveHandles", &followed).unwrap();
    assert_eq!(document(&s), before);
    s.commit_interaction().unwrap();
}

/// An arrow key moves a visible corner, edge or curve without what lies on it where a clipping mask hides that.
#[test]
fn an_arrow_key_leaves_what_a_mask_hides() {
    let corners = |s: &Session, id: NodeId| [0, 1, 2, 3].map(|i| anchor(s, id, i));
    let mask = json!([{"x": 250, "y": 90}, {"x": 310, "y": 90}, {"x": 310, "y": 210}, {"x": 250, "y": 210}]);
    // The left shape's corner at the top of the edge, and the curved edge itself.
    for (at, moved) in [((200.0, 100.0), (205.0, 100.0)), ((222.5, 124.0625), (200.0, 100.0))] {
        let mut s = session();
        let [left, right] = curved_edge_in_a_mask(&mut s, mask.clone());
        ready(&mut s);
        click(&mut s, at, Mods::default());
        let hidden = corners(&s, right);
        nudge(&mut s, 5.0);
        near(anchor(&s, left, 1).p, moved);
        assert!(anchor(&s, left, 1).h_out.x > 240.5, "the visible shape changes: {:?}", anchor(&s, left, 1));
        assert_eq!(corners(&s, right), hidden, "{at:?}");
    }
}

/// An edge and an anchor that a clipping mask hides stay when the visible edge or corner they lie on is dragged.
#[test]
fn what_a_mask_hides_stays_when_the_edge_or_corner_under_it_moves() {
    let edge = ((200.0, 150.0), (220.0, 150.0), [(220.0, 100.0), (220.0, 200.0)]);
    let corner = ((200.0, 100.0), (210.0, 80.0), [(210.0, 80.0), (200.0, 200.0)]);
    for (from, to, moved) in [edge, corner] {
        let mut s = session();
        let hidden = shape(&mut s, json!([{"x": 200, "y": 100}, {"x": 300, "y": 100}, {"x": 300, "y": 300}, {"x": 200, "y": 300}]));
        let mask = shape(&mut s, json!([{"x": 190, "y": 220}, {"x": 310, "y": 220}, {"x": 310, "y": 310}, {"x": 190, "y": 310}]));
        run(&mut s, "select.set", json!({"ids": [hidden, mask]}));
        run(&mut s, "object.clippingMask.make", json!({}));
        let shown = shape(&mut s, json!([{"x": 100, "y": 100}, {"x": 200, "y": 100}, {"x": 200, "y": 200}, {"x": 100, "y": 200}]));
        ready(&mut s);
        drag(&mut s, from, to);
        for (i, at) in [1, 2].into_iter().zip(moved) {
            near(anchor(&s, shown, i).p, at);
        }
        for (i, at) in [(200.0, 100.0), (300.0, 100.0), (300.0, 300.0), (200.0, 300.0)].into_iter().enumerate() {
            near(anchor(&s, hidden, i).p, at);
        }
    }
}

/// `path.removeAnchor` leaves a path listed with no anchors alone, a single point included.
#[test]
fn remove_anchor_leaves_a_path_listed_with_no_anchors() {
    let (mut s, ids) = map();
    let dot = NodeId(run(&mut s, "path.create", json!({"anchors": [{"x": 500, "y": 500}]}))["id"].as_u64().unwrap());
    run(&mut s, "path.removeAnchor", json!({"id": ids[0], "anchor": 0, "with": [{"id": dot, "anchors": []}]}));
    assert_eq!((counts(&s, [ids[0], dot]), s.doc().unwrap().selection.contains(dot)), ([3, 1], true));
}

/// `select.sharedPoints` with nothing near, or with a bad parameter, is an error that keeps the selection.
#[test]
fn select_shared_points_that_finds_nothing_keeps_the_selection() {
    let (mut s, ids) = map();
    run(&mut s, "select.sharedPoints", json!({"x": 100, "y": 100}));
    for (p, message) in [
        (json!({"x": 600, "y": 600}), "no anchor or segment"),
        (json!({"x": 200, "y": 98, "tolerance": 1.5}), "no anchor or segment"),
        (json!({"x": 200, "y": 200, "tolerance": -1}), "`tolerance`"),
        (json!({"x": 200, "y": 200, "mode": "toggle"}), "mode"),
        (json!({"x": 200}), "y"),
    ] {
        let error = s.execute("select.sharedPoints", &p).unwrap_err().to_string();
        assert!(error.contains(message), "{p}: {error}");
        assert_eq!(picked(&s, &ids), [vec![(0, 0)], vec![], vec![]], "{p}");
    }
}

/// Two squares whose shared edge, from (200, 100) to (200, 200), bulges right, drawn in opposite
/// directions: segment 1 of the left one, segment 3 of the right one.
fn curved_edge(s: &mut Session) -> [NodeId; 2] {
    let left = shape(
        s,
        json!([{"x": 100, "y": 100}, {"x": 200, "y": 100, "out": [240, 130]}, {"x": 200, "y": 200, "in": [240, 170]}, {"x": 100, "y": 200}]),
    );
    let right = shape(
        s,
        json!([{"x": 200, "y": 100, "in": [240, 130]}, {"x": 300, "y": 100}, {"x": 300, "y": 200}, {"x": 200, "y": 200, "out": [240, 170]}]),
    );
    [left, right]
}

/// A bend that takes a listed path past the canvas limit is refused, and nothing changes.
#[test]
fn a_bend_of_a_listed_path_past_the_canvas_is_refused() {
    let mut s = session();
    let near_zero = shape(&mut s, json!([{"x": 100, "y": 100}, {"x": 200, "y": 100}, {"x": 200, "y": 200}]));
    let edge = 3_999_999;
    let far = shape(&mut s, json!([{"x": 100, "y": edge}, {"x": 200, "y": edge}, {"x": 150, "y": edge - 100}]));
    run(&mut s, "select.none", json!({}));
    let before = document(&s);
    let error = s
        .execute("path.reshapeSegment", &json!({"id": near_zero, "segment": 0, "dx": 0, "dy": 20, "with": [{"id": far, "segment": 0}]}))
        .unwrap_err()
        .to_string();
    assert!(error.contains("exceed the canvas"), "{error}");
    assert_eq!(document(&s), before);
}

/// An arrow key that would bend a listed curve past the canvas limit is refused, and nothing changes.
#[test]
fn a_nudge_that_bends_a_listed_curve_past_the_canvas_is_refused() {
    let mut s = session();
    let near_zero = shape(&mut s, json!([{"x": 100, "y": 100}, {"x": 200, "y": 100}, {"x": 200, "y": 200}]));
    // The curve reaches 7.5 pt below its ends, and 20 pt more after the bend.
    let y = 3_999_980;
    let far = shape(&mut s, json!([{"x": 100, "y": y, "out": [100, y + 10]}, {"x": 200, "y": y, "in": [200, y + 10]}, {"x": 150, "y": y - 100}]));
    run(&mut s, "select.none", json!({}));
    run(&mut s, "select.anchorsMany", json!({"items": [{"id": near_zero, "anchors": [[0, 0]]}]}));
    let (before, undo) = (document(&s), undo_len(&s));
    let nudge = json!({"dx": 0, "dy": 20, "with": [{"id": far, "segments": [[0, 0]]}]});
    let error = s.execute("object.nudge", &nudge).unwrap_err().to_string();
    assert!(error.contains("exceed the canvas"), "{error}");
    assert_eq!((document(&s), undo_len(&s)), (before, undo));
}

/// A double-click on a shared edge.
fn double_click(s: &mut Session, at: (f64, f64)) {
    click(s, at, Mods::default());
    click(s, at, Mods::default());
    pointer(s, PointerKind::DoubleClick, at, Mods::default());
}

/// With Double-Click Adds Anchor Points on, a double-click on an edge two shapes share adds one point
/// to both, as one undo step, and a drag of it leaves no gap.
#[test]
fn a_double_click_adds_the_point_to_every_shape_that_shares_the_edge() {
    let mut s = session();
    let ids = curved_edge(&mut s);
    ready(&mut s);
    run(&mut s, "prefs.set", json!({"key": "doubleClickAddsAnchorPoints", "value": true}));
    let (before, undo) = (document(&s), undo_len(&s));
    // A quarter of the way along the edge from (200, 100).
    double_click(&mut s, (222.5, 124.0625));
    assert_eq!(picked(&s, &ids), [[(0, 2)], [(0, 4)]]);
    let (a, b) = (anchor(&s, ids[0], 2), anchor(&s, ids[1], 4));
    near(a.p, b.p.into());
    near(a.h_in, b.h_out.into());
    near(a.h_out, b.h_in.into());
    assert!(a.p.distance(Point::new(222.5, 124.0625)) < 0.5, "{a:?}");
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
    drag(&mut s, a.p.into(), (250.0, 130.0));
    near(anchor(&s, ids[0], 2).p, anchor(&s, ids[1], 4).p.into());
    assert!(anchor(&s, ids[0], 2).p.distance(a.p) > 20.0);
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(document(&s), before);
}

/// `path.insertAnchor` splits each listed segment once, two of one path too, and selects what it adds.
#[test]
fn insert_anchor_splits_the_segments_listed_with_it() {
    let (mut s, ids) = map();
    let undo = undo_len(&s);
    let with = json!([{"id": ids[1], "segment": 3, "reversed": true}, {"id": ids[1], "segment": 0}, {"id": ids[1], "segment": 0}, {"id": ids[0], "segment": 1}]);
    let added = run(&mut s, "path.insertAnchor", json!({"id": ids[0], "segment": 1, "t": 0.25, "selectAnchor": true, "with": with}));
    assert_eq!(added["anchor"], 2);
    assert_eq!(picked(&s, &ids[..2]), [vec![(0, 2)], vec![(0, 1), (0, 5)]]);
    // A straight edge's handles are at its ends, so a quarter of its parameter is 15.625% of its length.
    near(anchor(&s, ids[0], 2).p, (200.0, 115.625));
    near(anchor(&s, ids[1], 1).p, (215.625, 100.0));
    near(anchor(&s, ids[1], 5).p, (200.0, 115.625));
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
}

/// `path.insertAnchor` splits a curve with short handles that lies elsewhere where it is, also when it is listed with a
/// straight segment.
#[test]
fn insert_anchor_keeps_the_shape_of_a_listed_curve_elsewhere() {
    let mut s = session();
    let line = shape(&mut s, json!([{"x": 100, "y": 100}, {"x": 200, "y": 100}, {"x": 200, "y": 200}]));
    let bent = json!([{"x": 400, "y": 100, "out": [400, 100.0018]}, {"x": 500, "y": 100, "in": [500, 100.0018]}, {"x": 500, "y": 200}]);
    let curve = shape(&mut s, bent);
    run(&mut s, "path.insertAnchor", json!({"id": line, "segment": 0, "with": [{"id": curve, "segment": 0}]}));
    let y = anchor(&s, curve, 1).p.y;
    assert!((y - 100.00135).abs() < 1e-6, "the middle of the curve, not of the line between its ends: {y}");
}

/// On a selected path without `selectAnchor`, each path keeps its own selection: a new anchor is selected only where
/// the segment it splits was, and a listed path that was not selected stays so.
#[test]
fn insert_anchor_on_a_selected_path_keeps_the_selection_of_every_path() {
    let (mut s, ids) = map();
    run(&mut s, "select.segments", json!({"id": ids[0], "segments": [[0, 1]]}));
    let with = json!([{"id": ids[1], "segment": 3, "reversed": true}]);
    let p = json!({"id": ids[0], "segment": 1, "with": with});
    run(&mut s, "path.insertAnchor", p.clone());
    assert_eq!(picked(&s, &ids[..2]), [vec![(0, 1), (0, 2), (0, 3)], vec![]]);
    assert_eq!(s.doc().unwrap().selection.objects, [ids[0]]);

    let (mut s, ids) = map();
    run(&mut s, "select.segments", json!({"id": ids[0], "segments": [[0, 3]]}));
    run(&mut s, "select.segments", json!({"id": ids[1], "segments": [[0, 3]], "mode": "add"}));
    run(&mut s, "path.insertAnchor", p);
    assert_eq!(picked(&s, &ids[..2]), [vec![(0, 0), (0, 4)], vec![(0, 0), (0, 3), (0, 4)]]);
}

/// Shift+Alt-click straightens a shared curve in both shapes, in one undo step.
#[test]
fn a_click_straightens_a_shared_curve_in_every_shape() {
    let mut s = session();
    let ids = curved_edge(&mut s);
    ready(&mut s);
    let (before, undo) = (document(&s), undo_len(&s));
    click(&mut s, (230.0, 150.0), Mods { shift: true, alt: true, ..Mods::default() });
    for (id, from, to) in [(ids[0], 1, 2), (ids[1], 3, 0)] {
        let (a, b) = (anchor(&s, id, from), anchor(&s, id, to));
        assert_eq!((a.h_out, b.h_in), (a.p, b.p));
    }
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(document(&s), before);
}

/// Cmd+Alt-click deletes a shared edge from both shapes, in one undo step.
#[test]
fn a_click_deletes_a_shared_edge_from_every_shape() {
    let mut s = session();
    let ids = curved_edge(&mut s);
    ready(&mut s);
    let undo = undo_len(&s);
    click(&mut s, (230.0, 150.0), Mods { cmd: true, alt: true, ..Mods::default() });
    for id in ids {
        let path = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
        assert_eq!((path.subpaths.len(), path.subpaths[0].closed, path.subpaths[0].segment_count()), (1, false, 3));
    }
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
}

#[test]
fn a_click_deletes_the_short_edge_and_leaves_the_longer_overlapping_edge() {
    let (mut s, [tall, small]) = tall_and_small();
    let path = |s: &Session, id| s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
    let before = json!(path(&s, tall));
    let undo = undo_len(&s);
    click(&mut s, (200.0, 200.0), Mods { cmd: true, alt: true, ..Mods::default() });
    assert_eq!(json!(path(&s, tall)), before);
    let short = path(&s, small);
    assert_eq!(short.subpaths.len(), 1);
    let sp = &short.subpaths[0];
    assert!(!sp.closed);
    assert_eq!(sp.segment_count(), 3);
    near(sp.anchors[0].p, (200.0, 150.0));
    near(sp.anchors[3].p, (200.0, 250.0));
    assert_eq!(undo_len(&s), undo + 1);
}

/// A bad `with` of `path.insertAnchor` or `object.nudge` is refused, and nothing changes.
#[test]
fn insert_anchor_and_nudge_refuse_a_bad_with() {
    let (mut s, ids) = map();
    run(&mut s, "select.anchorsMany", json!({"items": [{"id": ids[0], "anchors": [[0, 2]]}]}));
    let (before, undo) = (document(&s), undo_len(&s));
    for (command, with, message) in [
        ("path.insertAnchor", json!([{"id": ids[1], "segment": 9}]), "no such segment"),
        ("path.insertAnchor", json!([{"id": ids[1], "segment": 3, "anchors": []}]), "unknown parameter `with[0].anchors`"),
        ("object.nudge", json!([{"id": ids[1], "anchors": [[0, 9]]}]), ""),
        ("object.nudge", json!([{"id": ids[1], "segment": 3}]), "unknown parameter `with[0].segment`"),
        ("object.nudge", json!([{"id": ids[1], "segments": [[0, 3]]}]), "no such curved segment"),
        ("object.nudge", json!([{"id": ids[1], "segments": 3}]), "`segments` must be an array"),
        ("object.nudge", json!([{"id": ids[1], "segments": [[0, -1]]}]), "`segments` must be an array"),
        ("object.nudge", json!([{"id": ids[1]}]), "`anchors` must be an array"),
    ] {
        let p = json!({"id": ids[0], "segment": 1, "with": with});
        // A nudge by 0 checks the list too.
        let nudges = [1, 0].map(|dx| json!({"dx": dx, "dy": 0, "with": p["with"]}));
        for p in if command == "object.nudge" { nudges.to_vec() } else { vec![p] } {
            let error = s.execute(command, &p).unwrap_err().to_string();
            assert!(error.contains(message), "{p}: {error}");
            assert_eq!((document(&s), undo_len(&s)), (before.clone(), undo), "{p}");
        }
    }
    run(&mut s, "object.nudge", json!({"dx": 0, "dy": 0, "with": [{"id": ids[1], "anchors": [[0, 3]]}]}));
    assert_eq!((document(&s), undo_len(&s)), (before, undo), "a nudge by 0 changes nothing");
    for (more, message) in [
        (json!({"objects": false}), "none move"),
        (json!({"copy": true}), "leave `with` out"),
        (json!({"typeAreas": true}), "`with` and `typeAreas: true` cannot be used together"),
    ] {
        run(&mut s, "select.set", json!({"ids": [ids[0]]}));
        let mut p = json!({"dx": 1, "dy": 0, "with": [{"id": ids[1], "anchors": [[0, 3]]}]});
        p.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let error = s.execute("object.nudge", &p).unwrap_err().to_string();
        assert!(error.contains(message), "{p}: {error}");
    }
}

#[test]
fn nudge_refuses_invalid_distances_without_moving_art() {
    let (mut s, ids) = map();
    run(&mut s, "select.set", json!({"ids": [ids[0]]}));
    let (before, undo) = (document(&s), undo_len(&s));
    for (key, params) in [
        ("gridDelta", json!({"gridDelta": [1, 2, 3]})),
        ("gridDelta", json!({"gridDelta": [1, "2"]})),
        ("dx", json!({"dx": "1", "dy": 2})),
        ("big", json!({"gridDelta": [1, 2], "big": "true"})),
        ("fine", json!({"gridDelta": [1, 2], "fine": "true"})),
        ("interpolate", json!({"gridDelta": [1, 2], "interpolate": "true"})),
    ] {
        let error = s.execute("object.nudge", &params).unwrap_err().to_string();
        assert!(error.contains(key), "{params}: {error}");
        assert_eq!((document(&s), undo_len(&s)), (before.clone(), undo), "{params}");
    }
}

/// An arrow key with the tool's own companions, as the canvas sends it.
fn nudge(s: &mut Session, dx: f64) {
    let mut p = json!({"dx": dx, "dy": 0});
    let with = s.tool_nudged_along(view());
    if !with.is_empty() {
        p["with"] = json!(with);
    }
    run(s, "object.nudge", p);
}

/// An arrow key moves a picked straight edge with a third shape's corner at its end, in one undo step;
/// with Direct Selection active nothing joins.
#[test]
fn an_arrow_key_takes_the_corner_at_the_end_of_an_edge_along() {
    let (mut s, ids) = map();
    click(&mut s, (200.0, 150.0), Mods::default());
    let undo = undo_len(&s);
    nudge(&mut s, 5.0);
    for (id, i, y) in [(ids[0], 1, 100.0), (ids[0], 2, 200.0), (ids[1], 0, 100.0), (ids[1], 3, 200.0), (ids[2], 1, 200.0)] {
        near(anchor(&s, id, i).p, (205.0, y));
    }
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
    let (mut s, _) = map();
    click(&mut s, (200.0, 150.0), Mods::default());
    s.select_tool("directSelection", view()).unwrap();
    assert!(s.tool_nudged_along(view()).is_empty());
}

/// An arrow key bends a picked shared curve alike in both shapes. Its ends stay, and so does the
/// corner a third shape has there; that shape's picked corner elsewhere takes the curve's shape along.
#[test]
fn an_arrow_key_bends_a_shared_curve_and_leaves_its_ends() {
    let mut s = session();
    let [left, right] = curved_edge(&mut s);
    let below = shape(&mut s, json!([{"x": 200, "y": 200}, {"x": 300, "y": 200}, {"x": 300, "y": 300}, {"x": 100, "y": 300}, {"x": 100, "y": 200}]));
    ready(&mut s);
    click(&mut s, (222.5, 124.0625), Mods::default());
    run(&mut s, "select.anchorsMany", json!({"items": [{"id": below, "anchors": [[0, 4]]}], "mode": "add"}));
    nudge(&mut s, 5.0);
    let (top, bottom) = (anchor(&s, left, 1), anchor(&s, left, 2));
    assert!(top.h_out.x > 240.5, "the curve bends: {top:?}");
    near(anchor(&s, right, 0).h_in, top.h_out.into());
    near(anchor(&s, right, 3).h_out, bottom.h_in.into());
    for p in [bottom.p, anchor(&s, right, 3).p, anchor(&s, below, 0).p] {
        near(p, (200.0, 200.0));
    }
    near(anchor(&s, left, 3).p, (105.0, 200.0));
    near(anchor(&s, below, 4).p, (105.0, 200.0));
}

/// The shared curve of [`curved_edge`] has its ends and handles at the same places in both shapes.
fn curve_is_shared(s: &Session, [left, right]: [NodeId; 2]) {
    let (a, b) = ([anchor(s, left, 1), anchor(s, left, 2)], [anchor(s, right, 0), anchor(s, right, 3)]);
    for (a, b) in [(a[0].p, b[0].p), (a[0].h_out, b[0].h_in), (a[1].h_in, b[1].h_out), (a[1].p, b[1].p)] {
        near(a, b.into());
    }
}

/// After Direct Selection picked a shared curve in one shape, the arrow keys of the Shared Points tool bend
/// it in both, one undo step each, and leave the other shape out of the selection.
#[test]
fn an_arrow_key_bends_a_curve_picked_in_one_shape_in_both() {
    let mut s = session();
    let ids = curved_edge(&mut s);
    ready(&mut s);
    run(&mut s, "select.segments", json!({"id": ids[0], "segments": [[0, 1]]}));
    for step in 1..=2 {
        let (undo, handle) = (undo_len(&s), anchor(&s, ids[0], 1).h_out);
        nudge(&mut s, 5.0);
        assert!(anchor(&s, ids[0], 1).h_out.x > handle.x + 0.5, "the curve bends on step {step}");
        near(anchor(&s, ids[0], 1).p, (200.0, 100.0));
        curve_is_shared(&s, ids);
        assert_eq!(undo_len(&s), undo + 1, "one undo step");
        assert_eq!(s.doc().unwrap().selection.objects, [ids[0]]);
    }
    run(&mut s, "edit.undo", json!({}));
    curve_is_shared(&s, ids);
}

/// A curve picked in one shape between two straight edges picked there moves whole in both shapes.
#[test]
fn an_arrow_key_moves_a_curve_between_edges_picked_in_one_shape_in_both() {
    let mut s = session();
    let ids = curved_edge(&mut s);
    ready(&mut s);
    run(&mut s, "select.segments", json!({"id": ids[0], "segments": [[0, 0], [0, 1], [0, 2]]}));
    nudge(&mut s, 5.0);
    near(anchor(&s, ids[0], 1).p, (205.0, 100.0));
    near(anchor(&s, ids[0], 1).h_out, (245.0, 130.0));
    curve_is_shared(&s, ids);
}

/// A curve picked in one shape stays shared when one of its ends moves with a straight edge picked there.
#[test]
fn an_arrow_key_bends_a_curve_with_one_moving_end_in_both_shapes() {
    let mut s = session();
    let ids = curved_edge(&mut s);
    ready(&mut s);
    run(&mut s, "prefs.set", json!({"key": "interpolateControlPoints", "value": false}));
    run(&mut s, "select.segments", json!({"id": ids[0], "segments": [[0, 0], [0, 1]]}));
    nudge(&mut s, 5.0);
    near(anchor(&s, ids[0], 1).p, (205.0, 100.0));
    near(anchor(&s, ids[0], 2).p, (200.0, 200.0));
    curve_is_shared(&s, ids);
}

/// A drag of a corner or an edge that a shape selected whole shares moves it in every shape.
#[test]
fn a_shape_selected_whole_gives_way_to_its_shared_points() {
    let whole = || {
        let (mut s, ids) = map();
        run(&mut s, "select.set", json!({"ids": [ids[0]]}));
        assert_eq!(s.doc().unwrap().selection.objects, [ids[0]]);
        assert_eq!(picked(&s, &ids[..1]), [[]], "selected whole");
        (s, ids)
    };
    let (mut s, ids) = whole();
    drag(&mut s, (200.0, 200.0), (220.0, 230.0));
    for (id, i) in ids.into_iter().zip([2, 3, 1]) {
        near(anchor(&s, id, i).p, (220.0, 230.0));
    }
    assert_eq!(stayed(&s, &map().0, &ids), [vec![0, 1, 3], vec![0, 1, 2], vec![0, 2, 3, 4]], "the other corners");
    let (mut s, ids) = whole();
    drag(&mut s, (200.0, 150.0), (220.0, 150.0));
    near(anchor(&s, ids[0], 1).p, (220.0, 100.0));
    near(anchor(&s, ids[1], 0).p, (220.0, 100.0));
    near(anchor(&s, ids[0], 0).p, (100.0, 100.0));
}

/// After a selection box around the right square, which also takes its neighbors' shared corners, a drag
/// by the shared edge moves everything selected.
#[test]
fn a_drag_by_an_edge_whose_ends_are_selected_moves_the_selection() {
    let (mut s, ids) = map();
    drag(&mut s, (310.0, 90.0), (195.0, 205.0));
    assert_eq!(picked(&s, &ids), [vec![(0, 1), (0, 2)], vec![], vec![(0, 1), (0, 2)]]);
    drag(&mut s, (200.0, 150.0), (210.0, 170.0));
    assert_eq!(stayed(&s, &map().0, &ids), [vec![0, 3], vec![], vec![0, 3, 4]]);
    near(anchor(&s, ids[1], 1).p, (310.0, 120.0));
}

/// An arrow key moves an edge with a tiny handle with the picked straight edge it lies on, as a drag does.
#[test]
fn an_arrow_key_moves_an_edge_with_a_tiny_handle_with_the_straight_edge_under_it() {
    let mut s = session();
    let left = shape(&mut s, json!([{"x": 100, "y": 100}, {"x": 200, "y": 100}, {"x": 200, "y": 200}, {"x": 100, "y": 200}]));
    let right = shape(&mut s, json!([{"x": 200, "y": 100}, {"x": 300, "y": 100}, {"x": 300, "y": 200}, {"x": 200, "y": 200, "out": [200.001, 200]}]));
    ready(&mut s);
    click(&mut s, (200.0, 150.0), Mods::default());
    nudge(&mut s, 5.0);
    for (id, i, y) in [(left, 1, 100.0), (left, 2, 200.0), (right, 0, 100.0), (right, 3, 200.0)] {
        near(anchor(&s, id, i).p, (205.0, y));
    }
    near(anchor(&s, right, 3).h_out, (205.001, 200.0));
}

/// An arrow key keeps a picked shared curve alike in both shapes when one of them has the straight edges
/// beside it picked too, so that both its ends move.
#[test]
fn an_arrow_key_keeps_a_curve_between_two_picked_edges_shared() {
    let mut s = session();
    let ids = curved_edge(&mut s);
    ready(&mut s);
    click(&mut s, (230.0, 150.0), Mods::default());
    run(&mut s, "select.segments", json!({"id": ids[0], "segments": [[0, 0], [0, 2]], "mode": "add"}));
    nudge(&mut s, 5.0);
    let (a, b) = ([anchor(&s, ids[0], 1), anchor(&s, ids[0], 2)], [anchor(&s, ids[1], 0), anchor(&s, ids[1], 3)]);
    for (a, b) in [(a[0].p, b[0].p), (a[0].h_out, b[0].h_in), (a[1].h_in, b[1].h_out), (a[1].p, b[1].p)] {
        near(a, b.into());
    }
    near(a[0].p, (205.0, 100.0));
}

/// A curved segment with both its ends listed moves instead of bending, also when its path is listed
/// once for each.
#[test]
fn nudge_moves_a_curve_whose_ends_are_listed() {
    let mut s = session();
    let [left, _] = curved_edge(&mut s);
    ready(&mut s);
    run(&mut s, "select.segments", json!({"id": left, "segments": [[0, 1]], "mode": "add"}));
    run(&mut s, "object.nudge", json!({"dx": 5, "dy": 0, "with": [{"id": left, "anchors": [[0, 1]]}, {"id": left, "anchors": [[0, 2]]}]}));
    near(anchor(&s, left, 1).p, (205.0, 100.0));
    near(anchor(&s, left, 1).h_out, (245.0, 130.0));
}

/// A point added to an edge that is straight in one shape and has a tiny handle in the other is a corner
/// in both, so the halves stay shared.
#[test]
fn a_point_added_to_an_edge_with_a_tiny_handle_is_a_corner_in_both_shapes() {
    let mut s = session();
    let left = shape(&mut s, json!([{"x": 100, "y": 100}, {"x": 200, "y": 100}, {"x": 200, "y": 200}, {"x": 100, "y": 200}]));
    let right = shape(&mut s, json!([{"x": 200, "y": 100}, {"x": 300, "y": 100}, {"x": 300, "y": 200}, {"x": 200, "y": 200, "out": [200.001, 200]}]));
    ready(&mut s);
    run(&mut s, "prefs.set", json!({"key": "doubleClickAddsAnchorPoints", "value": true}));
    double_click(&mut s, (200.0, 150.0));
    let (a, b) = (anchor(&s, left, 2), anchor(&s, right, 4));
    near(a.p, b.p.into());
    assert!([a, b].iter().all(|a| !a.has_in() && !a.has_out()), "{a:?} {b:?}");
}

/// Transform Again after an arrow key moves the neighbor's shared corner again, when that shape had a
/// straight edge picked elsewhere.
#[test]
fn transform_again_repeats_an_arrow_key_in_every_shape() {
    let (mut s, ids) = map();
    run(&mut s, "select.anchorsMany", json!({"items": [{"id": ids[0], "anchors": [[0, 2]]}]}));
    run(&mut s, "select.segments", json!({"id": ids[2], "segments": [[0, 2]], "mode": "add"}));
    nudge(&mut s, 5.0);
    run(&mut s, "object.transformAgain", json!({}));
    for (id, i) in ids.into_iter().zip([2, 3, 1]) {
        near(anchor(&s, id, i).p, (210.0, 200.0));
    }
}

/// An action records an arrow key without the neighbors' ids, so it plays on other art.
#[test]
fn an_action_records_an_arrow_key_without_the_neighbors() {
    let (mut s, _) = map();
    click(&mut s, (200.0, 150.0), Mods::default());
    let start = s.journal.len();
    nudge(&mut s, 5.0);
    let steps = s.journal_for_action(start);
    let step = steps.iter().find(|(id, _)| id == "object.nudge").unwrap();
    assert!(step.1.get("with").is_none() && step.1["dx"] == 5.0, "{step:?}");
}

/// A part of a compound path and a shape in a clipping mask take part as other shapes do, and the
/// clipping path does too.
#[test]
fn compound_and_masked_neighbors_move_with_the_shared_corner() {
    let (mut s, ids) = map();
    let hole = shape(&mut s, json!([{"x": 240, "y": 130}, {"x": 260, "y": 130}, {"x": 260, "y": 150}]));
    run(&mut s, "select.set", json!({"ids": [ids[1], hole]}));
    run(&mut s, "object.compoundPath.make", json!({}));
    let mask = shape(&mut s, json!([{"x": 200, "y": 200}, {"x": 320, "y": 200}, {"x": 320, "y": 320}, {"x": 90, "y": 320}, {"x": 90, "y": 200}]));
    run(&mut s, "select.set", json!({"ids": [ids[2], mask]}));
    run(&mut s, "object.clippingMask.make", json!({}));
    ready(&mut s);
    drag(&mut s, (200.0, 200.0), (220.0, 230.0));
    let at = |s: &Session, to: (f64, f64)| {
        let mut found = 0;
        s.doc().unwrap().doc.walk(|n| {
            found += n
                .path_data()
                .into_iter()
                .flat_map(|p| &p.subpaths)
                .flat_map(|sp| &sp.anchors)
                .filter(|a| a.p.distance(Point::from(to)) < 1e-6)
                .count();
        });
        found
    };
    assert_eq!((at(&s, (200.0, 200.0)), at(&s, (220.0, 230.0))), (0, 4));
    assert_eq!(at(&s, (240.0, 130.0)), 1, "the hole stays");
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

/// A path that `with` of `path.moveAnchors` lists without anchors keeps its picked segment.
#[test]
fn a_path_listed_without_anchors_keeps_its_selection() {
    let (mut s, ids) = map();
    run(&mut s, "select.segments", json!({"id": ids[1], "segments": [[0, 1]]}));
    run(&mut s, "select.anchorsMany", json!({"items": [{"id": ids[0], "anchors": [[0, 0]]}], "mode": "add"}));
    let picks = |s: &Session| s.doc().unwrap().selection.segments.clone();
    let before = picks(&s);
    assert!(before.contains_key(&ids[1]));
    run(&mut s, "path.moveAnchors", json!({"dx": 5, "dy": 0, "with": [{"id": ids[1], "anchors": []}]}));
    assert_eq!(picks(&s), before);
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
