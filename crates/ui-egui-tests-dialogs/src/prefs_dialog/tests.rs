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

#[test]
fn an_external_reset_keeps_rows_edited_in_preferences() {
    let mut a = app();
    open(&mut a, Some("General"));
    set_field(&mut a, "keyboardIncrement", json!(9)).unwrap();
    let smart = !a.ui.view.smart_guides;
    set_field(&mut a, "__smartGuides", json!(smart)).unwrap();
    a.run("prefs.reset", json!({})).unwrap();
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.keyboard_increment, 9.0);
    assert_eq!(a.ui.view.smart_guides, smart);
}

/// A command that turns a preference on or off changes its row in an open Preferences window. A row edited in the window
/// keeps the edit, and OK saves it.
#[test]
fn a_toggle_command_changes_its_row_in_the_open_window() {
    for (id, key) in [
        ("ui.gradient.contourType", "showContourGradient"),
        ("ui.align.outsideEdgeButtons", "alignOutsideEdges"),
        ("ui.align.pushTogetherButtons", "alignPushTogether"),
        ("type.eastAsianOptions", "showEastAsianOptions"),
        ("type.indicOptions", "showIndicOptions"),
        ("view.preciseCursors", "usePreciseCursors"),
        ("view.boundingBoxStaysSquare", "boundingBoxStaysSquare"),
        ("file.saveToFileAutomatically", "saveToFileAutomatically"),
        ("window.panelsInOneList", "windowPanelsInOneList"),
    ] {
        let mut a = app();
        open(&mut a, None);
        assert_eq!(field(&a, key), json!(false), "{id}: off by default");
        for on in [true, false] {
            assert_eq!(a.run(id, json!({})), Ok(json!(on)), "{id}");
            assert_eq!(field(&a, key), json!(on), "{id}: the open window shows the new value");
            assert_eq!(a.ui.engine_prefs[key], json!(on), "{id}: saved with the UI state");
        }
        set_field(&mut a, key, json!(true)).unwrap();
        for on in [true, false] {
            assert_eq!(a.run(id, json!({})), Ok(json!(on)), "{id}");
            assert_eq!(field(&a, key), json!(true), "{id}: the edited row keeps its value");
        }
        confirm(&mut a).unwrap();
        assert_eq!(a.session.prefs.to_json()[key], json!(true), "{id}: OK saves the edit");
    }
}

/// One row per kind is saved by OK: the model's value conversion reaches `prefs.set` for each.
#[test]
fn ok_saves_every_row_kind() {
    // The hyphenation exceptions are the whole process's: other tests lay out type through them.
    if !crate::testing::in_own_process("prefs_dialog::tests::ok_saves_every_row_kind") {
        return;
    }
    let rows = [
        ("marqueeSelection", json!("directional")),
        ("typedLists", json!(false)),
        ("recentFontsCount", json!(8)),
        ("constrainAngle", json!(30.0)),
        ("keyboardIncrement", json!(4)),
        ("hyphenationExceptions", json!("typography, hap-pen")),
        ("guideColor", json!("#ff0000")),
    ];
    let mut a = app();
    open(&mut a, None);
    for (key, value) in &rows {
        set_field(&mut a, key, value.clone()).unwrap();
    }
    confirm(&mut a).unwrap();
    assert!(!is_open(&a));
    let saved = a.session.prefs.to_json();
    for (key, value) in &rows {
        let kept = &saved[*key];
        let ok = kept.as_str().zip(value.as_str()).map_or_else(|| same(kept, value), |(x, y)| x.eq_ignore_ascii_case(y));
        assert!(ok, "{key}: saved {kept} for {value}");
    }
    assert_eq!(a.ui.engine_prefs, saved, "saved with the UI state");
    assert_eq!(vectorcraft_text::hyphenation_exceptions(), "typography, hap-pen");
    assert!(vectorcraft_text::hyphen::hyphen_points("typography").is_empty());
    assert_eq!(vectorcraft_text::hyphen::hyphen_points("happen"), vec![3]);
}

#[test]
fn artboard_shadows_are_on_for_old_preferences_and_the_dialog_persists_off() {
    let mut a = app();
    a.session.prefs = serde_json::from_value(json!({"canvasColor": "darkGray"})).unwrap();
    open(&mut a, Some("User Interface"));
    assert_eq!(field(&a, "showArtboardShadows"), json!(true));
    set_field(&mut a, "showArtboardShadows", json!(false)).unwrap();
    confirm(&mut a).unwrap();
    let saved = serde_json::to_value(&a.session.prefs).unwrap();
    let mut reopened = app();
    reopened.session.prefs = serde_json::from_value(saved).unwrap();
    open(&mut reopened, Some("User Interface"));
    assert_eq!(field(&reopened, "showArtboardShadows"), json!(false));
    assert_eq!(field(&reopened, "canvasColor"), json!("darkGray"));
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

#[test]
fn high_interface_contrast_keeps_the_paper_and_artboard_export() {
    let _proof = crate::testing::DefaultProofView::new();
    let mut a = app();
    a.run("file.new", json!({"width": 80, "height": 40})).unwrap();
    a.run("document.setup", json!({"gridColors": ["#cc6633", "#ffffff"], "simulatePaper": true})).unwrap();
    for (x, color) in [(8, "#f04050"), (48, "#3060e0")] {
        let node = a.run("shape.rectangle", json!({"x": x, "y": 8, "width": 24, "height": 24})).unwrap();
        a.run("paint.setFill", json!({"ids": [node["id"]], "color": color})).unwrap();
    }
    let export = |a: &mut VectorcraftApp| {
        let png = a.run("document.export", json!({"format": "png", "useArtboards": true})).unwrap();
        let bytes = vectorcraft_format::base64_decode(png["dataBase64"].as_str().unwrap()).unwrap();
        image::load_from_memory(&bytes).unwrap().to_rgba8()
    };
    let paper = a.session.active().unwrap().doc.setup.paper();
    let before = export(&mut a);
    assert_eq!(before.dimensions(), (80, 40));
    assert_ne!(before.get_pixel(20, 20), before.get_pixel(60, 20));
    assert_ne!(before.get_pixel(20, 20), before.get_pixel(2, 2));
    assert_ne!(before.get_pixel(60, 20), before.get_pixel(2, 2));

    open(&mut a, Some("User Interface"));
    set_field(&mut a, "uiContrast", json!("high")).unwrap();
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.ui_contrast, "high");
    assert!(a.session.active().unwrap().doc.setup.simulate_paper);
    assert_eq!(a.session.active().unwrap().doc.setup.paper(), paper);
    assert_eq!(export(&mut a), before);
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
fn values_a_preference_does_not_take_are_refused_and_keep_the_draft() {
    let mut a = app();
    open(&mut a, None);
    for (key, bad) in [
        ("anchorSize", json!(42)),
        ("anchorSize", json!("big")),
        ("transparencyGridSize", json!("huge")),
        ("unitsGeneral", json!("cubits")),
        ("unitsGeneral", json!(3)),
    ] {
        let before = field(&a, key);
        let refused = set_field(&mut a, key, bad.clone());
        assert!(refused.is_err_and(|reason| reason.contains(key)), "{key} {bad}");
        assert_eq!(field(&a, key), before, "{key} {bad}");
    }
    assert!(is_open(&a));
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs, Prefs::default());
}

/// A menu's choice can be set by its label, in any case, and the draft holds its id.
#[test]
fn a_menu_preference_takes_a_choice_by_its_label() {
    let mut a = app();
    open(&mut a, None);
    set_field(&mut a, "transparencyGridSize", json!("Large")).unwrap();
    assert_eq!(field(&a, "transparencyGridSize"), json!("large"));
    set_field(&mut a, "unitsGeneral", json!("feet & inches")).unwrap();
    assert_eq!(field(&a, "unitsGeneral"), json!("feetInches"));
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

/// Guides & Grid › Lock Guides by Default: applied by OK, saved with the UI state and read back as
/// locked guides. A file without the key leaves guides unlocked.
#[test]
fn lock_guides_by_default_shows_applies_and_restores() {
    let mut a = app();
    a.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    open(&mut a, Some("Guides & Grid"));
    assert_eq!(field(&a, "lockGuidesByDefault"), json!(false));
    set_field(&mut a, "lockGuidesByDefault", json!(true)).unwrap();
    confirm(&mut a).unwrap();
    assert!(a.session.guides_locked());
    assert_eq!(crate::menus::dynamic_label(&a, "view.guides.lock", ""), "Unlock Guides");
    assert_eq!(a.ui.engine_prefs["lockGuidesByDefault"], json!(true));

    let saved = serde_json::to_vec(&a.ui).unwrap();
    let mut b = app();
    assert!(!b.session.guides_locked());
    b.ui = serde_json::from_slice::<crate::UiState>(&saved).unwrap().sanitized();
    restore(&mut b);
    assert!(b.session.guides_locked());

    let mut older = app();
    older.ui.engine_prefs = json!({"gridlineEvery": 50});
    restore(&mut older);
    assert!(!older.session.guides_locked());
}

/// OK with the option unchanged keeps the lock from the View menu. OK after turning the option
/// off unlocks guides.
#[test]
fn preferences_ok_changes_the_guide_lock_only_with_the_option() {
    let mut a = app();
    a.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    a.run("view.guides.lock", json!({"locked": true})).unwrap();
    open(&mut a, Some("Guides & Grid"));
    confirm(&mut a).unwrap();
    assert!(a.session.guides_locked(), "the option did not change");
    a.run("view.guides.lock", json!({"locked": false})).unwrap();
    a.run("prefs.set", json!({"key": "lockGuidesByDefault", "value": true})).unwrap();
    assert!(a.session.guides_locked());
    open(&mut a, Some("Guides & Grid"));
    set_field(&mut a, "lockGuidesByDefault", Prefs::default().to_json()["lockGuidesByDefault"].clone()).unwrap();
    confirm(&mut a).unwrap();
    assert!(!a.session.guides_locked(), "the option went off");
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

/// A `prefs.reset` run while Preferences is open shows the reset values in the draft, for the categories it reset,
/// so OK keeps the reset; rows of other categories keep the draft's values.
#[test]
fn prefs_reset_while_preferences_is_open_shows_the_reset_values() {
    let fresh = app();
    let default = ui_rows(&fresh);
    let mut a = app();
    set_ui_rows(&mut a, (!default.0, !default.1, !default.2));
    a.run("prefs.set", json!({"key": "keyboardIncrement", "value": 7})).unwrap();
    open(&mut a, Some("General"));
    a.run("prefs.reset", json!({"category": "General"})).unwrap();
    assert_eq!(field(&a, "__taskBar"), json!(default.2), "the window shows the reset row");
    assert_eq!(field(&a, "__smartGuides"), json!(!default.0), "a row of another category keeps its value");
    confirm(&mut a).unwrap();
    assert_eq!(ui_rows(&a), (!default.0, !default.1, default.2), "OK keeps the reset");
    assert_eq!(a.session.prefs.keyboard_increment, fresh.session.prefs.keyboard_increment, "OK keeps the reset preference");

    // Every category, the preference groups included.
    let group = fresh.session.prefs.to_json()["pixelSnap"].clone();
    let mut changed = group.clone();
    let flag = changed.as_object_mut().and_then(|o| o.values_mut().find(|v| v.is_boolean())).expect("a pixelSnap option is a boolean");
    *flag = json!(!flag.as_bool().unwrap_or_default());
    a.run("prefs.set", json!({"key": "keyboardIncrement", "value": 7})).unwrap();
    a.run("prefs.set", json!({"key": "pixelSnap", "value": changed})).unwrap();
    open(&mut a, Some("General"));
    assert_eq!(field(&a, "pixelSnap"), changed);
    a.run("prefs.reset", json!({})).unwrap();
    confirm(&mut a).unwrap();
    assert_eq!(ui_rows(&a), default, "every category");
    assert_eq!(a.session.prefs.keyboard_increment, fresh.session.prefs.keyboard_increment);
    assert_eq!(a.session.prefs.to_json()["pixelSnap"], group, "OK keeps the reset group");

    // Run straight on the session, with OK before the next frame.
    a.run("prefs.set", json!({"key": "keyboardIncrement", "value": 7})).unwrap();
    open(&mut a, Some("General"));
    a.session.execute("prefs.reset", &json!({"category": "General"})).unwrap();
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.keyboard_increment, fresh.session.prefs.keyboard_increment, "OK keeps a reset outside run");
}

/// A `prefs.reset` run straight on the session, outside `VectorcraftApp::run`, resets the UI-only rows in the next
/// frame, and before the next command switches workspaces.
#[test]
fn prefs_reset_outside_run_resets_the_ui_only_rows_in_the_next_frame() {
    let mut a = app();
    let default = ui_rows(&a);
    set_ui_rows(&mut a, (!default.0, !default.1, !default.2));
    a.session.execute("prefs.reset", &json!({})).unwrap();
    let ctx = a.ui_ctx().clone().expect("a window context");
    crate::testing::app_frame(&mut a, &ctx, egui::RawInput::default());
    assert_eq!(ui_rows(&a), default);

    // Before the next command switches workspaces: the workspace left keeps the reset value.
    let mut b = app();
    crate::workspaces::switch(&mut b, "Essentials Classic").unwrap();
    b.ui.task_bar = true;
    b.session.execute("prefs.reset", &json!({"category": "General"})).unwrap();
    b.run("window.workspace", json!({"name": crate::workspaces::ESSENTIALS})).unwrap();
    assert!(b.ui.task_bar, "Essentials keeps its own task bar");
    assert!(!left_task_bar(&b, "Essentials Classic"), "the workspace left keeps the reset value");
}

/// OK with nothing changed in Preferences writes nothing: no preference, no undo step in the document and no save
/// of the settings.
#[test]
fn ok_with_nothing_changed_writes_nothing() {
    let mut a = app();
    a.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let undo = a.session.active().unwrap().history.undo.len();
    let prefs = a.session.prefs.clone();
    a.take_prefs_changed();
    open(&mut a, Some("Units"));
    confirm(&mut a).unwrap();
    assert!(!is_open(&a));
    assert_eq!(a.session.prefs, prefs);
    assert_eq!(a.session.active().unwrap().history.undo.len(), undo, "no undo step");
    assert!(!a.take_prefs_changed(), "the settings are not saved again");
}

/// Enable Contextual Task Bar left alone in Preferences stays with each workspace: a workspace switch while the
/// window is open keeps the bar of the workspace switched to, and the workspace left keeps its own.
#[test]
fn ok_after_a_workspace_switch_keeps_each_workspaces_task_bar() {
    let off = crate::workspaces::builtins().into_iter().find(|w| !w.record.task_bar).expect("a workspace saved with the bar off");
    let mut a = app();
    crate::workspaces::switch(&mut a, crate::workspaces::ESSENTIALS).unwrap();
    assert!(a.ui.task_bar, "Essentials starts with the bar on");
    open(&mut a, Some("General"));
    a.run("window.workspace", json!({"name": off.name})).unwrap();
    set_field(&mut a, "keyboardIncrement", json!(3)).unwrap();
    confirm(&mut a).unwrap();
    assert!(!a.ui.task_bar, "{} keeps its bar off", off.name);
    assert!(left_task_bar(&a, crate::workspaces::ESSENTIALS), "Essentials keeps its bar on");
}

#[test]
fn old_pref_files_keep_their_brightness() {
    let mut a = app();
    a.ui.brightness = Brightness::Light;
    a.ui.engine_prefs = Value::Null;
    restore(&mut a);
    assert_eq!(a.session.prefs.ui_brightness, "light");
}

/// The notices about saved preferences go before a notice the start already shows.
#[test]
fn notices_about_saved_preferences_keep_an_earlier_start_notice() {
    let label = vectorcraft_engine::cmd::prefscmds::spec("lockGuidesByDefault").unwrap().label;
    for (saved, named) in [(json!({"lockGuidesByDefault": "yes"}), label), (json!([7]), "")] {
        let mut a = app();
        a.status("an earlier notice");
        a.ui.engine_prefs = saved;
        restore(&mut a);
        let added = a.ui.status.strip_suffix("; an earlier notice").unwrap_or_else(|| panic!("{}", a.ui.status));
        assert!(!added.is_empty() && added.contains(named), "{added}");
    }
}

/// A saved preference of the wrong type starts with its default and the status bar names it, and the preferences
/// saved with it are kept. Saved preferences that are no table at all start with every default. Without a value that
/// can't be read, the status bar says nothing.
#[test]
fn a_saved_preference_that_cannot_be_read_leaves_the_others_as_saved() {
    let default = Prefs::default();
    let read = |saved: Value| {
        let mut a = app();
        a.ui.status.clear();
        a.ui.engine_prefs = saved;
        restore(&mut a);
        ((a.session.prefs.keyboard_increment, a.session.prefs.lock_guides_by_default), a.ui.status.clone())
    };
    assert_ne!(default.keyboard_increment, 7.0);
    let label = vectorcraft_engine::cmd::prefscmds::spec("lockGuidesByDefault").unwrap().label;
    let (kept, status) = read(json!({"keyboardIncrement": 7, "lockGuidesByDefault": "yes"}));
    assert_eq!(kept, (7.0, default.lock_guides_by_default));
    assert!(status.contains(label), "{status}");
    let (_, status) = read(json!({
        "lockGuidesByDefault": "yes",
        "toolSettingsVersion": "current",
        "pluginsFolder": "",
        "pluginsFolderConfined": "invalid",
    }));
    let folder_label = vectorcraft_engine::cmd::prefscmds::spec("pluginsFolder").unwrap().label;
    for name in [label, "toolSettingsVersion", folder_label] {
        assert!(status.contains(name), "missing {name} in {status}");
    }
    let warning_without_name = |key: &str, name: &str| {
        let (_, status) = read(json!({(key): "invalid"}));
        assert!(status.contains(name), "missing {name} in {status}");
        status.replace(name, "")
    };
    let default_warning = warning_without_name("lockGuidesByDefault", label);
    let version_warning = warning_without_name("toolSettingsVersion", "toolSettingsVersion");
    let folder_warning = warning_without_name("pluginsFolderConfined", folder_label);
    assert_ne!(default_warning, version_warning);
    assert_ne!(default_warning, folder_warning);
    assert_ne!(version_warning, folder_warning);
    let (none, status) = read(json!([7]));
    assert_eq!(none, (default.keyboard_increment, default.lock_guides_by_default));
    assert_ne!(status, "");
    assert_eq!(read(json!({"keyboardIncrement": 7, "lockGuidesByDefault": true})), ((7.0, true), String::new()));
}

/// A saved number outside its preference's range starts with the default. The status bar names the preference, and says
/// something else than for a value that is no number. The preferences the app hands over to be saved hold the default,
/// so the next start says nothing.
#[test]
fn a_saved_number_outside_its_range_starts_with_the_default() {
    let mut a = app();
    let read = |a: &mut VectorcraftApp, value: Value| {
        a.ui.status.clear();
        a.ui.engine_prefs = json!({"keyboardIncrement": value, "lockGuidesByDefault": true});
        restore(a);
        assert_eq!((a.session.prefs.keyboard_increment, a.session.prefs.lock_guides_by_default), (Prefs::default().keyboard_increment, true));
        let status = a.ui.status.clone();
        snapshot(a);
        a.ui.status.clear();
        restore(a);
        assert!(a.ui.status.is_empty(), "{}", a.ui.status);
        status
    };
    let notices = [json!(1e300), json!(-5), json!("wide")].map(|value| read(&mut a, value));
    let label = vectorcraft_engine::cmd::prefscmds::spec("keyboardIncrement").unwrap().label;
    assert!(notices.iter().all(|notice| notice.contains(label)), "{notices:?}");
    assert_eq!(notices[0], notices[1]);
    assert_ne!(notices[0], notices[2]);
}

/// A saved preset that can't be read is named in the status bar. The other presets are kept, including in the
/// preferences the app hands over to be saved.
#[test]
fn a_saved_preset_that_cannot_be_read_leaves_the_other_presets() {
    let mut a = app();
    a.ui.status.clear();
    a.ui.engine_prefs = json!({"printPresets": [{"name": "Damaged", "settings": 5}, {"name": "Proof"}]});
    restore(&mut a);
    let names = |a: &VectorcraftApp| a.session.prefs.print_presets.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&a), ["Proof"]);
    assert!(a.ui.status.contains("printPresets") && a.ui.status.contains("Damaged"), "{}", a.ui.status);
    assert!(!a.ui.status.contains("Proof"), "{}", a.ui.status);

    snapshot(&mut a);
    a.ui.status.clear();
    restore(&mut a);
    assert_eq!(names(&a), ["Proof"]);
    assert!(a.ui.status.is_empty(), "{}", a.ui.status);
}

/// Neither docs/control-protocol.md nor Preferences lists `__titlebarFromEnv` or `__desktopKeepsFrame` as fields.
/// With the variable set and a desktop that draws the frame, `ui.dialog.set` of either is refused.
#[test]
fn the_documented_title_bar_state_is_not_a_preferences_field() {
    let mut a = app();
    a.titlebar_from_env = Some("VECTORCRAFT_TITLEBAR");
    a.desktop_keeps_frame = true;
    open(&mut a, Some("User Interface"));
    let listed = fields(&a).expect("Preferences is open");
    assert!(listed.contains_key("systemTitleBar"), "the setting is listed");
    for field in ["__titlebarFromEnv", "__desktopKeepsFrame"] {
        assert!(
            !include_str!("../../../../docs/control-protocol.md").contains(&format!("`{field}`")),
            "docs/control-protocol.md names {field}, which Preferences does not list"
        );
        assert!(!listed.contains_key(field), "{field} is listed");
        let r = crate::testing::control_reply(&mut a, "ui.dialog.set", json!({"field": field, "value": false}));
        assert_eq!(r["ok"], false, "Preferences takes {field}: {r}");
        assert_eq!(r["error"], format!("unknown preference `{field}`"), "{r}");
    }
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

/// A restored Hold Shortcut Delay outside its range opens as the delay in use, and OK keeps it.
#[test]
fn a_restored_hold_shortcut_delay_outside_its_range_opens_as_the_delay_in_use() {
    for (saved, used) in [(5.0, 1.0), (0.05, 0.2)] {
        let mut a = app();
        a.session.prefs.key_hold_delay = saved;
        open(&mut a, Some("General"));
        assert!(same(&field(&a, "keyHoldDelay"), &json!(used)), "{saved}");
        confirm(&mut a).unwrap();
        assert_eq!(a.session.prefs.key_hold_delay, used, "{saved}");
    }
}

/// A search lists the preference whose control is in the Repeater panel. Its button applies the changes made in the
/// window, closes it and opens the panel.
#[test]
fn a_search_leads_to_the_repeater_panels_option() {
    let mut panel = searching_for_the_repeater_option(json!(7.0));
    panel.click("Open Repeater");
    let a = panel.app();
    assert!(!is_open(&a), "Preferences closes");
    assert_eq!(a.session.prefs.to_json()["keyboardIncrement"], json!(7.0), "the change is applied");
    assert!(crate::panel_docking::showing(&a.ui, "repeater"), "{}", a.ui.status);
}

/// A file `prefs.import` can't use changes nothing, the draft's edits included, and the refusal
/// says why.
#[test]
fn import_preferences_of_a_bad_file_changes_nothing() {
    let dir = temp_folder("prefs-bad-file");
    let path = dir.join("newer.json");
    std::fs::write(&path, r#"{"format": "vectorcraft-preferences", "version": 2, "prefs": {"uiAccent": "pink"}}"#).unwrap();
    let path = path.to_string_lossy().into_owned();
    let mut a = app_with_files();
    let before = a.session.prefs.to_json();
    open(&mut a, Some("General"));
    set_field(&mut a, "keyboardIncrement", json!(9)).unwrap();
    let err = a.run("prefs.import", json!({"path": path})).unwrap_err();
    assert!(err.contains("newer version of VectorCraft"), "{err}");
    assert_eq!(a.session.prefs.to_json(), before);
    assert!(same(&field(&a, "keyboardIncrement"), &json!(9)), "the window keeps its edits");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `prefs.import` from a script or MCP while Preferences is open: the window shows the imported
/// values.
#[test]
fn prefs_import_refreshes_an_open_preferences_dialog() {
    let mut a = app();
    open(&mut a, Some("General"));
    let data = json!({"format": "vectorcraft-preferences", "version": 1, "prefs": {"keyboardIncrement": 7}}).to_string();
    a.run("prefs.import", json!({ "data": data })).unwrap();
    assert!(same(&field(&a, "keyboardIncrement"), &json!(7.0)));
    assert_eq!(a.ui.engine_prefs["keyboardIncrement"], json!(7.0));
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

/// A folder that no folder can be created in, or that is not there, is refused on OK with the
/// engine's message, and the draft keeps its value.
#[test]
fn a_recovery_folder_that_cannot_be_written_is_refused() {
    let dir = temp_folder("recovery-refused");
    let file = dir.join("not-a-folder.txt");
    std::fs::write(&file, b"x").unwrap();
    let mut a = app();
    open(&mut a, Some("File Handling"));
    for path in [file.clone(), dir.join("missing")] {
        let path = path.to_string_lossy().into_owned();
        set_field(&mut a, "recoveryFolder", json!(path)).unwrap();
        assert_eq!(confirm(&mut a), Err(format!("{path} is not a folder")));
        assert!(is_open(&a));
        assert_eq!(field(&a, "recoveryFolder"), json!(path), "the draft keeps what was typed");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let locked = dir.join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        // An account that may write anyway (root) has nothing to refuse.
        if std::fs::create_dir(locked.join("probe")).is_err() {
            set_field(&mut a, "recoveryFolder", json!(locked.to_string_lossy())).unwrap();
            let err = confirm(&mut a).unwrap_err();
            assert!(err.starts_with("Data Recovery can't keep copies in "), "{err}");
        }
        let _ = std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755));
        // A folder that can be written but not listed: the recovery store lists its folders.
        let unlisted = dir.join("unlisted");
        std::fs::create_dir(&unlisted).unwrap();
        std::fs::set_permissions(&unlisted, std::fs::Permissions::from_mode(0o333)).unwrap();
        // An account that may list anyway (root) has nothing to refuse.
        if std::fs::read_dir(&unlisted).is_err() {
            set_field(&mut a, "recoveryFolder", json!(unlisted.to_string_lossy())).unwrap();
            let err = confirm(&mut a).unwrap_err();
            assert!(err.starts_with("Data Recovery can't keep copies in "), "{err}");
        }
        let _ = std::fs::set_permissions(&unlisted, std::fs::Permissions::from_mode(0o755));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Under automation roots, OK refuses a typed folder outside them before it looks at the folder.
#[test]
fn ok_refuses_a_typed_folder_outside_the_automation_roots_before_looking_at_it() {
    use vectorcraft_engine::file_access::{self, Access};
    let dir = temp_folder("typed-roots");
    let inside = dir.join("inside");
    std::fs::create_dir_all(&inside).unwrap();
    let outside = dir.join("outside-missing").to_string_lossy().into_owned();
    let roots = file_access::AutomationRoots::new(&[inside.as_path()], &[inside.as_path()]).unwrap().unwrap();
    for (key, access) in [("recoveryFolder", Access::Write), ("pluginsFolder", Access::Read)] {
        let mut a = app();
        open(&mut a, Some("File Handling"));
        set_field(&mut a, key, json!(outside)).unwrap();
        let r = file_access::confine(Some(&roots), || confirm(&mut a));
        assert_eq!(r, Err(roots.check(&outside, access).unwrap_err()), "{key}");
        assert!(is_open(&a), "{key}: the window stays open");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// User Interface › Direction: Language lays an Arabic, Persian or Hebrew interface out right to left and an English one
/// left to right, egui's own widgets included; Left to Right and Right to Left override the language both ways.
#[test]
fn direction_follows_the_language_unless_set() {
    let mut a = app();
    assert_eq!(a.session.prefs.ui_direction, "language");
    assert_eq!(interface_rtl(&mut a), (false, false), "English runs left to right");
    for rtl in ["ar", "fa", "he"] {
        a.run("prefs.set", json!({"key": "interfaceLanguage", "value": rtl})).unwrap();
        assert_eq!(interface_rtl(&mut a), (true, true), "{rtl} runs right to left");
    }
    a.run("prefs.set", json!({"key": "uiDirection", "value": "ltr"})).unwrap();
    assert_eq!(interface_rtl(&mut a), (false, false), "Left to Right keeps a Persian interface left to right");
    a.run("prefs.set", json!({"key": "interfaceLanguage", "value": "en"})).unwrap();
    a.run("prefs.set", json!({"key": "uiDirection", "value": "rtl"})).unwrap();
    assert_eq!(interface_rtl(&mut a), (true, true), "Right to Left lays an English interface out right to left");
    a.run("prefs.set", json!({"key": "uiDirection", "value": "language"})).unwrap();
    assert_eq!(interface_rtl(&mut a), (false, false), "back to the language's direction");
}

#[test]
fn preferences_opens_at_its_compact_size_with_visible_footer() {
    use egui::accesskit::Role;

    let mut a = app();
    open(&mut a, Some("General"));
    let tree = settled_tree(&mut a);
    let bounds = tree
        .nodes
        .iter()
        .find(|(_, n)| n.role() == Role::Dialog && n.label() == Some("Preferences"))
        .and_then(|(_, n)| n.bounds())
        .expect("Preferences dialog bounds");
    assert!((780.0..=840.0).contains(&(bounds.x1 - bounds.x0)), "{bounds:?}");
    assert!((580.0..=640.0).contains(&(bounds.y1 - bounds.y0)), "{bounds:?}");
    for label in ["Previous", "Next", "Apply", "Cancel", "OK"] {
        let button = tree
            .nodes
            .iter()
            .find(|(_, n)| n.role() == Role::Button && n.label() == Some(label))
            .and_then(|(_, n)| n.bounds())
            .expect("Preferences footer button");
        assert!(button.x1 > button.x0 && button.y1 > button.y0, "{label}: {button:?}");
        assert!(
            button.x0 >= bounds.x0 && button.y0 >= bounds.y0 && button.x1 <= bounds.x1 && button.y1 <= bounds.y1,
            "{label}: {button:?} in {bounds:?}"
        );
    }
}

/// Picking the folder already shown overrides a later `prefs.set` when OK saves. Canceling the picker keeps the `prefs.set` value.
#[test]
fn browsing_for_the_draft_folder_overrides_a_later_prefs_set() {
    let key = "fontsFolder";
    let original = temp_folder("browse-draft-fonts");
    let other = temp_folder("browse-external-fonts");
    let original_path = original.to_str().unwrap();
    let other_path = other.to_str().unwrap();
    for canceled in [true, false] {
        let mut a = app();
        let picker = crate::tests::picks::scripted(&mut a);
        a.run("prefs.set", json!({"key": key, "value": original_path})).unwrap();
        open(&mut a, Some("Type"));
        a.run("prefs.set", json!({"key": key, "value": other_path})).unwrap();
        let (browse, _) = folder_row(&mut a, key, "Additional Fonts Folder");
        assert_eq!(field(&a, key), json!(original_path));
        act(&mut a, browse, egui::accesskit::Action::Click);
        let expected = if canceled {
            picker.cancel();
            other_path
        } else {
            picker.answer(&[original_path]);
            original_path
        };
        settled_tree(&mut a);
        confirm(&mut a).unwrap();
        assert_eq!(a.session.prefs.to_json()[key], json!(expected), "canceled: {canceled}");
    }
    let _ = std::fs::remove_dir_all(&original);
    let _ = std::fs::remove_dir_all(&other);
}

#[test]
fn a_refused_preferences_batch_leaves_the_entire_draft_unchanged() {
    let mut a = app();
    open(&mut a, None);
    set_field(&mut a, "keyboardIncrement", json!(7)).unwrap();
    let before = fields(&a).unwrap();
    let reply = crate::testing::control_reply(
        &mut a,
        "ui.dialog.set",
        json!({
            "dialog": "preferences",
            "fields": [
                {"field": "__category", "value": "Smart Guides"},
                {"field": "__search", "value": "grid"},
                {"field": "keyboardIncrement", "value": 9},
                {"field": "keyboardIncrement", "value": "invalid"},
            ],
            "action": "confirm"
        }),
    );
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(fields(&a).unwrap(), before);
    assert!(is_open(&a));
    let reply = crate::testing::control_reply(&mut a, "ui.dialog.confirm", json!({"dialog": "preferences"}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(a.session.prefs.to_json()["keyboardIncrement"].as_f64(), Some(7.0));
}
