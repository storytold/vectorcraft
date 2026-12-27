//! Edit → Tracing Presets: New… and Edit… through the preset editor, Delete, and the import with
//! the question about saved presets of the same names, all through the dialog host.

use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use super::*;

include!("../../../../ui-egui/src/tests/support/dialogs/tracing_presets/tests.rs");

#[test]
fn the_selected_preset_shows_beside_the_list_under_a_strong_name() {
    let (mut app, ctx) = windowed(Default::default());
    app.run("ui.tracingPresetsDialog", json!({})).unwrap();
    pass(&mut app, &ctx);
    let runs = frame_runs(&app, &ctx);
    let rect = |names: &[&str]| runs.iter().find(|r| names.contains(&r.0.as_str())).map(|r| r.1);
    let (Some(export), Some(mode)) = (rect(&["Export…"]), rect(&["Mode", "Mode:"])) else { panic!("Export… and Mode: {runs:?}") };
    // The settings column starts right of the list's buttons and level with the list, not under it.
    assert!(mode.left() >= export.right() && mode.top() < export.top(), "Mode {mode:?}, Export… {export:?}");
    // The selected preset's name over its settings is set apart from its row in the list.
    let names: Vec<_> = runs.iter().filter(|r| r.0 == "[Default]").collect();
    assert_eq!(names.len(), 2, "{runs:?}");
    assert_ne!(names[0].2, names[1].2, "the list row and the name: {names:?}");
}

/// File › Open reads a tracing presets file no further than one byte past the size limit, and
/// refuses a larger one, without the whole-file reader.
#[test]
fn an_opened_file_is_read_no_further_than_the_limit() {
    let dir = std::env::temp_dir().join(format!("vc-tracing-presets-open-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let fine = dir.join("fine.vctracepresets");
    std::fs::write(&fine, r#"{"format": "vctracepresets", "version": 1, "presets": [{"name": "Fine", "params": {}}]}"#).unwrap();
    let big = dir.join("big.vctracepresets");
    std::fs::write(&big, vec![b' '; TRACE_PRESET_MAX_BYTES + 1]).unwrap();
    let read_head = |p: &str, max: usize| {
        use std::io::Read as _;
        assert_eq!(max, TRACE_PRESET_MAX_BYTES + 1);
        let mut bytes = vec![];
        std::fs::File::open(p).and_then(|f| f.take(max as u64).read_to_end(&mut bytes)).map_err(|e| e.to_string())?;
        Ok(bytes)
    };
    let read = |p: &str| -> Result<Vec<u8>, String> { Err(format!("`{p}` was read in full")) };
    let services = crate::Services { read_head: Some(Box::new(read_head)), read: Some(Box::new(read)), ..Default::default() };
    let mut app = VectorcraftApp::new(Session::new(), services);
    crate::io::open_path(&mut app, &fine.to_string_lossy()).unwrap();
    assert_eq!(saved_names(&app), ["Fine"]);
    let e = crate::io::open_path(&mut app, &big.to_string_lossy()).unwrap_err();
    assert!(e.contains("tracing presets file is larger than 4 MiB"), "{e}");
    assert_eq!(saved_names(&app), ["Fine"]);
    let _ = std::fs::remove_dir_all(dir);
}
