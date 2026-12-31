//! Preferences › User Interface › UI Scaling zooms the interface and not the art: at a given zoom
//! a document point covers the same device pixels at every UI Scaling. The Navigator's view box and
//! tiled panes have their own tests (`panels::navigator`, `canvas::panes`).

/// Painted tool cursors keep their size under UI Scaling unless Scale Cursor Proportional to UI
/// is on.
#[test]
fn tool_cursors_follow_ui_scaling_only_with_the_cursor_preference() {
    let mut prefs = vectorcraft_engine::Prefs { ui_scaling: 2.0, ..vectorcraft_engine::Prefs::default() };
    assert!(!prefs.scale_cursor_with_ui, "the preference starts off");
    assert!(!crate::app::root_env(&prefs, 1.0, None).cursor_follows_zoom, "off: the cursor keeps its size at 200%");
    prefs.scale_cursor_with_ui = true;
    assert!(crate::app::root_env(&prefs, 1.0, None).cursor_follows_zoom, "on: the cursor grows with the interface");
}
