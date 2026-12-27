use serde_json::json;
use vectorcraft_engine::Session;

use super::*;

/// The East Asian menu items show only with Show East Asian Options on, and need a document.
#[test]
fn east_asian_menu_rows_show_with_the_option() {
    for id in [crate::dialogs::composite_fonts::COMMAND, COMMAND] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.prefs.show_east_asian_options = true;
        assert_eq!(crate::menus::shown_state(&app, id, &json!({})).map(|s| s.0), Some(false), "{id}");
        app.run("file.new", json!({})).unwrap();
        assert_eq!(crate::menus::shown_state(&app, id, &json!({})).map(|s| s.0), Some(true), "{id}");
        app.session.prefs.show_east_asian_options = false;
        assert_eq!(crate::menus::shown_state(&app, id, &json!({})), None, "{id}");
    }
}
