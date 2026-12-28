//! The selection's box on the canvas and in the panels around a key its blend turns: both show and
//! edit the key where the canvas draws it. The bar of [`turned_bar`], stored at (220, 240)–(280, 260),
//! is drawn at (240, 220)–(260, 280).

use craft_geom::Rect;

use super::*;

include!("../../../../../ui-egui/src/tests/support/canvas/selection/tests/turned.rs");

/// The bounding box, the box of the panels' fields and the selection's outline box go round the
/// drawn art, for the key alone, with a plain object, for the whole blend, and for the blend and its
/// key; with anchors selected, round those as drawn, also with the blend selected.
#[test]
fn the_boxes_of_a_turned_blend_key_go_round_it_where_it_is_drawn() {
    let (mut app, curve) = canvas_app();
    let (blend, bar) = turned_bar(&mut app);
    let plain = app.session.active().unwrap().doc.node(curve).unwrap().geometric_bounds().unwrap();
    for (ids, want, why) in [
        (vec![bar], DRAWN, "a key alone"),
        (vec![bar, curve], DRAWN.union(plain), "a key and a plain object"),
        (vec![blend], DRAWN.union(Rect::new(40.0, 40.0, 60.0, 60.0)), "the whole blend"),
        (vec![blend, bar], DRAWN.union(Rect::new(40.0, 40.0, 60.0, 60.0)), "the blend and its key"),
    ] {
        app.run("select.set", json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
        let bx = app.selection_box().unwrap();
        assert_box(bx.to_doc().transform_rect_bbox(bx.rect), want, why);
        assert_box(app.selection_page_box().unwrap().rect, want, why);
        // The visual bounds add the half point of the 1 pt stroke.
        let visual = app.selection_bounds().unwrap();
        assert!(visual.contains_rect(want) && !visual.contains_rect(want.inset(5.0)), "{why}: {visual:?}");
    }
    app.run("select.anchorsMany", json!({"items": [{"id": bar.0, "anchors": [[0, 1], [0, 2]]}], "mode": "set"})).unwrap();
    assert_box(app.selection_box().unwrap().rect, Rect::new(240.0, 280.0, 260.0, 280.0), "the drawn bottom edge");
    app.run("select.set", json!({"ids": [blend.0]})).unwrap();
    app.run("select.anchorsMany", json!({"items": [{"id": bar.0, "anchors": [[0, 1], [0, 2]]}], "mode": "add"})).unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects, [blend, bar]);
    assert_box(app.selection_box().unwrap().rect, Rect::new(40.0, 40.0, 260.0, 280.0), "the blend and the drawn bottom edge");
}

/// Rotate View to Selection turns the view to the angle of the box the canvas draws: that of the
/// blend with the blend and its key selected, also when the key has an angle of its own, and none
/// with anchors selected, whose box is square to the page.
#[test]
fn rotate_view_to_selection_goes_by_the_box_of_a_blend_with_its_key() {
    let (mut app, _) = canvas_app();
    let (blend, bar) = turned_bar(&mut app);
    app.run("select.set", json!({"ids": [bar.0]})).unwrap();
    app.run("object.rotateBoundingBox", json!({"angle": 15})).unwrap();
    app.run("select.set", json!({"ids": [blend.0]})).unwrap();
    app.run("object.rotate", json!({"angle": 30})).unwrap();
    app.run("select.set", json!({"ids": [blend.0, bar.0]})).unwrap();
    let to_selection = |app: &mut VectorcraftApp| {
        let turn = app.run("view.rotateToSelection", json!({})).unwrap()["angle"].as_f64().unwrap();
        assert_eq!(app.view().unwrap().rotation, turn);
        turn
    };
    let (turn, boxed) = (to_selection(&mut app), app.selection_box().unwrap().angle);
    assert!((turn - 30.0).abs() < 1e-6 && (turn - boxed).abs() < 1e-6, "the view at {turn}, the box at {boxed}");

    let pick = |mode: &str| json!({"items": [{"id": bar.0, "anchors": [[0, 1], [0, 2]]}], "mode": mode});
    app.run("select.set", json!({"ids": [blend.0]})).unwrap();
    app.run("select.anchorsMany", pick("add")).unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects, [blend, bar]);
    assert_eq!((to_selection(&mut app), app.selection_box().unwrap().angle), (0.0, 0.0), "the blend and anchors of its key");
    app.run("select.anchorsMany", pick("set")).unwrap();
    assert_eq!((to_selection(&mut app), app.selection_box().unwrap().angle), (0.0, 0.0), "anchors of the key alone");
}
