fn rect(x: i64) -> Value {
    json!({"x": x, "y": 0, "width": 10, "height": 10})
}

/// Two open documents, each with one rectangle, the second one active.
fn two_docs() -> Session {
    let mut s = Session::new();
    for x in [0, 50] {
        s.execute("file.new", &json!({})).unwrap();
        s.execute("shape.rectangle", &rect(x)).unwrap();
    }
    s
}

/// What a rollback has to put back.
fn state(s: &Session) -> Value {
    let docs: Vec<Value> = s
        .documents()
        .iter()
        .map(|d| {
            json!({
                "uid": d.uid,
                "art": format!("{:?}", d.doc.layers),
                "selection": d.selection.objects.iter().map(|i| i.0).collect::<Vec<_>>(),
                "undo": d.history.undo.iter().map(|e| e.label.clone()).collect::<Vec<_>>(),
                "redo": d.history.redo.len(),
                "path": d.path,
                "dirty": d.is_dirty(),
            })
        })
        .collect();
    json!({"docs": docs, "active": s.active().map(|d| d.uid), "journal": s.journal.len(), "paint": format!("{:?}", s.paint)})
}

fn run(s: &mut Session, source: &str) -> Result<Value> {
    s.execute("script.run", &json!({"source": source, "name": "t.js"}))
}

fn objects(s: &Session, doc: usize) -> usize {
    s.documents()[doc].doc.layers.iter().map(|l| l.children().map_or(0, Vec::len)).sum()
}

/// A framed run of `source`, one slice in.
fn paused(s: &mut Session, source: &str) {
    s.script_frames = true;
    assert_eq!(run(s, source).unwrap()["running"], true);
    assert!(s.script_pump().is_none());
    assert!(s.script_running());
}

fn two_rect_script() -> String {
    "vc.run('shape.rectangle', {x:100,y:0,width:5,height:5});\
     vc.run('shape.rectangle', {x:110,y:0,width:5,height:5});\
     vc.run('document.activate', {index:0});\
     vc.run('shape.rectangle', {x:120,y:0,width:5,height:5});\
     vc.run('document.activate', {index:1});"
        .to_string()
}
