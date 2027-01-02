//! Whether two objects whose boxes overlap paint over each other. The hole of a ring and the inside of a
//! frame are in the box of the object, and it doesn't paint them. What isn't a path, and what takes too
//! many steps to tell, counts as painting over the other object.

use std::borrow::Cow;

use kurbo::{Line, ParamCurveNearest, Point, Rect};

use super::cover::stroked;
use super::overlap::{Edge, chords, spend};
use super::{AppearanceItem, FillRule, HashMap, LineCap, Node, NodeId, NodeKind};

/// How near each other, in points, the sides of two areas count as meeting: more than the curves and the
/// outlines of strokes are off by.
const CLEAR: f64 = 0.05;

/// How far, in points, the straight sides that stand for a curve may be from it.
const SIDE_ERROR: f64 = 0.01;

/// The width of the widest stroke outlined, in points.
const MAX_WIDTH: f64 = 10_000.0;

/// The most steps one import takes to compare areas: the elements of paths and the pairs of sides looked at.
const MAX_WORK: usize = 1 << 26;

/// [`MAX_WORK`], lowered by tests that need an import past it.
#[cfg(not(test))]
fn max_work() -> usize {
    MAX_WORK
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_MAX_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_WORK) };
}

#[cfg(test)]
fn max_work() -> usize {
    TEST_MAX_WORK.with(std::cell::Cell::get)
}

/// The most sides of all the areas compared, for their memory.
const MAX_SIDES: usize = 1 << 21;

/// The estimated steps per path element for the work charge and side budget check before outlining a stroke.
const STROKE_STEPS: usize = 64;

/// An area that a path paints: its fill, or its stroke without the gaps of its dashes.
struct Area {
    /// The sides of its contours, one contour after another.
    sides: Vec<Edge>,
    rule: FillRule,
    bounds: Rect,
}

impl Area {
    /// `None`: the steps ran out.
    fn is_apart(&self, other: &Self, work: &mut usize) -> Option<bool> {
        let [mine, others] = [self.bounds, other.bounds].map(|b| b.inflate(CLEAR, CLEAR));
        if !mine.overlaps(others) {
            return Some(true);
        }
        spend(work, self.sides.len() + other.sides.len())?;
        // Only sides in both boxes can meet.
        let shared = mine.intersect(others);
        let in_shared = |sides: &[Edge]| -> Vec<Edge> { sides.iter().copied().filter(|(p, q)| Rect::from_points(*p, *q).overlaps(shared)).collect() };
        let (mine, others) = (in_shared(&self.sides), in_shared(&other.sides));
        spend(work, mine.len().saturating_mul(others.len()))?;
        if mine.iter().any(|a| others.iter().any(|b| meet(*a, *b))) {
            return Some(false);
        }
        // No sides meet, so each contour is all inside the other area or all outside it.
        Some(!self.holds_a_contour(other, work)? && !other.holds_a_contour(self, work)?)
    }

    /// Does a contour of `other` start inside this area? `None`: the steps ran out.
    fn holds_a_contour(&self, other: &Self, work: &mut usize) -> Option<bool> {
        let mut before = None;
        for &(from, to) in &other.sides {
            if before != Some(from) {
                spend(work, self.sides.len())?;
                if self.holds(from) {
                    return Some(true);
                }
            }
            before = Some(to);
        }
        Some(false)
    }

    fn holds(&self, p: Point) -> bool {
        let mut winding = 0_i64;
        for (a, b) in &self.sides {
            // The sides to the right of the point that cross its height.
            if (a.y <= p.y) != (b.y <= p.y) && a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) > p.x {
                winding += if a.y < b.y { 1 } else { -1 };
            }
        }
        match self.rule {
            FillRule::NonZero => winding != 0,
            FillRule::EvenOdd => winding % 2 != 0,
        }
    }
}

/// Do two sides cross, or are they within [`CLEAR`] of each other?
fn meet((a, b): Edge, (c, d): Edge) -> bool {
    if !Rect::from_points(a, b).inflate(CLEAR, CLEAR).overlaps(Rect::from_points(c, d)) {
        return false;
    }
    let turn = |from: Point, to: Point, p: Point| (to - from).cross(p - from);
    if turn(a, b, c) * turn(a, b, d) < 0.0 && turn(c, d, a) * turn(c, d, b) < 0.0 {
        return true;
    }
    let near = |p: Point, from: Point, to: Point| Line::new(from, to).nearest(p, 1e-6).distance_sq <= CLEAR * CLEAR;
    near(a, c, d) || near(b, c, d) || near(c, a, b) || near(d, a, b)
}

/// The areas of the objects compared so far.
pub(super) struct Areas {
    /// By object. `None`: it isn't a path, or takes too many sides.
    of: HashMap<NodeId, Option<Vec<Area>>>,
    work: usize,
    sides_left: usize,
}

impl Default for Areas {
    fn default() -> Self {
        Self { of: HashMap::new(), work: max_work(), sides_left: MAX_SIDES }
    }
}

impl Areas {
    /// May `a` and `b` paint over each other?
    pub(super) fn may_overlap(&mut self, a: &Node, b: &Node) -> bool {
        for n in [a, b] {
            if !self.of.contains_key(&n.id) {
                let areas = self.read(n);
                self.of.insert(n.id, areas);
            }
        }
        let (Some(Some(first)), Some(Some(second))) = (self.of.get(&a.id), self.of.get(&b.id)) else { return true };
        let work = &mut self.work;
        !first.iter().all(|a| second.iter().all(|b| a.is_apart(b, work) == Some(true)))
    }

    /// The areas that `n` paints. A clip or a mask on it only takes from them.
    fn read(&mut self, n: &Node) -> Option<Vec<Area>> {
        let NodeKind::Path { path, rule, .. } = &n.kind else { return None };
        spend(&mut self.work, path.subpaths.iter().map(|s| s.anchors.len() + 1).sum())?;
        let path = path.to_bezpath();
        let mut areas = vec![];
        for item in n.appearance.items.iter().filter(|item| !item.paint().is_none()) {
            let (outline, rule) = match item {
                AppearanceItem::Fill(_) => (Cow::Borrowed(&path), *rule),
                // The cap of a dash next to a corner can reach past the solid stroke.
                AppearanceItem::Stroke(st) if (st.dash.is_some() && st.cap != LineCap::Butt) || st.width > MAX_WIDTH => {
                    return None;
                }
                AppearanceItem::Stroke(st) => {
                    let steps = path.elements().len().saturating_mul(STROKE_STEPS);
                    if steps > self.sides_left {
                        return None;
                    }
                    spend(&mut self.work, steps)?;
                    (Cow::Owned(stroked(&path, st)?), FillRule::NonZero)
                }
            };
            if !outline.is_finite() {
                return None;
            }
            spend(&mut self.work, outline.elements().len())?;
            let sides = chords(&outline, SIDE_ERROR, &mut self.work, self.sides_left)?;
            self.sides_left -= sides.len();
            let bounds = sides.iter().map(|(p, q)| Rect::from_points(*p, *q)).reduce(|a, b| a.union(b));
            // Without sides it paints nothing.
            areas.extend(bounds.map(|bounds| Area { sides, rule, bounds }));
        }
        Some(areas)
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::PathData;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Dash, LineJoin};

    use super::*;

    /// A path filled with the even-odd rule, or stroked 2 points wide.
    fn path(id: u64, svg: &str, stroke: bool) -> Node {
        let black = || Paint::solid(Color::BLACK);
        let look = if stroke { Appearance::basic(Paint::None, black(), 2.0) } else { Appearance::basic(black(), Paint::None, 1.0) };
        let mut n = Node::path(NodeId(id), PathData::from_bezpath(&kurbo::BezPath::from_svg(svg).unwrap()), look);
        if let NodeKind::Path { rule, .. } = &mut n.kind {
            *rule = FillRule::EvenOdd;
        }
        n
    }

    const RING: &str = "M0 0 H100 V100 H0 Z M20 20 H80 V80 H20 Z";
    /// The square from 0 to 100.
    const SQUARE: &str = "M0 0 H100 V100 H0 Z";
    /// A circle of radius 40 round 50, 50.
    const CIRCLE: &str = "M90 50 C90 72.09 72.09 90 50 90 C27.91 90 10 72.09 10 50 C10 27.91 27.91 10 50 10 C72.09 10 90 27.91 90 50 Z";

    #[test]
    fn a_path_in_the_hole_of_another_is_apart_from_it() {
        for (outer, stroked, inner, overlap) in [
            (RING, false, "M30 30 H70 V70 H30 Z", false),
            (RING, false, "M10 40 H70 V70 H10 Z", true),
            // In the ring's own area, with no sides that meet.
            (RING, false, "M5 5 H15 V15 H5 Z", true),
            // Against the side of the hole.
            (RING, false, "M20 30 H70 V70 H20 Z", true),
            (SQUARE, true, "M10 10 H90 V90 H10 Z", false),
            (SQUARE, false, "M10 10 H90 V90 H10 Z", true),
            // The corner of the circle's box, and a square that reaches into the circle there.
            (CIRCLE, false, "M10 10 H18 V18 H10 Z", false),
            (CIRCLE, false, "M10 10 H30 V30 H10 Z", true),
        ] {
            let (a, b) = (path(1, outer, stroked), path(2, inner, false));
            assert_eq!([Areas::default().may_overlap(&a, &b), Areas::default().may_overlap(&b, &a)], [overlap; 2], "{outer} | {inner}");
        }
    }

    /// With the nonzero rule, a contour inside another one is a hole only when it runs the other way round.
    #[test]
    fn a_hole_of_the_nonzero_rule_runs_the_other_way_round() {
        const OTHER_WAY: &str = "M0 0 H100 V100 H0 Z M20 20 V80 H80 V20 Z";
        let inside = path(2, "M30 30 H70 V70 H30 Z", false);
        for (outer, fill_rule, overlap) in [
            (RING, FillRule::EvenOdd, false),
            (RING, FillRule::NonZero, true),
            (OTHER_WAY, FillRule::EvenOdd, false),
            (OTHER_WAY, FillRule::NonZero, false),
        ] {
            let mut ring = path(1, outer, false);
            if let NodeKind::Path { rule, .. } = &mut ring.kind {
                *rule = fill_rule;
            }
            assert_eq!(Areas::default().may_overlap(&ring, &inside), overlap, "{outer} {fill_rule:?}");
        }
    }

    /// The caps of dashes can reach past the solid stroke, so such a stroke counts by its box. Dashes that
    /// end square to the line stay in it.
    #[test]
    fn a_dashed_stroke_counts_by_its_box_when_its_dashes_have_caps() {
        let inside = path(2, "M10 10 H90 V90 H10 Z", false);
        for (cap, overlap) in [(LineCap::Butt, false), (LineCap::Round, true), (LineCap::Square, true)] {
            let mut frame = path(1, SQUARE, true);
            for item in &mut frame.appearance.items {
                if let AppearanceItem::Stroke(st) = item {
                    st.dash = Some(Dash { pattern: vec![6.0, 4.0], ..Dash::default() });
                    st.cap = cap;
                }
            }
            assert_eq!(Areas::default().may_overlap(&frame, &inside), overlap, "{cap:?}");
        }
    }

    /// A stroke too wide to outline counts by its box.
    #[test]
    fn a_stroke_past_the_outline_limit_counts_by_its_box() {
        let far = path(2, "M20000 20000 H20010 V20010 H20000 Z", false);
        for (width, overlap) in [(MAX_WIDTH, false), (MAX_WIDTH + 1.0, true)] {
            let mut frame = path(1, "M0 0 H50000 V50000 H0 Z", true);
            for item in &mut frame.appearance.items {
                if let AppearanceItem::Stroke(st) = item {
                    st.width = width;
                }
            }
            assert_eq!(Areas::default().may_overlap(&frame, &far), overlap, "{width}");
        }
    }

    /// The tip of a sharp mitered corner is where the exact width of the stroke puts it: half the width over
    /// the sine of half the angle between the sides, past their corner.
    #[test]
    fn a_miter_tip_counts_by_the_exact_stroke_width() {
        // The sides are 2.04 up and down 1000 points from the corner at 0, 0.
        let tip = |width: f64| width / 2.0 * 1000f64.hypot(2.04) / 2.04;
        let left = tip(8192.0) + 0.07;
        let beyond = path(2, &format!("M{left} -5 H{} V5 H{left} Z", left + 10.0), false);
        // The second width is 8192 in single precision, and its tip is 0.118 points further out.
        for (width, overlap) in [(8_192.0, false), (8_192.000_48, true)] {
            let mut corner = path(1, "M-1000 -2.04 L0 0 L-1000 2.04", true);
            for item in &mut corner.appearance.items {
                if let AppearanceItem::Stroke(st) = item {
                    (st.width, st.join, st.miter_limit) = (width, LineJoin::Miter, 500.0);
                }
            }
            assert_eq!(Areas::default().may_overlap(&corner, &beyond), overlap, "{width}");
        }
    }

    /// Past the limits, two paths count as painting over each other.
    #[test]
    fn paths_past_the_limits_may_overlap() {
        let (ring, inside) = (path(1, RING, false), path(2, "M30 30 H70 V70 H30 Z", false));
        for (work, sides_left, overlap) in [(1000, 12, false), (1000, 11, true), (20, 12, true)] {
            let mut areas = Areas { work, sides_left, ..Areas::default() };
            assert_eq!(areas.may_overlap(&ring, &inside), overlap, "{work}, {sides_left}");
        }

        let stroke = path(3, "M0 0 H100", true);
        let steps = 2 * STROKE_STEPS;
        let mut too_few_sides = Areas { sides_left: steps - 1, ..Areas::default() };
        let mut enough_sides = Areas { sides_left: steps, ..Areas::default() };
        assert!(too_few_sides.read(&stroke).is_none());
        assert!(enough_sides.read(&stroke).is_some_and(|areas| !areas.is_empty()));
    }
}
