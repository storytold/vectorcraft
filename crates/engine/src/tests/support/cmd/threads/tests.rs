const TEXT: &str = "The quick brown fox jumps over the lazy dog and keeps running far beyond the first frame of this story. ";

fn setup() -> (Session, u64, u64) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let a = s.execute("text.create", &json!({"x": 10, "y": 10, "text": TEXT.repeat(4), "area": {"width": 150, "height": 60}})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    (s, a, b)
}

fn text(s: &Session, id: u64) -> String {
    match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.plain_text(),
        _ => panic!("not text"),
    }
}

fn new_id(v: Value) -> u64 {
    v["id"].as_u64().unwrap()
}

fn threads(s: &Session) -> Vec<Vec<u64>> {
    s.doc().unwrap().doc.text_threads.iter().map(|t| t.iter().map(|i| i.0).collect()).collect()
}

/// `story` threaded through area type frames side by side, 150 points wide and as high as `heights`. A frame with no
/// room for a line stays empty.
fn frames_of(story: &str, heights: &[u32]) -> (Session, Vec<u64>) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 1000, "height": 300})).unwrap();
    let mut ids: Vec<u64> = vec![];
    for (i, height) in heights.iter().enumerate() {
        let (x, text) = (10 + 190 * i, if i == 0 { story } else { "" });
        let area = json!({"x": x, "y": 10, "text": text, "area": {"width": 150, "height": height}});
        let id = new_id(s.execute("text.create", &area).unwrap());
        if let Some(from) = ids.last() {
            s.execute("text.thread.add", &json!({"from": from, "to": id})).unwrap();
        }
        ids.push(id);
    }
    assert_eq!(threads(&s), [ids.clone()]);
    (s, ids)
}

/// `story` threaded through three area type frames, of 150 by 60, 40 and `last` points, each
/// showing part of it.
fn three_frames(story: &str, last: f64) -> (Session, [u64; 3]) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let frame = |s: &mut Session, x: f64, y: f64, h: f64, text: &str| {
        new_id(s.execute("text.create", &json!({"x": x, "y": y, "text": text, "area": {"width": 150, "height": h}})).unwrap())
    };
    let a = frame(&mut s, 10.0, 10.0, 60.0, story);
    let b = frame(&mut s, 10.0, 100.0, 40.0, "");
    let c = frame(&mut s, 200.0, 10.0, last, "");
    s.execute("text.thread.add", &json!({"from": a, "to": b})).unwrap();
    s.execute("text.thread.add", &json!({"from": b, "to": c})).unwrap();
    assert_eq!(threads(&s), [[a, b, c]]);
    assert!([a, b, c].iter().all(|id| !text(&s, *id).is_empty()), "each frame shows part of the story");
    (s, [a, b, c])
}

/// The list counts of type object `id`, area or point type.
fn counts_of(s: &Session, id: u64) -> (u32, Vec<u32>) {
    match s.doc().unwrap().doc.node(NodeId(id)).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => (t.list_count, t.list_level_counts.clone()),
        _ => panic!("{id} is not type"),
    }
}

/// The text of each list marker that type object `id`, area or point type, shows.
fn marker_texts(s: &Session, id: u64) -> Vec<String> {
    let Some(NodeKind::Text(t)) = s.doc().unwrap().doc.node(NodeId(id)).map(|n| &n.kind) else { panic!("{id} is not type") };
    vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).markers.iter().map(|m| m.text.clone()).collect()
}

/// The text of each frame in symbol `name`'s art, sorted.
fn symbol_texts(s: &Session, name: &str) -> Vec<String> {
    let doc = &s.doc().unwrap().doc;
    let Some(sym) = doc.symbols.iter().find(|x| x.name == name) else { panic!("no symbol {name}") };
    let mut texts = vec![];
    sym.art.walk(&mut |n| {
        if let NodeKind::Text(t) = &n.kind {
            texts.push(t.plain_text());
        }
    });
    texts.sort();
    texts
}
