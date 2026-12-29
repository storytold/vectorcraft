use super::*;

#[test]
fn intensity_rail_keeps_its_srgb_colors_in_wide_working_spaces() {
    use vectorcraft_color::cms;

    let in_space = |profile: &str| {
        let settings = cms::ColorSettings { rgb: profile.into(), ..Default::default() };
        cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
            (0..=4).map(|k| intensity_rail(k as f32 / 4.0)).collect::<Vec<_>>()
        })
    };
    let srgb = in_space(cms::SRGB);
    assert_eq!(egui::Color32::from(srgb[4]), egui::Color32::from_rgb(217, 43, 0));
    assert_eq!(in_space(cms::PROPHOTO_RGB), srgb);
    assert_eq!(in_space(cms::DISPLAY_P3), srgb);
}
