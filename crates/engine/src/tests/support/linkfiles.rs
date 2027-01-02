/// A fresh temporary folder, removed when the first part is dropped, and its path (canonical, as a
/// search reports it).
fn folder(tag: &str) -> (vectorcraft_testkit::TempDir, PathBuf) {
    let dir = vectorcraft_testkit::TempDir::new(&format!("linkfiles-{tag}"));
    let path = findfiles::plain(std::fs::canonicalize(&*dir).unwrap());
    (dir, path)
}

/// Write `bytes` to the file at `path`, making its folders.
fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// A session with a new document, whose folder searches may go anywhere in `root`, on two threads.
fn session_for(root: &Path) -> Session {
    let mut s = Session::new();
    s.search_rules = Some(Rules { user_content: vec![root.to_path_buf()], ..Rules::default() });
    s.search_threads = Some(2);
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
}

/// How long a test waits for a search to end or to read a file. The wait only ends a test whose
/// search never ends. A machine busy with other builds can hold a walker for seconds. It is shorter than a
/// search's default `maxSeconds` of 60, which would end a search that does not end by itself.
const WAIT: Duration = Duration::from_secs(30);
