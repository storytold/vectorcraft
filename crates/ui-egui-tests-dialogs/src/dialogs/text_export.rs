mod tests {
    use serde_json::json;

    use super::super::tests_export::{app_saving, frame, kind, set, try_confirm};

    #[test]
    fn selection_only_text_export_stays_on_the_opening_artwork() {
        for export_selection in [true, false] {
            let (mut app, written) = app_saving(1, |_| "/output/selection.txt".into());
            let first = app.run("text.create", json!({"x": 5, "y": 10, "text": "First text"})).unwrap()["id"].clone();
            let second = app.run("text.create", json!({"x": 5, "y": 25, "text": "Second text"})).unwrap()["id"].clone();
            app.run("select.set", json!({"ids": [first]})).unwrap();
            if export_selection {
                app.run("document.exportSelection", json!({})).unwrap();
                frame(&mut app);
            } else {
                app.run("file.exportAs", json!({"format": "txt"})).unwrap();
                try_confirm(&mut app).unwrap();
                set(&mut app, "selectionOnly", json!(true));
            }
            assert_eq!(kind(&app).as_deref(), Some("txtOptions"));

            app.run("select.set", json!({"ids": [second]})).unwrap();
            let why = try_confirm(&mut app).expect_err("the original selection is required");
            assert!(why.contains("original artwork"));
            assert_eq!(kind(&app).as_deref(), Some("txtOptions"));
            assert!(written.borrow().is_empty());

            app.run("select.set", json!({"ids": [first]})).unwrap();
            try_confirm(&mut app).unwrap();
            let output = written.borrow();
            assert_eq!(output.len(), 1);
            let contents = std::str::from_utf8(&output[0].1).unwrap();
            assert!(contents.contains("First text"));
            assert!(!contents.contains("Second text"));
        }
    }
}
