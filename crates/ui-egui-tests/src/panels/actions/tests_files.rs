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

/// The built-in Reflect Horizontal reflects a rotated object across the page's axis, as the Reflect
/// dialog does. Its box turns the other way and its page bounds stay in place. A saved step without
/// a basis also reverses the angle. A saved step that names the box keeps its angle.
#[test]
fn the_built_in_reflect_follows_the_page() {
    let mut app = new_app();
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let id = vectorcraft_doc::NodeId(app.run("path.create", json!({"d": "M100 40 L200 40 L100 90 Z"})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    app.run("object.rotate", json!({"angle": 30})).unwrap();
    let angle = |app: &VectorcraftApp| app.session.active().unwrap().doc.bbox_angle(&[id]);
    let bounds = |app: &VectorcraftApp| {
        let rect = app.session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
        [rect.x0, rect.y0, rect.x1, rect.y1]
    };
    let before = bounds(&app);
    let reflect = default_sets().actions.iter().position(|a| a.name == "Reflect Horizontal").unwrap();
    app.ui.actions = default_list();
    play(&mut app, 0, reflect).unwrap();
    assert!((angle(&app) + 30.0).abs() < 1e-6, "{}", angle(&app));
    let after = bounds(&app);
    for (side, (a, b)) in ["left", "top", "right", "bottom"].into_iter().zip(before.into_iter().zip(after)) {
        assert!((a - b).abs() < 1e-6, "{side}: {before:?} became {after:?}");
    }
    let step = |params: Value| action("Reflect", &[("object.reflect", params)]);
    app.ui.actions = ActionList::new();
    push_set(&mut app, "Old", vec![step(json!({"axis": "vertical", "basis": "box"})), step(json!({"axis": "vertical"}))]);
    play(&mut app, 0, 0).unwrap();
    assert!((angle(&app) + 30.0).abs() < 1e-6, "along the box: {}", angle(&app));
    play(&mut app, 0, 1).unwrap();
    assert!((angle(&app) - 30.0).abs() < 1e-6, "without a basis: {}", angle(&app));
}
