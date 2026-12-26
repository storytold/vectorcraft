const DENIED: &str = "Script file access denied";

/// A fresh folder for test `name`, with a `main` folder inside it for the script, by its real
/// path: kept grants hold real paths, and a path named through a link (macOS's `/var` is
/// `/private/var`) is refused by its names alone.
fn folder(name: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!("vc-script-io-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("main")).unwrap();
    crate::cmd::findfiles::plain(std::fs::canonicalize(&base).unwrap())
}

fn write(path: &Path, bytes: &[u8]) {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(path, bytes).unwrap();
}

/// Runs `main/main.jsx` in `base`, with the text `text`.
fn run(base: &Path, text: &str) -> Value {
    let main = base.join("main/main.jsx");
    write(&main, text.as_bytes());
    Session::new().execute("script.run", &json!({"path": main.to_string_lossy()})).unwrap()
}

/// The values the run of `text` logged.
fn logged(base: &Path, text: &str) -> Value {
    run(base, text)["log"].clone()
}

/// A session whose scripts keep their data folders in `base/settings/Script Data`.
fn with_data(base: &Path) -> Session {
    let mut s = Session::new();
    s.attach_script_data(base.join("settings/Script Data"));
    s
}

/// Runs `main/main.jsx` in `base` with the text `text` in `s`.
fn run_in(s: &mut Session, base: &Path, text: &str) -> Result<Value> {
    let main = base.join("main/main.jsx");
    write(&main, text.as_bytes());
    s.execute("script.run", &json!({"path": main.to_string_lossy()}))
}

/// Pumps the run in the app until it ends or waits at a file dialog (`None`).
fn pump_to_picker(s: &mut Session) -> Option<Result<Value>> {
    for _ in 0..10_000 {
        if s.script_picker().is_some() {
            return None;
        }
        if let Some(r) = s.script_pump() {
            return Some(r);
        }
    }
    panic!("the run neither ended nor waited");
}

/// Starts `main/main.jsx` in `base` with the text `text`, in the app.
fn start_framed(s: &mut Session, base: &Path, text: &str) {
    s.script_frames = true;
    let main = base.join("main/main.jsx");
    write(&main, text.as_bytes());
    assert_eq!(s.execute("script.run", &json!({"path": main.to_string_lossy()})).unwrap()["running"], true);
}
