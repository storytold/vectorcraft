use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

mod tests {
    use super::*;

    /// Choosing a data set, or stepping to one with the arrows, shows a status message when no
    /// object is bound to a variable it has a value for, for example after Import Data Sets…
    /// defines new variables. With such an object bound, choosing a data set or stepping to one
    /// clears the message.
    #[test]
    fn a_data_set_with_nothing_bound_shows_a_status_message() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        let t = app.session.execute("text.create", &json!({"x": 10, "y": 40, "text": "x"})).unwrap()["id"].as_u64().unwrap();
        app.run("dataset.import", json!({"csv": "Name\nAnn\nBob\n"})).unwrap();
        let (a, b) = ("Data Set 1", "Data Set 2");
        let message = |row: &str| format!("nothing in data set {row} was applied: no object is bound to a variable it has a value for");
        app.run("dataset.select", json!({"name": a})).unwrap();
        assert_eq!(app.ui.status, message(a));
        app.run("dataset.next", json!({})).unwrap();
        assert_eq!(app.ui.status, message(b));
        app.run("dataset.prev", json!({})).unwrap();
        assert_eq!(app.ui.status, message(a));

        app.run("variable.bind", json!({"variable": "Name", "ids": [t]})).unwrap();
        app.run("dataset.select", json!({"name": b})).unwrap();
        assert_eq!(app.ui.status, "");
        // Stepping to a data set that applies clears the message as well.
        for step in ["dataset.next", "dataset.prev"] {
            app.run("variable.unbind", json!({"variable": "Name", "ids": [t]})).unwrap();
            app.run("dataset.select", json!({"name": a})).unwrap();
            assert_eq!(app.ui.status, message(a));
            app.run("variable.bind", json!({"variable": "Name", "ids": [t]})).unwrap();
            app.run(step, json!({})).unwrap();
            assert_eq!(app.ui.status, "", "{step}");
        }
    }
}
