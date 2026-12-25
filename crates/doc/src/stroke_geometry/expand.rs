//! Constant-width strokes as filled outlines ([`expand`]).
//!
//! The outline follows both sides of the path, as kurbo's stroker does, and takes kurbo's parallel
//! curves, but every part of it is wound the same way. A non-zero fill then paints the union of the
//! parts: each segment's band, its joins and its caps. Two places need that care:
//!
//! - The inner side of a corner passes through the corner itself. Going straight from one band to
//!   the next draws a triangle wound backward there, which the bands cover only while both segments
//!   are longer than the stroke is wide.
//! - Where a curve turns tighter than half the stroke's width, the inner parallel curve runs
//!   backward past the center of curvature. The outline follows the centers instead, and the part
//!   beyond them is a contour of its own ([`Tight`]), overlapping toward the curve by up to the
//!   tolerance so the meeting line lies inside the painted area.

use std::f64::consts::PI;

use super::{LOBE_CUTOFF, OUTLINE_TOL};

use kurbo::common::solve_cubic;
use kurbo::offset::offset_cubic;
use kurbo::{Affine, Arc, BezPath, Cap, CubicBez, Join, Line, ParamCurve, ParamCurveDeriv, ParamCurveNearest, PathEl, Point, QuadBez, Stroke, Vec2};

/// How closely round joins and caps follow their arcs, as a share of half the stroke's width
/// (the share kurbo's stroker takes).
const ARC_TOL: f64 = 1e-3;
/// The smallest turn between two steps of a [`Tight`] part.
const MIN_TURN: f64 = PI / 256.0;
/// How many equal parts of a curve [`tight_parts`] looks for tight turns in.
const PARTS: usize = 8;

/// The outline of `path` stroked with `style`, flattened/fitted to `tol`, to fill with the non-zero
/// rule: segment bands, joins and caps add up where they overlap. Closed subpaths retain holes
/// outside those bands.
pub fn expand(path: &BezPath, style: &Stroke, tol: f64) -> BezPath {
    expand_lobes(path, style, tol, false).0
}

/// [`expand`], without the area beyond the centers of tight turns ([`Tight`]) when `trim` is set,
/// and whether a tight turn had such an area. With `trim` the inner side of a turn tighter than
/// half the width stops at the turn's centers.
pub(super) fn expand_lobes(path: &BezPath, style: &Stroke, tol: f64, trim: bool) -> (BezPath, bool) {
    if !(style.width > 0.0 && style.width.is_finite()) {
        return (BezPath::new(), false);
    }
    if !style.dash_pattern.is_empty() {
        let dashed = kurbo::dash(path.iter(), style.dash_offset, &style.dash_pattern).collect();
        return expand_lobes(&dashed, &Stroke { dash_pattern: Default::default(), ..style.clone() }, tol, trim);
    }
    let mut ex = Expander {
        style,
        half: style.width / 2.0,
        tol,
        trim,
        keep: if trim { LOBE_CUTOFF.get() } else { 0.0 },
        lobes: false,
        // An enlarged stroke has a cutoff that is as much larger, trimmed or not.
        enlarged: LOBE_CUTOFF.get() / OUTLINE_TOL,
        smooth: 2.0 * tol / style.width,
        sides: [BezPath::new(), BezPath::new()],
        far: BezPath::new(),
        kept: BezPath::new(),
        out: BezPath::new(),
        scratch: BezPath::new(),
        start: (Point::ZERO, Vec2::ZERO),
        at: Point::ZERO,
        dir: Vec2::ZERO,
    };
    for el in path.elements() {
        let from = ex.at;
        match *el {
            PathEl::MoveTo(p) => {
                ex.finish_open();
                ex.start.0 = p;
                ex.at = p;
            }
            PathEl::LineTo(p) => ex.line(p),
            PathEl::QuadTo(a, b) => ex.cubic(QuadBez::new(from, a, b).raise()),
            PathEl::CurveTo(a, b, c) => ex.cubic(CubicBez::new(from, a, b, c)),
            PathEl::ClosePath => {
                ex.line(ex.start.0);
                ex.finish_closed();
            }
        }
    }
    ex.finish_open();
    (ex.out, ex.lobes)
}

/// The outline being built.
struct Expander<'a> {
    style: &'a Stroke,
    half: f64,
    tol: f64,
    /// Leave out the parts beyond the centers of tight turns ([`Expander::far`]).
    trim: bool,
    /// The parts whose inner side runs backward by no more than this stay when trimming
    /// ([`Expander::kept`]).
    keep: f64,
    /// Whether a subpath had a part beyond the centers of a tight turn, other than those that stay
    /// when trimming.
    lobes: bool,
    /// How many times larger than its own size the stroke is. A handle or a chord of a path segment
    /// that has no direction at the stroke's own size ([`SHORT2`]) has none here either.
    enlarged: f64,
    /// Two segments that turn by no more than this (its sine) meet without a join.
    smooth: f64,
    /// The subpath's two sides, both in the direction of travel: at minus and plus half the width
    /// along [`normal`].
    sides: [BezPath; 2],
    /// The parts of the subpath beyond the centers of its tight turns ([`Tight`]).
    far: BezPath,
    /// Those of the parts beyond the centers that stay when trimming.
    kept: BezPath,
    out: BezPath,
    scratch: BezPath,
    /// The subpath's first point and the direction it leaves in.
    start: (Point, Vec2),
    /// The last point reached and the direction it was reached in.
    at: Point,
    dir: Vec2,
}

/// The unit normal of unit direction `d` that a positive offset follows ([`offset_cubic`]).
fn normal(d: Vec2) -> Vec2 {
    Vec2::new(-d.y, d.x)
}

/// A handle or a chord no longer than this (squared) gives a curve no direction, as in
/// [`offset_cubic`].
const SHORT2: f64 = 1e-12;

/// The directions curve `c` leaves its start and reaches its end in, as [`offset_cubic`] takes them
/// when `short2` is [`SHORT2`]: a handle no longer than its square root gives none.
fn ends(c: &CubicBez, short2: f64) -> (Vec2, Vec2) {
    let first = |vs: [Vec2; 3]| vs.into_iter().find(|v| v.hypot2() > short2).unwrap_or(vs[2]);
    (first([c.p1 - c.p0, c.p2 - c.p0, c.p3 - c.p0]), first([c.p3 - c.p2, c.p3 - c.p1, c.p3 - c.p0]))
}

/// Where `c` starts with a turn too sharp for [`offset_cubic`], how much of it to leave out there, as
/// a share, and the directions it takes in that part, the last one where the rest starts.
///
/// Where a handle sits on its end point the curve has no speed and turns ever tighter toward it.
/// [`offset_cubic`] can't tell which way it turns there, looks for a cusp that isn't there and can
/// divide by the missing speed, which leaves points that aren't finite. A handle that is almost on
/// its end turns the curve on the spot, between the points the fit is checked at. What is left out is
/// so short that the stroke only turns there ([`Expander::turn`]). It doesn't depend on the
/// tolerance, which would make the stroke's shape depend on it. The lengths below are those of a
/// curve that `c` is `enlarged` times larger than.
fn sharp_start(c: &CubicBez, enlarged: f64) -> Option<(f64, Vec<Vec2>)> {
    /// The longest handle that counts as on its end, also as a share of the curve's size.
    const ON_END: f64 = 2e-3;
    const ON_END_SHARE: f64 = 1e-4;
    /// How far the part left out goes, also as a share of the curve's size. The sharpest of a turn
    /// next to such a handle is over before that.
    const LEFT_OUT: f64 = 2e-4;
    const LEFT_OUT_SHARE: f64 = 1e-5;
    /// Each direction is taken at this share of the last one's parameter, so that turns at any scale
    /// are seen, again between two that differ by more than `STEP`, and at the inflections, where a
    /// turn goes back.
    const CLOSER: f64 = 0.75;
    const SAMPLES: i32 = 80;
    const STEP: f64 = 0.5;
    let size = [c.p1, c.p2, c.p3].iter().map(|p| (*p - c.p0).hypot()).fold(0.0, f64::max) / enlarged;
    if c.p1.distance(c.p0) / enlarged > ON_END.min(ON_END_SHARE * size).max(SHORT2.sqrt()) || is_collinear(c) {
        return None;
    }
    let goes = LEFT_OUT.min(LEFT_OUT_SHARE * size) * enlarged;
    let within = |t: f64| c.eval(t).distance(c.p0) <= goes;
    let mut end = 1e-9;
    while end < 0.25 && within(end) {
        end *= 2.0;
    }
    let mut start = 0.5 * end;
    for _ in 0..20 {
        let mid = 0.5 * (start + end);
        if within(mid) { start = mid } else { end = mid }
    }
    let speed = c.deriv();
    let at = |t: f64| speed.eval(t).to_vec2();
    let mut directions: Vec<Vec2> = Vec::new();
    let mut from = 0.0;
    let mut todo: Vec<f64> = (0..SAMPLES).map(|k| end * CLOSER.powi(k)).chain(c.inflections().into_iter().filter(|t| *t > 0.0 && *t < end)).collect();
    todo.sort_by(|a, b| b.total_cmp(a));
    while let Some(&t) = todo.last() {
        let v = at(t);
        let mid = 0.5 * (from + t);
        if let Some(last) = directions.last()
            && last.cross(v).atan2(last.dot(v)).abs() > STEP
            && t - from > 1e-9 * t
            && todo.len() < 2 * SAMPLES as usize
        {
            todo.push(mid);
            continue;
        }
        if v != Vec2::ZERO {
            directions.push(v);
        }
        from = t;
        todo.pop();
    }
    Some((end, directions))
}

/// `c` with each handle no longer than the square root of `short2`, which gives it no direction
/// ([`ends`]), on its end point.
fn without_tiny_handles(mut c: CubicBez, short2: f64) -> CubicBez {
    let tiny = |a: Point, b: Point| (a - b).hypot2() <= short2;
    if tiny(c.p1, c.p0) {
        c.p1 = c.p0;
    }
    if tiny(c.p2, c.p3) {
        c.p2 = c.p3;
    }
    c
}

fn reversed(c: &CubicBez) -> CubicBez {
    CubicBez::new(c.p3, c.p2, c.p1, c.p0)
}

/// How many straight segments stand in for a parallel curve that can't be fitted.
const STEPS: usize = 256;

/// Writes the parallel curve of `c` at `d` along its [`normal`], fitted to `tol`, to `out`. Where
/// [`offset_cubic`] returns a point that isn't finite, which would leave the whole stroke unpainted,
/// it is [`STEPS`] straight segments between points of the parallel curve instead, whatever `tol` is.
fn parallel_curve(c: &CubicBez, d: f64, tol: f64, out: &mut BezPath) {
    offset_cubic(*c, d, tol, out);
    if out.is_finite() {
        return;
    }
    let (first, last) = ends(c, SHORT2);
    let speed = c.deriv();
    let mut direction = first.normalize();
    out.truncate(0);
    out.move_to(c.p0 + normal(direction) * d);
    for i in 1..STEPS {
        let t = i as f64 / STEPS as f64;
        let v = speed.eval(t).to_vec2();
        // Where the curve stops it keeps the direction it had.
        if v.hypot2() > SHORT2 {
            direction = v.normalize();
        }
        out.line_to(c.eval(t) + normal(direction) * d);
    }
    out.line_to(c.p3 + normal(last.normalize()) * d);
}

/// Adds an arc around `c` from `c + from`, where `out` is, turning by `angle`.
fn arc(out: &mut BezPath, c: Point, from: Vec2, angle: f64) {
    let a = Affine::new([from.x, from.y, -from.y, from.x, c.x, c.y]);
    Arc::new(Point::ORIGIN, (1.0, 1.0), 0.0, angle, 0.0).to_cubic_beziers(ARC_TOL, |p1, p2, p3| out.curve_to(a * p1, a * p2, a * p3));
}

/// Adds `path`, one open contour, to `out` from its end (where `out` is) back to its start.
fn extend_reversed(out: &mut BezPath, path: &BezPath) {
    let els = path.elements();
    for w in els.windows(2).rev() {
        let Some(end) = w[0].end_point() else { continue };
        match w[1] {
            PathEl::QuadTo(a, _) => out.quad_to(a, end),
            PathEl::CurveTo(a, b, _) => out.curve_to(b, a, end),
            PathEl::LineTo(_) | PathEl::MoveTo(_) | PathEl::ClosePath => out.line_to(end),
        }
    }
}

/// The last point of `path`.
fn last_point(path: &BezPath) -> Option<Point> {
    path.elements().last().and_then(PathEl::end_point)
}

impl Expander<'_> {
    /// Adds the join from the last direction to `tangent` at the current point, or starts the
    /// subpath's sides there. `reach` is how far the next segment goes.
    fn join(&mut self, join: Join, tangent: Vec2, reach: f64) {
        let (p, d) = (self.at, tangent.normalize());
        let to = normal(d) * self.half;
        if self.sides[0].elements().is_empty() {
            self.sides[0].move_to(p - to);
            self.sides[1].move_to(p + to);
            self.start.1 = d;
            return;
        }
        let (cross, dot) = (self.dir.cross(d), self.dir.dot(d));
        // A slight turn needs no join, unless the next segment is so short that the inner side
        // would run backward.
        if dot > 0.0 && cross.abs() < self.smooth && self.half * cross.abs() <= reach {
            return;
        }
        let from = normal(self.dir) * self.half;
        // The outer side is the one the path turns away from. Going by the angle also keeps the
        // arc of a full reversal, which can read as a turn either way, on the side it is drawn on.
        let angle = cross.atan2(dot);
        let (outer, inner, s) = if angle >= 0.0 { (0, 1, -1.0) } else { (1, 0, 1.0) };
        match join {
            Join::Miter if 2.0 < (1.0 + dot) * self.style.miter_limit.powi(2) => {
                self.sides[outer].line_to(p + (from + to) * (s / (1.0 + dot)));
                self.sides[outer].line_to(p + to * s);
            }
            Join::Round => arc(&mut self.sides[outer], p, from * s, angle),
            Join::Miter | Join::Bevel => self.sides[outer].line_to(p + to * s),
        }
        // The inner side passes through the corner, so it never runs backward.
        self.sides[inner].line_to(p);
        self.sides[inner].line_to(p - to * s);
    }

    fn line(&mut self, p: Point) {
        self.line_joined(self.style.join, p);
    }

    /// A straight segment to `p` that starts with `join`.
    fn line_joined(&mut self, join: Join, p: Point) {
        if p == self.at {
            return;
        }
        let v = p - self.at;
        self.join(join, v, v.hypot());
        self.dir = v.normalize();
        let n = normal(self.dir) * self.half;
        self.sides[0].line_to(p - n);
        self.sides[1].line_to(p + n);
        self.at = p;
    }

    fn cubic(&mut self, c: CubicBez) {
        if c.p1 == c.p0 && c.p2 == c.p0 && c.p3 == c.p0 {
            return;
        }
        // Every turn whose inner side runs backward by more than this is found, trimmed or not: a part
        // that stays when trimming ([`Expander::keep`]) needs a contour of its own as well.
        let cutoff = if self.trim { self.tol.min(OUTLINE_TOL) } else { self.tol };
        let short2 = SHORT2 * self.enlarged.powi(2);
        // A curve too small to have directions goes straight between its turns, if any.
        if [c.p0, c.p1, c.p2].iter().all(|p| (c.p3 - *p).hypot2() <= short2) {
            let mut join = self.style.join;
            for p in folds(&c, cutoff * self.enlarged).unwrap_or_else(|| vec![c.p3]) {
                self.line_joined(join, p);
                join = Join::Round;
            }
            return;
        }
        let (t0, t1) = ends(&c, short2);
        self.join(self.style.join, t0, (c.p3 - c.p0).hypot());
        self.dir = t0.normalize();
        // What is left out of the curve at an end that turns too sharply is a turn on the spot.
        let whole = without_tiny_handles(c, short2);
        // When trimming, an enlarged stroke is cut into the parts it has at its own size, so that the
        // same ones are trimmed.
        let enlarged = if self.trim { self.enlarged } else { 1.0 };
        let (start, end) = (sharp_start(&whole, enlarged), sharp_start(&reversed(&whole), enlarged));
        let c = match (&start, &end) {
            // Without a handle too short to count, a curve can be straight.
            (None, None) => whole,
            _ => whole.subsegment(start.as_ref().map_or(0.0, |s| s.0)..end.as_ref().map_or(1.0, |e| 1.0 - e.0)),
        };
        if let Some((_, directions)) = &start {
            self.turn_through(directions.iter().copied(), cutoff);
        }
        // A nearly straight fold can still make a tight turn. Classify it on the
        // curve before replacing it with straight segments.
        let parts = if is_collinear(&c) { Vec::new() } else { tight_parts(&c, self.half, cutoff, self.keep, self.tol) };
        if parts.is_empty()
            && let Some(turns) = folds(&c, cutoff)
        {
            // A curve along a line: where it turns back it is round, as a very tight curve is.
            for p in turns {
                self.line_joined(Join::Round, p);
            }
            self.join(Join::Round, ends(&c, short2).1, 0.0);
        } else {
            self.curve_parts(&c, &parts);
        }
        self.at = whole.p3;
        if let Some((_, directions)) = &end {
            self.dir = ends(&c, short2).1.normalize();
            self.turn_through(directions.iter().rev().map(|v| -*v).chain([t1]), cutoff);
            // A slight turn adds nothing. The sides still end where the curve does.
            let n = normal(t1.normalize()) * self.half;
            for (side, p) in self.sides.iter_mut().zip([whole.p3 - n, whole.p3 + n]) {
                if last_point(side).is_some_and(|last| last.distance(p) > 0.1 * self.tol) {
                    side.line_to(p);
                }
            }
        }
        self.dir = t1.normalize();
    }

    /// Turns on the spot through `directions`, in one go as long as they turn the same way.
    fn turn_through(&mut self, directions: impl Iterator<Item = Vec2>, cutoff: f64) {
        /// The most to turn in one go: past half a turn the angle would read the other way.
        const MOST: f64 = 2.0;
        let (mut last, mut turned) = (self.dir, 0.0);
        for to in directions {
            let step = last.cross(to).atan2(last.dot(to));
            if turned * step < 0.0 || f64::abs(turned + step) > MOST {
                self.turn(last, cutoff);
                turned = 0.0;
            }
            turned += step;
            last = to;
        }
        self.turn(last, cutoff);
    }

    /// Turns to direction `to` on the spot, as a curve does next to a handle that is almost on its
    /// end: a round join on the outer side and, as in [`Expander::tight`], a contour of its own on
    /// the inner side when that side runs backward by more than `cutoff`.
    fn turn(&mut self, to: Vec2, cutoff: f64) {
        let (p, before, to) = (self.at, self.dir, to.normalize());
        self.join(Join::Round, to, f64::INFINITY);
        self.dir = to;
        let angle = before.cross(to).atan2(before.dot(to));
        let back = self.half * angle.abs();
        if back <= cutoff {
            return;
        }
        // Wound as the sides are.
        let from = if angle > 0.0 { normal(before) } else { -normal(to) } * self.half;
        let far = if back > self.keep { &mut self.far } else { &mut self.kept };
        far.move_to(p + from);
        arc(far, p, from, angle.abs());
        far.line_to(p);
        far.close_path();
    }

    /// Draw the curve's tight parts and the ordinary offsets between them.
    fn curve_parts(&mut self, c: &CubicBez, parts: &[Tight]) {
        if parts.is_empty() {
            self.parallel(c);
            return;
        }
        // Parts this close leave nothing to draw between them.
        const GAP: f64 = 1e-8;
        let mut from = 0.0;
        for part in parts {
            if part.t0 > from + GAP {
                self.part(&c.subsegment(from..part.t0), None);
            }
            self.part(&c.subsegment(part.t0..part.t1), Some(part));
            from = part.t1;
        }
        if from < 1.0 - GAP {
            self.part(&c.subsegment(from..1.0), None);
        }
    }

    /// The next part `c` of a curve, `tight` when it turns tighter than half the width. A cusp
    /// between two parts is round.
    fn part(&mut self, c: &CubicBez, tight: Option<&Tight>) {
        let (t0, t1) = ends(c, SHORT2);
        // A part that rounding leaves as one point has no direction and nothing to draw: the join
        // after it makes its turn.
        if t0 == Vec2::ZERO || t1 == Vec2::ZERO {
            return;
        }
        self.at = c.p0;
        self.join(Join::Round, t0, f64::INFINITY);
        match tight {
            Some(tight) => self.tight(c, tight),
            None => self.parallel(c),
        }
        self.dir = t1.normalize();
    }

    /// Both parallel curves of `c`, which nowhere turns tighter than half the width.
    fn parallel(&mut self, c: &CubicBez) {
        for (side, d) in self.sides.iter_mut().zip([-self.half, self.half]) {
            parallel_curve(c, d, self.tol, &mut self.scratch);
            side.extend(self.scratch.iter().skip(1));
        }
    }

    /// The part `c` of a curve that turns as `tight` says: on its outer side the parallel curve, on
    /// its inner side the centers it turns around, and the area beyond them up to the inner
    /// parallel curve as a contour of its own. That contour overlaps toward the curve by up to
    /// `tol`, staying within the main contour's painted area.
    fn tight(&mut self, c: &CubicBez, tight: &Tight) {
        let (inner, outer) = if tight.side > 0.0 { (1, 0) } else { (0, 1) };
        parallel_curve(c, -tight.side * self.half, self.tol, &mut self.scratch);
        self.sides[outer].extend(self.scratch.iter().skip(1));
        parallel_curve(c, tight.side * self.half, self.tol, &mut self.scratch);
        let (Some(first), Some(last)) = (self.scratch.elements().first().and_then(PathEl::end_point), last_point(&self.scratch)) else { return };
        for (x, _) in &tight.centers {
            self.sides[inner].line_to(*x);
        }
        self.sides[inner].line_to(last);
        // Wound as the sides are: the inner curve runs backward here.
        let far = if tight.back > self.keep { &mut self.far } else { &mut self.kept };
        if tight.side > 0.0 {
            far.move_to(first);
            far.extend(self.scratch.iter().skip(1));
            tight.centers.iter().rev().for_each(|(x, inset)| far.line_to(*x + *inset));
        } else {
            far.move_to(last);
            extend_reversed(far, &self.scratch);
            tight.centers.iter().for_each(|(x, inset)| far.line_to(*x + *inset));
        }
        far.close_path();
    }

    /// Ends an open subpath with its caps.
    fn finish_open(&mut self) {
        if self.sides[0].elements().is_empty() {
            return;
        }
        let n = normal(self.dir) * self.half;
        let first = normal(self.start.1) * self.half;
        self.out.extend(self.sides[0].iter());
        let (end, start) = (self.at, self.start.0);
        let cap = |out: &mut BezPath, cap: Cap, c: Point, from: Vec2| match cap {
            Cap::Butt => {}
            Cap::Round => arc(out, c, from, PI),
            Cap::Square => {
                out.line_to(c + from + normal(from));
                out.line_to(c - from + normal(from));
            }
        };
        cap(&mut self.out, self.style.end_cap, end, -n);
        if let Some(p) = last_point(&self.sides[1])
            && self.style.end_cap != Cap::Round
        {
            self.out.line_to(p);
        }
        extend_reversed(&mut self.out, &self.sides[1]);
        cap(&mut self.out, self.style.start_cap, start, first);
        self.out.close_path();
        self.next_subpath();
    }

    /// Ends a closed subpath, whose sides are a contour each.
    fn finish_closed(&mut self) {
        if self.sides[0].elements().is_empty() {
            return;
        }
        self.join(self.style.join, self.start.1, 0.0);
        self.out.extend(self.sides[0].iter());
        self.out.close_path();
        if let Some(p) = last_point(&self.sides[1]) {
            self.out.move_to(p);
            extend_reversed(&mut self.out, &self.sides[1]);
            self.out.close_path();
        }
        self.next_subpath();
    }

    fn next_subpath(&mut self) {
        self.lobes |= !self.far.elements().is_empty();
        if !self.trim {
            self.out.extend(self.far.iter());
        }
        self.out.extend(self.kept.iter());
        self.far.truncate(0);
        self.kept.truncate(0);
        self.sides.iter_mut().for_each(|s| s.truncate(0));
    }
}

/// Whether the control points of `c` lie on one line, up to the rounding of a line that is rotated.
fn is_collinear(c: &CubicBez) -> bool {
    /// How far off the line rounding can put a point, as a share of the largest coordinate: each
    /// rotated coordinate rounds three times, and a point and the line each differ from the start.
    const ROUNDING: f64 = 16.0 * f64::EPSILON;
    let vs = [c.p3 - c.p0, c.p1 - c.p0, c.p2 - c.p0];
    let along = vs.into_iter().fold(Vec2::ZERO, |a, b| if b.hypot2() > a.hypot2() { b } else { a });
    let largest = [c.p0, c.p1, c.p2, c.p3].iter().fold(0.0, |m: f64, p| m.max(p.x.abs()).max(p.y.abs()));
    vs.iter().all(|v| v.cross(along).abs() <= ROUNDING * largest * along.hypot())
}

/// The points curve `c` goes straight between, its end last, when it runs along a line (within
/// `tol`) and its handles reach an end or past one: where it turns back, and its end.
fn folds(c: &CubicBez, tol: f64) -> Option<Vec<Point>> {
    let (d01, d23, chord) = (c.p1 - c.p0, c.p3 - c.p2, c.p3 - c.p0);
    let along = [d01, d23].into_iter().fold(chord, |a, b| if b.hypot2() > a.hypot2() { b } else { a });
    let len2 = along.hypot2();
    let [p0, p1, p2, p3] = [c.p0, c.p1, c.p2, c.p3].map(|p| p.to_vec2().dot(along));
    // A handle this close to its end (a share of the curve's extent) counts as on it.
    const NEAR: f64 = 0.01;
    let onward = p3 > p0 && p1 <= p2 && p1 >= p0 + NEAR * (p3 - p0) && p2 <= p3 - NEAR * (p3 - p0);
    let off = tol * tol * len2;
    if onward || [d01, d23, chord].iter().any(|v| v.cross(along).powi(2) >= off) {
        return None;
    }
    let unit = along / len2;
    let base = c.p0.midpoint(c.p3) - unit * (0.5 * (p0 + p3));
    let mut out: Vec<Point> = kurbo::common::solve_quadratic(p1 - p0, 2.0 * p2 - 4.0 * p1 + 2.0 * p0, p3 - 3.0 * p2 + 3.0 * p1 - p0)
        .into_iter()
        .filter(|t| (1e-6..1.0 - 1e-6).contains(t))
        .map(|t| {
            let m = 1.0 - t;
            base + unit * (m * (m * m * p0 + 3.0 * t * (m * p1 + t * p2)) + t * t * t * p3)
        })
        .collect();
    out.push(c.p3);
    Some(out)
}

/// A part of a curve that turns tighter than half the stroke's width.
struct Tight {
    /// The part's parameter range.
    t0: f64,
    t1: f64,
    /// The side it turns toward: 1 along [`normal`], −1 against it.
    side: f64,
    /// How far its inner side runs backward, as [`backward_run`] measures it.
    back: f64,
    /// Where each two neighboring normals cross on that side (no farther out than half the
    /// width), in the direction of travel, without the points a line through the others passes.
    /// Each center carries the far contour's offset toward the curve along its normal, at most
    /// `tol` and no farther than the curve itself.
    centers: Vec<(Point, Vec2)>,
}

/// Whether the derivative control points leave open the possibility of a radius below `half`.
pub(super) fn may_turn_tightly(c: &CubicBez, d1: &QuadBez, half: f64) -> bool {
    // Most curves have room everywhere, which their control points show: the curve is nowhere
    // slower than `slow` nor bends more than `most`.
    let [q0, q1, q2] = [d1.p0, d1.p1, d1.p2].map(|p| p.to_vec2());
    let along = (c.p3 - c.p0).normalize();
    let slow = q0.dot(along).min(q1.dot(along)).min(q2.dot(along));
    let most = (2.0 * q0.cross(q1)).abs().max(q0.cross(q2).abs()).max((2.0 * q1.cross(q2)).abs());
    !(slow > 0.0 && half * most <= slow.powi(3))
}

/// The parts of `c` that turn tighter than `half`, in order, leaving out those whose inner parallel
/// curve runs backward by no more than `cutoff`. Whether one runs backward by more than `keep` does
/// not depend on `cutoff` ([`backward_run`]). `tol` is how closely the inner edge follows the centers.
fn tight_parts(c: &CubicBez, half: f64, cutoff: f64, keep: f64, tol: f64) -> Vec<Tight> {
    let d1 = c.deriv();
    if !may_turn_tightly(c, &d1, half) {
        return vec![];
    }
    let [q0, q1, q2] = [d1.p0, d1.p1, d1.p2].map(|p| p.to_vec2());
    let d2 = d1.deriv();
    // The signed curvature is `bend / speed³`.
    let bend = |t: f64| d1.eval(t).to_vec2().cross(d2.eval(t).to_vec2());
    let tight = |t: f64| half * bend(t).abs() > d1.eval(t).to_vec2().hypot2().powf(1.5);
    // Where a curve has no speed at its end its curvature has no value there: look just inside.
    const EDGE: f64 = 1e-9;
    let mut at: Vec<f64> = (0..=PARTS).map(|i| (i as f64 / PARTS as f64).clamp(EDGE, 1.0 - EDGE)).collect();
    // Probe where the curve is slowest as well as the grid.
    // A curve that stops there (a cusp) has no curvature at that point, only on either side.
    const ASIDE: f64 = 1e-6;
    let [a, b, e] = [q0, (q1 - q0) * 2.0, q2 - q1 * 2.0 + q0];
    let inside = |t: &f64| (EDGE..=1.0 - EDGE).contains(t);
    let slowest = solve_cubic(a.dot(b), b.dot(b) + 2.0 * a.dot(e), 3.0 * b.dot(e), 2.0 * e.dot(e));
    at.extend(slowest.into_iter().flat_map(|t| [t - ASIDE, t, t + ASIDE]).filter(inside));
    // Curvature can peak between those probes: where neither end of an interval turns tightly
    // but its peak does, the peak is probed too.
    let curvature = |t: f64| bend(t).abs() / d1.eval(t).to_vec2().hypot2().powf(1.5);
    at.sort_by(f64::total_cmp);
    at.dedup();
    let probes = at.len();
    for i in 1..probes {
        let (a, b) = (at[i - 1], at[i]);
        if tight(a) || tight(b) {
            continue;
        }
        let peak = curvature_peak(&curvature, a, b);
        if a < peak && peak < b && inside(&peak) && tight(peak) {
            at.push(peak);
        }
    }
    let flips: Vec<f64> = c.inflections().into_iter().filter(inside).collect();
    if !at.iter().any(|t| tight(*t)) {
        return vec![];
    }
    at.extend(flips.iter().copied());
    at.sort_by(f64::total_cmp);
    let mut out = Vec::new();
    let mut open: Option<(f64, f64)> = None;
    let mut close = |open: &mut Option<(f64, f64)>, t1: f64| {
        if let Some((t0, side)) = open.take() {
            let (t0, t1) = (if t0 <= EDGE { 0.0 } else { t0 }, if t1 >= 1.0 - EDGE { 1.0 } else { t1 });
            out.extend(centers(c, [t0, t1], side, half, [cutoff, keep], tol).map(|(back, centers)| Tight { t0, t1, side, back, centers }));
        }
    };
    for w in at.windows(2) {
        let (a, b) = (w[0], w[1]);
        if b <= a {
            continue;
        }
        let side = bend(0.5 * (a + b)).signum();
        if open.is_some_and(|(_, s)| s != side) || flips.contains(&a) {
            close(&mut open, a);
        }
        // An inflection is not tight, whatever rounding says there.
        let is = |t: f64| !flips.contains(&t) && tight(t);
        match (is(a), is(b)) {
            (true, true) => {
                open.get_or_insert((a, side));
            }
            (true, false) => {
                open.get_or_insert((a, side));
                close(&mut open, edge(&tight, a, b));
            }
            (false, true) => open = Some((edge(&tight, b, a), side)),
            (false, false) => {}
        }
    }
    close(&mut open, 1.0);
    out
}

/// Searches for a curvature peak inside a probe interval with 24 golden-section steps.
fn curvature_peak(curvature: &impl Fn(f64) -> f64, mut a: f64, mut b: f64) -> f64 {
    const RATIO: f64 = 0.618_033_988_749_894_9;
    let mut left = b - RATIO * (b - a);
    let mut right = a + RATIO * (b - a);
    let mut left_value = curvature(left);
    let mut right_value = curvature(right);
    for _ in 0..24 {
        if left_value < right_value {
            a = left;
            left = right;
            left_value = right_value;
            right = a + RATIO * (b - a);
            right_value = curvature(right);
        } else {
            b = right;
            right = left;
            right_value = left_value;
            left = b - RATIO * (b - a);
            left_value = curvature(left);
        }
    }
    0.5 * (a + b)
}

/// Between `on`, where `tight` holds, and `off`, where it doesn't: about the last parameter it
/// holds at. It stops a little short of it: [`offset_cubic`] takes many more curves for a part that
/// ends right where its parallel curve has no speed.
fn edge(tight: &impl Fn(f64) -> bool, mut on: f64, mut off: f64) -> f64 {
    for _ in 0..11 {
        let mid = 0.5 * (on + off);
        if tight(mid) {
            on = mid;
        } else {
            off = mid;
        }
    }
    on
}

/// Sample a tight part in steps that turn by at most `turn`.
fn turn_steps(c: &CubicBez, [t0, t1]: [f64; 2], side: f64, turn: f64) -> Option<Vec<(Point, Vec2)>> {
    let d1 = c.deriv();
    let (first, last) = ends(&c.subsegment(t0..t1), SHORT2);
    let dir = |t: f64| {
        let v = d1.eval(t).to_vec2();
        // Right at a cusp the curve has no direction: take the one just after it.
        if v.hypot2() > 1e-24 { v.normalize() } else { d1.eval(t + 1e-9).to_vec2().normalize() }
    };
    // The points and directions of the steps, starting from equal parts: no part then turns all
    // the way round, so its turn can be read from its two ends.
    let mut steps: Vec<(Point, Vec2)> = vec![(c.eval(t0), first.normalize())];
    let mut todo = vec![(t1, last.normalize())];
    todo.extend((1..PARTS).rev().map(|i| t0 + (t1 - t0) * i as f64 / PARTS as f64).map(|t| (t, dir(t))));
    let mut from = t0;
    while let Some(&(t, d)) = todo.last() {
        let Some(&(_, before)) = steps.last() else { break };
        let angle = side * before.cross(d).atan2(before.dot(d));
        if !angle.is_finite() {
            return None;
        }
        // Rounding can turn a nearly straight step the other way.
        if (-1e-6..=turn).contains(&angle) {
            steps.push((c.eval(t), d));
        } else if t - from > 1e-12 {
            let mid = 0.5 * (from + t);
            todo.push((mid, dir(mid)));
            continue;
        } else {
            // A cusp: the direction turns on the spot.
            let angle = if angle < 0.0 { angle + 2.0 * PI } else { angle };
            let n = (angle / turn).ceil().max(1.0) as usize;
            for k in 1..=n {
                let (sin, cos) = (side * angle * k as f64 / n as f64).sin_cos();
                steps.push((c.eval(t), Vec2::new(before.x * cos - before.y * sin, before.x * sin + before.y * cos)));
            }
        }
        from = t;
        todo.pop();
    }
    Some(steps)
}

/// How far the inner side of a tight part runs backward: the length of the line through its points
/// at the part's `steps` ([`turn_steps`]), half the width out on side `side`. Finer steps measure a
/// little more.
fn backward_run(steps: &[(Point, Vec2)], side: f64, half: f64) -> f64 {
    let offset = |(p, d): (Point, Vec2)| p + normal(d) * (side * half);
    steps.windows(2).map(|w| offset(w[0]).distance(offset(w[1]))).sum()
}

/// How far the inner side of a tight part of curve `c` runs backward, and the centers
/// ([`Tight::centers`]) it turns around, each with an offset of up to `tol` toward the curve for the
/// far contour. `None` for a part that runs backward by no more than `cutoff`. One that runs backward
/// by more than `keep` in the steps that `cutoff` takes is measured in the steps that `keep` takes,
/// so that a stroke and an enlarged copy of it, whose `keep` is as much larger, trim the same parts
/// at any tolerance.
fn centers(c: &CubicBez, range: [f64; 2], side: f64, half: f64, [cutoff, keep]: [f64; 2], tol: f64) -> Option<(f64, Vec<(Point, Vec2)>)> {
    let turn_at = |distance: f64| (2.0 * (1.0 - (distance / half).min(1.0)).acos()).max(MIN_TURN);
    let steps = turn_steps(c, range, side, turn_at(cutoff))?;
    let mut back = backward_run(&steps, side, half);
    if back <= cutoff {
        return None;
    }
    if keep > cutoff
        && back > keep
        && let Some(steps) = turn_steps(c, range, side, turn_at(keep))
    {
        back = backward_run(&steps, side, half);
    }
    let cross = |w: &[(Point, Vec2)]| {
        let ((p, d), (q, e)) = (w[0], w[1]);
        let sin = side * d.cross(e);
        let out = if sin > 1e-12 { ((q - p).cross(normal(e)) / sin).clamp(0.0, half) } else { half };
        (p + normal(d) * (side * out), normal(d) * (-side * out.min(tol)))
    };
    let centers: Vec<(Point, Vec2)> = steps.windows(2).map(cross).collect();
    let line: Vec<Point> = centers.iter().map(|(x, _)| *x).collect();
    let keep = corners_of(&line, tol / 2.0);
    Some((back, centers.into_iter().zip(keep).filter_map(|(x, keep)| keep.then_some(x)).collect()))
}

/// Which of `pts` a line through them needs to stay within `tol` of them all: its ends, and the
/// points where it turns.
pub(super) fn corners_of(pts: &[Point], tol: f64) -> Vec<bool> {
    let mut keep = vec![false; pts.len()];
    let Some(last) = pts.len().checked_sub(1) else { return keep };
    (keep[0], keep[last]) = (true, true);
    let mut todo = vec![(0, last)];
    while let Some((a, b)) = todo.pop() {
        let line = Line::new(pts[a], pts[b]);
        let far = (a + 1..b).map(|i| (i, line.nearest(pts[i], 1e-9).distance_sq)).max_by(|x, y| x.1.total_cmp(&y.1));
        if let Some((i, d)) = far
            && d > tol * tol
        {
            keep[i] = true;
            todo.extend([(a, i), (i, b)]);
        }
    }
    keep
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tight_turn_refines_its_centers_at_fine_tolerances() {
        // The parabola (t/4, t²/4) curves toward (0, 1/8) at its start, then
        // flattens. Its radius stays less than the stroke's half-width of 4.
        let c = CubicBez::new((0.0, 0.0), (1.0 / 12.0, 0.0), (1.0 / 6.0, 1.0 / 12.0), (0.25, 0.25));
        let cutoff = OUTLINE_TOL;
        let parts = |tol: f64| tight_parts(&c, 4.0, tol, cutoff, tol);
        let (coarse, fine) = (parts(cutoff), parts(cutoff / 1000.0));
        assert_eq!((coarse.len(), fine.len()), (1, 1), "the same lobe qualifies at both tolerances");
        assert_eq!(coarse[0].back, fine[0].back, "and is measured alike");
        let exact = Point::new(0.0, 0.125);
        let error = |part: &Tight| part.centers[0].0.distance(exact);
        assert!(error(&fine[0]) < error(&coarse[0]) / 4.0, "coarse error {}, fine error {}", error(&coarse[0]), error(&fine[0]));
    }

    /// kurbo 0.13.1 returns points that aren't finite for this curve, whose handle sits on its end.
    #[test]
    fn a_parallel_curve_is_finite_where_the_curve_stops() {
        let c = CubicBez::new((0.5, -3.0), (-0.25, -0.5), (0.0, 0.0), (0.0, 0.0));
        for d in [-0.6, 0.6] {
            let mut out = BezPath::new();
            parallel_curve(&c, d, 5e-5, &mut out);
            assert!(out.is_finite(), "{}", out.to_svg());
            let (start, end) = (out.elements()[0].end_point().unwrap(), last_point(&out).unwrap());
            let (first, last) = ends(&c, SHORT2);
            assert!(start.distance(c.p0 + normal(first.normalize()) * d) < 1e-9 && end.distance(c.p3 + normal(last.normalize()) * d) < 1e-9);
            // No point is farther from the curve than the offset.
            for p in out.elements().iter().filter_map(PathEl::end_point) {
                assert!(c.nearest(p, 1e-9).distance_sq.sqrt() < 0.6 + 1e-3, "{p:?} at {d}");
            }
        }
    }

    /// A turn tighter than the stroke is found where the curve turns most, even when no grid
    /// or speed probe lies near it.
    #[test]
    fn a_curvature_peak_between_the_probes_is_found() {
        // Derivative controls (1, 0), (-1.25, -0.64) and (2.86, 1.07), scaled by 100: the
        // curvature peaks near 0.155 at t = 0.443 and stays below 0.114 at every grid and speed
        // probe, so a half width of 8.8 turns tighter than the peak and than no probe.
        let c = CubicBez::new((0.0, 0.0), (100.0 / 3.0, 0.0), (-25.0 / 3.0, -64.0 / 3.0), (87.0, 43.0 / 3.0));
        let parts = tight_parts(&c, 8.8, 0.01, 0.01, 0.01);
        assert!(parts.iter().any(|p| p.t0 < 0.443 && 0.443 < p.t1), "{:?}", parts.iter().map(|p| (p.t0, p.t1)).collect::<Vec<_>>());
        assert!(tight_parts(&c, 5.0, 0.01, 0.01, 0.01).is_empty(), "a half width below the tightest turn has room");
    }
}
