/// A fresh folder for test `name`, with a `main` folder for the script, by its real path.
fn folder(name: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!("vc-dom-tracing-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("main")).unwrap();
    crate::cmd::findfiles::plain(std::fs::canonicalize(&base).unwrap())
}

/// A 60 × 60 PNG of a black disc on white.
fn disc_png() -> Vec<u8> {
    vectorcraft_trace::Raster::from_fn(60, 60, |x, y| {
        let (dx, dy) = (f64::from(x) + 0.5 - 30.0, f64::from(y) + 0.5 - 30.0);
        if dx * dx + dy * dy <= 400.0 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }
    })
    .encode_png()
}

/// A session with one 400 × 300 pt document holding the disc image, linked (`link`) or embedded.
fn session(base: &Path, link: bool) -> (Session, NodeId) {
    let png = base.join("main/disc.png");
    std::fs::write(&png, disc_png()).unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let r = s.execute("file.place", &json!({"path": png.to_string_lossy(), "link": link})).unwrap();
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    (s, id)
}

/// Runs `text` as `main/main.jsx` in `base`.
fn run(s: &mut Session, base: &Path, text: &str) -> Result<Value> {
    let main = base.join("main/main.jsx");
    std::fs::write(&main, text).unwrap();
    s.execute("script.run", &json!({"path": main.to_string_lossy()}))
}

fn log(s: &mut Session, base: &Path, text: &str) -> Vec<Value> {
    let r = run(s, base, text).unwrap_or_else(|e| panic!("{text}: {e}"));
    r["log"].as_array().cloned().unwrap_or_default()
}

fn undo_steps(s: &Session) -> usize {
    s.active().unwrap().history.undo.len()
}

/// Every top-level object of the active document's first layer.
fn top(s: &Session) -> Vec<NodeId> {
    let d = &s.active().unwrap().doc;
    d.children(Some(d.layers[0].id)).map(|c| c.iter().map(|n| n.id).collect()).unwrap_or_default()
}

/// The objects in the object `id` of the active document, without it, in order.
fn members(s: &Session, id: NodeId) -> Vec<NodeId> {
    let mut out = vec![];
    if let Some(n) = s.active().unwrap().doc.node(id) {
        n.walk(&mut |m| {
            if m.id != id {
                out.push(m.id);
            }
        });
    }
    out
}

/// A new session with the active document of `s`, saved and opened again.
fn reopened(s: &Session) -> Session {
    let bytes = vectorcraft_format::save(&s.active().unwrap().doc, false);
    let mut o = Session::new();
    o.execute("document.open", &json!({"name": "traced.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&bytes)})).unwrap();
    o
}

/// Traces the Image Trace object `index` of the active document's page items again with a
/// threshold of 90, and logs the error, or `""`.
fn retrace_item(index: usize) -> String {
    format!(
        "(function () {{ var items = app.activeDocument.pageItems, found = [];\
         for (var i = 0; i < items.length; i++) if (items[i].typename === 'PluginItem') found.push(items[i]);\
         var o = found[{index}].tracing.tracingOptions, m = '';\
         try {{ o.threshold = 90; }} catch (e) {{ m = e.message; }} vc.log(m); }})();"
    )
}

const ADDED_ARTWORK: &str = "Cannot retrace a tracing containing added artwork";
