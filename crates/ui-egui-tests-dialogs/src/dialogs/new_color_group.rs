use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::new_color_group::*;

mod tests {
    use craft::ui::dialog::dialog_id;
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    use super::*;

    #[test]
    fn a_color_group_draft_cannot_change_the_drawing_restored_by_revert() {
        for swatches in [vec!["Saved Ink".to_owned()], Vec::new()] {
            let dir = vectorcraft_testkit::TempDir::new("new-color-group-revert");
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
            app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
            app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].clone();
            app.run("paint.setFill", json!({"ids": [id], "color": "#123456"})).unwrap();
            app.run("swatch.new", json!({"name": "Saved Ink", "color": "#446688"})).unwrap();
            app.run("file.saveAs", json!({"path": dir.join("Saved.vectorcraft")})).unwrap();
            app.run("paint.setFill", json!({"ids": [id], "color": "#abcdef"})).unwrap();
            app.run("select.set", json!({"ids": [id]})).unwrap();
            let before = app.session.active().unwrap();
            let (uid, reverts) = (before.uid, before.reverts);
            open(&mut app, swatches).unwrap();
            app.run("file.revert", json!({"confirmed": true})).unwrap();
            app.run("select.set", json!({"ids": [id]})).unwrap();
            let loaded = app.session.active().unwrap();
            assert_eq!((loaded.uid, loaded.reverts), (uid, reverts + 1));
            let (saved, undo) = (loaded.doc.clone(), loaded.history.undo.len());
            let refused = crate::dialogs::tests_export::try_confirm(&mut app);
            let current = app.session.active().unwrap();
            assert_eq!(current.doc, saved);
            assert_eq!(current.history.undo.len(), undo);
            assert_eq!(refused.unwrap_err(), "The document was reverted. Reopen this dialog to continue.");
        }
    }

    #[test]
    fn color_group_does_not_convert_the_other_drawings_artwork() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        for color in ["#123456", "#446688"] {
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            let id = app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 25, "height": 25})).unwrap()["id"].clone();
            app.run("paint.setFill", json!({"ids": [id], "color": color})).unwrap();
            app.run("select.set", json!({"ids": [id]})).unwrap();
        }
        let activate = |app: &mut VectorcraftApp, index| app.run("document.activate", json!({"index": index})).unwrap();
        let other = app.session.active().unwrap().doc.clone();
        let undo = app.session.active().unwrap().history.undo.len();
        activate(&mut app, 0);
        open(&mut app, Vec::new()).unwrap();
        activate(&mut app, 1);

        let ctx = app.ui_ctx().clone().unwrap();
        let dialogs = app.dialogs().unwrap();
        let id = dialog_id(KIND);
        let confirm = |app: &mut VectorcraftApp| {
            dialogs.with(|host| host.confirm_by_id(&ctx, id));
            crate::dialogs::host::pump(app, &ctx);
            crate::testing::app_frame(app, &ctx, Default::default());
        };
        confirm(&mut app);
        let current = app.session.active().unwrap();
        assert_eq!(current.doc, other, "the other drawing keeps its swatches and process fills");
        assert_eq!(current.history.undo.len(), undo);

        activate(&mut app, 0);
        confirm(&mut app);
        assert!(app.session.active().unwrap().doc.swatch_groups.iter().any(|group| group.name == "Color Group"));
    }
}
