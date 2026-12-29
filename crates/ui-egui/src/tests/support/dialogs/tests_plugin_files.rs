/// A filter's output that adds a triangle.
const TRIANGLE: &str = r#"{"objects":[{"path":{"subpaths":[{"anchors":[{"p":[0,0]},{"p":[30,0]},{"p":[15,20]}]}]}}]}"#;

/// What a run without a file returns.
const NOTHING: &str = r#"{"objects":[]}"#;

/// One file row.
const ONE: &str = r#"{"art":{"type":"file","label":"Art","extensions":["json","svg"]}}"#;

/// A test's own folder with `art.json` and `more.json`, files that add a triangle.
struct Files(PathBuf);

impl Files {
    fn new(name: &str) -> Files {
        let dir = std::env::temp_dir().join(format!("vc-ui-plugin-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("settings")).unwrap();
        for file in ["art.json", "more.json", "settings/own.json"] {
            std::fs::write(dir.join(file), TRIANGLE).unwrap();
        }
        Files(dir)
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Installs filter `id`, named Reader, with parameters `params` and the permissions `more` besides
/// the ones every reader here has, as a person who granted them does.
fn install(app: &mut VectorcraftApp, id: &str, params: &str, more: &[&str]) {
    let grant = json!([&["doc.read", "doc.write", "files.read"], more].concat());
    let manifest = format!(r#"{{"id":"{id}","name":"Reader","kind":"filter","api":8,"permissions":{grant},"params":{params}}}"#);
    let wasm = wat::parse_str(tpl::returning_file(&manifest, "", 4096, NOTHING)).unwrap();
    let data = vectorcraft_format::base64_encode(&wasm);
    app.run("plugin.install", json!({"dataBase64": data, "grant": grant, "replace": true})).unwrap();
}

/// The dialog of filter `id` with parameters `params`, over a new document.
fn opened(id: &str, params: &str, more: &[&str]) -> (Panel, Picker) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.allow_plugin_grants_from_requests();
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    install(&mut app, id, params, more);
    let picker = tests_picks::scripted(&mut app);
    let mut panel = Panel::new(app, tests_picks::dialogs);
    open(&mut panel, id);
    (panel, picker)
}

fn open(panel: &mut Panel, id: &str) {
    panel.app().run("plugin.dialog", json!({"id": id})).unwrap();
    panel.frame();
    panel.frame();
}

/// The file dialog has answered: what waited on it runs, and the dialog is drawn again.
fn answered(panel: &mut Panel) {
    let ctx = panel.ctx().clone();
    tests_picks::poll(&mut panel.app(), &ctx);
    panel.frame();
    panel.frame();
}

/// Clicks `button` and answers its file dialog with `paths`.
fn choose(panel: &mut Panel, picker: &Picker, button: &str, paths: &[&str]) {
    panel.click(button);
    picker.answer(paths);
    answered(panel);
}

/// The undo steps of the document.
fn steps(panel: &Panel) -> usize {
    panel.app().session.doc().unwrap().history.undo.len()
}
