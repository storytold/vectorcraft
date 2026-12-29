/// The whole-number parameter `n` of [`filter`]: 0 to 10, 3 by default.
const N: &str = r#"{"n":{"type":"int","min":0,"max":10,"default":3}}"#;

/// An app with a new 200 × 200 pt document.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.allow_plugin_grants_from_requests();
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app
}

/// A filter `id` named `name` with `params` that adds a 30 pt wide triangle when it is given `n` 7,
/// and a 50 pt square otherwise.
fn filter(id: &str, name: &str, params: &str) -> Vec<u8> {
    let manifest = format!(r#"{{"id":"{id}","name":"{name}","version":"1","kind":"filter","params":{params}}}"#);
    let triangle = r#"{"objects":[{"path":{"subpaths":[{"closed":true,"anchors":[{"p":[0,0]},{"p":[30,0]},{"p":[15,20]}]}]}}]}"#;
    let square = r#"{"objects":[{"path":{"subpaths":[{"closed":true,"anchors":[{"p":[0,0]},{"p":[50,0]},{"p":[50,50]},{"p":[0,50]}]}]}}]}"#;
    wat::parse_str(tpl::when_given_else(&manifest, tpl::Given::Params, r#""n":7"#, triangle, square)).unwrap()
}

/// Installs `wasm`, in place of a plug-in with its id if there is one.
fn install(app: &mut VectorcraftApp, wasm: &[u8]) {
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(wasm), "replace": true})).unwrap();
}

/// The id of the dialog on top of the host.
fn top(app: &VectorcraftApp) -> Option<egui::Id> {
    app.dialogs()?.with(|host| host.open_dialogs().last().map(|d| d.id))
}
