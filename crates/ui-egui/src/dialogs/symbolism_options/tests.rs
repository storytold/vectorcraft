use serde_json::{Value, json};

use super::super::tests_rectangular_grid::{set_of, try_confirm};
use super::*;
use crate::VectorcraftApp;
use vectorcraft_engine::Session;

fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app
}

/// A symbol set of eight instances in a row, and its geometric width.
fn sprayed(app: &mut VectorcraftApp) -> u64 {
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap();
    app.run("symbol.new", json!({"name": "Dot"})).unwrap();
    app.run("select.set", json!({"ids": []})).unwrap();
    let points: Vec<Value> = (0..8).map(|i| json!([40.0 + 40.0 * f64::from(i), 150.0])).collect();
    app.run("symbol.spray", json!({"name": "Dot", "points": points, "radius": 4})).unwrap()["id"].as_u64().unwrap()
}

fn width(app: &VectorcraftApp, set: u64) -> f64 {
    let st = app.session.active().unwrap();
    st.doc.node(vectorcraft_doc::NodeId(set)).and_then(|n| n.geometric_bounds()).map(|b| b.width()).unwrap()
}

fn undo(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// A new Symbol Set Density spaces the instances of the selected symbol set, as one undo step;
/// the same density adds none, and a value `tool.setOption` refuses changes no density.
#[test]
fn ok_gives_a_new_density_to_the_selected_symbol_set() {
    let mut app = app();
    let set = sprayed(&mut app);
    let (was, steps) = (width(&app, set), undo(&app));
    // The same density: the set stays as it is.
    open(&mut app, "symbolSprayer");
    try_confirm(&mut app, KIND).unwrap();
    assert_eq!((width(&app, set), undo(&app)), (was, steps));
    // A value the options refuse keeps the dialog open and changes neither the set nor the options.
    open(&mut app, "symbolSprayer");
    set_of(&mut app, KIND, "density", json!(9)).unwrap();
    set_of(&mut app, KIND, "diameter", json!(1)).unwrap();
    assert!(try_confirm(&mut app, KIND).is_err());
    assert_eq!((width(&app, set), undo(&app)), (was, steps));
    assert_eq!(app.session.tool_options_of("symbolSizer")["density"].as_f64(), Some(5.0));
    // A row refuses a value of the wrong kind at the row.
    assert!(set_of(&mut app, KIND, "method", json!("smooth")).is_err());
    // A higher density packs the set closer, as one undo step.
    set_of(&mut app, KIND, "diameter", json!(80)).unwrap();
    try_confirm(&mut app, KIND).unwrap();
    assert!(width(&app, set) < was * 0.8, "{} of {was}", width(&app, set));
    assert_eq!(undo(&app), steps + 1);
    assert_eq!(app.session.tool_options_of("symbolSizer")["density"].as_f64(), Some(9.0));
    // Without a set selected only the option changes.
    app.run("select.set", json!({"ids": []})).unwrap();
    let (was, steps) = (width(&app, set), undo(&app));
    open(&mut app, "symbolSprayer");
    set_of(&mut app, KIND, "density", json!(2)).unwrap();
    try_confirm(&mut app, KIND).unwrap();
    assert_eq!((width(&app, set), undo(&app)), (was, steps));
    assert_eq!(app.session.tool_options_of("symbolSizer")["density"].as_f64(), Some(2.0));
}

/// A locked symbol set in the selection keeps its spacing, and OK still sets the options.
#[test]
fn density_draft_waits_for_the_drawing_with_its_selected_symbol_set() {
    let mut app = app();
    let first = sprayed(&mut app);
    let first_width = width(&app, first);
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let second = sprayed(&mut app);
    let (second_width, second_undo) = (width(&app, second), undo(&app));
    app.run("document.activate", json!({"index": 0})).unwrap();
    open(&mut app, "symbolSprayer");
    set_of(&mut app, KIND, "density", json!(9)).unwrap();
    app.run("document.activate", json!({"index": 1})).unwrap();
    let error = try_confirm(&mut app, KIND).expect_err("the density draft belongs to the other drawing");
    assert!(error.contains("original drawing"), "{error}");
    assert_eq!((width(&app, second), undo(&app)), (second_width, second_undo));

    app.run("document.activate", json!({"index": 0})).unwrap();
    try_confirm(&mut app, KIND).unwrap();
    assert!(width(&app, first) < first_width);
}

#[test]
fn density_draft_keeps_the_symbol_set_that_was_selected_at_open() {
    let mut app = app();
    let first = sprayed(&mut app);
    let first_width = width(&app, first);
    app.run("select.set", json!({"ids": []})).unwrap();
    let second = app.run("symbol.spray", json!({"name": "Dot", "points": [[40, 200], [120, 200]], "radius": 4})).unwrap()["id"].as_u64().unwrap();
    let second_width = width(&app, second);
    app.run("select.set", json!({"ids": [first]})).unwrap();
    open(&mut app, "symbolSprayer");
    set_of(&mut app, KIND, "density", json!(9)).unwrap();
    app.run("select.set", json!({"ids": [second]})).unwrap();
    try_confirm(&mut app, KIND).unwrap();
    assert!(width(&app, first) < first_width);
    assert_eq!(width(&app, second), second_width);
}

#[test]
fn density_draft_does_not_change_a_symbol_set_that_reuses_an_undone_id() {
    let mut app = app();
    let original = sprayed(&mut app);
    open(&mut app, "symbolSprayer");
    set_of(&mut app, KIND, "density", json!(9)).unwrap();
    app.run("edit.undo", json!({})).unwrap();
    assert!(app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(original)).is_none());
    let points: Vec<Value> = (0..8).map(|i| json!([50.0 + 35.0 * f64::from(i), 100.0])).collect();
    let new = app.run("symbol.spray", json!({"name": "Dot", "points": points, "radius": 4})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(new, original, "Undo restored the allocation counter");
    let (original_width, steps) = (width(&app, new), undo(&app));

    try_confirm(&mut app, KIND).unwrap();
    assert_eq!((width(&app, new), undo(&app)), (original_width, steps));
    assert_eq!(app.session.tool_options_of("symbolSizer")["density"].as_f64(), Some(9.0));
}

#[test]
fn ok_sets_the_options_with_a_locked_symbol_set_selected() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap();
    app.run("symbol.new", json!({"name": "Dot"})).unwrap();
    app.run("select.set", json!({"ids": []})).unwrap();
    let set = app.run("symbol.spray", json!({"name": "Dot", "points": [[40, 150], [120, 150]], "radius": 4})).unwrap()["id"].as_u64().unwrap();
    app.run("object.lock", json!({})).unwrap();
    app.session.select(|_, sel| sel.set([vectorcraft_doc::NodeId(set)])).unwrap();
    let steps = undo(&app);
    open(&mut app, "symbolSprayer");
    set_of(&mut app, KIND, "density", json!(9)).unwrap();
    set_of(&mut app, KIND, "diameter", json!(30)).unwrap();
    try_confirm(&mut app, KIND).unwrap();
    assert_eq!(undo(&app), steps);
    let o = app.session.tool_options_of("symbolSizer");
    assert_eq!((o["density"].as_f64(), o["diameter"].as_f64()), (Some(9.0), Some(30.0)));
}
