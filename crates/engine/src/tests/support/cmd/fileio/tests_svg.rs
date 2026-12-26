pub(super) fn svg(s: &mut Session, p: Value) -> String {
    let mut p = p;
    p["format"] = json!("svg");
    s.execute("document.serialize", &p).unwrap_or_else(|e| panic!("{p}: {e}"))["text"].as_str().unwrap().to_string()
}
