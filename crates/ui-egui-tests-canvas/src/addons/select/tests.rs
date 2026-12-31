use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::COMMAND;
use crate::{VectorcraftApp, menus};

include!("../../../../ui-egui/src/tests/support/addons/select/tests.rs");

#[test]
fn select_by_artboards_draws_its_artboards_and_buttons() {
    let (app, _) = banner();
    let mut p = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
    menus::invoke(&mut p.app(), COMMAND, Value::Null);
    p.frame();
    for name in ["Banner", "Select All", "OK", "Cancel"] {
        assert!(p.shows(name), "{name} is drawn");
    }
}
