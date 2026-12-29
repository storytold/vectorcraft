//! The Color Wheel panel's Copy Color As: the text each item puts on the clipboard, the opacity it
//! carries, the status bar message, and that `color.parse` reads each text back.

use craft::keymap::CommandRef;
use craft::ui::menu::PanelRow;
use craft::ui::runtime::commands::{CommandState, CommandStates};
use serde_json::{Value, json};
use vectorcraft_color::cms;
use vectorcraft_engine::Session;

use super::color_wheel::{menu_rows, menu_states, run};
use crate::VectorcraftApp;

include!("../tests/support/panels/tests_color_wheel_copy.rs");

/// The command ids of Copy Color As's items, in the menu's order.
const ITEMS: [&str; 6] = [
    "ui.colorWheel.copy.hex",
    "ui.colorWheel.copy.hexAlpha",
    "ui.colorWheel.copy.rgb",
    "ui.colorWheel.copy.hsl",
    "ui.colorWheel.copy.oklch",
    "ui.colorWheel.copy.cmyk",
];

/// Whether the panel menu's command `id` is enabled.
fn enabled(app: &VectorcraftApp, id: &str) -> bool {
    let mut states = CommandStates::new();
    menu_states(app, &mut states);
    states.get(&CommandRef::new(id.to_string())).is_some_and(CommandState::is_enabled)
}

/// The panel menu ends with a separator and the Copy Color As submenu, which holds the six items in
/// order; another `copy.` row is not one of the panel's.
#[test]
fn the_menu_ends_with_copy_color_as() {
    let mut app = app(100.0);
    let rows = menu_rows(&app);
    let [.., PanelRow::Separator, PanelRow::Submenu(_, items)] = &rows[..] else { panic!("Copy Color As last: {} rows", rows.len()) };
    let ids: Vec<String> = items
        .iter()
        .map(|row| match row {
            PanelRow::Command(c) => c.key().to_string(),
            _ => panic!("a command row"),
        })
        .collect();
    assert_eq!(ids, ITEMS);
    assert!(run(&mut app, "ui.colorWheel.copy.lab", &json!({})).is_none());
}

/// The items of Copy Color As are gray without a solid color and available with one.
#[test]
fn copy_color_as_is_gray_without_a_solid_color() {
    let app = app(100.0);
    for id in ITEMS {
        assert!(enabled(&app, id), "{id}");
    }
    let mut none = self::app(100.0);
    none.run("paint.setFill", json!({"none": true})).unwrap();
    for id in ITEMS {
        assert!(!enabled(&none, id), "{id}");
    }
}

/// While the working RGB space is not sRGB, Copy Color As › CSS oklch() is gray, the other items are
/// not, and copying as oklch() puts the error in the status bar and nothing on the clipboard.
#[test]
fn css_oklch_is_gray_while_the_working_space_is_not_srgb() {
    const CHILD: &str = "VECTORCRAFT_TEST_COLOR_WHEEL_COPY_P3";
    if std::env::var_os(CHILD).is_none() {
        // Color settings are process-wide: change them in a separate test process.
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "panels::tests_color_wheel_copy::css_oklch_is_gray_while_the_working_space_is_not_srgb", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
            "isolated working space test failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr),
        );
        return;
    }
    let mut app = app(100.0);
    assert!(enabled(&app, "ui.colorWheel.copy.oklch"), "sRGB");
    app.run("edit.colorSettings", json!({"rgb": cms::DISPLAY_P3})).unwrap();
    let (answer, texts) = copy(&mut app, "oklch");
    assert!(texts.is_empty());
    assert!(answer.is_err(), "{answer:?}");
    assert!(app.ui.status.ends_with("OKLCH needs sRGB as the working RGB space"), "{}", app.ui.status);
    assert!(!enabled(&app, "ui.colorWheel.copy.oklch"));
    for id in ITEMS.into_iter().filter(|id| !id.ends_with("oklch")) {
        assert!(enabled(&app, id), "{id}");
    }
}
