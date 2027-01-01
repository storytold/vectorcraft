use craft::ui::runtime::commands::keymap;
use egui::Key;
use serde_json::json;
use vectorcraft_tools::{PointerEvent, PointerKind};

use super::*;

/// The row of the While Held tab for a view command.
fn held_view(command: &str) -> String {
    CommandRef::with_params(WHILE_HELD, json!({ "command": command })).key()
}

/// The row of the While Held tab for a preference.
fn held_preference(key: &str) -> String {
    CommandRef::with_params(WHILE_HELD, json!({ "preference": key })).key()
}

/// An app with a 400 × 300 document whose window has drawn a frame, where `row` has the shortcut F.
fn app_with_f(row: &str) -> (VectorcraftApp, egui::Context) {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![], true);
    app.run("shortcuts.set", json!({"id": row, "shortcut": "F", "force": true})).unwrap();
    frame(&mut app, &ctx, vec![], true);
    (app, ctx)
}

/// One whole frame of the app delivering `events`, in a window that has the keyboard or not.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>, focused: bool) {
    let raw = egui::RawInput {
        events,
        focused,
        time: Some(ctx.input(|i| i.time) + 0.05),
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
        ..Default::default()
    };
    crate::testing::app_frame(app, ctx, raw);
}

fn f_key(pressed: bool) -> egui::Event {
    egui::Event::Key { key: Key::F, physical_key: Some(Key::F), pressed, repeat: false, modifiers: egui::Modifiers::NONE }
}

/// F goes down (or repeats while it is down), typing its letter.
fn press_f(app: &mut VectorcraftApp, ctx: &egui::Context) {
    frame(app, ctx, vec![f_key(true), egui::Event::Text("f".into())], true);
}

fn release_f(app: &mut VectorcraftApp, ctx: &egui::Context) {
    frame(app, ctx, vec![f_key(false)], true);
}

/// Runs `phase` of a key with the command `row`, as the window runs a fired command.
fn fire(app: &mut VectorcraftApp, ctx: &egui::Context, row: &str, phase: FirePhase) {
    let fired = Fired::new(crate::keymap::command_of(row), FireSource::Key, phase, 0.0);
    crate::shortcuts::run_fired(app, ctx, &fired);
}

/// The keys of the two old boxes choose System and VectorCraft, on the systems that show Title Bar.
#[cfg(not(any(target_arch = "wasm32", target_os = "macos", target_os = "windows")))]
#[test]
fn existing_title_bar_shortcuts_switch_the_combined_choice() {
    let binding = |key| CommandRef::with_params(TOGGLE, json!({ "key": key })).key();
    let integrated = binding("appTitleBar");
    let system = binding("systemTitleBar");
    for (key, label) in [(&integrated, "Title Bar (VectorCraft)"), (&system, "Title Bar (System)")] {
        let row = rows().iter().find(|row| row.command.key() == key.as_str()).unwrap();
        assert_eq!(row.label, label);
        assert_eq!(row.group, "Preferences › User Interface › Window");
    }
    let (mut app, ctx) = app_with_f(&integrated);
    app.run("prefs.set", json!({"values": {"systemTitleBar": true, "appTitleBar": true}})).unwrap();
    let saved = |app: &VectorcraftApp| (app.session.prefs.system_title_bar, app.session.prefs.app_title_bar);
    press_f(&mut app, &ctx);
    assert_eq!(saved(&app), (false, true), "the app binding selects VectorCraft even from System");
    release_f(&mut app, &ctx);
    press_f(&mut app, &ctx);
    assert_eq!(saved(&app), (false, false), "pressing the selected choice returns to Automatic");
    release_f(&mut app, &ctx);
    fire(&mut app, &ctx, &system, FirePhase::Press);
    assert_eq!(saved(&app), (true, false));
}

/// The settings the app would save have the setting's own value while a key inverts it, and the change is no undo step.
#[test]
fn a_held_key_inverts_a_view_setting_until_it_is_let_go() {
    let (mut app, ctx) = app_with_f(&held_view("view.smartGuides"));
    let undo = app.session.active().unwrap().history.undo.len();
    assert!(app.ui.view.smart_guides);
    press_f(&mut app, &ctx);
    assert!(!app.ui.view.smart_guides, "{}", app.ui.status);
    assert!(crate::settings::from_app(&app).ui.view.smart_guides, "the inverted value is not saved");
    press_f(&mut app, &ctx);
    assert!(!app.ui.view.smart_guides, "a repeat of the key does nothing");
    release_f(&mut app, &ctx);
    assert!(app.ui.view.smart_guides);
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
}

#[test]
fn a_held_key_shows_the_object_centers_until_it_is_let_go() {
    let (mut app, ctx) = app_with_f(&held_view("view.objectCenters"));
    assert!(!app.ui.view.object_centers);
    press_f(&mut app, &ctx);
    assert!(app.ui.view.object_centers, "{}", app.ui.status);
    release_f(&mut app, &ctx);
    assert!(!app.ui.view.object_centers);
}

#[test]
fn a_held_key_inverts_a_preference_until_it_is_let_go() {
    let (mut app, ctx) = app_with_f(&held_preference("selectInsideUnfilledShapes"));
    let own = app.session.prefs.select_inside_unfilled_shapes;
    press_f(&mut app, &ctx);
    assert_eq!(app.session.prefs.select_inside_unfilled_shapes, !own, "{}", app.ui.status);
    assert_eq!(crate::settings::from_app(&app).ui.engine_prefs["selectInsideUnfilledShapes"], json!(own), "the inverted value is not saved");
    release_f(&mut app, &ctx);
    assert_eq!(app.session.prefs.select_inside_unfilled_shapes, own);
}

/// Outline goes back in the view the key inverted when another document becomes active.
#[test]
fn outline_goes_back_when_another_document_becomes_active() {
    let (mut app, ctx) = app_with_f(&held_view("view.outline"));
    press_f(&mut app, &ctx);
    assert!(app.views[0].outline, "{}", app.ui.status);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    frame(&mut app, &ctx, vec![], true);
    assert_eq!(app.views.iter().map(|view| view.outline).collect::<Vec<_>>(), [false, false]);
    release_f(&mut app, &ctx);
    assert_eq!(app.views.iter().map(|view| view.outline).collect::<Vec<_>>(), [false, false]);
}

#[test]
fn outline_goes_back_when_another_view_of_the_same_document_becomes_active() {
    use crate::doc_windows::views::{show_window, view};

    let (mut app, ctx) = app_with_f(&held_view("view.outline"));
    app.run("window.newWindow", json!({})).unwrap();
    press_f(&mut app, &ctx);
    assert!(view(&app, (0, 2)).unwrap().outline);
    assert!(!view(&app, (0, 1)).unwrap().outline);

    show_window(&mut app, (0, 1));
    frame(&mut app, &ctx, vec![], true);
    assert!(!view(&app, (0, 2)).unwrap().outline);
    assert!(!view(&app, (0, 1)).unwrap().outline);
    release_f(&mut app, &ctx);
    assert!(!view(&app, (0, 1)).unwrap().outline);

    press_f(&mut app, &ctx);
    assert!(view(&app, (0, 1)).unwrap().outline);
    app.run("window.newWindow", json!({})).unwrap();
    assert!(!view(&app, (0, 3)).unwrap().outline);
    release_f(&mut app, &ctx);
    assert!(!view(&app, (0, 1)).unwrap().outline);
}

#[test]
fn creating_a_document_in_pixel_preview_keeps_pixel_preview_on_after_release() {
    let (mut app, ctx) = app_with_f(&held_view("view.pixelPreview"));
    app.run("file.newPresets.save", json!({"name": "Pixels", "previewMode": "pixel"})).unwrap();
    for params in [json!({"previewMode": "pixel"}), json!({"previewMode": "Pixel"}), json!({"preset": "Pixels"})] {
        app.ui.view.pixel_preview = false;
        press_f(&mut app, &ctx);
        assert!(app.ui.view.pixel_preview);
        assert_eq!(app.run("file.new", params).unwrap()["previewMode"], "pixel");
        release_f(&mut app, &ctx);
        assert!(app.ui.view.pixel_preview);
    }
}

/// The value goes back at the release during a drag, and a press during one acts too.
#[test]
fn a_held_key_acts_during_a_drag() {
    let (mut app, ctx) = app_with_f(&held_view("view.snapToPoint"));
    let own = app.ui.view.snap_to_point;
    app.select_tool("rectangle");
    let view = app.view_info();
    app.session.pointer(&PointerEvent::new(PointerKind::Down, 50.0, 50.0), view).unwrap();
    app.session.pointer(&PointerEvent::new(PointerKind::Drag, 120.0, 110.0), view).unwrap();
    assert!(app.session.tool_busy(), "the Rectangle tool is dragging");
    let row = held_view("view.snapToPoint");
    fire(&mut app, &ctx, &row, FirePhase::Press);
    assert_eq!(app.ui.view.snap_to_point, !own);
    fire(&mut app, &ctx, &row, FirePhase::Release);
    assert_eq!(app.ui.view.snap_to_point, own);
    assert!(app.session.tool_busy(), "the drag goes on");
}

/// The setting goes back when the last of two keys that hold it is let go.
#[test]
fn two_keys_hold_one_setting_until_the_last_release() {
    let row = held_view("view.edges");
    let (mut app, ctx) = app_with_f(&row);
    let own = app.ui.view.edges;
    for (phase, value) in
        [(FirePhase::Press, !own), (FirePhase::Press, !own), (FirePhase::Repeat, !own), (FirePhase::Release, !own), (FirePhase::Release, own)]
    {
        fire(&mut app, &ctx, &row, phase);
        assert_eq!(app.ui.view.edges, value, "after {phase:?}");
    }
}

#[test]
fn a_window_that_loses_the_keyboard_puts_the_setting_back() {
    let (mut app, ctx) = app_with_f(&held_view("view.smartGuides"));
    press_f(&mut app, &ctx);
    assert!(!app.ui.view.smart_guides);
    frame(&mut app, &ctx, vec![egui::Event::WindowFocused(false)], false);
    frame(&mut app, &ctx, vec![], false);
    assert!(app.ui.view.smart_guides);
}

/// A dialog puts the setting back. Preferences does so before it reads its rows, so OK does not keep the inverted value.
#[test]
fn a_dialog_puts_the_setting_back() {
    let (mut app, ctx) = app_with_f(&held_view("view.smartGuides"));
    press_f(&mut app, &ctx);
    app.run("file.newDialog", json!({})).unwrap();
    frame(&mut app, &ctx, vec![], true);
    assert!(app.ui.view.smart_guides, "the New Document dialog opened");

    let (mut app, ctx) = app_with_f(&held_preference("selectInsideUnfilledShapes"));
    let own = app.session.prefs.select_inside_unfilled_shapes;
    press_f(&mut app, &ctx);
    app.run("edit.preferences", json!({})).unwrap();
    assert_eq!(app.session.prefs.select_inside_unfilled_shapes, own);
    let fields = crate::prefs_dialog::fields(&app).expect("Preferences is open");
    assert_eq!(fields["selectInsideUnfilledShapes"], json!(own));
}

/// Guide Grid shows hidden guides itself, also when a held key showed them as it opened.
#[test]
fn guide_grid_shows_the_guides_after_the_release_and_hides_them_on_cancel() {
    let (mut app, ctx) = app_with_f(&held_view("view.guides"));
    app.ui.view.guides = false;
    press_f(&mut app, &ctx);
    assert!(app.ui.view.guides);
    app.run("ui.menuDialog", json!({"command": crate::dialogs::guide_grid::CMD})).unwrap();
    frame(&mut app, &ctx, vec![], true);
    release_f(&mut app, &ctx);
    assert!(app.ui.view.guides, "the release does not hide the preview");
    let id = app.object_dialogs.guide_grid.as_ref().unwrap().id;
    crate::testing::picks::cancel_dialog(&mut app, id);
    frame(&mut app, &ctx, vec![], true);
    assert!(!app.ui.view.guides);
}

/// A value set for good while the key is down stays after the release.
#[test]
fn a_setting_changed_while_its_key_is_down_keeps_the_change() {
    let (mut app, ctx) = app_with_f(&held_preference("selectInsideUnfilledShapes"));
    let own = app.session.prefs.select_inside_unfilled_shapes;
    press_f(&mut app, &ctx);
    app.run("prefs.set", json!({"key": "selectInsideUnfilledShapes", "value": !own})).unwrap();
    assert_eq!(crate::settings::from_app(&app).ui.engine_prefs["selectInsideUnfilledShapes"], json!(!own));
    release_f(&mut app, &ctx);
    assert_eq!(app.session.prefs.select_inside_unfilled_shapes, !own);
}

/// A command that sets a view setting to the value it has while its key is down sets it for good, and a new workspace
/// keeps the rulers setting itself.
#[test]
fn a_command_that_sets_or_saves_a_held_view_setting_uses_its_own_value() {
    let row = held_view("view.shapeWidgets");
    let (mut app, ctx) = app_with_f(&row);
    let rulers = held_view("view.rulers");
    let own = app.ui.view.rulers;
    assert!(app.ui.view.shape_widgets);
    fire(&mut app, &ctx, &row, FirePhase::Press);
    fire(&mut app, &ctx, &rulers, FirePhase::Press);
    app.run("view.shapeWidgets", json!({"on": false})).unwrap();
    assert_eq!(app.ui.view.rulers, !own);
    fire(&mut app, &ctx, &row, FirePhase::Release);
    assert!(!app.ui.view.shape_widgets);

    app.run("window.workspace.new", json!({"name": "Mine"})).unwrap();
    assert_eq!(app.ui.workspaces.records.values().map(|record| record.rulers).collect::<Vec<_>>(), [own]);
}

/// A workspace that sets Smart Guides saves its own value while a key inverts it, and the workspace left for another
/// keeps that value too.
#[test]
fn a_workspace_with_a_held_view_setting_keeps_its_own_value() {
    let row = held_view("view.smartGuides");
    let (mut app, ctx) = app_with_f(&row);
    assert!(app.ui.view.smart_guides);
    app.run("window.workspace.setOptions", json!({"smartGuides": true})).unwrap();
    fire(&mut app, &ctx, &row, FirePhase::Press);
    assert!(!app.ui.view.smart_guides);
    app.run("window.workspace.new", json!({"name": "Mine"})).unwrap();
    assert_eq!(app.ui.workspaces.records.values().map(|record| record.options.smart_guides).collect::<Vec<_>>(), [Some(true)]);
    fire(&mut app, &ctx, &row, FirePhase::Release);
    fire(&mut app, &ctx, &row, FirePhase::Press);
    assert!(!app.ui.view.smart_guides);
    crate::workspaces::save_from_dialog(&mut app, "Mine").unwrap();
    assert_eq!(app.ui.workspaces.records.values().map(|record| record.options.smart_guides).collect::<Vec<_>>(), [Some(true)]);
    fire(&mut app, &ctx, &row, FirePhase::Release);
    fire(&mut app, &ctx, &row, FirePhase::Press);
    assert!(!app.ui.view.smart_guides);
    app.run("window.workspace", json!({"name": "Painting"})).unwrap();
    assert!(app.ui.view.smart_guides, "the shared value");
    fire(&mut app, &ctx, &row, FirePhase::Release);
    app.run("window.workspace", json!({"name": "Mine"})).unwrap();
    assert!(app.ui.view.smart_guides, "the workspace's value");
}

/// Setting a held switch ends its hold. Setting another option leaves the switch held until release.
#[test]
fn setting_workspace_options_ends_only_the_holds_it_sets() {
    let (mut app, ctx) = app_with_f(&held_view("view.smartGuides"));
    let set = "window.workspace.setOptions";
    app.run(set, json!({"smartGuides": true})).unwrap();

    press_f(&mut app, &ctx);
    assert!(!app.ui.view.smart_guides);
    app.run(set, json!({"keyboardIncrement": 8})).unwrap();
    assert!(!app.ui.view.smart_guides);
    release_f(&mut app, &ctx);
    assert!(app.ui.view.smart_guides);

    press_f(&mut app, &ctx);
    assert!(!app.ui.view.smart_guides);
    app.run(set, json!({"smartGuides": false})).unwrap();
    release_f(&mut app, &ctx);
    assert!(!app.ui.view.smart_guides);
}

#[test]
fn a_batch_that_sets_a_held_preference_keeps_the_change() {
    let key = "selectInsideUnfilledShapes";
    let (mut app, ctx) = app_with_f(&held_preference(key));
    let own = app.session.prefs.select_inside_unfilled_shapes;
    press_f(&mut app, &ctx);
    app.run("command.batch", json!({"commands": [{"command": "prefs.set", "params": {"key": key, "value": !own}}]})).unwrap();
    assert_eq!(crate::settings::from_app(&app).ui.engine_prefs[key], json!(!own));
    release_f(&mut app, &ctx);
    assert_eq!(app.session.prefs.select_inside_unfilled_shapes, !own);
}

/// A command that is refused changes no setting: the key that is still down keeps inverting its own, and its release
/// puts it back.
#[test]
fn a_refused_command_leaves_the_hold() {
    let key = "selectInsideUnfilledShapes";
    let preference = held_preference(key);
    let set = json!({"key": key, "value": "maybe"});
    for (row, command, params) in [
        (&preference, "prefs.set", set.clone()),
        (&preference, "prefs.set", json!({"values": {key: true, "noSuchPreference": 1}})),
        (&preference, "command.batch", json!({"commands": [{"command": "prefs.set", "params": set}]})),
        (&preference, "prefs.reset", json!({"category": "No such category"})),
        (&held_view("view.smartGuides"), menus::snapping_presets::COMMAND, json!({"preset": "No such preset"})),
        (&held_view("view.smartGuides"), "window.workspace.setOptions", json!({"smartGuides": "on"})),
    ] {
        let (mut app, ctx) = app_with_f(row);
        let value = |app: &VectorcraftApp| (app.session.prefs.select_inside_unfilled_shapes, app.ui.view.smart_guides);
        let own = value(&app);
        press_f(&mut app, &ctx);
        let held = value(&app);
        assert_ne!(held, own);
        app.run(command, params.clone()).unwrap_err();
        assert_eq!(value(&app), held, "{command} {params}");
        frame(&mut app, &ctx, vec![], true);
        assert_eq!(value(&app), held, "{command} {params}: the next pass");
        release_f(&mut app, &ctx);
        assert_eq!(value(&app), own, "{command} {params}: the release");
    }
}

/// After its hold ended early, a key that is still down changes nothing, nor does its release.
#[test]
fn a_hold_that_ended_early_stays_over_until_its_keys_are_let_go() {
    let row = held_view("view.edges");
    let (mut app, ctx) = app_with_f(&row);
    let own = app.ui.view.edges;
    fire(&mut app, &ctx, &row, FirePhase::Press);
    end(&mut app);
    assert_eq!(app.ui.view.edges, own);
    for (phase, value) in
        [(FirePhase::Press, own), (FirePhase::Release, own), (FirePhase::Release, own), (FirePhase::Press, !own), (FirePhase::Release, own)]
    {
        fire(&mut app, &ctx, &row, phase);
        assert_eq!(app.ui.view.edges, value, "after {phase:?}");
    }
}

/// The guides that a release hides leave the selection, and an action being recorded gets no step for it.
#[test]
fn guides_hidden_by_a_release_leave_the_selection() {
    let row = held_view("view.guides");
    let (mut app, ctx) = app_with_f(&row);
    app.run("guide.add", json!({"vertical": true, "pos": 50})).unwrap();
    app.ui.view.guides = false;
    fire(&mut app, &ctx, &row, FirePhase::Press);
    assert!(app.ui.view.guides);
    app.run("guide.select", json!({"indexes": [0]})).unwrap();
    assert!(!app.session.active().unwrap().selection.guides.is_empty());
    fire(&mut app, &ctx, &row, FirePhase::Release);
    let journal = app.session.journal.len();
    frame(&mut app, &ctx, vec![], true);
    assert!(app.session.active().unwrap().selection.guides.is_empty());
    assert_eq!(app.session.journal.len(), journal);
}

#[test]
fn typing_keeps_the_letter() {
    let (mut app, ctx) = app_with_f(&held_view("view.smartGuides"));
    app.run("text.create", json!({"x": 20, "y": 50, "text": "Hi"})).unwrap();
    app.select_tool("type");
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    assert!(app.session.tool_wants_text());
    frame(&mut app, &ctx, vec![], true);
    press_f(&mut app, &ctx);
    assert!(app.ui.view.smart_guides);
}

/// The guides can't be shown while Trim View hides them, as with their own command.
#[test]
fn trim_view_keeps_the_guides_hidden() {
    let row = held_view("view.guides");
    let (mut app, ctx) = app_with_f(&row);
    app.ui.view.trim_view = true;
    let own = app.ui.view.guides;
    fire(&mut app, &ctx, &row, FirePhase::Press);
    assert_eq!(app.ui.view.guides, own);
    assert_eq!(app.ui.status, menus::TRIM_VIEW_HIDES);
    fire(&mut app, &ctx, &row, FirePhase::Release);
    assert_eq!(app.ui.view.guides, own);
}

#[test]
fn the_toggle_command_saves_the_preference() {
    let row = CommandRef::with_params(TOGGLE, json!({ "key": "usePreciseCursors" })).key();
    let (mut app, ctx) = app_with_f(&row);
    let own = app.session.prefs.use_precise_cursors;
    press_f(&mut app, &ctx);
    release_f(&mut app, &ctx);
    assert_eq!(app.session.prefs.use_precise_cursors, !own, "{}", app.ui.status);
    assert!(app.prefs_changed, "the host is asked to save it");
    assert_eq!(app.run(TOGGLE, json!({"key": "usePreciseCursors"})).unwrap(), json!(own));
    for params in [json!({}), json!({"key": "nothing"}), json!({"key": "constrainAngle"}), json!({"key": "usePreciseCursors", "on": true})] {
        assert!(app.run_as_request(TOGGLE, params.clone()).is_err(), "{params}");
    }
    assert_eq!(app.session.prefs.use_precise_cursors, own);
}

#[test]
fn a_repeating_key_toggles_the_preference_once() {
    let row = CommandRef::with_params(TOGGLE, json!({ "key": "usePreciseCursors" })).key();
    let (mut app, ctx) = app_with_f(&row);
    let own = app.session.prefs.use_precise_cursors;
    press_f(&mut app, &ctx);
    assert_eq!(app.session.prefs.use_precise_cursors, !own);
    fire(&mut app, &ctx, &row, FirePhase::Repeat);
    assert_eq!(app.session.prefs.use_precise_cursors, !own);
    release_f(&mut app, &ctx);
    assert_eq!(app.session.prefs.use_precise_cursors, !own);
}

/// Without a key there is no release that would put the setting back.
#[test]
fn a_held_row_runs_only_from_a_key() {
    let (mut app, _) = app_with_f(&held_view("view.smartGuides"));
    assert!(app.run(WHILE_HELD, json!({"command": "view.smartGuides"})).is_err());
    assert!(app.ui.view.smart_guides);
}

/// A held row takes an ordinary shortcut only, and one that another command has is refused as for any command.
#[test]
fn a_held_row_takes_a_free_ordinary_shortcut() {
    let row = held_view("view.smartGuides");
    let (mut app, _) = app_with_f(&row);
    let other = held_view("view.grid");
    assert!(app.run("shortcuts.set", json!({"id": other, "hold": "J"})).is_err(), "a hold shortcut waits before it acts");
    let taken = app.run("shortcuts.set", json!({"id": other, "shortcut": "F"})).unwrap_err();
    assert!(taken.ends_with("is already used by While Held › View › Smart Guides"), "{taken}");
}

#[test]
fn no_setting_has_a_default_shortcut() {
    let (_, ctx) = app_with_f(&held_view("view.smartGuides"));
    let keymap = keymap(&ctx).expect("the window's keymap");
    let assigned: Vec<_> = rows().iter().filter(|row| !keymap.default_bindings(&row.command).is_empty()).map(|row| row.command.key()).collect();
    assert_eq!(assigned, Vec::<String>::new());
}
