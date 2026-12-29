use craft::behavior::Mixed;
use serde_json::json;
use vectorcraft_doc::{NodeId, NodeKind, WarichuAlign};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::warichu::*;

pub(crate) mod driver {
    use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog};
    use vectorcraft_ui_egui::testing::steps::AppSteps;
    // PLAN: assumed paths of `DialogId` and `StackDialog`
    use craft::ui::dialog::{DialogId, StackDialog};
    use serde_json::Value;

    use crate::VectorcraftApp;

    include!("../../../ui-egui/src/tests/support/dialogs/warichu/driver.rs");

    /// Whether the open dialog's Preview box is on.
    pub fn previewing(app: &VectorcraftApp) -> bool {
        app.dialogs().expect("window").with(|h| h.get::<HostedParamDialog>().map(|d| d.is_previewing())).expect("a hosted dialog is open")
    }

    /// Steps a focused number field up once and clicks the dialog's OK button.
    pub fn step_number_and_ok(panel: &mut crate::tests::panel_harness::Panel, label: &str) {
        panel.frame();
        let field = panel.rect_role(label, craft::ui::contract::Role::SPIN_BUTTON).center();
        panel.click_at(field);
        panel.key(egui::Key::ArrowUp, egui::Modifiers::NONE);
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        panel.click("OK");
    }
}

mod tests {
    use super::driver;
    use super::*;
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../../ui-egui/src/tests/support/dialogs/warichu/tests.rs");

    #[test]
    fn warichu_settings_step_the_opening_number_on_ok() {
        let (mut app, id) = app();
        app.run("text.setFormat", json!({"warichuLines": 3, "warichuScale": 70})).unwrap();
        let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
        panel.app().run("ui.warichuSettings", json!({})).unwrap();
        driver::step_number_and_ok(&mut panel, "Lines");
        assert_eq!(settings(&panel.app(), id), [(false, 4, 0.0, 70.0, WarichuAlign::Auto)]);
        assert!(!driver::is_open(&panel.app()));
    }

    /// Whether the Alignment button `name` shows pressed.
    fn pressed(panel: &crate::tests::panel_harness::Panel, name: &str) -> bool {
        panel.toggled(name) == Some(Mixed::Same(true))
    }

    /// Alignment is a row of buttons: the characters' alignment is the pressed one, and a click on
    /// another sets it on OK in one undo step.
    #[test]
    fn warichu_alignment_buttons_show_and_set_the_alignment() {
        let (mut app, id) = app();
        app.run("text.setFormat", json!({"warichuAlign": "justifyRight"})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
        panel.app().run("ui.warichuSettings", json!({})).unwrap();
        panel.frame();
        assert!(pressed(&panel, "Justify with last line aligned right"));
        assert!(!pressed(&panel, "Auto"));
        panel.click("Align center");
        panel.frame();
        assert!(pressed(&panel, "Align center"));
        assert_eq!(panel.count_keyed("warichuSettings.warichuAlign"), 1, "the row keeps the field's automation key");
        assert_eq!(panel.automation_key("Align center").as_deref(), Some("warichuSettings.warichuAlign.center"));
        assert!(!pressed(&panel, "Justify with last line aligned right"));
        panel.click("OK");
        assert_eq!(settings(&panel.app(), id), [(false, 2, 0.0, 50.0, WarichuAlign::Center)]);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
        assert!(!driver::is_open(&panel.app()));
    }

    /// Automation sets Alignment by its id and is refused any other value, which leaves the field.
    #[test]
    fn warichu_alignment_refuses_an_unknown_id() {
        let (mut app, _) = app();
        app.run("ui.warichuSettings", json!({})).unwrap();
        assert!(driver::try_set(&mut app, "warichuAlign", json!("diagonal")).unwrap_err().contains("warichuAlign"));
        assert!(driver::try_set(&mut app, "warichuAlign", json!(3)).is_err());
        assert_eq!(driver::fields(&app).text("warichuAlign"), Some("auto"));
        driver::set(&mut app, "warichuAlign", json!("justifyCenter"));
        assert_eq!(driver::fields(&app).text("warichuAlign"), Some("justifyCenter"));
    }

    /// `ui.warichuSettings` opens on the characters' values; OK sets the changed ones in one undo
    /// step without turning Warichu on. A value past the ends is refused as it is set (the framework's
    /// `FieldRefusal::Rejects`); OK keeps an unedited one to them (the test below). Automation sets the
    /// gap in points, as a number row takes it.
    #[test]
    fn warichu_settings_dialog_sets_lines_gap_scale_and_alignment() {
        let (mut app, id) = app();
        app.run("ui.warichuSettings", json!({})).unwrap();
        let f = driver::fields(&app);
        assert_eq!((f.number("warichuLines"), f.number("warichuGap"), f.number("warichuScale")), (Some(2.0), Some(0.0), Some(50.0)));
        assert_eq!(f.text("warichuAlign"), Some("auto"));
        driver::set(&mut app, "warichuLines", json!(3));
        driver::set(&mut app, "warichuGap", json!(36));
        assert!(driver::try_set(&mut app, "warichuScale", json!(400)).unwrap_err().contains("warichuScale"));
        assert_eq!(driver::fields(&app).number("warichuScale"), Some(50.0), "a refused value leaves the field");
        driver::set(&mut app, "warichuScale", json!(100));
        driver::set(&mut app, "warichuAlign", json!("center"));
        let undo = app.session.active().unwrap().history.undo.len();
        driver::ok(&mut app);
        assert!(!driver::is_open(&app));
        assert_eq!(settings(&app, id), [(false, 3, 36.0, 100.0, WarichuAlign::Center)]);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
        // It opens on the values set, and OK with nothing changed adds no undo step.
        app.run("ui.warichuSettings", json!({})).unwrap();
        let f = driver::fields(&app);
        assert_eq!((f.number("warichuLines"), f.number("warichuGap"), f.number("warichuScale")), (Some(3.0), Some(36.0), Some(100.0)));
        driver::ok(&mut app);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    }

    /// (Characters Before Break, Characters After Break) of each run.
    fn breaks(app: &VectorcraftApp, id: u64) -> Vec<(u8, u8)> {
        match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => t.runs.iter().map(|r| (r.style.warichu_chars_before, r.style.warichu_chars_after)).collect(),
            _ => panic!("not text"),
        }
    }

    /// Line Breaking Options: the dialog opens on the characters' values, OK sets the changed one in
    /// one undo step and leaves the other, characters that differ open with a blank field that OK
    /// leaves alone, and a value outside 1..10 is refused as it is set.
    #[test]
    fn warichu_settings_dialog_sets_the_line_breaking_options() {
        let (mut app, id) = app();
        app.run("ui.warichuSettings", json!({})).unwrap();
        let f = driver::fields(&app);
        assert_eq!((f.number("warichuCharsBefore"), f.number("warichuCharsAfter")), (Some(1.0), Some(1.0)));
        assert!(driver::try_set(&mut app, "warichuCharsAfter", json!(11)).unwrap_err().contains("warichuCharsAfter"));
        assert!(driver::try_set(&mut app, "warichuCharsBefore", json!(0)).unwrap_err().contains("warichuCharsBefore"));
        driver::set(&mut app, "warichuCharsBefore", json!(3));
        let undo = app.session.active().unwrap().history.undo.len();
        driver::ok(&mut app);
        assert_eq!(breaks(&app, id), [(3, 1)]);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);

        // Characters that differ: a blank field, which OK leaves alone while the other is set.
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 2}));
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuCharsBefore", json!(5));
        driver::ok(&mut app);
        app.session.select_tool("selection", Default::default()).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        assert_eq!(breaks(&app, id), [(5, 1), (3, 1)]);
        app.run("ui.warichuSettings", json!({})).unwrap();
        let f = driver::fields(&app);
        assert_eq!((f.number("warichuCharsBefore"), f.number("warichuCharsAfter")), (None, Some(1.0)));
        driver::set(&mut app, "warichuCharsAfter", json!(2));
        driver::ok(&mut app);
        assert_eq!(breaks(&app, id), [(5, 2), (3, 2)]);
    }

    /// The Line Breaking Options fields step like Lines: a click and the Up Arrow key on the field,
    /// then OK, set the next whole number.
    #[test]
    fn warichu_line_breaking_options_step_on_ok() {
        let (app, id) = app();
        let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
        panel.app().run("ui.warichuSettings", json!({})).unwrap();
        driver::step_number_and_ok(&mut panel, "Characters After Break");
        assert_eq!(breaks(&panel.app(), id), [(1, 2)]);
    }

    #[test]
    fn warichu_settings_refuses_confirmation_in_another_drawing() {
        use craft::ui::dialog::{HeldOk, dialog_id};

        let (mut app, source_id) = app();
        let source_before = settings(&app, source_id);
        let source_undo = app.session.active().unwrap().history.undo.len();
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(4));
        let ctx = app.ui_ctx().clone().unwrap();
        let host = app.dialogs().unwrap();
        let id = dialog_id(KIND);
        assert!(!host.with(|h| h.confirm_by_id(&ctx, id)), "the edit waits for the app");

        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let target_id = app.run("text.create", json!({"x": 10, "y": 50, "text": "other"})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [target_id]})).unwrap();
        let target_before = settings(&app, target_id);
        let target_undo = app.session.active().unwrap().history.undo.len();
        driver::pump(&mut app);
        assert_eq!(
            (settings(&app, target_id), app.session.active().unwrap().history.undo.len()),
            (target_before, target_undo),
            "the other drawing's text and undo history stay untouched"
        );
        assert!(matches!(host.with(|h| h.held_state(id)), Some(HeldOk::Refused(_))));
        assert_eq!(driver::fields(&app).number("warichuLines"), Some(4.0));

        app.run("document.activate", json!({"index": 0})).unwrap();
        app.run("select.set", json!({"ids": [source_id]})).unwrap();
        assert_eq!(settings(&app, source_id), source_before);
        assert!(crate::dialogs::tests::confirm(&mut app), "confirm the retained edit on its original drawing");
        assert_eq!(settings(&app, source_id), [(false, 4, 0.0, 50.0, WarichuAlign::Auto)]);
        assert_eq!(app.session.active().unwrap().history.undo.len(), source_undo + 1);
    }

    /// While the Type tool edits text, OK sets the selected characters.
    #[test]
    fn warichu_settings_dialog_sets_the_range_the_type_tool_selects() {
        let (mut app, id) = app();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 2}));
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuAlign", json!("justifyAll"));
        driver::ok(&mut app);
        assert_eq!(settings(&app, id), [(false, 2, 0.0, 50.0, WarichuAlign::JustifyAll), (false, 2, 0.0, 50.0, WarichuAlign::Auto)]);
    }

    #[test]
    fn warichu_approval_keeps_its_opening_text_target() {
        let (mut app, first) = app();
        let second = app.run("text.create", json!({"x": 12, "y": 100, "text": "second"})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [first]})).unwrap();
        let before = settings(&app, second);
        let undo = app.session.active().unwrap().history.undo.len();
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(4));

        app.run("select.set", json!({"ids": [second]})).unwrap();
        let dialog = craft::ui::dialog::dialog_id(KIND);
        crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);
        assert_eq!(settings(&app, second), before, "the second text object keeps its formatting");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(matches!(app.dialogs().unwrap().with(|h| h.held_state(dialog)), Some(craft::ui::dialog::HeldOk::Refused(_))));

        app.run("select.set", json!({"ids": [first]})).unwrap();
        assert!(crate::dialogs::tests::confirm(&mut app));
        assert_eq!(settings(&app, first), [(false, 4, 0.0, 50.0, WarichuAlign::Auto)]);
        assert_eq!(settings(&app, second), before);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    }

    #[test]
    fn warichu_approval_refuses_to_change_restored_text() {
        let (mut app, id) = app();
        let dir = vectorcraft_testkit::TempDir::new("warichu-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        let before = settings(&app, id);
        app.run("text.setFormat", json!({"ids": [id], "warichuLines": 3})).unwrap();
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(4));

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        let dialog = craft::ui::dialog::dialog_id(KIND);
        crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);
        assert_eq!(settings(&app, id), before);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("document was reverted")
        ));

        driver::cancel(&mut app);
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(4));
        driver::ok(&mut app);
        assert_eq!(settings(&app, id)[0].1, 4);
    }

    /// Preview starts off: an edited value waits for OK, and the text keeps its settings meanwhile.
    #[test]
    fn warichu_preview_is_off_by_default() {
        let (mut app, id) = app();
        assert!(!app.session.prefs.warichu_preview, "off by default");
        let before = settings(&app, id);
        app.run("ui.warichuSettings", json!({})).unwrap();
        assert!(!driver::previewing(&app));
        driver::set(&mut app, "warichuLines", json!(4));
        driver::pump(&mut app);
        assert!(!app.session.in_interaction(), "nothing previews");
        assert_eq!(settings(&app, id), before);
        driver::cancel(&mut app);
        assert_eq!(settings(&app, id), before);
        assert!(!app.session.prefs.warichu_preview);
    }

    /// With the preference on, the dialog opens previewing: the text shows each change, turning Preview
    /// off puts it back, and Cancel leaves the text and the undo history as they were.
    #[test]
    fn warichu_preview_shows_changes_and_cancel_restores() {
        let (mut app, id) = app();
        app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
        let (before, undo) = (settings(&app, id), app.session.active().unwrap().history.undo.len());
        app.run("ui.warichuSettings", json!({})).unwrap();
        assert!(driver::previewing(&app));
        driver::pump(&mut app);
        assert!(!app.session.in_interaction(), "nothing changed, so nothing previews");
        driver::set(&mut app, "warichuLines", json!(4));
        driver::set(&mut app, "warichuAlign", json!("right"));
        driver::pump(&mut app);
        assert!(app.session.in_interaction(), "the preview runs");
        assert_eq!(settings(&app, id), [(false, 4, 0.0, 50.0, WarichuAlign::Right)]);
        driver::set(&mut app, "preview", json!(false));
        driver::pump(&mut app);
        assert_eq!(settings(&app, id), before, "Preview off puts the text back");
        driver::set(&mut app, "preview", json!(true));
        driver::pump(&mut app);
        assert_eq!(settings(&app, id), [(false, 4, 0.0, 50.0, WarichuAlign::Right)]);
        // Values edited back to the opening ones put the text back and end the preview.
        driver::set(&mut app, "warichuLines", json!(2));
        driver::set(&mut app, "warichuAlign", json!("auto"));
        driver::pump(&mut app);
        assert_eq!(settings(&app, id), before, "the opening values put the text back");
        assert!(!app.session.in_interaction(), "nothing previews");
        driver::set(&mut app, "warichuLines", json!(4));
        driver::set(&mut app, "warichuAlign", json!("right"));
        driver::pump(&mut app);
        assert_eq!(settings(&app, id), [(false, 4, 0.0, 50.0, WarichuAlign::Right)]);
        driver::cancel(&mut app);
        assert!(!driver::is_open(&app));
        assert!(!app.session.in_interaction());
        assert_eq!(settings(&app, id), before);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    }

    /// OK keeps what the preview shows as one undo step, on the range the Type tool selects.
    #[test]
    fn warichu_preview_ok_keeps_the_previewed_range_as_one_step() {
        let (mut app, id) = app();
        app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 2}));
        let undo = app.session.active().unwrap().history.undo.len();
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuScale", json!(80));
        driver::pump(&mut app);
        let previewed = settings(&app, id);
        assert_eq!(previewed, [(false, 2, 0.0, 80.0, WarichuAlign::Auto), (false, 2, 0.0, 50.0, WarichuAlign::Auto)]);
        driver::ok(&mut app);
        assert!(!driver::is_open(&app));
        assert!(!app.session.in_interaction());
        assert_eq!(settings(&app, id), previewed);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    }

    /// The preview stays on the text the dialog opened on: other type selected meanwhile is left
    /// alone, OK is refused until the selection is restored, and then keeps the change as one undo step.
    #[test]
    fn warichu_preview_stays_on_its_opening_text() {
        let (mut app, first) = app();
        let second = app.run("text.create", json!({"x": 12, "y": 100, "text": "second"})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [first]})).unwrap();
        app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
        let second_before = settings(&app, second);
        let undo = app.session.active().unwrap().history.undo.len();
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(5));
        driver::pump(&mut app);
        assert_eq!(settings(&app, first)[0].1, 5);

        app.run("select.set", json!({"ids": [second]})).unwrap();
        driver::set(&mut app, "warichuLines", json!(6));
        driver::pump(&mut app);
        assert_eq!((settings(&app, first)[0].1, settings(&app, second)), (6, second_before.clone()), "the opening text shows the change");
        let dialog = craft::ui::dialog::dialog_id(KIND);
        crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);
        assert!(matches!(app.dialogs().unwrap().with(|h| h.held_state(dialog)), Some(craft::ui::dialog::HeldOk::Refused(_))));
        assert_eq!(settings(&app, second), second_before);
        assert_eq!(app.session.active().unwrap().selection.objects, [NodeId(second)], "the later selection is kept");

        app.run("select.set", json!({"ids": [first]})).unwrap();
        driver::pump(&mut app);
        assert!(crate::dialogs::tests::confirm(&mut app));
        assert!(!driver::is_open(&app));
        assert_eq!(settings(&app, first)[0].1, 6);
        assert_eq!(settings(&app, second), second_before);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    }

    /// Undo while the preview shows ends it: the drawing does not keep the previewed value, and OK is
    /// then refused, since a restored drawing can give the text's id to another object.
    #[test]
    fn warichu_preview_ends_on_undo() {
        let (mut app, id) = app();
        app.run("text.setFormat", json!({"warichuScale": 70})).unwrap();
        app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(4));
        driver::pump(&mut app);
        assert_eq!(settings(&app, id)[0].1, 4);
        app.run("edit.undo", json!({})).unwrap();
        driver::pump(&mut app);
        let undone = settings(&app, id);
        assert_eq!(undone[0].1, 2, "the previewed Lines is not kept");
        let dialog = craft::ui::dialog::dialog_id(KIND);
        crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("after Undo")
        ));
        assert_eq!(settings(&app, id), undone);
        driver::cancel(&mut app);
        assert_eq!(settings(&app, id), undone);
    }

    /// A canceled undo group restores the drawing while the preview shows: the preview's interaction ends,
    /// so Cancel leaves no edit open and the text as the group found it.
    #[test]
    fn warichu_preview_ends_when_an_undo_group_is_canceled() {
        let (mut app, id) = app();
        app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
        app.run("edit.undoGroup.begin", json!({})).unwrap();
        app.run("text.setFormat", json!({"warichuScale": 70})).unwrap();
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(4));
        driver::pump(&mut app);
        assert_eq!(settings(&app, id)[0].1, 4, "the preview shows");
        app.run("edit.undoGroup.end", json!({"cancel": true})).unwrap();
        driver::pump(&mut app);
        driver::cancel(&mut app);
        assert!(!driver::is_open(&app));
        assert!(!app.session.in_interaction(), "no edit is left open");
        assert_eq!(settings(&app, id), [(false, 2, 0.0, 50.0, WarichuAlign::Auto)]);
    }

    /// A previewed Line Gap that pushes the selected warichu characters into the next threaded frame
    /// does not count as a change of selection: OK sets them.
    #[test]
    fn warichu_preview_ok_sets_characters_the_preview_moved_to_the_next_frame() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
        let area = json!({"x": 10, "y": 10, "text": "one two three four five six", "size": 12, "area": {"width": 200, "height": 40}});
        let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
        let b = app.run("text.thread.add", json!({"from": a, "rect": [300, 10, 200, 200]})).unwrap()["id"].as_u64().unwrap();
        app.run("text.setFormat", json!({"ids": [a], "warichu": true})).unwrap();
        app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        let len = |app: &VectorcraftApp, id: u64| match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => vectorcraft_text::edit::runs_len(&t.runs),
            _ => panic!("not text"),
        };
        let end = len(&app, a);
        assert!(end > 4, "the first frame holds text");
        app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": end - 4, "caret": end}));
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuGap", json!(100));
        driver::pump(&mut app);
        assert!(len(&app, a) < end, "the preview moves characters into the next frame");
        driver::pump(&mut app);
        assert!(len(&app, a) < end, "the characters the preview moved do not stop it");
        driver::ok(&mut app);
        assert!(!driver::is_open(&app), "OK is not refused");
        let gapped: String = [a, b]
            .iter()
            .flat_map(|&id| match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
                NodeKind::Text(t) => t.runs.iter().filter(|r| r.style.warichu_gap == 100.0).map(|r| r.text.clone()).collect::<Vec<_>>(),
                _ => panic!("not text"),
            })
            .collect();
        assert_eq!(gapped.len(), 4, "only the four selected characters take the Line Gap: {gapped:?}");
    }

    /// Text typed into the story while the dialog is open moves the Type tool's range onto other
    /// characters: the preview goes back, the typed text stays, and OK is refused.
    #[test]
    fn warichu_preview_stops_when_the_ranges_text_changes() {
        let (mut app, id) = app();
        app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 2, "caret": 4}));
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(4));
        driver::pump(&mut app);
        assert_eq!(settings(&app, id).iter().map(|r| r.1).collect::<Vec<_>>(), [2, 4]);
        app.run("text.editRange", json!({"id": id, "start": 0, "end": 0, "insert": "x"})).unwrap();
        driver::pump(&mut app);
        let NodeKind::Text(t) = &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("not text") };
        assert_eq!(t.plain_text(), "xabcd", "the typed text stays");
        assert_eq!(settings(&app, id).iter().map(|r| r.1).collect::<Vec<_>>(), [2], "the preview goes back");
        let dialog = craft::ui::dialog::dialog_id(KIND);
        crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("text changed")
        ));
        assert_eq!(settings(&app, id).iter().map(|r| r.1).collect::<Vec<_>>(), [2]);
    }

    /// Preview keeps the typing before checking whether the opening range still matches.
    #[test]
    fn warichu_preview_refuses_a_range_changed_by_typing() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "realTimeDrawing", "value": false})).unwrap();
        app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
        let id = app.run("text.create", json!({"x": 100, "y": 100, "text": "Hello", "size": 20})).unwrap()["id"].as_u64().unwrap();
        let view = Default::default();
        app.session.select_tool("type", view).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 1, "caret": 3}));
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(4));

        app.session.set_tool_option("select", &json!({"start": 0, "end": 0}));
        app.session.tool_text("Say ", view).unwrap();
        app.session.set_tool_option("select", &json!({"start": 1, "end": 3}));
        assert!(app.session.in_interaction(), "the typing is in progress");

        driver::pump(&mut app);
        let lines: Vec<u8> = settings(&app, id).iter().map(|r| r.1).collect();
        assert!(!lines.is_empty() && lines.iter().all(|&n| n != 4), "no characters take the Lines on the first pump: {lines:?}");
        assert_eq!(app.session.active().unwrap().doc.story_text(NodeId(id)), "Say Hello", "the typing is kept");
        assert!(!app.session.in_interaction(), "the typing is committed");
    }

    /// An earlier threaded frame resized while the dialog is open moves the characters of the frame the
    /// Type tool's range is in, though the story's characters stay the same: the preview goes back, the
    /// resize stays, and OK is refused.
    #[test]
    fn warichu_preview_stops_when_an_earlier_frame_reflows_the_range() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 900, "height": 300})).unwrap();
        let area = json!({"x": 10, "y": 10, "text": "one two three four five six seven eight", "size": 12, "area": {"width": 60, "height": 40}});
        let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
        let b = app.run("text.thread.add", json!({"from": a, "rect": [400, 10, 400, 200]})).unwrap()["id"].as_u64().unwrap();
        app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
        app.run("select.set", json!({"ids": [b]})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        let plain = |app: &VectorcraftApp, id: u64| match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => t.plain_text(),
            _ => panic!("not text"),
        };
        let opened_b = plain(&app, b);
        assert!(opened_b.len() > 4, "the second frame holds text");
        app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": 0, "caret": 4}));
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(4));
        driver::pump(&mut app);
        assert!(settings(&app, b).iter().any(|r| r.1 == 4), "the preview shows");

        app.run("text.areaOptions", json!({"ids": [a], "height": 56})).unwrap();
        driver::pump(&mut app);
        assert_ne!(plain(&app, b), opened_b, "the resize moves characters out of the second frame");
        assert!(plain(&app, b).len() >= 4, "the range's offsets still fit the second frame");
        let lines: Vec<u8> = [a, b].iter().flat_map(|&id| settings(&app, id)).map(|r| r.1).collect();
        assert!(!lines.is_empty() && lines.iter().all(|&n| n == 2), "the preview goes back: {lines:?}");
        let dialog = craft::ui::dialog::dialog_id(KIND);
        crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("text changed")
        ));
        driver::cancel(&mut app);
        let resized = app.run("text.areaOptions", json!({"ids": [a]})).unwrap();
        assert_eq!(resized["height"].as_f64(), Some(56.0), "the resize stays: {resized}");
    }

    /// A selected type object's characters can change while the dialog is open: the change sets all of its
    /// text, so the preview goes on with the inserted characters and OK keeps it on all of them.
    #[test]
    fn warichu_preview_goes_on_when_a_selected_objects_characters_change() {
        let (mut app, id) = app();
        app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(4));
        driver::pump(&mut app);
        app.run("text.editRange", json!({"id": id, "start": 0, "end": 0, "insert": "x"})).unwrap();
        driver::pump(&mut app);
        assert_eq!(settings(&app, id).iter().map(|r| r.1).collect::<Vec<_>>(), [4], "the preview goes on");
        driver::ok(&mut app);
        assert!(!driver::is_open(&app), "OK is not refused");
        assert_eq!(app.session.active().unwrap().doc.story_text(NodeId(id)), "xabcd");
        assert_eq!(settings(&app, id).iter().map(|r| r.1).collect::<Vec<_>>(), [4]);
    }

    /// Opening Warichu Settings again while it is open keeps the Preview box of the dialog it replaces.
    #[test]
    fn warichu_preview_box_is_kept_when_the_dialog_is_opened_again() {
        let (mut app, id) = app();
        let before = settings(&app, id);
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "preview", json!(true));
        driver::set(&mut app, "warichuLines", json!(3));
        driver::pump(&mut app);
        assert_eq!(settings(&app, id)[0].1, 3);
        app.run("ui.warichuSettings", json!({})).unwrap();
        assert!(app.session.prefs.warichu_preview);
        assert!(driver::previewing(&app));
        assert_eq!(settings(&app, id), before, "the replaced dialog's preview goes back");
    }

    /// The Preview box is written back to the preference when the dialog closes, by OK or Cancel, and
    /// the next dialog opens with it.
    #[test]
    fn warichu_preview_box_is_remembered() {
        let (mut app, _) = app();
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "preview", json!(true));
        driver::pump(&mut app);
        assert!(!app.session.prefs.warichu_preview, "written when the dialog closes");
        driver::ok(&mut app);
        assert!(app.session.prefs.warichu_preview);
        assert!(app.take_prefs_changed(), "the host is asked to save the preferences");

        app.run("ui.warichuSettings", json!({})).unwrap();
        assert!(driver::previewing(&app));
        driver::set(&mut app, "preview", json!(false));
        driver::cancel(&mut app);
        assert!(!app.session.prefs.warichu_preview);
        app.run("ui.warichuSettings", json!({})).unwrap();
        assert!(!driver::previewing(&app));
    }
}
