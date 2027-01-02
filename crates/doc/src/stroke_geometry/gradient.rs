//! Gradients laid along or across a stroke ([`StrokeGradientMode::Along`] and
//! [`StrokeGradientMode::Across`]).
//!
//! Each subpath becomes a strip of *ribs*: cross-sections through the flattened path that reach
//! past everything the stroke paints there (its width profile, joins, caps and arrowheads). Between
//! two ribs lies a slice painted with a linear piece of the gradient: along, from the first rib's
//! centre to the next one's (padded beyond, so the outside of a turn keeps the colour of the point
//! it turns at); across, from the stroke's left edge to its right edge. Ribs sit on the bisectors
//! of gentle turns, so neighbouring slices meet where both give the same colour; a sharp corner
//! gets a fan of ribs round its outside. Along, the fan has the corner's color, and the fan where
//! a closed subpath starts and ends changes from the end color to the start color on the corner's
//! bisector. Across, the fan follows the join the stroke draws there ([`Corner`]).
//!
//! Clipped to the stroke's outline, the slices paint it: the canvas and the SVG and PDF writers
//! fill them ([`gradient_slices`]); Outline Stroke turns the strip into a gradient mesh
//! ([`gradient_meshes`]).

use std::collections::VecDeque;

use crate::color::{Gradient, GradientGeom, GradientPaint, Paint};
use crate::live::{H_DOWN, H_LEFT, H_RIGHT, H_UP};
use crate::{GradientMesh, LineCap, LineJoin, MeshPoint, StepClusters, StrokeAlign, StrokeGradientMode, StrokeLayer};
use craft_geom::{FillRule, PathData, SubPath};
use kurbo::{Affine, BezPath, Point, Shape, Vec2};

use super::width::{VertexMark, flatten, left, length, split_at_marked};
use super::{aligned_width, arrow, cap_extent, is_closed, kept_region, segments, subpaths, unit};

/// Largest stretch of a rib on a turn's bisector (1 / cos of half the turn, about 74°) before the
/// corner gets a fan of ribs round its outside.
const SHARP: f64 = 1.25;
/// Past this stretch (a turn of about 150°) the inside of a corner is not cut on its bisector,
/// which would reach far back along both sides: the slices either side overlap there instead.
const HAIRPIN: f64 = 4.0;
/// The stretch (a turn of about 5°) past which a corner with a round or bevel join gets a fan when
/// the gradient runs across the stroke: one rib on the bisector shades the corner as a miter.
const SOFT: f64 = 1.001;
/// The most one slice of a round join turns, in radians (7.5°): its straight piece of the gradient
/// stays within 0.3% of the distance from the corner.
const FAN_STEP: f64 = std::f64::consts::PI / 24.0;
/// The least a bevel join's gradient is shortened to, as a fraction of its length across the sides:
/// a path that turns straight back (within about 0.0001° of 180°) has a bevel of no depth.
const FLAT_BEVEL: f64 = 1e-6;
/// The least length of an across gradient in a corner's slices, as a fraction of the flattening
/// tolerance (0.02 pt in a file, whose ends differ in two decimals): rounded to no length, it would
/// draw in its last color alone.
const MIN_AXIS: f64 = 0.4;
/// Rows of a mesh across the stroke (more where the gradient has stops).
const MESH_ROWS: usize = 16;
/// The most stops of the gradient [`gradient_meshes`] puts rows or columns at
/// ([`Gradient::fitted`]: past it, the stops that change the colors least are left out).
pub(crate) const MAX_MESH_STOPS: usize = 1024;
/// The most points of one mesh [`gradient_meshes`] makes, unless a single pair of ribs needs more:
/// a subpath with more ribs than leave room for a row at each stop becomes several meshes.
pub(crate) const MAX_MESH_POINTS: usize = 1 << 20;
/// The most of a subpath one column of a mesh along the stroke spans.
const MESH_STEP: f64 = 1.0 / 32.0;
/// The most of a subpath one slice spans while a width profile shapes the across gradient.
const PROFILE_STEP: f64 = 1.0 / 64.0;
/// Flattening tolerance, cover margin and growth (see [`gradient_slices`]) of meshes and written
/// slices (document points).
const SLICE_TOL: f64 = 0.05;
const SLICE_MARGIN: f64 = 0.5;
const SLICE_GROW: f64 = 0.25;

/// A cross-section of the strip a stroke's gradient is laid on.
#[derive(Clone, Copy, Debug)]
struct Rib {
    /// Where it crosses the path.
    c: Point,
    /// Its left and right ends: the strip runs from `l` through `c` to `r`.
    l: Point,
    r: Point,
    /// How far across the stroke `l` and `r` stand: a point `x` left of the path (negative:
    /// right) lies `x / reach` of the way from `c` to the end on its side.
    reach: (f64, f64),
    /// Fraction of the subpath's length at `c`.
    t: f64,
    /// Where the across gradient starts and ends: this far left and right of the path.
    band: (f64, f64),
    /// In a fan, from `c` to where the across gradient of the slice up to the next rib is 1 left of
    /// the path (square to the lines of one color).
    axis: Vec2,
}

/// How the colors of an across gradient turn round the outside of a corner.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Corner {
    /// Parallel to each side, meeting on the bisector.
    Miter,
    /// In arcs about the corner.
    Round,
    /// Straight between the two sides, parallel to the bevel.
    Bevel,
}

/// A turn of a flattened subpath.
#[derive(Clone, Copy)]
struct Turn {
    p: Point,
    /// The directions the path arrives and leaves in (unit vectors).
    din: Vec2,
    dout: Vec2,
    /// How far across its ribs reach.
    r: f64,
    /// Fraction of the subpath's length there.
    t: f64,
    /// A corner of the path, where the stroke draws its join, and not a point of a curve.
    corner: bool,
}

impl Rib {
    /// A rib square to direction `d`, reaching `r` either side of `c`.
    fn square(c: Point, d: Vec2, r: f64, t: f64, band: (f64, f64)) -> Self {
        let n = left(d);
        Rib { c, l: c + n * r, r: c - n * r, reach: (r, r), t, band, axis: n }
    }
    /// The point `x` left of the path along the rib (negative: right).
    fn at(&self, x: f64) -> Point {
        if x >= 0.0 {
            self.c + (self.l - self.c) * (x / self.reach.0.max(1e-12))
        } else {
            self.c + (self.r - self.c) * (-x / self.reach.1.max(1e-12))
        }
    }
}

/// What lays out the ribs of one stroke.
struct Lay<'a> {
    st: &'a StrokeLayer,
    clusters: Option<StepClusters>,
    /// Half the stroked width ([`aligned_width`]).
    hw: f64,
    /// How far ribs reach past the stroke's edge.
    margin: f64,
    /// How far a strip runs on past the start and end of an open subpath (caps and heads).
    ext: (f64, f64),
}

impl Lay<'_> {
    /// Width profile factors `(before, after)` at subpath fraction `t`, accounting for
    /// [`StrokeLayer::profile_start`], closed-seam steps, and carried step coordinates `step_u`.
    fn around(&self, t: f64, closed: bool, mark: VertexMark) -> ((f64, f64), (f64, f64)) {
        let Some(p) = &self.st.profile else { return ((1.0, 1.0), (1.0, 1.0)) };
        if closed && mark.seam {
            return p.seam_limits();
        }
        let ps = if closed { self.st.profile_start_norm() } else { 0.0 };
        let u = if ps > 0.0 {
            let s = (t - ps).rem_euclid(1.0);
            if s >= 1.0 - 1e-9 || s <= 1e-9 { 0.0 } else { s }
        } else {
            t
        };
        if let Some(pair) = mark.step_u.and_then(|su| self.clusters.as_ref()?.at(su)).or_else(|| self.clusters.as_ref()?.at(u)) {
            pair
        } else {
            p.around(u)
        }
    }

    /// How far the stroke reaches either side of the path at fraction `t` of a subpath: its wider
    /// side, just before or just after a step there.
    fn half(&self, t: f64, closed: bool, mark: VertexMark) -> f64 {
        let ((bl, br), (al, ar)) = self.around(t, closed, mark);
        self.hw * bl.max(br).max(al).max(ar).max(0.0)
    }

    /// How far a rib at fraction `t` reaches either side of the path to cover the stroke there.
    fn cover(&self, t: f64, closed: bool, mark: VertexMark) -> f64 {
        // A square cap's corners stand √2 of the half-width out from where the dash ends, and a
        // dash can end just past a corner: reach that far, or they paint outside every slice.
        let diag = if self.st.dash.is_some() && self.st.cap == LineCap::Square { std::f64::consts::SQRT_2 } else { 1.0 };
        self.half(t, closed, mark) * diag + self.margin
    }

    fn clip_band(&self, (l, r): (f64, f64), side: Option<bool>) -> (f64, f64) {
        let (l, r) = (self.hw * l.max(0.0), self.hw * r.max(0.0));
        match side {
            None => (l, r),
            Some(true) => (l, 0.0),
            Some(false) => (0.0, r),
        }
    }

    /// Incoming and outgoing across bands at fraction `t` of a subpath whose visible side is `side`
    /// (`Some(true)`: left; `None`: both, a centred stroke). They differ at a closed seam or a
    /// discontinuous width step.
    fn bands(&self, t: f64, closed: bool, side: Option<bool>, mark: VertexMark) -> ((f64, f64), (f64, f64)) {
        let ((bl, br), (al, ar)) = self.around(t, closed, mark);
        (self.clip_band((bl, br), side), self.clip_band((al, ar), side))
    }

    /// The across band at fraction `t` of a subpath whose visible side is `side` (`Some(true)`:
    /// left; `None`: both, a centred stroke).
    fn band(&self, t: f64, closed: bool, side: Option<bool>) -> (f64, f64) {
        self.bands(t, closed, side, VertexMark::default()).1
    }

    /// How the fan at a turn whose bisector is `stretch` times as long as the sides are wide is
    /// laid out: at a `corner` of the path as the join the stroke draws there, a miter past the
    /// limit being a bevel; at a tight turn of a curve, which has no join, round. Along the stroke
    /// the whole fan has one color, so the fewer ribs of a bevel do for an arc.
    fn corner(&self, stretch: f64, corner: bool) -> Corner {
        let across = self.st.gradient_mode == StrokeGradientMode::Across;
        match self.st.join {
            _ if across && !corner => Corner::Round,
            LineJoin::Miter if stretch <= self.st.miter_limit => Corner::Miter,
            LineJoin::Round if across => Corner::Round,
            _ => Corner::Bevel,
        }
    }

    /// The ribs at a turn: one on the bisector, or a fan round the outside of a sharp corner (its
    /// miter, the arc of its round join, or the box round its bevel).
    fn turn(&self, turn: Turn, band: (f64, f64)) -> Vec<Rib> {
        let Turn { p, din, dout, r, t, corner } = turn;
        let (nin, nout) = (left(din), left(dout));
        let den = 1.0 + nin.dot(nout);
        let stretch = if den > 1e-12 { (2.0 / den).sqrt() } else { f64::INFINITY };
        let join = self.corner(stretch, corner);
        // A rib on the bisector colors the corner as a miter does.
        let joined = corner && join != Corner::Miter && self.st.gradient_mode == StrokeGradientMode::Across;
        if stretch <= if joined { SOFT } else { SHARP } {
            let m = (nin + nout) / den;
            return vec![Rib { c: p, l: p + m * r, r: p - m * r, reach: (r, r), t, band, axis: m }];
        }
        // `s` is 1 when the outside of the turn is on the left; `out_dir` the outward bisector.
        let s = if dout.dot(nin) > 0.0 { -1.0 } else { 1.0 };
        let sum = nin + nout;
        let out_dir = if sum.hypot() > 1e-9 { unit(sum) * s } else { din };
        let (o1, o2) = (p + nin * (s * r), p + nout * (s * r));
        // Each rib's outer end, its reach (how far across its end counts as), and the axis of the
        // slice up to the next rib. The outer ends reach past the join, so caps of dashes and
        // antialiased edges lie on the fan too.
        let outer: Vec<(Point, f64, Vec2)> = match join {
            Corner::Round => {
                let angle = din.cross(dout).abs().atan2(din.dot(dout));
                // At least two slices: the edge from the first rib straight to the last cuts the arc.
                let n = (angle / FAN_STEP).ceil().max(2.0);
                let step = angle / n;
                let toward = |k: f64| {
                    let (sin, cos) = (s * step * k).sin_cos();
                    Vec2::new(nin.x * cos - nin.y * sin, nin.x * sin + nin.y * cos)
                };
                // The ribs between the first and the last are long enough that the straight edges
                // between their ends stay outside the arc.
                let long = r / step.cos();
                let middle = (1..n as usize).map(|k| k as f64).map(|k| (p + toward(k) * (s * long), long, toward(k + 0.5)));
                std::iter::once((o1, r, toward(0.5))).chain(middle).chain(std::iter::once((o2, r, nout))).collect()
            }
            Corner::Miter => vec![(o1, r, nin), (p + out_dir * (stretch * r), r, nout), (o2, r, nout)],
            Corner::Bevel => {
                // A point of the bevel at the stroke's edge stands `depth` of the half-width out.
                let depth = (1.0 / stretch).max(FLAT_BEVEL);
                let axis = out_dir * (s * depth);
                let at = |o: Point| (o, (o - p).dot(out_dir) / depth, axis);
                let mut ends = vec![(o1, r, axis)];
                if stretch <= std::f64::consts::SQRT_2 {
                    ends.push(at(p + out_dir * (stretch * r)));
                } else {
                    ends.extend([at(o1 + din * r), at(o2 - dout * r)]);
                }
                ends.push((o2, r, axis));
                ends
            }
        };
        let last = outer.len() - 1;
        outer
            .into_iter()
            .enumerate()
            .map(|(k, (o, o_reach, axis))| {
                let (inner, inner_reach) = match k {
                    _ if stretch <= HAIRPIN => (p - out_dir * (stretch * r), r),
                    0 => (p - nin * (s * r), r),
                    _ if k == last => (p - nout * (s * r), r),
                    _ => (p, 0.0),
                };
                if s > 0.0 {
                    Rib { c: p, l: o, r: inner, reach: (o_reach, inner_reach), t, band, axis }
                } else {
                    Rib { c: p, l: inner, r: o, reach: (inner_reach, o_reach), t, band, axis }
                }
            })
            .collect()
    }

    /// The ribs at a turn, cut on its bisector: those up to it and those from it on, each with a
    /// rib on the bisector.
    fn split_turn(&self, turn: Turn, band: (f64, f64)) -> (Vec<Rib>, Vec<Rib>) {
        let mut ribs = self.turn(turn, band);
        let n = ribs.len();
        let after = ribs.split_off(n.div_ceil(2));
        // The fan is the same on both sides of the bisector, so it passes half way between the two
        // middle ribs when there is no rib on it.
        let middle = match (ribs.last().copied(), after.first()) {
            (Some(a), Some(b)) if n.is_multiple_of(2) => {
                let reach = (a.reach.0.midpoint(b.reach.0), a.reach.1.midpoint(b.reach.1));
                let middle = Rib { l: a.l.midpoint(b.l), r: a.r.midpoint(b.r), reach, ..a };
                ribs.push(middle);
                Some(middle)
            }
            (a, _) => a,
        };
        (ribs, middle.into_iter().chain(after).collect())
    }

    fn step_turn(&self, out: &mut Vec<Rib>, turn: Turn, bands: ((f64, f64), (f64, f64)), keep_after: bool) {
        let (before, after) = bands;
        let pre = self.turn(turn, before);
        if pre.len() > 1 {
            // The outline draws the whole join at both before/after widths, so the wider one paints
            // the corner fan; coincident ribs at the ends keep each adjacent straight slice's band.
            let join = (before.0.max(after.0), before.1.max(after.1));
            out.extend(pre.first().copied());
            out.extend(self.turn(turn, join));
            if keep_after {
                let post = self.turn(turn, after);
                out.extend(post.last().copied());
            }
        } else {
            out.extend(pre);
            if keep_after {
                out.extend(self.turn(turn, after));
            }
        }
    }
}

/// The ribs of each subpath of `bp` (filled with `rule`) under stroke `st`, flattened to `tol`,
/// reaching `margin` past what the stroke paints. Fractions `marks` of each subpath get ribs of
/// their own, and no two are more than `max_dt` of it apart.
fn strips(bp: &BezPath, rule: FillRule, st: &StrokeLayer, tol: f64, margin: f64, marks: &[f64], max_dt: f64) -> Vec<Vec<Rib>> {
    let closed_path = is_closed(bp);
    let hw = aligned_width(st, closed_path) / 2.0;
    if !(hw > 0.0 && hw.is_finite()) {
        return vec![];
    }
    let heads = (st.head_reach(false), st.head_reach(true));
    // With a tip-aligned arrowhead the stroke's line, and with it the width profile, stops at the
    // head's inset from the tip (`stroke_pieces`).
    let trims = arrow::trims(st);
    let mut lay = Lay { st, clusters: st.profile.as_ref().map(|p| p.step_clusters()), hw, margin, ext: (0.0, 0.0) };
    // Caps reach as far past the ends as the stroke is wide there.
    let cap = |t: f64| cap_extent(st.cap, 2.0 * lay.half(t, false, VertexMark::default()));
    lay.ext = (cap(0.0).max(heads.0) + margin, cap(1.0).max(heads.1) + margin);
    let subs = subpaths(bp);
    let end_index = st.end_arrow_index(subs.len());
    let mut out = vec![];
    for (k, (range, closed)) in subs.into_iter().enumerate() {
        let segs = segments(&bp.elements()[range]);
        let flat = flatten(&segs, closed, tol.max(1e-4));
        let side = (st.align != StrokeAlign::Center && closed_path && closed)
            .then(|| band_on_left(bp, rule, &flat.pts, st.align, (4.0 * tol).min(hw / 2.0)));
        // Arrowheads sit on the start of the first subpath and the end of the last one, or of the
        // stroke's `end_arrow_subpath`.
        let heads = (if k == 0 { heads.0 } else { 0.0 }, if k == end_index { heads.1 } else { 0.0 });
        let trims = (if k == 0 { trims.0 } else { 0.0 }, if k == end_index { trims.1 } else { 0.0 });
        let ribs = match flat.pts.len() {
            0 => continue,
            // A subpath of no length: a dot (round and projecting caps paint it).
            1 => {
                let (d, b, e) = (Vec2::new(1.0, 0.0), lay.band(0.0, closed, side), lay.ext.0.max(lay.ext.1));
                let r = lay.cover(0.0, closed, VertexMark::default());
                vec![Rib::square(flat.pts[0] - d * e, d, r, 0.0, b), Rib::square(flat.pts[0] + d * e, d, r, 0.0, b)]
            }
            _ => {
                let total = length(&flat.pts, closed);
                if total <= 1e-12 {
                    continue;
                }
                let steps = if max_dt < 1.0 { (1.0 / max_dt).ceil() as usize } else { 1 };
                let ps = if closed { st.profile_start_norm() } else { 0.0 };
                let profile = st
                    .profile
                    .iter()
                    .flat_map(|p| {
                        let clusters = lay.clusters.as_ref();
                        p.points.iter().map(move |q| {
                            let step_u = clusters.and_then(|c| c.at(q.0)).map(|_| q.0);
                            (st.path_t(q.0, closed), VertexMark { seam: false, step_u })
                        })
                    })
                    .chain(std::iter::once((ps, VertexMark { seam: true, step_u: None })).filter(|_| closed && st.profile.is_some()));
                let heads = if closed { (0.0, 0.0) } else { heads };
                // A tip-aligned arrowhead shortens the line it sits on, and the stroke's outline
                // reads the width profile along the shortened line (`stroke_pieces`); the ribs
                // must read it there too, or on a profile that changes fast they cover a narrower
                // band than the stroke paints.
                let span = if closed { (0.0, total) } else { (trims.0.min(total), (total - trims.1).max(trims.0)) };
                // Where an arrowhead's reach ends gets a rib of its own, so the ribs that reach
                // across a head run all the way there instead of narrowing towards the next corner
                // from the head's tip, which leaves the corners of its base outside (#5964).
                let head_ends = [heads.0, total - heads.1].into_iter().filter(|&s| s > 0.0 && s < total);
                let at: Vec<(f64, VertexMark)> = marks
                    .iter()
                    .copied()
                    .map(|t| (t, VertexMark::default()))
                    .chain(profile)
                    .chain((1..steps).map(|i| (i as f64 / steps as f64, VertexMark::default())))
                    .map(|(t, m)| (span.0 + (span.1 - span.0) * t, m))
                    .chain(head_ends.map(|s| (s, VertexMark::default())))
                    .collect();
                let ((pts, corners, _), vmarks) = split_at_marked(&flat, closed, &at, &segs);
                strip(&lay, (&pts, &corners), &vmarks, (closed, total, side), heads, span)
            }
        };
        out.push(ribs);
    }
    out
}

/// Is the visible band of an inside or outside stroke (`align`) on the left of the closed
/// subpath `pts` of `bp`? Probes `off` left of the middle of its longest segment (past where
/// flattening moved it).
fn band_on_left(bp: &BezPath, rule: FillRule, pts: &[Point], align: StrokeAlign, off: f64) -> bool {
    let n = pts.len();
    let Some(i) = (0..n).max_by(|&a, &b| pts[a].distance(pts[(a + 1) % n]).total_cmp(&pts[b].distance(pts[(b + 1) % n]))) else { return true };
    let (a, b) = (pts[i], pts[(i + 1) % n]);
    let probe = a.midpoint(b) + left(unit(b - a)) * off.max(1e-6);
    let w = bp.winding(probe);
    let inside = if rule == FillRule::EvenOdd { w % 2 != 0 } else { w != 0 };
    inside == (align == StrokeAlign::Inside)
}

/// The ribs along one flattened subpath `pts` of length `total` (`corners`: which of its points are
/// corners of the path; `heads`: how far arrowheads reach from its start and end). `span` is the
/// stretch of the subpath the width profile is laid along: the whole of it, or what is left between
/// tip-aligned arrowheads.
fn strip(
    lay: &Lay,
    (pts, corners): (&[Point], &[bool]),
    vmarks: &[VertexMark],
    (closed, total, side): (bool, f64, Option<bool>),
    heads: (f64, f64),
    span: (f64, f64),
) -> Vec<Rib> {
    let n = pts.len();
    let seg_count = if closed { n } else { n - 1 };
    let dir: Vec<Vec2> = (0..seg_count).map(|i| unit(pts[(i + 1) % n] - pts[i])).collect();
    // How far each point is from the next, and along the subpath.
    let seg: Vec<f64> = (0..n).map(|i| pts[i].distance(pts[(i + 1) % n])).collect();
    let along: Vec<f64> = seg
        .iter()
        .scan(0.0, |s, l| {
            let at = *s;
            *s += l;
            Some(at)
        })
        .collect();
    // How far the ribs at point `i` reach: past the stroke there and on its way to the points
    // either side, where it is no wider than at one of the two (each side of a width profile
    // stays between its widths at the points of a span, and its points have points here). The
    // caps and dots of a dashed stroke reach along the path as far as it is wide where they sit,
    // so there the ribs cover the widest the stroke gets that far either way. Not as far as the
    // stroke is wide anywhere: where a stroke crosses or runs close by itself, a narrow part
    // reaching that far would paint over a wide part beside it (#5960). The start of a closed
    // subpath is also its end. Ribs near an arrowhead reach across it.
    // The fraction of the profile at how far `s` is along the subpath: the profile spans `span`.
    let t_at = |s: f64| if span.1 > span.0 { ((s - span.0) / (span.1 - span.0)).clamp(0.0, 1.0) } else { 0.0 };
    let cover: Vec<f64> = (0..n)
        .map(|i| {
            let m = vmarks[i];
            if closed && i == 0 && !m.seam { lay.cover(0.0, closed, m).max(lay.cover(1.0, closed, m)) } else { lay.cover(t_at(along[i]), closed, m) }
        })
        .collect();
    let window = match lay.st.dash {
        Some(_) if lay.st.profile.is_some() => cap_extent(lay.st.cap, 2.0 * lay.hw * lay.st.profile_max()),
        _ => 0.0,
    };
    let ahead = widest_ahead(&cover, &seg, closed, window);
    // Behind a point is ahead of it on the subpath run backwards.
    let back_seg: Vec<f64> = (0..n).map(|i| seg[(2 * n - 2 - i) % n]).collect();
    let back_cover: Vec<f64> = cover.iter().rev().copied().collect();
    let behind: Vec<f64> = widest_ahead(&back_cover, &back_seg, closed, window).into_iter().rev().collect();
    let reach = |i: usize| {
        let mut r = cover[i].max(ahead[i]).max(behind[i]);
        let s = along[i];
        if heads.0 > 0.0 && s <= heads.0 {
            r = r.max(heads.0 + lay.margin);
        }
        if heads.1 > 0.0 && total - s <= heads.1 {
            r = r.max(heads.1 + lay.margin);
        }
        r
    };
    let mut out = Vec::with_capacity(n + 4);
    if !closed {
        let (d, b) = (dir[0], lay.bands(0.0, closed, side, vmarks[0]).1);
        out.push(Rib::square(pts[0] - d * lay.ext.0, d, reach(0), 0.0, b));
        out.push(Rib::square(pts[0], d, reach(0), 0.0, b));
    }
    let turn_at = |v: usize, t: f64| Turn {
        p: pts[v],
        din: dir[(v + seg_count - 1) % seg_count],
        dout: dir[v % seg_count],
        r: reach(v),
        t,
        corner: corners.get(v).copied().unwrap_or(false),
    };
    // Along a closed subpath the gradient ends where it starts: half of the first corner's fan has
    // the start color and half has the end color. (Only an across gradient has a band to step at a
    // width profile's seam.)
    let split_start = lay.st.gradient_mode != StrokeGradientMode::Across;
    let (first, last) = if closed { (0, n) } else { (1, n - 1) };
    for i in first..last {
        let v = i % n;
        let t = t_at(along[v]);
        let (before, after) = lay.bands(t, closed, side, vmarks[v]);
        let turn = turn_at(v, t);
        if closed && i == 0 && split_start {
            out.extend(lay.split_turn(turn, after).1);
        } else if closed && i == 0 {
            // A closed subpath starts after the fan of its first corner and ends with it.
            out.extend(lay.turn(turn, after).last().copied());
        } else if before != after {
            lay.step_turn(&mut out, turn, (before, after), true);
        } else {
            out.extend(lay.turn(turn, after));
        }
    }
    if closed {
        let before = lay.bands(1.0, closed, side, vmarks[0]).0;
        let after = lay.bands(0.0, closed, side, vmarks[0]).1;
        let turn = turn_at(0, 1.0);
        if split_start {
            out.extend(lay.split_turn(turn, before).0);
        } else if before != after {
            lay.step_turn(&mut out, turn, (before, after), false);
        } else {
            out.extend(lay.turn(turn, before));
        }
    } else {
        let (d, b) = (dir[seg_count - 1], lay.bands(1.0, closed, side, vmarks[n - 1]).0);
        out.push(Rib::square(pts[n - 1], d, reach(n - 1), 1.0, b));
        out.push(Rib::square(pts[n - 1] + d * lay.ext.1, d, reach(n - 1), 1.0, b));
    }
    out
}

/// For each of the points of a subpath, how far the ribs of the points ahead of it reach
/// (`cover`), out to the first point more than `window` along (or the end of an open subpath,
/// or once round a closed one): `seg[i]` is how far point `i` is from the next (past the last,
/// the first when `closed`). Both ends of the window only move forward, so a queue of the
/// points that reach farther than every point after them gives each maximum, and a subpath
/// costs time in proportion to its points however many a window spans.
pub(super) fn widest_ahead(cover: &[f64], seg: &[f64], closed: bool, window: f64) -> Vec<f64> {
    let n = cover.len().min(seg.len());
    if n == 0 {
        return vec![];
    }
    // A closed subpath's points ahead are numbered on round it once more.
    let last = if closed { 2 * n - 1 } else { n - 1 };
    let mut pos = Vec::with_capacity(last + 1);
    let mut s = 0.0;
    for k in 0..=last {
        pos.push(s);
        s += seg[k % n];
    }
    let mut out = Vec::with_capacity(n);
    let mut queue: VecDeque<usize> = VecDeque::new();
    let mut next = 1;
    for i in 0..n {
        next = next.max(i + 1);
        let stop = if closed { i + n } else { last };
        let mut past = next > i + 1 && pos[next - 1] - pos[i] > window;
        while !past && next <= stop {
            let r = cover[next % n];
            while queue.back().is_some_and(|&k| cover[k % n] <= r) {
                queue.pop_back();
            }
            queue.push_back(next);
            past = pos[next] - pos[i] > window;
            next += 1;
        }
        while queue.front().is_some_and(|&k| k <= i) {
            queue.pop_front();
        }
        out.push(queue.front().map_or(0.0, |&k| cover[k % n]));
    }
    out
}

/// A piece of a stroke whose gradient runs along or across it ([`gradient_slices`]).
#[derive(Clone, Debug)]
pub struct Slice {
    /// The area it paints (clipped to the stroke's outline).
    pub shape: BezPath,
    /// Its piece of the gradient runs from position `span.0` at `from` to `span.1` at `to`, and
    /// on unchanged past them; one colour when the span is empty.
    pub from: Point,
    pub to: Point,
    pub span: (f64, f64),
}

impl Slice {
    /// The slice's paint: its piece of `unrolled` as a linear gradient placed from `from` to `to`.
    /// `unrolled` is the stroke's gradient as [`Gradient::unrolled`] gives it (unrolled once for
    /// all the slices), so one that repeats or reflects runs its stops that many times along (or
    /// across) the stroke.
    pub fn paint(&self, unrolled: &Gradient) -> Paint {
        self.placed(unrolled.span(self.span.0 as f32, self.span.1 as f32))
    }

    /// [`Self::paint`] for ink planes ([`Gradient::span_in_inks`]).
    pub fn paint_in_inks(&self, unrolled: &Gradient) -> Paint {
        self.placed(unrolled.span_in_inks(self.span.0 as f32, self.span.1 as f32))
    }

    /// `gradient` as a paint placed from `from` to `to`.
    fn placed(&self, gradient: Gradient) -> Paint {
        let end = if self.from.distance(self.to) > 1e-9 { self.to } else { self.from + Vec2::new(1.0, 0.0) };
        let geom = GradientGeom { start: self.from, end, aspect: 1.0, focal: None };
        Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), angle: geom.angle_deg(), ..GradientPaint::new(gradient) }))
    }
}

/// The slices that paint stroke `st` of `bp` (filled with `rule`) when its gradient runs along or
/// across the path (see the module docs): flattened to `tol`, reaching `margin` past the
/// stroke's edge. Clip them to the stroke's outline and fill them in order. With `grow` > 0 each
/// slice reaches that much past its edges into its neighbours, so antialiased edges show no
/// seams: filled so that each replaces what it covers (copy), they paint each point once; filled
/// over each other, only opaque gradients may grow (translucent ones would darken there).
pub fn gradient_slices(bp: &BezPath, rule: FillRule, st: &StrokeLayer, tol: f64, margin: f64, grow: f64) -> Vec<Slice> {
    let across = st.gradient_mode == StrokeGradientMode::Across;
    // A width profile changes the across band along the path: ribs close enough to follow it.
    let max_dt = if across && st.profile.is_some() { PROFILE_STEP } else { 1.0 };
    let mut out = vec![];
    for ribs in strips(bp, rule, st, tol, margin, &[], max_dt) {
        for w in ribs.windows(2) {
            let (a, b) = (&w[0], &w[1]);
            let shape = polygon(&[a.l, b.l, b.c, b.r, a.r, a.c], grow);
            if shape.elements().is_empty() {
                continue;
            }
            let (from, to, span) = if across {
                let axis = b.c - a.c;
                let mid = a.c.midpoint(b.c);
                let (l, r) = ((a.band.0 + b.band.0) / 2.0, (a.band.1 + b.band.1) / 2.0);
                let n = if axis.hypot() > 1e-9 {
                    left(unit(axis))
                } else {
                    // Keep the gradient of a nearly flat bevel long enough to draw and to write.
                    let (length, least) = (a.axis.hypot() * (l + r), (tol * MIN_AXIS).min(l + r));
                    if length > 0.0 { a.axis * (least / length).max(1.0) } else { a.axis }
                };
                (mid + n * l, mid - n * r, (0.0, 1.0))
            } else {
                (a.c, b.c, (a.t, b.t))
            };
            out.push(Slice { shape, from, to, span });
        }
    }
    out
}

/// The closed polygon through `pts`, each edge moved out by `grow` (mitred, at most 4 × `grow`
/// out at a corner). Repeated points and spikes are dropped; empty when no area is left.
fn polygon(pts: &[Point], grow: f64) -> BezPath {
    let mut v: Vec<Point> = pts.to_vec();
    // Drop repeated points and spikes (there and straight back), which have no outward side.
    loop {
        let n = v.len();
        let same = |a: Point, b: Point| a.distance(b) <= 1e-9;
        let Some(i) = (0..n).find(|&i| n > 2 && (same(v[i], v[(i + 1) % n]) || same(v[(i + n - 1) % n], v[(i + 1) % n]))) else { break };
        v.remove(i);
    }
    let mut out = BezPath::new();
    if v.len() < 3 {
        return out;
    }
    let n = v.len();
    if grow > 0.0 {
        let area: f64 = (0..n).map(|i| v[i].to_vec2().cross(v[(i + 1) % n].to_vec2())).sum();
        let side = if area >= 0.0 { 1.0 } else { -1.0 };
        let normal = |i: usize| {
            let d = unit(v[(i + 1) % n] - v[i]);
            Vec2::new(d.y, -d.x) * side
        };
        v = (0..n)
            .map(|i| {
                let (n1, n2) = (normal((i + n - 1) % n), normal(i));
                let den = 1.0 + n1.dot(n2);
                let m = if den > 1e-9 { (n1 + n2) / den } else { n1 };
                let m = if m.hypot() > 4.0 { m * (4.0 / m.hypot()) } else { m };
                v[i] + m * grow
            })
            .collect();
    }
    out.move_to(v[0]);
    for p in &v[1..] {
        out.line_to(*p);
    }
    out.close_path();
    out
}

/// What a writer paints for a stroke whose gradient runs along or across it.
#[derive(Clone, Debug)]
pub struct WrittenSlices {
    /// The outlines the stroke is written as, as one path (non-zero rule) to clip the slices.
    pub clip: BezPath,
    /// The slices in paint order, each with its piece of the gradient.
    pub slices: Vec<(BezPath, Paint)>,
    /// For each slice, where its piece of the gradient ([`Gradient::unrolled`]) starts and ends
    /// ([`Slice::span`]).
    pub spans: Vec<(f64, f64)>,
    /// The slices show Smooth midpoints between a swatch and another color Straight
    /// ([`Gradient::straightens`]).
    pub straightened: bool,
    /// The gradient's runs left out some of the stops along the curves of its Smooth midpoints
    /// ([`Gradient::unrolled_simplified`]).
    pub simplified: bool,
}

/// How a file writer paints stroke `st` of `bp` (filled with `rule`) when its gradient runs along
/// or across it ([`StrokeLayer::path_gradient`]), given the filled outlines it writes for the
/// stroke ([`for_writer`](super::for_writer)): [`gradient_slices`] clipped to them, in the colors on
/// screen. Where the gradient is opaque the slices overlap a little, so viewers that antialias every
/// shape show no seams. `None` without such a gradient.
pub fn written_slices(bp: &BezPath, rule: FillRule, st: &StrokeLayer, outlines: &[BezPath]) -> Option<WrittenSlices> {
    painted_slices(bp, rule, st, outlines, false, Slice::paint)
}

/// All that `outlines` paint, each filled with the non-zero rule, as one path to fill with that rule.
/// Outlines that can't be united are subpaths next to each other, as is one too thin or too complex to
/// clean up, which stays as it is and is repeated until no part of it that winds the other way can cancel
/// the cleaned ones. Two that stay as they are can still cancel where such a part of one overlaps the other.
/// An outline with a coordinate that is not finite is left out of several.
fn slices_clip(outlines: &[BezPath]) -> BezPath {
    if let [one] = outlines {
        return one.clone();
    }
    let parts: Vec<(&BezPath, PathData)> =
        outlines.iter().filter(|o| !o.elements().is_empty() && o.is_finite()).map(|o| (o, kept_region(o))).collect();
    if parts.iter().all(|(_, region)| !region.is_empty())
        && let Ok(united) = craft_pathops::try_stroke_region(outlines)
    {
        return united.to_bezpath();
    }
    // A clean region winds once around what it paints, so together they wind at most `clean` times.
    let clean = parts.iter().filter(|(_, region)| !region.is_empty()).count();
    let mut clip = BezPath::new();
    for (outline, region) in parts {
        let (mut part, copies) = if region.is_empty() { (PathData::from_bezpath(outline), clean + 1) } else { (region, 1) };
        // Where parts that wind opposite ways overlap, the non-zero rule would leave a hole.
        if part.subpaths.iter().map(SubPath::signed_area).sum::<f64>() < 0.0 {
            part.reverse();
        }
        let part = part.to_bezpath();
        for _ in 0..copies {
            clip.extend(part.iter());
        }
    }
    clip
}

/// [`written_slices`], whose colors keep their links to swatches with `in_inks`, each slice painted as
/// `paint` gives it.
fn painted_slices(
    bp: &BezPath,
    rule: FillRule,
    st: &StrokeLayer,
    outlines: &[BezPath],
    in_inks: bool,
    paint: fn(&Slice, &Gradient) -> Paint,
) -> Option<WrittenSlices> {
    let g = &st.path_gradient()?.gradient;
    let clip = slices_clip(outlines);
    let grow = if g.stops.iter().all(|s| s.opacity >= 1.0) { SLICE_GROW } else { 0.0 };
    let (mut unrolled, mut simplified) = g.unrolled_simplified(vectorcraft_color::gradient::RunColors::Shown);
    let straightened = in_inks && unrolled.straightens(g);
    if !in_inks && unrolled.straightens(g) {
        let unlinked = g.without_links();
        let (curves, fewer) = unlinked.unrolled_simplified(vectorcraft_color::gradient::RunColors::Shown);
        (unrolled, simplified) = (std::borrow::Cow::Owned(curves.into_owned()), fewer);
    }
    let (slices, spans) = gradient_slices(bp, rule, st, SLICE_TOL, SLICE_MARGIN, grow)
        .into_iter()
        .map(|s| {
            let paint = paint(&s, &unrolled);
            ((s.shape, paint), s.span)
        })
        .unzip();
    Some(WrittenSlices { clip, slices, spans, straightened, simplified })
}

/// [`written_slices`] for a stroke that a writer of inks draws under `placed`: the colors keep their
/// links to swatches, and the slices follow the stroke, and reach into their neighbors, by the same
/// lengths there as others do, however much `placed` enlarges them.
pub fn written_slices_placed(bp: &BezPath, rule: FillRule, st: &StrokeLayer, outlines: &[BezPath], placed: Affine) -> Option<WrittenSlices> {
    placed_slices(bp, rule, st, outlines, placed, Slice::paint)
}

/// [`written_slices_placed`] for a writer of inks: each slice ends in the amounts of ink the gradient
/// has there ([`Slice::paint_in_inks`]).
pub fn written_slices_in_inks(bp: &BezPath, rule: FillRule, st: &StrokeLayer, outlines: &[BezPath], placed: Affine) -> Option<WrittenSlices> {
    placed_slices(bp, rule, st, outlines, placed, Slice::paint_in_inks)
}

/// [`written_slices_placed`], each slice painted as `paint` gives it.
fn placed_slices(
    bp: &BezPath,
    rule: FillRule,
    st: &StrokeLayer,
    outlines: &[BezPath],
    placed: Affine,
    paint: fn(&Slice, &Gradient) -> Paint,
) -> Option<WrittenSlices> {
    let Some((path, large, back)) = super::outline::enlarged(bp, st, placed) else { return painted_slices(bp, rule, st, outlines, true, paint) };
    let outlines: Vec<_> = outlines.iter().map(|outline| back.inverse() * outline).collect();
    let mut written = painted_slices(&path, rule, &large, &outlines, true, paint)?;
    written.clip.apply_affine(back);
    for (shape, paint) in &mut written.slices {
        shape.apply_affine(back);
        if let Paint::Gradient(g) = paint {
            g.transform(back);
        }
    }
    Some(written)
}

/// How far before and after a sharp step between two colors (two stops at one offset, as a
/// gradient that repeats has where one run meets the next) [`mesh_marks`] puts a mesh row or
/// column, as a fraction of the gradient's length.
const STEP_GAP: f64 = 1e-4;

/// Where along gradient `g` (0 to 1) Outline Stroke's mesh puts a row or column for its stops
/// ([`Gradient::expanded_stops`]): at each stop, and for two stops at one offset (a sharp step,
/// or where a reflecting gradient turns back) also [`STEP_GAP`] before and after it, so the mesh
/// takes the color on each side.
fn mesh_marks(g: &Gradient) -> Vec<f64> {
    let offsets: Vec<f64> = g.expanded_stops().iter().map(|s| f64::from(s.0)).collect();
    let shared = |i: usize| {
        let t = offsets.get(i).copied().unwrap_or(0.0);
        let near = |j: Option<usize>| j.and_then(|j| offsets.get(j)).is_some_and(|&u| (u - t).abs() < 1e-6);
        near(i.checked_sub(1)) || near(i.checked_add(1))
    };
    let mut out = Vec::with_capacity(offsets.len() + 2);
    for (i, &t) in offsets.iter().enumerate() {
        out.push(t);
        if shared(i) {
            out.extend([(t - STEP_GAP).max(0.0), (t + STEP_GAP).min(1.0)]);
        }
    }
    out
}

/// Outline Stroke of stroke `st` of `bp` (filled with `rule`) whose gradient `g` runs along or
/// across it: a gradient mesh per subpath over all the stroke can paint there (clip it to the
/// stroke's outline), coloured as [`gradient_slices`] paint it. The gradient's stops are fitted to
/// [`MAX_MESH_STOPS`], and a subpath whose mesh would hold more than [`MAX_MESH_POINTS`] points is
/// split into meshes of fewer ribs ([`rib_pieces`]).
pub fn gradient_meshes(bp: &BezPath, rule: FillRule, st: &StrokeLayer, g: &Gradient) -> Vec<GradientMesh> {
    meshes_reserving(bp, rule, st, g, || true)
}

/// [`gradient_meshes`] for a stroke that `placed` places: the meshes are as close to the stroke
/// there as others are, however much `placed` enlarges it. `reserve` is asked for each mesh, and the
/// meshes end where it refuses one.
pub fn gradient_meshes_reserving(
    bp: &BezPath,
    rule: FillRule,
    st: &StrokeLayer,
    g: &Gradient,
    placed: Affine,
    reserve: impl FnMut() -> bool,
) -> Vec<GradientMesh> {
    let Some((path, large, back)) = super::outline::enlarged(bp, st, placed) else { return meshes_reserving(bp, rule, st, g, reserve) };
    let mut meshes = meshes_reserving(&path, rule, &large, g, reserve);
    meshes.iter_mut().for_each(|mesh| mesh.transform(back));
    meshes
}

fn meshes_reserving(bp: &BezPath, rule: FillRule, st: &StrokeLayer, g: &Gradient, mut reserve: impl FnMut() -> bool) -> Vec<GradientMesh> {
    let fitted = g.fitted(MAX_MESH_STOPS);
    let across = st.gradient_mode == StrokeGradientMode::Across;
    // Along: a column at each stop (colours are linear between columns), close enough to look smooth.
    let marks: Vec<f64> = if across { vec![] } else { mesh_marks(&fitted) };
    let max_dt = match (across, st.profile.is_some()) {
        (false, _) => MESH_STEP,
        (true, true) => PROFILE_STEP,
        (true, false) => 1.0,
    };
    // Rows across: the strip's edges, then (across) the band's left edge to its right edge with a row at each stop.
    let mut us: Vec<f64> = if across { (0..=MESH_ROWS).map(|i| i as f64 / MESH_ROWS as f64).chain(mesh_marks(&fitted)).collect() } else { vec![0.5] };
    us.sort_by(f64::total_cmp);
    us.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    let us = &us;
    let g = &*fitted;
    // The points link to a swatch only where every one of them can: a patch between a linked point and
    // an unlinked mix would print part of the ink.
    let links = g.method.is_classic()
        && g.stops.windows(2).all(|w| w[0].offset >= w[1].offset || w[0].shares_ink(&w[1]))
        && g.stops.iter().all(|s| s.plates.is_none());
    let stop = |t: f64| g.stop_at(t.clamp(0.0, 1.0) as f32);
    // A mesh is a point for each row (and its two edges) on each rib: a strip with more ribs than
    // that leaves room for is split into meshes of fewer ribs.
    let per_mesh = MAX_MESH_POINTS / (us.len() + 2);
    let mut meshes = Vec::new();
    for strip in strips(bp, rule, st, SLICE_TOL, SLICE_MARGIN, &marks, max_dt).into_iter().filter(|ribs| ribs.len() > 1) {
        for range in rib_pieces(strip.len(), per_mesh) {
            if !reserve() {
                return meshes;
            }
            let ribs = &strip[range];
            let (rows, cols) = (us.len() + 1, ribs.len() - 1);
            // Each level across: a point on each rib and the gradient position there.
            let level = |row: usize, rib: &Rib| -> (Point, f64) {
                let t = |u: f64| if across { u } else { rib.t };
                match row {
                    0 => (rib.l, t(0.0)),
                    _ if row == rows => (rib.r, t(1.0)),
                    _ if across => {
                        let (l, r) = rib.band;
                        (rib.at(l - us[row - 1] * (l + r)), us[row - 1])
                    }
                    _ => (rib.c, rib.t),
                }
            };
            let level = &level;
            let pos: Vec<Point> = (0..=rows).flat_map(|row| ribs.iter().map(move |rib| level(row, rib).0)).collect();
            let at = |row: usize, col: usize| pos[row * (cols + 1) + col];
            let mut points = Vec::with_capacity(pos.len());
            for row in 0..=rows {
                for (col, rib) in ribs.iter().enumerate() {
                    let p = at(row, col);
                    let toward = |o: Option<Point>| o.map_or(Vec2::ZERO, |o| (o - p) / 3.0);
                    let mut handles = [Vec2::ZERO; 4];
                    handles[H_RIGHT] = toward((col < cols).then(|| at(row, col + 1)));
                    handles[H_LEFT] = toward(col.checked_sub(1).map(|c| at(row, c)));
                    handles[H_DOWN] = toward((row < rows).then(|| at(row + 1, col)));
                    handles[H_UP] = toward(row.checked_sub(1).map(|r| at(r, col)));
                    let stop = stop(level(row, rib).1);
                    let mut point = MeshPoint::new(p, stop.color, stop.opacity, handles);
                    if links && let Some(swatch) = stop.swatch {
                        (point.swatch, point.tint) = (Some(swatch), stop.tint);
                    }
                    points.push(point);
                }
            }
            meshes.push(GradientMesh { rows: rows as u32, cols: cols as u32, points });
        }
    }
    meshes
}

/// The ribs (index ranges of `n`, at least two) of each mesh [`gradient_meshes`] makes of a strip:
/// at most `per_mesh` ribs each (at least two), each starting on the last rib of the one before,
/// so the meshes meet without a gap.
pub(crate) fn rib_pieces(n: usize, per_mesh: usize) -> Vec<std::ops::Range<usize>> {
    let per_mesh = per_mesh.max(2);
    (0..n.saturating_sub(1)).step_by(per_mesh - 1).map(|start| start..(start + per_mesh).min(n)).collect()
}
