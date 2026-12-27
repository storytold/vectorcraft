fn run(s: &mut Session, source: &str) -> Result<Value> {
    s.execute("script.run", &json!({"source": source, "name": "t.js"}))
}

fn log(s: &mut Session, source: &str) -> Value {
    run(s, source).unwrap()["log"].clone()
}

fn names(s: &mut Session) -> Vec<String> {
    let r = s.execute("script.engines", &json!({})).unwrap();
    r["engines"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap().to_string()).collect()
}

/// The file, line and column of the last run's error.
fn place(s: &Session) -> (Option<String>, u64, u64) {
    let r = s.script_report().unwrap();
    (r["file"].as_str().map(str::to_string), r["line"].as_u64().unwrap(), r["column"].as_u64().unwrap())
}
