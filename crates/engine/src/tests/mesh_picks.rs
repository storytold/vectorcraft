//! Gradient mesh points picked with one of the tools that pick them (the Mesh tool, Direct
//! Selection, the Lasso, the Polygonal Lasso) stay picked when another of them is chosen, or lent
//! for a Cmd-click, so a fill color then recolors just them.

use serde_json::json;
use vectorcraft_color::Color;
use vectorcraft_doc::NodeKind;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::*;

/// A session with a selected 1 x 1 gradient mesh (four white points) at (10, 10), 50 pt square.
fn mesh_session() -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let m = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());
    s.execute("object.mesh.create", &json!({"ids": [m.0], "rows": 1, "cols": 1})).unwrap();
    s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
    (s, m)
}

fn colors(s: &Session, m: NodeId) -> Vec<Color> {
    match &s.doc().unwrap().doc.node(m).unwrap().kind {
        NodeKind::Mesh(g) => g.points.iter().map(|p| p.color).collect(),
        k => panic!("not a mesh: {k:?}"),
    }
}

fn sliding_mesh(s: &Session, id: NodeId) -> vectorcraft_doc::live::GradientMesh {
    let NodeKind::Mesh(mesh) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("expected a gradient mesh") };
    mesh.clone()
}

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

/// A second press during a drag picks a point of another mesh while the preview still names the
/// first one. A command that adds a row to the first mesh ends the drag, so its preview moves no
/// point of the renumbered mesh.
#[test]
fn a_command_that_renumbers_the_previewed_mesh_ends_the_drag_after_a_press_on_another_mesh() {
    let (mut s, id) = mesh_session();
    s.execute("object.mesh.addLine", &json!({"id": id.0, "x": 35, "y": 35})).unwrap();
    let other = s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.mesh.create", &json!({"ids": [other], "rows": 1, "cols": 1})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0, other]})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("directSelection", v).unwrap();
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

/// Opens a panel's preview that moves the rectangle `other`, and returns its interaction's id.
fn panel_move(s: &mut Session, other: u64) -> u64 {
    s.execute("select.set", &json!({"ids": [other]})).unwrap();
    s.begin_interaction("Panel Move").unwrap();
    s.preview("object.move", &json!({"dx": 30, "dy": 30})).unwrap();
    s.doc().unwrap().interaction.as_ref().unwrap().id
}

/// A drag that starts over when a modifier changes (an artboard's move becomes a copy, a handle's
/// scale a distortion, a ruler guide leaves the canvas and comes back) does not join a preview a
/// panel opened after the drag's own interaction ended. The next press opens an interaction of its own, and
/// so does the same press once the panel's preview is closed.
#[test]
fn an_ended_drag_that_starts_over_leaves_a_later_preview_alone() {
    let v = ViewInfo::default();
    let (alt, cmd) = (Mods { alt: true, ..Mods::default() }, Mods { cmd: true, ..Mods::default() });
    for gesture in ["artboard", "freeTransform", "ruler guide"] {
        for (real_time, closed_first) in [(true, false), (false, false), (true, true), (false, true)] {
            let at = format!("{gesture}, real time {real_time}, panel closed first {closed_first}");
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
            s.prefs.real_time_drawing = real_time;
            let mut rect =
                |x: i32, w: i32| s.execute("shape.rectangle", &json!({"x": x, "y": x, "width": w, "height": w})).unwrap()["id"].as_u64().unwrap();
            let (other, dragged) = (rect(300, 20), rect(100, 50));
            let guide = gesture == "ruler guide";
            let (start, mods) = match gesture {
                "artboard" => (50.0, alt),
                _ => (150.0, cmd),
            };
            s.execute("select.set", &json!({"ids": [dragged]})).unwrap();
            if !guide {
                s.select_tool(gesture, v).unwrap();
            }
            let send = |s: &mut Session, kind: PointerKind, d: f64, mods: Mods, on_canvas: bool| {
                let ev = PointerEvent::new(kind, start + d, start + d).with_mods(mods);
                if guide { s.ruler_guide(true, &ev, on_canvas, v).unwrap() } else { drop(s.pointer(&ev, v).unwrap()) }
            };
            if !guide {
                send(&mut s, PointerKind::Down, 0.0, Mods::default(), true);
            }
            send(&mut s, PointerKind::Drag, 10.0, Mods::default(), true);
            send(&mut s, PointerKind::Drag, 20.0, Mods::default(), true);
            assert!(s.interaction_joined_by_tool(), "{at}: the drag is under way");
            s.commit_interaction().unwrap();

            let opened = panel_move(&mut s, other);
            let (shown, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
            let joined = |s: &Session| s.doc().unwrap().interaction.as_ref().map(|it| (it.id, it.tool_joined));
            // The modifier changes, or the guide leaves the canvas and comes back.
            let restart = |s: &mut Session| {
                if guide {
                    send(s, PointerKind::Drag, 25.0, Mods::default(), false);
                }
                send(s, PointerKind::Drag, 30.0, if guide { Mods::default() } else { mods }, true);
            };
            restart(&mut s);
            if closed_first {
                s.commit_interaction().unwrap();
                assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "{at}: the panel's move is one step");
                if !guide {
                    send(&mut s, PointerKind::Drag, 35.0, Mods::default(), true);
                }
                restart(&mut s);
                assert!(s.interaction_joined_by_tool(), "{at}: the drag has its own interaction again");
                send(&mut s, PointerKind::Up, 30.0, if guide { Mods::default() } else { mods }, true);
                assert_eq!(s.doc().unwrap().history.undo.len(), undo + 2, "{at}: the drag is a step of its own");
                continue;
            }
            assert_eq!(joined(&s), Some((opened, false)), "{at}: the restarted drag does not join the panel's preview");
            send(&mut s, PointerKind::Drag, 40.0, if guide { Mods::default() } else { mods }, true);
            send(&mut s, PointerKind::Up, 40.0, if guide { Mods::default() } else { mods }, true);
            assert_eq!(joined(&s), Some((opened, false)), "{at}: the release does not close the panel's preview");
            let d = s.doc().unwrap();
            assert_eq!((&d.doc.layers, &d.doc.artboards), (&shown.layers, &shown.artboards), "{at}: the panel's preview stays as it was");
            assert_eq!(d.history.undo.len(), undo, "{at}: nothing is committed");
            s.commit_interaction().unwrap();

            // The next drag starts on the center of the object the panel moved.
            let center = 340.0 - start;
            if !guide {
                send(&mut s, PointerKind::Down, center, Mods::default(), true);
            }
            send(&mut s, PointerKind::Drag, center + 20.0, Mods::default(), true);
            send(&mut s, PointerKind::Up, center + 20.0, Mods::default(), true);
            assert!(s.doc().unwrap().interaction.is_none(), "{at}");
            assert_eq!(s.doc().unwrap().history.undo.len(), undo + 2, "{at}: the next drag is one step");
        }
    }
}

/// A new ruler guide that leaves the canvas closes its drag. A preview a panel opens before the guide
/// comes back is not joined, whether the guide's interaction was still open when it left or had
/// already ended. The next guide is one undo step.
#[test]
fn a_guide_that_comes_back_to_the_canvas_leaves_a_preview_opened_meanwhile_alone() {
    let v = ViewInfo::default();
    for (real_time, ended) in [(true, true), (true, false), (false, true), (false, false)] {
        let at = format!("real time {real_time}, ended before it left {ended}");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        s.prefs.real_time_drawing = real_time;
        let other = s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let send = |s: &mut Session, kind: PointerKind, x: f64, on_canvas: bool| {
            s.ruler_guide(true, &PointerEvent::new(kind, x, 50.0), on_canvas, v).unwrap();
        };
        send(&mut s, PointerKind::Drag, 100.0, true);
        assert!(s.interaction_joined_by_tool(), "{at}: the guide shows");
        if ended {
            s.commit_interaction().unwrap();
        }
        send(&mut s, PointerKind::Drag, 110.0, false);
        assert!(s.doc().unwrap().interaction.is_none(), "{at}: the guide left the canvas");

        let opened = panel_move(&mut s, other);
        let (shown, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
        for (kind, x) in [(PointerKind::Drag, 120.0), (PointerKind::Drag, 130.0), (PointerKind::Up, 130.0)] {
            send(&mut s, kind, x, true);
            let d = s.doc().unwrap();
            let open = d.interaction.as_ref().map(|it| (it.id, it.tool_joined));
            assert_eq!(open, Some((opened, false)), "{at}, {kind:?}: the guide does not join the panel's preview");
            assert_eq!(d.doc.layers, shown.layers, "{at}, {kind:?}: the panel's preview stays as it was");
        }
        s.commit_interaction().unwrap();
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "{at}: the panel's move is one step");

        send(&mut s, PointerKind::Drag, 140.0, true);
        send(&mut s, PointerKind::Up, 140.0, true);
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 2, "{at}: the next guide is one step");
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

/// Click mesh point `i` of `m` with the active tool.
fn press(s: &mut Session, m: NodeId, i: usize, mods: Mods) {
    let q = match &s.doc().unwrap().doc.node(m).unwrap().kind {
        NodeKind::Mesh(g) => g.points[i].p,
        k => panic!("not a mesh: {k:?}"),
    };
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, q.x, q.y).with_mods(mods), ViewInfo::default()).unwrap();
    }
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

/// Delete with a point of a gradient mesh picked removes the mesh lines through it and keeps the
/// mesh selected, in one undo step that the journal repeats. A picked corner has no line to remove:
/// alone it is an error that changes nothing. With every point picked, or none after Select All,
/// the mesh is deleted.
#[test]
fn delete_removes_the_mesh_lines_through_the_picked_points() {
    let (mut s, m) = mesh_session();
    let plain = sliding_mesh(&s, m);
    s.execute("object.mesh.addLine", &json!({"id": m.0, "x": 35, "y": 35})).unwrap();
    let lined = sliding_mesh(&s, m);
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let n = undo(&s);
    let legacy = json!({"points": [{"id": m.0, "index": 4}]});
    assert!(matches!(s.execute("edit.clear", &legacy), Err(EngineError::BadParams { .. })));
    assert!(matches!(s.execute("edit.clear", &json!({"points": [], "meshPoints": []})), Err(EngineError::BadParams { .. })));
    assert_eq!((sliding_mesh(&s, m), undo(&s)), (lined.clone(), n));
    for tool in ["directSelection", "mesh", "eyedropper"] {
        let picking_tool = if tool == "eyedropper" { "mesh" } else { tool };
        s.select_tool(picking_tool, ViewInfo::default()).unwrap();
        press(&mut s, m, 4, Mods::default());
        if tool != picking_tool {
            s.select_tool(tool, ViewInfo::default()).unwrap();
        }
        s.execute("edit.clear", &json!({})).unwrap();
        assert_eq!((sliding_mesh(&s, m).rows, sliding_mesh(&s, m).cols), (1, 1), "{tool}");
        assert_eq!(colors(&s, m), plain.points.iter().map(|q| q.color).collect::<Vec<_>>());
        assert_eq!((undo(&s), &s.doc().unwrap().selection.objects), (n + 1, &vec![m]));
        assert!(s.tool_held_mesh_points().is_none());
        let after = sliding_mesh(&s, m);
        let (cmd, params) = s.journal.last().unwrap().clone();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(sliding_mesh(&s, m), lined);
        s.execute(&cmd, &params).unwrap();
        assert_eq!(sliding_mesh(&s, m), after, "the journal repeats it with nothing picked");
        s.execute("edit.undo", &json!({})).unwrap();
    }
    s.select_tool("mesh", ViewInfo::default()).unwrap();
    // A point on the top edge has only its column, and a corner picked with it has nothing to add.
    press(&mut s, m, 1, Mods::default());
    press(&mut s, m, 8, Mods { shift: true, ..Default::default() });
    s.execute("edit.clear", &json!({})).unwrap();
    assert_eq!((sliding_mesh(&s, m).rows, sliding_mesh(&s, m).cols), (2, 1));
    s.execute("edit.undo", &json!({})).unwrap();

    press(&mut s, m, 0, Mods::default());
    let n = undo(&s);
    assert!(matches!(s.execute("edit.clear", &json!({})), Err(EngineError::BadParams { .. })));
    assert_eq!((sliding_mesh(&s, m), undo(&s)), (lined, n));
    s.set_tool_option("meshPoints", &(0..9).map(|i| json!({"id": m.0, "index": i})).collect());
    s.execute("edit.clear", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(m).is_none(), "every point picked");
    s.execute("edit.undo", &json!({})).unwrap();

    let whole: [&[&str]; 4] = [&["select.all"], &["select.allOnArtboard"], &["select.inverse", "select.inverse"], &["select.object.allOnSameLayers"]];
    for commands in whole {
        press(&mut s, m, 4, Mods::default());
        assert!(s.tool_mesh_points().is_some());
        for command in commands {
            s.execute(command, &json!({})).unwrap();
        }
        s.execute("edit.clear", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.node(m).is_none(), "{commands:?} selects the mesh whole");
        s.execute("edit.undo", &json!({})).unwrap();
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
