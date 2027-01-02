fn run(s: &mut Session, id: &str, p: &Value) -> Value {
    s.execute(id, p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

/// A document with something for each of [`exports`] to write: a picture asset, a 3D asset of two files and a linked
/// picture. It is saved in `dir`, which also gets the empty folder `out`.
fn session(dir: &Path) -> Session {
    vectorcraft_cad::dwg::allow_in_process();
    let mut s = Session::new();
    run(&mut s, "file.new", &json!({"width": 200, "height": 100}));
    let star = run(&mut s, "shape.star", &json!({"cx": 50, "cy": 50, "radius1": 30, "radius2": 15}))["id"].clone();
    run(&mut s, "assets.add", &json!({"ids": [star], "name": "Star"}));
    let picture = dir.join("picture.png");
    run(&mut s, "document.export", &json!({"path": picture}));
    run(&mut s, "file.place", &json!({"path": picture, "link": true}));
    let solid = run(&mut s, "shape.rectangle", &json!({"x": 120, "y": 20, "width": 40, "height": 30}))["id"].clone();
    run(&mut s, "select.set", &json!({"ids": [solid]}));
    run(&mut s, "effect.apply", &json!({"effect": "threeD.extrude", "params": {"depth": 20}}));
    run(&mut s, "assets.add3D", &json!({"ids": [solid], "format": "obj"}));
    run(&mut s, "document.save", &json!({"path": dir.join("poster.vectorcraft")}));
    std::fs::create_dir(dir.join("out")).unwrap();
    s
}

/// The commands that write several files, each with params for files in `dir/out`. Those that take a folder make it.
fn exports(dir: &Path) -> Vec<(&'static str, Value)> {
    let out = dir.join("out");
    let folder = out.join("new").join("deeper");
    let rows = json!([{"format": "svg"}, {"format": "png", "suffix": ""}]);
    vec![
        ("assets.export", json!({"folder": folder, "formats": rows})),
        ("assets.export3D", json!({"folder": folder})),
        ("css.export", json!({"path": out.join("page.css"), "scope": "all", "rasterize": true})),
        ("document.export", json!({"path": out.join("plan.dxf"), "format": "dxf"})),
        ("document.export", json!({"path": out.join("plan.dwg"), "format": "dwg"})),
        ("document.exportDxf", json!({"path": out.join("plan.dxf")})),
        ("document.exportForScreens", json!({"folder": folder, "formats": rows, "subfolders": true})),
        ("document.exportForWeb", json!({"path": out.join("page.html"), "format": "png24", "output": "html"})),
        ("file.package", json!({"folder": folder, "name": "package"})),
    ]
}

/// Everything under `dir`: each folder, and each file with what it holds.
fn tree(dir: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut found = BTreeMap::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(tree(&path));
            found.insert(path, None);
        } else {
            let held = std::fs::read(&path).unwrap();
            found.insert(path, Some(held));
        }
    }
    found
}

/// Runs the export `id` once and gives the paths of its files, which are still there.
fn exported(s: &mut Session, id: &str, params: &Value, dir: &Path) -> Vec<PathBuf> {
    run(s, id, params);
    let files: Vec<PathBuf> = tree(&dir.join("out")).into_iter().filter_map(|(path, held)| held.map(|_| path)).collect();
    assert!(files.len() > 1, "{id} writes several files: {files:?}");
    files
}

/// Empties `dir/out`.
fn clear(dir: &Path) {
    let out = dir.join("out");
    std::fs::remove_dir_all(&out).unwrap();
    std::fs::create_dir(&out).unwrap();
}
