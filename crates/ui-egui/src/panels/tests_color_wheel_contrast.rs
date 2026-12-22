//! The Color Wheel panel's Show Contrast row drawn headless through the `Fixture`: the ratio and the
//! AA and AAA results, the color behind the selection, a pinned background, the panel menu, a drag
//! on the wheel, and `ui.colorWheel`.

use serde_json::{Value, json};
use vectorcraft_color::wcag;
use vectorcraft_engine::Session;

use super::tests_color_wheel::Panel;
use crate::VectorcraftApp;
use crate::i18n::LangExt as _;

/// An app with a selected rectangle filled with `fill` and the contrast row shown.
fn app(fill: &str) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 50, "height": 50})).unwrap();
    app.run("paint.setFill", json!({"color": fill})).unwrap();
    app.run("ui.colorWheel", json!({"contrast": true})).unwrap();
    app
}

fn shows(p: &Panel, text: &str) -> bool {
    p.fx.by_label(text).is_some()
}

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
fn the_row_cuts_the_ratio_off_and_fails_aa_just_under_it() {
    let mut app = app("#fdc96e");
    app.run("ui.colorWheel", json!({"contrastBackground": "#355f78"})).unwrap();
    let p = Panel::new(app);
    assert!(shows(&p, "4.49:1"), "4.4963:1 is cut off, not rounded up to 4.50:1");
    assert!(shows(&p, "AA Fail") && shows(&p, "AAA Fail"));
}

/// A gray of 118.6/255 measures 4.5036:1 on white, but the canvas paints it as #777777 (4.478:1):
/// the row shows the measured ratio and fails AA, as `color.contrast` rates it.
#[test]
fn the_row_fails_aa_for_a_color_that_passes_only_before_8_bit_rounding() {
    let gray = 118.6 / 255.0;
    let mut app = app("#000000");
    app.run("paint.setFill", json!({"color": [gray, gray, gray]})).unwrap();
    app.run("ui.colorWheel", json!({"contrastBackground": "#ffffff"})).unwrap();
    let p = Panel::new(app);
    assert!(shows(&p, "4.50:1"));
    assert!(shows(&p, "AA Fail") && shows(&p, "AAA Fail"));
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

/// The panel menu's Show Contrast, Contrast For and Contrast Background rows set the row, and
/// Current Color pins the color the panel edits.
#[test]
fn the_panel_menu_sets_the_row_its_category_and_its_background() {
    let mut app = app("#336699");
    app.run("ui.colorWheel", json!({"contrast": false})).unwrap();
    let run = |app: &mut VectorcraftApp, row: &str| super::color_wheel::run(app, &format!("ui.colorWheel.{row}"), &Value::Null).expect("a menu row");
    run(&mut app, "contrast").unwrap();
    assert!(app.ui.color_wheel.contrast);
    run(&mut app, "contrastFor.largeText").unwrap();
    assert_eq!(app.ui.color_wheel.contrast_for, wcag::Category::LargeText);
    run(&mut app, "contrastBackground.current").unwrap();
    assert_eq!(app.ui.color_wheel.contrast_background.map(|c| c.to_hex()).as_deref(), Some("#336699"));
    run(&mut app, "contrastBackground.below").unwrap();
    assert_eq!(app.ui.color_wheel.contrast_background, None);
    // With no solid color in the active proxy there is no color to pin.
    app.run("paint.setFill", json!({"none": true})).unwrap();
    assert!(run(&mut app, "contrastBackground.current").is_err());
    assert_eq!(app.ui.color_wheel.contrast_background, None, "the error pins nothing");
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

#[test]
fn the_row_follows_the_appearance_of_black() {
    let mut app = app("#000000");
    app.run("paint.setFill", json!({"color": {"c": 0, "m": 0, "y": 0, "k": 100}})).unwrap();
    app.run("ui.colorWheel", json!({"contrastBackground": "#ffffff"})).unwrap();
    app.run("prefs.set", json!({"key": "blackOnScreen", "value": "accurate"})).unwrap();
    let mut p = Panel::new(app);
    let text = |p: &Panel| {
        let r = p.app_mut().session.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
        wcag::ratio_text(r["ratio"].as_f64().unwrap())
    };
    let accurate = text(&p);
    assert!(shows(&p, &accurate), "{accurate}");
    p.run("prefs.set", json!({"key": "blackOnScreen", "value": "rich"}));
    let rich = text(&p);
    assert_ne!(accurate, rich, "rich black draws the black darker");
    assert!(shows(&p, &rich), "the row shows {rich}, not {accurate}");
}

#[test]
fn the_category_changes_the_results_and_graphics_have_no_aaa() {
    let mut app = app("#fdc96e");
    app.run("ui.colorWheel", json!({"contrastBackground": "#355f78", "contrastFor": "largeText"})).unwrap();
    let mut p = Panel::new(app);
    assert!(shows(&p, "AA Pass") && shows(&p, "AAA Fail"));
    p.run("ui.colorWheel", json!({"contrastFor": "graphics"}));
    assert!(shows(&p, "AA Pass") && !shows(&p, "AAA Fail") && !shows(&p, "AAA Pass"));
}

#[test]
fn the_background_is_the_art_behind_the_selection() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 180, "height": 180})).unwrap();
    app.run("paint.setFill", json!({"color": "#ffff00"})).unwrap();
    app.run("object.lock", json!({})).unwrap();
    app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 50, "height": 50})).unwrap();
    app.run("paint.setFill", json!({"color": "#000000"})).unwrap();
    app.run("ui.colorWheel", json!({"contrast": true})).unwrap();
    let p = Panel::new(app);
    let want = wcag::ratio_text(wcag::contrast_ratio([0.0; 3], [1.0, 1.0, 0.0]));
    assert!(shows(&p, &want), "black on the locked yellow: {want}");
    // Screen readers find the chip by its name, with the background's hex value as its value.
    assert_eq!(p.value("Background").as_deref(), Some("#ffff00"));
}

/// A pinned 100 % K is measured as black with a rich black Appearance of Black, and the Background
/// chip names the black the ratio uses.
#[test]
fn the_background_chip_shows_the_black_a_pinned_k_is_measured_as() {
    let mut app = app("#ffffff");
    app.run("ui.colorWheel", json!({"contrastBackground": {"c": 0, "m": 0, "y": 0, "k": 1}})).unwrap();
    app.session.prefs.black_on_screen = "rich".into();
    let p = Panel::new(app);
    assert!(shows(&p, "21.00:1"), "white on black");
    assert_eq!(p.value("Background").as_deref(), Some("#000000"));
}

/// With nothing to measure (a hidden fill row), the chip still shows a pinned 100 % K as the black
/// it is measured as with a rich black Appearance of Black.
#[test]
fn the_background_chip_shows_a_pinned_k_as_black_with_nothing_measured() {
    let mut app = app("#ffffff");
    app.run("ui.colorWheel", json!({"contrastBackground": {"c": 0, "m": 0, "y": 0, "k": 1}})).unwrap();
    app.session.prefs.black_on_screen = "rich".into();
    let fill = {
        let st = app.session.active().unwrap();
        let n = st.doc.node(st.selection.objects[0]).unwrap();
        n.appearance.items.iter().position(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(_))).unwrap()
    };
    app.run("appearance.setItem", json!({"index": fill, "visible": false})).unwrap();
    let p = Panel::new(app);
    assert!(shows(&p, "—"), "nothing is measured");
    assert_eq!(p.value("Background").as_deref(), Some("#000000"));
}

/// A pinned color reads as the paint commands read it: `{model: "cmyk"}` with a component above 1
/// is in percent.
#[test]
fn a_pinned_cmyk_in_percent_reads_as_the_paint_commands_read_it() {
    let mut app = app("#000000");
    app.run("ui.colorWheel", json!({"contrastBackground": {"model": "cmyk", "c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    assert_eq!(app.ui.color_wheel.contrast_background, Some(vectorcraft_color::Color::cmyk(1.0, 0.0, 0.0, 0.0)));
    let saved: crate::UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
    assert_eq!(saved.color_wheel, app.ui.color_wheel, "the saved pin reads back as it was");
}

/// Saved tagged components retain their stored scale; command inputs still use percentages.
#[test]
fn saved_pins_preserve_components_outside_the_unit_range() {
    let mut app = app("#000000");
    for c in [50, 150, -50] {
        app.run("ui.colorWheel", json!({"contrastBackground": {"model": "cmyk", "c": c, "m": 0, "y": 0, "k": 0}})).unwrap();
        let before = app.ui.color_wheel.clone();
        let saved: crate::UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
        assert_eq!(saved.color_wheel, before, "saved components keep their scale: {c}");
    }
    // Older command-shaped pins still load, and malformed tagged pins do not lose other settings.
    for (pin, expected) in [
        (json!({"c": 150, "m": 0, "y": 0, "k": 0}), Some(vectorcraft_color::Color::cmyk(1.5, 0.0, 0.0, 0.0))),
        (json!({"model": "cmyk", "c": 1e300, "m": 0, "y": 0, "k": 0}), None),
        (json!({"model": "cmyk", "c": "bad", "m": 0, "y": 0, "k": 0}), None),
        (Value::Null, None),
    ] {
        let ui: crate::UiState = serde_json::from_value(json!({"color_wheel": {"contrast": true, "contrastBackground": pin}})).unwrap();
        assert!(ui.color_wheel.contrast, "other settings survive: {pin}");
        assert_eq!(ui.color_wheel.contrast_background, expected, "{pin}");
    }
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

#[test]
fn command_colors_keep_large_finite_components_and_reject_nonfinite_components() {
    use vectorcraft_color::Color;
    for color in [Color::cmyk(f32::MAX, -0.5, 0.25, 0.0), Color::gray(f32::MAX)] {
        assert_eq!(vectorcraft_engine::cmd::color_value(&super::color_json(&color)), Some(color));
    }
    for color in [Color::cmyk(f32::INFINITY, 0.0, 0.0, 0.0), Color::gray(f32::NAN)] {
        assert!(vectorcraft_engine::cmd::color_value(&super::color_json(&color)).is_none());
    }
}

#[test]
fn nothing_selected_and_nothing_pinned_shows_no_ratio() {
    let mut app = app("#000000");
    app.run("select.none", json!({})).unwrap();
    let mut p = Panel::new(app);
    assert!(shows(&p, "—"));
    // A pinned background needs no selection: the proxy shows the defaults for new art.
    p.run("ui.colorWheel", json!({"contrastBackground": "#ffffff"}));
    assert!(!shows(&p, "—"));
}

/// With nothing selected the row measures the default fill for new art, and follows a change of
/// it, which leaves the document's revision as it is.
#[test]
fn the_row_follows_the_default_fill_with_nothing_selected() {
    let mut app = app("#000000");
    app.run("select.none", json!({})).unwrap();
    app.run("paint.setFill", json!({"color": "#000000"})).unwrap();
    app.run("ui.colorWheel", json!({"contrastBackground": "#ffffff"})).unwrap();
    let mut p = Panel::new(app);
    assert!(shows(&p, "21.00:1"));
    p.run("paint.setFill", json!({"color": "#ffffff"}));
    assert!(shows(&p, "1.00:1"), "white on the pinned white");
}

/// With nothing selected the row follows a change of new art's opacity too, which leaves the paint
/// and the document's revision as they are.
#[test]
fn the_row_follows_new_arts_opacity_with_nothing_selected() {
    let mut app = app("#000000");
    app.run("select.none", json!({})).unwrap();
    app.run("paint.setFill", json!({"color": "#000000"})).unwrap();
    app.run("ui.colorWheel", json!({"contrastBackground": "#ffffff"})).unwrap();
    app.session.paint.appearance = Some(app.session.new_art());
    let mut p = Panel::new(app);
    assert!(shows(&p, "21.00:1"));
    p.app_mut().session.paint.opacity = 0.5;
    p.fx.idle(2);
    assert!(shows(&p, "3.97:1"), "black at 50 % on the pinned white");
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

/// With no color to measure, a move during an interaction reads the background again at the
/// selection's new place.
#[test]
fn a_move_during_an_interaction_reads_the_background_again() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 200})).unwrap();
    app.run("paint.setFill", json!({"color": "#ffff00"})).unwrap();
    app.run("object.lock", json!({})).unwrap();
    app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap();
    app.run("paint.setFill", json!({"none": true})).unwrap();
    app.run("ui.colorWheel", json!({"contrast": true})).unwrap();
    let mut p = Panel::new(app);
    p.app_mut().session.begin_interaction("test").unwrap();
    p.fx.idle(2);
    assert_eq!(p.value("Background").as_deref(), Some("#ffff00"));
    p.app_mut().run("object.move", json!({"dx": 110, "dy": 0})).unwrap();
    assert!(p.app().session.in_interaction(), "the move is part of the interaction");
    p.fx.idle(2);
    assert_eq!(p.value("Background").as_deref(), Some("#ffffff"), "the background at the new place");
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

/// Without a pin the row asks for the color behind the selection, so a translucent group holding
/// other art behind the object counts as `color.contrast {}` counts it.
#[test]
fn the_row_answers_as_color_contrast_does_inside_a_translucent_group() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 200, "height": 200})).unwrap();
    app.run("paint.setFill", json!({"color": "#ffff00"})).unwrap();
    app.run("object.lock", json!({})).unwrap();
    let id = |v: Value| v["id"].as_u64().unwrap();
    let back = id(app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 120, "height": 120})).unwrap());
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    let front = id(app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 50, "height": 50})).unwrap());
    app.run("paint.setFill", json!({"color": "#0000ff"})).unwrap();
    let g = id(app.run("object.group", json!({"ids": [back, front]})).unwrap());
    app.run("select.set", json!({"ids": [g]})).unwrap();
    app.run("transparency.set", json!({"opacity": 50})).unwrap();
    app.run("select.set", json!({"ids": [front]})).unwrap();
    app.run("ui.colorWheel", json!({"contrast": true})).unwrap();
    let p = Panel::new(app);
    let (want, given) = {
        let mut app = p.app_mut();
        let want = app.session.execute("color.contrast", &json!({})).unwrap();
        let against = want["against"].clone();
        let given = app.session.execute("color.contrast", &json!({"against": against})).unwrap();
        (wcag::ratio_text(want["ratio"].as_f64().unwrap()), wcag::ratio_text(given["ratio"].as_f64().unwrap()))
    };
    assert_ne!(want, given, "the group's other art makes the two answers differ");
    assert!(shows(&p, &want), "the row shows {want}, not {given}");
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

/// Clicks the point of the selected gradient mesh at (`x`, `y`) with the Mesh tool, which picks it
/// alone.
fn pick_point(s: &mut Session, x: f64, y: f64) {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let v = vectorcraft_engine::ViewInfo::default();
    s.select_tool("mesh", v).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, x, y), v).unwrap();
    }
}

/// The row asks again when the Mesh tool picks another point, which changes no document revision:
/// here a black point at 50 % after an opaque black one.
#[test]
fn the_row_follows_the_picked_mesh_points() {
    let mut app = app("#000000");
    app.run("object.mesh.create", json!({"rows": 1, "cols": 1})).unwrap();
    app.run("ui.colorWheel", json!({"contrastBackground": "#ffffff"})).unwrap();
    pick_point(&mut app.session, 40.0, 40.0);
    app.run("transparency.set", json!({"opacity": 50})).unwrap();
    pick_point(&mut app.session, 90.0, 40.0);
    let mut p = Panel::new(app);
    assert!(shows(&p, "21.00:1"), "the opaque top-right point");
    let revision = |p: &Panel| p.app().session.active().map(|d| d.revision);
    let before = revision(&p);
    pick_point(&mut p.app_mut().session, 40.0, 40.0);
    assert_eq!(revision(&p), before, "a pick is no document change");
    p.fx.idle(2);
    let gray = wcag::ratio_text(wcag::contrast_ratio([0.5; 3], [1.0; 3]));
    assert!(shows(&p, &gray), "the top-left point at 50 % shows {gray}");
}

#[test]
fn ui_color_wheel_sets_the_keys_given_and_refuses_bad_values() {
    let mut app = app("#000000");
    let r = app.run("ui.colorWheel", json!({"contrastFor": "graphics", "contrastBackground": "#ff0000"})).unwrap();
    assert_eq!(r["contrast"], true, "keys left out keep their values");
    assert_eq!(r["contrastFor"], "graphics");
    assert_eq!(app.ui.color_wheel.contrast_background.map(|c| c.to_hex()).as_deref(), Some("#ff0000"));
    let before = app.ui.color_wheel.clone();
    for (p, e) in [
        (json!({"contrast": "yes"}), "`contrast` must be true or false"),
        (json!({"contrastFor": "huge"}), "`contrastFor` must be one of normalText, largeText, graphics"),
        (json!({"contrastFor": 3}), "`contrastFor` must be one of normalText, largeText, graphics"),
        (json!({"contrastBackground": "nope"}), "`contrastBackground` must be a color or null"),
        (json!({"contrast": false, "contrastBackground": 5}), "`contrastBackground` must be a color or null"),
        (json!({"contrastBackground": {"model": "rgb", "r": 1e300, "g": 0, "b": 0}}), "`contrastBackground` must be a color or null"),
        (json!({"contrastBackground": {"c": 0, "m": 0, "y": 0, "k": 1e300}}), "`contrastBackground` must be a color or null"),
    ] {
        assert_eq!(app.run("ui.colorWheel", p.clone()).unwrap_err(), e, "{p}");
    }
    assert_eq!(app.ui.color_wheel, before, "an error changes nothing");
    let r = app.run("ui.colorWheel", json!({"contrastBackground": null})).unwrap();
    assert_eq!(r["contrastBackground"], Value::Null, "null goes back to the color behind the selection");
    assert_eq!(app.run("ui.colorWheel", json!({})).unwrap(), r, "{{}} reads the settings");
}

#[test]
fn the_settings_are_saved_and_each_key_reads_on_its_own() {
    let mut app = app("#000000");
    app.run("ui.colorWheel", json!({"contrastFor": "largeText", "contrastBackground": {"c": 0, "m": 1, "y": 0, "k": 0}})).unwrap();
    let saved: crate::UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
    assert_eq!(saved.color_wheel, app.ui.color_wheel);
    let ui: crate::UiState =
        serde_json::from_value(json!({"color_wheel": {"contrast": true, "contrastFor": "huge", "contrastBackground": 5}, "place_link": false}))
            .unwrap();
    assert!(ui.color_wheel.contrast, "a key that reads keeps its value");
    assert_eq!((ui.color_wheel.contrast_for, ui.color_wheel.contrast_background), (wcag::Category::NormalText, None));
    assert!(!ui.place_link, "the other preferences still load");
    let ui: crate::UiState = serde_json::from_value(json!({"color_wheel": 3, "place_link": false})).unwrap();
    assert_eq!((ui.color_wheel, ui.place_link), (Default::default(), false));
}

#[test]
fn ui_color_wheel_answers_junk_params_without_a_panic() {
    let doc = crate::menus::UI_COMMANDS.iter().find(|c| c.0 == "ui.colorWheel").expect("registered").3;
    let mut app = app("#336699");
    for p in vectorcraft_testkit::strategies::junk_params(doc, "/nonexistent").into_iter().chain(vectorcraft_testkit::strategies::junk_values()) {
        let _ = app.run("ui.colorWheel", p);
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    assert_eq!(app.run("ui.colorWheel", json!({"contrast": true})).unwrap()["contrast"], true);
}

/// Drawing mode changes do not edit the document, but change which containers draw new art.
#[test]
fn the_row_follows_draw_inside_without_a_document_edit() {
    let mut app = app("#000000");
    let target = app.session.active().unwrap().selection.objects[0];
    app.run("object.group", json!({})).unwrap();
    app.run("transparency.set", json!({"opacity": 50})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.run("paint.default", json!({})).unwrap();
    app.run("paint.setFill", json!({"color": "#000000"})).unwrap();
    app.run("ui.colorWheel", json!({"contrastBackground": "#ffffff"})).unwrap();
    let mut p = Panel::new(app);
    assert!(shows(&p, "21.00:1"));
    let revision = p.app().session.active().unwrap().revision;
    p.app_mut().session.draw_mode = vectorcraft_engine::DrawMode::Inside;
    p.app_mut().session.draw_inside = Some(target);
    p.fx.idle(2);
    let gray = wcag::ratio_text(wcag::contrast_ratio([0.5; 3], [1.0; 3]));
    assert!(shows(&p, &gray), "Draw Inside measures through the target's group");
    p.app_mut().session.draw_inside = Some(vectorcraft_doc::NodeId(u64::MAX));
    p.fx.idle(2);
    assert!(shows(&p, "21.00:1"), "a stale target falls back to the layer");
    p.app_mut().session.draw_mode = vectorcraft_engine::DrawMode::Normal;
    p.app_mut().session.draw_inside = Some(target);
    p.fx.idle(2);
    assert!(shows(&p, "21.00:1"), "Normal ignores the remembered target");
    assert_eq!(p.app().session.active().unwrap().revision, revision);
}
