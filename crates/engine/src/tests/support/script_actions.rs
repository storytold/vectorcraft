fn run_with(s: &mut Session, source: &str, actions: &Value) -> Result<Value> {
    s.execute("script.run", &json!({"source": source, "name": "t.js", "actions": actions}))
}

fn log_with(s: &mut Session, source: &str, actions: &Value) -> Vec<Value> {
    let r = run_with(s, source, actions).unwrap_or_else(|e| panic!("{source}: {e}"));
    r["log"].as_array().cloned().unwrap_or_default()
}

fn objects(s: &Session) -> usize {
    s.active().unwrap().doc.layers.iter().map(|l| l.children().map_or(0, Vec::len)).sum()
}

/// One set, `Set`, with the actions given as (name, steps).
fn set(actions: &[(&str, Vec<Value>)]) -> Value {
    Value::Array(actions.iter().map(|(name, steps)| json!({"set": "Set", "name": name, "steps": steps})).collect())
}

/// Makes artboard `index` of the active document the view's active one, as the app does before each
/// command.
fn make_active(s: &mut Session, index: usize) {
    let id = s.active().unwrap().doc.artboards[index].id;
    s.doc_mut().unwrap().active_artboard = Some(id);
}
