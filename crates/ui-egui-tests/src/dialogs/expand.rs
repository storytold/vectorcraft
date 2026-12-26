use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

mod tests {
    use super::*;
    use vectorcraft_engine::Session;

    include!("../../../ui-egui/src/tests/support/dialogs/expand/tests.rs");

    #[test]
    fn expand_is_dimmed_for_two_fills_but_not_for_a_plain_rectangle() {
        let mut app = app();
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 100, "height": 60})).unwrap();
        assert!(crate::menus::enabled(&app, "ui.expandDialog"), "a basic appearance");
        app.run("appearance.addFill", json!({})).unwrap();
        assert!(!crate::menus::enabled(&app, "ui.expandDialog"), "two fills");
        // Nothing selected: dimmed as before.
        app.run("select.none", json!({})).unwrap();
        assert!(!crate::menus::enabled(&app, "ui.expandDialog"));
    }

    /// One selected object with something to expand keeps Expand… available beside a plain path; type and a symbol
    /// instance have something for Object.
    #[test]
    fn expand_is_available_when_one_selected_object_has_something_to_expand() {
        let mut app = app();
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let path = plain_path(&mut app);
        assert!(!crate::menus::enabled(&app, "ui.expandDialog"), "the plain path alone");
        app.run("text.create", json!({"x": 20, "y": 150, "text": "Type"})).unwrap();
        let text = selected(&app);
        assert!(crate::menus::enabled(&app, "ui.expandDialog"), "type");
        app.run("select.set", json!({"ids": [path, text]})).unwrap();
        assert!(crate::menus::enabled(&app, "ui.expandDialog"), "the plain path and type");
        app.run("select.set", json!({"ids": [path]})).unwrap();
        app.run("symbol.new", json!({"name": "Plain"})).unwrap();
        assert!(crate::menus::enabled(&app, "ui.expandDialog"), "a symbol instance of the plain path");
    }
}
