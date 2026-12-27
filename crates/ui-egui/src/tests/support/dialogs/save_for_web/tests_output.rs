fn output_id() -> DialogId {
    dialog_id(KIND)
}

/// The open dialog's values; `None` while it is closed.
fn fields(app: &VectorcraftApp) -> Option<Value> {
    host(app).with(|h| h.get_mut_by_id::<HostedParamDialog>(output_id()).and_then(|d| craft::ui::dialog::StackDialog::json_fields(d)))
}

fn edit(app: &mut VectorcraftApp, key: &str, value: Value) {
    let ctx = app.ui_ctx().clone().expect("the app has a window");
    host(app).with(|h| h.set_json_field(&ctx, output_id(), key, value)).unwrap_or_else(|e| panic!("{key}: {e}"));
}

/// Save for Web on an HTML page, with Output Settings open over it.
fn opened(dir: &std::path::Path, web: bool) -> VectorcraftApp {
    let (mut app, _) = app(dir, web);
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "html", json!(true));
    set(&mut app, "outputSettingsOpen", json!(true));
    settle(&mut app);
    app
}

fn confirm(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().expect("the app has a window");
    host(app).with(|h| h.confirm_by_id(&ctx, output_id()));
    settle(app);
}
