//! JPEG XL images: alpha, the color conversion, the output profile and the boxes read.

use super::jxlread::{ToSrgb, decode, oriented_resolution, output_profile, pixel_ranges, to_rgba};
use super::load::RasterImage;
use vectorcraft_doc::source::Source;
use zune_core::bit_depth::BitDepth;
use zune_core::colorspace::ColorSpace;
use zune_core::options::EncoderOptions;

include!("../../engine/src/tests/support/cmd/fileio/tests_jxlread.rs");

#[test]
fn the_boxes_read_of_a_container_stay_within_the_input_allowance() {
    let f = container(&[0; 128]);
    let len = f.len() as u64;
    let ranges = |f: &[u8], max| {
        let ranges = pixel_ranges(Source::Borrowed(f), max).map_err(|e| e.to_string())?;
        Ok::<_, String>(ranges.into_iter().map(|range| (range.start, range.end)).collect::<Vec<_>>())
    };
    assert!(ranges(&f, 64).unwrap_err().contains("too large"));
    assert_eq!(ranges(&f, len).unwrap(), [(0, len)]);
    // A box of other data between two of them is neither read nor counted.
    let text = [&1008u32.to_be_bytes()[..], b"xml ", &[b' '; 1000]].concat();
    let between = [&f[..32], &text, &f[32..], &text].concat();
    assert_eq!(ranges(&between, len).unwrap(), [(0, 32), (1040, 1008 + len)]);
    // A box cut short goes on to the end of the file.
    assert_eq!(ranges(&f[..f.len() - 20], len).unwrap(), [(0, len - 20)]);
    assert_eq!(ranges(&f[32 + 8..], 1).unwrap(), [(0, 128)], "a bare codestream");
}

#[test]
fn a_container_with_too_many_separate_pixel_ranges_is_refused() {
    let mut file = container(&[]);
    let first_end = file.len() as u64;
    let separate = b"\0\0\0\x08xml \0\0\0\x0djxlp\0\0\0\0x";
    let limit = 1 << 16;
    file.extend(separate.repeat(limit - 1));
    let separate_ranges = (0..limit as u64 - 1).map(|i| first_end + i * 21).map(|at| at + 8..at + 21);
    let expected: Vec<_> = std::iter::once(0..first_end).chain(separate_ranges).collect();
    assert_eq!(pixel_ranges(Source::Borrowed(&file), file.len() as u64).unwrap(), expected);
    file.extend(separate);
    let error = pixel_ranges(Source::Borrowed(&file), file.len() as u64).unwrap_err();
    assert!(error.to_string().contains("too large"), "{error}");
}

#[test]
fn two_partial_codestream_boxes_decode_as_the_bare_codestream() {
    let bare = rgba8();
    let (first, last) = bare.split_at(bare.len() / 2);
    let mut file = container(&[]);
    file.truncate(32);
    for (index, part) in [(0u32, first), (0x8000_0001, last)] {
        if index != 0 {
            file.extend(b"\0\0\0\x0bxml abc");
        }
        append_partial_codestream(&mut file, index, part);
    }
    assert_eq!(decode(&file, 1 << 20).unwrap(), decode(&bare, 1 << 20).unwrap());
}

fn append_partial_codestream(file: &mut Vec<u8>, index: u32, part: &[u8]) {
    file.extend((12 + part.len() as u32).to_be_bytes());
    file.extend(b"jxlp");
    file.extend(index.to_be_bytes());
    file.extend(part);
}

/// The decoder is given the file piece by piece, and data after the first frame isn't read.
#[test]
fn an_image_reads_the_same_with_other_data_round_its_codestream() {
    let bare = jxl(3, 2, ColorSpace::RGBA, BitDepth::Eight, RGBA.as_flattened());
    let want = decode(&bare, 1 << 20).unwrap();
    assert_eq!(want.0.pixels().map(|p| p.0).collect::<Vec<_>>(), RGBA);
    let boxed = container(&bare);
    let text = [&20_008u32.to_be_bytes()[..], b"xml ", &[b' '; 20_000]].concat();
    for file in [[&bare[..], &[0; 20_000]].concat(), [&boxed[..32], &text, &boxed[32..], &text].concat()] {
        assert_eq!(decode(&file, 1 << 20).unwrap(), want);
    }
}

#[test]
fn a_partial_codestream_header_can_cross_the_first_read_boundary() {
    let noise: Vec<u8> = (0..200 * 200 * 4u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8 | (u8::from(i % 4 == 3) * 255)).collect();
    let bare = jxl(200, 200, ColorSpace::RGBA, BitDepth::Eight, &noise);
    let want = decode(&bare, 1 << 24).unwrap();
    assert_eq!(want.0.as_raw(), &noise);

    let mut file = container(&[]);
    file.truncate(32);
    let (first, last) = bare.split_at(4093 - file.len() - 12);
    append_partial_codestream(&mut file, 0, first);
    assert_eq!(file.len(), 4093);
    append_partial_codestream(&mut file, 0x8000_0001, last);
    assert_eq!(decode(&file, 1 << 24).unwrap(), want);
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
