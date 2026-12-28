/// Click the Document Tools item `label`.
fn click(app: &mut VectorcraftApp, label: &str) {
    let entries = menus::menu_entries(app);
    let item = entries.iter().find(|e| e.path == ["Object", "Plug-ins", "Document Tools"] && e.label == label).expect(label);
    let (id, p) = menus::click_target(&item.label, item.command.as_deref().unwrap(), &item.params);
    menus::invoke(app, &id, p);
}

/// A window, a document of three 100 × 80 artboards with the second active, and a red fill.
fn boards() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 100, "height": 80, "artboards": 3})).unwrap();
    app.sync_views();
    if let Some(v) = app.view_mut() {
        v.artboard = 1;
    }
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    app
}

/// The bounds and fill of each object on the bottom layer.
fn bottom_art(app: &VectorcraftApp) -> Vec<(craft_geom::Rect, vectorcraft_color::Paint)> {
    let doc = &app.session.doc().unwrap().doc;
    let art = doc.layers[0].children().map(|c| c.to_vec()).unwrap_or_default();
    art.iter().map(|n| (n.geometric_bounds().unwrap(), n.appearance.fill_paint())).collect()
}
