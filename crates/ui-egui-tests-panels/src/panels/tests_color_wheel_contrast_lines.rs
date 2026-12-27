//! The Color Wheel panel's contrast lines on the box's field and the wheel's square, and the chip of
//! the closest passing color in the contrast row, drawn headless through the `Fixture`.

use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_engine::Session;

use super::tests_color_wheel::Panel;
use crate::VectorcraftApp;

include!("../../../ui-egui/src/tests/support/panels/tests_color_wheel_contrast_lines.rs");

const CHIP: &str = "The closest color that passes AA: click to apply it.";

/// The fix `color.contrast` answers for AA against the pinned #355F78.
fn aa_fix(p: &Panel) -> Color {
    let want = p.app_mut().session.execute("color.contrast", &json!({"against": "#355f78"})).unwrap();
    serde_json::from_value(want["fix"]["aa"].clone()).unwrap()
}

fn fill(p: &Panel) -> Paint {
    p.app().session.proxy_paints().0
}

#[test]
fn the_chip_applies_the_fix_color_answers() {
    let mut p = Panel::new(app("wheel", "hue"));
    let fix = aa_fix(&p);
    p.point(CHIP);
    match fill(&p) {
        Paint::Solid { color, .. } => assert_eq!(color, fix),
        other => panic!("the fill is {other:?}"),
    }
    assert!(p.fx.by_label(CHIP).is_none(), "the color now passes AA: no chip");
    assert!(p.fx.by_label("AA Pass").is_some());
}

/// A screen reader's click on the chip applies the color as a pointer click does.
#[test]
fn a_screen_readers_click_applies_the_fix() {
    let mut p = Panel::new(app("box", "hue"));
    let fix = aa_fix(&p);
    p.click(CHIP);
    match fill(&p) {
        Paint::Solid { color, .. } => assert_eq!(color, fix),
        other => panic!("the fill is {other:?}"),
    }
}

#[test]
fn the_chip_offers_aaa_once_aa_passes_and_nothing_once_both_pass() {
    let mut app = app("wheel", "hue");
    app.run("ui.colorWheel", json!({"contrastFor": "largeText"})).unwrap();
    let p = Panel::new(app);
    assert!(p.fx.by_label(CHIP).is_none(), "4.49:1 meets large text AA");
    assert!(p.fx.by_label("The closest color that passes AAA: click to apply it.").is_some());
    let mut app = self::app("wheel", "hue");
    app.run("paint.setFill", json!({"color": "#ffffff"})).unwrap();
    app.run("ui.colorWheel", json!({"contrastFor": "largeText"})).unwrap();
    let p = Panel::new(app);
    for level in ["AA", "AAA"] {
        assert!(p.fx.by_label(&format!("The closest color that passes {level}: click to apply it.")).is_none());
    }
}

#[test]
fn the_panel_keeps_its_height_when_the_chip_goes() {
    let height = |fill: &str| {
        let mut app = app("box", "hue");
        app.run("paint.setFill", json!({"color": fill})).unwrap();
        Panel::new(app).fx.shown().height()
    };
    // #FDC96E fails AA and shows the chip; #FFFFFF passes both levels and hides it.
    assert_eq!(height("#fdc96e"), height("#ffffff"));
}
