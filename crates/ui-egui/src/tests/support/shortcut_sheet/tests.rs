fn row(name: &str, shortcut: &str) -> Row {
    Row { name: name.into(), shortcut: shortcut.into() }
}

/// Every type object in `doc`, in stacking order: its text, its style and its left edge.
fn text_objects(doc: &Document) -> Vec<(String, CharStyle, f64)> {
    let mut out = vec![];
    let Some(layer) = doc.default_layer() else { return out };
    for n in doc.children(Some(layer)).into_iter().flatten() {
        if let NodeKind::Text(t) = &n.kind {
            out.push((t.plain_text(), t.first_style(), t.xf.translation().x));
        }
    }
    out
}

/// The text of every type object in `doc`, in stacking order.
fn texts(doc: &Document) -> Vec<String> {
    text_objects(doc).into_iter().map(|(t, ..)| t).collect()
}

/// Every node of `doc` lies on one of its pages.
fn assert_on_pages(doc: &Document) {
    let l = doc.default_layer().unwrap_or(NodeId(0));
    for n in doc.children(Some(l)).into_iter().flatten() {
        let Some(b) = n.geometric_bounds() else { continue };
        let on = |a: &vectorcraft_doc::Artboard| {
            let r = a.rect.inflate(0.5, 0.5);
            r.union(b) == r
        };
        assert!(doc.artboards.iter().any(on), "{b:?} is off the pages");
    }
}
