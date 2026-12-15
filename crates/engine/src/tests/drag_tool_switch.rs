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
