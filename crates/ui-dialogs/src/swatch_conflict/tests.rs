use std::sync::Arc;

use vectorcraft_color::{Color, cms};

/// A chip shows its swatch's color in a document whose RGB space is not sRGB too: `clipboard.conflicts` lists the
/// color as it displays.
#[test]
fn a_chip_shows_the_swatchs_color_in_a_wide_rgb_space() {
    let settings = cms::ColorSettings { rgb: cms::PROPHOTO_RGB.into(), ..Default::default() };
    cms::with_active(Arc::new(cms::Cms::new(&settings).unwrap()), || {
        let swatch = Color::rgb8(120, 100, 90);
        let listed = swatch.to_hex();
        assert_ne!(listed, "#78645a", "the space gives the swatch's numbers another display color");
        assert_eq!(egui::Color32::from(super::chip(Some(&listed))), crate::panels::c32(&swatch));
    });
}
