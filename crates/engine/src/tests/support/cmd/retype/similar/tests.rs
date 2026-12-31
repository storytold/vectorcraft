fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    s
}

/// Point text, outlined and selected: the id of the outlines' group.
fn outlined(s: &mut Session, text: &str, font: &str, style: &str) -> u64 {
    let id = s.execute("text.create", &json!({"x": 40, "y": 100, "text": text, "size": 40, "font": font, "style": style})).unwrap()["id"]
        .as_u64()
        .unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap()
}
