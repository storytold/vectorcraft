//! JPEG 2000 Open, Place, pixel and resolution regressions using original synthetic fixtures.

use super::jp2read::is_jpeg2000;
use super::*;
use serde_json::json;

include!("../../tests/support/cmd/fileio/tests_jp2read.rs");
include!("../../tests/support/cmd/fileio/tests_jp2read_import.rs");

#[test]
fn checker_opens_and_places_with_exact_pixels() {
    for (name, bytes) in [("checker.jp2", JP2), ("checker-raw.j2k", RAW)] {
        assert_eq!(pixels(bytes), COLORS, "{name}");
        let mut s = Session::new();
        let encoded = vectorcraft_format::base64_encode(bytes);
        let opened = s.execute("document.open", &json!({"name": name, "dataBase64": encoded})).unwrap();
        assert_eq!(opened["format"], "jpeg2000");
        assert_eq!(s.doc().unwrap().doc.artboards[0].rect.size(), craft_geom::Size::new(2.0, 2.0));
        let blob = s.doc().unwrap().doc.images.values().next().unwrap();
        assert_eq!(
            craft_image_codecs::decode(&blob.bytes)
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
                .pixels()
                .map(|p| p.0)
                .collect::<Vec<_>>(),
            COLORS
        );
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let placed = s.execute("file.place", &json!({"name": name, "dataBase64": encoded})).unwrap();
        assert_eq!(placed["format"], "jpeg2000");
        let blob = s.doc().unwrap().doc.images.values().next().unwrap();
        assert_eq!(
            craft_image_codecs::decode(&blob.bytes)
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
                .pixels()
                .map(|p| p.0)
                .collect::<Vec<_>>(),
            COLORS
        );
        assert!(load::texture_image(bytes).is_ok());
    }
}

#[test]
fn signatures_and_every_extension() {
    assert!(is_jpeg2000(JP2) && is_jpeg2000(RAW));
    for ext in ["jpf", "jpx", "jp2", "j2k", "j2c", "jpc"] {
        assert_eq!(load::detect(&format!("a.{ext}"), b"invalid").map(|f| f.id), Some("jpeg2000"));
        assert!(OPEN_EXTS.contains(&ext) && PLACE_EXTS.contains(&ext) && UNASSOCIATED_EXTS.contains(&ext));
    }
    assert_eq!(load::detect("unknown.bin", JP2).map(|f| f.id), Some("jpeg2000"));
    assert_eq!(load::detect("unknown.bin", RAW).map(|f| f.id), Some("jpeg2000"));
}

/// A CMYK file without a profile opens in the working CMYK space in force, not the one it was read
/// under. An RGB file is not decoded again.
#[test]
fn inks_without_a_profile_follow_the_cmyk_space_the_file_opens_in() {
    use vectorcraft_color::cms;
    // The checker's three components become C, M and Y through a palette whose fourth column is no K.
    let mut palette = vec![1, 0, 4, 7, 7, 7, 7];
    palette.extend((0..=255u8).flat_map(|i| [i, i, i, 0]));
    let mapping = [[0, 0, 1, 0], [0, 1, 1, 1], [0, 2, 1, 2], [0, 0, 1, 3]].concat();
    // Enumerated color space 12, CMYK.
    let inks = with_color_box(&[1, 0, 0, 0, 0, 0, 12], &[boxed(b"pclr", &palette), boxed(b"cmap", &mapping)]);
    let under = |cmyk: &str| std::sync::Arc::new(cms::Cms::new(&cms::ColorSettings { cmyk: cmyk.into(), ..Default::default() }).unwrap());
    let rgba = |read: &load::ReadFile| {
        let blob = read.document().images.values().next().unwrap();
        craft_image_codecs::decode(&blob.bytes).unwrap().to_rgba8().as_chunks::<4>().0.to_vec()
    };
    // Uncalibrated, each ink takes all of the light of its complement.
    let device = [[0, 255, 255, 255], [255, 0, 255, 255], [255, 255, 0, 255], [0, 0, 0, 255]];
    for (name, file, decodes, want) in [("inks.jp2", &inks[..], 2, device), ("checker.jp2", JP2, 1, COLORS)] {
        load::DECODES.set(0);
        let mut read = cms::with_active(under(cms::GENERIC_CMYK), || read_for_open(name, file, None, &json!({}), false, false)).unwrap();
        assert_eq!(rgba(&read) == want, decodes == 1, "{name}: inks have other colors in the first space");
        cms::with_active(under(cms::DEVICE_CMYK), || read.finish_read()).unwrap();
        assert_eq!(rgba(&read), want, "{name}");
        assert_eq!(load::DECODES.get(), decodes, "{name}");
    }
}

/// A linked file whose pixels are stored with its profile is up to date when its document is
/// opened again and checked.
#[test]
fn a_linked_file_with_a_profile_is_up_to_date() {
    use crate::tests::links::{Folder, open, place, save, session, write};
    let dir = Folder::new("jp2-profile");
    let file = dir.file("photo.jp2");
    write(&file, &with_profile(&exchanged_srgb()));
    let mut s = session();
    place(&mut s, &file);
    let doc = dir.file("poster.vectorcraft");
    save(&mut s, &doc);
    let opened = open(&mut s, &doc);
    assert_eq!((&opened["missingLinks"], &opened["modifiedLinks"]), (&json!([]), &json!([])), "{opened}");
    let checked = s.execute("links.check", &json!({})).unwrap();
    assert_eq!(checked["links"][0]["status"], "ok", "{checked}");
    let d = &s.doc().unwrap().doc;
    let blob = d.images.values().next().unwrap();
    assert_eq!(craft_image_codecs::decode(&blob.bytes).unwrap().icc, Some(exchanged_srgb()));
}
