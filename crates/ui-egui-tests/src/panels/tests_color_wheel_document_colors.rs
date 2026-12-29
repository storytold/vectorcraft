//! The Color Wheel panel's Show Document Colors row drawn headless through the `Fixture`: its colors
//! and their order, the heading that follows the selection, a click on a color, swatch links,
//! gradient stops and freeform points, the colors kept during an interaction, `ui.colorWheel
//! {documentColors}` and the saved setting.

use serde_json::{Value, json};
use vectorcraft_engine::Session;

use crate::VectorcraftApp;

/// `ui.colorWheel {documentColors}` sets the row's setting, keeps the others, and refuses a value
/// that is not a bool, changing nothing.
#[test]
fn ui_color_wheel_sets_document_colors() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    assert_eq!(app.run("ui.colorWheel", json!({})).unwrap()["documentColors"], json!(false));
    app.run("ui.colorWheel", json!({"view": "box"})).unwrap();
    let r = app.run("ui.colorWheel", json!({"documentColors": true})).unwrap();
    assert_eq!((r["documentColors"].clone(), r["view"].clone()), (json!(true), json!("box")));
    assert_eq!(app.run("ui.colorWheel", json!({"documentColors": "no"})).unwrap_err(), "`documentColors` must be true or false");
    assert!(app.ui.color_wheel.document_colors);
    assert_eq!(app.run("ui.colorWheel", json!({"documentColors": null})).unwrap()["documentColors"], json!(true));
}

/// The saved setting reads leniently: a value this build does not know reads as off, and the other
/// settings and preferences are kept.
#[test]
fn the_saved_setting_reads_leniently() {
    let read = |v: Value| serde_json::from_value::<crate::UiState>(v).expect("the preferences read");
    let s = read(json!({"color_wheel": {"documentColors": true, "view": "box"}, "color_panel": {"rgbPercent": true}}));
    assert!(s.color_wheel.document_colors && s.color_panel.rgb_percent);
    let s = read(json!({"color_wheel": {"documentColors": "yes", "view": "box"}, "color_panel": {"rgbPercent": true}}));
    assert!(!s.color_wheel.document_colors && s.color_panel.rgb_percent);
    assert_eq!(s.color_wheel.view, super::color_wheel::View::Box);
}
