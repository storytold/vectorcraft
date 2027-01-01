//! View › Rotate View and `view.rotate`: the view turns to one of the status bar's preset angles
//! from the menu, or to any angle from the command, and the menu checks the angle the view is turned to.
//! View › Rotate View to Selection (`view.rotateToSelection`) turns the view to the angle of the
//! selection's bounding box.

use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use crate::{VectorcraftApp, menus};

/// These are the status bar's angles and their labels, in the status bar's order.
const ANGLES: &[(&str, f64)] = &[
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

fn with_document() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), crate::Services::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app
}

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
        // A `leave`, which needs no position, keeps the press.
        send(&mut app, &ctx, "ui.pointer", json!({"events": [{"kind": "leave"}]}));
    }
    // Null `mods` and `space` keep the default, as an omitted value does.
    send(&mut app, &ctx, "ui.pointer", json!({"mods": null, "events": [{"kind": "up", "x": x, "y": y, "mods": null, "space": null}]}));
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

/// Rotate View with no angle, as the command palette runs it, opens a dialog with the view's angle
/// filled in, and OK turns the view to the angle entered.
#[test]
fn rotate_view_without_an_angle_asks_for_one() {
    assert!(crate::palette::items().iter().any(|(label, id)| (label.as_str(), id.as_str()) == ("Rotate View", "view.rotate")));
    // The dialog opens on the window's host.
    let mut app = crate::testing::windowed(with_document());
    app.run("view.rotate", json!({"angle": 30})).unwrap();
    menus::invoke(&mut app, "view.rotate", json!({}));
    assert!(app.any_dialog_open(), "Rotate View dialog");
    let dialog = super::picks::open_dialogs(&app).pop().expect("the Rotate View dialog").id;
    super::picks::answer_dialog(&mut app, dialog, &[("angle", json!(-45))], true);
    assert!(!app.any_dialog_open());
    assert_eq!(app.view().unwrap().rotation, -45.0);
    // Without a document no dialog opens, and the status bar shows "no document".
    let mut empty = VectorcraftApp::new(Session::new(), crate::Services::default());
    menus::invoke(&mut empty, "view.rotate", json!({}));
    assert!(!empty.any_dialog_open());
    assert_eq!(empty.ui.status, "no document");
}

/// A shortcut given to Rotate View without an angle opens its dialog with the view's angle filled in, and the view
/// keeps that angle.
#[test]
fn a_bare_rotate_view_shortcut_opens_the_dialog_at_the_current_angle() {
    let mut w = Window::new();
    let angle = 30.0;
    w.app.run("view.rotate", json!({ "angle": angle })).unwrap();
    w.app.run("shortcuts.set", json!({"id": "view.rotate", "shortcut": "F11", "force": true})).unwrap();
    w.after(0.0, vec![]);
    w.after(0.0, key(egui::Key::F11, false));
    w.after(0.0, vec![]);
    let dialog = super::picks::open_dialogs(&w.app).pop().expect("the Rotate View dialog");
    assert_eq!(dialog.fields.expect("Rotate View fields")["angle"].as_f64(), Some(angle));
    assert_eq!(w.rotation(), angle);
}

/// Selects the object `id` alone and turns it by `angle` degrees.
fn turn(app: &mut VectorcraftApp, id: &Value, angle: f64) {
    app.run("select.set", json!({ "ids": [id] })).unwrap();
    app.run("object.rotate", json!({ "angle": angle })).unwrap();
}

/// Draws a 120 × 60 pt rectangle at `x` and returns its id.
fn rectangle(app: &mut VectorcraftApp, x: f64) -> Value {
    app.run("shape.rectangle", json!({"x": x, "y": 80, "width": 120, "height": 60})).unwrap()["id"].clone()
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

/// The Rotate View compass of a turned view sits clear of the vertical scroll bar, so the bar does not cover it.
#[test]
fn the_rotate_view_compass_is_clear_of_the_vertical_scroll_bar() {
    let mut w = Window::new();
    w.ctx.enable_accesskit();
    w.after(0.0, vec![]);
    let out = w.after(0.0, vec![]);
    let nodes = out.platform_output.accesskit_update.as_ref().map_or(&[][..], |u| &u.nodes[..]);
    let bounds = |label: &str| {
        nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label))
            .and_then(|(_, n)| n.bounds())
            .map(|b| egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32)))
            .unwrap_or_else(|| panic!("no {label} in the access tree"))
    };
    let (compass, bar) = (bounds("Rotation compass"), bounds("Vertical scroll bar"));
    assert!(compass.right() <= bar.left(), "the compass {compass:?} reaches under the scroll bar {bar:?}");
}

/// The window, with a 400 × 300 document whose view is turned to 30°, and the Selection tool. Each
/// frame comes the given number of seconds, zero or more, after the one before it.
struct Window {
    app: VectorcraftApp,
    ctx: egui::Context,
    time: f64,
}

impl Window {
    fn new() -> Self {
        let mut w = Self { app: with_document(), ctx: crate::testing::ui_context(), time: 0.0 };
        w.app.select_tool("selection");
        w.app.run("view.rotate", json!({"angle": 30})).unwrap();
        w.after(0.0, vec![]);
        w.after(0.0, vec![]);
        w
    }

    /// One headless frame of the whole window, `seconds` after the last one, with `events`. The window is wide enough
    /// for the docked panels and a canvas the clicks below land on.
    fn after(&mut self, seconds: f64, events: Vec<egui::Event>) -> egui::FullOutput {
        self.time += seconds;
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0));
        let raw = egui::RawInput { screen_rect: Some(rect), time: Some(self.time), events, ..Default::default() };

        crate::testing::app_frame(&mut self.app, &self.ctx, raw)
    }

    /// A press and release of Escape, `seconds` after the last frame.
    fn escape(&mut self, seconds: f64) {
        self.after(seconds, key(egui::Key::Escape, false));
    }

    /// A press of `button` at `pos` and its release, a frame each, `seconds` after the last frame.
    fn click(&mut self, seconds: f64, button: egui::PointerButton, pos: egui::Pos2) {
        let press = |pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() };
        self.after(seconds, vec![egui::Event::PointerMoved(pos), press(true)]);
        self.after(0.0, vec![press(false)]);
    }

    fn rotation(&self) -> f64 {
        self.app.view().unwrap().rotation
    }
}

/// A press and release of `key`. With `repeat`, the press is a key repeat.
fn key(key: egui::Key, repeat: bool) -> Vec<egui::Event> {
    [true, false].map(|pressed| egui::Event::Key { key, physical_key: None, pressed, repeat, modifiers: Default::default() }).to_vec()
}

fn selected(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().selection.objects.len()
}

/// Shift+Escape, which a Space+Shift drag leaves held.
fn shift_escape() -> Vec<egui::Event> {
    [true, false]
        .map(|pressed| egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::SHIFT })
        .to_vec()
}

/// With a tool other than Rotate View, one Escape leaves a rotated view as it is and the second
/// Escape in a row resets it, with or without a selected object, which stays selected. Shift held
/// down with it (as after a Space+Shift drag) does not change that, the repeats of a held Escape
/// are not a second press, the Escapes of one frame count as one press, and keys that arrive in one
/// frame count in the order they came. With the Rotate View tool one Escape resets the view.
#[test]
fn two_escapes_reset_a_rotated_view_with_another_tool() {
    let mut w = Window::new();
    w.escape(0.0);
    assert_eq!(w.rotation(), 30.0, "one Escape with the Selection tool and nothing selected");
    w.escape(0.5);
    assert_eq!(w.rotation(), 0.0, "the second Escape resets the view");

    let mut w = Window::new();
    w.app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap();
    w.after(0.0, vec![]);
    assert_eq!(selected(&w.app), 1);
    w.escape(0.0);
    assert_eq!((w.rotation(), selected(&w.app)), (30.0, 1), "one Escape with a selected object");
    w.escape(0.0);
    assert_eq!((w.rotation(), selected(&w.app)), (0.0, 1), "the second resets the view, and the object stays selected");

    let mut w = Window::new();
    w.after(0.0, shift_escape());
    assert_eq!(w.rotation(), 30.0, "one Shift+Escape");
    w.after(0.0, shift_escape());
    assert_eq!(w.rotation(), 0.0, "two Shift+Escape presses");

    let mut w = Window::new();
    w.after(0.0, vec![key(egui::Key::Escape, false)[0].clone()]);
    for _ in 0..5 {
        w.after(0.1, vec![key(egui::Key::Escape, true)[0].clone()]);
    }
    w.after(0.1, vec![key(egui::Key::Escape, false)[1].clone()]);
    assert_eq!(w.rotation(), 30.0, "a held Escape and its repeats are one press");
    w.escape(0.5);
    assert_eq!(w.rotation(), 0.0, "the next press after a held Escape is the second");

    let mut w = Window::new();
    let escape = key(egui::Key::Escape, false);
    w.after(0.0, vec![escape[0].clone()]);
    w.after(0.1, key(egui::Key::ArrowRight, false));
    for _ in 0..5 {
        w.after(0.1, vec![escape[0].clone()]);
    }
    w.after(0.1, vec![escape[1].clone()]);
    w.escape(0.5);
    assert_eq!(w.rotation(), 30.0, "native repeats after an arrow key leave the count cleared");
    w.escape(0.5);
    assert_eq!(w.rotation(), 0.0, "two fresh presses after the interruption reset the view");

    let mut w = Window::new();
    w.after(0.0, [key(egui::Key::Escape, false), key(egui::Key::Escape, false)].concat());
    assert_eq!(w.rotation(), 30.0, "two Escape presses that arrive in one frame count as one");
    w.escape(0.5);
    assert_eq!(w.rotation(), 0.0, "the Escape after them is the second");

    let mut w = Window::new();
    w.escape(0.0);
    w.after(0.5, [key(egui::Key::ArrowRight, false), key(egui::Key::Escape, false)].concat());
    assert_eq!(w.rotation(), 30.0, "an arrow key before the second Escape in the same frame");

    let mut w = Window::new();
    w.after(0.0, [key(egui::Key::Escape, false), key(egui::Key::ArrowRight, false)].concat());
    w.escape(0.5);
    assert_eq!(w.rotation(), 30.0, "an arrow key after the first Escape in the same frame");

    let mut w = Window::new();
    w.escape(0.0);
    w.after(0.5, [key(egui::Key::Escape, false), key(egui::Key::ArrowRight, false)].concat());
    assert_eq!(w.rotation(), 0.0, "an arrow key after the second Escape in the same frame");

    let mut w = Window::new();
    w.app.select_tool("rotateView");
    w.escape(0.0);
    assert_eq!(w.rotation(), 0.0, "one Escape with the Rotate View tool");

    // A hover highlight that the Escape clears does not count as something it ends: with Escape
    // Deselects on, the first Escape deselects and leaves the view.
    let mut w = Window::new();
    w.app.run("prefs.set", json!({"key": "escapeDeselects", "value": true})).unwrap();
    w.app.run("shape.rectangle", json!({"x": 150, "y": 100, "width": 120, "height": 80})).unwrap();
    // The new object is the selection, to be put on the path under the pointer.
    w.app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap();
    w.app.select_tool("objectsOnPath");
    w.after(0.0, vec![]);
    let over = {
        let p = w.app.canvas_view().unwrap().affine() * craft_geom::Point::new(150.0, 140.0);
        egui::pos2(p.x as f32, p.y as f32)
    };
    assert!(w.app.canvas_view().unwrap().rect.contains(over), "the path's left edge is on the canvas");
    w.after(0.0, vec![egui::Event::PointerMoved(over)]);
    w.after(0.0, vec![]);
    assert!(!w.app.session.overlays(w.app.view_info()).is_empty(), "Objects on Path highlights the path under the pointer");
    assert_eq!(selected(&w.app), 1);
    w.escape(0.0);
    assert_eq!((selected(&w.app), w.rotation()), (0, 30.0), "one Escape with Objects on Path hovering deselects");
    w.escape(0.0);
    assert_eq!(w.rotation(), 0.0, "two Escapes with Objects on Path");
}

/// With another tool, a click, another key, a change of tool or a new angle between two Escapes
/// starts the count again. View › Reset Rotate View and its shortcut Shift+Cmd+1 reset the view
/// with any tool.
#[test]
fn only_two_escapes_in_a_row_reset_the_view() {
    let mut w = Window::new();
    let empty = w.app.canvas_view().unwrap().rect.left_top() + egui::vec2(20.0, 20.0);
    w.escape(0.0);
    w.click(0.5, egui::PointerButton::Primary, empty);
    w.escape(0.5);
    assert_eq!(w.rotation(), 30.0, "a click between the two");
    w.escape(0.5);
    assert_eq!(w.rotation(), 0.0, "the Escape after it is the second in a row");

    let mut w = Window::new();
    w.escape(0.0);
    w.after(0.5, key(egui::Key::ArrowRight, false));
    w.escape(0.5);
    assert_eq!(w.rotation(), 30.0, "an arrow key between the two");

    let mut w = Window::new();
    w.escape(0.0);
    w.app.select_tool("directSelection");
    w.escape(0.5);
    assert_eq!(w.rotation(), 30.0, "another tool chosen between the two");
    w.escape(0.5);
    assert_eq!(w.rotation(), 0.0, "two Escapes with the Direct Selection tool");

    let mut w = Window::new();
    w.escape(0.0);
    w.app.run("view.rotate", json!({"angle": 45})).unwrap();
    w.escape(0.5);
    assert_eq!(w.rotation(), 45.0, "a new angle between the two");

    let mut w = Window::new();
    menus::invoke(&mut w.app, "view.rotateReset", json!({}));
    w.after(0.0, vec![]);
    assert_eq!(w.rotation(), 0.0, "Reset Rotate View with the Selection tool");

    let mut w = Window::new();
    let reset_keys = [true, false].map(|pressed| egui::Event::Key {
        key: egui::Key::Num1,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
    });
    w.after(0.0, reset_keys.to_vec());
    w.after(0.0, vec![]);
    assert_eq!(w.rotation(), 0.0, "Shift+Cmd+1 with the Selection tool");
}

/// With another tool, the window losing focus between two Escapes starts the count again.
#[test]
fn losing_window_focus_starts_the_escape_count_again() {
    let mut w = Window::new();
    w.escape(0.0);
    w.after(0.5, vec![egui::Event::WindowFocused(false)]);
    w.after(0.5, vec![egui::Event::WindowFocused(true)]);
    w.escape(0.5);
    assert_eq!(w.rotation(), 30.0, "the first Escape after focus returns keeps the rotation");
    w.escape(0.5);
    assert_eq!(w.rotation(), 0.0, "the second Escape after focus returns resets the view");

    let mut w = Window::new();
    w.after(0.0, [key(egui::Key::Escape, false), vec![egui::Event::WindowFocused(false)]].concat());
    w.after(0.5, vec![egui::Event::WindowFocused(true)]);
    w.escape(0.5);
    assert_eq!(w.rotation(), 30.0, "an Escape in the frame that loses focus is not the first of two");
}

/// Shift+Escape assigned to a command is another shortcut, so it starts the count again. The repeats
/// of a held Escape do not, even with Shift pressed while it is held.
#[test]
fn shift_escape_assigned_to_a_shortcut_interrupts_two_escapes() {
    let mut w = Window::new();
    w.app.run("shortcuts.set", json!({"id": "view.grid", "shortcut": "Shift+Escape", "force": true})).unwrap();
    w.after(0.0, vec![]);
    let grid = w.app.ui.view.grid;

    w.escape(0.0);
    w.after(0.0, shift_escape());
    assert_ne!(w.app.ui.view.grid, grid, "Shift+Escape runs the assigned command");
    w.escape(0.0);
    assert_eq!(w.rotation(), 30.0, "the assigned shortcut interrupted the pair");
    w.escape(0.0);
    assert_eq!(w.rotation(), 0.0, "two plain Escape presses reset the view");

    w.app.run("view.rotate", json!({"angle": 30})).unwrap();
    let escape = key(egui::Key::Escape, false);
    w.after(0.0, vec![escape[0].clone()]);
    w.after(0.0, vec![shift_escape()[0].clone()]);
    w.after(0.0, vec![escape[1].clone()]);
    assert_eq!(w.rotation(), 30.0, "a repeat with Shift held keeps the rotation");
    w.escape(0.0);
    assert_eq!(w.rotation(), 0.0, "the repeat did not interrupt the pair");
}

/// A tool, document or angle that changes and changes back between two Escapes starts the count again.
#[test]
fn a_pass_with_a_different_tool_document_or_angle_interrupts_two_escapes() {
    for (tool, tab, angle) in [("directSelection", 0, 30), ("selection", 1, 30), ("selection", 0, 45)] {
        let mut w = Window::new();
        w.app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        assert!(w.app.session.set_active(0));
        w.after(0.0, vec![]);
        w.escape(0.0);
        assert!(w.app.session.set_active(tab));
        w.app.select_tool(tool);
        w.app.run("view.rotate", json!({"angle": angle})).unwrap();
        w.after(0.0, vec![]);
        assert!(w.app.session.set_active(0));
        w.app.select_tool("selection");
        w.app.run("view.rotate", json!({"angle": 30})).unwrap();
        w.escape(0.0);
        assert_eq!(w.rotation(), 30.0, "{tool}, tab {tab}, {angle}° interrupted the pair");
        w.escape(0.0);
        assert_eq!(w.rotation(), 0.0, "two Escape presses after the change reset the view");
    }
}

/// An Escape that cancels a Selection tool move on the canvas leaves the view as it is and is the
/// first of two: after the release, the next Escape resets the view.
#[test]
fn escape_that_cancels_a_drag_is_the_first_of_two() {
    let mut w = Window::new();
    let id = rectangle(&mut w.app, 0.0);
    let id = vectorcraft_doc::NodeId(id.as_u64().unwrap());
    w.after(0.0, vec![]);
    let art = |w: &Window| w.app.session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    let before = art(&w);
    let rect = w.app.canvas_view().unwrap().rect;
    let start = {
        let p = w.app.canvas_view().unwrap().affine() * craft_geom::Point::new((before.x0 + before.x1) / 2.0, (before.y0 + before.y1) / 2.0);
        egui::pos2(p.x as f32, p.y as f32)
    };
    assert!(rect.contains(start), "the rectangle is on the canvas");
    let press = |pressed| egui::Event::PointerButton { pos: start, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    w.after(0.0, vec![egui::Event::PointerMoved(start), press(true)]);
    w.after(0.05, vec![egui::Event::PointerMoved(start + egui::vec2(20.0, 10.0))]);
    w.after(0.05, vec![egui::Event::PointerMoved(start + egui::vec2(40.0, 20.0))]);
    assert_ne!(art(&w), before, "the drag moves the rectangle");
    w.after(0.05, key(egui::Key::Escape, false));
    assert_eq!((art(&w), w.rotation()), (before, 30.0), "Escape cancels the move and leaves the view");
    w.after(0.05, vec![press(false)]);
    w.escape(0.5);
    assert_eq!(w.rotation(), 0.0, "the next Escape resets the view");
}

/// On Windows, an Escape that takes the keyboard off the menu bar F10 selected leaves the view as
/// it is and is the first of two: the next Escape resets the view.
#[test]
fn escape_that_leaves_the_menu_bar_is_the_first_of_two() {
    let mut w = Window::new();
    craft::ui::testing::windows::set_os(&w.ctx, craft::host::target::Os::Windows);
    w.after(0.1, key(egui::Key::F10, false));
    w.after(0.1, vec![]);
    assert!(craft::ui::menu::bar::is_focused(&w.ctx), "F10 selects the menu bar");
    w.escape(0.1);
    w.after(0.1, vec![]);
    assert_eq!((craft::ui::menu::bar::is_focused(&w.ctx), w.rotation()), (false, 30.0), "the Escape leaves the menu bar");
    w.escape(0.1);
    assert_eq!(w.rotation(), 0.0, "the next Escape resets the view");
}

/// An Escape that ends something, such as isolation mode, leaves the view as it is. The next
/// Escape resets it, however long after it comes, unless a click or another key comes between.
#[test]
fn escape_after_ending_isolation_resets_the_view() {
    let isolated_window = || {
        let mut w = Window::new();
        w.app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap();
        w.app.run("shape.rectangle", json!({"x": 80, "y": 20, "width": 40, "height": 40})).unwrap();
        w.app.run("select.all", json!({})).unwrap();
        w.app.run("object.group", json!({})).unwrap();
        menus::invoke(&mut w.app, "object.isolate", json!({}));
        w.after(0.0, vec![]);
        w
    };
    let isolated = |w: &Window| w.app.session.active().unwrap().isolation.is_some();
    let mut w = isolated_window();
    assert!(isolated(&w));
    w.escape(0.0);
    assert_eq!((isolated(&w), w.rotation()), (false, 30.0), "the first Escape leaves isolation mode");
    w.escape(5.0);
    assert_eq!(w.rotation(), 0.0, "the second resets the view 5 s later");

    let mut w = isolated_window();
    let empty = w.app.canvas_view().unwrap().rect.left_top() + egui::vec2(20.0, 20.0);
    w.escape(0.0);
    assert_eq!((isolated(&w), w.rotation()), (false, 30.0));
    w.click(2.0, egui::PointerButton::Primary, empty);
    w.after(0.5, key(egui::Key::ArrowRight, false));
    w.escape(3.0);
    assert_eq!(w.rotation(), 30.0, "after a click and an arrow key between the two");
    w.escape(0.5);
    assert_eq!(w.rotation(), 0.0, "the next Escape is the second in a row");

    let mut w = isolated_window();
    w.app.select_tool("rotateView");
    w.after(0.0, vec![]);
    w.escape(0.0);
    assert_eq!((isolated(&w), w.rotation()), (false, 30.0), "with the Rotate View tool, the first Escape leaves isolation mode");
    w.escape(1.0);
    assert_eq!(w.rotation(), 0.0, "the second resets the view");
}

/// A drag on the canvas with the Rotate View tool selected (Shift+H) turns the view about the
/// canvas centre and keeps the angle after the release, without moving the art.
#[test]
fn rotate_view_tool_drag_on_the_canvas_turns_the_view() {
    let mut w = Window::new();
    w.app.run("view.rotateReset", json!({})).unwrap();
    let id = rectangle(&mut w.app, 20.0);
    let id = vectorcraft_doc::NodeId(id.as_u64().unwrap());
    w.app.select_tool("rotateView");
    w.after(0.0, vec![]);
    let art = |w: &Window| w.app.session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    let view = |w: &Window| (w.app.view().unwrap().center, w.app.view().unwrap().zoom);
    let (before_art, before_view) = (art(&w), view(&w));
    let rect = w.app.canvas_view().unwrap().rect;
    let reach = rect.width().min(rect.height()) / 4.0;
    let (start, end) = (rect.center() + egui::vec2(reach, 0.0), rect.center() + egui::vec2(0.0, reach));
    let press = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    w.after(0.0, vec![egui::Event::PointerMoved(start), press(start, true)]);
    w.after(0.05, vec![egui::Event::PointerMoved(rect.center() + egui::vec2(reach, reach) * 0.7)]);
    w.after(0.05, vec![egui::Event::PointerMoved(end)]);
    let during = w.rotation();
    assert_ne!(during, 0.0, "the held drag turns the view");
    w.after(0.05, vec![press(end, false)]);
    assert_eq!(w.rotation(), during, "the release where the drag stopped keeps its angle");
    assert_eq!(view(&w), before_view, "the view turns about its centre at the same zoom");
    assert_eq!(art(&w), before_art, "turning the view leaves the art where it is");
}

/// As the Rotate View tool's hint says: Shift held during a drag turns the view in 15° steps, and a double-click on the
/// canvas resets the rotation.
#[test]
fn rotate_view_tool_steps_with_shift_and_resets_on_a_double_click() {
    let mut w = Window::new();
    w.app.run("view.rotateReset", json!({})).unwrap();
    w.app.select_tool("rotateView");
    w.after(0.0, vec![]);
    let center = w.app.canvas_view().unwrap().rect.center();
    let at = |deg: f32| center + egui::Vec2::angled(deg.to_radians()) * 100.0;
    let press = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::SHIFT };
    w.after(0.0, vec![egui::Event::ModifiersChanged(egui::Modifiers::SHIFT), egui::Event::PointerMoved(at(0.0)), press(at(0.0), true)]);
    w.after(0.05, vec![egui::Event::PointerMoved(at(10.0))]);
    w.after(0.05, vec![egui::Event::PointerMoved(at(17.0))]);
    assert_eq!(w.rotation(), 15.0, "17° goes to the nearest step, not to 0° or 45°");
    w.after(0.05, vec![press(at(17.0), false)]);
    w.after(0.0, vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)]);
    assert_eq!(w.rotation(), 15.0, "the release keeps the step");
    w.click(2.0, egui::PointerButton::Primary, at(60.0));
    assert_eq!(w.rotation(), 15.0, "one click leaves the rotation");
    w.click(0.1, egui::PointerButton::Primary, at(60.0));
    assert_eq!(w.rotation(), 0.0, "the second click resets it");
}

/// An arrow key with the Rotate View tool selected moves the selected art, as with the other tools,
/// and leaves the view's angle as it is.
#[test]
fn arrow_key_with_the_rotate_view_tool_moves_the_selection() {
    let mut w = Window::new();
    let id = rectangle(&mut w.app, 20.0);
    let id = vectorcraft_doc::NodeId(id.as_u64().unwrap());
    w.app.select_tool("rotateView");
    w.after(0.0, vec![]);
    let art = |w: &Window| w.app.session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    let (before, angle) = (art(&w), w.rotation());
    w.after(0.0, key(egui::Key::ArrowRight, false));
    w.after(0.0, vec![]);
    assert_ne!(art(&w), before, "the arrow moves the selected art");
    assert_eq!(w.rotation(), angle, "the arrow leaves the view's angle");
}

/// A lone Alt tap with the Rotate View tool selected and the canvas holding the keys leaves the
/// menu bar unfocused, as with the other tools. The window runs as on Windows with General › Alt Key
/// Selects the Menu Bar on, where an unclaimed Alt tap focuses the menu bar.
#[test]
fn alt_tap_with_the_rotate_view_tool_keeps_the_keys_on_the_canvas() {
    let mut w = Window::new();
    w.app.session.prefs.alt_selects_menu_bar = true;
    craft::ui::testing::windows::set_os(&w.ctx, craft::host::target::Os::Windows);
    w.app.select_tool("rotateView");
    w.after(0.0, vec![]);
    for clicked in [false, true] {
        if clicked {
            let center = w.app.canvas_view().unwrap().rect.center();
            w.click(0.5, egui::PointerButton::Primary, center);
        }
        w.after(0.5, vec![egui::Event::ModifiersChanged(egui::Modifiers::ALT)]);
        w.after(0.0, vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)]);
        w.after(0.0, vec![]);
        assert!(!craft::ui::menu::bar::is_focused(&w.ctx), "the Alt tap is the canvas's (after a click on the canvas: {clicked})");
    }
}

/// An Escape that ends the path the Pen, the Smart Pen or the Curvature tool is drawing leaves the
/// view as it is, with the rubber band shown or not; the next Escape resets it.
#[test]
fn escape_that_ends_a_path_being_drawn_keeps_the_rotation() {
    for (tool, rubber_band) in [("pen", true), ("pen", false), ("smartPen", true), ("smartPen", false), ("curvature", true)] {
        let mut w = Window::new();
        w.app.session.prefs.pen_rubber_band = rubber_band;
        w.app.select_tool(tool);
        let c = w.app.canvas_view().unwrap().rect.center();
        w.click(0.0, egui::PointerButton::Primary, c);
        w.click(0.1, egui::PointerButton::Primary, c + egui::vec2(60.0, 10.0));
        w.after(0.1, vec![egui::Event::PointerMoved(c + egui::vec2(60.0, 80.0))]);
        assert!(w.app.session.tool_ends_on_escape(w.app.view_info()), "{tool}: a path is being drawn");
        w.escape(0.2);
        assert_eq!(w.rotation(), 30.0, "{tool}, rubber band {rubber_band}: the Escape that ends the path");
        assert!(!w.app.session.tool_ends_on_escape(w.app.view_info()), "{tool}: the path is ended");
        w.escape(3.0);
        assert_eq!(w.rotation(), 0.0, "{tool}, rubber band {rubber_band}: the next Escape");
    }
}

/// A path that is no longer selected is not being drawn: the next Escape ends nothing, and two
/// Escapes reset the view.
#[test]
fn escape_after_deselecting_the_path_resets_the_view() {
    for tool in ["pen", "smartPen", "curvature"] {
        let mut w = Window::new();
        w.app.select_tool(tool);
        let c = w.app.canvas_view().unwrap().rect.center();
        w.click(0.0, egui::PointerButton::Primary, c);
        w.click(0.1, egui::PointerButton::Primary, c + egui::vec2(60.0, 10.0));
        assert!(w.app.session.tool_ends_on_escape(w.app.view_info()), "{tool}: a path is being drawn");
        w.app.run("select.none", json!({})).unwrap();
        assert!(!w.app.session.tool_ends_on_escape(w.app.view_info()), "{tool}: the path is not selected");
        w.escape(0.2);
        assert_eq!(w.rotation(), 30.0, "{tool}: the first Escape has no path to end");
        w.escape(0.2);
        assert_eq!(w.rotation(), 0.0, "{tool}: the second resets the view");
    }
}

/// In isolation mode, an Escape that ends the Pen's path ends only the path: the next Escape leaves
/// isolation mode, and the one after it resets the view.
#[test]
fn escape_ends_one_thing_at_a_time() {
    let mut w = Window::new();
    w.app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap();
    w.app.run("shape.rectangle", json!({"x": 80, "y": 20, "width": 40, "height": 40})).unwrap();
    w.app.run("select.all", json!({})).unwrap();
    w.app.run("object.group", json!({})).unwrap();
    menus::invoke(&mut w.app, "object.isolate", json!({}));
    w.after(0.0, vec![]);
    let isolated = |w: &Window| w.app.session.active().unwrap().isolation.is_some();
    assert!(isolated(&w));
    w.app.select_tool("pen");
    let c = w.app.canvas_view().unwrap().rect.center();
    w.click(0.0, egui::PointerButton::Primary, c);
    w.click(0.1, egui::PointerButton::Primary, c + egui::vec2(60.0, 10.0));
    assert!(w.app.session.tool_ends_on_escape(w.app.view_info()), "a path is being drawn");
    w.escape(0.2);
    assert!(!w.app.session.tool_ends_on_escape(w.app.view_info()), "the first Escape ends the path");
    assert_eq!((isolated(&w), w.rotation()), (true, 30.0), "and only the path");
    w.escape(0.2);
    assert_eq!((isolated(&w), w.rotation()), (false, 30.0), "the second leaves isolation mode");
    w.escape(0.2);
    assert_eq!(w.rotation(), 0.0, "the third resets the view");
}

/// With Escape Deselects on (#11352), the Pen's path and the rotated view each take an Escape before one deselects.
#[test]
fn the_pens_path_and_a_rotated_view_end_before_escape_deselects() {
    let mut w = Window::new();
    w.app.run("prefs.set", json!({"key": "escapeDeselects", "value": true})).unwrap();
    w.app.select_tool("pen");
    let c = w.app.canvas_view().unwrap().rect.center();
    w.click(0.0, egui::PointerButton::Primary, c);
    w.click(0.1, egui::PointerButton::Primary, c + egui::vec2(60.0, 10.0));
    assert!(w.app.session.tool_ends_on_escape(w.app.view_info()), "a path is being drawn");
    w.escape(0.2);
    assert!(!w.app.session.tool_ends_on_escape(w.app.view_info()), "the first Escape ends the path");
    assert_eq!((selected(&w.app), w.rotation()), (1, 30.0), "and keeps the path selected");
    w.escape(0.2);
    assert_eq!((selected(&w.app), w.rotation()), (1, 0.0), "the second resets the view");
    w.escape(0.2);
    assert_eq!(selected(&w.app), 0, "the third deselects");
}

/// The Escape that leaves the Artboard tool leaves the view as it is; the next resets it.
#[test]
fn escape_after_leaving_the_artboard_tool_resets_the_view() {
    let mut w = Window::new();
    w.app.select_tool("artboard");
    w.escape(0.0);
    assert_eq!((w.app.session.tool_id(), w.rotation()), ("selection", 30.0), "the first Escape leaves the Artboard tool");
    w.escape(5.0);
    assert_eq!(w.rotation(), 0.0, "the next resets the view");
}

/// An Escape that a dialog or a full screen mode takes leaves the view as it is; the next resets it.
#[test]
fn escape_in_a_dialog_or_a_full_screen_mode_keeps_the_rotation() {
    let mut w = Window::new();
    menus::invoke(&mut w.app, "view.rotate", json!({}));
    w.after(0.0, vec![]);
    assert!(w.app.any_dialog_open(), "Rotate View asks for an angle");
    w.escape(0.0);
    // The dialog's Cancel is held: the window's next pass closes it.
    w.after(0.0, vec![]);
    assert_eq!((!w.app.any_dialog_open(), w.rotation()), (true, 30.0), "Escape closes the dialog");
    w.escape(0.5);
    assert_eq!(w.rotation(), 0.0, "the next Escape");

    for mode in [1, 2] {
        let mut w = Window::new();
        w.app.ui.screen_mode = mode;
        w.after(0.0, vec![]);
        w.escape(0.0);
        assert_eq!((w.app.ui.screen_mode, w.rotation()), (0, 30.0), "Escape leaves screen mode {mode}");
        w.escape(0.5);
        assert_eq!(w.rotation(), 0.0, "the next Escape after screen mode {mode}");

        // Shift+Escape does not leave a full screen mode, so two of them reset the view there.
        let mut w = Window::new();
        w.app.ui.screen_mode = mode;
        w.after(0.0, vec![]);
        w.after(0.0, shift_escape());
        assert_eq!((w.app.ui.screen_mode, w.rotation()), (mode, 30.0), "one Shift+Escape in screen mode {mode}");
        w.after(0.0, shift_escape());
        assert_eq!((w.app.ui.screen_mode, w.rotation()), (mode, 0.0), "two Shift+Escape presses in screen mode {mode}");
    }

    let mut w = Window::new();
    w.app.run("view.presentation", json!({})).unwrap();
    w.after(0.0, vec![]);
    assert_eq!(w.app.ui.screen_mode, 3, "Presentation Mode");
    w.escape(0.0);
    assert_eq!((w.app.ui.screen_mode != 3, w.rotation()), (true, 30.0), "Escape leaves Presentation Mode");
    w.escape(0.5);
    assert_eq!(w.rotation(), 0.0, "the next Escape after Presentation Mode");
}
