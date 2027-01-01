//! Images of a PDF with coarse samples, which are drawn with hard pixels unless the file asks to smooth
//! them (`Interpolate`, ISO 32000-1, 8.9.5.3): in any color space, in the cell of a pattern and in a soft
//! mask, each at the size it is drawn at. Their own masks follow the same rule by their own samples.

use craft_geom::Affine;
use vectorcraft_doc::{Document, ImageBlob, ImageObject, Node, NodeId, NodeKind};
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};

use super::import_fidelity::{from_another_app, stream};
use super::jpegimages::{jpeg, pdf_with_content};
use crate::*;

/// A 100 × 100 pt page drawing `content` with `resources`, and the `extra` objects after it.
fn open(content: &str, resources: &str, extra: &[&str]) -> Document {
    let page = PdfPage { resources: resources.into(), ..PdfPage::new(100.0, 100.0, content) };
    import(&pdf_with(&[page], extra, None)).unwrap()
}

/// An image of `w` × 1 samples `hex` with the dictionary entries `entries`.
fn image(w: usize, entries: &str, hex: &str) -> String {
    stream(&format!("/Type /XObject /Subtype /Image /Width {w} /Height 1 {entries} /Filter /ASCIIHexDecode"), &format!("{hex}>"))
}

/// An inline gray image of 2 × 1 samples over the unit square.
const INLINE: &str = "BI /W 2 /H 1 /CS /G /BPC 8 /F /AHx ID 40C0> EI";

/// Whether an object is drawn with hard pixels, and its opacity mask, when it has one.
type Hard = (bool, Option<bool>);

/// Adds [`Hard`] of `n` and of what is in it to `found`, for the images and the masked objects, in paint order.
fn note_hard(n: &Node, found: &mut Vec<Hard>) {
    n.walk(&mut |n| {
        let mask = n.extras().mask.as_ref().map(|m| m.art.extras().pixelated);
        if matches!(n.kind, NodeKind::Image(_)) || mask.is_some() {
            found.push((n.extras().pixelated, mask));
        }
    });
}

fn hard(d: &Document) -> Vec<Hard> {
    let mut found = vec![];
    d.layers.iter().for_each(|l| note_hard(l, &mut found));
    found
}

/// The same of the art of each pattern swatch of `d`.
fn hard_in_swatches(d: &Document) -> Vec<Vec<Hard>> {
    let art = |p: &vectorcraft_doc::PatternDef| {
        let mut found = vec![];
        p.art.iter().for_each(|n| note_hard(n, &mut found));
        found
    };
    d.patterns.iter().map(art).collect()
}

/// Placements of an image of 2 × 1 samples, and whether these are coarse there: far over 2 points, at 2
/// points, and a quarter turn of that; just under it, and coarse one way only.
const PLACED: &[(&str, bool)] =
    &[("80 0 0 40 10 50", true), ("4 0 0 2 10 10", true), ("0 4 -2 0 30 10", true), ("3.98 0 0 2 50 10", false), ("80 0 0 1.9 10 30", false)];

/// An image in any color space, an image mask and a JPEG, each drawn at the sizes of [`PLACED`]. All but the
/// first drawing take what the first one read.
#[test]
fn a_coarse_image_draws_hard_pixels_unless_it_asks_to_be_smoothed() {
    let x = first_extra(1);
    let content: String = PLACED.iter().map(|(xf, _)| format!("q {xf} cm /Im0 Do Q ")).collect();
    let tint = stream("/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]", "{ dup 3 -1 roll 0 4 1 roll }");
    let spot = "[/Separation /SpotRed /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 1 0] /N 1 >>]";
    let mixed = format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", x + 1);
    for (entry, smooth) in [("", false), ("/Interpolate false", false), ("/Interpolate true", true)] {
        let want: Vec<Hard> = PLACED.iter().map(|(_, coarse)| (*coarse && !smooth, None)).collect();
        for (space, samples) in [
            ("/DeviceRGB", "C0000000C000"),
            ("/DeviceGray", "40C0"),
            ("/DeviceCMYK", "C000000000C00000"),
            (spot, "40C0"),
            (mixed.as_str(), "4080C020"),
        ] {
            let picture = image(2, &format!("/ColorSpace {space} /BitsPerComponent 8 {entry}"), samples);
            let d = open(&content, &format!("/XObject << /Im0 {x} 0 R >>"), &[&picture, &tint]);
            assert_eq!(hard(&d), want, "{space} {entry}");
        }
        let stencil = image(2, &format!("/ImageMask true /BitsPerComponent 1 {entry}"), "40");
        let d = open(&content, &format!("/XObject << /Im0 {x} 0 R >>"), &[&stencil]);
        assert_eq!(hard(&d), want, "an image mask {entry}");
        let dict = format!("/Width 2 /Height 1 /ColorSpace /DeviceRGB {entry}");
        let d = import(&pdf_with_content(&[(dict, jpeg(2, 1, 3))], &[], &content, "", "")).unwrap();
        assert_eq!(hard(&d), want, "a JPEG {entry}");
    }
}

/// An inline image asks with `I`. An image mask that a gradient paints is the opacity mask of the gradient's
/// area, and that mask has its pixels.
#[test]
fn an_inline_image_and_an_image_mask_under_a_gradient_follow_their_own_entry() {
    let gradient = "/Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Extend [true true] \
                    /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >> >>";
    for (entry, hard_pixels) in [("", true), ("/I false", true), ("/I true", false)] {
        let inline = |entries: &str, hex: &str| format!("q 80 0 0 40 10 50 cm BI /W 2 /H 1 {entries} {entry} /F /AHx ID {hex}> EI Q ");
        let stencil = inline("/IM true /BPC 1", "40");
        let d = open(&format!("{} {stencil} /Pattern cs /P0 scn {stencil}", inline("/CS /G /BPC 8", "40C0")), gradient, &[]);
        assert_eq!(hard(&d), [(hard_pixels, None), (hard_pixels, None), (false, Some(hard_pixels))], "{entry}");
    }
}

/// An image and its soft or explicit mask are each smoothed by their own entry. The mask of a CMYK image is
/// its opacity mask. An RGB image keeps its transparent pixels in itself, unless only one of the two has hard
/// pixels.
#[test]
fn an_image_and_its_mask_are_each_smoothed_by_their_own_entry() {
    let x = first_extra(1);
    let entry = |hard_pixels: bool| if hard_pixels { "" } else { "/Interpolate true" };
    for (of_image, of_mask) in [(true, true), (true, false), (false, true), (false, false)] {
        let soft = image(2, &format!("/ColorSpace /DeviceGray /BitsPerComponent 8 {}", entry(of_mask)), "FF40");
        let explicit = image(2, &format!("/ImageMask true /BitsPerComponent 1 {}", entry(of_mask)), "40");
        for (key, mask) in [("SMask", &soft), ("Mask", &explicit)] {
            for (space, samples) in [("DeviceRGB", "C0C0C0".repeat(2)), ("DeviceCMYK", "C0C0C0C0".repeat(2))] {
                let entries = format!("/ColorSpace /{space} /BitsPerComponent 8 /{key} {} 0 R {}", x + 1, entry(of_image));
                let d = open("q 80 0 0 40 10 50 cm /Im0 Do Q", &format!("/XObject << /Im0 {x} 0 R >>"), &[&image(2, &entries, &samples), mask]);
                let apart = space == "DeviceCMYK" || of_image != of_mask;
                let what = format!("{space} {key}, image {of_image}, mask {of_mask}");
                assert_eq!(hard(&d), [(of_image, apart.then_some(of_mask))], "{what}");
                assert_eq!(d.images.len(), 1 + usize::from(apart), "{what}: the mask is an image of its own, or in the image");
            }
        }
    }
}

/// A mask that is finer than its image, or coarser with hard pixels, is the image's opacity mask at its own
/// resolution, over the same area, with the pixels that its own samples give it.
#[test]
fn a_mask_finer_or_coarser_than_its_image_keeps_its_own_samples() {
    let x = first_extra(1);
    // Over 80 points: two samples cut out by a mask of 80, of which the first 30 show, and eight samples of which
    // a mask of two shows one half.
    let fine: Vec<u8> = (0..80).map(|i| if i < 30 { 255 } else { 0 }).collect();
    for (samples, alpha, hard_mask) in [(2, fine, false), (8, vec![255, 0], true)] {
        let hex: String = alpha.iter().map(|v| format!("{v:02X}")).collect();
        let mask = image(alpha.len(), "/ColorSpace /DeviceGray /BitsPerComponent 8", &hex);
        for (space, channels) in [("DeviceRGB", 3), ("DeviceGray", 1), ("DeviceCMYK", 4)] {
            for in_data in ["", "/SMaskInData 1"] {
                let what = format!("{space}, {samples} samples and {} in the mask {in_data}", alpha.len());
                let entries = format!("/ColorSpace /{space} /BitsPerComponent 8 /SMask {} 0 R {in_data}", x + 1);
                let picture = image(samples, &entries, &"C0".repeat(samples * channels));
                // The second drawing takes what the first one read.
                let content = "q 80 0 0 40 10 50 cm /Im0 Do Q q 80 0 0 40 10 5 cm /Im0 Do Q";
                let d = open(content, &format!("/XObject << /Im0 {x} 0 R >>"), &[&picture, &mask]);
                assert_eq!(hard(&d), [(true, Some(hard_mask)); 2], "{what}");
                d.walk(|n| {
                    let Some(mask) = &n.extras().mask else { return };
                    let NodeKind::Image(im) = &mask.art.kind else { panic!("{what}: {:?}", mask.art) };
                    assert_eq!(craft_image_codecs::decode(&d.images[&im.key].bytes).unwrap().into_data(), alpha, "{what}");
                    let [a, b] = [n, &mask.art].map(|n| n.geometric_bounds().unwrap());
                    assert!(super::close(a, b, 1e-6), "{what}: {a:?} and {b:?}");
                });
            }
        }
    }
}

/// A smoothed mask that is coarser than its smoothed RGB image goes into the pixels of the image.
#[test]
fn a_smooth_mask_coarser_than_its_image_goes_into_its_pixels() {
    let x = first_extra(1);
    let mask = image(2, "/ColorSpace /DeviceGray /BitsPerComponent 8 /Interpolate true", "FF00");
    let picture = image(8, &format!("/ColorSpace /DeviceRGB /BitsPerComponent 8 /Interpolate true /SMask {} 0 R", x + 1), &"C0".repeat(24));
    let d = open("q 80 0 0 40 10 50 cm /Im0 Do Q", &format!("/XObject << /Im0 {x} 0 R >>"), &[&picture, &mask]);
    assert_eq!(hard(&d), [(false, None)]);
    assert_eq!(d.images.len(), 1);
}

/// An image in the cell of a tiling pattern is as coarse as the pattern draws it, so a pattern drawn at two
/// sizes has two swatches where its image is coarse at one of them only. So has one whose cell draws
/// through a soft mask of an image.
#[test]
fn an_image_in_a_pattern_cell_is_as_coarse_as_the_pattern_draws_it() {
    let x = first_extra(1);
    let swatches = |cell: &str, scales: &[u32]| {
        let resources = format!("/ExtGState << /Soft << /SMask << /S /Luminosity /G {} 0 R >> >> >>", x + 2);
        let objects = [
            stream(&format!("/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 /Resources << {resources} >>"), cell),
            // A pattern used in a form is placed by the matrix that the form is drawn under.
            stream(
                &format!("/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /Pattern << /P0 {x} 0 R >> >>"),
                "/Pattern cs /P0 scn 0 0 1 1 re f",
            ),
            stream("/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Group << /S /Transparency /CS /DeviceGray >>", INLINE),
        ];
        let content: String = scales.iter().map(|k| format!("q {k} 0 0 {k} 0 0 cm /X0 Do Q ")).collect();
        let d = open(&content, &format!("/XObject << /X0 {} 0 R >>", x + 1), &objects.each_ref().map(String::as_str));
        hard_in_swatches(&d)
    };
    for (cell, mask) in [(INLINE, false), ("/Soft gs 0 0 1 1 re f", true)] {
        let of = |hard_pixels: bool| vec![if mask { (false, Some(hard_pixels)) } else { (hard_pixels, None) }];
        // The image's 2 samples are half a cell wide each, and a cell high: coarse from a scale of 4.
        assert_eq!(swatches(cell, &[1, 3, 1]), [of(false)], "{cell}: fine at both sizes");
        assert_eq!(swatches(cell, &[4, 100, 4]), [of(true)], "{cell}: coarse at both sizes");
        assert_eq!(swatches(cell, &[3, 100, 3, 100]), [of(false), of(true)], "{cell}");
        assert_eq!(swatches(cell, &[100, 3]), [of(true), of(false)], "{cell}");
    }
    // More images of different sizes than are kept apart by size.
    let many: String = (30..100).map(|width| format!("q 0.{width} 0 0 1 0 0 cm {INLINE} Q ")).collect();
    let of = |hard_pixels: bool| vec![(hard_pixels, None); 70];
    assert_eq!(swatches(&many, &[50, 100, 200]), [of(true)], "70 images, coarse at each size");
    assert_eq!(swatches(&many, &[1, 100, 2, 200]), [of(false), of(true)], "70 images, coarse at two of the sizes");
}

/// The size of an image in the cell of a pattern that the cell of another one is painted with counts
/// through both, and a use of the outer one at another size reads the inner one again.
#[test]
fn an_image_in_a_pattern_in_a_pattern_is_as_coarse_as_both_draw_it() {
    let x = first_extra(1);
    let objects = [
        stream("/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 /Resources << >>", INLINE),
        stream(
            &format!("/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 2 2] /XStep 2 /YStep 2 /Resources << /Pattern << /P0 {x} 0 R >> >>"),
            "/Pattern cs /P0 scn 0 0 2 2 re f",
        ),
        stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 2 2] /Resources << /Pattern << /P1 {} 0 R >> >>", x + 1),
            "/Pattern cs /P1 scn 0 0 2 2 re f",
        ),
    ];
    let content = "/X0 Do q 40 0 0 40 0 0 cm /X0 Do Q /X0 Do";
    let d = open(content, &format!("/XObject << /X0 {} 0 R >>", x + 2), &objects.each_ref().map(String::as_str));
    // Each inner swatch, then the outer one that it paints.
    assert_eq!(hard_in_swatches(&d), [vec![(false, None)], vec![], vec![(true, None)], vec![]]);
}

/// The images that this app writes open as they were: a smooth one asks to be smoothed, and one with hard
/// pixels does not. No image of a PDF/A file can ask (ISO 19005-2, 6.2.8), so those this app wrote stay
/// smooth.
#[test]
fn images_written_here_open_as_smooth_or_as_hard_as_they_were() {
    let mut d = super::doc(200.0, 200.0);
    d.images.insert("img1".into(), ImageBlob::new("image/png", super::tiny_png()));
    for (pixelated, y) in [(false, 30.0), (true, 90.0)] {
        let xf = Affine::translate((20.0, y)) * Affine::scale(10.0);
        let im = ImageObject { key: "img1".into(), width: 4, height: 2, xf, link: None, placement: Default::default(), pixels: None };
        let mut n = Node::new(NodeId(0), NodeKind::Image(Box::new(im)));
        n.extras_mut().pixelated = pixelated;
        super::add(&mut d, n);
    }
    let written = |standard: Standard| {
        let mut o = PdfOptions::uncompressed();
        (o.settings.standard, o.settings.compatibility) = (standard, standard.version());
        export(&d, &o).unwrap()
    };
    let opened = |pdf: &[u8]| hard(&import(pdf).unwrap());
    assert_eq!(opened(&written(Standard::None)), [(false, None), (true, None)]);
    let archive = written(Standard::PdfA2b);
    assert_eq!(opened(&archive), [(false, None); 2], "PDF/A");
    assert_eq!(opened(&from_another_app(archive)), [(true, None); 2], "PDF/A of another app");
}
