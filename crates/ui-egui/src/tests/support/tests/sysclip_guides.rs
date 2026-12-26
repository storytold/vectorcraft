fn guides(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().doc.ruler_guides().len()
}

/// Add a vertical guide at `pos`, select only it and copy it.
fn copy_guide(app: &mut VectorcraftApp, pos: f64) {
    run(app, "guide.add", json!({"vertical": true, "pos": pos}));
    let last = guides(app) - 1;
    run(app, "select.none", json!({}));
    run(app, "guide.select", json!({"indexes": [last]}));
    run(app, "edit.copy", json!({}));
}
