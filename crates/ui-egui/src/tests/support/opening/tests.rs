/// Wait until every file being opened has been read, then open the files that may open now.
pub(crate) fn open_ready(app: &mut VectorcraftApp) {
    wait_read(app);
    poll(app);
}

/// A document's bytes, `title` naming it.
fn bytes(title: &str) -> Vec<u8> {
    let mut d = vectorcraft_doc::Document::new(120.0, 80.0);
    d.title = title.into();
    vectorcraft_format::save(&d, false)
}

/// A window with a document and the Image Trace panel showing in its icon column's flyout ([`panel_in_flyout`]) → the
/// app and a runner of whole app frames.
pub(crate) fn with_panel_in_flyout() -> (VectorcraftApp, impl FnMut(&mut VectorcraftApp)) {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
    panel_in_flyout(app)
}

/// `app` in a window (the one it has, or a new one) with the Image Trace panel showing in its icon column's flyout → the
/// app and a runner of whole app frames.
pub(crate) fn panel_in_flyout(app: VectorcraftApp) -> (VectorcraftApp, impl FnMut(&mut VectorcraftApp)) {
    let mut app = if app.ui_ctx().is_some() { app } else { crate::testing::windowed(app) };
    let ctx = app.ui_ctx().clone().expect("a window");
    let mut time = 0.0;
    let mut frame = move |app: &mut VectorcraftApp| {
        time += 0.05;
        crate::testing::app_frame(app, &ctx, egui::RawInput { time: Some(time), ..Default::default() });
    };
    frame(&mut app);
    app.run("window.panel.dock", json!({"panel": "imageTrace", "onto": "gradient"})).unwrap();
    for _ in 0..3 {
        frame(&mut app);
    }
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the panel shows in its icon column's flyout");
    assert_only_the_flyout(&app);
    (app, frame)
}

/// The flyout is open as a popup layer, and nothing else that takes the keys is.
pub(crate) fn assert_only_the_flyout(app: &VectorcraftApp) {
    assert!(app.any_dialog_open(), "the flyout is open as a popup");
    assert!(!app.dialog_has_keys(), "no modal dialog or other popup is open");
}

/// The keys of the open dialogs.
fn dialog_keys(app: &VectorcraftApp) -> Vec<String> {
    open_dialogs(app).into_iter().filter_map(|d| d.key).collect()
}
