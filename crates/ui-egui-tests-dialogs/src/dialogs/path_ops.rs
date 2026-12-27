use serde_json::json;

mod preview_document_tests {
    use super::*;
    use crate::dialogs::tests::{app, confirm, frame, set};

    #[test]
    fn offset_path_skips_the_other_drawings_artwork() {
        let mut app = app();
        app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 100, "height": 60})).unwrap();
        app.run("select.all", json!({})).unwrap();
        crate::menus::invoke(&mut app, "object.path.offsetPath", json!({}));
        set(&mut app, "offset", json!(12.0));
        set(&mut app, "preview", json!(true));
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 140, "y": 30, "width": 80, "height": 100})).unwrap();
        app.run("select.all", json!({})).unwrap();
        let other = app.session.doc().unwrap().doc.clone();

        frame(&mut app, vec![]);

        assert!(app.session.doc().unwrap().doc == other, "Offset Path preview leaves the other drawing unchanged");
        assert!(!confirm(&mut app));
        app.run("document.activate", json!({"index": 0})).unwrap();
        assert!(confirm(&mut app));
        assert_eq!(app.session.doc().unwrap().doc.layers[0].children().unwrap().len(), 2);
    }
}
