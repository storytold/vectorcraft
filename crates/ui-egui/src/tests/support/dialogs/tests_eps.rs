/// The custom flattener options an EPS Options dialog holds.
fn flattener(d: &DialogFields) -> serde_json::Value {
    d.get("flattener").and_then(|v| serde_json::to_value(v).ok()).unwrap_or_default()
}

/// Custom… over EPS Options, pressed as the user presses it.
fn open_custom(app: &mut VectorcraftApp) {
    press(app, "Custom…");
    frame(app);
}
