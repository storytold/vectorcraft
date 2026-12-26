//! The Color Wheel panel's Show Out-of-Gamut Colors: the map the panel hands the area,
//! `ui.colorWheel {gamut}` and the saved setting.

use serde_json::json;
use vectorcraft_color::Color;
use vectorcraft_color::cms::{self, Cms, ColorSettings};
use vectorcraft_engine::Session;

use super::color_wheel::{Channel, Settings, View};
use super::tests_color_wheel::Panel;
use crate::VectorcraftApp;

/// An app with a selected rectangle filled with `fill`, its Color Wheel panel on `view` with Show
/// Out-of-Gamut Colors set to `gamut`.
fn app(fill: &str, view: &str, gamut: bool) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("paint.setFill", json!({"color": fill})).unwrap();
    app.run("ui.colorWheel", json!({"view": view, "channel": "hue", "gamut": gamut})).unwrap();
    app
}

/// With uncalibrated CMYK as the CMYK space every color counts as printable, as the out-of-gamut
/// warning has it, so the map marks nothing.
#[test]
fn uncalibrated_cmyk_marks_nothing() {
    let settings = ColorSettings { cmyk: cms::DEVICE_CMYK.into(), ..ColorSettings::default() };
    let device = std::sync::Arc::new(Cms::new(&settings).unwrap());
    let app = app("#0000ff", "box", true);
    let gamut = super::color::gamut(&app);
    // The map reads the active settings as it tests a color: uncalibrated CMYK on this thread.
    cms::with_active(device, || {
        for c in [Color::rgb(0.0, 0.0, 1.0), Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 0.0)] {
            assert!(gamut.nearest(super::srgba(&c)).is_none(), "{c:?}");
        }
    });
}

/// In the wheel's square and in the box, Show Out-of-Gamut Colors changes what the panel draws,
/// and turning it off again draws the panel as it was.
#[test]
fn the_setting_shades_the_wheel_and_the_box() {
    for view in ["wheel", "box"] {
        let mut p = Panel::new(app("#3366cc", view, false));
        let off = p.fx.frame_shapes();
        p.run("ui.colorWheel", json!({"gamut": true}));
        let on = p.fx.frame_shapes();
        // Compared without printing: a frame holds thousands of shapes.
        assert!(on != off, "{view}: the shading is drawn");
        p.run("ui.colorWheel", json!({"gamut": false}));
        assert!(p.fx.frame_shapes() == off, "{view}: off draws no shading");
    }
}

/// The setting survives a JSON round trip of the preferences, and a saved value that is not true
/// or false reads as off without losing the other settings.
#[test]
fn the_gamut_setting_is_kept_and_read_leniently() {
    let ui = crate::UiState { color_wheel: Settings { view: View::Box, gamut: true, ..Default::default() }, ..Default::default() };
    let saved = serde_json::to_value(&ui).unwrap();
    assert_eq!(saved["color_wheel"]["gamut"], json!(true));
    let back: crate::UiState = serde_json::from_value(saved.clone()).unwrap();
    assert_eq!(back.color_wheel, ui.color_wheel);
    let mut odd = saved;
    odd["color_wheel"] = json!({"view": "box", "channel": "red", "gamut": "yes"});
    let back: crate::UiState = serde_json::from_value(odd).unwrap();
    assert_eq!(back.color_wheel, Settings { view: View::Box, channel: Channel::Red, gamut: false, ..Default::default() });
}
