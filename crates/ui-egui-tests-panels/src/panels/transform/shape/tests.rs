use craft::ui::contract::Role;
use egui::{Key, Modifiers};
use vectorcraft_doc::Unit;

use super::*;
use crate::tests::panel_harness::Panel;

/// An app with a new document holding two shapes made by `cmd` with `a` and `b`, and their ids.
fn two(cmd: &str, a: Value, b: Value) -> (VectorcraftApp, Value, Value) {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let a = app.run(cmd, a).unwrap()["id"].clone();
    let b = app.run(cmd, b).unwrap()["id"].clone();
    (app, a, b)
}

/// Selects `a`, types "3+" into field `name` drawn by `draw`, selects `b`, then types "7" and Enter. Returns the
/// field's value just after `b` is selected, after the Enter, and with `a` selected again.
fn type_across_a_selection_change(
    app: VectorcraftApp,
    draw: fn(&mut VectorcraftApp, &mut Ui),
    a: &Value,
    b: &Value,
    name: &str,
) -> (Option<String>, Option<String>, Option<String>) {
    let mut app = app;
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut p = Panel::new(app, draw);
    p.click_role(name, Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("3+");
    p.app().run("select.set", json!({"ids": [b]})).unwrap();
    p.frame();
    let switched = p.value_role(name, Role::SPIN_BUTTON);
    p.type_text("7");
    p.key(Key::Enter, Modifiers::NONE);
    p.frame();
    let after = p.value_role(name, Role::SPIN_BUTTON);
    p.app().run("select.set", json!({"ids": [a]})).unwrap();
    p.frame();
    (switched, after, p.value_role(name, Role::SPIN_BUTTON))
}

/// Checks that a value typed into field `name` for `a` and not finished is dropped when `b`, which shows `shown`
/// there as `a` does, is selected: the field shows `shown`, "7" and Enter then give `b` 7 (`seven`), not 3+7, and
/// `a` keeps `shown`.
fn check_field(app: VectorcraftApp, draw: fn(&mut VectorcraftApp, &mut Ui), a: &Value, b: &Value, name: &str, shown: &str, seven: &str) {
    let (switched, after, first) = type_across_a_selection_change(app, draw, a, b, name);
    assert_eq!(switched.as_deref(), Some(shown), "{name}: the field shows the newly selected shape's value");
    assert_eq!(after.as_deref(), Some(seven), "{name}: the newly selected shape takes 7, not the unfinished 3+ and 7");
    assert_eq!(first.as_deref(), Some(shown), "{name}: the shape the value was first typed for keeps its value");
}

fn pt(v: f64) -> String {
    Unit::Points.format(v)
}

fn rectangles() -> (VectorcraftApp, Value, Value) {
    two("shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}), json!({"x": 100, "y": 0, "width": 30, "height": 30}))
}

fn polygons() -> (VectorcraftApp, Value, Value) {
    two("shape.polygon", json!({"cx": 60, "cy": 60, "radius": 40, "sides": 5}), json!({"cx": 200, "cy": 60, "radius": 40, "sides": 5}))
}

fn ellipses() -> (VectorcraftApp, Value, Value) {
    two("shape.ellipse", json!({"x": 0, "y": 0, "width": 40, "height": 30}), json!({"x": 100, "y": 0, "width": 40, "height": 30}))
}

fn lines() -> (VectorcraftApp, Value, Value) {
    two("shape.line", json!({"x1": 20, "y1": 20, "x2": 120, "y2": 20}), json!({"x1": 20, "y1": 200, "x2": 120, "y2": 200}))
}

#[test]
fn an_unfinished_rectangle_angle_does_not_reach_another_rectangle() {
    let (app, a, b) = rectangles();
    check_field(app, crate::panels::transform::show, &a, &b, "Angle", "0°", "7°");
    let (app, a, b) = rectangles();
    check_field(app, crate::panels::properties::show, &a, &b, "Angle", "0°", "7°");
}

#[test]
fn an_unfinished_polygon_sides_count_does_not_reach_another_polygon() {
    let (app, a, b) = polygons();
    check_field(app, crate::panels::transform::show, &a, &b, "Sides", "5", "7");
}

#[test]
fn an_unfinished_polygon_angle_radius_or_side_length_does_not_reach_another_polygon() {
    let (app, a, b) = polygons();
    check_field(app, crate::panels::transform::show, &a, &b, "Angle", "0°", "7°");
    let (app, a, b) = polygons();
    check_field(app, crate::panels::transform::show, &a, &b, "Radius", &pt(40.0), &pt(7.0));
    let (app, a, b) = polygons();
    let side = pt(2.0 * 40.0 * (std::f64::consts::PI / 5.0).sin());
    check_field(app, crate::panels::transform::show, &a, &b, "Side Length", &side, &pt(7.0));
}

/// After Undo removes the shape a value was typed for, a new shape can take its node ID. The value is dropped when
/// that shape is selected, so it does not reach an object it was not typed for.
#[test]
fn an_unfinished_angle_does_not_reach_a_shape_that_takes_an_undone_shapes_id() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let rect = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [rect]})).unwrap();
    let mut p = Panel::new(app, crate::panels::transform::show);
    p.click_role("Angle", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("3+");
    p.app().run("edit.undo", json!({})).unwrap();
    let ellipse = p.app().run("shape.ellipse", json!({"x": 100, "y": 0, "width": 40, "height": 30})).unwrap()["id"].clone();
    assert_eq!(ellipse, rect, "the ellipse takes the undone rectangle's node ID");
    p.app().run("select.set", json!({"ids": [ellipse]})).unwrap();
    p.frame();
    assert_eq!(p.value_role("Angle", Role::SPIN_BUTTON).as_deref(), Some("0°"), "the field shows the ellipse's angle");
    p.type_text("7");
    p.key(Key::Enter, Modifiers::NONE);
    p.frame();
    assert_eq!(p.value_role("Angle", Role::SPIN_BUTTON).as_deref(), Some("7°"), "the ellipse takes 7°, not the unfinished 3+ and 7");
}

/// A canceled undo group removes the shape a value was typed for, and a new shape can take its node ID. The value is
/// dropped when that shape is selected.
#[test]
fn an_unfinished_angle_does_not_reach_a_shape_that_takes_a_canceled_groups_shapes_id() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    app.run("edit.undoGroup.begin", json!({})).unwrap();
    let rect = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [rect]})).unwrap();
    let mut p = Panel::new(app, crate::panels::transform::show);
    p.click_role("Angle", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("3+");
    p.app().run("edit.undoGroup.end", json!({"cancel": true})).unwrap();
    let ellipse = p.app().run("shape.ellipse", json!({"x": 100, "y": 0, "width": 40, "height": 30})).unwrap()["id"].clone();
    assert_eq!(ellipse, rect, "the ellipse takes the canceled group's rectangle's node ID");
    p.app().run("select.set", json!({"ids": [ellipse]})).unwrap();
    p.frame();
    assert_eq!(p.value_role("Angle", Role::SPIN_BUTTON).as_deref(), Some("0°"), "the field shows the new shape's angle");
    p.type_text("7");
    p.key(Key::Enter, Modifiers::NONE);
    p.frame();
    assert_eq!(p.value_role("Angle", Role::SPIN_BUTTON).as_deref(), Some("7°"), "the ellipse takes 7°, not the unfinished 3+ and 7");
}

/// A canceled interaction removes the shape its preview made and a Corner Radius value was typed for, and a new shape
/// made by `cmd` with `args` takes its node ID. The value is dropped when that shape is selected in the panel `draw`
/// draws.
fn check_corner_radius_after_a_canceled_preview(draw: fn(&mut VectorcraftApp, &mut Ui), cmd: &str, args: Value, panel: &str) {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    app.session.begin_interaction("Shape").unwrap();
    let first = app.session.preview(cmd, &args).unwrap()["id"].clone();
    let selected = app.session.active().map(|st| st.selection.objects.clone()).unwrap_or_default();
    assert_eq!(json!(selected.iter().map(|id| id.0).collect::<Vec<_>>()), json!([first]), "{panel} {cmd}: the preview selects its shape");
    let mut p = Panel::new(app, draw);
    p.click_role("Corner Radius", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("3+");
    p.app().session.cancel_interaction().unwrap();
    let second = p.app().run(cmd, args).unwrap()["id"].clone();
    assert_eq!(second, first, "{panel} {cmd}: the new shape takes the canceled preview's shape's node ID");
    p.app().run("select.set", json!({"ids": [second]})).unwrap();
    p.frame();
    let shown = p.value_role("Corner Radius", Role::SPIN_BUTTON);
    assert_eq!(shown.as_deref(), Some(pt(0.0).as_str()), "{panel} {cmd}: the field shows the new shape's corner radius");
    p.type_text("7");
    p.key(Key::Enter, Modifiers::NONE);
    p.frame();
    let after = p.value_role("Corner Radius", Role::SPIN_BUTTON);
    assert_eq!(after.as_deref(), Some(pt(7.0).as_str()), "{panel} {cmd}: the new shape takes 7, not the unfinished 3+ and 7");
}

#[test]
fn an_unfinished_rectangle_corner_radius_does_not_reach_a_shape_that_takes_a_canceled_previews_shapes_id() {
    let rect = json!({"x": 0, "y": 0, "width": 30, "height": 30});
    check_corner_radius_after_a_canceled_preview(crate::panels::transform::show, "shape.rectangle", rect, "Transform");
}

#[test]
fn an_unfinished_polygon_corner_radius_does_not_reach_a_shape_that_takes_a_canceled_previews_shapes_id() {
    let polygon = json!({"cx": 60, "cy": 60, "radius": 40, "sides": 5});
    check_corner_radius_after_a_canceled_preview(crate::panels::transform::show, "shape.polygon", polygon, "Transform");
}

#[test]
fn an_unfinished_rectangle_corner_radius_in_the_properties_panel_does_not_reach_a_shape_that_takes_a_canceled_previews_shapes_id() {
    let rect = json!({"x": 0, "y": 0, "width": 30, "height": 30});
    check_corner_radius_after_a_canceled_preview(crate::panels::properties::show, "shape.rectangle", rect, "Properties");
}

#[test]
fn an_unfinished_polygon_corner_radius_in_the_properties_panel_does_not_reach_a_shape_that_takes_a_canceled_previews_shapes_id() {
    let polygon = json!({"cx": 60, "cy": 60, "radius": 40, "sides": 5});
    check_corner_radius_after_a_canceled_preview(crate::panels::properties::show, "shape.polygon", polygon, "Properties");
}

/// Exit Symbol Editing Mode with nothing changed takes back the entering step, which removes the editing copy a value
/// was typed for, and a new shape can take the copy's node ID. The value is dropped when that shape is selected.
#[test]
fn an_unfinished_angle_does_not_reach_a_shape_that_takes_an_unchanged_symbol_copys_id() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap();
    app.run("symbol.new", json!({"name": "Box"})).unwrap();
    app.run("symbol.edit", json!({})).unwrap();
    let copy = app.session.active().map(|st| st.selection.objects.clone()).unwrap_or_default();
    assert_eq!(copy.len(), 1, "symbol editing selects the editing copy");
    let mut p = Panel::new(app, crate::panels::transform::show);
    p.click_role("Angle", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("3+");
    p.app().run("symbol.exitEditing", json!({})).unwrap();
    p.app().run("shape.rectangle", json!({"x": 100, "y": 0, "width": 40, "height": 30})).unwrap();
    let rect = p.app().run("shape.rectangle", json!({"x": 200, "y": 0, "width": 40, "height": 30})).unwrap()["id"].clone();
    assert_eq!(rect, json!(copy[0].0), "the second new rectangle takes the editing copy's node ID");
    p.app().run("select.set", json!({"ids": [rect]})).unwrap();
    p.frame();
    assert_eq!(p.value_role("Angle", Role::SPIN_BUTTON).as_deref(), Some("0°"), "the field shows the new rectangle's angle");
    p.type_text("7");
    p.key(Key::Enter, Modifiers::NONE);
    p.frame();
    assert_eq!(p.value_role("Angle", Role::SPIN_BUTTON).as_deref(), Some("7°"), "the rectangle takes 7°, not the unfinished 3+ and 7");
}

/// A canceled interaction removes a shape its preview made and a value was typed for, and a new shape can take that
/// shape's node ID. The value is dropped when that shape is selected.
#[test]
fn an_unfinished_angle_does_not_reach_a_shape_that_takes_a_canceled_previews_shapes_id() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    app.session.begin_interaction("Rectangle").unwrap();
    let previewed = app.session.preview("shape.rectangle", &json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap()["id"].clone();
    let selected = app.session.active().map(|st| st.selection.objects.clone()).unwrap_or_default();
    assert_eq!(json!(selected.iter().map(|id| id.0).collect::<Vec<_>>()), json!([previewed]), "the preview selects its rectangle");
    let mut p = Panel::new(app, crate::panels::transform::show);
    p.click_role("Angle", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("3+");
    p.app().session.cancel_interaction().unwrap();
    let rect = p.app().run("shape.rectangle", json!({"x": 100, "y": 0, "width": 40, "height": 30})).unwrap()["id"].clone();
    assert_eq!(rect, previewed, "the new rectangle takes the canceled preview's rectangle's node ID");
    p.app().run("select.set", json!({"ids": [rect]})).unwrap();
    p.frame();
    assert_eq!(p.value_role("Angle", Role::SPIN_BUTTON).as_deref(), Some("0°"), "the field shows the new rectangle's angle");
    p.type_text("7");
    p.key(Key::Enter, Modifiers::NONE);
    p.frame();
    assert_eq!(p.value_role("Angle", Role::SPIN_BUTTON).as_deref(), Some("7°"), "the rectangle takes 7°, not the unfinished 3+ and 7");
}

/// A replacement preview reuses the discarded rectangle's node ID and drops its unfinished angle.
/// The replacement rectangle takes the next angle typed into the field.
#[test]
fn an_unfinished_angle_does_not_reach_a_replacement_preview_that_reuses_a_discarded_shapes_id() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    app.session.begin_interaction("Rectangle").unwrap();
    let previewed = app.session.preview("shape.rectangle", &json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap()["id"].clone();
    let mut p = Panel::new(app, crate::panels::transform::show);
    p.click_role("Angle", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("3+");
    let steps = json!({"commands": [
        {"command": "shape.rectangle", "params": {"x": 100, "y": 10, "width": 40, "height": 30}}
    ]});
    let replacement = p.app().session.preview("command.batch", &steps).unwrap();
    let rect = replacement["results"][0]["id"].clone();
    assert_eq!(rect, previewed, "the replacement rectangle reuses the discarded rectangle's node ID");
    let selected = p.app().session.active().map(|st| st.selection.objects.clone()).unwrap_or_default();
    assert_eq!(json!(selected.iter().map(|id| id.0).collect::<Vec<_>>()), json!([rect]), "the preview selects the replacement rectangle");
    p.frame();
    assert_eq!(p.value_role("Angle", Role::SPIN_BUTTON).as_deref(), Some("0°"), "the field shows the replacement rectangle's angle");
    p.type_text("7");
    p.key(Key::Enter, Modifiers::NONE);
    p.frame();
    assert_eq!(p.value_role("Angle", Role::SPIN_BUTTON).as_deref(), Some("7°"), "the replacement rectangle takes 7°, not the unfinished 3+ and 7");
}

#[test]
fn an_unfinished_ellipse_angle_or_pie_angle_does_not_reach_another_ellipse() {
    for (name, shown) in [("Angle", "0°"), ("Pie Start Angle", "0°"), ("Pie End Angle", "360°")] {
        let (app, a, b) = ellipses();
        check_field(app, crate::panels::transform::show, &a, &b, name, shown, "7°");
    }
}

#[test]
fn an_unfinished_star_points_or_ratio_does_not_reach_another_star() {
    let stars = || {
        two(
            "shape.star",
            json!({"cx": 60, "cy": 60, "radius1": 40, "radius2": 20, "points": 5}),
            json!({"cx": 200, "cy": 60, "radius1": 40, "radius2": 20, "points": 5}),
        )
    };
    let (app, a, b) = stars();
    check_field(app, crate::panels::transform::show, &a, &b, "Points", "5", "7");
    let (app, a, b) = stars();
    check_field(app, crate::panels::transform::show, &a, &b, "Ratio", "0.5", "1");
}

#[test]
fn an_unfinished_line_length_or_angle_does_not_reach_another_line() {
    let (app, a, b) = lines();
    check_field(app, crate::panels::transform::show, &a, &b, "Line Length", &pt(100.0), &pt(7.0));
    let (app, a, b) = lines();
    check_field(app, crate::panels::transform::show, &a, &b, "Line Angle", "0°", "7°");
}

/// Two ellipses, the first one a pie from 30° to 200°.
fn pies() -> (VectorcraftApp, Value, Value) {
    let (mut app, a, b) = ellipses();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("object.setLiveShape", json!({"pieStart": 30, "pieEnd": 200})).unwrap();
    (app, a, b)
}

/// A number in which the selected shapes differ is blank. A number typed there is set on each of them as it is typed,
/// clearing the field gives each its own back, and the edit is one undo step, or none when the field stays blank.
#[test]
fn a_number_of_different_shapes_is_blank_and_one_typed_there_is_one_undo_step() {
    type Draw = fn(&mut VectorcraftApp, &mut Ui);
    /// Makes an app with two shapes, when its row is tested.
    type Make = fn() -> (VectorcraftApp, Value, Value);
    fn polygons_of([a, b]: [(u32, u32); 2]) -> (VectorcraftApp, Value, Value) {
        let polygon = |cx: u32, (sides, radius): (u32, u32)| json!({"cx": cx, "cy": 60, "radius": radius, "sides": sides});
        two("shape.polygon", polygon(60, a), polygon(200, b))
    }
    fn stars_of([a, b]: [(u32, u32); 2]) -> (VectorcraftApp, Value, Value) {
        let star = |cx: u32, (points, inner): (u32, u32)| json!({"cx": cx, "cy": 60, "radius1": 40, "radius2": inner, "points": points});
        two("shape.star", star(60, a), star(200, b))
    }
    fn lines_of(x2: u32, y2: u32) -> (VectorcraftApp, Value, Value) {
        two("shape.line", json!({"x1": 20, "y1": 20, "x2": 120, "y2": 20}), json!({"x1": 20, "y1": 200, "x2": x2, "y2": y2}))
    }
    let (transform, properties): (Draw, Draw) = (crate::panels::transform::show, crate::panels::properties::show);
    let rows: [(Draw, &str, &str, Make); _] = [
        (transform, "Sides", "11", || polygons_of([(5, 40), (7, 40)])),
        (properties, "Sides", "11", || polygons_of([(5, 40), (7, 40)])),
        (transform, "Radius", "11", || polygons_of([(5, 40), (5, 60)])),
        (transform, "Side Length", "11", || polygons_of([(5, 40), (5, 60)])),
        (transform, "Points", "11", || stars_of([(5, 20), (7, 20)])),
        (transform, "Ratio", "0.7", || stars_of([(5, 20), (5, 10)])),
        (transform, "Line Length", "11", || lines_of(80, 200)),
        (transform, "Line Angle", "11", || lines_of(120, 260)),
        (transform, "Pie Start Angle", "11", pies),
        (transform, "Pie End Angle", "11", pies),
    ];
    for (draw, name, number, make) in rows {
        let (mut app, a, b) = make();
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        let own = app.session.active().unwrap().doc.clone();
        let count = app.session.active().unwrap().history.undo.len();
        let has_own = |p: &Panel| p.app().session.active().unwrap().doc == own;
        let mut p = Panel::new(app, draw);
        let shown = p.value_role(name, Role::SPIN_BUTTON);
        assert!(shown.as_ref().is_none_or(String::is_empty), "{name}: {shown:?}");
        for (last, added) in [("", 0), (number, 1)] {
            p.click_role(name, Role::SPIN_BUTTON);
            p.type_text(number);
            assert!(!has_own(&p), "{name}: {number} shows as it is typed");
            p.key(Key::A, Modifiers::COMMAND);
            p.key(Key::Backspace, Modifiers::NONE);
            assert!(has_own(&p), "{name}: cleared");
            p.type_text(last);
            p.key(Key::Enter, Modifiers::NONE);
            assert_eq!(has_own(&p), added == 0, "{name}: {last:?} entered");
            assert_eq!(p.app().session.active().unwrap().history.undo.len(), count + added, "{name}: {last:?} entered");
        }
        p.app().run("edit.undo", json!({})).unwrap();
        assert!(has_own(&p), "{name}: Undo");
    }
}

/// Corner Radius is blank while the selected rectangles differ in it, and with a field for each corner, only the one of a
/// corner in which they differ. A typed radius is one undo step, and a field left blank puts back each rectangle's own.
#[test]
fn a_corner_radius_of_different_rectangles_is_blank_and_one_typed_there_is_one_undo_step() {
    for (single, name) in [(true, "Corner Radius"), (false, "Top Left")] {
        let rect = |x: u32| json!({"x": x, "y": 0, "width": 40, "height": 40, "radius": 5});
        let (mut app, a, b) = two("shape.rectangle", rect(0), rect(100));
        app.run("object.setLiveShape", json!({"radius": 9, "items": [{"id": b, "corners": [0]}]})).unwrap();
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        app.session.prefs.single_corner_radius = single;
        let own = app.session.active().unwrap().doc.clone();
        let count = app.session.active().unwrap().history.undo.len();
        let has_own = |p: &Panel| p.app().session.active().unwrap().doc == own;
        let mut p = Panel::new(app, crate::panels::transform::show);
        let shown = p.value_role(name, Role::SPIN_BUTTON);
        assert!(shown.as_ref().is_none_or(String::is_empty), "{name}: {shown:?}");
        if !single {
            assert_eq!(p.value_role("Top Right", Role::SPIN_BUTTON), Some(pt(5.0)));
        }
        for (cleared, added) in [(true, 0), (false, 1)] {
            p.click_role(name, Role::SPIN_BUTTON);
            p.type_text("12");
            assert!(!has_own(&p), "{name}: 12 shows as it is typed");
            if cleared {
                p.key(Key::A, Modifiers::COMMAND);
                p.key(Key::Backspace, Modifiers::NONE);
            }
            p.key(Key::Enter, Modifiers::NONE);
            assert_eq!(has_own(&p), cleared, "{name}: cleared {cleared}");
            assert_eq!(p.app().session.active().unwrap().history.undo.len(), count + added, "{name}: cleared {cleared}");
        }
        p.app().run("edit.undo", json!({})).unwrap();
        assert!(has_own(&p), "{name}: Undo");
    }
}

/// A Corner select is mixed while the selected shapes differ in the kind of a corner it sets, also where the corners of
/// the first shape are all of one kind. A kind picked there is set on that corner of each shape, as one undo step.
#[test]
fn a_corner_kind_of_different_shapes_is_mixed_and_one_picked_there_is_one_undo_step() {
    use craft_geom::shapes::CornerKind;
    use vectorcraft_doc::{LiveCorners, NodeId};
    use vectorcraft_ui_egui::dialogs::corners::kind_label;
    type Draw = fn(&mut VectorcraftApp, &mut Ui);
    /// Makes an app with two shapes, when its row is tested.
    type Make = fn() -> (VectorcraftApp, Value, Value);
    fn polygon_and_rectangle() -> (VectorcraftApp, Value, Value) {
        let (mut app, polygon, _) = polygons();
        let rectangle = app.run("shape.rectangle", json!({"x": 300, "y": 0, "width": 30, "height": 30})).unwrap()["id"].clone();
        (app, polygon, rectangle)
    }
    fn kinds(p: &Panel, id: &Value) -> Vec<CornerKind> {
        let app = p.app();
        let doc = &app.session.active().unwrap().doc;
        let corners = LiveCorners::of(doc.node(NodeId(id.as_u64().unwrap())).unwrap()).unwrap();
        corners.all().into_iter().map(|k| corners.kind(k)).collect()
    }
    let (transform, properties): (Draw, Draw) = (crate::panels::transform::show, crate::panels::properties::show);
    // The panel, the select, the shapes, and the corners in which the second shape has another kind.
    let rows: [(Draw, &str, Make, Value); _] = [
        (transform, "Corner", polygons, json!([0, 1, 2, 3, 4])),
        (transform, "Corner", polygons, json!([2])),
        (properties, "Corner", polygons, json!([2])),
        (transform, "Corner", polygon_and_rectangle, json!([0, 1, 2, 3])),
        (transform, "Corner", rectangles, json!([0, 1, 2, 3])),
        (transform, "Corner", rectangles, json!([2])),
        (properties, "Corner", rectangles, json!([2])),
        (transform, "Top Left Corner", rectangles, json!([0])),
        (properties, "Top Left Corner", rectangles, json!([0])),
    ];
    for (draw, name, make, corners) in rows {
        let (mut app, a, b) = make();
        let single = name == "Corner";
        app.session.prefs.single_corner_radius = single;
        app.run("object.setLiveShape", json!({"ids": [a, b], "radius": 5})).unwrap();
        app.run("object.setLiveShape", json!({"kind": "invertedRound", "items": [{"id": b, "corners": corners}]})).unwrap();
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        let own = app.session.active().unwrap().doc.clone();
        let count = app.session.active().unwrap().history.undo.len();
        let mut p = Panel::new(app, draw);
        let case = format!("{name}, {corners} of the second shape");
        assert_eq!(kinds(&p, &a).iter().find(|k| **k != CornerKind::Round), None, "{case}: the first shape has one kind");
        assert_eq!(p.value_role(name, Role::COMBO_BOX).as_deref(), Some("Mixed"), "{case}");
        if !single {
            let shared = p.value_role("Top Right Corner", Role::COMBO_BOX);
            assert_eq!(shared.as_deref(), Some(kind_label(CornerKind::Round)), "{case}: a corner in which they do not differ");
        }
        let picked = [&a, &b].map(|id| {
            let set = |(k, kind): (usize, CornerKind)| if single || k == 0 { CornerKind::Chamfer } else { kind };
            kinds(&p, id).into_iter().enumerate().map(set).collect::<Vec<_>>()
        });
        p.click_role(name, Role::COMBO_BOX);
        p.click_role(kind_label(CornerKind::Chamfer), Role::LIST_BOX_OPTION);
        assert_eq!([kinds(&p, &a), kinds(&p, &b)], picked, "{case}: Chamfer picked");
        assert_eq!(p.value_role(name, Role::COMBO_BOX).as_deref(), Some(kind_label(CornerKind::Chamfer)), "{case}");
        assert_eq!(p.app().session.active().unwrap().history.undo.len(), count + 1, "{case}: one undo step");
        p.app().run("edit.undo", json!({})).unwrap();
        assert!(p.app().session.active().unwrap().doc == own, "{case}: Undo");
        p.frame();
        assert_eq!(p.value_role(name, Role::COMBO_BOX).as_deref(), Some("Mixed"), "{case}: Undo");
    }
}

/// Make Sides Equal is enabled while any selected polygon has uneven sides, wherever it is in the selection. It makes the
/// sides of each such polygon equal and leaves the others as they are, in one undo step. A stretched shape of another
/// kind does not enable it.
#[test]
fn make_sides_equal_is_enabled_by_any_selected_polygon_with_uneven_sides() {
    use vectorcraft_doc::{Node, NodeId};
    const NAME: &str = "Make Sides Equal";
    fn node(p: &Panel, id: &Value) -> Node {
        p.app().session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().clone()
    }
    let even = |p: &Panel, id: &Value| node(p, id).live_shape().unwrap().polygon_sides_equal();
    for draw in [crate::panels::transform::show as fn(&mut VectorcraftApp, &mut Ui), crate::panels::properties::show] {
        let (mut app, regular, stretched) = polygons();
        let other = app.run("shape.rectangle", json!({"x": 10, "y": 200, "width": 50, "height": 50})).unwrap()["id"].clone();
        app.run("object.scale", json!({"ids": [other], "sx": 200, "sy": 100})).unwrap();
        app.run("select.set", json!({"ids": [regular, stretched, other]})).unwrap();
        let mut p = Panel::new(app, draw);
        assert!(!p.enabled(NAME), "two regular polygons and a stretched rectangle");
        p.app().run("object.scale", json!({"ids": [stretched], "sx": 200, "sy": 100})).unwrap();
        assert_eq!([even(&p, &regular), even(&p, &stretched)], [true, false]);
        let own = p.app().session.active().unwrap().doc.clone();
        for ids in [[&regular, &stretched], [&stretched, &regular]] {
            p.app().run("select.set", json!({"ids": ids})).unwrap();
            let count = p.app().session.active().unwrap().history.undo.len();
            p.frame();
            assert!(p.enabled(NAME), "{ids:?}");
            let kept = node(&p, &regular);
            p.click(NAME);
            assert_eq!([even(&p, &regular), even(&p, &stretched)], [true; 2], "{ids:?}");
            assert!(node(&p, &regular) == kept, "{ids:?}: the regular polygon stays as it is");
            assert_eq!(p.app().session.active().unwrap().history.undo.len(), count + 1, "{ids:?}: one undo step");
            p.frame();
            assert!(!p.enabled(NAME), "{ids:?}: no uneven sides are left");
            p.app().run("edit.undo", json!({})).unwrap();
            assert!(p.app().session.active().unwrap().doc == own, "{ids:?}: Undo");
        }
    }
}

/// A value typed for a rectangle and not finished is dropped when File Revert replaces the document's content or
/// another document becomes active, even where the selection has the same ids and the same angle.
#[test]
fn an_unfinished_angle_is_dropped_by_file_revert_or_another_document() {
    type Change = fn(&mut VectorcraftApp);
    let changes: [(&str, Change); 2] = [
        ("File Revert", |app| {
            // The same content again, with the same rectangle selected after it.
            let st = app.session.active().unwrap();
            let (doc, ids) = ((*st.doc).clone(), st.selection.objects.clone());
            assert!(app.session.replace_document(0, doc));
            app.run("select.set", json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
        }),
        ("another document became active", |app| {
            app.run("document.activate", json!({"index": 1})).unwrap();
        }),
    ];
    // The angle of the rectangle in each open document, in whole degrees, and the index of the active document.
    let angles = |p: &Panel| -> (Vec<Option<i64>>, Option<usize>) {
        let app = p.app();
        let docs = app.session.documents();
        let angles = docs.iter().map(|st| st.doc.node(st.selection.objects[0]).and_then(|n| n.live_shape()?.shape_angle()).map(|a| a.round() as i64));
        let active = app.session.active().map(|a| a.uid);
        (angles.collect(), docs.iter().position(|st| Some(st.uid) == active))
    };
    for (change, apply) in changes {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        for _ in 0..2 {
            app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
            let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap()["id"].clone();
            app.run("select.set", json!({"ids": [id]})).unwrap();
        }
        app.run("document.activate", json!({"index": 0})).unwrap();
        let mut p = Panel::new(app, crate::panels::transform::show);
        p.click_role("Angle", Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("3+");
        apply(&mut p.app());
        p.frame();
        assert_eq!(p.value_role("Angle", Role::SPIN_BUTTON).as_deref(), Some("0°"), "{change}: the field shows the rectangle's angle");
        p.type_text("7");
        p.key(Key::Enter, Modifiers::NONE);
        let (got, active) = angles(&p);
        let active = active.unwrap();
        let mut want = vec![Some(0), Some(0)];
        want[active] = Some(7);
        assert_eq!(got, want, "{change}: the rectangle takes 7°, not the unfinished 3+ and 7");
    }
}

/// While the selection stays the same, a value typed over several frames is kept and committed whole, also when an
/// edit to an unselected object changes the document in between.
#[test]
fn a_value_typed_with_the_same_selection_is_kept_across_frames() {
    let (mut app, a, b) = rectangles();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut p = Panel::new(app, crate::panels::transform::show);
    p.click_role("Angle", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("3+");
    p.frame();
    let revision = p.app().session.active().unwrap().revision;
    p.app().run("stroke.set", json!({"ids": [b], "weight": 4})).unwrap();
    assert_ne!(p.app().session.active().unwrap().revision, revision, "the document changed");
    p.frame();
    p.type_text("7");
    p.key(Key::Enter, Modifiers::NONE);
    p.frame();
    assert_eq!(p.value_role("Angle", Role::SPIN_BUTTON).as_deref(), Some("10°"), "3+7 is committed to the same rectangle");
}

/// An unfinished Sides value is dropped when selecting the star first replaces Sides with Points.
#[test]
fn an_unfinished_sides_count_does_not_reach_a_star_selected_first() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let polygon = app.run("shape.polygon", json!({"cx": 60, "cy": 60, "radius": 40, "sides": 5})).unwrap()["id"].clone();
    let star = app.run("shape.star", json!({"cx": 200, "cy": 60, "radius1": 40, "radius2": 20, "points": 5})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [polygon, star]})).unwrap();
    let mut p = Panel::new(app, crate::panels::transform::show);
    p.click_role("Sides", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("3+");
    p.app().run("select.set", json!({"ids": [star, polygon]})).unwrap();
    p.frame();
    assert_eq!(p.value_role("Points", Role::SPIN_BUTTON).as_deref(), Some("5"), "the field shows the star's points");
    p.type_text("7");
    p.key(Key::Enter, Modifiers::NONE);
    p.frame();
    assert_eq!(p.value_role("Points", Role::SPIN_BUTTON).as_deref(), Some("7"), "the star takes 7 points, not the unfinished 3+ and 7");
}

/// An Angle value typed across frames is kept when another corner of the same rectangle is Direct-Selected.
#[test]
fn a_value_typed_for_the_same_shape_is_kept_when_direct_selected_anchors_change() {
    let (mut app, a, _) = rectangles();
    let id = a.as_u64().unwrap();
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    let mut p = Panel::new(app, crate::panels::transform::show);
    p.click_role("Angle", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("3+");
    p.app().run("select.anchors", json!({"id": id, "anchors": [[0, 2]], "mode": "set"})).unwrap();
    p.frame();
    p.type_text("7");
    p.key(Key::Enter, Modifiers::NONE);
    p.frame();
    assert_eq!(p.value_role("Angle", Role::SPIN_BUTTON).as_deref(), Some("10°"), "3+7 is committed to the same rectangle");
}
