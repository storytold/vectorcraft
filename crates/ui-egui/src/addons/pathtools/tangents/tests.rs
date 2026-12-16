//! Common Tangents' dialog: the tangent lines, Connect tangents, External's Straight or Curved bridge, Smooth
//! Bridge's command opening it curved, the reach's availability, Cancel and the refusals on the status line.

use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::{BRIDGE, COMMON_TANGENTS};
use crate::addons::dialogs::tests::{confirm, dialog_id, frame, read, set};
use crate::tests::panel_harness::Panel;
use crate::{VectorcraftApp, menus};

fn circle(app: &mut VectorcraftApp, x: f64, r: f64) -> u64 {
    app.run("shape.ellipse", json!({"x": x - r, "y": 100.0 - r, "width": 2.0 * r, "height": 2.0 * r})).unwrap()["id"].as_u64().unwrap()
}

fn circles_app(xs: &[f64]) -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let ids: Vec<u64> = xs.iter().map(|&x| circle(&mut app, x, 10.0)).collect();
    app.run("select.set", json!({"ids": ids})).unwrap();
    app
}

fn geometry(app: &VectorcraftApp) -> Vec<vectorcraft_doc::NodeKind> {
    app.session.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|node| node.kind.clone()).collect()
}

fn steps(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

fn type_number(panel: &mut Panel, label: &str, text: &str) {
    panel.click(label);
    panel.key(egui::Key::A, egui::Modifiers::COMMAND);
    panel.type_text(text);
    panel.key(egui::Key::Tab, egui::Modifiers::NONE);
    panel.frame();
}

/// The geometry the command makes on `xs`'s circles with `params`.
fn expected(xs: &[f64], params: &Value) -> Vec<vectorcraft_doc::NodeKind> {
    let mut app = circles_app(xs);
    app.session.execute(COMMON_TANGENTS, params).unwrap();
    geometry(&app)
}

#[test]
fn the_menu_item_adds_the_tangent_lines_and_only_their_options_take_input() {
    let xs = [100.0, 200.0];
    let mut panel = Panel::new(circles_app(&xs), crate::tests::picks::dialogs);
    let before = steps(&panel.app());
    menus::invoke(&mut panel.app(), COMMON_TANGENTS, Value::Null);
    panel.frame();
    assert!(panel.enabled("Centerline") && panel.enabled("Tangents") && panel.enabled("Connect tangents"));
    assert!(!panel.shows("Radius") && !panel.shows("Straight"), "the bridge's options wait for External");
    panel.click("Centerline");
    panel.frame();
    let id = dialog_id(&panel.app());
    let params = read(&panel.app(), id, super::params);
    assert_eq!(params, json!({"tangents": "all", "centerline": true, "connect": false}));
    assert_eq!(geometry(&panel.app()), expected(&xs, &params), "the preview");
    assert_eq!(geometry(&panel.app()).len(), 2 + 5, "four tangents and the centerline beside the circles");
    panel.click("OK");
    panel.frame();
    assert_eq!(steps(&panel.app()), before + 1);
    assert!(!panel.app().any_dialog_open());
}

#[test]
fn external_shows_straight_or_curved_and_curved_takes_the_bridge_options() {
    let xs = [100.0, 124.0];
    let mut panel = Panel::new(circles_app(&xs), crate::tests::picks::dialogs);
    let before = steps(&panel.app());
    menus::invoke(&mut panel.app(), COMMON_TANGENTS, Value::Null);
    panel.frame();
    let id = dialog_id(&panel.app());
    set(&panel.app(), id, "tangents", json!("external"));
    panel.frame();
    assert!(panel.shows("Straight") && panel.shows("Radius"), "External shows the bridge's options");
    assert!(!panel.enabled("Radius") && !panel.enabled("Keep Originals"), "Straight keeps them unavailable");
    panel.click("Connect tangents");
    panel.frame();
    let straight = read(&panel.app(), id, super::params);
    assert_eq!(straight, json!({"tangents": "external", "centerline": false, "connect": true}));
    assert_eq!(geometry(&panel.app()), expected(&xs, &straight));
    assert_eq!(geometry(&panel.app()).len(), 3, "the circles and one closed shape");

    panel.click("Curved");
    panel.frame();
    assert!(panel.enabled("Radius") && panel.enabled("Keep Originals") && !panel.enabled("Centerline"));
    let curved = read(&panel.app(), id, super::params);
    assert_eq!(curved, json!({"tangents": "external", "curved": true, "radius": 100.0, "reach": 10.0, "keepOriginals": false}));
    let preview = geometry(&panel.app());
    assert_eq!(preview, expected(&xs, &curved));
    assert_eq!(preview.len(), 1, "the bridge replaces the circles");

    // Another kind of tangent goes back to Straight and the lines' options.
    set(&panel.app(), id, "tangents", json!("internal"));
    panel.frame();
    assert!(panel.enabled("Centerline") && !panel.shows("Curved"));
    assert_eq!(read(&panel.app(), id, super::params)["tangents"], "internal");
    set(&panel.app(), id, "tangents", json!("external"));
    panel.frame();
    panel.click("Curved");
    panel.frame();
    panel.click("OK");
    panel.frame();
    assert_eq!(geometry(&panel.app()), preview);
    assert_eq!(steps(&panel.app()), before + 1, "one undo step");
}

#[test]
fn the_bridge_command_opens_the_dialog_connected_and_its_controls_reach_the_command() {
    let xs = [100.0, 124.0];
    let mut panel = Panel::new(circles_app(&xs), crate::tests::picks::dialogs);
    let before = steps(&panel.app());
    menus::invoke(&mut panel.app(), BRIDGE, Value::Null);
    panel.frame();
    assert!(panel.enabled("Radius"), "External and Curved are on");
    assert!(!panel.enabled("Reach"), "two circles can be bridged at any distance");
    panel.click("Keep Originals");
    type_number(&mut panel, "Radius", "150");
    let id = dialog_id(&panel.app());
    assert_eq!(read(&panel.app(), id, |f| f.number("radius")), Some(150.0));
    let mut old = circles_app(&xs);
    old.session.execute(BRIDGE, &json!({"radius": 150, "keepOriginals": true})).unwrap();
    assert_eq!(geometry(&panel.app()), geometry(&old), "the same outline Smooth Bridge makes");
    assert_eq!(geometry(&panel.app()).len(), 3, "both circles stay beside the bridge");

    panel.click("Constant Gap");
    type_number(&mut panel, "Gap", "6");
    let params = read(&panel.app(), id, super::params);
    assert_eq!(params, json!({"tangents": "external", "curved": true, "gap": 6.0, "reach": 10.0, "keepOriginals": true}));
    let preview = geometry(&panel.app());
    assert_eq!(preview, expected(&xs, &params));
    panel.click("OK");
    panel.frame();
    assert_eq!(geometry(&panel.app()), preview);
    assert_eq!(steps(&panel.app()), before + 1);
    assert!(!panel.app().any_dialog_open());
}

#[test]
fn a_reach_edit_reaches_the_command_and_cancel_restores_the_originals() {
    let xs = [100.0, 124.0, 148.0, 300.0];
    let mut panel = Panel::new(circles_app(&xs), crate::tests::picks::dialogs);
    let original = geometry(&panel.app());
    menus::invoke(&mut panel.app(), BRIDGE, Value::Null);
    panel.frame();
    assert!(panel.enabled("Reach"));
    type_number(&mut panel, "Reach", "5");
    let id = dialog_id(&panel.app());
    let params = read(&panel.app(), id, super::params);
    assert_eq!(params["reach"], 5.0);
    assert_eq!(geometry(&panel.app()), expected(&xs, &params));
    panel.click("Cancel");
    panel.frame();
    assert_eq!(geometry(&panel.app()), original);
}

#[test]
fn reach_counts_the_circles_inside_a_selected_group() {
    for (xs, many) in [(&[100.0, 124.0][..], false), (&[100.0, 124.0, 148.0][..], true)] {
        let mut app = circles_app(xs);
        let ids: Vec<u64> = app.session.doc().unwrap().selection.objects.iter().map(|id| id.0).collect();
        let group = app.run("object.group", json!({ "ids": ids })).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [group]})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        menus::invoke(&mut panel.app(), BRIDGE, Value::Null);
        panel.frame();
        assert_eq!(panel.enabled("Reach"), many, "{} circles in the group", xs.len());
        panel.click("OK");
        panel.frame();
        let inside = panel.app().session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(group)).unwrap().children().unwrap().len();
        assert_eq!(inside, 1, "the circles in the group became one shape");
    }
    // A group of two circles selected together with one of them: still two circles.
    let mut app = circles_app(&[100.0, 124.0]);
    let ids: Vec<u64> = app.session.doc().unwrap().selection.objects.iter().map(|id| id.0).collect();
    let group = app.run("object.group", json!({ "ids": ids })).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [group, ids[0]]})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    menus::invoke(&mut panel.app(), BRIDGE, Value::Null);
    panel.frame();
    assert!(!panel.enabled("Reach"), "a circle selected with its group counts once");
}

#[test]
fn constant_gap_bridges_many_circles_within_reach() {
    let mut app = circles_app(&[100.0, 124.0, 148.0, 300.0]);
    let ids: Vec<u64> = app.session.doc().unwrap().selection.objects.iter().map(|id| id.0).collect();
    menus::invoke(&mut app, BRIDGE, Value::Null);
    let dialog = dialog_id(&app);
    set(&app, dialog, "constantGap", json!(true));
    // A preview leaves two objects selected (one shape and the far circle); Reach stays available for the four
    // circles the command still bridges.
    frame(&mut app);
    assert_eq!(app.session.doc().unwrap().selection.objects.len(), 2, "previewed");
    let (many, params) = read(&app, dialog, |fields| (fields.bool("many"), (super::SPEC.params)(fields)));
    assert_eq!(many, Some(true), "Reach available for four circles");
    assert_eq!(params, json!({"tangents": "external", "curved": true, "gap": 4.0, "reach": 10.0, "keepOriginals": false}), "the gap, not the radius");
    assert!(confirm(&app, dialog), "OK is on");
    frame(&mut app);
    let top: Vec<u64> = app.session.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id.0).collect();
    assert_eq!(top, [ids[2], ids[3]], "one shape in the topmost joined circle's place, and the far circle");
}

#[test]
fn the_status_line_says_why_a_selection_is_refused() {
    // Connected: an ellipse is not a circle.
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let a = circle(&mut app, 100.0, 10.0);
    let oval = app.run("shape.ellipse", json!({"x": 130, "y": 90, "width": 20, "height": 21})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a, oval]})).unwrap();
    let original = geometry(&app);
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    let before = steps(&panel.app());
    menus::invoke(&mut panel.app(), BRIDGE, Value::Null);
    panel.frame();
    let why = "an ellipse whose width and height differ is not a circle";
    assert!(panel.app().ui.status.contains(why), "the preview's refusal: {}", panel.app().ui.status);
    panel.click("OK");
    panel.frame();
    assert!(panel.app().ui.status.contains(why), "OK's refusal: {}", panel.app().ui.status);
    assert_eq!(geometry(&panel.app()), original);
    assert_eq!(steps(&panel.app()), before, "no undo step");

    // The lines: a circle inside another has none, and the warning says so.
    let mut app = circles_app(&[150.0]);
    let outer = app.run("shape.ellipse", json!({"x": 100, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    let inner = app.session.doc().unwrap().doc.layers[0].children().unwrap()[0].id.0;
    app.run("select.set", json!({"ids": [inner, outer]})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    let before = steps(&panel.app());
    let count = geometry(&panel.app()).len();
    menus::invoke(&mut panel.app(), COMMON_TANGENTS, Value::Null);
    panel.frame();
    panel.click("OK");
    panel.frame();
    assert_eq!(steps(&panel.app()), before);
    assert_eq!(geometry(&panel.app()).len(), count);
    assert!(panel.app().ui.status.contains("inside the other"), "{}", panel.app().ui.status);
}
