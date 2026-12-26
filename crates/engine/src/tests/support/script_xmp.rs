const LOAD: &str = "new ExternalObject('lib:AdobeXMPScript');\n";

const PACKET: &str = "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
<rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\
<dc:format>image/svg+xml</dc:format><dc:subject><rdf:Bag><rdf:li>a</rdf:li><rdf:li>b</rdf:li></rdf:Bag></dc:subject>\
</rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>";

struct Folder {
    _guard: vectorcraft_testkit::TempDir,
    path: PathBuf,
}

impl std::ops::Deref for Folder {
    type Target = PathBuf;

    fn deref(&self) -> &Self::Target {
        &self.path
    }
}

impl AsRef<Path> for Folder {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

/// A fresh folder for test `name`, with a `main` folder inside it for the script, by its real path.
fn folder(name: &str) -> Folder {
    let guard = vectorcraft_testkit::TempDir::new(&format!("script-xmp-{name}"));
    let base = crate::cmd::findfiles::plain(std::fs::canonicalize(&*guard).unwrap());
    std::fs::create_dir_all(base.join("main")).unwrap();
    Folder { _guard: guard, path: base }
}

fn write(path: &Path, bytes: &[u8]) {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(path, bytes).unwrap();
}

/// A session whose scripts keep their data folders in `base/settings/Script Data`.
fn with_data(base: &Path) -> Session {
    let mut s = Session::new();
    s.attach_script_data(base.join("settings/Script Data"));
    s
}

/// Runs `main/main.jsx` in `base` with the XMP library loaded and the text `text` in `s`.
fn run_in(s: &mut Session, base: &Path, text: &str) -> Result<Value> {
    let main = base.join("main/main.jsx");
    write(&main, format!("{LOAD}{text}").as_bytes());
    s.execute("script.run", &json!({"path": main.to_string_lossy()}))
}

/// The values the run of `text` logged.
fn logged(s: &mut Session, base: &Path, text: &str) -> Value {
    match run_in(s, base, text) {
        Ok(r) => r["log"].clone(),
        Err(e) => panic!("{text}\n{e}"),
    }
}

/// Pumps the run until it waits for a file dialog (`None`) or ends.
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

/// Starts `main/main.jsx` in `base` with the XMP library loaded and the text `text`, in the app.
fn start_framed(s: &mut Session, base: &Path, text: &str) {
    s.script_frames = true;
    let main = base.join("main/main.jsx");
    write(&main, format!("{LOAD}{text}").as_bytes());
    assert_eq!(s.execute("script.run", &json!({"path": main.to_string_lossy()})).unwrap()["running"], true);
}
