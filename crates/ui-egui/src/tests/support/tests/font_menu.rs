/// The family of the first run of the type `id`.
fn font_of(app: &VectorcraftApp, id: u64) -> String {
    first_style(app, id).font_family
}

fn first_style(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::CharStyle {
    match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.first_style(),
        _ => panic!("not type"),
    }
}
