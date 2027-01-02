use super::super::{save_symbol_library, tests_export};
use serde_json::json;

#[test]
fn save_library_waits_for_the_drawing_that_opened_it() {
    let (mut app, written) = tests_export::app(1);
    app.run("symbol.new", json!({"name": "Source Mark"})).unwrap();
    save_symbol_library::open(&mut app, vec!["Source Mark".into()]).unwrap();
    tests_export::set(&mut app, "saveTo", json!("file"));
    tests_export::set(&mut app, "name", json!("Marks"));
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.ellipse", json!({"x": 5, "y": 5, "width": 10, "height": 10})).unwrap();
    app.run("symbol.new", json!({"name": "Other Mark"})).unwrap();
    let error = tests_export::try_confirm(&mut app).expect_err("Save Library must refuse the other drawing");
    assert!(error.contains("original drawing"), "{error}");
    assert!(written.borrow().is_empty());
    assert_eq!(tests_export::fields(&app)["name"], "Marks");
    app.run("document.activate", json!({"index": 0})).unwrap();
    tests_export::try_confirm(&mut app).unwrap();
    assert_eq!(written.borrow().len(), 1);
}

#[test]
fn save_library_starts_with_every_part_of_a_document_name_with_a_dot() {
    let (mut app, _) = tests_export::app(1);
    app.run("symbol.new", json!({"name": "Mark"})).unwrap();
    for (title, name) in [("project.v2", "project.v2"), ("Poster.svg", "Poster")] {
        std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc).title = title.into();
        save_symbol_library::open(&mut app, vec!["Mark".into()]).unwrap();
        assert_eq!(tests_export::fields(&app)["name"], name, "{title}");
    }
}

#[test]
fn reopening_save_library_uses_the_new_drawings_draft() {
    let (mut app, written) = tests_export::app(1);
    app.run("symbol.new", json!({"name": "Source Mark"})).unwrap();
    save_symbol_library::open(&mut app, vec!["Source Mark".into()]).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.ellipse", json!({"x": 5, "y": 5, "width": 10, "height": 10})).unwrap();
    app.run("symbol.new", json!({"name": "Other Mark"})).unwrap();
    save_symbol_library::open(&mut app, vec!["Other Mark".into()]).unwrap();
    tests_export::set(&mut app, "saveTo", json!("file"));
    tests_export::set(&mut app, "name", json!("Other Marks"));
    tests_export::try_confirm(&mut app).unwrap();
    let output = written.borrow();
    assert_eq!(output.len(), 1);
    assert!(output[0].0.contains("Other Marks"));
}

#[test]
fn an_old_save_library_approval_cannot_export_definitions_restored_by_revert() {
    let (mut app, written) = tests_export::app(1);
    app.services.read = Some(Box::new(|path: &str| std::fs::read(path).map_err(|error| error.to_string())));
    let output = written.clone();
    app.services.write = Some(Box::new(move |path: &str, bytes: &[u8]| {
        if path.ends_with(".vectorcraft") {
            std::fs::write(path, bytes).map_err(|error| error.to_string())
        } else {
            output.borrow_mut().push((path.to_string(), bytes.to_vec()));
            Ok(())
        }
    }));
    let id = app.session.active().unwrap().selection.objects[0];
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    app.run("graphicStyle.new", json!({"name": "Mark", "id": id.0})).unwrap();
    let saved_fill = app.session.active().unwrap().doc.graphic_style("Mark").unwrap().appearance.fill_paint();
    let temp = vectorcraft_testkit::TempDir::new("save-library-revert");
    let file = temp.join("library-source.vectorcraft");
    app.run("file.saveAs", json!({"path": file})).unwrap();
    assert!(file.is_file());
    let state = app.session.active().unwrap();
    let (uid, reverts) = (state.uid, state.reverts);
    app.run("paint.setFill", json!({"color": "#00ff00"})).unwrap();
    app.run("graphicStyle.redefine", json!({"name": "Mark", "id": id.0})).unwrap();
    assert_ne!(app.session.active().unwrap().doc.graphic_style("Mark").unwrap().appearance.fill_paint(), saved_fill);
    super::super::save_style_library::open(&mut app, vec!["Mark".into()]).unwrap();
    tests_export::set(&mut app, "saveTo", json!("file"));
    tests_export::set(&mut app, "selectedOnly", json!(true));
    tests_export::set(&mut app, "name", json!("Draft Marks"));

    app.run("file.revert", json!({"confirmed": true})).unwrap();
    let state = app.session.active().unwrap();
    assert_eq!((state.uid, state.reverts), (uid, reverts + 1));
    assert_eq!(state.doc.graphic_style("Mark").unwrap().appearance.fill_paint(), saved_fill);
    let undo = state.history.undo.len();
    assert!(tests_export::try_confirm(&mut app).is_err(), "old approval must not export the restored library");
    assert!(written.borrow().is_empty(), "no output is written for the retired draft");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    assert_eq!(tests_export::fields(&app)["name"], "Draft Marks", "refusal preserves the user's draft");

    tests_export::cancel(&mut app);
    super::super::save_style_library::open(&mut app, vec!["Mark".into()]).unwrap();
    tests_export::set(&mut app, "saveTo", json!("file"));
    tests_export::set(&mut app, "selectedOnly", json!(true));
    tests_export::set(&mut app, "name", json!("Restored Marks"));
    tests_export::try_confirm(&mut app).unwrap();
    let output = written.borrow();
    assert_eq!(output.len(), 1);
    let text = std::str::from_utf8(&output[0].1).unwrap();
    let library = vectorcraft_doc::style_libs::read(text, "Restored Marks").unwrap();
    assert_eq!(library.style("Mark").unwrap().appearance.fill_paint(), saved_fill, "fresh approval exports the restored definition");
}
