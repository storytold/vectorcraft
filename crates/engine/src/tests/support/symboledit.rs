fn run(s: &mut Session, cmd: &str, p: Value) -> Value {
    s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

fn id(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().expect("an id"))
}

/// A 400 × 300 document with the 80 × 40 symbol "Box" made from a rectangle at (100, 50), its
/// instance there and a second instance centered on (300, 200).
fn two_instances() -> (Session, NodeId, NodeId) {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    run(&mut s, "shape.rectangle", json!({"x": 100, "y": 50, "width": 80, "height": 40}));
    let first = id(&run(&mut s, "symbol.new", json!({"name": "Box"})));
    let second = id(&run(&mut s, "symbol.place", json!({"name": "Box", "x": 300, "y": 200})));
    (s, first, second)
}

/// [`two_instances`] with a red square beside them. → the session, the first instance and the square.
fn instance_and_red_square() -> (Session, NodeId, NodeId) {
    let (mut s, first, _) = two_instances();
    let square = id(&run(&mut s, "shape.rectangle", json!({"x": 20, "y": 200, "width": 40, "height": 40})));
    run(&mut s, "paint.setFill", json!({"ids": [square.0], "color": "#ff0000"}));
    (s, first, square)
}

/// The fill color of object `id`.
fn fill_of(s: &Session, id: NodeId) -> String {
    s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint().color().expect("a solid fill").to_hex()
}

/// Enter symbol editing over a rectangle undone before it, then undo the entering step. → the
/// session and the document with the rectangle.
fn undone_entry_over_a_redo_step() -> (Session, NodeId, std::sync::Arc<Document>) {
    let (mut s, first, _) = two_instances();
    run(&mut s, "shape.rectangle", json!({"x": 300, "y": 20, "width": 10, "height": 10}));
    let rectangle = s.doc().unwrap().doc.clone();
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    run(&mut s, "edit.undo", json!({}));
    (s, first, rectangle)
}

/// Redo the entering step, leave without an edit and redo the rectangle undone before it.
fn assert_redo_goes_through_the_entry(s: &mut Session, rectangle: &Document) {
    run(s, "edit.redo", json!({}));
    assert!(s.doc().unwrap().doc.symbol_edit.is_some(), "Redo enters the mode");
    run(s, "symbol.exitEditing", json!({}));
    assert_eq!(s.doc().unwrap().history.redo.len(), 1);
    run(s, "edit.redo", json!({}));
    assert_eq!(*s.doc().unwrap().doc, *rectangle);
}
