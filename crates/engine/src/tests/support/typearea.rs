fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn text(s: &Session, id: NodeId) -> TextObject {
    match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        k => panic!("not text: {k:?}"),
    }
}

/// The type a click at `p` hits and the types a small marquee around it touches, which agree.
fn picked(d: &Document, p: Point) -> Option<NodeId> {
    let hit = vectorcraft_doc::hit::hit_test(d, p, Default::default()).map(|h| h.leaf);
    let touched = vectorcraft_doc::hit::marquee(d, Rect::from_center_size(p, (1.0, 1.0)), None, true);
    assert_eq!(touched, hit.into_iter().collect::<Vec<_>>(), "a marquee as a click at {p:?}");
    hit
}

/// The box, in the document, of the glyph that starts at byte `at`.
fn glyph_box(t: &TextObject, at: usize) -> Rect {
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let glyph = layout.glyphs.iter().find(|g| g.byte == at).unwrap();
    t.xf.transform_rect_bbox(craft_geom::Shape::bounding_box(&glyph.outline))
}
