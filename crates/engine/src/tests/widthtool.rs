//! The Width tool on compound paths: the stroke is the compound's, so its members are edited
//! through it, by the tool and by the width point commands given a member.

use serde_json::json;
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::*;

/// Two 200 pt lines made into a compound path with a 10 pt stroke → (compound, members).
fn compound() -> (Session, NodeId, Vec<NodeId>) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 500, "height": 500})).unwrap();
    let members: Vec<NodeId> = [200, 300]
        .iter()
        .map(|y| NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": y, "x2": 300, "y2": y})).unwrap()["id"].as_u64().unwrap()))
        .collect();
    s.execute("select.set", &json!({"ids": [members[0].0, members[1].0]})).unwrap();
    let c = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [c.0]})).unwrap();
    s.execute("stroke.set", &json!({"weight": 10})).unwrap();
    (s, c, members)
}

fn profile(s: &Session, id: NodeId) -> Option<Vec<(f64, f64, f64)>> {
    s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().and_then(|st| st.profile.as_ref().map(|p| p.points.clone()))
}

#[test]
fn the_width_tool_edits_a_compound_paths_stroke() {
    let (mut s, c, members) = compound();
    assert!(s.doc().unwrap().doc.node(members[1]).is_some(), "members keep their ids");
    let v = ViewInfo::default();
    s.select_tool("width", v).unwrap();
    // Drag out from the second member's middle: 20 pt either side.
    for (k, y) in [(PointerKind::Down, 301.0), (PointerKind::Drag, 310.0), (PointerKind::Drag, 320.0), (PointerKind::Up, 320.0)] {
        s.pointer(&PointerEvent::new(k, 200.0, y), v).unwrap();
    }
    let p = profile(&s, c).expect("the compound's stroke has the width point");
    assert!(p.iter().any(|q| (q.0 - 0.5).abs() < 1e-3 && (q.1 - 4.0).abs() < 1e-6), "{p:?}");
    assert_eq!(s.journal.last().unwrap().1["id"], json!(c.0));
}

/// A compound path whose stroke draws with a brush: a press or a double-click on a member puts the
/// tool's reason in the status bar and leaves the stroke and the undo history as they were.
#[test]
fn the_width_tool_says_why_it_leaves_a_brushed_compound_path_alone() {
    let (mut s, c, _) = compound();
    s.execute("brush.apply", &json!({"ids": [c.0], "name": "3 pt. Round"})).unwrap();
    let steps = s.journal.len();
    let v = ViewInfo::default();
    s.select_tool("width", v).unwrap();
    for (kind, reason) in [(PointerKind::Down, true), (PointerKind::Drag, false), (PointerKind::Up, false), (PointerKind::DoubleClick, true)] {
        let ui = s.pointer(&PointerEvent::new(kind, 200.0, 301.0), v).unwrap();
        let said = ui.iter().any(|r| matches!(r, UiRequest::Status(m) if m == vectorcraft_tools::distort::KEEPS_SIZE));
        assert_eq!(said, reason, "{kind:?}: {ui:?}");
    }
    assert_eq!(profile(&s, c), None);
    assert_eq!(s.journal.len(), steps, "no command ran");
}

#[test]
fn width_point_commands_given_a_member_edit_the_compound() {
    let (mut s, c, members) = compound();
    s.execute("stroke.widthPoint.set", &json!({"id": members[0].0, "t": 0.25, "left": 10, "right": 10})).unwrap();
    assert_eq!(profile(&s, c).unwrap().len(), 3);
    s.execute("stroke.widthPoint.remove", &json!({"id": members[1].0, "index": 1})).unwrap();
    assert_eq!(profile(&s, c).unwrap().len(), 2);
    s.execute("stroke.widthProfile.set", &json!({"ids": [members[0].0, members[1].0], "points": [[0, 0, 0], [1, 2, 2]]})).unwrap();
    assert_eq!(profile(&s, c).unwrap(), vec![(0.0, 0.0, 0.0), (1.0, 2.0, 2.0)]);
}

#[test]
fn alt_shift_click_adds_width_marker_in_one_undo_step_without_dialog() {
    let (mut s, c, _) = compound();
    let v = ViewInfo::default();
    s.select_tool("width", v).unwrap();
    let alt_shift = vectorcraft_tools::Mods { alt: true, shift: true, ..Default::default() };
    let steps = s.journal.len();

    // Alt+Shift+Click on the second member at t = 0.25 (x = 150, y = 300) adds a width marker without opening a dialog.
    let down = s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 300.5).with_mods(alt_shift), v).unwrap();
    let up = s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 300.5).with_mods(alt_shift), v).unwrap();
    for ui in [down, up] {
        assert!(!ui.iter().any(|r| matches!(r, UiRequest::Dialog(..))), "Alt+Shift+Click must not open a dialog: {ui:?}");
    }
    let p = profile(&s, c).expect("Alt+Shift+Click created a profile with the new marker");
    assert_eq!(p.len(), 3, "{p:?}");
    assert!(p.iter().any(|q| (q.0 - 0.25).abs() < 1e-3 && (q.1 - 1.0).abs() < 1e-6 && (q.2 - 1.0).abs() < 1e-6), "{p:?}");
    assert_eq!(s.journal.len(), steps + 1, "one undoable command recorded");

    // One undo removes the added width marker cleanly.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(profile(&s, c), None);
}
