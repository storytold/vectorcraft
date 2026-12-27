fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
}

fn rect(s: &mut Session) -> NodeId {
    let r = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
    NodeId(r["id"].as_u64().unwrap())
}

fn node(s: &Session, id: NodeId) -> vectorcraft_doc::Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

/// "Hello" with "He" white and "llo" purple (#800080), with the Type tool editing it and "llo"
/// selected.
fn white_and_purple_text(s: &mut Session) -> NodeId {
    let r = s.execute("text.create", &json!({"x": 10, "y": 150, "text": "Hello"})).unwrap();
    let t = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    select_characters(s, t, 2, 5);
    s.execute("paint.setFill", &json!({"color": "#800080"})).unwrap();
    t
}

/// Select bytes `anchor..caret` of `t` with the Type tool.
fn select_characters(s: &mut Session, t: NodeId, anchor: usize, caret: usize) {
    if s.tool_id() != "type" {
        s.select_tool("type", crate::tooling::ViewInfo::default()).unwrap();
    }
    s.set_tool_option("textSelection", &json!({"editing": t.0, "anchor": anchor, "caret": caret}));
}
