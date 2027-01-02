//! Which contours of a clipping path can grow on their own ([`Growth`]).
//!
//! An offset of a whole path sweeps over all of its contours at once, and the more of them lie side by
//! side, the longer each step of the sweep takes. A contour that stays clear of all others as it grows
//! gets the same outline in an offset of its own. One with straight sides needs no offset at all: its
//! corners move.

use craft_geom::{PathData, Point, Rect, SubPath};

use super::{CLOSE, Columns, FLAT, Line, MAX_LINES, Outline, apart, beside};
use crate::po;

/// How many times as far as its sides a corner can move in an offset, which cuts off a sharper one.
pub(crate) const MITER: f64 = 4.0;

/// The least cosine of the angle between two sides that an offset can make into one.
const STRAIGHT: f64 = 0.9998;

/// The most comparisons it takes, for each line of a clip, to sort its contours. That is a small part of
/// the work of an offset.
const LOOKS: usize = 256;

/// The contours of a clip, sorted by what it takes to grow them.
#[derive(Default)]
pub(crate) struct Growth {
    /// Those that stay clear of all others and have straight sides, as they are after they have grown.
    pub(crate) moved: PathData,
    /// The rest of those that stay clear of all others. Each can be offset on its own.
    pub(crate) alone: PathData,
    /// Those that come near another one, and the ones around them.
    pub(crate) together: PathData,
}

impl Growth {
    /// The contours of `clip`, an outline that runs clockwise, sorted for growing it by `by` with `join`
    /// at its corners. All of them go together when one is open, when `by` doesn't make it grow, when
    /// `join` isn't a miter, and when it takes more than [`LOOKS`] comparisons for each line to sort them.
    /// A single contour with a curved side goes there as well, without a look at its lines.
    pub(crate) fn new(clip: &PathData, by: f64, join: po::Join) -> Self {
        Self::sorted(clip, by, join).unwrap_or_else(|| Self { together: clip.clone(), ..Self::default() })
    }

    fn sorted(clip: &PathData, by: f64, join: po::Join) -> Option<Self> {
        let grows = by > 0.0 && by.is_finite() && matches!(join, po::Join::Miter);
        let one_curved = clip.subpaths.len() == 1 && clip.anchors().any(|(_, _, a)| a.has_in() || a.has_out());
        if !grows || one_curved || !clip.subpaths.iter().all(|sp| sp.closed) {
            return None;
        }
        let outline = Outline::new(clip, MAX_LINES).filter(|o| !o.lines.is_empty())?;
        let mut work = outline.lines.len().saturating_mul(LOOKS);
        let mut moved: Vec<_> = (0..clip.subpaths.len()).map(|c| Moved::new(&outline, c, by)).collect();
        let far: Vec<_> = moved.iter().map(|m| m.as_ref().map_or(MITER * by + FLAT, |m| m.furthest)).collect();
        let space = Space { outline: &outline, most: far.iter().copied().fold(0.0, f64::max), far };
        let mut free = vec![];
        for (c, moved) in moved.iter_mut().enumerate() {
            if work == 0 || vectorcraft_doc::cancel::is_cancelled() {
                return None;
            }
            let clear = space.leaves(c, &mut work);
            if clear && moved.as_ref().is_some_and(|m| m.meets_itself(&outline, c, &mut work)) {
                *moved = None;
            }
            free.push(clear);
        }
        // A hole is only one with the contour around it, so that goes together with others as well.
        let bounds: Vec<_> = (0..clip.subpaths.len()).map(|c| outline.bounds_of(c)).collect();
        let columns = Columns::new(&bounds);
        let together: Vec<Rect> = bounds.iter().zip(&free).filter(|(_, free)| !**free).filter_map(|(b, _)| *b).collect();
        for inner in together {
            for c in columns.near(inner, &bounds, &mut work) {
                if bounds.get(c).copied().flatten().is_some_and(|b| b.contains_rect(inner))
                    && let Some(free) = free.get_mut(c)
                {
                    *free = false;
                }
            }
        }
        if work == 0 {
            return None;
        }
        let mut growth = Self::default();
        for (((sp, bounds), moved), free) in clip.subpaths.iter().zip(&bounds).zip(moved).zip(free) {
            match moved {
                // An offset leaves out a contour without lines.
                _ if bounds.is_none() => {}
                _ if !free => growth.together.subpaths.push(sp.clone()),
                Some(moved) => growth.moved.subpaths.push(moved.path()),
                None => growth.alone.subpaths.push(sp.clone()),
            }
        }
        Some(growth)
    }
}

/// How much space the contours of a clip take up as they grow.
struct Space<'a> {
    outline: &'a Outline,
    /// How far each of them goes at most, in points.
    far: Vec<f64>,
    /// The greatest of `far`.
    most: f64,
}

impl Space<'_> {
    /// Whether `contour` stays clear of all others as they grow: none of the clip lies just outside any of
    /// its lines, and no other contour comes near it.
    fn leaves(&self, contour: usize, work: &mut usize) -> bool {
        /// How far outside a line to look, in points: more than rounding can move either.
        const OUTSIDE: f64 = 1e-6;
        let far = |c: usize| self.far.get(c).copied().unwrap_or_default();
        let window = far(contour) + self.most + CLOSE;
        self.outline.lines_of(contour).iter().all(|l| {
            let near = |i: usize, other: &Line| {
                let c = self.outline.contour_of(i);
                c != contour && apart((l.a, l.b), (other.a, other.b)) <= far(contour) + far(c) + CLOSE
            };
            !self.outline.holds(l.a.midpoint(l.b) + l.outward() * OUTSIDE, work)
                && !self.outline.any_near(Rect::from_points(l.a, l.b).inflate(window, window), work, near)
        })
    }
}

/// A contour with straight sides, each moved outward by the same distance.
struct Moved {
    sides: Vec<(Point, Point)>,
    /// For each side, how far the corner it starts at moves when that points into the area, and 0 for any
    /// other corner.
    inner: Vec<f64>,
    /// How far the corner that moves the furthest goes.
    furthest: f64,
}

impl Moved {
    /// `contour` of `outline` with its sides moved outward by `by`. `None` when an offset does more than
    /// move its corners: a side is curved, or so short that it goes away between two corners, a corner is
    /// so sharp that it is cut off, or so flat that it goes away, or next to nothing is left of a hole.
    fn new(outline: &Outline, contour: usize, by: f64) -> Option<Self> {
        let lines = outline.lines_of(contour);
        let straight = |l: &Line| outline.curves.get(l.curve).is_some_and(|c| c.straight);
        if !lines.iter().all(straight) {
            return None;
        }
        let (mut corners, mut inner, mut taken) = (vec![], vec![], vec![]);
        let mut furthest = 0.0_f64;
        let mut before = lines.last()?.outward();
        for l in lines {
            let out = l.outward();
            let (cos, sin) = (before.dot(out), before.cross(out));
            let kept = 1.0 + cos > 2.0 / (MITER * MITER) && cos < STRAIGHT;
            if !kept {
                return None;
            }
            let way = (before + out) * (by / (1.0 + cos));
            corners.push(l.a + way);
            inner.push(if sin < 0.0 { way.hypot() } else { 0.0 });
            // What a corner that points into the area takes from the length of its two sides.
            taken.push((-sin * by / (1.0 + cos.min(0.0))).max(0.0));
            furthest = furthest.max(way.hypot());
            before = out;
        }
        let ends = taken.iter().zip(taken.iter().cycle().skip(1));
        let long = lines.iter().zip(ends).all(|(l, (start, end))| l.a.distance(l.b) >= start + end + CLOSE);
        let sides: Vec<_> = corners.iter().copied().zip(corners.iter().copied().cycle().skip(1)).collect();
        let around: f64 = sides.iter().map(|(a, b)| a.distance(*b)).sum();
        let moved = Self { sides, inner, furthest };
        let wide = 2.0 * moved.path().signed_area().abs() >= CLOSE * around;
        (long && wide).then_some(moved)
    }

    fn path(&self) -> SubPath {
        SubPath::polyline(&self.sides.iter().map(|(a, _)| *a).collect::<Vec<_>>(), true)
    }

    /// Whether two sides that share no corner come near each other before or after they have moved, or a
    /// side comes near a corner that points into the area. An offset draws such a corner as far into the
    /// area as it moves outward. The sides are those of `contour` of `outline`.
    fn meets_itself(&self, outline: &Outline, contour: usize, work: &mut usize) -> bool {
        let lines = outline.lines_of(contour);
        let (first, count) = (outline.contours.get(contour).map_or(0, |lines| lines.start), lines.len());
        let window = 2.0 * self.furthest + CLOSE;
        let meet = |a: (Point, Point), b: (Point, Point)| apart(a, b) <= CLOSE;
        lines.iter().zip(&self.sides).zip(&self.inner).enumerate().any(|(i, ((l, moved), inner))| {
            let near = |j: usize, other: &Line| {
                let Some((j, other_moved)) = j.checked_sub(first).and_then(|j| Some((j, self.sides.get(j)?))) else { return false };
                let other = (other.a, other.b);
                // How many sides further along the contour the other one is. The corner this side starts at
                // is also the end of the side before it, and the sides next to this one share its ends.
                let after = (j + count - i) % count;
                let at_corner = (1..count - 1).contains(&after) && beside(l.a, other.0, other.1) <= inner + CLOSE;
                let at_side = (2..count - 1).contains(&after) && (meet((l.a, l.b), other) || meet(*moved, *other_moved));
                at_corner || at_side
            };
            outline.any_near(Rect::from_points(l.a, l.b).inflate(window, window), work, near)
        })
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{Affine, rotate_deg, shapes};

    use super::*;
    use crate::reach::Areas;

    fn rectangle(x: f64, y: f64, width: f64, height: f64) -> PathData {
        shapes::rectangle(Rect::new(x, y, x + width, y + height))
    }

    fn circle(x: f64, radius: f64) -> PathData {
        shapes::ellipse(Rect::new(x - radius, -radius, x + radius, radius))
    }

    fn polygon<const N: usize>(corners: [(f64, f64); N]) -> PathData {
        PathData::single(SubPath::polyline(&corners.map(Point::from), true))
    }

    /// `path` running the other way, as it does around a hole.
    fn hole(mut path: PathData) -> PathData {
        path.reverse();
        path
    }

    /// How many contours of `clip` are moved, can grow alone and go together when it grows by `by`.
    fn sorted(clip: &PathData, by: f64, join: po::Join) -> [usize; 3] {
        let Growth { moved, alone, together } = Growth::new(clip, by, join);
        [moved, alone, together].map(|path| path.subpaths.len())
    }

    /// Only a contour that stays clear of all others can grow alone, and only one whose corners all move is
    /// moved: as it is, turned, and far from the origin. Many of the cases lie on the two sides of a limit.
    #[test]
    fn contours_are_sorted_by_what_it_takes_to_grow_them() {
        let square = || rectangle(0.0, 0.0, 10.0, 10.0);
        let around = || [rectangle(0.0, 0.0, 40.0, 40.0), hole(rectangle(10.0, 10.0, 20.0, 20.0))];
        // A frame with an opening in its right side.
        let frame = |height: f64| {
            let (top, bottom) = (9.0, 9.0 + height);
            polygon([
                (0.0, 0.0),
                (20.0, 0.0),
                (20.0, top),
                (16.0, top),
                (16.0, 4.0),
                (4.0, 4.0),
                (4.0, 16.0),
                (16.0, 16.0),
                (16.0, bottom),
                (20.0, bottom),
                (20.0, 20.0),
                (0.0, 20.0),
            ])
        };
        let angle = |width: f64| polygon([(0.0, 0.0), (10.0, 0.0), (10.0, width), (width, width), (width, 10.0), (0.0, 10.0)]);
        let notch = polygon([(0.0, 0.0), (4.0, 0.0), (4.0, 0.3), (6.0, 0.3), (6.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)]);
        // The point of this notch lies outside the side across from it, and inside once both have moved.
        let through = polygon([(1.0, 7.0), (10.0, 3.0), (7.0, 12.0), (5.0, 3.0), (2.0, 12.0)]);
        // The bounds of this triangle overlap those of a square that it stays clear of.
        let triangle = polygon([(20.0, 30.0), (40.0, 5.0), (40.0, 30.0)]);
        for (what, parts, expected) in [
            ("a square", vec![square()], [1, 0, 0]),
            ("a circle", vec![circle(0.0, 5.0)], [0, 0, 1]),
            ("a square with a hole", vec![square(), hole(rectangle(3.0, 3.0, 4.0, 4.0))], [2, 0, 0]),
            ("squares apart", vec![square(), rectangle(11.44, 0.0, 10.0, 10.0)], [2, 0, 0]),
            ("squares near each other", vec![square(), rectangle(11.43, 0.0, 10.0, 10.0)], [0, 0, 2]),
            ("circles apart", vec![circle(0.0, 5.0), circle(14.1, 5.0)], [0, 2, 0]),
            ("circles near each other", vec![circle(0.0, 5.0), circle(14.0, 5.0)], [0, 0, 2]),
            ("a third square far from them", vec![square(), rectangle(11.0, 0.0, 10.0, 10.0), rectangle(31.0, 0.0, 10.0, 10.0)], [1, 0, 2]),
            ("a triangle beside them", vec![square(), rectangle(11.0, 0.0, 10.0, 10.0), triangle], [1, 0, 2]),
            ("the same square twice", vec![square(), square()], [0, 0, 2]),
            ("a square in one that runs the same way", vec![square(), rectangle(3.0, 3.0, 4.0, 4.0)], [0, 0, 2]),
            ("a hole that stays open", vec![square(), hole(rectangle(4.5, 3.0, 1.1, 4.0))], [2, 0, 0]),
            ("a hole that closes", vec![square(), hole(rectangle(4.5, 3.0, 1.0, 4.0))], [1, 1, 0]),
            ("a hole whose sides would pass each other", vec![square(), hole(rectangle(4.5, 3.0, 0.9, 4.0))], [1, 1, 0]),
            ("a hole that all but closes", vec![square(), hole(polygon([(3.0, 3.0), (5.04, 3.0), (3.0, 4.53)]))], [1, 1, 0]),
            ("a hole beside the area", vec![square(), hole(rectangle(20.0, 3.0, 4.0, 4.0))], [1, 0, 1]),
            ("an island", around().into_iter().chain([rectangle(12.0, 12.0, 16.0, 16.0)]).collect(), [3, 0, 0]),
            ("an island near the side of its hole", around().into_iter().chain([rectangle(11.0, 11.0, 18.0, 18.0)]).collect(), [0, 0, 3]),
            ("an opening that stays", vec![frame(1.1)], [1, 0, 0]),
            ("an opening that closes", vec![frame(1.0)], [0, 1, 0]),
            ("a corner as far into the area as it goes out", vec![angle(0.75)], [1, 0, 0]),
            ("a corner further in than that", vec![angle(0.7)], [0, 1, 0]),
            ("a corner", vec![polygon([(0.0, 0.0), (20.0, 0.0), (0.0, 12.0)])], [1, 0, 0]),
            ("a corner that is cut off", vec![polygon([(0.0, 0.0), (20.0, 0.0), (0.0, 8.0)])], [0, 1, 0]),
            ("a corner that is almost straight", vec![polygon([(0.0, 0.0), (5.0, -0.001), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)])], [0, 1, 0]),
            ("sides that go away", vec![notch], [0, 1, 0]),
            ("a contour that crosses itself", vec![polygon([(0.0, 0.0), (10.0, 10.0), (10.0, 0.0), (0.0, 10.0)])], [0, 0, 1]),
            ("a notch that goes through the far side", vec![through], [0, 1, 0]),
            ("a line there and back", vec![polygon([(0.0, 0.0), (10.0, 0.0)])], [0, 1, 0]),
            ("a single point beside a square", vec![square(), polygon([(20.0, 0.0)])], [1, 0, 0]),
            ("nothing", vec![], [0, 0, 0]),
        ] {
            let clip = PathData::new(parts.into_iter().flat_map(|part: PathData| part.subpaths).collect());
            let turned = clip.transformed(rotate_deg(30.0));
            let far = turned.transformed(Affine::translate((16_000.0, 12_000.0)));
            let found = [clip, turned, far].map(|clip| sorted(&clip, 0.5, po::Join::Miter));
            assert_eq!(found, [expected; 3], "{what}");
        }
    }

    /// The image of the places where bars cross goes up to 1 pt under what is painted beside them, so its
    /// clip has more corners than the places do. Each of its contours still grows by moving them.
    #[test]
    fn the_clip_of_an_image_where_bars_cross_moves() {
        let parts = |x: f64, y: f64, width: f64, height: f64| {
            let part = move |i: i32| rectangle(x + 7.5 * f64::from(i % 4), y + 7.5 * f64::from(i / 4), width, height).subpaths;
            PathData::new((0..16).flat_map(part).collect())
        };
        // The places themselves, the rest of the bars across and of those down, and the page between them.
        let given = [parts(0.0, 0.0, 4.0, 4.0), parts(4.0, 0.0, 3.5, 4.0), parts(0.0, 4.0, 4.0, 3.5), parts(4.0, 4.0, 3.5, 3.5)];
        for angle in [0.0, 30.0] {
            let paths = given.each_ref().map(|path| path.transformed(rotate_deg(angle)));
            let [image, ..] = &paths;
            let mut areas = Areas::new(paths.iter().map(|path| (path, 0)), 1, 0.25);
            let clip = areas.extended(0, image, &mut { usize::MAX }).unwrap();
            assert!(clip.anchor_count() > 2 * image.anchor_count(), "{} corners at {angle} degrees", clip.anchor_count());
            assert_eq!(sorted(&clip, 0.06, po::Join::Miter), [16, 0, 0], "at {angle} degrees");
        }
    }

    /// Contours that an offset changes in another way than by moving their corners outward all go
    /// together: with other joins, with a distance that isn't one to grow by, and when one is open.
    #[test]
    fn contours_that_do_not_just_grow_go_together() {
        let mut clip = rectangle(0.0, 0.0, 10.0, 10.0);
        clip.subpaths.extend(rectangle(20.0, 0.0, 10.0, 10.0).subpaths);
        assert_eq!(sorted(&clip, 0.5, po::Join::Miter), [2, 0, 0]);
        for join in [po::Join::Bevel, po::Join::Round] {
            assert_eq!(sorted(&clip, 0.5, join), [0, 0, 2], "{join:?}");
        }
        for by in [0.0, -0.5, f64::NAN, f64::INFINITY] {
            assert_eq!(sorted(&clip, by, po::Join::Miter), [0, 0, 2], "by {by}");
        }
        clip.subpaths.push(SubPath::polyline(&[(40.0, 0.0), (40.0, 10.0), (50.0, 10.0)].map(Point::from), false));
        assert_eq!(sorted(&clip, 0.5, po::Join::Miter), [0, 0, 3], "with an open one");
    }

    /// Bars that cross each other have so many lines side by side that sorting them stops: all go
    /// together then, also a square far from them that would move with fewer bars.
    #[test]
    fn a_clip_that_takes_too_much_work_to_sort_goes_together() {
        let clip = |bars: i32| {
            let length = 3.0 * f64::from(bars);
            let across = (0..bars).map(|i| rectangle(0.0, 3.0 * f64::from(i), length, 0.5));
            let down = (0..bars).map(|i| rectangle(3.0 * f64::from(i), 0.0, 0.5, length));
            let square = rectangle(length + 50.0, 0.0, 10.0, 10.0);
            PathData::new(across.chain(down).chain([square]).flat_map(|part| part.subpaths).collect())
        };
        assert_eq!([50, 500].map(|bars| sorted(&clip(bars), 0.5, po::Join::Miter)), [[1, 0, 100], [0, 0, 1001]]);
    }
}
