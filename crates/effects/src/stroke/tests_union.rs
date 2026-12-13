//! A stroke paints the union of its parts: where a path turns back on a piece shorter than the
//! stroke is wide, the bands of the pieces, the joins and the caps add up and never cancel.

use craft_geom::{FillRule, PathData};
use kurbo::{Affine, BezPath, CubicBez, ParamCurve, ParamCurveDeriv, PathSeg, Point, Rect, Shape, Vec2};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{LineCap, LineJoin, StrokeLayer, WidthProfile};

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
        let pattern = vectorcraft_doc::Dash { pattern: vec![30.0, 10.0, 400.0, 10.0], offset: 0.0, align_corners: false };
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
        let WrittenShape::Fill(fills) = for_writer(&path, &st).shape else { panic!("a profile is written as outlines") };
        assert_eq!(bare(&path, &fills[0], &|_| WIDTH), None, "written");
    }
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
    st.end_arrow = Some(vectorcraft_doc::Arrowhead::Triangle);
    st.arrow_align = vectorcraft_doc::ArrowAlign::Extend;
    let region = outline_region(&PathData::from_bezpath(&path), FillRule::NonZero, &st).to_bezpath();
    let bounds = region.bounding_box();
    assert!(bounds.x0 < 2.0 && bounds.x1 >= 60_000.0, "the body spans the path: {bounds:?}");
    for x in [2.0, 30_000.0, 59_998.0] {
        assert!(region.contains(Point::new(x, 0.0)), "the body paints the path at x = {x}");
    }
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
