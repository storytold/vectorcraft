use craft::ui::dialog::{StackDialog, dialog_id};
use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::object_mosaic::*;

mod tests {
    use super::*;
    use craft::ui::dialog::HeldOk;
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../../ui-egui/src/tests/support/dialogs/object_mosaic/tests.rs");

    /// An image narrower than 0.1 pt opens with a new width of 0.1 pt, which OK makes.
    #[test]
    fn a_tiny_image_opens_with_a_size_the_command_takes() {
        let mut app = app_with_image();
        app.run("object.scale", json!({"sx": 0.05, "sy": 100})).unwrap();
        open(&mut app, &json!({})).unwrap();
        assert_eq!(number_of(&mut app, "width"), 0.1);
        ok(&mut app);
        assert_eq!(mosaic(&app).map(|m| m.0), Some(0.1));
    }

    /// With Constrain Ratio on, a kept width of 0.1 pt over a 100 × 50 pt image sets a height of
    /// 0.05 pt, under the command's minimum: OK makes the 0.2 × 0.1 pt mosaic the command grows it to.
    #[test]
    fn a_constrained_size_under_the_minimum_grows_in_proportion() {
        let mut app = app_with_image();
        open(&mut app, &json!({})).unwrap();
        set(&mut app, "lock", json!(true)).unwrap();
        set(&mut app, "width", json!(0.1)).unwrap();
        assert_eq!(number_of(&mut app, "height"), 0.05, "height follows the width");
        ok(&mut app);
        assert_eq!(mosaic(&app).map(|m| (m.0, m.1)), Some((0.2, 0.1)));
    }

    /// A caller's params open the dialog with their values, and OK makes the mosaic they ask for.
    #[test]
    fn a_callers_params_open_the_dialog_with_their_values() {
        let mut app = app_with_image();
        let params = json!({"columns": 4, "rows": 2, "width": 200, "percentages": true, "constrain": "width", "gray": true});
        app.run("ui.paramDialog", json!({"command": COMMAND, "label": "Create Object Mosaic", "params": params})).unwrap();
        let f = fields(&mut app);
        assert_eq!(
            (&f["width"], &f["percentages"], &f["lock"], &f["constrain"], &f["gray"]),
            (&json!(200.0), &json!(true), &json!(true), &json!("width"), &json!(true))
        );
        ok(&mut app);
        assert_eq!(mosaic(&app), Some((200.0, 100.0, 8)));
        // Use Ratio given applies to the counts shown: 10 columns over 100 × 50 pt are 5 rows.
        select_image(&mut app);
        let params = json!({"columns": 10, "rows": 3, "useRatio": true});
        app.run("ui.paramDialog", json!({"command": COMMAND, "params": params})).unwrap();
        assert_eq!(number_of(&mut app, "rows"), 5.0);
        // A side Use Ratio names is the side the dialog keeps: 4 rows over 100 × 50 pt are 8 columns.
        let params = json!({"columns": 3, "rows": 4, "useRatio": "height"});
        app.run("ui.paramDialog", json!({"command": COMMAND, "params": params})).unwrap();
        let f = fields(&mut app);
        assert_eq!((&f["columns"], &f["rows"], &f["constrain"], &f["lock"]), (&json!(8.0), &json!(4.0), &json!("height"), &json!(false)));
        let ctx = crate::testing::ui_context();
        app.dialogs().unwrap().with(|host| host.cancel::<ObjectMosaicDialog>(&ctx));
        // Params the command refuses open nothing and say why.
        for (bad, key) in [(json!({"width": "abc"}), "width"), (json!({"constrain": "both"}), "constrain"), (json!({"widht": 200}), "widht")] {
            let e = app.run("ui.paramDialog", json!({"command": COMMAND, "params": bad})).unwrap_err();
            assert!(!is_open(&mut app), "{e}");
            assert!(e.contains(key), "{e}");
        }
    }

    /// `ui.dialog.set` refuses what the command refuses, and leaves the fields as they were.
    #[test]
    fn ui_dialog_set_refuses_what_the_command_refuses() {
        let mut app = app_with_image();
        open(&mut app, &json!({})).unwrap();
        let before = fields(&mut app);
        for (field, value) in [
            ("width", json!("abc")),
            ("width", json!(0.01)),
            ("percentages", json!("yes")),
            ("gray", json!(1)),
            ("lock", json!("yes")),
            ("constrain", json!("both")),
            ("columns", json!(0)),
        ] {
            assert!(set(&mut app, field, value.clone()).is_err(), "{field}: {value}");
            assert_eq!(fields(&mut app), before, "{field}: {value}");
        }
        // The side Constrain Ratio sets takes no input.
        set(&mut app, "lock", json!(true)).unwrap();
        let before = fields(&mut app);
        assert!(set(&mut app, "height", json!(80)).unwrap_err().contains("takes no input"));
        assert_eq!(fields(&mut app), before);
        // Null is false, as the command reads it.
        set(&mut app, "percentages", Value::Null).unwrap();
        assert_eq!(fields(&mut app)["percentages"], json!(false));
    }

    #[test]
    fn held_mosaic_does_not_delete_another_drawings_raster() {
        let mut app = app_with_image();
        open(&mut app, &json!({"columns": 2, "rows": 2, "deleteRaster": true})).unwrap();
        add_image(&mut app);
        let second = image_id(&app);
        let undo = app.session.active().unwrap().history.undo.len();
        ok(&mut app);
        assert_eq!(mosaic(&app), None);
        assert_eq!(image_id(&app), second);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(is_open(&mut app));

        app.run("document.activate", json!({"index": 0})).unwrap();
        ok(&mut app);
        assert_eq!(mosaic(&app), Some((100.0, 50.0, 4)));
        assert!(!is_open(&mut app));
    }

    #[test]
    fn held_mosaic_does_not_delete_a_raster_restored_by_revert() {
        let mut app = app_with_image();
        let source = image_id(&app);
        let dir = vectorcraft_testkit::TempDir::new("mosaic-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        app.run("object.move", json!({"dx": 10, "dy": 0})).unwrap();
        open(&mut app, &json!({"columns": 2, "rows": 2, "deleteRaster": true})).unwrap();
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        app.run("select.set", json!({"ids": [source]})).unwrap();

        let undo = app.session.active().unwrap().history.undo.len();
        ok(&mut app);
        assert_eq!(mosaic(&app), None);
        assert_eq!(image_id(&app), source);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(is_open(&mut app));

        open(&mut app, &json!({"columns": 2, "rows": 2, "deleteRaster": true})).unwrap();
        ok(&mut app);
        assert_eq!(mosaic(&app), Some((100.0, 50.0, 4)));
        assert!(!is_open(&mut app));
    }

    #[test]
    fn held_mosaic_does_not_delete_a_raster_created_after_undo() {
        let mut app = app_with_image();
        let source = image_id(&app);
        open(&mut app, &json!({"columns": 2, "rows": 2, "deleteRaster": true})).unwrap();

        app.run("edit.undo", json!({})).unwrap();
        assert!(app.session.active().unwrap().doc.node(NodeId(source)).is_none_or(|node| !matches!(node.kind, NodeKind::Image(_))));
        app.run("object.rasterize", json!({"ppi": 72})).unwrap();
        assert_eq!(image_id(&app), source, "the new raster repeats the same ID and pixels");
        let undo = app.session.active().unwrap().history.undo.len();
        ok(&mut app);
        assert_eq!(mosaic(&app), None, "the old approval cannot delete the new raster");
        assert_eq!(image_id(&app), source);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(is_open(&mut app));

        open(&mut app, &json!({"columns": 2, "rows": 2, "deleteRaster": true})).unwrap();
        ok(&mut app);
        assert_eq!(mosaic(&app), Some((100.0, 50.0, 4)));
        assert!(!is_open(&mut app));
    }
}
