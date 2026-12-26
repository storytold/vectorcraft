//! Slices on the canvas and in the menus.

use serde_json::json;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;

include!("../../../ui-egui/src/tests/support/tests/slices.rs");

#[test]
fn slice_menu_items_follow_the_state() {
    let mut app = app();
    let en = |app: &VectorcraftApp, id: &str| crate::menus::enabled(app, id);
    assert!(!en(&app, "object.slice.make") && !en(&app, "object.slice.release") && !en(&app, "object.slice.deleteAll"));
    assert!(en(&app, "object.slice.fromGuides"));
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    assert!(en(&app, "object.slice.make") && !en(&app, "object.slice.release"));
    app.run("object.slice.make", json!({})).unwrap();
    for id in ["object.slice.release", "object.slice.duplicate", "object.slice.divide", "object.slice.options", "object.slice.deleteAll"] {
        assert!(en(&app, id), "{id}");
    }
    assert!(app.session.execute("object.slice.combine", &json!({})).is_err(), "one slice can't be combined");
    assert_eq!(crate::menus::checked(&app, "object.slice.clipToArtboard", &json!({})), Some(true));
    app.run("object.slice.clipToArtboard", json!({})).unwrap();
    assert_eq!(crate::menus::checked(&app, "object.slice.clipToArtboard", &json!({})), Some(false));
    assert_eq!(crate::menus::dynamic_label(&app, "view.slices.hide", "Hide Slices"), "Hide Slices");
    app.run("view.slices.hide", json!({})).unwrap();
    assert_eq!(crate::menus::dynamic_label(&app, "view.slices.hide", "Hide Slices"), "Show Slices");
    assert_eq!(crate::menus::checked(&app, "view.slices.lock", &json!({})), Some(false));
    app.run("view.slices.lock", json!({})).unwrap();
    assert_eq!(crate::menus::checked(&app, "view.slices.lock", &json!({})), Some(true));
}
