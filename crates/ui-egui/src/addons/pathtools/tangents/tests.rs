//! Common Tangents' dialog: the tangent lines, Connect tangents, External's Straight or Curved bridge, Smooth
//! Bridge's command opening it curved, the reach's availability, Cancel and the refusals on the status line.

use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::{BRIDGE, COMMON_TANGENTS};
use crate::addons::dialogs::tests::{confirm, dialog_id, frame, read, set};
use crate::tests::panel_harness::Panel;
use crate::{VectorcraftApp, menus};

include!("../../../tests/support/addons/pathtools/tangents/tests.rs");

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
