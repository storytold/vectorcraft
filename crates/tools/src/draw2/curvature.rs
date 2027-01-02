//! The Curvature tool (Shift+~).
//!
//! Each click adds a point and the path curves smoothly through all points; an Alt-click adds a
//! corner point, the first point included. Alt-click or
//! double-click a point toggles it between smooth and corner; drag a point to move it; click the
//! first point to close; Backspace/Delete removes the last touched point; Esc/Enter ends the path.
//! A rubber band shows the curve to the cursor (Enable Rubber Band for Curvature Tool). Each point
//! placed or dragged snaps to Smart Guides ([`DrawSnap`]), as the Pen's anchors do. Undo takes back
//! the last edit and drawing goes on from the path as it then is, open again after the Undo of
//! closing it.
//!
//! It edits any selected path too, whatever drew it, keeping its shape except where edited
//! (#798). A click on one of its points makes that the current point (direct-selected); a drag
//! moves it and re-solves the handles of every smooth curvature-style point on the subpath
//! ([`curvature_move_reflow`]); double-click, or
//! Alt-click on any point but an end of an open path, toggles it between smooth and corner. An
//! Alt-click on an end of an open path makes it the current point without changing it, so the
//! next click goes on from it. Backspace/Delete removes the current point, the curve
//! where it was then following the remaining points ([`curvature_remove`]). A click on
//! a segment adds a smooth point there without changing the shape ([`curvature_insert`]), and a
//! drag moves the new point at once. While the current point is an end of an open path, clicks go
//! on from it ([`curvature_extend`]): the old segments keep their shape, the new ones curve
//! through the new points, and a click on the path's other end closes it. Each edit is one
//! `path.curvatureEdit`, `path.convertAnchor` or `path.removeAnchor` (one undo step).
//! Double-clicking an unselected path selects it whole for editing (inside its group or compound
//! path when it has one); a point of a selected path still toggles between smooth and corner.

use std::borrow::Cow;

use craft_geom::{Anchor, AnchorKind, BezPath, Point, SubPath, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind, Selection};

use super::{FEEDBACK, anchor_in, curvature_spline, editable_paths, end_handle, segment_in, smooth_handles};
use crate::guides::{DrawSnap, Leave, Targets};
use crate::select::past_mark;
use crate::{Action, ContinuedEnd, Cursor, DrawingSelection, Mods, Overlay, PixelOp, PointerEvent, PointerKind, Tool, ToolContext, ToolKey, drawn};

/// The command that edits a selected path.
const EDIT: &str = "path.curvatureEdit";

#[derive(Default)]
pub struct CurvatureTool {
    pts: Vec<(Point, bool)>,
    closed: bool,
    id: Option<NodeId>,
    /// The point being dragged, the pointer at the press, and whether the drag began.
    drag: Option<(Grab, Point, bool)>,
    /// Where the point of the path being drawn that the press grabbed was at the press, and the
    /// current point before the press.
    grabbed: Option<(Point, Option<usize>)>,
    /// Last touched point of the path being drawn (Backspace removes it).
    current: Option<usize>,
    hover: Option<Point>,
    /// The pointer at the last hover before snapping: the next segment's label shows beside it.
    hover_raw: Point,
    /// The document the path being drawn is in ([`ToolContext::revision`]).
    doc: Option<u64>,
    /// The undo step that created the path being drawn, recorded when first observed.
    created_step: Option<u64>,
    /// Snapshots of the path being drawn, most recently recorded last, with one per known undo
    /// step. They let the tool restore its points and flags after Undo and Redo.
    drawn: Vec<Drawn>,
    /// Whether the history moved outside the tool since the points were last read from the document.
    moved: bool,
    /// The ends the clicks on a selected path placed, the latest last. One moved before the path went
    /// on from it follows where it was placed.
    placed: Vec<Placed>,
    snap: DrawSnap,
    /// What was selected when the click that started the path being drawn came, selected again
    /// when Escape or Enter ends the path while Select Newly Drawn Objects is off
    /// ([`crate::reselect_after_drawing`]).
    before: Option<DrawingSelection>,
    /// Whether a blend turned the path being drawn when its points were last read from the canvas.
    turned: bool,
}

/// The point budget for the saved shapes in [`CurvatureTool::drawn`]. Undo back past the shapes
/// kept can end the drawing.
const MAX_DRAWN_POINTS: usize = 1_000_000;

/// A shape the tool gave the path being drawn.
#[derive(Clone, Debug, PartialEq)]
struct Drawn {
    /// Where the canvas showed each point, and whether it is a corner.
    pts: Vec<(Point, bool)>,
    closed: bool,
    /// The current point then.
    current: Option<usize>,
    /// The undo step this snapshot describes ([`ToolContext::undo_step`]), if observed by the tool.
    step: Option<u64>,
}

impl Drawn {
    /// It as the path being drawn, `id`.
    fn drawing(&self, id: NodeId) -> Drawing<'_> {
        Drawing { id, pts: Cow::Borrowed(&self.pts), closed: self.closed, current: self.current }
    }
}

/// The path being drawn as the document has it.
struct Drawing<'a> {
    id: NodeId,
    pts: Cow<'a, [(Point, bool)]>,
    closed: bool,
    current: Option<usize>,
}

impl Drawing<'_> {
    /// The point a press at `p` takes.
    fn hit_point(&self, cx: &ToolContext, p: Point) -> Option<usize> {
        let tol = cx.tol(5.0);
        self.pts.iter().position(|(q, _)| q.distance(p) <= tol)
    }
}

/// Whether `a` and `b` are the same curve but for rounding.
fn same_curve(a: &SubPath, b: &SubPath) -> bool {
    let near = |p: Point, q: Point| p.distance(q) <= 1e-6;
    a.closed == b.closed
        && a.anchors.len() == b.anchors.len()
        && a.anchors.iter().zip(&b.anchors).all(|(a, b)| near(a.p, b.p) && near(a.h_in, b.h_in) && near(a.h_out, b.h_out))
}

/// Whether `a` and `b` have the same corners, smooth points and handles, wherever those are: an uneven
/// scale bends the curve away from the one the tool draws, and keeps these.
fn same_kinds(a: &SubPath, b: &SubPath) -> bool {
    let kinds = |a: &Anchor| (a.kind, a.has_in(), a.has_out());
    a.closed == b.closed && a.anchors.len() == b.anchors.len() && a.anchors.iter().zip(&b.anchors).all(|(a, b)| kinds(a) == kinds(b))
}

/// Points with their corner flags, and which of them is the current one.
type Flagged = (Vec<(Point, bool)>, Option<usize>);

/// The point of `pts` at the place of each anchor of `sp`. `None` when an anchor is at none of them.
fn placed(sp: &SubPath, pts: &[(Point, bool)]) -> Option<Vec<usize>> {
    let at = |p: Point, i: usize| pts.get(i).is_some_and(|(q, _)| q.distance(p) <= 1e-6);
    let place = |(i, a): (usize, &Anchor)| if at(a.p, i) { Some(i) } else { (0..pts.len()).find(|&j| at(a.p, j)) };
    sp.anchors.iter().enumerate().map(place).collect()
}

/// The points of `sp`, each with the corner flag of the point of `pts` that `from` gives for it, and
/// where that leaves the `current` one.
fn flagged(sp: &SubPath, pts: &[(Point, bool)], current: Option<usize>, from: &[usize]) -> Flagged {
    let points = sp.anchors.iter().zip(from).map(|(a, &i)| (a.p, pts.get(i).is_some_and(|p| p.1))).collect();
    (points, current.and_then(|c| from.iter().position(|&i| i == c)))
}

/// Whether the anchors of `sp` are as far from its first one as the points of `pts`, in the order `from`,
/// are from theirs, all in one proportion: so a move, a turn, a mirror and an even scale leave them. With
/// `rigid` that proportion is 1.
fn alike(sp: &SubPath, pts: &[(Point, bool)], from: &[usize], rigid: bool) -> bool {
    let was: Vec<Point> = from.iter().filter_map(|&i| pts.get(i).map(|(p, _)| *p)).collect();
    let (Some(first), Some(start)) = (sp.anchors.first().map(|a| a.p), was.first().copied()) else { return false };
    let arms: Vec<(f64, f64)> = sp.anchors.iter().zip(&was).map(|(a, q)| (a.p.distance(first), q.distance(start))).collect();
    let (now, before) = arms.iter().fold((0.0, 0.0), |(now, before), (n, b)| (now + n, before + b));
    let scale = if rigid || before == 0.0 { 1.0 } else { now / before };
    arms.iter().all(|(n, b)| (n - b * scale).abs() <= 1e-6)
}

/// Whether the anchors of `sp` are the points of `pts`, in the order `from`, moved and scaled evenly, with no turn or
/// mirror.
fn resized(sp: &SubPath, pts: &[(Point, bool)], from: &[usize]) -> bool {
    let was: Vec<Point> = from.iter().filter_map(|&i| pts.get(i).map(|(p, _)| *p)).collect();
    let (Some(first), Some(start)) = (sp.anchors.first().map(|a| a.p), was.first().copied()) else { return false };
    let arms: Vec<(Vec2, Vec2)> = sp.anchors.iter().zip(&was).map(|(a, q)| (a.p - first, *q - start)).collect();
    let (now, before) = arms.iter().fold((0.0, 0.0), |(now, before), (n, b)| (now + n.hypot(), before + b.hypot()));
    before > 0.0 && arms.iter().all(|(n, b)| (*n - *b * (now / before)).hypot() <= 1e-6)
}

/// Whether the anchors of `sp` are the points of `pts`, in their order, moved and scaled along each axis. With
/// `turned` they are also turned by a quarter, so that each axis lies along the other one; a mirror that swaps
/// the axes does not count.
fn stretched(sp: &SubPath, pts: &[(Point, bool)], turned: bool) -> bool {
    // The scale from one axis of the points to an axis of the anchors.
    let fits = |was: fn(Point) -> f64, now: fn(Point) -> f64| {
        let pairs = || pts.iter().zip(sp.anchors.iter()).map(|((p, _), a)| (was(*p), now(a.p)));
        let low = pairs().min_by(|a, b| a.0.total_cmp(&b.0));
        let high = pairs().max_by(|a, b| a.0.total_cmp(&b.0));
        let ((from, to), (far, far_to)) = low.zip(high)?;
        let scale = if far > from { (far_to - to) / (far - from) } else { 0.0 };
        pairs().all(|(was, now)| (to + (was - from) * scale - now).abs() <= 1e-6).then_some(scale)
    };
    if turned {
        // A turn takes one axis to the other and that one to the opposite of the first.
        fits(|p| p.x, |p| p.y).zip(fits(|p| p.y, |p| p.x)).is_some_and(|(across, down)| across * down <= 0.0)
    } else {
        fits(|p| p.x, |p| p.x).is_some() && fits(|p| p.y, |p| p.y).is_some()
    }
}

/// The points of `sp` with the corner flags and the current point of `pts`, as many points. Anchors all at
/// places of `pts` take those of the point there. Else the path was moved, scaled or reversed: they go by
/// number, or by number from the other end, whichever draws the curve `sp` is or, after an uneven scale,
/// one with its corners and smooth points. `None` when neither does.
fn carried(sp: &SubPath, pts: &[(Point, bool)], current: Option<usize>) -> Option<Flagged> {
    if let Some(from) = placed(sp, pts) {
        return Some(flagged(sp, pts, current, &from));
    }
    let forward: Vec<usize> = (0..pts.len()).collect();
    let back: Vec<usize> = (0..pts.len()).rev().collect();
    // Flags that read the same from both ends do not tell the ends apart. The distances can, and a scale of
    // the points in their own order comes first. A quarter turn with an uneven scale comes before a reversal with
    // a turn or a mirror and a scale, and after one that keeps the size or only scales.
    let in_order = stretched(sp, pts, false) || alike(sp, pts, &forward, false);
    let from_the_end = alike(sp, pts, &back, true) || resized(sp, pts, &back);
    let reversed = !in_order && (from_the_end || !stretched(sp, pts, true) && alike(sp, pts, &back, false));
    let orders = if reversed { [back, forward] } else { [forward, back] };
    let ways = orders.map(|from| {
        let points = flagged(sp, pts, current, &from);
        let drawn = curvature_spline(&points.0, sp.closed);
        (points, drawn)
    });
    let way = ways.iter().find(|(_, drawn)| same_curve(drawn, sp)).or_else(|| ways.iter().find(|(_, drawn)| same_kinds(drawn, sp)));
    way.map(|(points, _)| points.clone())
}

/// What a press grabbed for a drag.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grab {
    /// A point of the path being drawn.
    Drawn(usize),
    /// An anchor of a selected path: (path, subpath, anchor).
    Anchor(NodeId, usize, usize),
    /// The anchor the press added on a segment of a selected path: (path, subpath, segment, t).
    Inserted(NodeId, usize, usize, f64),
}

/// The end a click on a selected path placed, while it still is that end (its subpath has as many
/// anchors as then): going on from it, it curves through its neighbours, or stays a corner when it
/// was Alt-clicked. Any other end keeps its curve.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Placed {
    id: NodeId,
    si: usize,
    start: bool,
    anchors: usize,
    corner: bool,
    /// Where the canvas showed it once the click placed it, or as the path went on from it.
    p: Point,
}

impl Placed {
    /// Whether it is an end of the same side of the same subpath as `e`.
    fn same_side(&self, e: &End) -> bool {
        (self.id, self.si, self.start) == (e.id, e.si, e.start)
    }
}

/// The current point of a selected path while it is an end of an open subpath: where clicks go on
/// from (its start with `start`), and the other end, which a click closes the subpath on.
#[derive(Clone, Copy)]
struct End {
    id: NodeId,
    si: usize,
    start: bool,
    anchors: usize,
    p: Point,
    other: Point,
}

impl End {
    /// `end` for `path.curvatureEdit`.
    fn name(&self) -> &'static str {
        if self.start { "start" } else { "end" }
    }
}

/// How the end a path goes on from bends into the new segment ([`curvature_extend`],
/// [`curvature_close`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EndCurve {
    /// The segment it ends keeps its shape: the new handle goes on along its handle, or along the
    /// curve where it has none, and with both it is smooth.
    #[default]
    Keep,
    /// Smooth through its neighbours, as [`curvature_spline`] curves a point (a point the Curvature
    /// tool placed: its segment re-curves).
    Smooth,
    /// A corner, without handles.
    Corner,
}

impl EndCurve {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "keep" => Self::Keep,
            "smooth" => Self::Smooth,
            "corner" => Self::Corner,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Keep => "keep",
            Self::Smooth => "smooth",
            Self::Corner => "corner",
        }
    }
}

/// The anchors before and after anchor `i` of `sp` (round the start of a closed one).
fn neighbours(sp: &SubPath, i: usize) -> [Option<usize>; 2] {
    let n = sp.anchors.len();
    let wrap = sp.closed && n > 1;
    let prev = if i > 0 { Some(i - 1) } else { wrap.then(|| n - 1) };
    let next = if i + 1 < n { Some(i + 1) } else { wrap.then_some(0) };
    [prev, next]
}

/// Move anchor `i` of `sp` to `q` as the Curvature tool drags a point: only the two segments at it
/// change. A smooth anchor takes the Curvature tool's own handles ([`smooth_handles`]: along the
/// circle through it and its neighbours; at an end of an open path the one [`end_handle`] into the
/// curve), each no longer than [`fit_to_tangent`] allows against the neighbor's handle on its
/// segment, so a point dragged far out narrows toward it instead of swinging wide around that
/// circle (#6192). The neighbors' handles on those segments, and a corner's own
/// handles, keep their directions, their lengths scaling with their segment's chord, so the
/// segments beyond don't move and a corner without handles keeps none.
///
/// The neighbours' tangents are not re-curved: a selected path may come from the Pen or any other
/// tool, and the local edit keeps those authored tangents. False when there is no anchor `i`.
pub fn curvature_move(sp: &mut SubPath, i: usize, q: Point) -> bool {
    move_point(sp, i, q, false)
}

/// Move an existing Curvature point and re-solve the handles of every smooth curvature-style
/// point on the whole subpath with a cubic spline through each run of them, so the whole curve
/// relaxes and far segments change too. Corners keep their kind and handles (apart from the chord
/// scaling the adjacent ones already get), and smooth points with authored Pen handles keep their
/// handles except for the adjacent smooth blend. False when there is no anchor `i`.
pub fn curvature_move_reflow(sp: &mut SubPath, i: usize, q: Point) -> bool {
    move_point(sp, i, q, true)
}

/// Whether anchor `i` of `sp` curves by the Curvature tool's own rule: a smooth point with two
/// distinct neighbours whose handles are exactly [`smooth_handles`] for them. Authored Pen
/// handles do not match and are left alone by a full reflow.
fn is_curvature_smooth(sp: &SubPath, i: usize) -> bool {
    let Some(&a) = sp.anchors.get(i) else { return false };
    let [Some(prev), Some(next)] = neighbours(sp, i) else { return false };
    if a.kind != AnchorKind::Smooth || prev == next {
        return false;
    }
    let Some((h_in, h_out)) = smooth_handles(sp.anchors[prev].p, a.p, sp.anchors[next].p) else { return false };
    let tol = 1e-6 * (1.0 + a.p.distance(a.h_in).max(a.p.distance(a.h_out)));
    a.h_in.distance(h_in) <= tol && a.h_out.distance(h_out) <= tol
}

/// Whether anchor `i` looks like a point a natural-spline reflow wrote: a smooth point with two
/// distinct neighbours whose handles run forward along one tangent, with lengths in the same
/// ratio as the adjacent chords.
fn is_spline_smooth(sp: &SubPath, i: usize) -> bool {
    let Some(&a) = sp.anchors.get(i) else { return false };
    let [Some(prev), Some(next)] = neighbours(sp, i) else { return false };
    if a.kind != AnchorKind::Smooth || prev == next {
        return false;
    }
    let left = a.p.distance(sp.anchors[prev].p);
    let right = sp.anchors[next].p.distance(a.p);
    // A spline knot between a zero-length chord has collapsed handles; the solve keeps the run
    // going through the chord floor, so do not reject the point here.
    if left <= 1e-9 || right <= 1e-9 {
        return true;
    }
    let (arm_in, arm_out) = (a.p - a.h_in, a.h_out - a.p);
    let (li, lo) = (arm_in.hypot(), arm_out.hypot());
    if !(li > 1e-9 && lo > 1e-9) {
        return false;
    }
    if arm_in.cross(arm_out).abs() > 1e-6 * li * lo || arm_in.dot(arm_out) <= 0.0 {
        return false;
    }
    (li * right - lo * left).abs() <= 1e-6 * (li * right + lo * left)
}

/// Whether the handles of anchor `a` match `(h_in, h_out)`.
fn handles_match(a: Anchor, h_in: Point, h_out: Point) -> bool {
    let tol = 1e-6 * (1.0 + a.p.distance(a.h_in).max(a.p.distance(a.h_out)));
    a.h_in.distance(h_in) <= tol && a.h_out.distance(h_out) <= tol
}

/// The runs of anchors with `flags` true, in path order, each with the fixed anchors before and
/// after it. A closed subpath wraps around; a run on an open subpath with no anchor on one side
/// is left out. Empty for a closed subpath whose anchors are all flagged (handled as one cycle).
fn style_runs(sp: &SubPath, flags: &[bool]) -> Vec<(usize, Vec<usize>, usize)> {
    let n = sp.anchors.len();
    if n == 0 || (sp.closed && (0..n).all(|i| flags.get(i).copied().unwrap_or(false))) {
        return Vec::new();
    }
    let flagged = |i: usize| flags.get(i).copied().unwrap_or(false);
    let order: Vec<usize> = if sp.closed {
        let pivot = (0..n).find(|&i| !flagged(i)).unwrap_or(0);
        (0..=n).map(|k| (pivot + k) % n).collect()
    } else {
        (0..n).collect()
    };
    let mut runs = Vec::new();
    let mut k = 0;
    while k < order.len() {
        if !flagged(order[k]) {
            k += 1;
            continue;
        }
        let start = k;
        while k < order.len() && flagged(order[k]) {
            k += 1;
        }
        if start > 0 && k < order.len() {
            runs.push((order[start - 1], order[start..k].to_vec(), order[k]));
        }
    }
    runs
}

/// Whether anchor `i` has the C2 second-derivative match of a natural cubic spline knot. A
/// zero-length adjacent chord cannot be checked and is left to the spline solve. Authored handles
/// that merely look collinear fail here, so they stay out of the free run.
fn is_spline_c2(sp: &SubPath, i: usize) -> bool {
    let Some(&a) = sp.anchors.get(i) else { return false };
    let [Some(prev), Some(next)] = neighbours(sp, i) else { return false };
    let left = a.p.distance(sp.anchors[prev].p);
    let right = sp.anchors[next].p.distance(a.p);
    if left <= 1e-9 || right <= 1e-9 {
        return true;
    }
    let bp = sp.anchors[prev];
    let bn = sp.anchors[next];
    let l2 = ((a.p - a.h_in) + (bp.h_out - a.h_in)) / (left * left);
    let r2 = ((bn.h_in - a.h_out) + (a.p - a.h_out)) / (right * right);
    let scale = l2.hypot().max(r2.hypot()).max(1.0);
    (l2 - r2).hypot() <= 1e-3 * scale
}

/// The curvature-style flags of the anchors of `sp`: points that follow the Curvature rule, and
/// points that match a natural-spline reflow of the run they are in, so later drags keep relaxing
/// the same points. Corners and authored Pen handles stay unflagged.
fn curvature_style_flags(sp: &SubPath) -> Vec<bool> {
    let n = sp.anchors.len();
    let exact: Vec<bool> = (0..n).map(|i| is_curvature_smooth(sp, i)).collect();
    let cand: Vec<bool> = (0..n).map(|i| exact[i] || is_spline_smooth(sp, i) && is_spline_c2(sp, i)).collect();
    let mut style = exact.clone();
    if n < 3 || !cand.iter().any(|&c| c) {
        return style;
    }
    // A candidate that does not match the spline of its run is an authored boundary, not a free
    // point: reject it and solve the remaining runs again until the flags stop changing.
    let mut rejected = vec![false; n];
    loop {
        let active: Vec<bool> = (0..n).map(|i| cand[i] && !rejected[i]).collect();
        let mut next = exact.clone();
        let mut changed = false;
        if sp.closed
            && active.iter().all(|&c| c)
            && let Some(handles) = spline_periodic_handles(sp)
        {
            for (i, (h_in, h_out)) in handles.into_iter().enumerate() {
                if exact[i] || handles_match(sp.anchors[i], h_in, h_out) {
                    next[i] = true;
                } else if active[i] {
                    rejected[i] = true;
                    changed = true;
                }
            }
            style = next;
            if !changed {
                break;
            }
            continue;
        }
        for (left, free, right) in style_runs(sp, &active) {
            if free.len() < 2 {
                // A single candidate has no spline span of its own; check it against the local fit.
                let j = free[0];
                if exact[j] {
                    next[j] = true;
                    continue;
                }
                let a = sp.anchors[j];
                let [Some(prev), Some(next_j)] = neighbours(sp, j) else { continue };
                if let Some((h_in, h_out)) = smooth_handles(sp.anchors[prev].p, a.p, sp.anchors[next_j].p)
                    && handles_match(a, h_in, h_out)
                {
                    next[j] = true;
                } else {
                    rejected[j] = true;
                    changed = true;
                }
                continue;
            }
            let mut knots = vec![left];
            knots.extend_from_slice(&free);
            knots.push(right);
            if let Some(handles) = spline_knot_handles(sp, &knots) {
                for (&j, (h_in, h_out)) in free.iter().zip(handles) {
                    if exact[j] || handles_match(sp.anchors[j], h_in, h_out) {
                        next[j] = true;
                    } else {
                        rejected[j] = true;
                        changed = true;
                    }
                }
            }
        }
        style = next;
        if !changed {
            break;
        }
    }
    style
}

/// Solve a tridiagonal system (`sub[i]` below, `diag[i]` on, `sup[i]` above the diagonal) for one
/// right-hand side. None when a pivot vanishes or the result is not finite.
fn solve_tridiag(sub: &[f64], diag: &[f64], sup: &[f64], rhs: &[f64]) -> Option<Vec<f64>> {
    let n = diag.len();
    if n == 0 || sub.len() != n || sup.len() != n || rhs.len() != n {
        return None;
    }
    let (mut c, mut d) = (vec![0.0; n], vec![0.0; n]);
    if !diag[0].is_finite() || diag[0].abs() <= 1e-18 {
        return None;
    }
    c[0] = sup[0] / diag[0];
    d[0] = rhs[0] / diag[0];
    for i in 1..n {
        let m = diag[i] - sub[i] * c[i - 1];
        if !m.is_finite() || m.abs() <= 1e-18 {
            return None;
        }
        c[i] = if i + 1 < n { sup[i] / m } else { 0.0 };
        d[i] = (rhs[i] - sub[i] * d[i - 1]) / m;
    }
    let mut x = vec![0.0; n];
    x[n - 1] = d[n - 1];
    for i in (0..n - 1).rev() {
        x[i] = d[i] - c[i] * x[i + 1];
    }
    x.iter().all(|v| v.is_finite()).then_some(x)
}

/// Handles `(in, out)` for the free knots of a natural cubic spline through `knots`, whose first
/// and last anchors are fixed boundaries. A boundary handle into the span (if it has one) fixes
/// the tangent there; otherwise the spline is natural there. None when a chord is too short or the
/// solve fails.
fn spline_knot_handles(sp: &SubPath, knots: &[usize]) -> Option<Vec<(Point, Point)>> {
    let n = knots.len();
    if n < 3 {
        return None;
    }
    let pts: Vec<Point> = knots.iter().map(|&i| sp.anchors[i].p).collect();
    let mut deltas: Vec<f64> = pts.windows(2).map(|w| w[0].distance(w[1])).collect();
    let span = deltas.iter().copied().fold(0.0_f64, f64::max);
    let floor = (span * 1e-6).max(1e-9);
    if deltas.iter().any(|&d| !d.is_finite()) {
        return None;
    }
    for d in &mut deltas {
        if *d <= 1e-9 {
            *d = floor;
        }
    }
    let left = (sp.anchors[knots[0]].h_out - pts[0]) * (3.0 / deltas[0]);
    let right = (pts[n - 1] - sp.anchors[knots[n - 1]].h_in) * (3.0 / deltas[n - 2]);
    let (mut sub, mut diag, mut sup) = (vec![0.0; n], vec![0.0; n], vec![0.0; n]);
    for i in 0..n {
        if i == 0 {
            diag[0] = 2.0;
            sup[0] = 1.0;
        } else if i == n - 1 {
            sub[i] = 1.0;
            diag[i] = 2.0;
        } else {
            sub[i] = deltas[i - 1];
            diag[i] = 2.0 * (deltas[i - 1] + deltas[i]);
            sup[i] = deltas[i];
        }
    }
    let solve_axis = |vals: &[f64], d0: f64, d1: f64| -> Option<Vec<f64>> {
        let mut rhs = vec![0.0; n];
        for (i, slot) in rhs.iter_mut().enumerate() {
            if i == 0 {
                *slot = 6.0 / deltas[0] * ((vals[1] - vals[0]) / deltas[0] - d0);
            } else if i == n - 1 {
                let d = deltas[n - 2];
                *slot = 6.0 / d * (d1 - (vals[n - 1] - vals[n - 2]) / d);
            } else {
                *slot = 6.0 * ((vals[i + 1] - vals[i]) / deltas[i] - (vals[i] - vals[i - 1]) / deltas[i - 1]);
            }
        }
        solve_tridiag(&sub, &diag, &sup, &rhs)
    };
    let xs: Vec<f64> = pts.iter().map(|p| p.x).collect();
    let ys: Vec<f64> = pts.iter().map(|p| p.y).collect();
    let mx = solve_axis(&xs, left.x, right.x)?;
    let my = solve_axis(&ys, left.y, right.y)?;
    let mut out = Vec::with_capacity(n - 2);
    for i in 1..n - 1 {
        let dx = (xs[i + 1] - xs[i]) / deltas[i] - deltas[i] * (2.0 * mx[i] + mx[i + 1]) / 6.0;
        let dy = (ys[i + 1] - ys[i]) / deltas[i] - deltas[i] * (2.0 * my[i] + my[i + 1]) / 6.0;
        let slope = Vec2::new(dx, dy);
        let h_out = pts[i] + slope * (deltas[i] / 3.0);
        let h_in = pts[i] - slope * (deltas[i - 1] / 3.0);
        if !(h_in.x.is_finite() && h_in.y.is_finite() && h_out.x.is_finite() && h_out.y.is_finite()) {
            return None;
        }
        out.push((h_in, h_out));
    }
    Some(out)
}

/// Handles `(in, out)` for every anchor of a closed all-curvature subpath from the periodic
/// natural cubic spline through them. None when a chord is too short or the solve fails.
fn spline_periodic_handles(sp: &SubPath) -> Option<Vec<(Point, Point)>> {
    let n = sp.anchors.len();
    if n < 3 {
        return None;
    }
    let pts: Vec<Point> = sp.anchors.iter().map(|a| a.p).collect();
    let mut deltas: Vec<f64> = (0..n).map(|i| pts[i].distance(pts[(i + 1) % n])).collect();
    let span = deltas.iter().copied().fold(0.0_f64, f64::max);
    let floor = (span * 1e-6).max(1e-9);
    if deltas.iter().any(|&d| !d.is_finite()) {
        return None;
    }
    for d in &mut deltas {
        if *d <= 1e-9 {
            *d = floor;
        }
    }
    let (mut sub, mut diag, mut sup) = (vec![0.0; n], vec![0.0; n], vec![0.0; n]);
    for i in 0..n {
        let prev = deltas[(i + n - 1) % n];
        let next = deltas[i];
        sub[i] = if i > 0 { prev } else { 0.0 };
        diag[i] = 2.0 * (prev + next);
        sup[i] = if i + 1 < n { next } else { 0.0 };
    }
    // The two corner entries of the periodic system, solved with Woodbury's formula.
    let w = deltas[n - 1];
    let e0 = {
        let mut v = vec![0.0; n];
        v[0] = 1.0;
        v
    };
    let elast = {
        let mut v = vec![0.0; n];
        v[n - 1] = 1.0;
        v
    };
    let z0 = solve_tridiag(&sub, &diag, &sup, &e0)?;
    let zl = solve_tridiag(&sub, &diag, &sup, &elast)?;
    let m2 = [[1.0 + w * z0[n - 1], w * zl[n - 1]], [w * z0[0], 1.0 + w * zl[0]]];
    let det = m2[0][0] * m2[1][1] - m2[0][1] * m2[1][0];
    if !det.is_finite() || det.abs() <= 1e-18 {
        return None;
    }
    let solve_axis = |vals: &[f64]| -> Option<Vec<f64>> {
        let mut rhs = vec![0.0; n];
        for (i, slot) in rhs.iter_mut().enumerate() {
            let prev = (i + n - 1) % n;
            let next = (i + 1) % n;
            *slot = 6.0 * ((vals[next] - vals[i]) / deltas[i] - (vals[i] - vals[prev]) / deltas[prev]);
        }
        let x0 = solve_tridiag(&sub, &diag, &sup, &rhs)?;
        let b = [w * x0[n - 1], w * x0[0]];
        let w1 = (m2[1][1] * b[0] - m2[0][1] * b[1]) / det;
        let w2 = (-m2[1][0] * b[0] + m2[0][0] * b[1]) / det;
        let x: Vec<f64> = (0..n).map(|i| x0[i] - z0[i] * w1 - zl[i] * w2).collect();
        x.iter().all(|v| v.is_finite()).then_some(x)
    };
    let xs: Vec<f64> = pts.iter().map(|p| p.x).collect();
    let ys: Vec<f64> = pts.iter().map(|p| p.y).collect();
    let mx = solve_axis(&xs)?;
    let my = solve_axis(&ys)?;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let next = (i + 1) % n;
        let prev = (i + n - 1) % n;
        let dx = (xs[next] - xs[i]) / deltas[i] - deltas[i] * (2.0 * mx[i] + mx[next]) / 6.0;
        let dy = (ys[next] - ys[i]) / deltas[i] - deltas[i] * (2.0 * my[i] + my[next]) / 6.0;
        let slope = Vec2::new(dx, dy);
        let h_out = pts[i] + slope * (deltas[i] / 3.0);
        let h_in = pts[i] - slope * (deltas[prev] / 3.0);
        if !(h_in.x.is_finite() && h_in.y.is_finite() && h_out.x.is_finite() && h_out.y.is_finite()) {
            return None;
        }
        out.push((h_in, h_out));
    }
    Some(out)
}

/// Blend anchor `j`'s handles from the old ones toward `new` by `distance`, as [`refit_neighbor`]
/// does: a nudge changes them only a little, and a drag of a handle's length or more reaches the
/// new handles.
fn blend_handles(sp: &mut SubPath, j: usize, (h_in, h_out): (Point, Point), distance: f64) {
    let old = sp.anchors[j];
    let scale = neighbor_fit(sp, j).map(|(_, s)| s).filter(|&s| s > 1e-9);
    let t = match scale {
        Some(s) => (distance / (s / 3.0)).clamp(0.0, 1.0),
        None => 1.0,
    };
    let a = &mut sp.anchors[j];
    if t >= 1.0 {
        (a.h_in, a.h_out) = (h_in, h_out);
    } else {
        a.h_in = old.h_in + (h_in - old.h_in) * t;
        a.h_out = old.h_out + (h_out - old.h_out) * t;
    }
}

/// Re-solve the handles of every curvature-style anchor of `sp` with a natural cubic spline
/// through each run of them, so moving one anchor relaxes the whole run. Fixed anchors bound the
/// runs and keep their handles; a one-point or degenerate run keeps the local rule. `moved` is the
/// dragged anchor, whose own local fit stays when a run cannot be solved. Old handles blend to the
/// spline handles by `distance`, so a tiny drag stays continuous.
fn reflow_curvature(sp: &mut SubPath, style: &[bool], moved: usize, distance: f64) {
    let n = sp.anchors.len();
    if n == 0 || !style.iter().any(|&s| s) {
        return;
    }
    let local = |sp: &mut SubPath, free: &[usize]| {
        for &j in free {
            if j == moved {
                continue;
            }
            if let Some(([h_in, h_out], _)) = neighbor_fit(sp, j) {
                blend_handles(sp, j, (h_in, h_out), distance);
            }
        }
    };
    if sp.closed && (0..n).all(|i| style.get(i).copied().unwrap_or(false)) {
        if let Some(handles) = spline_periodic_handles(sp) {
            for (i, (h_in, h_out)) in handles.into_iter().enumerate() {
                blend_handles(sp, i, (h_in, h_out), distance);
            }
            return;
        }
        local(sp, &(0..n).collect::<Vec<_>>());
        return;
    }
    for (left, free, right) in style_runs(sp, style) {
        if free.len() < 2 {
            local(sp, &free);
            continue;
        }
        let mut knots = vec![left];
        knots.extend_from_slice(&free);
        knots.push(right);
        match spline_knot_handles(sp, &knots) {
            Some(handles) => {
                for (&j, (h_in, h_out)) in free.iter().zip(handles) {
                    blend_handles(sp, j, (h_in, h_out), distance);
                }
            }
            None => local(sp, &free),
        }
    }
}

fn move_point(sp: &mut SubPath, i: usize, q: Point, reflow: bool) -> bool {
    let style = reflow.then(|| curvature_style_flags(sp));
    move_point_with_style(sp, i, q, reflow, style.as_deref())
}

fn move_point_with_style(sp: &mut SubPath, i: usize, q: Point, reflow: bool, style: Option<&[bool]>) -> bool {
    let Some(&a) = sp.anchors.get(i) else { return false };
    if reflow && a.p == q {
        return true;
    }
    let mut own = [a.h_in - a.p, a.h_out - a.p];
    let adjacent = neighbours(sp, i);
    let curvature_style: Vec<bool> = if reflow {
        match style.filter(|s| s.len() == sp.anchors.len()) {
            Some(s) => s.to_vec(),
            None => curvature_style_flags(sp),
        }
    } else {
        Vec::new()
    };
    let previous_fits = if reflow { adjacent.map(|j| j.and_then(|j| neighbor_fit(sp, j).map(|fit| (sp.anchors[j], fit)))) } else { [None, None] };
    for (side, j) in adjacent.into_iter().enumerate() {
        let Some(b) = j.and_then(|j| sp.anchors.get_mut(j)) else { continue };
        let old = a.p.distance(b.p);
        let s = if old > 1e-9 { q.distance(b.p) / old } else { 1.0 };
        let h = if side == 0 { &mut b.h_out } else { &mut b.h_in };
        *h = b.p + (*h - b.p) * s;
        own[side] *= s;
    }
    let mut m = Anchor { p: q, h_in: q + own[0], h_out: q + own[1], kind: a.kind };
    if reflow {
        sp.anchors[i] = m;
        for (j, before) in adjacent.into_iter().zip(previous_fits) {
            if let Some((j, (original, before))) = j.zip(before)
                && !curvature_style.get(j).copied().unwrap_or(false)
            {
                refit_neighbor(sp, j, original, before, a.p.distance(q));
            }
        }
    }
    if a.kind == AnchorKind::Smooth {
        match adjacent.map(|j| j.map(|j| sp.anchors[j])) {
            [Some(prev), Some(next)] => {
                if let Some((h_in, h_out)) = smooth_handles(prev.p, q, next.p) {
                    (m.h_in, m.h_out) = (fit_to_tangent(q, h_in, prev.p, prev.h_out), fit_to_tangent(q, h_out, next.p, next.h_in));
                }
            }
            // An end of an open path has one segment: its handle only, and a corner like the
            // ends `curvature_spline` makes.
            [None, Some(next)] => m = Anchor { h_out: end_handle(q, &next, true).unwrap_or(q), h_in: q, kind: AnchorKind::Corner, ..m },
            [Some(prev), None] => m = Anchor { h_in: end_handle(q, &prev, false).unwrap_or(q), h_out: q, kind: AnchorKind::Corner, ..m },
            [None, None] => {}
        }
    }
    if reflow && curvature_style.get(i).copied().unwrap_or(false) {
        // A reflowed point blends from the handles it had, moved with it, toward the spline.
        let shift = q - a.p;
        (m.h_in, m.h_out) = (a.h_in + shift, a.h_out + shift);
    }
    sp.anchors[i] = m;
    if reflow {
        reflow_curvature(sp, &curvature_style, i, a.p.distance(q));
    }
    true
}

/// Fitted handles and the chord scale around a smooth point with two distinct neighbors.
fn neighbor_fit(sp: &SubPath, i: usize) -> Option<([Point; 2], f64)> {
    let a = sp.anchors[i];
    let [Some(prev), Some(next)] = neighbours(sp, i) else { return None };
    if a.kind != AnchorKind::Smooth || prev == next {
        return None;
    }
    let (prev, next) = (sp.anchors[prev].p, sp.anchors[next].p);
    let (left, right) = (a.p.distance(prev), a.p.distance(next));
    let (short, long) = (left.min(right), left.max(right));
    let scale = if short > 1e-9 { short } else { long.max(a.h_in.distance(a.h_out)) };
    let fit = smooth_handles(prev, a.p, next).map_or([a.p; 2], |(h_in, h_out)| [h_in, h_out]);
    // A virtually collapsed segment cannot define a stable tangent. Ease toward the remaining
    // chord so the curve has the same limit from any direction at contact.
    if !(long > 1e-9 && short < long / 20.0) {
        return Some((fit, scale));
    }
    let straight = if left > right { a.p - prev } else { next - a.p };
    let blend = 1.0 - 20.0 * short / long;
    let (h_in, h_out) = (a.p.distance(fit[0]), a.p.distance(fit[1]));
    let left_length = h_in * (1.0 - blend) + left / 3.0 * blend;
    let right_length = h_out * (1.0 - blend) + right / 3.0 * blend;
    let tangent = (fit[1] - fit[0]) * (1.0 - blend) + straight * ((left + right) / (3.0 * long) * blend);
    let total = left_length + right_length;
    Some(([a.p - tangent * (left_length / total), a.p + tangent * (right_length / total)], scale))
}

/// A nudge carries each authored handle's angle and length smoothly to the new fit. An authored
/// handle may start out off the common tangent, and its angle fades independently of the other.
fn refit_neighbor(sp: &mut SubPath, i: usize, original: Anchor, (before, scale): ([Point; 2], f64), distance: f64) {
    let Some((after, _)) = neighbor_fit(sp, i) else { return };
    let p = original.p;
    let remaining = if scale > 1e-9 { (1.0 - distance / scale).max(0.0) } else { 0.0 };
    let authored_arms = [p - original.h_in, original.h_out - p];
    let authored = authored_arms[0] + authored_arms[1];
    let authored = if authored.hypot() > 1e-9 { authored } else { authored_arms[0] };
    let old_tangent = before[1] - before[0];
    let new_tangent = after[1] - after[0];
    let angle = |from: Vec2, to: Vec2| from.cross(to).atan2(from.dot(to));
    let turn = |v: Vec2, angle: f64| {
        let (sin, cos) = angle.sin_cos();
        Vec2::new(v.x * cos - v.y * sin, v.x * sin + v.y * cos)
    };
    let tangent = if old_tangent.hypot() > 1e-9 || authored.hypot() <= 1e-9 {
        turn(new_tangent / new_tangent.hypot().max(1e-9), angle(old_tangent, authored) * remaining)
    } else {
        // No fitted direction existed at the start. Blend vectors so opposite directions fade
        // through zero rather than reversing the signed angle at a half turn.
        let old = authored / authored.hypot();
        let new = new_tangent / new_tangent.hypot().max(scale / 3.0).max(1e-9);
        old * remaining + new * (1.0 - remaining)
    };
    let arm = |s: usize| {
        let (old, new, authored_length) = (p.distance(before[s]), p.distance(after[s]), authored_arms[s].hypot());
        let length = if old <= 1e-9 {
            new * (1.0 - remaining) + authored_length * remaining
        } else {
            let fold = (new / old).min(1.0);
            (new + (authored_length - old) * remaining * fold).max(0.0)
        };
        turn(tangent, angle(authored, authored_arms[s]) * remaining) * length
    };
    let a = &mut sp.anchors[i];
    (a.h_in, a.h_out) = (p - arm(0), p + arm(1));
}

/// cos 75°: [`fit_to_tangent`] shortens a handle in full up to a turn of 150°, and less toward a
/// half turn.
const FADE_HALF_TURN: f64 = 0.258_819_045_102_520_8;

/// Handle `h` of the point `q` on its segment to `b`, whose handle there is `hb`, shortened toward
/// the handle of the circular arc tangent to both handle lines: `2/3 · (1 − tan²(θ/4))` of `q`'s
/// distance `r` to where the lines meet, `θ` the turn between them. A longer handle swings the
/// segment out past `b`'s tangent line. The shortening applies in full while the lines meet at
/// least half the chord ahead of `b` and the turn is at most 150°, and fades to none as the meeting
/// point comes back to `b` or the turn nears a half turn, so the handle changes continuously as `q`
/// moves. Where `b` is on the circle [`smooth_handles`]
/// follows, the arc is the circle's and `h` is unchanged; `h` is also unchanged when `b` has no
/// handle there or the lines are parallel.
fn fit_to_tangent(q: Point, h: Point, b: Point, hb: Point) -> Point {
    let (d, t) = (h - q, hb - b);
    let (ld, lt) = (d.hypot(), t.hypot());
    let w = b - q;
    let chord = w.hypot();
    if !(ld > 1e-9 && lt > 1e-9 && chord > 1e-9) {
        return h;
    }
    let (d, t) = (d / ld, t / lt);
    let den = d.cross(t);
    if den.abs() <= 1e-12 {
        return h;
    }
    // q + r·d = b + s·t.
    let (r, s) = (w.cross(t) / den, w.cross(d) / den);
    // The curve leaves `b` along `t` and comes into `q` along −d.
    let cos_half = ((1.0 - t.dot(d)) / 2.0).clamp(0.0, 1.0).sqrt();
    // A circular arc under a half turn meets its tangents at least half its chord out. Toward a
    // half turn the lines meet ever further away, on one side or the other, and the shortening
    // fades out.
    let weight = (2.0 * s / chord).clamp(0.0, 1.0) * (cos_half / FADE_HALF_TURN).min(1.0);
    let tan2 = (1.0 - cos_half) / (1.0 + cos_half);
    let cap = 2.0 / 3.0 * (1.0 - tan2) * r.abs();
    if !(weight > 0.0 && cap.is_finite() && ld > cap) {
        return h;
    }
    q + d * (ld + (cap - ld) * weight)
}

/// Add a smooth anchor at `t` on segment `seg` of `sp` without changing its shape: the new anchor's
/// index. On a straight segment its handles lie along it, each a third of its own part of the
/// segment ([`curvature_smooth`]: a line is a circle's limit), so a drag bends the line evenly; a drag then moves it as a
/// smooth point ([`curvature_move`]). None when there is no such segment.
pub fn curvature_insert(sp: &mut SubPath, seg: usize, t: f64) -> Option<usize> {
    if seg >= sp.segment_count() {
        return None;
    }
    let line = sp.segment_is_line(seg);
    let i = sp.insert_anchor(seg, if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.5 });
    if line {
        curvature_smooth(sp, i);
    }
    Some(i)
}

/// Insert a smooth anchor at `t` on segment `seg` and drag it to `q` as one Curvature edit. The new
/// anchor joins the curvature run beside the segment when either end belongs to one, so the whole
/// run (the existing curvature points too) is solved as a cubic spline through the new point. On a
/// segment away from curvature-style points it moves as [`curvature_move`] does. Returns the new
/// anchor's index; None when there is no such segment.
pub fn curvature_insert_move(sp: &mut SubPath, seg: usize, t: f64, q: Point) -> Option<usize> {
    if seg >= sp.segment_count() {
        return None;
    }
    let n = sp.anchors.len();
    let style = curvature_style_flags(sp);
    let joins = n >= 2 && (style.get(seg).copied().unwrap_or(false) || style.get((seg + 1) % n).copied().unwrap_or(false));
    let ai = curvature_insert(sp, seg, t)?;
    if !joins {
        curvature_move(sp, ai, q);
        return Some(ai);
    }
    let mut new_style = vec![false; sp.anchors.len()];
    for (old, &flagged) in style.iter().enumerate() {
        let at = if old < ai { old } else { old + 1 };
        if let Some(slot) = new_style.get_mut(at) {
            *slot = flagged;
        }
    }
    if let Some(slot) = new_style.get_mut(ai) {
        *slot = true;
    }
    move_point_with_style(sp, ai, q, true, Some(&new_style));
    Some(ai)
}

/// Make anchor `i` of `sp` smooth as the Curvature tool curves a point: [`smooth_handles`] from its
/// neighbours, or at an end of an open path the one [`end_handle`] into the curve (no outer handle;
/// it stays a corner, as the ends [`curvature_spline`] makes). False, and `sp` unchanged, when
/// there is no anchor `i` or no direction: the neighbours coincide with it or fold back on it, or
/// an end's neighbour has no handle to take a tangent from.
pub fn curvature_smooth(sp: &mut SubPath, i: usize) -> bool {
    let at = |j: Option<usize>| j.and_then(|j| sp.anchors.get(j)).copied();
    let [prev, next] = neighbours(sp, i).map(at);
    let Some(a) = sp.anchors.get(i).copied() else { return false };
    let m = match (prev, next) {
        (Some(b), Some(c)) => smooth_handles(b.p, a.p, c.p).map(|(h_in, h_out)| Anchor { p: a.p, h_in, h_out, kind: AnchorKind::Smooth }),
        (None, Some(c)) => end_handle(a.p, &c, true).map(|h_out| Anchor { h_in: a.p, h_out, ..Anchor::corner(a.p) }),
        (Some(b), None) => end_handle(a.p, &b, false).map(|h_in| Anchor { h_in, h_out: a.p, ..Anchor::corner(a.p) }),
        (None, None) => None,
    };
    match (m, sp.anchors.get_mut(i)) {
        (Some(m), Some(x)) => {
            *x = m;
            true
        }
        _ => false,
    }
}

/// Remove anchor `i` of `sp` as the Curvature tool deletes a point: the curve where it was follows
/// the remaining points. Each neighbor that curves by the tool's rule (a smooth anchor, or an end
/// of an open path with a handle into its segment) takes new handles from its new neighbors
/// ([`smooth_handles`]; at an end, the one [`end_handle`] into the curve), and so does an end beyond
/// one of them whose handle mirrors its tangent. A corner neighbor keeps its handles' directions,
/// the one on the new segment scaled with its chord, as [`curvature_move`] scales them. With two
/// anchors left the subpath is open, and those that curve by the tool's rule lose their handles, as
/// [`curvature_spline`] draws two points as a line; a corner keeps its handles. On a path the tool
/// drew, the result is the path it draws through the remaining points, except that an Alt-clicked
/// end beside a corner without handles curves (the path stores it like any end there). False, and
/// `sp` unchanged, when there is no anchor `i`.
pub fn curvature_remove(sp: &mut SubPath, i: usize) -> bool {
    let n = sp.anchors.len();
    let Some(a) = sp.anchors.get(i).copied() else { return false };
    let closed = sp.closed;
    let is_end = |j: usize| !closed && (j == 0 || j + 1 == n);
    // An end without a handle beside a corner without handles is stored the same whether it was
    // Alt-clicked or not ([`curvature_spline`] gives it no handle either way), so it curves, as an
    // end the tool places does by default. Beside a tangent, a missing handle means a corner.
    let flags: Vec<bool> = sp
        .anchors
        .iter()
        .enumerate()
        .map(|(j, b)| {
            if !is_end(j) {
                return b.kind == AnchorKind::Smooth;
            }
            let near = sp.anchors.get(if j == 0 { 1 } else { n.saturating_sub(2) });
            b.has_in() || b.has_out() || near.is_none_or(|q| end_handle(b.p, q, j == 0).is_none())
        })
        .collect();
    let curved = |j: usize| flags.get(j).copied().unwrap_or(false);
    let [prev, next] = neighbours(sp, i);
    // A corner on both sides of the removed point: its handle on the new segment scales with it.
    if let (Some(pi), Some(ni)) = (prev, next)
        && pi != ni
    {
        for (j, other, out) in [(pi, ni, true), (ni, pi, false)] {
            let to = sp.anchors.get(other).map(|o| o.p);
            if curved(j) {
                continue;
            }
            let Some((b, to)) = sp.anchors.get_mut(j).zip(to) else { continue };
            let old = b.p.distance(a.p);
            let s = if old > 1e-9 { b.p.distance(to) / old } else { 1.0 };
            let h = if out { &mut b.h_out } else { &mut b.h_in };
            *h = b.p + (*h - b.p) * s;
        }
    }
    let mut again: Vec<usize> = [prev, next].into_iter().flatten().filter(|&j| curved(j)).collect();
    // An end beside a smooth neighbor mirrors that neighbor's tangent, which changes.
    for j in again.clone() {
        if !is_end(j) {
            again.extend(neighbours(sp, j).into_iter().flatten().filter(|&k| k != i && is_end(k) && curved(k)));
        }
    }
    sp.anchors.remove(i);
    let mut again: Vec<usize> = again.into_iter().map(|j| if j > i { j - 1 } else { j }).collect();
    again.sort_unstable();
    again.dedup();
    let m = sp.anchors.len();
    if m < 3 {
        sp.closed = false;
    }
    if !sp.closed {
        // A new end has nothing beyond it.
        if let Some(e) = sp.anchors.first_mut() {
            e.h_in = e.p;
        }
        if let Some(e) = sp.anchors.last_mut() {
            e.h_out = e.p;
        }
    }
    let end = |j: usize| !sp.closed && (j == 0 || j + 1 == m);
    let (ends, inner): (Vec<usize>, Vec<usize>) = again.into_iter().partition(|&j| end(j));
    // The inner anchors first: an end's handle mirrors its neighbor's tangent.
    for j in inner {
        let [b, c] = neighbours(sp, j).map(|k| k.and_then(|k| sp.anchors.get(k)).map(|x| x.p));
        let Some(x) = sp.anchors.get(j).map(|x| x.p) else { continue };
        let fresh = match (b, c) {
            (Some(b), Some(c)) => smooth_handles(b, x, c).map(|(h_in, h_out)| Anchor { p: x, h_in, h_out, kind: AnchorKind::Smooth }),
            _ => None,
        };
        if let Some(y) = sp.anchors.get_mut(j) {
            *y = fresh.unwrap_or_else(|| Anchor::corner(x));
        }
    }
    for j in ends {
        let first = j == 0;
        let near = if first { sp.anchors.get(1) } else { j.checked_sub(1).and_then(|k| sp.anchors.get(k)) }.copied();
        let Some(x) = sp.anchors.get(j).map(|x| x.p) else { continue };
        // Two points are a line.
        let h = near.filter(|_| m >= 3).and_then(|q| end_handle(x, &q, first)).unwrap_or(x);
        if let Some(y) = sp.anchors.get_mut(j) {
            *y = if first { Anchor { h_out: h, ..Anchor::corner(x) } } else { Anchor { h_in: h, ..Anchor::corner(x) } };
        }
    }
    true
}

/// Go on from an end of the open subpath `sp` (its start with `start`) to a new end at `p`; the old
/// end bends into the new segment as `how` says. The new end has no handle on the outer side and,
/// unless it is a `corner` (Alt-clicked), the one [`end_handle`] into the curve, so its segment
/// curves as the last one of a path drawn from scratch does.
pub fn curvature_extend(sp: &mut SubPath, start: bool, p: Point, how: EndCurve, corner: bool) {
    if start {
        sp.reverse();
    }
    bend_last(sp, p, how);
    let mut end = Anchor::corner(p);
    if let (false, Some(old)) = (corner, sp.anchors.last()) {
        end.h_in = end_handle(p, old, false).unwrap_or(p);
    }
    sp.anchors.push(end);
    if start {
        sp.reverse();
    }
}

/// Close the open subpath `sp` from its end (its start with `start`): that end bends into the
/// closing segment as `how` says, and the other keeps its curve.
pub fn curvature_close(sp: &mut SubPath, start: bool, how: EndCurve) {
    if start {
        sp.reverse();
    }
    if let (Some(first), Some(last)) = (sp.anchors.first().map(|a| a.p), sp.anchors.last().map(|a| a.p)) {
        bend_last(sp, first, how);
        sp.reverse();
        bend_last(sp, last, EndCurve::Keep);
        sp.reverse();
        sp.closed = true;
    }
    if start {
        sp.reverse();
    }
}

/// Bend the last anchor of `sp` into a new segment on to `to`, as `how` says.
fn bend_last(sp: &mut SubPath, to: Point, how: EndCurve) {
    let prev = sp.anchors.len().checked_sub(2).and_then(|j| sp.anchors.get(j)).copied();
    let Some(e) = sp.anchors.last_mut() else { return };
    match how {
        EndCurve::Corner => e.retract(),
        EndCurve::Smooth => match prev.and_then(|b| smooth_handles(b.p, e.p, to)) {
            Some((h_in, h_out)) => *e = Anchor { p: e.p, h_in, h_out, kind: AnchorKind::Smooth },
            // Nothing before it, or no direction: the new point has no handle yet for an end
            // handle to aim at, so the segment stays straight (two points are a line).
            None => e.retract(),
        },
        EndCurve::Keep => {
            // The way the curve comes in: from its handle, or else the segment's tangent there.
            let back = if e.has_in() { Some(e.h_in) } else { prev.map(|b| if b.h_out.distance(e.p) > 1e-9 { b.h_out } else { b.p }) };
            let d = back.map_or(Vec2::ZERO, |b| e.p - b);
            let l = d.hypot();
            e.h_out = if l > 1e-9 { e.p + d * (e.p.distance(to) / 3.0 / l) } else { e.p };
            if e.has_in() && e.has_out() {
                e.kind = AnchorKind::Smooth;
            }
        }
    }
}

/// Subpath `si` of `id`, a selected path the tool edits, where the canvas draws it.
fn subpath<'a>(cx: &ToolContext<'a>, id: NodeId, si: usize) -> Option<Cow<'a, SubPath>> {
    if !editable_paths(cx).any(|e| e == id) {
        return None;
    }
    drawn::subpath(cx.doc, id, si)
}

/// The current point of a selected path: its one direct-selected anchor (path, subpath, anchor).
fn current_point(cx: &ToolContext) -> Option<(NodeId, usize, usize)> {
    let mut sets = cx.selection.anchors.iter().filter(|(_, set)| !set.is_empty());
    let (&id, set) = sets.next()?;
    if set.len() != 1 || sets.next().is_some() {
        return None;
    }
    let &(si, ai) = set.first()?;
    subpath(cx, id, si).filter(|sp| ai < sp.anchors.len()).map(|_| (id, si, ai))
}

/// The current point while it is an end of an open subpath.
fn current_end(cx: &ToolContext) -> Option<End> {
    let (id, si, ai) = current_point(cx)?;
    if cx.selection.pen_endpoint.0 == Some((id, (si, ai))) {
        return None;
    }
    let sp = subpath(cx, id, si)?;
    let n = sp.anchors.len();
    let (first, last) = (sp.anchors.first()?.p, sp.anchors.last()?.p);
    if sp.closed || (ai > 0 && ai + 1 < n) {
        return None;
    }
    // A one-anchor subpath goes on from its end.
    let start = ai == 0 && n > 1;
    let (p, other) = if start { (first, last) } else { (last, first) };
    Some(End { id, si, start, anchors: n, p, other })
}

/// The topmost editable path under `p`, with the part of a compound path at `p`: the path a
/// double-click selects. None where the art under `p` is not a path (or a compound path's part).
fn path_under(cx: &ToolContext, p: Point) -> Option<NodeId> {
    let hit = vectorcraft_doc::hit::hit_test(cx.doc, p, cx.double_click_hit_options())?;
    let path = vectorcraft_doc::hit::compound_part_hit(cx.doc, hit.leaf, p, cx.pick_tol()).unwrap_or(hit.leaf);
    let editable = cx.doc.editable();
    let is_path = cx.doc.node(path).is_some_and(|n| matches!(n.kind, NodeKind::Path { guide: false, .. }));
    (is_path && editable(path) && crate::in_isolation(cx.doc, cx.isolation, path)).then_some(path)
}

/// Make anchor `(id, si, ai)` the current point.
fn select_point((id, si, ai): (NodeId, usize, usize)) -> Action {
    Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[si, ai]], "mode": "set"}))
}

/// Delete anchor `(id, si, ai)` of a selected path, the curve where it was following the remaining
/// points ([`curvature_remove`]).
fn delete_point((id, si, ai): (NodeId, usize, usize)) -> Action {
    Action::Exec("path.removeAnchor".into(), json!({"id": id.0, "subpath": si, "anchor": ai, "curvature": true}))
}

/// Toggle anchor `(id, si, ai)` of a selected path between smooth and corner. An end of an open
/// path counts as smooth while it has a handle into its segment (the ends the tool curves are
/// corners with one handle).
fn toggle(cx: &ToolContext, (id, si, ai): (NodeId, usize, usize)) -> Option<Action> {
    let sp = subpath(cx, id, si)?;
    let a = sp.anchors.get(ai)?;
    let smooth = if open_end(&sp, ai) { a.has_in() || a.has_out() } else { a.kind == AnchorKind::Smooth };
    let to = if smooth { "corner" } else { "smooth" };
    let params = json!({"id": id.0, "subpath": si, "anchor": ai, "to": to});
    Some(Action::Exec("path.convertAnchor".into(), drawn::on_canvas(cx, [id], params)))
}

/// Whether anchor `ai` is an end of the open subpath `sp`.
fn open_end(sp: &SubPath, ai: usize) -> bool {
    !sp.closed && (ai == 0 || ai + 1 == sp.anchors.len())
}

/// Snap targets for dragging anchors `anchors` of subpath `si` of `id` (the rest of the path
/// pulls).
fn hold_targets(snap: &mut DrawSnap, cx: &ToolContext, id: NodeId, si: usize, anchors: &[usize]) {
    let sel = Selection { objects: vec![id], anchors: [(id, anchors.iter().map(|&ai| (si, ai)).collect())].into(), ..Selection::default() };
    snap.hold(cx, || Targets::for_anchor_drag(cx.snap_art(), &sel));
}

/// How near a press picks a point.
fn point_tol(cx: &ToolContext) -> f64 {
    cx.tol(5.0).max(cx.point_tol())
}

impl CurvatureTool {
    /// The path being drawn, if it is still the single selected object and has the points the tool
    /// gave it. After Undo or Redo those are the points of an earlier or later shape.
    fn drawing(&self, cx: &ToolContext) -> Option<Drawing<'_>> {
        let id = self.id?;
        if cx.selection.objects != [id] {
            return None;
        }
        let pd = cx.doc.node(id)?.path_data()?;
        if pd.subpaths.len() != 1 {
            return None;
        }
        // A drag goes on with the points it began with.
        if self.moved && self.drag.is_none() {
            return self.drawing_after_edit(cx, id);
        }
        (pd.anchor_count() == self.pts.len()).then(|| Drawing { id, pts: Cow::Borrowed(&self.pts), closed: self.closed, current: self.current })
    }

    /// The path being drawn, `id`, after an edit, Undo or Redo outside the tool. A known step with
    /// matching topology supplies the corner flags and current point, and the document supplies
    /// the positions. Other steps are matched by geometry: the points left of the path as it was come
    /// before the shapes it had earlier, whose curve can be the same with other flags.
    fn drawing_after_edit(&self, cx: &ToolContext, id: NodeId) -> Option<Drawing<'_>> {
        if self.doc != Some(cx.revision.0) || self.creation_undone(cx) {
            return None;
        }
        let sp = drawn::subpath(cx.doc, id, 0)?;
        // A transform can change the curve's handles, and different flags can draw the same curve.
        if let Some(d) = self.drawn.iter().rev().find(|d| d.step == Some(cx.undo_step) && d.closed == sp.closed && d.pts.len() == sp.anchors.len()) {
            let by_number = || flagged(&sp, &d.pts, d.current, &(0..d.pts.len()).collect::<Vec<_>>());
            let (pts, current) = carried(&sp, &d.pts, d.current).unwrap_or_else(by_number);
            return Some(Drawing { id, pts: Cow::Owned(pts), closed: sp.closed, current });
        }
        let is_path = |pts: &[(Point, bool)], closed: bool| {
            closed == sp.closed && pts.len() == sp.anchors.len() && same_curve(&curvature_spline(pts, closed), &sp)
        };
        // An edit that left the shape alone, such as a new color.
        if is_path(&self.pts, self.closed) {
            return Some(Drawing { id, pts: Cow::Borrowed(&self.pts), closed: self.closed, current: self.current });
        }
        // Points were removed, or the path was reversed: those left keep their flags.
        if let Some(from) = placed(&sp, &self.pts).filter(|from| !from.is_empty()) {
            let (pts, current) = flagged(&sp, &self.pts, self.current, &from);
            if is_path(&pts, sp.closed) {
                return Some(Drawing { id, pts: Cow::Owned(pts), closed: sp.closed, current });
            }
        }
        if let Some(d) = self.drawn.iter().rev().find(|d| is_path(&d.pts, d.closed)) {
            return Some(d.drawing(id));
        }
        // The same points elsewhere: the path was moved, turned, evenly scaled or reversed. Any two points
        // draw a line whatever their flags are, so an earlier line counts only at its own length, or when Undo
        // went back to it.
        let count = sp.anchors.len();
        let undone = |d: &Drawn| cx.step_undone.zip(d.step).is_some_and(|(undone, step)| undone(step));
        let left = self.drawn.iter().rev().find(|d| !undone(d));
        let is_line = |d: &Drawn| {
            count == self.pts.len()
                || count > 2
                || left.is_some_and(|left| std::ptr::eq(left, d))
                || alike(&sp, &d.pts, &[0, 1][..count.min(2)], true)
        };
        for d in self.drawn.iter().rev().filter(|d| d.pts.len() == count && is_line(d)) {
            if let Some((pts, current)) = carried(&sp, &d.pts, d.current).filter(|(pts, _)| is_path(pts, d.closed)) {
                return Some(Drawing { id, pts: Cow::Owned(pts), closed: d.closed, current });
            }
        }
        if count != self.pts.len() {
            return None;
        }
        let (pts, current) = carried(&sp, &self.pts, self.current).or_else(|| self.converted(&sp))?;
        Some(Drawing { id, pts: Cow::Owned(pts), closed: sp.closed, current })
    }

    /// The points of `sp`, as many as the path being drawn has, when most of them are in their places: the
    /// others were moved and turned into corners or smooth points, which their anchors tell. An end keeps
    /// its flag, as its anchor does not always tell it.
    fn converted(&self, sp: &SubPath) -> Option<Flagged> {
        let last = sp.anchors.len().saturating_sub(1);
        let stays = |(a, (q, _)): &(&Anchor, &(Point, bool))| a.p.distance(*q) <= 1e-6;
        if sp.anchors.iter().zip(&self.pts).filter(stays).count() * 2 <= sp.anchors.len() {
            return None;
        }
        let flag = |(i, (a, (q, corner))): (usize, (&Anchor, &(Point, bool)))| {
            let told = a.p.distance(*q) > 1e-6 && (sp.closed || (i != 0 && i != last));
            (a.p, if told { a.kind != AnchorKind::Smooth } else { *corner })
        };
        Some((sp.anchors.iter().zip(&self.pts).enumerate().map(flag).collect(), self.current))
    }

    /// Whether Undo took back the click that started the path being drawn.
    fn creation_undone(&self, cx: &ToolContext) -> bool {
        self.created_step.zip(cx.step_undone).is_some_and(|(step, undone)| undone(step))
    }

    /// The object being drawn ([`Self::drawing`]).
    fn active(&self, cx: &ToolContext) -> Option<NodeId> {
        self.drawing(cx).map(|d| d.id)
    }

    /// Takes the points of the path being drawn from the document after an edit, Undo or Redo outside
    /// the tool, so that drawing goes on from the path as it is, and notes the undo step and the
    /// current point the path has now.
    fn follow_history(&mut self, cx: &ToolContext) {
        if self.drag.is_some() {
            return;
        }
        if self.moved {
            // Another object has the id of the path that Undo removed, so Redo cannot bring it back.
            if self.creation_undone(cx) && self.id.is_some_and(|id| cx.doc.node(id).is_some()) {
                self.reset();
                return;
            }
            let Some(Drawing { pts, closed, current, .. }) = self.drawing(cx) else { return };
            let pts = pts.into_owned();
            (self.pts, self.closed, self.current) = (pts, closed, current);
        } else if self.active(cx).is_none() {
            return;
        }
        self.created_step.get_or_insert(cx.undo_step);
        self.remember(Some(cx.undo_step));
        self.moved = false;
    }

    /// Records the current shape for an observed undo step or an edit about to be applied. Updates
    /// an existing record for the same known step and drops the oldest shapes past
    /// [`MAX_DRAWN_POINTS`].
    fn remember(&mut self, step: Option<u64>) {
        if step.is_some() {
            // With no intervening history change, this observation replaces the pending snapshot.
            // After Undo the pending shape can still be needed for Redo.
            if !self.moved && self.drawn.last().is_some_and(|d| d.step.is_none()) {
                self.drawn.pop();
            }
            if let Some(d) = self.drawn.last_mut().filter(|d| d.step == step && d.closed == self.closed && d.pts == self.pts) {
                d.current = self.current;
                return;
            }
            if let Some(i) = self.drawn.iter().rposition(|d| d.step == step) {
                self.drawn.remove(i);
            }
        }
        self.drawn.push(Drawn { pts: self.pts.clone(), closed: self.closed, current: self.current, step });
        let mut kept = 0;
        let fits = self.drawn.iter().rev().take_while(|d| {
            kept += d.pts.len();
            kept <= MAX_DRAWN_POINTS
        });
        let over = self.drawn.len() - fits.count().max(1);
        self.drawn.drain(..over);
    }

    /// Gives the path being drawn the tool's points, as one undo step, and then notes the step
    /// ([`Tool::notify`]).
    fn draw(&mut self, cx: &ToolContext) -> Vec<Action> {
        self.remember(None);
        let done = if self.id.is_some() { "drawn" } else { "created" };
        vec![Action::Exec("path.curvature".into(), self.params(cx)), Action::Notify(done.into())]
    }

    /// Turns point `i` of the path being drawn into a corner, or a corner into a smooth point, as one
    /// undo step also when the curve stays the same: two points draw a line whatever they are.
    fn toggle_corner(&mut self, cx: &ToolContext, i: usize) -> Vec<Action> {
        self.pts[i].1 = !self.pts[i].1;
        let mut out = self.draw(cx);
        if let Some(Action::Exec(_, params)) = out.first_mut() {
            params["cornerToggled"] = json!(true);
        }
        out
    }

    /// Takes the points of the path being drawn, `id`, from where the canvas shows them when a blend
    /// turns it, or did before: a point placed can change that turn.
    fn follow_turn(&mut self, cx: &ToolContext, id: NodeId) {
        let turned = !vectorcraft_doc::hit::drawn_transforms(cx.doc, [id]).is_empty();
        if !std::mem::replace(&mut self.turned, turned) && !turned {
            return;
        }
        let Some(sp) = subpath(cx, id, 0) else { return };
        for ((at, _), a) in self.pts.iter_mut().zip(&sp.anchors) {
            *at = a.p;
        }
    }

    /// The params of `path.curvature` for the path being drawn, whose points are where the canvas
    /// shows them.
    fn params(&self, cx: &ToolContext) -> Value {
        let pts = self.pts.iter().map(|(p, c)| json!({"x": p.x, "y": p.y, "corner": c})).collect();
        let mut v = json!({"points": null, "closed": self.closed});
        v["points"] = Value::Array(pts);
        if let Some(id) = self.id {
            v["id"] = json!(id.0);
            v = drawn::on_canvas(cx, [id], v);
        }
        v
    }

    /// Where the point that a press at `p` takes is: one of the path being drawn ([`Drawing::hit_point`]),
    /// or with none an anchor of a selected path ([`Self::press_selected`]).
    fn point_under(&self, cx: &ToolContext, p: Point) -> Option<Point> {
        if let Some(d) = self.drawing(cx) {
            return d.hit_point(cx, p).and_then(|i| d.pts.get(i)).map(|(at, _)| *at);
        }
        let (id, si, ai) = anchor_in(cx, editable_paths(cx), p, point_tol(cx))?;
        subpath(cx, id, si)?.anchors.get(ai).map(|a| a.p)
    }

    fn reset(&mut self) {
        self.pts.clear();
        self.closed = false;
        self.id = None;
        self.drag = None;
        self.current = None;
        self.doc = None;
        self.created_step = None;
        self.drawn.clear();
        self.moved = false;
        self.placed.clear();
        self.snap.clear();
        self.before = None;
        self.turned = false;
    }

    /// Ends the path being drawn: with Select Newly Drawn Objects off, the action that selects again
    /// what was selected before it ([`crate::reselect_after_drawing`]). None for a closed path, which
    /// ended when it closed.
    fn finish_path(&self, cx: &ToolContext) -> Option<Action> {
        // During a drag the selection it began with decides, not the one its preview made.
        let restored = cx.cancel_selection.filter(|_| self.drag.is_some_and(|d| d.2)).map(|restored| restored());
        let cx = &ToolContext { selection: restored.as_ref().unwrap_or(cx.selection), ..*cx };
        let drawn = self.drawing(cx).filter(|d| !d.closed)?.id;
        crate::reselect_after_drawing(cx, self.before.clone()?, drawn, None)
    }

    /// The path the next click goes on (left out of the snap targets, its anchors still pulling)
    /// and the segment to it: the path being drawn, or the selected one whose end is current.
    fn leave(&self, cx: &ToolContext) -> Option<(NodeId, Leave)> {
        match self.drawing(cx) {
            Some(d) => d.pts.last().map(|(p, _)| (d.id, Leave::segment(cx, *p, false).without_contact())),
            None => current_end(cx).map(|e| (e.id, Leave::segment(cx, e.p, false).without_contact())),
        }
    }

    /// How end `e` bends into the next segment: as [`Placed`] says for the end the last click
    /// placed, or for one an earlier click placed that Undo made the end again, else it keeps its
    /// curve.
    fn how(&self, e: &End) -> EndCurve {
        match self.placed_end(e) {
            Some(pl) if pl.corner => EndCurve::Corner,
            Some(_) => EndCurve::Smooth,
            None => EndCurve::Keep,
        }
    }

    /// The point a click placed that is end `e` now.
    fn placed_end(&self, e: &End) -> Option<Placed> {
        let last = self.placed.len().saturating_sub(1);
        let is_end = |i: usize, pl: &Placed| pl.same_side(e) && pl.anchors == e.anchors && (i == last || pl.p.distance(e.p) <= 1e-6);
        self.placed.iter().enumerate().rev().find(|&(i, pl)| is_end(i, pl)).map(|(_, pl)| *pl)
    }

    /// Notes that a click placed a point at `p` past end `e`, a corner with `corner`.
    fn note_placed(&mut self, e: &End, p: Point, corner: bool) {
        // A drag or a nudge may have moved the last end placed, on either side.
        let far = End { start: !e.start, p: e.other, other: e.p, ..*e };
        let moved = [*e, far].map(|end| self.placed_end(&end).filter(|pl| pl.p != end.p).map(|pl| Placed { p: end.p, ..pl }));
        // Undo can bring back either end of this subpath with as many anchors as now or fewer.
        self.placed.retain(|pl| (pl.id, pl.si) == (e.id, e.si) && pl.anchors <= e.anchors);
        self.placed.extend(moved.into_iter().flatten());
        self.placed.push(Placed { id: e.id, si: e.si, start: e.start, anchors: e.anchors + 1, corner, p });
    }

    /// A press on a selected path the tool isn't drawing: on the other end of the open path going
    /// on (without Alt it closes), on a point, anywhere while an end is current (the path goes on), or on a
    /// segment. None elsewhere: a new path starts.
    fn press_selected(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Option<Vec<Action>> {
        let (p, tol) = (ev.pos, point_tol(cx));
        let end = current_end(cx);
        // An Alt-click on the other end makes it current instead (below).
        if let Some(e) = end.filter(|e| !ev.mods.alt && e.anchors >= 3 && p.distance(e.other) <= tol) {
            let how = self.how(&e);
            let v = json!({"id": e.id.0, "subpath": e.si, "op": "close", "end": e.name(), "from": how.name()});
            return Some(vec![Action::Exec(EDIT.into(), drawn::on_canvas(cx, [e.id], v))]);
        }
        if let Some(hit) = anchor_in(cx, editable_paths(cx), p, tol) {
            let mut out = vec![select_point(hit)];
            let (id, si, ai) = hit;
            if ev.mods.alt {
                // On an end of an open path the path goes on from it; any other point toggles.
                if !subpath(cx, id, si).is_some_and(|sp| open_end(&sp, ai)) {
                    out.extend(toggle(cx, hit));
                }
                return Some(out);
            }
            hold_targets(&mut self.snap, cx, id, si, &[ai]);
            self.drag = Some((Grab::Anchor(id, si, ai), p, false));
            return Some(out);
        }
        if let Some(e) = end {
            let q = self.snap.press(cx, p, &[e.id], Some(&Leave::segment(cx, e.p, false).without_contact()));
            let how = self.how(&e);
            self.note_placed(&e, q, ev.mods.alt);
            let v = json!({"id": e.id.0, "subpath": e.si, "op": "extend", "end": e.name(), "x": q.x, "y": q.y, "from": how.name(), "corner": ev.mods.alt});
            return Some(vec![Action::Exec(EDIT.into(), drawn::on_canvas(cx, [e.id], v))]);
        }
        let (id, si, seg, t) = segment_in(cx, editable_paths(cx), p, tol)?;
        let n = subpath(cx, id, si)?.anchors.len().max(1);
        hold_targets(&mut self.snap, cx, id, si, &[seg, (seg + 1) % n]);
        self.drag = Some((Grab::Inserted(id, si, seg, t), p, true));
        let v = json!({"id": id.0, "subpath": si, "op": "insert", "segment": seg, "t": t, "reflow": true});
        Some(vec![Action::Begin("Curvature".into()), Action::Preview(EDIT.into(), drawn::on_canvas(cx, [id], v))])
    }
}

impl Tool for CurvatureTool {
    fn id(&self) -> &'static str {
        "curvature"
    }
    fn busy(&self) -> bool {
        self.drag.is_some()
    }
    /// The object a new point snaps to, or with Alt the path whose end a press goes on from: a plain press
    /// on that end selects and moves the point. None during a press.
    fn hover_object(&self, cx: &ToolContext, p: Point, mods: Mods) -> Option<crate::HoverTarget> {
        let (snapped, tol) = (self.snap.hover_object(cx, p), point_tol(cx));
        if self.busy() || (snapped.is_none() && !self.snap.may_have_anchor_near(cx, p, tol)) {
            return None;
        }
        let end = || anchor_in(cx, editable_paths(cx), p, tol).map(|(id, ..)| id);
        crate::pen::placed_or_continued(self.cursor(cx, p, mods), snapped, || if mods.alt { end() } else { None })
    }
    /// The draft continues from its last anchor. Outside a draft, it continues from the selected end.
    fn continued_end(&self, cx: &ToolContext) -> Option<ContinuedEnd> {
        if let Some(drawing) = self.drawing(cx) {
            let &(other, _) = drawing.pts.first()?;
            return (!drawing.closed).then_some(ContinuedEnd { path: drawing.id, subpath: 0, other });
        }
        current_end(cx).map(|end| ContinuedEnd { path: end.id, subpath: end.si, other: end.other })
    }
    fn hover_ended(&mut self, _cx: &ToolContext) {
        if self.drag.is_none() {
            self.hover = None;
            self.snap.clear();
        }
    }
    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let p = ev.pos;
        self.follow_history(cx);
        let active = self.active(cx);
        if active.is_none() && self.id.is_some() && matches!(ev.kind, PointerKind::Down) {
            self.reset();
        }
        if let Some(id) = active.filter(|_| self.drag.is_none()) {
            self.follow_turn(cx, id);
        }
        match ev.kind {
            PointerKind::Move => {
                let (on, from) = self.leave(cx).unzip();
                self.hover = Some(self.snap.hover(cx, p, on.as_slice(), from.as_ref()));
                self.hover_raw = p;
                // A press on a point takes it, not the whole pixel beside it.
                if cx.smart_guides
                    && cx.snaps_to_pixel(PixelOp::Drawing)
                    && let Some(at) = self.point_under(cx, p)
                {
                    self.snap.label(at, "anchor");
                }
                vec![]
            }
            PointerKind::Down => {
                if let Some(id) = active {
                    if let Some(i) = self.drawing(cx).and_then(|d| d.hit_point(cx, p)) {
                        let was_current = self.current.replace(i);
                        if ev.mods.alt {
                            return self.toggle_corner(cx, i);
                        }
                        if i == 0 && !self.closed && self.pts.len() >= 3 {
                            // Closing finishes the path.
                            let reselect = self.finish_path(cx);
                            self.closed = true;
                            return self.draw(cx).into_iter().chain(reselect).collect();
                        }
                        // The point dragged and the curve through it move: the rest pull.
                        hold_targets(&mut self.snap, cx, id, 0, &[i]);
                        self.drag = Some((Grab::Drawn(i), p, false));
                        self.grabbed = self.pts.get(i).map(|pt| (pt.0, was_current));
                        return vec![];
                    }
                    if !self.closed {
                        let from = self.leave(cx).map(|l| l.1);
                        let p = self.snap.press(cx, p, &[id], from.as_ref());
                        self.pts.push((p, ev.mods.alt));
                        self.current = Some(self.pts.len() - 1);
                        return self.draw(cx);
                    }
                }
                if let Some(out) = self.press_selected(cx, ev) {
                    return out;
                }
                // A press on an unselected path away from its anchors does not start new art over
                // it: a double-click selects the path, and a transient press is dropped there.
                let on_unselected_path = path_under(cx, p).filter(|id| !cx.selection.contains(*id)).is_some_and(|id| {
                    !cx.doc
                        .node(id)
                        .and_then(|n| n.path_data())
                        .is_some_and(|pd| pd.subpaths.iter().flat_map(|sp| &sp.anchors).any(|a| a.p.distance(p) <= point_tol(cx)))
                });
                if on_unselected_path {
                    self.snap.clear();
                    self.hover = None;
                    return vec![];
                }
                // Start a new path.
                self.reset();
                self.before = Some(DrawingSelection::new(cx.doc, cx.selection.clone()));
                self.doc = Some(cx.revision.0);
                let p = self.snap.press(cx, p, &[], None);
                self.pts.push((p, ev.mods.alt));
                self.current = Some(0);
                self.draw(cx)
            }
            PointerKind::Drag => {
                let Some((grab, start, began)) = self.drag else { return vec![] };
                let mut out = vec![];
                if !began {
                    if p.distance(start) < cx.tol(3.0) {
                        return out;
                    }
                    out.push(Action::Begin("Curvature".into()));
                    self.drag = Some((grab, start, true));
                }
                let p = self.snap.drag(cx, p, None);
                out.push(match grab {
                    Grab::Drawn(i) => {
                        if let Some(pt) = self.pts.get_mut(i) {
                            pt.0 = p;
                        }
                        Action::Preview("path.curvature".into(), self.params(cx))
                    }
                    Grab::Anchor(id, si, ai) => {
                        let params = json!({"id": id.0, "subpath": si, "op": "move", "anchor": ai, "x": p.x, "y": p.y, "reflow": true});
                        Action::Preview(EDIT.into(), drawn::on_canvas(cx, [id], params))
                    }
                    Grab::Inserted(id, si, seg, t) => {
                        let params = json!({"id": id.0, "subpath": si, "op": "insert", "segment": seg, "t": t, "x": p.x, "y": p.y, "reflow": true});
                        Action::Preview(EDIT.into(), drawn::on_canvas(cx, [id], params))
                    }
                });
                out
            }
            PointerKind::Up => {
                self.snap.clear();
                self.hover = None;
                match self.drag.take() {
                    Some((grab, _, true)) => {
                        // Undo during the drag can leave this shape available to Redo.
                        if matches!(grab, Grab::Drawn(_)) {
                            self.remember(None);
                        }
                        vec![Action::Commit]
                    }
                    _ => vec![],
                }
            }
            PointerKind::DoubleClick => {
                if active.is_none() {
                    if let Some(hit) = anchor_in(cx, editable_paths(cx), p, point_tol(cx)) {
                        return toggle(cx, hit).into_iter().collect();
                    }
                    // An unselected path is selected whole for editing; a selected path away from its
                    // points keeps its selection. Any transient press state from the clicks is dropped.
                    let path = path_under(cx, p).filter(|id| !cx.selection.contains(*id));
                    if let Some(id) = path {
                        self.reset();
                        return vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))];
                    }
                    return vec![];
                }
                let Some(i) = self.drawing(cx).and_then(|d| d.hit_point(cx, p)) else { return vec![] };
                self.toggle_corner(cx, i)
            }
            PointerKind::TripleClick => vec![],
        }
    }
    fn notify(&mut self, cx: &ToolContext, what: &str) {
        if what == "created" && cx.selection.objects.len() == 1 {
            self.id = Some(cx.selection.objects[0]);
        }
        if matches!(what, "created" | "drawn") {
            self.follow_history(cx);
        }
    }
    /// An edit, Undo or Redo outside the tool can give the path being drawn other points: the tool
    /// reads them from the document, and drawing goes on from there.
    fn history_moved(&mut self) {
        self.moved = self.id.is_some();
    }
    /// A path being drawn: Escape ends it.
    fn ends_on_escape(&self, cx: &ToolContext) -> bool {
        self.active(cx).is_some()
    }
    fn claims_key(&self, cx: &ToolContext, key: ToolKey) -> bool {
        matches!(key, ToolKey::Backspace | ToolKey::Delete)
            && self.drag.is_none()
            && self.drawing(cx).map_or_else(|| current_point(cx).is_some(), |d| d.pts.len() > 1)
    }
    /// A dropped press does not end the path being drawn, as Escape would: a point it grabbed
    /// goes back to where it was at the press, and the current point to the one before the press.
    fn drop_press(&mut self, _cx: &ToolContext) -> Vec<Action> {
        if let (Some((Grab::Drawn(i), _, _)), Some((at, current))) = (self.drag.take(), self.grabbed.take())
            && let Some(pt) = self.pts.get_mut(i)
        {
            pt.0 = at;
            self.current = current;
        }
        self.snap.clear();
        vec![]
    }
    fn key(&mut self, cx: &ToolContext, key: ToolKey, _m: Mods) -> Vec<Action> {
        self.follow_history(cx);
        match key {
            ToolKey::Escape | ToolKey::Enter => {
                let dragging = self.drag.is_some_and(|d| d.2);
                let drawing = self.active(cx).is_some();
                let reselect = self.finish_path(cx);
                self.reset();
                if dragging {
                    return std::iter::once(Action::Cancel).chain(reselect).collect();
                }
                // A selected path's current point goes: clicks no longer go on from it.
                if drawing || current_point(cx).is_none() {
                    return reselect.into_iter().collect();
                }
                vec![Action::Exec("select.set".into(), json!({"ids": crate::json_ids(&cx.selection.objects)}))]
            }
            ToolKey::Backspace | ToolKey::Delete if self.claims_key(cx, key) => {
                let Some(id) = self.active(cx) else {
                    return current_point(cx).map(delete_point).into_iter().collect();
                };
                self.follow_turn(cx, id);
                let i = self.current.unwrap_or(self.pts.len() - 1).min(self.pts.len() - 1);
                self.pts.remove(i);
                if self.pts.len() < 3 {
                    self.closed = false;
                }
                self.current = None;
                self.draw(cx)
            }
            _ => vec![],
        }
    }
    fn deactivate(&mut self, cx: &ToolContext) -> Vec<Action> {
        let dragging = self.drag.is_some_and(|d| d.2);
        // The history may have moved since the last event, which the tool is not told of here.
        if self.doc.is_some() {
            self.history_moved();
        }
        let reselect = self.finish_path(cx);
        self.reset();
        let commit = dragging.then_some(Action::Commit);
        commit.into_iter().chain(reselect).collect()
    }
    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let mut o = self.snap.guides().to_vec();
        // The rubber band preference hides only the preview curve; Measurement Labels decides the readout.
        let idle = self.drag.is_none();
        let band = cx.curvature_rubber_band;
        let mut bp = BezPath::new();
        let Some(drawing) = self.drawing(cx) else {
            // The curve on from the current end of a selected path: its last segment and the next.
            if idle
                && let (Some(e), Some(h)) = (current_end(cx), self.hover)
                && let Some(sp) = subpath(cx, e.id, e.si)
            {
                if band {
                    let n = sp.anchors.len();
                    let near = if e.start {
                        sp.anchors.iter().take(2).rev().map(Anchor::reversed).collect()
                    } else {
                        sp.anchors.iter().skip(n.saturating_sub(2)).copied().collect()
                    };
                    let mut tail = SubPath::new(near, false);
                    curvature_extend(&mut tail, false, h, self.how(&e), false);
                    tail.to_bezpath_into(&mut bp);
                    o.push(Overlay::Path { path: bp, color: FEEDBACK, width: 1.0, dashed: false });
                }
                if cx.measurement_labels && e.p.distance(h) > 1e-9 {
                    o.push(Overlay::Measure { p: past_mark(cx, self.hover_raw), text: cx.segment_measure_label(e.p, h) });
                }
            }
            return o;
        };
        if idle
            && !drawing.closed
            && let Some(h) = self.hover
        {
            if band {
                let mut pts = drawing.pts.to_vec();
                pts.push((h, false));
                curvature_spline(&pts, false).to_bezpath_into(&mut bp);
                o.push(Overlay::Path { path: bp, color: FEEDBACK, width: 1.0, dashed: false });
            }
            if let Some((from, _)) = drawing.pts.last()
                && cx.measurement_labels
                && from.distance(h) > 1e-9
            {
                o.push(Overlay::Measure { p: past_mark(cx, self.hover_raw), text: cx.segment_measure_label(*from, h) });
            }
        }
        for (i, (p, _)) in drawing.pts.iter().enumerate() {
            o.push(Overlay::CurvePoint { p: *p, color: FEEDBACK, filled: Some(i) == drawing.current, size: 6.0 });
        }
        o
    }
    fn cursor(&self, cx: &ToolContext, p: Point, m: Mods) -> Cursor {
        if let Some(d) = self.drawing(cx) {
            return match d.hit_point(cx, p) {
                Some(0) if !d.closed && d.pts.len() >= 3 => Cursor::PenClose,
                Some(_) if m.alt => Cursor::PenConvert,
                Some(_) => Cursor::Move,
                None => Cursor::Curvature,
            };
        }
        let tol = point_tol(cx);
        let end = current_end(cx);
        if !m.alt && end.is_some_and(|e| e.anchors >= 3 && p.distance(e.other) <= tol) {
            return Cursor::PenClose;
        }
        if let Some((id, si, ai)) = anchor_in(cx, editable_paths(cx), p, tol) {
            return if subpath(cx, id, si).is_some_and(|sp| open_end(&sp, ai)) {
                Cursor::PenContinue
            } else if m.alt {
                Cursor::PenConvert
            } else {
                Cursor::Move
            };
        }
        if end.is_none() && segment_in(cx, editable_paths(cx), p, tol).is_some() {
            return Cursor::PenAdd;
        }
        Cursor::Curvature
    }
}

#[cfg(test)]
mod tests;
