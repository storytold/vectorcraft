use serde_json::json;

/// A default color keeps its RGB numbers under a working space other than sRGB, as hex and as an RGB object. An ink
/// color starts at the RGB numbers that show it.
#[test]
fn a_color_row_starts_at_the_numbers_of_its_default() {
    use super::color_numbers;
    use vectorcraft_color::{Color, cms};

    let settings = cms::ColorSettings { rgb: cms::DISPLAY_P3.into(), ..Default::default() };
    cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
        let hex = |default: &serde_json::Value| {
            let [r, g, b] = color_numbers(default).unwrap();
            craft::theme::Srgba::rgb(r, g, b).to_hex()
        };
        assert_ne!(Color::from_hex("#4da6ff").unwrap().to_hex(), "#4da6ff", "the working space changes how the numbers show");
        assert_eq!(hex(&json!("#4da6ff")), "#4da6ff");
        assert_eq!(hex(&serde_json::to_value(Color::rgb8(77, 166, 255)).unwrap()), "#4da6ff");
        let ink = Color::gray(0.25);
        assert_eq!(Color::from_hex(&hex(&serde_json::to_value(ink).unwrap())).unwrap().to_hex(), ink.to_hex());
        for text in ["#zz", "#4da6ff80"] {
            assert_eq!(color_numbers(&json!(text)), None, "{text}");
        }
    });
}
