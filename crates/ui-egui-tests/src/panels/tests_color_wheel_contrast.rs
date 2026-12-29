//! The Color Wheel panel's Show Contrast row drawn headless through the `Fixture`: the ratio and the
//! AA and AAA results, the color behind the selection, a pinned background, the panel menu, a drag
//! on the wheel, and `ui.colorWheel`.

use serde_json::{Value, json};
use vectorcraft_color::wcag;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;

include!("../../../ui-egui/src/tests/support/panels/tests_color_wheel_contrast.rs");

/// A pinned color reads as the paint commands read it: `{model: "cmyk"}` with a component above 1
/// is in percent.
#[test]
fn a_pinned_cmyk_in_percent_reads_as_the_paint_commands_read_it() {
    let mut app = app("#000000");
    app.run("ui.colorWheel", json!({"contrastBackground": {"model": "cmyk", "c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    assert_eq!(app.ui.color_wheel.contrast_background, Some(vectorcraft_color::Color::cmyk(1.0, 0.0, 0.0, 0.0)));
    let saved: crate::UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
    assert_eq!(saved.color_wheel, app.ui.color_wheel, "the saved pin reads back as it was");
}

/// Saved tagged components retain their stored scale; command inputs still use percentages.
#[test]
fn saved_pins_preserve_components_outside_the_unit_range() {
    let mut app = app("#000000");
    for c in [50, 150, -50] {
        app.run("ui.colorWheel", json!({"contrastBackground": {"model": "cmyk", "c": c, "m": 0, "y": 0, "k": 0}})).unwrap();
        let before = app.ui.color_wheel.clone();
        let saved: crate::UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
        assert_eq!(saved.color_wheel, before, "saved components keep their scale: {c}");
    }
    // Older command-shaped pins still load, and malformed tagged pins do not lose other settings.
    for (pin, expected) in [
        (json!({"c": 150, "m": 0, "y": 0, "k": 0}), Some(vectorcraft_color::Color::cmyk(1.5, 0.0, 0.0, 0.0))),
        (json!({"model": "cmyk", "c": 1e300, "m": 0, "y": 0, "k": 0}), None),
        (json!({"model": "cmyk", "c": "bad", "m": 0, "y": 0, "k": 0}), None),
        (Value::Null, None),
    ] {
        let ui: crate::UiState = serde_json::from_value(json!({"color_wheel": {"contrast": true, "contrastBackground": pin}})).unwrap();
        assert!(ui.color_wheel.contrast, "other settings survive: {pin}");
        assert_eq!(ui.color_wheel.contrast_background, expected, "{pin}");
    }
}

#[test]
fn command_colors_keep_large_finite_components_and_reject_nonfinite_components() {
    use vectorcraft_color::Color;
    for color in [Color::cmyk(f32::MAX, -0.5, 0.25, 0.0), Color::gray(f32::MAX)] {
        assert_eq!(vectorcraft_engine::cmd::color_value(&super::color_json(&color)), Some(color));
    }
    for color in [Color::cmyk(f32::INFINITY, 0.0, 0.0, 0.0), Color::gray(f32::NAN)] {
        assert!(vectorcraft_engine::cmd::color_value(&super::color_json(&color)).is_none());
    }
}

#[test]
fn ui_color_wheel_sets_the_keys_given_and_refuses_bad_values() {
    let mut app = app("#000000");
    let r = app.run("ui.colorWheel", json!({"contrastFor": "graphics", "contrastBackground": "#ff0000"})).unwrap();
    assert_eq!(r["contrast"], true, "keys left out keep their values");
    assert_eq!(r["contrastFor"], "graphics");
    assert_eq!(app.ui.color_wheel.contrast_background.map(|c| c.to_hex()).as_deref(), Some("#ff0000"));
    let before = app.ui.color_wheel.clone();
    for (p, e) in [
        (json!({"contrast": "yes"}), "`contrast` must be true or false"),
        (json!({"contrastFor": "huge"}), "`contrastFor` must be one of normalText, largeText, graphics"),
        (json!({"contrastFor": 3}), "`contrastFor` must be one of normalText, largeText, graphics"),
        (json!({"contrastBackground": "nope"}), "`contrastBackground` must be a color or null"),
        (json!({"contrast": false, "contrastBackground": 5}), "`contrastBackground` must be a color or null"),
        (json!({"contrastBackground": {"model": "rgb", "r": 1e300, "g": 0, "b": 0}}), "`contrastBackground` must be a color or null"),
        (json!({"contrastBackground": {"c": 0, "m": 0, "y": 0, "k": 1e300}}), "`contrastBackground` must be a color or null"),
    ] {
        assert_eq!(app.run("ui.colorWheel", p.clone()).unwrap_err(), e, "{p}");
    }
    assert_eq!(app.ui.color_wheel, before, "an error changes nothing");
    let r = app.run("ui.colorWheel", json!({"contrastBackground": null})).unwrap();
    assert_eq!(r["contrastBackground"], Value::Null, "null goes back to the color behind the selection");
    assert_eq!(app.run("ui.colorWheel", json!({})).unwrap(), r, "{{}} reads the settings");
}

#[test]
fn the_settings_are_saved_and_each_key_reads_on_its_own() {
    let mut app = app("#000000");
    app.run("ui.colorWheel", json!({"contrastFor": "largeText", "contrastBackground": {"c": 0, "m": 1, "y": 0, "k": 0}})).unwrap();
    let saved: crate::UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
    assert_eq!(saved.color_wheel, app.ui.color_wheel);
    let ui: crate::UiState =
        serde_json::from_value(json!({"color_wheel": {"contrast": true, "contrastFor": "huge", "contrastBackground": 5}, "place_link": false}))
            .unwrap();
    assert!(ui.color_wheel.contrast, "a key that reads keeps its value");
    assert_eq!((ui.color_wheel.contrast_for, ui.color_wheel.contrast_background), (wcag::Category::NormalText, None));
    assert!(!ui.place_link, "the other preferences still load");
    let ui: crate::UiState = serde_json::from_value(json!({"color_wheel": 3, "place_link": false})).unwrap();
    assert_eq!((ui.color_wheel, ui.place_link), (Default::default(), false));
}

#[test]
fn ui_color_wheel_answers_junk_params_without_a_panic() {
    let doc = crate::menus::UI_COMMANDS.iter().find(|c| c.0 == "ui.colorWheel").expect("registered").3;
    let mut app = app("#336699");
    for p in vectorcraft_testkit::strategies::junk_params(doc, "/nonexistent").into_iter().chain(vectorcraft_testkit::strategies::junk_values()) {
        let _ = app.run("ui.colorWheel", p);
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    assert_eq!(app.run("ui.colorWheel", json!({"contrast": true})).unwrap()["contrast"], true);
}
