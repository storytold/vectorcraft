use serde_json::json;
use vectorcraft_tools::select_by_path::{ID as TOOL, IGNORE_FILL_AREAS};

use super::*;
use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;
use vectorcraft_engine::Session;

#[test]
fn toggling_ignore_fill_areas_and_pressing_ok_updates_tool_option() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({ "width": 400, "height": 200 })).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    open(&mut *panel.app()).unwrap();
    panel.frame();
    assert_eq!(panel.app().session.tool_options_of(TOOL)[IGNORE_FILL_AREAS], json!(false));
    panel.click("Ignore Fill Areas");
    panel.click("OK");
    panel.frame();
    assert_eq!(panel.app().session.tool_options_of(TOOL)[IGNORE_FILL_AREAS], json!(true));
    assert!(panel.app().dialogs().unwrap().with(|h| h.open_dialogs().is_empty()));
}
