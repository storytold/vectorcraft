//! The Color Wheel panel's box view drawn headless through the `Fixture`: the field's axes, the
//! strip, `ui.colorWheel` and the saved settings.

use serde_json::json;
use vectorcraft_engine::Session;

use super::color_wheel::{Channel, Settings, View};
use crate::VectorcraftApp;
use crate::i18n::LangExt as _;

/// `ui.colorWheel` sets the keys it is given and keeps the others, `{}` reads them, a value off the
/// list answers an error that names the accepted values and changes nothing, and `ui.inspect`
/// reports the settings.
#[test]
fn ui_color_wheel_sets_and_reads_the_view_and_the_channel() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let others = json!({
        "sliders": "none", "gamut": false, "harmony": false, "harmonyRule": "complementary", "opacity": false, "hexField": false, "contrast": false,
        "contrastFor": "normalText", "contrastBackground": null, "vision": false, "documentColors": false
    });
    let with = |v: serde_json::Value| {
        let mut v = v;
        v.as_object_mut().unwrap().extend(others.as_object().unwrap().clone());
        v
    };
    assert_eq!(app.run("ui.colorWheel", json!({})).unwrap(), with(json!({"view": "wheel", "channel": "hue"})));
    assert_eq!(app.run("ui.colorWheel", json!({"view": "box"})).unwrap(), with(json!({"view": "box", "channel": "hue"})));
    assert_eq!(app.run("ui.colorWheel", json!({"channel": "green"})).unwrap(), with(json!({"view": "box", "channel": "green"})));
    let e = app.run("ui.colorWheel", json!({"view": "triangle"})).unwrap_err();
    assert_eq!(e, "`view` must be wheel or box");
    let e = app.run("ui.colorWheel", json!({"view": "wheel", "channel": 7})).unwrap_err();
    assert_eq!(e, "`channel` must be hue, saturation, brightness, red, green or blue");
    assert_eq!(app.ui.color_wheel, Settings { view: View::Box, channel: Channel::Green, ..Default::default() }, "an error changes nothing");
    let ui = crate::control::inspect(&app, &crate::testing::ui_context());
    assert_eq!(ui["ui"]["color_wheel"], with(json!({"view": "box", "channel": "green"})));
}

/// The command's errors are shown in the interface language (German and Japanese here), and each
/// translation keeps the accepted values.
#[test]
fn ui_color_wheel_errors_are_translated() {
    let errors = [
        ("`view` must be wheel or box", &["wheel", "box"][..]),
        ("`channel` must be hue, saturation, brightness, red, green or blue", &["hue", "saturation", "brightness", "red", "green", "blue"][..]),
    ];
    for code in ["de", "ja"] {
        let lang = crate::i18n::Lang::from_code(code).expect("registered");
        for (error, values) in errors {
            let shown = crate::i18n::message(lang, error);
            assert_ne!(shown, error, "{code}");
            let missing: Vec<&str> = values.iter().copied().filter(|v| !shown.contains(v)).collect();
            assert!(missing.is_empty(), "{code}: {shown} lacks {missing:?}");
        }
    }
}

/// Params that are not an object, and a key the command does not take, are errors that change
/// nothing.
#[test]
fn ui_color_wheel_rejects_other_params() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("ui.colorWheel", json!({"view": "box", "channel": "red"})).unwrap();
    let e = app.run("ui.colorWheel", json!("box")).unwrap_err();
    assert_eq!(e, "the params must be an object, not \"box\"");
    let e = app.run("ui.colorWheel", json!([1])).unwrap_err();
    assert_eq!(e, "the params must be an object, not [1]");
    let e = app.run("ui.colorWheel", json!({"veiw": "wheel"})).unwrap_err();
    assert_eq!(
        e,
        "unknown parameter `veiw`; the command takes: view, channel, sliders, gamut, harmony, harmonyRule, opacity, hexField, contrast, contrastFor, contrastBackground, vision, documentColors"
    );
    let e = app.run("ui.colorWheel", json!({"view": "wheel", "chanel": "blue"})).unwrap_err();
    assert_eq!(
        e,
        "unknown parameter `chanel`; the command takes: view, channel, sliders, gamut, harmony, harmonyRule, opacity, hexField, contrast, contrastFor, contrastBackground, vision, documentColors"
    );
    assert_eq!(app.ui.color_wheel, Settings { view: View::Box, channel: Channel::Red, ..Default::default() }, "an error changes nothing");
}
