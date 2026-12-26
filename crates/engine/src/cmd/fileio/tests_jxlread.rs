//! Reading JPEG XL images: the bare codestream and the container, alpha, 16-bit samples, the size
//! check before decoding, and damaged files refused without a panic.

use zune_core::bit_depth::BitDepth;
use zune_core::colorspace::ColorSpace;
use zune_core::options::EncoderOptions;

use super::jxlread::{ToSrgb, oriented_resolution, output_profile, pixel_boxes, to_rgba};
use super::*;

include!("../../tests/support/cmd/fileio/tests_jxlread.rs");

#[test]
fn container_copy_stays_within_the_input_allowance() {
    let f = container(&[0; 128]);
    assert!(pixel_boxes(&f, 64).unwrap_err().contains("too large"));
    assert_eq!(pixel_boxes(&f, f.len() as u64).unwrap().unwrap(), f);
}

#[test]
fn jxl_axis_exchanging_orientations_swap_resolution() {
    let ppi = Some((144.0, 72.0));
    for orientation in 1..=8 {
        let expected = if orientation >= 5 { Some((72.0, 144.0)) } else { ppi };
        assert_eq!(oriented_resolution(ppi, orientation), expected, "orientation {orientation}");
    }
    assert_eq!(oriented_resolution(None, 6), None);
}

/// Premultiplied colors are divided by their alpha before they are converted to sRGB: a linear
/// 0.25 at alpha 0.5 is a straight linear 0.5, which sRGB stores as 0.735 (188 of 255).
#[test]
fn associated_alpha_is_divided_out_before_the_color_conversion() {
    use jxl_oxide::{ColorEncodingWithProfile, EnumColourEncoding, NullCms, RenderingIntent};
    let srgb = EnumColourEncoding::srgb(RenderingIntent::Relative);
    let linear = EnumColourEncoding { tf: jxl_oxide::color::TransferFunction::Linear, ..srgb.clone() };
    let header = jxl_oxide::JxlImage::builder().read(&rgba8()[..]).unwrap();
    let m = &header.image_header().metadata;
    let to_srgb = ToSrgb::Transform(
        jxl_color::ColorTransform::new(
            &ColorEncodingWithProfile::new(linear),
            &ColorEncodingWithProfile::new(srgb),
            &m.opsin_inverse_matrix,
            &m.tone_mapping,
            &NullCms,
        )
        .unwrap(),
    );
    let mut colors = [vec![0.0; 2], vec![0.0; 2], vec![0.0; 2]];
    let mut out = [0u8; 8];
    for convert in [&to_srgb, &ToSrgb::Curve] {
        to_rgba(&[0.25, 0.25, 0.25, 0.5, 0.0, 0.0, 0.0, 0.0], 4, true, Some(convert), &mut colors, &mut out).unwrap();
        assert_eq!(out, [188, 188, 188, 128, 0, 0, 0, 0]);
        // Straight alpha is left as it is.
        to_rgba(&[0.25, 0.25, 0.25, 0.5, 1.0, 1.0, 1.0, 1.0], 4, false, Some(convert), &mut colors, &mut out).unwrap();
        assert_eq!(out, [137, 137, 137, 128, 255, 255, 255, 255]);
    }
    // Gray with another white point converts through three channels and comes back as gray.
    let gray_e = EnumColourEncoding {
        white_point: jxl_oxide::color::WhitePoint::E,
        tf: jxl_oxide::color::TransferFunction::Linear,
        ..EnumColourEncoding::gray_srgb(RenderingIntent::Relative)
    };
    let gray_srgb = ColorEncodingWithProfile::new(EnumColourEncoding::gray_srgb(RenderingIntent::Relative));
    let to_gray =
        jxl_color::ColorTransform::new(&ColorEncodingWithProfile::new(gray_e), &gray_srgb, &m.opsin_inverse_matrix, &m.tone_mapping, &NullCms)
            .unwrap();
    to_rgba(&[0.25, 0.5, 1.0, 1.0], 2, true, Some(&ToSrgb::Transform(to_gray)), &mut colors, &mut out).unwrap();
    assert_eq!(out, [188, 188, 188, 128, 255, 255, 255, 255]);
}

/// Colors left in their embedded RGB profile keep it: the PNG they are stored in carries the
/// profile. Colors converted to sRGB, and a gray image's colors, which come back as RGB, are stored
/// without one.
#[test]
fn colors_left_in_their_icc_profile_keep_it() {
    use image::ImageDecoder as _;
    use jxl_oxide::{EnumColourEncoding, RenderingIntent};
    // A profile jxl-color can't turn into a JPEG XL color space, so the decoder leaves the colors
    // in it: the sRGB profile with the tag of its red curve renamed.
    let unnamed = |encoding: &EnumColourEncoding, curve: &[u8; 4]| {
        let mut icc = jxl_color::icc::colour_encoding_to_icc(encoding);
        let count = u32::from_be_bytes(icc[128..132].try_into().unwrap()) as usize;
        for at in (0..count).map(|i| 132 + 12 * i) {
            if icc[at..at + 4] == curve[..] {
                icc[at..at + 4].copy_from_slice(b"xTRC");
            }
        }
        icc
    };
    let srgb = EnumColourEncoding::srgb(RenderingIntent::Relative);
    let rgb = unnamed(&srgb, b"rTRC");
    assert_ne!(rgb, jxl_color::icc::colour_encoding_to_icc(&srgb), "a tag renamed");
    assert_eq!(output_profile(false, false, Some(&rgb)).unwrap(), Some(rgb.clone()));
    assert_eq!(output_profile(true, false, Some(&rgb)).unwrap(), None, "XYB-encoded colors become sRGB");
    assert_eq!(output_profile(false, false, Some(&jxl_color::icc::colour_encoding_to_icc(&srgb))).unwrap(), None, "converted to sRGB");
    let gray = unnamed(&EnumColourEncoding::gray_srgb(RenderingIntent::Relative), b"kTRC");
    assert!(!jxl_oxide::ColorEncodingWithProfile::with_icc(&gray).unwrap().icc_profile().is_empty());
    assert_eq!(output_profile(false, true, Some(&gray)).unwrap_err(), "the JPEG XL file can't be read: unsupported grayscale ICC profile");
    assert_eq!(
        output_profile(false, true, Some(&jxl_color::icc::colour_encoding_to_icc(&EnumColourEncoding::gray_srgb(RenderingIntent::Relative))))
            .unwrap(),
        None
    );
    assert_eq!(output_profile(false, false, None).unwrap(), None);
    // A color image left in a profile that is not an RGB one can't be stored as RGB.
    let mut lab = rgb.clone();
    lab[16..20].copy_from_slice(b"Lab ");
    assert_eq!(output_profile(false, false, Some(&lab)).unwrap_err(), "the JPEG XL file can't be read: unsupported ICC profile color space");
    assert_eq!(output_profile(true, false, Some(&lab)).unwrap(), None, "XYB-encoded colors become sRGB");
    // The PNG carries the profile, the pixels and the resolution.
    let img = image::RgbaImage::from_raw(2, 1, vec![200, 100, 50, 255, 9, 9, 9, 0]).unwrap();
    for icc in [Some(rgb), None] {
        let RasterImage { blob, width, height, .. } = super::load::as_png(img.clone(), icc.clone(), Some((144.0, 144.0))).unwrap();
        assert_eq!((width, height), (2, 1));
        let mut png = image::codecs::png::PngDecoder::new(std::io::Cursor::new(&blob.bytes[..])).unwrap();
        assert_eq!(png.icc_profile().unwrap(), icc);
        assert_eq!(image::DynamicImage::from_decoder(png).unwrap().to_rgba8(), img);
        assert_eq!(super::ppi::resolution(&blob.bytes).map(|(x, y)| (x.round(), y.round())), Some((144.0, 144.0)));
    }
}
