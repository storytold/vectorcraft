//! Save Changes to File Automatically: the timer (driven by a fake clock) saves the document in
//! front to its own native file, and leaves alone the documents a save would have to ask about.

use serde_json::json;
use vectorcraft_engine::Session;

use crate::{Services, VectorcraftApp};

include!("../../../ui-egui/src/tests/support/tests/autosave.rs");

#[test]
fn the_file_menu_toggle_turns_automatic_saves_on_and_off() {
    let mut app = app();
    assert!(!app.session.prefs.save_to_file_automatically);
    assert_eq!(app.run("file.saveToFileAutomatically", json!({})).unwrap(), json!(true));
    assert!(app.session.prefs.save_to_file_automatically);
    assert_eq!(crate::menus::checked(&app, "file.saveToFileAutomatically", &json!({})), Some(true));
    assert_eq!(app.run("file.saveToFileAutomatically", json!({})).unwrap(), json!(false));
    assert!(!app.session.prefs.save_to_file_automatically);
    assert!(crate::menus::UI_COMMANDS.iter().any(|c| c.0 == "file.saveToFileAutomatically" && c.2.is_empty()), "assignable, no default key");
}
