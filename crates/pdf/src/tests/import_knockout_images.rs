//! Images with transparency of their own as elements of a knockout group. A color key, an explicit mask
//! and an image mask bound the shape of the element, so the art below shows where they leave the image out
//! (ISO 32000-1, 11.4.6 and 11.6.4.2). A soft mask is an opacity (11.6.4.3): the image replaces the art
//! below it in all of its rectangle. When the graphics state sets `/AIS`, a soft mask bounds the shape too.

use vectorcraft_doc::{Document, Knockout, NodeKind, OpacityMask};
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
use vectorcraft_testkit::raster::{assert_rgb, render_artboard};

use crate::tests_import_fidelity::stream;
use crate::*;

const GREEN: [u8; 3] = [0, 128, 0];
const WHITE: [u8; 3] = [255; 3];
const YELLOW: [u8; 3] = [255, 255, 0];

/// A clip that cuts the page and not the image.
const CUT: &str = "0 50 m 50 0 l 100 50 l 50 100 l h W n";

/// The graphics states of the page and its groups: /H is 50% opaque, /S takes alpha as shape, /O takes it as
/// opacity, and /N does not say which. /Y multiplies.
const STATES: &str = "/H << /ca 0.5 >> /S << /AIS true >> /O << /AIS false >> /N << /ca 1 >> /Y << /BM /Multiply >>";

/// A soft mask that is 50% all over the page.
const FAINT: &str = "0.5 g 0 0 100 100 re f";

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
const GRAY: Pixels = Pixels { space: "/DeviceGray", keyed: "00", white: "FF", key: "[0 0]" };

/// What leaves out the left half of an image, from x = 10 to 30 of 10 to 50.
#[derive(Clone, Copy, Debug)]
enum Clear {
    ColorKey,
    Explicit,
    Soft,
    /// A soft mask and an explicit mask that leaves out all of the image, which the soft mask overrides.
    SoftAndExplicit,
    /// A soft mask that leaves the left half in at 50%.
    Half,
}

/// A yellow page with a group on it, a knockout group with `knockout`: a green square over all of the page,
/// and `draw`, which draws /I, the image `pixels` with `clear`. Both have the graphics states [`STATES`].
fn page(pixels: &Pixels, clear: Clear, knockout: bool, draw: &str) -> Vec<u8> {
    page_with(pixels, clear, knockout, draw, "/X0 Do")
}

/// [`page`] with `on_page` drawn on the yellow, where /X0 is the group and /I the image. In the group, /N is
/// a knockout group of its own, of a green square right of the image and the image.
fn page_with(pixels: &Pixels, clear: Clear, knockout: bool, draw: &str, on_page: &str) -> Vec<u8> {
    page_and_form(pixels, clear, knockout, draw, on_page, "")
}

/// [`page`] where the group draws the form /F, which draws `in_form`, through the soft mask [`FAINT`].
fn page_with_masked_form(pixels: &Pixels, clear: Clear, knockout: bool, in_form: &str) -> Vec<u8> {
    page_and_form(pixels, clear, knockout, "/D gs /F Do", "/X0 Do", in_form)
}

/// [`page_with`] with the form /F, a group that draws `in_form`, and the graphics state /D, which has the
/// soft mask [`FAINT`], for the group to use.
fn page_and_form(pixels: &Pixels, clear: Clear, knockout: bool, draw: &str, on_page: &str, in_form: &str) -> Vec<u8> {
    let x = first_extra(1);
    let mask = match clear {
        Clear::ColorKey => format!("/Mask {}", pixels.key),
        Clear::Explicit => format!("/Mask {} 0 R", x + 2),
        Clear::Soft => format!("/SMask {} 0 R", x + 3),
        Clear::SoftAndExplicit => format!("/SMask {} 0 R /Mask {} 0 R", x + 3, x + 4),
        Clear::Half => format!("/SMask {} 0 R", x + 5),
    };
    let image = |entries: &str, samples: &str| {
        stream(&format!("/Type /XObject /Subtype /Image /Width 8 /Height 1 {entries} /Filter /ASCIIHexDecode"), &format!("{samples}>"))
    };
    let form = |group: &str, inner: &str, content: &str| {
        let faint = format!("/D << /SMask << /S /Luminosity /G {} 0 R >> >>", x + 8);
        let resources = format!("/XObject << /I {} 0 R /M {} 0 R {inner} >> /ExtGState << {STATES} {faint} >>", x + 1, x + 2);
        stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency {group} >> /Resources << {resources} >>"),
            content,
        )
    };
    let samples = format!("{}{}", pixels.keyed.repeat(4), pixels.white.repeat(4));
    let extra = [
        form(if knockout { "/K true" } else { "" }, &format!("/N {} 0 R /F {} 0 R", x + 6, x + 7), &format!("0 0.5 0 rg 0 0 100 100 re f {draw}")),
        image(&format!("/ColorSpace {} /BitsPerComponent 8 {mask}", pixels.space), &samples),
        // A sample of 1 leaves the pixel out.
        image("/ImageMask true /BitsPerComponent 1", "F0"),
        image("/ColorSpace /DeviceGray /BitsPerComponent 8", "00000000FFFFFFFF"),
        image("/ImageMask true /BitsPerComponent 1", "FF"),
        image("/ColorSpace /DeviceGray /BitsPerComponent 8", "80808080FFFFFFFF"),
        form("/K true", "", &format!("0 0.5 0 rg 60 40 30 20 re f {}", drawn("", "I"))),
        form("", "", in_form),
        stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceGray >>", FAINT),
    ];
    let extra: Vec<&str> = extra.iter().map(String::as_str).collect();
    let resources = format!("/XObject << /X0 {x} 0 R /I {} 0 R >> /ExtGState << {STATES} >>", x + 1);
    let page = PdfPage { resources, ..PdfPage::new(100.0, 100.0, &format!("1 1 0 rg 0 0 100 100 re f {on_page}")) };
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

/// How many opacity masks of `d` are an image of 8 × 1 pixels, as the soft masks of [`page`] are, that is
/// drawn through another mask.
fn masks_in_one(d: &Document) -> usize {
    let mut found = 0;
    d.walk(|n| {
        let masks = |m: &OpacityMask| matches!(&m.art.kind, NodeKind::Image(i) if (i.width, i.height) == (8, 1)) && m.art.extras().mask.is_some();
        found += usize::from(n.extras().mask.as_deref().is_some_and(masks));
    });
    found
}

/// In a knockout group, the art below an image shows where a color key or an explicit mask leaves the image
/// out, and the image replaces it elsewhere: at 50%, white over the yellow below the group is (1, 1, 0.5).
#[test]
fn a_color_key_or_an_explicit_mask_of_an_image_leaves_the_art_of_a_knockout_group_below_it() {
    for pixels in [&CMYK, &INK, &RGB, &GRAY] {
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

/// With alpha as shape, an opacity of 50% and a soft mask leave half of the art below an object in a knockout
/// group, white over green, in a clip and in a form too. As opacity, they show the yellow below the group.
#[test]
fn opacity_that_is_a_shape_leaves_the_art_of_a_knockout_group_below() {
    let square = "1 g 10 40 50 20 re f";
    for (alpha, mixed) in [("/S gs", [128, 192, 128]), ("/O gs", [255, 255, 128])] {
        for (draw, in_form) in [
            (format!("q {alpha} /H gs {square} Q"), ""),
            (format!("q {alpha} /D gs {square} Q"), ""),
            (format!("q {CUT} {alpha} /H gs {square} Q"), ""),
            (drawn(&format!("{alpha} /H gs"), "I"), ""),
            (format!("q {alpha} /H gs /F Do Q"), square),
        ] {
            // A soft mask that is opaque on the right half leaves the image as white as the square there.
            let d = import(&page_and_form(&RGB, Clear::Soft, true, &draw, "/X0 Do", in_form)).unwrap();
            let image = draw.contains("/I Do");
            let left = match (image, alpha) {
                (true, "/S gs") => GREEN,
                (true, _) => YELLOW,
                _ => mixed,
            };
            assert_colors(&d, left, mixed, &format!("{draw} {in_form}"));
        }
    }
}

/// A white square at 50%, with alpha as shape, in a form at 50% with alpha as opacity leaves half of the green
/// below it. The other half is white at 50% on the yellow below the group. An opaque square leaves no green. A
/// clip in the form changes nothing.
#[test]
fn a_shape_in_a_form_with_an_opacity_leaves_only_its_own_part_of_the_art_below() {
    for clip in ["", CUT] {
        for (opacity, color) in [("/H gs", [128, 192, 64]), ("", [255, 255, 128])] {
            let in_form = format!("q {clip} /S gs {opacity} 1 g 10 40 50 20 re f Q");
            let d = import(&page_and_form(&RGB, Clear::Soft, true, "/O gs /H gs /F Do", "/X0 Do", &in_form)).unwrap();
            assert_colors(&d, color, color, &format!("{clip} {opacity}"));
        }
    }
}

/// Two objects of a form with alpha as shape become elements of the knockout group and still show through each
/// other. One that multiplies would blend with the first one in the form, so the import warns.
#[test]
fn shapes_of_a_form_taken_apart_show_through_each_other_and_a_blend_mode_warns() {
    for (second, warns) in [("/H gs", false), ("/Y gs", true)] {
        let in_form = format!("/S gs q /H gs 1 g 10 40 50 20 re f Q {second} 0 g 30 40 30 20 re f");
        let bytes = page_and_form(&RGB, Clear::Soft, true, "/F Do", "/X0 Do", &in_form);
        let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
        assert_eq!(report.warnings.iter().any(|w| w.contains("was taken apart")), warns, "{second}: {:?}", report.warnings);
        if !warns {
            assert_colors(&report.document, [128, 192, 128], [64, 96, 64], second);
        }
    }
}

/// `B` draws its fill and its stroke in a knockout group: with alpha as shape, a stroke at 50% leaves half of
/// the fill below it, so the path is one object with both opacities.
#[test]
fn a_stroke_whose_opacity_is_a_shape_shows_the_fill_of_its_operator() {
    let page = PdfPage {
        resources: "/ExtGState << /S << /ca 0.5 /CA 0.5 /AIS true >> >>".into(),
        ..PdfPage::new(100.0, 100.0, "/S gs 0 0 1 rg 1 0 0 RG 20 w 30 20 40 60 re B")
    };
    let d = import(&pdf_with(&[page], &[], None)).unwrap();
    let mut paths = vec![];
    d.walk(|n| {
        if matches!(n.kind, NodeKind::Path { .. }) {
            paths.push(n.appearance.items.len());
        }
    });
    assert_eq!(paths, [2], "the fills and strokes of each path");
    let drawn = render_artboard(&d);
    // The outer half of the stroke, the half over the fill, and the fill alone.
    for (at, want) in [(25, [255u8, 128, 128]), (35, [191, 64, 128]), (50, [128, 128, 255])] {
        let got = drawn.over_white(at, 50);
        assert!((0..3).all(|i| got[i].abs_diff(want[i]) <= 5), "{got:?} at x = {at}, want {want:?}");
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
/// shows and not the art of the group, whatever the color space and in a clip too. It overrides an explicit
/// mask.
#[test]
fn a_soft_mask_of_an_image_in_a_knockout_group_hides_the_art_of_the_group_below_it() {
    for pixels in [&CMYK, &INK, &RGB, &GRAY] {
        for clear in [Clear::Soft, Clear::SoftAndExplicit] {
            for clip in ["", CUT] {
                for (state, painted) in [("", WHITE), ("/H gs", [255, 255, 128])] {
                    let what = format!("{} {clear:?} {clip} {state}", pixels.space);
                    let d = import(&page(pixels, clear, true, &drawn(&format!("{clip} {state}"), "I"))).unwrap();
                    assert_colors(&d, YELLOW, painted, &what);
                    // The clip group takes the mask of an image in a clip.
                    assert_eq!(masked_images(&d), (usize::from(clip.is_empty()), 0), "{what}");
                }
            }
        }
    }
}

/// Where the soft mask is 50%, the image is over the art below the knockout group: half of blue or of black,
/// and half of yellow.
#[test]
fn a_half_clear_soft_mask_shows_only_the_art_below_the_knockout_group() {
    for (pixels, half) in [(&RGB, [127, 127, 128]), (&GRAY, [127, 127, 0])] {
        for clip in ["", CUT] {
            let d = import(&page(pixels, Clear::Half, true, &drawn(clip, "I"))).unwrap();
            assert_colors(&d, half, WHITE, &format!("{} {clip}", pixels.space));
        }
    }
}

/// An image in a knockout group in another one is an element of the outer one.
#[test]
fn a_soft_mask_of_an_image_in_a_nested_knockout_group_hides_the_art_of_the_outer_one() {
    for pixels in [&CMYK, &INK, &RGB, &GRAY] {
        let d = import(&page(pixels, Clear::Soft, true, "/N Do")).unwrap();
        assert_colors(&d, YELLOW, WHITE, pixels.space);
    }
}

/// An image with a soft mask that is all of a form with another one replaces the art of the knockout group in
/// all of its rectangle too. One mask is both, at the resolution of the image's own. White at 50% on the yellow
/// below the group is (1, 1, 0.5), and blue or black at 25% leaves three quarters of the yellow.
#[test]
fn a_soft_masked_image_alone_in_a_masked_form_hides_the_art_of_the_knockout_group_below_it() {
    let faint = [255, 255, 128];
    for clip in ["", CUT] {
        let image = drawn(clip, "I");
        for pixels in [&CMYK, &INK, &RGB, &GRAY] {
            for clear in [Clear::Soft, Clear::SoftAndExplicit] {
                let d = import(&page_with_masked_form(pixels, clear, true, &image)).unwrap();
                let what = format!("{} {clear:?} {clip}", pixels.space);
                assert_colors(&d, YELLOW, faint, &what);
                assert_eq!(masks_in_one(&d), 1, "{what}");
            }
        }
        for (pixels, quarter) in [(&RGB, [191, 191, 64]), (&GRAY, [191, 191, 0])] {
            let d = import(&page_with_masked_form(pixels, Clear::Half, true, &image)).unwrap();
            assert_colors(&d, quarter, faint, &format!("{} {clip}", pixels.space));
        }
    }
}

/// The two masks stay apart outside a knockout group, where the green shows through both, and when the mask of
/// the image is a shape, which leaves the green where it is clear. Beside another object in the form they are
/// one mask, so that the image hides the green in all of its rectangle.
#[test]
fn a_masked_form_keeps_its_mask_apart_from_one_that_its_image_needs() {
    let image = drawn("", "I");
    for pixels in [&CMYK, &INK, &RGB, &GRAY] {
        let d = import(&page_with_masked_form(pixels, Clear::Soft, false, &image)).unwrap();
        // White at 50% on (0, 0.5, 0).
        assert_colors(&d, GREEN, [128, 192, 128], pixels.space);
        assert_eq!(masks_in_one(&d), 0, "{}", pixels.space);

        let d = import(&page_with_masked_form(pixels, Clear::Soft, true, &format!("{image} 0 g 60 40 10 20 re f"))).unwrap();
        let drawn_two = render_artboard(&d);
        // Black at 50% on the yellow.
        for (at, want) in [(5, GREEN), (20, YELLOW), (40, [255, 255, 128]), (65, [128, 128, 0]), (80, GREEN)] {
            assert_rgb(&drawn_two, at, 50, want, 5);
        }
        assert_eq!(masks_in_one(&d), 1, "{}", pixels.space);

        let d = import(&page_with_masked_form(pixels, Clear::Soft, true, &drawn("/S gs", "I"))).unwrap();
        assert_colors(&d, GREEN, [255, 255, 128], pixels.space);
        assert_eq!((masks_in_one(&d), masked_images(&d)), (0, (1, 1)), "{}", pixels.space);
    }
}

/// With alpha as shape, the art of the group shows where the soft mask of an image is clear, whatever the
/// color space and in a clip too. The soft mask still overrides an explicit mask. It stays the opacity mask of
/// the image, at its own resolution, and the image is alone in a group that does not knock out.
#[test]
fn a_soft_mask_that_is_a_shape_leaves_the_art_of_a_knockout_group_below_the_image() {
    for pixels in [&CMYK, &INK, &RGB, &GRAY] {
        for clear in [Clear::Soft, Clear::SoftAndExplicit] {
            for clip in ["", CUT] {
                let d = import(&page(pixels, clear, true, &drawn(&format!("{clip} /S gs"), "I"))).unwrap();
                let what = format!("{} {clear:?} {clip}", pixels.space);
                assert_colors(&d, GREEN, WHITE, &what);
                assert_eq!(masked_images(&d), (1, 1), "{what}");
            }
        }
    }
}

/// With alpha as shape, half of the green square shows where the soft mask is 50%, and none of the yellow
/// page.
#[test]
fn a_half_clear_soft_mask_that_is_a_shape_shows_half_of_the_art_of_a_knockout_group() {
    for (pixels, half) in [(&RGB, [0, 64, 128]), (&GRAY, [0, 64, 0])] {
        for clip in ["", CUT] {
            let d = import(&page(pixels, Clear::Half, true, &drawn(&format!("{clip} /S gs"), "I"))).unwrap();
            assert_colors(&d, half, WHITE, &format!("{} {clip}", pixels.space));
        }
    }
}

/// A gray page with a knockout group that draws `ops`. /F is a knockout group from x = 10 to 90 and y = 40 to
/// 60: a white square at 50% and, in the graphics state `image_state`, a black image whose soft mask is 50%.
/// `flags` are its own ones. /P is a form that draws `in_plain`, and /W one that draws `in_faint`. The graphics
/// state /D has the blend mode Difference. Gives the document, how many objects each knockout group in it
/// holds, outermost first, and whether the import warns that a group with a blend mode was taken apart.
fn mixed_page(ops: &str, in_plain: &str, in_faint: &str, (flags, image_state): (&str, &str)) -> (Document, Vec<usize>, bool) {
    let x = first_extra(1);
    let names = format!("/F {} 0 R /I {} 0 R /P {} 0 R /W {} 0 R", x + 1, x + 2, x + 4, x + 5);
    let states = format!("{STATES} /M << /BM /Multiply >> /D << /BM /Difference >>");
    let form = |flags: &str, content: &str| {
        let dict = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency";
        stream(&format!("{dict} {flags} >> /Resources << /XObject << {names} >> /ExtGState << {states} >> >>"), content)
    };
    let pixel = |entries: &str, sample: &str| {
        let size = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode";
        stream(&format!("{size} {entries}"), sample)
    };
    let extra = [
        form("/K true", ops),
        form(&format!("/K true {flags}"), &format!("q /H gs 1 g 10 40 80 20 re f Q {}", drawn(image_state, "I"))),
        pixel(&format!("/SMask {} 0 R", x + 3), "00>"),
        pixel("", "80>"),
        form("", in_plain),
        form("", in_faint),
    ];
    let extra: Vec<&str> = extra.iter().map(String::as_str).collect();
    let resources = format!("/XObject << /X0 {x} 0 R >>");
    let page = PdfPage { resources, ..PdfPage::new(100.0, 100.0, "0.5 g 0 0 100 100 re f /X0 Do") };
    let report = import_with_report(&pdf_with(&[page], &extra, None), &ImportOptions::default()).unwrap();
    let apart = report.warnings.iter().any(|w| w == crate::import::GROUP_BLENDS_APART);
    let mut groups = vec![];
    report.document.walk(|n| groups.extend(n.children().filter(|_| n.knockout == Knockout::On).map(Vec::len)));
    (report.document, groups, apart)
}

/// A black image whose soft mask is a shape at 50% over a white square at 50%, both in a knockout group with
/// the blend mode Difference in another one. The mode is on what the two make together, a gray at 75%, so
/// the gray page below it is darker (ISO 32000-1, 11.4.6). On each of them alone it would leave the page as
/// it is. Over other art of the outer group they are elements of it, which hide that art, with a warning.
#[test]
fn a_blend_mode_on_a_knockout_group_is_on_the_mix_that_a_mask_as_shape_makes() {
    for (other, held) in [
        ("0 g 90 90 5 5 re f", vec![2, 2]),
        // The black rectangle meets the inner group only outside the outer group's clip.
        ("20 35 70 30 re W n 0 g 10 40 8 20 re f", vec![2, 2]),
        ("0 0.5 0 rg 0 0 100 100 re f", vec![3]),
    ] {
        // Multiply keeps the image black and gives the clip group a blend mode of its own.
        let clipped = (held.len() == 2).then_some(("/I true", "15 35 30 30 re W n 25 42 15 16 re W n /M gs /S gs"));
        for inner in [("", "/S gs"), ("/I true", "/S gs")].into_iter().chain(clipped) {
            let (d, groups, apart) = mixed_page(&format!("{other} /D gs /F Do"), "", "", inner);
            assert_eq!((groups.as_slice(), apart), (held.as_slice(), held.len() == 1), "{other} {inner:?}");
            if !apart {
                assert_rgb(&render_artboard(&d), 30, 50, [64; 3], 5);
            }
        }
    }
}

/// The group of [`mixed_page`] with the blend mode Difference in a form whose objects become elements of the
/// knockout group round it, because one of them, a blue square, shows other art of that group. The mode stays
/// on the mix, unless the group is over an earlier object of the form.
#[test]
fn a_blend_mode_on_a_knockout_group_in_a_form_that_is_taken_apart_is_on_the_mix() {
    let other = "0 g 90 90 5 5 re f";
    let blue = "q /H gs 0 0 1 rg 88 88 6 6 re f Q";
    let green = "q 0 0.5 0 rg 5 35 90 30 re f Q";
    let mixed = "/D gs /F Do";
    let faint = format!("{blue} {mixed}");
    // A clip paints nothing, so the group is over no art in one, nor after one that cuts a square off it.
    let in_clip = format!("{blue} q 5 30 80 40 re W n {mixed} Q");
    let after_clip = format!("{blue} q 5 5 90 90 re W n 0 g 0 80 9 4 re f Q {mixed}");
    for (in_plain, in_faint, held, gray) in [
        // The form at 50% in the plain one halves what the group does to the page.
        ("/H gs /W Do".to_string(), &faint, vec![3, 2], Some(96)),
        ("/H gs /W Do".to_string(), &in_clip, vec![3, 2], Some(96)),
        ("/H gs /W Do".to_string(), &after_clip, vec![4, 2], Some(96)),
        (format!("{green} /H gs /W Do"), &faint, vec![5], None),
        // The two squares show through each other, so the plain form is one object at first.
        (format!("{blue} q /H gs 1 0 0 rg 89 89 3 3 re f Q {mixed}"), &faint, vec![4, 2], Some(64)),
        (format!("{blue} {green} {mixed}"), &faint, vec![5], None),
    ] {
        let (d, groups, apart) = mixed_page(&format!("{other} /P Do"), &in_plain, in_faint, ("", "/S gs"));
        assert_eq!((groups, apart), (held, gray.is_none()), "{in_plain} {in_faint}");
        if let Some(gray) = gray {
            assert_rgb(&render_artboard(&d), 30, 50, [gray; 3], 5);
        }
    }
}

/// `Q` restores what a soft mask is, a later graphics state changes it only if it has the entry, and a form
/// starts with what the content that draws it has set.
#[test]
fn what_a_soft_mask_of_an_image_is_follows_the_graphics_state() {
    let image = drawn("", "I");
    let cases = [
        (format!("q /S gs Q {image}"), "/X0 Do", YELLOW),
        (format!("/S gs /O gs {image}"), "/X0 Do", YELLOW),
        (format!("/S gs /N gs {image}"), "/X0 Do", GREEN),
        (format!("/O gs /S gs {image}"), "/X0 Do", GREEN),
        (image.clone(), "/S gs /X0 Do", GREEN),
        (format!("/O gs {image}"), "/S gs /X0 Do", YELLOW),
        ("/S gs /N Do".to_string(), "/X0 Do", GREEN),
    ];
    for pixels in [&CMYK, &RGB] {
        for (draw, on_page, clear) in &cases {
            let d = import(&page_with(pixels, Clear::Soft, true, draw, on_page)).unwrap();
            assert_colors(&d, *clear, WHITE, &format!("{} {on_page}: {draw}", pixels.space));
        }
    }
}

/// One image drawn twice in a knockout group, with alpha as shape and as opacity, opens as each drawing needs.
#[test]
fn an_image_drawn_with_its_soft_mask_as_shape_and_as_opacity_opens_as_both() {
    let shape = "q /S gs 40 0 0 20 10 70 cm /I Do Q";
    let opacity = drawn("", "I");
    for pixels in [&CMYK, &INK, &RGB, &GRAY] {
        for draw in [format!("{shape} {opacity}"), format!("{opacity} {shape}")] {
            let d = import(&page(pixels, Clear::Soft, true, &draw)).unwrap();
            assert_colors(&d, YELLOW, WHITE, &format!("{} {draw}", pixels.space));
            let drawn = render_artboard(&d);
            assert_rgb(&drawn, 20, 20, GREEN, 5);
            assert_rgb(&drawn, 40, 20, WHITE, 5);
        }
    }
}

/// An RGB or gray image keeps its soft mask in its pixels outside a knockout group and as an opacity mask in
/// one, also when the page draws it in both places and more than once.
#[test]
fn a_soft_masked_image_drawn_in_and_outside_a_knockout_group_opens_as_each_place_needs() {
    let beside = "q 40 0 0 20 55 40 cm /I Do Q";
    for pixels in [&RGB, &GRAY] {
        assert_eq!(masked_images(&import(&page(pixels, Clear::Soft, false, &drawn("", "I"))).unwrap()), (0, 0), "{}", pixels.space);
        let twice = format!("{} {}", drawn("", "I"), drawn("", "I"));
        for on_page in [format!("{beside} /X0 Do {beside}"), format!("/X0 Do {beside} {beside}")] {
            let d = import(&page_with(pixels, Clear::Soft, true, &twice, &on_page)).unwrap();
            assert_eq!(masked_images(&d), (2, 0), "{} {on_page}", pixels.space);
            let drawn = render_artboard(&d);
            for (at, want) in [(20, YELLOW), (40, WHITE), (60, GREEN), (85, WHITE)] {
                assert_rgb(&drawn, at, 50, want, 5);
            }
        }
    }
}

/// The page has two squares and two images with an opacity mask each, six objects. With room for an image and
/// not for its mask, the image is left out, and the import says so.
#[test]
fn the_opacity_masks_of_images_count_toward_the_objects_of_an_import() {
    let file = page(&RGB, Clear::Soft, true, &format!("{} {}", drawn("", "I"), drawn("", "I")));
    for (limit, images) in [(6, 2), (5, 1), (4, 1), (3, 0)] {
        let old = crate::import::TEST_MAX_OBJECTS.replace(limit);
        let r = crate::import::read(&file, &ImportOptions::default());
        crate::import::TEST_MAX_OBJECTS.set(old);
        let r = r.unwrap();
        assert_eq!(masked_images(&r.document), (images, 0), "{limit}");
        let told = |note: &str| r.warnings.iter().any(|w| w == note);
        assert_eq!(told(crate::import::TOO_MANY_OBJECTS), images < 2, "{limit}: {:?}", r.warnings);
        // The two other warnings of the same limit are about art that this file doesn't have.
        assert!(!told(crate::import::CLIPS_LEFT_OUT) && !told(crate::import::MASK_HIDES_BELOW), "{limit}: {:?}", r.warnings);
    }
}

/// A JPEG image stays a JPEG with its soft mask as an opacity mask, which the clip group round it takes. With
/// alpha as shape, the mask stays on the image and the art of the group shows where it is clear. The same
/// holds in a form with a soft mask.
#[test]
fn a_soft_mask_of_a_jpeg_image_in_a_knockout_group_hides_the_art_below_it_unless_it_is_a_shape() {
    use super::jpegimages::{jpeg, pdf_with_content, stream};
    let cases = [
        ("", "", false, 1, YELLOW),
        (CUT, "", false, 0, YELLOW),
        ("", "/S gs", false, 1, GREEN),
        (CUT, "/S gs", false, 1, GREEN),
        ("", "", true, 1, YELLOW),
        (CUT, "", true, 0, YELLOW),
        ("", "/S gs", true, 1, GREEN),
        (CUT, "/S gs", true, 1, GREEN),
    ];
    for (space, components) in [("/DeviceRGB", 3), ("/DeviceGray", 1)] {
        for (clip, state, in_form, masked, clear) in cases {
            // The image is object 5, its soft mask 6, the knockout group 7, the form 8 and its soft mask 9.
            let image = (format!("/Width 8 /Height 8 /ColorSpace {space} /SMask 6 0 R"), jpeg(8, 8, components));
            let mask = stream(
                "/Type /XObject /Subtype /Image /Width 8 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8",
                &[0, 0, 0, 0, 255, 255, 255, 255],
            );
            let resources =
                format!("/Resources << /XObject << /I 5 0 R /F 8 0 R >> /ExtGState << {STATES} /D << /SMask << /S /Luminosity /G 9 0 R >> >> >> >>");
            let form = |group: &str, resources: &str, content: &str| {
                let group = format!("/Group << /S /Transparency {group} >>");
                stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] {group} {resources}"), content.as_bytes())
            };
            let the_image = drawn(&format!("{clip} {state}"), "I");
            let of_group = if in_form { "/D gs /F Do" } else { &the_image };
            let extra = [
                mask,
                form("/K true", &resources, &format!("0 0.5 0 rg 0 0 100 100 re f {of_group}")),
                form("", &resources, &the_image),
                form("/CS /DeviceGray", "", FAINT),
            ];
            let file = pdf_with_content(&[image], &extra, "1 1 0 rg 0 0 300 100 re f /G Do", "", "/G 7 0 R");
            let d = import(&file).unwrap();
            let what = format!("{space} {clip} {state} {in_form}");
            assert_eq!(d.images.values().filter(|blob| blob.mime == "image/jpeg").count(), 1, "{what}");
            // An image whose mask is a shape is alone in a group that does not knock out. In the form with a
            // soft mask that group is the form, and holds the image in its clip group.
            let grouped = usize::from(!state.is_empty() && !(in_form && clip == CUT));
            assert_eq!(masked_images(&d), (masked, grouped), "{what}");
            let drawn = render_artboard(&d);
            for (at, want) in [(5, GREEN), (20, clear), (80, GREEN), (150, YELLOW)] {
                assert_rgb(&drawn, at, 50, want, 5);
            }
        }
    }
}

/// Outside a knockout group the art below shows through every kind of mask, and through an image at 50%:
/// white over (0, 0.5, 0) is (0.5, 0.75, 0.5).
#[test]
fn the_art_below_a_masked_image_outside_a_knockout_group_shows() {
    for pixels in [&CMYK, &INK, &RGB, &GRAY] {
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
fn the_art_below_an_image_whose_mask_is_a_shape_in_a_knockout_group_shows_in_a_saved_pdf() {
    for pixels in [&CMYK, &INK, &RGB, &GRAY] {
        for (clear, state) in [(Clear::ColorKey, ""), (Clear::Explicit, ""), (Clear::Soft, "/S gs")] {
            let d = import(&page(pixels, clear, true, &drawn(state, "I"))).unwrap();
            let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
            assert_colors(&back, GREEN, WHITE, &format!("{} {clear:?}", pixels.space));
        }
    }
}

/// Saved as PDF and opened again, an image with a soft mask still hides the art of its group below it.
#[test]
fn the_art_below_a_soft_masked_image_in_a_knockout_group_stays_hidden_in_a_saved_pdf() {
    for pixels in [&CMYK, &INK, &RGB, &GRAY] {
        for clip in ["", CUT] {
            let d = import(&page(pixels, Clear::Soft, true, &drawn(clip, "I"))).unwrap();
            let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
            assert_colors(&back, YELLOW, WHITE, &format!("{} {clip}", pixels.space));
        }
        // In a form with a soft mask too.
        let d = import(&page_with_masked_form(pixels, Clear::Soft, true, &drawn("", "I"))).unwrap();
        let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
        assert_colors(&back, YELLOW, [255, 255, 128], pixels.space);
    }
}
