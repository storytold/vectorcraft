//! Gradient mesh points picked with one of the tools that pick them (the Mesh tool, Direct
//! Selection, the Lasso, the Polygonal Lasso) stay picked when another of them is chosen, or lent
//! for a Cmd-click, so a fill color then recolors just them.

use craft_geom::{Point, Vec2};
use serde_json::json;
use vectorcraft_color::Color;
use vectorcraft_doc::NodeKind;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

use crate::*;

include!("../../../engine/src/tests/support/mesh_picks.rs");

#[test]
fn mesh_shift_gesture_commits_one_edit_cancels_and_reopens_natively() {
    let (mut s, id) = mesh_session();
    s.execute("object.mesh.addLine", &json!({"id": id.0, "x": 35, "y": 35})).unwrap();
    let before = sliding_mesh(&s, id);
    let v = ViewInfo::default();
    s.select_tool("mesh", v).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    let shifted = Mods { shift: true, ..Mods::default() };
    for (kind, x, y) in [(PointerKind::Down, 35.0, 35.0), (PointerKind::Drag, 45.0, 37.0), (PointerKind::Up, 45.0, 37.0)] {
        s.pointer(&PointerEvent::new(kind, x, y).with_mods(shifted), v).unwrap();
    }
    let after = sliding_mesh(&s, id);
    assert!(after.points[4].p.x > before.points[4].p.x + 5.0);
    assert!((after.points[4].p.y - before.points[4].p.y).abs() < 0.1, "the pointer's vertical drift does not bend the row");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(sliding_mesh(&s, id), before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(sliding_mesh(&s, id), after);
    let back = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    assert_eq!(back.node(id).unwrap().kind, NodeKind::Mesh(after.clone()));
    let p = after.points[4].p;
    s.pointer(&PointerEvent::new(PointerKind::Down, p.x, p.y).with_mods(shifted), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, p.x - 5.0, p.y + 1.0).with_mods(shifted), v).unwrap();
    s.tool_key(vectorcraft_tools::ToolKey::Escape, Mods::default(), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, p.x - 5.0, p.y + 1.0).with_mods(shifted), v).unwrap();
    assert_eq!(sliding_mesh(&s, id), after, "Escape restores the gesture baseline");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
}

/// A Shift-press that has not begun its slide is dropped when a command from outside the tool
/// changes the grid, so the drag after it moves nothing. A command during a Shift-drag leaves the
/// slide on: the release commits it as a step after the command's own.
#[test]
fn mesh_slide_survives_an_outside_command_and_a_pending_press_is_dropped() {
    let (mut s, id) = mesh_session();
    s.execute("object.mesh.addLine", &json!({"id": id.0, "x": 35, "y": 35})).unwrap();
    let other = s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("mesh", v).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    let shifted = Mods { shift: true, ..Mods::default() };
    s.pointer(&PointerEvent::new(PointerKind::Down, 35.0, 35.0).with_mods(shifted), v).unwrap();
    s.execute("object.mesh.addLine", &json!({"id": id.0, "x": 20, "y": 20})).unwrap();
    let grown = sliding_mesh(&s, id);
    for (kind, x, y) in [(PointerKind::Drag, 37.0, 45.0), (PointerKind::Up, 37.0, 45.0)] {
        s.pointer(&PointerEvent::new(kind, x, y).with_mods(shifted), v).unwrap();
    }
    assert_eq!(sliding_mesh(&s, id), grown, "the press from before the grid changed moves nothing");
    assert!(s.doc().unwrap().interaction.is_none());
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);

    // The point at (35, 35) is now the interior point 10 of the 3 by 3 grid.
    let undo = undo + 1;
    for (kind, x, y) in [(PointerKind::Down, 35.0, 35.0), (PointerKind::Drag, 45.0, 37.0)] {
        s.pointer(&PointerEvent::new(kind, x, y).with_mods(shifted), v).unwrap();
    }
    s.execute("object.hide", &json!({"ids": [other]})).unwrap();
    for (kind, x, y) in [(PointerKind::Drag, 46.0, 37.0), (PointerKind::Up, 46.0, 37.0)] {
        s.pointer(&PointerEvent::new(kind, x, y).with_mods(shifted), v).unwrap();
    }
    assert!(sliding_mesh(&s, id).points[10].p.x > grown.points[10].p.x + 5.0, "the release commits the slide");
    assert!(s.doc().unwrap().interaction.is_none(), "the release closes the interaction");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 2, "the command and the slide are one step each");
}

/// A command from outside the tool that adds a mesh line during a Shift-drag renumbers the points,
/// so the slide is canceled instead of moving whichever point now has the dragged index.
#[test]
fn mesh_slide_is_canceled_when_an_outside_command_renumbers_the_points() {
    let (mut reference, rid) = mesh_session();
    // The point on the left edge adds only a row, so the dragged index 4 then names the interior
    // point of the new row.
    for (x, y) in [(35, 35), (10, 20)] {
        reference.execute("object.mesh.addLine", &json!({"id": rid.0, "x": x, "y": y})).unwrap();
    }
    let expected = sliding_mesh(&reference, rid);
    let (mut s, id) = mesh_session();
    s.execute("object.mesh.addLine", &json!({"id": id.0, "x": 35, "y": 35})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("mesh", v).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    let shifted = Mods { shift: true, ..Mods::default() };
    for (kind, x, y) in [(PointerKind::Down, 35.0, 35.0), (PointerKind::Drag, 45.0, 37.0)] {
        s.pointer(&PointerEvent::new(kind, x, y).with_mods(shifted), v).unwrap();
    }
    s.execute("object.mesh.addLine", &json!({"id": id.0, "x": 10, "y": 20})).unwrap();
    for (kind, x, y) in [(PointerKind::Drag, 46.0, 37.0), (PointerKind::Up, 46.0, 37.0)] {
        s.pointer(&PointerEvent::new(kind, x, y).with_mods(shifted), v).unwrap();
    }
    assert_eq!(sliding_mesh(&s, id).points, expected.points, "no point of the renumbered mesh moves");
    assert!(s.doc().unwrap().interaction.is_none(), "the slide's interaction is closed");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "only the command is a step");
}

/// Commands from outside the tool renumber a mesh's points during a slide or an ordinary point
/// drag: one adds a row, or a row is added and the first one removed, which leaves as many rows as
/// before. The drag ends without an edit of its own, whether it has previewed yet or is only
/// pressed, and whether it is released or another tool is chosen first.
#[test]
fn mesh_drags_end_when_outside_commands_renumber_the_points() {
    let edits = |id: NodeId| {
        let add = ("object.mesh.addLine", json!({"id": id.0, "x": 10, "y": 20}));
        let remove = ("object.mesh.deletePoint", json!({"id": id.0, "index": 6}));
        [vec![add.clone()], vec![add, remove]]
    };
    for (case, bits) in (0..2).flat_map(|c| (0..32).map(move |b| (c, b))) {
        let [shift, real_time, switch, previewed, direct] = [1, 2, 4, 8, 16].map(|bit| bits & bit == 0);
        let tool = if direct { "directSelection" } else { "mesh" };
        let at = format!("{tool}, edits {case}, shift {shift}, real time {real_time}, switch tools {switch}, previewed {previewed}");
        let (mut reference, rid) = mesh_session();
        reference.execute("object.mesh.addLine", &json!({"id": rid.0, "x": 35, "y": 35})).unwrap();
        let (mut s, id) = mesh_session();
        s.prefs.real_time_drawing = real_time;
        s.execute("object.mesh.addLine", &json!({"id": id.0, "x": 35, "y": 35})).unwrap();
        let v = ViewInfo::default();
        s.select_tool(tool, v).unwrap();
        let undo = s.doc().unwrap().history.undo.len();
        let mods = Mods { shift, ..Mods::default() };
        s.pointer(&PointerEvent::new(PointerKind::Down, 35.0, 35.0).with_mods(mods), v).unwrap();
        if previewed {
            s.pointer(&PointerEvent::new(PointerKind::Drag, 45.0, 37.0).with_mods(mods), v).unwrap();
        }
        // The Mesh tool's Shift-press begins its slide with the first drag.
        let begun = previewed || direct || !shift;
        assert_eq!(s.doc().unwrap().interaction.is_some(), begun, "{at}: the drag is under way");
        for (cmd, p) in &edits(rid)[case] {
            reference.execute(cmd, p).unwrap();
        }
        let steps = edits(id)[case].len();
        for (cmd, p) in &edits(id)[case] {
            s.execute(cmd, p).unwrap();
        }
        let expected = sliding_mesh(&reference, rid);
        assert_eq!(expected.rows, if case == 0 { 3 } else { 2 }, "{at}");
        assert!((expected.points[4].p.y - 20.0).abs() < 0.5, "{at}: the dragged index names a point of the new row");
        if switch {
            s.select_tool("selection", v).unwrap();
        } else {
            for (kind, x, y) in [(PointerKind::Drag, 46.0, 37.0), (PointerKind::Up, 46.0, 37.0)] {
                s.pointer(&PointerEvent::new(kind, x, y).with_mods(mods), v).unwrap();
            }
        }
        assert_eq!(sliding_mesh(&s, id).points, expected.points, "{at}: no point of the renumbered mesh moves");
        assert!(s.doc().unwrap().interaction.is_none(), "{at}: no interaction stays open");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + steps, "{at}: only the commands are steps");
    }

    let (mut s, id) = mesh_session();
    let other = NodeId(s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());
    let unrelated = s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.mesh.create", &json!({"ids": [other.0], "rows": 1, "cols": 1})).unwrap();
    s.execute("object.mesh.addLine", &json!({"id": id.0, "x": 35, "y": 35})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0, other.0, unrelated]})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("mesh", v).unwrap();
    s.set_tool_option("meshPoints", &json!([{"id": id.0, "index": 4}, {"id": other.0, "index": 0}]));
    s.pointer(&PointerEvent::new(PointerKind::Down, 35.0, 35.0), v).unwrap();
    let selected = s.doc().unwrap().selection.objects.clone();
    assert_eq!(selected, [id, other]);
    s.execute("object.mesh.addLine", &json!({"id": other.0, "x": 200, "y": 220})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 35.0, 35.0), v).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, selected, "the interrupted press preserves the selected meshes");

    let before = [sliding_mesh(&s, id).points[4].p, sliding_mesh(&s, other).points[0].p];
    s.set_tool_option("meshPoints", &json!([{"id": id.0, "index": 4}, {"id": other.0, "index": 0}]));
    s.pointer(&PointerEvent::new(PointerKind::Down, before[0].x, before[0].y), v).unwrap();
    for kind in [PointerKind::Drag, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, before[0].x + 1.0, before[0].y), v).unwrap();
    }
    assert!(sliding_mesh(&s, id).points[4].p.x > before[0].x);
    assert!(sliding_mesh(&s, other).points[0].p.x > before[1].x);
    assert_eq!(s.doc().unwrap().selection.objects, selected, "a short drag keeps both moved meshes selected");

    let still = [sliding_mesh(&s, id).points[4].p, sliding_mesh(&s, other).points[0].p];
    for kind in [PointerKind::Down, PointerKind::Drag, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, still[0].x, still[0].y), v).unwrap();
    }
    assert_eq!([sliding_mesh(&s, id).points[4].p, sliding_mesh(&s, other).points[0].p], still);
    assert_eq!(s.doc().unwrap().selection.objects, [id], "the stationary gesture selects only the clicked mesh");

    s.execute("select.set", &json!({"ids": [id.0, other.0]})).unwrap();
    s.set_tool_option("meshPoints", &json!([{"id": id.0, "index": 4}, {"id": other.0, "index": 0}]));
    press(&mut s, id, 4, Mods { shift: true, ..Mods::default() });
    assert_eq!(s.doc().unwrap().selection.objects, [other], "unselecting the last point deselects its mesh");
}

/// One `command.batch` that adds a row and removes another leaves the grid the size it was. The
/// batch keeps the drag as a step before its own edits, so the rest of the gesture moves no point
/// of the renumbered mesh, whether the drag has previewed yet or is only pressed.
#[test]
fn a_batch_that_renumbers_the_points_keeps_the_mesh_drag_first() {
    let batch = |id: NodeId| {
        json!({"commands": [
            {"command": "object.mesh.addLine", "params": {"id": id.0, "x": 10, "y": 20}},
            {"command": "object.mesh.deletePoint", "params": {"id": id.0, "index": 6}},
        ]})
    };
    let v = ViewInfo::default();
    for bits in 0..8 {
        let [shift, previewed, direct] = [1, 2, 4].map(|bit| bits & bit == 0);
        let tool = if direct { "directSelection" } else { "mesh" };
        let at = format!("{tool}, shift {shift}, previewed {previewed}");
        let mods = Mods { shift, ..Mods::default() };
        let pressed = || {
            let (mut s, id) = mesh_session();
            s.execute("object.mesh.addLine", &json!({"id": id.0, "x": 35, "y": 35})).unwrap();
            s.select_tool(tool, v).unwrap();
            if previewed {
                for (kind, x, y) in [(PointerKind::Down, 35.0, 35.0), (PointerKind::Drag, 45.0, 37.0)] {
                    s.pointer(&PointerEvent::new(kind, x, y).with_mods(mods), v).unwrap();
                }
            }
            (s, id)
        };
        let (mut reference, rid) = pressed();
        if previewed {
            reference.pointer(&PointerEvent::new(PointerKind::Up, 45.0, 37.0).with_mods(mods), v).unwrap();
        }
        reference.execute("command.batch", &batch(rid)).unwrap();
        let expected = sliding_mesh(&reference, rid);
        assert_eq!(expected.rows, 2, "{at}");
        let (mut s, id) = pressed();
        if !previewed {
            s.pointer(&PointerEvent::new(PointerKind::Down, 35.0, 35.0).with_mods(mods), v).unwrap();
        }
        s.execute("command.batch", &batch(id)).unwrap();
        assert!(s.doc().unwrap().interaction.is_none(), "{at}: the batch ends the drag");
        for (kind, x, y) in [(PointerKind::Drag, 46.0, 37.0), (PointerKind::Up, 46.0, 37.0)] {
            s.pointer(&PointerEvent::new(kind, x, y).with_mods(mods), v).unwrap();
        }
        assert_eq!(sliding_mesh(&s, id).points, expected.points, "{at}: no point of the renumbered mesh moves");
        assert!(s.doc().unwrap().interaction.is_none(), "{at}");
        assert_eq!(s.doc().unwrap().history.undo.len(), reference.doc().unwrap().history.undo.len(), "{at}");
    }
}

/// With Real-time Drawing off, a drag has not changed the mesh yet, so a `document.patch` beneath it replaces the mesh.
/// A patch that adds mesh lines, or puts the points of as many lines in another order, ends the drag, and no point of
/// the new mesh moves.
#[test]
fn a_patch_that_renumbers_a_mesh_beneath_a_point_drag_ends_it() {
    let v = ViewInfo::default();
    for (tool, grows) in [("mesh", true), ("directSelection", true), ("mesh", false)] {
        let (mut s, id) = mesh_session();
        s.prefs.real_time_drawing = false;
        s.select_tool(tool, v).unwrap();
        let undo = s.doc().unwrap().history.undo.len();
        for (kind, x, y) in [(PointerKind::Down, 10.0, 10.0), (PointerKind::Drag, 20.0, 15.0)] {
            s.pointer(&PointerEvent::new(kind, x, y), v).unwrap();
        }
        assert!(s.doc().unwrap().interaction.is_some(), "{tool}: the drag is under way");
        let mut grown = s.doc().unwrap().doc.node(id).unwrap().clone();
        let NodeKind::Mesh(mesh) = &mut grown.kind else { panic!("expected a gradient mesh") };
        if grows {
            mesh.add_lines_at(Point::new(35.0, 35.0), 0.0).unwrap();
        } else {
            mesh.points.swap(0, 1);
        }
        let expected = mesh.points.clone();
        let base = s.execute("document.inspect", &json!({})).unwrap();
        let patch = json!({"uid": base["uid"], "revision": base["revision"], "identity": base["identity"], "replace": [grown]});
        s.execute("document.patch", &patch).unwrap();
        assert!(s.doc().unwrap().interaction.is_none(), "{tool}: the patch ends the drag");
        for kind in [PointerKind::Drag, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, 30.0, 20.0), v).unwrap();
        }
        assert_eq!(sliding_mesh(&s, id).points, expected, "{tool}: the patch stays and the rest of the gesture moves no point");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{tool}");
    }
}

/// A press on one of the points picked on two meshes joins the interaction of a panel that previews an edit of another
/// object. A patch that adds lines to the second mesh ends the press, and its release leaves the panel's preview open.
#[test]
fn a_mesh_click_ended_in_a_panels_interaction_leaves_it_open() {
    let (mut s, id) = mesh_session();
    let mut square = |x: i32| {
        let made = s.execute("shape.rectangle", &json!({"x": x, "y": x, "width": 50, "height": 50})).unwrap();
        NodeId(made["id"].as_u64().unwrap())
    };
    let (other, previewed) = (square(200), square(300));
    s.execute("object.mesh.create", &json!({"ids": [other.0], "rows": 1, "cols": 1})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0, other.0]})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("mesh", v).unwrap();
    s.set_tool_option("meshPoints", &json!([{"id": id.0, "index": 0}, {"id": other.0, "index": 0}]));
    s.begin_interaction("Panel").unwrap();
    s.preview("path.moveAnchor", &json!({"id": previewed.0, "subpath": 0, "anchor": 0, "x": 280, "y": 280})).unwrap();
    let opened = s.doc().unwrap().interaction.as_ref().unwrap().id;
    let shown = points(&s, previewed);
    s.pointer(&PointerEvent::new(PointerKind::Down, 10.0, 10.0), v).unwrap();

    let mut grown = s.doc().unwrap().doc.node(other).unwrap().clone();
    let NodeKind::Mesh(mesh) = &mut grown.kind else { panic!("expected a gradient mesh") };
    mesh.add_lines_at(Point::new(225.0, 225.0), 0.0).unwrap();
    let base = s.execute("document.inspect", &json!({})).unwrap();
    let patch = json!({"uid": base["uid"], "revision": base["revision"], "identity": base["identity"], "replace": [grown]});
    s.execute("document.patch", &patch).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 10.0, 10.0), v).unwrap();

    assert_eq!(s.doc().unwrap().interaction.as_ref().map(|it| it.id), Some(opened), "the panel's interaction stays open");
    assert_eq!(points(&s, previewed), shown, "its preview stays on show");
}

/// A second press during a Mesh tool drag picks a point of another mesh while the preview still
/// names the first one. A command that adds a row to the first mesh ends the drag, so its preview moves no
/// point of the renumbered mesh.
#[test]
fn a_command_that_renumbers_the_previewed_mesh_ends_the_drag_after_a_press_on_another_mesh() {
    let (mut s, id) = mesh_session();
    s.execute("object.mesh.addLine", &json!({"id": id.0, "x": 35, "y": 35})).unwrap();
    let other = s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.mesh.create", &json!({"ids": [other], "rows": 1, "cols": 1})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0, other]})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("mesh", v).unwrap();
    for (kind, x, y) in [(PointerKind::Down, 35.0, 35.0), (PointerKind::Drag, 45.0, 37.0), (PointerKind::Down, 200.0, 200.0)] {
        s.pointer(&PointerEvent::new(kind, x, y), v).unwrap();
    }
    assert!(s.doc().unwrap().interaction.as_ref().is_some_and(|it| it.preview.is_some()), "the first drag's preview is open");
    s.execute("object.mesh.addLine", &json!({"id": id.0, "x": 10, "y": 20})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 200.0), v).unwrap();
    let mesh = sliding_mesh(&s, id);
    assert_eq!(mesh.rows, 3);
    let (mut reference, rid) = mesh_session();
    for (x, y) in [(35, 35), (10, 20)] {
        reference.execute("object.mesh.addLine", &json!({"id": rid.0, "x": x, "y": y})).unwrap();
    }
    assert_eq!(mesh.points, sliding_mesh(&reference, rid).points, "no point of the first mesh moves");
    assert!(s.doc().unwrap().interaction.is_none());
}

/// A command that renumbers the dragged points ends the drag while the button is still held. The
/// rest of that gesture leaves alone a preview a panel opens afterward: a further drag does not
/// replace it, a release or another tool does not commit it, and Escape or a dropped press does not
/// cancel it. The preview is then one undo step of its own, and the next drag works again.
#[test]
fn the_rest_of_an_ended_point_drag_leaves_a_later_preview_alone() {
    let v = ViewInfo::default();
    let bounds = |s: &Session, id: u64| s.doc().unwrap().doc.node(NodeId(id)).unwrap().geometric_bounds().unwrap();
    for gesture in ["mesh point", "mesh slide", "directSelection mesh point", "path anchor"] {
        for end in ["release", "escape", "another tool", "dropped press"] {
            for (real_time, moved) in [(true, true), (true, false), (false, true), (false, false)] {
                let at = format!("{gesture}, {end}, real time {real_time}, moved {moved}");
                let (mut s, id) = mesh_session();
                s.prefs.real_time_drawing = real_time;
                s.execute("object.mesh.addLine", &json!({"id": id.0, "x": 35, "y": 35})).unwrap();
                let path = s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
                let other = s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
                let on_path = gesture == "path anchor";
                // A press on an anchor of an unselected path selects that anchor.
                s.execute("select.set", &json!({"ids": if on_path { vec![] } else { vec![id.0] }})).unwrap();
                s.select_tool(if on_path || gesture.starts_with("directSelection") { "directSelection" } else { "mesh" }, v).unwrap();
                let mods = Mods { shift: gesture == "mesh slide", ..Mods::default() };
                let start = if on_path { 300.0 } else { 35.0 };
                for (kind, d) in [(PointerKind::Down, 0.0), (PointerKind::Drag, 5.0), (PointerKind::Drag, 10.0)] {
                    s.pointer(&PointerEvent::new(kind, start + d, start + 2.0 * d / 10.0).with_mods(mods), v).unwrap();
                }
                assert!(s.doc().unwrap().interaction.is_some(), "{at}: the drag is under way");
                let (cmd, params) = if on_path {
                    ("path.insertAnchor", json!({"id": path, "segment": 0, "t": 0.5}))
                } else {
                    ("object.mesh.addLine", json!({"id": id.0, "x": 10, "y": 20}))
                };
                s.execute(cmd, &params).unwrap();
                assert!(s.doc().unwrap().interaction.is_none(), "{at}: the command ends the drag");

                s.execute("select.set", &json!({"ids": [other]})).unwrap();
                let undo = s.doc().unwrap().history.undo.len();
                let before = bounds(&s, other);
                s.begin_interaction("Panel Move").unwrap();
                s.preview("object.move", &json!({"dx": 30, "dy": 0})).unwrap();
                let opened = s.doc().unwrap().interaction.as_ref().unwrap().id;
                let shown = s.doc().unwrap().doc.clone();
                if moved {
                    s.pointer(&PointerEvent::new(PointerKind::Drag, start + 20.0, start + 4.0).with_mods(mods), v).unwrap();
                }
                match end {
                    "release" => drop(s.pointer(&PointerEvent::new(PointerKind::Up, start + 20.0, start + 4.0).with_mods(mods), v).unwrap()),
                    "escape" => drop(s.tool_key(vectorcraft_tools::ToolKey::Escape, Mods::default(), v).unwrap()),
                    "another tool" => s.select_tool("selection", v).unwrap(),
                    _ => s.drop_tool_press(v).unwrap(),
                }
                assert_eq!(s.doc().unwrap().interaction.as_ref().map(|it| it.id), Some(opened), "{at}: the panel's preview stays open");
                assert_eq!(s.doc().unwrap().doc.layers, shown.layers, "{at}: the panel's preview stays as it was");
                assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{at}: nothing is committed");
                s.commit_interaction().unwrap();
                assert_eq!(bounds(&s, other).x0, before.x0 + 30.0, "{at}: the panel's move is kept");
                assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "{at}: the panel's move is one step");

                // The next drag acts on its own interaction.
                s.pointer(&PointerEvent::new(PointerKind::Up, start, start), v).unwrap();
                s.select_tool("selection", v).unwrap();
                s.execute("select.set", &json!({"ids": [other]})).unwrap();
                let from = bounds(&s, other);
                let c = from.center();
                for (kind, dx) in [(PointerKind::Down, 0.0), (PointerKind::Drag, 20.0), (PointerKind::Drag, 40.0), (PointerKind::Up, 40.0)] {
                    s.pointer(&PointerEvent::new(kind, c.x + dx, c.y), v).unwrap();
                }
                assert!(bounds(&s, other).x0 > from.x0 + 30.0, "{at}: the next drag moves the object");
                assert!(s.doc().unwrap().interaction.is_none(), "{at}");
                assert_eq!(s.doc().unwrap().history.undo.len(), undo + 2, "{at}: the next drag is one step");
            }
        }
    }
}

/// A marquee begins no interaction, so dropping its press or pressing Escape during it does not
/// cancel a panel's preview.
#[test]
fn a_canceled_marquee_leaves_a_panel_preview_open() {
    let v = ViewInfo::default();
    for tool in ["selection", "directSelection", "lasso", "artboard"] {
        for (dropped, opened_first) in [(true, false), (false, false), (true, true), (false, true)] {
            let at = format!("{tool}, dropped {dropped}, preview opened first {opened_first}");
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
            let other = s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
            s.select_tool(tool, v).unwrap();
            let before = if opened_first { Some(panel_move(&mut s, other)) } else { None };
            for (kind, at) in [(PointerKind::Down, 500.0), (PointerKind::Drag, 520.0), (PointerKind::Drag, 540.0)] {
                s.pointer(&PointerEvent::new(kind, at, at).with_mods(Mods { shift: tool == "artboard", ..Mods::default() }), v).unwrap();
            }
            assert!(s.tool_busy(), "{at}: the marquee is under way");
            let opened = before.unwrap_or_else(|| panel_move(&mut s, other));
            let shown = s.doc().unwrap().doc.clone();
            if dropped {
                s.drop_tool_press(v).unwrap();
            } else {
                s.tool_key(vectorcraft_tools::ToolKey::Escape, Mods::default(), v).unwrap();
            }
            assert_eq!(s.doc().unwrap().interaction.as_ref().map(|it| it.id), Some(opened), "{at}: the panel's preview stays open");
            assert_eq!(s.doc().unwrap().doc.layers, shown.layers, "{at}: the panel's preview stays as it was");
        }
    }
}

/// A second Shift-press on another point during a slide is refused, and the release commits the
/// slide already shown instead of leaving it open.
#[test]
fn a_second_press_during_a_mesh_slide_leaves_no_open_interaction() {
    let (mut s, id) = mesh_session();
    s.execute("object.mesh.addLine", &json!({"id": id.0, "x": 35, "y": 35})).unwrap();
    let before = sliding_mesh(&s, id);
    let v = ViewInfo::default();
    s.select_tool("mesh", v).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    let shifted = Mods { shift: true, ..Mods::default() };
    for (kind, x, y) in [
        (PointerKind::Down, 35.0, 35.0),
        (PointerKind::Drag, 45.0, 37.0),
        (PointerKind::Down, 10.0, 10.0),
        (PointerKind::Drag, 20.0, 12.0),
        (PointerKind::Up, 20.0, 12.0),
    ] {
        s.pointer(&PointerEvent::new(kind, x, y).with_mods(shifted), v).unwrap();
    }
    assert!(s.doc().unwrap().interaction.is_none(), "the release closes the slide's interaction");
    let after = sliding_mesh(&s, id);
    assert!(after.points[4].p.x > before.points[4].p.x + 5.0, "the slide stays");
    assert_eq!(after.points[0].p, before.points[0].p, "the second point does not move");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
}

/// A command from outside the tool that moves the whole mesh during a slide leaves the points
/// numbered as they were, so the slide goes on from the moved mesh.
#[test]
fn a_mesh_slide_goes_on_when_an_outside_command_moves_the_mesh() {
    let (mut s, id) = mesh_session();
    s.execute("object.mesh.addLine", &json!({"id": id.0, "x": 35, "y": 35})).unwrap();
    let before = sliding_mesh(&s, id);
    let v = ViewInfo::default();
    s.select_tool("mesh", v).unwrap();
    let shifted = Mods { shift: true, ..Mods::default() };
    for (kind, x, y) in [(PointerKind::Down, 35.0, 35.0), (PointerKind::Drag, 45.0, 37.0)] {
        s.pointer(&PointerEvent::new(kind, x, y).with_mods(shifted), v).unwrap();
    }
    s.execute("object.move", &json!({"ids": [id.0], "dx": 0, "dy": 3})).unwrap();
    for (kind, x, y) in [(PointerKind::Drag, 46.0, 38.0), (PointerKind::Up, 46.0, 38.0)] {
        s.pointer(&PointerEvent::new(kind, x, y).with_mods(shifted), v).unwrap();
    }
    let after = sliding_mesh(&s, id);
    assert!(after.points[4].p.x > before.points[4].p.x + 5.0, "the slide moves the same point");
    assert!((after.points[4].p.y - before.points[4].p.y - 3.0).abs() < 0.1, "the slide stays on the moved row");
    assert!(s.doc().unwrap().interaction.is_none());
}

#[test]
fn mesh_slide_refusals_restore_the_interaction_baseline_and_history() {
    let (mut s, id) = mesh_session();
    s.execute("object.mesh.addLine", &json!({"id": id.0, "x": 35, "y": 35})).unwrap();
    let before = sliding_mesh(&s, id);
    let undo = s.doc().unwrap().history.undo.len();
    for params in [
        json!({"id": id.0, "index": 0, "x": 20, "y": 10, "line": "row"}),
        json!({"id": id.0, "index": 999, "x": 20, "y": 10, "line": "column"}),
        json!({"id": id.0, "index": 4, "x": 40, "y": 35, "line": "row", "tolerance": 0}),
        json!({"id": id.0, "index": 4, "x": 40, "y": 35, "line": "diagonal"}),
    ] {
        assert!(s.execute("object.mesh.slidePoint", &params).is_err());
        assert_eq!((sliding_mesh(&s, id), s.doc().unwrap().history.undo.len()), (before.clone(), undo));
    }
    s.begin_interaction("Slide Mesh Point").unwrap();
    s.preview("object.mesh.slidePoint", &json!({"id": id.0, "index": 4, "x": 42, "y": 35, "line": "row"})).unwrap();
    assert_ne!(sliding_mesh(&s, id), before);
    assert!(s.preview("object.mesh.slidePoint", &json!({"id": id.0, "index": 0, "x": 10, "y": 10, "line": "row"})).is_err());
    s.commit_interaction().unwrap();
    assert_eq!((sliding_mesh(&s, id), s.doc().unwrap().history.undo.len()), (before, undo));
}

/// A point picked with the Mesh tool stays picked through Direct Selection, the Lasso and the
/// Polygonal Lasso and back to the Mesh tool: each fill color recolors just that point.
#[test]
fn mesh_point_picks_carry_between_the_mesh_point_tools() {
    let (mut s, m) = mesh_session();
    let v = ViewInfo::default();
    let white = colors(&s, m)[0];
    s.select_tool("mesh", v).unwrap();
    press(&mut s, m, 0, Mods::default());
    for (tool, hex, c) in [
        ("directSelection", "#0000ff", Color::rgb8(0, 0, 255)),
        ("lasso", "#00ff00", Color::rgb8(0, 255, 0)),
        ("polygonalLasso", "#ff0000", Color::rgb8(255, 0, 0)),
        ("directSelection", "#ffff00", Color::rgb8(255, 255, 0)),
        ("mesh", "#00ffff", Color::rgb8(0, 255, 255)),
    ] {
        s.select_tool(tool, v).unwrap();
        s.execute("paint.setFill", &json!({"color": hex})).unwrap();
        assert_eq!(colors(&s, m), [c, white, white, white], "{tool} recolors only the picked point");
        assert_eq!(s.doc().unwrap().history.undo.last().unwrap().described(), "Fill Color");
    }
}

/// A point picked with Direct Selection stays picked for the Mesh tool.
#[test]
fn direct_selection_picks_carry_to_the_mesh_tool() {
    let (mut s, m) = mesh_session();
    let v = ViewInfo::default();
    let white = colors(&s, m)[0];
    s.select_tool("directSelection", v).unwrap();
    press(&mut s, m, 2, Mods::default());
    s.select_tool("mesh", v).unwrap();
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    assert_eq!(colors(&s, m), [white, white, Color::rgb8(0, 0, 255), white]);
}

/// The Selection tool picks no mesh points: after it, the Mesh tool starts with none picked, and a
/// fill color leaves every point as it was.
#[test]
fn a_tool_that_picks_no_mesh_points_drops_the_picks() {
    let (mut s, m) = mesh_session();
    let v = ViewInfo::default();
    let before = colors(&s, m);
    s.select_tool("mesh", v).unwrap();
    press(&mut s, m, 0, Mods::default());
    s.select_tool("selection", v).unwrap();
    s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
    s.select_tool("mesh", v).unwrap();
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    assert_eq!(colors(&s, m), before, "no point is picked");
}

/// A plain Lasso click away from the art deselects it and unpicks the points the Mesh tool picked,
/// so the Mesh tool chosen next has none picked.
#[test]
fn a_lasso_click_that_deselects_unpicks_the_mesh_points() {
    let (mut s, m) = mesh_session();
    let v = ViewInfo::default();
    let before = colors(&s, m);
    s.select_tool("mesh", v).unwrap();
    press(&mut s, m, 0, Mods::default());
    s.select_tool("lasso", v).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 500.0, 500.0), v).unwrap();
    }
    assert!(s.doc().unwrap().selection.objects.is_empty(), "the click deselects the mesh");
    s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
    s.select_tool("mesh", v).unwrap();
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    assert_eq!(colors(&s, m), before, "no point is picked");
}

/// A Direct Selection marquee round a point of a gradient mesh or a mesh envelope that is a key of a blend picks the
/// point and selects the key, as it does before the blend is made. One round the steps alone selects the blend.
#[test]
fn a_direct_selection_marquee_picks_the_points_of_a_blend_key() {
    for command in ["object.mesh.create", "object.envelope.makeWithMesh"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        let square = |s: &mut Session, x: f64| {
            let r = s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 50, "height": 50})).unwrap();
            NodeId(r["id"].as_u64().unwrap())
        };
        let art = square(&mut s, 10.0);
        s.execute("select.set", &json!({"ids": [art.0]})).unwrap();
        s.execute(command, &json!({"rows": 1, "cols": 1})).unwrap();
        let key = s.doc().unwrap().selection.objects[0];
        let marquee = |s: &mut Session| {
            s.execute("select.none", &json!({})).unwrap();
            s.select_tool("directSelection", ViewInfo::default()).unwrap();
            drag(s, Point::new(2.0, 2.0), Point::new(20.0, 20.0));
            let picked: Vec<_> = s.tool_mesh_points().map(|p| p.iter().copied().collect()).unwrap_or_default();
            (picked, s.doc().unwrap().selection.objects.clone())
        };
        let alone = marquee(&mut s);
        assert_eq!(alone.0, [(key, 0)], "{command}");
        let other = square(&mut s, 310.0);
        s.execute("select.set", &json!({"ids": [key.0, other.0]})).unwrap();
        s.execute("object.blend.make", &json!({"spacing": "steps", "value": 2})).unwrap();
        let blend = s.doc().unwrap().selection.objects[0];
        assert!(matches!(s.doc().unwrap().doc.node(blend).unwrap().kind, NodeKind::Blend { .. }), "{command}");

        assert_eq!(marquee(&mut s), alone, "{command}");
        drag(&mut s, Point::new(180.0, 2.0), Point::new(190.0, 70.0));
        assert_eq!(s.doc().unwrap().selection.objects, [blend], "{command}");
    }
}

/// Select All during a press of the Selection tool that the Mesh tool lends unpicks the Mesh tool's
/// points too, so Delete after the release deletes the mesh.
#[test]
fn select_all_unpicks_the_points_of_the_tool_that_lends_the_selection_tool() {
    let (mut s, m) = mesh_session();
    s.execute("object.mesh.addLine", &json!({"id": m.0, "x": 35, "y": 35})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    s.select_tool("mesh", v).unwrap();
    press(&mut s, m, 4, Mods::default());
    let cmd = Mods { cmd: true, ..Default::default() };
    s.pointer(&PointerEvent::new(PointerKind::Down, 22.0, 22.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "selection", "lent");
    s.execute("select.all", &json!({})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 22.0, 22.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "mesh");
    s.execute("edit.clear", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(m).is_none());
}

/// Select All while a preview that dropped the picked points is open leaves them unpicked when the
/// preview is canceled, so Delete then deletes the mesh. A dialog's preview is set aside while the
/// command runs; another selection command run in it gives the points back.
#[test]
fn select_all_during_a_preview_keeps_the_points_unpicked_after_cancel() {
    let (mut s, m) = mesh_session();
    s.execute("object.mesh.addLine", &json!({"id": m.0, "x": 35, "y": 35})).unwrap();
    s.select_tool("mesh", ViewInfo::default()).unwrap();
    press(&mut s, m, 4, Mods::default());
    let picked = s.tool_mesh_points().unwrap().clone();
    s.begin_interaction("Select All").unwrap();
    s.preview("select.all", &json!({})).unwrap();
    assert!(s.tool_mesh_points().is_none());
    s.cancel_interaction().unwrap();
    assert_eq!(s.tool_mesh_points(), Some(&picked), "canceling a preview of Select All restores the picks");

    s.begin_interaction("Select All").unwrap();
    s.preview("select.all", &json!({})).unwrap();
    s.set_tool_option("meshPoints", &json!([{"id": m.0, "index": 1}]));
    let later = s.tool_mesh_points().unwrap().clone();
    s.cancel_interaction().unwrap();
    assert_eq!(s.tool_mesh_points(), Some(&later), "canceling a preview preserves picks made afterward");

    s.begin_interaction("Select All").unwrap();
    s.preview("select.all", &json!({})).unwrap();
    s.switch_tool("directSelection", ViewInfo::default()).unwrap();
    s.cancel_interaction().unwrap();
    assert_eq!(s.tool_mesh_points(), Some(&later), "canceling a preview restores the picks in the new tool");
    s.switch_tool("mesh", ViewInfo::default()).unwrap();

    for (dialog, select_all) in [(false, false), (false, true), (true, false), (true, true)] {
        press(&mut s, m, 4, Mods::default());
        s.begin_interaction("Delete Point").unwrap();
        if dialog {
            let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
            (it.dialog, it.dialog_preview) = (true, true);
        }
        s.preview("object.mesh.deletePoint", &json!({"id": m.0, "index": 4})).unwrap();
        assert!(s.tool_mesh_points().is_none(), "the preview drops the pick");
        if select_all {
            s.execute("select.all", &json!({})).unwrap();
        } else {
            s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
        }
        s.cancel_interaction().unwrap();
        assert_eq!(s.tool_mesh_points().is_none(), select_all, "dialog {dialog}");
    }
    s.execute("edit.clear", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(m).is_none());
}

/// Delete leaves the points picked on a mesh that is no longer selected alone.
#[test]
fn delete_leaves_picked_points_of_meshes_outside_the_selection() {
    let (mut s, m) = mesh_session();
    s.execute("object.mesh.addLine", &json!({"id": m.0, "x": 35, "y": 35})).unwrap();
    let lined = sliding_mesh(&s, m);
    s.select_tool("directSelection", ViewInfo::default()).unwrap();
    press(&mut s, m, 4, Mods::default());
    let other = NodeId(s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    assert!(s.tool_mesh_points().is_some(), "the point stays picked");
    s.execute("edit.clear", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(other).is_none());
    assert_eq!(sliding_mesh(&s, m), lined);
    assert_eq!(s.journal.last().unwrap().1.get("meshPoints"), None, "no selected mesh has points");
}

/// Direct Selection lent to the Mesh tool for a Cmd-click starts from the Mesh tool's picks, so a
/// Shift-click adds to them, and gives back what it left picked.
#[test]
fn the_lent_direct_selection_carries_the_mesh_tools_picks() {
    let (mut s, m) = mesh_session();
    let v = ViewInfo::default();
    let white = colors(&s, m)[0];
    // Cmd lends the selection tool chosen last.
    s.select_tool("directSelection", v).unwrap();
    s.select_tool("mesh", v).unwrap();
    press(&mut s, m, 0, Mods::default());
    press(&mut s, m, 3, Mods { cmd: true, shift: true, ..Default::default() });
    assert_eq!(s.tool_id(), "mesh");
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    let b = Color::rgb8(0, 0, 255);
    assert_eq!(colors(&s, m), [b, white, white, b], "both points stay picked");
}

/// [`mesh_session`]'s mesh and a square beside it, its corners at x 100 and 150 and y 10 and 60, with Direct
/// Selection chosen and the marquee from `from` to `to` drawn.
fn mesh_and_square(from: Point, to: Point) -> (Session, NodeId, NodeId) {
    let (mut s, m) = mesh_session();
    let square = s.execute("shape.rectangle", &json!({"x": 100, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("directSelection", ViewInfo::default()).unwrap();
    drag(&mut s, from, to);
    (s, m, NodeId(square))
}

fn drag(s: &mut Session, from: Point, to: Point) {
    for (kind, p) in [(PointerKind::Down, from), (PointerKind::Drag, to), (PointerKind::Up, to)] {
        s.pointer(&PointerEvent::new(kind, p.x, p.y), ViewInfo::default()).unwrap();
    }
}

/// The points of the mesh or envelope `id`, or the anchors of the path `id`.
fn points(s: &Session, id: NodeId) -> Vec<Point> {
    let n = s.doc().unwrap().doc.node(id).unwrap();
    if let Some(path) = n.path_data() {
        return path.anchors().map(|(_, _, a)| a.p).collect();
    }
    let points = vectorcraft_tools::meshedit::EditPoints::of(n).unwrap();
    (0..points.count()).map(|i| points.get(i).unwrap().0).collect()
}

/// Where the points that moved between `before` and `after` were, and the one offset they all moved by.
fn moved(before: &[Point], after: &[Point]) -> (Vec<(f64, f64)>, Option<Vec2>) {
    assert_eq!(before.len(), after.len());
    let pairs: Vec<_> = before.iter().zip(after).filter(|(a, b)| a != b).collect();
    let by = pairs.first().map(|(a, b)| **b - **a);
    for (a, b) in &pairs {
        assert!((**b - **a - by.unwrap()).hypot() < 1e-9, "{a:?} moved to {b:?}, others by {by:?}");
    }
    (pairs.iter().map(|(a, _)| (a.x, a.y)).collect(), by)
}

/// A marquee picks a mesh point and a path's anchor. A drag of either moves the two by the same offset in one
/// undo step, the other points and anchors stay, and the point stays picked.
#[test]
fn a_drag_of_a_picked_anchor_or_mesh_point_moves_both() {
    for from in [Point::new(100.0, 10.0), Point::new(60.0, 10.0)] {
        let (mut s, m, square) = mesh_and_square(Point::new(50.0, -5.0), Point::new(110.0, 20.0));
        let (mesh, path) = (points(&s, m), points(&s, square));
        let undo = s.doc().unwrap().history.undo.len();
        drag(&mut s, from, from + Vec2::new(23.0, 31.0));
        let (points_moved, by) = moved(&mesh, &points(&s, m));
        assert_eq!(points_moved, [(60.0, 10.0)], "pressed at {from:?}");
        let (anchors_moved, anchors_by) = moved(&path, &points(&s, square));
        assert_eq!(anchors_moved, [(100.0, 10.0)], "pressed at {from:?}");
        assert!((by.unwrap() - anchors_by.unwrap()).hypot() < 1e-9, "{by:?} and {anchors_by:?}");
        assert!(by.unwrap().hypot() > 20.0, "{by:?}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
        assert_eq!(s.tool_mesh_points().unwrap().len(), 1, "the point stays picked");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!((points(&s, m), points(&s, square)), (mesh, path));
    }
}

/// A path with every anchor inside the marquee is selected whole. It moves whole with the mesh points picked with
/// it, held by an anchor, by its fill or by one of the points, and the other mesh points stay.
#[test]
fn a_whole_path_moves_with_the_mesh_points_picked_with_it() {
    for from in [Point::new(100.0, 10.0), Point::new(135.0, 45.0), Point::new(60.0, 60.0)] {
        let (mut s, m, square) = mesh_and_square(Point::new(50.0, -5.0), Point::new(160.0, 70.0));
        assert!(s.doc().unwrap().selection.anchors.is_empty(), "the square is selected whole");
        let (mesh, path) = (points(&s, m), points(&s, square));
        drag(&mut s, from, from + Vec2::new(23.0, 31.0));
        let (points_moved, by) = moved(&mesh, &points(&s, m));
        assert_eq!(points_moved, [(60.0, 10.0), (60.0, 60.0)], "pressed at {from:?}");
        let (anchors_moved, anchors_by) = moved(&path, &points(&s, square));
        assert_eq!(anchors_moved.len(), 4, "pressed at {from:?}");
        assert!((by.unwrap() - anchors_by.unwrap()).hypot() < 1e-9, "{by:?} and {anchors_by:?}");
    }
}

/// A drag of the mesh line between two points picked with a path moves the path's picked anchors, or the whole path,
/// with the points. A click on the line picks its two ends alone, and the path then stays.
#[test]
fn a_drag_of_a_mesh_line_moves_the_path_picked_with_its_ends() {
    let on_line = Point::new(59.0, 35.0);
    for (corner, anchors) in [(Point::new(110.0, 70.0), 2), (Point::new(160.0, 70.0), 4)] {
        let (mut s, m, square) = mesh_and_square(Point::new(50.0, -5.0), corner);
        let (mesh, path) = (points(&s, m), points(&s, square));
        let undo = s.doc().unwrap().history.undo.len();
        drag(&mut s, on_line, on_line + Vec2::new(23.0, 31.0));
        let (points_moved, by) = moved(&mesh, &points(&s, m));
        assert_eq!(points_moved, [(60.0, 10.0), (60.0, 60.0)], "marquee to {corner:?}");
        let (anchors_moved, anchors_by) = moved(&path, &points(&s, square));
        assert_eq!(anchors_moved.len(), anchors, "marquee to {corner:?}");
        assert!((by.unwrap() - anchors_by.unwrap()).hypot() < 1e-9, "{by:?} and {anchors_by:?}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
        assert_eq!(s.tool_mesh_points().unwrap().len(), 2, "the points stay picked");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!((points(&s, m), points(&s, square)), (mesh.clone(), path.clone()));

        let (mut s, m, square) = mesh_and_square(Point::new(50.0, -5.0), corner);
        drag(&mut s, on_line, on_line);
        assert_eq!((points(&s, m), points(&s, square)), (mesh.clone(), path.clone()), "a click moves nothing");
        drag(&mut s, on_line, on_line + Vec2::new(23.0, 31.0));
        assert_eq!(moved(&mesh, &points(&s, m)).0, [(60.0, 10.0), (60.0, 60.0)]);
        assert_eq!(points(&s, square), path, "the points move without the path after the click");
    }
}

/// Alt held for a part of the drag shows copies of the whole objects. Without it again, the drag moves the picked
/// mesh points with the path as before, and leaves no copy.
#[test]
fn a_drag_moves_the_mesh_points_again_after_alt_is_let_go() {
    let alt = Mods { alt: true, ..Mods::default() };
    let plain = Mods::default();
    for start in [plain, alt] {
        let (mut s, m, square) = mesh_and_square(Point::new(50.0, -5.0), Point::new(160.0, 70.0));
        let (mesh, path) = (points(&s, m), points(&s, square));
        for (kind, by, mods) in [
            (PointerKind::Down, 0.0, start),
            (PointerKind::Drag, 10.0, start),
            (PointerKind::Drag, 20.0, alt),
            (PointerKind::Drag, 30.0, plain),
            (PointerKind::Up, 30.0, plain),
        ] {
            s.pointer(&PointerEvent::new(kind, 100.0 + by, 10.0 + by).with_mods(mods), ViewInfo::default()).unwrap();
        }
        assert_eq!(moved(&mesh, &points(&s, m)).0, [(60.0, 10.0), (60.0, 60.0)], "Alt at press: {}", start.alt);
        assert_eq!(moved(&path, &points(&s, square)).0.len(), 4);
        assert_eq!(s.doc().unwrap().selection.objects.len(), 2);
        assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 2, "no copy is left");
    }
}

#[test]
fn alt_click_clears_mesh_picks_and_alt_drag_copies_whole_objects() {
    let alt = Mods { alt: true, ..Mods::default() };
    let v = ViewInfo::default();
    for copy in [false, true] {
        let (mut s, m, square) = mesh_and_square(Point::new(50.0, -5.0), Point::new(160.0, 70.0));
        let (mesh, path) = (points(&s, m), points(&s, square));
        let undo = s.doc().unwrap().history.undo.len();
        s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 10.0).with_mods(alt), v).unwrap();
        let (x, y) = if copy { (130.0, 40.0) } else { (100.0, 10.0) };
        if copy {
            s.pointer(&PointerEvent::new(PointerKind::Drag, x, y).with_mods(alt), v).unwrap();
        }
        s.pointer(&PointerEvent::new(PointerKind::Up, x, y).with_mods(alt), v).unwrap();
        assert!(s.tool_mesh_points().is_none());
        assert_eq!((points(&s, m), points(&s, square)), (mesh.clone(), path));
        let st = s.doc().unwrap();
        assert_eq!(st.history.undo.len(), undo + usize::from(copy));
        assert_eq!(st.doc.layers[0].children().unwrap().len(), if copy { 4 } else { 2 });
        assert_eq!(st.selection.objects.len(), 2);
        if copy {
            assert!(st.selection.objects.iter().all(|id| *id != m && *id != square));
            let copied_mesh = *st.selection.objects.iter().find(|id| matches!(&st.doc.node(**id).unwrap().kind, NodeKind::Mesh(_))).unwrap();
            assert_eq!(moved(&mesh, &points(&s, copied_mesh)).0.len(), mesh.len());
        } else {
            assert!(st.selection.contains(m) && st.selection.contains(square));
        }
    }
}

/// An Alt-drag that starts on a picked mesh point copies the selected objects whole, with some of the path's anchors
/// selected and with the path selected whole. The originals stay, and the points picked on them are let go.
#[test]
fn an_alt_drag_from_a_picked_mesh_point_copies_whole_objects() {
    let alt = Mods { alt: true, ..Mods::default() };
    for (to, press) in [(Point::new(110.0, 20.0), alt), (Point::new(160.0, 70.0), alt), (Point::new(160.0, 70.0), Mods::default())] {
        let (mut s, m, square) = mesh_and_square(Point::new(50.0, -5.0), to);
        let (mesh, path) = (points(&s, m), points(&s, square));
        let undo = s.doc().unwrap().history.undo.len();
        for (kind, by, mods) in [(PointerKind::Down, 0.0, press), (PointerKind::Drag, 30.0, alt), (PointerKind::Up, 30.0, alt)] {
            s.pointer(&PointerEvent::new(kind, 60.0 + by, 10.0 + by).with_mods(mods), ViewInfo::default()).unwrap();
        }
        assert_eq!((points(&s, m), points(&s, square)), (mesh, path), "marquee to {to:?}, Alt at press: {}", press.alt);
        assert!(s.tool_mesh_points().is_none());
        let st = s.doc().unwrap();
        assert_eq!(st.history.undo.len(), undo + 1);
        assert_eq!(st.doc.layers[0].children().unwrap().len(), 4);
        assert!(st.selection.objects.len() == 2 && st.selection.objects.iter().all(|id| *id != m && *id != square));
    }
}

/// A drag whose `meshPoints` list is empty, or whose only listed mesh is locked, moves no mesh points. Transform
/// Again repeats it, as it does after `path.moveAnchors` runs with the empty list the journal then holds.
#[test]
fn a_drag_that_moved_no_mesh_points_is_repeated_by_transform_again() {
    for (drag, locked) in [(true, false), (true, true), (false, false)] {
        let (mut s, m, square) = mesh_and_square(Point::new(300.0, 300.0), Point::new(320.0, 320.0));
        if locked {
            s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
            s.execute("object.lock", &json!({})).unwrap();
        }
        s.execute("select.anchorsMany", &json!({"items": [{"id": square.0, "anchors": [[0, 0]]}]})).unwrap();
        let list = if locked { json!([{"id": m.0, "points": [1]}]) } else { json!([]) };
        let params = json!({"dx": 4, "dy": 3, "meshPoints": list});
        if drag {
            s.begin_interaction("Move").unwrap();
            s.preview("path.moveAnchors", &params).unwrap();
            s.commit_interaction().unwrap();
        } else {
            s.execute("path.moveAnchors", &params).unwrap();
        }
        let Some(LastTransform::Matrix(by, _)) = &s.doc().unwrap().last_transform else {
            panic!("no transform to repeat: drag {drag}, locked {locked}")
        };
        assert_eq!(*by, craft_geom::Affine::translate((4.0, 3.0)));
    }
}

/// With Snap to Grid, a drag by the fill of a whole path picked together with mesh points puts the path's edges on the
/// grid, as it does for the path alone, and the points move by the same offset.
#[test]
fn a_drag_by_the_fill_snaps_the_path_picked_with_mesh_points_to_the_grid() {
    let landed = |corner: Point| {
        let (mut s, m, square) = mesh_and_square(corner, Point::new(160.0, 70.0));
        let v = ViewInfo { snap_to_grid: true, ..ViewInfo::default() };
        let (mesh, path) = (points(&s, m), points(&s, square));
        for (kind, x, y) in [(PointerKind::Down, 135.0, 45.0), (PointerKind::Drag, 171.3, 88.6), (PointerKind::Up, 171.3, 88.6)] {
            s.pointer(&PointerEvent::new(kind, x, y), v).unwrap();
        }
        (moved(&mesh, &points(&s, m)), moved(&path, &points(&s, square)).1.unwrap())
    };
    // Without mesh points, and with two of them.
    let ((none, _), alone) = landed(Point::new(80.0, -5.0));
    let ((picked, by), together) = landed(Point::new(50.0, -5.0));
    assert_eq!((none.len(), picked), (0, vec![(60.0, 10.0), (60.0, 60.0)]));
    assert!((together - alone).hypot() < 1e-9 && (by.unwrap() - alone).hypot() < 1e-9, "{together:?}, {by:?} and {alone:?}");
    assert!((alone - Vec2::new(36.3, 43.6)).hypot() > 1e-6, "the grid moved the path: {alone:?}");
}

/// The tool leaves an arrow key to the app's window when picked mesh points move with the selection, and makes the
/// same nudge when it gets the key.
#[test]
fn an_arrow_key_sent_to_the_tool_moves_the_mesh_points_with_the_selection() {
    let (mut s, m, square) = mesh_and_square(Point::new(50.0, -5.0), Point::new(110.0, 20.0));
    let (mesh, path) = (points(&s, m), points(&s, square));
    let v = ViewInfo::default();
    assert!(!s.tool_claims_key_with(ToolKey::Down, Mods::default(), v));
    s.tool_key(ToolKey::Down, Mods::default(), v).unwrap();
    let by = Some(Vec2::new(0.0, 1.0));
    assert_eq!(moved(&mesh, &points(&s, m)), (vec![(60.0, 10.0)], by));
    assert_eq!(moved(&path, &points(&s, square)), (vec![(100.0, 10.0)], by));
}

#[test]
fn an_empty_shift_marquee_keeps_a_mesh_point_picked_alone() {
    let (mut s, m, square) = mesh_and_square(Point::new(300.0, 300.0), Point::new(320.0, 320.0));
    s.execute("select.set", &json!({"ids": [m.0, square.0]})).unwrap();
    press(&mut s, m, 0, Mods::default());
    let shift = Mods { shift: true, ..Mods::default() };
    let v = ViewInfo::default();
    for (kind, at) in [(PointerKind::Down, 300.0), (PointerKind::Drag, 320.0), (PointerKind::Up, 320.0)] {
        s.pointer(&PointerEvent::new(kind, at, at).with_mods(shift), v).unwrap();
    }
    let selection = &s.doc().unwrap().selection;
    assert!(selection.contains(square) && selection.anchors.is_empty());
    let (mesh, path) = (points(&s, m), points(&s, square));
    s.tool_key(ToolKey::Down, Mods::default(), v).unwrap();
    assert_eq!(moved(&mesh, &points(&s, m)), (vec![(10.0, 10.0)], Some(Vec2::new(0.0, 1.0))));
    assert_eq!(points(&s, square), path);
}

/// A press on a mesh point that is not picked picks it alone: this drag and the next one leave the selected
/// anchor where it is.
#[test]
fn a_mesh_point_pressed_alone_leaves_the_selected_anchors() {
    let (mut s, m, square) = mesh_and_square(Point::new(50.0, -5.0), Point::new(110.0, 20.0));
    let (mesh, path) = (points(&s, m), points(&s, square));
    drag(&mut s, Point::new(10.0, 60.0), Point::new(5.0, 90.0));
    let at = points(&s, m)[2];
    drag(&mut s, at, Point::new(15.0, 120.0));
    assert_eq!(moved(&mesh, &points(&s, m)).0, [(10.0, 60.0)]);
    assert_eq!(points(&s, square), path);
}

/// Two objects selected whole move whole by the fill of one, also after a point of the mesh was picked alone.
#[test]
fn objects_selected_whole_move_whole_after_a_mesh_point_was_picked_alone() {
    let (mut s, m, square) = mesh_and_square(Point::new(300.0, 300.0), Point::new(320.0, 320.0));
    s.execute("select.set", &json!({"ids": [m.0, square.0]})).unwrap();
    press(&mut s, m, 0, Mods::default());
    let (mesh, path) = (points(&s, m), points(&s, square));
    drag(&mut s, Point::new(135.0, 45.0), Point::new(158.0, 76.0));
    assert_eq!(moved(&mesh, &points(&s, m)).0.len(), mesh.len());
    assert_eq!(moved(&path, &points(&s, square)).0.len(), path.len());
}

#[test]
fn dragging_a_whole_square_moves_the_whole_mesh_after_shift_clicking_its_points() {
    for from in [Point::new(100.0, 10.0), Point::new(135.0, 45.0)] {
        let (mut s, m, square) = mesh_and_square(Point::new(300.0, 300.0), Point::new(320.0, 320.0));
        s.execute("select.set", &json!({"ids": [m.0, square.0]})).unwrap();
        press(&mut s, m, 0, Mods::default());
        press(&mut s, m, 3, Mods { shift: true, ..Mods::default() });
        assert_eq!(s.tool_mesh_points().unwrap().len(), 2);
        let (mesh, path) = (points(&s, m), points(&s, square));
        drag(&mut s, from, from + Vec2::new(23.0, 31.0));
        let (mesh_moved, mesh_by) = moved(&mesh, &points(&s, m));
        let (path_moved, path_by) = moved(&path, &points(&s, square));
        assert_eq!((mesh_moved.len(), path_moved.len()), (mesh.len(), path.len()), "pressed at {from:?}");
        assert!((mesh_by.unwrap() - path_by.unwrap()).hypot() < 1e-9);
    }
}

/// Mesh points picked by clicks move with a whole object once a Shift marquee or a Shift-click adds an object or
/// anchors to the selection. One that only takes art or mesh points away leaves them as they were, and a drag of the
/// other selected square then moves the whole mesh.
#[test]
fn only_a_shift_gesture_that_adds_joins_the_mesh_points_clicked_before() {
    let shift = Mods { shift: true, ..Mods::default() };
    let round_square = [Point::new(90.0, -5.0), Point::new(160.0, 70.0)];
    let under_square = [Point::new(90.0, 70.0), Point::new(160.0, 40.0)];
    let on_fill = [Point::new(135.0, 45.0); 2];
    let round_point = [Point::new(75.0, 75.0), Point::new(55.0, 55.0)];
    // What of the first square is selected before the gesture, and how many mesh points move after it.
    for (selected, [from, to], moves) in [
        ("whole", round_square, 4),
        ("none", round_square, 1),
        ("top", under_square, 1),
        ("whole", on_fill, 4),
        ("none", on_fill, 1),
        ("none", round_point, 4),
    ] {
        let (mut s, m, square) = mesh_and_square(Point::new(300.0, 300.0), Point::new(320.0, 320.0));
        let what = format!("{selected} selected, from {from:?} to {to:?}");
        let other = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [m.0, other]})).unwrap();
        match selected {
            "whole" => drop(s.execute("select.add", &json!({"ids": [square.0]})).unwrap()),
            "top" => {
                let corners = points(&s, square);
                assert_eq!(corners.len(), 4);
                let top: Vec<_> = (0..4).filter(|i| corners[*i].y < 30.0).map(|i| [0, i]).collect();
                s.execute("select.anchorsMany", &json!({"items": [{"id": square.0, "anchors": top}], "mode": "add"})).unwrap();
            }
            _ => {}
        }
        press(&mut s, m, 0, Mods::default());
        if from == round_point[0] {
            press(&mut s, m, 3, shift);
        }
        for (kind, p) in [(PointerKind::Down, from), (PointerKind::Drag, to), (PointerKind::Up, to)] {
            s.pointer(&PointerEvent::new(kind, p.x, p.y).with_mods(shift), ViewInfo::default()).unwrap();
        }
        assert_eq!(s.tool_mesh_points().unwrap().iter().copied().collect::<Vec<_>>(), [(m, 0)], "{what}");
        assert!(s.doc().unwrap().selection.anchors.is_empty(), "{what}: only whole objects are selected");
        let mesh = points(&s, m);
        drag(&mut s, Point::new(235.0, 45.0), Point::new(258.0, 76.0));
        assert_eq!(moved(&mesh, &points(&s, m)).0.len(), moves, "{what}");
    }
}

/// A Shift-click on a corner or an edge of an area type's frame adds the type to the other selected objects, and the
/// mesh point clicked before then moves with them. On type that is selected already it adds nothing, and the whole
/// mesh moves.
#[test]
fn a_shift_click_on_a_type_frame_joins_the_mesh_points_when_it_adds_the_type() {
    let shift = Mods { shift: true, ..Mods::default() };
    for (at, selected, moves) in [
        (Point::new(300.0, 10.0), false, 1),
        (Point::new(350.0, 10.0), false, 1),
        (Point::new(300.0, 10.0), true, 4),
        (Point::new(350.0, 10.0), true, 4),
    ] {
        let what = format!("at {at:?}, the type selected: {selected}");
        let (mut s, m, _) = mesh_and_square(Point::new(300.0, 300.0), Point::new(320.0, 320.0));
        let other = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
        let area = json!({"width": 100, "height": 40});
        let text = s.execute("text.create", &json!({"x": 300, "y": 10, "text": "Frame", "area": area})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [m.0, other]})).unwrap();
        if selected {
            s.execute("select.add", &json!({"ids": [text]})).unwrap();
        }
        press(&mut s, m, 0, Mods::default());
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, at.x, at.y).with_mods(shift), ViewInfo::default()).unwrap();
        }
        assert!(s.doc().unwrap().selection.contains(NodeId(text)), "{what}: the type is selected");
        assert_eq!(s.tool_mesh_points().unwrap().iter().copied().collect::<Vec<_>>(), [(m, 0)], "{what}");
        let mesh = points(&s, m);
        drag(&mut s, Point::new(235.0, 45.0), Point::new(258.0, 76.0));
        assert_eq!(moved(&mesh, &points(&s, m)).0.len(), moves, "{what}");
    }
}

/// Drag the square of [`mesh_and_square`] by its fill with Direct Selection, which must move it whole, and the mesh
/// points that move by the same offset. → where those points were.
fn drag_square(s: &mut Session, m: NodeId, square: NodeId) -> Vec<(f64, f64)> {
    s.select_tool("directSelection", ViewInfo::default()).unwrap();
    let (mesh, path) = (points(s, m), points(s, square));
    drag(s, Point::new(135.0, 45.0), Point::new(158.0, 76.0));
    let (mesh_moved, mesh_by) = moved(&mesh, &points(s, m));
    let (path_moved, path_by) = moved(&path, &points(s, square));
    assert!((mesh_by.unwrap() - path_by.unwrap()).hypot() < 1e-9, "{mesh_by:?} and {path_by:?}");
    assert_eq!(path_moved.len(), path.len());
    mesh_moved
}

/// Draw a Lasso loop round the rectangle from `from` to `to`.
fn lasso(s: &mut Session, from: Point, to: Point, mods: Mods) {
    let v = ViewInfo::default();
    s.select_tool("lasso", v).unwrap();
    for (kind, x, y) in [
        (PointerKind::Down, from.x, from.y),
        (PointerKind::Drag, to.x, from.y),
        (PointerKind::Drag, to.x, to.y),
        (PointerKind::Drag, from.x, to.y),
        (PointerKind::Up, from.x, to.y),
    ] {
        s.pointer(&PointerEvent::new(kind, x, y).with_mods(mods), v).unwrap();
    }
}

/// Points a marquee picked with a whole path still move with it after each of the other tools that keep them picked
/// was chosen, by a drag of the path and by an arrow key.
#[test]
fn marquee_picks_move_with_the_selection_after_another_tool() {
    let v = ViewInfo::default();
    for tool in ["mesh", "sharedPoints", "lasso", "polygonalLasso", "eyedropper"] {
        let (mut s, m, square) = mesh_and_square(Point::new(50.0, -5.0), Point::new(160.0, 70.0));
        s.select_tool(tool, v).unwrap();
        s.select_tool("directSelection", v).unwrap();
        let (mesh, path) = (points(&s, m), points(&s, square));
        s.tool_key(ToolKey::Down, Mods::default(), v).unwrap();
        assert_eq!(moved(&mesh, &points(&s, m)).0, [(60.0, 10.0), (60.0, 60.0)], "arrow key after {tool}");
        assert_eq!(moved(&path, &points(&s, square)).0.len(), 4, "arrow key after {tool}");
        s.execute("edit.undo", &json!({})).unwrap();
        s.select_tool(tool, v).unwrap();
        assert_eq!(drag_square(&mut s, m, square), [(60.0, 10.0), (60.0, 60.0)], "drag after {tool}");
    }
}

/// The points a marquee picked still move with the selection when the tool is switched while a preview leaves them
/// unpicked and the preview is then canceled.
#[test]
fn marquee_picks_given_back_after_a_tool_switch_move_with_the_selection() {
    let (mut s, m, square) = mesh_and_square(Point::new(50.0, -5.0), Point::new(160.0, 70.0));
    s.begin_interaction("Select All").unwrap();
    s.preview("select.all", &json!({})).unwrap();
    assert!(s.tool_mesh_points().is_none());
    s.switch_tool("lasso", ViewInfo::default()).unwrap();
    s.cancel_interaction().unwrap();
    assert_eq!(s.tool_mesh_points().unwrap().len(), 2);
    assert_eq!(drag_square(&mut s, m, square), [(60.0, 10.0), (60.0, 60.0)]);
}

/// A Lasso loop round mesh points and a whole path picks them together, as a marquee does.
#[test]
fn lasso_picks_move_with_the_selection() {
    let (mut s, m, square) = mesh_and_square(Point::new(300.0, 300.0), Point::new(320.0, 320.0));
    lasso(&mut s, Point::new(50.0, -5.0), Point::new(160.0, 70.0), Mods::default());
    assert!(s.doc().unwrap().selection.anchors.is_empty(), "the square is selected whole");
    assert_eq!(drag_square(&mut s, m, square), [(60.0, 10.0), (60.0, 60.0)]);
}

/// A Shift loop that adds a path joins the mesh points clicked before to the selection, and one round a path that is
/// selected already leaves them as they were: the mesh then moves whole with a path selected whole.
#[test]
fn a_shift_loop_round_a_path_joins_the_points_picked_before() {
    let shift = Mods { shift: true, ..Mods::default() };
    for joins in [true, false] {
        let (mut s, m, square) = mesh_and_square(Point::new(300.0, 300.0), Point::new(320.0, 320.0));
        s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
        s.select_tool("mesh", ViewInfo::default()).unwrap();
        press(&mut s, m, 1, Mods::default());
        if !joins {
            s.execute("select.add", &json!({"ids": [square.0]})).unwrap();
        }
        lasso(&mut s, Point::new(90.0, -5.0), Point::new(160.0, 70.0), shift);
        assert_eq!(s.tool_mesh_points().unwrap().len(), 1);
        assert!(s.doc().unwrap().selection.anchors.is_empty(), "the square is selected whole");
        assert_eq!(drag_square(&mut s, m, square).len(), if joins { 1 } else { 4 }, "the loop adds the square: {joins}");
    }
}

#[test]
fn a_shift_loop_round_selected_segment_endpoints_joins_the_points_picked_before() {
    let (mut s, m) = mesh_session();
    let path = NodeId(s.execute("path.create", &json!({"d": "M100 20 L150 20"})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("mesh", v).unwrap();
    press(&mut s, m, 1, Mods::default());
    s.execute("select.segments", &json!({"id": path.0, "segments": [[0, 0]], "mode": "add"})).unwrap();
    assert!(s.doc().unwrap().selection.segments.contains_key(&path));
    assert_eq!(s.tool_mesh_points().unwrap().iter().copied().collect::<Vec<_>>(), [(m, 1)]);

    lasso(&mut s, Point::new(90.0, 10.0), Point::new(160.0, 30.0), Mods { shift: true, ..Mods::default() });
    s.select_tool("directSelection", v).unwrap();
    let (mesh, anchors) = (points(&s, m), points(&s, path));
    s.tool_key(ToolKey::Down, Mods::default(), v).unwrap();
    let by = Some(Vec2::new(0.0, s.prefs.keyboard_increment));
    assert_eq!(moved(&mesh, &points(&s, m)), (vec![(60.0, 10.0)], by));
    assert_eq!(moved(&anchors, &points(&s, path)), (vec![(100.0, 20.0), (150.0, 20.0)], by));
}

/// An Alt loop that takes one of the points away leaves the other one picked with the selection when a marquee
/// picked them, and by a click when clicks did.
#[test]
fn an_alt_loop_leaves_the_other_points_picked_as_they_were() {
    let alt = Mods { alt: true, ..Mods::default() };
    for marquee in [true, false] {
        let (mut s, m, square) = mesh_and_square(Point::new(50.0, -5.0), Point::new(160.0, 70.0));
        if !marquee {
            press(&mut s, m, 1, Mods::default());
            press(&mut s, m, 3, Mods { shift: true, ..Mods::default() });
            assert_eq!(s.tool_mesh_points().unwrap().len(), 2);
        }
        lasso(&mut s, Point::new(50.0, 50.0), Point::new(70.0, 70.0), alt);
        assert_eq!(s.tool_mesh_points().unwrap().len(), 1);
        assert_eq!(drag_square(&mut s, m, square).len(), if marquee { 1 } else { 4 }, "picked by a marquee: {marquee}");
    }
}

/// A marquee drawn with Direct Selection lent to the Mesh tool picks the points with the selection.
#[test]
fn a_marquee_of_the_lent_direct_selection_picks_points_with_the_selection() {
    let (mut s, m, square) = mesh_and_square(Point::new(300.0, 300.0), Point::new(320.0, 320.0));
    let v = ViewInfo::default();
    s.select_tool("mesh", v).unwrap();
    for (kind, x, y) in [(PointerKind::Down, 50.0, -5.0), (PointerKind::Drag, 160.0, 70.0), (PointerKind::Up, 160.0, 70.0)] {
        s.pointer(&PointerEvent::new(kind, x, y).with_mods(Mods { cmd: true, ..Mods::default() }), v).unwrap();
    }
    assert_eq!((s.tool_id(), s.tool_mesh_points().unwrap().len()), ("mesh", 2));
    assert_eq!(drag_square(&mut s, m, square), [(60.0, 10.0), (60.0, 60.0)]);
}

/// Points a marquee picked with a whole path move with it in a drag of one of them by Direct Selection lent to the
/// Mesh tool.
#[test]
fn the_lent_direct_selection_moves_marquee_picks_with_the_selection() {
    let (mut s, m, square) = mesh_and_square(Point::new(50.0, -5.0), Point::new(160.0, 70.0));
    let v = ViewInfo::default();
    s.select_tool("mesh", v).unwrap();
    let (mesh, path) = (points(&s, m), points(&s, square));
    for (kind, x, y) in [(PointerKind::Down, 60.0, 10.0), (PointerKind::Drag, 83.0, 41.0), (PointerKind::Up, 83.0, 41.0)] {
        s.pointer(&PointerEvent::new(kind, x, y).with_mods(Mods { cmd: true, ..Mods::default() }), v).unwrap();
    }
    assert_eq!(s.tool_id(), "mesh");
    let (points_moved, by) = moved(&mesh, &points(&s, m));
    assert_eq!(points_moved, [(60.0, 10.0), (60.0, 60.0)]);
    let (anchors_moved, anchors_by) = moved(&path, &points(&s, square));
    assert_eq!(anchors_moved.len(), 4);
    assert!((by.unwrap() - anchors_by.unwrap()).hypot() < 1e-9, "{by:?} and {anchors_by:?}");
}

/// A Shift marquee of the lent Direct Selection that adds a path and no mesh point joins the point picked before to
/// the selection.
#[test]
fn a_shift_marquee_of_the_lent_direct_selection_joins_the_point_picked_before() {
    let (mut s, m, square) = mesh_and_square(Point::new(300.0, 300.0), Point::new(320.0, 320.0));
    s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("mesh", v).unwrap();
    press(&mut s, m, 1, Mods::default());
    for (kind, x, y) in [(PointerKind::Down, 90.0, -5.0), (PointerKind::Drag, 160.0, 70.0), (PointerKind::Up, 160.0, 70.0)] {
        s.pointer(&PointerEvent::new(kind, x, y).with_mods(Mods { cmd: true, shift: true, ..Mods::default() }), v).unwrap();
    }
    assert_eq!((s.tool_id(), s.tool_mesh_points().unwrap().len()), ("mesh", 1));
    let selection = &s.doc().unwrap().selection;
    assert!(selection.contains(square) && selection.anchors.is_empty(), "the square is selected whole");
    assert_eq!(drag_square(&mut s, m, square), [(60.0, 10.0)]);
}

/// A Shift loop that adds a mesh point joins it and the point clicked before to the path selected already.
#[test]
fn a_shift_loop_round_a_mesh_point_joins_the_points_to_the_selection() {
    let (mut s, m, square) = mesh_and_square(Point::new(300.0, 300.0), Point::new(320.0, 320.0));
    s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
    s.select_tool("mesh", ViewInfo::default()).unwrap();
    press(&mut s, m, 1, Mods::default());
    s.execute("select.add", &json!({"ids": [square.0]})).unwrap();
    lasso(&mut s, Point::new(50.0, 50.0), Point::new(70.0, 70.0), Mods { shift: true, ..Mods::default() });
    assert_eq!(s.tool_mesh_points().unwrap().len(), 2);
    assert_eq!(drag_square(&mut s, m, square), [(60.0, 10.0), (60.0, 60.0)]);
}

/// A point picked alone with the lent Direct Selection is no longer picked with the selection: the mesh moves whole
/// with the path.
#[test]
fn a_point_the_lent_direct_selection_picks_alone_leaves_the_selection() {
    let (mut s, m, square) = mesh_and_square(Point::new(50.0, -5.0), Point::new(160.0, 70.0));
    s.select_tool("mesh", ViewInfo::default()).unwrap();
    press(&mut s, m, 0, Mods { cmd: true, ..Mods::default() });
    assert_eq!((s.tool_id(), s.tool_mesh_points().unwrap().len()), ("mesh", 1));
    assert!(s.doc().unwrap().selection.contains(square));
    assert_eq!(drag_square(&mut s, m, square).len(), 4);
}

/// A click of the Mesh tool on one of the points a marquee picked on two meshes picks it alone: with a path added to
/// the selection, the clicked mesh moves whole.
#[test]
fn a_mesh_tool_click_among_marquee_picks_of_two_meshes_picks_the_point_alone() {
    let (mut s, m, square) = mesh_and_square(Point::new(300.0, 300.0), Point::new(320.0, 320.0));
    let other = s.execute("shape.rectangle", &json!({"x": 10, "y": 100, "width": 50, "height": 50})).unwrap()["id"].clone();
    s.execute("object.mesh.create", &json!({"ids": [other], "rows": 1, "cols": 1})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    drag(&mut s, Point::new(50.0, -5.0), Point::new(80.0, 170.0));
    assert_eq!(s.tool_mesh_points().unwrap().len(), 4);
    s.select_tool("mesh", ViewInfo::default()).unwrap();
    press(&mut s, m, 1, Mods::default());
    assert_eq!(s.tool_mesh_points().unwrap().iter().copied().collect::<Vec<_>>(), [(m, 1)]);
    s.execute("select.add", &json!({"ids": [square.0]})).unwrap();
    assert_eq!(drag_square(&mut s, m, square).len(), 4);
}

#[test]
fn a_mesh_tool_click_that_deselects_a_path_picks_the_point_alone() {
    for picks_square in [true, false] {
        let (mut s, m, square) = mesh_and_square(Point::new(300.0, 300.0), Point::new(320.0, 320.0));
        // Put the lower right mesh point below the square.
        s.execute("object.mesh.movePoint", &json!({"id": m.0, "index": 3, "x": 60, "y": 80})).unwrap();
        let right = if picks_square { 160.0 } else { 80.0 };
        drag(&mut s, Point::new(50.0, -5.0), Point::new(right, 70.0));
        assert_eq!(s.tool_mesh_points().unwrap().iter().copied().collect::<Vec<_>>(), [(m, 1)]);
        let selection = &s.doc().unwrap().selection;
        assert_eq!(selection.contains(square), picks_square);
        assert!(selection.anchors.is_empty());

        s.select_tool("mesh", ViewInfo::default()).unwrap();
        press(&mut s, m, 1, Mods::default());
        assert_eq!(s.doc().unwrap().selection.objects, [m]);
        assert_eq!(s.tool_mesh_points().unwrap().iter().copied().collect::<Vec<_>>(), [(m, 1)]);
        s.execute("select.add", &json!({"ids": [square.0]})).unwrap();
        assert_eq!(drag_square(&mut s, m, square).len(), if picks_square { 4 } else { 1 }, "marquee picked the square: {picks_square}");
    }
}

/// A click, without a drag, on one of the picked mesh points picks it alone, and one on the selected anchor
/// selects that alone and lets the mesh points go. Neither is an undo step.
#[test]
fn a_click_on_a_picked_mesh_point_or_anchor_picks_it_alone() {
    let (mut s, m, square) = mesh_and_square(Point::new(50.0, -5.0), Point::new(110.0, 70.0));
    assert_eq!(s.tool_mesh_points().unwrap().len(), 2);
    let undo = s.doc().unwrap().history.undo.len();
    press(&mut s, m, 1, Mods::default());
    assert_eq!(s.tool_mesh_points().unwrap().iter().copied().collect::<Vec<_>>(), [(m, 1)]);
    s.execute("select.anchorsMany", &json!({"items": [{"id": square.0, "anchors": [[0, 0]]}, {"id": m.0, "anchors": []}]})).unwrap();
    assert!(s.tool_mesh_points().is_some());
    let corner = points(&s, square)[0];
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, corner.x, corner.y), ViewInfo::default()).unwrap();
    }
    assert!(s.tool_mesh_points().is_none());
    assert_eq!(s.doc().unwrap().selection.objects, [square]);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

/// A command from outside the tool that renumbers the mesh's points during a drag from a path's anchor ends the
/// drag without an edit of its own.
#[test]
fn an_anchor_drag_ends_when_the_picked_mesh_points_are_renumbered() {
    let (mut s, m, square) = mesh_and_square(Point::new(50.0, -5.0), Point::new(110.0, 20.0));
    let path = points(&s, square);
    let v = ViewInfo::default();
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 10.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 123.0, 41.0), v).unwrap();
    assert!(s.doc().unwrap().interaction.is_some());
    s.execute("object.mesh.addLine", &json!({"id": m.0, "x": 35, "y": 35})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 123.0, 41.0), v).unwrap();
    assert!(s.doc().unwrap().interaction.is_none());
    assert_eq!(points(&s, square), path);
    assert!(points(&s, m).contains(&Point::new(60.0, 10.0)), "the picked point is back where it was");
}

/// A command that renumbers the mesh's points between the press on a picked point, or on the line between two, and
/// the first movement drops the press: the path picked with them stays where it is.
#[test]
fn a_press_on_picked_mesh_points_is_dropped_when_they_are_renumbered() {
    let v = ViewInfo::default();
    for (x, y) in [(60.0, 10.0), (59.0, 35.0)] {
        for right in [110.0, 160.0] {
            let (mut s, m, square) = mesh_and_square(Point::new(50.0, -5.0), Point::new(right, 70.0));
            let path = points(&s, square);
            s.pointer(&PointerEvent::new(PointerKind::Down, x, y), v).unwrap();
            s.execute("object.mesh.addLine", &json!({"id": m.0, "x": 35, "y": 35})).unwrap();
            let mesh = points(&s, m);
            assert_eq!(mesh.len(), 9);
            for kind in [PointerKind::Drag, PointerKind::Up] {
                s.pointer(&PointerEvent::new(kind, x + 23.0, y + 31.0), v).unwrap();
            }
            assert!(s.doc().unwrap().interaction.is_none());
            assert_eq!((points(&s, m), points(&s, square)), (mesh, path), "pressed at ({x}, {y}), marquee to {right}");
        }
    }
}

/// A drag by the fill of a path selected whole ends the same way.
#[test]
fn a_whole_path_drag_ends_when_the_picked_mesh_points_are_renumbered() {
    let (mut s, m, square) = mesh_and_square(Point::new(50.0, -5.0), Point::new(160.0, 70.0));
    assert!(s.doc().unwrap().selection.anchors.is_empty(), "the square is selected whole");
    let path = points(&s, square);
    let v = ViewInfo::default();
    s.pointer(&PointerEvent::new(PointerKind::Down, 135.0, 45.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 158.0, 76.0), v).unwrap();
    assert!(s.doc().unwrap().interaction.is_some());
    s.execute("object.mesh.addLine", &json!({"id": m.0, "x": 35, "y": 35})).unwrap();
    assert!(s.doc().unwrap().interaction.is_none());
    s.pointer(&PointerEvent::new(PointerKind::Up, 158.0, 76.0), v).unwrap();
    assert!(s.doc().unwrap().interaction.is_none());
    assert_eq!(points(&s, square), path);
    assert!(points(&s, m).contains(&Point::new(60.0, 10.0)), "the picked point is back where it was");
}

/// Mesh points stay picked when a panel selects only the square. A drag of the square moves none of them, so a
/// `document.patch` that renumbers them leaves the drag going.
#[test]
fn a_drag_goes_on_when_picked_points_of_an_unselected_mesh_are_renumbered() {
    let (mut s, m, square) = mesh_and_square(Point::new(50.0, -5.0), Point::new(160.0, 70.0));
    s.execute("select.set", &json!({"ids": [square.0]})).unwrap();
    assert_eq!(s.tool_mesh_points().unwrap().len(), 2, "the mesh points stay picked");
    let path = points(&s, square);
    let v = ViewInfo::default();
    s.pointer(&PointerEvent::new(PointerKind::Down, 135.0, 45.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 145.0, 60.0), v).unwrap();
    assert!(s.doc().unwrap().interaction.is_some());
    let mut grown = s.doc().unwrap().doc.node(m).unwrap().clone();
    let NodeKind::Mesh(mesh) = &mut grown.kind else { panic!("expected a gradient mesh") };
    mesh.add_lines_at(Point::new(35.0, 35.0), 0.0).unwrap();
    let base = s.execute("document.inspect", &json!({})).unwrap();
    let patch = json!({"uid": base["uid"], "revision": base["revision"], "identity": base["identity"], "replace": [grown]});
    s.execute("document.patch", &patch).unwrap();
    assert!(s.doc().unwrap().interaction.is_some(), "the drag goes on");
    let patched = points(&s, m);
    assert_eq!(patched.len(), 9);
    for kind in [PointerKind::Drag, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 158.0, 76.0), v).unwrap();
    }
    let (anchors_moved, by) = moved(&path, &points(&s, square));
    assert_eq!(anchors_moved.len(), 4);
    assert!(by.unwrap().hypot() > 20.0, "{by:?}");
    assert_eq!(points(&s, m), patched, "no mesh point moves");
}

/// A tool's drag that previews `object.nudge` ends when a command from outside the tool renumbers the mesh points
/// it names.
#[test]
fn a_nudge_preview_ends_when_its_mesh_points_are_renumbered() {
    use vectorcraft_tools::Action;
    let (mut s, m) = mesh_session();
    let nudge = json!({"dx": 1, "meshPoints": [{"id": m.0, "points": [1]}]});
    s.apply_actions(vec![Action::Begin("Move".into()), Action::Preview("object.nudge".into(), nudge)]).unwrap();
    assert!(s.doc().unwrap().interaction.is_some());
    s.execute("object.mesh.addLine", &json!({"id": m.0, "x": 35, "y": 35})).unwrap();
    assert!(s.doc().unwrap().interaction.is_none());
}

#[test]
fn committing_a_mesh_point_nudge_preview_keeps_transform_again() {
    let (mut s, m) = mesh_session();
    s.execute("object.move", &json!({"dx": 12, "dy": 15})).unwrap();
    let last = s.doc().unwrap().last_transform.clone().unwrap();
    let mesh = points(&s, m);
    s.begin_interaction("Move").unwrap();
    s.preview("object.nudge", &json!({"dy": 1, "meshPoints": [{"id": m.0, "points": [1]}]})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(moved(&mesh, &points(&s, m)).0, [(mesh[1].x, mesh[1].y)]);
    assert_eq!(s.doc().unwrap().last_transform.as_ref(), Some(&last));
}

/// `path.moveAnchors` and `object.nudge` refuse `meshPoints` that name no point or a locked mesh, and a copy of
/// whole objects with them; a move by 0 and an empty list of points record no undo step.
#[test]
fn mesh_points_that_cannot_move_are_refused() {
    let (mut s, m, square) = mesh_and_square(Point::new(50.0, -5.0), Point::new(110.0, 20.0));
    let before = (points(&s, m), points(&s, square));
    let undo = s.doc().unwrap().history.undo.len();
    for command in ["path.moveAnchors", "object.nudge"] {
        let mut refused = |list: Value, why: &str| {
            let error = s.execute(command, &json!({"dx": 1, "dy": 0, "meshPoints": list})).unwrap_err().to_string();
            assert!(error.contains(why), "{command}: {error}");
        };
        refused(json!([{"id": m.0, "points": [4]}]), "index out of range");
        refused(json!([{"id": square.0, "points": [0]}]), "not a gradient mesh");
        refused(json!([{"id": m.0, "anchors": [0]}]), "unknown parameter `meshPoints[0].anchors`");
        refused(json!(3), "`meshPoints` must be a list");
        s.execute(command, &json!({"dx": 0, "dy": 0, "meshPoints": [{"id": m.0, "points": [1]}]})).unwrap();
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
    let nudge = |extra: Value| {
        let mut p = json!({"dx": 1, "dy": 0, "meshPoints": [{"id": m.0, "points": [1]}]});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        p
    };
    for (extra, why) in [
        (json!({"copy": true}), "copies whole objects"),
        (json!({"objects": false}), "`objects` is false"),
        (json!({"typeAreas": true}), "`meshPoints` and `typeAreas: true` cannot be used together"),
    ] {
        let error = s.execute("object.nudge", &nudge(extra)).unwrap_err().to_string();
        assert!(error.contains(why), "{error}");
    }
    s.execute("path.moveAnchors", &json!({"dx": 5, "dy": 0, "meshPoints": [{"id": m.0, "points": []}]})).unwrap();
    assert_eq!((points(&s, m), points(&s, square)), before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    s.execute("select.set", &json!({"ids": [square.0]})).unwrap();
    s.execute("object.lock", &json!({"ids": [m.0]})).unwrap();
    s.execute("select.set", &json!({"ids": [square.0]})).unwrap();
    let error = s.execute("path.moveAnchors", &json!({"dx": 5, "dy": 0, "meshPoints": [{"id": m.0, "points": [1]}]})).unwrap_err().to_string();
    assert!(error.contains("locked, hidden or outside"), "{error}");
    assert_eq!((points(&s, m), points(&s, square)), before);
}

/// A mesh inside a group that moves whole goes along with it once, and Transform Again does not repeat a move
/// that left other mesh points in place.
#[test]
fn listed_mesh_points_move_once_and_are_not_repeated() {
    let (mut s, m, square) = mesh_and_square(Point::new(50.0, -5.0), Point::new(110.0, 20.0));
    let mesh = points(&s, m);
    let list = json!([{"id": m.0, "points": [1]}]);
    s.execute("path.moveAnchors", &json!({"dx": 4, "dy": 3, "meshPoints": list})).unwrap();
    assert_eq!(moved(&mesh, &points(&s, m)), (vec![(60.0, 10.0)], Some(Vec2::new(4.0, 3.0))));
    assert!(s.doc().unwrap().last_transform.is_none());
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [m.0, square.0]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [group]})).unwrap();
    s.execute("path.moveAnchors", &json!({"dx": 4, "dy": 3, "meshPoints": list})).unwrap();
    let (all, by) = moved(&mesh, &points(&s, m));
    assert_eq!((all.len(), by), (mesh.len(), Some(Vec2::new(4.0, 3.0))));
}

/// The listed anchors of a top object envelope's outline move with a selected anchor, and its other anchors stay.
#[test]
fn listed_outline_anchors_of_an_envelope_move_with_the_selection() {
    let (mut s, _, square) = mesh_and_square(Point::new(300.0, 300.0), Point::new(320.0, 320.0));
    let mut ids = vec![];
    for x in [300, 400] {
        ids.push(s.execute("shape.rectangle", &json!({"x": x, "y": 100, "width": 50, "height": 50})).unwrap()["id"].clone());
    }
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    let envelope = NodeId(s.execute("object.envelope.makeWithTopObject", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.anchorsMany", &json!({"items": [{"id": square.0, "anchors": [[0, 0]]}, {"id": envelope.0, "anchors": []}]})).unwrap();
    let (outline, path) = (points(&s, envelope), points(&s, square));
    let error = s.execute("path.moveAnchors", &json!({"dx": 4, "dy": 3, "meshPoints": [{"id": envelope.0, "points": [9]}]})).unwrap_err();
    assert!(error.to_string().contains("index out of range"), "{error}");
    s.execute("path.moveAnchors", &json!({"dx": 4, "dy": 3, "meshPoints": [{"id": envelope.0, "points": [2]}]})).unwrap();
    let by = Some(Vec2::new(4.0, 3.0));
    assert_eq!(moved(&outline, &points(&s, envelope)), (vec![(outline[2].x, outline[2].y)], by));
    assert_eq!(moved(&path, &points(&s, square)), (vec![(path[0].x, path[0].y)], by));
}
