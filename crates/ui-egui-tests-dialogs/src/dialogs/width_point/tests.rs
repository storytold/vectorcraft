use super::*;
use craft::ui::dialog::DialogHost;
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

include!("../../../../ui-egui/src/tests/support/dialogs/width_point/tests.rs");

#[test]
fn delete_removes_the_point() {
    let (mut app, id) = app();
    app.run("ui.widthPointEdit", json!({"id": id, "index": 1})).unwrap();
    delete(&mut app).unwrap();
    assert_eq!(points(&app, id).len(), 2);
    assert!(app.run("ui.widthPointEdit", json!({"id": id, "index": 9})).is_err());
}

#[test]
fn delete_removes_both_halves_of_a_discontinuous_point() {
    let (mut app, id) = pair_app();
    let before = app.session.doc().unwrap().doc.clone();
    let history = creation_history(&app);
    app.run("ui.widthPointEdit", json!({"id": id, "index": 1})).unwrap();
    delete(&mut app).unwrap();
    assert_eq!(points(&app, id), vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)]);
    assert_eq!(creation_history(&app).0, history.0 + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.doc().unwrap().doc, before);
}

/// A width typed for several points, the seam among them as either or both of its points, sets
/// the seam's width once, in one undo step.
#[test]
fn editing_the_seam_with_an_interior_point_assigns_the_seam_width_once() {
    for indices in [vec![0, 1], vec![1, 2], vec![0, 1, 2]] {
        let (mut app, id) = closed_app();
        app.run("stroke.widthProfile.set", json!({"ids": [id], "points": [[0, 1, 1], [0.5, 1, 1], [1, 1, 1]]})).unwrap();
        let before = app.session.doc().unwrap().doc.clone();
        let history = creation_history(&app);
        app.run("ui.widthPointEdit", json!({"id": id, "indices": indices})).unwrap();
        set(&app, "side1", json!(20));
        ok(&mut app).unwrap();
        assert_eq!(points(&app, id), vec![(0.0, 2.0, 2.0), (0.5, 2.0, 2.0), (1.0, 2.0, 2.0)]);
        assert_eq!(creation_history(&app).0, history.0 + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.doc().unwrap().doc, before);
    }
}

/// A selected seam adjusts the nearest unselected point on each side, including a shared neighbor.
#[test]
fn a_selected_seam_adjusts_each_adjoining_point_once() {
    for (indices, shared) in [(vec![0, 2], false), (vec![2, 4], false), (vec![0, 2, 3], true)] {
        let (mut app, id) = closed_app();
        let profile = if shared {
            json!([[0, 1, 1], [0.25, 1, 1], [0.5, 2, 2], [1, 1, 1]])
        } else {
            json!([[0, 1, 1], [0.25, 1, 1], [0.5, 2, 2], [0.75, 1, 1], [1, 1, 1]])
        };
        app.run("stroke.widthProfile.set", json!({"ids": [id], "points": profile})).unwrap();
        app.run("ui.widthPointEdit", json!({"id": id, "indices": indices})).unwrap();
        set(&app, "adjustAdjoining", json!(true));
        set(&app, "side1", json!(20));
        ok(&mut app).unwrap();
        let expected: Vec<_> = [0.0, 0.25, 0.5].into_iter().chain((!shared).then_some(0.75)).chain([1.0]).map(|t| (t, 2.0, 2.0)).collect();
        assert_eq!(points(&app, id), expected);
    }
}

/// The endpoints of a matched seam take adjoining adjustments from both sides.
#[test]
fn adjoining_changes_reach_both_points_at_a_closed_paths_seam() {
    let (mut app, id) = closed_app();
    let profile = json!([[0, 1, 1], [0.25, 1, 1], [0.5, 1, 1], [0.75, 2, 2], [1, 1, 1]]);
    app.run("stroke.widthProfile.set", json!({"ids": [id], "points": profile})).unwrap();
    app.run("ui.widthPointEdit", json!({"id": id, "indices": [1, 3]})).unwrap();
    set(&app, "adjustAdjoining", json!(true));
    // 20 pt a side: the point at a quarter doubles, and so do its neighbors at the start and the
    // middle; the one at three quarters stays.
    set(&app, "side1", json!(20));
    ok(&mut app).unwrap();
    assert_eq!(points(&app, id), vec![(0.0, 2.0, 2.0), (0.25, 2.0, 2.0), (0.5, 2.0, 2.0), (0.75, 2.0, 2.0), (1.0, 2.0, 2.0)]);
}

#[test]
fn delete_removes_every_selected_point() {
    let (mut app, id) = three_app();
    let before = app.session.doc().unwrap().doc.clone();
    let history = creation_history(&app);
    app.run("ui.widthPointEdit", json!({"id": id, "indices": [1, 3]})).unwrap();
    delete(&mut app).unwrap();
    assert_eq!(points(&app, id), vec![(0.0, 1.0, 1.0), (0.5, 0.8, 0.8), (1.0, 1.0, 1.0)]);
    assert_eq!(creation_history(&app).0, history.0 + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.doc().unwrap().doc, before);
}

#[test]
fn one_point_refuses_a_change_since_the_dialog_opened() {
    for field in ["side1", "delete"] {
        // A point added before the opened one moves it to the next index.
        let (mut app, id) = app();
        app.run("ui.widthPointEdit", json!({"id": id, "index": 1})).unwrap();
        app.run("stroke.widthPoint.set", json!({"id": id, "t": 0.25, "left": 3, "right": 3})).unwrap();
        let added = app.session.doc().unwrap().doc.clone();
        assert!(press_field(&mut app, field).is_err(), "{field}");
        assert_eq!(app.session.doc().unwrap().doc, added, "{field}");
        // The outgoing half of a discontinuous point changed.
        let (mut app, id) = pair_app();
        app.run("ui.widthPointEdit", json!({"id": id, "index": 1})).unwrap();
        app.run("stroke.widthProfile.set", json!({"ids": [id], "points": [[0, 1, 1], [0.5, 0.8, 0.8], [0.5, 0.2, 1.2], [1, 1, 1]]})).unwrap();
        let changed = app.session.doc().unwrap().doc.clone();
        assert!(press_field(&mut app, field).is_err(), "{field}");
        assert_eq!(app.session.doc().unwrap().doc, changed, "{field}");
        // The stroke weight changed.
        let (mut app, id) = self::app();
        app.run("ui.widthPointEdit", json!({"id": id, "index": 1})).unwrap();
        app.run("stroke.set", json!({"ids": [id], "weight": 20})).unwrap();
        let heavier = app.session.doc().unwrap().doc.clone();
        assert!(press_field(&mut app, field).is_err(), "{field}");
        assert_eq!(app.session.doc().unwrap().doc, heavier, "{field}");
        // A later point moved onto the opened one makes it one half of a discontinuous point.
        let (mut app, id) = self::app();
        app.run("stroke.widthPoint.set", json!({"id": id, "t": 0.75, "left": 3, "right": 3})).unwrap();
        app.run("ui.widthPointEdit", json!({"id": id, "index": 1})).unwrap();
        app.run("stroke.widthPoint.set", json!({"id": id, "index": 2, "t": 0.5, "left": 3, "right": 3})).unwrap();
        let paired = app.session.doc().unwrap().doc.clone();
        assert_eq!(points(&app, id)[1], (0.5, 0.8, 0.8), "the opened point keeps its index");
        assert!(press_field(&mut app, field).is_err(), "{field}");
        assert_eq!(app.session.doc().unwrap().doc, paired, "{field}");
    }
}
