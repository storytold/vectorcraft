//! The numbers of a color mask's key color.

use vectorcraft_color::cms::{DISPLAY_P3, IccProfile, Intent, SRGB, WIDE_GAMUT_RGB, icc::builtin_rgb};

/// Asserts that the numbers of `profile` found for the color that `color` makes in `from` are at
/// most 3 levels of 255 away from `own` on each channel.
fn leads_to(own: [u8; 3], profile: &IccProfile, from: &IccProfile, color: [f32; 3]) {
    let found = super::nearest_numbers(profile, from, color).unwrap().map(|v| (v * 255.0).round() as u8);
    assert!(found.iter().zip(own).all(|(found, own)| found.abs_diff(own) <= 3), "{found:?}, not {own:?}, for {color:?}");
}

/// The numbers that show nearest to a key color at the edge of sRGB are the ones that make it, not
/// others a wide profile shows as the same clipped color.
#[test]
fn the_nearest_numbers_to_a_color_at_the_edge_of_srgb_make_that_color() {
    let (profile, srgb) = (builtin_rgb(WIDE_GAMUT_RGB).unwrap(), builtin_rgb(SRGB).unwrap());
    for own in [[133u8, 235, 93], [150, 235, 60], [120, 200, 90]] {
        let shown = profile.to_srgb(&own.map(|v| f32::from(v) / 255.0), Intent::RelativeColorimetric).unwrap();
        leads_to(own, &profile, &srgb, shown.map(|v| (v * 255.0).round() / 255.0));
    }
}

/// A key color that sRGB has no room for keeps its place in a wide profile. The numbers are computed
/// from the published primaries of the two spaces. Through sRGB, they would be (120, 213, 84).
#[test]
fn the_nearest_numbers_to_a_color_outside_srgb_make_that_color() {
    let (wide, p3) = (builtin_rgb(WIDE_GAMUT_RGB).unwrap(), builtin_rgb(DISPLAY_P3).unwrap());
    leads_to([100, 213, 83], &wide, &p3, [60u8, 210, 90].map(|v| f32::from(v) / 255.0));
}
