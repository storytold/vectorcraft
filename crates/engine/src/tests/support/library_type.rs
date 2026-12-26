/// Narrow letters: the estimate for type without a layout is about twice as wide as they are.
const NARROW: &str = "illicit illicit";

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn doc(s: &Session) -> &Document {
    &s.doc().unwrap().doc
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// Point type `text` in a font the app holds, without a layout.
fn type_object(text: &str) -> TextObject {
    let style = CharStyle { font_family: "Source Sans 3".into(), size: 20.0, ..CharStyle::default() };
    TextObject::point(Point::ZERO, text, style)
}

fn node(id: u64, t: TextObject) -> Arc<Node> {
    Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t))))
}

fn text_of(n: &Node) -> &TextObject {
    match &n.kind {
        NodeKind::Text(t) => t,
        other => panic!("not type: {other:?}"),
    }
}

/// The bytes of a file holding a document that `fill` filled.
fn file(fill: impl FnOnce(&mut Document)) -> Vec<u8> {
    let mut d = Document::new(200.0, 200.0);
    fill(&mut d);
    vectorcraft_format::save_file(&d)
}

/// A symbol of each name of `objects` holding that type, loaded into `s` as a library from a file
/// named after the first one's text → the library's id.
fn symbol_library(s: &mut Session, objects: Vec<(String, TextObject)>) -> Value {
    let name = objects[0].1.plain_text().lines().next().unwrap().to_string();
    let symbols = objects.into_iter().enumerate().map(|(i, (name, t))| Symbol { name, art: node(1000 + i as u64, t), dynamic: false });
    load_symbols(s, &name, symbols.collect())
}

/// `symbols` loaded into `s` as a library from a file named `name` → the library's id.
fn load_symbols(s: &mut Session, name: &str, symbols: Vec<Symbol>) -> Value {
    let name = format!("{name}.vectorcraft");
    let bytes = file(|d| d.symbols.extend(symbols));
    run(s, "symbol.loadLibrary", json!({"dataBase64": vectorcraft_format::base64_encode(&bytes), "name": name}))["library"].clone()
}

/// Auto Size area type `text`, in a frame 150 points high that was not fitted to it.
fn unfitted_label(text: &str) -> TextObject {
    let mut t = type_object(text);
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 180.0, 150.0)) };
    t.area.fit = AreaFit::AutoHeight;
    t
}

/// Area type `text` with Block on, in a frame 180 points wide its lines were not sized to.
fn unfitted_block(text: &str) -> TextObject {
    let mut t = type_object(text);
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 180.0, 150.0)) };
    t.dynamic_text = true;
    t
}

/// Adds every symbol of library `lib` again: each is one the document has, and nothing changes.
fn assert_all_are_known(s: &mut Session, lib: &Value, names: &Value) {
    let (steps, symbols) = (undo_len(s), doc(s).symbols.clone());
    let again = run(s, "symbol.addFromLibrary", json!({"library": lib}));
    assert_eq!((&again["added"], &again["existing"]), (&json!([]), names), "{again}");
    assert_eq!(undo_len(s), steps);
    assert_eq!(doc(s).symbols, symbols);
}

/// `t` with an inline graphic of symbol `symbol` after its first run.
fn showing(mut t: TextObject, symbol: &str) -> TextObject {
    let style = t.runs[0].style.clone();
    t.runs.insert(1, TextRun::inline(InlineArt::new(symbol), style));
    t
}

/// Symbol "Bar": a bar about six times as wide as it is high.
fn bar(id: u64) -> Symbol {
    let art = Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 10.0)), Appearance::default_art());
    Symbol { name: "Bar".into(), art: Arc::new(art), dynamic: false }
}

/// Runs `document.patch` with `p` on the document as it is.
fn patch(s: &mut Session, mut p: Value) {
    let base = run(s, "document.inspect", json!({}));
    for key in ["uid", "revision", "identity"] {
        p[key] = base[key].clone();
    }
    run(s, "document.patch", p);
}
