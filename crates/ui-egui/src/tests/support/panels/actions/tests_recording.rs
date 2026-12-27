/// A folder of its own for one test's files, empty.
fn scratch_folder(test: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("vectorcraft-actions-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `app` writing and reading files on disk, as the desktop app does, also from a background save
/// or export.
fn with_disk(mut app: VectorcraftApp) -> VectorcraftApp {
    app.services.write = Some(Box::new(|path: &str, bytes: &[u8]| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.services.write_shared = Some(std::sync::Arc::new(|path: &str, bytes: &[u8]| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.services.read = Some(Box::new(|path: &str| std::fs::read(path).map_err(|e| e.to_string())));
    app
}

/// The steps of the action the last recording made, the set's last action.
fn recorded_steps(app: &VectorcraftApp) -> Vec<ActionStep> {
    set_actions(app, 0).pop().map(|a| a.steps).unwrap_or_default()
}
