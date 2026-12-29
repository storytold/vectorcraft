use super::tests_support::*;
use super::*;
use craft::automation::actions::ActionList;
use craft::ui::dialog::DialogHost;
use vectorcraft_engine::Session;

include!("../../tests/support/panels/actions/tests_playback.rs");

#[test]
fn automatic_align_reaches_the_align_steps_of_a_recorded_batch_run() {
    let key = json!({"command": "object.align", "params": {"horizontal": "center", "to": "key", "artboard": 1}});
    let moved = json!({"command": "object.move", "params": {"dx": 5, "dy": 0}});
    let batch = json!({"commands": [key, moved], "label": "Center", "source": "datasets", "destination": "none"});
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.ui.actions.replace(ActionList::new());
    let mut aligned = action("Batch Center Auto", &[("action.batch", batch.clone())]);
    model::set_automatic_align_to(&mut aligned, true);
    push_set(&mut app, "Test", vec![action("Batch Center", &[("action.batch", batch.clone())]), aligned]);
    let actions = set_actions(&app, 0);
    assert_eq!(playback::included_commands(&actions[0]), [json!({"command": "action.batch", "params": batch})], "without the option");
    let auto = json!({"command": "object.align", "params": {"horizontal": "center", "to": "auto"}});
    let played = json!({"commands": [auto, moved], "label": "Center", "source": "datasets", "destination": "none"});
    assert_eq!(playback::included_commands(&actions[1]), [json!({"command": "action.batch", "params": played})]);
    assert_eq!(actions[1].steps[0].params, batch, "the stored Batch run keeps its recorded Align target");
}

/// Every Window menu item that can be a step plays as choosing the item runs it: the playback leaves
/// the bars, the workspace and the panel layout as the item leaves them in another app that starts
/// alike, and adds no undo step.
#[test]
fn every_inserted_window_item_plays_what_its_item_runs() {
    fn state(app: &VectorcraftApp) -> String {
        let u = &app.ui;
        let bars = (u.control_bar, u.help_bar, u.task_bar, u.quick_pen_bar, u.toolbar_advanced, u.toolbar_compact, crate::toolbar::shown(u));
        let toolbars: Vec<_> = u.custom_toolbars.iter().map(|b| b.name.as_str()).collect();
        let libraries: Vec<_> = u.library_panels.iter().map(|l| l.id.as_str()).collect();
        let workspace = crate::workspaces::current_name(u);
        format!("{bars:?} {toolbars:?} {libraries:?} {workspace} {:?} {:?}", u.open_panel, crate::panel_docking::layout_of(u))
    }
    let window = crate::testing::window_context();
    let start = || {
        let (mut app, _) = three_moves_in(new_app_in(&window));
        crate::custom_toolbars::create(&mut app, "Mine").unwrap();
        crate::workspaces::save_as(&mut app.ui, "My Layout").unwrap();
        edit_set(&mut app, 0, |actions| actions[0].steps.clear());
        app
    };
    let app = start();
    // One library of each kind: the others run the same command.
    let mut kinds = std::collections::BTreeSet::new();
    let items: Vec<_> = crate::menus::insertable_items(true, &crate::menus::Listed::of(&app))
        .into_iter()
        .filter(|item| crate::menus::plays_from_window_menu(&item.command))
        .filter(|item| !item.command.ends_with("Library") || kinds.insert(item.command.clone()))
        .collect();
    assert_eq!(kinds.len(), 4, "a brush, graphic style, swatch and symbol library: {kinds:?}");
    let before = state(&app);
    drop(app);
    for item in items {
        let params = json!({"set": 0, "action": 0, "command": item.command, "params": item.params});
        let mut played = start();
        assert_eq!(state(&played), before, "each app starts alike");
        played.run(INSERT_MENU_ITEM, params).unwrap();
        assert_eq!(state(&played), before, "{item:?}: inserting runs nothing");
        let undo = undo_steps(&played);
        play(&mut played, 0, 0).unwrap_or_else(|e| panic!("{item:?}: {e}"));
        assert_eq!(undo_steps(&played), undo, "{item:?}");
        let mut clicked = start();
        crate::menus::invoke(&mut clicked, &item.command, item.params.clone());
        assert_eq!(state(&played), state(&clicked), "{item:?}");
    }
}

/// With the panels hidden by Tab, a Window panel step shows them in the next UI pass, and the Window
/// step after it plays on what that pass shows: the second of two Layers steps hides Layers. A UI
/// pass of a covered window, as one runs while a floating panel shows, plays the second step too.
#[test]
fn a_window_step_after_one_that_shows_hidden_panels_waits_for_them() {
    for covered in [false, true] {
        let (mut app, _) = app_with_three_moves();
        let layers = ("window.panel", json!({"panel": "layers", "toggle": true}));
        push_set(&mut app, "Windows", vec![action("Twice", &[layers.clone(), layers])]);
        app.run("window.dock", json!({})).unwrap();
        host_frame(&mut app, covered);
        assert!(!crate::panel_docking::panels_shown(&app), "Tab hides the panels, covered: {covered}");
        let played = play(&mut app, 1, 0).unwrap();
        assert_eq!(played["pending"], json!(1), "the second step waits for the panels, covered: {covered}");
        host_frame(&mut app, covered);
        assert!(crate::panel_docking::visible(&app, "layers"), "the first step shows Layers, covered: {covered}");
        host_frame(&mut app, covered);
        host_frame(&mut app, covered);
        assert!(app.ui.action_playing.is_none(), "the second step played, covered: {covered}");
        assert!(crate::panel_docking::panels_shown(&app), "covered: {covered}");
        assert!(!crate::panel_docking::visible(&app, "layers"), "and hides Layers, covered: {covered}");
    }
}
