fn run(s: &mut Session, source: &str) -> Result<Value> {
    s.execute("script.run", &json!({"source": source, "name": "t.js"}))
}

fn log(s: &mut Session, source: &str) -> Vec<Value> {
    let r = run(s, source).unwrap_or_else(|e| panic!("{source}: {e}"));
    r["log"].as_array().cloned().unwrap_or_default()
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap()["id"].as_u64().unwrap())
}

/// Fills the objects `ids` with `color` and takes their strokes off.
fn paint(s: &mut Session, ids: &[NodeId], color: &str) {
    let ids: Vec<u64> = ids.iter().map(|i| i.0).collect();
    s.execute("paint.setFill", &json!({"ids": ids, "color": color})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": ids, "none": true})).unwrap();
}

/// A 400 × 300 pt document with two rectangles without strokes: `a` at (10, 20) 30 × 40 pt, `b` at
/// (100, 100) 50 × 50 pt.
fn doc() -> (Session, NodeId, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let a = rect(&mut s, 10.0, 20.0, 30.0, 40.0);
    let b = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    paint(&mut s, &[a, b], "#ff0000");
    s.execute("select.none", &json!({})).unwrap();
    (s, a, b)
}

/// A script that selects `b` and rasterizes `a` (the second and first page items: the list starts
/// with the topmost object).
const RASTERIZE_A: &str = "var d = app.activeDocument, a = d.pageItems[1], b = d.pageItems[0]; b.name = 'b'; d.selection = [b];";

/// A fresh folder for test `name`, by its real path, with `main` for the script.
fn folder(name: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!("vc-script-capture-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("main")).unwrap();
    std::fs::create_dir_all(base.join("outside")).unwrap();
    crate::cmd::findfiles::plain(std::fs::canonicalize(&base).unwrap())
}

/// [`doc`] in a session whose scripts keep their data folders in `base`, and the data folder, where
/// scripts may write.
fn capture_doc(base: &Path) -> (Session, PathBuf) {
    let (mut s, ..) = doc();
    s.attach_script_data(base.join("settings/Script Data"));
    let dir = PathBuf::from(script(&mut s, base, "vc.log(Folder.userData.fsName);")[0].as_str().unwrap());
    (s, dir)
}

/// Runs `main/main.jsx` in `base` with the text `text`.
fn run_file(s: &mut Session, base: &Path, text: &str) -> Result<Value> {
    let main = base.join("main/main.jsx");
    // Reading `Folder.userData` makes the data folder, where the script may write.
    std::fs::write(&main, format!("Folder.userData; {text}").as_bytes()).unwrap();
    s.execute("script.run", &json!({"path": main.to_string_lossy()}))
}

fn script(s: &mut Session, base: &Path, text: &str) -> Vec<Value> {
    run_file(s, base, text).unwrap_or_else(|e| panic!("{text}: {e}"))["log"].as_array().cloned().unwrap_or_default()
}

fn file_failure(s: &mut Session, base: &Path, text: &str) -> String {
    run_file(s, base, text).map(|r| panic!("{text} ran: {r}")).unwrap_err().to_string()
}

fn quoted(p: &Path) -> String {
    serde_json::to_string(&p.to_string_lossy()).unwrap()
}
