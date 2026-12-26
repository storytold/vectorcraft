//! The Color Wheel panel's Show Harmony drawn headless through the `Fixture`: the markers of a
//! rule's other colors, `ui.colorWheel`'s `harmony` and `harmonyRule`, and the saved settings.

use serde_json::json;
use vectorcraft_color::harmony::Harmony;
use vectorcraft_engine::Session;

use super::color_wheel::{Settings, harmony_rules};
use crate::VectorcraftApp;
use crate::i18n::LangExt as _;

/// `ui.colorWheel` sets and answers `harmony` and `harmonyRule`, takes a rule's label as well as its
/// id, and answers an error that changes nothing for a value that is not a boolean or a rule
/// outside the wheel's list.
#[test]
fn ui_color_wheel_sets_the_harmony_and_its_rule() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let got = app.run("ui.colorWheel", json!({"harmony": true, "harmonyRule": "Split Complementary"})).unwrap();
    assert_eq!((got["harmony"].clone(), got["harmonyRule"].clone()), (json!(true), json!("splitComplementary")));
    let e = app.run("ui.colorWheel", json!({"harmony": "yes"})).unwrap_err();
    assert_eq!(e, "`harmony` must be true or false");
    let e = app.run("ui.colorWheel", json!({"view": "box", "harmonyRule": "monochromatic"})).unwrap_err();
    assert_eq!(
        e,
        "`harmonyRule` must be one of complementary, splitComplementary, leftComplement, rightComplement, analogous, analogous2, triad, \
         tetrad, tetrad2, tetrad3, compound, compound2, highContrast, highContrast3, pentagram"
    );
    assert_eq!(app.ui.color_wheel, Settings { harmony: true, harmony_rule: Harmony::SplitComplementary, ..Default::default() }, "nothing changed");
    // Turning Show Harmony off and on keeps the rule.
    app.run("ui.colorWheel", json!({"harmony": false})).unwrap();
    let got = app.run("ui.colorWheel", json!({"harmony": true})).unwrap();
    assert_eq!(got["harmonyRule"], json!("splitComplementary"));
}

/// The errors are shown in the interface language (German and Japanese here), and each
/// translation keeps the key and the accepted values.
#[test]
fn ui_color_wheel_harmony_errors_are_translated() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let flag = app.run("ui.colorWheel", json!({"harmony": 1})).unwrap_err();
    let rule = app.run("ui.colorWheel", json!({"harmonyRule": "shades"})).unwrap_err();
    for code in ["de", "ja"] {
        let lang = crate::i18n::Lang::from_code(code).expect("registered");
        let shown = crate::i18n::message(lang, &flag);
        assert!(shown != flag && shown.contains("`harmony`"), "{code}: {shown}");
        let shown = crate::i18n::message(lang, &rule);
        assert!(shown != rule && shown.contains("`harmonyRule`") && shown.contains("highContrast3"), "{code}: {shown}");
    }
}

/// The wheel offers exactly the rules whose colors each have a hue of their own, so no two markers
/// share a place on the ring.
#[test]
fn the_wheel_offers_fifteen_rules_without_monochromatic() {
    let rules: Vec<Harmony> = harmony_rules().collect();
    assert_eq!(rules.len(), 15);
    // test-lint: allow all-unguarded Harmony::ALL is a constant list of the 21 rules
    assert!(Harmony::ALL.into_iter().all(|h| rules.contains(&h) == h.hues_differ()));
}
