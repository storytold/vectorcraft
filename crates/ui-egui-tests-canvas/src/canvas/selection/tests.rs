#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use serde_json::json;
use vectorcraft_engine::Session;

use super::*;

mod object_centers;
mod turned;

include!("../../../../ui-egui/src/tests/support/canvas/selection/tests.rs");

#[test]
fn registration_marks_disappear_in_presentation_and_return_afterwards() {
    let mut app = blank();
    app.run("shape.rectangle", json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap();
    let id = id_of(&app.run("symbol.new", json!({"name": "Corner", "registration": 0})).unwrap());
    app.run("select.none", json!({})).unwrap();
    app.run("view.outline", json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    let registration_arms = |app: &mut VectorcraftApp, arm: f32| {
        canvas_frame(app, &ctx, vec![]);
        let out = canvas_frame(app, &ctx, vec![]);
        let center = app.canvas_view().unwrap().to_screen(Point::new(100.0, 50.0));
        let shapes = crate::tests::labels::flat_painted_shapes(&out.shapes);
        [vec2(arm, 0.0), vec2(0.0, arm)].into_iter().filter(|&delta| {
            shapes.iter().any(|shape| {
                matches!(shape, Shape::LineSegment { points, stroke } if *points == [center - delta, center + delta] && *stroke == Stroke::new(1.0, Color32::BLACK))
            })
        }).count()
    };
    assert_eq!(registration_arms(&mut app, 2.0), 2, "an unselected Outline symbol has both registration arms");
    app.run("view.presentation", json!({})).unwrap();
    assert_eq!(registration_arms(&mut app, 2.0), 0, "Presentation hides the unselected mark");
    app.run("view.presentation", json!({})).unwrap();
    assert_eq!(registration_arms(&mut app, 2.0), 2, "the same unselected mark returns");
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    assert_eq!(registration_arms(&mut app, 4.0), 2, "a selected symbol has a larger mark");
    app.run("view.presentation", json!({})).unwrap();
    assert_eq!(registration_arms(&mut app, 4.0), 0, "Presentation hides the selected mark too");
    app.run("view.presentation", json!({})).unwrap();
    assert_eq!(registration_arms(&mut app, 4.0), 2, "the selected mark returns");
}
