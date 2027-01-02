//! The Color Wheel panel's Show Harmony drawn headless through the `Fixture`: the markers of a
//! rule's other colors, `ui.colorWheel`'s `harmony` and `harmonyRule`, and the saved settings.

use serde_json::json;
use vectorcraft_color::Color;
use vectorcraft_color::harmony::{self, Harmony};
use vectorcraft_engine::Session;

use super::color_wheel::{Settings, harmony_rules};
use super::tests_color_wheel::Panel;
use crate::VectorcraftApp;
use crate::i18n::LangExt as _;

include!("../../../ui-egui/src/tests/support/panels/tests_color_wheel_harmony.rs");

/// With the complementary rule and a red fill, the marker is the complement the rule gives, and
/// picking it sets the fill to that color, as one undo step.
#[test]
fn a_complementary_marker_sits_opposite_and_a_click_applies_it() {
    let mut p = Panel::new(app(json!("#ff0000"), "complementary"));
    assert_eq!(p.value("Harmony color").as_deref(), Some("#00ffff"));
    let undo = undo_len(&p.app());
    p.click("Harmony color");
    let want = harmony::apply(Harmony::Complementary, Color::rgb(1.0, 0.0, 0.0))[1];
    assert_eq!(fill(&p.app()).to_hex(), want.to_hex());
    assert_eq!(undo_len(&p.app()), undo + 1);
}

/// For black the markers show the harmony of its hue at full saturation and brightness. A click on one with the
/// pointer sets that color, as it does for a red fill.
#[test]
fn a_marker_click_with_the_pointer_applies_a_full_color_from_black_too() {
    for fill_color in ["#ff0000", "#000000"] {
        let mut p = Panel::new(app(json!(fill_color), "complementary"));
        assert_eq!(p.value("Harmony color").as_deref(), Some("#00ffff"), "{fill_color}");
        let undo = undo_len(&p.app());
        p.point("Harmony color");
        assert_eq!(fill(&p.app()).to_hex(), "#00ffff", "{fill_color}");
        assert_eq!(undo_len(&p.app()), undo + 1, "{fill_color}: one undo step");
    }
}

#[test]
fn turning_off_harmony_while_a_marker_is_held_drops_its_color() {
    let mut p = Panel::new(app(json!("#ff0000"), "highContrast"));
    let marker = p.node("Harmony color");
    // The marker is darker than the cyan picked on the ring at the same spot.
    p.fx.press(&marker);
    p.run("ui.colorWheel", json!({"harmony": false}));
    p.fx.release(&marker).idle(2);
    assert_eq!(fill(&p.app()).to_hex(), "#00ffff");
}

/// No markers show with Show Harmony off, in the box view, or with no color to edit.
#[test]
fn markers_show_only_on_the_wheel_with_a_color() {
    let shown = |p: &Panel| p.fx.by_label("Harmony color").is_some();
    assert!(shown(&Panel::new(app(json!("#ff0000"), "triad"))));
    let mut a = app(json!("#ff0000"), "triad");
    a.run("ui.colorWheel", json!({"harmony": false})).unwrap();
    assert!(!shown(&Panel::new(a)));
    let mut a = app(json!("#ff0000"), "triad");
    a.run("ui.colorWheel", json!({"view": "box"})).unwrap();
    assert!(!shown(&Panel::new(a)));
    let mut a = app(json!("#ff0000"), "triad");
    a.run("paint.setFill", json!({"none": true})).unwrap();
    assert!(!shown(&Panel::new(a)));
}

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
