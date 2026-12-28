/// An app that reads and writes real files.
fn app() -> VectorcraftApp {
    let services = Services {
        read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    crate::testing::windowed(VectorcraftApp::new(Session::new(), services))
}

fn run(app: &mut VectorcraftApp, id: &str, params: Value) -> Value {
    app.run(id, params).unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn new_doc(app: &mut VectorcraftApp, name: &str) {
    run(app, "file.new", json!({"width": 100, "height": 100, "name": name}));
}

fn rect(app: &mut VectorcraftApp) {
    run(app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20}));
}

/// Makes a document with one rectangle, saves it as `name` in `folder` and leaves it open → its path.
fn saved(app: &mut VectorcraftApp, folder: &Path, name: &str) -> String {
    let path = folder.join(name).to_string_lossy().into_owned();
    new_doc(app, name);
    rect(app);
    run(app, "file.saveAs", json!({"path": path}));
    crate::background::wait_all(app);
    path
}

/// Closes the document in tab `index`, with Don't Save when it asks.
fn close(app: &mut VectorcraftApp, index: usize) {
    if run(app, "file.close", json!({"index": index})).get("pending").is_some() {
        dont_save(app);
    }
}

fn dont_save(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().unwrap();
    app.dialogs().unwrap().with(|h| {
        h.get_mut::<HostedUnsavedChangesDialog>().expect("the question is open").set_answer(CloseAnswer::DontSave);
        assert!(h.confirm::<HostedUnsavedChangesDialog>(&ctx));
    });
    crate::dialogs::host::pump(app, &ctx);
}

fn titles(app: &VectorcraftApp) -> Vec<String> {
    app.session.documents().iter().map(|d| d.title()).collect()
}

fn listed(app: &VectorcraftApp) -> Vec<String> {
    app.session.closed_documents().iter().map(|c| c.title().to_owned()).collect()
}

fn objects(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().doc.node_count()
}

/// Writes the file at `path` again with one rectangle more, as another app would.
fn change_on_disk(path: &str) {
    let mut other = app();
    io::open_path(&mut other, path).unwrap();
    rect(&mut other);
    run(&mut other, "file.save", json!({}));
    crate::background::wait_all(&mut other);
}
