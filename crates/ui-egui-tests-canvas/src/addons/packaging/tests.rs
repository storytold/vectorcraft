use std::sync::Arc;

use serde_json::json;
use vectorcraft_color::{Color, Paint, Swatch};
use vectorcraft_doc::ColorMode;
use vectorcraft_engine::Session;

use super::{SET_FOLD_ANGLE, show};
use crate::i18n::LangExt as _;
use crate::tests::panel_harness::{Panel, assert_shown_printable, duotone, duotones_overprint};
use crate::{VectorcraftApp, menus};

include!("../../../../ui-egui/src/tests/support/addons/packaging/tests.rs");

/// A role's thumbnail shows the document's swatch of the role's name as the other paint previews do: two spot inks of a
/// gradient printed over each other, and an out-of-gamut color of a CMYK document as its nearest CMYK reproduction.
#[test]
fn a_role_thumbnail_shows_its_swatch_as_the_document_does() {
    let with_swatches = |swatches: Vec<Swatch>, mode: ColorMode| {
        let (mut app, a, _) = app();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        let doc = Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
        doc.color_mode = mode;
        doc.swatches.extend(swatches);
        Panel::new(app, show)
    };
    let mut panel = with_swatches(duotone("Cut").to_vec(), ColorMode::Rgb);
    assert_eq!(duotones_overprint(&mut panel), [true]);

    let blue = Color::rgb8(0, 0, 255);
    let cut = Swatch { name: "Cut".into(), paint: Paint::solid(blue), global: true, spot: true };
    assert_shown_printable(&mut with_swatches(vec![cut], ColorMode::Cmyk), blue, 1);
}

/// The messages `addon.packaging.check` gives its issues, one for each code (three for `noCut`).
const ISSUE_MESSAGES: &[&str] = &[
    "No cut lines are in the selection.",
    "No cut lines are in the document.",
    "No cut lines are among the given objects.",
    "The cut lines do not enclose an area.",
    "A cut line ends without meeting another cut line.",
    "A gap between cut lines was closed.",
    "The fold lines are too complex to check.",
    "A cut line and a crease lie on top of each other.",
    "Two fold lines lie on top of each other.",
    "A crease ends inside a panel.",
    "A crease does not divide two panels.",
    "A crease lies outside the cut outline, wholly or in part.",
    "The pieces of a hinge are not on one straight line.",
    "A gap between cut lines is too narrow to tell apart.",
    "A cut-out area holds other fold lines or another blank.",
    "A panel is not joined to the rest by a crease.",
    "A fold line is on a non-printing layer.",
];

#[test]
fn every_issue_message_translates_in_every_complete_message_catalog() {
    for code in [
        "cs", "de", "el", "es", "fr", "hi", "hu", "it", "ja", "ka", "ko", "pl", "pt-br", "ru", "sv", "uk", "vi", "zh-hans", "zh-hant", "fi", "tr",
        "ca", "nl", "da",
    ] {
        let lang = crate::i18n::Lang::from_code(code).unwrap();
        let no_fold_line = "select a crease, partial cut or perforation line that is neither locked nor hidden";
        for m in ISSUE_MESSAGES.iter().copied().chain(["Panels: 3, hinges: 2, errors: 1, warnings: 0", no_fold_line]) {
            assert_ne!(crate::i18n::message(lang, m), m, "{code}: {m}");
        }
    }
}

#[test]
fn set_fold_angle_is_listed_after_check_fold_lines() {
    let (app, _, _) = app();
    let entries = menus::menu_entries(&app);
    let items: Vec<&str> = entries.iter().filter(|e| e.path == ["Object", "Plug-ins", "Packaging Tools"]).map(|e| e.label.as_str()).collect();
    let at = |label: &str| items.iter().position(|l| *l == label).unwrap_or_else(|| panic!("{label}: {items:?}"));
    assert_eq!(at("Set Fold Angle…"), at("Check Fold Lines") + 1);
    let item = entries.iter().find(|e| e.label == "Set Fold Angle…").expect("listed");
    assert_eq!(item.command.as_deref(), Some(SET_FOLD_ANGLE));
}

/// An angle typed for one crease and not entered is dropped when another crease is selected.
#[test]
fn an_unfinished_fold_angle_does_not_reach_another_crease() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let (mut app, _, _) = app();
    let [first, second] =
        ["M20 100 L120 100", "M20 150 L120 150"].map(|d| app.run("path.create", json!({ "d": d })).unwrap()["id"].as_u64().unwrap());
    app.run("addon.packaging.setRole", json!({"role": "crease", "ids": [first, second]})).unwrap();
    app.run("select.set", json!({"ids": [first]})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.click_role("Fold Angle", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("20+");
    panel.app().run("select.set", json!({"ids": [second]})).unwrap();
    panel.frame();
    panel.type_text("30");
    panel.key(Key::Enter, Modifiers::NONE);
    let set = vectorcraft_engine::cmd::selection_fold_angles(&panel.app().session).angle;
    assert_eq!(set, Some(30.0), "the second crease takes 30, not 20+30");
}

/// Fold Angle is blank while the selected creases differ in it. Clearing the field after a typed angle gives each crease its
/// own angle back, and a field left blank records no undo step.
#[test]
fn a_cleared_fold_angle_gives_each_crease_its_own_back() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let (mut app, _, _) = app();
    let creases = ["M20 100 L120 100", "M20 150 L120 150"].map(|d| app.run("path.create", json!({ "d": d })).unwrap()["id"].as_u64().unwrap());
    app.run("addon.packaging.setRole", json!({"role": "crease", "ids": creases})).unwrap();
    app.run(SET_FOLD_ANGLE, json!({"angle": 30, "ids": [creases[0]]})).unwrap();
    app.run("select.set", json!({"ids": creases})).unwrap();
    let state = |panel: &Panel| {
        let app = panel.app();
        let st = app.session.active().unwrap();
        (st.doc.clone(), st.history.undo.len())
    };
    let angle = |panel: &Panel| vectorcraft_engine::cmd::selection_fold_angles(&panel.app().session).angle;
    let mut panel = Panel::new(app, show);
    let before = state(&panel);
    assert_eq!(angle(&panel), None);
    panel.click_role("Fold Angle", Role::SPIN_BUTTON);
    panel.type_text("20");
    assert_eq!(angle(&panel), Some(20.0));
    panel.key(Key::A, Modifiers::COMMAND);
    panel.key(Key::Backspace, Modifiers::NONE);
    assert!(state(&panel).0 == before.0, "cleared");
    panel.key(Key::Enter, Modifiers::NONE);
    assert!(state(&panel) == before, "left blank");
}

#[test]
fn a_fold_angle_field_shows_every_place_the_angle_has() {
    use super::angle_places;
    assert_eq!([None, Some(90.0), Some(-135.5), Some(179.9999999), Some(1e-12)].map(angle_places), [1, 1, 1, 7, 12]);
}
