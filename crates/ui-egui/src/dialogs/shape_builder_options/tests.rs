use serde_json::json;
use vectorcraft_tools::builder::SHAPE_BUILDER_MAX_GAP;

use super::super::option_form::OptionForm;
use super::super::option_form::tests::{app, fields, press_ok, set};
use super::KIND;
use crate::VectorcraftApp;

/// A refused batch puts back Gap Length, which takes input with Gap Detection on only.
#[test]
fn a_refused_batch_keeps_the_gap_length_of_gap_detection_off() {
    let mut a = app();
    crate::toolbar::open_options(&mut a, "shapeBuilder").unwrap();
    set(&a, "gapDetection", json!(false)).unwrap();
    let before = fields(&a);
    let batch = [("gapDetection", json!(true)), ("gapLength", json!(6)), ("noSuchField", json!(1))];
    super::super::batch::refused_in::<OptionForm>(&a, &batch);
    assert_eq!(fields(&a), before);
}

#[test]
fn gap_options_share_the_existing_dialog_and_custom_is_capped() {
    let mut a = app();
    crate::toolbar::open_options(&mut a, "shapeBuilder").unwrap();
    set(&a, "gapDetection", json!(true)).unwrap();
    set(&a, "gapLength", json!(1000)).unwrap();
    assert!(press_ok(&mut a));
    let opts = a.session.tool_options_of("shapeBuilder");
    assert_eq!(opts["gapLength"], SHAPE_BUILDER_MAX_GAP);
    assert_eq!(opts["gapDetection"], true);
    assert_eq!(opts["openFilledAsClosed"], true);
}

/// Double-clicking the Fill Area tool opens the Shape Builder Tool Options, whose Gap
/// Detection the active Fill Area tool takes on OK.
#[test]
fn the_fill_area_tool_opens_the_shape_builder_options() {
    let mut a = app();
    a.select_tool("fillArea");
    let r = crate::toolbar::open_options(&mut a, "fillArea").unwrap();
    assert_eq!(r["dialog"], json!(KIND));
    set(&a, "gapDetection", json!(true)).unwrap();
    set(&a, "gapLength", json!(6)).unwrap();
    assert!(press_ok(&mut a));
    let opts = a.session.tool_options_of("fillArea");
    assert_eq!((opts["gapDetection"].clone(), opts["gapLength"].as_f64()), (json!(true), Some(6.0)));
}

#[test]
fn a_straight_line_drag_merges_only_the_regions_the_line_crosses() {
    // A wide rectangle and a tall one over the middle of its top edge: three regions, the wide
    // one's own, the overlap and the tall one's top.
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 180, "y": 50, "width": 40, "height": 100})).unwrap();
    // A drag that goes up into the tall rectangle's top and back down; the bounds of each
    // object afterwards.
    let drag = |app: &mut VectorcraftApp| {
        app.run("select.all", json!({})).unwrap();
        app.select_tool("shapeBuilder");
        let view = app.view_info();
        let ev = |kind, (x, y): (f64, f64)| vectorcraft_tools::PointerEvent::new(kind, x, y);
        let pts = [(120.0, 180.0), (200.0, 75.0), (280.0, 180.0)];
        crate::canvas::dispatch(app, &ev(vectorcraft_tools::PointerKind::Down, pts[0]), view);
        for p in &pts[1..] {
            crate::canvas::dispatch(app, &ev(vectorcraft_tools::PointerKind::Drag, *p), view);
        }
        crate::canvas::dispatch(app, &ev(vectorcraft_tools::PointerKind::Up, pts[2]), view);
        let doc = &app.session.doc().unwrap().doc;
        let ids: Vec<_> = doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
        ids.iter().filter_map(|id| doc.bounds_of(&[*id], false)).map(|b| [b.x0, b.y0, b.x1, b.y1].map(f64::round)).collect::<Vec<_>>()
    };
    // Freeform: the drag merges all three regions into one shape.
    assert_eq!(drag(&mut app), vec![[100.0, 50.0, 300.0, 200.0]]);
    app.run("edit.undo", json!({})).unwrap();
    // Straight Line: the line from the first point to the last stays in the wide rectangle's
    // own region, so only that region is merged: the shape made from it leaves the tall
    // rectangle's top out, and the overlap stays an object of its own.
    app.run("tool.setOption", json!({"tool": "shapeBuilder", "values": {"selection": "straightLine"}})).unwrap();
    let after = drag(&mut app);
    assert!(!after.iter().any(|b| b[1] == 50.0 && b[0] == 100.0), "{after:?}");
    assert!(after.contains(&[180.0, 100.0, 220.0, 150.0]), "{after:?}");
}

#[test]
fn shape_builder_live_blends_checkbox_defaults_off_and_round_trips() {
    let mut a = app();
    crate::toolbar::open_options(&mut a, "shapeBuilder").unwrap();
    let opts = a.session.tool_options_of("shapeBuilder");
    assert_eq!(opts["liveBlendsAsSteps"], json!(false));
    set(&a, "liveBlendsAsSteps", json!(true)).unwrap();
    assert!(press_ok(&mut a));
    let opts = a.session.tool_options_of("shapeBuilder");
    assert_eq!(opts["liveBlendsAsSteps"], json!(true));
    assert_eq!(opts["openFilledAsClosed"], json!(true));
}

#[test]
fn shape_builder_live_blends_is_rejected_for_fill_area() {
    let mut a = app();
    assert!(a.run("tool.setOption", json!({"tool": "fillArea", "values": {"liveBlendsAsSteps": true}})).is_err());
    assert!(a.run("tool.setOption", json!({"tool": "shapeBuilder", "values": {"liveBlendsAsSteps": true}})).is_ok());
    assert_eq!(a.session.tool_options_of("shapeBuilder")["liveBlendsAsSteps"], json!(true));
}
