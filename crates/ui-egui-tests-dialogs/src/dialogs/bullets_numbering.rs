use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::VectorcraftApp;

use crate::tests::panel_harness::Panel;

/// Bullets and Numbering on two paragraphs in a window 360 points wide.
fn narrow_dialog() -> Panel {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let text = json!({"x": 10, "y": 10, "text": "One\nTwo", "area": {"width": 200, "height": 100}});
    let id = app.run("text.create", text).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.exact_window(egui::vec2(360.0, 1000.0));
    panel.app().run("ui.bulletsAndNumbering", json!({})).unwrap();
    panel.frame();
    panel
}

/// In a narrow window, None, Filled Dot and Dash share a row under the caption, and a click on the caption moves the
/// focus to the tiles.
#[test]
fn the_bullets_share_rows_under_a_caption_that_focuses_them() {
    let mut panel = narrow_dialog();
    let caption = panel.painted("Bullet Character:")[0];
    let none = panel.rect("None");
    assert!(caption.bottom() <= none.top(), "{caption} {none}");
    for name in ["Filled Dot", "Dash"] {
        let tile = panel.rect(name);
        assert!((tile.top() - none.top()).abs() < 1.0, "{name} at {tile}, None at {none}");
    }

    assert_eq!(panel.focus_name().as_deref(), Some("Level:"));
    panel.click_at(caption.center());
    assert_eq!(panel.focus_name().as_deref(), Some("None"));
}

/// In a narrow window, the tile of the longest number style shows its two numbers whole, and a click picks it.
#[test]
fn the_longest_number_style_fits_its_tile_and_is_picked() {
    const STYLE: &str = "001, 002, 003";
    let mut panel = narrow_dialog();
    panel.click("Numbers");
    let runs = panel.painted_runs("001 002");
    assert_eq!(runs.len(), 1);
    let (text, clip, elided) = runs[0];
    assert!(!elided && clip.expand(0.5).contains_rect(text), "{text} in {clip}");

    assert!(!panel.selected(STYLE));
    panel.click(STYLE);
    panel.frame();
    assert!(panel.selected(STYLE));
}
