use super::*;
use crate::Services;
use vectorcraft_engine::Session;

use crate::theme::Brightness;

include!("../../../ui-egui/src/tests/support/prefs_dialog/tests.rs");

#[test]
fn imported_rows_follow_a_later_external_reset() {
    let mut a = app();
    open(&mut a, Some("General"));
    let data = json!({"format": "vectorcraft-preferences", "version": 1, "prefs": {"keyboardIncrement": 7}}).to_string();
    a.run("prefs.import", json!({"data": data})).unwrap();
    a.run("prefs.reset", json!({"category": "General"})).unwrap();
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.keyboard_increment, Prefs::default().keyboard_increment);
}

#[test]
fn a_command_changed_delay_survives_opening_time_normalization() {
    let mut a = app();
    a.session.prefs.key_hold_delay = 5.0;
    open(&mut a, Some("General"));
    a.run("prefs.set", json!({"key": "keyHoldDelay", "value": 0.6})).unwrap();
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.key_hold_delay, 0.6);
}

/// #11351: a new install and a preferences file without a Color Scheme start with Classic, a file
/// that saved Modern keeps it, and a value this version does not know draws Classic.
#[test]
fn classic_is_the_default_scheme_and_a_saved_modern_is_kept() {
    use crate::theme::{Scheme, root_theme};
    let scheme = |a: &VectorcraftApp| Scheme::parse(&a.session.prefs.ui_color_scheme);
    let fresh = app();
    assert_eq!(scheme(&fresh), Some(Scheme::Classic), "a new install");
    let restored = |saved: Value| {
        let mut a = app();
        a.ui.engine_prefs = saved;
        restore(&mut a);
        a
    };
    assert_eq!(scheme(&restored(json!({"gridlineEvery": 50}))), Some(Scheme::Classic), "a file without a Color Scheme");
    let modern = restored(json!({"uiColorScheme": "modern"}));
    assert_eq!(scheme(&modern), Some(Scheme::Modern), "a saved Modern");
    assert_ne!(root_theme(&modern.session.prefs).0, root_theme(&fresh.session.prefs).0, "Modern draws its own theme");
    let unknown = restored(json!({"uiColorScheme": "sepia"}));
    assert_eq!(root_theme(&unknown.session.prefs).0, root_theme(&fresh.session.prefs).0, "an unknown scheme");
}

/// A Render Threads change made after the preferences were applied restarts the canvas renderer at
/// the next push.
#[test]
fn a_render_threads_change_restarts_the_renderer_at_the_next_push() {
    let mut app = app();
    let ctx = crate::testing::ui_context();
    apply_runtime(&mut app, &ctx);
    app.canvas.worker_started = true;
    // The automatic count as an explicit value: the process-wide count other tests read stays the same.
    // `VECTORCRAFT_RENDER_THREADS` can give more than the 64 the preference accepts.
    let threads = vectorcraft_render::default_threads().min(64);
    app.run("prefs.set", json!({"key": "renderThreads", "value": threads})).unwrap();
    apply_runtime(&mut app, &ctx);
    let restarted = !app.canvas.worker_started;
    app.run("prefs.set", json!({"key": "renderThreads", "value": -1})).unwrap();
    assert!(restarted, "the canvas renderer kept its old thread count");
}

#[test]
fn prefs_persist_through_ui_state() {
    // PLAN: the `AppSettings` round trip (shell-w8 `settings::from_app`) has no signature in the bundle; the UI state is the saved form here.
    let mut a = app();
    a.run("prefs.set", json!({"key": "gridlineEvery", "value": 50})).unwrap();
    snapshot(&mut a);
    let saved = serde_json::to_vec(&a.ui).unwrap();
    let mut b = app();
    b.ui = serde_json::from_slice::<crate::UiState>(&saved).unwrap().sanitized();
    restore(&mut b);
    assert_eq!(b.session.prefs.gridline_every, 50.0);
}

/// `prefs.reset` (the Command Palette's Reset Preferences) also returns the UI-only rows to their defaults, as a
/// batch step too; with a category, only that category's rows; with an unknown or malformed category, none.
#[test]
fn prefs_reset_resets_the_ui_only_rows_of_its_category() {
    let default = ui_rows(&app());
    let changed = (!default.0, !default.1, !default.2);
    let mut a = app();
    a.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    set_ui_rows(&mut a, changed);
    a.run("prefs.set", json!({"key": "keyboardIncrement", "value": 7})).unwrap();
    for bad in [json!("Nowhere"), json!(["General"]), json!(5)] {
        assert!(a.run("prefs.reset", json!({"category": bad})).is_err(), "{bad}");
        assert_eq!(ui_rows(&a), changed, "{bad}: an unknown or malformed category resets nothing");
        assert_eq!(a.session.prefs.keyboard_increment, 7.0, "{bad}: the preferences are kept");
    }
    a.run("prefs.reset", json!({"category": "general"})).unwrap();
    assert_eq!(ui_rows(&a), (changed.0, changed.1, default.2), "General: Enable Contextual Task Bar only");
    a.run("command.batch", json!({"commands": [{"command": "prefs.reset", "params": {"category": "Guides & Grid"}}]})).unwrap();
    assert_eq!(ui_rows(&a), (changed.0, default.1, default.2), "Guides & Grid, as a batch step: Snap to Grid only");
    a.run("prefs.reset", json!({"category": "Smart Guides"})).unwrap();
    assert_eq!(ui_rows(&a), default, "Smart Guides: Smart Guides");
    set_ui_rows(&mut a, changed);
    a.run("prefs.reset", json!({})).unwrap();
    assert_eq!(ui_rows(&a), default, "every category");
}

#[test]
fn old_pref_files_keep_their_brightness() {
    let mut a = app();
    a.ui.brightness = Brightness::Light;
    a.ui.engine_prefs = Value::Null;
    restore(&mut a);
    assert_eq!(a.session.prefs.ui_brightness, "light");
}

/// 0.5.0 saved `powerSaving` for everyone (its default): it reads as Automatic, while the
/// choices this version offers are kept (#502).
#[test]
fn a_graphics_processor_this_version_does_not_offer_reads_as_automatic() {
    for (saved, read) in [("powerSaving", "automatic"), ("turbo", "automatic"), ("lowPower", "lowPower"), ("highPerformance", "highPerformance")] {
        let mut a = app();
        a.ui.engine_prefs = json!({"gpuPreference": saved});
        restore(&mut a);
        assert_eq!(a.session.prefs.gpu_preference, read, "{saved}");
    }
}

/// An import that turns Enable Touch Workspace on or off switches the workspace on a touch screen,
/// as OK in Preferences does.
#[test]
fn prefs_import_of_touch_workspace_switches_the_workspace() {
    let mut a = app();
    a.run("prefs.set", json!({"key": "touchWorkspace", "value": false})).unwrap();
    a.touch_screen = true;
    crate::workspaces::switch(&mut a, "Typography").unwrap();
    let file = |on: bool| json!({"format": "vectorcraft-preferences", "version": 1, "prefs": {"touchWorkspace": on}}).to_string();
    a.run("prefs.import", json!({ "data": file(true) })).unwrap();
    assert!(crate::workspaces::is_current(&a.ui, crate::workspaces::TOUCH));
    a.run("prefs.import", json!({ "data": file(false) })).unwrap();
    assert!(crate::workspaces::is_current(&a.ui, "Typography"));
}

/// A `prefs.reset` run straight on the session, then a touch screen that switches to Touch: the workspace left keeps
/// the reset value.
#[test]
fn a_pending_prefs_reset_applies_before_a_touch_switch() {
    use crate::workspaces::{TOUCH, is_current, switch, sync_touch_workspace};
    let mut a = app();
    a.run("prefs.set", json!({"key": "touchWorkspace", "value": false})).unwrap();
    switch(&mut a, "Essentials Classic").unwrap();
    a.ui.task_bar = true;
    a.session.execute("prefs.reset", &json!({})).unwrap();
    assert!(a.session.prefs.touch_workspace, "the reset turns Enable Touch Workspace on");
    sync_touch_workspace(&mut a, true);
    assert!(is_current(&a.ui, TOUCH));
    assert!(a.ui.task_bar, "Touch keeps its own task bar");
    assert!(!left_task_bar(&a, "Essentials Classic"), "the workspace left keeps the reset value");
}
