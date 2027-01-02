fn run(s: &mut Session, source: &str) -> Result<Value> {
    s.execute("script.run", &json!({"source": source, "name": "t.js"}))
}

/// What the run logged.
fn log(s: &mut Session, source: &str) -> Vec<Value> {
    let r = run(s, source).unwrap_or_else(|e| panic!("{source}: {e}"));
    r["log"].as_array().cloned().unwrap_or_default()
}

fn selected(s: &Session) -> Vec<NodeId> {
    s.active().unwrap().selection.objects.clone()
}

fn text_at(s: &mut Session, y: f64, text: &str) -> NodeId {
    NodeId(s.execute("text.create", &json!({"x": 20, "y": y, "text": text, "size": 12})).unwrap()["id"].as_u64().unwrap())
}

/// Selects bytes `anchor` to `caret` of the text of `id` in the tool `tool`, as the person does.
fn select_text(s: &mut Session, tool: &str, id: NodeId, anchor: usize, caret: usize) {
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.select_tool(tool, ViewInfo::default()).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": id.0, "anchor": anchor, "caret": caret}));
    if tool != "eyedropper" {
        s.set_tool_option("prevTool", &json!("directSelection"));
    }
}

/// Point type `one two three` with bytes `anchor` to `caret` selected in the Type tool.
fn editing(anchor: usize, caret: usize) -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = text_at(&mut s, 100.0, "one two three");
    select_text(&mut s, "type", id, anchor, caret);
    (s, id)
}

/// The frame the tool edits, and its anchor and caret.
fn in_tool(s: &Session) -> [Value; 3] {
    let o = s.tool_options();
    ["editing", "anchor", "caret"].map(|k| o[k].clone())
}

/// A click with the Type tool made empty point type, with Select Newly Drawn Objects off and a
/// rectangle selected before it. The type and the rectangle.
fn new_type() -> (Session, NodeId, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.prefs.select_newly_drawn_objects = false;
    s.prefs.placeholder_text = false;
    let rect = s.execute("shape.rectangle", &json!({"x": 300, "y": 200, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [rect]})).unwrap();
    s.select_tool("type", ViewInfo::default()).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 50.0, 80.0), ViewInfo::default()).unwrap();
    }
    let id = s.tool_options()["editing"].as_u64().unwrap();
    (s, NodeId(id), NodeId(rect))
}
