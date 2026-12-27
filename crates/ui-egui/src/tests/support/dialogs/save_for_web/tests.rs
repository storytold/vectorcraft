pub(super) type Log = Rc<RefCell<Vec<String>>>;

/// An app with a 60×40 pt document (an ellipse), whose save panel answers `<dir>/<suggested name>`; `web`
/// downloads instead (into the log). Its window context is the one [`frame`] runs.
pub(super) fn app(dir: &std::path::Path, web: bool) -> (VectorcraftApp, Log) {
    let log = Log::default();
    let l = log.clone();
    let mut services = Services::default();
    if web {
        services.download = Some(Box::new(move |name: &str, b: &[u8]| {
            l.borrow_mut().push(format!("download {name} {}", b.len()));
            Ok(())
        }));
    }
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    #[cfg(not(target_arch = "wasm32"))]
    {
        app.services.write_new = Some(crate::testing::new_file_writer());
    }
    // The files go to disk, where the tests read them back.
    app.services.write = Some(Box::new(|path: &str, bytes: &[u8]| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    let dir = dir.to_path_buf();
    save_panel(&mut app, move |p| Some(dir.join(p.file_name.as_deref().unwrap_or_default()).to_string_lossy().into_owned()));
    app.run("file.new", json!({"width": 60, "height": 40})).unwrap();
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    app.run("shape.ellipse", json!({"x": 5, "y": 4, "width": 30, "height": 20})).unwrap();
    app.run("paint.setFill", json!({"color": "#cc3300"})).unwrap();
    (app, log)
}

/// Two distinct export regions: 60×40 red and 32×24 blue, with no antialiased edges at the sample.
fn two_artboards(dir: &std::path::Path) -> VectorcraftApp {
    let (mut app, _) = app(dir, false);
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 60, "height": 40})).unwrap();
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    app.run("artboard.new", json!({"x": 100, "y": 0, "width": 32, "height": 24})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 0, "width": 32, "height": 24})).unwrap();
    app.run("paint.setFill", json!({"color": "#0000ff"})).unwrap();
    app
}

pub(super) fn host(app: &VectorcraftApp) -> WindowDialogs {
    app.dialogs().expect("the app has a window")
}

pub(super) fn is_open(app: &VectorcraftApp) -> bool {
    host(app).with(|h| h.get::<HostedSaveForWeb>().is_some())
}

pub(super) fn id(app: &VectorcraftApp) -> DialogId {
    host(app).with(|h| h.get::<HostedSaveForWeb>().map(StackDialog::id)).expect("Save for Web is open")
}

/// The open dialog's values, as automation lists them.
fn fields(app: &VectorcraftApp) -> Value {
    host(app).with(|h| h.get::<HostedSaveForWeb>().and_then(StackDialog::json_fields)).expect("the dialog lists its values")
}

/// Sets the field `key` as the user editing that control would.
pub(super) fn set(app: &mut VectorcraftApp, key: &str, value: Value) {
    let ctx = app.ui_ctx().clone().expect("the app has a window");
    let id = id(app);
    host(app).with(|h| h.set_json_field(&ctx, id, key, value)).unwrap();
}

/// One frame of the host and the pump; returns what the frame asked the platform to open.
fn frame_opened(app: &mut VectorcraftApp) -> Vec<String> {
    let ctx = app.ui_ctx().clone().expect("the app has a window");
    let host = host(app);
    let mut out = ctx.run_ui(Default::default(), |ui| {
        // The app's tick sends the URLs it was asked to open, as the hosts run it before the window draws.
        app.tick(ui.ctx());
        host.with(|h| h.run(ui));
        crate::dialogs::host::pump(app, ui.ctx());
    });
    out.textures_delta.clear();
    out.platform_output
        .commands
        .iter()
        .filter_map(|c| match c {
            egui::OutputCommand::OpenUrl(o) => Some(o.url.clone()),
            _ => None,
        })
        .collect()
}

pub(super) fn frame(app: &mut VectorcraftApp) {
    frame_opened(app);
}

/// Enough frames for a request to be filed, answered and shown.
pub(super) fn settle(app: &mut VectorcraftApp) {
    for _ in 0..4 {
        frame(app);
    }
}

/// The URLs the next frame asks the platform to open.
fn opened(app: &mut VectorcraftApp) -> Vec<String> {
    frame_opened(app)
}

/// Presses Save… (the dialog asks for a path, the scripted panel answers, the dialog closes and the
/// pump writes the files).
pub(super) fn confirm(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().expect("the app has a window");
    let id = id(app);
    host(app).with(|h| h.confirm_by_id(&ctx, id));
    settle(app);
    answer_saves(app);
    settle(app);
}

pub(super) fn save(app: &mut VectorcraftApp) {
    confirm(app);
    assert!(!is_open(app), "Save closes the dialog");
}

fn pixels(path: impl AsRef<std::path::Path>) -> image::RgbaImage {
    image::open(path).unwrap().to_rgba8()
}

/// The bytes of the `document.exportForWeb.preview` encode of `params`.
fn encoded_bytes(app: &mut VectorcraftApp, params: Value) -> u64 {
    app.session.execute("document.exportForWeb.preview", &params).unwrap()["bytes"].as_u64().unwrap()
}
