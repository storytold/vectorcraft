//! What lies under the object being written, in the transparency group that the object mixes with
//! ([`Backdrop`]).

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::hash::{DefaultHasher, Hash, Hasher};

use craft_geom::{BezPath, FillRule, PathEl, Point, Rect, Shape, flatten};

use super::{INSIDE_TOL, Op, convex_polygon, el_points, inside};

/// Most filled convex polygons that [`Backdrop`] keeps: the largest ones.
const MAX_BACKGROUNDS: usize = 64;
/// Most corners of such a polygon.
const MAX_CORNERS: usize = 32;
/// Most points of a flattened outline for which a fill covers another one with the same outline. Each format
/// paints such a fill with all its points.
const MAX_MATCHING_POINTS: usize = 4_000;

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

    /// Does one of the fills read from `ops` cover `area`, the area of `op`? A convex polygon around the area
    /// does. If `op` is a fill, one with the same outline does too, when the outline has at most
    /// [`MAX_MATCHING_POINTS`] points, flattened to within a quarter of a device unit of `unit` points. The
    /// covering fill must not be clipped by more than `op` is.
    pub fn covers(&self, ops: &[Op], op: &Op, area: &BezPath, unit: f64) -> bool {
        let around = || std::iter::once(None).chain(self.clips.iter().copied().map(Some));
        let hash = outline_hash(op);
        let same = |clip: Option<usize>| self.outlines.get(&(clip, hash)).and_then(|at| ops.get(*at)).is_some_and(|o| same_outline(o, op));
        if around().any(same) {
            let mut points = 0;
            flatten(area.iter(), unit / 4.0, |el| points += usize::from(matches!(el, PathEl::MoveTo(_) | PathEl::LineTo(_))));
            if points <= MAX_MATCHING_POINTS {
                return true;
            }
        }
        let bounds = area.bounding_box();
        let holds = |b: &Background| {
            b.bounds.inflate(INSIDE_TOL, INSIDE_TOL).contains_rect(bounds)
                && around().any(|clip| clip == b.clip)
                && area.elements().iter().flat_map(el_points).all(|p| inside(&b.corners, p))
        };
        self.backgrounds.iter().any(holds)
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
        Op::Fill { path, rule: FillRule::NonZero, rgb: [255; 3], paint: None }
    }

    /// A rectangle `side` wide and high from `x`, 0.
    fn square(x: f64, side: f64) -> Op {
        fill(Rect::new(x, 0.0, x + side, side).to_path(0.1))
    }

    /// Does the last of `ops`, a fill, lie on one of the others?
    fn covered(ops: &[Op]) -> bool {
        let Some((op @ Op::Fill { path, .. }, below)) = ops.split_last() else { panic!("a fill: {ops:?}") };
        let mut backdrop = Backdrop::default();
        backdrop.read(below);
        backdrop.covers(below, op, path, 1.0 / 16.0)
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
