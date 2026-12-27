use serde_json::json;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;
use crate::addons::dialogs::tests::{dialog_id, frame, open_item, read, set};

include!("../../../../ui-egui/src/tests/support/addons/typetools/tests.rs");

/// A window's app with one type object, selected.
fn app() -> VectorcraftApp {
    app_with_text("abc")
}

#[test]
fn another_attribute_starts_from_its_own_values() {
    let mut app = app();
    open_item(&mut app, "Type Tools", "Text Tweaker…");
    let dialog = dialog_id(&app);
    set(&app, dialog, "attribute", json!("rotation"));
    frame(&mut app);
    assert_eq!(read(&app, dialog, |fields| (fields.number("from"), fields.number("to"))), (Some(0.0), Some(30.0)));
}
