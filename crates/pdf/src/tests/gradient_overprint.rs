//! Overprinting gradients of process colors. A shading or image in a process color space sets every
//! process plate, zeros included, whatever the overprint mode (ISO 32000-1, 8.6.7), so one is written
//! in a DeviceN space (8.6.6.5) of only the inks it puts down.

use std::collections::BTreeSet;
use std::sync::Arc;

use craft_geom::{Point, Rect, shapes};
use vectorcraft_color::cms::SRGB;
use vectorcraft_color::freeform::{Freeform, FreeformPoint};
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientMethod, GradientPaint, GradientSpread, GradientStop, Paint, Swatch};
use vectorcraft_doc::live::{GradientMesh, MeshAppearance};
use vectorcraft_doc::pattern::pattern_paint;
use vectorcraft_doc::{
    Appearance, AppearanceItem, Arrowhead, CharStyle, ColorMode, Document, FillLayer, LineCap, Node, NodeId, NodeKind, PatternDef,
    StrokeGradientMode, StrokeLayer, TextObject,
};

use super::add;
use crate::export::{GRADIENTS_KNOCK_OUT, PDFA_KNOCKS_OUT, TILES_KNOCK_OUT};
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
fn flat_cyan_stroke_slices_use_cmyk_when_the_ramp_mixes_cyan_with_rgb_or_spot_ink() {
    for (mode, end, spot) in [(ColorMode::Rgb, Color::rgb(1.0, 0.0, 0.0), false), (ColorMode::Cmyk, YELLOW, true)] {
        let mut d = magenta(mode);
        let mut gradient = ramp(CYAN, end);
        gradient.stops[0].offset = 0.6;
        if spot {
            d.swatches.push(Swatch { name: "Stroke Ink".into(), paint: Paint::solid(end), global: true, spot: true });
            // The last side of the square is entirely in the spot ink.
            gradient.stops[1].offset = 0.7;
            gradient.stops[1].swatch = Some("Stroke Ink".into());
        }
        let mut n = square(20.0, 60.0, Paint::None);
        n.appearance = Appearance::basic(Paint::None, paint(gradient), 8.0).into();
        let stroke = n.appearance.stroke_mut().unwrap();
        (stroke.gradient_mode, stroke.overprint) = (StrokeGradientMode::Along, true);
        add(&mut d, n);
        let r = export_with_report(&d, &options()).unwrap();
        let pdf = text(&r);
        assert!(pdf.contains("/ColorSpace/DeviceCMYK") && pdf.contains("/C0[1 0 0 0]/C1[1 0 0 0]"), "{pdf}");
        assert!(!pdf.contains(CYAN_ALONE), "{pdf}");
        if spot {
            assert!(pdf.contains("/Separation/Stroke#20Ink"), "{pdf}");
        } else {
            assert!(!pdf.contains("/DeviceN"), "{pdf}");
        }
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 1, "spot ink: {spot}: {:?}", r.warnings);
    }
}

/// Every slice across a stroke has all the stops, so it is written in the spot ink. Along a stroke, the
/// sides of a square between two stops are in process colors.
#[test]
fn a_spot_gradient_overprints_across_a_stroke_and_warns_along_one_or_in_a_translucent_one() {
    for (case, mode, opacity, start, warnings) in [
        ("across", StrokeGradientMode::Across, 1.0, CYAN, 0),
        ("translucent across", StrokeGradientMode::Across, 0.5, CYAN, 1),
        ("along, tints of the spot ink alone", StrokeGradientMode::Along, 1.0, YELLOW, 1),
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
        assert_eq!(shadings.contains("/ColorSpace/DeviceCMYK"), mode == StrokeGradientMode::Along, "{case}: {pdf}");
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
}

/// A 0% gray shape in the brush art of an overprinting stroke knocks out with Discard White Overprint on, as in
/// printed separations: it stays DeviceGray, which sets every process plate. With the setting off it leaves the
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
        assert_eq!((written("1 g"), written("0 0 0 0 k")), (discard, !discard), "discard: {discard}: {pdf}");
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

/// The blend mode of a brush stroke, or of a fill whose tiles are written one by one, applies to each paint
/// in it: a gradient there that overprints on its own blends in all its inks.
#[test]
fn a_gradient_in_the_art_of_a_screen_stroke_or_fill_draws_in_cmyk() {
    let art = || {
        let mut n = square(0.0, 5.0, paint(ramp(CYAN, TINT)));
        n.appearance.fill_mut().unwrap().overprint = true;
        n
    };
    let stroked = brushed(art(), |st| st.blend = BlendMode::Screen);
    let mut filled = magenta(ColorMode::Cmyk);
    let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
    filled.patterns.push(PatternDef { tile, ..PatternDef::new("Tile", vec![Arc::new(art())]) });
    let mut n = square(20.0, 60.0, Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::translate((2e9, 0.0)) });
    n.appearance.fill_mut().unwrap().blend = BlendMode::Screen;
    add(&mut filled, n);
    for (case, d) in [("stroke", stroked), ("fill", filled)] {
        let r = export_with_report(&d, &options()).unwrap();
        let pdf = text(&r);
        assert!(pdf.contains("/ShadingType 2") && pdf.contains("/ColorSpace/DeviceCMYK"), "{case}: {pdf}");
        assert_eq!(device_n_inks(&pdf), BTreeSet::new(), "{case}: {pdf}");
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{case}: {:?}", r.warnings);
    }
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
/// below. One that fades knocks them out, with a warning.
#[test]
fn an_inkless_gradient_drawn_as_an_image_keeps_the_inks_below_in_a_blending_object() {
    let kind = |kind| paint(Gradient { kind, dither: true, ..ramp(NONE, NONE) });
    let points = [30.0, 70.0].map(|at| FreeformPoint::new(Point::new(at, at), NONE));
    let mut freeform = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..ramp(NONE, NONE) });
    freeform.freeform = Some(Freeform { points: points.to_vec(), ..Default::default() });
    let written = |own: &Paint, overprint: bool| {
        let mut n = square(20.0, 60.0, own.clone());
        n.appearance.fill_mut().unwrap().overprint = overprint;
        n.blend = BlendMode::Screen;
        let mut d = magenta(ColorMode::Cmyk);
        add(&mut d, n);
        export_with_report(&d, &options()).unwrap()
    };
    for (case, own) in [
        ("linear", kind(GradientKind::Linear)),
        ("radial", kind(GradientKind::Radial)),
        ("conic", kind(GradientKind::Conic)),
        ("diamond", kind(GradientKind::Diamond)),
        ("freeform", Paint::Gradient(Box::new(freeform))),
    ] {
        let r = written(&own, true);
        let pdf = text(&r);
        assert!(pdf.contains("0 0 0 0 k") && !pdf.contains("/Subtype/Image"), "{case}: {pdf}");
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 0, "{case}: {:?}", r.warnings);
        let pdf = text(&written(&own, false));
        assert!(!pdf.contains("0 0 0 0 k") && pdf.contains("/Subtype/Image"), "{case}, knocks out: {pdf}");
    }
    for dither in [false, true] {
        let mut fading = Gradient { dither, ..ramp(NONE, NONE) };
        fading.stops[1].opacity = 0.0;
        let r = written(&paint(fading), true);
        assert_eq!(count(&r, GRADIENTS_KNOCK_OUT), 1, "dither: {dither}: {:?}", r.warnings);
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

/// A gradient that overprints on its own in brush art, or in tiles written one by one, blends in all its
/// inks where the stroke or fill around it has a blend mode.
#[test]
fn a_gradient_in_a_screen_brush_stroke_or_inline_tiles_draws_in_cmyk() {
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
        let pdf = text(&export_with_report(&d, &options()).unwrap());
        let overprints = mode == BlendMode::Normal;
        assert!(pdf.contains("/ShadingType 2"), "brushed: {brushed}, {mode:?}: {pdf}");
        assert_eq!(pdf.contains(CYAN_ALONE), overprints, "brushed: {brushed}, {mode:?}: {pdf}");
        assert_eq!(pdf.contains("/ColorSpace/DeviceCMYK"), !overprints, "brushed: {brushed}, {mode:?}: {pdf}");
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
    // Grays alone in an RGB document stay gray, which sets every plate: black ink would show lighter.
    let mut d = brushed(two_patches(&Paint::solid(Color::gray(0.6)), &Paint::solid(Color::gray(0.3)), 0.5), |st| st.overprint = true);
    d.color_mode = ColorMode::Rgb;
    let pdf = text(&export_with_report(&d, &options()).unwrap());
    assert!(device_n_inks(&pdf).is_empty(), "{pdf}");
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
        assert_eq!((written("1 scn"), written("0 0 0 0 k")), (discard, !discard), "discard: {discard}: {pdf}");
    }
}
