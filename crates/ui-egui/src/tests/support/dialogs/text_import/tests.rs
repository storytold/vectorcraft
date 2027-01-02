/// The text of the one text object in the active document.
fn placed_text(app: &VectorcraftApp) -> Option<String> {
    let mut found = None;
    app.session.doc().unwrap().doc.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            found = Some(t.plain_text());
        }
    });
    found
}
