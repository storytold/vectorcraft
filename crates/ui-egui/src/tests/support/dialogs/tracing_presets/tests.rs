fn saved_names(app: &VectorcraftApp) -> Vec<&str> {
    app.session.prefs.trace_presets.iter().map(|p| p.name.as_str()).collect()
}
