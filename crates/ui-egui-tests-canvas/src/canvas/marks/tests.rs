//! The marks on the art: the memos, the gates and the placed marks, read from [`marks_of`].

use super::*;
use serde_json::json;
use vectorcraft_engine::Session;

include!("../../../../ui-egui/src/tests/support/canvas/marks/tests.rs");

/// The menu item runs the engine's toggle, and its label follows it.
#[test]
fn the_missing_links_menu_item_uses_the_engine_toggle() {
    let mut app = app();
    assert_eq!(crate::menus::dynamic_label(&app, "view.showMissingLinks", ""), "Show Missing Links");
    app.run("view.showMissingLinks", json!({"on": true})).unwrap();
    assert!(app.session.active().unwrap().show_missing_links);
    assert_eq!(crate::menus::dynamic_label(&app, "view.showMissingLinks", ""), "Hide Missing Links");
    app.run("view.showMissingLinks", json!({"on": false})).unwrap();
    assert!(!app.session.active().unwrap().show_missing_links);
}
