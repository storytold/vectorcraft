/// A 10 pt line from (100, 150) to (300, 150) with a 4 + 4 pt width point in the middle.
fn app() -> (VectorcraftApp, u64) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = app.run("shape.line", json!({"x1": 100, "y1": 150, "x2": 300, "y2": 150})).unwrap()["id"].as_u64().unwrap();
    app.run("stroke.set", json!({"ids": [id], "weight": 10})).unwrap();
    app.run("stroke.widthPoint.set", json!({"id": id, "t": 0.5, "left": 4, "right": 4})).unwrap();
    (app, id)
}

fn points(app: &VectorcraftApp, id: u64) -> Vec<(f64, f64, f64)> {
    let st = app.session.active().unwrap().doc.node(NodeId(id)).unwrap().appearance.stroke().unwrap().clone();
    let round = |v: f64| (v * 1e9).round() / 1e9;
    st.profile.map(|p| p.points.into_iter().map(|(t, l, r)| (round(t), round(l), round(r))).collect()).unwrap_or_default()
}

/// Runs `f` on the window's dialog host.
fn host<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost) -> R) -> R {
    app.dialogs().expect("the app has a window").with(f)
}

/// Sets `field` of the open dialog as `ui.dialog.set` does.
fn try_set(app: &VectorcraftApp, field: &str, value: Value) -> Result<(), String> {
    let ctx = app.ui_ctx().clone().expect("the app has a window");
    host(app, |host| host.set_json_field(&ctx, dialog_id(KIND), field, value))
}

/// [`try_set`] for a value the dialog takes.
fn set(app: &VectorcraftApp, field: &str, value: Value) {
    try_set(app, field, value).unwrap();
}

/// Presses OK (`choice` `"ok"`) or Delete (`"delete"`) as `ui.dialog.confirm` does, and runs the app's pump,
/// which answers the held press. A press the app refused is the reason it gave; the dialog stays open then.
fn press(app: &mut VectorcraftApp, choice: &str) -> Result<(), String> {
    let ctx = app.ui_ctx().clone().expect("the app has a window");
    let id = dialog_id(KIND);
    set(app, "choice", json!(choice));
    host(app, |host| host.confirm_by_id(&ctx, id));
    crate::dialogs::host::pump(app, &ctx);
    match host(app, |host| host.held_state(id)) {
        Some(HeldOk::Accepted) => {
            host(app, |host| host.confirm_by_id(&ctx, id));
            Ok(())
        }
        Some(HeldOk::Refused(reason)) => Err(reason.as_str().to_owned()),
        _ => Ok(()),
    }
}

/// Presses OK.
fn ok(app: &mut VectorcraftApp) -> Result<(), String> {
    press(app, "ok")
}

/// Presses Delete.
fn delete(app: &mut VectorcraftApp) -> Result<(), String> {
    press(app, "delete")
}

/// A press the app is to refuse: Delete for `"delete"`, otherwise OK after setting the side width `field` to 5 pt.
fn press_field(app: &mut VectorcraftApp, field: &str) -> Result<(), String> {
    if field == "delete" {
        return delete(app);
    }
    set(app, field, json!(5));
    ok(app)
}

fn creation_history(app: &VectorcraftApp) -> (usize, usize, bool) {
    let st = app.session.doc().unwrap();
    (st.history.undo.len(), st.history.redo.len(), st.is_dirty())
}

/// [`app`]'s line with a discontinuous point in the middle: 4 + 4 pt before it, 2 + 6 pt after it.
fn pair_app() -> (VectorcraftApp, u64) {
    let (mut app, id) = app();
    app.run("stroke.widthProfile.set", json!({"ids": [id], "points": [[0, 1, 1], [0.5, 0.8, 0.8], [0.5, 0.4, 1.2], [1, 1, 1]]})).unwrap();
    app.session.doc_mut().unwrap().mark_saved();
    (app, id)
}

/// A circle (center (200, 150), radius 100) with a 20 pt stroke.
fn closed_app() -> (VectorcraftApp, u64) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = app.run("shape.ellipse", json!({"x": 100, "y": 50, "width": 200, "height": 200})).unwrap()["id"].as_u64().unwrap();
    app.run("stroke.set", json!({"ids": [id], "weight": 20})).unwrap();
    (app, id)
}

/// [`app`]'s line with width points at a quarter (4 + 2 pt), the middle (4 + 4 pt) and three
/// quarters (2 + 6 pt).
fn three_app() -> (VectorcraftApp, u64) {
    let (mut app, id) = app();
    let points = json!([[0, 1, 1], [0.25, 0.8, 0.4], [0.5, 0.8, 0.8], [0.75, 0.4, 1.2], [1, 1, 1]]);
    app.run("stroke.widthProfile.set", json!({"ids": [id], "points": points})).unwrap();
    app.session.doc_mut().unwrap().mark_saved();
    (app, id)
}
