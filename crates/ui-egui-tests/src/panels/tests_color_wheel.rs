//! The Color Wheel panel drawn headless through the framework's `Fixture`: what a wheel edit stores,
//! the remembered hue, the color model of a pick, the OKLCH and HSL rows and the saved settings.

use serde_json::json;
use vectorcraft_engine::Session;

use super::color_wheel::show;
use crate::VectorcraftApp;

/// With no document open the panel has nothing to paint, so its wheel is dimmed; a new document turns it on.
#[test]
fn with_no_document_the_color_wheel_is_dimmed() {
    let mut panel = crate::tests::panel_harness::Panel::new(VectorcraftApp::new(Session::new(), Default::default()), show);
    panel.frame();
    assert!(!panel.enabled("Color wheel"), "no document: the wheel is dimmed");
    panel.app().run("file.new", json!({"width": 100, "height": 100})).unwrap();
    panel.frame();
    assert!(panel.enabled("Color wheel"), "a document: the wheel takes input");
}
