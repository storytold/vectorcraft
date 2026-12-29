use super::*;
use crate::VectorcraftApp;
use craft::ui::dialog::{DialogHost, dialog_id};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog};
use craft_geom::shapes::CornerKind;
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_engine::doc::NodeId;
use vectorcraft_engine::doc::{LiveShape, NodeKind};
use vectorcraft_tools::corners::CornerWidgets;
use vectorcraft_tools::{PointerEvent, PointerKind};

include!("../../tests/support/dialogs/corners/tests.rs");

/// The radius the Properties panel's Corner Radius field shows.
fn panel_radius(app: &VectorcraftApp, id: u64) -> Option<f64> {
    let n = app.session.active().unwrap().doc.node(NodeId(id)).unwrap().clone();
    crate::panels::corner_radius(app, &n)
}

/// The open dialog's fields; panics when Corners is closed.
fn fields(app: &VectorcraftApp) -> DialogFields {
    with(app, |h| h.get_by_id::<HostedParamDialog>(dialog_id(KIND)).map(|d| d.fields().clone())).expect("Corners is open")
}

/// Explicit UI-command parameters cannot silently fall back to the selection or drop corners.
#[test]
fn malformed_explicit_corner_targets_never_open_a_partial_edit() {
    let (mut app, id) = app();
    for params in [
        json!({"id": "invalid"}),
        json!({"id": -1}),
        json!({"id": id, "corners": [0, "bad", 2]}),
        json!({"id": id, "corners": [0, 1.5]}),
        json!({"id": id, "corners": [0, 9]}),
        json!({"id": id, "corners": "bad"}),
    ] {
        assert!(app.run("ui.corners", params.clone()).is_err(), "accepted {params}");
        assert!(!is_open(&app), "opened a partial edit for {params}");
    }
    app.run("ui.corners", json!({"id": id, "corners": [0, 2]})).unwrap();
    assert_eq!(json_field(&fields(&app), "corners"), json!([0, 2]));
}

#[test]
fn double_clicking_a_direct_selected_corner_edits_it_alone() {
    let (mut app, id) = app();
    // Direct Selection picks the bottom-right anchor: its widget alone is picked.
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 2]], "mode": "set"})).unwrap();
    app.select_tool("directSelection");
    let view = app.view_info();
    let st = app.session.active().unwrap();
    let at: Vec<_> = CornerWidgets::of(&st.doc, &st.selection, view.zoom, true).unwrap().visible_on().filter(|w| w.2).map(|w| w.1).collect();
    assert_eq!(at.len(), 1);
    crate::canvas::dispatch(&mut app, &PointerEvent::new(PointerKind::DoubleClick, at[0].x, at[0].y), view);
    assert!(is_open(&app), "Corners opened");
    let f = fields(&app);
    assert_eq!((json_field(&f, "corners"), f.text("kind"), f.number("radius")), (json!([2]), Some("round"), Some(0.0)));
    set(&app, "kind", json!("chamfer"));
    set(&app, "radius", json!(12));
    confirm(&mut app);
    assert!(!is_open(&app));
    assert_eq!(corners(&app, id), ([0.0, 0.0, 12.0, 0.0], [CornerKind::Round, CornerKind::Round, CornerKind::Chamfer, CornerKind::Round]));
    // The panels' radius field shows the selected corner's radius, blank for the whole
    // shape (its corners differ).
    assert_eq!(panel_radius(&app, id), Some(12.0));
    app.run("select.set", json!({"ids": [id]})).unwrap();
    assert_eq!(panel_radius(&app, id), None);
}

#[test]
fn ui_corners_opens_on_the_selection_and_leaves_mixed_values_alone() {
    let (mut app, id) = app();
    app.run("object.setLiveShape", json!({"corners": [0], "radius": 5, "kind": "invertedRound"})).unwrap();
    app.run("ui.corners", json!({})).unwrap();
    let f = fields(&app);
    assert_eq!(json_field(&f, "corners"), json!([0, 1, 2, 3]));
    assert!(f.is_mixed("kind") && f.is_mixed("radius"), "mixed: {f:?}");
    let before = corners(&app, id);
    confirm(&mut app);
    assert_eq!(corners(&app, id), before);
    // A radius for all four keeps their kinds.
    app.run("ui.corners", json!({"id": id})).unwrap();
    set(&app, "radius", json!(3));
    confirm(&mut app);
    assert_eq!(corners(&app, id), ([3.0; 4], before.1));
    // Only paths, and only real corners.
    assert!(app.run("ui.corners", json!({"id": 9999})).is_err());
    assert!(app.run("ui.corners", json!({"corners": [7]})).is_err());
    let e = app.run("shape.ellipse", json!({"x": 0, "y": 0, "width": 50, "height": 30})).unwrap()["id"].as_u64().unwrap();
    assert!(app.run("ui.corners", json!({"id": e})).is_err());
}

/// #511: a star's corners open in Corners too; OK rounds them.
#[test]
fn corners_edits_a_star() {
    let (mut app, _) = app();
    let id = app.run("shape.star", json!({"cx": 200, "cy": 200, "radius1": 60, "radius2": 30})).unwrap()["id"].as_u64().unwrap();
    app.run("ui.corners", json!({})).unwrap();
    let f = fields(&app);
    assert_eq!((json_field(&f, "corners"), f.number("radius")), (json!((0..10).collect::<Vec<_>>()), Some(0.0)));
    set(&app, "radius", json!(5));
    confirm(&mut app);
    let n = app.session.active().unwrap().doc.node(NodeId(id)).unwrap().clone();
    assert!(matches!(&n.kind, NodeKind::Path { live: Some(l), .. } if matches!(&**l, LiveShape::Star { radii, .. } if !radii.is_empty())));
    assert_eq!(crate::panels::corner_radius(&app, &n), Some(5.0));
}
