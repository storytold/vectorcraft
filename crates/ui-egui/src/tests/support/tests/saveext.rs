type Written = Rc<RefCell<Vec<String>>>;

/// An app over `services` with a held save panel and a document holding one rectangle.
fn with_document(services: Services) -> (VectorcraftApp, Picker) {
    let mut app = VectorcraftApp::new(Session::new(), services);
    let picker = scripted(&mut app);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
    (app, picker)
}

/// An app whose writer records the paths it is given.
fn saving_app() -> (VectorcraftApp, Picker, Written) {
    let written = Written::default();
    let w = written.clone();
    let (app, picker) = with_document(Services {
        write: Some(Box::new(move |p: &str, _: &[u8]| {
            w.borrow_mut().push(p.to_string());
            Ok(())
        })),
        ..Default::default()
    });
    (app, picker, written)
}

/// An app in a folder of its own named after `tag`, where files are written and found → (the app, the folder).
fn on_disk(tag: &str) -> (VectorcraftApp, Picker, PathBuf) {
    let dir = std::env::temp_dir().join(format!("vc-saveext-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (app, picker) = with_document(Services {
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        exists: Some(Arc::new(|p: &str| Path::new(p).exists())),
        ..Default::default()
    });
    (app, picker, dir)
}

fn in_dir(dir: &Path, name: &str) -> String {
    dir.join(name).to_string_lossy().into_owned()
}

fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn last(w: &Written) -> String {
    w.borrow().last().cloned().unwrap_or_default()
}

fn poll(app: &mut VectorcraftApp) {
    picks::poll(app, &crate::testing::ui_context());
}

/// The index of the file type with extension `ext` in the last save panel's list.
fn type_index(picker: &Picker, ext: &str) -> Option<usize> {
    picker.requests().last()?.filters.iter().position(|f| f.extensions.iter().any(|e| e == ext))
}

/// Press OK (or Cancel) on the top dialog after setting `fields`.
fn answer_top(app: &mut VectorcraftApp, fields: &[(&str, Value)], ok: bool) {
    let id = open_dialogs(app).pop().map(|d| d.id).expect("a dialog is open");
    answer_dialog(app, id, fields, ok);
    if !ok {
        cancel_dialog(app, id);
    }
}

/// Run `run`, which opens a save panel, and answer the panel with `path` and the file type with
/// extension `ext` (macOS and the Linux portal report it; Windows answers `None`).
fn save_via<R, E>(
    app: &mut VectorcraftApp,
    picker: &Picker,
    run: impl FnOnce(&mut VectorcraftApp) -> Result<R, E>,
    (path, ext): (&str, Option<&str>),
) {
    // The reply is pending, or an error saying the command waits for its panel.
    let _ = run(app);
    let file_type = ext.map(|e| type_index(picker, e).expect("the panel offers the picked type"));
    picker.answer_saved(path, file_type);
    poll(app);
}

/// [`save_via`] for a command.
fn save_with(app: &mut VectorcraftApp, picker: &Picker, cmd: &str, params: Value, answer: (&str, Option<&str>)) {
    save_via(app, picker, |a| a.run(cmd, params), answer);
}

/// Export As with `params`: its own dialog's OK asks for the file.
fn export_as(app: &mut VectorcraftApp, params: Value) -> Result<Value, String> {
    let r = app.run("file.exportAs", params)?;
    answer_top(app, &[], true);
    Ok(r)
}

/// An [`on_disk`] app with a second, 200 by 160 document behind the first, 100 by 100 one, whose Save for Web to the
/// name `art` asks whether to replace the `art.png` that is there → (the app, the folder, that file).
fn web_export_asking(tag: &str) -> (VectorcraftApp, PathBuf, PathBuf) {
    let (mut app, picker, dir) = on_disk(tag);
    let art = dir.join("art.png");
    std::fs::write(&art, b"the old art").unwrap();
    app.run("file.new", json!({"width": 200, "height": 160})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    save_with(&mut app, &picker, "file.saveForWeb", json!({"format": "png24"}), (&in_dir(&dir, "art"), None));
    assert_eq!(replace_asked(&app).as_deref(), Some("art.png"));
    (app, dir, art)
}

/// The file name the last save panel suggested.
fn suggested_name(picker: &Picker) -> Option<String> {
    picker.requests().last()?.file_name.clone()
}

/// The folder the last save panel opened in.
fn panel_folder(picker: &Picker) -> Option<PathBuf> {
    picker.requests().last()?.directory.clone()
}
