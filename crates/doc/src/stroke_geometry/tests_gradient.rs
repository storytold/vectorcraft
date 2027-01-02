use crate::{ArrowAlign, Arrowhead, Dash, LineCap, LineJoin, StrokeAlign, StrokeGradientMode, StrokeLayer, WidthProfile};
use craft_geom::FillRule;
use kurbo::{BezPath, Point, Shape, Vec2};
use vectorcraft_color::{Color, Gradient, GradientPaint, GradientStop, Paint};

use super::*;

fn stroke(width: f64, mode: StrokeGradientMode) -> StrokeLayer {
    let mut st = StrokeLayer::new(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default()))), width);
    st.gradient_mode = mode;
    st
}

fn poly(pts: &[(f64, f64)], closed: bool) -> BezPath {
    let mut b = BezPath::new();
    b.move_to(pts[0]);
    for p in &pts[1..] {
        b.line_to(*p);
    }
    if closed {
        b.close_path();
    }
    b
}

/// The gradient position the slices give `p` (the last slice holding it wins, as when filled).
fn param(slices: &[Slice], p: Point) -> Option<f64> {
    slices.iter().rev().find(|s| s.shape.contains(p)).map(|s| {
        let d = s.to - s.from;
        let u = if d.hypot2() > 1e-18 { ((p - s.from).dot(d) / d.hypot2()).clamp(0.0, 1.0) } else { 0.0 };
        s.span.0 + (s.span.1 - s.span.0) * u
    })
}

fn slices(bp: &BezPath, st: &StrokeLayer) -> Vec<Slice> {
    gradient_slices(bp, FillRule::NonZero, st, 0.01, 0.5, 0.0)
}

/// Every point the stroke paints (on a grid over each of its outlines) lies in a slice.
fn assert_covered(bp: &BezPath, st: &StrokeLayer) {
    let sl = slices(bp, st);
    let pieces = stroke_pieces(bp, st);
    let mut parts = vec![line_outline(&pieces.line, st, aligned_width(st, is_closed(bp)), 0.01)];
    parts.extend(pieces.heads.into_iter().map(|h| h.outline));
    for part in &parts {
        let b = part.bounding_box();
        let n = 60;
        for i in 0..=n {
            for j in 0..=n {
                let p = Point::new(b.x0 + b.width() * i as f64 / n as f64, b.y0 + b.height() * j as f64 / n as f64);
                if part.contains(p) {
                    assert!(param(&sl, p).is_some(), "{p:?} of the stroke is in no slice ({:?})", st.join);
                }
            }
        }
    }
}

#[test]
fn span_is_the_part_of_the_gradient_between_two_positions() {
    let g = Gradient::default();
    let grey = |g: &Gradient, t: f32| g.sample(t).0.to_rgb()[0];
    let s = g.span(0.25, 0.75);
    assert_eq!(s.stops.len(), 2);
    assert!((grey(&s, 0.0) - 0.75).abs() < 1e-5 && (grey(&s, 1.0) - 0.25).abs() < 1e-5);
    assert!((grey(&s, 0.5) - 0.5).abs() < 1e-5);
    // Backwards, and one colour when empty.
    let r = g.span(0.75, 0.25);
    assert!((grey(&r, 0.0) - 0.25).abs() < 1e-5 && (grey(&r, 1.0) - 0.75).abs() < 1e-5);
    let c = g.span(0.4, 0.4);
    assert!((grey(&c, 0.0) - grey(&c, 1.0)).abs() < 1e-6);
    // Stops and off-centre midpoints inside the span keep their colours.
    let mut g3 = Gradient::default();
    g3.stops.insert(1, GradientStop::new(0.5, Color::rgb(1.0, 0.0, 0.0)));
    g3.stops[0].midpoint = 0.25;
    let s3 = g3.span(0.0, 1.0);
    for t in [0.05, 0.125, 0.3, 0.5, 0.7, 0.95] {
        let (a, b) = (g3.sample(t).0.to_rgb(), s3.sample(t).0.to_rgb());
        assert!(a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4), "{t}: {a:?} vs {b:?}");
    }
}

#[test]
fn along_maps_the_length_of_the_path_in_any_direction() {
    let st = stroke(10.0, StrokeGradientMode::Along);
    for angle in [0.0f64, 37.0, 90.0, 200.0, 315.0] {
        let d = Vec2::new(angle.to_radians().cos(), angle.to_radians().sin());
        let start = Point::new(50.0, 50.0);
        let sl = slices(&poly(&[(start.x, start.y), (start.x + 100.0 * d.x, start.y + 100.0 * d.y)], false), &st);
        let n = Vec2::new(-d.y, d.x);
        for (at, across) in [(25.0, 0.0), (25.0, 4.0), (25.0, -4.0), (60.0, 2.0)] {
            let t = param(&sl, start + d * at + n * across).unwrap();
            assert!((t - at / 100.0).abs() < 1e-6, "{angle}°: {t} at {at}");
        }
        // Past the ends (under caps and arrowheads) the end colours carry on.
        assert_eq!(param(&sl, start - d * 0.3), Some(0.0));
        // The slices hug the stroke.
        assert_eq!(param(&sl, start + d * 50.0 + n * 7.0), None);
    }
    // Round a closed square: positions are fractions of its perimeter.
    let sl = slices(&poly(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)], true), &st);
    assert!((param(&sl, Point::new(50.0, 2.0)).unwrap() - 0.125).abs() < 1e-6);
    assert!((param(&sl, Point::new(102.0, 50.0)).unwrap() - 0.375).abs() < 1e-6);
    assert!((param(&sl, Point::new(101.0, -1.0)).unwrap() - 0.25).abs() < 1e-6);
}

#[test]
fn along_keeps_a_corners_colour_round_its_outside() {
    let st = stroke(20.0, StrokeGradientMode::Along);
    // Right then down: the outside of the corner is up and to the right.
    let sl = slices(&poly(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)], false), &st);
    for p in [(105.0, -5.0), (109.0, -9.0), (101.0, -8.0), (108.0, -1.0)] {
        assert!((param(&sl, p.into()).unwrap() - 0.5).abs() < 1e-6, "{p:?}");
    }
    // Inside the corner each side takes the nearest point of its own segment.
    assert!((param(&sl, Point::new(92.0, 5.0)).unwrap() - 0.46).abs() < 1e-6);
    assert!((param(&sl, Point::new(95.0, 8.0)).unwrap() - 0.54).abs() < 1e-6);
}

/// `v` turned by `a` radians, the way that takes +x to +y.
fn turned(v: Vec2, a: f64) -> Vec2 {
    Vec2::new(v.x * a.cos() - v.y * a.sin(), v.x * a.sin() + v.y * a.cos())
}

/// Along a closed path, the outside of the corner it starts at has the start color up to the
/// corner's bisector on the side the path leaves by, and the end color on the side it arrives by.
/// Outline Stroke's mesh changes there too.
#[test]
fn along_a_closed_path_the_start_and_end_colors_meet_on_the_corners_bisector() {
    let square = vec![(0.0, 0.0), (60.0, 0.0), (60.0, 60.0), (0.0, 60.0)];
    let spike = vec![(0.0, 0.0), (60.0, 20.0), (60.0, -20.0)];
    let pentagon = (0..5).map(|k| Vec2::from_angle(f64::from(k) * 1.2566) * 60.0).map(|v| (v.x, v.y)).collect::<Vec<_>>();
    for (pts, turns_sharply) in [(square, true), (spike, true), (pentagon, false)] {
        for join in [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel] {
            for profile in [None, Some(WidthProfile::taper_end())] {
                for reverse in [false, true] {
                    let mut pts = pts.clone();
                    if reverse {
                        pts[1..].reverse();
                    }
                    let mut st = stroke(30.0, StrokeGradientMode::Along);
                    (st.join, st.profile) = (join, profile.clone());
                    let bp = poly(&pts, true);
                    let corner = Point::from(pts[0]);
                    let (to_next, to_last) = (unit(Point::from(pts[1]) - corner), unit(Point::from(pts[pts.len() - 1]) - corner));
                    let outward = -unit(to_next + to_last);
                    let sl = slices(&bp, &st);
                    let quads: Vec<_> = gradient_meshes(&bp, FillRule::NonZero, &st, &Gradient::default()).iter().flat_map(|m| m.quads(2)).collect();
                    for (side, want) in [(to_next, 0.0), (to_last, 1.0)] {
                        // Just off the bisector, 5 pt out.
                        let square_to = side - outward * side.dot(outward);
                        let p = corner + outward * 5.0 + unit(square_to) * 0.5;
                        let what = format!("{join:?}, reversed {reverse}, {p:?}");
                        let got = param(&sl, p).unwrap();
                        // The corner of a gentle turn has no fan: its sides run on to the bisector.
                        let slack = if turns_sharply { 1e-9 } else { 0.02 };
                        assert!((got - want).abs() <= slack, "{what}: {got}");
                        let q = quads.iter().find(|q| poly(&q.pts.map(|v| (v.x, v.y)), true).contains(p));
                        let mesh = q.map(|q| 1.0 - f64::from(q.color.to_rgb()[0]));
                        assert!(mesh.is_some_and(|m| (m - want).abs() < 0.05), "{what}: mesh {mesh:?} of {pts:?} {profile:?}");
                    }
                }
            }
        }
    }
}

/// Across a stroke, going round a corner the color changes without a jump, whatever the join, the
/// side the stroke shows on and the way the path runs.
#[test]
fn across_has_no_jump_round_a_corner() {
    for (join, miter_limit) in [(LineJoin::Miter, 10.0), (LineJoin::Miter, 1.0), (LineJoin::Round, 10.0), (LineJoin::Bevel, 10.0)] {
        for align in [StrokeAlign::Center, StrokeAlign::Inside, StrokeAlign::Outside] {
            for reverse in [false, true] {
                let mut pts = vec![(0.0, 0.0), (60.0, 0.0), (60.0, 60.0), (0.0, 60.0)];
                if reverse {
                    pts.reverse();
                }
                let mut st = stroke(30.0, StrokeGradientMode::Across);
                (st.join, st.miter_limit, st.align) = (join, miter_limit, align);
                let sl = slices(&poly(&pts, true), &st);
                // Both the corner the path starts at and one further on.
                for corner in [pts[0], pts[1]].map(Point::from) {
                    let at = |k: i32| param(&sl, corner + Vec2::from_angle((f64::from(k) + 0.123).to_radians()) * 13.0).unwrap();
                    for k in 0..360 {
                        let (a, b) = (at(k), at(k + 1));
                        assert!((a - b).abs() < 0.012, "{join:?} {miter_limit} {align:?}, reversed {reverse}, {corner:?} at {k}°: {a} to {b}");
                    }
                }
            }
        }
    }
}

/// Across a stroke, a color runs on round the outside of a corner as the stroke's edge does: to the
/// point of a miter, in an arc round a round join, and straight from side to side over a bevel (a
/// miter past its limit too). Outline Stroke's mesh has the same colors.
#[test]
fn across_follows_the_join_the_stroke_draws() {
    for turn in [-179.98, -179.5, -170.0, -120.0, -90.0, -40.0, 40.0, 90.0, 120.0, 170.0, 179.5, 179.95, 179.98_f64] {
        let (din, dout) = (Vec2::new(1.0, 0.0), Vec2::from_angle(turn.to_radians()));
        let bp = poly(&[(-80.0, 0.0), (0.0, 0.0), (80.0 * dout.x, 80.0 * dout.y)], false);
        // From the corner square to each side, on the outside of the turn.
        let a = Vec2::new(0.0, -turn.signum());
        let b = turned(a, turn.to_radians());
        for join in [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel] {
            let mut st = stroke(30.0, StrokeGradientMode::Across);
            (st.join, st.miter_limit) = (join, 10.0);
            let sl = slices(&bp, &st);
            let quads: Vec<_> = gradient_meshes(&bp, FillRule::NonZero, &st, &Gradient::default()).iter().flat_map(|m| m.quads(4)).collect();
            for d in [4.0, 13.0] {
                // The outside of a turn to the right is on the left, where the gradient starts.
                let side = 0.5 - turn.signum() * d / 30.0;
                for f in [0.03, 0.3, 0.46, 0.7, 0.97] {
                    let v = match join {
                        LineJoin::Round => turned(a, turn.to_radians() * f),
                        // From 170° on the miter is longer than the limit.
                        LineJoin::Miter if turn.abs() < 169.0 => {
                            let tip = (turn.abs() / 2.0).to_radians().tan();
                            if f < 0.5 { a + din * (tip * 2.0 * f) } else { b - dout * (tip * 2.0 * (1.0 - f)) }
                        }
                        _ => a + (b - a) * f,
                    };
                    let p = Point::ORIGIN + v * d;
                    let got = param(&sl, p).unwrap();
                    assert!((got - side).abs() < 0.003, "{join:?} turning {turn}°, {d} out, {f} round: {got}, beside the corner {side}");
                    let q = quads.iter().find(|q| poly(&q.pts.map(|v| (v.x, v.y)), true).contains(p)).expect("in the mesh");
                    let mesh = 1.0 - f64::from(q.color.to_rgb()[0]);
                    assert!((mesh - side).abs() < 0.05, "{join:?} turning {turn}°, {d} out, {f} round: mesh {mesh} vs {side}");
                }
            }
        }
    }
}

/// A path that turns straight back on itself has a fan too, with every join.
#[test]
fn slices_cover_a_path_that_turns_straight_back() {
    let back = poly(&[(0.0, 0.0), (60.0, 0.0), (20.0, 0.0)], false);
    for mode in [StrokeGradientMode::Along, StrokeGradientMode::Across] {
        for join in [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel] {
            let mut st = stroke(12.0, mode);
            st.join = join;
            assert_covered(&back, &st);
            let meshes = gradient_meshes(&back, FillRule::NonZero, &st, &Gradient::default());
            assert_eq!(meshes.len(), 1, "{mode:?} {join:?}");
            assert!(meshes[0].is_valid(), "{mode:?} {join:?}");
        }
    }
    // Round the end, the color is the one as far from the path beside it.
    let mut st = stroke(12.0, StrokeGradientMode::Across);
    st.join = LineJoin::Round;
    let sl = slices(&back, &st);
    let (beside, round) = (param(&sl, Point::new(10.0, -4.0)).unwrap(), param(&sl, Point::new(64.0, 0.1)).unwrap());
    assert!((beside - round).abs() < 0.003, "{beside} vs {round}");
}

/// The bevel of a path that turns back by 180° or next to it has no depth to speak of. Its slices
/// keep a gradient whose ends differ in a file with two decimals, also on a slant: with no length it
/// would draw in the last color alone, and a dash's cap past the corner has the color of the side it
/// is on.
#[test]
fn a_flat_bevels_gradient_keeps_a_length() {
    for slant in [0.0, 45.0_f64] {
        for turn in [179.999, 179.99999, 180.0_f64] {
            let (din, dout) = (Vec2::from_angle(slant.to_radians()), Vec2::from_angle((slant + turn).to_radians()));
            let bp = poly(&[(-60.0 * din.x, -60.0 * din.y), (0.0, 0.0), (60.0 * dout.x, 60.0 * dout.y)], false);
            let mut st = stroke(12.0, StrokeGradientMode::Across);
            st.join = LineJoin::Bevel;
            // Flattened as `written_slices` does.
            let sl = gradient_slices(&bp, FillRule::NonZero, &st, 0.05, 0.5, 0.0);
            let written = |p: Point| ((p.x * 100.0).round(), (p.y * 100.0).round());
            assert!(sl.iter().all(|s| written(s.from) != written(s.to)), "slant {slant}°, turning {turn}°: {sl:?}");
            for y in [-4.0, 4.0] {
                let p = Point::ORIGIN + turned(Vec2::new(3.0, y), slant.to_radians());
                assert_eq!(param(&sl, p), Some(0.0), "slant {slant}°, turning {turn}°, {y}");
            }
        }
    }
}

/// The slices of a stroke drawn ten times its size reach a tenth as far past its edges, so as far
/// as others on the page, and keep the gradient on the path.
#[test]
fn the_slices_of_an_enlarged_stroke_reach_as_far_as_others_on_the_page() {
    let line = poly(&[(0.0, 0.0), (100.0, 0.0)], false);
    let st = stroke(2.0, StrokeGradientMode::Along);
    let outline = line_outline(&line, &st, 2.0, 0.01);
    let placed = kurbo::Affine::scale(10.0);
    let written = written_slices_placed(&line, FillRule::NonZero, &st, std::slice::from_ref(&outline), placed).unwrap();
    let clip = written.clip.bounding_box();
    assert!((clip.x1 - 100.0).abs() < 1e-6 && (clip.y1 - 1.0).abs() < 1e-6, "{clip:?}");
    assert!(!written.slices.is_empty());
    for (shape, paint) in &written.slices {
        let edge = shape.bounding_box().y1;
        assert!(edge > 1.0 && edge < 1.2, "{edge}");
        let Paint::Gradient(g) = paint else { panic!("a gradient") };
        let geom = g.geom.unwrap();
        for p in [geom.start, geom.end] {
            assert!((-2.0..=102.0).contains(&p.x) && p.y.abs() < 1e-6, "{p:?}");
        }
    }
}

/// On a stroke so wide that the slices' margin is little beside it, the slices of a round join reach
/// its arc all the way round, on a gentle turn too.
#[test]
fn slices_reach_the_arc_of_a_wide_round_join() {
    for turn in [6.0, 7.4, 20.0, 90.0, 179.0_f64] {
        let dout = Vec2::from_angle(turn.to_radians()) * 5000.0;
        let mut st = stroke(4000.0, StrokeGradientMode::Across);
        st.join = LineJoin::Round;
        let sl = slices(&poly(&[(-5000.0, 0.0), (0.0, 0.0), (dout.x, dout.y)], false), &st);
        for k in 1..40 {
            let edge = turned(Vec2::new(0.0, -1999.9), turn.to_radians() * f64::from(k) / 40.0);
            // The gradient starts at the stroke's edge.
            let got = param(&sl, edge.to_point());
            assert!(got.is_some_and(|t| t < 0.003), "turning {turn}°, {edge:?}: {got:?}");
        }
    }
}

/// Only the corners of a path that draw a round join take the slices of one: not the points of a
/// curve, nor any corner of a gradient along the stroke.
#[test]
fn only_round_joins_across_take_the_slices_of_an_arc() {
    let count = |bp: &BezPath, mode: StrokeGradientMode, join: LineJoin| {
        let mut st = stroke(10.0, mode);
        st.join = join;
        slices(bp, &st).len()
    };
    let zigzag = poly(&(0..200).map(|i| (f64::from(i) * 20.0, f64::from(i % 2) * 20.0)).collect::<Vec<_>>(), false);
    let (along, across) = (StrokeGradientMode::Along, StrokeGradientMode::Across);
    assert!(count(&zigzag, across, LineJoin::Round) > count(&zigzag, across, LineJoin::Miter));
    // At most one for each 7.5° of the turn, beside the leg after it.
    assert!(count(&zigzag, across, LineJoin::Round) <= 200 * 14);
    assert_eq!(count(&zigzag, along, LineJoin::Round), count(&zigzag, along, LineJoin::Bevel));
    let curve = kurbo::Circle::new((0.0, 0.0), 6.0).to_path(1e-3);
    assert_eq!(count(&curve, across, LineJoin::Round), count(&curve, across, LineJoin::Miter));
}

/// A curve flattened to a few long pieces (a small one, zoomed out) turns sharply between them but
/// has no join there: an across gradient goes round each turn in an arc, whatever the join.
#[test]
fn across_goes_round_a_sharp_turn_of_a_curve_whatever_the_join() {
    let tip = Point::new(60.0, 0.0);
    // Half a flat ellipse.
    let mut curve = BezPath::new();
    curve.move_to((0.0, -4.0));
    curve.curve_to((33.0, -4.0), (60.0, -2.2), (60.0, 0.0));
    curve.curve_to((60.0, 2.2), (33.0, 4.0), (0.0, 4.0));
    for join in [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel] {
        let mut st = stroke(10.0, StrokeGradientMode::Across);
        st.join = join;
        let sl = gradient_slices(&curve, FillRule::NonZero, &st, 2.0, 0.5, 0.0);
        for degrees in [-40.0, -22.0, 3.0, 31.0_f64] {
            let p = tip + Vec2::from_angle(degrees.to_radians()) * 3.0;
            let got = param(&sl, p).unwrap();
            assert!(((got - 0.5).abs() - 0.3).abs() < 0.003, "{join:?} at {degrees}°: {got}");
        }
    }
}

/// An Across stroke gradient runs from the stroke's left edge to its right edge, also where a width profile moves them.
#[test]
fn across_runs_from_the_left_edge_to_the_right() {
    let st = stroke(10.0, StrokeGradientMode::Across);
    // Travelling +x (y down), the left edge is up.
    let line = poly(&[(0.0, 0.0), (100.0, 0.0)], false);
    let sl = slices(&line, &st);
    for (y, want) in [(-5.0, 0.0), (-2.5, 0.25), (0.0, 0.5), (4.0, 0.9), (5.0, 1.0)] {
        assert!((param(&sl, Point::new(37.0, y)).unwrap() - want).abs() < 1e-6, "{y}");
    }
    // The same all round a curve: half way across is half way, wherever.
    let sl = slices(&kurbo::Circle::new((0.0, 0.0), 60.0).to_path(1e-3), &st);
    for k in 0..12 {
        let dir = Vec2::from_angle(k as f64 * 0.5);
        let (inner, mid) = (param(&sl, (dir * 56.0).to_point()).unwrap(), param(&sl, (dir * 60.0).to_point()).unwrap());
        assert!((mid - 0.5).abs() < 0.02 && (inner - 0.5).abs() > 0.3, "{mid} {inner}");
    }
    // With a width profile, across runs between the stroke's edges where they are.
    let mut lens = st.clone();
    lens.profile = Some(WidthProfile::lens());
    let sl = slices(&line, &lens);
    // A quarter of the way along, the lens is 0.625 as wide (its curve, #5714): its top edge is
    // 3.125 up.
    assert!(param(&sl, Point::new(25.0, -3.0)).unwrap() < 0.05);
    assert!((param(&sl, Point::new(50.0, -2.5)).unwrap() - 0.25).abs() < 0.02);
}

#[test]
fn an_aligned_stroke_spans_the_gradient_across_the_side_it_shows_on() {
    for align in [StrokeAlign::Inside, StrokeAlign::Outside] {
        for reverse in [false, true] {
            let mut st = stroke(10.0, StrokeGradientMode::Across);
            st.align = align;
            let mut pts = vec![(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)];
            if reverse {
                pts.reverse();
            }
            let sl = slices(&poly(&pts, true), &st);
            // Across the top edge: from the path to 10 pt into the side the stroke shows on.
            let dy = if align == StrokeAlign::Inside { 1.0 } else { -1.0 };
            let (at_path, far) = (param(&sl, Point::new(50.0, 0.0)).unwrap(), param(&sl, Point::new(50.0, 10.0 * dy)).unwrap());
            assert!((at_path - far).abs() > 0.99, "{align:?} {reverse}: {at_path} → {far}");
            assert!((param(&sl, Point::new(50.0, 5.0 * dy)).unwrap() - 0.5).abs() < 1e-6);
        }
    }
}

/// The gradient slices cover every point the stroke paints, with each join, caps, arrowheads, a profile and dashes.
#[test]
fn slices_cover_everything_the_stroke_paints() {
    let zig = poly(&[(0.0, 0.0), (60.0, 40.0), (0.0, 80.0), (70.0, 90.0), (75.0, 20.0)], false);
    let mut curve = BezPath::new();
    curve.move_to((0.0, 0.0));
    curve.curve_to((80.0, -60.0), (120.0, 120.0), (10.0, 60.0));
    let triangle = poly(&[(0.0, 0.0), (100.0, 0.0), (50.0, 30.0)], true);
    for mode in [StrokeGradientMode::Along, StrokeGradientMode::Across] {
        for join in [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel] {
            let mut st = stroke(12.0, mode);
            st.join = join;
            st.cap = LineCap::Square;
            assert_covered(&zig, &st);
            assert_covered(&curve, &st);
            assert_covered(&triangle, &st);
            st.start_arrow = Some(Arrowhead::Triangle);
            st.end_arrow = Some(Arrowhead::CircleOpen);
            assert_covered(&zig, &st);
            st.arrow_align = ArrowAlign::Tip;
            assert_covered(&curve, &st);
            // Teardrop, not Wave: with most profiles a dash across the zigzag's sharp corner
            // paints outside every slice (#5964). Back to Wave once that is fixed.
            st.profile = WidthProfile::preset("teardrop");
            st.dash = Some(Dash { pattern: vec![12.0, 6.0], ..Default::default() });
            assert_covered(&zig, &st);
            st.align = StrokeAlign::Outside;
            assert_covered(&triangle, &st);
        }
    }
    // Closed path with shifted profile_start covers the shifted wide region and places Across bands at shifted widths.
    let sq = poly(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)], true);
    for mode in [StrokeGradientMode::Along, StrokeGradientMode::Across] {
        let mut st = stroke(10.0, mode);
        st.profile = Some(WidthProfile::lens());
        st.profile_start = 0.25;
        assert_covered(&sq, &st);
    }
    let mut across = stroke(10.0, StrokeGradientMode::Across);
    across.profile = Some(WidthProfile::lens());
    across.profile_start = 0.375;
    let sl = slices(&sq, &across);
    // At t = 0.875 ((0, 50) midpoint of left edge, normal = (-1, 0)), shifted profile is at 0.5 (full ±5 pt width).
    assert!((param(&sl, Point::new(-2.5, 50.0)).unwrap() - 0.25).abs() < 0.05);
    assert!((param(&sl, Point::new(2.5, 50.0)).unwrap() - 0.75).abs() < 0.05);

    // Taper Start with a shifted seam keeps full incoming Across band right up to the seam step.
    let mut taper = stroke(100.0, StrokeGradientMode::Across);
    taper.profile = Some(WidthProfile::taper_start());
    taper.profile_start = 0.375;
    let sl = slices(&sq, &taper);
    // Just before the shifted seam at t = 0.375 ((100, 50) going down, normal = (1, 0)): at y = 49, x = 125 is halfway to outer edge (+50) -> param ~0.25.
    assert!((param(&sl, Point::new(125.0, 49.0)).unwrap() - 0.25).abs() < 0.05);

    // Shifted seam landing directly on a sharp corner partitions the fan cleanly without overlapping slices.
    let mut corner_seam = stroke(10.0, StrokeGradientMode::Across);
    corner_seam.profile = Some(WidthProfile::taper_start());
    corner_seam.profile_start = 0.25;
    let sl_corner = slices(&sq, &corner_seam);
    let corner_hits = sl_corner.iter().filter(|s| s.shape.contains(Point::new(102.0, -2.0))).count();
    assert_eq!(corner_hits, 1, "corner seam slices must not overlap");

    // Non-dyadic profile_start without endpoint knots still places a rib at the shifted seam and keeps incoming width.
    let mut no_ends = stroke(12.0, StrokeGradientMode::Across);
    no_ends.profile = Some(WidthProfile { points: vec![(0.2, 0.0, 0.0), (0.8, 1.0, 1.0)] });
    no_ends.profile_start = 0.1171875;
    assert_covered(&sq, &no_ends);
    // Also verify the explicit seam rib splits the Across gradient at x = 46.875 instead of averaging across 0 and 1.
    let mut no_ends_wide = stroke(100.0, StrokeGradientMode::Across);
    no_ends_wide.profile = no_ends.profile.clone();
    no_ends_wide.profile_start = 0.1171875;
    let sl_no_ends = slices(&sq, &no_ends_wide);
    assert!((param(&sl_no_ends, Point::new(45.0, -25.0)).unwrap() - 0.25).abs() < 0.05);
    let mut taper_round = stroke(12.0, StrokeGradientMode::Across);
    taper_round.profile = Some(WidthProfile::taper_start());
    taper_round.profile_start = 0.123;
    assert_covered(&sq, &taper_round);
    let mut taper_round_wide = stroke(100.0, StrokeGradientMode::Across);
    taper_round_wide.profile = taper_round.profile.clone();
    taper_round_wide.profile_start = 0.123;
    let sl_round = slices(&sq, &taper_round_wide);
    // Just before x = 0.123 * 400 = 49.2 along top edge (normal = (0, -1)): at x = 48.0, y = -25 is halfway to outer edge (-50) -> param ~0.25.
    assert!((param(&sl_round, Point::new(48.0, -25.0)).unwrap() - 0.25).abs() < 0.05);
}

/// A shifted seam on a round corner: the join the incoming width paints keeps an Across band
/// that wide, not the zero-width band after the step.
#[test]
fn across_spans_a_round_join_painted_before_a_seam_step() {
    let sq = poly(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)], true);
    let mut st = stroke(10.0, StrokeGradientMode::Across);
    st.join = LineJoin::Round;
    st.profile = Some(WidthProfile::taper_start());
    st.profile_start = 0.25;
    assert_covered(&sq, &st);
    let sl = slices(&sq, &st);
    // (103, -1) is about 3.2 pt out on the left (outer) side of the corner: about 0.18 across.
    let got = param(&sl, Point::new(103.0, -1.0)).unwrap();
    assert!(got > 0.05 && got < 0.45, "across the painted join: {got}");
    assert_eq!(sl.iter().filter(|s| s.shape.contains(Point::new(103.0, -1.0))).count(), 1, "join slices must not overlap");

    // Same step at vertex 0 (Taper End with profile_start = 0.0): outgoing width widens after the zero incoming edge.
    st.profile = Some(WidthProfile::taper_end());
    st.profile_start = 0.0;
    assert_covered(&sq, &st);
    let sl0 = slices(&sq, &st);
    let got0 = param(&sl0, Point::new(-3.0, -1.0)).unwrap();
    assert!(got0 > 0.05 && got0 < 0.45, "across the painted join at vertex 0: {got0}");
    assert_eq!(sl0.iter().filter(|s| s.shape.contains(Point::new(-3.0, -1.0))).count(), 1, "vertex 0 join slices must not overlap");
}

#[test]
fn meshes_colour_the_stroke_as_the_slices_do() {
    let g = Gradient::default();
    let shape = poly(&[(0.0, 0.0), (100.0, 0.0), (100.0, 60.0)], false);
    for mode in [StrokeGradientMode::Along, StrokeGradientMode::Across] {
        let st = stroke(10.0, mode);
        let sl = slices(&shape, &st);
        let meshes = gradient_meshes(&shape, FillRule::NonZero, &st, &g);
        assert_eq!(meshes.len(), 1);
        assert!(meshes[0].is_valid());
        let quads = meshes[0].quads(4);
        for p in [(25.0, 0.0), (40.0, -3.0), (70.0, 4.0), (100.0, 30.0), (98.0, 50.0), (103.0, 20.0)] {
            let p = Point::new(p.0, p.1);
            let want = 1.0 - param(&sl, p).unwrap();
            let q = quads.iter().find(|q| poly(&q.pts.map(|v| (v.x, v.y)), true).contains(p)).expect("in the mesh");
            let got = q.color.to_rgb()[0] as f64;
            assert!((got - want).abs() < 0.05, "{mode:?} {p:?}: mesh {got} vs {want}");
        }
    }
}

/// #5964: with ribs only at the path's corners (an Along gradient), an arrowhead whose tip sits on
/// the end of a long straight leg is covered all the way to where it can reach: the ribs that
/// reach across it run to the end of its reach, rather than narrowing from its tip towards the
/// next corner and leaving the corners of its base outside.
#[test]
fn slices_cover_an_arrowhead_on_a_long_straight_leg() {
    let zig = poly(&[(0.0, 0.0), (60.0, 40.0), (0.0, 80.0), (70.0, 90.0), (75.0, 20.0)], false);
    for profile in [None, WidthProfile::preset("lens"), WidthProfile::preset("taperStart")] {
        for align in [ArrowAlign::Tip, ArrowAlign::Extend] {
            for mode in [StrokeGradientMode::Along, StrokeGradientMode::Across] {
                let mut st = stroke(12.0, mode);
                st.start_arrow = Some(Arrowhead::Triangle);
                st.end_arrow = Some(Arrowhead::Triangle);
                st.arrow_align = align;
                st.profile = profile.clone();
                assert_covered(&zig, &st);
            }
        }
    }
}

/// 1200 copies of `path` on top of each other, more overlaps than one union takes.
fn dense(path: &BezPath) -> BezPath {
    (0..1200).flat_map(|_| path.iter()).collect()
}

/// The clip of the slices holds what every outline paints, also of outlines that can't be united: too
/// complex, too thin to clean up or wound the other way round.
#[test]
fn the_clip_of_the_slices_holds_every_outline() {
    let rect = |x0: f64, y0: f64, x1: f64, y1: f64| poly(&[(x0, y0), (x1, y0), (x1, y1), (x0, y1)], true);
    let (line, head) = (rect(0.0, -2.0, 100.0, 2.0), poly(&[(90.0, -20.0), (130.0, 0.0), (90.0, 20.0)], true));
    let (back, head_back) = (line.reverse_subpaths(), head.reverse_subpaths());
    let sliver = rect(0.0, 0.0, 200.0, 0.005);
    let mut frame = rect(90.0, -20.0, 130.0, 20.0);
    frame.extend(rect(110.0, -5.0, 120.0, 5.0).reverse_subpaths());
    let mut broken = BezPath::new();
    broken.move_to((0.0, 50.0));
    broken.line_to((f64::NAN, 50.0));
    broken.line_to((0.0, 60.0));
    broken.close_path();
    // The end of the line winds against the rest of it.
    let mut mixed = dense(&rect(0.0, -2.0, 80.0, 2.0));
    mixed.extend(rect(80.0, -2.0, 100.0, 2.0).reverse_subpaths());
    // A head at each end, with a part on the line that winds against the rest of the head.
    let mut end = dense(&rect(120.0, -20.0, 130.0, 20.0));
    end.extend(rect(90.0, -2.0, 95.0, 2.0).reverse_subpaths());
    let mut start = dense(&rect(-30.0, -20.0, -20.0, 20.0));
    start.extend(rect(10.0, -2.0, 15.0, 2.0).reverse_subpaths());
    let on_heads = vec![(-25.0, 0.0), (12.0, 0.0), (50.0, 0.0), (92.0, 0.0), (125.0, 0.0)];
    // Bars that lie apart, which cross those of the other direction too often for one union.
    let upright: BezPath = (0..1100).map(|i| 2.0 * f64::from(i)).flat_map(|x| rect(x, 0.0, x + 1.0, 2200.0)).collect();
    let level: BezPath = (0..1100).map(|i| 2.0 * f64::from(i)).flat_map(|y| rect(0.0, y, 2200.0, y + 1.0)).collect();
    // On the line alone, where both overlap, and on the head alone.
    let both = [(50.0, 0.0), (95.0, 0.0), (115.0, 0.0)];
    let rows = [
        ("both clean", vec![line.clone(), head_back.clone()], false, both.to_vec(), (50.0, 10.0)),
        ("dense line", vec![dense(&line), head.clone()], true, both.to_vec(), (50.0, 10.0)),
        ("dense line the other way", vec![dense(&back), head.clone()], true, both.to_vec(), (50.0, 10.0)),
        ("dense head", vec![line.clone(), dense(&head)], true, both.to_vec(), (50.0, 10.0)),
        ("dense head the other way", vec![line.clone(), dense(&head_back)], true, both.to_vec(), (50.0, 10.0)),
        ("both dense, opposite ways", vec![dense(&line), dense(&head_back)], true, both.to_vec(), (50.0, 10.0)),
        ("dense line, head with a hole", vec![dense(&back), frame], true, vec![(50.0, 0.0), (95.0, 0.0), (105.0, 10.0)], (115.0, 0.0)),
        ("dense line that winds both ways", vec![mixed, head.clone()], true, both.to_vec(), (50.0, 10.0)),
        ("dense heads that wind both ways", vec![line.clone(), start, end], true, on_heads, (50.0, 10.0)),
        ("clean alone, refused together", vec![upright, level], true, vec![(0.5, 1.5), (0.5, 0.5), (1.5, 0.5)], (1.5, 1.5)),
        ("line too thin to clean up", vec![sliver, head.clone()], false, vec![(50.0, 0.0025), (115.0, 0.0)], (50.0, 10.0)),
        ("one that is not finite", vec![line.clone(), broken, head_back], true, both.to_vec(), (50.0, 10.0)),
        ("one that is empty", vec![BezPath::new(), dense(&line)], true, vec![(50.0, 0.0)], (50.0, 10.0)),
        ("one alone", vec![back], false, vec![(50.0, 0.0)], (50.0, 10.0)),
    ];
    let (path, st) = (poly(&[(0.0, 0.0), (100.0, 0.0)], false), stroke(4.0, StrokeGradientMode::Along));
    let clip_of = |outlines: &[BezPath]| written_slices(&path, FillRule::NonZero, &st, outlines).expect("the gradient runs along the stroke").clip;
    for (name, outlines, refused, painted, open) in rows {
        assert_eq!(craft_pathops::try_stroke_region(&outlines).is_err(), refused, "{name}: whether the outlines can be united");
        let clip = clip_of(&outlines);
        assert!(clip.is_finite(), "{name}");
        for p in painted {
            assert!(clip.contains(p.into()), "{name}: {p:?} is painted");
        }
        assert!(!clip.contains(open.into()), "{name}: {open:?} stays open");
    }
    assert!(clip_of(&[]).elements().is_empty(), "no outline paints nothing");
}

/// The slices cover an end arrowhead on the subpath its stroke names instead of the last one.
#[test]
fn slices_cover_an_end_arrowhead_on_a_named_subpath() {
    let mut two = poly(&[(0.0, 0.0), (60.0, 40.0)], false);
    two.extend(poly(&[(0.0, 200.0), (60.0, 240.0)], false));
    for mode in [StrokeGradientMode::Along, StrokeGradientMode::Across] {
        let mut st = stroke(12.0, mode);
        st.end_arrow = Some(Arrowhead::Triangle);
        st.arrow_align = ArrowAlign::Extend;
        st.end_arrow_subpath = Some(0);
        assert_covered(&two, &st);
    }
}

/// Does the last slice holding `p` (the one filled last there) lay its gradient piece on a part of
/// the path running across the page (left or right), for a gradient in `mode`? Along, the piece
/// runs the way the path does; across, square to it.
fn painted_by_level_part(slices: &[Slice], p: Point, mode: StrokeGradientMode) -> Option<bool> {
    slices.iter().rev().find(|s| s.shape.contains(p)).map(|s| {
        let d = s.to - s.from;
        (d.x.abs() > d.y.abs()) == (mode == StrokeGradientMode::Along)
    })
}

/// #5960: where a variable-width stroke crosses itself, the later pass paints over the earlier one
/// only where the two overlap. Its slices reach as far as the stroke is wide there, not as far as
/// it is wide anywhere, so a narrow later pass leaves the wide earlier one its own colour beside it.
#[test]
fn a_narrow_pass_over_a_wide_one_paints_only_where_they_overlap() {
    // Right along y = 50, round, then down through the first leg at x = 50, near the narrow end.
    let crossing = poly(&[(0.0, 50.0), (100.0, 50.0), (100.0, 100.0), (50.0, 100.0), (50.0, 0.0)], false);
    for mode in [StrokeGradientMode::Along, StrokeGradientMode::Across] {
        let mut st = stroke(10.0, mode);
        st.profile = Some(WidthProfile::taper_end());
        let sl = slices(&crossing, &st);
        // In the first leg (about 4 pt either side of it there) but 4 pt beside the second leg,
        // which is less than 1 pt either side of itself there.
        let level = painted_by_level_part(&sl, Point::new(54.0, 52.0), mode);
        assert_eq!(level, Some(true), "{mode:?}: painted by the second leg");
        // Where the two overlap, the second leg is on top.
        let level = painted_by_level_part(&sl, Point::new(50.5, 52.0), mode);
        assert_eq!(level, Some(false), "{mode:?}: painted by the first leg");
        assert_covered(&crossing, &st);
    }
}

/// #5960: a narrow pass running close beside a wide one doesn't paint the wide one's edge.
#[test]
fn a_narrow_pass_beside_a_wide_one_leaves_its_edge_alone() {
    // Right along y = 0, then back along y = 7: the way back is the narrow end of a taper.
    let hairpin = poly(&[(0.0, 0.0), (100.0, 0.0), (100.0, 7.0), (0.0, 7.0)], false);
    let total = 207.0;
    let mut st = stroke(10.0, StrokeGradientMode::Along);
    st.profile = Some(WidthProfile::taper_end());
    let sl = slices(&hairpin, &st);
    // Half way along the first leg, 3 pt off it (it is about 3.8 pt wide there either side); the
    // way back is about 1.2 pt wide either side there, so it reaches no nearer than 5.8.
    let p = Point::new(50.0, 3.0);
    let t = param(&sl, p).expect("in a slice");
    assert!((t - 50.0 / total).abs() < 1e-6, "painted with {t}, not the first leg's {}", 50.0 / total);
    assert_covered(&hairpin, &st);
}

/// A gradient along or across a stroke that repeats or reflects runs its stops that many times
/// along (or across) it: a slice's paint, and Outline Stroke's meshes, give each point the color
/// the spread gives its place.
#[test]
fn a_spread_gradient_runs_its_stops_along_the_stroke_that_many_times() {
    use vectorcraft_color::GradientSpread;
    let bp = poly(&[(0.0, 0.0), (120.0, 0.0)], false);
    for (mode, spread) in [StrokeGradientMode::Along, StrokeGradientMode::Across]
        .into_iter()
        .flat_map(|m| [GradientSpread::Reflect, GradientSpread::Repeat].map(|s| (m, s)))
    {
        let mut st = stroke(10.0, mode);
        let g = Gradient { spread, repeats: 3, ..Gradient::default() };
        st.paint = Paint::Gradient(Box::new(GradientPaint::new(g.clone())));
        let pieces = slices(&bp, &st);
        assert!(!pieces.is_empty(), "{mode:?} {spread:?}: the stroke is painted in slices");
        for s in pieces {
            let Paint::Gradient(p) = s.paint(&g.unrolled()) else { panic!("a gradient slice") };
            let geom = p.geom.unwrap();
            for u in [0.1, 0.5, 0.9] {
                let at = s.from + (s.to - s.from) * u;
                let t = s.span.0 + (s.span.1 - s.span.0) * u;
                // Where two runs meet, Repeat's color is the next run's start or the last one's end.
                if (t * 3.0 - (t * 3.0).round()).abs() < 1e-9 {
                    continue;
                }
                let want = g.sample(g.spread_param(t) as f32).0.to_rgb();
                let got = p.gradient.sample(geom.param_at(vectorcraft_color::GradientKind::Linear, at) as f32).0.to_rgb();
                for (expected, actual) in want.into_iter().zip(got) {
                    assert!((expected - actual).abs() < 1e-3, "{mode:?} at {t}: {want:?} vs {got:?}");
                }
            }
        }
        // Outline Stroke: the mesh comes back to white where each run starts again, and reaches
        // black where each run ends, on both sides of a sharp step between runs.
        let count = |g: &Gradient, hex: &str| {
            gradient_meshes(&bp, FillRule::NonZero, &st, g).iter().flat_map(|m| m.points.iter()).filter(|p| p.color.to_hex() == hex).count()
        };
        for hex in ["#ffffff", "#000000"] {
            let (spread, pad) = (count(&g, hex), count(&Gradient::default(), hex));
            assert!(spread > pad, "{mode:?} {:?} {hex}: {spread} vs {pad}", g.spread);
        }
    }
}

/// Where a reflecting gradient turns back past a narrow last stop, Outline Stroke's mesh keeps that
/// stop's color.
#[test]
fn a_narrow_peak_where_a_reflecting_gradient_turns_back_stays_in_the_mesh() {
    use vectorcraft_color::GradientSpread;
    let bp = poly(&[(0.0, 0.0), (120.0, 0.0)], false);
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(0.995, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    for mode in [StrokeGradientMode::Along, StrokeGradientMode::Across] {
        let mut st = stroke(10.0, mode);
        let g = Gradient { spread: GradientSpread::Reflect, repeats: 100, ..Gradient::new(vectorcraft_color::GradientKind::Linear, stops.clone()) };
        st.paint = Paint::Gradient(Box::new(GradientPaint::new(g.clone())));
        let whites =
            gradient_meshes(&bp, FillRule::NonZero, &st, &g).iter().flat_map(|m| m.points.iter()).filter(|p| p.color.to_hex() == "#ffffff").count();
        // The gradient turns back at white 50 times.
        assert!(whites >= 50, "{mode:?}: {whites}");
    }
}

/// Outline Stroke's mesh across a stroke of many ribs, with a gradient of many stops repeated 100
/// times: each mesh holds at most so many points, and every run still starts on its first color.
#[test]
fn a_mesh_across_many_ribs_and_stops_stays_bounded() {
    use vectorcraft_color::GradientSpread;
    let pts: Vec<(f64, f64)> = (0..1200).map(|i| (i as f64 * 10.0, if i % 2 == 0 { 0.0 } else { 10.0 })).collect();
    let bp = poly(&pts, false);
    let stops: Vec<GradientStop> = (0..200).map(|i| GradientStop::new(i as f32 / 199.0, Color::gray(1.0 - i as f32 / 199.0))).collect();
    let g = Gradient { spread: GradientSpread::Repeat, repeats: 100, ..Gradient::new(vectorcraft_color::GradientKind::Linear, stops) };
    let mut st = stroke(4.0, StrokeGradientMode::Across);
    st.paint = Paint::Gradient(Box::new(GradientPaint::new(g.clone())));
    let meshes = gradient_meshes(&bp, FillRule::NonZero, &st, &g);
    assert!(!meshes.is_empty());
    for m in &meshes {
        assert!(m.points.len() <= super::gradient::MAX_MESH_POINTS, "{} points", m.points.len());
        // A row at the start of each of the 100 runs, on every rib, is white.
        let light = m.points.iter().filter(|p| p.color.to_rgb()[0] > 0.97).count();
        assert!(light >= 100 * (m.cols as usize + 1), "{light} light points of {}", m.points.len());
    }
    // A strip of more ribs than one mesh has room for is split into meshes that share their end
    // ribs, every rib in one of them.
    use super::gradient::rib_pieces;
    assert_eq!(rib_pieces(5, 3), [0..3, 2..5]);
    assert_eq!(rib_pieces(4, 3), [0..3, 2..4]);
    let one = rib_pieces(2, 1000);
    assert_eq!((one.len(), one.first()), (1, Some(&(0..2))));
    assert_eq!(rib_pieces(3, 0), [0..2, 1..3]);
}

/// #5960: with dashes, the ribs reach as far as the stroke gets wide within a cap's length along
/// the path, however many points lie that far: not as far as it is wide anywhere when more than
/// 256 do.
#[test]
fn a_densely_flattened_dashed_pass_beside_a_wide_one_leaves_its_edge_alone() {
    // The hairpin above, the way back in 0.01 pt steps: 500 points within a round cap's 5 pt.
    let mut pts = vec![(0.0, 0.0), (100.0, 0.0)];
    pts.extend((0..=10_000).map(|i| (100.0 - i as f64 * 0.01, 7.0)));
    let hairpin = poly(&pts, false);
    let total = 207.0;
    let mut st = stroke(10.0, StrokeGradientMode::Along);
    st.profile = Some(WidthProfile::taper_end());
    st.cap = LineCap::Round;
    st.dash = Some(Dash { pattern: vec![12.0, 6.0], ..Default::default() });
    let sl = slices(&hairpin, &st);
    let p = Point::new(50.0, 3.0);
    let t = param(&sl, p).expect("in a slice");
    assert!((t - 50.0 / total).abs() < 1e-6, "painted with {t}, not the first leg's {}", 50.0 / total);
}

/// The widest the ribs ahead reach is the widest over the points out to the first one more than
/// the window along, as a walk along the subpath finds it, open and closed.
#[test]
fn widest_ahead_is_the_widest_within_the_window() {
    let mut seed = 0x9e37_79b9_u64;
    let mut rnd = move || {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    for _ in 0..200 {
        let n = 1 + (rnd() * 40.0) as usize;
        let cover: Vec<f64> = (0..n).map(|_| rnd() * 10.0).collect();
        // Some points on top of each other.
        let seg: Vec<f64> = (0..n).map(|_| if rnd() < 0.2 { 0.0 } else { rnd() * 3.0 }).collect();
        let window = [0.0, rnd() * 5.0, rnd() * 200.0][(rnd() * 3.0) as usize];
        for closed in [false, true] {
            let got = super::gradient::widest_ahead(&cover, &seg, closed, window);
            assert_eq!(got.len(), n);
            for (i, &got) in got.iter().enumerate() {
                let (mut j, mut d, mut want) = (i, 0.0, 0.0_f64);
                for _ in 0..n {
                    let k = if closed {
                        (j + 1) % n
                    } else if j + 1 < n {
                        j + 1
                    } else {
                        break;
                    };
                    want = want.max(cover[k]);
                    d += seg[j];
                    j = k;
                    if d > window {
                        break;
                    }
                }
                assert_eq!(got, want, "n {n}, closed {closed}, window {window}, point {i}");
            }
        }
    }
}

#[test]
fn closed_profiled_gradients_cover_default_and_shifted_seams() {
    let sq = poly(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)], true);

    // Default start (0.0) with Taper Start and Taper End keeps full slice coverage on Along and Across gradients.
    for mode in [StrokeGradientMode::Along, StrokeGradientMode::Across] {
        for profile in [WidthProfile::taper_start(), WidthProfile::taper_end()] {
            let mut st = stroke(10.0, mode);
            st.profile = Some(profile);
            st.profile_start = 0.0;
            assert_covered(&sq, &st);
        }
    }

    // Shifted seam splits Across bands cleanly and keeps full slice coverage.
    let mut shifted = stroke(10.0, StrokeGradientMode::Across);
    shifted.profile = Some(WidthProfile::taper_start());
    shifted.profile_start = 0.125;
    assert_covered(&sq, &shifted);
    let solid_sl = slices(&sq, &shifted);
    let s_after = solid_sl.iter().rev().find(|s| s.shape.contains(Point::new(52.0, 0.05))).expect("slice past seam");
    assert!(s_after.from.distance(s_after.to) < 1.0, "uninterrupted stroke keeps narrow outgoing band past x=50");

    // Across gradient slices use `step_clusters` so a singleton 5e-8 before a shifted step does not widen outgoing slices.
    let mut across_sing = stroke(10.0, StrokeGradientMode::Across);
    across_sing.profile =
        Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.0625 - 5e-8, 1.0, 1.0), (0.0625, 1.0, 1.0), (0.0625, 0.4, 0.4), (1.0, 0.4, 0.4)] });
    across_sing.profile_start = 0.0625;
    let as_sl = slices(&sq, &across_sing);
    let out_sl = as_sl.iter().rev().find(|s| s.shape.contains(Point::new(51.0, 0.0))).expect("outgoing slice past (50, 0)");
    assert!((out_sl.from.distance(out_sl.to) - 4.0).abs() < 0.2, "outgoing slice past step uses 4 pt band, not 7 pt: {:?}", out_sl);
}
