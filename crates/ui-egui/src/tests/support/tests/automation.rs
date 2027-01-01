/// A folder holding `in` (the read root, with `a.svg`), `out` (the write root) and `outside`
/// (with `b.svg`), and an app with the desktop's file services confined to `in` and `out`.
fn confined(tag: &str) -> (VectorcraftApp, std::sync::mpsc::Sender<ControlRequest>, PathBuf) {
    confined_with(tag, None)
}

/// [`confined`], with `write_shared` as the thread-safe writer that Background Save and Background
/// Export use.
fn confined_with(tag: &str, write_shared: Option<SharedWriteFn>) -> (VectorcraftApp, std::sync::mpsc::Sender<ControlRequest>, PathBuf) {
    let base = std::env::temp_dir().join(format!("vc-ui-roots-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    for d in ["in", "out", "outside"] {
        std::fs::create_dir_all(base.join(d)).unwrap();
    }
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><rect width="20" height="10"/></svg>"#;
    std::fs::write(base.join("in/a.svg"), svg).unwrap();
    std::fs::write(base.join("outside/b.svg"), svg).unwrap();
    let services = Services {
        read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))),
        open_reader: Some(Box::new(crate::testing::open_file)),
        write: Some(Box::new(|p: &str, b: &[u8]| vectorcraft_format::write_atomic(Path::new(p), b).map_err(|e| e.to_string()))),
        write_shared,
        ..Default::default()
    };
    let roots = AutomationRoots::new(&[&base.join("in")], &[&base.join("out")]).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services).with_control(rx).with_automation_roots(roots));
    (app, tx, base)
}

fn s(p: PathBuf) -> String {
    p.to_string_lossy().into_owned()
}

/// One request through the control channel, as the app's frame runs it on its window's context (one of
/// its own without a window), with the dialogs' pump after it. A reply that waits for injected input
/// comes once passes of that context have taken it.
fn request(app: &mut VectorcraftApp, tx: &std::sync::mpsc::Sender<ControlRequest>, method: &str, params: Value) -> Value {
    let ctx = app.ui_ctx().clone().unwrap_or_default();
    let (req, reply) = ControlRequest::new(method, params);
    tx.send(req).unwrap();
    for _ in 0..8 {
        app.run_control(&ctx);
        // Between passes: the empty pass below runs the injected input, with no app UI to answer for it.
        app.poll_input(&ctx);
        crate::dialogs::host::pump(app, &ctx);
        if let Ok(r) = reply.try_recv() {
            return r;
        }
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
    }
    reply.try_recv().unwrap()
}

/// An app with a control channel and a new document.
fn controlled() -> (VectorcraftApp, std::sync::mpsc::Sender<ControlRequest>) {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()).with_control(rx));
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    (app, tx)
}

/// The fields of the top dialog, as automation lists them.
fn dialog_fields(app: &VectorcraftApp) -> Option<Value> {
    open_dialogs(app).pop().and_then(|dialog| dialog.fields)
}

/// The objects on the document's first layer.
fn objects(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().doc.layers[0].children().map_or(0, |c| c.len())
}

/// The left edge and width of the first object on the document's first layer.
fn first_object(app: &VectorcraftApp) -> (f64, f64) {
    let b = app.session.doc().unwrap().doc.layers[0].children().unwrap()[0].geometric_bounds().unwrap();
    (b.x0, b.width())
}

/// Each of `sets` sent as `ui.dialog.set` is refused, sets no field, and runs nothing.
fn refused_sets(app: &mut VectorcraftApp, tx: &std::sync::mpsc::Sender<ControlRequest>, sets: &[Value]) {
    for set in sets {
        let before = (dialog_fields(app), objects(app));
        let r = request(app, tx, "ui.dialog.set", set.clone());
        assert_eq!(r["ok"], false, "{set}: {r}");
        assert_eq!((dialog_fields(app), objects(app)), before, "{set}: no field changes, the dialog stays open and nothing ran");
    }
}
