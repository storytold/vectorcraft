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

/// On the web Copy writes the SVG alone: the status bar says what the SVG changes, and a Copy
/// without notes, or without an SVG, clears that message.
#[test]
fn on_the_web_copy_says_what_the_svg_changes() {
    let mut app = web_app();
    run(&mut app, "file.new", json!({"width": 200, "height": 200}));
    let plain = run(&mut app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 20}))["id"].clone();
    for svg in [true, false] {
        run(&mut app, "prefs.set", json!({"key": "copyAsSvg", "value": true}));
        conic_rect(&mut app);
        app.status("Ready");
        run(&mut app, "edit.copy", json!({}));
        let status = format!("Copied with 1 note: {WEDGES}");
        assert_eq!(app.ui.status, status);
        assert_eq!(app.ui.status_notes, Some((status, vec![WEDGES.to_string()])));
        run(&mut app, "select.set", json!({"ids": [&plain]}));
        run(&mut app, "prefs.set", json!({"key": "copyAsSvg", "value": svg}));
        run(&mut app, "edit.copy", json!({}));
        assert_eq!((app.ui.status.as_str(), &app.ui.status_notes), ("", &None), "SVG written: {svg}");
    }
}
