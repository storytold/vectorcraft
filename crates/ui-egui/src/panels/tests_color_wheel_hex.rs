//! The Color Wheel panel's Show Hex Field drawn headless through the `Fixture`: the setting and
//! `ui.colorWheel`, hex with an alpha and CSS colors typed into the field, the opacity they set,
//! nothing selected, a selection mixing type and other art, gradient stops and freeform points,
//! and refused text.

use craft::ui::testing::Target;
use egui::{Key, Modifiers, vec2};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_engine::Session;

use super::color_wheel::hex_text;
use super::tests_color_wheel::Panel;
use crate::VectorcraftApp;

include!("../tests/support/panels/tests_color_wheel_hex.rs");

/// The field shows six digits, and two more when the opacity rounds to less than `ff`.
#[test]
fn the_field_shows_the_alpha_only_under_full_opacity() {
    let p = panel(app());
    assert_eq!(shown(&p), "FF0000");
    let mut app = app();
    app.run("paint.setFill", json!({"opacity": 50})).unwrap();
    let p = panel(app);
    assert_eq!(shown(&p), "FF000080");
    assert_eq!(hex_text(None, Some(0.5)), "");
    assert_eq!(hex_text(Some(&Color::rgb8(0x33, 0x66, 0x99)), Some(0.999)), "336699", "an opacity that rounds to ff shows no alpha");
    assert_eq!(hex_text(Some(&Color::rgb8(0x33, 0x66, 0x99)), None), "336699");
}

/// A pick after a typed text sets its own components, also where they stay as they were drawn.
#[test]
fn a_pick_after_typing_sets_the_components_of_the_part_clicked() {
    use super::color_wheel::rebased_hsb;
    let (drawn, typed) = ([0.0, 1.0, 1.0], [210.0, 0.5, 0.4]);
    // The picked HSB, whether the pointer is in the square, and the color left.
    for (picked, in_square, expected) in [
        ([0.0, 1.0, 1.0], true, [210.0, 1.0, 1.0]),
        ([0.0, 1.0, 1.0], false, [0.0, 0.5, 0.4]),
        ([0.0, 0.3, 1.0], true, [210.0, 0.3, 1.0]),
        ([0.0, 0.3, 1.0], false, [210.0, 0.3, 1.0]),
        ([90.0, 1.0, 1.0], false, [90.0, 0.5, 0.4]),
    ] {
        let left = rebased_hsb(picked, in_square, drawn, typed);
        let off = [0, 1, 2].map(|i: usize| (left[i] - expected[i]).abs());
        assert!(off.iter().sum::<f32>() < 1e-3, "{picked:?} {in_square}: {left:?}");
    }
}

/// A selected freeform point takes the color and the alpha.
#[test]
fn a_freeform_point_takes_the_color_and_the_alpha() {
    let mut app = app();
    app.run("paint.setFill", json!({"gradient": {"kind": "freeform"}})).unwrap();
    let mut p = panel(app);
    type_in(&mut p, "#33669980");
    let Paint::Gradient(g) = crate::panels::current_paints(&p.app()).0 else { panic!("still a gradient") };
    let f = super::gradient::shown_points(&g);
    assert_eq!(f.points[0].color.to_hex(), "#336699");
    assert!((f.points[0].opacity - 0.502).abs() < 1e-4, "{}", f.points[0].opacity);
}
