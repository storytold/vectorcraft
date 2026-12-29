fn run(s: &mut Session, cmd: &str, p: Value) -> Value {
    s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

/// Installs `wasm`, in place of any module installed with its id (`replace: true`).
fn install(s: &mut Session, wasm: &[u8]) -> Value {
    run(s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(wasm), "replace": true}))
}

fn install_wat(s: &mut Session, src: &str) -> Value {
    install(s, &wat::parse_str(src).unwrap())
}

/// A session started to take `grant` and `allowHeavy` from requests, as most tests here install.
fn session() -> Session {
    let mut s = strict_session();
    s.allow_plugin_grants_from_requests();
    s
}

/// A session as MCP and the CLI have by default: `grant` and `allowHeavy` need an approval.
fn strict_session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
    s
}

/// A 10 × 10 rectangle at `x` filled with `fill` and no stroke.
fn rect(s: &mut Session, x: f64, fill: &str) -> NodeId {
    let id = NodeId(run(s, "shape.rectangle", json!({"x": x, "y": 10, "width": 10, "height": 10}))["id"].as_u64().unwrap());
    run(s, "paint.setFill", json!({"ids": [id.0], "color": fill}));
    run(s, "paint.setStroke", json!({"ids": [id.0], "none": true}));
    id
}

fn triangle() -> PathData {
    PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(30.0, 0.0), Point::new(15.0, 20.0)], true))
}

/// A store holding the module of a filter `id` in `<id>.wasm`.
fn store_with(name: &str, id: &str) -> (crate::tests_links::Folder, std::path::PathBuf) {
    let folder = crate::tests_links::Folder::new(name);
    let path = folder.0.join(format!("{id}.wasm"));
    std::fs::create_dir_all(&folder.0).unwrap();
    std::fs::write(&path, wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#)).unwrap()).unwrap();
    (folder, path)
}

/// A heavy test filter `id` that counts `steps` down, then adds a triangle named "Plug-in".
fn heavy(id: &str, steps: u64) -> Vec<u8> {
    let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"filter","budget":"heavy"}}"#);
    let output = json!({"objects": [{"path": triangle(), "name": "Plug-in"}]});
    wat::parse_str(tpl::spinning(&manifest, steps, &output.to_string())).unwrap()
}

/// A test filter `id` (named "Test `id`") whose manifest lists `permissions` (a JSON list) and that
/// returns `output`.
fn asking(id: &str, permissions: &str, output: &Value) -> Vec<u8> {
    let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","version":"2.1","kind":"filter","permissions":{permissions}}}"#);
    wat::parse_str(tpl::returning(&manifest, &output.to_string())).unwrap()
}

/// Runs the test `name` of this module again in a process of its own → whether this is that
/// process. The list of disabled plug-ins is kept for the whole process, and the other tests here
/// read it again each time they attach a plug-in store.
fn in_own_process(name: &str) -> bool {
    const CHILD: &str = "VECTORCRAFT_TEST_PLUGIN_DISABLED_LIST";
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("tests::plugins::{name}"), "--nocapture"])
        .env(CHILD, "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
        "{name} failed in its own process:\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr),
    );
    false
}

/// An approval of the module `wasm` with id `id`, its `permissions` and, if `heavy`, its budget.
fn approval(id: &str, wasm: &[u8], permissions: &[&str], heavy: bool) -> crate::cmd::plugin::InstallApproval {
    crate::cmd::plugin::InstallApproval {
        id: id.into(),
        hash: vectorcraft_plugins::permissions::sha256_hex(wasm),
        permissions: permissions.iter().map(|p| p.to_string()).collect(),
        heavy,
    }
}

/// The same test source can run against the previous host: it advertises that host's API while
/// declaring the new scope, which an earlier host ignores. No new production API is needed by
/// the negative fixture.
fn install_scoped_echo(s: &mut Session, id: &str, scope: &str) {
    let manifest = json!({
        "id": id, "name": "Scoped Input Test", "kind": "filter", "api": vectorcraft_plugins::permissions::API_LEVEL,
        "permissions": ["doc.read", "doc.write"], "inputScope": scope,
        "commands": [{"id": "filter", "label": "Filter"}],
    });
    let wasm = wat::parse_str(tpl::module(&manifest.to_string(), tpl::ECHO, "", 1)).unwrap();
    run(s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": ["doc.read", "doc.write"], "replace": true}));
}
