/// An app that reads and writes real files.
fn app() -> VectorcraftApp {
    let services = Services {
        read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    crate::testing::windowed(VectorcraftApp::new(Session::new(), services))
}

/// A fresh folder for one test.
fn dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("vc-ui-save-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn rect(app: &mut VectorcraftApp) {
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
}

fn objects(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().doc.node_count()
}

/// Press OK (or Cancel) on the dialog or question open on top.
fn answer_top(app: &mut VectorcraftApp, ok: bool) {
    let id = open_dialogs(app).pop().map(|d| d.id).expect("a dialog is open");
    if ok { answer_dialog(app, id, &[], true) } else { cancel_dialog(app, id) }
}

fn poll(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().expect("a window context");
    picks::poll(app, &ctx);
}

/// The app checks for files that are there, as the desktop app does.
fn checks_files_there(app: &mut VectorcraftApp) {
    app.services.exists = Some(std::sync::Arc::new(|p: &str| std::path::Path::new(p).exists()));
}

/// The files in `d` that an EPS save of `Art.eps` with Use Artboards wrote beside it, sorted.
fn artboard_files(d: &std::path::Path) -> Vec<String> {
    let mut files: Vec<String> = std::fs::read_dir(d)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("Art_")))
        .map(|p| p.to_string_lossy().to_string())
        .collect();
    files.sort();
    files
}
