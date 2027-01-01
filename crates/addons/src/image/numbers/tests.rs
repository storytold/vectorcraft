use vectorcraft_color::cms::{DISPLAY_P3, GRAY, PROPHOTO_RGB, WIDE_GAMUT_RGB, icc_bytes};

use super::Numbers;

/// The numbers of an RGB image that embeds the built-in profile `name`.
fn rgb(name: &str) -> Numbers {
    Numbers::of(icc_bytes(name).unwrap().to_vec(), true)
}

/// The built-in gray profile with a tone curve of one entry, a gamma of 1 in 8.8 fixed point: a
/// number is the share of light that it shows.
fn linear_gray() -> Vec<u8> {
    let mut icc = icc_bytes(GRAY).unwrap().to_vec();
    let be = |icc: &[u8], at: usize| u32::from_be_bytes(icc[at..at + 4].try_into().unwrap()) as usize;
    let entry = (0..be(&icc, 128)).map(|i| 132 + i * 12).find(|&i| &icc[i..i + 4] == b"kTRC").unwrap();
    let start = be(&icc, entry + 4);
    icc[entry + 8..entry + 12].copy_from_slice(&14u32.to_be_bytes());
    icc[start..start + 14].copy_from_slice(b"curv\0\0\0\0\0\0\0\x01\x01\0");
    icc
}

/// Whether `a` and `b` are at most one level apart on each channel.
fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 1)
}

/// The numbers of sRGB colors in Display P3, and the colors that P3 numbers show as, computed from
/// the published primaries of the two spaces. A color that sRGB has no room for shows as the
/// nearest one in it.
#[test]
fn display_p3_numbers_are_the_published_ones() {
    let p3 = rgb(DISPLAY_P3);
    for (color, numbers) in [([255, 0, 0], [234, 51, 35]), ([0, 255, 0], [117, 251, 76]), ([30, 190, 70], [90, 187, 86]), ([188; 3], [188; 3])] {
        let found = p3.showing(color);
        assert!(near(found, numbers), "sRGB {color:?}: {found:?}, not {numbers:?}");
    }
    for (numbers, color) in [([90, 187, 86], [31, 190, 70]), ([0, 255, 0], [0, 255, 0]), ([188; 3], [188; 3])] {
        let shown = p3.shown(numbers);
        assert!(near(shown, color), "P3 {numbers:?}: {shown:?}, not {color:?}");
    }
}

/// A color that numbers show inside sRGB leads back to numbers that show it, in a space that mixes
/// the channels so much that one of them, rounded on its own, can end a step beside.
#[test]
fn a_shown_color_leads_back_to_numbers_that_show_it() {
    let wide = rgb(PROPHOTO_RGB);
    let (mut inside, mut missed) = (0, vec![]);
    for (r, g) in (100..=200u8).step_by(10).flat_map(|r| (130..=240u8).step_by(10).map(move |g| (r, g))) {
        for b in [235, 240, 245] {
            let shown = wide.shown([r, g, b]);
            if shown.iter().any(|v| matches!(v, 0 | 255)) {
                continue;
            }
            inside += 1;
            let found = wide.showing(shown);
            if wide.shown(found) != shown {
                missed.push(([r, g, b], shown, found));
            }
        }
    }
    assert!(inside > 100, "{inside} numbers show inside sRGB");
    assert!(missed.is_empty(), "numbers, the color they show as, and the numbers found for it: {missed:?}");
}

/// In a gray image each channel of a color is a gray of its own, converted through the tone curve of
/// the profile. The values are those of the sRGB transfer function.
#[test]
fn numbers_of_a_gray_image_follow_its_tone_curve() {
    let gray = Numbers::of(linear_gray(), false);
    assert_eq!(gray.shown([1, 128, 244]), [13, 188, 250]);
    assert_eq!(gray.showing([10, 188, 250]), [1, 128, 244]);
}

/// The numbers of an image without a profile are sRGB colors. So are those of an image that is
/// drawn as it is, because its profile can't be read or is not one for its samples.
#[test]
fn an_image_drawn_without_a_profile_holds_srgb_numbers() {
    let color = [20, 200, 60];
    for icc in [vec![], b"not a profile".to_vec(), linear_gray()] {
        let numbers = Numbers::of(icc, true);
        assert_eq!([numbers.shown(color), numbers.showing(color)], [color; 2]);
        assert!(numbers.same_as(&Numbers::default()) && !numbers.same_as(&rgb(DISPLAY_P3)));
    }
}

/// Numbers convert between the spaces of two images by the color that they show. Between two
/// profiles wider than sRGB the color keeps what sRGB has no room for: the green of Display P3
/// would become (144, 255, 60) through sRGB.
#[test]
fn numbers_convert_from_one_image_to_another() {
    let (srgb, p3, wide, gray) = (Numbers::default(), rgb(DISPLAY_P3), rgb(WIDE_GAMUT_RGB), Numbers::of(linear_gray(), false));
    for (from, to, numbers, expected) in [
        (&srgb, &p3, [30, 190, 70], [90, 187, 86]),
        (&p3, &srgb, [90, 187, 86], [31, 190, 70]),
        (&p3, &wide, [0, 255, 0], [103, 255, 0]),
        (&srgb, &gray, [188; 3], [128; 3]),
        (&gray, &p3, [128; 3], [188; 3]),
    ] {
        let found = to.converted(from, numbers);
        assert!(near(found, expected), "{numbers:?}: {found:?}, not {expected:?}");
    }
}
