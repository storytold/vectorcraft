//! Direct Selection picks several direction handles and drags them together (`path.moveHandles`).

use craft_geom::{Anchor, AnchorKind, Point};
use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::{Session, ViewInfo};
use vectorcraft_tools::{Mods, Overlay, PointerEvent, PointerKind, ToolKey};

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

/// [`session`] with Keyboard Increment 10 pt and Arrow Keys Move Selected Handles set to `on`.
fn nudging_session(on: bool) -> (Session, NodeId) {
    let (mut s, id) = session();
    s.execute("prefs.set", &json!({"key": "keyboardIncrement", "value": 10})).unwrap();
    s.execute("prefs.set", &json!({"key": "arrowKeysMoveHandles", "value": on})).unwrap();
    (s, id)
}

/// Gives the tool an arrow key as the window does: only when the tool claims it. Whether it did.
fn press_arrow(s: &mut Session, key: ToolKey, mods: Mods) -> bool {
    let claimed = s.tool_claims_key_with(key, mods, view());
    if claimed {
        s.tool_key(key, mods, view()).unwrap();
    }
    claimed
}

/// Arrow Keys Move Selected Handles is off by default, and the tool then leaves the arrow keys to
/// the window, which nudges the selection. On, it does so with no handle picked and with Alt held.
#[test]
fn arrow_keys_are_left_to_the_selection_without_the_preference_a_pick_or_with_alt() {
    let (s, _) = session();
    assert!(!s.prefs.arrow_keys_move_handles, "off by default");
    let alt = Mods { alt: true, ..Mods::default() };
    for (on, pick, mods) in [(false, true, Mods::default()), (true, false, Mods::default()), (true, true, alt)] {
        let (mut s, _) = nudging_session(on);
        if pick {
            click(&mut s, Point::new(180.0, 100.0), Mods::default());
        }
        let before = document(&s);
        assert!(!press_arrow(&mut s, ToolKey::Down, mods), "preference {on}, picked {pick}, {mods:?}");
        assert_eq!(document(&s), before);
    }
}

/// With the preference on, an arrow key moves the picked handle of a smooth anchor by Keyboard
/// Increment and turns the other one in line. Each press is one undo step, and the handle stays
/// picked for the next one: ten times as far with Shift, a tenth with Cmd/Ctrl.
#[test]
fn an_arrow_key_moves_the_picked_handle_and_keeps_it_picked() {
    let (mut s, id) = nudging_session(true);
    click(&mut s, Point::new(180.0, 100.0), Mods::default());
    let undo = undo_len(&s);
    assert!(press_arrow(&mut s, ToolKey::Down, Mods::default()));
    let a = anchor(&s, id, 1);
    near(a.p, Point::new(100.0, 100.0));
    near(a.h_out, Point::new(180.0, 110.0));
    let dir = (a.p - a.h_out) / (a.p - a.h_out).hypot();
    near(a.h_in, a.p + dir * 50.0);
    assert_eq!(a.kind, AnchorKind::Smooth);
    let once = document(&s);

    assert!(press_arrow(&mut s, ToolKey::Right, shift()));
    near(anchor(&s, id, 1).h_out, Point::new(280.0, 110.0));
    assert_eq!(undo_len(&s), undo + 2, "one undo step for each press");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(document(&s), once);

    let (mut s, id) = nudging_session(true);
    click(&mut s, Point::new(180.0, 100.0), Mods::default());
    assert!(press_arrow(&mut s, ToolKey::Left, Mods { cmd: true, ..Mods::default() }));
    near(anchor(&s, id, 1).h_out, Point::new(179.0, 100.0));
}

/// The handles picked on two anchors move by the same offset, as a drag of one of them moves them,
/// and a corner anchor keeps its other handle.
#[test]
fn an_arrow_key_moves_every_picked_handle_as_a_drag_does() {
    let picked = |on: bool| {
        let (mut s, id) = nudging_session(on);
        s.execute("path.setHandle", &json!({"id": id.0, "anchor": 1, "which": "out", "x": 180, "y": 100, "independent": true})).unwrap();
        click(&mut s, Point::new(180.0, 100.0), Mods::default());
        click(&mut s, Point::new(300.0, 140.0), shift());
        (s, id)
    };
    let (mut nudged, id) = picked(true);
    assert!(press_arrow(&mut nudged, ToolKey::Up, Mods::default()));
    let a = anchor(&nudged, id, 1);
    near(a.h_out, Point::new(180.0, 90.0));
    near(a.h_in, Point::new(50.0, 100.0));
    assert_eq!(a.kind, AnchorKind::Corner);
    near(anchor(&nudged, id, 2).h_in, Point::new(300.0, 130.0));

    let (mut dragged, id) = picked(false);
    drag(&mut dragged, Point::new(180.0, 100.0), Point::new(180.0, 90.0), Mods::default());
    for i in [1, 2] {
        near(anchor(&dragged, id, i).h_out, anchor(&nudged, id, i).h_out);
        near(anchor(&dragged, id, i).h_in, anchor(&nudged, id, i).h_in);
    }
}

/// An arrow key leaves a drag's preview and undo history alone, then moves both handles after release.
#[test]
fn an_arrow_key_moves_picked_handles_only_after_the_drag_ends() {
    let (mut s, id) = nudging_session(true);
    let mods = Mods::default();
    let from = Point::new(180.0, 100.0);
    let to = Point::new(180.0, 130.0);
    click(&mut s, from, mods);
    click(&mut s, Point::new(300.0, 140.0), shift());
    pointer(&mut s, PointerKind::Down, from, mods);
    pointer(&mut s, PointerKind::Drag, to, mods);
    near(anchor(&s, id, 1).h_out, to);
    near(anchor(&s, id, 2).h_in, Point::new(300.0, 170.0));
    let preview = document(&s);
    let undo = undo_len(&s);

    s.tool_key(ToolKey::Down, mods, view()).unwrap();
    assert_eq!(document(&s), preview);
    assert_eq!(undo_len(&s), undo);

    pointer(&mut s, PointerKind::Up, to, mods);
    assert!(press_arrow(&mut s, ToolKey::Down, mods));
    near(anchor(&s, id, 1).h_out, Point::new(180.0, 140.0));
    near(anchor(&s, id, 2).h_in, Point::new(300.0, 180.0));
}

/// Shared Points nudges picked handles on separate paths along the turned axis and leaves the anchors in place.
#[test]
fn shared_points_nudges_picked_handles_along_the_constrain_angle() {
    let (mut s, first) = nudging_session(true);
    let second = s
        .execute(
            "path.create",
            &json!({"anchors": [
                {"x": 420, "y": 320, "out": [460, 320]},
                {"x": 560, "y": 380}
            ]}),
        )
        .unwrap();
    let second = NodeId(second["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [first.0, second.0]})).unwrap();
    s.select_tool(vectorcraft_tools::shared::ID, view()).unwrap();
    let angle = 30.0_f64;
    s.execute("prefs.set", &json!({"key": "constrainAngle", "value": angle})).unwrap();
    click(&mut s, Point::new(180.0, 100.0), Mods::default());
    click(&mut s, Point::new(460.0, 320.0), shift());

    assert!(press_arrow(&mut s, ToolKey::Right, Mods::default()));
    // Right turns counterclockwise on the y-down canvas, so y decreases.
    let (sin, cos) = angle.to_radians().sin_cos();
    let offset = craft_geom::Vec2::new(10.0 * cos, -10.0 * sin);
    near(anchor(&s, first, 1).h_out, Point::new(180.0, 100.0) + offset);
    near(anchor(&s, second, 0).h_out, Point::new(460.0, 320.0) + offset);
    near(anchor(&s, first, 1).p, Point::new(100.0, 100.0));
    near(anchor(&s, second, 0).p, Point::new(420.0, 320.0));
}

/// Where the rings of the picked handles show.
fn handle_rings(s: &mut Session) -> Vec<Point> {
    s.overlays(view())
        .into_iter()
        .filter_map(|o| match o {
            Overlay::CurvePoint { p, filled: false, .. } => Some(p),
            _ => None,
        })
        .collect()
}

/// A handle nudged onto its anchor stays picked and keeps its ring there. The next press moves it
/// off the anchor. A Shift-click on another handle adds it to the picks, and Escape lets go.
#[test]
fn a_handle_nudged_onto_its_anchor_stays_picked() {
    let (mut s, id) = nudging_session(true);
    click(&mut s, Point::new(180.0, 100.0), Mods::default());
    for _ in 0..8 {
        assert!(press_arrow(&mut s, ToolKey::Left, Mods::default()));
    }
    let a = anchor(&s, id, 1);
    near(a.h_out, a.p);
    assert_eq!(handle_rings(&mut s), [a.p]);
    click(&mut s, Point::new(300.0, 140.0), shift());
    assert!(press_arrow(&mut s, ToolKey::Left, Mods::default()));
    let a = anchor(&s, id, 1);
    near(a.p, Point::new(100.0, 100.0));
    near(a.h_out, Point::new(90.0, 100.0));
    near(anchor(&s, id, 2).h_in, Point::new(290.0, 140.0));

    assert!(press_arrow(&mut s, ToolKey::Right, Mods::default()));
    near(anchor(&s, id, 1).h_out, a.p);
    // Handles that the canvas does not show leave the arrow keys to the selection, on an anchor or off it.
    for (shown, claimed) in [(false, false), (true, true)] {
        s.execute("prefs.set", &json!({"key": "showHandlesMultipleAnchors", "value": shown})).unwrap();
        assert_eq!(s.tool_claims_key(ToolKey::Left, view()), claimed, "handles shown {shown}");
    }
    assert!(s.tool_claims_key(ToolKey::Escape, view()));
    s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
    assert!(!press_arrow(&mut s, ToolKey::Left, Mods::default()));
}

/// A Shift-click on an anchor lets the handle picked on it go, as a press anywhere but on a handle's end does.
#[test]
fn shift_click_on_the_anchor_lets_a_retracted_handle_go() {
    let (mut s, id) = nudging_session(true);
    click(&mut s, Point::new(180.0, 100.0), Mods::default());
    for _ in 0..8 {
        assert!(press_arrow(&mut s, ToolKey::Left, Mods::default()));
    }
    let a = anchor(&s, id, 1);
    near(a.h_out, a.p);
    assert_eq!(handle_rings(&mut s), [a.p]);

    click(&mut s, a.p, shift());
    assert!(handle_rings(&mut s).is_empty());
    assert!(!press_arrow(&mut s, ToolKey::Left, Mods::default()));
}

/// A selected segment shows its handles with Show Handles When Multiple Anchors Are Selected off, and one
/// nudged onto its anchor moves on with the next press.
#[test]
fn a_selected_segments_handle_stays_picked_on_its_anchor() {
    let (mut s, id) = nudging_session(true);
    s.execute("prefs.set", &json!({"key": "showHandlesMultipleAnchors", "value": false})).unwrap();
    // Segment 1 shows the middle anchor's outgoing handle and the last anchor's incoming handle.
    s.execute("select.segments", &json!({"id": id.0, "segments": [[0, 1]]})).unwrap();
    let mods = Mods::default();
    click(&mut s, Point::new(180.0, 100.0), mods);
    for _ in 0..8 {
        assert!(press_arrow(&mut s, ToolKey::Left, mods));
    }
    let a = anchor(&s, id, 1);
    near(a.h_out, a.p);
    assert_eq!(handle_rings(&mut s), [a.p]);

    assert!(press_arrow(&mut s, ToolKey::Left, mods));
    near(anchor(&s, id, 1).h_out, Point::new(90.0, 100.0));
    near(anchor(&s, id, 1).p, Point::new(100.0, 100.0));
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
