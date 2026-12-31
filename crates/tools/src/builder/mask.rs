//! Clipping masks and other filled outlines, indexed by where their segments lie. A path cut to a
//! mask asks about every piece of it, so a question must not read all of the mask's segments.

use std::borrow::Cow;
use std::cell::Cell;
use std::ops::Range;

use craft_geom::PathEl;
use craft_geom::kurbo::{CubicBez, ParamCurve, ParamCurveNearest};
use vectorcraft_doc::path_outline::subpath_control_bounds;

use super::fill_area::meet;
use super::*;

/// How many segments, or boxes of the level below, one box of [`Area`] holds.
const FANOUT: usize = 8;

/// How far (pt) past the box of a subpath [`Area::near`] takes segments: more than the 0.001 pt
/// within which an open end meets another path, so the ends of the stretches it gives meet nothing.
const NEAR_REACH: f64 = 2e-3;

/// A segment of an outline.
struct Edge {
    curve: CubicBez,
    line: bool,
    subpath: usize,
    segment: usize,
}

/// A path filled with a rule. Its answers are those of a search through all of its segments.
pub(super) struct Area {
    pub path: PathData,
    pub rule: FillRule,
    /// The bounds of `path`.
    pub bounds: Option<Rect>,
    /// The segments in path order.
    edges: Vec<Edge>,
    /// The index in `edges` of the first segment of each subpath.
    starts: Vec<usize>,
    /// The boxes of each [`FANOUT`] segments, then of each [`FANOUT`] of those boxes, up to one box.
    levels: Vec<Vec<Rect>>,
    /// The anchors of subpaths without segments.
    lone: Vec<Point>,
}

/// The box of the control points of `c`, a little larger so rounding keeps the curve inside it. A
/// segment with a coordinate that is not finite is everywhere, so no search skips it.
fn reach_of(c: &CubicBez) -> Rect {
    let points = [c.p0, c.p1, c.p2, c.p3];
    if !points.iter().all(|p| p.is_finite()) {
        return Rect::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY);
    }
    let size = points.iter().fold(1.0_f64, |m, p| m.max(p.x.abs()).max(p.y.abs()));
    Rect::from_points(c.p0, c.p1).union_pt(c.p2).union_pt(c.p3).inflate(size * 1e-9, size * 1e-9)
}

/// How far `p` lies outside `r`.
fn gap_to(r: &Rect, p: Point) -> f64 {
    (r.x0 - p.x).max(p.x - r.x1).max(0.0).hypot((r.y0 - p.y).max(p.y - r.y1).max(0.0))
}

impl Area {
    pub fn new(path: PathData, rule: FillRule) -> Self {
        let (mut edges, mut starts, mut lone) = (vec![], vec![], vec![]);
        for (subpath, sp) in path.subpaths.iter().enumerate() {
            starts.push(edges.len());
            let count = sp.segment_count();
            if count == 0 {
                lone.extend(sp.anchors.iter().map(|a| a.p));
            }
            edges.extend((0..count).map(|segment| Edge { curve: sp.segment(segment), line: sp.segment_is_line(segment), subpath, segment }));
        }
        let union = |boxes: &[Rect]| boxes.iter().copied().reduce(|a, b| a.union(b)).unwrap_or_default();
        let boxes: Vec<Rect> = edges.iter().map(|e| reach_of(&e.curve)).collect();
        let mut levels: Vec<Vec<Rect>> = vec![boxes.chunks(FANOUT).map(union).collect()];
        while let Some(next) = levels.last().filter(|l| l.len() > 1).map(|l| l.chunks(FANOUT).map(union).collect()) {
            levels.push(next);
        }
        Self { bounds: path.bounds(), path, rule, edges, starts, levels, lone }
    }

    /// Visits the segments in path order, without those of a box for which `enter`, given the box and
    /// the segments in it, is false.
    fn walk(&self, enter: impl Fn(&Rect, Range<usize>) -> bool, mut each: impl FnMut(&Edge)) {
        let mut stack: Vec<(usize, usize)> = self.levels.len().checked_sub(1).map(|top| (top, 0)).into_iter().collect();
        while let Some((level, at)) = stack.pop() {
            let Some(area) = self.levels.get(level).and_then(|l| l.get(at)) else { continue };
            // A box of `level` holds this many segments.
            let size = (0..level).fold(FANOUT, |size, _| size * FANOUT);
            let range = at * size..((at + 1) * size).min(self.edges.len());
            if !enter(area, range.clone()) {
                continue;
            }
            match level.checked_sub(1) {
                Some(below) => stack.extend((at * FANOUT..(at + 1) * FANOUT).rev().map(|child| (below, child))),
                None => self.edges.get(range).unwrap_or_default().iter().for_each(&mut each),
            }
        }
    }

    /// Does the filled area hold `p`? The same as [`path_contains`] of its path.
    pub fn contains(&self, p: Point) -> bool {
        if self.bounds.is_none_or(|b| !b.inflate(1e-6, 1e-6).contains(p)) {
            return false;
        }
        let w = self.winding(p);
        match self.rule {
            FillRule::EvenOdd => w % 2 != 0,
            _ => w != 0,
        }
    }

    /// The winding number of the path around `p`, from a ray to the left as kurbo casts it. What a
    /// stretch of the path wholly left of `p` adds depends only on where the stretch starts and
    /// ends, and a closed subpath there adds nothing.
    fn winding(&self, p: Point) -> i32 {
        let sum = Cell::new(0);
        let below = |q: Point| i32::from(q.y <= p.y);
        let enter = |r: &Rect, range: Range<usize>| {
            if p.y < r.y0 || p.y > r.y1 || p.x < r.x0 {
                return false;
            }
            if p.x <= r.x1 {
                return true;
            }
            let Some(added) = self.left_of(range, below) else { return true };
            sum.set(sum.get() + added);
            false
        };
        self.walk(enter, |e| {
            let to = if e.line { PathEl::LineTo(e.curve.p3) } else { PathEl::CurveTo(e.curve.p1, e.curve.p2, e.curve.p3) };
            sum.set(sum.get() + [PathEl::MoveTo(e.curve.p0), to].winding(p));
        });
        sum.get()
    }

    /// What the segments `range`, all left of a point, add to the winding number around it, with
    /// `below` 1 for the places a ray from the point has passed. None when they are of an open
    /// subpath and others.
    fn left_of(&self, range: Range<usize>, below: impl Fn(Point) -> i32) -> Option<i32> {
        let edges = self.edges.get(range)?;
        let (first, last) = (edges.first()?, edges.last()?);
        let whole = below(last.curve.p3) - below(first.curve.p0);
        if first.subpath == last.subpath {
            return Some(whole);
        }
        if !self.path.subpaths.get(first.subpath..=last.subpath)?.iter().all(|sp| sp.closed) {
            return None;
        }
        // The first subpath ends, and the last one starts, at its first anchor.
        let anchor = |subpath: usize| self.starts.get(subpath).and_then(|s| self.edges.get(*s)).map(|e| below(e.curve.p0));
        Some(whole + anchor(first.subpath)? - anchor(last.subpath)?)
    }

    /// The segment nearest to `p` and its point there, when that is at most `reach` away: the first
    /// of several at the same distance, as [`PathData::nearest`] gives it.
    pub fn nearest_within(&self, p: Point, reach: f64) -> Option<(CubicBez, Point)> {
        let mut best: Option<(f64, CubicBez, Point)> = None;
        self.walk(
            |r, _| gap_to(r, p) <= reach,
            |e| {
                let near = e.curve.nearest(p, 1e-6);
                let d = near.distance_sq.sqrt();
                if d <= reach && best.is_none_or(|b| d < b.0) {
                    best = Some((d, e.curve, e.curve.eval(near.t)));
                }
            },
        );
        best.map(|(_, curve, at)| (curve, at))
    }

    /// The largest distance from `p`, at most `most`, that is no more than a quarter of the way to
    /// any segment `counts` takes, without the segments within `same` of `p`.
    pub fn clearance(&self, p: Point, most: f64, same: f64, counts: impl Fn(&CubicBez) -> bool) -> f64 {
        let side = Cell::new(most);
        self.walk(
            |r, _| gap_to(r, p) <= 4.0 * side.get(),
            |e| {
                // A curve stays in the box of its control points, so a far one is not measured.
                if gap_to(&reach_of(&e.curve), p) > 4.0 * side.get() || !counts(&e.curve) {
                    return;
                }
                let d = e.curve.nearest(p, 1e-12).distance_sq.sqrt();
                if d > same {
                    side.set(side.get().min(d * 0.25));
                }
            },
        );
        side.get()
    }

    /// Is one of the path's anchors in the filled area of `other`?
    pub fn has_anchor_in(&self, other: &Area) -> bool {
        let Some(b) = other.bounds.map(|b| b.inflate(1e-6, 1e-6)) else { return false };
        let found = Cell::new(self.lone.iter().any(|p| other.contains(*p)));
        self.walk(|r, _| !found.get() && meet(r, &b), |e| found.set(found.get() || other.contains(e.curve.p0) || other.contains(e.curve.p3)));
        found.get()
    }

    /// The path without the stretches that cannot meet `sp`: the places where it crosses `sp` are
    /// those of the whole path.
    pub fn near(&self, sp: &SubPath) -> Cow<'_, PathData> {
        let Some(b) = subpath_control_bounds(sp, craft_geom::Affine::IDENTITY).map(|b| b.inflate(NEAR_REACH, NEAR_REACH)) else {
            return Cow::Owned(PathData::default());
        };
        // (subpath, first segment, how many), in path order.
        let mut runs: Vec<(usize, usize, usize)> = vec![];
        let mut taken = 0;
        self.walk(
            |r, _| meet(r, &b),
            |e| {
                if !meet(&reach_of(&e.curve), &b) {
                    return;
                }
                taken += 1;
                match runs.last_mut() {
                    Some((subpath, first, count)) if *subpath == e.subpath && *first + *count == e.segment => *count += 1,
                    _ => runs.push((e.subpath, e.segment, 1)),
                }
            },
        );
        if taken == self.edges.len() {
            return Cow::Borrowed(&self.path);
        }
        let mut out = vec![];
        for runs in runs.chunk_by(|a, b| a.0 == b.0) {
            let Some(whole) = runs.first().and_then(|r| self.path.subpaths.get(r.0)) else { continue };
            out.extend(stretches(whole, runs));
        }
        Cow::Owned(PathData::new(out))
    }

    /// A path that fills the same area as this one inside `bounds`, for an intersection with
    /// something there: far from `bounds`, straight lines go round it on the sides the path does. A
    /// path of up to [`SMALL`] segments, or with an open subpath, stays as it is.
    pub fn around(&self, bounds: &Rect) -> Cow<'_, PathData> {
        if self.edges.len() <= SMALL || !self.path.subpaths.iter().all(|sp| sp.closed) {
            return Cow::Borrowed(&self.path);
        }
        let margin = (bounds.width().max(bounds.height()) * 1e-3).max(1.0);
        let bounds = bounds.inflate(margin, margin);
        let out = std::cell::RefCell::new(Detour::default());
        let enter = |r: &Rect, range: Range<usize>| {
            let sides = Sides::of(r, &bounds);
            let Some((first, last)) = self.edges.get(range).and_then(|e| e.first().zip(e.last())) else { return false };
            if !sides.any() {
                return true;
            }
            let mut out = out.borrow_mut();
            if first.subpath == last.subpath {
                out.far(first.subpath, sides, first.curve.p0, last.curve.p3);
                return false;
            }
            // The first subpath ends, and the last one starts, at its first anchor. Those between
            // them lie on one side of `bounds`, so they enclose nothing in it.
            for (subpath, from, to) in [(first.subpath, Some(first.curve.p0), None), (last.subpath, None, Some(last.curve.p3))] {
                let anchor = self.starts.get(subpath).and_then(|s| self.edges.get(*s)).map(|e| e.curve.p0);
                if let Some((from, to)) = from.or(anchor).zip(to.or(anchor)) {
                    out.far(subpath, sides, from, to);
                }
            }
            false
        };
        self.walk(enter, |e| {
            let sides = Sides::of(&reach_of(&e.curve), &bounds);
            let mut out = out.borrow_mut();
            if sides.any() { out.far(e.subpath, sides, e.curve.p0, e.curve.p3) } else { out.near(e.subpath, &e.curve) }
        });
        Cow::Owned(out.into_inner().finish())
    }
}

/// The most segments of a mask that [`Area::around`] leaves as they are.
const SMALL: usize = 256;

/// The sides of a box on which another box lies wholly, a bit each: left, right, above and below.
#[derive(Clone, Copy)]
struct Sides(u8);

impl Sides {
    fn of(r: &Rect, bounds: &Rect) -> Self {
        let bit = |on: bool, bit: u8| u8::from(on) << bit;
        Self(bit(r.x1 < bounds.x0, 0) | bit(r.x0 > bounds.x1, 1) | bit(r.y1 < bounds.y0, 2) | bit(r.y0 > bounds.y1, 3))
    }

    fn any(self) -> bool {
        self.0 != 0
    }

    fn and(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }
}

/// The closed subpaths that [`Area::around`] makes. A stretch wholly on one side of the box becomes
/// one line: both lie in the half-plane there, so they go round the box the same way.
#[derive(Default)]
struct Detour {
    done: Vec<SubPath>,
    /// The subpath being made: which one it is, and its anchors so far.
    subpath: usize,
    anchors: Vec<craft_geom::Anchor>,
    /// The line being made: the sides its whole stretch lies on, and where it ends.
    line: Option<(Sides, Point)>,
}

impl Detour {
    /// Goes on with `subpath`, at `from` when that is its start.
    fn at(&mut self, subpath: usize, from: Point) {
        if subpath != self.subpath {
            self.close();
            self.subpath = subpath;
        }
        if self.anchors.is_empty() {
            self.anchors.push(craft_geom::Anchor::corner(from));
        }
    }

    fn far(&mut self, subpath: usize, sides: Sides, from: Point, to: Point) {
        self.at(subpath, from);
        let sides = match self.line {
            Some((before, _)) if before.and(sides).any() => before.and(sides),
            _ => {
                self.end_line();
                sides
            }
        };
        self.line = Some((sides, to));
    }

    fn near(&mut self, subpath: usize, c: &CubicBez) {
        self.at(subpath, c.p0);
        self.end_line();
        if c.p0 == c.p3 && c.p0 != c.eval(0.5) {
            // A loop may be all that is left of the subpath, which needs two anchors.
            self.near(subpath, &c.subsegment(0.0..0.5));
            self.near(subpath, &c.subsegment(0.5..1.0));
            return;
        }
        if let Some(a) = self.anchors.last_mut() {
            a.h_out = c.p1;
        }
        self.anchors.push(craft_geom::Anchor { h_in: c.p2, ..craft_geom::Anchor::corner(c.p3) });
    }

    fn end_line(&mut self) {
        if let Some((_, to)) = self.line.take()
            && self.anchors.last().is_some_and(|a| a.p != to)
        {
            self.anchors.push(craft_geom::Anchor::corner(to));
        }
    }

    /// Ends the subpath at its first anchor. One that is a single point encloses nothing.
    fn close(&mut self) {
        self.end_line();
        let mut anchors = std::mem::take(&mut self.anchors);
        if anchors.len() > 2
            && let Some(last) = anchors.pop()
            && let Some(first) = anchors.first_mut()
        {
            first.h_in = last.h_in;
            self.done.push(SubPath::new(anchors, true));
        }
    }

    fn finish(mut self) -> PathData {
        self.close();
        PathData::new(self.done)
    }
}

/// The stretches `runs` (subpath, first segment, how many) of `sp`, a closed subpath's last one going
/// on over its first anchor into the first one.
fn stretches(sp: &SubPath, runs: &[(usize, usize, usize)]) -> Vec<SubPath> {
    let segments = sp.segment_count();
    let mut runs: Vec<(usize, usize)> = runs.iter().map(|r| (r.1, r.2)).collect();
    if let [(0, head), .., (first, count)] = runs.as_mut_slice()
        && sp.closed
        && *first + *count == segments
    {
        *count += *head;
        runs.remove(0);
    }
    let anchors = |first: usize, count: usize| (first..=first + count).filter_map(|i| sp.anchors.get(i % sp.anchors.len())).copied().collect();
    runs.into_iter().map(|(first, count)| if count == segments { sp.clone() } else { SubPath::new(anchors(first, count), false) }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::shapes;

    /// A ring of `teeth` curved and straight teeth around (50, 50), with a hole and a far square.
    fn gear(teeth: usize) -> PathData {
        let points: Vec<Point> = (0..teeth * 2)
            .map(|k| {
                let a = std::f64::consts::PI * k as f64 / teeth as f64;
                let r = if k % 2 == 0 { 48.0 } else { 31.0 };
                Point::new(50.0 + r * a.cos(), 50.0 + r * a.sin())
            })
            .collect();
        let mut ring = SubPath::polyline(&points, true);
        for a in ring.anchors.iter_mut().step_by(3) {
            a.h_out = a.p + craft_geom::Vec2::new(1.5, -2.0);
        }
        let mut path = shapes::ellipse(Rect::new(40.0, 40.0, 60.0, 60.0));
        path.subpaths.insert(0, ring);
        path.subpaths.extend(shapes::rectangle(Rect::new(110.0, 20.0, 130.0, 80.0)).subpaths);
        path
    }

    /// The index gives the same winding, nearest segment and crossings as a search through the path,
    /// also with an open subpath in it.
    #[test]
    fn an_indexed_outline_answers_as_the_path_does() {
        let mut open = gear(40);
        open.subpaths[0].closed = false;
        for (path, name) in [(gear(40), "closed"), (open, "open")] {
            let area = Area::new(path.clone(), FillRule::EvenOdd);
            let bez = path.to_bezpath();
            let anchors: Vec<Point> = path.anchors().map(|(.., a)| a.p).collect();
            let grid = (0..70).flat_map(|x| (0..55).map(move |y| Point::new(f64::from(x) * 2.0 - 3.0, f64::from(y) * 2.0 - 4.0)));
            for p in grid.chain(anchors) {
                assert_eq!(area.winding(p), bez.winding(p), "{name}: winding at {p:?}");
                assert_eq!(area.contains(p), path_contains(&path, FillRule::EvenOdd, p), "{name}: {p:?}");
                let near = path.nearest(p).filter(|n| n.4 <= 2.0).map(|(s, i, _, q, _)| (path.subpaths[s].segment(i), q));
                assert_eq!(area.nearest_within(p, 2.0), near, "{name}: nearest to {p:?}");
            }
            for k in 0..60 {
                let y = f64::from(k) * 1.7;
                let line = SubPath::polyline(&[Point::new(70.0, y), Point::new(125.0, y + 3.0)], false);
                let one = PathData::single(line.clone());
                let found = |other: &PathData| po::addons::pathtools::crossings_on(&one, &[other]);
                assert_eq!(found(&area.near(&line)), found(&path), "{name}: crossings of line {k}");
            }
        }
    }

    /// Inside a box, a path reduced to what lies around it fills what the whole path fills, with the
    /// box in the ring, in its hole, on its first anchor and beside it.
    #[test]
    fn a_path_around_a_box_fills_the_same_area_in_it() {
        let mut path = gear(400);
        // A turn around the box far from it, which adds a winding everywhere in the ring.
        path.subpaths.extend(shapes::rectangle(Rect::new(-500.0, -500.0, 500.0, 500.0)).subpaths);
        for rule in [FillRule::NonZero, FillRule::EvenOdd] {
            let area = Area::new(path.clone(), rule);
            for (x, y) in [(80.0, 45.0), (45.0, 45.0), (95.0, 47.0), (12.0, 20.0), (105.0, 50.0), (300.0, 300.0), (900.0, 0.0)] {
                let bounds = Rect::new(x, y, x + 6.0, y + 6.0);
                let around = area.around(&bounds).into_owned();
                let kept: usize = around.subpaths.iter().map(SubPath::segment_count).sum();
                assert!(kept < 300, "{kept} of {} segments at ({x}, {y})", area.edges.len());
                let reduced = Area::new(around, rule);
                for k in 0..400 {
                    let p = Point::new(x + f64::from(k % 20) * 0.31, y + f64::from(k / 20) * 0.31);
                    assert_eq!(reduced.winding(p), area.winding(p), "{rule:?} at {p:?}");
                }
            }
        }
    }

    /// A segment that ends where it starts encloses an area, also when it is all of its subpath that
    /// reaches the box.
    #[test]
    fn a_loop_of_one_segment_stays_around_a_box() {
        let mut points: Vec<Point> = (0..400).map(|k| Point::new(-f64::from(k), f64::from(k % 2))).collect();
        points.insert(0, points[0]);
        let mut sp = SubPath::polyline(&points, true);
        sp.anchors[0].h_out = Point::new(100.0, -100.0);
        sp.anchors[1].h_in = Point::new(100.0, 100.0);
        let area = Area::new(PathData::single(sp), FillRule::NonZero);
        let around = Area::new(area.around(&Rect::new(20.0, -5.0, 30.0, 5.0)).into_owned(), FillRule::NonZero);
        assert_eq!(around.edges.len(), 2);
        assert!(area.contains(Point::new(25.0, 0.0)));
        assert!(around.contains(Point::new(25.0, 0.0)));
    }

    /// The segments near a subpath go on over the first anchor of a closed outline, so no open end
    /// comes to lie there.
    #[test]
    fn stretches_near_a_subpath_run_over_the_first_anchor() {
        let area = Area::new(shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), FillRule::NonZero);
        let corner = area.path.subpaths[0].anchors[0].p;
        let at = |dx: f64| Point::new(corner.x + dx, corner.y + dx);
        let near = area.near(&SubPath::polyline(&[at(-1.0), at(1.0)], false));
        assert_eq!(near.subpaths.len(), 1);
        assert!(!near.subpaths[0].closed);
        let points: Vec<Point> = near.subpaths[0].anchors.iter().map(|a| a.p).collect();
        assert_eq!(points.len(), 3);
        assert_eq!(points[1], corner);
        let mut far = SubPath::polyline(&[Point::new(40.0, 40.0), Point::new(60.0, 60.0)], false);
        far.anchors[0].h_in = corner;
        far.anchors[1].h_out = corner;
        assert!(area.near(&far).is_empty());
    }
}
