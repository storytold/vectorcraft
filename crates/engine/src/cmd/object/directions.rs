//! Make Compound Path: which paths to reverse so that they cut holes where they overlap.
//!
//! Under the non-zero fill rule a contour cuts a hole in another where the two run opposite ways.
//! A contour in an area that others fill runs opposite to them, so nested contours alternate with
//! their depth, and contours whose outlines cross run opposite to each other, in a hole as anywhere
//! else. Contours that overlap nothing keep their direction.

use std::cell::OnceCell;
use std::collections::BinaryHeap;

use craft_geom::{BezPath, Line, Point, Rect, Shape, SubPath, Vec2};

/// A contour smaller than this (in square document units) has no usable winding direction, so Make
/// Compound Path leaves its orientation alone rather than flipping it on noise.
const MIN_WINDING_AREA: f64 = 1e-6;
/// How far the lines a contour is measured by may lie from its curves, as a share of its size.
const FLATNESS: f64 = 1e-5;
/// Points within this many flatnesses of an outline are on it. Two contours that share a curve can
/// be split into lines at different places, each up to one flatness off the curve.
const ON_OUTLINE: f64 = 4.0;
/// In how many directions the reach of a contour is measured, to tell it apart from others.
const SPANS: usize = 16;

/// Which of `units` to reverse. The contours of one unit are only reversed together, so the holes
/// they cut in each other stay. Among units that overlap one another, the open ones keep their
/// direction, or the first where none is open.
pub(super) fn reversals(units: &[Vec<&SubPath>]) -> Vec<bool> {
    // Unit 0 stands for all that is never reversed.
    let mut contours: Vec<Contour> =
        (1..).zip(units).flat_map(|(unit, contours)| contours.iter().filter_map(move |sp| Contour::new(unit, sp))).collect();
    largest_first(&mut contours);
    let boxes = Boxes::new(contours.iter().map(|c| c.bounds).enumerate().collect());
    let nests = nests(&contours, &boxes);
    let mut links = Links::new(units.len() + 1);
    // An open path has a start and an end to keep, so what overlaps it is reversed instead.
    for (unit, contours) in (1..).zip(units) {
        if contours.iter().any(|sp| !sp.closed && sp.anchors.len() > 1) {
            links.keep(unit);
        }
    }
    // What goes around each contour, but for contours that cross themselves.
    let mut around: Vec<Windings> = vec![Windings::default(); contours.len()];
    // The contours in no filled area: outside of every other, or in a hole.
    let mut free = vec![false; contours.len()];
    // Level by level, so the contours around one are settled against each other before it is.
    let mut order: Vec<usize> = (0..contours.len()).collect();
    order.sort_by_key(|&k| nests[k].level);
    for level in order.chunk_by(|&a, &b| nests[a].level == nests[b].level) {
        let mut beside = vec![];
        for &k in level {
            let c = &contours[k];
            let nest = &nests[k];
            let mut windings = Windings::default();
            let simple = nest.container.iter().chain(&nest.beyond).map(|&j| &contours[j]).filter(|other| !other.crosses_itself());
            simple.for_each(|other| windings.add(&mut links, other.unit, other.turn()));
            nest.container.iter().flat_map(|&j| &around[j].0).for_each(|&(unit, winding)| windings.add(&mut links, unit, winding));
            around[k] = windings.clone();
            // One that crosses itself can go around this contour otherwise than around its container.
            nest.looped.iter().for_each(|&j| windings.add(&mut links, contours[j].unit, c.winding_in(&contours[j])));
            let own = links.find(c.unit).0;
            if windings.0.is_empty() {
                free[k] = true;
                beside.push(k);
            } else if let Some(&other) = windings.0.iter().find(|w| w.0 != own) {
                links.oppose((c.unit, c.turn()), other);
            }
        }
        beside.sort_by_key(|&k| contours[k].unit);
        oppose_crossing(&contours, &boxes, &beside, |k| (nests[k].level, free[k], contours[k].unit), &mut links);
    }
    // Alone in a hole, a contour is filled whichever way it runs, so the hole only settles a
    // direction that nothing else does.
    let mut in_holes: Vec<(usize, usize)> = (0..contours.len()).filter(|&k| free[k]).filter_map(|k| Some((nests[k].container?, k))).collect();
    in_holes.sort_by_key(|&(hole, k)| (hole, contours[k].unit));
    for (hole, k) in in_holes {
        let (c, hole) = (&contours[k], &contours[hole]);
        links.oppose((c.unit, c.turn()), (hole.unit, hole.turn()));
    }
    (1..=units.len()).map(|unit| links.find(unit).1).collect()
}

/// Sort `contours` so that those around one come before it, the innermost last. They go by the size
/// of their boxes, as the area of one that crosses itself can be less than that of one in it. Those
/// whose boxes have the same size but for the slack go by area.
fn largest_first(contours: &mut [Contour]) {
    let size = |c: &Contour| c.bounds.area();
    contours.sort_by(|a, b| size(b).total_cmp(&size(a)));
    let same = 1.0 - 4.0 * FLATNESS * ON_OUTLINE;
    for alike in contours.chunk_by_mut(|a, b| size(b) >= size(a) * same) {
        alike.sort_by(|a, b| b.area.abs().total_cmp(&a.area.abs()));
    }
}

/// Which contours one lies in.
struct Nest {
    /// The smallest of them.
    container: Option<usize>,
    /// Those that the container does not lie in, but crosses. The others are around the container.
    beyond: Vec<usize>,
    /// Those of all the contours it lies in that cross themselves.
    looped: Vec<usize>,
    /// One more than the highest level of a contour it lies in, 0 for the outermost.
    level: usize,
}

/// How each of `contours`, from the largest to the smallest and numbered in `boxes`, is nested.
fn nests(contours: &[Contour], boxes: &Boxes) -> Vec<Nest> {
    let mut nests: Vec<Nest> = Vec::with_capacity(contours.len());
    // The last contour that each one was found to be around by way of its container.
    let mut known = vec![usize::MAX; contours.len()];
    for (k, c) in contours.iter().enumerate() {
        let container = boxes.last_before(k, |b| within(c.bounds, b), |j| c.lies_in(&contours[j]));
        let mut beyond = vec![];
        if let Some(container) = container {
            let mut next = Some(container);
            while let Some(j) = next {
                let nest: &Nest = &nests[j];
                known[j] = k;
                nest.beyond.iter().for_each(|&i| known[i] = k);
                next = nest.container;
            }
            boxes.any(
                |b| within(c.bounds, b),
                |j| {
                    if j < container && known[j] != k && c.lies_in(&contours[j]) {
                        beyond.push(j);
                    }
                    false
                },
            );
        }
        let holders = || container.iter().chain(&beyond).copied();
        let level = holders().map(|j| nests[j].level + 1).max().unwrap_or(0);
        let mut looped: Vec<usize> = holders().filter(|&j| contours[j].crosses_itself()).collect();
        looped.extend(container.iter().flat_map(|&j| &nests[j].looped));
        nests.push(Nest { container, beyond, looped, level });
    }
    nests
}

/// How often contours go around an area, clockwise ones less the others, by unit: tied units count
/// together, under the first of them and for when that one is not reversed.
#[derive(Clone, Default)]
struct Windings(Vec<(usize, i64)>);

impl Windings {
    /// Count what goes around the area `winding` times when its unit is not reversed.
    fn add(&mut self, links: &mut Links, unit: usize, winding: i64) {
        let (first, turned) = links.find(unit);
        let winding = if turned { -winding } else { winding };
        match self.0.iter().position(|w| w.0 == first) {
            Some(at) => {
                self.0[at].1 += winding;
                // Units that cancel out take no more room, so the list of a deep nest stays short.
                if self.0[at].1 == 0 {
                    self.0.remove(at);
                }
            }
            None => self.0.push((first, winding)),
        }
    }
}

/// Make each of `beside`, contours of one level in paint order that are in no filled area, run
/// opposite to those it crosses that come before it by `place`: those of the levels before, those
/// of its own that are in a filled area, and those behind it. What crosses a contour inside one of
/// them crosses that one too or lies in it, so this settles how the nests they hold run against
/// each other.
fn oppose_crossing(contours: &[Contour], boxes: &Boxes, beside: &[usize], place: impl Fn(usize) -> (usize, bool, usize), links: &mut Links) {
    for unit in beside.chunk_by(|&a, &b| contours[a].unit == contours[b].unit) {
        let mut behind = vec![];
        for &k in unit {
            boxes.any(
                |b| meet(b, contours[k].bounds),
                |j| {
                    if place(j) < place(k) && !contours[j].apart(&contours[k]) {
                        behind.push((j, k));
                    }
                    false
                },
            );
        }
        behind.sort_by_key(|&(j, _)| place(j));
        for (j, k) in behind {
            let (back, front) = (&contours[j], &contours[k]);
            if !links.tied(back.unit, front.unit) && contours[j.max(k)].crosses(&contours[j.min(k)]) {
                links.oppose((back.unit, front.winding_in(back)), (front.unit, back.winding_in(front)));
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

    /// Tie `unit`, which nothing is tied to yet, to the first of all units, so it is not reversed.
    fn keep(&mut self, unit: usize) {
        self.parent[unit] = 0;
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

/// A contour that goes around some area. An open one goes around what it fills.
struct Contour<'a> {
    unit: usize,
    path: &'a SubPath,
    start: Point,
    /// Positive when it runs clockwise on screen.
    area: f64,
    bounds: Rect,
    /// Made when it is first needed: most contours are far from the outline of any other.
    outline: OnceCell<Outline>,
    /// From where to where it reaches at most along each of `SPANS` directions, half a turn in all.
    spans: OnceCell<[(f64, f64); SPANS]>,
    crosses_itself: OnceCell<bool>,
}

/// A contour as lines, with their boxes.
struct Outline {
    lines: Vec<Line>,
    boxes: Boxes,
}

impl<'a> Contour<'a> {
    /// `None` for one that goes around nothing.
    fn new(unit: usize, path: &'a SubPath) -> Option<Self> {
        let area = path.signed_area();
        let bounds = bezpath(path).bounding_box();
        if !area.is_finite() || !bounds.is_finite() || !size(bounds).is_finite() || bounds.area() <= MIN_WINDING_AREA {
            return None;
        }
        let start = path.anchors.first()?.p;
        let new = Self { unit, path, start, area, bounds, outline: OnceCell::new(), spans: OnceCell::new(), crosses_itself: OnceCell::new() };
        (area.abs() > MIN_WINDING_AREA || new.has_loops()).then_some(new)
    }

    /// Does the outline go around the area beside one of its lines? It can where its loops, as
    /// those of a bow tie, run opposite ways and their areas cancel out.
    fn has_loops(&self) -> bool {
        let near = slack(self.bounds);
        self.outline().lines.iter().any(|l| {
            let d = l.p1 - l.p0;
            let beside = Vec2::new(-d.y, d.x) * (2.0 * near / d.hypot());
            [beside, -beside].into_iter().any(|to| self.winding(l.p0.midpoint(l.p1) + to, near).is_some_and(|winding| winding != 0))
        })
    }

    fn spans(&self) -> &[(f64, f64); SPANS] {
        self.spans.get_or_init(|| {
            std::array::from_fn(|i| {
                let along = Vec2::from_angle(i as f64 * std::f64::consts::PI / SPANS as f64);
                let reach = self.path.anchors.iter().flat_map(|a| [a.p, a.h_in, a.h_out]).map(|p| p.to_vec2().dot(along));
                reach.fold((f64::INFINITY, f64::NEG_INFINITY), |(from, to), at| (from.min(at), to.max(at)))
            })
        })
    }

    /// Is there a gap between the two along one of the span directions? Tells most slanted contours
    /// apart whose boxes overlap, without a look at their outlines.
    fn apart(&self, other: &Self) -> bool {
        self.spans().iter().zip(other.spans()).any(|(a, b)| a.1 <= b.0 || b.1 <= a.0)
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
            // An open one is filled as if a line closed it.
            if last != self.start {
                lines.push(Line::new(last, self.start));
            }
            let boxes = Boxes::new(lines.iter().map(|l| Rect::from_points(l.p0, l.p1)).enumerate().collect());
            Outline { lines, boxes }
        })
    }

    /// The winding it gives what it goes around: 1 when it runs clockwise on screen, else -1.
    fn turn(&self) -> i64 {
        if self.area > 0.0 { 1 } else { -1 }
    }

    /// How often `other` goes around the part of this contour that is in it: where `other` crosses
    /// itself, that can differ from its turn. The turn when no part is, as for two contours in the
    /// same place.
    fn winding_in(&self, other: &Self) -> i64 {
        self.sides_of(other, |inside, _| inside).0.unwrap_or(other.turn())
    }

    /// Does the outline meet itself anywhere but where one line ends and the next begins?
    fn crosses_itself(&self) -> bool {
        *self.crosses_itself.get_or_init(|| {
            let Outline { lines, boxes } = self.outline();
            lines.iter().enumerate().any(|(i, &line)| {
                let around = Rect::from_points(line.p0, line.p1);
                let next = |j: usize| j == i + 1 || i == 0 && j + 1 == lines.len();
                let on = -1e-9..=1.0 + 1e-9;
                boxes.any(
                    |b| meet(b, around),
                    |j| j > i && !next(j) && crossing(line, lines[j]).is_some_and(|(t, u)| on.contains(&t) && on.contains(&u)),
                )
            })
        })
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

    /// How often `other` goes around the first part of this outline found inside of it, if any is,
    /// and whether a part is outside. Stops looking once `enough` is true of the two being found.
    fn sides_of(&self, other: &Self, enough: impl Fn(bool, bool) -> bool) -> (Option<i64>, bool) {
        let inner = |winding: Option<i64>| winding.filter(|&w| w != 0);
        let near = slack(self.bounds).max(slack(other.bounds));
        let Outline { lines, boxes } = other.outline();
        let reach = self.bounds.inflate(near, near);
        if !boxes.any(|b| meet(b, reach), |_| true) {
            // The other outline comes nowhere near, so this one is all on one side of it.
            let inside = inner(other.winding(self.start, near));
            return (inside, inside.is_none());
        }
        let (mut inside, mut outside) = (None, false);
        // How often `other` goes around where the last line ended.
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
                side = side.or_else(|| other.winding(line.p0.midpoint(line.p1), near));
                inside = inside.or(inner(side));
                outside |= side == Some(0);
            }
            cuts.sort_by(f64::total_cmp);
            for piece in cuts.windows(2) {
                side = other.winding(line.p0.lerp(line.p1, (piece[0] + piece[1]) / 2.0), near);
                inside = inside.or(inner(side));
                outside |= side == Some(0);
            }
            if enough(inside.is_some(), outside) {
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
        outside && (inside.is_some() || within(other.bounds, self.bounds) && other.sides_of(self, |inside, _| inside).0.is_some())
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

/// Where the endless lines through `a` and `b` cross, as shares of the way along each. `None` when
/// they are parallel.
fn crossing(a: Line, b: Line) -> Option<(f64, f64)> {
    let (d, e) = (a.p1 - a.p0, b.p1 - b.p0);
    let across = d.cross(e);
    let from = b.p0 - a.p0;
    (across != 0.0).then(|| (from.cross(e) / across, from.cross(d) / across))
}

/// Add to `cuts` where along `line` it meets `other`: where the two cross, and where an end of
/// `other` is within `near` of it.
fn meetings(line: Line, other: Line, near: f64, cuts: &mut Vec<f64>) {
    if let Some((t, u)) = crossing(line, other)
        && t > 0.0
        && t < 1.0
        && (0.0..=1.0).contains(&u)
    {
        cuts.push(t);
    }
    let d = line.p1 - line.p0;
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
        assert_eq!(alone("M0 0H100V100H0Z M50 50H90Z M60 60H80V80H60Z"), [false, false, true]);
        // The open one is not reversed, so the one around it is, and the last one runs against that.
        assert_eq!(alone("M0 0H100V100H0Z M20 20H40V40H20 M60 60H80V80H60Z"), [true, false, false]);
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

    /// The two in front lie in the hole of the ring, but the square goes around them as well and
    /// fills it.
    #[test]
    fn a_contour_in_a_hole_runs_against_what_fills_the_hole() {
        let path = contours("M0 0H100V100H0Z M20 20H130V80H20Z M30 30V70H90V30Z M40 40H60V60H40Z M50 45H70V65H50Z");
        let sp = |i: usize| &path.subpaths[i];
        assert_eq!(reversals(&[vec![sp(0)], vec![sp(1), sp(2)], vec![sp(3)], vec![sp(4)]]), [false, true, true, true]);
    }

    /// Two that cross the first one are reversed. Together the three go around the last one once
    /// the other way than the first, so it already cuts a hole.
    #[test]
    fn a_contour_runs_against_all_the_crossing_ones_around_it() {
        let crossing = "M0 0H100V100H0Z M20 20H200V120H20Z M30 -50H140V80H30Z ";
        assert_eq!(alone(&format!("{crossing}M50 50H60V60H50Z")), [false, true, true, false]);
        assert_eq!(alone(&format!("{crossing}M50 50V60H60V50Z")), [false, true, true, true]);
    }

    /// The last one is where the first two cancel out. The bar crosses all of them.
    #[test]
    fn a_contour_in_a_hole_runs_against_a_bar_across_the_nest() {
        assert_eq!(alone("M0 0H100V100H0Z M20 20H200V120H20Z M50 -50H60V150H50Z M40 40H70V60H40Z"), [false, true, true, false]);
    }

    /// The ring lies in the hole that the first two make, and its outside crosses the third there.
    /// That settles its direction before what goes around its own hole does.
    #[test]
    fn a_ring_in_a_hole_runs_against_what_crosses_it_from_a_filled_area() {
        let path = contours("M0 0H100V100H0Z M10 10H90V90H10Z M5 30H50V60H5Z M20 20H85V80H20Z M30 40V50H40V40Z");
        let sp = |i: usize| &path.subpaths[i];
        assert_eq!(reversals(&[vec![sp(0)], vec![sp(1)], vec![sp(2)], vec![sp(3), sp(4)]]), [false, true, true, false]);
    }

    /// The loop that the front one overlaps runs against it already, though the whole area of the
    /// back one has the same direction.
    #[test]
    fn a_contour_that_crosses_a_loop_runs_against_that_loop() {
        let loops = "M0 0H100V100H0V0L-10 -10V-90H-90V-10H-10Z ";
        assert_eq!(alone(&format!("{loops}M-120 -60H-60V-40H-120Z")), [false, false]);
        assert_eq!(alone(&format!("{loops}M80 40H120V60H80Z")), [false, true]);
        // The front one is in the second loop, and larger than what the area of both comes to.
        assert_eq!(alone("M0 0H40V40H0V0L-1 -1V-39H-41V-1H-1Z M-30 -30H-10V-10H-30Z"), [false, false]);
    }

    /// The first one goes around the last one twice, but around part of the second only once.
    #[test]
    fn a_contour_runs_against_a_double_loop_around_it() {
        let double = "M0 0H100V100H0V0L40 40H80V80H40V40Z ";
        assert_eq!(alone(&format!("{double}M20 20H90V90H20Z M50 50H60V60H50Z")), [false, true, true]);
        let path = contours(&format!("{double}M20 20H90V90H20Z"));
        let [twice, once] = [0, 1].map(|i| Contour::new(i, &path.subpaths[i]).unwrap());
        assert!(twice.crosses_itself() && !once.crosses_itself());
    }

    /// An open contour fills what a line from its end to its start would close, so a closed one in
    /// it or across it cuts a hole, while the open one stays as it is.
    #[test]
    fn closed_contours_run_against_open_ones() {
        assert_eq!(alone("M0 0H100V100H0Z M200 0H300V100H200 M240 40H260V60H240Z"), [false, false, true]);
        assert_eq!(alone("M0 0H100V100H0 M40 40V60H60V40Z"), [false, false]);
        assert_eq!(alone("M0 0H100V100H0Z M50 50H150V150H50"), [true, false]);
        // An open contour keeps the direction of all in its unit, but a single point has none.
        for (open, expected) in [("M200 0H300", [true, false]), ("M200 0", [false, true])] {
            let path = contours("M0 0H100V100H0Z M20 20H40V40H20Z");
            let open = contours(open);
            assert_eq!(reversals(&[vec![&path.subpaths[0]], vec![&open.subpaths[0], &path.subpaths[1]]]), expected);
        }
    }

    /// The loops of the first one cancel out, but it goes around all the others. The last two cross
    /// in the hole of the second, and run opposite ways already.
    #[test]
    fn a_contour_without_a_net_area_goes_around_the_ones_in_it() {
        let loops = "M0 0H100V100H0V0L-10 -10V-110H-110V-10H-10Z ";
        assert_eq!(alone(&format!("{loops}M10 10V90H90V10Z M20 20H50V50H20Z M40 40V70H70V40Z")), [false; 4]);
    }

    /// Of two whose boxes differ by less than the slack, the one with the larger area comes first.
    #[test]
    fn contours_with_boxes_of_one_size_go_by_area() {
        let path = contours("M50 -0.0001L100.0001 50L50 100.0001L-0.0001 50Z M0 0H100V100H0Z M0 0H200V1H0Z");
        let mut sorted: Vec<Contour> = path.subpaths.iter().enumerate().map(|(i, sp)| Contour::new(i, sp).unwrap()).collect();
        largest_first(&mut sorted);
        assert_eq!(sorted.iter().map(|c| c.unit).collect::<Vec<_>>(), [1, 0, 2]);
    }

    /// The areas of the two loops cancel out, the left one clockwise.
    #[test]
    fn a_contour_cuts_a_hole_in_either_loop_of_a_bow_tie() {
        let tie = "M0 0L100 100V0L0 100Z ";
        assert_eq!(contours(tie).subpaths[0].signed_area(), 0.0);
        assert_eq!(alone(&format!("{tie}M10 45H20V55H10Z")), [false, true]);
        assert_eq!(alone(&format!("{tie}M80 45H90V55H80Z")), [false, false]);
        // One that runs back along itself goes around nothing.
        assert!(Contour::new(0, &contours("M0 0H50V50V0Z").subpaths[0]).is_none());
    }

    /// Slanted slivers side by side: the boxes of many overlap, and nearly all are told apart by
    /// their spans.
    #[test]
    fn spans_tell_slanted_contours_apart() {
        let slivers: Vec<PathData> =
            (0..200).map(|i| (f64::from(i) * -0.5, f64::from(i) * 0.9)).map(|(x, y)| contours(&format!("M{x} {y}l86 50v0.4l-86 -50Z"))).collect();
        let slivers: Vec<Contour> = slivers.iter().enumerate().map(|(i, d)| Contour::new(i, &d.subpaths[0]).unwrap()).collect();
        let pairs = || slivers.iter().enumerate().flat_map(|(i, a)| slivers[..i].iter().map(move |b| (a, b)));
        let near = pairs().filter(|(a, b)| meet(a.bounds, b.bounds)).count();
        let left = pairs().filter(|(a, b)| meet(a.bounds, b.bounds) && !a.apart(b)).count();
        assert!(left * 5 < near, "{left} of {near} pairs left");
        // Contours that cross are never apart.
        let path = contours("M0 0H100V100H0Z M95 95L140 100L100 140Z");
        let [a, b] = [0, 1].map(|i| Contour::new(i, &path.subpaths[i]).unwrap());
        assert!(b.crosses(&a) && !a.apart(&b) && !b.apart(&a));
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
