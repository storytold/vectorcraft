use craft::automation::actions::ActionList;

use super::tests_support::*;
use super::*;

/// Each built-in action plays on a selection it applies to (text for Outline Text, two
/// overlapping rectangles otherwise) and edits the drawing, so its commands and their
/// parameters are ones the engine accepts.
#[test]
fn built_in_actions_play_and_edit_the_drawing() {
    for (idx, a) in default_sets().actions.iter().enumerate() {
        let mut app = new_app();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let ids: Vec<Value> = if a.steps.iter().any(|s| s.command.starts_with("type.")) {
            vec![app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab"})).unwrap()["id"].clone()]
        } else {
            [10, 30].iter().map(|x| app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 40, "height": 40})).unwrap()["id"].clone()).collect()
        };
        app.run("select.set", json!({ "ids": ids })).unwrap();
        app.ui.actions = default_list();
        let before = undo_steps(&app);
        play(&mut app, 0, idx).unwrap_or_else(|e| panic!("{}: {e}", a.name));
        assert!(undo_steps(&app) > before, "{} edits the drawing", a.name);
    }
}

/// The built-in Delete Unused Panel Items deletes the unused swatches, brushes, symbols and graphic
/// styles in one undo step, and played again records none.
#[test]
fn the_built_in_delete_unused_is_one_undo_step() {
    let mut app = new_app();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.ui.actions = default_list();
    let idx = default_sets().actions.iter().position(|a| a.name == "Delete Unused Panel Items").unwrap();
    let has_orange = |app: &VectorcraftApp| app.session.doc().unwrap().doc.swatches_iter().any(|w| w.name == "Orange");
    assert!(has_orange(&app));
    let before = undo_steps(&app);
    play(&mut app, 0, idx).unwrap();
    assert!(!has_orange(&app));
    assert_eq!(undo_steps(&app), before + 1);
    play(&mut app, 0, idx).unwrap();
    assert_eq!(undo_steps(&app), before + 1, "nothing unused is left");
}

/// The built-in Reflect Horizontal reflects a rotated object across its bounding box's own axis,
/// as the Reflect dialog does, so the box keeps its angle; a saved step without a basis, recorded
/// before Reflect followed the box, still reflects across the page's axis.
#[test]
fn the_built_in_reflect_follows_the_turned_box() {
    let mut app = new_app();
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let id =
        vectorcraft_doc::NodeId(app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    app.run("object.rotate", json!({"angle": 30})).unwrap();
    let angle = |app: &VectorcraftApp| app.session.active().unwrap().doc.bbox_angle(&[id]);
    let reflect = default_sets().actions.iter().position(|a| a.name == "Reflect Horizontal").unwrap();
    app.ui.actions = default_list();
    play(&mut app, 0, reflect).unwrap();
    assert!((angle(&app) - 30.0).abs() < 1e-6, "{}", angle(&app));
    app.ui.actions = ActionList::new();
    push_set(&mut app, "Old", vec![action("Reflect", &[("object.reflect", json!({"axis": "vertical"}))])]);
    play(&mut app, 0, 0).unwrap();
    assert!((angle(&app) + 30.0).abs() < 1e-6, "{}", angle(&app));
}
