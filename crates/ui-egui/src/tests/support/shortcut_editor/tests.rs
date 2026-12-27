/// Runs `f` again until no plug-in was installed or removed while it ran, and returns what it
/// returned. Other tests install and remove plug-ins at any time, and each changes the Effect
/// menu's rows.
fn with_steady_plugins<T>(mut f: impl FnMut() -> T) -> T {
    for _ in 0..100 {
        let revision = menus::plugin_revision();
        let r = f();
        if menus::plugin_revision() == revision {
            return r;
        }
    }
    panic!("the installed plug-ins kept changing");
}

/// An app whose window has drawn a frame, so the `shortcuts.*` commands have its keymap.
fn app() -> (VectorcraftApp, egui::Context) {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    let ctx = crate::testing::ui_context();
    crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
    (app, ctx)
}

/// The `shortcuts.list` row of entry `id`.
fn row(app: &mut VectorcraftApp, id: &str) -> Option<Value> {
    let rows = with_steady_plugins(|| app.run("shortcuts.list", json!({ "query": id })).unwrap());
    rows.as_array().and_then(|rows| rows.iter().find(|r| r["id"] == id).cloned())
}

/// A chord in VectorCraft's spelling, as the commands report it.
fn spelled(text: &str) -> String {
    parse_chord(text).unwrap().to_string()
}

/// The files a test's writer gets: (path, bytes).
type Files = std::rc::Rc<std::cell::RefCell<Vec<(String, Vec<u8>)>>>;

/// Gives `app` a writer that keeps what it writes; a path under `/missing/` can't be written.
fn writer(app: &mut VectorcraftApp) -> Files {
    let written: Files = Default::default();
    let w = written.clone();
    app.services.write = Some(Box::new(move |path: &str, b: &[u8]| {
        if path.starts_with("/missing/") {
            return Err(format!("can't write {path}"));
        }
        w.borrow_mut().push((path.to_string(), b.to_vec()));
        Ok(())
    }));
    written
}

fn imported_json() -> Vec<u8> {
    br#"{"format":"vectorcraft-shortcuts","version":1,"set":"Studio","overrides":{}}"#.to_vec()
}
