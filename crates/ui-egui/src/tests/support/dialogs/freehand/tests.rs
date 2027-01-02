fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app
}

/// The id of the open dialog `key`.
fn open_id(app: &VectorcraftApp, key: &str) -> DialogId {
    app.dialogs()
        .expect("a window")
        .with(|host| host.open_dialogs().into_iter().find(|d| d.key.as_deref() == Some(key)).map(|d| d.id))
        .unwrap_or_else(|| panic!("`{key}` is open"))
}

/// Opens `tool`'s Tool Options as the user does, sets `fields` through the open dialog, presses OK and lets the
/// held answer through.
fn set_through_dialog(app: &mut VectorcraftApp, tool: &str, fields: &[(&str, Value)]) {
    let key = app.run("tool.options", json!({"tool": tool})).unwrap()["dialog"].as_str().unwrap().to_owned();
    let (ctx, id) = (app.ui_ctx().clone().expect("a window"), open_id(app, &key));
    let host = app.dialogs().expect("a window");
    for (field, value) in fields {
        host.with(|host| host.set_json_field(&ctx, id, field, value.clone())).unwrap();
    }
    // The frames after OK take the held answer and close the dialog, before the next open.
    assert!(crate::dialogs::tests::confirm(app), "{tool}: OK closes the dialog");
}
