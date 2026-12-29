/// Three artboards with the Artboard tool in use, the first active and `selected` selected.
fn three_boards(selected: &[usize]) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100, "units": "Points", "artboards": 3})).unwrap();
    app.select_tool("artboard");
    artboards::select(&mut app, 0);
    app.session.set_tool_option("selected", &json!(selected));
    app
}

fn doc(panel: &Panel) -> vectorcraft_doc::Document {
    vectorcraft_doc::Document::clone(&panel.app().session.active().unwrap().doc)
}
