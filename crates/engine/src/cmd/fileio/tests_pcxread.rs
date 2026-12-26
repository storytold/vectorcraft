//! Reading PCX files: every depth and plane layout decodes to the pixels it stores, the files open,
//! place and paste at the resolution their header gives, and damaged files are refused with a
//! message.

use serde_json::json;

use super::pcxread::{decode, is_pcx};
use super::*;

include!("../../tests/support/cmd/fileio/tests_pcxread.rs");

/// For the question File › Open asks, a picture that stores colors, in its pixels or in the part of
/// a palette its pixels can pick from, is missing an RGB profile. Gray levels, and a palette of grays
/// or of black and white, are not asked about.
#[test]
fn only_a_picture_with_colors_is_missing_a_profile() {
    use super::imagepolicy::ImageProfile;
    let colors = header_colors();
    let levels = pcx(5, 8, 1, 0, (2, 2), 2, 0, &[], &rle(&[0, 1, 254, 255]));
    let with_palette = |palette: Vec<u8>| [&levels[..], &[0x0c], &palette].concat();
    let grays = with_palette((0..=255u8).flat_map(|i| [i; 3]).collect());
    let paletted = with_palette((0..=255u8).flat_map(|i| [i, i, if i == 255 { 0 } else { i }]).collect());
    // White, black, and then colors that a 1-bit image doesn't use.
    let mut white_black = colors.clone();
    white_black[..2].copy_from_slice(&[[255; 3], [0; 3]]);
    // Gray levels to the end of the file, one of them 12 where a palette would start.
    let mut long = vec![1; 1000];
    long[231] = 0x0c;
    let long = pcx(5, 8, 1, 0, (1000, 1), 1000, 0, &[], &long);
    let one_bit = |version: u8, colors: &[[u8; 3]]| pcx(version, 1, 1, 0, (3, 2), 2, 0, colors, &rle(&[0b1010_0000, 0, 0b0100_0000, 0]));
    for (what, file, missing) in [
        ("gray levels", levels, false),
        ("gray levels with a 12", long, false),
        ("256 grays", grays, false),
        ("255 grays and yellow", paletted, true),
        ("24-bit", pcx(5, 8, 3, 0, (1, 1), 2, 0, &[], &rle(&[10, 0, 30, 0, 50, 0])), true),
        ("two colors left unset", one_bit(5, &[]), false),
        ("two colors in a version without a palette", one_bit(3, &colors), false),
        ("white and black", one_bit(5, &white_black), false),
        ("two colors", one_bit(5, &colors), true),
        ("four CGA colors", pcx(5, 2, 1, 0, (4, 1), 2, 0, &[], &rle(&[0b0001_1011, 0])), true),
        ("16 grays", pcx(5, 4, 1, 0, (3, 1), 2, 0, &[[0; 3], [90; 3]], &rle(&[0xf1, 0x70])), false),
        ("16 colors", pcx(5, 4, 1, 0, (3, 1), 2, 0, &colors, &rle(&[0xf1, 0x70])), true),
    ] {
        let loaded = super::load::load_with("art.pcx", &file, &super::pdfimport::LoadOptions::default()).unwrap();
        match loaded.image_profile.unwrap() {
            ImageProfile::Missing(vectorcraft_doc::ColorMode::Rgb) => assert!(missing, "{what}: asked about"),
            ImageProfile::Unasked => assert!(!missing, "{what}: not asked about"),
            _ => panic!("{what}: no profile is embedded"),
        }
    }
}

#[test]
fn damaged_and_unsupported_files_are_refused_with_a_message() {
    let message = |f: &[u8]| raster_image(f).err().expect("refused").to_string();
    let gray = pcx(5, 8, 1, 0, (2, 2), 2, 0, &[], &[1, 2, 3, 4]);

    // A header or image data cut short.
    assert_eq!(message(&gray[..60]), "the PCX file is cut short");
    assert_eq!(message(&gray[..131]), "the PCX file is cut short");
    assert_eq!(message(&pcx(5, 8, 1, 0, (2, 2), 2, 0, &[], &[1, 0xc2])), "the PCX file is cut short", "a run without its byte");
    // The palette after the image data isn't read as pixels the image data lacks.
    let mut short = pcx(5, 8, 1, 0, (2, 2), 2, 0, &[], &[1, 2, 3]);
    short.push(0x0c);
    short.extend([7; 768]);
    assert_eq!(message(&short), "the PCX file is cut short", "three pixels and a palette");
    // A palette marker after the image data with fewer than 768 colors after it.
    let mut cut_palette = gray.clone();
    cut_palette.push(0x0c);
    cut_palette.extend([7; 767]);
    assert_eq!(message(&cut_palette), "the PCX file is cut short", "a palette cut short");
    assert_eq!(message(&[&gray[..], &[0x0c]].concat()), "the PCX file is cut short", "a marker alone");
    let mut s = Session::new();
    let e = s.execute("document.open", &json!({"name": "a.pcx", "dataBase64": vectorcraft_format::base64_encode(&gray[..131])}));
    assert!(e.expect_err("refused").to_string().contains("the PCX file is cut short"));

    // Planes and depths the manual doesn't define.
    assert_eq!(message(&pcx(5, 8, 2, 0, (2, 2), 2, 0, &[], &[])), "PCX files with 8-bit pixels in 2 planes can't be read");
    assert_eq!(message(&pcx(5, 4, 3, 0, (2, 2), 2, 0, &[], &[])), "PCX files with 4-bit pixels in 3 planes can't be read");
    assert_eq!(message(&pcx(5, 1, 5, 0, (2, 2), 2, 0, &[], &[])), "PCX files with 1-bit pixels in 5 planes can't be read");

    // A window that ends before it starts, and lines too short for the width.
    let mut backwards = gray.clone();
    backwards[8..10].copy_from_slice(&0u16.to_le_bytes());
    backwards[4..6].copy_from_slice(&5u16.to_le_bytes());
    assert_eq!(message(&backwards), "the PCX file's header is damaged");
    assert_eq!(message(&pcx(5, 8, 1, 0, (3, 1), 2, 0, &[], &[1, 2, 3, 4])), "the PCX file's header is damaged");
    assert_eq!(message(&pcx(5, 1, 1, 0, (17, 1), 2, 0, &[], &[0; 4])), "the PCX file's header is damaged");

    // Past the allowance, from the header: the pixels as RGBA, and the scan lines of a narrow image
    // with long lines.
    let huge = pcx(5, 1, 1, 0, (0, 0), 8192, 0, &[], &[]);
    assert_eq!(message(&huge), "an image of 65536 × 65536 pixels is too large to draw");
    let long = pcx(5, 8, 3, 0, (1, 0), 65535, 0, &[], &[]);
    assert_eq!(message(&long), "an image of 1 × 65536 pixels is too large to draw");
    assert!(decode(&long, 1 << 20).is_err());

    // Headers with values the manual doesn't define aren't PCX files.
    assert!(is_pcx(&gray));
    for bad in [[0x0a, 1, 1, 8], [0x0a, 6, 1, 8], [0x0a, 5, 0, 8], [0x0a, 5, 1, 3], [0x0b, 5, 1, 8]] {
        assert!(!is_pcx(&bad), "{bad:?}");
    }
}
