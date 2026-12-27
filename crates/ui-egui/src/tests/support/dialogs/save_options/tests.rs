type Written = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

/// A desktop app whose save panel answers `picked` and records what it was shown.
fn desktop(picked: &'static str) -> (VectorcraftApp, Written, Rc<RefCell<Vec<PickRequest>>>) {
    let (written, picks) = (Written::default(), Rc::new(RefCell::new(vec![])));
    let (w, p) = (written.clone(), picks.clone());
    let services = Services {
        write: Some(Box::new(move |path: &str, b: &[u8]| {
            w.borrow_mut().push((path.to_string(), b.to_vec()));
            Ok(())
        })),
        ..Default::default()
    };
    let mut app = with_art(services);
    save_panel(&mut app, move |request| {
        p.borrow_mut().push(request.clone());
        Some(picked.to_string())
    });
    (app, written, picks)
}

fn with_art(services: Services) -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
    app
}

/// One headless frame: the app's pass, the dialog layer's pump, then the save panels answer.
fn frame(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().unwrap();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| app.ui(ui));
    out.textures_delta.clear();
    super::super::host::pump(app, &ctx);
    answer_saves(app);
}

/// Runs `f` on the window's dialog host.
fn host<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost) -> R) -> R {
    app.dialogs().expect("the test app has a window").with(f)
}

fn top(app: &mut VectorcraftApp) -> craft::ui::dialog::DialogId {
    host(app, |h| h.open_dialogs().last().map(|d| d.id)).expect("a dialog is open")
}

/// The open dialog's values.
fn dialog(app: &mut VectorcraftApp) -> DialogFields {
    let id = top(app);
    host(app, |h| h.get_by_id::<HostedParamDialog>(id).map(|d| d.fields().clone())).expect("a parameter dialog")
}

/// Sets a value as a person editing that row would.
fn set(app: &mut VectorcraftApp, key: &str, value: Value) {
    let (ctx, id) = (app.ui_ctx().clone().unwrap(), top(app));
    host(app, |h| h.set_json_field(&ctx, id, key, value)).unwrap_or_else(|e| panic!("{key}: {e}"));
}

/// Presses OK; whether the dialog took it.
fn ok(app: &mut VectorcraftApp) -> bool {
    let (ctx, id) = (app.ui_ctx().clone().unwrap(), top(app));
    let took = host(app, |h| h.confirm_by_id(&ctx, id));
    frame(app);
    frame(app);
    // A held OK reports `false` at the press; the app's answer then closes the dialog.
    took || host(app, |h| h.open_dialogs().iter().all(|d| d.id != id))
}

/// Runs the save command `cmd`: its save panel answers in the next frame, and the key of the dialog that follows.
fn save_as(app: &mut VectorcraftApp, cmd: &str) -> Option<String> {
    app.run(cmd, json!({})).unwrap();
    frame(app);
    host(app, |h| h.open_dialogs().last().and_then(|d| d.key.clone()))
}

fn open_dialogs(app: &mut VectorcraftApp) -> usize {
    host(app, |h| h.open_dialogs().len())
}

/// A browser app embedded in a page that hands it files, with File Handling ›
/// `hostSaveInPlace` set to `save_in_place`.
fn hosted(save_in_place: bool) -> (VectorcraftApp, Written, crate::services::Inbox) {
    let (written, page) = (Written::default(), crate::services::Inbox::default());
    let w = written.clone();
    let services = Services {
        download: Some(Box::new(move |name: &str, b: &[u8]| {
            w.borrow_mut().push((name.to_string(), b.to_vec()));
            Ok(())
        })),
        page_inbox: Some(page.clone()),
        host_bridge: true,
        ..Default::default()
    };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("prefs.set", json!({"key": "hostSaveInPlace", "value": save_in_place})).unwrap();
    (app, written, page)
}

/// The page hands over `name`, and the app opens it, then draws on it.
fn host_opens(app: &mut VectorcraftApp, page: &crate::services::Inbox, name: &str, bytes: &[u8]) {
    page.lock().unwrap().push((name.to_string(), bytes.to_vec()));
    app.drain_inbox();
    frame(app);
    app.run("shape.ellipse", json!({"x": 50, "y": 10, "width": 20, "height": 20})).unwrap();
}

const HOSTED_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80"><rect x="10" y="10" width="30" height="20"/></svg>"#;

/// Opens `figure.svg` and a second document whose file name is also `figure.svg` from the page, and
/// starts Save of the second one, which suggests `figure-2.svg`; answers the second one's index.
fn suggesting_figure_2(app: &mut VectorcraftApp, page: &crate::services::Inbox) -> usize {
    host_opens(app, page, "figure.svg", HOSTED_SVG);
    host_opens(app, page, "copy.svg", HOSTED_SVG);
    app.session.doc_mut().unwrap().path = Some("drafts/figure.svg".into());
    let index = app.session.active_index().unwrap();
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], KIND);
    frame(app);
    assert_eq!(dialog(app).text("path"), Some("figure-2.svg"));
    index
}
