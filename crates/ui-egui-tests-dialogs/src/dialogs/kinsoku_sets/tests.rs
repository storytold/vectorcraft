use serde_json::json;
use vectorcraft_engine::Session;

use super::*;

/// The controls of the dialog start at one edge and stay inside a narrow window, and a click on the caption Based on
/// moves the focus to its menu.
#[test]
fn the_controls_line_up_and_the_based_on_caption_focuses_its_menu() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    app.run(COMMAND, json!({"sets": [{"name": "Draft", "cannotStart": "", "cannotEnd": ""}]})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.exact_window(egui::vec2(900.0, 1000.0));
    open(&mut panel.app()).unwrap();
    panel.frame();
    let based_on = panel.rect_role("Based on:", Role::COMBO_BOX).left();
    for (name, role) in [("Cannot Start Line", Role::MULTILINE_TEXT_INPUT), ("Unicode", Role::TEXT_INPUT)] {
        let left = panel.rect_role(name, role).left();
        assert!((left - based_on).abs() < 1.0, "{name} starts at {left} and Based on at {based_on}");
    }

    panel.exact_window(egui::vec2(360.0, 1000.0)).frame();
    panel.frame();
    for (name, role) in
        [("Cannot Start Line", Role::MULTILINE_TEXT_INPUT), ("Unicode", Role::TEXT_INPUT), ("Add to", Role::COMBO_BOX), ("Add", Role::BUTTON)]
    {
        let shown = panel.rect_role(name, role);
        assert!(shown.left() >= 0.0 && shown.right() <= 360.0, "{name} at {shown}");
    }

    assert!(!panel.focused_role("Based on:", Role::COMBO_BOX));
    let at = panel.painted("Based on:")[0].center();
    panel.click_at(at);
    assert!(panel.focused_role("Based on:", Role::COMBO_BOX));
}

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
