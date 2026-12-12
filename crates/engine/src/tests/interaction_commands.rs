//! A command run from outside the tool (a panel, a menu item, an automation client) while a tool's drag is
//! in progress is a step of its own, before the drag's: the drag's next preview, its release and
//! Escape keep the command's edit, and the release still draws what the drag drew, with Real-time
//! Drawing on and off.

use craft_geom::Rect;
use serde_json::json;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

use crate::*;

/// The view the gestures run in: page coordinates, with Smart Guides off so nothing snaps.
fn view() -> ViewInfo {
    ViewInfo { smart_guides: false, ..ViewInfo::default() }
}

/// Feed the pointer event `(kind, x, y)` to the active tool.
fn pointer(s: &mut Session, kind: PointerKind, x: f64, y: f64) {
    s.pointer(&PointerEvent::new(kind, x, y), view()).unwrap();
}

/// A new 400 × 400 pt document with Real-time Drawing `real_time`, holding one 20 × 20 pt rectangle
/// (returned), nothing selected, and the Rectangle tool chosen.
fn session(real_time: bool) -> (Session, NodeId) {
    let mut s = Session::new();
    s.prefs.real_time_drawing = real_time;
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let other = s.doc().unwrap().selection.objects[0];
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("rectangle", view()).unwrap();
    (s, other)
}

fn visible(s: &Session, id: NodeId) -> bool {
    s.doc().unwrap().doc.node(id).expect("the object is in the document").visible
}

/// The objects of the document's first layer.
fn objects(s: &Session) -> usize {
    s.doc().unwrap().doc.layers[0].children().map_or(0, Vec::len)
}

/// The commands journaled from entry `start` on.
fn journaled(s: &Session, start: usize) -> Vec<String> {
    s.journal.iter().skip(start).map(|(id, _)| id.clone()).collect()
}

#[test]
fn a_command_during_a_drag_is_a_step_of_its_own_before_the_drag() {
    for real_time in [true, false] {
        let (mut s, other) = session(real_time);
        let (steps, start) = (s.doc().unwrap().history.undo.len(), s.journal.len());
        pointer(&mut s, PointerKind::Down, 100.0, 100.0);
        pointer(&mut s, PointerKind::Drag, 150.0, 150.0);
        s.execute("object.hide", &json!({"ids": [other.0]})).unwrap();
        assert!(!visible(&s, other), "real time {real_time}: the command hides the object at once");
        pointer(&mut s, PointerKind::Drag, 200.0, 180.0);
        assert!(!visible(&s, other), "real time {real_time}: the drag's next preview keeps the command's edit");
        pointer(&mut s, PointerKind::Up, 200.0, 180.0);
        assert!(!visible(&s, other), "real time {real_time}: the release keeps the command's edit");
        assert_eq!(objects(&s), 2, "real time {real_time}: the release draws the rectangle");
        let drawn = s.doc().unwrap().selection.objects[0];
        assert_ne!(drawn, other);
        assert_eq!(s.doc().unwrap().doc.bounds_of(&[drawn], false), Some(Rect::new(100.0, 100.0, 200.0, 180.0)), "real time {real_time}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 2, "real time {real_time}: the command and the drag are a step each");
        assert_eq!(journaled(&s, start), ["object.hide", "shape.rectangle"], "real time {real_time}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(objects(&s), 1, "real time {real_time}: Undo takes back the drawn rectangle");
        assert!(!visible(&s, other), "real time {real_time}: and leaves the command's edit");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(visible(&s, other), "real time {real_time}: the next Undo takes back the command's edit");
    }
}

/// A drag that settles typing whose preview left the document as it was still owns the interaction
/// it begins: a command run during the drag is a step of its own, and the drag's next preview keeps
/// its edit.
#[test]
fn a_command_during_a_drag_that_settled_unchanged_typing_is_a_step_of_its_own() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, other) = session(real_time);
        s.begin_interaction("Typing").unwrap();
        // A preview that fails when settling applies it, so settling leaves the document as it was.
        s.doc_mut().unwrap().interaction.as_mut().unwrap().preview = Some(("test.noSuchCommand".into(), json!({})));
        assert!(crate::cmd::typing_in_progress(&s), "{at}: typing is in progress");
        let (steps, start) = (s.doc().unwrap().history.undo.len(), s.journal.len());
        pointer(&mut s, PointerKind::Down, 100.0, 100.0);
        pointer(&mut s, PointerKind::Drag, 150.0, 150.0);
        assert!(!crate::cmd::typing_in_progress(&s), "{at}: the drag settles the typing");
        s.execute("object.hide", &json!({"ids": [other.0]})).unwrap();
        pointer(&mut s, PointerKind::Drag, 200.0, 180.0);
        assert!(!visible(&s, other), "{at}: the drag's next preview keeps the command's edit");
        pointer(&mut s, PointerKind::Up, 200.0, 180.0);
        assert!(!visible(&s, other), "{at}: the release keeps the command's edit");
        assert_eq!(objects(&s), 2, "{at}: the release draws the rectangle");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 2, "{at}: the command and the drag are a step each");
        assert_eq!(journaled(&s, start), ["object.hide", "shape.rectangle"], "{at}");
    }
}

#[test]
fn escape_after_a_command_during_a_drag_keeps_the_command() {
    for real_time in [true, false] {
        let (mut s, other) = session(real_time);
        let steps = s.doc().unwrap().history.undo.len();
        pointer(&mut s, PointerKind::Down, 100.0, 100.0);
        pointer(&mut s, PointerKind::Drag, 150.0, 150.0);
        s.execute("object.hide", &json!({"ids": [other.0]})).unwrap();
        s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
        pointer(&mut s, PointerKind::Up, 150.0, 150.0);
        assert!(!visible(&s, other), "real time {real_time}: Escape takes back only the drag");
        assert_eq!(objects(&s), 1, "real time {real_time}: nothing is drawn");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "real time {real_time}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(visible(&s, other), "real time {real_time}");
    }
}

/// Every object of the first layer but `other`, as the document has it.
fn others(s: &Session, other: NodeId) -> Vec<vectorcraft_doc::Node> {
    let d = &s.doc().unwrap().doc;
    d.layers[0].children().map_or_else(Vec::new, |c| c.iter().filter(|n| n.id != other).map(|n| (**n).clone()).collect())
}

/// A new 400 × 400 pt document with Real-time Drawing `real_time`, holding a 40 × 40 pt square at
/// (100, 100) and a 20 × 20 pt one at (10, 10) → the session, the larger square (selected) and the
/// smaller one.
fn two_squares(real_time: bool) -> (Session, NodeId, NodeId) {
    let mut s = Session::new();
    s.prefs.real_time_drawing = real_time;
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let other = s.doc().unwrap().selection.objects[0];
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 40, "height": 40})).unwrap();
    let target = s.doc().unwrap().selection.objects[0];
    (s, target, other)
}

/// A press at the first point of `pts`, drags to the others and a release at the last, with
/// `mid` run after the first drag.
fn drag_with(s: &mut Session, pts: &[(f64, f64)], mid: impl FnOnce(&mut Session)) {
    let (&(x0, y0), rest) = pts.split_first().expect("a press");
    pointer(s, PointerKind::Down, x0, y0);
    let mut mid = Some(mid);
    for &(x, y) in rest {
        pointer(s, PointerKind::Drag, x, y);
        if let Some(f) = mid.take() {
            f(s);
        }
    }
    let &(x, y) = pts.last().expect("a release");
    pointer(s, PointerKind::Up, x, y);
}

/// Is `id` filled red?
fn red(s: &Session, id: NodeId) -> bool {
    s.doc().unwrap().doc.node(id).and_then(|n| n.appearance.fill_paint().color()).is_some_and(|c| c.to_hex() == "#ff0000")
}

/// The Selection tool's move, the Scale and Rotate tools and the Pen, each with a command that
/// fills another object red during the drag: the release keeps both, as two undo steps, and Undo
/// takes back the drag first.
#[test]
fn the_move_scale_rotate_and_pen_drags_keep_a_command_run_during_them() {
    let drags: [(&str, &[(f64, f64)]); 4] = [
        ("selection", &[(120.0, 120.0), (140.0, 130.0), (170.0, 150.0)]),
        ("scale", &[(150.0, 150.0), (170.0, 170.0), (190.0, 190.0)]),
        ("rotate", &[(160.0, 120.0), (150.0, 150.0), (120.0, 160.0)]),
        ("pen", &[(300.0, 300.0), (320.0, 300.0), (350.0, 320.0)]),
    ];
    for (tool, pts) in drags {
        for real_time in [true, false] {
            let at = format!("{tool}, real time {real_time}");
            let (mut s, _, other) = two_squares(real_time);
            if tool == "pen" {
                s.execute("select.none", &json!({})).unwrap();
            }
            s.select_tool(tool, view()).unwrap();
            let (before, steps) = (others(&s, other), s.doc().unwrap().history.undo.len());
            drag_with(&mut s, pts, |s| {
                s.execute("paint.setFill", &json!({"ids": [other.0], "color": "#ff0000"})).unwrap();
            });
            assert!(!s.in_interaction(), "{at}");
            assert!(red(&s, other), "{at}: the release keeps the command's edit");
            assert_ne!(others(&s, other), before, "{at}: the release keeps the drag's edit");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 2, "{at}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(others(&s, other), before, "{at}: Undo takes back the drag");
            assert!(red(&s, other), "{at}: and leaves the command's edit");
            s.execute("edit.undo", &json!({})).unwrap();
            assert!(!red(&s, other), "{at}: the next Undo takes back the command's edit");
        }
    }
}

/// A command that changes the object being moved: the move applies to the changed object.
#[test]
fn a_move_drag_moves_the_object_as_a_command_during_it_changed_it() {
    for real_time in [true, false] {
        let (mut s, target, _) = two_squares(real_time);
        s.select_tool("selection", view()).unwrap();
        let fill = |s: &Session| s.doc().unwrap().doc.node(target).unwrap().appearance.fill_paint().color().map(|c| c.to_hex());
        let was = fill(&s);
        drag_with(&mut s, &[(120.0, 120.0), (140.0, 130.0), (170.0, 150.0)], |s| {
            s.execute("paint.setFill", &json!({"ids": [target.0], "color": "#ff0000"})).unwrap();
        });
        let moved = s.doc().unwrap().doc.bounds_of(&[target], false);
        assert_eq!(moved, Some(Rect::new(150.0, 130.0, 190.0, 170.0)), "real time {real_time}");
        assert_eq!(fill(&s).as_deref(), Some("#ff0000"), "real time {real_time}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.bounds_of(&[target], false), Some(Rect::new(100.0, 100.0, 140.0, 140.0)), "real time {real_time}");
        assert_eq!(fill(&s).as_deref(), Some("#ff0000"), "real time {real_time}: the fill is a step of its own");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(fill(&s), was, "real time {real_time}");
    }
}

/// A command that deletes the object being moved: the drag goes on and ends without an edit of
/// its own, on release and on Escape, and the deletion stays.
#[test]
fn a_move_drag_of_an_object_a_command_deleted_ends_without_an_edit() {
    for (real_time, escape) in [(true, false), (false, false), (true, true), (false, true)] {
        let at = format!("real time {real_time}, Escape {escape}");
        let (mut s, target, other) = two_squares(real_time);
        s.select_tool("selection", view()).unwrap();
        let steps = s.doc().unwrap().history.undo.len();
        pointer(&mut s, PointerKind::Down, 120.0, 120.0);
        pointer(&mut s, PointerKind::Drag, 140.0, 130.0);
        s.execute("edit.clear", &json!({"ids": [target.0]})).unwrap();
        assert!(s.doc().unwrap().doc.node(target).is_none(), "{at}");
        pointer(&mut s, PointerKind::Drag, 170.0, 150.0);
        if escape {
            s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
        }
        pointer(&mut s, PointerKind::Up, 170.0, 150.0);
        assert!(!s.in_interaction(), "{at}");
        assert!(s.doc().unwrap().doc.node(target).is_none(), "{at}: the deletion stays");
        assert_eq!(others(&s, other), [], "{at}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{at}: only the deletion is a step");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.bounds_of(&[target], false), Some(Rect::new(100.0, 100.0, 140.0, 140.0)), "{at}");
    }
}

/// A command that hides or locks the object being moved: the object stays where it was and
/// unselected, and the drag ends without an edit of its own.
#[test]
fn a_move_drag_of_an_object_a_command_hid_or_locked_leaves_it_alone() {
    for command in ["object.hide", "object.lock"] {
        for real_time in [true, false] {
            let at = format!("{command}, real time {real_time}");
            let (mut s, target, _) = two_squares(real_time);
            s.select_tool("selection", view()).unwrap();
            let steps = s.doc().unwrap().history.undo.len();
            drag_with(&mut s, &[(120.0, 120.0), (140.0, 130.0), (170.0, 150.0)], |s| {
                s.execute(command, &json!({"ids": [target.0]})).unwrap();
            });
            assert!(!s.in_interaction(), "{at}");
            assert_eq!(s.doc().unwrap().doc.bounds_of(&[target], false), Some(Rect::new(100.0, 100.0, 140.0, 140.0)), "{at}: not moved");
            assert!(!s.doc().unwrap().selection.objects.contains(&target), "{at}: not selected");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{at}: only the command is a step");
        }
    }
}

/// The commands that end a drag first still do: Undo during a drag keeps the drag as a step and
/// takes it back, and `command.batch` and `swatch.renameGroup` keep it as a step before their own.
#[test]
fn undo_and_a_batch_during_a_drag_still_keep_the_drag_first() {
    for real_time in [true, false] {
        let (mut s, target, other) = two_squares(real_time);
        s.select_tool("selection", view()).unwrap();
        pointer(&mut s, PointerKind::Down, 120.0, 120.0);
        pointer(&mut s, PointerKind::Drag, 170.0, 150.0);
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(!s.in_interaction(), "real time {real_time}");
        assert_eq!(s.doc().unwrap().doc.bounds_of(&[target], false), Some(Rect::new(100.0, 100.0, 140.0, 140.0)), "real time {real_time}");
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.bounds_of(&[target], false), Some(Rect::new(150.0, 130.0, 190.0, 170.0)), "real time {real_time}");
        pointer(&mut s, PointerKind::Up, 170.0, 150.0);

        let (mut s, target, other2) = two_squares(real_time);
        assert_eq!(other, other2);
        s.select_tool("selection", view()).unwrap();
        let steps = s.doc().unwrap().history.undo.len();
        pointer(&mut s, PointerKind::Down, 120.0, 120.0);
        pointer(&mut s, PointerKind::Drag, 170.0, 150.0);
        s.execute("command.batch", &json!({"commands": [{"command": "object.hide", "params": {"ids": [other.0]}}]})).unwrap();
        assert!(!s.in_interaction(), "real time {real_time}: the batch keeps the drag first");
        pointer(&mut s, PointerKind::Up, 170.0, 150.0);
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 2, "real time {real_time}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(visible(&s, other), "real time {real_time}: Undo takes back the batch first");
        assert_eq!(s.doc().unwrap().doc.bounds_of(&[target], false), Some(Rect::new(150.0, 130.0, 190.0, 170.0)), "real time {real_time}");

        // A color group renamed during the drag keeps the drag as a step before the rename.
        let (mut s, target, _) = two_squares(real_time);
        s.select_tool("selection", view()).unwrap();
        let steps = s.doc().unwrap().history.undo.len();
        pointer(&mut s, PointerKind::Down, 120.0, 120.0);
        pointer(&mut s, PointerKind::Drag, 170.0, 150.0);
        s.execute("swatch.renameGroup", &json!({"group": "Brights", "name": "Vivid"})).unwrap();
        assert!(!s.in_interaction(), "real time {real_time}: the rename keeps the drag first");
        pointer(&mut s, PointerKind::Up, 170.0, 150.0);
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 2, "real time {real_time}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.swatch_groups.iter().any(|g| g.name == "Brights"), "real time {real_time}: Undo takes back the rename");
        assert_eq!(s.doc().unwrap().doc.bounds_of(&[target], false), Some(Rect::new(150.0, 130.0, 190.0, 170.0)), "real time {real_time}");
    }
}

/// A copy made with `object.transform` during an Alt-drag runs inside the drag, with Real-time
/// Drawing on and off: the release records one step that holds both.
#[test]
fn a_copy_during_an_alt_drag_is_part_of_the_drag() {
    for real_time in [true, false] {
        let (mut s, target, _) = two_squares(real_time);
        s.select_tool("selection", view()).unwrap();
        let steps = s.doc().unwrap().history.undo.len();
        let alt = Mods { alt: true, ..Mods::default() };
        for (kind, x, y) in [(PointerKind::Down, 120.0, 120.0), (PointerKind::Drag, 170.0, 150.0)] {
            s.pointer(&PointerEvent::new(kind, x, y).with_mods(alt), view()).unwrap();
        }
        s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 0, 60], "copy": true, "ids": [target.0]})).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, 170.0, 150.0).with_mods(alt), view()).unwrap();
        assert!(!s.in_interaction(), "real time {real_time}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "real time {real_time}: one step for the drag and the copy");

        // With Alt let go during the drag, the drag moves again, and the copy is a step of its own.
        let (mut s, target, _) = two_squares(real_time);
        s.select_tool("selection", view()).unwrap();
        let steps = s.doc().unwrap().history.undo.len();
        s.pointer(&PointerEvent::new(PointerKind::Down, 120.0, 120.0).with_mods(alt), view()).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 140.0).with_mods(alt), view()).unwrap();
        pointer(&mut s, PointerKind::Drag, 170.0, 150.0);
        s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 0, 60], "copy": true, "ids": [target.0]})).unwrap();
        pointer(&mut s, PointerKind::Up, 170.0, 150.0);
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 2, "real time {real_time}: the copy and the move");
    }
}

/// A command that changes only the current layer during a drag keeps its change through Escape.
#[test]
fn escape_keeps_a_current_layer_set_during_a_drag() {
    for real_time in [true, false] {
        let (mut s, _) = session(real_time);
        let first = s.doc().unwrap().active_layer;
        let second = NodeId(s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap());
        let first = first.expect("a current layer");
        s.execute("layer.setCurrent", &json!({"id": first.0})).unwrap();
        pointer(&mut s, PointerKind::Down, 100.0, 100.0);
        pointer(&mut s, PointerKind::Drag, 150.0, 150.0);
        s.execute("layer.setCurrent", &json!({"id": second.0})).unwrap();
        s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
        pointer(&mut s, PointerKind::Up, 150.0, 150.0);
        assert_eq!(s.doc().unwrap().active_layer, Some(second), "real time {real_time}");
    }
}

/// With Real-time Drawing on, the drag's preview is on show again right after the command.
#[test]
fn the_drag_preview_shows_again_after_the_command() {
    let (mut s, other) = session(true);
    pointer(&mut s, PointerKind::Down, 100.0, 100.0);
    pointer(&mut s, PointerKind::Drag, 150.0, 150.0);
    assert_eq!(objects(&s), 2, "the preview draws the rectangle");
    s.execute("object.hide", &json!({"ids": [other.0]})).unwrap();
    assert_eq!(objects(&s), 2, "the preview is on show after the command");
    s.execute("object.showAll", &json!({})).unwrap();
    assert_eq!(objects(&s), 2, "and after a second one");
    assert!(visible(&s, other));
    assert!(s.in_interaction());
    pointer(&mut s, PointerKind::Up, 150.0, 150.0);
    assert_eq!(objects(&s), 2);
    assert!(visible(&s, other));
}

/// A command that changes the selection during a move drag (Select All, Deselect, a duplicate)
/// leaves the drag moving the object it began with.
#[test]
fn a_selection_made_during_a_move_drag_leaves_the_drag_moving_its_object() {
    for command in ["select.all", "select.none", "edit.duplicate"] {
        for real_time in [true, false] {
            let at = format!("{command}, real time {real_time}");
            let (mut s, target, other) = two_squares(real_time);
            s.select_tool("selection", view()).unwrap();
            drag_with(&mut s, &[(120.0, 120.0), (140.0, 130.0), (170.0, 150.0)], |s| {
                s.execute(command, &json!({})).unwrap();
            });
            let d = &s.doc().unwrap().doc;
            assert_eq!(d.bounds_of(&[target], false), Some(Rect::new(150.0, 130.0, 190.0, 170.0)), "{at}: the drag moves its object");
            assert_eq!(d.bounds_of(&[other], false), Some(Rect::new(10.0, 10.0, 30.0, 30.0)), "{at}: and nothing else");
            if command == "edit.duplicate" {
                let copies = others(&s, other).into_iter().filter(|n| n.id != target).map(|n| n.id).collect::<Vec<_>>();
                assert_eq!(copies.len(), 1, "{at}");
                assert_eq!(d.bounds_of(&copies, false), Some(Rect::new(100.0, 100.0, 140.0, 140.0)), "{at}: the copy stays where it was made");
            }
        }
    }
}

/// A command that selects another object during a move drag: the drag's object stays selected,
/// and the fill and stroke proxies keep showing its paints.
#[test]
fn a_selection_made_during_a_move_drag_leaves_the_paints_of_the_drag_object() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, target, other) = two_squares(real_time);
        s.execute("paint.setFill", &json!({"ids": [target.0], "color": "#ff0000"})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [other.0], "color": "#0000ff"})).unwrap();
        s.execute("select.none", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
        s.select_tool("selection", view()).unwrap();
        let fill = |s: &Session| s.paint.fill.color().map(|c| c.to_hex());
        assert_eq!(fill(&s).as_deref(), Some("#ff0000"), "{at}");
        pointer(&mut s, PointerKind::Down, 120.0, 120.0);
        pointer(&mut s, PointerKind::Drag, 140.0, 130.0);
        s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, [target], "{at}");
        assert_eq!(fill(&s).as_deref(), Some("#ff0000"), "{at}: after the command");
        pointer(&mut s, PointerKind::Drag, 170.0, 150.0);
        pointer(&mut s, PointerKind::Up, 170.0, 150.0);
        assert_eq!(s.doc().unwrap().selection.objects, [target], "{at}");
        assert_eq!(fill(&s).as_deref(), Some("#ff0000"), "{at}: after the release");
    }
}

/// Replay the journal of `s` from `start` on `replayed`.
fn replay_from(s: &Session, start: usize, replayed: &mut Session) {
    for (id, p) in s.journal.iter().skip(start) {
        replayed.replay(id, p).unwrap();
    }
}

/// The journal of a move drag with a selection command run during it replays as the drag went:
/// the drag moves its own object, not the one the command selected.
#[test]
fn a_move_drag_after_a_selection_command_replays_on_its_own_object() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, target, other) = two_squares(real_time);
        s.select_tool("selection", view()).unwrap();
        let start = s.journal.len();
        drag_with(&mut s, &[(120.0, 120.0), (140.0, 130.0), (170.0, 150.0)], |s| {
            s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        });
        let bounds = |s: &Session| {
            let d = &s.doc().unwrap().doc;
            (d.bounds_of(&[target], false), d.bounds_of(&[other], false))
        };
        assert_eq!(bounds(&s), (Some(Rect::new(150.0, 130.0, 190.0, 170.0)), Some(Rect::new(10.0, 10.0, 30.0, 30.0))), "{at}");
        let (mut replayed, _, _) = two_squares(real_time);
        replay_from(&s, start, &mut replayed);
        assert_eq!(bounds(&replayed), bounds(&s), "{at}: {:?}", journaled(&s, start));
        assert_eq!(replayed.doc().unwrap().selection.objects, s.doc().unwrap().selection.objects, "{at}");
        assert_eq!(replayed.doc().unwrap().active_layer, s.doc().unwrap().active_layer, "{at}");
    }
}

/// Find Objects with `select` during a drag is a step of its own, as it is journaled: it finds and
/// selects only the objects outside the drag's preview, as its replay before the drag does.
#[test]
fn find_objects_with_select_during_a_drag_skips_the_drag_preview() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, other) = session(real_time);
        let start = s.journal.len();
        let find = json!({"intersects": [0, 0, 400, 400], "select": true});
        pointer(&mut s, PointerKind::Down, 100.0, 100.0);
        pointer(&mut s, PointerKind::Drag, 150.0, 150.0);
        let r = s.execute("document.find", &find).unwrap();
        assert_eq!(r["total"], 1, "{at}: {r}");
        assert_eq!(r["matches"][0]["id"], other.0, "{at}: {r}");
        pointer(&mut s, PointerKind::Up, 200.0, 180.0);
        assert_eq!(objects(&s), 2, "{at}: the release draws the rectangle");
        // The drag's own selection is journaled after the find, so the release replays on it.
        assert_eq!(journaled(&s, start), ["document.find", "select.set", "shape.rectangle"], "{at}");
        let (mut replayed, _) = session(real_time);
        replay_from(&s, start, &mut replayed);
        assert_eq!(objects(&replayed), 2, "{at}");
        assert_eq!(replayed.doc().unwrap().selection.objects, s.doc().unwrap().selection.objects, "{at}");
    }
}

/// A square on a second layer selected with a ruler guide, and a square on the first layer →
/// the session (with Real-time Drawing `real_time`) and the square on the first layer.
fn square_and_guide(real_time: bool) -> (Session, NodeId) {
    let mut s = Session::new();
    s.prefs.real_time_drawing = real_time;
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let other = s.doc().unwrap().selection.objects[0];
    s.execute("layer.new", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 40, "height": 40})).unwrap();
    let target = s.doc().unwrap().selection.objects[0];
    s.execute("guide.add", &json!({"vertical": true, "pos": 300})).unwrap();
    s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
    s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
    (s, other)
}

/// The journal of a move drag of a square and a ruler guide, with a command during it that
/// selects an object on another layer, replays with the drag's selection, guide included, with
/// the layer the command made current and with the Layers panel rows the command left highlighted.
#[test]
fn a_move_drag_of_a_guide_after_a_selection_command_replays_its_selection_and_layer() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, other) = square_and_guide(real_time);
        s.select_tool("selection", view()).unwrap();
        let start = s.journal.len();
        drag_with(&mut s, &[(120.0, 120.0), (140.0, 130.0), (170.0, 150.0)], |s| {
            s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        });
        let (mut replayed, _) = square_and_guide(real_time);
        replay_from(&s, start, &mut replayed);
        let state = |s: &mut Session| {
            let d = s.doc().unwrap();
            let state = (
                d.selection.objects.clone(),
                d.selection.guides.clone(),
                d.active_layer,
                d.highlighted_rows(),
                d.doc.bounds_of(&d.selection.objects, false),
            );
            (state, s.execute("guide.list", &json!({})).unwrap())
        };
        assert_eq!(state(&mut replayed), state(&mut s), "{at}: {:?}", journaled(&s, start));
    }
}

/// The journal of a move drag of a targeted square, with a command during it that selects another
/// square, replays with the square targeted, as the drag leaves it.
#[test]
fn a_move_drag_of_a_targeted_object_after_a_selection_command_replays_its_target() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let setup = || {
            let (mut s, target, other) = two_squares(real_time);
            s.execute("layer.target", &json!({"id": target.0})).unwrap();
            s.select_tool("selection", view()).unwrap();
            (s, other)
        };
        let (mut s, other) = setup();
        let start = s.journal.len();
        drag_with(&mut s, &[(120.0, 120.0), (140.0, 130.0), (170.0, 150.0)], |s| {
            s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        });
        let (mut replayed, _) = setup();
        replay_from(&s, start, &mut replayed);
        let state = |s: &Session| {
            let d = s.doc().unwrap();
            (d.selection.objects.clone(), d.selection.target, d.doc.bounds_of(&d.selection.objects, false))
        };
        assert_eq!(state(&replayed), state(&s), "{at}: {:?}", journaled(&s, start));
    }
}

/// The journal of a move drag of a targeted square and a ruler guide, with a command during it
/// that selects another square, replays with the square targeted and the guide selected.
#[test]
fn a_move_drag_of_a_targeted_object_and_a_guide_after_a_selection_command_replays_both() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let setup = || {
            let (mut s, target, other) = two_squares(real_time);
            s.execute("guide.add", &json!({"vertical": true, "pos": 300})).unwrap();
            s.execute("layer.target", &json!({"id": target.0})).unwrap();
            s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
            s.select_tool("selection", view()).unwrap();
            (s, target, other)
        };
        let (mut s, target, other) = setup();
        let start = s.journal.len();
        drag_with(&mut s, &[(120.0, 120.0), (140.0, 130.0), (170.0, 150.0)], |s| {
            s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        });
        let state = |s: &mut Session| {
            let d = s.doc().unwrap();
            let state = (d.selection.objects.clone(), d.selection.target, d.selection.guides.clone(), d.doc.bounds_of(&d.selection.objects, false));
            (state, s.execute("guide.list", &json!({})).unwrap())
        };
        let live = state(&mut s);
        assert_eq!((live.0.1, live.0.2.len()), (Some(target), 1), "{at}: the drag leaves the square targeted and the guide selected");
        let (mut replayed, _, _) = setup();
        replay_from(&s, start, &mut replayed);
        assert_eq!(state(&mut replayed), live, "{at}: {:?}", journaled(&s, start));
    }
}

/// The journal of a move drag of a path with every anchor selected as anchor points, with a
/// command during it that selects another square, replays with those anchors selected.
#[test]
fn a_move_drag_of_every_anchor_of_a_path_after_a_selection_command_replays_its_anchors() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let setup = || {
            let (mut s, target, other) = two_squares(real_time);
            s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
            s.execute("select.anchors", &json!({"id": target.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
            s.select_tool("selection", view()).unwrap();
            (s, target, other)
        };
        let (mut s, target, other) = setup();
        let every = s.doc().unwrap().selection.anchors.get(&target).cloned();
        assert!(every.as_ref().is_some_and(|a| a.len() > 1), "{at}: {every:?}");
        let start = s.journal.len();
        drag_with(&mut s, &[(120.0, 120.0), (140.0, 130.0), (170.0, 150.0)], |s| {
            s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        });
        let state = |s: &Session| {
            let d = s.doc().unwrap();
            (d.selection.objects.clone(), d.selection.anchors.clone(), d.doc.bounds_of(&d.selection.objects, false))
        };
        assert_eq!(state(&s).1.get(&target), every.as_ref(), "{at}: the drag leaves every anchor selected as anchors");
        let (mut replayed, _, _) = setup();
        replay_from(&s, start, &mut replayed);
        assert_eq!(state(&replayed), state(&s), "{at}: {:?}", journaled(&s, start));
    }
}

/// The journal of a move drag of a group selected with some anchors of one of its squares, with a
/// command during it that selects the other square, replays with the group and those anchors
/// selected.
#[test]
fn a_move_drag_of_a_group_and_a_members_anchors_after_a_selection_command_replays_both() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let setup = || {
            let (mut s, target, other) = two_squares(real_time);
            s.execute("select.set", &json!({"ids": [target.0, other.0]})).unwrap();
            let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
            s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
            s.execute("select.anchors", &json!({"id": target.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
            s.select_tool("selection", view()).unwrap();
            (s, target, other, group)
        };
        let (mut s, target, other, group) = setup();
        let start = s.journal.len();
        drag_with(&mut s, &[(120.0, 120.0), (140.0, 130.0), (170.0, 150.0)], |s| {
            s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        });
        let state = |s: &Session| {
            let d = s.doc().unwrap();
            (d.selection.objects.clone(), d.selection.anchors.clone(), d.doc.bounds_of(&[group], false))
        };
        assert_eq!(state(&s).0, [group, target], "{at}");
        let (mut replayed, ..) = setup();
        replay_from(&s, start, &mut replayed);
        assert_eq!(state(&replayed), state(&s), "{at}: {:?}", journaled(&s, start));
    }
}

/// The journal of a move drag of a targeted layer's art, with a duplicate made on that layer
/// during it, replays with the drag moving its own objects, not the duplicates.
#[test]
fn a_move_drag_of_a_targeted_layer_after_a_duplicate_replays_its_objects() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let setup = || {
            let (mut s, _, _) = two_squares(real_time);
            let layer = s.doc().unwrap().doc.layers[0].id;
            s.execute("layer.target", &json!({"id": layer.0})).unwrap();
            s.select_tool("selection", view()).unwrap();
            s
        };
        let mut s = setup();
        let start = s.journal.len();
        drag_with(&mut s, &[(120.0, 120.0), (140.0, 130.0), (170.0, 150.0)], |s| {
            s.execute("edit.duplicate", &json!({})).unwrap();
        });
        let mut replayed = setup();
        replay_from(&s, start, &mut replayed);
        let state = |s: &Session| {
            let d = s.doc().unwrap();
            (d.selection.objects.clone(), d.doc.bounds_of(&d.selection.objects, false), objects(s))
        };
        assert_eq!(state(&replayed), state(&s), "{at}: {:?}", journaled(&s, start));
    }
}

/// A selected user slice and a square → the session (with Real-time Drawing `real_time`), the
/// slice and the square.
fn slice_and_square(real_time: bool) -> (Session, NodeId, NodeId) {
    let mut s = Session::new();
    s.prefs.real_time_drawing = real_time;
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let other = s.doc().unwrap().selection.objects[0];
    let slice = s.execute("object.slice.create", &json!({"x": 200, "y": 200, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.slice.select", &json!({"slices": [slice]})).unwrap();
    (s, NodeId(slice), other)
}

/// The journal of a Slice Selection drag, with a command during it that selects an object,
/// replays with the slice selected, as the drag leaves it.
#[test]
fn a_slice_drag_after_a_selection_command_replays_its_slice_selection() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, slice, other) = slice_and_square(real_time);
        s.select_tool("sliceSelection", view()).unwrap();
        let start = s.journal.len();
        drag_with(&mut s, &[(220.0, 220.0), (230.0, 230.0), (240.0, 240.0)], |s| {
            s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        });
        assert_eq!(s.doc().unwrap().selection.slices, [slice], "{at}");
        let (mut replayed, _, _) = slice_and_square(real_time);
        replay_from(&s, start, &mut replayed);
        let state = |s: &Session| {
            let sel = &s.doc().unwrap().selection;
            (sel.objects.clone(), sel.slices.clone())
        };
        assert_eq!(state(&replayed), state(&s), "{at}: {:?}", journaled(&s, start));
    }
}

/// A Warp stroke over two selected squares, with a command that deletes one of them during the
/// stroke: the release still warps the other square, and the stroke's journal entry names it.
#[test]
fn a_warp_stroke_over_an_object_a_command_deleted_still_warps_the_others() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, target, other) = two_squares(real_time);
        s.execute("select.all", &json!({})).unwrap();
        s.select_tool("warp", view()).unwrap();
        let before = s.doc().unwrap().doc.node(target).cloned();
        let steps = s.doc().unwrap().history.undo.len();
        pointer(&mut s, PointerKind::Down, 120.0, 120.0);
        pointer(&mut s, PointerKind::Drag, 135.0, 125.0);
        let r = s.execute("edit.clear", &json!({"ids": [other.0]})).unwrap();
        assert!(r.get("warning").is_none(), "{at}: {r}");
        pointer(&mut s, PointerKind::Up, 135.0, 125.0);
        assert!(!s.in_interaction(), "{at}");
        assert!(s.doc().unwrap().doc.node(other).is_none(), "{at}: the deletion stays");
        assert_ne!(s.doc().unwrap().doc.node(target).cloned(), before, "{at}: the release warps the other square");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 2, "{at}: the deletion and the stroke are a step each");
        let (id, p) = s.journal.last().unwrap();
        assert_eq!((id.as_str(), &p["ids"]), ("object.liquify", &json!([target.0])), "{at}");
    }
}

/// The Scale and Rotate tools and the Pen adding to a path, with a command that deletes the
/// object they act on during the drag: the drag ends without an edit of its own and the deletion
/// stays.
#[test]
fn a_scale_rotate_or_pen_drag_of_an_object_a_command_deleted_ends_without_an_edit() {
    let drags: [(&str, &[(f64, f64)]); 3] = [
        ("scale", &[(150.0, 150.0), (170.0, 170.0), (190.0, 190.0)]),
        ("rotate", &[(160.0, 120.0), (150.0, 150.0), (120.0, 160.0)]),
        ("pen", &[(350.0, 350.0), (370.0, 360.0), (380.0, 380.0)]),
    ];
    for (tool, pts) in drags {
        for real_time in [true, false] {
            let at = format!("{tool}, real time {real_time}");
            let (mut s, target, _) = two_squares(real_time);
            s.select_tool(tool, view()).unwrap();
            let target = if tool == "pen" {
                s.execute("select.none", &json!({})).unwrap();
                for (x, y) in [(300.0, 300.0), (350.0, 300.0)] {
                    pointer(&mut s, PointerKind::Down, x, y);
                    pointer(&mut s, PointerKind::Up, x, y);
                }
                s.doc().unwrap().selection.objects[0]
            } else {
                target
            };
            let before = s.doc().unwrap().doc.clone();
            let steps = s.doc().unwrap().history.undo.len();
            drag_with(&mut s, pts, |s| {
                s.execute("edit.clear", &json!({"ids": [target.0]})).unwrap();
            });
            assert!(!s.in_interaction(), "{at}");
            assert!(s.doc().unwrap().doc.node(target).is_none(), "{at}: the deletion stays");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{at}: only the deletion is a step");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(*s.doc().unwrap().doc, *before, "{at}: Undo brings the object back as it was");
        }
    }
}

/// A Direct Selection drag of an anchor, with a command during it that numbers the path's anchors
/// anew (Add Anchor Point before the dragged one, Reverse Path Direction): the command's edit
/// stays, the drag ends without an edit of its own and moves no other anchor of the path.
#[test]
fn an_anchor_drag_after_a_command_renumbers_its_anchors_moves_no_other_anchor() {
    let commands = [("path.insertAnchor", json!({"segment": 0, "t": 0.5}), 1), ("path.reverse", json!({}), 0)];
    for ((id, params, added), real_time) in commands.iter().flat_map(|c| [(c, true), (c, false)]) {
        let at = format!("{id}, real time {real_time}");
        let (mut s, target, _) = two_squares(real_time);
        s.execute("select.none", &json!({})).unwrap();
        s.select_tool("directSelection", view()).unwrap();
        let points = |s: &Session| -> Vec<(f64, f64)> {
            let doc = &s.doc().unwrap().doc;
            let path = doc.node(target).and_then(|n| n.path_data()).expect("the square is a path");
            path.anchors().map(|(_, _, a)| (a.p.x, a.p.y)).collect()
        };
        let before = points(&s);
        let &(x, y) = before.last().expect("the square has anchors");
        let steps = s.doc().unwrap().history.undo.len();
        let mut params = params.clone();
        params["id"] = json!(target.0);
        drag_with(&mut s, &[(x, y), (x + 10.0, y + 10.0), (x + 30.0, y + 20.0)], |s| {
            s.execute(id, &params).unwrap();
        });
        assert!(!s.in_interaction(), "{at}");
        let after = points(&s);
        assert_eq!(after.len(), before.len() + added, "{at}: the command's edit stays");
        assert!(before.iter().all(|p| after.contains(p)), "{at}: no anchor of the square moved: {before:?} → {after:?}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{at}: only the command is a step");
    }
}

/// A Direct Selection drag of an anchor, with a command during it that moves the path: the drag
/// goes on and moves the same anchor of the moved path.
#[test]
fn an_anchor_drag_after_a_command_moves_its_path_moves_the_same_anchor() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, target, _) = two_squares(real_time);
        s.execute("select.none", &json!({})).unwrap();
        s.select_tool("directSelection", view()).unwrap();
        let points = |s: &Session| -> Vec<(f64, f64)> {
            let doc = &s.doc().unwrap().doc;
            let path = doc.node(target).and_then(|n| n.path_data()).expect("the square is a path");
            path.anchors().map(|(_, _, a)| (a.p.x, a.p.y)).collect()
        };
        let before = points(&s);
        let &(x, y) = before.last().expect("the square has anchors");
        let steps = s.doc().unwrap().history.undo.len();
        drag_with(&mut s, &[(x, y), (x + 10.0, y + 10.0), (x + 30.0, y + 20.0)], |s| {
            s.execute("object.move", &json!({"ids": [target.0], "dx": 0, "dy": 50})).unwrap();
        });
        let after = points(&s);
        let last = before.len() - 1;
        let moved: Vec<(f64, f64)> =
            before.iter().enumerate().map(|(i, &(px, py))| if i == last { (px + 30.0, py + 70.0) } else { (px, py + 50.0) }).collect();
        assert_eq!(after, moved, "{at}: the drag moves the same anchor of the moved square");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 2, "{at}: the move and the drag are a step each");
    }
}

/// With the Live Paint Bucket's Selection tool (Cmd+drag), a fill chosen during the drag stays the
/// new-art fill after the release and after Escape, though the drag puts back the bucket's colors
/// it began with.
#[test]
fn a_fill_chosen_during_a_bucket_drag_stays() {
    for (real_time, escape) in [(true, false), (false, false), (true, true), (false, true)] {
        let at = format!("real time {real_time}, Escape {escape}");
        let (mut s, _, _) = two_squares(real_time);
        s.select_tool("livePaintBucket", view()).unwrap();
        let cmd = Mods { cmd: true, ..Mods::default() };
        for (kind, x, y) in [(PointerKind::Down, 120.0, 120.0), (PointerKind::Drag, 140.0, 130.0)] {
            s.pointer(&PointerEvent::new(kind, x, y).with_mods(cmd), view()).unwrap();
        }
        assert!(s.in_interaction(), "{at}: the lent Selection tool drags the square");
        s.execute("paint.setFill", &json!({"color": "#00ff00", "ids": []})).unwrap();
        let green = s.paint.fill.clone();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 170.0, 150.0).with_mods(cmd), view()).unwrap();
        if escape {
            s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
        }
        s.pointer(&PointerEvent::new(PointerKind::Up, 170.0, 150.0).with_mods(cmd), view()).unwrap();
        assert_eq!(s.paint.fill, green, "{at}");
    }
}

/// With New Art Has Basic Appearance off, a fill chosen during a rectangle drag from an empty
/// selection is the fill the drag's next preview and its release draw with.
#[test]
fn a_fill_chosen_during_a_rectangle_drag_draws_the_rectangle() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, _) = session(real_time);
        s.prefs.new_art_basic = false;
        pointer(&mut s, PointerKind::Down, 100.0, 100.0);
        pointer(&mut s, PointerKind::Drag, 150.0, 150.0);
        s.execute("paint.setFill", &json!({"color": "#0000ff", "ids": []})).unwrap();
        let blue = s.paint.fill.clone();
        pointer(&mut s, PointerKind::Drag, 200.0, 180.0);
        pointer(&mut s, PointerKind::Up, 200.0, 180.0);
        let drawn = s.doc().unwrap().selection.objects[0];
        assert_eq!(s.doc().unwrap().doc.node(drawn).unwrap().appearance.fill_paint(), blue, "{at}");
    }
}

/// A command run during a Quick Pen press still runs inside the press, so it records no undo
/// step of its own while the press is held.
#[test]
fn a_command_during_a_quick_pen_press_runs_inside_it() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, other) = session(real_time);
        s.select_tool(vectorcraft_tools::quickpen::ID, view()).unwrap();
        pointer(&mut s, PointerKind::Down, 50.0, 50.0);
        pointer(&mut s, PointerKind::Up, 50.0, 50.0);
        pointer(&mut s, PointerKind::Down, 100.0, 100.0);
        pointer(&mut s, PointerKind::Drag, 150.0, 120.0);
        assert!(s.in_interaction(), "{at}: the press drags a piece");
        let steps = s.doc().unwrap().history.undo.len();
        s.execute("object.hide", &json!({"ids": [other.0]})).unwrap();
        assert!(s.in_interaction(), "{at}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{at}: no step of its own during the press");
    }
}

/// How a panel's live preview ends: OK, Cancel, or a pass that begins and previews again before OK.
#[derive(Clone, Copy, Debug)]
enum PanelEnd {
    Commit,
    Cancel,
    PreviewAgain,
}

/// A panel's live preview of a rotation of the larger square of [`two_squares`], with `mid` run from
/// outside it after the first preview (given the larger and the smaller square), ended by `end`,
/// then a move of the selection by 50 pt when anything is selected → the session and the journal
/// entry the preview began at.
fn panel_rotate_with(end: PanelEnd, mid: impl FnOnce(&mut Session, NodeId, NodeId)) -> (Session, usize) {
    let (mut s, target, other) = two_squares(true);
    let start = s.journal.len();
    s.begin_interaction("Rotate").unwrap();
    s.preview("object.rotate", &json!({"angle": 30})).unwrap();
    mid(&mut s, target, other);
    match end {
        PanelEnd::Commit => s.commit_interaction().unwrap(),
        PanelEnd::Cancel => s.cancel_interaction().unwrap(),
        PanelEnd::PreviewAgain => {
            s.begin_interaction("Rotate").unwrap();
            s.preview("object.rotate", &json!({"angle": 45})).unwrap();
            s.commit_interaction().unwrap();
        }
    }
    if !s.doc().unwrap().selection.is_empty() {
        s.execute("object.move", &json!({"dx": 50, "dy": 0})).unwrap();
    }
    (s, start)
}

/// The journal of `s` from `start` replayed on a new [`two_squares`] leaves the same art,
/// artboards and selection as `s` has.
fn assert_replays_the_same(s: &Session, start: usize, at: &str) -> Session {
    let (mut replayed, _, _) = two_squares(true);
    replay_from(s, start, &mut replayed);
    let (live, again) = (s.doc().unwrap(), replayed.doc().unwrap());
    let art = |d: &DocState| (d.doc.layers.clone(), d.doc.artboards.clone());
    assert!(art(again) == art(live), "{at}: the replay leaves other art; journal {:?}", journaled(s, start));
    assert_eq!(again.selection, live.selection, "{at}: journal {:?}", journaled(s, start));
    assert_eq!(again.active_layer, live.active_layer, "{at}");
    replayed
}

/// A committed preview replays the same document state, repeats, and new-art paints.
fn assert_replays_with_repeats(s: &Session, start: usize, at: &str) {
    let replayed = assert_replays_the_same(s, start, at);
    let (live, again) = (s.doc().unwrap(), replayed.doc().unwrap());
    assert_eq!(again.last_transform, live.last_transform, "{at}");
    assert_eq!(again.last_perspective, live.last_perspective, "{at}");
    assert_eq!(replayed.paint, s.paint, "{at}");
}

/// A selection command run from outside a panel's live preview (an automation client's `select.set`)
/// runs inside the preview. The commit journals it after the preview, so a replay and a later move
/// act on the object it selected, as the live session does; the next preview and a cancel take it
/// back, and the journal has it in a discard batch.
#[test]
fn a_selection_command_during_a_panel_preview_replays_as_the_preview_ends() {
    for end in [PanelEnd::Commit, PanelEnd::Cancel, PanelEnd::PreviewAgain] {
        let at = format!("{end:?}");
        let (s, start) = panel_rotate_with(end, |s, _, other| {
            s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
            assert!(s.in_interaction(), "{end:?}: the preview goes on");
            assert_eq!(s.doc().unwrap().selection.objects, [other], "{end:?}: the command's selection shows");
        });
        assert_replays_the_same(&s, start, &at);
        if let PanelEnd::Commit = end {
            assert_eq!(journaled(&s, start), ["command.batch", "object.move"], "{at}");
            let steps = &s.journal.get(start).expect("the commit's entry").1["commands"];
            assert_eq!((&steps[0]["command"], &steps[1]["command"]), (&json!("object.rotate"), &json!("select.set")), "{at}: {steps}");
        }
    }
}

/// A grid view command run from outside a panel's live preview, after a selection command, changes
/// the snapshot the preview starts from and still runs inside the preview: the journal holds it, so
/// a replay shows the grid and the active plane the live session shows, and moves the same object,
/// however the preview ends.
#[test]
fn a_grid_view_command_during_a_panel_preview_replays_as_the_preview_ends() {
    use crate::cmd::distortcmds::grid_of;
    let view = |s: &Session| {
        let g = grid_of(&s.doc().unwrap().doc);
        (g.visible, g.plane.id())
    };
    for (command, params) in [("perspective.grid.show", json!({"visible": true})), ("perspective.plane.set", json!({"plane": "ground"}))] {
        for end in [PanelEnd::Commit, PanelEnd::Cancel, PanelEnd::PreviewAgain] {
            let at = format!("{command} {end:?}");
            let mut was = None;
            let (s, start) = panel_rotate_with(end, |s, _, other| {
                was = Some(view(s));
                s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
                s.execute(command, &params).unwrap();
                assert!(s.in_interaction(), "{at}: the preview goes on");
            });
            assert_ne!(Some(view(&s)), was, "{at}: the command changes the grid's view");
            let replayed = assert_replays_the_same(&s, start, &at);
            assert_eq!(view(&replayed), view(&s), "{at}: journal {:?}", journaled(&s, start));
        }
    }
}

/// A grid view command in a panel interaction without a preview keeps the grid visible without
/// adding an undo step, and its journal replays the same view.
#[test]
fn a_grid_view_command_in_a_panel_interaction_without_a_preview_adds_no_undo_step() {
    use crate::cmd::distortcmds::grid_of;
    let (mut s, _, _) = two_squares(true);
    let steps = s.doc().unwrap().history.undo.len();
    let start = s.journal.len();
    s.begin_interaction("Rotate").unwrap();
    s.execute("perspective.grid.show", &json!({"visible": true})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps, "the commit adds no undo step");
    assert!(grid_of(&s.doc().unwrap().doc).visible, "the grid shows");
    let replayed = assert_replays_the_same(&s, start, "grid view without a preview");
    assert!(grid_of(&replayed.doc().unwrap().doc).visible, "the replay shows the grid; journal {:?}", journaled(&s, start));
}

/// A stored grid's visibility preview keeps the grid shown without taking an undo step from the artwork,
/// and its journal replays the same document and history before and after Undo.
#[test]
fn a_grid_view_preview_adds_no_undo_step() {
    assert_grid_view_preview_adds_no_undo_step(false);
}

/// A kept batch with one stored grid visibility preview keeps the grid shown without an undo step,
/// and its journal replays the same document and history before and after Undo.
#[test]
fn a_kept_batch_with_only_a_grid_view_preview_adds_no_undo_step() {
    assert_grid_view_preview_adds_no_undo_step(true);
}

/// Commit a grid visibility preview directly or in a kept batch and compare its journal replay.
fn assert_grid_view_preview_adds_no_undo_step(batch: bool) {
    use crate::cmd::distortcmds::grid_of;

    let (mut s, target, _) = two_squares(true);
    s.execute("perspective.grid.set", &json!({})).unwrap();
    s.doc_mut().unwrap().history.undo.clear();
    let start = s.journal.len();
    let before = s.doc().unwrap().doc.bounds_of(&[target], false);
    assert!(!grid_of(&s.doc().unwrap().doc).visible, "batch {batch}: the grid starts hidden");
    s.execute("object.move", &json!({"dx": 50, "dy": 0})).unwrap();
    let moved = s.doc().unwrap().doc.bounds_of(&[target], false);
    assert_ne!(moved, before, "batch {batch}: the artwork edit moves the square");
    let steps = s.doc().unwrap().history.undo.len();
    assert_eq!(steps, 1, "batch {batch}: the artwork edit records one undo step");
    s.doc_mut().unwrap().mark_saved();
    let saved = s.doc().unwrap().doc.clone();
    if batch {
        s.execute("command.batch", &json!({"inside": 1, "commands": [{"command": "perspective.grid.show", "params": {"visible": true}}]})).unwrap();
    } else {
        s.begin_interaction("Show Perspective Grid").unwrap();
        s.preview("perspective.grid.show", &json!({"visible": true})).unwrap();
        s.commit_interaction().unwrap();
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), steps, "batch {batch}: keeping the preview adds no undo step");
    assert_eq!(s.doc().unwrap().doc.bounds_of(&[target], false), moved, "batch {batch}: keeping the preview preserves the moved square");
    assert!(grid_of(&s.doc().unwrap().doc).visible, "batch {batch}: keeping the preview shows the grid");
    assert!(!s.doc().unwrap().is_dirty(), "batch {batch}: the view change keeps the document saved");
    assert!(s.doc().unwrap().same_content(&saved), "batch {batch}: a background save still names the content");
    for undone in [false, true] {
        if undone {
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc.bounds_of(&[target], false), before, "batch {batch}: Undo restores the square");
            assert!(grid_of(&s.doc().unwrap().doc).visible, "batch {batch}: Undo keeps the grid shown");
            assert_eq!(s.doc().unwrap().history.undo.len(), 0, "batch {batch}: Undo consumes the artwork step");
        }
        let mut replayed = Session::new();
        for (id, params) in s.journal.iter().take(start) {
            replayed.replay(id, params).unwrap();
        }
        replayed.doc_mut().unwrap().history.undo.clear();
        replay_from(&s, start, &mut replayed);
        let (live, again) = (s.doc().unwrap(), replayed.doc().unwrap());
        assert!(again.doc == live.doc, "batch {batch}, undone {undone}: replay restores the same document");
        assert_eq!(grid_of(&again.doc), grid_of(&live.doc), "batch {batch}, undone {undone}: replay restores the same grid");
        assert_eq!(again.history.undo.len(), live.history.undo.len(), "batch {batch}, undone {undone}: replay keeps the same undo depth");
    }
}

/// An unchanged hidden grid preview preserves the artwork undo step and replays with the same history.
#[test]
fn an_unchanged_grid_visibility_preview_adds_no_undo_step() {
    use crate::cmd::distortcmds::grid_of;

    let (mut s, target, _) = two_squares(true);
    s.execute("perspective.grid.set", &json!({"visible": false})).unwrap();
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    for session in [&mut s, &mut replayed] {
        session.doc_mut().unwrap().history.undo.clear();
    }
    let start = s.journal.len();
    let before = s.doc().unwrap().doc.bounds_of(&[target], false);
    s.execute("object.move", &json!({"dx": 50, "dy": 0})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), 1);
    s.begin_interaction("Hide Perspective Grid").unwrap();
    s.preview("perspective.grid.show", &json!({"visible": false})).unwrap();
    s.commit_interaction().unwrap();
    replay_from(&s, start, &mut replayed);
    for session in [&s, &replayed] {
        assert_eq!(session.doc().unwrap().history.undo.len(), 1, "the preview preserves the artwork undo step");
        assert!(!grid_of(&session.doc().unwrap().doc).visible);
    }
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
    for session in [&mut s, &mut replayed] {
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.doc().unwrap().doc.bounds_of(&[target], false), before, "Undo restores the artwork");
        assert_eq!(session.doc().unwrap().history.undo.len(), 0);
    }
}

/// A grid definition after preview lock toggles keeps its undo step and replays the same unlocked snapshot.
#[test]
fn a_grid_lock_definition_after_preview_toggles_remains_undoable() {
    use crate::cmd::distortcmds::grid_of;

    let (mut s, _, _) = two_squares(true);
    s.execute("perspective.grid.set", &json!({"locked": false})).unwrap();
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    for session in [&mut s, &mut replayed] {
        session.doc_mut().unwrap().history.undo.clear();
    }
    let start = s.journal.len();
    s.execute(
        "command.batch",
        &json!({"inside": 3, "commands": [
            {"command": "perspective.grid.lock", "params": {"on": true}},
            {"command": "perspective.grid.lock", "params": {"on": false}},
            {"command": "perspective.grid.set", "params": {"locked": true}}
        ]}),
    )
    .unwrap();
    replay_from(&s, start, &mut replayed);
    for session in [&s, &replayed] {
        assert_eq!(session.doc().unwrap().history.undo.len(), 1, "the definition records one undo step");
        assert!(grid_of(&session.doc().unwrap().doc).locked);
    }
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
    for session in [&mut s, &mut replayed] {
        session.execute("edit.undo", &json!({})).unwrap();
        assert!(!grid_of(&session.doc().unwrap().doc).locked, "Undo restores the unlocked grid");
        assert_eq!(session.doc().unwrap().history.undo.len(), 0);
    }
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
}

/// Committing a default grid definition stores a grid and adds one undo step, as journal replay does.
#[test]
fn committing_a_default_grid_definition_adds_an_undo_step() {
    use vectorcraft_tools::distort::perspective;

    let (mut s, _, _) = two_squares(true);
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    for session in [&mut s, &mut replayed] {
        Arc::make_mut(&mut session.doc_mut().unwrap().doc).unknown.remove(perspective::DOC_KEY);
        assert!(session.doc().unwrap().doc.unknown.get(perspective::DOC_KEY).is_none(), "the document starts without a stored grid");
    }
    let start = s.journal.len();
    let steps = s.doc().unwrap().history.undo.len();
    let replay_steps = replayed.doc().unwrap().history.undo.len();
    s.begin_interaction("Define Perspective Grid").unwrap();
    s.preview("perspective.grid.set", &json!({})).unwrap();
    s.commit_interaction().unwrap();
    assert!(s.doc().unwrap().doc.unknown.get(perspective::DOC_KEY).is_some(), "the commit stores the default grid definition");
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "storing the default definition adds one undo step");
    replay_from(&s, start, &mut replayed);
    assert_eq!(replayed.doc().unwrap().history.undo.len(), replay_steps + 1, "replay adds one undo step for the definition");
    assert_eq!(replayed.doc().unwrap().history.undo.len(), s.doc().unwrap().history.undo.len(), "live and replay have the same undo depth");
    assert!(replayed.doc().unwrap().doc == s.doc().unwrap().doc, "live and replay store the same document");
}

/// A panel grid lock definition adds one undo step and Undo unlocks it, matching journal replay.
#[test]
fn committing_a_grid_lock_definition_adds_an_undo_step() {
    use crate::cmd::distortcmds::grid_of;

    for replace in [false, true] {
        let (mut s, _, _) = two_squares(true);
        s.execute("perspective.grid.set", &json!({"locked": false})).unwrap();
        let mut replayed = Session::new();
        replay_from(&s, 0, &mut replayed);
        let start = s.journal.len();
        let steps = s.doc().unwrap().history.undo.len();
        s.begin_interaction("Define Perspective Grid").unwrap();
        if replace {
            s.preview("perspective.grid.show", &json!({"visible": true})).unwrap();
        }
        s.preview("perspective.grid.set", &json!({"locked": true})).unwrap();
        s.commit_interaction().unwrap();
        replay_from(&s, start, &mut replayed);
        for session in [&s, &replayed] {
            assert_eq!(session.doc().unwrap().history.undo.len(), steps + 1, "replace {replace}: the lock definition adds one undo step");
            assert!(grid_of(&session.doc().unwrap().doc).locked, "replace {replace}: the committed grid is locked");
        }
        assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc, "replace {replace}: replay matches the committed definition");
        let undo_start = s.journal.len();
        s.execute("edit.undo", &json!({})).unwrap();
        replay_from(&s, undo_start, &mut replayed);
        for session in [&s, &replayed] {
            assert!(!grid_of(&session.doc().unwrap().doc).locked, "replace {replace}: Undo restores the unlocked definition");
            assert_eq!(session.doc().unwrap().history.undo.len(), steps, "replace {replace}: Undo consumes the definition step");
        }
        assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc, "replace {replace}: replay matches the document after Undo");
    }
}

/// Undo restores both spacing and lock from a committed panel definition, matching journal replay.
#[test]
fn undoing_a_grid_definition_restores_spacing_and_lock() {
    use crate::cmd::distortcmds::grid_of;

    let (mut s, _, _) = two_squares(true);
    s.execute("perspective.grid.set", &json!({"locked": false})).unwrap();
    let before = grid_of(&s.doc().unwrap().doc);
    let steps = s.doc().unwrap().history.undo.len();
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    let start = s.journal.len();
    s.begin_interaction("Define Perspective Grid").unwrap();
    s.preview("perspective.grid.set", &json!({"cell": before.cell * 2.0, "locked": true})).unwrap();
    s.commit_interaction().unwrap();
    replay_from(&s, start, &mut replayed);
    for session in [&s, &replayed] {
        let grid = grid_of(&session.doc().unwrap().doc);
        assert_ne!(grid.cell, before.cell, "the committed definition changes spacing");
        assert!(grid.locked, "the committed definition locks the grid");
        assert_eq!(session.doc().unwrap().history.undo.len(), steps + 1, "the definition adds one undo step");
    }
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc, "replay matches the committed spacing and lock definition");
    let undo_start = s.journal.len();
    s.execute("edit.undo", &json!({})).unwrap();
    replay_from(&s, undo_start, &mut replayed);
    for session in [&s, &replayed] {
        let grid = grid_of(&session.doc().unwrap().doc);
        assert_eq!(grid.cell, before.cell, "Undo restores the original spacing");
        assert_eq!(grid.locked, before.locked, "Undo restores the original lock");
        assert_eq!(session.doc().unwrap().history.undo.len(), steps, "Undo consumes the definition step");
    }
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc, "replay matches the document after Undo");
}

/// Undoing a committed panel move returns to the saved document, matching journal replay.
#[test]
fn undoing_a_panel_move_restores_the_saved_state() {
    for stored_grid in [false, true] {
        let (mut s, target, _) = two_squares(true);
        if stored_grid {
            s.execute("perspective.grid.set", &json!({})).unwrap();
        }
        let mut replayed = Session::new();
        replay_from(&s, 0, &mut replayed);
        for session in [&mut s, &mut replayed] {
            session.doc_mut().unwrap().mark_saved();
            assert!(!session.doc().unwrap().is_dirty(), "stored grid {stored_grid}: the starting document is saved");
        }
        let before = s.doc().unwrap().doc.bounds_of(&[target], false);
        let steps = s.doc().unwrap().history.undo.len();
        let start = s.journal.len();
        s.begin_interaction("Move").unwrap();
        s.preview("object.move", &json!({"dx": 50, "dy": 0})).unwrap();
        s.commit_interaction().unwrap();
        replay_from(&s, start, &mut replayed);
        for session in [&s, &replayed] {
            assert!(session.doc().unwrap().is_dirty(), "stored grid {stored_grid}: the committed move modifies the document");
            assert_ne!(session.doc().unwrap().doc.bounds_of(&[target], false), before, "stored grid {stored_grid}: the square moves");
            assert_eq!(session.doc().unwrap().history.undo.len(), steps + 1, "stored grid {stored_grid}: the move adds one undo step");
        }
        let undo_start = s.journal.len();
        s.execute("edit.undo", &json!({})).unwrap();
        replay_from(&s, undo_start, &mut replayed);
        for session in [&s, &replayed] {
            assert!(!session.doc().unwrap().is_dirty(), "stored grid {stored_grid}: Undo restores the saved state");
            assert_eq!(session.doc().unwrap().doc.bounds_of(&[target], false), before, "stored grid {stored_grid}: Undo restores the square");
            assert_eq!(session.doc().unwrap().history.undo.len(), steps, "stored grid {stored_grid}: Undo consumes the move step");
        }
        assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc, "stored grid {stored_grid}: replay matches the document after Undo");
    }
}

/// Undoing artwork committed with a grid visibility preview keeps the grid shown, matching
/// separate commands and journal replay for both a kept batch and a panel interaction.
#[test]
fn undoing_artwork_keeps_the_committed_grid_visibility_preview() {
    use crate::cmd::distortcmds::grid_of;

    for batch in [true, false] {
        let (mut alone, _, _) = two_squares(true);
        alone.execute("perspective.grid.show", &json!({"visible": true})).unwrap();
        alone.execute("object.move", &json!({"dx": 50, "dy": 0})).unwrap();
        alone.execute("edit.undo", &json!({})).unwrap();

        let (mut s, target, _) = two_squares(true);
        let steps = s.doc().unwrap().history.undo.len();
        let before = s.doc().unwrap().doc.bounds_of(&[target], false);
        assert!(!grid_of(&s.doc().unwrap().doc).visible, "batch {batch}: the grid starts hidden");
        if batch {
            s.execute(
                "command.batch",
                &json!({"inside": 2, "commands": [
                    {"command": "perspective.grid.show", "params": {"visible": true}},
                    {"command": "object.move", "params": {"dx": 50, "dy": 0}}
                ]}),
            )
            .unwrap();
        } else {
            s.begin_interaction("Show Grid and Move").unwrap();
            s.preview("perspective.grid.show", &json!({"visible": true})).unwrap();
            s.execute("object.move", &json!({"dx": 50, "dy": 0})).unwrap();
            s.commit_interaction().unwrap();
        }
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "batch {batch}: the commit adds one artwork undo step");
        assert_ne!(s.doc().unwrap().doc.bounds_of(&[target], false), before, "batch {batch}: the commit moves the square");
        assert!(grid_of(&s.doc().unwrap().doc).visible, "batch {batch}: the commit shows the grid");
        let mut replayed = Session::new();
        replay_from(&s, 0, &mut replayed);
        assert!(replayed.doc().unwrap().doc == s.doc().unwrap().doc, "batch {batch}: replay matches the committed document");
        assert_eq!(replayed.doc().unwrap().history.undo.len(), steps + 1, "batch {batch}: replay adds the same undo step");
        let undo_start = s.journal.len();
        s.execute("edit.undo", &json!({})).unwrap();
        replay_from(&s, undo_start, &mut replayed);
        assert_eq!(s.doc().unwrap().doc.bounds_of(&[target], false), before, "batch {batch}: Undo restores the square");
        assert!(grid_of(&s.doc().unwrap().doc).visible, "batch {batch}: Undo keeps the grid shown");
        assert_eq!(
            s.doc().unwrap().doc.node(target),
            alone.doc().unwrap().doc.node(target),
            "batch {batch}: Undo restores the same artwork as separate commands"
        );
        assert_eq!(
            grid_of(&s.doc().unwrap().doc),
            grid_of(&alone.doc().unwrap().doc),
            "batch {batch}: Undo keeps the same grid as separate commands"
        );
        assert!(replayed.doc().unwrap().doc == s.doc().unwrap().doc, "batch {batch}: replay matches the document after Undo");
        assert_eq!(replayed.doc().unwrap().history.undo.len(), steps, "batch {batch}: replay consumes only the artwork step");
    }
}

/// Canceling a preview of a grid definition restores its spacing and keeps the grid view change,
/// both in the live session and when its journal replays.
#[test]
fn a_canceled_preview_of_a_grid_definition_keeps_only_the_grid_view_change() {
    use crate::cmd::distortcmds::grid_of;
    let (mut s, _, _) = two_squares(true);
    let cell = grid_of(&s.doc().unwrap().doc).cell;
    let start = s.journal.len();
    s.begin_interaction("Define Perspective Grid").unwrap();
    s.preview("perspective.grid.set", &json!({"cell": cell * 2.0})).unwrap();
    assert_ne!(grid_of(&s.doc().unwrap().doc).cell, cell, "the preview changes the spacing");
    s.execute("perspective.grid.show", &json!({"visible": true})).unwrap();
    s.cancel_interaction().unwrap();
    let grid = grid_of(&s.doc().unwrap().doc);
    assert_eq!(grid.cell, cell, "the cancel puts the spacing back");
    assert!(grid.visible, "the grid still shows");
    let (mut replayed, _, _) = two_squares(true);
    replay_from(&s, start, &mut replayed);
    let grid = grid_of(&replayed.doc().unwrap().doc);
    assert_eq!(grid.cell, cell, "the replay puts the spacing back; journal {:?}", journaled(&s, start));
    assert!(grid.visible, "the replay shows the grid");
}

/// An explicit show command during a visibility preview keeps the grid shown after canceling,
/// both live and after journal replay.
#[test]
fn an_explicit_grid_show_during_a_visibility_preview_survives_cancel() {
    use crate::cmd::distortcmds::grid_of;

    let (mut s, _, _) = two_squares(true);
    let start = s.journal.len();
    assert!(!grid_of(&s.doc().unwrap().doc).visible, "the grid starts hidden");
    s.begin_interaction("Show Perspective Grid").unwrap();
    s.preview("perspective.grid.show", &json!({"visible": true})).unwrap();
    assert!(grid_of(&s.doc().unwrap().doc).visible, "the preview shows the grid");
    s.execute("perspective.grid.show", &json!({"visible": true})).unwrap();
    assert!(s.in_interaction(), "the outside show command leaves the preview open");
    assert!(grid_of(&s.doc().unwrap().doc).visible, "the outside command keeps the shown grid visible");
    s.cancel_interaction().unwrap();
    let grid = grid_of(&s.doc().unwrap().doc);
    assert!(grid.visible, "canceling keeps the explicitly shown grid visible");
    let (mut replayed, _, _) = two_squares(true);
    replay_from(&s, start, &mut replayed);
    let replayed_grid = grid_of(&replayed.doc().unwrap().doc);
    assert!(replayed_grid.visible, "replay keeps the explicitly shown grid visible");
    assert_eq!(replayed_grid, grid, "replay restores the same grid");
}

/// Showing a preview-hidden grid with an outside toggle preserves its original held point on
/// cancel, both live and after journal replay.
#[test]
fn a_grid_toggle_during_a_hide_preview_preserves_the_original_hold_on_cancel() {
    use crate::cmd::distortcmds::grid_of;

    let (mut s, _, start) = a_square_with_a_held_plane();
    let before = grid_of(&s.doc().unwrap().doc);
    assert!(before.visible, "the grid starts visible");
    assert!(before.inferred.is_some(), "the grid starts with a held point");
    s.begin_interaction("Hide Perspective Grid").unwrap();
    s.preview("perspective.grid.show", &json!({"visible": false})).unwrap();
    let preview = grid_of(&s.doc().unwrap().doc);
    assert!(!preview.visible, "the preview hides the grid");
    assert!(preview.inferred.is_none(), "the hidden preview holds no point");
    let result = s.execute("perspective.grid.show", &json!({})).unwrap();
    assert_eq!(result["visible"], json!(true), "the command without visibility toggles the hidden grid on");
    assert!(s.in_interaction(), "the outside toggle leaves the preview open");
    assert!(grid_of(&s.doc().unwrap().doc).visible, "the toggle shows the previewed grid");
    s.cancel_interaction().unwrap();
    let grid = grid_of(&s.doc().unwrap().doc);
    assert!(grid.visible, "canceling keeps the grid visible");
    assert_eq!(grid.inferred, before.inferred, "canceling restores the original held point");
    assert_eq!(grid, before, "canceling restores the original grid");
    let (mut replayed, _, _) = two_squares(true);
    replay_from(&s, start, &mut replayed);
    let replayed_grid = grid_of(&replayed.doc().unwrap().doc);
    assert!(replayed_grid.visible, "replay keeps the grid visible");
    assert_eq!(replayed_grid.inferred, before.inferred, "replay preserves the original held point");
    assert_eq!(replayed_grid, grid, "replay restores the same grid");
}

/// An explicit clear during a hide preview releases the snapshot's held point without an undo
/// step, both live and after journal replay, while canceling restores the visible grid.
#[test]
fn an_explicit_plane_clear_during_a_hide_preview_survives_cancel() {
    use crate::cmd::distortcmds::grid_of;

    let (mut s, _, start) = a_square_with_a_held_plane();
    let before = grid_of(&s.doc().unwrap().doc);
    let undo_steps = s.doc().unwrap().history.undo.len();
    assert!(before.visible, "the grid starts visible");
    assert!(before.inferred.is_some(), "the grid starts with a held point");
    s.begin_interaction("Hide Perspective Grid").unwrap();
    s.preview("perspective.grid.show", &json!({"visible": false})).unwrap();
    let preview = grid_of(&s.doc().unwrap().doc);
    assert!(!preview.visible, "the preview hides the grid");
    assert!(preview.inferred.is_none(), "the preview releases the shown point");
    let expected_result = s.execute("perspective.plane.infer", &json!({})).unwrap();
    let result = s.execute("perspective.plane.infer", &json!({"clear": true})).unwrap();
    assert_eq!(result, expected_result, "clearing an empty shown grid returns its current inference state");
    assert!(s.in_interaction(), "the outside clear leaves the preview open");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo_steps, "the clear adds no undo step");
    s.cancel_interaction().unwrap();
    let grid = grid_of(&s.doc().unwrap().doc);
    assert!(grid.visible, "canceling restores the visible grid");
    assert!(grid.inferred.is_none(), "canceling keeps the explicit clear");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo_steps, "canceling adds no undo step");
    let (mut replayed, _, _) = two_squares(true);
    replay_from(&s, start, &mut replayed);
    let replayed_grid = grid_of(&replayed.doc().unwrap().doc);
    assert!(replayed_grid.visible, "replay restores the visible grid");
    assert!(replayed_grid.inferred.is_none(), "replay preserves the explicit clear");
    assert_eq!(replayed_grid, grid, "replay restores the same grid");
    assert_eq!(replayed.doc().unwrap().history.undo.len(), undo_steps, "replay adds no undo step for the clear");
}

/// Explicitly inferring a preview's held point preserves it after canceling without an undo step,
/// both live and after journal replay.
#[test]
fn an_explicit_plane_inference_of_a_previewed_point_survives_cancel() {
    use crate::cmd::distortcmds::grid_of;
    use craft_geom::Point;

    let (mut s, _, _) = two_squares(true);
    let start = s.journal.len();
    s.execute("perspective.grid.show", &json!({"visible": true})).unwrap();
    let before = grid_of(&s.doc().unwrap().doc);
    let undo_steps = s.doc().unwrap().history.undo.len();
    assert!(before.visible, "the grid starts visible");
    assert!(before.inferred.is_none(), "the grid starts without a held point");
    let at = before.to_page(before.plane, Point::new(3.0 * before.cell, 2.0 * before.cell)).unwrap();
    let infer = json!({"at": [at.x, at.y], "tolerance": 1});
    s.begin_interaction("Position Perspective Plane").unwrap();
    let preview_result = s.preview("perspective.plane.infer", &infer).unwrap();
    assert_eq!(preview_result["source"], json!("gridline"), "the preview finds a gridline intersection");
    let preview = grid_of(&s.doc().unwrap().doc);
    assert!(preview.inferred.is_some(), "the preview holds a point");
    let snapshot = grid_of(&s.doc().unwrap().interaction.as_ref().unwrap().doc);
    assert!(snapshot.inferred.is_none(), "the preview leaves the snapshot without a held point");
    let result = s.execute("perspective.plane.infer", &infer).unwrap();
    assert_eq!(result, preview_result, "the outside inference explicitly sets the same point");
    assert!(s.in_interaction(), "the outside inference leaves the preview open");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo_steps, "the inference adds no undo step");
    s.cancel_interaction().unwrap();
    let grid = grid_of(&s.doc().unwrap().doc);
    assert!(grid.visible, "canceling keeps the grid visible");
    assert_eq!(grid.inferred, preview.inferred, "canceling preserves the explicitly held point");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo_steps, "canceling adds no undo step");
    let (mut replayed, _, _) = two_squares(true);
    replay_from(&s, start, &mut replayed);
    let replayed_grid = grid_of(&replayed.doc().unwrap().doc);
    assert!(replayed_grid.visible, "replay keeps the grid visible");
    assert_eq!(replayed_grid.inferred, preview.inferred, "replay preserves the explicitly held point");
    assert_eq!(replayed_grid, grid, "replay restores the same grid");
    assert_eq!(replayed.doc().unwrap().history.undo.len(), undo_steps, "replay adds no undo step for the inference");
}

/// A point inferred during a two-point grid's vertical vanishing point preview survives canceling,
/// both live and after journal replay.
#[test]
fn an_inferred_point_during_a_two_point_vertical_vanishing_point_preview_survives_cancel() {
    use crate::cmd::distortcmds::grid_of;
    use craft_geom::Point;

    let (mut s, _, _) = two_squares(true);
    let start = s.journal.len();
    s.execute("perspective.grid.show", &json!({"visible": true})).unwrap();
    let before = grid_of(&s.doc().unwrap().doc);
    assert_eq!(before.kind, 2, "the test grid uses two-point perspective");
    assert!(before.inferred.is_none(), "the grid starts without a held point");
    s.begin_interaction("Define Perspective Grid").unwrap();
    s.preview("perspective.grid.set", &json!({"vpVertical": [before.vp_vertical[0] + 100.0, before.vp_vertical[1] - 100.0]})).unwrap();
    let preview = grid_of(&s.doc().unwrap().doc);
    assert_ne!(preview.vp_vertical, before.vp_vertical, "the preview changes the vertical vanishing point");
    let at = preview.to_page(preview.plane, Point::new(3.0 * preview.cell, 2.0 * preview.cell)).unwrap();
    let result = s.execute("perspective.plane.infer", &json!({"at": [at.x, at.y], "tolerance": 1})).unwrap();
    assert_eq!(result["source"], json!("gridline"), "the outside inference finds a gridline intersection");
    assert!(s.in_interaction(), "the outside inference leaves the preview open");
    let held = grid_of(&s.doc().unwrap().doc).inferred;
    assert!(held.is_some(), "the outside inference holds a point");
    s.cancel_interaction().unwrap();
    let grid = grid_of(&s.doc().unwrap().doc);
    assert_eq!(grid.vp_vertical, before.vp_vertical, "canceling restores the vertical vanishing point");
    assert_eq!(grid.inferred, held, "canceling preserves the inferred point in the same frame");
    let (mut replayed, _, _) = two_squares(true);
    replay_from(&s, start, &mut replayed);
    let replayed_grid = grid_of(&replayed.doc().unwrap().doc);
    assert_eq!(replayed_grid.inferred, held, "replay preserves the inferred point");
    assert_eq!(replayed_grid, grid, "replay restores the same grid");
}

/// A point inferred during a visibility preview is released when canceling restores the hidden
/// grid, both live and after journal replay.
#[test]
fn an_inferred_point_during_a_visibility_preview_is_cleared_on_cancel() {
    use crate::cmd::distortcmds::grid_of;
    use craft_geom::Point;

    let (mut s, _, _) = two_squares(true);
    let start = s.journal.len();
    let before = grid_of(&s.doc().unwrap().doc);
    assert!(!before.visible, "the grid starts hidden");
    assert!(before.inferred.is_none(), "the hidden grid starts without a held point");
    s.begin_interaction("Show Perspective Grid").unwrap();
    s.preview("perspective.grid.show", &json!({"visible": true})).unwrap();
    let preview = grid_of(&s.doc().unwrap().doc);
    assert!(preview.visible, "the preview shows the grid");
    let at = preview.to_page(preview.plane, Point::new(3.0 * preview.cell, 2.0 * preview.cell)).unwrap();
    let result = s.execute("perspective.plane.infer", &json!({"at": [at.x, at.y], "tolerance": 1})).unwrap();
    assert_eq!(result["source"], json!("gridline"), "the preview supplies a gridline intersection");
    assert!(s.in_interaction(), "the outside inference leaves the preview open");
    assert!(grid_of(&s.doc().unwrap().doc).inferred.is_some(), "the outside inference holds a point on the shown grid");
    s.cancel_interaction().unwrap();
    let grid = grid_of(&s.doc().unwrap().doc);
    assert!(!grid.visible, "canceling restores the hidden grid");
    assert!(grid.inferred.is_none(), "the restored hidden grid holds no point");
    assert_eq!(grid, before, "canceling restores the original grid");
    let (mut replayed, _, _) = two_squares(true);
    replay_from(&s, start, &mut replayed);
    let replayed_grid = grid_of(&replayed.doc().unwrap().doc);
    assert!(!replayed_grid.visible, "replay restores the hidden grid");
    assert!(replayed_grid.inferred.is_none(), "the replayed hidden grid holds no point");
    assert_eq!(replayed_grid, grid, "replay restores the same grid");
}

/// A toggle hides the shown grid during a definition preview, and canceling keeps that choice
/// while restoring the spacing, both live and after replay.
#[test]
fn a_grid_toggle_during_a_grid_definition_preview_keeps_the_choice_on_cancel() {
    use crate::cmd::distortcmds::grid_of;
    let (mut s, _, _) = two_squares(true);
    let grid = grid_of(&s.doc().unwrap().doc);
    assert!(!grid.visible, "the grid starts hidden");
    let cell = grid.cell;
    let start = s.journal.len();
    s.begin_interaction("Define Perspective Grid").unwrap();
    s.preview("perspective.grid.set", &json!({"cell": cell * 2.0, "visible": true})).unwrap();
    let grid = grid_of(&s.doc().unwrap().doc);
    assert!(grid.visible, "the preview shows the grid");
    assert_ne!(grid.cell, cell, "the preview changes the spacing");
    s.execute("perspective.grid.show", &json!({})).unwrap();
    assert!(!grid_of(&s.doc().unwrap().doc).visible, "the toggle hides the shown grid");
    s.cancel_interaction().unwrap();
    let grid = grid_of(&s.doc().unwrap().doc);
    assert!(!grid.visible, "canceling keeps the grid hidden");
    assert_eq!(grid.cell, cell, "canceling restores the spacing");
    let (mut replayed, _, _) = two_squares(true);
    replay_from(&s, start, &mut replayed);
    let grid = grid_of(&replayed.doc().unwrap().doc);
    assert!(!grid.visible, "the replay keeps the grid hidden; journal {:?}", journaled(&s, start));
    assert_eq!(grid.cell, cell, "the replay restores the spacing");
}

/// An inferred point valid for a preview's viewing distance is cleared when canceling restores
/// a grid that would put the held plane behind the viewer, both live and after replay.
#[test]
fn an_inferred_plane_point_found_on_a_previewed_grid_stays_valid_in_the_snapshot() {
    use crate::cmd::distortcmds::grid_of;
    use craft_geom::Point;
    use vectorcraft_tools::distort::perspective::Plane;

    let (mut s, _, _) = two_squares(true);
    let before = grid_of(&s.doc().unwrap().doc);
    let start = s.journal.len();
    s.begin_interaction("Define Perspective Grid").unwrap();
    s.preview(
        "perspective.grid.set",
        &json!({"distance": before.distance * 10.0, "leftOffset": -before.distance * 2.0, "visible": true, "plane": "left"}),
    )
    .unwrap();
    let preview = grid_of(&s.doc().unwrap().doc);
    let at = preview.to_page(Plane::Left, Point::new(3.0 * preview.cell, 2.0 * preview.cell)).unwrap();
    let result = s.execute("perspective.plane.infer", &json!({"at": [at.x, at.y], "tolerance": 1})).unwrap();
    assert_eq!(result["source"], json!("gridline"), "the preview supplies a gridline intersection");
    let shown = grid_of(&s.doc().unwrap().doc);
    assert!(shown.inferred.is_some(), "the preview holds an inferred point");
    assert!(shown.validate().is_ok(), "the point is valid in the previewed grid");
    let mut restored = before.clone();
    restored.visible = shown.visible;
    restored.plane = shown.plane;
    restored.inferred = shown.inferred;
    assert!(restored.validate().is_err(), "the preview's inferred point is invalid at the original viewing distance");
    s.cancel_interaction().unwrap();
    let grid = grid_of(&s.doc().unwrap().doc);
    assert_eq!(grid.distance, before.distance, "canceling restores the viewing distance");
    assert_eq!(grid.left_offset, before.left_offset, "canceling restores the plane's placed offset");
    assert!(grid.inferred.is_none() || grid.validate().is_ok(), "the restored grid holds no invalid inferred point");
    assert!(grid.inferred.is_none(), "canceling clears the point that is invalid in the restored grid");
    let (mut replayed, _, _) = two_squares(true);
    replay_from(&s, start, &mut replayed);
    let grid = grid_of(&replayed.doc().unwrap().doc);
    assert_eq!(grid.distance, before.distance, "the replay restores the viewing distance");
    assert_eq!(grid.left_offset, before.left_offset, "the replay restores the plane's placed offset");
    assert!(grid.inferred.is_none() || grid.validate().is_ok(), "the replay holds no invalid inferred point");
    assert!(grid.inferred.is_none(), "the replay clears the invalid point; journal {:?}", journaled(&s, start));
}

/// A visible grid holds its ground plane through a gridline intersection, with an unattached
/// square ready to place on it. The journal start precedes the grid and positioning commands.
fn a_square_with_a_held_plane() -> (Session, NodeId, usize) {
    use crate::cmd::distortcmds::grid_of;
    use craft_geom::Point;
    use vectorcraft_tools::distort::perspective::Plane;

    let (mut s, target, _) = two_squares(true);
    let start = s.journal.len();
    s.execute("object.move", &json!({"ids": [target.0], "dx": 120, "dy": 150})).unwrap();
    s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    let grid = grid_of(&s.doc().unwrap().doc);
    let at = grid.to_page(Plane::Left, Point::new(3.0 * grid.cell, 2.0 * grid.cell)).unwrap();
    let result = s.execute("perspective.plane.infer", &json!({"at": [at.x, at.y], "tolerance": 1})).unwrap();
    assert_eq!(result["source"], json!("gridline"), "the grid supplies a positioning point");
    s.execute("perspective.plane.set", &json!({"plane": "ground"})).unwrap();
    assert!(grid_of(&s.doc().unwrap().doc).inferred.is_some(), "the ground plane is held before attachment");
    (s, target, start)
}

/// Committing an attachment preview with an outside view command releases the held plane.
/// Undo holds the point again, both live and after journal replay.
#[test]
fn an_attachment_preview_with_a_view_command_releases_the_plane_on_replay() {
    use crate::cmd::distortcmds::grid_of;

    let (mut s, target, start) = a_square_with_a_held_plane();
    let held = grid_of(&s.doc().unwrap().doc).inferred;
    let commit = s.journal.len();
    s.begin_interaction("Attach to Active Plane").unwrap();
    s.preview("perspective.attach", &json!({"ids": [target.0], "plane": "ground"})).unwrap();
    assert!(grid_of(&s.doc().unwrap().doc).inferred.is_some(), "the preview keeps the plane held during attachment");
    s.execute("perspective.grid.rulers", &json!({"on": true})).unwrap();
    assert!(s.in_interaction(), "the outside view command leaves the preview open");
    s.commit_interaction().unwrap();
    let grid = grid_of(&s.doc().unwrap().doc);
    assert!(grid.inferred.is_none(), "committing the preview releases the plane");
    assert_eq!(journaled(&s, commit), ["command.batch"], "the commit journals the attachment and view command together");
    let (mut replayed, _, _) = two_squares(true);
    replay_from(&s, start, &mut replayed);
    let replayed_grid = grid_of(&replayed.doc().unwrap().doc);
    assert!(replayed_grid.inferred.is_none(), "replaying the committed batch releases the plane");
    assert_eq!(serde_json::to_value(&replayed_grid).unwrap(), serde_json::to_value(&grid).unwrap(), "the replay leaves the same grid");
    let undo_start = s.journal.len();
    s.execute("edit.undo", &json!({})).unwrap();
    replay_from(&s, undo_start, &mut replayed);
    let restored = grid_of(&s.doc().unwrap().doc);
    assert_eq!(restored.inferred, held, "Undo holds the point released by commit again");
    assert!(restored.rulers, "Undo keeps the outside ruler change");
    assert_eq!(grid_of(&replayed.doc().unwrap().doc), restored, "replaying Undo restores the same held point and grid view");
}

/// Committing an inside attachment without a preview releases the held plane, and replaying
/// the journal leaves the same grid with no inferred point.
#[test]
fn an_attachment_inside_an_interaction_without_a_preview_releases_the_plane_on_replay() {
    use crate::cmd::distortcmds::grid_of;

    let (mut s, target, start) = a_square_with_a_held_plane();
    s.begin_interaction("Attach to Active Plane").unwrap();
    s.execute("perspective.attach", &json!({"ids": [target.0], "plane": "ground"})).unwrap();
    assert!(s.in_interaction(), "the outside attachment command leaves the interaction open");
    assert!(grid_of(&s.doc().unwrap().doc).inferred.is_some(), "the inside attachment keeps the plane held until commit");
    s.commit_interaction().unwrap();
    let grid = grid_of(&s.doc().unwrap().doc);
    assert!(grid.inferred.is_none(), "committing the inside attachment without a preview releases the plane");
    let (mut replayed, _, _) = two_squares(true);
    replay_from(&s, start, &mut replayed);
    let replayed_grid = grid_of(&replayed.doc().unwrap().doc);
    assert!(replayed_grid.inferred.is_none(), "replaying the committed inside attachment releases the plane");
    assert_eq!(serde_json::to_value(&replayed_grid).unwrap(), serde_json::to_value(&grid).unwrap(), "the replay leaves the same grid");
}

/// A kept batch containing an attachment releases the held plane just as the attachment alone
/// does, and its journal replays the same grid.
#[test]
fn a_kept_attachment_batch_releases_the_plane_without_inside_steps() {
    use crate::cmd::distortcmds::grid_of;

    let (mut alone, target, _) = a_square_with_a_held_plane();
    alone.execute("perspective.attach", &json!({"ids": [target.0], "plane": "ground"})).unwrap();
    let alone_grid = grid_of(&alone.doc().unwrap().doc);
    assert!(alone_grid.inferred.is_none(), "the attachment alone releases the plane");
    let (mut s, target, start) = a_square_with_a_held_plane();
    s.execute("command.batch", &json!({"commands": [{"command": "perspective.attach", "params": {"ids": [target.0], "plane": "ground"}}]})).unwrap();
    let grid = grid_of(&s.doc().unwrap().doc);
    assert!(grid.inferred.is_none(), "the kept batch releases the plane without an inside index");
    assert_eq!(
        serde_json::to_value(&grid).unwrap(),
        serde_json::to_value(&alone_grid).unwrap(),
        "batching leaves the same grid as the attachment alone"
    );
    let (mut replayed, _, _) = two_squares(true);
    replay_from(&s, start, &mut replayed);
    let replayed_grid = grid_of(&replayed.doc().unwrap().doc);
    assert!(replayed_grid.inferred.is_none(), "replaying the kept batch releases the plane");
    assert_eq!(serde_json::to_value(&replayed_grid).unwrap(), serde_json::to_value(&grid).unwrap(), "the replay leaves the same grid");
}

/// A kept attachment batch preserves a later inferred point just as the commands run separately
/// do, and replaying the journal preserves the same hold.
#[test]
fn a_kept_attachment_batch_preserves_a_later_inferred_point() {
    use crate::cmd::distortcmds::grid_of;

    let (mut alone, target, _) = a_square_with_a_held_plane();
    let before = grid_of(&alone.doc().unwrap().doc);
    let attach = json!({"ids": [target.0], "plane": "ground"});
    alone.execute("perspective.attach", &attach).unwrap();
    assert!(grid_of(&alone.doc().unwrap().doc).inferred.is_none(), "the separate attachment releases the original hold");
    let at = match &alone.doc().unwrap().doc.node(target).unwrap().kind {
        vectorcraft_doc::NodeKind::Path { path, .. } => path.subpaths[0].anchors[0].p,
        _ => panic!("the attached square is a path"),
    };
    let infer = json!({"at": [at.x, at.y], "tolerance": 1});
    let result = alone.execute("perspective.plane.infer", &infer).unwrap();
    assert_eq!(result["source"], json!("anchor"), "the attached square supplies the new point");
    let alone_grid = grid_of(&alone.doc().unwrap().doc);
    assert!(alone_grid.inferred.is_some(), "the separate inference holds a point");
    assert_ne!(alone_grid.inferred, before.inferred, "the new hold differs from the point used for attachment");

    let (mut s, batch_target, start) = a_square_with_a_held_plane();
    assert_eq!(batch_target, target, "both sessions attach the same square");
    s.execute(
        "command.batch",
        &json!({"commands": [
            {"command": "perspective.attach", "params": attach},
            {"command": "perspective.plane.infer", "params": infer}
        ]}),
    )
    .unwrap();
    let grid = grid_of(&s.doc().unwrap().doc);
    assert_eq!(grid.inferred, alone_grid.inferred, "the batch preserves the later hold as separate commands do");
    assert_eq!(grid, alone_grid, "the batch leaves the same grid as separate commands");
    let (mut replayed, _, _) = two_squares(true);
    replay_from(&s, start, &mut replayed);
    assert_eq!(grid_of(&replayed.doc().unwrap().doc), grid, "the replay preserves the same grid and later hold");
}

/// Clearing and inferring the same point after attachment starts a new hold that survives a
/// panel commit, matching separate commands both live and after journal replay.
#[test]
fn a_panel_commit_preserves_a_new_hold_at_the_same_point() {
    use crate::cmd::distortcmds::grid_of;
    use craft_geom::Point;
    use vectorcraft_tools::distort::perspective::Plane;

    let (mut alone, target, _) = a_square_with_a_held_plane();
    let before = grid_of(&alone.doc().unwrap().doc);
    let mut unheld = before.clone();
    unheld.inferred = None;
    let at = unheld.to_page(Plane::Left, Point::new(3.0 * unheld.cell, 2.0 * unheld.cell)).unwrap();
    let attach = json!({"ids": [target.0], "plane": "ground"});
    let clear = json!({"clear": true});
    let infer = json!({"at": [at.x, at.y], "tolerance": 1});
    alone.execute("perspective.attach", &attach).unwrap();
    alone.execute("perspective.plane.infer", &clear).unwrap();
    alone.execute("perspective.plane.infer", &infer).unwrap();
    let expected = grid_of(&alone.doc().unwrap().doc);
    assert_eq!(expected.inferred, before.inferred, "separate commands hold the same point again");
    assert!(expected.inferred.is_some(), "the new hold remains after separate commands");

    let (mut s, panel_target, start) = a_square_with_a_held_plane();
    assert_eq!(panel_target, target, "both sessions attach the same square");
    s.begin_interaction("Attach to Active Plane").unwrap();
    s.execute("perspective.attach", &attach).unwrap();
    assert!(grid_of(&s.doc().unwrap().doc).inferred.is_some(), "the panel defers releasing the placement hold");
    s.execute("perspective.plane.infer", &clear).unwrap();
    assert!(grid_of(&s.doc().unwrap().doc).inferred.is_none(), "the outside clear removes the placement hold");
    s.execute("perspective.plane.infer", &infer).unwrap();
    assert_eq!(grid_of(&s.doc().unwrap().doc).inferred, before.inferred, "the outside inference holds the same point again");
    assert!(s.in_interaction(), "the outside commands keep the panel interaction open");
    s.commit_interaction().unwrap();
    let grid = grid_of(&s.doc().unwrap().doc);
    assert_eq!(grid, expected, "committing preserves the new hold as separate commands do");
    let (mut replayed, _, _) = two_squares(true);
    replay_from(&s, start, &mut replayed);
    assert_eq!(grid_of(&replayed.doc().unwrap().doc), expected, "replay preserves the same new hold and grid");
}

/// Inferring the same point after attachment starts a new hold that survives a kept batch or
/// panel commit, matching separate commands both live and after journal replay.
#[test]
fn an_attachment_followed_by_same_point_inference_preserves_the_new_hold() {
    use crate::cmd::distortcmds::grid_of;
    use craft_geom::Point;
    use vectorcraft_tools::distort::perspective::Plane;

    let (mut alone, target, alone_start) = a_square_with_a_held_plane();
    let before = grid_of(&alone.doc().unwrap().doc);
    let mut unheld = before.clone();
    unheld.inferred = None;
    let at = unheld.to_page(Plane::Left, Point::new(3.0 * unheld.cell, 2.0 * unheld.cell)).unwrap();
    let attach = json!({"ids": [target.0], "plane": "ground"});
    let infer = json!({"at": [at.x, at.y], "tolerance": 1});
    alone.execute("perspective.attach", &attach).unwrap();
    assert!(grid_of(&alone.doc().unwrap().doc).inferred.is_none(), "the separate attachment releases the original hold");
    let result = alone.execute("perspective.plane.infer", &infer).unwrap();
    assert_eq!(result["source"], json!("gridline"), "the separate inference finds the gridline point");
    let expected = grid_of(&alone.doc().unwrap().doc);
    assert_eq!(expected.inferred, before.inferred, "separate commands hold the same point again");
    assert!(expected.inferred.is_some(), "the new hold remains after separate commands");
    let (mut replayed, _, _) = two_squares(true);
    replay_from(&alone, alone_start, &mut replayed);
    assert_eq!(grid_of(&replayed.doc().unwrap().doc), expected, "replaying the separate commands preserves the new hold and grid");

    for batch in [true, false] {
        let (mut s, interaction_target, start) = a_square_with_a_held_plane();
        assert_eq!(interaction_target, target, "batch {batch}: both sessions attach the same square");
        if batch {
            s.execute(
                "command.batch",
                &json!({"inside": 0, "commands": [
                    {"command": "perspective.attach", "params": attach},
                    {"command": "perspective.plane.infer", "params": infer}
                ]}),
            )
            .unwrap();
        } else {
            s.begin_interaction("Attach to Active Plane").unwrap();
            s.execute("perspective.attach", &attach).unwrap();
            assert_eq!(grid_of(&s.doc().unwrap().doc).inferred, before.inferred, "the panel defers releasing the original hold");
            let result = s.execute("perspective.plane.infer", &infer).unwrap();
            assert_eq!(result["source"], json!("gridline"), "the outside inference finds the same gridline point");
            assert_eq!(grid_of(&s.doc().unwrap().doc).inferred, before.inferred, "the outside inference holds the same point");
            assert!(s.in_interaction(), "the outside commands keep the panel interaction open");
            s.commit_interaction().unwrap();
        }
        let grid = grid_of(&s.doc().unwrap().doc);
        assert!(grid.inferred.is_some(), "batch {batch}: committing preserves the new hold");
        assert_eq!(grid, expected, "batch {batch}: committing leaves the same grid as separate commands");
        let (mut replayed, _, _) = two_squares(true);
        replay_from(&s, start, &mut replayed);
        assert_eq!(grid_of(&replayed.doc().unwrap().doc), expected, "batch {batch}: replay preserves the same new hold and grid");
    }
}

/// A clear, hiding the grid or choosing no plane during a frame preview clears the hold after
/// canceling too, both live and after replay.
#[test]
fn clearing_a_hold_during_a_grid_frame_preview_survives_cancel() {
    use crate::cmd::distortcmds::grid_of;

    for (command, params) in [
        ("perspective.plane.infer", json!({"clear": true})),
        ("perspective.grid.show", json!({"visible": false})),
        ("perspective.plane.set", json!({"plane": "none"})),
    ] {
        let (mut s, _, start) = a_square_with_a_held_plane();
        let before = grid_of(&s.doc().unwrap().doc);
        s.begin_interaction("Define Perspective Grid").unwrap();
        s.preview("perspective.grid.set", &json!({"origin": [before.origin[0] + before.cell, before.origin[1]]})).unwrap();
        assert!(grid_of(&s.doc().unwrap().doc).inferred.is_some(), "{command}: the frame preview holds a point");
        s.execute(command, &params).unwrap();
        assert!(grid_of(&s.doc().unwrap().doc).inferred.is_none(), "{command}: the outside command clears the shown hold");
        s.cancel_interaction().unwrap();
        let grid = grid_of(&s.doc().unwrap().doc);
        assert_eq!(grid.origin, before.origin, "{command}: canceling restores the frame");
        assert!(grid.inferred.is_none(), "{command}: canceling keeps the hold cleared");
        let (mut replayed, _, _) = two_squares(true);
        replay_from(&s, start, &mut replayed);
        assert_eq!(grid_of(&replayed.doc().unwrap().doc), grid, "{command}: replay keeps the same cleared grid; journal {:?}", journaled(&s, start));
    }
}

/// Undoing a kept batch restores the grid origin and artwork while preserving an explicit
/// hold clear, matching separate commands both live and after journal replay.
#[test]
fn undoing_a_grid_frame_batch_preserves_an_explicit_hold_clear() {
    use crate::cmd::distortcmds::grid_of;

    let (mut alone, target, alone_start) = a_square_with_a_held_plane();
    let before = grid_of(&alone.doc().unwrap().doc);
    let bounds = alone.doc().unwrap().doc.bounds_of(&[target], false);
    let origin = json!({"origin": [before.origin[0] + before.cell, before.origin[1]]});
    let clear = json!({"clear": true});
    let movement = json!({"ids": [target.0], "dx": 50, "dy": 0});
    alone.execute("perspective.grid.set", &origin).unwrap();
    let shifted = grid_of(&alone.doc().unwrap().doc);
    assert_ne!(shifted.origin, before.origin, "the origin parameter changes the frame");
    assert_eq!(shifted.inferred, before.inferred, "the origin change preserves the held point before clearing");
    assert!(shifted.validate().is_ok(), "the shifted grid keeps the held point valid");
    alone.execute("perspective.plane.infer", &clear).unwrap();
    alone.execute("object.move", &movement).unwrap();
    let committed = alone.doc().unwrap().doc.clone();
    alone.execute("edit.undo", &json!({})).unwrap();
    let mut expected = grid_of(&alone.doc().unwrap().doc);
    assert_eq!(expected.origin, shifted.origin, "undoing the separate move keeps the edited origin");
    assert!(expected.inferred.is_none(), "undoing the separate move keeps the hold cleared");
    assert_eq!(alone.doc().unwrap().doc.bounds_of(&[target], false), bounds, "undoing the separate move restores the artwork");
    expected.origin = before.origin;
    let (mut replayed_alone, _, _) = two_squares(true);
    replay_from(&alone, alone_start, &mut replayed_alone);
    assert_eq!(replayed_alone.doc().unwrap().doc, alone.doc().unwrap().doc, "separate commands replay the same document after Undo");

    let (mut s, batch_target, start) = a_square_with_a_held_plane();
    assert_eq!(batch_target, target, "both sessions move the same square");
    let steps = s.doc().unwrap().history.undo.len();
    s.execute(
        "command.batch",
        &json!({"inside": 3, "commands": [
            {"command": "perspective.grid.set", "params": origin},
            {"command": "perspective.plane.infer", "params": clear},
            {"command": "object.move", "params": movement}
        ]}),
    )
    .unwrap();
    assert_eq!(s.doc().unwrap().doc, committed, "the kept preview commits the same grid and artwork as separate commands");
    assert_ne!(s.doc().unwrap().doc.bounds_of(&[target], false), bounds, "the committed batch moves the square");
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "the batch commits one undo step");
    let (mut replayed, _, _) = two_squares(true);
    replay_from(&s, start, &mut replayed);
    assert_eq!(replayed.doc().unwrap().doc, committed, "replay commits the same grid and artwork");
    let undo_start = s.journal.len();
    s.execute("edit.undo", &json!({})).unwrap();
    replay_from(&s, undo_start, &mut replayed);
    for session in [&s, &replayed] {
        let grid = grid_of(&session.doc().unwrap().doc);
        assert_eq!(grid.origin, before.origin, "Undo restores the origin live and on replay");
        assert!(grid.inferred.is_none(), "Undo keeps the hold cleared live and on replay");
        assert_eq!(grid, expected, "Undo keeps the same cleared grid as separate commands with the original origin restored");
        assert_eq!(session.doc().unwrap().doc.bounds_of(&[target], false), bounds, "Undo restores the artwork");
    }
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc, "replay matches the document after Undo");
}

/// An outside inference during an opacity preview keeps its new point when canceling restores
/// the opacity, both live and after replay.
#[test]
fn an_inferred_point_during_an_opacity_preview_survives_cancel() {
    use crate::cmd::distortcmds::grid_of;
    use craft_geom::Point;
    use vectorcraft_tools::distort::perspective::Plane;

    let (mut s, _, start) = a_square_with_a_held_plane();
    let before = grid_of(&s.doc().unwrap().doc);
    s.begin_interaction("Define Perspective Grid").unwrap();
    s.preview("perspective.grid.set", &json!({"opacity": before.opacity / 2.0})).unwrap();
    let preview = grid_of(&s.doc().unwrap().doc);
    assert_ne!(preview.opacity, before.opacity, "the preview changes opacity");
    let at = preview.to_page(Plane::Ground, Point::new(5.0 * preview.cell, 4.0 * preview.cell)).unwrap();
    let result = s.execute("perspective.plane.infer", &json!({"at": [at.x, at.y], "tolerance": 1})).unwrap();
    assert_eq!(result["source"], json!("gridline"), "the shown grid supplies the new point");
    let held = grid_of(&s.doc().unwrap().doc).inferred;
    assert!(held.is_some(), "the outside inference holds a point");
    assert_ne!(held, before.inferred, "the outside inference holds a new point");
    s.cancel_interaction().unwrap();
    let grid = grid_of(&s.doc().unwrap().doc);
    assert_eq!(grid.opacity, before.opacity, "canceling restores opacity");
    assert_eq!(grid.inferred, held, "canceling preserves the new point in the same frame");
    let (mut replayed, _, _) = two_squares(true);
    replay_from(&s, start, &mut replayed);
    assert_eq!(grid_of(&replayed.doc().unwrap().doc), grid, "replay restores opacity and keeps the new hold; journal {:?}", journaled(&s, start));
}

/// A panel commit releases the latest hold used for attachment and preserves a later unused
/// hold, matching separate commands and their journal replay.
#[test]
fn a_panel_commit_releases_only_the_latest_hold_used_for_attachment() {
    use crate::cmd::distortcmds::grid_of;

    for attach_again in [false, true] {
        let (mut alone, target, _) = a_square_with_a_held_plane();
        let other = alone.doc().unwrap().doc.layers[0].children().unwrap().iter().find(|n| n.id != target).unwrap().id;
        // The smaller square lies below the ground plane's horizon for both held points.
        let place_other = json!({"ids": [other.0], "dx": 220, "dy": 250});
        alone.execute("object.move", &place_other).unwrap();
        let before = grid_of(&alone.doc().unwrap().doc);
        let attach = json!({"ids": [target.0], "plane": "ground"});
        alone.execute("perspective.attach", &attach).unwrap();
        let at = match &alone.doc().unwrap().doc.node(target).unwrap().kind {
            vectorcraft_doc::NodeKind::Path { path, .. } => path.subpaths[0].anchors[0].p,
            _ => panic!("the attached square is a path"),
        };
        let infer = json!({"at": [at.x, at.y], "tolerance": 1});
        let result = alone.execute("perspective.plane.infer", &infer).unwrap();
        assert_eq!(result["source"], json!("anchor"), "the first attachment supplies the later point");
        let held = grid_of(&alone.doc().unwrap().doc).inferred;
        assert!(held.is_some(), "the separate inference holds the later point");
        assert_ne!(held, before.inferred, "the later hold differs from the first placement's hold");
        let second = json!({"ids": [other.0], "plane": "ground"});
        if attach_again {
            alone.execute("perspective.attach", &second).unwrap();
        }
        let expected = grid_of(&alone.doc().unwrap().doc);
        assert_eq!(expected.inferred, if attach_again { None } else { held }, "separate commands release only a used hold");

        let (mut s, panel_target, start) = a_square_with_a_held_plane();
        assert_eq!(panel_target, target, "both sessions place the same first square");
        s.execute("object.move", &place_other).unwrap();
        s.begin_interaction("Attach to Active Plane").unwrap();
        s.execute("perspective.attach", &attach).unwrap();
        s.execute("perspective.plane.infer", &infer).unwrap();
        assert_eq!(grid_of(&s.doc().unwrap().doc).inferred, held, "the panel holds the later point before commit");
        if attach_again {
            s.execute("perspective.attach", &second).unwrap();
        }
        assert!(s.in_interaction(), "the outside commands leave the panel interaction open");
        s.commit_interaction().unwrap();
        let grid = grid_of(&s.doc().unwrap().doc);
        assert_eq!(grid, expected, "attach again {attach_again}: committing matches separate commands");
        let (mut replayed, _, _) = two_squares(true);
        replay_from(&s, start, &mut replayed);
        assert_eq!(
            grid_of(&replayed.doc().unwrap().doc),
            grid,
            "attach again {attach_again}: replay keeps the same hold; journal {:?}",
            journaled(&s, start)
        );
    }
}

/// Canceling a grid visibility preview hides the grid, while an outside view command stays.
/// Discarded batches follow the same rule for preview steps and inside steps, live and after replay.
#[test]
fn a_discarded_batch_keeps_only_inside_grid_visibility_changes() {
    use crate::cmd::distortcmds::grid_of;

    let (mut live, _, _) = two_squares(true);
    let live_start = live.journal.len();
    assert!(!grid_of(&live.doc().unwrap().doc).visible, "the live grid starts hidden");
    live.begin_interaction("Show Perspective Grid").unwrap();
    live.preview("perspective.grid.show", &json!({"visible": true})).unwrap();
    assert!(grid_of(&live.doc().unwrap().doc).visible, "the live preview shows the grid");
    live.cancel_interaction().unwrap();
    let expected = grid_of(&live.doc().unwrap().doc);
    assert!(!expected.visible, "canceling the live preview hides the grid");
    assert!(journaled(&live, live_start).is_empty(), "the canceled preview journals nothing");
    let (mut replayed, _, _) = two_squares(true);
    replay_from(&live, live_start, &mut replayed);
    assert_eq!(grid_of(&replayed.doc().unwrap().doc), expected, "replay keeps the canceled preview's grid hidden");

    let (mut outside, _, _) = two_squares(true);
    let outside_start = outside.journal.len();
    outside.begin_interaction("Rotate").unwrap();
    outside.preview("object.rotate", &json!({"angle": 30})).unwrap();
    outside.execute("perspective.grid.show", &json!({"visible": true})).unwrap();
    outside.cancel_interaction().unwrap();
    let shown = grid_of(&outside.doc().unwrap().doc);
    assert!(shown.visible, "canceling keeps the outside view command's grid shown");
    let (mut replayed, _, _) = two_squares(true);
    replay_from(&outside, outside_start, &mut replayed);
    assert_eq!(grid_of(&replayed.doc().unwrap().doc), shown, "replay keeps the outside view command's grid shown");

    for inside in [json!(1), json!(true), json!(0)] {
        let (mut s, _, _) = two_squares(true);
        let start = s.journal.len();
        s.execute(
            "command.batch",
            &json!({"discard": true, "inside": inside, "commands": [{"command": "perspective.grid.show", "params": {"visible": true}}]}),
        )
        .unwrap();
        let expected = if inside == json!(0) { &shown } else { &expected };
        assert_eq!(&grid_of(&s.doc().unwrap().doc), expected, "inside {inside}: only an inside view change stays");
        let (mut replayed, _, _) = two_squares(true);
        replay_from(&s, start, &mut replayed);
        assert_eq!(
            &grid_of(&replayed.doc().unwrap().doc),
            expected,
            "inside {inside}: replay keeps the same visibility; journal {:?}",
            journaled(&s, start)
        );
    }
}

/// Canceling a grid visibility preview keeps an outside ruler change and restores the hidden
/// grid. A discarded batch with the same preview boundary does the same, live and after replay.
#[test]
fn a_ruler_change_during_a_visibility_preview_keeps_only_the_ruler_change() {
    use crate::cmd::distortcmds::grid_of;

    let (mut s, _, _) = two_squares(true);
    let start = s.journal.len();
    let before = grid_of(&s.doc().unwrap().doc);
    assert!(!before.visible, "the grid starts hidden");
    let mut expected = before.clone();
    expected.rulers = !before.rulers;
    s.begin_interaction("Show Perspective Grid").unwrap();
    s.preview("perspective.grid.show", &json!({"visible": true})).unwrap();
    assert!(grid_of(&s.doc().unwrap().doc).visible, "the preview shows the grid");
    s.execute("perspective.grid.rulers", &json!({"on": expected.rulers})).unwrap();
    assert!(s.in_interaction(), "the outside ruler change leaves the preview open");
    s.cancel_interaction().unwrap();
    assert_eq!(grid_of(&s.doc().unwrap().doc), expected, "canceling hides the grid and keeps only the ruler change");
    let (mut replayed, _, _) = two_squares(true);
    replay_from(&s, start, &mut replayed);
    assert_eq!(grid_of(&replayed.doc().unwrap().doc), expected, "replay hides the grid and keeps only the ruler change");

    let (mut batch, _, _) = two_squares(true);
    let batch_start = batch.journal.len();
    batch
        .execute(
            "command.batch",
            &json!({"discard": true, "inside": 1, "commands": [
                {"command": "perspective.grid.show", "params": {"visible": true}},
                {"command": "perspective.grid.rulers", "params": {"on": expected.rulers}}
            ]}),
        )
        .unwrap();
    assert_eq!(grid_of(&batch.doc().unwrap().doc), expected, "discarding the batch keeps the same hidden grid and ruler change");
    let (mut replayed, _, _) = two_squares(true);
    replay_from(&batch, batch_start, &mut replayed);
    assert_eq!(grid_of(&replayed.doc().unwrap().doc), expected, "replaying the discarded batch keeps the same grid");
}

/// Canceling a cosmetic grid preview restores its appearance and original held point while
/// retaining an outside ruler change, both live and after replay.
#[test]
fn canceling_a_cosmetic_grid_preview_preserves_the_held_point_and_view_change() {
    use crate::cmd::distortcmds::grid_of;

    let (mut s, _, start) = a_square_with_a_held_plane();
    let before = grid_of(&s.doc().unwrap().doc);
    s.begin_interaction("Define Perspective Grid").unwrap();
    s.preview("perspective.grid.set", &json!({"opacity": before.opacity / 2.0})).unwrap();
    let preview = grid_of(&s.doc().unwrap().doc);
    assert_ne!(preview.opacity, before.opacity, "the preview changes gridline opacity");
    assert_eq!(preview.inferred, before.inferred, "the cosmetic preview keeps the held point");
    s.execute("perspective.grid.rulers", &json!({"on": !before.rulers})).unwrap();
    assert!(s.in_interaction(), "the outside ruler change leaves the panel interaction open");
    s.cancel_interaction().unwrap();
    let grid = grid_of(&s.doc().unwrap().doc);
    assert_eq!(grid.opacity, before.opacity, "canceling restores gridline opacity");
    assert_ne!(grid.rulers, before.rulers, "canceling keeps the outside ruler change");
    assert_eq!(grid.inferred, before.inferred, "canceling keeps the point held before the preview");
    let mut expected = before;
    expected.rulers = !expected.rulers;
    assert_eq!(grid, expected, "only the ruler setting changes after canceling");
    let (mut replayed, _, _) = two_squares(true);
    replay_from(&s, start, &mut replayed);
    assert_eq!(grid_of(&replayed.doc().unwrap().doc), grid, "the replay restores appearance and hold while keeping rulers changed");
}

/// Canceling a one-point grid preview restores the two-point definition and its own earlier hold,
/// or no hold if it had none. A point from the preview's frame stays out, live and after replay.
#[test]
fn canceling_a_different_grid_model_restores_only_the_original_frames_held_point() {
    use crate::cmd::distortcmds::grid_of;
    use craft_geom::Point;
    use vectorcraft_tools::distort::perspective::Plane;

    for held_before in [false, true] {
        let (mut s, _, _) = two_squares(true);
        let start = s.journal.len();
        s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
        if held_before {
            let grid = grid_of(&s.doc().unwrap().doc);
            let at = grid.to_page(Plane::Left, Point::new(3.0 * grid.cell, 2.0 * grid.cell)).unwrap();
            s.execute("perspective.plane.infer", &json!({"at": [at.x, at.y], "tolerance": 1})).unwrap();
        }
        let before = grid_of(&s.doc().unwrap().doc);
        assert_eq!(before.inferred.is_some(), held_before, "the original grid has the requested hold state");
        s.begin_interaction("Define Perspective Grid").unwrap();
        s.preview("perspective.grid.preset", &json!({"kind": 1})).unwrap();
        let preview = grid_of(&s.doc().unwrap().doc);
        assert_ne!(preview.kind, before.kind, "the preview uses a different perspective model");
        let at = preview.to_page(Plane::Left, Point::new(5.0 * preview.cell, 4.0 * preview.cell)).unwrap();
        let result = s.execute("perspective.plane.infer", &json!({"at": [at.x, at.y], "tolerance": 1})).unwrap();
        assert_eq!(result["source"], json!("gridline"), "the preview supplies a positioning point");
        let shown = grid_of(&s.doc().unwrap().doc);
        assert!(shown.inferred.is_some(), "the preview holds the inferred point");
        assert_ne!(shown.inferred, before.inferred, "the preview holds a different point from the original grid");
        let mut transplanted = before.clone();
        transplanted.inferred = shown.inferred;
        assert!(transplanted.validate().is_ok(), "validation alone accepts the point in the other grid frame");
        s.cancel_interaction().unwrap();
        let grid = grid_of(&s.doc().unwrap().doc);
        assert_eq!(grid.inferred, before.inferred, "canceling restores the original grid's own hold state");
        assert_ne!(grid.inferred, shown.inferred, "canceling keeps the point from the preview's frame out");
        assert_eq!(grid, before, "canceling restores the original grid");
        let (mut replayed, _, _) = two_squares(true);
        replay_from(&s, start, &mut replayed);
        let replayed_grid = grid_of(&replayed.doc().unwrap().doc);
        assert_eq!(replayed_grid.inferred, before.inferred, "the replay restores the original grid's own hold state");
        assert_ne!(replayed_grid.inferred, shown.inferred, "the replay keeps the point from the preview's frame out");
        assert_eq!(replayed_grid, grid, "the replay restores the same grid");
    }
}

/// A marked preview records its own transform after inside commands and replays the same art, selection, repeats, and paints.
#[test]
fn a_transform_preview_with_inside_commands_replays_the_same() {
    for (command, params) in [
        ("object.transform", json!({"matrix": [1, 0, 0, 1, 30, 15], "drawBehind": false})),
        ("object.transformEach", json!({"moveH": 30, "moveV": 15})),
        ("path.moveAnchors", json!({"dx": 30, "dy": 15, "patterns": false, "interpolate": false})),
        ("object.rotate", json!({"angle": 30})),
    ] {
        for edit_inside in [false, true] {
            let (mut s, _, other) = two_squares(true);
            let start = s.journal.len();
            s.execute("object.move", &json!({"dx": 10, "dy": 5})).unwrap();
            let before = s.doc().unwrap().last_transform.clone();
            s.begin_interaction("Transform").unwrap();
            s.preview(command, &params).unwrap();
            s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
            if edit_inside {
                s.execute("appearance.setItem", &json!({"index": 1, "weight": 3})).unwrap();
            }
            assert_eq!(s.doc().unwrap().last_transform, before);
            s.commit_interaction().unwrap();
            let entry = &s.journal.get(start + 1).unwrap().1;
            assert_eq!(entry["inside"], true);
            assert_eq!(s.journal_for_action(start + 1)[0].1["inside"], true);
            if command == "object.rotate" {
                assert_eq!(s.doc().unwrap().last_transform, before);
            } else {
                assert_ne!(s.doc().unwrap().last_transform, before);
            }
            assert_replays_with_repeats(&s, start, command);
            s.execute("object.transformAgain", &json!({})).unwrap();
            assert_replays_with_repeats(&s, start, command);
        }
    }
}

/// A kept batch preview preserves file restrictions on preview steps while inside steps keep ordinary file access.
#[test]
fn a_kept_batch_preview_confines_only_its_preview_steps_on_replay() {
    let dir = vectorcraft_testkit::TempDir::new("interaction-batch-nofiles");
    let path = dir.join("inside.vectorcraft").to_string_lossy().into_owned();
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    s.begin_interaction("Batch").unwrap();
    s.preview(
        "command.batch",
        &json!({"fileAccess": false, "commands": [
            {"command": "shape.rectangle", "params": {"x": 10, "y": 10, "width": 50, "height": 40}}
        ]}),
    )
    .unwrap();
    s.execute("document.save", &json!({"path": path})).unwrap();
    s.commit_interaction().unwrap();
    let (id, mut params) = s.journal.last().unwrap().clone();
    assert_eq!(id, "command.batch");
    assert_eq!(params["previewFileAccess"], false);
    assert!(params.get("fileAccess").is_none());
    assert_eq!(params["inside"], 1);
    assert_eq!(params["commands"][1]["command"], "document.save");
    std::fs::remove_file(&path).unwrap();

    let mut replayed = Session::new();
    replayed.execute("file.new", &json!({})).unwrap();
    replayed.replay(&id, &params).unwrap();
    assert!(dir.join("inside.vectorcraft").exists());
    assert_eq!(replayed.doc().unwrap().doc.node_count(), s.doc().unwrap().doc.node_count());

    let denied = dir.join("preview.vectorcraft").to_string_lossy().into_owned();
    params["commands"][0] = json!({"command": "document.save", "params": {"path": denied}});
    let e = replayed.replay(&id, &params).unwrap_err().to_string();
    assert!(e.contains("batch step 0") && e.contains("write authority is absent"), "{e}");
    assert!(!dir.join("preview.vectorcraft").exists());
}

/// A batch with file access disabled refuses a save even when its inside index is zero.
#[test]
fn a_confined_batch_with_inside_zero_refuses_a_save() {
    let dir = vectorcraft_testkit::TempDir::new("batch-inside-nofiles");
    let path = dir.join("denied.vectorcraft");
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    for preview_file_access in [json!(true), json!(false)] {
        let e = s
            .execute(
                "command.batch",
                &json!({"fileAccess": false, "previewFileAccess": preview_file_access, "inside": 0, "commands": [
                    {"command": "document.save", "params": {"path": path.to_string_lossy()}}
                ]}),
            )
            .unwrap_err()
            .to_string();
        assert!(e.contains("batch step 0") && e.contains("write authority is absent"), "{e}");
        assert!(!path.exists());
    }
}

/// A marked batch records its first transform only in the document where that transform ran.
#[test]
fn a_marked_batch_keeps_each_documents_own_repeat() {
    let mut s = Session::new();
    let mut before = Vec::new();
    for dx in [10, 20] {
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        s.execute("object.move", &json!({"dx": dx, "dy": 5})).unwrap();
        before.push(s.doc().unwrap().last_transform.clone());
    }
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.execute(
        "command.batch",
        &json!({"inside": true, "commands": [
            {"command": "object.transform", "params": {"matrix": [1, 0, 0, 1, 30, 15]}},
            {"command": "document.activate", "params": {"index": 1}},
            {"command": "object.transform", "params": {"matrix": [1, 0, 0, 1, 50, 25]}}
        ]}),
    )
    .unwrap();
    assert_eq!(s.doc().unwrap().last_transform, before[1]);
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    assert_ne!(s.doc().unwrap().last_transform, before[0]);
    assert!(matches!(&s.doc().unwrap().last_transform, Some(LastTransform::Matrix(matrix, _))
        if *matrix == craft_geom::Affine::translate(craft_geom::Vec2::new(30.0, 15.0))));
}

/// A batch preview rejects any inside marker without keeping edits or journal entries.
#[test]
fn a_batch_preview_rejects_inside() {
    for inside in [json!(true), json!(0), json!(1), json!(false), json!(null)] {
        let (mut s, _, _) = two_squares(true);
        let start = s.journal.len();
        let before = s.doc().unwrap().doc.clone();
        s.begin_interaction("Transform").unwrap();
        let result = s.preview(
            "command.batch",
            &json!({"inside": inside, "commands": [
                {"command": "object.transform", "params": {"matrix": [1, 0, 0, 1, 30, 15]}}
            ]}),
        );
        assert!(matches!(result, Err(EngineError::BadParams { cmd, msg })
            if cmd == "command.batch" && msg == "`inside` is not accepted in a preview"));
        assert!(s.doc().unwrap().doc.layers == before.layers);
        assert!(s.doc().unwrap().interaction.as_ref().unwrap().preview.is_none());
        s.commit_interaction().unwrap();
        assert_eq!(s.journal.len(), start);
    }
}

/// An empty batch preview is rejected without refreshing paints or leaving a preview to journal.
#[test]
fn an_empty_batch_preview_is_rejected() {
    let (mut s, _, _) = two_squares(true);
    s.prefs.new_art_basic = false;
    s.execute("paint.setFill", &json!({"color": "#ff0000", "defaultsOnly": true})).unwrap();
    let paint = s.paint.clone();
    let start = s.journal.len();
    s.begin_interaction("Batch").unwrap();
    let result = s.preview("command.batch", &json!({"commands": []}));
    assert!(matches!(result, Err(EngineError::BadParams { cmd, msg })
        if cmd == "command.batch" && msg == "an empty batch is not accepted in a preview"));
    assert_eq!(s.paint, paint);
    assert!(s.doc().unwrap().interaction.as_ref().unwrap().preview.is_none());
    s.commit_interaction().unwrap();
    assert_eq!(s.journal.len(), start);
}

/// An action keeps the preview marker and repeats the move from before the preview during playback.
#[test]
fn an_action_keeps_transform_again_inside_a_committed_preview() {
    let (mut s, _, _) = two_squares(true);
    let (mut played, _, _) = two_squares(true);
    for session in [&mut s, &mut played] {
        session.execute("object.move", &json!({"dx": 10, "dy": 5})).unwrap();
    }
    let start = s.journal.len();
    s.begin_interaction("Rotate").unwrap();
    s.preview("object.rotate", &json!({"angle": 30})).unwrap();
    s.execute("object.transformAgain", &json!({})).unwrap();
    s.commit_interaction().unwrap();
    let action = s.journal_for_action(start);
    assert_eq!(action.len(), 1);
    assert_eq!(action[0].0, "command.batch");
    assert_eq!(action[0].1["inside"], true);
    played.execute(&action[0].0, &action[0].1).unwrap();
    assert!(played.doc().unwrap().doc.layers == s.doc().unwrap().doc.layers);
    assert_eq!(played.doc().unwrap().selection, s.doc().unwrap().selection);
    assert_eq!(played.doc().unwrap().last_transform, s.doc().unwrap().last_transform);
    assert_eq!(played.doc().unwrap().last_perspective, s.doc().unwrap().last_perspective);
    assert_eq!(played.paint, s.paint);
}

/// A plain batch preserves the earlier repeat during its steps and after it ends.
#[test]
fn a_plain_batch_preserves_the_previous_transform_again() {
    for command in ["object.transform", "object.transformEach", "path.moveAnchors"] {
        let (mut s, _, _) = two_squares(true);
        let start = s.journal.len();
        s.execute("object.move", &json!({"dx": 10, "dy": 5})).unwrap();
        let before = s.doc().unwrap().last_transform.clone();
        let params = match command {
            "object.transform" => json!({"matrix": [1, 0, 0, 1, 30, 15]}),
            "object.transformEach" => json!({"moveH": 30, "moveV": 15}),
            _ => json!({"dx": 30, "dy": 15}),
        };
        s.execute(
            "command.batch",
            &json!({"commands": [
                {"command": command, "params": params},
                {"command": "object.transformAgain"}
            ]}),
        )
        .unwrap();
        assert_eq!(s.doc().unwrap().last_transform, before);
        assert_replays_with_repeats(&s, start, command);
        s.execute("object.transformAgain", &json!({})).unwrap();
        assert_replays_with_repeats(&s, start, command);
    }
}

/// Transform Again inside a single-command or batch preview reads the earlier repeat live and on replay.
#[test]
fn transform_again_inside_a_panel_preview_repeats_the_committed_move_on_replay() {
    for batch in [false, true] {
        let (mut s, _, _) = two_squares(true);
        let start = s.journal.len();
        s.execute("object.move", &json!({"dx": 10, "dy": 5})).unwrap();
        let before = s.doc().unwrap().last_transform.clone();
        s.begin_interaction("Transform").unwrap();
        let transform = json!({"matrix": [1, 0, 0, 1, 30, 15]});
        if batch {
            s.preview("command.batch", &json!({"commands": [{"command": "object.transform", "params": transform}]})).unwrap();
        } else {
            s.preview("object.transform", &transform).unwrap();
        }
        s.execute("object.transformAgain", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().last_transform, before);
        s.commit_interaction().unwrap();
        if batch {
            assert_eq!(s.doc().unwrap().last_transform, before);
        } else {
            assert_ne!(s.doc().unwrap().last_transform, before);
        }
        assert_replays_with_repeats(&s, start, &format!("batch preview {batch}"));
        s.execute("object.transformAgain", &json!({})).unwrap();
        assert_replays_with_repeats(&s, start, &format!("after batch preview {batch}"));
    }
}

/// An identity transform preview with an inside edit installs the identity repeat when the interaction changed.
#[test]
fn an_identity_transform_preview_with_inside_commands_replays_the_same() {
    for edit_inside in [false, true] {
        let (mut s, _, other) = two_squares(true);
        let start = s.journal.len();
        s.execute("object.move", &json!({"dx": 10, "dy": 5})).unwrap();
        let before = s.doc().unwrap().last_transform.clone();
        s.begin_interaction("Transform").unwrap();
        s.preview("object.transform", &json!({"matrix": [1, 0, 0, 1, 0, 0]})).unwrap();
        s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        if edit_inside {
            s.execute("appearance.setItem", &json!({"index": 1, "weight": 3})).unwrap();
        }
        s.commit_interaction().unwrap();
        if edit_inside {
            assert_ne!(s.doc().unwrap().last_transform, before);
            let Some(LastTransform::Matrix(matrix, _)) = &s.doc().unwrap().last_transform else { panic!("the preview records a matrix") };
            assert_eq!(*matrix, craft_geom::Affine::IDENTITY);
        } else {
            assert_eq!(s.doc().unwrap().last_transform, before);
        }
        assert_replays_with_repeats(&s, start, "identity preview");
        s.execute("object.transformAgain", &json!({})).unwrap();
        assert_replays_with_repeats(&s, start, "after identity preview");
    }
}

/// Identity perspective previews install their repeat even without a document change, live and on replay.
#[test]
fn an_identity_perspective_preview_records_its_repeat_on_replay() {
    for edit_inside in [false, true] {
        let (mut s, target, other) = two_squares(true);
        let start = s.journal.len();
        s.execute("perspective.attach", &json!({"ids": [target.0, other.0], "plane": "right"})).unwrap();
        s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
        s.execute("perspective.move", &json!({"from": [100, 100], "to": [110, 105], "snap": false})).unwrap();
        let before = s.doc().unwrap().last_perspective.clone();
        s.begin_interaction("Transform in Perspective").unwrap();
        s.preview("perspective.transform", &json!({"matrix": [1, 0, 0, 1, 0, 0]})).unwrap();
        let expected = s.doc().unwrap().interaction.as_ref().unwrap().perspective_again.clone();
        assert!(expected.is_some());
        assert_ne!(expected, before);
        s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        if edit_inside {
            s.execute("appearance.setItem", &json!({"index": 1, "weight": 3})).unwrap();
        }
        s.commit_interaction().unwrap();
        assert_eq!(s.doc().unwrap().last_perspective, expected);
        assert_replays_with_repeats(&s, start, "perspective identity preview");
        s.execute("object.transformAgain", &json!({})).unwrap();
        assert_replays_with_repeats(&s, start, "after perspective identity preview");
    }
}

/// A perspective batch preview applies the interaction's perspective repeat with or without inside steps.
#[test]
fn a_perspective_move_batch_preview_preserves_the_repeat_on_replay() {
    for inside in [false, true] {
        let (mut s, target, other) = two_squares(true);
        let start = s.journal.len();
        s.execute("perspective.attach", &json!({"ids": [target.0, other.0], "plane": "right"})).unwrap();
        s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
        s.begin_interaction("Transform in Perspective").unwrap();
        s.preview(
            "command.batch",
            &json!({"commands": [{"command": "perspective.move", "params": {
                "from": [100, 100], "to": [110, 105], "snap": false
            }}]}),
        )
        .unwrap();
        if inside {
            s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        }
        s.commit_interaction().unwrap();
        assert!(s.doc().unwrap().last_perspective.is_some());
        assert_replays_with_repeats(&s, start, "perspective batch preview");
        s.execute("object.transformAgain", &json!({})).unwrap();
        assert_replays_with_repeats(&s, start, "after perspective batch preview");
    }
}

/// A perspective move inside a panel interaction without a preview commits the same Transform Again live and on replay.
#[test]
fn a_perspective_move_without_a_preview_preserves_the_repeat_on_replay() {
    let (mut s, target, other) = two_squares(true);
    let start = s.journal.len();
    s.execute("perspective.attach", &json!({"ids": [target.0, other.0], "plane": "right"})).unwrap();
    s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
    s.begin_interaction("Transform in Perspective").unwrap();
    s.execute("perspective.move", &json!({"from": [100, 100], "to": [110, 105], "snap": false})).unwrap();
    s.commit_interaction().unwrap();
    assert!(s.doc().unwrap().last_perspective.is_some());
    assert_replays_with_repeats(&s, start, "no perspective preview");
    let before = s.doc().unwrap().doc.layers.clone();
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.layers != before);
    assert_replays_with_repeats(&s, start, "after no perspective preview");
}

/// Plain batch previews preserve the earlier transform and replay the same paints and inside edits.
#[test]
fn plain_transform_batch_previews_preserve_transform_again_on_replay() {
    for params in [json!({"matrix": [1, 0, 0, 1, 0, 0]}), json!({"matrix": [1, 0, 0, 1, 30, 15]})] {
        for inside in [false, true] {
            let (mut s, _, _) = two_squares(true);
            let start = s.journal.len();
            s.execute("object.move", &json!({"dx": 10, "dy": 5})).unwrap();
            let before = s.doc().unwrap().last_transform.clone();
            s.begin_interaction("Transform").unwrap();
            s.preview("command.batch", &json!({"commands": [{"command": "object.transform", "params": params}]})).unwrap();
            if inside {
                s.execute("appearance.setItem", &json!({"index": 1, "weight": 3})).unwrap();
            }
            s.commit_interaction().unwrap();
            assert_eq!(s.doc().unwrap().last_transform, before);
            assert_eq!(s.journal.get(start + 1).unwrap().1["inside"], 1);
            assert_replays_with_repeats(&s, start, "batch preview");
            s.execute("object.transformAgain", &json!({})).unwrap();
            assert_replays_with_repeats(&s, start, "after batch preview");
        }
    }
}

/// Commands in an interaction without a preview preserve the earlier repeat live and on replay.
#[test]
fn inside_transforms_without_a_preview_preserve_the_repeat_on_replay() {
    let (mut s, _, _) = two_squares(true);
    let start = s.journal.len();
    s.execute("object.move", &json!({"dx": 10, "dy": 5})).unwrap();
    let before = s.doc().unwrap().last_transform.clone();
    s.begin_interaction("Transform").unwrap();
    s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 30, 15]})).unwrap();
    s.execute("object.transformAgain", &json!({})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(s.doc().unwrap().last_transform, before);
    assert_eq!(s.journal.get(start + 1).unwrap().1["inside"], 0);
    assert_replays_with_repeats(&s, start, "no preview");
}

/// A plain batch draws with its starting paints even after a selection step, live and on replay.
#[test]
fn a_plain_batch_selection_keeps_the_starting_paints_for_the_next_shape() {
    for preview in [false, true] {
        let (mut replayed, _, other) = two_squares(true);
        let (mut batched, _, _) = two_squares(true);
        for s in [&mut replayed, &mut batched] {
            s.prefs.new_art_basic = true;
            s.execute("paint.setFill", &json!({"ids": [other.0], "color": "#ff0000", "objectOnly": true})).unwrap();
        }
        let selection = json!({"ids": [other.0]});
        let rectangle = json!({"x": 200, "y": 200, "width": 30, "height": 30});
        let before = batched.paint.fill.clone();
        let red = batched.doc().unwrap().doc.node(other).unwrap().appearance.fill_paint();
        assert_ne!(before, red);
        let start = batched.journal.len();
        let steps = json!({"commands": [{"command": "select.set", "params": selection}, {"command": "shape.rectangle", "params": rectangle}]});
        if preview {
            batched.begin_interaction("Batch").unwrap();
            batched.preview("command.batch", &steps).unwrap();
            batched.execute("appearance.setItem", &json!({"index": 1, "weight": 3})).unwrap();
            batched.commit_interaction().unwrap();
        } else {
            batched.execute("command.batch", &steps).unwrap();
        }
        replay_from(&batched, start, &mut replayed);
        for s in [&batched, &replayed] {
            let st = s.doc().unwrap();
            let drawn = st.selection.objects[0];
            assert_eq!(st.doc.node(drawn).unwrap().appearance.fill_paint(), before);
        }
        assert_eq!(batched.paint, replayed.paint);
    }
}

/// The commit of a panel's preview with an edit made inside it is one undo step, and its journal
/// entries replay as one too: Undo after it takes back the same edits live and on replay, also for
/// a preview that is itself a batch.
#[test]
fn undo_after_a_panel_preview_with_an_inside_edit_replays_the_same() {
    for batch in [false, true] {
        let at = format!("batch preview {batch}");
        let (mut s, _, other) = two_squares(true);
        let start = s.journal.len();
        s.begin_interaction("Rotate").unwrap();
        let rotate = json!({"angle": 30});
        if batch {
            s.preview("command.batch", &json!({"commands": [{"command": "object.rotate", "params": rotate}]})).unwrap();
        } else {
            s.preview("object.rotate", &rotate).unwrap();
        }
        s.execute("appearance.setItem", &json!({"ids": [other.0], "index": 1, "weight": 3})).unwrap();
        s.commit_interaction().unwrap();
        assert_replays_the_same(&s, start, &at);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_replays_the_same(&s, start, &format!("{at}, undo"));
    }
}

/// An appearance preview supplies the same inherited paints to an inside rectangle live and on replay, including undo and redo.
#[test]
fn an_appearance_preview_with_an_inside_rectangle_replays_with_the_same_paints() {
    for batch in [false, true] {
        let (mut s, target, _) = two_squares(true);
        let (mut replayed, _, _) = two_squares(true);
        s.prefs.new_art_basic = false;
        replayed.prefs.new_art_basic = false;
        let start = s.journal.len();
        let before = s.paint.clone();
        s.begin_interaction("Appearance").unwrap();
        let appearance = json!({"index": 0, "color": "#ff0000"});
        if batch {
            s.preview("command.batch", &json!({"commands": [{"command": "appearance.setItem", "params": appearance}]})).unwrap();
        } else {
            s.preview("appearance.setItem", &appearance).unwrap();
        }
        let fill = s.doc().unwrap().doc.node(target).unwrap().appearance.fill_paint();
        assert_ne!(fill, before.fill);
        assert_eq!(s.paint.fill, fill);
        s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 30, "height": 30})).unwrap();
        let drawn = s.doc().unwrap().selection.objects[0];
        assert_eq!(s.doc().unwrap().doc.node(drawn).unwrap().appearance.fill_paint(), fill);
        s.commit_interaction().unwrap();
        assert_eq!(journaled(&s, start), ["command.batch"]);
        replay_from(&s, start, &mut replayed);
        for command in [None, Some("edit.undo"), Some("edit.redo")] {
            if let Some(command) = command {
                s.execute(command, &json!({})).unwrap();
                replayed.execute(command, &json!({})).unwrap();
            }
            let (live, again) = (s.doc().unwrap(), replayed.doc().unwrap());
            assert!(again.doc.layers == live.doc.layers, "batch preview {batch}, {command:?}");
            assert_eq!(again.selection, live.selection);
            assert_eq!(again.history.undo.len(), live.history.undo.len());
            assert_eq!(again.history.redo.len(), live.history.redo.len());
            assert_eq!(replayed.paint, s.paint);
        }
    }
}

/// The first rectangle inside an interaction without a preview uses the same defaults-only fill live and on replay.
#[test]
fn a_rectangle_without_a_preview_replays_with_the_defaults_only_fill() {
    let (mut s, target, _) = two_squares(true);
    let (mut replayed, _, _) = two_squares(true);
    s.prefs.new_art_basic = false;
    replayed.prefs.new_art_basic = false;
    let start = s.journal.len();
    s.execute("paint.setFill", &json!({"color": "#ff0000", "defaultsOnly": true})).unwrap();
    let fill = s.paint.fill.clone();
    assert_ne!(fill, s.doc().unwrap().doc.node(target).unwrap().appearance.fill_paint());
    s.begin_interaction("Rectangle").unwrap();
    s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 30, "height": 30})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(s.journal.last().unwrap().1["inside"], 0);
    replay_from(&s, start, &mut replayed);
    for session in [&s, &replayed] {
        let st = session.doc().unwrap();
        assert_eq!(st.doc.node(st.selection.objects[0]).unwrap().appearance.fill_paint(), fill);
    }
    assert!(s.doc().unwrap().doc.layers == replayed.doc().unwrap().doc.layers);
    assert_eq!(replayed.paint, s.paint);
}

/// A defaults-only fill after a failed preview supplies the same paints and new rectangle live and on replay.
#[test]
fn a_defaults_only_fill_after_a_failed_preview_replays_with_the_same_paints() {
    let (mut s, _) = session(true);
    let (mut replayed, _) = session(true);
    s.prefs.new_art_basic = false;
    replayed.prefs.new_art_basic = false;
    let start = s.journal.len();
    let rectangle = json!({"x": 200, "y": 200, "width": 30, "height": 30});
    s.begin_interaction("Rectangle").unwrap();
    s.preview("shape.rectangle", &rectangle).unwrap();
    assert!(s.preview("shape.rectangle", &json!({"x": "left"})).is_err());
    s.execute("paint.setFill", &json!({"color": "#ff0000", "defaultsOnly": true})).unwrap();
    let paint = s.paint.clone();
    s.commit_interaction().unwrap();
    replay_from(&s, start, &mut replayed);
    assert_eq!(s.paint, paint);
    assert_eq!(replayed.paint, s.paint);
    for session in [&mut s, &mut replayed] {
        session.execute("shape.rectangle", &rectangle).unwrap();
        assert!(red(session, session.doc().unwrap().selection.objects[0]));
    }
    assert!(s.doc().unwrap().doc.layers == replayed.doc().unwrap().doc.layers);
    assert_eq!(replayed.paint, s.paint);
}

/// A command after a defaults-only paint inside a preview refreshes new-art paints independently live and on replay.
#[test]
fn a_command_after_an_inside_defaults_only_paint_refreshes_paints_on_replay() {
    let (mut s, target, _) = two_squares(true);
    let (mut replayed, _, _) = two_squares(true);
    s.prefs.new_art_basic = false;
    replayed.prefs.new_art_basic = false;
    let start = s.journal.len();
    s.begin_interaction("Rotate").unwrap();
    s.preview("object.rotate", &json!({"angle": 30})).unwrap();
    let fill = s.doc().unwrap().doc.node(target).unwrap().appearance.fill_paint();
    s.execute("paint.setFill", &json!({"color": "#ff0000", "defaultsOnly": true})).unwrap();
    assert_ne!(s.paint.fill, fill);
    s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 0, 0]})).unwrap();
    assert_eq!(s.paint.fill, fill);
    s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 30, "height": 30})).unwrap();
    s.commit_interaction().unwrap();
    replay_from(&s, start, &mut replayed);
    let drawn = |session: &Session| {
        let st = session.doc().unwrap();
        st.doc.node(st.selection.objects[0]).unwrap().appearance.fill_paint()
    };
    assert_eq!(drawn(&s), fill);
    assert_eq!(drawn(&replayed), fill);
    assert!(s.doc().unwrap().doc.layers == replayed.doc().unwrap().doc.layers);
    assert_eq!(replayed.paint, s.paint);
}

/// With New Art Has Basic Appearance on, a selection command run inside a panel's preview leaves
/// the new-art paints as its journal entry leaves them on replay: a rectangle drawn after the
/// commit takes the same paints live and on replay, also after a batch preview.
#[test]
fn new_art_after_a_selection_inside_a_panel_preview_replays_with_the_same_paints() {
    for batch in [false, true] {
        let at = format!("batch preview {batch}");
        let (mut s, target, other) = two_squares(true);
        s.prefs.new_art_basic = true;
        let red_params = json!({"ids": [other.0], "color": "#ff0000", "objectOnly": true});
        let before = s.paint.clone();
        s.execute("paint.setFill", &red_params).unwrap();
        assert_eq!(s.paint, before, "{at}: objectOnly keeps the defaults");
        let red = s.doc().unwrap().doc.node(other).unwrap().appearance.fill_paint();
        assert_ne!(red, before.fill, "{at}: the other square has a different fill");
        s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
        let start = s.journal.len();
        s.begin_interaction("Rotate").unwrap();
        let command = if batch { "command.batch" } else { "object.rotate" };
        let params = if batch { json!({"commands": [{"command": "object.rotate", "params": {"angle": 30}}]}) } else { json!({"angle": 30}) };
        s.preview(command, &params).unwrap();
        s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        assert_eq!(s.paint.fill, red, "{at}: selection loads the red fill");
        s.commit_interaction().unwrap();
        assert_eq!(s.paint.fill, red, "{at}: commit keeps the selected fill");
        s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 30, "height": 30})).unwrap();
        let (mut replayed, _, _) = two_squares(true);
        replayed.prefs.new_art_basic = true;
        replayed.execute("paint.setFill", &red_params).unwrap();
        replayed.execute("select.set", &json!({"ids": [target.0]})).unwrap();
        replay_from(&s, start, &mut replayed);
        let drawn =
            |s: &Session| s.doc().unwrap().selection.objects.first().and_then(|&id| s.doc().unwrap().doc.node(id)).map(|n| n.appearance.clone());
        assert!(drawn(&s).is_some(), "{at}: the rectangle is selected");
        assert!(drawn(&replayed) == drawn(&s), "{at}: journal {:?}", journaled(&s, start));
        assert_eq!(replayed.paint, s.paint, "{at}");
    }
}

/// With New Art Has Basic Appearance off, selecting an object and then nothing inside a panel's
/// preview leaves new art with the object's appearance, live and on replay.
#[test]
fn new_art_after_selecting_and_deselecting_inside_a_panel_preview_inherits_the_same_appearance() {
    for batch in [false, true] {
        let (mut s, target, other) = two_squares(true);
        let (mut replayed, _, _) = two_squares(true);
        let red = json!({"ids": [other.0], "color": "#ff0000", "objectOnly": true});
        for session in [&mut s, &mut replayed] {
            session.prefs.new_art_basic = false;
            session.execute("paint.setFill", &red).unwrap();
            session.execute("select.set", &json!({"ids": [target.0]})).unwrap();
        }
        let start = s.journal.len();
        s.begin_interaction("Rotate").unwrap();
        if batch {
            s.preview("command.batch", &json!({"commands": [{"command": "object.rotate", "params": {"angle": 30}}]})).unwrap();
        } else {
            s.preview("object.rotate", &json!({"angle": 30})).unwrap();
        }
        let appearance = s.doc().unwrap().doc.node(other).unwrap().appearance.clone();
        s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        s.execute("select.none", &json!({})).unwrap();
        s.commit_interaction().unwrap();
        s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 30, "height": 30})).unwrap();
        replay_from(&s, start, &mut replayed);
        let drawn = |s: &Session| {
            let st = s.doc().unwrap();
            st.doc.node(st.selection.objects[0]).unwrap().appearance.clone()
        };
        assert!(drawn(&s) == appearance, "batch preview {batch}: new art inherits the red square's appearance");
        assert!(drawn(&replayed) == drawn(&s), "batch preview {batch}: journal {:?}", journaled(&s, start));
    }
}

/// A panel's interaction that ends with no preview to keep still journals the commands that ran
/// inside it, as their selection and edits stay, and keeps their edits as one undo step, as a
/// batch of them is: Undo takes back the same edits live and on replay.
#[test]
fn commands_in_a_panel_interaction_without_a_preview_are_journaled() {
    let (mut s, _, other) = two_squares(true);
    let start = s.journal.len();
    let steps = s.doc().unwrap().history.undo.len();
    s.begin_interaction("Rotate").unwrap();
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    s.execute("appearance.setItem", &json!({"ids": [other.0], "index": 1, "weight": 3})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "the edit is an undo step");
    s.execute("object.move", &json!({"dx": 50, "dy": 0})).unwrap();
    assert_eq!(journaled(&s, start), ["command.batch", "object.move"]);
    assert_replays_the_same(&s, start, "no preview");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_replays_the_same(&s, start, "no preview, undo");
}

/// A color-mode command committed without a panel preview converts new-art paints, as replay does, and records them for Undo and Redo.
#[test]
fn a_color_mode_inside_a_panel_interaction_without_a_preview_converts_new_art_paints() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let rgb_fill = s.paint.fill.clone();
    assert!(s.doc().unwrap().selection.objects.is_empty(), "the color-mode command starts with nothing selected");
    assert!(matches!(rgb_fill.color(), Some(vectorcraft_color::Color::Rgb { .. })), "the initial new-art fill must be RGB");
    s.begin_interaction("Document Color Mode").unwrap();
    s.execute("file.documentColorMode", &json!({"mode": "cmyk", "convert": true})).unwrap();
    assert!(matches!(s.paint.fill.color(), Some(vectorcraft_color::Color::Cmyk { .. })), "the inside command converts the new-art fill immediately");
    s.commit_interaction().unwrap();

    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    assert_eq!(s.paint.fill, replayed.paint.fill, "live and replayed new-art fills differ after the inside-only commit");
    assert!(matches!(s.paint.fill.color(), Some(vectorcraft_color::Color::Cmyk { .. })), "the committed new-art fill must be CMYK");
    let cmyk_fill = s.paint.fill.clone();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.paint.fill, rgb_fill, "one live Undo must restore the original RGB new-art fill");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.paint.fill, cmyk_fill, "one live Redo must restore the committed CMYK new-art fill");
}

/// A paint command after an inside color-mode command keeps its requested RGB model live and on replay.
#[test]
fn a_paint_after_a_color_mode_inside_a_panel_interaction_without_a_preview_keeps_its_model() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let original_fill = s.paint.fill.clone();
    s.begin_interaction("Document Color Mode").unwrap();
    s.execute("file.documentColorMode", &json!({"mode": "cmyk", "convert": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#3366cc", "keepModel": true})).unwrap();
    let rgb_fill = s.paint.fill.clone();
    assert!(matches!(rgb_fill.color(), Some(vectorcraft_color::Color::Rgb { .. })), "keepModel stores an RGB new-art fill");
    s.commit_interaction().unwrap();

    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    assert_eq!(s.paint.fill, rgb_fill, "commit keeps the later RGB fill");
    assert_eq!(s.paint.fill, replayed.paint.fill, "live and replayed new-art fills preserve command order");
    assert!(matches!(replayed.paint.fill.color(), Some(vectorcraft_color::Color::Rgb { .. })), "the replayed new-art fill stays RGB");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.paint.fill, original_fill, "one live Undo must restore the original RGB red new-art fill");
    replayed.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(replayed.paint.fill, s.paint.fill, "live and replayed new-art fills differ after Undo");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.paint.fill, rgb_fill, "one live Redo must restore the committed RGB new-art fill");
    replayed.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(replayed.paint.fill, s.paint.fill, "live and replayed new-art fills differ after Redo");
}

/// An inside conversion keeps the starting empty paints for Undo when a later command sets a fill.
#[test]
fn a_paint_after_an_unchanged_color_mode_conversion_inside_a_panel_preview_undoes_the_same_on_replay() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let original_paints = s.paint.clone();
    assert!(original_paints.fill.is_none() && original_paints.stroke.is_none(), "the starting fill and stroke must both be none");
    s.begin_interaction("Deselect").unwrap();
    s.preview("select.none", &json!({})).unwrap();
    s.execute("file.documentColorMode", &json!({"mode": "cmyk", "convert": true})).unwrap();
    assert_eq!(s.paint, original_paints, "the inside conversion must leave the empty default paints unchanged");
    s.execute("paint.setFill", &json!({"color": "#3366cc"})).unwrap();
    s.commit_interaction().unwrap();
    assert!(!s.paint.fill.is_none(), "commit must keep the later default fill");

    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    assert_eq!(replayed.paint.fill, s.paint.fill, "live and replayed default fills differ after commit");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.paint.fill, original_paints.fill, "one live Undo must restore the starting none fill");
    replayed.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(replayed.paint.fill, s.paint.fill, "live and replayed default fills differ after one Undo");
}

/// A color mode conversion run inside a batch preview that set the new-art fill converts the fill the
/// preview set, live and on replay.
#[test]
fn a_color_mode_inside_a_batch_preview_converts_the_previews_fill() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400, "colorMode": "cmyk"})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000", "keepModel": true})).unwrap();
    s.begin_interaction("Batch").unwrap();
    let batch = json!({"commands": [
        {"command": "file.documentColorMode", "params": {"mode": "rgb", "convert": true}},
        {"command": "paint.setFill", "params": {"color": "#0000ff", "keepModel": true}},
    ]});
    s.preview("command.batch", &batch).unwrap();
    s.execute("file.documentColorMode", &json!({"mode": "cmyk", "convert": true})).unwrap();
    s.commit_interaction().unwrap();

    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    assert_eq!(s.paint.fill, replayed.paint.fill, "live and replayed new-art fills differ after commit");
    assert!(
        matches!(s.paint.fill.color(), Some(vectorcraft_color::Color::Cmyk { c, .. }) if c > 0.0),
        "the committed fill must be the preview's blue converted to CMYK with nonzero cyan, rather than the starting red"
    );
    assert_eq!(s.paint.stroke, replayed.paint.stroke, "live and replayed new-art strokes differ after commit");
}

/// An undo group begun from outside a panel's live preview takes in the preview's commit and the
/// edits after it, live and on replay: its entry keeps its place in the journal.
#[test]
fn an_undo_group_begun_during_a_panel_preview_replays_the_same() {
    let (mut s, _, other) = two_squares(true);
    let start = s.journal.len();
    s.begin_interaction("Rotate").unwrap();
    s.preview("object.rotate", &json!({"angle": 30})).unwrap();
    s.execute("edit.undoGroup.begin", &json!({"label": "Both"})).unwrap();
    s.commit_interaction().unwrap();
    s.execute("appearance.setItem", &json!({"ids": [other.0], "index": 1, "weight": 3})).unwrap();
    s.execute("edit.undoGroup.end", &json!({})).unwrap();
    assert_eq!(journaled(&s, start), ["edit.undoGroup.begin", "object.rotate", "appearance.setItem", "edit.undoGroup.end"]);
    assert_replays_the_same(&s, start, "group");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_replays_the_same(&s, start, "group, undo");
}

/// A batch preview that gives its steps the active artboard, committed with a selection made
/// inside it, replays its steps on that artboard.
#[test]
fn a_batch_preview_with_a_selection_inside_replays_on_its_artboard() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 610, "height": 30})).unwrap();
    let drawn: Vec<u64> = s.doc().unwrap().selection.objects.iter().map(|id| id.0).collect();
    let boards = |s: &Session| s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect::<Vec<_>>();
    let was = boards(&s);
    s.begin_interaction("Fit").unwrap();
    let fit = json!({"commands": [{"command": "artboard.fitToSelection", "params": {}}], "artboard": 1});
    s.preview("command.batch", &fit).unwrap();
    s.execute("select.set", &json!({"ids": drawn})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(boards(&s)[1], s.doc().unwrap().doc.bounds_of(&s.doc().unwrap().selection.objects, true).unwrap());
    assert_eq!((boards(&s)[0], boards(&s)[2]), (was[0], was[2]), "the batch fits the second artboard");
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    assert_eq!(boards(&replayed), boards(&s), "journal {:?}", journaled(&s, 0));
}

/// An edit run from outside a panel's live preview, on another object or on the previewed one, is
/// journaled after the preview when the commit keeps it, so a replay makes it too, however the
/// preview ends.
#[test]
fn an_edit_during_a_panel_preview_replays_however_the_preview_ends() {
    for end in [PanelEnd::Commit, PanelEnd::Cancel, PanelEnd::PreviewAgain] {
        let at = format!("{end:?}");
        let (s, start) = panel_rotate_with(end, |s, _, other| {
            s.execute("appearance.setItem", &json!({"ids": [other.0], "index": 1, "weight": 3})).unwrap();
        });
        assert_replays_the_same(&s, start, &at);
    }
    for end in [PanelEnd::Commit, PanelEnd::Cancel] {
        let at = format!("{end:?}, clear");
        let (s, start) = panel_rotate_with(end, |s, target, _| {
            s.execute("edit.clear", &json!({"ids": [target.0]})).unwrap();
        });
        assert_replays_the_same(&s, start, &at);
    }
}

/// A copy of the previewed object and a new-art fill set from outside a panel's live preview stay
/// when the next preview or a cancel takes back what the commands did to the document, also after
/// a batch preview, whose next preview and cancel put back the paints the panel began with. The
/// journal keeps them, so a replay pastes the same copy and draws new art in the same fill, however
/// the preview ends.
#[test]
fn the_clipboard_and_paints_set_during_a_panel_preview_replay_however_the_preview_ends() {
    let rotate: fn(i32) -> (&'static str, serde_json::Value) = |angle| ("object.rotate", json!({"angle": angle}));
    let batch: fn(i32) -> (&'static str, serde_json::Value) =
        |angle| ("command.batch", json!({"commands": [{"command": "object.rotate", "params": {"angle": angle}}]}));
    for (kind, preview) in [("rotate", rotate), ("batch", batch)] {
        for basic in [true, false] {
            for (end, cancel_after_preview) in
                [(PanelEnd::Commit, false), (PanelEnd::Cancel, false), (PanelEnd::PreviewAgain, false), (PanelEnd::PreviewAgain, true)]
            {
                let at = format!("{kind}, basic {basic}, {end:?}, cancel after preview {cancel_after_preview}");
                let start_session = || {
                    let (mut s, _, _) = two_squares(true);
                    s.prefs.new_art_basic = basic;
                    s
                };
                let mut s = start_session();
                let start = s.journal.len();
                s.begin_interaction("Rotate").unwrap();
                let (id, params) = preview(30);
                s.preview(id, &params).unwrap();
                s.execute("edit.copy", &json!({})).unwrap();
                s.execute("paint.setFill", &json!({"color": "#ff0000", "defaultsOnly": true})).unwrap();
                match end {
                    PanelEnd::Commit => s.commit_interaction().unwrap(),
                    PanelEnd::Cancel => s.cancel_interaction().unwrap(),
                    PanelEnd::PreviewAgain => {
                        let (id, params) = preview(45);
                        s.preview(id, &params).unwrap();
                        if cancel_after_preview {
                            s.cancel_interaction().unwrap();
                        } else {
                            s.commit_interaction().unwrap();
                        }
                    }
                }
                let red = matches!(&s.paint.fill, vectorcraft_color::Paint::Solid { color, .. } if color.to_rgba8(1.0) == [255, 0, 0, 255]);
                assert!(red || !basic, "{at}: the fill set during the preview stays: {:?}", s.paint.fill);
                s.execute("edit.paste", &json!({})).unwrap();
                s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 30, "height": 30})).unwrap();
                let mut replayed = start_session();
                for (id, p) in s.journal.iter().skip(start) {
                    replayed.replay(id, p).unwrap_or_else(|e| panic!("{at}: {id} fails on replay: {e}; journal {:?}", journaled(&s, start)));
                }
                let (live, again) = (s.doc().unwrap(), replayed.doc().unwrap());
                assert!(again.doc.layers == live.doc.layers, "{at}: the replay leaves other art; journal {:?}", journaled(&s, start));
                assert_eq!(again.selection, live.selection, "{at}");
                assert_eq!(replayed.paint, s.paint, "{at}");
            }
        }
    }
}

/// Replacing a panel preview restores its insertion layer and row targets before drawing new art.
#[test]
fn replacing_a_panel_preview_restores_the_insertion_layer_on_replay() {
    let setup = || {
        let (mut s, target, _) = two_squares(true);
        let first = s.doc().unwrap().active_layer.unwrap();
        let second = NodeId(s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap());
        s.execute("layer.setCurrent", &json!({"id": first.0})).unwrap();
        s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
        (s, first, second)
    };
    for cancel in [false, true] {
        let (mut s, first, second) = setup();
        let (mut replayed, _, _) = setup();
        let start = s.journal.len();
        let rows = s.doc().unwrap().layer_rows.clone();
        let variables = s.doc().unwrap().variables_highlight.clone();
        s.begin_interaction("Rectangle").unwrap();
        s.preview("object.rotate", &json!({"angle": 30})).unwrap();
        s.execute("layer.target", &json!({"id": second.0})).unwrap();
        assert_eq!(s.doc().unwrap().active_layer, Some(second));
        if cancel {
            s.cancel_interaction().unwrap();
        } else {
            s.preview("shape.rectangle", &json!({"x": 200, "y": 200, "width": 30, "height": 30})).unwrap();
            let st = s.doc().unwrap();
            assert_eq!(st.doc.parent_of(st.selection.objects[0]), Some(first));
            s.commit_interaction().unwrap();
        }
        assert_eq!(s.doc().unwrap().active_layer, Some(first));
        assert_eq!(s.doc().unwrap().layer_rows, rows);
        assert_eq!(s.doc().unwrap().variables_highlight, variables);
        replay_from(&s, start, &mut replayed);
        assert_eq!(replayed.docs.len(), s.docs.len());
        for (live, again) in s.docs.iter().zip(&replayed.docs) {
            assert!(again.doc.layers == live.doc.layers);
            assert_eq!(again.selection, live.selection);
            assert_eq!(again.active_layer, live.active_layer);
            assert_eq!(again.layer_rows, live.layer_rows);
            assert_eq!(again.variables_highlight, live.variables_highlight);
        }
    }
}

/// A defaults-only preview keeps an inside fill even when its temporary selection is taken back.
#[test]
fn a_discarded_preview_keeps_defaults_from_an_inside_selection() {
    for batch in [false, true] {
        for replace in [false, true] {
            let (mut s, _, other) = two_squares(true);
            let (mut replayed, _, _) = two_squares(true);
            s.prefs.new_art_basic = false;
            replayed.prefs.new_art_basic = false;
            let start = s.journal.len();
            let fill = json!({"color": "#00ff00", "defaultsOnly": true});
            let (id, params) =
                if batch { ("command.batch", json!({"commands": [{"command": "paint.setFill", "params": fill}]})) } else { ("paint.setFill", fill) };
            s.begin_interaction("Fill").unwrap();
            s.preview(id, &params).unwrap();
            s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
            s.execute("paint.setFill", &json!({"color": "#ff0000", "defaultsOnly": true})).unwrap();
            let kept = s.paint.fill.clone();
            if replace {
                s.preview("object.rotate", &json!({"angle": 45})).unwrap();
            }
            s.cancel_interaction().unwrap();
            assert_eq!(s.paint.fill, kept, "batch {batch}, replace {replace}");
            replay_from(&s, start, &mut replayed);
            assert_eq!(replayed.paint, s.paint, "batch {batch}, replace {replace}");
            assert_eq!(replayed.appearance_item(), s.appearance_item());
            assert_eq!(replayed.execute("clipboard.exportSvg", &json!({})).unwrap(), s.execute("clipboard.exportSvg", &json!({})).unwrap());
            assert_eq!(replayed.doc().unwrap().selection, s.doc().unwrap().selection);
            assert!(replayed.doc().unwrap().doc.layers == s.doc().unwrap().doc.layers);
        }
    }
}

/// A defaults-only preview suppresses paint inheritance on cancel even after a replacement preview.
#[test]
fn a_discarded_replacement_preview_keeps_the_interactions_paint_inheritance_rule() {
    let (mut s, _, other) = two_squares(true);
    let (mut replayed, _, _) = two_squares(true);
    s.prefs.new_art_basic = false;
    replayed.prefs.new_art_basic = false;
    let start = s.journal.len();
    s.begin_interaction("Fill").unwrap();
    s.preview("paint.setFill", &json!({"color": "#00ff00", "defaultsOnly": true})).unwrap();
    s.preview("object.rotate", &json!({"angle": 45})).unwrap();
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000", "defaultsOnly": true})).unwrap();
    let fill = s.paint.fill.clone();
    s.cancel_interaction().unwrap();
    assert_eq!(s.paint.fill, fill);
    replay_from(&s, start, &mut replayed);
    assert_eq!(replayed.paint, s.paint);
    assert_eq!(replayed.doc().unwrap().selection, s.doc().unwrap().selection);
    assert!(replayed.doc().unwrap().doc.layers == s.doc().unwrap().doc.layers);
}

/// A replacement starts with the paints inherited from an inside selection, before drawing its own art.
#[test]
fn a_replacement_preview_replays_the_fill_inherited_from_an_inside_selection() {
    let setup = || {
        let (mut s, target, other) = two_squares(true);
        s.execute("paint.setFill", &json!({"ids": [other.0], "color": "#ff0000"})).unwrap();
        s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
        s.prefs.new_art_basic = false;
        (s, other)
    };
    let (mut s, other) = setup();
    let (mut replayed, _) = setup();
    let start = s.journal.len();
    s.begin_interaction("Rectangle").unwrap();
    s.preview("object.rotate", &json!({"angle": 30})).unwrap();
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    let inherited = s.paint.fill.clone();
    s.preview("shape.rectangle", &json!({"x": 200, "y": 200, "width": 30, "height": 30})).unwrap();
    assert_eq!(s.paint.fill, inherited);
    assert!(red(&s, s.doc().unwrap().selection.objects[0]));
    s.commit_interaction().unwrap();
    s.execute("shape.rectangle", &json!({"x": 250, "y": 200, "width": 30, "height": 30})).unwrap();
    replay_from(&s, start, &mut replayed);
    assert_eq!(replayed.paint, s.paint);
    assert_eq!(replayed.doc().unwrap().selection, s.doc().unwrap().selection);
    assert!(replayed.doc().unwrap().doc.layers == s.doc().unwrap().doc.layers);
}

/// Canceling an object fill preview with basic appearance keeps the new-art fill and the copied preview.
#[test]
fn a_canceled_object_fill_preview_replays_its_new_art_paints() {
    let (mut s, _, _) = two_squares(true);
    let (mut replayed, _, _) = two_squares(true);
    s.prefs.new_art_basic = true;
    replayed.prefs.new_art_basic = true;
    let start = s.journal.len();
    s.begin_interaction("Fill").unwrap();
    s.preview("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let fill = s.paint.fill.clone();
    s.execute("edit.copy", &json!({})).unwrap();
    s.cancel_interaction().unwrap();
    assert_eq!(s.paint.fill, fill);
    s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 30, "height": 30})).unwrap();
    assert!(red(&s, s.doc().unwrap().selection.objects[0]));
    replay_from(&s, start, &mut replayed);
    assert_eq!(replayed.paint, s.paint);
    assert_eq!(replayed.doc().unwrap().selection, s.doc().unwrap().selection);
    assert!(replayed.doc().unwrap().doc.layers == s.doc().unwrap().doc.layers);
    assert_eq!(replayed.execute("clipboard.exportSvg", &json!({})).unwrap(), s.execute("clipboard.exportSvg", &json!({})).unwrap());
}

/// A failed replacement restores the new-art paints while keeping the copied fill preview on replay.
#[test]
fn a_failed_replacement_of_an_object_fill_preview_replays_its_new_art_paints() {
    for commit in [true, false] {
        let (mut s, _, _) = two_squares(true);
        s.prefs.new_art_basic = true;
        let paint = s.paint.clone();
        s.begin_interaction("Fill").unwrap();
        s.preview("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        assert_ne!(s.paint.fill, paint.fill);
        s.execute("edit.copy", &json!({})).unwrap();
        let clipboard = s.execute("clipboard.exportSvg", &json!({})).unwrap();
        assert!(s.preview("object.rotate", &json!({"angle": "invalid"})).is_err());
        assert!(s.in_interaction());
        if commit {
            s.commit_interaction().unwrap();
        } else {
            s.cancel_interaction().unwrap();
        }
        assert_eq!(s.paint, paint, "commit {commit}");
        s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 30, "height": 30})).unwrap();
        let st = s.doc().unwrap();
        assert_eq!(st.doc.node(st.selection.objects[0]).unwrap().appearance.fill_paint(), paint.fill, "commit {commit}");
        let mut replayed = Session::new();
        replayed.prefs.new_art_basic = true;
        replay_from(&s, 0, &mut replayed);
        assert_eq!(replayed.paint, s.paint, "commit {commit}");
        assert_eq!(replayed.active, s.active, "commit {commit}");
        assert_eq!(replayed.docs.len(), s.docs.len(), "commit {commit}");
        for (live, again) in s.docs.iter().zip(&replayed.docs) {
            assert_eq!(again.selection, live.selection, "commit {commit}");
            assert_eq!(again.doc, live.doc, "commit {commit}");
        }
        assert_eq!(s.execute("clipboard.exportSvg", &json!({})).unwrap(), clipboard, "commit {commit}");
        assert_eq!(replayed.execute("clipboard.exportSvg", &json!({})).unwrap(), clipboard, "commit {commit}");
    }
}

/// Preference imports cannot become direct or batch previews, and a refused import leaves a replayable journal.
#[test]
fn preference_import_previews_are_refused_and_the_journal_replays() {
    for batch in [false, true] {
        let (mut s, _, _) = two_squares(true);
        let (mut replayed, _, _) = two_squares(true);
        let data = s.execute("prefs.export", &json!({})).unwrap()["data"].clone();
        let start = s.journal.len();
        s.begin_interaction("Rotate").unwrap();
        s.preview("object.rotate", &json!({"angle": 30})).unwrap();
        let params = json!({"data": data});
        let error = if batch {
            s.preview("command.batch", &json!({"commands": [{"command": "prefs.import", "params": params}]}))
        } else {
            let shown = s.doc().unwrap().doc.clone();
            let journal = s.journal.since(start).to_vec();
            let result = s.preview("prefs.import", &params);
            assert!(std::sync::Arc::ptr_eq(&shown, &s.doc().unwrap().doc));
            assert_eq!(s.journal.since(start), journal.as_slice());
            result
        }
        .unwrap_err()
        .to_string();
        assert!(error.contains(if batch { "`prefs.import` runs on its own" } else { "`prefs.import` is not accepted in a preview" }), "{error}");
        s.execute("edit.copy", &json!({})).unwrap();
        s.cancel_interaction().unwrap();
        replay_from(&s, start, &mut replayed);
        assert_eq!(replayed.paint, s.paint);
        assert_eq!(replayed.doc().unwrap().selection, s.doc().unwrap().selection);
        assert!(replayed.doc().unwrap().doc.layers == s.doc().unwrap().doc.layers);
        assert_eq!(replayed.execute("clipboard.exportSvg", &json!({})).unwrap(), s.execute("clipboard.exportSvg", &json!({})).unwrap());
    }
}

/// A batch preview flattens into a discard entry, while a batch step cannot itself be a batch.
#[test]
fn a_discarded_batch_preview_flattens_and_refuses_nested_batches() {
    for nested in [false, true] {
        let (mut s, _, _) = two_squares(true);
        let (mut replayed, _, _) = two_squares(true);
        let start = s.journal.len();
        s.begin_interaction("Rotate").unwrap();
        let rotate = json!({"command": "object.rotate", "params": {"angle": 30}});
        let commands = if nested { json!([{"command": "command.batch", "params": {"commands": [rotate]}}]) } else { json!([rotate]) };
        let result = s.preview("command.batch", &json!({"commands": commands}));
        if nested {
            assert!(result.unwrap_err().to_string().contains("batches cannot nest"));
        } else {
            result.unwrap();
        }
        s.execute("edit.copy", &json!({})).unwrap();
        s.cancel_interaction().unwrap();
        let batches: Vec<_> = s.journal.since(start).iter().filter(|(id, _)| id == "command.batch").collect();
        assert!(!batches.is_empty(), "nested {nested}: the cancel journals a discard batch");
        for (_, p) in batches {
            let steps = p["commands"].as_array().unwrap();
            assert!(steps.iter().all(|step| step["command"] != "command.batch"), "a journaled batch holds a batch: {p}");
        }
        replay_from(&s, start, &mut replayed);
        assert_eq!(replayed.paint, s.paint);
        assert_eq!(replayed.doc().unwrap().selection, s.doc().unwrap().selection);
        assert!(replayed.doc().unwrap().doc.layers == s.doc().unwrap().doc.layers);
        assert_eq!(replayed.execute("clipboard.exportSvg", &json!({})).unwrap(), s.execute("clipboard.exportSvg", &json!({})).unwrap());
    }
}

/// A discarded preview restores its active row only while an inside command has not replaced it.
#[test]
fn a_discarded_preview_restores_its_active_appearance_row() {
    for batch in [false, true] {
        for inside_row in [None, Some(0), Some(1)] {
            let (mut s, _, _) = two_squares(true);
            let (mut replayed, _, _) = two_squares(true);
            let start = s.journal.len();
            s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
            s.begin_interaction("Appearance").unwrap();
            let params = json!({"index": 0});
            if batch {
                s.preview("command.batch", &json!({"commands": [{"command": "appearance.setActiveItem", "params": params}]})).unwrap();
            } else {
                s.preview("appearance.setActiveItem", &params).unwrap();
            }
            s.execute("edit.copy", &json!({})).unwrap();
            if let Some(index) = inside_row {
                s.execute("appearance.setActiveItem", &json!({"index": index})).unwrap();
            }
            s.cancel_interaction().unwrap();
            replay_from(&s, start, &mut replayed);
            assert_eq!(replayed.appearance_item(), s.appearance_item());
            assert_eq!(replayed.paint, s.paint);
            assert_eq!(replayed.doc().unwrap().selection, s.doc().unwrap().selection);
            assert_eq!(replayed.execute("clipboard.exportSvg", &json!({})).unwrap(), s.execute("clipboard.exportSvg", &json!({})).unwrap());
            assert!(replayed.doc().unwrap().doc.layers == s.doc().unwrap().doc.layers);
        }
    }
}

/// Batch previews reject undo-group steps before any step can change the live session.
#[test]
fn a_batch_preview_refuses_undo_group_steps_and_its_journal_replays() {
    for command in ["edit.undoGroup.begin", "edit.undoGroup.end"] {
        let (mut s, _, _) = two_squares(true);
        let (mut replayed, _, _) = two_squares(true);
        let start = s.journal.len();
        let selection = s.doc().unwrap().selection.clone();
        s.begin_interaction("Rotate").unwrap();
        let error = s
            .preview(
                "command.batch",
                &json!({"commands": [
                    {"command": "select.none", "params": {}}, {"command": command, "params": {}}
                ]}),
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains("`edit.undoGroup.*` steps are not accepted in a preview"), "{error}");
        assert_eq!(s.doc().unwrap().selection, selection);
        assert!(s.explicit_undo_group.is_none());
        s.execute("edit.copy", &json!({})).unwrap();
        s.cancel_interaction().unwrap();
        replay_from(&s, start, &mut replayed);
        assert_eq!(replayed.execute("clipboard.exportSvg", &json!({})).unwrap(), s.execute("clipboard.exportSvg", &json!({})).unwrap());
        assert_eq!(replayed.paint, s.paint);
        assert_eq!(replayed.appearance_item(), s.appearance_item());
        assert_eq!(replayed.doc().unwrap().selection, s.doc().unwrap().selection);
        assert!(replayed.doc().unwrap().doc.layers == s.doc().unwrap().doc.layers);
    }
}

/// Direct undo-group previews are refused without replacing a valid preview or running the command.
#[test]
fn a_direct_preview_refuses_undo_group_commands_and_its_journal_replays() {
    for command in ["edit.undoGroup.begin", "edit.undoGroup.end"] {
        let (mut s, _, _) = two_squares(true);
        let (mut replayed, _, _) = two_squares(true);
        let start = s.journal.len();
        s.begin_interaction("Rotate").unwrap();
        s.preview("object.rotate", &json!({"angle": 30})).unwrap();
        let shown = s.doc().unwrap().doc.clone();
        let journal = s.journal.since(start).to_vec();
        let error = s.preview(command, &json!({})).unwrap_err().to_string();
        assert!(error.contains("`edit.undoGroup.*` commands are not accepted in a preview"), "{error}");
        assert!(std::sync::Arc::ptr_eq(&shown, &s.doc().unwrap().doc));
        assert_eq!(s.journal.since(start), journal.as_slice());
        assert!(s.explicit_undo_group.is_none());
        s.execute("edit.copy", &json!({})).unwrap();
        s.cancel_interaction().unwrap();
        replay_from(&s, start, &mut replayed);
        assert_eq!(replayed.execute("clipboard.exportSvg", &json!({})).unwrap(), s.execute("clipboard.exportSvg", &json!({})).unwrap());
        assert_eq!(replayed.doc().unwrap().selection, s.doc().unwrap().selection);
        assert!(replayed.doc().unwrap().doc.layers == s.doc().unwrap().doc.layers);
    }
}

/// A save inside a canceled or replaced preview keeps the same file settings and saved content on replay.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_save_inside_a_discarded_preview_keeps_its_file_and_saved_state_on_replay() {
    let dir = vectorcraft_testkit::TempDir::new("preview-save-state");
    for command in ["file.saveAs", "document.save", "file.saveCopy"] {
        for replace in [false, true] {
            let (mut s, _, _) = two_squares(true);
            let mut replayed = Session::new();
            let original = dir.join(format!("{command}-{replace}.vectorcraft"));
            let saved = dir.join(format!("{command}-{replace}.svg"));
            s.execute("document.save", &json!({"path": original, "modified": null})).unwrap();
            replay_from(&s, 0, &mut replayed);
            let start = s.journal.len();
            let undo = s.doc().unwrap().history.undo.len();
            s.begin_interaction("Rotate").unwrap();
            s.preview("object.rotate", &json!({"angle": 30})).unwrap();
            s.execute(command, &json!({"path": saved, "options": {"hiddenLayers": false}, "modified": null})).unwrap();
            if replace {
                s.preview("object.rotate", &json!({"angle": 45})).unwrap();
                s.commit_interaction().unwrap();
            } else {
                s.cancel_interaction().unwrap();
            }
            replay_from(&s, start, &mut replayed);
            let expected = if command == "file.saveCopy" { &original } else { &saved };
            let (live, again) = (s.doc().unwrap(), replayed.doc().unwrap());
            assert_eq!(live.path.as_deref(), expected.to_str());
            assert_eq!(again.path, live.path);
            assert_eq!(live.format, if command == "file.saveCopy" { "vectorcraft" } else { "svg" });
            assert_eq!(again.format, live.format);
            assert_eq!(again.save_options, live.save_options);
            assert_eq!(again.save_artboards, live.save_artboards);
            assert_eq!((again.converted, again.recovered), (live.converted, live.recovered));
            assert_eq!(vectorcraft_format::save(&again.saved_doc, false), vectorcraft_format::save(&live.saved_doc, false));
            assert_eq!(again.is_dirty(), live.is_dirty());
            assert_eq!(live.is_dirty(), replace || command != "file.saveCopy");
            assert_eq!(again.selection, live.selection);
            assert!(again.doc.layers == live.doc.layers);
            assert_eq!(live.history.undo.len(), undo + usize::from(replace));
            assert_eq!(again.history.undo.len(), live.history.undo.len());
            for session in [&mut s, &mut replayed] {
                std::fs::remove_file(expected).unwrap();
                let result = session.execute("document.save", &json!({"modified": null})).unwrap();
                assert_eq!(result["path"], json!(expected));
                assert!(expected.is_file());
                assert!(!session.doc().unwrap().is_dirty());
            }
        }
    }
}

/// The Variables panel's order, Reselect, the recalled selection, the Layers panel row to show and
/// Global Edit, set inside a canceled or replaced preview, stay live and on replay.
#[test]
fn commands_inside_a_discarded_preview_keep_their_document_state_on_replay() {
    for replace in [false, true] {
        let (mut s, target, other) = two_squares(true);
        let (mut replayed, _, _) = two_squares(true);
        for session in [&mut s, &mut replayed] {
            session.execute("select.save", &json!({"name": "Square"})).unwrap();
        }
        let before = s.doc().unwrap().clone();
        let start = s.journal.len();
        s.begin_interaction("Rotate").unwrap();
        s.preview("object.rotate", &json!({"angle": 30})).unwrap();
        s.execute("variable.sort", &json!({"by": "name", "descending": true})).unwrap();
        s.execute("select.same.fillColor", &json!({})).unwrap();
        s.execute("select.recall", &json!({"name": "Square"})).unwrap();
        s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
        s.execute("layer.locate", &json!({"id": other.0})).unwrap();
        s.execute("select.globalEdit", &json!({})).unwrap();
        if replace {
            s.preview("object.rotate", &json!({"angle": 45})).unwrap();
            s.commit_interaction().unwrap();
        } else {
            s.cancel_interaction().unwrap();
        }
        replay_from(&s, start, &mut replayed);
        let (live, again) = (s.doc().unwrap(), replayed.doc().unwrap());
        assert_ne!(live.variables_sort, before.variables_sort);
        assert_eq!(again.variables_sort, live.variables_sort);
        assert_ne!(live.last_selection_cmd, before.last_selection_cmd);
        assert_eq!(again.last_selection_cmd, live.last_selection_cmd);
        let recalled = live.recalled_selection.index_in(&live.doc.saved_selections);
        assert_ne!(recalled, before.recalled_selection.index_in(&before.doc.saved_selections));
        assert_eq!(again.recalled_selection.index_in(&again.doc.saved_selections), recalled);
        assert_ne!(live.layers_reveal, before.layers_reveal);
        assert_eq!(again.layers_reveal, live.layers_reveal);
        let members = |st: &crate::DocState| st.global_edit.as_ref().map(|edit| edit.members.clone());
        assert_ne!(members(live), members(&before));
        assert_eq!(members(again), members(live));
        assert_eq!(again.selection, live.selection);
        assert!(again.doc.layers == live.doc.layers);
    }
}

/// A discarded revert keeps the starting artwork and leaves Global Edit off.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_discarded_revert_does_not_keep_global_edit_for_the_reverted_content() {
    let dir = vectorcraft_testkit::TempDir::new("preview-revert-state");
    let (mut s, _) = session(true);
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap();
    let target = s.doc().unwrap().selection.objects[0];
    s.execute("document.save", &json!({"path": dir.join("squares.vectorcraft"), "modified": null})).unwrap();
    s.execute("object.move", &json!({"dx": 50, "dy": 0})).unwrap();
    let layers = s.doc().unwrap().doc.layers.clone();
    let result = s
        .execute(
            "command.batch",
            &json!({"inside": 0, "discard": true, "commands": [
                {"command": "file.revert", "params": {}},
                {"command": "select.set", "params": {"ids": [target.0]}},
                {"command": "select.globalEdit", "params": {}}
            ]}),
        )
        .unwrap();
    assert_eq!(result["results"].as_array().unwrap().len(), 3);
    assert_eq!(result["results"][2]["active"], true);
    assert_eq!(result["results"][2]["count"], 2);
    assert!(s.doc().unwrap().global_edit.is_none());
    assert!(s.doc().unwrap().doc.layers == layers);
}

/// Script objects for styles restored by a discard batch keep referring to those styles.
#[test]
fn a_discarding_batch_restores_the_scripts_style_trail() {
    let (mut s, _, _) = two_squares(true);
    let (mut replayed, _, _) = two_squares(true);
    let start = s.journal.len();
    s.execute("charStyle.new", &json!({"name": "Body", "attrs": {}})).unwrap();
    s.execute("paraStyle.new", &json!({"name": "Lead", "attrs": {}})).unwrap();
    let source = "var d = app.activeDocument;\
        var c = d.characterStyles.getByName('Body'), p = d.paragraphStyles.getByName('Lead');\
        vc.run('command.batch', {discard: true, inside: 0, commands: [\
            {command: 'charStyle.delete', params: {name: 'Body'}},\
            {command: 'paraStyle.delete', params: {name: 'Lead'}}]});\
        vc.log([c.name, p.name, c === d.characterStyles.getByName('Body'), p === d.paragraphStyles.getByName('Lead')]);";
    let result = s.execute("script.run", &json!({"source": source, "name": "styles.js"})).unwrap();
    assert_eq!(result["log"], json!([["Body", "Lead", true, true]]));
    replay_from(&s, start, &mut replayed);
    let (live, again) = (s.doc().unwrap(), replayed.doc().unwrap());
    assert!(again.doc.char_styles == live.doc.char_styles);
    assert!(again.doc.para_styles == live.doc.para_styles);
    assert!(again.doc.layers == live.doc.layers);
    assert_eq!(again.selection, live.selection);
}

/// `command.batch` refuses a `discard` that is not a boolean, one without `inside`, and one in a
/// preview, and refuses undo-group steps before running any step; with `inside`, it puts the
/// starting document back and keeps the clipboard the steps filled.
#[test]
fn a_discarding_batch_puts_the_documents_back_and_keeps_the_clipboard() {
    let (mut s, _, _) = two_squares(true);
    let steps = json!([{"command": "edit.copy", "params": {}}, {"command": "edit.clear", "params": {}}]);
    for (params, error) in [
        (json!({"commands": steps, "inside": 0, "discard": 1}), "`discard` must be true or false"),
        (json!({"commands": steps, "discard": true}), "`discard: true` requires `inside`"),
        (json!({"commands": steps, "inside": 0, "discard": true, "preservePaint": 1}), "`preservePaint` must be true or false"),
        (json!({"commands": steps, "inside": 0, "discard": true, "preservePaint": null}), "`preservePaint` must be true or false"),
        (json!({"commands": steps, "inside": 0, "preservePaint": true}), "`preservePaint` requires `discard: true`"),
        (json!({"commands": steps, "inside": 0, "discard": false, "preservePaint": false}), "`preservePaint` requires `discard: true`"),
        (json!({"commands": steps, "inside": 0, "discard": true, "keepPreviewPaint": 1}), "`keepPreviewPaint` must be true or false"),
        (json!({"commands": steps, "inside": 0, "keepPreviewPaint": true}), "`keepPreviewPaint` requires `discard: true`"),
    ] {
        let e = s.execute("command.batch", &params).unwrap_err().to_string();
        assert!(e.contains(error), "{params}: {e}");
    }
    s.begin_interaction("Batch").unwrap();
    let e = s.preview("command.batch", &json!({"commands": steps, "discard": true})).unwrap_err().to_string();
    assert!(e.contains("`discard` is not accepted in a preview"), "{e}");
    s.cancel_interaction().unwrap();
    for (command, step_params) in [("edit.undoGroup.begin", json!({})), ("edit.undoGroup.end", json!({"cancel": true}))] {
        s.execute("edit.undoGroup.begin", &json!({"label": "Kept"})).unwrap();
        let journal = s.journal.since(0).to_vec();
        let selection = s.doc().unwrap().selection.clone();
        let params = json!({"commands": [
            {"command": "select.none", "params": {}},
            {"command": command, "params": step_params}
        ], "inside": 0, "discard": true});
        let e = s.execute("command.batch", &params).unwrap_err().to_string();
        assert!(e.contains("`edit.undoGroup.*` steps are not accepted with `discard: true`"), "{command}: {e}");
        assert_eq!(s.journal.since(0), journal.as_slice(), "{command}: the journal stays intact");
        assert_eq!(s.doc().unwrap().selection, selection, "{command}: no step runs");
        assert!(s.explicit_undo_group.is_some(), "{command}: the undo group stays open");
        s.execute("edit.undoGroup.end", &json!({})).unwrap();
    }
    let (layers, undo) = (s.doc().unwrap().doc.layers.clone(), s.doc().unwrap().history.undo.len());
    s.execute("command.batch", &json!({"commands": steps, "inside": 0, "discard": true})).unwrap();
    assert!(s.doc().unwrap().doc.layers == layers, "the cleared object is back");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "no undo step");
    s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects.len(), 1, "the copy pastes");
}

/// Canceling a document's scope keeps the other document's discard-batch steps on replay.
#[test]
fn a_discarding_batch_keeps_other_undo_scopes_steps_on_replay() {
    for inside in [json!(true), json!(0), json!(3), json!(5)] {
        for cancel_a_first in [true, false] {
            let mut s = Session::new();
            for _ in 0..2 {
                s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
            }
            let b = s.begin_undo_scope().unwrap();
            s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 30, "height": 40})).unwrap();
            s.execute("document.activate", &json!({"index": 0})).unwrap();
            let a = s.begin_undo_scope().unwrap();
            s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
            s.execute(
                "command.batch",
                &json!({"discard": true, "inside": inside, "commands": [
                    {"command": "shape.rectangle", "params": {"x": 50, "y": 50, "width": 60, "height": 60}},
                    {"command": "document.activate", "params": {"index": 1}},
                    {"command": "shape.rectangle", "params": {"x": 70, "y": 80, "width": 90, "height": 100}},
                    {"command": "document.activate", "params": {"index": 0}},
                    {"command": "shape.rectangle", "params": {"x": 110, "y": 120, "width": 130, "height": 140}}
                ]}),
            )
            .unwrap();
            assert_eq!(objects(&s), 1, "both edits in the preview document are discarded");
            let remaining = if cancel_a_first {
                s.end_undo_scope(a, true);
                b
            } else {
                s.end_undo_scope(b, true);
                a
            };
            let entry = s.journal.iter().find(|(id, _)| id == "command.batch").unwrap();
            assert_eq!(entry.1["discard"], true);
            let expected_inside = match (cancel_a_first, inside.as_u64()) {
                (_, Some(3)) => json!(2),
                (true, Some(5)) => json!(3),
                (false, Some(5)) => json!(4),
                (true, _) => json!(0),
                (false, _) => inside.clone(),
            };
            assert_eq!(entry.1["inside"], expected_inside);
            assert_eq!(s.active, Some(0));
            assert_eq!(objects(&s), usize::from(!cancel_a_first));
            s.execute("document.activate", &json!({"index": 1})).unwrap();
            assert_eq!(objects(&s), if cancel_a_first { 2 } else { 0 });
            let mut replayed = Session::new();
            replay_from(&s, 0, &mut replayed);
            assert_eq!(objects(&replayed), if cancel_a_first { 2 } else { 0 });
            assert_eq!(replayed.docs.len(), 2);
            for (live, again) in s.docs.iter().zip(&replayed.docs) {
                assert_eq!(again.doc, live.doc);
            }
            s.end_undo_scope(remaining, true);
            let mut replayed = Session::new();
            replay_from(&s, 0, &mut replayed);
            for index in 0..2 {
                s.execute("document.activate", &json!({"index": index})).unwrap();
                replayed.execute("document.activate", &json!({"index": index})).unwrap();
                assert_eq!(objects(&s), 0);
                assert_eq!(objects(&replayed), 0);
                assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
            }
        }
    }
}

/// Compare all open documents and the session state that survives a discarded preview.
fn assert_discard_replay(s: &mut Session, replayed: &mut Session, at: &str) {
    assert_eq!(replayed.active, s.active, "{at}");
    assert_eq!(replayed.docs.len(), s.docs.len(), "{at}");
    for (live, again) in s.docs.iter().zip(&replayed.docs) {
        assert_eq!(again.doc, live.doc, "{at}");
        assert_eq!(again.selection, live.selection, "{at}");
    }
    assert_eq!(replayed.paint, s.paint, "{at}");
    assert_eq!(replayed.execute("clipboard.exportSvg", &json!({})).unwrap(), s.execute("clipboard.exportSvg", &json!({})).unwrap(), "{at}");
}

/// A dialog rebase keeps a copy of the old preview, including when the outside edit deletes the copied art.
#[test]
fn a_dialog_rebase_journals_inside_commands_before_the_outside_edit() {
    for commit in [false, true] {
        for delete in [false, true] {
            let at = format!("commit {commit}, delete {delete}");
            let (mut s, target, other) = two_squares(true);
            s.prefs.new_art_basic = true;
            s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
            s.execute("edit.copy", &json!({})).unwrap();
            let previous = s.execute("clipboard.exportSvg", &json!({})).unwrap();
            let mut replayed = Session::new();
            replayed.prefs.new_art_basic = true;
            replay_from(&s, 0, &mut replayed);
            let start = s.journal.len();
            s.begin_interaction("Transform").unwrap();
            s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
            s.preview(
                "command.batch",
                &json!({"commands": [
                    {"command": "object.transform", "params": {"ids": [target.0], "matrix": [1, 0, 0, 1, 30, 15]}},
                    {"command": "select.set", "params": {"ids": [target.0]}}
                ]}),
            )
            .unwrap();
            s.execute("edit.copy", &json!({})).unwrap();
            let copied = s.execute("clipboard.exportSvg", &json!({})).unwrap();
            assert_ne!(copied, previous, "{at}");
            if delete {
                s.execute("edit.clear", &json!({"ids": [target.0]})).unwrap();
            } else {
                s.execute("object.move", &json!({"ids": [other.0], "dx": 10, "dy": 5})).unwrap();
            }
            let entry = &s.journal.since(start)[0];
            assert_eq!(entry.0, "command.batch", "{at}");
            assert_eq!(entry.1["discard"], true, "{at}");
            assert_eq!(entry.1["keepPreviewPaint"], true, "{at}");
            assert_eq!(entry.1["preservePaint"], true, "{at}");
            if commit {
                s.commit_interaction().unwrap();
            } else {
                s.cancel_interaction().unwrap();
            }
            s.execute("edit.paste", &json!({})).unwrap();
            assert_eq!(s.execute("clipboard.exportSvg", &json!({})).unwrap(), copied, "{at}");
            replay_from(&s, start, &mut replayed);
            assert_discard_replay(&mut s, &mut replayed, &at);
        }
    }
}

/// A text-only Select All leaves a dialog's shown selection and cancellation baseline intact.
#[test]
fn a_text_only_select_all_keeps_a_dialogs_selection_baseline() {
    for commit in [false, true] {
        let (mut s, target, other) = two_squares(true);
        let start = s.journal.len();
        s.begin_interaction("Select").unwrap();
        s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
        s.preview("select.set", &json!({"ids": [other.0]})).unwrap();
        s.execute("select.all", &json!({"editing": true})).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, [other]);
        assert_eq!(s.doc().unwrap().interaction.as_ref().unwrap().selection.objects, [target]);
        assert_eq!(s.journal.len(), start, "text-only Select All adds no selection entries");
        if commit {
            s.commit_interaction().unwrap();
        } else {
            s.cancel_interaction().unwrap();
        }
        assert_eq!(s.doc().unwrap().selection.objects, [if commit { other } else { target }]);
        assert_replays_the_same(&s, start, &format!("commit {commit}"));
    }
}

/// Canceling or replacing a preview keeps a background tab closed and later tab indices target the surviving documents.
#[test]
fn a_discarded_preview_keeps_background_tab_changes_on_replay() {
    for replace in [false, true] {
        let (mut s, _, _) = two_squares(true);
        for x in [50, 200] {
            s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
            s.execute("shape.rectangle", &json!({"x": x, "y": 50, "width": 30, "height": 30})).unwrap();
        }
        s.execute("document.activate", &json!({"index": 1})).unwrap();
        let mut replayed = Session::new();
        replay_from(&s, 0, &mut replayed);
        let start = s.journal.len();
        s.begin_interaction("Rotate").unwrap();
        s.preview("object.rotate", &json!({"angle": 30})).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        s.execute("file.close", &json!({"index": 0})).unwrap();
        assert!(s.in_interaction());
        if replace {
            s.preview("object.rotate", &json!({"angle": 45})).unwrap();
        }
        s.cancel_interaction().unwrap();
        assert_eq!(s.docs.len(), 2);
        assert_eq!(s.active, Some(0));
        s.execute("document.activate", &json!({"index": 1})).unwrap();
        s.execute("edit.paste", &json!({})).unwrap();
        replay_from(&s, start, &mut replayed);
        assert_discard_replay(&mut s, &mut replayed, &format!("replace {replace}"));
    }
}

/// Actions omit discarded preview commands and play the kept edits in a batch.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_action_omits_discarded_preview_commands() {
    for replace in [false, true] {
        let (mut s, _, _) = two_squares(true);
        s.execute("dataset.new", &json!({"name": "A"})).unwrap();
        let start = s.journal.len();
        s.begin_interaction("Rotate").unwrap();
        s.preview("object.rotate", &json!({"angle": 30})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#ff0000", "defaultsOnly": true})).unwrap();
        if replace {
            s.preview("object.rotate", &json!({"angle": 45})).unwrap();
            s.commit_interaction().unwrap();
        } else {
            s.cancel_interaction().unwrap();
        }
        s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
        assert!(s.journal.since(start).iter().any(|(id, p)| id == "command.batch" && p["discard"] == true));
        let action = s.journal_for_action(start);
        let expected = if replace { vec!["object.rotate", "object.move"] } else { vec!["object.move"] };
        assert_eq!(action.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), expected);
        let commands: Vec<_> = action.into_iter().map(|(id, p)| json!({"command": id, "params": p})).collect();
        let result = s.execute("action.batch", &json!({"source": "datasets", "commands": commands})).unwrap();
        assert_eq!(result["count"], 1);
        assert_eq!(result["failed"], 0);
    }
}

/// Drawing in a discarded batch leaves no shape for the frontend to show in the Transform panel.
#[test]
fn a_discarding_batch_does_not_report_a_shape_drawn() {
    let (mut s, _, _) = two_squares(true);
    s.take_shape_drawn();
    s.execute(
        "command.batch",
        &json!({"commands": [{"command": "shape.rectangle", "params": {"x": 200, "y": 200, "width": 30, "height": 30}}],
            "inside": 0, "discard": true}),
    )
    .unwrap();
    assert!(!s.take_shape_drawn(), "discarded art does not open the Transform panel");
}

#[test]
fn a_rebased_drag_advances_its_baseline_revision() {
    for real_time in [true, false] {
        let (mut s, _, other) = two_squares(real_time);
        s.select_tool("selection", view()).unwrap();
        pointer(&mut s, PointerKind::Down, 120.0, 120.0);
        pointer(&mut s, PointerKind::Drag, 140.0, 130.0);
        let revision = s.doc().unwrap().interaction.as_ref().unwrap().revision;
        pointer(&mut s, PointerKind::Drag, 150.0, 140.0);
        assert_eq!(s.doc().unwrap().interaction.as_ref().unwrap().revision, revision, "previews keep the baseline revision");
        s.execute("appearance.setItem", &json!({"ids": [other.0], "index": 1, "weight": 3})).unwrap();
        let rebased = s.doc().unwrap().interaction.as_ref().unwrap().revision;
        assert!(rebased > revision, "an outside document edit advances the baseline revision");
        pointer(&mut s, PointerKind::Drag, 160.0, 150.0);
        assert_eq!(s.doc().unwrap().interaction.as_ref().unwrap().revision, rebased, "later previews keep the rebased revision");
        s.cancel_interaction().unwrap();
        assert_eq!(s.doc().unwrap().doc.node(other).unwrap().appearance.stroke().unwrap().width, 3.0);
    }
}

#[test]
fn a_grid_change_during_an_interaction_advances_its_baseline_revision() {
    let (mut s, _) = session(true);
    s.begin_interaction("Grid").unwrap();
    let revision = s.doc().unwrap().interaction.as_ref().unwrap().revision;
    crate::cmd::distortcmds::silent(&mut s, |grid| grid.visible = !grid.visible).unwrap();
    let st = s.doc().unwrap();
    let it = st.interaction.as_ref().unwrap();
    assert!(it.revision > revision, "a direct baseline change advances its revision");
    assert_eq!(crate::cmd::distortcmds::grid_of(&it.doc).visible, crate::cmd::distortcmds::grid_of(&st.doc).visible);
}

#[test]
fn leaving_perspective_type_editing_during_an_interaction_advances_its_baseline_revision() {
    let (mut s, _) = crate::tests_persp_select::persp_session();
    let r = s.execute("text.create", &json!({"x": 430, "y": 400, "text": "HELLO", "size": 48})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
    s.execute("perspective.editText", &json!({"id": id.0})).unwrap();
    s.begin_interaction("Edit").unwrap();
    let it = s.doc().unwrap().interaction.as_ref().unwrap();
    let revision = it.revision;
    let text = it.doc.node(id).unwrap();
    assert!(text.extras().perspective.as_deref().unwrap().editing, "the baseline starts in Edit Text mode");
    assert!(text.projection().is_none(), "the baseline text is flat while editing");
    crate::cmd::distortcmds::finish_edit_text(s.doc_mut().unwrap(), id);
    let st = s.doc().unwrap();
    let it = st.interaction.as_ref().unwrap();
    let text = it.doc.node(id).unwrap();
    assert!(!text.extras().perspective.as_deref().unwrap().editing, "the baseline leaves Edit Text mode");
    assert!(text.projection().is_some(), "the baseline text is projected again");
    assert!(it.revision > revision, "leaving Edit Text advances the baseline revision");
    assert_eq!(it.revision, st.revision, "the baseline revision is the document's new revision");
}

/// [`two_squares`] with point type that the Type tool edits, the caret at its end → the session,
/// the type and the journal entry it was made at.
fn type_being_edited() -> (Session, NodeId, usize) {
    let (mut s, _, _) = two_squares(true);
    let start = s.journal.len();
    let id = s.execute("text.create", &json!({"x": 100, "y": 300, "text": "abc", "size": 20})).unwrap()["id"].as_u64().unwrap();
    s.select_tool("type", view()).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": id, "anchor": 3, "caret": 3}));
    assert!(s.tool_wants_text(), "the Type tool edits the type");
    (s, NodeId(id), start)
}

/// How the Type tool's editing ends before the next command.
#[derive(Clone, Copy, Debug)]
enum TypingEnd {
    Commit,
    Escape,
    ToolChange,
}

/// Select All while the Type tool edits text selects that text and no art, with typing that is not
/// an undo step yet and with none: the journal has no entry for it, so a replay, where no text is
/// being edited, selects no art and the next command acts on the type alone.
#[test]
fn select_all_of_edited_text_replays_without_selecting_art() {
    for typed in [true, false] {
        for end in [TypingEnd::Commit, TypingEnd::Escape, TypingEnd::ToolChange] {
            for (command, params) in [("object.move", json!({"dx": 50, "dy": 0})), ("edit.clear", json!({})), ("edit.cut", json!({}))] {
                let at = format!("typed {typed}, {end:?}, {command}");
                let (mut s, id, start) = type_being_edited();
                let mut expected = vec!["text.create"];
                if typed {
                    s.tool_text("d", view()).unwrap();
                    assert!(s.in_interaction(), "{at}: the typing is in progress");
                    expected.push("text.editRange");
                }
                s.execute("select.all", &json!({})).unwrap();
                assert_eq!(s.tool_options()["start"], json!(0), "{at}: selection starts at the first character");
                assert!(s.tool_options()["end"].as_u64().unwrap() >= if typed { 4 } else { 3 }, "{at}: selection spans the text");
                assert_eq!(s.in_interaction(), typed, "{at}: the typing goes on");
                assert_eq!(s.doc().unwrap().selection.objects, [id], "{at}: no art is selected");
                match end {
                    TypingEnd::Commit => {
                        s.set_tool_option("commitTyping", &json!(true));
                        s.commit_interaction().unwrap();
                    }
                    TypingEnd::Escape => {
                        s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
                    }
                    TypingEnd::ToolChange => s.select_tool("selection", view()).unwrap(),
                }
                assert!(!s.in_interaction(), "{at}");
                s.execute(command, &params).unwrap();
                expected.push(command);
                assert_replays_the_same(&s, start, &at);
                assert_eq!(journaled(&s, start), expected, "{at}");
            }
        }
    }
}

/// Select All of the text being edited, as a step of a batch: the batch's next steps act on the
/// type alone, live and on replay.
#[test]
fn a_batch_with_select_all_of_edited_text_replays_the_same() {
    let (mut s, id, start) = type_being_edited();
    s.execute("command.batch", &json!({"commands": [{"command": "select.all"}, {"command": "object.move", "params": {"dx": 50, "dy": 0}}]})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, [id], "no art is selected");
    assert_replays_the_same(&s, start, "batch");
    let entry = s.journal.last().expect("the batch's entry");
    assert_eq!(entry.1["commands"][0], json!({"command": "select.all", "params": {"editing": true}}));
}

/// Select All in a frame of threaded text selects the first frame that holds text, live and on
/// replay, and the other art is not selected. Actions keep editing: true instead of the frame id,
/// both for a top-level entry and for a batch step.
#[test]
fn select_all_of_a_threaded_story_replays_its_frame_selection() {
    let (mut s, _, _) = two_squares(true);
    let start = s.journal.len();
    let story = "The quick brown fox jumps over the lazy dog. ".repeat(6);
    let a = s.execute("text.create", &json!({"x": 10, "y": 200, "text": story, "size": 12, "area": {"width": 150, "height": 40}})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 150, "height": 150})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.select_tool("type", view()).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": b, "anchor": 0, "caret": 0}));
    s.execute("select.all", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, [NodeId(a)], "the first frame is selected");
    let entry = s.journal.last().expect("the frame selection's entry").clone();
    assert_eq!(entry, ("select.all".into(), json!({"editing": a})));
    assert_eq!(s.journal_for_action(s.journal.len() - 1), [("select.all".into(), json!({"editing": true}))]);
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": b, "anchor": 0, "caret": 0}));
    s.execute("command.batch", &json!({"commands": [{"command": "select.all"}]})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, [NodeId(a)], "the batch selects the first frame");
    assert_eq!(s.journal.last().unwrap().1["commands"][0]["params"]["editing"], a);
    let action = s.journal_for_action(s.journal.len() - 1);
    assert_eq!(action[0].1["commands"][0], json!({"command": "select.all", "params": {"editing": true}}));
    // An action's editing: true selects the frame too, and its entry names the frame.
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": b, "anchor": 0, "caret": 0}));
    s.execute("select.all", &json!({"editing": true})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, [NodeId(a)], "editing: true selects the first frame");
    assert_eq!(s.journal.last().unwrap(), &("select.all".into(), json!({"editing": a})), "the entry names the selected frame");
    // The frame is selected now: another Select All changes no art selection.
    let entries = s.journal.len();
    s.execute("select.all", &json!({})).unwrap();
    assert_eq!(s.journal.len(), entries, "no entry");
    s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
    s.execute("object.move", &json!({"dx": 50, "dy": 0})).unwrap();
    assert_replays_the_same(&s, start, "threaded text");
}

/// Select All of the text being edited and its replay keep a fill set for new art alone.
#[test]
fn select_all_of_edited_text_keeps_the_new_art_paints() {
    let (mut s, _, _) = type_being_edited();
    s.prefs.new_art_basic = false;
    s.execute("paint.setFill", &json!({"color": "#ff0000", "defaultsOnly": true})).unwrap();
    let paint = s.paint.clone();
    s.execute("select.all", &json!({})).unwrap();
    assert_eq!(s.paint, paint);
    assert!(s.defaults_only_ran.is_some(), "Select All of text keeps the defaults-only marker");
    s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
    assert!(!s.tool_wants_text(), "no text is being edited on replay");
    s.execute("paint.setFill", &json!({"color": "#ff0000", "defaultsOnly": true})).unwrap();
    let paint = s.paint.clone();
    s.execute("select.all", &json!({"editing": true})).unwrap();
    assert_eq!(s.paint, paint, "replaying Select All of text keeps the new-art paints");
}

/// Per-step paint handling keeps the new-art paints when Select All selects only edited text.
#[test]
fn select_all_of_edited_text_in_an_inside_batch_keeps_the_new_art_paints() {
    for editing in [false, true] {
        let (mut s, _, _) = type_being_edited();
        s.prefs.new_art_basic = false;
        if editing {
            s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
            assert!(!s.tool_wants_text());
        }
        s.execute("paint.setFill", &json!({"color": "#ff0000", "defaultsOnly": true})).unwrap();
        let paint = s.paint.clone();
        s.execute(
            "command.batch",
            &json!({"inside": 0, "commands": [
                {"command": "paint.setFill", "params": {"color": "#ff0000", "defaultsOnly": true}},
                {"command": "select.all", "params": if editing { json!({"editing": true}) } else { json!({}) }}
            ]}),
        )
        .unwrap();
        assert_eq!(s.paint, paint, "editing parameter {editing}");
        assert!(s.defaults_only_ran.is_some(), "editing parameter {editing}: Select All keeps the defaults-only marker");
        assert_eq!(s.journal.last().unwrap().1["commands"][1]["params"]["editing"], true);
    }
}

/// The `editing` of `select.all` is true or a type object's id, and selects only what it names.
#[test]
fn select_all_refuses_a_bad_editing_parameter() {
    let (mut s, target, other) = two_squares(true);
    for editing in [json!(false), json!("text"), json!(-1), json!(99999), json!(other.0)] {
        assert!(s.execute("select.all", &json!({"editing": editing})).is_err(), "{editing}");
        assert_eq!(s.doc().unwrap().selection.objects, [target], "{editing}");
    }
    s.execute("select.all", &json!({"editing": true})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, [target], "no text is being edited: the selection stays");
    s.execute("select.all", &json!({"editing": null})).unwrap();
    assert_eq!(s.doc().unwrap().selection.len(), 2);
}

/// Direct and batch color-mode previews hand the original paints to inside drawing commands.
fn color_mode_preview_paint_handoff(batch: bool) {
    for convert in [true, false] {
        for cancel in [false, true] {
            for fail in [false, true] {
                let mut s = Session::new();
                s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
                s.execute("paint.setFill", &json!({"color": "#ff0000", "keepModel": true})).unwrap();
                let original = s.paint.clone();
                s.begin_interaction("Color Mode").unwrap();
                let mode = json!({"mode": "cmyk", "convert": convert});
                if batch {
                    s.preview("command.batch", &json!({"commands": [{"command": "file.documentColorMode", "params": mode}]})).unwrap();
                } else {
                    s.preview("file.documentColorMode", &mode).unwrap();
                }
                assert_eq!(s.paint.fill, original.fill, "inside drawing starts with the original fill");
                if !convert {
                    s.execute("paint.setFill", &json!({"color": "#3366cc", "keepModel": true})).unwrap();
                }
                s.execute("shape.rectangle", &json!({"x": 20, "y": 30, "width": 40, "height": 50})).unwrap();
                if fail {
                    assert!(s.execute("paint.setFill", &json!({"color": "invalid"})).is_err());
                }
                if cancel {
                    s.cancel_interaction().unwrap();
                } else {
                    s.commit_interaction().unwrap();
                }
                let mut replayed = Session::new();
                replay_from(&s, 0, &mut replayed);
                assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc, "batch {batch}, cancel {cancel}, fail {fail}");
                assert_eq!(replayed.paint.fill, s.paint.fill, "final fill: batch {batch}, cancel {cancel}");
                if !cancel {
                    s.execute("edit.undo", &json!({})).unwrap();
                    replayed.execute("edit.undo", &json!({})).unwrap();
                    assert_eq!(replayed.paint.fill, s.paint.fill, "Undo restores the same fill");
                    s.execute("edit.redo", &json!({})).unwrap();
                    replayed.execute("edit.redo", &json!({})).unwrap();
                    assert_eq!(replayed.paint.fill, s.paint.fill, "Redo restores the same fill");
                }
            }
        }
    }
}

#[test]
fn review_direct_color_mode_preview_paint_handoff_replays() {
    color_mode_preview_paint_handoff(false);
}

#[test]
fn review_batch_color_mode_preview_paint_handoff_replays() {
    color_mode_preview_paint_handoff(true);
}

/// Retained view writes target the original discard baseline even when Undo ended its interaction.
#[test]
fn review_discard_grid_view_survives_undo_and_failure_rolls_back() {
    use crate::cmd::distortcmds::grid_of;
    for undo in [false, true] {
        for fail in [false, true] {
            let (mut s, _, _) = two_squares(true);
            s.execute("perspective.grid.show", &json!({"visible": false})).unwrap();
            let before = s.doc().unwrap().doc.clone();
            let history = s.doc().unwrap().history.undo.len();
            let mut commands = Vec::new();
            if undo {
                commands.push(json!({"command": "edit.undo"}));
            }
            commands.push(json!({"command": "perspective.grid.show", "params": {"visible": true}}));
            commands.push(json!({"command": "perspective.plane.set", "params": {"plane": "ground"}}));
            if fail {
                commands.push(json!({"command": "unknown.review"}));
            }
            let result = s.execute("command.batch", &json!({"inside": 0, "discard": true, "commands": commands}));
            assert_eq!(result.is_err(), fail);
            assert_eq!(s.doc().unwrap().history.undo.len(), history, "discard keeps the original history");
            let grid = grid_of(&s.doc().unwrap().doc);
            assert_eq!(grid.visible, !fail, "undo {undo}, fail {fail}");
            assert_eq!(s.doc().unwrap().doc.layers, before.layers, "discard restores the original artwork");
            if fail {
                assert_eq!(s.doc().unwrap().doc, before, "a failed batch restores the whole document");
            } else {
                let mut replayed = Session::new();
                replay_from(&s, 0, &mut replayed);
                assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
            }
        }
    }
}

/// Content that returns to its starting state adds no history, but a surviving edit does.
#[test]
fn review_marked_batch_content_equality_controls_history() {
    for restore in [false, true] {
        for fail in [false, true] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
            let layer = s.doc().unwrap().doc.layers[0].id;
            let name = s.doc().unwrap().doc.layers[0].name.clone();
            let history = s.doc().unwrap().history.undo.len();
            let mut commands = vec![json!({"command": "layer.setProps", "params": {"id": layer.0, "name": "Renamed"}})];
            if restore {
                commands.push(json!({"command": "layer.setProps", "params": {"id": layer.0, "name": name}}));
            }
            if fail {
                commands.push(json!({"command": "unknown.review"}));
            }
            let result = s.execute("command.batch", &json!({"inside": 0, "commands": commands}));
            assert_eq!(result.is_err(), fail);
            assert_eq!(s.doc().unwrap().history.undo.len(), history + usize::from(!restore && !fail));
        }
    }
}

/// Suppressing an equal-content commit keeps saved snapshots valid without hiding real edits.
#[test]
fn equal_content_interactions_preserve_saved_state() {
    for batch in [false, true] {
        for dirty in [false, true] {
            for outcome in ["restore", "edit", "fail"] {
                let mut s = Session::new();
                s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
                let layer = s.doc().unwrap().doc.layers[0].id;
                s.doc_mut().unwrap().mark_saved();
                let saved = s.doc().unwrap().doc.clone();
                // A save or recovery copy may still hold the snapshot preceding a non-edit.
                s.doc_mut().unwrap().change_unsaved(|d| *d = std::sync::Arc::new((**d).clone()));
                if dirty {
                    s.execute("layer.setProps", &json!({"id": layer.0, "name": "Earlier edit"})).unwrap();
                }
                let before = s.doc().unwrap().doc.clone();
                let name = before.layers[0].name.clone();
                let history = s.doc().unwrap().history.undo.len();
                let mut commands = vec![json!({"command": "layer.setProps", "params": {"id": layer.0, "name": "Renamed"}})];
                if outcome != "edit" {
                    commands.push(json!({"command": "layer.setProps", "params": {"id": layer.0, "name": name}}));
                }
                if outcome == "fail" {
                    commands.push(json!({"command": "unknown.review"}));
                }
                if batch {
                    let result = s.execute("command.batch", &json!({"inside": 0, "commands": commands}));
                    assert_eq!(result.is_err(), outcome == "fail");
                } else {
                    s.begin_interaction("Rename").unwrap();
                    for step in commands {
                        let result = s.execute(step["command"].as_str().unwrap(), &step["params"]);
                        assert_eq!(result.is_err(), step["command"] == "unknown.review");
                    }
                    if outcome == "fail" {
                        s.cancel_interaction().unwrap();
                    } else {
                        let revision = s.doc().unwrap().revision;
                        s.commit_interaction().unwrap();
                        if outcome == "restore" {
                            assert_eq!(s.doc().unwrap().revision, revision, "no edit remains for the commit to record");
                        }
                    }
                }
                let st = s.doc().unwrap();
                assert_eq!(st.is_dirty(), dirty || outcome == "edit", "batch {batch}, dirty {dirty}, {outcome}");
                assert_eq!(st.same_content(&saved), !dirty && outcome != "edit");
                assert_eq!(st.same_content(&before), outcome != "edit");
                assert_eq!(st.history.undo.len(), history + usize::from(outcome == "edit"));
                if outcome == "edit" {
                    s.execute("edit.undo", &json!({})).unwrap();
                    assert_eq!(s.doc().unwrap().is_dirty(), dirty);
                    s.execute("edit.redo", &json!({})).unwrap();
                    assert!(s.doc().unwrap().is_dirty());
                }
            }
        }
    }
}

/// A discarded preview's Copy reads the edits that an explicit undo-group cancel later restores.
#[test]
fn review_group_cancel_preserves_discarded_copy_and_its_producing_edits() {
    for cancel_preview_first in [false, true] {
        let (mut s, _, _) = two_squares(true);
        s.execute("edit.undoGroup.begin", &json!({})).unwrap();
        s.execute("object.move", &json!({"dx": 35, "dy": 10})).unwrap();
        s.begin_interaction("Rotate").unwrap();
        s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
        s.preview("object.rotate", &json!({"angle": 30})).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        if cancel_preview_first {
            s.cancel_interaction().unwrap();
            s.execute("object.move", &json!({"dx": 15, "dy": 0})).unwrap();
        }
        s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
        if !cancel_preview_first {
            s.cancel_interaction().unwrap();
        }
        s.execute("edit.paste", &json!({})).unwrap();
        let mut replayed = Session::new();
        replay_from(&s, 0, &mut replayed);
        assert_eq!(replayed.clipboard.nodes, s.clipboard.nodes, "Copy retains the geometry it read");
        assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc, "preview canceled first {cancel_preview_first}");
        assert_eq!(replayed.doc().unwrap().history.undo.len(), s.doc().unwrap().history.undo.len());
    }
}

/// A discard commits the placement and repeat in other tabs while restoring its starting tab.
#[test]
fn review_discard_finalizes_retained_perspective_tabs() {
    use crate::cmd::distortcmds::grid_of;
    for later_hold in [false, true] {
        let (mut s, target, _) = a_square_with_a_held_plane();
        let b = s.doc().unwrap().uid;
        let grid = grid_of(&s.doc().unwrap().doc);
        let plane = vectorcraft_tools::distort::perspective::Plane::Ground;
        let from = grid.to_page(plane, craft_geom::Point::new(2.0 * grid.cell, 2.0 * grid.cell)).unwrap();
        let to = grid.to_page(plane, craft_geom::Point::new(3.0 * grid.cell, 2.0 * grid.cell)).unwrap();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let original = s.doc().unwrap().doc.clone();
        let repeat = s.doc().unwrap().last_perspective.clone();
        let mut commands = vec![
            json!({"command": "document.activate", "params": {"index": 0}}),
            json!({"command": "perspective.attach", "params": {"ids": [target.0], "plane": "ground"}}),
            json!({"command": "perspective.move", "params": {"from": [from.x, from.y], "to": [to.x, to.y], "snap": false}}),
        ];
        if later_hold {
            let grid = grid_of(&s.docs[0].doc);
            let at = grid
                .to_page(vectorcraft_tools::distort::perspective::Plane::Ground, craft_geom::Point::new(4.0 * grid.cell, 3.0 * grid.cell))
                .unwrap();
            commands.push(json!({"command": "perspective.plane.infer", "params": {"at": [at.x, at.y], "tolerance": 1}}));
        }
        s.execute("command.batch", &json!({"inside": 0, "discard": true, "commands": commands})).unwrap();
        assert_eq!(s.docs[1].doc, original);
        assert_eq!(s.docs[1].last_perspective, repeat);
        let st = s.docs.iter().find(|st| st.uid == b).unwrap();
        assert!(st.last_perspective.is_some(), "the surviving move supplies Transform Again");
        assert_eq!(grid_of(&st.doc).inferred.is_some(), later_hold, "only the point the attachment used is released");
    }
}

/// Redo restores the reconciled final paints of a tab whose edits survive a discard batch.
#[test]
fn review_discard_retained_tab_redo_and_shape_notification() {
    for fail in [false, true] {
        let mut s = Session::new();
        for _ in 0..2 {
            s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        }
        s.execute("document.activate", &json!({"index": 0})).unwrap();
        s.take_shape_drawn();
        let mut commands = vec![
            json!({"command": "document.activate", "params": {"index": 1}}),
            json!({"command": "file.documentColorMode", "params": {"mode": "cmyk"}}),
            json!({"command": "paint.setFill", "params": {"color": "#3366cc", "keepModel": true}}),
            json!({"command": "shape.rectangle", "params": {"x": 10, "y": 20, "width": 30, "height": 40}}),
        ];
        if fail {
            commands.push(json!({"command": "unknown.review"}));
        }
        let result = s.execute("command.batch", &json!({"inside": 0, "discard": true, "commands": commands}));
        assert_eq!(result.is_err(), fail);
        assert_eq!(s.take_shape_drawn(), !fail, "only retained shapes notify the frontend");
        if !fail {
            let paint = s.paint.clone();
            s.execute("edit.undo", &json!({})).unwrap();
            s.execute("edit.redo", &json!({})).unwrap();
            assert_eq!(s.paint.fill, paint.fill, "Redo keeps the final RGB fill");
            assert!(s.docs[0].history.undo.is_empty(), "the restored tab gets no history step");
        }
    }
}

/// An attachment surviving in another tab consumes its hold, without consuming a later hold.
#[test]
fn review_discard_attachment_releases_only_its_used_plane() {
    use crate::cmd::distortcmds::grid_of;
    for later_hold in [false, true] {
        let (mut s, target, _) = a_square_with_a_held_plane();
        let held = grid_of(&s.doc().unwrap().doc).inferred;
        let grid = grid_of(&s.doc().unwrap().doc);
        let at =
            grid.to_page(vectorcraft_tools::distort::perspective::Plane::Ground, craft_geom::Point::new(4.0 * grid.cell, 3.0 * grid.cell)).unwrap();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let mut commands = vec![
            json!({"command": "document.activate", "params": {"index": 0}}),
            json!({"command": "perspective.attach", "params": {"ids": [target.0], "plane": "ground"}}),
        ];
        if later_hold {
            commands.push(json!({"command": "perspective.plane.infer", "params": {"at": [at.x, at.y], "tolerance": 1}}));
        }
        s.execute("command.batch", &json!({"inside": 0, "discard": true, "commands": commands})).unwrap();
        let after = grid_of(&s.docs[0].doc).inferred;
        assert_eq!(after.is_some(), later_hold);
        assert_ne!(after, held, "the used hold is released or replaced");
    }
}

/// A failed direct preview step restores its conversion context before the next ordinary command.
#[test]
fn review_failed_preview_batch_restores_conversion_context() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000", "keepModel": true})).unwrap();
    let before = s.paint.fill.clone();
    assert!(
        s.execute(
            "command.batch",
            &json!({"inside": true, "commands": [
                {"command": "file.documentColorMode", "params": {"mode": "invalid"}}
            ]})
        )
        .is_err()
    );
    assert_eq!(s.paint.fill, before, "the failed batch restores the starting paint");
    s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
    assert_ne!(s.paint.fill, before, "an ordinary conversion after the failure is immediate");
}

/// A nested scope cancellation keeps a held Copy before the outside Paste that consumes it.
#[test]
fn review_scope_truncation_keeps_copy_before_the_outside_paste() {
    let (mut s, target, other) = two_squares(true);
    let outer = s.begin_undo_scope().unwrap();
    let nested = s.begin_undo_scope().unwrap();
    // This producing edit is independent of the copied object; only journal ordering matters here.
    s.execute("object.move", &json!({"ids": [other.0], "dx": 35, "dy": 10})).unwrap();
    s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
    s.begin_interaction("Rotate").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    s.preview("object.rotate", &json!({"angle": 30})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let params = json!({});
    s.outside_interaction("edit.pasteInPlace", &params, |s| {
        s.end_undo_scope(nested, true);
        s.execute("edit.pasteInPlace", &params)
    })
    .unwrap();
    s.cancel_interaction().unwrap();
    s.end_undo_scope(outer, false);
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc, "Paste reads the held Copy on replay");
}

/// An unchanged deferred conversion must not give replay an extra paint-restoring Undo step.
#[test]
fn review_unchanged_direct_conversion_keeps_live_undo_inheritance() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000", "keepModel": true})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 30, "width": 40, "height": 50})).unwrap();
    s.execute("paint.setFill", &json!({"none": true, "defaultsOnly": true})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "defaultsOnly": true})).unwrap();
    s.begin_interaction("Color Mode").unwrap();
    s.preview("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.commit_interaction().unwrap();
    assert!(s.paint.fill.is_none() && s.paint.stroke.is_none(), "the deferred conversion leaves empty paints unchanged");
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    // Apply the same current inheritance preference before Undo in both sessions.
    s.prefs.new_art_basic = false;
    replayed.prefs.new_art_basic = false;
    s.execute("edit.undo", &json!({})).unwrap();
    replayed.execute("edit.undo", &json!({})).unwrap();
    assert!(!s.paint.fill.is_none(), "live Undo inherits the restored selected artwork");
    assert_eq!(replayed.paint.fill, s.paint.fill, "replay must inherit the same restored artwork");
}

/// Rebasing abandons a direct conversion, while a replacement preview can request it again.
#[test]
fn review_rebased_conversion_drops_abandoned_paints() {
    for batch in [false, true] {
        for replacement in [false, true] {
            let (mut s, _, _) = two_squares(true);
            s.execute("paint.setFill", &json!({"color": "#ff0000", "keepModel": true, "defaultsOnly": true})).unwrap();
            s.begin_interaction("Color Mode").unwrap();
            s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
            let (command, params) = if batch {
                ("command.batch", json!({"commands": [{"command": "file.documentColorMode", "params": {"mode": "cmyk"}}]}))
            } else {
                ("file.documentColorMode", json!({"mode": "cmyk"}))
            };
            s.preview(command, &params).unwrap();
            let p = json!({"dx": 10, "dy": 0});
            s.outside_interaction("object.move", &p, |s| s.execute("object.move", &p)).unwrap();
            if replacement {
                s.preview(command, &params).unwrap();
            }
            s.commit_interaction().unwrap();
            assert_eq!(matches!(s.paint.fill.color(), Some(vectorcraft_color::Color::Cmyk { .. })), replacement);
            let mut replayed = Session::new();
            replay_from(&s, 0, &mut replayed);
            assert_eq!(replayed.paint.fill, s.paint.fill);
        }
    }
}

/// A saved grid baseline survives no-op writes; real view writes remain visible and errors roll back.
#[test]
fn review_discard_grid_noop_keeps_saved_snapshot() {
    for visible in [false, true] {
        for fail in [false, true] {
            let (mut s, _, _) = two_squares(true);
            s.execute("perspective.grid.show", &json!({"visible": true})).unwrap();
            s.doc_mut().unwrap().mark_saved();
            let before = s.doc().unwrap().doc.clone();
            let mut commands = vec![json!({"command": "perspective.grid.show", "params": {"visible": visible}})];
            if fail {
                commands.push(json!({"command": "unknown.review"}));
            }
            assert_eq!(s.execute("command.batch", &json!({"inside": 0, "discard": true, "commands": commands})).is_err(), fail);
            if visible || fail {
                assert!(std::sync::Arc::ptr_eq(&before, &s.doc().unwrap().doc));
                assert!(!s.doc().unwrap().is_dirty());
            }
            assert_eq!(crate::cmd::distortcmds::grid_of(&s.doc().unwrap().doc).visible, visible || fail);
        }
    }
}

/// Discard restores A's swatches but delivers rename events for edits retained in B.
#[test]
fn review_discard_keeps_retained_tab_rename_events() {
    for fail in [false, true] {
        let mut s = Session::new();
        for _ in 0..2 {
            s.execute("file.new", &json!({})).unwrap();
            s.execute("swatch.new", &json!({"name": "Ink", "color": "#008080"})).unwrap();
        }
        let b = s.doc().unwrap().uid;
        s.execute("document.activate", &json!({"index": 0})).unwrap();
        s.execute("swatch.edit", &json!({"name": "Ink", "newName": "Earlier"})).unwrap();
        s.execute("swatch.edit", &json!({"name": "Earlier", "newName": "Ink"})).unwrap();
        let earlier = s.swatch_renames.clone();
        let mut commands = vec![
            json!({"command": "swatch.edit", "params": {"name": "Ink", "newName": "Discarded"}}),
            json!({"command": "document.activate", "params": {"index": 1}}),
            json!({"command": "swatch.edit", "params": {"name": "Ink", "newName": "Brand"}}),
        ];
        if fail {
            commands.push(json!({"command": "unknown.review"}));
        }
        assert_eq!(s.execute("command.batch", &json!({"inside": 0, "discard": true, "commands": commands})).is_err(), fail);
        assert!(s.docs[0].doc.swatch("Ink").is_some());
        assert_eq!(s.docs[1].doc.swatch("Brand").is_some(), !fail);
        let mut expected = earlier;
        if !fail {
            expected.push((b, "Ink".into(), "Brand".into()));
        }
        assert_eq!(s.take_swatch_renames(), expected);
    }
}

/// An allocator may reuse a removed shape's ID for text, which must not trigger the shape panel.
#[test]
fn review_discard_does_not_report_reused_shape_ids() {
    for mode in ["keep", "undo", "redo", "redraw"] {
        for fail in [false, true] {
            let mut s = Session::new();
            for _ in 0..2 {
                s.execute("file.new", &json!({})).unwrap();
            }
            // Undo must be enabled before the batch settles its drawing interaction.
            // A layer rename records history without consuming a node ID.
            let layer = s.doc().unwrap().doc.layers[0].id;
            s.execute("layer.setProps", &json!({"id": layer.0, "name": "History before drawing"})).unwrap();
            s.execute("document.activate", &json!({"index": 0})).unwrap();
            s.take_shape_drawn();
            let mut commands = vec![
                json!({"command": "document.activate", "params": {"index": 1}}),
                json!({"command": "shape.rectangle", "params": {"x": 10, "y": 20, "width": 30, "height": 40}}),
            ];
            if mode != "keep" {
                commands.push(json!({"command": "edit.undo"}));
                if mode == "undo" {
                    commands.push(json!({"command": "text.create", "params": {"x": 10, "y": 20, "text": "Replacement"}}));
                } else if mode == "redraw" {
                    commands.push(json!({"command": "shape.ellipse", "params": {"x": 10, "y": 20, "width": 30, "height": 40}}));
                } else {
                    commands.push(json!({"command": "edit.redo"}));
                }
            }
            if fail {
                commands.push(json!({"command": "unknown.review"}));
            }
            let result = s.execute("command.batch", &json!({"inside": 0, "discard": true, "commands": commands}));
            assert_eq!(result.is_err(), fail, "mode {mode}, fail {fail}: {result:?}");
            if matches!(mode, "undo" | "redraw") && !fail {
                let results = result.unwrap()["results"].clone();
                assert_eq!(results[1]["id"], results[3]["id"], "the replacement reuses the undone shape's allocation");
            }
            assert_eq!(s.take_shape_drawn(), mode != "undo" && !fail, "mode {mode}, fail {fail}");
        }
    }
}

/// A batch deletion joins its interaction; Undo does not create a separate deletion history step.
#[test]
fn review_discard_shape_notification_matches_history_after_deletion() {
    for delete in ["edit.clear", "edit.cut"] {
        for (restore, history, retained) in [
            ("keep", &[][..], true),
            ("deleted", &[][..], false),
            ("undo", &["edit.undo"][..], false),
            ("redo", &["edit.undo", "edit.redo"][..], false),
            ("undo-again", &["edit.undo", "edit.redo", "edit.undo"][..], false),
        ] {
            for fail in [false, true] {
                let mut s = Session::new();
                for _ in 0..2 {
                    s.execute("file.new", &json!({})).unwrap();
                }
                // Enable Undo before the batch settles its drawing, without consuming a node ID.
                let layer = s.doc().unwrap().doc.layers[0].id;
                s.execute("layer.setProps", &json!({"id": layer.0, "name": "History before drawing"})).unwrap();
                s.execute("document.activate", &json!({"index": 0})).unwrap();
                s.take_shape_drawn();
                let mut commands = vec![
                    json!({"command": "document.activate", "params": {"index": 1}}),
                    json!({"command": "shape.rectangle", "params": {"x": 10, "y": 20, "width": 30, "height": 40}}),
                    json!({"command": "edit.undo"}),
                    json!({"command": "edit.redo"}),
                ];
                if restore != "keep" {
                    commands.push(json!({"command": delete}));
                }
                for command in history {
                    commands.push(json!({"command": command}));
                }
                if fail {
                    commands.push(json!({"command": "unknown.review"}));
                }
                let result = s.execute("command.batch", &json!({"inside": 0, "discard": true, "commands": commands}));
                assert_eq!(result.is_err(), fail, "delete {delete}, restore {restore}, fail {fail}: {result:?}");
                let retained = retained && !fail;
                if let Ok(result) = result {
                    let drawn = NodeId(result["results"][1]["id"].as_u64().unwrap());
                    assert_eq!(s.docs[1].doc.node(drawn).is_some(), retained, "delete {delete}, restore {restore}: {result:?}");
                } else {
                    assert!(s.docs[1].doc.layers[0].children().unwrap().is_empty(), "a failed batch rolls back the drawing");
                }
                assert_eq!(s.take_shape_drawn(), retained, "delete {delete}, restore {restore}, fail {fail}");
            }
        }
    }
}

/// Returning to the original content must not attach final paints to an earlier color-mode step.
#[test]
fn review_noop_batch_keeps_earlier_redo_paints() {
    for edit in [false, true] {
        for fail in [false, true] {
            let mut s = Session::new();
            s.execute("file.new", &json!({})).unwrap();
            s.execute("paint.setFill", &json!({"color": "#ff0000", "keepModel": true})).unwrap();
            s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
            let earlier = s.paint.fill.clone();
            let history = s.doc().unwrap().history.undo.len();
            let mut commands = vec![
                json!({"command": "file.documentColorMode", "params": {"mode": "rgb", "convert": false}}),
                json!({"command": "file.documentColorMode", "params": {"mode": "cmyk", "convert": false}}),
                json!({"command": "paint.setFill", "params": {"color": "#3366cc", "keepModel": true, "defaultsOnly": true}}),
            ];
            if edit {
                commands.push(json!({"command": "shape.rectangle", "params": {"x": 10, "y": 20, "width": 30, "height": 40}}));
            }
            if fail {
                commands.push(json!({"command": "unknown.review"}));
            }
            assert_eq!(s.execute("command.batch", &json!({"inside": 0, "commands": commands})).is_err(), fail);
            assert_eq!(s.doc().unwrap().history.undo.len(), history + usize::from(edit && !fail));
            let expected = if edit && !fail { s.paint.fill.clone() } else { earlier };
            s.execute("edit.undo", &json!({})).unwrap();
            s.execute("edit.redo", &json!({})).unwrap();
            assert_eq!(s.paint.fill, expected);
        }
    }
}

/// keepPreviewPaint uses the converted preview, while inside edits are compared to their own input.
#[test]
fn review_discard_keeps_preview_paint_before_inside_reset() {
    for change in [false, true] {
        for fail in [false, true] {
            let mut s = Session::new();
            s.execute("file.new", &json!({})).unwrap();
            s.execute("paint.setFill", &json!({"color": "#ff0000", "keepModel": true})).unwrap();
            let before = s.paint.fill.clone();
            let mut commands = vec![json!({"command": "file.documentColorMode", "params": {"mode": "cmyk"}}), json!({"command": "document.info"})];
            if change {
                commands.push(json!({"command": "paint.setFill", "params": {"color": "#3366cc", "keepModel": true, "defaultsOnly": true}}));
            }
            if fail {
                commands.push(json!({"command": "unknown.review"}));
            }
            assert_eq!(
                s.execute(
                    "command.batch",
                    &json!({"inside": 1, "discard": true, "keepPreviewPaint": true, "preservePaint": true, "commands": commands})
                )
                .is_err(),
                fail
            );
            if fail {
                assert_eq!(s.paint.fill, before);
            } else {
                assert_eq!(matches!(s.paint.fill.color(), Some(vectorcraft_color::Color::Cmyk { .. })), !change);
            }
        }
    }
}

/// Direct previews with inherited appearance give inside drawing the live RGB defaults.
#[test]
fn review_direct_preview_keeps_inherited_paints_until_inside_draw() {
    for basic in [false, true] {
        for cancel in [false, true] {
            let (mut s, _, _) = two_squares(true);
            s.prefs.new_art_basic = basic;
            s.begin_interaction("Color Mode").unwrap();
            s.preview("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
            s.execute("shape.rectangle", &json!({"x": 50, "y": 70, "width": 30, "height": 40})).unwrap();
            if cancel {
                s.cancel_interaction().unwrap();
            } else {
                s.commit_interaction().unwrap();
            }
            let mut replayed = Session::new();
            replayed.prefs.new_art_basic = basic;
            replay_from(&s, 0, &mut replayed);
            assert_eq!(s.doc().unwrap().doc, replayed.doc().unwrap().doc);
        }
    }
}

/// API cancellation writes the same one End as the command; unrecorded scopes are still pruned.
fn group_cancel_api_and_independent_scope_replay(direct: bool, scope: bool) {
    let (mut s, _, _) = two_squares(true);
    s.execute("file.new", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 20, "width": 30, "height": 40})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": 35, "dy": 10})).unwrap();
    if scope {
        s.execute("document.activate", &json!({"index": 1})).unwrap();
        let _scope = s.begin_undo_scope().unwrap();
        s.execute("object.move", &json!({"dx": 45, "dy": 10})).unwrap();
        s.execute("document.activate", &json!({"index": 0})).unwrap();
    }
    s.begin_interaction("Rotate").unwrap();
    s.preview("object.rotate", &json!({"angle": 30})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.cancel_interaction().unwrap();
    if direct {
        s.end_undo_group(true);
    } else {
        s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    }
    assert_eq!(s.journal.iter().filter(|(id, _)| id == "edit.undoGroup.end").count(), 1);
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    for (live, replay) in s.docs.iter().zip(&replayed.docs) {
        assert_eq!(live.doc, replay.doc, "direct {direct}, scope {scope}");
        assert!(replay.undo_group.is_none());
    }
    assert_eq!(s.clipboard.nodes, replayed.clipboard.nodes);
}

#[test]
fn review_group_cancel_api_replays() {
    for direct in [false, true] {
        group_cancel_api_and_independent_scope_replay(direct, false);
    }
}

#[test]
fn review_group_cancel_independent_scope_replays() {
    for direct in [false, true] {
        group_cancel_api_and_independent_scope_replay(direct, true);
    }
}

/// Retained rename events obey the queue bound, and a failed batch restores earlier events.
#[test]
fn review_discard_rename_queue_bound() {
    for count in [1, MAX_SWATCH_RENAMES + 1] {
        for fail in [false, true] {
            let mut s = Session::new();
            s.execute("file.new", &json!({})).unwrap();
            s.execute("swatch.new", &json!({"name": "Before", "color": "#008080"})).unwrap();
            s.execute("swatch.edit", &json!({"name": "Before", "newName": "Earlier"})).unwrap();
            let earlier = s.swatch_renames.clone();
            s.execute("file.new", &json!({})).unwrap();
            let uid = s.doc().unwrap().uid;
            s.execute("swatch.new", &json!({"name": "Ink 0", "color": "#008080"})).unwrap();
            s.execute("document.activate", &json!({"index": 0})).unwrap();
            let mut commands = vec![json!({"command": "document.activate", "params": {"index": 1}})];
            let mut expected = earlier.clone();
            for i in 0..count {
                let (from, to) = (format!("Ink {i}"), format!("Ink {}", i + 1));
                commands.push(json!({"command": "swatch.edit", "params": {"name": from, "newName": to}}));
                expected.push((uid, from, to));
            }
            // Discarded renames must not evict the retained tab's events.
            commands.push(json!({"command": "document.activate", "params": {"index": 0}}));
            let mut from = "Earlier".to_string();
            for i in 0..count {
                let to = format!("Discarded {i}");
                commands.push(json!({"command": "swatch.edit", "params": {"name": from, "newName": to}}));
                from = to;
            }
            if fail {
                commands.push(json!({"command": "unknown.review"}));
            }
            assert_eq!(s.execute("command.batch", &json!({"inside": 0, "discard": true, "commands": commands})).is_err(), fail);
            if fail {
                expected = earlier;
            } else if expected.len() > MAX_SWATCH_RENAMES {
                expected.drain(..expected.len() - MAX_SWATCH_RENAMES);
            }
            assert_eq!(s.take_swatch_renames(), expected);
        }
    }
}

/// Revert can replace a drawn shape with saved text bearing the same node ID.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn review_discard_shape_notification_after_revert() {
    for revert in [false, true] {
        for fail in [false, true] {
            let dir = vectorcraft_testkit::TempDir::new("discard-shape-lifetime");
            let mut s = Session::new();
            s.execute("file.new", &json!({})).unwrap();
            s.execute("file.new", &json!({})).unwrap();
            let text = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Saved text"})).unwrap()["id"].clone();
            s.execute("document.save", &json!({"path": dir.join("text.vectorcraft"), "modified": null})).unwrap();
            s.execute("edit.undo", &json!({})).unwrap();
            s.execute("document.activate", &json!({"index": 0})).unwrap();
            s.take_shape_drawn();
            let mut commands = vec![
                json!({"command": "document.activate", "params": {"index": 1}}),
                json!({"command": "shape.rectangle", "params": {"x": 10, "y": 20, "width": 30, "height": 40}}),
            ];
            if revert {
                commands.push(json!({"command": "file.revert"}));
            }
            if fail {
                commands.push(json!({"command": "unknown.review"}));
            }
            let result = s.execute("command.batch", &json!({"inside": 0, "discard": true, "commands": commands}));
            assert_eq!(result.is_err(), fail);
            if !fail {
                assert_eq!(result.unwrap()["results"][1]["id"], text, "the shape occupies the saved text's allocation");
            }
            assert_eq!(s.take_shape_drawn(), !revert && !fail);
        }
    }
}

/// Node lookups for drawing `count` shapes with selection-only steps between them.
fn review_shape_batch_lookups(mode: &str, count: usize) -> u64 {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    if mode == "discard" {
        s.execute("file.new", &json!({})).unwrap();
        s.execute("document.activate", &json!({"index": 0})).unwrap();
    }
    s.take_shape_drawn();
    let mut commands = Vec::new();
    if mode == "discard" {
        commands.push(json!({"command": "document.activate", "params": {"index": 1}}));
    }
    for i in 0..count {
        commands.push(json!({"command": "shape.rectangle", "params": {"x": i, "y": 10, "width": 20, "height": 30}}));
        commands.push(json!({"command": "select.none"}));
    }
    let mut params = json!({"commands": commands});
    if mode == "discard" {
        params["discard"] = json!(true);
        params["inside"] = json!(0);
    }
    let before = vectorcraft_doc::path_lookups();
    if mode == "preview" {
        s.begin_interaction("Shapes").unwrap();
        s.preview("command.batch", &params).unwrap();
    } else {
        s.execute("command.batch", &params).unwrap();
    }
    let lookups = vectorcraft_doc::path_lookups() - before;
    assert_eq!(objects(&s), count, "the drawn art survives in the active tab");
    assert_eq!(s.take_shape_drawn(), mode != "preview", "only accepted art notifies");
    if mode == "preview" {
        s.cancel_interaction().unwrap();
        assert_eq!(objects(&s), 0, "cancel restores the document");
    }
    lookups
}

/// Ordinary batches do not need to follow shape allocations through each later step.
#[test]
fn review_ordinary_shape_batch_lookups_scale_with_drawings() {
    let small = review_shape_batch_lookups("ordinary", 128);
    let large = review_shape_batch_lookups("ordinary", 256);
    assert!(large <= small * 5 / 2, "doubling drawings took {small} then {large} lookups");
}

/// Preview batches do not consume shape notifications until the preview is committed.
#[test]
fn review_preview_shape_batch_lookups_scale_with_drawings() {
    let small = review_shape_batch_lookups("preview", 128);
    let large = review_shape_batch_lookups("preview", 256);
    assert!(large <= small * 5 / 2, "doubling drawings took {small} then {large} lookups");
}

/// Discard batches follow allocations only across steps that can remove or replace them.
#[test]
fn review_discard_shape_batch_lookups_scale_with_drawings() {
    let small = review_shape_batch_lookups("discard", 128);
    let large = review_shape_batch_lookups("discard", 256);
    assert!(large <= small * 5 / 2, "doubling drawings took {small} then {large} lookups");
}

/// A perspective drawing notifies only while its tab and the successful batch survive.
#[test]
fn review_discard_shape_notification_retires_closed_tabs() {
    for close in [false, true] {
        for fail in [false, true] {
            let mut s = Session::new();
            for _ in 0..2 {
                s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
            }
            s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
            s.execute("document.activate", &json!({"index": 0})).unwrap();
            s.take_shape_drawn();
            let mut commands = vec![
                json!({"command": "document.activate", "params": {"index": 1}}),
                json!({"command": "perspective.draw", "params": {"command": "shape.rectangle", "plane": "left",
                    "params": {"x": 300, "y": 320, "width": 50, "height": 80}}}),
            ];
            if close {
                commands.push(json!({"command": "file.close", "params": {"index": 1}}));
            }
            if fail {
                commands.push(json!({"command": "unknown.review"}));
            }
            let result = s.execute("command.batch", &json!({"inside": 0, "discard": true, "commands": commands}));
            assert_eq!(result.is_err(), fail, "close {close}, fail {fail}: {result:?}");
            assert_eq!(s.take_shape_drawn(), !close && !fail, "only retained drawings notify");
            assert_eq!(s.docs.len(), if close && !fail { 1 } else { 2 }, "failure restores the closed tab");
            let art: usize = s.docs.iter().map(|st| st.doc.layers[0].children().unwrap().len()).sum();
            assert_eq!(art, usize::from(!close && !fail), "notification matches retained art");
        }
    }
}
