//! Type › Fit Text to Path: text that runs along another object's path at a distance from it.
//!
//! The text is ordinary type on a path ([`TextKind::OnPath`]) in a group with the path or compound
//! path it follows, and [`FittedPath`] names that object. The type path is a curve parallel to one
//! contour of the object ([`parallel`]), so the text draws, hits, saves and exports as any type on a
//! path. After an edit that changes the text or the object, the engine puts the type path back
//! ([`TextObject::follow_fitted_path`]).

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use craft_geom::kurbo::{ParamCurveDeriv, ParamCurveExtrema, ParamCurveNearest};
use craft_geom::{Affine, Anchor, ArcPath, CubicBez, ParamCurve, PathData, Point, Rect, SubPath, Vec2};
use serde::{Deserialize, Serialize};

use crate::text::reverse_from_end;
use crate::{Node, NodeId, NodeKind, TextKind, TextObject};

/// The most segments allowed when building a curve at a nonzero distance.
pub const MAX_SEGMENTS: usize = 4096;
/// The most a piece of a parallel curve turns (radians) between two of its anchors.
const PIECE_TURN: f64 = std::f64::consts::FRAC_PI_8;
/// How many points of each piece [`parallel`] measures against the contour.
const SAMPLES: usize = 8;
/// The most points of one line that [`parallel`] measures against the contour.
const LINE_SAMPLES: usize = 64;
/// The work limit for box checks, curve measurements, and extra sample placement.
const MAX_WORK: usize = 50_000_000;
const NEAREST_WORK: usize = 50;
/// How many neighboring segments share a box that [`parallel`] looks at first.
const RUN: usize = 16;
/// The shortest parallel curve (points) text can run along.
const MIN_LENGTH: f64 = 1e-2;

/// The path that text follows, and how (see the module docs).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FittedPath {
    /// The path or compound path the text follows: another child of the text's group.
    pub path: NodeId,
    /// Which contour of that object, counting through the parts of a compound path in order.
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub contour: usize,
    /// How far the text's baseline runs from the contour (points): above 0 on the side the tops of
    /// the letters face, below 0 on the other side.
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub distance: f64,
    /// The text runs against the direction of the contour.
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub reversed: bool,
}

/// Why text cannot run along a contour at a distance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The contour has no length, or no curve that far from it is long enough for text.
    NoRoom,
    /// The contour has more than [`MAX_SEGMENTS`] segments, or takes too much work to run beside.
    TooComplex,
}

impl FittedPath {
    /// `distance` as a distance to the left of the contour's direction, as drawn, for text whose
    /// text space maps to the document by `xf`. The map between the two is its own inverse.
    pub fn to_left(self, xf: Affine) -> f64 {
        self.distance * self.side(xf)
    }

    /// 1 when the tops of the letters of text drawn through `xf` face the left of the contour's
    /// direction, and -1 when they face its right.
    pub fn side(self, xf: Affine) -> f64 {
        if self.reversed == (xf.determinant() < 0.0) { 1.0 } else { -1.0 }
    }

    /// The type path for this record on `source`, the object [`Self::path`] names, in document
    /// space.
    pub fn type_path(self, source: &Node, xf: Affine) -> Result<PathData, Refused> {
        let contour = contours(source).into_iter().nth(self.contour).ok_or(Refused::NoRoom)?;
        let mut path = parallel(&contour, self.to_left(xf))?;
        if self.reversed {
            reverse_from_end(&mut path);
        }
        Ok(path)
    }

    /// Use the contour itself when the offset has no room or exceeds a complexity limit.
    fn follow(self, source: &Node, xf: Affine) -> Result<PathData, Refused> {
        self.type_path(source, xf).or_else(|err| if self.distance == 0.0 { Err(err) } else { Self { distance: 0.0, ..self }.type_path(source, xf) })
    }
}

impl TextObject {
    /// Updates the type path to follow `source` and returns whether it changed.
    /// Brackets keep their fractions unless an opening path splits the span.
    /// In that case, the longer piece stays. When the path closes, text that ran to its end still ends there.
    pub fn follow_fitted_path(&mut self, source: &Node) -> bool {
        let Some(fitted) = self.fitted.as_deref().copied() else { return false };
        let Ok(path) = fitted.follow(source, self.xf) else { return false };
        let Some(before) = self.type_path() else { return false };
        let span = if before.is_closed() && !path.is_closed() { self.kind.path_span() } else { None };
        let closes = !before.is_closed() && path.is_closed();
        if near(&before, &path) || !self.set_type_path(&path) {
            return false;
        }
        // Without an end bracket, text on a closed path runs a full turn from its start.
        if closes
            && let TextKind::OnPath { start, end: end @ None, .. } = &mut self.kind
            && *start > 0.0
        {
            *end = Some(1.0);
        }
        if let Some((s, e)) = span
            && e >= 1.0
            && let TextKind::OnPath { start, end, .. } = &mut self.kind
        {
            // The closed span ends past 1 by the length of its piece at the start.
            if e > 2.0 - s {
                *start = 0.0;
                *end = Some(end.unwrap_or(s));
            } else {
                *start = s;
                *end = Some(1.0);
            }
        }
        true
    }

    /// Moves text that follows `source` to `distance` from it. Each bracket goes to the point of the
    /// new type path nearest where it stood. An error leaves the text as it was.
    pub fn set_fitted_distance(&mut self, source: &Node, distance: f64) -> Result<(), Refused> {
        let record = FittedPath { distance, ..self.fitted.as_deref().copied().ok_or(Refused::NoRoom)? };
        let path = record.type_path(source, self.xf)?;
        let TextKind::OnPath { path: before, .. } = &self.kind else { return Err(Refused::NoRoom) };
        let old = ArcPath::new(before);
        if !self.set_type_path(&path) {
            return Err(Refused::NoRoom);
        }
        if let TextKind::OnPath { path: local, start, end } = &mut self.kind {
            let (drawn, new) = (ArcPath::new(&path), ArcPath::new(local));
            let (xf, to_text) = (self.xf, self.xf.inverse());
            // Brackets at or past the ends keep their fractions.
            for f in std::iter::once(start).chain(end.as_mut()).filter(|f| **f > 0.0 && **f < 1.0) {
                let moved = drawn.nearest(xf * old.at(*f * old.len()).0).and_then(|s| new.fraction_at(to_text * drawn.at(s).0));
                *f = moved.unwrap_or(*f);
            }
        }
        self.fitted = Some(Box::new(record));
        Ok(())
    }
}

/// The contour of `contours` nearest to `p`.
pub fn nearest_contour(contours: &[SubPath], p: Point) -> Option<usize> {
    let away = |c: &SubPath| PathData::single(c.clone()).nearest(p).map(|(.., distance)| distance);
    let distances = contours.iter().enumerate().filter_map(|(i, c)| Some((i, away(c)?)));
    distances.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i)
}

/// Are `a` and `b` the same path but for the rounding of a map to text space and back?
fn near(a: &PathData, b: &PathData) -> bool {
    let same = |p: Point, q: Point| p.distance(q) <= 1e-9 * (1.0 + p.to_vec2().hypot());
    a.subpaths.len() == b.subpaths.len()
        && a.subpaths.iter().zip(&b.subpaths).all(|(a, b)| {
            a.closed == b.closed
                && a.anchors.len() == b.anchors.len()
                && a.anchors.iter().zip(b.anchors.iter()).all(|(a, b)| same(a.p, b.p) && same(a.h_in, b.h_in) && same(a.h_out, b.h_out))
        })
}

/// The contours of `n` that text can follow: a path's subpaths, or those of a compound path's parts
/// in order. Empty for a guide and for any other object.
pub fn contours(n: &Node) -> Vec<SubPath> {
    match &n.kind {
        NodeKind::Path { path, guide: false, .. } => path.subpaths.clone(),
        NodeKind::Compound { children, .. } => children.iter().flat_map(|c| contours(c)).collect(),
        _ => vec![],
    }
}

/// Finds a contour after an edit within the same path or compound path part.
/// Prefers an exact match at the old index, then an exact match anywhere in that part.
/// Falls back to the old index if the part has the same number of contours.
pub fn contour_after(contour: usize, before: &Node, after: &Node) -> Option<usize> {
    let mut at = contour;
    let (part, was) = parts(before).into_iter().find(|(_, contours)| match at.checked_sub(contours.len()) {
        Some(rest) => {
            at = rest;
            false
        }
        None => true,
    })?;
    let mut first = 0;
    for (id, now) in parts(after) {
        if id == part {
            let old = was.get(at)?;
            let same = if now.get(at) == Some(old) {
                Some(at)
            } else {
                now.iter().position(|c| c == old).or_else(|| (now.len() == was.len()).then_some(at))
            };
            return same.map(|i| first + i);
        }
        first += now.len();
    }
    None
}

/// The paths whose subpaths [`contours`] lists, in the same order.
fn parts(n: &Node) -> Vec<(NodeId, &[SubPath])> {
    match &n.kind {
        NodeKind::Path { path, guide: false, .. } => vec![(n.id, path.subpaths.as_slice())],
        NodeKind::Compound { children, .. } => children.iter().flat_map(|c| parts(c)).collect(),
        _ => vec![],
    }
}

/// The text of `n` that follows a path, with its record.
pub fn fitted(n: &Node) -> Option<(&TextObject, FittedPath)> {
    let NodeKind::Text(t) = &n.kind else { return None };
    let record = t.fitted.as_deref().filter(|_| matches!(t.kind, TextKind::OnPath { .. }))?;
    Some((t, *record))
}

/// Points the texts among `copies`, which are copies of the objects `old` in the same order, at the
/// copies of the paths they follow. A text whose path was not copied with it follows none.
pub(crate) fn relink(old: &[Arc<Node>], copies: &mut [Arc<Node>]) {
    for (i, n) in old.iter().enumerate() {
        let NodeKind::Text(t) = &n.kind else { continue };
        let Some(record) = t.fitted.as_deref() else { continue };
        let path = old.iter().position(|o| o.id == record.path).and_then(|at| copies.get(at)).map(|c| c.id);
        if let Some(copy) = copies.get_mut(i)
            && let NodeKind::Text(t) = &mut Arc::make_mut(copy).kind
        {
            t.fitted = path.map(|path| Box::new(FittedPath { path, ..*record }));
        }
    }
}

/// Points the texts among `children` at the new ids of the paths they follow (`renamed`: new ids by
/// the old ones).
pub(crate) fn rename(children: &mut [Arc<Node>], renamed: &HashMap<NodeId, NodeId>) {
    for child in children {
        let Some(id) = fitted(child).and_then(|(_, record)| renamed.get(&record.path).copied()) else { continue };
        if let NodeKind::Text(t) = &mut Arc::make_mut(child).kind
            && let Some(record) = &mut t.fitted
        {
            record.path = id;
        }
    }
}

/// Where a point lies from a contour ([`offset_at`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Offset {
    /// Its distance to the left of the contour's direction, below 0 on the right (y down).
    pub left: f64,
    /// The point of the contour nearest to it.
    pub foot: Point,
}

/// Where `p` lies from `contour`: past an end of an open one, the distance is measured across the
/// contour's direction there. None for a contour with no length.
pub fn offset_at(contour: &SubPath, p: Point) -> Option<Offset> {
    let one = PathData::single(contour.clone());
    let (_, seg, t, foot, distance) = one.nearest(p)?;
    let n = contour.segment_count();
    let here = tangent(&contour.segment(seg), t);
    let away = p - foot;
    let (at_start, at_end) = (t <= 1e-6, t >= 1.0 - 1e-6);
    let beside = match (at_start, at_end) {
        (true, _) if seg > 0 || contour.closed => Some(tangent(&contour.segment((seg + n - 1) % n), 1.0)),
        (_, true) if seg + 1 < n || contour.closed => Some(tangent(&contour.segment((seg + 1) % n), 0.0)),
        _ => None,
    };
    let left = match beside {
        // At a corner, the side of the line between the directions on both sides of it.
        Some(other) => {
            let side = away.dot(left_of(here) + left_of(other));
            if side < 0.0 { -distance } else { distance }
        }
        None if at_start || at_end => away.dot(left_of(here)),
        None if away.dot(left_of(here)) < 0.0 => -distance,
        None => distance,
    };
    left.is_finite().then_some(Offset { left, foot })
}

/// The left of direction `v` as drawn (y down).
fn left_of(v: Vec2) -> Vec2 {
    Vec2::new(v.y, -v.x)
}

/// The unit direction of `c` at `t`, also where a handle has no length.
fn tangent(c: &CubicBez, t: f64) -> Vec2 {
    let unit = |v: Vec2| Some(v / v.hypot()).filter(|u| u.is_finite());
    let size = (c.p1 - c.p0).hypot() + (c.p2 - c.p1).hypot() + (c.p3 - c.p2).hypot();
    let slope = c.deriv().eval(t).to_vec2();
    let moved = if slope.hypot() > size * 1e-6 { slope } else { c.eval((t + 1e-3).min(1.0)) - c.eval((t - 1e-3).max(0.0)) };
    unit(moved).unwrap_or(Vec2::new(1.0, 0.0))
}

/// A stretch of the curve at a distance from a contour, before the parts too near the contour are
/// taken out.
enum Stretch {
    /// Beside one segment.
    Beside { curve: CubicBez, line: bool, left: f64 },
    /// Around an outer corner, at `radius` from it.
    Around { corner: Point, radius: f64, from: f64, sweep: f64 },
}

impl Stretch {
    /// How the curve's speed at `t` compares to its segment's: below 0 it runs backward there, on
    /// the inner side of a bend tighter than the distance.
    fn stretching(&self, t: f64) -> f64 {
        let Self::Beside { curve, line: false, left } = self else { return 1.0 };
        let first = curve.deriv();
        let (d1, d2) = (first.eval(t).to_vec2(), first.deriv().eval(t).to_vec2());
        let speed = d1.hypot();
        if speed > 1e-9 { 1.0 + left * d1.cross(d2) / speed.powi(3) } else { 1.0 }
    }

    /// The point at `t` and the curve's derivative there.
    fn at(&self, t: f64) -> (Point, Vec2) {
        match self {
            Self::Beside { curve, line, left } => {
                let u = tangent(curve, t);
                let p = curve.eval(t) + left_of(u) * *left;
                let speed = if *line { curve.p0.distance(curve.p3) } else { curve.deriv().eval(t).to_vec2().hypot() * self.stretching(t).max(0.0) };
                (p, u * speed)
            }
            Self::Around { corner, radius, from, sweep } => {
                let (sin, cos) = (from + sweep * t).sin_cos();
                (*corner + Vec2::new(cos, sin) * *radius, Vec2::new(-sin, cos) * (radius * sweep))
            }
        }
    }

    fn is_line(&self) -> bool {
        matches!(self, Self::Beside { line: true, .. })
    }

    /// How many pieces it is drawn with, each turning at most [`PIECE_TURN`].
    fn pieces(&self) -> usize {
        let turn = match self {
            Self::Beside { line: true, .. } => 0.0,
            Self::Beside { curve, .. } => {
                let legs = [curve.p1 - curve.p0, curve.p2 - curve.p1, curve.p3 - curve.p2];
                let legs: Vec<Vec2> = legs.into_iter().filter(|v| v.hypot() > 1e-9).collect();
                legs.windows(2).map(|w| angle(w[0], w[1]).abs()).sum()
            }
            Self::Around { sweep, .. } => sweep.abs(),
        };
        ((turn / PIECE_TURN).ceil() as usize).clamp(1, 32)
    }

    /// How many steps of it are measured against the contour at `distance` from it.
    fn steps(&self, distance: f64) -> usize {
        match self {
            Self::Beside { curve, line: true, .. } => ((4.0 * curve.p0.distance(curve.p3) / distance).ceil() as usize).clamp(SAMPLES, LINE_SAMPLES),
            _ => self.pieces() * SAMPLES,
        }
    }
}

/// The angle from direction `a` to direction `b`.
fn angle(a: Vec2, b: Vec2) -> f64 {
    a.cross(b).atan2(a.dot(b))
}

/// One cubic of the parallel curve.
struct Piece {
    from: Point,
    out: Vec2,
    into: Vec2,
    to: Point,
}

/// The curve `left` points to the left of `contour`'s direction (to its right below 0; y down), as
/// a path of one contour that runs the same way. It goes round the outer corners at that distance
/// and leaves out what would lie nearer to the contour; where that leaves several separate curves, it
/// is the longest. At 0 it is the contour itself.
pub fn parallel(contour: &SubPath, left: f64) -> Result<PathData, Refused> {
    let count = contour.segment_count();
    if left == 0.0 {
        let mut has_length = false;
        for i in 0..count {
            let c = contour.segment(i);
            if !c.is_finite() {
                return Err(Refused::NoRoom);
            }
            has_length = has_length || segment_has_length(c);
        }
        let path = PathData::single(contour.clone());
        return if has_length && path.length() >= MIN_LENGTH { Ok(path) } else { Err(Refused::NoRoom) };
    }
    if count > MAX_SEGMENTS {
        return Err(Refused::TooComplex);
    }
    let segments: Vec<(CubicBez, bool)> = (0..count).map(|i| (contour.segment(i), contour.segment_is_line(i))).collect();
    if !left.is_finite() || !segments.iter().all(|(c, _)| c.is_finite()) {
        return Err(Refused::NoRoom);
    }
    let segments: Vec<(CubicBez, bool)> = segments
        .into_iter()
        .filter(|(c, _)| segment_has_length(*c))
        // A line as a curve of even speed.
        .map(|(c, line)| if line { (CubicBez::new(c.p0, c.p0.lerp(c.p3, 1.0 / 3.0), c.p0.lerp(c.p3, 2.0 / 3.0), c.p3), true) } else { (c, false) })
        .collect();
    let (pieces, closed) = longest_run(trimmed(&segments, contour.closed, left, MAX_WORK)?, contour.closed, left.abs());
    let path = drawn(&pieces, closed, left.abs());
    if segments.is_empty() || path.length() < MIN_LENGTH { Err(Refused::NoRoom) } else { Ok(path) }
}

fn segment_has_length(c: CubicBez) -> bool {
    c.p0.distance(c.p3) + c.p0.distance(c.p1) + c.p2.distance(c.p3) > 1e-6
}

/// The stretches `left` of `segments`, end to end.
fn stretches(segments: &[(CubicBez, bool)], closed: bool, left: f64) -> Vec<Stretch> {
    let mut out = Vec::with_capacity(segments.len() * 2);
    for (i, (curve, line)) in segments.iter().enumerate() {
        out.push(Stretch::Beside { curve: *curve, line: *line, left });
        let Some((next, _)) = segments.get(i + 1).or_else(|| segments.first().filter(|_| closed)) else { continue };
        let (into, onward) = (tangent(curve, 1.0), tangent(next, 0.0));
        let turn = angle(into, onward);
        // The curve opens on the outer side of a corner: the left of a turn to the right.
        if turn.abs() > 1e-4 && (turn > 0.0) == (left > 0.0) {
            let start = left_of(into) * left;
            out.push(Stretch::Around { corner: curve.p3, radius: left.abs(), from: start.y.atan2(start.x), sweep: turn });
        }
    }
    out
}

/// The pieces of the curve `left` of `segments` that lie as far from them as `left`.
/// Refused past `max_work` ([`MAX_WORK`]).
fn trimmed(segments: &[(CubicBez, bool)], closed: bool, left: f64, max_work: usize) -> Result<Vec<Piece>, Refused> {
    let distance = left.abs();
    let boxed: Vec<(CubicBez, Rect)> =
        segments.iter().map(|(c, _)| (*c, Rect::from_points(c.p0, c.p1).union(Rect::from_points(c.p2, c.p3)))).collect();
    let runs: Vec<(Rect, &[(CubicBez, Rect)])> =
        boxed.chunks(RUN).filter_map(|run| Some((run.iter().map(|(_, b)| *b).reduce(|a, b| a.union(b))?, run))).collect();
    let work = Cell::new(0_usize);
    let limit = distance - slack(distance);
    let mut out = vec![];
    for stretch in stretches(segments, closed, left) {
        let steps = stretch.steps(distance);
        let points: Vec<Point> = (0..=steps).map(|k| stretch.at(k as f64 / steps as f64).0).collect();
        let Some(reach) = points.iter().map(|p| Rect::from_points(*p, *p)).reduce(|a, b| a.union(b)) else { continue };
        // A bend between two of the points can lie past their box.
        let reach = reach.inflate(distance * 1.5, distance * 1.5);
        let near: Vec<&(Rect, &[(CubicBez, Rect)])> = runs.iter().filter(|(b, _)| b.overlaps(reach)).collect();
        work.set(work.get() + runs.len());
        let measure = |c: &CubicBez, p: Point| {
            work.set(work.get() + NEAREST_WORK);
            c.nearest(p, 1e-6).distance_sq.sqrt()
        };
        let clear = |t: f64| {
            let p = stretch.at(t).0;
            work.set(work.get() + near.len());
            work.get() <= max_work
                && stretch.stretching(t) > 0.0
                && near.iter().all(|(b, run)| {
                    gap(*b, p) >= limit || {
                        work.set(work.get() + run.len());
                        run.iter().all(|(c, b)| gap(*b, p) >= limit || measure(c, p) >= limit)
                    }
                })
        };
        let mut samples: Vec<f64> = (0..=steps).map(|k| k as f64 / steps as f64).collect();
        if limit > 0.0
            && stretch.is_line()
            && let Some((&start, &end)) = points.first().zip(points.last())
        {
            let bounds = Rect::from_points(start, end).inflate(limit, limit);
            for (_, run) in &near {
                work.set(work.get() + run.len());
                for (c, b) in *run {
                    if b.overlaps(bounds) {
                        sample_near_line(*c, start, end, limit, &work, &mut samples);
                    }
                }
                if work.get() > max_work {
                    return Err(Refused::TooComplex);
                }
            }
            if samples.len() > steps + 1 {
                samples.sort_by(f64::total_cmp);
                samples.dedup();
            }
        }
        let is_clear: Vec<bool> = samples.iter().map(|&t| clear(t)).collect();
        // Where the curve comes clear of the contour or meets it, between a clear step and one that is not.
        let edge = |mut good: f64, mut bad: f64| {
            for _ in 0..30 {
                let mid = 0.5 * (good + bad);
                if clear(mid) {
                    good = mid;
                } else {
                    bad = mid;
                }
            }
            good
        };
        let mut from = None;
        for (k, is_clear) in is_clear.into_iter().enumerate() {
            match (from, is_clear) {
                (None, true) => from = Some(if k == 0 { 0.0 } else { edge(samples[k], samples[k - 1]) }),
                (Some(start), false) => {
                    add_pieces(&stretch, start, edge(samples[k - 1], samples[k]), &mut out);
                    from = None;
                }
                _ => {}
            }
        }
        if let Some(start) = from {
            add_pieces(&stretch, start, 1.0, &mut out);
        }
        if work.get() > max_work {
            return Err(Refused::TooComplex);
        }
    }
    Ok(out)
}

/// Adds projections of the source points closest to a straight stretch.
fn sample_near_line(c: CubicBez, start: Point, end: Point, limit: f64, work: &Cell<usize>, samples: &mut Vec<f64>) {
    let along = end - start;
    let length = along.hypot();
    let unit = along / length;
    let normal = |p: Point| Point::new(0.0, (p - start).cross(unit));
    let across = CubicBez::new(normal(c.p0), normal(c.p1), normal(c.p2), normal(c.p3));
    let heights = [across.p0.y, across.p1.y, across.p2.y, across.p3.y];
    if heights.iter().all(|&y| y >= limit) || heights.iter().all(|&y| y <= -limit) {
        return;
    }
    work.set(work.get() + NEAREST_WORK);
    let mut add = |t: f64| {
        let at = (c.eval(t) - start).dot(unit) / length;
        if at > 0.0 && at < 1.0 && across.eval(t).y.abs() < limit {
            samples.push(at);
        }
    };
    // The distance to the line can have a minimum at an end, a turn, or a crossing.
    let mut lo = 0.0;
    add(lo);
    for hi in across.extrema().into_iter().chain([1.0]) {
        add(hi);
        let y = across.eval(lo).y;
        let next = across.eval(hi).y;
        if (y < 0.0 && next > 0.0) || (y > 0.0 && next < 0.0) {
            // The height is monotone between turns.
            const CROSSING_STEPS: usize = 52;
            let (mut a, mut b) = (lo, hi);
            for _ in 0..CROSSING_STEPS {
                let mid = 0.5 * (a + b);
                if across.eval(mid).y.is_sign_negative() == y.is_sign_negative() {
                    a = mid;
                } else {
                    b = mid;
                }
            }
            work.set(work.get() + CROSSING_STEPS);
            add(0.5 * (a + b));
        }
        lo = hi;
    }
}

/// How much nearer than `distance` a point of the parallel curve may measure.
fn slack(distance: f64) -> f64 {
    (distance * 1e-3).max(1e-4)
}

/// How far `p` lies outside `b`.
fn gap(b: Rect, p: Point) -> f64 {
    let x = (b.x0 - p.x).max(p.x - b.x1).max(0.0);
    let y = (b.y0 - p.y).max(p.y - b.y1).max(0.0);
    x.hypot(y)
}

/// Adds `stretch` from `t0` to `t1` to `out`.
fn add_pieces(stretch: &Stretch, t0: f64, t1: f64, out: &mut Vec<Piece>) {
    if t1 - t0 <= 1e-9 {
        return;
    }
    let count = ((stretch.pieces() as f64 * (t1 - t0)).ceil() as usize).max(1);
    let step = (t1 - t0) / count as f64;
    for i in 0..count {
        let ((from, d0), (to, d1)) = (stretch.at(t0 + step * i as f64), stretch.at(t0 + step * (i + 1) as f64));
        if from.distance(to) <= 1e-9 {
            continue;
        }
        let (out_handle, in_handle) = if stretch.is_line() { (Vec2::ZERO, Vec2::ZERO) } else { (d0 * (step / 3.0), d1 * (step / -3.0)) };
        out.push(Piece { from, out: out_handle, into: in_handle, to });
    }
}

/// The longest unbroken run of `pieces`, and whether it is a loop. A part of a contour with no room
/// for the curve, such as a narrow neck, breaks the pieces into runs. A run goes on in the one that
/// starts where it ends. The pieces of an open contour from its start on are no loop.
fn longest_run(pieces: Vec<Piece>, closed: bool, distance: f64) -> (Vec<Piece>, bool) {
    // How far apart the slack can leave two pieces that cross at a corner: most at the least turn that
    // brings one of them too near the other's segment.
    let reach = 2.0 * (2.0 * slack(distance) * distance).sqrt();
    let meet = |a: &[Piece], b: &[Piece]| a.last().zip(b.first()).is_some_and(|(a, b)| a.to.distance(b.from) <= reach);
    let length_of = |run: &[Piece]| run.iter().map(|p| p.from.distance(p.to)).sum::<f64>();
    let mut runs: VecDeque<Vec<Piece>> = VecDeque::new();
    for piece in pieces {
        let piece = vec![piece];
        match runs.back_mut().filter(|run| meet(run, &piece)) {
            Some(run) => run.extend(piece),
            None => runs.push_back(piece),
        }
    }
    let mut best = (vec![], false);
    let mut length = 0.0;
    let mut from_start = !closed;
    while let Some(mut run) = runs.pop_front() {
        let open = std::mem::take(&mut from_start);
        // The ends of a run a few times as long as `reach` can meet without a loop.
        while open || !meet(&run, &run) || length_of(&run) < 4.0 * reach {
            if let Some(next) = runs.iter().position(|r| meet(&run, r)).and_then(|i| runs.remove(i)) {
                run.extend(next);
            } else if let Some(mut before) = runs.iter().position(|r| meet(r, &run)).and_then(|i| runs.remove(i)) {
                before.append(&mut run);
                run = before;
            } else {
                break;
            }
        }
        let long = length_of(&run);
        if long > length {
            let looped = !open && meet(&run, &run);
            (best, length) = ((run, looped), long);
        }
    }
    best
}

/// `pieces` as one contour: two that end and start at the same point share an anchor, and a line
/// joins any others.
fn drawn(pieces: &[Piece], closed: bool, distance: f64) -> PathData {
    let mut anchors: Vec<Anchor> = Vec::with_capacity(pieces.len() + 1);
    let near = 4.0 * slack(distance);
    // The end of the piece before: its point and its handle.
    let mut end: Option<(Point, Vec2)> = pieces.last().filter(|_| closed).map(|p| (p.to, p.into));
    let mut last = None;
    for piece in pieces {
        let start = piece.from;
        match end {
            Some((p, into)) if p.distance(start) <= near => anchors.push(Anchor::with_handles(start, start + into, start + piece.out)),
            Some((p, into)) => {
                let before = Anchor::with_handles(p, p + into, p);
                // Round a closed contour the first piece's end before is the last anchor.
                if anchors.is_empty() {
                    last = Some(before)
                } else {
                    anchors.push(before)
                }
                anchors.push(Anchor::with_handles(start, start, start + piece.out));
            }
            None => anchors.push(Anchor::with_handles(start, start, start + piece.out)),
        }
        end = Some((piece.to, piece.into));
    }
    if closed {
        anchors.extend(last);
    } else if let Some((p, into)) = end {
        anchors.push(Anchor::with_handles(p, p + into, p));
    }
    PathData::single(SubPath::new(anchors, closed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Appearance, CharStyle};

    /// A circle of radius `r` about the origin that runs clockwise on screen.
    fn circle(r: f64) -> SubPath {
        let k = 0.552_284_749_8 * r;
        let at = |x: f64, y: f64, hx: f64, hy: f64| Anchor::smooth(Point::new(x, y), Point::new(x + hx, y + hy));
        SubPath::new(vec![at(0.0, -r, k, 0.0), at(r, 0.0, 0.0, k), at(0.0, r, -k, 0.0), at(-r, 0.0, 0.0, -k)], true)
    }

    /// A 100 pt square from the origin that runs clockwise on screen.
    fn square() -> SubPath {
        SubPath::polyline(&[Point::ZERO, Point::new(100.0, 0.0), Point::new(100.0, 100.0), Point::new(0.0, 100.0)], true)
    }

    fn path_node(id: u64, sp: SubPath) -> Node {
        Node::path(NodeId(id), PathData::single(sp), Appearance::default())
    }

    /// Text on the parallel of `source` that `record` gives.
    fn text_on(source: &Node, record: FittedPath) -> TextObject {
        let mut t = TextObject::point(Point::ZERO, "Round", CharStyle::default());
        t.xf = Affine::IDENTITY;
        t.kind = TextKind::OnPath { path: record.type_path(source, Affine::IDENTITY).unwrap(), start: 0.25, end: None };
        t.fitted = Some(Box::new(record));
        t
    }

    fn record(distance: f64) -> FittedPath {
        FittedPath { path: NodeId(1), contour: 0, distance, reversed: false }
    }

    #[test]
    fn the_curve_beside_a_circle_is_a_circle() {
        for (left, r) in [(20.0, 120.0), (-30.0, 70.0)] {
            let path = parallel(&circle(100.0), left).unwrap();
            assert!(path.is_closed() && path.subpaths.len() == 1);
            let arc = ArcPath::new(&path);
            assert!((arc.len() - std::f64::consts::TAU * r).abs() < 0.1, "{left}: {}", arc.len());
            for i in 0..50 {
                let (p, dir) = arc.at(arc.len() * f64::from(i) / 50.0);
                assert!((p.to_vec2().hypot() - r).abs() < 0.05, "{left}: {p:?}");
                // It runs the same way round.
                assert!(p.to_vec2().cross(dir) > 0.0);
            }
        }
    }

    #[test]
    fn corners_are_rounded_outside_and_sharp_inside() {
        let outside = parallel(&square(), 10.0).unwrap();
        // The four sides and a full turn of radius 10.
        assert!((outside.length() - (400.0 + std::f64::consts::TAU * 10.0)).abs() < 0.05, "{}", outside.length());
        let inside = parallel(&square(), -10.0).unwrap();
        assert!((inside.length() - 320.0).abs() < 0.2, "{}", inside.length());
        let b = inside.bounds().unwrap();
        assert!((b.x0 - 10.0).abs() < 0.05 && (b.y1 - 90.0).abs() < 0.05, "{b:?}");
        assert_eq!(inside.anchor_count(), 4);
    }

    /// Two boxes joined by a neck too narrow for the curve: it goes round inside the larger one, wherever
    /// the contour starts.
    #[test]
    fn a_neck_without_room_is_not_crossed() {
        let corners = [
            (0.0, 0.0),
            (100.0, 0.0),
            (100.0, 45.0),
            (150.0, 45.0),
            (150.0, 0.0),
            (270.0, 0.0),
            (270.0, 100.0),
            (150.0, 100.0),
            (150.0, 55.0),
            (100.0, 55.0),
            (100.0, 100.0),
            (0.0, 100.0),
        ];
        for first in [0, 5] {
            let points: Vec<Point> = corners.iter().cycle().skip(first).take(corners.len()).map(|c| Point::from(*c)).collect();
            let contour = SubPath::polyline(&points, true);
            let path = parallel(&contour, -20.0).unwrap();
            assert!(path.is_closed(), "{first}");
            let b = path.bounds().unwrap();
            assert!(b.x0 > 165.0 && (b.x1 - 250.0).abs() < 0.1 && (b.y0 - 20.0).abs() < 0.1, "{first}: {b:?}");
            let (arc, source) = (ArcPath::new(&path), PathData::single(contour));
            for i in 0..100 {
                let p = arc.at(arc.len() * f64::from(i) / 100.0).0;
                assert!(source.nearest(p).unwrap().4 > 19.8, "{first}: {p:?}");
            }
        }
    }

    #[test]
    fn a_long_straight_offset_stops_at_thin_obstructions() {
        let start = [Point::ZERO, Point::new(6400.0, 0.0), Point::new(6400.0, -40.0)];
        let line = SubPath::polyline(&start, false);
        assert!(parallel(&line, 10.0).is_ok());
        let line = SubPath::polyline(&[start[0], start[1], start[2], Point::new(150.0, -40.0), Point::new(150.0, -10.0)], false);
        let curve = SubPath::new(
            start
                .into_iter()
                .map(Anchor::corner)
                .chain([
                    Anchor::with_handles(Point::new(160.0, -40.0), Point::new(160.0, -40.0), Point::new(155.0, 0.0)),
                    Anchor::with_handles(Point::new(140.0, -40.0), Point::new(145.0, 0.0), Point::new(140.0, -40.0)),
                ])
                .collect(),
            false,
        );
        for contour in [line, curve] {
            let obstruction = Point::new(150.0, -10.0);
            let path = parallel(&contour, 10.0).unwrap();
            let (.., distance) = path.nearest(obstruction).unwrap();
            assert!(distance > 9.9, "offset passes within {distance} points of the obstruction");
        }
    }

    #[test]
    fn a_distance_without_room_is_refused() {
        assert_eq!(parallel(&circle(100.0), -150.0), Err(Refused::NoRoom));
        assert_eq!(parallel(&square(), -60.0), Err(Refused::NoRoom));
        assert_eq!(parallel(&SubPath::polyline(&[Point::ZERO, Point::ZERO], false), 0.0), Err(Refused::NoRoom));
        assert_eq!(parallel(&circle(100.0), f64::NAN), Err(Refused::NoRoom));
        let long: Vec<Point> = (0..=MAX_SEGMENTS + 1).map(|i| Point::new(i as f64, 0.0)).collect();
        assert_eq!(parallel(&SubPath::polyline(&long, false), 5.0), Err(Refused::TooComplex));
    }

    #[test]
    fn the_work_of_a_parallel_curve_has_a_limit() {
        let ring: Vec<Point> = (0..1000).map(|i| Point::ZERO + Vec2::from_angle(f64::from(i) * std::f64::consts::TAU / 1000.0) * 500.0).collect();
        let ring = SubPath::polyline(&ring, true);
        let segments: Vec<(CubicBez, bool)> = (0..ring.segment_count()).map(|i| (ring.segment(i), true)).collect();
        assert!(trimmed(&segments, true, 20.0, MAX_WORK).is_ok_and(|pieces| pieces.len() >= 1000));
        assert!(matches!(trimmed(&segments, true, 20.0, 1000), Err(Refused::TooComplex)));
    }

    #[test]
    fn a_point_has_a_side_and_a_distance() {
        let at = |c: &SubPath, x: f64, y: f64| offset_at(c, Point::new(x, y)).unwrap().left;
        assert!((at(&circle(100.0), 0.0, -130.0) - 30.0).abs() < 1e-3);
        assert!((at(&circle(100.0), 60.0, 0.0) + 40.0).abs() < 1e-3);
        // Diagonally off a corner, outside and inside.
        assert!((at(&square(), -30.0, -40.0) - 50.0).abs() < 1e-6);
        assert!((at(&square(), 5.0, 8.0) + 5.0).abs() < 1e-6);
        // Past the end of an open line: the distance across its direction.
        let line = SubPath::polyline(&[Point::ZERO, Point::new(100.0, 0.0)], false);
        assert!((at(&line, 140.0, -7.0) - 7.0).abs() < 1e-9);
    }

    #[test]
    fn text_follows_its_path_and_keeps_its_brackets() {
        let mut t = text_on(&path_node(1, circle(100.0)), record(20.0));
        assert!(!t.follow_fitted_path(&path_node(1, circle(100.0))), "nothing changed");
        assert!(t.follow_fitted_path(&path_node(1, circle(150.0))));
        // The curve 20 pt outside is a full turn of 20 pt longer than the circle, whose four Bézier
        // segments are 0.13 pt longer than a true circle of 150 pt.
        let around = ArcPath::new(&PathData::single(circle(150.0))).len() + std::f64::consts::TAU * 20.0;
        let length = t.type_path().unwrap().length();
        assert!((length - around).abs() < 0.1, "{length}, not {around}");
        assert!(matches!(t.kind, TextKind::OnPath { start, end: None, .. } if start == 0.25));
        // A path too small for the distance: on the path itself until there is room again.
        let mut inside = text_on(&path_node(1, circle(100.0)), record(-50.0));
        assert!(inside.follow_fitted_path(&path_node(1, circle(30.0))));
        assert!((inside.type_path().unwrap().length() - std::f64::consts::TAU * 30.0).abs() < 0.1);
        assert!(inside.follow_fitted_path(&path_node(1, circle(80.0))));
        assert!((inside.type_path().unwrap().length() - std::f64::consts::TAU * 30.0).abs() < 0.1);
        assert_eq!(inside.fitted.as_deref(), Some(&record(-50.0)));
    }

    #[test]
    fn opening_the_path_keeps_the_longer_piece_of_a_wrapped_span() {
        let closed = path_node(1, square());
        let mut open = square();
        open.closed = false;
        let open = path_node(1, open);
        for (start, end, expected) in [
            (0.5, Some(0.25), (0.5, 1.0)),
            (0.875, Some(0.25), (0.0, 0.25)),
            (0.75, Some(0.25), (0.75, 1.0)),
            (0.75, Some(0.0), (0.75, 1.0)),
            (0.875, None, (0.0, 0.875)),
            (0.25, None, (0.25, 1.0)),
            (0.875, Some(0.875), (0.0, 0.875)),
            (0.25, Some(0.75), (0.25, 0.75)),
        ] {
            let mut t = text_on(&closed, record(0.0));
            t.kind = TextKind::OnPath { path: t.type_path().unwrap(), start, end };
            assert!(t.follow_fitted_path(&open));
            assert_eq!(t.kind.path_span(), Some(expected), "{start} {end:?}");
        }
    }

    #[test]
    fn closing_the_path_keeps_the_end_of_the_span() {
        let closed = path_node(1, square());
        let mut open = square();
        open.closed = false;
        let open = path_node(1, open);
        for (start, end, expected) in
            [(0.25, None, (0.25, 1.0)), (0.0, None, (0.0, 1.0)), (0.25, Some(0.75), (0.25, 0.75)), (0.25, Some(1.0), (0.25, 1.0))]
        {
            let mut t = text_on(&open, record(0.0));
            t.kind = TextKind::OnPath { path: t.type_path().unwrap(), start, end };
            assert!(t.follow_fitted_path(&closed));
            assert_eq!(t.kind.path_span(), Some(expected), "{start} {end:?}");
            assert!(t.follow_fitted_path(&open));
            assert_eq!(t.kind.path_span(), Some(expected), "open again: {start} {end:?}");
        }
    }

    #[test]
    fn text_follows_the_contour_when_the_offset_is_too_complex() {
        let record = record(20.0);
        let original = path_node(1, circle(100.0));
        let mut t = text_on(&original, record);
        for count in [MAX_SEGMENTS, MAX_SEGMENTS + 1] {
            // The overlapping diagonal segments also fill each other's search boxes.
            let points: Vec<_> = (0..=count).map(|i| if i % 2 == 0 { Point::ZERO } else { Point::new(500.0, 500.0) }).collect();
            let contour = SubPath::polyline(&points, false);
            let source = path_node(1, contour.clone());
            assert_eq!(record.type_path(&source, t.xf), Err(Refused::TooComplex));
            assert!(t.follow_fitted_path(&source));
            assert_eq!(t.type_path(), Some(PathData::single(contour)));
            assert_eq!(t.fitted.as_deref(), Some(&record));
        }
        assert!(t.follow_fitted_path(&original));
        assert_eq!(t.type_path(), Some(record.type_path(&original, t.xf).unwrap()));
    }

    #[test]
    fn another_distance_keeps_the_brackets_beside_where_they_were() {
        let source = path_node(1, square());
        let mut t = text_on(&source, record(0.0));
        // A quarter of the way round: the top right corner. The end is in the middle of the right side.
        if let TextKind::OnPath { end, .. } = &mut t.kind {
            *end = Some(0.375);
        }
        t.set_fitted_distance(&source, 10.0).unwrap();
        let path = t.type_path().unwrap();
        let (start, end) = t.kind.path_span().unwrap();
        let arc = ArcPath::new(&path);
        assert!((path.length() - (400.0 + std::f64::consts::TAU * 10.0)).abs() < 0.05);
        assert!(arc.at(end * arc.len()).0.distance(Point::new(110.0, 50.0)) < 0.01);
        assert!((arc.at(start * arc.len()).0.distance(Point::new(100.0, 0.0)) - 10.0).abs() < 0.01);
        // No room 60 pt inside: the text stays as it was.
        let before = t.clone();
        assert_eq!(t.set_fitted_distance(&source, -60.0), Err(Refused::NoRoom));
        assert_eq!(t, before);
        let outlines = [square(), circle(5.0)];
        assert_eq!(nearest_contour(&outlines, Point::new(4.0, 6.0)), Some(1));
        assert_eq!(nearest_contour(&outlines, Point::new(90.0, 60.0)), Some(0));
        assert_eq!(nearest_contour(&[], Point::ZERO), None);
    }

    /// A transform of the path and the text together, and a flip, leave the text where they put it.
    #[test]
    fn a_transform_and_a_flip_keep_the_text_at_its_distance() {
        let maps = [Affine::scale(2.0) * Affine::rotate(0.5), Affine::FLIP_X, Affine::translate((30.0, -4.0))];
        for a in maps {
            let mut source = path_node(1, circle(100.0));
            let mut t = text_on(&source, record(20.0));
            t.transform(a);
            if let NodeKind::Path { path, .. } = &mut source.kind {
                path.transform(a);
            }
            let drawn = t.type_path().unwrap();
            t.follow_fitted_path(&source);
            let after = t.type_path().unwrap();
            assert!((drawn.length() - after.length()).abs() < 0.05, "{a:?}: {} {}", drawn.length(), after.length());
            let (b, c) = (drawn.bounds().unwrap(), after.bounds().unwrap());
            assert!((b.x0 - c.x0).abs() < 0.05 && (b.y1 - c.y1).abs() < 0.05, "{a:?}: {b:?} {c:?}");
        }
        let source = path_node(1, circle(100.0));
        let mut t = text_on(&source, record(20.0));
        assert!(t.flip_on_path());
        assert_eq!(t.fitted.as_deref(), Some(&FittedPath { distance: -20.0, reversed: true, ..record(0.0) }));
        let flipped = t.type_path().unwrap();
        t.follow_fitted_path(&source);
        assert!((t.type_path().unwrap().length() - flipped.length()).abs() < 1e-6);
        let first = |p: &PathData| p.subpaths[0].anchors[0].p;
        assert!(first(&t.type_path().unwrap()).distance(first(&flipped)) < 1e-6);
    }

    /// A copy of the group follows its own copy of the path, and a copy of the text alone follows
    /// none.
    #[test]
    fn copies_follow_the_copy_of_their_path() {
        let mut d = crate::Document::new(200.0, 200.0);
        let source = path_node(901, circle(50.0));
        let text = Node::new(NodeId(902), NodeKind::Text(Box::new(text_on(&source, FittedPath { path: NodeId(901), ..record(5.0) }))));
        let group = Node::new(NodeId(900), NodeKind::Group { children: vec![Arc::new(source), Arc::new(text.clone())], clip: false });
        let copy = d.reid(&group);
        let children = copy.children().unwrap();
        assert_ne!(children[0].id, NodeId(901));
        assert_eq!(fitted(&children[1]).unwrap().1.path, children[0].id);
        assert!(fitted(&d.reid(&text)).is_none());
        // Renumbered in place.
        let mut kept = vec![Arc::clone(&children[0]), Arc::clone(&children[1])];
        rename(&mut kept, &HashMap::from([(children[0].id, NodeId(77))]));
        assert_eq!(fitted(&kept[1]).unwrap().1.path, NodeId(77));
    }

    #[test]
    fn a_compound_path_lists_the_contours_of_its_parts() {
        let part = |id: u64, r: f64| Arc::new(path_node(id, circle(r)));
        let kind = NodeKind::Compound { children: vec![part(2, 50.0), part(3, 20.0)], rule: Default::default() };
        let compound = Node::new(NodeId(1), kind);
        assert_eq!(contours(&compound), vec![circle(50.0), circle(20.0)]);
        let path = FittedPath { contour: 1, ..record(5.0) }.type_path(&compound, Affine::IDENTITY).unwrap();
        assert!((path.length() - std::f64::consts::TAU * 25.0).abs() < 0.05);
        assert_eq!(FittedPath { contour: 2, ..record(5.0) }.type_path(&compound, Affine::IDENTITY), Err(Refused::NoRoom));
    }

    #[test]
    fn a_contour_is_found_again_after_others_go() {
        let part = |id: u64, r: f64| Arc::new(path_node(id, circle(r)));
        let compound = |children: Vec<Arc<Node>>| Node::new(NodeId(1), NodeKind::Compound { children, rule: Default::default() });
        let three = compound(vec![part(2, 50.0), part(3, 20.0), part(4, 5.0)]);
        // The first part goes, and the part itself changes.
        assert_eq!(contour_after(1, &three, &compound(vec![part(3, 25.0), part(4, 5.0)])), Some(0));
        assert_eq!(contour_after(1, &three, &compound(vec![part(2, 50.0), part(4, 5.0)])), None);
        assert_eq!(contour_after(3, &three, &three), None);
        // The subpaths of one path.
        let path = |radii: &[f64]| {
            let subpaths = radii.iter().map(|r| circle(*r)).collect();
            Node::path(NodeId(1), PathData::new(subpaths), Appearance::default())
        };
        assert_eq!(contour_after(1, &path(&[9.0, 8.0, 7.0]), &path(&[8.0, 7.0])), Some(0));
        assert_eq!(contour_after(1, &path(&[9.0, 8.0, 7.0]), &path(&[9.0, 7.0])), None);
        assert_eq!(contour_after(1, &path(&[9.0, 8.0]), &path(&[9.0, 6.0])), Some(1));
        assert_eq!(contour_after(1, &path(&[9.0, 8.0, 7.0]), &path(&[5.0, 4.0, 8.0])), Some(2));
        assert_eq!(contour_after(1, &path(&[9.0, 8.0, 7.0]), &path(&[8.0, 8.0])), Some(1));
    }
}
