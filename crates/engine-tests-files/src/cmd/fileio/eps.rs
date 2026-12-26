use serde_json::json;
use vectorcraft_engine::Session;

mod tests {
    use super::*;

    #[test]
    fn reopening_an_editable_eps_keeps_the_editing_copy_on_save() {
        let scratch = vectorcraft_testkit::TempDir::new("editable-eps");
        let path = scratch.join("area.eps").to_string_lossy().into_owned();
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 180, "height": 120})).unwrap();
        session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 80, "height": 60})).unwrap();
        session.execute("file.saveAs", &json!({"path": path, "options": {"editableEps": true, "previewFormat": "none"}})).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(vectorcraft_eps::has_editable_eps_data(&bytes));
        let crlf = String::from_utf8(bytes).unwrap().replace('\n', "\r\n");
        std::fs::write(&path, crlf).unwrap();

        let mut session = Session::new();
        let opened = session.execute("document.open", &json!({"path": path})).unwrap();
        assert_eq!(opened["restored"], true);
        session.execute("shape.rectangle", &json!({"x": 110, "y": 10, "width": 40, "height": 60})).unwrap();
        session.execute("document.save", &json!({})).unwrap();
        assert!(vectorcraft_eps::has_editable_eps_data(&std::fs::read(&path).unwrap()));
    }
}
