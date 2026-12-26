//! The Color Wheel panel's Show Hex Field drawn headless through the `Fixture`: the setting and
//! `ui.colorWheel`, hex with an alpha and CSS colors typed into the field, the opacity they set,
//! nothing selected, a selection mixing type and other art, gradient stops and freeform points,
//! and refused text.

use serde_json::json;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;

/// An explicit null for any `ui.colorWheel` key keeps that key's value, as leaving the key out does,
/// and the other keys of the same call still apply. `contrastBackground` is the exception: null
/// unpins the background.
#[test]
fn ui_color_wheel_keeps_a_key_given_as_null() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let set = json!({
        "view": "box", "channel": "red", "opacity": true, "hexField": true, "sliders": "oklch",
        "gamut": true, "harmony": true, "harmonyRule": "triad", "contrast": true, "contrastFor": "largeText",
        "contrastBackground": null, "vision": true, "documentColors": true
    });
    let all = app.run("ui.colorWheel", set.clone()).unwrap();
    assert_eq!(all, set);
    for key in [
        "view",
        "channel",
        "opacity",
        "hexField",
        "sliders",
        "gamut",
        "harmony",
        "harmonyRule",
        "contrast",
        "contrastFor",
        "vision",
        "documentColors",
    ] {
        assert_eq!(app.run("ui.colorWheel", json!({ key: null })).unwrap(), all, "{key}: null");
    }
    let got = app.run("ui.colorWheel", json!({"view": null, "channel": "blue", "opacity": null, "hexField": false})).unwrap();
    assert_eq!(
        got,
        json!({
            "view": "box", "channel": "blue", "opacity": true, "hexField": false, "sliders": "oklch",
            "gamut": true, "harmony": true, "harmonyRule": "triad", "contrast": true, "contrastFor": "largeText",
            "contrastBackground": null, "vision": true, "documentColors": true
        })
    );
}
