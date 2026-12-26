fn tmp(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("vc-action-batch-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The params of a batch over the files of `src` that aligns with nothing selected, which fails
/// on every file, logging to `log`.
fn failing_batch(src: &Path, log: &Path, stop: bool) -> Value {
    json!({
        "folder": src.to_string_lossy(), "label": "Center", "stopOnError": stop, "errorLogPath": log.to_string_lossy(),
        "commands": [{"command": "object.align", "params": {}}],
    })
}

fn write_svg(dir: &std::path::Path, name: &str, fill: &str) -> std::path::PathBuf {
    let p = dir.join(name);
    std::fs::write(
        &p,
        format!(
            r#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" width="100" height="80">
                <rect x="10" y="10" width="40" height="30" fill="{fill}"/></svg>"#
        ),
    )
    .unwrap();
    p
}

/// A 600 by 400 document, for the files a batch places.
fn target() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    s
}

/// Plays Unlock All on the files of `folder` with Place Object in Same Document, `options` added.
fn place_batch(s: &mut Session, folder: &std::path::Path, options: Value) -> Result<Value> {
    let mut p = json!({
        "folder": folder.to_string_lossy(),
        "placeInSameDocument": true,
        "label": "Icons",
        "commands": [{"command": "object.unlockAll"}],
    });
    if let (Some(p), Some(options)) = (p.as_object_mut(), options.as_object()) {
        p.extend(options.clone());
    }
    s.execute("action.batch", &p)
}

/// A session whose active drawing has data sets `Alpha` and `Beta` and the Regular face of the
/// `Proof` family, beside a second open drawing with its Bold face.
fn font_family_with_data_sets() -> Session {
    let mut s = with_data_sets(&["Alpha", "Beta"]);
    for style in ["regular", "bold"] {
        if style != "regular" {
            s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        }
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
        s.execute("document.setFontSettings", &json!({"family": "Proof", "sequence": "A", "features": {"style": style}})).unwrap();
    }
    assert!(s.set_active(0));
    s
}

/// A new document with an empty data set for each of `names` and an extruded rectangle collected
/// as the 3D asset `Box` and as the picture asset `Logo`.
fn with_3d_asset(names: &[&str]) -> Session {
    let mut s = with_data_sets(names);
    let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "threeD.extrude", "params": {"depth": 20.0}})).unwrap();
    s.execute("assets.add", &json!({"ids": [id], "name": "Logo"})).unwrap();
    s.execute("layer.setProps", &json!({"id": id, "name": "Box"})).unwrap();
    s.execute("assets.add3D", &json!({"ids": [id], "format": "obj"})).unwrap();
    s
}

/// The names of the files in `dir`, sorted.
fn file_names(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> =
        std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

/// A new document with an empty data set for each of `names`.
fn with_data_sets(names: &[&str]) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
    for name in names {
        s.execute("dataset.new", &json!({"name": name})).unwrap();
    }
    s
}

fn named_batch(s: &mut Session, dest: &std::path::Path, naming: Option<&str>) -> Value {
    let mut p = json!({
        "source": "datasets", "destination": "folder", "destinationFolder": dest.to_string_lossy(),
        "commands": [{"command": "object.unlockAll", "params": {}}]
    });
    if let Some(naming) = naming {
        p["datasetFileNaming"] = json!(naming);
    }
    s.execute("action.batch", &p).unwrap()
}

/// A saved document with a text object bound to `Name` and two data sets, `A` and `B`.
fn saved_with_two_data_sets(path: &std::path::Path) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let id = s.execute("text.create", &json!({"x": 10, "y": 40, "text": "A"})).unwrap()["id"].as_u64().unwrap();
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [id]})).unwrap();
    s.execute("dataset.capture", &json!({"name": "A"})).unwrap();
    s.execute("text.setText", &json!({"ids": [id], "text": "B"})).unwrap();
    s.execute("dataset.capture", &json!({"name": "B"})).unwrap();
    s.execute("document.save", &json!({"path": path.to_string_lossy()})).unwrap();
    s
}

fn save_and_close_over_data_sets(s: &mut Session) -> Result<Value> {
    s.execute(
        "action.batch",
        &json!({"source": "datasets", "destination": "saveAndClose", "commands": [{"command": "object.unlockAll", "params": {}}]}),
    )
}
