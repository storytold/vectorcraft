//! Snap Moved Objects Tangent to Paths (Preferences › Smart Guides): where the outline of moved art
//! touches the other art's paths, a curve against a curve or a curve against a straight segment.
//!
//! Each curve is cut into arcs that turn one way, by a quarter turn at most, so an arc runs in a given
//! direction at one point only ([`Part::at`]). For a moved arc and a target arc, each direction both
//! run in gives one way to move the art so that they touch there. Those ways form a [`Track`]. The
//! shortest way of a track is where the two touch by moving straight at each other, and where two
//! tracks cross, one move makes the art touch in two places.

use craft_geom::CubicBez;
use craft_geom::kurbo::common::{solve_itp, solve_quadratic};
use craft_geom::kurbo::{ParamCurveDeriv, ParamCurveExtrema};

use super::moved::{Search, WORK};
use super::targets::{straight, within};
use super::{Line, Overlay, ParamCurve, ParamCurveNearest, PathSeg, Point, Rect, Targets, Vec2};

/// What comparing the bounds of a moved part with a target costs of a pass, what cutting a target
/// segment into parts does, and what measuring a [`Track`] does ([`Search::spend`]).
const COMPARE: usize = 1;
const CUT: usize = 20;
const MEASURE: usize = 400;

/// How many pieces a track is sampled in.
const STEPS: u32 = 8;

/// Most tracks looked at for a move that touches in two places: the ones that pass nearest.
const MAX_TRACKS: usize = 32;

/// How near zero (document units) counts as zero, and how near two ways count as the same.
const ZERO: f64 = 1e-7;

/// How near (document units) an end of a part is to a touch that is there.
const SAME: f64 = 1e-6;

/// The length (document units) from which an edge counts as a straight side. A shorter one may be the
/// piece of a curve between an anchor and the extreme right beside it ([`Part::arc`]).
const SIDE: f64 = 1e-3;

/// Within how much of each other (radians) two directions count as parallel, and how far out of line the
/// two handles of an anchor may be for the path to run smoothly there, as rounded coordinates leave them.
const APART: f64 = 1e-3;

/// Within how much of each other (radians) two directions are one, so that a line along one that crosses
/// a path along the other is as good as on it: 0.001 pt off after 100 pt.
const ROUNDING: f64 = 1e-5;

/// The least angle between the tangents (radians) at two touches beside each other. Less apart, as on
/// either side of an anchor where a path is bent a little, they are one place ([`one_place`]).
const NOTCH: f64 = 0.05;

/// The guide along a tangent reaches this many times the Snapping Tolerance to each side.
const GUIDE: f64 = 10.0;

/// A piece of an outline: a straight segment, or an arc of a curve that turns one way by a quarter
/// turn at most.
#[derive(Clone, Copy, Debug)]
struct Part {
    shape: Shape,
    /// The box round it.
    bounds: Rect,
    /// The least and the greatest angle (radians) it runs at. Running one way or back is the same, so
    /// angles half a turn apart are alike.
    turn: (f64, f64),
}

#[derive(Clone, Copy, Debug)]
enum Shape {
    Edge(Line),
    /// The piece of the curve between two parameters, with the unit direction at each.
    Arc(CubicBez, [f64; 2], [Vec2; 2]),
}

/// The unit direction of `v`; None for a zero or non-finite one.
fn unit(v: Vec2) -> Option<Vec2> {
    let len = v.hypot();
    (len.is_finite() && len > 0.0).then(|| v / len)
}

/// The unit direction `c` leaves its point at `t` in, towards a greater parameter (`ahead`), or
/// arrives there in. Where the curve stands still, as at an anchor with its handle on it, that is the
/// direction of the first derivative that is not zero.
fn direction(c: &CubicBez, t: f64, ahead: bool) -> Option<Vec2> {
    let (first, second) = (c.deriv(), c.deriv().deriv());
    let size = (c.p1 - c.p0).hypot() + (c.p2 - c.p1).hypot() + (c.p3 - c.p2).hypot();
    let moves = |v: Vec2| v.hypot() > 1e-9 * size;
    let (d, dd) = (first.eval(t).to_vec2(), second.eval(t).to_vec2());
    if moves(d) {
        unit(d)
    } else if moves(dd) {
        unit(if ahead { dd } else { -dd })
    } else {
        unit(second.p1 - second.p0)
    }
}

impl Part {
    fn edge(l: Line) -> Option<Self> {
        let u = unit(l.p1 - l.p0).filter(|_| (l.p1 - l.p0).hypot() > 1e-9)?;
        let angle = u.atan2();
        Some(Self { shape: Shape::Edge(l), bounds: Rect::from_points(l.p0, l.p1), turn: (angle, angle) })
    }

    /// The piece of `c` from `t0` to `t1`, which turns one way by a quarter turn at most.
    fn arc(c: CubicBez, t0: f64, t1: f64) -> Option<Self> {
        let (a, b) = (c.eval(t0), c.eval(t1));
        let ends = [direction(&c, t0, true)?, direction(&c, t1, false)?];
        let middle = unit(ends[0] + ends[1])?;
        let off = ends.map(|u| middle.cross(u).atan2(middle.dot(u)));
        let (lo, hi) = (off[0].min(off[1]), off[0].max(off[1]));
        if hi - lo < 1e-7 {
            return Self::edge(Line::new(a, b));
        }
        let angle = middle.atan2();
        // It runs neither back up nor back across, so its ends are at the corners of its box.
        Some(Self { shape: Shape::Arc(c, [t0, t1], ends), bounds: Rect::from_points(a, b), turn: (angle + lo, angle + hi) })
    }

    /// Cut `seg` into parts, added to `out`.
    fn cut(seg: &PathSeg, out: &mut Vec<Self>) {
        if let Some(l) = straight(*seg) {
            out.extend(Self::edge(l).filter(|p| p.bounds.is_finite()));
            return;
        }
        let c = seg.to_cubic();
        if ![c.p0, c.p1, c.p2, c.p3].iter().all(|p| p.is_finite()) {
            return;
        }
        let mut cuts = vec![0.0, 1.0];
        cuts.extend(c.extrema().into_iter().chain(c.inflections()).filter(|t| (0.0..=1.0).contains(t)));
        cuts.sort_by(f64::total_cmp);
        out.extend(cuts.windows(2).filter(|w| w[1] - w[0] > 1e-9).filter_map(|w| Self::arc(c, w[0], w[1])));
    }

    /// The point of the arc where it runs at `angle`, one within its turn. For a straight segment, its
    /// start.
    fn at(&self, angle: f64) -> Point {
        let (c, [t0, t1], ends) = match self.shape {
            Shape::Edge(l) => return l.p0,
            Shape::Arc(c, ts, ends) => (c, ts, ends),
        };
        let u = Vec2::from_angle(angle);
        let off = ends.map(|e| e.cross(u).abs());
        let nearest_end = if off[0] <= off[1] { t0 } else { t1 };
        if off[0].min(off[1]) <= 1e-12 {
            return c.eval(nearest_end);
        }
        // Where the derivative is parallel to `u`.
        let [a, b, d] = [c.p1 - c.p0, c.p2 - c.p1, c.p3 - c.p2].map(|v| v.cross(u));
        let speed = |t: f64| c.deriv().eval(t).to_vec2().hypot();
        let t = solve_quadratic(a, 2.0 * (b - a), a - 2.0 * b + d)
            .into_iter()
            .filter(|t| (t0 - 1e-6..=t1 + 1e-6).contains(t))
            .map(|t| t.clamp(t0, t1))
            // The derivative is parallel to anything where it is zero.
            .max_by(|s, t| speed(*s).total_cmp(&speed(*t)));
        c.eval(t.unwrap_or(nearest_end))
    }

    /// Its two ends, each with the direction it leaves that end in.
    fn ends(&self) -> [(Point, Vec2); 2] {
        match self.shape {
            Shape::Edge(l) => [(l.p0, l.p1 - l.p0), (l.p1, l.p0 - l.p1)],
            Shape::Arc(c, [t0, t1], [a, b]) => [(c.eval(t0), a), (c.eval(t1), -b)],
        }
    }

    /// The unit direction it leaves the end nearest `p` in, where that end is within `off` of `p` and the
    /// direction parallel to the unit direction `u`, one way or the other. None when they are not.
    fn away(&self, p: Point, off: f64, u: Vec2) -> Option<Vec2> {
        let ends = self.ends();
        let (end, away) = if ends[1].0.distance(p) < ends[0].0.distance(p) { ends[1] } else { ends[0] };
        unit(away).filter(|v| end.distance(p) <= off && v.cross(u).abs() < APART)
    }

    /// Does it leave `p`, one of its ends, along the unit direction `u` (`true`) or against it? None when
    /// `p` is not an end of it, or when it runs in another direction there.
    fn leaves(&self, p: Point, u: Vec2) -> Option<bool> {
        self.away(p, SAME, u).map(|v| v.dot(u) > 0.0)
    }

    /// Do this part and `other` meet at an anchor where the path is bent, by less than [`NOTCH`]? Not
    /// where it runs smoothly there, nor where both leave the anchor the same way, as the sides of a
    /// narrow wedge do.
    fn bends_into(&self, other: &Self) -> bool {
        let ends = other.ends();
        self.ends().into_iter().any(|(p, v)| {
            ends.iter().filter(|(q, _)| q.distance(p) <= SAME).any(|(_, w)| match (unit(v), unit(*w)) {
                (Some(v), Some(w)) => v.dot(w) < 0.0 && (APART..NOTCH).contains(&v.cross(w).abs()),
                _ => false,
            })
        })
    }

    /// Does the path go on past the end `p` of this arc across a straight line there along the unit
    /// direction `u`, one this arc stops short of? So it does where the arc runs into a straight side that
    /// is not quite along `u`. Not where one of `parts` goes on from there turned as far as `u` or past
    /// it, as then the line has both on one side, nor where the path ends or has a sharp corner.
    fn crosses_beyond(&self, parts: &[Self], p: Point, u: Vec2) -> bool {
        let Some(here) = self.away(p, SAME, u) else { return false };
        // How far each direction is from `u`, as running one way or back is the same.
        let off = |v: Vec2| v.cross(u) * v.dot(u).signum();
        // The piece of a curve between an anchor and the extreme right beside it may lie between them.
        let next = parts.iter().filter_map(|part| part.away(p, SIDE, u)).filter(|v| v.dot(u).signum() != here.dot(u).signum());
        next.map(|v| off(v) * off(here).signum()).reduce(f64::min).is_some_and(|short| short > ROUNDING)
    }
}

/// The parts of moved art, where they stood when the move began.
#[derive(Default)]
pub(super) struct Outline {
    /// Ascending by the x of the center of their bounds.
    parts: Vec<Part>,
    /// Half the width of the widest.
    reach: f64,
}

impl Outline {
    pub(super) fn of(segments: &[(Rect, PathSeg)]) -> Self {
        let mut parts = vec![];
        segments.iter().for_each(|(_, s)| Part::cut(s, &mut parts));
        parts.sort_by(|a, b| a.bounds.center().x.total_cmp(&b.bounds.center().x));
        let reach = parts.iter().map(|p| p.bounds.width() / 2.0).fold(0.0, f64::max);
        Self { parts, reach }
    }

    /// How many parts it has.
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.parts.len()
    }
}

/// One way to move the art so that it touches a target.
#[derive(Clone, Copy, Debug)]
struct Touch {
    way: Vec2,
    /// Where they touch, on the target.
    at: Point,
    /// The unit direction both run in there.
    along: Vec2,
}

/// The ways that make a moved part, carried by the move, touch a target part.
#[derive(Clone, Copy)]
struct Track {
    moved: Part,
    target: Part,
    by: Vec2,
    kind: Pairing,
}

#[derive(Clone, Copy)]
enum Pairing {
    /// Two arcs, at the angles of the moved one between these two. The target runs at the same angle
    /// plus the last number, a multiple of half a turn.
    Arcs(f64, f64, f64),
    /// An arc, which runs at this angle where it touches a straight segment. The touch is anywhere
    /// along the segment.
    Straight(f64),
}

/// The end of an arc that a straight segment touches though the arc does not turn as far as the segment
/// runs ([`Track::past_an_end`]).
struct End {
    /// Whether the arc is the moved one.
    moves: bool,
    arc: Part,
    /// The end, where the arc was gathered.
    at: Point,
    /// The unit direction of the segment.
    along: Vec2,
}

impl Track {
    /// The tracks of `moved`, carried by `by`, and `target`. None for two straight segments, or when
    /// they run in no direction both have. A straight segment also has one with an arc that stops short of
    /// its direction by less than [`APART`], as that may lie between those of two arcs that meet there. It
    /// touches there unless the path [`crosses_beyond`].
    fn of(moved: Part, target: Part, by: Vec2) -> impl Iterator<Item = Self> {
        use std::f64::consts::PI;
        let straight = |p: &Part| matches!(p.shape, Shape::Edge(_));
        let (m, t) = (straight(&moved), straight(&target));
        // The angles are at most one and a quarter turns apart.
        (-3..=3).map(|k| f64::from(k) * PI).filter_map(move |half| {
            let lo = moved.turn.0.max(target.turn.0 - half);
            let hi = moved.turn.1.min(target.turn.1 - half);
            let slack = if m || t { APART } else { 1e-9 };
            if (m && t) || hi < lo - slack {
                return None;
            }
            let kind = match (m, t) {
                (false, false) => Pairing::Arcs(lo.min(hi), hi, half),
                (false, true) => Pairing::Straight(target.turn.0 - half),
                _ => Pairing::Straight(moved.turn.0 + half),
            };
            Some(Self { moved, target, by, kind })
        })
    }

    /// The end of the arc that touches the straight segment, when the arc stops short of the direction the
    /// segment runs in.
    fn past_an_end(&self) -> Option<End> {
        let Pairing::Straight(angle) = self.kind else { return None };
        let moves = matches!(self.moved.shape, Shape::Arc(..));
        let arc = if moves { self.moved } else { self.target };
        let short = angle < arc.turn.0 - 1e-9 || angle > arc.turn.1 + 1e-9;
        short.then(|| End { moves, arc, at: arc.at(angle), along: Vec2::from_angle(angle) })
    }

    /// The length of the shortest way of a track with a straight segment, whose ways lie along a line.
    fn least(&self) -> f64 {
        let ways = Line::new(self.at(0.0).way.to_point(), self.at(1.0).way.to_point());
        ways.nearest(Point::ZERO, ZERO).distance_sq.sqrt()
    }

    /// The touch at `s` of the track, from 0 to 1.
    fn at(&self, s: f64) -> Touch {
        let (from, at, angle) = match (self.kind, self.moved.shape, self.target.shape) {
            (Pairing::Arcs(lo, hi, half), ..) => {
                let angle = lo + (hi - lo) * s;
                (self.moved.at(angle), self.target.at(angle + half), angle)
            }
            (Pairing::Straight(angle), Shape::Edge(l), _) => (l.eval(s), self.target.at(angle), angle),
            (Pairing::Straight(angle), _, Shape::Edge(l)) => (self.moved.at(angle), l.eval(s), angle),
            (Pairing::Straight(angle), ..) => (self.moved.at(angle), self.target.at(angle), angle),
        };
        Touch { way: at - (from + self.by), at, along: Vec2::from_angle(angle) }
    }

    /// Where `f` of the touch is zero along the track.
    fn zeros(&self, f: impl Fn(&Touch) -> f64) -> Vec<f64> {
        let steps = if matches!(self.kind, Pairing::Straight(_)) { 1 } else { STEPS };
        let mut out = vec![];
        let mut last: Option<(f64, f64)> = None;
        for s in (0..=steps).map(|i| f64::from(i) / f64::from(steps)) {
            let v = f(&self.at(s));
            if v.abs() <= ZERO {
                out.push(s);
            } else if let Some((r, w)) = last.filter(|(_, w)| w.abs() > ZERO && w.signum() != v.signum()) {
                let sign = v.signum();
                out.push(solve_itp(|s| sign * f(&self.at(s)), r, s, 1e-13, 1, 0.2 / (s - r), sign * w, sign * v));
            }
            last = Some((s, v));
        }
        out
    }

    /// The parameters of the track whose way is the shortest near them.
    fn shortest(&self) -> Vec<f64> {
        self.zeros(|t| t.way.dot(t.along))
    }

    /// The stretch of the track round `s` whose ways are at most `reach` long, where the way at `s` is.
    fn stretch(&self, s: f64, reach: f64) -> [f64; 2] {
        [0.0, 1.0].map(|end| {
            if self.at(end).way.hypot() <= reach {
                return end;
            }
            let (mut inside, mut outside) = (s, end);
            for _ in 0..30 {
                let middle = (inside + outside) / 2.0;
                if self.at(middle).way.hypot() <= reach { inside = middle } else { outside = middle }
            }
            inside
        })
    }

    /// How fast the way changes along the track at `s`, along the tangent there.
    fn speed(&self, s: f64) -> f64 {
        let h = if s < 0.5 { 1e-5 } else { -1e-5 };
        let t = self.at(s);
        (self.at(s + h).way - t.way).dot(t.along) / h
    }

    /// The touches of this track and `other` with the same way, near `s` of this and `r` of the other.
    fn meet(&self, other: &Self, mut s: f64, mut r: f64) -> Option<[Touch; 2]> {
        for _ in 0..12 {
            let (a, b) = (self.at(s), other.at(r));
            let turn = a.along.cross(b.along);
            if turn.abs() < APART {
                return None;
            }
            let gap = b.way - a.way;
            if gap.hypot() <= ZERO * 1e-2 {
                return Some([a, b]);
            }
            let (v, w) = (self.speed(s), other.speed(r));
            let (ds, dr) = (gap.cross(b.along) / turn / v, gap.cross(a.along) / turn / w);
            if !ds.is_finite() || !dr.is_finite() {
                return None;
            }
            (s, r) = ((s + ds).clamp(0.0, 1.0), (r + dr).clamp(0.0, 1.0));
        }
        let (a, b) = (self.at(s), other.at(r));
        ((b.way - a.way).hypot() <= ZERO).then_some([a, b])
    }
}

/// Are two touches of one move one place, as on either side of an anchor where a path is bent a little?
/// They lie beside each other along a tangent, at most `near` apart, and the tangents are less than
/// [`NOTCH`] apart. The two sides of a narrow wedge or gap are across from each other instead.
fn one_place([a, b]: &[Touch; 2], near: f64) -> bool {
    let between = b.at - a.at;
    a.along.cross(b.along).abs() < NOTCH && between.hypot() <= near && between.cross(a.along).abs() <= between.dot(a.along).abs()
}

/// Where the segments from `a` to `b` and from `c` to `d` cross, as how far along each it is.
fn crossing([a, b]: [Vec2; 2], [c, d]: [Vec2; 2]) -> Option<(f64, f64)> {
    let (u, v) = (b - a, d - c);
    let across = u.cross(v);
    let (s, r) = ((c - a).cross(v) / across, (c - a).cross(u) / across);
    let on = -1e-3..=1.0 + 1e-3;
    (on.contains(&s) && on.contains(&r)).then_some((s, r))
}

/// The shorter of two moves, the first when they are as long.
fn shorter<T>(best: Option<(f64, T)>, way: f64, touch: T) -> Option<(f64, T)> {
    match best {
        Some((b, t)) if b <= way => Some((b, t)),
        _ => Some((way, touch)),
    }
}

/// The tracks of `art`, carried by `by`, over the target segments `near`, a part of each being within
/// `reach` of the other.
fn tracks(art: &Outline, near: &[(Rect, PathSeg)], by: Vec2, reach: f64, search: &mut Search) -> Vec<Track> {
    let mut out = vec![];
    let mut parts = vec![];
    let meets = |a: &Rect, b: &Rect| a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1;
    for (bounds, seg) in near {
        let b = bounds.inflate(reach, reach) - by;
        let mut cut = false;
        for m in within(&art.parts, |p| p.bounds.center().x, b.center().x, b.width() / 2.0 + art.reach) {
            if !search.spend(COMPARE) {
                return out;
            }
            if !meets(&m.bounds, &b) {
                continue;
            }
            if !std::mem::replace(&mut cut, true) {
                if !search.spend(CUT) {
                    return out;
                }
                parts.clear();
                Part::cut(seg, &mut parts);
            }
            for t in parts.iter().filter(|t| meets(&(m.bounds + by), &t.bounds.inflate(reach, reach))) {
                for track in Track::of(*m, *t, by) {
                    if !search.spend(MEASURE) {
                        return out;
                    }
                    out.push(track);
                }
            }
        }
    }
    out
}

/// The parts of `art` that end within `off` of `p`, among others near it. None when the work left for
/// looking runs out.
fn moved_parts_at<'a>(art: &'a Outline, p: Point, off: f64, search: &mut Search) -> Option<&'a [Part]> {
    let parts = within(&art.parts, |part| part.bounds.center().x, p.x, art.reach + off);
    search.spend(COMPARE * parts.len()).then_some(parts)
}

/// The parts of the targets `near` that pass within `off` of `p`. None when the work left for looking
/// runs out.
fn target_parts_at(near: &[(Rect, PathSeg)], p: Point, off: f64, search: &mut Search) -> Option<Vec<Part>> {
    let mut parts = vec![];
    if !search.spend(COMPARE * near.len()) {
        return None;
    }
    for (_, seg) in near.iter().filter(|(b, _)| b.inflate(off, off).contains(p)) {
        if !search.spend(CUT) {
            return None;
        }
        Part::cut(seg, &mut parts);
    }
    Some(parts)
}

/// Does the path of the arc of `end`, one of `art` or of a target of `near`, go on across the straight
/// segment that touches it there ([`Part::crosses_beyond`])? True too when the work left for looking runs
/// out.
fn crosses_beyond(art: &Outline, near: &[(Rect, PathSeg)], end: &End, search: &mut Search) -> bool {
    let crosses = |parts: &[Part]| end.arc.crosses_beyond(parts, end.at, end.along);
    if end.moves {
        moved_parts_at(art, end.at, SIDE, search).is_none_or(crosses)
    } else {
        target_parts_at(near, end.at, SIDE, search).is_none_or(|parts| crosses(&parts))
    }
}

/// The shortest move of at most `reach` that follows two of `tracks` at once, each given with its
/// parameters of the shortest way ([`Track::shortest`]), and touches in two places that are not one
/// ([`one_place`], with `near`) nor on either side of a slight bend ([`Part::bends_into`]).
fn two_touches(tracks: &[(Track, Vec<f64>)], reach: f64, near: f64) -> Option<[Touch; 2]> {
    // Where each track is in reach: a stretch of it in reach has its shortest way there or at an end.
    let ends = |shortest: &[f64]| shortest.iter().copied().chain([0.0, 1.0]).collect::<Vec<_>>();
    let mut starts: Vec<(f64, usize, f64)> = vec![];
    for (i, (track, shortest)) in tracks.iter().enumerate() {
        starts.extend(ends(shortest).into_iter().map(|s| (track.at(s).way.hypot(), i, s)).filter(|(way, ..)| *way <= reach));
    }
    starts.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Those stretches, sampled. Within one a track is near enough to straight.
    let mut in_reach: Vec<(usize, [f64; 2])> = vec![];
    for (_, i, s) in starts {
        if in_reach.len() == MAX_TRACKS {
            break;
        }
        if !in_reach.iter().any(|(j, [a, b])| *j == i && (*a..=*b).contains(&s)) {
            in_reach.push((i, tracks[i].0.stretch(s, reach)));
        }
    }
    let steps = f64::from(STEPS);
    let sampled: Vec<(&Track, Vec<(f64, Vec2)>)> = in_reach
        .iter()
        .map(|(i, [a, b])| {
            let track = &tracks[*i].0;
            let at = |step: u32| a + (b - a) * f64::from(step) / steps;
            (track, (0..=STEPS).map(|step| (at(step), track.at(at(step)).way)).collect())
        })
        .collect();
    let mut best = None;
    for (i, (track, points)) in sampled.iter().enumerate() {
        for (other, others) in &sampled[i + 1..] {
            if track.target.bends_into(&other.target) || track.moved.bends_into(&other.moved) {
                continue;
            }
            for (p, q) in points.windows(2).flat_map(|p| others.windows(2).map(move |q| (p, q))) {
                let Some((s, r)) = crossing([p[0].1, p[1].1], [q[0].1, q[1].1]) else { continue };
                let (s, r) = (p[0].0 + (p[1].0 - p[0].0) * s, q[0].0 + (q[1].0 - q[0].0) * r);
                let both = track.meet(other, s.clamp(0.0, 1.0), r.clamp(0.0, 1.0));
                if let Some(both) = both.filter(|b| b[0].way.hypot() <= reach && !one_place(b, near)) {
                    best = shorter(best, both[0].way.hypot(), both);
                }
            }
        }
    }
    best.map(|(_, both)| both)
}

/// Does an arc among `parts` end at `p` and go on there as a straight side along the unit direction `u`?
/// Not where another arc leaves `p` the way the side does, as between the curves of a circle: a straight
/// path that ends there too is another one.
fn straightens(parts: &[Part], p: Point, u: Vec2) -> bool {
    let (mut sides, mut arcs) = ([false; 2], [false; 2]);
    for part in parts {
        let Some(ahead) = part.leaves(p, u) else { continue };
        match part.shape {
            Shape::Arc(..) => arcs[usize::from(ahead)] = true,
            Shape::Edge(l) if (l.p1 - l.p0).hypot() > SIDE => sides[usize::from(ahead)] = true,
            Shape::Edge(_) => {}
        }
    }
    (0..2).any(|way| sides[way] && !arcs[way] && arcs[1 - way])
}

/// Does the outline of `art`, carried by `by`, or a target of `near` go on straight from `touch`
/// ([`straightens`])? That is so where a rounded corner ends at a straight side: the two then touch all
/// along that side, and sliding along it to the end of the corner brings nothing. True too when the work
/// left for looking runs out.
fn goes_on_straight(art: &Outline, near: &[(Rect, PathSeg)], by: Vec2, touch: &Touch, search: &mut Search) -> bool {
    let from = touch.at - touch.way - by;
    moved_parts_at(art, from, SAME, search).is_none_or(|parts| straightens(parts, from, touch.along))
        || target_parts_at(near, touch.at, SAME, search).is_none_or(|parts| straightens(&parts, touch.at, touch.along))
}

impl Targets {
    /// The shortest move of at most `reach` that makes `art`, carried by `d`, touch one of the target
    /// segments `near`, or, when there is one, that makes it touch in two places at once. With a unit
    /// direction `line`, the shortest one along that line that makes it touch, but not where the art would
    /// touch all along a straight segment that runs along the line ([`goes_on_straight`]). None when
    /// nothing is in reach. Returns the move, with a line along the tangent and a label at each place it touches.
    pub(super) fn touch_moved(
        &self,
        art: &Outline,
        near: &[(Rect, PathSeg)],
        d: Vec2,
        line: Option<Vec2>,
        reach: f64,
        search: &mut Search,
    ) -> Option<(Vec2, Vec<Overlay>)> {
        let guide = GUIDE * search.tolerance();
        let (mut found, at_ends): (Vec<Track>, Vec<Track>) =
            tracks(art, near, d, reach, search.pass(WORK)).into_iter().partition(|track| track.past_an_end().is_none());
        // Nearest first, for when the work of the pass runs out.
        let mut at_ends: Vec<(f64, Track)> = at_ends.into_iter().map(|track| (track.least(), track)).filter(|(way, _)| *way <= reach).collect();
        at_ends.sort_by(|a, b| a.0.total_cmp(&b.0));
        let left = search.pass(WORK);
        let touching = at_ends.into_iter().filter(|(_, track)| track.past_an_end().is_some_and(|end| !crosses_beyond(art, near, &end, left)));
        found.extend(touching.map(|(_, track)| track));
        let measured = found.into_iter().map(|track| {
            let touches = match line {
                // Along the straight segment itself, the art touches it throughout or not at all.
                Some(u) if matches!(track.kind, Pairing::Straight(angle) if Vec2::from_angle(angle).cross(u).abs() < APART) => vec![],
                Some(u) => track.zeros(|t| t.way.cross(u)),
                None => track.shortest(),
            };
            (track, touches)
        });
        let measured: Vec<(Track, Vec<f64>)> = measured.collect();
        let touches = if let Some(both) = line.is_none().then(|| two_touches(&measured, reach, search.tolerance())).flatten() {
            both.to_vec()
        } else {
            let touches = measured.iter().flat_map(|(track, at)| at.iter().map(|s| track.at(*s)));
            let mut touches: Vec<Touch> = touches.filter(|t| t.way.hypot() <= reach).collect();
            touches.sort_by(|a, b| a.way.hypot().total_cmp(&b.way.hypot()));
            let left = search.pass(WORK);
            let nearest =
                touches.into_iter().find(|t| line.is_none_or(|u| t.along.cross(u).abs() >= APART || !goes_on_straight(art, near, d, t, left)));
            vec![nearest?]
        };
        let way = touches.first()?.way;
        let guides = touches.iter().flat_map(|t| {
            let to = t.along * guide;
            self.line(t.at - to, t.at + to).into_iter().chain(self.label(t.at, "tangent"))
        });
        Some((line.map_or(way, |u| u * way.dot(u)), guides.collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guides::moved::Landing;

    type Segments = Vec<(Rect, PathSeg)>;

    const TANGENT: Landing = Landing { nearest: false, tangent: true };

    fn segments(path: &craft_geom::PathData) -> Segments {
        let all = path.subpaths.iter().flat_map(|sp| (0..sp.segment_count()).map(move |k| crate::guides::targets::segment_target(sp, k)));
        all.collect()
    }

    fn circle(x: f64, y: f64, r: f64) -> Segments {
        segments(&craft_geom::shapes::ellipse(Rect::new(x - r, y - r, x + r, y + r)))
    }

    fn line(a: (f64, f64), b: (f64, f64)) -> (Rect, PathSeg) {
        let l = Line::new(a, b);
        (Rect::from_points(l.p0, l.p1), PathSeg::Line(l))
    }

    /// The move of at most `reach` that makes `moved` touch `near`, and the work it took.
    fn touch(moved: &[(Rect, PathSeg)], near: &[(Rect, PathSeg)], along: Option<Vec2>, reach: f64) -> (Option<(Vec2, usize)>, usize) {
        let mut search = Search::new(reach, TANGENT);
        let found = Targets::default().touch_moved(&Outline::of(moved), near, Vec2::ZERO, along, reach, &mut search);
        (found.map(|(way, guides)| (way, guides.iter().filter(|o| matches!(o, Overlay::Label { .. })).count())), search.used())
    }

    /// A circle of four curves strays from its radius by up to 0.0273%.
    fn round(r: f64) -> f64 {
        3e-4 * r
    }

    /// Two circles touch from outside and from inside, across a gap or a slight overlap, whichever
    /// way they lie, also straight above and beside each other, where the curves of each join.
    #[test]
    fn circles_touch_from_outside_and_inside() {
        let fixed = circle(0.0, 0.0, 100.0);
        for (r, apart) in [(30.0, 130.0), (30.0, 70.0), (250.0, 150.0)] {
            for degrees in [0.0_f64, 17.0, 45.0, 90.0, 133.0, 180.0, 270.0, 301.0] {
                for off in [-2.5, 2.5] {
                    let u = Vec2::from_angle(degrees.to_radians());
                    let at = u * (apart + off);
                    let (found, _) = touch(&circle(at.x, at.y, r), &fixed, None, 4.0);
                    let (way, places) = found.unwrap_or_else(|| panic!("radius {r}, {degrees} degrees, {off} off"));
                    let close = round(100.0) + round(r);
                    assert!((way + u * off).hypot() < 2.0 * close, "{way:?}: radius {r}, {degrees} degrees, {off} off");
                    assert!(((at + way).hypot() - apart).abs() < close, "{way:?}: radius {r}, {degrees} degrees, {off} off");
                    assert_eq!(places, 1);
                }
            }
        }
        assert!(touch(&circle(134.1, 0.0, 30.0), &fixed, None, 4.0).0.is_none(), "beyond the reach");
        assert!(touch(&circle(133.9, 0.0, 30.0), &fixed, None, 4.0).0.is_some(), "within it");
    }

    /// A circle touches a straight segment beside it but not one that ends short of it, and a straight
    /// edge touches a circle. Two straight segments do not touch this way.
    #[test]
    fn a_curve_touches_a_straight_segment() {
        let slope = Vec2::new(4.0, 3.0) / 5.0;
        let normal = Vec2::new(-3.0, 4.0) / 5.0;
        let segment = |from: f64, to: f64| {
            let (a, b) = (slope * from, slope * to);
            vec![line((a.x, a.y), (b.x, b.y))]
        };
        let at = slope * 50.0 + normal * 22.0;
        let round_one = circle(at.x, at.y, 20.0);
        for (moved, near, want) in [(&round_one, segment(0.0, 100.0), -normal * 2.0), (&segment(0.0, 100.0), round_one.clone(), normal * 2.0)] {
            let (way, _) = touch(moved, &near, None, 4.0).0.unwrap();
            assert!((way - want).hypot() < 0.5 && (way.dot(normal) - want.dot(normal)).abs() < round(20.0), "{way:?}");
        }
        assert!(touch(&round_one, &segment(60.0, 100.0), None, 4.0).0.is_none(), "past the end of the segment");
        assert!(touch(&segment(0.0, 100.0), &[line((0.0, 2.0), (80.0, 62.0))], None, 4.0).0.is_none(), "two straight segments");
    }

    /// Along a line the circle slides until it touches, farther than straight at the other circle.
    #[test]
    fn a_curve_touches_along_a_line() {
        // Its center goes along y = 60 until it is 100 from the origin, at x = 80.
        let (way, places) = touch(&circle(83.0, 60.0, 50.0), &circle(0.0, 0.0, 50.0), Some(Vec2::new(1.0, 0.0)), 4.0).0.unwrap();
        assert!((way.x + 3.0).abs() < 0.05 && way.y == 0.0, "{way:?}");
        assert_eq!(places, 1);
        assert!(touch(&circle(83.0, 60.0, 50.0), &circle(0.0, 0.0, 50.0), Some(Vec2::new(1.0, 0.0)), 2.5).0.is_none());
        // On a level segment, 2 pt from its end, it touches wherever it goes.
        assert!(touch(&circle(98.0, 20.0, 20.0), &[line((0.0, 0.0), (100.0, 0.0))], Some(Vec2::new(1.0, 0.0)), 4.0).0.is_none());
    }

    /// Rounded rectangles flush along their sides do not slide along them until the corner arcs meet, nor
    /// does a circle go to the end of a side it is in line with. Two circles, whose curves go on, do slide
    /// until they are side by side, and rounded rectangles still slide until their corners touch.
    #[test]
    fn art_flush_along_a_straight_side_does_not_slide_along_it() {
        let rounded = |x: f64, y: f64, r: f64| segments(&craft_geom::shapes::rounded_rectangle(Rect::new(x, y, x + 60.0, y + 40.0), r));
        let (level, upright) = (Vec2::new(1.0, 0.0), Vec2::new(0.0, 1.0));
        let fixed = rounded(0.0, 0.0, 10.0);
        // Beside it, below it, and over it with their left sides in line.
        for (x, y, r, along) in [(60.0, 3.0, 10.0, upright), (3.0, 40.0, 10.0, level), (0.0, 24.0, 5.0, upright)] {
            assert_eq!(touch(&rounded(x, y, r), &fixed, Some(along), 4.0).0, None, "at ({x}, {y})");
        }
        // The right side runs from y 10 to y 30, level with the circle's center at y 32.
        assert_eq!(touch(&circle(70.0, 32.0, 10.0), &fixed, Some(upright), 4.0).0, None, "a circle beside the target's side");
        assert_eq!(touch(&fixed, &circle(70.0, 32.0, 10.0), Some(upright), 4.0).0, None, "the moved side beside a circle");
        let copies = [fixed.clone(), fixed.clone()].concat();
        assert_eq!(touch(&circle(70.0, 32.0, 10.0), &copies, Some(upright), 4.0).0, None, "a circle beside two copies in place");
        // Also with a straight path of its own through where they touch, or that ends there.
        let with = |y: f64| [circle(0.0, 0.0, 10.0), vec![line((10.0, y), (10.0, 50.0))]].concat();
        for (near, what) in [(circle(0.0, 0.0, 10.0), "alone"), (with(-50.0), "with a path between them"), (with(0.0), "with a path from there")] {
            let (way, _) = touch(&circle(20.0, 3.0, 10.0), &near, Some(upright), 4.0).0.unwrap();
            assert!((way - Vec2::new(0.0, -3.0)).hypot() < 1e-6, "{way:?}: circles side by side, {what}");
        }
        // The centers of the corner arcs are 12 apart in y, so 16 apart in x where the corners touch.
        let (way, _) = touch(&rounded(58.0, 32.0, 10.0), &fixed, Some(level), 4.0).0.unwrap();
        assert!((way - Vec2::new(-2.0, 0.0)).hypot() < 0.05, "{way:?}: corner to corner");
    }

    /// A path bent by 0.02 radians is touched where it is nearest, not on both sides of the bend 3 pt away,
    /// also by a circle so large that it would touch them 20 pt apart, and whichever of the two moves.
    #[test]
    fn a_slight_bend_is_not_touched_on_both_sides() {
        let sides = [Line::new((-100.0, -1.0), (0.0, 0.0)), Line::new((0.0, 0.0), (100.0, -1.0))];
        let bent = sides.map(|l| (Rect::from_points(l.p0, l.p1), PathSeg::Line(l)));
        for r in [10.0, 1000.0] {
            // 0.2 pt above the side on the right, which runs up by 1 in 100.
            let round = circle(3.0, -0.03 - 0.2 - r * 1.00005, r);
            for (moved, near) in [(&round[..], &bent[..]), (&bent[..], &round[..])] {
                let (way, places) = touch(moved, near, None, 4.0).0.unwrap();
                assert!(way.hypot() < 0.25 && places == 1, "{way:?} in {places} places: radius {r}");
            }
        }
    }

    /// A level line touches a curve at an anchor whose handles are out of line by 0.0002 radians, so that
    /// neither of the curves that meet there is level, whichever of the two moves.
    #[test]
    fn a_line_touches_an_anchor_with_handles_slightly_out_of_line() {
        let handle = 10.0 - 5.5e-4;
        let bowl = [
            CubicBez::new((-10.0, 0.0), (-10.0, 5.5), (-5.5, handle), (0.0, 10.0)),
            CubicBez::new((0.0, 10.0), (5.5, handle), (10.0, 5.5), (10.0, 0.0)),
        ]
        .map(|c| (Rect::new(-10.0, 0.0, 10.0, 10.0), PathSeg::Cubic(c)));
        let l = Line::new((-20.0, 12.0), (20.0, 12.0));
        let level = [(Rect::from_points(l.p0, l.p1), PathSeg::Line(l))];
        for (moved, fixed, down) in [(&bowl[..], &level[..], 2.0), (&level[..], &bowl[..], -2.0)] {
            let (way, places) = touch(moved, fixed, None, 4.0).0.unwrap();
            assert!((way - Vec2::new(0.0, down)).hypot() < 1e-6 && places == 1, "{way:?} in {places} places");
        }
    }

    /// An arc goes on as a straight side, but not as a sliver of an edge, nor where a second arc goes on.
    #[test]
    fn an_arc_goes_on_as_a_side_or_not() {
        let up = Vec2::new(0.0, -1.0);
        // A quarter circle that leaves the origin downwards, and one that leaves it upwards.
        let quarter = |way: f64| {
            let c = CubicBez::new((0.0, 0.0), (0.0, 5.5 * way), (4.5, 10.0 * way), (10.0, 10.0 * way));
            Part::arc(c, 0.0, 1.0).unwrap()
        };
        let side = |y: f64| Part::edge(Line::new((0.0, y), (0.0, 0.0))).unwrap();
        for (parts, want, what) in [
            (vec![quarter(1.0), side(-20.0)], true, "a side"),
            (vec![quarter(1.0), side(-2e-5)], false, "a sliver"),
            (vec![quarter(1.0), quarter(-1.0), side(-20.0)], false, "a second arc"),
            (vec![quarter(1.0), side(20.0)], false, "a side the way the arc goes"),
            (vec![side(-20.0)], false, "no arc"),
        ] {
            assert_eq!(straightens(&parts, Point::ZERO, up), want, "{what}");
        }
    }

    /// A circle near two others goes to where it touches both, from outside or inside, rather than to
    /// the nearer of them. Of two such places it goes to the nearer.
    #[test]
    fn a_circle_touches_two_circles_at_once() {
        let close = 0.1;
        // Centers 160 apart and radius 50 all round: the third center is 60 below or above the middle.
        let two = [circle(-80.0, 0.0, 50.0), circle(80.0, 0.0, 50.0)].concat();
        for (from, want) in [((1.5, 61.0), (0.0, 60.0)), ((-0.5, -58.5), (0.0, -60.0))] {
            let (way, places) = touch(&circle(from.0, from.1, 50.0), &two, None, 4.0).0.unwrap();
            assert!((Vec2::new(from.0 + way.x, from.1 + way.y) - Vec2::from(want)).hypot() < close, "{way:?} from {from:?}");
            assert_eq!(places, 2, "from {from:?}");
        }
        // Within a circle of radius 100 round the origin, and outside one of radius 20 at its middle.
        let nested = [circle(0.0, 0.0, 100.0), circle(0.0, 30.0, 20.0)].concat();
        // Radius 30: 70 from the origin and 50 from (0, 30), so y = (70² - 50² + 30²) / 60 = 55.
        let want = Vec2::new((70.0_f64.powi(2) - 55.0 * 55.0).sqrt(), 55.0);
        let (way, places) = touch(&circle(want.x + 1.0, want.y - 1.5, 30.0), &nested, None, 4.0).0.unwrap();
        assert!((way - Vec2::new(-1.0, 1.5)).hypot() < close, "{way:?}");
        assert_eq!(places, 2);
        // Barely through the gap between two: 1 above and 1 below the middle, both in reach.
        let half = (100.0_f64.powi(2) - 1.0).sqrt();
        let gap = [circle(-half, 0.0, 50.0), circle(half, 0.0, 50.0)].concat();
        for y in [0.6, -0.6] {
            let (way, places) = touch(&circle(0.0, y, 50.0), &gap, None, 4.0).0.unwrap();
            assert_eq!(places, 2, "from {y}");
            assert_eq!((y + way.y).signum(), y.signum(), "{way:?} from {y}: the nearer place");
        }
    }

    /// A circle in a corner touches both of its sides, and between two parallel lines just one.
    #[test]
    fn a_circle_touches_both_sides_of_a_corner() {
        let corner = [line((0.0, 0.0), (100.0, 0.0)), line((0.0, 0.0), (0.0, 100.0))];
        let (way, places) = touch(&circle(22.0, 18.5, 20.0), &corner, None, 4.0).0.unwrap();
        assert!((way - Vec2::new(-2.0, 1.5)).hypot() < round(20.0), "{way:?}");
        assert_eq!(places, 2);
        let lines = [line((-100.0, 0.0), (100.0, 0.0)), line((-100.0, 40.0), (100.0, 40.0))];
        let (way, places) = touch(&circle(3.0, 21.0, 20.0), &lines, None, 4.0).0.unwrap();
        assert!((way.y.abs() - 1.0).abs() < 1e-6, "{way:?}");
        assert_eq!(places, 1);
    }

    /// A circle in a wedge of 0.03 radians touches both of its sides, also one smaller than the Snapping
    /// Tolerance, and a large circle over two small ones touches both, though the tangents lie 0.04 radians
    /// apart in each.
    #[test]
    fn a_circle_touches_two_places_with_tangents_nearly_parallel() {
        let half = 0.015_f64;
        for r in [1.5, 10.0] {
            let far = r / half.sin();
            let end = |side: f64| (2.0 * far * half.cos(), 2.0 * far * half.sin() * side);
            let wedge = [line((0.0, 0.0), end(-1.0)), line((0.0, 0.0), end(1.0))];
            let (way, places) = touch(&circle(far - 2.0, 0.02, r), &wedge, None, 4.0).0.unwrap();
            assert!((way - Vec2::new(2.0, -0.02)).hypot() < round(r) / half.sin(), "{way:?}: radius {r}");
            assert_eq!(places, 2, "radius {r}");
        }
        // Centers 40 apart, and 1010 from the large circle's.
        let two = [circle(-20.0, 0.0, 10.0), circle(20.0, 0.0, 10.0)].concat();
        let up = (1010.0_f64.powi(2) - 20.0_f64.powi(2)).sqrt();
        let (way, places) = touch(&circle(1.0, -up - 0.5, 1000.0), &two, None, 4.0).0.unwrap();
        assert!((way - Vec2::new(-1.0, 0.5)).hypot() < 0.1, "{way:?}");
        assert_eq!(places, 2);
    }

    /// A line 0.0005 radians off the side of a rounded rectangle touches the one corner that turns through
    /// its direction, not the end of the other corner, where the side would cross it. Where the corners
    /// stop short of the side's direction, as rounded coordinates leave them, a line along the side does
    /// touch them. So does a line that is off the side only by rounding, and one at the open end of a curve.
    #[test]
    fn a_line_nearly_along_a_side_does_not_cross_it() {
        let fixed = segments(&craft_geom::shapes::rounded_rectangle(Rect::new(0.0, 0.0, 60.0, 40.0), 10.0));
        let tilt = 5e-4;
        // It runs down to the right and passes 1 pt below the start of the top side, at (10, 0).
        let sloping = [line((-40.0, 1.0 - 50.0 * tilt), (100.0, 1.0 + 90.0 * tilt))];
        let below = 1.0 + 40.0 * tilt;
        for (moved, near, down) in [(&sloping[..], &fixed[..], -1.0), (&fixed[..], &sloping[..], 1.0)] {
            let (way, places) = touch(moved, near, None, 4.0).0.unwrap();
            // Where the side ends, at (50, 0), the line is on it.
            assert!((way.y * down - below).abs() < 1e-4 && way.x.abs() < 1e-2, "{way:?}");
            assert_eq!(places, 1);
        }
        let corner = |x: f64, on: f64| {
            let c = CubicBez::new((x - 10.0 * on, 10.0), (x - 10.0 * on, 4.5), (x - 5.5 * on, 0.0011), (x, 0.0));
            (Rect::from_points(c.p0, c.p3), PathSeg::Cubic(c))
        };
        let short = [corner(10.0, 1.0), line((10.0, 0.0), (50.0, 0.0)), corner(50.0, -1.0)];
        let level = [line((-40.0, 1.0), (100.0, 1.0))];
        for (moved, near, down) in [(&level[..], &short[..], -1.0), (&short[..], &level[..], 1.0)] {
            let (way, places) = touch(moved, near, None, 4.0).0.unwrap();
            assert!((way - Vec2::new(0.0, down)).hypot() < 1e-6 && places == 1, "{way:?} in {places} places");
        }
        // A corner that goes on as a side or ends, with the line off its end by an angle.
        let side = [corner(10.0, 1.0), line((10.0, 0.0), (50.0, 0.0011 / 5.5 * -40.0))];
        for (near, off, touches) in [(&side[..], 1e-6, true), (&side[..], 1e-4, false), (&side[..1], 1e-4, true)] {
            let slope = off - 0.0011 / 5.5;
            let moved = [line((-40.0, 1.0 - 50.0 * slope), (100.0, 1.0 + 90.0 * slope))];
            let found = touch(&moved, near, None, 4.0).0;
            assert_eq!(found.is_some(), touches, "{off} radians off, {} parts: {found:?}", near.len());
        }
        // An open end 0.0005 pt past the extreme of its curve, whichever way the curve runs.
        let past = CubicBez::new((0.0, 10.0), (0.0, 4.5), (4.5, -2.7e-4), (10.0, 0.0));
        let slope = 2.7e-4 / 5.5 + 3e-4;
        let moved = [line((-40.0, 1.0 - 50.0 * slope), (100.0, 1.0 + 90.0 * slope))];
        for c in [past, CubicBez::new(past.p3, past.p2, past.p1, past.p0)] {
            let found = touch(&moved, &[(Rect::new(0.0, -2.7e-4, 10.0, 10.0), PathSeg::Cubic(c))], None, 4.0).0;
            assert!(found.is_some_and(|(way, _)| (way - Vec2::new(0.0, -1.0)).hypot() < 1e-3), "{found:?}: {c:?}");
        }
    }

    /// Lines along dense art whose curves stop short of their direction, out of reach, leave the work for
    /// the curve within reach.
    #[test]
    fn ends_out_of_reach_are_not_looked_past() {
        let arch = |x: f64, y: f64| {
            let c = CubicBez::new((x, y + 10.0), (x, y + 4.5), (x + 4.5, y + 0.0011), (x + 10.0, y));
            (Rect::from_points(c.p0, c.p3), PathSeg::Cubic(c))
        };
        let level = [line((-50.0, 0.0), (5000.0, 0.0))];
        let run = |count: i32| {
            let far = (0..count).map(|i| arch(f64::from(i) * 12.0, -7.0));
            touch(&level, &far.chain([arch(20.0, 1.0)]).collect::<Vec<_>>(), None, 4.0)
        };
        let ((alone, one), (among, many)) = (run(0), run(400));
        assert!(alone.is_some_and(|(way, _)| (way - Vec2::new(0.0, 1.0)).hypot() < 1e-6), "{alone:?}");
        assert_eq!(among, alone);
        // Each arch costs the same: none is looked past, which takes a comparison with every other.
        assert!(many < 401 * one, "{many}, one takes {one}");
    }

    /// Where the work runs out on the ends of curves in dense art, the nearest is still landed on.
    #[test]
    fn the_nearest_end_is_looked_past_first() {
        let arch = |x: f64, y: f64| {
            let c = CubicBez::new((x, y + 10.0), (x, y + 4.5), (x + 4.5, y + 0.0011), (x + 10.0, y));
            (Rect::from_points(c.p0, c.p3), PathSeg::Cubic(c))
        };
        let level = [line((-50.0, 0.0), (7000.0, 0.0))];
        // Each end costs a comparison with all of them, more than a pass has for 470.
        let dense: Vec<_> = (0..470).map(|i| arch(f64::from(i) * 12.0, if i == 469 { 1.0 } else { 3.0 })).collect();
        let (way, _) = touch(&level, &dense, None, 4.0).0.unwrap();
        assert!((way - Vec2::new(0.0, 1.0)).hypot() < 1e-6, "{way:?}");
    }

    /// A curve that bends both ways, one with a handle on its anchor and one that doubles back along a
    /// line are cut into parts that each turn one way, and a direction gives the point that runs in it.
    #[test]
    fn parts_turn_one_way() {
        let curve = |p: [(f64, f64); 4]| CubicBez::new(p[0], p[1], p[2], p[3]);
        for c in [
            curve([(0.0, 0.0), (40.0, 80.0), (60.0, -80.0), (100.0, 0.0)]),
            curve([(0.0, 0.0), (0.0, 0.0), (60.0, 0.0), (60.0, 60.0)]),
            curve([(0.0, 0.0), (120.0, 90.0), (-20.0, 90.0), (100.0, 0.0)]),
        ] {
            let mut parts = vec![];
            Part::cut(&PathSeg::Cubic(c), &mut parts);
            assert!(!parts.is_empty());
            for p in &parts {
                let (lo, hi) = p.turn;
                assert!(hi - lo <= std::f64::consts::FRAC_PI_2 + 1e-6, "{p:?}");
                let Shape::Arc(c, [t0, t1], _) = p.shape else { continue };
                let middle = (t0 + t1) / 2.0;
                let angle = c.deriv().eval(middle).to_vec2().atan2();
                let half = std::f64::consts::PI;
                let angle = angle + half * (((lo + hi) / 2.0 - angle) / half).round();
                assert!(p.at(angle).distance(c.eval(middle)) < 1e-6, "{p:?}");
                assert!(p.bounds.inflate(1e-9, 1e-9).contains(c.eval(middle)), "{p:?}");
            }
        }
        let mut back = vec![];
        Part::cut(&PathSeg::Cubic(curve([(0.0, 0.0), (90.0, 0.0), (-60.0, 0.0), (30.0, 0.0)])), &mut back);
        assert!(!back.is_empty() && back.iter().all(|p| matches!(p.shape, Shape::Edge(_))), "{back:?}");
        let mut none = vec![];
        Part::cut(&PathSeg::Cubic(curve([(5.0, 5.0); 4])), &mut none);
        assert!(none.is_empty(), "{none:?}");
    }

    /// Circles out of reach are not measured, and dense curves over dense curves stop at the work of
    /// one pass.
    #[test]
    fn the_work_of_a_pass_is_limited() {
        let field = |x: f64, count: i32| -> Segments {
            (0..count).flat_map(|i| circle(x + f64::from(i % 50) * 3.0, f64::from(i / 50) * 3.0, 10.0)).collect()
        };
        let (found, few) = touch(&circle(0.0, 0.0, 10.0), &circle(21.0, 0.0, 10.0), None, 4.0);
        assert!(found.is_some() && few > 0);
        let far = [circle(21.0, 0.0, 10.0), field(5000.0, 1000)].concat();
        let (_, with_far) = touch(&circle(0.0, 0.0, 10.0), &far, None, 4.0);
        assert_eq!(with_far, few, "art out of reach costs nothing");
        let (_, used) = touch(&field(0.0, 1000), &field(1.0, 1000), None, 4.0);
        assert!(used <= WORK && used > WORK / 2, "{used}");
    }
}
