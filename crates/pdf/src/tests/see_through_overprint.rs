//! See-through overprinting fills and strokes that are written as several objects or through a clip. An
//! isolated group at their opacity has no inks to leave (ISO 32000-1, 11.4.5), so the opacity is a mask.

use craft_geom::{Point, Rect, shapes};
use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter, store};
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint, Swatch};
use vectorcraft_doc::{Appearance, Arrowhead, ColorMode, Document, Node, NodeId, StrokeGradientMode, StrokeLayer};

use super::add;
use super::pattern_overprint::{CYAN, MAGENTA, isolated_groups, options, square, text};
use crate::export::OPACITY_KNOCKS_OUT;
use crate::{ExportReport, export_with_report};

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

/// A group that isn't isolated would take in the art below it before it blends with that art.
#[test]
fn a_see_through_overprinting_paint_that_blends_stays_in_an_isolated_group() {
    let fill = || filled(gold_gradient(GradientKind::Diamond), true);
    let mut own = fill();
    own.appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
    let mut object = fill();
    object.blend = BlendMode::Multiply;
    for (case, n) in [("the fill", own), ("the object", object)] {
        let (r, pdf) = written(&over_yellow(n, square(0.0, 5.0, CYAN)));
        assert!(pdf.contains("/BM/Multiply") && !pdf.contains("/S/Alpha"), "{case} blends");
        assert_eq!((isolated_groups(&r), knock_outs(&r)), (2, 0), "{case} blends: {:?}", r.warnings);
    }
}
