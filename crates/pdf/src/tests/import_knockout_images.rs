//! Images with transparency of their own as elements of a knockout group. A color key, an explicit mask
//! and an image mask bound the shape of the element, so the art below shows where they leave the image out
//! (ISO 32000-1, 11.4.6 and 11.6.4.2). A soft mask is an opacity (11.6.4.3): the image replaces the art
//! below it in all of its rectangle.

use vectorcraft_doc::{Document, Knockout, NodeKind};
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
use vectorcraft_testkit::raster::render_artboard;

use crate::tests_import_fidelity::stream;
use crate::*;

const GREEN: [u8; 3] = [0, 128, 0];
const WHITE: [u8; 3] = [255; 3];
const YELLOW: [u8; 3] = [255, 255, 0];

/// A clip that cuts the page and not the image.
const CUT: &str = "0 50 m 50 0 l 100 50 l 50 100 l h W n";

/// An image of 8 × 1 pixels, whose left four have the samples `keyed` and the others `white`.
struct Pixels {
    space: &'static str,
    keyed: &'static str,
    white: &'static str,
    /// The color key of the left pixels.
    key: &'static str,
}

const CMYK: Pixels = Pixels { space: "/DeviceCMYK", keyed: "FF000000", white: "00000000", key: "[255 255 0 0 0 0 0 0]" };
/// Samples in one spot ink.
const INK: Pixels = Pixels {
    space: "[/Separation /SpotRed /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 1 0] /N 1 >>]",
    keyed: "FF",
    white: "00",
    key: "[255 255]",
};
const RGB: Pixels = Pixels { space: "/DeviceRGB", keyed: "0000FF", white: "FFFFFF", key: "[0 0 0 0 255 255]" };

/// What leaves out the left half of an image, from x = 10 to 30 of 10 to 50.
#[derive(Clone, Copy, Debug)]
enum Clear {
    ColorKey,
    Explicit,
    Soft,
    /// A soft mask and an explicit mask that leaves out all of the image, which the soft mask overrides.
    SoftAndExplicit,
}

/// A yellow page with a group on it, a knockout group with `knockout`: a green square over all of the page,
/// and `draw`, which draws /I, the image `pixels` with `clear`. The graphics state /H is 50% opaque.
fn page(pixels: &Pixels, clear: Clear, knockout: bool, draw: &str) -> Vec<u8> {
    let x = first_extra(1);
    let mask = match clear {
        Clear::ColorKey => format!("/Mask {}", pixels.key),
        Clear::Explicit => format!("/Mask {} 0 R", x + 2),
        Clear::Soft => format!("/SMask {} 0 R", x + 3),
        Clear::SoftAndExplicit => format!("/SMask {} 0 R /Mask {} 0 R", x + 3, x + 4),
    };
    let image = |entries: &str, samples: &str| {
        stream(&format!("/Type /XObject /Subtype /Image /Width 8 /Height 1 {entries} /Filter /ASCIIHexDecode"), &format!("{samples}>"))
    };
    let group = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency {} >> /Resources << /XObject << /I {} 0 R /M {} 0 R >> /ExtGState << /H << /ca 0.5 >> >> >>",
            if knockout { "/K true" } else { "" },
            x + 1,
            x + 2
        ),
        &format!("0 0.5 0 rg 0 0 100 100 re f {draw}"),
    );
    let samples = format!("{}{}", pixels.keyed.repeat(4), pixels.white.repeat(4));
    let extra = [
        group,
        image(&format!("/ColorSpace {} /BitsPerComponent 8 {mask}", pixels.space), &samples),
        // A sample of 1 leaves the pixel out.
        image("/ImageMask true /BitsPerComponent 1", "F0"),
        image("/ColorSpace /DeviceGray /BitsPerComponent 8", "00000000FFFFFFFF"),
        image("/ImageMask true /BitsPerComponent 1", "FF"),
    ];
    let extra: Vec<&str> = extra.iter().map(String::as_str).collect();
    let resources = format!("/XObject << /X0 {x} 0 R >>");
    let page = PdfPage { resources, ..PdfPage::new(100.0, 100.0, "1 1 0 rg 0 0 100 100 re f /X0 Do") };
    pdf_with(&[page], &extra, None)
}

/// `before` and the image or image mask `name` from x = 10 to 50 and y = 40 to 60.
fn drawn(before: &str, name: &str) -> String {
    format!("q {before} 40 0 0 20 10 40 cm /{name} Do Q")
}

/// The colors left of the image, on its clear half, on its other half and right of it.
fn assert_colors(d: &Document, clear: [u8; 3], painted: [u8; 3], what: &str) {
    let drawn = render_artboard(d);
    for (at, want) in [(5, GREEN), (20, clear), (40, painted), (80, GREEN)] {
        let got = drawn.over_white(at, 50);
        assert!((0..3).all(|i| got[i].abs_diff(want[i]) <= 5), "{what}: {got:?} at x = {at}, want {want:?}");
    }
}

/// How many images with an opacity mask `d` holds, and how many of them are alone in a group that does not
/// knock out.
fn masked_images(d: &Document) -> (usize, usize) {
    let (mut images, mut grouped) = (0, 0);
    d.walk(|n| {
        let masked = |n: &vectorcraft_doc::Node| matches!(n.kind, NodeKind::Image(_)) && n.extras().mask.is_some();
        images += usize::from(masked(n));
        grouped += usize::from(n.knockout == Knockout::Off && matches!(n.children().map(Vec::as_slice), Some([only]) if masked(only)));
    });
    (images, grouped)
}

/// In a knockout group, the art below an image shows where a color key or an explicit mask leaves the image
/// out, and the image replaces it elsewhere: at 50%, white over the yellow below the group is (1, 1, 0.5).
#[test]
fn a_color_key_or_an_explicit_mask_of_an_image_leaves_the_art_of_a_knockout_group_below_it() {
    for pixels in [&CMYK, &INK, &RGB] {
        for clear in [Clear::ColorKey, Clear::Explicit] {
            for clip in ["", CUT] {
                for (state, painted) in [("", WHITE), ("/H gs", [255, 255, 128])] {
                    let what = format!("{} {clear:?} {clip} {state}", pixels.space);
                    let d = import(&page(pixels, clear, true, &drawn(&format!("{clip} {state}"), "I"))).unwrap();
                    assert_colors(&d, GREEN, painted, &what);
                }
            }
        }
    }
}

/// The image keeps its inks and its mask as an opacity mask, in a group that does not knock out. An RGB
/// image has its mask in its pixels.
#[test]
fn an_image_with_a_mask_that_bounds_its_shape_is_a_group_in_a_knockout_group() {
    for clear in [Clear::ColorKey, Clear::Explicit] {
        for (pixels, knockout, want) in [(&CMYK, true, (1, 1)), (&INK, true, (1, 1)), (&RGB, true, (0, 0)), (&CMYK, false, (1, 0))] {
            let d = import(&page(pixels, clear, knockout, &drawn("", "I"))).unwrap();
            assert_eq!(masked_images(&d), want, "{} {clear:?} {knockout}", pixels.space);
        }
    }
}

/// An image mask painted in a color leaves the art below it where it does not paint.
#[test]
fn an_image_mask_in_a_color_leaves_the_art_of_a_knockout_group_below_it() {
    for (state, painted) in [("", WHITE), ("/H gs", [255, 255, 128])] {
        let d = import(&page(&RGB, Clear::Explicit, true, &drawn(&format!("{state} 1 g"), "M"))).unwrap();
        assert_colors(&d, GREEN, painted, state);
    }
}

/// A soft mask does not bound the shape of the image: where it is clear, the art below the knockout group
/// shows and not the art of the group. It overrides an explicit mask.
#[test]
fn a_soft_mask_of_an_image_in_a_knockout_group_hides_the_art_of_the_group_below_it() {
    for pixels in [&CMYK, &INK] {
        for clear in [Clear::Soft, Clear::SoftAndExplicit] {
            let d = import(&page(pixels, clear, true, &drawn("", "I"))).unwrap();
            assert_colors(&d, YELLOW, WHITE, &format!("{} {clear:?}", pixels.space));
            assert_eq!(masked_images(&d), (1, 0), "{} {clear:?}", pixels.space);
        }
    }
}

/// Outside a knockout group the art below shows through every kind of mask, and through an image at 50%:
/// white over (0, 0.5, 0) is (0.5, 0.75, 0.5).
#[test]
fn the_art_below_a_masked_image_outside_a_knockout_group_shows() {
    for pixels in [&CMYK, &INK, &RGB] {
        for clear in [Clear::ColorKey, Clear::Explicit, Clear::Soft] {
            for (state, painted) in [("", WHITE), ("/H gs", [128, 192, 128])] {
                let d = import(&page(pixels, clear, false, &drawn(state, "I"))).unwrap();
                assert_colors(&d, GREEN, painted, &format!("{} {clear:?} {state}", pixels.space));
            }
        }
    }
}

/// Saved as PDF and opened again, the art below still shows through the clear pixels.
#[test]
fn the_art_below_a_color_keyed_image_in_a_knockout_group_shows_in_a_saved_pdf() {
    for pixels in [&CMYK, &INK, &RGB] {
        for clear in [Clear::ColorKey, Clear::Explicit] {
            let d = import(&page(pixels, clear, true, &drawn("", "I"))).unwrap();
            let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
            assert_colors(&back, GREEN, WHITE, &format!("{} {clear:?}", pixels.space));
        }
    }
}
