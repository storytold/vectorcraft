//! Transfer functions (`settransfer` and `setcolortransfer`, PLRM 3rd ed., §7.3): an image goes through
//! those a program sets for it, and all other art keeps the colors the program sets.

use craft_geom::{Affine, Rect};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Document, Node, NodeKind};

use super::graphics::{GState, Out, TRANSFER_UNREAD};
use super::interp::Interp;
use super::obj::{Op, PsError};
use super::tests::{all, check, fill, objects, read};
use super::tests_generators::pixel;
use super::tests_images::{blob, first_image, gray_samples, inks, pixels};
use super::tests_strings::after;

/// A 4 × 1 gray image of the samples `data`, in hexadecimal.
fn gray_image(data: &str) -> String {
    gray_image_from(&format!("<{data}>"))
}

/// A 4 × 1 gray image that reads its samples from `source`.
fn gray_image_from(source: &str) -> String {
    format!("gsave 40 10 scale 4 1 8 [4 0 0 -1 0 1] {source} image grestore ")
}

/// The samples of the gray images here, in hexadecimal and as bytes, and the bytes inverted.
const DATA: &str = "0040bfff";
const SAMPLES: [u8; 4] = [0, 0x40, 0xbf, 0xff];
const INVERTED: [u8; 4] = [0xff, 0xbf, 0x40, 0];

/// An axial shading from red to blue along `axis`, which paints nothing past its ends.
fn shading(axis: &str) -> String {
    format!(
        "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [{axis}] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >>"
    )
}

/// Sets the color to a pattern of `shading`.
fn pattern(shading: &str) -> String {
    format!("<< /PatternType 2 /Shading {shading} >> matrix makepattern setpattern")
}

/// A mesh shading of a triangle with the corners `a`, `b` and `c`.
fn triangle([a, b, c]: [&str; 3]) -> String {
    format!("<< /ShadingType 4 /ColorSpace /DeviceGray /DataSource [0 {a} 0 0 {b} 1 0 {c} 0] >>")
}

/// A mesh shading of 4098 triangles, which is left out with a warning: it has more than are read.
const LARGE_MESH: &str = "<< /ShadingType 5 /ColorSpace /DeviceGray /VerticesPerRow 2 /BitsPerCoordinate 8 /BitsPerComponent 8 \
     /Decode [0 1 0 1 0 1] /DataSource 12300 string >>";

/// Paints an image mask, 80 points wide and 10 high from the origin, in a pattern of [`LARGE_MESH`].
fn large_mesh_mask() -> String {
    format!("<< /PatternType 2 /Shading {LARGE_MESH} >> matrix makepattern setpattern 80 10 scale 8 1 true [8 0 0 1 0 0] <f0> imagemask")
}

/// The dictionary of a 2 × 1 image with the samples `data`, in hexadecimal, of `bits` bits each.
fn image_dict(bits: u32, data: &str) -> String {
    image_dict_from(bits, &format!("<{data}>"))
}

/// The dictionary of a 2 × 1 image that reads samples of `bits` bits each from `source`.
fn image_dict_from(bits: u32, source: &str) -> String {
    format!("<< /ImageType 1 /Width 2 /Height 1 /BitsPerComponent {bits} /Decode [0 1] /ImageMatrix [2 0 0 -1 0 1] /DataSource {source} >>")
}

/// The gray of each pixel of the last image in `r`, which is 4 × 1.
fn grays(r: &crate::Imported) -> [u8; 4] {
    let image = all(&r.document).into_iter().rfind(|n| matches!(n.kind, NodeKind::Image(_))).expect("an image");
    image_grays(r, &image)
}

/// The opaque gray samples of a 4 × 1 image.
fn image_grays(r: &crate::Imported, image: &Node) -> [u8; 4] {
    let rgba = craft_image_codecs::decode(&blob(r, image).bytes).expect("its pixels").to_rgba8();
    let (pixels, _) = rgba.as_chunks::<4>();
    std::array::from_fn(|x| {
        let [red, green, blue, alpha] = pixels[x];
        assert_eq!([green, blue, alpha], [red, red, 255], "pixel {x} is an opaque gray");
        red
    })
}

/// A gray image goes through the function of gray that is in force where it is drawn: arithmetic, a
/// table, or a function made of a new one and the one before it, as `settransfer` describes.
#[test]
fn a_gray_image_goes_through_the_transfer_function_in_force() {
    for (set, want) in [
        ("", SAMPLES),
        ("{1 exch sub} settransfer", INVERTED),
        ("{pop 0} {pop 0} {pop 0} {1 exch sub} setcolortransfer", INVERTED),
        ("/tones <ff804000> def {3 mul round cvi tones exch get 255 div} settransfer", [0xff, 0x80, 0x40, 0]),
        // The new function first, then the one before it: 0.6 of what the image shows inverted.
        ("{0.6 mul} settransfer [{1 exch sub} /exec load currenttransfer /exec load] cvx settransfer", [153, 115, 38, 0]),
        ("gsave {1 exch sub} settransfer grestore", SAMPLES),
    ] {
        let r = read(&format!("{set} {}", gray_image(DATA)));
        assert!(r.warnings.is_empty(), "{set}: {:?}", r.warnings);
        assert_eq!(grays(&r), want, "{set}");
    }
}

/// Each component of an image has a function of its own. Those of inks take and give the light that the ink
/// leaves, so none of it is 1. The colors of an indexed image go through the functions of their components.
#[test]
fn each_component_of_an_image_goes_through_its_own_function() {
    let set = "{} {pop 1} {0.2 mul} {1 exch sub} setcolortransfer 20 10 scale";
    let r = read(&format!("{set} 2 1 8 [2 0 0 -1 0 1] <8080ff 000000> false 3 colorimage"));
    assert_eq!(pixels(&r, 2, 1), [[0x80, 0xff, 51, 255], [0, 0xff, 0, 255]]);
    let r = read(&format!("{set} [/Indexed /DeviceRGB 1 <8080ff000000>] setcolorspace {} image", image_dict(1, "40")));
    assert_eq!(pixels(&r, 2, 1), [[0x80, 0xff, 51, 255], [0, 0xff, 0, 255]]);
    let r = read(&format!("{set} 2 1 8 [2 0 0 -1 0 1] <80800040 00000000> false 4 colorimage"));
    assert_eq!(inks(&r).data, [0x80, 0, 204, 0xbf, 0, 0, 204, 0xff]);

    // A gray image tinted on a device with four inks: each of them takes the gray samples, through a function
    // that gives its share of the tint where the image is black.
    let tint = "{1 exch sub} {0.4 mul 1 exch sub} {pop 1} {pop 1} setcolortransfer";
    let r = read(&format!("{tint} 20 10 scale 2 1 8 [2 0 0 -1 0 1] <00ff> <00ff> <00ff> <00ff> true 4 colorimage"));
    assert_eq!(inks(&r).data, [255, 102, 0, 0, 0, 0, 0, 0]);
}

/// The numbers of 8-bit RGB samples stay as they are in any working RGB space. Those that the functions give
/// are in the same space, so a function that changes nothing, or that fails, leaves the samples.
#[test]
fn rgb_samples_go_through_the_functions_in_their_own_space() {
    use vectorcraft_color::cms::{self, DISPLAY_P3};

    let shown = |set: &str| {
        let r = read(&format!("{set} 10 10 scale 1 1 8 [1 0 0 -1 0 1] <339966> false 3 colorimage"));
        pixel(&r.document, 0, 0)
    };
    cms::with_active(cms::for_document(Some(DISPLAY_P3), None), || {
        assert_ne!(Color::rgb(0.2, 0.6, 0.4).to_rgba8(1.0), [0x33, 0x99, 0x66, 255], "sRGB has other numbers for the color");
        for (set, want) in [
            ("", [0x33, 0x99, 0x66, 255]),
            ("{0 add} settransfer", [0x33, 0x99, 0x66, 255]),
            ("{pop} settransfer", [0x33, 0x99, 0x66, 255]),
            ("{1 exch sub} settransfer", [0xcc, 0x66, 0x99, 255]),
        ] {
            assert_eq!(shown(set), want, "{set}");
        }
    });
}

/// Only a halftone dictionary has functions for spot inks, so the tints of one stay. Those of a process ink
/// go through the function of that ink.
#[test]
fn the_tints_of_a_spot_ink_go_through_no_function() {
    for (ink, want) in [("(Spot Red) cvn", [0xff, 0xbf]), ("/Black", [0, 0x40])] {
        let r = read(&format!(
            "{{1 exch sub}} settransfer [/Separation {ink} /DeviceCMYK {{0 0 0 4 -1 roll}}] setcolorspace 20 10 scale {} image",
            image_dict(8, "0040")
        ));
        assert_eq!(gray_samples(&r, &first_image(&r)), want, "{ink}");
    }
}

/// The mask of an image goes through no function, and neither do the samples of an image mask.
#[test]
fn masks_go_through_no_function() {
    let r = read(&format!(
        "{{1 exch sub}} settransfer 20 10 scale << /ImageType 3 /InterleaveType 3 /DataDict {} /MaskDict {} >> image",
        image_dict(8, "0040"),
        image_dict(1, "40")
    ));
    assert_eq!(pixels(&r, 2, 1), [[255, 255, 255, 255], [0xbf, 0xbf, 0xbf, 0]]);
    let r = read("{1 exch sub} settransfer 80 10 scale 8 1 true [8 0 0 1 0 0] <f0> imagemask");
    assert_eq!(gray_samples(&r, &first_image(&r)), [0, 0, 0, 0, 255, 255, 255, 255]);
}

/// A file can set functions for its whole page, for the press it was made for or to print as a negative. Its
/// images keep their colors then, as its other art does: when the first art that the functions paint isn't
/// an image. `erasepage` paints the whole page, whatever the clip is. A mesh that is left out because it is
/// too large or reaches too far counts as painted, and so does a patch where it paints past its edges.
#[test]
fn an_image_keeps_its_colors_under_the_functions_of_the_page() {
    let negative = "{1 exch sub} settransfer 1 0 0 setrgbcolor";
    // Its corners are 0 0, 0 100, 50 50 and 100 0, and all its edges bend to 50 50. It paints up to 56 56.
    let patch = "<< /ShadingType 6 /ColorSpace /DeviceGray \
                 /DataSource [0 0 0 50 50 50 50 0 100 50 50 50 50 50 50 50 50 50 50 100 0 50 50 50 50 0 1 0 1] >>";
    for first in [
        "0 0 5 5 rectfill",
        "gsave 0 0 5 5 rectfill grestore",
        "0 0 moveto 5 5 lineto stroke",
        "/Helvetica findfont 9 scalefont setfont 0 0 moveto (a) show",
        &format!("{} shfill", shading("0 0 9 0")),
        &format!("{} shfill", triangle(["0 0", "10 0", "0 10"])),
        &format!("gsave 53 53 1 1 rectclip {patch} shfill grestore"),
        &format!("{} shfill", triangle(["0 0", "1e172 1e172", "2e172 3e172"])),
        "gsave 80 10 scale 8 1 true [8 0 0 1 0 0] <f0> imagemask grestore",
        "erasepage",
        "gsave newpath clip erasepage grestore",
        "gsave 900 900 10 10 rectclip erasepage grestore",
        &format!("{LARGE_MESH} shfill"),
        &format!("gsave {} grestore", large_mesh_mask()),
    ] {
        let r = read(&format!("{negative} {first} {}", gray_image(DATA)));
        assert_eq!(grays(&r), SAMPLES, "{first}");
    }
    // Functions set for one image under them are its own.
    let r = read(&format!("{{}} settransfer 0 0 5 5 rectfill gsave {negative} {} grestore", gray_image(DATA)));
    assert_eq!(grays(&r), INVERTED);
}

/// The procedures that an image reads its data from, and its mask's, run before the image paints, so what they
/// paint comes before it.
#[test]
fn art_that_the_data_of_an_image_paints_comes_before_the_image() {
    let gives = |data: &str| format!("{{<{data}>}}");
    let paints = |data: &str| format!("{{gsave 0 0 5 5 rectfill grestore <{data}>}}");
    let negative = "{1 exch sub} settransfer";
    for (source, want) in [(gives(DATA), INVERTED), (paints(DATA), SAMPLES)] {
        let r = read(&format!("{negative} {}", gray_image_from(&source)));
        assert_eq!(grays(&r), want, "{source}: {:?}", r.warnings);
    }

    // The data of an image with a mask: by sample and by row, the mask's first, and from sources of their own.
    let inverted = [[255, 255, 255, 255], [0xbf, 0xbf, 0xbf, 255]];
    let as_stored = [[0, 0, 0, 255], [0x40, 0x40, 0x40, 255]];
    for (interleave, image, mask, want) in [
        (1, gives("00000040"), gives("00"), inverted),
        (1, paints("00000040"), gives("00"), as_stored),
        (2, gives("000040"), gives("00"), inverted),
        (2, paints("000040"), gives("00"), as_stored),
        (3, gives("0040"), gives("00"), inverted),
        (3, paints("0040"), gives("00"), as_stored),
        (3, gives("0040"), paints("00"), as_stored),
    ] {
        let r = read(&format!(
            "{negative} 20 10 scale << /ImageType 3 /InterleaveType {interleave} /DataDict {} /MaskDict {} >> image",
            image_dict_from(8, &image),
            image_dict_from(1, &mask)
        ));
        assert_eq!(pixels(&r, 2, 1), want, "InterleaveType {interleave}, {image}, {mask}");
    }
}

/// An image, or an image mask in any paint, is art only where a clip shows pixels that it paints. Its clear
/// pixels are none.
#[test]
fn the_clear_pixels_of_an_image_are_not_the_first_art_under_the_functions() {
    let mesh = triangle(["0 0", "80 0", "0 10"]);
    // The left half of each of these masks paints, 40 points wide.
    for paint in [String::new(), pattern(&shading("0 0 80 0")), pattern(&mesh), pattern(LARGE_MESH)] {
        for (left, want) in [(30, SAMPLES), (50, INVERTED)] {
            let mask = format!("gsave {left} 0 10 10 rectclip {paint} 80 10 scale 8 1 true [8 0 0 1 0 0] <f0> imagemask grestore");
            let r = read(&format!("{{1 exch sub}} settransfer {mask} {}", gray_image(DATA)));
            assert_eq!(grays(&r), want, "{mask}: {:?}", r.warnings);
        }
    }
    // The right half of each of these images is clear: by its color, by a mask, and by a mask that is finer.
    let masked = |mask: &str| format!("<< /ImageType 3 /InterleaveType 3 /DataDict {} /MaskDict {mask} >>", image_dict(8, "0040"));
    for image in [
        image_dict(8, "0040").replace("/ImageType 1", "/ImageType 4 /MaskColor [64 64]"),
        masked(&image_dict(1, "40")),
        masked(&image_dict(1, "30").replace("/Width 2", "/Width 4").replace("[2 0 0", "[4 0 0")),
    ] {
        for (left, want) in [(0, INVERTED), (10, SAMPLES)] {
            let drawn = format!("gsave {left} 0 10 10 rectclip 20 10 scale {image} image grestore 0 0 5 5 rectfill");
            let r = read(&format!("{{1 exch sub}} settransfer {drawn} {}", gray_image(DATA)));
            assert_eq!(grays(&r), want, "{drawn}: {:?}", r.warnings);
        }
    }
}

/// A shading is art only where it paints what a mask or the clips show of it. The bounds of a strip across the
/// page and of a triangle hold more than they paint.
#[test]
fn a_shading_is_the_first_art_only_where_it_paints_what_shows() {
    for painted in [shading("30 30 50 50"), triangle(["80 0", "80 80", "0 80"])] {
        // Both paint in the square of 10 points at 40 40, and neither does in the one at the origin.
        for (corner, mask, want) in [(0, "8000000000000000", INVERTED), (40, "0000000008000000", SAMPLES)] {
            let clips = format!("{corner} {corner} 10 10 rectclip 0 0 80 80 rectclip");
            for art in [
                format!("{} 80 80 scale 8 8 true [8 0 0 8 0 0] <{mask}> imagemask", pattern(&painted)),
                format!("{clips} {} 0 0 80 80 rectfill", pattern(&painted)),
                format!("{clips} {painted} shfill"),
            ] {
                let r = read(&format!("{{1 exch sub}} settransfer gsave {art} grestore {}", gray_image(DATA)));
                assert_eq!(grays(&r), want, "{art}: {:?}", r.warnings);
            }
        }
    }
}

/// A mesh in an image mask is art only where the mask paints. The bounds of a mask that stands on a corner hold more.
#[test]
fn a_mesh_in_a_turned_mask_is_the_first_art_only_where_the_mask_paints() {
    // One covers the whole mask, one reaches too far to be measured, and one has too many triangles to be read.
    for mesh in [&*triangle(["0 0", "200 0", "0 200"]), &*triangle(["0 0", "1e172 1e172", "2e172 3e172"]), LARGE_MESH] {
        // All of the mask paints, or its left half. Both squares lie in the bounds of either.
        for bits in ["ff", "f0"] {
            for (square, want) in [("15 0 8 8", INVERTED), ("36 4 8 8", SAMPLES)] {
                let turned = "40 0 translate 45 rotate 40 40 scale";
                let art = format!("{square} rectclip {} {turned} 8 1 true [8 0 0 1 0 0] <{bits}> imagemask", pattern(mesh));
                let r = read(&format!("{{1 exch sub}} settransfer gsave {art} grestore {}", gray_image(DATA)));
                assert_eq!(grays(&r), want, "{art}: {:?}", r.warnings);
            }
        }
    }
}

/// A fill and a clip close an open path with a straight line, which bounds what they paint or show as the lines of
/// the path do.
#[test]
fn an_open_path_paints_and_clips_up_to_the_line_that_closes_it() {
    // The upper right and the upper left half of a square, each open along its diagonal.
    let right = "0 60 moveto 60 60 lineto 60 0 lineto";
    let left = "0 0 moveto 0 60 lineto 60 60 lineto";
    for (half, square, want) in [
        // The diagonal alone goes through this square. Its center is beside the half.
        (right, "20 20 16 16", SAMPLES),
        // No line goes through these: one lies inside its half, and the other one beside it.
        (right, "40 40 10 10", SAMPLES),
        (left, "40 10 10 10", INVERTED),
    ] {
        for art in [format!("{square} rectclip {half} fill"), format!("{half} clip newpath {square} rectfill")] {
            let r = read(&format!("{{1 exch sub}} settransfer gsave {art} grestore {}", gray_image(DATA)));
            assert_eq!(grays(&r), want, "{art}: {:?}", r.warnings);
        }
    }
}

/// What paints nothing isn't the first art that the functions paint: an image in the ink None or with clear
/// pixels alone, an image mask without a bit that paints, a gradient that ends before the art or outside the
/// clip, a fill, a mesh or a clip without an area, a mesh without a finite point, a line without length that has
/// butt caps, a line in a gap of its dashes, art outside the clip, also where their bounds overlap, or art on the
/// null device.
#[test]
fn what_paints_nothing_is_not_the_first_art_under_the_functions() {
    let past = shading("500 0 600 0");
    let from_30 = shading("30 0 60 0");
    let to_20 = "0 0 20 10 rectclip";
    let clear = image_dict(8, "0040").replace("/ImageType 1", "/ImageType 4 /MaskColor [0 255]");
    let clip = "50 50 10 10 rectclip";
    let mesh = triangle(["0 0", "10 0", "0 10"]);
    let line = "0 0 moveto 10 10 lineto";
    let twice = "2 {0 0 moveto 5 0 lineto 5 5 lineto 0 5 lineto closepath} repeat";
    let dot = "5 5 moveto 5 5 lineto stroke";
    let dashed = "0 5 moveto 50 5 lineto stroke";
    // The upper right half of a square, and a square that stands on a corner.
    let half = "0 60 moveto 60 60 lineto 60 0 lineto closepath";
    let diamond = "40 0 translate 45 rotate";
    let in_corner = "15 0 8 8 rectclip";
    // No number holds the length of its domain, so none of its points is finite.
    let endless = "<< /ShadingType 1 /ColorSpace /DeviceGray /Domain [-1e308 1e308 0 1] \
                   /Function << /FunctionType 2 /Domain [0 1] /N 1 >> >>";
    for (first, want) in [
        (format!("{line} fill"), INVERTED),
        ("gsave 45 rotate 0 0 10 0 rectfill grestore".into(), INVERTED),
        // The square covers nothing by the even-odd rule.
        (format!("{twice} eofill"), INVERTED),
        (format!("{twice} fill"), SAMPLES),
        // A path of more than 20 elements isn't measured.
        ("0 0 moveto 1 1 19 {dup lineto} for fill".into(), INVERTED),
        ("0 0 moveto 1 1 20 {dup lineto} for fill".into(), SAMPLES),
        (format!("gsave {} {line} fill grestore", pattern(&mesh)), INVERTED),
        // The corners of the second one are rounded off the line.
        (format!("{} shfill", triangle(["0 100", "8 92", "4 96"])), INVERTED),
        (format!("{} shfill", triangle(["0 0", "10 10", "5 5"])), INVERTED),
        (format!("gsave 45 rotate {endless} shfill grestore"), INVERTED),
        (format!("gsave {line} clip newpath 0 0 5 5 rectfill grestore"), INVERTED),
        (dot.into(), INVERTED),
        (format!("gsave 1 setlinecap {dot} grestore"), SAMPLES),
        (format!("gsave [10 90] 10 setdash {dashed} grestore"), INVERTED),
        (format!("gsave [10 90] 5 setdash {dashed} grestore"), SAMPLES),
        (format!("gsave 2 1 scale [10 90] 10 setdash {dashed} grestore"), INVERTED),
        // Each of these has the clip within its bounds.
        (format!("gsave {half} clip newpath 0 0 20 20 rectfill grestore"), INVERTED),
        (format!("gsave {half} clip newpath 30 30 20 20 rectfill grestore"), SAMPLES),
        (format!("gsave 0 0 20 20 rectclip {half} fill grestore"), INVERTED),
        (format!("gsave 30 30 20 20 rectclip {half} fill grestore"), SAMPLES),
        // A fill closes what is drawn after a `closepath`: only the closing side crosses the clip.
        ("gsave 20 10 20 20 rectclip 0 0 moveto closepath 0 60 lineto 60 60 lineto fill grestore".into(), SAMPLES),
        ("gsave 20 10 20 20 rectclip 0 0 moveto closepath 0 60 lineto 60 60 lineto closepath fill grestore".into(), SAMPLES),
        ("gsave 30 0 20 20 rectclip 0 0 moveto closepath 0 60 lineto 60 60 lineto fill grestore".into(), INVERTED),
        ("gsave 0 30 20 20 rectclip 0 0 moveto 60 60 lineto stroke grestore".into(), INVERTED),
        ("gsave 30 30 20 20 rectclip 0 0 moveto 60 60 lineto stroke grestore".into(), SAMPLES),
        (format!("gsave {in_corner} {diamond} {} grestore 0 0 5 5 rectfill", gray_image(DATA)), SAMPLES),
        (format!("gsave 40 2 8 8 rectclip {diamond} {} grestore 0 0 5 5 rectfill", gray_image(DATA)), INVERTED),
        (format!("gsave {in_corner} {diamond} 40 40 scale 8 1 true [8 0 0 1 0 0] <ff> imagemask grestore"), INVERTED),
        (
            format!("gsave [/Separation /None /DeviceCMYK {{dup dup dup}}] setcolorspace {} image grestore 0 0 5 5 rectfill", image_dict(8, "0040")),
            SAMPLES,
        ),
        (format!("gsave 20 10 scale {clear} image grestore 0 0 5 5 rectfill"), SAMPLES),
        ("gsave 80 10 scale 8 1 true [8 0 0 1 0 0] <00> imagemask grestore".into(), INVERTED),
        (format!("{past} shfill"), INVERTED),
        (format!("gsave << /PatternType 2 /Shading {past} >> matrix makepattern setpattern 0 0 5 5 rectfill grestore"), INVERTED),
        (format!("gsave {to_20} << /PatternType 2 /Shading {from_30} >> matrix makepattern setpattern 0 0 50 10 rectfill grestore"), INVERTED),
        (format!("gsave {to_20} 0 0 50 10 rectclip {from_30} shfill grestore"), INVERTED),
        (format!("gsave {clip} 0 0 5 5 rectfill grestore"), INVERTED),
        (format!("gsave {clip} /Helvetica findfont 9 scalefont setfont 0 0 moveto (a) show grestore"), INVERTED),
        (format!("gsave {clip} {mesh} shfill grestore"), INVERTED),
        (format!("gsave {clip} {} grestore", large_mesh_mask()), INVERTED),
        (format!("gsave {clip} {} grestore 0 0 5 5 rectfill", gray_image(DATA)), SAMPLES),
        ("gsave 2 2 10 10 rectclip 0 0 5 5 rectfill grestore".into(), SAMPLES),
        ("gsave nulldevice erasepage grestore".into(), INVERTED),
    ] {
        let r = read(&format!("{{1 exch sub}} settransfer {first} {}", gray_image(DATA)));
        assert_eq!(grays(&r), want, "{first}: {:?}", r.warnings);
    }
}

/// Art is the first art only where all that bounds it has an area in common: its outline, its gradient or mesh, and each
/// clip. In each pair here, every shape goes through the bounds that all of them share.
#[test]
fn art_is_the_first_only_where_the_clips_and_its_shape_meet() {
    let path = |points: &[&str]| format!("{} moveto {} lineto closepath", points[0], points[1..].join(" lineto "));
    let clip = |points: &[&str]| format!("{} clip newpath", path(points));
    // The corner of the page up to the line x + y = 50, and triangles that begin at the line x + y = 70, 50 or 40.
    let corner = path(&["0 0", "50 0", "0 50"]);
    let from_70 = clip(&["60 10", "60 60", "10 60"]);
    let from_50 = clip(&["60 -10", "60 60", "-10 60"]);
    let from_40 = clip(&["60 -20", "60 60", "-20 60"]);
    // The path of the corner with more points on its long side, which make `n` elements in all.
    let pointed = |n: usize| format!("0 0 moveto 50 0 lineto 1 1 {} {{2 mul dup 50 exch sub exch lineto}} for 0 50 lineto", n - 3);
    // These two share the triangle 0 0, 60 0, 30 30. A third one goes through both of them, from the height `y` up.
    let halves = format!("{} {}", clip(&["0 0", "60 0", "0 60"]), clip(&["0 0", "60 0", "60 60"]));
    let roof = |y: u32| path(&[&format!("0 {y}"), &format!("60 {y}"), "30 60"]);
    let ring = format!("{} {}", path(&["0 0", "60 0", "60 60", "0 60"]), path(&["30 5", "55 30", "30 55", "5 30"]));
    let in_ring = path(&["30 10", "50 30", "30 50", "10 30"]);
    let bar = |x: u32, y: u32, w: u32, h: u32| format!("{x} {y} moveto {w} 0 rlineto 0 {h} rlineto -{w} 0 rlineto closepath");
    let columns = format!("{} {} clip newpath", bar(0, 0, 20, 60), bar(40, 0, 20, 60));
    let rows = format!("{} {} {} clip newpath", bar(0, 0, 60, 10), bar(0, 20, 60, 10), bar(0, 40, 60, 10));
    let bands = format!("{columns} {rows}");
    let disc = |center: u32| format!("{center} {center} 20 0 360 arc");
    let diamond = "40 0 translate 45 rotate";
    let mask = format!("{diamond} 40 40 scale 8 1 true [8 0 0 1 0 0] <ff> imagemask");
    for (art, want) in [
        (format!("{from_70} {corner} fill"), INVERTED),
        (format!("{from_50} {corner} fill"), INVERTED),
        (format!("{from_40} {corner} fill"), SAMPLES),
        // The clips leave nothing for art that fills their bounds.
        (format!("{from_70} {corner} clip newpath 0 0 60 60 rectfill"), INVERTED),
        (format!("{from_40} {corner} clip newpath 0 0 60 60 rectfill"), SAMPLES),
        // An open path is closed for its fill.
        (format!("{from_70} 50 0 moveto 0 0 lineto 0 50 lineto fill"), INVERTED),
        (format!("{from_40} 50 0 moveto 0 0 lineto 0 50 lineto fill"), SAMPLES),
        // The two clips share six rectangles, which have more than 20 elements. The shadings paint from the height 12 up
        // to 18, between two rows of them, or up to 22.
        (format!("{bands} {} shfill", shading("0 12 0 18")), INVERTED),
        (format!("{bands} {} shfill", shading("0 12 0 22")), SAMPLES),
        // A path of more than 20 elements isn't compared with the clip.
        (format!("{from_70} {} fill", pointed(20)), INVERTED),
        (format!("{from_70} {} fill", pointed(21)), SAMPLES),
        // Each two of the three shapes meet.
        (format!("{halves} {} fill", roof(35)), INVERTED),
        (format!("{halves} {} fill", roof(25)), SAMPLES),
        // The area that the two have in common lies below a clip that both go through.
        (format!("10 32 40 20 rectclip {halves} 0 0 60 60 rectfill"), INVERTED),
        (format!("10 20 40 20 rectclip {halves} 0 0 60 60 rectfill"), SAMPLES),
        // The hole of the clip is there by the even-odd rule alone.
        (format!("{ring} eoclip newpath {in_ring} fill"), INVERTED),
        (format!("{ring} clip newpath {in_ring} fill"), SAMPLES),
        (format!("{} clip newpath {} fill", disc(52), disc(20)), INVERTED),
        (format!("{} clip newpath {} fill", disc(46), disc(20)), SAMPLES),
        (format!("{from_40} 0 30 moveto 30 0 lineto stroke"), INVERTED),
        (format!("{from_40} 0 50 moveto 50 0 lineto stroke"), SAMPLES),
        // These shadings paint up to the line x + y = 40 or 60.
        (format!("{from_50} {} shfill", shading("0 0 20 20")), INVERTED),
        (format!("{from_50} {} shfill", shading("0 0 30 30")), SAMPLES),
        (format!("{from_50} {} 0 0 60 60 rectfill", pattern(&shading("0 0 20 20"))), INVERTED),
        (format!("{from_50} {} 0 0 60 60 rectfill", pattern(&shading("0 0 30 30"))), SAMPLES),
        (format!("{from_50} {} shfill", triangle(["0 0", "40 0", "0 40"])), INVERTED),
        (format!("{from_50} {} shfill", triangle(["0 0", "60 0", "0 60"])), SAMPLES),
        // The lower left side of the turned square lies on the line x + y = 40.
        (format!("{} {mask}", clip(&["0 0", "35 0", "0 35"])), INVERTED),
        (format!("{} {mask}", clip(&["0 0", "45 0", "0 45"])), SAMPLES),
        // An image that the clip hides leaves the functions to the fill after it.
        (format!("gsave {} {diamond} {} grestore 0 0 5 5 rectfill", clip(&["0 0", "35 0", "0 35"]), gray_image(DATA)), SAMPLES),
        (format!("gsave {} {diamond} {} grestore 0 0 5 5 rectfill", clip(&["0 0", "45 0", "0 45"]), gray_image(DATA)), INVERTED),
    ] {
        let r = read(&format!("{{1 exch sub}} settransfer gsave {art} grestore {}", gray_image(DATA)));
        assert_eq!(grays(&r), want, "{art}: {:?}", r.warnings);
    }
}

/// `kshow` runs its procedure after it painted a letter, in the functions that were in force then. It paints
/// nothing for a space or a letter outside the paint.
#[test]
fn a_kshow_letter_is_art_before_its_procedure_runs() {
    let image = gray_image(DATA);
    let kshow =
        |procedure: &str, string: &str| format!("/Helvetica findfont 9 scalefont setfont 0 0 moveto {{pop pop {procedure}}} ({string}) kshow");
    let negative = "{1 exch sub} settransfer";
    let past = shading("500 0 600 0");
    for (program, want) in [
        (format!("{negative} {}", kshow(&image, "ab")), SAMPLES),
        (format!("{negative} {}", kshow(&image, " b")), INVERTED),
        (format!("{negative} << /PatternType 2 /Shading {past} >> matrix makepattern setpattern {}", kshow(&image, "ab")), INVERTED),
        (format!("{negative} 50 50 10 10 rectclip {}", kshow(&format!("initclip {image}"), "ab")), INVERTED),
        // The functions set after the letter paint the image first, wherever the next character stands.
        (format!("{} {image}", kshow(negative, "a ")), INVERTED),
        (format!("{} {image}", kshow(&format!("0 2 rmoveto {negative}"), "a ")), INVERTED),
    ] {
        let r = read(&program);
        assert_eq!(grays(&r), want, "{program}: {:?}", r.warnings);
    }
}

/// Art in a flat color keeps it, also under functions that an image goes through.
#[test]
fn flat_colors_go_through_no_function() {
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    for (before, after) in [("", gray_image(DATA)), (&*gray_image(DATA), String::new())] {
        let r = read(&format!("{{1 exch sub}} settransfer 1 0 0 setrgbcolor {before} 0 0 5 5 rectfill {after}"));
        let fills: Vec<Paint> = objects(&r.document).iter().filter_map(|n| fill(n).cloned()).collect();
        assert_eq!(fills, std::slice::from_ref(&red), "{:?}", all(&r.document));
    }
}

/// An image keeps the samples that its function gives no value for, with a warning. What a function does
/// besides giving a value isn't kept.
#[test]
fn an_image_keeps_its_samples_where_its_function_fails() {
    for function in ["{pop}", "{pop (x)}", "{0 div}", "{0 0 5 5 rectfill}"] {
        let r = read(&format!("{function} settransfer {}", gray_image(DATA)));
        assert_eq!(r.warnings, [TRANSFER_UNREAD], "{function}");
        assert_eq!(grays(&r), SAMPLES, "{function}");
        assert_eq!(objects(&r.document).len(), 1, "{function}");
    }
    let r = read(&format!(
        "/n 0 def {{/n n 1 add def}} settransfer {} n 0 eq {{0 0 1 setrgbcolor}} {{1 0 0 setrgbcolor}} ifelse 0 0 5 5 rectfill",
        gray_image(DATA)
    ));
    assert_eq!(fill(&objects(&r.document)[1]), Some(&Paint::solid(Color::rgb(0.0, 0.0, 1.0))));
}

/// Comparing the areas of art and its clips has a budget of its own. Once it is used up, art that goes through the
/// bounds that they share counts as the first art, and the program goes on.
#[test]
fn art_counts_by_its_bounds_when_the_budget_for_common_areas_runs_out() {
    let hidden = "60 10 moveto 60 60 lineto 10 60 lineto closepath clip newpath 0 0 moveto 50 0 lineto 0 50 lineto closepath fill";
    let program = format!("{{1 exch sub}} settransfer gsave {hidden} grestore {}", gray_image(DATA));
    for (budget, want) in [(None, INVERTED), (Some(10), SAMPLES)] {
        let page = Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 100.0]);
        let mut doc = Document::new(100.0, 100.0);
        doc.layers.clear();
        let mut it = Interp::new(program.as_bytes(), GState::default(), Out::new(doc, page, Rect::new(0.0, 0.0, 100.0, 100.0)));
        if let Some(budget) = budget {
            it.out.cut_budget = budget;
        }
        it.run().unwrap();
        it.release();
        assert_eq!(grays(&super::finish(it.out.into())), want, "{budget:?}");
    }
}

/// The functions of a document's images have one budget. Images keep their samples once it is used up, with one
/// warning, and the art after them comes in.
#[test]
fn images_keep_their_samples_when_the_budget_of_the_functions_runs_out() {
    let program = format!(
        "{{{{}} loop}} settransfer {} {{1 exch sub}} settransfer 0 20 translate {} 0 0 1 setrgbcolor 0 0 5 5 rectfill",
        gray_image(DATA),
        gray_image("105090d0")
    );
    let page = Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 100.0]);
    let frame = Rect::new(0.0, 0.0, 100.0, 100.0);
    let mut doc = Document::new(100.0, 100.0);
    doc.layers.clear();
    let mut it = Interp::new(program.as_bytes(), GState::default(), Out::new(doc, page, frame));
    it.out.transfer_budget.ops = 100;
    it.run().unwrap();
    it.release();
    let r = super::finish(it.out.into());
    assert_eq!(r.warnings, [TRANSFER_UNREAD]);
    let objects = objects(&r.document);
    let [first, second, square] = objects.as_slice() else { panic!("{objects:?}") };
    assert_eq!(image_grays(&r, first), SAMPLES);
    assert_eq!(image_grays(&r, second), [0x10, 0x50, 0x90, 0xd0]);
    assert_eq!(fill(square), Some(&Paint::solid(Color::rgb(0.0, 0.0, 1.0))));
}

/// An operand that isn't a procedure is a `typecheck`, and the functions set before stay.
#[test]
fn a_transfer_function_that_is_not_a_procedure_is_refused() {
    for (operands, op) in
        [("7", Op::SetTransfer), ("[]", Op::SetTransfer), ("{5} 7 {6} {8}", Op::SetColorTransfer), ("{5} {6} {8} []", Op::SetColorTransfer)]
    {
        let program = format!("{{1}} {{2}} {{3}} {{4}} setcolortransfer {operands}");
        let mut it = after(program.as_bytes());
        let r = it.op(op);
        assert!(matches!(r, Err(PsError::Ps("typecheck", _))), "{operands}: {r:?}");
        it.release();
        check(&format!(
            "{program} {{{}}} stopped [currentcolortransfer] {{exec}} forall 4 eq exch 3 eq and exch 2 eq and exch 1 eq and and",
            op.name()
        ));
    }
}

/// The functions are in the graphics state. `currenttransfer` gives the one of gray. `initgraphics` leaves
/// them, and `setpagedevice` puts back the device's own (PLRM 3rd ed., chapter 8).
#[test]
fn transfer_functions_are_in_the_graphics_state() {
    for cond in [
        "currenttransfer length 0 eq",
        "/identity {} def /identity load settransfer currenttransfer /identity load eq",
        "{0.25 mul} settransfer 1 currenttransfer exec 0.25 eq",
        "{7} settransfer [[currentcolortransfer] {exec} forall] {7 eq} forall and and and",
        "{1} {2} {3} {4} setcolortransfer [[currentcolortransfer] {exec} forall] aload pop 4 eq exch 3 eq and exch 2 eq and exch 1 eq and",
        "{1} {2} {3} {4} setcolortransfer currenttransfer exec 4 eq",
        "{7} settransfer gsave {8} settransfer grestore currenttransfer exec 7 eq",
        "{7} settransfer gstate {8} settransfer setgstate currenttransfer exec 7 eq",
        "{7} settransfer initgraphics currenttransfer exec 7 eq",
        "{7} settransfer << >> setpagedevice currenttransfer length 0 eq",
        "{7} settransfer {1 setpagedevice} stopped currenttransfer exec 7 eq and",
    ] {
        check(cond);
    }
}
