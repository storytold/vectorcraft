use vectorcraft_color::cms::{ColorSettings, DISPLAY_P3};

use super::*;

/// The sampler answers display sRGB: with Display P3 as the working space, the color it becomes
/// still shows as the sampled #123456.
#[test]
fn a_wide_working_space_shows_the_sampled_color() {
    let p3 = Cms::new(&ColorSettings { rgb: DISPLAY_P3.into(), ..Default::default() }).unwrap();
    let srgb = [0x12, 0x34, 0x56].map(|v| v as f32 / 255.0);
    let Color::Rgb { r, g, b } = sampled(&p3, srgb) else { panic!("not RGB") };
    let shown = p3.rgb_to_srgb([r, g, b]);
    for (s, v) in shown.iter().zip(srgb) {
        assert!((s - v).abs() < 0.5 / 255.0, "{shown:?} shows as {srgb:?}");
    }
    assert!([r, g, b].iter().zip(srgb).any(|(w, v)| (w - v).abs() > 1.0 / 255.0), "Display P3 numbers differ from sRGB's");
    // sRGB keeps the numbers; values out of range or not numbers are clamped.
    let srgb_cms = Cms::new(&ColorSettings::default()).unwrap();
    assert_eq!(sampled(&srgb_cms, srgb), Color::rgb(srgb[0], srgb[1], srgb[2]));
    assert_eq!(sampled(&srgb_cms, [f32::NAN, 2.0, -1.0]), Color::rgb(0.0, 1.0, 0.0));
}
