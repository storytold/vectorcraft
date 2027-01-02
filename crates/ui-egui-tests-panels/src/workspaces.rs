use std::sync::Arc;

use craft::ui::dialog::dialog_id;
use serde_json::json;
use vectorcraft_engine::units::UnitOverrides;
use vectorcraft_ui_egui::{VectorcraftApp, state::UiState};

pub(crate) use vectorcraft_ui_egui::workspaces::*;

mod tests {
    use craft::behavior::dock::{Action, Permissions};
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    use super::*;
    use crate::i18n::LangExt;

    include!("../../ui-egui/src/tests/support/workspaces/tests.rs");

    #[test]
    fn workspace_import_returns_an_english_error_for_automation() {
        let mut editor = app();
        editor.services.read = Some(Box::new(|_| Ok(b"{}".to_vec())));
        let previous = crate::i18n::current();
        let swedish = crate::i18n::Lang::from_code("sv").expect("Swedish is bundled");
        crate::i18n::set_current(swedish);
        let result = run_command(&mut editor, "window.workspace.import", &json!({"path": "test.vcworkspace"}));
        crate::i18n::set_current(previous);
        let error = result.expect("workspace import command").expect_err("invalid workspace");
        assert_eq!(error, "Invalid VectorCraft workspace file");
        assert_ne!(crate::i18n::message(swedish, &error), error);
    }

    #[test]
    fn workspace_name_save_refuses_generated_ids_that_match_other_names() {
        let mut editor = app();
        save_as(&mut editor.ui, "Seed").unwrap();
        rename(&mut editor.ui, "Seed", "a-b").unwrap();
        switch(&mut editor, "Essentials").unwrap();
        let before = editor.ui.clone();
        assert!(save_as(&mut editor.ui, "A B").is_err());
        assert_eq!(editor.ui.workspaces, before.workspaces);
        assert_eq!(editor.ui.dock_workspace, before.dock_workspace);
        save_as(&mut editor.ui, "Fresh").unwrap();
        let id = id_of(&editor.ui, "Fresh");
        save_as(&mut editor.ui, "Fresh").unwrap();
        assert_eq!(id_of(&editor.ui, "Fresh"), id);
    }

    #[test]
    fn workspace_name_save_refuses_another_workspaces_id() {
        let mut editor = app();
        save_as(&mut editor.ui, "Studio").unwrap();
        let id = id_of(&editor.ui, "Studio");
        rename(&mut editor.ui, "Studio", "Renamed").unwrap();
        let before = editor.ui.workspaces.clone();
        assert!(save_as(&mut editor.ui, " STUDIO ").is_err());
        assert_eq!(editor.ui.workspaces, before);
        save_as(&mut editor.ui, "Renamed").unwrap();
        assert_eq!(id_of(&editor.ui, "Renamed"), id);
        save_as(&mut editor.ui, "Fresh").unwrap();
        assert_ne!(id_of(&editor.ui, "Fresh"), id);
    }

    #[test]
    fn workspace_name_rename_refuses_another_workspaces_id() {
        let mut editor = app();
        save_as(&mut editor.ui, "Studio").unwrap();
        rename(&mut editor.ui, "Studio", "Renamed").unwrap();
        save_as(&mut editor.ui, "Other").unwrap();
        let before = editor.ui.workspaces.clone();
        assert!(rename(&mut editor.ui, "Other", " STUDIO ").is_err());
        assert_eq!(editor.ui.workspaces, before);
        rename(&mut editor.ui, "Renamed", "Studio").unwrap();
        assert_eq!(find(&editor.ui, "Studio").unwrap().name, "Studio");
        rename(&mut editor.ui, "Other", "Fresh").unwrap();
        assert_eq!(find(&editor.ui, "Fresh").unwrap().name, "Fresh");
    }

    #[test]
    fn workspace_file_commands_refuse_null_paths_without_opening_a_picker() {
        let mut editor = app();
        for command in ["window.workspace.import", "window.workspace.export"] {
            let error = run_command(&mut editor, command, &json!({"path": null})).unwrap().unwrap_err();
            assert_eq!(error, "`path` must be a string");
        }
    }

    /// Switching from another workspace to Essentials Classic hides the rulers when Essentials Classic has no
    /// remembered state.
    /// The test switches from Layout, which shows them, so the change is visible. Rulers turned on
    /// in Essentials Classic stay on when it is left and switched back to. Reset hides them again
    /// and forgets how it was left.
    #[test]
    fn essentials_classic_hides_the_rulers_when_first_switched_to_and_reset() {
        let mut app = app();
        switch(&mut app, "Layout").unwrap();
        assert!(app.ui.view.rulers, "Layout shows the rulers");
        switch(&mut app, "Essentials Classic").unwrap();
        assert!(!app.ui.view.rulers, "a fresh Essentials Classic hides the rulers");
        app.ui.view.rulers = true;
        switch(&mut app, ESSENTIALS).unwrap();
        assert!(!app.ui.view.rulers, "Essentials hides the rulers");
        switch(&mut app, "Essentials Classic").unwrap();
        assert!(app.ui.view.rulers, "Essentials Classic comes back with the rulers it was left with");
        reset(&mut app);
        assert_eq!(current_name(&app.ui), "Essentials Classic");
        assert!(!app.ui.view.rulers, "Reset Essentials Classic hides the rulers again");
        assert!(!app.ui.workspaces.edited.contains_key(&id_of(&app.ui, "Essentials Classic")), "Reset forgets how it was left");
    }

    /// A built-in workspace shows the panel it is for, from its collapsed column too: the second
    /// panel it brings forward (Automation's Actions) as well as the only one (Painting's
    /// Brushes). A panel closed there stays closed when the workspace is left and switched back
    /// to, and Reset opens it again.
    #[test]
    fn builtin_workspaces_show_their_panel_after_switch_and_reset() {
        let showing = crate::panel_docking::showing;
        let mut app = app();
        for (name, panel) in [("Painting", "brushes"), ("Automation", "actions"), ("Essentials Classic", "color")] {
            switch(&mut app, name).unwrap();
            assert!(showing(&app.ui, panel), "{name} shows {panel}");
        }
        assert!(crate::panel_docking::layout_of(&app.ui).opens_in_flyout(&"color".to_string()), "Classic's Color opens from its icon");
        app.ui.open_panel = None;
        switch(&mut app, ESSENTIALS).unwrap();
        assert!(!showing(&app.ui, "color"), "Essentials opens no panel");
        switch(&mut app, "Essentials Classic").unwrap();
        assert!(!showing(&app.ui, "color"), "Classic comes back as it was left");
        reset(&mut app);
        assert!(showing(&app.ui, "color"), "Reset Essentials Classic shows Color again");
    }

    /// A saved workspace keeps the panel open from its icons, through the preferences' JSON too; a
    /// workspace saved without that field opens none, and one naming a panel its layout does not
    /// show from icons opens none either.
    #[test]
    fn saved_workspaces_restore_the_open_panel() {
        let mut app = app();
        switch(&mut app, "Essentials Classic").unwrap();
        save_as(&mut app.ui, "Colors").unwrap();
        switch(&mut app, ESSENTIALS).unwrap();
        assert_eq!(app.ui.open_panel, None);
        switch(&mut app, "Colors").unwrap();
        assert_eq!(app.ui.open_panel.as_deref(), Some("color"));
        let id = id_of(&app.ui, "Colors");
        let back: UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
        assert_eq!(back.workspaces.records[&id].open_panel.as_deref(), Some("color"));
        let mut old = serde_json::to_value(&back.workspaces.records[&id]).unwrap();
        assert!(old.as_object_mut().unwrap().remove("openPanel").is_some());
        let old: WorkspaceRecord = serde_json::from_value(old).unwrap();
        assert_eq!(old.open_panel, None);
        switch(&mut app, ESSENTIALS).unwrap();
        app.ui.workspaces.edited.get_mut(&id).unwrap().open_panel = Some("no-such-panel".into());
        switch(&mut app, "Colors").unwrap();
        assert_eq!(app.ui.open_panel, None, "switching opens no panel the layout's icons lack");
        app.ui.workspaces.records.get_mut(&id).unwrap().open_panel = Some("no-such-panel".into());
        reset(&mut app);
        assert_eq!(app.ui.open_panel, None, "Reset opens no panel the layout's icons lack");
    }

    #[test]
    fn save_apply_round_trip() {
        let mut app = app();
        app.ui.control_bar = true;
        for panel in ["layers", "stroke"] {
            Arc::make_mut(&mut app.ui.dock_workspace).apply(Action::activate(panel.to_string()), false, |_: &String| Permissions::ALL).unwrap();
        }
        let layout = crate::panel_docking::layout_of(&app.ui).clone();
        save_as(&mut app.ui, "Mine").unwrap();
        switch(&mut app, ESSENTIALS).unwrap();
        assert!(!app.ui.control_bar);
        switch(&mut app, "Mine").unwrap();
        assert!(app.ui.control_bar);
        assert_eq!(crate::panel_docking::layout_of(&app.ui), &layout);
        // Survives the UiState JSON round trip.
        let back: UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
        let back = back.sanitized();
        assert_eq!(back.workspaces, app.ui.workspaces);
        assert_eq!(current_name(&back), "Mine");
    }

    /// With 64 layouts remembered, the oldest goes and the one just left is kept.
    #[test]
    fn a_full_list_of_remembered_layouts_drops_the_oldest_not_the_newest() {
        let mut app = app();
        let names: Vec<String> = (0..70).map(|i| format!("W{i}")).collect();
        for name in &names {
            save_as(&mut app.ui, name).unwrap();
        }
        for name in &names {
            switch(&mut app, name).unwrap();
            app.ui.control_bar = true;
        }
        switch(&mut app, ESSENTIALS).unwrap();
        assert_eq!(app.ui.workspaces.edit_order.len(), 64);
        assert_eq!(app.ui.workspaces.set.edited.len(), 64);
        let oldest = id_of(&app.ui, "W0");
        assert!(!app.ui.workspaces.edited.contains_key(&oldest) && !app.ui.workspaces.set.edited.contains_key(&oldest), "the oldest went");
        switch(&mut app, "W69").unwrap();
        assert!(app.ui.control_bar, "the layout just left is kept");
    }

    #[test]
    fn all_requested_workspaces_exist() {
        let ui = UiState::default();
        for n in ["Essentials", "Essentials Classic", "Painting", "Typography", "Layout", "Tracing", "Web", "Automation", TOUCH] {
            assert_eq!(find(&ui, n).map(|w| w.name.as_str()), Some(n));
        }
    }

    fn units(app: &VectorcraftApp) -> UnitOverrides {
        app.ui.workspace_units
    }

    fn mm_type() -> UnitOverrides {
        UnitOverrides { type_size: Some(vectorcraft_doc::Unit::Millimeters), ..UnitOverrides::default() }
    }

    /// A user workspace saves its units: switching away follows Preferences again, switching back
    /// and Reset bring them back, New Workspace starts with a copy, and they are kept in the
    /// preferences' JSON. A workspace saved without them follows Preferences.
    #[test]
    fn a_saved_workspace_keeps_its_units_through_switch_reset_and_a_reload() {
        let mut app = app();
        save_as(&mut app.ui, "Metric").unwrap();
        set_units(&mut app, &json!({"type": "millimeters"})).unwrap();
        assert_eq!(app.session.type_unit(), vectorcraft_doc::Unit::Millimeters);
        switch(&mut app, ESSENTIALS).unwrap();
        assert!(units(&app).is_empty() && app.session.unit_overrides.is_empty(), "Essentials follows Preferences");
        assert_eq!(app.session.type_unit(), vectorcraft_doc::Unit::Points);
        switch(&mut app, "Metric").unwrap();
        assert_eq!(app.session.unit_overrides, mm_type());
        reset(&mut app);
        assert_eq!(units(&app), mm_type(), "Reset keeps the units a user workspace saved");
        save_as(&mut app.ui, "Metric copy").unwrap();
        assert_eq!(app.ui.workspaces.records[&id_of(&app.ui, "Metric copy")].units, mm_type(), "New Workspace starts with a copy");
        let id = id_of(&app.ui, "Metric");
        let json = serde_json::to_value(&app.ui).unwrap();
        assert_eq!(json["workspaces"]["records"][id.as_str()]["units"], json!({"type": "millimeters"}));
        let back: UiState = serde_json::from_value(json).unwrap();
        assert_eq!(back.workspaces.records[&id].units, mm_type());
        let mut old = serde_json::to_value(&back.workspaces.records[&id]).unwrap();
        assert!(old.as_object_mut().unwrap().remove("units").is_some());
        let old: WorkspaceRecord = serde_json::from_value(old).unwrap();
        assert!(old.units.is_empty(), "a workspace saved without units follows Preferences");
    }

    /// New Workspace copies the units and leaves them with the workspace it was made from.
    #[test]
    fn new_workspace_leaves_the_units_with_the_workspace_it_was_made_from() {
        let mut app = app();
        set_units(&mut app, &json!({"type": "millimeters"})).unwrap();
        save_as(&mut app.ui, "Copy").unwrap();
        switch(&mut app, ESSENTIALS).unwrap();
        assert_eq!(app.ui.workspace_units, mm_type());
        assert_eq!(app.session.unit_overrides, mm_type());
        switch(&mut app, "Copy").unwrap();
        assert_eq!(app.ui.workspace_units, mm_type());
        assert_eq!(app.session.unit_overrides, mm_type());
    }

    /// Units set in a built-in workspace are a change to it: kept across a switch away and back,
    /// dropped by Reset, which leaves the built-in's (none).
    #[test]
    fn reset_drops_units_set_in_a_built_in_workspace() {
        let mut app = app();
        switch(&mut app, "Typography").unwrap();
        set_units(&mut app, &json!({"type": "millimeters", "stroke": "Inches"})).unwrap();
        assert!(app.ui.workspaces.records.is_empty(), "a built-in saves nothing");
        switch(&mut app, ESSENTIALS).unwrap();
        switch(&mut app, "Typography").unwrap();
        assert_eq!(units(&app).stroke, Some(vectorcraft_doc::Unit::Inches), "as it was left");
        reset(&mut app);
        assert!(units(&app).is_empty() && app.session.unit_overrides.is_empty(), "{:?}", units(&app));
    }

    /// Null follows Preferences again, a key left out keeps its unit, and a bad request changes
    /// nothing, even when an earlier key in it was good.
    #[test]
    fn set_units_refuses_bad_requests_and_changes_nothing() {
        let mut app = app();
        set_units(&mut app, &json!({"type": "millimeters", "stroke": "picas"})).unwrap();
        let before = units(&app);
        for bad in [
            json!({"stroke": "inches", "general": "ha"}),
            json!({"stroke": "inches", "grid": true}),
            json!({"stroke": "inches", "asianType": "q"}),
            json!({"stroke": "inches", "type": "ha"}),
            json!({"stroke": "furlongs"}),
            json!({"stroke": 3}),
            json!([]),
        ] {
            assert!(set_units(&mut app, &bad).is_err(), "{bad}");
            assert_eq!((units(&app), app.session.unit_overrides), (before, before), "{bad}");
        }
        set_units(&mut app, &json!({"type": null})).unwrap();
        assert_eq!(units(&app).type_size, None);
        assert_eq!(units(&app).stroke, Some(vectorcraft_doc::Unit::Picas), "a key left out keeps its unit");
        let listed = app.run("window.workspace.list", json!({})).unwrap();
        assert_eq!(listed["units"], json!({"stroke": "picas"}));
    }

    /// Workspace Options shows the current units, and OK sets the ones picked; Follow Preferences
    /// clears one.
    #[test]
    fn workspace_options_shows_and_sets_the_current_workspaces_units() {
        use crate::tests::{panel_harness::Panel, picks::dialogs};
        use craft::ui::contract::Role;
        let mut app = app();
        set_units(&mut app, &json!({"stroke": "picas"})).unwrap();
        let mut panel = Panel::new(app, dialogs);
        panel.app().run("window.workspace.options", json!({})).unwrap();
        panel.frame();
        assert_eq!(panel.value_role("Stroke", Role::COMBO_BOX).as_deref(), Some("Picas"));
        assert_eq!(panel.value_role("Type", Role::COMBO_BOX).as_deref(), Some("Follow Preferences"));
        panel.click_role("Type", Role::COMBO_BOX);
        assert!(!panel.shows("Ha"));
        panel.click("Q");
        panel.click_role("Stroke", Role::COMBO_BOX);
        assert!(!panel.shows("Q") && !panel.shows("Ha"));
        panel.click("Follow Preferences");
        panel.click("OK");
        assert_eq!(units(&panel.app()), UnitOverrides { type_size: Some(vectorcraft_doc::Unit::Q), ..UnitOverrides::default() });
    }

    /// Workspace Options sets each kind of setting from its row, and shows them when it opens again. Distance takes
    /// input once the increment is a custom one.
    #[test]
    fn workspace_options_sets_the_increment_the_view_switches_and_the_shortcut_set() {
        use crate::tests::{panel_harness::Panel, picks::dialogs};
        use craft::ui::contract::Role;
        let mut panel = Panel::new(app(), dialogs);
        panel.app().run("prefs.set", json!({"key": "keyboardIncrement", "value": 3})).unwrap();
        panel.app().run("window.workspace.options", json!({})).unwrap();
        panel.frame();
        for (row, choice) in [
            ("General", "Millimeters"),
            ("Keyboard Increment", "Custom"),
            ("Shortcut Set", "Classic Defaults"),
            ("Smart Guides", "Off"),
            ("Show Grid", "On"),
        ] {
            assert_eq!(panel.value_role(row, Role::COMBO_BOX).as_deref(), Some("Follow Preferences"), "{row}");
            if row == "Keyboard Increment" {
                assert!(!panel.enabled("Distance"));
            }
            panel.click_role(row, Role::COMBO_BOX);
            panel.click_menu_item(choice);
        }
        assert!(panel.enabled("Distance"));
        // Enter in the field is OK too: it sets the rows and closes the dialog.
        panel.type_into("Distance", "2 mm");
        assert!(!panel.app().any_dialog_open(), "Enter closes Workspace Options");
        let two_mm = 2.0 * 72.0 / 25.4;
        {
            let app = panel.app();
            assert!((app.session.keyboard_increment() - two_mm).abs() < 1e-6, "{}", app.session.keyboard_increment());
            assert_eq!(app.session.prefs.keyboard_increment, 3.0);
            assert_eq!(app.session.general_unit(), vectorcraft_doc::Unit::Millimeters);
            assert!(app.ui.view.grid && !app.ui.view.smart_guides);
            let set = options::current(&app.ui);
            assert_eq!((set.shortcut_set.as_deref(), set.snap_to_grid), (Some("Classic Defaults"), None));
        }
        panel.app().run("window.workspace.options", json!({})).unwrap();
        panel.frame();
        for (row, value) in [("Smart Guides", "Off"), ("Show Grid", "On"), ("Shortcut Set", "Classic Defaults"), ("Keyboard Increment", "Custom")] {
            assert_eq!(panel.value_role(row, Role::COMBO_BOX).as_deref(), Some(value), "{row}");
        }
        for row in ["Keyboard Increment", "Smart Guides"] {
            panel.click_role(row, Role::COMBO_BOX);
            panel.click_menu_item("Follow Preferences");
        }
        panel.click("OK");
        let app = panel.app();
        assert_eq!((app.session.keyboard_increment(), app.ui.view.smart_guides, app.ui.view.grid), (3.0, true, true));
    }

    /// OK in Workspace Options sets nothing once another workspace has become current, and the
    /// dialog stays open; without a window the command is an error.
    #[test]
    fn workspace_options_does_not_set_another_workspaces_units() {
        use crate::tests::{panel_harness::Panel, picks::dialogs};
        use craft::ui::contract::Role;
        assert!(app().run("window.workspace.options", json!({})).is_err(), "no window");
        let mut panel = Panel::new(app(), dialogs);
        panel.app().run("window.workspace.options", json!({})).unwrap();
        panel.frame();
        panel.click_role("Type", Role::COMBO_BOX);
        panel.click("Millimeters");
        panel.app().run("window.workspace", json!({"name": "Painting"})).unwrap();
        panel.frame();
        panel.click("OK");
        assert!(units(&panel.app()).is_empty(), "{:?}", units(&panel.app()));
        assert!(panel.value_role("Type", Role::COMBO_BOX).is_some(), "the dialog stays open");
        panel.app().run("window.workspace", json!({"name": ESSENTIALS})).unwrap();
        assert!(units(&panel.app()).is_empty(), "Essentials was not changed either");
    }

    /// OK sets only changed rows, preserving units updated by automation while the dialog is open.
    #[test]
    fn workspace_options_sets_only_the_rows_changed() {
        use crate::tests::{panel_harness::Panel, picks::dialogs};
        use craft::ui::contract::Role;
        let mut panel = Panel::new(app(), dialogs);
        panel.app().run("window.workspace.options", json!({})).unwrap();
        panel.frame();
        panel.click_role("Type", Role::COMBO_BOX);
        panel.click("Millimeters");
        panel.app().run("window.workspace.setUnits", json!({"stroke": "inches"})).unwrap();
        panel.frame();
        panel.click("OK");
        assert_eq!(
            units(&panel.app()),
            UnitOverrides { stroke: Some(vectorcraft_doc::Unit::Inches), type_size: Some(vectorcraft_doc::Unit::Millimeters), general: None }
        );
    }

    #[test]
    fn workspace_options_refuses_a_shortcut_set_deleted_while_open() {
        use crate::tests::{panel_harness::Panel, picks::dialogs};
        use craft::ui::contract::Role;
        use vectorcraft_ui_egui::shortcut_editor::BUILTINS;

        let mut app = app();
        app.ui.shortcut_sets.save_as("Temporary Keys", Default::default(), &BUILTINS).unwrap();
        let mut panel = Panel::new(app, dialogs);
        panel.app().run("window.workspace.options", json!({})).unwrap();
        panel.frame();
        panel.click_role("General", Role::COMBO_BOX);
        panel.click_menu_item("Millimeters");
        panel.click_role("Shortcut Set", Role::COMBO_BOX);
        panel.click_menu_item("Temporary Keys");
        panel.app().ui.shortcut_sets.delete("Temporary Keys", &BUILTINS).unwrap();
        panel.click("OK");
        panel.frame();

        assert!(panel.shows("no shortcut set `Temporary Keys` (one of VectorCraft Defaults, Classic Defaults)"));
        assert_eq!(panel.value_role("Shortcut Set", Role::COMBO_BOX).as_deref(), Some("Temporary Keys"));
        assert_eq!(options::listed(&panel.app().ui), json!({}));
    }

    /// Switching away and back before the next frame cannot revive an old opening, including
    /// when New Workspace made the other workspace current. Canceling and reopening starts fresh.
    #[test]
    fn workspace_options_stays_invalid_after_returning_to_its_workspace() {
        use crate::tests::{panel_harness::Panel, picks::dialogs};
        use craft::ui::contract::Role;
        for (command, name) in [("window.workspace", "Painting"), ("window.workspace.new", "Copy")] {
            let mut app = app();
            save_as(&mut app.ui, "Custom").unwrap();
            let mut panel = Panel::new(app, dialogs);
            panel.app().run("window.workspace.options", json!({})).unwrap();
            panel.frame();
            panel.click_role("Type", Role::COMBO_BOX);
            panel.click("Millimeters");
            panel.app().run(command, json!({"name": name})).unwrap();
            panel.app().run(command, json!({"name": "Custom"})).unwrap();
            panel.click("OK");
            assert!(units(&panel.app()).is_empty(), "{command} must invalidate the old opening");
            assert!(panel.value_role("Type", Role::COMBO_BOX).is_some(), "the refused dialog stays open");
            panel.click("Cancel");
            panel.app().run("window.workspace.options", json!({})).unwrap();
            panel.frame();
            panel.click_role("Type", Role::COMBO_BOX);
            panel.click("Millimeters");
            panel.click("OK");
            assert_eq!(units(&panel.app()), mm_type(), "a fresh opening can be confirmed");
        }
    }

    /// Failed transitions and selecting or saving the current workspace leave the opening valid.
    #[test]
    fn workspace_options_accepts_without_a_successful_transition() {
        use crate::tests::{panel_harness::Panel, picks::dialogs};
        use craft::ui::contract::Role;
        let mut app = app();
        save_as(&mut app.ui, "Custom").unwrap();
        let mut panel = Panel::new(app, dialogs);
        panel.app().run("window.workspace.options", json!({})).unwrap();
        panel.frame();
        panel.click_role("Type", Role::COMBO_BOX);
        panel.click("Millimeters");
        assert!(panel.app().run("window.workspace", json!({"name": "Missing"})).is_err());
        assert!(panel.app().run("window.workspace.new", json!({"name": ""})).is_err());
        panel.app().run("window.workspace", json!({"name": "Custom"})).unwrap();
        panel.app().run("window.workspace.new", json!({"name": "Custom"})).unwrap();
        panel.click("OK");
        assert_eq!(units(&panel.app()), mm_type());
        let closed = panel.app().dialogs().unwrap().with(|host| host.open_serial(dialog_id(crate::dialogs::workspace_options::KIND)).is_none());
        assert!(closed, "the accepted dialog closes");
    }

    /// Reloading preferences cannot revive a dialog invalidated by a workspace round trip.
    #[test]
    fn workspace_options_stays_invalid_after_interface_state_is_reloaded() {
        use crate::tests::{panel_harness::Panel, picks::dialogs};
        use craft::ui::contract::Role;
        let mut panel = Panel::new(app(), dialogs);
        panel.app().run("window.workspace.options", json!({})).unwrap();
        panel.frame();
        panel.click_role("Type", Role::COMBO_BOX);
        panel.click("Millimeters");
        panel.app().run("window.workspace", json!({"name": "Painting"})).unwrap();
        panel.app().run("window.workspace", json!({"name": ESSENTIALS})).unwrap();
        let saved = serde_json::to_value(&panel.app().ui).unwrap();
        *panel.app().ui = serde_json::from_value::<UiState>(saved).unwrap().sanitized();
        panel.click("OK");
        assert!(units(&panel.app()).is_empty(), "reloading must not validate the old opening");
        assert!(panel.value_role("Type", Role::COMBO_BOX).is_some(), "the refused dialog stays open");
    }
}
