fn export_panel() -> Panel {
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
    app.services.download = Some(Box::new(|_, _| Ok(())));
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1100.0, 1000.0));
    panel.app().run("file.exportForScreens", json!({})).unwrap();
    panel.frame();
    panel
}

fn fields(panel: &Panel) -> Value {
    super::super::tests_export::fields(&panel.app())
}

fn set(panel: &Panel, key: &str, value: Value) {
    super::super::tests_export::set(&mut panel.app(), key, value);
}
