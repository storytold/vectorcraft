type Harness = egui_kittest::Harness<'static, VectorcraftApp>;

/// An app with a selected 50 × 50 square at (20, 20).
fn square_app() -> (VectorcraftApp, NodeId) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("select.all", json!({})).unwrap();
    (app, NodeId(id))
}

/// A harness that shows the dialog host and runs the module pumps each frame.
// PLAN: assumed `adopt_context(&Context)` and that `DialogHost::run` over the window's host stands for the shell pass.
fn start(app: VectorcraftApp) -> Harness {
    let mut ready = false;
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(900.0, 700.0)).build_ui_state(
        move |ui, app: &mut VectorcraftApp| {
            if !std::mem::replace(&mut ready, true) {
                crate::testing::install(ui.ctx());
                app.adopt_context(ui.ctx());
                return;
            }
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| host.run(ui));
            }
            pump(app, ui.ctx());
            crate::dialogs::host::pump(app, ui.ctx());
        },
        app,
    );
    h.run_steps(2);
    h
}

fn id(h: &Harness) -> DialogId {
    h.state().transform_each_id().expect("Transform Each is open")
}

fn set(h: &mut Harness, key: &str, value: Value) {
    let (ctx, id) = (h.ctx.clone(), id(h));
    h.state().dialogs().unwrap().with(|host| host.set_json_field(&ctx, id, key, value)).unwrap();
}

fn field(h: &Harness, key: &str) -> Option<FieldValue> {
    let id = id(h);
    h.state().dialogs().unwrap().with(|host| host.get_by_id::<HostedParamDialog>(id).and_then(|d| d.fields().get(key).cloned()))
}

fn number(h: &Harness, key: &str) -> f64 {
    match field(h, key) {
        Some(FieldValue::Number(n)) => n,
        Some(FieldValue::Int(n)) => n as f64,
        other => panic!("{key} is {other:?}"),
    }
}

fn confirm(h: &mut Harness) {
    let (ctx, id) = (h.ctx.clone(), id(h));
    assert!(h.state().dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id)) || h.state().transform_each_id().is_some());
    h.run_steps(3);
}

fn open_with_two_documents() -> (Harness, NodeId) {
    let (mut app, first) = square_app();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 70, "y": 50, "width": 30, "height": 65})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    let mut h = start(app);
    open(h.state_mut());
    h.run_steps(2);
    (h, first)
}

/// A harness on a saved copy of [`square_app`], with Transform Each open on it. The directory
/// holds the saved file.
fn open_on_a_saved_document(tag: &str) -> (Harness, NodeId, vectorcraft_testkit::TempDir) {
    let (mut app, id) = square_app();
    let dir = vectorcraft_testkit::TempDir::new(tag);
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
    let mut h = start(app);
    open(h.state_mut());
    h.run_steps(2);
    (h, id, dir)
}

/// Reverts the document to its saved copy and selects the restored square again.
fn revert_and_reselect(h: &mut Harness) {
    h.state_mut().run("file.revert", json!({"confirmed": true})).unwrap();
    h.state_mut().run("select.all", json!({})).unwrap();
    h.run_steps(2);
}

const REVERTED: &str = "The document was reverted. Reopen this dialog to continue.";

/// Asserts that the held OK was refused because the document was reverted, under the rows and
/// on the status line.
fn assert_refused_for_the_revert(h: &Harness) {
    assert_eq!(h.state().ui.status, REVERTED, "the status line reports the revert");
    let id = id(h);
    let held = h.state().dialogs().unwrap().with(|host| host.held_state(id));
    assert!(
        matches!(&held, Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str() == REVERTED),
        "OK is refused for the revert, the held state is {held:?}"
    );
}
