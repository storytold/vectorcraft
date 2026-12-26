//! JPEG 2000 Open, Place, pixel and resolution regressions using original synthetic fixtures.

use serde_json::json;

use super::jp2read::is_jpeg2000;
use super::*;

const JP2: &[u8] = include_bytes!("../../../tests/fixtures/jpeg2000/checker.jp2");
const RAW: &[u8] = include_bytes!("../../../tests/fixtures/jpeg2000/checker-raw.j2k");
const PPI300: &[u8] = include_bytes!("../../../tests/fixtures/jpeg2000/checker-300ppi.jp2");
const COLORS: [[u8; 4]; 4] = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255; 4]];

fn pixels(bytes: &[u8]) -> Vec<[u8; 4]> {
    let raster = load::raster_image(bytes).unwrap();
    craft_image_codecs::decode(&raster.blob.bytes)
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
        .collect()
}

fn boxed(ty: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = ((data.len() + 8) as u32).to_be_bytes().to_vec();
    out.extend(ty);
    out.extend(data);
    out
}

fn with_resolution(children: &[Vec<u8>]) -> Vec<u8> {
    let mut file = JP2.to_vec();
    let at = file.windows(4).position(|w| w == b"jp2h").unwrap() - 4;
    let old_len = u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
    let mut header = file[at + 8..at + old_len].to_vec();
    if !children.is_empty() {
        header.extend(boxed(b"res ", &children.concat()));
    }
    file.splice(at..at + old_len, boxed(b"jp2h", &header));
    file
}

fn res(ty: &[u8; 4], vr: u16, hr: u16) -> Vec<u8> {
    let mut data = Vec::new();
    for n in [vr, hr] {
        data.extend(n.to_be_bytes());
        data.extend(254u16.to_be_bytes());
    }
    data.extend([2, 2]);
    boxed(ty, &data)
}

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

#[test]
fn resolution_boxes_prefer_display_then_last_valid_axis_and_72_fallback() {
    let check = |children: &[Vec<u8>], want: (f64, f64)| {
        let file = with_resolution(children);
        let got = ppi::resolution(&file).unwrap();
        assert!((got.0 - want.0).abs() < 0.01 && (got.1 - want.1).abs() < 0.01, "{got:?} != {want:?}");
        let mut s = Session::new();
        s.execute("document.open", &json!({"name": "a.jp2", "dataBase64": vectorcraft_format::base64_encode(&file)})).unwrap();
        let size = s.doc().unwrap().doc.artboards[0].rect.size();
        assert!((size.width - 144.0 / want.0).abs() < 0.01 && (size.height - 144.0 / want.1).abs() < 0.01);
    };
    check(&[], (72.0, 72.0));
    check(&[res(b"resc", 30000, 30000)], (300.0, 300.0));
    check(&[res(b"resd", 15000, 15000)], (150.0, 150.0));
    check(&[res(b"resc", 30000, 30000), res(b"resd", 15000, 15000)], (150.0, 150.0));
    check(&[res(b"resd", 15000, 15000), res(b"resc", 30000, 30000)], (150.0, 150.0));
    check(&[res(b"resd", 30000, 15000), res(b"resc", 7500, 7500)], (150.0, 300.0));
    check(&[res(b"resd", 0, 15000), res(b"resc", 30000, 30000)], (150.0, 300.0));
    check(&[res(b"resc", 30000, 30000), res(b"resd", 0, 15000)], (150.0, 300.0));
    check(&[res(b"resc", 30000, 15000)], (150.0, 300.0));
    assert_eq!(ppi::resolution(RAW), Some((72.0, 72.0)));
    assert!((ppi::resolution(PPI300).unwrap().0 - 300.0).abs() < 0.01);
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "a.jp2", "dataBase64": vectorcraft_format::base64_encode(PPI300)})).unwrap();
    let size = s.doc().unwrap().doc.artboards[0].rect.size();
    assert!((size.width - 0.48).abs() < 0.001 && (size.height - 0.48).abs() < 0.001);
    let blob = s.doc().unwrap().doc.images.values().next().unwrap();
    let stored = ppi::resolution(&blob.bytes).unwrap();
    assert!((stored.0 - 300.0).abs() < 0.01 && (stored.1 - 300.0).abs() < 0.01);
}

#[test]
fn malformed_resolution_and_image_data_are_bounded() {
    let good = res(b"resc", 30000, 15000);
    let mut zero = res(b"resd", 15000, 15000);
    zero[10..12].copy_from_slice(&0u16.to_be_bytes());
    let got = ppi::resolution(&with_resolution(&[good.clone(), zero])).unwrap();
    assert!((got.0 - 150.0).abs() < 0.01 && (got.1 - 300.0).abs() < 0.01);
    let short = boxed(b"resd", &[0; 9]);
    assert!(ppi::resolution(&with_resolution(&[good.clone(), short])).unwrap().0 > 149.0);
    assert_eq!(ppi::resolution(&with_resolution(&[boxed(b"resc", &[0; 9])])), Some((72.0, 72.0)));
    let mut over = good.clone();
    over[..4].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(ppi::resolution(&with_resolution(&[over])), Some((72.0, 72.0)));
    let mut outer_over = JP2.to_vec();
    let jp2h = outer_over.windows(4).position(|w| w == b"jp2h").unwrap() - 4;
    outer_over[jp2h..jp2h + 4].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(ppi::resolution(&outer_over), Some((72.0, 72.0)));
    let mut extended = Vec::from(1u32.to_be_bytes());
    extended.extend(b"resd");
    extended.extend(26u64.to_be_bytes());
    extended.extend(&res(b"resd", 15000, 30000)[8..]);
    assert!(ppi::resolution(&with_resolution(&[extended])).unwrap().0 > 299.0);
    let mut to_end = res(b"resd", 15000, 30000);
    to_end[..4].copy_from_slice(&0u32.to_be_bytes());
    assert!(ppi::resolution(&with_resolution(&[to_end])).unwrap().0 > 299.0);
    for bytes in [&JP2[..12], &RAW[..4], &JP2[..JP2.len() - 5]] {
        assert!(load::raster_image(bytes).is_err());
    }
    assert!(super::jp2read::decode(JP2, 8).is_err());
    // RGBA (16 bytes) and the float component planes (48 bytes) each fit;
    // their concurrent allocation with samples and scratch does not.
    assert!(super::jp2read::decode(JP2, 80).unwrap_err().contains("too large to draw"));
    let mut huge = RAW.to_vec();
    huge[8..12].copy_from_slice(&100_000u32.to_be_bytes());
    huge[12..16].copy_from_slice(&100_000u32.to_be_bytes());
    assert!(load::raster_image(&huge).is_err());
    let mut jpx = JP2.to_vec();
    jpx.extend(boxed(b"jp2c", RAW));
    assert!(load::raster_image(&jpx).err().unwrap().to_string().contains("unsupported color space or JPX content"));
    let mut layered = JP2.to_vec();
    layered.extend(boxed(b"jpch", &[]));
    assert!(load::raster_image(&layered).err().unwrap().to_string().contains("unsupported color space or JPX content"));
    let mut wrapped = JP2.to_vec();
    wrapped.extend(boxed(b"asoc", &boxed(b"jp2c", RAW)));
    assert!(load::raster_image(&wrapped).err().unwrap().to_string().contains("unsupported color space or JPX content"));
}

#[test]
fn compatible_jpx_brand_alone_keeps_checker_pixels() {
    let mut branded = JP2.to_vec();
    branded[12..16].copy_from_slice(&24u32.to_be_bytes());
    branded.splice(32..32, b"jpx ".iter().copied());
    assert_eq!(pixels(&branded), COLORS);
}

#[test]
fn codestream_component_count_bounds_decode_planes() {
    assert_eq!(super::jp2read::decode(RAW, 1000).unwrap().0.pixels().map(|p| p.0).collect::<Vec<_>>(), COLORS);
    let mut many = RAW.to_vec();
    let component = many[42..45].to_vec();
    many.splice(42..42, component.repeat(17));
    many[4..6].copy_from_slice(&98u16.to_be_bytes()); // 38 + 3 * 20
    many[40..42].copy_from_slice(&20u16.to_be_bytes());
    assert!(super::jp2read::decode(&many, 1000).unwrap_err().contains("too large to draw"));
    many[0..4].copy_from_slice(&[0, 0, 0, 0]);
    assert!(super::jp2read::decode(&many, 1000).unwrap_err().contains("can't be read"));
}

fn with_header_boxes(extra: &[Vec<u8>]) -> Vec<u8> {
    let header = super::jp2read::boxes(JP2).find_map(|(ty, data)| (ty == b"jp2h").then_some(data)).unwrap();
    let mut children = header.to_vec();
    children.extend(extra.concat());
    super::jp2read::boxes(JP2)
        .map(|(ty, data)| if ty == b"jp2h" { boxed(b"jp2h", &children) } else { boxed(ty.try_into().unwrap(), data) })
        .collect::<Vec<_>>()
        .concat()
}

#[test]
fn channel_definitions_must_cover_every_channel() {
    // (channel, type, association): color channels 1 to 3, an opacity channel (type 1).
    let cdef = |defs: &[[u16; 3]]| {
        let mut data = (defs.len() as u16).to_be_bytes().to_vec();
        data.extend(defs.iter().flatten().flat_map(|v| v.to_be_bytes()));
        boxed(b"cdef", &data)
    };
    assert_eq!(pixels(&with_header_boxes(&[cdef(&[[0, 0, 1], [1, 0, 2], [2, 0, 3]])])), COLORS);
    // Channel 0 as green and channel 1 as red swap the two.
    let swapped = [[0, 255, 0, 255], [255, 0, 0, 255], [0, 0, 255, 255], [255; 4]];
    assert_eq!(pixels(&with_header_boxes(&[cdef(&[[0, 0, 2], [1, 0, 1], [2, 0, 3]])])), swapped);
    for defs in [
        vec![[0, 0, 1]],
        vec![[0, 0, 1], [1, 0, 2], [2, 1, 0]],
        vec![[0, 0, 1], [1, 0, 2], [2, 0, 3], [3, 1, 0]],
        // Opacity first, a premultiplied opacity, a repeated color, an unassociated color.
        vec![[0, 1, 0], [1, 0, 1], [2, 0, 2]],
        vec![[0, 0, 1], [1, 0, 2], [2, 2, 0]],
        vec![[0, 0, 1], [1, 0, 1], [2, 0, 3]],
        vec![[0, 0, 1], [1, 0, 2], [2, 0, 0]],
    ] {
        assert!(load::raster_image(&with_header_boxes(&[cdef(&defs)])).err().unwrap().to_string().contains("can't be read"), "{defs:?}");
    }
    // A second definition box, and a second header, are refused.
    let full = cdef(&[[0, 0, 1], [1, 0, 2], [2, 0, 3]]);
    assert!(load::raster_image(&with_header_boxes(&[full.clone(), cdef(&[[0, 0, 1]])])).err().unwrap().to_string().contains("can't be read"));
    let mut two_headers = JP2.to_vec();
    let header = super::jp2read::boxes(JP2).find_map(|(ty, data)| (ty == b"jp2h").then_some(data)).unwrap();
    two_headers.extend(boxed(b"jp2h", header));
    assert!(load::raster_image(&two_headers).err().unwrap().to_string().contains("can't be read"));
}

#[test]
fn palette_needs_one_mapping_per_column() {
    // 256 entries of three 8-bit columns, entry i being (i, i, i).
    let mut palette = vec![1, 0, 3, 7, 7, 7];
    palette.extend((0..=255u8).flat_map(|i| [i; 3]));
    let pclr = boxed(b"pclr", &palette);
    let mut deep = vec![1, 0, 3, 7, 7, 31];
    deep.extend((0..=255u8).flat_map(|i| [i, i, 0, 0, 0, i]));
    let deep = boxed(b"pclr", &deep);
    let cmap = |entries: &[[u8; 4]]| boxed(b"cmap", &entries.concat());
    // Each component through its own column gives the same pixels.
    let mapped = with_header_boxes(&[pclr.clone(), cmap(&[[0, 0, 1, 0], [0, 1, 1, 1], [0, 2, 0, 0]])]);
    assert_eq!(pixels(&mapped), COLORS);
    // 256 rows of three 8-byte values and a 24-byte list each (12,288 bytes) pass a 12,000-byte allowance.
    assert!(super::jp2read::decode(&mapped, 12_000).unwrap_err().contains("too large to draw"));
    for extra in [
        vec![pclr.clone(), cmap(&[[0, 0, 1, 0], [0, 1, 1, 1], [0, 2, 1, 2], [0, 0, 1, 0]])],
        vec![pclr.clone(), cmap(&[[0, 0, 1, 0], [0, 1, 1, 1], [0, 9, 1, 2]])],
        vec![pclr.clone(), cmap(&[[0, 0, 1, 0], [0, 1, 1, 1], [0, 2, 1, 3]])],
        vec![pclr.clone(), cmap(&[[0, 0, 1, 0], [0, 1, 1, 1]])],
        // A 32-bit column.
        vec![deep.clone(), cmap(&[[0, 0, 1, 0], [0, 1, 1, 1], [0, 2, 1, 2]])],
    ] {
        assert!(load::raster_image(&with_header_boxes(&extra)).err().unwrap().to_string().contains("can't be read"));
    }
}

#[test]
fn tile_grid_is_bounded_before_decoding() {
    let tiled = |size: u32, tile: u32| {
        let mut file = RAW.to_vec();
        file[8..12].copy_from_slice(&size.to_be_bytes());
        file[12..16].copy_from_slice(&size.to_be_bytes());
        file[24..28].copy_from_slice(&tile.to_be_bytes());
        file[28..32].copy_from_slice(&tile.to_be_bytes());
        file
    };
    // 1,000 × 1,000 one-pixel tiles are more than a codestream can number.
    assert!(super::jp2read::decode(&tiled(1000, 1), MAX_RASTER_ALLOC).unwrap_err().contains("can't be read"));
    assert!(super::jp2read::decode(&tiled(2, 0), MAX_RASTER_ALLOC).unwrap_err().contains("can't be read"));
    // 255 × 255 one-pixel tiles of three components need more than this allowance before decoding.
    assert!(super::jp2read::decode(&tiled(255, 1), 1 << 20).unwrap_err().contains("too large to draw"));
}

#[test]
fn cielab_images_are_refused() {
    let header = super::jp2read::boxes(JP2).find_map(|(ty, data)| (ty == b"jp2h").then_some(data)).unwrap();
    // Enumerated color space 14, CIELab, with its default range and offset.
    let children = super::jp2read::boxes(header)
        .map(|(ty, data)| if ty == b"colr" { boxed(b"colr", &[1, 0, 0, 0, 0, 0, 14]) } else { boxed(ty.try_into().unwrap(), data) })
        .collect::<Vec<_>>();
    let file = super::jp2read::boxes(JP2)
        .map(|(ty, data)| if ty == b"jp2h" { boxed(b"jp2h", &children.concat()) } else { boxed(ty.try_into().unwrap(), data) })
        .collect::<Vec<_>>()
        .concat();
    assert!(load::raster_image(&file).err().unwrap().to_string().contains("unsupported color space"));
}

/// The checker with `icc` as its color space.
fn with_profile(icc: &[u8]) -> Vec<u8> {
    with_color_box(&[&[2, 0, 0][..], icc].concat(), &[])
}

/// The checker with `colr` as the data of its color specification box, and the boxes `extra` at the
/// end of its header.
fn with_color_box(colr: &[u8], extra: &[Vec<u8>]) -> Vec<u8> {
    let header = super::jp2read::boxes(JP2).find_map(|(ty, data)| (ty == b"jp2h").then_some(data)).unwrap();
    let mut children = super::jp2read::boxes(header)
        .map(|(ty, data)| if ty == b"colr" { boxed(b"colr", colr) } else { boxed(ty.try_into().unwrap(), data) })
        .collect::<Vec<_>>();
    children.extend_from_slice(extra);
    super::jp2read::boxes(JP2)
        .map(|(ty, data)| if ty == b"jp2h" { boxed(b"jp2h", &children.concat()) } else { boxed(ty.try_into().unwrap(), data) })
        .collect::<Vec<_>>()
        .concat()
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

/// The image `bytes` is stored as, with the profile it carries.
fn stored(bytes: &[u8]) -> craft_image_codecs::Image {
    craft_image_codecs::decode(&load::raster_image(bytes).unwrap().blob.bytes).unwrap()
}

/// The colors `img` shows, in sRGB.
fn shown(img: &craft_image_codecs::Image) -> Vec<[u8; 4]> {
    vectorcraft_doc::source_icc::shown_rgba8(img).as_chunks::<4>().0.to_vec()
}

/// sRGB with its red and green primaries exchanged.
fn exchanged_srgb() -> Vec<u8> {
    let mut icc = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::SRGB).unwrap().to_vec();
    let tags = u32::from_be_bytes(icc[128..132].try_into().unwrap()) as usize;
    for entry in icc[132..132 + tags * 12].as_chunks_mut::<12>().0 {
        match &entry[..4] {
            b"rXYZ" => entry[0] = b'g',
            b"gXYZ" => entry[0] = b'r',
            _ => {}
        }
    }
    icc
}

/// The file's numbers are stored unchanged with its profile, and show as the profile's colors.
#[test]
fn an_embedded_rgb_profile_is_stored_with_the_files_numbers() {
    let icc = exchanged_srgb();
    let img = stored(&with_profile(&icc));
    assert_eq!(img.icc.as_deref(), Some(&icc[..]));
    assert_eq!(img.to_rgba8(), COLORS.concat());
    assert_eq!(shown(&img), COLORS.map(|[r, g, b, a]| [g, r, b, a]));
    // Primaries outside sRGB keep their numbers, and white is white.
    let wide = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::WIDE_GAMUT_RGB).unwrap();
    let img = stored(&with_profile(&wide));
    assert_eq!(img.icc.as_deref(), Some(&wide[..]));
    assert_eq!(img.to_rgba8(), COLORS.concat());
    assert_eq!(shown(&img).last(), Some(&[255; 4]));
    // Without a profile there is none to store.
    let plain = stored(JP2);
    assert_eq!((plain.icc.as_deref(), plain.to_rgba8()), (None, COLORS.concat()));
}

/// A texture has no profile, so it holds the colors its image shows.
#[test]
fn a_texture_holds_the_colors_the_image_shows() {
    let tagged = load::texture_image(&with_profile(&exchanged_srgb())).unwrap();
    assert_ne!(tagged, load::texture_image(JP2).unwrap());
    // The checker with red and green exchanged by its channel definitions.
    let cdef = boxed(b"cdef", &[0, 3, 0, 0, 0, 0, 0, 2, 0, 1, 0, 0, 0, 1, 0, 2, 0, 0, 0, 3]);
    assert_eq!(tagged, load::texture_image(&with_header_boxes(&[cdef])).unwrap());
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

#[test]
fn embedded_srgb_profile_keeps_checker_pixels() {
    let file = with_profile(&vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::SRGB).unwrap());
    assert_eq!(pixels(&file), COLORS);
    // A profile past 4 MiB is refused before the decoder reads the file.
    let mut big = vec![2, 0, 0];
    big.resize(3 + 4 * 1024 * 1024 + 1, 0);
    assert!(super::jp2read::decode(&with_header_boxes(&[boxed(b"colr", &big)]), MAX_RASTER_ALLOC).unwrap_err().contains("unsupported color space"));
}
