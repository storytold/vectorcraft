//! Choosing another tool while the button is held: the drag in progress is canceled, so that the
//! next tool's drag starts from a document without it and takes nothing over.

use serde_json::json;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn send(s: &mut Session, kind: PointerKind, x: f64, y: f64) {
    s.pointer(&PointerEvent::new(kind, x, y), ViewInfo::default()).unwrap();
}

/// Press and drag with the active tool, leaving the button held.
fn hold(s: &mut Session) {
    send(s, PointerKind::Down, 100.0, 100.0);
    send(s, PointerKind::Drag, 150.0, 130.0);
    send(s, PointerKind::Drag, 200.0, 180.0);
}

fn labels(s: &Session) -> Vec<String> {
    s.doc().unwrap().history.undo.iter().map(|e| e.label.clone()).collect()
}

fn drawing(s: &Session) -> Vec<std::sync::Arc<vectorcraft_doc::Node>> {
    s.doc().unwrap().doc.layers.clone()
}

#[test]
fn a_shape_drag_interrupted_by_another_tool_is_canceled() {
    let v = ViewInfo::default();
    for tool in ["rectangle", "roundedRectangle", "ellipse", "polygon", "star", "lineSegment", "arc", "spiral", "rectangularGrid", "polarGrid"] {
        let mut s = session();
        let before = drawing(&s);
        s.select_tool(tool, v).unwrap();
        hold(&mut s);
        assert!(s.in_interaction(), "{tool}: the drag previews a shape");
        s.select_tool("selection", v).unwrap();
        assert!(!s.in_interaction(), "{tool}: the switch ends the drag");
        assert_eq!(drawing(&s), before, "{tool}: the shape goes");
        send(&mut s, PointerKind::Drag, 260.0, 220.0);
        send(&mut s, PointerKind::Up, 260.0, 220.0);
        assert_eq!((drawing(&s), labels(&s)), (before, vec![]), "{tool}: the release adds nothing");
    }
}

/// The next shape is a step of its own, and its drag takes back nothing but itself.
#[test]
fn the_next_shape_after_an_interrupted_one_is_its_own_step() {
    let v = ViewInfo::default();
    let mut s = session();
    s.select_tool("rectangle", v).unwrap();
    hold(&mut s);
    s.select_tool("ellipse", v).unwrap();
    send(&mut s, PointerKind::Up, 200.0, 180.0);
    send(&mut s, PointerKind::Down, 400.0, 300.0);
    send(&mut s, PointerKind::Drag, 500.0, 400.0);
    send(&mut s, PointerKind::Up, 500.0, 400.0);
    assert_eq!(labels(&s), ["Ellipse"]);
    assert_eq!(s.doc().unwrap().selection.objects.len(), 1);
}

/// A command that another panel or an automation client ran during the drag is a step of its own,
/// which stays.
#[test]
fn a_command_run_during_an_interrupted_drag_stays() {
    let v = ViewInfo::default();
    let mut s = session();
    let before = drawing(&s);
    s.select_tool("star", v).unwrap();
    hold(&mut s);
    s.execute("layer.new", &json!({})).unwrap();
    s.select_tool("ellipse", v).unwrap();
    assert!(!s.in_interaction());
    assert_eq!(drawing(&s).len(), before.len() + 1, "a command run during the drag keeps its edit");
    assert!(drawing(&s).iter().all(|l| l.children().is_none_or(Vec::is_empty)), "the star goes");
}

/// A move with a selection tool, and one with the tool Cmd/Ctrl lends, go back too.
#[test]
fn a_move_interrupted_by_another_tool_goes_back() {
    let v = ViewInfo::default();
    for (tool, cmd) in [("selection", false), ("directSelection", false), ("groupSelection", false), ("pen", true)] {
        let mut s = session();
        s.execute("shape.rectangle", &json!({"x": 80, "y": 80, "width": 60, "height": 60})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        let (before, steps) = (drawing(&s), labels(&s));
        s.select_tool(tool, v).unwrap();
        let mods = Mods { cmd, ..Mods::default() };
        for (kind, x) in [(PointerKind::Down, 100.0), (PointerKind::Drag, 150.0), (PointerKind::Drag, 200.0)] {
            s.pointer(&PointerEvent::new(kind, x, 100.0).with_mods(mods), v).unwrap();
        }
        assert!(s.in_interaction(), "{tool}: the drag moves the rectangle");
        s.select_tool("ellipse", v).unwrap();
        assert!(!s.in_interaction(), "{tool}: the switch ends the drag");
        send(&mut s, PointerKind::Up, 200.0, 100.0);
        assert_eq!((drawing(&s), labels(&s)), (before, steps), "{tool}");
    }
}

/// A session with a red square from 80 to 140, and `tool` chosen.
fn with_square(tool: &str) -> Session {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 80, "y": 80, "width": 60, "height": 60})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.select_tool(tool, ViewInfo::default()).unwrap();
    s
}

/// Press on the square, with Cmd when `cmd`, and drag it 100 to the right with no release.
fn drag_square(s: &mut Session, cmd: bool) {
    let mods = Mods { cmd, ..Mods::default() };
    for (kind, x) in [(PointerKind::Down, 100.0), (PointerKind::Drag, 150.0), (PointerKind::Drag, 200.0)] {
        s.pointer(&PointerEvent::new(kind, x, 100.0).with_mods(mods), ViewInfo::default()).unwrap();
    }
}

/// The release of a drag can be lost: the next event is a move with no button held. Choosing
/// another tool then takes the drag back, as it does while the button is held.
#[test]
fn a_drag_whose_release_never_came_goes_back_with_another_tool() {
    let v = ViewInfo::default();
    for (tool, cmd) in [("selection", false), ("directSelection", false), ("groupSelection", false), ("rectangle", false), ("pen", true)] {
        let mut s = with_square(tool);
        let (before, steps) = (drawing(&s), labels(&s));
        drag_square(&mut s, cmd);
        send(&mut s, PointerKind::Move, 300.0, 300.0);
        assert!(!s.pointer_held() && s.in_interaction(), "{tool}: the drag is open with the button up");
        s.select_tool("ellipse", v).unwrap();
        assert!(!s.in_interaction(), "{tool}: the switch ends the drag");
        assert_eq!((drawing(&s), labels(&s)), (before, steps), "{tool}");
    }
}

/// A second press after a lost release, a click on nothing, leaves the drag before it as one undo
/// step, and the tool Cmd lent the drag from is back. So does a double-click in place of the press.
#[test]
fn a_press_after_a_lost_release_keeps_the_drag_as_one_step() {
    for (tool, cmd) in [("selection", false), ("directSelection", false), ("groupSelection", false), ("pen", true)] {
        let mut s = with_square(tool);
        let (before, mut steps) = (drawing(&s), labels(&s));
        drag_square(&mut s, cmd);
        let dragged = drawing(&s);
        send(&mut s, PointerKind::Down, 500.0, 400.0);
        send(&mut s, PointerKind::Up, 500.0, 400.0);
        steps.push("Move".into());
        assert!(!s.in_interaction(), "{tool}: the release ends the drag");
        assert_eq!((drawing(&s), labels(&s), s.tool_id()), (dragged, steps, tool), "{tool}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(drawing(&s), before, "{tool}: one Undo takes the drag back");
    }
    for (tool, cmd) in [("selection", false), ("pen", true)] {
        let mut s = with_square(tool);
        let mut steps = labels(&s);
        drag_square(&mut s, cmd);
        let dragged = drawing(&s);
        send(&mut s, PointerKind::Move, 300.0, 300.0);
        send(&mut s, PointerKind::DoubleClick, 500.0, 400.0);
        send(&mut s, PointerKind::Up, 500.0, 400.0);
        steps.push("Move".into());
        assert!(!s.in_interaction(), "{tool}: the double-click ends the drag");
        assert_eq!((drawing(&s), labels(&s), s.tool_id()), (dragged, steps, tool), "{tool}");
    }
}

/// With Real-time Drawing off, a drag moves its art only when it is kept: the click after a lost
/// release keeps it before it deselects.
#[test]
fn a_press_after_a_lost_release_keeps_a_drag_not_drawn_yet() {
    for (tool, cmd) in [("selection", false), ("pen", true)] {
        let mut s = with_square(tool);
        s.prefs.real_time_drawing = false;
        let (before, mut steps) = (drawing(&s), labels(&s));
        drag_square(&mut s, cmd);
        assert_eq!(drawing(&s), before, "{tool}: the drag is not drawn yet");
        send(&mut s, PointerKind::Down, 500.0, 400.0);
        send(&mut s, PointerKind::Up, 500.0, 400.0);
        steps.push("Move".into());
        assert_ne!(drawing(&s), before, "{tool}: the square moved");
        assert_eq!(labels(&s), steps, "{tool}");
        assert!(s.doc().unwrap().selection.is_empty(), "{tool}: the click deselects");
    }
}

/// A press after a lost release that picks or drags another object leaves the first drag its own
/// undo step, with Real-time Drawing on or off.
#[test]
fn a_drag_of_another_object_after_a_lost_release_is_its_own_step() {
    for real_time in [true, false] {
        let mut s = session();
        s.prefs.real_time_drawing = real_time;
        let mut square = |x: f64| {
            let r = s.execute("shape.rectangle", &json!({"x": x, "y": 80, "width": 60, "height": 60})).unwrap();
            s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
            vectorcraft_doc::NodeId(r["id"].as_u64().unwrap())
        };
        let (second, first) = (square(480.0), square(80.0));
        let left = |s: &Session, id| s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0;
        s.select_tool("selection", ViewInfo::default()).unwrap();
        let mut steps = labels(&s);
        drag_square(&mut s, false);
        for (kind, x) in [(PointerKind::Down, 500.0), (PointerKind::Drag, 550.0), (PointerKind::Drag, 600.0), (PointerKind::Up, 600.0)] {
            send(&mut s, kind, x, 100.0);
        }
        steps.extend(["Move".into(), "Move".into()]);
        assert_eq!(labels(&s), steps, "real time {real_time}");
        assert!(left(&s, first) > 80.0 && left(&s, second) > 480.0, "real time {real_time}: both squares moved");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(left(&s, first) > 80.0, "real time {real_time}: Undo leaves the first move");
        assert_eq!(left(&s, second), 480.0, "real time {real_time}");
    }
}

/// A Cmd-click with a selection tool in hand lends another one, and keeps the drag before it as
/// any other press does.
#[test]
fn a_cmd_click_after_a_lost_release_keeps_a_move() {
    let v = ViewInfo::default();
    let mut s = with_square("selection");
    let mut steps = labels(&s);
    drag_square(&mut s, false);
    let dragged = drawing(&s);
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 500.0, 400.0).with_mods(Mods { cmd: true, ..Mods::default() }), v).unwrap();
    }
    steps.push("Move".into());
    assert!(!s.in_interaction() && !s.tool_busy(), "the drag is over");
    assert_eq!((drawing(&s), labels(&s), s.tool_id()), (dragged, steps, "selection"));
}

/// A click on a frame's out port loads the pointer with its text, which leaves the Selection tool
/// busy. The drag before that click is still kept as its own step, and choosing another tool only
/// drops the loaded text.
#[test]
fn a_click_on_a_port_after_a_lost_release_keeps_the_drag() {
    let v = ViewInfo::default();
    let mut s = session();
    let text = "Words that fill more than the frame holds. ".repeat(20);
    let r = s.execute("text.create", &json!({"x": 50, "y": 50, "text": text, "size": 20, "area": {"width": 100, "height": 40}})).unwrap();
    let id = vectorcraft_doc::NodeId(r["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.select_tool("selection", v).unwrap();
    let mut steps = labels(&s);
    for (kind, x) in [(PointerKind::Down, 70.0), (PointerKind::Drag, 120.0), (PointerKind::Drag, 170.0)] {
        send(&mut s, kind, x, 62.0);
    }
    assert!(s.in_interaction(), "the drag moves the frame");
    let dragged = drawing(&s);
    let frame = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        send(&mut s, kind, frame.x1, frame.y1 - vectorcraft_tools::text::PORT_RISE_PX);
    }
    assert!(s.tool_busy(), "the click loads the text");
    s.select_tool("ellipse", v).unwrap();
    steps.push("Move".into());
    assert!(!s.in_interaction());
    assert_eq!((drawing(&s), labels(&s)), (dragged, steps));
}

/// The Flare tool places the rings with the click after its center drag. A second center drag in
/// place of the lost release leaves that click its rings, and all of it is one step.
#[test]
fn a_flare_goes_on_after_a_lost_release() {
    let v = ViewInfo::default();
    let mut s = session();
    s.select_tool("flare", v).unwrap();
    let steps = labels(&s).len();
    hold(&mut s);
    send(&mut s, PointerKind::Move, 500.0, 100.0);
    send(&mut s, PointerKind::Down, 500.0, 100.0);
    send(&mut s, PointerKind::Drag, 540.0, 100.0);
    send(&mut s, PointerKind::Up, 540.0, 100.0);
    assert!(s.in_interaction() && s.tool_busy(), "the rings are still to place");
    send(&mut s, PointerKind::Move, 600.0, 300.0);
    send(&mut s, PointerKind::Down, 600.0, 300.0);
    send(&mut s, PointerKind::Up, 600.0, 300.0);
    assert!(!s.in_interaction() && !s.tool_busy());
    assert_eq!(labels(&s).len(), steps + 1);
}

/// A Cmd-click lends a selection tool, so the tool in hand never sees it: its own drag whose
/// release never came goes back at the press, and its next drag begins anew.
#[test]
fn a_cmd_click_after_a_lost_release_leaves_the_tool_ready() {
    let v = ViewInfo::default();
    for tool in ["flare", "rectangle"] {
        let mut s = session();
        s.select_tool(tool, v).unwrap();
        let (before, steps) = (drawing(&s), labels(&s));
        hold(&mut s);
        send(&mut s, PointerKind::Move, 500.0, 400.0);
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, 500.0, 400.0).with_mods(Mods { cmd: true, ..Mods::default() }), v).unwrap();
        }
        assert!(!s.in_interaction() && !s.tool_busy(), "{tool}: the drag is over");
        assert_eq!((drawing(&s), labels(&s), s.tool_id()), (before, steps, tool), "{tool}");
        hold(&mut s);
        assert!(s.in_interaction(), "{tool}: the next drag previews its own shape");
    }
}

/// The options the arrow keys changed during a drag whose release never came go back with it, also
/// after another press.
#[test]
fn a_press_after_a_lost_release_puts_the_first_options_back() {
    let v = ViewInfo::default();
    let mut s = session();
    s.select_tool("star", v).unwrap();
    let before = s.tool_options();
    hold(&mut s);
    s.tool_key(vectorcraft_tools::ToolKey::Up, Mods::default(), v).unwrap();
    assert_ne!(s.tool_options()["points"], before["points"], "Up changes the option");
    send(&mut s, PointerKind::Move, 500.0, 400.0);
    send(&mut s, PointerKind::Down, 500.0, 400.0);
    s.select_tool("selection", v).unwrap();
    s.select_tool("star", v).unwrap();
    assert_eq!(s.tool_options(), before);
}

/// Another tool chosen while a second press after a lost release is held takes the drag back, and a
/// move after that press does not change that.
#[test]
fn a_press_after_a_lost_release_goes_back_with_another_tool() {
    let mut s = with_square("pen");
    let (before, steps) = (drawing(&s), labels(&s));
    drag_square(&mut s, true);
    send(&mut s, PointerKind::Down, 500.0, 400.0);
    send(&mut s, PointerKind::Move, 510.0, 400.0);
    s.select_tool("ellipse", ViewInfo::default()).unwrap();
    assert!(!s.in_interaction());
    assert_eq!((drawing(&s), labels(&s)), (before, steps));
}

/// Typing begun after a press in the type whose release never came goes on through the next press
/// there: it stays one step.
#[test]
fn typing_goes_on_through_a_press_after_a_lost_release() {
    let v = ViewInfo::default();
    let mut s = session();
    s.prefs.placeholder_text = false;
    s.execute("text.create", &json!({"x": 100, "y": 100, "text": "XYZ", "size": 20})).unwrap();
    s.select_tool("type", v).unwrap();
    let mut steps = labels(&s);
    send(&mut s, PointerKind::Down, 101.0, 95.0);
    s.tool_text("a", v).unwrap();
    assert!(s.typing_in_progress());
    send(&mut s, PointerKind::Down, 101.0, 95.0);
    send(&mut s, PointerKind::Up, 101.0, 95.0);
    assert!(s.typing_in_progress(), "the press only moves the caret");
    s.tool_text("b", v).unwrap();
    s.select_tool("selection", v).unwrap();
    steps.push("Typing".into());
    assert_eq!(labels(&s), steps);
}

/// The options the arrow keys changed during the canceled drag go back with it, and an option set
/// with `tool.setOption` during the drag stays.
#[test]
fn an_interrupted_drag_puts_its_options_back() {
    let v = ViewInfo::default();
    for (tool, key) in [("polygon", "sides"), ("star", "points"), ("spiral", "segments")] {
        let mut s = session();
        s.select_tool(tool, v).unwrap();
        let before = s.tool_options();
        hold(&mut s);
        s.tool_key(vectorcraft_tools::ToolKey::Up, Mods::default(), v).unwrap();
        assert_ne!(s.tool_options()[key], before[key], "{tool}: Up changes the option");
        s.select_tool("selection", v).unwrap();
        s.select_tool(tool, v).unwrap();
        assert_eq!(s.tool_options(), before, "{tool}");
        hold(&mut s);
        s.set_tool_option_cmd(&json!({"key": key, "value": 12})).unwrap();
        s.select_tool("selection", v).unwrap();
        s.select_tool(tool, v).unwrap();
        assert_eq!(s.tool_options()[key], json!(12), "{tool}: an option set during the drag");
    }
}

/// A freehand stroke keeps what was drawn when the tool changes, as before.
#[test]
fn an_interrupted_freehand_stroke_is_kept() {
    let v = ViewInfo::default();
    let mut s = session();
    s.select_tool("pencil", v).unwrap();
    hold(&mut s);
    s.select_tool("selection", v).unwrap();
    assert!(!s.in_interaction());
    assert_eq!(labels(&s).len(), 1);
}
