//! The Color Wheel panel's Show Out-of-Gamut Colors: the map the panel hands the area,
//! `ui.colorWheel {gamut}` and the saved setting.

use serde_json::json;
use vectorcraft_engine::Session;

use super::color_wheel::{Settings, View};
use crate::VectorcraftApp;
use crate::i18n::LangExt as _;

/// `ui.colorWheel {gamut}` sets the setting and keeps the others; a key set to null keeps its value
/// while the other keys apply; a value that is not true or false is an error that changes nothing,
/// translated where messages are.
#[test]
fn ui_color_wheel_sets_gamut() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let with = |v: serde_json::Value| {
        let mut v = v;
        let rest = json!({
            "sliders": "none", "harmony": false, "harmonyRule": "complementary", "opacity": false, "hexField": false, "contrast": false,
            "contrastFor": "normalText", "contrastBackground": null, "vision": false, "documentColors": false
        });
        v.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
        v
    };
    app.run("ui.colorWheel", json!({"view": "box"})).unwrap();
    assert_eq!(app.run("ui.colorWheel", json!({"gamut": true})).unwrap(), with(json!({"view": "box", "channel": "hue", "gamut": true})));
    let e = app.run("ui.colorWheel", json!({"view": "wheel", "gamut": "yes"})).unwrap_err();
    assert_eq!(e, "`gamut` must be true or false");
    assert_eq!(app.ui.color_wheel, Settings { view: View::Box, gamut: true, ..Default::default() }, "an error changes nothing");
    assert_eq!(app.run("ui.colorWheel", json!({"gamut": null})).unwrap()["gamut"], json!(true), "null keeps the value");
    app.run("ui.colorWheel", json!({"channel": "red"})).unwrap();
    let got = app.run("ui.colorWheel", json!({"view": "wheel", "channel": null, "gamut": null})).unwrap();
    assert_eq!(got, with(json!({"view": "wheel", "channel": "red", "gamut": true})), "null keeps a value while the other keys apply");
    let got = app.run("ui.colorWheel", json!({"view": null, "gamut": false})).unwrap();
    assert_eq!(got, with(json!({"view": "wheel", "channel": "red", "gamut": false})), "a null view keeps the view while gamut applies");
    for code in ["de", "fr", "ja", "zh-hans"] {
        let lang = crate::i18n::Lang::from_code(code).expect("registered");
        let shown = crate::i18n::message(lang, &e);
        assert_ne!(shown, e, "{code}");
        assert!(shown.contains("`gamut`"), "{code}: {shown}");
    }
}
