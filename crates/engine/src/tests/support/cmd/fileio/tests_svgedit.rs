fn new_id(v: &Value) -> u64 {
    v["id"].as_u64().or_else(|| v["ids"][0].as_u64()).unwrap_or_else(|| panic!("no id in {v}"))
}

pub(super) fn rect(s: &mut Session, x: f64, y: f64) -> u64 {
    new_id(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": 20, "height": 20})).unwrap())
}

fn select(s: &mut Session, ids: &[u64]) {
    s.execute("select.set", &json!({ "ids": ids })).unwrap();
}

/// A roughened square, three instances of a symbol and a square filled with a pattern.
pub(super) fn rich() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let rough = rect(&mut s, 10.0, 10.0);
    s.execute("effect.apply", &json!({"effect": "distort.roughen", "ids": [rough]})).unwrap();
    let mark = rect(&mut s, 60.0, 10.0);
    s.execute("symbol.new", &json!({"name": "Mark", "ids": [mark]})).unwrap();
    for (x, y) in [(150.0, 50.0), (200.0, 120.0)] {
        s.execute("symbol.place", &json!({"name": "Mark", "x": x, "y": y})).unwrap();
    }
    let dot = rect(&mut s, 0.0, 150.0);
    s.execute("paint.setFill", &json!({"ids": [dot], "color": "#ff0000"})).unwrap();
    select(&mut s, &[dot]);
    s.execute("object.pattern.make", &json!({"name": "Dots", "width": 30, "height": 30})).unwrap();
    s.execute("object.pattern.done", &json!({})).unwrap();
    let filled = rect(&mut s, 100.0, 150.0);
    s.execute("paint.setFill", &json!({"ids": [filled], "swatch": "Dots"})).unwrap();
    s
}

fn open(s: &mut Session, name: &str, text: &str) -> Value {
    s.execute("document.open", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(text.as_bytes())})).unwrap()
}

/// `d` without what opening a file sets anew.
pub(super) fn comparable(d: &Document) -> Document {
    let mut d = d.clone();
    d.title.clear();
    d
}
