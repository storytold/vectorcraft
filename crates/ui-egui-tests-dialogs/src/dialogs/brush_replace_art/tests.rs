use serde_json::json;
use vectorcraft_doc::NodeId;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use super::super::brush_delete::tests::app;
use super::*;

include!("../../../../ui-egui/src/tests/support/dialogs/brush_replace_art/tests.rs");

#[test]
fn an_unused_brush_takes_the_art_without_asking() {
    let mut app = app();
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let bar = rect(&mut app, 10.0, 10.0, 40.0, 8.0);
    app.run("brush.new", json!({"type": "art", "name": "Bar", "ids": [bar]})).unwrap();
    let tall = rect(&mut app, 10.0, 40.0, 40.0, 20.0);
    replace(&mut app, "Bar", &[tall]);
    assert!(!asks(&app));
    assert!((art_height(&mut app, "Bar") - 20.0).abs() < 1e-6);
}

/// Art a used brush cannot take is refused before the question: no dialog, the reason in the status
/// bar, and the document and its undo history as they were.
#[test]
fn art_with_no_width_is_refused_before_it_asks() {
    let mut app = app();
    let _ = used_brush(&mut app);
    let flat = app.run("shape.line", json!({"x1": 50, "y1": 100, "x2": 50, "y2": 160})).unwrap()["id"].as_u64().unwrap();
    let st = app.session.active().unwrap();
    let (doc, steps) = (st.doc.clone(), st.history.undo.len());
    replace(&mut app, "Bar", &[flat]);
    assert!(!asks(&app), "nothing asks");
    assert!(app.ui.status.contains("the selected art has no width"), "{}", app.ui.status);
    let st = app.session.active().unwrap();
    assert!(st.interaction.is_none());
    assert_eq!(*st.doc, *doc);
    assert_eq!(st.history.undo.len(), steps);
}
