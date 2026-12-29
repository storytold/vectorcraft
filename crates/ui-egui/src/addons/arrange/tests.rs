use serde_json::json;
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;

include!("../../tests/support/addons/arrange/tests.rs");

#[test]
fn add_artboard_guides_does_not_open_without_artboards() {
    let (mut app, _, _) = app();
    std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc).artboards.clear();
    let opened = crate::addons::dialogs::open_from_menu(&mut app, "addon.arrange.artboardGuides");
    assert!(matches!(opened, Some(Err(_))), "{opened:?}");
    assert!(!app.any_dialog_open());
}
