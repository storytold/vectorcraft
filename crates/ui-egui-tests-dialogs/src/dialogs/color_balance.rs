use crate::dialogs::host;
use craft::ui::patterns::form_dialogs::HostedParamDialog;
use serde_json::{Value, json};
use vectorcraft_color::Color;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::color_balance::*;

mod tests {
    use craft::ui::dialog::{HeldOk, dialog_id};
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    use super::*;

    include!("../../../ui-egui/src/tests/support/dialogs/color_balance/tests.rs");

    fn fill_hex(app: &VectorcraftApp, id: u64) -> String {
        let n = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
        n.appearance.fill_paint().color().unwrap().to_hex()
    }

    /// With another drawing in front, the channel rails keep showing their colors through the profile of the drawing the
    /// dialog opened on.
    #[test]
    fn channel_rails_show_through_their_own_drawings_profile() {
        use crate::tests::panel_harness::{Panel, behind_an_srgb_drawing, previews_of};
        use vectorcraft_color::cms;

        if !crate::testing::in_own_process("dialogs::color_balance::tests::channel_rails_show_through_their_own_drawings_profile") {
            return;
        }
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 100, "height": 100, "colorMode": "rgb"})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
        app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(900.0, 900.0));
        open(&mut *panel.app());
        let full_red = Color::rgb(1.0, 0.5, 0.5);
        let [own, front] = behind_an_srgb_drawing(&mut panel.app(), full_red);
        panel.frame();
        panel.frame();
        assert_eq!([own, front].map(|color| previews_of(&mut panel, color)), [1, 0], "the end of the Red rail");
    }

    fn two_documents(color: &str) -> (VectorcraftApp, egui::Context, [u64; 2]) {
        let (mut app, ctx) = app();
        let ids = [0, 1].map(|_| {
            app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
            let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
            app.run("paint.setFill", json!({"color": color})).unwrap();
            id
        });
        app.run("document.activate", json!({"index": 0})).unwrap();
        (app, ctx, ids)
    }

    #[test]
    fn color_adjustment_stays_in_its_opening_document_with_preview_on() {
        let (mut app, ctx, [source, destination]) = two_documents("#808080");
        let id = dialog_id(KIND);
        let dialogs = app.dialogs().unwrap();
        let source_undo = app.session.active().unwrap().history.undo.len();
        open(&mut app);
        set(&app, &ctx, "r", json!(20));
        host::pump(&mut app, &ctx);
        assert_eq!(fill_hex(&app, source), "#b38080");

        app.run("document.activate", json!({"index": 1})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        host::pump(&mut app, &ctx);
        assert_eq!(fill_hex(&app, destination), "#808080", "another document is not previewed");
        assert!(!app.session.in_interaction());
        confirm(&mut app, &ctx);
        assert!(matches!(dialogs.with(|h| h.held_state(id)), Some(HeldOk::Refused(_))));
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);

        app.run("document.activate", json!({"index": 0})).unwrap();
        confirm(&mut app, &ctx);
        assert!(matches!(dialogs.with(|h| h.held_state(id)), Some(HeldOk::Accepted)));
        assert_eq!(fill_hex(&app, source), "#b38080");
        assert_eq!(app.session.active().unwrap().history.undo.len(), source_undo + 1);
    }

    #[test]
    fn color_adjustment_stays_in_its_opening_document_with_preview_off() {
        let (mut app, ctx, [source, destination]) = two_documents("#cc6666");
        let id = dialog_id(crate::dialogs::saturate::KIND);
        let dialogs = app.dialogs().unwrap();
        crate::dialogs::saturate::open(&mut app);
        dialogs.with(|host| {
            host.set_json_field(&ctx, id, "intensity", json!(-100)).unwrap();
            host.set_json_field(&ctx, id, "preview", json!(false)).unwrap();
        });
        host::pump(&mut app, &ctx);
        assert_eq!(fill_hex(&app, source), "#cc6666");

        app.run("document.activate", json!({"index": 1})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        dialogs.with(|host| host.confirm_by_id(&ctx, id));
        host::pump(&mut app, &ctx);
        assert_eq!(fill_hex(&app, destination), "#cc6666", "another document is not adjusted");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(matches!(dialogs.with(|h| h.held_state(id)), Some(HeldOk::Refused(_))));

        app.run("document.activate", json!({"index": 0})).unwrap();
        dialogs.with(|host| host.confirm_by_id(&ctx, id));
        host::pump(&mut app, &ctx);
        assert!(matches!(dialogs.with(|h| h.held_state(id)), Some(HeldOk::Accepted)));
        assert_ne!(fill_hex(&app, source), "#cc6666");
    }

    #[test]
    fn stale_color_adjustment_leaves_the_fill_restored_by_revert() {
        let (mut app, ctx) = app();
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        let dir = vectorcraft_testkit::TempDir::new("color-adjustment-revert");
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
        app.run("paint.setFill", json!({"color": "#808080"})).unwrap();
        app.run("file.saveAs", json!({"path": dir.join("color.vectorcraft")})).unwrap();
        app.run("paint.setFill", json!({"color": "#406080"})).unwrap();
        open(&mut app);
        let doc = app.session.active().unwrap();
        let version = (doc.uid, doc.reverts);
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let doc = app.session.active().unwrap();
        assert_eq!(doc.uid, version.0);
        assert_ne!(doc.reverts, version.1);
        let undo = doc.history.undo.len();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        assert_eq!(fill_hex(&app, id), "#808080");

        set(&app, &ctx, "r", json!(20));
        host::pump(&mut app, &ctx);
        assert_eq!(fill_hex(&app, id), "#808080", "old Preview leaves the saved fill in place");
        set(&app, &ctx, "preview", json!(false));
        confirm(&mut app, &ctx);
        assert_eq!(fill_hex(&app, id), "#808080", "old OK leaves the saved fill in place");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    }

    #[test]
    fn color_adjustment_cancel_leaves_the_new_documents_interaction_intact() {
        let (mut app, ctx, [source, destination]) = two_documents("#808080");
        let id = dialog_id(KIND);
        let dialogs = app.dialogs().unwrap();
        open(&mut app);
        set(&app, &ctx, "r", json!(20));
        host::pump(&mut app, &ctx);
        assert_eq!(fill_hex(&app, source), "#b38080");

        app.run("document.activate", json!({"index": 1})).unwrap();
        app.session.begin_interaction("Change fill").unwrap();
        app.session.preview("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
        dialogs.with(|host| host.cancel_by_id(&ctx, id));
        host::pump(&mut app, &ctx);
        assert_eq!(fill_hex(&app, destination), "#00ff00", "cancelling the old dialog leaves the new edit intact");
        assert!(app.session.in_interaction());
    }

    /// With its preview turned off, OK leaves an edit that began in the same document since then in place and keeps
    /// the dialog open.
    #[test]
    fn color_adjustment_ok_leaves_a_later_edit_in_its_document_intact() {
        let (mut app, ctx, [source, _]) = two_documents("#808080");
        let id = dialog_id(KIND);
        let dialogs = app.dialogs().unwrap();
        open(&mut app);
        set(&app, &ctx, "r", json!(20));
        host::pump(&mut app, &ctx);
        assert_eq!(fill_hex(&app, source), "#b38080");
        set(&app, &ctx, "preview", json!(false));
        host::pump(&mut app, &ctx);
        assert_eq!(fill_hex(&app, source), "#808080", "turning Preview off rolls the preview back");

        app.session.begin_interaction("Change fill").unwrap();
        app.session.preview("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        confirm(&mut app, &ctx);
        assert!(matches!(dialogs.with(|h| h.held_state(id)), Some(HeldOk::Refused(_))));
        assert_eq!(fill_hex(&app, source), "#00ff00", "the later edit keeps its color");
        assert!(app.session.in_interaction());
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    }

    #[test]
    fn previews_live_and_commits_one_undo_step() {
        let (mut app, ctx) = app();
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
        app.run("paint.setFill", json!({"color": "#808080"})).unwrap();
        let undo = app.session.doc().unwrap().history.undo.len();
        open(&mut app);
        assert!(app.dialogs().unwrap().with(|host| host.is_open::<HostedParamDialog>()));
        set(&app, &ctx, "r", json!(20));
        host::pump(&mut app, &ctx);
        assert!(app.session.in_interaction(), "the preview runs");
        assert_eq!(fill_hex(&app, id), "#b38080", "previewed on the canvas");
        // A field set from outside previews on the next frame.
        set(&app, &ctx, "r", json!(40));
        host::pump(&mut app, &ctx);
        assert_eq!(fill_hex(&app, id), "#e68080");
        // Cancel rolls the preview back.
        app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, dialog_id(KIND)));
        host::pump(&mut app, &ctx);
        assert_eq!(fill_hex(&app, id), "#808080");
        // OK keeps it as one undo step.
        open(&mut app);
        set(&app, &ctx, "mode", json!("cmyk"));
        set(&app, &ctx, "k", json!(-50));
        host::pump(&mut app, &ctx);
        confirm(&mut app, &ctx);
        assert!(!app.session.in_interaction());
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1);
        // The CMYK profile gives #808080 less than 50% black next to its other inks, so taking 50% black away
        // leaves the gray of those inks.
        assert_eq!(fill_hex(&app, id), "#8a8a8a");
    }
}
