//! The Quick Pen toolbar: it shows while the Quick Pen tool is active, its buttons set the tool's
//! action and flip arcs, it follows the drawing beside the path's last point,
//! and its More Options menu's commands hide it, pin it and reset its place.

use craft_geom::SubPath;
use serde_json::json;
use vectorcraft_doc::NodeKind;
use vectorcraft_tools::{PointerEvent, PointerKind, ToolKey};

use crate::VectorcraftApp;

include!("../../../ui-egui/src/tests/support/tests/quickpenbar.rs");

/// Flip Arc's command sends C only to the Quick Pen tool: with the Arc tool, which takes C while it
/// drags, it returns false and changes nothing.
#[test]
fn flip_arc_does_nothing_with_another_tool() {
    let mut app = app();
    app.select_tool("arc");
    let v = app.view_info();
    app.session.pointer(&PointerEvent::new(PointerKind::Down, 50.0, 50.0), v).unwrap();
    app.session.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 120.0), v).unwrap();
    assert!(app.session.tool_claims_key(ToolKey::Letter('c'), v), "the Arc tool takes C mid-drag");
    let closed = app.session.tool_options()["closed"].clone();
    assert_eq!(app.run("tool.quickPen.flipArc", json!({})).unwrap(), json!(false));
    assert_eq!(app.session.tool_options()["closed"], closed, "the arc's C was not sent");
}

/// Remote flips report no change during a length drag and work again after release.
#[test]
fn flip_arc_reports_no_change_during_a_length_drag() {
    let mut app = app();
    app.run("tool.setOption", json!({"key": "action", "value": "sharpArc"})).unwrap();
    let v = app.view_info();
    for (kind, x, y) in [
        (PointerKind::Down, 100.0, 150.0),
        (PointerKind::Up, 100.0, 150.0),
        (PointerKind::Down, 200.0, 150.0),
        (PointerKind::Up, 200.0, 150.0),
        (PointerKind::Down, 200.0, 170.0),
        (PointerKind::Drag, 180.0, 200.0),
    ] {
        app.session.pointer(&PointerEvent::new(kind, x, y), v).unwrap();
    }
    let before = paths(&app);
    let undo = app.session.active().unwrap().history.undo.len();
    assert_eq!(app.run("tool.quickPen.flipArc", json!({})).unwrap(), json!(false));
    assert_eq!(paths(&app), before);
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    app.session.pointer(&PointerEvent::new(PointerKind::Up, 180.0, 200.0), v).unwrap();
    let released = paths(&app);
    assert_eq!(app.run("tool.quickPen.flipArc", json!({})).unwrap(), json!(true));
    assert_ne!(paths(&app), released);
}

/// A rejected remote flip reports false and leaves its geometry and toggle untouched.
#[test]
fn flip_arc_reports_rejected_geometry() {
    let mut app = app();
    app.run("tool.setOption", json!({"key": "action", "value": "continuousArc"})).unwrap();
    let v = app.view_info();
    for (kind, x) in [(PointerKind::Down, 100.0), (PointerKind::Up, 100.0), (PointerKind::Down, 500.0), (PointerKind::Up, 500.0)] {
        app.session.pointer(&PointerEvent::new(kind, x, 3_999_900.0), v).unwrap();
    }
    let before = paths(&app);
    let undo = app.session.active().unwrap().history.undo.len();
    assert_eq!(app.run("tool.quickPen.flipArc", json!({})).unwrap(), json!(false));
    assert_eq!(paths(&app), before);
    assert_eq!(app.session.tool_key_toggle_state(ToolKey::Letter('c'), v), Some(false));
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
}
