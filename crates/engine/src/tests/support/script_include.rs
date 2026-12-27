/// A fresh folder for test `name`, with a `main` folder inside it for the script.
fn folder(name: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!("vc-script-include-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("main")).unwrap();
    base
}

fn write(path: &Path, text: &str) {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(path, text).unwrap();
}

/// Runs `main/main.jsx` in `base`, with the text `text`.
fn run(base: &Path, text: &str) -> Result<Value> {
    let main = base.join("main/main.jsx");
    write(&main, text);
    Session::new().execute("script.run", &json!({"path": main.to_string_lossy()}))
}

/// The report of the run that failed with `e`.
fn failed(base: &Path, text: &str) -> Value {
    let mut s = Session::new();
    let main = base.join("main/main.jsx");
    write(&main, text);
    let e = s.execute("script.run", &json!({"path": main.to_string_lossy()}));
    assert!(e.is_err(), "the run failed: {e:?}");
    s.script_report().unwrap().clone()
}

/// `$.stack`'s text with each frame's file cut to its name. The first line is the run's name
/// (`[script name]`) and is kept as written; each line after it is `function@name:line`.
pub(crate) fn short_stack(stack: &Value) -> String {
    let stack = stack.as_str().unwrap_or_else(|| panic!("a stack: {stack}"));
    stack
        .lines()
        .enumerate()
        .map(|(i, frame)| match (frame.split_once('@'), frame.rsplit_once(':')) {
            _ if i == 0 => format!("{frame}\n"),
            (Some((name, _)), Some((place, line))) => {
                let file = place.split_once('@').map_or(place, |(_, f)| f).rsplit(['/', '\\']).next().unwrap_or_default();
                format!("{name}@{file}:{line}\n")
            }
            _ => format!("{frame}\n"),
        })
        .collect()
}
