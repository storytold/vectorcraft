use crate::VectorcraftApp;
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_tools::distort::perspective::widget::WidgetCorner;

/// The text of docs/control-protocol.md that the next test sends.
const CONTROL_OPTIONS: [&str; 3] = [
    "`perspectiveGridOptions` (fields `show`, `position`: `topLeft`, `topRight`, `bottomLeft`, `bottomRight`",
    "taking input only while `show` is true",
    "Automatic Plane Positioning's `anchorPoint` and `gridlineIntersection`, each true or false",
];

/// Perspective Grid Options answered with the requests docs/control-protocol.md gives, sent through the control
/// channel: the dialog lists `show`, `position`, `anchorPoint` and `gridlineIntersection`, `position` takes a corner
/// name only while `show` is true, and OK saves the four.
#[test]
fn the_documented_perspective_grid_options_fields_are_the_ones_it_lists() {
    crate::testing::assert_documented("docs/control-protocol.md", include_str!("../../../../../docs/control-protocol.md"), &CONTROL_OPTIONS);
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.prefs.perspective_widget.show = false;
    app.session.prefs.perspective_widget.anchor_point = true;
    app.session.prefs.perspective_widget.gridline_intersection = false;
    app.session.prefs.perspective_widget.position = WidgetCorner::BottomLeft;
    app.run("tool.options", json!({"tool": "perspectiveGrid"})).unwrap();
    let ctx = app.ui_ctx.clone().unwrap();
    let listed = crate::control::inspect(&app, &ctx)["dialogs"].as_array().and_then(|d| d.last().cloned()).expect("the dialog is listed");
    assert_eq!(listed["key"], "perspectiveGridOptions", "{listed}");
    let mut fields: Vec<&str> = listed["fields"].as_object().expect("fields").keys().map(String::as_str).collect();
    fields.sort_unstable();
    assert_eq!(fields, ["anchorPoint", "gridlineIntersection", "position", "show"], "{listed}");
    let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "position", "value": "topRight"}));
    assert_eq!(r["ok"], false, "`position` takes no input while `show` is false: {r}");
    let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "show", "value": true}));
    assert_eq!(r["ok"], true, "{r}");
    let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "position", "value": 2}));
    assert_eq!(r["ok"], false, "`position` takes a corner name, not an index: {r}");
    for (method, params) in [
        ("ui.dialog.set", json!({"field": "position", "value": "topRight"})),
        ("ui.dialog.set", json!({"field": "anchorPoint", "value": false})),
        ("ui.dialog.set", json!({"field": "gridlineIntersection", "value": true})),
        ("ui.dialog.confirm", json!({})),
    ] {
        let r = crate::testing::control_reply(&mut app, method, params.clone());
        assert_eq!(r["ok"], true, "{method} {params} is refused: {r}");
    }
    let saved = app.session.prefs.perspective_widget;
    assert_eq!(
        (saved.show, saved.position, saved.anchor_point, saved.gridline_intersection),
        (true, WidgetCorner::TopRight, false, true),
        "OK saves the four fields"
    );
}
