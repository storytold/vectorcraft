//! A stroke paints the union of its parts: where a path turns back on a piece shorter than the
//! stroke is wide, the bands of the pieces, the joins and the caps add up and never cancel.

use crate::{Arrowhead, CustomArrowhead, Dash, LineCap, LineJoin, StrokeAlign, StrokeLayer, WidthProfile};
use craft_geom::{FillRule, PathData, SubPath};
use kurbo::{Affine, BezPath, CubicBez, ParamCurve, ParamCurveDeriv, PathSeg, Point, Rect, Shape, Vec2};
use vectorcraft_color::{Color, Paint};

use super::*;

const WIDTH: f64 = 60.0;
const TOL: f64 = 0.05;
/// How far inside its edge the stroke is checked.
const INSET: f64 = 0.3;

fn stroke(join: LineJoin, cap: LineCap) -> StrokeLayer {
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), WIDTH);
    (st.join, st.cap) = (join, cap);
    st
}

/// A width profile that keeps the stroke's whole width all along, drawn as profiles are.
fn one_width() -> Option<WidthProfile> {
    Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] })
}

fn turned(v: Vec2, degrees: f64) -> Vec2 {
    let (s, c) = degrees.to_radians().sin_cos();
    Vec2::new(v.x * c - v.y * s, v.x * s + v.y * c)
}

/// A smooth curve 150 wide, long next to the stroke's width.
fn curve() -> CubicBez {
    CubicBez::new((0.0, 0.0), (50.0, 0.0), (90.0, -50.0), (150.0, -60.0))
}

/// The smooth curve, then a piece `len` long that turns by `degrees`.
fn hook(degrees: f64, len: f64) -> BezPath {
    let c = curve();
    let d = turned(unit(c.p3 - c.p2), degrees) * len;
    let mut p = BezPath::new();
    p.move_to(c.p0);
    p.curve_to(c.p1, c.p2, c.p3);
    p.line_to(c.p3 + d);
    p
}

/// The smooth curve, then a turn back of `radius` drawn as one curve.
fn round_hook(radius: f64) -> BezPath {
    let c = curve();
    let d = unit(c.p3 - c.p2) * radius;
    let n = turned(d, 90.0);
    let mut p = BezPath::new();
    p.move_to(c.p0);
    p.curve_to(c.p1, c.p2, c.p3);
    p.curve_to(c.p3 + d * 4.0 / 3.0, c.p3 + d * 4.0 / 3.0 + n * 2.0, c.p3 + n * 2.0);
    p
}

/// `path`, one open subpath, run from its end to its start.
fn reversed(path: &BezPath) -> BezPath {
    BezPath::from_path_segments(path.segments().collect::<Vec<_>>().iter().rev().map(PathSeg::reverse))
}

/// The two directions of each path: the short piece ends the stroke, and starts it.
fn both_ways(path: BezPath) -> [BezPath; 2] {
    [reversed(&path), path]
}

/// The segments of `path`, each with where it starts along the path and how long it is, as
/// fractions of the path's length.
fn segments_along(path: &BezPath) -> Vec<(CubicBez, f64, f64)> {
    let total = path.perimeter(1e-3);
    let mut before = 0.0;
    path.segments()
        .map(|seg| {
            let len = seg.perimeter(1e-3) / total;
            before += len;
            // A line's speed is the same all along it.
            let c = match seg {
                PathSeg::Line(l) => CubicBez::new(l.p0, l.p0.lerp(l.p1, 1.0 / 3.0), l.p0.lerp(l.p1, 2.0 / 3.0), l.p1),
                _ => seg.to_cubic(),
            };
            (c, before - len, len)
        })
        .collect()
}

/// Whether `p` lies on the band of one of `segs` ([`segments_along`]): on the normal at some point
/// of the path, and nearer to it than half the width `width` gives there (by the fraction of the
/// path's length) less [`INSET`].
fn on_band(segs: &[(CubicBez, f64, f64)], p: Point, width: &dyn Fn(f64) -> f64) -> bool {
    const STEPS: usize = 120;
    for &(c, before, len) in segs {
        let speed = c.deriv();
        let side = |t: f64| (p - c.eval(t)).dot(speed.eval(t).to_vec2());
        for i in 0..STEPS {
            let (mut a, mut b) = (i as f64 / STEPS as f64, (i + 1) as f64 / STEPS as f64);
            let from = side(a);
            // Where the path has no direction (`from` is 0) there is no band.
            if from * side(b) >= 0.0 {
                continue;
            }
            for _ in 0..30 {
                let m = 0.5 * (a + b);
                if side(m) * from > 0.0 { a = m } else { b = m }
            }
            // Where the direction jumps (a cusp) the sign changes away from any normal through `p`.
            let on_normal = [a, b].iter().all(|t| (p - c.eval(*t)).dot(unit(speed.eval(*t).to_vec2())).abs() < 1e-3);
            let along = || before + len * PathSeg::Cubic(c.subsegment(0.0..a)).perimeter(1e-3) / PathSeg::Cubic(c).perimeter(1e-3);
            if on_normal && p.distance(c.eval(a)) <= width(along()) / 2.0 - INSET {
                return true;
            }
        }
    }
    false
}

/// Points on a grid over a stroke of `path`.
fn grid(path: &BezPath) -> impl Iterator<Item = Point> {
    const N: i32 = 50;
    let b = path.bounding_box().inflate(WIDTH / 2.0 + 3.0, WIDTH / 2.0 + 3.0);
    let at = |i: i32, off: f64| (f64::from(i) + off) / f64::from(N);
    (0..N).flat_map(move |i| (0..N).map(move |j| Point::new(b.x0 + b.width() * at(i, 0.37), b.y0 + b.height() * at(j, 0.41))))
}

/// The first grid point that `outline` leaves bare, all the way round it too, though it lies on
/// a segment's band.
fn bare(path: &BezPath, outline: &BezPath, width: &dyn Fn(f64) -> f64) -> Option<Point> {
    let segs = segments_along(path);
    let around = [(0.0, 0.0), (INSET, 0.0), (-INSET, 0.0), (0.0, INSET), (0.0, -INSET)];
    grid(path).find(|p| {
        let spot = around.map(|v| *p + Vec2::from(v));
        spot.iter().all(|p| outline.winding(*p) == 0) && spot.iter().all(|p| on_band(&segs, *p, width))
    })
}

/// How far `p` is from `path`.
fn away(path: &BezPath, p: Point) -> f64 {
    path.segments().map(|s| kurbo::ParamCurveNearest::nearest(&s, p, 1e-6).distance_sq).fold(f64::INFINITY, f64::min).sqrt()
}

fn joins_and_caps() -> [(LineJoin, LineCap); 4] {
    [(LineJoin::Miter, LineCap::Butt), (LineJoin::Bevel, LineCap::Round), (LineJoin::Round, LineCap::Square), (LineJoin::Round, LineCap::Butt)]
}

#[test]
fn a_short_piece_that_turns_back_leaves_no_hole_in_a_thick_stroke() {
    for degrees in [180.0, 150.0, -150.0, 100.0] {
        for path in both_ways(hook(degrees, 2.0)) {
            for (join, cap) in joins_and_caps() {
                let outline = line_outline(&path, &stroke(join, cap), WIDTH, TOL);
                assert_eq!(bare(&path, &outline, &|_| WIDTH), None, "{degrees} degrees, {join:?}, {cap:?}: {path:?}");
            }
        }
    }
}

#[test]
fn a_curve_tighter_than_the_stroke_leaves_no_hole() {
    for radius in [0.5, 6.0, 20.0] {
        for path in both_ways(round_hook(radius)) {
            for (join, cap) in joins_and_caps() {
                let outline = line_outline(&path, &stroke(join, cap), WIDTH, TOL);
                assert_eq!(bare(&path, &outline, &|_| WIDTH), None, "radius {radius}, {join:?}, {cap:?}");
            }
        }
    }
}

/// The turn back between two long runs, and curves that loop, cusp or double back on their line.
/// Each is a stroke of one width, plain and as a width profile.
#[test]
fn turns_inside_a_path_and_curves_with_cusps_leave_no_hole() {
    let paths = [
        ("zigzag", "M0 0 L100 0 L97 1 L99 3 L96 4 L180 40"),
        ("cusp", "M0 0 C40 40 0 40 40 0"),
        // x = 1000 (t − ½)³ and y = 1000 (t − ½)², which stops at its cusp.
        ("a cusp the curve stops at", "M-125 250 C125 -83.333 -125 -83.333 125 250"),
        ("near a cusp", "M0 0 C40 40.2 0 40 40 0"),
        ("near a loop", "M0 0 C39.8 40 0 40 40 0"),
        ("loop", "M0 0 C70 40 -30 40 40 0"),
        ("wave", "M0 0 C30 -40 10 40 40 0"),
        ("a handle on its end", "M0 0 C0 0 10 14 2 20"),
        ("turns both ways from a corner", "M0 0 C0.45 0.16 5.6 0 0 20.7 C0.45 20.9 5.6 20.7 0 41.5"),
        ("a tight curve after a long one", "M0 0 C15 0 3.8 -2.7 27.5 -10.7 C42.6 -10.7 31.3 -13.3 55 -21.3"),
        ("a swing that ends in a wide turn", "M0 0 C0 5.2 -2.5 -3.2 -8.5 -8.1 C-8.5 -2.9 -11 -11.3 -17 -16.2"),
        (
            "short curves that turn back nearly along their line",
            "M0,0 C0.35946887442542697,0.5592427755095989 0.22360870238819344,0.3385599755464181 -0.18244079616590114,-0.3089139741418832 C0.17702807825952582,0.2503288013677157 0.0411679062222923,0.029646001404534883 -0.3648815923318023,-0.6178279482837664",
        ),
    ];
    for (name, svg) in paths {
        for path in both_ways(BezPath::from_svg(svg).unwrap()) {
            for profile in [None, one_width()] {
                let mut st = stroke(LineJoin::Miter, LineCap::Butt);
                st.profile = profile;
                let outline = line_outline(&path, &st, WIDTH, TOL);
                assert_eq!(bare(&path, &outline, &|_| WIDTH), None, "{name}, profile {:?}: {path:?}", st.profile);
            }
        }
    }
    // A curve that doubles back along a line: round where it turns.
    let folded = BezPath::from_svg("M0 0 C120 0 -40 0 60 0").unwrap();
    let outline = line_outline(&folded, &stroke(LineJoin::Miter, LineCap::Butt), WIDTH, TOL);
    assert_eq!(bare(&folded, &outline, &|_| WIDTH), None);
}

/// With round joins and caps the stroke is everything within half its width of the path, and
/// nothing farther away.
#[test]
fn a_round_stroke_is_everything_near_its_path_and_nothing_else() {
    for path in [hook(180.0, 2.0), hook(150.0, 2.0), round_hook(0.5), round_hook(6.0)].into_iter().flat_map(both_ways) {
        let outline = line_outline(&path, &stroke(LineJoin::Round, LineCap::Round), WIDTH, TOL);
        for p in grid(&path) {
            let (away, painted) = (away(&path, p), outline.winding(p) != 0);
            assert!(painted || away > WIDTH / 2.0 - INSET, "bare at {p:?}, {away} from {path:?}");
            assert!(!painted || away < WIDTH / 2.0 + INSET, "painted at {p:?}, {away} from {path:?}");
        }
    }
}

/// The stroke of `path` with round caps and joins, at each of `tols`, is everything within half of
/// `width` from the path and nothing beyond.
fn assert_round_stroke_is_whole(path: &BezPath, width: f64, tols: &[f64]) {
    let style = kurbo::Stroke::new(width).with_caps(kurbo::Cap::Round).with_join(kurbo::Join::Round);
    let outlines: Vec<_> = tols.iter().map(|tol| (tol, expand(path, &style, *tol))).collect();
    let area = path.bounding_box().inflate(width / 2.0, width / 2.0);
    for (i, j) in (0..24).flat_map(|i| (0..12).map(move |j| (i, j))) {
        let p = Point::new(area.x0 + area.width() * (f64::from(i) + 0.37) / 24.0, area.y0 + area.height() * (f64::from(j) + 0.41) / 12.0);
        let away = away(path, p);
        for (tol, outline) in &outlines {
            let (painted, slack) = (outline.winding(p) != 0, 3.0 * *tol + 0.005 * width);
            assert!(painted || away > width / 2.0 - slack, "bare at {p:?}: {} at {width}, {tol}", path.to_svg());
            assert!(!painted || away < width / 2.0 + slack, "painted at {p:?}: {} at {width}, {tol}", path.to_svg());
        }
    }
}

/// A curve has no speed where its handle sits on its end point, and turns sharply next to a handle
/// that is almost there. Its stroke is whole at every weight and tolerance, at either end.
#[test]
fn a_handle_on_or_next_to_its_end_point_keeps_the_whole_stroke() {
    let curves = [
        [(70.0, 175.0), (124.0, 186.0), (134.0, 176.0)],
        [(57.0, 158.0), (188.0, 161.0), (206.0, 139.0)],
        [(40.0, 125.0), (128.0, 123.0), (147.0, 114.0)],
        [(55.0, 197.0), (190.0, 174.0), (205.0, 214.0)],
        // The other handle is nearly there too.
        [(55.0, 197.0), (205.006, 214.008), (205.0, 214.0)],
    ];
    let handles = [(0.0, 0.0), (0.0, -1e-5), (-1e-4, 1e-4), (3e-4, -6e-4)];
    for ([p0, p1, p3], handle) in curves.into_iter().flat_map(|c| handles.map(|h| (c, h))) {
        let at_end = CubicBez::new(p0.into(), p1.into(), Point::from(p3) + Vec2::from(handle), p3.into());
        let at_both = CubicBez::new(p0.into(), Point::from(p0) - Vec2::from(handle), Point::from(p3) + Vec2::from(handle), p3.into());
        let far = Affine::translate((1e4, 1e4)) * at_end;
        for path in [at_end, at_both, far].into_iter().flat_map(|c| both_ways(BezPath::from_path_segments([PathSeg::Cubic(c)].into_iter()))) {
            for width in [2.0, 8.0, 12.0, 24.0] {
                assert_round_stroke_is_whole(&path, width, &[0.2, 0.05, 0.01, 0.001, 1e-4]);
            }
        }
    }
}

/// With both handles next to one end, rounding can leave a part of the curve as a single point, which
/// has no direction (the first two curves), or the curve is straight but for its last turn (the third).
#[test]
fn two_handles_next_to_one_end_point_keep_the_whole_stroke() {
    for (svg, width, tol) in [
        ("M1010.468 1129.661 C1197.717107 1057.206115 1197.713 1057.209 1197.713 1057.209", 24.0, 1e-3),
        ("M1117.097 1086.232 C1093.980518 1179.073528 1093.982 1179.071 1093.982 1179.071", 8.0, 1e-3),
        ("M120.064 162.06 C96.45596 102.508896 96.45679 102.510934 96.45679 102.510934", 8.0, 0.1),
    ] {
        for path in both_ways(BezPath::from_svg(svg).unwrap()) {
            assert_round_stroke_is_whole(&path, width, &[tol]);
        }
    }
}

/// A turn next to an end point sweeps the stroke's inner side too, which nothing else covers on a
/// curve shorter than half the stroke's width, and nothing behind a butt cap that it doesn't turn
/// through. The tolerance doesn't change that.
#[test]
fn a_turn_next_to_an_end_point_sweeps_what_the_curve_does_at_every_tolerance() {
    // Each leaves (0, 0) down the page and turns to the right at once, the short way.
    let curves = [
        "M0 0 C0 0 0 0.015 20 0",
        "M0 0 C0 0 0 0.005 20 0",
        "M0 0 C0 0.001 0 0 20 0",
        "M0 0 C0 0.001 0.004 -0.003 20 0",
        "M0 0 C0 0.0019 -0.02 -0.02 20 0",
    ];
    for svg in curves {
        for path in both_ways(BezPath::from_svg(svg).unwrap()) {
            for tol in [0.25, 0.01, 0.005, 0.001] {
                let outline = expand(&path, &kurbo::Stroke::new(WIDTH).with_caps(kurbo::Cap::Butt), tol);
                let painted = [(25.0, -5.0), (15.0, -20.0), (-8.0, 20.0), (-8.0, -20.0), (-20.0, -8.0)].map(|p| outline.winding(p.into()) != 0);
                assert_eq!(painted, [true, true, true, false, false], "{} at {tol}", path.to_svg());
            }
        }
    }
    // This one turns to 0.95 radians and back at once. The point is on the normal at 0.885.
    let swing = BezPath::from_svg("M0 0 C0.0000085 0.00000025 -0.0054 0.00031 3.8 0").unwrap();
    for path in both_ways(swing) {
        let outline = expand(&path, &kurbo::Stroke::new(WIDTH).with_caps(kurbo::Cap::Butt), 0.01);
        assert_ne!(outline.winding(Point::new(-19.35, 15.83)), 0, "{}", path.to_svg());
    }
}

/// A butt cap at such an end is where the curve ends, however long the curve is.
#[test]
fn a_butt_cap_by_a_handle_on_its_end_point_reaches_the_end_of_a_long_curve() {
    // Leaves (0, 0) straight down and reaches (scale, scale) along the x axis.
    let curve = CubicBez::new((0.0, 0.0), (0.0, 1.0), (1.0, 1.0), (1.0, 1.0));
    for scale in [1e2, 1e4, 1e6] {
        for path in both_ways(BezPath::from_path_segments([PathSeg::Cubic(Affine::scale(scale) * curve)].into_iter())) {
            for (width, tol) in [(0.1, 0.1), (0.1, 0.01), (12.0, 0.01)] {
                let outline = expand(&path, &kurbo::Stroke::new(width).with_caps(kurbo::Cap::Butt), tol);
                let half = width / 2.0;
                for corner in [(half, 0.0), (-half, 0.0), (scale, scale - half), (scale, scale + half)] {
                    let off = away(&outline, corner.into());
                    assert!(off <= tol, "the corner {corner:?} is {off} from the outline at {width}, {tol}: {}", path.to_svg());
                }
            }
        }
    }
}

/// The corner after such a curve is filled along its outer edge up to the miter point, wherever the
/// path lies.
#[test]
fn a_corner_after_a_handle_on_its_end_point_reaches_its_miter_point() {
    let path = BezPath::from_svg("M-65.008 -22.055 C-19.928 -58.119 55.789 -49.563 55.789 -49.563 C55.789 -49.563 25.536 -34.825 0 0").unwrap();
    let corner = Vec2::new(55.789, -49.563);
    let (to, from) = (unit(corner - Vec2::new(-19.928, -58.119)), unit(corner - Vec2::new(25.536, -34.825)));
    let style = kurbo::Stroke::new(28.382).with_caps(kurbo::Cap::Butt).with_join(kurbo::Join::Miter).with_miter_limit(4.0);
    // Both edges run along their direction from the corner: they meet along the sum of the two.
    let tip = (to + from) * (14.191 / to.cross(from).abs());
    let edge = tip - to * tip.dot(to);
    for i in 0..100 {
        let at = Vec2::new(f64::from(i) * 3.7093, f64::from(i) * 2.1181);
        for tol in [0.2, 0.05, 0.01] {
            let outline = expand(&(Affine::translate(at) * &path), &style, tol);
            for (along, out, painted) in [(0.1, 0.9, true), (0.2, 0.9, true), (1.0, 0.9, true), (0.5, 1.1, false)] {
                let p = at + corner + edge.lerp(tip, along) * out;
                assert_eq!(outline.winding(p.to_point()) != 0, painted, "{along} along the edge, {out} of the way out, at {at:?}, {tol}");
            }
        }
    }
}

/// A path that goes straight back on itself is round past its turn, whichever way it runs.
#[test]
fn a_round_join_is_past_the_end_of_an_exact_reversal() {
    let path = BezPath::from_svg("M100 0 L0 0 L10 0").unwrap();
    for (turn, beyond) in [(0.0, (-20.0, 1.0)), (90.0, (-1.0, -20.0)), (180.0, (20.0, -1.0)), (270.0, (1.0, 20.0))] {
        let path = Affine::rotate(f64::to_radians(turn)) * &path;
        let outline = line_outline(&path, &stroke(LineJoin::Round, LineCap::Butt), WIDTH, TOL);
        assert_ne!(outline.winding(beyond.into()), 0, "turned by {turn}");
        assert_eq!(bare(&path, &outline, &|_| WIDTH), None, "turned by {turn}");
    }
}

/// A curve far smaller than its stroke that doubles back still draws its round turn.
#[test]
fn a_tiny_curve_that_doubles_back_is_round_where_it_turns() {
    let c = CubicBez::new((0.0, 0.0), (8e-7, 0.0), (8e-7, 0.0), (1e-7, 0.0));
    let path = BezPath::from_path_segments([PathSeg::Cubic(c)].into_iter());
    let outline = line_outline(&path, &stroke(LineJoin::Miter, LineCap::Butt), WIDTH, TOL);
    assert_ne!(outline.winding(Point::new(20.0, 1.0)), 0);
    assert_eq!(outline.winding(Point::new(-1.0, 1.0)), 0);
}

/// A short curve that doubles back on its line paints the round end past its turn at any angle, and
/// nothing behind its start.
#[test]
fn a_short_fold_paints_the_same_at_any_angle() {
    for svg in ["M0 0 C0.8 0 0.8 0 0.1 0", "M0 0 C0.9 0 0.7 0 0.1 0"] {
        let folded = BezPath::from_svg(svg).unwrap();
        for degrees in (0..360).step_by(7) {
            let turn = Affine::rotate(f64::from(degrees).to_radians());
            let outline = line_outline(&(turn * &folded), &stroke(LineJoin::Miter, LineCap::Butt), WIDTH, TOL);
            assert_ne!(outline.winding(turn * Point::new(20.0, 1.0)), 0, "past the turn of {svg}, at {degrees} degrees");
            assert_eq!(outline.winding(turn * Point::new(-1.0, 1.0)), 0, "behind the start of {svg}, at {degrees} degrees");
        }
    }
}

/// A curve that turns back a hair off its line, more than rounding puts it there, makes a tight
/// turn.
#[test]
fn a_hair_off_its_line_is_a_tight_turn() {
    let st = stroke(LineJoin::Miter, LineCap::Butt);
    for (svg, tight) in [("M0 0 C1000 0 1000 5e-7 0 5e-7", true), ("M0 0 C1000 0 1000 0 0 0", false)] {
        assert_eq!(has_inner_lobe(&BezPath::from_svg(svg).unwrap(), &st, WIDTH, TOL), tight, "{svg}");
    }
}

/// A width profile far wider than any page takes a bounded number of points.
#[test]
fn a_huge_width_profile_takes_a_bounded_number_of_points() {
    let path = BezPath::from_svg("M0 0 C30 -40 10 40 40 0").unwrap();
    for factor in [1e6, 1e12] {
        let mut st = stroke(LineJoin::Miter, LineCap::Butt);
        st.profile = Some(WidthProfile { points: vec![(0.0, factor, 1.0), (1.0, 1.0, factor)] });
        let n = line_outline(&path, &st, WIDTH, TOL).elements().len();
        assert!(n < 10_000, "{n} elements at {factor}");
    }
}

/// A dash that takes in a short turn back is a stroke like any other.
#[test]
fn a_dash_over_a_short_turn_back_leaves_no_hole() {
    for path in both_ways(round_hook(0.5)) {
        let mut st = stroke(LineJoin::Miter, LineCap::Butt);
        let pattern = crate::Dash { pattern: vec![30.0, 10.0, 400.0, 10.0], offset: 0.0, align_corners: false };
        let dashes = dash(&path, &pattern).unwrap().path;
        st.dash = Some(pattern);
        let outline = line_outline(&path, &st, WIDTH, TOL);
        assert_eq!(bare(&dashes, &outline, &|_| WIDTH), None);
        // The same dashes given to `expand` in the stroke's style.
        let style = style(&st, WIDTH).with_dashes(0.0, [30.0, 10.0, 400.0, 10.0]);
        assert_eq!(bare(&dashes, &expand(&path, &style, TOL), &|_| WIDTH), None);
    }
}

/// Strokes with a width profile, one width all along and one that changes.
#[test]
fn a_short_turn_back_leaves_no_hole_in_a_stroke_with_a_width_profile() {
    let taper = |t: f64| WIDTH * (1.0 - 0.3 * t);
    for path in [hook(180.0, 2.0), hook(150.0, 2.0), round_hook(0.5), round_hook(6.0)].into_iter().flat_map(both_ways) {
        for (join, cap) in joins_and_caps() {
            let mut st = stroke(join, cap);
            st.profile = one_width();
            let outline = line_outline(&path, &st, WIDTH, TOL);
            assert_eq!(bare(&path, &outline, &|_| WIDTH), None, "one width, {join:?}, {cap:?}: {path:?}");
            st.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.7, 0.7)] });
            let outline = line_outline(&path, &st, WIDTH, TOL);
            // The profile eases between its two widths: a little less than the straight taper.
            assert_eq!(bare(&path, &outline, &|t| taper(t) - 4.0), None, "tapered, {join:?}, {cap:?}: {path:?}");
        }
    }
}

/// Outline Stroke and the writers of filled outlines paint the same area.
#[test]
fn outlined_and_written_strokes_have_no_hole_at_a_short_turn_back() {
    for path in both_ways(hook(180.0, 2.0)).into_iter().chain(both_ways(round_hook(0.5))) {
        let mut st = stroke(LineJoin::Miter, LineCap::Butt);
        let region = outline_region(&PathData::from_bezpath(&path), FillRule::NonZero, &st).to_bezpath();
        assert_eq!(bare(&path, &region, &|_| WIDTH), None, "Outline Stroke");
        st.profile = one_width();
        let WrittenShape::Fill(fills) = for_writer(&path, FillRule::NonZero, &st).shape else { panic!("a profile is written as outlines") };
        assert_eq!(bare(&path, &fills[0], &|_| WIDTH), None, "written");
    }
}

/// An aligned stroke with a width profile is written as the one path of Outline Stroke, which
/// needs no clip to its side.
#[test]
fn an_aligned_profile_stroke_is_written_as_its_outline_region() {
    let path = Rect::new(0.0, 0.0, 300.0, 200.0).to_path(TOL);
    for align in [StrokeAlign::Inside, StrokeAlign::Outside] {
        let mut st = stroke(LineJoin::Miter, LineCap::Butt);
        (st.profile, st.align) = (one_width(), align);
        let written = for_writer(&path, FillRule::NonZero, &st);
        let WrittenShape::Fill(fills) = &written.shape else { panic!("a profile is written as outlines") };
        assert_eq!(*fills, [outline_region(&PathData::from_bezpath(&path), FillRule::NonZero, &st).to_bezpath()], "{align:?}");
        assert_eq!(written.side, None, "{align:?}");
        let inside = fills[0].contains(Point::new(150.0, 10.0));
        assert_eq!((inside, fills[0].contains(Point::new(150.0, -10.0))), (align == StrokeAlign::Inside, align == StrokeAlign::Outside));
    }
    // Two rectangles wound the same way: the inner one is a hole only under the even-odd rule,
    // and an inside stroke keeps to the area the path's own rule fills.
    let mut ring = Rect::new(0.0, 0.0, 300.0, 200.0).to_path(TOL);
    ring.extend(Rect::new(100.0, 50.0, 200.0, 150.0).to_path(TOL));
    let mut st = stroke(LineJoin::Miter, LineCap::Butt);
    (st.profile, st.align) = (one_width(), StrokeAlign::Inside);
    for (rule, painted) in [(FillRule::NonZero, true), (FillRule::EvenOdd, false)] {
        let WrittenShape::Fill(fills) = for_writer(&ring, rule, &st).shape else { panic!("a profile is written as outlines") };
        assert_eq!(fills[0].contains(Point::new(105.0, 100.0)), painted, "{rule:?}: just inside the inner rectangle");
        assert!(fills[0].contains(Point::new(95.0, 100.0)), "{rule:?}: just outside the inner rectangle");
    }
}

/// A profile stroke whose line can't be united is written as the line's own outline: with its
/// arrowhead on an open path, and clipped to its side on a closed one.
#[test]
fn a_profile_stroke_too_complex_to_unite_is_written_with_its_line() {
    // Back and forth over a 100 × 30 area: every run's outline overlaps hundreds of others.
    let mut open = BezPath::new();
    open.move_to(Point::ZERO);
    for i in 1..=6_000 {
        open.line_to((if i % 2 == 0 { 0.0 } else { 100.0 }, 0.005 * f64::from(i)));
    }
    let mut closed = open.clone();
    closed.close_path();
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
    st.profile = one_width();
    for (path, head, align) in [(open, true, StrokeAlign::Center), (closed, false, StrokeAlign::Inside)] {
        st.end_arrow = head.then_some(crate::Arrowhead::Triangle);
        st.align = align;
        let width = aligned_width(&st, align != StrokeAlign::Center);
        let body = line_outline(&stroke_pieces(&path, &st).line, &st, width, OUTLINE_TOL);
        assert!(craft_pathops::stroke_region(&[body]).is_empty(), "{align:?}: the line is too complex to unite");
        let written = for_writer(&path, FillRule::NonZero, &st);
        let WrittenShape::Fill(fills) = &written.shape else { panic!("a profile is written as outlines") };
        assert_eq!(fills.len(), if head { 2 } else { 1 }, "{align:?}");
        for y in [1.0, 15.0, 29.0] {
            assert!(fills[0].contains(Point::new(50.0, y)), "{align:?}: the line paints the path at y = {y}");
        }
        assert_eq!(written.side, (align != StrokeAlign::Center).then_some(align));
    }
}

/// A line too thin for the outline to keep is still written, with its arrowhead.
#[test]
fn a_sliver_line_is_written_with_its_arrowhead() {
    let mut path = BezPath::new();
    path.move_to(Point::ZERO);
    path.line_to((200.0, 0.0));
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 0.005);
    st.end_arrow = Some(crate::Arrowhead::Triangle);
    let body = line_outline(&stroke_pieces(&path, &st).line, &st, st.width, OUTLINE_TOL);
    assert!(!body.elements().is_empty() && craft_pathops::stroke_region(&[body]).is_empty(), "the line is a sliver");
    let region = outline_region(&PathData::from_bezpath(&path), FillRule::NonZero, &st);
    assert!(!region.is_empty(), "the arrowhead is kept");
    let WrittenShape::Fill(fills) = for_writer(&path, FillRule::NonZero, &st).shape else { panic!("an arrowed line is written as outlines") };
    assert_eq!(fills.len(), 2, "the line, then the head");
    assert!(fills[0].bounding_box().width() > 150.0, "{:?}", fills[0].bounding_box());
}

/// An outside stroke on an even-odd path paints its hole. When the hole is too narrow for the
/// side Boolean to keep, the stroke is written as the line's own outline with its side clip.
#[test]
fn an_aligned_stroke_keeps_its_clip_when_the_side_boolean_drops_a_contour() {
    let mut path = Rect::new(0.0, 0.0, 300.0, 200.0).to_path(TOL);
    path.extend(Rect::new(50.0, 100.0, 250.0, 100.004).to_path(TOL));
    let hole = Point::new(150.0, 100.002);
    let mut st = stroke(LineJoin::Miter, LineCap::Butt);
    (st.profile, st.align) = (one_width(), StrokeAlign::Outside);
    let region = try_outline_region(&PathData::from_bezpath(&path), FillRule::EvenOdd, &st).map(|r| r.to_bezpath());
    assert!(region.is_ok_and(|r| !r.elements().is_empty() && !r.contains(hole)), "the outline leaves out the hole");
    let written = for_writer(&path, FillRule::EvenOdd, &st);
    let WrittenShape::Fill(fills) = &written.shape else { panic!("a profile is written as outlines") };
    assert_eq!(written.side, Some(StrokeAlign::Outside));
    assert!(fills[0].contains(hole), "the line's outline covers the hole");
}

/// A body with more overlapping segment pairs than the union limit still spans the path when
/// an arrowhead is present.
#[test]
fn a_complex_stroke_with_an_arrowhead_keeps_its_body() {
    let mut path = BezPath::new();
    path.move_to(Point::ZERO);
    for i in 1..=30_000 {
        let x = 2.0 * f64::from(i);
        path.curve_to((x - 1.5, 20.0), (x - 0.5, -20.0), (x, 0.0));
    }
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
    st.end_arrow = Some(crate::Arrowhead::Triangle);
    st.arrow_align = crate::ArrowAlign::Extend;
    let region = outline_region(&PathData::from_bezpath(&path), FillRule::NonZero, &st).to_bezpath();
    let bounds = region.bounding_box();
    assert!(bounds.x0 < 2.0 && bounds.x1 >= 60_000.0, "the body spans the path: {bounds:?}");
    for x in [2.0, 30_000.0, 59_998.0] {
        assert!(region.contains(Point::new(x, 0.0)), "the body paints the path at x = {x}");
    }
}

/// The outline of an arrowed scallop ring paints the ring and reaches the arrowhead tip.
#[test]
fn a_heavily_scalloped_ring_with_an_arrowhead_keeps_its_body() {
    let path = scallops(DENSE_SCALLOPS, 50.0, false);
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 20.0);
    assert_needs_pieces(&path, &st);
    st.end_arrow = Some(crate::Arrowhead::Triangle);
    st.arrow_align = crate::ArrowAlign::Extend;
    let path_data = PathData::from_bezpath(&path);
    let path = path_data.to_bezpath();
    let pieces = stroke_pieces(&path, &st);
    let head = &pieces.heads[0];
    // Sample just inside the tip because the tip itself is on the boundary.
    let near_tip = head.tip - head.dir;
    let region = outline_region(&path_data, FillRule::NonZero, &st).to_bezpath();
    assert_scallop_ring_anchors_painted(&path, &region);
    assert!(region.contains(near_tip), "the outline paints the arrowhead near its tip at {near_tip:?}");
}

/// A ring of `n` scallops around the origin, `r` in radius: each scallop is a curve to the next
/// point of the ring that bulges 6 points outward and crosses its neighbors, as heavily scalloped
/// art does.
fn scallops(n: u32, r: f64, closed: bool) -> BezPath {
    let at = |i: u32| {
        let (s, c) = (std::f64::consts::TAU * f64::from(i) / f64::from(n)).sin_cos();
        (Point::new(r * c, r * s), Vec2::new(c, s), Vec2::new(-s, c))
    };
    let mut path = BezPath::new();
    path.move_to(at(0).0);
    for i in 0..if closed { n } else { n - 1 } {
        let ((p, out, along), (q, out2, _)) = (at(i), at((i + 1) % n));
        path.curve_to(p + out * 6.0 - along * 3.6, q + out2 * 6.0 + along * 3.6, q);
    }
    if closed {
        path.close_path();
    }
    path
}

/// Outline Stroke's region of a 20 point stroke along `path`, a scallop ring of radius 50: it
/// paints sampled anchors and a point 9 points to either side of each, and nothing at the ring's
/// center or well outside it.
fn assert_scallop_ring_outlined(path: &BezPath) {
    let st = StrokeLayer::new(Paint::solid(Color::BLACK), 20.0);
    assert_needs_pieces(path, &st);
    let region = outline_region(&PathData::from_bezpath(path), FillRule::NonZero, &st).to_bezpath();
    assert!(!region.elements().is_empty(), "the stroke is outlined");
    assert_scallop_ring_anchors_painted(path, &region);
    assert!(!region.contains(Point::ZERO), "the ring's center stays open");
    assert!(!region.contains(Point::new(80.0, 0.0)), "nothing is painted well outside the ring");
}

/// Scallops in a ring dense enough that neither the whole outline of a 20 point stroke nor kurbo's
/// compact outline cleans in one sweep.
const DENSE_SCALLOPS: u32 = 2000;

/// Neither the whole outline of `st` along `path` nor the compact outline cleans in one sweep, so
/// [`outline_region`] has to unite pieces.
fn assert_needs_pieces(path: &BezPath, st: &StrokeLayer) {
    let whole = line_outline(path, st, st.width, OUTLINE_TOL);
    assert!(craft_pathops::stroke_region(&[whole]).is_empty(), "the whole outline is past one sweep's budget");
    let compact = outline_by(plain_outline, path, st, st.width, OUTLINE_TOL, false);
    assert!(craft_pathops::stroke_region(&[compact]).is_empty(), "the compact outline is past one sweep's budget");
}

/// Check the stroke at every 25th scallop anchor and 9 points to either side.
fn assert_scallop_ring_anchors_painted(path: &BezPath, region: &BezPath) {
    for (i, seg) in path.segments().enumerate().step_by(25) {
        let p = seg.start();
        let out = unit(p.to_vec2());
        for q in [p, p + out * 9.0, p - out * 9.0] {
            assert!(region.contains(q), "the outline paints {q:?} by anchor {i}");
        }
    }
}

/// A thick stroke along a ring of hundreds of crossing scallops still produces an outline when
/// the whole outline is too complex to clean in one sweep.
#[test]
fn a_thick_stroke_on_a_heavily_scalloped_ring_is_outlined() {
    assert_scallop_ring_outlined(&scallops(DENSE_SCALLOPS, 50.0, false));
    assert_scallop_ring_outlined(&scallops(DENSE_SCALLOPS, 50.0, true));
}

fn outline_difference_area(whole: &PathData, united: &PathData) -> f64 {
    let rule = FillRule::NonZero;
    craft_pathops::try_boolean(whole, rule, united, rule, craft_pathops::BoolOp::Xor, craft_pathops::DEFAULT_PRECISION)
        .expect("the outlines can be compared")
        .to_bezpath()
        .area()
        .abs()
}

/// The pieces of a line's outline paint what the whole outline paints: the joins at the cuts,
/// the closing join of a closed path, the caps at the ends of an open one, and the dashes.
#[test]
fn outline_pieces_unite_to_the_whole_outline() {
    let zigzag = |closed: bool| {
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        for i in 1..=20 {
            p.line_to((15.0 * f64::from(i), if i % 2 == 0 { 0.0 } else { 25.0 }));
        }
        if closed {
            p.line_to((150.0, -60.0));
            p.close_path();
        }
        p
    };
    let cases = [
        (false, LineJoin::Miter, LineCap::Round, None),
        (false, LineJoin::Round, LineCap::Square, None),
        (true, LineJoin::Miter, LineCap::Butt, None),
        (false, LineJoin::Bevel, LineCap::Round, Some((12.0, 5.0))),
        (false, LineJoin::Bevel, LineCap::Round, Some((150.0, 50.0))),
    ];
    for (closed, join, cap, intervals) in cases {
        let path = zigzag(closed);
        let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 8.0);
        (st.join, st.cap) = (join, cap);
        st.dash = intervals.map(|(painted, gap)| Dash { pattern: vec![painted, gap], offset: 0.0, align_corners: false });
        let whole = craft_pathops::stroke_region(&[line_outline(&path, &st, 8.0, TOL)]);
        let Some(pieces) = line_outline_pieces(&path, &st, 8.0, TOL, 3) else { panic!("a stroke without a profile has pieces") };
        match intervals {
            None => assert!(pieces.len() > 3, "the line is cut, {closed} {join:?} {cap:?}"),
            Some((painted, _)) if painted >= 150.0 => {
                let dashes = dash(&path, st.dash.as_ref().unwrap()).unwrap().spans.len();
                assert!(pieces.len() > dashes, "the long dashes are cut");
            }
            Some(_) => {}
        }
        let united = super::outline::united(pieces).expect("the pieces unite");
        let difference = outline_difference_area(&whole, &united);
        assert!(!whole.is_empty() && difference < 0.5, "closed {closed}, {join:?}, {cap:?}, dash {intervals:?}: difference {difference}");
    }
    // Segments that stay at one point, at a corner and at the end, take no cap or join with them,
    // and a line of many tiny segments is not cut into slivers that cleaning would drop.
    let mut still = BezPath::new();
    still.move_to((0.0, 0.0));
    for i in 1..=12 {
        let p = (15.0 * f64::from(i), if i % 2 == 0 { 0.0 } else { 25.0 });
        still.line_to(p);
        if i % 3 == 0 {
            still.line_to(p);
        }
    }
    still.line_to((180.0, 0.0));
    still.line_to((180.0, 0.0));
    let mut tiny = BezPath::new();
    tiny.move_to((0.0, 0.0));
    for i in 1..=1000 {
        tiny.line_to((f64::from(i) * 1e-3, 0.0));
    }
    for (path, cap) in [(still, LineCap::Round), (tiny, LineCap::Butt)] {
        let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 8.0);
        st.cap = cap;
        let whole = craft_pathops::stroke_region(&[line_outline(&path, &st, 8.0, TOL)]);
        let Some(pieces) = line_outline_pieces(&path, &st, 8.0, TOL, 2) else { panic!("a stroke without a profile has pieces") };
        let united = super::outline::united(pieces).expect("the pieces unite");
        let difference = outline_difference_area(&whole, &united);
        assert!(whole.to_bezpath().area().abs() > 1.0 && difference < 0.5, "{cap:?}: difference {difference}");
    }
    // A width profile is measured along the whole line, so it is not cut.
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 8.0);
    st.profile = one_width();
    assert!(line_outline_pieces(&zigzag(false), &st, 8.0, TOL, 3).is_none());
}

#[test]
fn dotted_outline_pieces_unite_to_the_whole_outline() {
    let mut path = BezPath::new();
    path.move_to((0.0, 0.0));
    path.line_to((6000.0, 0.0));
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 8.0);
    st.cap = LineCap::Round;
    st.dash = Some(Dash { pattern: vec![0.0, 20.0], offset: 0.0, align_corners: false });

    let whole = craft_pathops::stroke_region(&[line_outline(&path, &st, st.width, TOL)]);
    let pieces = line_outline_pieces(&path, &st, st.width, TOL, 3).expect("a dotted stroke has pieces");
    assert!(pieces.len() > 1);
    let united = super::outline::united(pieces).expect("the pieces unite");

    let difference = outline_difference_area(&whole, &united);
    assert!(difference < 0.5, "difference {difference}");
    assert_ne!(united.to_bezpath().winding(Point::new(20.0, 0.0)), 0);
}

/// Thousands of turns inside one stroke width are cut by the segment cap, and the pieces unite.
#[test]
fn a_run_of_tight_turns_is_cut_within_one_stroke_width() {
    let mut path = BezPath::new();
    let step = 1.0 / 128.0;
    let corners = [(0.0, 0.0), (step, 0.0), (step, step), (0.0, step)];
    path.move_to(corners[0]);
    let count: usize = 2058;
    for i in 1..=count {
        path.line_to(corners[i % corners.len()]);
    }
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 20.0);
    st.join = LineJoin::Bevel;
    st.cap = LineCap::Butt;
    assert!(path.perimeter(OUTLINE_TOL) < st.width);

    let pieces = line_outline_pieces(&path, &st, st.width, OUTLINE_TOL, 2).expect("a stroke without a profile has pieces");
    assert!(pieces.len() >= count.div_ceil(MAX_RUN_SEGMENTS), "the tail keeps its own run when merging would exceed the cap");
    // Each line adds two sides, up to three join segments, and one shared line at a cut.
    let max_outline_segments = 5 * (MAX_RUN_SEGMENTS + 1) + 2;
    assert!(pieces.iter().all(|p| p.segments().count() <= max_outline_segments));
    assert!(!super::outline::united(pieces).expect("the pieces unite").is_empty());
}

/// A stroke with a width profile is not cut into pieces, so one past the budget is an error.
#[test]
fn a_profiled_body_past_the_sweep_budget_is_an_error() {
    let mut path = BezPath::new();
    for _ in 0..2048 {
        path.move_to((0.0, 0.0));
        path.line_to((1.0, 0.0));
        path.line_to((1.0, 1.0));
    }
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 20.0);
    st.profile = one_width();
    st.cap = LineCap::Butt;
    st.join = LineJoin::Miter;
    let path = PathData::from_bezpath(&path);
    assert_eq!(try_outline_region(&path, FillRule::NonZero, &st), Err(TooComplex));
}

#[test]
fn an_arrowhead_past_the_sweep_budget_leaves_the_drawing_body() {
    let square = SubPath::polyline(&[Point::new(0.0, -2.0), Point::new(4.0, -2.0), Point::new(4.0, 2.0), Point::new(0.0, 2.0)], true);
    let head = CustomArrowhead::new("Coincident squares".into(), PathData { subpaths: vec![square; 1024] });
    assert_eq!(head.path.subpaths.len(), 1024);
    let path = PathData::single(SubPath::polyline(&[Point::ZERO, Point::new(100.0, 0.0)], false));
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
    st.end_arrow = Some(Arrowhead::Custom(std::sync::Arc::new(head)));

    assert_eq!(try_outline_region(&path, FillRule::NonZero, &st), Err(TooComplex));
    assert!(outline_region(&path, FillRule::NonZero, &st).to_bezpath().contains(Point::new(50.0, 0.0)));
}

/// An inside alignment clip past the sweep budget returns an error from the strict outline.
/// The drawing outline is empty when the clip fails.
#[test]
fn an_alignment_clip_past_the_sweep_budget_is_an_error() {
    // All the repeated triangle's edge bounds overlap, so the alignment clip exceeds the sweep budget.
    let triangle = [Point::new(0.0, 0.0), Point::new(100.0, 0.0), Point::new(0.0, 100.0)];
    let path = PathData::single(SubPath::polyline(&triangle.repeat(1024), true));
    let mut st = stroke(LineJoin::Miter, LineCap::Butt);
    st.align = StrokeAlign::Inside;
    // Only the first edge carries a dash. The gap covers the remainder of the closed path.
    st.dash = Some(Dash { pattern: vec![20.0, 1_000_000.0], ..Default::default() });
    let rule = FillRule::NonZero;

    let centered = StrokeLayer { width: aligned_width(&st, true), align: StrokeAlign::Center, ..st.clone() };
    let body = try_outline_region(&path, rule, &centered).expect("the stroke body outlines before alignment");
    assert!(!body.is_empty());
    let clip = craft_pathops::try_boolean(&body, rule, &path, rule, craft_pathops::BoolOp::Intersect, craft_pathops::DEFAULT_PRECISION);
    assert_eq!(clip, Err(craft_pathops::PathOpsError::TooComplex));

    assert_eq!(try_outline_region(&path, rule, &st), Err(TooComplex));
    assert!(outline_region(&path, rule, &st).is_empty());
}

/// A stroke that paints no area gives an empty outline, not an error.
#[test]
fn a_stroke_cleaned_away_as_a_sliver_has_an_empty_outline() {
    let mut path = BezPath::new();
    path.move_to((0.0, 0.0));
    path.line_to((100.0, 0.0));
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), craft_pathops::DEFAULT_PRECISION / 10.0);
    st.cap = LineCap::Butt;
    let path = PathData::from_bezpath(&path);
    assert!(try_outline_region(&path, FillRule::NonZero, &st).expect("a sliver is not an error").is_empty());
}

#[test]
fn a_thin_dashed_rectangle_has_an_empty_outline() {
    let path = PathData::from_bezpath(&Rect::new(0.0, 0.0, 1000.0, 100.0).to_path(OUTLINE_TOL));
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 0.001);
    st.cap = LineCap::Butt;
    st.dash = Some(Dash { pattern: vec![1.0, 1.0], ..Default::default() });

    assert!(try_outline_region(&path, FillRule::NonZero, &st).unwrap().is_empty());
}

/// A stroke too thin to cut is kept whole: its pieces paint what the whole outline paints instead
/// of being cleaned away as slivers.
#[test]
fn thin_outline_pieces_keep_the_whole_strokes_area() {
    let mut path = BezPath::new();
    path.move_to((0.0, 0.0));
    for i in 1..=256 {
        path.line_to((f64::from(i) / 128.0, 0.0));
    }
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 0.015);
    st.cap = LineCap::Butt;
    let whole = craft_pathops::stroke_region(&[line_outline(&path, &st, st.width, OUTLINE_TOL)]).to_bezpath().area().abs();
    let pieces = line_outline_pieces(&path, &st, st.width, OUTLINE_TOL, 2).expect("a stroke without a profile has pieces");
    let united = super::outline::united(pieces).expect("the pieces unite").to_bezpath().area().abs();
    assert!(whole > 0.0 && (united - whole).abs() < whole * 0.01, "whole {whole}, pieces {united}");
}

/// A stroke a tiny positive width wide is not cut into runs.
#[test]
fn a_tiny_positive_stroke_width_keeps_a_dense_subpath_whole() {
    let mut path = BezPath::new();
    path.move_to((0.0, 0.0));
    for i in 0..32 {
        let x = f64::from(i);
        path.curve_to((x + 0.25, 0.0), (x + 0.75, 0.0), (x + 1.0, 0.0));
    }
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 1e-300);
    st.cap = LineCap::Butt;
    let pieces = line_outline_pieces(&path, &st, st.width, OUTLINE_TOL, 2).expect("a stroke without a profile has pieces");
    assert_eq!(pieces.len(), 1, "one uncut subpath yields one piece");
}

/// A piece whose outline is too complex to clean fails the whole union: the pieces that do clean
/// are not returned as if they were the whole stroke.
#[test]
fn a_piece_too_complex_to_clean_fails_the_union() {
    let st = StrokeLayer::new(Paint::solid(Color::BLACK), 20.0);
    let dense = line_outline(&scallops(600, 50.0, false), &st, 20.0, OUTLINE_TOL);
    assert!(craft_pathops::stroke_region(std::slice::from_ref(&dense)).is_empty(), "the dense piece is past one sweep's budget");
    let square = line_outline(&BezPath::from_vec(Rect::new(200.0, 0.0, 240.0, 40.0).path_elements(0.1).collect()), &st, 20.0, OUTLINE_TOL);
    assert!(!super::outline::united(vec![square.clone()]).expect("the square cleans").is_empty());
    assert_eq!(super::outline::united(vec![square, dense]), Err(TooComplex));
}

#[test]
fn a_piece_that_cleans_to_nothing_fails_the_union() {
    let square = Rect::new(0.0, 0.0, 40.0, 40.0).to_path(OUTLINE_TOL);
    let sliver = Rect::new(100.0, 0.0, 140.0, craft_pathops::DEFAULT_PRECISION / 10.0).to_path(OUTLINE_TOL);
    assert!(!super::outline::united(vec![square.clone()]).expect("the square cleans").is_empty());
    assert_eq!(super::outline::united(vec![square, sliver]), Err(TooComplex));
}

/// A pairwise union whose operand is too complex to clean fails instead of returning only the
/// other operand.
#[test]
fn an_operand_too_complex_to_clean_fails_the_pairwise_union() {
    let mut strip = BezPath::new();
    strip.move_to((-4096.0, -4096.0));
    strip.line_to((4096.0, 4096.0));
    strip.line_to((4096.0, 4097.0));
    strip.line_to((-4096.0, -4095.0));
    strip.close_path();
    let strip = craft_pathops::stroke_region(&[strip]);
    // The translated strips are disjoint, but their long edges have overlapping bounds.
    let a = PathData::new((-1024..1024).flat_map(|i| strip.transformed(Affine::translate((0.0, 2.0 * f64::from(i)))).subpaths).collect());
    assert!(craft_pathops::try_normalize(&a, FillRule::NonZero).is_err(), "the combined strips exceed one sweep's budget");

    // The square overlaps the center strip and meets the bounds of every strip.
    let b = PathData::from_bezpath(&Rect::new(-2.0, -2.0, 2.0, 2.0).to_path(OUTLINE_TOL));
    assert_eq!(super::outline::unite_two(&a, &b), Err(TooComplex));
}

/// Uniting two overlapping rings keeps the open parts of their holes and the contours away from the overlap.
#[test]
fn pairwise_union_preserves_open_holes_and_far_contours_of_overlapping_rings() {
    let contour = |coords: [(f64, f64); 4]| SubPath::polyline(&coords.map(Point::from), true);
    let ring = |x: f64, far: f64| {
        PathData::new(vec![
            contour([(x, 0.0), (x + 10.0, 0.0), (x + 10.0, 10.0), (x, 10.0)]),
            contour([(x + 2.0, 2.0), (x + 2.0, 8.0), (x + 8.0, 8.0), (x + 8.0, 2.0)]),
            contour([(far, 0.0), (far + 2.0, 0.0), (far + 2.0, 10.0), (far, 10.0)]),
        ])
    };
    let union = super::outline::unite_two(&ring(0.0, -20.0), &ring(6.0, 30.0)).unwrap().to_bezpath();

    assert!(!union.contains(Point::new(3.0, 5.0)), "the left hole stays open");
    assert!(!union.contains(Point::new(13.0, 5.0)), "the right hole stays open");
    assert!(union.contains(Point::new(7.0, 5.0)), "the right ring fills part of the left hole");
    assert!(union.contains(Point::new(-19.0, 5.0)), "the far left contour remains");
    assert!(union.contains(Point::new(31.0, 5.0)), "the far right contour remains");
}

#[test]
fn pairwise_union_keeps_a_ring_hole_clear_of_the_rectangle() {
    let contour = |coords: [(f64, f64); 4]| SubPath::polyline(&coords.map(Point::from), true);
    let ring =
        PathData::new(vec![contour([(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)]), contour([(2.0, 2.0), (2.0, 8.0), (8.0, 8.0), (8.0, 2.0)])]);
    let rect = PathData::from_bezpath(&Rect::new(-1.0, 4.0, 1.0, 6.0).to_path(OUTLINE_TOL));
    let union = super::outline::unite_two(&ring, &rect).unwrap().to_bezpath();

    assert!(!union.contains(Point::new(5.0, 5.0)), "the hole stays open");
    assert!(union.contains(Point::new(-0.5, 5.0)), "the rectangle extends the ring");
    assert!(union.contains(Point::new(9.0, 5.0)), "the far side of the ring remains");
}

/// The bounds that decide which contours are united hold a contour's curve, not its handles: a
/// hole whose handles reach past the contour around it is not united without that contour.
#[test]
fn union_bounds_leave_out_handles_past_the_curve() {
    let mut p = BezPath::new();
    p.move_to((-1.0, 0.0));
    p.curve_to((-1.0, 60.0), (1.0, -60.0), (1.0, 0.0));
    p.close_path();
    let Some(b) = super::outline::bounds(&PathData::from_bezpath(&p).subpaths) else { panic!("the curve has bounds") };
    assert!(b.y1 < 20.0 && b.y0 > -20.0, "the box holds the curve only: {b:?}");
    assert!(b.y1 > 10.0 && b.y0 < -10.0, "the box holds the whole curve: {b:?}");
    assert!(super::outline::bounds(&[]).is_none());
}

/// Many closed loops narrower than their stroke still paint their centers.
#[test]
fn a_complex_stroke_of_small_closed_circles_paints_their_centers() {
    const COUNT: i32 = 30_000;
    let center = |i| Point::new(20.0 * f64::from(i), 0.0);
    let mut path = BezPath::new();
    for i in 0..COUNT {
        path.extend(kurbo::Circle::new(center(i), 1.0).to_path(OUTLINE_TOL).iter());
    }
    let st = StrokeLayer::new(Paint::solid(Color::BLACK), 10.0);
    let region = outline_region(&PathData::from_bezpath(&path), FillRule::NonZero, &st).to_bezpath();
    for i in [0, COUNT / 4, COUNT / 2, 3 * COUNT / 4, COUNT - 1] {
        let p = center(i);
        assert!(region.contains(p), "the stroke paints the circle's center at {p:?}");
    }
}

/// A closed shape smaller than its stroke is wide is solid, in plain and profiled strokes.
#[test]
fn a_closed_shape_narrower_than_its_stroke_is_solid() {
    let circle = kurbo::Circle::new((3.0, 2.0), 5.0).to_path(1e-3);
    let square = Rect::new(0.0, 0.0, 8.0, 8.0).to_path(0.1);
    for path in [circle, square] {
        for profile in [None, one_width()] {
            let mut st = stroke(LineJoin::Round, LineCap::Butt);
            st.profile = profile;
            let outline = line_outline(&path, &st, WIDTH, TOL);
            let region = outline_region(&PathData::from_bezpath(&path), FillRule::NonZero, &st);
            assert_eq!(region.subpaths.len(), 1, "Outline Stroke leaves one solid shape, profile {:?}: {path:?}", st.profile);
            for p in grid(&path) {
                assert!(away(&path, p) > WIDTH / 2.0 - INSET || outline.winding(p) != 0, "bare at {p:?}, profile {:?}: {path:?}", st.profile);
            }
        }
    }
}

/// A stroke with room to turn is drawn with as many points as before: only the inner side of a
/// corner gains one.
#[test]
fn a_stroke_with_room_to_turn_stays_compact() {
    let c = curve();
    let mut path = BezPath::new();
    path.move_to(c.p0);
    path.curve_to(c.p1, c.p2, c.p3);
    path.line_to(c.p3 + Vec2::new(0.0, 100.0));
    let st = stroke(LineJoin::Bevel, LineCap::Butt);
    let ours = line_outline(&path, &st, 20.0, TOL);
    let plain = kurbo::stroke(path.iter(), &style(&st, 20.0), &kurbo::StrokeOpts::default(), TOL);
    assert_eq!(ours.elements().len(), plain.elements().len() + 1);
    assert_eq!(ours.area().signum(), plain.area().signum(), "wound the same way");
}

/// A curve that turns tightly takes points for its turn, not for the stroke's every detail.
#[test]
fn a_tight_turn_stays_compact() {
    for svg in ["M0 0 C40 40 0 40 40 0", "M0 0 C70 40 -30 40 40 0", "M0 0 C30 -40 10 40 40 0"] {
        let path = BezPath::from_svg(svg).unwrap();
        for width in [20.0, 60.0] {
            let n = expand(&path, &kurbo::Stroke::new(width), TOL).elements().len();
            assert!(n < 300, "{svg} at {width}: {n} elements");
        }
    }
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(32))]
    /// Freehand-like paths of short and long pieces in any direction, stroked wide.
    #[test]
    fn any_path_paints_the_bands_of_all_its_pieces(
        pts in proptest::collection::vec((-40.0..40.0f64, -40.0..40.0f64, 0.02..1.0f64), 3..6),
        curved in proptest::prelude::any::<bool>(),
        round in proptest::prelude::any::<bool>(),
        angle in 0.0..std::f64::consts::TAU,
    ) {
        let mut path = BezPath::new();
        let mut at = Point::ZERO;
        path.move_to(at);
        for w in pts.windows(3).map(|w| [w[0], w[1], w[2]]).chain(std::iter::once([pts[0], pts[1], pts[2]])) {
            let [a, b, c] = w.map(|(x, y, k)| at + Vec2::new(x, y) * k);
            if curved { path.curve_to(a, b, c) } else { path.line_to(c) }
            at = c;
        }
        path.apply_affine(Affine::rotate(angle));
        let join = if round { LineJoin::Round } else { LineJoin::Miter };
        let st = stroke(join, LineCap::Butt);
        let outline = line_outline(&path, &st, WIDTH, TOL);
        proptest::prop_assert_eq!(bare(&path, &outline, &|_| WIDTH), None, "{:?}", path.to_svg());
        let region = outline_region(&PathData::from_bezpath(&path), FillRule::NonZero, &st).to_bezpath();
        proptest::prop_assert_eq!(bare(&path, &region, &|_| WIDTH), None, "Outline Stroke: {:?}", path.to_svg());
    }
}
