//! The spikes that an outward contour gradient with sharp corners paints past a round one.
//!
//! At a corner that points out of a shape, the lines a distance away from its two sides meet in a
//! point. The area between them and the corner is the spike of that distance. The paint is as far
//! from the shape as the spikes and the round growth of the outline together reach, so the distance of
//! a point is the least of the two. A spike that would run farther than
//! [`ContourGradient::MITER_LIMIT`] times its distance is cut off square there.

use craft_geom::bez::{has_length, kink, segments, tangent, unit};
use craft_geom::{BezPath, FillRule, ParamCurve, PathData, PathSeg, Point, Rect, Vec2};
use vectorcraft_color::ContourGradient;

/// Path elements up to which the spikes are measured one by one.
const MAX_ELEMENTS: usize = 4096;
/// The sine between the sides of a corner that start out along each other, as at a cusp. Only their
/// bend tells which of them comes first.
const FOLDED_SIN: f64 = 1e-4;

/// A corner that points out of a filled region.
#[derive(Clone, Copy, Debug)]
pub struct OutwardCorner {
    pub at: Point,
    /// The directions in which the outline comes to the corner and leaves it.
    arrives: Vec2,
    leaves: Vec2,
    /// The directions out of the region across the two sides.
    out: [Vec2; 2],
    /// The direction the corner points in.
    axis: Vec2,
}

impl OutwardCorner {
    /// The outward corners of `region`, a clean path ([`craft_pathops::try_normalize`]): its outlines
    /// do not cross, and its holes run the other way. Points that turn by less than about 1.15
    /// degrees are not corners.
    pub fn of(region: &PathData) -> Vec<Self> {
        let turn = region.subpaths.iter().map(|s| s.signed_area()).sum::<f64>().signum();
        let mut found = Vec::new();
        for subpath in &region.subpaths {
            let mut outline = BezPath::new();
            subpath.to_bezpath_into(&mut outline);
            if !subpath.closed {
                outline.close_path();
            }
            let sides: Vec<PathSeg> = segments(outline.elements()).into_iter().filter(has_length).collect();
            let next = sides.iter().cycle().skip(1);
            found.extend(sides.iter().zip(next).filter_map(|(side, next)| Self::between(side, next, turn)));
        }
        found
    }

    /// The corner between a side and the one after it, when it points out of the region. `turn` is 1
    /// for outer outlines that run clockwise on screen and -1 for the others.
    fn between(side: &PathSeg, next: &PathSeg, turn: f64) -> Option<Self> {
        if !kink(side, next) {
            return None;
        }
        let (at, arrives, leaves) = (next.start(), tangent(side, 1.0), tangent(next, 0.0));
        let points_out = if arrives.dot(leaves) < 0.0 && arrives.cross(leaves).abs() < FOLDED_SIN {
            // The two sides start out along each other. A bit farther on, the region is between them.
            let reach = 0.25 * (side.start() - at).hypot().min((next.end() - at).hypot());
            turn * toward(next, at, reach).cross(toward(&side.reverse(), at, reach)) > 0.0
        } else {
            turn * arrives.cross(leaves) > 0.0
        };
        let out = [arrives, leaves].map(|along| turn * Vec2::new(along.y, -along.x));
        points_out.then(|| Self { at, arrives, leaves, out, axis: unit(arrives - leaves) })
    }

    /// The distance whose spike has `p` on its edge, and how that distance grows with `p`. `None`
    /// when `p` is beside one of the sides, where no spike is.
    pub fn distance(&self, p: Point) -> Option<(f64, Vec2)> {
        let from = p - self.at;
        (from.dot(self.arrives) >= 0.0 && from.dot(self.leaves) <= 0.0).then(|| self.farthest(from))
    }

    fn farthest(&self, from: Vec2) -> (f64, Vec2) {
        let [first, second] = self.out;
        let cut = self.axis / ContourGradient::MITER_LIMIT;
        [second, cut]
            .into_iter()
            .map(|across| (from.dot(across), across))
            .fold((from.dot(first), first), |most, d| if d.0 > most.0 { d } else { most })
    }

    /// Whether the spike of `distance` can have a point within `radius` of `center`.
    pub fn may_reach(&self, center: Point, radius: f64, distance: f64) -> bool {
        let from = center - self.at;
        let slack = radius * (1.0 + 1e-6);
        from.dot(self.arrives) >= -slack && from.dot(self.leaves) <= slack && self.farthest(from).0 <= distance + slack
    }

    /// The most that [`Self::distance`] is within `radius` of `center`, when no point there is beside
    /// one of the sides.
    pub fn most_within(&self, center: Point, radius: f64) -> Option<f64> {
        let from = center - self.at;
        (from.dot(self.arrives) >= radius && from.dot(self.leaves) <= -radius).then(|| self.farthest(from).0 + radius)
    }

    /// How far the sides' lines at a distance of 1 meet from the corner, or `None` when that passes
    /// the miter limit.
    fn tip(&self) -> Option<f64> {
        let [first, _] = self.out;
        let across = first.dot(self.axis);
        (across * ContourGradient::MITER_LIMIT >= 1.0).then(|| across.recip())
    }

    /// Whether the spikes are cut off at the miter limit.
    pub fn is_cut(&self) -> bool {
        self.tip().is_none()
    }

    /// The outline of the spike of `distance`, from the corner around it.
    pub fn spike(&self, distance: f64) -> Vec<Point> {
        let [first, second] = self.out;
        let mut around = vec![Vec2::ZERO, first];
        if let Some(tip) = self.tip() {
            around.push(self.axis * tip);
        } else {
            let limit = ContourGradient::MITER_LIMIT;
            around.extend([first, second].map(|out| {
                let along = out.dot(self.axis);
                let aside = out - self.axis * along;
                let width = aside.hypot();
                self.axis * limit + aside / width * ((1.0 - limit * along) / width)
            }));
        }
        around.push(second);
        around.into_iter().map(|p| self.at + p * distance).collect()
    }
}

/// The direction from `at`, the start of `side`, to where the side is `reach` away from it.
fn toward(side: &PathSeg, at: Point, reach: f64) -> Vec2 {
    let (mut near, mut far) = (0.0, 1.0);
    for _ in 0..40 {
        let middle = 0.5 * (near + far);
        if (side.eval(middle) - at).hypot() < reach { near = middle } else { far = middle }
    }
    unit(side.eval(far) - at)
}

/// The box around what an outward gradient of `distance` with sharp corners paints on a region in
/// `shape` with the corners `corners`.
pub fn spiked_box(shape: Rect, corners: &[OutwardCorner], distance: f64) -> Rect {
    let round = shape.inflate(distance, distance);
    corners.iter().flat_map(|corner| corner.spike(distance)).fold(round, |all, p| all.union_pt(p))
}

/// The box around what `contour` paints on `region`, a clean path in `shape` ([`OutwardCorner::of`]).
pub fn region_box(contour: ContourGradient, shape: Rect, region: &PathData) -> Rect {
    if contour.is_sharp() { spiked_box(shape, &OutwardCorner::of(region), contour.distance) } else { contour.bounds(shape) }
}

/// The box around what `contour` paints on the fill of `path`, whose own box is `bounds`: the same
/// for either fill rule, and as large as the paint can be ([`ContourGradient::bounds`]) when the
/// corners of the fill cannot be worked out. `path` is only built for sharp corners.
pub fn painted_box(contour: ContourGradient, bounds: Rect, path: impl FnOnce() -> BezPath) -> Rect {
    if !contour.is_sharp() {
        return contour.bounds(bounds);
    }
    let path = path();
    if path.elements().len() > MAX_ELEMENTS {
        return contour.bounds(bounds);
    }
    let path = PathData::from_bezpath(&path);
    let mut painted = bounds;
    for rule in [FillRule::NonZero, FillRule::EvenOdd] {
        let Ok(region) = craft_pathops::try_normalize(&path, rule) else { return contour.bounds(bounds) };
        painted = painted.union(region_box(contour, bounds, &region));
    }
    painted
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::Shape as _;
    use vectorcraft_color::{ContourCorners, ContourDirection};

    fn polygon(points: &[(f64, f64)]) -> PathData {
        PathData::new(vec![craft_geom::SubPath::polyline(&points.iter().map(|p| Point::from(*p)).collect::<Vec<_>>(), true)])
    }

    /// A triangle on a base 100 pt wide whose top corner, at the origin, has the angle `degrees`.
    fn triangle(degrees: f64) -> PathData {
        let height = 50.0 / (0.5 * degrees).to_radians().tan();
        polygon(&[(0.0, 0.0), (50.0, height), (-50.0, height)])
    }

    fn top(region: &PathData) -> OutwardCorner {
        *OutwardCorner::of(region).iter().find(|c| c.at.distance(Point::ORIGIN) < 1e-9).expect("the top corner points out")
    }

    fn sharp(distance: f64) -> ContourGradient {
        ContourGradient { distance, direction: ContourDirection::Outward, corners: ContourCorners::Sharp }
    }

    /// Whichever way the outline runs, the corners that point out are found, and not the notch, nor
    /// the corners of a hole, which point into the paint's inside.
    #[test]
    fn only_corners_that_point_out_of_the_region_have_spikes() {
        let notched = polygon(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (50.0, 30.0), (0.0, 100.0)]);
        let mut backward = notched.clone();
        backward.subpaths.iter_mut().for_each(craft_geom::SubPath::reverse);
        for region in [notched, backward] {
            let corners = OutwardCorner::of(&region);
            assert_eq!(corners.len(), 4, "{corners:?}");
            assert!(corners.iter().all(|c| c.at != Point::new(50.0, 30.0)));
        }
        let mut frame = Rect::new(0.0, 0.0, 100.0, 100.0).to_path(0.1);
        frame.extend(Rect::new(20.0, 20.0, 80.0, 80.0).to_path(0.1));
        let frame = craft_pathops::try_normalize(&PathData::from_bezpath(&frame), FillRule::EvenOdd).unwrap();
        let corners = OutwardCorner::of(&frame);
        assert!(corners.len() == 4 && corners.iter().all(|c| [c.at.x, c.at.y].iter().all(|v| (v - 50.0).abs() > 49.0)), "{corners:?}");
        let round = craft_geom::shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 60.0));
        assert!(OutwardCorner::of(&round).is_empty(), "a curve has no corners");
    }

    /// The edge of a spike is at its distance from the line of each side, and the spike of a corner
    /// past the limit ends in a cut that many distances away.
    #[test]
    fn a_spike_follows_both_sides_up_to_the_miter_limit() {
        for degrees in [120.0, 60.0, 30.0, 28.0, 8.0] {
            let region = triangle(degrees);
            let corner = top(&region);
            let half = f64::to_radians(0.5 * degrees);
            assert_eq!(corner.is_cut(), half.sin().recip() > ContourGradient::MITER_LIMIT, "{degrees} degrees");
            let spike = corner.spike(10.0);
            for p in &spike[2..spike.len() - 1] {
                let (distance, _) = corner.distance(*p).expect("the end of the spike is past both sides");
                assert!((distance - 10.0).abs() < 1e-6, "{degrees} degrees: {p:?} is at {distance}");
            }
            let height = -spike.iter().map(|p| p.y).fold(0.0, f64::min);
            let expected = (10.0 / half.sin()).min(10.0 * ContourGradient::MITER_LIMIT);
            assert!((height - expected).abs() < 1e-6, "{degrees} degrees: {height}, not {expected}");
            let most = spike.iter().map(|p| p.to_vec2().hypot()).fold(0.0, f64::max);
            assert!(most <= sharp(10.0).outset() + 1e-9, "{degrees} degrees: {most} is past the outset");
        }
        assert!(top(&triangle(60.0)).distance(Point::new(20.0, 0.0)).is_none(), "beside a side");
    }

    /// Two curves that meet along each other point out as a horn or in as a notch, though their
    /// directions at the corner are the same.
    #[test]
    fn a_cusp_points_out_only_as_a_horn() {
        let mut horn = BezPath::new();
        horn.move_to((0.0, 0.0));
        horn.curve_to((0.0, 30.0), (10.0, 60.0), (40.0, 100.0));
        horn.line_to((-60.0, 100.0));
        horn.curve_to((-20.0, 70.0), (0.0, 50.0), (0.0, 0.0));
        let corner = top(&PathData::from_bezpath(&horn));
        assert!(corner.is_cut() && (corner.axis - Vec2::new(0.0, -1.0)).hypot() < 1e-9, "{corner:?}");
        // The same curves as a notch in the bottom of a block.
        let mut notch = BezPath::new();
        notch.move_to((0.0, 0.0));
        notch.curve_to((0.0, 30.0), (10.0, 60.0), (40.0, 100.0));
        for p in [(100.0, 100.0), (100.0, -50.0), (-100.0, -50.0), (-100.0, 100.0), (-60.0, 100.0)] {
            notch.line_to(p);
        }
        notch.curve_to((-20.0, 70.0), (0.0, 50.0), (0.0, 0.0));
        let corners = OutwardCorner::of(&PathData::from_bezpath(&notch));
        assert!(!corners.is_empty() && corners.iter().all(|c| c.at != Point::ORIGIN), "{corners:?}");
    }

    /// A tip of half a degree whose two sides bend the same way points out.
    #[test]
    fn a_narrow_tip_with_bent_sides_points_out() {
        let half = f64::to_radians(0.25);
        let mut tip = BezPath::new();
        tip.move_to((0.0, 0.0));
        // Down the right side, which bends past the line of the left side, and back up the left side.
        tip.curve_to((10.0 * half.sin(), 10.0), (0.0, 40.0), (-20.0, 80.0));
        tip.line_to((-60.0, 80.0));
        tip.curve_to((-20.0, 40.0), (-10.0 * half.sin(), 10.0), (0.0, 0.0));
        let corner = top(&PathData::from_bezpath(&tip));
        assert!(corner.is_cut() && corner.axis.y < -0.999, "{corner:?}");
    }

    /// The painted box follows the corners: a rectangle grows by the distance, and a triangle by its
    /// spike. A path with too many elements grows by the most that any corner could.
    #[test]
    fn the_painted_box_holds_the_spikes_the_shape_has() {
        let square = Rect::new(0.0, 0.0, 40.0, 40.0);
        let near = |a: Rect, b: Rect| (a.origin() - b.origin()).hypot() < 1e-6 && (a.size() - b.size()).to_vec2().hypot() < 1e-6;
        let painted = painted_box(sharp(10.0), square, || square.to_path(0.1));
        assert!(near(painted, square.inflate(10.0, 10.0)), "{painted:?}");
        let shape = triangle(60.0);
        let bounds = shape.bounds().unwrap();
        let painted = painted_box(sharp(10.0), bounds, || shape.to_bezpath());
        assert!((painted.y0 + 20.0).abs() < 1e-6, "{painted:?}");
        let round = ContourGradient { corners: ContourCorners::Round, ..sharp(10.0) };
        assert_eq!(painted_box(round, bounds, || panic!("round corners need no path")), bounds.inflate(10.0, 10.0));
        let dots: BezPath = (0..1000).flat_map(|i| Rect::from_origin_size((f64::from(i), 0.0), (0.5, 0.5)).to_path(0.1)).collect();
        let bounds = dots.bounding_box();
        assert_eq!(painted_box(sharp(10.0), bounds, || dots), sharp(10.0).bounds(bounds));
    }
}
