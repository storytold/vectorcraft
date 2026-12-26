//! The system clipboard's formats through a headless fake service (M4.57): what Copy publishes,
//! what Paste takes from other apps (bitmaps, PDF, text), the Paste menu and keyboard paste.

use craft::platform::clipboard::EventClipboard;
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use crate::{Services, VectorcraftApp};

include!("../../../ui-egui/src/tests/support/tests/sysclip.rs");

#[test]
fn on_the_web_plain_text_is_still_not_pasted() {
    // The web: SVG text through the paste event only (see shortcuts' copy_and_paste_events_use_the_system_clipboard).
    let mut app = web_app();
    run(&mut app, "file.new", json!({"width": 200, "height": 200}));
    frame(&mut app, vec![]);
    frame(&mut app, vec![key(egui::Key::V, false, egui::Modifiers::COMMAND)]);
    frame(&mut app, vec![egui::Event::Paste("hello".into())]);
    assert_eq!(count(&app), 0);
}
