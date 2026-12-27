/// A fresh folder for test `name`, with a `main` folder for the script and an `outside` folder the
/// script may not read, by its real path.
fn folder(name: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!("vc-dom-images-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("main")).unwrap();
    std::fs::create_dir_all(base.join("outside")).unwrap();
    PathBuf::from(plain_path(&std::fs::canonicalize(&base).unwrap().to_string_lossy()))
}

/// A `w`×`h` 8-bit gray PNG.
fn gray_png(w: u32, h: u32) -> Vec<u8> {
    let raw = vec![128u8; (w * h) as usize];
    let img = craft_image_codecs::Image::from_raw(w, h, craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, raw).unwrap();
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap()
}

/// The path as the inside of a single-quoted script string: JSON escapes backslashes, quotes,
/// line breaks and control characters, and the apostrophe is escaped as well.
fn js_path(p: &Path) -> String {
    let quoted = Value::String(plain_path(&p.to_string_lossy())).to_string();
    quoted[1..quoted.len() - 1].replace('\'', "\\'")
}

fn plain_path(path: &str) -> String {
    if let Some(tail) = path.strip_prefix(r"\\?\UNC\") { format!(r"\\{tail}") } else { path.strip_prefix(r"\\?\").unwrap_or(path).to_string() }
}

/// A session with one 400 × 300 pt document.
fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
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

/// The images of the active document: (id, linked path).
fn images(s: &Session) -> Vec<(NodeId, Option<String>)> {
    let mut out = vec![];
    s.active().unwrap().doc.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            out.push((n.id, im.link.as_ref().map(|l| l.path.clone())));
        }
    });
    out
}

/// Places `path` linked (`link`) with the engine's own command, outside any script.
fn place(s: &mut Session, path: &Path, link: bool) -> NodeId {
    let r = s.execute("file.place", &json!({"path": path.to_string_lossy(), "link": link})).unwrap();
    NodeId(r["ids"][0].as_u64().unwrap())
}
