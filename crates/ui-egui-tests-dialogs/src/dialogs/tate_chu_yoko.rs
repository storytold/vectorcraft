use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::tate_chu_yoko::*;

mod tests {
    use super::super::warichu::driver;
    use super::*;
    use vectorcraft_engine::Session;
    use vectorcraft_engine::doc::{NodeId, NodeKind};
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../../ui-egui/src/tests/support/dialogs/tate_chu_yoko/tests.rs");

    #[test]
    fn tate_chu_yoko_settings_step_the_opening_number_on_ok() {
        let (mut app, id) = app();
        app.run("text.setFormat", json!({"tcyUpDown": 3, "tcyLeftRight": -7})).unwrap();
        let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
        panel.app().run("ui.tateChuYokoSettings", json!({})).unwrap();
        driver::step_number_and_ok(&mut panel, "Up/Down");
        assert_eq!(offsets(&panel.app(), id), [(4.0, -7.0)]);
        assert!(!driver::is_open(&panel.app()));
    }

    /// A command the engine refuses keeps the dialog open and the characters unchanged.
    #[test]
    fn tate_chu_yoko_settings_dialog_returns_a_refused_command_error() {
        let (mut app, id) = app();
        app.run("ui.tateChuYokoSettings", json!({})).unwrap();
        driver::set(&mut app, "tcyUpDown", json!(5));
        app.run("select.set", json!({"ids": []})).unwrap();
        driver::ok(&mut app);
        assert!(driver::is_open(&app));
        assert_eq!(offsets(&app, id), [(0.0, 0.0)]);
    }

    #[test]
    fn tate_chu_yoko_settings_refuses_confirmation_in_another_drawing() {
        use craft::ui::dialog::{HeldOk, dialog_id};

        let (mut app, source_id) = app();
        let source_before = offsets(&app, source_id);
        let source_undo = app.session.active().unwrap().history.undo.len();
        app.run("ui.tateChuYokoSettings", json!({})).unwrap();
        driver::set(&mut app, "tcyUpDown", json!(7));
        let ctx = app.ui_ctx().clone().unwrap();
        let host = app.dialogs().unwrap();
        let id = dialog_id(KIND);
        assert!(!host.with(|h| h.confirm_by_id(&ctx, id)), "the edit waits for the app");

        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let target_id = app.run("text.create", json!({"x": 10, "y": 50, "text": "other"})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [target_id]})).unwrap();
        let target_before = offsets(&app, target_id);
        let target_undo = app.session.active().unwrap().history.undo.len();
        driver::pump(&mut app);
        assert_eq!(
            (offsets(&app, target_id), app.session.active().unwrap().history.undo.len()),
            (target_before, target_undo),
            "the other drawing's text and undo history stay untouched"
        );
        assert!(matches!(host.with(|h| h.held_state(id)), Some(HeldOk::Refused(_))));
        assert_eq!(driver::fields(&app).number("tcyUpDown"), Some(7.0));

        app.run("document.activate", json!({"index": 0})).unwrap();
        app.run("select.set", json!({"ids": [source_id]})).unwrap();
        assert_eq!(offsets(&app, source_id), source_before);
        assert!(crate::dialogs::tests::confirm(&mut app), "confirm the retained edit on its original drawing");
        assert_eq!(offsets(&app, source_id), [(7.0, 0.0)]);
        assert_eq!(app.session.active().unwrap().history.undo.len(), source_undo + 1);
    }

    /// While the Type tool edits text, OK sets the selected characters.
    #[test]
    fn tate_chu_yoko_settings_dialog_sets_the_range_the_type_tool_selects() {
        let (mut app, id) = app();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 2}));
        assert_eq!(crate::panels::character::text_editing(&app), Some((NodeId(id), 0, 2)));
        app.run("ui.tateChuYokoSettings", json!({})).unwrap();
        driver::set(&mut app, "tcyLeftRight", json!(6));
        driver::ok(&mut app);
        assert_eq!(offsets(&app, id), [(0.0, 6.0), (0.0, 0.0)]);
    }

    #[test]
    fn tate_chu_yoko_approval_keeps_its_opening_text_target() {
        let (mut app, id) = app();
        let select = |app: &mut VectorcraftApp, anchor, caret| {
            app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": anchor, "caret": caret}));
        };
        app.session.select_tool("type", Default::default()).unwrap();
        select(&mut app, 0, 2);
        let undo = app.session.active().unwrap().history.undo.len();
        app.run("ui.tateChuYokoSettings", json!({})).unwrap();
        driver::set(&mut app, "tcyLeftRight", json!(6));

        select(&mut app, 2, 4);
        assert_eq!(crate::panels::character::text_editing(&app), Some((NodeId(id), 2, 4)));
        let dialog = craft::ui::dialog::dialog_id(KIND);
        crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);
        assert_eq!(offsets(&app, id), [(0.0, 0.0)], "the new text range keeps its formatting");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(matches!(app.dialogs().unwrap().with(|h| h.held_state(dialog)), Some(craft::ui::dialog::HeldOk::Refused(_))));

        select(&mut app, 0, 2);
        assert!(crate::dialogs::tests::confirm(&mut app));
        assert_eq!(offsets(&app, id), [(0.0, 6.0), (0.0, 0.0)]);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    }

    #[test]
    fn tate_chu_yoko_approval_refuses_to_change_restored_text() {
        let (mut app, id) = app();
        let dir = vectorcraft_testkit::TempDir::new("tate_chu_yoko-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        let before = offsets(&app, id);
        app.run("text.setFormat", json!({"ids": [id], "tcyUpDown": 3})).unwrap();
        app.run("ui.tateChuYokoSettings", json!({})).unwrap();
        driver::set(&mut app, "tcyUpDown", json!(7));

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        let dialog = craft::ui::dialog::dialog_id(KIND);
        crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);
        assert_eq!(offsets(&app, id), before);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("document was reverted")
        ));

        driver::cancel(&mut app);
        app.run("ui.tateChuYokoSettings", json!({})).unwrap();
        driver::set(&mut app, "tcyUpDown", json!(7));
        driver::ok(&mut app);
        assert_eq!(offsets(&app, id)[0].0, 7.0);
    }
}
