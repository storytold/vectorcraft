//! The outline a Blob Brush or Eraser drag shows while it is dragged: the boundary of the area its
//! tip covers, built a bounded amount at a time.
//!
//! The drag is cut into pieces of up to [`PIECE_SEGMENTS`] segments (one segment each when the
//! tip varies along the drag). A call outlines again, in the space where the tip is round, only the
//! pieces it added segments to. A piece's outline then loses the parts that lie inside the area
//! of another piece, found through a grid of squares that lists the segments near each square, so
//! the pieces show as one outline. When the tip's angle or roundness varies, each segment has its
//! own space where its tip is round, and the grid is on the page. An Eraser segment takes the tip
//! halfway along it. A Blob Brush segment along which the tip changes is outlined in parts
//! ([`Part`]), each the convex hull of the tips at its two ends, and the lines of one part inside
//! another are left out too. One call takes at most
//! [`POINTS_PER_CALL`] new points and does at most [`WORK_PER_CALL`] units of work, plus the one
//! step it was in; what is left waits for the next call ([`AreaPreview::pending`]). Until then a
//! piece shows the outline it last finished, and the points not yet taken show as a thin line. The
//! settled pieces show as paths of up to [`BLOCK_PIECES`] pieces each, and a call joins again only
//! the paths whose pieces changed, at most [`JOIN_PIECES_PER_CALL`] pieces' worth. The grid holds
//! at most [`LISTINGS`] listings.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use craft_geom::{Affine, BezPath, Line, ParamCurve, PathData, PathEl, PathSeg, Point, SubPath, Vec2};
use craft_pathops as po;
use craft_pathops::{Cap, Join};
use vectorcraft_brush::Variation;

use super::super::{MIN_BRUSH_SIZE, blob_tip, eraser_tip, pressure_size};

/// The most segments of a drag that one piece of its outline holds, when the tip does not vary
/// along the drag (a piece then holds one segment).
pub(super) const PIECE_SEGMENTS: usize = 32;
/// The most points of a drag one call takes.
pub(super) const POINTS_PER_CALL: usize = 256;
/// The most work one call does: one unit for each square of the grid a segment is listed in, and
/// for each segment of the drag, or part of one, a piece of an outline is checked against, and
/// [`PART_WORK`] for each part a segment is outlined in. A call stops before the next point or the
/// next segment of an outline once it has done this much.
pub(super) const WORK_PER_CALL: usize = 200_000;
/// The most segments one square of the grid lists. A segment past them is not listed there, and
/// the outlines inside its area there still show.
const SQUARE_SEGMENTS: usize = 128;
/// The most points, half a square apart, at which a segment of the drag is listed in the squares
/// around them. A longer segment is kept in a short list of its own ([`WIDE_SEGMENTS`]).
pub(super) const SEGMENT_SAMPLES: usize = 32;
/// The most listings all squares of the grid hold together: past them a segment is listed in no
/// square, and the outlines inside its area still show.
pub(super) const LISTINGS: usize = 4_000_000;
/// The most squares, along a side of an outline, whose segments the side is checked against; a
/// longer side is checked against the squares at its ends.
const SIDE_SQUARES: usize = 128;
/// The most pieces one joined path of the outline holds.
pub(super) const BLOCK_PIECES: usize = 64;
/// The most pieces one call joins into those paths; the others show the path last joined.
pub(super) const JOIN_PIECES_PER_CALL: usize = 2048;
/// The most segments the list of long segments holds; the outlines inside the area of a long
/// segment past them still show.
const WIDE_SEGMENTS: usize = 256;
/// The most points along a long segment at which the pieces near it are looked for.
const WIDE_SAMPLES: usize = 128;
/// The most points the thin line over the points not yet taken has.
const GUIDE_POINTS: usize = 256;
/// The most pieces a curve of an outline is checked in, each at its middle.
const CURVE_PIECES: usize = 32;
/// How far inside another piece's area, as a share of its radius, a piece of an outline must be
/// to be left out: an outline along the edge of another area still shows.
const INSIDE: f64 = 5e-3;
/// How far the tip's reach changes along a Blob Brush segment, as a share of its widest there, for the
/// segment to be outlined in parts ([`Part`]) and not with the tip halfway along it.
const PART_CHANGE: f64 = 1e-6;
/// The most a tip turns along one part of a segment, in degrees.
const PART_TURN: f64 = 30.0;
/// The most parts between two jumps of the tip before they are halved: a tip turns at most once round
/// along a segment.
const PARTS: usize = 12;
/// How far the tip halfway along a part may be from the hull of the tips at its ends, as a share of
/// the tip's widest radius along the segment, before the part is halved.
const BULGE: f64 = 0.06;
/// The most halvings between two jumps of the tip.
const HALVINGS: usize = 24;
/// How far from a jump of the tip along a segment, as a share of it, the tips beside it are read.
const BESIDE: f64 = 1e-9;
/// The work each part of a segment outlined in parts counts as ([`WORK_PER_CALL`]).
const PART_WORK: usize = 256;
/// How many directions, evenly round the circle, a tip's reach is compared in.
const REACHES: usize = 24;
/// How many points the outline of a tip at the end of a part has. A side of a part's outline between
/// two neighboring ones, at most a tenth of the tip's radius long, is checked at its middle.
const TIP_POINTS: usize = 64;
/// The least radius a tip that varies along the drag is outlined at when it does not change along a
/// segment. An outline is fitted to within 0.01 pt whatever its size, over 1% of a 1 pt tip's radius.
const OUTLINED_RADIUS: f64 = 4.0;

/// What the outline depends on besides the drag's points: a change starts it again.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct AreaKey {
    /// The Blob Brush's tip (else the Eraser's).
    pub blob: bool,
    pub size: f64,
    pub variation: f64,
    pub angle: f64,
    pub roundness: f64,
    /// Each segment takes its own tips from the pen's readings at its ends ([`AreaPreview::step`]):
    /// its own size, and with `shaped` its own angle and roundness.
    pub varies: bool,
    /// Each segment's tips have their own angle and roundness.
    pub shaped: bool,
    /// The tips at the points take the pen's pressure there: once the pen presses less than fully,
    /// a point pressed fully takes the tip of full pressure instead of that of a stroke without
    /// pressure.
    pub pressed: bool,
    /// The bearing the tips take at the points before the pen first leaned, when a tip follows the
    /// bearing: the first lean gives it to the points already outlined.
    pub first_bearing: Option<f64>,
    /// The modes and Variations of the angle, roundness and size that the tips at the points follow.
    pub modes: [Variation; 3],
    pub variations: [f64; 3],
}

/// A tip's angle in degrees, roundness in percent and size in points.
pub(super) type Tip = [f64; 3];

/// How far `tip`, a Blob Brush's, reaches from its middle in direction `to`.
fn reach_of([angle, roundness, size]: Tip, to: Vec2) -> f64 {
    let [a, b, c, d, ..] = blob_tip(angle, roundness).as_coeffs();
    size.max(MIN_BRUSH_SIZE) / 2.0 * (a * to.x + b * to.y).hypot(c * to.x + d * to.y)
}

/// A Blob Brush's tip `t` of the way along a segment, from 0 to 1.
#[derive(Clone, Copy)]
struct Station {
    t: f64,
    tip: Tip,
    /// Where it is from the segment's start, on the page.
    at: Vec2,
    /// How far it reaches from the segment's start in each of [`REACHES`] directions.
    reach: [f64; REACHES],
}

impl Station {
    /// The tip `t` of the way along a segment that goes by `step` and has the tips `tip`.
    fn new(tip: &dyn Fn(f64) -> Tip, step: Vec2, t: f64) -> Self {
        let (at, tip) = (step * t, tip(t));
        let reach = std::array::from_fn(|k| {
            let to = Vec2::from_angle(std::f64::consts::TAU * k as f64 / REACHES as f64);
            at.dot(to) + reach_of(tip, to)
        });
        Self { t, tip, at, reach }
    }
}

/// How far `mid` is from the nearest of the tips blended between `from` and `to`, all of which their
/// hull covers. A flat tip that turns is thinner than the blend across its short axis, and what the
/// hull adds there counts as far as the tip does not cross it on its way from `from` to `to`.
fn off_blend(from: &Station, to: &Station, mid: &Station) -> f64 {
    let rows = || from.reach.iter().zip(&to.reach).zip(&mid.reach).map(|((a, b), m)| (b - a, m - a));
    let (dot, len2) = rows().fold((0.0, 0.0), |(dot, len2), (ab, am)| (dot + ab * am, len2 + ab * ab));
    let along = if len2 > 1e-18 { (dot / len2).clamp(0.0, 1.0) } else { 0.0 };
    let (sin, cos) = mid.tip[0].to_radians().sin_cos();
    let across = [Vec2::new(sin, cos), Vec2::new(-sin, -cos)].map(|d| {
        let [a, b, m] = [from, to, mid].map(|s| (s.at.dot(d), reach_of(s.tip, d)));
        let blend = (a.0 + a.1) + (b.0 + b.1 - a.0 - a.1) * along;
        blend - (a.0.max(b.0).max(m.0) + m.1)
    });
    rows().map(|(ab, am)| (am - ab * along).abs()).chain(across).fold(0.0, f64::max)
}

/// Push to `out` the tips after `from` up to and including `to`, along a segment with the tips
/// `station(t)`: the stretch between them is halved while the tip halfway along it is more than
/// `most` off their blend and `halvings` are left.
fn halve(station: &dyn Fn(f64) -> Station, from: &Station, to: &Station, most: f64, halvings: &mut usize, out: &mut Vec<Station>) {
    if *halvings > 0 {
        let mid = station((from.t + to.t) / 2.0);
        if off_blend(from, to, &mid) > most {
            *halvings -= 1;
            halve(station, from, &mid, most, halvings, out);
            halve(station, &mid, to, most, halvings, out);
            return;
        }
    }
    out.push(*to);
}

/// The tips along the drag's steps.
pub(super) struct StepTips<'a> {
    /// The tip along the step after point `j`, from 0 at its start to 1 at its end.
    pub at: &'a dyn Fn(usize, f64) -> Tip,
    /// Where along that step a value jumps from one end of its range to the other.
    pub jumps: &'a dyn Fn(usize) -> [Option<f64>; 2],
}

/// The tips one segment takes.
#[derive(Clone, PartialEq, Debug)]
struct SegmentTips {
    /// The tip halfway along it, which the whole of it has when it is not outlined in parts.
    middle: Tip,
    /// Its parts, when the tip changes along it: where each starts and ends along the segment, with
    /// the tips there.
    parts: Vec<[(f64, Tip); 2]>,
}

/// The parts of a Blob Brush segment that goes by `step` on the page and along which the tip is
/// `tip(t)`, `t` from 0 at its start to 1 at its end, and jumps at `jumps`: none where the tip does
/// not change, else as many between two jumps as keep the tip from turning more than [`PART_TURN`]
/// along one and the hulls near the tips ([`BULGE`]), as `path.blob` cuts a stroke more finely.
fn segment_parts(tip: &dyn Fn(f64) -> Tip, step: Vec2, jumps: [Option<f64>; 2]) -> Vec<[(f64, Tip); 2]> {
    let station = |t: f64| Station::new(tip, step, t);
    let jumps: Vec<f64> = jumps.into_iter().flatten().collect();
    let mut cuts: Vec<f64> = jumps.iter().copied().filter(|t| *t > BESIDE && *t < 1.0 - BESIDE).chain([0.0, 1.0]).collect();
    cuts.sort_by(f64::total_cmp);
    // A jump at an end of the segment leaves the tip there on its own.
    let alone = [0.0, 1.0].map(|end| jumps.iter().any(|t| (t - end).abs() <= BESIDE).then(|| [(end, tip(end)); 2]));
    let mut parts = vec![];
    // A jump changes the tip.
    let mut changes = !jumps.is_empty();
    for w in cuts.windows(2) {
        let from = if w[0] > 0.0 || alone[0].is_some() { w[0] + BESIDE } else { 0.0 };
        let to = if w[1] < 1.0 || alone[1].is_some() { w[1] - BESIDE } else { 1.0 };
        if to <= from {
            continue;
        }
        let at = |k: usize, n: usize| from + (to - from) * k as f64 / n as f64;
        // Quarters: a tip turned half a turn or more can end as it started.
        let quarters: [Tip; 5] = std::array::from_fn(|k| tip(at(k, 4)));
        let widest = quarters.iter().map(|q| q[2].max(MIN_BRUSH_SIZE) / 2.0).fold(0.0, f64::max);
        changes |= (0..REACHES / 2).any(|k| {
            let to = Vec2::from_angle(std::f64::consts::TAU * k as f64 / REACHES as f64);
            quarters.iter().any(|q| (reach_of(*q, to) - reach_of(quarters[0], to)).abs() > PART_CHANGE * widest)
        });
        // A round tip turned is the same tip.
        let turn: f64 = if quarters.iter().any(|q| q[1] < 100.0) {
            quarters.windows(2).map(|q| craft_geom::normalize_deg(q[1][0] - q[0][0]).abs()).sum()
        } else {
            0.0
        };
        let n = ((turn / PART_TURN).ceil() as usize).clamp(1, PARTS);
        let mut last = station(from);
        let mut kept = vec![last];
        let mut halvings = HALVINGS;
        for k in 1..=n {
            let next = station(at(k, n));
            halve(&station, &last, &next, BULGE * widest, &mut halvings, &mut kept);
            last = next;
        }
        parts.extend(kept.windows(2).map(|w| [(w[0].t, w[0].tip), (w[1].t, w[1].tip)]));
    }
    parts.extend(alone.into_iter().flatten());
    if changes { parts } else { vec![] }
}

/// A stretch of a segment along which the tip changes: its area is the convex hull of the tips at its
/// ends.
struct Part {
    /// The tips at its ends: where each is, and the map from the circle of radius 1 to it, in the
    /// grid's space.
    ends: [(Point, Affine); 2],
    /// The hull with both tips less the edge ([`INSIDE`]), its points in order round it: a line
    /// inside it does not show.
    inner: Vec<Point>,
}

impl Part {
    fn new(ends: [(Point, Affine); 2]) -> Self {
        Self { ends, inner: hull(ends, 1.0 - INSIDE).into_iter().map(|c| c.at).collect() }
    }
    /// Does `q` lie inside its area by more than the edge?
    fn holds(&self, q: Point) -> bool {
        let [first, rest @ ..] = &self.inner[..] else { return false };
        // The points round the hull in order of the way they are seen from the first one.
        let i = rest.partition_point(|p| (*p - *first).cross(q - *first) > 0.0);
        i > 0 && rest.get(i).is_some_and(|next| (*next - rest[i - 1]).cross(q - rest[i - 1]) > 0.0)
    }
    /// The stretch of `line`, as from and to along it, that lies inside its area by more than the
    /// edge; `None` when no point of the line does.
    fn span(&self, line: Line) -> Option<(f64, f64)> {
        let along = line.p1 - line.p0;
        let (mut lo, mut hi) = (f64::NEG_INFINITY, f64::INFINITY);
        for (a, b) in self.inner.iter().zip(self.inner.iter().cycle().skip(1)) {
            let (at, rate) = ((*b - *a).cross(line.p0 - *a), (*b - *a).cross(along));
            if rate > 0.0 {
                lo = lo.max(-at / rate);
            } else if rate < 0.0 {
                hi = hi.min(-at / rate);
            } else if at <= 0.0 {
                return None;
            }
        }
        (lo < hi && lo.is_finite() && hi.is_finite()).then_some((lo, hi))
    }
}

/// A corner of a [`hull`].
#[derive(Clone, Copy)]
struct Corner {
    at: Point,
    /// Which of the two tips it is on, and which of the [`TIP_POINTS`] points round that tip it is.
    tip: usize,
    k: usize,
}

impl Corner {
    /// Is the side from here to `next` round one tip, not a straight one that joins two tips?
    fn round_to(self, next: Self) -> bool {
        self.tip == next.tip && matches!(self.k.abs_diff(next.k), 1 | LAST_TIP_POINT)
    }
}

/// The last of the points round a tip, next to the first.
const LAST_TIP_POINT: usize = TIP_POINTS - 1;

/// The convex hull of the tips `ends` ([`Part::ends`]) at `scale` of their size: its corners in order
/// round it, each seen counter-clockwise from the one before where y goes up.
fn hull(ends: [(Point, Affine); 2], scale: f64) -> Vec<Corner> {
    let round = |k: usize| Vec2::from_angle(std::f64::consts::TAU * k as f64 / TIP_POINTS as f64) * scale;
    let corners = ends
        .iter()
        .enumerate()
        .flat_map(|(tip, &(middle, map))| (0..TIP_POINTS).map(move |k| Corner { at: middle + (map * round(k).to_point()).to_vec2(), tip, k }));
    let mut pts: Vec<Corner> = corners.collect();
    pts.sort_by(|a, b| a.at.x.total_cmp(&b.at.x).then(a.at.y.total_cmp(&b.at.y)));
    pts.dedup_by(|a, b| a.at == b.at);
    // The two sides of the hull, from the first point to the last and back.
    let side = |pts: &mut dyn Iterator<Item = Corner>| {
        let mut out: Vec<Corner> = vec![];
        for p in pts {
            while let [.., a, b] = out[..]
                && (b.at - a.at).cross(p.at - a.at) <= 0.0
            {
                out.pop();
            }
            out.push(p);
        }
        out.pop();
        out
    };
    let mut out = side(&mut pts.iter().copied());
    out.extend(side(&mut pts.iter().rev().copied()));
    out
}

/// A segment of an outline.
#[derive(Clone, Copy)]
struct Side {
    seg: PathSeg,
    /// It starts a contour.
    starts: bool,
    /// It ends a closed contour.
    closes: bool,
    /// The part of the piece's one segment whose outline it is on, for a segment in parts.
    part: usize,
    /// It is one of the short sides round a tip of that part ([`Corner::round_to`]).
    round: bool,
}

/// The work of the last call.
#[derive(Clone, Copy, Default, Debug)]
pub(super) struct AreaWork {
    /// Points taken.
    pub points: usize,
    /// Points of the drag outlined.
    pub outlined: usize,
    /// Units of work ([`WORK_PER_CALL`]).
    pub work: usize,
    /// Pieces joined into the paths shown ([`JOIN_PIECES_PER_CALL`]).
    pub joined: usize,
}

/// The paths of the outline to show ([`AreaPreview::paths`]).
pub(super) struct AreaPaths {
    /// The settled pieces' outlines, joined [`BLOCK_PIECES`] at a time: a block that did not change
    /// is the same shared path as in the call before.
    pub settled: Vec<Arc<BezPath>>,
    /// The growing last piece's outline and the thin line over the points not taken yet, drawn
    /// over the settled ones.
    pub live: Vec<BezPath>,
}

/// The joined outline of up to [`BLOCK_PIECES`] settled pieces.
#[derive(Default)]
struct Block {
    /// Shared with the paths [`AreaPreview::paths`] returned: a new one only when the block is
    /// joined again.
    path: Arc<BezPath>,
    /// A piece in it changed since `path` was joined.
    stale: bool,
}

/// A piece of the drag: segments `from..to` (segment `j` joins points `j` and `j + 1`).
struct Piece {
    from: usize,
    to: usize,
    /// Its outline in the grid's space, segment by segment, each part's after the one before.
    outline: Vec<Side>,
    /// The part of its outline that shows, on the page.
    shown: BezPath,
}

/// A piece whose outline is being checked, up to segment `at` of it.
struct Check {
    piece: usize,
    at: usize,
    out: BezPath,
    pen: Option<Point>,
    /// Every segment of the current contour shows whole.
    whole: bool,
}

pub(super) struct AreaPreview {
    key: AreaKey,
    first: Point,
    /// The map from the page to the grid's space: where the tip is round, or the page itself when
    /// each segment's tip has its own angle and roundness.
    squash: Affine,
    stretch: Affine,
    /// The side of the grid's squares, in the grid's space.
    side: f64,
    /// The points taken, in the grid's space.
    sq: Vec<Point>,
    /// The last point taken, on the page.
    last: Point,
    /// The tips of the last segment taken, when the tip varies along the drag (empty otherwise).
    last_tips: Option<SegmentTips>,
    /// The tip's radius along each segment, where its tip is round, the largest at the ends of its
    /// parts. It is also as far as the segment's area reaches from the segment in the grid's space.
    radius: Vec<f64>,
    /// The map from the grid's space to the space where the tip halfway along each segment is round,
    /// when each segment's tip has its own angle and roundness (empty otherwise: the grid's space).
    to_round: Vec<Affine>,
    /// The parts of each segment, when the tip varies along the drag; none for a segment with one
    /// tip.
    parts: Vec<Vec<Part>>,
    pieces: Vec<Piece>,
    squares: HashMap<(i64, i64), Vec<u32>>,
    /// How many listings the squares hold ([`LISTINGS`]).
    listed: usize,
    wide: Vec<usize>,
    /// The pieces whose outline is to be checked again.
    dirty: BTreeSet<usize>,
    check: Option<Check>,
    /// The outlines that show of every piece but a growing last one, joined [`BLOCK_PIECES`] at a
    /// time.
    blocks: Vec<Block>,
    pub work: AreaWork,
}

impl AreaPreview {
    /// The outline of a drag that starts at `first`.
    pub(super) fn new(key: AreaKey, first: Point) -> Self {
        let stretch = match key {
            AreaKey { shaped: true, .. } => Affine::IDENTITY,
            AreaKey { blob: true, .. } => blob_tip(key.angle, key.roundness),
            _ => eraser_tip(key.angle, key.roundness),
        };
        let widest = if key.varies { pressure_size(key.size, key.variation, 1.0) } else { key.size };
        Self {
            key,
            first,
            squash: stretch.inverse(),
            stretch,
            side: widest.max(MIN_BRUSH_SIZE),
            sq: vec![],
            last: first,
            last_tips: None,
            radius: vec![],
            to_round: vec![],
            parts: vec![],
            pieces: vec![],
            squares: HashMap::new(),
            listed: 0,
            wide: vec![],
            dirty: BTreeSet::new(),
            check: None,
            blocks: vec![],
            work: AreaWork::default(),
        }
    }

    /// Is this the outline of the drag `pts` with `key`: the same start, and the points it took
    /// still the drag's?
    pub(super) fn fits(&self, key: AreaKey, pts: &[Point]) -> bool {
        self.key == key
            && pts.first() == Some(&self.first)
            && self.sq.len() <= pts.len()
            && self.sq.len().checked_sub(1).and_then(|i| pts.get(i)) == Some(&self.last)
    }

    /// Is part of the drag `pts` not shown yet as it should be?
    pub(super) fn pending(&self, pts: &[Point]) -> bool {
        self.sq.len() < pts.len() || !self.dirty.is_empty() || self.check.is_some() || self.blocks.iter().any(|b| b.stale)
    }

    /// How many listings the grid's squares hold.
    #[cfg(test)]
    pub(super) fn listed(&self) -> usize {
        self.listed
    }

    /// Mark the joined path that holds settled piece `k` to be joined again.
    fn mark(&mut self, k: usize) {
        let b = k / BLOCK_PIECES;
        if self.blocks.len() <= b {
            self.blocks.resize_with(b + 1, Block::default);
        }
        self.blocks[b].stale = true;
    }

    /// Take the points of the drag `pts` added since the last call and check outlines, within this
    /// call's limits. When the tip varies along the drag, each segment takes [`Self::tips_of`] it from
    /// `tips`. A last segment whose tips changed since it was taken (a pen turned or tilted in place
    /// at its end) takes the new ones, also where the tip at its end stays the same (a size held at
    /// its least).
    pub(super) fn step(&mut self, pts: &[Point], tips: &StepTips) {
        self.work = AreaWork::default();
        let mut changed = BTreeSet::new();
        if self.key.varies
            && let Some(j) = self.sq.len().checked_sub(2)
            && let now = self.tips_of(j, tips)
            && self.last_tips.as_ref() != Some(&now)
        {
            let k = self.piece_of(j);
            let old = self.radius[j];
            self.set_tips(j, now);
            changed.insert(k);
            // The pieces near the old tip or the new one are checked again.
            let new = self.radius[j];
            self.radius[j] = old.max(new);
            self.near(j, k, false);
            self.radius[j] = new;
        }
        while self.sq.len() < pts.len() && self.work.points < POINTS_PER_CALL && self.work.work < WORK_PER_CALL {
            let i = self.sq.len();
            self.sq.push(self.squash * pts[i]);
            self.last = pts[i];
            self.work.points += 1;
            let Some(j) = i.checked_sub(1) else { continue };
            if self.key.varies {
                self.radius.push(0.0);
                self.set_tips(j, self.tips_of(j, tips));
            } else {
                self.radius.push(self.key.size / 2.0);
            }
            if self.key.varies || self.pieces.last().is_none_or(|p| p.to - p.from >= PIECE_SEGMENTS) {
                self.pieces.push(Piece { from: j, to: j, outline: vec![], shown: BezPath::new() });
            }
            let k = self.pieces.len() - 1;
            self.pieces[k].to = j + 1;
            changed.insert(k);
            self.near(j, k, true);
        }
        for k in changed {
            self.outline_piece(k);
        }
        self.check_some();
    }

    /// The tips of segment `j`: for the Eraser the one halfway along it, which `path.eraseRegion`
    /// sweeps along it, and for the Blob Brush those along it, as `path.blob` paints them
    /// ([`segment_parts`]).
    fn tips_of(&self, j: usize, tips: &StepTips) -> SegmentTips {
        let at = |t: f64| (tips.at)(j, t);
        let step = self.stretch * self.sq[j + 1] - self.stretch * self.sq[j];
        SegmentTips { middle: at(0.5), parts: if self.key.blob { segment_parts(&at, step, (tips.jumps)(j)) } else { vec![] } }
    }

    /// Give segment `j`, the last one taken, the tips `tips` ([`Self::tips_of`]): its radius, with
    /// `shaped` the map to the space where the tip halfway along it is round, and its parts.
    fn set_tips(&mut self, j: usize, tips: SegmentTips) {
        let AreaKey { blob, shaped, .. } = self.key;
        let shape = |[angle, roundness, _]: Tip| match (shaped, blob) {
            (false, _) => Affine::IDENTITY,
            (true, true) => blob_tip(angle, roundness),
            (true, false) => eraser_tip(angle, roundness),
        };
        let radius = |[_, _, size]: Tip| size.max(MIN_BRUSH_SIZE) / 2.0;
        let (from, to) = (self.sq[j], self.sq[j + 1]);
        let end = |(t, tip): (f64, Tip)| (from.lerp(to, t), shape(tip) * Affine::scale(radius(tip)));
        let parts: Vec<Part> = tips.parts.iter().map(|ends| Part::new(ends.map(end))).collect();
        self.radius[j] = tips.parts.iter().flatten().map(|(_, tip)| radius(*tip)).reduce(f64::max).unwrap_or_else(|| radius(tips.middle));
        if shaped {
            let round = shape(tips.middle).inverse();
            match self.to_round.get_mut(j) {
                Some(m) => *m = round,
                None => self.to_round.push(round),
            }
        }
        self.work.work += PART_WORK * parts.len();
        match self.parts.get_mut(j) {
            Some(s) => *s = parts,
            None => self.parts.push(parts),
        }
        self.last_tips = Some(tips);
    }

    /// The parts of segment `m`: none when it has one tip.
    fn parts_of(&self, m: usize) -> &[Part] {
        self.parts.get(m).map_or(&[], Vec::as_slice)
    }

    /// Segment `m`, which has one tip, where that tip is round: the map there, its ends and the tip's
    /// radius.
    fn whole(&self, m: usize) -> (Affine, Point, Point, f64) {
        let round = self.to_round.get(m).copied().unwrap_or(Affine::IDENTITY);
        (round, round * self.sq[m], round * self.sq[m + 1], self.radius[m])
    }

    /// Do all of `points`, in the grid's space, lie inside the area of segment `m`, or of one of its
    /// parts, by more than the edge ([`INSIDE`])? Adds the areas they were tested against to `tested`.
    fn holds(&self, m: usize, points: &[Point], tested: &mut usize) -> bool {
        let parts = self.parts_of(m);
        if parts.is_empty() {
            *tested += 1;
            let (round, a, b, radius) = self.whole(m);
            return points.iter().all(|q| distance_to_segment(round * *q, a, b) < radius * (1.0 - INSIDE));
        }
        parts.iter().any(|p| {
            *tested += 1;
            points.iter().all(|q| p.holds(*q))
        })
    }

    /// Do all of `points` lie inside the area of one segment of the drag other than `own`, or of one
    /// part of `own` other than `part`? The areas nearest along the drag, which hold most such points,
    /// are tested first.
    fn covered(&mut self, points: &[Point], own: usize, part: usize) -> bool {
        let mut tested = 1;
        let parts = self.parts_of(own);
        let mut beside = (1..parts.len()).flat_map(|k| [Some(part + k), part.checked_sub(k)]).flatten().filter_map(|i| parts.get(i));
        let in_own = beside.any(|p| {
            tested += 1;
            points.iter().all(|q| p.holds(*q))
        });
        // An area that holds them all is listed in the square of each of them.
        let square = points.first().and_then(|q| self.square(*q));
        let listed = square.and_then(|key| self.squares.get(&key)).map_or(&[][..], Vec::as_slice);
        // The squares list the segments in the drag's order.
        let at = listed.partition_point(|m| (*m as usize) < own);
        let outward =
            (0..listed.len()).flat_map(|k| [Some(at + k), at.checked_sub(k + 1)]).flatten().filter_map(|i| listed.get(i)).map(|m| *m as usize);
        let covered = in_own || outward.chain(self.wide.iter().copied()).any(|m| m != own && self.holds(m, points, &mut tested));
        self.work.work += tested;
        covered
    }

    /// The stretches of `line` that lie inside the area of segment `m`, less its part `but`, by more
    /// than the edge ([`INSIDE`]).
    fn spans(&self, m: usize, but: Option<usize>, line: Line) -> Vec<(f64, f64)> {
        let parts = self.parts_of(m);
        if parts.is_empty() {
            let (round, a, b, radius) = self.whole(m);
            // A map keeps a line's points where they are along it.
            return if but.is_none() { capsule_span(round * line, a, b, radius * (1.0 - INSIDE)).into_iter().collect() } else { vec![] };
        }
        parts.iter().enumerate().filter(|(i, _)| Some(*i) != but).filter_map(|(_, p)| p.span(line)).collect()
    }

    /// The paths to show: the settled pieces' outlines, joined [`BLOCK_PIECES`] at a time, the
    /// growing last piece's and a thin line over the points of `pts` not taken yet. The joined
    /// paths with a changed piece are joined again, newest first, at most
    /// [`JOIN_PIECES_PER_CALL`] pieces a call; the others show the path last joined, the same
    /// shared path each call.
    pub(super) fn paths(&mut self, pts: &[Point]) -> AreaPaths {
        let settled = self.settled_count();
        for b in (0..self.blocks.len()).rev() {
            if self.work.joined >= JOIN_PIECES_PER_CALL {
                break;
            }
            if !self.blocks[b].stale {
                continue;
            }
            let pieces = self.pieces.get(b * BLOCK_PIECES..settled.min((b + 1) * BLOCK_PIECES)).unwrap_or_default();
            let mut joined = BezPath::new();
            for p in pieces {
                joined.extend(p.shown.elements().iter().copied());
            }
            self.work.joined += pieces.len();
            self.blocks[b] = Block { path: Arc::new(joined), stale: false };
        }
        let settled_paths = self.blocks.iter().filter(|b| !b.path.elements().is_empty()).map(|b| Arc::clone(&b.path)).collect();
        let mut out = vec![];
        if let Some(p) = self.pieces.get(settled).filter(|p| !p.shown.elements().is_empty()) {
            out.push(p.shown.clone());
        }
        if let Some(rest) = pts.get(self.sq.len()..).filter(|r| !r.is_empty()) {
            let stride = rest.len().div_ceil(GUIDE_POINTS).max(1);
            let mut guide = BezPath::new();
            guide.move_to(self.last);
            for p in rest.iter().skip(stride - 1).step_by(stride) {
                guide.line_to(*p);
            }
            if let Some(&end) = rest.last().filter(|_| (rest.len() % stride) != 0) {
                guide.line_to(end);
            }
            out.push(guide);
        }
        AreaPaths { settled: settled_paths, live: out }
    }

    /// How many pieces no longer grow: all of them but a last one with room for more segments.
    fn settled_count(&self) -> usize {
        let growing = !self.key.varies && self.pieces.last().is_some_and(|p| p.to - p.from < PIECE_SEGMENTS);
        self.pieces.len() - usize::from(growing)
    }

    /// The piece that holds segment `j`.
    fn piece_of(&self, j: usize) -> usize {
        if self.key.varies { j } else { j / PIECE_SEGMENTS }
    }

    /// The square of the grid that holds `p`; `None` far outside any document.
    fn square(&self, p: Point) -> Option<(i64, i64)> {
        let (x, y) = ((p.x / self.side).floor(), (p.y / self.side).floor());
        (x.abs() < 1e15 && y.abs() < 1e15).then_some((x as i64, y as i64))
    }

    /// The squares around points half a square apart along the segment from `a` to `b`: every
    /// square holding a point within half a square of it. `None` past `samples` points.
    fn squares_along(&self, a: Point, b: Point, samples: usize) -> Option<Vec<(i64, i64)>> {
        let n = (a.distance(b) / (0.5 * self.side)).ceil().max(1.0);
        if !n.is_finite() || n > samples as f64 {
            return None;
        }
        let mut keys = vec![];
        for k in 0..=(n as usize) {
            let (x, y) = self.square(a.lerp(b, k as f64 / n))?;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    keys.push((x + dx, y + dy));
                }
            }
        }
        keys.sort_unstable();
        keys.dedup();
        Some(keys)
    }

    /// With `add`, list segment `j` of piece `k` in the squares its area reaches; either way, mark
    /// the other pieces whose outline its area can reach to be checked again.
    fn near(&mut self, j: usize, k: usize, add: bool) {
        let (a, b, r) = (self.sq[j], self.sq[j + 1], self.radius[j]);
        let mut near = vec![];
        match self.squares_along(a, b, SEGMENT_SAMPLES) {
            Some(keys) => {
                for key in keys {
                    self.work.work += 1;
                    if self.listed >= LISTINGS || !add {
                        near.extend(self.squares.get(&key).into_iter().flatten().map(|m| *m as usize));
                        continue;
                    }
                    let listed = self.squares.entry(key).or_default();
                    near.extend(listed.iter().map(|m| *m as usize));
                    if listed.len() < SQUARE_SEGMENTS {
                        listed.push(j as u32);
                        self.listed += 1;
                    }
                }
            }
            None => {
                // The pieces near points along it, at most WIDE_SAMPLES of them.
                let n = (a.distance(b) / (0.5 * self.side)).ceil().clamp(1.0, WIDE_SAMPLES as f64);
                for s in 0..=(n as usize) {
                    let Some((x, y)) = self.square(a.lerp(b, s as f64 / n)) else { continue };
                    for dy in -1..=1 {
                        for dx in -1..=1 {
                            self.work.work += 1;
                            near.extend(self.squares.get(&(x + dx, y + dy)).into_iter().flatten().map(|m| *m as usize));
                        }
                    }
                }
                if add && self.wide.len() < WIDE_SEGMENTS {
                    self.wide.push(j);
                }
            }
        }
        near.extend(self.wide.iter().copied().filter(|m| *m != j));
        near.sort_unstable();
        near.dedup();
        for m in near {
            self.work.work += 1;
            let q = self.piece_of(m);
            if q != k && !self.dirty.contains(&q) && segment_distance(a, b, self.sq[m], self.sq[m + 1]) < r + self.radius[m] {
                self.dirty.insert(q);
                if self.check.as_ref().is_some_and(|c| c.piece == q) {
                    self.check = None;
                }
            }
        }
    }

    /// Outline piece `k` again, and mark it to be checked.
    fn outline_piece(&mut self, k: usize) {
        let settled = self.settled_count();
        let Some(p) = self.pieces.get(k) else { return };
        self.work.outlined += p.to + 1 - p.from;
        let swept = |pts: &[Point], radius: f64| {
            po::outline_stroke(&PathData::single(SubPath::polyline(pts, false)), 2.0 * radius, Cap::Round, Join::Round, 4.0).to_bezpath()
        };
        let (area, outline) = if self.key.varies {
            let (mut area, mut outline) = (BezPath::new(), vec![]);
            for (i, part) in self.parts_of(p.from).iter().enumerate() {
                let mut one = BezPath::new();
                let corners = hull(part.ends, 1.0);
                for (k, c) in corners.iter().enumerate() {
                    if k == 0 {
                        one.move_to(c.at);
                    } else {
                        one.line_to(c.at);
                    }
                }
                one.close_path();
                // One side from each corner to the next, the last one back to the first.
                let next = corners.iter().cycle().skip(1);
                outline
                    .extend(segments(&one, i).into_iter().zip(corners.iter().zip(next)).map(|(side, (a, b))| Side { round: a.round_to(*b), ..side }));
                area.extend(one);
            }
            if outline.is_empty() {
                // Its one segment is outlined where its tip is round and taken back to the grid's
                // space, a small tip's enlarged about the segment's start ([`OUTLINED_RADIUS`]).
                let (round, a, b, radius) = self.whole(p.from);
                let up = (OUTLINED_RADIUS / radius).max(1.0);
                let enlarged = swept(&[Point::ZERO, ((b - a) * up).to_point()], radius * up);
                area = round.inverse() * Affine::translate(a.to_vec2()) * Affine::scale(1.0 / up) * enlarged;
                outline = segments(&area, 0);
            }
            (area, outline)
        } else {
            let area = swept(&self.sq[p.from..=p.to], self.radius[p.from]);
            let outline = segments(&area, 0);
            (area, outline)
        };
        let shown = self.stretch * area;
        if let Some(p) = self.pieces.get_mut(k) {
            p.outline = outline;
            p.shown = shown;
        }
        if self.check.as_ref().is_some_and(|c| c.piece == k) {
            self.check = None;
        }
        self.dirty.insert(k);
        if k < settled {
            self.mark(k);
        }
    }

    /// Check the outlines of the pieces marked, newest first, one segment of an outline at a
    /// time, until this call's work is done.
    fn check_some(&mut self) {
        while self.work.work < WORK_PER_CALL {
            let mut c = match self.check.take() {
                Some(c) => c,
                None => match self.dirty.pop_last() {
                    Some(piece) => Check { piece, at: 0, out: BezPath::new(), pen: None, whole: true },
                    None => break,
                },
            };
            let Some(p) = self.pieces.get(c.piece) else { continue };
            let Some(&Side { seg, starts, closes, part, round }) = p.outline.get(c.at) else {
                // The whole outline is checked.
                let settled = self.settled_count();
                let shown = self.stretch * std::mem::take(&mut c.out);
                if let Some(p) = self.pieces.get_mut(c.piece) {
                    p.shown = shown;
                }
                if c.piece < settled {
                    self.mark(c.piece);
                }
                continue;
            };
            let own = p.from..p.to;
            if starts {
                c.pen = None;
                c.whole = true;
            }
            let runs = self.visible(seg, own, part, round);
            if !matches!(runs[..], [(a, b)] if a == 0.0 && b == 1.0) {
                c.whole = false;
            }
            for (a, b) in runs {
                push_seg(&mut c.out, &mut c.pen, if a == 0.0 && b == 1.0 { seg } else { seg.subsegment(a..b) });
            }
            if closes && c.whole {
                c.out.close_path();
                c.pen = None;
            }
            c.at += 1;
            self.check = Some(c);
        }
    }

    /// The segments of the drag, but `own`, whose area can hold a point of the squares `keys`.
    fn candidates(&mut self, keys: impl IntoIterator<Item = (i64, i64)>, own: &std::ops::Range<usize>) -> Vec<usize> {
        let mut out: Vec<usize> = self.wide.clone();
        for key in keys {
            out.extend(self.squares.get(&key).into_iter().flatten().map(|m| *m as usize));
        }
        self.work.work += out.len();
        out.retain(|m| !own.contains(m));
        out.sort_unstable();
        out.dedup();
        // Each part of a segment in parts is one more area to check against.
        self.work.work += out.iter().chain([&own.start]).filter_map(|m| self.parts.get(*m)).map(Vec::len).sum::<usize>();
        out
    }

    /// The stretches of `seg` (from and to, 0 at its start, 1 at its end) that lie inside no area
    /// of a segment of the drag but `own`, nor in another part of `own` than `part` when it is a
    /// segment in parts. Each area is tested where its tip is round. A side with `round` shows
    /// whole or not at all ([`Side::round`]).
    fn visible(&mut self, seg: PathSeg, own: std::ops::Range<usize>, part: usize, round: bool) -> Vec<(f64, f64)> {
        match seg {
            PathSeg::Line(line) if round => {
                if self.covered(&[line.p0.midpoint(line.p1)], own.start, part) {
                    vec![]
                } else {
                    vec![(0.0, 1.0)]
                }
            }
            // A straight side of a part, with both ends inside one area: areas are convex, so all of
            // it is.
            PathSeg::Line(line) if !self.parts_of(own.start).is_empty() && self.covered(&[line.p0, line.p1], own.start, part) => vec![],
            PathSeg::Line(line) => {
                let len = line.p0.distance(line.p1);
                let n = (len / self.side).ceil().max(1.0);
                let keys: Vec<(i64, i64)> = if !n.is_finite() || n > SIDE_SQUARES as f64 {
                    // A very long side: the squares at its ends.
                    [line.p0, line.p1].into_iter().filter_map(|p| self.square(p)).collect()
                } else {
                    let mut keys = vec![];
                    for i in 0..(n as usize) {
                        let (p, q) = (line.p0.lerp(line.p1, i as f64 / n), line.p0.lerp(line.p1, (i + 1) as f64 / n));
                        let (Some(lo), Some(hi)) =
                            (self.square(Point::new(p.x.min(q.x), p.y.min(q.y))), self.square(Point::new(p.x.max(q.x), p.y.max(q.y))))
                        else {
                            continue;
                        };
                        for y in lo.1..=hi.1 {
                            for x in lo.0..=hi.0 {
                                keys.push((x, y));
                            }
                        }
                    }
                    keys.sort_unstable();
                    keys.dedup();
                    keys
                };
                let near = self.candidates(keys, &own);
                let mut spans = self.spans(own.start, Some(part), line);
                spans.extend(near.iter().flat_map(|m| self.spans(*m, None, line)));
                gaps(&merge_spans(spans))
            }
            _ => {
                let reach: f64 = match seg {
                    PathSeg::Quad(q) => q.p0.distance(q.p1) + q.p1.distance(q.p2),
                    PathSeg::Cubic(c) => c.p0.distance(c.p1) + c.p1.distance(c.p2) + c.p2.distance(c.p3),
                    PathSeg::Line(l) => l.p0.distance(l.p1),
                };
                let n = (reach / (0.025 * self.side)).ceil().clamp(1.0, CURVE_PIECES as f64) as usize;
                let mut shows = vec![];
                for i in 0..n {
                    let mid = seg.eval((i as f64 + 0.5) / n as f64);
                    let near = self.candidates(self.square(mid), &own);
                    shows.push(!near.iter().any(|m| self.holds(*m, &[mid], &mut 0)));
                }
                let mut runs: Vec<(f64, f64)> = vec![];
                for (i, show) in shows.into_iter().enumerate() {
                    if !show {
                        continue;
                    }
                    let (a, b) = (i as f64 / n as f64, (i + 1) as f64 / n as f64);
                    match runs.last_mut() {
                        Some(last) if last.1 == a => last.1 = b,
                        _ => runs.push((a, b)),
                    }
                }
                runs
            }
        }
    }
}

/// The segments of `path`, the outline of part `part` of a segment of the drag.
fn segments(path: &BezPath, part: usize) -> Vec<Side> {
    let mut out: Vec<Side> = vec![];
    let (mut start, mut pen, mut first) = (Point::ZERO, Point::ZERO, true);
    for el in path.elements() {
        let seg = match *el {
            PathEl::MoveTo(p) => {
                (start, pen, first) = (p, p, true);
                continue;
            }
            PathEl::LineTo(p) => PathSeg::Line(Line::new(pen, p)),
            PathEl::QuadTo(p1, p2) => PathSeg::Quad(craft_geom::kurbo::QuadBez::new(pen, p1, p2)),
            PathEl::CurveTo(p1, p2, p3) => PathSeg::Cubic(craft_geom::CubicBez::new(pen, p1, p2, p3)),
            PathEl::ClosePath => {
                if pen != start {
                    out.push(Side { seg: PathSeg::Line(Line::new(pen, start)), starts: first, closes: false, part, round: false });
                    first = false;
                }
                if !first && let Some(last) = out.last_mut() {
                    last.closes = true;
                }
                pen = start;
                first = true;
                continue;
            }
        };
        out.push(Side { seg, starts: first, closes: false, part, round: false });
        first = false;
        pen = seg.end();
    }
    out
}

/// Add `seg` to `out`, starting a new subpath unless it starts at `pen`, where the last one ended.
fn push_seg(out: &mut BezPath, pen: &mut Option<Point>, seg: PathSeg) {
    let a = seg.start();
    if *pen != Some(a) {
        out.move_to(a);
    }
    match seg {
        PathSeg::Line(l) => out.line_to(l.p1),
        PathSeg::Quad(q) => out.quad_to(q.p1, q.p2),
        PathSeg::Cubic(c) => out.curve_to(c.p1, c.p2, c.p3),
    }
    *pen = Some(seg.end());
}

/// How far `q` is from the segment from `a` to `b`.
fn distance_to_segment(q: Point, a: Point, b: Point) -> f64 {
    let d = b - a;
    let t = if d.hypot2() > 0.0 { ((q - a).dot(d) / d.hypot2()).clamp(0.0, 1.0) } else { 0.0 };
    q.distance(a + d * t)
}

/// How far the segment from `a` to `b` is from the segment from `c` to `d`.
fn segment_distance(a: Point, b: Point, c: Point, d: Point) -> f64 {
    let side = |p: Point, q: Point, s: Point| (q - p).cross(s - p);
    if side(a, b, c) * side(a, b, d) < 0.0 && side(c, d, a) * side(c, d, b) < 0.0 {
        return 0.0;
    }
    distance_to_segment(a, c, d).min(distance_to_segment(b, c, d)).min(distance_to_segment(c, a, b)).min(distance_to_segment(d, a, b))
}

/// The stretch of `line`, as from and to along it (0 at its start, 1 at its end, and beyond), that
/// lies within `rad` of the segment from `a` to `b`; `None` when no point of the line does.
fn capsule_span(line: Line, a: Point, b: Point, rad: f64) -> Option<(f64, f64)> {
    let (p, d) = (line.p0, line.p1 - line.p0);
    let dd = d.hypot2();
    if dd <= 0.0 || rad.is_nan() || rad <= 0.0 {
        return None;
    }
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    // The round ends.
    for c in [a, b] {
        let f = p - c;
        let (half_b, k) = (d.dot(f), f.hypot2() - rad * rad);
        let disc = half_b * half_b - dd * k;
        if disc >= 0.0 {
            let root = disc.sqrt();
            lo = lo.min((-half_b - root) / dd);
            hi = hi.max((-half_b + root) / dd);
        }
    }
    // The part between them: along the segment from 0 to its length, and across it within `rad`.
    let e = b - a;
    let len = e.hypot();
    if len > 0.0 {
        let u = e / len;
        let n = Vec2::new(-u.y, u.x);
        let (mut s0, mut s1) = (f64::NEG_INFINITY, f64::INFINITY);
        for (at, rate, min, max) in [((p - a).dot(u), d.dot(u), 0.0, len), ((p - a).dot(n), d.dot(n), -rad, rad)] {
            if rate == 0.0 {
                if at < min || at > max {
                    s1 = f64::NEG_INFINITY;
                }
            } else {
                let (x, y) = ((min - at) / rate, (max - at) / rate);
                s0 = s0.max(x.min(y));
                s1 = s1.min(x.max(y));
            }
        }
        if s0 <= s1 {
            lo = lo.min(s0);
            hi = hi.max(s1);
        }
    }
    (lo < hi).then_some((lo, hi))
}

/// `spans` sorted and joined where they overlap.
fn merge_spans(mut spans: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    spans.sort_by(|x, y| x.0.total_cmp(&y.0));
    let mut out: Vec<(f64, f64)> = Vec::with_capacity(spans.len());
    for (a, b) in spans {
        match out.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// The stretches of 0 to 1 that none of `spans` (from [`merge_spans`]) holds.
fn gaps(spans: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut out = vec![];
    let mut at = 0.0;
    for &(a, b) in spans {
        if b <= at {
            continue;
        }
        if a >= 1.0 {
            break;
        }
        if a > at {
            out.push((at, a));
        }
        at = b;
    }
    if at < 1.0 {
        out.push((at, 1.0));
    }
    out
}
