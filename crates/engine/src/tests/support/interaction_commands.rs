/// The view the gestures run in: page coordinates, with Smart Guides off so nothing snaps.
fn view() -> ViewInfo {
    ViewInfo { smart_guides: false, ..ViewInfo::default() }
}

/// Feed the pointer event `(kind, x, y)` to the active tool.
fn pointer(s: &mut Session, kind: PointerKind, x: f64, y: f64) {
    s.pointer(&PointerEvent::new(kind, x, y), view()).unwrap();
}

/// A new 400 × 400 pt document with Real-time Drawing `real_time`, holding one 20 × 20 pt rectangle
/// (returned), nothing selected, and the Rectangle tool chosen. Its creation date is fixed, so the documents of two
/// sessions made in different seconds compare equal.
fn session(real_time: bool) -> (Session, NodeId) {
    let mut s = Session::new();
    s.prefs.real_time_drawing = real_time;
    s.execute("file.new", &json!({"width": 400, "height": 400, "created": 1_577_836_800})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let other = s.doc().unwrap().selection.objects[0];
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("rectangle", view()).unwrap();
    (s, other)
}

fn visible(s: &Session, id: NodeId) -> bool {
    s.doc().unwrap().doc.node(id).expect("the object is in the document").visible
}

/// The objects of the document's first layer.
fn objects(s: &Session) -> usize {
    s.doc().unwrap().doc.layers[0].children().map_or(0, Vec::len)
}

/// The commands journaled from entry `start` on.
fn journaled(s: &Session, start: usize) -> Vec<String> {
    s.journal.iter().skip(start).map(|(id, _)| id.clone()).collect()
}

/// The plain text of the type `id`.
fn plain_text(s: &Session, id: u64) -> String {
    let vectorcraft_doc::NodeKind::Text(t) = &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("not text") };
    t.plain_text()
}

/// Type reading "Aaaa\nBbbb\nCccc" threaded through two area frames, the first of which holds the first line, with the
/// Type tool chosen → (session, first frame, second frame).
fn two_frame_story() -> (Session, u64, u64) {
    let (mut s, _) = session(true);
    let area = json!({"x": 10, "y": 10, "text": "Aaaa\nBbbb\nCccc", "size": 12, "area": {"width": 150, "height": 20}});
    let a = s.execute("text.create", &area).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("text.thread.add", &json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    assert_eq!((plain_text(&s, a).as_str(), plain_text(&s, b).as_str()), ("Aaaa\n", "Bbbb\nCccc"));
    s.select_tool("type", view()).unwrap();
    (s, a, b)
}

/// Two threaded frames with enough paragraphs to leave text in the second frame at tight leading.
fn long_two_frame_story() -> (Session, u64, u64) {
    let (mut s, _) = session(true);
    let text = "Aaaa\nBbbb\nCccc\nDddd\nEeee\nFfff\nGggg\nHhhh\nIiii\nJjjj";
    let area = json!({"x": 10, "y": 10, "text": text, "size": 12, "area": {"width": 150, "height": 20}});
    let a = s.execute("text.create", &area).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("text.thread.add", &json!({"from": a, "rect": [200, 10, 150, 300]})).unwrap()["id"].as_u64().unwrap();
    s.select_tool("type", view()).unwrap();
    (s, a, b)
}

/// Edit frame `frame` with the anchor and the caret at `at`, the frame selected.
fn edit_frame_at(s: &mut Session, frame: u64, at: usize) {
    s.execute("select.set", &json!({"ids": [frame]})).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": frame, "anchor": at, "caret": at}));
}

/// A dialog's preview of tighter leading in both frames: the first frame then shows the second line too.
fn preview_tight_leading(s: &mut Session, a: u64, b: u64, leading: u32) {
    if !s.in_interaction() {
        s.begin_interaction("Format").unwrap();
        s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    }
    s.preview("text.setFormat", &json!({"ids": [a, b], "autoLeading": leading})).unwrap();
    assert!(plain_text(s, a).starts_with("Aaaa\nBbbb"), "the preview moves the second line into the first frame");
}

/// The frame the Type tool edits, its anchor and its caret.
fn text_place(s: &Session) -> (u64, u64, u64) {
    let o = s.tool_options();
    (o["editing"].as_u64().unwrap(), o["anchor"].as_u64().unwrap(), o["caret"].as_u64().unwrap())
}

/// A threaded story with tight leading, with the Type tool editing the second frame and bytes 1..2 selected. Looser
/// leading moves more of the story into that frame, so the selected characters sit later in it.
fn dialog_fill_selection() -> (Session, u64, u64) {
    let (mut s, a, b) = long_two_frame_story();
    s.execute("text.setFormat", &json!({"ids": [a, b], "autoLeading": 20})).unwrap();
    edit_frame_at(&mut s, b, 1);
    s.set_tool_option("select", &json!({"start": 1, "end": 2}));
    (s, a, b)
}

/// A new 400 × 400 pt document with Real-time Drawing `real_time`, holding a 40 × 40 pt square at
/// (100, 100) and a 20 × 20 pt one at (10, 10) → the session, the larger square (selected) and the
/// smaller one.
fn two_squares(real_time: bool) -> (Session, NodeId, NodeId) {
    let mut s = Session::new();
    s.prefs.real_time_drawing = real_time;
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let other = s.doc().unwrap().selection.objects[0];
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 40, "height": 40})).unwrap();
    let target = s.doc().unwrap().selection.objects[0];
    (s, target, other)
}

/// Replay the journal of `s` from `start` on `replayed`.
fn replay_from(s: &Session, start: usize, replayed: &mut Session) {
    for (id, p) in s.journal.iter().skip(start) {
        replayed.replay(id, p).unwrap();
    }
}
