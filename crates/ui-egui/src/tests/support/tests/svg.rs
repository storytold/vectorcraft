pub(crate) type Written = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

/// The most save panels one test answers.
const SAVES: usize = 32;

/// An app with a window and a rectangle whose save panels answer `picked`; the writer records its files.
pub(crate) fn app(picked: &str) -> (VectorcraftApp, Written) {
    let written = Written::default();
    let w = written.clone();
    let services = Services {
        write: Some(Box::new(move |p: &str, b: &[u8]| {
            w.borrow_mut().push((p.to_string(), b.to_vec()));
            Ok(())
        })),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(Session::new(), services);
    let ctx = crate::testing::ui_context();
    *app.ui_ctx_mut() = Some(ctx.clone());
    let saved = Picked::Saved { path: PathBuf::from(picked), file_type: None };
    app.host = Arc::new(app.host.with_files(Arc::new(ScriptedFiles::answering(std::iter::repeat_n(saved, SAVES)))));
    Host::clone(&app.host).install(&ctx);
    app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 30})).unwrap();
    (app, written)
}

/// Runs what a frame runs for an answered save panel: its continuation, then the save.
pub(crate) fn picked(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().expect("a window");
    poll(app, &ctx);
}
