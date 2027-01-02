use serde_json::json;
use vectorcraft_color::{Color, recolor::ColorKey};
use vectorcraft_doc::NodeKind;
use vectorcraft_engine::Session;

mod tests {
    use std::sync::Arc;
    use vectorcraft_doc::ImageBlob;

    use super::*;

    include!("../../../engine/src/tests/support/cmd/recolor/tests.rs");

    #[test]
    fn image_theme_preserves_display_rgb_in_working_space() {
        use vectorcraft_color::cms;
        if !crate::tests::in_own_process("cmd::recolor::tests::image_theme_preserves_display_rgb_in_working_space") {
            return;
        }
        let opaque = blob([200, 60, 40, 255], 16);
        let transparent = blob([0, 255, 0, 127], 16);
        assert!(opaque.grid_samples_with_profile(1, 1).unwrap().1.is_none(), "the fixture has no profile");
        // Marked as sRGB, so that a document with another profile shows the same colors.
        let data = |image: &ImageBlob| vectorcraft_format::base64_encode(&vectorcraft_render::encode::png::with_srgb(image.bytes.to_vec()));
        let want = [200u8, 60, 40].map(|v| f32::from(v) / 255.0);
        for profile in [cms::SRGB, cms::PROPHOTO_RGB] {
            let settings = cms::ColorSettings { rgb: profile.into(), ..Default::default() };
            cms::with_active(Arc::new(cms::Cms::new(&settings).unwrap()), || {
                let mut s = Session::new();
                s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
                s.execute("edit.assignProfile", &json!({"rgb": profile})).unwrap();
                for (name, image) in [("opaque.png", &opaque), ("transparent.png", &transparent)] {
                    s.execute("file.place", &json!({"name": name, "dataBase64": data(image), "link": false})).unwrap();
                }
                assert_eq!(cms::active_settings().rgb, profile);
                if profile == cms::PROPHOTO_RGB {
                    let misread = Color::rgb8(200, 60, 40).to_rgb();
                    assert!(misread.iter().zip(want).any(|(a, b)| (a - b).abs() > 5.0 / 255.0), "{misread:?}");
                }
                let result = s.execute("recolor.pickTheme", &json!({"picks": [{"rect": [-1000, -1000, 1000, 1000]}], "colors": 5})).unwrap();
                assert_eq!(result["objects"], json!(1), "the translucent image contributes no samples");
                let palette = result["colors"].as_array().unwrap();
                assert_eq!(palette.len(), 1);
                let color = ColorKey::parse(palette[0].as_str().unwrap()).unwrap().color();
                assert!(matches!(color, Color::Rgb { .. }));
                let shown = color.to_rgb();
                assert!(shown.iter().zip(want).all(|(a, b)| (a - b).abs() <= 2.0 / 255.0), "{profile}: {shown:?} vs {want:?}");
            });
        }
    }

    #[test]
    fn image_theme_preserves_tagged_working_rgb() {
        if !crate::tests::in_own_process("cmd::recolor::tests::image_theme_preserves_tagged_working_rgb") {
            return;
        }
        image_theme_tagged_rgb(vectorcraft_color::cms::PROPHOTO_RGB);
    }

    #[test]
    fn image_theme_uses_displayed_colors_of_other_rgb_profiles() {
        if !crate::tests::in_own_process("cmd::recolor::tests::image_theme_uses_displayed_colors_of_other_rgb_profiles") {
            return;
        }
        image_theme_tagged_rgb(vectorcraft_color::cms::SRGB);
        image_theme_tagged_rgb(vectorcraft_color::cms::DISPLAY_P3);
    }

    fn image_theme_tagged_rgb(working: &str) {
        use crate::tests::{TAGGED_INK, assert_tagged_ink, prophoto_png, tagged_working_display};
        use vectorcraft_color::cms;

        let [r, g, b] = TAGGED_INK;
        let settings = cms::ColorSettings { rgb: working.into(), ..Default::default() };
        cms::with_active(Arc::new(cms::Cms::new(&settings).unwrap()), || {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
            s.execute("edit.assignProfile", &json!({"rgb": working})).unwrap();
            let png = prophoto_png(16, 16, |x, _| if x < 8 { [r, g, b, 255] } else { [0, 255, 0, 127] });
            s.execute("file.place", &json!({"name": "tagged.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false})).unwrap();
            let st = s.doc().unwrap();
            let NodeKind::Image(image) = &st.doc.node(st.selection.objects[0]).unwrap().kind else { panic!("expected a placed image") };
            let expected = tagged_working_display(&st.doc.images[&image.key]);
            let undo = st.history.undo.len();
            let result = s.execute("recolor.pickTheme", &json!({"picks": [{"rect": [-1000, -1000, 1000, 1000]}], "colors": 5})).unwrap();
            assert_eq!(s.doc().unwrap().history.undo.len(), undo);
            assert_eq!(result["objects"], json!(1));
            let palette = result["colors"].as_array().unwrap();
            assert_eq!(palette.len(), 1);
            let color = ColorKey::parse(palette[0].as_str().unwrap()).unwrap().color();
            assert_tagged_ink(color, expected);
        });
    }
}
