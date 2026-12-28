fn symbols(s: &Session) -> Vec<String> {
    s.documents()[s.active_index().unwrap()].doc.symbols.iter().map(|y| y.name.clone()).collect()
}

fn warnings(r: &serde_json::Value) -> Vec<String> {
    r["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap().to_string()).collect()
}
