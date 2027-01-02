//! Export As Text, WebP options and Save for Office Documents.

use serde_json::{Value, json};

use super::*;

include!("../../../../engine/src/tests/support/cmd/fileio/tests_text.rs");

#[test]
fn lossy_webp_keeps_translucent_pixels() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 30, "height": 20})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    let file = |s: &mut Session, lossless: bool| b64(&s.execute("document.export", &json!({"format": "webp", "lossless": lossless})).unwrap());
    let (lossless, lossy) = (file(&mut s, true), file(&mut s, false));
    assert_eq!(webp_chunks(&lossy), [*b"VP8X", *b"ICCP", *b"ALPH", *b"VP8 "]);
    let ((w, h, exact), (lw, lh, near)) = (rgba(&lossless), rgba(&lossy));
    assert_eq!((lw, lh), (w, h));
    let at = |px: &[u8], x: u32, y: u32| -> [u8; 4] {
        let i = 4 * (y * w + x) as usize;
        [px[i], px[i + 1], px[i + 2], px[i + 3]]
    };
    // The alpha is written exactly: half covered under the rectangle, clear past it.
    let alphas = |px: &[u8]| px.chunks(4).map(|p| p[3]).collect::<Vec<u8>>();
    assert_eq!(alphas(&near), alphas(&exact));
    assert!((120..=135).contains(&at(&near, 5, 5)[3]), "{:?}", at(&near, 5, 5));
    assert_eq!(at(&near, 28, 10)[3], 0);
}

#[test]
fn webp_quality_out_of_its_range_is_refused() {
    let mut s = varied_art();
    for q in [json!(101), json!(255), json!(256), json!(-1), json!(60.5), json!("high"), json!(true)] {
        let p = json!({"format": "webp", "lossless": false, "quality": q});
        let e = s.execute("document.export", &p).unwrap_err().to_string();
        assert!(e.contains("quality"), "{q}: {e}");
        // In Export for Screens too, in a row or in the format's settings.
        let row = json!({"formats": [{"format": "webp", "lossless": false, "quality": q}]});
        assert!(s.execute("document.exportForScreens", &row).is_err(), "{q}");
        let settings = json!({"formats": [{"format": "webp"}], "settings": {"webp": {"lossless": false, "quality": q}}});
        assert!(s.execute("document.exportForScreens", &settings).is_err(), "{q}");
    }
    // A lossless file refuses it as well: the value is not a WebP quality.
    assert!(s.execute("document.export", &json!({"format": "webp", "quality": 101})).is_err());
    let r = s.execute("document.exportForScreens", &json!({"formats": [{"format": "webp", "lossless": false, "quality": 100}]})).unwrap();
    let file = b64(&r["files"][0]);
    assert_eq!(webp_chunks(&file), [*b"VP8X", *b"ICCP", *b"VP8 "]);
}

#[test]
fn save_for_office_writes_a_png_at_the_resolution() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 612, "height": 792, "artboards": 2})).unwrap();
    let r = s.execute("document.exportForOffice", &json!({"ppi": 150})).unwrap();
    assert_eq!((r["width"].as_u64(), r["height"].as_u64()), (Some(1275), Some(1650)), "Letter at 150 ppi");
    let img = craft_image_codecs::decode(&b64(&r))
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
        .to_rgba8();
    assert_eq!(img.dimensions(), (1275, 1650));
    assert_eq!(img.get_pixel(0, 0).0, [255, 255, 255, 255], "on white");
    let r = s.execute("document.exportForOffice", &json!({"ppi": 72, "transparent": true, "artboard": 1})).unwrap();
    assert_eq!((r["width"].as_u64(), r["height"].as_u64()), (Some(612), Some(792)));
    assert_eq!(
        craft_image_codecs::decode(&b64(&r))
            .map(|__cimg| {
                let (__w, __h) = __cimg.dimensions();
                match (__cimg.layout(), __cimg.sample_type()) {
                    (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                        image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                    }
                    (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                        image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                    }
                    (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                        image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                    }
                    _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
                }
            })
            .unwrap()
            .to_rgba8()
            .get_pixel(0, 0)[3],
        0,
        "transparent"
    );
    assert!(s.execute("document.exportForOffice", &json!({"artboard": 2})).is_err());
    assert!(s.execute("document.exportForOffice", &json!({"ppi": -3})).is_err());
    let spec = crate::cmd::find_command("document.exportForOffice").unwrap();
    assert_eq!((spec.label, spec.menu), ("Save for Office Documents…", &["File"][..]));
}

#[test]
fn save_for_office_says_when_an_image_or_a_font_is_missing() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    assert_eq!(s.execute("document.exportForOffice", &json!({"ppi": 72})).unwrap()["warnings"], json!([]));
    // The renderer can't decode the placed image, and the type's family isn't installed.
    crate::tests_menucmds::place_undecodable_png(&mut s);
    s.execute("text.create", &json!({"x": 5, "y": 20, "text": "Ab", "font": "Nonexistent Sans Probe"})).unwrap();
    let r = s.execute("document.exportForOffice", &json!({"ppi": 72})).unwrap();
    let warnings: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings.contains(&"an image couldn't be decoded and is missing from the picture"), "{warnings:?}");
    assert!(warnings.iter().any(|w| w.contains("fallback font") && w.contains("Nonexistent Sans Probe")), "{warnings:?}");
    assert_eq!((r["width"].as_u64(), r["height"].as_u64()), (Some(200), Some(100)), "the PNG is still written");
}
