//! View › Rotate View and `view.rotate`: the view turns to one of the status bar's preset angles
//! from the menu, or to any angle from the command, and the menu checks the angle the view is turned to.
//! View › Rotate View to Selection (`view.rotateToSelection`) turns the view to the angle of the
//! selection's bounding box.

use serde_json::{Value, json};
use vectorcraft_engine::Session;

use crate::{VectorcraftApp, menus};

include!("../../../ui-egui/src/tests/support/tests/rotateview.rs");

/// These are the status bar's angles and their labels, in the status bar's order.
const ANGLES: [(&str, f64); 12] = [
    ("0°", 0.0),
    ("15°", 15.0),
    ("30°", 30.0),
    ("45°", 45.0),
    ("60°", 60.0),
    ("90°", 90.0),
    ("180°", 180.0),
    ("-15°", -15.0),
    ("-30°", -30.0),
    ("-45°", -45.0),
    ("-60°", -60.0),
    ("-90°", -90.0),
];

/// Send a control request and keep its success/error value for protocol assertions.
fn control_response(app: &mut VectorcraftApp, ctx: &egui::Context, method: &str, params: Value) -> Value {
    let (request, _) = craft::automation::control::ControlRequest::new(method, params);
    let craft::automation::control::Reply::Done(reply) = crate::control::handle(app, ctx, &request) else { panic!("not done") };
    reply
}

/// Returns the labels of the View › Rotate View items that are checked.
fn checked(app: &VectorcraftApp) -> Vec<&'static str> {
    ANGLES.iter().filter(|(_, a)| menus::checked(app, "view.rotate", &json!({ "angle": a })) == Some(true)).map(|(l, _)| *l).collect()
}

#[test]
fn view_rotate_turns_the_view_to_any_angle() {
    let mut app = with_document();
    let center = app.view().unwrap().center;
    assert_eq!(app.run("view.rotate", json!({"angle": 30})).unwrap(), json!({"angle": 30.0}));
    let v = app.view().unwrap();
    assert_eq!((v.rotation, v.center), (30.0, center), "it turns about the center of the canvas");
    // Angles are normalized to (-180, 180], as a Rotate View drag normalizes them.
    for (angle, want) in [(390.0, 30.0), (-190.0, 170.0), (-180.0, 180.0), (12.5, 12.5)] {
        assert_eq!(app.run("view.rotate", json!({ "angle": angle })).unwrap(), json!({ "angle": want }), "{angle}");
        assert_eq!(app.view().unwrap().rotation, want, "{angle}");
    }
    for p in [json!({"angle": "x"}), json!({}), json!({"angle": null})] {
        assert_eq!(app.run("view.rotate", p.clone()).unwrap_err(), "`angle` must be a number", "{p}");
    }
    assert_eq!(app.view().unwrap().rotation, 12.5, "an error leaves the view as it was");
    let mut empty = VectorcraftApp::new(Session::new(), crate::Services::default());
    assert_eq!(empty.run("view.rotate", json!({"angle": 30})).unwrap_err(), "no document");
}

/// MCP's `pointer_gesture` reaches `ui.pointer`: view tools must turn the canvas there too,
/// rather than silently sending the gesture to the engine's no-op tool.
#[test]
fn control_rotate_view_gesture_turns_the_canvas_and_reset_restores_it() {
    let mut app = with_document();
    let ctx = crate::testing::ui_context();
    super::synthetic::key_frame(&mut app, &ctx, vec![]);
    let view = app.view_mut().unwrap();
    view.center = craft_geom::Point::new(200.0, 150.0);
    view.zoom = 1.0;
    let revision = app.session.active().unwrap().revision;
    let send = super::synthetic::control;
    send(&mut app, &ctx, "ui.tool.select", json!({"tool": "rotateView"}));
    send(&mut app, &ctx, "ui.pointer", json!({"events": [{"kind": "down", "x": 300, "y": 150}]}));
    let mut frame = ctx.run_ui(Default::default(), |_| {});
    frame.textures_delta.clear();
    send(
        &mut app,
        &ctx,
        "ui.pointer",
        json!({"events": [
            {"kind": "drag", "x": 200, "y": 250},
            {"kind": "up", "x": 200, "y": 250}
        ]}),
    );
    let view = app.view().unwrap();
    assert!((view.rotation - 90.0).abs() < 1e-3, "{}", view.rotation);
    assert_eq!(view.center, craft_geom::Point::new(200.0, 150.0));
    assert_eq!(view.zoom, 1.0);
    assert_eq!(app.session.active().unwrap().revision, revision, "navigation does not edit the document");
    let reset = control_response(&mut app, &ctx, "engine.execute", json!({"command": "view.rotateReset", "params": {}}));
    assert_eq!(reset["ok"], true);
    assert!(reset["result"].is_null());
    assert_eq!(app.view().unwrap().rotation, 0.0);
}

/// Repeated document points stay fixed across requests, including Shift snapping from a turned view.
#[test]
fn control_rotate_view_keeps_press_coordinates_and_shift_snapping_across_requests() {
    let mut app = with_document();
    let ctx = crate::testing::ui_context();
    super::synthetic::key_frame(&mut app, &ctx, vec![]);
    let view = app.view_mut().unwrap();
    view.center = craft_geom::Point::new(200.0, 150.0);
    view.zoom = 1.0;
    view.rotation = 30.0;
    let send = super::synthetic::control;
    send(&mut app, &ctx, "ui.tool.select", json!({"tool": "rotateView"}));
    send(&mut app, &ctx, "ui.pointer", json!({"events": [{"kind": "down", "x": 300, "y": 150}]}));
    let angle = 20_f64.to_radians();
    let (x, y) = (200.0 + 100.0 * angle.cos(), 150.0 + 100.0 * angle.sin());
    for _ in 0..2 {
        send(&mut app, &ctx, "ui.pointer", json!({"mods": {"shift": true}, "events": [{"kind": "drag", "x": x, "y": y}]}));
        assert_eq!(app.view().unwrap().rotation, 45.0, "the same document point does not turn again as the view changes");
    }
    // Null `mods` keep the default, as an omitted value does.
    send(&mut app, &ctx, "ui.pointer", json!({"mods": null, "events": [{"kind": "up", "x": x, "y": y, "mods": null}]}));
    assert_eq!(app.view().unwrap().rotation, 45.0);
}

/// Invalid coordinates and document changes cannot turn a different view.
#[test]
fn control_rotate_view_rejects_nonfinite_positions_and_a_changed_document() {
    let mut app = with_document();
    let ctx = crate::testing::ui_context();
    super::synthetic::key_frame(&mut app, &ctx, vec![]);
    let send = super::synthetic::control;
    send(&mut app, &ctx, "ui.tool.select", json!({"tool": "rotateView"}));
    let reply = control_response(&mut app, &ctx, "ui.pointer", json!({"events": [{"kind": "down", "x": 1e300, "y": 0}]}));
    assert_eq!(reply["ok"], false);
    assert_eq!(app.view().unwrap().rotation, 0.0);
    send(&mut app, &ctx, "ui.pointer", json!({"events": [{"kind": "down", "x": 300, "y": 150}]}));
    app.run("file.new", json!({})).unwrap();
    let reply = control_response(&mut app, &ctx, "ui.pointer", json!({"events": [{"kind": "drag", "x": 200, "y": 250}]}));
    assert_eq!(reply["ok"], false);
    assert_eq!(app.view().unwrap().rotation, 0.0);
}

/// An invalid packet leaves the angle unchanged and requires a fresh press, including errors
/// after an otherwise valid drag and malformed releases or hovers.
#[test]
fn control_rotate_view_rejects_malformed_packets_without_leaving_a_press() {
    let drag = json!({"kind": "drag", "x": 200, "y": 250});
    for packet in [
        json!({"events": [drag.clone(), {"kind": "drag", "y": 250}]}),
        json!({"events": [drag.clone(), {"kind": "drag", "x": "200", "y": 250}]}),
        json!({"events": [drag.clone(), {"kind": "drag", "x": 200, "y": 250, "mods": {"shift": "yes"}}]}),
        json!({"mods": "shift", "events": [drag.clone()]}),
        json!({"events": [drag.clone(), {"kind": "drag", "x": 200, "y": 250, "mods": {"unknown": true}}]}),
        json!({"events": [drag.clone(), {"kind": "drag", "x": 1e300, "y": 250}]}),
        json!({"events": [drag.clone(), {"kind": "up", "x": 1e300, "y": 250}]}),
        json!({"events": [drag.clone(), {"kind": "move", "x": 1e300, "y": 250}]}),
        json!({"events": [drag.clone(), {"kind": "doubleclick", "x": 1e300, "y": 250}]}),
        json!({"events": [drag.clone(), {"kind": "wiggle", "x": 200, "y": 250}]}),
        json!({"events": [drag.clone(), {"kind": "drag", "x": 200, "y": 250, "space": "window"}]}),
        json!({"events": null}),
    ] {
        let mut app = with_document();
        let ctx = crate::testing::ui_context();
        super::synthetic::key_frame(&mut app, &ctx, vec![]);
        let view = app.view_mut().unwrap();
        view.center = craft_geom::Point::new(200.0, 150.0);
        view.zoom = 1.0;
        super::synthetic::control(&mut app, &ctx, "ui.tool.select", json!({"tool": "rotateView"}));
        super::synthetic::control(&mut app, &ctx, "ui.pointer", json!({"events": [{"kind": "down", "x": 300, "y": 150}]}));
        let reply = control_response(&mut app, &ctx, "ui.pointer", packet.clone());
        assert_eq!(reply["ok"], false, "{packet}: {reply}");
        assert_eq!(app.view().unwrap().rotation, 0.0, "{packet}");
        let resume = control_response(&mut app, &ctx, "ui.pointer", json!({"events": [drag.clone()]}));
        assert_eq!(resume["ok"], false, "a failed packet cancels its press: {packet}");
        assert_eq!(app.view().unwrap().rotation, 0.0);
    }
}

/// Screen-space gestures survive frames, stop on release or a tool change, and start afresh
/// from the current angle. A press at the pivot uses the same finite convention as the mouse.
#[test]
fn control_rotate_view_screen_events_require_a_live_press() {
    let mut app = with_document();
    let ctx = crate::testing::ui_context();
    super::synthetic::key_frame(&mut app, &ctx, vec![]);
    let c = app.canvas_view().unwrap().rect.center();
    let view = app.view_mut().unwrap();
    view.center = craft_geom::Point::new(1200.0, 900.0);
    view.zoom = 2.0;
    let send = super::synthetic::control;
    send(&mut app, &ctx, "ui.tool.select", json!({"tool": "rotateView"}));
    let (down_at, drag_at) = (c + egui::vec2(100.0, 0.0), c + egui::vec2(0.0, 100.0));
    let down = json!({"events": [{"kind": "down", "x": down_at.x, "y": down_at.y, "space": "screen"}]});
    let drag = json!({"events": [{"kind": "drag", "x": drag_at.x, "y": drag_at.y, "space": "screen"}]});
    assert_eq!(control_response(&mut app, &ctx, "ui.pointer", drag.clone())["ok"], false);
    send(&mut app, &ctx, "ui.pointer", down.clone());
    let mut frame = ctx.run_ui(Default::default(), |_| {});
    frame.textures_delta.clear();
    send(&mut app, &ctx, "ui.pointer", drag.clone());
    assert!((app.view().unwrap().rotation - 90.0).abs() < 1e-3);
    send(&mut app, &ctx, "ui.pointer", json!({"events": [{"kind": "up", "x": drag_at.x, "y": drag_at.y, "space": "screen"}]}));
    assert_eq!(control_response(&mut app, &ctx, "ui.pointer", drag.clone())["ok"], false, "release ends the press");
    send(&mut app, &ctx, "ui.pointer", down.clone());
    send(&mut app, &ctx, "ui.tool.select", json!({"tool": "selection"}));
    send(&mut app, &ctx, "ui.tool.select", json!({"tool": "rotateView"}));
    assert_eq!(control_response(&mut app, &ctx, "ui.pointer", drag.clone())["ok"], false, "a tool change ends the press");
    send(&mut app, &ctx, "ui.pointer", down);
    send(&mut app, &ctx, "ui.pointer", drag);
    assert!((app.view().unwrap().rotation.abs() - 180.0).abs() < 1e-3, "a new press starts at the current angle");
    let before = app.view().unwrap().rotation;
    let right = c + egui::vec2(100.0, 0.0);
    send(&mut app, &ctx, "ui.pointer", json!({"events": [{"kind": "down", "x": c.x, "y": c.y, "space": "screen"}]}));
    send(&mut app, &ctx, "ui.pointer", json!({"events": [{"kind": "drag", "x": right.x, "y": right.y, "space": "screen"}]}));
    assert!(app.view().unwrap().rotation.is_finite());
    assert!((app.view().unwrap().rotation - before).abs() < 1e-3);
}

#[test]
fn the_view_menu_lists_the_status_bar_angles_and_checks_the_current_one() {
    let mut app = with_document();
    let entries = menus::menu_entries(&app);
    let at = entries.iter().position(|e| e.path == ["View", "Rotate View"]).expect("View › Rotate View");
    let items = &entries[at..at + ANGLES.len()];

    app.run("view.rotate", json!({"angle": 30})).unwrap();
    assert_eq!(checked(&app), ["30°"]);
    app.run("view.rotate", json!({"angle": 17})).unwrap();
    assert!(checked(&app).is_empty());
    // Every item stays a check item, unchecked, while the view is at another angle.
    assert!(ANGLES.iter().all(|(_, a)| menus::checked(&app, "view.rotate", &json!({ "angle": a })) == Some(false)));
    // A click on 180° runs its command.
    let item = &items[6];
    let (id, p) = menus::click_target(&item.label, item.command.as_deref().unwrap(), &item.params);
    menus::invoke(&mut app, &id, p);
    assert_eq!(app.view().unwrap().rotation, 180.0);
    assert_eq!(checked(&app), ["180°"]);
}

/// Selects the object `id` alone and turns it by `angle` degrees.
fn turn(app: &mut VectorcraftApp, id: &Value, angle: f64) {
    app.run("select.set", json!({ "ids": [id] })).unwrap();
    app.run("object.rotate", json!({ "angle": angle })).unwrap();
}

/// Says whether the sides of the selection's bounding box run across and down the window, as the
/// canvas draws the box in the active view.
fn square_on_screen(app: &VectorcraftApp) -> bool {
    let st = app.session.active().unwrap();
    let corners = st.doc.oriented_bounds(&st.selection.objects, false).unwrap().corners();
    let to_screen = app.canvas_view().unwrap().affine();
    let [a, b, c, _] = corners.map(|p| to_screen * p);
    let (top, side) = (b - a, c - b);
    top.x.abs() > 1.0 && top.y.abs() < 1e-6 && side.x.abs() < 1e-6 && side.y.abs() > 1.0
}

/// Runs Rotate View to Selection and returns the angle it reports, after checking that the view is
/// turned to that angle and that it is the selection's angle `document.inspect` reports.
fn rotate_to_selection(app: &mut VectorcraftApp) -> f64 {
    let shared = app.run("document.inspect", json!({})).unwrap()["selectionRotation"].as_f64().unwrap();
    let angle = app.run("view.rotateToSelection", json!({})).unwrap()["angle"].as_f64().unwrap();
    assert_eq!((angle, app.view().unwrap().rotation), (shared, shared));
    angle
}

#[test]
fn rotate_view_to_selection_squares_the_view_to_the_selected_object() {
    let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
    let mut app = with_document();
    super::synthetic::key_frame(&mut app, &crate::testing::ui_context(), vec![]);
    let id = rectangle(&mut app, 40.0);
    turn(&mut app, &id, 30.0);
    let (zoom, center) = (app.view().unwrap().zoom, app.view().unwrap().center);
    assert!(!square_on_screen(&app), "the box stands at 30° before the view turns");
    let angle = rotate_to_selection(&mut app);
    assert!(near(angle, 30.0), "{angle}");
    let v = app.view().unwrap();
    assert_eq!((v.zoom, v.center), (zoom, center), "the view turns about the center of the canvas");
    assert!(square_on_screen(&app));

    // Point type turned the other way squares the view the same way.
    let text = app.run("text.create", json!({"x": 300, "y": 300, "text": "Turned"})).unwrap()["id"].clone();
    turn(&mut app, &text, -50.0);
    let angle = rotate_to_selection(&mut app);
    assert!(near(angle, -50.0), "{angle}");
    assert!(square_on_screen(&app));

    // Objects turned to different angles share no angle: the view turns back to 0.
    let other = rectangle(&mut app, 400.0);
    turn(&mut app, &other, 45.0);
    app.run("select.set", json!({ "ids": [id, other] })).unwrap();
    assert_eq!(rotate_to_selection(&mut app), 0.0);
    assert!(square_on_screen(&app));
}
