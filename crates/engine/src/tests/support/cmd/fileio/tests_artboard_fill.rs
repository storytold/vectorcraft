/// Two 60×40 pt artboards, a 20 pt square (white fill, black stroke) on the first, which is red.
fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 60, "height": 40, "artboards": 2})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 0, "color": "#ff0000"})).unwrap();
    s
}

fn b64(v: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().expect("dataBase64")).unwrap()
}

fn with(mut p: Value, more: &Value) -> Value {
    if let (Some(o), Some(m)) = (p.as_object_mut(), more.as_object()) {
        o.extend(m.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    p
}

/// The file `document.export` writes with `p`.
fn file(s: &mut Session, p: Value) -> Vec<u8> {
    b64(&s.execute("document.export", &p).unwrap())
}
