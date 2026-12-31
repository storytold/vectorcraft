use super::*;
use craft_image_codecs::{EncodeOptions, encode};

const SRGB: BitmapColorSpace = BitmapColorSpace::Srgb;
const LINEAR: BitmapColorSpace = BitmapColorSpace::Linear;

fn decode(bytes: &[u8], space: BitmapColorSpace) -> Result<Image> {
    super::decode(bytes, space, u64::MAX)
}

fn file(format: Format, w: u32, h: u32, layout: ChannelLayout, data: Vec<u8>) -> Vec<u8> {
    let image = craft_image_codecs::Image::from_u8(w, h, layout, data).unwrap();
    encode(&image, format, &EncodeOptions::default()).unwrap()
}

#[test]
fn color_channels_go_through_the_transfer_of_the_color_space() {
    let color = file(Format::Png, 2, 2, ChannelLayout::Rgb, [128, 64, 32].repeat(4));
    let stored = decode(&color, LINEAR).unwrap();
    let display = decode(&color, SRGB).unwrap();

    assert!(stored.integer_sampling() && !display.integer_sampling());
    assert!((stored.get(1, 1, false)[0] - 128.0 / 255.0).abs() < 1e-6);
    assert!((display.get(1, 1, false)[0] - srgb_to_linear(128.0 / 255.0)).abs() < 1e-4);

    let gray = decode(&file(Format::Png, 2, 2, ChannelLayout::Gray, vec![128; 4]), SRGB).unwrap();
    assert!(gray.integer_sampling() && gray.is_gray(), "gray data has no transfer");
    assert!((gray.data()[0] - 128.0 / 255.0).abs() < 1e-6);
}

#[test]
fn grayscale_png_file_gamma_uses_the_measured_word_boundaries() {
    let words = [1136_u16, 3683, 4236];
    let samples = words.iter().flat_map(|word| word.to_ne_bytes()).collect();
    let source = craft_image_codecs::Image::from_raw(3, 1, ChannelLayout::Gray, SampleType::U16, samples).unwrap();
    let plain = encode(&source, Format::Png, &EncodeOptions { embed_icc: false, embed_metadata: false, ..EncodeOptions::default() }).unwrap();
    for (gamma, crc, expected) in [
        (43_181u32, 0x459c_89f9u32, [918, 3165, 3667]),
        (43_182, 0xdc95_d843, words),
        (47_847, 0xab61_51a4, words),
        (47_848, 0x3bde_4c35, [1391, 4253, 4858]),
    ] {
        let mut bytes = plain.clone();
        let chunk = [4u32.to_be_bytes(), *b"gAMA", gamma.to_be_bytes(), crc.to_be_bytes()].concat();
        bytes.splice(33..33, chunk);
        let image = decode(&bytes, BitmapColorSpace::FromFile).unwrap();
        let stored: Vec<_> = image.data().iter().map(|v| (v * 65535.0).round() as u16).collect();
        assert_eq!(stored, expected, "file gamma {gamma}");
    }
}

#[test]
fn luminance_exr_preserves_linear_signed_and_hdr_samples() {
    for layout in [ChannelLayout::Gray, ChannelLayout::GrayA] {
        let values = [-0.25, 0.0, 0.5, 3.0];
        let input: Vec<_> = if layout == ChannelLayout::GrayA { values.into_iter().flat_map(|y| [y, 0.375]).collect() } else { values.to_vec() };
        let source = craft_image_codecs::Image::from_normalized(4, 1, layout, SampleType::F32, &input).unwrap();
        let encoded = encode(&source, Format::OpenExr, &EncodeOptions::default()).unwrap();
        for space in [SRGB, LINEAR] {
            let image = decode(&encoded, space).unwrap();
            assert!(image.is_gray() && !image.integer_sampling());
            assert_eq!(image.data(), values);
        }
    }
}

#[test]
fn every_picture_format_decodes_to_its_size() {
    for format in [Format::Png, Format::Jpeg, Format::Bmp, Format::WebP, Format::Tga] {
        let image = decode(&file(format, 4, 2, ChannelLayout::Rgb, [64, 128, 192].repeat(8)), SRGB).unwrap();
        assert_eq!((image.width(), image.height()), (4, 2), "{format:?}");
    }
    let pgm = decode(b"P5\n2 1\n255\n\0\xff", SRGB).unwrap();
    assert_eq!(pgm.data(), &[0.0, 1.0]);
    let svg =
        decode(br##"<svg xmlns="http://www.w3.org/2000/svg" width="3" height="1"><rect width="3" height="1" fill="#f00"/></svg>"##, SRGB).unwrap();
    assert_eq!((svg.width(), svg.height()), (3, 1));
}

/// A one-pixel DDS file with 32 bits for each pixel and these channel masks.
fn dds(w: u32, h: u32, masks: [u32; 4], pixels: &[u8]) -> Vec<u8> {
    let mut words = [0_u32; 32];
    words[..5].copy_from_slice(&[u32::from_le_bytes(*b"DDS "), 124, 0x100f, h, w]);
    words[5] = w * 4;
    words[19..22].copy_from_slice(&[32, 0x41, 0]);
    words[22] = 32;
    words[23..27].copy_from_slice(&masks);
    words[27] = 0x1000;
    let mut bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    bytes.extend_from_slice(pixels);
    bytes
}

#[test]
fn dds_maps_swizzled_channels_and_keeps_alpha_out_of_the_transfer() {
    let bgra = dds(1, 1, [0xff_0000, 0xff00, 0xff, 0xff00_0000], &[192, 128, 64, 32]);
    let raw = decode(&bgra, LINEAR).unwrap();
    for (actual, expected) in raw.data().iter().zip([64.0, 128.0, 192.0, 32.0]) {
        assert!((actual - expected / 255.0).abs() < 1e-6);
    }
    let display = decode(&bgra, SRGB).unwrap();
    assert!((display.data()[0] - srgb_to_linear(raw.data()[0])).abs() < 1e-6);
    assert_eq!(display.data()[3], raw.data()[3]);
    assert!(decode(&bgra[..bgra.len() - 1], LINEAR).is_err(), "a file that ends early");
}

#[test]
fn oversized_and_unknown_pictures_are_errors() {
    let wide = decode(&file(Format::Png, MAX_SIDE + 1, 1, ChannelLayout::Gray, vec![0; MAX_SIDE as usize + 1]), SRGB).unwrap_err().to_string();
    assert!(wide.contains("8192"), "{wide}");
    let dds = decode(&dds(MAX_SIDE + 1, 1, [0xff, 0xff00, 0xff_0000, 0xff00_0000], &[]), LINEAR).unwrap_err().to_string();
    assert!(dds.contains("8192"), "{dds}");
    assert!(decode(b"not an image", SRGB).is_err());
}

#[test]
fn a_picture_over_the_pixels_left_is_refused() {
    let white = [0xff, 0xff00, 0xff_0000, 0xff00_0000];
    let pictures = [Format::Png, Format::Jpeg, Format::Bmp, Format::WebP, Format::Tga]
        .map(|format| file(format, 4, 2, ChannelLayout::Rgb, [64, 128, 192].repeat(8)))
        .into_iter()
        .chain([dds(4, 2, white, &[255; 32])]);
    for bytes in pictures {
        assert!(super::decode(&bytes, SRGB, 8).is_ok(), "{:?}", &bytes[..8]);
        let refused = super::decode(&bytes, SRGB, 7);
        assert!(matches!(refused, Err(FormatError::TooManyPixels)), "{:?} {refused:?}", &bytes[..8]);
    }
    // A side over the limit stays an error of its own
    let wide = file(Format::Png, MAX_SIDE + 1, 1, ChannelLayout::Gray, vec![0; MAX_SIDE as usize + 1]);
    assert!(matches!(super::decode(&wide, SRGB, 7), Err(FormatError::Image(_))));
}

#[test]
fn a_picture_without_a_size_probe_respects_the_pixels_left() {
    let gray = b"P5\n2 1\n255\n\0\xff";
    assert_eq!(super::decode(gray, SRGB, 2).unwrap().data(), &[0.0, 1.0]);
    assert!(matches!(super::decode(gray, SRGB, 1), Err(FormatError::TooManyPixels)));

    let mut wide = format!("P5\n{} 1\n255\n", MAX_SIDE + 1).into_bytes();
    wide.extend(vec![0; MAX_SIDE as usize + 1]);
    assert!(matches!(super::decode(&wide, SRGB, 1), Err(FormatError::Image(_))));
}
