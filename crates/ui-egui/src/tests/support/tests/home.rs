fn app_with_doc() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    app
}

/// Draw one canvas frame; whether it drew the document (else the Home screen).
fn shows_document(app: &mut VectorcraftApp) -> bool {
    // Only a view this frame lays out counts.
    if let Some(view) = app.view_mut() {
        view.rect = egui::Rect::NOTHING;
    }
    let ctx = crate::testing::ui_context();
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))), ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| canvas::show(app, ui));
    out.textures_delta.clear();
    app.canvas_view().is_some()
}

/// The Home screen of `app` in a window tall enough for its Learn section.
fn home_screen(app: VectorcraftApp) -> Panel {
    let mut home = Panel::new(app, canvas::show);
    home.room(egui::vec2(1000.0, 2400.0));
    home.frame();
    home
}

/// An app with `doc.vectorcraft` saved in a fresh folder `name`, open in the first tab, and an
/// untitled document active in the second → (app, folder, document path).
fn saved_and_another(name: &str) -> (VectorcraftApp, std::path::PathBuf, String) {
    let services = crate::Services {
        read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), services);
    let d = std::env::temp_dir().join(format!("vc-reopen-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join("doc.vectorcraft").to_string_lossy().to_string();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("file.saveAs", json!({"path": path})).unwrap();
    app.run("file.new", json!({})).unwrap();
    assert_eq!((app.session.documents().len(), app.session.active_index()), (2, Some(1)));
    (app, d, path)
}

/// Opens a prompt on the app's window host in a frame, standing in for a dialog that acts on the active document.
fn open_prompt(app: &mut VectorcraftApp, ctx: &egui::Context) {
    *app.ui_ctx_mut() = Some(ctx.clone());
    let host = app.dialogs().expect("the window's dialog host");
    host.with(|h| h.open(StandardPrompt::custom("A dialog")));
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| host.with(|h| h.run(ui)));
    out.textures_delta.clear();
}

/// Closes the prompt [`open_prompt`] opened, as Cancel would.
fn close_prompt(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let host = app.dialogs().expect("the window's dialog host");
    host.with(|h| h.cancel::<StandardPrompt>(ctx));
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| host.with(|h| h.run(ui)));
    out.textures_delta.clear();
}
