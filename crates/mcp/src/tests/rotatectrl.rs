//! Rotate's Ctrl axis lock over MCP: the release's keys and position reach the tool even when the
//! gesture is sent over several `pointer_gesture` calls, and no other tool gets a final drag it
//! did not get before.

use serde_json::{Value, json};

use crate::{Headless, call_tool};

fn ok(h: &mut Headless, name: &str, args: Value) -> Value {
    let r = call_tool(h, name, &args);
    assert!(!r.is_error, "{name} {args}: {r:?}");
    serde_json::from_str(r.content[0]["text"].as_str().unwrap()).unwrap_or(Value::Null)
}

fn command(h: &mut Headless, command: &str, params: Value) -> Value {
    ok(h, "run_command", json!({"command": command, "params": params}))
}

/// A rectangle selected with the Rotate tool, its reference point clicked at (150, 150); returns
/// the object's node before the turning drag.
fn rotate_setup() -> (Headless, Value, Value) {
    let mut h = Headless::with_document();
    command(&mut h, "prefs.set", json!({"values": {"rotationCtrlAxisLock": true}}));
    let id = command(&mut h, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100}))["id"].clone();
    command(&mut h, "select.set", json!({"ids": [id]}));
    command(&mut h, "tool.select", json!({"tool": "rotate"}));
    ok(&mut h, "pointer_gesture", json!({"events": [{"kind": "down", "x": 150, "y": 150}, {"kind": "up", "x": 150, "y": 150}]}));
    let before = command(&mut h, "document.node", json!({"id": id}));
    (h, id, before)
}

/// A drag from (250, 150) to 30° below the horizontal about the reference point (150, 150).
fn drag_events() -> (Value, Value) {
    let q = json!({"x": 150.0 + 100.0 * 30.0_f64.to_radians().cos(), "y": 200.0});
    let drag = json!({"kind": "drag", "x": q["x"], "y": q["y"]});
    (q, drag)
}

#[test]
fn rotate_ctrl_at_release_reaches_the_tool_across_calls() {
    let (q, drag) = drag_events();
    let ctrl = json!({"ctrl": true});
    let turn = |calls: Vec<Value>| {
        let (mut h, id, before) = rotate_setup();
        for events in calls {
            ok(&mut h, "pointer_gesture", json!({"events": events}));
        }
        (before, command(&mut h, "document.node", json!({"id": id})))
    };
    let down = json!({"kind": "down", "x": 250, "y": 150});
    let free = turn(vec![json!([
        down,
        drag.clone(),
        {"kind": "up", "x": q["x"], "y": q["y"]}
    ])]);
    let locked_one_call = turn(vec![json!([
        down,
        {"kind": "drag", "x": q["x"], "y": q["y"], "mods": ctrl},
        {"kind": "up", "x": q["x"], "y": q["y"], "mods": ctrl}
    ])]);
    let locked_split = turn(vec![json!([down, drag]), json!([{"kind": "up", "x": q["x"], "y": q["y"], "mods": ctrl}])]);
    assert_ne!(free.1, locked_one_call.1, "without Ctrl the object turns");
    assert_eq!(locked_one_call.1, locked_one_call.0, "Ctrl locks the line level, leaving the object unturned");
    assert_eq!(locked_split.1, locked_one_call.1, "an Up in a later call sees the last drag and applies Ctrl");
}

#[test]
fn rotate_ctrl_does_not_lock_when_the_preference_is_off() {
    let (q, drag) = drag_events();
    let ctrl = json!({"ctrl": true});
    let turn = |calls: Vec<Value>| {
        let mut h = Headless::with_document();
        // rotationCtrlAxisLock is off by default.
        let id = command(&mut h, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100}))["id"].clone();
        command(&mut h, "select.set", json!({"ids": [id]}));
        command(&mut h, "tool.select", json!({"tool": "rotate"}));
        ok(&mut h, "pointer_gesture", json!({"events": [{"kind": "down", "x": 150, "y": 150}, {"kind": "up", "x": 150, "y": 150}]}));
        let before = command(&mut h, "document.node", json!({"id": id}));
        for events in calls {
            ok(&mut h, "pointer_gesture", json!({"events": events}));
        }
        (before, command(&mut h, "document.node", json!({"id": id})))
    };
    let down = json!({"kind": "down", "x": 250, "y": 150});
    let free = turn(vec![json!([down.clone(), drag.clone(), {"kind": "up", "x": q["x"], "y": q["y"]}])]);
    let with_ctrl = turn(vec![json!([down, drag]), json!([{"kind": "up", "x": q["x"], "y": q["y"], "mods": ctrl}])]);
    assert_ne!(free.1, free.0, "without Ctrl the object turns");
    assert_eq!(with_ctrl.1, free.1, "with the preference off Ctrl does not lock the rotation line");
}

#[test]
fn a_release_at_a_new_position_adds_no_drag_sample_to_liquify() {
    let bloat = |up_y: f64| {
        let mut h = Headless::with_document();
        let id = command(&mut h, "shape.rectangle", json!({"x": 100, "y": 100, "width": 200, "height": 200}))["id"].clone();
        command(&mut h, "select.set", json!({"ids": []}));
        command(&mut h, "tool.select", json!({"tool": "bloat"}));
        ok(
            &mut h,
            "pointer_gesture",
            json!({"events": [
                {"kind": "down", "x": 280, "y": 150},
                {"kind": "drag", "x": 280, "y": 200},
                {"kind": "up", "x": 280, "y": up_y}
            ]}),
        );
        command(&mut h, "document.node", json!({"id": id}))
    };
    assert_eq!(bloat(200.0), bloat(250.0), "Bloat commits the stroke of its last drag, wherever the release is");
}
