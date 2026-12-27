/// A new 400 × 400 pt document.
fn new_doc() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s
}

/// The view the gestures run in: page coordinates, with Smart Guides off so nothing snaps.
fn view() -> ViewInfo {
    ViewInfo { smart_guides: false, ..ViewInfo::default() }
}

/// Feed the pointer events `(kind, x, y)`, all with `mods` held, to the active tool.
fn gesture(s: &mut Session, mods: Mods, events: &[(PointerKind, f64, f64)]) {
    for (k, x, y) in events {
        s.pointer(&PointerEvent::new(*k, *x, *y).with_mods(mods), view()).unwrap();
    }
}

/// No modifier held.
const NONE: Mods = Mods { shift: false, alt: false, cmd: false, ctrl: false, space: false };

/// How many objects the first layer holds.
fn objects(s: &Session) -> usize {
    s.doc().unwrap().doc.layers[0].children().map(|c| c.len()).unwrap_or_default()
}

/// A new 400 × 400 pt document with a 30 × 25 pt rectangle at (20, 20) selected, and Select Newly
/// Drawn Objects as `select_new`: the session and the rectangle.
fn seeded(select_new: bool) -> (Session, NodeId) {
    let mut s = new_doc();
    s.execute("prefs.set", &json!({"key": "selectNewlyDrawnObjects", "value": select_new})).unwrap();
    s.prefs.placeholder_text = false;
    let seed = NodeId(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 30, "height": 25})).unwrap()["id"].as_u64().unwrap());
    (s, seed)
}

/// The newest object of the first layer.
fn newest(s: &Session) -> NodeId {
    s.doc().unwrap().doc.layers[0].children().and_then(|c| c.last()).map(|n| n.id).expect("an object")
}

fn selected(s: &Session) -> Vec<NodeId> {
    s.doc().unwrap().selection.objects.clone()
}

/// Pen clicks `points` from the Pen tool.
fn pen_clicks(s: &mut Session, points: &[(f64, f64)]) {
    for &(x, y) in points {
        gesture(s, NONE, &[(PointerKind::Down, x, y), (PointerKind::Up, x, y)]);
    }
}

fn seeded_two_documents(select_new: bool) -> (Session, NodeId) {
    let (mut s, seed) = seeded(select_new);
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    (s, seed)
}
