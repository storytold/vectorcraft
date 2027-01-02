//! Import fidelity: soft masks → opacity masks, isolated and knockout groups, tiling patterns →
//! pattern swatches, text → point type, mesh shadings → gradient meshes, gradient stop opacity,
//! shading Extend flags and shapes filled with a shading → gradient-filled paths; strokes stay
//! live strokes.

use std::sync::Arc;

use craft_geom::{FillRule, PathData, Rect, shapes};
use kurbo::Shape;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::source::Chunks;
use vectorcraft_doc::{Appearance, AppearanceItem, Document, ImageBlob, Knockout, LineCap, LineJoin, Node, NodeId, NodeKind, OpacityMask};
use vectorcraft_testkit::pdf::{PdfPage, cmyk_profile_object, first_extra, made_up_cmyk_profile, pdf_with, pdf_with_catalog};

use crate::*;

/// A stream object with dictionary entries `dict`.
pub(crate) fn stream(dict: &str, data: &str) -> String {
    format!("<< {dict} /Length {} >>\nstream\n{data}\nendstream", data.len())
}

/// A 100 × 100 pt page drawing `content` with `resources`, plus `extra` objects.
fn one_page(content: &str, resources: &str, extra: &[&str]) -> Vec<u8> {
    let page = PdfPage { resources: resources.into(), ..PdfPage::new(100.0, 100.0, content) };
    pdf_with(&[page], extra, None)
}

fn open(bytes: &[u8]) -> Document {
    import(bytes).unwrap()
}

fn open_with(bytes: &[u8], f: impl FnOnce(&mut ImportOptions)) -> ImportReport {
    let mut o = ImportOptions::default();
    f(&mut o);
    import_with_report(bytes, &o).unwrap()
}

/// Every node of the document, depth first.
fn all(d: &Document) -> Vec<Node> {
    let mut out = vec![];
    d.walk(|n| out.push(n.clone()));
    out
}

fn rect(r: Rect, c: Color) -> Node {
    Node::path(NodeId(0), shapes::rectangle(r), Appearance::basic(Paint::solid(c), Paint::None, 0.0))
}

fn add(d: &mut Document, mut n: Node) {
    n.id = d.alloc_id();
    let l = d.layers[0].id;
    d.insert(Some(l), usize::MAX, n).unwrap();
}

fn roundtrip(d: &Document) -> Document {
    open(&export(d, &PdfOptions::default()).unwrap())
}

/// The fill colour of a node's first fill.
fn fill_color(n: &Node) -> Option<Color> {
    n.appearance.fill().and_then(|f| f.paint.color())
}

fn near(a: Rect, b: Rect) -> bool {
    [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|v| v.abs() < 0.6)
}

// ---------- soft masks ----------

/// A page filling a red square through soft mask `smask` (its group, object 5, draws `mask`).
fn masked(smask: &str, mask: &str) -> Vec<u8> {
    let g = first_extra(1);
    let group = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >>", mask);
    one_page("/GS0 gs 1 0 0 rg 0 0 100 100 re f", &format!("/ExtGState << /GS0 << /SMask << /Type /Mask {smask} /G {g} 0 R >> >> >>"), &[&group])
}

fn the_mask(d: &Document) -> (Node, OpacityMask) {
    let n = all(d).into_iter().find(|n| n.extras().mask.is_some()).expect("a masked object");
    let m = n.extras().mask.as_deref().unwrap().clone();
    (n, m)
}

/// The two pixels of the image a soft mask of kind `s` draws: black, opaque on the left and clear
/// on the right (its own `/SMask`).
fn mask_image_pixels(s: &str) -> [[u8; 4]; 2] {
    let g = first_extra(1);
    let group = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >> /Resources << /XObject << /Im0 {} 0 R >> >>",
            g + 1
        ),
        "q 100 0 0 100 0 0 cm /Im0 Do Q",
    );
    let image = stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /ASCIIHexDecode /SMask {} 0 R",
            g + 2
        ),
        "000000000000>",
    );
    let smask =
        stream("/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode", "FF00>");
    let bytes = one_page(
        "/GS0 gs 1 0 0 rg 0 0 100 100 re f",
        &format!("/ExtGState << /GS0 << /SMask << /Type /Mask /S /{s} /G {g} 0 R >> >> >>"),
        &[&group, &image, &smask],
    );
    let d = open(&bytes);
    let (_, m) = the_mask(&d);
    let mut keys = vec![];
    m.art.walk(&mut |n| {
        if let NodeKind::Image(im) = &n.kind {
            keys.push(im.key.clone());
        }
    });
    let [key] = keys.as_slice() else { panic!("one image in the mask art: {keys:?}") };
    let px = craft_image_codecs::decode(&d.images[key].bytes)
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
        .to_rgba8();
    [px.get_pixel(0, 0).0, px.get_pixel(1, 0).0]
}

/// An alpha soft mask whose art is an image with its own alpha (some PDF writers rasterize masks
/// so): the image is read white with that alpha, so the mask's luminance is the alpha, not the
/// image's colour (ISO 32000-1 11.5.2: an alpha mask takes the group's alpha, not its colour).
#[test]
fn an_alpha_soft_mask_of_an_image_uses_the_images_alpha() {
    assert_eq!(mask_image_pixels("Alpha"), [[255, 255, 255, 255], [255, 255, 255, 0]]);
}

/// A luminosity soft mask takes the group's colour (ISO 32000-1 11.5.3): its image stays black.
#[test]
fn a_luminosity_soft_mask_of_an_image_keeps_the_images_colour() {
    assert_eq!(mask_image_pixels("Luminosity"), [[0, 0, 0, 255], [0, 0, 0, 0]]);
}

/// Whether PNG `png` stores its pixels at the fastest level a zlib header names (RFC 1950 §2.2,
/// FLEVEL 0).
fn fastest_png(png: &[u8]) -> bool {
    let mut at = 8;
    while let (Some(len), Some(kind)) = (png.get(at..at + 4), png.get(at + 4..at + 8)) {
        if kind == b"IDAT" {
            return png.get(at + 9).is_some_and(|flg| flg >> 6 == 0);
        }
        at += 12 + u32::from_be_bytes(len.try_into().unwrap()) as usize;
    }
    panic!("a PNG with image data: {png:?}");
}

/// Images come in as PNGs written with fast compression, which keeps a file with large images
/// quick to open: an RGB image with a soft mask, the soft mask of a CMYK image as its opacity
/// mask, a gray image and an image mask painted in a color.
#[test]
fn imported_images_are_stored_with_fast_compression() {
    let g = first_extra(1);
    let image = |space: &str, data: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /{space} /BitsPerComponent 8 /Filter /ASCIIHexDecode /SMask {} 0 R",
                g + 4
            ),
            data,
        )
    };
    let rgb = image("DeviceRGB", "FF000000FF00>");
    let cmyk = image("DeviceCMYK", "0A141E28 00667F08>");
    let gray =
        stream("/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode", "2080>");
    let stencil = stream("/Type /XObject /Subtype /Image /Width 8 /Height 1 /ImageMask true /BitsPerComponent 1 /Filter /ASCIIHexDecode", "F0>");
    let smask =
        stream("/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode", "FF40>");
    let bytes = one_page(
        "q 40 0 0 40 0 0 cm /Im0 Do Q q 40 0 0 40 50 0 cm /Im1 Do Q q 40 0 0 40 0 50 cm /Im2 Do Q 0 0 1 rg q 40 0 0 40 50 50 cm /Im3 Do Q",
        &format!("/XObject << /Im0 {g} 0 R /Im1 {} 0 R /Im2 {} 0 R /Im3 {} 0 R >>", g + 1, g + 2, g + 3),
        &[&rgb, &cmyk, &gray, &stencil, &smask],
    );
    let d = open(&bytes);
    let masks = all(&d).iter().filter(|n| n.extras().mask.is_some()).count();
    assert_eq!(masks, 1, "the CMYK image's soft mask as an opacity mask");
    let pngs: Vec<&ImageBlob> = d.images.values().filter(|b| b.mime == "image/png").collect();
    assert_eq!(pngs.len(), 4, "the RGB image, the CMYK image's mask, the gray image and the image mask: {:?}", d.images.keys());
    for b in pngs {
        assert!(fastest_png(&b.bytes), "{:?}", &b.bytes[..b.bytes.len().min(48)]);
    }
}

#[test]
fn a_luminosity_soft_mask_becomes_an_opacity_mask() {
    let d = open(&masked("/S /Luminosity", "1 1 1 rg 0 0 50 100 re f"));
    let (n, m) = the_mask(&d);
    assert!(n.path_data().is_some(), "the mask is on the square itself");
    assert!(m.clip && !m.invert);
    assert_eq!(fill_color(&m.art).map(|c| c.to_rgb()), Some([1.0, 1.0, 1.0]));
    assert!(near(m.art.geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 50.0, 100.0)), "{:?}", m.art.geometric_bounds());
    // A white backdrop: outside the art stays visible (no clip); an inverting transfer function inverts.
    let (_, m) = the_mask(&open(&masked("/S /Luminosity /BC [1 1 1]", "0 0 0 rg 0 0 50 100 re f")));
    assert!(!m.clip);
    let tr = "/TR << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>";
    let (_, m) = the_mask(&open(&masked(&format!("/S /Luminosity {tr}"), "1 1 1 rg 0 0 50 100 re f")));
    assert!(m.invert && m.clip);
}

#[test]
fn an_alpha_soft_mask_becomes_an_opacity_mask_of_its_shape() {
    // The art is painted white with its opacity kept: its luminance is its alpha.
    let bytes = {
        let g = first_extra(1);
        let group = stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >> /Resources << /ExtGState << /GA << /ca 0.5 >> >> >>",
            "/GA gs 0 0 1 rg 0 0 50 100 re f",
        );
        one_page(
            "/GS0 gs 1 0 0 rg 0 0 100 100 re f",
            &format!("/ExtGState << /GS0 << /SMask << /Type /Mask /S /Alpha /G {g} 0 R >> >> >>"),
            &[&group],
        )
    };
    let (_, m) = the_mask(&open(&bytes));
    assert!(m.clip && !m.invert);
    let f = m.art.appearance.fill().unwrap();
    assert_eq!(f.paint.color().map(|c| c.to_rgb()), Some([1.0, 1.0, 1.0]));
    assert!((f.opacity * m.art.opacity - 0.5).abs() < 0.01);
}

/// The bounds and luminance of each fill of mask art `n`, bottom first.
fn mask_fills(n: &Node) -> Vec<(Rect, f32)> {
    let mut out = vec![];
    n.walk(&mut |n| out.extend(n.geometric_bounds().zip(fill_color(n).as_ref().map(crate::import_mask::luminance))));
    out
}

/// A gray background of a luminosity mask, a rectangle in its art or its backdrop color, is a gray
/// rectangle at the bottom of the mask art, also after a round trip. Black and white ones are the
/// Clip option, and an alpha mask has no backdrop (#14498).
#[test]
fn a_gray_background_of_a_soft_mask_stays_in_its_art() {
    let square = "1 1 1 rg 40 40 20 20 re f";
    let page = Rect::new(0.0, 0.0, 100.0, 100.0);
    for v in [0.0, 0.2, 0.4, 0.6, 0.8, 1.0] {
        let filled = masked("/S /Luminosity", &format!("{v} {v} {v} rg 0 0 100 100 re f {square}"));
        let backdrop = masked(&format!("/S /Luminosity /BC [{v} {v} {v}]"), square);
        for (kind, bytes) in [("rectangle", filled), ("backdrop", backdrop)] {
            let d = open(&bytes);
            for d in [roundtrip(&d), d] {
                let (_, m) = the_mask(&d);
                let mut fills = mask_fills(&m.art);
                let (at, lum) = fills.pop().unwrap();
                assert!(near(at, Rect::new(40.0, 40.0, 60.0, 60.0)) && lum > 0.99, "{kind} {v}: {at:?} {lum}");
                if v == 0.0 || v == 1.0 {
                    assert!(fills.is_empty() && m.clip == (v == 0.0), "{kind} {v}: {fills:?}");
                } else {
                    let [(at, lum)] = fills[..] else { panic!("{kind} {v}: {fills:?}") };
                    assert!(near(at, page) && (lum - v).abs() < 0.01, "{kind} {v}: {at:?} {lum}");
                }
            }
        }
        let (_, m) = the_mask(&open(&masked(&format!("/S /Alpha /BC [{v} {v} {v}]"), square)));
        assert!(m.clip && mask_fills(&m.art).len() == 1, "alpha {v}");
    }
}

/// A background of full black ink is black, whatever the profile of its space makes of it. A gray
/// one brings that profile.
#[test]
fn a_black_ink_background_of_a_soft_mask_is_the_clip_option() {
    let g = first_extra(1);
    let profile = cmyk_profile_object(&made_up_cmyk_profile("Mask Test"));
    let group = |cs: &str, content: &str| {
        stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS {cs} >>"), content)
    };
    let square = "0 0 0 0 k 40 40 20 20 re f";
    let icc = group(&format!("[/ICCBased {} 0 R]", g + 1), square);
    let filled = group("/DeviceCMYK", &format!("0 0 0 1 k 0 0 100 100 re f {square}"));
    let covered = group(&format!("[/ICCBased {} 0 R]", g + 1), &format!("0 0 0 0.3 k 0 0 100 100 re f {square}"));
    // The fills of the mask's art, and whether the document takes the profile: a gray backdrop
    // counts under a fill that hides it too.
    for (group, backdrop, fills, tagged) in [
        (&icc, "/S /Luminosity /BC [0 0 0 1]", 1, false),
        (&icc, "/S /Luminosity /BC [0 0 0 0]", 1, false),
        (&icc, "/S /Luminosity /BC [0 0 0 0.6]", 2, true),
        (&covered, "/S /Luminosity /BC [0 0 0 0.6]", 2, true),
        (&icc, "/S /Alpha /BC [0 0 0 0.6]", 1, false),
        (&filled, "/S /Luminosity", 1, false),
    ] {
        let resources = format!("/ExtGState << /GS0 << /SMask << /Type /Mask {backdrop} /G {g} 0 R >> >> >>");
        let file = one_page("/GS0 gs 1 0 0 rg 0 0 100 100 re f", &resources, &[group, &profile]);
        let d = open(&file);
        let (_, m) = the_mask(&d);
        assert!(fills > 1 || m.clip != backdrop.ends_with("[0 0 0 0]"), "{backdrop}");
        let imported = d.color_profiles.cmyk;
        assert_eq!(imported.is_some(), tagged, "{backdrop}: the gray shows through its profile");
        let (mut other, mut notes) = (Document::new(1.0, 1.0), vec![]);
        open_pdf(&file, None).unwrap().adopt_cmyk_profile(&mut other, &mut notes);
        assert_eq!(other.color_profiles.cmyk, imported, "{backdrop}: {notes:?}");
        assert_eq!(mask_fills(&m.art).len(), fills, "{backdrop}");
    }
}

/// Blending in the art of a mask doesn't reach its gray backdrop, and a backdrop hidden by the art
/// is left out of it. Blended art with nothing below it in the mask opens in Normal mode instead.
#[test]
fn a_gray_backdrop_of_a_soft_mask_is_apart_from_its_art() {
    let g = first_extra(1);
    let mask = |mode: BlendMode, content: &str| {
        let group = stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >> \
                 /Resources << /ExtGState << /B << /BM /{mode:?} >> >> >>"
            ),
            content,
        );
        let page = one_page(
            "/GS0 gs 1 0 0 rg 0 0 100 100 re f",
            &format!("/ExtGState << /GS0 << /SMask << /Type /Mask /S /Luminosity /BC [0.4 0.4 0.4] /G {g} 0 R >> >> >>"),
            &[&group],
        );
        the_mask(&open(&page)).1.art
    };
    // The blend modes in `n` other than Normal.
    let blends = |n: &Node| {
        let mut out = vec![];
        n.walk(&mut |n| out.extend(Some(n.blend).filter(|b| *b != BlendMode::Normal)));
        out
    };
    let square = "/B gs 0.5 0.5 0.5 rg 40 40 20 20 re f";
    for mode in [BlendMode::Normal, BlendMode::Multiply, BlendMode::Screen] {
        // Over another square: the two are in an isolated group on the backdrop.
        let art = mask(mode, &format!("0.7 0.7 0.7 rg 30 30 20 20 re f {square}"));
        assert_eq!(mask_fills(&art).len(), 3, "{mode:?}");
        let above = art.children().expect("the backdrop and the art").get(1..).unwrap_or_default();
        if mode == BlendMode::Normal {
            assert!(blends(&art).is_empty() && !above.iter().any(|n| n.isolate));
        } else {
            let [group] = above else { panic!("{mode:?}: one group: {above:#?}") };
            assert!(group.isolate && mask_fills(group).len() == 2, "{mode:?}");
            assert_eq!(blends(group), [mode]);
        }
        // Alone: the square on the backdrop.
        let art = mask(mode, square);
        let [_, alone] = art.children().expect("the backdrop and the art").as_slice() else { panic!("{mode:?}: {art:#?}") };
        assert!(!alone.isolate && blends(&art).is_empty(), "{mode:?}");
        assert_eq!(mask_fills(&art).len(), 2, "{mode:?}");
    }
    let hidden = masked("/S /Luminosity /BC [0.4 0.4 0.4]", "0.7 0.7 0.7 rg 0 0 100 100 re f 1 1 1 rg 40 40 20 20 re f");
    assert_eq!(mask_fills(&the_mask(&open(&hidden)).1.art).len(), 2);
}

/// A black or white background of a soft mask that has a blend mode, as the art above it does, stays in
/// the mask's art, where the art above blends with it. It opens in Normal mode, with nothing below it.
#[test]
fn a_background_of_a_soft_mask_with_a_blend_mode_stays_below_the_art_that_blends_with_it() {
    let g = first_extra(1);
    // On the page, red shows at (10, 50) through the background, and at (50, 50) through the square.
    let (red, half, none) = ([255, 0, 0], [255, 128, 128], [255; 3]);
    // The gray of the background and of the square, and the colors on the page.
    for (mode, background, square, outside, inside) in [
        // 0 * 1 = 0, and 1 * 0.5 = 0.5.
        (BlendMode::Multiply, 0, 1.0, none, none),
        (BlendMode::Multiply, 1, 0.5, red, half),
        // 1 + 0.5 - 1 * 0.5 = 1, and 0 + 0.5 - 0 = 0.5.
        (BlendMode::Screen, 1, 0.5, red, red),
        (BlendMode::Screen, 0, 0.5, none, half),
        // |1 - 1| = 0.
        (BlendMode::Difference, 1, 1.0, red, none),
    ] {
        let case = format!("{mode:?} on {background}");
        let group = stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceGray >> \
                 /Resources << /ExtGState << /B << /BM /{mode:?} >> >> >>"
            ),
            &format!("/B gs {background} g 0 0 100 100 re f {square} g 40 40 20 20 re f"),
        );
        // The background again, in an isolated group.
        let form = stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /I true >> \
                 /Resources << /ExtGState << /B << /BM /{mode:?} >> >> >>"
            ),
            &format!("/B gs {background} g 0 0 100 100 re f"),
        );
        let apart = stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceGray >> \
                 /Resources << /ExtGState << /B << /BM /{mode:?} >> >> /XObject << /X {} 0 R >> >>",
                g + 1
            ),
            &format!("/X Do /B gs {square} g 40 40 20 20 re f"),
        );
        let resources = format!("/ExtGState << /GS0 << /SMask << /Type /Mask /S /Luminosity /G {g} 0 R >> >> >>");
        for (group, isolates) in [(&group, false), (&apart, true)] {
            let case = format!("{case}, isolated {isolates}");
            let d = open(&one_page("/GS0 gs 1 0 0 rg 0 0 100 100 re f", &resources, &[group, &form]));
            let (_, m) = the_mask(&d);
            let [below, above] = m.art.children().expect("the background and the square").as_slice() else { panic!("{case}: {:#?}", m.art) };
            assert_eq!((below.blend, below.isolate, above.blend), (BlendMode::Normal, isolates, mode), "{case}");
            assert_eq!(below.appearance.fill().map(|f| f.blend), Some(BlendMode::Normal), "{case}");
            let drawn = vectorcraft_testkit::raster::render_artboard(&d);
            for (at, want) in [(10, outside), (50, inside)] {
                vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
            }
        }
    }
}

/// The graphics states of [`blended_mask`].
fn blend_modes() -> String {
    ["Normal", "Multiply", "Screen", "Exclusion", "Difference"].iter().map(|mode| format!("/{mode} << /BM /{mode} >> ")).collect()
}

/// A page filling a red square through a luminosity mask that draws `mask`, with the graphics states
/// `/Normal`, `/Multiply`, `/Screen`, `/Exclusion` and `/Difference`, and `/X0` and `/X1`, the forms of
/// `more`.
fn blended_mask(mask: &str, more: &[&str]) -> Vec<u8> {
    let (g, modes) = (first_extra(1), blend_modes());
    let forms: String = (0..more.len()).map(|i| format!("/X{i} {} 0 R ", g + 1 + i)).collect();
    let group = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >> \
             /Resources << /ExtGState << {modes} >> /XObject << {forms} >> >>"
        ),
        mask,
    );
    let mut extra = vec![group.as_str()];
    extra.extend(more);
    let resources = format!("/ExtGState << /GS0 << /SMask << /Type /Mask /S /Luminosity /G {g} 0 R >> >> >>");
    one_page("/GS0 gs 1 0 0 rg 0 0 100 100 re f", &resources, &extra)
}

/// Asserts that the red page of `d` shows as much at (10, 50) and at (50, 50) as the mask lets through:
/// `outside` and `inside`, from 0 to 1.
fn assert_lets_through(d: &Document, outside: f32, inside: f32) {
    let drawn = vectorcraft_testkit::raster::render_artboard(d);
    for (at, through) in [(10, outside), (50, inside)] {
        let other = ((1.0 - through) * 255.0).round() as u8;
        vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, [255, other, other], 4);
    }
}

fn percent(v: f32) -> i32 {
    (v * 100.0).round() as i32
}

/// The blend mode and the luminance, in percent, of each filled object of the mask art of `d`, from the
/// bottom up.
fn mask_layers(d: &Document) -> Vec<(BlendMode, i32)> {
    let mut out = vec![];
    the_mask(d).1.art.walk(&mut |n| out.extend(fill_color(n).map(|c| (n.blend, percent(crate::import_mask::luminance(&c))))));
    out
}

/// A black or white rectangle at the bottom of a soft mask is art where what is above it blends with
/// it, also after two round trips. It is the Clip option where the mode gives the color drawn.
#[test]
fn a_background_of_a_soft_mask_that_art_blends_with_stays_in_its_art() {
    for (mode, cover, square, kept, inside) in [
        (BlendMode::Normal, 0.0, 0.5, false, 0.5),
        // 0 * 1 = 0, and 1 * 0.5 = 0.5.
        (BlendMode::Multiply, 0.0, 1.0, true, 0.0),
        (BlendMode::Multiply, 1.0, 0.5, false, 0.5),
        // 1 + 0.5 - 1 * 0.5 = 1, and 0 + 0.5 - 0 = 0.5.
        (BlendMode::Screen, 1.0, 0.5, true, 1.0),
        (BlendMode::Screen, 0.0, 0.5, false, 0.5),
        // 1 + 0.5 - 2 * 0.5 = 0.5, and 0 + 0.5 - 0 = 0.5.
        (BlendMode::Exclusion, 1.0, 0.5, true, 0.5),
        (BlendMode::Exclusion, 0.0, 0.5, false, 0.5),
        // |1 - 1| = 0.
        (BlendMode::Difference, 1.0, 1.0, true, 0.0),
    ] {
        for inverted in [false, true] {
            let case = format!("{mode:?} of {square} on {cover}, inverted {inverted}");
            let invert = if inverted { " /Difference gs 1 g 0 0 100 100 re f" } else { "" };
            let mut d = open(&blended_mask(&format!("{cover} g 0 0 100 100 re f /{mode:?} gs {square} g 40 40 20 20 re f{invert}"), &[]));
            let through = |v: f32| if inverted { 1.0 - v } else { v };
            for round in 0..3 {
                let (_, m) = the_mask(&d);
                assert_eq!(m.invert, inverted, "{case}, round {round}");
                let layers = mask_layers(&d);
                if kept {
                    assert_eq!(layers, [(BlendMode::Normal, percent(cover)), (mode, percent(square))], "{case}, round {round}");
                } else {
                    assert_eq!((layers.len(), m.clip), (1, cover == 0.0), "{case}, round {round}: {layers:?}");
                }
                assert_lets_through(&d, through(cover), through(inside));
                d = roundtrip(&d);
            }
        }
    }
}

/// Only art that can reach the background of a soft mask keeps it: not the art of an isolated group,
/// nor what another background covers or blends with.
#[test]
fn only_art_that_blends_with_the_background_of_a_soft_mask_keeps_it() {
    let form = |isolated: bool| {
        let dict = format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /I {isolated} >> \
             /Resources << /ExtGState << /B << /BM /Multiply >> >> >>"
        );
        stream(&dict, "0.5 g 40 40 30 20 re f /B gs 1 g 40 40 20 20 re f")
    };
    let (apart, joined) = (form(true), form(false));
    let forms = [apart.as_str(), joined.as_str()];
    let (white, black) = ("1 g 0 0 100 100 re f", "0 g 0 0 100 100 re f");
    for (case, mask, fills, clip, outside, inside) in [
        // Multiply of 1 on 0.5 in the group.
        ("isolated", format!("{black} /X0 Do"), 2, true, 0.0, 0.5),
        ("not isolated", format!("{black} /X1 Do"), 3, true, 0.0, 0.5),
        ("covered", format!("{black} /Difference gs 1 g 10 10 80 80 re f /Normal gs {white} 0.5 g 40 40 20 20 re f"), 3, true, 1.0, 0.5),
        ("on another background", format!("{white} {black} /Multiply gs 1 g 40 40 20 20 re f"), 2, false, 0.0, 0.0),
    ] {
        let d = open(&blended_mask(&mask, &forms));
        let (_, m) = the_mask(&d);
        assert_eq!((mask_layers(&d).len(), m.clip), (fills, clip), "{case}: {:#?}", m.art);
        for d in [roundtrip(&d), d] {
            assert_lets_through(&d, outside, inside);
        }
    }
}

/// A background of full black ink that art blends with is black in the mask's art, in a group whose
/// space has a profile too.
#[test]
fn a_black_ink_background_that_art_blends_with_is_black() {
    let g = first_extra(1);
    let profile = cmyk_profile_object(&made_up_cmyk_profile("Mask Test"));
    let icc = format!("[/ICCBased {} 0 R]", g + 1);
    for cs in ["/DeviceCMYK", icc.as_str()] {
        let group = stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS {cs} >> \
                 /Resources << /ExtGState << /B << /BM /Multiply >> >> >>"
            ),
            "0 0 0 1 k 0 0 100 100 re f /B gs 0 0 0 0 k 40 40 20 20 re f",
        );
        let resources = format!("/ExtGState << /GS0 << /SMask << /Type /Mask /S /Luminosity /G {g} 0 R >> >> >>");
        let d = open(&one_page("/GS0 gs 1 0 0 rg 0 0 100 100 re f", &resources, &[&group, &profile]));
        let (_, m) = the_mask(&d);
        let [below, _] = m.art.children().expect("the background and the square").as_slice() else { panic!("{cs}: {:#?}", m.art) };
        assert_eq!(fill_color(below), Some(Color::BLACK), "{cs}");
        assert_lets_through(&d, 0.0, 0.0);
    }
}

/// `pdf` under another Producer.
pub(super) fn from_another_app(mut pdf: Vec<u8>) -> Vec<u8> {
    let (ours, other) = (b"VectorCraft", b"Another App");
    let at: Vec<usize> = pdf.windows(ours.len()).enumerate().filter_map(|(i, w)| (w == ours).then_some(i)).collect();
    for i in at {
        pdf[i..i + other.len()].copy_from_slice(other);
    }
    pdf
}

/// A file this app wrote is told by its Producer, which a PDF 2.0 file has in its XMP packet alone.
#[test]
fn a_file_written_here_is_told_by_its_producer() {
    let written_here = |pdf: &[u8]| crate::file_info::written_here(&crate::pages::open(pdf, None).unwrap());
    for compatibility in [Compatibility::Pdf14, Compatibility::Pdf17, Compatibility::Pdf20] {
        let mut options = PdfOptions::uncompressed();
        options.settings.compatibility = compatibility;
        let pdf = export(&Document::new(100.0, 100.0), &options).unwrap();
        assert!(written_here(&pdf), "{compatibility:?}");
        assert!(!written_here(&from_another_app(pdf)), "{compatibility:?}");
    }
    assert!(!written_here(&one_page("", "", &[])));
}

/// Blending in the art of a mask doesn't reach the backdrop the export draws for Clip off or Invert:
/// the art is in an isolated group of its own, and shows as before in a file read back under this
/// app's name or another's.
#[test]
fn blended_mask_art_is_written_apart_from_the_backdrop() {
    let mask_art = |mode: BlendMode, alone: bool| {
        let below = rect(Rect::new(10.0, 10.0, 50.0, 90.0), Color::gray(0.25));
        let mut above = rect(Rect::new(30.0, 10.0, 70.0, 90.0), Color::gray(0.5));
        above.blend = mode;
        if alone { above } else { Node::group(NodeId(0), vec![Arc::new(below), Arc::new(above)]) }
    };
    for (clip, invert) in [(true, false), (false, false), (true, true), (false, true)] {
        for alone in [false, true] {
            let document = |mode: BlendMode| {
                let mut d = Document::new(100.0, 100.0);
                let mut n = rect(Rect::new(0.0, 0.0, 100.0, 100.0), Color::rgb(1.0, 0.0, 0.0));
                n.extras_mut().mask = Some(Box::new(OpacityMask { invert, ..OpacityMask::new(mask_art(mode, alone), clip) }));
                add(&mut d, n);
                d
            };
            let written = |d: &Document| export(d, &PdfOptions::uncompressed()).unwrap();
            let isolated = |d: &Document| String::from_utf8_lossy(&written(d)).replace(' ', "").matches("/Itrue").count();
            for mode in [BlendMode::Multiply, BlendMode::Screen] {
                let case = format!("{mode:?}, clip {clip}, invert {invert}, alone {alone}");
                let mut d = document(mode);
                let added = isolated(&d).checked_sub(isolated(&document(BlendMode::Normal)));
                assert_eq!(added, Some(1), "{case}");
                let before = vectorcraft_testkit::raster::render_artboard(&d);
                let mut read = vec![];
                for round in 0..2 {
                    let bytes = written(&d);
                    let other = open(&from_another_app(bytes.clone()));
                    d = open(&bytes);
                    assert_eq!(mask_layers(&other), mask_layers(&d), "{case}, round {round}");
                    for d in [&other, &d] {
                        let (_, m) = the_mask(d);
                        assert_eq!((m.clip, m.invert), (clip, invert), "{case}, round {round}");
                        // The group stays where the mask has a backdrop under its art.
                        assert_eq!(m.art.isolate, !clip || invert, "{case}, round {round}");
                        let drawn = vectorcraft_testkit::raster::render_artboard(d);
                        // Outside the art, on the lower object, on both, and on the upper one.
                        for x in [5, 20, 40, 60] {
                            vectorcraft_testkit::raster::assert_rgb(&drawn, x, 50, before.over_white(x, 50), 4);
                        }
                    }
                    read.push(mask_layers(&d));
                }
                assert_eq!(read[0].len(), if alone { 1 } else { 2 }, "{case}: {read:?}");
                assert_eq!(read[0], read[1], "{case}");
            }
        }
    }
}

/// VectorCraft files of earlier versions, those under the app's first name included, have blended mask
/// art right on the backdrop, which is the Clip option there: the art takes no part in it.
#[test]
fn blended_mask_art_of_an_earlier_file_opens_apart_from_the_backdrop() {
    let info = first_extra(1) + 1;
    for (producer, here) in [("VectorCraft", true), ("DrawCraft", true), ("Another App", false)] {
        let mask = "0 g 0 0 100 100 re f /Multiply gs 1 g 40 40 20 20 re f";
        let pdf = blended_mask(mask, &[&format!("<< /Producer ({producer}) >>")]);
        // The trailer follows the cross-reference table, so a longer trailer moves no object.
        let pdf = String::from_utf8(pdf).unwrap().replacen("/Root 1 0 R", &format!("/Root 1 0 R /Info {info} 0 R"), 1);
        let d = open(pdf.as_bytes());
        assert_eq!((mask_layers(&d).len(), the_mask(&d).1.clip), (if here { 1 } else { 2 }, true), "{producer}");
        assert_lets_through(&d, 0.0, if here { 1.0 } else { 0.0 });
    }
}

/// The resources of a page of [`pattern_page`], a cell, or a mask. `/Half` sets fill and stroke opacity to 0.5,
/// `/HalfStroke` sets only stroke opacity to 0.5, and `/Apart` turns off text knockout. The resources also include
/// the blend modes of [`blended_mask`] and `count` patterns starting at object `first`.
fn pattern_resources(first: usize, count: usize) -> String {
    let patterns: String = (0..count).map(|i| format!("/P{i} {} 0 R ", first + i)).collect();
    format!(
        "/ExtGState << {}/Half << /ca 0.5 /CA 0.5 >> /HalfStroke << /CA 0.5 >> /Apart << /TK false >> >> /Pattern << {patterns} >>",
        blend_modes()
    )
}

/// The tiling patterns that draw `cells`, one after another from object `first`, with a tile of 20 × 20
/// pt and a bounding box `width` pt wide and 20 pt high.
fn tilings(first: usize, width: u32, cells: &[&str]) -> Vec<String> {
    let resources = pattern_resources(first, cells.len());
    let dict =
        format!("/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 {width} 20] /XStep 20 /YStep 20 /Resources << {resources} >>");
    cells.iter().map(|content| stream(&dict, content)).collect()
}

/// A page drawing `content` with the patterns of [`tilings`].
fn pattern_page(content: &str, width: u32, cells: &[&str]) -> Vec<u8> {
    let first = first_extra(1);
    let tilings = tilings(first, width, cells);
    one_page(content, &pattern_resources(first, cells.len()), &tilings.iter().map(String::as_str).collect::<Vec<_>>())
}

/// A page filling a red square through a luminosity mask: a rectangle of gray `cover` over the page, and
/// the square from 40 to 60 in the first pattern of `cells`.
fn pattern_mask(cover: f32, cells: &[&str]) -> Vec<u8> {
    mask_page("", &format!("{cover} g 0 0 100 100 re f /Pattern cs /P0 scn 40 40 20 20 re f"), cells)
}

/// A page filling a red square through a luminosity mask that draws `content` with the patterns of
/// [`tilings`] and the font `/F1`. `entries` are more entries of the mask.
fn mask_page(entries: &str, content: &str, cells: &[&str]) -> Vec<u8> {
    let g = first_extra(1);
    let resources = format!("{} {HELVETICA}", pattern_resources(g + 1, cells.len()));
    let group = stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >> /Resources << {resources} >>"),
        content,
    );
    let tilings = tilings(g + 1, 20, cells);
    let extra: Vec<&str> = std::iter::once(&group).chain(&tilings).map(String::as_str).collect();
    let resources = format!("/ExtGState << /GS0 << /SMask << /Type /Mask /S /Luminosity {entries} /G {g} 0 R >> >> >>");
    one_page("/GS0 gs 1 0 0 rg 0 0 100 100 re f", &resources, &extra)
}

/// The blend modes of the painted objects of `art`, from the bottom up.
fn painted_blends(art: &[Arc<Node>]) -> Vec<BlendMode> {
    let mut out = vec![];
    for n in art {
        n.walk(&mut |n| out.extend((!n.appearance.items.is_empty()).then_some(n.blend)));
    }
    out
}

/// In a mask whose colors change after it is read, a cell keeps its blend mode: the art of an alpha mask is
/// white, and a transfer function maps the plain art of its mask also with such a pattern in it.
#[test]
fn a_pattern_that_blends_leaves_a_recolored_mask_as_it_is() {
    let g = first_extra(1);
    for (kind, cell, outside, inside) in [
        // Everything in the group is opaque.
        ("/S /Alpha", "/Difference gs 1 g 0 0 20 20 re f", 1.0, Some(1.0)),
        // 0.5 to the power of 3 is 0.125.
        ("/S /Luminosity /TR << /FunctionType 2 /Domain [0 1] /N 3 >>", "/Multiply gs 0.5 g 0 0 20 20 re f", 0.125, None),
    ] {
        let resources = pattern_resources(g + 1, 1);
        let group = stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >> /Resources << {resources} >>"),
            "0.5 g 0 0 100 100 re f /Pattern cs /P0 scn 40 40 20 20 re f",
        );
        let tilings = tilings(g + 1, 20, &[cell]);
        let extra: Vec<&str> = std::iter::once(&group).chain(&tilings).map(String::as_str).collect();
        let resources = format!("/ExtGState << /GS0 << /SMask << /Type /Mask {kind} /G {g} 0 R >> >> >>");
        let d = open(&one_page("/GS0 gs 1 0 0 rg 0 0 100 100 re f", &resources, &extra));
        let (_, m) = the_mask(&d);
        assert_eq!(painted_blends(&[m.art]), [BlendMode::Normal; 2], "{kind}");
        let drawn = vectorcraft_testkit::raster::render_artboard(&d);
        for (at, through) in [(10, Some(outside)), (50, inside)] {
            if let Some(through) = through {
                let other = ((1.0_f32 - through) * 255.0).round() as u8;
                vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, [255, other, other], 4);
            }
        }
    }
}

/// Each object of `d` painted with a pattern: its blend mode, and those of the objects of its cell.
fn patterned(d: &Document) -> Vec<(BlendMode, Vec<BlendMode>)> {
    all(d)
        .iter()
        .filter_map(|n| {
            let Paint::Pattern { pattern, .. } = n.appearance.items.first()?.paint() else { return None };
            Some((n.blend, painted_blends(&d.pattern(pattern)?.art)))
        })
        .collect()
}

/// Two strips of a cell, apart from each other: a gray one in Normal mode and a white one that multiplies.
const MIXED_CELL: &str = "0.5 g 0 0 8 20 re f /Multiply gs 1 g 12 0 8 20 re f";

/// A cell blends with what is below its pattern (ISO 32000-1, 11.6.7), so the black or white rectangle at
/// the bottom of a soft mask is art below a pattern whose cell blends with it, as it is below a plain
/// object: also after two round trips, and in a file read under another app's name.
#[test]
fn a_background_of_a_soft_mask_that_a_pattern_blends_with_stays_in_its_art() {
    for (mode, cover, square, kept, inside) in [
        (BlendMode::Normal, 0.0, 0.5, false, 0.5),
        // 0 * 1 = 0, and 1 * 0.5 = 0.5.
        (BlendMode::Multiply, 0.0, 1.0, true, 0.0),
        (BlendMode::Multiply, 1.0, 0.5, false, 0.5),
        // 1 + 0.5 - 1 * 0.5 = 1, and 0 + 0.5 - 0 = 0.5.
        (BlendMode::Screen, 1.0, 0.5, true, 1.0),
        (BlendMode::Screen, 0.0, 0.5, false, 0.5),
    ] {
        let cell = format!("/{mode:?} gs {square} g 0 0 20 20 re f");
        // The cell itself, and a cell that is painted with it.
        for cells in [vec![cell.as_str()], vec!["/Pattern cs /P1 scn 0 0 20 20 re f", cell.as_str()]] {
            let case = format!("{mode:?} of {square} on {cover}, {} cells", cells.len());
            let mut d = open(&pattern_mask(cover, &cells));
            for round in 0..3 {
                let written = open(&from_another_app(export(&d, &PdfOptions::uncompressed()).unwrap()));
                for d in [&d, &written] {
                    let (_, m) = the_mask(d);
                    let blends = painted_blends(&[m.art]);
                    if kept {
                        assert_eq!(blends, [BlendMode::Normal, mode], "{case}, round {round}");
                    } else {
                        assert_eq!((blends.len(), m.clip), (1, cover == 0.0), "{case}, round {round}: {blends:?}");
                    }
                    assert_lets_through(d, cover, inside);
                }
                d = roundtrip(&d);
            }
        }
    }
}

/// Where only a part of a cell blends, the cell keeps its blend modes, and the rectangle below the pattern
/// stays for them. That goes for a pattern painted with that one or with itself too.
#[test]
fn a_background_of_a_soft_mask_that_a_part_of_a_pattern_blends_with_stays_in_its_art() {
    let around = "/Pattern cs /P1 scn 0 0 20 20 re f";
    let itself = "/Multiply gs 1 g 0 0 8 20 re f /Normal gs /Pattern cs /P0 scn 12 0 8 20 re f";
    for (cells, cover, objects) in [
        (vec![MIXED_CELL], 0.0, 2),
        (vec![MIXED_CELL], 1.0, 1),
        (vec![around, MIXED_CELL], 0.0, 2),
        (vec![around, MIXED_CELL], 1.0, 1),
        (vec![itself], 0.0, 2),
    ] {
        let mut d = open(&pattern_mask(cover, &cells));
        for round in 0..3 {
            let (_, m) = the_mask(&d);
            let blends = painted_blends(&[m.art]);
            assert_eq!(blends, vec![BlendMode::Normal; objects], "{cells:?} on {cover}, round {round}");
            assert_eq!(m.clip, cover == 0.0, "{cells:?} on {cover}, round {round}");
            d = roundtrip(&d);
        }
    }
}

/// Blending in the art of a mask doesn't reach its backdrop, so a gray one, which comes in as a rectangle
/// below the art, has the art above it in an isolated group when a cell of the art blends.
#[test]
fn a_pattern_that_blends_is_kept_apart_from_the_gray_backdrop_of_its_mask() {
    for (cell, isolated) in [(MIXED_CELL, true), ("1 g 0 0 20 20 re f", false)] {
        let d = open(&mask_page("/BC [0.4 0.4 0.4]", "/Pattern cs /P0 scn 40 40 20 20 re f", &[cell]));
        let (_, m) = the_mask(&d);
        let art = m.art.children().expect("the backdrop and the art above it");
        assert_eq!(art.iter().map(|n| n.isolate).collect::<Vec<_>>(), [false, isolated], "{cell}");
    }
}

/// Type painted with a pattern leaves the blend modes in its cell, filled or stroked. The black rectangle
/// at the bottom of a mask stays for the outlines that type comes in as there, and an isolated group on
/// the page stays round live type.
#[test]
fn type_painted_with_a_pattern_that_blends_leaves_the_cell_its_blend_mode() {
    let cell = "/Multiply gs 1 g 0 0 20 20 re f";
    let form = first_extra(1);
    let resources = format!("{} {HELVETICA}", pattern_resources(form + 1, 1));
    let dict = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /I true >>";
    for paint in ["/Pattern cs /P0 scn 0 Tr", "/Pattern CS /P0 SCN 1 w 1 Tr"] {
        let content = format!("BT /F1 40 Tf {paint} 20 40 Td (H) Tj ET");
        let isolated = stream(&format!("{dict} /Resources << {resources} >>"), &content);
        let page = open(&one_page("/X Do", &format!("/XObject << /X {form} 0 R >>"), &[&isolated, &tilings(form + 1, 20, &[cell])[0]]));
        assert_eq!((all(&page).iter().filter(|n| n.isolate).count(), texts(&page).len()), (1, 1), "{paint}");
        let mask = open(&mask_page("", &format!("0 g 0 0 100 100 re f {content}"), &[cell]));
        let (_, m) = the_mask(&mask);
        assert_eq!(painted_blends(&[m.art]), [BlendMode::Normal; 2], "{paint}");
        for d in [&page, &mask] {
            let cells: Vec<Vec<BlendMode>> = d.patterns.iter().map(|p| painted_blends(&p.art)).collect();
            assert_eq!(cells, [[BlendMode::Multiply]], "{paint}");
        }
    }
}

/// The blend mode that all of a cell has goes to the object painted with the pattern, whose tile is a
/// picture of its own on the canvas. The cell keeps its blend modes where its objects blend with each
/// other or differ in them, where it reaches onto the next tile, and in an object with a blend mode of its
/// own.
#[test]
fn an_object_painted_with_a_pattern_has_the_blend_mode_of_all_of_the_cell() {
    use BlendMode::{Multiply, Normal};
    let whole = "/Multiply gs 0 1 1 rg 0 0 20 20 re f";
    let fill = "/Pattern cs /P0 scn 40 40 20 20 re f";
    let stroke = "/Pattern CS /P0 SCN 20 w 40 50 m 60 50 l S";
    // From (40, 40) to (60, 60), under a matrix that stretches: no stroke of one weight draws it.
    let uneven = "/Pattern CS /P0 SCN 20 w q 2 0 0 1 0 0 cm 20 40 m 30 60 l S Q";
    let stencil = "/Pattern cs /P0 scn q 20 0 0 20 40 40 cm BI /W 1 /H 1 /IM true /F /AHx ID 00> EI Q";
    let blended_stencil = format!("/Multiply gs {stencil}");
    // Cyan (0, 1, 1) multiplied with the yellow (1, 1, 0) of the page is (0, 1, 0).
    let green = Some([0, 255, 0]);
    // Objects 1 pt wide, apart from each other.
    let strips = |count: u32| -> String {
        std::iter::once("/Multiply gs 0 1 1 rg".to_string()).chain((0..count).map(|i| format!(" {} 0 1 20 re f", f64::from(i) * 1.125))).collect()
    };
    let (compared, more) = (strips(16), strips(17));
    for (case, ops, width, cell, object, art, drawn) in [
        ("a fill", fill, 20, whole, Multiply, vec![Normal], green),
        ("a stroke", stroke, 20, whole, Multiply, vec![Normal], green),
        ("apart", fill, 20, "/Multiply gs 0 1 1 rg 0 0 4 20 re f 6 0 14 20 re f", Multiply, vec![Normal; 2], green),
        ("in a clip", fill, 20, "0 0 m 20 0 l 20 20 l 0 16 l h W n /Multiply gs 0 1 1 rg 0 0 20 20 re f", Multiply, vec![Normal], green),
        ("overlapping", fill, 20, "/Multiply gs 0 1 1 rg 0 0 12 20 re f 8 0 12 20 re f", Normal, vec![Multiply; 2], None),
        ("mixed", fill, 20, MIXED_CELL, Normal, vec![Normal, Multiply], None),
        ("past its tile", fill, 30, "/Multiply gs 0 1 1 rg 0 0 30 20 re f", Normal, vec![Multiply], None),
        ("a stroke that comes in as its outline", uneven, 20, whole, Multiply, vec![Normal], green),
        ("a stencil", stencil, 20, whole, Multiply, vec![Normal], green),
        (
            "a stencil with a blend mode of its own",
            blended_stencil.as_str(),
            20,
            "/Difference gs 0 1 1 rg 0 0 20 20 re f",
            Multiply,
            vec![BlendMode::Difference],
            None,
        ),
        ("a blend mode of its own", "/Multiply gs /Pattern cs /P0 scn 40 40 20 20 re f", 20, whole, Multiply, vec![Multiply], None),
        // The fill and the stroke of one operator are a group in the blend mode of the graphics state.
        ("in a group that blends", "/Difference gs 0 g /Pattern CS /P0 SCN 10 w 40 40 20 20 re B", 20, whole, Normal, vec![Multiply], None),
        ("as many objects as are compared", fill, 20, compared.as_str(), Multiply, vec![Normal; 16], None),
        ("one more", fill, 20, more.as_str(), Normal, vec![Multiply; 17], None),
    ] {
        let d = open(&pattern_page(&format!("1 1 0 rg 0 0 100 100 re f {ops}"), width, &[cell]));
        assert_eq!(patterned(&d), [(object, art)], "{case}");
        if let Some(want) = drawn {
            vectorcraft_testkit::raster::assert_rgb(&vectorcraft_testkit::raster::render_artboard(&d), 50, 50, want, 4);
        }
    }
    let outlined = open(&pattern_page(uneven, 20, &[whole]));
    let strokes = all(&outlined).iter().filter(|n| n.appearance.stroke().is_some()).count();
    assert_eq!((strokes, patterned(&outlined).len()), (0, 1), "the outline of the stroke, filled");
    // Read often, the pattern has one swatch for the objects that take its blend mode and one for the rest.
    let often = format!("{}/Multiply gs {fill}", format!("{fill} ").repeat(20));
    let mut want = vec![(Multiply, vec![Normal]); 20];
    want.push((Multiply, vec![Multiply]));
    assert_eq!(patterned(&open(&pattern_page(&often, 20, &[whole]))), want);
}

/// The operator that fills and strokes a path is a knockout group (ISO 32000-1, 11.7.4.4): the stroke
/// replaces the fill, and the blend mode of the cell of its pattern blends it with what is below both. A
/// stroke of its own blends with a fill that is drawn before it. An opaque stroke hides the fill either
/// way, so the two are one object. All of it holds for the first stroke in the pattern, whose cell is read
/// between the fill and the stroke, and for one after so many that the cell is not read again.
#[test]
fn a_stroke_over_the_fill_of_its_path_blends_with_it_only_as_the_file_says() {
    let (blending, plain) = ("/Multiply gs 0 1 1 rg 0 0 20 20 re f", "0 1 1 rg 0 0 20 20 re f");
    let square = "40 40 20 20 re";
    // The blend modes of the objects of the square over the yellow page, and the colors at x = 37 and 43,
    // where the stroke is outside and inside the square.
    let (red, green, black, cyan) = ([255, 0, 0], [0, 255, 0], [0, 0, 0], [0, 255, 255]);
    let (pale, teal) = ([128, 255, 128], [0, 128, 128]);
    let (normal, multiply) = (BlendMode::Normal, BlendMode::Multiply);
    // Lines in the pattern, each an object, drawn before the square.
    let before = |lines: usize| "/Pattern CS /P0 SCN 2 w 70 10 m 90 10 l S ".repeat(lines);
    for (cell, ops, blends, outside, inside) in [
        // Cyan multiplied with the yellow page is green, also where the stroke covers the black fill.
        (blending, format!("0 g /Pattern CS /P0 SCN 10 w {square} B"), vec![normal, multiply], green, green),
        (blending, format!("/Pattern cs /P0 scn /Pattern CS /P0 SCN 10 w {square} B"), vec![multiply; 2], green, green),
        // The same with a stroke of its own: cyan multiplied with the black fill is black.
        (blending, format!("0 g {square} f /Pattern CS /P0 SCN 10 w {square} S"), vec![normal, multiply], green, black),
        // Red multiplied with the yellow is red, and with the green of the fill it is black.
        (blending, format!("/Pattern cs /P0 scn {square} f /Multiply gs 1 0 0 RG 10 w {square} S"), vec![multiply; 2], red, black),
        // Half cyan on the yellow page, also in place of the black fill, and on the fill for a stroke of its own.
        (plain, format!("0 g /Half gs /Pattern CS /P0 SCN 10 w {square} B"), vec![normal; 2], pale, pale),
        (plain, format!("0 g {square} f /Half gs /Pattern CS /P0 SCN 10 w {square} S"), vec![normal; 2], pale, teal),
        (plain, format!("0 g /Pattern CS /P0 SCN 10 w {square} B"), vec![normal], cyan, cyan),
        (plain, format!("0 g {square} f /Pattern CS /P0 SCN 10 w {square} S"), vec![normal], cyan, cyan),
    ] {
        for lines in [0, 20] {
            let d = open(&pattern_page(&format!("1 1 0 rg 0 0 100 100 re f {}{ops}", before(lines)), 20, &[cell]));
            let objects: Vec<Node> = all(&d).into_iter().filter(|n| !n.appearance.items.is_empty()).collect();
            let found: Vec<BlendMode> = objects.iter().skip(1 + lines).map(|n| n.blend).collect();
            assert_eq!(found, blends, "{ops} after {lines} lines");
            let drawn = vectorcraft_testkit::raster::render_artboard(&d);
            for (at, want) in [(37, outside), (43, inside)] {
                vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
            }
        }
    }
    // A stroke of its own in a cell that keeps its blend modes is not one object with the fill either.
    let overlapping = "/Multiply gs 0 1 1 rg 0 0 12 20 re f 8 0 12 20 re f";
    for cell in [MIXED_CELL, overlapping] {
        for lines in [0, 20] {
            let d = open(&pattern_page(&format!("{}0 g {square} f /Pattern CS /P0 SCN 10 w {square} S", before(lines)), 20, &[cell]));
            assert_eq!(painted_blends(&d.layers)[lines..], [normal; 2], "{cell} after {lines} lines");
        }
    }
    // A soft mask of the graphics state applies to the fill and to a stroke of its own one after the other.
    // At 50%, the fill shows through a stroke in an opaque pattern: black on the yellow is (128, 128, 0),
    // and cyan on that is (64, 191, 128).
    let first = first_extra(1);
    let soft = format!("/ExtGState << /Soft << /SMask << /Type /Mask /S /Luminosity /G {} 0 R >> >> ", first + 1);
    let resources = pattern_resources(first, 1).replacen("/ExtGState << ", &soft, 1);
    let group = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceGray >>", "0.5 g 0 0 100 100 re f");
    let ops = format!("1 1 0 rg 0 0 100 100 re f /Soft gs 0 g {square} f /Pattern CS /P0 SCN 10 w {square} S");
    let d = open(&one_page(&ops, &resources, &[&tilings(first, 20, &[plain])[0], &group]));
    assert_eq!(all(&d).iter().filter(|n| n.extras().mask.is_some()).count(), 2);
    let drawn = vectorcraft_testkit::raster::render_artboard(&d);
    for (at, want) in [(37, pale), (43, [64, 191, 128])] {
        vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
    }
    // A stroke whose cell shows what is below it knocks out the fill, so the two stay a knockout group. A
    // stroke of its own is one object with the fill.
    let clipped = "q 0 0 20 20 re W n q 2 2 8 8 re W n 1 0 0 rg 0 0 m 20 0 l 20 20 l f Q q 12 2 6 8 re W n 0 0 1 rg 0 0 m 20 0 l 20 20 l f Q Q";
    let picture = "q 20 0 0 20 0 0 cm BI /W 1 /H 1 /CS /RGB /BPC 8 /F /AHx ID 00FFFF> EI Q";
    for (cell, groups) in [("/Half gs 0 1 1 rg 0 0 20 20 re f", 1), (plain, 0), (clipped, 0), (picture, 0)] {
        let d = open(&pattern_page(&format!("0 g /Pattern CS /P0 SCN 10 w {square} B"), 20, &[cell]));
        assert_eq!(all(&d).iter().filter(|n| n.knockout == Knockout::On).count(), groups, "{cell}");
        let d = open(&pattern_page(&format!("0 g {square} f /Pattern CS /P0 SCN 10 w {square} S"), 20, &[cell]));
        assert_eq!(all(&d).iter().filter(|n| !n.appearance.items.is_empty()).count(), 1, "{cell}");
    }
}

/// A page drawing `content` with the patterns of [`tilings`] and the font `/F1`, all of it through a
/// luminosity mask that draws `mask`.
fn under_soft_mask(mask: &str, content: &str, cells: &[&str]) -> Vec<u8> {
    let first = first_extra(1);
    let soft = format!("/ExtGState << /Soft << /SMask << /Type /Mask /S /Luminosity /G {} 0 R >> >> ", first + cells.len());
    let resources = format!("{} {HELVETICA}", pattern_resources(first, cells.len()).replacen("/ExtGState << ", &soft, 1));
    let mut extra = tilings(first, 20, cells);
    extra.push(stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceGray >>", mask));
    one_page(&format!("/Soft gs {content}"), &resources, &extra.iter().map(String::as_str).collect::<Vec<_>>())
}

/// How many painted objects each object of `d` with a soft mask holds, itself included.
fn painted_under_masks(d: &Document) -> Vec<usize> {
    all(d).into_iter().filter(|n| n.extras().mask.is_some()).map(|n| painted_blends(&[Arc::new(n)]).len()).collect()
}

/// A soft mask that lets half of the art through everywhere.
const HALF_MASK: &str = "0.5 g 0 0 100 100 re f";

/// Two squares, a red one and a blue one over its corner.
const OVERLAPPING: &str = "1 0 0 rg 20 20 40 40 re f 0 0 1 rg 40 40 40 40 re f";

/// The soft mask of the graphics state applies to each object drawn (ISO 32000-1, 11.6.4.3), so the lower
/// of two objects shows through the upper one where they overlap. Objects apart from each other, or that
/// only touch, have one mask on their group.
#[test]
fn a_soft_mask_applies_to_each_of_two_objects_that_overlap() {
    let d = open(&under_soft_mask(HALF_MASK, OVERLAPPING, &[]));
    assert_eq!(painted_under_masks(&d), [1, 1]);
    for d in [&d, &roundtrip(&d)] {
        let drawn = vectorcraft_testkit::raster::render_artboard(d);
        // Blue at half on the red at half of white, (255, 128, 128).
        for (at, want) in [(30, [255, 128, 128]), (50, [128, 64, 191]), (70, [128, 128, 255])] {
            vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
        }
    }
    let apart = "1 0 0 rg 10 10 20 20 re f 40 10 20 20 re f 60 10 20 20 re f";
    for (case, content, masks) in [
        ("apart", apart.to_string(), vec![3]),
        ("over the last of them", format!("{apart} 70 20 20 20 re f"), vec![3, 1]),
        ("over the first of them", format!("{apart} 5 5 10 10 re f"), vec![3, 1]),
        ("beside the one over them", format!("{apart} 5 5 10 10 re f 40 60 20 20 re f"), vec![3, 2]),
    ] {
        assert_eq!(painted_under_masks(&open(&under_soft_mask(HALF_MASK, &content, &[]))), masks, "{case}");
    }
}

/// A mask that hides or shows all of the art at each point looks the same on each object and on the group
/// of them, which keeps the one mask. That is told from its art.
#[test]
fn objects_that_overlap_share_a_soft_mask_in_black_and_white() {
    use crate::import_mask::is_black_and_white as black_and_white;
    let halves = "1 g 0 0 50 100 re f 0 g 50 0 20 100 re f";
    let stroked = "0 g 40 40 20 20 re f 0 0 1 RG 10 w 40 40 20 20 re S";
    assert_eq!(painted_under_masks(&open(&under_soft_mask(halves, OVERLAPPING, &[]))), [2]);
    assert_eq!(painted_under_masks(&open(&under_soft_mask(halves, stroked, &[]))), [1]);
    for mask in ["1 g 0 0 50 100 re f 0.9 g 50 0 20 100 re f", "1 g 0 0 50 100 re f 0 G 0.5 g 60 60 20 20 re B"] {
        for content in [OVERLAPPING, stroked] {
            assert_eq!(painted_under_masks(&open(&under_soft_mask(mask, content, &[]))), [1, 1], "{mask}: {content}");
        }
    }

    let square = |v: f32| rect(Rect::new(0.0, 0.0, 10.0, 10.0), Color::gray(v));
    let group = |children: Vec<Node>| Node::group(NodeId(0), children.into_iter().map(Arc::new).collect());
    assert!(black_and_white(&group(vec![square(0.0), group(vec![square(1.0)])])));
    assert!(!black_and_white(&group(vec![square(0.0), group(vec![square(0.5)])])));
    let mut see_through = square(1.0);
    see_through.opacity = 0.5;
    let mut see_through_fill = square(1.0);
    see_through_fill.appearance.fill_mut().unwrap().opacity = 0.5;
    let mut blended = square(1.0);
    blended.blend = BlendMode::Difference;
    let mut blended_fill = square(1.0);
    blended_fill.appearance.fill_mut().unwrap().blend = BlendMode::Difference;
    let masked = square(1.0).with_mask(Some(Box::new(OpacityMask::new(square(0.5), true))));
    for (case, n) in [
        ("opacity", see_through),
        ("a fill's opacity", see_through_fill),
        ("a blend mode", blended),
        ("a fill's blend mode", blended_fill),
        ("a mask", masked),
    ] {
        assert!(!black_and_white(&group(vec![n])), "{case}");
    }
}

/// A fill and a stroke of one path drawn by two operators are two objects: the soft mask applies to each,
/// and so does the blend mode, which the fill and the stroke of the one object they come in as then have.
/// The operator that does both is a knockout group (ISO 32000-1, 11.7.4.4), which the mask and the blend
/// mode apply to once.
#[test]
fn a_fill_and_a_stroke_of_their_own_are_masked_and_blended_one_after_the_other() {
    use BlendMode::{Multiply, Normal};
    let square = "40 40 20 20 re";
    let yellow = "1 1 0 rg 0 0 100 100 re f";
    let blends = |d: &Document| -> Vec<(BlendMode, Vec<BlendMode>)> {
        let of = |n: &Node| (n.blend, n.appearance.items.iter().map(AppearanceItem::blend).collect());
        all(d).iter().filter(|n| n.appearance.items.len() == 2).map(of).collect()
    };
    // The colors at x = 37 and 43, where the stroke is outside and inside the square, and in its middle.
    for (ops, masks, colors) in [
        // Cyan at half on white, and on the black at half.
        (format!("0 g {square} f 0 1 1 RG 10 w {square} S"), vec![1, 1], [[128, 255, 255], [64, 191, 191], [128; 3]]),
        // Cyan at half on white in place of the black.
        (format!("0 g 0 1 1 RG 10 w {square} B"), vec![1], [[128, 255, 255], [128, 255, 255], [128; 3]]),
    ] {
        let d = open(&under_soft_mask(HALF_MASK, &ops, &[]));
        assert_eq!(painted_under_masks(&d), masks, "{ops}");
        let drawn = vectorcraft_testkit::raster::render_artboard(&d);
        for (at, want) in [37, 43, 50].into_iter().zip(colors) {
            vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
        }
    }
    let modes = pattern_resources(first_extra(1), 0);
    for (ops, found, colors) in [
        // Cyan multiplied with the yellow page is green, and magenta red. Magenta on the green is black.
        (
            format!("{yellow} /Multiply gs 0 1 1 rg {square} f 1 0 1 RG 10 w {square} S"),
            (Normal, vec![Multiply; 2]),
            [[255, 0, 0], [0; 3], [0, 255, 0]],
        ),
        (format!("{yellow} /Multiply gs 0 1 1 rg 1 0 1 RG 10 w {square} B"), (Multiply, vec![Normal; 2]), [[255, 0, 0], [255, 0, 0], [0, 255, 0]]),
    ] {
        let d = open(&one_page(&ops, &modes, &[]));
        assert_eq!(blends(&d), [found], "{ops}");
        let drawn = vectorcraft_testkit::raster::render_artboard(&d);
        for (at, want) in [37, 43, 50].into_iter().zip(colors) {
            vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
        }
    }
    // An object with a blend mode opens as it was from a file this app wrote.
    let d = open(&one_page(&format!("{yellow} /Multiply gs 0 1 1 rg 1 0 1 RG 10 w {square} B"), &modes, &[]));
    assert_eq!(blends(&roundtrip(&d)), [(Multiply, vec![Normal; 2])]);
}

/// Graphics states with a fill opacity and a stroke opacity: /Both 50% and 50%, /Differ 25% and 50%,
/// /Fill 50% and 100%, /Stroke 100% and 50%.
const TWO_OPACITIES: &str =
    "/ExtGState << /Both << /ca 0.5 /CA 0.5 >> /Differ << /ca 0.25 /CA 0.5 >> /Fill << /ca 0.5 /CA 1 >> /Stroke << /ca 1 /CA 0.5 >> >>";

/// A square to paint: its fill is red, and its stroke is blue and 10 pt wide.
const RED_AND_BLUE: &str = "1 0 0 rg 0 0 1 RG 10 w 40 40 20 20 re";

/// The opacities in percent of the painted objects of `d`: of the object, and of its fills and strokes.
fn opacities(d: &Document) -> Vec<(i32, Vec<i32>)> {
    let percent = |o: f32| (o * 100.0).round() as i32;
    let of = |n: &Node| (percent(n.opacity), n.appearance.items.iter().map(|i| percent(i.opacity())).collect());
    objects(d).iter().filter(|n| !n.appearance.items.is_empty()).map(of).collect()
}

/// Asserts the colors of `d` at the height of 50 pt, each at its x.
fn assert_colors(d: &Document, colors: &[(u32, [u8; 3])], case: &str) {
    let drawn = vectorcraft_testkit::raster::render_artboard(d);
    for &(x, want) in colors {
        let found = drawn.over_white(x, 50);
        assert!(found.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 4), "{case} at {x}: {found:?} for {want:?}");
    }
}

/// The operator that fills and strokes a path is a knockout group (ISO 32000-1, 11.7.4.4), so a see-through
/// stroke of it replaces the fill, also after PDF export. With one opacity for both that is the object's.
/// With two, a see-through stroke is an object of its own in a knockout group. A stroke by an operator of
/// its own shows the fill below it.
#[test]
fn a_see_through_stroke_replaces_the_fill_of_its_operator() {
    let (red, blue, half_red, half_blue) = ([255, 0, 0], [0, 0, 255], [255, 128, 128], [128, 128, 255]);
    let own = "1 0 0 rg 40 40 20 20 re f 0 0 1 RG 10 w 40 40 20 20 re S";
    let one = format!("{RED_AND_BLUE} B");
    // The colors at x = 37 and 43, where the stroke is outside and inside the square, and in its middle.
    for (ops, want, groups, colors) in [
        (format!("/Both gs {one}"), vec![(50, vec![100, 100])], vec![], [half_blue, half_blue, half_red]),
        (format!("/Differ gs {one}"), vec![(25, vec![100]), (50, vec![100])], vec![2], [half_blue, half_blue, [255, 191, 191]]),
        (format!("/Fill gs {one}"), vec![(100, vec![50, 100])], vec![], [blue, blue, half_red]),
        (format!("/Stroke gs {one}"), vec![(100, vec![100]), (50, vec![100])], vec![2], [half_blue, half_blue, red]),
        (one, vec![(100, vec![100, 100])], vec![], [blue, blue, red]),
        (format!("/Both gs {own}"), vec![(100, vec![50, 50])], vec![], [half_blue, [128, 64, 191], half_red]),
    ] {
        let d = open(&one_page(&ops, TWO_OPACITIES, &[]));
        assert_eq!(opacities(&d), want, "{ops}");
        assert_eq!(knockout_groups(&d), groups, "{ops}");
        let colors: Vec<(u32, [u8; 3])> = [37, 43, 50].into_iter().zip(colors).collect();
        assert_colors(&d, &colors, &ops);
        let again = roundtrip(&d);
        assert_eq!(opacities(&again).len(), want.len(), "{ops}, exported");
        assert_colors(&again, &colors, &format!("{ops}, exported"));
    }
}

/// The opacity of a gradient is read as it is written, and that of a color in 8 bits (0.5 as 128/255). So a
/// gradient at 0.5 and a color at 0.5 have one opacity, while a gradient at 0.5 has another than a gradient
/// or a color at 128/255, and the two come in as two objects. A shading that comes in as its average color has
/// its opacity read as a gradient's.
#[test]
fn gradients_filled_and_stroked_at_nearly_the_same_opacity_keep_both() {
    let _held = shadings();
    let gradient = |c0: &str, c1: &str| {
        format!(
            "<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Extend [true true] \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >> >> >>"
        )
    };
    let resources = format!(
        "/ExtGState << /Same << /ca 0.5 /CA 0.5 >> /Near << /ca 0.5 /CA 0.5019608 >> \
         /Above << /ca 0.5019608 /CA 0.5 >> /Nearly << /ca 1 /CA 0.9992 >> >> \
         /Pattern << /Fill {} /Line {} /Mean << /PatternType 2 /Shading << /ShadingType 1 /ColorSpace /DeviceRGB \
         /Domain [0 1 0 1] /Matrix [100 0 0 100 0 0] /Function {} 0 R >> >> >>",
        gradient("1 0 0", "1 1 0"),
        gradient("0 0 1", "0 1 1"),
        first_extra(1)
    );
    // Its color changes along both axes, so it comes in as the average.
    let function = stream("/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]", "{ mul dup 0 }");
    let (fill, line) = ("/Pattern cs /Fill scn", "/Pattern CS /Line SCN");
    let (mean_fill, mean_line) = ("/Pattern cs /Mean scn", "/Pattern CS /Mean SCN");
    for (state, fill, line, want) in [
        ("/Same", fill, line, vec![0.5]),
        ("/Same", "1 0 0 rg", line, vec![128.0 / 255.0]),
        ("/Same", fill, "0 0 1 RG", vec![0.5]),
        ("/Near", fill, line, vec![0.5, 0.5019608]),
        ("/Near", fill, "0 0 1 RG", vec![0.5, 128.0 / 255.0]),
        ("/Above", "1 0 0 rg", line, vec![128.0 / 255.0, 0.5]),
        ("/Nearly", fill, line, vec![1.0, 0.9992]),
        ("/Same", mean_fill, mean_line, vec![0.5]),
        ("/Same", "1 0 0 rg", mean_line, vec![128.0 / 255.0]),
        ("/Near", mean_fill, mean_line, vec![0.5, 0.5019608]),
        ("/Near", fill, mean_line, vec![0.5, 0.5019608]),
        ("/Above", mean_fill, line, vec![0.5019608, 0.5]),
    ] {
        let case = format!("{state} gs {fill} {line}");
        let d = open(&one_page(&format!("{case} 10 w 40 40 20 20 re B"), &resources, &[&function]));
        let painted: Vec<Node> = objects(&d).into_iter().filter(|n| !n.appearance.items.is_empty()).collect();
        let means = painted.iter().flat_map(|n| &n.appearance.items).filter(|i| matches!(i.paint(), Paint::Solid { .. })).count();
        assert_eq!(means, [fill, line].iter().filter(|p| !p.contains("/Fill") && !p.contains("/Line")).count(), "{case}");
        assert_eq!(painted.len(), want.len(), "{case}");
        for (n, opacity) in painted.iter().zip(&want) {
            // One object has the fill and the stroke, and of two each has one.
            assert_eq!(n.appearance.items.len() * want.len(), 2, "{case}");
            for item in &n.appearance.items {
                let found = n.opacity * item.opacity();
                assert!((found - opacity).abs() < 1e-6, "{case}: {found} for {opacity}");
            }
        }
    }
}

/// The see-through stroke of an operator replaces its fill in a form, in the cell of a pattern and in a
/// type 3 glyph. In a knockout group an opaque stroke over a see-through fill is an object of its own:
/// both replace all of the art below them.
#[test]
fn a_see_through_stroke_replaces_the_fill_of_its_operator_in_nested_art() {
    let (half_red, half_blue) = ([255, 128, 128], [128, 128, 255]);
    let x = first_extra(1);
    let form = |group: &str, art: &str| {
        let dict = format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] {group} /Resources << {TWO_OPACITIES} >>");
        open(&one_page("/X0 Do", &format!("/XObject << /X0 {x} 0 R >>"), &[&stream(&dict, art)]))
    };
    let d = form("", &format!("/Both gs {RED_AND_BLUE} B"));
    assert_eq!(opacities(&d), [(50, vec![100, 100])]);
    assert_colors(&d, &[(37, half_blue), (43, half_blue), (50, half_red)], "a form");

    let d = form("/Group << /S /Transparency /K true >>", &format!("0 1 0 rg 0 0 100 100 re f /Fill gs {RED_AND_BLUE} B"));
    assert_eq!(opacities(&d), [(100, vec![100]), (50, vec![100]), (100, vec![100])]);
    assert_colors(&d, &[(20, [0, 255, 0]), (37, [0, 0, 255]), (43, [0, 0, 255]), (50, half_red)], "a knockout group");

    // The square of the cell is from 46 to 54 on the page, and its stroke is from 44 to 48.
    let cell = "/Half gs 1 0 0 rg 0 0 1 RG 4 w 6 6 8 8 re B";
    let d = open(&pattern_page("/Pattern cs /P0 scn 40 40 20 20 re f", 20, &[cell]));
    assert_colors(&d, &[(45, half_blue), (46, half_blue), (50, half_red)], "a pattern");

    // The square of the glyph is from 28 to 60 on the page, and its stroke is from 24 to 32.
    let d = type3_glyph("/Multiply", "/Half gs 1 0 0 rg 0 0 1 RG 200 w 200 200 800 800 re B");
    assert_colors(&d, &[(25, half_blue), (30, half_blue), (45, half_red)], "a type 3 glyph");
}

/// An opaque stroke drawn after a see-through fill of the same path in a knockout group is an object of its
/// own over earlier art of the group, which it replaces whole. Without such art the two are one object.
#[test]
fn an_opaque_stroke_after_a_see_through_fill_replaces_the_art_below_it_in_a_knockout_group() {
    let x = first_extra(1);
    let square = "40 40 20 20 re";
    let clipped = format!("0 1 0 rg 0 0 100 100 re f q 0 0 m 100 0 l 100 100 l 0 90 l h W n /Fill gs 1 0 0 rg {square} f 0 0 1 RG 10 w {square} S Q");
    for (art, together, page) in [
        (format!("/Fill gs 1 0 0 rg {square} f 0 0 1 RG 10 w {square} S"), 1, [255; 3]),
        (format!("0 1 0 rg 0 0 100 100 re f /Fill gs 1 0 0 rg {square} f 0 0 1 RG 10 w {square} S"), 0, [0, 255, 0]),
        (clipped, 0, [0, 255, 0]),
    ] {
        let dict =
            format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /K true >> /Resources << {TWO_OPACITIES} >>");
        let d = open(&one_page("/X0 Do", &format!("/XObject << /X0 {x} 0 R >>"), &[&stream(&dict, &art)]));
        let both = all(&d).iter().filter(|n| n.appearance.items.len() == 2).count();
        assert_eq!(both, together, "{art}");
        assert_colors(&d, &[(20, page), (37, [0, 0, 255]), (43, [0, 0, 255]), (50, [255, 128, 128])], &art);
    }
}

/// A fill and a stroke of one path that blend with each other in an isolated group come in as one path that
/// isolates its blending. Both keep their blend mode, also when the fill is a pattern whose cell blends.
#[test]
fn a_fill_and_a_stroke_in_an_isolated_group_are_one_path_that_isolates_them() {
    use BlendMode::{Multiply, Normal};
    let g = first_extra(1);
    let square = "40 40 20 20 re";
    for (fill, colors) in [
        // Cyan and magenta multiplied with each other are blue. Neither blends with the yellow page.
        ("0 1 1 rg", Some([[255, 0, 255], [0, 0, 255], [0, 255, 255]])),
        ("/Pattern cs /P0 scn", None),
    ] {
        let form = stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /I true >> /Resources << {} >>",
                pattern_resources(g + 1, 1)
            ),
            &format!("/Multiply gs {fill} {square} f 1 0 1 RG 10 w {square} S"),
        );
        let resources = format!("/XObject << /X {g} 0 R >>");
        let d = open(&one_page("1 1 0 rg 0 0 100 100 re f /X Do", &resources, &[&form, &tilings(g + 1, 20, &[MIXED_CELL])[0]]));
        let isolating: Vec<(bool, BlendMode, Vec<BlendMode>)> = all(&d)
            .iter()
            .filter(|n| n.isolate)
            .map(|n| (matches!(n.kind, NodeKind::Path { .. }), n.blend, n.appearance.items.iter().map(AppearanceItem::blend).collect()))
            .collect();
        assert_eq!(isolating, [(true, Normal, vec![Multiply; 2])], "{fill}");
        let Some(colors) = colors else { continue };
        let drawn = vectorcraft_testkit::raster::render_artboard(&d);
        // Where the stroke is outside and inside the square, and in the middle of the square.
        for (at, want) in [37, 43, 50].into_iter().zip(colors) {
            vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
        }
    }
}

/// A half-opaque fill shows through the half-opaque stroke of its path in an isolated group that is an
/// element of a knockout group, so each of the two keeps its opacity.
#[test]
fn a_fill_shows_through_its_stroke_in_an_isolated_group_in_a_knockout_group() {
    let g = first_extra(1);
    let form = |entries: &str, resources: &str, data: &str| {
        stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency {entries} >> /Resources << {resources} >>"),
            data,
        )
    };
    let outer = form("/K true", &format!("/XObject << /In {} 0 R >>", g + 1), "0 g 5 5 10 10 re f /In Do");
    let square = "40 40 20 20 re";
    let art = format!("/Half gs /Pattern cs /P0 scn {square} f 1 0 1 RG 10 w {square} S");
    let inner = form("/I true", &pattern_resources(g + 2, 1), &art);
    let tiling = &tilings(g + 2, 20, &[MIXED_CELL])[0];
    let d = open(&one_page("1 1 0 rg 0 0 100 100 re f /Out Do", &format!("/XObject << /Out {g} 0 R >>"), &[&outer, &inner, tiling]));
    let isolating: Vec<(f32, Vec<f32>)> =
        all(&d).iter().filter(|n| n.isolate).map(|n| (n.opacity, n.appearance.items.iter().map(AppearanceItem::opacity).collect())).collect();
    // A pattern's opacity is read as written, a plain color's with the color, in 8 bits.
    assert_eq!(isolating, [(1.0, vec![0.5, 128.0 / 255.0])]);
}

/// Art drawn through a soft mask in a tiling pattern is grouped by where it is, whether the cell is read
/// for it or known from the objects before it.
#[test]
fn art_in_a_pattern_under_a_soft_mask_is_grouped_alike_however_often_the_pattern_is_used() {
    let cell = "0 1 1 rg 0 0 20 20 re f";
    let halves = "1 g 0 0 50 100 re f 0 g 50 0 20 100 re f";
    let squares = "/Pattern cs /P0 scn 20 40 20 20 re f 30 50 20 20 re f";
    let stroked = "0 g 40 40 20 20 re f /Pattern CS /P0 SCN 10 w 40 40 20 20 re S";
    for lines in [0, 1, 20] {
        // Lines in the pattern, each an object, apart from each other and from the art after them.
        let before: String = (0..lines).map(|i| format!("/Pattern CS /P0 SCN 2 w {} 5 m {0} 15 l S ", 3 + 4 * i)).collect();
        for (mask, content, want) in
            [(HALF_MASK, squares, vec![lines + 1, 1]), (HALF_MASK, stroked, vec![lines + 1, 1]), (halves, squares, vec![lines + 2])]
        {
            let d = open(&under_soft_mask(mask, &format!("{before}{content}"), &[cell]));
            assert_eq!(painted_under_masks(&d), want, "{content} after {lines} lines");
        }
        let d = open(&under_soft_mask(halves, &format!("{before}{stroked}"), &[cell]));
        assert_eq!(painted_under_masks(&d), [lines + 1], "the stroke joins the fill after {lines} lines");
    }
}

/// The type of one text object is one element, in which nothing shows through (ISO 32000-1, 9.3.8), and so
/// is the art of a type 3 glyph: each has one mask. Type of another text object over it has its own.
#[test]
fn a_text_object_and_a_type3_glyph_under_a_soft_mask_are_masked_once() {
    for (content, masks) in [
        ("BT /F1 20 Tf 10 50 Td (HH) Tj 0 -8 Td (HH) Tj ET", 1),
        ("BT /F1 20 Tf 10 50 Td (HH) Tj ET 80 80 5 5 re f BT /F1 20 Tf 10 42 Td (HH) Tj ET", 2),
        // No path is needed between the two, and one apart from the first shares its mask.
        ("BT /F1 20 Tf 10 50 Td (HH) Tj ET BT /F1 20 Tf 10 42 Td (HH) Tj ET", 2),
        ("BT /F1 20 Tf 10 50 Td (HH) Tj 0 -8 Td (HH) Tj ET BT /F1 20 Tf 60 10 Td (H) Tj ET", 1),
        // The see-through stroke of type replaces the fill the same operator draws (11.7.4.4).
        ("/Half gs BT /F1 20 Tf 2 Tr 10 50 Td (HH) Tj ET BT /F1 20 Tf 2 Tr 10 10 Td (HH) Tj ET", 1),
    ] {
        assert_eq!(painted_under_masks(&open(&under_soft_mask(HALF_MASK, content, &[]))).len(), masks, "{content}");
    }
    // The second line lies over the first and the area below both. In one text object the first goes with it.
    for (between, first_with_area) in [("0 -8 Td", false), ("ET 5 80 5 5 re f BT /F1 20 Tf 10 42 Td", true), ("ET BT /F1 20 Tf 10 42 Td", true)] {
        let content = format!("70 42 20 10 re f BT /F1 20 Tf 10 50 Td (HH) Tj {between} (HHHHHH) Tj ET");
        let d = open(&under_soft_mask(HALF_MASK, &content, &[]));
        let mut with_type = vec![];
        for n in all(&d).iter().filter(|n| n.extras().mask.is_some()) {
            let mut found = false;
            n.walk(&mut |n| found |= matches!(n.kind, NodeKind::Text(_)));
            with_type.push(found);
        }
        assert_eq!(with_type, [first_with_area, true], "{content}");
    }
    let squares = type3_glyph("/Soft", "1 0 0 rg 0 0 600 600 re f 0 0 1 rg 300 300 600 600 re f");
    assert_eq!(painted_under_masks(&squares), [2]);
}

/// With text knockout off, each glyph is an element of its own (ISO 32000-1, 9.3.8), so a line of type over
/// another one has its own soft mask, also in one text object. The fill and the stroke of one operator are
/// one element all the same (11.7.4.4), and those of two operators are two.
#[test]
fn overlapping_lines_of_type_with_text_knockout_off_have_a_soft_mask_each() {
    for (show, masks) in [
        ("(HH) Tj 0 -8 Td (HH) Tj", 2),
        ("(HH) Tj 0 -30 Td (HH) Tj", 1),
        // The kerning goes back 26.88 of the 28.88 pt that the two letters advance.
        ("[(HH) 1344 (HH)] TJ", 2),
        ("2 Tr [(HH) 1344 (HH)] TJ", 2),
        ("/Half gs 2 Tr (HH) Tj", 1),
        // The second letter's stroke moves to a separate line and shares a mask with its fill.
        ("2 Tr (H) Tj /HalfStroke gs (H) Tj", 1),
        ("/Half gs 2 Tr (HH) Tj 0 -8 Td (HH) Tj", 2),
        ("/Half gs (HH) Tj 1 Tr 1 0 0 1 10 50 Tm (HH) Tj", 2),
    ] {
        let content = format!("/Apart gs BT /F1 20 Tf 10 50 Td {show} ET");
        assert_eq!(painted_under_masks(&open(&under_soft_mask(HALF_MASK, &content, &[]))).len(), masks, "{content}");
    }
    // The fill of the second letter is on a line with a letter shown with text knockout on.
    let mixed = "/Half gs BT /F1 20 Tf 10 50 Td (H) Tj /Apart gs 2 Tr (H) Tj ET";
    assert_eq!(painted_under_masks(&open(&under_soft_mask(HALF_MASK, mixed, &[]))).len(), 1, "{mixed}");
}

/// The letter A of a type 3 font whose glyph draws `art`, with the graphics state `state`: a gray soft mask
/// (`/Soft`), one that is an opacity of 0.5 (`/Alpha`) or a blend mode (`/Multiply`).
fn type3_glyph(state: &str, art: &str) -> Document {
    type3_procedure(state, &format!("1000 0 d0 {art}"))
}

/// [`type3_glyph`] with the whole glyph procedure.
fn type3_procedure(state: &str, procedure: &str) -> Document {
    let g = first_extra(1);
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceGray >>";
    let gray = stream(form, HALF_MASK);
    let half = stream(&format!("{form} /Resources << /ExtGState << /Half << /ca 0.5 >> >> >>"), "/Half gs 0 0 100 100 re f");
    let glyph = stream("", procedure);
    let font = format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] \
         /Resources << /ExtGState << /Half << /ca 0.5 /CA 0.5 >> >> >> /CharProcs << /A {} 0 R >> \
         /Encoding << /Differences [65 /A] >> /FirstChar 65 /LastChar 65 /Widths [1000] >>",
        g + 2
    );
    let resources = format!(
        "/Font << /T3 {} 0 R >> /ExtGState << /Soft << /SMask << /S /Luminosity /G {g} 0 R >> >> /Alpha << /SMask << /S /Alpha /G {} 0 R >> >> \
         /Multiply << /BM /Multiply >> >>",
        g + 3,
        g + 1
    );
    let bytes = one_page(&format!("{state} gs BT /T3 40 Tf 20 20 Td (A) Tj ET"), &resources, &[&gray, &half, &glyph, &font]);
    open_with(&bytes, |o| o.text_as = TextAs::Outlines).document
}

/// What an uncolored type 3 glyph fills after a path that it fills and strokes keeps the blend mode of the text.
#[test]
fn an_uncolored_type3_glyph_keeps_the_blend_mode_after_a_fill_and_stroke() {
    // Cyan type multiplied with the yellow of the page is green.
    let page = "1 1 0 rg 0 0 100 100 re f 0 1 1 rg /Multiply";
    let glyph = "1000 0 0 0 1000 1000 d1 80 w 100 100 300 400 re B 600 100 300 400 re f";
    let drawn = vectorcraft_testkit::raster::render_artboard(&type3_procedure(page, glyph));
    for x in [30, 50] {
        vectorcraft_testkit::raster::assert_rgb(&drawn, x, 68, [0, 255, 0], 4);
    }
    vectorcraft_testkit::raster::assert_rgb(&drawn, 40, 68, [255, 255, 0], 4);
}

/// A fill and a stroke of one path stay one object with one opacity or blend mode in a type 3 glyph, which
/// is one object, and in the cell of a pattern, whose blend mode goes to the object painted with it.
#[test]
fn a_fill_and_a_stroke_in_a_type3_glyph_or_a_pattern_cell_are_one_object() {
    use BlendMode::{Multiply, Normal};
    let art = "0 1 1 rg 200 200 400 400 re f 1 0 1 RG 80 w 200 200 400 400 re S";
    for (state, opacity, blend) in [("/Soft", 1.0, Normal), ("/Alpha", 0.5, Normal), ("/Multiply", 1.0, Multiply)] {
        let painted: Vec<Node> = all(&type3_glyph(state, art)).into_iter().filter(|n| !n.appearance.items.is_empty()).collect();
        let [n] = painted.as_slice() else { panic!("one object under {state}: {}", painted.len()) };
        let rows: Vec<BlendMode> = n.appearance.items.iter().map(AppearanceItem::blend).collect();
        assert_eq!((rows, n.blend), (vec![Normal; 2], blend), "{state}");
        assert!((n.opacity - opacity).abs() < 0.01, "{state}: {}", n.opacity);
    }
    let cell = "/Multiply gs 0 1 1 rg 5 5 10 10 re f 1 0 1 RG 2 w 5 5 10 10 re S";
    let d = open(&pattern_page("1 1 0 rg 0 0 100 100 re f /Pattern cs /P0 scn 40 40 20 20 re f", 20, &[cell]));
    assert_eq!(painted_blends(&d.layers), [Normal, Multiply]);
}

/// The blend mode of a fill and a stroke by an operator each stays with their object in a form in a knockout
/// group, whose elements alone blend with the art below. At the bottom of the art of a soft mask the fill has
/// nothing to blend with, and the stroke blends with the fill.
#[test]
fn a_fill_and_a_stroke_blend_as_their_group_does() {
    use BlendMode::{Multiply, Normal};
    let both = |n: &Node| {
        let rows: Vec<BlendMode> = n.appearance.items.iter().map(AppearanceItem::blend).collect();
        (rows.len() == 2).then_some((n.blend, rows))
    };
    let g = first_extra(1);
    let form = |entries: &str, data: &str| stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] {entries}"), data);
    let modes = pattern_resources(g, 0);
    let art = "/Multiply gs 0 1 1 rg 40 40 20 20 re f 1 0 1 RG 10 w 40 40 20 20 re S";
    let inner = form(&format!("/Group << /S /Transparency >> /Resources << {modes} >>"), art);
    let outer =
        form(&format!("/Group << /S /Transparency /K true >> /Resources << /XObject << /In {} 0 R >> >>", g + 1), "0 g 5 5 10 10 re f /In Do");
    let d = open(&one_page("1 1 0 rg 0 0 100 100 re f /Out Do", &format!("/XObject << /Out {g} 0 R >>"), &[&outer, &inner]));
    assert_eq!(all(&d).iter().filter_map(both).collect::<Vec<_>>(), [(Multiply, vec![Normal; 2])]);

    let (_, m) = the_mask(&open(&mask_page("", "/Multiply gs 1 g 40 40 20 20 re f 0.5 G 10 w 40 40 20 20 re S", &[])));
    let mut found = vec![];
    m.art.walk(&mut |n| found.extend(both(n)));
    assert_eq!(found, [(Normal, vec![Normal, Multiply])]);
}

/// `bytes` opened by an import of at most `limit` objects, and a quarter as many more that only mask
/// objects one by one.
fn read_within(limit: usize, bytes: &[u8]) -> ImportReport {
    let old = crate::import::TEST_MAX_OBJECTS.replace(limit);
    let r = crate::import::read(bytes, &ImportOptions::default());
    crate::import::TEST_MAX_OBJECTS.set(old);
    r.unwrap()
}

/// Does the import say that objects that overlap share a soft mask?
fn shares_a_mask(r: &ImportReport) -> bool {
    r.warnings.iter().any(|w| w.contains("too many objects through soft masks"))
}

/// Does the import say that it left art out?
fn leaves_out(r: &ImportReport) -> bool {
    r.warnings.iter().any(|w| w.contains("left out"))
}

/// A soft mask of a group of five rectangles, six objects.
fn five_rectangles() -> String {
    (0..5).map(|i| format!("0.5 g {} 0 20 100 re f ", i * 20)).collect()
}

/// The copies of a soft mask for objects that overlap have a limit of their own. Without room for one the
/// objects share a mask, which the import says, and none is left out.
#[test]
fn the_copies_of_a_soft_mask_for_objects_that_overlap_are_limited() {
    let mask = five_rectangles();
    let copy = 6;
    let within = |limit: usize, content: &str| read_within(limit, &under_soft_mask(&mask, content, &[]));
    let (shared, left_out) = (shares_a_mask, leaves_out);
    let enough = (10..100).find(|&limit| painted_under_masks(&within(limit, OVERLAPPING).document) == [1, 1]).expect("room for a mask on each");
    assert!(!shared(&within(enough, OVERLAPPING)));
    let short = within(enough - 1, OVERLAPPING);
    assert_eq!((painted_under_masks(&short.document), shared(&short), left_out(&short)), (vec![2], true, false));
    // A stroke of its own joins the fill then.
    let short = within(20, "0 g 40 40 20 20 re f 0 0 1 RG 10 w 40 40 20 20 re S");
    assert_eq!((painted_under_masks(&short.document), shared(&short), left_out(&short)), (vec![1], true, false));
    // Of 200 squares on each other, those at the end share a mask.
    let many = within(400, &"1 0 0 rg 40 40 20 20 re f ".repeat(200));
    let masks = painted_under_masks(&many.document);
    assert_eq!((masks.iter().sum::<usize>(), shared(&many), left_out(&many)), (200, true, false));
    assert!((2..=200 / copy).contains(&masks.len()), "{} masks", masks.len());
}

/// A see-through pattern stroke is an object of its own without the mask too, so it takes nothing from the
/// limit of the copies.
#[test]
fn tiling_pattern_strokes_leave_room_for_separate_soft_masks() {
    let content = "40 40 20 20 re f /Half gs /Pattern CS /P0 SCN 10 w 40 40 20 20 re S \
                   75 75 15 15 re f 75 75 15 15 re S";
    let bytes = under_soft_mask(&five_rectangles(), content, &["0 1 1 rg 0 0 20 20 re f"]);
    // Each of the two splits costs six mask objects and one group.
    let r = read_within(4 * 2 * (6 + 1), &bytes);
    assert_eq!(painted_under_masks(&r.document), [1, 2, 1]);
}

/// The lower left corners of 60 squares of 5 pt, apart from each other.
fn sixty_places() -> impl Iterator<Item = (usize, usize)> {
    (0..60).map(|i| (4 + i % 12 * 8, 4 + i / 12 * 8))
}

/// Objects that overlap under a soft mask take copies of it, and those take nothing from the art drawn after
/// them: a file whose art fits in the import opens whole.
#[test]
fn the_copies_of_a_soft_mask_for_objects_that_overlap_leave_no_art_out() {
    let after: String = sixty_places().map(|(x, y)| format!("{x} {y} 5 5 re f ")).collect();
    let page = |first: &str| under_soft_mask(&five_rectangles(), &format!("1 0 0 rg {first}{after}"), &[]);
    let apart: String = (0..10).map(|i| format!("{} 80 5 5 re f ", 4 + i * 8)).collect();
    let (apart, stacked) = (page(&apart), page(&"4 80 5 5 re f ".repeat(10)));
    // The least limit at which the file opens whole when none of its objects overlap.
    let limit = (10..200).find(|&limit| !leaves_out(&read_within(limit, &apart))).expect("room for the art");
    let r = read_within(limit, &stacked);
    let masks = painted_under_masks(&r.document);
    assert_eq!((masks.iter().sum::<usize>(), leaves_out(&r)), (70, false), "{masks:?}");
    assert!(masks.len() > 1, "some have a mask of their own");
}

/// A stroke that a soft mask keeps apart from the fill of its path is one more object, which takes nothing
/// from the art drawn after it either. Those without room join the fill.
#[test]
fn the_strokes_a_soft_mask_keeps_apart_leave_no_art_out() {
    let half = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceGray >> \
                /Resources << /ExtGState << /Half << /ca 0.5 >> >> >>";
    let mask = format!("/ExtGState << /Soft << /SMask << /Type /Mask /S /Alpha /G {} 0 R >> >> >>", first_extra(1));
    let one_opacity = |content: &str| one_page(&format!("/Soft gs {content}"), &mask, &[&stream(half, "/Half gs 0 0 100 100 re f")]);
    let of_art = |content: &str| under_soft_mask(&five_rectangles(), content, &[]);
    type Page<'a> = &'a dyn Fn(&str) -> Vec<u8>;
    let pages: [(&str, Page<'_>); 2] = [("one opacity", &one_opacity), ("mask art", &of_art)];
    for (case, page) in pages {
        let drawn = |stroke: &str| -> Vec<u8> {
            let squares = sixty_places().map(|(x, y)| (format!("{x} {y} 5 5 re f "), format!("{x} {y} 5 5 re S ")));
            page(&squares.map(|(f, s)| if stroke.is_empty() { f } else { format!("{f}{stroke} {s}") }).collect::<String>())
        };
        let (filled, stroked) = (drawn(""), drawn("0 0 1 RG 1 w"));
        // The least limit at which the file opens whole without its strokes.
        let limit = (10..200).find(|&limit| !leaves_out(&read_within(limit, &filled))).expect("room for the fills");
        let r = read_within(limit, &stroked);
        let (mut fills, mut strokes, mut apart) = (0, 0, 0);
        for n in all(&r.document) {
            let (fill, stroke) = (n.appearance.fill().is_some(), n.appearance.stroke().is_some());
            fills += usize::from(fill);
            strokes += usize::from(stroke);
            apart += usize::from(stroke && !fill);
        }
        assert_eq!((fills, strokes, leaves_out(&r), shares_a_mask(&r)), (60, 60, false, true), "{case}");
        assert!(apart > 0, "{case}: some strokes are masked alone");
    }
}

/// A pattern whose cell always draws the same is read only so often, also when some of what it paints
/// takes the blend mode of the cell and the rest has one of its own.
#[test]
fn a_blending_pattern_in_two_uses_is_not_read_for_each_object() {
    let square = "/Pattern cs /P0 scn 40 40 20 20 re f";
    let ops = format!("{square} /Multiply gs {square} /Normal gs ").repeat(200);
    let bytes = pattern_page(&ops, 20, &["/Multiply gs 0 1 1 rg 0 0 20 20 re f"]);
    // The 400 objects and up to 50 readings of the cell, each one object.
    let old = crate::import::TEST_MAX_OBJECTS.replace(450);
    let r = crate::import::read(&bytes, &ImportOptions::default());
    crate::import::TEST_MAX_OBJECTS.set(old);
    let r = r.unwrap();
    assert_eq!((patterned(&r.document).len(), r.document.patterns.len()), (400, 2), "{:?}", r.warnings);
}

/// An empty document with a swatch whose art multiplies, and a square filled with the swatch.
fn blended_swatch() -> (Document, Node) {
    let mut art = rect(Rect::new(0.0, 0.0, 20.0, 20.0), Color::rgb(0.0, 1.0, 1.0));
    art.blend = BlendMode::Multiply;
    let mut blank = Document::new(100.0, 100.0);
    blank.patterns.push(vectorcraft_doc::PatternDef::new("Blended", vec![Arc::new(art)]));
    let mut square = rect(Rect::new(40.0, 40.0, 60.0, 60.0), Color::BLACK);
    square.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Blended"));
    (blank, square)
}

/// The isolation of a group round one object painted with a swatch that blends stays in a file this app
/// wrote, on the object: it keeps the swatch from blending with the art below. An object with an opacity
/// does that itself.
#[test]
fn an_isolated_group_round_one_object_in_a_blended_swatch_stays() {
    for (opacity, isolating) in [(1.0, 1), (0.5, 0)] {
        let (mut d, mut square) = blended_swatch();
        (square.id, square.opacity) = (d.alloc_id(), opacity);
        let mut group = Node::group(NodeId(0), vec![Arc::new(square)]);
        group.isolate = true;
        add(&mut d, group);
        for round in 0..2 {
            d = roundtrip(&d);
            let objects = all(&d);
            let isolated = objects.iter().filter(|n| n.isolate && matches!(n.kind, NodeKind::Path { .. })).count();
            let groups = objects.iter().filter(|n| matches!(n.kind, NodeKind::Group { .. })).count();
            assert_eq!((isolated, groups), (isolating, 0), "{opacity}, round {round}");
            assert_eq!(patterned(&d), [(BlendMode::Normal, vec![BlendMode::Multiply])], "{opacity}, round {round}");
        }
    }
}

/// The swatches of a file this app wrote open as they were, also those with a blend mode in their art. The
/// same file under another app's name shows what its patterns say.
#[test]
fn a_swatch_with_a_blend_mode_in_its_art_opens_as_it_was() {
    let (blank, square) = blended_swatch();
    let written = |opacity: f32| {
        let (mut d, mut square) = (blank.clone(), square.clone());
        square.opacity = opacity;
        add(&mut d, square);
        export(&d, &PdfOptions::uncompressed()).unwrap()
    };
    assert_eq!(patterned(&open(&from_another_app(written(1.0)))), [(BlendMode::Multiply, vec![BlendMode::Normal])]);
    for opacity in [1.0, 0.5] {
        let d = open(&written(opacity));
        assert_eq!(patterned(&d), [(BlendMode::Normal, vec![BlendMode::Multiply])], "{opacity}");
        // The object itself is see-through, with no group round it.
        let objects = all(&d);
        assert!(!objects.iter().any(|n| n.isolate || matches!(n.kind, NodeKind::Group { .. })), "{opacity}: {objects:?}");
        let square = objects.iter().find(|n| !n.appearance.items.is_empty()).unwrap();
        let shown = square.opacity * square.appearance.fill().unwrap().opacity;
        assert!((shown - opacity).abs() < 0.01, "{opacity}: {shown}");
    }
}

/// A gray backdrop reaches as far as what is masked shows: past an artboard on the trim box, and
/// over the whole cell of a pattern.
#[test]
fn a_gray_backdrop_of_a_soft_mask_covers_all_that_shows() {
    let g = first_extra(1);
    let group = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceGray >>", "1 g 40 40 20 20 re f");
    let mask = format!("/ExtGState << /GS0 << /SMask << /Type /Mask /S /Luminosity /BC [0.4] /G {g} 0 R >> >> >>");
    let art = "/GS0 gs 1 0 0 rg 0 0 100 100 re f";
    let page = PdfPage { resources: mask.clone(), trim: Some([30.0, 30.0, 70.0, 70.0]), ..PdfPage::new(100.0, 100.0, art) };
    let d = open_with(&pdf_with(&[page], &[&group], None), |o| o.crop = CropTo::Trim).document;
    let (masked, m) = the_mask(&d);
    let (shown, backdrop) = (masked.geometric_bounds().unwrap(), mask_fills(&m.art)[0].0);
    assert!(shown.width() > d.artboards[0].rect.width());
    assert_eq!(backdrop.union(shown), backdrop, "{backdrop:?} {shown:?}");
    let cell = "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 300 300] /XStep 300 /YStep 300";
    let cell = stream(&format!("{cell} /Resources << {mask} >>"), "/GS0 gs 1 0 0 rg 0 0 300 300 re f");
    let d = open(&one_page("/Pattern cs /P0 scn 0 0 100 100 re f", &format!("/Pattern << /P0 {} 0 R >>", g + 1), &[&group, &cell]));
    let masks: Vec<Rect> =
        d.patterns.iter().flat_map(|p| &p.art).filter_map(|n| n.extras().mask.as_deref().map(|m| mask_fills(&m.art)[0].0)).collect();
    assert_eq!(masks, [Rect::new(0.0, 0.0, 300.0, 300.0)]);
}

#[test]
fn opacity_masks_round_trip_through_pdf() {
    for (clip, invert) in [(true, false), (false, false), (true, true), (false, true)] {
        let mut d = Document::new(100.0, 100.0);
        let mut n = rect(Rect::new(10.0, 10.0, 90.0, 90.0), Color::rgb(1.0, 0.0, 0.0));
        let art = rect(Rect::new(10.0, 10.0, 50.0, 90.0), Color::gray(0.25));
        n.extras_mut().mask = Some(Box::new(OpacityMask { invert, ..OpacityMask::new(art, clip) }));
        add(&mut d, n);
        let back = roundtrip(&d);
        let (n, m) = the_mask(&back);
        assert!(near(n.geometric_bounds().unwrap(), Rect::new(10.0, 10.0, 90.0, 90.0)));
        assert_eq!((m.clip, m.invert), (clip, invert), "clip {clip}, invert {invert}");
        assert!(near(m.art.geometric_bounds().unwrap(), Rect::new(10.0, 10.0, 50.0, 90.0)), "{:?}", m.art.geometric_bounds());
        let lum = crate::import_mask::luminance(&fill_color(&m.art).unwrap());
        assert!((lum - 0.75).abs() < 0.02, "{lum}");
    }
}

/// The first red object of `d` and how opaque it is at (`x`, `y`): through its mask, whose art is
/// solid fills, or else by itself.
fn shown_at(d: &Document, x: f64, y: f64) -> f32 {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let n = all(d).into_iter().find(|n| fill_color(n) == Some(red)).expect("the red object");
    let Some(m) = n.extras().mask.as_deref() else { return n.opacity * n.appearance.fill().unwrap().opacity };
    let mut v = if m.clip { 0.0 } else { 1.0 };
    m.art.walk(&mut |c| {
        if let Some(f) = c.appearance.fill().filter(|_| c.geometric_bounds().unwrap().contains(kurbo::Point::new(x, y))) {
            let lum = crate::import_mask::luminance(&f.paint.color().expect("a solid fill"));
            let a = f.opacity * c.opacity;
            v = v * (1.0 - a) + lum * a;
        }
    });
    if m.invert { 1.0 - v } else { v }
}

/// A red square through a mask of kind `kind` with transfer function `tr` (`{0}`: the first of the
/// objects `more`), its group drawing `mask` with `resources`.
fn transferred(kind: &str, tr: &str, mask: &str, resources: &str, more: &[&str]) -> ImportReport {
    let g = first_extra(1);
    let refs = |s: &str| s.replace("{0}", &format!("{} 0 R", g + 1));
    let group = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >> /Resources << /ExtGState << /Half << /ca 0.5 >> /Mul << /BM /Multiply >> >> {} >>",
            refs(resources)
        ),
        mask,
    );
    let extra: Vec<&str> = std::iter::once(group.as_str()).chain(more.iter().copied()).collect();
    let resources = format!("/ExtGState << /GS0 << /SMask << /Type /Mask /S /{kind} /TR {} /G {g} 0 R >> >> >>", refs(tr));
    open_with(&one_page("/GS0 gs 1 0 0 rg 0 0 100 100 re f", &resources, &extra), |_| {})
}

fn notes_transfer(r: &ImportReport) -> bool {
    r.warnings.iter().any(|w| w.contains("transfer function"))
}

/// The transfer function of a soft mask changes the opacity it gives, of the art of a mask, of what
/// is outside the art and of translucent art, whatever type the function has (#14501).
#[test]
fn a_soft_mask_goes_through_its_transfer_function() {
    let line = |a: f32, b: f32| format!("<< /FunctionType 2 /Domain [0 1] /C0 [{a}] /C1 [{b}] /N 1 >>");
    let step = format!("<< /FunctionType 3 /Domain [0 1] /Bounds [0.3] /Encode [0 1 0 1] /Functions [{} {}] >>", line(0.0, 0.0), line(1.0, 1.0));
    let calculator = stream("/FunctionType 4 /Domain [0 1] /Range [0 1]", "{ 0.5 mul 0.25 add }");
    let sampled = stream("/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [2] /BitsPerSample 8 /Filter /ASCIIHexDecode", "FF33>");
    type Curve = fn(f32) -> f32;
    let cases: [(String, &str, Curve); 9] = [
        ("/Identity".into(), "", |v| v),
        (line(0.0, 0.5), "", |v| v * 0.5),
        (line(1.0, 0.0), "", |v| 1.0 - v),
        (line(0.8, 0.2), "", |v| 0.8 - 0.6 * v),
        (line(1.0, 1.0), "", |_| 1.0),
        ("<< /FunctionType 2 /Domain [0 1] /N 3 >>".into(), "", |v| v * v * v),
        (step, "", |v| if v < 0.3 { 0.0 } else { 1.0 }),
        ("{0}".into(), &calculator, |v| 0.5 * v + 0.25),
        ("{0}".into(), &sampled, |v| 1.0 - 0.8 * v),
    ];
    for (tr, object, curve) in &cases {
        let more: Vec<&str> = Some(*object).filter(|o| !o.is_empty()).into_iter().collect();
        // Gray 0.5 on the left, white on the right, nothing at the top.
        let r = transferred("Luminosity", tr, "0.5 0.5 0.5 rg 0 0 50 50 re f 1 1 1 rg 50 0 50 50 re f", "", &more);
        for (x, y, v) in [(25.0, 75.0, 0.5), (75.0, 75.0, 1.0), (50.0, 25.0, 0.0)] {
            let shown = shown_at(&r.document, x, y);
            assert!((shown - curve(v)).abs() < 0.01, "{tr} {object} at {v}: {shown}");
        }
        assert!(!notes_transfer(&r), "{tr}: {:?}", r.warnings);
        // An alpha mask of one opacity over everything is that opacity.
        let r = transferred("Alpha", tr, "/Half gs 0 g 0 0 100 100 re f", "", &more);
        assert!((shown_at(&r.document, 50.0, 50.0) - curve(0.5)).abs() < 0.01, "{tr} {object}");
        // Translucent art, of an alpha mask too: exact when the function is a straight line.
        let straight = (curve(0.5) - (curve(0.0) + curve(1.0)) / 2.0).abs() < 0.01;
        for kind in ["Luminosity", "Alpha"] {
            let r = transferred(kind, tr, "/Half gs 1 1 1 rg 0 0 50 50 re f", "", &more);
            assert_eq!(notes_transfer(&r), !straight, "{kind} {tr}");
            if straight {
                let shown = shown_at(&r.document, 25.0, 75.0);
                assert!((shown - curve(0.5)).abs() < 0.01, "{kind} {tr} {object}: {shown}");
            }
        }
    }
}

/// The inks of a mask weigh as they show when a transfer function turns them into grays: through the
/// CMYK profile the file's `ICCBased` spaces hold, which the document takes, also those of DeviceCMYK
/// art beside it and before it, and else through the color settings in force. Either is noted.
#[test]
fn a_transfer_function_weighs_inks_through_the_profile_of_the_file() {
    use vectorcraft_color::cms;
    use vectorcraft_doc::source_icc::watch_inks;

    let icc = made_up_cmyk_profile("Mask Test");
    let square = "<< /FunctionType 2 /Domain [0 1] /N 2 >>";
    let spaces = "/ColorSpace << /P [/ICCBased {0}] >>";
    let read = |art: &str, resources: &str, profile: &[&str]| {
        let front = cms::for_document(None, Some(cms::DEVICE_CMYK));
        let (r, noted) = watch_inks(|| cms::with_active(front, || transferred("Luminosity", square, art, resources, profile)));
        (mask_fills(&the_mask(&r.document).1.art).iter().map(|f| f.1).collect::<Vec<_>>(), r.document, noted.expect("inks became grays"))
    };
    let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
    let squared = |cms: Arc<cms::Cms>| cms::with_active(cms, || crate::import_mask::luminance(&cyan)).powi(2);
    let front = cms::for_document(None, Some(cms::DEVICE_CMYK));
    let through_file = squared(Arc::new(front.with_cmyk_icc(&icc).unwrap()));
    let through_front = squared(front.clone());
    assert!((through_file - through_front).abs() > 0.02, "{through_file} {through_front}");

    let profile = cmyk_profile_object(&icc);
    let art = "/P cs 1 0 0 0 scn 0 0 50 50 re f 1 0 0 0 k 50 0 50 50 re f";
    let (grays, d, noted) = read(art, spaces, &[&profile]);
    assert!(d.color_profiles.cmyk.as_deref().is_some_and(|name| name.contains("Mask Test")), "{:?}", d.color_profiles);
    assert!(grays.len() == 2 && grays.iter().all(|v| (v - through_file).abs() < 0.01), "{grays:?}, not {through_file}");
    assert!(noted.settings().is_none(), "the settings' own CMYK space colors none of the mask");

    // The mask is read before the page paints with the profile.
    let g = first_extra(1);
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >>";
    let group = stream(form, "1 0 0 0 k 0 0 50 50 re f");
    let mask = format!("/ExtGState << /GS0 << /SMask << /Type /Mask /S /Luminosity /TR {square} /G {g} 0 R >> >> >>");
    let resources = format!("{mask} /ColorSpace << /P [/ICCBased {} 0 R] >>", g + 1);
    let content = "q /GS0 gs 1 0 0 rg 0 0 100 100 re f Q /P cs 1 0 0 0 scn 0 0 10 10 re f";
    let file = one_page(content, &resources, &[&group, &profile]);
    let d = cms::with_active(front, || open(&file));
    let grays = mask_fills(&the_mask(&d).1.art);
    assert!(grays.len() == 1 && (grays[0].1 - through_file).abs() < 0.01, "{grays:?}, not {through_file}");

    let (grays, _, noted) = read("1 0 0 0 k 0 0 50 50 re f", "", &[]);
    assert!(grays.len() == 1 && (grays[0] - through_front).abs() < 0.01, "{grays:?}, not {through_front}");
    assert_eq!(noted.settings().map(|through| through.settings().cmyk.as_str()), Some(cms::DEVICE_CMYK));
}

/// The inks of a mask go through the CMYK profile that a file holds only when an imported page paints
/// with it, which is when the document takes the profile.
#[test]
fn the_inks_of_a_mask_leave_a_profile_that_no_imported_page_paints_with() {
    use vectorcraft_color::cms;

    let icc = made_up_cmyk_profile("Mask Test");
    let front = cms::for_document(None, Some(cms::DEVICE_CMYK));
    let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
    let squared = |cms: Arc<cms::Cms>| cms::with_active(cms, || crate::import_mask::luminance(&cyan)).powi(2);
    let through_file = squared(Arc::new(front.with_cmyk_icc(&icc).unwrap()));
    let through_front = squared(front.clone());
    assert!((through_file - through_front).abs() > 0.02, "{through_file} {through_front}");

    let g = first_extra(2);
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >>";
    let (group, profile) = (stream(form, "1 0 0 0 k 0 0 50 50 re f"), cmyk_profile_object(&icc));
    let square = "<< /FunctionType 2 /Domain [0 1] /N 2 >>";
    let resources = format!(
        "/ExtGState << /GS0 << /SMask << /Type /Mask /S /Luminosity /TR {square} /G {g} 0 R >> >> >> /ColorSpace << /P [/ICCBased {} 0 R] >>",
        g + 1
    );
    let page = |content: &str| PdfPage { resources: resources.clone(), ..PdfPage::new(100.0, 100.0, content) };
    let (plain, painted) = ("0 0 10 10 re f", "/P cs 1 0 0 0 scn 0 0 10 10 re f");
    for (second, pages, takes) in [(plain, None, false), (painted, Some(vec![0]), false), (painted, None, true)] {
        let file = pdf_with(&[page("/GS0 gs 1 0 0 rg 0 0 100 100 re f"), page(second)], &[&group, &profile], None);
        let d = cms::with_active(front.clone(), || open_with(&file, |o| o.pages.clone_from(&pages))).document;
        let tagged = d.color_profiles.cmyk.as_deref().is_some_and(|name| name.contains("Mask Test"));
        assert_eq!(tagged, takes, "{second}, {pages:?}");
        let grays: Vec<f32> = mask_fills(&the_mask(&d).1.art).iter().map(|f| f.1).collect();
        let [gray] = grays[..] else { panic!("{second}, {pages:?}: {grays:?}") };
        let want = if takes { through_file } else { through_front };
        assert!((gray - want).abs() < 0.01, "{second}, {pages:?}: {gray}, not {want}");
    }
}

/// The inks of a mask go through the CMYK profile that only the art of a layer that is off paints with where the
/// import keeps that art, which is when the document takes the profile.
#[test]
fn the_inks_of_a_mask_leave_a_profile_that_only_art_left_out_paints_with() {
    use vectorcraft_color::cms;

    let icc = made_up_cmyk_profile("Mask Test");
    let front = cms::for_document(None, Some(cms::DEVICE_CMYK));
    let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
    let squared = |cms: Arc<cms::Cms>| cms::with_active(cms, || crate::import_mask::luminance(&cyan)).powi(2);
    let (through_file, through_front) = (squared(Arc::new(front.with_cmyk_icc(&icc).unwrap())), squared(front.clone()));
    assert!((through_file - through_front).abs() > 0.02, "{through_file} {through_front}");

    let g = first_extra(1);
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >>";
    let (group, profile) = (stream(form, "1 0 0 0 k 0 0 50 50 re f"), cmyk_profile_object(&icc));
    let resources = format!(
        "/ExtGState << /GS0 << /SMask << /Type /Mask /S /Luminosity /TR << /FunctionType 2 /Domain [0 1] /N 2 >> /G {g} 0 R >> >> >> \
         /ColorSpace << /P [/ICCBased {} 0 R] >> /Properties << /Off {} 0 R >>",
        g + 1,
        g + 2
    );
    let content = "/OC /Off BDC /P cs 1 0 0 0 scn 0 0 10 10 re f EMC /GS0 gs 1 0 0 rg 0 0 100 100 re f";
    let page = PdfPage { resources, ..PdfPage::new(100.0, 100.0, content) };
    let catalog = format!("/OCProperties << /OCGs [{0} 0 R] /D << /Order [{0} 0 R] /OFF [{0} 0 R] >> >> ", g + 2);
    let file = pdf_with_catalog(&[page], &[&group, &profile, "<< /Type /OCG /Name (Off) >>"], &catalog, None);
    for (layers, want) in [(true, through_file), (false, through_front)] {
        let d = cms::with_active(front.clone(), || open_with(&file, |o| o.layers = layers)).document;
        let tagged = d.color_profiles.cmyk.as_deref().is_some_and(|name| name.contains("Mask Test"));
        assert_eq!(tagged, layers, "layers {layers}");
        let grays: Vec<f32> = mask_fills(&the_mask(&d).1.art).iter().map(|f| f.1).collect();
        let [gray] = grays[..] else { panic!("layers {layers}: {grays:?}") };
        assert!((gray - want).abs() < 0.01, "layers {layers}: {gray}, not {want}");
    }
}

/// A mask of a gradient in inks that stays a mask, over other art of a knockout group, notes no color settings
/// as ones that its inks went through. One that becomes the opacity of stops does.
#[test]
fn a_gradient_mask_kept_in_a_knockout_group_notes_no_color_settings() {
    use vectorcraft_color::cms;
    use vectorcraft_doc::source_icc::watch_inks;

    let axial = |space: &str, from: &str, to: &str| {
        format!(
            "<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace {space} /Coords [0 0 100 0] /Extend [true true] \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [{from}] /C1 [{to}] /N 1 >> >> >>"
        )
    };
    let g = first_extra(1);
    let resources = format!(
        "/Pattern << /A {} /M {} >> /ExtGState << /GS0 << /SMask << /Type /Mask /S /Luminosity /G {g} 0 R >> >> >>",
        axial("/DeviceRGB", "1 0 0", "0 0 1"),
        axial("/DeviceCMYK", "1 0 0 0", "0 0 0 0"),
    );
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB";
    let mask = stream(&format!("{form} >>"), "/Pattern cs /M scn 0 0 100 100 re f");
    for knockout in [false, true] {
        let group = stream(
            &format!("{form} /K {knockout} >> /Resources << {resources} >>"),
            "0 1 0 rg 0 0 100 100 re f /GS0 gs /Pattern cs /A scn 0 0 100 100 re f",
        );
        let file = one_page("/Fm Do", &format!("{resources} /XObject << /Fm {} 0 R >>", g + 1), &[&mask, &group]);
        let front = cms::for_document(None, Some(cms::DEVICE_CMYK));
        let (d, noted) = watch_inks(|| cms::with_active(front, || open(&file)));
        let masks = all(&d).iter().filter(|n| n.extras().mask.is_some()).count();
        assert_eq!(masks, usize::from(knockout), "knockout {knockout}");
        assert_eq!(noted.is_some_and(|noted| noted.settings().is_some()), !knockout, "knockout {knockout}");
    }
}

/// A gradient seen through a mask of the same gradient in inks takes the opacity of its stops from the
/// luminance of the inks through the CMYK profile of the file.
#[test]
fn stop_opacity_made_from_inks_goes_through_the_profile_of_the_file() {
    use vectorcraft_color::cms;

    let icc = made_up_cmyk_profile("Mask Test");
    let front = cms::for_document(None, Some(cms::DEVICE_CMYK));
    let ends = [Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 0.0, 0.0)];
    let weights = |cms: Arc<cms::Cms>| cms::with_active(cms, || ends.map(|c| crate::import_mask::luminance(&c)));
    let through_file = weights(Arc::new(front.with_cmyk_icc(&icc).unwrap()));
    let through_front = weights(front.clone());
    assert!((through_file[0] - through_front[0]).abs() > 0.02, "{through_file:?} {through_front:?}");

    let g = first_extra(1);
    let axial = |space: &str, from: &str, to: &str| {
        format!(
            "<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace {space} /Coords [0 0 100 0] /Extend [true true] \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [{from}] /C1 [{to}] /N 1 >> >> >>"
        )
    };
    let resources = format!(
        "/Pattern << /A {} /M {} >> /ExtGState << /GS0 << /SMask << /Type /Mask /S /Luminosity /G {g} 0 R >> >> >>",
        axial("/DeviceRGB", "1 0 0", "0 0 1"),
        axial(&format!("[/ICCBased {} 0 R]", g + 1), "1 0 0 0", "0 0 0 0"),
    );
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >>";
    let group = stream(form, "/Pattern cs /M scn 0 0 100 100 re f");
    let file = one_page("/GS0 gs /Pattern cs /A scn 0 0 100 100 re f", &resources, &[&group, &cmyk_profile_object(&icc)]);
    let d = cms::with_active(front, || open(&file));
    let nodes = all(&d);
    assert!(!nodes.is_empty());
    assert!(nodes.iter().all(|n| n.extras().mask.is_none()), "the opacity is in the stops, not a mask");
    let stops = nodes.iter().find_map(|n| match n.appearance.fill().map(|f| &f.paint) {
        Some(Paint::Gradient(g)) => Some(g.gradient.stops.clone()),
        _ => None,
    });
    let stops = stops.expect("a gradient fill");
    let [first, .., last] = stops.as_slice() else { panic!("{stops:?}") };
    for (stop, want) in [(first, through_file[0]), (last, through_file[1])] {
        assert!((stop.opacity - want).abs() < 0.01, "{stops:?}, not {want}");
    }
}

/// Gradients and images of a mask follow its transfer function between their stops and in each
/// pixel; blended and patterned art can't, which is noted.
#[test]
fn a_transfer_function_reaches_the_gradients_and_images_of_a_soft_mask() {
    let cube = "<< /FunctionType 2 /Domain [0 1] /N 3 >>";
    let ramp = "/Shading << /S << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 100 0] /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] /N 1 >> >> >>";
    let r = transferred("Luminosity", cube, "/S sh", ramp, &[]);
    let n = all(&r.document).into_iter().find(|n| n.appearance.fill().is_some()).unwrap();
    let art = n.extras().mask.as_deref().expect("a mask").art.clone();
    let Some(Paint::Gradient(g)) = art.appearance.fill().map(|f| f.paint.clone()) else { panic!("{art:?}") };
    for t in [0.0, 0.2, 0.5, 0.7, 0.9, 1.0] {
        let lum = crate::import_mask::luminance(&g.gradient.sample(t).0);
        assert!((lum - t * t * t).abs() < 0.01, "{t}: {lum}");
    }
    assert!(!notes_transfer(&r), "{:?}", r.warnings);

    let image = "q 100 0 0 100 0 0 cm BI /W 1 /H 1 /CS /G /BPC 8 /F /AHx ID 80> EI Q";
    let r = transferred("Luminosity", cube, image, "", &[]);
    let NodeKind::Image(im) = &the_mask(&r.document).1.art.kind.clone() else { panic!("an image") };
    let [v, ..] = r.document.images[&im.key].sample(0.5, 0.5, 1).unwrap();
    assert!(v.abs_diff(32) <= 1, "{v}");
    assert!(!notes_transfer(&r), "{:?}", r.warnings);

    // Art with a blend mode at the bottom of the mask has nothing to blend with: a shape, a gradient that
    // ends at x = 80, and each of them in an isolated group.
    let bounded = "/Shading << /S << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 80 0] /Extend [false false] /Function << /FunctionType 2 /Domain [0 1] /C0 [0.5] /C1 [0.5] /N 1 >> >> >>";
    let (shape, shade) = ("/Mul gs 0.5 g 0 0 80 100 re f", "/Mul gs /S sh");
    let form = |content: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /I true >> /Resources << /ExtGState << /Mul << /BM /Multiply >> >> {bounded} >>"
            ),
            content,
        )
    };
    let resources = format!("{bounded} /XObject << /X {{0}} >>");
    for (content, inside) in [(shape, shade), (shade, shade), ("/X Do", shade), ("/X Do", shape)] {
        let r = transferred("Luminosity", cube, content, &resources, &[&form(inside)]);
        let content = format!("{content}, {inside}");
        assert!(!notes_transfer(&r), "{content}: {:?}", r.warnings);
        let mut read = 0;
        the_mask(&r.document).1.art.walk(&mut |n| {
            assert_eq!(n.blend, BlendMode::Normal, "{content}");
            let Some(f) = n.appearance.fill() else { return };
            assert_eq!(f.blend, BlendMode::Normal, "{content}: the fill");
            let color = match &f.paint {
                Paint::Gradient(g) => g.gradient.sample(0.5).0,
                paint => paint.color().expect("a gradient or a solid fill"),
            };
            let lum = crate::import_mask::luminance(&color);
            assert!((lum - 0.125).abs() < 0.01, "{content}: {lum}");
            read += 1;
        });
        assert_eq!(read, 1, "{content}");
    }

    let cell =
        stream("/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 9 9] /XStep 9 /YStep 9 /Resources << >>", "1 g 0 0 5 5 re f");
    let r = transferred("Luminosity", cube, "/Pattern cs /P scn 0 0 50 50 re f", "/Pattern << /P {0} >>", &[&cell]);
    assert!(notes_transfer(&r));
    let r = transferred("Luminosity", cube, "0.5 g 0 0 50 50 re f /Mul gs 0 0 50 50 re f", "", &[]);
    assert!(notes_transfer(&r));
    // Blending in an isolated group, and an image in one ink.
    let half = "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0.5] /N 1 >>";
    let group = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /I true >> /Resources << /ExtGState << /Mul << /BM /Multiply >> >> >>";
    let isolated = stream(group, "0.5 g 0 0 50 50 re f /Mul gs 0 0 50 50 re f");
    let ink = "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 /Filter /ASCIIHexDecode";
    let tint = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>";
    let ink = stream(&format!("{ink} /ColorSpace [/Separation /Spot /DeviceCMYK {tint}]"), "00FF>");
    for (object, content) in [(&isolated, "/X Do"), (&ink, "q 100 0 0 100 0 0 cm /X Do Q")] {
        let r = transferred("Luminosity", half, content, "/XObject << /X {0} >>", &[object]);
        assert!(notes_transfer(&r), "{object}");
    }
}

/// The gray that a transfer function gives outside the art of a mask reaches as far as what is masked
/// shows: over the whole cell of a pattern.
#[test]
fn the_gray_outside_a_mask_from_its_transfer_function_covers_a_pattern_cell() {
    let g = first_extra(1);
    let group = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceGray >>", "1 g 40 40 20 20 re f");
    let raised = "<< /FunctionType 2 /Domain [0 1] /C0 [0.3] /C1 [1] /N 1 >>";
    let resources = format!("/ExtGState << /GS0 << /SMask << /Type /Mask /S /Luminosity /TR {raised} /G {g} 0 R >> >> >>");
    let cell = "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 300 300] /XStep 300 /YStep 300";
    let cell = stream(&format!("{cell} /Resources << {resources} >>"), "/GS0 gs 1 0 0 rg 0 0 300 300 re f");
    let d = open(&one_page("/Pattern cs /P0 scn 0 0 100 100 re f", &format!("/Pattern << /P0 {} 0 R >>", g + 1), &[&group, &cell]));
    let masked = d.patterns.iter().flat_map(|p| &p.art).find_map(|n| n.extras().mask.clone()).expect("a mask in the cell");
    let (area, lum) = mask_fills(&masked.art)[0];
    assert_eq!(area, Rect::new(0.0, 0.0, 300.0, 300.0));
    assert!((lum - 0.3).abs() < 0.01, "{lum}");
}

/// Past the functions an import reads in full, one that is the same at both ends looks like one
/// value for all: that is noted.
#[test]
fn a_transfer_function_read_only_at_its_ends_is_noted() {
    let g = first_extra(1);
    let group = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceGray >>", "0.5 g 0 0 50 50 re f");
    // 4v(1 - v): 0 at both ends.
    let arch = stream("/FunctionType 4 /Domain [0 1] /Range [0 1]", "{ dup 1 exch sub mul 4 mul }");
    let resources = format!("/ExtGState << /GS0 << /SMask << /Type /Mask /S /Luminosity /TR {} 0 R /G {g} 0 R >> >> >>", g + 1);
    let noted = |before: usize| {
        // The mask is read again wherever it is set in another place and painted through.
        let set: String = (1..=before).map(|i| format!("q 1 0 0 1 {i} 0 cm /GS0 gs 0 0 1 1 re f Q ")).collect();
        notes_transfer(&open_with(&one_page(&format!("{set}/GS0 gs 1 0 0 rg 0 0 100 100 re f"), &resources, &[&group, &arch]), |_| {}))
    };
    assert!(!noted(0));
    assert!(noted(crate::import_transfer::MAX_READS));
}

/// A luminosity mask used in an alpha mask and again in a luminosity mask has its transfer function read
/// once, so the last function that is read in full serves both.
#[test]
fn a_transfer_function_in_an_alpha_mask_is_not_read_again_outside_it() {
    let g = first_extra(1);
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceGray >>";
    let group = stream(form, "0.5 g 0 0 50 50 re f");
    let arch = stream("/FunctionType 4 /Domain [0 1] /Range [0 1]", "{ dup 1 exch sub mul 4 mul }");
    let inner = format!("/GS0 << /SMask << /Type /Mask /S /Luminosity /TR {} 0 R /G {g} 0 R >> >>", g + 1);
    let masked = stream(&format!("{form} /Resources << /ExtGState << {inner} >> >>"), "/GS0 gs 0.5 g 0 0 100 100 re f");
    let state = |name: &str, kind: &str| format!("/{name} << /SMask << /Type /Mask /S /{kind} /G {} 0 R >> >>", g + 2);
    let resources = format!("/ExtGState << {inner} {} {} >>", state("GS1", "Alpha"), state("GS2", "Luminosity"));
    let set: String = (1..crate::import_transfer::MAX_READS).map(|i| format!("q 1 0 0 1 {i} 0 cm /GS0 gs 0 0 1 1 re f Q ")).collect();
    let fill = "1 0 0 rg 0 0 100 100 re f";
    let content = format!("{set} q /GS1 gs {fill} Q /GS2 gs {fill}");
    assert!(!notes_transfer(&open_with(&one_page(&content, &resources, &[&group, &arch, &masked]), |_| {})));
}

// ---------- gray images ----------

/// A page drawing one image with dictionary entries `keys` and the hex samples `hex`.
fn image_page(keys: &str, hex: &str) -> Vec<u8> {
    let g = first_extra(1);
    let image = stream(&format!("/Type /XObject /Subtype /Image {keys} /Filter /ASCIIHexDecode"), &format!("{hex}>"));
    one_page("q 40 0 0 40 0 0 cm /Im0 Do Q", &format!("/XObject << /Im0 {g} 0 R >>"), &[&image])
}

/// The document's only image as it is stored: its channel layout and its samples.
fn stored_samples(d: &Document) -> (craft_image_codecs::ChannelLayout, Vec<u8>) {
    let blobs: Vec<&ImageBlob> = d.images.values().collect();
    let [blob] = blobs[..] else { panic!("one image expected, found {}", blobs.len()) };
    let img = craft_image_codecs::decode(&blob.bytes).unwrap();
    (img.layout(), img.into_data())
}

/// Stripes of 25, 50, 75 and 100 % black.
const GRAY_STRIPES: [u8; 4] = [0xBF, 0x7F, 0x40, 0x00];

/// A DeviceGray image comes in as a grayscale image of its own levels, not as RGB, whatever its
/// depth or Decode array, inline (`/CS /G`) too, and without a colorize paint (#11397). Gray
/// pixels of a DeviceRGB image stay RGB.
#[test]
fn device_gray_images_come_in_as_grayscale_images() {
    use craft_image_codecs::ChannelLayout::{Gray, Rgb};
    let d = open(&image_page("/Width 4 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", "BF7F4000"));
    assert_eq!(stored_samples(&d), (Gray, GRAY_STRIPES.to_vec()));
    let image = all(&d).into_iter().find(|n| matches!(n.kind, NodeKind::Image(_))).expect("an image");
    assert!(image.extras().colorize.is_none(), "not colorized");
    let inverted = open(&image_page("/Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 4 /Decode [1 0]", "F0"));
    assert_eq!(stored_samples(&inverted), (Gray, vec![0, 255]));
    let one_bit = open(&image_page("/Width 8 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 1", "A5"));
    assert_eq!(stored_samples(&one_bit), (Gray, vec![255, 0, 255, 0, 0, 255, 0, 255]));
    let two_bit = open(&image_page("/Width 4 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 2", "1B"));
    assert_eq!(stored_samples(&two_bit), (Gray, vec![0, 85, 170, 255]));
    let inline = open(&one_page("q 40 0 0 40 0 0 cm BI /W 2 /H 1 /CS /G /BPC 8 /F /AHx ID\n2080>\nEI Q", "", &[]));
    assert_eq!(stored_samples(&inline), (Gray, vec![0x20, 0x80]));
    let rgb = open(&image_page("/Width 2 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8", "404040808080"));
    assert_eq!(stored_samples(&rgb), (Rgb, vec![0x40, 0x40, 0x40, 0x80, 0x80, 0x80]));
}

/// A masked DeviceGray image read as RGB samples (4 bits a sample) comes in as gray with its
/// alpha, each level beside its own alpha (#11397).
#[test]
fn a_masked_device_gray_image_comes_in_as_gray_with_alpha() {
    let g = first_extra(1);
    let image = stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 4 /Filter /ASCIIHexDecode /SMask {} 0 R",
            g + 1
        ),
        "F0>",
    );
    let smask =
        stream("/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode", "40C0>");
    let d = open(&one_page("q 40 0 0 40 0 0 cm /Im0 Do Q", &format!("/XObject << /Im0 {g} 0 R >>"), &[&image, &smask]));
    assert_eq!(stored_samples(&d), (craft_image_codecs::ChannelLayout::GrayA, vec![255, 0x40, 0, 0xC0]));
}

/// A DeviceGray image drawn with transfer functions that tint its grays (ISO 32000-1 §10.5) keeps
/// the tinted colors as RGB.
#[test]
fn a_device_gray_image_tinted_by_transfer_functions_stays_rgb() {
    let identity = "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>";
    let half = "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0.5] /N 1 >>";
    let g = first_extra(1);
    let image =
        stream("/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode", "FF00>");
    let d = open(&one_page(
        "/GS0 gs q 40 0 0 40 0 0 cm /Im0 Do Q",
        &format!("/XObject << /Im0 {g} 0 R >> /ExtGState << /GS0 << /TR [{identity} {half} {identity} {identity}] >> >>"),
        &[&image],
    ));
    let (layout, px) = stored_samples(&d);
    assert_eq!(layout, craft_image_codecs::ChannelLayout::Rgb, "{px:?}");
    assert_ne!(px[0], px[1], "the green channel is halved: {px:?}");
}

/// A DeviceGray image opened from a PDF is written in DeviceGray again, with its levels, in an RGB
/// and in a CMYK document, so its grays print in black ink alone (#11397).
#[test]
fn a_device_gray_image_round_trips_as_device_gray() {
    let pdf = image_page("/Width 4 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", "BF7F4000");
    for mode in [vectorcraft_doc::ColorMode::Rgb, vectorcraft_doc::ColorMode::Cmyk] {
        let mut d = open(&pdf);
        d.color_mode = mode;
        let out = export(&d, &PdfOptions::uncompressed()).unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("/ColorSpace/DeviceGray") && !text.contains("/ColorSpace/DeviceRGB"), "{mode:?}");
        assert_eq!(stored_samples(&open(&out)), (craft_image_codecs::ChannelLayout::Gray, GRAY_STRIPES.to_vec()), "{mode:?}");
    }
}

// ---------- isolation and knockout ----------

/// A 50% group (isolated or not) holding a Multiply square over a backdrop.
fn half_group(isolate: bool) -> Document {
    let mut d = Document::new(100.0, 100.0);
    add(&mut d, rect(Rect::new(0.0, 0.0, 100.0, 100.0), Color::rgb(0.8, 0.6, 0.2)));
    let mut m = rect(Rect::new(20.0, 20.0, 80.0, 80.0), Color::rgb(0.5, 0.5, 1.0));
    (m.id, m.blend) = (d.alloc_id(), BlendMode::Multiply);
    let mut g = Node::group(NodeId(0), vec![Arc::new(m)]);
    (g.opacity, g.isolate) = (0.5, isolate);
    add(&mut d, g);
    d
}

#[test]
fn isolated_and_non_isolated_groups_round_trip() {
    // An isolated group of one path is that path, isolating the blending of its fill.
    let back = roundtrip(&half_group(true));
    let nodes = all(&back);
    assert!(nodes.iter().all(|n| !matches!(n.kind, NodeKind::Group { clip: false, .. })), "{nodes:?}");
    let isolated: Vec<&Node> = nodes.iter().filter(|n| n.isolate).collect();
    let [m] = isolated.as_slice() else { panic!("one isolated object: {nodes:?}") };
    assert!(m.extras().mask.is_none());
    assert!((m.opacity - 0.5).abs() < 0.01, "{}", m.opacity);
    assert_eq!((m.blend, m.appearance.fill().map(|f| f.blend)), (BlendMode::Normal, Some(BlendMode::Multiply)));
    // Not isolated: its 50% (a constant alpha mask in the file) is opacity again, here on the
    // only object inside, which blends with the backdrop as before.
    let back = roundtrip(&half_group(false));
    let nodes = all(&back);
    assert!(nodes.iter().all(|n| !n.isolate && n.extras().mask.is_none()));
    let m = nodes.iter().find(|n| n.blend == BlendMode::Multiply).unwrap();
    let opacity: f32 =
        nodes.iter().filter(|n| n.children().is_some_and(|c| c.iter().any(|c| c.id == m.id))).map(|g| g.opacity).product::<f32>() * m.opacity;
    assert!((opacity - 0.5).abs() < 0.01, "{opacity}");
}

#[test]
fn isolate_and_knockout_flags_of_a_group_are_kept() {
    let x = first_extra(1);
    let form = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /I true /K true >> /Resources << /ExtGState << /M << /BM /Multiply >> >> >>",
        "/M gs 1 0 0 rg 10 10 50 50 re f 0 0 1 rg 30 30 50 50 re f",
    );
    let d = open(&one_page("0 1 0 rg 0 0 100 100 re f /X0 Do", &format!("/XObject << /X0 {x} 0 R >>"), &[&form]));
    let groups: Vec<Node> = all(&d).into_iter().filter(|n| matches!(n.kind, NodeKind::Group { .. })).collect();
    let [g] = groups.as_slice() else { panic!("one group: {groups:?}") };
    assert!(g.isolate);
    assert_eq!(g.knockout, Knockout::On);
    assert_eq!(g.children().unwrap().len(), 2);
    // Without the flags, the form's group is just its art.
    let plain = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency >>",
        "1 0 0 rg 10 10 50 50 re f 0 0 1 rg 30 30 50 50 re f",
    );
    let d = open(&one_page("/X0 Do", &format!("/XObject << /X0 {x} 0 R >>"), &[&plain]));
    assert!(all(&d).iter().all(|n| !matches!(n.kind, NodeKind::Group { .. })));
}

/// An element of a knockout group knocks out all of the area it paints, whatever its constant alpha
/// (ISO 32000-1, 11.6.4.4): the red below half-opaque blue doesn't show through it.
#[test]
fn half_opaque_elements_of_a_knockout_group_knock_out_the_whole_area_they_paint() {
    let x = first_extra(1);
    // A filled rectangle, one that is stroked too, and one in a triangular clipping path.
    let form = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /K true >> /Resources << /ExtGState << /H << /ca 0.5 /CA 0.5 >> >> >>",
        "1 0 0 rg 0 0 100 100 re f /H gs 0 0 1 rg 0 0 1 RG 0 0 30 100 re f 8 w 40 10 20 80 re B q 70 0 m 100 0 l 85 100 l h W n 70 0 30 100 re f Q",
    );
    let d = open(&one_page("/X0 Do", &format!("/XObject << /X0 {x} 0 R >>"), &[&form]));
    let drawn = vectorcraft_testkit::raster::render_artboard(&d);
    // The stroke is from x = 36 to 44, half of it over the fill.
    for at in [15, 38, 42, 50, 85] {
        vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, [128, 128, 255], 4);
    }
    vectorcraft_testkit::raster::assert_rgb(&drawn, 33, 50, [255, 0, 0], 4);
}

/// A page that draws a yellow square, if `yellow`, and a form over it: a red square and then `ops`, a
/// knockout group or not, cut to the box from 0, 0 to `width`, 100. The graphics states /H and /Q are
/// 50% and 25% opaque, /M is 50% and multiplies, /S has a soft mask, 50% left of x = 30, and that of /I
/// is one image, 50% left of x = 50. /X1 is a group of a blue rectangle and a black one over its right
/// half.
fn drawn_in_a_form(knockout: bool, yellow: bool, width: u32, ops: &str) -> Document {
    let x = first_extra(1);
    let form = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 {width} 100] /Group << /S /Transparency /K {knockout} >> /Resources << /XObject << /X1 {} 0 R >> /ExtGState << /H << /ca 0.5 >> /Q << /ca 0.25 /BM /Normal >> /M << /ca 0.5 /BM /Multiply >> /S << /SMask << /S /Luminosity /G {} 0 R >> >> /I << /SMask << /S /Luminosity /G {} 0 R >> >> >> >>",
            x + 1,
            x + 2,
            x + 3
        ),
        &format!("1 0 0 rg 0 0 100 100 re f {ops}"),
    );
    let group =
        stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency >>", "0 0 1 rg 10 40 40 20 re f 0 g 30 40 20 20 re f");
    let [mask, image_mask] = ["0.5 g 0 0 30 100 re f 1 g 30 0 70 100 re f", "100 0 0 100 0 0 cm BI /W 2 /H 1 /BPC 8 /CS /G /F /AHx ID 80FF> EI"]
        .map(|ops| stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceGray >>", ops));
    let below = if yellow { "1 1 0 rg 0 0 100 100 re f" } else { "" };
    open(&one_page(&format!("{below} /X0 Do"), &format!("/XObject << /X0 {x} 0 R >>"), &[&form, &group, &mask, &image_mask]))
}

/// How many objects each clip group of `d` holds, its clipping path left out.
fn clip_groups(d: &Document) -> Vec<usize> {
    all(d).iter().filter(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })).map(|n| n.children().unwrap().len() - 1).collect()
}

/// How many objects each knockout group of `d` holds.
fn knockout_groups(d: &Document) -> Vec<usize> {
    all(d).iter().filter(|n| n.knockout == Knockout::On).map(|n| n.children().unwrap().len()).collect()
}

/// A clipping path within the page that cuts its top corners off.
const CORNERS_CUT: &str = "0 0 m 100 0 l 100 40 l 70 100 l 30 100 l 0 40 l h W n";

/// The same corners cut off by a triangle that reaches past the page. Art that does is clipped to the
/// page's box too.
const CORNERS_CUT_FROM_OUTSIDE: &str = "-20 0 m 120 0 l 50 140 l h W n";

/// Objects of different opacities or blend modes in a clipping path of a knockout group are elements of
/// that group, as those drawn with no clip are (ISO 32000-1, 8.5.4 and 11.4.6): each hides the art of the
/// group below it. Each case has the clip groups the objects open in, and the colors at 50 pt of the
/// height.
#[test]
fn objects_of_different_opacities_in_a_clip_replace_the_art_of_a_knockout_group_below_them() {
    let (red, half_blue, light_green) = ([255, 0, 0], [128, 128, 255], [191, 255, 191]);
    let blue = "/H gs 0 0 1 rg 10 40 40 20 re f";
    let green = "/Q gs 0 1 0 rg 30 40 40 20 re f";
    type Colors = Vec<(u32, [u8; 3])>;
    let cases: [(&str, bool, String, Vec<usize>, Colors); 6] = [
        (
            "two opacities",
            false,
            format!("q {CORNERS_CUT} {blue} {green} Q"),
            vec![1, 1],
            vec![(5, red), (20, half_blue), (40, light_green), (60, light_green), (80, red)],
        ),
        (
            // The first clip group is the page's box, round the knockout group.
            "a clip that reaches past the page",
            false,
            format!("q {CORNERS_CUT_FROM_OUTSIDE} {blue} {green} Q"),
            vec![1, 1, 1],
            vec![(5, red), (20, half_blue), (40, light_green), (60, light_green), (80, red)],
        ),
        (
            "an opaque object below",
            false,
            format!("q {CORNERS_CUT} 0 g 0 40 100 20 re f {blue} Q"),
            vec![1, 1],
            vec![(7, [0, 0, 0]), (20, half_blue), (80, [0, 0, 0])],
        ),
        (
            // The inner clip leaves the green right of x = 57.5.
            "a clip in a clip",
            false,
            format!("q {CORNERS_CUT} {blue} q 25 0 m 90 0 l 90 100 l h W n {green} Q Q"),
            vec![1, 1, 1],
            vec![(20, half_blue), (40, half_blue), (53, red), (65, light_green), (80, red)],
        ),
        (
            // Cyan multiplied with the yellow below the knockout group is green.
            "a blend mode",
            true,
            format!("q {CORNERS_CUT} /M gs 0 1 1 rg 10 40 40 20 re f {green} Q"),
            vec![1, 1],
            vec![(5, red), (20, [128, 255, 0]), (40, [191, 255, 0]), (60, [191, 255, 0])],
        ),
        (
            "a group",
            false,
            format!("q {CORNERS_CUT} {green} /H gs /X1 Do Q"),
            vec![1, 1],
            vec![(5, red), (20, half_blue), (40, [128, 128, 128]), (60, light_green), (80, red)],
        ),
    ];
    for (case, yellow, ops, clips, colors) in cases {
        let d = drawn_in_a_form(true, yellow, 100, &ops);
        assert_eq!(clip_groups(&d), clips, "{case}");
        // The red square, and each clip group that is in no other.
        assert_eq!(knockout_groups(&d), [3], "{case}");
        let drawn = vectorcraft_testkit::raster::render_artboard(&d);
        for (at, want) in colors {
            vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
        }
    }
}

/// An object with a soft mask in a clipping path of a knockout group hides the art of the group below it
/// where the mask lets half of it show too, as one drawn with no clip does. The mask's art is two
/// rectangles, or one image.
#[test]
fn a_masked_object_in_a_clip_replaces_the_art_of_a_knockout_group_below_it() {
    for (state, image) in [("S", false), ("I", true)] {
        let blue = format!("/{state} gs 0 0 1 rg 10 40 40 20 re f");
        let [clipped, open] = [format!("q {CORNERS_CUT} {blue} Q"), blue].map(|ops| drawn_in_a_form(true, false, 100, &ops));
        assert_eq!((clip_groups(&clipped), clip_groups(&open)), (vec![1], vec![]), "{state}");
        let mut masked = vec![];
        clipped.walk(|n| {
            if let Some(m) = &n.extras().mask {
                masked.push((n.is_container(), matches!(m.art.kind, NodeKind::Image(_))));
            }
        });
        assert_eq!(masked, [(true, image)], "{state}: the clip group has the mask, and the object in it none");
        let [clipped, open] = [clipped, open].map(|d| vectorcraft_testkit::raster::render_artboard(&d));
        for at in [5, 20, 40, 60] {
            vectorcraft_testkit::raster::assert_rgb(&clipped, at, 50, open.over_white(at, 50), 4);
        }
        let half = clipped.over_white(20, 50);
        assert!(half[0].abs_diff(half[1]) <= 4, "{state}: blue on white, with no red: {half:?}");
    }
}

/// How the knockout group of [`glyphs_in_a_knockout_group`] is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Round {
    /// Straight on the page.
    Page,
    /// In another knockout group, after the art given ([`UNDER`], [`BESIDE`], or none).
    Knockout(&'static str),
    /// The same, in a group between the two that does not knock out.
    PlainInKnockout(&'static str),
    /// Over a yellow square in a group that does not knock out, in a knockout group with [`BESIDE`].
    OverYellowInKnockout,
    /// A group that does not knock out instead, in a knockout group with [`BESIDE`].
    PlainAlone,
}

/// A green square over the whole page.
const UNDER: &str = "0 0.5 0 rg 0 0 100 100 re f";
/// A black square in the top right corner of the page, away from the glyphs.
const BESIDE: &str = "0 g 90 90 5 5 re f";

/// A page that draws a knockout group with `ops`, in `round`. /T3 is a Type 3 font whose glyphs a and b
/// are a blue square and a green one of the font's size, and whose glyph c is a yellow one with a 50%
/// white square of half its size on its middle. The graphics states /H and /Q are 50% and 25% opaque,
/// and /M multiplies. The page draws `below` under it all.
fn glyphs_in_a_knockout_group(below: &str, round: Round, ops: &str) -> Document {
    let x = first_extra(1);
    let group = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /K true >>";
    let own = if round == Round::PlainAlone { group.replace(" /K true", "") } else { group.to_string() };
    let inner = stream(
        &format!("{own} /Resources << /Font << /T3 {} 0 R >> /ExtGState << /H << /ca 0.5 >> /Q << /ca 0.25 >> /M << /BM /Multiply >> >> >>", x + 2),
        ops,
    );
    let (next, other) = match round {
        Round::Page => (x, ""),
        Round::Knockout(other) => (x, other),
        Round::PlainInKnockout(other) => (x + 6, other),
        Round::OverYellowInKnockout => (x + 6, BESIDE),
        Round::PlainAlone => (x, BESIDE),
    };
    let outer = stream(&format!("{group} /Resources << /XObject << /X1 {next} 0 R >> >>"), &format!("{other} /X1 Do"));
    let yellow = if round == Round::OverYellowInKnockout { "1 1 0 rg 0 0 100 100 re f" } else { "" };
    let plain = stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency >> /Resources << /XObject << /X1 {x} 0 R >> >>"),
        &format!("{yellow} /X1 Do"),
    );
    let font = format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a {} 0 R /b {} 0 R /c {} 0 R >> /Encoding << /Type /Encoding /Differences [97 /a /b /c] >> /FirstChar 97 /LastChar 99 /Widths [1000 1000 1000] /Resources << /ExtGState << /H << /ca 0.5 >> >> >> >>",
        x + 3,
        x + 4,
        x + 5
    );
    let [a, b] = ["0 0 1", "0 1 0"].map(|color| stream("", &format!("1000 0 d0 {color} rg 0 0 1000 1000 re f")));
    let c = stream("", "1000 0 d0 1 1 0 rg 0 0 1000 1000 re f /H gs 1 g 250 250 500 500 re f");
    let drawn = if round == Round::Page { x } else { x + 1 };
    open(&one_page(&format!("{below} /X0 Do"), &format!("/XObject << /X0 {drawn} 0 R >>"), &[&inner, &outer, &font, &a, &b, &c, &plain]))
}

/// The art of one glyph of a Type 3 font is one element of a knockout group: a see-through object in it
/// shows the glyph's own art below it, and not that of the group.
#[test]
fn the_objects_of_one_type3_glyph_show_through_each_other_in_a_knockout_group() {
    let (red, yellow, pale, green) = ([255, 0, 0], [255, 255, 0], [255, 255, 128], [0, 255, 0]);
    // The glyph c is from x = 10 to 30, and its white square from 15 to 25.
    let one = "BT /T3 20 Tf 10 40 Td (c) Tj ET";
    let two = "BT /T3 20 Tf 10 40 Td [(c) 0 (b)] TJ ET";
    for (below, beside) in [("", [255; 3]), ("1 0 0 rg 0 0 100 100 re f", red)] {
        for (glyphs, next) in [(one, beside), (two, green)] {
            let d = glyphs_in_a_knockout_group("", Round::Page, &format!("{below} {glyphs}"));
            let drawn = vectorcraft_testkit::raster::render_artboard(&d);
            for (at, want) in [(5, beside), (12, yellow), (20, pale), (28, yellow), (40, next), (60, beside)] {
                vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
            }
        }
    }
}

/// See-through glyphs of a Type 3 font in a group that does not knock out, in a knockout group, show
/// through each other.
#[test]
fn type3_glyphs_in_a_plain_group_in_a_knockout_group_show_through_each_other() {
    let d = glyphs_in_a_knockout_group("", Round::PlainAlone, "/H gs BT /T3 20 Tf 10 40 Td (a) Tj ET BT /T3 20 Tf 20 40 Td (b) Tj ET");
    let drawn = vectorcraft_testkit::raster::render_artboard(&d);
    // Half green over half blue on white.
    for (at, want) in [(5, [255; 3]), (15, [128, 128, 255]), (25, [64, 191, 128]), (35, [128, 255, 128]), (60, [255; 3])] {
        vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
    }
}

/// See-through glyphs of a Type 3 font, which open as a group of their art, are elements of the
/// knockout group they are drawn in: each replaces the art below it and the glyphs before it, whether a
/// clip cuts them or not.
#[test]
fn see_through_type3_glyphs_replace_the_art_of_a_knockout_group_below_them() {
    let (red, half_blue, half_green, light_green) = ([255, 0, 0], [128, 128, 255], [128, 255, 128], [191, 255, 191]);
    // The first glyph is from x = 10 to 30, and the second from 20 to 40 or from 30 to 50.
    let one_opacity = "/H gs BT /T3 20 Tf 10 40 Td [(a) 500 (b)] TJ ET";
    let two = "BT /T3 20 Tf 10 40 Td /H gs (a) Tj /Q gs (b) Tj ET";
    for clip in ["", CORNERS_CUT] {
        for (glyphs, colors) in [
            (one_opacity, [(5, red), (15, half_blue), (25, half_green), (35, half_green), (60, red)]),
            (two, [(5, red), (20, half_blue), (40, light_green), (45, light_green), (60, red)]),
        ] {
            let d = glyphs_in_a_knockout_group("", Round::Page, &format!("1 0 0 rg 0 0 100 100 re f q {clip} {glyphs} Q"));
            let drawn = vectorcraft_testkit::raster::render_artboard(&d);
            for (at, want) in colors {
                vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
            }
            if clip.is_empty() {
                let mut groups = all(&d);
                groups.retain(|n| n.name.as_deref() == Some("<g>"));
                assert!(!groups.is_empty(), "{glyphs}");
                for g in groups {
                    assert!(g.passes_knockout_through(), "{glyphs}: the group of the glyphs stays neutral");
                }
            }
        }
    }
}

/// Glyphs of a Type 3 font that are all the art of a knockout group, or beside other art of it, replace
/// each other, and the art of a knockout group round it. The outer group has art below the glyphs, art
/// beside them, or no other art.
#[test]
fn type3_glyphs_in_a_knockout_group_replace_each_other_and_the_art_round_it_below_them() {
    let one_opacity = "/H gs BT /T3 20 Tf 10 40 Td [(a) 500 (b)] TJ ET";
    let two = "BT /T3 20 Tf 10 40 Td /H gs (a) Tj /Q gs (b) Tj ET";
    let (dark, white, half_blue, half_green, light_green) = ([0, 128, 0], [255; 3], [128, 128, 255], [128, 255, 128], [191, 255, 191]);
    let rounds = [
        (Round::Page, white),
        (Round::Knockout(UNDER), dark),
        (Round::Knockout(BESIDE), white),
        (Round::Knockout(""), white),
        (Round::PlainInKnockout(UNDER), dark),
        (Round::PlainInKnockout(BESIDE), white),
        (Round::PlainInKnockout(""), white),
    ];
    for (round, beside) in rounds {
        for clip in ["", CORNERS_CUT] {
            for (glyphs, colors) in [
                (one_opacity, [(5, beside), (15, half_blue), (25, half_green), (35, half_green), (60, beside)]),
                (two, [(5, beside), (20, half_blue), (40, light_green), (45, light_green), (60, beside)]),
            ] {
                for other in ["", "0 g 90 90 5 5 re f"] {
                    let d = glyphs_in_a_knockout_group("", round, &format!("{other} q {clip} {glyphs} Q"));
                    let drawn = vectorcraft_testkit::raster::render_artboard(&d);
                    for (at, want) in colors {
                        vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
                    }
                }
            }
        }
    }
}

/// Glyphs of a Type 3 font that are all the art of a knockout group blend with the page below it, also
/// when it is in another knockout group, or in a group in one, and replace each other, whether a clip cuts
/// them or not.
#[test]
fn blended_type3_glyphs_alone_in_a_knockout_group_blend_with_the_page() {
    let (yellow, dark) = ([255, 255, 0], [0, 128, 0]);
    let rounds = [
        (Round::Page, 1, yellow),
        (Round::Knockout(UNDER), 2, dark),
        (Round::Knockout(BESIDE), 2, yellow),
        (Round::Knockout(""), 1, yellow),
        (Round::PlainInKnockout(UNDER), 2, dark),
        (Round::PlainInKnockout(BESIDE), 2, yellow),
        (Round::PlainInKnockout(""), 1, yellow),
    ];
    for (round, elements, beside) in rounds {
        for clip in ["", CORNERS_CUT] {
            let glyphs = format!("q {clip} /M gs BT /T3 20 Tf 10 40 Td [(a) 500 (b)] TJ ET Q");
            let d = glyphs_in_a_knockout_group("1 1 0 rg 0 0 100 100 re f", round, &glyphs);
            assert_eq!(knockout_groups(&d), [elements], "{round:?}: the glyphs are one group");
            let drawn = vectorcraft_testkit::raster::render_artboard(&d);
            // Blue multiplied with yellow is black, and green stays.
            for (at, want) in [(5, beside), (15, [0, 0, 0]), (25, [0, 255, 0]), (35, [0, 255, 0]), (60, beside)] {
                vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
            }
        }
    }
}

/// Blended glyphs of a Type 3 font that are all the art of a knockout group blend with the art below them
/// in a group round it that does not knock out, in another knockout group.
#[test]
fn blended_type3_glyphs_blend_with_the_art_of_a_group_between_two_knockout_groups() {
    let d = glyphs_in_a_knockout_group("", Round::OverYellowInKnockout, "/M gs BT /T3 20 Tf 10 40 Td [(a) 0 (b)] TJ ET");
    let drawn = vectorcraft_testkit::raster::render_artboard(&d);
    let yellow = [255, 255, 0];
    // Blue multiplied with yellow is black, and green stays.
    for (at, want) in [(5, yellow), (20, [0, 0, 0]), (40, [0, 255, 0]), (60, yellow)] {
        vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
    }
}

/// The box of a knockout group's form, and clips in it, that hold all of its art go round the knockout
/// group, whose elements replace each other.
#[test]
fn a_clip_round_all_the_art_of_a_knockout_group_keeps_it_knocking_out() {
    let art = "/H gs 0 0 1 rg 10 40 40 20 re f /Q gs 0 1 0 rg 30 40 40 20 re f";
    let d = drawn_in_a_form(true, false, 60, art);
    assert_eq!((clip_groups(&d), knockout_groups(&d)), (vec![1], vec![3]), "the knockout group, and the three objects in it");
    let drawn = vectorcraft_testkit::raster::render_artboard(&d);
    for (at, want) in [(5, [255, 0, 0]), (20, [128, 128, 255]), (40, [191, 255, 191]), (55, [191, 255, 191]), (80, [255, 255, 255])] {
        vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
    }
    // One object in the box has nothing to knock out.
    let d = drawn_in_a_form(true, false, 60, "");
    assert_eq!((clip_groups(&d), knockout_groups(&d)), (vec![1], vec![]));
}

/// Objects of a group that a knockout group's form draws are one element of the knockout group together,
/// and show through each other (ISO 32000-1, 11.4.6), whether the box of the form is a clip round them
/// or holds them.
#[test]
fn a_group_in_the_box_of_a_knockout_group_does_not_knock_itself_out() {
    let x = first_extra(1);
    for (knockout_width, isolated) in [(60, true), (60, false), (100, true), (100, false)] {
        let form = stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 {knockout_width} 100] /Group << /S /Transparency /K true >> /Resources << /XObject << /X1 {} 0 R >> >>",
                x + 1
            ),
            "/X1 Do",
        );
        // The box of the group holds its art, or cuts it too.
        for width in [100, 55] {
            let case = format!("{knockout_width}, {isolated}, {width}");
            let d = open(&one_page("/X0 Do", &format!("/XObject << /X0 {x} 0 R >>"), &[&form, &two_in_a_group(width, isolated, 0.5)]));
            assert!(knockout_groups(&d).is_empty(), "{case}");
            assert!(all(&d).iter().all(|n| n.knockout == Knockout::Neutral), "{case}: the group's objects, without the group");
            let drawn = vectorcraft_testkit::raster::render_artboard(&d);
            for (at, want) in [(20, [255, 128, 128]), (40, [128, 64, 191]), (52, [128, 128, 255])] {
                vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
            }
        }
    }
}

/// A group among other elements in the box of a knockout group's form does not keep them from knocking
/// each other out. It stays one element when its objects show through each other and no art of the
/// knockout group is below it.
#[test]
fn elements_beside_a_group_in_the_box_of_a_knockout_group_replace_each_other() {
    let x = first_extra(1);
    let form = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 60 100] /Group << /S /Transparency /K true >> /Resources << /XObject << /X1 {} 0 R >> /ExtGState << /Q << /ca 0.25 >> >> >>",
            x + 1
        ),
        "0 g 10 70 20 20 re f /X1 Do /Q gs 0 1 0 rg 10 70 20 20 re f",
    );
    for isolated in [true, false] {
        for (opacity, elements, over) in [(0.5, 3, [128, 64, 191]), (1.0, 4, [0, 0, 255])] {
            let case = format!("{isolated}, {opacity}");
            let d = open(&one_page("/X0 Do", &format!("/XObject << /X0 {x} 0 R >>"), &[&form, &two_in_a_group(100, isolated, opacity)]));
            assert_eq!((clip_groups(&d), knockout_groups(&d)), (vec![1], vec![elements]), "{case}");
            let drawn = vectorcraft_testkit::raster::render_artboard(&d);
            // Green on white and not on the black square, and the blue rectangle over the red one.
            for (at, want) in [((20, 20), [191, 255, 191]), ((40, 50), over), ((70, 50), [255, 255, 255])] {
                vectorcraft_testkit::raster::assert_rgb(&drawn, at.0, at.1, want, 4);
            }
        }
    }
}

/// Does the import say that it took a group of a knockout group apart?
fn notes_group_taken_apart(r: &ImportReport) -> bool {
    r.warnings.iter().any(|w| w.contains("was taken apart"))
}

/// The objects of a group over other art of its knockout group are elements of that group: none of the
/// art below shows through them, whether the box of the form cuts the art or not. The import says so.
#[test]
fn a_see_through_group_over_other_art_of_a_knockout_group_replaces_it() {
    let x = first_extra(1);
    for (width, isolated) in [(60, true), (60, false), (100, true), (100, false)] {
        let form = stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 {width} 100] /Group << /S /Transparency /K true >> /Resources << /XObject << /X1 {} 0 R >> >>",
                x + 1
            ),
            "0 0.5 0 rg 0 0 100 100 re f /X1 Do",
        );
        let r = open_with(&one_page("/X0 Do", &format!("/XObject << /X0 {x} 0 R >>"), &[&form, &two_in_a_group(100, isolated, 0.5)]), |_| {});
        assert!(notes_group_taken_apart(&r), "{width}, {isolated}: {:?}", r.warnings);
        let d = r.document;
        assert_eq!(knockout_groups(&d), [3], "{width}, {isolated}");
        let drawn = vectorcraft_testkit::raster::render_artboard(&d);
        // Red alone, and blue in place of it, on white with no green.
        for (at, want) in [(5, [0, 128, 0]), (20, [255, 128, 128]), (40, [128, 128, 255])] {
            vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
        }
    }
}

/// Art that leaves the place of a group free, round it or cut away by a clip, is not below it.
#[test]
fn art_beside_a_see_through_group_in_a_knockout_group_leaves_it_whole() {
    let x = first_extra(1);
    for (beside, elements) in [("0 g 0 0 5 5 re f 80 90 10 10 re f", 3), ("q 0 0 m 5 0 l 8 100 l 0 100 l h W n 0 g 0 0 100 100 re f Q", 2)] {
        let form = stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /K true >> /Resources << /XObject << /X1 {} 0 R >> >>",
                x + 1
            ),
            &format!("{beside} /X1 Do"),
        );
        let r = open_with(&one_page("/X0 Do", &format!("/XObject << /X0 {x} 0 R >>"), &[&form, &two_in_a_group(100, false, 0.5)]), |_| {});
        assert!(!notes_group_taken_apart(&r), "{beside}: {:?}", r.warnings);
        let d = r.document;
        assert_eq!(knockout_groups(&d), [elements], "{beside}");
        let drawn = vectorcraft_testkit::raster::render_artboard(&d);
        for (at, want) in [(20, [255, 128, 128]), (40, [128, 64, 191])] {
            vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
        }
    }
}

/// A group none of whose objects lets the art below it show stays whole: that art is in a gap between
/// them, or an opaque object of the group is between the two.
#[test]
fn a_group_that_hides_the_art_below_it_in_a_knockout_group_stays_whole() {
    let x = first_extra(1);
    type Colors = [(u32, [u8; 3]); 3];
    let cases: [(&str, &str, &str, Colors); 2] = [
        (
            "a gap",
            "0 g 60 40 10 20 re f",
            "/H gs 1 0 0 rg 10 40 40 20 re f 0 0 1 rg 30 40 20 20 re f 80 40 10 20 re f",
            [(40, [128, 64, 191]), (65, [0, 0, 0]), (85, [128, 128, 255])],
        ),
        (
            "an opaque object",
            "0 0.5 0 rg 0 0 100 100 re f",
            "1 1 0 rg 10 30 60 40 re f /H gs 0 0 1 rg 20 40 30 20 re f",
            [(5, [0, 128, 0]), (15, [255, 255, 0]), (40, [128, 128, 128])],
        ),
    ];
    for (case, below, ops, colors) in cases {
        let form = stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /K true >> /Resources << /XObject << /X1 {} 0 R >> >>",
                x + 1
            ),
            &format!("{below} /X1 Do"),
        );
        let group = stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency >> /Resources << /ExtGState << /H << /ca 0.5 >> >> >>",
            ops,
        );
        let d = open(&one_page("/X0 Do", &format!("/XObject << /X0 {x} 0 R >>"), &[&form, &group]));
        assert_eq!(knockout_groups(&d), [2], "{case}");
        let drawn = vectorcraft_testkit::raster::render_artboard(&d);
        for (at, want) in colors {
            vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
        }
    }
}

/// The art of a group between two knockout groups shows through the elements of the inner one, which
/// are drawn on it (ISO 32000-1, 11.4.6).
#[test]
fn a_group_between_two_knockout_groups_shows_through_the_inner_one() {
    let x = first_extra(1);
    let form = |knockout: bool, next: usize, ops: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /K {knockout} >> /Resources << /XObject << /X1 {} 0 R >> >>",
                x + next
            ),
            ops,
        )
    };
    let outer = form(true, 1, "0 g 90 90 5 5 re f /X1 Do");
    let between = form(false, 2, "0 0.5 0 rg 0 0 80 80 re f /X1 Do");
    let inner = form(true, 3, "0 g 0 0 5 5 re f /X1 Do");
    let d = open(&one_page("/X0 Do", &format!("/XObject << /X0 {x} 0 R >>"), &[&outer, &between, &inner, &two_in_a_group(100, false, 0.5)]));
    assert_eq!(knockout_groups(&d), [2, 2]);
    let drawn = vectorcraft_testkit::raster::render_artboard(&d);
    // Half of red on the green, and half of blue on both.
    for (at, want) in [(5, [0, 128, 0]), (20, [128, 64, 0]), (40, [64, 32, 128])] {
        vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
    }
}

/// A group in a knockout group that is in another one replaces the art of the outer one below it too.
#[test]
fn a_see_through_group_two_knockout_groups_deep_replaces_the_art_of_both() {
    let x = first_extra(1);
    let form = |ops: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /K true >> /Resources << /XObject << /X1 {} 0 R /X2 {} 0 R >> /ExtGState << /Q << /ca 0.25 >> >> >>",
                x + 1,
                x + 2
            ),
            ops,
        )
    };
    let (outer, inner) = (form("0 0.5 0 rg 0 0 100 100 re f /X1 Do"), form("/X2 Do /Q gs 1 1 0 rg 70 40 20 20 re f"));
    let d = open(&one_page("/X0 Do", &format!("/XObject << /X0 {x} 0 R >>"), &[&outer, &inner, &two_in_a_group(100, false, 0.5)]));
    assert_eq!(knockout_groups(&d), [4], "the square, and the elements of the inner group");
    let drawn = vectorcraft_testkit::raster::render_artboard(&d);
    for (at, want) in [(5, [0, 128, 0]), (20, [255, 128, 128]), (40, [128, 128, 255]), (80, [255, 255, 191])] {
        vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
    }
}

/// Objects two clips deep in a group beside other art of it show through each other too.
#[test]
fn objects_in_clips_of_a_group_in_a_knockout_group_show_through_each_other() {
    let x = first_extra(1);
    let form = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 60 100] /Group << /S /Transparency /K true >> /Resources << /XObject << /X1 {} 0 R >> >>",
            x + 1
        ),
        "0 g 10 70 20 20 re f /X1 Do",
    );
    let group = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency >> /Resources << /ExtGState << /H << /ca 0.5 >> >> >>",
        &format!(
            "0 g 10 10 20 20 re f q {CORNERS_CUT} 0 30 m 45 30 l 45 70 l 0 70 l h W n /H gs 1 0 0 rg 10 40 40 20 re f 0 0 1 rg 30 40 40 20 re f Q"
        ),
    );
    let d = open(&one_page("/X0 Do", &format!("/XObject << /X0 {x} 0 R >>"), &[&form, &group]));
    assert_eq!(knockout_groups(&d), [2], "the black square and the group");
    let drawn = vectorcraft_testkit::raster::render_artboard(&d);
    for (at, want) in [(20, [255, 128, 128]), (40, [128, 64, 191]), (55, [255, 255, 255])] {
        vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
    }
}

/// The form of a group, cut to the box from 0, 0 to `width`, 100, that does not knock out: a red
/// rectangle and a blue one over its right half, both as opaque as `opacity`. The reader draws one that
/// is not `isolated` without a layer.
fn two_in_a_group(width: u32, isolated: bool, opacity: f32) -> String {
    stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 {width} 100] /Group << /S /Transparency /I {isolated} >> /Resources << /ExtGState << /H << /ca {opacity} >> >> >>"
        ),
        "/H gs 1 0 0 rg 10 40 40 20 re f 0 0 1 rg 30 40 40 20 re f",
    )
}

/// The clip round the art of a knockout group that is an element of another knockout group makes no
/// element of its own either.
#[test]
fn a_clipped_knockout_group_in_a_knockout_group_replaces_the_art_below_it() {
    let x = first_extra(1);
    let outer = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /K true >> /Resources << /XObject << /X1 {} 0 R >> >>",
            x + 1
        ),
        "1 0 0 rg 0 0 100 100 re f /X1 Do",
    );
    let inner = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 60 100] /Group << /S /Transparency /K true >> /Resources << /ExtGState << /H << /ca 0.5 >> /Q << /ca 0.25 >> >> >>",
        "/H gs 0 0 1 rg 10 40 40 20 re f /Q gs 0 1 0 rg 30 40 40 20 re f",
    );
    let d = open(&one_page("/X0 Do", &format!("/XObject << /X0 {x} 0 R >>"), &[&outer, &inner]));
    assert_eq!((clip_groups(&d), knockout_groups(&d)), (vec![1, 1], vec![3]));
    let drawn = vectorcraft_testkit::raster::render_artboard(&d);
    for (at, want) in [(5, [255, 0, 0]), (20, [128, 128, 255]), (40, [191, 255, 191]), (55, [191, 255, 191]), (80, [255, 0, 0])] {
        vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
    }
}

/// The contents of a knockout group in another one replace the art below it also when they all have the
/// same opacity, whether the box of the inner form cuts them or not.
#[test]
fn a_knockout_group_of_one_opacity_in_a_knockout_group_replaces_the_art_below_it() {
    let x = first_extra(1);
    let outer = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /K true >> /Resources << /XObject << /X1 {} 0 R >> >>",
            x + 1
        ),
        "0 0.5 0 rg 0 0 100 100 re f /X1 Do",
    );
    for (width, clips, at_60) in [(100, vec![], [128, 128, 255]), (55, vec![1], [0, 128, 0])] {
        let inner = stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 {width} 100] /Group << /S /Transparency /K true >> /Resources << /ExtGState << /H << /ca 0.5 >> >> >>"
            ),
            "/H gs 1 0 0 rg 10 40 40 20 re f 0 0 1 rg 30 40 40 20 re f",
        );
        let d = open(&one_page("/X0 Do", &format!("/XObject << /X0 {x} 0 R >>"), &[&outer, &inner]));
        assert_eq!((clip_groups(&d), knockout_groups(&d)), (clips, vec![2, 2]), "{width}");
        let drawn = vectorcraft_testkit::raster::render_artboard(&d);
        // Red alone, and blue in place of it, on white with no green.
        for (at, want) in [(5, [0, 128, 0]), (20, [255, 128, 128]), (40, [128, 128, 255]), (60, at_60), (80, [0, 128, 0])] {
            vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
        }
    }
}

/// A page that draws `below` and then the first of `forms`, each a transparency group: whether it knocks
/// out, the width of its box, and what it draws, where /X1 is the second of them, /X2 the third and so on.
/// The graphics states /H and /Q are 50% and 25% opaque in Normal mode, /M multiplies, /HM and /QM do both,
/// and /S has a soft mask, 50% left of x = 30.
fn forms_in_each_other(below: &str, forms: &[(bool, u32, &str)]) -> Document {
    let x = first_extra(1);
    let next: String = (1..forms.len()).map(|i| format!("/X{i} {} 0 R ", x + i)).collect();
    let states = format!(
        "/H << /ca 0.5 /BM /Normal >> /Q << /ca 0.25 /BM /Normal >> /M << /ca 1 /BM /Multiply >> /HM << /ca 0.5 /BM /Multiply >> /QM << /ca 0.25 /BM /Multiply >> /S << /SMask << /S /Luminosity /G {} 0 R >> >>",
        x + forms.len()
    );
    let form = |(knockout, width, ops): &(bool, u32, &str)| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 {width} 100] /Group << /S /Transparency /K {knockout} >> /Resources << /XObject << {next} >> /ExtGState << {states} >> >>"
            ),
            ops,
        )
    };
    let mut objects: Vec<String> = forms.iter().map(form).collect();
    objects.push(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceGray >>",
        "0.5 g 0 0 30 100 re f 1 g 30 0 70 100 re f",
    ));
    let objects: Vec<&str> = objects.iter().map(String::as_str).collect();
    open(&one_page(&format!("{below} /X0 Do"), &format!("/XObject << /X0 {x} 0 R >>"), &objects))
}

/// The blend mode of a form in a knockout group reaches the page also when its only art is a group with a
/// soft mask.
#[test]
fn a_blended_form_round_a_masked_group_in_a_knockout_group_blends_with_the_page() {
    let squares = "0 0 1 rg 10 40 40 20 re f 0 1 1 rg 30 40 40 20 re f";
    let outer = format!("{BESIDE} /M gs /X1 Do");
    let d = forms_in_each_other("1 1 0 rg 0 0 100 100 re f", &[(true, 100, &outer), (true, 100, "/S gs /X2 Do"), (true, 100, squares)]);
    let drawn = vectorcraft_testkit::raster::render_artboard(&d);
    // Multiplied with the yellow (1, 1, 0), blue is (0, 0, 0), at 50% in the mask on the yellow
    // (0.5, 0.5, 0). Cyan, where the mask shows all, is (0, 1, 0).
    for (at, want) in [(7, [255, 255, 0]), (20, [128, 128, 0]), (40, [0, 255, 0]), (60, [0, 255, 0]), (80, [255, 255, 0])] {
        vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
    }
}

/// A form with a soft mask or an opacity whose only art is another group replaces the art of the knockout
/// group it is in, whatever the opacity of that art (ISO 32000-1, 11.4.6 and 11.6.4.4): it is one element
/// of that group, whose shape the mask and the opacities leave as it is. The other group knocks out, or
/// has the opacity of its own. The box of the form holds the art, or cuts it.
#[test]
fn a_masked_form_round_one_group_replaces_the_art_of_a_knockout_group_below_it() {
    let squares = "0 0 1 rg 10 40 40 20 re f 0 1 0 rg 30 40 40 20 re f";
    let see_through = format!("/H gs {squares}");
    // Blue is at 25% on white where the mask or the form has 50%, 255 - 0.25 * 255 = 191, and green at 50%
    // or 25%. Neither mixes with the other, nor with the art below.
    let states = [("S", [191, 191, 255], [128, 255, 128]), ("H", [191, 191, 255], [191, 255, 191])];
    for (other, beside) in [(UNDER, [0, 128, 0]), (BESIDE, [255; 3]), ("", [255; 3])] {
        for (state, blue, green) in states {
            for (inner_knocks_out, draw, art) in [(true, "/X2 Do", see_through.as_str()), (false, "/H gs /X2 Do", squares)] {
                for (knockout, width) in [(true, 100), (true, 65), (false, 100), (false, 65)] {
                    let outer = format!("{other} /{state} gs /X1 Do");
                    let d = forms_in_each_other("", &[(true, 100, &outer), (knockout, width, draw), (inner_knocks_out, 100, art)]);
                    let drawn = vectorcraft_testkit::raster::render_artboard(&d);
                    let cut = if width == 65 { beside } else { green };
                    for (at, want) in [(7, beside), (20, blue), (40, green), (60, green), (68, cut), (80, beside)] {
                        vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
                    }
                }
            }
        }
    }
}

/// The contents of a knockout group in another one blend with the page below both (ISO 32000-1, 11.4.6),
/// also when they all have the same opacity, or their group has it. A clip cuts them or not.
#[test]
fn blended_objects_of_a_knockout_group_in_a_knockout_group_reach_the_page() {
    let yellow = "1 1 0 rg 0 0 100 100 re f";
    let blue_and_cyan = "0 0 1 rg 10 40 40 20 re f 0 1 1 rg 30 40 40 20 re f";
    // Multiplied with the yellow (1, 1, 0), blue is (0, 0, 0) and cyan (0, 1, 0). At 50% on the yellow
    // they are (0.5, 0.5, 0) and (0.5, 1, 0). The cyan has the blue below it knocked out.
    let half = ([128, 128, 0], [128, 255, 0]);
    let opaque = ([0, 0, 0], [0, 255, 0]);
    for (other, beside) in [(UNDER, [0, 128, 0]), (BESIDE, [255, 255, 0]), ("", [255, 255, 0])] {
        for (outer, inner, (blue, cyan)) in [("", "/HM", half), ("/H gs", "/M", half), ("", "/M", opaque)] {
            for clip in ["", CORNERS_CUT] {
                let outer = format!("{other} {outer} /X1 Do");
                let d = forms_in_each_other(yellow, &[(true, 100, &outer), (true, 100, &format!("{clip} {inner} gs {blue_and_cyan}"))]);
                let drawn = vectorcraft_testkit::raster::render_artboard(&d);
                for (at, want) in [(7, beside), (20, blue), (40, cyan), (60, cyan), (80, beside)] {
                    vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
                }
            }
        }
        // Blue and green glyphs and a cyan rectangle beside them: green multiplied with the yellow is
        // green, (0.5, 1, 0) at 50% on it.
        let ops = "/H gs /M gs BT /T3 20 Tf 10 40 Td (ab) Tj ET 0 1 1 rg 60 40 20 20 re f";
        let drawn = vectorcraft_testkit::raster::render_artboard(&glyphs_in_a_knockout_group(yellow, Round::Knockout(other), ops));
        for (at, want) in [(5, beside), (20, half.0), (40, half.1), (55, beside), (70, half.1), (85, beside)] {
            vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
        }
    }
}

/// A yellow page with a form over it, a knockout group or not: a magenta square and then `ops`. /X1 is a
/// group of `inner` that does not knock out. Everything else is cyan: the patterns and shadings /L, an
/// axial gradient from x = 15 to 45 only, /R, a radial one in a circle of that width, /T, a mesh of two
/// triangles that make the rectangle from 15, 30 to 45, 70, and /O, a mesh of one triangle that covers
/// x = 12 to 88 up to y = 60. The graphics state /M multiplies, /H is 50% opaque, /HM is both,
/// and /SM multiplies through a soft mask that is 50% left of x = 30.
fn shadings_in_a_form(knockout: bool, ops: &str, inner: &str) -> Document {
    let x = first_extra(1);
    let gradient = |kind: u32, coords: &str| {
        format!(
            "<< /ShadingType {kind} /ColorSpace /DeviceRGB /Coords [{coords}] /Extend [false false] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 1 1] /C1 [0 1 1] /N 1 >> >>"
        )
    };
    let shadings =
        [("L", gradient(2, "15 0 45 0")), ("R", gradient(3, "30 50 0 30 50 15")), ("T", format!("{} 0 R", x + 3)), ("O", format!("{} 0 R", x + 4))];
    let named: String = shadings.iter().map(|(name, sh)| format!("/{name} {sh} ")).collect();
    let patterns: String = shadings.iter().map(|(name, sh)| format!("/{name} << /PatternType 2 /Shading {sh} >> ")).collect();
    let form = |knockout: bool, ops: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /K {knockout} >> /Resources << /XObject << /X1 {} 0 R >> /Shading << {named} >> /Pattern << {patterns} >> /ExtGState << /M << /BM /Multiply >> /H << /ca 0.5 /CA 0.5 >> /HM << /ca 0.5 /CA 0.5 /BM /Multiply >> /SM << /BM /Multiply /SMask << /S /Luminosity /G {} 0 R >> >> >> >>",
                x + 1,
                x + 2
            ),
            ops,
        )
    };
    let mask = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceGray >>",
        "0.5 g 0 0 30 100 re f 1 g 30 0 70 100 re f",
    );
    let mesh = |corners: &[[u8; 2]]| stream(TRIANGLE_MESH, &hex(&corners.iter().flat_map(|[x, y]| [0, *x, *y, 0, 255, 255]).collect::<Vec<u8>>()));
    let two = mesh(&[[15, 30], [45, 30], [45, 70], [15, 30], [45, 70], [15, 70]]);
    let one = mesh(&[[0, 0], [100, 0], [50, 250]]);
    let outer = form(knockout, &format!("1 0 1 rg 0 0 100 100 re f {ops}"));
    let extra = [&outer, &form(false, inner), &mask, &two, &one];
    open(&one_page("1 1 0 rg 0 0 100 100 re f /X0 Do", &format!("/XObject << /X0 {x} 0 R >>"), &extra.map(String::as_str)))
}

/// What paints x = 15 to 45 of [`shadings_in_a_form`] at 50 pt of the height, and opens as a group: a
/// gradient in a clip group of the area it paints, and a mesh of several patches or in a clip group.
const BOUNDED_SHADINGS: [&str; 9] = [
    "/Pattern cs /L scn 10 40 40 20 re f",
    "/Pattern cs /R scn 10 40 40 20 re f",
    "/Pattern cs /T scn 10 25 40 50 re f",
    "/Pattern cs /T scn 10 40 40 20 re f",
    "/Pattern cs /O scn 15 40 30 20 re f",
    "/Pattern CS /L SCN 20 w 10 50 m 50 50 l S",
    "/Pattern CS /T SCN 20 w 10 50 m 50 50 l S",
    "10 40 40 20 re W n /L sh",
    "/T sh",
];

/// How many objects of `d` multiply.
fn multiplied(d: &Document) -> usize {
    all(d).iter().filter(|n| n.blend == BlendMode::Multiply).count()
}

/// A gradient that does not extend past its ends and a mesh blend with the art below them as one object, in
/// the blend mode of the graphics state (ISO 32000-1, 11.3.5 and 11.6.3), at its opacity and through its
/// soft mask, whether a clip cuts them or not. In a knockout group they replace the art of the group below
/// them and blend with what is below the group (11.4.6).
#[test]
fn gradients_and_meshes_that_open_as_groups_keep_the_blend_mode_of_the_graphics_state() {
    // Cyan (0, 1, 1) multiplied with the magenta (1, 0, 1) is (0, 0, 1), and with the yellow (1, 1, 0) of
    // the page (0, 1, 0). At 50% that is (0.5, 0, 1) on the magenta and (0.5, 1, 0) on the yellow.
    let (blue, half_blue) = ([0, 0, 255], [128, 0, 255]);
    let (green, half_green) = ([0, 255, 0], [128, 255, 0]);
    // The graphics state and the colors at x = 20 and 40.
    let cases = [
        (false, "M", [blue, blue]),
        (false, "HM", [half_blue, half_blue]),
        (false, "SM", [half_blue, blue]),
        (true, "M", [green, green]),
        (true, "HM", [half_green, half_green]),
    ];
    for shading in BOUNDED_SHADINGS {
        for (knockout, state, [left, right]) in cases {
            for clip in ["", CORNERS_CUT] {
                let d = shadings_in_a_form(knockout, &format!("q {clip} /{state} gs {shading} Q"), "");
                assert_eq!(multiplied(&d), 1, "{shading} in {state}, {knockout}: the blend mode is there once");
                let drawn = vectorcraft_testkit::raster::render_artboard(&d);
                for (at, want) in [(7, [255, 0, 255]), (20, left), (40, right), (55, [255, 0, 255])] {
                    vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
                }
            }
        }
    }
}

/// In a knockout group the object that has the blend mode of such a gradient or mesh has the soft mask of
/// the graphics state too: neither is left inside the element.
#[test]
fn a_masked_gradient_or_mesh_in_a_knockout_group_has_its_mask_and_blend_mode_on_one_object() {
    for shading in BOUNDED_SHADINGS {
        for clip in ["", CORNERS_CUT] {
            let d = shadings_in_a_form(true, &format!("q {clip} /SM gs {shading} Q"), "");
            assert_eq!(multiplied(&d), 1, "{shading}");
            assert_eq!(the_mask(&d).0.blend, BlendMode::Multiply, "{shading}");
        }
    }
}

/// A blended gradient or mesh that is all the art of a form drawn at 50% blends with the art below the
/// form, and with the page when the form is an element of a knockout group.
#[test]
fn a_blended_gradient_or_mesh_alone_in_a_see_through_form_blends_with_the_art_below_it() {
    for shading in BOUNDED_SHADINGS {
        // As at 50% in the test above.
        for (knockout, want) in [(false, [128, 0, 255]), (true, [128, 255, 0])] {
            let d = shadings_in_a_form(knockout, "/H gs /X1 Do", &format!("/M gs {shading}"));
            assert_eq!(multiplied(&d), 1, "{shading}");
            let drawn = vectorcraft_testkit::raster::render_artboard(&d);
            for (at, want) in [(7, [255, 0, 255]), (20, want), (40, want), (55, [255, 0, 255])] {
                vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
            }
        }
    }
}

/// A blended object in a clip that is all the art of a form drawn at 50% in a knockout group blends with
/// the page, as it does without the clip.
#[test]
fn a_blended_object_in_a_clip_alone_in_a_see_through_form_blends_with_the_page() {
    let plain = ["0 1 1 rg 10 40 40 20 re f", "/Pattern cs /L scn 10 40 40 20 re f", "/Pattern cs /T scn 10 25 40 50 re f"];
    for object in plain {
        for clip in ["", CORNERS_CUT, "-20 0 m 120 0 l 50 140 l h W n 0 0 m 100 0 l 100 90 l 0 100 l h W n"] {
            let d = shadings_in_a_form(true, "/H gs /X1 Do", &format!("q {clip} /M gs {object} Q"));
            assert_eq!(multiplied(&d), 1, "{object} in {clip}");
            let drawn = vectorcraft_testkit::raster::render_artboard(&d);
            // Cyan at 50% multiplied with the yellow of the page, and the magenta of the group beside it.
            for (at, want) in [(7, [255, 0, 255]), (20, [128, 255, 0]), (40, [128, 255, 0]), (55, [255, 0, 255])] {
                vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
            }
        }
    }
}

/// A page that draws `below` and then a knockout group: `other` and then `ops`, in a knockout group of its
/// own if `nested`. The patterns /P and /G are blue and green gradients of one color each, and /E is the
/// blue one from x = 15 to 45 only, which /X has in a box and /Y over a blue background. The glyphs a and
/// b of the Type 3 font /T3 are /P and /G through an image mask that paints the left half of the em. The
/// graphics state /H is 50% opaque, /HM multiplies too, and /S has a soft mask that is 50% left of x = 60.
fn stencils_in_a_knockout_group(below: &str, other: &str, nested: bool, ops: &str) -> Document {
    let x = first_extra(1);
    let pattern = |entries: &str, color: &str| {
        format!(
            "<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB {entries} /Function << /FunctionType 2 /Domain [0 1] /C0 [{color}] /C1 [{color}] /N 1 >> >> >>"
        )
    };
    let (whole, part) = ("/Coords [0 0 100 0] /Extend [true true]", "/Coords [15 0 45 0]");
    let patterns = format!(
        "/Pattern << /P {} /G {} /E {} /X {} /Y {} >>",
        pattern(whole, "0 0 1"),
        pattern(whole, "0 1 0"),
        pattern(part, "0 0 1"),
        pattern(&format!("{part} /BBox [0 0 48 100]"), "0 0 1"),
        pattern(&format!("{part} /Background [0 0 1]"), "0 0 1"),
    );
    let group = format!(
        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /K true >> /Resources << /XObject << /X1 {} 0 R >> /Font << /T3 {} 0 R >> {patterns} /ExtGState << /H << /ca 0.5 >> /HM << /ca 0.5 /BM /Multiply >> /S << /SMask << /S /Luminosity /G {} 0 R >> >> >> >>",
        x + 1,
        x + 2,
        x + 5
    );
    let outer = stream(&group, &format!("{other} {}", if nested { "/X1 Do" } else { ops }));
    let inner = stream(&group, ops);
    let font = format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a {} 0 R /b {} 0 R >> /Encoding << /Type /Encoding /Differences [97 /a /b] >> /FirstChar 97 /LastChar 98 /Widths [1000 1000] /Resources << {patterns} >> >>",
        x + 3,
        x + 4
    );
    let [a, b] = ["P", "G"].map(|p| stream("", &format!("1000 0 d0 /Pattern cs /{p} scn q 1000 0 0 1000 0 0 cm {LEFT_STENCIL} Q")));
    let mask = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceGray >>",
        "0.5 g 0 0 60 100 re f 1 g 60 0 40 100 re f",
    );
    open(&one_page(&format!("{below} /X0 Do"), &format!("/XObject << /X0 {x} 0 R >>"), &[&outer, &inner, &font, &a, &b, &mask]))
}

/// An image mask over the unit square that paints its left half.
const LEFT_STENCIL: &str = "BI /W 8 /H 1 /IM true /BPC 1 /F /AHx ID 0F> EI";

/// An image mask painted with a gradient replaces the art of a knockout group below it where it paints,
/// and leaves the art where it does not: the mask is its shape (ISO 32000-1, 8.9.6.2 and 11.4.6).
#[test]
fn an_image_mask_painted_with_a_gradient_leaves_the_art_of_a_knockout_group_beside_it() {
    let yellow = "1 1 0 rg 0 0 100 100 re f";
    // The mask is from x = 10 to 50, and paints up to 30.
    let area = format!("q 40 0 0 20 10 40 cm {LEFT_STENCIL} Q");
    // Blue at 50% on white is (0.5, 0.5, 1), and at 50% of 50% (0.75, 0.75, 1). Multiplied with the yellow
    // (1, 1, 0) it is (0, 0, 0), at 50% on the yellow (0.5, 0.5, 0).
    let cases = [
        ("", "/H gs /Pattern cs /P scn", [128, 128, 255]),
        ("", "/H gs /Pattern cs /E scn", [128, 128, 255]),
        ("", "/H gs /Pattern cs /X scn", [128, 128, 255]),
        ("", "/H gs /Pattern cs /Y scn", [128, 128, 255]),
        ("", "/S gs /H gs /Pattern cs /P scn", [191, 191, 255]),
        (yellow, "/HM gs /Pattern cs /P scn", [128, 128, 0]),
    ];
    for (below, paint, blue) in cases {
        let page = if below.is_empty() { [255; 3] } else { [255, 255, 0] };
        for (other, beside) in [(UNDER, [0, 128, 0]), (BESIDE, page), ("", page)] {
            for clip in ["", CORNERS_CUT] {
                let d = stencils_in_a_knockout_group(below, other, false, &format!("{clip} {paint} {area}"));
                let drawn = vectorcraft_testkit::raster::render_artboard(&d);
                for (at, want) in [(7, beside), (20, blue), (40, beside), (47, beside), (80, beside)] {
                    vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
                }
            }
        }
    }
}

/// The glyphs of a Type 3 font that are image masks painted with a gradient replace each other, and the
/// art below them, where they paint. Alone in a knockout group in another one they do too.
#[test]
fn type3_glyphs_of_image_masks_painted_with_a_gradient_replace_each_other_where_they_paint() {
    // The glyph a paints from x = 10 to 30 of its em from 10 to 50, and b from 20 to 40 of 20 to 60.
    let glyphs = "/H gs BT /T3 40 Tf 10 40 Td (a) Tj 10 0 Td (b) Tj ET";
    let (blue, green) = ([128, 128, 255], [128, 255, 128]);
    for (other, beside) in [(UNDER, [0, 128, 0]), (BESIDE, [255; 3]), ("", [255; 3])] {
        for nested in [false, true] {
            for clip in ["", CORNERS_CUT] {
                let d = stencils_in_a_knockout_group("", other, nested, &format!("{clip} {glyphs}"));
                let drawn = vectorcraft_testkit::raster::render_artboard(&d);
                for (at, want) in [(7, beside), (15, blue), (25, green), (35, green), (47, beside), (57, beside), (80, beside)] {
                    vectorcraft_testkit::raster::assert_rgb(&drawn, at, 50, want, 4);
                }
            }
        }
    }
}

/// A group with an opacity of its own in a knockout group does not knock out as that group does: its
/// flag is its own (ISO 32000-1, 11.6.6), whether the knockout group's box cuts the art or not.
#[test]
fn a_see_through_group_in_a_knockout_group_does_not_knock_itself_out() {
    let x = first_extra(1);
    for width in [100, 60] {
        let form = stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 {width} 100] /Group << /S /Transparency /K true >> /Resources << /XObject << /X1 {} 0 R >> /ExtGState << /H << /ca 0.5 >> >> >>",
                x + 1
            ),
            "0 g 0 0 5 5 re f /H gs /X1 Do",
        );
        let d = open(&one_page("/X0 Do", &format!("/XObject << /X0 {x} 0 R >>"), &[&form, &two_in_a_group(100, true, 0.5)]));
        assert_eq!(knockout_groups(&d), [2], "{width}: the black square and the group");
        // Half of red under blue, 50% opaque each, on white.
        let drawn = vectorcraft_testkit::raster::render_artboard(&d);
        vectorcraft_testkit::raster::assert_rgb(&drawn, 40, 50, [191, 159, 223], 4);
    }
}

/// A clip group outside a knockout group, and one whose objects have one opacity, stay one clip group.
/// The second takes the opacity.
#[test]
fn a_clip_group_outside_a_knockout_group_or_of_one_opacity_stays_whole() {
    let clip_group = |d: &Document| {
        let groups: Vec<Node> = all(d).into_iter().filter(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })).collect();
        let [g] = groups.as_slice() else { panic!("one clip group: {groups:?}") };
        let opacities = |n: &Node| [n.opacity, n.appearance.fill().map_or(1.0, |f| f.opacity)].map(|o| (o * 100.0).round());
        (opacities(g), g.children().unwrap()[1..].iter().map(|n| opacities(n)).collect::<Vec<_>>())
    };
    let ops = |second: &str| format!("q {CORNERS_CUT} /H gs 0 0 1 rg 10 40 40 20 re f /{second} gs 0 1 0 rg 30 40 40 20 re f Q");
    let d = drawn_in_a_form(false, false, 100, &ops("Q"));
    assert!(knockout_groups(&d).is_empty());
    assert_eq!(clip_group(&d), ([100.0, 100.0], vec![[100.0, 50.0], [100.0, 25.0]]));
    let d = drawn_in_a_form(true, false, 100, &ops("H"));
    assert_eq!(knockout_groups(&d), [2]);
    assert_eq!(clip_group(&d), ([50.0, 100.0], vec![[100.0, 100.0], [100.0, 100.0]]));
}

#[test]
fn knockout_groups_after_a_group_drawn_straight_keep_their_flag() {
    // Two knockout groups (ISO 32000-1, 11.4.6.3), each of a full-opacity element and a 50% one,
    // both elements groups of their own. A full-opacity element adds nothing as a group and is
    // drawn straight onto its parent; the knockout group after it still knocks out.
    let x = first_extra(1);
    let ring = |at: usize| {
        let res = format!("/ExtGState << /A << /ca 1 >> /B << /ca 0.5 >> >> /XObject << /E {} 0 R /F {} 0 R >>", at, at + 1);
        stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /K true >> /Resources << {res} >>"),
            "q /A gs /E Do Q q /B gs /F Do Q",
        )
    };
    let element = |art: &str| stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency >>", art);
    let d = open(&one_page(
        "/X0 Do /X1 Do",
        &format!("/XObject << /X0 {x} 0 R /X1 {} 0 R >>", x + 1),
        &[
            &ring(x + 2),
            &ring(x + 4),
            &element("0 0 1 rg 10 10 40 40 re f"),
            &element("0 0 1 rg 20 20 20 20 re f"),
            &element("0 0 1 rg 50 50 40 40 re f"),
            &element("0 0 1 rg 60 60 20 20 re f"),
        ],
    ));
    let groups: Vec<Node> = all(&d).into_iter().filter(|n| matches!(n.kind, NodeKind::Group { .. })).collect();
    assert_eq!(groups.len(), 2, "{groups:?}");
    for g in &groups {
        assert_eq!(g.knockout, Knockout::On, "{g:?}");
        let opacities: Vec<f32> = g.children().unwrap().iter().map(|c| c.opacity).collect();
        assert_eq!(opacities, [1.0, 0.5]);
    }
}

// ---------- tiling patterns ----------

#[test]
fn tiling_patterns_become_pattern_swatches() {
    let p = first_extra(1);
    let colored = stream("/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >>", "1 0 0 rg 0 0 5 5 re f");
    let d = open(&one_page("/Pattern cs /P0 scn 0 0 100 50 re f 0 50 100 50 re f", &format!("/Pattern << /P0 {p} 0 R >>"), &[&colored]));
    assert_eq!(d.patterns.len(), 1, "one swatch for both fills");
    let def = &d.patterns[0];
    assert!(near(def.tile, Rect::new(0.0, 0.0, 10.0, 10.0)), "{:?}", def.tile);
    assert_eq!(def.art.len(), 1);
    assert_eq!(fill_color(&def.art[0]), Some(Color::rgb(1.0, 0.0, 0.0)));
    assert!(d.swatches.iter().any(|s| matches!(&s.paint, Paint::Pattern { pattern, .. } if *pattern == def.name)), "a pattern swatch");
    let fills: Vec<Paint> = all(&d).iter().filter_map(|n| n.appearance.fill().map(|f| f.paint.clone())).collect();
    assert_eq!(fills.len(), 2);
    assert!(fills.iter().all(|f| matches!(f, Paint::Pattern { pattern, .. } if *pattern == def.name)), "{fills:?}");
    // An uncoloured pattern draws in the current colour: one swatch per colour.
    let stencil = stream("/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >>", "0 0 5 5 re f");
    let d = open(&one_page(
        "/CS0 cs 1 0 0 /P0 scn 0 0 100 50 re f 0 0 1 /P0 scn 0 50 100 50 re f",
        &format!("/Pattern << /P0 {p} 0 R >> /ColorSpace << /CS0 [/Pattern /DeviceRGB] >>"),
        &[&stencil],
    ));
    let colors: Vec<Color> = d.patterns.iter().filter_map(|p| fill_color(&p.art[0])).collect();
    assert_eq!(colors, vec![Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0)]);
}

#[test]
fn tiling_patterns_keep_fill_and_stroke_opacity_set_after_selection() {
    let p = first_extra(1);
    let stencil = stream("/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >>", "0 0 5 5 re f");
    let d = open(&one_page(
        "/CS0 cs 1 0 0 /P0 scn /CS0 CS 0 0 1 /P0 SCN /Alpha gs 2 w 10 10 80 30 re f 10 60 80 30 re S",
        &format!("/Pattern << /P0 {p} 0 R >> /ColorSpace << /CS0 [/Pattern /DeviceRGB] >> /ExtGState << /Alpha << /ca 0.25 /CA 0.625 >> >>"),
        &[&stencil],
    ));
    let paths = all(&d);
    let fills: Vec<_> = paths.iter().filter_map(|n| n.appearance.fill()).collect();
    let strokes: Vec<_> = paths.iter().filter_map(|n| n.appearance.stroke()).collect();
    let ([fill], [stroke]) = (fills.as_slice(), strokes.as_slice()) else { panic!("expected one pattern fill and one pattern stroke: {paths:?}") };
    assert_eq!((fill.opacity, stroke.opacity), (0.25, 0.625), "paint-time fill and stroke opacity");

    for (paint, color) in [(&fill.paint, Color::rgb(1.0, 0.0, 0.0)), (&stroke.paint, Color::rgb(0.0, 0.0, 1.0))] {
        let Paint::Pattern { pattern, .. } = paint else { panic!("expected pattern paint: {paint:?}") };
        let cell = &d.patterns.iter().find(|p| p.name == *pattern).expect("the referenced pattern").art;
        let [tile] = cell.as_slice() else { panic!("expected one painted tile: {cell:?}") };
        let tile_fill = tile.appearance.fill().expect("the pattern's painted tile");
        assert_eq!(tile_fill.paint.color(), Some(color));
        assert_eq!(tile.opacity * tile_fill.opacity, 1.0, "alpha belongs to the pattern use, not its tile");
    }
}

/// Links in the chains of nested patterns and soft masks below: more than are read.
const CHAIN: usize = 12;

/// The warnings of opening a page drawing `content` with `resources`, plus `objects`.
fn warnings_of(objects: &[String], resources: &str, content: &str) -> Vec<String> {
    let extra: Vec<&str> = objects.iter().map(String::as_str).collect();
    open_with(&one_page(content, resources, &extra), |_| {}).warnings
}

/// Tiling patterns whose cells fill with the next pattern are read only so many levels deep: a
/// chain of them opens, with a warning.
#[test]
fn patterns_nested_too_deeply_stop_with_a_warning() {
    let first = first_extra(1);
    let cells: Vec<String> = (0..CHAIN)
        .map(|i| {
            let (resources, content) = if i + 1 < CHAIN {
                (
                    format!("/Pattern << /P0 {} 0 R >> /ExtGState << /Alpha << /ca 0.375 >> >>", first + i + 1),
                    "/Pattern cs /P0 scn /Alpha gs 0 0 5 5 re f",
                )
            } else {
                (String::new(), "1 0 0 rg 0 0 5 5 re f")
            };
            let cell = "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10";
            stream(&format!("{cell} /Resources << {resources} >>"), content)
        })
        .collect();
    let extra: Vec<&str> = cells.iter().map(String::as_str).collect();
    let report = open_with(&one_page("/Pattern cs /P0 scn 0 0 100 100 re f", &format!("/Pattern << /P0 {first} 0 R >>"), &extra), |_| {});
    assert!(report.warnings.iter().any(|w| w.contains("tiling patterns nested too deeply")), "{:?}", report.warnings);
    let mut fallback_opacities = Vec::new();
    for tile in report.document.patterns.iter().flat_map(|p| &p.art) {
        tile.walk(&mut |n| {
            if let Some(fill) = n.appearance.fill()
                && fill.paint.color() == Some(Color::rgb(0.5, 0.5, 0.5))
            {
                fallback_opacities.push(fill.opacity);
            }
        });
    }
    assert_eq!(fallback_opacities, [0.375], "the flat grey fallback retains the opacity of the pattern it replaces");
}

/// A tiling pattern in an alpha mask counts by what it paints and how opaque that is, whatever its
/// colors, also those of its images and of the pattern in it. The same pattern on the page keeps
/// its colors (#14503).
#[test]
fn a_pattern_in_an_alpha_mask_is_white_there_alone() {
    let g = first_extra(1);
    let cell = |more: &str, content: &str| {
        let cell = "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 20 20] /XStep 20 /YStep 20";
        stream(&format!("{cell} /Resources << /Pattern << /P1 {} 0 R >> {more} >>", g + 2), content)
    };
    let half = "/ExtGState << /Half << /ca 0.5 >> >>";
    let image = "q 5 0 0 5 10 0 cm BI /W 1 /H 1 /CS /RGB /BPC 8 /F /AHx ID 0000FF> EI Q";
    let outer = cell(half, &format!("0 g 0 0 10 10 re f {image} /Pattern cs /P1 scn 0 10 5 5 re f /Half gs 1 0 0 rg 10 10 10 10 re f"));
    let inner = cell("", "0 0 1 rg 0 0 3 3 re f");
    let group = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >> /Resources << /Pattern << /P0 {} 0 R >> >>",
            g + 1
        ),
        "/Pattern cs /P0 scn 0 0 100 100 re f",
    );
    let resources = format!("/Pattern << /P0 {} 0 R >> /ExtGState << /GS0 << /SMask << /Type /Mask /S /Alpha /G {g} 0 R >> >> >>", g + 1);
    let d = open(&one_page("/Pattern cs /P0 scn 0 0 50 50 re f /GS0 gs 1 0 0 rg 0 0 100 100 re f", &resources, &[&group, &outer, &inner]));
    let swatch = |n: &Node| match n.appearance.fill().map(|f| f.paint.clone()) {
        Some(Paint::Pattern { pattern, .. }) => d.patterns.iter().find(|p| p.name == pattern).expect("its swatch"),
        paint => panic!("{paint:?}"),
    };
    let pixels = |n: &Node| match &n.kind {
        NodeKind::Image(im) => d.images[&im.key].sample(0.5, 0.5, 1),
        kind => panic!("{kind:?}"),
    };
    let on_page = all(&d).into_iter().find(|n| n.extras().mask.is_none() && n.path_data().is_some()).unwrap();
    let (on_page, in_mask) = (swatch(&on_page), swatch(&the_mask(&d).1.art));
    let white = Color::rgb(1.0, 1.0, 1.0);
    for (cell, black, red) in [(on_page, Color::BLACK, Color::rgb(1.0, 0.0, 0.0)), (in_mask, white, white)] {
        let [solid, image, nested, half] = cell.art.as_slice() else { panic!("{:?}", cell.art) };
        let rgb = |n: &Node| fill_color(n).unwrap().to_rgb();
        assert_eq!((rgb(solid), rgb(half)), (black.to_rgb(), red.to_rgb()));
        assert!(near(solid.geometric_bounds().unwrap(), on_page.art[0].geometric_bounds().unwrap()), "the gaps stay");
        assert!((half.appearance.fill().unwrap().opacity * half.opacity - 0.5).abs() < 0.01);
        let blue = if black == white { white } else { Color::rgb(0.0, 0.0, 1.0) };
        assert_eq!(fill_color(&swatch(nested).art[0]).unwrap().to_rgb(), blue.to_rgb());
        let shown = pixels(image);
        assert!(shown.is_some_and(|c| c[0] > 128) == (black == white), "{shown:?}");
    }
}

/// Soft masks whose groups draw through the next mask are read only so many levels deep: a chain
/// of them opens, with a warning.
#[test]
fn soft_masks_nested_too_deeply_stop_with_a_warning() {
    let first = first_extra(1);
    let mask = |i: usize| format!("/ExtGState << /GS0 << /SMask << /Type /Mask /S /Luminosity /G {} 0 R >> >> >>", first + i);
    let groups: Vec<String> = (0..CHAIN)
        .map(|i| {
            let (resources, content) =
                if i + 1 < CHAIN { (mask(i + 1), "/GS0 gs 1 1 1 rg 0 0 100 100 re f") } else { (String::new(), "1 1 1 rg 0 0 100 100 re f") };
            let group = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >>";
            stream(&format!("{group} /Resources << {resources} >>"), content)
        })
        .collect();
    let w = warnings_of(&groups, &mask(0), "/GS0 gs 1 0 0 rg 0 0 100 100 re f");
    assert!(w.iter().any(|w| w.contains("soft masks nested too deeply")), "{w:?}");
}

// ---------- text ----------

const HELVETICA: &str =
    "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> /F2 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >> >>";

fn texts(d: &Document) -> Vec<vectorcraft_doc::TextObject> {
    all(d).into_iter().filter_map(|n| if let NodeKind::Text(t) = n.kind { Some(*t) } else { None }).collect()
}

#[test]
fn text_becomes_point_type() {
    let bytes = one_page(
        "BT /F1 24 Tf 1 0 0 rg 10 30 Td (Hello) Tj [(Wor) -20 (ld)] TJ ET BT /F1 12 Tf 10 70 Td [(Next) -1000 (line)] TJ /F2 12 Tf 0 0 1 rg ( in bold) Tj ET",
        HELVETICA,
        &[],
    );
    let r = open_with(&bytes, |_| {});
    let t = texts(&r.document);
    assert_eq!(t.len(), 2, "{t:?}");
    let text = |o: &vectorcraft_doc::TextObject| o.runs.iter().map(|r| r.text.as_str()).collect::<String>();
    assert_eq!(text(&t[0]), "HelloWorld");
    let st = &t[0].runs[0].style;
    assert_eq!((st.font_family.as_str(), st.font_style.as_str(), st.size), ("Helvetica", "Regular", 24.0));
    assert_eq!(st.fill.color(), Some(Color::rgb(1.0, 0.0, 0.0)));
    // The baseline origin, in y-down page space.
    let o = t[0].xf * kurbo::Point::ORIGIN;
    assert!((o.x - 10.0).abs() < 0.01 && (o.y - 70.0).abs() < 0.01, "{o:?}");
    // A gap of an em between words reads as a space, tracked on its own to keep the gap's width
    // (#508); another font on the line is another run.
    assert_eq!(text(&t[1]), "Next line in bold");
    let runs: Vec<(&str, &str)> = t[1].runs.iter().map(|r| (r.text.as_str(), r.style.font_style.as_str())).collect();
    assert_eq!(runs, [("Next", "Regular"), (" ", "Regular"), ("line", "Regular"), (" in bold", "Bold")]);
    assert!(t[1].runs[1].style.tracking > t[1].runs[0].style.tracking + 100.0, "{:?}", t[1].runs);
    assert_eq!(t[1].runs[3].style.fill.color(), Some(Color::rgb(0.0, 0.0, 1.0)));
    assert!(!r.warnings.iter().any(|w| w.contains("outlines")), "{:?}", r.warnings);
    // As outlines: paths, no type.
    let r = open_with(&bytes, |o| o.text_as = TextAs::Outlines);
    assert!(texts(&r.document).is_empty());
    assert!(all(&r.document).iter().any(|n| n.name.as_deref() == Some("<Text Outlines>")));
}

/// Type kept as outlines is one path, also with round letters that its font draws with few long curves.
#[test]
fn a_line_with_round_letters_is_one_path_of_outlines() {
    for text in ["Notice", "SOS @ 8&"] {
        let content = format!("BT /F1 12 Tf 10 30 Td ({text}) Tj ET");
        let r = open_with(&one_page(&content, HELVETICA, &[]), |o| o.text_as = TextAs::Outlines);
        let paths = all(&r.document).iter().filter(|n| n.name.as_deref() == Some("<Text Outlines>")).count();
        assert_eq!(paths, 1, "{text}");
    }
}

#[test]
fn character_spacing_does_not_become_spaces() {
    for size in [12.0, 13.0, 14.0, 15.0] {
        for tracking in [150.0, 180.0, 200.0, 220.0, 250.0] {
            let spacing = size * tracking / 1000.0;
            let content = format!("BT /F1 {size} Tf {spacing} Tc 10 40 Td (OPEN DAILY) Tj ET");
            let t = texts(&open(&one_page(&content, HELVETICA, &[])));
            assert_eq!(t.len(), 1, "size {size}, tracking {tracking}: {t:?}");
            assert_eq!(t[0].plain_text(), "OPEN DAILY", "size {size}, tracking {tracking}");
        }
    }
}

/// Invisible text (rendering mode 3: a scanned page's recognized text, laid over the scan) is
/// type with neither fill nor stroke, and the visible text keeps its paint. On a line with
/// stroked text it is a run of its own, not stroked. As outlines it would draw nothing: it is left
/// out, and the open says so (#2675).
#[test]
fn invisible_text_becomes_type_without_paint() {
    let bytes = one_page(
        "0.5 g 10 40 80 40 re f \
         BT /F1 10 Tf 3 Tr 12 70 Td (Invisible one) Tj 0 -12 Td (Invisible two) Tj ET \
         BT /F1 10 Tf 0 g 0 Tr 12 20 Td (Visible) Tj ET \
         BT /F1 10 Tf 1 0 0 RG 1 Tr 12 90 Td (Out) Tj 3 Tr (line) Tj ET",
        HELVETICA,
        &[],
    );
    let r = open_with(&bytes, |_| {});
    let t = texts(&r.document);
    let text = |o: &vectorcraft_doc::TextObject| o.runs.iter().map(|r| r.text.as_str()).collect::<String>();
    assert_eq!(t.iter().map(text).collect::<Vec<_>>(), ["Invisible one", "Invisible two", "Visible", "Outline"], "{t:?}");
    let unpainted = |st: &vectorcraft_doc::CharStyle| st.fill.is_none() && !st.has_stroke();
    for o in &t[..2] {
        assert!(o.runs.iter().all(|r| unpainted(&r.style)), "{:?}", o.runs);
    }
    assert!(t[2].runs.iter().all(|r| !r.style.fill.is_none()), "{:?}", t[2].runs);
    let runs: Vec<(&str, bool)> = t[3].runs.iter().map(|r| (r.text.as_str(), unpainted(&r.style))).collect();
    assert_eq!(runs, [("Out", false), ("line", true)]);
    assert!(t[3].runs[0].style.has_stroke());
    assert!(!r.warnings.iter().any(|w| w == INVISIBLE_TEXT_NOTE), "{:?}", r.warnings);
    // As outlines: only the visible text's.
    let r = open_with(&bytes, |o| o.text_as = TextAs::Outlines);
    assert!(texts(&r.document).is_empty());
    assert!(r.warnings.iter().any(|w| w == INVISIBLE_TEXT_NOTE), "{:?}", r.warnings);
    let outlines: Vec<Rect> =
        all(&r.document).iter().filter(|n| n.name.as_deref() == Some("<Text Outlines>")).filter_map(|n| n.geometric_bounds()).collect();
    // y down: "Visible" sits on 80, "Out" on 10; the invisible lines on 30 and 42 left nothing.
    assert!(!outlines.is_empty() && outlines.iter().all(|b| b.y1 < 20.0 || b.y0 > 70.0), "{outlines:?}");
}

#[test]
fn font_names_resolve_to_available_families() {
    let f = crate::import_text::Families::available();
    let (family, style, found) = f.resolve("ABCDEF+SourceSans3-Bold", None, false);
    assert_eq!((family.as_str(), style.as_str(), found), ("Source Sans 3", "Bold", true));
    let (family, style, found) = f.resolve("TimesNewRomanPS-BoldItalicMT", None, false);
    assert_eq!((family.as_str(), style.as_str()), ("Times New Roman", "Bold Italic"));
    let _ = found;
    let (family, style, found) = f.resolve("MissingSansPro", Some(700), true);
    assert_eq!((family.as_str(), style.as_str(), found), ("Missing Sans Pro", "Bold Italic", false));
}

/// A family can hold hyphens (`Noto-Sans-Bold` is Noto Sans, Bold): the longest part of the name
/// before a hyphen that names an available family is the family, the rest its style. Synthetic
/// family names, so the host's fonts don't matter.
#[test]
fn hyphenated_font_names_resolve_to_the_longest_available_family() {
    let f = crate::import_text::Families::of(&["Vctest", "Vctest Sans", "Vctest Sans CJK JP", "Vctest Mono"]);
    let ok = |family: &str, style: &str| (family.to_string(), style.to_string(), true);
    assert_eq!(f.resolve("HUHQIP+Vctest-Sans", None, false), ok("Vctest Sans", "Regular"));
    assert_eq!(f.resolve("Vctest-Sans-Bold", None, false), ok("Vctest Sans", "Bold"));
    assert_eq!(f.resolve("Vctest-Sans-Italic", None, false), ok("Vctest Sans", "Italic"));
    assert_eq!(f.resolve("Vctest-Sans", Some(700), true), ok("Vctest Sans", "Bold Italic"));
    assert_eq!(f.resolve("Vctest-Sans-CJK-JP", None, false), ok("Vctest Sans CJK JP", "Regular"));
    // The family is there but not the style: the family, which then draws its closest style.
    assert_eq!(f.resolve("Vctest-Mono-Bold", None, false), ok("Vctest Mono", "Bold"));
    // A shorter family still takes the name when no longer one is available.
    assert_eq!(f.resolve("Vctest-BoldOblique", None, false), ok("Vctest", "Bold Oblique"));
    assert_eq!(f.resolve("Vctest,Bold", None, false), ok("Vctest", "Bold"));
}

/// LibHaru can repeat the face style after a comma in the subset's BaseFont name.
#[test]
fn repeated_pdf_style_keeps_the_same_family_and_face() {
    let missing = crate::import_text::Families::of(&[]);
    let available = crate::import_text::Families::of(&["Vctest Sans"]);
    for name in ["HPDFAB+VctestSans-Bold,Bold", "VctestSans-Bold,bold", "VctestSans-Bold"] {
        assert_eq!(missing.resolve(name, None, false), ("Vctest Sans".to_string(), "Bold".to_string(), false), "{name}");
        assert_eq!(available.resolve(name, None, false), ("Vctest Sans".to_string(), "Bold".to_string(), true), "{name}");
    }
}

#[test]
fn repeated_pdf_style_resolves_the_postscript_face() {
    // With no fallback families, only the bundled face's PostScript name can match.
    let f = crate::import_text::Families::of(&[]);
    assert_eq!(f.resolve("HPDFAB+SourceSans3-Bold,Bold", None, false), ("Source Sans 3".to_string(), "Bold".to_string(), true));
}

#[test]
fn repeated_pdf_style_preserves_the_longest_available_family() {
    let f = crate::import_text::Families::of(&["Vctest Sans", "Vctest Sans Bold"]);
    assert_eq!(f.resolve("VctestSans-Bold,Bold", None, false), ("Vctest Sans Bold".to_string(), "Bold".to_string(), true));
}

/// A missing font's name is split only at a comma (`Arial,Bold`) or before the first part that is
/// a style (`Family-BoldOblique`); otherwise the whole name is the family, so the missing font is
/// reported as `Vcmissing Sans`, not `Vcmissing`.
#[test]
fn a_missing_font_is_split_only_before_a_style() {
    let f = crate::import_text::Families::of(&[]);
    let missing = |family: &str, style: &str| (family.to_string(), style.to_string(), false);
    assert_eq!(f.resolve("Vcmissing-Sans", None, false), missing("Vcmissing Sans", "Regular"));
    assert_eq!(f.resolve("Vcmissing-Sans-CJK-JP", None, false), missing("Vcmissing Sans CJK JP", "Regular"));
    assert_eq!(f.resolve("Vcmissing-Sans-BoldOblique", None, false), missing("Vcmissing Sans", "Bold Oblique"));
    assert_eq!(f.resolve("VcmissingPro-SemiboldIt", None, false), missing("Vcmissing Pro", "Semibold It"));
    assert_eq!(f.resolve("VcmissingPSMT-XBold", None, false), missing("Vcmissing", "XBold"));
    assert_eq!(f.resolve("Vcmissing-Bold-SC700", None, false), missing("Vcmissing", "Bold-SC 700"));
    assert_eq!(f.resolve("Vcmissing-Regular-Regular", None, false), missing("Vcmissing", "Regular-Regular"));
    assert_eq!(f.resolve("Vcmissing,Bold", None, false), missing("Vcmissing", "Bold"));
    assert_eq!(f.resolve("-Vcmissing", None, false), missing("Vcmissing", "Regular"));
    assert_eq!(f.resolve("Vcmissing-Roman", Some(700), false), missing("Vcmissing", "Bold"));
    assert_eq!(f.resolve("Vcmissing-", None, true), missing("Vcmissing", "Italic"));
    assert_eq!(f.resolve("-Bold", None, false), missing("", "Bold"));
}

/// A composite (Type 0) font's base name is its CIDFont's name, a hyphen and its CMap's
/// (`SomeFont-Italic-Identity-H`, ISO 32000-1 §9.7.6.1): the font is noted by its CIDFont's name,
/// the PostScript name of the font program (§9.7.4.1), so it is found among the installed fonts.
#[test]
fn a_composite_font_is_noted_by_its_cid_font_name() {
    let noted = |font: &str| {
        let resources = format!("/Font << /F1 {font} >>");
        let bytes = one_page("BT /F1 24 Tf 10 30 Td <0001> Tj ET", &resources, &[]);
        let pdf = craft::pdf::syntax::Pdf::new(bytes).unwrap();
        let mut fonts = crate::import_scan::FontNames::new();
        let mut ocgs = crate::import_scan::Ocgs::read(&pdf);
        crate::import_scan::scan_page(&pdf.pages()[0], &mut ocgs, false, &mut fonts, pdf.decode_limits().max_decoded_stream(), Chunks::default())
            .unwrap();
        fonts.into_values().map(|f| f.name).collect::<Vec<_>>()
    };
    let type0 = |base: &str, enc: &str, descendant: &str| {
        let info = "/CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>";
        format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /{base} /Encoding /{enc} /DescendantFonts [<< /Type /Font /Subtype /CIDFontType0 {descendant} {info} >>] >>"
        )
    };
    assert_eq!(noted(&type0("MGZJFV+Vctest-Italic-Identity-H", "Identity-H", "/BaseFont /MGZJFV+Vctest-Italic")), ["MGZJFV+Vctest-Italic"]);
    // No name in the descendant: the CMap's name comes off the end of the base name.
    assert_eq!(noted(&type0("Vctest-Italic-UniJIS-UCS2-H", "UniJIS-UCS2-H", "")), ["Vctest-Italic"]);
    // A base name without the CMap's is kept, as is a simple font's.
    assert_eq!(noted(&type0("Vctest-Italic", "Identity-H", "")), ["Vctest-Italic"]);
    assert_eq!(noted("<< /Type /Font /Subtype /Type1 /BaseFont /Vctest-Identity-H >>"), ["Vctest-Identity-H"]);
}

/// A form drawn again and again without resources of its own reads the page's font dictionary once,
/// not at every drawing; the fonts are noted all the same.
#[test]
fn a_form_drawn_many_times_reads_its_font_resources_once() {
    let form_no = first_extra(1);
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100]", "0 0 1 rg 50 50 30 30 re f");
    let resources = format!("/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> /XObject << /X0 {form_no} 0 R >>");
    let page = PdfPage { resources, ..PdfPage::new(100.0, 100.0, &format!("BT /F1 24 Tf 10 30 Td (Hi) Tj ET {}", "/X0 Do ".repeat(500))) };
    let pdf = craft::pdf::syntax::Pdf::new(pdf_with(&[page], &[&form], None)).unwrap();
    let mut fonts = crate::import_scan::FontNames::new();
    let mut ocgs = crate::import_scan::Ocgs::read(&pdf);
    let walk = crate::import_scan::walk_page(
        &pdf.pages()[0],
        &mut ocgs,
        false,
        false,
        &mut fonts,
        pdf.decode_limits().max_decoded_stream(),
        Chunks::default(),
    );
    assert_eq!(walk.font_dicts.len(), 1);
    assert_eq!(walk.fonts.len(), 1);
}

/// Inline images with the same dictionary but other samples come in with their own pixels: the
/// stencil glyphs of a Type 3 font (#9247) and raster images on the page.
#[test]
fn inline_images_with_the_same_dictionary_keep_their_own_pixels() {
    let n = first_extra(1);
    let glyph = |hex: &str| {
        stream("", &format!("1000 0 0 0 1000 1000 d1 q 1000 0 0 1000 0 0 cm BI /IM true /W 8 /H 8 /BPC 1 /D [1 0] /F /AHx ID\n{hex}>\nEI Q"))
    };
    let objects = [
        format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a {} 0 R /b {} 0 R >> /Encoding << /Type /Encoding /Differences [97 /a /b] >> /FirstChar 97 /LastChar 98 /Widths [1000 1000] /Resources << >> >>",
            n + 1,
            n + 2
        ),
        glyph("1818181818181818"),
        glyph("000000FFFF000000"),
    ];
    let raster = |hex: &str| format!("q 10 0 0 10 0 0 cm BI /W 2 /H 1 /CS /RGB /BPC 8 /F /AHx ID\n{hex}>\nEI Q ");
    let content = format!("BT /T3 24 Tf 10 30 Td (ab) Tj ET {}{}", raster("FF000000FF00"), raster("0000FFFFFFFF"));
    let extra: Vec<&str> = objects.iter().map(String::as_str).collect();
    let d = open(&one_page(&content, &format!("/Font << /T3 {n} 0 R >>"), &extra));
    let blobs: Vec<Arc<Vec<u8>>> = all(&d)
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Image(im) => Some(d.images[&im.key].bytes.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(blobs.len(), 4, "two glyphs and two raster images");
    let distinct: std::collections::HashSet<&Arc<Vec<u8>>> = blobs.iter().collect();
    assert_eq!(distinct.len(), blobs.len(), "each image has its own pixels");
}

/// A Type 3 font that every page lists in a font dictionary of its own, and a form lists in its
/// resources, has its glyph procedures read once for the document. Each page still maps the font's
/// glyphs, and the font whose glyphs set their own color (`d0`) is told from the one whose glyphs
/// don't (`d1`).
#[test]
fn a_type3_font_on_every_page_has_its_glyph_procedures_read_once() {
    const PAGES: usize = 6;
    let n = first_extra(PAGES);
    let (shape, color, shape_a, shape_b, color_a, form) = (n, n + 1, n + 2, n + 3, n + 4, n + 5);
    let font = |name: &str, procs: &str| {
        format!(
            "<< /Type /Font /Subtype /Type3 /Name /{name} /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << {procs} >> /Encoding << /Type /Encoding /Differences [97 /a /b] >> /FirstChar 97 /LastChar 98 /Widths [1000 1000] /Resources << >> >>"
        )
    };
    let objects = [
        font("Vcshape", &format!("/a {shape_a} 0 R /b {shape_b} 0 R")),
        font("Vccolor", &format!("/a {color_a} 0 R /b {color_a} 0 R")),
        stream("", "1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f"),
        stream("", "1000 0 0 0 1000 1000 d1 0 0 500 500 re f"),
        stream("", "1000 0 d0 1 0 0 rg 0 0 1000 1000 re f"),
        stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /Font << /C {color} 0 R /S {shape} 0 R >> >>"),
            "BT /S 12 Tf (ab) Tj /C 12 Tf (ab) Tj ET",
        ),
    ];
    let pages: Vec<PdfPage> = (0..PAGES)
        .map(|_| PdfPage {
            resources: format!("/Font << /S {shape} 0 R /C {color} 0 R >> /XObject << /X0 {form} 0 R >>"),
            ..PdfPage::new(100.0, 100.0, "BT /S 24 Tf 10 30 Td (ab) Tj /C 24 Tf (ab) Tj ET /X0 Do")
        })
        .collect();
    let extra: Vec<&str> = objects.iter().map(String::as_str).collect();
    let pdf = craft::pdf::syntax::Pdf::new(pdf_with(&pages, &extra, None)).unwrap();
    let mut fonts = crate::import_scan::FontNames::new();
    let mut ocgs = crate::import_scan::Ocgs::read(&pdf);
    crate::import_scan::TEST_CHARPROC_DECODES.with(|d| d.set(0));
    for page in pdf.pages().iter() {
        let scan =
            crate::import_scan::scan_page(page, &mut ocgs, false, &mut fonts, pdf.decode_limits().max_decoded_stream(), Chunks::default()).unwrap();
        let mapped: std::collections::HashSet<(u128, bool)> = scan.type3_cache_map.values().copied().collect();
        let noted: std::collections::HashSet<(u128, bool)> = fonts.keys().map(|k| (*k, false)).collect();
        assert_eq!(scan.type3_cache_map.len(), 2 * 257);
        assert_eq!(mapped, noted);
        let mut colors: Vec<(String, bool)> = fonts.values().map(|f| (f.name.clone(), f.is_colour)).collect();
        colors.sort();
        assert_eq!(colors, [("Vccolor".to_string(), true), ("Vcshape".to_string(), false)]);
    }
    // The `d1` font's two procedures and the `d0` font's one.
    assert_eq!(crate::import_scan::TEST_CHARPROC_DECODES.with(std::cell::Cell::get), 3);
}

/// A value of the page's font dictionary that the reader can't parse (a name with a broken `#`
/// escape, a number with a stray `-`) is left out when the page's fonts are noted, and the fonts
/// after it are noted.
#[test]
fn fonts_are_noted_past_font_resources_the_reader_cannot_parse() {
    for junk in ["/#zz", "12-.5"] {
        let resources = format!("/Font << /A {junk} /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>");
        let bytes = one_page("BT /F1 24 Tf 10 30 Td (Hello) Tj ET", &resources, &[]);
        // Opened by the reader alone, without the checks of `pages::open`.
        let pdf = craft::pdf::syntax::Pdf::new(bytes).unwrap();
        let mut fonts = crate::import_scan::FontNames::new();
        let mut ocgs = crate::import_scan::Ocgs::read(&pdf);
        crate::import_scan::scan_page(&pdf.pages()[0], &mut ocgs, false, &mut fonts, pdf.decode_limits().max_decoded_stream(), Chunks::default())
            .unwrap();
        let noted: Vec<_> = fonts.into_values().map(|f| (f.name, f.embedded)).collect();
        assert_eq!(noted, [("Helvetica".to_string(), false)], "{junk}");
    }
}

// ---------- meshes, stops and extend ----------

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join("") + ">"
}

/// A Coons patch mesh shading's dictionary for [`coons_patch`] data.
const COONS_MESH: &str = "/ShadingType 6 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 255 0 255 0 1 0 1 0 1] /Filter /ASCIIHexDecode";

/// One patch over (10, 10)–(90, 90): corner colours red (0, 0), green (0, 1), blue (1, 1), white
/// (1, 0) in u/v.
fn coons_patch() -> Vec<u8> {
    let pts: [(u8, u8); 12] =
        [(10, 10), (10, 37), (10, 63), (10, 90), (37, 90), (63, 90), (90, 90), (90, 63), (90, 37), (90, 10), (63, 10), (37, 10)];
    let mut data = vec![0u8];
    for (x, y) in pts {
        data.extend([x, y]);
    }
    data.extend([255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]);
    data
}

#[test]
fn a_coons_patch_mesh_becomes_a_gradient_mesh() {
    let s = first_extra(1);
    let sh = stream(COONS_MESH, &hex(&coons_patch()));
    let d = open(&one_page("/Sh0 sh", &format!("/Shading << /Sh0 {s} 0 R >>"), &[&sh]));
    let meshes: Vec<vectorcraft_doc::live::GradientMesh> =
        all(&d).into_iter().filter_map(|n| if let NodeKind::Mesh(m) = n.kind { Some(m) } else { None }).collect();
    let [m] = meshes.as_slice() else { panic!("one mesh: {meshes:?}") };
    assert_eq!((m.rows, m.cols), (1, 1));
    let at = |r, c| &m.points[m.idx(r, c)];
    // Row 0 is v = 0 (PDF y 10 → page y 90), column 1 is u = 1.
    assert!((at(0, 0).p - kurbo::Point::new(10.0, 90.0)).hypot() < 0.01, "{:?}", at(0, 0).p);
    assert!((at(1, 1).p - kurbo::Point::new(90.0, 10.0)).hypot() < 0.01, "{:?}", at(1, 1).p);
    assert_eq!(at(0, 0).color.to_rgb(), [1.0, 0.0, 0.0]);
    assert_eq!(at(1, 0).color.to_rgb(), [0.0, 1.0, 0.0]);
    assert_eq!(at(1, 1).color.to_rgb(), [0.0, 0.0, 1.0]);
    assert_eq!(at(0, 1).color.to_rgb(), [1.0, 1.0, 1.0]);
    assert!(!all(&d).iter().any(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })), "the mesh lies inside the page");
}

/// Illustrator writes meshes of many thousands of patches (14,355 in one of a user's files): one
/// of 5,000 comes in as gradient meshes, not a flat grey.
#[test]
fn a_mesh_shading_of_thousands_of_patches_becomes_gradient_meshes() {
    let data: Vec<u8> = std::iter::repeat_n(coons_patch(), 5000).flatten().collect();
    let s = first_extra(1);
    let sh = stream(COONS_MESH, &hex(&data));
    let r = open_with(&one_page("/Sh0 sh", &format!("/Shading << /Sh0 {s} 0 R >>"), &[&sh]), |_| {});
    assert!(!r.warnings.iter().any(|w| w.contains("flat grey")), "{:?}", r.warnings);
    assert_eq!(all(&r.document).iter().filter(|n| matches!(n.kind, NodeKind::Mesh(_))).count(), 5000);
}

/// The gradient meshes a page drawing shading `sh` (`/Sh0 sh`) comes in as, with the import's
/// warnings.
fn meshes_of(sh: &str) -> (Vec<vectorcraft_doc::live::GradientMesh>, Vec<String>) {
    let s = first_extra(1);
    let r = open_with(&one_page("/Sh0 sh", &format!("/Shading << /Sh0 {s} 0 R >>"), &[sh]), |_| {});
    let meshes = all(&r.document).into_iter().filter_map(|n| if let NodeKind::Mesh(m) = n.kind { Some(m) } else { None }).collect();
    (meshes, r.warnings)
}

/// A tensor-product patch mesh shading's dictionary for [`tensor_patch`] data.
const TENSOR_MESH: &str = "/ShadingType 7 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 255 0 255 0 1 0 1 0 1] /Filter /ASCIIHexDecode";

/// One tensor patch over the same boundary as [`coons_patch`], with its four inner points far
/// outside it at (250, 250).
fn tensor_patch() -> Vec<u8> {
    let mut data = coons_patch();
    let colors = data.split_off(1 + 24);
    data.extend([250; 8]);
    data.extend(colors);
    data
}

/// A triangle mesh shading's dictionary (types 4 and 5 share their vertex layout).
const TRIANGLE_MESH: &str = "/ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 255 0 255 0 1 0 1 0 1] /Filter /ASCIIHexDecode";

/// One triangle: red at (10, 10), green at (90, 10), blue at (50, 90), each vertex with flag 0.
fn triangle() -> Vec<u8> {
    [[0, 10, 10, 255, 0, 0], [0, 90, 10, 0, 255, 0], [0, 50, 90, 0, 0, 255]].concat()
}

/// A tensor-product patch mesh (type 7) comes in as the gradient mesh of its boundary, the same
/// mesh a Coons patch over that boundary gives: its inner points do not move it.
#[test]
fn a_tensor_patch_mesh_becomes_the_gradient_mesh_of_its_boundary() {
    let (tensor, warnings) = meshes_of(&stream(TENSOR_MESH, &hex(&tensor_patch())));
    let [m] = tensor.as_slice() else { panic!("one mesh: {tensor:?} {warnings:?}") };
    assert_eq!((m.rows, m.cols), (1, 1));
    let at = |r, c| &m.points[m.idx(r, c)];
    assert!((at(0, 0).p - kurbo::Point::new(10.0, 90.0)).hypot() < 0.01, "{:?}", at(0, 0).p);
    assert!((at(1, 1).p - kurbo::Point::new(90.0, 10.0)).hypot() < 0.01, "{:?}", at(1, 1).p);
    assert_eq!(at(0, 0).color.to_rgb(), [1.0, 0.0, 0.0]);
    assert_eq!(at(1, 0).color.to_rgb(), [0.0, 1.0, 0.0]);
    assert_eq!(at(1, 1).color.to_rgb(), [0.0, 0.0, 1.0]);
    assert_eq!(at(0, 1).color.to_rgb(), [1.0, 1.0, 1.0]);
    let (coons, _) = meshes_of(&stream(COONS_MESH, &hex(&coons_patch())));
    assert_eq!(Some(m), coons.first(), "the mesh of a Coons patch over the same boundary");
}

/// A triangle mesh (types 4 and 5) comes in as one gradient mesh per triangle, a patch whose last
/// two corners are the triangle's third vertex, each corner in its vertex's color.
#[test]
fn a_triangle_mesh_becomes_a_gradient_mesh() {
    let (meshes, warnings) = meshes_of(&stream(TRIANGLE_MESH, &hex(&triangle())));
    let [m] = meshes.as_slice() else { panic!("one mesh: {meshes:?} {warnings:?}") };
    assert_eq!((m.rows, m.cols), (1, 1));
    let at = |r, c| &m.points[m.idx(r, c)];
    // PDF y 10 is page y 90.
    let want = [((0, 0), (10.0, 90.0), [1.0, 0.0, 0.0]), ((1, 0), (90.0, 90.0), [0.0, 1.0, 0.0]), ((1, 1), (50.0, 10.0), [0.0, 0.0, 1.0])];
    for ((r, c), (x, y), color) in want {
        assert!((at(r, c).p - kurbo::Point::new(x, y)).hypot() < 0.01, "({r}, {c}): {:?}", at(r, c).p);
        assert_eq!(at(r, c).color.to_rgb(), color, "({r}, {c})");
    }
    assert_eq!(at(0, 1).p, at(1, 1).p, "the third vertex closes the patch");
}

/// A tensor patch or triangle mesh of more patches than the importer reads is not a gradient mesh:
/// it comes in as a flat gray, with a warning.
#[test]
fn a_tensor_or_triangle_mesh_over_the_patch_limit_is_a_flat_gray() {
    let over = 16_385;
    let tensor: Vec<u8> = std::iter::repeat_n(tensor_patch(), over).flatten().collect();
    let triangles: Vec<u8> = std::iter::repeat_n(triangle(), over).flatten().collect();
    for (name, sh) in [("tensor", stream(TENSOR_MESH, &hex(&tensor))), ("triangle", stream(TRIANGLE_MESH, &hex(&triangles)))] {
        let (meshes, warnings) = meshes_of(&sh);
        assert!(meshes.is_empty(), "{name}: {} meshes", meshes.len());
        assert!(warnings.iter().any(|w| w.contains("flat grey")), "{name}: {warnings:?}");
    }
}

/// A stroke painted with a mesh shading (how Illustrator writes a freeform gradient on a stroke)
/// is the mesh clipped to the area the stroke paints, dashes included, not a flat grey.
#[test]
fn a_stroke_painted_with_a_mesh_shading_is_the_mesh_clipped_to_the_stroke() {
    let s = first_extra(1);
    let sh = stream(COONS_MESH, &hex(&coons_patch()));
    let resources = format!("/Pattern << /P0 << /PatternType 2 /Shading {s} 0 R >> >>");
    // A 10 pt line from (20, 50) to (80, 50) with butt caps: page y 45 to 55. Dashed 10 on, 10
    // off: pieces at 20–30, 40–50 and 60–70.
    for (dash, pieces, end) in [("[] 0 d", 1, 80.0), ("[10 10] 0 d", 3, 70.0)] {
        let content = format!("/Pattern CS /P0 SCN 10 w {dash} 20 50 m 80 50 l S");
        let r = open_with(&one_page(&content, &resources, &[&sh]), |_| {});
        assert!(!r.warnings.iter().any(|w| w.contains("flat grey")), "{:?}", r.warnings);
        let nodes = all(&r.document);
        assert_eq!(nodes.iter().filter(|n| matches!(n.kind, NodeKind::Mesh(_))).count(), 1, "{dash}");
        let clip = nodes
            .iter()
            .find_map(|n| match &n.kind {
                NodeKind::Group { children, clip: true } => children.first().cloned(),
                _ => None,
            })
            .expect("a clip group");
        let NodeKind::Path { path, .. } = &clip.kind else { panic!("{:?}", clip.kind) };
        let b = path.bounds().unwrap();
        assert!((b.x0 - 20.0).abs() < 0.01 && (b.x1 - end).abs() < 0.01 && (b.y0 - 45.0).abs() < 0.01 && (b.y1 - 55.0).abs() < 0.01, "{dash}: {b:?}");
        let subpaths = path.to_bezpath().elements().iter().filter(|e| matches!(e, kurbo::PathEl::MoveTo(_))).count();
        assert_eq!(subpaths, pieces, "{dash}");
    }
}

#[test]
fn gradient_stop_opacity_round_trips() {
    let mut d = Document::new(100.0, 100.0);
    let mut stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    stops[1].opacity = 0.2;
    let g = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    let n = Node::path(
        NodeId(0),
        shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)),
        Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0),
    );
    add(&mut d, n);
    let back = roundtrip(&d);
    let nodes = all(&back);
    assert!(!nodes.is_empty() && nodes.iter().all(|n| n.extras().mask.is_none()), "the opacity is in the stops, not a mask");
    let g = nodes.iter().find_map(|n| match n.appearance.fill().map(|f| &f.paint) {
        Some(Paint::Gradient(g)) => Some(g.gradient.clone()),
        _ => None,
    });
    let g = g.expect("a gradient fill");
    let first = g.stops.first().unwrap();
    let last = g.stops.last().unwrap();
    assert!((first.opacity - 1.0).abs() < 0.02 && (last.opacity - 0.2).abs() < 0.02, "{:?}", g.stops);
    assert_eq!(last.color.to_rgb(), [0.0, 0.0, 1.0]);
}

#[test]
fn a_shading_that_does_not_extend_paints_only_between_its_ends() {
    let shading = |extend: &str| {
        format!(
            "/Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [20 0 80 0] /Extend [{extend}] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >>"
        )
    };
    let d = open(&one_page("/Sh0 sh", &shading("false false"), &[]));
    let clips: Vec<Node> = all(&d).into_iter().filter(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })).collect();
    let [c] = clips.as_slice() else { panic!("one clip group: {clips:?}") };
    let b = c.geometric_bounds().unwrap();
    assert!((b.x0 - 20.0).abs() < 0.01 && (b.x1 - 80.0).abs() < 0.01 && b.y0 <= 0.0 && b.y1 >= 100.0, "{b:?}");
    let d = open(&one_page("/Sh0 sh", &shading("true true"), &[]));
    assert!(!all(&d).iter().any(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })));
    // Extended at the start only: from the left edge to the end.
    let d = open(&one_page("/Sh0 sh", &shading("true false"), &[]));
    let b = all(&d).into_iter().find(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })).unwrap().geometric_bounds().unwrap();
    assert!(b.x0 <= 0.0 && (b.x1 - 80.0).abs() < 0.01, "{b:?}");
}

/// The clip of a gradient that stops at its ends holds the spikes of a stroke's miter joins.
#[test]
fn a_gradient_that_does_not_extend_keeps_the_spikes_of_a_stroke() {
    // The join at (50, 30) reaches about three line widths down the page, past the line's own box.
    let d = boxed_shading("", UNMOVED, "/Pattern CS /P0 SCN 6 w 40 90 m 50 30 l 60 90 l S");
    let clips = clip_group_nodes(&d);
    let [band] = clips.as_slice() else { panic!("one clip group: {clips:#?}") };
    let (band, line) = (band.geometric_bounds().unwrap(), objects(&d)[0].visual_bounds().unwrap());
    assert!(line.height() > 75.0, "the spike is part of the line: {line:?}");
    assert!(band.y0 <= line.y0 && band.y1 >= line.y1, "{line:?} in {band:?}");
}

/// A red to blue shading from x = 20 to x = 80 with `entries`, as `/Sh0` and in pattern `/P0`
/// (placed by `matrix`), drawn by `content`.
fn boxed_shading(entries: &str, matrix: &str, content: &str) -> Document {
    let shading = format!(
        "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [20 0 80 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> {entries} >>"
    );
    let resources = format!(
        "/Shading << /Sh0 {shading} >> /Pattern << /P0 << /PatternType 2 /Matrix [{matrix}] /Shading {shading} >> >> /ExtGState << /Half << /ca 0.5 /BM /Multiply >> >>"
    );
    open(&one_page(content, &resources, &[]))
}

/// GUARDS: a stroke in an unevenly scaled space, which opens as wide as the file draws it, or at its
/// average width when it is thinner than a hairline somewhere.
#[test]
fn a_shading_box_clips_an_unevenly_scaled_stroke() {
    // Half a point to each side of the line, in the file and as it opens: all in the box.
    let d = boxed_shading("/Extend [true true] /BBox [0 49 100 51]", UNMOVED, "/Pattern CS /P0 SCN 1 w 16 0 0 1 0 50 cm 1 0 m 5 0 l S");
    assert!(clip_group_nodes(&d).is_empty(), "{:#?}", clip_group_nodes(&d));
    // With round caps: a twentieth of a point to each side in the file, a fifth as it opens.
    let d = boxed_shading("/Extend [true true] /BBox [0 49.9 100 50.1]", UNMOVED, "/Pattern CS /P0 SCN 1 J 0.1 w 16 0 0 1 0 50 cm 1 0 m 5 0 l S");
    let clips = clip_group_nodes(&d);
    let [c] = clips.as_slice() else { panic!("one clip group: {clips:#?}") };
    assert!(c.geometric_bounds().unwrap().height() < 0.21, "{:?}", c.geometric_bounds());
    // A line off the page whose stroke reaches 2 pt onto it: the strip stays, in the box.
    let d = boxed_shading("/Extend [true true] /BBox [0 30 1 70]", UNMOVED, "/Pattern CS /P0 SCN 8 w 2 0 0 1 0 0 cm -3 0 m -3 100 l S");
    assert_eq!(clip_group_nodes(&d).len(), 1);
    let objs = objects(&d);
    let [n] = objs.as_slice() else { panic!("one object: {objs:#?}") };
    assert!(n.visual_bounds().unwrap().x1 > 1.0, "{:?}", n.visual_bounds());
}

/// The clip groups of `d`.
fn clip_group_nodes(d: &Document) -> Vec<Node> {
    all(d).into_iter().filter(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })).collect()
}

const UNMOVED: &str = "1 0 0 1 0 0";

#[test]
fn a_shading_paints_only_inside_its_box() {
    // `sh` has no shape of its own: its area becomes the box.
    let d = boxed_shading("/Extend [true true] /BBox [30 40 70 60]", UNMOVED, "/Sh0 sh");
    let objs = objects(&d);
    let [n] = objs.as_slice() else { panic!("one object: {objs:#?}") };
    assert!(near(n.geometric_bounds().unwrap(), Rect::new(30.0, 40.0, 70.0, 60.0)), "{:?}", n.geometric_bounds());
    assert!(clip_group_nodes(&d).is_empty());
    let d = boxed_shading("/Extend [true true] /BBox [130 40 170 60]", UNMOVED, "/Sh0 sh");
    assert!(objects(&d).is_empty(), "a box off the painted area leaves nothing");

    // A shape or a stroke painted with the pattern keeps its outline, clipped to the box, which
    // the pattern's matrix places (here 10 to the right and 20 up; the page's y runs down).
    for paint in ["/Pattern cs /P0 scn 5 5 90 90 re f", "/Pattern CS /P0 SCN 10 w 10 10 80 80 re S"] {
        let d = boxed_shading("/Extend [true true] /BBox [30 0 70 40]", "1 0 0 1 10 20", paint);
        let clips = clip_group_nodes(&d);
        let [c] = clips.as_slice() else { panic!("one clip group: {clips:#?}") };
        assert!(near(c.geometric_bounds().unwrap(), Rect::new(40.0, 40.0, 80.0, 80.0)), "{paint}: {:?}", c.geometric_bounds());
        assert!(objects(&d)[0].geometric_bounds().unwrap().width() > 75.0, "{paint}: the whole shape");
    }

    // A box around all that is painted clips nothing.
    let d = boxed_shading("/Extend [true true] /BBox [0 0 100 100]", UNMOVED, "/Pattern cs /P0 scn 5 5 90 90 re f");
    assert!(clip_group_nodes(&d).is_empty());
}

#[test]
fn a_shading_background_shows_where_the_gradient_does_not_reach() {
    let green = Color::rgb(0.0, 1.0, 0.0);
    let fill = "/Pattern cs /P0 scn 5 5 90 90 re f";
    let bounds = Rect::new(5.0, 5.0, 95.0, 95.0);
    let d = boxed_shading("/Background [0 1 0]", UNMOVED, fill);
    let objs = objects(&d);
    let [under, gradient] = objs.as_slice() else { panic!("the background and the gradient: {objs:#?}") };
    assert_eq!(fill_color(under), Some(green));
    assert!(near(under.geometric_bounds().unwrap(), bounds), "{:?}", under.geometric_bounds());
    assert!(matches!(gradient.appearance.fill().map(|f| &f.paint), Some(Paint::Gradient(_))));
    let clips = clip_group_nodes(&d);
    let [c] = clips.as_slice() else { panic!("only the gradient is clipped: {clips:#?}") };
    assert!(c.geometric_bounds().unwrap().width() < 61.0, "{:?}", c.geometric_bounds());

    // The box bounds the background too: a clip round both.
    let d = boxed_shading("/Background [0 1 0] /BBox [10 30 90 70]", UNMOVED, fill);
    let outer = clip_group_nodes(&d).into_iter().find(|c| near(c.geometric_bounds().unwrap(), Rect::new(10.0, 30.0, 90.0, 70.0))).expect("the box");
    let mut inside = vec![];
    outer.walk(&mut |n| inside.push(fill_color(n)));
    assert!(inside.contains(&Some(green)), "{outer:#?}");

    // The two are one paint: opacity and blending apply to them together.
    let d = boxed_shading("/Background [0 1 0]", UNMOVED, &format!("/Half gs {fill}"));
    assert!(objects(&d).iter().all(|n| n.appearance.items.iter().all(|i| i.opacity() == 1.0)));
    let both = all(&d).into_iter().find(|n| matches!(n.kind, NodeKind::Group { clip: false, .. })).expect("a group of both");
    assert!((both.opacity - 0.5).abs() < 0.01 && both.blend == BlendMode::Multiply, "{both:?}");

    // `sh` ignores the background, and a gradient that covers the shape hides it.
    for (entries, content) in [("/Background [0 1 0]", "/Sh0 sh"), ("/Background [0 1 0] /Extend [true true]", fill)] {
        let d = boxed_shading(entries, UNMOVED, content);
        assert!(!objects(&d).iter().any(|n| fill_color(n).is_some()), "{entries}: {content}");
    }
}

/// GUARDS: a mesh shading's box and background, which take another way in than gradients do, for a path and
/// for an image mask that paints all of the same square.
#[test]
fn a_mesh_shading_keeps_its_box_and_background() {
    // One free-form triangle: a flag, x, y (0 to 100) and RGB per corner.
    let data = "00 1A 1A FF0000 00 E6 1A 00FF00 00 80 E6 0000FF >";
    let mesh = stream(
        "/ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 100 0 100 0 1 0 1 0 1] /BBox [0 0 50 100] /Background [1 1 0] /Filter /ASCIIHexDecode",
        data,
    );
    let f = first_extra(1);
    let resources = format!("/Pattern << /P0 << /PatternType 2 /Shading {f} 0 R >> >>");
    for square in ["0 0 100 100 re f", "q 100 0 0 100 0 0 cm BI /W 1 /H 1 /IM true /BPC 1 /F /AHx ID 00> EI Q"] {
        let d = open(&one_page(&format!("/Pattern cs /P0 scn {square}"), &resources, &[&mesh]));
        assert!(objects(&d).iter().any(|n| fill_color(n) == Some(Color::rgb(1.0, 1.0, 0.0))), "the background: {square}");
        let clips = clip_group_nodes(&d);
        let [c] = clips.as_slice() else { panic!("the mesh in its box: {clips:#?}") };
        assert!(near(c.geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 50.0, 100.0)), "{square}: {:?}", c.geometric_bounds());
        let mut meshes = 0;
        c.walk(&mut |n| meshes += usize::from(matches!(n.kind, NodeKind::Mesh(_))));
        assert_eq!(meshes, 1, "{square}");
    }
}

/// ISO 32000-1 Type 3 radial shadings allow `r0 > r1` (outer-to-inner): the imported gradient must
/// orient stops monotonically from the inner radius to the outer radius with the outer radius as
/// its extent, and `extend_clip` must map `Extend[0]` to the outer circle and `Extend[1]` to the
/// inner hole.
#[test]
fn a_decreasing_radial_shading_keeps_its_stops_radius_and_extend_clip() {
    let shading = |coords: &str, extend: &str| {
        format!(
            "/Shading << /Sh0 << /ShadingType 3 /ColorSpace /DeviceRGB /Coords [{coords}] /Extend [{extend}] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >>"
        )
    };
    let find_grad = |d: &Document| {
        all(d)
            .into_iter()
            .find_map(|n| n.appearance.items.iter().find_map(|i| if let Paint::Gradient(g) = i.paint() { Some(g.clone()) } else { None }))
            .expect("a radial gradient")
    };

    // r0=50 -> r1=0: red at outer rim (offset 1), blue at center (offset 0), radius 50.
    let d = open(&one_page("/Sh0 sh", &shading("50 50 50 50 50 0", "true true"), &[]));
    let g = find_grad(&d);
    let geom = g.geom.expect("radial geom");
    assert!((geom.length() - 50.0).abs() < 0.05, "{geom:?}");
    let (center, _) = g.gradient.sample(0.0);
    let (mid, _) = g.gradient.sample(0.5);
    let (rim, _) = g.gradient.sample(1.0);
    assert_eq!(center.to_rgb(), [0.0, 0.0, 1.0]);
    assert!((mid.to_rgb()[0] - 0.5).abs() < 0.02 && (mid.to_rgb()[2] - 0.5).abs() < 0.02, "{mid:?}");
    assert_eq!(rim.to_rgb(), [1.0, 0.0, 0.0]);

    // r0=50 -> r1=10 with Extend [false true]: bounded by outer circle r=50, no inner hole,
    // stops run monotonically from offset 0.2 (blue) to 1.0 (red).
    let d = open(&one_page("/Sh0 sh", &shading("50 50 50 50 50 10", "false true"), &[]));
    let g = find_grad(&d);
    let geom = g.geom.expect("radial geom");
    assert!((geom.length() - 50.0).abs() < 0.05, "{geom:?}");
    assert!(g.gradient.stops.windows(2).all(|w| w[0].offset <= w[1].offset), "{:?}", g.gradient.stops);
    assert!((g.gradient.stops.first().unwrap().offset - 0.2).abs() < 0.01, "{:?}", g.gradient.stops);
    assert!((g.gradient.stops.last().unwrap().offset - 1.0).abs() < 0.01, "{:?}", g.gradient.stops);
    let (inner_col, _) = g.gradient.sample(0.2);
    let (outer_col, _) = g.gradient.sample(1.0);
    assert_eq!(inner_col.to_rgb(), [0.0, 0.0, 1.0]);
    assert_eq!(outer_col.to_rgb(), [1.0, 0.0, 0.0]);
    let even_odd_clip = |d: &Document| -> PathData {
        all(d)
            .into_iter()
            .find_map(|n| {
                let NodeKind::Group { children, clip: true } = &n.kind else { return None };
                let NodeKind::Path { path, rule: FillRule::EvenOdd, .. } = &children.first()?.kind else { return None };
                Some(path.clone())
            })
            .expect("extend_clip even-odd path")
    };
    let clip_path = even_odd_clip(&d);
    let b = clip_path.to_bezpath().bounding_box();
    assert!((b.x0 - 0.0).abs() < 0.5 && (b.x1 - 100.0).abs() < 0.5 && (b.y0 - 0.0).abs() < 0.5 && (b.y1 - 100.0).abs() < 0.5, "{b:?}");
    assert_eq!(clip_path.subpaths.len(), 1, "Extend [false true] must not punch an inner hole");

    // r0=50 -> r1=10 with Extend [true false]: extends past outer circle, punches inner hole r=10.
    let d = open(&one_page("/Sh0 sh", &shading("50 50 50 50 50 10", "true false"), &[]));
    let clip_path = even_odd_clip(&d);
    assert_eq!(clip_path.subpaths.len(), 2, "Extend [true false] must include outer rect and inner hole");
    let hole = PathData { subpaths: vec![clip_path.subpaths[1].clone()] }.to_bezpath().bounding_box();
    assert!((hole.x0 - 40.0).abs() < 0.5 && (hole.x1 - 60.0).abs() < 0.5 && (hole.y0 - 40.0).abs() < 0.5 && (hole.y1 - 60.0).abs() < 0.5, "{hole:?}");

    // Off-center r0=50 at (50, 50) -> r1=10 at (60, 50): cone apex is at (62.5, 50).
    let d = open(&one_page("/Sh0 sh", &shading("50 50 50 60 50 10", "true true"), &[]));
    let geom = find_grad(&d).geom.expect("off-center geom");
    let focal = geom.focal.expect("off-center focal point");
    assert!((focal.x - 62.5).abs() < 0.1 && (focal.y - 50.0).abs() < 0.1, "{focal:?}");
}

/// The circles of a radial shading come in either order (ISO 32000-1 8.7.4.5.4): drawn from its
/// outer circle inwards with its colors and `Extend` turned around, it gives the gradient and the
/// clip it gives from its inner circle outwards.
#[test]
fn a_radial_shading_reads_the_same_from_either_circle() {
    // Red to blue over the first quarter from the inner circle, then green.
    let outwards = "/Bounds [0.25] /Encode [0 1 0 1] /Functions [<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> << /FunctionType 2 /Domain [0 1] /C0 [0 1 0] /C1 [0 1 0] /N 1 >>]";
    let inwards = "/Bounds [0.75] /Encode [0 1 0 1] /Functions [<< /FunctionType 2 /Domain [0 1] /C0 [0 1 0] /C1 [0 1 0] /N 1 >> << /FunctionType 2 /Domain [0 1] /C0 [0 0 1] /C1 [1 0 0] /N 1 >>]";
    // The gradient, and the bounds of each part of the clip around it.
    let shade = |from: &str, to: &str, extend: &str, function: &str| -> (GradientPaint, Vec<Rect>) {
        let shading = format!(
            "/Shading << /Sh0 << /ShadingType 3 /ColorSpace /DeviceRGB /Coords [{from} {to}] /Extend [{extend}] /Function << /FunctionType 3 /Domain [0 1] {function} >> >> >>"
        );
        let nodes = all(&open(&one_page("/Sh0 sh", &shading, &[])));
        let gradient = nodes
            .iter()
            .find_map(|n| match n.appearance.fill().map(|f| &f.paint) {
                Some(Paint::Gradient(g)) => Some((**g).clone()),
                _ => None,
            })
            .expect("a gradient fill");
        let clip = nodes.iter().find_map(|n| match &n.kind {
            NodeKind::Path { path, rule: FillRule::EvenOdd, .. } => Some(path),
            _ => None,
        });
        let parts = clip.map_or(vec![], |path| {
            path.subpaths.iter().map(|s| PathData { subpaths: vec![s.clone()] }.to_bezpath().bounding_box()).collect::<Vec<_>>()
        });
        (gradient, parts)
    };
    // A point at the center, a point off it, and a ring off center.
    for (inner, outer) in [("50 50 0", "50 50 40"), ("60 50 0", "50 50 40"), ("60 50 10", "50 50 40")] {
        // Whether it extends inside its inner circle and past its outer one.
        for (extend_out, extend_in) in [("false false", "false false"), ("true false", "false true"), ("false true", "true false")] {
            let case = format!("{inner} to {outer}, Extend [{extend_out}]");
            let ((a, a_clip), (b, b_clip)) = (shade(inner, outer, extend_out, outwards), shade(outer, inner, extend_in, inwards));
            let (ga, gb) = (a.geom.expect("a placed gradient"), b.geom.expect("a placed gradient"));
            assert!(ga.start.distance(gb.start) < 1e-3 && ga.end.distance(gb.end) < 1e-3, "{case}: {ga:?} {gb:?}");
            assert!(ga.focal_point().distance(gb.focal_point()) < 1e-3, "{case}: {ga:?} {gb:?}");
            for g in [&a, &b] {
                let stops = &g.gradient.stops;
                assert!(stops.len() >= 3, "{case}: a stop at each end and at the change: {stops:?}");
                assert!(stops.windows(2).all(|w| w[0].offset <= w[1].offset), "{case}: {stops:?}");
            }
            // Away from the hard change, at 0.25 of the radius from a point and 0.44 from the ring.
            for t in [0.1, 0.2, 0.35, 0.6, 0.9] {
                let ([r, g, b], [r2, g2, b2]) = (a.gradient.sample(t).0.to_rgb(), b.gradient.sample(t).0.to_rgb());
                let apart = (r - r2).abs().max((g - g2).abs()).max((b - b2).abs());
                assert!(apart < 0.02, "{case} at {t}: {:?} {:?}", [r, g, b], [r2, g2, b2]);
            }
            assert!(!a_clip.is_empty(), "{case}: a shading not extended both ways is clipped");
            assert_eq!(a_clip.len(), b_clip.len(), "{case}");
            for (p, q) in a_clip.iter().zip(&b_clip) {
                let apart = [p.x0 - q.x0, p.y0 - q.y0, p.x1 - q.x1, p.y1 - q.y1];
                assert!(apart.iter().all(|d| d.abs() < 1e-3), "{case}: {p:?} {q:?}");
            }
        }
    }
    // A growing ring off center has its focal point at the apex of its cone too, not at the
    // center of its inner circle.
    let (g, _) = shade("60 50 10", "50 50 40", "true true", outwards);
    let focal = g.geom.expect("a placed gradient").focal_point();
    assert!(focal.distance(craft_geom::Point::new(60.0 + 10.0 / 3.0, 50.0)) < 1e-3, "{focal:?}");
}

/// Circles that don't hold each other lie on a cone (ISO 32000-1 8.7.4.5.4): the shading paints
/// between the lines that touch both, on to their crossing where it extends past the smaller circle
/// and away from it where it extends past the larger one, in either order of the circles.
#[test]
fn a_radial_shading_between_circles_apart_paints_its_cone() {
    let shade = |coords: &str, extend: &str| {
        let shading = format!(
            "/Shading << /Sh0 << /ShadingType 3 /ColorSpace /DeviceRGB /Coords [{coords}] /Extend [{extend}] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >>"
        );
        let nodes = all(&open(&one_page("/Sh0 sh", &shading, &[])));
        let gradient = nodes
            .iter()
            .find_map(|n| match n.appearance.fill().map(|f| &f.paint) {
                Some(Paint::Gradient(g)) => Some((**g).clone()),
                _ => None,
            })
            .expect("a gradient fill");
        let clip = nodes
            .iter()
            .find_map(|n| match &n.kind {
                NodeKind::Path { path, rule: FillRule::EvenOdd, .. } => Some(path.to_bezpath()),
                _ => None,
            })
            .expect("a clip around the cone");
        (gradient, clip)
    };
    // The larger circle, the smaller one, whether it extends past each, and points it paints and
    // leaves bare. The first pair's lines cross at (90, 50), the second's circles overlap.
    type Points = &'static [(f64, f64)];
    let cases: [(&str, &str, [bool; 2], Points, Points); 5] = [
        (
            "30 50 20",
            "60 50 10",
            [false, true],
            &[(80.0, 50.0), (87.0, 50.0), (55.0, 50.0), (30.0, 50.0)],
            &[(80.0, 60.0), (95.0, 50.0), (5.0, 50.0)],
        ),
        ("30 50 20", "60 50 10", [false, false], &[(65.0, 50.0), (45.0, 64.0), (30.0, 50.0)], &[(80.0, 50.0), (5.0, 50.0), (60.0, 64.0)]),
        ("30 50 20", "60 50 10", [true, false], &[(5.0, 50.0), (2.0, 70.0), (2.0, 30.0), (55.0, 50.0)], &[(2.0, 85.0), (80.0, 50.0)]),
        ("30 50 20", "60 50 10", [true, true], &[(5.0, 50.0), (2.0, 70.0), (80.0, 50.0)], &[(2.0, 85.0), (80.0, 60.0), (95.0, 50.0)]),
        ("40 50 20", "60 50 15", [false, false], &[(30.0, 50.0), (70.0, 50.0), (50.0, 67.5)], &[(52.0, 50.0), (80.0, 50.0), (10.0, 50.0)]),
    ];
    for (big, small, [past_big, past_small], painted, bare) in cases {
        for (coords, extend) in [(format!("{big} {small}"), [past_big, past_small]), (format!("{small} {big}"), [past_small, past_big])] {
            let (g, clip) = shade(&coords, &format!("{} {}", extend[0], extend[1]));
            let inside = |&(x, y): &(f64, f64)| clip.winding(craft_geom::Point::new(x, y)) % 2 != 0;
            for p in painted {
                assert!(inside(p), "[{coords}] {extend:?} paints {p:?}: {clip:?}");
            }
            for p in bare {
                assert!(!inside(p), "[{coords}] {extend:?} leaves {p:?} bare: {clip:?}");
            }
            // The tip past the smaller circle takes that circle's color, which a radial gradient
            // can't give it. Not extended past its end circle, the larger one, the shading shows
            // the circles' leading edges inside it, which a linear gradient can't.
            let kind = if past_small && extend[1] { GradientKind::Linear } else { GradientKind::Radial };
            assert_eq!(g.gradient.kind, kind, "[{coords}] {extend:?}");
        }
    }
    // Along the line through the centers, from the start circle's trailing edge to the end one's.
    let (g, _) = shade("30 50 20 60 50 10", "false true");
    let geom = g.geom.expect("a placed gradient");
    assert!(
        geom.start.distance(craft_geom::Point::new(10.0, 50.0)) < 1e-3 && geom.end.distance(craft_geom::Point::new(50.0, 50.0)) < 1e-3,
        "{geom:?}"
    );
    assert_eq!([0.0, 1.0].map(|t| g.gradient.sample(t).0.to_rgb()), [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]);
    // The smaller circle is inside the larger one but for its rim: the focal point shows it best.
    let (g, _) = shade("30 50 20 49.1 50 1", "false true");
    assert_eq!(g.gradient.kind, GradientKind::Radial);
    // Such circles still lie on a cone, which bounds a shading that extends past the larger one:
    // the tip of theirs is at (40.2, 50). Otherwise the larger circle bounds it, without that tip.
    let cases: [([bool; 2], Points, Points); 4] = [
        ([true, true], &[(5.0, 50.0), (20.0, 90.0), (39.0, 50.0), (35.0, 50.0)], &[(45.0, 50.0), (60.0, 50.0), (39.0, 60.0)]),
        ([true, false], &[(5.0, 50.0), (20.0, 90.0), (35.0, 50.0)], &[(45.0, 50.0), (39.0, 60.0)]),
        ([false, true], &[(25.0, 50.0), (35.0, 50.0)], &[(40.15, 50.0), (45.0, 50.0), (5.0, 50.0)]),
        ([false, false], &[(25.0, 50.0), (30.0, 58.0)], &[(35.0, 50.0), (45.0, 50.0), (5.0, 50.0)]),
    ];
    for ([past_big, past_small], painted, bare) in cases {
        for (coords, extend) in [("30 50 10 35.1 50 5", [past_big, past_small]), ("35.1 50 5 30 50 10", [past_small, past_big])] {
            let (_, clip) = shade(coords, &format!("{} {}", extend[0], extend[1]));
            for (points, paints) in [(painted, true), (bare, false)] {
                for &(x, y) in points {
                    let inside = clip.winding(craft_geom::Point::new(x, y)) % 2 != 0;
                    assert_eq!(inside, paints, "[{coords}] {extend:?} at ({x}, {y}): {clip:?}");
                }
            }
        }
    }
}

/// A shape that a cone shading extended at both ends covers opens as one path, not in a clip
/// group. A background of the shading pattern shows around the cone, under the clip group.
#[test]
fn a_shape_inside_a_cone_shading_is_not_clipped() {
    let yellow = Some(Color::rgb(1.0, 1.0, 0.0));
    let opens = |rect: &str, background: &str| {
        let pattern = format!(
            "/Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 3 /ColorSpace /DeviceRGB /Coords [30 50 20 60 50 10] /Extend [true true] {background} /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >> >>"
        );
        let nodes = all(&open(&one_page(&format!("/Pattern cs /P0 scn {rect} re f"), &pattern, &[])));
        assert!(nodes.iter().any(|n| matches!(n.appearance.fill().map(|f| &f.paint), Some(Paint::Gradient(_)))), "{rect}: a gradient fill");
        let clipped = nodes.iter().any(|n| matches!(n.kind, NodeKind::Path { rule: FillRule::EvenOdd, .. }));
        (clipped, nodes.iter().any(|n| fill_color(n) == yellow))
    };
    let background = "/Background [1 1 0]";
    assert_eq!(opens("55 45 10 10", ""), (false, false), "inside the cone");
    assert_eq!(opens("55 5 10 90", ""), (true, false), "across its sides");
    assert_eq!(opens("55 45 10 10", background), (false, false), "inside the cone, which hides the background");
    assert_eq!(opens("55 5 10 90", background), (true, true), "across its sides, over the background");
}

/// GUARDS: an exponential function with N off 1 (how a gradient midpoint is written) keeps its
/// curve: sampled stops must follow it, not collapse to the two ends because neighbouring samples
/// look straight.
#[test]
fn a_shading_with_an_exponent_keeps_its_curve() {
    let shading = "/Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [1 1 1] /N 1.4234 >> >> >>";
    let d = open(&one_page("/Sh0 sh", shading, &[]));
    let g = all(&d)
        .into_iter()
        .find_map(|n| n.appearance.items.iter().find_map(|i| if let Paint::Gradient(g) = i.paint() { Some(g.clone()) } else { None }))
        .expect("a gradient");
    assert!(g.gradient.stops.len() > 2, "{:?}", g.gradient.stops);
    // Halfway along, the curve is at 0.5^1.4234 ≈ 0.373, well off the straight 0.5.
    let (c, _) = g.gradient.sample(0.5);
    let v = c.to_rgb()[0];
    assert!((v - 0.5f32.powf(1.4234)).abs() < 0.01, "{v}");
}

/// A 100 × 100 square filled with a function-based shading (type 1) over `domain`, placed by
/// `matrix`, whose PostScript calculator function is `program` (x y → r g b).
fn function_shading(domain: &str, matrix: &str, program: &str) -> ImportReport {
    let f = first_extra(1);
    let resources = format!(
        "/Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 1 /ColorSpace /DeviceRGB /Domain [{domain}] /Matrix [{matrix}] /Function {f} 0 R >> >> >>"
    );
    let function = stream(&format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1]"), program);
    open_with(&one_page("/Pattern cs /P0 scn 0 0 100 100 re f", &resources, &[&function]), |_| {})
}

/// A browser writes a repeating linear gradient as a function-based shading whose colour changes
/// along one axis only: it comes in as a linear gradient with hard stops, red and white as in the
/// file, not as a flat grey (#3621).
#[test]
fn a_function_based_shading_along_one_axis_becomes_a_linear_gradient() {
    let _held = shadings();
    // Four stripes of red, then white, across the square (x 0..4 over 100 pt).
    let r = function_shading("0 4 0 1", "25 0 0 100 0 0", "{ pop dup truncate sub 0.5 le { 1 0 0 } { 1 1 1 } ifelse }");
    assert!(!r.warnings.iter().any(|w| w.contains("flat")), "{:?}", r.warnings);
    let g = all(&r.document)
        .into_iter()
        .find_map(|n| match n.appearance.fill().map(|f| &f.paint) {
            Some(Paint::Gradient(g)) => Some(g.clone()),
            _ => None,
        })
        .expect("a gradient fill");
    assert_eq!(g.gradient.kind, GradientKind::Linear);
    let (red, white) = ([1.0, 0.0, 0.0], [1.0, 1.0, 1.0]);
    assert!(g.gradient.stops.iter().all(|s| s.color.to_rgb() == red || s.color.to_rgb() == white), "{:?}", g.gradient.stops);
    let geom = g.geom.as_ref().unwrap();
    assert!((geom.start.x - 0.0).abs() < 0.01 && (geom.end.x - 100.0).abs() < 0.01, "across the square: {geom:?}");
    for (t, want) in [(0.06, red), (0.19, white), (0.31, red), (0.44, white), (0.56, red), (0.94, white)] {
        assert_eq!(g.gradient.sample(t).0.to_rgb(), want, "at {t}");
    }
    // The colour changes where the file's does (x = 0.5, 1 … 3.5, and at x = 4 itself, red
    // again): hard stops, not ramps.
    let edges: Vec<f32> =
        g.gradient.stops.windows(2).filter(|w| (w[0].offset - w[1].offset).abs() < 1e-4 && w[0].color != w[1].color).map(|w| w[0].offset).collect();
    assert_eq!(edges.len(), 8, "{:?}", g.gradient.stops);
    for (k, e) in edges.iter().take(7).enumerate() {
        assert!((e - (k + 1) as f32 / 8.0).abs() < 1e-4, "change {k} at {e}");
    }
}

/// A function-based shading whose calculator function turns the angle about the origin into a gray
/// ramp (`atan` gives the angle of `y` over `x` in degrees, 0 to 360, ISO 32000-1 7.10.5) comes in
/// as a conic gradient about the origin's place on the page, turning the way the page shows it.
#[test]
fn a_function_based_shading_around_the_origin_becomes_a_conic_gradient() {
    use craft_geom::Point;
    let _held = shadings();
    // The origin at the square's center, a unit 50 pt.
    let r = function_shading("-1 1 -1 1", "50 0 0 50 50 50", "{ exch atan 360 div dup dup }");
    assert!(!r.warnings.iter().any(|w| w.contains("flat")), "{:?}", r.warnings);
    let g = all(&r.document)
        .into_iter()
        .find_map(|n| match n.appearance.fill().map(|f| &f.paint) {
            Some(Paint::Gradient(g)) => Some(g.clone()),
            _ => None,
        })
        .expect("a gradient fill");
    assert_eq!(g.gradient.kind, GradientKind::Conic);
    let geom = g.geom.unwrap();
    assert!(geom.start.distance(Point::new(50.0, 50.0)) < 0.01, "{geom:?}");
    // The page's y runs up, the document's down: the sweep turns counterclockwise on the page,
    // through the top of the square a quarter turn on.
    assert!(geom.is_mirrored(), "{geom:?}");
    for (x, y, want) in [(90.0, 48.0, 0.0), (50.0, 10.0, 0.25), (10.0, 50.0, 0.5), (50.0, 90.0, 0.75), (90.0, 52.0, 1.0)] {
        let gray = g.gradient.sample(geom.param_at(GradientKind::Conic, Point::new(x, y)) as f32).0.to_rgb()[0];
        assert!((gray - want).abs() < 0.03, "({x}, {y}): {gray} vs {want}");
    }
}

/// The same shading over a domain that leaves the origin out (the conic's center lies off the
/// painted area) comes in as a conic gradient too, with the colors the domain shows, whether or not
/// the seam (angle 0) runs through it. So does one over a domain with an edge next to the origin, also
/// where the function has one angle for every point next to the y axis.
#[test]
fn a_function_based_shading_beside_the_origin_becomes_a_conic_gradient() {
    use craft_geom::Point;
    let _held = shadings();
    // The page angle uses a positive vertical offset above the origin.
    let turn = |x: f64, y: f64| (50.0 - y).atan2(x - 50.0).to_degrees().rem_euclid(360.0) / 360.0;
    let right = [(52.0, 5.0), (52.0, 95.0), (90.0, 40.0), (90.0, 60.0), (75.0, 20.0)];
    let below = [(5.0, 52.0), (95.0, 53.0), (40.0, 90.0), (60.0, 90.0), (20.0, 75.0)];
    let below_right = [(52.0, 95.0), (95.0, 53.0), (60.0, 90.0), (90.0, 60.0), (75.0, 75.0)];
    let plain = "{ exch atan 360 div dup dup }";
    let guarded = "{ exch dup dup 0.0001 lt exch -0.0001 gt and { pop 0.0001 } if atan 360 div dup dup }";
    let stretched = "{ 5 mul exch dup 0 lt { exch pop abs 250 mul } { atan 360 div } ifelse dup dup }";
    let (units, points_of) = ("50 0 0 50 50 50", "1 0 0 1 50 50");
    let stretched_points = [(55.0, 45.0), (55.0, 55.0), (60.0, 30.0), (60.0, 70.0), (90.0, 30.0)];
    for (domain, matrix, program, points) in [
        // Right of the origin, across the seam.
        ("0.2 1 -0.6 0.6", units, plain, [(70.0, 30.0), (70.0, 70.0), (90.0, 45.0), (90.0, 55.0), (65.0, 25.0)]),
        // Above it.
        ("-1 1 0.2 1", units, plain, [(50.0, 20.0), (20.0, 30.0), (80.0, 30.0), (5.0, 35.0), (95.0, 5.0)]),
        // The origin on its left edge: the rays it shows run from straight down to straight up.
        ("0 1 -1 1", units, plain, right),
        // The left edge a little to the left of the origin.
        ("-0.00000003 1 -1 1", units, guarded, right),
        ("-0.00000003 50 -50 50", points_of, guarded, right),
        ("-0.0003 50 -50 50", points_of, guarded, right),
        ("-0.004 50 -50 50", points_of, guarded, right),
        // The left edge 0.2 pt to the left of it: close to the center, a ray near the y axis is where the function has one angle.
        ("-0.004 1 -1 1", units, guarded, right),
        // The top edge 0.2 pt and 0.02 pt above it: a ray into that strip can be next to the y axis as a whole.
        ("-1 1 -1 0.004", units, guarded, below),
        ("-1 1 -1 0.0004", units, guarded, below),
        // The angle uses the page offsets on the right, and the gray varies with x in the 0.004 pt strip on the left.
        ("-0.004 50 -10 10", "1 0 0 5 50 50", stretched, stretched_points),
        // The right edge a little to the right of it.
        ("-50 0.004 -50 50", points_of, guarded, right.map(|(x, y)| (100.0 - x, y))),
        // The top edge a little above it.
        ("-50 50 -50 0.00000003", points_of, guarded, below),
        ("-50 50 -50 0.003", points_of, guarded, below),
        // The top left corner a little beside it, across both edges.
        ("-0.003 50 -50 0.003", points_of, guarded, below_right),
    ] {
        let r = function_shading(domain, matrix, program);
        let g = all(&r.document)
            .into_iter()
            .find_map(|n| match n.appearance.fill().map(|f| &f.paint) {
                Some(Paint::Gradient(g)) => Some(g.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{domain}: a gradient fill, {:?}", r.warnings));
        assert_eq!(g.gradient.kind, GradientKind::Conic, "{domain}");
        let geom = g.geom.unwrap();
        assert!(geom.start.distance(Point::new(50.0, 50.0)) < 0.01, "{domain}: {geom:?}");
        for (x, y) in points {
            let gray = g.gradient.sample(geom.param_at(GradientKind::Conic, Point::new(x, y)) as f32).0.to_rgb()[0];
            let want = turn(x, y) as f32;
            assert!((gray - want).abs() < 0.03, "{domain} ({x}, {y}): {gray} vs {want}");
        }
    }
}

/// Art whose color differs along a ray from the origin is no conic gradient: a strip left of the origin
/// that is wide enough to see, a disc of 2 pt about the origin when an edge of the domain is next to it, and
/// a ring that none but the points a quarter of the way out are in.
#[test]
fn a_function_based_shading_with_other_colors_in_a_strip_a_disc_or_a_ring_is_no_conic_gradient() {
    let _held = shadings();
    let disc = "{ 2 copy dup mul exch dup mul add 0.0016 lt { pop pop 1 0 0 } { exch atan 360 div dup dup } ifelse }";
    let strip = "{ exch dup 0 lt { pop abs dup dup } { atan 360 div dup dup } ifelse }";
    let ring = "{ 2 copy dup mul exch dup mul add dup 0.09 gt exch 0.16 lt and { pop pop 1 0 0 } { exch atan 360 div dup dup } ifelse }";
    let plain = "{ exch atan 360 div dup dup }";
    // A disc of 15 pt in a space whose unit is 100,000 pt.
    let small = "{ 2 copy dup mul exch dup mul add 0.0000000225 lt { pop pop 1 0 0 } { exch atan 360 div dup dup } ifelse }";
    // A disc of 40 pt in a space whose unit is 500,000 pt.
    let tiny = "{ 2 copy dup mul exch dup mul add 0.0000000064 lt { pop pop 1 0 0 } { exch atan 360 div dup dup } ifelse }";
    let units = "50 0 0 50 50 50";
    for (domain, matrix, program, conic) in [
        ("-0.004 1 -1 1", units, strip, false),
        ("-0.00002 1 -1 1", units, disc, false),
        // The points nearest to the origin are closer to the y axis than the points that have one angle.
        ("-0.00011 1 -1 1", units, disc, false),
        ("-0.00011 0.001 -0.001 0.001", "500000 0 0 500000 50 50", tiny, false),
        ("-1 1 -1 0.00002", units, disc, false),
        ("-0.000001 0.001 -0.001 0.001", "100000 0 0 100000 0 50", small, false),
        ("-1 1 -1 1", units, ring, false),
        ("-1 1 -1 1", units, plain, true),
    ] {
        let r = function_shading(domain, matrix, program);
        let found = all(&r.document)
            .into_iter()
            .any(|n| matches!(n.appearance.fill().map(|f| &f.paint), Some(Paint::Gradient(g)) if g.gradient.kind == GradientKind::Conic));
        assert_eq!(found, conic, "{domain}: {program}");
        assert_eq!(r.warnings.iter().any(|w| w.contains("average colour")), !conic, "{domain}: {program}: {:?}", r.warnings);
    }
}

/// A function-based shading whose calculator function turns `abs(x) + abs(y)` into a gray ramp
/// (ISO 32000-1 7.10.5; the ramp clipped to 1 past the square with corners at the domain's edges)
/// comes in as a diamond gradient about the origin's place on the page. A ramp along a circle
/// about the origin does not.
#[test]
fn a_function_based_shading_of_squares_about_the_origin_becomes_a_diamond_gradient() {
    use craft_geom::Point;
    let _held = shadings();
    let fill = |r: &ImportReport| {
        all(&r.document).into_iter().find_map(|n| match n.appearance.fill().map(|f| &f.paint) {
            Some(Paint::Gradient(g)) => Some(g.clone()),
            _ => None,
        })
    };
    // The origin at the square's center, a unit 50 pt.
    let r = function_shading("-1 1 -1 1", "50 0 0 50 50 50", "{ abs exch abs add dup dup }");
    let g = fill(&r).unwrap_or_else(|| panic!("a gradient fill, {:?}", r.warnings));
    assert_eq!(g.gradient.kind, GradientKind::Diamond);
    let geom = g.geom.unwrap();
    assert!(geom.start.distance(Point::new(50.0, 50.0)) < 0.01, "{geom:?}");
    for (x, y) in [(50.0, 50.0), (75.0, 50.0), (50.0, 20.0), (70.0, 70.0), (35.0, 60.0), (95.0, 95.0), (10.0, 80.0)] {
        let gray = g.gradient.sample(geom.param_at(GradientKind::Diamond, Point::new(x, y)) as f32).0.to_rgb()[0];
        let want = (((x - 50.0) as f32).abs() / 50.0 + ((y - 50.0) as f32).abs() / 50.0).min(1.0);
        assert!((gray - want).abs() < 0.03, "({x}, {y}): {gray} vs {want}");
    }
    // A radial ramp (the distance from the origin) is not one.
    let r = function_shading("-1 1 -1 1", "50 0 0 50 50 50", "{ dup mul exch dup mul add sqrt dup dup }");
    assert!(fill(&r).is_none_or(|g| g.gradient.kind != GradientKind::Diamond));
    // A domain wider than it is tall: the ramp keeps changing out to its far corners, past the
    // largest square the domain holds whole.
    let r = function_shading("-2 2 -1 1", "50 0 0 50 50 50", "{ abs exch abs add 3 div dup dup }");
    let g = fill(&r).unwrap_or_else(|| panic!("a gradient fill, {:?}", r.warnings));
    assert_eq!(g.gradient.kind, GradientKind::Diamond);
    let geom = g.geom.unwrap();
    for (x, y) in [(50.0, 50.0), (125.0, 90.0), (-20.0, 10.0), (140.0, 50.0), (60.0, 95.0), (0.0, 30.0)] {
        let gray = g.gradient.sample(geom.param_at(GradientKind::Diamond, Point::new(x, y)) as f32).0.to_rgb()[0];
        let want = (((x - 50.0) as f32).abs() / 50.0 + ((y - 50.0) as f32).abs() / 50.0) / 3.0;
        assert!((gray - want).abs() < 0.03, "({x}, {y}): {gray} vs {want}");
    }
}

/// A function-based shading paints only over its domain: a square filled with one whose domain
/// covers its left half is clipped to that half; one whose domain covers it all isn't clipped.
#[test]
fn a_function_based_shading_paints_only_over_its_domain() {
    let _held = shadings();
    let clips = |matrix: &str| -> Vec<Node> {
        let r = function_shading("0 1 0 1", matrix, "{ pop 0 0 }");
        all(&r.document).into_iter().filter(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })).collect()
    };
    let half = clips("50 0 0 100 0 0");
    let [c] = half.as_slice() else { panic!("one clip group: {half:?}") };
    let b = c.geometric_bounds().unwrap();
    assert!(b.x0.abs() < 0.01 && (b.x1 - 50.0).abs() < 0.01 && b.y0.abs() < 0.01 && (b.y1 - 100.0).abs() < 0.01, "{b:?}");
    assert!(clips("100 0 0 100 0 0").is_empty());
}

/// Held by tests that import function-based shadings, so the evaluations one of them counts are
/// its own.
pub(crate) static SHADINGS: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn shadings() -> std::sync::MutexGuard<'static, ()> {
    SHADINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The function evaluations function-based shadings take while `f` imports (hold [`shadings`]).
fn evaluations(f: impl FnOnce() -> ImportReport) -> (ImportReport, usize) {
    use std::sync::atomic::Ordering::Relaxed;
    crate::import_shading::EVALUATIONS.store(0, Relaxed);
    let r = f();
    (r, crate::import_shading::EVALUATIONS.load(Relaxed))
}

/// Stripes across the square: red, then white, `n` times (x 0..n over 100 pt).
const STRIPES: &str = "{ pop dup truncate sub 0.5 le { 1 0 0 } { 1 1 1 } ifelse }";

/// A shading used by many paths is read once (#3621 review): a file can't make the import
/// evaluate its function once per path.
#[test]
fn a_function_based_shading_filling_many_paths_is_read_once() {
    let _held = shadings();
    let f = first_extra(1);
    let resources = format!(
        "/Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 1 /ColorSpace /DeviceRGB /Domain [0 4 0 1] /Matrix [25 0 0 100 0 0] /Function {f} 0 R >> >> >>"
    );
    let function = stream("/FunctionType 4 /Domain [0 4 0 1] /Range [0 1 0 1 0 1]", STRIPES);
    let content: String = (0..2000).map(|i| format!("{} {} 2 2 re f ", i % 50 * 2, i / 50 * 2)).collect();
    let once = evaluations(|| function_shading("0 4 0 1", "25 0 0 100 0 0", STRIPES)).1;
    let (r, many) = evaluations(|| open_with(&one_page(&format!("/Pattern cs /P0 scn {content}"), &resources, &[&function]), |_| {}));
    assert!(once > 0 && many <= once, "one path {once}, 2000 paths {many}");
    assert!(all(&r.document).iter().any(|n| matches!(n.appearance.fill().map(|f| &f.paint), Some(Paint::Gradient(_)))));
}

/// Shadings that each take many evaluations share one budget per import: past it they come in as
/// their average colour, then grey, with a warning, and the import stays bounded.
#[test]
fn function_based_shadings_share_one_budget_per_import() {
    let _held = shadings();
    // 40 shadings, each other stripes (fine ones: each takes thousands of evaluations).
    let n = 40;
    let patterns: String = (0..n)
        .map(|i| {
            format!(
                "/P{i} << /PatternType 2 /Shading << /ShadingType 1 /ColorSpace /DeviceRGB /Domain [0 {w} 0 1] /Matrix [{s} 0 0 100 0 0] /Function {} 0 R >> >> ",
                first_extra(1) + i,
                w = 100 + i,
                s = 100.0 / (100 + i) as f64
            )
        })
        .collect();
    let functions: Vec<String> =
        (0..n).map(|i| stream(&format!("/FunctionType 4 /Domain [0 {} 0 1] /Range [0 1 0 1 0 1]", 100 + i), STRIPES)).collect();
    let content: String = (0..n).map(|i| format!("/Pattern cs /P{i} scn 0 {i} 100 1 re f ")).collect();
    let extra: Vec<&str> = functions.iter().map(String::as_str).collect();
    let (r, used) = evaluations(|| open_with(&one_page(&content, &format!("/Pattern << {patterns}>>"), &extra), |_| {}));
    assert!(used <= crate::import_shading::MAX_FUNCTION_EVALUATIONS, "{used}");
    let gradients = all(&r.document).iter().filter(|n| matches!(n.appearance.fill().map(|f| &f.paint), Some(Paint::Gradient(_)))).count();
    assert!(gradients > 0 && gradients < n, "{gradients} of {n} read as gradients");
    assert!(r.warnings.iter().any(|w| w.contains("too many to read")), "{:?}", r.warnings);
}

/// An import that stops on a later page still counts the evaluations the shadings of the pages
/// before it took, once each.
#[test]
fn an_import_that_stops_on_a_later_page_counts_its_function_evaluations() {
    use std::sync::atomic::Ordering::Relaxed;
    let _held = shadings();
    let resources = format!(
        "/Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 1 /ColorSpace /DeviceRGB /Domain [0 4 0 1] /Matrix [25 0 0 100 0 0] /Function {} 0 R >> >> >>",
        first_extra(2)
    );
    let function = stream("/FunctionType 4 /Domain [0 4 0 1] /Range [0 1 0 1 0 1]", STRIPES);
    let shaded = PdfPage { resources, ..PdfPage::new(100.0, 100.0, "/Pattern cs /P0 scn 0 0 100 100 re f") };
    // The second page's content ends inside a string, so the import stops there.
    let cut = PdfPage::new(100.0, 100.0, "0 0 5 5 re f (unterminated");
    let bytes = pdf_with(&[shaded, cut], &[&function], None);
    crate::import_shading::EVALUATIONS.store(0, Relaxed);
    let before = function_evaluations_of(&bytes);
    assert!(import(&bytes).is_err());
    let used = crate::import_shading::EVALUATIONS.load(Relaxed);
    assert!(used > 0, "the first page's shading is read");
    assert_eq!(function_evaluations_of(&bytes) - before, used);
}

/// A page drawing one small form over and over makes objects only up to the import's limit, then
/// leaves the rest out with a warning, instead of taking memory for every drawing (#3569).
#[test]
fn a_form_drawn_over_and_over_stops_at_the_import_s_objects() {
    let squares: String = (0..25).map(|i| format!("{} {} 2 2 re f ", i % 5 * 4, i / 5 * 4)).collect();
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 20 20]", &squares);
    let bytes = one_page(&"/F Do ".repeat(200), &format!("/XObject << /F {} 0 R >>", first_extra(1)), &[&form]);
    // With the import's objects lowered to `limit` (on this thread: the limit is this thread's).
    let open_within = |limit: usize| {
        let old = crate::import::TEST_MAX_OBJECTS.replace(limit);
        let r = crate::import::read(&bytes, &ImportOptions::default());
        crate::import::TEST_MAX_OBJECTS.set(old);
        r.unwrap()
    };
    let paths = |r: &ImportReport| all(&r.document).iter().filter(|n| matches!(n.kind, NodeKind::Path { .. })).count();
    let left_out = |r: &ImportReport| r.warnings.iter().any(|w| w.contains("the rest were left out"));
    let whole = open_within(10_000);
    assert_eq!(paths(&whole), 5000);
    assert!(!left_out(&whole), "{:?}", whole.warnings);
    let cut = open_within(1000);
    assert_eq!(paths(&cut), 1000);
    assert!(left_out(&cut), "{:?}", cut.warnings);
}

/// An open path of 321 points in a box of 20 × 20 pt, which counts as 20 objects besides its own.
fn long_path() -> String {
    let lines: String = (1..=320).map(|i| format!("{} {} l ", i % 20, i / 20)).collect();
    format!("0 0 m {lines}")
}

/// How many paths other than clipping paths the import of `bytes` makes within `limit` objects, how many
/// of them have a stroke, and whether it says that it left the rest out.
fn paths_within(limit: usize, bytes: &[u8]) -> (usize, usize, bool) {
    let r = read_within(limit, bytes);
    let mut paths = all(&r.document);
    paths.retain(|n| matches!(n.kind, NodeKind::Path { clipping: false, .. }));
    let stroked = paths.iter().filter(|n| n.appearance.stroke().is_some()).count();
    (paths.len(), stroked, r.warnings.iter().any(|w| w == crate::import::TOO_MANY_OBJECTS))
}

/// A long path drawn over and over counts for its points at each drawing, also as a clip round other
/// art and as a path that the file only clips to. The drawings past the limit are left out.
#[test]
fn a_long_path_drawn_over_and_over_is_charged_for_its_points() {
    let long = long_path();
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 20 20]", &format!("{long}f"));
    let filled = one_page(&"/F Do ".repeat(100), &format!("/XObject << /F {} 0 R >>", first_extra(1)), &[&form]);
    let clipping = one_page(&format!("q {long}W n 1 0 0 rg 0 0 20 20 re f Q ").repeat(100), "", &[]);
    let unpainted = one_page(&format!("q {long}W n q {long}W n Q Q ").repeat(100), "", &[]);
    for (case, bytes) in [("filled", filled), ("clipping", clipping), ("unpainted", unpainted)] {
        assert_eq!(paths_within(10_000, &bytes), (100, 0, false), "{case}");
        // Each drawing takes 21 objects.
        assert_eq!(paths_within(500, &bytes), (23, 0, true), "{case}");
    }
}

/// The points of a path count once when its fill and its stroke become one object, and those of a clip
/// with nothing in it don't count.
#[test]
fn the_points_of_a_path_the_art_does_not_keep_are_not_charged() {
    let long = long_path();
    let both = one_page(&format!("{long}B ").repeat(10), "", &[]);
    assert_eq!(paths_within(210, &both), (10, 10, false));
    // With room for one of the clips at a time, and for none of them.
    let empty_clips = one_page(&format!("{}0 0 5 5 re f", format!("q {long}W n Q ").repeat(100)), "", &[]);
    for limit in [50, 1] {
        assert_eq!(paths_within(limit, &empty_clips), (1, 0, false), "{limit}");
    }
    let followed_by_short = one_page(&format!("{long}f 0 0 5 5 re f"), "", &[]);
    assert_eq!(paths_within(20, &followed_by_short), (1, 0, true));
}

/// A dashed mesh stroke counts the points of its clip even when its centerline is short.
#[test]
fn a_dashed_mesh_stroke_is_charged_for_its_outline() {
    let s = first_extra(1);
    let sh = stream(COONS_MESH, &hex(&coons_patch()));
    let resources = format!("/Pattern << /P0 << /PatternType 2 /Shading {s} 0 R >> >>");
    let bytes = one_page("/Pattern CS /P0 SCN 2 w [0.5 0.5] 0 d 10 50 m 90 50 l S", &resources, &[&sh]);
    let report = open_with(&bytes, |_| {});
    assert!(!report.warnings.iter().any(|w| w == crate::import::TOO_MANY_OBJECTS));
    assert!(all(&report.document).iter().any(|n| match &n.kind {
        NodeKind::Group { children, clip: true } => match children.as_slice() {
            [clip, mesh] if matches!(mesh.kind, NodeKind::Mesh(_)) => {
                clip.path_data().is_some_and(|path| path.to_bezpath().elements().len() >= 200)
            }
            _ => false,
        },
        _ => false,
    }));

    let report = read_within(5, &bytes);
    assert!(report.warnings.iter().any(|w| w == crate::import::TOO_MANY_OBJECTS));
    assert!(!all(&report.document).iter().any(|n| matches!(n.kind, NodeKind::Mesh(_))));
}

/// Without room for a long clip the art in it is left out, and art after it that fits still comes in.
#[test]
fn art_in_a_clip_without_room_is_left_out() {
    let bytes = one_page(&format!("q {}W n 0 0 20 20 re f Q 0 0 5 5 re f", long_path()), "", &[]);
    assert_eq!(paths_within(1, &bytes), (1, 0, true));
    assert_eq!(paths_within(5, &bytes), (1, 0, true));
    assert_eq!(paths_within(22, &bytes), (2, 0, false));
}

/// All that the art left out with its clip took is free again: the points of its paths, and the objects in
/// a clip group of its own.
#[test]
fn art_left_out_with_its_clip_gives_back_all_it_took() {
    let long = long_path();
    let after = "0 0 5 5 re f ".repeat(5);
    // A path of 33 points counts as two objects besides its own.
    let points: String = (1..=32).map(|i| format!("{i} {} l ", i % 2 * 5)).collect();
    for inside in [format!("0 0 m {points}f"), "0 0 m 20 0 l 0 20 l h W n 0 0 9 9 re f 1 1 9 9 re f".to_string()] {
        let bytes = one_page(&format!("q {long}W n {inside} Q {after}"), "", &[]);
        assert_eq!(paths_within(5, &bytes), (5, 0, true), "{inside}");
    }
}

/// The swatch of a pattern first drawn in art left out with its clip stays in the document, and counts.
#[test]
fn a_swatch_read_in_art_left_out_with_its_clip_stays_counted() {
    let content = format!("q {}W n /Pattern cs /P0 scn 0 0 20 20 re f Q {}", long_path(), "0 0 5 5 re f ".repeat(5));
    let bytes = pattern_page(&content, 20, &["1 0 0 rg 0 0 5 5 re f"]);
    assert_eq!(paths_within(5, &bytes), (4, 0, true));
}

/// A letter of a Type 3 font drawn again after such a clip, in the span that began in it, is read before the
/// clip ends. Its art is kept, and counts.
#[test]
fn a_letter_read_before_a_clip_without_room_ends_stays_counted() {
    let t3 = first_extra(1);
    let [font, glyph, to_unicode] = super::textstroke::type3_font(t3, 'B', 600.0, "0 0 100 100 re f 200 0 100 100 re f 400 0 100 100 re f");
    let letter = |color: &str| format!("BT /T3 20 Tf 1 0 0 1 20 50 Tm {color} rg (B) Tj ET");
    let content =
        format!("q {}W n /Span << /ActualText (XY) >> BDC {} Q {} EMC {}", long_path(), letter("1 0 0"), letter("0 0 1"), "0 0 5 5 re f ".repeat(10));
    let bytes = one_page(&content, &format!("/Font << /T3 {t3} 0 R >>"), &[&font, &glyph, &to_unicode]);
    // The letter's art takes four objects, a group of three paths, and leaves four.
    assert_eq!(paths_within(8, &bytes), (7, 0, true));
}

/// How many of 20 short paths, drawn after `drawn`, come in within 15 objects. `drawn` has a Type 3 font
/// `/T3`, whose `B` is three squares, and a pattern `/P0`, whose cell is one path.
fn short_paths_after(drawn: &str) -> usize {
    let t3 = first_extra(1);
    let [font, glyph, to_unicode] = super::textstroke::type3_font(t3, 'B', 600.0, "0 0 100 100 re f 200 0 100 100 re f 400 0 100 100 re f");
    let cells = tilings(t3 + 3, 20, &["1 0 0 rg 0 0 5 5 re f"]);
    let resources = format!("/Font << /T3 {t3} 0 R >> {}", pattern_resources(t3 + 3, 1));
    let content = format!("{drawn} 0 g {}", "0 0 5 5 re f ".repeat(20));
    let (paths, _, full) = paths_within(15, &one_page(&content, &resources, &[&font, &glyph, &to_unicode, &cells[0]]));
    assert!(full);
    paths
}

/// A letter drawn again in a span that ends in such a clip is left out with the clip, and all that its art
/// took is free again. The cells of the pattern it is painted with stay counted: one is read for the type
/// and one for each square.
#[test]
fn a_letter_placed_in_a_clip_without_room_gives_back_its_art() {
    let letter = |color: &str| format!("BT /T3 20 Tf 1 0 0 1 20 50 Tm {color} (B) Tj ET");
    for (color, fit) in [("0 0 1 rg", 15), ("/Pattern cs /P0 scn", 11)] {
        let drawn = format!("q {}W n /Span << /ActualText (XY) >> BDC {} {} EMC Q", long_path(), letter("1 0 0 rg"), letter(color));
        assert_eq!(short_paths_after(&drawn), fit, "{color}");
    }
}

/// The art of a letter that only repeats the one before it in its text object isn't placed, and is free
/// again. The cells of its pattern stay counted: one is read for the type of each letter and one for each
/// square.
#[test]
fn a_letter_that_repeats_another_gives_back_its_art_but_not_its_cells() {
    let letter = "1 0 0 1 20 50 Tm (B) Tj";
    // The type takes one object.
    for (color, fit) in [("1 0 0 rg", 14), ("/Pattern cs /P0 scn", 9)] {
        let drawn = format!("/Span << /ActualText (XY) >> BDC BT /T3 20 Tf {color} {letter} {letter} ET EMC");
        assert_eq!(short_paths_after(&drawn), fit, "{color}");
    }
}

/// The points of a path that paints nothing don't count: a stroke in a gap of its dashes whose pen is
/// stretched, and a fill or a stroke with a mesh without triangles.
#[test]
fn the_points_of_a_path_that_paints_nothing_are_free_again() {
    let long = long_path();
    let short = "0 0 5 5 re f ";
    let in_gap = one_page(&format!("2 0 0 1 0 0 cm [1 10000] 100 d {long}S {short}{short}"), "", &[]);
    assert_eq!(paths_within(21, &in_gap), (2, 0, false));
    let resources = format!("/Pattern << /P0 << /PatternType 2 /Shading {} 0 R >> >>", first_extra(1));
    let mesh = stream(TRIANGLE_MESH, ">");
    for paint in ["/Pattern cs /P0 scn", "/Pattern CS /P0 SCN"] {
        let operator = if paint.ends_with("scn") { "f" } else { "S" };
        let bytes = one_page(&format!("{paint} {long}{operator} 0 g {short}{short}"), &resources, &[&mesh]);
        assert_eq!(paths_within(21, &bytes), (2, 0, false), "{paint}");
    }
}

/// A long path left out because the cell of its pattern took the last object gives back its points.
#[test]
fn a_path_whose_cell_takes_its_room_gives_back_its_points() {
    let content = format!("/Pattern cs /P0 scn {}f 0 g {}", long_path(), "0 0 5 5 re f ".repeat(25));
    let bytes = pattern_page(&content, 20, &["1 0 0 rg 0 0 5 5 re f"]);
    // The path counts as 20 objects besides its own, for which the cell leaves no room.
    assert_eq!(paths_within(21, &bytes), (20, 0, true));
}

/// A stroke that joins the fill of its path leaves the room for the cell of its pattern. One that stays apart
/// from the fill counts for its points.
#[test]
fn a_stroke_along_a_long_fill_counts_only_where_it_stays_apart() {
    let long = long_path();
    let cell = "1 0 0 rg 0 0 5 5 re f";
    let tiled = |state: &str, cell: &str| pattern_page(&format!("{long}f {state} /Pattern CS /P0 SCN {long}S"), 20, &[cell]);
    let joined = tiled("", cell);
    assert_eq!(paths_within(22, &joined), (1, 1, false));
    let drawn: Vec<usize> = read_within(22, &joined).document.patterns.iter().map(|p| p.art.len()).collect();
    assert_eq!(drawn, [1]);
    // The fill takes 21 objects, as the stroke does, and the cell one.
    let apart = tiled("/HalfStroke gs", cell);
    assert_eq!(paths_within(43, &apart), (2, 1, false));
    assert_eq!(paths_within(42, &apart), (1, 0, true));
    // A see-through stroke has its room before the long path of its cell. One in a cell that blends is known
    // to stay apart once the cell is read.
    assert_eq!(paths_within(43, &tiled("/HalfStroke gs", &format!("{cell} {long}f"))), (2, 1, true));
    let blended = tiled("", &format!("/Multiply gs {cell}"));
    assert_eq!(paths_within(43, &blended), (2, 1, false));
    assert_eq!(paths_within(42, &blended), (1, 0, true));
    // The pen of this one is stretched, so the stroke is an outline over the fill.
    let outlined = one_page(&format!("1 0 0 2 0 0 cm {long}f {long}S"), "", &[]);
    assert_eq!(paths_within(42, &outlined).0, 2);
    assert_eq!(paths_within(41, &outlined), (1, 0, true));
}

/// A stroke after a fill that is left out does not go to an earlier fill of the same outline.
#[test]
fn a_stroke_after_a_fill_left_out_is_not_joined_to_an_earlier_fill() {
    // Closed, the path has 16 elements and counts as an object more. A stroke of the open one is still of
    // the same outline.
    let lines: String = (1..15).map(|i| format!("{} {} l ", i * 5, i % 2 * 20 + 10)).collect();
    let open = format!("0 0 m {lines}");
    let bytes = one_page(&format!("1 0 0 rg 0 0 1 RG {open}f {open}h f {open}S"), "", &[]);
    assert_eq!(paths_within(1, &bytes), (1, 0, true));
    assert_eq!(paths_within(3, &bytes), (2, 1, false));
}

/// A colour that changes in step with the sampling grid along y only (one colour at every grid
/// point) is still read along y, not as a flat gradient along x.
#[test]
fn a_function_based_shading_in_step_with_the_grid_is_read_along_its_axis() {
    let _held = shadings();
    // Red in bands a quarter of a period wide around every grid row (17·y − 0.37 a whole number).
    let r = function_shading("0 1 0 1", "100 0 0 100 0 0", "{ exch pop 17 mul 0.37 sub 0.125 add dup floor sub 0.25 lt { 1 0 0 } { 1 1 1 } ifelse }");
    let g = all(&r.document)
        .into_iter()
        .find_map(|n| match n.appearance.fill().map(|f| &f.paint) {
            Some(Paint::Gradient(g)) => Some(g.clone()),
            _ => None,
        })
        .expect("a gradient fill");
    let geom = g.geom.as_ref().unwrap();
    assert!((geom.start.x - geom.end.x).abs() < 0.01 && (geom.start.y - geom.end.y).abs() > 99.0, "along y: {geom:?}");
    assert!(g.gradient.stops.iter().any(|s| s.color.to_rgb() == [1.0, 1.0, 1.0]), "{:?}", g.gradient.stops);
}

/// A function-based shading whose colour changes along both axes has no gradient: it comes in as
/// the colour it averages to, never as a grey that isn't in it.
#[test]
fn a_function_based_shading_along_both_axes_becomes_its_average_colour() {
    let _held = shadings();
    // r = g = x·y, b = 0 over the unit square: averages to (0.25, 0.25, 0).
    let r = function_shading("0 1 0 1", "100 0 0 100 0 0", "{ mul dup 0 }");
    let c = all(&r.document).iter().find_map(fill_color).expect("a flat fill").to_rgb();
    assert!((c[0] - 0.25).abs() < 0.03 && (c[1] - 0.25).abs() < 0.03 && c[2].abs() < 1e-6, "{c:?}");
    assert!(r.warnings.iter().any(|w| w.contains("average")), "{:?}", r.warnings);
}

/// A diamond (10–90 × 10–90) clipping `paint`, which fills its bounds: how a shape filled with a
/// gradient is written (`W n`, then `sh`).
fn clipped_diamond(paint: &str) -> Document {
    let shading = "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [10 0 90 0] /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >>";
    let resources = format!("/Shading << /Sh0 {shading} >> /Pattern << /P0 << /PatternType 2 /Shading {shading} >> >>");
    open(&one_page(&format!("q 10 50 m 50 90 l 90 50 l 50 10 l h W n {paint} Q"), &resources, &[]))
}

#[test]
fn a_shape_filled_with_a_shading_becomes_one_path_with_the_gradient() {
    let d = clipped_diamond("/Sh0 sh");
    assert!(!all(&d).iter().any(|n| matches!(n.kind, NodeKind::Group { .. })), "no group");
    let objs = objects(&d);
    let [n] = objs.as_slice() else { panic!("one object: {objs:#?}") };
    let p = n.path_data().unwrap();
    assert!(p.is_closed() && p.anchor_count() == 4, "the diamond: {p:?}");
    assert!(near(n.geometric_bounds().unwrap(), Rect::new(10.0, 10.0, 90.0, 90.0)), "{:?}", n.geometric_bounds());
    let Some(Paint::Gradient(g)) = n.appearance.fill().map(|f| &f.paint) else { panic!("a gradient fill: {:?}", n.appearance.items) };
    assert_eq!(g.gradient.kind, GradientKind::Linear);
    assert_eq!(g.gradient.stops.first().map(|s| s.color.to_rgb()), Some([1.0, 0.0, 0.0]));
    assert_eq!(g.gradient.stops.last().map(|s| s.color.to_rgb()), Some([0.0, 0.0, 1.0]));
    let geom = g.geom.as_ref().unwrap();
    assert!((geom.start.x - 10.0).abs() < 0.01 && (geom.end.x - 90.0).abs() < 0.01, "placed as before: {geom:?}");
    assert!(n.appearance.stroke().is_none());
    // A gradient that doesn't cover the clip, and a flat colour, stay clipped.
    for paint in ["/Pattern cs /P0 scn 40 40 20 20 re f", "1 0 0 rg 0 0 100 100 re f"] {
        let d = clipped_diamond(paint);
        assert!(all(&d).iter().any(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })), "{paint}");
    }
}

/// An app writes a diagonal gradient in a unit square and stretches it to the box: each point has
/// the color the file gives it, also when the space is slanted, for `sh`, a fill and a stroke.
#[test]
fn a_linear_gradient_in_an_uneven_space_keeps_its_lines_of_one_color() {
    use craft_geom::{Affine, Point};
    let shading = "/ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 1 1] /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >>";
    for m in [[80.0, 0.0, 0.0, 20.0, 10.0, 40.0], [60.0, 10.0, 30.0, 40.0, 5.0, 20.0]] {
        let matrix = m.map(|v: f64| v.to_string()).join(" ");
        let resources =
            format!("/Shading << /Sh0 << {shading} >> >> /Pattern << /P0 << /PatternType 2 /Matrix [{matrix}] /Shading << {shading} >> >> >>");
        for paint in [
            format!("q {matrix} cm 0 0 1 1 re W n /Sh0 sh Q"),
            "/Pattern cs /P0 scn 10 40 80 20 re f".to_string(),
            "/Pattern CS /P0 SCN 4 w 10 40 80 20 re S".to_string(),
        ] {
            let d = open(&one_page(&paint, &resources, &[]));
            let paints: Vec<Paint> = all(&d).iter().flat_map(|n| n.appearance.items.iter().map(|i| i.paint().clone()).collect::<Vec<_>>()).collect();
            let [Paint::Gradient(g)] = paints.as_slice() else { panic!("{paint}: one gradient: {paints:?}") };
            let geom = g.geom.unwrap();
            for (x, y) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0), (0.2, 0.7)] {
                let Point { x: px, y: py } = Affine::new(m) * Point::new(x, y);
                let at = geom.param_at(GradientKind::Linear, Point::new(px, 100.0 - py));
                assert!((at - (x + y) / 2.0).abs() < 1e-6, "{paint}: {at} at {x}, {y} of the square");
            }
        }
    }
}

#[test]
fn appearance_items_are_untouched_for_plain_art() {
    // Plain art keeps importing as before: no masks, groups or clips appear.
    let d = open(&one_page("q 1 0 0 rg 10 10 30 30 re f Q 0 0 1 RG 2 w 50 50 30 30 re S", "", &[]));
    let nodes = all(&d);
    assert_eq!(nodes.iter().filter(|n| n.path_data().is_some()).count(), 2);
    assert!(nodes.iter().all(|n| n.extras().mask.is_none() && !matches!(n.kind, NodeKind::Group { .. })));
    assert!(matches!(nodes.iter().find(|n| n.appearance.stroke().is_some()).unwrap().appearance.items[0], AppearanceItem::Stroke(_)));
}

/// Type set on a path (each glyph placed and turned along a curve, as apps write it) comes back
/// as type on a path through the glyphs, not as a straight line; straight type stays point type.
#[test]
fn glyphs_turned_along_a_curve_become_type_on_a_path() {
    // "ARCHING" along an arc of radius 100 around (150, 0), each glyph where the one before
    // it ends (Helvetica's advances), clockwise from 135° (PDF y up: the arc bulges upwards).
    let mut content = String::from("BT /F1 18 Tf ");
    let mut a = 135f64.to_radians();
    for (c, adv) in "ARCHING".chars().zip([667.0, 722.0, 722.0, 722.0, 278.0, 722.0, 778.0]) {
        let (x, y) = (150.0 + 100.0 * a.cos(), 100.0 * a.sin());
        // The baseline's direction is the tangent, clockwise along the arc.
        let (dx, dy) = (a.sin(), -a.cos());
        content.push_str(&format!("{dx:.5} {dy:.5} {:.5} {dx:.5} {x:.3} {y:.3} Tm ({c}) Tj ", -dy));
        a -= adv / 1000.0 * 18.0 / 100.0;
    }
    content.push_str("ET");
    let t = texts(&open(&one_page(&content, HELVETICA, &[])));
    assert_eq!(t.len(), 1, "one text object: {t:?}");
    let text: String = t[0].runs.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(text, "ARCHING");
    let vectorcraft_doc::TextKind::OnPath { path, .. } = &t[0].kind else { panic!("type on a path: {:?}", t[0].kind) };
    let b = path.bounds().unwrap();
    assert!(b.height() > 15.0, "the path curves: {b:?}");
    // Every glyph fits on the path, the last one too.
    assert_eq!(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t[0]).glyphs.len(), 7);
    // Straight type with a slight rotation stays one point type object.
    let straight = texts(&open(&one_page("BT /F1 18 Tf 0.98481 0.17365 -0.17365 0.98481 20 40 Tm (Straight) Tj ET", HELVETICA, &[])));
    assert_eq!(straight.len(), 1);
    assert!(matches!(straight[0].kind, vectorcraft_doc::TextKind::Point), "{:?}", straight[0].kind);
}

/// Type painted with a gradient or a pattern shows it where a rectangle painted with the same one
/// does, wherever the type is and however it is turned: filled and stroked, also in a second paint
/// on the same line, on a path and in a font the file carries.
#[test]
fn gradients_and_patterns_on_type_stay_where_the_file_puts_them() {
    use craft_geom::{Affine, Point};
    use vectorcraft_doc::{CharStyle, TextKind};
    let f = first_extra(1);
    let shading = |kind: u8, coords: &str| {
        format!(
            "<< /PatternType 2 /Shading << /ShadingType {kind} /ColorSpace /DeviceRGB /Coords [{coords}] /Extend [true true] \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >>"
        )
    };
    let tile = stream(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Matrix [1 0 0 1 3 4] /Resources << >>",
        "1 0 0 rg 0 0 5 5 re f",
    );
    let hex: String = crate::tests::live_text::uninstalled_serif().iter().map(|b| format!("{b:02X}")).collect::<String>() + ">";
    let program = stream(&format!("/Length1 {} /Filter /ASCIIHexDecode", hex.len() / 2), &hex);
    let widths = "600 ".repeat(95);
    let resources = format!(
        "/Pattern << /Linear {} /Radial {} /Tiles {f} 0 R >> /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> \
         /F2 << /Type /Font /Subtype /TrueType /BaseFont /SourceSerif9-Regular /FirstChar 32 /LastChar 126 /Widths [{widths}] \
         /Encoding /WinAnsiEncoding /FontDescriptor << /Type /FontDescriptor /FontName /SourceSerif9-Regular /Flags 32 \
         /FontBBox [-500 -300 1500 1000] /ItalicAngle 0 /Ascent 1024 /Descent -400 /CapHeight 660 /StemV 80 /FontFile2 {} 0 R >> >> >>",
        shading(2, "0 20 30 90"),
        shading(3, "40 50 5 50 60 45"),
        f + 1,
    );
    // Whether two paints color the page alike, the second in a space placed on it by `xf`.
    let alike = |page: &Paint, own: &Paint, xf: Affine| match (page, own) {
        (Paint::Gradient(a), Paint::Gradient(b)) => {
            let (at, kind) = (xf.inverse(), a.gradient.kind);
            let level = |g: &GradientPaint, p: Point| g.geom.unwrap().param_at(kind, p);
            [(0.0, 0.0), (90.0, 10.0), (30.0, 80.0), (55.0, 45.0)]
                .into_iter()
                .all(|(x, y)| (level(a, Point::new(x, y)) - level(b, at * Point::new(x, y))).abs() < 1e-6)
        }
        (Paint::Pattern { xf: page, .. }, Paint::Pattern { xf: own, .. }) => {
            page.as_coeffs().iter().zip((xf * *own).as_coeffs()).all(|(a, b)| (a - b).abs() < 1e-6)
        }
        _ => panic!("{page:?} and {own:?}"),
    };
    let place = |m: &str| format!("{m} Tm (Hi) Tj");
    for (font, place) in [
        ("/F1", place("1 0 0 1 5 60")),
        ("/F1", place("0.8 0.6 -0.6 0.8 30 20")),
        ("/F1", place("1 0 0.3 1 10 40")),
        ("/F2", place("1 0 0 1 5 60")),
        ("/F1", "0.866 0.5 -0.5 0.866 10 40 Tm (H) Tj 0.966 0.259 -0.259 0.966 22 47 Tm (H) Tj 1 0 0 1 35 50 Tm (H) Tj".to_string()),
    ] {
        for paint in ["/Linear", "/Radial", "/Tiles"] {
            // The rectangle, then type in the paint, and more of it on the line in a plain color.
            let content = format!("/Pattern cs {paint} scn /Pattern CS {paint} SCN 0 0 100 100 re f BT {font} 18 Tf 2 Tr {place} 0 Tr 0 g (!) Tj ET");
            let d = open(&one_page(&content, &resources, &[&tile, &program]));
            let page = all(&d).iter().find_map(|n| n.appearance.fill().map(|f| f.paint.clone())).expect("the rectangle");
            let t = texts(&d);
            assert_eq!(t.iter().any(|t| t.file_fonts.is_some()), font == "/F2");
            // The cell of a tiling pattern is read again for each glyph, and the line stays open
            // over that: letters each at an angle of their own are type on a path in any paint.
            let on_path = place.matches("Tm").count() > 1;
            assert_eq!(t.iter().any(|t| matches!(t.kind, TextKind::OnPath { .. })), on_path, "{paint} in {place}");
            for (what, of) in [("fill", (|s| &s.fill) as fn(&CharStyle) -> &Paint), ("stroke", |s| &s.stroke)] {
                let painted: Vec<_> = t
                    .iter()
                    .flat_map(|t| t.runs.iter().map(|r| (of(&r.style), t.xf)))
                    .filter(|(p, _)| !matches!(p, Paint::None | Paint::Solid { .. }))
                    .collect();
                assert!(!painted.is_empty(), "no {what} with {paint} in {place}: {t:?}");
                for (own, xf) in painted {
                    assert!(alike(&page, own, xf), "{what} with {paint} in {place}: {page:?} and {own:?} at {xf:?}");
                }
            }
        }
    }
}

/// The leaves (objects that aren't groups or clipping paths) of a document.
fn objects(d: &Document) -> Vec<Node> {
    all(d).into_iter().filter(|n| !n.is_container() && !matches!(n.kind, NodeKind::Path { clipping: true, .. })).collect()
}

#[test]
fn an_object_written_as_a_fill_and_a_closed_stroke_stays_one_path_with_a_live_stroke() {
    // The fill of the outline left open, then the stroke of it closed, each in its own
    // transform. Two subpaths: one ending on its start, one not.
    let outline = "0 0 m -20 1 l -30 -12 l -30 30 l 0 0 l 5 5 m 10 5 l 10 10 l";
    let content = format!(
        "0.2 0.2 0.2 rg q 1 0 0 1 50 50 cm {outline} f Q 1 1 1 RG 1.5 w 1 J 1 j 4 M [3 2] 1 d q 1 0 0 1 50 50 cm {} S Q",
        outline.replace(" 5 5 m", " h 5 5 m") + " h"
    );
    let d = open(&one_page(&content, "", &[]));
    let objs = objects(&d);
    assert_eq!(objs.len(), 1, "one object, not a fill and a separate stroke: {objs:#?}");
    let n = &objs[0];
    assert_eq!(fill_color(n), Some(Color::rgb(0.2, 0.2, 0.2)));
    let st = n.appearance.stroke().expect("a live stroke");
    assert_eq!(st.paint.color(), Some(Color::WHITE));
    assert!((st.width - 1.5).abs() < 1e-6);
    assert_eq!((st.cap, st.join), (LineCap::Round, LineJoin::Round));
    assert!((st.miter_limit - 4.0).abs() < 1e-6);
    let dash = st.dash.as_ref().expect("dashed");
    assert_eq!((dash.pattern.as_slice(), dash.offset), (&[3.0, 2.0][..], 1.0));
    // The stroke's outline: both subpaths closed, as they were stroked.
    let p = n.path_data().unwrap();
    assert_eq!(p.subpaths.len(), 2);
    assert!(p.is_closed());
}

#[test]
fn a_fill_in_a_translucent_group_doesnt_take_the_stroke_drawn_after_it() {
    // A fill at 75 % under an opaque stroke of the same outline: the fill in a transparency group
    // drawn at 75 %, the stroke after the group.
    let x = first_extra(1);
    let outline = "10 10 m 60 10 l 60 60 l 10 60 l h";
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency >>", &format!("1 0 0 rg {outline} f"));
    let content = format!("q /G gs /X0 Do Q 0 0 1 RG 2 w {outline} S");
    let d = open(&one_page(&content, &format!("/ExtGState << /G << /ca 0.75 /CA 0.75 >> >> /XObject << /X0 {x} 0 R >>"), &[&form]));
    let objs = objects(&d);
    let stroke = objs.iter().find(|n| n.appearance.stroke().is_some()).expect("a stroke");
    let alpha = all(&d)
        .iter()
        .filter(|n| n.appearance.stroke().is_some() || n.children().is_some_and(|c| c.iter().any(|k| k.id == stroke.id)))
        .map(|n| n.opacity)
        .product::<f32>();
    assert_eq!(alpha, 1.0, "the stroke stays opaque: {objs:#?}");
    let fill = objs.iter().find(|n| n.appearance.fill().is_some()).expect("a fill");
    assert!((fill.opacity * fill.appearance.fill().unwrap().opacity - 0.75).abs() < 1e-3, "{fill:#?}");
}

#[test]
fn a_fill_in_a_soft_masked_group_doesnt_take_the_stroke_drawn_after_it() {
    // ISO 32000-1 §11.6.5.2: the soft mask in the graphics state applies to the group drawn under
    // it, not to the stroke after `Q`.
    let (m, x) = (first_extra(1), first_extra(1) + 1);
    let outline = "10 10 m 60 10 l 60 60 l 10 60 l h";
    let mask = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >>", "1 1 1 rg 0 0 35 100 re f");
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency >>", &format!("1 0 0 rg {outline} f"));
    let content = format!("q /GS gs /X0 Do Q 0 0 1 RG 2 w {outline} S");
    let resources = format!("/ExtGState << /GS << /SMask << /Type /Mask /S /Luminosity /G {m} 0 R >> >> >> /XObject << /X0 {x} 0 R >>");
    let d = open(&one_page(&content, &resources, &[&mask, &form]));
    let nodes = all(&d);
    let stroke = nodes.iter().find(|n| n.appearance.stroke().is_some()).expect("a stroke");
    assert!(stroke.appearance.fill().is_none() && stroke.extras().mask.is_none(), "the stroke is its own unmasked object: {stroke:#?}");
    let masked = nodes.iter().filter(|n| n.extras().mask.is_some()).collect::<Vec<_>>();
    assert!(!masked.is_empty() && masked.iter().all(|n| n.appearance.stroke().is_none()), "{masked:#?}");
}

#[test]
fn different_outlines_filled_and_stroked_stay_apart() {
    let d = open(&one_page("1 0 0 rg 10 10 m 40 10 l 40 40 l f 0 0 1 RG 10 10 m 40 10 l 40 40 l 10 40 l h S 0 g 50 50 m 60 60 l S", "", &[]));
    let objs = objects(&d);
    assert_eq!(objs.len(), 3);
    assert!(objs[0].appearance.stroke().is_none() && objs[1].appearance.fill().is_none());
}

#[test]
fn a_stroke_under_a_stretched_transform_has_the_weight_of_each_direction() {
    // Stretched twice as wide: the level leg is 2 pt thick and the upright one 4 pt.
    let d = open(&one_page("0 0 1 RG 2 w q 2 0 0 1 0 0 cm 10 10 m 40 10 l 40 40 l S Q", "", &[]));
    let objs = objects(&d);
    assert_eq!(objs.len(), 1);
    assert!(objs[0].appearance.stroke().is_none());
    assert_eq!(fill_color(&objs[0]), Some(Color::rgb(0.0, 0.0, 1.0)));
    assert!(near(objs[0].geometric_bounds().unwrap(), Rect::new(20.0, 60.0, 82.0, 91.0)), "{:?}", objs[0].geometric_bounds());
}

/// A nonuniform stroke can reach the page although its path is entirely outside it and a stroke of
/// its average width would lose that visible strip.
#[test]
fn a_stretched_stroke_whose_path_misses_the_page_keeps_its_visible_art() {
    // A straight line takes the weight across it, 16 pt, and reaches 2 pt into the page.
    let d = open(&one_page("0 G 8 w q 2 0 0 1 0 0 cm -3 20 m -3 80 l S Q", "", &[]));
    let objs = objects(&d);
    assert_eq!(objs.len(), 1);
    assert!(objs[0].appearance.stroke().is_some_and(|st| (st.width - 16.0).abs() < 1e-6), "{:?}", objs[0].appearance);

    // One that ends in round caps has no one weight.
    let d = open(&one_page("0 G 8 w 1 J q 2 0 0 1 0 0 cm -3 20 m -3 80 l S Q", "", &[]));
    let objs = objects(&d);
    let stroke = objs.iter().find(|n| n.appearance.fill().is_some() && n.appearance.stroke().is_none()).expect("visible stroke artwork");
    let path = stroke.path_data().expect("a painted path").to_bezpath();
    assert!(craft_geom::hit::fill_contains(&path, craft_geom::FillRule::NonZero, craft_geom::Point::new(1.0, 50.0)));
    assert!(!craft_geom::hit::fill_contains(&path, craft_geom::FillRule::NonZero, craft_geom::Point::new(3.0, 50.0)));

    // The usual representation remains an editable stroke when its original outline misses the page.
    let far = open(&one_page("0 G 8 w q 2 0 0 1 0 0 cm -10 20 m -10 80 l S Q", "", &[]));
    let far = objects(&far);
    assert_eq!(far.len(), 1);
    assert!(far[0].appearance.fill().is_none() && far[0].appearance.stroke().is_some());
}
/// A stroke touching any page edge remains editable, including the right and bottom edges.
#[test]
fn a_stretched_stroke_touching_each_page_edge_stays_editable() {
    for segment in ["0 20 m 0 50 l", "50 20 m 50 50 l", "10 0 m 30 0 l", "10 100 m 30 100 l"] {
        let d = open(&one_page(&format!("0 G 8 w q 2 0 0 1 0 0 cm {segment} S Q"), "", &[]));
        let objs = objects(&d);
        assert_eq!(objs.len(), 1, "{segment}");
        assert!(objs[0].appearance.stroke().is_some() && objs[0].appearance.fill().is_none(), "{segment}");
    }
}
/// The two legs miss the page even though their shared bounds overlap it.
#[test]
fn an_off_page_corner_keeps_its_stretched_stroke() {
    let d = open(&one_page("0 G 10 w q 4 0 0 1 0 0 cm -3.75 50 m -3.75 -10 l 12.5 -10 l S Q", "", &[]));
    let objs = objects(&d);
    assert_eq!(objs.len(), 1);
    let art = &objs[0];
    assert!(art.appearance.fill().is_some() && art.appearance.stroke().is_none());
    let path = art.path_data().expect("painted outline").to_bezpath();
    assert!(craft_geom::hit::fill_contains(&path, craft_geom::FillRule::NonZero, craft_geom::Point::new(2.0, 75.0)));
    assert!(!craft_geom::hit::fill_contains(&path, craft_geom::FillRule::NonZero, craft_geom::Point::new(8.0, 75.0)));
}
/// A bounded dashed outline retains both visible dashes and gaps in the strip.
#[test]
fn a_bounded_dashed_stroke_keeps_its_visible_gaps() {
    // The line turns off at its end, far from the strip: straight, it would stay a stroke.
    let d = open(&one_page("0 G 8 w [4 4] 0 d q 2 0 0 1 0 0 cm -3 20 m -3 80 l -30 80 l S Q", "", &[]));
    let objs = objects(&d);
    assert_eq!(objs.len(), 1);
    let art = &objs[0];
    assert!(art.appearance.fill().is_some() && art.appearance.stroke().is_none());
    let path = art.path_data().expect("painted outline").to_bezpath();
    assert!(craft_geom::hit::fill_contains(&path, craft_geom::FillRule::NonZero, craft_geom::Point::new(1.0, 78.0)));
    assert!(!craft_geom::hit::fill_contains(&path, craft_geom::FillRule::NonZero, craft_geom::Point::new(1.0, 74.0)));
}
/// The PDF interpreter normalizes a literal zero-length dash to a tiny positive one. Its round
/// cap still paints a dot, which must survive outline expansion alongside the longer dashes.
#[test]
fn mixed_dot_and_dash_outlines_keep_the_visible_dots_and_gaps() {
    let d = open(&one_page("0 G 8 w 1 J [0 8 4 8] 0 d q 2 0 0 1 0 0 cm -3 20 m -3 80 l S Q", "", &[]));
    let objs = objects(&d);
    assert_eq!(objs.len(), 1);
    let art = &objs[0];
    assert!(art.appearance.fill().is_some() && art.appearance.stroke().is_none());
    let path = art.path_data().expect("painted outline").to_bezpath();
    assert!(craft_geom::hit::fill_contains(&path, craft_geom::FillRule::NonZero, craft_geom::Point::new(1.0, 80.0)));
    assert!(!craft_geom::hit::fill_contains(&path, craft_geom::FillRule::NonZero, craft_geom::Point::new(1.0, 75.0)));
    assert!(craft_geom::hit::fill_contains(&path, craft_geom::FillRule::NonZero, craft_geom::Point::new(1.0, 70.0)));
}
/// Keep a dense dash editable when expanding it would exceed the existing dash budget.
#[test]
fn an_off_page_stroke_beyond_the_dash_budget_stays_editable() {
    let d = open(&one_page("0 G 8 w [2 2] 0 d q 2 0 0 1 0 0 cm -2 0 m -2 400000 l S Q", "", &[]));
    let objs = objects(&d);
    assert_eq!(objs.len(), 1);
    let art = &objs[0];
    assert!(art.appearance.fill().is_none());
    let stroke = art.appearance.stroke().expect("editable stroke");
    assert!(stroke.dash.as_ref().is_some_and(|dash| dash.is_dashed()));
}
/// A stretched text glyph uses the PDF text matrix to place its outline and the CTM to stretch
/// its character stroke. Keep the strip of the original stroke that reaches the page.
#[test]
fn a_nonuniform_symbol_character_stroke_reopens_with_its_visible_ink() {
    let mut d = Document::new(200.0, 100.0);
    let style = vectorcraft_doc::CharStyle { size: 12.0, stroke: Paint::solid(Color::BLACK), stroke_width: 4.0, ..Default::default() };
    let mut text = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "I", style);
    // Use the same measured text geometry as a document opened in the app. Place the ink's right
    // edge 17 pt off the page: the 20 pt horizontal stroke half-width reaches it, and an average
    // width of sqrt(10 * 6) * 4 / 2 does not.
    let (layout, ink) = vectorcraft_text::layout_and_ink(vectorcraft_text::FontDb::global(), &text);
    let ink = ink.expect("the I glyph has ink");
    text.cached_bounds = Some(layout.bounds);
    text.cached_ink = Some((layout.bounds, Some(ink)));
    let text = Node::new(NodeId(0), NodeKind::Text(Box::new(text)));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Type".into(), art: Arc::new(text) });
    let xf = craft_geom::Affine::new([10.0, 0.0, 0.0, 6.0, -10.0 * ink.x1 - 17.0, 50.0 - 6.0 * ink.center().y]);
    add(&mut d, Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Type".into(), xf }));
    let imported = roundtrip(&d);
    assert!(
        objects(&imported).iter().any(|n| {
            n.appearance.fill().is_some()
                && n.appearance.stroke().is_none()
                && n.geometric_bounds().is_some_and(|b| b.x0 < 0.0 && b.x1 > 0.0)
                && n.path_data().is_some_and(|path| {
                    craft_geom::hit::fill_contains(&path.to_bezpath(), craft_geom::FillRule::NonZero, craft_geom::Point::new(1.0, 50.0))
                })
        }),
        "the visible character stroke is retained as painted art"
    );
}
#[test]
fn art_past_the_page_clip_keeps_the_clip() {
    // A page-sized clip, then a backdrop far larger than the page and a square on it: the square
    // needs no clip, the backdrop keeps it, so the art's bounds stay on the page.
    let r = open_with(&one_page("0 0 100 100 re W n 0 g -500 -500 1100 1100 re f 1 0 0 rg 10 10 20 20 re f", "", &[]), |_| {});
    let d = &r.document;
    let art = d.art_bounds().expect("art");
    assert!(art.x0 >= -0.01 && art.y0 >= -0.01 && art.x1 <= 100.01 && art.y1 <= 100.01, "the art stays on the page: {art:?}");
    let clips: Vec<Node> = all(d).into_iter().filter(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })).collect();
    let [c] = clips.as_slice() else { panic!("one clip group, the backdrop's: {clips:?}") };
    assert_eq!(c.children().map(Vec::len), Some(2), "the clip path and the backdrop");
    assert!(r.warnings.iter().any(|w| w == crate::import::PAST_PAGE_NOTE), "{:?}", r.warnings);
    // Art inside the page gets no clip and no warning.
    let r = open_with(&one_page("0 0 100 100 re W n 1 0 0 rg 10 10 20 20 re f", "", &[]), |_| {});
    assert!(!all(&r.document).iter().any(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })));
    assert!(!r.warnings.iter().any(|w| w == crate::import::PAST_PAGE_NOTE), "{:?}", r.warnings);
}

/// Glyphs closed up by up to half an em (the proportional widths of CJK punctuation) still
/// continue their line.
#[test]
fn glyphs_closed_up_by_half_an_em_stay_one_line() {
    let t = texts(&open(&one_page("BT /F1 20 Tf 10 40 Td [(T) 400 (i) 450 (g) 0 (h) 0 (t)] TJ ET", HELVETICA, &[])));
    assert_eq!(t.len(), 1, "one line: {:?}", t.iter().map(|t| t.plain_text()).collect::<Vec<_>>());
    assert_eq!(t[0].plain_text(), "Tight");
}

/// #1542: a clip only counts as covering the page when it does; a diamond whose bounding box is
/// the page still clips, a page rectangle or a turned square around it doesn't make a group.
#[test]
fn clips_with_the_page_as_bounding_box_still_clip() {
    let clipped = |clip: &str| {
        let d = open(&one_page(&format!("q {clip} W n 1 0.5 0 rg 0 0 100 100 re f Q"), "", &[]));
        all(&d).iter().any(|n| matches!(n.kind, NodeKind::Group { clip: true, .. }))
    };
    assert!(clipped("50 0 m 100 50 l 50 100 l 0 50 l h"), "diamond");
    assert!(!clipped("0 0 100 100 re"), "the page");
    assert!(!clipped("50 -60 m 160 50 l 50 160 l -60 50 l h"), "a turned square around the page");
}

/// The clip of a glyph's art, to the open path the page around it clips to, is the glyph's own and
/// not the page's clip repeated.
#[test]
fn a_type3_glyph_keeps_a_clip_like_the_one_around_it() {
    let clip = "10 10 m 90 10 l 90 90 l W n";
    let n = first_extra(1);
    let font = format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 100 100] /FontMatrix [1 0 0 1 0 0] /CharProcs << /a {} 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [100] /Resources << >> >>",
        n + 1
    );
    let glyph = stream("", &format!("100 0 d0 {clip} 1 0 0 rg 0 0 100 100 re f"));
    let content = format!("q {clip} BT /T3 1 Tf (a) Tj ET Q");
    let d = open(&one_page(&content, &format!("/Font << /T3 {n} 0 R >>"), &[&font, &glyph]));
    let clips = all(&d).iter().filter(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })).count();
    assert_eq!(clips, 2);
}

/// Issue #2674: `0 w` is the thinnest line the device can draw (ISO 32000-1, 8.4.3.2), not no
/// line: it imports as a visible hairline and survives a PDF round trip.
#[test]
fn zero_width_lines_import_as_hairlines() {
    let d = open(&one_page("0 0 0 RG 0 w 10 50 m 90 50 l S 0.9 g 0 w 20 60 30 20 re b 1 w 10 20 m 90 20 l S", "", &[]));
    let widths = |d: &Document| -> Vec<f64> { all(d).iter().filter_map(|n| n.appearance.stroke().map(|s| s.width)).collect() };
    let w = widths(&d);
    assert_eq!(w.len(), 3, "{w:?}");
    assert!(w.iter().all(|w| *w > 0.0 && *w <= 1.0), "zero width strokes become hairlines: {w:?}");
    let back = widths(&roundtrip(&d));
    assert_eq!(back.len(), 3, "hairlines survive the PDF round trip: {back:?}");
}

// ---------- image masks painted with a gradient or a pattern ----------

/// Resources of a page that paints with patterns: `/A` runs across the page from red to blue, `/B`
/// the same between x 30 and 70 only, `/M` is a mesh of one triangle, `/T` a coloured cell and `/U`
/// an uncoloured one. `/I` is an 8 × 1 image mask that paints its left half.
fn stencil_page(content: &str, extra: &[&str]) -> Vec<u8> {
    let g = first_extra(1);
    let axial = |x0: u32, x1: u32, extend: bool| {
        format!(
            "<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [{x0} 0 {x1} 0] /Extend [{extend} {extend}] \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >>"
        )
    };
    let cell = |kind: u32| format!("/PatternType 1 /PaintType {kind} /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >>");
    let mesh = "<< /ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 255 0 255 0 1 0 1 0 1] \
                /Filter /ASCIIHexDecode /Length 41 >>\nstream\n000000FF0000 006400 00FF00 000064 0000FF>\nendstream";
    let mask = "/Type /XObject /Subtype /Image /Width 8 /Height 1 /ImageMask true /BitsPerComponent 1 /Filter /ASCIIHexDecode";
    let objects = [
        stream(&cell(1), "0 1 0 rg 0 0 5 5 re f"),
        stream(&cell(2), "0 0 5 5 re f"),
        mesh.to_string(),
        stream(mask, "0F>"),
        stream(&format!("{mask} /Decode [1 0]"), "F0>"),
    ];
    let resources = format!(
        "/Pattern << /A {} /B {} /T {g} 0 R /U {} 0 R /M << /PatternType 2 /Shading {} 0 R >> >> /ColorSpace << /CU [/Pattern /DeviceRGB] >> \
         /XObject << /I {} 0 R /J {} 0 R >> /ExtGState << /Soft << /SMask << /Type /Mask /S /Alpha /G {} 0 R >> >> /Half << /ca 0.5 /BM /Multiply >> >>",
        axial(0, 100, true),
        axial(30, 70, false),
        g + 1,
        g + 2,
        g + 3,
        g + 4,
        g + 5,
    );
    let extra: Vec<&str> = objects.iter().map(String::as_str).chain(extra.iter().copied()).collect();
    one_page(content, &resources, &extra)
}

/// Where image `n`, a grayscale one shown in white, lets what is under it show: its pixels in a row.
fn shows_through(d: &Document, n: &Node) -> Vec<bool> {
    let NodeKind::Image(im) = &n.kind else { panic!("an image: {n:?}") };
    let white = n.extras().colorize.as_deref().and_then(Paint::color);
    assert_eq!(white.map(|c| c.to_rgb()), Some([1.0; 3]), "white, so all of what it covers shows");
    let img = craft_image_codecs::decode(&d.images[&im.key].bytes).unwrap();
    assert_eq!(img.layout(), craft_image_codecs::ChannelLayout::Gray);
    img.into_data().iter().map(|v| *v == 0).collect()
}

const LEFT_HALF: [bool; 8] = [true, true, true, true, false, false, false, false];

#[test]
fn an_image_mask_shows_the_gradient_or_pattern_that_paints_it() {
    for set in ["/Pattern cs /A scn", "/Pattern cs /T scn", "/CU cs 1 0 0 /U scn"] {
        // The same paint in a rectangle, in the image mask, and in it turned, its bits inverted.
        let d = open(&stencil_page(&format!("{set} 0 0 20 20 re f q 80 0 0 40 10 50 cm /I Do Q q 20 20 -10 10 50 10 cm /J Do Q"), &[]));
        let objs = objects(&d);
        let [rect, mask, turned] = objs.as_slice() else { panic!("{set}: three objects: {objs:#?}") };
        for n in [mask, turned] {
            assert_eq!(n.appearance.fill().map(|f| &f.paint), rect.appearance.fill().map(|f| &f.paint), "{set}");
            let m = n.extras().mask.as_deref().expect("the image mask as its opacity mask");
            assert!(m.clip && !m.invert);
            assert_eq!(shows_through(&d, &m.art), LEFT_HALF, "{set}");
            assert!(near(m.art.geometric_bounds().unwrap(), n.geometric_bounds().unwrap()), "{set}: the mask is over all of it");
        }
        assert!(near(mask.geometric_bounds().unwrap(), Rect::new(10.0, 10.0, 90.0, 50.0)), "{:?}", mask.geometric_bounds());
        assert_eq!(turned.path_data().map(|p| p.anchor_count()), Some(4));
        assert_eq!(d.images.len(), 1, "one image, however often it is drawn");
    }
}

#[test]
fn an_image_mask_painted_in_a_color_stays_a_live_image_beside_one_painted_with_a_gradient() {
    let d = open(&stencil_page("0 0 1 rg q 80 0 0 20 10 10 cm /I Do Q /Pattern cs /A scn q 80 0 0 20 10 50 cm /I Do Q", &[]));
    let objs = objects(&d);
    let [plain, painted] = objs.as_slice() else { panic!("two objects: {objs:#?}") };
    let (NodeKind::Image(im), Some(m)) = (&plain.kind, painted.extras().mask.as_deref()) else { panic!("{objs:#?}") };
    assert_eq!(plain.extras().colorize.as_deref().and_then(Paint::color).map(|c| c.to_rgb()), Some([0.0, 0.0, 1.0]));
    assert!(plain.extras().mask.is_none());
    assert!(matches!(&m.art.kind, NodeKind::Image(other) if other.key == im.key), "they share the image");
}

#[test]
fn an_image_mask_shows_only_what_its_gradient_paints() {
    // A gradient that stops at its ends, and a mesh that covers a corner of the image.
    let d = open(&stencil_page("/Pattern cs /B scn q 80 0 0 40 10 50 cm /I Do Q", &[]));
    let band = all(&d).into_iter().find(|n| matches!(n.kind, NodeKind::Path { clipping: true, .. })).expect("the gradient's own area");
    let b = band.geometric_bounds().unwrap();
    assert!((b.x0 - 30.0).abs() < 0.1 && (b.x1 - 70.0).abs() < 0.1, "{b:?}");
    assert_eq!(shows_through(&d, &the_mask(&d).1.art), LEFT_HALF);
    let d = open(&stencil_page("/Pattern cs /M scn q 80 0 0 40 10 50 cm /I Do Q", &[]));
    assert!(all(&d).iter().any(|n| matches!(n.kind, NodeKind::Mesh(_))));
    assert!(!all(&d).iter().any(|n| matches!(n.kind, NodeKind::Image(_))), "no image of its own");
    assert_eq!(shows_through(&d, &the_mask(&d).1.art), LEFT_HALF);
}

/// A shading paints an image mask as it paints a path of the same shape: inside its box only, and over its
/// background where the gradient does not reach, both with one opacity and blend mode.
#[test]
fn an_image_mask_keeps_the_box_and_background_of_its_shading() {
    // The left half of the image, from x = 5 to 50, under a gradient from x = 20 to 80.
    let image = format!("/Pattern cs /P0 scn q 90 0 0 90 5 5 cm {LEFT_STENCIL} Q");
    let path = "/Pattern cs /P0 scn 5 5 45 90 re f";
    let (background, bounds) = ("/Background [0 1 0]", "/BBox [10 30 38 70]");
    for entries in [background, bounds, &format!("{background} {bounds}"), &format!("/Extend [true true] {bounds}")] {
        for state in ["", "/Half gs "] {
            let [masked, filled] = [image.as_str(), path].map(|ops| boxed_shading(entries, UNMOVED, &format!("{state}{ops}")));
            assert_eq!(shows_through(&masked, &the_mask(&masked).1.art), LEFT_HALF, "{state}{entries}");
            let [masked, filled] = [&masked, &filled].map(vectorcraft_testkit::raster::render_artboard);
            for (x, y) in [7, 15, 25, 35, 42, 60].into_iter().flat_map(|x| [20, 50, 80].map(|y| (x, y))) {
                vectorcraft_testkit::raster::assert_rgb(&masked, x, y, filled.over_white(x, y), 2);
            }
            if state.is_empty() && entries.contains(background) {
                vectorcraft_testkit::raster::assert_rgb(&masked, 15, 50, [0, 255, 0], 2);
            }
        }
    }
}

#[test]
fn a_one_pixel_image_mask_painted_with_a_gradient_is_a_plain_rectangle() {
    // Files draw rectangles as 1 × 1 image masks. One that paints none of its pixels draws nothing.
    let draw = |bit: &str| format!("/Pattern cs /A scn q 80 0 0 40 10 50 cm BI /W 1 /H 1 /IM true /BPC 1 /F /AHx ID {bit}> EI Q");
    let d = open(&stencil_page(&draw("00"), &[]));
    let objs = objects(&d);
    let [n] = objs.as_slice() else { panic!("one object: {objs:#?}") };
    assert!(matches!(n.appearance.fill().map(|f| &f.paint), Some(Paint::Gradient(_))) && n.extras().mask.is_none());
    assert!(d.images.is_empty());
    assert!(objects(&open(&stencil_page(&draw("80"), &[]))).is_empty());
}

#[test]
fn an_image_mask_painted_with_a_gradient_keeps_its_opacity_and_blend_mode() {
    let d = open(&stencil_page("/Half gs /Pattern cs /A scn q 80 0 0 40 10 50 cm /I Do Q", &[]));
    let (n, _) = the_mask(&d);
    assert_eq!(n.blend, BlendMode::Multiply);
    let fill = n.appearance.fill().unwrap();
    assert!((n.opacity * fill.opacity - 0.5).abs() < 0.01, "once, not twice: {} × {}", n.opacity, fill.opacity);
}

#[test]
fn an_image_mask_in_an_alpha_soft_mask_counts_where_its_gradient_paints() {
    // The soft mask's group draws the image mask with the gradient between x 30 and 70: its shape
    // counts, not its colors.
    let group = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >>",
        "/Pattern cs /B scn q 80 0 0 40 10 50 cm /I Do Q",
    );
    let d = open(&stencil_page("/Soft gs 0 0 1 rg 0 0 100 100 re f", &[&group]));
    let (_, m) = the_mask(&d);
    let mut art = vec![];
    m.art.walk(&mut |n| art.push(n.clone()));
    let filled = art.iter().find_map(|n| n.appearance.fill()).expect("the gradient's area");
    let Paint::Gradient(g) = &filled.paint else { panic!("{:?}", filled.paint) };
    assert!(g.gradient.stops.len() > 1);
    assert!(g.gradient.stops.iter().all(|s| s.color.to_rgb() == [1.0; 3]), "white, whatever its colors");
    assert!(art.iter().any(|n| matches!(n.kind, NodeKind::Path { clipping: true, .. })), "cut at its ends");
    let inner = art.iter().find_map(|n| n.extras().mask.as_deref()).expect("the image mask");
    assert_eq!(shows_through(&d, &inner.art), LEFT_HALF);
}

/// The gaps of a pattern that paints an image mask in an alpha soft mask stay gaps, and its colors
/// don't count: with the image mask in the mask's own art, and in a pattern cell that paints it.
#[test]
fn an_image_mask_in_an_alpha_soft_mask_counts_where_its_pattern_paints() {
    let g = first_extra(1);
    for set in ["/Pattern cs /T scn", "/CU cs 1 0 0 /U scn"] {
        for in_cell in [false, true] {
            let image = format!("{set} q 80 0 0 40 10 50 cm /I Do Q");
            // The cell is the object after the group.
            let group = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >>";
            let group = if in_cell {
                stream(&format!("{group} /Resources << /Pattern << /O {} 0 R >> >>", g + 6), "/Pattern cs /O scn 0 0 100 100 re f")
            } else {
                stream(group, &image)
            };
            let resources =
                format!("/Pattern << /T {g} 0 R /U {} 0 R >> /ColorSpace << /CU [/Pattern /DeviceRGB] >> /XObject << /I {} 0 R >>", g + 1, g + 3);
            let cell = "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 100 100] /XStep 100 /YStep 100";
            let cell = stream(&format!("{cell} /Resources << {resources} >>"), &image);
            let d = open(&stencil_page("/Soft gs 0 0 1 rg 0 0 100 100 re f", &[&group, &cell]));
            let swatch = |n: &Node| {
                let Some(Paint::Pattern { pattern, .. }) = n.appearance.fill().map(|f| f.paint.clone()) else { panic!("{set}: {n:?}") };
                d.patterns.iter().find(|p| p.name == pattern).expect("its swatch")
            };
            let (_, m) = the_mask(&d);
            let filled = if in_cell { swatch(&m.art).art[0].clone() } else { m.art };
            let marks = swatch(&filled);
            let [square] = marks.art.as_slice() else { panic!("{set}, in a cell: {in_cell}: {:?}", marks.art) };
            assert_eq!(fill_color(square).map(|c| c.to_rgb()), Some([1.0; 3]), "{set}, in a cell: {in_cell}");
            assert!(square.geometric_bounds().unwrap().area() < marks.tile.area() / 2.0, "{set}, in a cell: {in_cell}");
            let shape = filled.extras().mask.as_deref().expect("the image mask");
            assert_eq!(shows_through(&d, &shape.art), LEFT_HALF, "{set}, in a cell: {in_cell}");
        }
    }
}

#[test]
fn a_soft_mask_keeps_the_image_mask_that_its_gradient_shows_through() {
    // The soft mask and what it masks paint the same gradient, as a gradient with stop opacity is
    // written. An image mask in it, of eight pixels or of one, still hides what lies past it.
    let one = "BI /W 1 /H 1 /IM true /BPC 1 /F /AHx ID 00> EI";
    for (image, shown) in [("/I Do", &LEFT_HALF[..]), (one, &[true][..])] {
        let group = stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >>",
            &format!("/Pattern cs /A scn q 80 0 0 40 10 50 cm {image} Q"),
        );
        let d = open(&stencil_page("/Soft gs /Pattern cs /A scn 0 0 100 100 re f", &[&group]));
        let (_, m) = the_mask(&d);
        let inner = m.art.extras().mask.as_deref().expect("the image mask");
        assert_eq!(shows_through(&d, &inner.art), shown, "{image}");
    }
}

#[test]
fn a_mesh_stays_inside_a_turned_one_pixel_image_mask() {
    // The mesh covers half of the page, all of it in the box of the turned square, and crosses its sides.
    let d = open(&stencil_page("/Pattern cs /M scn q 50 50 -50 50 50 0 cm BI /W 1 /H 1 /IM true /BPC 1 /F /AHx ID 00> EI Q", &[]));
    let nodes = all(&d);
    assert!(nodes.iter().any(|n| matches!(n.kind, NodeKind::Mesh(_))));
    let clip = nodes.iter().find(|n| matches!(n.kind, NodeKind::Path { clipping: true, .. })).expect("the square clips it");
    let corner = |x: f64, y: f64| clip.path_data().unwrap().subpaths[0].anchors.iter().any(|a| a.p.distance(craft_geom::Point::new(x, y)) < 0.1);
    assert!(corner(50.0, 0.0) && corner(100.0, 50.0) && corner(50.0, 100.0) && corner(0.0, 50.0), "{clip:?}");
}
