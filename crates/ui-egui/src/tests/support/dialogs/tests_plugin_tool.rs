/// An app with a window, where the dialogs open, and tool plug-in `id`, which joins `group` and has
/// the parameters `params`, installed.
fn app(id: &str, group: &str, params: Value) -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    install(&mut app, id, group, params);
    app
}

fn install(app: &mut VectorcraftApp, id: &str, group: &str, params: Value) {
    let permissions = json!(["doc.write", "ui.tool"]);
    let manifest = json!({
        "id": id, "name": "Ray", "version": "1.0.0", "abi": 1, "api": 8, "kind": "tool", "toolGroup": group, "permissions": permissions, "params": params,
    });
    app.session.allow_plugin_grants_from_requests();
    let data = vectorcraft_format::base64_encode(&wat::parse_str(tpl::tool(&manifest.to_string(), &[("down", "{}"), ("up", "{}")])).unwrap());
    app.run("plugin.install", json!({"dataBase64": data, "grant": permissions, "replace": true})).unwrap();
}
