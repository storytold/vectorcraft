use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog};
use serde_json::Value;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::new_brush::*;

mod tests {
    use craft::ui::dialog::StackDialog;
    use serde_json::json;
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    use super::*;

    fn app() -> VectorcraftApp {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        app
    }

    fn library(app: &mut VectorcraftApp) -> Vec<(String, String)> {
        crate::panels::brushes::brushes(app).0
    }

    fn undo_steps(app: &VectorcraftApp) -> usize {
        app.session.active().unwrap().history.undo.len()
    }

    /// The values of the open hosted dialog.
    fn open_fields(app: &VectorcraftApp) -> DialogFields {
        app.dialogs().unwrap().with(|h| h.get::<HostedParamDialog>().expect("a hosted dialog is open").fields().clone())
    }

    fn is_open(app: &VectorcraftApp) -> bool {
        app.dialogs().unwrap().with(|h| h.get::<HostedParamDialog>().is_some())
    }

    /// Sets `values` on the open hosted dialog, presses OK, then runs the held-dialog pump and a frame,
    /// which closes the dialog the answer was for.
    fn press_ok(app: &mut VectorcraftApp, values: Value) {
        let ctx = app.ui_ctx().clone().unwrap();
        let host = app.dialogs().unwrap();
        let id = host.with(|h| {
            let id = h.get::<HostedParamDialog>().expect("a hosted dialog is open").id();
            for (key, value) in values.as_object().unwrap() {
                h.set_json_field(&ctx, id, key, value.clone()).unwrap();
            }
            // A held OK files its answer here (`false`): the first frame runs it, the second closes the dialog.
            h.confirm_by_id(&ctx, id);
            id
        });
        for _ in 0..2 {
            crate::testing::app_frame(app, &ctx, Default::default());
        }
        assert!(host.with(|h| h.open_dialogs().iter().all(|d| d.id != id)), "OK closed the dialog");
    }

    /// OK opens the chosen type's Brush Options for a new brush, named New <Type> Brush; their OK
    /// makes the brush with the name and values set, from the selected art, in one undo step.
    #[test]
    fn ok_opens_the_types_brush_options_and_their_ok_makes_the_brush() {
        let mut app = app();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
        let (before, steps) = (library(&mut app), undo_steps(&app));
        app.run("ui.newBrush", json!({})).unwrap();
        press_ok(&mut app, json!({"type": "scatter"}));
        let d = open_fields(&app);
        assert_eq!((d.text("__type"), d.text("name")), (Some("scatter"), Some("New Scatter Brush")));
        assert!(matches!(d.get("__def"), Some(FieldValue::Json(def)) if def["art"].is_object()), "the selected art, for the preview");
        assert_eq!(library(&mut app), before, "no brush until OK");
        // The name is trimmed, and a name another brush has gets a number, as `brush.new` gives it.
        press_ok(&mut app, json!({"name": " Dots ", "sizeMin": 40, "spacingMin": 150}));
        assert!(!is_open(&app));
        assert_eq!(library(&mut app)[before.len()..], [("Dots 2".to_string(), "scatter".to_string())]);
        let def = app.run("brush.get", json!({"name": "Dots 2"})).unwrap();
        assert_eq!((&def["size"][0], &def["spacing"][0]), (&json!(40.0), &json!(150.0)));
        assert!(def["art"].is_object(), "{def}");
        assert_eq!(undo_steps(&app), steps + 1);
        // A Calligraphic brush, with no art.
        app.run("ui.newBrush", json!({})).unwrap();
        press_ok(&mut app, json!({"type": "calligraphic"}));
        assert_eq!(open_fields(&app).text("name"), Some("New Calligraphic Brush"));
        press_ok(&mut app, json!({"size": 9}));
        let def = app.run("brush.get", json!({"name": "New Calligraphic Brush"})).unwrap();
        assert_eq!((&def["type"], &def["size"]), (&json!("calligraphic"), &json!(9.0)));
    }

    /// OK of a new Pattern brush whose corner tile was chosen in the menu makes the brush with that tile.
    #[test]
    fn a_new_pattern_brush_takes_the_tile_chosen_in_its_options() {
        let mut app = app();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
        let before = library(&mut app).len();
        app.run("ui.newBrush", json!({})).unwrap();
        press_ok(&mut app, json!({"type": "pattern"}));
        press_ok(&mut app, json!({"outerCornerTile": "none", "scale": 50}));
        assert!(!is_open(&app), "{}", app.ui.status);
        assert_eq!(library(&mut app)[before..], [("New Pattern Brush".to_string(), "pattern".to_string())]);
        let def = app.run("brush.get", json!({"name": "New Pattern Brush"})).unwrap();
        assert_eq!((&def["scale"], def.get("outer_corner")), (&json!(50.0), None));
        assert!(def["side"].is_object(), "{def}");
    }

    #[test]
    fn the_new_brush_type_chooser_waits_for_its_source_drawing() {
        let mut app = app();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
        app.run("ui.newBrush", json!({})).unwrap();
        let ctx = app.ui_ctx().clone().unwrap();
        let id = craft::ui::dialog::dialog_id(KIND);
        app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, id, "type", json!("scatter"))).unwrap();
        app.run("file.new", json!({"width": 500, "height": 400})).unwrap();
        app.run("shape.ellipse", json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();

        let error = super::super::tests_export::try_confirm(&mut app).expect_err("cannot take another drawing's artwork");
        assert!(error.contains("original drawing"), "{error}");
        assert_eq!(open_fields(&app).text("type"), Some("scatter"));
        app.run("document.activate", json!({"index": 0})).unwrap();
        press_ok(&mut app, json!({}));
        assert_eq!(open_fields(&app).text("__type"), Some("scatter"));
    }

    #[test]
    fn the_type_chooser_and_brush_options_require_a_new_opening_after_revert() {
        for in_options in [false, true] {
            let dir = vectorcraft_testkit::TempDir::new("new-brush-revert");
            let mut app = app();
            app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
            app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
            let saved = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap()["id"].clone();
            app.run("file.saveAs", json!({"path": dir.join("Saved.vectorcraft")})).unwrap();
            app.run("shape.ellipse", json!({"x": 10, "y": 60, "width": 60, "height": 40})).unwrap();
            app.run("ui.newBrush", json!({})).unwrap();
            if in_options {
                press_ok(&mut app, json!({"type": "art"}));
                assert_eq!(open_fields(&app).text("__type"), Some("art"));
            }
            let source = app.session.active().unwrap();
            let (uid, reverts) = (source.uid, source.reverts);
            app.run("file.revert", json!({"confirmed": true})).unwrap();
            app.run("select.set", json!({"ids": [saved]})).unwrap();
            let restored = app.session.active().unwrap();
            assert_eq!((restored.uid, restored.reverts), (uid, reverts + 1));
            let before = (library(&mut app), undo_steps(&app));
            let error = super::super::tests_export::try_confirm(&mut app).expect_err("an old brush approval is refused");
            assert_eq!(error, "The document was reverted. Reopen this dialog to continue.");
            assert_eq!((library(&mut app), undo_steps(&app)), before);
        }
    }

    /// The new brush takes the art its Brush Options opened with: changing or clearing the
    /// selection while the dialog is open does not change the art, and OK still makes the brush.
    #[test]
    fn ok_makes_the_brush_from_the_art_the_dialog_opened_with() {
        for (ty, key) in [("scatter", "art"), ("art", "art"), ("pattern", "side")] {
            for change in ["select.set", "select.none"] {
                let mut app = app();
                app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
                app.run("ui.newBrush", json!({})).unwrap();
                press_ok(&mut app, json!({"type": ty}));
                let Some(FieldValue::Json(def)) = open_fields(&app).get("__def").cloned() else { panic!("{ty}: no definition") };
                let captured = def[key].clone();
                assert!(captured.is_object(), "{ty}");
                if change == "select.set" {
                    app.run("shape.ellipse", json!({"x": 100, "y": 50, "width": 120, "height": 90})).unwrap();
                } else {
                    app.run("select.none", json!({})).unwrap();
                }
                press_ok(&mut app, json!({}));
                assert!(!is_open(&app), "{ty} after {change}");
                let name = format!("New {}{} Brush", ty[..1].to_uppercase(), &ty[1..]);
                let def = app.run("brush.get", json!({ "name": name })).unwrap();
                assert_eq!(def[key], captured, "{ty} after {change}");
            }
        }
    }
}
