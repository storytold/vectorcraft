//! Ctrl+wheel over the canvas with the Quick Pen tool changes the arc size and leaves the view as it
//! is; the arc size commands step it as `[` and `]` do.

use craft_geom::SubPath;
use serde_json::json;
use vectorcraft_doc::NodeKind;
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::VectorcraftApp;

include!("../../../ui-egui/src/tests/support/tests/quickpenwheel.rs");

/// The arc size commands step the size by 15° within 1° to 359°, return false at the ends and with
/// another tool, and change the last sharp-corner arc of the path being drawn, also while a press
/// drags it.
#[test]
fn the_arc_size_commands_step_within_the_range() {
    let mut app = app();
    let arc = |app: &VectorcraftApp| app.session.tool_options()["turn"].as_f64().unwrap();
    assert_eq!(app.run("tool.quickPen.arcLarger", json!({})).unwrap(), json!(true));
    assert_eq!(arc(&app), 195.0);
    assert_eq!(app.run("tool.quickPen.arcSmaller", json!({})).unwrap(), json!(true));
    for _ in 0..10 {
        assert_eq!(app.run("tool.quickPen.arcLarger", json!({})).unwrap(), json!(true));
    }
    assert_eq!(arc(&app), 330.0);
    assert_eq!(app.run("tool.quickPen.arcLarger", json!({})).unwrap(), json!(true));
    assert_eq!(app.run("tool.quickPen.arcLarger", json!({})).unwrap(), json!(false), "360° is past 359°");
    assert_eq!(arc(&app), 345.0);

    let v = vectorcraft_engine::ViewInfo { smart_guides: false, ..Default::default() };
    for kind in [PointerKind::Down, PointerKind::Up] {
        app.session.pointer(&PointerEvent::new(kind, 100.0, 150.0), v).unwrap();
    }
    for kind in [PointerKind::Down, PointerKind::Up] {
        app.session.pointer(&PointerEvent::new(kind, 200.0, 150.0), v).unwrap();
    }
    let drawn = paths(&app)[0].clone();
    let undo = app.session.active().unwrap().history.undo.len();
    assert_eq!(app.run("tool.quickPen.arcSmaller", json!({})).unwrap(), json!(true));
    assert_ne!(paths(&app)[0], drawn);
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);

    // During a drag the arc being dragged takes the new size and the drag goes on; the piece and its
    // size change are one undo step.
    app.run("tool.setOption", json!({"key": "turn", "value": 180})).unwrap();
    let undo = app.session.active().unwrap().history.undo.len();
    app.session.pointer(&PointerEvent::new(PointerKind::Down, 260.0, 150.0), v).unwrap();
    app.session.pointer(&PointerEvent::new(PointerKind::Drag, 280.0, 150.0), v).unwrap();
    assert!(app.session.tool_busy(), "the press drags");
    let dragged = paths(&app)[0].clone();
    assert_eq!(app.run("tool.quickPen.arcLarger", json!({})).unwrap(), json!(true));
    assert_eq!(arc(&app), 195.0);
    assert!(app.session.tool_busy(), "the drag goes on");
    assert_ne!(paths(&app)[0], dragged, "the arc being dragged is drawn again with the new size");
    // The tool's size set ahead of the dragged arc's: a step that brings the arc to it still reports
    // the change.
    app.run("tool.setOption", json!({"key": "turn", "value": 210})).unwrap();
    let sized = paths(&app)[0].clone();
    assert_eq!(app.run("tool.quickPen.arcLarger", json!({})).unwrap(), json!(true));
    assert_eq!(arc(&app), 210.0);
    assert_ne!(paths(&app)[0], sized);
    app.session.pointer(&PointerEvent::new(PointerKind::Up, 280.0, 150.0), v).unwrap();
    assert!(!app.session.tool_busy());
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1, "the piece and its size changes are one undo step");

    app.select_tool("pen");
    assert_eq!(app.run("tool.quickPen.arcSmaller", json!({})).unwrap(), json!(false));
    assert_eq!(app.session.tool_options_of("quickPen")["turn"], json!(210.0));
}
