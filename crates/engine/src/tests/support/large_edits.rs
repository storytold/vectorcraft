/// Squares in a row of [`square_at`].
const ROW: usize = 200;

/// Square `k`: 10 pt wide, in rows of 200 squares 20 pt apart.
fn square_at(k: usize) -> Rect {
    let (x, y) = ((k % ROW) as f64 * 20.0, (k / ROW) as f64 * 20.0);
    Rect::new(x, y, x + 10.0, y + 10.0)
}

/// Square `k` ([`square_at`]) as a path with a new id.
pub(crate) fn square(d: &mut Document, k: usize) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(square_at(k)), Appearance::default_art())
}

/// A session whose document holds `make(d, k)` for each `k` below `n` on its one layer, all of it
/// selected.
pub(crate) fn session(n: usize, mut make: impl FnMut(&mut Document, usize) -> Node) -> Session {
    let mut d = Document::new(ROW as f64 * 20.0, (n / ROW + 1) as f64 * 20.0);
    let art: Vec<Arc<Node>> = (0..n).map(|k| Arc::new(make(&mut d, k))).collect();
    if let Some(ch) = Arc::make_mut(&mut d.layers[0]).children_mut() {
        *ch = art;
    }
    let mut s = Session::new();
    s.add_document(d, None);
    s.execute("select.all", &json!({})).unwrap();
    s
}

/// The ids of `n`'s children.
fn ids_of(n: &Node) -> Vec<NodeId> {
    n.children().into_iter().flatten().map(|c| c.id).collect()
}

/// The ids of the objects on layer `i`.
pub(crate) fn layer(s: &Session, i: usize) -> Vec<NodeId> {
    ids_of(&s.doc().unwrap().doc.layers[i])
}

/// Most walks of the document's tree ([`vectorcraft_doc::tree_walks`]) that [`soon`] allows, however
/// many objects the document holds. A command that looks its objects up one at a time walks the tree
/// about once per object.
const MOST_TREE_WALKS: u64 = 64;

/// Runs `f` on `s` on a thread of its own and fails the test when it walks the document's tree more
/// than [`MOST_TREE_WALKS`] times or has not ended after 300 s.
pub(crate) fn soon<T: Send + 'static>(mut s: Session, what: &'static str, f: impl FnOnce(&mut Session) -> T + Send + 'static) -> (Session, T) {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let r = f(&mut s);
        tx.send((s, r, vectorcraft_doc::tree_walks())).ok();
    });
    let (s, r, walks) = rx.recv_timeout(Duration::from_secs(300)).unwrap_or_else(|_| panic!("{what} did not finish within 300 s"));
    assert!(walks <= MOST_TREE_WALKS, "{what} walked the document's tree {walks} times");
    (s, r)
}

/// Runs Undo and checks that it gives back `before`.
pub(crate) fn undo_gives_back(s: &mut Session, before: &Document) {
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(*s.doc().unwrap().doc == *before, "Undo gives back the document");
}

/// Whether the selected objects are `ids`, in that order.
fn selected(s: &Session, ids: &[NodeId]) -> bool {
    s.doc().unwrap().selection.objects == ids
}
