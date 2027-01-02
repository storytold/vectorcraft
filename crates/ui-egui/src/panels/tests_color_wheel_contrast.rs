//! The Color Wheel panel's Show Contrast row drawn headless through the `Fixture`: the ratio and the
//! AA and AAA results, the color behind the selection, a pinned background, the panel menu, a drag
//! on the wheel, and `ui.colorWheel`.

use serde_json::{Value, json};
use vectorcraft_color::wcag;
use vectorcraft_engine::Session;

use super::tests_color_wheel::Panel;
use crate::VectorcraftApp;
use crate::i18n::LangExt as _;

include!("../tests/support/panels/tests_color_wheel_contrast.rs");

/// The background read on its own, as `#rrggbb`, if the row read one.
fn behind(p: &Panel) -> Option<Option<String>> {
    p.app().ui.color_wheel_panel.behind.as_ref().map(|(_, hex)| hex.clone())
}

/// The background in the row's kept answer.
fn measured(p: &Panel) -> Option<String> {
    let app = p.app();
    let answer = app.ui.color_wheel_panel.ratio.as_ref().and_then(|(_, r)| r.as_ref());
    answer.and_then(|r| r["against"].as_str().map(str::to_string))
}

#[test]
fn the_contrast_for_menu_shows_the_categories_in_the_interface_language() {
    use vectorcraft_color::wcag::Category;
    crate::i18n::set_current(crate::i18n::Lang::from_code("de").expect("de registered"));
    let names: Vec<&str> = Category::ALL.iter().map(|c| super::color_wheel::category_name(*c)).collect();
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert_eq!(names, ["Normaler Text", "Großer Text", crate::i18n::tr(crate::i18n::Lang::from_code("de").unwrap(), "Graphics")]);
    assert_ne!(names[0], Category::NormalText.label());
}

/// An answer kept under other color settings (here a profiles generation not yet reached) is asked
/// again: Edit › Color Settings changes how a color displays without a document revision.
#[test]
fn an_answer_kept_under_other_color_settings_is_asked_again() {
    let mut app = app("#000000");
    app.run("ui.colorWheel", json!({"contrastBackground": "#ffffff"})).unwrap();
    let mut p = Panel::new(app);
    assert!(shows(&p, "21.00:1"));
    {
        let mut app = p.app_mut();
        let (key, answer) = app.ui.color_wheel_panel.ratio.as_mut().expect("the row keeps its answer");
        let stale = answer.as_mut().expect("an answer");
        stale["ratio"] = json!(1.0);
        key.under.1 = u64::MAX;
    }
    p.fx.idle(2);
    assert!(shows(&p, "21.00:1"), "the answer is asked again under the current settings");
}

/// Measurement, fallback contours and Current Color preserve the command's stored components.
#[test]
fn pinned_measurements_preserve_cmyk_and_gray_components() {
    for pin in [
        json!({"model": "cmyk", "c": 100, "m": 0, "y": 0, "k": 0}),
        json!({"model": "cmyk", "c": 150, "m": 25, "y": 0, "k": 0}),
        json!({"model": "cmyk", "c": -0.5, "m": 0, "y": 0, "k": 0}),
        json!({"model": "cmyk", "c": 0, "m": 150, "y": 0, "k": 0}),
        json!({"model": "cmyk", "c": 0, "m": 0, "y": 150, "k": 0}),
        json!({"model": "cmyk", "c": 0, "m": 0, "y": 0, "k": 150}),
        json!({"model": "gray", "k": 1.5}),
        json!({"model": "gray", "k": 0.5}),
        json!({"model": "gray", "k": -0.5}),
        json!([0.2, 0.4, 0.6]),
        json!({"l": 55, "a": 20, "b": -10}),
    ] {
        let mut app = app("#000000");
        let stored = vectorcraft_engine::cmd::color_value(&pin).unwrap();
        let expected = app.session.execute("color.contrast", &json!({"against": pin})).unwrap();
        app.run("ui.colorWheel", json!({"contrastBackground": pin})).unwrap();
        let saved: crate::UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
        app.ui.color_wheel = saved.color_wheel;
        let mut panel = Panel::new(app);
        assert_eq!(panel.app().ui.color_wheel_panel.ratio.as_ref().unwrap().1.as_ref(), Some(&expected), "pin {pin}");
        assert_eq!(vectorcraft_engine::cmd::color_value(&super::color_json(&stored)), Some(stored), "command round trip {pin}");
        panel.fx.idle(2);
        assert_eq!(measured(&panel).as_deref(), expected["against"].as_str(), "cached pin {pin}");
        let contours = panel.app().ui.color_wheel_panel.lines.as_ref().unwrap().1.clone();
        panel.run("paint.setFill", json!({"none": true}));
        assert!(panel.app().ui.color_wheel_panel.ratio.as_ref().unwrap().1.is_none(), "no paint to measure");
        assert_eq!(panel.value("Background").as_deref(), expected["against"].as_str(), "contours keep pin {pin}");
        assert_eq!(panel.app().ui.color_wheel_panel.lines.as_ref().unwrap().1, contours, "missing paint keeps the same passing contours");
        panel.run("paint.setFill", json!({"color": pin, "keepModel": true}));
        let current = super::color::target_now(&panel.app()).color().unwrap();
        super::color_wheel::run(&mut panel.app_mut(), "ui.colorWheel.contrastBackground.current", &Value::Null).unwrap().unwrap();
        assert_eq!(panel.app().ui.color_wheel.contrast_background, Some(current), "Current Color keeps {pin}");
    }
}

/// During a drag on the wheel every preview raises the document's revision, and the row asks again
/// for the ratio, whose answer gives the chip: the background is not read on its own as well.
#[test]
fn a_drag_on_the_wheel_reads_the_background_only_with_the_ratio() {
    let mut p = Panel::new(app("#336699"));
    assert_eq!(measured(&p).as_deref(), Some("#ffffff"));
    assert!(behind(&p).is_none(), "the answer gave the background");
    let ratio = |p: &Panel| p.app().ui.color_wheel_panel.ratio.as_ref().and_then(|(_, r)| r.as_ref()).and_then(|r| r["ratio"].as_f64());
    let first = ratio(&p);
    // A drag on the hue ring, near its right edge.
    let wheel = p.node("Color wheel").rect;
    let at = wheel.center() + egui::vec2(wheel.width() * 0.45, 0.0);
    let by = egui::vec2(0.0, 24.0);
    p.fx.drag_hold_at(at, by);
    assert!(p.app().session.in_interaction(), "the drag previews on an interaction");
    assert_ne!(ratio(&p), first, "the row asked again for the previewed color");
    p.fx.release_at(at + by).idle(2);
    assert!(!p.app().session.in_interaction(), "the release ends the drag");
    assert!(behind(&p).is_none(), "the background was not read on its own during or after the drag");
    assert_eq!(measured(&p).as_deref(), Some("#ffffff"));
}

/// With no color to measure the row has no ratio, and the chip still shows the background a pick
/// would be measured against, read again for another selection during an interaction.
#[test]
fn a_paint_with_no_color_still_shows_the_background() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 200})).unwrap();
    app.run("paint.setFill", json!({"color": "#ffff00"})).unwrap();
    app.run("object.lock", json!({})).unwrap();
    let id = |v: Value| v["id"].as_u64().unwrap();
    let b = id(app.run("shape.rectangle", json!({"x": 130, "y": 20, "width": 40, "height": 40})).unwrap());
    app.run("paint.setFill", json!({"none": true})).unwrap();
    app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap();
    app.run("paint.setFill", json!({"none": true})).unwrap();
    app.run("ui.colorWheel", json!({"contrast": true})).unwrap();
    let mut p = Panel::new(app);
    assert!(shows(&p, "—"), "a fill of None has no ratio");
    assert_eq!(p.value("Background").as_deref(), Some("#ffff00"));
    assert!(behind(&p).is_none(), "the background a pick is measured against was not read again on its own");
    p.app_mut().run("select.set", json!({"ids": [b]})).unwrap();
    p.app_mut().session.begin_interaction("test").unwrap();
    p.fx.idle(2);
    assert_eq!(p.value("Background").as_deref(), Some("#ffffff"), "the other selection's background is read during the interaction");
}

/// An interaction keeps no answer for another selection: the row asks again, and the chip shows
/// the other selection's background.
#[test]
fn an_interaction_reads_the_background_again_for_another_selection() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 200})).unwrap();
    app.run("paint.setFill", json!({"color": "#ffff00"})).unwrap();
    app.run("object.lock", json!({})).unwrap();
    let id = |v: Value| v["id"].as_u64().unwrap();
    let b = id(app.run("shape.rectangle", json!({"x": 130, "y": 20, "width": 40, "height": 40})).unwrap());
    app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap();
    app.run("paint.setFill", json!({"color": "#000000"})).unwrap();
    app.run("ui.colorWheel", json!({"contrast": true})).unwrap();
    let mut p = Panel::new(app);
    assert_eq!(measured(&p).as_deref(), Some("#ffff00"));
    p.app_mut().run("select.set", json!({"ids": [b]})).unwrap();
    p.app_mut().session.begin_interaction("test").unwrap();
    p.fx.idle(2);
    assert_eq!(measured(&p).as_deref(), Some("#ffffff"), "the other selection's background is read during the interaction");
    assert_eq!(p.value("Background").as_deref(), Some("#ffffff"));
}

/// The row measures the gradient stop a preview shows as selected, and measures again when a preview shows another
/// stop without changing the document.
#[test]
fn the_row_measures_the_stop_a_preview_shows() {
    let mut app = app("#000000");
    let stops = json!([{"offset": 0, "color": "#000000"}, {"offset": 1, "color": "#ffffff"}]);
    app.run("paint.setFill", json!({"gradient": {"stops": stops}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 0})).unwrap();
    let mut p = Panel::new(app);
    let ratio = |p: &Panel| {
        let app = p.app();
        app.ui.color_wheel_panel.ratio.as_ref().and_then(|(_, r)| r.as_ref()).and_then(|r| r["ratio"].as_f64())
    };
    p.app_mut().session.begin_interaction("Gradient").unwrap();
    p.fx.idle(2);
    assert!(ratio(&p).is_some_and(|r| (r - 21.0).abs() < 1e-3), "the black stop: {:?}", ratio(&p));
    let black = wcag::ratio_text(21.0);
    let white = wcag::ratio_text(1.0);
    assert!(shows(&p, &black), "the row shows the black stop's ratio");
    assert!(p.app_mut().session.preview_stop(Some(1)));
    p.fx.idle(2);
    assert!(ratio(&p).is_some_and(|r| (r - 1.0).abs() < 1e-3), "the white stop the preview shows: {:?}", ratio(&p));
    assert!(shows(&p, &white), "the row shows the white stop's ratio");
    assert!(!shows(&p, &black), "the row no longer shows the black stop's ratio");
}
