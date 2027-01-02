//! Overprinting gradients of process colors. A shading or image in a process color space sets every
//! process plate, zeros included, whatever the overprint mode (ISO 32000-1, 8.6.7), so one is written
//! in a DeviceN space (8.6.6.5) of only the inks it puts down.

use std::collections::BTreeSet;
use std::sync::Arc;

use craft_geom::{Point, Rect, shapes};
use vectorcraft_color::cms::SRGB;
use vectorcraft_color::freeform::{Freeform, FreeformPoint};
use vectorcraft_color::{
    BlendMode, Color, ContourGradient, Gradient, GradientKind, GradientMethod, GradientPaint, GradientSpread, GradientStop, Paint, Swatch,
};
use vectorcraft_doc::live::{GradientMesh, MeshAppearance};
use vectorcraft_doc::pattern::pattern_paint;
use vectorcraft_doc::{
    Appearance, AppearanceItem, Arrowhead, CharStyle, ColorMode, Document, FillLayer, LineCap, Node, NodeId, NodeKind, PatternDef,
    StrokeGradientMode, StrokeLayer, TextObject,
};

use super::add;
use crate::export::{COVERED_SPOTS_SHOW, GRADIENTS_KNOCK_OUT, PDFA_KNOCKS_OUT, TILES_KNOCK_OUT};
use crate::{ExportReport, Overprint, PdfOptions, Standard, export_with_report, import};

const CYAN: Color = Color::Cmyk { c: 1.0, m: 0.0, y: 0.0, k: 0.0 };
const TINT: Color = Color::Cmyk { c: 0.25, m: 0.0, y: 0.0, k: 0.0 };
const MAGENTA: Color = Color::Cmyk { c: 0.0, m: 1.0, y: 0.0, k: 0.0 };
const YELLOW: Color = Color::Cmyk { c: 0.0, m: 0.0, y: 1.0, k: 0.0 };
const NONE: Color = Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 0.0 };
/// How a DeviceN space of cyan alone starts.
const CYAN_ALONE: &str = "[/DeviceN[/Cyan]/DeviceCMYK";

fn ramp(from: Color, to: Color) -> Gradient {
    Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, from), GradientStop::new(1.0, to)])
}

fn paint(gradient: Gradient) -> Paint {
    Paint::Gradient(Box::new(GradientPaint::new(gradient)))
}

/// A square of `side` points at (`at`, `at`) filled with `fill`.
fn square(at: f64, side: f64, fill: Paint) -> Node {
    Node::path(NodeId(0), shapes::rectangle(Rect::new(at, at, at + side, at + side)), Appearance::basic(fill, Paint::None, 0.0))
}

/// A document with a magenta square that knocks out.
fn magenta(mode: ColorMode) -> Document {
    let mut d = Document::new(100.0, 100.0);
    d.color_mode = mode;
    add(&mut d, square(10.0, 80.0, Paint::solid(MAGENTA)));
    d
}

/// Adds a square filled with `fill` that overprints.
fn add_overprinting(d: &mut Document, fill: Paint) {
    let mut n = square(20.0, 60.0, fill);
    n.appearance.fill_mut().unwrap().overprint = true;
    add(d, n);
}

/// An overprinting square filled with `fill` over a magenta one, in a CMYK document.
fn over_magenta(fill: Paint) -> Document {
    let mut d = magenta(ColorMode::Cmyk);
    add_overprinting(&mut d, fill);
    d
}

fn options() -> PdfOptions {
    PdfOptions { created: Some(0), ..PdfOptions::uncompressed() }
}

fn pdf_a() -> PdfOptions {
    let mut o = options();
    (o.settings.standard, o.settings.compatibility) = (Standard::PdfA2b, Standard::PdfA2b.version());
    o
}

fn text(r: &ExportReport) -> String {
    String::from_utf8_lossy(&r.bytes).into_owned()
}

/// How often `warning` is among those of `r`.
fn count(r: &ExportReport, warning: &str) -> usize {
    r.warnings.iter().filter(|w| *w == warning).count()
}

#[test]
fn an_overprinting_gradient_is_written_in_only_the_process_inks_its_stops_use() {
    for (case, from, to, space, colors) in [
        ("one ink", CYAN, TINT, CYAN_ALONE, "/C0[1]/C1[0.25]"),
        ("one ink to none", CYAN, NONE, CYAN_ALONE, "/C0[1]/C1[0]"),
        ("two inks", CYAN, YELLOW, "[/DeviceN[/Cyan/Yellow]/DeviceCMYK", "/C0[1 0]/C1[0 1]"),
        ("grays", Color::gray(1.0), Color::gray(0.25), "[/DeviceN[/Black]/DeviceCMYK", "/C0[1]/C1[0.25]"),
    ] {
        let r = export_with_report(&over_magenta(paint(ramp(from, to))), &options()).unwrap();
        let pdf = text(&r);
        assert!(pdf.contains(space) && pdf.contains(colors), "{case}: {pdf}");
        assert!(!pdf.contains("/ColorSpace/DeviceCMYK") && !pdf.contains("/ColorSpace/DeviceGray"), "{case}: {pdf}");
        assert!(pdf.contains("/OP true/op true/OPM 1"), "{case}: {pdf}");
        assert_eq!(r.warnings, Vec::<String>::new(), "{case}");
    }
}

/// The outside colors of a gradient with two stops at each end take room past its ends. Near the largest number
/// a PDF file holds there is none, and the gradient is written without them.
#[test]
fn a_gradient_that_ends_at_the_largest_coordinates_is_written() {
    for end in [500.0, 999_999_000.0] {
        let stops = [(0.0, CYAN), (0.0, YELLOW), (1.0, TINT), (1.0, MAGENTA)].map(|(at, color)| GradientStop::new(at, color));
        let mut fill = GradientPaint::new(Gradient::new(GradientKind::Linear, stops.to_vec()));
        let ends = (Point::new(0.0, 50.0), Point::new(end, 50.0));
        fill.geom = Some(vectorcraft_color::GradientGeom { start: ends.0, end: ends.1, aspect: 1.0, focal: None });
        let mut d = Document::new(100.0, 100.0);
        d.color_mode = ColorMode::Cmyk;
        add(&mut d, square(20.0, 60.0, Paint::Gradient(Box::new(fill))));
        let pdf = text(&export_with_report(&d, &options()).unwrap());
        assert!(pdf.contains("/ShadingType 2"), "to {end}: {pdf}");
    }
}

#[test]
fn a_gradient_that_does_not_overprint_is_written_in_cmyk() {
    let mut d = magenta(ColorMode::Cmyk);
    add(&mut d, square(20.0, 60.0, paint(ramp(CYAN, TINT))));
    let mut discard = options();
    discard.settings.advanced.overprint = Overprint::Discard;
    for (case, d, o) in [("knocks out", d, options()), ("overprints are discarded", over_magenta(paint(ramp(CYAN, TINT))), discard)] {
        let r = export_with_report(&d, &o).unwrap();
        let pdf = text(&r);
        assert!(pdf.contains("/ColorSpace/DeviceCMYK") && pdf.contains("/C0[1 0 0 0]/C1[0.25 0 0 0]"), "{case}: {pdf}");
        assert!(!pdf.contains("/DeviceN"), "{case}: {pdf}");
        assert_eq!(r.warnings, Vec::<String>::new(), "{case}");
    }
}

#[test]
fn a_screen_gradient_fill_draws_in_cmyk_with_overprint_enabled() {
    for (case, from, to) in [("paper white", NONE, NONE), ("cyan tints", CYAN, TINT)] {
        let mut d = magenta(ColorMode::Cmyk);
        let mut n = square(20.0, 60.0, paint(ramp(from, to)));
        let fill = n.appearance.fill_mut().unwrap();
        (fill.overprint, fill.blend) = (true, BlendMode::Screen);
        add(&mut d, n);

        let r = export_with_report(&d, &options()).unwrap();
        let pdf = text(&r);
        assert!(pdf.contains("/ShadingType") && pdf.contains("/ColorSpace/DeviceCMYK"), "{case}: {pdf}");
        assert!(!pdf.contains("/DeviceN"), "{case}: {pdf}");
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{case}: {:?}", r.warnings);
    }
}

#[test]
fn a_moved_midpoint_of_an_overprinting_gradient_mixes_its_stops_inks() {
    let mut gradient = ramp(CYAN, YELLOW);
    gradient.stops[0].midpoint = 0.25;
    let pdf = text(&export_with_report(&over_magenta(paint(gradient)), &options()).unwrap());
    for half in ["/C0[1 0]/C1[0.5 0.5]", "/C0[0.5 0.5]/C1[0 1]"] {
        assert!(pdf.contains(half), "no {half} in {pdf}");
    }
}

/// White knocks the inks below out where it is written; it puts none down where it overprints.
#[test]
fn an_overprinting_gradient_without_ink_paints_nothing() {
    let r = export_with_report(&over_magenta(paint(ramp(NONE, NONE))), &options()).unwrap();
    assert!(!text(&r).contains("/ShadingType"), "{}", text(&r));
    let mut mixed = magenta(ColorMode::Rgb);
    add_overprinting(&mut mixed, paint(ramp(NONE, Color::WHITE)));
    let r = export_with_report(&mixed, &options()).unwrap();
    assert!(!text(&r).contains("/ShadingType"), "white in RGB beside CMYK: {}", text(&r));
    let mut d = magenta(ColorMode::Cmyk);
    add(&mut d, square(20.0, 60.0, paint(ramp(NONE, NONE))));
    assert!(text(&export_with_report(&d, &options()).unwrap()).contains("/ShadingType"), "one that knocks out is drawn");
}

#[test]
fn an_inkless_gradient_converted_to_rgb_knocks_out() {
    let mut o = options();
    o.settings = serde_json::from_value(serde_json::json!({"output": {"conversion": "destination", "destination": SRGB}})).unwrap();
    o.settings.compression.compress_text = false;
    for (dither, resource) in [(false, "/ShadingType 2"), (true, "/Subtype/Image")] {
        let d = over_magenta(paint(Gradient { dither, ..ramp(NONE, NONE) }));
        let r = export_with_report(&d, &o).unwrap();
        let pdf = text(&r);
        assert!(pdf.contains(resource) && !pdf.contains("[/Separation/None"), "{pdf}");
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 1, "{dither}: {:?}", r.warnings);
    }
}

#[test]
fn an_inkless_gradient_covers_earlier_art_in_an_overprinting_tile() {
    for (at, covers) in [(1.0, true), (5.0, false)] {
        let mut d = magenta(ColorMode::Cmyk);
        let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        let art = vec![Arc::new(square(0.0, 5.0, Paint::solid(CYAN))), Arc::new(square(at, 4.0, paint(ramp(NONE, NONE))))];
        d.patterns.push(PatternDef { tile, ..PatternDef::new("Tile", art) });
        add_overprinting(&mut d, pattern_paint("Tile"));

        let pdf = text(&export_with_report(&d, &options()).unwrap());
        assert_eq!(pdf.replace(' ', "").contains("/Ktrue"), covers, "{pdf}");
        assert_eq!(pdf.contains("0 0 0 0 k"), covers, "{pdf}");
        assert_eq!(pdf.contains("[/Separation/None"), !covers, "{pdf}");
    }
}

#[test]
fn an_inkless_gradient_covers_earlier_art_in_an_isolated_group() {
    for (dither, end_opacity) in [(false, 1.0), (true, 1.0), (false, 0.0)] {
        let mut d = magenta(ColorMode::Cmyk);
        let mut gradient = Gradient { dither, ..ramp(NONE, NONE) };
        gradient.stops.last_mut().unwrap().opacity = end_opacity;
        let mut n = square(20.0, 60.0, paint(gradient));
        n.appearance.fill_mut().unwrap().overprint = true;
        (n.opacity, n.isolate) = (0.5, true);
        add(&mut d, n);

        let pdf = text(&export_with_report(&d, &options()).unwrap());
        if dither {
            assert!(pdf.contains("/Subtype/Image") && pdf.contains("/ColorSpace/DeviceCMYK"), "{pdf}");
        } else if end_opacity < 1.0 {
            assert!(pdf.contains("/ShadingType") && pdf.contains("/SMask"), "{pdf}");
        } else {
            assert!(pdf.contains("0 0 0 0 k"), "{pdf}");
        }
        assert!(!pdf.contains("[/Separation/None"), "{pdf}");
    }
}

/// Every kind drawn as shadings, a stroke, and the kinds drawn as an image leave the magenta plate.
#[test]
fn shadings_and_images_of_overprinting_gradients_leave_the_other_plates() {
    let kind = |kind| Gradient { kind, ..ramp(CYAN, TINT) };
    let mut stroked = magenta(ColorMode::Cmyk);
    let mut n = square(20.0, 60.0, Paint::None);
    n.appearance = Appearance::basic(Paint::None, paint(ramp(CYAN, TINT)), 8.0).into();
    n.appearance.stroke_mut().unwrap().overprint = true;
    add(&mut stroked, n);
    let mut freeform = GradientPaint::new(kind(GradientKind::Freeform));
    let points = vec![FreeformPoint::new(Point::new(30.0, 30.0), CYAN), FreeformPoint::new(Point::new(70.0, 70.0), TINT)];
    freeform.freeform = Some(Freeform { points, ..Default::default() });
    for (case, d, image) in [
        ("radial", over_magenta(paint(kind(GradientKind::Radial))), false),
        ("conic", over_magenta(paint(kind(GradientKind::Conic))), false),
        ("diamond", over_magenta(paint(kind(GradientKind::Diamond))), false),
        ("stroke", stroked, false),
        ("dithered", over_magenta(paint(Gradient { dither: true, ..ramp(CYAN, TINT) })), true),
        ("freeform", over_magenta(Paint::Gradient(Box::new(freeform))), true),
    ] {
        let r = export_with_report(&d, &options()).unwrap();
        let pdf = text(&r);
        assert!(pdf.contains(CYAN_ALONE), "{case}: no DeviceN space of cyan alone");
        assert!(!pdf.contains("/ColorSpace/DeviceCMYK"), "{case}: every plate is set");
        assert_eq!(pdf.contains("/Subtype/Image"), image, "{case}");
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{case}");
    }
}

#[test]
fn a_dithered_gradient_image_keeps_a_plate_between_samples() {
    let mut gradient = Gradient { dither: true, ..ramp(CYAN, CYAN) };
    gradient.stops.splice(1..1, [GradientStop::new(0.24, CYAN), GradientStop::new(0.25, YELLOW), GradientStop::new(0.26, CYAN)]);
    let mut d = over_magenta(paint(gradient));
    // A 60-point square at 1 ppi has one sample at the center, outside the yellow band.
    d.raster_effects_ppi = 1.0;
    let r = export_with_report(&d, &options()).unwrap();
    let pdf = text(&r);
    assert!(pdf.contains("/Subtype/Image") && pdf.contains("[/DeviceN[/Cyan/Yellow]/DeviceCMYK"), "{pdf}");
}

#[test]
fn a_gradient_image_keeps_a_plate_below_half_a_sample_step() {
    let faint = |cyan| Color::cmyk(cyan, 0.0, 0.001, 0.0);
    let mut freeform = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..ramp(faint(1.0), faint(0.25)) });
    let points = vec![FreeformPoint::new(Point::new(30.0, 30.0), faint(1.0)), FreeformPoint::new(Point::new(70.0, 70.0), faint(0.25))];
    freeform.freeform = Some(Freeform { points, ..Default::default() });
    let r = export_with_report(&over_magenta(Paint::Gradient(Box::new(freeform))), &options()).unwrap();
    let pdf = text(&r);
    assert!(pdf.contains("/Subtype/Image") && pdf.contains("[/DeviceN[/Cyan/Yellow]/DeviceCMYK"), "{pdf}");
}

#[test]
fn a_translucent_gradient_fill_drawn_as_an_image_or_in_a_clipped_area_knocks_out() {
    for (case, gradient, resource) in [
        ("dithered", Gradient { dither: true, ..ramp(CYAN, TINT) }, "/Subtype/Image"),
        ("repeating", Gradient { spread: GradientSpread::Repeat, repeats: 3, ..ramp(CYAN, TINT) }, "/ShadingType 2"),
    ] {
        let mut d = magenta(ColorMode::Cmyk);
        let mut n = square(20.0, 60.0, paint(gradient));
        let fill = n.appearance.fill_mut().unwrap();
        (fill.overprint, fill.opacity) = (true, 0.5);
        add(&mut d, n);
        let r = export_with_report(&d, &options()).unwrap();
        let pdf = text(&r);
        assert!(pdf.contains(resource) && !pdf.contains("/DeviceN"), "{case}: {pdf}");
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 1, "{case}: {:?}", r.warnings);
    }
}

#[test]
fn cyan_and_gray_gradient_images_leave_the_other_plates_in_an_rgb_document() {
    let gray = Color::gray(0.75);
    let dithered = Gradient { dither: true, ..ramp(CYAN, gray) };
    let mut freeform = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..ramp(CYAN, gray) });
    let points = vec![FreeformPoint::new(Point::new(30.0, 30.0), CYAN), FreeformPoint::new(Point::new(70.0, 70.0), gray)];
    freeform.freeform = Some(Freeform { points, ..Default::default() });
    let seeded = Gradient { kind: GradientKind::Freeform, ..ramp(CYAN, gray) };
    for (case, fill) in [("dithered", paint(dithered)), ("freeform", Paint::Gradient(Box::new(freeform))), ("seeded freeform", paint(seeded))] {
        let mut d = magenta(ColorMode::Rgb);
        add_overprinting(&mut d, fill);
        let r = export_with_report(&d, &options()).unwrap();
        let pdf = text(&r);
        assert!(pdf.contains("/Subtype/Image") && pdf.contains("[/DeviceN[/Cyan/Black]/DeviceCMYK"), "{case}: {pdf}");
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{case}: {:?}", r.warnings);
    }
}

/// Each slice of a gradient along a stroke is written in every ink of the gradient, also one where an
/// ink is 0% throughout, so what it knocks out does not change from slice to slice.
#[test]
fn slices_of_an_overprinting_gradient_along_a_stroke_share_its_inks() {
    let mut n = square(20.0, 60.0, Paint::None);
    let mut gradient = ramp(CYAN, CYAN);
    gradient.stops.insert(1, GradientStop::new(0.6, CYAN));
    gradient.stops[2].color = YELLOW;
    n.appearance = Appearance::basic(Paint::None, paint(gradient), 8.0).into();
    let stroke = n.appearance.stroke_mut().unwrap();
    (stroke.gradient_mode, stroke.overprint) = (StrokeGradientMode::Along, true);
    let mut d = magenta(ColorMode::Cmyk);
    add(&mut d, n);
    let r = export_with_report(&d, &options()).unwrap();
    let pdf = text(&r);
    assert!(pdf.contains("/C0[1 0]/C1[1 0]"), "a slice of cyan alone: {pdf}");
    assert!(!pdf.contains(CYAN_ALONE), "every slice knocks yellow out: {pdf}");
    assert!(!pdf.contains("/ColorSpace/DeviceCMYK") && !pdf.contains("/ColorSpace/DeviceRGB"), "{pdf}");
    assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{:?}", r.warnings);
}

#[test]
fn a_diamond_gradient_along_an_overprinting_stroke_uses_only_cyan() {
    let mut n = square(20.0, 60.0, Paint::None);
    let gradient = Gradient { kind: GradientKind::Diamond, ..ramp(CYAN, TINT) };
    n.appearance = Appearance::basic(Paint::None, paint(gradient), 8.0).into();
    let stroke = n.appearance.stroke_mut().unwrap();
    (stroke.gradient_mode, stroke.overprint, stroke.opacity) = (StrokeGradientMode::Along, true, 1.0);
    let mut d = magenta(ColorMode::Cmyk);
    add(&mut d, n);
    let r = export_with_report(&d, &options()).unwrap();
    let pdf = text(&r);
    assert!(pdf.contains(CYAN_ALONE), "{pdf}");
    assert!(!pdf.contains("/ColorSpace/DeviceCMYK"), "{pdf}");
    assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{:?}", r.warnings);
}

#[test]
fn a_gradient_without_stops_along_a_stroke_draws_nothing() {
    let mut n = square(20.0, 60.0, Paint::None);
    n.appearance = Appearance::basic(Paint::None, paint(Gradient { stops: vec![], ..ramp(CYAN, TINT) }), 8.0).into();
    n.appearance.stroke_mut().unwrap().gradient_mode = StrokeGradientMode::Along;
    let mut d = magenta(ColorMode::Cmyk);
    add(&mut d, n);
    let pdf = text(&export_with_report(&d, &options()).unwrap());
    assert!(!pdf.contains("/ShadingType"), "{pdf}");
}

/// The slices of a cyan ramp keep its ink halfway, so no color of the stroke is separated from RGB.
#[test]
fn a_moved_midpoint_along_a_stroke_adds_no_separation_warning() {
    let mut gradient = ramp(CYAN, TINT);
    gradient.stops[0].midpoint = 0.25;
    let mut n = square(20.0, 60.0, Paint::None);
    n.appearance = Appearance::basic(Paint::None, paint(gradient), 8.0).into();
    let stroke = n.appearance.stroke_mut().unwrap();
    (stroke.gradient_mode, stroke.overprint) = (StrokeGradientMode::Along, true);
    let mut d = magenta(ColorMode::Cmyk);
    add(&mut d, n);
    let r = export_with_report(&d, &options()).unwrap();
    assert!(text(&r).contains(CYAN_ALONE));
    assert_eq!(r.warnings, ["gradients along or across strokes are exported as slices of linear gradients"]);
}

#[test]
fn a_screen_gradient_along_a_stroke_draws_in_cmyk_with_overprint_enabled() {
    let mut d = magenta(ColorMode::Cmyk);
    let mut n = square(20.0, 60.0, Paint::None);
    n.appearance = Appearance::basic(Paint::None, paint(ramp(CYAN, TINT)), 8.0).into();
    let stroke = n.appearance.stroke_mut().unwrap();
    (stroke.gradient_mode, stroke.overprint, stroke.blend) = (StrokeGradientMode::Along, true, BlendMode::Screen);
    add(&mut d, n);

    let r = export_with_report(&d, &options()).unwrap();
    let pdf = text(&r);
    assert!(pdf.contains("/ShadingType") && pdf.contains("/ColorSpace/DeviceCMYK"), "{pdf}");
    assert!(!pdf.contains("/DeviceN"), "{pdf}");
    assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{:?}", r.warnings);
}

#[test]
fn flat_cyan_stroke_slices_use_cmyk_when_the_ramp_mixes_cyan_with_rgb() {
    let mut d = magenta(ColorMode::Rgb);
    let mut gradient = ramp(CYAN, Color::rgb(1.0, 0.0, 0.0));
    gradient.stops[0].offset = 0.6;
    add(&mut d, overprinting_along(gradient));
    let r = export_with_report(&d, &options()).unwrap();
    let pdf = text(&r);
    assert!(pdf.contains("/ColorSpace/DeviceCMYK") && pdf.contains("/C0[1 0 0 0]/C1[1 0 0 0]"), "{pdf}");
    assert!(!pdf.contains("/DeviceN"), "{pdf}");
    assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 1, "{:?}", r.warnings);
}

/// The outline of a square of 60 points in `gradient`, which overprints and runs along it.
fn overprinting_along(gradient: Gradient) -> Node {
    let mut n = square(20.0, 60.0, Paint::None);
    n.appearance = Appearance::basic(Paint::None, paint(gradient), 8.0).into();
    let stroke = n.appearance.stroke_mut().unwrap();
    (stroke.gradient_mode, stroke.overprint) = (StrokeGradientMode::Along, true);
    n
}

/// Adds the spot swatch "Stroke Ink" of `color`.
fn add_stroke_ink(d: &mut Document, color: Color) {
    d.swatches.push(Swatch { name: "Stroke Ink".into(), paint: Paint::solid(color), global: true, spot: true });
}

/// Every slice along a stroke is written in the inks of the whole gradient, the ones between two stops and
/// the ones in one color too.
#[test]
fn the_slices_of_a_spot_gradient_along_a_stroke_are_in_the_inks_of_the_whole_gradient() {
    let mut d = magenta(ColorMode::Cmyk);
    add_stroke_ink(&mut d, YELLOW);
    // The first two sides of the square are cyan alone, and the last one is the spot ink alone.
    let mut gradient = ramp(CYAN, YELLOW);
    gradient.stops[0].offset = 0.6;
    gradient.stops[1] = GradientStop { offset: 0.7, ..spot_stop("Stroke Ink", 1.0, 1.0) };
    add(&mut d, overprinting_along(gradient));
    let r = export_with_report(&d, &options()).unwrap();
    let pdf = text(&r);
    assert_eq!(device_n_inks(&pdf), BTreeSet::from(["/Cyan/Stroke#20Ink"]), "{pdf}");
    assert!(pdf.contains("/C0[1 0]/C1[1 0]") && pdf.contains("/C0[0 1]/C1[0 1]"), "{pdf}");
    assert!(!pdf.contains("/C0[1 0 0 0]"), "{pdf}");
    assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{:?}", r.warnings);
}

/// A side of a square stroke that ends between two stops has the tints of the ink there. The ends of the
/// slices across it have the tint of the ink at a midpoint off center.
#[test]
fn the_slices_of_a_spot_gradient_have_its_tints_between_the_stops() {
    let stops = vec![spot_stop("Stroke Ink", 0.0, 1.0), spot_stop("Stroke Ink", 1.0, 0.5)];
    let mut moved = stops.clone();
    moved[0].midpoint = 0.25;
    for (mode, stops, tints) in [
        (StrokeGradientMode::Along, stops, vec!["/C0[1]/C1[0.875]", "/C0[0.875]/C1[0.75]", "/C0[0.75]/C1[0.625]", "/C0[0.625]/C1[0.5]"]),
        (StrokeGradientMode::Across, moved, vec!["/Bounds[0.25]", "/C0[1]/C1[0.75]", "/C0[0.75]/C1[0.5]"]),
    ] {
        let mut d = magenta(ColorMode::Cmyk);
        add_stroke_ink(&mut d, YELLOW);
        let mut n = overprinting_along(Gradient { stops, ..ramp(YELLOW, YELLOW) });
        n.appearance.stroke_mut().unwrap().gradient_mode = mode;
        add(&mut d, n);
        let r = export_with_report(&d, &options()).unwrap();
        let pdf = text(&r);
        let missing: Vec<_> = tints.into_iter().filter(|tint| !pdf.contains(tint)).collect();
        assert!(missing.is_empty(), "{mode:?}: {missing:?} in {pdf}");
        assert!(pdf.contains("/Separation/Stroke#20Ink"), "{mode:?}: {pdf}");
        assert!(!pdf.contains("/ColorSpace/DeviceCMYK"), "{mode:?}: {pdf}");
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{mode:?}: {:?}", r.warnings);
    }
}

/// The slices of a spot gradient along or across a stroke are in the spot ink. They knock out where the
/// stroke is translucent.
#[test]
fn a_spot_gradient_overprints_along_and_across_a_stroke_and_warns_in_a_translucent_one() {
    for (case, mode, opacity, start, warnings) in [
        ("across", StrokeGradientMode::Across, 1.0, CYAN, 0),
        ("translucent across", StrokeGradientMode::Across, 0.5, CYAN, 1),
        ("along, tints of the spot ink alone", StrokeGradientMode::Along, 1.0, YELLOW, 0),
    ] {
        let mut d = magenta(ColorMode::Cmyk);
        d.swatches.push(Swatch { name: "Stroke Ink".into(), paint: Paint::solid(YELLOW), global: true, spot: true });
        let mut gradient = ramp(start, YELLOW);
        gradient.stops[1].swatch = Some("Stroke Ink".into());
        if start == YELLOW {
            gradient.stops[0].swatch = Some("Stroke Ink".into());
        }
        let mut n = square(20.0, 60.0, Paint::None);
        n.appearance = Appearance::basic(Paint::None, paint(gradient), 8.0).into();
        let stroke = n.appearance.stroke_mut().unwrap();
        (stroke.gradient_mode, stroke.overprint, stroke.opacity) = (mode, true, opacity);
        add(&mut d, n);
        let r = export_with_report(&d, &options()).unwrap();
        let pdf = text(&r);
        assert!(pdf.contains("/Stroke#20Ink"), "{case}: {pdf}");
        // The process inks beside a spot ink name their own color space in the attributes of a DeviceN one.
        let shadings = pdf.replace("/Process<</ColorSpace/DeviceCMYK", "");
        assert!(!shadings.contains("/ColorSpace/DeviceCMYK"), "{case}: {pdf}");
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), warnings, "{case}: {:?}", r.warnings);
    }
}

#[test]
fn a_transparent_end_slice_of_an_overprinting_spot_stroke_does_not_warn() {
    let mut d = magenta(ColorMode::Cmyk);
    d.swatches.push(Swatch { name: "Stroke Ink".into(), paint: Paint::solid(YELLOW), global: true, spot: true });
    let mut gradient = ramp(YELLOW, YELLOW);
    for stop in &mut gradient.stops {
        stop.swatch = Some("Stroke Ink".into());
    }
    gradient.stops[1].opacity = 0.0;
    let mut look = Appearance::basic(Paint::None, paint(gradient), 8.0);
    let stroke = look.stroke_mut().unwrap();
    (stroke.gradient_mode, stroke.overprint, stroke.cap) = (StrokeGradientMode::Along, true, LineCap::Round);
    add(&mut d, Node::path(NodeId(0), shapes::line(Point::new(20.0, 50.0), Point::new(80.0, 50.0)), look));

    let r = export_with_report(&d, &options()).unwrap();
    let pdf = text(&r);
    assert!(pdf.contains("/Stroke#20Ink"), "{pdf}");
    assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{:?}", r.warnings);
}

#[test]
fn a_translucent_spot_gradient_across_a_stroke_warns_about_gradient_knockout_in_pdf_a() {
    let mut d = magenta(ColorMode::Cmyk);
    d.swatches.push(Swatch { name: "Stroke Ink".into(), paint: Paint::solid(CYAN), global: true, spot: true });
    let mut gradient = ramp(CYAN, TINT);
    for stop in &mut gradient.stops {
        stop.swatch = Some("Stroke Ink".into());
    }
    gradient.stops[1].tint = 0.25;
    let mut n = square(20.0, 60.0, Paint::None);
    n.appearance = Appearance::basic(Paint::None, paint(gradient), 8.0).into();
    let stroke = n.appearance.stroke_mut().unwrap();
    (stroke.gradient_mode, stroke.overprint, stroke.opacity) = (StrokeGradientMode::Across, true, 0.5);
    add(&mut d, n);

    let r = export_with_report(&d, &pdf_a()).unwrap();
    assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 1, "{:?}", r.warnings);
    assert_eq!(count(&r, PDFA_KNOCKS_OUT), 0, "{:?}", r.warnings);
}

#[test]
fn gradients_along_or_across_translucent_strokes_knock_out() {
    for mode in [StrokeGradientMode::Along, StrokeGradientMode::Across] {
        let mut n = square(20.0, 60.0, Paint::None);
        n.appearance = Appearance::basic(Paint::None, paint(ramp(CYAN, TINT)), 8.0).into();
        let stroke = n.appearance.stroke_mut().unwrap();
        (stroke.gradient_mode, stroke.overprint, stroke.opacity) = (mode, true, 0.5);
        let mut d = magenta(ColorMode::Cmyk);
        add(&mut d, n);
        let r = export_with_report(&d, &options()).unwrap();
        let pdf = text(&r);
        assert!(pdf.contains("/ColorSpace/DeviceCMYK") && !pdf.contains("/DeviceN"), "{pdf}");
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 1, "{:?}", r.warnings);
    }
}

#[test]
fn a_translucent_gradient_stroke_with_separate_arrowhead_outlines_knocks_out() {
    let mut d = Document::new(250.0, 100.0);
    d.color_mode = ColorMode::Cmyk;
    // The thin line falls below the outline union's precision, so the writer keeps separate outlines.
    let mut look = Appearance::basic(Paint::None, paint(ramp(CYAN, TINT)), 0.005);
    let stroke = look.stroke_mut().unwrap();
    (stroke.end_arrow, stroke.overprint, stroke.opacity) = (Some(Arrowhead::Triangle), true, 0.5);
    add(&mut d, Node::path(NodeId(0), shapes::line(Point::new(20.0, 50.0), Point::new(220.0, 50.0)), look));
    let r = export_with_report(&d, &options()).unwrap();
    let pdf = text(&r);
    assert!(pdf.contains("/ColorSpace/DeviceCMYK") && !pdf.contains("/DeviceN"), "{pdf}");
    assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 1, "{:?}", r.warnings);
}

#[test]
fn a_stroke_gradient_of_cyan_to_paper_white_overprints_in_an_rgb_document() {
    for white in [Color::WHITE, Color::lab(100.0, 0.0, 0.0)] {
        let mut n = square(20.0, 60.0, Paint::None);
        n.appearance = Appearance::basic(Paint::None, paint(ramp(CYAN, white)), 8.0).into();
        let stroke = n.appearance.stroke_mut().unwrap();
        (stroke.gradient_mode, stroke.overprint) = (StrokeGradientMode::Along, true);
        let mut d = magenta(ColorMode::Rgb);
        add(&mut d, n);
        let r = export_with_report(&d, &options()).unwrap();
        let pdf = text(&r);
        assert!(pdf.contains(CYAN_ALONE) && !pdf.contains("/ColorSpace/DeviceRGB"), "{pdf}");
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{:?}", r.warnings);
    }
}

#[test]
fn freeform_points_of_cyan_and_paper_white_overprint_in_an_rgb_document() {
    let white = Color::lab(100.0, 0.0, 0.0);
    let mut freeform = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..ramp(CYAN, white) });
    let points = vec![FreeformPoint::new(Point::new(30.0, 30.0), CYAN), FreeformPoint::new(Point::new(70.0, 70.0), white)];
    freeform.freeform = Some(Freeform { points, ..Default::default() });
    let mut d = magenta(ColorMode::Rgb);
    add_overprinting(&mut d, Paint::Gradient(Box::new(freeform)));
    let r = export_with_report(&d, &options()).unwrap();
    let pdf = text(&r);
    assert!(pdf.contains("/Subtype/Image") && pdf.contains(CYAN_ALONE), "{pdf}");
    assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{:?}", r.warnings);
}

#[test]
fn an_undrawn_rgb_stop_does_not_change_the_inks_of_a_dithered_gradient() {
    for spot in [None, Some("Hidden Ramp Red")] {
        let mut d = magenta(ColorMode::Rgb);
        let red = Color::rgb(1.0, 0.0, 0.0);
        let mut stop = GradientStop::new(0.5, red);
        if let Some(name) = spot {
            d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(red), global: true, spot: true });
            stop.swatch = Some(name.into());
        }
        let mut gradient = Gradient { dither: true, ..ramp(CYAN, TINT) };
        gradient.stops.splice(1..1, [GradientStop::new(0.5, CYAN), stop, GradientStop::new(0.5, TINT)]);
        add_overprinting(&mut d, paint(gradient));
        let r = export_with_report(&d, &options()).unwrap();
        let pdf = text(&r);
        assert!(pdf.contains("/Subtype/Image") && pdf.contains(CYAN_ALONE), "{spot:?}: {pdf}");
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{spot:?}: {:?}", r.warnings);
    }
}

#[test]
fn a_freeform_gradient_seeded_from_a_printing_spot_ramp_knocks_out() {
    for (overprints, warnings) in [(true, 1), (false, 0)] {
        let mut d = magenta(ColorMode::Cmyk);
        d.swatches.push(Swatch { name: "Ramp Ink".into(), paint: Paint::solid(CYAN), global: true, spot: true });
        let mut gradient = Gradient { kind: GradientKind::Freeform, ..ramp(CYAN, TINT) };
        gradient.stops[0].swatch = Some("Ramp Ink".into());
        let mut n = square(20.0, 60.0, paint(gradient));
        n.appearance.fill_mut().unwrap().overprint = overprints;
        add(&mut d, n);

        let r = export_with_report(&d, &options()).unwrap();
        let pdf = text(&r);
        assert!(pdf.contains("/Subtype/Image") && pdf.contains("/ColorSpace/DeviceCMYK") && !pdf.contains("/DeviceN"), "{pdf}");
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), warnings, "{:?}", r.warnings);
    }
}

#[test]
fn a_drawn_zero_tint_spot_stop_in_a_dithered_gradient_adds_no_ink() {
    let mut d = magenta(ColorMode::Rgb);
    let red = Color::rgb(1.0, 0.0, 0.0);
    d.swatches.push(Swatch { name: "Ramp Red".into(), paint: Paint::solid(red), global: true, spot: true });
    let mut gradient = Gradient { dither: true, ..ramp(CYAN, red) };
    let stop = &mut gradient.stops[1];
    (stop.swatch, stop.tint) = (Some("Ramp Red".into()), 0.0);
    add_overprinting(&mut d, paint(gradient));
    let r = export_with_report(&d, &options()).unwrap();
    let pdf = text(&r);
    assert!(pdf.contains("/Subtype/Image") && pdf.contains(CYAN_ALONE), "{pdf}");
    assert!(!pdf.contains("/Ramp#20Red"), "{pdf}");
    assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{:?}", r.warnings);
}

#[test]
fn a_stroke_gradient_of_cyan_and_gray_overprints_in_an_rgb_document() {
    for (from, overprints, warnings) in [(CYAN, true, 0), (Color::gray(0.25), false, 1)] {
        let mut n = square(20.0, 60.0, Paint::None);
        n.appearance = Appearance::basic(Paint::None, paint(ramp(from, Color::gray(0.75))), 8.0).into();
        let stroke = n.appearance.stroke_mut().unwrap();
        (stroke.gradient_mode, stroke.overprint) = (StrokeGradientMode::Along, true);
        let mut d = magenta(ColorMode::Rgb);
        add(&mut d, n);
        let r = export_with_report(&d, &options()).unwrap();
        let pdf = text(&r);
        if overprints {
            assert!(pdf.contains("[/DeviceN[/Cyan/Black]/DeviceCMYK"), "{pdf}");
            assert!(!pdf.contains("/ColorSpace/DeviceRGB"), "{pdf}");
        } else {
            assert!(!pdf.contains("/DeviceN"), "{pdf}");
        }
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), warnings, "{:?}", r.warnings);
    }
}

#[test]
fn a_gray_gradient_to_white_in_an_rgb_document_overprints_only_with_a_cmyk_stop() {
    let black_alone = "[/DeviceN[/Black]/DeviceCMYK";
    for (white, overprints) in [(Color::WHITE, false), (Color::lab(100.0, 0.0, 0.0), false), (NONE, true)] {
        let mut d = magenta(ColorMode::Rgb);
        add_overprinting(&mut d, paint(ramp(Color::gray(0.75), white)));
        let r = export_with_report(&d, &options()).unwrap();
        let pdf = text(&r);
        assert!(pdf.contains("/ShadingType 2"), "{white:?}: {pdf}");
        assert_eq!(pdf.contains(black_alone), overprints, "{white:?}: {pdf}");
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), usize::from(!overprints), "{white:?}: {:?}", r.warnings);
    }
}

#[test]
fn coincident_undrawn_stops_do_not_change_the_inks_shared_by_stroke_slices() {
    for hidden in [YELLOW, Color::rgb(1.0, 0.0, 0.0)] {
        let mut n = square(20.0, 60.0, Paint::None);
        let mut gradient = ramp(CYAN, Color::cmyk(0.0, 0.0, 0.0, 0.75));
        gradient.stops.splice(1..1, [GradientStop::new(0.6, CYAN), GradientStop::new(0.6, hidden), GradientStop::new(0.6, CYAN)]);
        n.appearance = Appearance::basic(Paint::None, paint(gradient), 8.0).into();
        let stroke = n.appearance.stroke_mut().unwrap();
        (stroke.gradient_mode, stroke.overprint) = (StrokeGradientMode::Along, true);
        let mut d = magenta(ColorMode::Rgb);
        add(&mut d, n);
        let r = export_with_report(&d, &options()).unwrap();
        let pdf = text(&r);
        assert!(pdf.contains("[/DeviceN[/Cyan/Black]/DeviceCMYK"), "{pdf}");
        assert!(!pdf.contains(CYAN_ALONE) && !pdf.contains("/Yellow"), "{pdf}");
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{:?}", r.warnings);
    }
}

#[test]
fn type_in_an_overprinting_gradient_without_ink_stays_type() {
    let style = CharStyle { size: 40.0, fill: paint(ramp(NONE, NONE)), overprint_fill: true, ..Default::default() };
    let mut d = magenta(ColorMode::Cmyk);
    add(&mut d, Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 60.0), "M", style)))));
    let mut o = options();
    o.settings = serde_json::from_value(serde_json::json!({"output": {"profiles": "all"}})).unwrap();
    o.settings.compression.compress_text = false;
    let pdf = text(&export_with_report(&d, &o).unwrap());
    assert!(pdf.contains("[/ICCBased ") && pdf.contains("[/Separation/None"), "{pdf}");
    assert!(pdf.contains("/ToUnicode") && !pdf.contains("/ShadingType"), "{pdf}");
}

/// The tiles of an overprinting fill, and the mesh in the art of an overprinting brush stroke, draw
/// where the paint overprints.
#[test]
fn gradients_in_pattern_tiles_and_brush_art_leave_the_other_plates() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    let mut tiled = magenta(ColorMode::Cmyk);
    let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
    tiled.patterns.push(PatternDef { tile, ..PatternDef::new("Tile", vec![Arc::new(square(0.0, 5.0, paint(ramp(CYAN, TINT))))]) });
    add_overprinting(&mut tiled, pattern_paint("Tile"));

    let mut brushed = magenta(ColorMode::Cmyk);
    let mut mesh = GradientMesh::for_path(&shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), 1, 1, CYAN, MeshAppearance::Flat, 0.0).unwrap();
    mesh.points[0].color = TINT;
    let art = Node::new(NodeId(0), NodeKind::Mesh(mesh));
    store(&mut brushed, &[Brush { name: "Mesh".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    let stroke = look.stroke_mut().unwrap();
    (stroke.brush, stroke.overprint) = (Some("Mesh".into()), true);
    add(&mut brushed, Node::path(NodeId(0), shapes::line(Point::new(20.0, 50.0), Point::new(80.0, 50.0)), look));

    for (case, d, shading) in [("tile", tiled, "/ShadingType 2"), ("mesh", brushed, "/ShadingType 6")] {
        let r = export_with_report(&d, &options()).unwrap();
        let pdf = text(&r);
        assert!(pdf.contains(shading) && pdf.contains(CYAN_ALONE), "{case}: {pdf}");
        assert!(!pdf.contains("/ColorSpace/DeviceCMYK"), "{case}: {pdf}");
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{case}");
    }
}

/// A magenta square under a stroke of a scatter brush of `art`, changed by `change`.
fn brushed(art: Node, change: impl FnOnce(&mut StrokeLayer)) -> Document {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    let mut d = magenta(ColorMode::Cmyk);
    store(&mut d, &[Brush { name: "Art".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    let stroke = look.stroke_mut().unwrap();
    stroke.brush = Some("Art".into());
    change(stroke);
    add(&mut d, Node::path(NodeId(0), shapes::line(Point::new(20.0, 50.0), Point::new(80.0, 50.0)), look));
    d
}

/// A mesh of two patches side by side, `opacity` opaque: the points on its right edge are `right`, the others `left`.
fn two_patches(left: &Paint, right: &Paint, opacity: f32) -> Node {
    let path = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 10.0));
    let mut mesh = GradientMesh::for_path_painted(&path, 1, 2, left, MeshAppearance::Flat, 0.0).unwrap();
    for p in &mut mesh.points {
        p.opacity = opacity;
        if p.p.x > 15.0 {
            p.set_paint(right);
        }
    }
    Node::new(NodeId(0), NodeKind::Mesh(mesh))
}

/// The colorants of each DeviceN space in `pdf`, once each.
fn device_n_inks(pdf: &str) -> BTreeSet<&str> {
    pdf.split("[/DeviceN[").skip(1).filter_map(|rest| rest.split(']').next()).collect()
}

/// A mesh with see-through points is written in flat pieces. In overprinting brush art each names the inks of
/// the whole mesh, as the shading of an opaque mesh does, so that a piece of paper white knocks them out.
#[test]
fn the_pieces_of_a_see_through_mesh_set_the_plates_of_the_whole_mesh() {
    for (left, right, inks) in [(NONE, CYAN, "/Cyan"), (YELLOW, CYAN, "/Cyan/Yellow")] {
        for (opacity, shaded) in [(1.0, true), (0.5, false)] {
            let d = brushed(two_patches(&Paint::solid(left), &Paint::solid(right), opacity), |st| st.overprint = true);
            let r = export_with_report(&d, &options()).unwrap();
            let pdf = text(&r);
            assert_eq!(pdf.contains("/ShadingType 6"), shaded, "{inks}: {pdf}");
            assert_eq!(device_n_inks(&pdf), BTreeSet::from([inks]), "{inks}, {opacity}: {pdf}");
            assert!(!pdf.contains(" 0 0 0 k"), "no white or cyan piece in DeviceCMYK: {inks}, {opacity}: {pdf}");
            assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{inks}, {opacity}: {:?}", r.warnings);
        }
    }
}

/// An envelope that leaves `content` in place.
fn enveloped(content: Vec<Node>) -> Node {
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
    let kind = EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
    let envelope = NodeKind::Envelope {
        content: content.into_iter().map(Arc::new).collect(),
        kind: Box::new(kind),
        fidelity: 50.0,
        editing: false,
        options: EnvelopeOptions::default(),
        frame: Box::new(craft_geom::Affine::IDENTITY),
    };
    Node::new(NodeId(0), envelope)
}

/// A mesh in an envelope is written in flat pieces, opaque or not, which set the plates of the whole mesh.
#[test]
fn the_pieces_of_a_mesh_in_an_envelope_set_the_plates_of_the_whole_mesh() {
    for (left, right, inks) in [(NONE, CYAN, "/Cyan"), (YELLOW, CYAN, "/Cyan/Yellow")] {
        for opacity in [1.0, 0.5] {
            let art = enveloped(vec![two_patches(&Paint::solid(left), &Paint::solid(right), opacity)]);
            let r = export_with_report(&brushed(art, |st| st.overprint = true), &options()).unwrap();
            let pdf = text(&r);
            assert_eq!(device_n_inks(&pdf), BTreeSet::from([inks]), "{inks}, {opacity}: {pdf}");
            assert!(!pdf.contains(" 0 0 0 k"), "no white or cyan piece in DeviceCMYK: {inks}, {opacity}: {pdf}");
            assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{inks}, {opacity}: {:?}", r.warnings);
        }
    }
}

/// A mesh that covers other art in its envelope, and one in a repeat, whose copies are not compared, set
/// every process plate, with a warning.
#[test]
fn the_pieces_of_a_mesh_in_other_live_art_knock_out() {
    let mesh = || two_patches(&Paint::solid(NONE), &Paint::solid(CYAN), 1.0);
    let repeat = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(mesh())], 5.0, 5.0);
    for (case, art) in [
        ("over a square", enveloped(vec![square(0.0, 10.0, Paint::solid(YELLOW)), mesh()])),
        ("repeated", Node::new(NodeId(0), NodeKind::Repeat(repeat))),
    ] {
        let r = export_with_report(&brushed(art, |st| st.overprint = true), &options()).unwrap();
        let pdf = text(&r);
        assert_eq!(device_n_inks(&pdf), BTreeSet::from(["/Cyan/Magenta/Yellow/Black"]), "{case}: {pdf}");
        assert!(!pdf.contains("0 0 0 0 k"), "{case}: {pdf}");
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 1, "{case}: {:?}", r.warnings);
    }
}

/// A geometry effect cuts a mesh into pieces before the page is written. In the tiles of an overprinting fill
/// they set the plates of the whole mesh, in an exported file and on composite printed pages. A page for In-RIP
/// Separations converts the colors of an RGB document to CMYK after the mesh is cut.
#[test]
fn the_pieces_that_an_effect_cuts_a_mesh_into_set_the_plates_of_the_whole_mesh() {
    let tiled = |mode: ColorMode, left: Color, right: Color| {
        let mut art = two_patches(&Paint::solid(left), &Paint::solid(right), 1.0);
        let params = serde_json::json!({"moveH": 5.0});
        art.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        let mut d = magenta(mode);
        d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 40.0, 20.0), ..PatternDef::new("Tile", vec![Arc::new(art)]) });
        add_overprinting(&mut d, pattern_paint("Tile"));
        d
    };
    let print = |d: &Document, output: serde_json::Value| {
        let settings = serde_json::from_value(serde_json::json!({"output": output})).unwrap();
        crate::print(d, &crate::PrintOptions { settings, uncompressed: true, ..Default::default() }).unwrap().bytes
    };
    let printed = |d: &Document, mode: &str| print(d, serde_json::json!({"mode": mode}));

    // With Overprint Black, the black pieces leave the cyan below them as it is.
    let d = tiled(ColorMode::Cmyk, Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 1.0 }, CYAN);
    for black in [true, false] {
        let bytes = print(&d, serde_json::json!({"mode": "inRipSeparations", "overprintBlack": black}));
        let pdf = String::from_utf8_lossy(&bytes);
        assert_eq!(device_n_inks(&pdf), BTreeSet::from(["/Cyan/Black"]), "overprint black: {black}: {pdf}");
        assert_eq!(pdf.contains("0 0 0 1 k"), black, "overprint black: {black}: {pdf}");
    }

    let bytes = printed(&tiled(ColorMode::Rgb, Color::WHITE, Color::rgb(0.0, 1.0, 1.0)), "inRipSeparations");
    let pdf = String::from_utf8_lossy(&bytes);
    assert_eq!(device_n_inks(&pdf).len(), 1, "converted: {pdf}");
    assert!(!pdf.contains("0 0 0 0 k"), "converted: {pdf}");

    let d = tiled(ColorMode::Cmyk, NONE, CYAN);
    let exported = export_with_report(&d, &options()).unwrap().bytes;
    for (case, bytes) in [("exported", exported), ("composite", printed(&d, "composite")), ("in-RIP", printed(&d, "inRipSeparations"))] {
        let pdf = String::from_utf8_lossy(&bytes);
        assert_eq!(device_n_inks(&pdf), BTreeSet::from(["/Cyan"]), "{case}: {pdf}");
        assert!(!pdf.contains(" 0 0 0 k"), "{case}: no white or cyan piece in DeviceCMYK: {pdf}");
    }
}

/// The pieces of a mesh share one DeviceN space, which is worked out for the mesh and not for each piece.
#[test]
fn the_pieces_of_a_mesh_share_a_space_that_is_worked_out_once() {
    let spot = Paint::Solid { color: YELLOW, swatch: Some("Ink".into()), tint: 1.0 };
    let [few, many] = [1, 4].map(|patches| {
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 10.0));
        let mut mesh = GradientMesh::for_path_painted(&path, patches, patches, &Paint::solid(CYAN), MeshAppearance::Flat, 0.0).unwrap();
        for (i, p) in mesh.points.iter_mut().enumerate() {
            p.opacity = 0.5;
            p.set_paint(&Paint::solid([CYAN, MAGENTA][i % 2]));
        }
        mesh.points[0].set_paint(&spot);
        let mut d = brushed(Node::new(NodeId(0), NodeKind::Mesh(mesh)), |st| st.overprint = true);
        d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(YELLOW), global: true, spot: true });
        crate::export::INK_SPACES.with(|n| n.set(0));
        let pdf = text(&export_with_report(&d, &options()).unwrap());
        assert_eq!(device_n_inks(&pdf).len(), 1, "{pdf}");
        (crate::export::INK_SPACES.with(std::cell::Cell::get), pdf.matches("scn").count())
    });
    assert!(few.1 > 0 && many.1 > few.1, "{few:?} and {many:?} spaces and pieces");
    assert!(few.0 > 0);
    assert_eq!(few.0, many.0, "{few:?} and {many:?} spaces and pieces");
}

/// A gray piece of a mesh in all four process inks sets their plates too: as black ink alone it would keep the
/// inks below it, which the mesh knocks out.
#[test]
fn the_gray_pieces_of_a_see_through_mesh_in_every_ink_set_every_plate() {
    let rich = Paint::solid(Color::Cmyk { c: 0.4, m: 0.3, y: 0.2, k: 0.9 });
    let d = brushed(two_patches(&Paint::solid(Color::gray(0.6)), &rich, 0.5), |st| st.overprint = true);
    let pdf = text(&export_with_report(&d, &options()).unwrap());
    assert_eq!(device_n_inks(&pdf), BTreeSet::from(["/Cyan/Magenta/Yellow/Black"]), "{pdf}");
    assert!(pdf.contains("0 0 0 0.6 scn") && !pdf.contains("0 0 0 0.6 k"), "{pdf}");
    // Grays alone in an RGB document stay gray, which sets every plate: black ink would show lighter.
    let mut d = brushed(two_patches(&Paint::solid(Color::gray(0.6)), &Paint::solid(Color::gray(0.3)), 0.5), |st| st.overprint = true);
    d.color_mode = ColorMode::Rgb;
    let pdf = text(&export_with_report(&d, &options()).unwrap());
    assert!(device_n_inks(&pdf).is_empty(), "{pdf}");
    // A CMYK destination, where a gray that overprints is written as black ink elsewhere, doesn't change that.
    let mut o = options();
    o.settings.output = serde_json::from_value(serde_json::json!({"conversion": "destination", "destination": crate::DOCUMENT_CMYK})).unwrap();
    let pdf = text(&export_with_report(&d, &o).unwrap());
    assert!(device_n_inks(&pdf).is_empty() && !pdf.contains("0 0 0 0.6 ") && pdf.contains("/OP true"), "a CMYK destination: {pdf}");
}

/// A 0% gray shape in the brush art of an overprinting stroke knocks out with Discard White Overprint on, as in
/// printed separations: it is written as 0% of every plate. With the setting off it leaves the
/// inks below it as they are, as a white in CMYK does.
#[test]
fn a_white_gray_in_overprinting_brush_art_knocks_out_with_discard_white_overprint() {
    for discard in [true, false] {
        let mut art = square(0.0, 10.0, Paint::solid(Color::gray(0.4)));
        let white = square(2.0, 6.0, Paint::solid(Color::gray(0.0)));
        art = Node::group(NodeId(0), vec![Arc::new(art), Arc::new(white)]);
        let mut d = brushed(art, |st| st.overprint = true);
        d.setup.discard_white_overprint = discard;
        let pdf = text(&export_with_report(&d, &options()).unwrap());
        let written = |op: &str| pdf.contains(&format!(" {op} "));
        assert!(pdf.contains("/OP true") && written("0 0 0 0.4 k"), "discard: {discard}: {pdf}");
        assert_eq!((pdf.contains("/Separation/All"), written("0 0 0 0 k")), (discard, !discard), "discard: {discard}: {pdf}");
    }
}

/// The yellow points of a patch at 0% opacity, next to one that fades out, print nothing.
#[test]
fn an_invisible_patch_of_a_mesh_adds_no_plate() {
    let mut art = two_patches(&Paint::solid(CYAN), &Paint::solid(YELLOW), 0.0);
    let NodeKind::Mesh(mesh) = &mut art.kind else { panic!("a mesh") };
    for p in mesh.points.iter_mut().filter(|p| p.p.x < 5.0) {
        p.opacity = 1.0;
    }
    let pdf = text(&export_with_report(&brushed(art, |st| st.overprint = true), &options()).unwrap());
    assert_eq!(device_n_inks(&pdf), BTreeSet::from(["/Cyan"]), "{pdf}");
}

/// A mesh of one spot ink stays in its Separation space, where a piece of paper white prints 0% of the ink,
/// also when the ink has the name of a process ink, which a DeviceN space refuses for a spot ink.
#[test]
fn the_white_pieces_of_a_see_through_mesh_of_one_spot_ink_print_no_tint_of_it() {
    let spot = Paint::Solid { color: CYAN, swatch: Some("Black".into()), tint: 1.0 };
    let mut d = brushed(two_patches(&Paint::solid(NONE), &spot, 0.5), |st| st.overprint = true);
    // The default swatches hold a process one of that name.
    d.swatches.clear();
    d.swatches.push(Swatch { name: "Black".into(), paint: Paint::solid(CYAN), global: true, spot: true });
    let r = export_with_report(&d, &options()).unwrap();
    let pdf = text(&r);
    assert!(pdf.contains("/Separation/Black"), "{pdf}");
    assert_eq!(device_n_inks(&pdf), BTreeSet::new(), "{pdf}");
    assert!(!pdf.contains("0 0 0 0 k"), "{pdf}");
    assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{:?}", r.warnings);
}

/// Every piece of a mesh of Registration and paper white is in the Separation space of every plate, the white
/// ones at 0% of it.
#[test]
fn the_white_pieces_of_a_see_through_registration_mesh_set_every_plate() {
    let art = two_patches(&Paint::solid(NONE), &Paint::registration(), 0.5);
    let r = export_with_report(&brushed(art, |st| st.overprint = true), &options()).unwrap();
    let pdf = text(&r);
    assert!(pdf.contains("/Separation/All"), "{pdf}");
    assert_eq!(device_n_inks(&pdf), BTreeSet::new(), "{pdf}");
    assert!(!pdf.contains("0 0 0 0 k"), "{pdf}");
    assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{:?}", r.warnings);
}

#[test]
fn the_pieces_of_a_see_through_mesh_that_does_not_overprint_stay_in_cmyk() {
    let art = two_patches(&Paint::solid(NONE), &Paint::solid(CYAN), 0.5);
    let pdf = text(&export_with_report(&brushed(art, |_| {}), &options()).unwrap());
    assert_eq!(device_n_inks(&pdf), BTreeSet::new(), "{pdf}");
    assert!(pdf.contains("0 0 0 0 k"), "{pdf}");
}

/// In a stroke below 100% opacity the pieces set every process plate, with the warning an opaque mesh gives.
#[test]
fn the_pieces_of_a_see_through_mesh_knock_out_in_translucent_brush_art() {
    let art = two_patches(&Paint::solid(NONE), &Paint::solid(CYAN), 0.5);
    let r = export_with_report(&brushed(art, |st| (st.overprint, st.opacity) = (true, 0.5)), &options()).unwrap();
    let pdf = text(&r);
    assert_eq!(device_n_inks(&pdf), BTreeSet::from(["/Cyan/Magenta/Yellow/Black"]), "{pdf}");
    assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 1, "{:?}", r.warnings);
}

/// The patch between a spot ink and magenta is written in process inks. Its cyan is a plate that the mesh's own
/// points do not use, so the export warns, and all pieces name that ink and the spot ink too.
#[test]
fn the_pieces_of_a_see_through_mesh_of_a_spot_ink_and_magenta_share_their_plates() {
    let spot = Paint::Solid { color: CYAN, swatch: Some("Ink".into()), tint: 1.0 };
    let mut d = brushed(two_patches(&spot, &Paint::solid(MAGENTA), 0.5), |st| st.overprint = true);
    d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(CYAN), global: true, spot: true });
    let r = export_with_report(&d, &options()).unwrap();
    let pdf = text(&r);
    assert_eq!(device_n_inks(&pdf), BTreeSet::from(["/Cyan/Magenta/Ink"]), "{pdf}");
    assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 1, "{:?}", r.warnings);
}

/// A mesh with a blend mode of its own in overprinting brush art is written in all process inks,
/// also when it has no ink.
#[test]
fn a_blended_mesh_in_overprinting_brush_art_keeps_its_cmyk_colors() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};

    for ink in [CYAN, NONE] {
        let mesh = GradientMesh::for_path(&shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), 1, 1, ink, MeshAppearance::Flat, 0.0).unwrap();
        let mut art = Node::new(NodeId(0), NodeKind::Mesh(mesh));
        art.blend = BlendMode::Screen;
        let mut d = magenta(ColorMode::Cmyk);
        store(&mut d, &[Brush { name: "Mesh".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        let stroke = look.stroke_mut().unwrap();
        (stroke.brush, stroke.overprint) = (Some("Mesh".into()), true);
        add(&mut d, Node::path(NodeId(0), shapes::line(Point::new(20.0, 50.0), Point::new(80.0, 50.0)), look));
        let pdf = text(&export_with_report(&d, &options()).unwrap());
        assert!(pdf.contains("/ShadingType 6") && pdf.contains("/ColorSpace/DeviceCMYK"), "{ink:?}: {pdf}");
        assert!(!pdf.contains(CYAN_ALONE), "{ink:?}: {pdf}");
    }
}

/// Overprinting brush art of one Multiply object with a gradient fill over a yellow one: the gradient
/// covers the yellow in the object's isolated group, so it sets every process plate.
#[test]
fn a_gradient_over_another_fill_of_a_blended_object_in_overprinting_brush_art_covers_it() {
    let mut art = square(0.0, 10.0, Paint::solid(YELLOW));
    art.appearance.items.push(AppearanceItem::Fill(FillLayer::new(paint(ramp(CYAN, TINT)))));
    art.blend = BlendMode::Multiply;
    let pdf = text(&export_with_report(&brushed(art, |st| st.overprint = true), &options()).unwrap());
    assert!(pdf.contains("/Multiply") && pdf.contains("/OP true/op true/OPM 1"), "{pdf}");
    let grouped = |object: &str| ["/Subtype/Form", "/Itrue", "0010k", "scn"].iter().all(|part| object.contains(part));
    assert!(pdf.replace(' ', "").split("endobj").any(grouped), "both fills are in one isolated group: {pdf}");
    assert!(pdf.contains("/ShadingType 2") && pdf.contains("/ColorSpace/DeviceCMYK"), "{pdf}");
    assert!(!pdf.contains(CYAN_ALONE), "{pdf}");
}

#[test]
fn translucent_brush_art_knocks_out_process_gradients_and_meshes() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};

    let mesh = GradientMesh::for_path(&shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), 1, 1, CYAN, MeshAppearance::Flat, 0.0).unwrap();
    let mut spot = ramp(TINT, CYAN);
    for (stop, tint) in spot.stops.iter_mut().zip([0.25, 1.0]) {
        (stop.swatch, stop.tint) = (Some("Brush Ink".into()), tint);
    }
    for (art, resource, warnings) in [
        (square(0.0, 10.0, paint(ramp(CYAN, TINT))), "/ShadingType 2", 1),
        (Node::new(NodeId(0), NodeKind::Mesh(mesh)), "/ShadingType 6", 1),
        (square(0.0, 10.0, paint(spot)), "/Separation/Brush#20Ink", 0),
        (square(0.0, 10.0, Paint::solid(CYAN)), "", 0),
    ] {
        let mut d = magenta(ColorMode::Cmyk);
        d.swatches.push(Swatch { name: "Brush Ink".into(), paint: Paint::solid(CYAN), global: true, spot: true });
        store(&mut d, &[Brush { name: "Art".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        let stroke = look.stroke_mut().unwrap();
        (stroke.brush, stroke.overprint, stroke.opacity) = (Some("Art".into()), true, 0.5);
        add(&mut d, Node::path(NodeId(0), shapes::line(Point::new(20.0, 50.0), Point::new(80.0, 50.0)), look));
        let r = export_with_report(&d, &options()).unwrap();
        let pdf = text(&r);
        assert!(!pdf.contains("/DeviceN"), "{pdf}");
        if resource.is_empty() {
            assert!(!pdf.contains("/ShadingType"), "{pdf}");
        } else {
            assert!(pdf.contains(resource), "{pdf}");
        }
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), warnings, "{resource}: {:?}", r.warnings);
    }
}

/// A gray over other art of the same brush leaves the inks of that art, as CMYK black does there: printed
/// separations make each paint of the art of an overprinting stroke overprint by itself.
#[test]
fn a_gray_over_other_brush_art_leaves_its_inks_as_cmyk_black_does() {
    let brushed_with = |top: Color| {
        let art = vec![Arc::new(square(0.0, 10.0, Paint::solid(CYAN))), Arc::new(square(2.0, 6.0, Paint::solid(top)))];
        let d = brushed(Node::group(NodeId(0), art), |st| st.overprint = true);
        text(&export_with_report(&d, &options()).unwrap())
    };
    let gray = brushed_with(Color::gray(0.5));
    assert!(gray.contains("/OP true") && gray.contains("1 0 0 0 k") && gray.contains("0 0 0 0.5 k"), "{gray}");
    assert!(!gray.contains("0.5 g"), "{gray}");
    assert_eq!(gray, brushed_with(Color::cmyk(0.0, 0.0, 0.0, 0.5)));
}

/// The pieces of a brush stroke, and tiles written one by one, are drawn in one overprinting form. A
/// gradient there that covers other art sets every process plate, so that art does not show through.
#[test]
fn gradients_over_other_brush_art_or_inline_tiles_knock_out() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    let mesh = || {
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0));
        Node::new(NodeId(0), NodeKind::Mesh(GradientMesh::for_path(&square, 1, 1, MAGENTA, MeshAppearance::Flat, 0.0).unwrap()))
    };
    let gradient = |from, to| square(0.0, 5.0, paint(ramp(from, to)));
    for (case, top, at, overprint, covers) in [
        ("a gradient on top", gradient(MAGENTA, NONE), 0.0, false, true),
        ("a gradient without ink on top", gradient(NONE, NONE), 0.0, false, true),
        ("a mesh on top", mesh(), 0.0, false, true),
        ("a gradient beside the other art", gradient(MAGENTA, NONE), 5.0, false, false),
        ("a gradient that overprints on its own", gradient(MAGENTA, NONE), 0.0, true, false),
    ] {
        let mut top = top;
        top.transform(craft_geom::Affine::translate((at, at)), false);
        if let Some(fill) = top.appearance.fill_mut() {
            fill.overprint = overprint;
        }
        let art = vec![Arc::new(square(0.0, 5.0, Paint::solid(CYAN))), Arc::new(top.clone())];

        let mut brushed = magenta(ColorMode::Cmyk);
        let group = Node::new(NodeId(0), NodeKind::Group { children: art.clone(), clip: false });
        store(&mut brushed, &[Brush { name: "Art".into(), kind: BrushKind::Scatter(Scatter { art: group, ..Default::default() }) }]);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        let stroke = look.stroke_mut().unwrap();
        (stroke.brush, stroke.overprint) = (Some("Art".into()), true);
        add(&mut brushed, Node::path(NodeId(0), shapes::line(Point::new(20.0, 50.0), Point::new(80.0, 50.0)), look));

        // A placement past the PDF number limits, a whole number of tiles away, writes the tiles one by one.
        let mut tiled = magenta(ColorMode::Cmyk);
        let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        tiled.patterns.push(PatternDef { tile, ..PatternDef::new("Tile", art) });
        add_overprinting(&mut tiled, Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::translate((2e9, 0.0)) });

        for (place, d) in [("brush", brushed), ("tiles", tiled)] {
            let r = export_with_report(&d, &options()).unwrap();
            let pdf = text(&r);
            assert!(pdf.contains("/OP true/op true/OPM 1"), "{case}, {place}: {pdf}");
            assert!(pdf.contains("/ShadingType"), "{case}, {place}: {pdf}");
            assert_eq!(pdf.contains("/ColorSpace/DeviceCMYK"), covers, "{case}, {place}: {pdf}");
            assert_eq!(pdf.contains("[/DeviceN[/Magenta]/DeviceCMYK"), !covers, "{case}, {place}: {pdf}");
            // The fill of tiles that hold a mesh knocks out whole.
            let whole = place == "tiles" && matches!(top.kind, NodeKind::Mesh(_));
            let warnings = [GRADIENTS_KNOCK_OUT, TILES_KNOCK_OUT].map(|w| count(&r, w));
            assert_eq!(warnings, [usize::from(covers && !whole), usize::from(whole)], "{case}, {place}: {:?}", r.warnings);
        }
    }
}

/// Overprinting brush art of `top` over a cyan square, with the spot ink `name` in the document.
fn spot_over_cyan(name: &str, top: Node) -> Document {
    let art = vec![Arc::new(square(0.0, 10.0, Paint::solid(CYAN))), Arc::new(top)];
    let mut d = brushed(Node::group(NodeId(0), art), |st| st.overprint = true);
    d.swatches.clear();
    d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(MAGENTA), global: true, spot: true });
    d
}

/// The tint `tint` of the spot ink `name` as a gradient stop at `offset`.
fn spot_stop(name: &str, offset: f32, tint: f32) -> GradientStop {
    GradientStop { swatch: Some(name.into()), tint, ..GradientStop::new(offset, MAGENTA) }
}

/// A gradient or mesh with a spot ink that covers other art of the same overprinting brush stroke sets every
/// process plate beside its own ink, so the cyan below it does not show through.
#[test]
fn spot_gradients_and_meshes_over_other_brush_art_set_every_process_plate() {
    let tints = |name: &str| Gradient { stops: vec![spot_stop(name, 0.0, 1.0), spot_stop(name, 1.0, 0.25)], ..ramp(NONE, NONE) };
    let ink = Paint::Solid { color: MAGENTA, swatch: Some("Ink".into()), tint: 1.0 };
    let mut faded = square(0.0, 10.0, paint(Gradient { kind: GradientKind::Diamond, ..tints("Ink") }));
    faded.appearance.fill_mut().unwrap().opacity = 0.5;
    let mixed = Gradient { stops: vec![spot_stop("Ink", 0.0, 1.0), GradientStop::new(1.0, YELLOW)], ..ramp(NONE, NONE) };
    let (with_ink, process) = ("/Cyan/Magenta/Yellow/Black/Ink", "/Cyan/Magenta/Yellow/Black");
    for (case, name, top, inks) in [
        ("tints of the ink", "Ink", square(0.0, 10.0, paint(tints("Ink"))), with_ink),
        ("the ink and yellow", "Ink", square(0.0, 10.0, paint(mixed)), with_ink),
        ("an ink named for a plate", "Black", square(0.0, 10.0, paint(tints("Black"))), process),
        ("an image", "Ink", square(0.0, 10.0, paint(Gradient { dither: true, ..tints("Ink") })), with_ink),
        ("a diamond in a see-through fill", "Ink", faded, with_ink),
        ("a mesh", "Ink", two_patches(&Paint::solid(NONE), &ink, 1.0), with_ink),
        ("a see-through mesh", "Ink", two_patches(&Paint::solid(NONE), &ink, 0.5), with_ink),
    ] {
        let r = export_with_report(&spot_over_cyan(name, top), &options()).unwrap();
        let pdf = text(&r);
        assert_eq!(device_n_inks(&pdf), BTreeSet::from([inks]), "{case}: {pdf}");
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 1, "{case}: {:?}", r.warnings);
    }
}

/// A spot gradient beside the other art of the brush, or one that overprints on its own, is written in its ink
/// alone.
#[test]
fn spot_gradients_that_cover_no_brush_art_or_overprint_keep_the_inks_below() {
    for (case, at, overprint) in [("beside the other art", 10.0, false), ("overprints on its own", 0.0, true)] {
        let gradient = Gradient { stops: vec![spot_stop("Ink", 0.0, 1.0), spot_stop("Ink", 1.0, 0.25)], ..ramp(NONE, NONE) };
        let mut top = square(at, 10.0, paint(gradient));
        top.appearance.fill_mut().unwrap().overprint = overprint;
        let r = export_with_report(&spot_over_cyan("Ink", top), &options()).unwrap();
        let pdf = text(&r);
        assert!(pdf.contains("/ShadingType 2") && pdf.contains("/Separation/Ink"), "{case}: {pdf}");
        assert_eq!(device_n_inks(&pdf), BTreeSet::new(), "{case}: {pdf}");
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{case}: {:?}", r.warnings);
    }
}

/// A PDF/A file holds no DeviceN space, so there such a gradient or mesh is written in process colors, with a
/// warning. One that covers no other art keeps its Separation space.
#[test]
fn spot_gradients_and_meshes_over_other_brush_art_are_in_process_colors_in_pdf_a() {
    let gradient = |at| {
        let stops = vec![spot_stop("Ink", 0.0, 1.0), spot_stop("Ink", 1.0, 0.25)];
        square(at, 10.0, paint(Gradient { stops, ..ramp(NONE, NONE) }))
    };
    let ink = Paint::Solid { color: MAGENTA, swatch: Some("Ink".into()), tint: 1.0 };
    for (case, top, covers) in [
        ("a gradient", gradient(0.0), true),
        ("a see-through mesh", two_patches(&Paint::solid(NONE), &ink, 0.5), true),
        ("a gradient beside the other art", gradient(10.0), false),
    ] {
        let r = export_with_report(&spot_over_cyan("Ink", top), &pdf_a()).unwrap();
        let pdf = text(&r);
        assert_eq!(pdf.contains("/Separation"), !covers, "{case}: {pdf}");
        let warned = r.warnings.iter().any(|w| w.contains("without the spot ink in PDF/A files"));
        assert_eq!(warned, covers, "{case}: {:?}", r.warnings);
    }
}

/// The colorants of a space of every process ink.
const PROCESS: &str = "/Cyan/Magenta/Yellow/Black";
/// The same with the spot ink `Ink`.
const PROCESS_AND_INK: &str = "/Cyan/Magenta/Yellow/Black/Ink";

/// A gradient of tints of the spot ink `name`.
fn spot_ramp(name: &str) -> Gradient {
    Gradient { stops: vec![spot_stop(name, 0.0, 1.0), spot_stop(name, 1.0, 0.25)], ..ramp(NONE, NONE) }
}

/// The spot ink `name` at 100%.
fn full(name: &str) -> Paint {
    Paint::Solid { color: MAGENTA, swatch: Some(name.into()), tint: 1.0 }
}

/// Overprinting brush art of `top` over `below`, in a document with the spot inks `names`.
fn art_over(below: Vec<Node>, top: Node, names: &[&str]) -> Document {
    let art = below.into_iter().chain([top]).map(Arc::new).collect();
    let mut d = brushed(Node::group(NodeId(0), art), |st| st.overprint = true);
    d.swatches.clear();
    d.swatches.extend(names.iter().map(|name| Swatch { name: (*name).into(), paint: Paint::solid(MAGENTA), global: true, spot: true }));
    d
}

/// A square outline in gradient `g`, which runs along or across it.
fn outlined(g: Gradient, mode: StrokeGradientMode) -> Node {
    let mut n = square(3.0, 6.0, Paint::None);
    n.appearance = Appearance::basic(Paint::None, paint(g), 2.0).into();
    n.appearance.stroke_mut().unwrap().gradient_mode = mode;
    n
}

/// A gradient or mesh over art in a spot ink sets the plate of that ink too, at 0%, so the art does not show
/// through it.
#[test]
fn gradients_and_meshes_over_other_brush_art_cover_its_spot_inks() {
    let cyan = |kind: GradientKind| Gradient { kind, ..ramp(CYAN, TINT) };
    let mixed = Gradient { stops: vec![spot_stop("Ink", 0.0, 1.0), GradientStop::new(1.0, YELLOW)], ..ramp(NONE, NONE) };
    let (clear, half) = (Paint::solid(NONE), 0.5);
    let (process, spot) = ("/Cyan/Magenta/Yellow/Black/Under", "/Cyan/Magenta/Yellow/Black/Ink/Under");
    for (case, top, inks) in [
        ("process colors", square(0.0, 10.0, paint(cyan(GradientKind::Linear))), vec![process]),
        ("a conic gradient", square(0.0, 10.0, paint(cyan(GradientKind::Conic))), vec![process]),
        ("a freeform gradient", square(0.0, 10.0, paint(cyan(GradientKind::Freeform))), vec![process]),
        ("a dithered gradient", square(0.0, 10.0, paint(Gradient { dither: true, ..ramp(CYAN, TINT) })), vec![process]),
        ("no ink", square(0.0, 10.0, paint(ramp(NONE, NONE))), vec![process]),
        ("another spot ink", square(0.0, 10.0, paint(spot_ramp("Ink"))), vec![spot]),
        ("another spot ink and yellow", square(0.0, 10.0, paint(mixed)), vec![spot]),
        ("an image of another spot ink", square(0.0, 10.0, paint(Gradient { dither: true, ..spot_ramp("Ink") })), vec![spot]),
        ("the same spot ink", square(0.0, 10.0, paint(spot_ramp("Under"))), vec![process]),
        ("across a stroke", outlined(ramp(CYAN, TINT), StrokeGradientMode::Across), vec![process]),
        ("along a stroke", outlined(spot_ramp("Ink"), StrokeGradientMode::Along), vec![spot]),
        ("a mesh", two_patches(&clear, &Paint::solid(CYAN), 1.0), vec![process]),
        ("a see-through mesh", two_patches(&clear, &Paint::solid(CYAN), half), vec![process]),
        ("a see-through mesh of another spot ink", two_patches(&clear, &full("Ink"), half), vec![spot]),
    ] {
        let d = art_over(vec![square(0.0, 10.0, full("Under"))], top, &["Ink", "Under"]);
        let r = export_with_report(&d, &options()).unwrap();
        let pdf = text(&r);
        assert_eq!(device_n_inks(&pdf), BTreeSet::from_iter(inks), "{case}: {pdf}");
        assert_eq!([GRADIENTS_KNOCK_OUT, COVERED_SPOTS_SHOW].map(|w| count(&r, w)), [1, 0], "{case}: {:?}", r.warnings);
    }
}

/// The colors of an RGB document are written in CMYK beside the spot ink that they cover.
#[test]
fn rgb_gradients_over_other_brush_art_cover_its_spot_inks() {
    let (red, white) = (Color::rgb(1.0, 0.0, 0.0), Color::WHITE);
    for (case, top) in [
        ("a gradient", square(0.0, 10.0, paint(ramp(red, white)))),
        ("a see-through mesh", two_patches(&Paint::solid(red), &Paint::solid(white), 0.5)),
    ] {
        let mut d = art_over(vec![square(0.0, 10.0, full("Under"))], top, &["Under"]);
        d.color_mode = ColorMode::Rgb;
        let r = export_with_report(&d, &options()).unwrap();
        let pdf = text(&r);
        assert_eq!(device_n_inks(&pdf), BTreeSet::from(["/Cyan/Magenta/Yellow/Black/Under"]), "{case}: {pdf}");
        assert_eq!(count(&r, COVERED_SPOTS_SHOW), 0, "{case}: {:?}", r.warnings);
    }
}

/// `n` with the Crop Marks effect, whose marks are drawn in Registration.
fn marked(mut n: Node) -> Node {
    let effect = vectorcraft_doc::Effect { id: "cropMarks".into(), params: serde_json::json!({}), visible: true };
    n.appearance.effects.push(effect);
    n
}

/// The spot inks of the covered art are found in its solid colors, gradients, patterns and effects. Registration
/// prints every spot ink, also in Crop Marks. Art that the gradient does not reach over adds none.
#[test]
fn a_covering_gradient_names_the_spot_inks_of_the_art_it_covers() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, append};

    let mut mesh = two_patches(&Paint::solid(YELLOW), &full("Other"), 1.0);
    if let NodeKind::Mesh(m) = &mut mesh.kind {
        for p in m.points.iter_mut().filter(|p| p.p.x > 5.0) {
            p.opacity = 0.0;
        }
    }
    let mut moved = square(0.0, 10.0, full("Under"));
    let params = serde_json::json!({"moveH": 1.0, "label": "Other"});
    moved.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    let mut hidden = square(0.0, 10.0, full("Other"));
    hidden.visible = false;
    let mut clear = square(0.0, 10.0, full("Under"));
    clear.appearance.fill_mut().unwrap().opacity = 0.0;
    let mut clear_object = square(0.0, 10.0, full("Under"));
    clear_object.opacity = 0.0;
    let mut clear_group = Node::group(NodeId(0), vec![Arc::new(square(0.0, 10.0, full("Under")))]);
    clear_group.opacity = 0.0;
    let mut clear_clip = Node::new(
        NodeId(0),
        NodeKind::Group { children: vec![Arc::new(square(0.0, 10.0, Paint::None)), Arc::new(square(0.0, 10.0, full("Under")))], clip: true },
    );
    clear_clip.opacity = 0.0;
    let mut clear_symbol = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Square".into(), xf: craft_geom::Affine::IDENTITY });
    clear_symbol.opacity = 0.0;
    let part_hidden = Node::group(NodeId(0), vec![Arc::new(moved.clone()), Arc::new(hidden)]);
    let registration = Paint::Solid { color: Color::BLACK, swatch: Some("[Registration]".into()), tint: 1.0 };
    let (under, both) = ("/Cyan/Magenta/Yellow/Black/Under", "/Cyan/Magenta/Yellow/Black/Other/Under");
    for (case, below, inks) in [
        ("a solid color", vec![square(0.0, 10.0, full("Under"))], vec![under]),
        ("a gradient", vec![square(0.0, 10.0, paint(spot_ramp("Under")))], vec![under]),
        ("a pattern", vec![square(0.0, 10.0, pattern_paint("Dots"))], vec![under]),
        ("a pattern with a brushed stroke, which brush art leaves out", vec![square(0.0, 10.0, pattern_paint("Brushed dots"))], vec!["/Cyan"]),
        ("an ink only in a clear mesh patch", vec![mesh], vec![PROCESS]),
        ("an effect label matching a swatch name", vec![moved], vec![under]),
        ("a hidden object beside it", vec![part_hidden], vec![under]),
        ("a fill at 0% opacity", vec![clear], vec![]),
        ("an object at 0% opacity", vec![clear_object], vec![]),
        ("a group at 0% opacity", vec![clear_group], vec![]),
        ("a clipping group at 0% opacity", vec![clear_clip], vec![]),
        ("a symbol instance at 0% opacity", vec![clear_symbol], vec![]),
        ("Registration", vec![square(0.0, 10.0, registration)], vec![both]),
        ("Crop Marks", vec![marked(square(2.0, 2.0, Paint::solid(YELLOW)))], vec![both]),
        ("no spot ink below", vec![square(0.0, 10.0, Paint::solid(YELLOW)), square(20.0, 10.0, full("Under"))], vec![]),
        ("0% of the ink", vec![square(0.0, 10.0, Paint::Solid { color: NONE, swatch: Some("Under".into()), tint: 0.0 })], vec![]),
    ] {
        let mut d = art_over(below, square(0.0, 10.0, paint(ramp(CYAN, TINT))), &["Under", "Other"]);
        let kind = BrushKind::Art(ArtBrush { art: square(0.0, 1.0, Paint::solid(YELLOW)), ..Default::default() });
        append(&mut d, &[Brush { name: "Ribbon".into(), kind }]);
        for (name, brush) in [("Dots", None), ("Brushed dots", Some("Ribbon".into()))] {
            let mut dot = square(1.0, 2.0, Paint::None);
            dot.appearance = Appearance::basic(full("Under"), Paint::solid(YELLOW), 1.0).into();
            dot.appearance.stroke_mut().unwrap().brush = brush;
            d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 5.0, 5.0), ..PatternDef::new(name, vec![Arc::new(dot)]) });
        }
        d.symbols.push(vectorcraft_doc::Symbol { name: "Square".into(), art: Arc::new(square(0.0, 10.0, full("Under"))), dynamic: false });
        let pdf = text(&export_with_report(&d, &options()).unwrap());
        assert!(pdf.contains("/ShadingType 2"), "{case}: {pdf}");
        assert_eq!(device_n_inks(&pdf), BTreeSet::from_iter(inks), "{case}: {pdf}");
    }
}

/// The own fills of the members of a compound path are not drawn, nor are those in a group that is a clipping
/// path. The steps of a blend show the ink of its hidden keys. A symbol instance shows the inks it gives its art,
/// and type only those of the fills and strokes that show.
#[test]
fn a_covering_gradient_names_only_the_inks_that_groups_of_covered_objects_draw() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};

    let under = || Arc::new(square(0.0, 8.0, full("Under")));
    let yellow = || Arc::new(square(2.0, 4.0, Paint::solid(YELLOW)));
    let mut ring = Node::new(NodeId(0), NodeKind::Compound { children: vec![under(), yellow()], rule: craft_geom::FillRule::EvenOdd });
    ring.appearance = Appearance::basic(Paint::solid(YELLOW), Paint::None, 0.0).into();
    let clipped = |clip: Arc<Node>| Node::new(NodeId(0), NodeKind::Group { children: vec![clip, yellow()], clip: true });
    let hidden_key = |at: f64| {
        let mut key = square(at, 2.0, full("Under"));
        key.visible = false;
        Arc::new(key)
    };
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let steps = Node::new(NodeId(0), NodeKind::Blend { children: vec![hidden_key(0.0), hidden_key(6.0)], spec: spec.clone() });
    // The steps near the first key take its pattern and mix the opacities of both keys.
    let mut clear_fill = square(0.0, 2.0, pattern_paint("Dots"));
    clear_fill.appearance.fill_mut().unwrap().opacity = 0.0;
    let alone = clear_fill.clone();
    let opaque_key = Arc::new(square(6.0, 2.0, Paint::solid(YELLOW)));
    let faded = Node::new(NodeId(0), NodeKind::Blend { children: vec![Arc::new(clear_fill), opaque_key], spec });
    // Instances of "Square", and type with an ink that it does not show.
    let instance = || Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Square".into(), xf: craft_geom::Affine::IDENTITY });
    let yellow_paint = || Paint::solid(YELLOW);
    let (mut overridden, mut recolored, mut stained) = (instance(), instance(), instance());
    overridden.extras_mut().symbol_overrides =
        vec![vectorcraft_doc::SymbolOverride { path: vec![], fill: Some(yellow_paint()), ..Default::default() }];
    recolored.extras_mut().repeater_color = Some(Box::new(yellow_paint()));
    stained.appearance = Appearance::basic(yellow_paint(), Paint::None, 0.0).into();
    let clear_type = |(fill, fill_opacity): (Paint, f32), path: Option<Appearance>| {
        let style = CharStyle { size: 8.0, fill, fill_opacity, ..Default::default() };
        let mut t = TextObject::point(Point::new(0.0, 8.0), "M", style);
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)) };
        t.type_path_paint = path.map(Box::new);
        Node::new(NodeId(0), NodeKind::Text(Box::new(t)))
    };
    let mut clear_path = Appearance::basic(full("Under"), full("Under"), 1.0);
    clear_path.fill_mut().unwrap().opacity = 0.0;
    clear_path.stroke_mut().unwrap().visible = false;
    let covered = "/Cyan/Magenta/Yellow/Black/Under";
    for (case, art, inks) in [
        ("the members of a compound path", ring, vec![]),
        ("a group as the clipping path", clipped(Arc::new(Node::group(NodeId(0), vec![under()]))), vec![]),
        ("a filled clipping path", clipped(under()), vec![covered]),
        ("a clipping path with Crop Marks alone", clipped(Arc::new(marked(square(0.0, 8.0, Paint::None)))), vec![covered]),
        ("the hidden keys of a blend", steps, vec![covered]),
        ("a fill at 0% opacity in a key of a blend", faded, vec![covered]),
        ("a fill at 0% opacity in no blend", alone, vec![]),
        ("a symbol instance", instance(), vec![covered]),
        ("an instance with a fill of its own", overridden, vec![]),
        ("an instance in the color of a repeater", recolored, vec![]),
        ("a stained instance", stained, vec![]),
        ("characters", clear_type((full("Under"), 1.0), None), vec![covered]),
        ("characters at 0% opacity", clear_type((full("Under"), 0.0), None), vec![]),
        ("the clear fill and hidden stroke of a type path", clear_type((yellow_paint(), 1.0), Some(clear_path)), vec![]),
    ] {
        let mut d = art_over(vec![square(0.0, 10.0, pattern_paint("Tile"))], square(0.0, 10.0, paint(ramp(CYAN, TINT))), &["Under"]);
        d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 10.0), ..PatternDef::new("Tile", vec![Arc::new(art)]) });
        d.patterns
            .push(PatternDef { tile: Rect::new(0.0, 0.0, 2.0, 2.0), ..PatternDef::new("Dots", vec![Arc::new(square(0.0, 1.0, full("Under")))]) });
        d.symbols.push(vectorcraft_doc::Symbol { name: "Square".into(), art: under(), dynamic: true });
        let pdf = text(&export_with_report(&d, &options()).unwrap());
        assert!(pdf.contains("/ShadingType 2"), "{case}: {pdf}");
        assert_eq!(device_n_inks(&pdf), BTreeSet::from_iter(inks), "{case}: {pdf}");
    }
}

/// A group that is a clipping path only clips, so a gradient over what it clips names none of the inks of its
/// members.
#[test]
fn a_covering_gradient_leaves_out_the_inks_of_a_group_that_only_clips() {
    let group = |clip: bool| {
        let inner = vec![Arc::new(square(0.0, 10.0, Paint::None)), Arc::new(square(0.0, 10.0, full("Under")))];
        Arc::new(Node::new(NodeId(0), NodeKind::Group { children: inner, clip }))
    };
    for (case, clips) in [("a clipping group", group(true)), ("a group", group(false))] {
        let clipped = Node::new(NodeId(0), NodeKind::Group { children: vec![clips, Arc::new(square(0.0, 10.0, full("Other")))], clip: true });
        let d = art_over(vec![clipped], square(0.0, 10.0, paint(ramp(CYAN, TINT))), &["Under", "Other"]);
        let pdf = text(&export_with_report(&d, &options()).unwrap());
        assert_eq!(device_n_inks(&pdf), BTreeSet::from(["/Cyan/Magenta/Yellow/Black/Other"]), "{case}: {pdf}");
    }
}

/// A covered image counts its inked spot plates or the spot ink used to colorize it.
#[test]
fn a_covering_gradient_names_the_inked_spot_plates_of_an_image() {
    use vectorcraft_doc::color_mask::ColorMask;
    use vectorcraft_doc::separated::{InkPlate, Separated};
    let under = "/Cyan/Magenta/Yellow/Black/Under";
    for (case, tint, colorize, (proxy, masked), (pdfa, psd), covered) in [
        ("an inked plate", 128, None, (false, false), (false, false), Some(under)),
        ("an empty plate", 0, None, (false, false), (false, false), None),
        ("a composite plate image in PDF/A", 128, None, (false, false), (true, false), None),
        ("a PSD with an ICC profile", 128, None, (false, false), (false, true), Some(under)),
        ("colorized in process ink", 128, Some(Paint::solid(YELLOW)), (false, false), (false, false), None),
        ("colorized in spot ink", 128, Some(full("Ink")), (false, false), (false, false), Some(PROCESS_AND_INK)),
        ("a color preview", 128, Some(full("Ink")), (true, false), (false, false), Some(under)),
        ("colorized through a color mask", 128, Some(full("Ink")), (true, true), (false, false), Some(PROCESS_AND_INK)),
    ] {
        let plate = |name: &str, cmyk: [f32; 4], tint: u8| InkPlate { name: name.into(), cmyk, data: vec![tint; 2] };
        let plates = vec![plate("Cyan", [1.0, 0.0, 0.0, 0.0], 255), plate("Under", [0.0, 1.0, 0.0, 0.0], tint)];
        let plates = Separated::new(2, 1, plates).unwrap();
        let mut blob = if psd {
            let icc = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::GENERIC_CMYK).unwrap();
            vectorcraft_doc::ImageBlob::psd_separated_tiff(&plates, None, None, Some(&icc))
        } else {
            vectorcraft_doc::ImageBlob::separated_tiff(&plates, None, &[])
        }
        .unwrap();
        let shown = masked.then(|| blob.clone());
        if proxy {
            blob.proxy = Some(blob.bytes.clone());
        }
        let image = vectorcraft_doc::ImageObject {
            key: "img".into(),
            width: 2,
            height: 1,
            xf: craft_geom::Affine::scale(5.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut image = Node::new(NodeId(0), NodeKind::Image(Box::new(image)));
        image.extras_mut().colorize = colorize.map(Box::new);
        if masked {
            image.extras_mut().color_mask = Some(Box::new(ColorMask {
                key: "shown".into(),
                from: "img".into(),
                background: Default::default(),
                colors: vec![],
                contiguous: false,
                measure: Default::default(),
                tolerance: 0.0,
                softness: 0.0,
            }));
        }
        let mut d = art_over(vec![image], square(0.0, 10.0, paint(ramp(CYAN, TINT))), &["Under", "Ink"]);
        d.images.insert("img".into(), blob);
        if let Some(shown) = shown {
            d.images.insert("shown".into(), shown);
        }
        let o = if pdfa { pdf_a() } else { options() };
        let report = export_with_report(&d, &o).unwrap();
        assert_eq!(count(&report, COVERED_SPOTS_SHOW), 0, "{case}: {:?}", report.warnings);
        let pdf = text(&report);
        assert!(pdf.contains("/ShadingType 2") && pdf.contains("/Subtype/Image"), "{case}: {pdf}");
        let inks = device_n_inks(&pdf);
        for space in [under, PROCESS_AND_INK, "/Cyan/Magenta/Yellow/Black/Ink/Under"] {
            assert_eq!(inks.contains(space), covered == Some(space), "{case}: {pdf}");
        }
    }
}

/// A Perceptual gradient over a spot ink is a shading, as one with a spot ink of its own is.
#[test]
fn a_perceptual_gradient_over_a_spot_ink_is_a_shading() {
    let top = Gradient { method: GradientMethod::Perceptual, ..ramp(CYAN, TINT) };
    let d = art_over(vec![square(0.0, 10.0, full("Under"))], square(0.0, 10.0, paint(top)), &["Under"]);
    let pdf = text(&export_with_report(&d, &options()).unwrap());
    assert!(pdf.contains("/ShadingType 2") && !pdf.contains("/Subtype/Image"), "{pdf}");
    assert_eq!(device_n_inks(&pdf), BTreeSet::from(["/Cyan/Magenta/Yellow/Black/Under"]), "{pdf}");
}

/// A gradient that can't name the spot inks it covers warns that they print through it.
#[test]
fn covered_spot_inks_that_a_gradient_can_not_name_are_reported() {
    let under = || vec![square(0.0, 10.0, full("Under"))];
    let cyan = || square(0.0, 10.0, paint(ramp(CYAN, TINT)));
    let mesh = || two_patches(&Paint::solid(NONE), &Paint::solid(CYAN), 0.5);
    let red = Gradient { kind: GradientKind::Freeform, ..ramp(Color::rgb(1.0, 0.0, 0.0), Color::WHITE) };
    for (case, below, top, mode, o, warnings) in [
        ("a PDF/A file", under(), cyan(), ColorMode::Cmyk, pdf_a(), 1),
        ("a mesh in a PDF/A file", under(), mesh(), ColorMode::Cmyk, pdf_a(), 1),
        ("a PDF/A file without a covered spot ink", vec![square(0.0, 10.0, Paint::solid(YELLOW))], cyan(), ColorMode::Cmyk, pdf_a(), 0),
        ("an image in RGB colors", under(), square(0.0, 10.0, paint(red)), ColorMode::Rgb, options(), 1),
    ] {
        let mut d = art_over(below, top, &["Under"]);
        d.color_mode = mode;
        let r = export_with_report(&d, &o).unwrap();
        assert_eq!(device_n_inks(&text(&r)), BTreeSet::new(), "{case}");
        assert_eq!(count(&r, COVERED_SPOTS_SHOW), warnings, "{case}: {:?}", r.warnings);
    }
}

/// A PDF 1.4 color space holds eight inks. The spot inks of a covering gradient come before the ones it covers,
/// and a gradient of more than four is written in process colors.
#[test]
fn a_covering_gradient_in_pdf_1_4_names_at_most_four_spot_inks() {
    let mut o = options();
    o.settings.compatibility = crate::Compatibility::Pdf14;
    let names = ["A", "B", "C", "D", "E"];
    let all = |names: &[&str]| {
        let stops = names.iter().enumerate().map(|(i, name)| spot_stop(name, i as f32 / 4.0, 1.0)).collect();
        square(0.0, 10.0, paint(Gradient { stops, ..ramp(NONE, NONE) }))
    };
    let below = |names: &[&str]| -> Vec<Node> { names.iter().map(|name| square(0.0, 10.0, full(name))).collect() };
    let cyan = square(0.0, 10.0, paint(ramp(CYAN, TINT)));
    let plain = || vec![square(0.0, 10.0, Paint::solid(CYAN))];
    let four = vec!["/Cyan/Magenta/Yellow/Black/A/B/C/D"];
    for (case, below, top, inks, warnings) in [
        ("four covered inks", below(&names[..4]), cyan.clone(), four.clone(), 0),
        ("five covered inks", below(&names), cyan, four.clone(), 1),
        ("two inks over three", below(&names[2..]), all(&names[..2]), four.clone(), 1),
        ("four inks of its own", plain(), all(&names[..4]), four, 0),
        ("five inks of its own", plain(), all(&names), vec![], 0),
    ] {
        let r = export_with_report(&art_over(below, top, &names), &o).unwrap();
        let pdf = text(&r);
        assert!(pdf.contains("/ShadingType 2"), "{case}: {pdf}");
        assert_eq!(device_n_inks(&pdf), BTreeSet::from_iter(inks), "{case}: {pdf}");
        assert_eq!(count(&r, COVERED_SPOTS_SHOW), warnings, "{case}: {:?}", r.warnings);
    }
}

/// The most pixels of an image in `pdf`.
fn image_pixels(pdf: &str) -> u64 {
    let sides = |key: &str| -> Vec<u64> {
        let digits = |rest: &str| rest.trim_start().chars().take_while(char::is_ascii_digit).collect::<String>();
        pdf.split(key).skip(1).map(digits).filter(|d| !d.is_empty()).map(|d| d.parse().unwrap()).collect()
    };
    sides("/Width ").into_iter().zip(sides("/Height ")).map(|(w, h)| w * h).max().unwrap()
}

/// The size of an image in inks counts a byte a pixel for each colorant and one for the opacity. An ink named
/// for a process plate adds no colorant. The covered inks are left out before the gradient's own.
#[test]
fn a_covering_gradient_image_at_the_size_limit_keeps_its_ink() {
    use crate::images::TEST_MAX_COLOR_BYTES;
    let with_under = "/Cyan/Magenta/Yellow/Black/Ink/Under";
    for (case, name, below, bytes, inks, warnings) in [
        ("an ink named for a plate", "Black", Paint::solid(CYAN), 5, vec![PROCESS], 0),
        ("an ink named for a plate, past the limit", "Black", Paint::solid(CYAN), 4, vec![], 0),
        ("the covered ink too", "Ink", full("Under"), 7, vec![with_under], 0),
        ("no room for the covered ink", "Ink", full("Under"), 6, vec![PROCESS_AND_INK], 1),
        ("no room for its own ink", "Ink", full("Under"), 5, vec![], 1),
    ] {
        let top = square(0.0, 10.0, paint(Gradient { dither: true, ..spot_ramp(name) }));
        let mut d = art_over(vec![square(0.0, 10.0, below)], top, &[name, "Under"]);
        // The side of an image is then no whole number of pixels, so every copy of the art rounds up alike.
        d.raster_effects_ppi = 300.0;
        let pixels = image_pixels(&text(&export_with_report(&d, &options()).unwrap()));
        let old = TEST_MAX_COLOR_BYTES.replace(bytes * pixels);
        let r = export_with_report(&d, &options());
        TEST_MAX_COLOR_BYTES.set(old);
        let r = r.unwrap();
        let pdf = text(&r);
        assert!(pdf.contains("/Subtype/Image"), "{case}: {pdf}");
        assert_eq!(device_n_inks(&pdf), BTreeSet::from_iter(inks), "{case}: {pdf}");
        assert_eq!(count(&r, COVERED_SPOTS_SHOW), warnings, "{case}: {:?}", r.warnings);
    }
}

/// A pattern whose cell knocks out has no inks of earlier art to cover, in a tiling pattern or in tiles written
/// one by one, so a spot gradient in it stays in its ink alone where the pattern fill covers other brush art.
#[test]
fn a_spot_gradient_in_a_cell_that_knocks_out_keeps_its_separation() {
    for (case, far) in [("a tiling pattern", 0.0), ("tiles written one by one", 2e9)] {
        let fill = Paint::Pattern { pattern: "Cell".into(), xf: craft_geom::Affine::translate((far, 0.0)) };
        let mut d = art_over(vec![square(0.0, 10.0, Paint::solid(CYAN))], square(0.0, 10.0, fill), &["Ink"]);
        // The see-through yellow over the gradient can't overprint as one with it.
        let mut veil = square(0.0, 5.0, Paint::solid(YELLOW));
        veil.appearance.fill_mut().unwrap().opacity = 0.5;
        let art = vec![Arc::new(square(0.0, 5.0, paint(spot_ramp("Ink")))), Arc::new(veil)];
        d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 10.0), ..PatternDef::new("Cell", art) });
        let r = export_with_report(&d, &options()).unwrap();
        let pdf = text(&r);
        assert!(pdf.contains("/ShadingType 2") && pdf.contains("/Separation/Ink"), "{case}: {pdf}");
        assert_eq!(device_n_inks(&pdf), BTreeSet::new(), "{case}: {pdf}");
        assert_eq!(count(&r, TILES_KNOCK_OUT), 1, "{case}: {:?}", r.warnings);
    }
}

/// A spot gradient over other art also sets every process plate in tiles written one by one, and along or across
/// a stroke in the art.
#[test]
fn spot_gradients_over_art_in_inline_tiles_and_on_strokes_set_every_process_plate() {
    let mut tiled = magenta(ColorMode::Cmyk);
    tiled.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(MAGENTA), global: true, spot: true });
    let art = vec![Arc::new(square(0.0, 5.0, Paint::solid(CYAN))), Arc::new(square(0.0, 5.0, paint(spot_ramp("Ink"))))];
    tiled.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 10.0), ..PatternDef::new("Tile", art) });
    add_overprinting(&mut tiled, Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::translate((2e9, 0.0)) });
    let stroked = |mode| spot_over_cyan("Ink", outlined(spot_ramp("Ink"), mode));
    for (case, d) in [("tiles", tiled), ("across", stroked(StrokeGradientMode::Across)), ("along", stroked(StrokeGradientMode::Along))] {
        let r = export_with_report(&d, &options()).unwrap();
        let pdf = text(&r);
        assert_eq!(device_n_inks(&pdf), BTreeSet::from([PROCESS_AND_INK]), "{case}: {pdf}");
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 1, "{case}: {:?}", r.warnings);
    }
}

/// A composite print job keeps the colors shown, so there a covering gradient of an ink named for a process plate
/// is written in process colors. Another ink keeps its plate.
#[test]
fn a_covering_gradient_of_an_ink_named_for_a_plate_prints_in_process_colors_in_a_composite() {
    for (name, inks) in [("Black", vec![]), ("Ink", vec![PROCESS_AND_INK])] {
        let d = spot_over_cyan(name, square(0.0, 10.0, paint(spot_ramp(name))));
        let settings = serde_json::from_value(serde_json::json!({"output": {"mode": "composite"}})).unwrap();
        let printed = crate::print(&d, &crate::PrintOptions { settings, uncompressed: true, ..Default::default() }).unwrap();
        let pdf = String::from_utf8_lossy(&printed.bytes);
        assert!(pdf.contains("/ShadingType 2"), "{name}: {pdf}");
        assert_eq!(device_n_inks(&pdf), BTreeSet::from_iter(inks), "{name}: {pdf}");
    }
}

/// A flat color in place of a gradient or mesh piece that covers other brush art sets every process plate. As
/// DeviceCMYK it would leave the cyan below it, since the art overprints with `/OPM 1`.
#[test]
fn flat_colors_of_covering_gradients_and_meshes_set_every_process_plate() {
    let half = Color::Cmyk { c: 0.0, m: 0.5, y: 0.0, k: 0.0 };
    let named = Paint::Solid { color: half, swatch: Some("Magenta".into()), tint: 0.5 };
    // A composite print job shows the color of a spot ink named for a process ink.
    let d = spot_over_cyan("Magenta", two_patches(&named, &named, 0.5));
    let settings = serde_json::from_value(serde_json::json!({"output": {"mode": "composite"}})).unwrap();
    let printed = crate::print(&d, &crate::PrintOptions { settings, uncompressed: true, ..Default::default() }).unwrap().bytes;

    let one_stop = Gradient { stops: vec![GradientStop::new(0.0, YELLOW)], ..ramp(NONE, NONE) };
    let exported = export_with_report(&spot_over_cyan("Ink", square(0.0, 10.0, paint(one_stop))), &options()).unwrap().bytes;
    let one_gray = Gradient { stops: vec![GradientStop::new(0.0, Color::gray(0.5))], ..ramp(NONE, NONE) };
    let gray = spot_over_cyan("Ink", square(0.0, 10.0, paint(one_gray)));
    // Grays are black ink in PDF/X-4.
    let mut x4 = options();
    (x4.settings.standard, x4.settings.compatibility) = (Standard::PdfX4, Standard::PdfX4.version());
    let black = export_with_report(&gray, &x4).unwrap().bytes;
    for (case, bytes, flat) in [
        ("a mesh in a composite print job", printed, "0 0.5 0 0 k"),
        ("a gradient of one stop", exported, "0 0 1 0 k"),
        ("a gradient of one gray stop in PDF/X-4", black, "0 0 0 0.5 k"),
    ] {
        let pdf = String::from_utf8_lossy(&bytes);
        assert_eq!(device_n_inks(&pdf), BTreeSet::from(["/Cyan/Magenta/Yellow/Black"]), "{case}: {pdf}");
        assert!(!pdf.contains(flat), "{case}: {pdf}");
    }
    // Elsewhere the gray stays a DeviceGray color, which sets every process plate itself.
    let pdf = text(&export_with_report(&gray, &options()).unwrap());
    assert_eq!(device_n_inks(&pdf), BTreeSet::new(), "{pdf}");
    assert!(pdf.contains(" 0.5 g ") && !pdf.contains("0 0 0 0.5 k"), "{pdf}");
}

/// The pieces of a mesh that is written in process colors without its spot ink set the plate of a covered spot
/// ink too.
#[test]
fn the_process_pieces_of_a_covering_spot_mesh_cover_the_spot_inks_below() {
    let top = two_patches(&full("Magenta"), &full("Magenta"), 0.5);
    let d = art_over(vec![square(0.0, 10.0, full("Under"))], top, &["Magenta", "Under"]);
    let settings = serde_json::from_value(serde_json::json!({"output": {"mode": "composite"}})).unwrap();
    let printed = crate::print(&d, &crate::PrintOptions { settings, uncompressed: true, ..Default::default() }).unwrap();
    let pdf = String::from_utf8_lossy(&printed.bytes);
    assert_eq!(device_n_inks(&pdf), BTreeSet::from(["/Cyan/Magenta/Yellow/Black/Under"]), "{pdf}");
}

/// Where the spot inks of a mesh fit in no DeviceN space with its process inks, every piece of it is in
/// process colors, also one whose own spot ink would fit.
#[test]
fn the_pieces_of_a_mesh_with_too_many_spot_inks_are_all_in_process_colors() {
    let colors = [CYAN, MAGENTA, YELLOW, Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 1.0 }, Color::Cmyk { c: 1.0, m: 1.0, y: 0.0, k: 0.0 }];
    let inks: Vec<Swatch> =
        colors.into_iter().enumerate().map(|(i, c)| Swatch { name: format!("Ink {i}"), paint: Paint::solid(c), global: true, spot: true }).collect();
    let path = shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 10.0));
    let mut mesh = GradientMesh::for_path_painted(&path, 1, 9, &Paint::solid(CYAN), MeshAppearance::Flat, 0.0).unwrap();
    for r in 0..2 {
        for c in 0..10 {
            // Every second patch has one ink in all its corners, and the ones between them mix two.
            let ink = c / 2;
            let at = mesh.idx(r, c);
            mesh.points[at].opacity = 0.5;
            mesh.points[at].set_paint(&Paint::Solid { color: colors[ink], swatch: Some(inks[ink].name.clone()), tint: 1.0 });
        }
    }
    let mut pdf14 = options();
    pdf14.settings.compatibility = crate::Compatibility::Pdf14;
    for covers in [true, false] {
        let mut art = vec![Arc::new(Node::new(NodeId(0), NodeKind::Mesh(mesh.clone())))];
        if covers {
            art.insert(0, Arc::new(square(0.0, 10.0, Paint::solid(CYAN))));
        }
        let mut d = brushed(Node::group(NodeId(0), art), |st| st.overprint = true);
        d.swatches.extend(inks.iter().cloned());
        let r = export_with_report(&d, &pdf14).unwrap();
        let pdf = text(&r);
        assert_eq!(device_n_inks(&pdf), BTreeSet::from(["/Cyan/Magenta/Yellow/Black"]), "covers: {covers}: {pdf}");
        assert!(!pdf.contains("/Separation"), "covers: {covers}: {pdf}");
        let warned = r.warnings.iter().filter(|w| w.contains("can't share a DeviceN color space")).count();
        assert_eq!(warned, 1, "covers: {covers}: {:?}", r.warnings);
    }
}

/// Where one gradient covers other art, another that overprints on its own still leaves the inks below it.
#[test]
fn a_gradient_that_overprints_on_its_own_beside_a_covering_one_keeps_the_inks_below() {
    let mut own = square(5.0, 5.0, paint(ramp(YELLOW, NONE)));
    own.appearance.fill_mut().unwrap().overprint = true;
    let covering = square(0.0, 4.0, paint(ramp(MAGENTA, NONE)));
    let art = vec![Arc::new(square(0.0, 4.0, Paint::solid(CYAN))), Arc::new(covering), Arc::new(own)];
    let mut d = magenta(ColorMode::Cmyk);
    let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
    d.patterns.push(PatternDef { tile, ..PatternDef::new("Tile", art) });
    add_overprinting(&mut d, Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::translate((2e9, 0.0)) });
    let r = export_with_report(&d, &options()).unwrap();
    let pdf = text(&r);
    assert!(pdf.contains("/ColorSpace/DeviceCMYK") && pdf.contains("[/DeviceN[/Yellow]/DeviceCMYK"), "{pdf}");
    assert!(!pdf.contains("/DeviceN[/Magenta]"), "{pdf}");
    assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 1, "{:?}", r.warnings);
}

#[test]
fn a_gradient_in_the_inline_tiles_of_a_translucent_fill_knocks_out() {
    let mut d = magenta(ColorMode::Cmyk);
    let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
    d.patterns.push(PatternDef { tile, ..PatternDef::new("Tile", vec![Arc::new(square(0.0, 5.0, paint(ramp(CYAN, TINT))))]) });
    let mut n = square(20.0, 60.0, Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::translate((2e9, 0.0)) });
    let fill = n.appearance.fill_mut().unwrap();
    (fill.overprint, fill.opacity) = (true, 0.5);
    add(&mut d, n);
    let r = export_with_report(&d, &options()).unwrap();
    let pdf = text(&r);
    assert!(pdf.contains("/ShadingType 2") && !pdf.contains("/DeviceN"), "{pdf}");
    assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 1, "{:?}", r.warnings);
}

/// A slice in all four process inks has none below it to keep.
#[test]
fn slices_of_every_process_ink_do_not_warn_in_pdf_a() {
    let dark = Color::cmyk(0.9, 0.9, 0.9, 0.9);
    for (from, to, warnings) in [(dark, dark, 0), (CYAN, TINT, 1)] {
        let mut n = square(20.0, 60.0, Paint::None);
        n.appearance = Appearance::basic(Paint::None, paint(ramp(from, to)), 8.0).into();
        let stroke = n.appearance.stroke_mut().unwrap();
        (stroke.gradient_mode, stroke.overprint) = (StrokeGradientMode::Along, true);
        let mut d = magenta(ColorMode::Cmyk);
        add(&mut d, n);
        let r = export_with_report(&d, &pdf_a()).unwrap();
        assert!(text(&r).contains("/ShadingType"));
        assert_eq!(count(&r, PDFA_KNOCKS_OUT), warnings, "{:?}", r.warnings);
    }
}

/// Two gradients that can't be written in the inks they put down warn once between them.
#[test]
fn overprinting_gradients_that_knock_out_warn_once() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let hue = Gradient { method: GradientMethod::HueClockwise, ..ramp(CYAN, YELLOW) };
    let contour = Gradient { kind: GradientKind::Contour, ..ramp(CYAN, TINT) };
    let mut grays = ramp(Color::gray(1.0), Color::gray(0.25));
    grays.stops.splice(1..1, [GradientStop::new(0.5, Color::gray(0.75)), GradientStop::new(0.5, CYAN), GradientStop::new(0.5, Color::gray(0.5))]);
    for (case, mode, gradient) in [
        ("RGB", ColorMode::Rgb, ramp(red, Color::WHITE)),
        ("RGB whites", ColorMode::Rgb, ramp(Color::WHITE, Color::WHITE)),
        ("near whites in RGB", ColorMode::Rgb, ramp(Color::rgb(0.999, 0.999, 0.999), Color::WHITE)),
        ("RGB and CMYK", ColorMode::Rgb, ramp(red, CYAN)),
        ("cyan to a near white in RGB", ColorMode::Rgb, ramp(CYAN, Color::rgb(0.999, 0.999, 0.999))),
        ("grays in RGB", ColorMode::Rgb, ramp(Color::gray(1.0), Color::gray(0.25))),
        ("dithered grays in RGB", ColorMode::Rgb, Gradient { dither: true, ..ramp(Color::gray(1.0), Color::gray(0.25)) }),
        ("grays with an undrawn cyan stop in RGB", ColorMode::Rgb, grays),
        ("hue wheel", ColorMode::Cmyk, hue),
        ("contour", ColorMode::Cmyk, contour),
    ] {
        let mut d = magenta(mode);
        add(&mut d, square(20.0, 60.0, paint(gradient.clone())));
        assert_eq!(count(&export_with_report(&d, &options()).unwrap(), GRADIENTS_KNOCK_OUT), 0, "{case}: none overprints");
        add_overprinting(&mut d, paint(gradient.clone()));
        add_overprinting(&mut d, paint(gradient));
        let r = export_with_report(&d, &options()).unwrap();
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 1, "{case}: {:?}", r.warnings);
        assert!(!text(&r).contains("/DeviceN"), "{case}");
    }
}

/// Converted to RGB, an image of an overprinting gray gradient knocks out in the grays it has when it
/// is not marked to overprint.
#[test]
fn a_gray_gradient_image_converted_to_rgb_keeps_its_grays() {
    let mut o = options();
    o.settings = serde_json::from_value(serde_json::json!({"output": {"conversion": "destination", "destination": SRGB}})).unwrap();
    o.settings.compression.compress_text = false;
    let grays = || paint(Gradient { dither: true, ..ramp(Color::gray(1.0), Color::gray(0.25)) });
    let mut plain = magenta(ColorMode::Cmyk);
    add(&mut plain, square(20.0, 60.0, grays()));
    let [plain, overprinting] = [(plain, 0), (over_magenta(grays()), 1)].map(|(d, warnings)| {
        let r = export_with_report(&d, &o).unwrap();
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), warnings, "{:?}", r.warnings);
        import(&r.bytes).unwrap().images.values().map(|image| image.bytes.to_vec()).collect::<Vec<_>>()
    });
    assert_eq!(plain.len(), 1);
    assert!(plain == overprinting, "the pixels are the same");
}

/// The image of a dithered gradient has no noise in its white pixels, so that they stay free of ink when
/// the file is printed or converted to CMYK.
#[test]
fn a_dithered_gradient_image_keeps_its_whites_clear() {
    // A linear or conic gradient without dither is an image only with the Perceptual method.
    let perceptual = GradientMethod::Perceptual;
    for (kind, method) in [(GradientKind::Contour, GradientMethod::Classic), (GradientKind::Linear, perceptual), (GradientKind::Conic, perceptual)] {
        // Whether the file is the same with and without dither.
        let same = |to| {
            let [noisy, plain] = [true, false].map(|dither| {
                let mut d = Document::new(100.0, 100.0);
                d.color_mode = ColorMode::Rgb;
                add(&mut d, square(20.0, 60.0, paint(Gradient { kind, method, dither, ..ramp(Color::WHITE, to) })));
                export_with_report(&d, &options()).unwrap()
            });
            assert!(text(&noisy).contains("/Subtype/Image") && text(&plain).contains("/Subtype/Image"), "{kind:?}: images");
            noisy.bytes == plain.bytes
        };
        assert_eq!([Color::WHITE, Color::BLACK].map(same), [true, false], "{kind:?}");
    }
}

/// PDF/A files hold no DeviceN space and overprint in mode 0, so process colors set every plate there.
#[test]
fn overprinting_process_colors_warn_once_in_pdf_a() {
    let all = |v: f32| Color::cmyk(v, v, v, v);
    let mut hidden_inks = ramp(CYAN, TINT);
    hidden_inks.stops.splice(1..1, [GradientStop::new(0.5, CYAN), GradientStop::new(0.5, all(0.5)), GradientStop::new(0.5, TINT)]);
    for (case, fill, warnings) in [
        ("gradient", paint(ramp(CYAN, TINT)), 1),
        ("dithered gradient", paint(Gradient { dither: true, ..ramp(CYAN, TINT) }), 1),
        ("solid", Paint::solid(CYAN), 1),
        ("a gradient of every ink", paint(ramp(all(0.5), all(0.25))), 0),
        ("a gradient with undrawn inks", paint(hidden_inks), 1),
        ("a solid of every ink", Paint::solid(all(0.5)), 0),
    ] {
        let mut d = over_magenta(fill.clone());
        add_overprinting(&mut d, fill);
        let r = export_with_report(&d, &pdf_a()).unwrap();
        assert_eq!(count(&r, PDFA_KNOCKS_OUT), warnings, "{case}: {:?}", r.warnings);
        assert!(!text(&r).contains("/DeviceN"), "{case}");
        assert_eq!(count(&export_with_report(&d, &options()).unwrap(), PDFA_KNOCKS_OUT), 0, "{case}: not in PDF/A");
    }
}

/// The one color of a pattern with more tiles than a fill places blends as the art of the tiles does, so
/// it knocks out no inks in PDF/A. Art that overprints before its object blends does there. In other files
/// the color overprints with the fill, and is marked again when its art overprints.
#[test]
fn the_one_color_of_blending_tiles_does_not_knock_out() {
    for (blend, overprint, warnings) in [(BlendMode::Normal, false, 1), (BlendMode::Multiply, false, 0), (BlendMode::Multiply, true, 1)] {
        let mut art = square(0.0, 10.0, Paint::solid(CYAN));
        art.blend = blend;
        art.appearance.fill_mut().unwrap().overprint = overprint;
        let mut d = magenta(ColorMode::Cmyk);
        let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        d.patterns.push(PatternDef { tile, ..PatternDef::new("Tile", vec![Arc::new(art)]) });
        add_overprinting(&mut d, Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::scale(1e-7) });
        let r = export_with_report(&d, &pdf_a()).unwrap();
        assert!(r.warnings.iter().any(|w| w.contains("written as one color")), "{blend:?}: {:?}", r.warnings);
        assert_eq!(count(&r, PDFA_KNOCKS_OUT), warnings, "{blend:?}, the art overprints: {overprint}: {:?}", r.warnings);
        let pdf = text(&export_with_report(&d, &options()).unwrap());
        assert!(pdf.contains("/VCop"), "{blend:?}, the art overprints: {overprint}: the fill overprints");
        assert!(!pdf.contains("/VCko"), "{blend:?}, the art overprints: {overprint}");
    }
}

/// In a fill that knocks out, the one color of a pattern overprints as the art of the tiles does: not when
/// its fill is in Multiply, and when only its object is.
#[test]
fn the_one_color_of_tiles_in_a_fill_that_knocks_out_overprints_as_their_art_does() {
    let (normal, multiply) = (BlendMode::Normal, BlendMode::Multiply);
    let cases = [(normal, normal, 1.0), (normal, multiply, 1.0), (multiply, normal, 1.0), (normal, multiply, 0.5), (multiply, normal, 0.5)];
    let marked = cases.map(|(fill, object, opacity)| {
        let mut art = square(0.0, 10.0, Paint::solid(CYAN));
        art.blend = object;
        let row = art.appearance.fill_mut().unwrap();
        (row.blend, row.overprint) = (fill, true);
        let mut d = magenta(ColorMode::Cmyk);
        let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        d.patterns.push(PatternDef { tile, ..PatternDef::new("Tile", vec![Arc::new(art)]) });
        let mut n = square(20.0, 60.0, Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::scale(1e-7) });
        n.appearance.fill_mut().unwrap().opacity = opacity;
        add(&mut d, n);
        let r = export_with_report(&d, &options()).unwrap();
        assert!(r.warnings.iter().any(|w| w.contains("written as one color")), "{:?}", r.warnings);
        text(&r).contains("/VCop")
    });
    assert_eq!(marked, [true, true, false, true, false]);
}

#[test]
fn an_overprinting_gradient_opens_with_its_cmyk_colors() {
    let bytes = export_with_report(&over_magenta(paint(ramp(CYAN, YELLOW))), &options()).unwrap().bytes;
    let mut ends = vec![];
    import(&bytes).unwrap().walk(|n| {
        for item in &n.appearance.items {
            if let Paint::Gradient(g) = item.paint() {
                ends.extend(g.gradient.stops.first().zip(g.gradient.stops.last()).map(|(a, b)| [a.color, b.color]));
            }
        }
    });
    assert_eq!(ends, [[CYAN, YELLOW]]);
}

/// An overprinting fill or stroke of an object with a blend mode sets only the inks it puts down, and the
/// object blends the result (ISO 32000-1, 11.7.4.3). One without ink sets no ink in DeviceCMYK, where mode 1
/// keeps the inks below: a Separation of None would leave them out of the blending.
#[test]
fn an_overprinting_paint_of_a_blending_object_sets_only_its_own_inks() {
    let [cyan, gray, none] = [paint(ramp(CYAN, TINT)), Paint::solid(Color::gray(0.5)), paint(ramp(NONE, NONE))];
    for (mode, stroke) in [(BlendMode::Screen, false), (BlendMode::Screen, true), (BlendMode::Multiply, false)] {
        let written = |own: &Paint, overprint: bool| {
            let mut n = square(20.0, 60.0, own.clone());
            if stroke {
                n.appearance = Appearance::basic(Paint::None, own.clone(), 8.0).into();
                n.appearance.stroke_mut().unwrap().overprint = overprint;
            } else {
                n.appearance.fill_mut().unwrap().overprint = overprint;
            }
            n.blend = mode;
            let mut d = magenta(ColorMode::Cmyk);
            add(&mut d, n);
            let r = export_with_report(&d, &options()).unwrap();
            assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{mode:?}, stroke: {stroke}: {:?}", r.warnings);
            text(&r)
        };
        let case = format!("{mode:?}, stroke: {stroke}");
        let sets = |pdf: &str, color: &str| pdf.contains(&format!("{color} {}", if stroke { "K" } else { "k" }));

        let pdf = written(&cyan, true);
        assert!(pdf.contains(CYAN_ALONE) && !pdf.contains("/ColorSpace/DeviceCMYK"), "{case}: {pdf}");
        let pdf = written(&cyan, false);
        assert!(!pdf.contains(CYAN_ALONE) && pdf.contains("/ColorSpace/DeviceCMYK"), "{case}, knocks out: {pdf}");
        assert!(sets(&written(&gray, true), "0 0 0 0.5"), "{case}: the gray is black ink");
        assert!(!sets(&written(&gray, false), "0 0 0 0.5"), "{case}: a gray that knocks out sets every ink");
        let pdf = written(&none, true);
        assert!(sets(&pdf, "0 0 0 0") && !pdf.contains("/ShadingType") && !pdf.contains("/Separation/None"), "{case}: {pdf}");
    }
}

/// An opaque gradient without ink is written as an image where it is dithered or freeform. In an overprinting
/// fill of an object with a blend mode it is a solid color instead, because an image would knock out the inks
/// below.
#[test]
fn an_inkless_gradient_drawn_as_an_image_keeps_the_inks_below_in_a_blending_object() {
    let kind = |kind| paint(Gradient { kind, dither: true, ..ramp(NONE, NONE) });
    let points = [30.0, 70.0].map(|at| FreeformPoint::new(Point::new(at, at), NONE));
    let mut freeform = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..ramp(NONE, NONE) });
    freeform.freeform = Some(Freeform { points: points.to_vec(), ..Default::default() });
    // The points are drawn in place of the stops.
    let unused_ink = GradientPaint { gradient: Gradient { kind: GradientKind::Freeform, ..spot_ramp("Ink") }, ..freeform.clone() };
    // The second stop is at a lower offset than the first, so the ramp never reaches it.
    let stops = [(0.8, NONE, 1.0), (0.2, CYAN, 0.5), (0.6, NONE, 1.0), (1.0, NONE, 1.0)];
    let stops = stops.map(|(at, color, opacity)| GradientStop { opacity, ..GradientStop::new(at, color) });
    let undrawn = paint(Gradient { stops: stops.to_vec(), dither: true, ..ramp(NONE, NONE) });
    let written = |own: &Paint, overprint: bool| {
        let mut n = square(20.0, 60.0, own.clone());
        n.appearance.fill_mut().unwrap().overprint = overprint;
        n.blend = BlendMode::Screen;
        let mut d = magenta(ColorMode::Cmyk);
        d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(MAGENTA), global: true, spot: true });
        add(&mut d, n);
        export_with_report(&d, &options()).unwrap()
    };
    let masks = |own: &Paint| text(&written(own, true)).matches("/S/Alpha").count();
    assert_eq!(masks(&undrawn), masks(&kind(GradientKind::Linear)), "a stop that is not drawn needs no mask for its opacity");
    // Opaque up to the middle and clear after it.
    let stops = [(0.0, 1.0), (0.5, 1.0), (0.5, 0.0), (1.0, 0.0)];
    let stops = stops.map(|(at, opacity)| GradientStop { opacity, ..GradientStop::new(at, NONE) });
    let half = paint(Gradient { stops: stops.to_vec(), ..ramp(NONE, NONE) });
    assert!(masks(&half) > masks(&kind(GradientKind::Linear)), "the clear half needs a mask");
    for (case, own) in [
        ("linear", kind(GradientKind::Linear)),
        ("radial", kind(GradientKind::Radial)),
        ("conic", kind(GradientKind::Conic)),
        ("diamond", kind(GradientKind::Diamond)),
        ("freeform", Paint::Gradient(Box::new(freeform))),
        ("freeform with a spot ink in its unused stops", Paint::Gradient(Box::new(unused_ink))),
        ("linear with a see-through stop that is not drawn", undrawn),
    ] {
        let r = written(&own, true);
        let pdf = text(&r);
        assert!(pdf.contains("0 0 0 0 k") && !pdf.contains("/Subtype/Image"), "{case}: {pdf}");
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{case}: {:?}", r.warnings);
        let pdf = text(&written(&own, false));
        assert!(!pdf.contains("0 0 0 0 k") && pdf.contains("/Subtype/Image"), "{case}, knocks out: {pdf}");
    }
}

/// A gradient of `kind` without ink whose second stop is clear.
fn fading(kind: GradientKind) -> Gradient {
    let mut g = Gradient { kind, ..ramp(NONE, NONE) };
    g.stops[1].opacity = 0.0;
    g
}

/// The page with `n` in Screen over magenta, and how often it warns that a gradient knocks out.
fn screened(mut n: Node) -> (String, usize) {
    n.blend = BlendMode::Screen;
    let mut d = magenta(ColorMode::Cmyk);
    add(&mut d, n);
    let r = export_with_report(&d, &options()).unwrap();
    (text(&r), count(&r, GRADIENTS_KNOCK_OUT))
}

/// Whether the page `pdf` of [`screened`] has an alpha soft mask beside that of its own group, which a blend
/// mode on the page opens in a CMYK document.
fn masked(pdf: &str) -> bool {
    pdf.matches("/S/Alpha").count() > 1
}

/// In an overprinting fill of an object with a blend mode, a gradient without ink that fades is a solid color
/// without ink through a soft mask of its opacities. The mask is a shading where one can hold the gradient,
/// also for a dithered one, and an image otherwise.
#[test]
fn a_fading_inkless_gradient_of_a_blending_object_is_a_color_through_a_mask() {
    let points = [(30.0, 1.0), (70.0, 0.0)].map(|(at, opacity)| FreeformPoint { opacity, ..FreeformPoint::new(Point::new(at, at), NONE) });
    let mut freeform = GradientPaint::new(fading(GradientKind::Freeform));
    freeform.freeform = Some(Freeform { points: points.to_vec(), ..Default::default() });
    for (case, own, image) in [
        ("linear", paint(fading(GradientKind::Linear)), false),
        ("radial", paint(fading(GradientKind::Radial)), false),
        ("conic", paint(fading(GradientKind::Conic)), false),
        ("dithered", paint(Gradient { dither: true, ..fading(GradientKind::Linear) }), false),
        ("repeating", paint(Gradient { spread: GradientSpread::Repeat, ..fading(GradientKind::Linear) }), false),
        ("diamond", paint(fading(GradientKind::Diamond)), true),
        ("freeform", Paint::Gradient(Box::new(freeform)), true),
    ] {
        let written = |overprint: bool| {
            let mut n = square(20.0, 60.0, own.clone());
            n.appearance.fill_mut().unwrap().overprint = overprint;
            screened(n)
        };
        let (pdf, knock_outs) = written(true);
        assert!(pdf.contains("0 0 0 0 k") && masked(&pdf), "{case}: {pdf}");
        assert_eq!((pdf.contains("/Subtype/Image"), knock_outs), (image, 0), "{case}: {pdf}");
        let (pdf, _) = written(false);
        assert!(!pdf.contains("0 0 0 0 k") && !masked(&pdf), "{case}, knocks out: {pdf}");
    }
}

/// The stroke of an object with a blend mode and its characters keep the inks below a gradient without ink
/// that fades, as its fill does: also a gradient along or across the stroke, and characters stay type.
#[test]
fn a_fading_inkless_gradient_in_a_stroke_or_type_of_a_blending_object_is_a_color_through_a_mask() {
    for mode in [StrokeGradientMode::Within, StrokeGradientMode::Along, StrokeGradientMode::Across] {
        let mut n = square(20.0, 60.0, Paint::None);
        n.appearance = Appearance::basic(Paint::None, paint(fading(GradientKind::Linear)), 8.0).into();
        let stroke = n.appearance.stroke_mut().unwrap();
        (stroke.gradient_mode, stroke.overprint) = (mode, true);
        let (pdf, knock_outs) = screened(n);
        assert!(pdf.contains("0 0 0 0 K") && masked(&pdf), "{mode:?}: {pdf}");
        assert_eq!(knock_outs, 0, "{mode:?}");
    }
    for dither in [false, true] {
        let fill = paint(Gradient { dither, ..fading(GradientKind::Linear) });
        let style = CharStyle { size: 40.0, fill, overprint_fill: true, ..Default::default() };
        let (pdf, knock_outs) = screened(Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 60.0), "M", style)))));
        assert!(pdf.contains("0 0 0 0 k") && masked(&pdf) && pdf.contains("/ToUnicode"), "dither: {dither}: {pdf}");
        assert_eq!(knock_outs, 0, "dither: {dither}");
    }
}

/// A type object's own fill and the stroke of its characters keep the inks below a gradient without ink that
/// fades too, also where a repeating gradient fills the outline of a stroke in type that is scaled up.
#[test]
fn a_fading_inkless_gradient_in_the_own_fill_or_character_stroke_of_type_is_a_color_through_a_mask() {
    let type_at = |style: CharStyle, scale: f64| {
        let mut t = TextObject::point(Point::new(20.0, 60.0), "M", CharStyle { size: 40.0 / scale, fill: Paint::None, ..style });
        t.xf *= craft_geom::Affine::scale(scale);
        Node::new(NodeId(0), NodeKind::Text(Box::new(t)))
    };
    let stroked = |spread: GradientSpread, scale: f64| {
        let stroke = paint(Gradient { spread, ..fading(GradientKind::Linear) });
        type_at(CharStyle { stroke, stroke_width: 3.0 / scale, overprint_stroke: true, ..Default::default() }, scale)
    };
    let mut filled = type_at(CharStyle::default(), 1.0);
    filled.appearance = Appearance::basic(paint(fading(GradientKind::Linear)), Paint::None, 0.0).into();
    filled.appearance.fill_mut().unwrap().overprint = true;
    for (case, n) in [
        ("the type's own fill", filled),
        ("a character stroke", stroked(GradientSpread::Pad, 1.0)),
        ("a repeating character stroke", stroked(GradientSpread::Repeat, 1.0)),
        ("a repeating character stroke scaled up", stroked(GradientSpread::Repeat, 3.0)),
    ] {
        let (pdf, knock_outs) = screened(n);
        assert!((pdf.contains("0 0 0 0 k") || pdf.contains("0 0 0 0 K")) && masked(&pdf), "{case}: {pdf}");
        assert_eq!(knock_outs, 0, "{case}");
    }
}

/// Color glyphs paint themselves, whatever the fill of their characters, so the soft mask of a gradient
/// without ink that fades does not cover them: they are drawn as images after it, and not as text in it.
#[test]
fn color_glyphs_are_not_in_the_mask_of_a_fading_inkless_gradient() {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colour_bitmap_family, colour_bitmap_font};
    vectorcraft_text::FontDb::global().add_font(colour_bitmap_font(true).unwrap());
    let written = |text: &str, fill: Gradient| {
        let family = colour_bitmap_family(true).into();
        let style = CharStyle { size: 40.0, font_family: family, fill: paint(fill), overprint_fill: true, ..Default::default() };
        screened(Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 60.0), text, style)))))
    };
    for (text, plain_type) in [(COLOUR_CHAR.to_string(), false), (format!("M{COLOUR_CHAR}"), true)] {
        // A color glyph written as text is an image in a Type 3 font.
        let (pdf, _) = written(&text, ramp(NONE, NONE));
        assert!(pdf.contains("/Type3") && !masked(&pdf), "{text}, opaque: {pdf}");
        let (pdf, knock_outs) = written(&text, fading(GradientKind::Linear));
        // The mask is around the outline of the other character, and a color glyph has none.
        assert_eq!(pdf.contains("0 0 0 0 k") && masked(&pdf), plain_type, "{text}: {pdf}");
        assert!(pdf.contains("/Subtype/Image"), "{text}: {pdf}");
        assert_eq!((pdf.contains("/Type3"), pdf.contains("/ToUnicode"), knock_outs), (false, plain_type, 0), "{text}: {pdf}");
    }
}

/// The mask of a stroke's gradient that is drawn as an image covers what the stroke paints, whatever its miter
/// limit.
#[test]
fn the_mask_image_of_a_strokes_inkless_gradient_covers_the_stroke_alone() {
    let widths = [2.0, 20.0].map(|miter_limit| {
        let mut n = square(20.0, 60.0, Paint::None);
        n.appearance = Appearance::basic(Paint::None, paint(fading(GradientKind::Diamond)), 8.0).into();
        let stroke = n.appearance.stroke_mut().unwrap();
        (stroke.miter_limit, stroke.overprint) = (miter_limit, true);
        let (pdf, _) = screened(n);
        assert!(masked(&pdf), "miter limit {miter_limit}: {pdf}");
        let width = pdf.split("/Width ").nth(1).and_then(|rest| rest.split(|c: char| !c.is_ascii_digit()).next());
        width.and_then(|digits| digits.parse::<u32>().ok()).unwrap()
    });
    assert_eq!(widths[0], widths[1]);
}

/// A fill or stroke below 100% opacity in an object with a blend mode keeps the inks below a gradient without
/// ink too, where the gradient is drawn in a clipped area or in slices.
#[test]
fn a_see_through_paint_of_an_inkless_gradient_in_a_blending_object_does_not_knock_out() {
    let mut filled = square(20.0, 60.0, paint(Gradient { dither: true, ..ramp(NONE, NONE) }));
    let fill = filled.appearance.fill_mut().unwrap();
    (fill.opacity, fill.overprint) = (0.5, true);
    let mut stroked = square(20.0, 60.0, Paint::None);
    stroked.appearance = Appearance::basic(Paint::None, paint(ramp(NONE, NONE)), 8.0).into();
    let stroke = stroked.appearance.stroke_mut().unwrap();
    (stroke.gradient_mode, stroke.opacity, stroke.overprint) = (StrokeGradientMode::Along, 0.5, true);
    for (case, n, color) in [("a fill", filled, "0 0 0 0 k"), ("a stroke", stroked, "0 0 0 0 K")] {
        let (pdf, knock_outs) = screened(n);
        assert!(pdf.contains(color) && !pdf.contains("/Subtype/Image") && !pdf.contains("/ShadingType"), "{case}: {pdf}");
        assert_eq!(knock_outs, 0, "{case}");
    }
}

/// In an RGB document, a CMYK stop that colors nothing leaves a white gradient in RGB. The second stop is at
/// a lower offset than the first, so the ramp never reaches it.
#[test]
fn an_undrawn_cmyk_stop_leaves_an_inkless_gradient_of_a_blending_object_in_rgb() {
    let written = |first: Color| {
        let stops = [(0.8, first), (0.2, CYAN), (0.6, Color::WHITE), (1.0, Color::WHITE)];
        let stops = stops.map(|(at, color)| GradientStop::new(at, color)).to_vec();
        let mut n = square(20.0, 60.0, paint(Gradient { dither: true, ..Gradient::new(GradientKind::Linear, stops) }));
        n.appearance.fill_mut().unwrap().overprint = true;
        n.blend = BlendMode::Screen;
        let mut d = magenta(ColorMode::Rgb);
        add(&mut d, n);
        let pdf = text(&export_with_report(&d, &options()).unwrap());
        [pdf.contains("0 0 0 0 k"), pdf.contains("/Subtype/Image")]
    };
    assert_eq!(written(Color::WHITE), [false, true], "no drawn stop is in CMYK");
    assert_eq!(written(NONE), [true, false], "the first stop is in CMYK and drawn");
}

/// The tiles of an overprinting fill take part in the blending of its object where they have no ink too.
#[test]
fn an_inkless_gradient_in_overprinting_tiles_takes_part_in_the_blending_of_the_object() {
    let written = |blend: BlendMode| {
        let mut d = magenta(ColorMode::Cmyk);
        let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        let art = vec![Arc::new(square(0.0, 5.0, Paint::solid(CYAN))), Arc::new(square(5.0, 4.0, paint(ramp(NONE, NONE))))];
        d.patterns.push(PatternDef { tile, ..PatternDef::new("Tile", art) });
        let mut n = square(20.0, 60.0, pattern_paint("Tile"));
        n.appearance.fill_mut().unwrap().overprint = true;
        n.blend = blend;
        add(&mut d, n);
        let pdf = text(&export_with_report(&d, &options()).unwrap());
        [pdf.contains("0 0 0 0 k"), pdf.contains("[/Separation/None")]
    };
    assert_eq!([BlendMode::Normal, BlendMode::Screen].map(written), [[false, true], [true, false]]);
}

/// The overprinting characters of an object with a blend mode set only the inks they put down.
#[test]
fn overprinting_type_of_a_blending_object_sets_only_its_own_inks() {
    let written = |fill: Paint, overprint_fill: bool| {
        let style = CharStyle { size: 40.0, fill, overprint_fill, ..Default::default() };
        let mut n = Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 60.0), "M", style))));
        n.blend = BlendMode::Screen;
        let mut d = magenta(ColorMode::Cmyk);
        add(&mut d, n);
        text(&export_with_report(&d, &options()).unwrap())
    };
    let cyan_alone = [true, false].map(|overprint| written(paint(ramp(CYAN, TINT)), overprint).contains(CYAN_ALONE));
    let black_ink = [true, false].map(|overprint| written(Paint::solid(Color::gray(0.5)), overprint).contains("0 0 0 0.5 k"));
    assert_eq!([cyan_alone, black_ink], [[true, false]; 2]);
}

/// An object with a blend mode in the art of an overprinting brush stroke blends in all its inks.
#[test]
fn a_gray_in_overprinting_brush_art_sets_every_ink_only_in_an_object_that_blends() {
    let written = |blend: BlendMode| {
        let mut art = square(0.0, 10.0, Paint::solid(Color::gray(0.5)));
        art.blend = blend;
        text(&export_with_report(&brushed(art, |st| st.overprint = true), &options()).unwrap())
    };
    let in_black = [BlendMode::Normal, BlendMode::Screen].map(|blend| written(blend).contains("0 0 0 0.5 k"));
    assert_eq!(in_black, [true, false]);
}

/// The blend mode of a stroke or fill applies to its brush art, or its tiles written one by one, as a group:
/// a gradient in the group that overprints on its own keeps the inks below it there.
#[test]
fn a_gradient_overprints_in_the_group_of_a_screen_brush_stroke_or_inline_tiles() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    let mut own = square(0.0, 5.0, paint(ramp(CYAN, TINT)));
    own.appearance.fill_mut().unwrap().overprint = true;
    for (brushed, mode) in [(true, BlendMode::Normal), (true, BlendMode::Screen), (false, BlendMode::Normal), (false, BlendMode::Screen)] {
        let mut d = magenta(ColorMode::Cmyk);
        if brushed {
            store(&mut d, &[Brush { name: "Art".into(), kind: BrushKind::Scatter(Scatter { art: own.clone(), ..Default::default() }) }]);
            let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            let stroke = look.stroke_mut().unwrap();
            (stroke.brush, stroke.blend) = (Some("Art".into()), mode);
            add(&mut d, Node::path(NodeId(0), shapes::line(Point::new(20.0, 50.0), Point::new(80.0, 50.0)), look));
        } else {
            let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
            d.patterns.push(PatternDef { tile, ..PatternDef::new("Tile", vec![Arc::new(own.clone())]) });
            let mut n = square(20.0, 60.0, Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::translate((2e9, 0.0)) });
            n.appearance.fill_mut().unwrap().blend = mode;
            add(&mut d, n);
        }
        let r = export_with_report(&d, &options()).unwrap();
        let pdf = text(&r);
        assert!(pdf.contains("/ShadingType 2"), "brushed: {brushed}, {mode:?}: {pdf}");
        assert_eq!(device_n_inks(&pdf), BTreeSet::from(["/Cyan"]), "brushed: {brushed}, {mode:?}: {pdf}");
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "brushed: {brushed}, {mode:?}: {:?}", r.warnings);
    }
}

/// The Screen mode of an object that isolates blending applies to its finished group: a gradient in it
/// overprints the fill below it.
#[test]
fn a_gradient_overprints_inside_an_isolated_screen_object() {
    let mut d = magenta(ColorMode::Cmyk);
    let mut n = square(20.0, 60.0, Paint::solid(MAGENTA));
    (n.isolate, n.blend) = (true, BlendMode::Screen);
    let mut over = FillLayer::new(paint(ramp(CYAN, TINT)));
    over.overprint = true;
    n.appearance.items.push(AppearanceItem::Fill(over));
    add(&mut d, n);
    let r = export_with_report(&d, &options()).unwrap();
    assert!(text(&r).contains(CYAN_ALONE), "{}", text(&r));
    assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{:?}", r.warnings);
}

/// The object's Screen mode applies to the pattern fill, while the cell's paints overprint each other.
#[test]
fn a_gradient_overprints_inside_a_screen_objects_pattern_cell() {
    let mut d = magenta(ColorMode::Cmyk);
    let mut over = square(0.0, 5.0, paint(ramp(CYAN, TINT)));
    over.appearance.fill_mut().unwrap().overprint = true;
    let art = vec![Arc::new(square(0.0, 5.0, Paint::solid(MAGENTA))), Arc::new(over)];
    d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 5.0, 5.0), ..PatternDef::new("Tile", art) });
    let mut n = square(20.0, 60.0, pattern_paint("Tile"));
    n.blend = BlendMode::Screen;
    add(&mut d, n);
    let r = export_with_report(&d, &options()).unwrap();
    let pdf = text(&r);
    assert!(pdf.contains("/PatternType 1"), "{pdf}");
    assert!(pdf.contains(CYAN_ALONE), "{pdf}");
    assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{:?}", r.warnings);
}

/// An enabled opacity mask groups the object's paints before Screen blends the result.
#[test]
fn a_gradient_overprints_inside_a_screen_object_with_an_opacity_mask() {
    let mut d = magenta(ColorMode::Cmyk);
    let mut n = square(20.0, 60.0, Paint::solid(MAGENTA));
    n.blend = BlendMode::Screen;
    let mut over = FillLayer::new(paint(ramp(CYAN, TINT)));
    over.overprint = true;
    n.appearance.items.push(AppearanceItem::Fill(over));
    let mask = vectorcraft_doc::OpacityMask::new(square(20.0, 60.0, Paint::solid(Color::gray(0.5))), true);
    add(&mut d, n.with_mask(Some(Box::new(mask))));
    let r = export_with_report(&d, &options()).unwrap();
    let pdf = text(&r);
    assert!(pdf.contains("/SMask"), "{pdf}");
    assert!(pdf.contains(CYAN_ALONE), "{pdf}");
    assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{:?}", r.warnings);
}

#[test]
fn gray_stroke_ramps_keep_only_black_when_converted_to_another_cmyk_profile() {
    let mut o = options();
    o.settings = serde_json::from_value(serde_json::json!({
        "output": {"conversion": "destination", "destination": vectorcraft_color::cms::FOGRA51_CMYK}
    }))
    .unwrap();
    o.settings.compression.compress_text = false;
    for mode in [StrokeGradientMode::Across, StrokeGradientMode::Along] {
        let mut d = magenta(ColorMode::Cmyk);
        d.color_profiles.cmyk = Some(vectorcraft_color::cms::FOGRA52_CMYK.into());
        let mut n = square(20.0, 60.0, Paint::None);
        n.appearance = Appearance::basic(Paint::None, paint(ramp(Color::gray(0.9), Color::gray(0.25))), 8.0).into();
        let stroke = n.appearance.stroke_mut().unwrap();
        (stroke.gradient_mode, stroke.overprint) = (mode, true);
        add(&mut d, n);
        let pdf = text(&export_with_report(&d, &o).unwrap());
        assert!(pdf.contains("[/DeviceN[/Black]/DeviceCMYK"), "{mode:?}: {pdf}");
        assert!(!pdf.contains("/DeviceN[/Cyan") && !pdf.contains("/DeviceN[/Magenta") && !pdf.contains("/DeviceN[/Yellow"), "{pdf}");
    }
}

/// The image of a gradient of Gray colors keeps black ink alone in another CMYK profile, as a gray fill
/// does. Black in the CMYK model is converted.
#[test]
fn gradient_images_of_grays_keep_only_black_when_converted_to_another_cmyk_profile() {
    let mut o = options();
    o.settings = serde_json::from_value(serde_json::json!({
        "output": {"conversion": "destination", "destination": vectorcraft_color::cms::FOGRA51_CMYK}
    }))
    .unwrap();
    o.settings.compression.compress_text = false;
    let freeform = |from: Color, to: Color| {
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..ramp(from, to) });
        let points = vec![FreeformPoint::new(Point::new(30.0, 30.0), from), FreeformPoint::new(Point::new(70.0, 70.0), to)];
        g.freeform = Some(Freeform { points, ..Default::default() });
        Paint::Gradient(Box::new(g))
    };
    let (dark, light) = (Color::gray(0.9), Color::gray(0.25));
    let black = |k| Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k };
    let mut dithered_black = GradientPaint::new(Gradient { dither: true, ..ramp(black(0.9), black(0.25)) });
    let points = vec![FreeformPoint::new(Point::new(30.0, 30.0), dark), FreeformPoint::new(Point::new(70.0, 70.0), light)];
    dithered_black.freeform = Some(Freeform { points, ..Default::default() });
    let cases = [
        ("points", freeform(dark, light), true),
        ("seeded points", paint(Gradient { kind: GradientKind::Freeform, ..ramp(dark, light) }), true),
        ("dithered", paint(Gradient { dither: true, ..ramp(dark, light) }), true),
        ("dithered CMYK black with leftover Gray points", Paint::Gradient(Box::new(dithered_black)), false),
        ("black in CMYK", freeform(black(0.9), black(0.25)), false),
        ("a gray and black in CMYK", freeform(dark, black(0.25)), false),
    ];
    for (case, fill, alone) in cases {
        let mut d = magenta(ColorMode::Cmyk);
        d.color_profiles.cmyk = Some(vectorcraft_color::cms::FOGRA52_CMYK.into());
        add_overprinting(&mut d, fill);
        let pdf = text(&export_with_report(&d, &o).unwrap());
        assert!(pdf.contains("/Subtype/Image"), "{case}: {pdf}");
        assert_eq!(pdf.contains("[/DeviceN[/Black]/DeviceCMYK"), alone, "{case}: {pdf}");
    }
}

/// In an RGB document, overprinting gradients of grays keep the inks below them where a solid gray does:
/// with a CMYK destination, not where the file keeps RGB colors.
#[test]
fn gradients_of_grays_in_an_rgb_document_overprint_with_a_cmyk_destination() {
    let (dark, light) = (Color::gray(0.9), Color::gray(0.25));
    let mut points = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..ramp(dark, light) });
    let placed = vec![FreeformPoint::new(Point::new(30.0, 30.0), dark), FreeformPoint::new(Point::new(70.0, 70.0), light)];
    points.freeform = Some(Freeform { points: placed, ..Default::default() });
    let pink = Color::rgb(1.0, 0.2, 0.6);
    let mut to_spot = Gradient { dither: true, ..ramp(dark, pink) };
    (to_spot.stops[1].swatch, to_spot.stops[1].tint) = (Some("Spot".into()), 0.0);
    let cases = [
        ("shading", paint(ramp(dark, light)), None),
        ("dithered", paint(Gradient { dither: true, ..ramp(dark, light) }), None),
        ("dithered to a spot without tint", paint(to_spot), None),
        ("dithered to an RGB white", paint(Gradient { dither: true, ..ramp(dark, Color::WHITE) }), None),
        ("points", Paint::Gradient(Box::new(points)), None),
        ("seeded points", paint(Gradient { kind: GradientKind::Freeform, ..ramp(dark, light) }), None),
        ("along a stroke", paint(ramp(dark, light)), Some(StrokeGradientMode::Along)),
        ("along a stroke to an RGB white", paint(ramp(dark, Color::WHITE)), Some(StrokeGradientMode::Along)),
    ];
    for (case, gradient, along) in cases {
        for to_cmyk in [true, false] {
            let mut d = magenta(ColorMode::Rgb);
            d.color_profiles.cmyk = Some(vectorcraft_color::cms::FOGRA52_CMYK.into());
            d.swatches.push(Swatch { name: "Spot".into(), paint: Paint::solid(pink), global: true, spot: true });
            if let Some(mode) = along {
                let mut n = square(20.0, 60.0, Paint::None);
                n.appearance = Appearance::basic(Paint::None, gradient.clone(), 8.0).into();
                let stroke = n.appearance.stroke_mut().unwrap();
                (stroke.gradient_mode, stroke.overprint) = (mode, true);
                add(&mut d, n);
            } else {
                add_overprinting(&mut d, gradient.clone());
            }
            let mut o = options();
            if to_cmyk {
                o.settings = serde_json::from_value(serde_json::json!({
                    "output": {"conversion": "destination", "destination": vectorcraft_color::cms::FOGRA51_CMYK}
                }))
                .unwrap();
                o.settings.compression.compress_text = false;
            }
            let r = export_with_report(&d, &o).unwrap();
            let pdf = text(&r);
            assert_eq!(pdf.contains("[/DeviceN[/Black]/DeviceCMYK"), to_cmyk, "{case}, to CMYK {to_cmyk}: {pdf}");
            assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), usize::from(!to_cmyk), "{case}, to CMYK {to_cmyk}: {:?}", r.warnings);
        }
    }
}

/// A stop at no tint of a spot swatch adds no black to a gray stroke ramp, whatever color it stores.
#[test]
fn a_gray_stroke_ramp_takes_no_black_from_a_spot_stop_without_tint() {
    for (mode, slate) in [(StrokeGradientMode::Across, Color::gray(0.8)), (StrokeGradientMode::Along, Color::cmyk(0.6, 0.2, 0.0, 0.8))] {
        let mut d = magenta(ColorMode::Cmyk);
        d.swatches.push(Swatch { name: "Slate".into(), paint: Paint::solid(slate), global: true, spot: true });
        let mut g = ramp(slate, Color::gray(0.0));
        g.stops[0].swatch = Some("Slate".into());
        g.stops[0].tint = 0.0;
        let mut n = square(20.0, 60.0, Paint::None);
        n.appearance = Appearance::basic(Paint::None, paint(g), 8.0).into();
        let stroke = n.appearance.stroke_mut().unwrap();
        (stroke.gradient_mode, stroke.overprint) = (mode, true);
        add(&mut d, n);
        let pdf = text(&export_with_report(&d, &options()).unwrap());
        assert!(!pdf.contains("[/DeviceN[/Black]"), "{mode:?}: {pdf}");
    }
}

#[test]
fn an_image_of_every_process_ink_warns_when_converted_to_rgb() {
    let dark = Color::cmyk(0.5, 0.5, 0.5, 0.5);
    let d = over_magenta(paint(Gradient { dither: true, ..ramp(dark, dark) }));
    let mut o = options();
    o.settings = serde_json::from_value(serde_json::json!({"output": {"conversion": "destination", "destination": SRGB}})).unwrap();
    o.settings.compression.compress_text = false;
    let r = export_with_report(&d, &o).unwrap();
    assert!(text(&r).contains("/Subtype/Image"));
    assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 1, "{:?}", r.warnings);
    assert_eq!(count(&export_with_report(&d, &options()).unwrap(), GRADIENTS_KNOCK_OUT), 0);
}

#[test]
fn flat_colors_and_stroke_slices_of_every_ink_warn_in_pdf_a_when_converted_to_rgb() {
    let dark = Color::cmyk(0.5, 0.5, 0.5, 0.5);
    let mut o = pdf_a();
    o.settings.output = serde_json::from_value(serde_json::json!({"conversion": "destination", "destination": SRGB})).unwrap();
    for slices in [false, true] {
        let mut d = magenta(ColorMode::Cmyk);
        if slices {
            let mut n = square(20.0, 60.0, Paint::None);
            n.appearance = Appearance::basic(Paint::None, paint(ramp(dark, dark)), 8.0).into();
            let stroke = n.appearance.stroke_mut().unwrap();
            (stroke.gradient_mode, stroke.overprint) = (StrokeGradientMode::Along, true);
            add(&mut d, n);
        } else {
            add_overprinting(&mut d, Paint::solid(dark));
        }
        let r = export_with_report(&d, &o).unwrap();
        assert_eq!(count(&r, PDFA_KNOCKS_OUT), 1, "slices: {slices}: {:?}", r.warnings);
    }
}

/// In a PDF/X-4 file, where grays are black ink, a gray piece of a mesh in all four process inks sets their
/// plates too: as black ink alone it would keep the inks below it, which the mesh knocks out.
#[test]
fn the_gray_pieces_of_a_see_through_mesh_set_every_plate_in_pdf_x_4() {
    let rich = Paint::solid(Color::Cmyk { c: 0.4, m: 0.3, y: 0.2, k: 0.9 });
    let d = brushed(two_patches(&Paint::solid(Color::gray(0.6)), &rich, 0.5), |st| st.overprint = true);
    let mut opts = PdfOptions { created: Some(0), ..options() };
    opts.settings.standard = Standard::PdfX4;
    opts.settings.compatibility = Standard::PdfX4.version();
    let pdf = text(&export_with_report(&d, &opts).unwrap());
    assert_eq!(device_n_inks(&pdf), BTreeSet::from(["/Cyan/Magenta/Yellow/Black"]), "{pdf}");
    assert!(pdf.contains("0 0 0 0.6 scn") && !pdf.contains("0 0 0 0.6 k"), "{pdf}");
    // So do grays alone in an RGB document, where they are black ink too. In its default PDF they stay gray, which
    // sets every plate: black ink would show lighter there.
    let mut d = brushed(two_patches(&Paint::solid(Color::gray(0.6)), &Paint::solid(Color::gray(0.3)), 0.5), |st| st.overprint = true);
    d.color_mode = ColorMode::Rgb;
    let pdf = text(&export_with_report(&d, &opts).unwrap());
    assert_eq!(device_n_inks(&pdf), BTreeSet::from(["/Cyan/Magenta/Yellow/Black"]), "{pdf}");
    assert!(pdf.contains("0 0 0 0.6 scn") && !pdf.contains("0 0 0 0.6 k"), "{pdf}");
    let pdf = text(&export_with_report(&d, &options()).unwrap());
    assert!(device_n_inks(&pdf).is_empty(), "{pdf}");
    let gray = |v: &str| v.parse().is_ok_and(|v: f32| (v - 0.4).abs() < 1e-5);
    let words: Vec<&str> = pdf.split_whitespace().collect();
    assert!(words.windows(2).any(|w| w[1] == "g" && gray(w[0])) && !pdf.contains("0 0 0 0.6 k"), "{pdf}");
}

/// A 0% gray shape in the brush art of an overprinting stroke knocks out in PDF/X-4 too with Discard White
/// Overprint on: it is not written as black ink, which would keep the inks below it.
#[test]
fn a_white_gray_in_overprinting_brush_art_knocks_out_in_pdf_x_4() {
    for discard in [true, false] {
        let mut d = brushed(square(0.0, 10.0, Paint::solid(Color::gray(0.0))), |st| st.overprint = true);
        d.setup.discard_white_overprint = discard;
        let mut opts = PdfOptions { created: Some(0), ..options() };
        opts.settings.standard = Standard::PdfX4;
        opts.settings.compatibility = Standard::PdfX4.version();
        let pdf = text(&export_with_report(&d, &opts).unwrap());
        assert!(pdf.contains("/OP true"), "{pdf}");
        let written = |op: &str| pdf.contains(&format!(" {op} "));
        assert_eq!((pdf.contains("/Separation/All"), written("0 0 0 0 k")), (discard, !discard), "discard: {discard}: {pdf}");
    }
}

/// A white fill, stroke or character in the brush art of an overprinting stroke knocks out with Discard White
/// Overprint on, in CMYK, in RGB, in gray and as 0% of a spot ink, as in printed separations: it is written as 0% of
/// every plate, as its own color would keep inks below it. With the setting off it keeps them, and a white spot ink
/// overprints either way.
#[test]
fn a_white_in_overprinting_brush_art_knocks_out_with_discard_white_overprint() {
    let spot = |tint| Paint::Solid { color: NONE, swatch: Some("Opaque White".into()), tint };
    let fill = |p: Paint| square(2.0, 6.0, p);
    let stroke = |p: Paint| {
        let mut n = square(2.0, 6.0, Paint::None);
        n.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(p, 1.0)));
        n
    };
    let letter = |p: Paint| {
        let style = CharStyle { size: 8.0, fill: p, ..Default::default() };
        Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(2.0, 8.0), "A", style))))
    };
    type Art<'a> = &'a dyn Fn(Paint) -> Node;
    let kinds: [(&str, Art, &str); _] = [("fill", &fill, "k"), ("stroke", &stroke, "K"), ("type", &letter, "k")];
    // Each white with whether it is written in a spot ink where it does not knock out, and whether it can.
    let whites = [
        (Paint::solid(NONE), false, true),
        (Paint::solid(Color::WHITE), false, true),
        (Paint::solid(Color::gray(0.0)), false, true),
        (spot(0.0), true, true),
        (spot(1.0), true, false),
    ];
    // In PDF/A, process colors set every process plate, and a spot ink sets its own alone.
    let files = [(None, true), (None, false), (Some(Standard::PdfX1a), true), (Some(Standard::PdfX4), true), (Some(Standard::PdfA2b), true)];
    for (what, art, op) in kinds {
        for (white, in_spot, can) in &whites {
            for (standard, discard) in files {
                let below = square(0.0, 10.0, Paint::solid(CYAN));
                let parts = vec![Arc::new(below), Arc::new(art(white.clone()))];
                let mut d = brushed(Node::group(NodeId(0), parts), |st| st.overprint = true);
                d.swatches.push(Swatch { name: "Opaque White".into(), paint: Paint::solid(NONE), global: true, spot: true });
                d.setup.discard_white_overprint = discard;
                let mut opts = options();
                if let Some(standard) = standard {
                    (opts.settings.standard, opts.settings.compatibility) = (standard, standard.version());
                }
                let pdf = text(&export_with_report(&d, &opts).unwrap()).split_whitespace().collect::<Vec<_>>().join(" ");
                let knocks_out = *can && discard;
                let case = format!("{what}, {white:?}, {standard:?}, discard: {discard}: {pdf}");
                assert_eq!(pdf.contains("/Separation/All") && pdf.contains(if op == "K" { " 0 SCN" } else { " 0 scn" }), knocks_out, "{case}");
                assert_eq!(pdf.contains(&format!(" 0 0 0 0 {op} ")), !in_spot && !knocks_out, "{case}");
                assert_eq!(pdf.contains("/Separation/Opaque#20White"), *in_spot && !knocks_out, "{case}");
            }
        }
    }
}

/// In an RGB document exported without a destination, also as PDF/A, a white in overprinting brush art knocks out with
/// Discard White Overprint on where its own color would keep inks below it: a CMYK white keeps all of them, and one in
/// RGB or gray the spot inks.
#[test]
fn a_white_in_overprinting_brush_art_knocks_out_in_an_rgb_document() {
    let ink = Swatch { name: "Red Ink".into(), paint: Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)), global: true, spot: true };
    for (white, has_spot, keeps_inks) in [
        (NONE, false, true),
        (Color::WHITE, false, false),
        (Color::gray(0.0), false, false),
        (NONE, true, true),
        (Color::WHITE, true, true),
        (Color::gray(0.0), true, true),
    ] {
        for (archival, discard) in [(false, true), (false, false), (true, true), (true, false)] {
            let parts = vec![Arc::new(square(0.0, 10.0, Paint::solid(CYAN))), Arc::new(square(2.0, 6.0, Paint::solid(white)))];
            let mut d = brushed(Node::group(NodeId(0), parts), |st| st.overprint = true);
            d.color_mode = ColorMode::Rgb;
            if has_spot {
                d.swatches.push(ink.clone());
            }
            d.setup.discard_white_overprint = discard;
            // PDF/A tags CMYK colors with their profile.
            let (opts, own) = if archival { (pdf_a(), " 0 0 0 0 scn ") } else { (options(), " 0 0 0 0 k ") };
            let pdf = text(&export_with_report(&d, &opts).unwrap()).split_whitespace().collect::<Vec<_>>().join(" ");
            let case = format!("{white:?}, spot ink: {has_spot}, PDF/A: {archival}, discard: {discard}: {pdf}");
            assert!(pdf.contains("/OP true"), "{case}");
            assert_eq!(pdf.contains("/Separation/All") && pdf.contains(" 0 scn"), keeps_inks && discard, "{case}");
            assert_eq!(pdf.contains(own), white == NONE && !discard, "{case}");
        }
    }
}

/// A contour gradient of overprinting brush art that can't be drawn as an image takes the color of its first stop, and
/// a white one knocks out with Discard White Overprint on, as a white fill of the art does.
#[test]
fn a_white_first_stop_in_place_of_a_contour_gradient_in_brush_art_knocks_out() {
    for (first, discard) in [(NONE, true), (NONE, false), (MAGENTA, true)] {
        let stops = vec![GradientStop::new(0.0, first), GradientStop::new(1.0, CYAN)];
        let mut contour = GradientPaint::new(Gradient::new(GradientKind::Contour, stops));
        // No image can be made with this distance.
        contour.contour = Some(ContourGradient { distance: 0.0, ..ContourGradient::default() });
        let mut d = brushed(square(0.0, 10.0, Paint::Gradient(Box::new(contour))), |st| st.overprint = true);
        d.setup.discard_white_overprint = discard;
        let r = export_with_report(&d, &options()).unwrap();
        assert!(r.warnings.iter().any(|w| w.contains("uses its first color stop")), "{:?}", r.warnings);
        let pdf = text(&r).split_whitespace().collect::<Vec<_>>().join(" ");
        let case = format!("{first:?}, discard: {discard}: {pdf}");
        assert!(pdf.contains("/OP true"), "{case}");
        assert_eq!(pdf.contains("/Separation/All") && pdf.contains(" 0 scn"), first == NONE && discard, "{case}");
        assert_eq!(pdf.contains(" 0 0 0 0 k "), first == NONE && !discard, "{case}");
    }
}

/// Under an overprinting stroke in a white that Discard White Overprint knocks out, the marks that a brush has in colors
/// of its own still overprint, and a white of them knocks out. A brush that draws in the paint of the stroke, or in tints
/// of it, knocks out with the stroke. With the setting off, each overprints whole.
#[test]
fn brush_art_on_a_white_stroke_overprints_by_its_own_paints() {
    use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter, store};
    let parts = vec![Arc::new(square(0.0, 10.0, Paint::solid(CYAN))), Arc::new(square(2.0, 6.0, Paint::solid(NONE)))];
    let marks = |colorization| BrushKind::Scatter(Scatter { art: Node::group(NodeId(0), parts.clone()), colorization, ..Default::default() });
    for (name, kind, own) in [
        ("marks in their own colors", marks(Colorization::None), true),
        ("marks in tints of the stroke", marks(Colorization::Tints), false),
        ("a pen", BrushKind::Calligraphic(Default::default()), false),
    ] {
        for discard in [true, false] {
            let mut d = brushed(square(0.0, 10.0, Paint::None), |st| (st.overprint, st.paint) = (true, Paint::solid(NONE)));
            store(&mut d, &[Brush { name: "Art".into(), kind: kind.clone() }]);
            d.setup.discard_white_overprint = discard;
            let pdf = text(&export_with_report(&d, &options()).unwrap()).split_whitespace().collect::<Vec<_>>().join(" ");
            let case = format!("{name}, discard: {discard}: {pdf}");
            assert_eq!(pdf.contains("/OP true"), own || !discard, "{case}");
            assert_eq!(pdf.contains("/Separation/All") && pdf.contains(" 0 scn"), own && discard, "{case}");
        }
    }
}

/// The white in a tile of an overprinting pattern is no white of a brush: it covers the art of its tile and is
/// written as before.
#[test]
fn a_white_in_the_tile_of_an_overprinting_pattern_is_written_in_cmyk() {
    let tiled = |d: &mut Document| {
        let art = vec![Arc::new(square(0.0, 10.0, Paint::solid(CYAN))), Arc::new(square(2.0, 6.0, Paint::solid(NONE)))];
        d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 10.0), ..PatternDef::new("Tile", art) });
        assert!(d.setup.discard_white_overprint);
    };
    let mut filled = magenta(ColorMode::Cmyk);
    tiled(&mut filled);
    add_overprinting(&mut filled, pattern_paint("Tile"));
    let mut in_brush = brushed(square(0.0, 10.0, pattern_paint("Tile")), |st| st.overprint = true);
    tiled(&mut in_brush);
    for (what, d) in [("a fill", filled), ("a fill in brush art", in_brush)] {
        let pdf = text(&export_with_report(&d, &options()).unwrap());
        assert!(pdf.contains("0 0 0 0 k") && !pdf.contains("/Separation/All"), "{what}: {pdf}");
    }
}
