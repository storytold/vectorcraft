use craft::automation::{
    actions::{Action, ActionList, ActionStep},
    ui::actions::ActionSelection,
};
use serde_json::{Value, json};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::panels::actions::*;

mod actions_automatic_align;
pub(crate) mod model;

mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use craft::automation::actions::ActionList;
    use craft::ui::testing::Fixture;
    use egui::{Key, Modifiers, Pos2};
    use serde_json::json;
    use vectorcraft_engine::Session;

    use super::{BUTTON_MODE, START_RECORDING, STOP_RECORDING, show, tests_support};
    use crate::{UiState, VectorcraftApp};

    include!("../../../ui-egui/src/tests/support/panels/actions/tests.rs");

    const ORIGINAL: [[bool; 3]; 3] = [[true, false, true], [false, true, true], [true, false, false]];

    fn includes(app: &RefCell<VectorcraftApp>) -> [[bool; 3]; 3] {
        let app = app.borrow();
        std::array::from_fn(|action| {
            let action = app.ui.actions.action(action).unwrap();
            std::array::from_fn(|step| action.step_enabled(step))
        })
    }

    fn include_panel() -> (Fixture, Rc<RefCell<VectorcraftApp>>) {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.ui.actions = ActionList::new();
        let action = |name| tests_support::action(name, &[("First step", json!({})), ("Second step", json!({})), ("Third step", json!({}))]);
        tests_support::push_set(&mut app, "Working set", vec![action("Primary"), action("Sibling")]);
        tests_support::push_set(&mut app, "Separate set", vec![action("Separate action")]);
        for (action, steps) in ORIGINAL.into_iter().enumerate() {
            for (step, on) in steps.into_iter().enumerate() {
                app.ui.actions.set_step(action, step, on).unwrap();
            }
        }
        app.ui.actions_panel.expanded.insert("Primary".into());
        panel_of(app)
    }

    fn include_center(fixture: &Fixture, row: &str) -> Pos2 {
        fixture.by_label(&format!("Include in playback: {row}")).unwrap_or_else(|| panic!("missing include cell for {row}")).center()
    }

    #[test]
    fn alt_step_drag_escape_restores_the_exact_mix_and_release_keeps_the_preview() {
        let (mut fixture, app) = include_panel();
        let from = include_center(&fixture, "First step");
        let to = include_center(&fixture, "Third step");
        let preview = [[true, false, false], ORIGINAL[1], ORIGINAL[2]];

        fixture.hold(Modifiers::ALT).drag_hold_at(from, to - from);
        assert_eq!(includes(&app), preview, "Alt leaves the pressed step included and excludes its siblings during the drag");
        fixture.key(Key::Escape, Modifiers::ALT).idle(2);
        assert_eq!(includes(&app), ORIGINAL, "Escape restores the original mix before pointer release");
        fixture.release_at(to);

        fixture.hold(Modifiers::ALT).drag_hold_at(from, to - from).release_at(to);
        fixture.key(Key::Escape, Modifiers::ALT).idle(2);
        assert_eq!(includes(&app), preview, "releasing the pointer commits the Alt edit");
    }

    #[test]
    fn ordinary_include_sweep_escape_restores_each_crossed_step() {
        let (mut fixture, app) = include_panel();
        let from = include_center(&fixture, "First step");
        let to = include_center(&fixture, "Third step");
        fixture.drag_hold_at(from, to - from);
        assert_eq!(includes(&app), [[false; 3], ORIGINAL[1], ORIGINAL[2]]);
        fixture.key(Key::Escape, Modifiers::NONE).idle(2);
        assert_eq!(includes(&app), ORIGINAL);
        fixture.release_at(to);
    }

    #[test]
    fn include_sweep_escape_restores_the_mixed_steps_of_each_crossed_action() {
        let (mut fixture, app) = include_panel();
        let from = include_center(&fixture, "Primary");
        let to = include_center(&fixture, "Sibling");
        fixture.drag_hold_at(from, to - from);
        let swept = includes(&app);
        assert!(swept[0].iter().all(|on| *on == swept[0][0]), "the press gives every step of Primary one state: {swept:?}");
        assert_ne!(swept[0], ORIGINAL[0]);
        fixture.key(Key::Escape, Modifiers::NONE).idle(2);
        assert_eq!(includes(&app), ORIGINAL);
        fixture.release_at(to);
    }

    fn dialog_center(fixture: &Fixture, row: &str) -> Option<Pos2> {
        fixture.by_label(&format!("Show dialog during playback: {row}")).map(|node| node.center())
    }

    fn dialogs(app: &RefCell<VectorcraftApp>) -> Vec<usize> {
        app.borrow().ui.actions.action(0).unwrap().dialogs.iter().copied().collect()
    }

    #[test]
    fn dialog_cells_turn_on_the_steps_that_have_a_dialog() {
        let (mut fixture, app) = dialog_panel();
        let copy = vectorcraft_engine::find_command("edit.copy").unwrap().label;
        assert!(dialog_center(&fixture, copy).is_none(), "a step with no values to change has no dialog cell");
        for row in ["Mixed", "Moves"] {
            let cell = dialog_center(&fixture, row).unwrap_or_else(|| panic!("missing dialog cell for {row}"));
            fixture.click_at(cell).idle(1);
            assert_eq!(dialogs(&app), [0, 1], "a click on the mixed cell of {row} turns every dialog on");
            fixture.click_at(cell).idle(1);
            assert_eq!(dialogs(&app), [0usize; 0], "a second click turns them off");
            app.borrow_mut().ui.actions.set_dialog(0, 1, true).unwrap();
            fixture.settle();
        }
    }

    #[test]
    fn dialog_press_escape_restores_the_mixed_steps_of_the_row() {
        let (mut fixture, app) = dialog_panel();
        for row in ["Mixed", "Moves"] {
            let cell = dialog_center(&fixture, row).unwrap_or_else(|| panic!("missing dialog cell for {row}"));
            fixture.drag_hold_at(cell, egui::Vec2::ZERO);
            assert_eq!(dialogs(&app), [0, 1]);
            fixture.key(Key::Escape, Modifiers::NONE).idle(2);
            assert_eq!(dialogs(&app), [1], "Escape restores the steps of {row}");
            fixture.release_at(cell);
        }
    }

    #[test]
    fn dialog_press_escape_leaves_a_later_edit_of_the_steps() {
        let (mut fixture, app) = dialog_panel();
        let cell = dialog_center(&fixture, "Mixed").expect("the action's dialog cell");
        fixture.drag_hold_at(cell, egui::Vec2::ZERO);
        app.borrow_mut().ui.actions.set_dialog(0, 1, false).unwrap();
        fixture.key(Key::Escape, Modifiers::NONE).idle(2);
        assert_eq!(dialogs(&app), [0], "the marks from before the press do not replace the later ones");
        fixture.release_at(cell);
    }

    #[test]
    fn alt_include_escape_restores_the_action_or_set_that_was_pressed() {
        let (mut fixture, app) = include_panel();
        for (row, expected) in [("Primary", [[true; 3], ORIGINAL[1], ORIGINAL[2]]), ("Working set", [[true; 3], [true; 3], ORIGINAL[2]])] {
            let from = include_center(&fixture, row);
            let to = include_center(&fixture, "Sibling");
            fixture.hold(Modifiers::ALT).drag_hold_at(from, to - from);
            assert_eq!(includes(&app), expected, "only steps in the pressed {row} are included");
            fixture.key(Key::Escape, Modifiers::ALT).idle(2);
            assert_eq!(includes(&app), ORIGINAL, "Escape restores the mixed steps in {row}");
            fixture.release_at(to);
        }
    }

    #[test]
    fn alt_include_escape_does_not_apply_old_step_indexes_after_a_reorder() {
        let (mut fixture, app) = include_panel();
        let from = include_center(&fixture, "First step");
        let to = include_center(&fixture, "Third step");
        fixture.hold(Modifiers::ALT).drag_hold_at(from, to - from);
        assert_eq!(includes(&app)[0], [true, false, false]);
        app.borrow_mut().ui.actions.move_step(0, 0, 0, 2).unwrap();
        let moved = includes(&app);
        assert_ne!(moved[0], [true, false, false], "the included step moved during the gesture");
        fixture.key(Key::Escape, Modifiers::ALT).idle(2);
        assert_eq!(includes(&app), moved, "Escape leaves the reordered steps and their flags intact");
        assert_eq!(app.borrow().ui.actions.action(0).unwrap().steps[2].command, "First step");
        fixture.release_at(to);
    }

    #[test]
    fn button_mode_switches_the_view_and_is_kept_with_the_preferences() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        assert!(!app.ui.actions_panel.settings.button_mode);
        assert_eq!(app.run(BUTTON_MODE, json!({})).unwrap(), json!({"enabled": true}));
        assert!(app.ui.actions_panel.settings.button_mode);
        // The saved key stays a bool, as earlier versions wrote it.
        let saved = serde_json::to_value(&app.ui).unwrap();
        assert_eq!(saved["action_button_mode"], json!(true));
        let read: UiState = serde_json::from_value(saved.clone()).unwrap();
        assert!(read.actions_panel.settings.button_mode);
        // Preferences saved before the key existed read as off.
        let mut older = saved;
        older.as_object_mut().unwrap().remove("action_button_mode");
        assert!(!serde_json::from_value::<UiState>(older).unwrap().actions_panel.settings.button_mode);
        // Turning it on is refused while an action records, and the view stays.
        app.run(BUTTON_MODE, json!({"enabled": false})).unwrap();
        app.run(START_RECORDING, json!({})).unwrap();
        assert!(app.run(BUTTON_MODE, json!({"enabled": true})).is_err());
        assert!(!app.ui.actions_panel.settings.button_mode);
        app.run(STOP_RECORDING, json!({})).unwrap();
    }
}

mod tests_dialogs;
mod tests_edits;
mod tests_files;
mod tests_keys;
mod tests_playback;
mod tests_recorded;
mod tests_recording;
mod tests_stops;
pub(crate) mod tests_support;
