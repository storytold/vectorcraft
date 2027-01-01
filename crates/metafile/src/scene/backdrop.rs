//! What lies under the object being written, in the transparency group that the object mixes with
//! ([`Backdrop`]), and the device units that both are written in ([`Device`]).

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::hash::{DefaultHasher, Hash, Hasher};

use craft_geom::{Affine, BezPath, FillRule, PathEl, Point, Rect, Shape, flatten};

use super::{INSIDE_TOL, Op, convex_polygon, el_points, inside};

/// Most filled convex polygons that [`Backdrop`] keeps: the largest ones.
const MAX_BACKGROUNDS: usize = 64;
/// Most corners of such a polygon.
const MAX_CORNERS: usize = 32;
/// Most points of a flattened outline for which a fill covers another one with the same outline. Each format
/// paints such a fill with all its points.
const MAX_MATCHING_POINTS: usize = 4_000;
/// The least distance in device units from an area to the slanted sides of a polygon that covers it. Rounding moves
/// a point of the area and such a side toward each other by at most √2 units. Uniting or cutting an outline moves
/// its points by less than the rest.
const CLEARANCE: f64 = 2.0;

/// The device units of a writer, which rounds the points of a path to whole ones.
#[derive(Clone, Copy, Debug)]
pub(super) struct Device {
    /// The size of a unit in points.
    pub unit: f64,
    /// Maps the space being drawn in to device units.
    pub to_dev: Affine,
    /// The writer limits each coordinate to this many units on either side of zero.
    pub most: f64,
}

impl Device {
    /// Each of `points` in device units, and where the writer puts it.
    fn written(&self, points: &[Point]) -> Vec<(Point, Point)> {
        let whole = |v: f64| v.round().clamp(-self.most, self.most);
        points.iter().map(|p| self.to_dev * *p).map(|p| (p, Point::new(whole(p.x), whole(p.y)))).collect()
    }

    /// Does an area in the convex polygon `hull` still lie in it once the writer has rounded the points of both?
    /// `points` are the points of the area, from [`Self::written`]. It does when one of these holds for each side of
    /// the polygon:
    /// - The side is level or upright once rounded, and no rounded point of the area is past it.
    /// - The area is [`CLEARANCE`] inside the side, and the writer only rounds the ends of the side: [`Self::most`]
    ///   does not move them.
    fn keeps_inside(&self, hull: &[Point], points: &[(Point, Point)]) -> bool {
        let hull = self.written(hull);
        let only_rounded = |p: &Point, to: &Point| (p.x - to.x).abs() <= 0.5 && (p.y - to.y).abs() <= 0.5;
        // A mirrored placement turns the polygon around.
        let turn = self.to_dev.determinant().signum();
        hull.iter().zip(hull.iter().cycle().skip(1)).all(|((a, from), (b, to))| {
            let straight = from.x == to.x || from.y == to.y;
            let reaches = |p: &Point| turn * (*to - *from).cross(*p - *from) >= 0.0;
            let clear = |p: &Point| turn * (*b - *a).cross(*p - *a) >= CLEARANCE * (*b - *a).hypot();
            (straight && points.iter().all(|(_, p)| reaches(p)))
                || (only_rounded(a, from) && only_rounded(b, to) && points.iter().all(|(p, _)| clear(p)))
        })
    }
}

/// A filled convex polygon.
struct Background {
    corners: Vec<Point>,
    bounds: Rect,
    /// The innermost clip around it, numbered as in [`Backdrop::clips`].
    clip: Option<usize>,
}

/// The fills of one transparency group. It reads them from the operations of the scene when a shape over them
/// is looked at ([`Self::read`]).
#[derive(Default)]
pub(super) struct Backdrop {
    /// The first operation of the group that is not read yet.
    next: usize,
    /// The clips of the group that hold before `next`, the innermost last. Each has the number of the
    /// first operation that clips to the same outline inside the same clips.
    clips: Vec<usize>,
    /// The first fill and the first clip with each outline, by the innermost clip around it and a hash of the
    /// outline.
    outlines: HashMap<(Option<usize>, u64), usize>,
    /// The largest filled convex polygons, the largest first.
    backgrounds: Vec<Background>,
}

impl Backdrop {
    /// The backdrop of a group whose art starts at operation `start`.
    pub fn starting_at(start: usize) -> Self {
        Self { next: start, ..Self::default() }
    }

    /// Read the operations of `ops` that are not read yet.
    pub fn read(&mut self, ops: &[Op]) {
        self.read_ops(ops, true);
    }

    /// Read only the clips of the operations of `ops` that are not read yet, and leave out their fills.
    pub fn read_clips(&mut self, ops: &[Op]) {
        self.read_ops(ops, false);
    }

    fn read_ops(&mut self, ops: &[Op], fills: bool) {
        for (at, op) in ops.iter().enumerate().skip(self.next) {
            match op {
                Op::Clip { .. } => {
                    let clip = self.first_like(ops, at, op);
                    self.clips.push(clip);
                }
                Op::Unclip => {
                    self.clips.pop();
                }
                Op::Fill { path, .. } if fills => {
                    self.first_like(ops, at, op);
                    self.add_background(path);
                }
                _ => {}
            }
        }
        self.next = self.next.max(ops.len());
    }

    /// Does one of the fills read from `ops` cover `area`, the area of `op`, in the units of `device`? A convex
    /// polygon around the area does, if the area still lies in it once the writer has rounded the points of both.
    /// If `op` is a fill that is inverted by its own outline, one with the same outline does too, when the outline has
    /// at most [`MAX_MATCHING_POINTS`] points, flattened to within a quarter of a device unit. The covering fill must
    /// not be clipped by more than `op` is.
    pub fn covers(&self, ops: &[Op], op: &Op, area: &BezPath, device: &Device) -> bool {
        let around = || std::iter::once(None).chain(self.clips.iter().copied().map(Some));
        let hash = outline_hash(op);
        let same = |clip: Option<usize>| self.outlines.get(&(clip, hash)).and_then(|at| ops.get(*at)).is_some_and(|o| same_outline(o, op));
        if matches!(op, Op::Fill { wide: None, .. }) && around().any(same) {
            let mut points = 0;
            flatten((device.to_dev * area).iter(), 0.25, |el| points += usize::from(matches!(el, PathEl::MoveTo(_) | PathEl::LineTo(_))));
            if points <= MAX_MATCHING_POINTS {
                return true;
            }
        }
        let bounds = area.bounding_box();
        let near = |b: &Background| b.bounds.inflate(INSIDE_TOL, INSIDE_TOL).contains_rect(bounds) && around().any(|clip| clip == b.clip);
        let mut backgrounds = self.backgrounds.iter().filter(|b| near(b)).peekable();
        if backgrounds.peek().is_none() {
            return false;
        }
        let points: Vec<Point> = area.elements().iter().flat_map(el_points).collect();
        let written = device.written(&points);
        backgrounds.any(|b| points.iter().all(|p| inside(&b.corners, *p)) && device.keeps_inside(&b.corners, &written))
    }

    /// The first operation with the outline of `op` inside the clips that hold now: `at`, the number of
    /// `op`, when none came before it, or when the first one with its hash has another outline.
    fn first_like(&mut self, ops: &[Op], at: usize, op: &Op) -> usize {
        match self.outlines.entry((self.clips.last().copied(), outline_hash(op))) {
            Entry::Occupied(e) if ops.get(*e.get()).is_some_and(|o| same_outline(o, op)) => *e.get(),
            Entry::Occupied(_) => at,
            Entry::Vacant(e) => *e.insert(at),
        }
    }

    /// Keep the filled `path` if it is a convex polygon and one of the largest.
    fn add_background(&mut self, path: &BezPath) {
        let bounds = path.bounding_box();
        let at = self.backgrounds.partition_point(|b| b.bounds.area() >= bounds.area());
        // A figure has an element for each corner, one to close it and maybe a line back to its start.
        if at < MAX_BACKGROUNDS
            && path.elements().len() <= MAX_CORNERS + 2
            && let Some(corners) = convex_polygon(path).filter(|corners| corners.len() <= MAX_CORNERS)
        {
            self.backgrounds.insert(at, Background { corners, bounds, clip: self.clips.last().copied() });
            self.backgrounds.truncate(MAX_BACKGROUNDS);
        }
    }
}

/// The path and the fill rule of a fill or a clip, and whether it is a clip. `None` for any other operation.
fn outline(op: &Op) -> Option<(&BezPath, FillRule, bool)> {
    match op {
        Op::Fill { path, rule, .. } => Some((path, *rule, false)),
        Op::Clip { path, rule } => Some((path, *rule, true)),
        _ => None,
    }
}

/// Are `a` and `b` two fills, in any colors, or two clips, with the same outline?
fn same_outline(a: &Op, b: &Op) -> bool {
    outline(a).is_some() && outline(a) == outline(b)
}

/// A hash of the [`outline`] of `op`: equal for two operations with the [`same_outline`].
fn outline_hash(op: &Op) -> u64 {
    // Zero and negative zero are equal.
    let bits = |v: f64| if v == 0.0 { 0 } else { v.to_bits() };
    let mut hash = DefaultHasher::new();
    if let Some((path, rule, clip)) = outline(op) {
        (rule, clip).hash(&mut hash);
        for el in path.elements() {
            std::mem::discriminant(el).hash(&mut hash);
            el_points(el).for_each(|p| (bits(p.x), bits(p.y)).hash(&mut hash));
        }
    }
    hash.finish()
}

#[cfg(test)]
mod tests {
    use craft_geom::Vec2;

    use super::*;

    fn fill(path: BezPath) -> Op {
        Op::Fill { path, rule: FillRule::NonZero, rgb: [255; 3], paint: None, wide: None }
    }

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Op {
        fill(Rect::new(x0, y0, x1, y1).to_path(0.1))
    }

    /// A rectangle `side` wide and high from `x`, 0.
    fn square(x: f64, side: f64) -> Op {
        rect(x, 0.0, x + side, side)
    }

    /// The closed figure with the corners `points`.
    fn polygon(points: &[(f64, f64)]) -> Op {
        let mut path = BezPath::new();
        path.move_to(points[0]);
        points[1..].iter().for_each(|p| path.line_to(*p));
        path.close_path();
        fill(path)
    }

    /// A triangle whose slanted side runs from (100, 0) to (0, 100).
    fn triangle() -> Op {
        polygon(&[(0.0, 0.0), (100.0, 0.0), (0.0, 100.0)])
    }

    /// Does the last of `ops`, a fill, lie on one of the others? A point has 16 device units.
    fn covered(ops: &[Op]) -> bool {
        covered_in(ops, Affine::scale(16.0), f64::INFINITY)
    }

    /// [`covered`] in the device units that `to_dev` maps the fills to, with coordinates of at most `most` units.
    fn covered_in(ops: &[Op], to_dev: Affine, most: f64) -> bool {
        let Some((op @ Op::Fill { path, .. }, below)) = ops.split_last() else { panic!("a fill: {ops:?}") };
        let mut backdrop = Backdrop::default();
        backdrop.read(below);
        backdrop.covers(below, op, path, &Device { unit: 1.0, to_dev, most })
    }

    /// The square ends 2.1 or 1.9 device units from the slanted side.
    #[test]
    fn an_area_stays_two_device_units_inside_a_slanted_side() {
        for (to_dev, units) in [(Affine::IDENTITY, 1.0), (Affine::FLIP_X, 1.0), (Affine::scale(3.0), 3.0), (Affine::scale(0.5), 0.5)] {
            for (left, covers) in [(2.1, true), (1.9, false)] {
                let end = 50.0 - left / units * std::f64::consts::FRAC_1_SQRT_2;
                assert_eq!(covered_in(&[triangle(), rect(10.0, 10.0, end, end)], to_dev, f64::INFINITY), covers, "{to_dev:?}, {left} units");
            }
        }
    }

    #[test]
    fn an_area_reaches_a_side_that_is_level_or_upright_once_rounded() {
        let top = |left: f64, right: f64| polygon(&[(0.0, left), (100.0, right), (100.0, 50.0), (0.0, 50.0)]);
        // Both ends of its side from (100.1, 50.05) to (99.4, 50.45) are in one row, which the rectangle passes.
        let cut_corner = polygon(&[(0.0, 0.0), (100.1, 0.0), (100.1, 50.05), (99.4, 50.45), (0.0, 90.2)]);
        for (name, below, area, angle, covers) in [
            ("a level and an upright side", triangle(), square(0.0, 40.0), 0.0, true),
            ("the same sides, turned", triangle(), square(0.0, 40.0), 0.5, false),
            ("both ends in one row of units", top(0.2, 0.4), rect(10.0, 0.4, 90.0, 40.0), 0.0, true),
            ("the ends in two rows of units", top(0.4, 0.6), rect(10.0, 0.6, 90.0, 40.0), 0.0, false),
            ("a hair past a level side, in the row before it", top(10.5, 10.5), rect(10.0, 10.5 - 1e-7, 90.0, 40.0), 0.0, false),
            ("a short level side", cut_corner, rect(5.0, 5.0, 40.0, 60.0), 0.0, true),
        ] {
            assert_eq!(covered_in(&[below, area], Affine::rotate(angle), f64::INFINITY), covers, "{name}");
        }
    }

    /// Coordinates end at 100 units. This moves a corner at 100.6 by more than rounding does, which turns the slanted
    /// side of a triangle.
    #[test]
    fn a_slanted_side_that_ends_past_the_largest_coordinate_covers_nothing() {
        let triangle = |x: f64, y: f64| polygon(&[(0.0, 0.0), (x, 0.0), (0.0, y)]);
        for (below, covers) in
            [(triangle(100.4, 50.0), true), (triangle(100.6, 50.0), false), (triangle(50.0, 100.6), false), (square(0.0, 200.0), true)]
        {
            let ops = [below, rect(10.0, 10.0, 15.0, 15.0)];
            assert_eq!(covered_in(&ops, Affine::IDENTITY, 100.0), covers, "{ops:?}");
        }
    }

    /// Around a small square, closed with and without a line back to the start.
    #[test]
    fn a_polygon_of_more_than_32_corners_is_no_background() {
        for (corners, back, covers) in [(4, false, true), (32, false, true), (32, true, true), (33, false, false), (33, true, false)] {
            let corner = |i: u32| (Vec2::from_angle(std::f64::consts::TAU * f64::from(i) / f64::from(corners)) * 9.0).to_point();
            let mut round = BezPath::new();
            round.move_to(corner(0));
            (1..corners).for_each(|i| round.line_to(corner(i)));
            if back {
                round.line_to(corner(0));
            }
            round.close_path();
            assert_eq!(covered(&[fill(round), square(0.0, 1.0)]), covers, "{corners} corners, back={back}");
        }
    }

    /// The figure has a dent, so only the same outline covers it. The last line of the open one ends where it
    /// started.
    #[test]
    fn a_closed_figure_is_found_above_an_open_one_through_the_same_points() {
        let dented = |close: bool| {
            let mut path = BezPath::new();
            path.move_to((0.0, 0.0));
            [(9.0, 0.0), (9.0, 9.0), (6.0, 3.0), (0.0, 0.0)].into_iter().for_each(|p| path.line_to(p));
            if close {
                path.close_path();
            }
            fill(path)
        };
        assert!(!covered(&[dented(false), dented(true)]));
        assert!(covered(&[dented(false), dented(true), dented(true)]));
    }

    #[test]
    fn the_largest_64_polygons_are_backgrounds() {
        for (larger, covers) in [(63, true), (64, false)] {
            let mut ops = vec![square(0.0, 9.0)];
            ops.extend((0..larger).map(|i| square(100.0 + 10.0 * f64::from(i), 10.0)));
            ops.push(square(1.0, 2.0));
            assert_eq!(covered(&ops), covers, "{larger} larger ones");
        }
    }
}
