fn last_settings(s: &mut Session, on: bool) {
    s.execute("prefs.set", &json!({"key": "repeaterLastSettings", "value": on})).unwrap();
}

/// A 50 point boundary and a 5 point square. The square is selected.
fn other_shapes(s: &mut Session) -> (NodeId, NodeId) {
    (rect(s, 0.0, 0.0, 50.0, 50.0), rect(s, 0.0, 0.0, 5.0, 5.0))
}
