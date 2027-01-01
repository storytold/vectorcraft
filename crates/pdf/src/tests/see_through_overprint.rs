//! See-through overprinting fills and strokes that are written as several objects or through a clip. An
//! isolated group at their opacity has no inks to leave (ISO 32000-1, 11.4.5), so the opacity is a mask.

use craft_geom::{Point, Rect, shapes};
use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter, store};
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint, Swatch};
use vectorcraft_doc::{Appearance, Arrowhead, ColorMode, Document, Node, NodeId, StrokeGradientMode, StrokeLayer};

use super::add;
use super::pattern_overprint::{CYAN, MAGENTA, isolated_groups, options, square, text};
use crate::export::OPACITY_KNOCKS_OUT;
use crate::{Compatibility, ExportReport, export_with_report};

/// `n` over a yellow page of a CMYK document with spot color "Gold" and scatter brush "Dots" of `dot`.
/// The page is an isolated group.
fn over_yellow(n: Node, dot: Node) -> Document {
    let mut d = Document::new(300.0, 100.0);
    (d.color_mode, d.page_isolate) = (ColorMode::Cmyk, true);
    d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(gold()), global: true, spot: true });
    let kind = BrushKind::Scatter(Scatter { art: dot, colorization: Colorization::None, ..Default::default() });
    store(&mut d, &[Brush { name: "Dots".into(), kind }]);
    let page = Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)), Paint::None, 0.0);
    add(&mut d, Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 100.0)), page));
    add(&mut d, n);
    d
}

fn gold() -> Color {
    Color::cmyk(0.0, 0.2, 0.8, 0.1)
}

/// A gradient of `kind` from full "Gold" to a tint of it.
fn gold_gradient(kind: GradientKind) -> Paint {
    let stops = [(0.0, 1.0), (1.0, 0.4)].map(|(offset, tint)| {
        let mut s = GradientStop::new(offset, gold().tinted(tint));
        (s.swatch, s.tint) = (Some("Gold".into()), tint);
        s
    });
    Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(kind, stops.to_vec()))))
}

/// A square with a fill of `paint` at 50%.
fn filled(paint: Paint, overprint: bool) -> Node {
    let mut n = Node::path(NodeId(0), shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), Appearance::basic(paint, Paint::None, 0.0));
    let fill = n.appearance.fill_mut().unwrap();
    (fill.opacity, fill.overprint) = (0.5, overprint);
    n
}

/// A line 200 long at `y` with a cyan stroke at 50%, changed by `edit`.
fn stroked(y: f64, overprint: bool, edit: impl FnOnce(&mut StrokeLayer)) -> Node {
    let look = Appearance::basic(Paint::None, Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), 4.0);
    let mut n = Node::path(NodeId(0), shapes::line(Point::new(0.0, y), Point::new(200.0, y)), look);
    let stroke = n.appearance.stroke_mut().unwrap();
    (stroke.opacity, stroke.overprint) = (0.5, overprint);
    edit(stroke);
    n
}

fn along(st: &mut StrokeLayer) {
    (st.paint, st.gradient_mode) = (gold_gradient(GradientKind::Linear), StrokeGradientMode::Along);
}

fn brushed(st: &mut StrokeLayer) {
    (st.brush, st.width) = (Some("Dots".into()), 1.0);
}

fn written(d: &Document) -> (ExportReport, String) {
    let r = export_with_report(d, &options()).unwrap();
    let pdf = text(&r);
    (r, pdf)
}

/// How many times the export warned that a see-through paint knocks out.
fn knock_outs(r: &ExportReport) -> usize {
    r.warnings.iter().filter(|w| *w == OPACITY_KNOCKS_OUT).count()
}

/// Without overprint the opacity stays an isolated group, next to the page's own.
#[test]
fn see_through_paints_of_several_objects_overprint_without_an_isolated_group() {
    for (overprint, groups) in [(true, 1), (false, 2)] {
        // The line is too thin to be united with its arrowhead, so they are two fills.
        let arrow = stroked(0.0, overprint, |st| (st.width, st.end_arrow) = (0.005, Some(Arrowhead::Triangle)));
        let cases = [
            ("a gradient through a clip", filled(gold_gradient(GradientKind::Diamond), overprint)),
            ("a contour gradient", filled(gold_gradient(GradientKind::Contour), overprint)),
            ("a line and its arrowhead", arrow),
            ("a gradient along a stroke", stroked(50.0, overprint, along)),
            ("a brushed stroke", stroked(50.0, overprint, brushed)),
        ];
        for (case, n) in cases {
            let (r, pdf) = written(&over_yellow(n, square(0.0, 5.0, CYAN)));
            assert_eq!((pdf.contains("/VCopgs"), pdf.contains("/S/Alpha")), (overprint, overprint), "{case}, overprint {overprint}");
            assert_eq!(isolated_groups(&r), groups, "{case}, overprint {overprint}");
            // The slices of a gradient along a stroke overlap: each covers the one before it.
            assert_eq!(pdf.contains("/Ktrue"), overprint && case == "a gradient along a stroke", "{case}, overprint {overprint}");
            assert_eq!(knock_outs(&r), 0, "{case}, overprint {overprint}: {:?}", r.warnings);
        }
    }
}

#[test]
fn a_see_through_stroke_with_a_translucent_gradient_stop_stays_in_an_isolated_group() {
    for (overprint, warnings) in [(true, 1), (false, 0)] {
        let n = stroked(50.0, overprint, |st| {
            along(st);
            let Paint::Gradient(g) = &mut st.paint else { panic!("expected a gradient") };
            g.gradient.stops.last_mut().unwrap().opacity = 0.5;
        });
        let (r, _) = written(&over_yellow(n, square(0.0, 5.0, CYAN)));
        assert_eq!((isolated_groups(&r), knock_outs(&r)), (2, warnings), "overprint {overprint}: {:?}", r.warnings);
    }
}

/// Blending in brush art would reach the art below a stroke that no group isolates.
#[test]
fn a_see_through_overprinting_stroke_keeps_the_group_of_brush_art_that_blends() {
    let mut dot = square(0.0, 5.0, MAGENTA);
    dot.blend = BlendMode::Multiply;
    let mut d = over_yellow(stroked(30.0, true, brushed), dot);
    add(&mut d, stroked(70.0, true, brushed));
    let (r, pdf) = written(&d);
    assert!(pdf.contains("/VCopgs") && !pdf.contains("/S/Alpha"));
    assert_eq!((isolated_groups(&r), knock_outs(&r)), (3, 1), "{:?}", r.warnings);
}

/// A paint in a blend mode of its own does not overprint, so its opacity stays an isolated group. One in an
/// object with a blend mode overprints first and the object blends the result (ISO 32000-1, 11.7.4.3).
#[test]
fn a_see_through_paint_overprints_in_the_blend_mode_of_its_object_and_not_in_its_own() {
    let fill = || filled(gold_gradient(GradientKind::Diamond), true);
    let mut own = fill();
    own.appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
    let mut object = fill();
    object.blend = BlendMode::Multiply;
    for (case, n, masked) in [("the fill", own, false), ("the object", object, true)] {
        let (r, pdf) = written(&over_yellow(n, square(0.0, 5.0, CYAN)));
        assert_eq!((pdf.contains("/BM/Multiply"), pdf.contains("/S/Alpha")), (true, masked), "{case} blends");
        assert_eq!((isolated_groups(&r), knock_outs(&r)), (if masked { 1 } else { 2 }, 0), "{case} blends: {:?}", r.warnings);
    }
}

/// `n` in a group at `opacity`, in `blend`.
fn grouped(n: Node, (opacity, blend): (f32, BlendMode)) -> Node {
    let mut group = Node::group(NodeId(0), vec![n.into()]);
    (group.opacity, group.blend) = (opacity, blend);
    group
}

/// An opaque cyan square that overprints or not.
fn cyan_square(overprint: bool) -> Node {
    let mut n = square(20.0, 60.0, CYAN);
    n.appearance.fill_mut().unwrap().overprint = overprint;
    n
}

/// Overprinting paint leaves the inks below a see-through object, group or layer, and below a group whose
/// blend mode applies to it as a whole: none of them opens an isolated group, next to the page's own. An
/// object that isolates blending does, and so does art that knocks out.
#[test]
fn overprinting_paint_reaches_below_a_see_through_object_that_does_not_isolate() {
    let (normal, multiply) = (BlendMode::Normal, BlendMode::Multiply);
    // The groups around the art, from the inside out. Without one, the art itself is see-through.
    let cases = [
        ("the object", vec![]),
        ("in a group", vec![(0.5, normal)]),
        ("in a see-through group in a group", vec![(0.5, normal), (0.5, normal)]),
        ("in a see-through group in one that multiplies", vec![(0.5, normal), (1.0, multiply)]),
        ("in a group that multiplies", vec![(1.0, multiply)]),
    ];
    for (case, around) in cases {
        let object = |overprint: bool, isolate: bool| {
            let mut n = cyan_square(overprint);
            for (opacity, blend) in &around {
                n = grouped(n, (*opacity, *blend));
            }
            if around.is_empty() {
                n.opacity = 0.5;
            }
            n.isolate = isolate;
            n
        };
        let groups = |overprint: bool, isolate: bool| {
            let (r, _) = written(&over_yellow(object(overprint, isolate), square(0.0, 5.0, CYAN)));
            assert_eq!(knock_outs(&r), 0, "{case}, overprint {overprint}, isolate {isolate}: {:?}", r.warnings);
            isolated_groups(&r)
        };
        assert_eq!(groups(true, false), 1, "{case} overprints");
        assert!(groups(false, false) > 1, "{case} knocks out");
        assert!(groups(true, true) > 1, "{case} isolates its overprint");
    }
}

/// The pieces of brush art below full opacity overprint with their stroke. Pieces that isolate blending are
/// drawn in isolated groups, which knock out, with a warning.
#[test]
fn brush_art_below_full_opacity_keeps_the_inks_below_an_overprinting_stroke() {
    let mut dot = square(0.0, 5.0, CYAN);
    dot.opacity = 0.5;
    let stroke = |overprint: bool| {
        stroked(50.0, overprint, |st| {
            brushed(st);
            st.opacity = 1.0;
        })
    };
    let [over, out] = [true, false].map(|overprint| written(&over_yellow(stroke(overprint), dot.clone())));
    assert_eq!((isolated_groups(&over.0), knock_outs(&over.0)), (1, 0), "{:?}", over.0.warnings);
    assert!(isolated_groups(&out.0) > 1, "the art of a stroke that knocks out");
    dot.isolate = true;
    let (r, _) = written(&over_yellow(stroke(true), dot));
    assert!(isolated_groups(&r) > 1);
    assert_eq!(knock_outs(&r), 1, "{:?}", r.warnings);
}

/// The slices of a gradient along an opaque stroke share one color space, in which each replaces what it
/// covers of another. They need no knockout group.
#[test]
fn slices_in_one_color_space_along_an_overprinting_stroke_need_no_group() {
    let magenta = || GradientStop::new(1.0, Color::cmyk(0.0, 1.0, 0.0, 0.0));
    let spot = |plates: Option<[f32; 4]>, offset: f32| {
        let mut stop = GradientStop::new(offset, gold());
        (stop.swatch, stop.plates) = (Some("Gold".into()), plates);
        stop
    };
    for (case, stops, overprint) in [
        ("a spot ink to magenta", vec![spot(None, 0.0), magenta()], true),
        ("a spot ink to magenta, without overprint", vec![spot(None, 0.0), magenta()], false),
        ("two process inks", vec![GradientStop::new(0.0, gold()), magenta()], true),
        ("a spot ink with magenta to the ink alone", vec![spot(Some([0.0, 1.0, 0.0, 0.0]), 0.0), spot(None, 0.4), spot(None, 1.0)], true),
    ] {
        let (_, pdf) = written(&over_yellow(ring(stops, StrokeGradientMode::Along, overprint), square(0.0, 5.0, CYAN)));
        assert!(pdf.contains("/ShadingType"), "{case}: {pdf}");
        assert!(!pdf.contains("/Ktrue"), "{case}: {pdf}");
    }
}

/// The outline of a square in a gradient of `stops`.
fn ring(stops: Vec<GradientStop>, mode: StrokeGradientMode, overprint: bool) -> Node {
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let mut n = Node::path(NodeId(0), shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), Appearance::basic(Paint::None, paint, 8.0));
    let stroke = n.appearance.stroke_mut().unwrap();
    (stroke.gradient_mode, stroke.overprint) = (mode, overprint);
    n
}

fn nine_spot_stroke_pdf(mode: StrokeGradientMode, overprint: bool) -> String {
    let names: Vec<String> = (0..9).map(|i| format!("Spot{i}")).collect();
    let stops: Vec<_> = names
        .iter()
        .zip(0u8..)
        .map(|(name, i)| GradientStop { swatch: Some(name.clone()), ..GradientStop::new(f32::from(i) / 8.0, gold()) })
        .collect();
    let mut d = over_yellow(ring(stops, mode, overprint), square(0.0, 5.0, CYAN));
    d.swatches.extend(names.into_iter().map(|name| Swatch { name, paint: Paint::solid(gold()), global: true, spot: true }));
    let mut o = options();
    o.settings.compatibility = Compatibility::Pdf14;
    text(&export_with_report(&d, &o).unwrap())
}

/// A DeviceN space of a PDF 1.4 file holds eight inks. The slices of a gradient of nine use the inks of
/// their own pieces. With overprinting enabled, each slice knocks out the parts of other slices it covers.
#[test]
fn slices_in_different_inks_along_an_overprinting_stroke_do_not_mix() {
    for overprint in [true, false] {
        let pdf = nine_spot_stroke_pdf(StrokeGradientMode::Along, overprint);
        assert!(pdf.matches("[/DeviceN[").count() > 1, "{pdf}");
        assert_eq!(pdf.contains("/Ktrue"), overprint, "overprint {overprint}: {pdf}");
    }
}

/// Each slice across the stroke uses the full nine-ink gradient and falls back to process colors.
#[test]
fn slices_in_process_colors_across_an_overprinting_stroke_need_no_knockout_group() {
    let pdf = nine_spot_stroke_pdf(StrokeGradientMode::Across, true);
    assert!(!pdf.contains("/Ktrue"), "{pdf}");
}
