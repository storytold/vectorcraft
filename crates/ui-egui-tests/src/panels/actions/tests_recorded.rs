//! Load Actions… on the steps of an `.aia` action set that were recorded with values
//! ([`super::recorded`]). Every set here is written for the test, from the layout the engine's
//! `actionSet.read` module describes.

use super::tests_support::*;
use super::*;

include!("../../../../ui-egui/src/tests/support/panels/actions/tests_recorded.rs");

/// Playing a loaded action moves the selected object by the recorded distances, right and up, and
/// gives it the recorded stroke weight. A loaded Align step takes one selected object to the edge of
/// its artboard.
#[test]
fn a_loaded_action_plays_its_recorded_values() {
    let mut app = app_with_sets();
    let steps: [Step; 3] = [
        ("adobe_commandManager", "", menu_values("selectall", "All")),
        ("adobe_move", "", move_values("5", "3", 0)),
        ("ai_plugin_setStroke", "", vec![measure("wdth", "7", POINTS)]),
    ];
    app.run(LOAD_SET, json!({ "data": set_of(&steps) })).unwrap();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 20, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.run("select.none", json!({})).unwrap();
    let bounds = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap();
    let before = bounds(&app);
    play(&mut app, 3, 0).unwrap();
    let after = bounds(&app);
    assert_eq!((after.x0 - before.x0, after.y0 - before.y0), (5.0, -3.0));
    let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap();
    assert_eq!(node.appearance.stroke().unwrap().width, 7.0);

    let align: Step = ("ai_plugin_alignPalette", "", vec![choice("type", 1)]);
    app.run(LOAD_SET, json!({ "data": set_of(&[align]) })).unwrap();
    play(&mut app, 4, 0).unwrap();
    let board = app.session.active().unwrap().doc.artboards[0].rect;
    assert_eq!((bounds(&app).x0, bounds(&app).y0), (board.x0, after.y0));
}
