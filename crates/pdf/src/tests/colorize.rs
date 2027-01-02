//! Grayscale and 1-bit images colorized by a fill color are written in that color, a spot color
//! as its ink, with the image's coverage as the soft mask.
//! An image mask in a PDF opens as a grayscale image colorized by the color it is painted with.

use std::sync::Arc;

use craft::pdf::syntax::Pdf;
use craft::pdf::syntax::object::{Array, Name, Object, Stream};
use craft::pdf::write::backend as krilla;
use craft_geom::Affine;
use vectorcraft_color::{BlendMode, Color, Paint, Swatch};
use vectorcraft_doc::source::Chunks;
use vectorcraft_doc::{ColorMode, Document, ImageBlob, ImageObject, Node, NodeKind};
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};

use crate::*;

/// A page with a 2 × 1 gray image (black, white), colorized with `colorize`.
fn doc(mode: ColorMode, colorize: Option<Paint>) -> Document {
    let mut d = Document::new_with_mode(40.0, 20.0, mode);
    d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)), global: true, spot: true });
    let gray = image::GrayImage::from_raw(2, 1, vec![0, 255]).unwrap();
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = gray.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    d.images.insert("pic".into(), ImageBlob::png(png));
    let im = ImageObject { key: "pic".into(), width: 2, height: 1, xf: Affine::scale(20.0), link: None, placement: Default::default(), pixels: None };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    n.extras_mut().colorize = colorize.map(Box::new);
    d.insert(d.default_layer(), 0, n).unwrap();
    d
}

/// Each image XObject of `pdf`: its color space's name (the first of an array) with the names
/// in the array's second item, and whether it has a soft mask.
fn images(pdf: &[u8]) -> Vec<(String, Vec<String>, bool)> {
    let file = Pdf::new(Arc::new(pdf.to_vec())).unwrap();
    let mut out = vec![];
    for o in file.objects() {
        let Object::Stream(s) = o else { continue };
        let d = s.dict();
        if d.get::<Name<'_>>(b"Subtype").is_none_or(|n| n.as_ref() != b"Image") || d.get::<bool>(b"ImageMask") == Some(true) {
            continue;
        }
        let (space, names) = match (d.get::<Name<'_>>(b"ColorSpace"), d.get::<Array<'_>>(b"ColorSpace")) {
            (Some(n), _) => (n.as_str().to_string(), vec![]),
            (_, Some(a)) => {
                let mut it = a.flex_iter();
                let name = it.next::<Name<'_>>().unwrap().as_str().to_string();
                let names = it.next::<Array<'_>>().map(|a| a.iter::<Name<'_>>().map(|n| n.as_str().to_string()).collect()).unwrap_or_default();
                (name, names)
            }
            _ => continue,
        };
        out.push((space, names, d.get::<Stream<'_>>(b"SMask").is_some()));
    }
    out
}

fn pdf(d: &Document) -> Vec<u8> {
    export_with_report(d, &PdfOptions { created: Some(1_700_000_000), ..PdfOptions::uncompressed() }).unwrap().bytes
}

#[test]
fn a_spot_color_writes_the_image_in_its_ink() {
    let spot = Paint::Solid { color: Color::cmyk(0.0, 0.5, 0.5, 0.0), swatch: Some("Ink".into()), tint: 0.5 };
    let out = pdf(&doc(ColorMode::Cmyk, Some(spot)));
    let found = images(&out);
    assert!(found.contains(&("DeviceN".into(), vec!["Ink".into()], true)), "{found:?}");
    assert!(String::from_utf8_lossy(&out).contains("/Separation/Ink"), "the ink's Separation space");
}

/// The spaces of an image have the shortened name of an ink whose own is past 127 bytes.
#[test]
fn an_image_in_a_spot_ink_with_a_long_name_has_its_shortened_name() {
    let name = "v".repeat(128);
    let spot = Paint::Solid { color: Color::cmyk(0.0, 1.0, 1.0, 0.0), swatch: Some(name.clone()), tint: 1.0 };
    let mut d = doc(ColorMode::Cmyk, Some(spot));
    let Some(ink) = d.swatches.iter_mut().find(|s| s.name == "Ink") else { panic!("the Ink swatch") };
    ink.name.clone_from(&name);
    let shortened = |out: &ExportReport| out.warnings.iter().filter(|w| w.contains("PDF's 127 bytes")).count();
    let out = export_with_report(&d, &PdfOptions::uncompressed()).unwrap();
    let found = images(&out.bytes);
    assert!(found.contains(&("DeviceN".into(), vec![name[..127].into()], true)), "{found:?}");
    let text = String::from_utf8_lossy(&out.bytes);
    assert!(text.contains(&format!("/Separation/{}/", &name[..127])) && !text.contains(&name), "{text}");
    assert_eq!(shortened(&out), 1, "{:?}", out.warnings);
    // A PDF/A file writes the image in process colors, so it has no name to shorten.
    let settings = PdfSettings { standard: Standard::PdfA2b, compatibility: Standard::PdfA2b.version(), ..PdfOptions::uncompressed().settings };
    let out = export_with_report(&d, &PdfOptions { settings, ..Default::default() }).unwrap();
    assert!(out.warnings.iter().any(|w| w.contains("without the spot ink")), "{:?}", out.warnings);
    assert_eq!(shortened(&out), 0, "{:?}", out.warnings);
}

#[test]
fn a_spot_colorized_image_keeps_the_ink_values_of_its_swatch() {
    let spot = Paint::Solid { color: Color::cmyk(0.0, 0.75, 0.75, 0.1), swatch: Some("Ink".into()), tint: 1.0 };
    let mut d = doc(ColorMode::Cmyk, Some(spot));
    let Some(ink) = d.swatches.iter_mut().find(|s| s.name == "Ink") else { panic!("the Ink swatch") };
    ink.paint = Paint::solid(Color::cmyk(0.0, 0.75, 0.75, 0.1));
    let text = String::from_utf8_lossy(&pdf(&d)).into_owned();
    assert!(text.contains("/Separation/Ink/DeviceCMYK"), "{text}");
    assert!(text.contains("/C1[0 0.75 0.75 0.1]"), "M75 Y75 K10, not 191/255 and 26/255: {text}");
}

#[test]
fn a_process_color_writes_the_image_in_that_color_with_a_soft_mask() {
    let out = pdf(&doc(ColorMode::Cmyk, Some(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)))));
    // The image and its soft mask, a gray image.
    assert_eq!(images(&out), [("DeviceGray".into(), vec![], false), ("DeviceCMYK".into(), vec![], true)]);
    // Uncolorized: the gray image itself, opaque.
    assert_eq!(images(&pdf(&doc(ColorMode::Cmyk, None))), [("DeviceGray".into(), vec![], false)]);
}

/// A colorized image whose color overprints is drawn with an overprinting graphics state
/// (ISO 32000-1 §8.6.7), its DeviceN image unchanged; one that knocks out sets none.
#[test]
fn an_overprinting_colorized_image_sets_overprint() {
    let spot = Paint::Solid { color: Color::cmyk(0.0, 1.0, 1.0, 0.0), swatch: Some("Ink".into()), tint: 1.0 };
    let mut d = doc(ColorMode::Cmyk, Some(spot));
    let text = |d: &Document| String::from_utf8_lossy(&pdf(d)).into_owned();
    assert!(!text(&d).contains("/OP true"), "a knocking-out image sets no overprint");
    let Some(id) = d.layers[0].children().and_then(|c| c.first()).map(|n| n.id) else { panic!("the image") };
    d.node_mut(id).unwrap().extras_mut().colorize_overprint = true;
    let out = pdf(&d);
    assert!(text(&d).contains("/OP true/op true"), "the image overprints");
    assert!(images(&out).contains(&("DeviceN".into(), vec!["Ink".into()], true)), "still the ink's DeviceN image");

    // A process color is written in only the process inks it puts down, so its zero plates keep
    // the inks below: an image's samples take no part in the nonzero overprint mode.
    let mut d = doc(ColorMode::Cmyk, Some(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0))));
    assert_eq!(images(&pdf(&d)), [("DeviceGray".into(), vec![], false), ("DeviceCMYK".into(), vec![], true)], "knocking out: CMYK");
    let Some(id) = d.layers[0].children().and_then(|c| c.first()).map(|n| n.id) else { panic!("the image") };
    d.node_mut(id).unwrap().extras_mut().colorize_overprint = true;
    assert!(images(&pdf(&d)).contains(&("DeviceN".into(), vec!["Black".into()], true)), "{:?}", images(&pdf(&d)));
    // A gray color is black ink alone.
    d.node_mut(id).unwrap().extras_mut().colorize = Some(Box::new(Paint::solid(Color::Gray { k: 0.6 })));
    assert!(images(&pdf(&d)).contains(&("DeviceN".into(), vec!["Black".into()], true)), "{:?}", images(&pdf(&d)));

    // White knocks out with Discard White Overprint (the default), as a white fill does; without
    // it, an overprinting white process color puts no ink down and paints nothing.
    d.node_mut(id).unwrap().extras_mut().colorize = Some(Box::new(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0))));
    assert_eq!(images(&pdf(&d)).len(), 2, "the white image and its soft mask");
    assert!(!text(&d).contains("/OP true"), "white knocks out");
    d.setup.discard_white_overprint = false;
    assert!(images(&pdf(&d)).is_empty(), "{:?}", images(&pdf(&d)));
}

/// The canvas draws a colorized image that overprints in its blend mode only, white included. Difference
/// is Normal on spot inks, so an image in it still overprints them.
#[test]
fn a_colorized_image_with_a_blend_mode_overprints_only_where_spot_inks_take_the_mode_as_normal() {
    let written = |color: Color, (blend, opacity): (BlendMode, f32), overprint: bool| {
        let mut d = doc(ColorMode::Cmyk, Some(Paint::solid(color)));
        d.setup.discard_white_overprint = false;
        let id = d.layers[0].children().unwrap()[0].id;
        let n = d.node_mut(id).unwrap();
        (n.blend, n.opacity) = (blend, opacity);
        n.extras_mut().colorize_overprint = overprint;
        pdf(&d)
    };
    let [black, white] = [1.0, 0.0].map(|k| Color::cmyk(0.0, 0.0, 0.0, k));
    for look in [(BlendMode::Multiply, 1.0), (BlendMode::Screen, 1.0), (BlendMode::Multiply, 0.5)] {
        for color in [black, white] {
            let overprinting = written(color, look, true);
            assert_eq!(images(&overprinting).len(), 2, "{color:?} in {look:?}: the image and its soft mask");
            assert!(overprinting == written(color, look, false), "{color:?} in {look:?} is written as one that knocks out");
        }
    }
    for blend in [BlendMode::Normal, BlendMode::Difference] {
        let pdf = written(black, (blend, 1.0), true);
        assert!(String::from_utf8_lossy(&pdf).contains("/OP true/op true"), "{blend:?}");
    }
}

/// Registration prints on every plate: the process inks and the document's spot inks.
#[test]
fn registration_writes_the_image_in_every_ink() {
    let reg = Paint::Solid { color: Color::cmyk(1.0, 1.0, 1.0, 1.0), swatch: Some(vectorcraft_color::swatch::REGISTRATION.into()), tint: 1.0 };
    let found = images(&pdf(&doc(ColorMode::Cmyk, Some(reg.clone()))));
    let all = ["Cyan", "Magenta", "Yellow", "Black", "Ink"].map(String::from).to_vec();
    assert!(found.contains(&("DeviceN".into(), all, true)), "{found:?}");

    // A spot swatch in a color group is one of the document's inks too.
    let mut d = doc(ColorMode::Cmyk, Some(reg));
    let grouped = Swatch { name: "Grouped Ink".into(), paint: Paint::solid(Color::cmyk(1.0, 0.0, 1.0, 0.0)), global: true, spot: true };
    d.swatch_groups.push(vectorcraft_color::SwatchGroup { name: "Group".into(), swatches: vec![grouped] });
    let found = images(&pdf(&d));
    let all = ["Cyan", "Magenta", "Yellow", "Black", "Ink", "Grouped Ink"].map(String::from).to_vec();
    assert!(found.contains(&("DeviceN".into(), all, true)), "{found:?}");
}

/// An image in Registration names only the spot swatches with a color of their own, so only their
/// names are shortened.
#[test]
fn registration_shortens_only_the_ink_names_it_writes() {
    let reg = Paint::Solid { color: Color::cmyk(1.0, 1.0, 1.0, 1.0), swatch: Some(vectorcraft_color::swatch::REGISTRATION.into()), tint: 1.0 };
    let name = "v".repeat(128);
    for (paint, shortened) in [(Paint::None, 0), (Paint::solid(Color::cmyk(1.0, 0.0, 1.0, 0.0)), 1)] {
        let mut d = doc(ColorMode::Cmyk, Some(reg.clone()));
        d.swatches.push(Swatch { name: name.clone(), paint, global: true, spot: true });
        let out = export_with_report(&d, &PdfOptions::uncompressed()).unwrap();
        let mut inks = ["Cyan", "Magenta", "Yellow", "Black", "Ink"].map(String::from).to_vec();
        inks.extend((shortened == 1).then(|| name[..127].to_string()));
        let found = images(&out.bytes);
        assert!(found.contains(&("DeviceN".into(), inks, true)), "{found:?}");
        let warned = out.warnings.iter().filter(|w| w.contains("PDF's 127 bytes")).count();
        assert_eq!(warned, shortened, "{:?}", out.warnings);
    }
}

/// An image colorized with a spot swatch named for a process plate is in that process ink, and
/// Registration writes such a swatch on that plate alone, beside the other spot inks. A composite
/// print job keeps the swatch's own color.
#[test]
fn a_spot_swatch_named_for_a_process_plate_writes_the_image_in_that_ink() {
    let orange = Color::cmyk(0.0, 0.5, 1.0, 0.0);
    let named = |colorize: Paint| {
        let mut d = doc(ColorMode::Cmyk, Some(colorize));
        d.swatches.retain(|w| w.name != "Cyan");
        d.swatches.push(Swatch { name: "Cyan".into(), paint: Paint::solid(orange), global: true, spot: true });
        d
    };
    let d = named(Paint::Solid { color: orange.tinted(0.5), swatch: Some("Cyan".into()), tint: 0.5 });
    let cyan = ("DeviceN".to_string(), vec!["Cyan".to_string()], true);
    let found = images(&pdf(&d));
    assert!(found.contains(&cyan), "{found:?}");
    let job = print(&d, &PrintOptions { colors: DocumentColors::Profile, uncompressed: true, ..Default::default() }).unwrap();
    let found = images(&job.bytes);
    assert!(found.iter().any(|(_, _, masked)| *masked), "composite print: {found:?}");
    assert!(!found.iter().any(|(space, _, _)| space == "DeviceN"), "composite print: {found:?}");

    let all = Paint::Solid { color: Color::cmyk(1.0, 1.0, 1.0, 1.0), swatch: Some(vectorcraft_color::swatch::REGISTRATION.into()), tint: 1.0 };
    let found = images(&pdf(&named(all)));
    let inks = ["Cyan", "Magenta", "Yellow", "Black", "Ink"].map(String::from).to_vec();
    assert!(found.contains(&("DeviceN".into(), inks, true)), "{found:?}");
}

/// An image colorized with a spot swatch named for a process plate is in that process ink on the
/// page and in the swatch's own color in an opacity mask, one image for each, whichever is drawn
/// first.
#[test]
fn an_image_in_an_ink_named_for_a_process_plate_is_written_apart_for_opacity_masks() {
    let orange = Color::cmyk(0.0, 0.2, 1.0, 0.0);
    for masked_at in [0, 1] {
        let mut d = doc(ColorMode::Cmyk, Some(Paint::Solid { color: orange, swatch: Some("Cyan".into()), tint: 1.0 }));
        d.swatches.retain(|w| w.name != "Cyan");
        d.swatches.push(Swatch { name: "Cyan".into(), paint: Paint::solid(orange), global: true, spot: true });
        let art = Node::clone(&d.layers[0].children().unwrap()[0]);
        let magenta = vectorcraft_doc::Appearance::basic(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), Paint::None, 0.0);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 40.0, 20.0));
        let masked = Node::path(d.alloc_id(), square, magenta).with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true))));
        d.insert(d.default_layer(), masked_at, masked).unwrap();
        let out = pdf(&d);
        let mut found = image_samples(&out);
        found.sort();
        let (page, mask) = (vec![255, 255], [0, 51, 255, 0].repeat(2));
        assert_eq!(found, [("DeviceCMYK".to_string(), mask), ("DeviceN".to_string(), page)], "masked object at {masked_at}");
        assert!(images(&out).contains(&("DeviceN".into(), vec!["Cyan".into()], true)), "masked object at {masked_at}: {:?}", images(&out));
    }
}

/// An opaque image in a spot swatch named for a process plate has, in an opacity mask, the tints of
/// the swatch's own color, each converted after it is tinted.
#[test]
fn an_opaque_image_in_an_ink_named_for_a_process_plate_is_tinted_before_conversion_in_a_mask() {
    let red = Color::lab(50.0, 80.0, 70.0);
    let mut d = doc(ColorMode::Rgb, Some(Paint::Solid { color: red, swatch: Some("Cyan".into()), tint: 1.0 }));
    d.swatches.retain(|w| w.name != "Cyan");
    d.swatches.push(Swatch { name: "Cyan".into(), paint: Paint::solid(red), global: true, spot: true });
    d.images.insert("pic".into(), ImageBlob::png(gray_png(2, 1, vec![127, 127])));
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
    let art = Node::clone(&d.layers[0].children().unwrap()[0]);
    let black = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 40.0, 20.0));
    let masked = Node::path(d.alloc_id(), square, black).with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true))));
    d.insert(d.default_layer(), 1, masked).unwrap();
    let mut found = image_samples(&pdf(&d));
    found.retain(|(space, _)| space != "DeviceN");
    let samples: Vec<Vec<u8>> = found.into_iter().map(|(_, samples)| samples).collect();
    let want = red.tinted(128.0 / 255.0).to_rgb().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    assert_eq!(samples, [want.repeat(2)]);
}

/// A spot swatch named for a process plate whose paint is not a solid color is no ink: an image
/// colorized with a link to it is in the color the link stores.
#[test]
fn an_image_in_a_plate_named_swatch_without_a_solid_color_keeps_its_stored_color() {
    let gradient = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default())));
    for paint in [gradient, Paint::None] {
        let link = Paint::Solid { color: Color::cmyk(0.0, 0.2, 1.0, 0.0), swatch: Some("Cyan".into()), tint: 1.0 };
        let mut d = doc(ColorMode::Cmyk, Some(link));
        d.swatches.retain(|w| w.name != "Cyan");
        d.swatches.push(Swatch { name: "Cyan".into(), paint: paint.clone(), global: true, spot: true });
        assert_eq!(image_samples(&pdf(&d)), [("DeviceCMYK".to_string(), [0, 51, 255, 0].repeat(2))], "{paint:?}");
    }
}

/// An image colorized with Registration is in every ink while a DeviceN space of the file holds
/// them: 8 in PDF 1.4 and 32 in PDF 1.7. With more it is in the process inks, with a warning.
#[test]
fn a_registration_image_respects_the_pdf14_devicen_colorant_limit() {
    let all = Paint::Solid { color: Color::cmyk(1.0, 1.0, 1.0, 1.0), swatch: Some(vectorcraft_color::swatch::REGISTRATION.into()), tint: 1.0 };
    let (pdf14, pdf17) = (Compatibility::Pdf14, Compatibility::Pdf17);
    for (spots, compatibility, keeps) in [(4, pdf14, true), (5, pdf14, false), (5, pdf17, true), (29, pdf17, false)] {
        let mut d = doc(ColorMode::Cmyk, Some(all.clone()));
        // The document has the spot swatch "Ink" already.
        for i in 1..spots {
            d.swatches.push(Swatch { name: format!("Ink {i}"), paint: Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)), global: true, spot: true });
        }
        let settings = PdfSettings { compatibility, ..PdfOptions::uncompressed().settings };
        let out = export_with_report(&d, &PdfOptions { settings, created: Some(1_700_000_000), ..Default::default() }).unwrap();
        let case = format!("{spots} spot inks in {compatibility:?}");
        let samples = image_samples(&out.bytes);
        let (space, inks) = if keeps { ("DeviceN", 4 + spots) } else { ("DeviceCMYK", 4) };
        assert_eq!(samples, [(space.to_string(), vec![255; 2 * inks])], "{case}");
        let warned = out.warnings.iter().any(|w| w.contains("too many for a DeviceN color space"));
        assert_eq!(warned, !keeps, "{case}: {:?}", out.warnings);
    }
}

/// A PDF/A file has no DeviceN space, since the writer refuses its calculator function there: an
/// image in a spot color, in Registration or in an overprinting color is written in process colors,
/// looks as on the canvas and comes with a warning when it loses an ink or its overprint.
#[test]
fn colorized_images_export_to_pdf_a_in_process_colors() {
    use vectorcraft_testkit::raster::render_artboard;
    let red = Color::cmyk(0.0, 1.0, 1.0, 0.0);
    let ink = Paint::Solid { color: red, swatch: Some("Ink".into()), tint: 1.0 };
    let half = Paint::Solid { color: Color::cmyk(0.0, 0.5, 0.5, 0.0), swatch: Some("Ink".into()), tint: 0.5 };
    let all = Paint::Solid { color: Color::cmyk(1.0, 1.0, 1.0, 1.0), swatch: Some(vectorcraft_color::swatch::REGISTRATION.into()), tint: 1.0 };
    let green = Color::rgb(0.0, 0.7, 0.2);
    let rgb_ink = Paint::Solid { color: green, swatch: Some("Green Ink".into()), tint: 1.0 };
    let set = PdfSettings { standard: Standard::PdfA2b, compatibility: Standard::PdfA2b.version(), ..PdfOptions::uncompressed().settings };
    for mode in [ColorMode::Rgb, ColorMode::Cmyk] {
        for (what, paint, overprint, lost) in [
            ("a spot color", &ink, false, Some("spot ink")),
            ("a tint", &half, false, Some("spot ink")),
            ("a spot color defined in RGB", &rgb_ink, false, Some("spot ink")),
            ("an overprinting spot color defined in RGB", &rgb_ink, true, Some("knock out")),
            ("Registration", &all, false, Some("spot ink")),
            ("an overprinting process color", &Paint::solid(red), true, Some("knock out")),
            ("a process color", &Paint::solid(red), false, None),
        ] {
            for opaque in [false, true] {
                let mut d = doc(mode, Some(paint.clone()));
                d.swatches.push(Swatch { name: "Green Ink".into(), paint: Paint::solid(green), global: true, spot: true });
                // The color and nothing, or for an opaque image a tint of the color and paper.
                d.images.insert("pic".into(), ImageBlob::png(gray_png(2, 1, vec![if opaque { 128 } else { 0 }, 255])));
                let id = d.layers[0].children().unwrap()[0].id;
                {
                    let mut extras = d.node_mut(id).unwrap().extras_mut();
                    extras.colorize_overprint = overprint;
                    extras.colorize_opaque = opaque;
                }
                let case = format!("{what} in {mode:?}, opaque {opaque}");
                let out = export_with_report(&d, &PdfOptions { settings: set.clone(), created: Some(1_700_000_000), ..Default::default() })
                    .unwrap_or_else(|e| panic!("{case}: {e}"));
                let text = String::from_utf8_lossy(&out.bytes);
                assert!(text.contains("pdfaid") && !text.contains("/DeviceN") && !text.contains("/FunctionType 4"), "{case}");
                assert!(!text.contains("/OP true"), "{case}: no overprint in the graphics state");
                match lost {
                    Some(lost) => assert!(out.warnings.iter().any(|w| w.contains(lost) && w.contains("PDF/A")), "{case}: {:?}", out.warnings),
                    None => assert!(!out.warnings.iter().any(|w| w.contains("PDF/A")), "{case}: {:?}", out.warnings),
                }
                let (canvas, back) = (render_artboard(&d), render_artboard(&import(&out.bytes).unwrap()));
                for x in [8, 32] {
                    let (a, b) = (canvas.over_white(x, 10), back.over_white(x, 10));
                    assert!((0..3).all(|i| a[i].abs_diff(b[i]) <= 6), "{case} at {x}: {b:?}, not {a:?}");
                }
            }
        }
    }
}

/// The Compression settings resample a colorized image as they do a grayscale one.
#[test]
fn colorized_images_are_downsampled() {
    let mut d = Document::new(100.0, 100.0);
    let gray = image::GrayImage::from_fn(600, 600, |x, y| image::Luma([((x + y) % 200) as u8]));
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = gray.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    d.images.insert("pic".into(), ImageBlob::png(png));
    // One inch wide: 600 ppi.
    let im = ImageObject {
        key: "pic".into(),
        width: 600,
        height: 600,
        xf: Affine::scale(72.0 / 600.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    n.extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0))));
    d.insert(d.default_layer(), 0, n).unwrap();
    let mut settings: PdfSettings =
        serde_json::from_value(serde_json::json!({"compression": {"gray": {"downsample": "bicubic", "ppi": 150}}})).unwrap();
    settings.compression.compress_text = false;
    let out = export_with_report(&d, &PdfOptions { settings, ..Default::default() }).unwrap().bytes;
    let text = String::from_utf8_lossy(&out);
    assert!(text.contains("/Width 150") && !text.contains("/Width 600"), "resampled to 150 ppi");
}

/// The pieces of a colorized image under a mesh warp, placed at different widths, paint one
/// colorized image and its one soft mask, with downsampling off and on.
#[test]
fn a_colorized_warped_image_is_written_once_for_all_its_pieces() {
    for compression in [serde_json::json!({}), serde_json::json!({"gray": {"downsample": "bicubic", "ppi": 150}})] {
        let mut d = Document::new(100.0, 100.0);
        let gray = image::GrayImage::from_fn(600, 600, |x, y| image::Luma([((x + y) % 200) as u8]));
        let mut png = vec![];
        {
            let __dyn: image::DynamicImage = gray.into();
            let (__w, __h) = (__dyn.width(), __dyn.height());
            let (__layout, __sample, __raw) = match __dyn {
                image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLuma16(b) => (
                    craft_image_codecs::ChannelLayout::Gray,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageLumaA16(b) => (
                    craft_image_codecs::ChannelLayout::GrayA,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgb16(b) => (
                    craft_image_codecs::ChannelLayout::Rgb,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgba16(b) => (
                    craft_image_codecs::ChannelLayout::Rgba,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
            };
            let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
            craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
                .map(|__b| png.extend_from_slice(&__b))
        }
        .unwrap();
        d.images.insert("pic".into(), ImageBlob::png(png));
        let im = ImageObject {
            key: "pic".into(),
            width: 600,
            height: 600,
            xf: Affine::scale(72.0 / 600.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im.clone())));
        n.extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0))));
        // 0.5 to 1.5 times as wide from left to right.
        let stretch = |p: craft_geom::Point| craft_geom::Point::new(p.x * (0.5 + p.x / 144.0), p.y);
        let warped = vectorcraft_doc::live::mesh_warp_image(&n, &im, &stretch, 4, false, false);
        d.insert(d.default_layer(), 0, warped).unwrap();
        let settings: PdfSettings = serde_json::from_value(serde_json::json!({ "compression": compression })).unwrap();
        let out = export_with_report(&d, &PdfOptions { settings, ..Default::default() }).unwrap().bytes;
        let found = images(&out);
        assert_eq!(found.len(), 2, "{compression}: the colorized image and its soft mask, not {found:?}");
        assert!(found.contains(&("DeviceRGB".into(), vec![], true)), "{compression}: {found:?}");
    }
}

/// Private colorized-image keys cannot overwrite a different artwork resource.
#[test]
fn separation_private_image_keys_do_not_replace_artwork() {
    let spot = Paint::Solid { color: Color::cmyk(0.0, 1.0, 1.0, 0.0), swatch: Some("Ink".into()), tint: 1.0 };
    for (missing, dangling) in [(false, false), (true, false), (false, true)] {
        let mut d = doc(ColorMode::Cmyk, Some(spot.clone()));
        let original = d.images["pic"].clone();
        let collision = "pic.colorized";
        d.images.insert(collision.into(), original.clone());
        let mut copy = None;
        d.walk(|n| {
            if matches!(n.kind, NodeKind::Image(_)) {
                copy = Some(n.clone());
            }
        });
        let mut copy = copy.unwrap();
        copy.id = d.alloc_id();
        d.insert(d.default_layer(), 1, copy.clone()).unwrap();
        copy.id = d.alloc_id();
        copy.extras_mut().colorize = None;
        let NodeKind::Image(im) = &mut copy.kind else { panic!("image") };
        im.key = collision.into();
        d.insert(d.default_layer(), 2, copy).unwrap();
        if missing {
            d.images.remove("pic");
        }
        if dangling {
            d.images.remove(collision);
        }
        let settings: PrintSettings = serde_json::from_value(serde_json::json!({"output": {"mode": "separations"}})).unwrap();
        let job = plan(&d, &PrintOptions { settings, ..Default::default() }).unwrap();
        let plate = job.plates.last().unwrap();
        let mut keys = vec![];
        plate.walk(|n| {
            if n.extras().colorize.is_some()
                && let NodeKind::Image(im) = &n.kind
            {
                keys.push(im.key.clone());
            }
        });
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0], keys[1], "repeated uses share preserved pixels");
        if missing {
            assert_eq!(keys[0], "pic");
            assert!(!plate.images.contains_key(&keys[0]));
        } else {
            assert_ne!(keys[0], collision);
            assert_eq!(plate.images[&keys[0]], original);
        }
        if dangling {
            assert!(!plate.images.contains_key(collision), "a missing artwork image stays unresolved");
        } else {
            assert_eq!(plate.images[collision].coverage().unwrap().2, [0, 0], "ordinary artwork remains separated");
        }
    }
}

/// Printed separations keep a colorized image's pixels on every plate and separate its color:
/// a spot-colorized image prints on its ink's plate only. An uncolorized image of the same pixels
/// is separated as before.
#[test]
fn separations_print_the_image_on_its_ink_plate() {
    let spot = Paint::Solid { color: Color::cmyk(0.0, 1.0, 1.0, 0.0), swatch: Some("Ink".into()), tint: 1.0 };
    let mut d = doc(ColorMode::Cmyk, Some(spot));
    let im = ImageObject { key: "pic".into(), width: 2, height: 1, xf: Affine::scale(20.0), link: None, placement: Default::default(), pixels: None };
    let plain = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    d.insert(d.default_layer(), 1, plain).unwrap();
    let settings: PrintSettings = serde_json::from_value(serde_json::json!({"output": {"mode": "separations"}})).unwrap();
    let names: Vec<String> = print_inks(&d, &settings).0.into_iter().map(|i| i.name).collect();
    let job = plan(&d, &PrintOptions { settings, ..Default::default() }).unwrap();
    assert_eq!(names.len(), job.plates.len());
    for (name, p) in names.iter().zip(&job.plates) {
        let images: Vec<_> = p.layers[0]
            .children()
            .unwrap()
            .iter()
            .filter_map(|n| match &n.kind {
                NodeKind::Image(im) => Some((p.image_blob(im).and_then(|b| b.coverage()).unwrap().2, n.extras().colorize.as_deref().cloned())),
                _ => None,
            })
            .collect();
        let [(colorized, Some(Paint::Solid { color, .. })), (plain, None)] = images.as_slice() else { panic!("{name}: {images:?}") };
        assert_eq!(colorized, &[255, 0], "{name}: the black pixel still covers");
        let k = if name == "Ink" { 1.0 } else { 0.0 };
        assert_eq!(color, &Color::Gray { k }, "{name}: the color is the plate's coverage");
        // The gray image itself has no spot ink.
        if name == "Ink" {
            assert_eq!(plain, &[0, 0], "{name}: the uncolorized image");
        }
    }
}

/// On printed separations an overprinting colorized image is hidden on the plates its color puts
/// no ink on, so a writer without blending modes (PostScript) keeps the ink below it there; a
/// knocking-out one is drawn on every plate.
#[test]
fn separations_hide_an_overprinting_image_on_plates_without_its_ink() {
    let spot = Paint::Solid { color: Color::cmyk(0.0, 1.0, 1.0, 0.0), swatch: Some("Ink".into()), tint: 1.0 };
    let shown = |overprint: bool, postscript: bool| {
        let mut d = doc(ColorMode::Cmyk, Some(spot.clone()));
        let id = d.layers[0].children().unwrap()[0].id;
        d.node_mut(id).unwrap().extras_mut().colorize_overprint = overprint;
        let settings: PrintSettings = serde_json::from_value(serde_json::json!({"output": {"mode": "separations"}})).unwrap();
        let names: Vec<String> = print_inks(&d, &settings).0.into_iter().map(|i| i.name).collect();
        let job = plan(&d, &PrintOptions { settings, postscript, ..Default::default() }).unwrap();
        names.into_iter().zip(&job.plates).map(|(name, p)| (name, p.layers[0].children().unwrap()[0].visible)).collect::<Vec<_>>()
    };
    for postscript in [true, false] {
        let knocking = shown(false, postscript);
        assert!(knocking.len() > 1 && knocking.iter().all(|(_, v)| *v), "{knocking:?}");
        for (name, visible) in shown(true, postscript) {
            assert_eq!(visible, name == "Ink", "{name}");
        }
    }

    // With a drop shadow of its own the image knocks out on every plate, so the PostScript
    // writer draws it there.
    let mut d = doc(ColorMode::Cmyk, Some(spot));
    let id = d.layers[0].children().unwrap()[0].id;
    let n = d.node_mut(id).unwrap();
    n.extras_mut().colorize_overprint = true;
    n.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({}), visible: true });
    let settings: PrintSettings = serde_json::from_value(serde_json::json!({"output": {"mode": "separations"}})).unwrap();
    let job = plan(&d, &PrintOptions { settings, postscript: true, ..Default::default() }).unwrap();
    for p in &job.plates {
        let image = &p.layers[0].children().unwrap()[0];
        assert!(image.visible && !image.extras().colorize_overprint, "{:?}", image.extras());
    }
}

/// On printed separations an overprinting colorized image with a visible Convert to Shape stroke
/// that knocks out knocks out on every plate, as it does before that stroke becomes a path of its
/// own: it is drawn on the plates its color puts no ink on. With an overprinting stroke it is
/// still hidden there, and with an overprinting white stroke that Discard White Overprint knocks
/// out it is drawn on every plate.
#[test]
fn separations_keep_a_shape_row_knockout_of_an_overprinting_image() {
    fn image(n: &Node) -> Option<&Node> {
        match &n.kind {
            NodeKind::Image(_) => Some(n),
            _ => n.children()?.iter().find_map(|c| image(c)),
        }
    }
    let spot = Paint::Solid { color: Color::cmyk(0.0, 1.0, 1.0, 0.0), swatch: Some("Ink".into()), tint: 1.0 };
    let shown = |overprint: bool, white: bool, postscript: bool| {
        let mut d = doc(ColorMode::Cmyk, Some(spot.clone()));
        d.setup.discard_white_overprint = white;
        let id = d.layers[0].children().unwrap()[0].id;
        let n = d.node_mut(id).unwrap();
        n.extras_mut().colorize_overprint = true;
        let color = if white { Color::cmyk(0.0, 0.0, 0.0, 0.0) } else { Color::cmyk(1.0, 0.0, 0.0, 0.0) };
        let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(color), 0.25);
        stroke.overprint = overprint;
        stroke.effects.push(vectorcraft_doc::Effect { id: "convertToShape.rectangle".into(), params: serde_json::json!({}), visible: true });
        n.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(stroke));
        let settings: PrintSettings = serde_json::from_value(serde_json::json!({"output": {"mode": "separations"}})).unwrap();
        let names: Vec<String> = print_inks(&d, &settings).0.into_iter().map(|i| i.name).collect();
        let job = plan(&d, &PrintOptions { settings, postscript, ..Default::default() }).unwrap();
        names.into_iter().zip(&job.plates).map(|(name, p)| (name, image(&p.layers[0]).expect("the image").visible)).collect::<Vec<_>>()
    };
    for postscript in [true, false] {
        for (overprint, white) in [(false, false), (true, true)] {
            let knocking = shown(overprint, white, postscript);
            assert!(knocking.len() > 1 && knocking.iter().all(|(_, v)| *v), "postscript {postscript}, white {white}: {knocking:?}");
        }
        for (name, visible) in shown(true, false, postscript) {
            assert_eq!(visible, name == "Ink", "postscript {postscript}: {name}");
        }
    }
}

/// With Discard White Overprint on, an overprinting colorized image in a tint of a spot ink whose
/// color is white still overprints, in the PDF and on printed separations: it prints as that ink,
/// not as paper white.
#[test]
fn a_white_spot_ink_image_overprints_with_discard_white_overprint() {
    let white = Color::cmyk(0.0, 0.0, 0.0, 0.0);
    let spot = Paint::Solid { color: white, swatch: Some("White Ink".into()), tint: 0.5 };
    let mut d = doc(ColorMode::Cmyk, Some(spot));
    d.swatches.push(Swatch { name: "White Ink".into(), paint: Paint::solid(white), global: true, spot: true });
    d.setup.discard_white_overprint = true;
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().extras_mut().colorize_overprint = true;
    let out = pdf(&d);
    assert!(String::from_utf8_lossy(&out).contains("/OP true/op true"), "the image overprints");
    assert!(images(&out).contains(&("DeviceN".into(), vec!["White Ink".into()], true)), "{:?}", images(&out));

    let settings: PrintSettings = serde_json::from_value(serde_json::json!({"output": {"mode": "separations"}})).unwrap();
    let names: Vec<String> = print_inks(&d, &settings).0.into_iter().map(|i| i.name).collect();
    for postscript in [true, false] {
        let job = plan(&d, &PrintOptions { settings: settings.clone(), postscript, ..Default::default() }).unwrap();
        for (name, p) in names.iter().zip(&job.plates) {
            assert_eq!(p.layers[0].children().unwrap()[0].visible, name == "White Ink", "{name}");
        }
    }
    // Printed as process inks, the white ink is paper white: the image knocks out on every plate.
    let converted = serde_json::json!({"output": {"mode": "separations", "inks": [{"name": "White Ink", "convertToProcess": true}]}});
    let settings: PrintSettings = serde_json::from_value(converted).unwrap();
    for postscript in [true, false] {
        let job = plan(&d, &PrintOptions { settings: settings.clone(), postscript, ..Default::default() }).unwrap();
        assert!(!job.plates.is_empty());
        for p in &job.plates {
            assert!(p.layers[0].children().unwrap()[0].visible, "a converted white ink knocks out");
        }
    }
}

/// An overprinting colorized image whose pixels don't take its color (a color preview of its
/// file) is separated as those pixels on every plate, so it is not hidden on the plates its
/// color puts no ink on.
#[test]
fn separations_show_an_overprinting_image_whose_pixels_refuse_its_color() {
    let spot = Paint::Solid { color: Color::cmyk(0.0, 1.0, 1.0, 0.0), swatch: Some("Ink".into()), tint: 1.0 };
    for postscript in [true, false] {
        let mut d = doc(ColorMode::Cmyk, Some(spot.clone()));
        let preview = Arc::new(vectorcraft_doc::links::missing_placeholder().unwrap());
        d.images.insert(
            "pic".into(),
            ImageBlob { mime: "image/png".into(), bytes: preview.clone(), proxy: Some(preview), file_font: Default::default() },
        );
        let id = d.layers[0].children().unwrap()[0].id;
        d.node_mut(id).unwrap().extras_mut().colorize_overprint = true;
        let settings: PrintSettings = serde_json::from_value(serde_json::json!({"output": {"mode": "separations"}})).unwrap();
        let job = plan(&d, &PrintOptions { settings, postscript, ..Default::default() }).unwrap();
        assert!(job.plates.len() > 1);
        for p in &job.plates {
            let n = &p.layers[0].children().unwrap()[0];
            assert!(n.visible, "postscript {postscript}: the pixels print on every plate");
            assert!(n.extras().colorize.is_none() && !n.extras().colorize_overprint, "postscript {postscript}: {:?}", n.extras());
        }
    }
}

/// Printed separations separate a colorized image with a color mask as it shows: the pixels the
/// mask hides print on no plate.
#[test]
fn separations_print_a_color_masked_image_as_it_shows() {
    let spot = Paint::Solid { color: Color::cmyk(0.0, 1.0, 1.0, 0.0), swatch: Some("Ink".into()), tint: 1.0 };
    let mut d = doc(ColorMode::Cmyk, Some(spot));
    // The black pixel hidden.
    let img =
        craft_image_codecs::Image::from_raw(2, 1, craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, vec![0, 0, 255, 255])
            .unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    d.images.insert("shown".into(), ImageBlob::png(png));
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().extras_mut().color_mask = Some(Box::new(vectorcraft_doc::color_mask::ColorMask {
        key: "shown".into(),
        from: "pic".into(),
        background: vectorcraft_doc::color_mask::MaskBackground::Colors,
        colors: vec![[0, 0, 0]],
        picked: vec![],
        contiguous: false,
        measure: vectorcraft_doc::color_mask::MaskMatch::Distance,
        tolerance: 0.0,
        softness: 0.0,
    }));
    let settings: PrintSettings = serde_json::from_value(serde_json::json!({"output": {"mode": "separations"}})).unwrap();
    let job = plan(&d, &PrintOptions { settings, ..Default::default() }).unwrap();
    assert!(!job.plates.is_empty());
    for p in &job.plates {
        let n = &p.layers[0].children().unwrap()[0];
        let NodeKind::Image(im) = &n.kind else { panic!("an image") };
        assert_eq!(p.image_blob(im).and_then(|b| b.coverage()).unwrap().2, [0, 0], "the hidden black pixel prints on no plate");
    }
}

/// A colorized image with a color mask keeps its colorize paint on the plates when its masked
/// pixels take it, as on the canvas, though its own pixels are a preview that doesn't.
#[test]
fn separations_colorize_masked_pixels_whose_own_pixels_are_a_preview() {
    let spot = Paint::Solid { color: Color::cmyk(0.0, 1.0, 1.0, 0.0), swatch: Some("Ink".into()), tint: 1.0 };
    let mut d = doc(ColorMode::Cmyk, Some(spot));
    let preview = Arc::new(vectorcraft_doc::links::missing_placeholder().unwrap());
    d.images
        .insert("pic".into(), ImageBlob { mime: "image/png".into(), bytes: preview.clone(), proxy: Some(preview), file_font: Default::default() });
    let img =
        craft_image_codecs::Image::from_raw(2, 1, craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, vec![0, 0, 255, 255])
            .unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    d.images.insert("shown".into(), ImageBlob::png(png));
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().extras_mut().color_mask = Some(Box::new(vectorcraft_doc::color_mask::ColorMask {
        key: "shown".into(),
        from: "pic".into(),
        background: vectorcraft_doc::color_mask::MaskBackground::Colors,
        colors: vec![[0, 0, 0]],
        picked: vec![],
        contiguous: false,
        measure: vectorcraft_doc::color_mask::MaskMatch::Distance,
        tolerance: 0.0,
        softness: 0.0,
    }));
    let settings: PrintSettings = serde_json::from_value(serde_json::json!({"output": {"mode": "separations"}})).unwrap();
    let job = plan(&d, &PrintOptions { settings, ..Default::default() }).unwrap();
    assert!(!job.plates.is_empty());
    for p in &job.plates {
        let n = &p.layers[0].children().unwrap()[0];
        let NodeKind::Image(im) = &n.kind else { panic!("an image") };
        assert!(n.extras().colorize.is_some(), "the masked pixels take the colorize paint");
        assert_eq!(p.image_blob(im).and_then(|b| b.coverage()).unwrap().2, [0, 0], "separated as the masked pixels");
    }
}

/// A linked image showing the missing-link placeholder is written in the placeholder's own colors
/// though it keeps a colorize paint for its file, and printed separations separate it as an
/// uncolorized image.
#[test]
fn a_colorized_missing_link_placeholder_is_written_in_its_own_colors() {
    let placeholder = || {
        let mut d = doc(ColorMode::Cmyk, None);
        let bytes = Arc::new(vectorcraft_doc::links::missing_placeholder().unwrap());
        d.images
            .insert("pic".into(), ImageBlob { mime: "image/png".into(), bytes: bytes.clone(), proxy: Some(bytes), file_font: Default::default() });
        d
    };
    let plain = placeholder();
    let mut d = placeholder();
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().extras_mut().colorize = Some(Box::new(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))));
    let (colorized, uncolorized) = (images(&pdf(&d)), images(&pdf(&plain)));
    assert!(!colorized.is_empty());
    assert_eq!(colorized, uncolorized, "the placeholder as it is, without a soft mask from its coverage");
    let settings: PrintSettings = serde_json::from_value(serde_json::json!({"output": {"mode": "separations"}})).unwrap();
    let job = plan(&d, &PrintOptions { settings, ..Default::default() }).unwrap();
    assert!(!job.plates.is_empty());
    for p in &job.plates {
        let n = &p.layers[0].children().unwrap()[0];
        let NodeKind::Image(im) = &n.kind else { panic!("the image") };
        assert_eq!((im.key.as_str(), n.extras().colorize.is_none()), ("pic", true), "separated as the image it shows");
    }
}

/// A `w` × `h` gray PNG of `px`.
fn gray_png(w: u32, h: u32, px: Vec<u8>) -> Vec<u8> {
    let img = craft_image_codecs::Image::from_raw(w, h, craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, px).unwrap();
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap()
}

/// Whether each image XObject of `pdf`, soft masks too, has /Interpolate true.
fn interpolated(pdf: &[u8]) -> Vec<bool> {
    let file = Pdf::new(Arc::new(pdf.to_vec())).unwrap();
    file.objects()
        .into_iter()
        .filter_map(|o| match o {
            Object::Stream(s) if s.dict().get::<Name<'_>>(b"Subtype").is_some_and(|n| n.as_ref() == b"Image") => {
                Some(s.dict().get::<bool>(b"Interpolate") == Some(true))
            }
            _ => None,
        })
        .collect()
}

/// A colorized image whose pixels are black or white (a 1-bit image mask, as both importers open
/// one) is written without /Interpolate, its soft mask too: a RIP that smooths the mask greys its
/// edges, and the same mask drawn below in another ink shows there. A grayscale image keeps it.
#[test]
fn a_black_and_white_colorized_image_asks_viewers_not_to_smooth_it() {
    let red = Paint::Solid { color: Color::cmyk(0.0, 1.0, 1.0, 0.0), swatch: Some("Ink".into()), tint: 1.0 };
    for (pixels, smooth) in [(vec![0, 255], false), (vec![0, 128], true)] {
        let mut d = doc(ColorMode::Cmyk, Some(red.clone()));
        d.images.insert("pic".into(), ImageBlob::png(gray_png(2, 1, pixels.clone())));
        let found = interpolated(&pdf(&d));
        assert_eq!(found, [smooth, smooth], "{pixels:?}: the image and its soft mask");
    }
}

/// A preserved overprinting stencil becomes opaque during Flatten Transparency. It writes the
/// same binary ink coverage as the original mask and asks PDF viewers not to smooth it, including
/// PDF print jobs. An ordinary opaque Separation image retains its interpolation policy.
#[test]
fn a_flattened_overprinting_stencil_writes_hard_binary_ink_samples() {
    let ink = Paint::Solid { color: Color::cmyk(0.0, 1.0, 1.0, 0.0), swatch: Some("Ink".into()), tint: 1.0 };
    let mut d = doc(ColorMode::Cmyk, Some(ink));
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().extras_mut().colorize_overprint = true;
    let written =
        |d: &Document| [pdf(d), crate::print::print(d, &PrintOptions { created: Some(1_700_000_000), ..Default::default() }).unwrap().bytes];
    let originals = written(&d);
    {
        let mut e = d.node_mut(id).unwrap().extras_mut();
        (e.colorize_opaque, e.colorize_clear_on_screen) = (true, true);
    }
    for (original, flattened) in originals.into_iter().zip(written(&d)) {
        assert_eq!(interpolated(&original), [false, false], "the source mask has hard coverage");
        assert_eq!(image_samples(&flattened), [("DeviceN".into(), vec![255, 0])], "the opaque image keeps the source ink coverage");
        assert_eq!(interpolated(&flattened), [false], "the opaque image's binary samples stay hard");
    }

    // One resource may be used by a preserved stencil and an ordinary opaque image. Either
    // order must retain both interpolation choices in the image cache.
    for marker_first in [false, true] {
        let mut pair = d.clone();
        pair.node_mut(id).unwrap().extras_mut().colorize_clear_on_screen = marker_first;
        let mut second = pair.node(id).unwrap().clone();
        second.id = pair.alloc_id();
        second.extras_mut().colorize_clear_on_screen = !marker_first;
        let NodeKind::Image(im) = &mut second.kind else { panic!("the image") };
        im.xf = Affine::translate((1.0, 0.0)) * im.xf;
        pair.insert(Some(pair.layers[0].id), 1, second).unwrap();
        let mut flags = interpolated(&pdf(&pair));
        flags.sort_unstable();
        assert_eq!(flags, [false, true], "marker first {marker_first}: the two image policies are distinct");
    }
}

/// The marker does not make grayscale or an alpha-bearing replacement image a binary stencil.
#[test]
fn a_flattened_stencil_with_nonbinary_or_translucent_samples_writes_interpolation() {
    let ink = Paint::Solid { color: Color::cmyk(0.0, 1.0, 1.0, 0.0), swatch: Some("Ink".into()), tint: 1.0 };
    let mut alpha = vec![];
    image::GrayAlphaImage::from_raw(2, 1, vec![0, 255, 255, 96])
        .unwrap()
        .write_to(&mut std::io::Cursor::new(&mut alpha), image::ImageFormat::Png)
        .unwrap();
    for bytes in [gray_png(2, 1, vec![0, 128]), alpha] {
        let mut d = doc(ColorMode::Cmyk, Some(ink.clone()));
        d.images.insert("pic".into(), ImageBlob::png(bytes));
        let id = d.layers[0].children().unwrap()[0].id;
        {
            let mut e = d.node_mut(id).unwrap().extras_mut();
            (e.colorize_opaque, e.colorize_overprint, e.colorize_clear_on_screen) = (true, true, true);
        }
        let flags = interpolated(&pdf(&d));
        assert!(!flags.is_empty() && flags.iter().all(|smooth| *smooth), "fractional coverage is still smoothed: {flags:?}");
    }
}

/// A pixelated colorized image (an envelope's with Anti-Alias off) is written without
/// /Interpolate, as an uncolorized one is. (Its pixels are gray: a black-and-white one never is.)
#[test]
fn a_pixelated_colorized_image_asks_viewers_not_to_smooth_it() {
    for pixelated in [false, true] {
        let mut d = doc(ColorMode::Cmyk, Some(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))));
        d.images.insert("pic".into(), ImageBlob::png(gray_png(2, 1, vec![0, 128])));
        let id = d.layers[0].children().unwrap()[0].id;
        d.node_mut(id).unwrap().extras_mut().pixelated = pixelated;
        let out = pdf(&d);
        assert_eq!(images(&out), [("DeviceGray".into(), vec![], false), ("DeviceCMYK".into(), vec![], true)], "pixelated: {pixelated}");
        assert_eq!(String::from_utf8_lossy(&out).contains("/Interpolate"), !pixelated, "pixelated: {pixelated}");
    }
}

/// Ink options naming no ink give one warning, its lists cut short, however many there are.
#[test]
fn ink_options_naming_no_ink_give_one_short_warning() {
    let d = doc(ColorMode::Cmyk, None);
    let inks: Vec<serde_json::Value> = (0..10_000).map(|i| serde_json::json!({"name": format!("Missing {i}")})).collect();
    let settings: PrintSettings = serde_json::from_value(serde_json::json!({"output": {"mode": "separations", "inks": inks}})).unwrap();
    let (list, warnings) = print_inks(&d, &settings);
    assert!(list.iter().any(|i| i.name == "Cyan"));
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("`Missing 0`") && warnings[0].contains("and 9990 more") && warnings[0].len() < 500, "{}", warnings[0]);
}

/// The warning about ink options naming no ink cuts the list of those names and the list of inks each on its own.
#[test]
fn each_list_of_the_unknown_ink_warning_is_cut_on_its_own() {
    // The document has the four process inks, `Ink` and the spots added here.
    let paint = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
    for (unknown, spots) in [(1, 0), (12, 0), (1, 8), (12, 8)] {
        let mut d = doc(ColorMode::Cmyk, None);
        d.swatches.extend((0..spots).map(|i| Swatch { name: format!("Spot {i}"), paint: paint.clone(), global: true, spot: true }));
        let inks: Vec<_> = (0..unknown).map(|i| serde_json::json!({"name": format!("Missing {i}")})).collect();
        let settings: PrintSettings = serde_json::from_value(serde_json::json!({"output": {"mode": "separations", "inks": inks}})).unwrap();
        let (_, warnings) = print_inks(&d, &settings);
        let [warning] = warnings.as_slice() else { panic!("one warning: {warnings:?}") };
        let (names, inks) = warning.split_once(" to print (inks: ").unwrap_or_else(|| panic!("{warning}"));
        assert!(names.starts_with("there is no ink named `Missing 0`") && inks.starts_with("`Cyan`, "), "{warning}");
        assert_eq!(names.ends_with(" and 2 more"), unknown == 12, "{warning}");
        assert_eq!(inks.ends_with(" and others)"), spots == 8, "{warning}");
    }
}

/// An 8 × 1 image mask whose 0 bits (columns 2 to 5) are painted.
const MASK: &str = "<< /Type /XObject /Subtype /Image /Width 8 /Height 1 /ImageMask true /BitsPerComponent 1 /Filter /ASCIIHexDecode /Length 3 >>\nstream\nC3>\nendstream";

/// A page drawing [`MASK`] (`/Im1`) with `content`, with a spot ink `SpotRed` as `/CS0`.
fn mask_page(content: &str) -> Vec<u8> {
    let spot = "[/Separation /SpotRed /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 1 0] /N 1 >>]";
    let resources = format!("/ColorSpace << /CS0 {spot} >> /XObject << /Im1 {} 0 R >>", first_extra(1));
    pdf_with(&[PdfPage { resources, ..PdfPage::new(200.0, 100.0, content) }], &[MASK], None)
}

/// The imported images, in paint order: their colorize paint and gray pixels.
fn imported_images(d: &Document) -> Vec<(Option<Paint>, Vec<u8>)> {
    let mut out = vec![];
    for l in &d.layers {
        l.walk(&mut |n| {
            if let NodeKind::Image(im) = &n.kind {
                let blob = d.images.get(&im.key).unwrap();
                let gray = craft_image_codecs::decode(&blob.bytes)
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
                    .unwrap();
                assert_eq!(gray.color(), image::ColorType::L8, "a grayscale image");
                out.push((n.extras().colorize.as_deref().cloned(), gray.into_luma8().into_raw()));
            }
        });
    }
    out
}

/// What the mask paints is black, the rest white; a spot color keeps its swatch and tint.
#[test]
fn an_image_mask_opens_colorized_by_its_spot_color() {
    let d = crate::import(&mask_page("/CS0 cs 0.5 scn q 80 0 0 10 10 50 cm /Im1 Do Q")).unwrap();
    let images = imported_images(&d);
    assert_eq!(images.len(), 1);
    let (paint, gray) = &images[0];
    assert_eq!(gray, &[255, 255, 0, 0, 0, 0, 255, 255]);
    let Some(Paint::Solid { swatch, tint, .. }) = paint else { panic!("colorized: {paint:?}") };
    assert_eq!((swatch.as_deref(), *tint), (Some("SpotRed"), 0.5));
    assert!(d.swatch("SpotRed").is_some_and(|s| s.spot), "a spot swatch");
}

/// A mask drawn twice keeps each color it is painted with, over the same pixels.
#[test]
fn an_image_mask_drawn_in_two_colors_keeps_both() {
    let d = crate::import(&mask_page("1 0 0 rg q 80 0 0 10 10 20 cm /Im1 Do Q 0 0 1 rg q 80 0 0 10 10 60 cm /Im1 Do Q")).unwrap();
    let images = imported_images(&d);
    let hex: Vec<_> = images.iter().map(|(p, _)| p.as_ref().and_then(Paint::color).map(|c| c.to_hex())).collect();
    assert_eq!(hex, [Some("#ff0000".to_string()), Some("#0000ff".to_string())]);
    assert_eq!(images[0].1, images[1].1);
}

/// An uncolored tiling pattern whose cell draws a mask, filled in red and then in blue, gives a
/// pattern for each color: the readings of its cell differ by the mask's color.
#[test]
fn an_uncolored_pattern_drawing_an_image_mask_keeps_each_color() {
    let (mask, pattern) = (first_extra(1), first_extra(1) + 1);
    let resources = format!("/ColorSpace << /CS1 [/Pattern /DeviceRGB] >> /Pattern << /P0 {pattern} 0 R >>");
    let cell = format!(
        "<< /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << /XObject << /Im1 {mask} 0 R >> >> /Length 28 >>\nstream\nq 10 0 0 10 0 0 cm /Im1 Do Q\nendstream"
    );
    let content = "/CS1 cs 1 0 0 /P0 scn 0 0 100 40 re f 0 0 1 /P0 scn 0 50 100 40 re f";
    let d = crate::import(&pdf_with(&[PdfPage { resources, ..PdfPage::new(100.0, 100.0, content) }], &[MASK, &cell], None)).unwrap();
    let mut colors = vec![];
    for l in &d.layers {
        l.walk(&mut |n| {
            for item in &n.appearance.items {
                let Paint::Pattern { pattern, .. } = item.paint() else { continue };
                let mut hex = vec![];
                for a in &d.pattern(pattern).unwrap().art {
                    a.walk(&mut |c| hex.extend(c.extras().colorize.as_deref().and_then(Paint::color).map(|c| c.to_hex())));
                }
                colors.push(hex);
            }
        });
    }
    assert_eq!(colors, [["#ff0000"], ["#0000ff"]]);
}

const SPOT_RED: &str = "[/Separation /SpotRed /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 1 0] /N 1 >>]";

/// A page drawing a `w` × 1 image in color space `space` (`bpc` bits a sample, more dictionary
/// entries `more`, samples `hex`), then the `extra` objects after it.
fn separation_page(space: &str, w: u32, bpc: u8, more: &str, hex: &str, extra: &[&str]) -> Document {
    separation_report(space, w, bpc, more, hex, extra, "q 80 0 0 10 10 50 cm /Im1 Do Q").document
}

/// [`separation_page`] drawn with `content`, with the import's report. `more` may name filters
/// after ASCIIHex (`/Filter [/ASCIIHexDecode …]`).
fn separation_report(space: &str, w: u32, bpc: u8, more: &str, hex: &str, extra: &[&str], content: &str) -> ImportReport {
    let filter = if more.contains("/Filter") { "" } else { "/Filter /ASCIIHexDecode" };
    let image = format!(
        "<< /Type /XObject /Subtype /Image /Width {w} /Height 1 /ColorSpace {space} /BitsPerComponent {bpc} {more} {filter} /Length {} >>\nstream\n{hex}>\nendstream",
        hex.len() + 1
    );
    let resources = format!("/XObject << /Im1 {} 0 R >>", first_extra(1));
    let mut objects = vec![image.as_str()];
    objects.extend_from_slice(extra);
    let pdf = pdf_with(&[PdfPage { resources, ..PdfPage::new(100.0, 100.0, content) }], &objects, None);
    import_with_report(&pdf, &ImportOptions::default()).unwrap()
}

/// An image in a spot ink's Separation space opens as a grayscale image of its tints, colorized by
/// the ink's spot swatch at 100 %.
#[test]
fn a_separation_image_opens_colorized_by_its_ink() {
    let d = separation_page(SPOT_RED, 4, 8, "", "0055AAFF", &[]);
    let images = imported_images(&d);
    assert_eq!(images.len(), 1);
    let (paint, gray) = &images[0];
    assert_eq!(gray, &[255, 170, 85, 0], "the tints 0, 1/3, 2/3 and 1");
    let Some(Paint::Solid { swatch, tint, .. }) = paint else { panic!("colorized: {paint:?}") };
    assert_eq!((swatch.as_deref(), *tint), (Some("SpotRed"), 1.0));
    assert!(d.swatch("SpotRed").is_some_and(|s| s.spot), "a spot swatch");
}

/// Samples of 1, 4 and 16 bits are unpacked, and the Decode array applied.
#[test]
fn a_separation_image_reads_its_samples_and_decode_array() {
    for (bpc, w, more, hex, want) in [
        (1, 8, "/Decode [1 0]", "C3", vec![255, 255, 0, 0, 0, 0, 255, 255]),
        (4, 3, "", "0F80", vec![255, 0, 119]),
        (16, 2, "", "0000FFFF", vec![255, 0]),
    ] {
        let d = separation_page(SPOT_RED, w, bpc, more, hex, &[]);
        let images = imported_images(&d);
        assert_eq!(images.len(), 1, "{bpc} bits");
        assert_eq!(images[0].1, want, "{bpc} bits");
        assert!(images[0].0.is_some(), "{bpc} bits: colorized");
    }
}

/// A Separation of a process plate colorizes in that plate's CMYK color; the ink `None`, which
/// paints nothing, is left to the interpreter.
#[test]
fn a_separation_image_of_a_process_plate_or_of_no_ink() {
    let black = "[/Separation /Black /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>]";
    let d = separation_page(black, 2, 8, "", "00FF", &[]);
    let images = imported_images(&d);
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].0, Some(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0))));
    assert!(d.swatches.iter().all(|s| !s.spot), "no spot swatch for a process plate");
    let none = "[/Separation /None /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 1 0] /N 1 >>]";
    let d = separation_page(none, 2, 8, "", "00FF", &[]);
    let mut colorized = vec![];
    for l in &d.layers {
        l.walk(&mut |n| {
            if matches!(n.kind, NodeKind::Image(_)) {
                colorized.push(n.extras().colorize.is_some());
            }
        });
    }
    assert!(colorized.iter().all(|c| !c), "{colorized:?}");
}

/// A Separation image's soft mask becomes its opacity mask.
#[test]
fn a_separation_image_keeps_its_soft_mask() {
    let smask = "<< /Type /XObject /Subtype /Image /Width 4 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 9 >>\nstream\nFF00FF00>\nendstream";
    let d = separation_page(SPOT_RED, 4, 8, &format!("/SMask {} 0 R", first_extra(1) + 1), "0055AAFF", &[smask]);
    let mut found = vec![];
    for l in &d.layers {
        l.walk(&mut |n| {
            if matches!(n.kind, NodeKind::Image(_)) && n.extras().colorize.is_some() {
                found.push(n.extras().mask.is_some());
            }
        });
    }
    assert_eq!(found, [true]);
}

/// Each colorized image of `d`, in paint order: whether it is opaque.
fn opaque_images(d: &Document) -> Vec<bool> {
    let mut found = vec![];
    for l in &d.layers {
        l.walk(&mut |n| {
            if matches!(n.kind, NodeKind::Image(_)) && n.extras().colorize.is_some() {
                found.push(n.colorize_opaque());
            }
        });
    }
    found
}

/// Each image XObject of `pdf` that is not a soft mask or an image mask: its color space's name and
/// its decoded samples.
fn image_samples(pdf: &[u8]) -> Vec<(String, Vec<u8>)> {
    let file = Pdf::new(Arc::new(pdf.to_vec())).unwrap();
    let mut masks = vec![];
    let mut out = vec![];
    for o in file.objects() {
        let Object::Stream(s) = o else { continue };
        let d = s.dict();
        if d.get::<Name<'_>>(b"Subtype").is_none_or(|n| n.as_ref() != b"Image") || d.get::<bool>(b"ImageMask") == Some(true) {
            continue;
        }
        if let Some(m) = d.get::<Stream<'_>>(b"SMask") {
            masks.push(m.decoded().unwrap().into_owned());
        }
        let space = match (d.get::<Name<'_>>(b"ColorSpace"), d.get::<Array<'_>>(b"ColorSpace")) {
            (Some(n), _) => n.as_str().to_string(),
            (_, Some(a)) => a.flex_iter().next::<Name<'_>>().unwrap().as_str().to_string(),
            _ => continue,
        };
        out.push((space, s.decoded().unwrap().into_owned()));
    }
    // A soft mask is an image too; it is left out by its samples.
    out.retain(|(space, data)| !(space == "DeviceGray" && masks.contains(data)));
    out
}

/// A Separation image is opaque: a sample of tint 0 paints paper white over what is below
/// (ISO 32000-1 §8.9), so it opens as an opaque colorized image. An image mask paints nothing
/// where it is clear, so it does not.
#[test]
fn a_separation_image_opens_opaque_and_an_image_mask_does_not() {
    assert_eq!(opaque_images(&separation_page(SPOT_RED, 4, 8, "", "0055AAFF", &[])), [true]);
    assert_eq!(opaque_images(&crate::import(&mask_page("/CS0 cs 1 scn q 80 0 0 10 10 50 cm /Im1 Do Q")).unwrap()), [false]);
}

/// An image in one ink keeps its tints as its samples, with no soft mask, when it is written
/// again: in its spot ink, and in the black plate of CMYK for the process Black (#11396).
#[test]
fn a_separation_image_is_written_with_its_tints_and_no_soft_mask() {
    let black = "[/Separation /Black /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>]";
    // Stripes of 25, 50, 75 and 100 %.
    for (space, want) in [
        (SPOT_RED, ("DeviceN".to_string(), vec![0x40, 0x80, 0xBF, 0xFF])),
        (black, ("DeviceCMYK".to_string(), [0x40, 0x80, 0xBF, 0xFF].iter().flat_map(|&k| [0, 0, 0, k]).collect())),
    ] {
        let d = separation_page(space, 4, 8, "", "4080BFFF", &[]);
        let out = pdf(&d);
        assert!(images(&out).iter().all(|(_, _, smask)| !smask), "{space}: {:?}", images(&out));
        assert_eq!(image_samples(&out), [want], "{space}");
    }
}

/// An opaque colorized image goes from paper to its color as its pixels darken: no ink for a
/// white pixel in CMYK, white in RGB, and no soft mask in either.
#[test]
fn an_opaque_colorized_image_writes_paper_for_its_white_pixels() {
    for (mode, color, want) in [
        (ColorMode::Cmyk, Color::cmyk(1.0, 0.0, 0.0, 0.0), ("DeviceCMYK", vec![255, 0, 0, 0, 0, 0, 0, 0])),
        (ColorMode::Rgb, Color::rgb(1.0, 0.0, 0.0), ("DeviceRGB", vec![255, 0, 0, 255, 255, 255])),
    ] {
        let mut d = doc(mode, Some(Paint::solid(color)));
        let Some(id) = d.layers[0].children().and_then(|c| c.first()).map(|n| n.id) else { panic!("the image") };
        d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
        let out = pdf(&d);
        assert_eq!(images(&out), [(want.0.to_string(), vec![], false)], "{mode:?}");
        assert_eq!(image_samples(&out), [(want.0.to_string(), want.1)], "{mode:?}");
    }
}

/// Rich black in an sRGB print job leaves the pixels of a colorized image alone, as it does other
/// images: its full black would be darker than the tints beside it.
#[test]
fn rich_black_leaves_a_colorized_image_in_an_srgb_print_alone() {
    let mut d = doc(ColorMode::Cmyk, Some(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0))));
    let Some(id) = d.layers[0].children().and_then(|c| c.first()).map(|n| n.id) else { panic!("the image") };
    for opaque in [false, true] {
        d.node_mut(id).unwrap().extras_mut().colorize_opaque = opaque;
        let samples = |rich_black| {
            let opts = PrintOptions { colors: DocumentColors::Srgb, rich_black, created: Some(0), ..Default::default() };
            image_samples(&print(&d, &opts).unwrap().bytes)
        };
        let plain = samples(false);
        assert!(plain.len() == 1 && plain[0].0 == "DeviceRGB" && plain[0].1[0] > 10, "the profile's black: {plain:?}");
        assert_eq!(samples(true), plain, "opaque: {opaque}");
    }
}

/// The pixels of a colorized image in an sRGB print are the converted color itself: a working RGB
/// space other than sRGB doesn't change them.
#[test]
fn a_colorized_image_in_an_srgb_print_is_converted_once() {
    use vectorcraft_color::cms::{self, Cms, ColorSettings};
    let mut d = doc(ColorMode::Cmyk, Some(Paint::solid(Color::cmyk(0.0, 0.6, 0.8, 0.1))));
    let Some(id) = d.layers[0].children().and_then(|c| c.first()).map(|n| n.id) else { panic!("the image") };
    let wide = Arc::new(Cms::new(&ColorSettings { rgb: cms::PROPHOTO_RGB.into(), ..Default::default() }).unwrap());
    let narrow = Arc::new(Cms::new(&ColorSettings { rgb: cms::SRGB.into(), ..Default::default() }).unwrap());
    for opaque in [false, true] {
        d.node_mut(id).unwrap().extras_mut().colorize_opaque = opaque;
        let samples = |space: &Arc<Cms>| {
            let opts = PrintOptions { colors: DocumentColors::Srgb, created: Some(0), ..Default::default() };
            image_samples(&cms::with_active(space.clone(), || print(&d, &opts)).unwrap().bytes)
        };
        let want = samples(&narrow);
        assert!(want.len() == 1 && want[0].0 == "DeviceRGB", "{want:?}");
        assert_eq!(samples(&wide), want, "opaque: {opaque}");
    }
}

/// A colorized image on the page prints as black ink, and the same one in an opacity mask stays the
/// black that hides.
#[test]
fn a_colorized_image_in_an_opacity_mask_keeps_its_own_color_in_print() {
    let mut d = doc(ColorMode::Cmyk, Some(Paint::solid(Color::gray(1.0))));
    let art = Node::clone(&d.layers[0].children().unwrap()[0]);
    let magenta = vectorcraft_doc::Appearance::basic(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), Paint::None, 0.0);
    let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 40.0, 20.0));
    let masked = Node::path(d.alloc_id(), square, magenta).with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(art, false))));
    d.insert(d.default_layer(), 1, masked).unwrap();
    let opts = PrintOptions { colors: DocumentColors::Srgb, created: Some(0), ..Default::default() };
    let samples: Vec<Vec<u8>> = image_samples(&print(&d, &opts).unwrap().bytes).into_iter().map(|(_, s)| s).collect();
    let black = |s: &Vec<u8>| s.iter().all(|&v| v == 0);
    assert!(samples.len() == 2 && samples.iter().any(black) && !samples.iter().all(black), "{samples:?}");
}

/// An opaque colorized image whose own pixels have alpha (a color mask's, say) keeps that alpha as
/// its soft mask: a clear white pixel stays clear instead of painting paper.
#[test]
fn an_opaque_colorized_image_keeps_the_alpha_of_its_own_pixels() {
    let mut d = doc(ColorMode::Cmyk, Some(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))));
    let mut png = vec![];
    image::GrayAlphaImage::from_raw(2, 1, vec![0, 255, 255, 0])
        .unwrap()
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    d.images.insert("pic".into(), ImageBlob::png(png));
    let Some(id) = d.layers[0].children().and_then(|c| c.first()).map(|n| n.id) else { panic!("the image") };
    d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
    let out = pdf(&d);
    assert_eq!(images(&out), [("DeviceGray".into(), vec![], false), ("DeviceCMYK".into(), vec![], true)]);
    assert_eq!(image_samples(&out), [("DeviceCMYK".to_string(), vec![255, 0, 0, 0, 0, 0, 0, 0])]);
    let file = Pdf::new(Arc::new(out)).unwrap();
    let masks: Vec<Vec<u8>> = file
        .objects()
        .into_iter()
        .filter_map(|o| match o {
            Object::Stream(s) => s.dict().get::<Stream<'_>>(b"SMask").map(|m| m.decoded().unwrap().into_owned()),
            _ => None,
        })
        .collect();
    assert_eq!(masks, [vec![255, 0]], "the soft mask is the pixels' alpha");
}

/// The same Separation image drawn twice is colorized twice, over the same pixels.
#[test]
fn a_separation_image_drawn_twice_is_colorized_twice() {
    let d = separation_report(SPOT_RED, 4, 8, "", "0055AAFF", &[], "q 80 0 0 10 10 20 cm /Im1 Do Q q 80 0 0 10 10 60 cm /Im1 Do Q").document;
    let images = imported_images(&d);
    assert_eq!(images.len(), 2);
    assert_eq!(images[0], images[1]);
    assert!(images[0].0.is_some(), "colorized");
}

/// A one-component JPEG in a Separation space is read through its decoder.
#[test]
fn a_separation_jpeg_opens_colorized_by_its_ink() {
    let img = craft_image_codecs::Image::from_u8(8, 1, craft_image_codecs::ChannelLayout::Gray, vec![0, 0, 255, 255, 0, 0, 255, 255]).unwrap();
    let opts = craft_image_codecs::EncodeOptions { jpeg_quality: 100, embed_icc: false, embed_metadata: false, ..Default::default() };
    let jpeg = craft_image_codecs::encode(&img, craft_image_codecs::Format::Jpeg, &opts).unwrap();
    let hex: String = jpeg.iter().map(|b| format!("{b:02X}")).collect();
    let d = separation_page(SPOT_RED, 8, 8, "/Filter [/ASCIIHexDecode /DCTDecode]", &hex, &[]);
    let images = imported_images(&d);
    assert_eq!(images.len(), 1);
    assert!(images[0].0.is_some(), "colorized");
    // Sample 0 lays no ink (white), 255 lays it all (black); JPEG blurs the edges a little.
    let gray = &images[0].1;
    assert!(gray[0] > 200 && gray[2] < 55 && gray[4] > 200 && gray[6] < 55, "{gray:?}");
}

/// A Separation image whose tints can't be read (its data cut short) opens in RGB each time it is
/// drawn, with one warning and no swatch for its ink.
#[test]
fn a_separation_image_that_cant_be_read_stays_rgb() {
    let r = separation_report(SPOT_RED, 4, 8, "", "0055", &[], "q 80 0 0 10 10 20 cm /Im1 Do Q q 80 0 0 10 10 60 cm /Im1 Do Q");
    let mut colorized = vec![];
    for l in &r.document.layers {
        l.walk(&mut |n| {
            if matches!(n.kind, NodeKind::Image(_)) {
                colorized.push(n.extras().colorize.is_some());
            }
        });
    }
    assert_eq!(colorized, [false, false]);
    assert!(r.document.swatches.iter().all(|s| !s.spot), "no swatch for an ink nothing uses");
    assert_eq!(r.warnings.iter().filter(|w| w.contains("spot ink")).count(), 1, "{:?}", r.warnings);
}

/// A Type 4 tint transform as an object, `code` its program.
fn type4(code: &str, inputs: usize) -> String {
    let domain = "0 1 ".repeat(inputs);
    format!("<< /FunctionType 4 /Domain [{}] /Range [0 1 0 1 0 1 0 1] /Length {} >>\nstream\n{code}\nendstream", domain.trim_end(), code.len())
}

/// The imported images' blobs, in paint order.
fn image_blobs(d: &Document) -> Vec<(ImageBlob, bool)> {
    let mut out = vec![];
    for l in &d.layers {
        l.walk(&mut |n| {
            if let NodeKind::Image(im) = &n.kind {
                out.push((d.images[&im.key].clone(), n.extras().colorize.is_some()));
            }
        });
    }
    out
}

/// A DeviceN image of one colorant opens as a Separation image does: its tints, colorized by the ink.
#[test]
fn a_devicen_image_of_one_ink_opens_colorized_by_it() {
    let space = "[/DeviceN [/SpotRed] /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 1 0] /N 1 >>]";
    let d = separation_page(space, 4, 8, "", "0055AAFF", &[]);
    let images = imported_images(&d);
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].1, [255, 170, 85, 0]);
    assert!(matches!(&images[0].0, Some(Paint::Solid { swatch: Some(s), .. }) if s == "SpotRed"), "{:?}", images[0].0);
}

/// An Indexed image whose base is one ink (a Separation, or a DeviceN of one colorant) opens as an
/// image of that ink does: each pixel its palette entry's tint, colorized by the ink. Packed
/// samples and a Decode array are read as the index.
#[test]
fn an_indexed_image_of_one_ink_opens_colorized_by_it() {
    let devicen = "[/DeviceN [/SpotRed] /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 1 0] /N 1 >>]";
    for (base, bpc, more, hex) in [(SPOT_RED, 8, "", "00010201"), (devicen, 2, "", "19"), (SPOT_RED, 4, "/Decode [15 0]", "FEDE")] {
        let d = separation_page(&format!("[/Indexed {base} 2 <0080FF>]"), 4, bpc, more, hex, &[]);
        let images = imported_images(&d);
        assert_eq!(images.len(), 1, "{base} {bpc}");
        assert_eq!(images[0].1, [255, 127, 0, 127], "{base} {bpc}: the tints 0, 0.5, 1 and 0.5");
        assert!(matches!(&images[0].0, Some(Paint::Solid { swatch: Some(s), .. }) if s == "SpotRed"), "{base} {bpc}: {:?}", images[0].0);
    }
}

/// An Indexed image of one ink (a Separation, or a DeviceN of one colorant) whose palette is
/// shorter than its entries opens in RGB with the spot ink warning, and adds no swatch for its ink.
#[test]
fn an_indexed_image_of_one_ink_with_a_short_palette_stays_rgb() {
    let devicen = "[/DeviceN [/SpotRed] /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 1 0] /N 1 >>]";
    for base in [SPOT_RED, devicen] {
        let r = separation_report(&format!("[/Indexed {base} 2 <0080>]"), 4, 8, "", "00010201", &[], "q 80 0 0 10 10 50 cm /Im1 Do Q");
        let blobs = image_blobs(&r.document);
        assert_eq!(blobs.len(), 1, "{base}");
        assert!(!blobs[0].1, "{base}: not colorized");
        assert!(!r.document.swatches.iter().any(|s| s.spot), "{base}: no swatch for an ink nothing uses");
        assert_eq!(r.warnings.iter().filter(|w| *w == crate::import_image::UNREAD_TINTS).count(), 1, "{base}: {:?}", r.warnings);
    }
}

/// A DeviceN image of process plates only opens in CMYK, each colorant's tint in its plate.
#[test]
fn a_devicen_image_of_process_plates_opens_in_cmyk() {
    let space = format!("[/DeviceN [/Cyan /Magenta] /DeviceCMYK {} 0 R]", first_extra(1) + 1);
    // Cyan and Magenta → (c, m, 0, 0); pixels: none, cyan, magenta, both.
    let d = separation_page(&space, 4, 8, "", "0000FF0000FFFFFF", &[&type4("{ 0 0 }", 2)]);
    let blobs = image_blobs(&d);
    assert_eq!(blobs.len(), 1);
    let (blob, colorized) = &blobs[0];
    assert!(blob.is_cmyk() && !colorized, "a CMYK image");
    let inks = blob.cmyk().unwrap().data;
    assert_eq!(inks, [0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 255, 255, 0, 0]);

    // 16 bits a sample, the ink None among the plates, and a Decode array that inverts Cyan.
    let space = format!("[/DeviceN [/Cyan /None /Black] /DeviceCMYK {} 0 R]", first_extra(1) + 1);
    let d = separation_page(&space, 2, 16, "/Decode [1 0 0 1 0 1]", "FFFF0000000000000000FFFF", &[&type4("{ exch pop 0 0 3 -1 roll }", 3)]);
    let blobs = image_blobs(&d);
    assert_eq!(blobs[0].0.cmyk().unwrap().data, [0, 0, 0, 0, 255, 0, 0, 255]);
}

/// A synthetic duotone with an exact CMYK projection keeps both ink planes in source order.
#[test]
fn a_duotone_devicen_image_keeps_its_plates() {
    let space = format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", first_extra(1) + 1);
    let r = separation_report(&space, 4, 8, "", "0000FF0000FFFFFF", &[&type4("{ dup 3 -1 roll 0 4 1 roll }", 2)], "q 80 0 0 10 10 50 cm /Im1 Do Q");
    let blobs = image_blobs(&r.document);
    assert_eq!(blobs.len(), 1);
    let separated = blobs[0].0.separated().expect("one native separated raster");
    assert!(blobs[0].0.is_cmyk(), "CMYK composite");
    assert!(!blobs[0].1, "the raster carries its own inks");
    assert_eq!((separated.width, separated.height), (4, 1));
    assert_eq!(separated.plates.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Black", "SpotRed"]);
    assert_eq!(separated.plates[0].data, [0, 255, 0, 255]);
    assert_eq!(separated.plates[1].data, [0, 0, 255, 255]);
    assert_eq!(separated.plates[1].cmyk, [0.0, 1.0, 1.0, 0.0]);
    let spots: Vec<_> = r.document.swatches_iter().filter(|s| s.spot).collect();
    assert_eq!(spots.len(), 1);
    assert_eq!(spots[0].name, "SpotRed");
    assert!(spots[0].global);
    assert_eq!(spots[0].paint, Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)));
    r.document.walk(|n| {
        if matches!(n.kind, NodeKind::Image(_)) {
            assert_eq!(n.opacity, 1.0);
            assert!(n.extras().mask.is_none(), "zero ink still knocks out");
            assert!(!n.extras().colorize_overprint);
        }
    });
    assert!(r.warnings.iter().all(|w| !w.contains("mixed DeviceN")), "{:?}", r.warnings);
}

/// The same duotone drawn plainly (or with overprint off in overprint mode 1) and drawn at 50 %
/// opacity, with overprint on or in the Multiply blend mode: the first keeps its plates, the
/// second opens in RGB with a warning, in either order.
#[test]
fn a_translucent_or_overprinting_duotone_uses_its_alternate_and_a_plain_one_keeps_its_plates() {
    let space = format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", first_extra(1) + 1);
    let image = format!(
        "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace {space} /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 9 >>\nstream\nFF0000FF>\nendstream"
    );
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let resources = format!(
        "/XObject << /Im1 {} 0 R >> /ExtGState << /Half << /ca 0.5 >> /Op << /op true /OPM 1 >> /NoOp << /op false /OPM 1 >> /Mul << /BM /Multiply >> >>",
        first_extra(1)
    );
    // The kept drawing sits low on the page (document y 70 to 80), the other high (30 to 40).
    for (kept, other) in [("", "/Half gs"), ("/NoOp gs", "/Op gs"), ("", "/Mul gs")] {
        let kept = format!("q {kept} 80 0 0 10 10 20 cm /Im1 Do Q");
        let other = format!("q {other} 80 0 0 10 10 60 cm /Im1 Do Q");
        for content in [format!("{kept} {other}"), format!("{other} {kept}")] {
            let page = PdfPage { resources: resources.clone(), ..PdfPage::new(100.0, 100.0, &content) };
            let pdf = pdf_with(&[page], &[image.as_str(), tint.as_str()], None);
            let r = import_with_report(&pdf, &ImportOptions::default()).unwrap();
            let d = &r.document;
            let mut placed = vec![];
            d.walk(|n| {
                if let NodeKind::Image(im) = &n.kind {
                    placed.push((d.images[&im.key].is_separated(), d.images[&im.key].is_cmyk(), im.xf.translation().y));
                }
            });
            assert_eq!(placed.len(), 2, "{content}");
            let low = placed.iter().find(|p| p.2 > 50.0).expect("the kept drawing");
            let high = placed.iter().find(|p| p.2 < 50.0).expect("the other drawing");
            assert!(low.0, "{content}: the kept drawing is separated");
            assert!(!high.0 && !high.1, "{content}: the other drawing is RGB");
            assert!(d.swatch("SpotRed").is_some_and(|s| s.spot), "{content}");
            assert!(r.warnings.iter().any(|w| w.contains("mixed DeviceN images with unsupported graphics state")), "{content}: {:?}", r.warnings);
        }
    }
}

/// A provable projection that puts the process ink in another plate's channel, also copies it
/// into a second channel, or leaves the spot ink out, a spot ink the file defines a second way,
/// and samples with a Decode array each open in RGB with a warning and no spot swatch.
#[test]
fn a_duotone_with_a_wrong_channel_a_conflicting_ink_or_a_decode_array_uses_its_alternate() {
    let space = format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", first_extra(1) + 1);
    let projection = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let wrong_channel = type4("{ dup 0 }", 2);
    // (black, red, red, black) and (0, 0, 0, black).
    let black_twice = type4("{ exch dup 3 -1 roll dup 4 -1 roll }", 2);
    let no_spot = type4("{ pop 0 0 0 4 -1 roll }", 2);
    let other_red = "[/Separation /SpotRed /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 1 0] /N 1 >>]";
    for (case, extra, more) in [
        ("black in the cyan channel", vec![wrong_channel.as_str()], ""),
        ("black in two channels", vec![black_twice.as_str()], ""),
        ("no spot channel", vec![no_spot.as_str()], ""),
        ("conflicting spot definition", vec![projection.as_str(), other_red], ""),
        ("decode array", vec![projection.as_str()], "/Decode [1 0 0 1]"),
    ] {
        let r = separation_report(&space, 2, 8, more, "FF0000FF", &extra, "q 80 0 0 10 10 20 cm /Im1 Do Q");
        let blobs = image_blobs(&r.document);
        assert_eq!(blobs.len(), 1, "{case}");
        let (blob, colorized) = &blobs[0];
        assert!(!blob.is_separated() && !blob.is_cmyk() && !colorized, "{case}");
        assert!(r.document.swatches_iter().all(|s| !s.spot), "{case}");
        assert!(r.warnings.iter().any(|w| w.contains("mixed DeviceN")), "{case}: {:?}", r.warnings);
    }
}

/// Unfiltered 8-bit samples keep their plates as ASCIIHex ones do, with or without a soft mask
/// that is opaque everywhere, which leaves the image without an opacity mask.
#[test]
fn a_duotone_with_unfiltered_samples_keeps_its_plates() {
    let space = format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", first_extra(1) + 1);
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let opaque = "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 5 >>\nstream\nFFFF>\nendstream";
    for smask in ["", &format!("/SMask {} 0 R", first_extra(1) + 2)] {
        let image = format!(
            "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace {space} /BitsPerComponent 8 {smask} /Length 4 >>\nstream\nAzzA\nendstream"
        );
        let resources = format!("/XObject << /Im1 {} 0 R >>", first_extra(1));
        let page = PdfPage { resources, ..PdfPage::new(100.0, 100.0, "q 80 0 0 10 10 20 cm /Im1 Do Q") };
        let pdf = pdf_with(&[page], &[image.as_str(), tint.as_str(), opaque], None);
        let r = import_with_report(&pdf, &ImportOptions::default()).unwrap();
        let blobs = image_blobs(&r.document);
        assert_eq!(blobs.len(), 1, "{smask}");
        let separated = blobs[0].0.separated().expect("one native separated raster");
        assert_eq!(separated.plates[0].data, [b'A', b'z']);
        assert_eq!(separated.plates[1].data, [b'z', b'A']);
        r.document.walk(|n| {
            if matches!(n.kind, NodeKind::Image(_)) {
                assert!(n.extras().mask.is_none(), "{smask}: an opaque mask is left out");
            }
        });
        assert!(r.warnings.iter().all(|w| !w.contains("mixed DeviceN")), "{smask}: {:?}", r.warnings);
    }
}

#[test]
fn duplicate_duotone_spaces_with_equivalent_alternates_keep_the_same_spot() {
    let base = first_extra(1);
    let projection = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let image = |space| {
        format!(
            "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace {space} /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 9 >>\nstream\nFF0000FF>\nendstream"
        )
    };
    let first = image(format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", base + 2));
    let resources = format!("/XObject << /Im1 {base} 0 R /Im2 {} 0 R >>", base + 1);
    let content = "q 80 0 0 10 10 20 cm /Im1 Do Q q 80 0 0 10 10 60 cm /Im2 Do Q";
    for alternate in ["/DeviceCMYK".to_owned(), format!("{} 0 R", base + 3)] {
        let second = image(format!("[/DeviceN [/Black  /SpotRed] {alternate} {} 0 R]", base + 2));
        let page = PdfPage { resources: resources.clone(), ..PdfPage::new(100.0, 100.0, content) };
        let report = import_with_report(&pdf_with(&[page], &[&first, &second, &projection, "/DeviceCMYK"], None), &ImportOptions::default()).unwrap();
        let images = image_blobs(&report.document);
        assert_eq!(images.len(), 2);
        assert!(images.iter().all(|(image, _)| image.is_separated()), "{alternate}: {:?}", report.warnings);
        assert_eq!(report.document.swatches_iter().filter(|swatch| swatch.spot && swatch.name == "SpotRed").count(), 1);
    }
}

/// The same duotone drawn plainly and inside an isolated transparency group: the plain drawing
/// keeps its plates, the grouped one opens in RGB with a warning.
#[test]
fn a_duotone_in_an_isolated_group_uses_its_alternate() {
    let space = format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", first_extra(1) + 1);
    let image = format!(
        "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace {space} /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 9 >>\nstream\nFF0000FF>\nendstream"
    );
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let form = format!(
        "<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /Group << /S /Transparency /I true >> /Resources << /XObject << /Im1 {} 0 R >> >> /Length 7 >>\nstream\n/Im1 Do\nendstream",
        first_extra(1)
    );
    let resources = format!("/XObject << /Im1 {} 0 R /Fm1 {} 0 R >>", first_extra(1), first_extra(1) + 2);
    let content = "q 80 0 0 10 10 20 cm /Im1 Do Q q 80 0 0 10 10 60 cm /Fm1 Do Q";
    let page = PdfPage { resources, ..PdfPage::new(100.0, 100.0, content) };
    let r = import_with_report(&pdf_with(&[page], &[image.as_str(), tint.as_str(), form.as_str()], None), &ImportOptions::default()).unwrap();
    let d = &r.document;
    // The plain drawing sits low on the page (document y 70 to 80), the grouped one high (30 to 40).
    let mut placed = vec![];
    d.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            placed.push((d.images[&im.key].is_separated(), d.images[&im.key].is_cmyk(), im.xf.translation().y));
        }
    });
    assert_eq!(placed.len(), 2);
    assert!(placed.iter().find(|p| p.2 > 50.0).expect("the plain drawing").0, "the plain drawing is separated");
    let grouped = placed.iter().find(|p| p.2 < 50.0).expect("the grouped drawing");
    assert!(!grouped.0 && !grouped.1, "the grouped drawing is RGB");
    assert!(r.warnings.iter().any(|w| w.contains("mixed DeviceN images with unsupported graphics state")), "{:?}", r.warnings);
}

/// An optional image entry, 16-bit samples, a soft mask of another size or space or with a
/// fractional width, and a color override or duplicate key anywhere in the file each open the
/// duotone in RGB with a warning and no spot swatch. Without a mask, the RGB image shows the alternate colors: black, then red.
#[test]
fn a_duotone_outside_the_supported_dictionaries_or_file_uses_its_alternate() {
    let space = format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", first_extra(1) + 1);
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let mask = |w: &str, cs: &str, hex: &str| {
        format!(
            "<< /Type /XObject /Subtype /Image /Width {w} /Height 1 /ColorSpace /{cs} /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length {} >>\nstream\n{hex}>\nendstream",
            hex.len() + 1
        )
    };
    let (wide_mask, rgb_mask) = (mask("3", "DeviceGray", "008040"), mask("2", "DeviceRGB", "000000808080"));
    let fraction_mask = mask("2.5", "DeviceGray", "0080");
    let smask = format!("/SMask {} 0 R", first_extra(1) + 2);
    for (case, bpc, more, hex, unrelated) in [
        ("interpolate entry", 8, "/Interpolate true", "FF0000FF", None),
        ("16-bit samples", 16, "", "FFFF00000000FFFF", None),
        ("mask of another width", 8, smask.as_str(), "FF0000FF", Some(wide_mask.as_str())),
        ("mask in another space", 8, smask.as_str(), "FF0000FF", Some(rgb_mask.as_str())),
        ("mask width with a fraction", 8, smask.as_str(), "FF0000FF", Some(fraction_mask.as_str())),
        ("output intents", 8, "", "FF0000FF", Some("<< /OutputIntents [] >>")),
        ("default CMYK space", 8, "", "FF0000FF", Some("<< /DefaultCMYK /DeviceCMYK >>")),
        ("default gray space", 8, "", "FF0000FF", Some("<< /DefaultGray /DeviceGray >>")),
        ("transfer function", 8, "", "FF0000FF", Some("<< /TR /Identity >>")),
        ("second transfer function", 8, "", "FF0000FF", Some("<< /TR2 /Default >>")),
        ("duplicate key", 8, "", "FF0000FF", Some("<< /A 1 /A 2 >>")),
    ] {
        let mut extra = vec![tint.as_str()];
        extra.extend(unrelated);
        let r = separation_report(&space, 2, bpc, more, hex, &extra, "q 80 0 0 10 10 20 cm /Im1 Do Q");
        let blobs = image_blobs(&r.document);
        assert_eq!(blobs.len(), 1, "{case}");
        let (blob, colorized) = &blobs[0];
        assert!(!blob.is_separated() && !blob.is_cmyk() && !colorized, "{case}");
        assert!(r.document.swatches_iter().all(|s| !s.spot), "{case}");
        assert!(r.warnings.iter().any(|w| w.contains("mixed DeviceN")), "{case}: {:?}", r.warnings);
        if more.is_empty() || bpc == 16 {
            let rgb = image::load_from_memory(&blob.bytes).unwrap().into_rgb8().into_raw();
            assert!(rgb[..3].iter().all(|&v| v < 80), "{case}: black first, {rgb:?}");
            assert!(rgb[3] > 150 && rgb[4] < 100 && rgb[5] < 100, "{case}: red second, {rgb:?}");
        }
    }
}

#[test]
fn a_repeated_duotone_keeps_reordered_midtone_plates_and_separate_alpha() {
    let space = format!("[/DeviceN [/SpotRed /Black] /DeviceCMYK {} 0 R]", first_extra(1) + 1);
    let program = type4("{ exch dup 3 -1 roll 0 4 1 roll }", 2);
    let mask = "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 5 >>\nstream\n0080>\nendstream";
    let more = format!("/SMask {} 0 R", first_extra(1) + 2);
    let content = "q 80 0 0 10 10 20 cm /Im1 Do Q q 40 0 0 10 10 60 cm /Im1 Do Q";
    let r = separation_report(&space, 2, 8, &more, "4080C020", &[&program, mask], content);
    let d = &r.document;
    let mut placed = Vec::new();
    d.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            let Some(s) = d.images[&im.key].separated() else { return };
            assert_eq!(s.plates[0].name, "SpotRed");
            assert_eq!(s.plates[0].data, [64, 192]);
            assert_eq!(s.plates[1].name, "Black");
            assert_eq!(s.plates[1].data, [128, 32]);
            let mask = n.extras().mask.as_ref().expect("separate opacity mask");
            let NodeKind::Image(alpha) = &mask.art.kind else { panic!("raster opacity mask") };
            assert_eq!(alpha.xf, im.xf);
            assert_eq!(image::load_from_memory(&d.images[&alpha.key].bytes).unwrap().into_luma8().into_raw(), [0, 128]);
            placed.push((im.key.clone(), alpha.key.clone(), im.xf.as_coeffs()[0]));
        }
    });
    assert_eq!(placed.len(), 2);
    assert_eq!(placed[0].0, placed[1].0);
    assert_eq!(placed[0].1, placed[1].1);
    assert!(placed[0].2 > placed[1].2 * 1.9 && placed[0].2 < placed[1].2 * 2.1);
    assert!(r.warnings.iter().all(|w| !w.contains("mixed DeviceN")), "{:?}", r.warnings);
}

/// A nonlinear function with the same corner colors, extra samples that would be truncated,
/// and a short row that would be padded all stay on the alternate appearance path.
#[test]
fn an_unproven_or_malformed_duotone_uses_its_alternate_appearance() {
    let space = format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", first_extra(1) + 1);
    let projection = "{ dup 3 -1 roll 0 4 1 roll }";
    for (program, hex) in [("{ dup dup mul 3 -1 roll 0 4 1 roll }", "FF0000FF"), (projection, "FF0000FF00"), (projection, "FF0000")] {
        let content = "q 80 0 0 10 10 20 cm /Im1 Do Q q 80 0 0 10 10 60 cm /Im1 Do Q";
        let r = separation_report(&space, 2, 8, "", hex, &[&type4(program, 2)], content);
        let blobs = image_blobs(&r.document);
        assert_eq!(blobs.len(), 2, "{program} {hex}");
        assert!(blobs.iter().all(|(blob, colorized)| !blob.is_separated() && !blob.is_cmyk() && !colorized));
        assert!(r.document.swatches_iter().all(|s| !s.spot), "no orphaned spot swatch");
        assert_eq!(r.warnings.iter().filter(|w| w.contains("mixed DeviceN")).count(), 1, "{:?}", r.warnings);
    }
}

#[test]
fn a_duotone_without_a_complete_bounded_scan_uses_its_alternate() {
    let space = format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", first_extra(1) + 1);
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let wide = format!("<< /Unrelated [{}] >>", "0 ".repeat(20_000));
    let many = vec!["null"; 2_048];
    for (case, unrelated) in [
        ("xref budget", many.as_slice()),
        ("nested item budget", &[wide.as_str()][..]),
        ("unreadable xref entry", &["garbage"][..]),
        ("unreadable nested value", &["<< /Unrelated garbage >>"][..]),
        ("missing reference", &["<< /Unrelated 99999 0 R >>"][..]),
        ("malformed space-shaped array", &["<< /Unrelated [/DeviceN /Black 17] >>"][..]),
    ] {
        let mut extra = vec![tint.as_str()];
        extra.extend_from_slice(unrelated);
        let r = separation_report(&space, 2, 8, "", "FF0000FF", &extra, "q 80 0 0 10 10 20 cm /Im1 Do Q");
        let blobs = image_blobs(&r.document);
        assert_eq!(blobs.len(), 1, "{case}");
        let (blob, colorized) = &blobs[0];
        assert!(!blob.is_separated() && !blob.is_cmyk() && !colorized, "{case}");
        assert!(r.document.swatches_iter().all(|s| !s.spot), "{case}");
        assert!(r.warnings.iter().any(|w| w.contains("mixed DeviceN")), "{case}: {:?}", r.warnings);
    }
}

/// A raster drawn again is placed from what the first drawing found, as the same image at its own
/// size, without its pixels being converted again.
#[test]
fn a_raster_drawn_twice_is_one_image_placed_twice() {
    let content = "q 80 0 0 10 10 50 cm /Im1 Do Q q 40 0 0 10 10 20 cm /Im1 Do Q";
    let r = separation_report("/DeviceRGB", 2, 8, "", "FF0000 00FF00", &[], content);
    let mut placed = vec![];
    r.document.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            placed.push((im.key.clone(), im.xf.as_coeffs()[0]));
        }
    });
    assert_eq!(placed.len(), 2, "{placed:?}");
    assert_eq!(placed[0].0, placed[1].0);
    assert!(placed[0].1 > placed[1].1 * 1.9 && placed[0].1 < placed[1].1 * 2.1, "{placed:?}");
    assert_eq!(r.document.images.len(), 1);
}

/// A midtone is mixed in its source model before page conversion, with alpha kept separately.
#[test]
fn opaque_process_image_tints_are_converted_after_tinting() {
    // GUARDS: mixing converted RGB endpoints changes Lab and CMYK midtones.
    for color in [Color::lab(50.0, 80.0, 70.0), Color::cmyk(0.2, 0.8, 0.5, 0.1)] {
        let mut d = doc(ColorMode::Rgb, Some(Paint::solid(color)));
        let mut png = vec![];
        image::GrayAlphaImage::from_raw(2, 1, vec![127, 255, 127, 96])
            .unwrap()
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        d.images.insert("pic".into(), ImageBlob::png(png));
        let id = d.layers[0].children().unwrap()[0].id;
        d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
        let out = pdf(&d);
        let samples = image_samples(&out);
        let expected = color.tinted(128.0 / 255.0).to_rgb().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
        // CMYK is preserved in an RGB document unless output conversion is requested.
        let want = match color {
            Color::Cmyk { c, m, y, k } => [c, m, y, k].map(|v| (v * 128.0).round() as u8).to_vec(),
            _ => expected.to_vec(),
        };
        assert_eq!(samples[0].1, want.repeat(2), "{color:?}");
        let file = Pdf::new(Arc::new(out)).unwrap();
        let alpha: Vec<_> = file
            .objects()
            .into_iter()
            .filter_map(|o| match o {
                Object::Stream(s) => s.dict().get::<Stream<'_>>(b"SMask").map(|m| m.decoded().unwrap().into_owned()),
                _ => None,
            })
            .collect();
        assert_eq!(alpha, [vec![255, 96]], "source alpha is independent of tint");
    }
}

/// Unrelated DeviceN attributes are scanned, but do not change the selected image's eligibility.
#[test]
fn unrelated_devicen_attributes_are_scanned_without_rejecting_valid_spaces() {
    let space = format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", first_extra(1) + 1);
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    for (attributes, native) in [
        ("<< /Subtype /DeviceN >>", true),
        (
            "<< /Colorants << /SpotBlue [/Separation /SpotBlue /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>] >> >>",
            true,
        ),
        ("<< /DefaultCMYK /DeviceCMYK >>", false),
        ("<< /A 1 /A 2 >>", false),
        ("42", false),
        ("<< >> null", false),
        (
            "<< /Colorants << /SpotRed [/Separation /SpotRed /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>] >> >>",
            false,
        ),
    ] {
        let unrelated =
            format!("[/DeviceN [/SpotBlue] /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >> {attributes}]");
        let r = separation_report(&space, 2, 8, "", "FF0000FF", &[&tint, &unrelated], "q 80 0 0 10 10 20 cm /Im1 Do Q");
        assert_eq!(image_blobs(&r.document)[0].0.is_separated(), native, "{attributes}: {:?}", r.warnings);
        assert_eq!(r.warnings.iter().any(|w| w.contains("mixed DeviceN")), !native, "{attributes}");
    }
}

/// Reserved color-space tags are valid ink names in a colorant list.
#[test]
fn duotone_colorant_names_are_not_parsed_as_color_spaces() {
    for name in ["DeviceN", "Separation", "DeviceRGB", "SpotRed"] {
        let space = format!("[/DeviceN [/{name} /Black] /DeviceCMYK {} 0 R]", first_extra(1) + 1);
        let tint = type4("{ exch dup 3 -1 roll 0 4 1 roll }", 2);
        let r = separation_report(&space, 2, 8, "", "4080C020", &[&tint], "q 80 0 0 10 10 20 cm /Im1 Do Q");
        let blobs = image_blobs(&r.document);
        let separated = blobs[0].0.separated().unwrap_or_else(|| panic!("{name}: {:?}", r.warnings));
        assert_eq!(separated.plates[0].name, name);
        assert_eq!(separated.plates[0].data, [64, 192]);
        assert!(r.document.swatch(name).is_some_and(|s| s.spot), "{name}");
    }
}

/// Resource overrides are diagnosed as color conditions, while transparency remains a graphics condition.
#[test]
fn a_duotone_cmyk_resource_override_reports_the_color_override() {
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let space = format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", first_extra(1) + 1);
    let image = format!(
        "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace {space} /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 9 >>\nstream\nFF0000FF>\nendstream"
    );
    for (override_space, opacity, warning) in [(true, false, "color overrides"), (false, true, "graphics state"), (false, false, "")] {
        let defaults = if override_space { "/ColorSpace << /DefaultCMYK /DeviceCMYK >>" } else { "" };
        let content = if opacity { "/GS gs q 80 0 0 10 10 20 cm /Im1 Do Q" } else { "q 80 0 0 10 10 20 cm /Im1 Do Q" };
        let page = PdfPage {
            resources: format!("{defaults} /ExtGState << /GS << /ca 0.5 >> >> /XObject << /Im1 {} 0 R >>", first_extra(1)),
            ..PdfPage::new(100.0, 100.0, content)
        };
        let r = import_with_report(&pdf_with(&[page], &[&image, &tint], None), &ImportOptions::default()).unwrap();
        let warnings: Vec<_> = r.warnings.iter().filter(|w| w.contains("mixed DeviceN")).collect();
        if warning.is_empty() {
            assert!(warnings.is_empty(), "{warnings:?}");
            assert!(image_blobs(&r.document)[0].0.is_separated());
        } else {
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert!(warnings[0].contains(warning), "{warnings:?}");
            assert!(!image_blobs(&r.document)[0].0.is_separated());
        }
    }
}

#[test]
fn a_named_duotone_with_opacity_reports_its_alternate_appearance() {
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let base = first_extra(1);
    let image = "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /Duotone /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 9 >>\nstream\nFF0000FF>\nendstream";
    let page = PdfPage {
        resources: format!(
            "/ColorSpace << /Duotone [/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R] >> /ExtGState << /GS << /ca 0.5 >> >> /XObject << /Im1 {base} 0 R >>",
            base + 1
        ),
        ..PdfPage::new(100.0, 100.0, "/GS gs q 80 0 0 10 10 20 cm /Im1 Do Q")
    };
    let result = import_with_report(&pdf_with(&[page], &[image, &tint], None), &ImportOptions::default()).unwrap();
    assert!(!image_blobs(&result.document)[0].0.is_separated());
    assert!(
        result.warnings.iter().any(|warning| warning.contains("mixed DeviceN") && warning.contains("alternate appearance")),
        "{:?}",
        result.warnings
    );
}

/// An indirect colorant-name array is data even when its first ink names a color-space family.
#[test]
fn indirect_duotone_colorant_names_are_not_parsed_as_color_spaces() {
    let tint = type4("{ exch dup 3 -1 roll 0 4 1 roll }", 2);
    for name in ["DeviceN", "Separation", "SpotRed"] {
        let names = format!("[/{name} /Black]");
        let space = format!("[/DeviceN {} 0 R /DeviceCMYK {} 0 R]", first_extra(1) + 2, first_extra(1) + 1);
        let r = separation_report(&space, 2, 8, "", "4080C020", &[&tint, &names], "q 80 0 0 10 10 20 cm /Im1 Do Q");
        let blobs = image_blobs(&r.document);
        assert_eq!(blobs.len(), 1, "{name}: {:?}", r.warnings);
        let separated = blobs[0].0.separated().unwrap_or_else(|| panic!("{name}: {:?}", r.warnings));
        assert_eq!(separated.plates[0].name, name);
        assert_eq!(separated.plates[0].data, [64, 192]);
        assert_eq!(separated.plates[1].data, [128, 32]);
        assert!(r.document.swatch(name).is_some_and(|s| s.spot), "{name}");
    }
}

/// An all-name array is exempt only in the colorant-list position, never as a color space.
#[test]
fn malformed_named_color_spaces_do_not_hide_conflicting_duotone_inks() {
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let space = format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", first_extra(1) + 1);
    for entry in ["[/Separation /SpotRed /DeviceCMYK /NotAFunction]", "[/DeviceN /SpotRed /DeviceCMYK /NotAFunction]", "[/Separation /SpotRed]"] {
        for indirect in [false, true] {
            let resource = if indirect {
                format!("<< /ColorSpace << /Unused {} 0 R >> >>", first_extra(1) + 3)
            } else {
                format!("<< /ColorSpace << /Unused {entry} >> >>")
            };
            let mut extra = vec![tint.as_str(), resource.as_str()];
            if indirect {
                extra.push(entry);
            }
            let r = separation_report(&space, 2, 8, "", "4080C020", &extra, "q 80 0 0 10 10 20 cm /Im1 Do Q");
            assert!(!image_blobs(&r.document)[0].0.is_separated(), "{entry} indirect={indirect}");
            assert!(r.warnings.iter().any(|w| w.contains("mixed DeviceN")), "{:?}", r.warnings);
        }
    }
}

/// Reusing an indirect colorant list as a color space does not exempt that second use.
#[test]
fn a_duotone_colorant_list_reused_as_a_color_space_is_rejected() {
    let tint = type4("{ exch dup 3 -1 roll 0 4 1 roll }", 2);
    let space = format!("[/DeviceN {} 0 R /DeviceCMYK {} 0 R]", first_extra(1) + 2, first_extra(1) + 1);
    let list_ref = first_extra(1) + 2;
    let map_ref = first_extra(1) + 4;
    let map = format!("<< /Private {list_ref} 0 R >>");
    for (resource, indirect_map, native) in [
        ("<< >>".to_string(), false, true),
        (format!("<< /Colorants << /Black {list_ref} 0 R >> >>"), false, false),
        (format!("<< /Colorants {map_ref} 0 R >>"), true, false),
        (
            format!(
                "[/DeviceN [/Other] /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >> << /Colorants << /Black {list_ref} 0 R >> >>]"
            ),
            false,
            false,
        ),
        (
            format!(
                "[/DeviceN [/Other] /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >> << /Colorants {map_ref} 0 R >>]"
            ),
            true,
            false,
        ),
        (
            "<< /Colorants << /Other [/Separation /Other /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>] >> >>"
                .into(),
            false,
            true,
        ),
        (format!("<< /ColorSpace << /Unused {list_ref} 0 R >> >>"), false, false),
        (format!("<< /ColorSpace << /Private {list_ref} 0 R >> >>"), false, false),
        (format!("<< /ColorSpace {map_ref} 0 R >>"), true, false),
        (format!("<< /ColorSpace << /Unused [/Pattern {list_ref} 0 R] >> >>"), false, false),
        (format!("<< /ColorSpace << /Unused [/Indexed {list_ref} 0 R 1 <000000FFFFFF>] >> >>"), false, false),
        (format!("<< /ColorSpace << /Unused [/Separation /Other {list_ref} 0 R {} 0 R] >> >>", first_extra(1) + 1), false, false),
        (format!("<< /ColorSpace << /Unused [/DeviceN [/Other] {list_ref} 0 R {} 0 R] >> >>", first_extra(1) + 1), false, false),
        ("<< /ColorSpace << /Unused [/Pattern /DeviceRGB] >> >>".to_string(), false, true),
        ("<< /ColorSpace << /Unused [/Indexed /DeviceRGB 1 <000000FFFFFF>] >> >>".to_string(), false, true),
        ("<< /ColorSpace 999 0 R >>".to_string(), false, false),
        (format!("<< /ColorSpace {} 0 R >>", first_extra(1) + 3), false, false),
    ] {
        let mut extra = vec![tint.as_str(), "[/Separation /Black]", resource.as_str()];
        if indirect_map {
            extra.push(&map);
        }
        let r = separation_report(&space, 2, 8, "", "4080C020", &extra, "q 80 0 0 10 10 20 cm /Im1 Do Q");
        assert_eq!(image_blobs(&r.document)[0].0.is_separated(), native, "{resource}: {:?}", r.warnings);
        assert_eq!(r.warnings.iter().any(|w| w.contains("mixed DeviceN")), !native);
    }
}

/// Reserved ink names are renamed consistently and still convert to process coverage.
#[test]
fn duotone_registration_named_spot_converts_to_process() {
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    for source in ["#5BRegistration#5D", "SpotRed"] {
        let space = format!("[/DeviceN [/Black /{source}] /DeviceCMYK {} 0 R]", first_extra(1) + 1);
        let r = separation_report(&space, 2, 8, "", "4080C020", &[&tint], "q 80 0 0 10 10 20 cm /Im1 Do Q");
        let blobs = image_blobs(&r.document);
        let separated = blobs[0].0.separated().unwrap();
        let name = &separated.plates[1].name;
        assert_ne!(name, vectorcraft_color::swatch::REGISTRATION);
        assert!(r.document.swatch(name).is_some_and(|s| s.spot && s.global));
        assert_eq!(separated.plates[1].data, [128, 32]);
        let settings: PrintSettings = serde_json::from_value(serde_json::json!({"output": {"mode": "separations", "spotsToProcess": true}})).unwrap();
        let inks = crate::print::print_inks(&r.document, &settings).0;
        assert!(!inks.is_empty());
        assert!(inks.iter().all(|i| !i.spot));
        let magenta = plate_document(&r.document, &settings, "Magenta");
        let converted = image_blobs(&magenta);
        let coverage = converted[0].0.coverage().unwrap().2;
        // The spot's first sample is stronger; the Black plate has the opposite order.
        assert!(coverage[0] > coverage[1], "the spot must contribute to its process channels: {coverage:?}");
    }
}

/// Renamed source inks keep distinct swatches and print plates across solid and raster uses.
#[test]
fn imported_spot_names_remain_distinct_across_solids_and_rasters() {
    for reverse in [false, true] {
        for raster_first in [false, true] {
            for with_rasters in [false, true] {
                let mut sources = ["#5BRegistration#5D", "#5BRegistration#5D#202"];
                if reverse {
                    sources.reverse();
                }
                let base = first_extra(1);
                let spaces = sources
                    .map(|source| format!("[/DeviceN [/Black /{source}] /DeviceCMYK {} 0 R]", base + 4 + usize::from(source.ends_with("202"))));
                let red = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
                let cyan = type4("{ exch 0 0 3 -1 roll }", 2);
                let images: Vec<_> = (0..2).map(|i| format!(
                    "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace {} 0 R /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 9 >>\nstream\n4080C020>\nendstream", base + 2 + i
                )).collect();
                let resources =
                    format!("/ColorSpace << /CS0 {} 0 R /CS1 {} 0 R >> /XObject << /Im0 {base} 0 R /Im1 {} 0 R >>", base + 2, base + 3, base + 1);
                let solids = "/CS0 cs 0 1 scn 0 0 10 10 re f /CS1 cs 0 1 scn 20 0 10 10 re f /CS0 cs 0 1 scn 40 0 10 10 re f";
                let rasters = if with_rasters { "q 20 0 0 10 0 20 cm /Im0 Do Q q 20 0 0 10 30 20 cm /Im1 Do Q" } else { "" };
                let content = if raster_first { format!("{rasters} {solids}") } else { format!("{solids} {rasters}") };
                let page = PdfPage { resources, ..PdfPage::new(100.0, 100.0, &content) };
                let bytes = pdf_with(&[page], &[&images[0], &images[1], &spaces[0], &spaces[1], &red, &cyan], None);
                let r = import_with_report(&bytes, &ImportOptions::default()).unwrap();
                let d = &r.document;
                let spots: Vec<_> = d.swatches_iter().filter(|s| s.spot).collect();
                assert_eq!(spots.len(), 2);
                assert_ne!(spots[0].name, spots[1].name, "distinct source inks must not merge");
                assert!(spots.iter().all(|s| s.name != vectorcraft_color::swatch::REGISTRATION));
                let expected =
                    sources.map(|source| if source.ends_with("202") { Color::cmyk(1.0, 0.0, 0.0, 0.0) } else { Color::cmyk(0.0, 1.0, 1.0, 0.0) });
                let names = expected
                    .map(|color| spots.iter().find(|s| s.paint.color() == Some(color)).expect("each source keeps its alternate color").name.clone());
                let mut links = Vec::new();
                d.walk(|n| {
                    for item in &n.appearance.items {
                        if let Paint::Solid { swatch: Some(name), .. } = item.paint() {
                            links.push(name.clone());
                        }
                    }
                });
                assert_eq!(links, [names[0].clone(), names[1].clone(), names[0].clone()]);
                let blobs = image_blobs(d);
                assert_eq!(blobs.len(), if with_rasters { 2 } else { 0 });
                for ((blob, _), name) in blobs.iter().zip(&names) {
                    let separated = blob.separated().expect("the raster keeps its native plates");
                    assert_eq!(&separated.plates[1].name, name);
                    assert_eq!(separated.plates[1].data, [128, 32]);
                }
                let settings: PrintSettings = serde_json::from_value(serde_json::json!({"output": {"mode": "separations"}})).unwrap();
                let inks = crate::print::print_inks(d, &settings).0;
                let plate_names: Vec<_> = inks.iter().filter(|ink| ink.spot).map(|ink| &ink.name).collect();
                assert_eq!(plate_names.len(), 2);
                assert!(names.iter().all(|name| plate_names.contains(&name)));
                assert!(r.warnings.iter().all(|w| !w.contains("mixed DeviceN")), "{:?}", r.warnings);
            }
        }
    }
}

/// Application-private references to colorant lists do not become color-space declarations.
#[test]
fn private_duotone_colorant_list_references_keep_plates() {
    let tint = type4("{ exch dup 3 -1 roll 0 4 1 roll }", 2);
    let space = format!("[/DeviceN {} 0 R /DeviceCMYK {} 0 R]", first_extra(1) + 2, first_extra(1) + 1);
    for private in [
        format!("{} 0 R", first_extra(1) + 2),
        "[/Separation /Black]".into(),
        "<< /Nested [/Separation /Black] >>".into(),
        "<< /ColorSpace [/Separation /Black] /TR /PrivateData >>".into(),
        "[[/Separation /Black] << /TR2 /PrivateData >>]".into(),
        "999 0 R".into(),
        "[999 0 R]".into(),
        "<< /Nested 999 0 R >>".into(),
    ] {
        let info = format!("<< /PieceInfo << /App << /LastModified (D:20260101000000Z) /Private {private} >> >> >>");
        let r = separation_report(&space, 2, 8, "", "4080C020", &[&tint, "[/Separation /Black]", &info], "q 80 0 0 10 10 20 cm /Im1 Do Q");
        let valid = !private.contains("999");
        assert_eq!(image_blobs(&r.document)[0].0.is_separated(), valid, "{:?}", r.warnings);
        assert_eq!(r.warnings.iter().any(|w| w.contains("mixed DeviceN")), !valid);
    }
}

/// Resource names do not exempt graphics-state transfers from the native-plate guard.
#[test]
fn private_named_graphics_states_with_transfers_use_alternate_pixels() {
    let base = first_extra(1);
    let space = format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", base + 1);
    let image = format!(
        "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace {space} /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 9 >>\nstream\nFF0000FF>\nendstream"
    );
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    for transfer in ["TR", "TR2"] {
        for nested in [false, true] {
            let resources = format!(
                "/ExtGState << /Private << /{transfer} << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >> >> >> /XObject << /Im1 {base} 0 R >>"
            );
            let content = "/Private gs q 80 0 0 10 10 20 cm /Im1 Do Q";
            let form = format!(
                "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << {resources} >> /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            );
            let page = if nested {
                PdfPage { resources: format!("/XObject << /Fm1 {} 0 R >>", base + 2), ..PdfPage::new(100.0, 100.0, "/Fm1 Do") }
            } else {
                PdfPage { resources, ..PdfPage::new(100.0, 100.0, content) }
            };
            let mut extra = vec![image.as_str(), tint.as_str()];
            if nested {
                extra.push(&form);
            }
            let r = import_with_report(&pdf_with(&[page], &extra, None), &ImportOptions::default()).unwrap();
            let blobs = image_blobs(&r.document);
            assert_eq!(blobs.len(), 1);
            assert!(!blobs[0].0.is_separated(), "{transfer} nested={nested}: transfers must not keep untransformed plates");
            assert!(r.warnings.iter().any(|w| w.contains("mixed DeviceN")), "{:?}", r.warnings);
            assert!(r.document.swatches_iter().all(|s| !s.spot));
            let rgb = image::load_from_memory(&blobs[0].0.bytes).unwrap().into_rgb8().into_raw();
            assert!(rgb[..3].iter().all(|&v| v > 175), "{transfer} nested={nested}: inverted black is light: {rgb:?}");
            assert!(rgb[3] < 100 && rgb[4] > 150 && rgb[5] > 150, "{transfer} nested={nested}: inverted red is cyan: {rgb:?}");
        }
    }
}

/// Private-looking keys outside the application-data path still expose color overrides.
#[test]
fn private_keys_outside_application_data_do_not_hide_color_overrides() {
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let space = format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", first_extra(1) + 1);
    for entry in ["", "/TR /Identity", "/TR2 /Default", "/DefaultCMYK /DeviceCMYK", "/DefaultGray /DeviceGray", "/OutputIntents []"] {
        for extra in [
            format!("<< /Private << {entry} >> >>"),
            format!("<< /Nested << /Private << {entry} >> >> >>"),
            format!("<< /PieceInfo [<< /App << /Private << {entry} >> >> >>] >>"),
            format!("<< /PieceInfo << /App << /Other << /Private << {entry} >> >> >> >> >>"),
        ] {
            let r = separation_report(&space, 2, 8, "", "4080C020", &[&tint, &extra], "q 80 0 0 10 10 20 cm /Im1 Do Q");
            assert_eq!(image_blobs(&r.document)[0].0.is_separated(), entry.is_empty(), "{extra}: {:?}", r.warnings);
            assert_eq!(r.warnings.iter().any(|w| w.contains("mixed DeviceN")), !entry.is_empty(), "{extra}: {:?}", r.warnings);
        }
    }
}

#[test]
fn named_type3_images_report_plate_loss_in_glyph_scope() {
    let base = first_extra(1);
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let mixed = format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", base + 1);
    let alpha = "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 5 >>\nstream\n0080>\nendstream";
    let drawing = "1000 0 d0 1000 0 0 1000 0 0 cm /Im Do";
    for (page_mixed, glyph_mixed) in [(true, true), (true, false), (false, true), (false, false)] {
        let page_space = if page_mixed { &mixed } else { "/DeviceRGB" };
        let space = if glyph_mixed { &mixed } else { "/DeviceRGB" };
        let samples = if page_mixed { "FF0000FF" } else { "FF000000FF00" };
        let image = format!(
            "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /Ink /BitsPerComponent 8 /Filter /ASCIIHexDecode /SMask {} 0 R /Length {} >>\nstream\n{samples}>\nendstream",
            base + 2,
            samples.len() + 1
        );
        for procedure_resources in [false, true] {
            let resources = |space: &str| format!("/ColorSpace << /Ink {space} >> /XObject << /Im {base} 0 R >>");
            let font_resources = resources(if procedure_resources { "/DeviceRGB" } else { space });
            let font = format!(
                "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a {} 0 R >> /Encoding << /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] /Resources << {font_resources} >> >>",
                base + 4
            );
            let glyph_resources = if procedure_resources { format!("/Resources << {} >>", resources(space)) } else { String::new() };
            let glyph = format!("<< {glyph_resources} /Length {} >>\nstream\n{drawing}\nendstream", drawing.len());
            let page = PdfPage {
                resources: format!("{} /Font << /F {} 0 R >>", resources(page_space), base + 3),
                ..PdfPage::new(100.0, 100.0, "q 20 0 0 20 0 0 cm /Im Do Q BT /F 20 Tf 50 50 Td (a) Tj ET")
            };
            let report = import_with_report(&pdf_with(&[page], &[&image, &tint, alpha, &font, &glyph], None), &ImportOptions::default()).unwrap();
            assert_eq!(
                report.warnings.iter().any(|warning| warning.contains("mixed DeviceN") && warning.contains("graphics state")),
                glyph_mixed,
                "page mixed {page_mixed}, glyph mixed {glyph_mixed}, procedure resources {procedure_resources}: {:?}",
                report.warnings
            );
            if !page_mixed {
                assert!(report.document.swatch("SpotRed").is_none());
            }
        }
    }
}

const TYPE3_DIFFERENCES: &str = "<< /Differences [97 /a /b] >>";

fn type3_shared_named_image(font_selection: &str, text: &str, luminosity_mask: bool, same_unicode: bool, encoding: &str) -> ImportReport {
    let base = first_extra(1);
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let mixed = format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", base + 1);
    let image = format!(
        "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /Ink /BitsPerComponent 8 /Filter /ASCIIHexDecode /SMask {} 0 R /Length 13 >>\nstream\nFF000000FF00>\nendstream",
        base + 2
    );
    let alpha = "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 5 >>\nstream\n0080>\nendstream";
    let drawing = "1000 0 d0 1000 0 0 1000 0 0 cm /Im Do";
    let resources = |space: &str| format!("/ColorSpace << /Ink {space} >> /XObject << /Im {base} 0 R >>");
    let stream =
        |resources: &str, drawing: &str| format!("<< /Resources << {resources} >> /Length {} >>\nstream\n{drawing}\nendstream", drawing.len());
    let cmap = if same_unicode {
        "begincmap /CMapType 2 def 1 begincodespacerange <00> <FF> endcodespacerange 2 beginbfchar <61> <0062> <62> <0062> endbfchar endcmap"
    } else {
        "begincmap /CMapType 2 def 1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar <62> <0062> endbfchar endcmap"
    };
    let cmap = format!("<< /Length {} >>\nstream\n{cmap}\nendstream", cmap.len());
    // A graphics-state-only font must still draw its glyph artwork when it has a text mapping.
    let state_font = font_selection == "/GS gs";
    let text_map = if state_font || same_unicode { format!("/ToUnicode {} 0 R", base + 7) } else { String::new() };
    let font_resource = if state_font { String::new() } else { format!("/Font << /F {} 0 R >>", base + 3) };
    let font = format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a {} 0 R /eacute {} 0 R /Asmall {} 0 R /b {} 0 R /ntilde {} 0 R /centsuperior {} 0 R >> /Encoding {encoding} /FirstChar 97 /LastChar 98 /Widths [1000 1000] {text_map} >>",
        base + 4,
        base + 4,
        base + 4,
        base + 5,
        base + 5,
        base + 5,
    );
    let content = format!("q 20 0 0 20 0 0 cm /Im Do Q BT {font_selection} 50 50 Td ({text}) Tj ET");
    let page = PdfPage {
        resources: format!("{} {font_resource} /ExtGState << /GS << /Font [{} 0 R 20] >> >>", resources("/DeviceRGB"), base + 3),
        ..PdfPage::new(100.0, 100.0, &content)
    };
    let rgb = stream(&resources("/DeviceRGB"), drawing);
    let form_drawing = "1000 0 0 1000 0 0 cm /Im Do";
    let form = format!(
        "<< /Type /XObject /Subtype /Form /BBox [0 0 1000 1000] /Group << /S /Transparency /CS /DeviceRGB >> /Resources << {} >> /Length {} >>\nstream\n{form_drawing}\nendstream",
        resources(&mixed),
        form_drawing.len()
    );
    let spot = if luminosity_mask {
        let state = format!("/ExtGState << /Mask << /SMask << /S /Luminosity /G {} 0 R >> >> >>", base + 6);
        stream(&state, "1000 0 d0 /Mask gs 0 0 1000 1000 re f")
    } else {
        stream(&resources(&mixed), drawing)
    };
    import_with_report(&pdf_with(&[page], &[&image, &tint, alpha, &font, &rgb, &spot, &form, &cmap], None), &ImportOptions::default()).unwrap()
}

#[test]
fn type3_graphics_state_font_reports_masked_image_plate_loss() {
    for luminosity_mask in [false, true] {
        let report = type3_shared_named_image("/GS gs", "b", luminosity_mask, false, TYPE3_DIFFERENCES);
        assert!(
            report.warnings.iter().any(|warning| warning.contains("mixed DeviceN") && warning.contains("graphics state")),
            "{:?}",
            report.warnings
        );
    }
}

#[test]
fn type3_procedures_with_the_same_unicode_report_their_own_inks() {
    for font in ["/F 20 Tf", "/GS gs"] {
        for (text, mixed) in [("a", false), ("b", true), ("ab", true), ("ba", true)] {
            let report = type3_shared_named_image(font, text, false, true, TYPE3_DIFFERENCES);
            assert_eq!(report.warnings.iter().any(|warning| warning.contains("mixed DeviceN")), mixed, "{font}, {text}: {:?}", report.warnings);
            assert!(!report.warnings.iter().any(|warning| warning.contains("conflicting nested resource")), "{font}, {text}: {:?}", report.warnings,);
        }
    }
}

#[test]
fn type3_base_encodings_bind_the_displayed_procedure() {
    for (encoding, rgb, spot) in [
        ("/WinAnsiEncoding", r"\351", r"\361"),
        ("<< /BaseEncoding /MacRomanEncoding /Differences [97 /b] >>", r"\216", "a"),
        ("/StandardEncoding", "a", "b"),
        ("/MacExpertEncoding", "a", r"\202"),
    ] {
        for (text, mixed) in [(rgb, false), (spot, true)] {
            let report = type3_shared_named_image("/F 20 Tf", text, false, true, encoding);
            assert_eq!(report.warnings.iter().any(|w| w.contains("mixed DeviceN")), mixed, "{encoding}, {text}: {:?}", report.warnings);
            assert!(!report.warnings.iter().any(|w| w.contains("conflicting nested resource")), "{encoding}, {text}: {:?}", report.warnings);
        }
    }
}

#[test]
fn inherited_type3_font_uses_resources_at_text_show() {
    let base = first_extra(1);
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let mixed = format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", base + 1);
    let image = format!(
        "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /Ink /BitsPerComponent 8 /Filter /ASCIIHexDecode /SMask {} 0 R /Length 13 >>\nstream\nFF000000FF00>\nendstream",
        base + 2,
    );
    let alpha = "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 5 >>\nstream\n0080>\nendstream";
    let font = format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a {} 0 R >> /Encoding << /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] >>",
        base + 4,
    );
    let drawing = "1000 0 d0 1000 0 0 1000 0 0 cm /Im Do";
    let glyph = format!("<< /Length {} >>\nstream\n{drawing}\nendstream", drawing.len());
    for (space, mode, warn) in [("/DeviceRGB", 0, false), (mixed.as_str(), 0, true), (mixed.as_str(), 3, false)] {
        for (select, show) in [("/F 20 Tf", "(a) Tj"), ("/GS gs", "[10 (a)] TJ"), ("/F 20 Tf", "(a) '"), ("/GS gs", "0 0 (a) \"")] {
            let content = format!("BT {mode} Tr 10 TL 10 30 Td {show} ET");
            let form = format!(
                "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /ColorSpace << /Ink {space} >> /XObject << /Im {base} 0 R >> >> /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            );
            // The fallback font inside q/Q must leave the original Type 3 font selected.
            let page = PdfPage {
                resources: format!(
                    "/Font << /F {} 0 R >> /ExtGState << /GS << /Font [{} 0 R 20] >> >> /ColorSpace << /Ink /DeviceRGB >> /XObject << /Im {base} 0 R /Form {} 0 R >>",
                    base + 3,
                    base + 3,
                    base + 5
                ),
                ..PdfPage::new(100.0, 100.0, &format!("BT {select} q /Missing 20 Tf Q 10 10 Td (a) Tj ET /Form Do"))
            };
            let report =
                import_with_report(&pdf_with(&[page], &[&image, &tint, alpha, &font, &glyph, &form], None), &ImportOptions::default()).unwrap();
            assert_eq!(report.warnings.iter().any(|w| w.contains("mixed DeviceN")), warn, "{space}, {select}, {show}: {:?}", report.warnings);
            assert!(!report.warnings.iter().any(|w| w.contains("conflicting nested resource")), "{:?}", report.warnings);
        }
    }
}

#[test]
fn luminosity_mask_diagnostics_exclude_alpha_mask_resources() {
    shared_mask_diagnostics("Alpha", "/Mask gs 0 0 100 100 re f", false);
}

#[test]
fn luminosity_mask_diagnostics_ignore_a_cleared_scope() {
    for draw in ["/Mask gs /Clear gs 0 0 100 100 re f", "q /Mask gs Q 0 0 100 100 re f"] {
        shared_mask_diagnostics("Luminosity", draw, false);
    }
    shared_mask_diagnostics("Luminosity", "/Mask gs q /Clear gs Q 0 0 100 100 re f", true);
}

#[track_caller]
fn shared_mask_diagnostics(first_kind: &str, first_draw: &str, paints_with_first_mask: bool) {
    let base = first_extra(1);
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let mixed = format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", base + 1);
    let image = "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /Ink /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 13 >>\nstream\nFF000000FF00>\nendstream";
    let drawing = "100 0 0 100 0 0 cm /Im Do";
    let group = format!(
        "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >> /Length {} >>\nstream\n{drawing}\nendstream",
        drawing.len()
    );
    for (alpha, luminosity, warn) in [(mixed.as_str(), "/DeviceRGB", false), ("/DeviceRGB", mixed.as_str(), true)] {
        let form = |kind, space, draw: &str| {
            format!(
                "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /ColorSpace << /Ink {space} >> /XObject << /Im {base} 0 R >> /ExtGState << /Mask << /SMask << /S /{kind} /G {} 0 R >> >> /Clear << /SMask /None >> >> >> /Length {} >>\nstream\n{draw}\nendstream",
                base + 2,
                draw.len()
            )
        };
        let alpha = form(first_kind, alpha, first_draw);
        let luminosity = form("Luminosity", luminosity, "/Mask gs 0 0 100 100 re f");
        let page =
            PdfPage { resources: format!("/XObject << /A {} 0 R /L {} 0 R >>", base + 3, base + 4), ..PdfPage::new(100.0, 100.0, "/A Do /L Do") };
        let report = import_with_report(&pdf_with(&[page], &[image, &tint, &group, &alpha, &luminosity], None), &ImportOptions::default()).unwrap();
        assert_eq!(report.warnings.iter().any(|warning| warning.contains("mixed DeviceN")), warn || paints_with_first_mask, "{:?}", report.warnings);
        assert!(!report.warnings.iter().any(|warning| warning.contains("conflicting nested resource")), "{:?}", report.warnings);
    }
}

#[test]
fn type3_unused_glyph_does_not_report_image_plate_loss() {
    let report = type3_shared_named_image("/F 20 Tf", "a", false, false, TYPE3_DIFFERENCES);
    assert!(
        !report.warnings.iter().any(|warning| warning.contains("its inks could not be preserved") || warning.contains("mixed DeviceN")),
        "{:?}",
        report.warnings
    );
    let report = type3_shared_named_image("/F 20 Tf", "ab", false, false, TYPE3_DIFFERENCES);
    assert!(report.warnings.iter().any(|warning| warning.contains("mixed DeviceN") && warning.contains("graphics state")), "{:?}", report.warnings);
}

#[test]
fn named_mask_images_use_the_mask_scope_for_plate_loss() {
    let base = first_extra(1);
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let mixed = format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", base + 1);
    let image = format!(
        "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /Ink /BitsPerComponent 8 /Filter /ASCIIHexDecode /SMask {} 0 R /Length 13 >>\nstream\nFF000000FF00>\nendstream",
        base + 2
    );
    let alpha = "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 5 >>\nstream\n0080>\nendstream";
    for (mode, space, warn) in [("Luminosity", mixed.as_str(), true), ("Luminosity", "/DeviceRGB", false), ("Alpha", mixed.as_str(), false)] {
        let drawing = "20 0 0 20 0 0 cm /Im Do";
        let form = format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 20 20] /Group << /S /Transparency /CS /DeviceRGB >> /Resources << /ColorSpace << /Ink {space} >> /XObject << /Im {base} 0 R >> >> /Length {} >>\nstream\n{drawing}\nendstream",
            drawing.len()
        );
        let page = PdfPage {
            resources: format!(
                "/ColorSpace << /Ink /DeviceRGB >> /XObject << /Im {base} 0 R >> /ExtGState << /GS << /SMask << /S /{mode} /G {} 0 R >> >> >>",
                base + 3
            ),
            ..PdfPage::new(100.0, 100.0, "q 20 0 0 20 30 30 cm /Im Do Q /GS gs 0 0 20 20 re f")
        };
        let report = import_with_report(&pdf_with(&[page], &[&image, &tint, alpha, &form], None), &ImportOptions::default()).unwrap();
        assert_eq!(
            report.warnings.iter().any(|warning| warning.contains("mixed DeviceN") && warning.contains("graphics state")),
            warn,
            "{mode} / {space}: {:?}",
            report.warnings
        );
    }
}

/// A cell's aliases belong to its own resources, independently of page aliases and image decoding.
#[test]
fn named_pattern_images_report_plate_loss_before_decoding_masks() {
    let base = first_extra(1);
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    for (space, samples, mask, mixed) in [
        (format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", base + 1), "FF0000FF", "0080", true),
        (format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", base + 1), "FF0000FF", "", true),
        (format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", base + 1), "", "0080", true),
        ("/DeviceRGB".into(), "FF000000FF00", "0080", false),
    ] {
        for form in [false, true] {
            let image = format!(
                "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /CellInk /BitsPerComponent 8 /Filter /ASCIIHexDecode /SMask {} 0 R /Length {} >>\nstream\n{samples}>\nendstream",
                base + 2,
                samples.len() + 1
            );
            let alpha = format!(
                "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length {} >>\nstream\n{mask}>\nendstream",
                mask.len() + 1
            );
            let cell_resources = format!("/ColorSpace << /CellInk {space} >> /XObject << /Im {base} 0 R >>");
            let drawing = "q 10 0 0 10 0 0 cm /Im Do Q";
            let form_object = format!(
                "<< /Subtype /Form /BBox [0 0 10 10] /Resources << {cell_resources} >> /Length {} >>\nstream\n{drawing}\nendstream",
                drawing.len()
            );
            let (resources, content) = if form { (format!("/XObject << /Fm {} 0 R >>", base + 4), "/Fm Do") } else { (cell_resources, drawing) };
            let pattern = format!(
                "<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << {resources} >> /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            );
            let page_forms = ["/DeviceGray", "/DeviceRGB"].map(|space| format!(
                "<< /Subtype /Form /BBox [0 0 10 10] /Resources << /ColorSpace << /CellInk {space} >> /XObject << /Im {base} 0 R >> >> /Length {} >>\nstream\n{drawing}\nendstream",
                drawing.len()
            ));
            let page = PdfPage {
                // The page walk sees conflicting resolutions for the same image outside the cell.
                resources: format!("/Pattern << /P {} 0 R >> /XObject << /Gray {} 0 R /Rgb {} 0 R >>", base + 3, base + 5, base + 6),
                ..PdfPage::new(100.0, 100.0, "/Gray Do /Rgb Do /Pattern cs /P scn 0 0 20 20 re f")
            };
            let objects = [&image, &tint, &alpha, &pattern, &form_object, &page_forms[0], &page_forms[1]].map(String::as_str);
            let r = import_with_report(&pdf_with(&[page], &objects, None), &ImportOptions::default()).unwrap();
            assert_eq!(
                r.warnings.iter().any(|w| w.contains("mixed DeviceN") && w.contains("alternate appearance")),
                mixed,
                "form={form}, samples={samples}, mask={mask}: {:?}",
                r.warnings
            );
            assert!(r.document.swatch("SpotRed").is_none());
            assert_eq!(r.document.patterns.len(), 1);
            if !samples.is_empty() && mask == "0080" {
                let mut alpha = Vec::new();
                for node in &r.document.patterns[0].art {
                    node.walk(&mut |node| {
                        if let NodeKind::Image(image) = &node.kind {
                            let blob = &r.document.images[&image.key];
                            assert!(!blob.is_separated());
                            let rgba = image::load_from_memory(&blob.bytes).unwrap().to_rgba8();
                            alpha.extend(rgba.pixels().map(|pixel| pixel.0[3]));
                        }
                    });
                }
                assert_eq!(alpha, [0, 128], "the RGB fallback keeps the image's alpha");
            }
        }
    }
}

#[test]
fn hidden_page_images_do_not_contribute_image_color_spaces() {
    let base = first_extra(1);
    let group_id = base + 1;
    let image = format!(
        "<< /Subtype /Image /OC {group_id} 0 R /Width 1 /Height 1 /ColorSpace /Ink /BitsPerComponent 8 /Length 3 >>
stream
xyz
endstream"
    );
    let group = "<< /Type /OCG /Name (Image visibility) >>";
    for (listed, count) in [("OFF", 0), ("ON", 2)] {
        let catalog = format!("/OCProperties << /OCGs [{group_id} 0 R] /D << /{listed} [{group_id} 0 R] >> >>");
        let page = PdfPage {
            resources: format!("/ColorSpace << /Ink /DeviceRGB >> /Properties << /Hide {group_id} 0 R >> /XObject << /I {base} 0 R >>"),
            ..PdfPage::new(10.0, 10.0, "/I Do /OC /Hide BDC BI /W 1 /H 1 /CS /Ink /BPC 8 /F /AHx ID FF0000> EI EMC")
        };
        let bytes = vectorcraft_testkit::pdf::pdf_with_catalog(&[page], &[&image, group], &catalog, None);
        let pdf = Pdf::new(Arc::new(bytes)).unwrap();
        let mut ocgs = crate::import_scan::Ocgs::read(&pdf);
        let mut fonts = crate::import_scan::FontNames::new();
        let scan = crate::import_scan::scan_page(&pdf.pages()[0], &mut ocgs, false, &mut fonts, 1024, Chunks::default()).unwrap();
        assert_eq!(scan.image_spaces.len(), count, "optional content {listed}");
    }
}

#[test]
fn view_usage_controls_named_devicen_image_warnings_with_layers_disabled() {
    use vectorcraft_testkit::pdf::pdf_with_catalog;

    let base = first_extra(1);
    let group = base + 2;
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    for (listed, view, event, category, visible) in [
        ("OFF", "ON", "View", "View", true),
        ("ON", "OFF", "View", "View", false),
        ("OFF", "ON", "Print", "View", false),
        ("ON", "OFF", "View", "Zoom", true),
    ] {
        let ocg = format!("<< /Type /OCG /Name (Image) /Usage << /View << /ViewState /{view} >> >> >>");
        let application = format!("<< /Event /{event} /Category [/{category}] /OCGs [{group} 0 R] >>");
        let catalog = format!("/OCProperties << /OCGs [{group} 0 R] /D << /{listed} [{group} 0 R] /AS [{} 0 R] >> >>", base + 3);
        for (attachment, content) in [
            ("image", "q 10 0 0 10 0 0 cm /Im Do Q"),
            ("marked content", "q 10 0 0 10 0 0 cm /OC /Layer BDC /Im Do EMC Q"),
            ("form", "q 10 0 0 10 0 0 cm /Form Do Q"),
        ] {
            let oc = format!("/OC {group} 0 R");
            let image_oc = if attachment == "image" { &oc } else { "" };
            let image = format!(
                "<< /Subtype /Image {image_oc} /Width 1 /Height 1 /ColorSpace /Ink /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 5 >>\nstream\n4080>\nendstream"
            );
            let form = format!("<< /Subtype /Form /BBox [0 0 1 1] {oc} /Length 6 >>\nstream\n/Im Do\nendstream");
            let page = PdfPage {
                resources: format!(
                    "/ColorSpace << /Ink [/DeviceN [/Black /Spot] /DeviceCMYK {} 0 R] >> /Properties << /Layer {group} 0 R >> /XObject << /Im {base} 0 R /Form {} 0 R >>",
                    base + 1,
                    base + 4,
                ),
                ..PdfPage::new(10.0, 10.0, content)
            };
            let bytes = pdf_with_catalog(&[page], &[&image, &tint, &ocg, &application, &form], &catalog, None);
            let report = import_with_report(&bytes, &ImportOptions { layers: false, ..ImportOptions::default() }).unwrap();
            let images = image_blobs(&report.document);
            assert_eq!(images.len(), usize::from(visible), "{attachment} /{listed} /{view} /{event} /{category}");
            // The pinned interpreter does not resolve named color spaces on image XObjects
            // for ink decoding. The scan can still identify and report the loss of those plates.
            assert_eq!(
                report.warnings.iter().filter(|warning| warning.contains("mixed DeviceN")).count(),
                usize::from(visible),
                "{attachment} /{listed} /{view} /{event} /{category}: {:?}",
                report.warnings,
            );
        }
    }
}

#[test]
fn hidden_pattern_forms_do_not_report_mixed_ink_for_a_visible_rgb_image() {
    let base = first_extra(1);
    let image = "<< /Subtype /Image /Width 1 /Height 1 /ColorSpace /Ink /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 7 >>
stream
FF0000>
endstream";
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let mixed = format!("[/DeviceN [/Black /Spot] /DeviceCMYK {} 0 R]", base + 1);
    let rgb = "/DeviceRGB";
    let group_id = base + 5;
    let form = |space: &str, optional: &str| {
        format!(
            "<< /Subtype /Form /BBox [0 0 1 1] {optional} /Resources << /ColorSpace << /Ink {space} >> /XObject << /Im {base} 0 R >> >> /Length 6 >>
stream
/Im Do
endstream"
        )
    };
    for (attachment, on, auto) in [
        ("marked", false, false),
        ("form", false, false),
        ("image", false, false),
        ("membership", false, false),
        ("invalid membership", false, false),
        ("marked", true, false),
        ("form", true, false),
        ("image", true, false),
        ("membership", true, false),
        ("membership", true, true),
        ("marked", false, true),
    ] {
        let attach_to_form = matches!(attachment, "form" | "membership" | "invalid membership");
        let group_key = if matches!(attachment, "membership" | "invalid membership") { group_id + 1 } else { group_id };
        let optional = if attach_to_form { format!("/OC {group_key} 0 R") } else { String::new() };
        let membership = if attachment == "invalid membership" {
            format!("<< /Type /OCMD /OCGs [{group_id} 0 R] /P /AnyOn /VE [/Not {group_id} 0 R 999 0 R] >>")
        } else {
            format!("<< /Type /OCMD /OCGs [{group_id} 0 R] /P /AllOff /VE [/And {group_id} 0 R [/Or {group_id} 0 R]] >>")
        };
        let mixed_form = form(&mixed, &optional);
        let rgb_form = form(rgb, "");
        let drawing = if attachment == "marked" { "q /OC /Hidden BDC /Span BMC /Mixed Do EMC EMC Q /Rgb Do" } else { "/Mixed Do /Rgb Do" };
        let cell = format!(
            "<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 /Resources << /Properties << /Hidden {group_id} 0 R >> /XObject << /Mixed {} 0 R /Rgb {} 0 R >> >> /Length {} >>
stream
{drawing}
endstream",
            base + 2, base + 3, drawing.len(),
        );
        let listed = if on != auto { "ON" } else { "OFF" };
        let view = if on { "ON" } else { "OFF" };
        let group = format!("<< /Type /OCG /Name (Mixed ink) /Usage << /View << /ViewState /{view} >> >> >>");
        let application = if auto { format!("/AS [<< /Event /View /Category [/View] /OCGs [{group_id} 0 R] >>]") } else { String::new() };
        let catalog = format!("/OCProperties << /OCGs [{group_id} 0 R] /D << /{listed} [{group_id} 0 R] {application} >> >>");
        let page =
            PdfPage { resources: format!("/Pattern << /P {} 0 R >>", base + 4), ..PdfPage::new(10.0, 10.0, "/Pattern cs /P scn 0 0 5 5 re f") };
        let tagged_image = image.replacen("<< ", &format!("<< /OC {group_id} 0 R "), 1);
        let image = if attachment == "image" { tagged_image.as_str() } else { image };
        let bytes =
            vectorcraft_testkit::pdf::pdf_with_catalog(&[page], &[image, &tint, &mixed_form, &rgb_form, &cell, &group, &membership], &catalog, None);
        let report = import_with_report(&bytes, &ImportOptions { layers: false, ..ImportOptions::default() }).unwrap();
        if attachment != "image" || on {
            assert_eq!(report.document.patterns.len(), 1);
        }
        assert_eq!(
            report.warnings.iter().any(|warning| warning.contains("mixed DeviceN")),
            on,
            "attachment {attachment}, visible {on}, automatic View override {auto}: {:?}",
            report.warnings,
        );
    }
}

/// A glyph that the scan can't read leaves the color space of its image unresolved, whether the image has a mask
/// or not.
#[test]
fn type3_probe_budget_does_not_hide_masked_image_plate_loss() {
    use crate::import_scan::{TEST_MAX_NESTED_CONTENT, UNRESOLVED_IMAGE_SPACE};

    let base = first_extra(1);
    let image = format!(
        "<< /Subtype /Image /Width 1 /Height 1 /ColorSpace /Ink /BitsPerComponent 8 /Filter /ASCIIHexDecode /SMask {} 0 R /Length 5 >>\nstream\n4080>\nendstream",
        base + 2,
    );
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let alpha = "<< /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 3 >>\nstream\n80>\nendstream";
    let font = format!(
        "<< /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a {} 0 R >> /Encoding << /Differences [97 /a] >> >>",
        base + 4,
    );
    let drawing = "1000 0 d0 1000 0 0 1000 0 0 cm /Im Do";
    let glyph = format!(
        "<< /Resources << /ColorSpace << /Ink [/DeviceN [/Black /Spot] /DeviceCMYK {} 0 R] >> /XObject << /Im {base} 0 R >> >> /Length {} >>\nstream\n{drawing}\nendstream",
        base + 1,
        drawing.len(),
    );
    let page = PdfPage { resources: format!("/Font << /F {} 0 R >>", base + 3), ..PdfPage::new(50.0, 50.0, "BT /F 20 Tf 5 5 Td (a) Tj ET") };
    let bytes = pdf_with(&[page], &[&image, &tint, alpha, &font, &glyph], None);
    for (budget, expected) in
        [(drawing.len() - 1, UNRESOLVED_IMAGE_SPACE), (drawing.len(), "Type 3 glyph images"), (2 * drawing.len(), "graphics state")]
    {
        let old = TEST_MAX_NESTED_CONTENT.replace(budget);
        let report = crate::import::read(&bytes, &ImportOptions::default());
        TEST_MAX_NESTED_CONTENT.set(old);
        let report = report.unwrap();
        let warnings: Vec<_> = report.warnings.iter().filter(|w| w.contains("mixed DeviceN") || *w == UNRESOLVED_IMAGE_SPACE).collect();
        assert_eq!(warnings.len(), 1, "{budget}: {:?}", report.warnings);
        assert!(warnings[0].contains(expected), "{budget}: {:?}", report.warnings);
    }
}

/// Past the limit of the scan, the interpreter tells the color space that an inline image names, unless it can't
/// decode the image or its declared size exceeds the pixel limit for checking its inks.
#[test]
fn an_inline_image_past_the_scan_limit_reports_only_mixed_inks() {
    use crate::import_scan::{MIXED_NESTED_IMAGE, TEST_MAX_NESTED_CONTENT, UNRESOLVED_IMAGE_SPACE};

    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let mixed = format!("[/DeviceN [/Black /Spot] /DeviceCMYK {} 0 R]", first_extra(1));
    for (size, space, filter, samples, expected) in [
        ("/W 1 /H 1", mixed.as_str(), "/AHx", "4080", Some(MIXED_NESTED_IMAGE)),
        ("/W 1 /H 1", "/DeviceRGB", "/AHx", "FF0000", None),
        ("/W 1 /H 1", "/DeviceRGB", "[/AHx /DCT]", "FFD8", Some(UNRESOLVED_IMAGE_SPACE)),
        ("/W 1 /H 4194305", mixed.as_str(), "/AHx", "4080", Some(UNRESOLVED_IMAGE_SPACE)),
    ] {
        let drawing = format!("q 10 0 0 10 0 0 cm BI {size} /CS /Ink /BPC 8 /F {filter} ID {samples}> EI Q");
        let cell = tiling_cell(&format!("/ColorSpace << /Ink {space} >>"), &drawing);
        let page = PdfPage {
            resources: format!("/Pattern << /P {} 0 R >>", first_extra(1) + 1),
            ..PdfPage::new(50.0, 50.0, "/Pattern cs /P scn 0 0 20 20 re f")
        };
        let bytes = pdf_with(&[page], &[&tint, &cell], None);
        let old = TEST_MAX_NESTED_CONTENT.replace(drawing.len() - 1);
        let report = crate::import::read(&bytes, &ImportOptions::default());
        TEST_MAX_NESTED_CONTENT.set(old);
        let warnings = report.unwrap().warnings;
        let found: Vec<_> = warnings.iter().map(String::as_str).filter(|w| [MIXED_NESTED_IMAGE, UNRESOLVED_IMAGE_SPACE].contains(w)).collect();
        assert_eq!(found, expected.as_slice(), "{size}, {space}, {filter}: {warnings:?}");
    }
}

/// An image names a color space. The second time it is drawn, in another cell, in a form in the cell or in another
/// glyph, the resources there can give the name to another space. Where the scan leaves that out, the color space
/// is unresolved.
#[test]
fn a_color_space_known_in_one_scope_is_unresolved_in_art_that_was_not_read() {
    use crate::import_scan::{MIXED_NESTED_IMAGE, TEST_MAX_NESTED_CONTENT, UNRESOLVED_IMAGE_SPACE};

    let base = first_extra(1);
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let image =
        "<< /Subtype /Image /Width 1 /Height 1 /ColorSpace /Ink /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 7 >>\nstream\n4080C0>\nendstream";
    let drawing = "q 5 0 0 10 0 0 cm /Im Do Q";
    let with_form = format!("{drawing} q 1 0 0 1 5 0 cm /Fm Do Q");
    let glyph = "1000 0 d0 1000 0 0 1000 0 0 cm /Im Do";
    let mixed = format!("[/DeviceN [/Black /Spot] /DeviceCMYK {base} 0 R]");
    let rgb = "/DeviceRGB";
    let resources = |space: &str| format!("/ColorSpace << /Ink {space} >> /XObject << /Im {} 0 R >>", base + 1);
    let stream = |entries: &str, space: &str, content: &str| {
        format!("<< {entries} /Resources << {} >> /Length {} >>\nstream\n{content}\nendstream", resources(space), content.len())
    };
    let page = |resources: String, content| PdfPage { resources, ..PdfPage::new(50.0, 50.0, content) };
    for (space, all_read, expected) in
        [(mixed.as_str(), false, Some(UNRESOLVED_IMAGE_SPACE)), (mixed.as_str(), true, Some(MIXED_NESTED_IMAGE)), (rgb, true, None)]
    {
        // Each with the length of what is read before the second drawing.
        let cases = [
            (
                "two cells",
                page(format!("/Pattern << /P {} 0 R /Q {} 0 R >>", base + 2, base + 3), "/Pattern cs /P scn 0 0 20 20 re f /Q scn 20 0 20 20 re f"),
                vec![tiling_cell(&resources(rgb), drawing), tiling_cell(&resources(space), drawing)],
                drawing.len(),
            ),
            (
                "a form in a cell",
                page(format!("/Pattern << /P {} 0 R >>", base + 2), "/Pattern cs /P scn 0 0 20 20 re f"),
                vec![
                    tiling_cell(&format!("/ColorSpace << /Ink {rgb} >> /XObject << /Im {} 0 R /Fm {} 0 R >>", base + 1, base + 3), &with_form),
                    stream("/Subtype /Form /BBox [0 0 5 10]", space, drawing),
                ],
                with_form.len(),
            ),
            (
                "two glyphs",
                page(format!("/Font << /F {} 0 R >>", base + 2), "BT /F 20 Tf 5 5 Td (AB) Tj ET"),
                vec![
                    format!(
                        "<< /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] \
                         /CharProcs << /A {} 0 R /B {} 0 R >> /Encoding << /Differences [65 /A /B] >> \
                         /FirstChar 65 /LastChar 66 /Widths [1000 1000] >>",
                        base + 3,
                        base + 4,
                    ),
                    stream("", rgb, glyph),
                    stream("", space, glyph),
                ],
                glyph.len(),
            ),
        ];
        for (case, page, art, first) in cases {
            let extra: Vec<&str> = [tint.as_str(), image].into_iter().chain(art.iter().map(String::as_str)).collect();
            let bytes = pdf_with(&[page], &extra, None);
            let old = TEST_MAX_NESTED_CONTENT.replace(if all_read { 1024 } else { first });
            let report = crate::import::read(&bytes, &ImportOptions::default());
            TEST_MAX_NESTED_CONTENT.set(old);
            let warnings = report.unwrap().warnings;
            let found: Vec<_> = warnings.iter().map(String::as_str).filter(|w| [MIXED_NESTED_IMAGE, UNRESOLVED_IMAGE_SPACE].contains(w)).collect();
            assert_eq!(found, expected.as_slice(), "{case}, {space}, all read {all_read}: {warnings:?}");
        }
    }
}

/// A tiling pattern of 10 × 10 pt with `resources` whose cell draws `content`.
fn tiling_cell(resources: &str, content: &str) -> String {
    format!(
        "<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << {resources} >> /Length {} >>\nstream\n{content}\nendstream",
        content.len()
    )
}

/// An image mask paints with the pattern of fills, on the page and in a cell: the images in the cell of that
/// pattern lose their inks as they do in one that fills a path.
#[test]
fn named_images_report_plate_loss_in_the_cell_that_paints_an_image_mask() {
    use crate::import_scan::MIXED_NESTED_IMAGE;

    let base = first_extra(1);
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let image =
        "<< /Subtype /Image /Width 1 /Height 1 /ColorSpace /Ink /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 5 >>\nstream\n4080>\nendstream";
    let stencil =
        "<< /Subtype /Image /Width 1 /Height 1 /ImageMask true /BitsPerComponent 1 /Filter /ASCIIHexDecode /Length 3 >>\nstream\n00>\nendstream";
    let mixed = format!("[/DeviceN [/Black /Spot] /DeviceCMYK {base} 0 R]");
    let painted =
        ["/Stencil Do", "BI /W 1 /H 1 /IM true /BPC 1 /F /AHx ID 00> EI"].map(|mask| format!("/Pattern cs /P scn q 10 0 0 10 0 0 cm {mask} Q"));
    for (space, loses) in [(mixed.as_str(), true), ("/DeviceRGB", false)] {
        let cell = tiling_cell(&format!("/ColorSpace << /Ink {space} >> /XObject << /Im {} 0 R >>", base + 1), "q 10 0 0 10 0 0 cm /Im Do Q");
        let resources = format!("/Pattern << /P {} 0 R /Outer {} 0 R >> /XObject << /Stencil {} 0 R >>", base + 3, base + 4, base + 2);
        for mask in &painted {
            let outer = tiling_cell(&resources, mask);
            for content in [mask.as_str(), "/Pattern cs /Outer scn 0 0 20 20 re f"] {
                let page = PdfPage { resources: resources.clone(), ..PdfPage::new(50.0, 50.0, content) };
                let bytes = pdf_with(&[page], &[&tint, image, stencil, &cell, &outer], None);
                let warnings = import_with_report(&bytes, &ImportOptions::default()).unwrap().warnings;
                assert_eq!(warnings.iter().any(|w| w == MIXED_NESTED_IMAGE), loses, "{space}, {mask}, {content}: {warnings:?}");
            }
        }
    }
}

#[test]
fn type3_binding_only_probes_displayed_procedures_with_ink_diagnostics() {
    use craft::pdf::interpret::{InterpreterCache, InterpreterSettings};

    let base = first_extra(1);
    let image = "<< /Subtype /Image /Width 1 /Height 1 /ColorSpace /Ink /BitsPerComponent 8 /Length 0 >>
stream

endstream";
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let glyph = |mixed| {
        let drawing = "1000 0 d0 /Im Do";
        let space = if mixed { format!("[/DeviceN [/Black /Spot] /DeviceCMYK {} 0 R]", base + 1) } else { "/DeviceRGB".into() };
        format!(
            "<< /Resources << /ColorSpace << /Ink {space} >> /XObject << /Im {base} 0 R >> >> /Length {} >>
stream
{drawing}
endstream",
            drawing.len()
        )
    };
    for widths in ["", "/FirstChar 65 /LastChar 68 /Widths [1000 1000 1000 1000]"] {
        let font = format!(
            "<< /Subtype /Type3 /FontBBox [0 0 1000 1000] /CharProcs << /A {} 0 R /B {} 0 R /C {} 0 R >> /Encoding << /Differences [65 /A /B /C /A] >> {widths} >>",
            base + 2,
            base + 3,
            base + 4,
        );
        let page = PdfPage { resources: format!("/Font << /F {} 0 R >>", base + 5), ..PdfPage::new(10.0, 10.0, "BT /F 1 Tf (ABD) Tj ET") };
        let bytes = pdf_with(&[page], &[image, &tint, &glyph(true), &glyph(false), &glyph(true), &font], None);
        let pdf = Pdf::new(Arc::new(bytes)).unwrap();
        for (budget, bound) in [(1, 0), (1024, 1)] {
            let mut fonts = crate::import_scan::FontNames::new();
            let mut ocgs = crate::import_scan::Ocgs::read(&pdf);
            let mut scan = crate::import_scan::scan_page(&pdf.pages()[0], &mut ocgs, false, &mut fonts, budget, Chunks::default()).unwrap();
            scan.bind_type3_image_glyphs(pdf.xref(), &InterpreterCache::new(), &InterpreterSettings::default());
            assert_eq!(scan.bound_type3_glyph_count(), bound, "width table {widths:?}, stream limit {budget}");
        }
    }
}

#[test]
fn pattern_ink_diagnostics_cache_cells_and_bound_failed_reads() {
    let base = first_extra(1);
    let image = "<< /Subtype /Image /Width 1 /Height 1 /ColorSpace /Ink /BitsPerComponent 8 /Length 0 >>\nstream\n\nendstream";
    let content = "/Im Do /Pattern cs /P scn 0 0 1 1 re f";
    let pattern = format!(
        "<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 /Resources << /ColorSpace << /Ink [/DeviceN [/Black /Spot] /DeviceCMYK {} 0 R] >> /XObject << /Im {base} 0 R >> /Pattern << /P {} 0 R >> >> /Length {} >>\nstream\n{content}\nendstream",
        base + 2,
        base + 1,
        content.len()
    );
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let page = PdfPage {
        resources: format!("/Pattern << /P {} 0 R >>", base + 1),
        ..PdfPage::new(10.0, 10.0, "/Pattern cs /P scn 0 0 1 1 re f /P scn 1 1 1 1 re f")
    };
    let pdf = Pdf::new(Arc::new(pdf_with(&[page], &[image, &pattern, &tint], None))).unwrap();
    for (budget, found) in [(1, false), (1024, true)] {
        let mut ocgs = crate::import_scan::Ocgs::read(&pdf);
        let mut fonts = crate::import_scan::FontNames::new();
        let scan = crate::import_scan::scan_page(&pdf.pages()[0], &mut ocgs, false, &mut fonts, budget, Chunks::default()).unwrap();
        assert_eq!(scan.pattern_mixed_images.len(), 1, "repeated and recursive selections share one diagnostic entry");
        assert_eq!(scan.pattern_mixed_images.values().any(|read| !read.images.is_empty()), found);
        assert_eq!(scan.paints.len(), 2, "cell operations never change page alignment");
    }
}

#[test]
fn pattern_ink_diagnostics_bound_the_number_of_cached_cells() {
    let count = 4097;
    let base = first_extra(1);
    let mut resources = String::from("/Pattern << ");
    let mut content = String::from("/Pattern cs ");
    let mut objects = Vec::new();
    for i in 0..count {
        resources.push_str(&format!("/P{i} {} 0 R ", base + i));
        content.push_str(&format!("/P{i} scn 0 0 1 1 re f "));
        objects.push(format!(
            "<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 {} 1] /XStep 1 /YStep 1 /Resources << >> /Length 0 >>\nstream\n\nendstream",
            i + 1
        ));
    }
    resources.push_str(">>");
    let page = PdfPage { resources, ..PdfPage::new(10.0, 10.0, &content) };
    let objects: Vec<_> = objects.iter().map(String::as_str).collect();
    let pdf = Pdf::new(Arc::new(pdf_with(&[page], &objects, None))).unwrap();
    let mut ocgs = crate::import_scan::Ocgs::read(&pdf);
    let mut fonts = crate::import_scan::FontNames::new();
    let scan = crate::import_scan::scan_page(&pdf.pages()[0], &mut ocgs, false, &mut fonts, 1024, Chunks::default()).unwrap();
    assert!(!scan.pattern_mixed_images.is_empty());
    assert!(scan.pattern_mixed_images.len() < count);
    assert_eq!(scan.paints.len(), count);
}

#[test]
fn conflicting_duotone_colorants_alternates_and_tint_functions_remain_distinct() {
    let base = first_extra(1);
    let space = format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", base + 1);
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let other_tint = type4("{ exch dup 3 -1 roll 0 4 1 roll }", 2);
    for conflict in [
        format!("[/DeviceN [/SpotRed /Black] /DeviceCMYK {} 0 R]", base + 1),
        format!("[/DeviceN [/Black /SpotRed] /DeviceRGB {} 0 R]", base + 1),
        format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R]", base + 3),
    ] {
        let r = separation_report(&space, 2, 8, "", "FF0000FF", &[&tint, &conflict, &other_tint], "q 80 0 0 10 10 20 cm /Im1 Do Q");
        assert!(!image_blobs(&r.document)[0].0.is_separated(), "{conflict}");
        assert!(r.warnings.iter().any(|w| w.contains("mixed DeviceN")), "{conflict}: {:?}", r.warnings);
    }
}

#[test]
fn a_declined_raster_does_not_reserve_a_spot_name() {
    let base = first_extra(1);
    let red = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let cyan = type4("{ exch 0 0 3 -1 roll }", 2);
    for (samples, kept) in [("40", false), ("4080C020", true)] {
        let spaces = ["#5BRegistration#5D", "#5BRegistration#5D#202"]
            .map(|source| format!("[/DeviceN [/Black /{source}] /DeviceCMYK {} 0 R]", base + 4 + usize::from(source.ends_with("202"))));
        let image = |samples: &str, space| {
            format!(
                "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace {space} 0 R /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length {} >>\nstream\n{samples}>\nendstream",
                samples.len() + 1
            )
        };
        let images = [image(samples, base + 2), image("4080C020", base + 3)];
        let page = PdfPage {
            resources: format!("/XObject << /Im0 {base} 0 R /Im1 {} 0 R >>", base + 1),
            ..PdfPage::new(100.0, 100.0, "q 20 0 0 10 0 20 cm /Im0 Do Q q 20 0 0 10 30 20 cm /Im1 Do Q")
        };
        let bytes = pdf_with(&[page], &[&images[0], &images[1], &spaces[0], &spaces[1], &red, &cyan], None);
        let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
        let spots: Vec<_> = report.document.swatches_iter().filter(|swatch| swatch.spot).collect();
        assert_eq!(spots.len(), if kept { 2 } else { 1 });
        let cyan = spots.iter().find(|swatch| swatch.paint.color() == Some(Color::cmyk(1.0, 0.0, 0.0, 0.0))).unwrap();
        assert_eq!(cyan.name, if kept { "[Registration] 2 2" } else { "[Registration] 2" });
        assert_eq!(report.warnings.iter().any(|warning| warning.contains("mixed DeviceN")), !kept);
    }
}

#[test]
fn a_pattern_first_encountered_at_the_depth_limit_is_scanned_when_painted_directly() {
    let base = first_extra(1);
    let image = format!(
        "<< /Subtype /Image /Width 1 /Height 1 /ColorSpace /Ink /BitsPerComponent 8 /SMask {} 0 R /Filter /ASCIIHexDecode /Length 5 >>\nstream\n4080>\nendstream",
        base + 1
    );
    let mask = "<< /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 3 >>\nstream\n80>\nendstream";
    let tint = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let pattern = |resources: &str, content: &str| {
        format!(
            "<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << {resources} >> /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        )
    };
    let resources = format!("/ColorSpace << /Ink [/DeviceN [/Black /Spot] /DeviceCMYK {} 0 R] >> /XObject << /Im {base} 0 R >>", base + 2);
    let drawing = "q 10 0 0 10 0 0 cm /Im Do Q";
    let form = format!("<< /Subtype /Form /BBox [0 0 10 10] /Resources << {resources} >> /Length {} >>\nstream\n{drawing}\nendstream", drawing.len());
    let first = base + 3;
    for in_form in [false, true] {
        // The limit can be reached while entering the cell or while following its image into a form.
        let depth = usize::try_from(crate::import_scan::MAX_DEPTH).unwrap() - usize::from(in_form);
        let cell = if in_form { pattern(&format!("/XObject << /Fm {} 0 R >>", first + depth + 1), "/Fm Do") } else { pattern(&resources, drawing) };
        let chain: Vec<_> =
            (0..depth).map(|i| pattern(&format!("/Pattern << /Next {} 0 R >>", first + i + 1), "/Pattern cs /Next scn 0 0 10 10 re f")).collect();
        let mut objects = vec![image.as_str(), mask, &tint];
        objects.extend(chain.iter().map(String::as_str));
        objects.extend([cell.as_str(), &form]);
        for (paint, warn) in [("", false), ("/P scn 0 0 20 20 re f", true)] {
            let page = PdfPage {
                resources: format!("/Pattern << /Chain {first} 0 R /P {} 0 R >>", first + depth),
                ..PdfPage::new(100.0, 100.0, &format!("/Pattern cs /Chain scn 0 0 20 20 re f {paint}"))
            };
            let report = import_with_report(&pdf_with(&[page], &objects, None), &ImportOptions::default()).unwrap();
            assert_eq!(report.warnings.iter().any(|warning| warning.contains("mixed DeviceN")), warn, "in_form={in_form}: {:?}", report.warnings);
        }
    }
}

/// A DeviceN image of `names` (a Type 4 tint transform `program` into DeviceCMYK) drawn once,
/// `w` × 1 pixels of `hex` samples, with dictionary entries `more` and the objects `extra` after
/// its tint transform.
fn inks_report(names: &str, program: &str, w: u32, hex: &str, more: &str, extra: &[&str]) -> ImportReport {
    tint_report(names, &type4(program, names.split_whitespace().count()), w, hex, more, extra)
}

/// [`inks_report`] with the tint transform object `tint` written out.
fn tint_report(names: &str, tint: &str, w: u32, hex: &str, more: &str, extra: &[&str]) -> ImportReport {
    let space = format!("[/DeviceN [{names}] /DeviceCMYK {} 0 R]", first_extra(1) + 1);
    let mut objects = vec![tint];
    objects.extend_from_slice(extra);
    separation_report(&space, w, 8, more, hex, &objects, "q 80 0 0 10 10 20 cm /Im1 Do Q")
}

/// A DeviceN image of three or four inks whose tint transform copies each ink into process
/// channels of its own keeps one plate per ink in source order, as a duotone does: each plate
/// holds that ink's samples, the composite shows what the tint transform shows, and each spot ink
/// becomes a global spot swatch of the channels it prints in. Process plates and spot inks mix in
/// any order, with or without process plates.
#[test]
fn a_devicen_image_of_three_or_four_inks_keeps_its_plates() {
    struct Case {
        names: &'static str,
        program: &'static str,
        hex: &'static str,
        plates: Vec<(&'static str, Vec<u8>)>,
        spots: Vec<(&'static str, [f32; 4])>,
        composite: Vec<u8>,
    }
    let cases = [
        // (black, red, blue) → (blue, red, red, black).
        Case {
            names: "/Black /SpotRed /SpotBlue",
            program: "{ exch dup 4 -1 roll }",
            hex: "FF000000FF000000FF4080C0",
            plates: vec![("Black", vec![255, 0, 0, 64]), ("SpotRed", vec![0, 255, 0, 128]), ("SpotBlue", vec![0, 0, 255, 192])],
            spots: vec![("SpotRed", [0.0, 1.0, 1.0, 0.0]), ("SpotBlue", [1.0, 0.0, 0.0, 0.0])],
            composite: vec![0, 0, 0, 255, 0, 255, 255, 0, 255, 0, 0, 0, 192, 128, 128, 64],
        },
        // Three process plates and a spot ink in the yellow channel: (c, m, k, s) → (c, m, s, k).
        Case {
            names: "/Cyan /Magenta /Black /SpotYellow",
            program: "{ exch }",
            hex: "10203040FF0080FF",
            plates: vec![("Cyan", vec![16, 255]), ("Magenta", vec![32, 0]), ("Black", vec![48, 128]), ("SpotYellow", vec![64, 255])],
            spots: vec![("SpotYellow", [0.0, 0.0, 1.0, 0.0])],
            composite: vec![16, 32, 64, 48, 255, 0, 255, 128],
        },
        // Black and three spot inks: (k, a, b, c) → (a, b, c, k).
        Case {
            names: "/Black /SpotA /SpotB /SpotC",
            program: "{ 4 -1 roll }",
            hex: "FF00000000FF8040",
            plates: vec![("Black", vec![255, 0]), ("SpotA", vec![0, 255]), ("SpotB", vec![0, 128]), ("SpotC", vec![0, 64])],
            spots: vec![("SpotA", [1.0, 0.0, 0.0, 0.0]), ("SpotB", [0.0, 1.0, 0.0, 0.0]), ("SpotC", [0.0, 0.0, 1.0, 0.0])],
            composite: vec![0, 0, 0, 255, 255, 128, 64, 0],
        },
        // Spot inks only: (a, b, c) → (a, b, c, c).
        Case {
            names: "/SpotA /SpotB /SpotC",
            program: "{ dup }",
            hex: "FF00000000FF",
            plates: vec![("SpotA", vec![255, 0]), ("SpotB", vec![0, 0]), ("SpotC", vec![0, 255])],
            spots: vec![("SpotA", [1.0, 0.0, 0.0, 0.0]), ("SpotB", [0.0, 1.0, 0.0, 0.0]), ("SpotC", [0.0, 0.0, 1.0, 1.0])],
            composite: vec![255, 0, 0, 0, 0, 0, 255, 255],
        },
    ];
    for case in cases {
        let names = case.names;
        let w = u32::try_from(case.hex.len() / 2 / case.plates.len()).unwrap();
        let r = inks_report(names, case.program, w, case.hex, "", &[]);
        let blobs = image_blobs(&r.document);
        assert_eq!(blobs.len(), 1, "{names}");
        let (blob, colorized) = &blobs[0];
        let separated = blob.separated().unwrap_or_else(|| panic!("{names}: one native separated raster, {:?}", r.warnings));
        assert!(!colorized, "{names}: the raster carries its own inks");
        let plates: Vec<_> = separated.plates.iter().map(|p| (p.name.as_str(), p.data.clone())).collect();
        assert_eq!(plates, case.plates, "{names}: a plate per ink, in source order, with its samples");
        for (name, cmyk) in &case.spots {
            let plate = separated.plates.iter().find(|p| p.name == *name).unwrap();
            assert_eq!(plate.cmyk, *cmyk, "{names}: {name}");
        }
        assert_eq!(blob.cmyk().unwrap().data, case.composite, "{names}: the composite is what the tint transform shows");
        let mut spots: Vec<_> = r.document.swatches_iter().filter(|s| s.spot).map(|s| (s.name.clone(), s.global, s.paint.clone())).collect();
        spots.sort_by(|a, b| a.0.cmp(&b.0));
        let mut want: Vec<_> = case.spots.iter().map(|(n, [c, m, y, k])| (n.to_string(), true, Paint::solid(Color::cmyk(*c, *m, *y, *k)))).collect();
        want.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(spots, want, "{names}: a global spot swatch per spot ink");
        r.document.walk(|n| {
            if matches!(n.kind, NodeKind::Image(_)) {
                assert_eq!(n.opacity, 1.0, "{names}");
                assert!(n.extras().mask.is_none() && !n.extras().colorize_overprint, "{names}");
            }
        });
        assert!(r.warnings.iter().all(|w| !w.contains("mixed DeviceN")), "{names}: {:?}", r.warnings);
    }
}

/// A gray soft mask on an image of three inks becomes the raster's opacity mask, its plates kept.
#[test]
fn a_devicen_image_of_three_inks_keeps_its_soft_mask() {
    let mask = "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 5 >>\nstream\n0080>\nendstream";
    let more = format!("/SMask {} 0 R", first_extra(1) + 2);
    let r = inks_report("/Black /SpotRed /SpotBlue", "{ exch dup 4 -1 roll }", 2, "FF000000FF80", &more, &[mask]);
    let d = &r.document;
    let mut placed = 0;
    d.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            let separated = d.images[&im.key].separated().expect("one native separated raster");
            assert_eq!(separated.plates.iter().map(|p| p.data.clone()).collect::<Vec<_>>(), [vec![255, 0], vec![0, 255], vec![0, 128]]);
            let mask = n.extras().mask.as_ref().expect("an opacity mask");
            let NodeKind::Image(alpha) = &mask.art.kind else { panic!("raster opacity mask") };
            assert_eq!(alpha.xf, im.xf);
            assert_eq!(image::load_from_memory(&d.images[&alpha.key].bytes).unwrap().into_luma8().into_raw(), [0, 128]);
            placed += 1;
        }
    });
    assert_eq!(placed, 1);
    assert!(r.warnings.iter().all(|w| !w.contains("mixed DeviceN")), "{:?}", r.warnings);
}

/// Images of several inks whose plates can't be kept exactly open in RGB with a warning and add no
/// spot swatch: five inks (more than the four process channels a tint transform can copy them
/// into), two inks in one channel, a process ink in another plate's channel, a tint transform that
/// copies each ink alone but not the inks together, a spot ink the file defines a second way, two
/// spot inks without a process plate, which two-ink images don't keep, and tint transforms outside
/// what the two-ink proof reads: another operator, a Domain or Range other than unit intervals
/// written in place, or a dictionary over its size.
#[test]
fn a_devicen_image_of_several_inks_whose_plates_cant_be_kept_uses_its_alternate() {
    let three = "/Black /SpotRed /SpotBlue";
    let projection = "{ exch dup 4 -1 roll }";
    let other_blue = "[/Separation /SpotBlue /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 1 0 0] /N 1 >>]";
    let tint = |dict: &str, code: &str| format!("<< /FunctionType 4 {dict} /Length {} >>\nstream\n{code}\nendstream", code.len());
    let unit = "/Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]";
    let range_ref = format!("/Domain [0 1 0 1 0 1] /Range {} 0 R", first_extra(1) + 2);
    let padded = format!("{unit} /Padding ({})", "x".repeat(4096));
    for (case, names, function, w, hex, extra) in [
        ("five inks", "/Cyan /Magenta /Yellow /Black /SpotRed", type4("{ pop }", 5), 1, "1020304050", vec![]),
        // SpotRed → cyan and yellow, SpotBlue → cyan.
        ("two inks in one channel", three, type4("{ exch dup dup 5 1 roll 2 exch roll 4 2 roll }", 3), 2, "00FF0000FF00", vec![]),
        ("black in the cyan channel", three, type4("{ exch dup 4 -1 roll 4 1 roll }", 3), 2, "FF000000FF00", vec![]),
        // SpotRed swaps the cyan and black outputs, which only shows with Black or SpotBlue on too.
        (
            "inks that copy alone but not together",
            three,
            type4("{ 3 1 roll dup dup 5 2 roll 2 exch roll exch 4 1 roll }", 3),
            2,
            "FF0000FFFF00",
            vec![],
        ),
        ("conflicting spot definition", three, type4(projection, 3), 2, "FF000000FF00", vec![other_blue]),
        ("two spot inks", "/SpotRed /SpotBlue", type4("{ exch dup 0 }", 2), 2, "FF0000FF", vec![]),
        ("an operator the proof doesn't read", three, type4("{ exch dup 4 -1 roll 0 add }", 3), 2, "FF000000FF00", vec![]),
        ("no range", three, tint("/Domain [0 1 0 1 0 1]", projection), 2, "FF000000FF00", vec![]),
        ("a wider domain", three, tint("/Domain [0 2 0 1 0 1] /Range [0 1 0 1 0 1 0 1]", projection), 2, "FF000000FF00", vec![]),
        ("a range by reference", three, tint(&range_ref, projection), 2, "FF000000FF00", vec!["[0 1 0 1 0 1 0 1]"]),
        ("a dictionary over 4096 bytes", three, tint(&padded, projection), 2, "FF000000FF00", vec![]),
    ] {
        let r = tint_report(names, &function, w, hex, "", &extra);
        let blobs = image_blobs(&r.document);
        assert_eq!(blobs.len(), 1, "{case}");
        let (blob, colorized) = &blobs[0];
        assert!(!blob.is_separated() && !blob.is_cmyk() && !colorized, "{case}");
        assert!(r.document.swatches_iter().all(|s| !s.spot), "{case}");
        assert!(r.warnings.iter().any(|w| w.contains("mixed DeviceN images with unsupported ink definitions")), "{case}: {:?}", r.warnings);
    }
}

/// Two images of three inks whose spaces name the same inks and tint transform object but are
/// written apart, one with its alternate by reference, keep their plates and share each spot
/// swatch, as duotones' do.
#[test]
fn duplicate_spaces_of_three_inks_with_equivalent_alternates_keep_the_same_spots() {
    let base = first_extra(1);
    let projection = type4("{ exch dup 4 -1 roll }", 3);
    let image = |space| {
        format!(
            "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace {space} /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 13 >>\nstream\nFF000000FF00>\nendstream"
        )
    };
    let first = image(format!("[/DeviceN [/Black /SpotRed /SpotBlue] /DeviceCMYK {} 0 R]", base + 2));
    let resources = format!("/XObject << /Im1 {base} 0 R /Im2 {} 0 R >>", base + 1);
    let content = "q 80 0 0 10 10 20 cm /Im1 Do Q q 80 0 0 10 10 60 cm /Im2 Do Q";
    for alternate in ["/DeviceCMYK".to_owned(), format!("{} 0 R", base + 3)] {
        let second = image(format!("[/DeviceN [/Black  /SpotRed /SpotBlue] {alternate} {} 0 R]", base + 2));
        let page = PdfPage { resources: resources.clone(), ..PdfPage::new(100.0, 100.0, content) };
        let report = import_with_report(&pdf_with(&[page], &[&first, &second, &projection, "/DeviceCMYK"], None), &ImportOptions::default()).unwrap();
        let images = image_blobs(&report.document);
        assert_eq!(images.len(), 2);
        assert!(images.iter().all(|(image, _)| image.is_separated()), "{alternate}: {:?}", report.warnings);
        for spot in ["SpotRed", "SpotBlue"] {
            assert_eq!(report.document.swatches_iter().filter(|swatch| swatch.spot && swatch.name == spot).count(), 1, "{alternate}: {spot}");
        }
    }
}

/// The swatch names of `d`'s spot swatches, and the names of each separated image's spot plates.
fn spot_names(d: &Document) -> (Vec<String>, Vec<Vec<String>>) {
    let swatches = d.swatches_iter().filter(|s| s.spot).map(|s| s.name.clone()).collect();
    let mut plates = vec![];
    d.walk(|n| {
        if let NodeKind::Image(im) = &n.kind
            && let Some(s) = d.images[&im.key].separated()
        {
            plates.push(s.spots().map(|p| p.name.clone()).collect());
        }
    });
    (swatches, plates)
}

/// Two spot inks of one image whose names would give the same swatch name (`[Registration]`, which
/// is taken, and `[Registration] 2`) get two names, each its plate's and its swatch's.
#[test]
fn spot_inks_of_one_image_get_names_of_their_own() {
    let r = inks_report("/Black /#5BRegistration#5D /#5BRegistration#5D#202", "{ exch dup 4 -1 roll }", 1, "4080C0", "", &[]);
    let (swatches, plates) = spot_names(&r.document);
    assert_eq!(plates.len(), 1, "one separated raster: {:?}", r.warnings);
    let plates = &plates[0];
    assert_eq!(plates.len(), 2);
    assert_ne!(plates[0], plates[1]);
    assert!(plates.iter().all(|p| p != "[Registration]" && swatches.contains(p)), "{plates:?} {swatches:?}");
    assert_eq!(swatches.len(), 2, "{swatches:?}");
    assert!(r.warnings.iter().all(|w| !w.contains("mixed DeviceN")), "{:?}", r.warnings);
}

/// A spot ink of a second image whose name is the swatch name a first image's spot ink took gets
/// another name.
#[test]
fn a_spot_ink_of_a_later_image_does_not_take_an_earlier_images_name() {
    let base = first_extra(1);
    let image = |space: String, hex: &str| {
        format!(
            "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace {space} /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length {} >>\nstream\n{hex}>\nendstream",
            hex.len() + 1
        )
    };
    let first = image(format!("[/DeviceN [/Black /#5BRegistration#5D /SpotB] /DeviceCMYK {} 0 R]", base + 2), "4080C0");
    let second = image(format!("[/DeviceN [/Black /#5BRegistration#5D#202 /SpotC] /DeviceCMYK {} 0 R]", base + 2), "C08040");
    let projection = type4("{ exch dup 4 -1 roll }", 3);
    let resources = format!("/XObject << /Im1 {base} 0 R /Im2 {} 0 R >>", base + 1);
    let page = PdfPage { resources, ..PdfPage::new(100.0, 100.0, "q 80 0 0 10 10 20 cm /Im1 Do Q q 80 0 0 10 10 60 cm /Im2 Do Q") };
    let r = import_with_report(&pdf_with(&[page], &[&first, &second, &projection], None), &ImportOptions::default()).unwrap();
    let (swatches, plates) = spot_names(&r.document);
    assert_eq!(plates.len(), 2, "two separated rasters: {:?}", r.warnings);
    let all: Vec<&String> = plates.iter().flatten().collect();
    assert_eq!(all.len(), 4);
    assert!(all.iter().all(|p| swatches.contains(p)), "{all:?} {swatches:?}");
    let distinct: std::collections::HashSet<&&String> = all.iter().collect();
    assert_eq!(distinct.len(), 4, "{all:?}");
    assert_eq!(swatches.len(), 4, "{swatches:?}");
}

/// The inks of a DeviceN image of `names` (as PDF names) whose tint transform is `program`.
fn image_raster_inks(names: &str, program: &str) -> crate::import_color::RasterInks {
    let n = names.split_whitespace().count();
    let space = format!("[/DeviceN [{names}] /DeviceCMYK {} 0 R]", first_extra(1) + 1);
    let image = format!(
        "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace {space} /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length {} >>\nstream\n{}>\nendstream",
        2 * n + 1,
        "00".repeat(n)
    );
    let resources = format!("/XObject << /Im1 {} 0 R >>", first_extra(1));
    let page = PdfPage { resources, ..PdfPage::new(100.0, 100.0, "q 10 0 0 10 0 0 cm /Im1 Do Q") };
    let pdf = Pdf::new(pdf_with(&[page], &[&image, &type4(program, n)], None)).unwrap();
    let space = pdf
        .objects()
        .into_iter()
        .find_map(|o| match o {
            Object::Stream(s) => s.dict().get::<Array<'_>>(b"ColorSpace"),
            _ => None,
        })
        .unwrap();
    let names: Vec<String> = names.split_whitespace().map(|s| s.trim_start_matches('/').to_string()).collect();
    crate::import_color::Colors::new(&pdf, vec![]).mixed_raster_inks(&space, &names).expect("the image keeps its plates")
}

#[test]
fn a_cancelled_import_stops_checking_the_pixels_of_a_devicen_image_of_three_inks() {
    let inks = image_raster_inks("/Black /SpotRed /SpotBlue", "{ exch dup 4 -1 roll }");
    let samples = [0x40, 0x80, 0xC0, 0x10, 0x20, 0x30];
    assert!(inks.shows(&samples));
    let token = vectorcraft_doc::cancel::CancelToken::new();
    assert!(vectorcraft_doc::cancel::scope(&token, None, || inks.shows(&samples)));
    token.cancel();
    assert!(!vectorcraft_doc::cancel::scope(&token, None, || inks.shows(&samples)), "a cancelled check stops");
}

/// The pixels of a DeviceN image, as PDF export hands them to the PDF writer.
#[derive(Clone, Hash)]
struct Plates {
    /// A byte per colorant of `space`, interleaved.
    samples: Vec<u8>,
    alpha: Option<Vec<u8>>,
    size: (u32, u32),
    space: krilla::color::device_n::DeviceNSpace,
}

impl krilla::image::CustomImage for Plates {
    fn color_channel(&self) -> &[u8] {
        &self.samples
    }

    fn alpha_channel(&self) -> Option<&[u8]> {
        self.alpha.as_deref()
    }

    fn bits_per_component(&self) -> krilla::image::BitsPerComponent {
        krilla::image::BitsPerComponent::Eight
    }

    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn icc_profile(&self) -> Option<&[u8]> {
        None
    }

    fn color_space(&self) -> krilla::image::ImageColorspace {
        krilla::image::ImageColorspace::DeviceN
    }

    fn device_n_space(&self) -> Option<krilla::color::device_n::DeviceNSpace> {
        Some(self.space.clone())
    }
}

/// What opens from a page drawing `samples` (a byte per colorant, interleaved) as an image of
/// `size` pixels in `colorants`, written by the PDF writer.
fn written_plates(colorants: &[krilla::color::device_n::Colorant], samples: Vec<u8>, alpha: Option<Vec<u8>>, size: (u32, u32)) -> ImportReport {
    let space = krilla::color::device_n::DeviceNSpace::new(colorants.iter().cloned()).unwrap();
    let image = krilla::image::Image::from_custom(Plates { samples, alpha, size, space }, false).unwrap();
    let mut pdf = krilla::Document::new();
    let mut page = pdf.start_page_with(krilla::page::PageSettings::from_wh(100.0, 100.0).unwrap());
    let mut s = page.surface();
    s.draw_image(image, krilla::geom::Size::from_wh(80.0, 40.0).unwrap());
    s.finish();
    page.finish();
    import_with_report(&pdf.finish().unwrap(), &ImportOptions::default()).unwrap()
}

/// A spot colorant `name` that stands for `cmyk`.
fn spot_colorant(name: &str, [c, m, y, k]: [f32; 4]) -> krilla::color::device_n::Colorant {
    krilla::color::device_n::Colorant::Spot { name: name.into(), alternate: krilla::color::cmyk::Color::new_f32(c, m, y, k) }
}

/// The separated image of `r`'s one image, and its opacity mask's gray levels.
fn one_separated(r: &ImportReport) -> (Arc<vectorcraft_doc::separated::Separated>, Option<Vec<u8>>) {
    let d = &r.document;
    let mut found = vec![];
    d.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            let separated = d.images[&im.key].separated().unwrap_or_else(|| panic!("no plates: {:?}", r.warnings));
            let mask = n.extras().mask.as_ref().map(|mask| {
                let NodeKind::Image(alpha) = &mask.art.kind else { panic!("the mask is an image") };
                image::load_from_memory(&d.images[&alpha.key].bytes).unwrap().into_luma8().into_raw()
            });
            found.push((separated, mask));
        }
    });
    assert_eq!(found.len(), 1);
    found.remove(0)
}

/// The image PDF export writes for art flattened with its spot inks: compressed, its space
/// listing each spot ink's Separation space, its inks sharing process channels. Each ink opens as
/// the plate it was, and each spot ink as a swatch of its color.
#[test]
fn a_written_devicen_image_opens_with_the_plates_it_was_written_with() {
    use krilla::color::device_n::{Colorant, Process};
    let (orange, blue) = ([0.0, 0.6, 1.0, 0.0], [1.0, 0.45, 0.0, 0.2]);
    let colorants = [
        Colorant::Process(Process::Magenta),
        Colorant::Process(Process::Black),
        spot_colorant("Spot Orange", orange),
        spot_colorant("Foil Blue", blue),
    ];
    // 16 × 16 pixels, each a tint of all four inks of its own.
    let plates: [Vec<u8>; 4] = [
        (0..=255).collect(),
        (0..=255).map(|i: u8| 255 - i).collect(),
        (0..=255).map(|i: u8| (i % 16) * 17).collect(),
        (0..=255).map(|i: u8| (i / 16) * 17).collect(),
    ];
    let samples = (0..256).flat_map(|i| plates.iter().map(move |p| p[i])).collect();
    let r = written_plates(&colorants, samples, None, (16, 16));
    let (image, mask) = one_separated(&r);
    assert_eq!((image.width, image.height, mask), (16, 16, None));
    let inks: Vec<_> = image.plates.iter().map(|p| (p.name.as_str(), p.cmyk)).collect();
    assert_eq!(inks, [("Magenta", [0.0, 1.0, 0.0, 0.0]), ("Black", [0.0, 0.0, 0.0, 1.0]), ("Spot Orange", orange), ("Foil Blue", blue)]);
    for (plate, data) in image.plates.iter().zip(&plates) {
        assert_eq!(plate.data, *data, "{}", plate.name);
    }
    for (name, [c, m, y, k]) in [("Spot Orange", orange), ("Foil Blue", blue)] {
        let swatch = r.document.swatch(name).expect("a swatch of the ink");
        assert!(swatch.spot && swatch.paint == Paint::solid(Color::cmyk(c, m, y, k)), "{swatch:?}");
    }
    assert!(r.warnings.iter().all(|w| !w.contains("DeviceN")), "{:?}", r.warnings);
}

/// Two spot inks without a process ink, seen through a soft mask: the plates stay and the mask
/// becomes the image's opacity mask.
#[test]
fn a_written_image_of_two_spot_inks_keeps_its_plates_and_its_soft_mask() {
    let colorants = [spot_colorant("Gold", [0.0, 0.2, 0.8, 0.1]), spot_colorant("Leaf", [0.5, 0.0, 1.0, 0.0])];
    let r = written_plates(&colorants, vec![255, 0, 128, 64], Some(vec![255, 96]), (2, 1));
    let (image, mask) = one_separated(&r);
    assert_eq!(image.plates.iter().map(|p| (p.name.as_str(), p.data.clone())).collect::<Vec<_>>(), [("Gold", vec![255, 128]), ("Leaf", vec![0, 64])]);
    assert_eq!(mask, Some(vec![255, 96]));
}

/// A 2 × 1 image of black and SpotRed in a DeviceN space with the attributes `attributes` and the
/// tint transform `program`.
fn defined_report(attributes: &str, program: &str, bpc: u8, more: &str, hex: &str) -> ImportReport {
    let space = format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R {attributes}]", first_extra(1) + 1);
    separation_report(&space, 2, bpc, more, hex, &[&type4(program, 2)], "q 80 0 0 10 10 20 cm /Im1 Do Q")
}

/// The DeviceN attributes that define SpotRed as `cmyk` at 100 %.
fn defines_red(cmyk: &str) -> String {
    format!("<< /Colorants << /SpotRed [/Separation /SpotRed /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [{cmyk}] /N 1 >>] >> >>")
}

/// A space that defines its spot ink keeps the image's plates whatever its Decode array, sample
/// depth and mask, and when the tint transform adds the inks up where they share a channel.
#[test]
fn an_image_whose_space_defines_its_spot_ink_keeps_plates_however_its_samples_are_written() {
    let copies = "{ dup 3 -1 roll 0 4 1 roll }";
    // Half of SpotRed's tint more black, and its tint in magenta.
    let adds = "{ dup 0.5 mul 3 -1 roll add exch 0 exch 0 4 -1 roll }";
    let red = "0 1 1 0";
    for (case, cmyk, program, bpc, more, hex, plates, mask) in [
        ("a Decode array beside an Interpolate entry", red, copies, 8, "/Decode [1 0 1 0] /Interpolate true", "FF7F00FF", [[0, 255], [128, 0]], None),
        ("16 bits", red, copies, 16, "", "8000FFFF00004000", [[128, 0], [255, 64]], None),
        ("a color key", red, copies, 8, "/Mask [0 0 255 255]", "00FFFF80", [[0, 255], [255, 128]], Some(vec![0, 255])),
        ("inks added up", "0 1 0 0.5", adds, 8, "", "80804020", [[128, 64], [128, 32]], None),
    ] {
        let r = defined_report(&defines_red(cmyk), program, bpc, more, hex);
        let (image, found) = one_separated(&r);
        assert_eq!(image.plates.iter().map(|p| p.data.clone()).collect::<Vec<_>>(), plates, "{case}");
        assert_eq!(found, mask, "{case}");
        assert!(r.document.swatch("SpotRed").is_some_and(|s| s.spot), "{case}");
    }
}

/// The transform is checked at the tints the file has, not at the 8-bit amounts its plates keep.
#[test]
fn a_tint_below_one_plate_step_can_show_a_strong_alternate() {
    let program = "{ 0 gt { 1 } { 0 } ifelse dup 3 -1 roll 0 4 1 roll }";
    let r = defined_report(&defines_red("0 1 1 0"), program, 16, "", "0000000000000001");
    let blobs = image_blobs(&r.document);
    assert_eq!(blobs.len(), 1);
    let (blob, colorized) = &blobs[0];
    assert!(!blob.is_separated() && !blob.is_cmyk() && !colorized);
    assert!(r.warnings.iter().any(|w| w.contains("mixed DeviceN")), "{:?}", r.warnings);
    let rgb = image::load_from_memory(&blob.bytes).unwrap().into_rgb8().into_raw();
    assert!(rgb[..3].iter().all(|&v| v > 200), "white first, {rgb:?}");
    assert!(rgb[3] > 150 && rgb[4] < 100 && rgb[5] < 100, "red second, {rgb:?}");
}

/// A separated image can't carry the profile of an ICC-based alternate, so an image over one keeps
/// its alternate appearance even when its space defines its spot ink.
#[test]
fn an_image_over_a_cmyk_profile_uses_its_alternate() {
    let base = first_extra(1);
    let space = format!("[/DeviceN [/Black /SpotRed] [/ICCBased {} 0 R] {} 0 R {}]", base + 2, base + 1, defines_red("0 1 1 0"));
    let profile = "<< /N 4 /Alternate /DeviceCMYK /Length 0 >>\nstream\n\nendstream";
    let copies = type4("{ dup 3 -1 roll 0 4 1 roll }", 2);
    let r = separation_report(&space, 2, 8, "", "FF0000FF", &[&copies, profile], "q 80 0 0 10 10 20 cm /Im1 Do Q");
    let blobs = image_blobs(&r.document);
    assert_eq!(blobs.len(), 1);
    assert!(!blobs[0].0.is_separated());
    assert!(r.warnings.iter().any(|w| w.contains("mixed DeviceN")), "{:?}", r.warnings);
}

/// A transfer function changes how the image's alternate appearance looks, which its plates
/// wouldn't show.
#[test]
fn an_image_drawn_under_a_transfer_function_uses_its_alternate() {
    let base = first_extra(1);
    let space = format!("[/DeviceN [/Black /SpotRed] /DeviceCMYK {} 0 R {}]", base + 1, defines_red("0 1 1 0"));
    let image = format!(
        "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace {space} /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 9 >>\nstream\nFF0000FF>\nendstream"
    );
    let resources =
        format!("/XObject << /Im1 {base} 0 R >> /ExtGState << /Invert << /TR << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >> >> >>");
    for (content, kept) in [("q 80 0 0 10 10 20 cm /Im1 Do Q", true), ("q /Invert gs 80 0 0 10 10 20 cm /Im1 Do Q", false)] {
        let page = PdfPage { resources: resources.clone(), ..PdfPage::new(100.0, 100.0, content) };
        let pdf = pdf_with(&[page], &[&image, &type4("{ dup 3 -1 roll 0 4 1 roll }", 2)], None);
        let r = import_with_report(&pdf, &ImportOptions::default()).unwrap();
        let blobs = image_blobs(&r.document);
        assert_eq!(blobs.len(), 1, "{content}");
        assert_eq!(blobs[0].0.is_separated(), kept, "{content}: {:?}", r.warnings);
        assert_eq!(r.warnings.iter().any(|w| w.contains("mixed DeviceN")), !kept, "{content}: {:?}", r.warnings);
    }
}

/// Such a space isn't trusted past what it shows: a tint transform that isn't proportional between
/// 0 and 100 %, a definition of the ink in another color, one that is missing, and samples that end
/// early each leave the image its alternate appearance, with a warning and no swatch.
#[test]
fn an_image_whose_space_misdescribes_its_spot_ink_uses_its_alternate() {
    let copies = "{ dup 3 -1 roll 0 4 1 roll }";
    let (red, blue) = (defines_red("0 1 1 0"), defines_red("1 0 0 0"));
    for (case, attributes, program, hex) in [
        ("a transform that isn't proportional", red.as_str(), "{ dup dup mul 3 -1 roll 0 4 1 roll }", "0080FF00"),
        ("a color for no ink", red.as_str(), "{ dup 3 -1 roll 0.5 4 1 roll }", "FF0000FF"),
        ("another color", blue.as_str(), copies, "FF0000FF"),
        ("no definition", "<< /Colorants << >> >>", copies, "FF0000FF"),
        ("samples cut short", red.as_str(), copies, "FF0000"),
    ] {
        let r = defined_report(attributes, program, 8, "", hex);
        let blobs = image_blobs(&r.document);
        assert_eq!(blobs.len(), 1, "{case}");
        assert!(!blobs[0].0.is_separated() && !blobs[0].0.is_cmyk(), "{case}");
        assert!(r.document.swatches_iter().all(|s| !s.spot), "{case}");
        assert!(r.warnings.iter().any(|w| w.contains("mixed DeviceN")), "{case}: {:?}", r.warnings);
    }
}
