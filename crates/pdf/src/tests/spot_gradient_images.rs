//! Spot gradients written as images (dithered fills, and gradients that no shading in their inks
//! holds): images in a DeviceN space of the inks (ISO 32000-1, 8.6.6.5), whose samples are the inks'
//! tints.

use std::sync::Arc;

use craft::pdf::syntax::Pdf;
use craft::pdf::syntax::object::{Array, Name, Object, Stream};
use craft_geom::{Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::gradient::MAX_INK_IMAGE_STOPS;
use vectorcraft_color::{Color, ContourGradient, Gradient, GradientKind, GradientMethod, GradientPaint, GradientStop, Paint, Swatch};
use vectorcraft_doc::{Appearance, ColorMode, Document, Node, NodeKind, OpacityMask, StrokeGradientMode};

use crate::export::paint::registration_image_plates;
use crate::*;

const GOLD: Color = Color::Cmyk { c: 0.0, m: 0.2, y: 0.8, k: 0.1 };
const CYAN: Color = Color::Cmyk { c: 1.0, m: 0.0, y: 0.0, k: 0.0 };
const IN_PROCESS: &str = "spot colors in gradients exported as images";

/// A stop at `offset` of `tint` of the spot swatch "Gold".
fn gold(offset: f32, tint: f32) -> GradientStop {
    GradientStop { swatch: Some("Gold".into()), tint, ..GradientStop::new(offset, GOLD.tinted(tint)) }
}

/// Gold at 100% to paper white, left to right.
fn gold_to_paper() -> Vec<GradientStop> {
    vec![gold(0.0, 1.0), GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.0, 0.0))]
}

/// `n` stops of Gold, from 100% to 0% in even steps.
fn gold_steps(n: usize) -> Vec<GradientStop> {
    (0..n)
        .map(|i| {
            let offset = i as f32 / (n - 1) as f32;
            gold(offset, 1.0 - offset)
        })
        .collect()
}

fn dithered(kind: GradientKind, stops: Vec<GradientStop>) -> Gradient {
    Gradient { dither: true, ..Gradient::new(kind, stops) }
}

/// The export with `settings` of a 100-point artboard with spot swatch "Gold", any extra `swatches`,
/// and a square over all of it with `look`, whose images have a pixel a point.
fn exported(look: Appearance, settings: Value, swatches: Vec<Swatch>) -> ExportReport {
    let mut d = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
    d.raster_effects_ppi = 72.0;
    d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(GOLD), global: true, spot: true });
    d.swatches.retain(|w| swatches.iter().all(|s| s.name != w.name));
    d.swatches.extend(swatches);
    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), look);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, square).unwrap();
    let settings: PdfSettings = serde_json::from_value(settings).unwrap();
    let compatibility = if settings.standard == Standard::None { settings.compatibility } else { settings.standard.version() };
    let options = PdfOptions { settings: PdfSettings { compatibility, ..settings }, created: Some(1_700_000_000), ..Default::default() };
    export_with_report(&d, &options).unwrap()
}

/// [`exported`] of a square filled with `g`.
fn filled(g: Gradient, settings: Value) -> ExportReport {
    exported(Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(g))), Paint::None, 0.0), settings, vec![])
}

/// An image in a DeviceN space: the names of its inks, a byte for each ink of each pixel, and its
/// soft mask.
struct Plates {
    inks: Vec<String>,
    tints: Vec<u8>,
    mask: Option<Vec<u8>>,
}

impl Plates {
    /// The tints of ink `ink` in row `y` of 100 pixels.
    fn row(&self, ink: usize, y: usize) -> Vec<u8> {
        self.tints.iter().skip(y * 100 * self.inks.len() + ink).step_by(self.inks.len()).take(100).copied().collect()
    }
}

/// Every image of `pdf` in a DeviceN space.
fn plates(pdf: &[u8]) -> Vec<Plates> {
    let file = Pdf::new(Arc::new(pdf.to_vec())).unwrap();
    let mut out = vec![];
    for o in file.objects() {
        let Object::Stream(s) = o else { continue };
        let d = s.dict();
        if d.get::<Name<'_>>(b"Subtype").is_none_or(|n| n.as_ref() != b"Image") {
            continue;
        }
        let Some(space) = d.get::<Array<'_>>(b"ColorSpace") else { continue };
        let mut parts = space.flex_iter();
        if parts.next::<Name<'_>>().is_none_or(|n| n.as_ref() != b"DeviceN") {
            continue;
        }
        let names = parts.next::<Array<'_>>().unwrap();
        out.push(Plates {
            inks: names.iter::<Name<'_>>().map(|n| n.as_str().to_string()).collect(),
            tints: s.decoded().unwrap().into_owned(),
            mask: d.get::<Stream<'_>>(b"SMask").map(|m| m.decoded().unwrap().into_owned()),
        });
    }
    out
}

/// The one image of `report` in the spot ink, which has no warning that it is in process colors.
fn kept(report: &ExportReport, what: &str) -> Plates {
    let mut found = plates(&report.bytes);
    assert_eq!(found.len(), 1, "{what}: one image in its inks");
    assert!(!report.warnings.iter().any(|w| w.contains(IN_PROCESS)), "{what}: {:?}", report.warnings);
    found.remove(0)
}

/// The largest difference, in levels, between `row` and `want` at the center of each pixel, from 0 to
/// 1 across the row.
fn off(row: &[u8], want: impl Fn(f32) -> f32) -> f32 {
    assert_eq!(row.len(), 100, "a whole row");
    row.iter().zip(0u8..).map(|(&v, x)| (f32::from(v) - 255.0 * want((f32::from(x) + 0.5) / 100.0)).abs()).fold(0.0, f32::max)
}

/// A dithered gradient of a spot ink to paper white is an image in that ink alone, its tints those of
/// the gradient within the one level of dither's noise and rounding.
#[test]
fn a_dithered_spot_gradient_is_an_image_of_its_tints() {
    for kind in [GradientKind::Linear, GradientKind::Radial, GradientKind::Conic, GradientKind::Diamond] {
        let image = kept(&filled(dithered(kind, gold_to_paper()), json!({})), &format!("{kind:?}"));
        assert_eq!(image.inks, ["Gold"], "{kind:?}: no process ink");
        assert_eq!(image.tints.len(), 100 * 100, "{kind:?}: a sample a pixel");
        assert!(image.mask.is_none(), "{kind:?}: opaque");
        let (least, most) = image.tints.iter().fold((255, 0), |(a, b), &v| (v.min(a), v.max(b)));
        assert!(least < 16 && most > 239, "{kind:?}: from paper to the full ink, {least} to {most}");
    }
    let image = kept(&filled(dithered(GradientKind::Linear, gold_to_paper()), json!({})), "linear");
    let rows: Vec<Vec<u8>> = (0..100).map(|y| image.row(0, y)).collect();
    for (y, row) in rows.iter().enumerate() {
        let off = off(row, |t| 1.0 - t);
        assert!(off <= 1.5 + 1e-3, "row {y}: {off} levels from the gradient");
    }
    assert!(rows.iter().any(|row| *row != rows[0]), "the noise");
}

#[test]
fn a_dithered_perceptual_spot_gradient_keeps_paper_white() {
    let paper = Color::cmyk(0.0, 0.0, 0.0, 0.0);
    let stops = vec![gold(0.0, 1.0), GradientStop::new(0.5, paper), GradientStop::new(1.0, paper)];
    let g = Gradient { method: GradientMethod::Perceptual, ..dithered(GradientKind::Linear, stops) };
    let image = kept(&filled(g, json!({})), "Gold to paper with a paper-white span");
    assert_eq!(image.inks, ["Gold"]);
    assert_eq!(image.tints.len(), 100 * 100);
    for y in 0..100 {
        let row = image.row(0, y);
        assert_eq!(&row[51..], &[0; 49], "row {y}: paper white");
        assert!(row[0] > 239, "row {y}: Gold at the left edge");
    }
}

#[test]
fn a_dithered_spot_gradient_treats_non_finite_tints_as_zero() {
    for tint in [f32::NAN, f32::INFINITY] {
        let stops = vec![gold(0.0, 1.0), GradientStop { tint, ..gold(1.0, 0.0) }];
        let report = filled(dithered(GradientKind::Linear, stops), json!({}));
        let image = kept(&report, &format!("Gold to a tint of {tint}"));
        assert_eq!(image.inks, ["Gold"], "tint {tint}");
        for y in 0..100 {
            let off = off(&image.row(0, y), |t| 1.0 - t);
            assert!(off <= 1.5 + 1e-3, "tint {tint}, row {y}: {off} levels from the gradient");
        }
    }
}

/// A dithered gradient from a spot ink named for a process plate to paper white keeps its tints on
/// that plate alone.
#[test]
fn a_dithered_spot_gradient_named_for_a_process_plate_keeps_that_plate() {
    let swatch = Swatch { name: "Cyan".into(), paint: Paint::solid(GOLD), global: true, spot: true };
    let stops = vec![
        GradientStop { swatch: Some(swatch.name.clone()), ..GradientStop::new(0.0, GOLD) },
        GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.0, 0.0)),
    ];
    let g = dithered(GradientKind::Linear, stops);
    let fill = Paint::Gradient(Box::new(GradientPaint::new(g)));
    let report = exported(Appearance::basic(fill, Paint::None, 0.0), json!({}), vec![swatch]);
    let image = kept(&report, "Cyan spot to paper");
    assert_eq!(image.inks, ["Cyan"]);
    let off = off(&image.row(0, 50), |t| 1.0 - t);
    assert!(off <= 1.5 + 1e-3, "{off} levels from the gradient");
}

/// A dithered gradient of a spot ink, one named for a process plate and a process color is an image
/// in the spot ink and the process inks, the tint of the ink named for a plate on that plate.
#[test]
fn a_dithered_gradient_with_an_ink_named_for_a_process_plate_keeps_the_other_plates() {
    let swatch = Swatch { name: "Cyan".into(), paint: Paint::solid(GOLD), global: true, spot: true };
    let stops = vec![
        gold(0.0, 1.0),
        GradientStop { swatch: Some(swatch.name.clone()), tint: 0.6, ..GradientStop::new(0.5, GOLD.tinted(0.6)) },
        GradientStop::new(1.0, Color::cmyk(0.6, 0.4, 0.0, 0.0)),
    ];
    let fill = Paint::Gradient(Box::new(GradientPaint::new(dithered(GradientKind::Linear, stops))));
    let report = exported(Appearance::basic(fill, Paint::None, 0.0), json!({}), vec![swatch]);
    let image = kept(&report, "Gold, Cyan spot and process");
    assert_eq!(image.inks, ["Cyan", "Magenta", "Gold"]);
    let cyan = off(&image.row(0, 50), |t| 0.6 * (2.0 * t).min(1.0));
    let magenta = off(&image.row(1, 50), |t| 0.4 * (2.0 * t - 1.0).max(0.0));
    let gold = off(&image.row(2, 50), |t| (1.0 - 2.0 * t).max(0.0));
    for (ink, off) in [("Cyan", cyan), ("Magenta", magenta), ("Gold", gold)] {
        assert!(off <= 1.5 + 1e-3, "{ink}: {off} levels from the gradient");
    }
}

/// A dithered gradient from a spot ink to a process color is an image in the two inks, each with its
/// own tints: at both ends and in the middle, neither ink takes from the other.
#[test]
fn a_dithered_gradient_to_a_process_color_keeps_both_plates() {
    let stops = vec![gold(0.0, 0.8), GradientStop::new(1.0, CYAN)];
    let report = filled(dithered(GradientKind::Linear, stops), json!({}));
    let image = kept(&report, "Gold to cyan");
    assert_eq!(image.inks, ["Cyan", "Gold"]);
    for y in 0..100 {
        let (cyan, gold) = (off(&image.row(0, y), |t| t), off(&image.row(1, y), |t| 0.8 * (1.0 - t)));
        assert!(cyan <= 1.5 + 1e-3 && gold <= 1.5 + 1e-3, "row {y}: Cyan {cyan} and Gold {gold} levels from the gradient");
    }
}

/// A Perceptual gradient with a longer curve than a shading holds is an image in its ink, as a fill
/// and as a stroke, without noise.
#[test]
fn a_perceptual_spot_gradient_of_many_stops_is_an_image_of_its_tints() {
    let g = Gradient { method: GradientMethod::Perceptual, ..Gradient::new(GradientKind::Linear, gold_steps(4097)) };
    assert!(!g.fits_ink_tints() && g.curve_fits(MAX_INK_IMAGE_STOPS));
    let image = kept(&filled(g.clone(), json!({})), "a fill");
    assert_eq!(image.inks, ["Gold"]);
    let first = image.row(0, 0);
    let off = off(&first, |t| 1.0 - t);
    assert!(off <= 1.0, "{off} levels from the gradient");
    assert_eq!(image.row(0, 99), first, "no noise");
    let paint = Paint::Gradient(Box::new(GradientPaint::new(g)));
    let stroke = kept(&exported(Appearance::basic(Paint::None, paint, 20.0), json!({}), vec![]), "a stroke");
    assert_eq!(stroke.inks, ["Gold"]);
    let most = stroke.tints.iter().max();
    assert!(most > Some(&239), "the ink prints: {most:?}");
}

/// The opacity of the stops is the image's soft mask, beside the ink's tints.
#[test]
fn a_translucent_spot_diamond_keeps_its_plate_under_a_soft_mask() {
    let mut stops = vec![gold(0.0, 1.0), gold(1.0, 1.0)];
    stops[1].opacity = 0.5;
    let image = kept(&filled(Gradient::new(GradientKind::Diamond, stops), json!({})), "a translucent diamond");
    assert_eq!(image.inks, ["Gold"]);
    assert_eq!(image.tints, [255; 100 * 100], "the full ink under the mask");
    let mask = image.mask.expect("a soft mask");
    let (least, most) = mask.iter().fold((255, 0), |(a, b), &v| (v.min(a), v.max(b)));
    assert!((127..=129).contains(&least) && most > 250, "opacity from 100% to 50%: {most} to {least}");
}

/// A gradient with as many stops as an image in its inks takes keeps its plate, and one with a stop
/// more is an image in process colors with the warning.
#[test]
fn a_spot_gradient_past_the_stop_limit_is_in_process_colors_with_the_warning() {
    let with = |n| filled(dithered(GradientKind::Linear, gold_steps(n)), json!({}));
    let image = kept(&with(MAX_INK_IMAGE_STOPS), "at the limit");
    assert!(off(&image.row(0, 0), |t| 1.0 - t) <= 1.5 + 1e-2, "{:?}", image.row(0, 0));
    let past = with(MAX_INK_IMAGE_STOPS + 1);
    assert!(plates(&past.bytes).is_empty(), "no image in the ink");
    assert!(past.warnings.iter().any(|w| w.contains(IN_PROCESS)), "{:?}", past.warnings);
}

/// The export of a square with a gradient of `n` spot swatches, "Spot0" on, and then `process`.
fn inks_gradient(n: usize, process: Option<Color>, dither: bool, settings: Value) -> ExportReport {
    let swatches: Vec<_> = (0..n).map(|i| Swatch { name: format!("Spot{i}"), paint: Paint::solid(GOLD), global: true, spot: true }).collect();
    let intervals = n - 1 + usize::from(process.is_some());
    let mut stops: Vec<_> = swatches
        .iter()
        .enumerate()
        .map(|(i, swatch)| GradientStop { swatch: Some(swatch.name.clone()), ..GradientStop::new(i as f32 / intervals as f32, GOLD) })
        .collect();
    if let Some(color) = process {
        stops.push(GradientStop::new(1.0, color));
    }
    let g = Gradient { dither, ..Gradient::new(GradientKind::Linear, stops) };
    let fill = Paint::Gradient(Box::new(GradientPaint::new(g)));
    exported(Appearance::basic(fill, Paint::None, 0.0), settings, swatches)
}

fn dithered_inks(n: usize, process: Option<Color>, settings: Value) -> ExportReport {
    inks_gradient(n, process, true, settings)
}

fn check_colorant_refusal(past: &ExportReport) {
    assert!(plates(&past.bytes).is_empty(), "no image in its inks");
    for warning in ["gradients whose spot inks can't share a DeviceN color space", IN_PROCESS] {
        assert!(past.warnings.iter().any(|w| w.contains(warning)), "missing {warning:?} in {:?}", past.warnings);
    }
}

/// A dithered gradient keeps up to 32 spot inks in its image and warns when a 33rd ink forces a
/// process-color image.
#[test]
fn a_dithered_spot_gradient_respects_the_devicen_colorant_limit() {
    assert_eq!(kept(&dithered_inks(32, None, json!({})), "at the colorant limit").inks.len(), 32);
    check_colorant_refusal(&dithered_inks(33, None, json!({})));
}

/// A PDF 1.4 gradient image keeps up to eight colorants, counting both spot and process inks.
#[test]
fn a_dithered_spot_gradient_respects_the_pdf14_devicen_colorant_limit() {
    let settings = json!({"compatibility": "1.4"});
    assert_eq!(kept(&dithered_inks(8, None, settings.clone()), "at the PDF 1.4 colorant limit").inks.len(), 8);
    check_colorant_refusal(&dithered_inks(9, None, settings.clone()));
    check_colorant_refusal(&dithered_inks(8, Some(CYAN), settings));
}

/// A gradient written as a shading has the same limit: eight inks in PDF 1.4, more in PDF 1.7.
#[test]
fn a_spot_gradient_shading_respects_the_pdf14_devicen_colorant_limit() {
    for (n, version, keeps) in [(8, "1.4", true), (9, "1.4", false), (9, "1.7", true)] {
        let report = inks_gradient(n, None, false, json!({"compatibility": version}));
        let text = String::from_utf8_lossy(&report.bytes);
        if keeps {
            let names: String = (0..n).map(|i| format!("/Spot{i}")).collect();
            assert!(text.contains(&format!("/DeviceN[{names}]")), "{n} inks in PDF {version}: all spot colorants");
        } else {
            assert!(!text.contains("/DeviceN"), "{n} inks in PDF {version}: no DeviceN color space");
        }
        assert!(text.contains("/ShadingType 2"), "{n} inks in PDF {version}: an axial shading");
        assert!(!text.contains("/Subtype/Image"), "{n} inks in PDF {version}: a shading");
        let warned = report.warnings.iter().any(|w| w.contains("can't share a DeviceN color space"));
        assert_eq!(warned, !keeps, "{n} inks in PDF {version}: {:?}", report.warnings);
    }
}

/// Each slice of a gradient along a stroke has the inks of its own piece, so a gradient of nine spot
/// inks gives no warning in PDF 1.4, where one shading holds eight.
#[test]
fn a_spot_gradient_along_a_stroke_counts_the_inks_of_each_slice() {
    let swatches: Vec<_> = (0..9).map(|i| Swatch { name: format!("Spot{i}"), paint: Paint::solid(GOLD), global: true, spot: true }).collect();
    let stop = |(i, w): (usize, &Swatch)| GradientStop { swatch: Some(w.name.clone()), ..GradientStop::new(i as f32 / 8.0, GOLD) };
    let g = Gradient::new(GradientKind::Linear, swatches.iter().enumerate().map(stop).collect());
    let mut look = Appearance::basic(Paint::None, Paint::Gradient(Box::new(GradientPaint::new(g))), 6.0);
    look.stroke_mut().unwrap().gradient_mode = StrokeGradientMode::Along;
    let report = exported(look, json!({"compatibility": "1.4"}), swatches);
    let text = String::from_utf8_lossy(&report.bytes);
    assert!(text.contains("/DeviceN"), "the slices beside a stop print its ink");
    assert!(report.warnings.iter().any(|w| w.contains("slices of linear gradients")), "{:?}", report.warnings);
    assert!(!report.warnings.iter().any(|w| w.contains("can't share a DeviceN")), "{:?}", report.warnings);
}

/// Where the inks can't be written (a PDF/A file, which allows no calculator function) or don't mix
/// (around the hue wheel), a dithered spot gradient is an image in process colors with the warning.
#[test]
fn a_dithered_spot_gradient_without_a_plate_warns() {
    let hue = GradientMethod::HueClockwise;
    for (what, method, settings) in [("PDF/A", GradientMethod::Classic, json!({"standard": "pdfA2b"})), ("around the hue wheel", hue, json!({}))] {
        let report = filled(Gradient { method, ..dithered(GradientKind::Linear, gold_to_paper()) }, settings);
        assert!(plates(&report.bytes).is_empty(), "{what}: no image in the ink");
        assert!(report.warnings.iter().any(|w| w.contains(IN_PROCESS)), "{what}: {:?}", report.warnings);
    }
}

/// A 100-point CMYK document with a square over all of it filled with a dithered gradient of spot
/// swatch "Gold" to paper white, or a black square with that art as its opacity mask (`masked`).
fn gold_document(masked: bool) -> Document {
    let mut d = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
    d.raster_effects_ppi = 72.0;
    d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(GOLD), global: true, spot: true });
    let square = || shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
    let g = dithered(GradientKind::Linear, gold_to_paper());
    let fill = Paint::Gradient(Box::new(GradientPaint::new(g)));
    let mut art = Node::path(d.alloc_id(), square(), Appearance::basic(fill, Paint::None, 0.0));
    if masked {
        let mut black = Node::path(d.alloc_id(), square(), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        black.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
        art = black;
    }
    d.insert(Some(d.layers[0].id), 0, art).unwrap();
    d
}

/// A dithered spot gradient keeps its displayed colors in opacity mask art and composite print jobs.
/// A print job written in sRGB has no spot inks to warn about.
#[test]
fn a_dithered_spot_gradient_keeps_its_shown_colors_in_masks_and_composite_print() {
    let mask = export_with_report(&gold_document(true), &PdfOptions::default()).unwrap();
    let printed = |colors| print(&gold_document(false), &PrintOptions { colors, uncompressed: true, ..Default::default() }).unwrap();
    let (composite, srgb) = (printed(DocumentColors::Profile), printed(DocumentColors::Srgb));
    let srgb_pdf = Pdf::new(Arc::new(srgb.bytes.clone())).unwrap();
    assert!(
        srgb_pdf.objects().into_iter().any(|object| {
            let Object::Stream(image) = object else { return false };
            let dict = image.dict();
            dict.get::<Name<'_>>(b"Subtype").is_some_and(|name| name.as_ref() == b"Image")
                && dict.get::<Name<'_>>(b"ColorSpace").is_some_and(|name| name.as_ref() == b"DeviceRGB")
        }),
        "sRGB print: an image in DeviceRGB"
    );
    for (what, bytes, warnings, warned) in [
        ("opacity mask", mask.bytes, mask.warnings, true),
        ("composite print", composite.bytes, composite.warnings, true),
        ("sRGB print", srgb.bytes, srgb.warnings, false),
    ] {
        assert!(String::from_utf8_lossy(&bytes).contains("/Subtype/Image"), "{what}: an image");
        assert!(plates(&bytes).is_empty(), "{what}: no image in the ink");
        assert_eq!(warnings.iter().any(|w| w.contains(IN_PROCESS)), warned, "{what}: {warnings:?}");
    }
}

/// The page of an In-RIP Separations job keeps the image in the spot ink, for the output device to
/// make that ink's plate from.
#[test]
fn a_dithered_spot_gradient_keeps_its_plate_in_in_rip_separations() {
    let settings: PrintSettings = serde_json::from_value(json!({"output": {"mode": "inRipSeparations"}})).unwrap();
    let job = print(&gold_document(false), &PrintOptions { settings, ..Default::default() }).unwrap();
    let found = plates(&job.bytes);
    assert_eq!(found.len(), 1, "one image in its ink: {:?}", job.warnings);
    assert_eq!(found[0].inks, ["Gold"]);
    let (least, most) = found[0].tints.iter().fold((255, 0), |(a, b), &v| (v.min(a), v.max(b)));
    assert!(least < 16 && most > 239, "from paper to the full ink, {least} to {most}");
    assert!(!job.warnings.iter().any(|w| w.contains(IN_PROCESS)), "{:?}", job.warnings);
}

const REGISTRATION_WARNING: &str = "with a Registration color are exported without it";
const EVERY_PROCESS_INK: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];

/// The export of a square with a gradient from half a tint of Registration to Gold, in a document
/// with `more` other spot swatches, "Spot0" on.
fn registration_to_gold(dither: bool, more: usize, settings: Value) -> ExportReport {
    let half = GradientStop {
        swatch: Some(vectorcraft_color::swatch::REGISTRATION.into()),
        tint: 0.5,
        ..GradientStop::new(0.0, Color::cmyk(0.5, 0.5, 0.5, 0.5))
    };
    let g = Gradient { dither, ..Gradient::new(GradientKind::Linear, vec![half, gold(1.0, 1.0)]) };
    let swatches = (0..more).map(|i| Swatch { name: format!("Spot{i}"), paint: Paint::solid(GOLD), global: true, spot: true }).collect();
    exported(Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(g))), Paint::None, 0.0), settings, swatches)
}

/// The colorant `All` stands for every plate of a device (ISO 32000-1, 8.6.6.4) and can't be in a
/// DeviceN space, so the image lists each ink: Registration tints them all, with the spot inks no
/// stop names among them.
#[test]
fn a_dithered_gradient_from_registration_to_a_spot_ink_fills_every_plate() {
    let report = registration_to_gold(true, 1, json!({}));
    let image = kept(&report, "Registration to Gold");
    assert_eq!(image.inks, [&EVERY_PROCESS_INK[..], &["Gold", "Spot0"]].concat());
    for (i, ink) in image.inks.iter().enumerate() {
        let off = off(&image.row(i, 50), |t| if ink == "Gold" { 0.5 + 0.5 * t } else { 0.5 - 0.5 * t });
        assert!(off <= 1.5 + 1e-3, "{ink}: {off} levels from the gradient");
    }
    assert!(!report.warnings.iter().any(|w| w.contains(REGISTRATION_WARNING)), "{:?}", report.warnings);
}

/// A shading has the same inks as the image.
#[test]
fn a_gradient_from_registration_to_a_spot_ink_is_a_shading_on_every_plate() {
    let report = registration_to_gold(false, 1, json!({}));
    let text = String::from_utf8_lossy(&report.bytes);
    assert!(text.contains("/DeviceN[/Cyan/Magenta/Yellow/Black/Gold/Spot0]") && text.contains("/ShadingType 2"));
    assert!(!report.warnings.iter().any(|w| w.contains(REGISTRATION_WARNING)), "{:?}", report.warnings);
}

/// The process inks and five spot inks are past the eight colorants of PDF 1.4: Registration prints
/// on the plates of the gradient's own inks, with a warning. PDF/A writes process colors.
#[test]
fn a_registration_gradient_warns_when_a_spot_plate_goes_without() {
    for (more, spots) in [(3, 4), (4, 1)] {
        let report = registration_to_gold(true, more, json!({"compatibility": "1.4"}));
        let image = kept(&report, "Registration to Gold in PDF 1.4");
        assert_eq!(image.inks.len(), 4 + spots, "{more} other spot inks: {:?}", image.inks);
        let gold = image.inks.iter().position(|n| n == "Gold").unwrap();
        assert!(off(&image.row(gold, 50), |t| 0.5 + 0.5 * t) <= 1.5 + 1e-3, "{more} other spot inks: Gold starts at half its ink");
        let warned = report.warnings.iter().any(|w| w.contains(REGISTRATION_WARNING));
        assert_eq!(warned, spots <= more, "{more} other spot inks: {:?}", report.warnings);
    }
    let report = registration_to_gold(true, 1, json!({"standard": "pdfA2b"}));
    assert!(plates(&report.bytes).is_empty(), "no DeviceN image");
    assert!(report.warnings.iter().any(|w| w.contains(REGISTRATION_WARNING)), "{:?}", report.warnings);
}

#[test]
fn a_registration_image_prefers_named_spots_when_the_full_plate_set_exceeds_the_budget() {
    let colorants = Some(6);
    let pixels = 10;
    assert_eq!(registration_image_plates(true, colorants, pixels, 70), Some(true), "room for all six inks and opacity");
    assert_eq!(registration_image_plates(false, colorants, pixels, 70), Some(true), "Registration alone can use all inks");
    assert_eq!(registration_image_plates(true, colorants, pixels, 69), Some(false), "keep the gradient's own inks");
    assert_eq!(registration_image_plates(false, colorants, pixels, 69), None, "use process colors without a named spot ink");
}

/// A process amount of a spot stop that isn't a number prints no ink, and the other amounts and the
/// stop beside it keep theirs.
#[test]
fn a_process_amount_that_is_not_a_number_prints_no_ink() {
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let stops = vec![
            GradientStop { plates: Some([bad, 0.5, 0.0, 0.0]), ..gold(0.0, 1.0) },
            GradientStop { plates: Some([0.5, 0.0, 0.0, 0.0]), ..gold(1.0, 1.0) },
        ];
        let image = kept(&filled(dithered(GradientKind::Linear, stops), json!({})), "an amount that isn't a number");
        assert_eq!(image.inks, ["Cyan", "Magenta", "Gold"], "{bad}");
        assert!(off(&image.row(0, 50), |t| 0.5 * t) <= 1.5 + 1e-3, "{bad}: cyan from no ink");
        assert!(off(&image.row(1, 50), |t| 0.5 - 0.5 * t) <= 1.5 + 1e-3, "{bad}: magenta as it is");
        assert!(off(&image.row(2, 50), |_| 1.0) <= 1.5 + 1e-3, "{bad}: Gold as it is");
    }
}

/// The image of a fill ten times as wide and high as the page has the pixels a point of one the
/// page's size, and the page shows the same part of the gradient.
#[test]
fn a_fill_larger_than_the_page_keeps_the_images_resolution() {
    let image = |square: Rect| {
        let mut d = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
        d.raster_effects_ppi = 720.0;
        d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(GOLD), global: true, spot: true });
        let fill = Paint::Gradient(Box::new(GradientPaint::new(dithered(GradientKind::Linear, gold_to_paper()))));
        let square = Node::path(d.alloc_id(), shapes::rectangle(square), Appearance::basic(fill, Paint::None, 0.0));
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, square).unwrap();
        kept(&export_with_report(&d, &PdfOptions::default()).unwrap(), "a gradient at ten pixels a point").tints
    };
    assert_eq!(image(Rect::new(0.0, 0.0, 100.0, 100.0)).len(), 1000 * 1000);
    // The page and a point on each side: 45% to 55% of the way along the gradient.
    let tints = image(Rect::new(-450.0, -450.0, 550.0, 550.0));
    assert_eq!(tints.len(), 1020 * 1020);
    for (x, &tint) in tints.iter().take(1020).enumerate() {
        let want = 255.0 * (1.0 - (449.0 + (x as f64 + 0.5) / 10.0) / 1000.0);
        assert!((f64::from(tint) - want).abs() <= 1.5 + 1e-3, "pixel {x}: {tint}, not {want}");
    }
}

/// The image of a contour gradient in a fill twenty times as wide and high as the page covers what
/// the page shows and a sample around it, with the samples a point of one the page's size, each at
/// its distance from the outline. A fill within the limit on samples is covered whole.
#[test]
fn a_contour_fill_larger_than_the_page_keeps_the_images_resolution() {
    let doc = |square: Rect| {
        let mut d = Document::new(100.0, 100.0);
        d.raster_effects_ppi = 144.0;
        let stops = vec![GradientStop::new(0.0, Color::rgb(0.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(1.0, 1.0, 1.0))];
        let mut g = GradientPaint::new(Gradient::new(GradientKind::Contour, stops));
        g.contour = Some(ContourGradient { distance: 40.0, ..ContourGradient::default() });
        let fill = Paint::Gradient(Box::new(g));
        let square = Node::path(d.alloc_id(), shapes::rectangle(square), Appearance::basic(fill, Paint::None, 0.0));
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, square).unwrap();
        d
    };
    let opened = |d: &Document| {
        let back = import(&export(d, &PdfOptions::uncompressed()).unwrap()).unwrap();
        let mut keys = vec![];
        back.walk(|n| {
            if let NodeKind::Image(im) = &n.kind {
                keys.push(im.key.clone());
            }
        });
        let [key] = keys.as_slice() else { panic!("one image: {keys:?}") };
        let pixels = image::load_from_memory(&back.images[key].bytes).unwrap().into_rgba8();
        (back, pixels)
    };
    // Its left edge is in the middle of the page. Two samples a point, half a point past the page.
    let large = doc(Rect::new(50.0, -950.0, 2050.0, 1050.0));
    let (back, pixels) = opened(&large);
    assert_eq!(pixels.dimensions(), (101, 202));
    for x in 0..101 {
        let want = 255.0 * ((f64::from(x) + 0.5) / 80.0).min(1.0);
        let got = pixels.get_pixel(x, 100).0;
        assert!((f64::from(got[0]) - want).abs() <= 2.0 && got[3] == 255, "sample {x}: {got:?}, not {want}");
    }
    vectorcraft_testkit::raster::assert_similar(
        &vectorcraft_testkit::raster::render_artboard(&large),
        &vectorcraft_testkit::raster::render_artboard(&back),
        6.0,
        0.05,
    );
    let (_, whole) = opened(&doc(Rect::new(50.0, -200.0, 550.0, 300.0)));
    assert_eq!(whole.dimensions(), (1000, 1000), "all of a fill within the limit");
}

/// The image opens again as an image in the spot ink, with the tints it was written with.
#[test]
fn a_dithered_spot_gradient_opens_again_in_its_ink() {
    let report = filled(dithered(GradientKind::Linear, gold_to_paper()), json!({}));
    let written = kept(&report, "linear");
    let back = import(&report.bytes).unwrap();
    assert!(back.swatches.iter().any(|s| s.name == "Gold" && s.spot), "the spot swatch");
    let mut found = vec![];
    back.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            found.push((back.images[&im.key].clone(), n.extras().colorize.as_deref().cloned()));
        }
    });
    let [(blob, Some(Paint::Solid { swatch: Some(ink), .. }))] = found.as_slice() else { panic!("one image in one ink: {} images", found.len()) };
    assert_eq!(ink, "Gold");
    // A grayscale image whose darkness is the tint.
    let gray = craft_image_codecs::decode(&blob.bytes).unwrap().to_rgba8();
    let tints: Vec<u8> = gray.as_chunks::<4>().0.iter().map(|p| 255 - p[0]).collect();
    assert_eq!(tints, written.tints);
}
