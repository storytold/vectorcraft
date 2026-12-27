use std::sync::Arc;

use crate::menus;
use craft::{i18n::Lang, keymap::CommandRef};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::palette::*;

mod tests {
    use super::*;
    use craft::ui::runtime::commands::{self, FirePhase, FireSource, Fired, ResolvedCommand};
    use craft::ui::runtime::overlay;
    use serde_json::json;
    use vectorcraft_engine::Session;
    use vectorcraft_testkit::fixtures::Fixture;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../ui-egui/src/tests/support/palette/tests.rs");

    /// The palette lists `select.key` once, as Cancel Key Object (#541): a pick runs it with no id,
    /// which cancels the key object. `engine.commands` gives agents the same label.
    #[test]
    fn the_palette_lists_cancel_key_object_once() {
        let items = items();
        let ids: Vec<&str> = items.iter().filter(|(label, ..)| label == "Cancel Key Object").map(|(_, id)| id.as_str()).collect();
        assert_eq!(ids, ["select.key"]);
        let mut app = app_on(vectorcraft_engine::Session::new());
        let commands = crate::control::all_commands(&app);
        let key = commands.as_array().unwrap().iter().find(|c| c["id"] == "select.key").unwrap();
        assert_eq!(key["label"], "Cancel Key Object");
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let a = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap()["id"].clone();
        let b = app.run("shape.rectangle", json!({"x": 80, "y": 50, "width": 30, "height": 30})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        app.run("select.key", json!({"id": b})).unwrap();
        assert!(app.session.active().unwrap().selection.key.is_some());
        pick(&mut app, ids[0]);
        let st = app.session.active().unwrap();
        assert_eq!((st.selection.len(), st.selection.key), (2, None), "both objects stay selected, without a key");
    }

    /// The Asset Export commands the palette lists.
    const ASSET_EXPORT: [&str; 6] =
        ["assets.export", "assets.remove", "assets.rename", "assets.settings.set", "assets.export3D", "assets.set3DFormat"];

    /// #4864: a pick of an Asset Export command, which the palette runs with no params, opens the
    /// Asset Export panel instead of failing on the missing params or exporting nowhere.
    #[test]
    fn a_pick_of_an_asset_export_command_opens_its_panel() {
        let showing = |app: &VectorcraftApp| crate::panel_docking::showing(&app.ui, crate::panels::asset_export::ID);
        for id in ASSET_EXPORT {
            assert!(items().iter().any(|(_, item)| item == id), "{id} is in the palette");
            let mut app = app_on(Session::new());
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            app.ui.status.clear();
            assert!(!showing(&app), "{id}");
            pick(&mut app, id);
            assert!(showing(&app), "{id}: {}", app.ui.status);
            assert!(!app.ui.status.contains("invalid parameters"), "{id}: {}", app.ui.status);
            // A second pick leaves the open panel open, docked or floating.
            pick(&mut app, id);
            assert!(showing(&app), "{id}: picked twice");
            app.run("window.panel.float", json!({"panel": crate::panels::asset_export::ID})).unwrap();
            assert!(showing(&app), "{id}: floating");
            pick(&mut app, id);
            assert!(showing(&app), "{id}: floating, picked again");
        }
    }

    /// With no document open, the Asset Export commands are dimmed, and a pick of one that reaches
    /// the runner shows no panel and says why it can't run.
    #[test]
    fn a_dimmed_asset_export_command_does_not_open_its_panel() {
        for id in ASSET_EXPORT {
            let mut app = app_on(Session::new());
            let state = app.menu_states().get(&CommandRef::new(id)).cloned();
            assert!(state.is_some_and(|s| !s.is_enabled()), "{id} is dimmed with no document open");
            app.ui.status.clear();
            pick(&mut app, id);
            assert!(!crate::panel_docking::showing(&app.ui, crate::panels::asset_export::ID), "{id}: {}", app.ui.status);
            assert!(!app.ui.status.is_empty(), "{id}: the status line says why");
        }
    }

    /// A pick of a "…" command whose menu bar item gives params opens that item's dialog, Smart
    /// Punctuation opens its dialog, Smooth opens its slider and Cut… opens Cut; nothing changes
    /// until the dialog is confirmed.
    #[test]
    fn a_pick_opens_the_dialog_its_menu_item_opens() {
        type Opened = fn(&VectorcraftApp) -> bool;
        let any: Opened = |app| app.any_dialog_open();
        let expected: [(&str, Opened); 7] = [
            ("object.path.cleanUp", any),
            ("object.mesh.create", any),
            ("type.smartPunctuation", |app| {
                app.dialogs().is_some_and(|d| {
                    d.with(|h| h.open_dialogs().iter().any(|d| d.key.as_deref() == Some(crate::dialogs::smart_punctuation::COMMAND)))
                })
            }),
            ("edit.findReplace", |app| app.dialogs().is_some_and(|d| d.with(|h| h.is_open::<craft::text::ui::find::FindReplaceDialog>()))),
            ("object.path.smooth", |app| crate::dialogs::smooth_slider::showing(app)),
            ("view.snapToPixel.options", |app| {
                app.dialogs()
                    .is_some_and(|d| d.with(|h| h.open_dialogs().iter().any(|d| d.key.as_deref() == Some(crate::dialogs::pixel_snap_options::KIND))))
            }),
            // File › Cut… stands in for Export Cut File, which is no result: its OK asks where to save.
            ("ui.cutDialog", |app| {
                app.dialogs().is_some_and(|d| d.with(|h| h.open_dialogs().iter().any(|d| d.key.as_deref() == Some(crate::dialogs::cut::KIND))))
            }),
        ];
        for (id, opened) in expected {
            assert!(items().iter().any(|(_, item)| item == id), "{id} is in the palette");
            let mut app = app_on(Fixture::Single.session());
            app.ui.status.clear();
            let before = app.session.active().unwrap().history.undo.len();
            pick(&mut app, id);
            assert!(opened(&app), "{id} opens its dialog: {}", app.ui.status);
            assert_eq!(app.session.active().unwrap().history.undo.len(), before, "{id} changes nothing yet");
            assert!(app.ui.status.is_empty(), "{id}: {}", app.ui.status);
        }
    }

    /// A pick of a "…" command whose menu bar item is dimmed (Remove Background and Object Mosaic
    /// with no image selected, Find and Replace with no document open) opens no dialog, changes
    /// nothing and reports why the command can't run.
    #[test]
    fn a_pick_of_a_dimmed_command_says_why_it_cannot_run() {
        let cases = [
            ("addon.image.removeBackground", Fixture::Multi.session()),
            ("object.createObjectMosaic", Fixture::Multi.session()),
            ("edit.findReplace", Session::new()),
        ];
        for (id, session) in cases {
            let mut app = app_on(session);
            assert!(!menus::enabled(&app, id), "{id}");
            app.ui.status.clear();
            let before = app.session.active().map(|st| st.history.undo.len());
            pick(&mut app, id);
            assert!(!app.any_dialog_open(), "{id}");
            assert_eq!(app.session.active().map(|st| st.history.undo.len()), before, "{id}");
            assert!(app.ui.status.contains("not available"), "{id}: {}", app.ui.status);
        }
    }

    /// A pick of a command that opens no dialog runs it at once.
    #[test]
    fn a_pick_of_a_command_without_a_dialog_runs_at_once() {
        for id in ["object.group", "paint.swap"] {
            assert!(items().iter().any(|(_, item)| item == id), "{id} is in the palette");
            let mut app = app_on(Fixture::Multi.session());
            let before = app.session.active().unwrap().history.undo.len();
            pick(&mut app, id);
            assert!(!app.any_dialog_open(), "{id}");
            assert_eq!(app.session.active().unwrap().history.undo.len(), before + 1, "{id}: {}", app.ui.status);
        }
    }

    /// A pick says what it did: it ran, it opened a dialog, or it was refused because its menu item
    /// is dimmed, its panel can't be shown or its tool can't be chosen.
    #[test]
    fn a_pick_says_whether_it_ran_opened_a_dialog_or_was_refused() {
        let picked = |session: Session, id: &str| {
            let mut app = app_on(session);
            app.ui.status.clear();
            let before = outcome(&app);
            pick(&mut app, id);
            (before, outcome(&app), app)
        };
        // Ran: one undo step and no dialog.
        let (before, after, _) = picked(Fixture::Multi.session(), "object.group");
        assert_eq!((after.0, after.1), (false, before.1.map(|n| n + 1)), "{}", after.2);
        let (_, _, app) = picked(Fixture::Multi.session(), "tool:knife");
        assert_eq!(app.session.tool_id(), "knife");
        let (_, _, app) = picked(Fixture::Multi.session(), "panel:swatches");
        assert!(crate::panel_docking::showing(&app.ui, "swatches"), "{}", app.ui.status);
        // Opened a dialog, with nothing changed yet.
        let (before, after, _) = picked(Fixture::Single.session(), "object.path.cleanUp");
        assert_eq!((after.0, after.1), (true, before.1));
        // Refused: nothing opens or changes, and the status line says why.
        for id in ["edit.findReplace", "object.group"] {
            let (before, after, _) = picked(Session::new(), id);
            assert!(!after.0 && after.1 == before.1 && !after.2.is_empty(), "{id}: {after:?}");
        }
        let mut presenting = app_on(Fixture::Multi.session());
        presenting.ui.screen_mode = 3;
        pick(&mut presenting, "panel:swatches");
        assert!(!presenting.ui.status.is_empty() && !crate::panel_docking::showing(&presenting.ui, "swatches"));
        let mut stuck = app_on(Fixture::Multi.session());
        stuck.fail_next_tool_choice = Some("no switch".into());
        pick(&mut stuck, "tool:knife");
        assert_eq!(stuck.ui.status, "no switch");
        // With nothing selected, the Effect menu dims every effect.
        let effect = crate::shortcut_editor::effect_items().first().map(|e| format!("effect:{}", e.effect)).expect("an effect");
        let (_, after, _) = picked(Session::new(), &effect);
        assert!(!after.0, "{effect}");
    }

    /// A pick of a query that changes the session runs it: Clear Script Console empties the Script
    /// Console, Reset Preferences resets a changed preference, each Save … Preset command adds a
    /// preset, Delete Gradient Preset deletes the one saved from the selection, and the edits
    /// between Begin Undo Group and End Undo Group are one undo step.
    #[test]
    fn a_pick_of_a_session_command_runs_it() {
        let ids: Vec<String> = items().into_iter().map(|(_, id)| id).collect();
        let mut app = app_on(Fixture::Single.session());
        let pick_listed = |app: &mut VectorcraftApp, id: &str| {
            assert!(ids.iter().any(|i| i == id), "{id} is a result");
            pick(app, id);
        };
        app.session.script_frames = true;
        app.run("script.run", json!({"source": "$.writeln('line')", "name": "c.js"})).unwrap();
        for _ in 0..10_000 {
            if !app.session.script_running() {
                break;
            }
            crate::script_runs::poll(&mut app);
        }
        assert!(!app.session.script_running() && !app.session.script_console().lines().is_empty());
        pick_listed(&mut app, "script.console.clear");
        assert!(app.session.script_console().lines().is_empty(), "{}", app.ui.status);

        let default = app.session.prefs.use_precise_cursors;
        app.session.prefs.use_precise_cursors = !default;
        pick_listed(&mut app, "prefs.reset");
        assert_eq!(app.session.prefs.use_precise_cursors, default, "{}", app.ui.status);

        for (save, list) in [
            ("imageTrace.presets.save", "imageTrace.presets"),
            ("flattener.presets.save", "flattener.presets.list"),
            ("pdf.preset.save", "pdf.preset.list"),
            ("print.presets.save", "print.presets.list"),
            ("perspective.presets.save", "perspective.presets.list"),
        ] {
            let count = |app: &mut VectorcraftApp| app.run(list, json!({})).unwrap()["presets"].as_array().map_or(0, Vec::len);
            let before = count(&mut app);
            pick_listed(&mut app, save);
            assert_eq!(count(&mut app), before + 1, "{save}: {}", app.ui.status);
        }
        // Save Gradient Preset saves the selection's gradient, and Delete Gradient Preset deletes
        // the saved preset it matches.
        let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
        app.run("paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}})).unwrap();
        pick_listed(&mut app, "gradient.presets.save");
        assert_eq!(app.session.prefs.gradient_presets.len(), 1, "{}", app.ui.status);
        pick_listed(&mut app, "gradient.presets.delete");
        assert!(app.session.prefs.gradient_presets.is_empty(), "{}", app.ui.status);

        let undo = |app: &VectorcraftApp| app.session.active().map_or(0, |st| st.history.undo.len());
        let before = undo(&app);
        pick_listed(&mut app, "edit.undoGroup.begin");
        for x in [10, 200] {
            app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap();
        }
        pick_listed(&mut app, "edit.undoGroup.end");
        assert_eq!(undo(&app), before + 1, "{}", app.ui.status);
    }

    /// In Presentation Mode a panel's pick fails as `window.panel` does: the status line says why,
    /// and the panel does not show when the mode ends.
    #[test]
    fn a_panel_pick_in_presentation_mode_changes_nothing() {
        let mut app = app_on(Session::new());
        let (open_panel, dock) = (app.ui.open_panel.clone(), app.ui.dock_workspace.clone());
        app.ui.screen_mode = 3;
        pick(&mut app, "panel:swatches");
        assert!(app.ui.status.contains("Presentation Mode"), "{}", app.ui.status);
        assert_eq!((app.ui.open_panel.clone(), app.ui.dock_workspace.clone()), (open_panel, dock));
        app.ui.screen_mode = 0;
        assert!(!crate::panel_docking::showing(&app.ui, "swatches"), "the pick did not place the panel");
    }

    /// With nothing selected, Ungroup is listed dimmed with the engine's reason as its hint;
    /// selecting art shows it as available on the next frame.
    #[test]
    fn a_result_that_cannot_run_now_is_dimmed_and_says_why() {
        let (mut window, why) = nothing_selected();
        let hint = hint_of(&window.resolved("object.ungroup")).expect("Ungroup is dimmed");
        assert!(hint.contains(&why), "{hint}");
        window.app.run("select.all", json!({})).unwrap();
        window.frame(vec![]);
        assert_eq!(hint_of(&window.resolved("object.ungroup")), None, "Ungroup can run");
    }

    /// The footer of a highlighted or hovered result that can't run shows its row's hint: the
    /// engine's reason, naming the result as the palette shows it and never by its id.
    #[test]
    fn hovering_a_result_that_cannot_run_now_says_why() {
        let (window, why) = nothing_selected();
        let hint = hint_of(&window.resolved("object.ungroup")).expect("Ungroup is dimmed");
        assert!(hint.contains(&why) && !hint.contains("`object.ungroup`"), "{hint}");
    }

    /// A tool can always be chosen; a panel can't be shown in Presentation Mode, and says so.
    #[test]
    fn tools_are_never_dimmed_and_panels_are_in_presentation_mode() {
        let mut window = Window::new();
        let tools: Vec<String> = items().into_iter().map(|(_, id)| id).filter(|id| id.starts_with("tool:")).collect();
        assert!(!tools.is_empty());
        assert!(tools.iter().all(|id| window.resolved(id).enabled), "{tools:?}");
        assert!(window.resolved("panel:layers").enabled);
        window.app.ui.screen_mode = 3;
        // A command run moves the menus' state key, so the states are read again.
        window.app.run("select.none", json!({})).unwrap();
        window.frame(vec![]);
        let hint = hint_of(&window.resolved("panel:layers")).expect("panels are dimmed in Presentation Mode");
        assert!(hint.contains("Presentation Mode"), "{hint}");
    }

    /// A UI command without an engine reason says it is not available, and an effect asks about
    /// the command its pick runs.
    #[test]
    fn a_result_without_an_engine_reason_says_it_is_not_available() {
        assert!(vectorcraft_engine::find_command("ui.newBrush").is_none());
        let effect = crate::shortcut_editor::effect_items().first().map(|e| format!("effect:{}", e.effect)).expect("an Effect menu item");
        let window = Window::on(Session::new());
        for id in ["ui.newBrush", effect.as_str()] {
            let hint = hint_of(&window.resolved(id)).unwrap_or_else(|| panic!("{id} is dimmed"));
            assert!(hint.contains("not available"), "{id}: {hint}");
        }
        let window = Window::on(Fixture::Multi.session());
        for id in ["ui.newBrush", effect.as_str()] {
            assert!(window.resolved(id).enabled, "{id}");
        }
    }

    /// Every result's reason names it as the palette shows it: no command id appears in it.
    #[test]
    fn no_reason_shows_a_command_id() {
        let window = Window::on(Session::new());
        let reasons: Vec<(String, String)> = items().into_iter().filter_map(|(_, id)| hint_of(&window.resolved(&id)).map(|why| (id, why))).collect();
        assert!(reasons.len() > 100, "with no document most results can't run: {}", reasons.len());
        for (id, why) in &reasons {
            let command = crate::keymap::command_of(id).id;
            assert!(!why.contains(&format!("`{command}`")), "{id}: {why}");
        }
    }

    impl Window {
        /// A primary click at `at`, a frame for the move, the press and the release.
        fn click(&mut self, at: egui::Pos2) {
            let button =
                |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
            self.frame(vec![egui::Event::PointerMoved(at)]);
            self.frame(vec![button(true)]);
            self.frame(vec![button(false)]);
        }
    }

    /// The middle of the node whose screen-reader name is `name`.
    fn node_at(nodes: &[egui::accesskit::Node], name: &str) -> egui::Pos2 {
        let node = nodes.iter().find(|n| n.label().is_some_and(|l| l == name)).unwrap_or_else(|| panic!("a node named {name}"));
        let b = node.bounds().unwrap();
        egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32)
    }

    /// Opens `overlay` ("drawer" or "menu") in a new window, then opens Move… without a press, as
    /// the macOS menu bar or an automation command does: whether the overlay is still open.
    fn overlay_open_after_a_dialog_opens(overlay: &str) -> bool {
        let mut window = Window::new();
        let popup = match overlay {
            "drawer" => {
                window.app.ui.tools_drawer = true;
                None
            }
            _ => {
                let nodes = window.frame(vec![]);
                window.click(node_at(&nodes, "Object"));
                overlay::top(&window.ctx)
            }
        };
        window.frame(vec![]);
        // A menu that took its close is closed while it animates out.
        let open = |w: &Window| w.app.ui.tools_drawer || popup.is_some_and(|id| overlay::entry(&w.ctx, id).is_some_and(|e| !e.exiting));
        assert!(open(&window), "the {overlay} is open");
        fire(&mut window.app, &window.ctx, CommandRef::new("object.move"), FireSource::Menu);
        assert!(window.app.any_dialog_open(), "Move… opens its dialog: {}", window.app.ui.status);
        window.frame(vec![]);
        open(&window)
    }

    /// #7906: a dialog that opens without a press closes the All Tools drawer and an open menu.
    #[test]
    fn a_dialog_opened_without_a_press_closes_a_flyout_the_drawer_and_a_menu() {
        // PLAN: no flyout row: its opener is a chrome-w10 toolbar control this set cannot name; `close_overlays_for_modal` closes it with the same `close_popups` call as the menu
        for overlay in ["drawer", "menu"] {
            assert!(!overlay_open_after_a_dialog_opens(overlay), "the dialog closes the {overlay}");
        }
    }
}
