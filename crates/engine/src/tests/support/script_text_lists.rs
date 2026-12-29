fn run(s: &mut Session, source: &str) -> Result<Value> {
    s.execute("script.run", &json!({"source": source, "name": "t.js"}))
}

fn new_doc() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    s
}

/// A document with point type holding `text`.
fn doc_with(text: &str) -> (Session, NodeId) {
    let mut s = new_doc();
    let id = s.execute("text.create", &json!({"x": 20, "y": 100, "text": text, "size": 12})).unwrap()["id"].as_u64().unwrap();
    (s, NodeId(id))
}

/// Script functions: the contents of each item of `list`, and the message `f` throws.
const HELPERS: &str = "var f = app.activeDocument.textFrames[0];\
    function all(list) { var m = []; for (var i = 0; i < list.length; i++) m.push(list[i].contents); return m; }\
    function thrown(f) { try { f(); return null; } catch (e) { return String(e.message); } }\n";
