//! A tool a plug-in adds, used as the built-in ones are: `ui.tool.list`, `tool.select`,
//! `tool.setOption` and `pointer_gesture`. Each test installs a plug-in of its own: plug-ins are
//! process-wide.

use serde_json::{Value, json};
use vectorcraft_engine::ViewInfo;
use vectorcraft_plugins::wat as module;
use vectorcraft_tools::Overlay;

use crate::{Backend, Headless, call_tool};

fn reply(h: &mut Headless, name: &str, args: &Value) -> Result<Value, String> {
    let r = call_tool(h, name, args);
    let text = r.content[0]["text"].as_str().unwrap().to_string();
    if r.is_error { Err(text) } else { Ok(serde_json::from_str(&text).unwrap_or(Value::Null)) }
}

fn command(h: &mut Headless, command: &str, params: Value) -> Result<Value, String> {
    reply(h, "run_command", &json!({"command": command, "params": params}))
}

/// A headless session with plug-in `id`, a tool that draws a triangle when the button is released.
fn with_tool(id: &str) -> Headless {
    let mut h = Headless::with_document();
    h.session.allow_plugin_grants_from_requests();
    let permissions = ["doc.write", "ui.tool"];
    let manifest = json!({
        "id": id, "name": "Ray", "version": "1.0.0", "abi": 1, "api": 8, "kind": "tool", "toolGroup": "rectangle", "permissions": permissions,
        "params": {"rays": {"type": "int", "min": 1, "max": 9, "default": 3}},
    });
    let drawn = json!({"objects": [{"path": {"subpaths": [{"closed": true, "anchors": [{"p": [10, 10]}, {"p": [40, 10]}, {"p": [10, 50]}]}]}}]});
    let wat = module::tool(&manifest.to_string(), &[("down", "{}"), ("drag", "{}"), ("up", &drawn.to_string())]);
    let data = vectorcraft_format::base64_encode(&wat::parse_str(&wat).unwrap());
    h.session.execute("plugin.install", &json!({"dataBase64": data, "grant": permissions, "replace": true})).unwrap();
    h
}

#[test]
fn a_pointer_gesture_draws_with_a_plugin_s_tool() {
    let tool = "plugin.mcp.tool.draws";
    let mut h = with_tool("mcp.tool.draws");
    let listed = h.call("ui.tool.list", json!({})).unwrap();
    let plugins = listed.as_array().unwrap().last().unwrap().as_array().unwrap();
    assert!(plugins.iter().any(|t| t["id"] == tool && t["label"] == "Ray"), "{plugins:?}");

    command(&mut h, "tool.select", json!({"tool": tool})).unwrap();
    let set = |h: &mut Headless, rays: u32| command(h, "tool.setOption", json!({"key": "params", "value": {"rays": rays}}));
    assert_eq!(set(&mut h, 5).unwrap()["params"], json!({"rays": 5}));
    let refused = set(&mut h, 50).unwrap_err();
    assert!(refused.contains("rays"), "{refused}");
    assert_eq!(command(&mut h, "tool.setOption", json!({})).unwrap()["params"], json!({"rays": 5}), "the refused value is not kept");

    let events = json!([{"kind": "down", "x": 100, "y": 100}, {"kind": "drag", "x": 150, "y": 120}, {"kind": "up", "x": 150, "y": 120}]);
    let after = reply(&mut h, "pointer_gesture", &json!({"events": events})).unwrap();
    assert_eq!(after["selection"].as_array().unwrap().len(), 1, "{after}");
    let doc = reply(&mut h, "inspect_document", &json!({})).unwrap();
    assert_eq!(doc["history"].as_array().unwrap().last().unwrap(), "Ray", "{}", doc["history"]);
}

/// `pointer_gesture` hovers with `move` events: the third in a row that fails stops the tool, and
/// the reply says why.
#[test]
fn a_pointer_gesture_hovers_with_a_plugin_s_tool() {
    let mut h = Headless::with_document();
    h.session.allow_plugin_grants_from_requests();
    let permissions = ["ui.tool", "ui.hover"];
    let manifest = json!({
        "id": "mcp.tool.hovers", "name": "Ray", "version": "1.0.0", "abi": 1, "api": 10, "kind": "tool", "toolGroup": "rectangle",
        "permissions": permissions,
    });
    let wat = module::tool(&manifest.to_string(), &[("hover", r#"{"error":"No anchor here."}"#)]);
    let data = vectorcraft_format::base64_encode(&wat::parse_str(&wat).unwrap());
    h.session.execute("plugin.install", &json!({"dataBase64": data, "grant": permissions, "replace": true})).unwrap();
    command(&mut h, "tool.select", json!({"tool": "plugin.mcp.tool.hovers"})).unwrap();
    let mut hover = |xs: &[u32]| {
        let events: Vec<Value> = xs.iter().map(|x| json!({"kind": "move", "x": x, "y": 100})).collect();
        reply(&mut h, "pointer_gesture", &json!({"events": events})).unwrap()["requests"].clone()
    };
    assert_eq!(hover(&[100, 110]), json!([]));
    let said = hover(&[120]);
    assert!(said[0]["status"].as_str().is_some_and(|m| m.starts_with("Ray: No anchor here.")), "{said}");
}

/// A `leave` event after a `move` sends the plug-in its `hoverEnd`, whose answer has the guides shown then. A second
/// `leave` has no hover to end.
#[test]
fn a_pointer_gesture_ends_the_hover_of_a_plugin_s_tool() {
    let mut h = Headless::with_document();
    h.session.allow_plugin_grants_from_requests();
    let permissions = ["ui.tool", "ui.hover"];
    let manifest = json!({
        "id": "mcp.tool.leaves", "name": "Ray", "version": "1.0.0", "abi": 1, "api": 10, "kind": "tool", "toolGroup": "rectangle",
        "permissions": permissions,
    });
    let guide = |dashed: bool| json!({"guides": [{"points": [[0, 0], [9, 9]], "dashed": dashed}]}).to_string();
    let wat = module::tool(&manifest.to_string(), &[("hover", &guide(true)), ("hoverEnd", &guide(false))]);
    let data = vectorcraft_format::base64_encode(&wat::parse_str(&wat).unwrap());
    h.session.execute("plugin.install", &json!({"dataBase64": data, "grant": permissions, "replace": true})).unwrap();
    command(&mut h, "tool.select", json!({"tool": "plugin.mcp.tool.leaves"})).unwrap();
    let mut guides = |events: Value| {
        reply(&mut h, "pointer_gesture", &json!({"events": events})).unwrap();
        let shown = h.session.overlays(ViewInfo::default());
        shown.iter().filter_map(|o| if let Overlay::Path { dashed, .. } = o { Some(*dashed) } else { None }).collect::<Vec<_>>()
    };
    assert_eq!(guides(json!([{"kind": "leave"}])), [] as [bool; 0], "no hover to end");
    assert_eq!(guides(json!([{"kind": "move", "x": 100, "y": 100}])), [true]);
    assert_eq!(guides(json!([{"kind": "leave"}])), [false], "the answer to `hoverEnd`");
    assert_eq!(guides(json!([{"kind": "move", "x": 100, "y": 100}, {"kind": "leave"}, {"kind": "leave"}])), [false]);
}

#[test]
fn a_leave_does_not_open_a_document() {
    let mut h = Headless::new();
    reply(&mut h, "pointer_gesture", &json!({"events": [{"kind": "leave"}]})).unwrap();
    assert!(h.session.active().is_none());
}

/// A leave clears a built-in tool's hover when the button is up.
#[test]
fn a_leave_ends_a_hover_but_not_a_held_press() {
    let mut h = Headless::with_document();
    let tool = "anchorEraserBrush";
    command(&mut h, "tool.select", json!({"tool": tool})).unwrap();
    let mut circles = |events: Value| {
        reply(&mut h, "pointer_gesture", &json!({"events": events})).unwrap();
        h.session.overlays(ViewInfo::default()).iter().filter(|o| matches!(o, Overlay::Path { .. })).count()
    };
    assert_eq!(circles(json!([{"kind": "move", "x": 100, "y": 100}])), 1, "the eraser's circle");
    assert_eq!(circles(json!([{"kind": "leave"}])), 0);
    assert_eq!(circles(json!([{"kind": "down", "x": 100, "y": 100}, {"kind": "leave"}])), 1, "the press keeps the pointer");
    assert_eq!(circles(json!([{"kind": "up", "x": 100, "y": 100}, {"kind": "leave"}])), 0);
    for (args, error) in [
        (json!({"tool": "pen", "events": [{"kind": "leave", "x": "5"}]}), "event 0: `x` must be a number"),
        (json!({"tool": "pen", "events": [{"kind": "leave", "space": "screen"}]}), "event 0: `pointer_gesture` requires document coordinates"),
        (
            json!({"tool": "pen", "events": [{"kind": "leave", "mods": {"shift": "yes"}}]}),
            "event 0: `mods` must be an object of true or false values",
        ),
        (json!({"tool": "pen", "events": [{"kind": "leave"}], "mods": true}), "`mods` must be an object of true or false values"),
        (
            json!({"tool": "pen", "events": [{"kind": "leave"}], "mods": {"shfit": true}}),
            "`mods` takes only shift, alt, cmd, ctrl, space, not `shfit`",
        ),
        (
            json!({"tool": "pen", "events": [{"kind": "move", "x": 100, "y": 100}, {"kind": "leave", "space": "window"}]}),
            "event 1: `space` must be doc or screen",
        ),
    ] {
        let refused = reply(&mut h, "pointer_gesture", &args).unwrap_err();
        assert_eq!(refused, format!("pointer_gesture: {error}"), "{args}");
        assert_eq!(h.session.tool_id(), tool, "{args}");
        assert!(!h.session.overlays(ViewInfo::default()).iter().any(|o| matches!(o, Overlay::Path { .. })), "{args}: the eraser's circle returned");
    }
}

/// `press_key` refuses `mods` it does not know, without pressing the key.
#[test]
fn press_key_refuses_unknown_mods() {
    let mut h = Headless::with_document();
    let id = command(&mut h, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
    let objects = |h: &Headless| h.session.active().unwrap().selection.objects.iter().map(|id| id.0).collect::<Vec<_>>();
    assert_eq!(json!(objects(&h)), json!([id]));
    for (mods, error) in [
        (json!({"commnad": true}), "`mods` takes only shift, alt, cmd, ctrl, not `commnad`"),
        (json!({"key": "Z"}), "`mods` takes only shift, alt, cmd, ctrl, not `key`"),
        (json!({"space": false}), "`mods` takes only shift, alt, cmd, ctrl, not `space`"),
        (json!("cmd"), "`mods` must be an object of true or false values"),
    ] {
        let refused = reply(&mut h, "press_key", &json!({"key": "Delete", "mods": mods})).unwrap_err();
        assert_eq!(refused, format!("press_key: {error}"), "{mods}");
        assert_eq!(json!(objects(&h)), json!([id]), "{mods}: the rectangle stays");
    }
    reply(&mut h, "press_key", &json!({"key": "Delete", "mods": null})).unwrap();
    assert!(objects(&h).is_empty(), "Delete removes the rectangle");
    // `ui.key` takes `command` for `cmd`, and a null `command` leaves `cmd` as given.
    let node = vectorcraft_doc::NodeId(id.as_u64().unwrap());
    for keys in [json!({"key": "Z", "command": true}), json!({"key": "Z", "command": null, "cmd": true})] {
        assert!(h.session.doc().unwrap().doc.node(node).is_none(), "{keys}: deleted before");
        h.call("ui.key", keys.clone()).unwrap();
        assert!(h.session.doc().unwrap().doc.node(node).is_some(), "{keys}: undone");
        reply(&mut h, "redo", &json!({})).unwrap();
    }
}

#[test]
fn a_removed_plugin_s_tool_cannot_be_chosen() {
    let (id, tool) = ("mcp.tool.removed", "plugin.mcp.tool.removed");
    let mut h = with_tool(id);
    command(&mut h, "tool.select", json!({"tool": tool})).unwrap();
    command(&mut h, "plugin.remove", json!({"id": id})).unwrap();
    let refused = command(&mut h, "tool.select", json!({"tool": tool})).unwrap_err();
    assert!(refused.contains(id), "{refused}");
}
