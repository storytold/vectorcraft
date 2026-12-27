//! A tool a plug-in adds, used as the built-in ones are: `ui.tool.list`, `tool.select`,
//! `tool.setOption` and `pointer_gesture`. Each test installs a plug-in of its own: plug-ins are
//! process-wide.

use serde_json::{Value, json};
use vectorcraft_plugins::wat as module;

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
    assert!(plugins.iter().any(|t| t["id"] == tool && t["label"] == "Ray (Plug-in)"), "{plugins:?}");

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

#[test]
fn a_removed_plugin_s_tool_cannot_be_chosen() {
    let (id, tool) = ("mcp.tool.removed", "plugin.mcp.tool.removed");
    let mut h = with_tool(id);
    command(&mut h, "tool.select", json!({"tool": tool})).unwrap();
    command(&mut h, "plugin.remove", json!({"id": id})).unwrap();
    let refused = command(&mut h, "tool.select", json!({"tool": tool})).unwrap_err();
    assert!(refused.contains(id), "{refused}");
}
