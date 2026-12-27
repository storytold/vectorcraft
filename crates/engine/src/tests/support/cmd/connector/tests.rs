fn revision_editing_mask() -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 480})).unwrap();
    let obj = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 500, "height": 400})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.makeOpacityMask", &json!({"ids": [obj]})).unwrap();
    assert!(s.doc().unwrap().doc.mask_edit.is_some());
    (s, NodeId(obj))
}

fn horizontal_dimension_line(doc: &Document, dimension: NodeId) -> NodeId {
    doc.node(dimension)
        .unwrap()
        .children()
        .unwrap()
        .iter()
        .find(|node| node.path_data().is_some() && node.geometric_bounds().is_some_and(|bounds| bounds.width() > 40.0))
        .unwrap()
        .id
}

/// These fixtures have one generated fill, and its identity survives a source edit.
fn only_shaper_fill(session: &Session, group: NodeId) -> NodeId {
    let doc = &session.doc().unwrap().doc;
    let mut fills = doc
        .node(group)
        .unwrap()
        .children()
        .unwrap()
        .iter()
        .filter(|node| node.name.as_deref().is_some_and(|name| name.starts_with(vectorcraft_doc::shaper::FILL_PREFIX)));
    let fill = fills.next().unwrap().id;
    assert!(fills.next().is_none());
    fill
}

/// A new document with two boxes, the right one lower than the left → (left, right).
fn two_boxes(session: &mut Session) -> (Value, Value) {
    session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
    let left = session.execute("shape.rectangle", &json!({"x": 80, "y": 100, "width": 60, "height": 60})).unwrap()["id"].clone();
    let right = session.execute("shape.rectangle", &json!({"x": 340, "y": 240, "width": 60, "height": 60})).unwrap()["id"].clone();
    (left, right)
}
