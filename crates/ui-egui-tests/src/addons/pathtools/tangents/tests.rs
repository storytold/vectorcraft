//! Common Tangents' dialog: the tangent lines, Connect tangents, External's Straight or Curved bridge, Smooth
//! Bridge's command opening it curved, the reach's availability, Cancel and the refusals on the status line.

use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::{BRIDGE, COMMON_TANGENTS};
use crate::tests::panel_harness::Panel;
use crate::{VectorcraftApp, menus};

include!("../../../../../ui-egui/src/tests/support/addons/pathtools/tangents/tests.rs");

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
