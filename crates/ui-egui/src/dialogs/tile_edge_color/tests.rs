use super::super::option_form::tests::{app, fields, held, is_open, press_ok, set};
use craft::ui::dialog::HeldOk;
use serde_json::json;

#[test]
fn presets_or_custom_colours_set_the_preference() {
    let mut app = app();
    app.run("ui.tileEdgeColor", json!({})).unwrap();
    assert_eq!(fields(&app)["color"], json!(app.session.prefs.pattern_tile_edge_color));
    set(&app, "color", json!("Red")).unwrap();
    assert!(press_ok(&mut app));
    assert_eq!(app.session.prefs.pattern_tile_edge_color, "#ff4f4f");
    app.run("ui.tileEdgeColor", json!({})).unwrap();
    set(&app, "color", json!("#00FF00")).unwrap();
    assert!(press_ok(&mut app));
    assert_eq!(app.session.prefs.pattern_tile_edge_color, "#00ff00");
    // A word that is no colour is refused at OK: the dialog stays open and the preference is as it was.
    app.run("ui.tileEdgeColor", json!({})).unwrap();
    set(&app, "color", json!("nope")).unwrap();
    assert!(!press_ok(&mut app));
    assert!(is_open(&app));
    assert!(matches!(held(&app), Some(HeldOk::Refused(_))));
    assert_eq!(app.session.prefs.pattern_tile_edge_color, "#00ff00");
}

/// A hex color with an alpha part is refused and leaves the preference as it was; `#rrggbb` still sets it.
#[test]
fn a_color_with_an_alpha_part_is_refused() {
    let mut app = app();
    app.run("ui.tileEdgeColor", json!({})).unwrap();
    let before = app.session.prefs.pattern_tile_edge_color.clone();
    set(&app, "color", json!("#ff000080")).unwrap();
    assert!(!press_ok(&mut app));
    assert!(is_open(&app), "the dialog stays open");
    assert!(matches!(held(&app), Some(HeldOk::Refused(_))), "with the reason");
    assert_eq!(app.session.prefs.pattern_tile_edge_color, before);
    set(&app, "color", json!("#ff0000")).unwrap();
    assert!(press_ok(&mut app));
    assert_eq!(app.session.prefs.pattern_tile_edge_color, "#ff0000");
}
