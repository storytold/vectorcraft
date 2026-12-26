use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_color::Color;
use vectorcraft_doc::{ImageBlob, ImageObject, Node, NodeId, NodeKind, cmyk::Inks};
use vectorcraft_engine::Session;
use vectorcraft_trace as tr;

mod cmyk_tests {
    use super::*;

    include!("../../../../engine/src/tests/support/cmd/buildcmds/trace/cmyk_tests.rs");

    /// A coordinate that is not a number has no sample, though the pixel readers would take it as 0.
    #[test]
    fn ignore_samples_need_finite_coordinates() {
        let mut s = session(true);
        let id = place(&mut s, three_inks(), 40, 20);
        assert!(s.trace_ignore_sample(id, Point::new(0.0, 0.0)).is_some());
        for pixel in [Point::new(f64::NAN, 0.0), Point::new(0.0, f64::NAN), Point::new(f64::INFINITY, 0.0)] {
            assert_eq!(s.trace_ignore_sample(id, pixel), None, "{pixel:?}");
        }
    }

    #[test]
    fn a_trace_in_a_cmyk_document_fills_with_cmyk_colors() {
        let mut s = session(true);
        // A brick red inside the CMYK gamut, so its inks can show as it.
        let art = tr::Raster::from_fn(40, 40, |x, _| if x < 20 { [180, 90, 70, 255] } else { [255; 4] });
        place(&mut s, ImageBlob::new("image/png", art.encode_png()), 40, 40);
        let fills = traced_fills(&mut s, json!({"mode": "color", "palette": "limited", "colors": 2}));
        assert_eq!(fills.len(), 2, "{fills:?}");
        assert!(fills.iter().all(|c| matches!(c, Color::Cmyk { .. })), "{fills:?}");
        // The red's inks show as the red that was traced.
        let cms = crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc);
        let red = [180.0 / 255.0, 90.0 / 255.0, 70.0 / 255.0];
        assert!(fills.iter().any(|c| apart(cms.display_rgb(c), red) < 0.05), "{fills:?}");
    }

    #[test]
    fn an_rgb_image_in_a_cmyk_document_with_wide_gamut_rgb_fills_with_the_colors_it_shows_as() {
        use vectorcraft_color::cms;
        if !crate::tests::in_own_process(
            "cmd::buildcmds::trace::cmyk_tests::an_rgb_image_in_a_cmyk_document_with_wide_gamut_rgb_fills_with_the_colors_it_shows_as",
        ) {
            return;
        }
        let mut s = session(true);
        s.execute("edit.assignProfile", &json!({"rgb": cms::WIDE_GAMUT_RGB})).unwrap();
        let art = tr::Raster::from_fn(40, 40, |x, _| if x < 20 { [80, 140, 80, 255] } else { [255; 4] });
        place(&mut s, ImageBlob::new("image/png", art.encode_png()), 40, 40);
        let cms = crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc);
        let green = [80.0 / 255.0, 140.0 / 255.0, 80.0 / 255.0];
        // The document's RGB interpretation visibly differs from the source's display sRGB.
        assert!(apart(cms.display_rgb(&Color::rgb8(80, 140, 80)), green) > 0.1);
        let fills = traced_fills(&mut s, json!({"mode": "color", "palette": "limited", "colors": 2}));
        assert!(!fills.is_empty());
        assert!(fills.iter().all(|c| matches!(c, Color::Cmyk { .. })), "{fills:?}");
        assert!(fills.iter().any(|c| apart(cms.display_rgb(c), green) < 0.05), "{fills:?} {green:?}");
    }

    #[test]
    fn a_cmyk_image_in_a_wide_gamut_rgb_document_fills_with_the_colors_it_shows_as() {
        use vectorcraft_color::cms;
        if !crate::tests::in_own_process(
            "cmd::buildcmds::trace::cmyk_tests::a_cmyk_image_in_a_wide_gamut_rgb_document_fills_with_the_colors_it_shows_as",
        ) {
            return;
        }
        let mut s = session(false);
        s.execute("edit.assignProfile", &json!({"rgb": cms::WIDE_GAMUT_RGB})).unwrap();
        let data = (0..800).flat_map(|i| if i % 40 < 20 { [0, 255, 255, 0] } else { [0, 0, 0, 0] }).collect();
        place(&mut s, ImageBlob::cmyk_tiff(&Inks::new(40, 20, data).unwrap()).unwrap(), 40, 20);
        let cms = crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc);
        let red = cms.display_rgb(&Color::cmyk(0.0, 1.0, 1.0, 0.0));
        let fills = traced_fills(&mut s, json!({"mode": "color", "palette": "limited", "colors": 2}));
        assert!(fills.iter().all(|c| matches!(c, Color::Rgb { .. })), "{fills:?}");
        // The document's RGB is not display sRGB: the fill is converted into it, so it shows as
        // the red the inks show as.
        assert!(fills.iter().any(|c| apart(cms.display_rgb(c), red) < 0.02), "{fills:?} {red:?}");
    }

    #[test]
    fn a_cmyk_image_in_a_cmyk_document_fills_with_its_own_inks() {
        let mut s = session(true);
        place(&mut s, three_inks(), 40, 20);
        let fills = traced_fills(&mut s, json!({"mode": "color", "palette": "limited", "colors": 3}));
        let (black, cyan, paper) = (Color::cmyk(0.0, 0.0, 0.0, 1.0), Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 0.0, 0.0));
        assert!(fills.len() >= 2, "{fills:?}");
        assert!(fills.contains(&black) && fills.contains(&cyan), "{fills:?}");
        assert!(fills.iter().all(|c| [black, cyan, paper].contains(c)), "{fills:?}");
    }

    #[test]
    fn a_cmyk_image_traces_as_its_inks_show() {
        let mut s = session(false);
        place(&mut s, three_inks(), 40, 20);
        let fills = traced_fills(&mut s, json!({"mode": "color", "palette": "limited", "colors": 3}));
        assert!(!fills.is_empty());
        let cms = crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc);
        let cyan = cms.display_rgb(&Color::cmyk(1.0, 0.0, 0.0, 0.0));
        // The file's samples read as RGB without a profile make cyan ink 0, 255, 255.
        assert!(apart(cyan, [0.0, 1.0, 1.0]) > 0.1, "{cyan:?}");
        let shown: Vec<[f32; 3]> = fills.iter().map(|c| cms.display_rgb(c)).collect();
        assert!(shown.iter().any(|&c| apart(c, cyan) < 0.02), "{shown:?} {cyan:?}");
        assert!(fills.iter().all(|c| matches!(c, Color::Rgb { .. })), "{fills:?}");
    }

    #[test]
    fn a_cmyk_image_shown_through_its_embedded_profile_traces_as_it_shows() {
        use vectorcraft_color::cms;
        let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
        let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
        for cmyk in [false, true] {
            let mut s = session(cmyk);
            let data = (0..800).flat_map(|i| if i % 40 < 20 { [255, 0, 0, 0] } else { [0, 0, 0, 0] }).collect();
            let id = place(&mut s, ImageBlob::cmyk_tiff_with_icc(&Inks::new(40, 20, data).unwrap(), Some(&icc)).unwrap(), 40, 20);
            s.edit("embedded", |d, _| {
                d.node_mut(id).unwrap().extras_mut().embedded_profile = true;
                Ok(())
            })
            .unwrap();
            let doc_cms = crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc);
            let own = doc_cms.with_cmyk_icc(&icc).unwrap().display_rgb(&cyan);
            // The two profiles show cyan ink differently, so the test tells them apart.
            assert!(apart(own, doc_cms.display_rgb(&cyan)) > 0.03, "{own:?}");
            let fills = traced_fills(&mut s, json!({"mode": "color", "palette": "limited", "colors": 2}));
            if cmyk {
                // The document shows the image's inks through its own profile, so they are kept.
                assert!(fills.contains(&cyan), "{fills:?}");
            } else {
                assert!(fills.iter().all(|c| matches!(c, Color::Rgb { .. })), "{fills:?}");
                assert!(fills.iter().any(|c| apart(doc_cms.display_rgb(c), own) < 0.02), "{fills:?} {own:?}");
            }
        }
    }
}
