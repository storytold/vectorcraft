//! Cmd/Ctrl pressed during a selection tool's drag suspends snapping; the Cmd/Ctrl that lends a
//! selection tool for the gesture does not.

use serde_json::{Value, json};
use vectorcraft_doc::NodeId;
use vectorcraft_engine::{Session, ViewInfo};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

fn run(s: &mut Session, command: &str, params: Value) -> Value {
    s.execute(command, &params).unwrap()
}

fn pointer(s: &mut Session, kind: PointerKind, x: f64, mods: Mods) {
    s.pointer(&PointerEvent::new(kind, x, 150.0).with_mods(mods), ViewInfo::default()).unwrap();
}

/// The left edge of the square's first anchor.
fn left(s: &Session, id: NodeId) -> f64 {
    s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors[0].p.x
}

/// A square (100, 100)–(200, 200), selected, and a vertical ruler guide at x 173.4, with
/// `tool` chosen.
fn session(tool: &str) -> (Session, NodeId) {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 900, "height": 700}));
    let id = run(
        &mut s,
        "path.create",
        json!({"anchors": [{"x": 100, "y": 100}, {"x": 200, "y": 100}, {"x": 200, "y": 200}, {"x": 100, "y": 200}], "closed": true}),
    );
    let id = NodeId(id["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "guide.add", json!({"pos": 173.4, "vertical": true}));
    s.select_tool(tool, ViewInfo::default()).unwrap();
    (s, id)
}

/// With Direct Selection chosen, Cmd/Ctrl held for the press lends the Selection tool for the
/// move. While that Cmd/Ctrl stays down the move snaps: the point pressed lands on the guide.
/// Let go and pressed again during the drag, it suspends snapping.
#[test]
fn the_cmd_that_lends_the_selection_tool_keeps_the_move_snapping() {
    let (mut s, id) = session("directSelection");
    let cmd = Mods { cmd: true, ..Mods::default() };
    pointer(&mut s, PointerKind::Down, 150.0, cmd);
    assert_eq!(s.tool_id(), "selection", "Cmd/Ctrl lends the Selection tool");
    pointer(&mut s, PointerKind::Drag, 172.0, cmd);
    assert!((left(&s, id) - 123.4).abs() < 1e-9, "onto the guide: {}", left(&s, id));
    pointer(&mut s, PointerKind::Drag, 172.0, Mods::default());
    pointer(&mut s, PointerKind::Drag, 172.0, cmd);
    assert!((left(&s, id) - 122.0).abs() < 1e-9, "Cmd/Ctrl pressed again: {}", left(&s, id));
    pointer(&mut s, PointerKind::Up, 172.0, cmd);
}

/// With the Selection tool chosen, Cmd/Ctrl pressed during a move suspends snapping.
#[test]
fn cmd_pressed_during_a_selection_move_suspends_snapping() {
    let (mut s, id) = session("selection");
    pointer(&mut s, PointerKind::Down, 150.0, Mods::default());
    pointer(&mut s, PointerKind::Drag, 172.0, Mods { cmd: true, ..Mods::default() });
    assert!((left(&s, id) - 122.0).abs() < 1e-9, "follows the pointer: {}", left(&s, id));
    pointer(&mut s, PointerKind::Drag, 172.0, Mods::default());
    assert!((left(&s, id) - 123.4).abs() < 1e-9, "onto the guide: {}", left(&s, id));
    pointer(&mut s, PointerKind::Up, 172.0, Mods::default());
}
