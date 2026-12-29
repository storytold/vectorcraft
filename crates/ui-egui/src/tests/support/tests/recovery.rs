/// An app keeping its copies in `store`, with a modified document.
fn app_with(store: &Arc<MemoryStore>, services: Services) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Services { recovery_store: Some(store.clone()), ..services });
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    app
}

fn copies(store: &MemoryStore) -> usize {
    store.list().unwrap().iter().filter(|n| n.ends_with(".vectorcraft")).count()
}

/// An app launched over `store` with a window to show dialogs in.
fn launch(store: &Arc<MemoryStore>) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Services { recovery_store: Some(store.clone()), ..Default::default() });
    app.adopt_context(&crate::testing::ui_context());
    app
}

/// One pass of the window's dialog layer, then the per-frame result pump.
fn frame(app: &mut VectorcraftApp) {
    let (Some(ctx), Some(host)) = (app.ui_ctx().clone(), app.dialogs()) else { panic!("an app with a window") };
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| host.with(|h| h.run(ui)));
    out.textures_delta.clear();
    dialogs::host::pump(app, &ctx);
}

/// Is a dialog of type `D` open?
fn is_open<D: StackDialog>(app: &VectorcraftApp) -> bool {
    app.dialogs().is_some_and(|d| d.with(|h| h.get::<D>().is_some()))
}

/// Sets the dialog's `choice` field when given, answers its accepting button, and pumps the answer.
fn answer<D: StackDialog>(app: &mut VectorcraftApp, choice: Option<&str>) {
    let (Some(ctx), Some(host)) = (app.ui_ctx().clone(), app.dialogs()) else { panic!("an app with a window") };
    host.with(|h| {
        let id = h.get::<D>().map(|d| d.id()).expect("the dialog is open");
        if let Some(choice) = choice {
            h.set_json_field(&ctx, id, "choice", json!(choice)).unwrap();
        }
        assert!(h.confirm_by_id(&ctx, id));
    });
    dialogs::host::pump(app, &ctx);
}

/// An app keeping its copies in `folder` (the folder the app sets) or the one the preference
/// names, with a modified document, a recovery round every 2 minutes and the clock started.
fn app_in_folder(folder: &str, services: Services) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), services);
    app.session.recovery.set_default_folder(Some(folder.to_string()));
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    app.session.prefs.autosave_interval = 2;
    recovery::tick(&mut app, 0.0);
    app
}

/// A fresh empty folder for test `name`.
fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("vc-ui-recovery-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Services that write recovery copies on the background worker.
fn on_the_worker() -> Services {
    Services { write_shared: Some(Arc::new(|_: &str, _: &[u8]| Ok(()))), ..Default::default() }
}
