use egui::vec2;
use serde_json::{Value, json};
use vectorcraft_brush::{BrushKind, Variation};
use vectorcraft_doc::NodeId;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::brush_options::*;

mod brush_keycolor_modal_repro;
mod document_tests {
    use super::*;
    use crate::dialogs::tests_export;

    #[test]
    fn brush_options_does_not_rename_the_other_drawings_brush() {
        let (mut app, _) = tests_export::app(1);
        open(&mut app, Some("Diamonds")).unwrap();
        tests_export::set(&mut app, "name", json!("Source diamonds"));
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        let previous = app.run("brush.get", json!({"name": "Diamonds"})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        let error = tests_export::try_confirm(&mut app).expect_err("Brush Options must refuse the other drawing");
        assert!(error.contains("original drawing"), "{error}");
        assert_eq!(app.run("brush.get", json!({"name": "Diamonds"})).unwrap(), previous);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert_eq!(tests_export::fields(&app)["name"], "Source diamonds");
        app.run("document.activate", json!({"index": 0})).unwrap();
        tests_export::try_confirm(&mut app).unwrap();
        assert_eq!(app.run("brush.get", json!({"name": "Source diamonds"})).unwrap()["name"], "Source diamonds");
    }
}

mod tests;
