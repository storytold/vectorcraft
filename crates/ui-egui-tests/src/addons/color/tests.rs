use serde_json::json;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;
use crate::i18n::LangExt;

/// In German at a docked panel's width, Add as Effect, Apply as Filter and Reset show their whole labels: the row
/// continues on a new line instead of cutting them. It runs in a process of its own
/// ([`crate::testing::in_own_process`]): the interface language is the whole process's.
#[test]
fn the_effect_buttons_show_their_whole_german_labels() {
    if !crate::testing::in_own_process("addons::color::tests::the_effect_buttons_show_their_whole_german_labels") {
        return;
    }
    let de = crate::i18n::Lang::from_code("de").expect("de registered");
    crate::i18n::set_current(de);
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    let panel = crate::tests::panel_harness::Panel::new(app, super::show);
    let labels: Vec<&str> = ["Add as Effect", "Apply as Filter", "Reset"].into_iter().map(|s| crate::i18n::tr(de, s)).collect();
    panel.assert_whole(&labels, crate::tests::panel_harness::ROOM.x);
}
