//! The numbers of a color mask's key color.

/// The numbers that show nearest to a key color at the edge of sRGB are the ones that make it, not
/// others a wide profile shows as the same clipped color.
#[test]
fn the_nearest_numbers_to_a_color_at_the_edge_of_srgb_make_that_color() {
    use vectorcraft_color::cms::{Intent, WIDE_GAMUT_RGB, icc::builtin_rgb};
    let profile = builtin_rgb(WIDE_GAMUT_RGB).unwrap();
    for own in [[133u8, 235, 93], [150, 235, 60], [120, 200, 90]] {
        let shown = profile.to_srgb(&own.map(|v| f32::from(v) / 255.0), Intent::RelativeColorimetric).unwrap();
        let key = shown.map(|v| (v * 255.0).round() / 255.0);
        let found = super::nearest_numbers(&profile, key).unwrap().map(|v| (v * 255.0).round() as u8);
        let off = [0, 1, 2].map(|i| found[i].abs_diff(own[i]));
        assert!(off[0].max(off[1]).max(off[2]) <= 3, "{found:?}, not {own:?}, shows {shown:?}");
    }
}
