/// The commands the test panels' `commandAllowlist` names.
const ALLOWLIST: &str = r#"["shape.rectangle","select.all","select.allOnArtboard","dataset.select"]"#;

/// Installs panel `src` (WAT), granting what test panels ask for.
fn put(app: &mut VectorcraftApp, src: String) {
    app.session.allow_plugin_grants_from_requests();
    let grant: Value = serde_json::from_str(tpl::PANEL_PERMISSIONS).unwrap();
    let data = vectorcraft_format::base64_encode(&wat::parse_str(src).unwrap());
    app.run("plugin.install", json!({"dataBase64": data, "grant": grant, "replace": true})).unwrap();
}

/// Installs panel `id` answering every event with `output`.
fn install(app: &mut VectorcraftApp, id: &str, output: &Value) {
    put(app, tpl::returning(&tpl::panel(id, ALLOWLIST, "[]"), &output.to_string()));
}

fn paths(app: &mut VectorcraftApp) -> u64 {
    app.session.execute("document.info", &json!({})).unwrap()["objects"]["paths"].as_u64().unwrap_or(0)
}

fn open(app: &VectorcraftApp, panel: &str) -> bool {
    crate::panel_docking::layout_of(&app.ui).contains(&panel.to_string())
}

/// The events a panel is sent in the next frame: each runs a command.
fn events(panel: &mut Panel) -> u64 {
    let before = panel.app().run_count();
    panel.frame();
    panel.app().run_count() - before
}
