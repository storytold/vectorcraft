use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::panels::doc_info::*;

mod tests {
    use super::*;

    /// Objects rows the panel paints with Selection Only `on`, the Objects category shown.
    fn objects_panel(app: &mut VectorcraftApp, on: bool) -> String {
        app.ui.doc_info.selection_only = on;
        app.ui.doc_info.category = "objects".to_string();
        crate::tests_labels::painted_text(app, show)
    }

    /// With Selection Only off, Objects counts every object in the document.
    #[test]
    fn test_doc_info_counts_entire_document() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 20})).unwrap();
        app.session.execute("shape.rectangle", &json!({"x": 80, "y": 10, "width": 30, "height": 20})).unwrap();
        app.session.execute("text.create", &json!({"x": 10, "y": 80, "text": "Hi"})).unwrap();
        app.session.execute("select.none", &json!({})).unwrap();
        let text = objects_panel(&mut app, false);
        assert!(text.contains("Paths\n2\n") && text.contains("Text Objects\n1\n"), "{text}");
        assert!(!text.contains("(No artwork selected)"), "{text}");
    }

    /// Selection Only counts the selected object and what it holds, and an empty selection says so.
    #[test]
    fn test_doc_info_selection_only_toggles_and_filters_counts() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let path = app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 20})).unwrap()["id"].clone();
        let text_id = app.session.execute("text.create", &json!({"x": 10, "y": 80, "text": "Hi"})).unwrap()["id"].clone();
        app.session.execute("select.set", &json!({"ids": [text_id]})).unwrap();
        let text = objects_panel(&mut app, true);
        assert!(text.contains("Text Objects\n1\n") && !text.contains("Paths\n"), "the selected type only: {text}");
        app.session.execute("select.set", &json!({"ids": [path]})).unwrap();
        let path_only = objects_panel(&mut app, true);
        assert!(path_only.contains("Paths\n1\n") && !path_only.contains("Text Objects\n"), "the selected path only: {path_only}");
        app.session.execute("select.none", &json!({})).unwrap();
        let empty = objects_panel(&mut app, true);
        assert!(empty.contains("(No artwork selected)") && !empty.contains("Paths\n") && !empty.contains("Text Objects\n"), "{empty}");
    }

    /// With Selection Only on, an artboard the Artboard tool has selected still shows under
    /// Document when no artwork is selected, and the empty-state message speaks of artwork only.
    #[test]
    fn test_doc_info_selection_only_keeps_selected_artboard() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        app.session.execute("artboard.new", &json!({"x": 150, "y": 40, "width": 60, "height": 80})).unwrap();
        app.session.execute("artboard.setProps", &json!({"index": 1, "name": "Back"})).unwrap();
        app.session.execute("select.none", &json!({})).unwrap();
        app.select_tool("artboard");
        app.session.set_tool_option("selected", &json!([1]));
        app.ui.doc_info.selection_only = true;
        app.ui.doc_info.category = "document".to_string();
        let text = crate::tests_labels::painted_text(&mut app, show);
        assert!(text.contains("Back"), "the selected artboard: {text}");
        assert!(!text.contains("(No selection)"), "no generic empty state: {text}");
        assert!(text.contains("(No artwork selected)"), "{text}");
    }
}
