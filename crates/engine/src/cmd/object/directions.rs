//! Make Compound Path: which paths to reverse so that they cut holes where they overlap.
//!
//! Under the non-zero fill rule a contour cuts a hole in another where the two run opposite ways.
//! A contour in an area that others fill runs opposite to them, so nested contours alternate with
//! their depth, and contours whose outlines cross run opposite to each other, in a hole as anywhere
//! else. Contours that overlap nothing keep their direction.

use std::cell::OnceCell;
use std::collections::BinaryHeap;

use craft_geom::{BezPath, Line, Point, Rect, Shape, SubPath};

/// A closed contour smaller than this (in square document units) has no usable winding direction,
/// so Make Compound Path leaves its orientation alone rather than flipping it on noise.
const MIN_WINDING_AREA: f64 = 1e-6;
/// How far the lines a contour is measured by may lie from its curves, as a share of its size.
const FLATNESS: f64 = 1e-5;
/// Points within this many flatnesses of an outline are on it. Two contours that share a curve can
/// be split into lines at different places, each up to one flatness off the curve.
const ON_OUTLINE: f64 = 4.0;

/// Which of `units` to reverse. The contours of one unit are only reversed together, so the holes
/// they cut in each other stay. Among units that overlap one another, the first keeps its direction.
pub(super) fn reversals(units: &[Vec<&SubPath>]) -> Vec<bool> {
    let mut contours: Vec<Contour> =
        units.iter().enumerate().flat_map(|(unit, contours)| contours.iter().filter_map(move |sp| Contour::new(unit, sp))).collect();
    // From the largest to the smallest: the contours around one come before it, the innermost last.
    contours.sort_by(|a, b| b.area.abs().total_cmp(&a.area.abs()));
    let boxes = Boxes::new(contours.iter().map(|c| c.bounds).enumerate().collect());
    let mut links = Links::new(units.len());
    // How often the contours that each one lies in go around it, clockwise ones less the others,
    // when its own unit is not reversed.
    let mut windings: Vec<i64> = Vec::with_capacity(contours.len());
    // The contours in no filled area, each with the one whose hole it is in, if any.
    let mut free: Vec<(Option<usize>, usize)> = vec![];
    for (k, c) in contours.iter().enumerate() {
        let container = boxes.last_before(k, |b| within(c.bounds, b), |j| c.lies_in(&contours[j]));
        // A container that crosses itself can go around this one the other way than its area says.
        let mut around = container.map_or(0, |j| windings[j] + c.winding_in(&contours[j]));
        if let Some(j) = container.filter(|_| around != 0) {
            let other = &contours[j];
            // Where a larger contour of this one's unit goes around it and crosses the container,
            // as a ring's outside does when only its hole is in the container, that crossing
            // settles the direction. Up to `j` they are no smaller than the container.
            let own = |i: usize| {
                let outer = &contours[i];
                outer.unit == c.unit && c.lies_in(outer) && outer.sides_of(other, |inside, outside| inside && outside) == (true, true)
            };
            let outer = (other.unit != c.unit && units[c.unit].len() > 1).then(|| boxes.last_before(j, |b| within(c.bounds, b), own)).flatten();
            let turn = outer.map_or(c.turn(), |i| contours[i].turn());
            links.oppose((c.unit, turn), (other.unit, around));
            if links.find(c.unit).1 != links.find(other.unit).1 {
                around = -around;
            }
            around += outer.map_or(0, |i| contours[i].turn());
        } else {
            free.push((container, k));
        }
        windings.push(around);
    }
    // The outermost contours first, then those in each hole, in paint order.
    free.sort_by_key(|&(hole, k)| (hole, contours[k].unit));
    for beside in free.chunk_by(|a, b| a.0 == b.0) {
        oppose_crossing(&contours, beside, &mut links);
    }
    // Alone in a hole, a contour is filled whichever way it runs, so the hole only settles a
    // direction that nothing else does.
    for (hole, k) in free {
        if let Some(j) = hole {
            let (c, hole) = (&contours[k], &contours[j]);
            links.oppose((c.unit, c.turn()), (hole.unit, hole.turn()));
        }
    }
    (0..units.len()).map(|unit| links.find(unit).1).collect()
}

/// Make those of `beside` that cross run opposite ways: contours in paint order that lie in the
/// same hole or in no other contour. Where several cross, those in front run against the backmost.
/// What crosses a contour inside one of them crosses that one too or lies in it, so this settles
/// how the nests they hold run against each other.
fn oppose_crossing(contours: &[Contour], beside: &[(Option<usize>, usize)], links: &mut Links) {
    let boxes = Boxes::new(beside.iter().map(|&(_, k)| (k, contours[k].bounds)).collect());
    for unit in beside.chunk_by(|a, b| contours[a.1].unit == contours[b.1].unit) {
        let mut behind = vec![];
        for &(_, k) in unit {
            boxes.any(
                |b| meet(b, contours[k].bounds),
                |j| {
                    if contours[j].unit < contours[k].unit {
                        behind.push((j, k));
                    }
                    false
                },
            );
        }
        behind.sort_by_key(|&(j, _)| contours[j].unit);
        for (j, k) in behind {
            let (back, front) = (&contours[j], &contours[k]);
            if !links.tied(back.unit, front.unit) && contours[j.max(k)].crosses(&contours[j.min(k)]) {
                links.oppose((back.unit, back.turn()), (front.unit, front.turn()));
            }
        }
    }
}

/// Units tied to one another by how they overlap, and whether each is reversed against the first
/// unit it is tied to.
struct Links {
    parent: Vec<usize>,
    /// Whether the unit is reversed when its parent is not.
    turned: Vec<bool>,
}

impl Links {
    fn new(units: usize) -> Self {
        Self { parent: (0..units).collect(), turned: vec![false; units] }
    }

    /// The first unit that `unit` is tied to, and whether `unit` is reversed against it.
    fn find(&mut self, unit: usize) -> (usize, bool) {
        let mut path = vec![];
        let mut root = unit;
        while self.parent[root] != root {
            path.push(root);
            root = self.parent[root];
        }
        let mut turned = false;
        for &u in path.iter().rev() {
            turned ^= self.turned[u];
            (self.parent[u], self.turned[u]) = (root, turned);
        }
        (root, turned)
    }

    /// Whether the directions of units `a` and `b` are settled against each other.
    fn tied(&mut self, a: usize, b: usize) -> bool {
        self.find(a).0 == self.find(b).0
    }

    /// Make a contour of one unit run opposite to one of another, each given as its unit and its
    /// turn, unless the units are tied already.
    fn oppose(&mut self, (a, a_turn): (usize, i64), (b, b_turn): (usize, i64)) {
        let ((ra, ta), (rb, tb)) = (self.find(a), self.find(b));
        if ra == rb {
            return;
        }
        let same_way = (a_turn > 0) == (b_turn > 0);
        let (first, later) = (ra.min(rb), ra.max(rb));
        self.parent[later] = first;
        self.turned[later] = same_way ^ ta ^ tb;
    }
}

/// A closed contour.
struct Contour<'a> {
    unit: usize,
    path: &'a SubPath,
    start: Point,
    /// Positive when it runs clockwise on screen.
    area: f64,
    bounds: Rect,
    /// Made when it is first needed: most contours are far from the outline of any other.
    outline: OnceCell<Outline>,
}

/// A contour as lines, with their boxes.
struct Outline {
    lines: Vec<Line>,
    boxes: Boxes,
}

impl<'a> Contour<'a> {
    /// `None` for an open contour and one without a usable direction.
    fn new(unit: usize, path: &'a SubPath) -> Option<Self> {
        let area = path.signed_area();
        if !path.closed || !area.is_finite() || area.abs() <= MIN_WINDING_AREA {
            return None;
        }
        let bounds = bezpath(path).bounding_box();
        if !bounds.is_finite() || !size(bounds).is_finite() {
            return None;
        }
        Some(Self { unit, path, start: path.anchors.first()?.p, area, bounds, outline: OnceCell::new() })
    }

    fn outline(&self) -> &Outline {
        self.outline.get_or_init(|| {
            let mut lines: Vec<Line> = vec![];
            let mut last = self.start;
            craft_geom::flatten(bezpath(self.path), size(self.bounds) * FLATNESS, |el| {
                let to = el.end_point().unwrap_or(self.start);
                if to != last {
                    lines.push(Line::new(last, to));
                }
                last = to;
            });
            let boxes = Boxes::new(lines.iter().map(|l| Rect::from_points(l.p0, l.p1)).enumerate().collect());
            Outline { lines, boxes }
        })
    }

    /// The winding it gives what it goes around: 1 when it runs clockwise on screen, else -1.
    fn turn(&self) -> i64 {
        if self.area > 0.0 { 1 } else { -1 }
    }

    /// How often `other`, which this contour lies in, goes around it.
    fn winding_in(&self, other: &Self) -> i64 {
        let near = slack(self.bounds).max(slack(other.bounds));
        let middles = || self.outline().lines.iter().find_map(|l| other.winding(l.p0.midpoint(l.p1), near));
        // One in the same place as `other` has no point off its outline.
        other.winding(self.start, near).or_else(middles).unwrap_or(other.turn())
    }

    /// Is `p` in the area the contour goes around (`None`: within `near` of its outline)?
    fn holds(&self, p: Point, near: f64) -> Option<bool> {
        self.winding(p, near).map(|winding| winding != 0)
    }

    /// How often the contour goes around `p`, clockwise less the other way (`None`: `p` is within
    /// `near` of its outline).
    fn winding(&self, p: Point, near: f64) -> Option<i64> {
        let Outline { lines, boxes } = self.outline();
        let around = Rect::from_points(p, p).inflate(near, near);
        if boxes.any(|b| meet(b, around), |i| (nearest(lines[i], p) - p).hypot() <= near) {
            return None;
        }
        let mut winding = 0i64;
        boxes.any(
            |b| b.y0 <= p.y && b.y1 >= p.y && b.x1 >= p.x,
            |i| {
                let Line { p0, p1 } = lines[i];
                if (p0.y > p.y) != (p1.y > p.y) && p.x < p0.x + (p.y - p0.y) / (p1.y - p0.y) * (p1.x - p0.x) {
                    winding += if p1.y > p0.y { 1 } else { -1 };
                }
                false
            },
        );
        Some(winding)
    }

    /// Whether parts of this outline are inside and outside of `other`. Stops looking once `enough`
    /// is true of the two.
    fn sides_of(&self, other: &Self, enough: impl Fn(bool, bool) -> bool) -> (bool, bool) {
        let near = slack(self.bounds).max(slack(other.bounds));
        let Outline { lines, boxes } = other.outline();
        let reach = self.bounds.inflate(near, near);
        if !boxes.any(|b| meet(b, reach), |_| true) {
            // The other outline comes nowhere near, so this one is all on one side of it.
            let inside = other.holds(self.start, near) == Some(true);
            return (inside, !inside);
        }
        let (mut inside, mut outside) = (false, false);
        // The side that the last line ended on.
        let mut side = None;
        let mut cuts = vec![];
        for &line in &self.outline().lines {
            // Between the places where it meets the other outline, the line stays on one side.
            cuts.clear();
            let around = Rect::from_points(line.p0, line.p1).inflate(near, near);
            boxes.any(
                |b| meet(b, around),
                |i| {
                    if cuts.is_empty() {
                        cuts.extend([0.0, 1.0]);
                    }
                    meetings(line, lines[i], near, &mut cuts);
                    false
                },
            );
            if cuts.is_empty() {
                side = side.or_else(|| other.holds(line.p0.midpoint(line.p1), near));
                inside |= side == Some(true);
                outside |= side == Some(false);
            }
            cuts.sort_by(f64::total_cmp);
            for piece in cuts.windows(2) {
                side = other.holds(line.p0.lerp(line.p1, (piece[0] + piece[1]) / 2.0), near);
                inside |= side == Some(true);
                outside |= side == Some(false);
            }
            if enough(inside, outside) {
                break;
            }
        }
        (inside, outside)
    }

    /// Is all of this contour in the area that `other`, which is no smaller, goes around? One in
    /// the same place as `other` is.
    fn lies_in(&self, other: &Self) -> bool {
        within(self.bounds, other.bounds) && !self.sides_of(other, |_, outside| outside).1
    }

    /// Is part of this contour in the area that `other`, which is no smaller, goes around, and part
    /// of it not?
    fn crosses(&self, other: &Self) -> bool {
        let shared = self.bounds.intersect(other.bounds);
        if shared.width() <= 0.0 || shared.height() <= 0.0 {
            return false;
        }
        let (inside, outside) = self.sides_of(other, |inside, outside| inside && outside);
        // The area of a contour that crosses itself can be less than that of one it goes around.
        outside && (inside || within(other.bounds, self.bounds) && other.sides_of(self, |inside, _| inside).0)
    }
}

fn bezpath(path: &SubPath) -> BezPath {
    let mut out = BezPath::new();
    path.to_bezpath_into(&mut out);
    out
}

fn size(b: Rect) -> f64 {
    b.width().max(b.height())
}

/// How near to the outline of a contour with bounds `b` a point is on it.
fn slack(b: Rect) -> f64 {
    size(b) * FLATNESS * ON_OUTLINE
}

/// Is `b` in `around`, but for the slack of a contour with either as its bounds?
fn within(b: Rect, around: Rect) -> bool {
    let near = slack(b).max(slack(around));
    around.inflate(near, near).contains_rect(b)
}

/// Do `a` and `b` overlap or touch?
fn meet(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

/// The point of `l` nearest to `p`.
fn nearest(l: Line, p: Point) -> Point {
    let d = l.p1 - l.p0;
    l.p0 + d * ((p - l.p0).dot(d) / d.hypot2()).clamp(0.0, 1.0)
}

/// Add to `cuts` where along `line` it meets `other`: where the two cross, and where an end of
/// `other` is within `near` of it.
fn meetings(line: Line, other: Line, near: f64, cuts: &mut Vec<f64>) {
    let (d, e) = (line.p1 - line.p0, other.p1 - other.p0);
    let across = d.cross(e);
    if across != 0.0 {
        let from = other.p0 - line.p0;
        let (t, u) = (from.cross(e) / across, from.cross(d) / across);
        if t > 0.0 && t < 1.0 && (0.0..=1.0).contains(&u) {
            cuts.push(t);
        }
    }
    for end in [other.p0, other.p1] {
        let t = (end - line.p0).dot(d) / d.hypot2();
        if t > 0.0 && t < 1.0 && (line.p0 + d * t - end).hypot() <= near {
            cuts.push(t);
        }
    }
}

/// Numbered boxes as a tree, each branch split at the middle one along its wider axis.
struct Boxes {
    /// Each branch is followed by all of its first half.
    nodes: Vec<BoxNode>,
}

struct BoxNode {
    bounds: Rect,
    /// The lowest and the highest number in the branch: a single box's own.
    first: usize,
    last: usize,
    /// Where the second half of the branch starts, `None` for a single box.
    second: Option<usize>,
}

impl Boxes {
    fn new(mut boxes: Vec<(usize, Rect)>) -> Self {
        let mut tree = Self { nodes: Vec::with_capacity(boxes.len() * 2) };
        tree.add(&mut boxes);
        tree
    }

    fn add(&mut self, boxes: &mut [(usize, Rect)]) {
        let Some(&(i, b)) = boxes.first() else { return };
        let (first, last, bounds) = boxes.iter().fold((i, i, b), |(first, last, all), &(i, b)| (first.min(i), last.max(i), all.union(b)));
        let at = self.nodes.len();
        self.nodes.push(BoxNode { bounds, first, last, second: None });
        if boxes.len() == 1 {
            return;
        }
        let c = b.center();
        let centers = boxes.iter().fold(Rect::from_points(c, c), |all, (_, b)| all.union_pt(b.center()));
        let wide = centers.width() >= centers.height();
        let along = |b: Rect| if wide { b.center().x } else { b.center().y };
        // Boxes with one center are split by their numbers.
        let middle = boxes.len() / 2;
        boxes.select_nth_unstable_by(middle, |a, b| along(a.1).total_cmp(&along(b.1)).then(a.0.cmp(&b.0)));
        let (left, right) = boxes.split_at_mut(middle);
        self.add(left);
        self.nodes[at].second = Some(self.nodes.len());
        self.add(right);
    }

    /// Whether `found` is true of the number of a box that `meets` is true of. `meets` must be true
    /// of every box around one it is true of.
    fn any(&self, meets: impl Fn(Rect) -> bool, mut found: impl FnMut(usize) -> bool) -> bool {
        let mut open = if self.nodes.is_empty() { vec![] } else { vec![0] };
        while let Some(at) = open.pop() {
            let node = &self.nodes[at];
            if !meets(node.bounds) {
                continue;
            }
            match node.second {
                Some(second) => open.extend([second, at + 1]),
                None if found(node.last) => return true,
                None => {}
            }
        }
        false
    }

    /// The highest number below `end` that `found` is true of, among the boxes that `meets` is true
    /// of (as for [`Self::any`]). Tries them from the highest down.
    fn last_before(&self, end: usize, meets: impl Fn(Rect) -> bool, mut found: impl FnMut(usize) -> bool) -> Option<usize> {
        // Each branch by the highest number it can hold.
        let mut open = BinaryHeap::new();
        if !self.nodes.is_empty() {
            open.push((end, 0));
        }
        while let Some((_, at)) = open.pop() {
            let node = &self.nodes[at];
            if node.first >= end || !meets(node.bounds) {
                continue;
            }
            match node.second {
                Some(second) => open.extend([at + 1, second].map(|at| (self.nodes[at].last.min(end), at))),
                None if found(node.last) => return Some(node.last),
                None => {}
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::PathData;

    #[derive(Debug, PartialEq)]
    enum Place {
        Inside,
        Crossing,
        Apart,
    }

    fn contours(d: &str) -> PathData {
        PathData::from_bezpath(&BezPath::from_svg(d).unwrap())
    }

    /// How the second contour of `d` lies on the first.
    fn place(d: &str) -> Place {
        let path = contours(d);
        let [a, b] = [0, 1].map(|i| Contour::new(i, &path.subpaths[i]).unwrap());
        match (b.lies_in(&a), b.crosses(&a)) {
            (true, false) => Place::Inside,
            (false, true) => Place::Crossing,
            (false, false) => Place::Apart,
            (true, true) => panic!("{d} is both inside and across"),
        }
    }

    /// Which contours of `d` are reversed when each may be reversed alone.
    fn alone(d: &str) -> Vec<bool> {
        reversals(&contours(d).subpaths.iter().map(|sp| vec![sp]).collect::<Vec<_>>())
    }

    #[test]
    fn a_contour_lies_inside_across_or_apart_from_another() {
        let square = "M0 0H100V100H0Z ";
        for (other, expected) in [
            ("M20 20H40V40H20Z", Place::Inside),
            // It shares edges, or its corners lie on them.
            ("M0 0H50V100H0Z", Place::Inside),
            ("M50 0L100 50L50 100L0 50Z", Place::Inside),
            ("M0 0H100V100H0Z", Place::Inside),
            ("M80 80H120V120H80Z", Place::Crossing),
            // Every corner of each is outside the other.
            ("M50 -20L110 50L50 120L-10 50Z", Place::Crossing),
            // It touches an edge from outside, or only its box overlaps.
            ("M100 0H150V50H100Z", Place::Apart),
            ("M95 -30H130V50H105V-10H95Z", Place::Apart),
        ] {
            assert_eq!(place(&format!("{square}{other}")), expected, "{other}");
        }
    }

    #[test]
    fn a_contour_in_the_bay_of_another_is_apart_from_it() {
        assert_eq!(place("M0 0H100V20H20V80H100V100H0Z M40 40H60V60H40Z"), Place::Apart);
    }

    #[test]
    fn contours_that_share_a_curve_do_not_cross_there() {
        let half = "M0 50C0 20 20 0 50 0C80 0 100 20 100 50Z ";
        // The inner one runs back along the right half of the arc.
        assert_eq!(place(&format!("{half}M100 50C100 20 80 0 50 0V50Z")), Place::Inside);
        // The outer one lies against it from the other side.
        assert_eq!(place(&format!("M0 50C0 20 20 0 50 0C80 0 100 20 100 50V-50H0Z {half}")), Place::Apart);
    }

    #[test]
    fn a_contour_that_crosses_itself_around_a_larger_area_crosses_it() {
        // The two loops of the outer one run opposite ways, and their areas nearly cancel.
        let d = "M10 10H30V30H10Z M0 0H40V40H0V0L-1 -1V-39H-41V-1H-1Z";
        let path = contours(d);
        assert!(path.subpaths[1].signed_area().abs() < path.subpaths[0].signed_area().abs());
        assert_eq!(place(d), Place::Crossing);
    }

    #[test]
    fn open_and_flat_contours_are_left_alone() {
        assert_eq!(alone("M0 0H100V100H0Z M20 20H40V40H20 M50 50H90Z M60 60H80V80H60Z"), [false, false, false, true]);
    }

    #[test]
    fn contours_of_one_unit_turn_together() {
        let path = contours("M0 0H100V100H0Z M10 10H50V50H10Z M20 20V40H40V20Z");
        let [square, outside, hole] = [0, 1, 2].map(|i| &path.subpaths[i]);
        assert_eq!(reversals(&[vec![square], vec![outside, hole]]), [false, true]);
        // The hole is listed first, and is not what lies directly on the square.
        assert_eq!(reversals(&[vec![square], vec![hole, outside]]), [false, true]);
    }

    /// The unit in front has a larger contour in a hole, filled either way, and a smaller one in a
    /// solid square, which cuts a hole only when it is reversed.
    #[test]
    fn a_contour_in_a_hole_leaves_the_direction_to_the_others() {
        let path = contours("M0 0H100V100H0Z M200 0H300V100H200Z M210 10V90H290V10Z M220 20H280V80H220Z M40 40H60V60H40Z");
        let sp = |i: usize| &path.subpaths[i];
        assert_eq!(reversals(&[vec![sp(0), sp(1), sp(2)], vec![sp(3), sp(4)]]), [false, true]);
        // On its own it runs opposite to the hole.
        assert_eq!(reversals(&[vec![sp(1), sp(2)], vec![sp(3)]]), [false, false]);
    }

    /// The back unit goes around the front one twice one way and once the other.
    #[test]
    fn a_contour_runs_against_all_that_goes_around_it_in_a_unit() {
        let path = contours("M0 0H100V100H0Z M10 10H90V90H10Z M20 20V80H80V20Z M40 40H60V60H40Z");
        let sp = |i: usize| &path.subpaths[i];
        assert_eq!(reversals(&[vec![sp(0), sp(1), sp(2)], vec![sp(3)]]), [false, true]);
        // Two of the first unit and one of the second, which is reversed, go around its last one,
        // and all of them make a hole around the third unit.
        let path = contours("M0 0H100V100H0Z M5 5H95V95H5Z M40 40V60H60V40Z M20 20H80V80H20Z M45 45H55V55H45Z");
        let sp = |i: usize| &path.subpaths[i];
        assert_eq!(reversals(&[vec![sp(0), sp(1), sp(2)], vec![sp(3)], vec![sp(4)]]), [false, true, false]);
    }

    /// The first contour has two loops that run opposite ways, the larger one clockwise: a contour
    /// in each cuts a hole when it runs against that loop.
    #[test]
    fn a_contour_runs_against_the_loop_around_it() {
        let loops = "M0 0H100V100H0V0L-10 -10V-90H-90V-10H-10Z ";
        assert_eq!(alone(&format!("{loops}M40 40H60V60H40Z")), [false, true]);
        for (small, turned) in [("M-60 -60H-40V-40H-60Z", false), ("M-60 -60V-40H-40V-60Z", true)] {
            let path = contours(&format!("{loops}{small}"));
            let [outer, inner] = [0, 1].map(|i| Contour::new(i, &path.subpaths[i]).unwrap());
            assert_eq!((outer.turn(), inner.winding_in(&outer)), (1, -1));
            assert_eq!(alone(&format!("{loops}{small}")), [false, turned]);
        }
    }

    /// A contour in a hole crosses the island there: only running against the island cuts a hole.
    #[test]
    fn contours_that_cross_in_a_hole_run_opposite_ways() {
        let path = contours("M0 0H100V100H0Z M10 10V90H90V10Z M40 40H60V60H40Z M50 50H80V80H50Z M50 50V80H80V50Z");
        let sp = |i: usize| &path.subpaths[i];
        let ring = vec![sp(0), sp(1), sp(2)];
        assert_eq!(reversals(&[ring.clone(), vec![sp(3)]]), [false, true]);
        assert_eq!(reversals(&[ring, vec![sp(4)]]), [false, false]);
        // Each contour on its own: the last crosses the third in the hole of the first two.
        assert_eq!(reversals(&[vec![sp(0)], vec![sp(1)], vec![sp(2)], vec![sp(3)]]), [false, false, false, true]);
    }

    /// The ring's hole lies in the square, and the ring's outside, which is larger, crosses it: the
    /// two overlap beside the hole, and only opposite outsides cut a hole there.
    #[test]
    fn a_ring_runs_by_its_outside_against_what_covers_its_hole() {
        let path = contours("M0 0H100V100H0Z M20 20H200V80H20Z M40 40V60H60V40Z M20 20V80H200V20Z M40 40H60V60H40Z");
        let sp = |i: usize| &path.subpaths[i];
        assert!(sp(1).signed_area() > sp(0).signed_area());
        assert_eq!(reversals(&[vec![sp(0)], vec![sp(1), sp(2)]]), [false, true]);
        assert_eq!(reversals(&[vec![sp(1), sp(2)], vec![sp(0)]]), [false, true]);
        assert_eq!(reversals(&[vec![sp(0)], vec![sp(3), sp(4)]]), [false, false]);
    }

    #[test]
    fn contours_far_from_every_outline_are_not_split_into_lines() {
        let path = contours("M0 0H100V100H0Z M20 50C20 30 60 30 60 50Z M200 50C200 30 240 30 240 50Z");
        let [square, inside, apart] = [0, 1, 2].map(|i| Contour::new(i, &path.subpaths[i]).unwrap());
        assert!(inside.lies_in(&square) && !apart.lies_in(&square) && !apart.crosses(&square));
        assert!(inside.outline.get().is_none() && apart.outline.get().is_none());
    }

    /// Two units that each hold a contour of the other: one tie settles both.
    #[test]
    fn units_inside_each_other_settle() {
        let path = contours("M0 0H100V100H0Z M210 10H220V20H210Z M200 0H300V100H200Z M10 10H20V20H10Z");
        let sp = |i: usize| &path.subpaths[i];
        assert_eq!(reversals(&[vec![sp(0), sp(1)], vec![sp(2), sp(3)]]), [false, true]);
    }

    /// The large square is in front of both others: it runs against the backmost, which it goes
    /// around, and the one that crosses it runs against it.
    #[test]
    fn what_crosses_a_nest_runs_against_its_outermost_contour() {
        assert_eq!(alone("M70 40H90V60H70Z M80 30H160V70H80Z M0 0H100V100H0Z"), [false, false, true]);
    }

    /// Two contours that are apart, and one in front that crosses both.
    #[test]
    fn a_contour_cuts_a_hole_in_each_one_it_crosses() {
        assert_eq!(alone("M0 0H40V40H0Z M60 40V0H100V40Z M30 10H70V30H30Z"), [false, false, true]);
        assert_eq!(alone("M0 0H40V40H0Z M60 0V40H100V0Z M30 10H70V30H30Z"), [false, true, true]);
    }

    #[test]
    fn a_box_tree_finds_the_last_box_and_skips_the_far_ones() {
        // A row of boxes, and one around the first ten numbered after them.
        let mut boxes: Vec<(usize, Rect)> = (0..1000).map(|i| (i, Rect::new(i as f64, 0.0, i as f64 + 0.5, 1.0))).collect();
        boxes.push((1000, Rect::new(0.0, 0.0, 10.0, 1.0)));
        let tree = Boxes::new(boxes);
        let looked = &std::cell::Cell::new(0);
        let at = |x: f64| {
            move |b: Rect| {
                looked.set(looked.get() + 1);
                b.x0 <= x && x <= b.x1
            }
        };
        assert_eq!(tree.last_before(1001, at(3.2), |_| true), Some(1000));
        assert_eq!(tree.last_before(1000, at(3.2), |_| true), Some(3));
        assert_eq!(tree.last_before(3, at(3.2), |_| true), None);
        assert_eq!(tree.last_before(1001, at(500.7), |_| true), None);
        assert!(!tree.any(at(500.2), |i| i != 500));
        assert!(looked.get() < 200, "{} boxes looked at", looked.get());
        assert!(!Boxes::new(vec![]).any(|_| true, |_| true));
    }

    #[test]
    fn a_box_tree_skips_the_later_boxes_in_one_place() {
        let tree = Boxes::new((0..1000).map(|i| (i, Rect::new(0.0, 0.0, 1.0, 1.0))).collect());
        let looked = std::cell::Cell::new(0);
        let meets = |_: Rect| {
            looked.set(looked.get() + 1);
            true
        };
        assert_eq!(tree.last_before(10, meets, |_| true), Some(9));
        assert!(looked.get() < 50, "{} boxes looked at", looked.get());
    }
}
