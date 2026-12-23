//! Direct Selection picks several direction handles and drags them together (`path.moveHandles`).

use craft_geom::{Anchor, AnchorKind, Point};
use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};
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

/// A path selected whole with Direct Selection chosen: anchor 1 is smooth, its incoming handle at
/// (50, 100) and its outgoing one at (180, 100); anchor 2's incoming handle is at (300, 140).
fn session() -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 900, "height": 700})).unwrap();
    for (key, value) in [("constrainAngle", json!(0)), ("showHandlesMultipleAnchors", json!(true))] {
        s.execute("prefs.set", &json!({"key": key, "value": value})).unwrap();
    }
    let id = s
        .execute(
            "path.create",
            &json!({"anchors": [
                {"x": 20, "y": 220},
                {"x": 100, "y": 100, "in": [50, 100], "out": [180, 100]},
                {"x": 320, "y": 220, "in": [300, 140]}
            ]}),
        )
        .unwrap();
    let id = NodeId(id["id"].as_u64().unwrap());
    s.select_tool("directSelection", view()).unwrap();
    (s, id)
}

fn anchor(s: &Session, id: NodeId, i: usize) -> Anchor {
    s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors[i]
}

fn pointer(s: &mut Session, kind: PointerKind, at: Point, mods: Mods) {
    s.pointer(&PointerEvent::new(kind, at.x, at.y).with_mods(mods), view()).unwrap();
}

fn click(s: &mut Session, at: Point, mods: Mods) {
    pointer(s, PointerKind::Down, at, mods);
    pointer(s, PointerKind::Up, at, mods);
}

fn drag(s: &mut Session, from: Point, to: Point, mods: Mods) {
    pointer(s, PointerKind::Down, from, mods);
    pointer(s, PointerKind::Drag, Point::new((from.x + to.x) / 2.0, (from.y + to.y) / 2.0), mods);
    pointer(s, PointerKind::Drag, to, mods);
    pointer(s, PointerKind::Up, to, mods);
}

fn shift() -> Mods {
    Mods { shift: true, ..Mods::default() }
}

fn near(actual: Point, expected: Point) {
    assert!(actual.distance(expected) < 1e-6, "point {actual:?}, expected {expected:?}");
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn document(s: &Session) -> Value {
    json!(s.doc().unwrap().doc)
}

/// A click picks a handle and a Shift-click adds another without moving it; a drag of either then
/// moves both by the same offset, and a smooth anchor turns its other handle in line, as one undo
/// step that Undo takes back whole.
#[test]
fn a_drag_of_one_of_two_picked_handles_moves_both_in_one_undo_step() {
    let (mut s, id) = session();
    let before = document(&s);
    click(&mut s, Point::new(180.0, 100.0), Mods::default());
    // A Shift-click with a small slip of the pointer picks the handle and leaves it where it is.
    pointer(&mut s, PointerKind::Down, Point::new(300.0, 140.0), shift());
    pointer(&mut s, PointerKind::Drag, Point::new(301.0, 140.0), shift());
    pointer(&mut s, PointerKind::Up, Point::new(301.0, 140.0), shift());
    near(anchor(&s, id, 2).h_in, Point::new(300.0, 140.0));
    let undo = undo_len(&s);
    drag(&mut s, Point::new(180.0, 100.0), Point::new(180.0, 130.0), Mods::default());
    let a = anchor(&s, id, 1);
    near(a.h_out, Point::new(180.0, 130.0));
    assert_eq!(a.kind, AnchorKind::Smooth);
    // The incoming handle keeps its length (50) and turns in line with the moved one.
    let dir = (a.p - a.h_out) / (a.p - a.h_out).hypot();
    near(a.h_in, a.p + dir * 50.0);
    near(anchor(&s, id, 2).h_in, Point::new(300.0, 170.0));
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(document(&s), before);
}

/// The picked handles stay picked after their drag, and a second drag of the other one moves both
/// again.
#[test]
fn picked_handles_stay_picked_after_they_are_dragged() {
    let (mut s, id) = session();
    click(&mut s, Point::new(180.0, 100.0), Mods::default());
    click(&mut s, Point::new(300.0, 140.0), shift());
    drag(&mut s, Point::new(180.0, 100.0), Point::new(180.0, 130.0), Mods::default());
    drag(&mut s, Point::new(300.0, 170.0), Point::new(310.0, 170.0), Mods::default());
    near(anchor(&s, id, 1).h_out, Point::new(190.0, 130.0));
    near(anchor(&s, id, 2).h_in, Point::new(310.0, 170.0));
}

/// With two handles picked, Cmd/Ctrl held before the press on one of them drags that handle alone
/// and mirrors its opposite handle; the other picked handle stays where it is.
#[test]
fn a_cmd_drag_of_one_of_two_picked_handles_mirrors_its_opposite_handle() {
    let (mut s, id) = session();
    click(&mut s, Point::new(180.0, 100.0), Mods::default());
    click(&mut s, Point::new(300.0, 140.0), shift());
    let cmd = Mods { cmd: true, ..Mods::default() };
    drag(&mut s, Point::new(180.0, 100.0), Point::new(180.0, 160.0), cmd);
    assert_eq!(s.tool_id(), "directSelection");
    let a = anchor(&s, id, 1);
    near(a.h_out, Point::new(180.0, 160.0));
    near(a.h_in, Point::new(20.0, 40.0));
    assert_eq!(a.kind, AnchorKind::Smooth);
    near(anchor(&s, id, 2).h_in, Point::new(300.0, 140.0));
}

/// With Cmd/Ctrl-Drag Scales Both Handles in Proportion on, the same drag scales that handle and its
/// opposite one, and both handles stay picked. Cmd/Ctrl pressed during a drag that already moves the
/// picked handles changes nothing: they keep moving together.
#[test]
fn a_cmd_drag_of_one_of_two_picked_handles_scales_its_pair_with_the_preference_on() {
    let (mut s, id) = session();
    s.execute("prefs.set", &json!({"key": "cmdDragScalesHandles", "value": true})).unwrap();
    click(&mut s, Point::new(180.0, 100.0), Mods::default());
    click(&mut s, Point::new(300.0, 140.0), shift());
    let cmd = Mods { cmd: true, ..Mods::default() };
    let from = anchor(&s, id, 1);
    drag(&mut s, Point::new(180.0, 100.0), Point::new(140.0, 100.0), cmd);
    let a = anchor(&s, id, 1);
    near(a.h_out, Point::new(140.0, 100.0));
    near(a.h_in, from.p + (from.h_in - from.p) * 0.5);
    near(anchor(&s, id, 2).h_in, Point::new(300.0, 140.0));

    pointer(&mut s, PointerKind::Down, Point::new(300.0, 140.0), Mods::default());
    pointer(&mut s, PointerKind::Drag, Point::new(306.0, 140.0), Mods::default());
    pointer(&mut s, PointerKind::Drag, Point::new(310.0, 140.0), cmd);
    pointer(&mut s, PointerKind::Up, Point::new(310.0, 140.0), cmd);
    near(anchor(&s, id, 1).h_out, Point::new(150.0, 100.0));
    near(anchor(&s, id, 2).h_in, Point::new(310.0, 140.0));
}

/// Both handles stay picked after a Cmd/Ctrl drag of one of them: a drag of the other without
/// Cmd/Ctrl then moves both.
#[test]
fn picked_handles_stay_picked_after_a_cmd_drag_of_one_of_them() {
    let (mut s, id) = session();
    click(&mut s, Point::new(180.0, 100.0), Mods::default());
    click(&mut s, Point::new(300.0, 140.0), shift());
    let cmd = Mods { cmd: true, ..Mods::default() };
    drag(&mut s, Point::new(180.0, 100.0), Point::new(180.0, 160.0), cmd);
    drag(&mut s, Point::new(300.0, 140.0), Point::new(310.0, 140.0), Mods::default());
    near(anchor(&s, id, 1).h_out, Point::new(190.0, 160.0));
    near(anchor(&s, id, 2).h_in, Point::new(310.0, 140.0));
}

/// Both handles stay picked after a Cmd/Ctrl+Shift drag of one of them, and after Escape during
/// one.
#[test]
fn picked_handles_stay_picked_after_a_cmd_shift_drag_of_one_of_them() {
    for escape in [false, true] {
        let (mut s, id) = session();
        click(&mut s, Point::new(180.0, 100.0), Mods::default());
        click(&mut s, Point::new(300.0, 140.0), shift());
        let cmd_shift = Mods { cmd: true, shift: true, ..Mods::default() };
        pointer(&mut s, PointerKind::Down, Point::new(180.0, 100.0), cmd_shift);
        pointer(&mut s, PointerKind::Drag, Point::new(220.0, 100.0), cmd_shift);
        if escape {
            s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
        }
        pointer(&mut s, PointerKind::Up, Point::new(220.0, 100.0), cmd_shift);
        let x = if escape { 180.0 } else { 220.0 };
        near(anchor(&s, id, 1).h_out, Point::new(x, 100.0));
        drag(&mut s, Point::new(300.0, 140.0), Point::new(310.0, 140.0), Mods::default());
        near(anchor(&s, id, 1).h_out, Point::new(x + 10.0, 100.0));
        near(anchor(&s, id, 2).h_in, Point::new(310.0, 140.0));
    }
}

/// Escape during a Cmd/Ctrl drag of one of two picked handles puts the handle back and leaves both
/// picked.
#[test]
fn escape_during_a_cmd_drag_of_a_picked_handle_keeps_both_picked() {
    let (mut s, id) = session();
    click(&mut s, Point::new(180.0, 100.0), Mods::default());
    click(&mut s, Point::new(300.0, 140.0), shift());
    let cmd = Mods { cmd: true, ..Mods::default() };
    pointer(&mut s, PointerKind::Down, Point::new(180.0, 100.0), cmd);
    pointer(&mut s, PointerKind::Drag, Point::new(180.0, 160.0), cmd);
    s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
    pointer(&mut s, PointerKind::Up, Point::new(180.0, 160.0), cmd);
    near(anchor(&s, id, 1).h_out, Point::new(180.0, 100.0));
    drag(&mut s, Point::new(300.0, 140.0), Point::new(310.0, 140.0), Mods::default());
    near(anchor(&s, id, 1).h_out, Point::new(190.0, 100.0));
    near(anchor(&s, id, 2).h_in, Point::new(310.0, 140.0));
}

/// A Shift-click on a picked handle takes it away, and Escape lets every picked handle go: a drag
/// then moves only the handle pressed.
#[test]
fn shift_click_and_escape_let_picked_handles_go() {
    for escape in [false, true] {
        let (mut s, id) = session();
        click(&mut s, Point::new(180.0, 100.0), Mods::default());
        click(&mut s, Point::new(300.0, 140.0), shift());
        if escape {
            s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
        } else {
            click(&mut s, Point::new(180.0, 100.0), shift());
        }
        drag(&mut s, Point::new(300.0, 140.0), Point::new(300.0, 170.0), Mods::default());
        near(anchor(&s, id, 2).h_in, Point::new(300.0, 170.0));
        near(anchor(&s, id, 1).h_out, Point::new(180.0, 100.0));
    }
}

/// Both handles of a smooth anchor picked move together and the anchor becomes a corner; with Alt,
/// each picked handle's anchor becomes a corner and keeps its other handle.
#[test]
fn both_handles_of_an_anchor_or_alt_make_a_corner() {
    let (mut s, id) = session();
    click(&mut s, Point::new(180.0, 100.0), Mods::default());
    click(&mut s, Point::new(50.0, 100.0), shift());
    drag(&mut s, Point::new(180.0, 100.0), Point::new(180.0, 120.0), Mods::default());
    let a = anchor(&s, id, 1);
    near(a.h_out, Point::new(180.0, 120.0));
    near(a.h_in, Point::new(50.0, 120.0));
    assert_eq!(a.kind, AnchorKind::Corner);

    let (mut s, id) = session();
    let alt = Mods { alt: true, ..Mods::default() };
    click(&mut s, Point::new(180.0, 100.0), Mods::default());
    click(&mut s, Point::new(300.0, 140.0), shift());
    drag(&mut s, Point::new(180.0, 100.0), Point::new(180.0, 130.0), alt);
    let a = anchor(&s, id, 1);
    near(a.h_out, Point::new(180.0, 130.0));
    near(a.h_in, Point::new(50.0, 100.0));
    assert_eq!(a.kind, AnchorKind::Corner);
    near(anchor(&s, id, 2).h_in, Point::new(300.0, 170.0));
}

/// `path.moveHandles` refuses a list it cannot act on, moves a handle listed twice once, and
/// records no undo step for a move by nothing.
#[test]
fn move_handles_checks_its_params() {
    let (mut s, id) = session();
    let h = |anchor: u64, which: &str| json!({"id": id.0, "anchor": anchor, "which": which});
    let before = document(&s);
    let undo = undo_len(&s);
    for (params, message) in [
        (json!({"dx": 1, "dy": 1}), "missing handles"),
        (json!({"handles": [], "dx": 1, "dy": 1}), "`handles` is empty"),
        (json!({"handles": {}, "dx": 1, "dy": 1}), "`handles` must be an array"),
        (json!({"handles": [h(1, "out")], "dy": 1}), "missing number `dx`"),
        (json!({"handles": [h(1, "out")], "dx": 1, "dy": 1, "independent": "yes"}), "`independent` must be true or false"),
        (json!({"handles": [{"id": id.0, "anchor": 1}], "dx": 1, "dy": 1}), "`which` must be \"in\" or \"out\""),
        (json!({"handles": [h(1, "out"), h(9, "in")], "dx": 1, "dy": 1}), "has no anchor 9 in subpath 0"),
        (json!({"handles": [{"anchor": 1, "which": "in"}], "dx": 1, "dy": 1}), "missing id"),
    ] {
        let err = s.execute("path.moveHandles", &params).unwrap_err().to_string();
        assert!(err.contains(message), "{params}: {err}");
    }
    s.execute("path.moveHandles", &json!({"handles": [h(1, "out")], "dx": 0, "dy": 0})).unwrap();
    assert_eq!(document(&s), before);
    assert_eq!(undo_len(&s), undo, "no undo step for a refused call or a move by nothing");
    s.execute("path.moveHandles", &json!({"handles": [h(2, "in"), h(2, "in")], "dx": 5, "dy": 0})).unwrap();
    near(anchor(&s, id, 2).h_in, Point::new(305.0, 140.0));
    assert_eq!(undo_len(&s), undo + 1);
}

/// A move by nothing that makes one path's smooth anchor a corner leaves a listed handle of a live
/// rectangle, which needs no change, alone: the rectangle stays live.
#[test]
fn a_move_by_nothing_leaves_a_live_shape_that_needs_no_change_live() {
    let (mut s, id) = session();
    let rect = s.execute("shape.rectangle", &json!({"x": 500, "y": 400, "width": 100, "height": 60})).unwrap();
    let rect = NodeId(rect["id"].as_u64().unwrap());
    let live = |s: &Session| matches!(&s.doc().unwrap().doc.node(rect).unwrap().kind, NodeKind::Path { live: Some(_), .. });
    assert!(live(&s), "shape.rectangle makes a live rectangle");
    let handles = json!([
        {"id": id.0, "anchor": 1, "which": "in"},
        {"id": id.0, "anchor": 1, "which": "out"},
        {"id": rect.0, "anchor": 0, "which": "out"}
    ]);
    s.execute("path.moveHandles", &json!({"handles": handles, "dx": 0, "dy": 0})).unwrap();
    assert_eq!(anchor(&s, id, 1).kind, AnchorKind::Corner, "both handles listed make the smooth anchor a corner");
    assert!(live(&s), "the rectangle's listed handle needed no change, so the rectangle stays live");
}
