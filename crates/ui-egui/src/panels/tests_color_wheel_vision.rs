//! The Color Wheel panel's Show Color Vision Preview row drawn headless through the `Fixture`: the
//! simulated colors and their names, a gray fill, no solid color, and `ui.colorWheel`.

use serde_json::{Value, json};
use vectorcraft_color::Color;
use vectorcraft_color::cms::{self, ProofSetup, ProofTarget};
use vectorcraft_engine::Session;

use super::color_wheel::vision_colors;
use super::tests_color_wheel::Panel;
use crate::VectorcraftApp;

include!("../tests/support/panels/tests_color_wheel_vision.rs");

/// `#rrggbb` of display sRGB `rgb`, as the chips report it.
fn hex([r, g, b]: [f32; 3]) -> String {
    craft::theme::Srgba::new(r, g, b, 1.0).to_hex()
}

const NAMES: [&str; 4] = ["Protanopia", "Deuteranopia", "Tritanopia", "Achromatopsia"];

fn fill(app: &VectorcraftApp) -> Color {
    super::current_paints(app).0.color().expect("a solid fill")
}

/// The protanopia, deuteranopia and tritanopia cells show the fill as View › Proof Setup's
/// simulations show it: each reports the simulation's hex value.
#[test]
fn the_chips_show_the_proof_setup_simulations_of_the_fill() {
    let p = Panel::new(app(json!("#3366cc")));
    let cms = cms::active();
    let srgb = cms.display_rgb(&fill(&p.app()));
    for (name, target) in
        [("Protanopia", ProofTarget::Protanopia), ("Deuteranopia", ProofTarget::Deuteranopia), ("Tritanopia", ProofTarget::Tritanopia)]
    {
        let want = hex(cms.proof_srgb(srgb, &ProofSetup { target, ..Default::default() }));
        assert_eq!(p.value(name).as_deref(), Some(want.as_str()), "{name}");
    }
}

/// The achromatopsia cell of a red fill is the gray with red's CIE L* (D50, about 54.29: 828282),
/// and the simulations of a pure red differ from it and from each other.
#[test]
fn the_achromatopsia_chip_is_the_gray_of_the_colors_lightness() {
    let cms = cms::active();
    let [p, d, t, a] = vision_colors(&cms, &Color::rgb(1.0, 0.0, 0.0));
    assert_eq!(hex(a), "#828282");
    assert_ne!(hex(p), hex(d));
    assert_ne!(hex(t), hex(a));
    let panel = Panel::new(app(json!("#ff0000")));
    assert_eq!(panel.value("Achromatopsia").as_deref(), Some("#828282"));
}

/// A gray fill is the same gray in all four simulations.
#[test]
fn a_gray_fill_is_the_same_gray_in_every_chip() {
    let cms = cms::active();
    let gray = Color::from_hex("#808080").unwrap();
    let want = hex(cms.display_rgb(&gray));
    for (name, sim) in NAMES.iter().zip(vision_colors(&cms, &gray)) {
        assert_eq!(hex(sim), want, "{name} shows {want}");
    }
}

/// With a None fill the cells carry only their names, with no color: a swatch reports a clear one.
#[test]
fn with_a_none_fill_the_chips_have_no_color() {
    let mut a = app(json!("#ff0000"));
    a.run("paint.setFill", json!({"none": true})).unwrap();
    let p = Panel::new(a);
    for name in NAMES {
        assert_eq!(p.value(name).as_deref(), Some("#00000000"), "{name} has no color");
    }
}
