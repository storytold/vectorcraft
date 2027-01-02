use craft_geom::{Affine, BezPath, Point, Rect, Vec2, shapes};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, CharStyle, Document, Node, NodeId, NodeKind, OpacityMask, StrokeLayer, TextObject};

use super::*;

mod placed_libraries;
mod stored_entries;

fn line(x0: f64, y0: f64, x1: f64, y1: f64) -> BezPath {
    let mut bp = BezPath::new();
    bp.move_to((x0, y0));
    bp.line_to((x1, y1));
    bp
}

fn stroke(w: f64) -> StrokeLayer {
    StrokeLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), w)
}

fn calli(angle: f64, roundness: f64, size: f64) -> Brush {
    Brush { name: "c".into(), kind: BrushKind::Calligraphic(Calligraphic { angle, roundness, size, ..Default::default() }) }
}

fn bounds(nodes: &[Node]) -> Rect {
    nodes.iter().fold(None, |a, n| craft_geom::union_opt(a, n.geometric_bounds())).unwrap()
}

fn near(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

/// Points along every outline under `n`, its anchors among them. Bent art keeps its curves and
/// long lines since #3926, so its anchors alone no longer trace it.
fn all_points(n: &Node, out: &mut Vec<Point>) {
    n.walk(&mut |c| {
        for sp in c.path_data().into_iter().flat_map(|p| &p.subpaths) {
            out.extend(sp.anchors.iter().map(|a| a.p));
            for i in 0..sp.segment_count() {
                let seg = sp.segment(i);
                out.extend((1..32).map(|j| kurbo::ParamCurve::eval(&seg, j as f64 / 32.0)));
            }
        }
    });
}

#[test]
fn mounted_brush_gradients_follow_the_output_origin_once() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint};

    let origin = Vec2::new(400.0, 800.0);
    let tile = Rect::new(0.0, 0.0, 20.0, 8.0);
    let mut paint = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![]));
    paint.pin(tile + origin);
    let art = Node::path(NodeId(1), shapes::rectangle(tile), Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0));
    let doc = Document::new(100.0, 100.0);
    let mut curved = BezPath::new();
    curved.move_to((0.0, 10.0));
    curved.curve_to((10.0, 15.0), (20.0, 15.0), (30.0, 10.0));
    let straight = line(0.0, 10.0, 30.0, 10.0);
    for (kind, path) in [
        (BrushKind::Art(ArtBrush { art: art.clone(), ..Default::default() }), &curved),
        (BrushKind::Pattern(PatternBrush { side: art.clone(), ..Default::default() }), &curved),
        (BrushKind::Pattern(PatternBrush { side: art, ..Default::default() }), &straight),
    ] {
        let brush = Brush { name: "Positioned".into(), kind };
        let stroke = stroke(1.0);
        let source = stroke_pieces(&doc, &brush, &(Affine::translate(origin) * path), &stroke);
        let (rebased, _) = drawing_pieces_at(&doc, &brush, path, &stroke, None, origin);
        assert!(!source.is_empty());
        assert_eq!(source.len(), rebased.len());
        for (source, rebased) in source.iter().zip(&rebased) {
            let geom = |n: &Node| {
                let Paint::Gradient(g) = &n.appearance.fill().unwrap().paint else { panic!("gradient fill") };
                g.geom.unwrap()
            };
            let want = geom(source);
            let got = geom(rebased);
            assert!(got.start.distance(want.start - origin) < 1e-6, "gradient start: {got:?} vs {want:?}");
            assert!(got.end.distance(want.end - origin) < 1e-6, "gradient end: {got:?} vs {want:?}");
        }
    }
}

#[test]
fn enlarged_straight_brushes_have_finer_caps() {
    let doc = Document::new(100.0, 100.0);
    let path = line(0.0, 20.0, 90.0, 20.0);
    let brushes = [calli(0.0, 100.0, 12.0), Brush { name: "b".into(), kind: BrushKind::Bristle(Bristle::default()) }];
    for brush in &brushes {
        let draw = |scale| with_placement_scale(scale, || stroke_pieces(&doc, brush, &path, &stroke(1.0)));
        let stored = draw(1.0);
        let refined = draw(16.0);
        assert!(!stored.is_empty());
        assert_eq!(stored.len(), refined.len());
        for (base, fine) in stored.iter().zip(&refined) {
            let base = base.path_data().unwrap();
            let fine = fine.path_data().unwrap();
            assert_eq!(base.subpaths.len(), fine.subpaths.len());
            assert!(fine.subpaths[0].anchors.len() > base.subpaths[0].anchors.len());
        }
        assert!(near(bounds(&stored).width(), bounds(&refined).width(), 0.01));
        assert!(near(bounds(&stored).height(), bounds(&refined).height(), 0.01));
    }
}

#[test]
fn calligraphic_vertical_nib_is_full_width_across_horizontal_stroke() {
    let out = stroke_pieces(&Document::new(1.0, 1.0), &calli(90.0, 20.0, 10.0), &line(0.0, 0.0, 100.0, 0.0), &stroke(1.0));
    assert_eq!(out.len(), 1);
    let b = bounds(&out);
    assert!(near(b.height(), 10.0, 0.05), "{b:?}");
    assert!(near(b.x0, -1.0, 0.05) && near(b.x1, 101.0, 0.05), "caps add half the minor axis: {b:?}");
}

#[test]
fn calligraphic_flat_nib_is_thin_along_its_angle() {
    let out = stroke_pieces(&Document::new(1.0, 1.0), &calli(0.0, 20.0, 10.0), &line(0.0, 0.0, 100.0, 0.0), &stroke(1.0));
    assert!(near(bounds(&out).height(), 2.0, 0.05), "{:?}", bounds(&out));
}

#[test]
fn calligraphic_width_at_45_degrees_matches_ellipse_support() {
    let (a, b) = (5.0_f64, 1.0_f64);
    let out = stroke_pieces(&Document::new(1.0, 1.0), &calli(45.0, 20.0, 10.0), &line(0.0, 0.0, 100.0, 0.0), &stroke(1.0));
    let expect = 2.0 * ((a * a + b * b) / 2.0).sqrt();
    assert!(near(bounds(&out).height(), expect, 0.05), "{} vs {expect}", bounds(&out).height());
    // A vertical stroke with the same nib has the same width (45° is symmetric).
    let v = stroke_pieces(&Document::new(1.0, 1.0), &calli(45.0, 20.0, 10.0), &line(0.0, 0.0, 0.0, 100.0), &stroke(1.0));
    assert!(near(bounds(&v).width(), expect, 0.05));
}

#[test]
fn calligraphic_scales_with_stroke_weight() {
    let out = stroke_pieces(&Document::new(1.0, 1.0), &calli(90.0, 100.0, 3.0), &line(0.0, 0.0, 100.0, 0.0), &stroke(2.0));
    assert!(near(bounds(&out).height(), 6.0, 0.05));
}

#[test]
fn round_nib_is_direction_independent() {
    let out = stroke_pieces(&Document::new(1.0, 1.0), &calli(0.0, 100.0, 4.0), &line(0.0, 0.0, 60.0, 80.0), &stroke(1.0));
    let b = bounds(&out);
    // Round caps: the bounds grow by the radius on every side.
    assert!(near(b.x0, -2.0, 0.05) && near(b.y1, 82.0, 0.05), "{b:?}");
}

#[test]
fn closed_calligraphic_makes_a_ring() {
    let bp = shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
    let out = stroke_pieces(&Document::new(1.0, 1.0), &calli(0.0, 100.0, 6.0), &bp, &stroke(1.0));
    let pd = out[0].path_data().unwrap();
    assert_eq!(pd.subpaths.len(), 2);
    let poly_area = |sp: &craft_geom::SubPath| {
        let a = &sp.anchors;
        (0..a.len()).map(|i| a[i].p.x * a[(i + 1) % a.len()].p.y - a[(i + 1) % a.len()].p.x * a[i].p.y).sum::<f64>() / 2.0
    };
    let (outer, inner) = (poly_area(&pd.subpaths[0]), poly_area(&pd.subpaths[1]));
    assert!(outer * inner < 0.0, "opposite windings make a hole");
    let area = (outer.abs() - inner.abs()).abs();
    let expect = std::f64::consts::PI * (53.0f64.powi(2) - 47.0f64.powi(2));
    assert!((area - expect).abs() / expect < 0.03, "{area} vs {expect}");
}

/// How `stroke` along `bp` with `brush`, a Calligraphic brush whose nib there is 6 pt at 45° with
/// roundness 15%, differs from the area the nib covers, placed at 2,000 points of each of the
/// path's segments: the points of every fifth nib's outline, its axes 0.1 pt shorter, that the
/// stroke leaves unpainted, and the points of the stroke's outline outside every nib with its axes
/// 0.1 pt longer.
fn flat_nib_errors(bp: &BezPath, brush: &Brush, stroke: &StrokeLayer) -> (Vec<Point>, Vec<Point>) {
    let out = stroke_pieces(&Document::new(1.0, 1.0), brush, bp, stroke);
    let (u, a) = (Vec2::new(1.0, -1.0) / 2f64.sqrt(), 3.0);
    let (v, b) = (Vec2::new(-u.y, u.x), 0.45);
    let centers: Vec<Point> = bp.segments().flat_map(|seg| (0..=2000).map(move |j| kurbo::ParamCurve::eval(&seg, j as f64 / 2000.0))).collect();
    let mut missed = vec![];
    for c in centers.iter().step_by(5) {
        for k in 0..32 {
            let th = std::f64::consts::TAU * k as f64 / 32.0;
            let q = *c + u * ((a - 0.1) * th.cos()) + v * ((b - 0.1) * th.sin());
            if !out.iter().any(|n| covers(n, q)) {
                missed.push(q);
            }
        }
    }
    let in_nib = |q: Point, c: Point| ((q - c).dot(u) / (a + 0.1)).powi(2) + ((q - c).dot(v) / (b + 0.1)).powi(2) <= 1.0;
    let outside = points_of(&out).into_iter().filter(|q| !centers.iter().any(|c| in_nib(*q, *c))).collect();
    (missed, outside)
}

fn s_curve() -> BezPath {
    let mut bp = BezPath::new();
    bp.move_to((100.0, 300.0));
    bp.curve_to((130.0, 400.0), (215.0, 400.0), (253.0, 300.0));
    bp.curve_to((290.0, 200.0), (370.0, 200.0), (407.0, 300.0));
    bp
}

#[test]
fn a_flat_nib_round_a_circle_follows_the_nib() {
    let bp = shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
    let (missed, outside) = flat_nib_errors(&bp, &calli(45.0, 15.0, 6.0), &stroke(1.0));
    assert!(missed.is_empty(), "the outline cuts into the nib at {missed:?}");
    assert!(outside.is_empty(), "the outline leaves the nib at {outside:?}");
}

#[test]
fn a_flat_nib_along_an_s_curve_follows_the_nib() {
    let (missed, outside) = flat_nib_errors(&s_curve(), &calli(45.0, 15.0, 6.0), &stroke(1.0));
    assert!(missed.is_empty(), "the outline cuts into the nib at {missed:?}");
    assert!(outside.is_empty(), "the outline leaves the nib at {outside:?}");
}

#[test]
fn a_pen_driven_flat_nib_along_an_s_curve_follows_the_nib() {
    // The size follows the pen, from 4 to 8 pt; the pen presses halfway, so the nib is 6 pt.
    let c = Calligraphic {
        angle: 45.0,
        roundness: 15.0,
        size: 6.0,
        variation: [0.0, 0.0, 2.0],
        modes: Some([Variation::Fixed, Variation::Fixed, Variation::Pressure]),
    };
    let brush = Brush { name: "c".into(), kind: BrushKind::Calligraphic(c) };
    let s = StrokeLayer { pressure: Some(vectorcraft_doc::PressureProfile { points: vec![(0.0, 0.5), (1.0, 0.5)] }), ..stroke(1.0) };
    let (missed, outside) = flat_nib_errors(&s_curve(), &brush, &s);
    assert!(missed.is_empty(), "the outline cuts into the nib at {missed:?}");
    assert!(outside.is_empty(), "the outline leaves the nib at {outside:?}");
}

#[test]
fn a_round_nib_round_a_circle_takes_no_extra_points() {
    let bp = shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
    let out = stroke_pieces(&Document::new(1.0, 1.0), &calli(0.0, 100.0, 6.0), &bp, &stroke(1.0));
    let anchors: usize = out[0].path_data().unwrap().subpaths.iter().map(|sp| sp.anchors.len()).sum();
    let track = &crate::track::tracks(&bp, tolerance(6.0))[0];
    // One point on each side of the ring for each vertex of the flattened circle.
    assert_eq!(anchors, 2 * track.verts.len());
}

fn art_brush(art: Node, scale: ArtScale) -> Brush {
    Brush { name: "a".into(), kind: BrushKind::Art(ArtBrush { art, scale, colorization: Colorization::None, ..Default::default() }) }
}

fn rect_art(w: f64, h: f64) -> Node {
    Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, -h / 2.0, w, h / 2.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
}

#[test]
fn art_brush_stretches_to_path_length() {
    let out =
        stroke_pieces(&Document::new(1.0, 1.0), &art_brush(rect_art(10.0, 4.0), ArtScale::Stretch), &line(20.0, 50.0, 220.0, 50.0), &stroke(1.0));
    let b = bounds(&out);
    assert!(near(b.x0, 20.0, 1e-6) && near(b.x1, 220.0, 1e-6), "{b:?}");
    assert!(near(b.height(), 4.0, 1e-6));
    // 3 pt stroke → 3× wider.
    let out =
        stroke_pieces(&Document::new(1.0, 1.0), &art_brush(rect_art(10.0, 4.0), ArtScale::Stretch), &line(20.0, 50.0, 220.0, 50.0), &stroke(3.0));
    assert!(near(bounds(&out).height(), 12.0, 1e-6));
}

#[test]
fn art_brush_arc_length_mapping_is_linear() {
    // A marker square at art x ∈ [5, 6] of a 10 wide art lands at 50..60 % of the path.
    let marker =
        Node::path(NodeId(0), shapes::rectangle(Rect::new(5.0, -1.0, 6.0, 1.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let frame = rect_art(10.0, 2.0);
    let mut spacer = frame.clone();
    spacer.appearance = Appearance::default().into();
    let art = Node::group(NodeId(0), vec![std::sync::Arc::new(spacer), std::sync::Arc::new(marker)]);
    let out = stroke_pieces(&Document::new(1.0, 1.0), &art_brush(art, ArtScale::Stretch), &line(0.0, 0.0, 300.0, 0.0), &stroke(1.0));
    let g = &out[0];
    let m = g.children().unwrap()[1].geometric_bounds().unwrap();
    assert!(near(m.x0, 150.0, 1e-6) && near(m.x1, 180.0, 1e-6), "{m:?}");
}

#[test]
fn art_brush_proportional_keeps_aspect() {
    let out =
        stroke_pieces(&Document::new(1.0, 1.0), &art_brush(rect_art(100.0, 4.0), ArtScale::Proportional), &line(0.0, 0.0, 200.0, 0.0), &stroke(1.0));
    assert!(near(bounds(&out).height(), 8.0, 1e-6));
}

/// Scale Proportionately art is scaled across by the stroke weight and the Width, as Stretch art
/// is, on top of the scale the path length gives it.
#[test]
fn art_brush_proportional_grows_with_weight() {
    let brush = |width: f64, overlap: bool| {
        let mut b = art_brush(rect_art(100.0, 4.0), ArtScale::Proportional);
        if let BrushKind::Art(a) = &mut b.kind {
            (a.width, a.overlap) = (width, overlap);
        }
        b
    };
    let draw = |b: &Brush, bp: &BezPath, st: &StrokeLayer| stroke_pieces(&Document::new(1.0, 1.0), b, bp, st);
    // 3 pt stroke → 3× wider than at 1 pt (8 pt); the length still follows the path.
    let b = bounds(&draw(&brush(100.0, false), &line(0.0, 0.0, 200.0, 0.0), &stroke(3.0)));
    assert!(near(b.height(), 24.0, 1e-6) && near(b.x0, 0.0, 1e-6) && near(b.x1, 200.0, 1e-6), "{b:?}");
    // The Width (50 %) applies on top of the stroke weight.
    let b = bounds(&draw(&brush(50.0, false), &line(0.0, 0.0, 200.0, 0.0), &stroke(3.0)));
    assert!(near(b.height(), 12.0, 1e-6), "{b:?}");
    // A path twice as long at twice the weight (as Scale Strokes & Effects at 200 % leaves it):
    // 2× from the length and 2× from the weight.
    let b = bounds(&draw(&brush(100.0, false), &line(0.0, 0.0, 400.0, 0.0), &stroke(2.0)));
    assert!(near(b.height(), 32.0, 1e-6), "{b:?}");
    // With Overlap, each run between corners is scaled by its own length and by the weight: the
    // 100 pt run 4 pt × 3 across, the 50 pt run 2 pt × 3.
    let mut bent = BezPath::new();
    bent.move_to((0.0, 0.0));
    bent.line_to((100.0, 0.0));
    bent.line_to((100.0, 50.0));
    let out = draw(&brush(100.0, true), &bent, &stroke(3.0));
    assert_eq!(out.len(), 2);
    let (r0, r1) = (out[0].geometric_bounds().unwrap(), out[1].geometric_bounds().unwrap());
    assert!(near(r0.height(), 12.0, 1e-6) && near(r1.width(), 6.0, 1e-6), "{r0:?} {r1:?}");
    // A width that follows the pen: 50 % at the lightest pressure, 300 % at the heaviest, times
    // the 2 pt weight (4 pt art on a 100 pt path: 4 pt across at 100 %, 1 pt either side).
    let mut pen = brush(50.0, false);
    if let BrushKind::Art(a) = &mut pen.kind {
        (a.width_mode, a.width_max) = (Some(Variation::Pressure), Some(300.0));
    }
    let ramp = StrokeLayer { width: 2.0, ..pressed(vec![(0.0, 0.0), (1.0, 1.0)]) };
    let out = draw(&pen, &line(0.0, 0.0, 100.0, 0.0), &ramp);
    assert!(near(half_width(&out, 0.0, 1.0), 2.0, 0.1), "{}", half_width(&out, 0.0, 1.0));
    assert!(near(half_width(&out, 99.0, 100.0), 12.0, 0.2), "{}", half_width(&out, 99.0, 100.0));
}

#[test]
fn art_brush_between_guides_keeps_ends() {
    // Head (last 20 % of a 100 pt art) keeps its 20 pt length on a 300 pt path.
    let head =
        Node::path(NodeId(0), shapes::rectangle(Rect::new(80.0, -4.0, 100.0, 4.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let shaft = rect_art(80.0, 2.0);
    let art = Node::group(NodeId(0), vec![std::sync::Arc::new(shaft), std::sync::Arc::new(head)]);
    let out = stroke_pieces(
        &Document::new(1.0, 1.0),
        &art_brush(art, ArtScale::BetweenGuides { start: 0.0, end: 0.8 }),
        &line(0.0, 0.0, 300.0, 0.0),
        &stroke(1.0),
    );
    let h = out[0].children().unwrap()[1].geometric_bounds().unwrap();
    assert!(near(h.x0, 280.0, 1e-6) && near(h.x1, 300.0, 1e-6), "{h:?}");
}

#[test]
fn art_brush_overlap_splits_at_corners() {
    let mut bp = BezPath::new();
    bp.move_to((0.0, 0.0));
    bp.line_to((100.0, 0.0));
    bp.line_to((100.0, 100.0));
    let brush = |overlap: bool| Brush {
        name: "a".into(),
        kind: BrushKind::Art(ArtBrush {
            art: rect_art(10.0, 4.0),
            scale: ArtScale::Stretch,
            overlap,
            colorization: Colorization::None,
            ..Default::default()
        }),
    };
    let one = stroke_pieces(&Document::new(1.0, 1.0), &brush(false), &bp, &stroke(1.0));
    let two = stroke_pieces(&Document::new(1.0, 1.0), &brush(true), &bp, &stroke(1.0));
    assert_eq!(one.len(), 1, "one bent copy along the whole path");
    assert_eq!(two.len(), 2, "one copy per run between corners");
}

/// How far `out` reaches from the corner at the origin of [`bent_line`], along the line that halves
/// the outside of the turn.
fn reach_outside(out: &[Node], turn: f64) -> f64 {
    let (sin, cos) = turn.to_radians().sin_cos();
    let outside = Vec2::new(1.0 - cos, -sin).normalize();
    points_of(out).iter().map(|p| p.to_vec2().dot(outside)).fold(f64::MIN, f64::max)
}

/// A line `before` long along +x to the origin, then one `after` long turned by `turn` degrees.
fn bent_line(turn: f64, before: f64, after: f64) -> BezPath {
    let (sin, cos) = turn.to_radians().sin_cos();
    let mut bp = BezPath::new();
    bp.move_to((-before, 0.0));
    bp.line_to((0.0, 0.0));
    bp.line_to((after * cos, after * sin));
    bp
}

/// At a corner of the path the outer edges of the art run on until they meet, to either side,
/// also where the art has anchors of its own at the corner or lies far from the origin; past the sharpest turn that gets a
/// point they are joined straight (#13733).
#[test]
fn art_brush_runs_to_a_point_at_a_corner() {
    let bar = |xs: &[f64]| {
        let along = xs.iter().map(|&x| Point::new(x, 0.0));
        let back = xs.iter().rev().map(|&x| Point::new(x, 4.0));
        let path = craft_geom::PathData::new(vec![craft_geom::SubPath::polyline(&along.chain(back).collect::<Vec<_>>(), true)]);
        Node::path(NodeId(0), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
    };
    let half = 2.0;
    for art in [bar(&[0.0, 10.0]), bar(&[0.0, 5.0, 10.0]), bar(&[1e6, 1e6 + 10.0])] {
        let brush = art_brush(art, ArtScale::Stretch);
        let reach = |turn: f64, before: f64, after: f64| {
            reach_outside(&stroke_pieces(&Document::new(1.0, 1.0), &brush, &bent_line(turn, before, after), &stroke(1.0)), turn)
        };
        for turn in [60.0f64, 90.0, -90.0, 119.0, -160.0] {
            for (before, after) in [(100.0, 100.0), (70.0, 130.0)] {
                let (got, want) = (reach(turn, before, after), half / (turn / 2.0).to_radians().cos());
                assert!(near(got, want, 1e-2), "{turn}°, legs {before} and {after}: reaches {got}, the edges meet at {want}");
            }
        }
        assert!(reach(177.0, 100.0, 100.0) < 1.01 * half, "a path that doubles back gets no spike");
    }
}

/// Curved art across a corner runs on in the direction its edge has there: an ellipse as tall as a
/// bar is level at the corner, so its edges meet where the bar's do.
#[test]
fn curved_art_runs_to_a_point_at_a_corner() {
    let ellipse = craft_geom::shapes::ellipse(Rect::new(0.0, 0.0, 10.0, 4.0));
    let art = Node::path(NodeId(0), ellipse, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let brush = art_brush(art, ArtScale::Stretch);
    for turn in [60.0f64, -90.0, 150.0] {
        let out = stroke_pieces(&Document::new(1.0, 1.0), &brush, &bent_line(turn, 100.0, 100.0), &stroke(1.0));
        let (got, want) = (reach_outside(&out, turn), 2.0 / (turn / 2.0).to_radians().cos());
        assert!(near(got, want, 2e-2 * want), "{turn}°: reaches {got}, the edges meet at {want}");
    }
}

/// Art whose edges lie inside the room at a corner, and past the room of a path without one, gets no
/// point outside that room.
#[test]
fn art_brush_points_of_tall_art_stay_within_the_room_at_the_corner() {
    let bar = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 60.0));
    let art = Node::path(NodeId(0), bar, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let out = stroke_pieces(&Document::new(1.0, 1.0), &art_brush(art, ArtScale::Stretch), &bent_line(90.0, 100.0, 100.0), &stroke(1.0));
    let room = vectorcraft_doc::brush_room::room(1.0, 2f64.sqrt());
    assert!(!out.is_empty());
    assert!(reach_outside(&out, 90.0) <= room + 1e-6, "{} for a room of {room}", reach_outside(&out, 90.0));
}

/// Art with an edge of its own across the path right at the corner, where it steps to another
/// height or one of its objects ends: that edge does not run on, so nothing reaches past the outer
/// edges' meeting point, and the corner is still filled out to the straight line between them.
#[test]
fn art_brush_edge_across_a_corner_does_not_run_on() {
    let art = |outlines: &[&[(f64, f64)]]| {
        let subs = outlines.iter().map(|o| craft_geom::SubPath::polyline(&o.iter().map(|&p| Point::from(p)).collect::<Vec<_>>(), true));
        Node::path(NodeId(0), craft_geom::PathData::new(subs.collect()), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
    };
    let step = art(&[&[(0.0, 0.0), (5.0, 0.0), (5.0, 2.0), (10.0, 2.0), (10.0, 8.0), (0.0, 8.0)]]);
    let blocks = art(&[&[(0.0, 0.0), (5.0, 0.0), (5.0, 8.0), (0.0, 8.0)], &[(5.0, 0.0), (10.0, 0.0), (10.0, 8.0), (5.0, 8.0)]]);
    for (name, art) in [("step", step), ("blocks", blocks)] {
        for turn in [-70.0f64, 70.0] {
            let out =
                stroke_pieces(&Document::new(1.0, 1.0), &art_brush(art.clone(), ArtScale::Stretch), &bent_line(turn, 100.0, 100.0), &stroke(1.0));
            let (got, half) = (reach_outside(&out, turn), (turn / 2.0).to_radians().cos());
            assert!(got < 4.0 / half + 1e-2, "{name}, {turn}°: reaches {got}, the outer edges meet at {}", 4.0 / half);
            let (sin, cos) = turn.to_radians().sin_cos();
            let just_inside = (Vec2::new(1.0 - cos, -sin).normalize() * (4.0 * half - 0.05)).to_point();
            assert!(out.iter().any(|n| covers(n, just_inside)), "{name}, {turn}°: a notch at the corner");
        }
    }
}

/// Art with a kink of its own at the corner, whose edges would only meet far away, stays within the
/// room the renderer and the exports leave for brush art ([`reach`]).
#[test]
fn art_brush_points_stay_within_the_room_left_for_them() {
    let diamond = [(0.0, 10.0), (50.0, 0.0), (100.0, 10.0), (50.0, 20.0)].map(Point::from);
    let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&diamond, true));
    let art = Node::path(NodeId(0), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let mut st = stroke(5.0);
    st.brush = Some("a".into());
    let bp = bent_line(60.0, 36.0, 36.0);
    let out = stroke_pieces(&Document::new(1.0, 1.0), &art_brush(art, ArtScale::Stretch), &bp, &st);
    let mut n = Node::path(NodeId(1), craft_geom::PathData::from_bezpath(&bp), Appearance::default());
    n.appearance.items = vec![AppearanceItem::Stroke(st)];
    let left = reach(&Document::new(1.0, 1.0).symbol_boxes(), &n);
    let room = n.visual_bounds().unwrap().inflate(left, left);
    assert!(room.union(bounds(&out)) == room, "the art is within {room:?}: {:?}", bounds(&out));
}

/// An opacity mask that bends with the art counts toward the limit past which corners are joined
/// straight: a linked one, on the art itself or on an object in it, and the unlinked one of a
/// design's copy in a graph. An unlinked mask elsewhere stays put, and an object in a mask's art that
/// moves as one isn't cut at the corners, so neither counts.
#[test]
fn art_brush_counts_the_edges_of_masks_that_bend_at_the_corners() {
    use std::sync::Arc;

    // 600 right-angled steps of 4 pt under art 2 pt tall: a point is √2 from its corner.
    let mut bp = BezPath::new();
    bp.move_to((0.0, 0.0));
    for i in 1..=600 {
        bp.line_to((f64::from((i + 1) / 2) * 4.0, f64::from(i / 2) * 4.0));
    }
    let masked = |case: &str, edges: usize| {
        let across = (0..edges).map(|i| Point::new(if i % 4 == 1 || i % 4 == 2 { 10.0 } else { 0.0 }, (i / 2) as f64 / edges as f64));
        let path = craft_geom::PathData::new(vec![craft_geom::SubPath::polyline(&across.collect::<Vec<_>>(), true)]);
        let mut mask = Node::path(NodeId(0), path, Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
        if case == "repeat in the mask" {
            mask = Node::new(NodeId(0), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::mirror(vec![Arc::new(mask)], 90.0, 0.0)));
        }
        let mut art = rect_art(10.0, 2.0);
        let mut mask = vectorcraft_doc::OpacityMask::new(mask, true);
        mask.linked = !case.contains("unlinked");
        art.extras_mut().mask = Some(Box::new(mask));
        art.extras_mut().graph_design_art = case.contains("design");
        if case == "linked" {
            return art;
        }
        let mut group = Node::group(NodeId(0), vec![Arc::new(art)]);
        group.extras_mut().graph = case.contains("graph").then(Default::default);
        group
    };
    for (case, counts) in [
        ("linked", true),
        ("linked, inside", true),
        ("unlinked, in a graph's copy of a design", true),
        ("unlinked, in a design's copy on its own", false),
        ("repeat in the mask", false),
    ] {
        let points = |edges: usize| {
            let out = stroke_pieces(&Document::new(1.0, 1.0), &art_brush(masked(case, edges), ArtScale::Stretch), &bp, &stroke(1.0));
            // The first corner is at (4, 0) and turns down the page, so its point is up and right.
            reaches(&points_of(&out), (5.0, -1.0), 1e-3)
        };
        assert!(points(4), "{case}: a mask with few edges leaves the art its points");
        assert_eq!(points(800), !counts, "{case}: too many edges join the corners straight when they count");
    }
}

/// With a width profile that is wider on one side of the path, a point on either side is as far out as
/// that side's own edge puts it.
#[test]
fn art_brush_points_follow_each_side_of_a_width_profile() {
    let mut st = stroke(1.0);
    st.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.5, 0.5), (1.0, 1.5, 0.5)] }));
    let brush = art_brush(rect_art(10.0, 4.0), ArtScale::Stretch);
    let reach = |turn: f64| reach_outside(&stroke_pieces(&Document::new(1.0, 1.0), &brush, &bent_line(turn, 100.0, 100.0), &st), turn);
    let (one, other) = (reach(90.0), reach(-90.0));
    let (narrow, wide) = (one.min(other), one.max(other));
    assert!(near(narrow, 1.0 * 2f64.sqrt(), 1e-2) && near(wide, 3.0 * 2f64.sqrt(), 1e-2), "narrow side {narrow}, wide side {wide}");
}

/// Every corner of a closed path gets its point, the one before its closing line included, apart
/// from the corner where the art starts and ends.
#[test]
fn art_brush_runs_to_a_point_at_a_closed_paths_corners() {
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
    let out = stroke_pieces(&Document::new(1.0, 1.0), &art_brush(rect_art(10.0, 4.0), ArtScale::Stretch), &square, &stroke(1.0));
    let pts = points_of(&out);
    let start = square.elements().first().and_then(kurbo::PathEl::end_point).unwrap();
    for (corner, outside) in SQUARE_CORNERS {
        if start.distance(Point::from(corner)) > 1.0 {
            assert!(reaches(&pts, outside, 0.01), "the art reaches the outer corner at {corner:?}");
        }
    }
}

/// A smooth bend too tight for its chords to follow is not a corner of the path: the art stays
/// within its own width of it.
#[test]
fn art_brush_draws_no_point_on_a_tight_smooth_bend() {
    let r = 0.02;
    let mut bp = BezPath::new();
    bp.move_to((-100.0, 0.0));
    bp.line_to((0.0, 0.0));
    bp.curve_to((r * 4.0 / 3.0, 0.0), (r * 4.0 / 3.0, 2.0 * r), (0.0, 2.0 * r));
    bp.line_to((-100.0, 2.0 * r + 20.0));
    let track = &crate::track::tracks(&bp, 0.05)[0];
    assert!(!track.corner_positions().is_empty(), "the chords turn as sharply as at a corner");
    let out = stroke_pieces(&Document::new(1.0, 1.0), &art_brush(rect_art(10.0, 4.0), ArtScale::Stretch), &bp, &stroke(1.0));
    let far = points_of(&out).iter().filter(|p| p.x > 0.0).map(|p| p.to_vec2().hypot()).fold(f64::MIN, f64::max);
    assert!(far < 2.0 + 0.1, "the art reaches {far} from the bend, its half width is 2");
}

#[test]
fn art_brush_follows_curves() {
    let bp = shapes::ellipse(Rect::new(0.0, 0.0, 200.0, 200.0)).to_bezpath();
    let mut bp_open = BezPath::new();
    // Upper half of the circle, as an open path.
    for (i, el) in bp.elements().iter().enumerate() {
        if i < 3 {
            bp_open.push(*el);
        }
    }
    let out = stroke_pieces(&Document::new(1.0, 1.0), &art_brush(rect_art(10.0, 4.0), ArtScale::Stretch), &bp_open, &stroke(1.0));
    // The long edges bend as curves (#3926), where they used to be cut into some 400 chords. The
    // path is run along in 0.05 pt chords, which the curves follow, so a few dozen remain.
    let (anchors, curved) = anchors_and_curved(&out[0]);
    assert!(anchors < 100 && curved > anchors / 2, "long edges bend as curves: {curved} of {anchors} anchors with handles");
    let mut pts = vec![];
    all_points(&out[0], &mut pts);
    for p in pts {
        let r = p.distance(Point::new(100.0, 100.0));
        assert!((r - 100.0).abs() <= 2.0 + 0.3, "point {p:?} is {r} from the centre");
    }
}

fn scatter_brush(spacing: f64) -> Brush {
    Brush {
        name: "s".into(),
        kind: BrushKind::Scatter(Scatter {
            art: rect_art(10.0, 4.0),
            spacing: (spacing, spacing),
            colorization: Colorization::None,
            ..Default::default()
        }),
    }
}

#[test]
fn scatter_count_and_spacing() {
    let out = stroke_pieces(&Document::new(1.0, 1.0), &scatter_brush(100.0), &line(0.0, 0.0, 100.0, 0.0), &stroke(1.0));
    assert_eq!(out.len(), 10);
    let centres: Vec<f64> = out.iter().map(|n| n.geometric_bounds().unwrap().center().x).collect();
    for (i, c) in centres.iter().enumerate() {
        assert!(near(*c, 5.0 + 10.0 * i as f64, 1e-6), "{centres:?}");
    }
    let out = stroke_pieces(&Document::new(1.0, 1.0), &scatter_brush(200.0), &line(0.0, 0.0, 100.0, 0.0), &stroke(1.0));
    assert_eq!(out.len(), 5);
}

#[test]
fn scatter_places_copy_holds_for_every_random_spacing() {
    let doc = Document::new(1.0, 1.0);
    let b = Brush {
        name: "s".into(),
        kind: BrushKind::Scatter(Scatter {
            art: rect_art(10.0, 4.0),
            spacing: (5000.0, 10000.0),
            colorization: Colorization::None,
            ..Default::default()
        }),
    };
    let BrushKind::Scatter(sc) = &b.kind else { panic!("not a scatter brush") };
    let width = scatter_art_width(sc).unwrap();
    // The first copy sits between 25 and 50 art widths along the path, by the random spacing.
    for length in (1..=60).map(|i| f64::from(i) * width) {
        let places = scatter_places_copy(&b, width, &line(0.0, 0.0, length, 0.0), &stroke(1.0));
        assert_eq!(places, length + 1e-9 >= 25.0 * width, "{length}");
        // Each offset seeds different random values.
        for y in 0..20 {
            let y = f64::from(y);
            let drawn = !stroke_pieces(&doc, &b, &line(0.0, y, length, y), &stroke(1.0)).is_empty();
            assert!(places || !drawn, "{length} {y}");
            assert!(drawn || length < 50.0 * width, "{length} {y}");
        }
    }
    let blank = Scatter { art: Node::path(NodeId(0), craft_geom::PathData::new(vec![]), Appearance::default()), ..sc.clone() };
    assert_eq!(scatter_art_width(&blank), None);
}

#[test]
fn scatter_places_copy_uses_first_fixed_size_and_spacing() {
    let doc = Document::new(1.0, 1.0);
    let b = Brush {
        name: "s".into(),
        kind: BrushKind::Scatter(Scatter {
            art: rect_art(10.0, 4.0),
            size: (100.0, 50.0),
            spacing: (10000.0, 100.0),
            colorization: Colorization::None,
            modes: Some([Variation::Fixed; 4]),
            ..Default::default()
        }),
    };
    let BrushKind::Scatter(sc) = &b.kind else { panic!("not a scatter brush") };
    let width = scatter_art_width(sc).unwrap();
    let stroke = stroke(1.0);
    let first_copy = 50.0 * width;
    let short = line(0.0, 0.0, first_copy - 1.0, 0.0);
    let long = line(0.0, 0.0, first_copy, 0.0);
    assert!(!scatter_places_copy(&b, width, &short, &stroke));
    assert!(stroke_pieces(&doc, &b, &short, &stroke).is_empty());
    assert!(scatter_places_copy(&b, width, &long, &stroke));
    assert!(!stroke_pieces(&doc, &b, &long, &stroke).is_empty());
}

#[test]
fn scatter_spaces_stroked_art_by_its_stroked_width() {
    let art = Node::path(
        NodeId(0),
        shapes::rectangle(Rect::new(0.0, -2.0, 10.0, 2.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 2.0),
    );
    let b = Brush { name: "s".into(), kind: BrushKind::Scatter(Scatter { art, colorization: Colorization::None, ..Default::default() }) };
    let out = stroke_pieces(&Document::new(1.0, 1.0), &b, &line(0.0, 0.0, 120.0, 0.0), &stroke(1.0));
    let boxes: Vec<Rect> = out.iter().filter_map(Node::visual_bounds).collect();
    assert!(boxes.len() > 1, "{boxes:?}");
    for w in boxes.windows(2) {
        assert!(near(w[1].x0, w[0].x1, 1e-6), "stroked copies at 100% spacing touch: {boxes:?}");
    }
}

#[test]
fn scatter_is_deterministic_and_randomised() {
    let b = Brush {
        name: "r".into(),
        kind: BrushKind::Scatter(Scatter {
            art: rect_art(4.0, 4.0),
            size: (50.0, 150.0),
            scatter: (-100.0, 100.0),
            rotation: (-90.0, 90.0),
            ..Default::default()
        }),
    };
    let p = line(0.0, 0.0, 300.0, 0.0);
    let a1 = stroke_pieces(&Document::new(1.0, 1.0), &b, &p, &stroke(1.0));
    let a2 = stroke_pieces(&Document::new(1.0, 1.0), &b, &p, &stroke(1.0));
    assert_eq!(a1, a2);
    let mut private = b.clone();
    private.name = "mask brush".into();
    let mut doc = Document::new(1.0, 1.0);
    assert_ne!(stroke_pieces(&doc, &private, &p, &stroke(1.0)), a1);
    keep_stroke_seed_names(&mut doc, &std::collections::BTreeMap::from([(b.name, private.name.clone())]));
    assert_eq!(stroke_pieces(&doc, &private, &p, &stroke(1.0)), a1);
    for (aliases, expected) in [
        (serde_json::json!({ "Scatter": "original seed", "unrelated": 17 }), "original seed"),
        (serde_json::json!({ "Scatter": 17 }), "Scatter"),
        (serde_json::json!([]), "Scatter"),
    ] {
        let mut doc = Document::new(1.0, 1.0);
        doc.unknown.insert(SEED_NAMES.into(), aliases.clone());
        let mut source = private.clone();
        source.name = "Scatter".into();
        let before = stroke_pieces(&doc, &source, &p, &stroke(1.0));
        keep_stroke_seed_names(&mut doc, &std::collections::BTreeMap::from([(source.name.clone(), private.name.clone())]));
        assert_eq!(doc.unknown[SEED_NAMES][&private.name], expected);
        for (key, value) in aliases.as_object().into_iter().flatten() {
            assert_eq!(&doc.unknown[SEED_NAMES][key], value);
        }
        assert_eq!(stroke_pieces(&doc, &source, &p, &stroke(1.0)), before);
        assert_eq!(stroke_pieces(&doc, &private, &p, &stroke(1.0)), before);
    }
    let ys: Vec<f64> = a1.iter().map(|n| n.geometric_bounds().unwrap().center().y).collect();
    assert!(ys.iter().any(|y| y.abs() > 0.5), "scatter offsets copies: {ys:?}");
}

fn pattern_brush(fit: PatternFit, corners: bool) -> Brush {
    let side = rect_art(10.0, 4.0);
    let corner =
        Node::path(NodeId(0), shapes::ellipse(Rect::new(0.0, -3.0, 6.0, 3.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    Brush {
        name: "p".into(),
        kind: BrushKind::Pattern(PatternBrush {
            side,
            outer_corner: corners.then(|| corner.clone()),
            inner_corner: corners.then_some(corner),
            fit,
            colorization: Colorization::None,
            ..Default::default()
        }),
    }
}

#[test]
fn pattern_tile_count_by_fit() {
    let p = line(0.0, 0.0, 100.0, 0.0);
    assert_eq!(stroke_pieces(&Document::new(1.0, 1.0), &pattern_brush(PatternFit::Stretch, false), &p, &stroke(1.0)).len(), 10);
    let p2 = line(0.0, 0.0, 104.0, 0.0);
    let st = stroke_pieces(&Document::new(1.0, 1.0), &pattern_brush(PatternFit::Stretch, false), &p2, &stroke(1.0));
    assert_eq!(st.len(), 10);
    assert!(near(bounds(&st).width(), 104.0, 1e-6), "stretch fills the path exactly");
    let sp = stroke_pieces(&Document::new(1.0, 1.0), &pattern_brush(PatternFit::AddSpace, false), &line(0.0, 0.0, 109.0, 0.0), &stroke(1.0));
    assert_eq!(sp.len(), 10);
    assert!(near(sp[0].geometric_bounds().unwrap().width(), 10.0, 1e-6), "add space keeps tile size");
    assert_eq!(stroke_pieces(&Document::new(1.0, 1.0), &pattern_brush(PatternFit::Stretch, false), &p, &stroke(2.0)).len(), 5);
}

#[test]
fn pattern_places_corner_tiles() {
    let sq = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
    let out = stroke_pieces(&Document::new(1.0, 1.0), &pattern_brush(PatternFit::Stretch, true), &sq, &stroke(1.0));
    // The corner tile is an ellipse and the side tile a rectangle, so a kept handle tells them
    // apart. Anchor count no longer does: the side tiles keep their own four anchors now that a
    // straight run is not flattened (#3926), where they used to arrive as many-anchor polylines.
    let curved = |n: &Node| {
        matches!(&n.kind, NodeKind::Path { path, .. }
            if path.subpaths.iter().any(|s| s.anchors.iter().any(|a| a.h_in != a.p || a.h_out != a.p)))
    };
    let corners = out.iter().filter(|n| curved(n)).count();
    assert_eq!(corners, 4, "the four corner ellipses, still curves");
    // Sides lose half a corner tile at each end: 94 pt per side → 9 tiles each.
    assert_eq!(out.len() - corners, 36);
    for n in out.iter().filter(|n| !curved(n)) {
        let NodeKind::Path { path, .. } = &n.kind else { continue };
        assert_eq!(path.subpaths[0].anchors.len(), 4, "a rectangle tile on a straight run stays four anchors");
    }
}

/// A pattern brush whose corner tiles have a 4 × 4 pt frame and, as art, a 2 × 2 pt square in the
/// top-left quarter of the frame. Corner art joins a side tile on its right to one below it, so
/// that quarter is on the outside of the turn. `inner` and `outer` say which kinds of corner have
/// art; `flips` are the brush's Flip Along and Flip Across.
fn marked_corner_brush(inner: bool, outer: bool, (flip_along, flip_across): (bool, bool)) -> Brush {
    let marker =
        Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, -2.0, 2.0, 0.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let mut b = pattern_brush(PatternFit::Stretch, false);
    if let BrushKind::Pattern(p) = &mut b.kind {
        let frame = Some(Rect::new(0.0, -2.0, 4.0, 2.0));
        if inner {
            (p.inner_corner, p.inner_corner_frame) = (Some(marker.clone()), frame);
        }
        if outer {
            (p.outer_corner, p.outer_corner_frame) = (Some(marker), frame);
        }
        (p.flip_along, p.flip_across) = (flip_along, flip_across);
    }
    b
}

/// Each combination of corner art (both kinds, inner only, outer only) and of the two flips.
fn marked_corner_brushes() -> Vec<(String, Brush)> {
    let mut v = vec![];
    for (inner, outer) in [(true, true), (true, false), (false, true)] {
        for flips in [(false, false), (true, false), (false, true), (true, true)] {
            v.push((format!("inner {inner}, outer {outer}, flips {flips:?}"), marked_corner_brush(inner, outer, flips)));
        }
    }
    v
}

/// The bounds of the 2 × 2 pt corner markers among `out`, turned or not.
fn marker_bounds(out: &[Node]) -> Vec<Rect> {
    out.iter().filter_map(Node::geometric_bounds).filter(|r| r.width() < 3.0 && r.height() < 3.0).collect()
}

/// Corner tiles are square to the sides at a right angle and turn 90° with each turn of the path:
/// on a square drawn either way round, each corner's marker fills the quarter of the band's corner
/// outside the turn, with the brush flipped or not and with art for one kind of corner only
/// (#6110).
#[test]
fn pattern_corner_tiles_are_square_to_the_sides() {
    let doc = Document::new(1.0, 1.0);
    let sq = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
    let mut reversed = BezPath::new();
    reversed.move_to((0.0, 0.0));
    for (x, y) in [(0.0, 100.0), (100.0, 100.0), (100.0, 0.0)] {
        reversed.line_to((x, y));
    }
    reversed.close_path();
    // The square turns the same way at all four corners, and the reversed square the other way,
    // so one draws only inner corner tiles and the other only outer ones.
    for (name, brush) in marked_corner_brushes() {
        for path in [&sq, &reversed] {
            let out = stroke_pieces(&doc, &brush, path, &stroke(1.0));
            let marks = marker_bounds(&out);
            assert_eq!(marks.len(), 4, "{name}: one marker a corner");
            for (corner, outside) in SQUARE_CORNERS {
                let want = Rect::from_points(corner, outside);
                assert!(
                    marks
                        .iter()
                        .any(|r| near(r.x0, want.x0, 1e-6) && near(r.y0, want.y0, 1e-6) && near(r.x1, want.x1, 1e-6) && near(r.y1, want.y1, 1e-6)),
                    "{name}: the marker at {corner:?} fills {want:?}: {marks:?}"
                );
            }
        }
    }
}

#[test]
fn asymmetric_profile_keeps_custom_corner_art_joined_to_both_runs() {
    let doc = Document::new(100.0, 100.0);
    let mut path = line(0.0, 0.0, 50.0, 0.0);
    path.line_to((50.0, 50.0));
    for corner_width in [4.0, 1.0] {
        let mut brush = pattern_brush(PatternFit::Stretch, true);
        let BrushKind::Pattern(p) = &mut brush.kind else { panic!("expected a pattern brush") };
        p.outer_corner = Some(rect_art(corner_width, corner_width));
        p.inner_corner = p.outer_corner.clone();
        let mut st = stroke(1.0);
        st.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.5, 0.5), (1.0, 1.5, 0.5)] }));

        let pieces = stroke_pieces(&doc, &brush, &path, &st);
        let [corner, sides @ ..] = pieces.as_slice() else { panic!("expected corner and side artwork") };
        let corner = corner.geometric_bounds().unwrap();
        let incoming = sides.iter().filter_map(Node::geometric_bounds).filter(|r| r.x0 < 45.0).map(|r| r.x1).reduce(f64::max).unwrap();
        let outgoing = sides.iter().filter_map(Node::geometric_bounds).filter(|r| r.y1 > 5.0).map(|r| r.y0).reduce(f64::min).unwrap();
        assert!(near(incoming, corner.x0, 1e-6) && near(outgoing, corner.y1, 1e-6), "{corner_width}: {incoming}, {outgoing}, {corner:?}");
    }
}

#[test]
fn a_steep_profile_and_an_exact_step_still_join_both_custom_corner_seams() {
    let doc = Document::new(100.0, 100.0);
    let mut path = line(0.0, 0.0, 50.0, 0.0);
    path.line_to((50.0, 50.0));
    let mut brush = pattern_brush(PatternFit::Stretch, true);
    let BrushKind::Pattern(p) = &mut brush.kind else { panic!("expected a pattern brush") };
    p.outer_corner = Some(rect_art(1.0, 1.0));
    p.inner_corner = p.outer_corner.clone();
    let mut st = stroke(1.0);
    st.set_width_profile(Some(vectorcraft_doc::WidthProfile {
        points: vec![
            (0.0, 0.25, 1.75),
            (0.49, 1.5, 0.5),
            // The outgoing attachment is at 49.5 pt. Its exact width matches the
            // corner, but the sample immediately beyond it belongs to the next span.
            (0.495, 1.5, 0.5),
            (0.495, 0.0, 2.0),
            (0.5, 1.5, 0.5),
            (0.505, 0.25, 1.75),
            (1.0, 0.25, 1.75),
        ],
    }));

    let pieces = stroke_pieces(&doc, &brush, &path, &st);
    let [corner, sides @ ..] = pieces.as_slice() else { panic!("expected corner and side artwork") };
    let bb = corner.geometric_bounds().unwrap();
    let center = bb.center();
    for (inside, outside) in [
        (Point::new(bb.x0 + 0.01, center.y), Point::new(bb.x0 - 0.01, center.y)),
        (Point::new(center.x, bb.y1 - 0.01), Point::new(center.x, bb.y1 + 0.01)),
    ] {
        assert!(covers(corner, inside), "corner covers {inside:?}");
        assert!(sides.iter().any(|side| covers(side, outside)), "side reaches its corner seam at {outside:?}");
    }
}

/// At a corner that is not a right angle, a corner tile splits the difference between the two
/// sides: its marker lies on the line that halves the angle, outside the turn, for sharp and
/// shallow turns either way. Near a hairpin the marker moves smoothly towards the line the path
/// arrives on.
#[test]
fn pattern_corner_tiles_sit_on_the_corners_diagonal() {
    let doc = Document::new(1.0, 1.0);
    for (name, brush) in marked_corner_brushes() {
        for turn in [-179.9_f64, -170.0, -135.0, -60.0, -45.0, 45.0, 60.0, 135.0, 170.0, 179.9] {
            let (a, b) = (Vec2::new(1.0, 0.0), Vec2::new(turn.to_radians().cos(), turn.to_radians().sin()));
            let mut bp = BezPath::new();
            bp.move_to((0.0, 0.0));
            bp.line_to((50.0, 0.0));
            bp.line_to(Point::new(50.0, 0.0) + b * 50.0);
            let out = stroke_pieces(&doc, &brush, &bp, &stroke(1.0));
            let marks = marker_bounds(&out);
            assert_eq!(marks.len(), 1, "{name}, {turn}°: one corner marker");
            let away = a - b;
            let want = Point::new(50.0, 0.0) + away / away.hypot() * 2.0_f64.sqrt();
            assert!(marks[0].center().distance(want) < 1e-6, "{name}, {turn}°: the marker is at {:?}, not {want:?}", marks[0].center());
        }
    }
}

/// The 10 × 4 pt side tile of [`pattern_brush`] with the given corner sources and no corner art.
fn auto_corner_brush(outer: Option<CornerSource>, inner: Option<CornerSource>) -> Brush {
    let mut b = pattern_brush(PatternFit::Stretch, false);
    if let BrushKind::Pattern(p) = &mut b.kind {
        p.outer_source = outer;
        p.inner_source = inner;
    }
    b
}

const AUTO: [CornerSource; 4] = [CornerSource::AutoCentered, CornerSource::AutoBetween, CornerSource::AutoSliced, CornerSource::AutoOverlap];

/// Whether `n` paints a fill over `q`: inside one of its paths, and inside the mask of every
/// clipping group it is in.
fn covers(n: &Node, q: Point) -> bool {
    let inside = |n: &Node| n.path_data().is_some_and(|p| kurbo::Shape::winding(&p.to_bezpath(), q) != 0);
    match &n.kind {
        NodeKind::Group { children, clip: true } => {
            vectorcraft_doc::split_clipping_path(children).is_some_and(|(m, mut rest)| inside(m) && rest.any(|c| covers(c, q)))
        }
        NodeKind::Path { .. } => inside(n),
        _ => n.children().is_some_and(|c| c.iter().any(|c| covers(c, q))),
    }
}

fn points_of(nodes: &[Node]) -> Vec<Point> {
    let mut pts = vec![];
    for n in nodes {
        all_points(n, &mut pts);
    }
    pts
}

/// The corners of a 100 pt square and, for each, the outer corner of the 4 pt band around it.
const SQUARE_CORNERS: [((f64, f64), (f64, f64)); 4] =
    [((0.0, 0.0), (-2.0, -2.0)), ((100.0, 0.0), (102.0, -2.0)), ((100.0, 100.0), (102.0, 102.0)), ((0.0, 100.0), (-2.0, 102.0))];

/// Whether some point of `pts` is within `tol` of `(x, y)`.
fn reaches(pts: &[Point], (x, y): (f64, f64), tol: f64) -> bool {
    pts.iter().any(|p| p.distance(Point::new(x, y)) <= tol)
}

/// Distance from `p` to the outline of the square (0, 0)–(100, 100).
fn from_square_outline(p: Point) -> f64 {
    let dx = (p.x - p.x.clamp(0.0, 100.0)).abs();
    let dy = (p.y - p.y.clamp(0.0, 100.0)).abs();
    if dx > 0.0 || dy > 0.0 { dx.hypot(dy) } else { p.x.min(100.0 - p.x).min(p.y).min(100.0 - p.y) }
}

#[test]
fn pattern_auto_corners_fill_each_corner_of_a_square() {
    let sq = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
    let mut outputs = vec![];
    for kind in AUTO {
        let out = stroke_pieces(&Document::new(1.0, 1.0), &auto_corner_brush(Some(kind), Some(kind)), &sq, &stroke(1.0));
        let pts = points_of(&out);
        for (corner, outside) in SQUARE_CORNERS {
            assert!(reaches(&pts, outside, 0.8), "{kind:?}: the art reaches the band's outer corner at {corner:?}");
        }
        let far = pts.iter().copied().map(from_square_outline).fold(0.0, f64::max);
        assert!(far <= 2.0 * 2f64.sqrt() + 0.05, "{kind:?}: every point stays in the 4 pt band, {far}");
        // The band is filled up to each corner along both of its sides.
        let filled = |x: f64, y: f64| out.iter().any(|n| covers(n, Point::new(x, y)));
        for ((cx, cy), _) in SQUARE_CORNERS {
            let (sx, sy) = ((50.0 - cx).signum(), (50.0 - cy).signum());
            for d in [0.5, 2.5, 4.5, 6.5, 8.5] {
                assert!(filled(cx + sx * d, cy) && filled(cx, cy + sy * d), "{kind:?}: filled {d} pt from ({cx}, {cy})");
            }
        }
        outputs.push(out);
    }
    for i in 0..outputs.len() {
        for j in i + 1..outputs.len() {
            assert_ne!(outputs[i], outputs[j], "{:?} and {:?} draw differently", AUTO[i], AUTO[j]);
        }
    }
}

/// A side tile three times as tall as it is long still fills a square's corners without a gap:
/// the two sides meet on the corner's diagonal.
#[test]
fn pattern_auto_corners_of_a_tall_tile_meet_on_the_diagonal() {
    let sq = shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)).to_bezpath();
    for kind in AUTO {
        let mut b = auto_corner_brush(Some(kind), Some(kind));
        if let BrushKind::Pattern(p) = &mut b.kind {
            p.side = rect_art(10.0, 30.0);
        }
        let out = stroke_pieces(&Document::new(1.0, 1.0), &b, &sq, &stroke(1.0));
        let filled = |x: f64, y: f64| out.iter().any(|n| covers(n, Point::new(x, y)));
        for (cx, cy) in [(0.0_f64, 0.0_f64), (200.0, 0.0), (200.0, 200.0), (0.0, 200.0)] {
            let (sx, sy) = ((100.0 - cx).signum(), (100.0 - cy).signum());
            for d in [1.0, 5.0, 10.0, 14.0] {
                // Along the diagonal, outside and inside the square, and along both sides.
                assert!(filled(cx - sx * d, cy - sy * d), "{kind:?}: outside ({cx}, {cy}) by {d}");
                assert!(filled(cx + sx * d, cy + sy * d), "{kind:?}: inside ({cx}, {cy}) by {d}");
                assert!(filled(cx + sx * 3.0 * d, cy) && filled(cx, cy + sy * 3.0 * d), "{kind:?}: {} pt from ({cx}, {cy})", 3.0 * d);
            }
        }
    }
}

/// The masks that cut sliced corner tiles at the diagonal clip a tile made of a clipping path,
/// whose own mark comes off. Each mask, which paints nothing, is on top of its tile.
#[test]
fn sliced_corner_masks_clip_a_tile_that_carries_a_clipping_mark() {
    let sq = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
    let mut b = auto_corner_brush(Some(CornerSource::AutoSliced), Some(CornerSource::AutoSliced));
    if let BrushKind::Pattern(p) = &mut b.kind {
        p.side.set_clipping_path(true);
    }
    let mut clips = vec![];
    for n in &stroke_pieces(&Document::new(1.0, 1.0), &b, &sq, &stroke(1.0)) {
        n.walk(&mut |n| {
            if n.clips() {
                clips.push((n.clipping_path_index(), n.clipping_path().is_some_and(|c| c.appearance.items.is_empty())));
            }
        });
    }
    assert!(clips.len() >= 4, "each corner has a masked tile: {clips:?}");
    assert!(clips.iter().all(|c| *c == (Some(1), true)), "the mask clips, not the tile: {clips:?}");
}

/// A brush read from JSON clips by the first member of each clip in its art, whatever marks other
/// members carry.
#[test]
fn a_brush_read_from_json_clips_by_first_members() {
    let marked = |id: u64| {
        let mut n = rect_art(10.0, 4.0);
        n.id = NodeId(id);
        n.set_clipping_path(true);
        n
    };
    let mut first = marked(1);
    first.set_clipping_path(false);
    let mut art = Node::group(NodeId(3), vec![first.into(), marked(2).into()]);
    art.set_clips(true);
    let stored = serde_json::to_value(art_brush(art, ArtScale::Stretch)).unwrap();
    let brush = Brush::from_json(stored).unwrap();
    assert_eq!(brush.art()[0].clipping_path().map(|n| n.id), Some(NodeId(1)));
    assert!(!brush.art()[0].children().unwrap()[1].is_clipping_path());
}

/// A brush stored or added with its clipping path on top of the art it clips reads back clipped by that
/// path, a compound path (whose mark isn't stored) included.
#[test]
fn a_stored_brush_keeps_its_clipping_path() {
    let with_id = |id: u64| {
        let mut n = rect_art(10.0, 4.0);
        n.id = NodeId(id);
        n
    };
    let compound = Node::new(NodeId(2), NodeKind::Compound { children: vec![with_id(4).into()], rule: Default::default() });
    for mut mask in [with_id(2), compound] {
        mask.set_clipping_path(true);
        let mut art = Node::group(NodeId(3), vec![with_id(1).into(), mask.into()]);
        art.set_clips(true);
        let mut d = Document::new(100.0, 100.0);
        let brush = art_brush(art, ArtScale::Stretch);
        store(&mut d, std::slice::from_ref(&brush));
        append(&mut d, &[Brush { name: "Added".into(), ..brush }]);
        let read = library(&d);
        for i in [0, 1] {
            assert_eq!(read[i].art()[0].clipping_path().map(|n| n.id), Some(NodeId(2)), "brush {i}");
        }
    }
}

/// Where a curve meets a sharp corner, the corner tile reaches the side tiles on the curve: the
/// middle of the band is filled all the way along the path.
#[test]
fn pattern_auto_corners_join_a_curve_into_the_corner() {
    // A straight run into a quarter circle of radius 10, then a sharp turn.
    let mut bp = BezPath::new();
    bp.move_to((-50.0, 0.0));
    bp.line_to((10.0, 0.0));
    bp.curve_to((15.52, 0.0), (20.0, 4.48), (20.0, 10.0));
    bp.line_to((-80.0, 10.0));
    let track = &crate::track::tracks(&bp, 0.05)[0];
    let l = track.len();
    for kind in AUTO {
        let out = stroke_pieces(&Document::new(1.0, 1.0), &auto_corner_brush(Some(kind), Some(kind)), &bp, &stroke(1.0));
        for quarter in 1..(4.0 * l).ceil() as u32 - 1 {
            let s = 0.25 * f64::from(quarter);
            let q = track.map(s, 0.0);
            assert!(out.iter().any(|n| covers(n, q)), "{kind:?}: the band is filled at {s:.2} of {l:.2} ({q:?})");
        }
    }
}

/// Where a curve meets a sharp corner, the two halves of a corner tile still meet on the corner's
/// diagonal: the band is filled across its width near the corner, and both Auto-Between halves end
/// at the diagonal's two ends.
#[test]
fn pattern_auto_corners_after_a_curve_meet_across_the_band() {
    // A quarter circle of radius 4 straight into a sharp turn.
    let mut bp = BezPath::new();
    bp.move_to((-50.0, 0.0));
    bp.line_to((10.0, 0.0));
    bp.curve_to((12.21, 0.0), (14.0, 1.79), (14.0, 4.0));
    bp.line_to((-80.0, 4.0));
    let track = &crate::track::tracks(&bp, 0.05)[0];
    let corner = track.corner_positions().first().map(|c| c.1).unwrap();
    for kind in [CornerSource::AutoCentered, CornerSource::AutoBetween] {
        let out = stroke_pieces(&Document::new(1.0, 1.0), &auto_corner_brush(Some(kind), Some(kind)), &bp, &stroke(1.0));
        let mut s = corner - 3.0;
        for _ in 0..120 {
            for j in -19..=19 {
                let y = j as f64 / 10.0;
                let q = track.map(s, y);
                assert!(out.iter().any(|n| covers(n, q)), "{kind:?}: the band is filled at {s:.2} ({y} across, {q:?})");
            }
            s += 0.05;
        }
    }
    // The path leaves the corner at (14, 4) heading left, so the 4 pt band's diagonal ends on the
    // lines y = 2 and y = 6, where both Auto-Between halves end at the same point.
    let both = auto_corner_brush(Some(CornerSource::AutoBetween), Some(CornerSource::AutoBetween));
    let out = stroke_pieces(&Document::new(1.0, 1.0), &both, &bp, &stroke(1.0));
    for edge in [2.0, 6.0] {
        let on_edge: Vec<Vec<Point>> = out
            .iter()
            .map(|n| points_of(std::slice::from_ref(n)).into_iter().filter(|q| near(q.y, edge, 1e-6) && near(q.x, 14.0, 3.0)).collect())
            .collect();
        let shared = on_edge.iter().enumerate().any(|(i, a)| on_edge.iter().skip(i + 1).any(|b| a.iter().any(|p| reaches(b, (p.x, p.y), 1e-6))));
        assert!(shared, "both halves end at the same point on y = {edge}");
    }
}

/// On a path shorter than the side tile, a corner tile is squeezed into the path it has: it does
/// not run past the ends, nor past half the way to the next corner.
#[test]
fn pattern_auto_corners_stay_within_a_short_path() {
    let mut bp = BezPath::new();
    bp.move_to((0.0, 0.0));
    bp.line_to((2.0, 0.0));
    bp.line_to((2.0, 2.0));
    let mut zigzag = BezPath::new();
    zigzag.move_to((0.0, 0.0));
    for j in 1..=6 {
        zigzag.line_to((3.0 * j as f64, if j % 2 == 1 { 3.0 } else { 0.0 }));
    }
    for kind in AUTO {
        for (path, (x0, y0, x1, y1)) in [(&bp, (0.0, 0.0, 2.0, 2.0)), (&zigzag, (0.0, 0.0, 18.0, 3.0))] {
            let out = stroke_pieces(&Document::new(1.0, 1.0), &auto_corner_brush(Some(kind), Some(kind)), path, &stroke(1.0));
            assert!(!out.is_empty(), "{kind:?}: something is drawn");
            // The band is 4 pt wide, and the diagonal of a sharp turn reaches further from it.
            let reach = 2.0 * 3.0;
            for p in points_of(&out) {
                assert!(p.x >= x0 - reach && p.x <= x1 + reach && p.y >= y0 - reach && p.y <= y1 + reach, "{kind:?}: {p:?} is past the path's ends");
            }
        }
    }
}

/// A corner squeezed into a path shorter than the band is wide still fills the band up to the
/// corner's diagonal from both sides, with no gap between the two halves.
#[test]
fn pattern_auto_corners_on_a_short_path_meet_on_the_diagonal() {
    let mut bp = BezPath::new();
    bp.move_to((0.0, 0.0));
    bp.line_to((1.0, 0.0));
    bp.line_to((1.0, 1.0));
    for kind in [CornerSource::AutoCentered, CornerSource::AutoBetween] {
        let out = stroke_pieces(&Document::new(1.0, 1.0), &auto_corner_brush(Some(kind), Some(kind)), &bp, &stroke(1.0));
        // The diagonal runs from the corner (1, 0) to the band's outer corner (3, -2).
        for f in [0.25, 0.5, 0.75] {
            let (dx, dy) = (1.0 + 2.0 * f, -2.0 * f);
            for q in [Point::new(dx - 0.05, dy), Point::new(dx, dy - 0.05)] {
                assert!(out.iter().any(|n| covers(n, q)), "{kind:?}: the band is filled at {q:?}");
            }
        }
    }
}

#[test]
fn pattern_without_corner_tiles_or_auto_corners_leaves_corners_empty() {
    let sq = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
    let doc = Document::new(1.0, 1.0);
    let plain = stroke_pieces(&doc, &auto_corner_brush(None, None), &sq, &stroke(1.0));
    assert_eq!(plain.len(), 40, "ten side tiles a side");
    let pts = points_of(&plain);
    for (corner, outside) in SQUARE_CORNERS {
        assert!(!reaches(&pts, outside, 1.5), "no art at the band's outer corner at {corner:?}");
    }
    // A square turns the same way at every corner, so only one of the two kinds of corner tile
    // draws on it; the other leaves the stroke as it is without automatic corners.
    let outer = stroke_pieces(&doc, &auto_corner_brush(Some(CornerSource::AutoBetween), None), &sq, &stroke(1.0));
    let inner = stroke_pieces(&doc, &auto_corner_brush(None, Some(CornerSource::AutoBetween)), &sq, &stroke(1.0));
    assert!((outer == plain) != (inner == plain), "exactly one kind of corner draws on a square");
}

#[test]
fn pattern_corner_art_wins_over_corner_sources() {
    let sq = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
    let doc = Document::new(1.0, 1.0);
    let saved = pattern_brush(PatternFit::Stretch, true);
    let mut with_auto = saved.clone();
    if let BrushKind::Pattern(p) = &mut with_auto.kind {
        p.outer_source = Some(CornerSource::AutoSliced);
        p.inner_source = Some(CornerSource::None);
    }
    assert_eq!(stroke_pieces(&doc, &with_auto, &sq, &stroke(1.0)), stroke_pieces(&doc, &saved, &sq, &stroke(1.0)));
}

/// A kind of corner without art takes the other kind's art, as saved brushes draw, unless its
/// source is None.
#[test]
fn pattern_corner_source_none_leaves_that_kind_of_corner_empty() {
    let sq = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
    let doc = Document::new(1.0, 1.0);
    let draw = |b: &Brush| stroke_pieces(&doc, b, &sq, &stroke(1.0));
    let (saved, plain) = (draw(&pattern_brush(PatternFit::Stretch, true)), draw(&auto_corner_brush(None, None)));
    let without = |outer: bool, source: Option<CornerSource>| {
        let mut b = pattern_brush(PatternFit::Stretch, true);
        if let BrushKind::Pattern(p) = &mut b.kind {
            if outer {
                (p.outer_corner, p.outer_source) = (None, source);
            } else {
                (p.inner_corner, p.inner_source) = (None, source);
            }
        }
        draw(&b)
    };
    assert!(without(true, None) == saved && without(false, None) == saved, "the other kind's art fills in");
    let (outer, inner) = (without(true, Some(CornerSource::None)), without(false, Some(CornerSource::None)));
    assert!((outer == plain && inner == saved) || (inner == plain && outer == saved), "only the corners set to None are empty");
}

#[test]
fn pattern_without_start_tile_runs_side_to_path_start() {
    let path = line(0.0, 0.0, 100.0, 0.0);
    let doc = Document::new(1.0, 1.0);
    let mut b = pattern_brush(PatternFit::Stretch, false);
    if let BrushKind::Pattern(p) = &mut b.kind {
        p.start = Some(rect_art(20.0, 4.0));
    }
    let with_start = stroke_pieces(&doc, &b, &path, &stroke(1.0));
    assert_eq!(with_start[0].geometric_bounds().unwrap().width(), 20.0);
    if let BrushKind::Pattern(p) = &mut b.kind {
        p.start = None;
    }
    let without_start = stroke_pieces(&doc, &b, &path, &stroke(1.0));
    assert_eq!(without_start.len(), 10);
    assert!(near(without_start[0].geometric_bounds().unwrap().x0, 0.0, 1e-6));
    assert!(near(without_start[0].geometric_bounds().unwrap().width(), 10.0, 1e-6));
}

#[test]
fn pattern_without_end_tile_runs_side_to_path_end() {
    let path = line(0.0, 0.0, 100.0, 0.0);
    let doc = Document::new(1.0, 1.0);
    let mut b = pattern_brush(PatternFit::Stretch, false);
    if let BrushKind::Pattern(p) = &mut b.kind {
        p.end = Some(rect_art(20.0, 4.0));
    }
    let with_end = stroke_pieces(&doc, &b, &path, &stroke(1.0));
    assert!(with_end.iter().any(|n| near(n.geometric_bounds().unwrap().width(), 20.0, 1e-6)));
    if let BrushKind::Pattern(p) = &mut b.kind {
        p.end = None;
    }
    let without_end = stroke_pieces(&doc, &b, &path, &stroke(1.0));
    assert_eq!(without_end.len(), 10);
    assert!(near(without_end.last().unwrap().geometric_bounds().unwrap().x1, 100.0, 1e-6));
}

#[test]
fn pattern_corner_sources_round_trip_and_stay_out_of_brushes_without_them() {
    let saved = serde_json::to_value(pattern_brush(PatternFit::Stretch, true)).unwrap();
    assert!(saved.get("outer_source").is_none() && saved.get("inner_source").is_none(), "{saved}");
    let BrushKind::Pattern(p) = Brush::from_json(saved).unwrap().kind else { panic!("a pattern brush") };
    assert_eq!((p.outer_source, p.inner_source), (None, None));
    let v = serde_json::to_value(auto_corner_brush(Some(CornerSource::AutoCentered), Some(CornerSource::None))).unwrap();
    assert_eq!((v["outer_source"].as_str(), v["inner_source"].as_str()), (Some("autoCentered"), Some("none")));
    let BrushKind::Pattern(p) = Brush::from_json(v).unwrap().kind else { panic!("a pattern brush") };
    assert_eq!((p.outer_source, p.inner_source), (Some(CornerSource::AutoCentered), Some(CornerSource::None)));
}

/// Auto-Sliced masks each side tile at the corner's diagonal instead of cutting its paths, so a
/// tile's outline gains no stroke along the cut.
#[test]
fn pattern_auto_sliced_masks_stroked_tiles_at_the_diagonal() {
    let mut b = auto_corner_brush(Some(CornerSource::AutoSliced), Some(CornerSource::AutoSliced));
    if let BrushKind::Pattern(p) = &mut b.kind {
        p.side.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::WHITE), 0.5).into();
    }
    let sq = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
    let out = stroke_pieces(&Document::new(1.0, 1.0), &b, &sq, &stroke(1.0));
    let clips: Vec<&Node> = out.iter().filter(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })).collect();
    assert_eq!(clips.len(), 8, "two masked tiles at each corner");
    for g in clips {
        let kids = g.children().unwrap();
        assert_eq!(kids.len(), 2);
        // The mask by its mark, on top as in a document; the tile it clips.
        let (mask, mut tile) = vectorcraft_doc::split_clipping_path(kids).unwrap();
        let tile = tile.next().unwrap();
        assert!(mask.is_clipping_path() && mask.appearance.items.is_empty(), "the mask paints nothing");
        let mask = mask.path_data().unwrap().to_bezpath();
        let tile = tile.path_data().unwrap();
        assert!(
            tile.anchors().any(|(_, _, a)| kurbo::Shape::winding(&mask, a.p) == 0),
            "the tile keeps its outline past the diagonal, where the mask hides it"
        );
    }
}

/// Auto-Sliced on a corner whose legs are too short for the side tile squeezes the tile along,
/// but not its stroke: the mask still takes in the stroke past the tile's far end.
#[test]
fn pattern_auto_sliced_masks_keep_the_stroke_of_a_squeezed_tile() {
    let mut b = auto_corner_brush(Some(CornerSource::AutoSliced), Some(CornerSource::AutoSliced));
    if let BrushKind::Pattern(p) = &mut b.kind {
        p.side.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::WHITE), 4.0).into();
    }
    let sq = shapes::rectangle(Rect::new(0.0, 0.0, 8.0, 8.0)).to_bezpath();
    let out = stroke_pieces(&Document::new(1.0, 1.0), &b, &sq, &stroke(1.0));
    let clips: Vec<&Node> = out.iter().filter(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })).collect();
    assert_eq!(clips.len(), 8, "two masked tiles at each corner");
    let center = Point::new(4.0, 4.0);
    for g in clips {
        let (mask, mut tile) = vectorcraft_doc::split_clipping_path(g.children().unwrap()).unwrap();
        let tile = tile.next().unwrap();
        let mask = mask.path_data().unwrap().to_bezpath();
        let half = tile.appearance.stroke_width() / 2.0;
        assert!(half > 0.0);
        let tile = tile.path_data().unwrap();
        let anchors: Vec<Point> = tile.anchors().map(|(_, _, a)| a.p).collect();
        let mid = anchors.iter().fold(Point::ZERO, |m, a| m + a.to_vec2() / anchors.len() as f64);
        // The tile's corner, and its diagonal through the square's center; each mask keeps one
        // side of the diagonal.
        let p = [(0.0, 0.0), (8.0, 0.0), (8.0, 8.0), (0.0, 8.0)]
            .map(|(x, y)| Point::new(x, y))
            .into_iter()
            .min_by(|a, b| a.distance(mid).total_cmp(&b.distance(mid)))
            .unwrap();
        let cross = |q: Point| (q - p).cross(center - p);
        let side = cross(mid).signum();
        for a in &anchors {
            // The points of the stroke round the anchor, along and across the tile's leg.
            for d in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                let q = *a + kurbo::Vec2::new(d.0, d.1) * half * 0.9;
                if cross(q) * side > 0.01 && (q - p).hypot() < 7.0 {
                    assert!(kurbo::Shape::winding(&mask, q) != 0, "the mask takes in the stroke at {q:?} (half width {half})");
                }
            }
        }
    }
}

#[test]
fn bristle_makes_translucent_strands() {
    let b = Brush { name: "b".into(), kind: BrushKind::Bristle(Bristle::default()) };
    let out = stroke_pieces(&Document::new(1.0, 1.0), &b, &line(0.0, 0.0, 200.0, 0.0), &stroke(1.0));
    assert!(out.len() >= 5, "{}", out.len());
    assert!(out.iter().all(|n| n.opacity < 1.0 && n.opacity > 0.0));
    let bb = bounds(&out);
    assert!(bb.height() <= 6.0 * 1.3 && bb.height() >= 3.0, "{bb:?}");
}

#[test]
fn bristle_pen_pressure_changes_its_footprint() {
    let b = Brush { name: "b".into(), kind: BrushKind::Bristle(Bristle::default()) };
    let render = |pressure| {
        let s = StrokeLayer { pressure: Some(vectorcraft_doc::PressureProfile { points: vec![(0.0, pressure), (1.0, pressure)] }), ..stroke(1.0) };
        stroke_pieces(&Document::new(1.0, 1.0), &b, &line(0.0, 0.0, 200.0, 0.0), &s)
    };
    let light = render(0.0);
    let heavy = render(1.0);
    assert_eq!(light.len(), heavy.len());
    assert!(bounds(&heavy).height() > bounds(&light).height() * 1.8);
}

#[test]
fn bristle_pen_pressure_is_sampled_along_the_stroke() {
    let b = Brush { name: "b".into(), kind: BrushKind::Bristle(Bristle::default()) };
    let s = StrokeLayer { pressure: Some(vectorcraft_doc::PressureProfile { points: vec![(0.0, 0.0), (1.0, 1.0)] }), ..stroke(1.0) };
    let out = stroke_pieces(&Document::new(1.0, 1.0), &b, &line(0.0, 0.0, 200.0, 0.0), &s);
    let mut points = Vec::new();
    for n in &out {
        all_points(n, &mut points);
    }
    let early = points.iter().filter(|p| p.x > 20.0 && p.x < 60.0).map(|p| p.y.abs()).fold(0.0_f64, f64::max);
    let late = points.iter().filter(|p| p.x > 140.0 && p.x < 180.0).map(|p| p.y.abs()).fold(0.0_f64, f64::max);
    assert!(late > early * 1.4, "spread along stroke: {early} -> {late}");
}

#[test]
fn trimmed_bristle_strands_read_pressure_where_they_begin() {
    let b = Brush { name: "b".into(), kind: BrushKind::Bristle(Bristle { size: 20.0, length: 300.0, ..Default::default() }) };
    let render = |points| {
        let s = StrokeLayer { pressure: Some(vectorcraft_doc::PressureProfile { points }), ..stroke(1.0) };
        stroke_pieces(&Document::new(1.0, 1.0), &b, &line(0.0, 0.0, 80.0, 0.0), &s)
    };
    let ramp = render(vec![(0.0, 0.0), (1.0, 1.0)]);
    let neutral = render(vec![(0.0, 0.5), (1.0, 0.5)]);
    assert_eq!(ramp.len(), neutral.len());
    let start = |n: &Node| {
        let anchors = &n.path_data().unwrap().subpaths[0].anchors;
        let first = anchors[0].p;
        let opposite = anchors[anchors.len() - 16].p;
        (first.x, (first.y - opposite.y).abs())
    };
    let mut checked = false;
    for (ramp, neutral) in ramp.iter().zip(&neutral) {
        let (x, width) = start(ramp);
        if x < 12.0 {
            continue;
        }
        let (_, neutral_width) = start(neutral);
        let expected = 0.5 + x / 80.0;
        assert!((width / neutral_width - expected).abs() < 0.02, "strand at {x}: {width} vs {neutral_width}, expected ratio {expected}");
        checked = true;
    }
    assert!(checked, "at least one strand begins past the pressure ramp's first eighth");
}

#[test]
fn bristle_pen_orientation_changes_its_footprint() {
    let b = Brush { name: "b".into(), kind: BrushKind::Bristle(Bristle::default()) };
    let render = |tilt, bearing, rotation| {
        let flat = |x| vec![(0.0, x), (1.0, x)];
        let s = StrokeLayer {
            tilt: Some(vectorcraft_doc::PressureProfile { points: flat(tilt) }),
            bearing: Some(vectorcraft_doc::AngleProfile { points: flat(bearing) }),
            rotation: Some(vectorcraft_doc::AngleProfile { points: flat(rotation) }),
            ..stroke(1.0)
        };
        stroke_pieces(&Document::new(1.0, 1.0), &b, &line(0.0, 0.0, 200.0, 0.0), &s)
    };
    let neutral = bounds(&render(0.5, 0.0, 0.0)).height();
    let flat = bounds(&render(1.0, 0.0, 0.0)).height();
    let upright = bounds(&render(0.0, 0.0, 0.0)).height();
    let bearing = bounds(&render(0.5, 90.0, 0.0)).height();
    let rotation = bounds(&render(0.5, 0.0, 90.0)).height();
    assert!(flat > neutral && neutral > upright, "tilt: {flat} > {neutral} > {upright}");
    assert!(bearing < neutral * 0.7, "bearing: {bearing} vs {neutral}");
    assert!(rotation < neutral * 0.7, "rotation: {rotation} vs {neutral}");
}

#[test]
fn tints_colorization_uses_stroke_colour() {
    let b = art_brush(rect_art(10.0, 4.0), ArtScale::Stretch);
    let BrushKind::Art(mut a) = b.kind else { panic!("not an art brush") };
    a.colorization = Colorization::Tints;
    let b = Brush { name: "t".into(), kind: BrushKind::Art(a) };
    let out = stroke_pieces(&Document::new(1.0, 1.0), &b, &line(0.0, 0.0, 50.0, 0.0), &stroke(1.0));
    assert_eq!(out[0].appearance.fill_paint(), Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    let mut white = rect_art(1.0, 1.0);
    white.appearance.set_fill(Paint::solid(Color::WHITE));
    colorize(&mut white, Colorization::Tints, &Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    assert_eq!(white.appearance.fill_paint().color().unwrap().to_rgb(), [1.0, 1.0, 1.0]);
}

/// Under Tints, a stroke color linked to a swatch gives tints of that swatch, linked to it: black
/// art the stroke's own tint of it, 60% black ink 60% of that, white none; the colors shown are the
/// same as for the unlinked color, a process or an RGB swatch. Tints and Shades stay unlinked.
#[test]
fn tints_of_a_swatch_stay_linked_to_it() {
    let spot = Color::cmyk(0.0, 0.5, 1.0, 0.0);
    let stroke = Paint::Solid { color: spot.tinted(0.8), swatch: Some("Brand orange".into()), tint: 0.8 };
    let mapped = |art: Color| {
        let mut n = rect_art(1.0, 1.0);
        n.appearance.set_fill(Paint::solid(art));
        colorize(&mut n, Colorization::Tints, &stroke);
        let mut plain = rect_art(1.0, 1.0);
        plain.appearance.set_fill(Paint::solid(art));
        colorize(&mut plain, Colorization::Tints, &Paint::solid(spot.tinted(0.8)));
        (n.appearance.fill_paint(), plain.appearance.fill_paint().color().unwrap())
    };
    for (art, want) in [(Color::cmyk(0.0, 0.0, 0.0, 1.0), 0.8), (Color::cmyk(0.0, 0.0, 0.0, 0.6), 0.48), (Color::cmyk(0.0, 0.0, 0.0, 0.0), 0.0)] {
        let (paint, shown) = mapped(art);
        let Paint::Solid { color, swatch: Some(s), tint } = paint else { panic!("linked: {paint:?}") };
        assert_eq!(s, "Brand orange");
        assert!((tint - want).abs() < 1e-5, "{art:?}: {tint}");
        let close = color.to_cmyk().iter().zip(shown.to_cmyk()).all(|(a, b)| (a - b).abs() < 1e-5);
        assert!(close, "{color:?} {shown:?}");
    }
    // An RGB swatch: its tints mix toward white, as the unlinked color's do.
    let rgb = Color::rgb(1.0, 0.4, 0.0);
    let mut n = rect_art(1.0, 1.0);
    n.appearance.set_fill(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.5)));
    colorize(&mut n, Colorization::Tints, &Paint::Solid { color: rgb, swatch: Some("Brand red".into()), tint: 1.0 });
    let Paint::Solid { color, swatch: Some(s), tint } = n.appearance.fill_paint() else { panic!("linked") };
    assert_eq!(s, "Brand red");
    assert!((tint - 0.5).abs() < 1e-5, "{tint}");
    let [r, g, b] = color.to_rgb();
    assert!((r - 1.0).abs() < 1e-5 && (g - 0.7).abs() < 1e-5 && (b - 0.5).abs() < 1e-5, "{r} {g} {b}");
    // Tints and Shades darken past the swatch, which a tint can't: its pieces stay unlinked.
    let mut n = rect_art(1.0, 1.0);
    n.appearance.set_fill(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)));
    colorize(&mut n, Colorization::TintsAndShades, &stroke);
    assert!(matches!(n.appearance.fill_paint(), Paint::Solid { swatch: None, .. }), "{:?}", n.appearance.fill_paint());
}

/// Black ink alone is a tint by its amount: a process black stroke leaves it as it is, and another
/// process stroke color takes that share of its inks. Tints of a process color stay process.
#[test]
fn tints_of_black_ink_are_its_amount_of_the_stroke_color() {
    let tinted = |art: Color, stroke: Color| {
        let mut n = rect_art(1.0, 1.0);
        n.appearance.set_fill(Paint::solid(art));
        colorize(&mut n, Colorization::Tints, &Paint::solid(stroke));
        n.appearance.fill_paint().color().unwrap()
    };
    let ink = Color::cmyk(0.0, 0.0, 0.0, 0.6);
    let close = |a: Color, b: Color| {
        let (Color::Cmyk { c, m, y, k }, Color::Cmyk { c: c2, m: m2, y: y2, k: k2 }) = (a, b) else { panic!("{a:?} {b:?}") };
        (c - c2).abs() < 1e-5 && (m - m2).abs() < 1e-5 && (y - y2).abs() < 1e-5 && (k - k2).abs() < 1e-5
    };
    assert!(close(tinted(ink, Color::cmyk(0.0, 0.0, 0.0, 1.0)), ink));
    assert!(close(tinted(ink, Color::cmyk(0.0, 1.0, 1.0, 0.0)), Color::cmyk(0.0, 0.6, 0.6, 0.0)));
    let [r, g, b] = tinted(ink, Color::rgb(1.0, 0.0, 0.0)).to_rgb();
    assert!((r - 1.0).abs() < 1e-5 && (g - 0.4).abs() < 1e-5 && (b - 0.4).abs() < 1e-5, "{r} {g} {b}");
    let Color::Gray { k } = tinted(ink, Color::gray(0.5)) else { panic!("tints of a gray stroke color stay gray") };
    assert!((k - 0.3).abs() < 1e-5, "{k}");
}

/// Under Tints and Shades black ink stays black, however light 100% K displays, and a band of black
/// ink is its amount: K 0.5 is the stroke color. A process or gray stroke color stays in its model.
#[test]
fn tints_and_shades_of_black_ink_go_by_its_amount() {
    let mapped = |k: f32, stroke: Color| {
        let mut n = rect_art(1.0, 1.0);
        n.appearance.set_fill(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, k)));
        colorize(&mut n, Colorization::TintsAndShades, &Paint::solid(stroke));
        n.appearance.fill_paint().color().unwrap()
    };
    let close = |a: [f32; 4], b: [f32; 4]| a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-5);
    let inks = |c: Color| {
        let Color::Cmyk { c, m, y, k } = c else { panic!("a process color: {c:?}") };
        [c, m, y, k]
    };
    let orange = Color::cmyk(0.0, 0.6, 1.0, 0.0);
    assert!(close(inks(mapped(1.0, orange)), [0.0, 0.0, 0.0, 1.0]), "black stays black");
    assert!(close(inks(mapped(0.5, orange)), [0.0, 0.6, 1.0, 0.0]), "the stroke color");
    assert!(close(inks(mapped(0.25, orange)), [0.0, 0.3, 0.5, 0.0]), "a tint");
    assert!(close(inks(mapped(0.75, orange)), [0.0, 0.3, 0.5, 0.5]), "a shade");
    let Color::Gray { k } = mapped(0.75, Color::gray(0.4)) else { panic!("a gray stroke color stays gray") };
    assert!((k - 0.7).abs() < 1e-5, "{k}");
    let [r, g, b] = mapped(1.0, Color::rgb(1.0, 0.0, 0.0)).to_rgb();
    assert!(r < 1e-5 && g < 1e-5 && b < 1e-5, "black stays black: {r} {g} {b}");
}

/// Point type at (0, 0) whose characters are painted `fill` and `stroke` (1 pt wide).
fn type_art(fill: Paint, stroke: Paint) -> Node {
    use vectorcraft_doc::{CharStyle, TextObject};
    let style = CharStyle { fill, stroke, stroke_width: 1.0, ..CharStyle::default() };
    Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(0.0, 0.0), "Ag", style))))
}

/// The characters' fills and strokes of every piece of type in `nodes`.
fn run_paints(nodes: &[Node]) -> Vec<(Paint, Paint)> {
    let mut out = vec![];
    for n in nodes {
        n.walk(&mut |c| {
            if let NodeKind::Text(t) = &c.kind {
                out.extend(t.runs.iter().map(|r| (r.style.fill.clone(), r.style.stroke.clone())));
            }
        });
    }
    out
}

/// A scatter brush's colorization recolors the type in its art as it recolors the art's paths.
#[test]
fn scatter_colorization_recolors_type() {
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let blue = StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 1.0);
    let mut path = rect_art(10.0, 4.0);
    path.appearance.set_fill(red.clone());
    let art = Node::group(NodeId(0), vec![Arc::new(path), Arc::new(type_art(red.clone(), red.clone()))]);
    let b = Brush { name: "s".into(), kind: BrushKind::Scatter(Scatter { art, colorization: Colorization::Tints, ..Default::default() }) };
    let out = stroke_pieces(&Document::new(1.0, 1.0), &b, &line(0.0, 0.0, 100.0, 0.0), &blue);
    assert!(!out.is_empty());
    let path_fill = out[0].children().unwrap()[0].appearance.fill_paint();
    assert_ne!(path_fill, red);
    let paints = run_paints(&out);
    assert_eq!(paints.len(), out.len());
    assert!(paints.iter().all(|p| *p == (path_fill.clone(), path_fill.clone())), "{paints:?}");
    // Black type takes the stroke color itself.
    let black = Paint::solid(Color::BLACK);
    let b = Brush {
        name: "s".into(),
        kind: BrushKind::Scatter(Scatter { art: type_art(black.clone(), black), colorization: Colorization::Tints, ..Default::default() }),
    };
    let out = stroke_pieces(&Document::new(1.0, 1.0), &b, &line(0.0, 0.0, 100.0, 0.0), &blue);
    assert!(!out.is_empty());
    let paints = run_paints(&out);
    assert_eq!(paints.len(), out.len());
    assert!(paints.iter().all(|p| *p == (blue.paint.clone(), blue.paint.clone())));
}

/// The Symbol Stainer mixes the characters' strokes of type toward the stain, as it mixes their fills.
#[test]
fn stain_mixes_type_strokes_too() {
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let mut art = type_art(red.clone(), red);
    tint_node(&mut art, &blue, 1.0);
    assert_eq!(run_paints(&[art]), [(Paint::solid(blue), Paint::solid(blue))]);
    // Characters painted with a global swatch lose the link, as a path's paint does: the mixed color
    // is not the swatch's color.
    let linked = Paint::Solid { color: Color::rgb(1.0, 0.0, 0.0), swatch: Some("Red".into()), tint: 0.5 };
    let mut art = type_art(linked.clone(), linked);
    tint_node(&mut art, &blue, 1.0);
    assert_eq!(run_paints(&[art]), [(Paint::solid(blue), Paint::solid(blue))]);
}

/// A scatter brush of rectangles filled `fill`, with `colorization` and `hue_jitter`.
fn jittered(fill: Color, colorization: Colorization, hue_jitter: f64) -> Brush {
    let mut art = rect_art(10.0, 4.0);
    art.appearance.set_fill(Paint::solid(fill));
    Brush { name: "s".into(), kind: BrushKind::Scatter(Scatter { art, colorization, hue_jitter, ..Default::default() }) }
}

/// The fill color of each copy.
fn fill_colors(out: &[Node]) -> Vec<Color> {
    out.iter().map(|n| n.appearance.fill_paint().color().unwrap()).collect()
}

/// How far hue `h` is from `from`, in degrees, either way round.
fn hue_gap(h: f32, from: f32) -> f32 {
    let d = (h - from).rem_euclid(360.0);
    d.min(360.0 - d)
}

#[test]
fn hue_jitter_turns_each_copy_the_same_every_time() {
    let doc = Document::new(1.0, 1.0);
    let path = line(0.0, 0.0, 200.0, 0.0);
    let b = jittered(Color::rgb(1.0, 0.0, 0.0), Colorization::None, 90.0);
    let out = stroke_pieces(&doc, &b, &path, &stroke(1.0));
    assert_eq!(out.len(), 20);
    assert_eq!(stroke_pieces(&doc, &b, &path, &stroke(1.0)), out, "the same stroke draws the same colors");
    let colors = fill_colors(&out);
    assert_eq!(colors.len(), 20);
    let hues: Vec<f32> = colors.iter().map(|c| c.to_hsb()[0]).collect();
    assert!(hues.iter().all(|h| hue_gap(*h, 0.0) <= 90.01), "{hues:?}");
    assert!(hues.iter().any(|h| hue_gap(*h, 0.0) > 10.0), "the copies turn: {hues:?}");
    let distinct: std::collections::HashSet<String> = colors.iter().map(Color::to_hex).collect();
    assert!(distinct.len() > 10, "each copy turns by its own amount: {distinct:?}");
    // Saturation and brightness stay; the copies stay where they were, at their size and angle.
    assert!(colors.iter().all(|c| near(f64::from(c.to_hsb()[1]), 1.0, 1e-3) && near(f64::from(c.to_hsb()[2]), 1.0, 1e-3)), "{colors:?}");
    let plain = stroke_pieces(&doc, &jittered(Color::rgb(1.0, 0.0, 0.0), Colorization::None, 0.0), &path, &stroke(1.0));
    let boxes = |o: &[Node]| o.iter().map(|n| n.geometric_bounds().unwrap()).collect::<Vec<_>>();
    assert_eq!(boxes(&out), boxes(&plain));
    // Another path draws other amounts.
    let other = fill_colors(&stroke_pieces(&doc, &b, &line(0.0, 10.0, 200.0, 10.0), &stroke(1.0)));
    assert_ne!(other, colors);
}

#[test]
fn hue_jitter_of_zero_changes_nothing() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let out = stroke_pieces(&Document::new(1.0, 1.0), &jittered(red, Colorization::None, 0.0), &line(0.0, 0.0, 200.0, 0.0), &stroke(1.0));
    let colors = fill_colors(&out);
    assert_eq!(colors.len(), 20);
    assert!(colors.iter().all(|c| *c == red));
    // A brush without hue jitter is saved as before, and one saved before reads as 0.
    let v = serde_json::to_value(jittered(red, Colorization::None, 0.0)).unwrap();
    assert!(v.get("hue_jitter").is_none(), "{v}");
    let mut old = serde_json::to_value(jittered(red, Colorization::None, 45.0)).unwrap();
    assert_eq!(old.as_object_mut().unwrap().remove("hue_jitter"), Some(serde_json::json!(45.0)));
    let BrushKind::Scatter(s) = Brush::from_json(old).unwrap().kind else { panic!("not a scatter brush") };
    assert_eq!(s.hue_jitter, 0.0, "a brush saved without the key reads as 0");
    let mut with = v.clone();
    with["hue_jitter"] = serde_json::json!(45.0);
    let BrushKind::Scatter(s) = Brush::from_json(with).unwrap().kind else { panic!("not a scatter brush") };
    assert_eq!(s.hue_jitter, 45.0);
    // Values outside 0..180 are clamped.
    for (given, kept) in [(500.0, 180.0), (-20.0, 0.0)] {
        let mut v = v.clone();
        v["hue_jitter"] = serde_json::json!(given);
        let BrushKind::Scatter(s) = Brush::from_json(v).unwrap().kind else { panic!("not a scatter brush") };
        assert_eq!(s.hue_jitter, kept, "{given}");
    }
}

#[test]
fn hue_jitter_turns_after_the_colorization() {
    let doc = Document::new(1.0, 1.0);
    let path = line(0.0, 0.0, 200.0, 0.0);
    // Tints: black art takes the blue stroke color, which then turns.
    let blue = StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 1.0);
    let hues: Vec<f32> =
        fill_colors(&stroke_pieces(&doc, &jittered(Color::BLACK, Colorization::Tints, 30.0), &path, &blue)).iter().map(|c| c.to_hsb()[0]).collect();
    assert!(!hues.is_empty() && hues.iter().all(|h| hue_gap(*h, 240.0) <= 30.01), "{hues:?}");
    assert!(hues.iter().any(|h| hue_gap(*h, 240.0) > 3.0), "{hues:?}");
    // A gray stroke color has no hue: its tints stay as they are.
    let gray = StrokeLayer::new(Paint::solid(Color::rgb(0.5, 0.5, 0.5)), 1.0);
    let turned = stroke_pieces(&doc, &jittered(Color::BLACK, Colorization::Tints, 180.0), &path, &gray);
    let still = stroke_pieces(&doc, &jittered(Color::BLACK, Colorization::Tints, 0.0), &path, &gray);
    assert_eq!(fill_colors(&turned), fill_colors(&still));
    // Nor does black ink alone, nor a gray, as a process stroke color.
    for key in [Color::cmyk(0.0, 0.0, 0.0, 1.0), Color::cmyk(0.0, 0.0, 0.0, 0.5), Color::gray(0.4)] {
        let key = StrokeLayer::new(Paint::solid(key), 1.0);
        let turned = stroke_pieces(&doc, &jittered(Color::BLACK, Colorization::Tints, 180.0), &path, &key);
        let still = stroke_pieces(&doc, &jittered(Color::BLACK, Colorization::Tints, 0.0), &path, &key);
        assert_eq!(fill_colors(&turned), fill_colors(&still), "{key:?}");
    }
    // A turned process color stays a process color, turned over its C, M and Y with its K kept.
    let cmyk = fill_colors(&stroke_pieces(&doc, &jittered(Color::cmyk(0.0, 1.0, 1.0, 0.25), Colorization::None, 60.0), &path, &stroke(1.0)));
    assert!(cmyk.iter().any(|c| *c != Color::cmyk(0.0, 1.0, 1.0, 0.25)), "{cmyk:?}");
    for c in &cmyk {
        let Color::Cmyk { c, m, y, k } = *c else { panic!("not CMYK: {c:?}") };
        assert_eq!(k, 0.25);
        // Full ink in one channel and none in another, as the color before it.
        assert!(near(f64::from(c.max(m).max(y)), 1.0, 1e-4) && near(f64::from(c.min(m).min(y)), 0.0, 1e-4), "{c} {m} {y}");
    }
    // An RGB color keeps its saturation and brightness in its own values.
    let rgb = fill_colors(&stroke_pieces(&doc, &jittered(Color::rgb(0.8, 0.2, 0.4), Colorization::None, 90.0), &path, &stroke(1.0)));
    for c in &rgb {
        let Color::Rgb { r, g, b } = *c else { panic!("not RGB: {c:?}") };
        assert!(near(f64::from(r.max(g).max(b)), 0.8, 1e-4) && near(f64::from(r.min(g).min(b)), 0.2, 1e-4), "{c:?}");
    }
    // A Lab color keeps its lightness and chroma.
    let lab = fill_colors(&stroke_pieces(&doc, &jittered(Color::lab(50.0, 40.0, 30.0), Colorization::None, 90.0), &path, &stroke(1.0)));
    assert!(lab.iter().any(|c| *c != Color::lab(50.0, 40.0, 30.0)), "{lab:?}");
    for c in &lab {
        let Color::Lab { l, a, b } = *c else { panic!("not Lab: {c:?}") };
        assert!(l == 50.0 && near(f64::from(a.hypot(b)), 50.0, 1e-3), "{c:?}");
    }
}

/// Hue jitter turns type's characters, the colors Tints and Shades and Hue Shift give, and a color
/// linked to a swatch (which loses the link); a pattern paint stays.
#[test]
fn hue_jitter_turns_type_every_colorization_and_linked_colors() {
    let doc = Document::new(1.0, 1.0);
    let path = line(0.0, 0.0, 200.0, 0.0);
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let typed = |hue_jitter| Brush {
        name: "s".into(),
        kind: BrushKind::Scatter(Scatter { art: type_art(red.clone(), red.clone()), hue_jitter, ..Default::default() }),
    };
    let still = run_paints(&stroke_pieces(&doc, &typed(0.0), &path, &stroke(1.0)));
    let turned = run_paints(&stroke_pieces(&doc, &typed(90.0), &path, &stroke(1.0)));
    assert!(!still.is_empty() && still.iter().all(|p| *p == (red.clone(), red.clone())), "{still:?}");
    assert_eq!(turned.len(), still.len());
    assert!(turned.iter().any(|p| *p != (red.clone(), red.clone())), "the characters turn: {turned:?}");
    assert!(turned.iter().all(|(f, s)| f == s), "a copy's character fill and stroke turn by the same amount: {turned:?}");
    // Tints and Shades and Hue Shift: the colors they give turn.
    let blue = StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 1.0);
    for colorization in [Colorization::TintsAndShades, Colorization::HueShift { key: Color::rgb(1.0, 0.0, 0.0) }] {
        let art = Color::rgb(1.0, 0.0, 0.0);
        let still = fill_colors(&stroke_pieces(&doc, &jittered(art, colorization, 0.0), &path, &blue));
        let turned = fill_colors(&stroke_pieces(&doc, &jittered(art, colorization, 45.0), &path, &blue));
        assert_eq!(turned.len(), still.len());
        assert_ne!(turned, still, "{colorization:?}");
        for (t, s) in turned.iter().zip(&still) {
            assert!(hue_gap(t.to_hsb()[0], s.to_hsb()[0]) <= 45.01, "{colorization:?}: {t:?} from {s:?}");
        }
    }
    // A color linked to a swatch turns and loses the link; a pattern paint stays.
    let linked = Paint::Solid { color: Color::rgb(1.0, 0.0, 0.0), swatch: Some("Red".into()), tint: 1.0 };
    let pattern = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
    let mut art = rect_art(10.0, 4.0);
    art.appearance.set_fill(linked.clone());
    art.appearance.set_stroke(pattern.clone());
    let b = |hue_jitter| Brush { name: "s".into(), kind: BrushKind::Scatter(Scatter { art: art.clone(), hue_jitter, ..Default::default() }) };
    let still = stroke_pieces(&doc, &b(0.0), &path, &stroke(1.0));
    let turned = stroke_pieces(&doc, &b(90.0), &path, &stroke(1.0));
    assert!(!still.is_empty() && still.iter().all(|n| n.appearance.fill_paint() == linked));
    assert_eq!(turned.len(), still.len());
    for n in &turned {
        assert!(matches!(n.appearance.fill_paint(), Paint::Solid { swatch: None, .. }), "{:?}", n.appearance.fill_paint());
        assert_eq!(n.appearance.stroke().map(|s| &s.paint), Some(&pattern));
    }
}

/// A stroke's own hue, saturation and brightness jitter replace the brush's, as its other scatter
/// settings do, and are kept within their ranges.
#[test]
fn a_strokes_own_jitter_replaces_the_brushs() {
    let doc = Document::new(1.0, 1.0);
    let path = line(0.0, 0.0, 200.0, 0.0);
    let pink = Color::rgb(0.8, 0.4, 0.4);
    let b = sat_jittered(pink, Colorization::None, 0.0, 0.0);
    let own =
        stroke_pieces(&doc, &b, &path, &with_options(serde_json::json!({"hue_jitter": 30.0, "saturation_jitter": 40.0, "brightness_jitter": 20.0})));
    let brushed = stroke_pieces(&doc, &bri_jittered(sat_jittered(pink, Colorization::None, 30.0, 40.0), 20.0), &path, &stroke(1.0));
    assert_eq!(fill_colors(&own), fill_colors(&brushed));
    assert!(fill_colors(&own).iter().any(|c| *c != pink));
    // The brightness is part of what the stroke's own options give.
    let without = stroke_pieces(&doc, &sat_jittered(pink, Colorization::None, 30.0, 40.0), &path, &stroke(1.0));
    assert_ne!(fill_colors(&own), fill_colors(&without));
    for (key, given, kept) in [("saturation_jitter", 500.0, 100.0), ("brightness_jitter", 500.0, 100.0)] {
        let options = serde_json::Map::from_iter([(key.to_string(), serde_json::json!(given))]);
        assert_eq!(b.stroke_options_that_differ(&options).unwrap(), serde_json::Map::from_iter([(key.to_string(), serde_json::json!(kept))]));
    }
    // A stroke that sets 0 on a jittered brush draws the art's own color.
    let still =
        stroke_pieces(&doc, &sat_jittered(pink, Colorization::None, 0.0, 40.0), &path, &with_options(serde_json::json!({"saturation_jitter": 0.0})));
    assert!(!still.is_empty() && fill_colors(&still).iter().all(|c| *c == pink));
}

/// A scatter brush of rectangles filled `fill`, with `colorization`, `hue_jitter` and
/// `saturation_jitter`.
fn sat_jittered(fill: Color, colorization: Colorization, hue_jitter: f64, saturation_jitter: f64) -> Brush {
    let mut b = jittered(fill, colorization, hue_jitter);
    if let BrushKind::Scatter(s) = &mut b.kind {
        s.saturation_jitter = saturation_jitter;
    }
    b
}

/// The HSB of an RGB color's own values.
fn rgb_hsb(c: &Color) -> [f32; 3] {
    let Color::Rgb { r, g, b } = *c else { panic!("not RGB: {c:?}") };
    vectorcraft_color::rgb_to_hsb([r, g, b])
}

#[test]
fn saturation_jitter_moves_each_copy_the_same_every_time() {
    let doc = Document::new(1.0, 1.0);
    let path = line(0.0, 0.0, 200.0, 0.0);
    // A red at 50% saturation and 80% brightness.
    let pink = Color::rgb(0.8, 0.4, 0.4);
    let b = sat_jittered(pink, Colorization::None, 0.0, 40.0);
    let out = stroke_pieces(&doc, &b, &path, &stroke(1.0));
    assert_eq!(out.len(), 20);
    assert_eq!(stroke_pieces(&doc, &b, &path, &stroke(1.0)), out, "the same stroke draws the same colors");
    let colors = fill_colors(&out);
    let hsb: Vec<[f32; 3]> = colors.iter().map(rgb_hsb).collect();
    // Each copy's saturation is within 40 points of 50%; its hue and brightness stay.
    assert!(hsb.iter().all(|[h, s, v]| hue_gap(*h, 0.0) < 1e-3 && (s - 0.5).abs() <= 0.4001 && near(f64::from(*v), 0.8, 1e-4)), "{hsb:?}");
    assert!(hsb.iter().any(|[_, s, _]| *s > 0.55) && hsb.iter().any(|[_, s, _]| *s < 0.45), "the copies move both ways: {hsb:?}");
    let distinct: std::collections::HashSet<String> = colors.iter().map(Color::to_hex).collect();
    assert!(distinct.len() > 10, "each copy moves by its own amount: {distinct:?}");
    // The copies stay where they were, at their size and angle.
    let plain = stroke_pieces(&doc, &sat_jittered(pink, Colorization::None, 0.0, 0.0), &path, &stroke(1.0));
    let boxes = |o: &[Node]| o.iter().map(|n| n.geometric_bounds().unwrap()).collect::<Vec<_>>();
    assert_eq!(boxes(&out), boxes(&plain));
    // Another path draws other amounts.
    let other = fill_colors(&stroke_pieces(&doc, &b, &line(0.0, 10.0, 200.0, 10.0), &stroke(1.0)));
    assert_ne!(other, colors);
    // At 100 the copies reach gray or full saturation and go no further.
    let full: Vec<f32> = fill_colors(&stroke_pieces(&doc, &sat_jittered(pink, Colorization::None, 0.0, 100.0), &path, &stroke(1.0)))
        .iter()
        .map(|c| rgb_hsb(c)[1])
        .collect();
    assert!(full.iter().all(|s| (0.0..=1.0).contains(s)), "{full:?}");
    assert!(full.iter().any(|s| *s < 1e-6) && full.iter().any(|s| *s > 1.0 - 1e-6), "{full:?}");
    // Saturation jitter leaves the hue jitter's amounts as they were.
    let red = Color::rgb(1.0, 0.0, 0.0);
    let hue_only = fill_colors(&stroke_pieces(&doc, &sat_jittered(red, Colorization::None, 90.0, 0.0), &path, &stroke(1.0)));
    let both = fill_colors(&stroke_pieces(&doc, &sat_jittered(red, Colorization::None, 90.0, 50.0), &path, &stroke(1.0)));
    assert_eq!(both.len(), hue_only.len());
    assert_ne!(both, hue_only);
    for (b, h) in both.iter().zip(&hue_only) {
        assert!(hue_gap(rgb_hsb(b)[0], rgb_hsb(h)[0]) < 0.01, "{b:?} from {h:?}");
    }
}

#[test]
fn saturation_jitter_of_zero_changes_nothing() {
    let pink = Color::rgb(0.8, 0.4, 0.4);
    let out = stroke_pieces(&Document::new(1.0, 1.0), &sat_jittered(pink, Colorization::None, 0.0, 0.0), &line(0.0, 0.0, 200.0, 0.0), &stroke(1.0));
    let colors = fill_colors(&out);
    assert_eq!(colors.len(), 20);
    assert!(colors.iter().all(|c| *c == pink));
    // A brush without saturation jitter is saved as before, and one saved before reads as 0.
    let v = serde_json::to_value(sat_jittered(pink, Colorization::None, 0.0, 0.0)).unwrap();
    assert!(v.get("saturation_jitter").is_none(), "{v}");
    let mut old = serde_json::to_value(sat_jittered(pink, Colorization::None, 0.0, 25.0)).unwrap();
    assert_eq!(old.as_object_mut().unwrap().remove("saturation_jitter"), Some(serde_json::json!(25.0)));
    let BrushKind::Scatter(s) = Brush::from_json(old).unwrap().kind else { panic!("not a scatter brush") };
    assert_eq!(s.saturation_jitter, 0.0, "a brush saved without the key reads as 0");
    let mut with = v.clone();
    with["saturation_jitter"] = serde_json::json!(25.0);
    let BrushKind::Scatter(s) = Brush::from_json(with).unwrap().kind else { panic!("not a scatter brush") };
    assert_eq!(s.saturation_jitter, 25.0);
    // Values outside 0..100 are clamped.
    for (given, kept) in [(250.0, 100.0), (-5.0, 0.0)] {
        let mut v = v.clone();
        v["saturation_jitter"] = serde_json::json!(given);
        let BrushKind::Scatter(s) = Brush::from_json(v).unwrap().kind else { panic!("not a scatter brush") };
        assert_eq!(s.saturation_jitter, kept, "{given}");
    }
}

#[test]
fn saturation_jitter_moves_after_the_colorization_in_each_model() {
    let doc = Document::new(1.0, 1.0);
    let path = line(0.0, 0.0, 200.0, 0.0);
    // Tints: black art takes the blue stroke color, whose saturation then moves.
    let blue = StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 1.0);
    let hsb: Vec<[f32; 3]> =
        fill_colors(&stroke_pieces(&doc, &sat_jittered(Color::BLACK, Colorization::Tints, 0.0, 30.0), &path, &blue)).iter().map(rgb_hsb).collect();
    assert!(!hsb.is_empty() && hsb.iter().all(|[h, s, _]| hue_gap(*h, 240.0) < 1e-3 && *s >= 0.6999), "{hsb:?}");
    assert!(hsb.iter().any(|[_, s, _]| *s < 0.97), "{hsb:?}");
    // Black, white and grays have no saturation to move, in every model.
    for key in
        [Color::rgb(0.5, 0.5, 0.5), Color::cmyk(0.0, 0.0, 0.0, 1.0), Color::cmyk(0.0, 0.0, 0.0, 0.5), Color::gray(0.4), Color::lab(60.0, 0.0, 0.0)]
    {
        let key = StrokeLayer::new(Paint::solid(key), 1.0);
        let moved = stroke_pieces(&doc, &sat_jittered(Color::BLACK, Colorization::Tints, 0.0, 100.0), &path, &key);
        let still = stroke_pieces(&doc, &sat_jittered(Color::BLACK, Colorization::Tints, 0.0, 0.0), &path, &key);
        assert_eq!(fill_colors(&moved), fill_colors(&still), "{key:?}");
    }
    // A process color stays a process color with its K kept, moved over its C, M and Y.
    let cmyk = fill_colors(&stroke_pieces(&doc, &sat_jittered(Color::cmyk(0.0, 0.6, 0.6, 0.25), Colorization::None, 0.0, 30.0), &path, &stroke(1.0)));
    assert!(cmyk.iter().any(|c| *c != Color::cmyk(0.0, 0.6, 0.6, 0.25)), "{cmyk:?}");
    for c in &cmyk {
        let Color::Cmyk { c, m, y, k } = *c else { panic!("not CMYK: {c:?}") };
        // No cyan, as before, and magenta equal to yellow: the hue stays; the ink is within 30 points.
        assert!(k == 0.25 && near(f64::from(c), 0.0, 1e-5) && near(f64::from(m), f64::from(y), 1e-5), "{c} {m} {y} {k}");
        assert!((m - 0.6).abs() <= 0.3001, "{m}");
    }
    // A Lab color keeps its lightness and hue angle; its chroma moves within 20 of its 50.
    let lab = fill_colors(&stroke_pieces(&doc, &sat_jittered(Color::lab(50.0, 40.0, 30.0), Colorization::None, 0.0, 20.0), &path, &stroke(1.0)));
    assert!(lab.iter().any(|c| *c != Color::lab(50.0, 40.0, 30.0)), "{lab:?}");
    for c in &lab {
        let Color::Lab { l, a, b } = *c else { panic!("not Lab: {c:?}") };
        let chroma = f64::from(a.hypot(b));
        assert!(l == 50.0 && (chroma - 50.0).abs() <= 20.001 && near(f64::from(b.atan2(a)), 30f64.atan2(40.0), 1e-4), "{c:?}");
    }
    // A chroma that grows stops where a and b reach their largest.
    let vivid = fill_colors(&stroke_pieces(&doc, &sat_jittered(Color::lab(50.0, 120.0, 0.0), Colorization::None, 0.0, 100.0), &path, &stroke(1.0)));
    assert!(vivid.iter().all(|c| matches!(*c, Color::Lab { a, b, .. } if (0.0..=127.0001).contains(&a) && b.abs() < 1e-4)), "{vivid:?}");
    assert!(vivid.iter().any(|c| matches!(*c, Color::Lab { a, .. } if a > 126.999)), "{vivid:?}");
}

/// Saturation jitter moves type's characters and a color linked to a swatch (which loses the
/// link); a pattern paint stays.
#[test]
fn saturation_jitter_moves_type_and_linked_colors() {
    let doc = Document::new(1.0, 1.0);
    let path = line(0.0, 0.0, 200.0, 0.0);
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let typed = |saturation_jitter| Brush {
        name: "s".into(),
        kind: BrushKind::Scatter(Scatter { art: type_art(red.clone(), red.clone()), saturation_jitter, ..Default::default() }),
    };
    let still = run_paints(&stroke_pieces(&doc, &typed(0.0), &path, &stroke(1.0)));
    let moved = run_paints(&stroke_pieces(&doc, &typed(60.0), &path, &stroke(1.0)));
    assert!(!still.is_empty() && still.iter().all(|p| *p == (red.clone(), red.clone())), "{still:?}");
    assert_eq!(moved.len(), still.len());
    assert!(moved.iter().any(|p| *p != (red.clone(), red.clone())), "the characters move: {moved:?}");
    assert!(moved.iter().all(|(f, s)| f == s), "a copy's character fill and stroke move by the same amount: {moved:?}");
    let linked = Paint::Solid { color: Color::rgb(0.8, 0.4, 0.4), swatch: Some("Rose".into()), tint: 1.0 };
    let pattern = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
    let mut art = rect_art(10.0, 4.0);
    art.appearance.set_fill(linked.clone());
    art.appearance.set_stroke(pattern.clone());
    let b = |saturation_jitter| Brush {
        name: "s".into(),
        kind: BrushKind::Scatter(Scatter { art: art.clone(), saturation_jitter, ..Default::default() }),
    };
    let moved = stroke_pieces(&doc, &b(50.0), &path, &stroke(1.0));
    assert!(!moved.is_empty());
    assert!(moved.iter().any(|n| n.appearance.fill_paint().color() != Some(Color::rgb(0.8, 0.4, 0.4))), "the linked color moves");
    for n in &moved {
        assert!(matches!(n.appearance.fill_paint(), Paint::Solid { swatch: None, .. }), "{:?}", n.appearance.fill_paint());
        assert_eq!(n.appearance.stroke().map(|s| &s.paint), Some(&pattern));
    }
}

/// `b` (a scatter brush) with `brightness_jitter`.
fn bri_jittered(mut b: Brush, brightness_jitter: f64) -> Brush {
    if let BrushKind::Scatter(s) = &mut b.kind {
        s.brightness_jitter = brightness_jitter;
    }
    b
}

#[test]
fn brightness_jitter_moves_each_copy_the_same_every_time() {
    let doc = Document::new(1.0, 1.0);
    let path = line(0.0, 0.0, 200.0, 0.0);
    // A red at 50% saturation and 80% brightness.
    let pink = Color::rgb(0.8, 0.4, 0.4);
    let b = bri_jittered(sat_jittered(pink, Colorization::None, 0.0, 0.0), 15.0);
    let out = stroke_pieces(&doc, &b, &path, &stroke(1.0));
    assert_eq!(out.len(), 20);
    assert_eq!(stroke_pieces(&doc, &b, &path, &stroke(1.0)), out, "the same stroke draws the same colors");
    let colors = fill_colors(&out);
    let hsb: Vec<[f32; 3]> = colors.iter().map(rgb_hsb).collect();
    // Each copy's brightness is within 15 points of 80%; its hue and saturation stay.
    assert!(hsb.iter().all(|[h, s, v]| hue_gap(*h, 0.0) < 1e-3 && near(f64::from(*s), 0.5, 1e-4) && (v - 0.8).abs() <= 0.1501), "{hsb:?}");
    assert!(hsb.iter().any(|[_, _, v]| *v > 0.85) && hsb.iter().any(|[_, _, v]| *v < 0.75), "the copies move both ways: {hsb:?}");
    let distinct: std::collections::HashSet<String> = colors.iter().map(Color::to_hex).collect();
    assert!(distinct.len() > 10, "each copy moves by its own amount: {distinct:?}");
    // The copies stay where they were, at their size and angle.
    let plain = stroke_pieces(&doc, &sat_jittered(pink, Colorization::None, 0.0, 0.0), &path, &stroke(1.0));
    let boxes = |o: &[Node]| o.iter().map(|n| n.geometric_bounds().unwrap()).collect::<Vec<_>>();
    assert_eq!(boxes(&out), boxes(&plain));
    // Another path draws other amounts.
    let other = fill_colors(&stroke_pieces(&doc, &b, &line(0.0, 10.0, 200.0, 10.0), &stroke(1.0)));
    assert_ne!(other, colors);
    // At 100 the copies reach black or full brightness and go no further.
    let full: Vec<f32> =
        fill_colors(&stroke_pieces(&doc, &bri_jittered(sat_jittered(pink, Colorization::None, 0.0, 0.0), 100.0), &path, &stroke(1.0)))
            .iter()
            .map(|c| rgb_hsb(c)[2])
            .collect();
    assert!(full.iter().all(|v| (0.0..=1.0).contains(v)), "{full:?}");
    assert!(full.iter().any(|v| *v < 1e-6) && full.iter().any(|v| *v > 1.0 - 1e-6), "{full:?}");
    // Brightness jitter leaves the hue and saturation jitter's amounts as they were.
    let red = Color::rgb(1.0, 0.0, 0.0);
    let hue_sat = fill_colors(&stroke_pieces(&doc, &sat_jittered(red, Colorization::None, 90.0, 50.0), &path, &stroke(1.0)));
    let all = fill_colors(&stroke_pieces(&doc, &bri_jittered(sat_jittered(red, Colorization::None, 90.0, 50.0), 30.0), &path, &stroke(1.0)));
    assert_eq!(all.len(), hue_sat.len());
    assert_ne!(all, hue_sat);
    for (a, h) in all.iter().zip(&hue_sat) {
        let ([ha, sa, _], [hh, sh, _]) = (rgb_hsb(a), rgb_hsb(h));
        assert!(hue_gap(ha, hh) < 0.01 && (sa - sh).abs() < 1e-4, "{a:?} from {h:?}");
    }
}

#[test]
fn brightness_jitter_of_zero_changes_nothing() {
    let pink = Color::rgb(0.8, 0.4, 0.4);
    let plain = sat_jittered(pink, Colorization::None, 0.0, 0.0);
    let out = stroke_pieces(&Document::new(1.0, 1.0), &bri_jittered(plain.clone(), 0.0), &line(0.0, 0.0, 200.0, 0.0), &stroke(1.0));
    let colors = fill_colors(&out);
    assert_eq!(colors.len(), 20);
    assert!(colors.iter().all(|c| *c == pink));
    // A brush without brightness jitter is saved as before, and one saved before reads as 0.
    let v = serde_json::to_value(&plain).unwrap();
    assert!(v.get("brightness_jitter").is_none(), "{v}");
    let mut old = serde_json::to_value(bri_jittered(plain.clone(), 25.0)).unwrap();
    assert_eq!(old.as_object_mut().unwrap().remove("brightness_jitter"), Some(serde_json::json!(25.0)));
    let BrushKind::Scatter(s) = Brush::from_json(old).unwrap().kind else { panic!("not a scatter brush") };
    assert_eq!(s.brightness_jitter, 0.0, "a brush saved without the key reads as 0");
    let mut with = v.clone();
    with["brightness_jitter"] = serde_json::json!(25.0);
    let BrushKind::Scatter(s) = Brush::from_json(with).unwrap().kind else { panic!("not a scatter brush") };
    assert_eq!(s.brightness_jitter, 25.0);
    // Values outside 0..100 are clamped.
    for (given, kept) in [(250.0, 100.0), (-5.0, 0.0)] {
        let mut v = v.clone();
        v["brightness_jitter"] = serde_json::json!(given);
        let BrushKind::Scatter(s) = Brush::from_json(v).unwrap().kind else { panic!("not a scatter brush") };
        assert_eq!(s.brightness_jitter, kept, "{given}");
    }
}

#[test]
fn brightness_jitter_moves_after_the_colorization_in_each_model() {
    let doc = Document::new(1.0, 1.0);
    let path = line(0.0, 0.0, 200.0, 0.0);
    let jittered_fills = |art: Color, colorization: Colorization, amount: f64, key: &StrokeLayer| {
        fill_colors(&stroke_pieces(&doc, &bri_jittered(sat_jittered(art, colorization, 0.0, 0.0), amount), &path, key))
    };
    // Tints: black art takes the blue stroke color, whose brightness then moves.
    let blue = StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 1.0);
    let hsb: Vec<[f32; 3]> = jittered_fills(Color::BLACK, Colorization::Tints, 30.0, &blue).iter().map(rgb_hsb).collect();
    assert!(!hsb.is_empty() && hsb.iter().all(|[h, s, v]| hue_gap(*h, 240.0) < 1e-3 && near(f64::from(*s), 1.0, 1e-4) && *v >= 0.6999), "{hsb:?}");
    assert!(hsb.iter().any(|[_, _, v]| *v < 0.97), "{hsb:?}");
    // White, black and grays move too, and stay neutral. RGB white gets darker.
    let white: Vec<[f32; 3]> = jittered_fills(Color::WHITE, Colorization::None, 30.0, &stroke(1.0)).iter().map(rgb_hsb).collect();
    assert!(white.iter().all(|[_, s, v]| *s == 0.0 && *v >= 0.6999) && white.iter().any(|[_, _, v]| *v < 0.95), "{white:?}");
    // A gray's ink moves within 20 points of its 40%.
    let gray = StrokeLayer::new(Paint::solid(Color::gray(0.4)), 1.0);
    let grays = jittered_fills(Color::BLACK, Colorization::Tints, 20.0, &gray);
    assert!(grays.iter().all(|c| matches!(*c, Color::Gray { k } if (k - 0.4).abs() <= 0.2001)), "{grays:?}");
    assert!(grays.iter().any(|c| *c != Color::gray(0.4)), "{grays:?}");
    // Black ink alone stays black ink alone, lighter by its K.
    let k_only = jittered_fills(Color::cmyk(0.0, 0.0, 0.0, 1.0), Colorization::None, 30.0, &stroke(1.0));
    assert!(k_only.iter().all(|c| matches!(*c, Color::Cmyk { c, m, y, k } if c == 0.0 && m == 0.0 && y == 0.0 && k >= 0.6999)), "{k_only:?}");
    assert!(k_only.iter().any(|c| matches!(*c, Color::Cmyk { k, .. } if k < 0.97)), "{k_only:?}");
    // A process color with room in its K moves by its K and keeps its C, M and Y.
    let cmyk = jittered_fills(Color::cmyk(0.0, 0.6, 0.6, 0.25), Colorization::None, 20.0, &stroke(1.0));
    assert!(cmyk.iter().any(|c| *c != Color::cmyk(0.0, 0.6, 0.6, 0.25)), "{cmyk:?}");
    for c in &cmyk {
        let Color::Cmyk { c, m, y, k } = *c else { panic!("not CMYK: {c:?}") };
        assert!(c == 0.0 && m == 0.6 && y == 0.6 && (k - 0.25).abs() <= 0.2001, "{c} {m} {y} {k}");
    }
    // One brighter than its C, M and Y show with no K loses its K and takes less ink, its hue and
    // saturation kept (full magenta and yellow, cyan the brightness).
    let deep = jittered_fills(Color::cmyk(0.4, 1.0, 1.0, 0.0), Colorization::None, 30.0, &stroke(1.0));
    let mut ways = (false, false);
    for c in &deep {
        let Color::Cmyk { c, m, y, k } = *c else { panic!("not CMYK: {c:?}") };
        assert!(near(f64::from(m), 1.0, 1e-5) && near(f64::from(y), 1.0, 1e-5), "{c} {m} {y} {k}");
        if k > 0.0 {
            assert!(c == 0.4 && k <= 0.5001, "darker: {c} {k}");
            ways.0 = true;
        } else {
            assert!((0.0999..=0.4).contains(&c), "brighter: {c}");
            ways.1 |= c < 0.4;
        }
    }
    assert!(ways.0 && ways.1, "the copies move both ways: {deep:?}");
    // A Lab color keeps its a and b; its lightness moves within 20 of its 50.
    let lab = jittered_fills(Color::lab(50.0, 40.0, 30.0), Colorization::None, 20.0, &stroke(1.0));
    assert!(lab.iter().any(|c| *c != Color::lab(50.0, 40.0, 30.0)), "{lab:?}");
    assert!(lab.iter().all(|c| matches!(*c, Color::Lab { l, a, b } if a == 40.0 && b == 30.0 && (l - 50.0).abs() <= 20.001)), "{lab:?}");
}

/// A swatch-linked color already at the end a copy's saturation or brightness moves toward stays as
/// it is and keeps its link; the copies that move it lose the link.
#[test]
fn jitter_at_a_limit_keeps_the_swatch_link() {
    let doc = Document::new(1.0, 1.0);
    let path = line(0.0, 0.0, 200.0, 0.0);
    // Full red (full saturation and brightness), full magenta and yellow ink, and a Lab red whose a
    // is at its largest: saturation that grows and brightness that grows leave them as they are.
    for (color, saturation_jitter, brightness_jitter) in [
        (Color::rgb(1.0, 0.0, 0.0), 50.0, 0.0),
        (Color::cmyk(0.0, 1.0, 1.0, 0.0), 50.0, 0.0),
        (Color::lab(50.0, 127.0, 0.0), 50.0, 0.0),
        (Color::rgb(1.0, 0.0, 0.0), 0.0, 50.0),
        (Color::lab(100.0, 20.0, 10.0), 0.0, 50.0),
    ] {
        let linked = Paint::Solid { color, swatch: Some("Spot".into()), tint: 1.0 };
        let mut art = rect_art(10.0, 4.0);
        art.appearance.set_fill(linked.clone());
        let mut s = Scatter { art, saturation_jitter, ..Default::default() };
        s.brightness_jitter = brightness_jitter;
        let out = stroke_pieces(&doc, &Brush { name: "s".into(), kind: BrushKind::Scatter(s) }, &path, &stroke(1.0));
        let (mut kept, mut moved) = (0, 0);
        for n in &out {
            match n.appearance.fill_paint() {
                p if p == linked => kept += 1,
                Paint::Solid { color: c, swatch: None, .. } if c != color => moved += 1,
                p => panic!("{color:?}: {p:?}"),
            }
        }
        assert!(kept > 0 && moved > 0, "{color:?}: {kept} kept, {moved} moved");
    }
}

/// A hue or saturation jitter too small to move a Lab color's components gives each copy the color
/// it had, and the copies keep the swatch link.
#[test]
fn jitter_too_small_to_change_a_color_keeps_the_swatch_link() {
    let linked = Paint::Solid { color: Color::lab(50.0, 64.0, 0.0), swatch: Some("Spot".into()), tint: 1.0 };
    // 1e-50 degrees turns a and b by less than an f32 holds; 1e-6 points scales the chroma by
    // 1 + 1.6e-8, which rounds back to the same f32 components.
    type Jitter = fn(&mut [Node], f64, u64);
    let jitters: [(&str, Jitter, f64); 2] = [("hue", crate::colorize::jitter_hues, 1e-50), ("saturation", crate::colorize::jitter_saturations, 1e-6)];
    for (name, jitter, amount) in jitters {
        let mut copies: Vec<Node> = (0..8)
            .map(|_| {
                let mut art = rect_art(10.0, 4.0);
                art.appearance.set_fill(linked.clone());
                art
            })
            .collect();
        jitter(&mut copies, amount, 7);
        for n in &copies {
            assert_eq!(n.appearance.fill_paint(), linked, "{name}");
        }
    }
}

/// An instance whose fill has an opacity of 0 does not stain its symbol's art, so the art keeps its
/// swatch links.
#[test]
fn a_fill_with_no_opacity_leaves_the_symbol_art_linked() {
    let spot = Paint::Solid { color: Color::cmyk(1.0, 0.7, 0.0, 0.4), swatch: Some("Spot".into()), tint: 1.0 };
    let art = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(spot.clone(), Paint::None, 0.0));
    let mut inst = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY });
    inst.appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0).into();
    if let Some(f) = inst.appearance.fill_mut() {
        f.opacity = 0.0;
    }
    assert_eq!(stain(&inst), None);
    assert_eq!(instance_art(&art, &inst).appearance.fill_paint(), spot);
    // Any opacity above 0 still stains.
    if let Some(f) = inst.appearance.fill_mut() {
        f.opacity = 0.01;
    }
    assert_ne!(instance_art(&art, &inst).appearance.fill_paint(), spot);
}

#[test]
fn library_defaults_store_and_find() {
    let mut d = Document::new(100.0, 100.0);
    let lib = library(&d);
    assert!(lib.len() >= 10);
    for kind in ["calligraphic", "scatter", "art", "pattern", "bristle"] {
        assert!(lib.iter().any(|b| b.kind.type_id() == kind), "{kind}");
    }
    assert!(find(&d, "Chain").is_some());
    let mut lib = lib;
    lib.retain(|b| b.name != "Chain");
    store(&mut d, &lib);
    assert!(find(&d, "Chain").is_none());
    assert_eq!(library(&d).len(), lib.len());
    assert_eq!(unique_name(&d, &lib, "Arrow"), "Arrow 2");
}

/// A stored library that repeats a name reads with the first brush of that name as stored and each
/// later one numbered, past every name the library already has; strokes of the name keep drawing
/// the first brush.
#[test]
fn repeated_brush_names_are_numbered_when_read() {
    let mut d = Document::new(100.0, 100.0);
    let named = |name: &str, size: f64| Brush { name: name.into(), ..calli(0.0, 100.0, size) };
    store(&mut d, &[named("Nib", 1.0), named("Nib 2", 2.0), named("Nib", 3.0), named("Other", 4.0), named("Nib", 5.0), named("Nib 2", 6.0)]);
    let lib = library(&d);
    let names: Vec<&str> = lib.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["Nib", "Nib 2", "Nib 3", "Other", "Nib 4", "Nib 2 2"]);
    let size = |b: &Brush| if let BrushKind::Calligraphic(c) = &b.kind { c.size } else { 0.0 };
    assert_eq!(lib.iter().map(size).collect::<Vec<_>>(), [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    assert_eq!(find(&d, "Nib").map(|b| size(&b)), Some(1.0));
    assert_eq!(find(&d, "Nib 3").map(|b| size(&b)), Some(3.0));
    // Reading again gives the same names, and the numbered library stored again reads as stored.
    assert_eq!(library(&d), lib);
    store(&mut d, &lib);
    assert_eq!(library(&d), lib);
    // Many brushes of one name take the numbers in order, past the numbered names the file has.
    let many: Vec<Brush> = (0..5000).map(|i| named(if i == 1 { "Nib 3" } else { "Nib" }, 1.0)).collect();
    store(&mut d, &many);
    let names: Vec<String> = library(&d).into_iter().map(|b| b.name).collect();
    assert_eq!(names[..5], ["Nib", "Nib 3", "Nib 2", "Nib 4", "Nib 5"]);
    assert_eq!(names.last().map(String::as_str), Some("Nib 5000"));
    assert_eq!(names.iter().collect::<std::collections::HashSet<_>>().len(), names.len());
}

/// Art of `w`×`h` points holding a linked image: a group of [`rect_art`] and the image, both with id 0.
fn linked_art(w: f64, h: f64) -> Node {
    let image = Node::new(
        NodeId(0),
        NodeKind::Image(Box::new(vectorcraft_doc::ImageObject {
            key: "k".into(),
            width: 4,
            height: 4,
            xf: Affine::IDENTITY,
            link: Some(vectorcraft_doc::LinkInfo::new("/art/a.png")),
            placement: Default::default(),
            pixels: None,
        })),
    );
    Node::group(NodeId(0), vec![std::sync::Arc::new(rect_art(w, h)), std::sync::Arc::new(image)])
}

/// The art of the stored brushes that holds images mounts on the document as stored art, each tile
/// with the brush, its place in the library and the tile as owner, its objects with ids of their
/// own; writing it back changes only the entries whose art changed, and leaves an entry that does
/// not read as a brush, a brush without art and a brush whose art holds no image as they were stored.
#[test]
fn stored_brush_art_mounts_and_writes_back_only_what_changed() {
    use stored_art::StoredArt;
    let mut d = Document::new(100.0, 100.0);
    let layer_object = d.layers[0].id;
    let mut side = linked_art(10.0, 4.0);
    side.id = layer_object;
    let pattern =
        Brush { name: "Frame".into(), kind: BrushKind::Pattern(PatternBrush { side, start: Some(linked_art(4.0, 4.0)), ..Default::default() }) };
    let scatter = Brush {
        name: "Dots".into(),
        kind: BrushKind::Scatter(Scatter { art: linked_art(2.0, 2.0), colorization: Colorization::None, ..Default::default() }),
    };
    // Written as a file holds it, without the ids `store` gives.
    let lib = [calli(0.0, 100.0, 3.0), pattern, scatter, art_brush(rect_art(10.0, 4.0), ArtScale::Stretch)];
    d.unknown.insert(DOC_KEY.into(), serde_json::to_value(lib).unwrap());
    let odd = serde_json::json!({ "name": "Odd", "type": "unknown" });
    if let Some(list) = d.unknown.get_mut(DOC_KEY).and_then(serde_json::Value::as_array_mut) {
        list.insert(1, odd.clone());
    }
    let stored = d.unknown[DOC_KEY].clone();
    let mut art = StoredArt::read(&d);
    art.mount(&mut d);
    let owners: Vec<&serde_json::Value> = d.mounted_art.iter().map(|(_, o)| o).collect();
    assert_eq!(
        owners,
        [
            &serde_json::json!({ "kind": "brush", "name": "Frame", "index": 1, "tile": "side" }),
            &serde_json::json!({ "kind": "brush", "name": "Frame", "index": 1, "tile": "start" }),
            &serde_json::json!({ "kind": "brush", "name": "Dots", "index": 2 }),
        ]
    );
    let ids: Vec<NodeId> = d.mounted_art.iter().map(|(n, _)| n.id).collect();
    let mut all = vec![];
    d.visit_stored(|n, _| all.push(n.id));
    assert!(all.iter().all(|id| id.0 != 0) && !all[1..].contains(&layer_object), "{all:?}");
    assert_eq!(all.iter().collect::<std::collections::HashSet<_>>().len(), all.len(), "{all:?}");
    // The scatter brush's art changes; the pattern brush's tiles keep the ids mounting gave them.
    d.stored_node_mut(ids[2]).unwrap().name = Some("changed".into());
    art.write_back(&mut d);
    assert!(d.mounted_art.is_empty());
    let now = d.unknown[DOC_KEY].as_array().unwrap();
    assert_eq!(now.len(), 5);
    assert_eq!((&now[0], &now[1], &now[4]), (&stored[0], &odd, &stored[4]), "the entries without images stay as stored");
    assert_ne!(now[2], stored[2], "the pattern brush keeps the ids its art was given");
    let lib = library(&d);
    let Some(BrushKind::Pattern(p)) = lib.iter().find(|b| b.name == "Frame").map(|b| &b.kind) else { panic!("no pattern brush") };
    assert_eq!((p.side.id, p.start.as_ref().map(|n| n.id)), (ids[0], Some(ids[1])));
    assert_eq!(find(&d, "Dots").unwrap().art()[0].name.as_deref(), Some("changed"));
    // Mounting again gives the same ids and changes nothing, so writing back leaves the library as it is.
    let again = d.unknown[DOC_KEY].clone();
    let mut art = StoredArt::read(&d);
    art.mount(&mut d);
    assert_eq!(d.mounted_art.iter().map(|(n, _)| n.id).collect::<Vec<_>>(), ids);
    art.write_back(&mut d);
    assert_eq!(d.unknown[DOC_KEY], again);
}

/// A brush whose stored name repeats an earlier brush's is named in its art's owner as the Brushes
/// panel lists it, numbered.
#[test]
fn stored_brush_art_owner_names_a_repeated_name_as_listed() {
    use stored_art::StoredArt;
    let mut d = Document::new(100.0, 100.0);
    let scatter = Brush { name: "Dots".into(), kind: BrushKind::Scatter(Scatter { art: linked_art(2.0, 2.0), ..Default::default() }) };
    store(&mut d, &[scatter.clone(), scatter]);
    StoredArt::read(&d).mount(&mut d);
    let names: Vec<&serde_json::Value> = d.mounted_art.iter().map(|(_, o)| &o["name"]).collect();
    assert_eq!(names, ["Dots", "Dots 2"]);
}

/// `is_bristle` and `is_listed` answer as `find` does: a repeated name goes by its first brush, the numbered name by
/// the later one, and a name the library does not have is no Bristle brush.
#[test]
fn is_bristle_goes_by_the_brush_the_name_finds() {
    let bristle = |name: &str| Brush { name: name.into(), kind: BrushKind::Bristle(Bristle::default()) };
    let dots = |name: &str| Brush { name: name.into(), ..scatter_brush(0.0) };
    let mut d = Document::new(100.0, 100.0);
    assert!(is_bristle(&d, "Bristle Round"), "the default library");
    assert!(!is_bristle(&d, "Charcoal"));
    d.unknown.insert(DOC_KEY.into(), json!([dots("Mop"), bristle("Mop"), bristle("Hair"), dots("Hair"), dots("Hair Dots")]));
    for (name, expected) in
        [("Mop", false), ("Mop 2", true), ("Hair", true), ("Hair 2", false), ("Hair Dots", false), ("Hair 3", false), ("Ha", false)]
    {
        assert_eq!(is_bristle(&d, name), expected, "{name}");
        let found = find(&d, name);
        assert_eq!(is_listed(&d, name), found.is_some(), "{name}: listed");
        assert_eq!(found.is_some_and(|b| matches!(b.kind, BrushKind::Bristle(_))), expected, "{name}: find");
    }
}

/// Storing a library whose brush art holds an image gives that art ids of its own, so mounting it
/// later gives the same ids whatever the document allocated in between; art without images keeps
/// the ids it was stored with.
#[test]
fn storing_brush_art_with_images_keeps_ids_of_its_own() {
    use stored_art::StoredArt;
    let mut d = Document::new(100.0, 100.0);
    let mut art = linked_art(2.0, 2.0);
    art.id = d.layers[0].id;
    let scatter = Brush { name: "Dots".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) };
    store(&mut d, &[scatter, art_brush(rect_art(10.0, 4.0), ArtScale::Stretch)]);
    let lib = library(&d);
    let stored = lib[0].art()[0].id;
    assert_ne!(stored, d.layers[0].id);
    assert_eq!(lib[1].art()[0].id, NodeId(0), "art without images is stored as it was");
    d.alloc_id();
    StoredArt::read(&d).mount(&mut d);
    assert_eq!(d.mounted_art[0].0.id, stored);
}

/// When the library is written again while the art is mounted, numbering a repeated name and
/// adding a brush (as placing a document's brushes into it does), writing back changes the entry
/// at its own place that reads as the brush apart from its new name, keeping that name, even when
/// an earlier brush is the same as the one it was, and gives the added brush's art ids of its own.
#[test]
fn brush_art_written_back_finds_its_renamed_entry_and_numbers_added_art() {
    use stored_art::StoredArt;
    /// `n` with ids from `next` on, in paint order.
    fn numbered(mut n: Node, next: &mut u64) -> Node {
        n.id = NodeId(*next);
        *next += 1;
        for c in n.children_mut().into_iter().flatten() {
            *c = std::sync::Arc::new(numbered((**c).clone(), next));
        }
        n
    }
    let mut d = Document::new(100.0, 100.0);
    let scatter =
        |n: &str| Brush { name: n.into(), kind: BrushKind::Scatter(Scatter { art: numbered(linked_art(2.0, 2.0), &mut 50), ..Default::default() }) };
    // Two brushes the same apart from the ids mounting gives the second.
    d.unknown.insert(DOC_KEY.into(), serde_json::to_value([scatter("Dots"), scatter("Dots")]).unwrap());
    let mut art = StoredArt::read(&d);
    art.mount(&mut d);
    assert_eq!(d.mounted_art[0].0.id, NodeId(50));
    let second = d.mounted_art[1].0.id;
    // The library is written again: the repeated name numbered, a brush whose art repeats an id added.
    let mut added = scatter("New");
    if let BrushKind::Scatter(s) = &mut added.kind {
        s.art.id = d.layers[0].id;
    }
    let lib = [library(&d), vec![added]].concat();
    d.unknown.insert(DOC_KEY.into(), serde_json::to_value(&lib).unwrap());
    assert_eq!(lib[1].name, "Dots 2");
    d.stored_node_mut(second).unwrap().name = Some("changed".into());
    art.write_back(&mut d);
    let lib = library(&d);
    assert_eq!(lib.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), ["Dots", "Dots 2", "New"]);
    assert_eq!((lib[0].art()[0].name.as_deref(), lib[1].art()[0].name.as_deref()), (None, Some("changed")));
    assert_ne!(lib[2].art()[0].id, d.layers[0].id, "the added brush's art has ids of its own");
}

#[test]
fn brushes_serde_round_trip() {
    let lib = defaults().to_vec();
    let s = serde_json::to_string(&lib).unwrap();
    let back: Vec<Brush> = serde_json::from_str(&s).unwrap();
    assert_eq!(back, lib);
    // Partial definitions fill in defaults.
    let b: Brush = serde_json::from_value(serde_json::json!({"name": "x", "type": "calligraphic", "angle": 30})).unwrap();
    assert_eq!(b.kind, BrushKind::Calligraphic(Calligraphic { angle: 30.0, ..Default::default() }));
}

#[test]
fn every_default_brush_draws_something() {
    let bp = preview_path(120.0, 24.0);
    for b in defaults() {
        let out = stroke_pieces(&Document::new(1.0, 1.0), b, &bp, &stroke(1.0));
        assert!(!out.is_empty(), "{}", b.name);
        let bb = bounds(&out);
        assert!(bb.width() > 50.0 && bb.width() < 200.0, "{}: {bb:?}", b.name);
    }
}

#[test]
fn expand_keeps_fill_and_adds_pieces() {
    let mut d = Document::new(200.0, 200.0);
    let mut ap = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 1.0);
    ap.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), ap);
    assert!(has_brush(&n));
    let g = expand(&d, &n).unwrap();
    let ch = g.children().unwrap();
    assert_eq!(ch.len(), 2);
    assert!(ch[0].appearance.stroke().is_none() && !ch[0].appearance.fill_paint().is_none());
    assert_eq!(ch[1].appearance.fill_paint(), Paint::solid(Color::BLACK));
    let b = ch[1].geometric_bounds().unwrap();
    assert!(near(b.x0, 8.5, 0.05) && near(b.x1, 91.5, 0.05), "{b:?}");
    let plain = Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default_art());
    assert!(expand(&d, &plain).is_none());
}

/// A Calligraphic brush (round nib) whose size follows the pen pressure by `var` either way.
fn pressure_calli(size: f64, var: f64) -> Brush {
    let c = Calligraphic {
        size,
        variation: [0.0, 0.0, var],
        modes: Some([Variation::Fixed, Variation::Fixed, Variation::Pressure]),
        ..Default::default()
    };
    Brush { name: "p".into(), kind: BrushKind::Calligraphic(c) }
}

/// The stroke's half-width (largest |y|) among outline points with x in `x0..x1`.
fn half_width(nodes: &[Node], x0: f64, x1: f64) -> f64 {
    let mut pts = vec![];
    for n in nodes {
        all_points(n, &mut pts);
    }
    pts.iter().filter(|p| p.x >= x0 && p.x <= x1).map(|p| p.y.abs()).fold(0.0, f64::max)
}

fn pressed(points: Vec<(f64, f64)>) -> StrokeLayer {
    StrokeLayer { pressure: Some(vectorcraft_doc::PressureProfile { points }), ..stroke(1.0) }
}

/// A nib that follows the pen is sampled between the vertices of the flattened path too. Along a
/// curve those samples sit on the curve, and the outline keeps its distance from it.
#[test]
fn pen_driven_nib_outline_follows_the_curve_between_vertices() {
    // The top half of a circle of radius 50; a round nib 20 pt across, the same at any pressure.
    let (r, half) = (50.0, 10.0);
    let c = Point::new(r, r);
    let ring = shapes::ellipse(Rect::new(0.0, 0.0, 2.0 * r, 2.0 * r)).to_bezpath();
    let half_circle: BezPath = ring.elements().iter().take(3).copied().collect();
    let out = stroke_pieces(&Document::new(1.0, 1.0), &pressure_calli(20.0, 0.0), &half_circle, &pressed(vec![(0.0, 0.5), (1.0, 0.5)]));
    let mut pts = vec![];
    for n in &out {
        all_points(n, &mut pts);
    }
    // Away from the round caps at the two ends, every outline point is `half` from the curve.
    let middle: Vec<&Point> = pts.iter().filter(|p| ((p.y - c.y).atan2(p.x - c.x).abs() - std::f64::consts::FRAC_PI_2).abs() <= 1.2).collect();
    assert!(!middle.is_empty(), "no outline between the caps, of {} points", pts.len());
    let worst = middle.iter().map(|p| ((p.distance(c) - (r + half)).abs()).min((p.distance(c) - (r - half)).abs())).fold(0.0, f64::max);
    assert!(worst < 0.05, "an outline point strays {worst:.4} pt from the nib's reach");
}

/// #852: with Size on Pressure the nib goes from size − variation at the lightest pressure to
/// size + variation at the heaviest, along the stroke where the pen pressed.
#[test]
fn pressure_maps_to_size_along_the_stroke() {
    let b = pressure_calli(10.0, 4.0);
    let light_to_heavy = pressed(vec![(0.0, 0.0), (1.0, 1.0)]);
    let out = stroke_pieces(&Document::new(1.0, 1.0), &b, &line(0.0, 0.0, 100.0, 0.0), &light_to_heavy);
    // Lightest: 6 pt (half 3); heaviest: 14 pt (half 7); in between the pressure there.
    assert!(near(half_width(&out, 0.5, 1.5), 3.0, 0.1), "{}", half_width(&out, 0.5, 1.5));
    assert!(near(half_width(&out, 98.5, 99.5), 7.0, 0.1), "{}", half_width(&out, 98.5, 99.5));
    assert!(near(half_width(&out, 49.5, 50.5), 5.0, 0.1), "{}", half_width(&out, 49.5, 50.5));
    // The stroke weight scales it.
    let heavy = StrokeLayer { width: 2.0, ..light_to_heavy };
    let out = stroke_pieces(&Document::new(1.0, 1.0), &b, &line(0.0, 0.0, 100.0, 0.0), &heavy);
    assert!(near(half_width(&out, 98.5, 99.5), 14.0, 0.2));
    // No pressure recorded (a mouse, or a path the brush was applied to): the size itself.
    let out = stroke_pieces(&Document::new(1.0, 1.0), &b, &line(0.0, 0.0, 100.0, 0.0), &stroke(1.0));
    assert!(near(bounds(&out).height(), 10.0, 0.05), "{:?}", bounds(&out));
    // Kept within the valid range: 2 ± 4 never goes below nothing.
    let out = stroke_pieces(&Document::new(1.0, 1.0), &pressure_calli(2.0, 4.0), &line(0.0, 0.0, 100.0, 0.0), &pressed(vec![(0.0, 0.0), (1.0, 0.0)]));
    assert!(!out.is_empty() && bounds(&out).height() < 0.2, "{:?}", bounds(&out));
}

/// Angle and roundness follow the pressure the same way, clamped to their ranges.
#[test]
fn pressure_varies_angle_and_roundness() {
    let c = |modes| Calligraphic { angle: 0.0, roundness: 60.0, size: 10.0, variation: [90.0, 60.0, 0.0], modes: Some(modes) };
    let horizontal = line(0.0, 0.0, 100.0, 0.0);
    let draw = |c: Calligraphic, p: f64| {
        let b = Brush { name: "a".into(), kind: BrushKind::Calligraphic(c) };
        bounds(&stroke_pieces(&Document::new(1.0, 1.0), &b, &horizontal, &pressed(vec![(0.0, p), (1.0, p)]))).height()
    };
    use Variation::{Fixed, Pressure};
    // Angle 0 ± 90: heavy pressure stands the flat nib up across the stroke.
    assert!(near(draw(c([Pressure, Fixed, Fixed]), 0.5), 6.0, 0.05));
    assert!(near(draw(c([Pressure, Fixed, Fixed]), 1.0), 10.0, 0.05));
    // Roundness 60 ± 60, kept within 1..100: light is a hairline, heavy is round.
    let vertical = Calligraphic { angle: 90.0, ..c([Fixed, Pressure, Fixed]) };
    let wide = |p| {
        let b = Brush { name: "r".into(), kind: BrushKind::Calligraphic(vertical.clone()) };
        bounds(&stroke_pieces(&Document::new(1.0, 1.0), &b, &line(0.0, 0.0, 0.0, 100.0), &pressed(vec![(0.0, p), (1.0, p)]))).width()
    };
    // Roundness 1% of the 10 pt size.
    assert!(near(wide(0.0), 0.1, 1e-6), "{}", wide(0.0));
    assert!(near(wide(1.0), 10.0, 0.05), "{}", wide(1.0));
    // The angle turns on past 180°: 170 + 40 is 210°, the nib at 30° (not stopped at 180°).
    let turned = Calligraphic { angle: 170.0, roundness: 10.0, variation: [40.0, 0.0, 0.0], ..c([Pressure, Fixed, Fixed]) };
    let expected = 2.0 * (25.0 * 0.25 + 0.25 * 0.75f64).sqrt();
    let h = draw(turned, 1.0);
    assert!(near(h, expected, 0.05), "{h} vs {expected}");
}

/// A stroke that recorded an airbrush pen's finger wheel going from `from` to `to` along it.
fn wheeled(from: f64, to: f64) -> StrokeLayer {
    StrokeLayer { wheel: Some(vectorcraft_doc::PressureProfile { points: vec![(0.0, from), (1.0, to)] }), ..stroke(1.0) }
}

/// Stylus Wheel: a Calligraphic brush's size goes from size − variation at one end of the finger
/// wheel to size + variation at the other, a Scatter brush's size from its first value to its
/// second, and an Art brush's width from Width to the second width. Each reads only the wheel: the
/// pressure, tilt, bearing or rotation recorded instead leaves the value half way.
#[test]
fn the_stylus_wheel_varies_sizes_and_widths() {
    let doc = Document::new(1.0, 1.0);
    let bp = line(0.0, 0.0, 100.0, 0.0);
    let c = Calligraphic {
        size: 6.0,
        variation: [0.0, 0.0, 4.0],
        modes: Some([Variation::Fixed, Variation::Fixed, Variation::StylusWheel]),
        ..Default::default()
    };
    let nib = Brush { name: "w".into(), kind: BrushKind::Calligraphic(c) };
    let out = stroke_pieces(&doc, &nib, &bp, &wheeled(0.0, 1.0));
    // Round nib: 2 pt across at the start, 10 pt at the end, 6 pt half way.
    assert!(near(half_width(&out, 0.5, 1.5), 1.0, 0.1), "{}", half_width(&out, 0.5, 1.5));
    assert!(near(half_width(&out, 98.5, 99.5), 5.0, 0.1), "{}", half_width(&out, 98.5, 99.5));
    assert!(near(half_width(&out, 49.5, 50.5), 3.0, 0.1), "{}", half_width(&out, 49.5, 50.5));
    let others = [
        pressed(vec![(0.0, 0.0), (1.0, 1.0)]),
        StrokeLayer { tilt: Some(vectorcraft_doc::PressureProfile { points: vec![(0.0, 0.0), (1.0, 1.0)] }), ..stroke(1.0) },
        posed(None, Some(90.0), Some(-90.0)),
    ];
    for st in &others {
        let h = bounds(&stroke_pieces(&doc, &nib, &bp, st)).height();
        assert!(near(h, 6.0, 0.05), "{st:?}: {h}");
    }
    // Scatter size 50 % to 300 % of 4 pt art: 2 pt at one end of the wheel, 12 pt at the other.
    let spray = sized_scatter(50.0, 300.0, Variation::StylusWheel);
    let h: Vec<f64> =
        stroke_pieces(&doc, &spray, &line(0.0, 0.0, 400.0, 0.0), &wheeled(1.0, 0.0)).iter().map(|n| n.geometric_bounds().unwrap().height()).collect();
    assert!(near(h[0], 12.0, 0.2) && h[h.len() - 1] < 3.0, "{h:?}");
    // Art width 50 % to 300 % of 4 pt art.
    let mut ribbon = art_brush(rect_art(10.0, 4.0), ArtScale::Stretch);
    if let BrushKind::Art(a) = &mut ribbon.kind {
        (a.width, a.width_mode, a.width_max) = (50.0, Some(Variation::StylusWheel), Some(300.0));
    }
    let out = stroke_pieces(&doc, &ribbon, &bp, &wheeled(1.0, 0.0));
    assert!(near(half_width(&out, 0.0, 1.0), 6.0, 0.1), "{}", half_width(&out, 0.0, 1.0));
    assert!(near(half_width(&out, 99.0, 100.0), 1.0, 0.1), "{}", half_width(&out, 99.0, 100.0));
    for st in &others {
        let h = bounds(&stroke_pieces(&doc, &ribbon, &bp, st)).height();
        assert!(near(h, 7.0, 1e-6), "{st:?}: {h}");
    }
    // A definition keeps the mode by name.
    let lib = parse_library(&serde_json::json!([
        {"name": "a", "type": "art", "art": rect_art(10.0, 4.0), "width_mode": "stylusWheel", "width_max": 300.0},
    ]));
    assert!(matches!(&lib[0].kind, BrushKind::Art(a) if a.width_mode == Some(Variation::StylusWheel)));
}

/// A stroke that recorded the pen's tilt (`tilt`: 0 upright to 1 flat), bearing and barrel
/// rotation (degrees counter-clockwise), each the same all along it where given.
fn posed(tilt: Option<f64>, bearing: Option<f64>, rotation: Option<f64>) -> StrokeLayer {
    let flat = |v: f64| vec![(0.0, v), (1.0, v)];
    StrokeLayer {
        tilt: tilt.map(|t| vectorcraft_doc::PressureProfile { points: flat(t) }),
        bearing: bearing.map(|b| vectorcraft_doc::AngleProfile { points: flat(b) }),
        rotation: rotation.map(|r| vectorcraft_doc::AngleProfile { points: flat(r) }),
        ..stroke(1.0)
    }
}

/// #764: with Roundness on Tilt the nib goes from roundness − variation with the pen lying flat to
/// roundness + variation with it upright, along the stroke as the pen leaned.
#[test]
fn tilt_maps_to_roundness_along_the_stroke() {
    let c = Calligraphic {
        roundness: 50.0,
        size: 10.0,
        variation: [0.0, 50.0, 0.0],
        modes: Some([Variation::Fixed, Variation::Tilt, Variation::Fixed]),
        ..Default::default()
    };
    let b = Brush { name: "t".into(), kind: BrushKind::Calligraphic(c) };
    let upright_to_flat = StrokeLayer { tilt: Some(vectorcraft_doc::PressureProfile { points: vec![(0.0, 0.0), (1.0, 1.0)] }), ..stroke(1.0) };
    let out = stroke_pieces(&Document::new(1.0, 1.0), &b, &line(0.0, 0.0, 100.0, 0.0), &upright_to_flat);
    // Upright: round (half 5); half way: roundness 50 (half 2.5); flat: a hairline.
    assert!(near(half_width(&out, 0.5, 1.5), 5.0, 0.1), "{}", half_width(&out, 0.5, 1.5));
    assert!(near(half_width(&out, 49.5, 50.5), 2.5, 0.1), "{}", half_width(&out, 49.5, 50.5));
    assert!(half_width(&out, 98.5, 99.5) < 0.2, "{}", half_width(&out, 98.5, 99.5));
}

/// #764: with Angle on Bearing or on Rotation and a variation of 180°, the nib turns with the way
/// the pen leans or with its barrel.
#[test]
fn bearing_and_rotation_turn_the_nib() {
    let horizontal = line(0.0, 0.0, 100.0, 0.0);
    let height = |mode: Variation, st: &StrokeLayer| {
        let c = Calligraphic {
            roundness: 10.0,
            size: 10.0,
            variation: [180.0, 0.0, 0.0],
            modes: Some([mode, Variation::Fixed, Variation::Fixed]),
            ..Default::default()
        };
        let b = Brush { name: "b".into(), kind: BrushKind::Calligraphic(c) };
        bounds(&stroke_pieces(&Document::new(1.0, 1.0), &b, &horizontal, st)).height()
    };
    // Leaning right (0°): the nib lies along the stroke (1 pt across); leaning up the page (90°)
    // or down it (−90°), the nib stands across it (10 pt).
    assert!(near(height(Variation::Bearing, &posed(Some(0.5), Some(0.0), None)), 1.0, 0.05));
    assert!(near(height(Variation::Bearing, &posed(Some(0.5), Some(90.0), None)), 10.0, 0.05));
    assert!(near(height(Variation::Bearing, &posed(Some(0.5), Some(-90.0), None)), 10.0, 0.05));
    // The barrel turned a quarter turn stands it across the stroke too.
    assert!(near(height(Variation::Rotation, &posed(None, None, Some(0.0))), 1.0, 0.05));
    assert!(near(height(Variation::Rotation, &posed(None, None, Some(90.0))), 10.0, 0.05));
    // Each reads only its own recording.
    assert!(near(height(Variation::Rotation, &posed(None, Some(90.0), None)), 1.0, 0.05));
    assert!(near(height(Variation::Bearing, &posed(None, None, Some(90.0))), 1.0, 0.05));
}

/// A stroke without the pen's tilt, bearing or rotation (a mouse, a pen without that input, or a
/// path the brush was applied to) draws Tilt, Bearing and Rotation values at the brush's own value.
#[test]
fn pen_modes_without_a_recording_draw_the_value_itself() {
    let horizontal = line(0.0, 0.0, 100.0, 0.0);
    for mode in [Variation::Tilt, Variation::Bearing, Variation::Rotation, Variation::StylusWheel] {
        let c = Calligraphic { angle: 90.0, roundness: 50.0, size: 10.0, variation: [90.0, 50.0, 6.0], modes: Some([mode; 3]) };
        let b = Brush { name: "n".into(), kind: BrushKind::Calligraphic(c) };
        let h = bounds(&stroke_pieces(&Document::new(1.0, 1.0), &b, &horizontal, &stroke(1.0))).height();
        assert!(near(h, 10.0, 0.05), "{mode:?}: {h}");
        let sc = Scatter {
            size: (50.0, 300.0),
            modes: Some([mode, Variation::Fixed, Variation::Fixed, Variation::Fixed]),
            ..scatter(&scatter_brush(100.0))
        };
        let s = Brush { name: "s".into(), kind: BrushKind::Scatter(sc) };
        let heights: Vec<f64> =
            stroke_pieces(&Document::new(1.0, 1.0), &s, &horizontal, &stroke(1.0)).iter().map(|n| n.geometric_bounds().unwrap().height()).collect();
        assert!(!heights.is_empty() && heights.iter().all(|h| near(*h, 7.0, 1e-6)), "{mode:?}: {heights:?}");
    }
}

/// A mouse stroke records no pressure, tilt, bearing or rotation. On it, a brush whose values are
/// on Tilt, Bearing or Rotation draws exactly what the same brush on Pressure draws, the output a
/// mouse stroke gave before these modes existed.
#[test]
fn a_mouse_stroke_draws_pen_modes_as_pressure_did() {
    let doc = Document::new(1.0, 1.0);
    let wavy = {
        let mut bp = line(0.0, 0.0, 60.0, 0.0);
        bp.curve_to((90.0, 0.0), (90.0, 40.0), (120.0, 40.0));
        bp
    };
    let mouse = stroke(1.0);
    assert!(mouse.pressure.is_none() && mouse.tilt.is_none() && mouse.bearing.is_none() && mouse.rotation.is_none());
    let calli = |mode: Variation| {
        let c = Calligraphic { angle: 30.0, roundness: 40.0, size: 8.0, variation: [60.0, 30.0, 4.0], modes: Some([mode; 3]) };
        stroke_pieces(&doc, &Brush { name: "c".into(), kind: BrushKind::Calligraphic(c) }, &wavy, &mouse)
    };
    let scattered = |mode: Variation| {
        let sc = Scatter {
            size: (50.0, 300.0),
            spacing: (80.0, 160.0),
            scatter: (-40.0, 40.0),
            rotation: (-90.0, 90.0),
            modes: Some([mode; 4]),
            ..scatter(&scatter_brush(100.0))
        };
        stroke_pieces(&doc, &Brush { name: "s".into(), kind: BrushKind::Scatter(sc) }, &wavy, &mouse)
    };
    let (calli_before, scatter_before) = (calli(Variation::Pressure), scattered(Variation::Pressure));
    assert!(!calli_before.is_empty() && !scatter_before.is_empty());
    for mode in [Variation::Tilt, Variation::Bearing, Variation::Rotation, Variation::StylusWheel] {
        assert_eq!(calli(mode), calli_before, "{mode:?}");
        assert_eq!(scattered(mode), scatter_before, "{mode:?}");
    }
}

/// The scatter brush of `b`.
fn scatter(b: &Brush) -> Scatter {
    let BrushKind::Scatter(sc) = &b.kind else { panic!("not a scatter brush") };
    sc.clone()
}

/// #764: Scatter values on Tilt go from the first value with the pen lying flat to the second
/// upright; on Bearing, from the first at −180° to the second at 180°.
#[test]
fn scatter_values_follow_tilt_and_bearing() {
    let bp = line(0.0, 0.0, 400.0, 0.0);
    let boxes = |b: &Brush, st: &StrokeLayer| -> Vec<Rect> {
        stroke_pieces(&Document::new(1.0, 1.0), b, &bp, st).iter().map(|n| n.geometric_bounds().unwrap()).collect()
    };
    // Size on Tilt, 50 % to 300 %: upright at the start (12 pt tall), flat at the end (2 pt).
    let upright_to_flat = StrokeLayer { tilt: Some(vectorcraft_doc::PressureProfile { points: vec![(0.0, 0.0), (1.0, 1.0)] }), ..stroke(1.0) };
    let h: Vec<f64> = boxes(&sized_scatter(50.0, 300.0, Variation::Tilt), &upright_to_flat).iter().map(Rect::height).collect();
    assert!(near(h[0], 12.0, 0.2) && h[h.len() - 1] < 3.0, "{h:?}");
    assert!(h.len() > 1 && h.windows(2).all(|w| w[1] <= w[0] + 1e-9), "shrinks as the pen tips over: {h:?}");
    // Rotation on Bearing, −180° to 180°: the copies turn with the bearing, a quarter turn
    // standing the 10 × 4 pt art on end.
    let sc = Scatter {
        rotation: (-180.0, 180.0),
        modes: Some([Variation::Fixed, Variation::Fixed, Variation::Fixed, Variation::Bearing]),
        ..scatter(&scatter_brush(100.0))
    };
    let turning = Brush { name: "r".into(), kind: BrushKind::Scatter(sc) };
    for (bearing, (w, h)) in [(0.0, (10.0, 4.0)), (90.0, (4.0, 10.0)), (-90.0, (4.0, 10.0))] {
        let b = boxes(&turning, &posed(Some(0.5), Some(bearing), None));
        assert!(!b.is_empty() && b.iter().all(|r| near(r.width(), w, 1e-6) && near(r.height(), h, 1e-6)), "{bearing}: {b:?}");
    }
}

/// Brushes saved before the variation modes keep their look: a variation means Random, none
/// means Fixed, and they are written back without modes.
#[test]
fn brushes_without_modes_vary_randomly_as_before() {
    let old: Brush = serde_json::from_value(serde_json::json!({"name": "x", "type": "calligraphic", "size": 8, "variation": [0, 0, 3]})).unwrap();
    let BrushKind::Calligraphic(c) = &old.kind else { panic!() };
    assert_eq!(c.modes, None);
    assert_eq!(c.modes(), [Variation::Fixed, Variation::Fixed, Variation::Random]);
    assert!(!c.uses_pressure());
    assert!(serde_json::to_value(&old).unwrap().get("modes").is_none(), "written back as it was");
    // The same strokes as the brush with its modes spelled out.
    let explicit = Brush {
        kind: BrushKind::Calligraphic(Calligraphic { modes: Some([Variation::Fixed, Variation::Fixed, Variation::Random]), ..c.clone() }),
        ..old.clone()
    };
    let bp = preview_path(120.0, 24.0);
    assert_eq!(
        stroke_pieces(&Document::new(1.0, 1.0), &old, &bp, &stroke(1.0)),
        stroke_pieces(&Document::new(1.0, 1.0), &explicit, &bp, &stroke(1.0))
    );
    // Fixed ignores the variation; Random still draws a different size per stroke.
    let fixed = Brush { kind: BrushKind::Calligraphic(Calligraphic { modes: Some([Variation::Fixed; 3]), ..c.clone() }), ..old.clone() };
    assert!(near(bounds(&stroke_pieces(&Document::new(1.0, 1.0), &fixed, &line(0.0, 0.0, 100.0, 0.0), &stroke(1.0))).height(), 8.0, 0.05));
    // Recorded pressure changes nothing for a brush that doesn't use it.
    assert_eq!(
        stroke_pieces(&Document::new(1.0, 1.0), &old, &bp, &stroke(1.0)),
        stroke_pieces(&Document::new(1.0, 1.0), &old, &bp, &pressed(vec![(0.0, 0.0), (1.0, 1.0)]))
    );
    // Modes are saved by name.
    assert_eq!(
        serde_json::to_value(Variation::ALL).unwrap(),
        serde_json::json!(["fixed", "random", "pressure", "tilt", "bearing", "rotation", "stylusWheel"])
    );
    let ids: Vec<&str> = Variation::ALL.iter().map(|v| v.id()).collect();
    assert_eq!(serde_json::to_value(Variation::ALL).unwrap(), serde_json::json!(ids), "saved names are the ids");
    assert_eq!(Variation::parse("stylusWheel"), Some(Variation::StylusWheel));
    assert_eq!(Variation::parse("wheel"), None);
    assert!(!Variation::offered(false).contains(&Variation::StylusWheel) && Variation::offered(true).contains(&Variation::StylusWheel));
}

/// Junk definitions and pressure never panic and never draw non-finite art.
#[test]
fn junk_pressure_brushes_draw_finite_art() {
    let bp = preview_path(120.0, 24.0);
    let mut drawn = 0;
    for (size, var) in [(1e308, 1e308), (-1e308, 1e308), (0.0, -1e308), (f64::MAX, f64::MAX)] {
        for profile in [vec![], vec![(0.0, 2.0), (0.0, -1.0), (5.0, 0.5)], vec![(1.0, 1.0), (0.0, 0.0)]] {
            let out = stroke_pieces(&Document::new(1.0, 1.0), &pressure_calli(size, var), &bp, &pressed(profile));
            let mut pts = vec![];
            for n in &out {
                all_points(n, &mut pts);
            }
            assert!(!pts.is_empty() && pts.iter().all(|p| p.x.is_finite() && p.y.is_finite()), "{size} {var}");
            drawn += usize::from(!pts.is_empty());
        }
    }
    assert_eq!(drawn, 12, "brushes that draw");
}

/// A scatter brush of 10 × 4 pt rectangles whose size goes from `lo` % to `hi` % as `mode` says.
fn sized_scatter(lo: f64, hi: f64, mode: Variation) -> Brush {
    let s = scatter_brush(100.0);
    let BrushKind::Scatter(sc) = s.kind else { panic!("not a scatter brush") };
    let modes = [mode, Variation::Fixed, Variation::Fixed, Variation::Fixed];
    Brush { kind: BrushKind::Scatter(Scatter { size: (lo, hi), modes: Some(modes), ..sc }), ..s }
}

/// Scatter Brush Options: Fixed takes the first value, Pressure goes from the first at the
/// lightest pen pressure to the second at the heaviest; brushes saved before modes keep their look.
#[test]
fn scatter_values_follow_their_modes() {
    let bp = line(0.0, 0.0, 400.0, 0.0);
    let heights = |b: &Brush, st: &StrokeLayer| -> Vec<f64> {
        stroke_pieces(&Document::new(1.0, 1.0), b, &bp, st).iter().map(|n| n.geometric_bounds().unwrap().height()).collect()
    };
    // Fixed: every copy at 50 %, whatever the second value.
    let fixed = heights(&sized_scatter(50.0, 300.0, Variation::Fixed), &stroke(1.0));
    // A copy every 5 pt along 400 pt.
    assert_eq!(fixed.len(), 80);
    assert!(fixed.iter().all(|h| near(*h, 2.0, 1e-6)));
    // Pressure: light at the start (50 %: 2 pt tall), heavy at the end (300 %: 12 pt).
    let ramp = pressed(vec![(0.0, 0.0), (1.0, 1.0)]);
    let h = heights(&sized_scatter(50.0, 300.0, Variation::Pressure), &ramp);
    let (first, last) = (h[0], h[h.len() - 1]);
    assert!(near(first, 2.0, 0.1) && last > 10.0, "{h:?}");
    assert!(h.len() > 1 && h.windows(2).all(|w| w[1] >= w[0] - 1e-9), "grows with the pressure: {h:?}");
    // Without recorded pressure, half way between the two.
    let halfway = heights(&sized_scatter(50.0, 300.0, Variation::Pressure), &stroke(1.0));
    // A copy every 17.5 pt from 8.75 pt on.
    assert_eq!(halfway.len(), 23);
    assert!(halfway.iter().all(|h| near(*h, 7.0, 1e-6)));
    // No modes saved: Random where the values differ, as before; Fixed and Random draw the same.
    let old = sized_scatter(50.0, 300.0, Variation::Random);
    let BrushKind::Scatter(sc) = &old.kind else { panic!("not a scatter brush") };
    assert_eq!(Scatter { modes: None, ..sc.clone() }.modes(), [Variation::Random, Variation::Fixed, Variation::Fixed, Variation::Fixed]);
    let unsaved = Brush { kind: BrushKind::Scatter(Scatter { modes: None, ..sc.clone() }), ..old.clone() };
    assert_eq!(
        stroke_pieces(&Document::new(1.0, 1.0), &old, &bp, &stroke(1.0)),
        stroke_pieces(&Document::new(1.0, 1.0), &unsaved, &bp, &stroke(1.0))
    );
    assert!(serde_json::to_value(&unsaved).unwrap().get("modes").is_none(), "not saved when unset");
}

#[test]
fn asymmetric_art_profile_moves_both_painted_edges_of_flat_stroke_art() {
    let art = Node::path(
        NodeId(0),
        craft_geom::PathData::from_bezpath(&line(0.0, 0.0, 10.0, 0.0)),
        Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0),
    );
    let grouped = Node::group(NodeId(0), vec![std::sync::Arc::new(art.clone())]);
    let mut with_fill = art.clone();
    with_fill.appearance.set_fill(Paint::solid(Color::BLACK));
    for art in [art, grouped, with_fill] {
        let brush = art_brush(art, ArtScale::Stretch);
        let path = line(0.0, 0.0, 100.0, 0.0);
        let doc = Document::new(100.0, 100.0);
        let mut stroke = stroke(1.0);
        stroke.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.5, 0.5), (1.0, 1.5, 0.5)] }));
        let out = stroke_pieces(&doc, &brush, &path, &stroke);
        let [piece] = out.as_slice() else { panic!("one stroke piece") };
        // The stroke is drawn as its outline.
        assert!(kept_strokes(&out).is_empty(), "{out:#?}");
        let painted = piece.geometric_bounds().unwrap();
        assert!(near(painted.y0, -3.0, 1e-3) && near(painted.y1, 1.0, 1e-3), "{painted:?}");
    }
}

#[test]
fn generated_pattern_corner_and_side_share_flat_stroke_displacement() {
    let mut brush = auto_corner_brush(Some(CornerSource::AutoBetween), Some(CornerSource::AutoBetween));
    let BrushKind::Pattern(pattern) = &mut brush.kind else { panic!("pattern brush") };
    pattern.side = Node::path(
        NodeId(0),
        craft_geom::PathData::from_bezpath(&line(0.0, 0.0, 10.0, 0.0)),
        Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0),
    );
    pattern.side_frame = None;
    let mut path = line(0.0, 0.0, 50.0, 0.0);
    path.line_to((50.0, 50.0));
    let mut stroke = stroke(1.0);
    stroke.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.5, 0.5), (1.0, 1.5, 0.5)] }));
    let pieces = stroke_pieces(&Document::new(100.0, 100.0), &brush, &path, &stroke);
    let [before, _, sides @ ..] = pieces.as_slice() else { panic!("generated corner and side artwork") };
    let entry = before.path_data().unwrap().subpaths[0].anchors[0].p;
    assert!(near(entry.y, -1.0, 1e-6), "{entry:?}");
    assert!(sides.iter().filter_map(Node::geometric_bounds).any(|side| near(side.x1, entry.x, 1e-6) && near(side.y1, entry.y, 1e-6)));
}

/// Source strokes, including an undashed gradient stroke in Art brush art, taper with the brush width profile.
#[test]
fn profiled_source_strokes_taper_in_art_and_pattern_pieces() {
    use craft_geom::{FillRule, Shape};
    let source = Node::path(
        NodeId(0),
        craft_geom::PathData::from_bezpath(&line(0.0, 0.0, 10.0, 0.0)),
        Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0),
    );
    let mut pattern = auto_corner_brush(Some(CornerSource::AutoBetween), Some(CornerSource::AutoBetween));
    let BrushKind::Pattern(settings) = &mut pattern.kind else { panic!("pattern brush") };
    settings.side = source.clone();
    settings.side_frame = None;
    let mut stroke = stroke(1.0);
    stroke.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 0.5, 0.5), (1.0, 2.0, 2.0)] }));
    let painted = |n: &Node, point: Point| {
        fn contains(n: &Node, point: Point) -> bool {
            if let NodeKind::Path { path, rule: FillRule::NonZero, .. } = &n.kind {
                return n.appearance.has_drawn_fill() && path.to_bezpath().contains(point);
            }
            n.children().is_some_and(|children| children.iter().any(|n| contains(n, point)))
        }
        contains(n, point)
    };
    let document = Document::new(100.0, 100.0);
    let gradient = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::new(vectorcraft_color::GradientKind::Linear, vec![]));
    let mut graded = source.clone();
    graded.appearance = Appearance::basic(Paint::None, Paint::Gradient(Box::new(gradient)), 4.0).into();
    for brush in [art_brush(source, ArtScale::Stretch), art_brush(graded, ArtScale::Stretch), pattern.clone()] {
        let pieces = stroke_pieces(&document, &brush, &line(0.0, 0.0, 100.0, 0.0), &stroke);
        assert!(!pieces.iter().any(|n| painted(n, Point::new(5.0, 2.0))));
        assert!(pieces.iter().any(|n| painted(n, Point::new(95.0, 2.0))));
    }
    let mut track = line(0.0, 0.0, 50.0, 0.0);
    track.line_to((50.0, 50.0));
    let pieces = stroke_pieces(&document, &pattern, &track, &stroke);
    let [corner, _, sides @ ..] = pieces.as_slice() else { panic!("corner pieces and sides") };
    let entry = corner.geometric_bounds().unwrap().x0;
    assert!(painted(corner, Point::new(entry + 0.1, 1.0)));
    assert!(sides.iter().any(|n| painted(n, Point::new(entry - 0.1, 1.0))));
}

/// The strokes that brush art keeps as strokes, with their paths.
fn kept_strokes(pieces: &[Node]) -> Vec<(BezPath, StrokeLayer)> {
    let mut out = vec![];
    for piece in pieces {
        piece.walk(&mut |n| {
            let Some(path) = n.path_data() else { return };
            out.extend(n.appearance.items.iter().filter_map(|item| match item {
                // A path that is only filled has a stroke without paint ([`Appearance::basic`]).
                AppearanceItem::Stroke(st) if !st.paint.is_none() => Some((path.to_bezpath(), st.clone())),
                _ => None,
            }));
        });
    }
    out
}

/// How wide `st` paints at the fraction `t` of its path.
fn painted_width(st: &StrokeLayer, t: f64) -> f64 {
    let (left, right) = st.profile.as_ref().map_or((1.0, 1.0), |p| p.at(t));
    st.width * (left + right) / 2.0
}

/// A gradient along or across a stroke, or a freeform one, a stroke effect, and an effect or knockout
/// on the object keep the art's stroke a stroke. It tapers as the profile does, and so do the other
/// strokes of its object. Its arrowheads follow the width at their ends, and a width profile of its
/// own counts too.
#[test]
fn strokes_the_art_keeps_taper_with_the_width_profile() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint};
    use vectorcraft_doc::{Effect, Knockout, StrokeGradientMode, WidthProfile};
    let row = || StrokeLayer::new(Paint::solid(Color::BLACK), 4.0);
    let graded = |kind, mode| {
        let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(kind, vec![]))));
        StrokeLayer { gradient_mode: mode, ..StrokeLayer::new(paint, 4.0) }
    };
    let shadow = || Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true };
    let art = |rows: Vec<StrokeLayer>| {
        let look = Appearance { items: rows.into_iter().map(AppearanceItem::Stroke).collect(), ..Appearance::default() };
        Node::path(NodeId(0), craft_geom::PathData::from_bezpath(&line(0.0, 0.0, 10.0, 0.0)), look)
    };
    let mut shaded = art(vec![row()]);
    shaded.appearance.effects.push(shadow());
    let mut in_shaded_group = Node::group(NodeId(0), vec![std::sync::Arc::new(art(vec![row()]))]);
    in_shaded_group.appearance.effects.push(shadow());
    let mut knocked = art(vec![row()]);
    knocked.knockout = Knockout::On;
    let headed = StrokeLayer { end_arrow: Some(vectorcraft_doc::Arrowhead::Triangle), ..graded(GradientKind::Linear, StrokeGradientMode::Along) };

    let ramp = |t: f64| 0.5 + 1.5 * t;
    let mut stroke = stroke(1.0);
    stroke.set_width_profile(Some(WidthProfile { points: vec![(0.0, ramp(0.0), ramp(0.0)), (1.0, ramp(1.0), ramp(1.0))] }));
    let doc = Document::new(100.0, 100.0);
    let draw = |art: Node| kept_strokes(&stroke_pieces(&doc, &art_brush(art, ArtScale::Stretch), &line(0.0, 0.0, 100.0, 0.0), &stroke));
    for (name, art, rows) in [
        ("along", art(vec![graded(GradientKind::Linear, StrokeGradientMode::Along)]), 1),
        ("across", art(vec![graded(GradientKind::Linear, StrokeGradientMode::Across), row()]), 2),
        ("freeform", art(vec![graded(GradientKind::Freeform, StrokeGradientMode::Within)]), 1),
        ("stroke effect", art(vec![StrokeLayer { effects: vec![shadow()], ..row() }]), 1),
        ("object effect", shaded, 1),
        ("group effect", in_shaded_group, 1),
        ("knockout", knocked, 1),
        ("arrowhead", art(vec![headed]), 1),
    ] {
        let out = draw(art);
        assert_eq!(out.len(), rows, "{name}: the strokes stay strokes");
        for (_, st) in &out {
            for t in [0.0, 0.25, 0.5, 0.75, 1.0] {
                let (got, want) = (painted_width(st, t), 4.0 * ramp(t));
                assert!(near(got, want, 0.1), "{name}: {got} wide at {t}, not {want}");
            }
            let heads = (st.width * st.arrow_scale.0 / 100.0, st.width * st.arrow_scale.1 / 100.0);
            assert!(near(heads.0, 4.0 * ramp(0.0), 0.01) && near(heads.1, 4.0 * ramp(1.0), 0.01), "{name}: arrowheads for widths {heads:?}");
            assert!(near(st.width, 4.0 * ramp(1.0), 0.01), "{name}: the stroke's own width is its widest, got {}", st.width);
        }
    }

    // Tapering to nothing at its end, with a step half way.
    let mut own = graded(GradientKind::Linear, StrokeGradientMode::Along);
    own.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 0.0), (0.5, 1.0, 0.0), (0.5, 0.0, 1.0), (1.0, 0.0, 0.0)] });
    let out = draw(art(vec![own]));
    let [(_, st)] = out.as_slice() else { panic!("one stroke") };
    let profile = st.profile.as_ref().expect("the stroke tapers");
    for (t, left, right) in [(0.0, 0.5, 0.0), (0.49, ramp(0.49), 0.0), (0.51, 0.0, ramp(0.51) * 0.98), (0.75, 0.0, ramp(0.75) * 0.5), (1.0, 0.0, 0.0)]
    {
        let at = profile.at(t);
        let got = (at.0 * st.width / 4.0, at.1 * st.width / 4.0);
        assert!(near(got.0, left, 0.03) && near(got.1, right, 0.03), "own profile at {t}: {got:?}, not {left} and {right}");
    }
}

/// The profile of a stroke that art keeps is measured along the stroke's own path: one that goes out
/// and comes back is widest half way, also where the brush bends the art. A path with several
/// subpaths has no such measure, and a stroke with a brush takes its size from it, so each keeps the
/// width at the middle of its object.
#[test]
fn a_kept_stroke_reads_the_width_where_its_path_runs() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint};
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![]))));
    let along = StrokeLayer { gradient_mode: vectorcraft_doc::StrokeGradientMode::Along, ..StrokeLayer::new(paint, 4.0) };
    let art = |path: &BezPath, row: &StrokeLayer| {
        let look = Appearance { items: vec![AppearanceItem::Stroke(row.clone())], ..Appearance::default() };
        Node::path(NodeId(0), craft_geom::PathData::from_bezpath(path), look)
    };
    let mut there_and_back = line(0.0, -0.01, 10.0, -0.01);
    there_and_back.line_to((10.0, 0.01));
    there_and_back.line_to((0.0, 0.01));
    let mut closed = there_and_back.clone();
    closed.close_path();
    let mut bent = BezPath::new();
    bent.move_to((0.0, 0.0));
    bent.curve_to((30.0, 60.0), (60.0, 60.0), (90.0, 0.0));
    let mut stroke = stroke(1.0);
    stroke.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 0.5, 0.5), (1.0, 2.0, 2.0)] }));
    let doc = Document::new(100.0, 100.0);
    let draw = |art: Node, path: &BezPath| kept_strokes(&stroke_pieces(&doc, &art_brush(art, ArtScale::Stretch), path, &stroke));
    for (name, source) in [("open", &there_and_back), ("closed", &closed)] {
        for (run, path) in [("straight", &line(0.0, 0.0, 100.0, 0.0)), ("bent", &bent)] {
            let out = draw(art(source, &along), path);
            let [(_, st)] = out.as_slice() else { panic!("{name}, {run}: one stroke") };
            for (t, want) in [(0.0, 2.0), (0.25, 5.0), (0.5, 8.0), (0.75, 5.0), (1.0, 2.0)] {
                let got = painted_width(st, t);
                assert!(near(got, want, 0.2), "{name} on a {run} run: {got} wide at {t}, not {want}");
            }
        }
    }

    let mut two = line(0.0, 0.0, 4.0, 0.0);
    two.extend(line(6.0, 0.0, 10.0, 0.0));
    let brushed = StrokeLayer { brush: Some("another".into()), ..along.clone() };
    for (name, art) in [("two subpaths", art(&two, &along)), ("a brush", art(&line(0.0, 0.0, 10.0, 0.0), &brushed))] {
        let out = draw(art, &line(0.0, 0.0, 100.0, 0.0));
        let [(_, st)] = out.as_slice() else { panic!("{name}: one stroke") };
        assert!(st.profile.is_none() && near(st.width, 5.0, 1e-6), "{name}: {} wide with {:?}", st.width, st.profile);
    }
}

/// A kept stroke that runs to a point at a corner is as long as it is drawn, so the width at a share of
/// its length is the one the brush stroke has there.
#[test]
fn a_kept_stroke_counts_its_way_to_the_point_at_a_corner() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint};
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![]))));
    let along = StrokeLayer { gradient_mode: vectorcraft_doc::StrokeGradientMode::Along, ..StrokeLayer::new(paint, 4.0) };
    let look = Appearance { items: vec![AppearanceItem::Stroke(along)], ..Appearance::default() };
    let edge = |y: f64| std::sync::Arc::new(Node::path(NodeId(0), craft_geom::PathData::from_bezpath(&line(0.0, y, 10.0, y)), look.clone()));
    let brush = art_brush(Node::group(NodeId(0), vec![edge(0.0), edge(20.0)]), ArtScale::Stretch);
    let ramp = |t: f64| 0.5 + 1.5 * t;
    let mut stroke = stroke(1.0);
    stroke.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, ramp(0.0), ramp(0.0)), (1.0, ramp(1.0), ramp(1.0))] }));
    let out = kept_strokes(&stroke_pieces(&Document::new(1.0, 1.0), &brush, &bent_line(150.0, 50.0, 50.0), &stroke));
    // The edges lie over 12 pt from the path at the corner, so the outer one goes over 40 pt on to its
    // point, and as far back.
    let long = |path: &BezPath| kurbo::Shape::perimeter(path, 1e-3);
    let (path, st) = out.iter().max_by(|a, b| long(&a.0).total_cmp(&long(&b.0))).expect("two strokes");
    assert!(long(path) > 170.0, "the outer edge runs to a point: {} long", long(path));
    for t in [0.1, 0.15, 0.2] {
        let want = 4.0 * ramp(t * long(path) / 100.0);
        assert!(near(painted_width(st, t), want, 0.15), "{} wide at {t}, not {want}", painted_width(st, t));
    }
}

/// A width profile of a kept stroke's own is read along its path where the brush puts it, whether the
/// brush stroke's profile is even or not. The brush makes the first side of this art ten times as long
/// as the second, so half way along the art is not half way along the placed path.
#[test]
fn a_kept_stroke_reads_its_own_profile_along_the_bent_path() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint};
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![]))));
    let own = vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 1.0, 1.0), (0.5, 0.25, 0.25), (1.0, 0.25, 0.25)] };
    let row = StrokeLayer { gradient_mode: vectorcraft_doc::StrokeGradientMode::Along, profile: Some(own), ..StrokeLayer::new(paint, 4.0) };
    let look = Appearance { items: vec![AppearanceItem::Stroke(row)], ..Appearance::default() };
    let mut path = line(0.0, 0.0, 10.0, 0.0);
    path.line_to((10.0, 10.0));
    let art = Node::path(NodeId(0), craft_geom::PathData::from_bezpath(&path), look);
    let brush = art_brush(art, ArtScale::Stretch);
    for end in [1.0, 1.02] {
        let mut stroke = stroke(1.0);
        stroke.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, end, end)] }));
        let out = kept_strokes(&stroke_pieces(&Document::new(100.0, 100.0), &brush, &line(0.0, 0.0, 100.0, 0.0), &stroke));
        let [(_, st)] = out.as_slice() else { panic!("one stroke") };
        for (t, want) in [(0.25, 4.0), (0.49, 4.0), (0.51, 1.0), (0.75, 1.0)] {
            let got = painted_width(st, t);
            assert!(near(got, want, 0.15), "brush profile to {end}: {got} wide at {t}, not {want}");
        }
    }
}

/// The dashes of a stroke that art keeps scale by its mean width over the area it paints. Where the
/// width steps at a corner that splits the art, the pieces either side take the width on their own
/// side, arrowheads too.
#[test]
fn a_kept_stroke_scales_its_dashes_and_takes_its_own_side_of_a_step() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint};
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![]))));
    let row = StrokeLayer {
        gradient_mode: vectorcraft_doc::StrokeGradientMode::Along,
        dash: Some(vectorcraft_doc::Dash { pattern: vec![0.0, 8.0], offset: 2.0, align_corners: false }),
        start_arrow: Some(vectorcraft_doc::Arrowhead::Triangle),
        ..StrokeLayer::new(paint, 4.0)
    };
    let look = Appearance { items: vec![AppearanceItem::Stroke(row)], ..Appearance::default() };
    let art = Node::path(NodeId(0), craft_geom::PathData::from_bezpath(&line(0.0, 0.0, 10.0, 0.0)), look);
    let mut brush = art_brush(art, ArtScale::Stretch);
    let BrushKind::Art(settings) = &mut brush.kind else { panic!("art brush") };
    settings.overlap = true;
    let mut corner = line(0.0, 0.0, 50.0, 0.0);
    corner.line_to((50.0, 50.0));
    let draw = |path: &BezPath, points: Vec<(f64, f64, f64)>| {
        let mut stroke = stroke(1.0);
        stroke.set_width_profile(Some(vectorcraft_doc::WidthProfile { points }));
        kept_strokes(&stroke_pieces(&Document::new(100.0, 100.0), &brush, path, &stroke))
    };
    let dashes = |st: &StrokeLayer| st.dash.as_ref().map(|d| (d.pattern[1], d.offset)).expect("the stroke is dashed");

    let out = draw(&line(0.0, 0.0, 100.0, 0.0), vec![(0.0, 1.0, 1.0), (1.0, 3.0, 3.0)]);
    let [(_, st)] = out.as_slice() else { panic!("one stroke") };
    let (gap, offset) = dashes(st);
    // Along a width of 1 to 3 the mean of its square is 13/3, and its own mean 2.
    let k = 13.0 / 6.0;
    assert!(near(gap, 8.0 * k, 0.01) && near(offset, 2.0 * k, 0.01), "gaps of {gap} from {offset}, not of {k} times the art's");

    // A profile of the stroke's own that paints only the second half, where the width runs from 2 to 3.
    let mut half_hidden = brush.clone();
    let BrushKind::Art(settings) = &mut half_hidden.kind else { panic!("art brush") };
    for item in &mut settings.art.appearance.items {
        let AppearanceItem::Stroke(st) = item else { continue };
        st.profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 0.0, 0.0), (0.5, 0.0, 0.0), (0.5, 1.0, 1.0), (1.0, 1.0, 1.0)] });
    }
    let mut widening = stroke(1.0);
    widening.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 3.0, 3.0)] }));
    let out = kept_strokes(&stroke_pieces(&Document::new(100.0, 100.0), &half_hidden, &line(0.0, 0.0, 100.0, 0.0), &widening));
    let [(_, st)] = out.as_slice() else { panic!("one stroke") };
    let (gap, offset) = dashes(st);
    let k = 38.0 / 15.0;
    assert!(near(gap, 8.0 * k, 0.01) && near(offset, 2.0 * k, 0.01), "half hidden: gaps of {gap} from {offset}, not of {k} times the art's");

    // Where most of the path paints nothing, the dashes suit the part that does.
    let out = draw(&line(0.0, 0.0, 100.0, 0.0), vec![(0.0, 0.0, 0.0), (0.45, 0.0, 0.0), (0.5, 1.0, 1.0), (0.55, 0.0, 0.0), (1.0, 0.0, 0.0)]);
    let [(_, st)] = out.as_slice() else { panic!("one stroke") };
    let gap = dashes(st).0;
    assert!(gap > 4.0 && gap <= 8.0, "gaps of {gap} on a bulge as wide as the art's stroke");

    let out = draw(&corner, vec![(0.0, 0.5, 0.5), (0.5, 0.5, 0.5), (0.5, 2.0, 2.0), (1.0, 2.0, 2.0)]);
    assert_eq!(out.len(), 2, "the corner splits the art");
    for (path, st) in &out {
        let k = if kurbo::Shape::bounding_box(path).y1 > 25.0 { 2.0 } else { 0.5 };
        for t in [0.0, 0.5, 1.0] {
            assert!(near(painted_width(st, t), 4.0 * k, 0.05), "{} wide at {t} of the side {k} times as wide", painted_width(st, t));
        }
        let head = st.width * st.arrow_scale.0 / 100.0;
        assert!(near(head, 4.0 * k, 0.05), "the arrowhead of the side {k} times as wide is for a width of {head}");
        assert!(near(dashes(st).0, 8.0 * k, 0.05), "gaps of {} on the side {k} times as wide", dashes(st).0);
    }

    // An edge of the art that runs across it right at the step.
    let BrushKind::Art(settings) = &mut brush.kind else { panic!("art brush") };
    let look = settings.art.appearance.clone();
    settings.art = rect_art(10.0, 4.0);
    settings.art.appearance = look;
    let mut profile = stroke(1.0);
    profile
        .set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 0.5, 0.5), (0.5, 0.5, 0.5), (0.5, 2.0, 2.0), (1.0, 2.0, 2.0)] }));
    let out = kept_strokes(&stroke_pieces(&Document::new(100.0, 100.0), &brush, &corner, &profile));
    assert_eq!(out.len(), 2, "the corner splits the art");
    for (path, st) in &out {
        let k = if kurbo::Shape::bounding_box(path).y1 > 25.0 { 2.0 } else { 0.5 };
        for i in 0..=100 {
            let t = f64::from(i) / 100.0;
            assert!(near(painted_width(st, t), 4.0 * k, 0.05), "{} wide at {t} round the side {k} times as wide", painted_width(st, t));
        }
    }
}

/// An effect that replaces the path would lay the taper round the new outline, and arrowheads that
/// move or trim the line's end by its width would shift it, so those strokes take the width at the
/// middle of their object. Effects that only distort the path leave it its taper.
#[test]
fn a_kept_stroke_whose_path_is_redrawn_takes_one_width() {
    use vectorcraft_doc::{ArrowAlign, Arrowhead, Effect, LineCap};
    let effect = |id: &str| Effect { id: id.into(), params: json!({}), visible: true };
    let row = || StrokeLayer::new(Paint::solid(Color::BLACK), 4.0);
    let art = |row: StrokeLayer| {
        let look = Appearance { items: vec![AppearanceItem::Stroke(row)], ..Appearance::default() };
        Node::path(NodeId(0), craft_geom::PathData::from_bezpath(&line(0.0, 0.0, 10.0, 0.0)), look)
    };
    let on_object = |id: &str| {
        let mut n = art(row());
        n.appearance.effects.push(effect(id));
        n
    };
    let on_group = |id: &str| {
        let mut n = Node::group(NodeId(0), vec![std::sync::Arc::new(art(row()))]);
        n.appearance.effects.push(effect(id));
        n
    };
    let headed = || StrokeLayer { end_arrow: Some(Arrowhead::Triangle), effects: vec![effect("stylize.dropShadow")], ..row() };
    let mut stroke = stroke(1.0);
    stroke.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 0.5, 0.5), (1.0, 2.0, 2.0)] }));
    for (name, art, tapers) in [
        ("an outlining object effect", on_object("path.offsetPath"), false),
        ("an outlining stroke effect", art(StrokeLayer { effects: vec![effect("convertToShape.ellipse")], ..row() }), false),
        ("an outlining group effect", on_group("path.outlineStroke"), false),
        ("a merging group effect", on_group("pathfinder.add"), false),
        ("a plug-in effect", on_object("plugin.org.example.lines"), false),
        ("arrowheads on a trimmed line", art(StrokeLayer { arrow_align: ArrowAlign::Tip, ..headed() }), false),
        ("arrowheads past a cap", art(StrokeLayer { cap: LineCap::Round, ..headed() }), false),
        ("arrowheads on a flat end", art(headed()), true),
        ("a distorting effect", on_object("distort.roughen"), true),
        ("a warp on the group", on_group("warp.arc"), true),
    ] {
        let brush = art_brush(art, ArtScale::Stretch);
        let out = kept_strokes(&stroke_pieces(&Document::new(100.0, 100.0), &brush, &line(0.0, 0.0, 100.0, 0.0), &stroke));
        let [(_, st)] = out.as_slice() else { panic!("{name}: one stroke") };
        let ends = if tapers { (2.0, 8.0) } else { (5.0, 5.0) };
        let got = (painted_width(st, 0.0), painted_width(st, 1.0));
        assert!(near(got.0, ends.0, 0.05) && near(got.1, ends.1, 0.05), "{name}: {got:?} wide at the ends, not {ends:?}");
    }
}

/// The mask of an Auto-Sliced corner leaves room for the end of a stroke that is wider at the seam
/// than at the corner.
#[test]
fn an_auto_sliced_corner_shows_the_wider_end_of_a_kept_stroke() {
    use vectorcraft_doc::{Effect, LineCap};
    let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true };
    let row = StrokeLayer { cap: LineCap::Round, effects: vec![shadow], ..StrokeLayer::new(Paint::solid(Color::BLACK), 4.0) };
    let look = Appearance { items: vec![AppearanceItem::Stroke(row)], ..Appearance::default() };
    let mut brush = auto_corner_brush(Some(CornerSource::AutoSliced), Some(CornerSource::AutoSliced));
    let BrushKind::Pattern(settings) = &mut brush.kind else { panic!("pattern brush") };
    settings.side = Node::path(NodeId(0), craft_geom::PathData::from_bezpath(&line(0.0, 0.0, 10.0, 0.0)), look);
    settings.side_frame = None;
    let mut track = line(0.0, 0.0, 50.0, 0.0);
    track.line_to((50.0, 50.0));
    let mut stroke = stroke(1.0);
    let wide_but_at_the_corner = vec![(0.0, 2.0, 2.0), (0.47, 2.0, 2.0), (0.5, 0.5, 0.5), (0.53, 2.0, 2.0), (1.0, 2.0, 2.0)];
    stroke.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: wide_but_at_the_corner }));
    let mut slices = 0;
    for piece in stroke_pieces(&Document::new(100.0, 100.0), &brush, &track, &stroke) {
        let NodeKind::Group { children, clip: true } = &piece.kind else { continue };
        let [art, mask] = children.as_slice() else { panic!("the art and the mask that shows it") };
        assert!(mask.is_clipping_path(), "the mask is on top");
        let shown = mask.geometric_bounds().expect("the mask has a box");
        for (path, st) in kept_strokes(&[(**art).clone()]) {
            slices += 1;
            let b = kurbo::Shape::bounding_box(&path);
            let (at, room, width) =
                if b.height() < 1e-6 { (b.x0, b.x0 - shown.x0, painted_width(&st, 0.0)) } else { (b.y1, shown.y1 - b.y1, painted_width(&st, 1.0)) };
            assert!(width > 4.0, "the stroke is wider at its seam at {at} than at the corner, got {width}");
            assert!(room >= width / 2.0 - 0.01, "the mask shows {room} pt past the seam at {at}, and the cap reaches {}", width / 2.0);
        }
    }
    assert_eq!(slices, 2, "a slice either side of the corner");
}

/// A stroke that a generated corner keeps is as wide at each seam as the side tile it meets.
#[test]
fn a_kept_stroke_of_a_generated_corner_meets_the_sides_at_their_width() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint};
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![]))));
    let along = StrokeLayer { gradient_mode: vectorcraft_doc::StrokeGradientMode::Along, ..StrokeLayer::new(paint, 4.0) };
    let look = Appearance { items: vec![AppearanceItem::Stroke(along)], ..Appearance::default() };
    let tile = Node::path(NodeId(0), craft_geom::PathData::from_bezpath(&line(0.0, 0.0, 10.0, 0.0)), look);
    let mut track = line(0.0, 0.0, 50.0, 0.0);
    track.line_to((50.0, 50.0));
    let mut stroke = stroke(1.0);
    stroke.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 0.25, 0.25), (1.0, 2.25, 2.25)] }));
    for source in AUTO {
        let mut brush = auto_corner_brush(Some(source), Some(source));
        let BrushKind::Pattern(settings) = &mut brush.kind else { panic!("pattern brush") };
        settings.side = tile.clone();
        settings.side_frame = None;
        let out = kept_strokes(&stroke_pieces(&Document::new(100.0, 100.0), &brush, &track, &stroke));
        // Each stroke's ends, with their distance along the track and their width.
        let ends: Vec<[(f64, f64); 2]> = out
            .iter()
            .map(|(path, st)| {
                let points: Vec<Point> = path.elements().iter().filter_map(kurbo::PathEl::end_point).collect();
                let along = |p: &Point| if p.y.abs() < 1e-6 { p.x } else { 50.0 + p.y };
                [(along(&points[0]), painted_width(st, 0.0)), (along(&points[points.len() - 1]), painted_width(st, 1.0))]
            })
            .collect();
        // The pieces of a corner end at it or within 3 pt of it; the other ends are seams.
        let seams: Vec<(f64, f64)> =
            ends.iter().flatten().copied().filter(|&(at, _)| at > 1e-6 && at < 100.0 - 1e-6 && (at - 50.0).abs() > 3.0).collect();
        assert!(seams.len() >= 4, "{source:?}: a corner has a side before and after it, got {ends:?}");
        for (at, width) in &seams {
            let want = 4.0 * (0.25 + 2.0 * at / 100.0);
            assert!(near(*width, want, 0.05), "{source:?}: {width} wide {at} pt along, not {want}");
            assert_eq!(seams.iter().filter(|q| near(q.0, *at, 1e-6)).count(), 2, "{source:?}: two pieces meet {at} pt along, got {ends:?}");
        }
    }
}

/// Outlining the stroke of profiled art leaves an unplaced gradient fill beside it unplaced, so the
/// gradient fits the art where the brush puts it and not where the source was drawn.
#[test]
fn a_gradient_fill_still_fits_the_art_when_its_stroke_is_outlined() {
    let gradient = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::new(vectorcraft_color::GradientKind::Linear, vec![]));
    let source = Node::path(
        NodeId(0),
        shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 4.0)),
        Appearance::basic(Paint::Gradient(Box::new(gradient)), Paint::solid(Color::BLACK), 1.0),
    );
    let mut stroke = stroke(1.0);
    stroke.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 0.5, 0.5), (1.0, 2.0, 2.0)] }));
    let pieces = stroke_pieces(&Document::new(100.0, 100.0), &art_brush(source, ArtScale::Stretch), &line(500.0, 500.0, 600.0, 500.0), &stroke);
    let [piece] = pieces.as_slice() else { panic!("one piece of art") };
    let [fill, outline] = piece.children().expect("the stroke is outlined beside the fill").as_slice() else { panic!("a fill and an outline") };
    let Some(Paint::Gradient(g)) = fill.appearance.fill().map(|f| &f.paint) else { panic!("gradient fill") };
    assert!(!g.is_placed(), "the gradient is placed at the source: {:?}", g.geom);
    assert!(outline.appearance.stroke().is_none() && outline.appearance.has_drawn_fill());
}

/// Art Brush Options: with Width on Pressure the art goes from Width at the lightest pen pressure
/// to the second width at the heaviest, along the stroke where the pen pressed; Fixed keeps Width.
#[test]
fn art_brush_width_follows_the_pressure() {
    let brush = |mode: Option<Variation>, max: Option<f64>| {
        let mut b = art_brush(rect_art(10.0, 4.0), ArtScale::Stretch);
        if let BrushKind::Art(a) = &mut b.kind {
            (a.width, a.width_mode, a.width_max) = (50.0, mode, max);
        }
        b
    };
    let bp = line(0.0, 0.0, 100.0, 0.0);
    let draw = |b: &Brush, st: &StrokeLayer| stroke_pieces(&Document::new(1.0, 1.0), b, &bp, st);
    let ramp = pressed(vec![(0.0, 0.0), (1.0, 1.0)]);
    // 4 pt art at 50 %: 1 pt either side at the lightest; at 300 %: 6 pt at the heaviest.
    let out = draw(&brush(Some(Variation::Pressure), Some(300.0)), &ramp);
    assert!(near(half_width(&out, 0.0, 1.0), 1.0, 0.1), "{}", half_width(&out, 0.0, 1.0));
    assert!(near(half_width(&out, 99.0, 100.0), 6.0, 0.1), "{}", half_width(&out, 99.0, 100.0));
    assert!(near(half_width(&out, 49.0, 51.0), 3.5, 0.15), "{}", half_width(&out, 49.0, 51.0));
    // The stroke weight scales it.
    let out = draw(&brush(Some(Variation::Pressure), Some(300.0)), &StrokeLayer { width: 2.0, ..ramp.clone() });
    assert!(near(half_width(&out, 99.0, 100.0), 12.0, 0.2), "{}", half_width(&out, 99.0, 100.0));
    // Without recorded pressure, half way between the two widths.
    assert!(near(bounds(&draw(&brush(Some(Variation::Pressure), Some(300.0)), &stroke(1.0))).height(), 7.0, 1e-6));
    // Fixed (or a definition without a mode) keeps Width, whatever the pressure and the second width.
    for (mode, max) in [(None, Some(300.0)), (None, None), (Some(Variation::Pressure), None)] {
        let out = draw(&brush(mode, max), &ramp);
        assert!(near(bounds(&out).height(), 2.0, 1e-6), "{mode:?} {max:?}: {:?}", bounds(&out));
    }
    // A stroke in the art takes the width at the middle of its path: 50 % and 300 % for an even
    // light and heavy pressure, 175 % without recorded pressure.
    let mut stroked = brush(Some(Variation::Pressure), Some(300.0));
    if let BrushKind::Art(a) = &mut stroked.kind {
        let mut bp = BezPath::new();
        bp.move_to((0.0, 0.0));
        bp.line_to((10.0, 0.0));
        a.art = Node::path(NodeId(0), craft_geom::PathData::from_bezpath(&bp), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0));
    }
    for (st, want) in [(pressed(vec![(0.0, 0.0), (1.0, 0.0)]), 1.0), (pressed(vec![(0.0, 1.0), (1.0, 1.0)]), 6.0), (stroke(1.0), 3.5)] {
        let out = draw(&stroked, &st);
        // It is drawn as its outline, which stretches with the art.
        let b = bounds(&out);
        assert!(kept_strokes(&out).is_empty() && near(b.width(), 100.0, 1e-3), "{want}: {b:?}");
        assert!(near(b.height(), want, 1e-3), "{want}: {b:?}");
    }
    // Stretch Between Guides: an end outside the guides keeps the proportions of the width at its
    // end of the stroke. A 2 pt marker at the start of 10 × 4 pt art (guides at 20 % and 80 %),
    // 100 % to 300 % wide: 2 pt long at the lightest pressure, 6 pt at the heaviest.
    let marker =
        Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, -1.0, 2.0, 1.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let mut spacer = rect_art(10.0, 4.0);
    spacer.appearance = Appearance::default().into();
    let art = Node::group(NodeId(0), vec![std::sync::Arc::new(spacer), std::sync::Arc::new(marker)]);
    let mut guided = art_brush(art, ArtScale::BetweenGuides { start: 0.2, end: 0.8 });
    if let BrushKind::Art(a) = &mut guided.kind {
        (a.width_mode, a.width_max) = (Some(Variation::Pressure), Some(300.0));
    }
    for (p, long) in [(0.0, 2.0), (1.0, 6.0)] {
        let out = draw(&guided, &pressed(vec![(0.0, p), (1.0, p)]));
        let m = out.first().and_then(|g| g.children()).and_then(|c| c.get(1)).and_then(|m| m.geometric_bounds());
        assert!(m.is_some_and(|m| near(m.x0, 0.0, 1e-6) && near(m.x1, long, 1e-6)), "{p}: {m:?}");
    }
    // A mode the width does not take is read as Fixed, and the second width is kept within range.
    let lib = parse_library(&serde_json::json!([
        {"name": "a", "type": "art", "art": rect_art(10.0, 4.0), "width_mode": "random", "width_max": 1e308},
        {"name": "b", "type": "art", "art": rect_art(10.0, 4.0), "width_mode": "pressure", "width_max": 0.0},
    ]));
    let [BrushKind::Art(a), BrushKind::Art(b)] = [&lib[0].kind, &lib[1].kind] else { panic!("{lib:?}") };
    assert_eq!((a.width_mode, a.width_max, b.width_mode, b.width_max), (None, Some(1000.0), Some(Variation::Pressure), Some(1.0)));
    // A brush without the new fields is written back without them.
    let plain = serde_json::to_value(art_brush(rect_art(10.0, 4.0), ArtScale::Stretch)).unwrap();
    assert!(plain.get("width_mode").is_none() && plain.get("width_max").is_none(), "{plain}");
}

/// Art Brush Options: Width on Tilt goes from Width with the pen lying flat to the second width
/// upright, and on Bearing or Rotation from Width at −180° to the second width at 180°, along the
/// stroke as the pen recorded it; each mode reads only its own input.
#[test]
fn art_brush_width_follows_tilt_bearing_and_rotation() {
    let brush = |mode: Variation| {
        let mut b = art_brush(rect_art(10.0, 4.0), ArtScale::Stretch);
        if let BrushKind::Art(a) = &mut b.kind {
            (a.width, a.width_mode, a.width_max) = (50.0, Some(mode), Some(300.0));
        }
        b
    };
    let bp = line(0.0, 0.0, 100.0, 0.0);
    let draw = |b: &Brush, st: &StrokeLayer| stroke_pieces(&Document::new(1.0, 1.0), b, &bp, st);
    // Tilt, upright at the start (300 %: 6 pt either side of 4 pt art) to flat at the end (50 %: 1 pt).
    let upright_to_flat = StrokeLayer { tilt: Some(vectorcraft_doc::PressureProfile { points: vec![(0.0, 0.0), (1.0, 1.0)] }), ..stroke(1.0) };
    let out = draw(&brush(Variation::Tilt), &upright_to_flat);
    assert!(near(half_width(&out, 0.0, 1.0), 6.0, 0.1), "{}", half_width(&out, 0.0, 1.0));
    assert!(near(half_width(&out, 99.0, 100.0), 1.0, 0.1), "{}", half_width(&out, 99.0, 100.0));
    assert!(near(half_width(&out, 49.0, 51.0), 3.5, 0.15), "{}", half_width(&out, 49.0, 51.0));
    // Bearing and Rotation: half way at 0°, a quarter of the way at −90°, three quarters at 90°.
    for (mode, angle, half) in [
        (Variation::Bearing, 0.0, 3.5),
        (Variation::Bearing, -90.0, 2.25),
        (Variation::Bearing, 90.0, 4.75),
        (Variation::Rotation, -90.0, 2.25),
        (Variation::Rotation, 90.0, 4.75),
    ] {
        let st = if mode == Variation::Bearing { posed(Some(0.5), Some(angle), None) } else { posed(None, None, Some(angle)) };
        let h = bounds(&draw(&brush(mode), &st)).height();
        assert!(near(h, 2.0 * half, 1e-6), "{mode:?} {angle}: {h}");
    }
    // Each mode reads its own input: without it (the pressure, or another of the pen's values
    // recorded instead), the art is half way between the two widths.
    let others = [
        (Variation::Tilt, posed(None, Some(90.0), Some(90.0))),
        (Variation::Tilt, pressed(vec![(0.0, 0.0), (1.0, 1.0)])),
        (Variation::Bearing, posed(Some(0.0), None, Some(90.0))),
        (Variation::Rotation, posed(Some(0.0), Some(90.0), None)),
        (Variation::Pressure, posed(Some(0.0), Some(90.0), Some(90.0))),
    ];
    for (mode, st) in others {
        let h = bounds(&draw(&brush(mode), &st)).height();
        assert!(near(h, 7.0, 1e-6), "{mode:?}: {h}");
    }
    // The pen's modes are kept when a definition is read, and Random is read as Fixed.
    let lib = parse_library(&serde_json::json!([
        {"name": "t", "type": "art", "art": rect_art(10.0, 4.0), "width_mode": "tilt", "width_max": 300.0},
        {"name": "b", "type": "art", "art": rect_art(10.0, 4.0), "width_mode": "bearing", "width_max": 300.0},
        {"name": "r", "type": "art", "art": rect_art(10.0, 4.0), "width_mode": "rotation", "width_max": 300.0},
        {"name": "x", "type": "art", "art": rect_art(10.0, 4.0), "width_mode": "random", "width_max": 300.0},
    ]));
    let modes: Vec<_> = lib.iter().map(|b| if let BrushKind::Art(a) = &b.kind { a.width_mode } else { None }).collect();
    assert_eq!(modes, [Some(Variation::Tilt), Some(Variation::Bearing), Some(Variation::Rotation), None]);
}

/// A pattern brush with `scale`, `scale_mode` and `scale_max`, its 10 × 4 pt side tile on `fit`.
fn scaled_pattern(fit: PatternFit, corners: bool, scale: f64, mode: Option<Variation>, max: Option<f64>) -> Brush {
    let mut b = pattern_brush(fit, corners);
    if let BrushKind::Pattern(p) = &mut b.kind {
        (p.scale, p.scale_mode, p.scale_max) = (scale, mode, max);
    }
    b
}

/// The bounds of each piece, left to right.
fn piece_spans(out: &[Node]) -> Vec<Rect> {
    let mut spans: Vec<Rect> = out.iter().filter_map(Node::geometric_bounds).collect();
    spans.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    spans
}

/// Pattern Brush Options: with Scale on Pressure the tiles go from Scale at the lightest pen
/// pressure to the second scale at the heaviest, taller and longer along the stroke where the pen
/// pressed harder, and each Fit still fits them to the path.
#[test]
fn pattern_brush_scale_follows_the_pressure() {
    let bp = line(0.0, 0.0, 200.0, 0.0);
    let draw = |b: &Brush, st: &StrokeLayer| stroke_pieces(&Document::new(1.0, 1.0), b, &bp, st);
    let ramp = pressed(vec![(0.0, 0.0), (1.0, 1.0)]);
    // 4 pt tall tiles at 50 %: 1 pt either side at the lightest; at 300 %: 6 pt at the heaviest.
    let out = draw(&scaled_pattern(PatternFit::Stretch, false, 50.0, Some(Variation::Pressure), Some(300.0)), &ramp);
    assert!(near(half_width(&out, 0.0, 1.0), 1.0, 0.1), "{}", half_width(&out, 0.0, 1.0));
    assert!(near(half_width(&out, 199.0, 200.0), 6.0, 0.2), "{}", half_width(&out, 199.0, 200.0));
    assert!(near(half_width(&out, 99.0, 101.0), 3.5, 0.2), "{}", half_width(&out, 99.0, 101.0));
    // Stretch to Fit fills the path, and the tiles grow longer along it.
    let spans = piece_spans(&out);
    assert!(near(bounds(&out).x0, 0.0, 1e-6) && near(bounds(&out).x1, 200.0, 1e-6), "{:?}", bounds(&out));
    assert!(spans.len() > 1 && spans.windows(2).all(|w| w[1].width() > w[0].width()), "{spans:?}");
    assert!(spans.last().unwrap().width() > 4.0 * spans[0].width(), "{spans:?}");
    // The stroke weight scales it.
    let out =
        draw(&scaled_pattern(PatternFit::Stretch, false, 50.0, Some(Variation::Pressure), Some(300.0)), &StrokeLayer { width: 2.0, ..ramp.clone() });
    assert!(near(half_width(&out, 199.0, 200.0), 12.0, 0.4), "{}", half_width(&out, 199.0, 200.0));
    // Without recorded pressure, half way between the two scales.
    let out = draw(&scaled_pattern(PatternFit::Stretch, false, 50.0, Some(Variation::Pressure), Some(300.0)), &stroke(1.0));
    assert!(near(bounds(&out).height(), 7.0, 1e-6), "{:?}", bounds(&out));
    // With an even pressure, Add Space with spacing places as many tiles as the one scale that
    // pressure gives: the spacing counts when the tiles are counted again.
    let even = pressed(vec![(0.0, 0.5), (1.0, 0.5)]);
    let spaced = |mode: Option<Variation>, max: Option<f64>| {
        let mut b = scaled_pattern(PatternFit::AddSpace, false, if max.is_some() { 50.0 } else { 100.0 }, mode, max);
        if let BrushKind::Pattern(p) = &mut b.kind {
            p.spacing = 100.0;
        }
        piece_spans(&draw(&b, &even)).len()
    };
    assert_eq!(spaced(Some(Variation::Pressure), Some(150.0)), spaced(None, None));
    // With spacing, Stretch to Fit still fills the path and Approximate Path still centers the
    // tiles, with the gaps between them counted and none after the last.
    for fit in [PatternFit::Stretch, PatternFit::Approximate] {
        let mut b = scaled_pattern(fit, false, 50.0, Some(Variation::Pressure), Some(300.0));
        if let BrushKind::Pattern(p) = &mut b.kind {
            p.spacing = 50.0;
        }
        let spans = piece_spans(&draw(&b, &ramp));
        let (first, last) = (spans[0], spans[spans.len() - 1]);
        assert!(spans.len() > 1 && near((first.x0 + last.x1) / 2.0, 100.0, 0.01), "{fit:?}: {spans:?}");
        if fit == PatternFit::Stretch {
            assert!(near(first.x0, 0.0, 1e-6) && near(last.x1, 200.0, 1e-6), "{spans:?}");
        }
    }
    // Add Space to Fit keeps the tiles apart within the path; Approximate Path centers them on it.
    for fit in [PatternFit::AddSpace, PatternFit::Approximate] {
        let out = draw(&scaled_pattern(fit, false, 50.0, Some(Variation::Pressure), Some(300.0)), &ramp);
        let spans = piece_spans(&out);
        assert!(spans.len() > 1 && spans.windows(2).all(|w| w[1].x0 >= w[0].x1 - 1e-6), "{fit:?}: {spans:?}");
        assert!(spans.windows(2).all(|w| w[1].width() > w[0].width()), "{fit:?}: {spans:?}");
        let (first, last) = (spans[0], spans[spans.len() - 1]);
        if fit == PatternFit::AddSpace {
            assert!(first.x0 >= -1e-6 && last.x1 <= 200.0 + 1e-6, "{spans:?}");
        } else {
            assert!(near((first.x0 + last.x1) / 2.0, 100.0, 0.01), "{spans:?}");
        }
    }
}

/// Pattern Brush Options: Scale on Tilt, Bearing, Rotation or Stylus Wheel reads only its own
/// input, half way without it; Fixed, a mode without a second scale and equal scales draw as a
/// brush without the setting does.
#[test]
fn pattern_brush_scale_follows_tilt_bearing_rotation_and_the_wheel() {
    let bp = line(0.0, 0.0, 100.0, 0.0);
    let draw = |b: &Brush, st: &StrokeLayer| stroke_pieces(&Document::new(1.0, 1.0), b, &bp, st);
    let brush = |mode: Variation| scaled_pattern(PatternFit::Stretch, false, 50.0, Some(mode), Some(300.0));
    let wheel = |v: f64| StrokeLayer { wheel: Some(vectorcraft_doc::PressureProfile { points: vec![(0.0, v), (1.0, v)] }), ..stroke(1.0) };
    // 4 pt tiles: 2 pt tall at 50 %, 12 pt at 300 %.
    for (mode, st, height) in [
        (Variation::Tilt, posed(Some(0.0), None, None), 12.0),
        (Variation::Tilt, posed(Some(1.0), None, None), 2.0),
        (Variation::Bearing, posed(Some(0.5), Some(90.0), None), 9.5),
        (Variation::Rotation, posed(None, None, Some(-90.0)), 4.5),
        (Variation::StylusWheel, wheel(1.0), 12.0),
        (Variation::StylusWheel, wheel(0.0), 2.0),
        // Without its own input, half way.
        (Variation::Tilt, posed(None, Some(90.0), Some(90.0)), 7.0),
        (Variation::Bearing, posed(Some(0.0), None, Some(90.0)), 7.0),
        (Variation::Rotation, posed(Some(0.0), Some(90.0), None), 7.0),
        (Variation::StylusWheel, pressed(vec![(0.0, 1.0), (1.0, 1.0)]), 7.0),
        (Variation::Pressure, posed(Some(0.0), Some(90.0), Some(90.0)), 7.0),
    ] {
        let h = bounds(&draw(&brush(mode), &st)).height();
        assert!(near(h, height, 1e-6), "{mode:?}: {h}");
    }
    // Fixed, a mode without a second scale, and a second scale equal to the first draw what the
    // brush draws without them.
    let ramp = pressed(vec![(0.0, 0.0), (1.0, 1.0)]);
    let plain = draw(&scaled_pattern(PatternFit::Stretch, true, 50.0, None, None), &ramp);
    for (mode, max) in [(None, Some(300.0)), (Some(Variation::Pressure), None), (Some(Variation::Pressure), Some(50.0))] {
        assert_eq!(draw(&scaled_pattern(PatternFit::Stretch, true, 50.0, mode, max), &ramp), plain, "{mode:?} {max:?}");
    }
    let saved = serde_json::to_value(scaled_pattern(PatternFit::Stretch, false, 50.0, None, None)).unwrap();
    assert!(saved.get("scale_mode").is_none() && saved.get("scale_max").is_none(), "{saved}");
    // A mode the scale does not take is read as Fixed, and the second scale is kept within range.
    let lib = parse_library(&serde_json::json!([
        {"name": "a", "type": "pattern", "side": rect_art(10.0, 4.0), "scale_mode": "random", "scale_max": 1e308},
        {"name": "b", "type": "pattern", "side": rect_art(10.0, 4.0), "scale_mode": "stylusWheel", "scale_max": 0.0},
    ]));
    let [BrushKind::Pattern(a), BrushKind::Pattern(b)] = [&lib[0].kind, &lib[1].kind] else { panic!("{lib:?}") };
    assert_eq!((a.scale_mode, a.scale_max, b.scale_mode, b.scale_max), (None, Some(10000.0), Some(Variation::StylusWheel), Some(1.0)));
    // A stroke sets its own mode and second scale.
    let mut own = serde_json::Map::new();
    own.insert("scale_mode".into(), serde_json::json!("pressure"));
    own.insert("scale_max".into(), serde_json::json!(300.0));
    let edited = scaled_pattern(PatternFit::Stretch, false, 100.0, None, None).with_stroke_options(&own).unwrap();
    assert!(matches!(&edited.kind, BrushKind::Pattern(p) if p.scale_range() == (100.0, 300.0)), "{edited:?}");
}

/// A pattern brush whose scale follows the pen keeps its start, end and corner tiles at the scale
/// where they are, on open and closed paths, and stays finite at the ends of the scale's range.
#[test]
fn pattern_brush_scale_from_the_pen_places_start_end_and_corner_tiles() {
    let ramp = pressed(vec![(0.0, 0.0), (1.0, 1.0)]);
    let doc = Document::new(1.0, 1.0);
    // Start and end tiles, 6 × 4 pt: the start tile at the light end is smaller than the end tile.
    let mut ends = scaled_pattern(PatternFit::Stretch, false, 50.0, Some(Variation::Pressure), Some(300.0));
    if let BrushKind::Pattern(p) = &mut ends.kind {
        (p.start, p.end) = (Some(rect_art(6.0, 4.0)), Some(rect_art(6.0, 4.0)));
    }
    let out = stroke_pieces(&doc, &ends, &line(0.0, 0.0, 200.0, 0.0), &ramp);
    let (start, end) = (out[0].geometric_bounds().unwrap(), out[1].geometric_bounds().unwrap());
    assert!(near(start.x0, 0.0, 1e-6) && near(end.x1, 200.0, 1e-6), "{start:?} {end:?}");
    assert!(start.width() < 3.5 && end.width() > 17.0 && start.height() < end.height() / 4.0, "{start:?} {end:?}");
    // A closed rectangle with corner tiles, on each Fit, and the scale's range at its ends.
    let mut rect = BezPath::new();
    rect.move_to((0.0, 0.0));
    rect.line_to((100.0, 0.0));
    rect.line_to((100.0, 60.0));
    rect.line_to((0.0, 60.0));
    rect.close_path();
    for fit in [PatternFit::Stretch, PatternFit::AddSpace, PatternFit::Approximate] {
        for (scale, max) in [(50.0, 300.0), (1.0, 10000.0), (10000.0, 1.0)] {
            for bp in [&rect, &line(0.0, 0.0, 3.0, 0.0)] {
                let b = scaled_pattern(fit, true, scale, Some(Variation::Pressure), Some(max));
                let out = stroke_pieces(&doc, &b, bp, &ramp);
                assert!(!out.is_empty(), "{fit:?} {scale} {max}");
                let r = bounds(&out);
                assert!([r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite()), "{fit:?} {scale} {max}: {r:?}");
            }
        }
    }
    // On the rectangle the corner tiles grow with the pressure: the first corner's tile is smaller
    // than the last one's.
    let b = scaled_pattern(PatternFit::Stretch, true, 50.0, Some(Variation::Pressure), Some(300.0));
    let out = stroke_pieces(&doc, &b, &rect, &ramp);
    let fixed = stroke_pieces(&doc, &scaled_pattern(PatternFit::Stretch, true, 50.0, None, None), &rect, &ramp);
    assert_ne!(out, fixed);
    let corner = |n: &Node| n.geometric_bounds().map_or(0.0, |r| r.width().max(r.height()));
    let corners: Vec<f64> = out.iter().take(4).map(corner).collect();
    assert!(corners[0] < corners[3], "{corners:?}");
    // The side tiles start half the corner tile beside them away from the corner: 1.5 pt from the
    // first corner, where the 6 pt corner tile is drawn at 50 %, not half the largest corner tile.
    let first_side = out.get(4).and_then(Node::geometric_bounds);
    assert!(first_side.is_some_and(|r| near(r.x0, 1.5, 1e-3)), "{first_side:?}");
}

/// A start or end tile whose scale follows the pen is placed where it is as long as the scale at
/// its middle, even when the scale rises again further along and the tile would not fit at the
/// whole run's length.
#[test]
fn pattern_brush_scale_from_the_pen_fits_start_and_end_tiles_where_the_scale_falls_back() {
    let doc = Document::new(1.0, 1.0);
    let bp = line(0.0, 0.0, 100.0, 0.0);
    // From 100 % to 10000 %: 300 % from 5 to 20 pt, 10000 % from 50 pt on; mirrored for the end.
    let q = 2.0 / 99.0;
    for (start, points, span) in [
        (true, vec![(0.0, 0.0), (0.05, q), (0.2, q), (0.5, 1.0), (1.0, 1.0)], (0.0, 18.0)),
        (false, vec![(0.0, 1.0), (0.5, 1.0), (0.8, q), (0.95, q), (1.0, 0.0)], (82.0, 100.0)),
    ] {
        let mut b = scaled_pattern(PatternFit::Stretch, false, 100.0, Some(Variation::Pressure), Some(10000.0));
        if let BrushKind::Pattern(p) = &mut b.kind {
            let tile = Some(rect_art(6.0, 4.0));
            (p.start, p.end) = if start { (tile, None) } else { (None, tile) };
        }
        // The 6 pt tile at 300 %: 18 pt long, its middle where the scale is 300 %.
        let out = stroke_pieces(&doc, &b, &bp, &pressed(points));
        let r = out.first().and_then(Node::geometric_bounds);
        assert!(r.is_some_and(|r| near(r.x0, span.0, 1e-6) && near(r.x1, span.1, 1e-6)), "start {start}: {r:?}");
    }
    // 400 % at the start, 100 % from 15 to 20 pt, 400 % from 40 pt on, mirrored for the end: a 30 pt
    // tile at 100 % fits at its middle, although at the scale at its first length's middle it is as
    // long as that length.
    for (start, points, span) in [
        (true, vec![(0.0, 1.0), (0.15, 0.0), (0.2, 0.0), (0.4, 1.0), (1.0, 1.0)], (0.0, 30.0)),
        (false, vec![(0.0, 1.0), (0.6, 1.0), (0.8, 0.0), (0.85, 0.0), (1.0, 1.0)], (70.0, 100.0)),
    ] {
        let mut b = scaled_pattern(PatternFit::Stretch, false, 100.0, Some(Variation::Pressure), Some(400.0));
        if let BrushKind::Pattern(p) = &mut b.kind {
            let tile = Some(rect_art(30.0, 4.0));
            (p.start, p.end) = if start { (tile, None) } else { (None, tile) };
        }
        let out = stroke_pieces(&doc, &b, &bp, &pressed(points));
        let r = out.first().and_then(Node::geometric_bounds);
        assert!(r.is_some_and(|r| near(r.x0, span.0, 1e-6) && near(r.x1, span.1, 1e-6)), "start {start}: {r:?}");
    }
}

/// How far from y = 0 the outlines under `nodes` reach where they cross the vertical line at `x`.
fn reach_at(nodes: &[Node], x: f64) -> f64 {
    let mut reach = 0.0f64;
    for n in nodes {
        n.walk(&mut |c| {
            for sp in c.path_data().into_iter().flat_map(|p| &p.subpaths) {
                for i in 0..sp.segment_count() {
                    let s = sp.segment(i);
                    let (a, b, c, d) = (s.p0.x, s.p1.x, s.p2.x, s.p3.x);
                    let roots = kurbo::common::solve_cubic(a - x, 3.0 * (b - a), 3.0 * (c - 2.0 * b + a), d - 3.0 * c + 3.0 * b - a);
                    for t in roots.into_iter().filter(|t| (-1e-9..=1.0 + 1e-9).contains(t)) {
                        reach = reach.max(kurbo::ParamCurve::eval(&s, t.clamp(0.0, 1.0)).y.abs());
                    }
                }
            }
        });
    }
    reach
}

/// A pattern tile whose scale follows the pen is as tall as the scale at a short peak of the
/// pressure, even where the peak falls between the positions the bent outline is checked at.
#[test]
fn pattern_brush_scale_from_the_pen_keeps_a_short_peak() {
    let doc = Document::new(1.0, 1.0);
    let b = scaled_pattern(PatternFit::Stretch, false, 100.0, Some(Variation::Pressure), Some(300.0));
    // One 10 × 4 pt tile on a 10 pt path: 100 % (2 pt either side) but for a peak at 2.2 pt, where
    // the scale reaches 300 % (6 pt either side).
    let peak = pressed(vec![(0.0, 0.0), (0.21, 0.0), (0.22, 1.0), (0.23, 0.0), (1.0, 0.0)]);
    let out = stroke_pieces(&doc, &b, &line(0.0, 0.0, 10.0, 0.0), &peak);
    // At the peak 300 %, half way up it 200 %, and 100 % on either side of it.
    for (x, want) in [(2.2, 6.0), (2.15, 4.0), (2.25, 4.0), (1.0, 2.0), (2.05, 2.0), (2.4, 2.0), (8.0, 2.0)] {
        assert!(near(reach_at(&out, x), want, 0.05), "at {x} pt: {} pt either side, not {want}", reach_at(&out, x));
    }
}

/// An art brush whose width follows the pen is as wide as the pen gives at a short peak of the
/// pressure, even where the peak falls between the positions the bent outline is checked at.
#[test]
fn art_brush_width_from_the_pen_keeps_a_short_peak() {
    let mut b = art_brush(rect_art(10.0, 4.0), ArtScale::Stretch);
    if let BrushKind::Art(a) = &mut b.kind {
        (a.width, a.width_mode, a.width_max) = (100.0, Some(Variation::Pressure), Some(300.0));
    }
    // 4 pt art on a 100 pt path: 2 pt either side but for a peak at 22 pt, where it is 6 pt.
    let peak = pressed(vec![(0.0, 0.0), (0.21, 0.0), (0.22, 1.0), (0.23, 0.0), (1.0, 0.0)]);
    let out = stroke_pieces(&Document::new(1.0, 1.0), &b, &line(0.0, 0.0, 100.0, 0.0), &peak);
    for (x, want) in [(22.0, 6.0), (21.5, 4.0), (22.5, 4.0), (10.0, 2.0), (20.5, 2.0), (24.0, 2.0), (80.0, 2.0)] {
        assert!(near(reach_at(&out, x), want, 0.05), "at {x} pt: {} pt either side, not {want}", reach_at(&out, x));
    }
}

/// A pen recording sampled many times along a straight ramp draws as many anchors as the ramp's
/// two ends do: samples that leave the scale on the same straight course are not split at.
#[test]
fn pen_samples_on_a_straight_ramp_add_no_anchors() {
    let doc = Document::new(1.0, 1.0);
    let bp = line(0.0, 0.0, 1000.0, 0.0);
    let ramp = |n: usize| pressed((0..=n).map(|i| (i as f64 / n as f64, i as f64 / n as f64)).collect());
    let anchors = |out: &[Node]| {
        let mut count = 0;
        for n in out {
            n.walk(&mut |c| count += c.path_data().map_or(0, |p| p.subpaths.iter().map(|s| s.anchors.len()).sum::<usize>()));
        }
        count
    };
    let pattern = scaled_pattern(PatternFit::Stretch, false, 50.0, Some(Variation::Pressure), Some(300.0));
    let mut art = art_brush(rect_art(10.0, 4.0), ArtScale::Stretch);
    if let BrushKind::Art(a) = &mut art.kind {
        (a.width, a.width_mode, a.width_max) = (50.0, Some(Variation::Pressure), Some(300.0));
    }
    for b in [&pattern, &art] {
        let (few, many) = (stroke_pieces(&doc, b, &bp, &ramp(1)), stroke_pieces(&doc, b, &bp, &ramp(2000)));
        assert_eq!(anchors(&many), anchors(&few), "{}", b.name);
    }
}

/// On a closed path, a tile that Approximate Path starts before the path's start takes the scale
/// recorded at the end of the stroke there, where the tile is drawn.
#[test]
fn pattern_brush_scale_from_the_pen_wraps_before_a_closed_paths_start() {
    let doc = Document::new(1.0, 1.0);
    let b = scaled_pattern(PatternFit::Approximate, false, 50.0, Some(Variation::Pressure), Some(300.0));
    // Light over the first 90 % of the stroke, heavy at its end.
    let st = pressed(vec![(0.0, 0.0), (0.9, 0.0), (1.0, 1.0)]);
    let mut before = 0;
    for r in (100..=120).map(f64::from) {
        // A circle of radius `r` as 720 sides, from (r, 0) on towards +y.
        let mut bp = BezPath::new();
        bp.move_to((r, 0.0));
        for i in 1..720 {
            let a = std::f64::consts::TAU * f64::from(i) / 720.0;
            bp.line_to((r * a.cos(), r * a.sin()));
        }
        bp.close_path();
        let out = stroke_pieces(&doc, &b, &bp, &st);
        let Some(first) = out.first().and_then(Node::geometric_bounds) else { panic!("{r}: no tiles") };
        if first.y0 < -0.5 {
            // The 4 pt tall tile is 2 pt tall at the light 50 % and nearly 12 pt at the heavy end.
            before += 1;
            assert!(first.x1 > r + 3.0, "{r}: {first:?}");
        }
    }
    assert!(before > 0, "no first tile starts before the path's start");
}

/// On a closed path, a tile over the path's start follows the scale on both sides of the start,
/// even when the scale is the same at the tile's ends, its middle and every pen sample within it.
#[test]
fn pattern_brush_scale_from_the_pen_changes_where_a_closed_path_wraps_round() {
    let doc = Document::new(1.0, 1.0);
    let mut b = scaled_pattern(PatternFit::Approximate, false, 100.0, Some(Variation::Pressure), Some(300.0));
    if let BrushKind::Pattern(p) = &mut b.kind {
        p.side = rect_art(54.0, 4.0);
    }
    // A closed path 256 pt long without corners, from (0, 0) along +x: its sides in each quarter
    // turn, and the same turned three more times.
    let quarter = [(28.0, 0.0), (12.0, 5.0), (4.0, 3.0), (3.0, 4.0), (5.0, 12.0)];
    let mut bp = BezPath::new();
    let mut at = (0.0, 0.0);
    bp.move_to(at);
    for turn in 0..4 {
        for &(x, y) in &quarter {
            let (dx, dy) = match turn {
                0 => (x, y),
                1 => (-y, x),
                2 => (-x, -y),
                _ => (y, -x),
            };
            at = (at.0 + dx, at.1 + dy);
            if at != (0.0, 0.0) {
                bp.line_to(at);
            }
        }
    }
    bp.close_path();
    // 100 % up to 4 pt before the end, rising to 300 % at the end. Approximate Path places five
    // 54 pt tiles, the first from 7 pt before the start: at 100 % at both its ends, its middle and
    // the samples at 4 pt before the start and at the start, but larger from 4 pt before it.
    let st = pressed(vec![(0.0, 0.0), (252.0 / 256.0, 0.0), (1.0, 1.0)]);
    let out = stroke_pieces(&doc, &b, &bp, &st);
    let Some(first) = out.first().and_then(Node::geometric_bounds) else { panic!("no tiles") };
    // The 4 pt tall tile is 2 pt either side of the path at 100 %, and 5 pt at 1 pt before the
    // start, where the scale is 250 %.
    assert!(first.y0 < -3.5, "{first:?}");
}

/// Definitions from files and commands are kept within their ranges.
#[test]
fn sanitize_keeps_values_within_their_ranges() {
    let mut v = serde_json::to_value(sized_scatter(1e308, -1e308, Variation::Random)).unwrap();
    v["rotation"] = serde_json::json!([720.0, -1e300]);
    v["scatter"] = serde_json::json!([5000.0, 0.0]);
    let lib = parse_library(&serde_json::json!([
        v,
        {"name": "a", "type": "art", "art": rect_art(10.0, 4.0), "width": 1e308, "scale": {"mode": "betweenGuides", "start": -3.0, "end": 9.0}},
        {"name": "p", "type": "pattern", "side": rect_art(10.0, 4.0), "scale": 0.0, "spacing": -5.0},
        {"name": "c", "type": "calligraphic", "angle": 400.0, "roundness": -1.0, "size": 1e9, "variation": [1e9, -1.0, 2.0]},
        {"name": "b", "type": "bristle", "size": 0.0, "length": 1000.0, "density": 0.0},
    ]));
    let [s, a, p, c, b] = lib.as_slice() else { panic!("{lib:?}") };
    let BrushKind::Scatter(s) = &s.kind else { panic!() };
    assert_eq!((s.size, s.rotation, s.scatter), ((10000.0, 1.0), (180.0, -180.0), (1000.0, 0.0)));
    let BrushKind::Art(a) = &a.kind else { panic!() };
    assert_eq!((a.width, a.scale), (1000.0, ArtScale::BetweenGuides { start: 0.0, end: 1.0 }));
    let BrushKind::Pattern(p) = &p.kind else { panic!() };
    assert_eq!((p.scale, p.spacing), (1.0, 0.0));
    let BrushKind::Calligraphic(c) = &c.kind else { panic!() };
    assert_eq!((c.angle, c.roundness, c.size, c.variation), (180.0, 0.0, 1296.0, [180.0, 0.0, 2.0]));
    let BrushKind::Bristle(b) = &b.kind else { panic!() };
    assert_eq!((b.size, b.length, b.density), (0.1, 300.0, 1.0));
}

/// Brush art of type in `style` with `space_before` above it: once in a group and once in the
/// opacity mask of a rectangle beside it.
fn grouped_and_masked_type(style: &CharStyle, space_before: f64) -> Node {
    let text = |id| {
        let mut t = TextObject::point(Point::ZERO, "abc", style.clone());
        t.para.space_before = space_before;
        Node::new(NodeId(id), NodeKind::Text(Box::new(t)))
    };
    let masked = rect_art(10.0, 4.0).with_mask(Some(Box::new(OpacityMask::new(text(2), true))));
    Node::group(NodeId(3), vec![Arc::new(text(1)), Arc::new(masked)])
}

/// A stored library whose Scatter and Art brushes hold `art`, and whose Pattern brush holds it in
/// each of its five tiles.
fn library_of(art: &Node) -> serde_json::Value {
    json!([
        {"name": "s", "type": "scatter", "art": art},
        {"name": "a", "type": "art", "art": art},
        {"name": "p", "type": "pattern", "side": art, "outer_corner": art, "inner_corner": art, "start": art, "end": art},
    ])
}

/// The type in a stored brush's art opens with its values within their ranges, in every place a
/// brush holds art and in the opacity masks there.
#[test]
fn type_in_stored_brush_art_is_kept_within_its_ranges() {
    use vectorcraft_doc::MAX_COORD;

    let style = CharStyle { size: -4.0, h_scale: 1e9, aki_left: 5000.0, small_caps: Some(500.0), ..Default::default() };
    let mut doc = Document::new(100.0, 100.0);
    doc.unknown.insert(DOC_KEY.into(), library_of(&grouped_and_masked_type(&style, 1e12)));
    let mut found = 0;
    for brush in library(&doc) {
        for art in brush.art() {
            vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| {
                if let NodeKind::Text(t) = &n.kind {
                    found += 1;
                    let st = &t.runs[0].style;
                    let kept = (st.size, st.h_scale, st.aki_left, st.small_caps, t.para.space_before);
                    let want = (CharStyle::default().size, MAX_COORD, vectorcraft_doc::text::MAX_AKI, Some(200.0), MAX_COORD);
                    assert_eq!(kept, want, "{}", brush.name);
                }
            });
        }
    }
    // Two texts in each of the seven pieces of art.
    assert_eq!(found, 14);
}

/// Values within their ranges come out of a stored brush's art exactly as they were saved.
#[test]
fn type_in_range_in_stored_brush_art_stays_exact() {
    let style = CharStyle { size: 12.345, h_scale: 87.5, aki_left: 125.5, small_caps: Some(71.25), ..Default::default() };
    let art = grouped_and_masked_type(&style, 3.75);
    let lib = parse_library(&library_of(&art));
    let kept: Vec<&Node> = lib.iter().flat_map(Brush::art).collect();
    assert_eq!(kept, [&art; 7]);
}

/// A stroke's own brush options change the brush's settings and leave its art shared with the
/// brush in the library.
#[test]
fn stroke_options_leave_the_brush_art_shared() {
    let brush = art_brush(grouped_and_masked_type(&CharStyle::default(), 0.0), ArtScale::Stretch);
    let own = brush.with_stroke_options(json!({"width": 1e9}).as_object().unwrap()).unwrap();
    let BrushKind::Art(a) = &own.kind else { panic!("an art brush") };
    assert_eq!(a.width, ArtBrush::WIDTH_RANGE.1);
    let (before, after) = (brush.art()[0].children().unwrap(), a.art.children().unwrap());
    assert_eq!(before.len(), after.len());
    assert!(Arc::ptr_eq(&before[0], &after[0]) && Arc::ptr_eq(&before[1], &after[1]));
}

/// Hue Shift's key colour defaults to the art's most used colour.
#[test]
fn art_colors_list_the_most_used_first() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let path =
        |c: Color| Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::basic(Paint::solid(c), Paint::None, 0.0));
    let g = Node::group(NodeId(0), vec![Arc::new(path(red)), Arc::new(path(blue)), Arc::new(path(blue))]);
    assert_eq!(art_colors([&g]), vec![blue, red]);
    // Type counts its characters' fills and drawn strokes.
    let text = type_art(Paint::solid(red), Paint::solid(red));
    let g = Node::group(NodeId(0), vec![Arc::new(path(blue)), Arc::new(text.clone())]);
    assert_eq!(art_colors([&g]), vec![red, blue]);
    let NodeKind::Text(mut t) = text.kind else { panic!("not type") };
    t.runs[0].style.stroke_width = 0.0;
    let text = Node::new(NodeId(0), NodeKind::Text(t));
    let g = Node::group(NodeId(0), vec![Arc::new(text), Arc::new(path(blue)), Arc::new(path(blue))]);
    assert_eq!(art_colors([&g]), vec![blue, red], "a stroke 0 wide is not counted");
    let b = defaults().iter().find(|b| b.name == "Chain").unwrap();
    assert_eq!(b.art().len(), 3, "the side and both corner tiles");
    assert!(calli(0.0, 100.0, 3.0).art().is_empty());
}

/// A Hue Shift definition without a key color takes the art's most used color, or black when the
/// art has no solid color; a key that is given is kept.
#[test]
fn hue_shift_without_a_key_takes_the_most_used_art_color() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let path = |fill: Paint| Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::basic(fill, Paint::None, 0.0));
    let art = Node::group(NodeId(0), vec![Arc::new(path(Paint::solid(red))), Arc::new(path(Paint::solid(blue))), Arc::new(path(Paint::solid(blue)))]);
    let lib = parse_library(&serde_json::json!([
        {"name": "s", "type": "scatter", "art": art, "colorization": {"method": "hueShift"}},
        {"name": "a", "type": "art", "art": art, "colorization": {"method": "hueShift", "key": null}},
        {"name": "p", "type": "pattern", "side": art, "colorization": {"method": "hueShift", "key": red}},
        {"name": "n", "type": "art", "art": path(Paint::None), "colorization": {"method": "hueShift"}},
    ]));
    let keys: Vec<(&str, Colorization)> = lib.iter().map(|b| (b.name.as_str(), b.kind.colorization())).collect();
    assert_eq!(
        keys,
        vec![
            ("s", Colorization::HueShift { key: blue }),
            ("a", Colorization::HueShift { key: blue }),
            ("p", Colorization::HueShift { key: red }),
            ("n", Colorization::HueShift { key: Color::BLACK }),
        ]
    );
}

/// Brush pieces draw no brushed stroke, also not by name: a symbol instance whose art is brushed
/// is left out, a pattern paint whose tile is brushed becomes no paint, and plain ones stay.
#[test]
fn pieces_leave_out_what_draws_a_brushed_stroke_by_name() {
    use vectorcraft_doc::{PatternDef, Symbol};
    let mut doc = Document::new(100.0, 100.0);
    let mut brushed = rect_art(10.0, 4.0);
    brushed.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(StrokeLayer { brush: Some("s".into()), ..stroke(1.0) }));
    for (name, art) in [("plain", rect_art(10.0, 4.0)), ("brushed", brushed)] {
        doc.symbols.push(Symbol { dynamic: false, name: name.into(), art: std::sync::Arc::new(art.clone()) });
        doc.patterns.push(PatternDef::new(name, vec![std::sync::Arc::new(art)]));
    }
    let instance = |symbol: &str| Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: symbol.into(), xf: craft_geom::Affine::IDENTITY });
    let painted = |pattern: &str| {
        let fill = Paint::Pattern { pattern: pattern.into(), xf: craft_geom::Affine::IDENTITY };
        Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 4.0)), Appearance::basic(fill, Paint::None, 0.0))
    };
    let art = Node::group(NodeId(0), [instance("plain"), instance("brushed"), painted("plain"), painted("brushed")].map(std::sync::Arc::new).into());
    let b = Brush { name: "s".into(), kind: BrushKind::Scatter(Scatter { art, colorization: Colorization::None, ..Default::default() }) };
    store(&mut doc, std::slice::from_ref(&b));
    let out = stroke_pieces(&doc, &b, &line(0.0, 0.0, 100.0, 0.0), &stroke(1.0));
    assert!(!out.is_empty());
    for piece in &out {
        let children = piece.children().unwrap();
        let symbols: Vec<&str> = children
            .iter()
            .filter_map(|c| if let NodeKind::SymbolInstance { symbol, .. } = &c.kind { Some(symbol.as_str()) } else { None })
            .collect();
        assert_eq!(symbols, ["plain"]);
        let fills: Vec<Paint> =
            children.iter().filter(|c| c.path_data().is_some()).filter_map(|c| c.appearance.fill().map(|f| f.paint.clone())).collect();
        assert_eq!(fills, [Paint::Pattern { pattern: "plain".into(), xf: craft_geom::Affine::IDENTITY }, Paint::None]);
    }
}

#[test]
fn materialized_brush_stamp_keeps_symbols_beyond_structural_depth() {
    let mut doc = Document::new(20.0, 20.0);
    doc.setup.discard_white_overprint = true;
    let mut stamp = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let mut symbols = std::collections::BTreeMap::new();
    for depth in (0..=vectorcraft_doc::MAX_DEPTH).rev() {
        let symbol = depth.to_string();
        symbols.insert(symbol.clone(), Arc::new(stamp));
        stamp = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol, xf: Affine::IDENTITY });
    }
    let plate = vectorcraft_doc::BrushPlate::with_source_symbols(|_| {}, Some(vectorcraft_doc::overprint::DiscardWhite::of(&doc)), symbols);
    let mut limited = stamp.clone();
    let mut used = 0;
    let mut budget = BrushSymbolBudget::new(&mut used, vectorcraft_doc::MAX_SYMBOL_NODES);
    budget.depth_limit = 1;
    materialize_brush_symbols(&mut limited, &doc, &plate, &mut budget, true, 0);
    assert!(limited.visible && !limited.children().unwrap()[0].visible);
    assert!(budget.left_out);

    let mut used = 0;
    let mut budget = BrushSymbolBudget::new(&mut used, vectorcraft_doc::MAX_SYMBOL_NODES);
    materialize_brush_symbols(&mut stamp, &doc, &plate, &mut budget, true, 0);
    assert!(!budget.left_out);

    let mut art = &stamp;
    for _ in 0..=vectorcraft_doc::MAX_DEPTH {
        assert!(art.visible);
        art = &art.children().unwrap()[0];
    }
    assert!(art.visible && art.path_data().is_some());
}

/// The group that replaces a symbol instance in a brush stamp takes its effects without its
/// Pathfinder effect, which does nothing on an instance.
#[test]
fn materialized_brush_symbols_leave_out_an_instances_pathfinder_effect() {
    let mut doc = Document::new(20.0, 20.0);
    doc.setup.discard_white_overprint = true;
    let symbols = std::collections::BTreeMap::from([("S".to_string(), Arc::new(rect_art(10.0, 4.0)))]);
    let plate = vectorcraft_doc::BrushPlate::with_source_symbols(|_| {}, Some(vectorcraft_doc::overprint::DiscardWhite::of(&doc)), symbols);
    let mut stamp = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
    for id in ["pathfinder.add", "stylize.dropShadow"] {
        stamp.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params: json!({}), visible: true });
    }
    let mut used = 0;
    let mut budget = BrushSymbolBudget::new(&mut used, vectorcraft_doc::MAX_SYMBOL_NODES);
    materialize_brush_symbols(&mut stamp, &doc, &plate, &mut budget, true, 0);
    assert!(matches!(stamp.kind, NodeKind::Group { .. }));
    assert_eq!(stamp.appearance.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["stylize.dropShadow"]);
}

/// A symbol instance at the root of an opacity mask is filtered like one among the children: when
/// its symbol draws a brushed stroke the mask goes (it would run the brush again from inside the
/// mask, without end), and a mask whose root symbol is plain stays.
#[test]
fn pieces_leave_out_a_mask_whose_root_draws_a_brushed_stroke() {
    use vectorcraft_doc::{OpacityMask, Symbol};
    let mut doc = Document::new(100.0, 100.0);
    let mut brushed = rect_art(10.0, 4.0);
    brushed.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(StrokeLayer { brush: Some("s".into()), ..stroke(1.0) }));
    // A brush the library lacks draws a plain stroke: its mask stays.
    let mut unresolved = rect_art(10.0, 4.0);
    unresolved.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(StrokeLayer { brush: Some("missing".into()), ..stroke(1.0) }));
    for (name, art) in [("plain", rect_art(10.0, 4.0)), ("brushed", brushed), ("unresolved", unresolved)] {
        doc.symbols.push(Symbol { dynamic: false, name: name.into(), art: std::sync::Arc::new(art) });
    }
    let instance = |symbol: &str| Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: symbol.into(), xf: craft_geom::Affine::IDENTITY });
    let masked = |symbol: &str| {
        let mut n = rect_art(10.0, 4.0);
        n.extras_mut().mask = Some(Box::new(OpacityMask::new(instance(symbol), true)));
        n
    };
    let art = Node::group(NodeId(0), [masked("plain"), masked("brushed"), masked("unresolved")].map(std::sync::Arc::new).into());
    let b = Brush { name: "s".into(), kind: BrushKind::Scatter(Scatter { art, colorization: Colorization::None, ..Default::default() }) };
    store(&mut doc, std::slice::from_ref(&b));
    let out = stroke_pieces(&doc, &b, &line(0.0, 0.0, 100.0, 0.0), &stroke(1.0));
    assert!(!out.is_empty());
    for piece in &out {
        let roots: Vec<Option<&str>> = piece
            .children()
            .unwrap()
            .iter()
            .map(|c| match c.extras().mask.as_ref().map(|m| &m.art.kind) {
                Some(NodeKind::SymbolInstance { symbol, .. }) => Some(symbol.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(roots, [Some("plain"), None, Some("unresolved")], "the plain and unresolved masks stay and the brushed one goes");
    }
}

/// Anchors a brushed stroke emitted, which is what the output budget counts.
fn anchors(nodes: &[Node]) -> usize {
    nodes
        .iter()
        .map(|n| match &n.kind {
            NodeKind::Path { path, .. } => path.subpaths.iter().map(|s| s.anchors.len()).sum::<usize>(),
            _ => 0,
        })
        .sum()
}

/// A path of `subpaths` long parallel lines, each long enough to want more tiles than the
/// per-run cap allows.
fn many_long_subpaths(subpaths: usize) -> BezPath {
    let mut bp = BezPath::new();
    for i in 0..subpaths {
        let y = i as f64 * 50.0;
        bp.move_to((0.0, y));
        bp.line_to((300_000.0, y));
    }
    bp
}

/// #3594: the per-factor caps are per track, and a path has as many tracks as it has subpaths,
/// so they multiply instead of bounding. Measured before the budget: 20,000 nodes and 320,000
/// anchors for one subpath, and exactly N times that for N, so sixteen gave 5,120,000.
#[test]
fn pattern_output_is_capped_across_subpaths_not_only_per_run() {
    let brush = pattern_brush(PatternFit::Stretch, false);
    let one = stroke_pieces(&Document::new(1.0, 1.0), &brush, &many_long_subpaths(1), &stroke(1.0));
    assert_eq!(one.len(), 20_000, "one track still fills its own per-run cap");
    let a1 = anchors(&one);
    assert!(a1 < 2_000_000, "one track stays under the total budget: {a1}");

    // Two tracks are well inside the budget, so nothing is cut: it must not bite before the
    // per-factor caps have actually multiplied past it.
    let two = stroke_pieces(&Document::new(1.0, 1.0), &brush, &many_long_subpaths(2), &stroke(1.0));
    assert_eq!(two.len(), 2 * 20_000, "two tracks are under the budget and keep every piece");
    assert_eq!(anchors(&two), 2 * a1);

    // Enough tracks that the per-run caps alone would pass the budget. Derived from what one
    // track costs rather than written down, because how many anchors a tile holds is not fixed:
    // a tile on a straight run keeps its own anchors instead of being flattened (#3926), which
    // moved this by a factor of four.
    let tracks = 2_000_000 / a1 + 2;
    let many = stroke_pieces(&Document::new(1.0, 1.0), &brush, &many_long_subpaths(tracks), &stroke(1.0));
    let an = anchors(&many);
    assert!(an <= 2_000_000, "{tracks} subpaths must not exceed the budget: {an}");
    assert!(an > anchors(&two), "but more is drawn than two tracks' worth: {an}");
    assert!(many.len() < tracks * 20_000, "and fewer pieces than the per-run caps alone would allow: {}", many.len());
}

/// The same for scatter, whose per-track guard is also 20,000 copies.
#[test]
fn scatter_output_is_capped_across_subpaths() {
    let b = Brush {
        name: "s".into(),
        kind: BrushKind::Scatter(Scatter { art: rect_art(4.0, 4.0), colorization: Colorization::None, ..Default::default() }),
    };
    let few = stroke_pieces(&Document::new(1.0, 1.0), &b, &many_long_subpaths(1), &stroke(1.0));
    let per_track = anchors(&few);
    assert!(per_track > 0, "one track draws something");
    // Enough tracks that the per-track guards alone would pass the budget.
    let tracks = 2_000_000 / per_track + 4;
    let many = stroke_pieces(&Document::new(1.0, 1.0), &b, &many_long_subpaths(tracks), &stroke(1.0));
    let an = anchors(&many);
    assert!(an <= 2_000_000, "{tracks} tracks must not exceed the budget: {an}");
    assert!(an > per_track, "but more is drawn than one track's worth: {an}");
    assert!(many.len() < tracks * few.len().max(1), "fewer copies than the per-track guards alone would allow");
}

/// A short, ordinary stroke is untouched by the budget: it is the absurd ones that are cut.
#[test]
fn an_ordinary_stroke_is_unaffected_by_the_budget() {
    let brush = pattern_brush(PatternFit::Stretch, false);
    let sq = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
    let out = stroke_pieces(&Document::new(1.0, 1.0), &brush, &sq, &stroke(1.0));
    assert_eq!(out.len(), 40, "ten tiles on each of the four sides, as before the budget");
    assert!(anchors(&out) < 2_000_000);
}

/// The pieces made for a caller with a limit come off it, and none is made once it is used up.
#[test]
fn pieces_stop_at_the_callers_limit() {
    let doc = Document::new(1.0, 1.0);
    let mut path = BezPath::new();
    for i in 0..8 {
        path.extend(line(0.0, 50.0 * f64::from(i), 40.0, 50.0 * f64::from(i)));
    }
    let art = || rect_art(10.0, 4.0);
    for kind in [
        BrushKind::Pattern(PatternBrush { side: art(), ..Default::default() }),
        BrushKind::Scatter(Scatter { art: art(), ..Default::default() }),
        BrushKind::Art(ArtBrush { art: art(), ..Default::default() }),
    ] {
        let brush = Brush { name: "b".into(), kind };
        let within = |mut left: usize| {
            let pieces = brush.art_along(&doc, Some(&path), &stroke(1.0), &mut left).unwrap();
            (pieces, left)
        };
        let (all, left) = within(1_000_000);
        assert_eq!(all, stroke_pieces(&doc, &brush, &path, &stroke(1.0)), "{:?}: a limit that is not reached cuts nothing", brush.kind);
        let each = (1_000_000 - left) / all.len();
        assert!(all.len() >= 8 && each > 1, "{} pieces of {each} objects and anchors", all.len());
        for (limit, count) in [(0, 0), (1, 1), (3 * each - 1, 3), (3 * each, 3)] {
            let (pieces, left) = within(limit);
            assert_eq!((pieces.len(), left), (count, 0), "{:?}: a limit of {limit}, {each} a piece", brush.kind);
        }
    }
}

/// A piece made of type comes off the caller's limit as one object and each byte of its text: with room
/// for three pieces of two letters, three are made.
#[test]
fn pieces_of_type_come_off_the_callers_limit_by_their_text() {
    // GUARDS: type took one object off the limit however long its text.
    let doc = Document::new(1.0, 1.0);
    let art = type_art(Paint::solid(Color::BLACK), Paint::None);
    let brush = Brush { name: "b".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) };
    let path = line(0.0, 0.0, 1000.0, 0.0);
    let within = |mut left: usize| {
        let pieces = brush.art_along(&doc, Some(&path), &stroke(1.0), &mut left).unwrap();
        (pieces.len(), left)
    };
    let (all, left) = within(1_000_000);
    assert!(all > 9, "{all} pieces");
    assert_eq!(1_000_000 - left, 3 * all);
    assert_eq!(within(9), (3, 0));
}

/// For a caller that counts the lines of gradients, a square with a gradient of 12 stops comes off the
/// limit as an object, 4 anchors and the 10 lines past the second stop: with room for 3 pieces, 3 are made.
#[test]
fn pieces_with_gradients_come_off_the_limit_by_their_lines() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    // GUARDS: a piece came off the limit as 5 whatever its gradient, so 9 were made for 3 to be written.
    let doc = Document::new(1.0, 1.0);
    let stops = (0..12_u8).map(|i| GradientStop::new(f32::from(i) / 11.0, Color::BLACK)).collect();
    let mut art = rect_art(10.0, 4.0);
    art.appearance.set_fill(Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops)))));
    let brush = Brush { name: "b".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) };
    let within = |mut left: usize| {
        let pieces = stroke_pieces_within_lines(&doc, &brush, &line(0.0, 0.0, 1000.0, 0.0), &stroke(1.0), &mut left);
        (pieces.len(), left)
    };
    let (all, left) = within(1_000_000);
    assert!(all > 9, "{all} pieces");
    assert_eq!(1_000_000 - left, 15 * all);
    assert_eq!(within(3 * 15), (3, 0));
}

/// Pieces sized by the stroke's width profile come off the caller's limit too, with the outlines
/// that replace the strokes of their art.
#[test]
fn pieces_sized_by_a_width_profile_stop_at_the_callers_limit() {
    let doc = Document::new(1.0, 1.0);
    let mut path = BezPath::new();
    for i in 0..8 {
        path.extend(line(0.0, 50.0 * f64::from(i), 40.0, 50.0 * f64::from(i)));
    }
    let mut profiled = stroke(1.0);
    profiled.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 0.5, 0.5), (1.0, 2.0, 2.0)] }));
    let mut stroked = rect_art(10.0, 4.0);
    stroked.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0).into();
    // The objects and anchors in a piece.
    let cost = |piece: &Node| {
        let mut total = 0;
        piece.walk(&mut |n| total += 1 + n.path_data().map_or(0, |p| p.subpaths.iter().map(|s| s.anchors.len()).sum::<usize>()));
        total
    };
    for (art, outlined) in [(rect_art(10.0, 4.0), false), (stroked, true)] {
        for kind in [
            BrushKind::Pattern(PatternBrush { side: art.clone(), ..Default::default() }),
            BrushKind::Art(ArtBrush { art: art.clone(), ..Default::default() }),
        ] {
            let brush = Brush { name: "b".into(), kind };
            let within = |mut left: usize| {
                let pieces = brush.art_along(&doc, Some(&path), &profiled, &mut left).unwrap();
                (pieces, left)
            };
            let (all, left) = within(1_000_000);
            assert_eq!(all, stroke_pieces(&doc, &brush, &path, &profiled), "{:?}: a limit that is not reached cuts nothing", brush.kind);
            assert_ne!(all, stroke_pieces(&doc, &brush, &path, &stroke(1.0)), "{:?}: the profile sizes the pieces", brush.kind);
            assert_eq!(all.iter().all(|n| n.children().is_some()), outlined, "{:?}: outlined strokes make groups", brush.kind);
            assert_eq!(1_000_000 - left, all.iter().map(cost).sum::<usize>(), "{:?}: every piece is counted", brush.kind);
            let three: usize = all.iter().take(3).map(cost).sum();
            for (limit, count) in [(0, 0), (1, 1), (three - 1, 3), (three, 3)] {
                let (pieces, left) = within(limit);
                assert_eq!((pieces.len(), left), (count, 0), "{:?}: a limit of {limit}, {three} for three pieces", brush.kind);
            }
        }
    }
}

/// A straight-sided art brush on a smooth curve draws smooth edges: they do not turn at the smooth
/// anchors the fit puts along them.
#[test]
fn art_brush_edges_stay_smooth_along_a_curve() {
    for &(r, w, h, sw) in &[(100.0, 100.0, 10.0, 1.0), (300.0, 100.0, 10.0, 2.0), (30.0, 100.0, 10.0, 1.0), (2000.0, 100.0, 10.0, 1.0)] {
        // The top half of a circle, as one open path of two curves.
        let ring = shapes::ellipse(Rect::new(0.0, 0.0, 2.0 * r, 2.0 * r)).to_bezpath();
        let half_circle: BezPath = ring.elements().iter().take(3).copied().collect();
        let out = stroke_pieces(&Document::new(1.0, 1.0), &art_brush(rect_art(w, h), ArtScale::Stretch), &half_circle, &stroke(sw));
        let NodeKind::Path { path, .. } = &out[0].kind else { panic!("an art brush on a path draws a path") };

        // The turn at each smooth anchor of the edges: the angle between the incoming and the
        // outgoing direction. Real corners (the ends of the art) turn by far more than 60°.
        let mut kink = 0.0f64;
        for sp in &path.subpaths {
            for (k, a) in sp.anchors.iter().enumerate().skip(1).take(sp.anchors.len().saturating_sub(2)) {
                let h_in = if a.h_in != a.p { a.h_in } else { sp.anchors[k - 1].p };
                let h_out = if a.h_out != a.p { a.h_out } else { sp.anchors[k + 1].p };
                let (u, v) = (a.p - h_in, h_out - a.p);
                if u.hypot() < 1e-9 || v.hypot() < 1e-9 || u.dot(v) < 0.5 * u.hypot() * v.hypot() {
                    continue;
                }
                kink = kink.max(u.cross(v).atan2(u.dot(v)).abs().to_degrees());
            }
        }
        assert!(kink < 0.5, "r={r} art={w}x{h} weight {sw}: an edge turns by {kink:.3}° at a smooth anchor");
    }
}

/// Anchors under `n`, and how many of them keep a handle (so the segment is a curve).
fn anchors_and_curved(n: &Node) -> (usize, usize) {
    let NodeKind::Path { path, .. } = &n.kind else { return (0, 0) };
    let all: Vec<_> = path.subpaths.iter().flat_map(|s| s.anchors.iter()).collect();
    (all.len(), all.iter().filter(|a| a.h_in != a.p || a.h_out != a.p).count())
}

/// #3926: a Pattern Brush on a straight path only moves, turns and scales its tile, so the
/// tile's curves survive. They used to be flattened into chords by the bending code, which is
/// visible in the stroke itself and leaves no handles after Expand Brush Strokes.
#[test]
fn a_pattern_tile_keeps_its_curves_on_a_straight_path() {
    let circle =
        Node::path(NodeId(0), shapes::ellipse(Rect::new(0.0, -20.0, 40.0, 20.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let (tile_anchors, tile_curved) = anchors_and_curved(&circle);
    assert_eq!((tile_anchors, tile_curved), (4, 4), "the tile is a 4-anchor smooth circle");

    let brush = Brush {
        name: "p".into(),
        kind: BrushKind::Pattern(PatternBrush { side: circle, fit: PatternFit::Stretch, colorization: Colorization::None, ..Default::default() }),
    };
    let out = stroke_pieces(&Document::new(1.0, 1.0), &brush, &line(0.0, 0.0, 480.0, 0.0), &stroke(1.0));
    assert!(!out.is_empty(), "the brush drew something");
    for n in &out {
        assert_eq!(anchors_and_curved(n), (4, 4), "each circle is still a 4-anchor curve, not a polygon");
    }
    // The ink is in the same place: a circle tile still covers the path it was laid along.
    let b = bounds(&out);
    assert!(near(b.width(), 480.0, 1.0), "the tiles still span the path: {}", b.width());
    assert!(near(b.height(), 40.0, 1.0), "and still stand the tile's height: {}", b.height());
}

/// The other half of the same behaviour: where the path really does bend, an affine cannot
/// reproduce the bend, so the tile is bent, and it still comes out as curves: cubics fitted to the
/// bent art rather than the chords it used to be flattened into (#3926). Here a 4-anchor circle
/// tile runs round a circle of radius 200, so its outline stays in the band 20 either side of it.
#[test]
fn a_pattern_tile_on_a_bent_path_keeps_its_curves() {
    let circle =
        Node::path(NodeId(0), shapes::ellipse(Rect::new(0.0, -20.0, 40.0, 20.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let brush = Brush {
        name: "p".into(),
        kind: BrushKind::Pattern(PatternBrush { side: circle, fit: PatternFit::Stretch, colorization: Colorization::None, ..Default::default() }),
    };
    // A circle to run along: every tile sits on a curving section.
    let round = shapes::ellipse(Rect::new(0.0, 0.0, 400.0, 400.0)).to_bezpath();
    let out = stroke_pieces(&Document::new(1.0, 1.0), &brush, &round, &stroke(1.0));
    assert!(out.len() > 20, "tiles all the way round: {}", out.len());
    let (mut lo, mut hi) = (f64::MAX, f64::MIN);
    for n in &out {
        let (anchors, curved) = anchors_and_curved(n);
        assert!((4..=16).contains(&anchors), "a bent circle tile is a few curves, not a polygon: {anchors} anchors");
        assert!(curved == anchors, "every anchor keeps a handle: {curved} of {anchors}");
        let mut pts = vec![];
        all_points(n, &mut pts);
        for q in pts {
            let r = q.distance(Point::new(200.0, 200.0));
            (lo, hi) = (lo.min(r), hi.max(r));
        }
    }
    // The path is a cubic circle (0.06 out at most) run along in chords of 0.05, and the fit holds
    // a quarter of the 0.25 flattening tolerance, so the band holds to 0.2.
    assert!(lo > 179.8 && hi < 220.2, "the curves stay in the tile's band round the path: {lo:.3}..{hi:.3}");
    assert!(lo < 180.2 && hi > 219.8, "and reach both edges of it: {lo:.3}..{hi:.3}");
}

/// The kind of every node in a piece of brushed art, in paint order.
fn kinds(n: &Node) -> Vec<&'static str> {
    let mut out = vec![match &n.kind {
        NodeKind::Path { .. } => "path",
        NodeKind::Group { .. } => "group",
        NodeKind::SymbolInstance { .. } => "symbol",
        _ => "other",
    }];
    for c in n.children().into_iter().flatten() {
        out.extend(kinds(c));
    }
    out
}

/// The straight-run route differs from the bending route in the tile's curves and in nothing else,
/// which includes the node kinds it keeps. A tile holding a kind neither route can map (here a
/// symbol instance, whose art lives in the symbol and not in the node) loses it on a straight run
/// exactly as it does on a bend: an affine is not a way for unmappable art to arrive untouched.
#[test]
fn a_straight_run_keeps_the_same_node_kinds_as_a_bend() {
    let circle =
        Node::path(NodeId(0), shapes::ellipse(Rect::new(0.0, -20.0, 40.0, 20.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let sym = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::IDENTITY });
    let tile = Node::group(NodeId(2), vec![Arc::new(circle), Arc::new(sym)]);
    let brush = Brush {
        name: "p".into(),
        kind: BrushKind::Pattern(PatternBrush { side: tile, fit: PatternFit::Stretch, colorization: Colorization::None, ..Default::default() }),
    };
    let doc = Document::new(1.0, 1.0);
    let straight = stroke_pieces(&doc, &brush, &line(0.0, 0.0, 480.0, 0.0), &stroke(1.0));
    let round = shapes::ellipse(Rect::new(0.0, 0.0, 400.0, 400.0)).to_bezpath();
    let bent = stroke_pieces(&doc, &brush, &round, &stroke(1.0));
    assert!(!straight.is_empty() && !bent.is_empty(), "both paths drew something");
    for (what, out) in [("a straight run", &straight), ("a bend", &bent)] {
        for n in out {
            assert_eq!(kinds(n), ["group", "path"], "{what} keeps the path and drops the symbol instance");
        }
    }
}

/// `options` as a stroke's own brush settings.
fn with_options(options: serde_json::Value) -> StrokeLayer {
    StrokeLayer { brush_options: options.as_object().cloned().unwrap_or_default(), ..stroke(1.0) }
}

#[test]
fn a_strokes_own_options_change_its_art_and_leave_the_brush() {
    let doc = Document::new(1.0, 1.0);
    let brush = art_brush(rect_art(10.0, 4.0), ArtScale::Stretch);
    let path = line(20.0, 50.0, 220.0, 50.0);
    let half = stroke_pieces(&doc, &brush, &path, &with_options(json!({"width": 50.0})));
    assert!(near(bounds(&half).height(), 2.0, 1e-6), "width 50% halves the art across the stroke: {:?}", bounds(&half));
    assert!(near(bounds(&stroke_pieces(&doc, &brush, &path, &stroke(1.0))).height(), 4.0, 1e-6), "a stroke without options draws the brush");
    let BrushKind::Art(a) = &brush.kind else { panic!("art brush") };
    assert_eq!(a.width, 100.0, "the brush keeps its width");
    // A calligraphic stroke's own size and angle.
    let nib = stroke_pieces(&doc, &calli(0.0, 20.0, 10.0), &line(0.0, 0.0, 100.0, 0.0), &with_options(json!({"angle": 90.0})));
    assert!(near(bounds(&nib).height(), 10.0, 0.05), "{:?}", bounds(&nib));
    // A pattern stroke's own scale doubles the tiles across it.
    let pattern = pattern_brush(PatternFit::Stretch, false);
    let plain = bounds(&stroke_pieces(&doc, &pattern, &path, &stroke(1.0))).height();
    let doubled = bounds(&stroke_pieces(&doc, &pattern, &path, &with_options(json!({"scale": 200.0})))).height();
    assert!(near(doubled, plain * 2.0, 1e-6), "{plain} → {doubled}");
}

/// A stroke's own scale draws in place of its Art brush's: its guides keep the art's ends at their
/// size, Scale Proportionately sizes the art across by the path's length, and Stretch leaves out the
/// brush's guides.
#[test]
fn a_strokes_own_art_scale_draws_in_place_of_the_brushs() {
    let doc = Document::new(1.0, 1.0);
    // 100 long with a head 20 long and 8 high at its end, on a path of 300.
    let head =
        Node::path(NodeId(0), shapes::rectangle(Rect::new(80.0, -4.0, 100.0, 4.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let art = Node::group(NodeId(0), vec![Arc::new(rect_art(80.0, 2.0)), Arc::new(head)]);
    let guides = ArtScale::BetweenGuides { start: 0.0, end: 0.8 };
    let own = |scale: serde_json::Value| json!({ "art_scale": scale });
    let cases = [
        ("the brush's stretch", ArtScale::Stretch, json!({}), (240.0, 8.0)),
        ("own guides", ArtScale::Stretch, own(json!({"mode": "betweenGuides", "start": 0.0, "end": 0.8})), (280.0, 8.0)),
        ("own proportions", ArtScale::Stretch, own(json!({"mode": "proportional"})), (240.0, 24.0)),
        ("the brush's guides", guides, json!({}), (280.0, 8.0)),
        ("own stretch", guides, own(json!({"mode": "stretch"})), (240.0, 8.0)),
    ];
    for (what, scale, options, (from, height)) in cases {
        let brush = art_brush(art.clone(), scale);
        let out = stroke_pieces(&doc, &brush, &line(0.0, 0.0, 300.0, 0.0), &with_options(options));
        let [piece] = out.as_slice() else { panic!("{what}: {out:?}") };
        let h = piece.children().unwrap()[1].geometric_bounds().unwrap();
        assert!(near(h.x0, from, 1e-6) && near(h.x1, 300.0, 1e-6) && near(h.height(), height, 1e-6), "{what}: {h:?}");
        let BrushKind::Art(a) = &brush.kind else { panic!("art brush") };
        assert_eq!(a.scale, scale, "{what}: the brush keeps its scale");
    }
}

/// A stroke's own scale is kept within its range and left out where it is the brush's, and one that
/// doesn't read is an error and draws the brush. Options of Selected Object doesn't set it.
#[test]
fn a_strokes_own_art_scale_is_checked() {
    let map = |v: serde_json::Value| v.as_object().cloned().unwrap_or_default();
    let brush = art_brush(rect_art(10.0, 4.0), ArtScale::Stretch);
    let past = map(json!({"art_scale": {"mode": "betweenGuides", "start": -1.0, "end": 2.0}}));
    let got = brush.stroke_options_that_differ(&past).unwrap();
    assert_eq!(serde_json::Value::Object(got), json!({"art_scale": {"mode": "betweenGuides", "start": 0.0, "end": 1.0}}));
    let same = brush.stroke_options_that_differ(&map(json!({"art_scale": {"mode": "stretch"}}))).unwrap();
    assert!(same.is_empty(), "{same:?}");
    let (doc, path) = (Document::new(1.0, 1.0), line(0.0, 0.0, 100.0, 0.0));
    for wrong in [json!("proportional"), json!({"mode": "wide"}), json!({"mode": "betweenGuides", "start": 0.2}), json!(null)] {
        let options = json!({"art_scale": wrong, "width": 50.0});
        assert!(brush.stroke_options_that_differ(&map(options.clone())).is_err(), "{options}");
        let drawn = stroke_pieces(&doc, &brush, &path, &with_options(options.clone()));
        assert!(near(bounds(&drawn).height(), 4.0, 1e-6), "{options} draws the brush: {:?}", bounds(&drawn));
    }
    assert!(brush.kind.check_stroke_options_set(&map(json!({"width": 50.0}))).is_ok());
    let refused = brush.kind.check_stroke_options_set(&past).unwrap_err();
    assert!(refused.contains("do not include `art_scale`"), "{refused}");
    let pattern = pattern_brush(PatternFit::Stretch, false);
    assert!(pattern.stroke_options_that_differ(&past).unwrap_err().contains("do not include `art_scale`"));
}

#[test]
fn stroke_options_are_checked_and_kept_within_their_ranges() {
    let brush = art_brush(rect_art(10.0, 4.0), ArtScale::Stretch);
    let map = |v: serde_json::Value| v.as_object().cloned().unwrap_or_default();
    // Out of range: clamped; equal to the brush's own value: left out.
    let got = brush.stroke_options_that_differ(&map(json!({"width": 5000.0, "flip_along": false}))).unwrap();
    assert_eq!(serde_json::Value::Object(got), json!({"width": 1000.0}));
    // A field the type does not take, and a value of the wrong kind, are errors.
    assert!(brush.stroke_options_that_differ(&map(json!({"angle": 10.0}))).unwrap_err().contains("angle"));
    assert!(brush.stroke_options_that_differ(&map(json!({"width": "wide"}))).is_err());
    let bristle = Brush { name: "b".into(), kind: BrushKind::Bristle(Bristle::default()) };
    assert!(bristle.stroke_options_that_differ(&map(json!({"size": 2.0}))).is_err());
    assert!(bristle.stroke_options_that_differ(&map(json!({}))).unwrap().is_empty());
    // A colorization object changes only the fields it gives: Hue Shift keeps the key it has.
    let key = Color::rgb(0.0, 0.0, 1.0);
    let hue = Brush {
        name: "h".into(),
        kind: BrushKind::Art(ArtBrush { art: rect_art(10.0, 4.0), colorization: Colorization::HueShift { key }, ..Default::default() }),
    };
    let tints = hue.with_stroke_options(&map(json!({"colorization": {"method": "tints"}}))).unwrap();
    assert_eq!(tints.kind.colorization(), Colorization::Tints);
    let back = hue.stroke_options_that_differ(&map(json!({"colorization": {"method": "hueShift"}}))).unwrap();
    assert!(back.is_empty(), "the brush's own colorization: {back:?}");
    // Hue Shift without a key takes the art's main color, as brush.options gives it.
    let keyless = tints.stroke_options_that_differ(&map(json!({"colorization": {"method": "hueShift"}}))).unwrap();
    let want = art_colors(tints.art()).first().copied().unwrap_or(Color::BLACK);
    assert_eq!(keyless["colorization"]["method"], json!("hueShift"));
    assert_eq!(keyless["colorization"]["key"], serde_json::to_value(want).unwrap());
    // Settings that do not read draw the brush as it is.
    let doc = Document::new(1.0, 1.0);
    let path = line(20.0, 50.0, 220.0, 50.0);
    let odd = stroke_pieces(&doc, &brush, &path, &with_options(json!({"width": [1, 2]})));
    assert!(near(bounds(&odd).height(), 4.0, 1e-6));
}

#[test]
fn null_stroke_option_items_keep_the_items_the_stroke_has() {
    let map = |v: serde_json::Value| v.as_object().cloned().unwrap_or_default();
    // A scatter brush at fixed sizes, with no modes of its own: they follow its values.
    let b = Brush { name: "s".into(), kind: BrushKind::Scatter(Scatter { size: (100.0, 100.0), ..Default::default() }) };
    let BrushKind::Scatter(s) = b.with_stroke_options(&map(json!({"size": [null, 150]}))).unwrap().kind else { panic!("scatter") };
    assert_eq!(s.size, (100.0, 150.0), "the smallest size stays the brush's");
    // A stroke whose sizes vary keeps that random size mode when it sets only the spacing mode.
    let e = b.with_stroke_options(&map(json!({"size": [50, 80], "modes": [null, "pressure", null, null]}))).unwrap();
    let BrushKind::Scatter(s) = e.kind else { panic!("scatter") };
    assert_eq!(s.modes(), [Variation::Random, Variation::Pressure, Variation::Fixed, Variation::Fixed]);
    // The kept modes follow the values as they are kept within their ranges.
    let c = calli(0.0, 100.0, 3.0).with_stroke_options(&map(json!({"variation": [-2, 0, 0], "modes": [null, "pressure", null]}))).unwrap();
    let BrushKind::Calligraphic(c) = c.kind else { panic!("calligraphic") };
    assert_eq!(c.modes(), [Variation::Fixed, Variation::Pressure, Variation::Fixed]);
    // Modes that change nothing are no setting of the stroke's: they keep following its values.
    let same = b.stroke_options_that_differ(&map(json!({"modes": [null, null, null, null]}))).unwrap();
    assert!(same.is_empty(), "{same:?}");
}

#[test]
fn a_null_calligraphic_modes_setting_stays_when_another_value_changes() {
    let map = |v: serde_json::Value| v.as_object().cloned().unwrap_or_default();
    // A brush whose modes are its own, and a stroke whose modes follow its values instead.
    let mut b = calli(0.0, 100.0, 3.0);
    if let BrushKind::Calligraphic(c) = &mut b.kind {
        c.modes = Some([Variation::Pressure; 3]);
    }
    let got = b.stroke_options_that_differ(&map(json!({"modes": null, "angle": 30.0}))).unwrap();
    assert_eq!(serde_json::Value::Object(got), json!({"modes": null, "angle": 30.0}));
    let BrushKind::Calligraphic(c) = b.with_stroke_options(&map(json!({"modes": null, "angle": 30.0}))).unwrap().kind else { panic!("calligraphic") };
    assert_eq!(c.modes(), [Variation::Fixed; 3], "the stroke draws with the modes its values give");
    // A brush whose modes follow its values: a null `modes` is the brush's own and is left out.
    let plain = calli(0.0, 100.0, 3.0).stroke_options_that_differ(&map(json!({"modes": null}))).unwrap();
    assert!(plain.is_empty(), "{plain:?}");
}

#[test]
fn expanding_composites_each_stroke_row_once_and_keeps_piece_transparency() {
    use vectorcraft_color::BlendMode;
    let mut d = Document::new(200.0, 200.0);
    let mut art = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    art.opacity = 0.8;
    art.blend = BlendMode::Screen;
    let b = Brush { name: "Overlap".into(), kind: BrushKind::Scatter(Scatter { art, spacing: (25.0, 25.0), ..Default::default() }) };
    store(&mut d, std::slice::from_ref(&b));
    for (opacity, blend) in [(0.5, BlendMode::Normal), (1.0, BlendMode::Multiply), (0.5, BlendMode::Multiply), (1.0, BlendMode::Normal)] {
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        let st = ap.stroke_mut().unwrap();
        st.brush = Some(b.name.clone());
        st.opacity = opacity;
        st.blend = blend;
        let expected = stroke_pieces(&d, &b, &line(0.0, 0.0, 80.0, 0.0), st);
        assert!(expected.len() > 1, "overlapping scatter copies exercise row compositing");
        let n = Node::path(NodeId(1), craft_geom::PathData::from_bezpath(&line(0.0, 0.0, 80.0, 0.0)), ap);
        let g = expand(&d, &n).unwrap();
        let children = g.children().unwrap();
        if opacity < 1.0 || blend != BlendMode::Normal {
            assert_eq!(children.len(), 1, "a row composites all pieces together");
            let row = &children[0];
            assert_eq!((row.opacity, row.blend), (opacity, blend));
            assert!(row.isolate, "a live stroke row starts from transparency before its pieces blend");
            assert_eq!(row.children().unwrap().iter().map(AsRef::as_ref).collect::<Vec<_>>(), expected.iter().collect::<Vec<_>>());
        } else {
            assert_eq!(children.iter().map(AsRef::as_ref).collect::<Vec<_>>(), expected.iter().collect::<Vec<_>>());
        }
        let mut silent = n.clone();
        silent.appearance.stroke_mut().unwrap().visible = false;
        assert!(expand(&d, &silent).unwrap().children().unwrap().is_empty());
        silent.appearance.stroke_mut().unwrap().brush = Some("Missing".into());
        assert!(expand(&d, &silent).is_none());
    }
}

#[test]
fn expanding_keeps_unresolved_strokes_in_the_editable_base() {
    let d = Document::new(100.0, 100.0);
    let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    ap.stroke_mut().unwrap().brush = Some("Missing".into());
    let missing = ap.stroke().unwrap().clone();
    let mut known = missing.clone();
    known.brush = Some("3 pt. Round".into());
    ap.items.push(vectorcraft_doc::AppearanceItem::Stroke(known));
    let n = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), ap);
    let expanded = expand(&d, &n).unwrap();
    assert_eq!(expanded.children().unwrap()[0].appearance.stroke(), Some(&missing));
}

#[test]
fn expanding_keeps_hidden_paint_on_an_ordinary_path() {
    let d = Document::new(100.0, 100.0);
    for remaining in ["fill", "stroke", "none"] {
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        ap.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
        match remaining {
            "fill" => {
                let fill = ap.fill_mut().unwrap();
                fill.paint = Paint::solid(Color::BLACK);
                fill.visible = false;
            }
            "stroke" => {
                let mut stroke = ap.stroke().unwrap().clone();
                stroke.brush = None;
                stroke.visible = false;
                ap.items.push(vectorcraft_doc::AppearanceItem::Stroke(stroke));
            }
            _ => {}
        }
        let n = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), ap);
        let g = expand(&d, &n).unwrap();
        let children = g.children().unwrap();
        if remaining == "none" {
            assert_eq!(children.len(), 1);
        } else {
            let [base, art] = children.as_slice() else { panic!("hidden paint stays editable: {remaining}") };
            assert!(base.path_data().is_some() && art.path_data().is_some());
            assert!(base.appearance.items.iter().any(|item| match item {
                vectorcraft_doc::AppearanceItem::Fill(f) => !f.visible && !f.paint.is_none(),
                vectorcraft_doc::AppearanceItem::Stroke(st) => !st.visible && st.brush.is_none(),
            }));
        }
    }
}

#[test]
fn expanding_applies_object_transparency_once_to_the_whole_replacement() {
    use vectorcraft_color::BlendMode;
    use vectorcraft_doc::{Knockout, OpacityMask};
    let d = Document::new(100.0, 100.0);
    for hidden in [false, true] {
        for transparent in [false, true] {
            let mut ap = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 1.0);
            ap.fill_mut().unwrap().visible = !hidden;
            ap.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
            let mut n = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), ap);
            if transparent {
                n.opacity = 0.5;
                n.blend = BlendMode::Multiply;
                n.isolate = true;
                n.knockout = Knockout::On;
                n.knockout_shape = true;
                let mask = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 10.0)), Appearance::default_art());
                n.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
            }
            let mut g = expand(&d, &n).unwrap();
            assert_eq!((g.opacity, g.blend, g.isolate, g.knockout, g.knockout_shape), (n.opacity, n.blend, n.isolate, n.knockout, n.knockout_shape));
            assert_eq!(g.extras().mask, n.extras().mask);
            let base = Arc::make_mut(&mut g.children_mut().unwrap()[0]);
            assert_eq!(base.appearance.fill().unwrap().visible, !hidden);
            assert!(base.has_default_transparency(), "the editable base must not composite object transparency twice");
            base.appearance.fill_mut().unwrap().visible = true;
            assert_eq!(base.opacity * n.opacity, n.opacity, "showing a retained fill preserves its effective object opacity");
            let mut missing = n.clone();
            missing.appearance.stroke_mut().unwrap().brush = Some("Missing".into());
            assert!(expand(&d, &missing).is_none(), "an unresolved brush does not create a replacement");
            assert_eq!(n.appearance.fill().unwrap().visible, !hidden, "expansion leaves the source intact");
        }
    }
}

#[test]
fn brush_dependencies_follow_visible_strokes_on_paths_and_mask_text_frames() {
    use vectorcraft_doc::placed_document::PageBox;
    use vectorcraft_doc::{LinkInfo, OpacityMask, PlacedDocument, TextKind, TextObject};

    let mut doc = Document::new(20.0, 20.0);
    let tip = PlacedDocument {
        link: LinkInfo::new("tip.vectorcraft"),
        key: "tip".into(),
        bounding: false,
        page_box: PageBox::Crop,
        width: 10.0,
        height: 10.0,
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let art = Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(tip.clone())));
    store(&mut doc, &[Brush { name: "Linked".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);

    let frame = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    let mut path = Node::path(NodeId(1), frame.clone(), Appearance::default_art());
    let mut linked = stroke(1.0);
    linked.brush = Some("Linked".into());
    linked.visible = false;
    path.appearance.items.push(AppearanceItem::Stroke(linked.clone()));
    assert!(brush_dependencies(&doc, &[&path]).is_empty());

    linked.visible = true;
    *path.appearance.items.last_mut().unwrap() = AppearanceItem::Stroke(linked);
    let dependencies = brush_dependencies(&doc, &[&path]);
    assert_eq!(dependencies, [tip]);

    let mut appearance = Appearance::default();
    appearance.items.push(path.appearance.items.pop().unwrap());
    let mut text = TextObject::point(Point::ZERO, "", Default::default());
    text.kind = TextKind::Area { frame };
    text.type_path_paint = Some(Box::new(appearance));
    let text = Node::new(NodeId(2), NodeKind::Text(Box::new(text)));
    path.extras_mut().mask = Some(Box::new(OpacityMask::new(text, true)));
    assert_eq!(brush_dependencies(&doc, &[&path]), dependencies);
}

#[test]
fn nested_brushes_are_removed_from_stamp_text_frames() {
    use vectorcraft_doc::{OpacityMask, Symbol, TextKind, TextObject};

    let mut doc = Document::new(20.0, 20.0);
    let mut text = TextObject::point(Point::ZERO, "", Default::default());
    text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)) };
    let mut appearance = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 1.0);
    appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    text.type_path_paint = Some(Box::new(appearance));
    let frame = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
    doc.symbols.push(Symbol { name: "Frame".into(), art: Arc::new(frame.clone()), dynamic: false });
    assert!(draws_brushed(&doc, (false, "Frame"), &mut Known::new()));
    assert!(!draws_brushed(&doc, (false, "Missing"), &mut Known::new()));

    let mut tip = frame.clone();
    colorize(&mut tip, Colorization::None, &Paint::None);
    assert!(tip.type_path_shape().unwrap().appearance.stroke().unwrap().brush.is_none());
    assert!(frame.type_path_shape().unwrap().appearance.stroke().unwrap().brush.is_some());

    let mut masked = rect_art(10.0, 10.0);
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(frame, true)));
    colorize(&mut masked, Colorization::None, &Paint::None);
    let mask = masked.extras().mask.as_ref().unwrap();
    assert!(mask.art.type_path_shape().unwrap().appearance.stroke().unwrap().brush.is_none());

    for (visible, paint, opacity, width, expected) in [
        (false, Paint::solid(Color::BLACK), 1.0, 1.0, false),
        (true, Paint::None, 1.0, 1.0, false),
        (true, Paint::solid(Color::BLACK), 0.0, 1.0, true),
        (true, Paint::solid(Color::BLACK), 1.0, 0.0, true),
    ] {
        let art = Arc::make_mut(&mut doc.symbols[0].art);
        let NodeKind::Text(text) = &mut art.kind else { panic!("expected text") };
        let stroke = text.type_path_paint.as_mut().unwrap().stroke_mut().unwrap();
        stroke.visible = visible;
        stroke.paint = paint;
        stroke.opacity = opacity;
        stroke.width = width;
        assert_eq!(draws_brushed(&doc, (false, "Frame"), &mut Known::new()), expected, "visible={visible}, opacity={opacity}, width={width}");
    }
}

/// Brush art in Difference blends as Normal on a spot plate, so it overprints with its stroke. On a
/// process plate it keeps its mode, which leaves it out of the overprint.
#[test]
fn brush_art_in_difference_overprints_on_a_spot_plate() {
    use vectorcraft_doc::{BrushPlate, overprint::DiscardWhite};
    let mut art = rect_art(10.0, 4.0);
    art.appearance.fill_mut().unwrap().blend = BlendMode::Difference;
    let brush = art_brush(art, ArtScale::Stretch);
    let mut stroke = stroke(1.0);
    stroke.overprint = true;
    for (spot, want) in [(true, (BlendMode::Normal, true)), (false, (BlendMode::Difference, false))] {
        let plate = BrushPlate::postscript(|_| {}, DiscardWhite::new(false), Default::default()).on_spot_ink(spot);
        let (pieces, _) = drawing_pieces(&Document::new(1.0, 1.0), &brush, &line(20.0, 50.0, 220.0, 50.0), &stroke, Some(&plate));
        let mut fills = Vec::new();
        for piece in &pieces {
            piece.walk(&mut |n| fills.extend(n.appearance.fill().map(|f| (f.blend, f.overprint))));
        }
        assert!(!fills.is_empty() && fills.iter().all(|f| *f == want), "spot {spot}: {fills:?}");
    }
}

/// [`drawn_tile`] keeps of a tile what the pieces of a stroke draw: not an instance whose symbol draws
/// with a brush, and nothing of a tile at no opacity.
#[test]
fn a_drawn_tile_has_no_instance_that_draws_with_a_brush() {
    use vectorcraft_doc::Symbol;

    let mut doc = Document::new(20.0, 20.0);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    let brushed = Node::path(NodeId(0), shapes::line((0.0, 0.0).into(), (10.0, 0.0).into()), look);
    for (name, art) in [("Brushed", brushed), ("Plain", rect_art(4.0, 4.0))] {
        doc.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
    }
    let shown = |name: &str| Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
    assert!(drawn_tile(&doc, &shown("Brushed")).is_none(), "the tile is such an instance");
    let mut tile = Node::group(NodeId(0), vec![Arc::new(shown("Brushed")), Arc::new(shown("Plain"))]);
    let drawn = drawn_tile(&doc, &tile).unwrap();
    let [kept] = drawn.children().unwrap().as_slice() else { panic!("one member is left") };
    assert!(matches!(&kept.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Plain"));
    tile.opacity = 0.0;
    assert!(drawn_tile(&doc, &tile).is_none(), "a tile at no opacity");
}

/// [`TileColors`] gives brush art the colors its pieces have: those of the stroke's own colorization, and
/// with brightness jitter the darkest that a copy can have.
#[test]
fn tile_colors_follow_the_stroke_and_its_brush_settings() {
    let brush = |colorization, brightness_jitter| {
        let scatter = Scatter { art: rect_art(4.0, 4.0), colorization, brightness_jitter, ..Default::default() };
        Brush { name: "s".into(), kind: BrushKind::Scatter(scatter) }
    };
    let white = StrokeLayer::new(Paint::solid(Color::gray(0.0)), 1.0);
    let fill = |brush: &Brush, stroke: &StrokeLayer| {
        TileColors::of(brush, stroke).map(|colors| {
            let mut tile = rect_art(4.0, 4.0);
            colors.apply(&mut tile);
            tile.appearance.fill_paint()
        })
    };
    let (keeps, tints) = (brush(Colorization::None, 0.0), brush(Colorization::Tints, 0.0));
    assert_eq!(fill(&keeps, &white), None, "the art keeps its black");
    assert_eq!(fill(&tints, &white), Some(Paint::solid(Color::gray(0.0))));
    let mut own = white.clone();
    own.brush_options = json!({"colorization": {"method": "tints"}}).as_object().unwrap().clone();
    assert_eq!(fill(&keeps, &own), Some(Paint::solid(Color::gray(0.0))), "the stroke's own setting");
    assert_eq!(fill(&brush(Colorization::Tints, 25.0), &white), Some(Paint::solid(Color::gray(0.25))), "the darkest copy");
}

/// Under a white stroke the marks of a brush decide where they paint anything but whites in the colors that the
/// stroke gives them. Pattern tiles count only where the path can draw them.
#[test]
fn the_marks_of_a_brush_decide_where_they_paint_more_than_whites() {
    let doc = Document::new(100.0, 100.0);
    let white = Paint::solid(Color::gray(0.0));
    let stroke = StrokeLayer::new(white.clone(), 1.0);
    let marks_overprint = |brush: &Brush, path: &BezPath, stroke: &StrokeLayer| {
        let n = Node::path(NodeId(0), craft_geom::PathData::from_bezpath(path), Appearance::default());
        brush.marks_overprint(&doc, &n, stroke, &mut |p| *p == white)
    };
    let straight = line(0.0, 0.0, 100.0, 0.0);
    let black = |colorization: Colorization, brightness_jitter: f64| {
        let marks = Scatter { art: rect_art(4.0, 4.0), colorization, brightness_jitter, ..Default::default() };
        Brush { name: "a".into(), kind: BrushKind::Scatter(marks) }
    };
    for (name, brush, want) in [
        ("marks in their own colors", black(Colorization::None, 0.0), true),
        ("tints of the white", black(Colorization::Tints, 0.0), false),
        ("tints that can get darker", black(Colorization::Tints, 25.0), true),
        ("a pen", calli(0.0, 1.0, 4.0), false),
    ] {
        assert_eq!(marks_overprint(&brush, &straight, &stroke), want, "{name}");
    }
    let mut side = rect_art(4.0, 4.0);
    side.appearance.fill_mut().unwrap().paint = white.clone();
    let pattern = Brush {
        name: "Corners".into(),
        kind: BrushKind::Pattern(PatternBrush {
            side,
            outer_corner: Some(rect_art(4.0, 4.0)),
            colorization: Colorization::None,
            ..Default::default()
        }),
    };
    let corner = BezPath::from_svg("M0 50 L50 50 L50 0").unwrap();
    assert!(!marks_overprint(&pattern, &straight, &stroke));
    let dash = vectorcraft_doc::Dash { pattern: vec![7.0, 4.0], offset: 0.0, align_corners: false };
    let dashed = StrokeLayer { dash: Some(dash), ..stroke.clone() };
    assert!(!marks_overprint(&pattern, &straight, &dashed));
    assert!(marks_overprint(&pattern, &corner, &stroke));
}

/// A blend with Specified Distance has more steps in a larger copy and fewer in a smaller one, also in a symbol, so the
/// copies along the path decide and not its tile. Like other art, they count as ink past a limit. Where effects can change
/// the path, the tile counts too.
#[test]
fn the_steps_of_a_blend_in_the_copies_decide_where_they_paint_more_than_whites() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Effect, Symbol};

    let mut doc = Document::new(100.0, 100.0);
    let white = Paint::solid(Color::gray(0.0));
    let mut hidden = rect_art(4.0, 4.0);
    hidden.visible = false;
    let mut shown = rect_art(4.0, 4.0);
    shown.appearance.fill_mut().unwrap().paint = white.clone();
    // From `first` to a white mark 10 pt beside it.
    let blend = |first: &Node, distance: f64| {
        let mut second = shown.clone();
        second.transform(Affine::translate((10.0, 0.0)), false);
        let children = vec![Arc::new(first.clone()), Arc::new(second)];
        let spec = BlendSpec { spacing: BlendSpacing::Distance(distance), ..Default::default() };
        Node::new(NodeId(0), NodeKind::Blend { children, spec: Box::new(spec) })
    };
    for distance in [5.0, 10.0] {
        doc.symbols.push(Symbol { name: format!("{distance} pt"), art: Arc::new(blend(&hidden, distance)), dynamic: false });
    }
    // Scattered at a `size` in percent.
    let scattered =
        |art: Node, size: f64| Brush { name: "a".into(), kind: BrushKind::Scatter(Scatter { art, size: (size, size), ..Default::default() }) };
    let brush = |first: &Node, distance: f64, size: f64| scattered(blend(first, distance), size);
    let along = |path: &BezPath| Node::path(NodeId(0), craft_geom::PathData::from_bezpath(path), Appearance::default());
    let path = |length: f64| along(&line(0.0, 0.0, length, 0.0));
    let marks_overprint =
        |brush: &Brush, n: &Node, width: f64| brush.marks_overprint(&doc, n, &StrokeLayer::new(white.clone(), width), &mut |p| *p == white);
    for (distance, size, width, want) in [
        (10.0, 100.0, 1.0, false),
        (10.0, 200.0, 1.0, true),
        (10.0, 100.0, 2.0, true),
        (5.0, 100.0, 1.0, true),
        (5.0, 50.0, 1.0, false),
        (5.0, 50.0, 2.0, true),
    ] {
        let symbol = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: format!("{distance} pt"), xf: Affine::IDENTITY });
        for (name, art) in [("a blend", blend(&hidden, distance)), ("a symbol", symbol)] {
            let brush = scattered(art, size);
            assert_eq!(marks_overprint(&brush, &path(100.0), width), want, "{name}, steps of {distance} pt, {size}% at {width} pt");
        }
    }
    for (length, want) in [(100.0, false), (20_000.0, true)] {
        assert_eq!(marks_overprint(&brush(&shown, 10.0, 100.0), &path(length), 1.0), want, "white marks along {length} pt");
    }
    let mut offset = path(100.0);
    offset.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 40}), visible: true });
    for (distance, size, want) in [(5.0, 50.0, true), (10.0, 50.0, false), (10.0, 200.0, true)] {
        assert_eq!(marks_overprint(&brush(&hidden, distance, size), &offset, 1.0), want, "an effect, steps of {distance} pt, {size}%");
    }
    // White sides, with the blend at the corners. The path without a corner has more sides than are looked at.
    let (outer_corner, colorization) = (Some(blend(&hidden, 10.0)), Colorization::None);
    let sides = PatternBrush { side: shown.clone(), outer_corner, colorization, ..Default::default() };
    let pattern = Brush { name: "b".into(), kind: BrushKind::Pattern(sides) };
    let corner = along(&BezPath::from_svg("M0 50 L50 50 L50 0").unwrap());
    for (name, n, width, want) in
        [("no corner", &path(20_000.0), 1.0, false), ("a corner", &corner, 1.0, false), ("a larger corner", &corner, 2.0, true)]
    {
        assert_eq!(marks_overprint(&pattern, n, width), want, "{name}");
    }
}

#[test]
fn clipped_text_frame_paints_participate_in_brush_overprint() {
    use vectorcraft_doc::{BrushPlate, TextKind, TextObject, overprint::DiscardWhite};
    let bounds = Rect::new(0.0, 0.0, 20.0, 20.0);
    let white = Paint::solid(Color::WHITE);
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let plate = BrushPlate::new(|_| {}, Some(DiscardWhite::new(true)));
    for (fill, stroke, visible, knocks_out) in [
        (white.clone(), cyan.clone(), true, true),
        (cyan, white, true, true),
        (Paint::solid(Color::BLACK), Paint::None, true, false),
        (Paint::solid(Color::WHITE), Paint::None, false, false),
    ] {
        let mut text = TextObject::point(Point::ZERO, "", Default::default());
        text.kind = TextKind::Area { frame: shapes::rectangle(bounds) };
        let mut appearance = Appearance::basic(fill.clone(), stroke.clone(), 1.0);
        appearance.fill_mut().unwrap().visible = visible;
        text.type_path_paint = Some(Box::new(appearance));
        let mut clip = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
        clip.set_clipping_path(true);
        let mut art = Node::new(NodeId(2), NodeKind::Group { children: vec![Arc::new(clip)], clip: true });

        assert_eq!(brush_has_knockout(&art, &|paint: &Paint| plate.discards_white(paint)), knocks_out);
        if knocks_out {
            darken_brush_paints(&mut art, &|paint: &Paint| plate.discards_white(paint));
            let frame = art.children().unwrap()[0].clip_paint().background.unwrap();
            let blend = |paint: &Paint| if plate.discards_white(paint) { BlendMode::Normal } else { BlendMode::Darken };
            assert_eq!(frame.appearance.fill().unwrap().blend, blend(&fill));
            assert_eq!(frame.appearance.stroke().unwrap().blend, blend(&stroke));
        }
    }
}

/// A white fill or stroke that a group or a clip group has of its own knocks out for the whole brush: an isolated group
/// beside it darkens paint by paint and not as one picture, and the group's other paints darken, in a preview and on a
/// plate. A group's row that draws nothing, or a hidden group, leaves the isolated group one picture.
#[test]
fn a_group_s_own_white_knocks_out_for_the_whole_brush() {
    let white = Paint::solid(Color::WHITE);
    let black = Paint::solid(Color::BLACK);
    let discards = |paint: &Paint| paint == &white;
    let square = |fill: Paint| Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(fill, Paint::None, 0.0));
    let fill = |paint: &Paint| AppearanceItem::Fill(FillLayer::new(paint.clone()));
    let stroke = |paint: &Paint, width: f64| AppearanceItem::Stroke(StrokeLayer::new(paint.clone(), width));
    let clear = AppearanceItem::Fill(FillLayer { opacity: 0.0, ..FillLayer::new(white.clone()) });
    // The row, whether the group clips, whether it is visible, its opacity, and whether the white knocks out.
    let cases = [
        ("a fill", fill(&white), false, true, 1.0, true),
        ("a stroke", stroke(&white, 1.0), false, true, 1.0, true),
        ("a fill of a clip group", fill(&white), true, true, 1.0, true),
        ("a fill at 0%", clear, false, true, 1.0, false),
        ("a stroke of no width", stroke(&white, 0.0), false, true, 1.0, false),
        ("a black fill", fill(&black), false, true, 1.0, false),
        ("a fill of a hidden group", fill(&white), false, false, 1.0, false),
        ("a fill of a group at 0%", fill(&white), false, true, 0.0, false),
    ];
    for (what, row, clip, visible, opacity, knocks_out) in cases {
        let mut isolated = Node::group(NodeId(2), vec![Arc::new(square(black.clone()))]);
        isolated.isolate = true;
        let mut member = square(Paint::None);
        member.set_clipping_path(clip);
        let mut painted = Node::new(NodeId(3), NodeKind::Group { children: vec![Arc::new(member)], clip });
        painted.appearance.items = vec![row, stroke(&black, 1.0)];
        (painted.visible, painted.opacity) = (visible, opacity);
        let art = Node::group(NodeId(4), vec![Arc::new(isolated), Arc::new(painted)]);
        assert_eq!(brush_has_knockout(&art, &discards), knocks_out, "{what}");

        let mut preview = art.clone();
        darken_overprinting_art(std::slice::from_mut(&mut preview), &discards, &|_| false);
        let mut drawn = vec![("preview", preview)];
        if knocks_out {
            let mut plate = art;
            darken_brush_paints(&mut plate, &discards);
            drawn.push(("plate", plate));
        }
        for (view, art) in drawn {
            let [isolated, painted] = &art.children().unwrap()[..] else { panic!("{what}: two groups") };
            let inner = isolated.children().unwrap()[0].appearance.fill().unwrap().blend;
            let (whole, single) = if knocks_out { (BlendMode::Normal, BlendMode::Darken) } else { (BlendMode::Darken, BlendMode::Normal) };
            assert_eq!((isolated.blend, inner), (whole, single), "{what}, {view}");
            if knocks_out {
                let rows: Vec<BlendMode> = painted.appearance.items.iter().map(AppearanceItem::blend).collect();
                assert_eq!(rows, [BlendMode::Normal, BlendMode::Darken], "{what}, {view}");
            }
        }
    }
    // The white fill of a group has nothing to paint when the group has no visible member, and that of a clip group paints
    // the area of a hidden clipping path.
    for (members, clip, knocks_out) in [(1, false, false), (1, true, true), (0, false, false), (0, true, false)] {
        let mut hidden = square(Paint::None);
        hidden.visible = false;
        hidden.set_clipping_path(clip);
        let children = std::iter::repeat_n(Arc::new(hidden), members).collect();
        let mut group = Node::new(NodeId(3), NodeKind::Group { children, clip });
        group.appearance.items = vec![fill(&white)];
        assert_eq!(brush_has_knockout(&group, &discards), knocks_out, "{members} hidden members, clips: {clip}");
    }
    for visible in [false, true] {
        let mut member = square(Paint::None);
        member.visible = visible;
        let mut mask = Node::group(NodeId(2), vec![Arc::new(member)]);
        mask.visible = false;
        mask.set_clipping_path(true);
        let mut group = Node::new(NodeId(3), NodeKind::Group { children: vec![Arc::new(mask)], clip: true });
        group.appearance.items = vec![fill(&white)];
        assert_eq!(brush_has_knockout(&group, &discards), visible, "mask member visible: {visible}");
        assert_eq!(art_knocks_out(&group, &discards), visible, "preview, mask member visible: {visible}");
    }
    // A member that gives the white fill no shape leaves an isolated group beside it one picture.
    let group = |members: Vec<Node>| Node::group(NodeId(5), members.into_iter().map(Arc::new).collect());
    let painted = |mut n: Node| {
        n.appearance.items = vec![fill(&black)];
        n
    };
    let affected = |mut n: Node| {
        n.appearance.effects = vec![Effect { id: "blur.gaussian".into(), params: json!({"radius": 2.0}), visible: true }];
        n
    };
    let compound_shape = |mut n: Node| {
        n.extras_mut().compound_shape = true;
        n
    };
    let image = || Node::clone(&linked_art(10.0, 10.0).children().unwrap()[1]);
    let instance = || Node::new(NodeId(6), NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::IDENTITY });
    let text = |s: &str| Node::new(NodeId(7), NodeKind::Text(Box::new(TextObject::point(Point::ZERO, s, CharStyle::default()))));
    let bent = |content: Node| {
        let kind = vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
        let content = vec![Arc::new(content)];
        let (options, frame) = Default::default();
        Node::new(NodeId(8), NodeKind::Envelope { content, kind: Box::new(kind), fidelity: 50.0, editing: false, options, frame })
    };
    let bare = || square(Paint::None);
    let empty = || Node::path(NodeId(9), Default::default(), Appearance::default());
    let compound = |children: Vec<Node>| {
        let children = children.into_iter().map(Arc::new).collect();
        Node::new(NodeId(10), NodeKind::Compound { children, rule: craft_geom::FillRule::NonZero })
    };
    let decorated = |underline: bool, strikethrough: bool| {
        let style = CharStyle { underline, strikethrough, ..Default::default() };
        Node::new(NodeId(11), NodeKind::Text(Box::new(TextObject::point(Point::ZERO, "  ", style))))
    };
    // Underlined and struck through type that is vertical, or that runs on a path.
    let barred = |s: &str, vertical: bool| {
        let mut t = TextObject::point(Point::ZERO, s, CharStyle { underline: true, strikethrough: true, ..Default::default() });
        t.vertical = vertical;
        if !vertical {
            let path = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
            t.kind = vectorcraft_doc::TextKind::OnPath { path, start: 0.0, end: None };
        }
        Node::new(NodeId(13), NodeKind::Text(Box::new(t)))
    };
    let hidden = |mut n: Node| {
        n.visible = false;
        n
    };
    let repeat = |kind: vectorcraft_doc::RepeatKind, source: Vec<Node>| {
        let source = source.into_iter().map(Arc::new).collect();
        Node::new(NodeId(14), NodeKind::Repeat(vectorcraft_doc::RepeatSpec { kind, source }))
    };
    let grid = |source: Node| {
        let (grid_type, flip_rows, flip_cols) = Default::default();
        let kind = vectorcraft_doc::RepeatKind::Grid { h_spacing: 1.0, v_spacing: 1.0, rows: 2, cols: 2, grid_type, flip_rows, flip_cols };
        repeat(kind, vec![source])
    };
    // A Repeater of `source` in a square boundary.
    let repeater = |source: Node, clipped: bool| {
        let mut options = vectorcraft_doc::repeater::RepeaterGrid::for_source(Rect::new(0.0, 0.0, 5.0, 5.0));
        options.clipped = clipped;
        repeat(vectorcraft_doc::RepeatKind::Repeater(Box::new(options)), vec![source, bare()])
    };
    let clip_group = |mut mask: Node, art: Node| {
        mask.set_clipping_path(true);
        Node::new(NodeId(17), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(art)], clip: true })
    };
    // Only the Repeater with art to copy makes a group that its boundary clips.
    for (source, groups) in [(image(), 1), (empty(), 0), (clip_group(empty(), bare()), 0), (clip_group(bare(), image()), 1)] {
        let clipped = repeater(source, true);
        let NodeKind::Repeat(spec) = &clipped.kind else { panic!("a Repeater") };
        let art = spec.expand(None);
        assert_eq!((art.len(), art.iter().filter(|n| n.clips()).count()), (groups, groups));
    }
    let blend = |first: Node, second: Node| {
        let children = vec![Arc::new(first), Arc::new(second)];
        Node::new(NodeId(15), NodeKind::Blend { children, spec: Box::default() })
    };
    // A blend with a step every 10 pt along the way between its keys.
    let spaced = |first: Node, second: Node| {
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Distance(10.0), ..Default::default() };
        Node::new(NodeId(18), NodeKind::Blend { children: vec![Arc::new(first), Arc::new(second)], spec: Box::new(spec) })
    };
    let far = || Node::path(NodeId(19), shapes::rectangle(Rect::new(100.0, 0.0, 110.0, 10.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    let guide = || {
        let mut n = bare();
        let NodeKind::Path { guide, .. } = &mut n.kind else { panic!("a path") };
        *guide = true;
        n
    };
    let underlined = |s: &str| {
        let style = CharStyle { underline: true, ..Default::default() };
        Node::new(NodeId(20), NodeKind::Text(Box::new(TextObject::point(Point::ZERO, s, style))))
    };
    let intertwined = |n: Node| Node::new(NodeId(16), NodeKind::Intertwine { children: vec![Arc::new(n)] });
    // Area type of spaces in a painted frame: the frame has its own paint, which the group's fill does not take.
    let framed_spaces = || {
        let mut t = TextObject::point(Point::ZERO, "  ", CharStyle::default());
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)) };
        t.type_path_paint = Some(Box::new(Appearance::basic(black.clone(), Paint::None, 0.0)));
        Node::new(NodeId(12), NodeKind::Text(Box::new(t)))
    };
    // The same type in a frame without paint that only Crop Marks draw around.
    let marked_spaces = || {
        let mut n = framed_spaces();
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        let mut frame = Appearance::default();
        frame.items.clear();
        frame.effects = vec![Effect { id: vectorcraft_doc::marks::CROP_MARKS.into(), params: json!({}), visible: true }];
        t.type_path_paint = Some(Box::new(frame));
        n
    };
    // A clip group's white fill paints the region of its clipping path, which type gives by its glyphs without underlines
    // and strikethroughs.
    let masks = [
        ("a path", bare(), true),
        ("a path without points", empty(), false),
        ("a compound path without points", compound(vec![empty()]), false),
        ("a compound path", compound(vec![empty(), bare()]), true),
        ("spaces", text("  "), false),
        ("underlined spaces", decorated(true, false), false),
        ("struck through spaces", decorated(false, true), false),
        ("type", text("A"), true),
        ("zero-width format controls", text("\u{200B}\u{FEFF}"), false),
        ("a group of spaces", group(vec![text("  ")]), false),
        ("bent spaces", bent(text("  ")), false),
        ("an image", image(), true),
        ("a repeat of a path", grid(bare()), true),
        ("a repeat of a path without points", grid(empty()), false),
        ("a repeat of underlined spaces", grid(decorated(true, false)), false),
        ("a repeat of an image", grid(image()), true),
        ("a repeat of spaces in a painted frame", grid(framed_spaces()), false),
        ("a clipped Repeater of an image", repeater(image(), true), true),
        ("a clipped Repeater of a path without points", repeater(empty(), true), false),
        ("a Repeater of a path without points", repeater(empty(), false), false),
        ("a blend of paths without points", blend(empty(), empty()), false),
        ("a blend of underlined spaces", blend(decorated(true, false), decorated(true, false)), false),
        ("a blend of spaces in painted frames", blend(framed_spaces(), framed_spaces()), false),
        ("a blend to a path", blend(empty(), bare()), true),
        ("a blend of images", blend(image(), image()), true),
        ("a blend of instances", blend(instance(), instance()), false),
        ("a blend of clip groups without a clipping shape", blend(clip_group(empty(), bare()), clip_group(empty(), bare())), false),
        ("a blend of clip groups with an image as clipping path", blend(clip_group(image(), bare()), clip_group(image(), bare())), true),
        ("an Intertwine group of a path without points", intertwined(empty()), false),
        ("an Intertwine group of a path", intertwined(bare()), true),
    ];
    for (what, mut mask, knocks_out) in masks {
        mask.set_clipping_path(true);
        let mut clipped = Node::new(NodeId(3), NodeKind::Group { children: vec![Arc::new(mask)], clip: true });
        clipped.appearance.items = vec![fill(&white)];
        assert_eq!(brush_has_knockout(&clipped, &discards), knocks_out, "clipped by {what}");
        assert_eq!(art_knocks_out(&clipped, &discards), knocks_out, "clipped by {what}, preview");
    }
    let instance_shape = || compound_shape(group(vec![instance()]));
    // The steps between these two draw what they make from the hidden path.
    let hidden_shape = || compound_shape(group(vec![hidden(bare())]));
    let empty_shape = || compound_shape(group(vec![empty()]));
    // A Shaper group draws the members after its original shapes, here one without points.
    let shaped = || {
        let mut n = group(vec![group(vec![bare()]), empty()]);
        n.extras_mut().shaper = Some(Box::default());
        n
    };
    let members = [
        ("a compound path without paths", compound(vec![]), false),
        ("a compound path of paths without points", compound(vec![empty(), empty()]), false),
        ("a compound path with one drawn path", compound(vec![empty(), bare()]), true),
        ("type of spaces", text("  "), false),
        ("type of spaces and line breaks", text(" \n\u{a0}\u{3000}"), false),
        ("type of a zero-width space", text("\u{200B}"), false),
        ("type of a byte order mark after a space", text(" \u{FEFF}"), false),
        ("type with a letter after a zero-width space", text("\u{200B}A"), true),
        ("type of a soft hyphen", text("\u{AD}"), true),
        ("underlined zero-width spaces", underlined("\u{200B}\u{200B}"), false),
        ("an underlined space after a zero-width space", underlined("\u{200B} "), true),
        ("type with a letter after a space", text(" A"), true),
        ("underlined spaces", decorated(true, false), true),
        ("struck through spaces", decorated(false, true), true),
        ("spaces in a painted frame", framed_spaces(), false),
        ("bent spaces", bent(text("  ")), false),
        ("an empty group", group(vec![]), false),
        ("an empty group with a fill", painted(group(vec![])), false),
        ("an empty group with an effect", affected(group(vec![])), false),
        ("a group of an empty group", group(vec![group(vec![])]), false),
        ("a group of a path", group(vec![bare()]), true),
        ("a path without points", empty(), false),
        ("type", text("A"), true),
        ("type without characters", text(""), false),
        ("an image", image(), false),
        ("an instance", instance(), false),
        ("a compound shape of an instance", compound_shape(group(vec![instance()])), true),
        ("a bent image", bent(image()), false),
        ("a bent path", bent(bare()), true),
        ("vertical underlined spaces", barred("  ", true), false),
        ("vertical underlined type", barred("A", true), true),
        ("underlined spaces on a path", barred("  ", false), false),
        ("underlined type on a path", barred("A", false), true),
        ("a repeat of a path", grid(bare()), true),
        ("a repeat of a hidden path", grid(hidden(bare())), false),
        ("a repeat of a path without points", grid(empty()), false),
        ("a repeat of underlined spaces", grid(decorated(true, false)), true),
        ("a repeat of an image", grid(image()), false),
        ("a repeat of spaces in a painted frame", grid(framed_spaces()), true),
        ("bent spaces in a painted frame", bent(framed_spaces()), true),
        ("bent spaces in a frame with Crop Marks alone", bent(marked_spaces()), false),
        ("a clipped Repeater of an image", repeater(image(), true), true),
        ("a clipped Repeater of a repeat of an image", repeater(grid(image()), true), true),
        ("a clipped Repeater of a repeat of a path without points", repeater(grid(empty()), true), false),
        ("a clipped Repeater of spaces", repeater(text("  "), true), true),
        ("a Repeater of an image", repeater(image(), false), false),
        ("a clipped Repeater of a path without points", repeater(empty(), true), false),
        ("a Repeater of a path without points", repeater(empty(), false), false),
        ("a blend of paths without points", blend(empty(), empty()), false),
        ("a blend of underlined spaces", blend(decorated(true, false), decorated(true, false)), true),
        ("a blend of spaces in painted frames", blend(framed_spaces(), framed_spaces()), true),
        ("a blend of hidden paths", blend(hidden(bare()), hidden(bare())), true),
        ("a blend of hidden paths without steps", spaced(hidden(bare()), hidden(bare())), false),
        ("a blend of hidden paths with steps", spaced(hidden(bare()), hidden(far())), true),
        ("a blend of a path and a hidden one without steps", spaced(bare(), hidden(bare())), true),
        ("a blend of groups of hidden paths without steps", spaced(group(vec![hidden(bare())]), group(vec![hidden(bare())])), false),
        ("a blend of guides without steps", spaced(guide(), guide()), false),
        ("a blend of images", blend(image(), image()), false),
        ("a blend of instances", blend(instance(), instance()), false),
        ("a blend of an image to a path", blend(image(), bare()), true),
        ("a compound shape of a blend of instances", compound_shape(group(vec![blend(instance(), instance())])), true),
        ("a blend of compound shapes of instances", blend(instance_shape(), instance_shape()), true),
        ("a blend of a compound shape of a hidden path to one of a path without points", blend(hidden_shape(), empty_shape()), true),
        ("a blend of groups of hidden paths", blend(group(vec![hidden(bare())]), group(vec![hidden(bare())])), true),
        ("a blend of Shaper groups that draw no shape", blend(shaped(), shaped()), false),
        ("a blend of repeats of images", blend(grid(image()), grid(image())), false),
        ("a blend of clip groups without a clipping shape", blend(clip_group(empty(), bare()), clip_group(empty(), bare())), false),
        ("a blend of clip groups of a path", blend(clip_group(bare(), image()), clip_group(bare(), image())), true),
        ("a clipped Repeater of a clip group without a clipping shape", repeater(clip_group(empty(), bare()), true), false),
        ("a clipped Repeater of art clipped by spaces in a frame", repeater(clip_group(framed_spaces(), bare()), true), true),
        ("a clipped Repeater of a clip group of a path", repeater(clip_group(bare(), image()), true), true),
        ("an Intertwine group of a path without points", intertwined(empty()), false),
        ("an Intertwine group of a path", intertwined(bare()), true),
    ];
    for (what, member, knocks_out) in members {
        let mut isolated = group(vec![square(black.clone())]);
        isolated.isolate = true;
        let mut white_group = group(vec![member]);
        white_group.appearance.items = vec![fill(&white)];
        let mut art = group(vec![isolated, white_group]);
        assert_eq!(brush_has_knockout(&art, &discards), knocks_out, "{what}");
        darken_overprinting_art(std::slice::from_mut(&mut art), &discards, &|_| false);
        let whole = if knocks_out { BlendMode::Normal } else { BlendMode::Darken };
        assert_eq!(art.children().unwrap()[0].blend, whole, "{what}, preview");
    }
}

/// A preview draws a brush piece's hidden root and skips its hidden members.
#[test]
fn preview_overprints_include_a_hidden_brush_root() {
    let white = Paint::solid(Color::WHITE);
    let discards = |paint: &Paint| paint == &white;
    let look = Appearance {
        items: vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK))), AppearanceItem::Fill(FillLayer::new(white.clone()))],
        ..Appearance::default()
    };
    let mut piece = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
    piece.visible = false;
    let mut group = Node::group(NodeId(2), vec![Arc::new(piece.clone())]);
    group.isolate = true;
    assert!(!art_knocks_out(&group, &discards));
    darken_overprinting_art(std::slice::from_mut(&mut group), &discards, &|_| false);
    assert_eq!(group.blend, BlendMode::Darken);
    assert_eq!(group.children().unwrap()[0].appearance, piece.appearance);

    assert!(!brush_has_knockout(&piece, &discards));
    assert!(art_knocks_out(&piece, &discards));
    darken_overprinting_art(std::slice::from_mut(&mut piece), &discards, &|_| false);
    assert_eq!(piece.appearance.items[0].blend(), BlendMode::Darken);
    assert_eq!(piece.appearance.items[1].blend(), BlendMode::Normal);
}

/// White spaces in preview knock out where an underline can draw.
#[test]
fn preview_white_spaces_knock_out_only_with_a_drawn_bar() {
    use vectorcraft_doc::TextRun;

    let white = Paint::solid(Color::WHITE);
    let discards = |paint: &Paint| paint == &white;
    let style = CharStyle { font_family: "Source Sans 3".into(), ..Default::default() };
    let mut t = TextObject::point(Point::ZERO, "i", style.clone());
    t.runs.push(TextRun::new("   ", CharStyle { fill: white.clone(), ..style.clone() }));
    t.runs.push(TextRun::new("i", style));
    for (underline, vertical, knocks_out) in [(false, false, false), (true, false, true), (true, true, false)] {
        t.runs[1].style.underline = underline;
        t.vertical = vertical;
        let art = Node::new(NodeId(1), NodeKind::Text(Box::new(t.clone())));
        assert_eq!(art_knocks_out(&art, &discards), knocks_out, "underline {underline}, vertical {vertical}");
        assert!(brush_has_knockout(&art, &discards));
    }
}

/// White characters whose fill or stroke is at 0% opacity don't knock out, in preview or on the plates.
#[test]
fn white_characters_at_no_opacity_do_not_knock_out() {
    let white = Paint::solid(Color::WHITE);
    let discards = |paint: &Paint| paint == &white;
    let style = CharStyle { font_family: "Source Sans 3".into(), stroke_width: 1.0, ..Default::default() };
    for (fill, stroke, fill_opacity, stroke_opacity, knocks_out) in [
        (white.clone(), Paint::None, 0.0, 1.0, false),
        (white.clone(), Paint::None, 0.01, 0.0, true),
        (Paint::None, white.clone(), 1.0, 0.0, false),
        (Paint::None, white.clone(), 0.0, 0.01, true),
        (white.clone(), white.clone(), 0.0, 0.0, false),
    ] {
        let style = CharStyle { fill, stroke, fill_opacity, stroke_opacity, ..style.clone() };
        let art = Node::new(NodeId(1), NodeKind::Text(Box::new(TextObject::point(Point::ZERO, "i", style))));
        assert_eq!(art_knocks_out(&art, &discards), knocks_out, "fill {fill_opacity}, stroke {stroke_opacity}");
        assert_eq!(brush_has_knockout(&art, &discards), knocks_out, "fill {fill_opacity}, stroke {stroke_opacity}");
    }
}

/// White characters that draw nothing don't knock out in preview. A soft hyphen can draw a hyphen.
#[test]
fn preview_white_format_controls_do_not_knock_out() {
    let white = Paint::solid(Color::WHITE);
    let discards = |paint: &Paint| paint == &white;
    let style = CharStyle { font_family: "Source Sans 3".into(), fill: white.clone(), ..Default::default() };
    for (text, knocks_out) in [("\u{200B}", false), (" \u{200B}", false), ("\u{FEFF}", false), ("\u{200B}i", true), ("\u{AD}", true)] {
        let art = Node::new(NodeId(1), NodeKind::Text(Box::new(TextObject::point(Point::ZERO, text, style.clone()))));
        assert_eq!(art_knocks_out(&art, &discards), knocks_out, "{text:?}");
        // The plates count every white run where they decide how the groups of the brush blend, so the preview does.
        let mut group = Node::group(NodeId(2), vec![]);
        group.isolate = true;
        let mut pieces = [group, art];
        darken_overprinting_art(&mut pieces, &discards, &|_| false);
        assert_eq!(pieces[0].blend, BlendMode::Normal, "the group beside {text:?}");
    }
}

/// The clipping path's paint and brushed stroke count wherever it lies in its clip group; the
/// clipped art's brushed stroke does not, as the clip keeps it inside.
#[test]
fn a_clipping_path_counts_above_or_below_the_art_it_clips() {
    use vectorcraft_doc::{BrushPlate, overprint::DiscardWhite};
    let bar = |id: u64, fill: Color, width: f64| {
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut n = Node::path(NodeId(id), path, Appearance::basic(Paint::solid(fill), Paint::None, 0.0));
        n.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(StrokeLayer { brush: Some("s".into()), ..stroke(width) }));
        n
    };
    let mut clip = bar(1, Color::WHITE, 1.0);
    clip.set_clipping_path(true);
    let art = bar(2, Color::BLACK, 5.0);
    let plate = BrushPlate::new(|_| {}, Some(DiscardWhite::new(true)));
    for (order, children) in [("below", vec![clip.clone(), art.clone()]), ("above", vec![art, clip])] {
        let children = children.into_iter().map(Arc::new).collect();
        let group = Node::new(NodeId(3), NodeKind::Group { children, clip: true });
        assert!(brush_has_knockout(&group, &|paint: &Paint| plate.discards_white(paint)), "the white fill, {order}");
        // The room for a 1 pt stroke, out to the points its art runs to at the right angles.
        let reach = reach_within(&Document::new(1.0, 1.0).symbol_boxes(), &group);
        assert!((reach - 24.0 * std::f64::consts::SQRT_2).abs() < 1e-9, "the 1 pt stroke's reach, {order}: {reach}");
    }
}

#[test]
fn lookup_prepares_only_requested_mounted_brushes() {
    use vectorcraft_doc::placed_document::{PageBox, prime};
    use vectorcraft_doc::{ImageBlob, LinkInfo, PlacedDocument};
    let frame = Rect::new(0.0, 0.0, 20.0, 20.0);
    let mut doc = Document::new(20.0, 20.0);
    let mut source = doc.clone();
    let mut small = calli(0.0, 100.0, 10.0);
    small.name = "Pen".into();
    let mut large = calli(0.0, 100.0, 100.0);
    large.name = "Pen".into();
    let mut unrelated = calli(0.0, 100.0, 30.0);
    unrelated.name = "Pen 2".into();
    source.unknown.insert(DOC_KEY.into(), json!([small, large, unrelated]));
    let placement = |key: &str| PlacedDocument {
        link: LinkInfo::new("mounted-brushes.vectorcraft"),
        key: key.into(),
        bounding: false,
        page_box: PageBox::Crop,
        width: frame.width(),
        height: frame.height(),
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let original = placement("lookup-source");
    let alias = placement("lookup-mask");
    let blob = ImageBlob::new("application/json", vec![4, 2]);
    prime(&original, blob.bytes.clone(), (source, Node::group(NodeId(0), vec![]), frame));
    doc.images.insert(original.key.clone(), blob);
    let mut host = calli(0.0, 100.0, 40.0);
    host.name = "placed:lookup-mask/Pen 3".into();
    let mut fallback = host.clone();
    fallback.name = "Missing".into();
    store(&mut doc, &[host.clone(), fallback]);
    crate::scope_placed_brushes(&mut doc);
    doc.mount_placed_resources([original.clone()]);
    doc.mount_placed_aliases(&doc.clone(), [(original.key, alias)]);
    let lookup = BrushLookup::default();
    assert_eq!(lookup.get(&doc, &host.name).unwrap().kind, host.kind);
    assert!(lookup.mounted.borrow().is_empty(), "a host brush leaves both mounted libraries untouched");

    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
    stroke.brush = Some("Pen 3".into());
    stroke.brush_placement = Some(Arc::from("lookup-mask"));
    let brush = lookup.stroke(&doc, &stroke).unwrap();
    assert_eq!(brush.kind, large.kind);
    assert!(Arc::ptr_eq(&brush, &lookup.stroke(&doc, &stroke).unwrap()));
    assert_eq!(lookup.mounted.borrow()["lookup-mask"].len(), 1, "only the requested brush is retained");
    let mut n = Node::path(NodeId(9), craft_geom::PathData::from_bezpath(&line(0.0, 0.0, 200.0, 0.0)), Appearance::default());
    n.appearance.items = vec![vectorcraft_doc::AppearanceItem::Stroke(stroke.clone())];
    let room = reach(&doc.symbol_boxes(), &n);
    assert!((50.0..100.0).contains(&room), "the room of the placed document's 100 pt nib, not {room}");

    stroke.brush = Some("Missing".into());
    assert!(lookup.stroke(&doc, &stroke).is_none(), "a missing linked brush cannot fall back to the host");
    assert!(lookup.mounted.borrow()["lookup-mask"]["Missing"].is_none());
    stroke.brush_placement = Some(Arc::from("missing-placement"));
    assert!(lookup.stroke(&doc, &stroke).is_none());
    stroke.brush_placement = None;
    assert!(lookup.stroke(&doc, &stroke).is_some());
}

/// When a document tells a placed file's swatches from its own, the file's brushes link their
/// colors as the rest of its art does: to a free private name for a swatch only the file defines, and
/// to none for a swatch the document defines differently. A library kept for the same file
/// without that is not reused.
#[test]
fn mounted_brushes_link_swatches_as_the_art_of_their_file() {
    use vectorcraft_color::Swatch;
    use vectorcraft_doc::placed_document::{PageBox, prime};
    use vectorcraft_doc::{ImageBlob, LinkInfo, PlacedDocument};

    fn links(brush: &Brush) -> Vec<Option<String>> {
        let fills = brush.art()[0].children().unwrap().iter().map(|n| n.appearance.fill().unwrap().paint.clone());
        fills.map(|paint| if let Paint::Solid { swatch, .. } = paint { swatch } else { panic!("solid fill") }).collect()
    }
    let spot = |name: &str, color: Color| Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true };
    let filled = |name: &str| {
        let mut n = rect_art(10.0, 10.0);
        n.appearance.fill_mut().unwrap().paint = Paint::Solid { color: Color::BLACK, swatch: Some(name.into()), tint: 1.0 };
        Arc::new(n)
    };
    let frame = Rect::new(0.0, 0.0, 20.0, 20.0);
    let mut host = Document::new(20.0, 20.0);
    let mut source = host.clone();
    source.swatches.extend(["Own", "Clash", "Same"].map(|name| spot(name, Color::BLACK)));
    let art = Node::group(NodeId(0), ["Own", "Clash", "Same"].map(filled).to_vec());
    store(&mut source, &[art_brush(art, ArtScale::Stretch)]);
    let name = stored_library(&source).remove(0).name;
    host.swatches.extend([spot("Clash", Color::WHITE), spot("Same", Color::BLACK)]);
    let p = PlacedDocument {
        link: LinkInfo::new("brush-swatches.vectorcraft"),
        key: "brush-swatches".into(),
        bounding: false,
        page_box: PageBox::Crop,
        width: frame.width(),
        height: frame.height(),
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let blob = ImageBlob::new("application/json", b"brush-swatches".to_vec());
    prime(&p, blob.bytes.clone(), (source, Node::group(NodeId(0), vec![]), frame));
    host.images.insert(p.key.clone(), blob);
    crate::scope_placed_brushes(&mut host);
    let mut separate = host.clone();
    separate.separate_placed_swatches();
    let mut stroke = stroke(1.0);
    stroke.brush = Some(name.clone());
    stroke.brush_placement = Some(Arc::from(p.key.as_str()));
    let own = "placed:brush-swatches/swatch/Own";
    let mut taken = host.clone();
    for (doc, expected) in [(&mut host, [Some("Own"), Some("Clash"), Some("Same")]), (&mut separate, [Some(own), None, Some("Same")])] {
        doc.mount_placed_resources([p.clone()]);
        let expected = expected.map(|link| link.map(str::to_owned));
        assert_eq!(links(&BrushLookup::default().stroke(doc, &stroke).unwrap()), expected);
        let (_, library) = mounted_libraries(doc).next().unwrap();
        assert_eq!(links(&library[&name]), expected);
    }
    assert!(host.mounted_brush_identity() != separate.mounted_brush_identity());

    // A document with a swatch of that private name keeps it, and the brush links to the file's.
    taken.swatches.push(spot(own, Color::WHITE));
    taken.separate_placed_swatches();
    taken.mount_placed_resources([p.clone()]);
    let found = links(&BrushLookup::default().stroke(&taken, &stroke).unwrap());
    let (_, library) = mounted_libraries(&taken).next().unwrap();
    assert_eq!(links(&library[&name]), found);
    let linked = found[0].as_deref().unwrap();
    assert_ne!(linked, own);
    assert_eq!(taken.swatch(linked), Some(&spot(linked, Color::BLACK)));
    assert_eq!(taken.swatch(own), Some(&spot(own, Color::WHITE)));
}

#[test]
fn rebased_brushes_preserve_random_seeds() {
    let d = Document::new(100.0, 100.0);
    let p = line(5.0, 5.0, 95.0, 5.0);
    let origin = craft_geom::Vec2::new(100_000.0, -20_000.0);
    let remote = craft_geom::Affine::translate(origin) * p.clone();
    let stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 4.0);
    let mut brush = scatter_brush(100.0);
    let BrushKind::Scatter(scatter) = &mut brush.kind else { panic!("scatter brush") };
    scatter.scatter = (15.0, 100.0);
    let at = |path, offset| drawing_pieces_at(&d, &brush, path, &stroke, None, offset).0;
    let original = at(&remote, craft_geom::Vec2::ZERO);
    let rebased = at(&p, origin);
    let changed = at(&p, craft_geom::Vec2::ZERO);
    assert!(!rebased.is_empty());
    assert_eq!(original.len(), rebased.len());
    assert_ne!(changed, rebased);
    for (remote, local) in original.iter().zip(&rebased) {
        let small = local.visual_bounds().unwrap().center();
        let large = remote.visual_bounds().unwrap().center();
        assert!(small.distance(large - origin) < 1e-7);
    }
}

/// Under a working RGB space other than sRGB, Hue Shift turns the hue a color shows and keeps the
/// saturation and brightness it shows.
#[test]
fn hue_shift_turns_the_shown_hue_under_a_wide_working_space() {
    use vectorcraft_color::cms;
    let settings = cms::ColorSettings { rgb: cms::PROPHOTO_RGB.into(), ..Default::default() };
    cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
        let (art, key, to) = (Color::rgb(0.5, 0.3, 0.4), Color::rgb(0.6, 0.3, 0.2), Color::rgb(0.3, 0.6, 0.3));
        let mut n = rect_art(10.0, 4.0);
        n.appearance.set_fill(Paint::solid(art));
        colorize(&mut n, Colorization::HueShift { key }, &Paint::solid(to));
        let [h, s, v] = art.to_hsb();
        let turned = (h + to.to_hsb()[0] - key.to_hsb()[0]).rem_euclid(360.0);
        let want = vectorcraft_color::hsb_to_rgb([turned, s, v]);
        let got = n.appearance.fill_paint().color().unwrap().to_rgb();
        assert!((0..3).all(|i| (got[i] - want[i]).abs() < 1.0 / 255.0), "{got:?}, not {want:?}");
    });
}

/// A document whose only brush is `brush`, named "Reach", and a path along `bp` with a 1 pt stroke it
/// paints.
fn reach_scene(mut brush: Brush, bp: &BezPath) -> (Document, Node) {
    brush.name = "Reach".into();
    let mut d = Document::new(100.0, 100.0);
    store(&mut d, &[brush]);
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    appearance.stroke_mut().unwrap().brush = Some("Reach".into());
    (d, Node::path(NodeId(7), craft_geom::PathData::from_bezpath(bp), appearance))
}

/// How far the brush art of `n`'s stroke paints past the box of its path.
fn painted_past(d: &Document, n: &Node) -> f64 {
    let art = stroke_pieces(d, &library(d)[0], &node_bezpath(n).unwrap(), n.appearance.stroke().unwrap());
    let (art, path) = (pieces_bounds(&art).unwrap(), n.geometric_bounds().unwrap());
    [path.x0 - art.x0, path.y0 - art.y0, art.x1 - path.x1, art.y1 - path.y1].into_iter().fold(0.0, f64::max)
}

/// The room left for brush art holds what each kind of brush paints past a path with a 1 pt stroke,
/// farther than the 24 pt every brush is given.
#[test]
fn reach_holds_the_art_a_wide_brush_paints() {
    let straight = line(0.0, 0.0, 200.0, 0.0);
    let mut varied = calli(0.0, 100.0, 100.0);
    let BrushKind::Calligraphic(c) = &mut varied.kind else { panic!("calligraphic brush") };
    c.variation = [0.0, 0.0, 20.0];
    let mut scattered = scatter_brush(100.0);
    let BrushKind::Scatter(s) = &mut scattered.kind else { panic!("scatter brush") };
    s.scatter = (1000.0, 1000.0);
    let mut pattern = pattern_brush(PatternFit::Stretch, false);
    let BrushKind::Pattern(p) = &mut pattern.kind else { panic!("pattern brush") };
    p.side = rect_art(10.0, 100.0);
    let mut corners = pattern_brush(PatternFit::Stretch, true);
    let BrushKind::Pattern(p) = &mut corners.kind else { panic!("pattern brush") };
    p.outer_corner = Some(rect_art(100.0, 100.0));
    p.inner_corner = Some(rect_art(100.0, 100.0));
    let mut bend = line(0.0, 0.0, 200.0, 0.0);
    bend.line_to((200.0, 200.0));
    let bristle = Bristle { size: 100.0, density: 100.0, ..Default::default() };
    let cases = [
        ("a 100 pt nib", calli(0.0, 100.0, 100.0), &straight),
        ("a nib of 80 to 120 pt", varied, &straight),
        ("art 100 pt high", art_brush(rect_art(10.0, 100.0), ArtScale::Stretch), &straight),
        ("art stretched 20 times in proportion", art_brush(rect_art(10.0, 4.0), ArtScale::Proportional), &straight),
        ("copies 40 pt off the path", scattered, &straight),
        ("a side tile 100 pt high", pattern, &straight),
        ("corner tiles 100 pt wide", corners, &bend),
        ("a 100 pt bristle brush", Brush { name: "b".into(), kind: BrushKind::Bristle(bristle) }, &straight),
    ];
    for (what, brush, bp) in cases {
        let (d, n) = reach_scene(brush, bp);
        let (painted, room) = (painted_past(&d, &n), reach(&d.symbol_boxes(), &n));
        assert!(painted > 24.0, "{what}: the art is {painted} pt past the path");
        assert!(room >= painted, "{what}: {room} pt of room, {painted} pt painted");
        assert!(room < 1000.0, "{what}: {room} pt of room");
    }
}

/// Automatic corner tiles run to the diagonal of a sharp corner, inside the room left for them.
#[test]
fn reach_holds_automatic_corners_at_a_sharp_turn() {
    let mut bp = line(0.0, 0.0, 300.0, 0.0);
    bp.line_to((0.0, 60.0));
    for source in AUTO {
        let (d, n) = reach_scene(auto_corner_brush(Some(source), Some(source)), &bp);
        let (painted, room) = (painted_past(&d, &n), reach(&d.symbol_boxes(), &n));
        assert!(room >= painted, "{source:?}: {room} pt of room, {painted} pt painted");
    }
}

/// `b` with a side tile 210 pt long that repeats every 10 pt: it runs 100 pt past both ends of its
/// frame.
fn past_its_frame(mut b: Brush) -> Brush {
    let BrushKind::Pattern(p) = &mut b.kind else { panic!("pattern brush") };
    (p.side, p.side_frame) = (rect_art(210.0, 10.0), Some(Rect::new(100.0, -5.0, 110.0, 5.0)));
    b
}

/// Art past the frame of a tile keeps its length along the path where the art bends or a profile
/// varies its width, however small the brush is drawn. The strokes past the ends of an art brush's art
/// are drawn as small as the brush. The room holds them.
#[test]
fn reach_holds_what_small_art_paints_past_its_frame() {
    let straight = line(0.0, 0.0, 200.0, 0.0);
    // Level at both ends.
    let mut curve = BezPath::new();
    curve.move_to((0.0, 0.0));
    curve.curve_to((50.0, 0.0), (150.0, 40.0), (200.0, 40.0));
    let tiles = past_its_frame(scaled_pattern(PatternFit::Stretch, false, 10.0, None, None));
    // A 60 pt stroke, 30 pt past each end of the art.
    let stroked = |scale| {
        let mut art = rect_art(10.0, 4.0);
        art.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 60.0).into();
        art.appearance.stroke_mut().unwrap().join = vectorcraft_doc::LineJoin::Round;
        let mut b = art_brush(art, scale);
        let BrushKind::Art(a) = &mut b.kind else { panic!("art brush") };
        a.width = 1.0;
        b
    };
    let cases = [
        ("tiles on a curve", tiles.clone(), &curve, false, 24.0),
        ("tiles with a width profile", tiles, &straight, true, 24.0),
        // 30 pt at 1 %, and at 20 times that in proportion.
        ("stroked art", stroked(ArtScale::Stretch), &straight, true, 0.3),
        ("stroked art in proportion", stroked(ArtScale::Proportional), &straight, true, 6.0),
    ];
    for (what, brush, bp, profiled, least) in cases {
        let (d, mut n) = reach_scene(brush, bp);
        if profiled {
            let profile = vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.5, 0.5)] };
            n.appearance.stroke_mut().unwrap().set_width_profile(Some(profile));
        }
        let (painted, room) = (painted_past(&d, &n), reach(&d.symbol_boxes(), &n));
        assert!(painted > least, "{what}: the art is {painted} pt past the path");
        assert!(room >= painted, "{what}: {room} pt of room, {painted} pt painted");
        assert!(room < 1000.0, "{what}: {room} pt of room");
    }
}

/// An automatic corner stretches what its side tile draws past its frame with the tile, most of all
/// in a centered one, where that runs far past the ends of short arms.
#[test]
fn reach_holds_automatic_corners_of_a_tile_larger_than_its_frame() {
    // The diagonal of this turn is 49.5 pt ahead of the corner, just inside the 50 pt arms.
    let mut bp = line(0.0, 0.0, 50.0, 0.0);
    bp.line_to((1.0, 10.0));
    for source in AUTO {
        let (d, n) = reach_scene(past_its_frame(auto_corner_brush(Some(source), Some(source))), &bp);
        let (painted, room) = (painted_past(&d, &n), reach(&d.symbol_boxes(), &n));
        assert!(source != CornerSource::AutoCentered || painted > 1900.0, "{source:?}: the art is {painted} pt past the path");
        assert!(room >= painted, "{source:?}: {room} pt of room, {painted} pt painted");
    }
}

/// Art and tiles that follow the stroke's width profile are given the room of its widest point, and
/// corner tiles the room of the shift that a profile wider on one side gives them.
#[test]
fn reach_holds_the_art_a_width_profile_widens() {
    let straight = line(0.0, 0.0, 200.0, 0.0);
    let mut turn = line(0.0, 0.0, 300.0, 0.0);
    turn.line_to((0.0, 60.0));
    let high = |mut brush: Brush| {
        let BrushKind::Pattern(p) = &mut brush.kind else { panic!("pattern brush") };
        p.side = rect_art(10.0, 40.0);
        brush
    };
    let cases = [
        ("art", art_brush(rect_art(10.0, 40.0), ArtScale::Stretch), &straight),
        ("side tiles", high(scaled_pattern(PatternFit::Stretch, false, 100.0, None, None)), &straight),
        ("corner tiles", high(scaled_pattern(PatternFit::Stretch, true, 100.0, None, None)), &turn),
        ("automatic corners", high(auto_corner_brush(Some(CornerSource::AutoSliced), Some(CornerSource::AutoSliced))), &turn),
    ];
    for (what, brush, bp) in cases {
        for (left, right) in [(4.0, 0.0), (0.0, 4.0)] {
            let (d, mut n) = reach_scene(brush.clone(), bp);
            let plain = reach(&d.symbol_boxes(), &n);
            let profile = vectorcraft_doc::WidthProfile { points: vec![(0.0, left, right), (1.0, left, right)] };
            n.appearance.stroke_mut().unwrap().set_width_profile(Some(profile));
            let (painted, room) = (painted_past(&d, &n), reach(&d.symbol_boxes(), &n));
            // 80 pt on one side of a straight path, past the 16 × 4 + 8 pt left for any 4 pt stroke.
            assert!(bp != &straight || painted > 72.0, "{what}: the art is {painted} pt past the path");
            assert!(room >= painted, "{what}: {room} pt of room, {painted} pt painted");
            assert!(room > plain, "{what}: {room} pt of room, {plain} pt without the profile");
        }
    }
}

/// A stroke that sets its brush's size for itself is given the room that size takes.
#[test]
fn reach_follows_the_strokes_own_brush_settings() {
    let (d, mut n) = reach_scene(calli(0.0, 100.0, 3.0), &line(0.0, 0.0, 200.0, 0.0));
    assert_eq!(reach(&d.symbol_boxes(), &n), 24.0, "16 × the 1 pt stroke + 8");
    n.appearance.stroke_mut().unwrap().brush_options.insert("size".into(), json!(100.0));
    let room = reach(&d.symbol_boxes(), &n);
    assert!(painted_past(&d, &n) > 24.0);
    assert!((50.0..100.0).contains(&room), "{room}");
}

/// The room tells when the brush art can have live effects: visible ones on the art, on a fill, on an object
/// in it or in a mask, or in the art of a symbol.
#[test]
fn room_tells_whether_the_brush_art_can_have_live_effects() {
    use std::sync::Arc;

    let effect = |visible| vec![vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: json!({"offset": 40}), visible }];
    let plain = rect_art(10.0, 4.0);
    let with = |visible| {
        let mut n = plain.clone();
        n.appearance.effects = effect(visible);
        n
    };
    let mut on_fill = plain.clone();
    *on_fill.appearance.items[0].effects_mut() = effect(true);
    let masked = plain.clone().with_mask(Some(Box::new(OpacityMask::new(with(true), true))));
    let stamp = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: Affine::IDENTITY });
    let arts = [
        ("plain art", plain.clone(), false),
        ("a hidden effect", with(false), false),
        ("an effect", with(true), true),
        ("an effect on the fill", on_fill, true),
        ("an effect in a group", Node::group(NodeId(0), vec![Arc::new(plain.clone()), Arc::new(with(true))]), true),
        ("an effect in a mask", masked, true),
        ("a symbol", stamp, true),
    ];
    for (what, art, can) in arts {
        let brush = Brush { name: String::new(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) };
        let (d, n) = reach_scene(brush, &line(0.0, 0.0, 200.0, 0.0));
        let boxes = d.symbol_boxes();
        assert_eq!(reach_and_effects(&boxes, &n, Default::default()), (reach(&boxes, &n), can), "{what}");
    }
}

/// A small brush, and one the document lacks, are given the least room; a stroke without a paint
/// draws no brush art and is given none.
#[test]
fn reach_leaves_the_least_room_for_a_small_or_missing_brush() {
    let (d, mut n) = reach_scene(calli(0.0, 100.0, 3.0), &line(0.0, 0.0, 200.0, 0.0));
    let boxes = d.symbol_boxes();
    n.appearance.stroke_mut().unwrap().width = 4.0;
    assert_eq!(reach(&boxes, &n), 72.0, "16 × the 4 pt stroke + 8");
    n.appearance.stroke_mut().unwrap().brush = Some("Missing".into());
    assert_eq!(reach(&boxes, &n), 72.0);
    n.appearance.stroke_mut().unwrap().paint = Paint::None;
    assert_eq!(reach(&boxes, &n), 0.0);
}

/// A brush of any size is given no more room than a standard canvas is wide.
#[test]
fn reach_is_bounded_for_a_brush_of_any_size() {
    // Kept in proportion along 200 pt, art 0.001 pt long and 100 pt high reaches 10 million pt.
    let (d, n) = reach_scene(art_brush(rect_art(1e-3, 100.0), ArtScale::Proportional), &line(0.0, 0.0, 200.0, 0.0));
    assert_eq!(reach(&d.symbol_boxes(), &n), vectorcraft_doc::MAX_COORD);
    // A definition that says 1e300 pt is read as the largest nib there is.
    let (d, mut n) = reach_scene(calli(0.0, 100.0, 1e300), &line(0.0, 0.0, 200.0, 0.0));
    let room = reach(&d.symbol_boxes(), &n);
    assert!((648.0..700.0).contains(&room), "{room}");
    n.appearance.stroke_mut().unwrap().width = 1e300;
    assert_eq!(reach(&d.symbol_boxes(), &n), vectorcraft_doc::MAX_COORD, "a stroke of any width");
}

/// The room along a path holds each variation a random brush draws along copies of it, without the
/// least room every stroke is given, and is the room of an object that stores that path.
#[test]
fn room_along_a_path_holds_each_variation_of_a_random_brush() {
    let mut scattered = scatter_brush(100.0);
    let BrushKind::Scatter(s) = &mut scattered.kind else { panic!("scatter brush") };
    (s.scatter, s.size) = ((0.0, 1000.0), (50.0, 200.0));
    let mut nib = calli(0.0, 100.0, 10.0);
    let BrushKind::Calligraphic(c) = &mut nib.kind else { panic!("calligraphic brush") };
    c.variation = [0.0, 0.0, 8.0];
    // Copies up to 40 pt away and √(10² + 4²) / 2 pt from center to corner, at 200%; an 18 pt nib.
    for (what, brush, most) in [("scatter", scattered, 80.0 + 116.0f64.sqrt()), ("nib", nib, 9.0)] {
        let (d, n) = reach_scene(brush, &line(0.0, 0.0, 40.0, 0.0));
        let boxes = d.symbol_boxes();
        let along = |n: &Node| room_along(&boxes, &node_bezpath(n).unwrap(), n.appearance.stroke().unwrap());
        let room = along(&n);
        assert_eq!(room, crate::room(&boxes, &n), "{what}");
        assert!((most - 1e-6..most * 2.0).contains(&room.past()), "{what}: {}", room.past());
        for i in 0..64 {
            let mut moved = n.clone();
            moved.transform(Affine::translate((f64::from(i) * 7.0, 0.0)), false);
            let painted = painted_past(&d, &moved);
            assert!(painted <= room.past() + 1e-6, "{what}: {} pt of room, {painted} pt painted", room.past());
        }
        let far = room.holding(500.0);
        assert!(near(far.past(), 500.0, 1e-6) && room.holding(1.0) == room, "{what}");
        assert!(near(far.scaled(2.0, 3.0, true).past(), 1000.0, 1e-6), "{what}: the weight alone scales it");
    }
    // Art scaled in proportion widens with the subpath it is on, and not with the others.
    let one = line(0.0, 0.0, 40.0, 0.0);
    let mut two = one.clone();
    two.extend(line(0.0, 10.0, 30.0, 10.0));
    let (d, n) = reach_scene(art_brush(rect_art(10.0, 4.0), ArtScale::Proportional), &one);
    let past = |bp: &BezPath| room_along(&d.symbol_boxes(), bp, n.appearance.stroke().unwrap()).past();
    assert!(past(&one) >= painted_past(&d, &n), "{}", past(&one));
    assert_eq!(past(&two), past(&one));
    // A path too short for a copy has the room a longer one takes.
    let (d, n) = reach_scene(scatter_brush(100.0), &line(0.0, 0.0, 4.0, 0.0));
    let (bp, stroke) = (node_bezpath(&n).unwrap(), n.appearance.stroke().unwrap());
    assert!(stroke_pieces(&d, &library(&d)[0], &bp, stroke).is_empty());
    assert!(room_along(&d.symbol_boxes(), &bp, stroke).past() > 5.0);
}

/// An instance is given the room of the brushes in its symbol's art, and more when it scales the
/// strokes in it. The visual box that the exports cull by grows by it.
#[test]
fn an_instance_is_given_the_room_of_the_brushes_in_its_art() {
    let (mut d, n) = reach_scene(calli(0.0, 100.0, 100.0), &line(0.0, 0.0, 200.0, 0.0));
    let own = reach(&d.symbol_boxes(), &n);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(n) });
    let plain = Node::new(NodeId(8), NodeKind::SymbolInstance { symbol: "Nib".into(), xf: Affine::IDENTITY });
    let mut scaled = plain.clone();
    scaled.scale_art_strokes(3.0);
    let boxes = d.symbol_boxes().with_brush_art(instance_reach);
    assert_eq!(instance_reach(&boxes, &plain, "Nib", Affine::IDENTITY, Default::default()), own);
    let room = instance_reach(&boxes, &scaled, "Nib", Affine::IDENTITY, Default::default());
    assert!((150.0..200.0).contains(&room), "the 100 pt nib at 3 times its size: {room}");
    let grown = plain.visual_bounds_with(&boxes).unwrap();
    assert!(grown.y0 <= -own && grown.y1 >= own, "{grown:?}");
}

/// An instance that stretches its symbol's art keeps the weight of the strokes in it, but lengthens
/// the paths, which art scaled in proportion widens with, and can sharpen their corners, where
/// automatic corner tiles run farther. The room for it holds the art of the path as it is placed.
#[test]
fn an_instance_is_given_the_room_of_the_paths_it_stretches() {
    let mut corners = auto_corner_brush(Some(CornerSource::AutoSliced), Some(CornerSource::AutoSliced));
    let BrushKind::Pattern(p) = &mut corners.kind else { panic!("pattern brush") };
    p.side = rect_art(10.0, 40.0);
    let mut turn = line(0.0, 100.0, 100.0, 0.0);
    turn.line_to((200.0, 100.0));
    let proportional = art_brush(rect_art(10.0, 4.0), ArtScale::Proportional);
    let cases = [("longer", proportional, line(0.0, 0.0, 200.0, 0.0), (4.0, 1.0)), ("sharper", corners, turn, (0.1, 1.0))];
    for (what, brush, bp, (x, y)) in cases {
        let (mut d, n) = reach_scene(brush, &bp);
        let xf = Affine::scale_non_uniform(x, y);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Path".into(), art: Arc::new(n.clone()) });
        let instance = |xf| Node::new(NodeId(8), NodeKind::SymbolInstance { symbol: "Path".into(), xf });
        let boxes = d.symbol_boxes();
        let placed = d.place_symbol_art("Path", &n, xf).unwrap();
        let (painted, room) = (painted_past(&d, &placed), instance_reach(&boxes, &instance(xf), "Path", xf, Default::default()));
        assert!(room >= painted, "{what}: {room} pt of room, {painted} pt painted");
        let plain = instance_reach(&boxes, &instance(Affine::IDENTITY), "Path", Affine::IDENTITY, Default::default());
        assert_eq!(plain, reach(&boxes, &n), "{what}: placed as it is");
        assert!(room > plain, "{what}: {room} pt of room, {plain} pt placed as it is");
    }
}

/// An instance that paints a brushed stroke its symbol's art leaves unpainted is given the room of
/// that stroke's brush.
#[test]
fn an_instance_that_paints_a_brushed_stroke_is_given_its_room() {
    let (mut d, mut n) = reach_scene(calli(0.0, 100.0, 100.0), &line(0.0, 0.0, 200.0, 0.0));
    let own = reach(&d.symbol_boxes(), &n);
    n.appearance.stroke_mut().unwrap().paint = Paint::None;
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Nib".into(), art: Arc::new(Node::group(NodeId(9), vec![Arc::new(n)])) });
    let mut painted = Node::new(NodeId(8), NodeKind::SymbolInstance { symbol: "Nib".into(), xf: Affine::IDENTITY });
    painted.extras_mut().symbol_overrides =
        vec![vectorcraft_doc::SymbolOverride { path: vec![0], stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
    assert_eq!(instance_reach(&d.symbol_boxes(), &painted, "Nib", Affine::IDENTITY, Default::default()), own);
}

#[test]
fn rebased_scatter_uses_the_source_path_at_a_seed_rounding_boundary() {
    let d = Document::new(100.0, 100.0);
    let origin = Vec2::new(-100_000.0, 0.0);
    let x = (1.0_f64 / 128.0).next_down();
    let source = line(x, 5.0, 90.0, 5.0);
    let local = Affine::translate(-origin) * source.clone();
    let stroke = stroke(4.0);
    let mut brush = scatter_brush(100.0);
    let BrushKind::Scatter(scatter) = &mut brush.kind else { panic!("scatter brush") };
    scatter.scatter = (15.0, 100.0);
    let original = stroke_pieces(&d, &brush, &source, &stroke);
    let (rebased, _) = drawing_pieces_with_source(&d, &brush, &local, &stroke, None, origin, Some(&source));
    assert!(!original.is_empty());
    assert_eq!(original.len(), rebased.len());
    for (original, rebased) in original.iter().zip(&rebased) {
        let expected = original.geometric_bounds().unwrap().center() - origin;
        assert!(rebased.geometric_bounds().unwrap().center().distance(expected) < 1e-7, "each stamp keeps its random offset");
    }
}

/// Random values and a proportional brush's length come from the path in its placed file: a file that
/// was moved, turned and enlarged shows the art it has in the file, transformed.
#[test]
fn the_art_of_a_placed_files_brush_is_made_in_the_file_and_then_placed() {
    let doc = Document::new(100.0, 100.0);
    let mut scatter = scatter_brush(150.0);
    let BrushKind::Scatter(s) = &mut scatter.kind else { panic!("scatter brush") };
    s.scatter = (-100.0, 100.0);
    // The random values start from the coordinates in steps of 1/64 pt, and this one is between two.
    let source = line(1.0 / 128.0, 5.0, 203.0, 5.0);
    let placed = Affine::translate((40.0, 1.0 / 97.0)) * craft_geom::rotate_deg(90.0) * Affine::scale(2.0);
    // The placement scales the stroke's weight with the art.
    let moved = StrokeLayer { brush_placement: Some("a file".into()), brush_space: Some(Box::new(placed)), ..stroke(2.0) };
    for (brush, copies) in [(scatter, 14), (art_brush(rect_art(100.0, 4.0), ArtScale::Proportional), 1)] {
        let own = stroke_pieces(&doc, &brush, &source, &stroke(1.0));
        let shown = stroke_pieces(&doc, &brush, &(placed * &source), &moved);
        assert!(own.len().abs_diff(copies) <= 1, "{}: {} pieces", brush.name, own.len());
        assert_eq!(shown.len(), own.len(), "{}", brush.name);
        for (own, shown) in own.iter().zip(&shown) {
            let want = placed.transform_rect_bbox(own.geometric_bounds().unwrap());
            let got = shown.geometric_bounds().unwrap();
            assert!(near(got.x0, want.x0, 1e-6) && near(got.y0, want.y0, 1e-6), "{}: {got:?}, not {want:?}", brush.name);
            assert!(near(got.x1, want.x1, 1e-6) && near(got.y1, want.y1, 1e-6), "{}: {got:?}, not {want:?}", brush.name);
        }
    }
}

#[test]
fn the_effects_of_a_placed_files_brush_apply_where_it_is_placed() {
    let doc = Document::new(100.0, 100.0);
    let brush = art_brush(rect_art(10.0, 4.0), ArtScale::Stretch);
    let path = line(0.0, 20.0, 80.0, 20.0);
    let moved = StrokeLayer { brush_placement: Some("a file".into()), brush_space: Some(Box::new(Affine::scale(2.0))), ..stroke(2.0) };
    let original = stroke_pieces(&doc, &brush, &path, &moved);
    let offset = Vec2::new(0.0, 10.0);
    let effects = |mut pieces: Vec<Node>| {
        assert_eq!(bounds(&pieces), bounds(&original));
        for piece in &mut pieces {
            piece.transform(Affine::translate(offset), false);
        }
        pieces
    };
    let mut used = 0;
    let mut budget = BrushSymbolBudget::new(&mut used, vectorcraft_doc::MAX_SYMBOL_NODES);
    budget.effects = Some(&effects);
    let (baked, _) = drawing_pieces_with_budget(&doc, &brush, &path, &moved, None, (Vec2::ZERO, None), &mut budget);
    let (got, want) = (bounds(&baked), bounds(&original) + offset);
    assert!(got.center().distance(want.center()) < 1e-6, "{got:?}, expected {want:?}");
    assert!(near(got.width(), want.width(), 1e-6) && near(got.height(), want.height(), 1e-6), "{got:?}, expected {want:?}");
}

/// Whether a Scatter brush places a copy, and how far random values reach, are those of the path in its
/// placed file: a stretch along the path does not make room for a copy, and it takes the art farther.
#[test]
fn a_placed_files_scatter_copies_and_random_reach_are_those_of_its_file() {
    let moved = |placed: Affine| {
        let weight = placed.determinant().abs().sqrt();
        StrokeLayer { brush_placement: Some("a file".into()), brush_space: Some(Box::new(placed)), ..stroke(weight) }
    };
    let [longer, shorter] = [4.0, 0.25].map(|along| Affine::scale_non_uniform(along, 1.0));

    let mut sparse = scatter_brush(10_000.0);
    let BrushKind::Scatter(s) = &mut sparse.kind else { panic!("scatter brush") };
    s.modes = Some([Variation::Fixed; 4]);
    let width = scatter_art_width(s).unwrap();
    let first_copy = 50.0 * width;
    for (length, placed, fits) in [(0.9 * first_copy, longer, false), (1.1 * first_copy, shorter, true)] {
        let path = line(0.0, 0.0, length, 0.0);
        assert_eq!(scatter_places_copy(&sparse, width, &path, &stroke(1.0)), fits, "in the file");
        assert_eq!(scatter_places_copy(&sparse, width, &(placed * &path), &moved(placed)), fits, "placed");
    }

    // Half of the largest nib, 14 pt across, four times as far.
    let varied = Calligraphic { size: 10.0, variation: [0.0, 0.0, 4.0], ..Default::default() };
    let varied = Brush { name: "Varied".into(), kind: BrushKind::Calligraphic(varied) };
    let reach = |path: &BezPath, stroke: &StrokeLayer| random_reach(&varied, path, stroke, Node::visual_bounds).unwrap();
    let path = line(0.0, 0.0, 100.0, 0.0);
    assert!(near(reach(&path, &stroke(1.0)), 7.0, 1e-9));
    assert!(near(reach(&(longer * &path), &moved(longer)), 28.0, 1e-6));
}

/// [`draw_count`] never counts fewer anchors than a Calligraphic brush draws, and says so before
/// drawing: a nib that follows the pen samples each subpath many times over, and a nib far larger than
/// the loops of a path flattens them to a few sharp corners, each with many directions fanned in.
#[test]
fn a_calligraphic_stroke_is_counted_before_it_is_drawn() {
    let doc = Document::new(100.0, 100.0);
    let mut zigzag = BezPath::new();
    zigzag.move_to((0.0, 0.0));
    for i in 1..40 {
        zigzag.line_to((10.0 * f64::from(i), f64::from(i % 2) * 300.0));
    }
    zigzag.curve_to((900.0, 0.0), (0.0, 900.0), (900.0, 900.0));
    let mut many = BezPath::new();
    for i in 0..30 {
        many.move_to((0.0, 10.0 * f64::from(i)));
        many.line_to((400.0, 10.0 * f64::from(i)));
    }
    let mut loops = BezPath::new();
    loops.move_to((0.0, 0.0));
    for _ in 0..40 {
        loops.curve_to((1.0, 1.0), (-1.0, 1.0), (0.0, 0.0));
    }
    let mut pen = calli(30.0, 40.0, 6.0);
    let BrushKind::Calligraphic(c) = &mut pen.kind else { panic!("calligraphic") };
    (c.modes, c.variation) = (Some([Variation::Fixed, Variation::Fixed, Variation::Pressure]), [0.0, 0.0, 3.0]);
    // A nib that takes its size from a width profile is sampled as often, and at the profile's points.
    let mut uneven = stroke(1.0);
    let points = vec![(0.0, 0.2, 0.2), (0.4, 2.0, 1.0), (0.4, 0.5, 0.5), (1.0, 1.0, 1.0)];
    uneven.set_width_profile(Some(vectorcraft_doc::WidthProfile { points }));
    for brush in [calli(30.0, 40.0, 6.0), calli(0.0, 100.0, 20.0), pen.clone()] {
        for (bp, st) in [&zigzag, &many, &loops].into_iter().flat_map(|bp| [(bp, stroke(1.0)), (bp, uneven.clone())]) {
            let drawn: usize = stroke_pieces(&doc, &brush, bp, &st)
                .iter()
                .flat_map(|n| n.path_data().into_iter().flat_map(|p| p.subpaths.iter().map(|s| s.anchors.len())))
                .sum();
            assert!(drawn > 100, "{drawn}");
            assert!(draw_count(&brush, bp, &st, drawn - 1).is_err(), "{drawn}");
        }
    }
    // Each line counts for over 2,000 samples, so the start of the fifth ends the counting: it went
    // through nine of the path's segments.
    assert_eq!(draw_count(&calli(30.0, 40.0, 6.0), &many, &uneven, 10_000), Err(CountStopped { used: 9 }));
    // A curve that turns gently has no corners between its ends: it counts for its points alone.
    let mut waves = BezPath::new();
    waves.move_to((0.0, 0.0));
    for i in 0..40 {
        let x = 100.0 * f64::from(i);
        waves.curve_to((x + 30.0, 5.0), (x + 70.0, 5.0), (x + 100.0, 0.0));
    }
    let mut points = 0;
    craft_geom::flatten(waves.iter(), 0.02, |_| points += 1);
    let counted = draw_count(&calli(0.0, 100.0, 1.0), &waves, &stroke(1.0), 2 * points + 41 * 40).unwrap();
    // One less stops at the last curve, and every point flattened by then was work.
    let stopped = draw_count(&calli(0.0, 100.0, 1.0), &waves, &stroke(1.0), counted - 1).unwrap_err();
    assert!(stopped.used > points && stopped.used < counted, "{stopped:?}, {points} points, {counted} counted");
    assert!(draw_count(&calli(30.0, 40.0, 6.0), &many, &stroke(1.0), 10_000).is_ok());
    assert_eq!(draw_count(&pen, &many, &stroke(1.0), 10_000), Err(CountStopped { used: 9 }));
    assert!(draw_count(&pen, &many, &stroke(1.0), 100_000).is_ok());
}

#[test]
fn an_art_brush_uses_its_first_width_with_an_active_profile_and_its_midpoint_without_one() {
    let mut art = ArtBrush { width: 50.0, width_mode: Some(Variation::Pressure), width_max: Some(200.0), ..Default::default() };
    let mut st = stroke(1.0);
    assert_eq!(art.unrecorded_width(&st), 125.0);
    st.profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.5, 1.5), (1.0, 1.5, 1.5)] });
    st.brush_uses_width_profile = false;
    assert_eq!(art.unrecorded_width(&st), 125.0);
    st.brush_uses_width_profile = true;
    assert_eq!(art.unrecorded_width(&st), 50.0);
    art.width_mode = None;
    st.profile = None;
    assert_eq!(art.unrecorded_width(&st), 50.0);
}

/// A pen recording changes the width of an Art brush whose width follows what it records, unless it is
/// half way or the two widths are the same.
#[test]
fn a_recording_half_way_leaves_the_art_as_wide_as_it_is() {
    let level = |v: f64| Some(vectorcraft_doc::PressureProfile { points: vec![(0.0, 0.5), (1.0, v)] });
    let recorded = |v: f64| StrokeLayer { pressure: level(v), ..stroke(1.0) };
    let art = |mode, max| ArtBrush { width: 50.0, width_mode: mode, width_max: Some(max), ..Default::default() };
    let pressed = art(Some(Variation::Pressure), 200.0);
    assert!(pressed.moved_by_recording(&recorded(0.9)));
    assert!(!pressed.moved_by_recording(&recorded(0.5)));
    assert!(!pressed.moved_by_recording(&stroke(1.0)), "without a recording");
    // Heavier strokes may be the narrower ones.
    assert!(art(Some(Variation::Pressure), 10.0).moved_by_recording(&recorded(0.1)));
    assert!(!art(Some(Variation::Pressure), 50.0).moved_by_recording(&recorded(0.9)), "one width");
    assert!(!art(Some(Variation::Tilt), 200.0).moved_by_recording(&recorded(0.9)), "another channel");
    assert!(!art(None, 200.0).moved_by_recording(&recorded(0.9)), "a fixed width");
    let profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
    for follows in [true, false] {
        let profiled = StrokeLayer { profile: profile.clone(), brush_uses_width_profile: follows, ..recorded(0.9) };
        assert_eq!(pressed.moved_by_recording(&profiled), !follows, "the brush follows the profile: {follows}");
    }
}

/// A pen recording changes the drawn nib when it moves a value that affects the outline.
#[test]
fn a_recording_half_way_leaves_the_nib_as_it_is() {
    use vectorcraft_doc::{AngleProfile, PressureProfile};
    let nib = |mode, by| Calligraphic { variation: [0.0, 0.0, by], modes: Some([Variation::Fixed, Variation::Fixed, mode]), ..Default::default() };
    let level = |v: f64| Some(PressureProfile { points: vec![(0.0, 0.5), (0.5, v), (1.0, 0.5)] });
    let turned = |v: f64| Some(AngleProfile { points: vec![(0.0, 0.0), (1.0, v)] });
    let recorded = |v: f64, angle: f64| StrokeLayer {
        pressure: level(v),
        tilt: level(v),
        wheel: level(v),
        bearing: turned(angle),
        rotation: turned(angle),
        ..stroke(1.0)
    };
    let follows = [Variation::Pressure, Variation::Tilt, Variation::StylusWheel, Variation::Bearing, Variation::Rotation];
    for mode in follows {
        assert!(nib(mode, 2.0).moved_by_recording(&recorded(0.9, 30.0)), "{mode:?}");
        // A whole turn between two samples passes every angle.
        assert_eq!(nib(mode, 2.0).moved_by_recording(&recorded(0.5, 360.0)), matches!(mode, Variation::Bearing | Variation::Rotation), "{mode:?}");
        assert!(!nib(mode, 2.0).moved_by_recording(&recorded(0.5, 0.0)), "{mode:?}");
        assert!(!nib(mode, 0.0).moved_by_recording(&recorded(0.9, 30.0)), "{mode:?} without a variation");
        assert!(!nib(mode, 2.0).moved_by_recording(&stroke(1.0)), "{mode:?} without a recording");
    }
    for mode in [Variation::Fixed, Variation::Random] {
        assert!(!nib(mode, 2.0).moved_by_recording(&recorded(0.9, 30.0)), "{mode:?}");
    }
    // A round nib gets no rounder with more pressure, and is flatter with less.
    let round = |mode| Calligraphic { variation: [0.0, 20.0, 0.0], modes: Some([Variation::Fixed, mode, Variation::Fixed]), ..Default::default() };
    assert_eq!([0.9, 0.1].map(|v| round(Variation::Pressure).moved_by_recording(&recorded(v, 0.0))), [false, true]);
    // The tilt is recorded the other way round: 1 is flat, which takes the variation off.
    assert_eq!([0.9, 0.1].map(|v| round(Variation::Tilt).moved_by_recording(&recorded(v, 0.0))), [true, false]);
    // At the wrap, the angle normalizes to +180°. A full turn visits both sides.
    for (start, end, changes) in [(0.0, 180.0, false), (-360.0, -180.0, false), (0.0, -180.0, true), (0.0, 190.0, true), (0.0, 360.0, true)] {
        let rotation = Some(AngleProfile { points: vec![(0.0, start), (1.0, end)] });
        let rotated = StrokeLayer { rotation, ..stroke(1.0) };
        assert_eq!(round(Variation::Rotation).moved_by_recording(&rotated), changes, "{start}° to {end}°");
    }
    let mut turning =
        Calligraphic { variation: [20.0, 0.0, 0.0], modes: Some([Variation::Rotation, Variation::Fixed, Variation::Fixed]), ..Default::default() };
    let angled = recorded(0.9, 30.0);
    assert!(!turning.moved_by_recording(&angled));
    turning.roundness = 80.0;
    assert!(turning.moved_by_recording(&angled));
    turning.roundness = 100.0;
    turning.modes = Some([Variation::Rotation, Variation::Random, Variation::Fixed]);
    assert!(!turning.moved_by_recording(&angled));
    turning.variation[1] = 20.0;
    assert!(turning.moved_by_recording(&angled));
    turning.modes = Some([Variation::Rotation, Variation::Pressure, Variation::Fixed]);
    assert!(!turning.moved_by_recording(&angled));
    // Each value follows its own samples.
    let pressed = StrokeLayer { pressure: level(0.9), ..stroke(1.0) };
    assert!(!nib(Variation::Tilt, 2.0).moved_by_recording(&pressed));
}

/// [`draw_count`] never counts fewer points than bending an Art brush's art along a path works out,
/// and works none out itself: a long path takes thousands of steps for each long edge of the art,
/// however few anchors the art, the path and the drawn pieces have.
#[test]
fn an_art_brush_stroke_is_counted_by_the_steps_it_takes() {
    let doc = Document::new(100.0, 100.0);
    let oval =
        Node::path(NodeId(0), shapes::ellipse(Rect::new(0.0, 0.0, 30.0, 10.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let long = line(0.0, 0.0, 100_000.0, 0.0);
    let mut curve = BezPath::new();
    curve.move_to((0.0, 0.0));
    curve.curve_to((900.0, 0.0), (0.0, 900.0), (900.0, 900.0));
    let mut corners = BezPath::new();
    for i in 0..20 {
        let y = 50.0 * f64::from(i);
        corners.move_to((0.0, y));
        corners.line_to((200.0, y));
        corners.line_to((200.0, y + 300.0));
        corners.close_path();
    }
    let mut uneven = stroke(2.0);
    let points = (0..=40).map(|i| (f64::from(i) / 40.0, 1.0 + f64::from(i % 3), 2.0)).collect();
    uneven.set_width_profile(Some(vectorcraft_doc::WidthProfile { points }));
    let mut overlapping = art_brush(oval.clone(), ArtScale::Stretch);
    let BrushKind::Art(a) = &mut overlapping.kind else { panic!("art") };
    a.overlap = true;
    // Beside a block, 40 subpaths that are the same point, filled and stroked with butt caps, as a path
    // or as one of a compound path's: they draw nothing.
    let point = |own: Option<vectorcraft_doc::WidthProfile>, subpaths: usize| {
        let sub = craft_geom::SubPath::polyline(&[Point::new(3.0, 1.0), Point::new(3.0, 1.0)], false);
        let path = craft_geom::PathData::new(vec![sub; subpaths]);
        let black = || Paint::solid(Color::BLACK);
        let mut n = Node::path(NodeId(0), path, Appearance::basic(black(), black(), 1.0));
        n.appearance.stroke_mut().unwrap().profile = own;
        n
    };
    let own = vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.3, 3.0, 1.0), (1.0, 0.5, 0.5)] };
    let beside = |n: Node| art_brush(Node::group(NodeId(0), vec![Arc::new(rect_art(10.0, 4.0)), Arc::new(n)]), ArtScale::Stretch);
    let mut compound = point(Some(own.clone()), 40);
    compound.kind = NodeKind::Compound { children: vec![Arc::new(point(None, 40)), Arc::new(point(None, 1))], rule: Default::default() };
    let brushes = [
        art_brush(rect_art(10.0, 4.0), ArtScale::Stretch),
        art_brush(oval, ArtScale::BetweenGuides { start: 0.2, end: 0.7 }),
        overlapping,
        beside(point(None, 40)),
        beside(point(Some(own), 1)),
        beside(compound),
    ];
    for brush in &brushes {
        for bp in [&long, &curve, &corners] {
            for st in [&stroke(1.0), &uneven] {
                warp::DENSE_POINTS.set(0);
                let count = draw_count(brush, bp, st, usize::MAX).unwrap();
                assert_eq!(warp::DENSE_POINTS.get(), 0);
                let pieces = stroke_pieces(&doc, brush, bp, st);
                let made = warp::DENSE_POINTS.get();
                assert!(!pieces.is_empty());
                if bp != &long || st.profile.is_some() {
                    assert!(made > 100, "{made}");
                }
                assert!(count >= made, "{count} counted, {made} made");
                assert_eq!(draw_count(brush, bp, st, count), Ok(count));
                assert!(draw_count(brush, bp, st, count - 1).is_err_and(|e| e.used > 0));
            }
        }
    }
    // Each of the two long edges of the block takes all the steps a chord may.
    let count = draw_count(&brushes[0], &long, &stroke(1.0), usize::MAX).unwrap();
    assert!(count > 8_000, "{count}");
    // Counting them goes through the block's four segments and the path's line only.
    let stopped = draw_count(&brushes[0], &long, &stroke(1.0), count - 1).unwrap_err();
    assert!((6..100).contains(&stopped.used), "{stopped:?}");
    let subpaths = 100;
    let sub = craft_geom::SubPath::polyline(&[Point::new(3.0, 1.0)], false);
    let path = craft_geom::PathData::new(vec![sub; subpaths]);
    let brush = beside(Node::path(NodeId(0), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
    let count = draw_count(&brush, &long, &stroke(1.0), usize::MAX).unwrap();
    let stopped = draw_count(&brush, &long, &stroke(1.0), count - 1).unwrap_err();
    assert!(stopped.used >= subpaths, "{stopped:?}");
    // A stroke in the art that draws and doesn't bend along the path, for its effect, isn't counted.
    let shadow = || vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true };
    let mut lined = rect_art(10.0, 4.0);
    lined.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
    lined.appearance.stroke_mut().unwrap().effects.push(shadow());
    // The counting went through the path's start and its line, and the one object of the art.
    assert_eq!(draw_count(&art_brush(lined, ArtScale::Stretch), &long, &stroke(1.0), usize::MAX), Err(CountStopped { used: 3 }));
    let mut dot = point(None, 1);
    let st = dot.appearance.stroke_mut().unwrap();
    st.cap = LineCap::Round;
    st.effects.push(shadow());
    assert_eq!(draw_count(&beside(dot), &long, &stroke(1.0), usize::MAX), Err(CountStopped { used: 5 }));
}

/// A path stroked in black at `width`, with `change` made to the stroke.
fn stroked_art(path: &BezPath, width: f64, change: impl FnOnce(&mut StrokeLayer)) -> Node {
    let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), width);
    let mut n = Node::path(NodeId(0), craft_geom::PathData::from_bezpath(path), look);
    change(n.appearance.stroke_mut().unwrap());
    n
}

/// Is `p` in a fill of `pieces`?
fn in_a_fill(pieces: &[Node], p: Point) -> bool {
    let mut inside = false;
    for piece in pieces {
        piece.walk(&mut |n| {
            let filled = n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if !f.paint.is_none()));
            inside |= filled && n.path_data().is_some_and(|path| kurbo::Shape::contains(&path.to_bezpath(), p));
        });
    }
    inside
}

/// The outlines of an Art brush's strokes count too, at every size the art is drawn at, and art with a
/// stroke that doesn't bend along the path, or with too many dashes to outline, isn't counted.
#[test]
fn an_art_brushs_outlined_strokes_are_counted_by_the_steps_they_take() {
    let doc = Document::new(100.0, 100.0);
    let mut bends = BezPath::new();
    bends.move_to((0.0, 0.0));
    bends.curve_to((900.0, 0.0), (0.0, 900.0), (900.0, 900.0));
    bends.extend(line(0.0, 50.0, 30.0, 50.0));
    let mut uneven = stroke(2.0);
    uneven.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 0.5, 0.5), (1.0, 2.0, 1.0)] }));
    let beam = line(0.0, 0.0, 10.0, 0.0);
    let dashed = |on: f64| {
        let dash = vectorcraft_doc::Dash { pattern: vec![on, on], offset: 0.0, align_corners: false };
        move |s: &mut StrokeLayer| s.dash = Some(dash)
    };
    let dot = stroked_art(&line(3.0, 0.0, 3.0, 0.0), 1.0, |s| s.cap = LineCap::Round);
    let mut lined = rect_art(10.0, 4.0);
    lined.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0).into();
    let brushes = [
        ("a rectangle", art_brush(lined, ArtScale::Stretch)),
        ("round caps", art_brush(stroked_art(&beam, 2.0, |s| s.cap = LineCap::Round), ArtScale::Stretch)),
        ("dashes", art_brush(stroked_art(&beam, 2.0, dashed(1.0)), ArtScale::BetweenGuides { start: 0.2, end: 0.7 })),
        ("a dot", art_brush(Node::group(NodeId(0), vec![Arc::new(rect_art(10.0, 4.0)), Arc::new(dot)]), ArtScale::Stretch)),
    ];
    for (name, brush) in &brushes {
        for st in [&stroke(1.0), &uneven] {
            warp::DENSE_POINTS.set(0);
            let count = draw_count(brush, &bends, st, usize::MAX).unwrap();
            assert_eq!(warp::DENSE_POINTS.get(), 0, "{name}");
            let pieces = stroke_pieces(&doc, brush, &bends, st);
            let made = warp::DENSE_POINTS.get();
            assert!(!pieces.is_empty() && kept_strokes(&pieces).is_empty(), "{name}: {pieces:#?}");
            assert!(made > 100 && count >= made, "{name}: {count} counted, {made} made");
            assert_eq!(draw_count(brush, &bends, st, count), Ok(count), "{name}");
            assert!(draw_count(brush, &bends, st, count - 1).is_err_and(|e| e.used > 0), "{name}");
        }
    }
    let effect = |s: &mut StrokeLayer| s.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
    for (name, art) in [("an effect", stroked_art(&beam, 2.0, effect)), ("fine dashes", stroked_art(&beam, 2.0, dashed(0.0005)))] {
        assert!(!strokes_bend(&art), "{name}");
        let brush = art_brush(art, ArtScale::Stretch);
        assert!(draw_count(&brush, &bends, &stroke(1.0), usize::MAX).is_err(), "{name}");
        assert!(!kept_strokes(&stroke_pieces(&doc, &brush, &bends, &stroke(1.0))).is_empty(), "{name}");
    }
}

/// Round-cap dots on one-anchor subpaths count toward the Art brush outline limit.
#[test]
fn round_cap_dots_count_toward_the_art_brush_outline_limit() {
    let mut dots = BezPath::new();
    for x in 0..10_001u16 {
        dots.move_to((f64::from(x), 0.0));
        dots.close_path();
    }
    let art = stroked_art(&dots, 1.0, |s| s.cap = LineCap::Round);
    assert_eq!(art.path_data().unwrap().subpaths.len(), 10_001);
    assert!(!strokes_bend(&art));
}

/// A stroke that paints nothing, as it is hidden or has no width, leaves the stroke beside it to
/// stretch with the art, also when it has an effect.
#[test]
fn a_stroke_that_paints_nothing_leaves_the_others_to_stretch() {
    let doc = Document::new(100.0, 100.0);
    let shadow = || vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true };
    let cases = [("hidden", false, 1.0), ("no width", true, 0.0)];
    for (name, visible, width) in cases {
        let mut art = stroked_art(&line(0.0, 0.0, 10.0, 0.0), 2.0, |_| {});
        let mut idle = art.appearance.stroke().unwrap().clone();
        (idle.visible, idle.width) = (visible, width);
        idle.effects.push(shadow());
        art.appearance.items.push(AppearanceItem::Stroke(idle));
        assert!(warp::strokes_bend(&art), "{name}");
        // The art is drawn ten times as long as it is and as wide, with its 2 pt stroke as a fill.
        let pieces = stroke_pieces(&doc, &art_brush(art, ArtScale::Stretch), &line(0.0, 0.0, 100.0, 0.0), &stroke(1.0));
        assert!(in_a_fill(&pieces, Point::new(50.0, 0.4)), "{name}: {pieces:#?}");
    }
}

/// Undashed subpaths each count the width profile toward the Art brush outline limit. Strokes past the
/// limit stay strokes, except under an uneven width profile of the brush stroke.
#[test]
fn undashed_subpaths_each_count_the_width_profile() {
    let mut path = BezPath::new();
    for y in 0..128u16 {
        path.move_to((0.0, 2.0 * f64::from(y)));
        path.line_to((1.0, 2.0 * f64::from(y)));
    }
    let points = (0..128).map(|i| (f64::from(i) / 127.0, 1.0, 0.5 + f64::from(i) / 127.0)).collect();
    let mut art = stroked_art(&path, 1.0, |s| s.set_width_profile(Some(vectorcraft_doc::WidthProfile { points })));
    assert!(!warp::strokes_bend(&art));
    let mut uneven = stroke(1.0);
    uneven.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 0.5, 0.5), (1.0, 2.0, 2.0)] }));
    let brush = art_brush(art.clone(), ArtScale::Stretch);
    for (name, st, kept) in [("no profile", stroke(1.0), 1), ("an uneven profile", uneven, 0)] {
        let pieces = stroke_pieces(&Document::new(100.0, 100.0), &brush, &line(0.0, 0.0, 100.0, 0.0), &st);
        assert!(!pieces.is_empty(), "{name}");
        assert_eq!(kept_strokes(&pieces).len(), kept, "{name}");
    }
    art.appearance.stroke_mut().unwrap().set_width_profile(None);
    assert!(warp::strokes_bend(&art));
}

/// The dashes and the sides of a stroke in an Art brush's art are as much longer along the path as the
/// art is, and as much wider across it. The part past the art's ends, as a cap, keeps the proportions
/// of the width.
#[test]
fn a_stroke_in_an_art_brush_stretches_with_its_art() {
    use vectorcraft_doc::{Dash, LineJoin};
    let doc = Document::new(100.0, 100.0);
    let beam = line(0.0, 0.0, 10.0, 0.0);
    let straight = line(0.0, 0.0, 200.0, 0.0);
    // Art 10 long goes on 200, 20 times as long, and is drawn at 3 times its width.
    let draw = |art: Node| stroke_pieces(&doc, &art_brush(art, ArtScale::Stretch), &straight, &stroke(3.0));
    let hits = |pieces: &[Node], points: &[(f64, f64)]| points.iter().map(|&p| in_a_fill(pieces, p.into())).collect::<Vec<_>>();

    warp::DENSE_POINTS.set(0);
    let out = draw(stroked_art(&beam, 2.0, |s| s.dash = Some(Dash { pattern: vec![2.0, 3.0], offset: 0.0, align_corners: false })));
    assert_eq!(warp::DENSE_POINTS.get(), 0);
    let b = bounds(&out);
    assert!(near(b.x0, 0.0, 0.01) && near(b.x1, 140.0, 0.01) && near(b.height(), 6.0, 0.01), "{b:?}");
    assert_eq!(hits(&out, &[(1.0, 2.9), (39.0, -2.9), (41.0, 0.0), (99.0, 0.0), (101.0, 0.0), (139.0, 0.0)]), [true, true, false, false, true, true]);

    // A cap one unit long is 3 long past the path's end, and 3 to each side of it.
    for (cap, past, corner) in [(LineCap::Butt, 0.0, false), (LineCap::Round, 3.0, false), (LineCap::Square, 3.0, true)] {
        let out = draw(stroked_art(&beam, 2.0, |s| s.cap = cap));
        let b = bounds(&out);
        assert!(near(b.x0, -past, 0.02) && near(b.x1, 200.0 + past, 0.02) && near(b.height(), 6.0, 0.02), "{cap:?}: {b:?}");
        assert_eq!(hits(&out, &[(100.0, 2.9), (202.8, 2.8)]), [true, corner], "{cap:?}");
    }

    // The stroke's upright halfway along is one unit to each side: 20 along the path. Its corners
    // are 1 by 1 at the join, 20 long and 3 high.
    let mut step = line(0.0, 0.0, 5.0, 0.0);
    step.line_to((5.0, 10.0));
    step.line_to((10.0, 10.0));
    for (join, corner) in [(LineJoin::Miter, true), (LineJoin::Bevel, false)] {
        let out = draw(stroked_art(&step, 2.0, |s| s.join = join));
        // The art is 10 high, so its middle is on the path and the upright spans y -15 to 15.
        assert_eq!(hits(&out, &[(81.0, 0.0), (119.0, 0.0), (79.0, 0.0), (121.0, 0.0)]), [true, true, false, false], "{join:?}");
        assert_eq!(hits(&out, &[(118.0, -17.5)]), [corner], "{join:?}");
    }
}

/// With Overlap on, a square cap at a corner takes the width on its own side of a profile or pressure step.
#[test]
fn an_art_stroke_cap_uses_its_own_side_of_a_width_step() {
    let beam = stroked_art(&line(0.0, 0.0, 10.0, 0.0), 2.0, |s| s.cap = LineCap::Square);
    let mut brush = art_brush(beam, ArtScale::Stretch);
    let BrushKind::Art(a) = &mut brush.kind else { panic!("an Art brush") };
    a.overlap = true;
    (a.width_mode, a.width_max) = (Some(Variation::Pressure), Some(400.0));
    let mut corner = line(0.0, 0.0, 50.0, 0.0);
    corner.line_to((50.0, 50.0));
    let profile = following(stroke(1.0), &[(0.0, 0.5, 0.5), (0.5, 0.5, 0.5), (0.5, 2.0, 2.0), (1.0, 2.0, 2.0)]);
    let pressure = StrokeLayer {
        pressure: Some(vectorcraft_doc::PressureProfile { points: vec![(0.0, 0.0), (0.5, 0.0), (0.5, 1.0), (1.0, 1.0)] }),
        ..stroke(0.5)
    };
    let doc = Document::new(100.0, 100.0);
    for (name, width) in [("profile", profile), ("pressure", pressure)] {
        let pieces = stroke_pieces(&doc, &brush, &corner, &width);
        let [first, second] = pieces.as_slice() else { panic!("{name}: one copy on each side of the corner") };
        let first = std::slice::from_ref(first);
        let second = std::slice::from_ref(second);
        assert!(in_a_fill(first, Point::new(50.4, 0.4)), "{name}");
        assert!(!in_a_fill(first, Point::new(50.6, 0.0)), "{name}");
        assert!(in_a_fill(second, Point::new(51.5, 0.0)), "{name}");
        assert!(in_a_fill(second, Point::new(51.5, -1.5)), "{name}");
        assert!(!in_a_fill(second, Point::new(50.0, -2.1)), "{name}");
    }
}

/// A short Overlap run ends at the width on its own side of a moved profile seam.
#[test]
fn a_short_art_run_uses_the_width_before_a_moved_profile_seam() {
    let beam = stroked_art(&line(0.0, 0.0, 10.0, 0.0), 2.0, |s| s.cap = LineCap::Square);
    let mut brush = art_brush(beam, ArtScale::Stretch);
    let BrushKind::Art(a) = &mut brush.kind else { panic!("an Art brush") };
    a.overlap = true;
    let mut track = line(0.0, 0.0, 0.1, 0.0);
    track.line_to((0.1, 100.0));
    track.line_to((0.0, 100.0));
    track.close_path();
    let mut width = following(stroke(1.0), &[(0.0, 2.0, 2.0), (0.5, 0.5, 0.5), (1.0, 0.5, 0.5)]);
    width.profile_start = 0.1 / 200.2;
    let pieces = stroke_pieces(&Document::new(100.0, 100.0), &brush, &track, &width);
    let [first, _, _, _] = pieces.as_slice() else { panic!("one copy per side") };
    let first = std::slice::from_ref(first);
    assert!(in_a_fill(first, Point::new(0.4, 0.0)));
    assert!(!in_a_fill(first, Point::new(1.0, 0.0)));
}

/// A stroke in an Art brush's art bends along a curve as a fill of the same shape does, and Expand
/// gives the pieces that are drawn.
#[test]
fn a_stroke_in_an_art_brush_bends_as_a_fill_does() {
    let mut doc = Document::new(100.0, 100.0);
    let mut arch = BezPath::new();
    arch.move_to((0.0, 100.0));
    arch.curve_to((0.0, 45.0), (45.0, 0.0), (100.0, 0.0));
    let framed = |n: Node| {
        // Both have the same bounds.
        let mut frame = rect_art(10.0, 4.0);
        frame.appearance = Appearance::default().into();
        art_brush(Node::group(NodeId(0), vec![Arc::new(frame), Arc::new(n)]), ArtScale::Stretch)
    };
    let beam = framed(stroked_art(&line(2.0, 1.0, 8.0, 1.0), 1.0, |_| {}));
    let bar = shapes::rectangle(Rect::new(2.0, 0.5, 8.0, 1.5));
    let bar = framed(Node::path(NodeId(0), bar, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
    let weight = stroke(4.0);
    let (drawn, filled) = (stroke_pieces(&doc, &beam, &arch, &weight), stroke_pieces(&doc, &bar, &arch, &weight));
    assert!(kept_strokes(&drawn).is_empty(), "{drawn:#?}");
    let painted = |pieces: &[Node]| {
        let mut boxes: Vec<Rect> = vec![];
        pieces.iter().for_each(|p| {
            p.walk(&mut |n| {
                if n.appearance.fill().is_some_and(|f| !f.paint.is_none()) {
                    boxes.extend(n.geometric_bounds());
                }
            });
        });
        boxes
    };
    let (got, want) = (painted(&drawn), painted(&filled));
    let ([got], [want]) = (got.as_slice(), want.as_slice()) else { panic!("one shape each: {got:?}, {want:?}") };
    let alike = |a: Rect, b: Rect| near(a.x0, b.x0, 0.2) && near(a.y0, b.y0, 0.2) && near(a.x1, b.x1, 0.2) && near(a.y1, b.y1, 0.2);
    assert!(alike(*got, *want), "{got:?} {want:?}");
    let mut same = 0;
    for i in 0..40 {
        for j in 0..40 {
            // Off the edges, where the two are alike to within the tolerance only.
            let p = Point::new(want.x0 + want.width() * (f64::from(i) + 0.5) / 40.0, want.y0 + want.height() * (f64::from(j) + 0.5) / 40.0);
            same += usize::from(in_a_fill(&drawn, p) == in_a_fill(&filled, p));
        }
    }
    assert!(same >= 1580, "{same} of 1600 points are alike");

    let mut path = Node::path(NodeId(7), craft_geom::PathData::from_bezpath(&arch), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0));
    path.appearance.stroke_mut().unwrap().brush = Some(beam.name.clone());
    store(&mut doc, &[beam]);
    let expanded = expand(&doc, &path).unwrap();
    let children: Vec<Node> = expanded.children().unwrap().iter().map(|c| (**c).clone()).collect();
    assert!(kept_strokes(&children).is_empty(), "{children:#?}");
    let boxes = painted(&children);
    let [expanded] = boxes.as_slice() else { panic!("one shape: {boxes:?}") };
    assert!(alike(*expanded, *got), "{expanded:?} {got:?}");
}

/// Expanded Art brush fills and outlined strokes stay together as one knockout element on straight and curved paths.
#[test]
fn outlined_art_rows_form_one_knockout_element() {
    let mut doc = Document::new(100.0, 100.0);
    let mut art = rect_art(10.0, 4.0);
    art.appearance = Appearance::default_art().into();
    let brush = art_brush(art, ArtScale::Stretch);
    store(&mut doc, std::slice::from_ref(&brush));
    let straight = line(0.0, 0.0, 100.0, 0.0);
    let mut curved = BezPath::new();
    curved.move_to((0.0, 0.0));
    curved.quad_to((50.0, 50.0), (100.0, 0.0));
    for track in [straight, curved] {
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some(brush.name.clone());
        let mut path = Node::path(NodeId(1), craft_geom::PathData::from_bezpath(&track), look);
        path.knockout = vectorcraft_doc::Knockout::On;
        let expanded = expand(&doc, &path).unwrap();
        assert!(expanded.knocks_out(false));
        let elements = Node::knockout_elements(expanded.children().unwrap());
        let [wrapper] = elements.as_slice() else { panic!("one knockout element") };
        assert_eq!(wrapper.children().unwrap().len(), 2);
        assert!(!wrapper.knocks_out(true));
    }
}

/// Where the brush only moves, turns and evenly scales the art, its strokes stay strokes; at a width
/// that isn't in proportion to the length they are outlined.
#[test]
fn a_stroke_in_evenly_scaled_art_stays_a_stroke() {
    let doc = Document::new(100.0, 100.0);
    let art = || stroked_art(&line(0.0, 0.0, 10.0, 0.0), 2.0, |s| s.cap = LineCap::Round);
    let draw = |scale: ArtScale, weight: f64, path: &BezPath| stroke_pieces(&doc, &art_brush(art(), scale), path, &stroke(weight));
    let turned = line(0.0, 0.0, 0.0, 30.0);
    for (name, out) in [("in proportion", draw(ArtScale::Proportional, 1.0, &turned)), ("as wide as long", draw(ArtScale::Stretch, 3.0, &turned))] {
        let kept = kept_strokes(&out);
        let [(_, st)] = kept.as_slice() else { panic!("{name}: {out:#?}") };
        assert!(near(st.width, 6.0, 1e-6), "{name}: {} wide", st.width);
    }
    let mut corner = line(0.0, 0.0, 20.0, 0.0);
    corner.line_to((20.0, 10.0));
    for (name, out) in [("stretched", draw(ArtScale::Stretch, 1.0, &turned)), ("bent", draw(ArtScale::Stretch, 3.0, &corner))] {
        assert!(!out.is_empty() && kept_strokes(&out).is_empty(), "{name}: {out:#?}");
    }
}

/// Even scaling outlines an arrowhead when the minimum weight changes its size.
#[test]
fn evenly_scaled_art_outlines_arrowheads_at_the_minimum_weight() {
    let doc = Document::new(100.0, 100.0);
    for (width, scale, head_pct, outlined) in
        [(0.4, 0.5, 100.0, true), (0.1, 3.0, 100.0, true), (0.1, 1.0, 100.0, false), (0.4, 2.0, 100.0, false), (1.0, 2.0, 10.0, true)]
    {
        let art = stroked_art(&line(0.0, 0.0, 10.0, 0.0), width, |s| {
            s.end_arrow = Some(vectorcraft_doc::Arrowhead::Triangle);
            s.arrow_scale = (10.0, head_pct);
        });
        let track = line(0.0, 0.0, 10.0 * scale, 0.0);
        let pieces = stroke_pieces(&doc, &art_brush(art, ArtScale::Stretch), &track, &stroke(scale));
        assert_eq!(pieces.len(), 1);
        assert_eq!(kept_strokes(&pieces).len(), if outlined { 0 } else { 1 }, "width {width}, scale {scale}, head {head_pct}%");
        if outlined {
            assert!(in_a_fill(&pieces, Point::new(5.0 * scale, 0.0)));
        }
    }
}

/// A straight run that evenly scales the art preserves a one-anchor round-cap dot on either side of an Overlap corner.
#[test]
fn evenly_scaled_art_keeps_a_round_cap_dot() {
    let mut point = BezPath::new();
    point.move_to((3.0, 0.0));
    point.close_path();
    let dot = stroked_art(&point, 2.0, |s| s.cap = LineCap::Round);
    let beam = stroked_art(&line(0.0, 0.0, 10.0, 0.0), 2.0, |_| {});
    let mut brush = art_brush(Node::group(NodeId(0), vec![Arc::new(dot), Arc::new(beam)]), ArtScale::Stretch);
    let doc = Document::new(100.0, 100.0);
    let straight = line(0.0, 0.0, 30.0, 0.0);
    let mut corner = straight.clone();
    corner.line_to((30.0, 30.0));
    let centers = [Point::new(9.0, 0.0), Point::new(30.0, 9.0)];
    for (overlap, track, expected) in [(false, &straight, &centers[..1]), (true, &corner, &centers[..])] {
        let BrushKind::Art(a) = &mut brush.kind else { panic!("an Art brush") };
        a.overlap = overlap;
        warp::DENSE_POINTS.set(0);
        let pieces = stroke_pieces(&doc, &brush, track, &stroke(3.0));
        assert_eq!(warp::DENSE_POINTS.get(), 0);
        assert_eq!(pieces.len(), expected.len());
        for (piece, &center) in pieces.iter().zip(expected) {
            let kept = kept_strokes(std::slice::from_ref(piece));
            let [(path, dot), _] = kept.as_slice() else { panic!("the dot and the beam remain strokes: {piece:#?}") };
            let Some(craft_geom::PathEl::MoveTo(at)) = path.elements().first() else { panic!("a dot at one point: {path:?}") };
            assert!(at.distance(center) < 1e-6, "{at:?}");
            assert_eq!(dot.cap, LineCap::Round);
            assert!(near(dot.width, 6.0, 1e-6));
        }
    }
}

/// A round-cap dot beside a gradient fill draws as an outline on an evenly scaled run.
#[test]
fn evenly_scaled_art_outlines_a_round_cap_dot_beside_a_gradient() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint};

    let mut point = BezPath::new();
    point.move_to((3.0, 0.0));
    point.close_path();
    let dot = stroked_art(&point, 2.0, |s| s.cap = LineCap::Round);
    let mut graded = rect_art(10.0, 1.0);
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![]))));
    graded.appearance = Appearance::basic(gradient, Paint::None, 0.0).into();
    let brush = art_brush(Node::group(NodeId(0), vec![Arc::new(dot), Arc::new(graded)]), ArtScale::Stretch);
    let doc = Document::new(100.0, 100.0);
    let pieces = stroke_pieces(&doc, &brush, &line(0.0, 0.0, 30.0, 0.0), &stroke(3.0));
    assert_eq!(pieces.len(), 1);
    assert!(kept_strokes(&pieces).is_empty());
    assert!(in_a_fill(&pieces, Point::new(9.0, 2.0)));
}

/// On a straight run with an even width profile, a round-cap dot with a stroke effect remains
/// beside the outline of a plain stroke.
#[test]
fn an_even_art_width_profile_preserves_a_dot_with_a_stroke_effect() {
    let mut point = BezPath::new();
    point.move_to((3.0, 2.0));
    point.close_path();
    let dot = stroked_art(&point, 2.0, |s| {
        s.cap = LineCap::Round;
        s.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
    });
    let beam = stroked_art(&line(0.0, 0.0, 10.0, 4.0), 2.0, |_| {});
    let art = Node::group(NodeId(0), vec![Arc::new(dot), Arc::new(beam)]);
    let mut even = stroke(1.0);
    even.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] }));
    let doc = Document::new(100.0, 100.0);
    let pieces = stroke_pieces(&doc, &art_brush(art, ArtScale::Stretch), &line(0.0, 0.0, 100.0, 0.0), &even);
    let kept = kept_strokes(&pieces);
    let [(path, dot)] = kept.as_slice() else { panic!("one retained stroke: {pieces:#?}") };
    let Some(craft_geom::PathEl::MoveTo(at)) = path.elements().first() else { panic!("a single point: {path:?}") };
    assert!(at.distance(Point::new(30.0, 0.0)) < 1e-6, "{at:?}");
    assert_eq!(dot.cap, LineCap::Round);
    assert_eq!(dot.effects.len(), 1);
    assert!(in_a_fill(&pieces, Point::new(50.0, 0.0)));
}

/// An unplaced gradient keeps its stroke at an even brush width. With an uneven width profile,
/// an undashed stroke becomes an outline and a dashed stroke still fits its gradient to the line.
#[test]
fn a_dashed_stroke_with_a_gradient_stays_a_stroke() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint};
    let doc = Document::new(200.0, 200.0);
    let track = line(0.0, 0.0, 100.0, 0.0);
    let even = stroke(1.0);
    let mut uneven = even.clone();
    uneven.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 0.5, 0.5), (1.0, 2.0, 2.0)] }));
    for dash in [None, Some(vectorcraft_doc::Dash { pattern: vec![2.0, 30.0], offset: 0.0, align_corners: false })] {
        let kept = usize::from(dash.is_some());
        let art = stroked_art(&line(0.0, 0.0, 10.0, 0.0), 2.0, |s| {
            s.paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![]))));
            s.dash = dash;
        });
        let brush = art_brush(art, ArtScale::Stretch);
        for (width, count) in [(&even, 1), (&uneven, kept)] {
            let out = stroke_pieces(&doc, &brush, &track, width);
            assert!(!out.is_empty());
            assert_eq!(kept_strokes(&out).len(), count, "{out:#?}");
        }
    }
}

/// A filled block wraps around the seam of a closed track the same way alongside an outlined stroke as on its own.
#[test]
fn outlined_art_strokes_preserve_the_fill_at_a_closed_seam() {
    let doc = Document::new(200.0, 200.0);
    let track = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
    let block = rect_art(10.0, 4.0);
    let beam = stroked_art(&line(1.0, 0.0, 9.0, 0.0), 1.0, |_| {});
    let group = Node::group(NodeId(0), vec![Arc::new(block.clone()), Arc::new(beam)]);
    let draw = |art| stroke_pieces(&doc, &art_brush(art, ArtScale::Stretch), &track, &stroke(1.0));
    let alone = draw(block);
    let together = draw(group);
    let ([alone], [together]) = (alone.as_slice(), together.as_slice()) else { panic!("one copy of each brush's art") };
    let [block, outlined] = together.children().expect("a group with the block and the outlined stroke").as_slice() else {
        panic!("a block and an outlined stroke")
    };
    let [outline] = outlined.children().expect("an outlined group").as_slice() else { panic!("one outline") };
    assert!(outline.appearance.has_drawn_fill());
    assert!(block.appearance.has_drawn_fill());
    let expected = alone.path_data().expect("the block on its own").to_bezpath();
    assert_eq!(block.path_data().expect("the block beside the outline").to_bezpath(), expected);
}

/// A capped outline wraps around a smooth closed track's seam with Overlap on or off.
#[test]
fn outlined_art_strokes_wrap_at_a_smooth_closed_seam_with_overlap() {
    let doc = Document::new(200.0, 200.0);
    let track = shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 80.0)).to_bezpath();
    let beam = stroked_art(&line(0.0, 0.0, 10.0, 0.0), 4.0, |s| s.cap = LineCap::Square);
    let mut brush = art_brush(beam, ArtScale::Stretch);
    let off = stroke_pieces(&doc, &brush, &track, &stroke(1.0));
    let BrushKind::Art(a) = &mut brush.kind else { panic!("an Art brush") };
    a.overlap = true;
    let on = stroke_pieces(&doc, &brush, &track, &stroke(1.0));
    let ([off], [on]) = (off.as_slice(), on.as_slice()) else { panic!("one piece for each Overlap setting") };
    let outline = |piece: &Node| {
        let [child] = piece.children().expect("an outlined group").as_slice() else { panic!("one outline") };
        assert!(child.appearance.has_drawn_fill());
        child.path_data().expect("an outlined path").to_bezpath()
    };
    assert_eq!(outline(on), outline(off));
}

/// A cap that wraps past the seam of a closed track takes the width on the side where it lands.
#[test]
fn wrapped_art_caps_follow_the_width_across_a_closed_seam() {
    let mut track = line(50.0, 0.0, 100.0, 0.0);
    track.line_to((100.0, 100.0));
    track.line_to((0.0, 100.0));
    track.line_to((0.0, 0.0));
    track.close_path();
    let beam = stroked_art(&line(0.0, 0.0, 10.0, 0.0), 4.0, |s| s.cap = LineCap::Square);
    let brush = art_brush(beam, ArtScale::Stretch);
    let width = following(stroke(1.0), &[(0.0, 1.0, 1.0), (0.1, 1.0, 1.0), (0.9, 3.0, 3.0), (1.0, 3.0, 3.0)]);
    let doc = Document::new(100.0, 100.0);
    let pieces = stroke_pieces(&doc, &brush, &track, &width);
    assert!(in_a_fill(&pieces, Point::new(47.0, -4.0)));
    assert!(in_a_fill(&pieces, Point::new(53.0, -1.0)));
    assert!(!in_a_fill(&pieces, Point::new(53.0, -4.0)));

    // The art's ends sit on opposite sides of the track so each cap has its own painted area.
    let mut beam = line(0.0, -3.0, 4.0, -3.0);
    beam.extend(line(6.0, 3.0, 10.0, 3.0));
    let mut brush = art_brush(stroked_art(&beam, 2.0, |s| s.cap = LineCap::Square), ArtScale::Stretch);
    let BrushKind::Art(a) = &mut brush.kind else { panic!("an Art brush") };
    (a.width_mode, a.width_max) = (Some(Variation::Pressure), Some(300.0));
    let pressure = StrokeLayer {
        pressure: Some(vectorcraft_doc::PressureProfile {
            points: vec![(0.0, 0.0), (0.99, 0.5), (0.9985, 0.5), (0.998625, 1.0), (0.998875, 1.0), (0.999, 0.5), (1.0, 0.5)],
        }),
        ..stroke(1.0)
    };
    let pieces = stroke_pieces(&doc, &brush, &track, &pressure);
    assert!(in_a_fill(&pieces, Point::new(49.5, -9.0)));
    assert!(in_a_fill(&pieces, Point::new(51.5, 3.0)));
}

/// A guide retains its stroke row and does not prevent the brush from counting its work.
#[test]
fn a_stroked_guide_in_an_art_brush_stays_a_guide() {
    let mut guide = stroked_art(&line(0.0, 0.0, 10.0, 0.0), 2.0, |_| {});
    let NodeKind::Path { guide: is_guide, .. } = &mut guide.kind else { panic!("a path guide") };
    *is_guide = true;
    let art = Node::group(NodeId(0), vec![Arc::new(rect_art(10.0, 4.0)), Arc::new(guide)]);
    assert!(strokes_bend(&art));
    let doc = Document::new(100.0, 100.0);
    let brush = art_brush(art, ArtScale::Stretch);
    let track = line(0.0, 0.0, 100.0, 0.0);
    let weight = stroke(1.0);
    assert!(draw_count(&brush, &track, &weight, usize::MAX).is_ok());
    let pieces = stroke_pieces(&doc, &brush, &track, &weight);
    let [piece] = pieces.as_slice() else { panic!("one piece of art") };
    let [_, guide] = piece.children().expect("a group with a guide").as_slice() else { panic!("a block and a guide") };
    assert!(guide.is_guide() && guide.appearance.stroke().is_some());
}

/// More than 10,000 dashes in an unlinked mask leave the art's own stroke free to bend as an outline.
#[test]
fn an_unlinked_mask_does_not_use_the_art_stroke_outline_budget() {
    let mask_art = stroked_art(&line(0.0, 0.0, 1000.0, 0.0), 2.0, |s| {
        s.dash = Some(vectorcraft_doc::Dash { pattern: vec![0.02, 0.02], offset: 0.0, align_corners: false });
    });
    let mut mask = OpacityMask::new(mask_art, false);
    mask.linked = false;
    let art = stroked_art(&line(0.0, 0.0, 10.0, 0.0), 2.0, |_| {}).with_mask(Some(Box::new(mask)));
    let doc = Document::new(200.0, 200.0);
    let track = line(0.0, 0.0, 100.0, 0.0);
    let pieces = stroke_pieces(&doc, &art_brush(art, ArtScale::Stretch), &track, &stroke(1.0));
    let [piece] = pieces.as_slice() else { panic!("one piece of art") };
    assert!(piece.extras().mask.as_deref().is_some_and(|m| !m.linked));
    assert!(kept_strokes(&pieces).is_empty());
    assert!(in_a_fill(&pieces, Point::new(50.0, 0.0)));
}

/// A hidden subtree in a linked opacity mask retains its strokes and leaves the visible art free to outline.
#[test]
fn hidden_mask_art_leaves_the_outline_budget_to_visible_art() {
    let beam = line(0.0, 0.0, 10.0, 0.0);
    let dashed = stroked_art(&beam, 2.0, |s| {
        s.dash = Some(vectorcraft_doc::Dash { pattern: vec![0.0002, 0.0002], offset: 0.0, align_corners: false });
    });
    let doc = Document::new(100.0, 100.0);
    let track = line(0.0, 0.0, 100.0, 0.0);
    for (visible, opacity) in [(false, 1.0), (true, 0.0)] {
        let mut hidden = Node::group(NodeId(1), vec![Arc::new(dashed.clone())]);
        (hidden.visible, hidden.opacity) = (visible, opacity);
        assert!(warp::strokes_bend(&hidden));
        let mask_art = Node::group(NodeId(2), vec![Arc::new(hidden)]);
        let art = stroked_art(&beam, 2.0, |_| {}).with_mask(Some(Box::new(OpacityMask::new(mask_art, false))));
        let pieces = stroke_pieces(&doc, &art_brush(art, ArtScale::Stretch), &track, &stroke(2.0));
        let [piece] = pieces.as_slice() else { panic!("one piece of art") };
        assert!(kept_strokes(&pieces).is_empty());
        let mask = piece.extras().mask.as_deref().expect("a linked mask");
        let [hidden] = mask.art.children().expect("a mask group").as_slice() else { panic!("one hidden subtree") };
        assert_eq!((hidden.visible, hidden.opacity), (visible, opacity));
        let kept = kept_strokes(std::slice::from_ref(mask.art.as_ref()));
        let [(path, st)] = kept.as_slice() else { panic!("one stroke in the mask") };
        assert!(near(st.width, 4.0, 1e-6) && near(kurbo::Shape::bounding_box(path).width(), 100.0, 1e-6));
    }
}

/// What the strokes in a linked opacity mask draw past the ends of the art goes as far as what those
/// of the masked art draw there.
#[test]
fn linked_mask_caps_stretch_by_the_same_amount_as_the_visible_caps() {
    let capped = stroked_art(&line(0.0, 0.0, 10.0, 0.0), 4.0, |s| s.cap = LineCap::Square);
    let art = Node::group(NodeId(0), vec![Arc::new(rect_art(10.0, 4.0)), Arc::new(capped.clone())])
        .with_mask(Some(Box::new(OpacityMask::new(capped, true))));
    let mut even = stroke(1.0);
    even.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] }));
    let doc = Document::new(200.0, 200.0);
    let path = line(0.0, 0.0, 100.0, 0.0);
    let pieces = stroke_pieces(&doc, &art_brush(art, ArtScale::Stretch), &path, &even);
    let [piece] = pieces.as_slice() else { panic!("one piece of art") };
    let mask = piece.extras().mask.as_deref().expect("a linked mask");
    let masked = mask.art.geometric_bounds().unwrap();
    let visible = piece.geometric_bounds().unwrap();
    assert!(masked.x0 < 0.0 && masked.x1 > 100.0, "{masked:?}");
    assert!(near(masked.x0, visible.x0, 0.05) && near(masked.x1, visible.x1, 0.05), "{masked:?} {visible:?}");
}

/// A linked opacity mask wider than the art goes past the ends of a straight path in the proportions of
/// the art's width there, with an even width profile as without one: a fill, a stroke that is outlined,
/// strokes that aren't and an image, which moves and scales as its center does.
#[test]
fn a_linked_mask_past_the_ends_goes_as_far_at_an_even_width_profile() {
    let wide = line(-5.0, 0.0, 15.0, 0.0);
    let filled = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let block = Node::path(NodeId(1), shapes::rectangle(Rect::new(-5.0, -2.0, 15.0, 2.0)), filled);
    let shadowed = stroked_art(&wide, 2.0, |s| {
        s.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
    });
    let dashed = stroked_art(&wide, 2.0, |s| {
        s.dash = Some(vectorcraft_doc::Dash { pattern: vec![0.0005, 0.0005], offset: 0.0, align_corners: false });
    });
    assert!(!strokes_bend(&shadowed) && !strokes_bend(&dashed));
    let image = vectorcraft_doc::ImageObject {
        key: "k".into(),
        width: 10,
        height: 4,
        xf: Affine::translate((8.0, -2.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let image = Node::new(NodeId(2), NodeKind::Image(Box::new(image)));
    let beam = stroked_art(&line(0.0, 0.0, 10.0, 0.0), 2.0, |_| {});
    let plain = rect_art(10.0, 4.0);
    let beside = Node::group(NodeId(3), vec![Arc::new(plain.clone()), Arc::new(beam)]);
    // The left and right edge of each mask, in art units before the start and past the end.
    let cases = [
        ("a fill", &plain, block, (-5.0, 5.0)),
        ("a stroke with an effect", &plain, shadowed.clone(), (-5.0, 5.0)),
        ("a stroke with an effect beside an outlined one", &beside, shadowed, (-5.0, 5.0)),
        ("a stroke past the outline limit", &plain, dashed, (-5.0, 5.0)),
        ("an outlined stroke", &plain, stroked_art(&wide, 2.0, |_| {}), (-5.0, 5.0)),
    ];
    let weight = stroke(2.0);
    let mut even = weight.clone();
    even.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] }));
    let doc = Document::new(200.0, 200.0);
    let track = line(0.0, 0.0, 100.0, 0.0);
    let mask_box = |art: &Node, mask: &Node, scale: ArtScale, st: &StrokeLayer| {
        let art = art.clone().with_mask(Some(Box::new(OpacityMask::new(mask.clone(), true))));
        let pieces = stroke_pieces(&doc, &art_brush(art, scale), &track, st);
        let [piece] = pieces.as_slice() else { panic!("one piece of art") };
        piece.extras().mask.as_deref().and_then(|m| m.art.geometric_bounds()).expect("a linked mask")
    };
    // An art unit past the ends is as long as one across: 2 pt, times the 10 of the length when proportional.
    for (scale, unit) in [(ArtScale::Stretch, 2.0), (ArtScale::Proportional, 20.0)] {
        for (how, st) in [("no profile", &weight), ("an even profile", &even)] {
            for (name, art, mask, (before, after)) in &cases {
                let got = mask_box(art, mask, scale, st);
                assert!(near(got.x0, before * unit, 0.05) && near(got.x1, 100.0 + after * unit, 0.05), "{name}, {how}, {scale:?}: {got:?}");
            }
            // The image is 10 units long and centered 3 units past the end.
            let got = mask_box(&plain, &image, scale, st);
            assert!(near(got.x0, 100.0 - 2.0 * unit, 0.01) && near(got.x1, 100.0 + 8.0 * unit, 0.01), "an image, {how}, {scale:?}: {got:?}");
        }
    }
}

/// On a straight run with an even width profile, a round-cap dot in a linked mask stays beside a line
/// that goes past the ends of the art, and a retained stroke of the art itself stays where the brush
/// stretches it, with the mask and without.
#[test]
fn a_linked_mask_past_the_ends_keeps_its_dots_and_the_arts_strokes() {
    let shadow = || vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true };
    let mut dotted = line(-5.0, 0.0, 15.0, 0.0);
    dotted.move_to((13.0, 1.0));
    dotted.close_path();
    let mask = stroked_art(&dotted, 2.0, |s| {
        s.cap = LineCap::Round;
        s.effects.push(shadow());
    });
    let mut frame = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, -2.0, 10.0, 2.0)), Appearance::default());
    if let NodeKind::Path { clipping, .. } = &mut frame.kind {
        *clipping = true;
    }
    let beside = stroked_art(&line(11.0, -2.0, 11.0, 2.0), 1.0, |s| s.effects.push(shadow()));
    let art = Node::new(NodeId(2), NodeKind::Group { children: vec![Arc::new(frame), Arc::new(beside)], clip: true });
    let mut even = stroke(1.0);
    even.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] }));
    let doc = Document::new(200.0, 200.0);
    let track = line(0.0, 0.0, 100.0, 0.0);
    let masked = art.clone().with_mask(Some(Box::new(OpacityMask::new(mask, true))));
    let [plain, masked] = [art, masked].map(|art| stroke_pieces(&doc, &art_brush(art, ArtScale::Stretch), &track, &even));
    for pieces in [&plain, &masked] {
        let kept = kept_strokes(pieces);
        let [(path, _)] = kept.as_slice() else { panic!("one stroke in the art: {pieces:#?}") };
        let at = kurbo::Shape::bounding_box(path);
        assert!(near(at.x0, 110.0, 1e-6) && near(at.x1, 110.0, 1e-6), "{at:?}");
    }
    let [piece] = masked.as_slice() else { panic!("one piece of art") };
    let mask = piece.extras().mask.as_deref().expect("a linked mask");
    let kept = kept_strokes(std::slice::from_ref(mask.art.as_ref()));
    let [(path, _)] = kept.as_slice() else { panic!("one stroke in the mask") };
    let starts: Vec<Point> = craft_geom::PathData::from_bezpath(path).subpaths.iter().map(|sp| sp.anchors[0].p).collect();
    let [start, dot] = starts.as_slice() else { panic!("a line and a dot: {starts:?}") };
    assert!(start.distance(Point::new(-5.0, 0.0)) < 1e-6 && dot.distance(Point::new(103.0, 1.0)) < 1e-6, "{starts:?}");
}

/// A linked mask's path and compound path gradients move with objects wholly past the end of the art.
/// Only contours whose anchors and handles straddle an end need sampling.
#[test]
fn a_linked_mask_maps_gradients_past_the_end_and_skips_sampling_inside_contours() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint};

    let outside = Rect::new(10.0, -2.0, 15.0, 2.0);
    let mut gradient = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![]));
    gradient.pin(outside);
    let appearance = Appearance::basic(Paint::Gradient(Box::new(gradient)), Paint::None, 0.0);
    let mut even = stroke(1.0);
    even.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] }));
    let doc = Document::new(200.0, 200.0);
    let track = line(0.0, 0.0, 100.0, 0.0);
    let place = |mask| {
        let art = rect_art(10.0, 4.0).with_mask(Some(Box::new(OpacityMask::new(mask, true))));
        warp::DENSE_POINTS.set(0);
        let pieces = stroke_pieces(&doc, &art_brush(art, ArtScale::Stretch), &track, &even);
        let [piece] = pieces.as_slice() else { panic!("one piece of art") };
        (piece.extras().mask.as_deref().expect("a linked mask").art.clone(), warp::DENSE_POINTS.get())
    };

    let place_path = |path| place(Node::path(NodeId(1), path, appearance.clone()));
    let path = shapes::rectangle(outside);
    let child = Arc::new(Node::path(NodeId(2), path.clone(), Appearance::default()));
    let mut compound = Node::new(NodeId(1), NodeKind::Compound { children: vec![child], rule: Default::default() });
    compound.appearance = appearance.clone().into();
    let (placed_compound, compound_samples) = place(compound);
    assert!(matches!(placed_compound.kind, NodeKind::Compound { .. }));
    for (placed, sampled) in [place_path(path.clone()), (placed_compound, compound_samples)] {
        assert_eq!(sampled, 0);
        let bounds = placed.geometric_bounds().expect("mask bounds");
        assert!(near(bounds.x0, 100.0, 1e-6) && near(bounds.x1, 105.0, 1e-6), "{bounds:?}");
        let Paint::Gradient(g) = &placed.appearance.fill().expect("a fill").paint else { panic!("a gradient fill") };
        let geom = g.geom.expect("a placed gradient");
        assert!(near(geom.start.x, bounds.x0, 1e-6) && near(geom.end.x, bounds.x1, 1e-6), "{geom:?}");
    }

    let mut crossing = shapes::rectangle(Rect::new(8.0, -1.0, 12.0, 1.0));
    let (_, sampled) = place_path(crossing.clone());
    // Four corners and two cuts where the horizontal edges cross the art's right end.
    assert_eq!(sampled, 6);
    crossing.subpaths.extend(shapes::rectangle(Rect::new(1.0, -1.0, 9.0, 1.0)).subpaths);
    crossing.subpaths.extend(path.subpaths);
    let (placed, with_extra) = place_path(crossing);
    assert_eq!(placed.path_data().expect("a mask path").subpaths.len(), 3);
    assert_eq!(with_extra, sampled);

    let mut handle_crosses = BezPath::new();
    handle_crosses.move_to((12.0, 0.0));
    handle_crosses.curve_to((9.0, 0.0), (15.0, 0.0), (15.0, 0.0));
    let handle_crosses = craft_geom::PathData::from_bezpath(&handle_crosses);
    assert!(handle_crosses.bounds().expect("curve bounds").x0 > outside.x0);
    assert!(place_path(handle_crosses).1 > 0);

    let points = [Point::new(13.0, 0.0); 3];
    let coincident = craft_geom::SubPath::polyline(&points, true);
    let (placed, sampled) = place_path(craft_geom::PathData::new(vec![coincident]));
    assert_eq!(sampled, 0);
    let [contour] = placed.path_data().expect("a mask path").subpaths.as_slice() else { panic!("one coincident contour") };
    assert_eq!(contour.anchors.len(), points.len());
    assert!(contour.anchors.iter().all(|a| near(a.p.x, 103.0, 1e-6)));
}

/// The stroke of a linked mask outlines and stretches with its fill-only owner.
#[test]
fn a_linked_mask_on_a_fill_only_path_outlines_its_stroke() {
    let capped = stroked_art(&line(0.0, 0.0, 10.0, 0.0), 4.0, |s| s.cap = LineCap::Square);
    let art = rect_art(10.0, 4.0).with_mask(Some(Box::new(OpacityMask::new(capped, true))));
    let doc = Document::new(200.0, 200.0);
    let track = line(0.0, 0.0, 100.0, 0.0);
    let pieces = stroke_pieces(&doc, &art_brush(art, ArtScale::Stretch), &track, &stroke(1.0));
    let [piece] = pieces.as_slice() else { panic!("one piece of art") };
    let mask = piece.extras().mask.as_deref().expect("a linked mask");
    let art = std::slice::from_ref(mask.art.as_ref());
    assert!(kept_strokes(art).is_empty());
    assert!(in_a_fill(art, Point::new(-1.0, 0.0)));
}

/// Each side of a corner between two copies counts on its own for whether the art is only placed.
#[test]
fn strokes_stay_strokes_on_evenly_scaled_runs_that_meet_at_a_corner() {
    let art = stroked_art(&line(0.0, 0.0, 10.0, 0.0), 2.0, |s| s.cap = LineCap::Round);
    let mut brush = art_brush(art, ArtScale::Stretch);
    let BrushKind::Art(settings) = &mut brush.kind else { panic!("art brush") };
    settings.overlap = true;
    let mut corner = line(0.0, 0.0, 30.0, 0.0);
    corner.line_to((30.0, 30.0));
    let doc = Document::new(100.0, 100.0);
    let pieces = stroke_pieces(&doc, &brush, &corner, &stroke(3.0));
    let [before, after] = pieces.as_slice() else { panic!("one piece on each side of the corner") };
    for (piece, start, end) in [(before, Point::ZERO, Point::new(30.0, 0.0)), (after, Point::new(30.0, 0.0), Point::new(30.0, 30.0))] {
        let kept = kept_strokes(std::slice::from_ref(piece));
        let [(path, st)] = kept.as_slice() else { panic!("one stroke in each piece") };
        assert_eq!(st.cap, LineCap::Round);
        assert!(near(st.width, 6.0, 1e-6), "{}", st.width);
        assert!(path.segments().next().is_some_and(|seg| kurbo::ParamCurve::start(&seg).distance(start) < 1e-6));
        assert!(path.segments().last().is_some_and(|seg| kurbo::ParamCurve::end(&seg).distance(end) < 1e-6));
    }
}

/// Missing and constant pressure recordings both let evenly scaled runs at a corner keep their strokes.
#[test]
fn unrecorded_pen_width_keeps_strokes_on_evenly_scaled_runs() {
    let art = stroked_art(&line(0.0, 0.0, 10.0, 0.0), 2.0, |s| s.cap = LineCap::Round);
    let mut brush = art_brush(art, ArtScale::Stretch);
    let BrushKind::Art(settings) = &mut brush.kind else { panic!("art brush") };
    settings.overlap = true;
    (settings.width_mode, settings.width_max) = (Some(Variation::Pressure), Some(300.0));
    let mut corner = line(0.0, 0.0, 30.0, 0.0);
    corner.line_to((30.0, 30.0));
    let doc = Document::new(100.0, 100.0);
    let steady = StrokeLayer { pressure: Some(vectorcraft_doc::PressureProfile { points: vec![(0.0, 0.75), (1.0, 0.75)] }), ..stroke(1.2) };
    for width in [stroke(1.5), steady] {
        let pieces = stroke_pieces(&doc, &brush, &corner, &width);
        let [before, after] = pieces.as_slice() else { panic!("one piece on each side of the corner") };
        for piece in [before, after] {
            let kept = kept_strokes(std::slice::from_ref(piece));
            let [(_, st)] = kept.as_slice() else { panic!("one stroke in each piece") };
            assert!(near(st.width, 6.0, 1e-6), "{}", st.width);
        }
    }
}

/// A group fill that draws keeps member strokes intact. A hidden fill or a fill at 0% opacity lets
/// member strokes bend as outlines.
#[test]
fn strokes_in_a_painted_group_of_an_art_brush_stay_strokes() {
    let doc = Document::new(100.0, 100.0);
    let mut group = Node::group(NodeId(0), vec![std::sync::Arc::new(stroked_art(&line(0.0, 0.0, 10.0, 0.0), 2.0, |_| ()))]);
    let brush = |group: &Node| art_brush(group.clone(), ArtScale::Stretch);
    let mut tapered = stroke(1.0);
    tapered.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 0.5, 0.5), (1.0, 2.0, 2.0)] }));
    for (name, st) in [("even", stroke(1.0)), ("tapered", tapered)] {
        group.appearance = Appearance::default().into();
        let plain = stroke_pieces(&doc, &brush(&group), &line(0.0, 0.0, 50.0, 0.0), &st);
        assert!(!plain.is_empty() && kept_strokes(&plain).is_empty(), "{name}: {plain:#?}");
        group.appearance = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0).into();
        let painted = stroke_pieces(&doc, &brush(&group), &line(0.0, 0.0, 50.0, 0.0), &st);
        assert_eq!(kept_strokes(&painted).len(), 1, "{name}: {painted:#?}");
        for (visible, opacity) in [(false, 1.0), (true, 0.0)] {
            let fill = group.appearance.fill_mut().unwrap();
            (fill.visible, fill.opacity) = (visible, opacity);
            let outlined = stroke_pieces(&doc, &brush(&group), &line(0.0, 0.0, 50.0, 0.0), &st);
            assert!(kept_strokes(&outlined).is_empty(), "{name}, {visible}, {opacity}: {outlined:#?}");
            assert!(in_a_fill(&outlined, Point::new(25.0, 0.0)), "{name}, {visible}, {opacity}");
        }
    }
}

/// An unplaced gradient stroke at 0% opacity lets a dashed solid stroke beneath it bend as outlines.
#[test]
fn a_transparent_gradient_stroke_lets_dashes_outline() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint};
    let mut art = stroked_art(&line(0.0, 0.0, 10.0, 0.0), 2.0, |s| {
        s.dash = Some(vectorcraft_doc::Dash { pattern: vec![2.0, 3.0], offset: 0.0, align_corners: false });
    });
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![]))));
    let mut upper = StrokeLayer::new(paint, 2.0);
    upper.opacity = 0.0;
    art.appearance.items.push(AppearanceItem::Stroke(upper));
    assert!(strokes_bend(&art));
    let brush = art_brush(art, ArtScale::Stretch);
    let track = line(0.0, 0.0, 100.0, 0.0);
    let pieces = stroke_pieces(&Document::new(200.0, 100.0), &brush, &track, &stroke(1.0));
    for (x, dash) in [(10.0, true), (35.0, false), (60.0, true), (85.0, false)] {
        assert_eq!(in_a_fill(&pieces, Point::new(x, 0.0)), dash, "at {x}");
    }
}

/// A gradient in the art doesn't change how its strokes stretch, with an even width profile too.
#[test]
fn a_gradient_in_the_art_leaves_its_strokes_stretching() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint};
    let mut graded = rect_art(10.0, 4.0);
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![]))));
    graded.appearance = Appearance::basic(gradient, Paint::None, 0.0).into();
    let at = |n: Node, y: f64| {
        let mut n = n;
        n.transform(Affine::translate((0.0, y)), false);
        std::sync::Arc::new(n)
    };
    // Dashes of 2 on and 3 off, on a path 10 times as long as the art.
    let dashed = stroked_art(&line(0.0, 0.0, 10.0, 0.0), 2.0, |s| {
        s.dash = Some(vectorcraft_doc::Dash { pattern: vec![2.0, 3.0], offset: 0.0, align_corners: false });
    });
    let art = Node::group(NodeId(0), vec![at(graded, 10.0), at(dashed, 0.0), at(rect_art(10.0, 4.0), -10.0)]);
    let mut even = stroke(1.0);
    even.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] }));
    for (name, st) in [("plain", stroke(1.0)), ("even profile", even)] {
        let out = stroke_pieces(&Document::new(200.0, 100.0), &art_brush(art.clone(), ArtScale::Stretch), &line(0.0, 0.0, 100.0, 0.0), &st);
        assert!(kept_strokes(&out).is_empty(), "{name}: {out:#?}");
        for (x, dash) in [(10.0, true), (35.0, false), (60.0, true), (85.0, false)] {
            assert_eq!(in_a_fill(&out, Point::new(x, 0.0)), dash, "{name}: at {x}");
        }
    }
}

/// A placed gradient keeps its coordinates when a sibling stroke is outlined without a width profile.
#[test]
fn a_placed_gradient_keeps_its_coordinates_beside_an_outlined_stroke() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint};
    let mut graded = rect_art(10.0, 4.0);
    let mut gradient = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![]));
    gradient.pin(Rect::new(0.0, -2.0, 10.0, 2.0));
    let placed = gradient.geom.expect("a placed gradient");
    graded.appearance = Appearance::basic(Paint::Gradient(Box::new(gradient)), Paint::None, 0.0).into();
    let graded = Arc::new(graded);
    let beam = Arc::new(stroked_art(&line(1.0, 0.0, 9.0, 0.0), 1.0, |_| {}));
    let doc = Document::new(200.0, 100.0);
    let track = line(20.0, 10.0, 120.0, 10.0);
    for children in [vec![graded.clone()], vec![graded, beam]] {
        let count = children.len();
        let brush = art_brush(Node::group(NodeId(0), children), ArtScale::Stretch);
        let pieces = stroke_pieces(&doc, &brush, &track, &stroke(1.0));
        let [piece] = pieces.as_slice() else { panic!("one piece of art") };
        let children = piece.children().expect("a group with a gradient fill");
        assert_eq!(children.len(), count);
        let Paint::Gradient(gradient) = &children[0].appearance.fill().expect("a fill").paint else { panic!("a gradient fill") };
        assert_eq!(gradient.geom, Some(placed));
    }
}

/// A cap past the end of the art goes straight on from the end of its run, as far as the width there
/// gives it: at a corner between two copies, and beside a gradient at an even width profile.
#[test]
fn caps_go_straight_on_past_the_ends_of_an_art_brushs_run() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint};
    let doc = Document::new(200.0, 200.0);
    let capped = || stroked_art(&line(0.0, 0.0, 10.0, 0.0), 4.0, |s| s.cap = LineCap::Square);
    let mut brush = art_brush(capped(), ArtScale::Stretch);
    let BrushKind::Art(settings) = &mut brush.kind else { panic!("art brush") };
    settings.overlap = true;
    let mut corner = line(0.0, 0.0, 100.0, 0.0);
    corner.line_to((100.0, 100.0));
    let out = stroke_pieces(&doc, &brush, &corner, &stroke(1.0));
    let [first, second] = out.as_slice() else { panic!("a copy on each side of the corner: {out:#?}") };
    for (name, piece, want) in [("before", first, Rect::new(-2.0, -2.0, 102.0, 2.0)), ("after", second, Rect::new(98.0, -2.0, 102.0, 102.0))] {
        let b = piece.geometric_bounds().unwrap();
        assert!(near(b.x0, want.x0, 0.05) && near(b.y0, want.y0, 0.05), "{name}: {b:?}");
        assert!(near(b.x1, want.x1, 0.05) && near(b.y1, want.y1, 0.05), "{name}: {b:?}");
    }

    let mut graded = rect_art(10.0, 2.0);
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![]))));
    graded.appearance = Appearance::basic(gradient, Paint::None, 0.0).into();
    let art = Node::group(NodeId(0), vec![std::sync::Arc::new(graded), std::sync::Arc::new(capped())]);
    let mut even = stroke(1.0);
    even.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] }));
    for (name, st) in [("plain", stroke(1.0)), ("even profile", even)] {
        let b = bounds(&stroke_pieces(&doc, &art_brush(art.clone(), ArtScale::Stretch), &line(0.0, 0.0, 100.0, 0.0), &st));
        assert!(near(b.x0, -2.0, 0.05) && near(b.x1, 102.0, 0.05) && near(b.height(), 4.0, 0.05), "{name}: {b:?}");
    }
}

/// Room for more pieces than the tests make.
const AMPLE: PieceRoom = PieceRoom { objects: 1_000_000, copied: 1_000_000, points: 1_000_000 };

/// Five straight subpaths, each 1000 pt long.
fn five_lines() -> BezPath {
    let mut bp = BezPath::new();
    for i in 0..5 {
        bp.extend(line(0.0, 20.0 * f64::from(i), 1000.0, 20.0 * f64::from(i)));
    }
    bp
}

/// An art, a scatter and a pattern brush made of `art`, with their names.
fn brushes_of(art: &Node) -> [(&'static str, Brush); 3] {
    let mut scatter = scatter_brush(100.0);
    if let BrushKind::Scatter(s) = &mut scatter.kind {
        s.art = art.clone();
    }
    let mut pattern = scaled_pattern(PatternFit::Stretch, false, 100.0, None, None);
    if let BrushKind::Pattern(p) = &mut pattern.kind {
        p.side = art.clone();
    }
    [("art", art_brush(art.clone(), ArtScale::Stretch)), ("scatter", scatter), ("pattern", pattern)]
}

/// Pieces made within a number of objects stop with the piece that uses the last of them, whatever
/// their anchors. Pieces that use fewer are all made.
#[test]
fn pieces_within_a_number_of_objects_stop_there() {
    let doc = Document::new(1.0, 1.0);
    let bp = five_lines();
    for (name, brush) in brushes_of(&rect_art(10.0, 4.0)) {
        let all = stroke_pieces(&doc, &brush, &bp, &stroke(1.0)).len();
        assert!(all >= 5, "{name}: {all} pieces");
        let within = |objects: usize| {
            let mut left = PieceRoom { objects, ..AMPLE };
            let made = stroke_pieces_within_objects(&doc, &brush, &bp, &stroke(1.0), &mut left, &mut Known::new());
            (made.len(), made.iter().map(Node::count_with_masks).sum::<usize>(), left.objects, AMPLE.copied - left.copied)
        };
        assert_eq!(within(0), (0, 0, 0, 0), "{name}");
        assert_eq!(within(3), (3, 3, 0, 3), "{name}");
        assert_eq!(within(all + 1), (all, all, 1, all), "{name}");
    }
}

/// Every object of a brush's art comes off the room for copies each time a piece is made of it: those
/// left out for drawing a brushed stroke, those that don't bend along a path, and those of art that
/// makes no piece at all.
#[test]
fn copies_of_brush_art_stop_at_their_own_limit() {
    // GUARDS: a piece of one square and thousands of left out instances counted as two objects.
    let mut doc = Document::new(1.0, 1.0);
    let mut brushed = rect_art(10.0, 4.0);
    brushed.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
    brushed.appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    for (name, art) in [("Brushed", brushed), ("Plain", rect_art(10.0, 4.0))] {
        doc.symbols.push(vectorcraft_doc::Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
    }
    let instance = |symbol: &str| Arc::new(Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY }));
    let bp = five_lines();
    let within = |brush: &Brush, copied: usize| {
        let mut left = PieceRoom { copied, ..AMPLE };
        let made = stroke_pieces_within_objects(&doc, brush, &bp, &stroke(1.0), &mut left, &mut Known::new());
        (made.len(), AMPLE.objects - left.objects, left.copied)
    };
    // Eleven objects, of which a piece keeps the group and the square.
    let mut members = vec![Arc::new(rect_art(10.0, 4.0))];
    members.extend((0..9).map(|_| instance("Brushed")));
    for (name, brush) in brushes_of(&Node::group(NodeId(0), members)) {
        assert_eq!(within(&brush, 0), (0, 0, 0), "{name}");
        assert_eq!(within(&brush, 34), (3, 6, 0), "{name}");
        assert_eq!(within(&brush, 33), (2, 4, 0), "{name}");
    }
    // A piece of thousands of nodes takes only its own four anchors.
    let mut members = vec![Arc::new(rect_art(10.0, 4.0))];
    members.extend(std::iter::repeat_n(instance("Brushed"), 10_001));
    let [_, (_, many), _] = brushes_of(&Node::group(NodeId(0), members));
    let mut left = AMPLE;
    let made = stroke_pieces_within_objects(&doc, &many, &line(0.0, 0.0, 10.0, 0.0), &stroke(1.0), &mut left, &mut Known::new());
    assert_eq!((made.len(), left), (1, PieceRoom { objects: AMPLE.objects - 2, copied: AMPLE.copied - 10_003, points: AMPLE.points - 4 }));
    // Instances don't bend, so these brushes make no piece. Each try still copies the art.
    for (name, brush) in brushes_of(&Node::group(NodeId(0), vec![instance("Plain")])).into_iter().filter(|(name, _)| *name != "scatter") {
        assert_eq!(within(&brush, 6), (0, 0, 0), "{name}");
    }
}

/// The corner pieces a pattern brush makes of its side tile come off the room for copies too: one copy
/// of the tile for a piece centered on the corner, and two for a piece on each side of it.
#[test]
fn copies_for_automatic_corners_stop_at_their_limit() {
    // GUARDS: the art left out of the side tile was copied at every corner without a limit.
    let mut doc = Document::new(1.0, 1.0);
    let mut brushed = rect_art(10.0, 4.0);
    brushed.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
    brushed.appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    doc.symbols.push(vectorcraft_doc::Symbol { name: "Brushed".into(), art: Arc::new(brushed), dynamic: false });
    // Eleven objects. The instances are within the square, so they leave the tile's size as it is.
    let xf = Affine::translate((5.0, 0.0)) * Affine::scale(0.1);
    let instance = Arc::new(Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Brushed".into(), xf }));
    let mut members = vec![Arc::new(rect_art(10.0, 4.0))];
    members.extend(std::iter::repeat_n(instance, 9));
    let side = Node::group(NodeId(0), members);
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
    // With room for three copies, three corners get a centered piece, and one corner gets a pair.
    for (source, corner, made) in
        [(CornerSource::AutoCentered, 1, 3), (CornerSource::AutoBetween, 2, 2), (CornerSource::AutoSliced, 2, 2), (CornerSource::AutoOverlap, 2, 2)]
    {
        let mut brush = auto_corner_brush(Some(source), Some(source));
        let BrushKind::Pattern(p) = &mut brush.kind else { panic!("pattern brush") };
        p.side = side.clone();
        let within = |copied: usize| {
            let mut left = PieceRoom { copied, ..AMPLE };
            (stroke_pieces_within_objects(&doc, &brush, &square, &stroke(1.0), &mut left, &mut Known::new()).len(), left.copied)
        };
        assert_eq!(within(34), (made, 0), "{source:?}");
        // The four corners come first, and leave less than a copy for the sides.
        assert_eq!(within(44 * corner + 1), (4 * corner, 0), "{source:?}");
        let (all, left) = within(AMPLE.copied);
        assert!(all > 4 * corner, "{source:?}: {all} pieces");
        assert_eq!(AMPLE.copied - left, 11 * all, "{source:?}");
    }
}

/// Anchors of the pieces and the bytes of type and mesh points copied for them have a limit apart from
/// the objects.
#[test]
fn points_of_brush_pieces_stop_at_their_own_limit() {
    let doc = Document::new(1.0, 1.0);
    let bp = five_lines();
    let within = |brush: &Brush, points: usize| {
        let mut left = PieceRoom { points, ..AMPLE };
        (stroke_pieces_within_objects(&doc, brush, &bp, &stroke(1.0), &mut left, &mut Known::new()).len(), left.points)
    };
    for (name, brush) in brushes_of(&rect_art(10.0, 4.0)) {
        let all = stroke_pieces(&doc, &brush, &bp, &stroke(1.0));
        assert!(all.len() >= 5, "{name}: {} pieces", all.len());
        let three: usize = all[..3].iter().map(|n| anchors_and_curved(n).0).sum();
        assert!(three >= 12, "{name}: {three} anchors");
        assert_eq!(within(&brush, three), (3, 0), "{name}");
    }
    // Two bytes come off for each copy, and the fourth finds one left.
    let text = vectorcraft_doc::TextObject::point(Point::ZERO, "Ag", Default::default());
    let [_, (name, scatter), _] = brushes_of(&Node::new(NodeId(0), NodeKind::Text(Box::new(text))));
    assert_eq!(within(&scatter, 7), (3, 0), "{name}");
    // The four points of a mesh of one patch.
    let corners = [(0.0, 0.0), (10.0, 0.0), (0.0, 4.0), (10.0, 4.0)];
    let points = corners.map(|p| vectorcraft_doc::MeshPoint::new(p.into(), Color::BLACK, 1.0, [Vec2::ZERO; 4])).to_vec();
    let mesh = vectorcraft_doc::GradientMesh { rows: 1, cols: 1, points };
    let [_, (name, scatter), _] = brushes_of(&Node::new(NodeId(0), NodeKind::Mesh(mesh)));
    assert_eq!(within(&scatter, 13), (3, 0), "{name}");
}

/// The mask of an instance that brush pieces leave out is copied and moved for each piece, so its
/// anchors come off the points, though the piece keeps neither.
#[test]
fn masks_of_left_out_instances_take_points() {
    let mut doc = Document::new(1.0, 1.0);
    let mut brushed = rect_art(10.0, 4.0);
    brushed.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
    brushed.appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    doc.symbols.push(vectorcraft_doc::Symbol { name: "Brushed".into(), art: Arc::new(brushed), dynamic: false });
    let mut again = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Brushed".into(), xf: Affine::IDENTITY });
    again.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(rect_art(10.0, 4.0), true)));
    let art = Node::group(NodeId(0), vec![Arc::new(rect_art(10.0, 4.0)), Arc::new(again)]);
    let [_, (_, scatter), _] = brushes_of(&art);
    let within = |points: usize| {
        let mut left = PieceRoom { points, ..AMPLE };
        let made = stroke_pieces_within_objects(&doc, &scatter, &five_lines(), &stroke(1.0), &mut left, &mut Known::new());
        // A piece keeps the group and the square.
        assert!(made.iter().all(|n| n.count_with_masks() == 2));
        assert_eq!(AMPLE.objects - left.objects, 2 * made.len());
        (made.len(), left.points)
    };
    // The four anchors of the square and the four of the mask for each piece.
    assert_eq!(within(24), (3, 0));
    assert_eq!(within(16), (2, 0));
    let (all, left) = within(AMPLE.points);
    assert!(all > 3, "{all} pieces");
    assert_eq!(AMPLE.points - left, 8 * all);
}

/// What brush pieces leave out for drawing a brushed stroke doesn't count, in an opacity mask's art
/// either. No art is copied for a brush whose art is left out whole.
#[test]
fn left_out_art_of_pieces_takes_no_objects() {
    let mut doc = Document::new(1.0, 1.0);
    let mut brushed = rect_art(10.0, 4.0);
    brushed.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
    brushed.appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    doc.symbols.push(vectorcraft_doc::Symbol { name: "Brushed".into(), art: Arc::new(brushed), dynamic: false });
    let again = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Brushed".into(), xf: Affine::IDENTITY });
    let mut masked = rect_art(10.0, 4.0);
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(again.clone(), true)));
    let group = Node::group(NodeId(0), vec![Arc::new(masked), Arc::new(again.clone())]);
    let mut known = Known::new();
    // The group and the path in it.
    assert_eq!((group.count_with_masks(), kept_objects(&doc, &group, &mut known)), (4, 2));
    let mut kept = vec![group, again.clone()];
    leave_out_brushed(&doc, &mut kept, &mut Known::new());
    assert_eq!(kept.iter().map(Node::count_with_masks).collect::<Vec<_>>(), [2]);
    assert_eq!(kept_objects(&doc, &again, &mut known), 0);

    let mut brush = scatter_brush(100.0);
    let BrushKind::Scatter(scatter) = &mut brush.kind else { panic!("scatter brush") };
    scatter.art = again;
    let bp = line(0.0, 0.0, 1000.0, 0.0);
    assert!(scatter_places_copy(&brush, 200.0, &bp, &stroke(1.0)));
    let mut left = AMPLE;
    let mut known = Known::new();
    let made = stroke_pieces_within_objects(&doc, &brush, &bp, &stroke(1.0), &mut left, &mut known);
    assert_eq!((made.len(), left), (0, AMPLE));

    // The answer for the symbol is kept for the next stroke, and is the one every step goes by.
    let symbol = (false, "Brushed".to_string());
    assert_eq!(known.get(&symbol), Some(&true));
    known.insert(symbol, false);
    let made = stroke_pieces_within_objects(&doc, &brush, &bp, &stroke(1.0), &mut left, &mut known);
    assert!(!made.is_empty());
    assert_eq!((AMPLE.objects - left.objects, AMPLE.copied - left.copied), (made.len(), made.len()));
}

#[test]
fn contours_drawn_one_by_one_have_the_random_values_of_the_whole_path() {
    let doc = Document::new(300.0, 100.0);
    let contours = [line(0.0, 10.0, 100.0, 10.0), line(150.0, 40.0, 250.0, 60.0)];
    let mut whole = BezPath::new();
    whole.extend(contours.iter().flatten());
    let mut scatter = scatter_brush(100.0);
    let BrushKind::Scatter(sc) = &mut scatter.kind else { panic!("scatter brush") };
    (sc.size, sc.scatter) = ((50.0, 150.0), (-200.0, 200.0));
    let mut nib = calli(0.0, 50.0, 12.0);
    let BrushKind::Calligraphic(c) = &mut nib.kind else { panic!("calligraphic brush") };
    c.variation = [90.0, 0.0, 10.0];
    let bristle = Brush { name: "b".into(), kind: BrushKind::Bristle(Bristle::default()) };
    for brush in [&scatter, &nib, &bristle] {
        let mut values = ContourValues::default();
        let mut parts = vec![];
        for contour in &contours {
            parts.extend(contour_pieces(&doc, brush, &whole, contour, &stroke(1.0), &mut values));
        }
        let (parts, drawn) = (bounds(&parts), bounds(&stroke_pieces(&doc, brush, &whole, &stroke(1.0))));
        assert!(near(parts.x0, drawn.x0, 1e-6) && near(parts.y0, drawn.y0, 1e-6), "{}: {parts:?}, {drawn:?}", brush.name);
        assert!(near(parts.x1, drawn.x1, 1e-6) && near(parts.y1, drawn.y1, 1e-6), "{}: {parts:?}, {drawn:?}", brush.name);
    }
}

/// A nib of random size on a stroke with a width profile stays within `random_reach`, also when the profile
/// is wider on one side, and a profile that the brush does not use changes nothing.
#[test]
fn random_reach_holds_a_nib_that_a_width_profile_widens() {
    let doc = Document::new(300.0, 100.0);
    let mut nib = calli(0.0, 100.0, 40.0);
    let BrushKind::Calligraphic(c) = &mut nib.kind else { panic!("calligraphic brush") };
    c.variation = [0.0, 0.0, 1.0];
    let path = line(0.0, 0.0, 100.0, 0.0);
    let reach = |stroke: &StrokeLayer| random_reach(&nib, &path, stroke, Node::visual_bounds).unwrap();
    for ((left, right), used, want) in [((2.0, 2.0), true, 41.0), ((3.0, 0.0), true, 61.5), ((0.0, 3.0), true, 61.5), ((2.0, 2.0), false, 20.5)] {
        let mut s = stroke(1.0);
        s.profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, left, right), (1.0, left, right)] });
        s.brush_uses_width_profile = used;
        assert!((reach(&s) - want).abs() < 1e-9, "{left} {right} {used}: {}", reach(&s));
        let b = bounds(&stroke_pieces(&doc, &nib, &path, &s));
        let past = b.y1.max(-b.y0);
        assert!(past <= reach(&s) + 1e-6 && past > want * 0.9, "{left} {right} {used}: {past}");
    }
}

/// Wherever a path lies, and so whatever random values its stroke draws, the brush art stays within
/// `random_reach` of the path. Brushes without random values have none.
#[test]
fn random_reach_holds_the_brush_art_of_a_path_wherever_it_lies() {
    let doc = Document::new(300.0, 100.0);
    let mut scatter = scatter_brush(100.0);
    let BrushKind::Scatter(sc) = &mut scatter.kind else { panic!("scatter brush") };
    (sc.size, sc.scatter, sc.rotation) = ((50.0, 150.0), (-200.0, 200.0), (-180.0, 180.0));
    let mut nib = calli(0.0, 50.0, 12.0);
    let BrushKind::Calligraphic(c) = &mut nib.kind else { panic!("calligraphic brush") };
    c.variation = [90.0, 0.0, 10.0];
    let bristle = Brush { name: "b".into(), kind: BrushKind::Bristle(Bristle { size: 40.0, stiffness: 1.0, ..Default::default() }) };
    for brush in [&scatter, &nib, &bristle] {
        let mut most = 0.0_f64;
        for i in 0..200 {
            let y = f64::from(i);
            let path = line(0.0, y, 100.0, y);
            let reach = random_reach(brush, &path, &stroke(2.0), Node::visual_bounds).unwrap();
            let b = bounds(&stroke_pieces(&doc, brush, &path, &stroke(2.0)));
            let past = (-b.x0).max(b.x1 - 100.0).max(y - b.y0).max(b.y1 - y);
            assert!(past <= reach + 1e-6, "{} at {y}: {past} is past {reach}", brush.name);
            most = most.max(past);
        }
        let reach = random_reach(brush, &line(0.0, 0.0, 100.0, 0.0), &stroke(2.0), Node::visual_bounds).unwrap();
        assert!(most > reach * 0.6, "{}: {reach} leaves too much room around {most}", brush.name);
    }
    let path = line(0.0, 0.0, 100.0, 0.0);
    for brush in [scatter_brush(100.0), calli(0.0, 50.0, 12.0), art_brush(rect_art(10.0, 4.0), ArtScale::Stretch)] {
        assert_eq!(random_reach(&brush, &path, &stroke(2.0), Node::visual_bounds), None, "{}", brush.name);
    }
    // A brush that draws nothing reaches nowhere: along a path of one point, and with artwork that
    // paints nothing.
    let point = line(5.0, 5.0, 5.0, 5.0);
    for brush in [&scatter, &nib, &bristle] {
        assert!(stroke_pieces(&doc, brush, &point, &stroke(2.0)).is_empty(), "{}", brush.name);
        assert_eq!(random_reach(brush, &point, &stroke(2.0), Node::visual_bounds), None, "{}", brush.name);
    }
    assert_eq!(random_reach(&scatter, &path, &stroke(2.0), |_| None), None);
}

/// A small copy of a scatter brush's artwork keeps the distances of the artwork's effects, so the
/// reach holds them at full size.
#[test]
fn random_reach_holds_the_effects_of_small_scatter_copies() {
    let mut brush = scatter_brush(100.0);
    let BrushKind::Scatter(sc) = &mut brush.kind else { panic!("scatter brush") };
    sc.size = (5.0, 10.0);
    // The artwork with an effect that paints 30 pt past it on every side.
    let with_effect = |art: &Node| art.visual_bounds().map(|b| b.inflate(30.0, 30.0));
    let reach = random_reach(&brush, &line(0.0, 0.0, 100.0, 0.0), &stroke(1.0), with_effect).unwrap();
    assert!(reach >= 30.0, "{reach}");
}

#[test]
fn contours_drawn_one_by_one_share_the_limit_on_anchors() {
    let doc = Document::new(300.0, 100.0);
    let contours = [line(0.0, 10.0, 100.0, 10.0), line(150.0, 40.0, 250.0, 60.0)];
    let mut whole = BezPath::new();
    whole.extend(contours.iter().flatten());
    let bristle = Brush { name: "b".into(), kind: BrushKind::Bristle(Bristle::default()) };
    for brush in [
        scatter_brush(100.0),
        scaled_pattern(PatternFit::Stretch, false, 100.0, None, None),
        art_brush(rect_art(10.0, 4.0), ArtScale::Stretch),
        calli(0.0, 50.0, 12.0),
        bristle,
    ] {
        let draw = |anchors: usize| {
            let mut values = ContourValues { anchors, ..Default::default() };
            let before = strokes_cut();
            let drawn = contours.each_ref().map(|contour| contour_pieces(&doc, &brush, &whole, contour, &stroke(1.0), &mut values).len());
            (drawn, strokes_cut() != before)
        };
        let (all, cut) = draw(0);
        assert!(all[0] >= 1 && all[1] >= 1 && !cut, "{}: {all:?}, cut: {cut}", brush.name);
        // Room for one more piece.
        assert_eq!(draw(1_999_999), ([1, 0], true), "{}", brush.name);
        assert_eq!(with_placement_scale(8.0, || draw(1_999_999)), ([1, 0], true), "{}, enlarged", brush.name);
    }
}

/// An outline refined for an enlarged placement counts toward the limit of the stroke as others do.
#[test]
fn refined_outlines_count_their_anchors() {
    let doc = Document::new(1.0, 1.0);
    let bp = line(0.0, 0.0, 50.0, 0.0);
    for brush in [calli(0.0, 50.0, 12.0), Brush { name: "b".into(), kind: BrushKind::Bristle(Bristle::default()) }] {
        let mut values = ContourValues { anchors: 7, ..Default::default() };
        let art = with_placement_scale(8.0, || contour_pieces(&doc, &brush, &bp, &bp, &stroke(1.0), &mut values));
        assert!(!art.is_empty(), "{}", brush.name);
        assert_eq!(values.anchors, 7 + anchors(&art), "{}", brush.name);
    }
}

/// A pattern whose last corner tile reaches the limit is cut only when the path has room for more tiles.
#[test]
fn a_corner_tile_that_covers_the_path_cuts_no_stroke() {
    let doc = Document::new(1.0, 1.0);
    let mut brush = pattern_brush(PatternFit::Stretch, true);
    // The corner tile is 6 pt wide.
    let draw = |brush: &Brush, leg: f64, anchors: usize| {
        let mut bp = BezPath::new();
        bp.move_to((0.0, 0.0));
        bp.line_to((leg, 0.0));
        bp.line_to((leg, leg));
        let mut values = ContourValues { anchors, ..Default::default() };
        let before = strokes_cut();
        (contour_pieces(&doc, brush, &bp, &bp, &stroke(1.0), &mut values).len(), strokes_cut() != before)
    };
    assert_eq!([draw(&brush, 2.0, 0), draw(&brush, 2.0, 1_999_999)], [(1, false); 2]);
    assert_eq!([draw(&brush, 13.0, 0), draw(&brush, 13.0, 1_999_999)], [(3, false), (1, true)]);
    let BrushKind::Pattern(pattern) = &mut brush.kind else { panic!("pattern brush") };
    pattern.end = Some(rect_art(2.0, 4.0));
    assert_eq!([draw(&brush, 2.0, 0), draw(&brush, 2.0, 1_999_999)], [(1, false); 2]);
}

/// A stroke at its limit is cut only where a copy would have been placed.
#[test]
fn a_contour_too_short_for_a_copy_cuts_no_stroke() {
    let doc = Document::new(1.0, 1.0);
    let brush = scatter_brush(100.0);
    let cut = |length: f64| {
        let bp = line(0.0, 0.0, length, 0.0);
        let mut values = ContourValues { anchors: 2_000_000, ..Default::default() };
        let before = strokes_cut();
        assert_eq!(contour_pieces(&doc, &brush, &bp, &bp, &stroke(1.0), &mut values).len(), 0);
        strokes_cut() != before
    };
    assert_eq!([cut(0.01), cut(50.0)], [false, true]);
}

#[test]
fn a_contour_too_short_for_a_bristle_strand_cuts_no_stroke() {
    let doc = Document::new(1.0, 1.0);
    let brush = Brush { name: "b".into(), kind: BrushKind::Bristle(Bristle::default()) };
    for (length, cuts) in [(5e-7, 0), (50.0, 1)] {
        let bp = line(0.0, 0.0, length, 0.0);
        let mut values = ContourValues { anchors: 2_000_000, ..Default::default() };
        let before = strokes_cut();
        assert!(contour_pieces(&doc, &brush, &bp, &bp, &stroke(1.0), &mut values).is_empty());
        assert_eq!(strokes_cut() - before, cuts);
    }
}

/// Scatter stops at the first refused copy across all tracks.
#[test]
fn scatter_stops_after_the_first_refused_copy() {
    let doc = Document::new(1.0, 1.0);
    let brush = scatter_brush(100.0);
    let mut path = line(0.0, 0.0, 0.01, 0.0);
    for y in [10.0, 20.0, 30.0] {
        path.move_to((0.0, y));
        path.line_to((50.0, y));
    }
    let mut values = ContourValues { anchors: 2_000_000, ..Default::default() };
    let before = strokes_cut();
    assert!(contour_pieces(&doc, &brush, &path, &path, &stroke(1.0), &mut values).is_empty());
    assert_eq!(strokes_cut() - before, 1);
}

/// A calligraphic stroke records a refusal when the budget has no room for another subpath.
#[test]
fn a_calligraphic_stroke_stops_at_the_limit_on_anchors() {
    let doc = Document::new(1.0, 1.0);
    let brush = calli(30.0, 50.0, 4.0);
    let draw = |subpaths: usize| {
        let mut bp = BezPath::new();
        for i in 0..subpaths {
            let y = i as f64 * 10.0;
            bp.move_to((0.0, y));
            bp.line_to((100.0, y));
        }
        let before = strokes_cut();
        (anchors(&stroke_pieces(&doc, &brush, &bp, &stroke(1.0))), strokes_cut() != before)
    };
    let (each, _) = draw(1);
    assert_eq!(draw(50), (50 * each, false));
    let fitting = 2_000_000_usize.div_ceil(each);
    assert_eq!(draw(fitting), (fitting * each, false), "the last subpath is made whole");
    assert_eq!(draw(fitting + 3), (fitting * each, true));
}

/// Art of more than 10,000 objects is placed as often as the path asks for while it fits the limit.
#[test]
fn art_of_many_objects_is_placed_on_the_whole_path() {
    let doc = Document::new(1.0, 1.0);
    let many = Node::group(NodeId(0), (0..10_001).map(|_| Arc::new(rect_art(10.0, 4.0))).collect());
    let (few, many) = (brushes_of(&rect_art(10.0, 4.0)), brushes_of(&many));
    let bp = five_lines();
    let short = line(0.0, 0.0, 50.0, 0.0);
    for ((name, few), (_, many)) in few.into_iter().zip(many) {
        let path = if name == "art" { &bp } else { &short };
        let before = strokes_cut();
        let wanted = stroke_pieces(&doc, &few, path, &stroke(1.0)).len();
        assert_eq!((wanted, stroke_pieces(&doc, &many, path, &stroke(1.0)).len()), (5, 5), "{name}");
        assert_eq!(strokes_cut(), before, "{name}: nothing is cut");
    }
}

/// Copies of art with fewer anchors than objects take their objects off the limit.
#[test]
fn objects_without_anchors_count_toward_the_limit_of_a_stroke() {
    let doc = Document::new(1.0, 1.0);
    let instance = || Arc::new(Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Gone".into(), xf: Affine::IDENTITY }));
    let mut members = vec![Arc::new(rect_art(10.0, 4.0))];
    members.extend((0..20).map(|_| instance()));
    let [_, (_, brush), _] = brushes_of(&Node::group(NodeId(0), members));
    // An instance of a missing symbol measures 20 pt square, so the copies are 20 pt apart.
    let path = line(0.0, 0.0, 200.0, 0.0);
    let copies = |anchors: usize| {
        let mut values = ContourValues { anchors, ..Default::default() };
        contour_pieces(&doc, &brush, &path, &path, &stroke(1.0), &mut values).len()
    };
    // 22 objects and 4 anchors a copy.
    assert_eq!([copies(0), copies(2_000_000 - 44), copies(2_000_000 - 45)], [10, 2, 3]);
}

/// Refusing a piece at the caller's limit leaves the cut count alone.
#[test]
fn a_callers_limit_counts_no_cut_stroke() {
    let doc = Document::new(1.0, 1.0);
    for (name, brush) in brushes_of(&rect_art(10.0, 4.0)) {
        let before = strokes_cut();
        let mut left = 1;
        assert_eq!(stroke_pieces_within(&doc, &brush, &five_lines(), &stroke(1.0), &mut left).len(), 1, "{name}");
        assert_eq!((left, strokes_cut()), (0, before), "{name}");
    }
}

/// A brush draws nothing along a path that reaches past 1e9 pt, so a near contour of it draws nothing
/// on its own either.
#[test]
fn a_contour_of_a_path_that_reaches_too_far_draws_nothing() {
    let doc = Document::new(300.0, 100.0);
    let near = line(0.0, 10.0, 100.0, 10.0);
    let mut whole = near.clone();
    whole.extend(line(2e9, 40.0, 2e9, 60.0).iter());
    let bristle = Brush { name: "b".into(), kind: BrushKind::Bristle(Bristle::default()) };
    for brush in [scatter_brush(100.0), calli(0.0, 50.0, 12.0), bristle] {
        assert!(!stroke_pieces(&doc, &brush, &near, &stroke(1.0)).is_empty(), "{}: the contour as a path", brush.name);
        assert!(stroke_pieces(&doc, &brush, &whole, &stroke(1.0)).is_empty(), "{}: the whole path", brush.name);
        let drawn = contour_pieces(&doc, &brush, &whole, &near, &stroke(1.0), &mut ContourValues::default());
        assert!(drawn.is_empty(), "{}: the contour of the whole path", brush.name);
    }
}

#[test]
fn art_and_pattern_brushes_use_explicit_profile_sides() {
    let bp = line(0.0, 0.0, 100.0, 0.0);
    let doc = Document::new(100.0, 100.0);
    let profile = vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.5, 0.5), (1.0, 1.5, 0.5)] };
    for brush in [art_brush(rect_art(10.0, 4.0), ArtScale::Stretch), scaled_pattern(PatternFit::Stretch, false, 100.0, None, None)] {
        let mut st = stroke(1.0);
        st.profile = Some(profile.clone());
        let legacy = bounds(&stroke_pieces(&doc, &brush, &bp, &st));
        assert!(near(legacy.y0, -2.0, 0.01) && near(legacy.y1, 2.0, 0.01), "{legacy:?}");
        st.set_width_profile(Some(profile.clone()));
        let shaped = bounds(&stroke_pieces(&doc, &brush, &bp, &st));
        assert!(near(shaped.y0, -3.0, 0.01) && near(shaped.y1, 1.0, 0.01), "{shaped:?}");
        st.set_width_profile(None);
        assert_eq!(bounds(&stroke_pieces(&doc, &brush, &bp, &st)), legacy);
    }
}

/// `st` with the width points `points`, which its brush follows.
fn following(mut st: StrokeLayer, points: &[(f64, f64, f64)]) -> StrokeLayer {
    st.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: points.to_vec() }));
    st
}

/// The width points scale each side of the nib the brush draws, so a point at the stroke's own
/// weight leaves the brush's size there.
#[test]
fn a_calligraphic_stroke_follows_its_width_points_from_the_brush_size() {
    let doc = Document::new(100.0, 100.0);
    let (brush, bp) = (calli(0.0, 100.0, 10.0), line(0.0, 0.0, 100.0, 0.0));
    let plain = bounds(&stroke_pieces(&doc, &brush, &bp, &stroke(1.0)));
    let mut st = following(stroke(1.0), &[(0.0, 1.5, 0.5), (1.0, 1.5, 0.5)]);
    let sides = bounds(&stroke_pieces(&doc, &brush, &bp, &st));
    assert!(near(sides.y0, 1.5 * plain.y0, 0.05) && near(sides.y1, 0.5 * plain.y1, 0.05), "{sides:?} from {plain:?}");
    st.brush_uses_width_profile = false;
    assert_eq!(bounds(&stroke_pieces(&doc, &brush, &bp, &st)), plain, "a profile the stroke does not follow");

    let bulge = stroke_pieces(&doc, &brush, &bp, &following(stroke(1.0), &[(0.0, 1.0, 1.0), (0.5, 3.0, 3.0), (1.0, 1.0, 1.0)]));
    let (end, middle) = (half_width(&bulge, -5.0, 0.0), half_width(&bulge, 49.5, 50.5));
    assert!(near(end, 5.0, 0.1), "the end keeps the brush's size: {end}");
    assert!(near(middle, 15.0, 0.1), "the middle is three times as wide: {middle}");
}

/// A flat nib keeps its thick and thin directions under a width profile.
#[test]
fn a_width_profile_keeps_the_nibs_angle_and_roundness() {
    let doc = Document::new(100.0, 100.0);
    // Along the nib and across it, the nib at 45° counter-clockwise.
    for bp in [line(0.0, 60.0, 60.0, 0.0), line(0.0, 0.0, 60.0, 60.0)] {
        let doubled = bounds(&stroke_pieces(&doc, &calli(45.0, 20.0, 10.0), &bp, &following(stroke(1.0), &[(0.0, 2.0, 2.0), (1.0, 2.0, 2.0)])));
        let larger = bounds(&stroke_pieces(&doc, &calli(45.0, 20.0, 20.0), &bp, &stroke(1.0)));
        assert!([doubled.x0 - larger.x0, doubled.y0 - larger.y0, doubled.x1 - larger.x1, doubled.y1 - larger.y1].iter().all(|d| d.abs() < 1e-6));
    }
}

/// Under a width profile the pen still turns and flattens the nib, and no longer sizes it.
#[test]
fn a_width_profile_replaces_the_pens_size_only() {
    let doc = Document::new(1.0, 1.0);
    let bp = line(0.0, 0.0, 100.0, 0.0);
    let even = |st: StrokeLayer| following(st, &[(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)]);
    let light_to_heavy = pressed(vec![(0.0, 0.0), (1.0, 1.0)]);
    let sized = stroke_pieces(&doc, &pressure_calli(10.0, 4.0), &bp, &even(light_to_heavy.clone()));
    for x in [1.0, 99.0] {
        let half = half_width(&sized, x - 0.5, x + 0.5);
        assert!(near(half, 5.0, 0.1), "the brush's size at {x}: {half}");
    }
    let flattened = Calligraphic {
        roundness: 50.0,
        size: 10.0,
        variation: [0.0, 40.0, 0.0],
        modes: Some([Variation::Fixed, Variation::Pressure, Variation::Fixed]),
        ..Default::default()
    };
    let flattened = Brush { name: "f".into(), kind: BrushKind::Calligraphic(flattened) };
    let out = stroke_pieces(&doc, &flattened, &bp, &even(light_to_heavy));
    let (light, heavy) = (half_width(&out, 0.5, 1.5), half_width(&out, 98.5, 99.5));
    assert!(near(light, 0.5, 0.1) && near(heavy, 4.5, 0.1), "the roundness follows the pressure: {light}, {heavy}");
}

/// A size drawn at random for the stroke stays when the stroke starts to follow its width points.
#[test]
fn a_width_profile_keeps_the_strokes_random_size() {
    let c = Calligraphic {
        size: 20.0,
        variation: [0.0, 0.0, 15.0],
        modes: Some([Variation::Fixed, Variation::Fixed, Variation::Random]),
        ..Default::default()
    };
    let brush = Brush { name: "r".into(), kind: BrushKind::Calligraphic(c) };
    let (doc, bp) = (Document::new(1.0, 1.0), line(0.0, 0.0, 100.0, 0.0));
    let plain = bounds(&stroke_pieces(&doc, &brush, &bp, &stroke(1.0)));
    assert!((plain.height() - 20.0).abs() > 0.1, "the stroke drew a size of its own: {plain:?}");
    let even = bounds(&stroke_pieces(&doc, &brush, &bp, &following(stroke(1.0), &[(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)])));
    assert!(near(even.height(), plain.height(), 1e-6), "{even:?}, not {plain:?}");
}

/// Two width points at one place step the nib's size there, and on a closed path the profile runs
/// from where it starts on the path.
#[test]
fn a_calligraphic_stroke_draws_profile_steps_and_a_moved_start() {
    let doc = Document::new(100.0, 100.0);
    let brush = calli(0.0, 100.0, 10.0);
    let step = following(stroke(1.0), &[(0.0, 1.0, 1.0), (0.503, 1.0, 1.0), (0.503, 3.0, 3.0), (1.0, 3.0, 3.0)]);
    let out = stroke_pieces(&doc, &brush, &line(0.0, 0.0, 100.0, 0.0), &step);
    // Between the even samples the outline changes at the step itself.
    let (before, after) = (half_width(&out, 50.26, 50.299), half_width(&out, 50.301, 50.34));
    assert!(near(before, 5.0, 0.1) && near(after, 15.0, 0.1), "{before} then {after}");

    let (r, c) = (50.0, Point::new(50.0, 50.0));
    let ring = shapes::ellipse(Rect::new(0.0, 0.0, 2.0 * r, 2.0 * r)).to_bezpath();
    let mut st = following(stroke(1.0), &[(0.0, 1.0, 1.0), (0.25, 3.0, 3.0), (0.5, 1.0, 1.0), (1.0, 1.0, 1.0)]);
    st.profile_start = 0.5;
    let mut pts = vec![];
    for n in &stroke_pieces(&doc, &brush, &ring, &st) {
        all_points(n, &mut pts);
    }
    let ends: Vec<Point> = ring.elements().iter().filter_map(|el| if let kurbo::PathEl::CurveTo(_, _, p) = el { Some(*p) } else { None }).collect();
    let [quarter, _, three_quarters, _] = ends[..] else { panic!("four quarter arcs: {ends:?}") };
    let reach = |at: Point| {
        let along = (at - c).normalize();
        pts.iter().filter(|p| (**p - c).normalize().dot(along) > 0.9999).map(|p| p.distance(c) - r).fold(0.0, f64::max)
    };
    let (narrow, wide) = (reach(quarter), reach(three_quarters));
    assert!(near(narrow, 5.0, 0.2) && near(wide, 15.0, 0.2), "the widest point is a quarter past the profile's start: {narrow}, {wide}");
}

/// Default Tapered Stroke at 100%, 50%, and 10% Fixed width thins proportionally along a curved
/// path while tapering to points at both ends.
#[test]
fn tapered_stroke_scales_proportionally_at_100_50_and_10_percent() {
    let base = defaults().iter().find(|b| b.name == "Tapered Stroke").expect("default Tapered Stroke");
    let mut curve = BezPath::new();
    curve.move_to((0.0, 50.0));
    curve.curve_to((80.0, 36.0), (160.0, 36.0), (240.0, 50.0));
    let doc = Document::new(260.0, 100.0);
    let st = stroke(1.0);
    let thickness_at_mid = |width: f64| {
        let mut b = base.clone();
        let BrushKind::Art(a) = &mut b.kind else { panic!("art brush") };
        a.width = width;
        a.width_mode = None;
        let out = stroke_pieces(&doc, &b, &curve, &st);
        let mut pts = vec![];
        for n in &out {
            all_points(n, &mut pts);
        }
        let ys: Vec<f64> = pts.iter().filter(|p| (118.0..=122.0).contains(&p.x)).map(|p| p.y).collect();
        let lo = ys.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        hi - lo
    };
    let (w100, w50, w10) = (thickness_at_mid(100.0), thickness_at_mid(50.0), thickness_at_mid(10.0));
    assert!(w100 > w50 && w50 > w10 && w10 > 0.0, "100%={w100}, 50%={w50}, 10%={w10}");
    assert!((w50 / w100 - 0.5).abs() < 0.03, "50% is half of 100%: {w50} / {w100}");
    assert!((w10 / w100 - 0.1).abs() < 0.03, "10% is a tenth of 100%: {w10} / {w100}");
}

/// [`Brush::drawn_art`] gives the tiles of a Pattern brush that [`stroke_pieces`] makes pieces of: each
/// tile has a color of its own here. Dashes in the stroke change neither. All tiles count without a path or for a
/// stroke with an effect.
#[test]
fn drawn_art_is_the_tiles_that_the_path_takes() {
    let colors = [10, 60, 110, 160, 210].map(|gray| Color::rgb8(gray, gray, gray));
    let tile = |i: usize| {
        let look = Appearance::basic(Paint::solid(colors[i]), Paint::None, 0.0);
        Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, -2.0, 4.0, 2.0)), look)
    };
    let around = |points: [(f64, f64); 4]| {
        let mut path = BezPath::new();
        path.move_to(points[0]);
        points[1..].iter().for_each(|p| path.line_to(*p));
        path.close_path();
        path
    };
    let clockwise = around([(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]);
    let counterclockwise = around([(0.0, 0.0), (0.0, 100.0), (100.0, 100.0), (100.0, 0.0)]);
    let shallow = BezPath::from_svg("M0 0 L50 0 L100 5").unwrap();
    let doc = Document::new(1.0, 1.0);
    let auto = Some(CornerSource::AutoCentered);
    for (corners, sources) in [([true, true], None), ([true, false], None), ([false, true], None), ([false, true], auto), ([true, false], auto)] {
        let kind = BrushKind::Pattern(PatternBrush {
            side: tile(0),
            outer_corner: corners[0].then(|| tile(1)),
            inner_corner: corners[1].then(|| tile(2)),
            outer_source: sources,
            inner_source: sources,
            start: Some(tile(3)),
            end: Some(tile(4)),
            colorization: Colorization::None,
            ..Default::default()
        });
        let brush = Brush { name: "Tiles".into(), kind };
        for (what, path, ends) in [
            ("line", &line(0.0, 0.0, 100.0, 0.0), true),
            ("shallow bend", &shallow, true),
            ("clockwise", &clockwise, false),
            ("counterclockwise", &counterclockwise, false),
        ] {
            let what = format!("{what}, corners {corners:?}, {sources:?}");
            let mut n = Node::path(NodeId(0), craft_geom::PathData::from_bezpath(path), Appearance::default());
            let numbers = |n: &Node| brush.drawn_art(n, &stroke(1.0), || n.stroke_path()).into_iter().map(|(i, _)| i).collect::<Vec<_>>();
            let drawn = numbers(&n);
            assert_eq!([3, 4].map(|i| drawn.contains(&i)), [ends; 2], "{what}: the start and the end");
            let pieces = art_colors(&stroke_pieces(&doc, &brush, path, &stroke(1.0)));
            let seen: Vec<usize> = (0..5).filter(|i| pieces.iter().any(|c| c.to_hex() == colors[*i].to_hex())).collect();
            assert_eq!(drawn, seen, "{what}");
            let dash = Some(vectorcraft_doc::Dash { pattern: vec![5.0, 5.0], ..Default::default() });
            let dashed = StrokeLayer { dash, ..stroke(1.0) };
            let shown: Vec<usize> = brush.drawn_art(&n, &dashed, || n.stroke_path()).into_iter().map(|(i, _)| i).collect();
            assert_eq!(shown, seen, "{what}, with dashes");
            assert_eq!(art_colors(&stroke_pieces(&doc, &brush, path, &dashed)), pieces, "{what}, with dashes");
            // The path as a placed file that is reflected shows it, where its turns go the other way.
            let flip = Affine::scale_non_uniform(-1.0, 1.0);
            let placed = StrokeLayer { brush_placement: Some("a file".into()), brush_space: Some(Box::new(flip)), ..stroke(1.0) };
            let shown: Vec<usize> = brush.drawn_art(&n, &placed, || Some(flip * path)).into_iter().map(|(i, _)| i).collect();
            assert_eq!(shown, seen, "{what}, reflected with its file");
            assert_eq!(brush.drawn_art(&n, &stroke(1.0), || None), brush.numbered_art(), "{what}, without a path");
            n.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.zigZag".into(), params: json!({}), visible: true });
            assert_eq!(numbers(&n).len(), brush.numbered_art().len(), "{what}, with an effect");
        }
    }
}

/// An end tile whose art or frame has no width is not drawn, and [`Brush::drawn_art`] leaves it out.
#[test]
fn an_end_tile_without_a_width_is_not_among_the_drawn_art() {
    let look = |gray: u8| Appearance::basic(Paint::solid(Color::rgb8(gray, gray, gray)), Paint::None, 0.0);
    let tile = |gray: u8| Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, -2.0, 4.0, 2.0)), look(gray));
    let upright = Node::path(NodeId(0), shapes::line((0.0, -2.0).into(), (0.0, 2.0).into()), look(110));
    let thin = Some(Rect::new(1.0, -2.0, 1.0, 2.0));
    let (doc, path) = (Document::new(1.0, 1.0), line(0.0, 0.0, 100.0, 0.0));
    let n = Node::path(NodeId(0), craft_geom::PathData::from_bezpath(&path), Appearance::default());
    for (what, start, start_frame, end, end_frame, want) in [
        ("both", tile(110), None, tile(160), None, vec![0, 3, 4]),
        ("upright start", upright.clone(), None, tile(160), None, vec![0, 4]),
        ("upright end", tile(160), None, upright, None, vec![0, 3]),
        ("thin start frame", tile(110), thin, tile(160), None, vec![0, 4]),
        ("thin end frame", tile(160), None, tile(110), thin, vec![0, 3]),
    ] {
        let tiles = PatternBrush {
            side: tile(10),
            start: Some(start),
            start_frame,
            end: Some(end),
            end_frame,
            colorization: Colorization::None,
            ..Default::default()
        };
        let brush = Brush { name: "Ends".into(), kind: BrushKind::Pattern(tiles) };
        let drawn: Vec<usize> = brush.drawn_art(&n, &stroke(1.0), || Some(path.clone())).into_iter().map(|(i, _)| i).collect();
        assert_eq!(drawn, want, "{what}");
        assert_eq!(art_colors(&stroke_pieces(&doc, &brush, &path, &stroke(1.0))).len(), want.len(), "{what}: the tiles that are drawn");
    }
}

/// The tiles that a pattern brush can draw along a path hold the art that the stroke draws from them: no
/// start and end tiles on a closed path, also when its stroke has dashes, and no type.
#[test]
fn the_tiles_along_a_path_are_those_that_its_stroke_draws() {
    let gray = |gray: u8| Color::rgb8(gray, gray, gray);
    let tile = |shade: u8| {
        let look = Appearance::basic(Paint::solid(gray(shade)), Paint::None, 0.0);
        Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, -2.0, 4.0, 2.0)), look)
    };
    let label = type_art(Paint::solid(gray(200)), Paint::None);
    let tiles = PatternBrush {
        side: Node::group(NodeId(0), vec![Arc::new(tile(10)), Arc::new(label)]),
        start: Some(tile(110)),
        end: Some(tile(160)),
        colorization: Colorization::None,
        ..Default::default()
    };
    let mut doc = Document::new(1.0, 1.0);
    store(&mut doc, &[Brush { name: "Tiles".into(), kind: BrushKind::Pattern(tiles) }]);
    let closed = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
    let shades = |art: &[Node]| {
        let shade = |color: Color| match color {
            Color::Rgb { r, .. } => (r * 255.0).round() as u8,
            other => panic!("not one of the grays: {other:?}"),
        };
        let mut shades: Vec<u8> = art_colors(art).into_iter().map(shade).collect();
        shades.sort_unstable();
        shades
    };
    for (what, path, dashed, want) in [
        ("open", line(0.0, 0.0, 100.0, 0.0), false, vec![10, 110, 160]),
        ("closed", closed.clone(), false, vec![10]),
        ("closed with dashes", closed, true, vec![10]),
    ] {
        let mut stroke = stroke(1.0);
        stroke.brush = Some("Tiles".into());
        stroke.dash = dashed.then(|| vectorcraft_doc::Dash { pattern: vec![30.0, 10.0], offset: 0.0, align_corners: false });
        let lookup = BrushLookup::default();
        assert_eq!(shades(&lookup.tiles_along(&doc, &path, &stroke).unwrap()), want, "{what}: the tiles");
        let drawn = lookup.pieces_along(&doc, &path, &stroke, &mut 10_000).unwrap();
        assert_eq!(shades(&drawn), want, "{what}: the art that is drawn");
        // The opacity and the blend of the stroke are on the tiles as on the pieces.
        (stroke.opacity, stroke.blend) = (0.5, BlendMode::Multiply);
        let tiles = lookup.tiles_along(&doc, &path, &stroke).unwrap();
        let drawn = lookup.pieces_along(&doc, &path, &stroke, &mut 10_000).unwrap();
        for (art, name) in [(&tiles, "the tiles"), (&drawn, "the drawn art")] {
            let looks: Vec<_> = art.iter().map(|n| (n.opacity, n.blend, n.isolate)).collect();
            assert_eq!(looks, [(0.5, BlendMode::Multiply, true)], "{what}: {name}");
            assert_eq!(shades(art), want, "{what}: the paints of {name}");
        }
    }
}
