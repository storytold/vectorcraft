//! Width tool (Shift+W).
//!
//! Hovering a stroked path shows a hollow width-point diamond with the stroke's width at that
//! spot. Dragging outward from the path creates (or, on an existing width point's handle end,
//! edits) a width point — symmetric by default, Alt changes only the side being dragged.
//! With Smart Guides on, a new, moved or copied point snaps at a visible crossing,
//! and a handle snaps where a path crosses its normal. Locked paths can guide either edit.
//! Alt+Shift-clicking a stroked path adds a width point at that spot with the stroke's current
//! width without opening a dialog. Dragging
//! a width point's centre slides it along the path; Alt-dragging the centre slides a copy; dropping
//! either onto another width point makes a discontinuous point (the width steps there). Alt pressed
//! or released during the center drag of a single point switches between the two, also when it
//! changes after the last drag sample (the release takes one more sample). A drag that moves several
//! points together (both halves of a discontinuous point among them), a copy of one of several
//! selected points and a drag of a closed stroke's seam point keep the mode of the press. Shift-click
//! adds width points to the selection (or takes them out), and dragging one of several selected
//! points moves or widens them all. Double-clicking a stroke opens Width Point Edit (the
//! `widthPoint` dialog), editing a hit point or creating one on confirmation; on one of several
//! selected points it edits all of them (`indices`). Delete/Backspace removes the selected width
//! points.
//!
//! Gestures preview `stroke.widthPoint.set {id, t, left, right, index?}` (side widths in points),
//! `stroke.widthPoint.copy {id, index, t}` or, for several points, `stroke.widthProfile.set {ids,
//! points}`, and commit on release; Delete runs `stroke.widthPoint.remove {id, indices}`.
//!
//! Escape deselects the selected width points and sends no command.
//!
//! A compound path's stroke is the compound's: its members are edited through it, and the width
//! points show on every subpath of the stroke (one profile runs along each). The cursor says what a
//! drag does: add a width point on a stroke, or move or widen the one under it.
//!
//! On a closed stroke the profile's points at t = 0 and t = 1 sit at one place, the seam. While
//! they have the same widths they show as one point, and they do not show while both have the
//! stroke's own weight, as they do when the first width point creates the profile.
//!
//! With Show a Start Arrow with the Width Tool on ([`ToolContext::width_start_arrow`], off by
//! default), each closed subpath of a selected or hovered stroke with a width profile shows a
//! triangle outside the stroke's edge where the profile starts. Dragging it previews
//! `stroke.widthProfile.setStart {id, start}`, and Shift snaps it to anchors and eighths of the
//! subpath. With the preference off the triangle is not drawn and takes no clicks or drags, except
//! that a drag under way finishes, and a start set before still applies.
//!
//! A stroke drawn with an Art, Pattern or Calligraphic brush is edited like a plain one, and an edit
//! makes the brush follow the width points. The handles and drags measure from the stroke's weight, and
//! the brush's art widens by the same factor from its own size. A stroke drawn with a Scatter or Bristle brush is left
//! alone, as a width profile does not change it: a press or a
//! double-click on it sends no command and shows why in the status bar ([`KEEPS_SIZE`]). Without
//! Shift, the press or double-click deselects the width points, and the cursor over it offers no
//! edit. Its width points selected before it took the brush show no handles, and Delete,
//! Backspace and Escape do what they do with no width points selected.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::hit::fill_contains;
use craft_geom::kurbo::{Line, ParamCurve, ParamCurveArclen, ParamCurveNearest, PathSeg, Shape};
use craft_geom::{BezPath, FillRule, Point, Rect, SubPath, Vec2};
use serde_json::json;
use vectorcraft_brush::Brush;
use vectorcraft_doc::hit::HitOptions;
use vectorcraft_doc::{Document, NodeId, NodeKind, StrokeAlign, StrokeLayer, WidthProfile, normalize_profile_start};

use super::pathutil::{eval_fraction, eval_fraction_side, fraction_at, left_normal, nearest_fraction, seg_lengths, tangent};
use super::{BLUE, diamond};
use crate::guides::{SnapScope, Targets};
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, ScreenFrame, Tool, ToolContext, ToolKey};

/// Width points closer than this (in t) are at the same place (the two sides of a discontinuous
/// point).
const SAME_T: f64 = 1e-6;

/// Whether selected place `a` and width point place `b` are the same point: within [`SAME_T`], or
/// both at the seam of a closed stroke (`seam`), one at the start and one at the end.
fn same_selection_place(a: f64, b: f64, seam: bool) -> bool {
    (a - b).abs() <= SAME_T || (seam && a.min(b) <= SAME_T && 1.0 - a.max(b) <= SAME_T)
}

/// Where the pointer is relative to a stroked path.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spot {
    /// The object whose stroke it is (a compound path for its members).
    owner: NodeId,
    /// The path under the pointer.
    id: NodeId,
    sub: usize,
    /// Fraction along the subpath.
    t: f64,
    p: Point,
    /// Left normal.
    n: Vec2,
    /// Side widths (points) at `t`.
    left: f64,
    right: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    /// Change widths; `Some(left?)` = only one side (Alt).
    Width(Option<bool>),
    /// Slide along the path.
    Move,
    /// Slide a copy along the path (Alt-drag the centre).
    Copy,
}

/// A width point as the tool shows it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct WPoint {
    index: usize,
    t: f64,
    /// On-path point and left normal.
    p: Point,
    n: Vec2,
    /// Side widths (points).
    left: f64,
    right: f64,
}

/// Several selected width points dragged together.
#[derive(Clone, Debug, PartialEq)]
struct Group {
    /// The profile's points when the drag began.
    points: Vec<(f64, f64, f64)>,
    /// Which of them move.
    moving: Vec<usize>,
    /// The seam positions that stay fixed during this drag, captured before the preview.
    fixed: Vec<f64>,
    /// The stroke's half weight.
    half: f64,
    /// A closed stroke whose profile has a smooth seam ([`WidthProfile::smooth_seam`]): the points
    /// stay clear of the seam pair, which follows the curve through them.
    smooth: bool,
}

impl Group {
    /// Where a point slid to `t` stops at the ends of the profile.
    fn stop(&self, t: f64) -> f64 {
        let inset = if self.smooth { WidthProfile::SEAM_INSET } else { 0.0 };
        t.clamp(inset, 1.0 - inset)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Drag {
    /// Where the dragged point started (`t`, widths); `p` and `n` follow a slide.
    spot: Spot,
    index: Option<usize>,
    mode: Mode,
    left: f64,
    right: f64,
    t: f64,
    /// Unwrapped cumulative displacement (`t` - `spot.t`) for `Mode::Move` on closed paths, so
    /// grouped moves crossing `profile_start` (or the seam) do not jump by `+-1.0`.
    move_dt: f64,
    /// Last raw subpath fraction `0..1` and point along `sp`, so opposite-edge jumps do not
    /// masquerade as seam crossings even after clamping `spot.p`.
    path_t: f64,
    path_p: Point,
    group: Option<Group>,
    /// The other width points of the subpath when the drag began, which a slid point snaps onto.
    others: Vec<WPoint>,
    /// Where the press landed, so sub-threshold pointer jitter on an Alt+Shift-click stays a click.
    press: Point,
    /// Alt+Shift press on a stroke spot with no existing width point: clicking commits a marker at
    /// `spot.t` with its sampled widths instead of opening a dialog.
    add_on_click: bool,
    /// Even the unsnapped position is occupied, so an unindexed preview would replace the point.
    blocks_new_point: bool,
    moved: bool,
    /// The seam point of a closed stroke: it keeps its place, so a drag of its center does not
    /// slide it.
    fixed: bool,
    /// A drag of one width point's center: Alt pressed or released during it switches between
    /// sliding the point (`Mode::Move`) and sliding a copy (`Mode::Copy`). A group move, a copy of
    /// one of several selected points and the seam point of a closed stroke keep the mode the press
    /// gave them ([`WidthTool::switches_with_alt`]).
    live_alt: bool,
    /// The profile when the drag began, if the widths ran round the path ([`runs_round`]). Each
    /// preview starts from it, whatever the one before it left on the stroke.
    round: Option<WidthProfile>,
}

impl Drag {
    /// The planned group profile, shared by the preview and release selection.
    fn group_points(&self) -> Option<Vec<(f64, f64, f64)>> {
        let g = self.group.as_ref()?;
        let (dt, dl, dr) = (self.move_dt, (self.left - self.spot.left) / g.half, (self.right - self.spot.right) / g.half);
        let mut pts: Vec<(f64, f64, f64)> = g
            .points
            .iter()
            .enumerate()
            .map(|(i, &(t, l, r))| match (g.moving.contains(&i), self.mode) {
                (true, Mode::Move) => (g.stop(t + dt), l, r),
                (true, _) => (t, (l + dl).max(0.0), (r + dr).max(0.0)),
                (false, _) => (t, l, r),
            })
            .collect();
        pts.sort_by(|a, b| a.0.total_cmp(&b.0));
        if g.smooth {
            WidthProfile::snap_seam(&mut pts);
        }
        Some(pts)
    }

    /// Alt, pressed or released at any time during a center drag that switches with it
    /// ([`Self::live_alt`]), makes the drag a copy or a move again, as Alt does for a move with
    /// the Selection tool ([`ToolContext::drag_copies`]).
    fn follow_alt(&mut self, cx: &ToolContext, alt: bool) {
        if self.live_alt {
            self.mode = if self.copies(cx, alt) { Mode::Copy } else { Mode::Move };
        }
    }

    /// Whether a center drag that switches with Alt copies with Alt down or up (`alt`).
    fn copies(&self, cx: &ToolContext, alt: bool) -> bool {
        cx.drag_copies(alt, self.moved && self.mode == Mode::Copy)
    }

    fn apply_width(&mut self, cx: &ToolContext, snap: &WidthSnap, p: Point, side: Option<bool>) {
        let Spot { owner, p: center, n, .. } = self.spot;
        let mut off = (p - center).dot(n);
        // The handle travels on the normal even when the pointer wanders off it. Projecting
        // a free snap back to the normal would miss a sloping path.
        let end = center + n * off;
        // Keep the search on this side of the stroke. In particular, crossing the centre
        // with Alt held must still let the dragged side shrink to zero.
        let arm = n * (off.signum() * cx.snap_tol());
        let from = if off.abs() < cx.snap_tol() { center } else { end - arm };
        if off != 0.0
            && let Some(q) = snap.crossing(cx, owner, PathSeg::Line(Line::new(from, end + arm)), end, Some(center))
        {
            off = (q - center).dot(n);
        }
        match side {
            None => {
                self.left = off.abs();
                self.right = off.abs();
            }
            Some(true) => self.left = off.max(0.0),
            Some(false) => self.right = (-off).max(0.0),
        }
    }
}

/// The draggable starting-point indicator of a closed stroked path's width profile.
#[derive(Clone, Copy, Debug, PartialEq)]
struct StartHandle {
    owner: NodeId,
    id: NodeId,
    sub: usize,
    /// Current starting fraction `0..1` along the closed subpath.
    start: f64,
    /// Point on the subpath at `start`.
    p: Point,
    /// Unit tangent pointing along the subpath direction at `start`.
    tan: Vec2,
    /// Left normal at `start`.
    n: Vec2,
    /// Left side half-width (points) at profile `t = 0.0`.
    left: f64,
}

impl StartHandle {
    /// Triangle tip, placed just outside the left stroke edge pointing at `self.p`.
    fn tip(&self, cx: &ToolContext) -> Point {
        self.p + self.n * (self.left + cx.tol(7.0))
    }

    /// Visual centre of the elongated triangle, used for hit testing.
    fn center(&self, cx: &ToolContext) -> Point {
        self.tip(cx) + self.n * cx.tol(6.5)
    }

    /// Triangle vertices `[tip, base_back, base_front]`, placed just outside the left stroke edge
    /// pointing at `self.p`.
    fn triangle(&self, cx: &ToolContext) -> [Point; 3] {
        let tip = self.tip(cx);
        let base = tip + self.n * cx.tol(13.0);
        let half_w = cx.tol(4.0);
        [tip, base - self.tan * half_w, base + self.tan * half_w]
    }

    /// Push the elongated starting-point triangle (and, while hovered/dragged, a dashed guide to
    /// `self.p` and two opposite arrows along the path).
    fn push_overlays(&self, cx: &ToolContext, hovered: bool, dragging: bool, out: &mut Vec<Overlay>) {
        let [tip, b1, b2] = self.triangle(cx);
        let fill = if hovered || dragging { [BLUE[0], BLUE[1], BLUE[2], 235] } else { [255, 255, 255, 235] };
        out.push(Overlay::Highlight { quad: [tip, b1, b2, b2], color: fill });
        let mut tri = BezPath::new();
        tri.move_to(tip);
        tri.line_to(b1);
        tri.line_to(b2);
        tri.close_path();
        out.push(Overlay::Path { path: tri, color: BLUE, width: if hovered || dragging { 1.8 } else { 1.0 }, dashed: false });
        if hovered || dragging {
            out.push(Overlay::Line { a: self.p, b: tip, color: BLUE, dashed: true });
            let mid = tip + self.n * cx.tol(8.5);
            for dir in [-1.0_f64, 1.0_f64] {
                let u = self.tan * dir;
                let a = mid + u * cx.tol(6.5);
                let b = mid + u * cx.tol(15.5);
                out.push(Overlay::Line { a, b, color: BLUE, dashed: false });
                let mut head = BezPath::new();
                head.move_to(b - u * cx.tol(3.5) + self.n * cx.tol(3.0));
                head.line_to(b);
                head.line_to(b - u * cx.tol(3.5) - self.n * cx.tol(3.0));
                out.push(Overlay::Path { path: head, color: BLUE, width: 1.6, dashed: false });
            }
            if !dragging {
                out.push(Overlay::HoverText { center: self.center(cx), radius: cx.tol(10.0), text: "Drag to move width profile start point" });
            }
        }
    }
}

fn unit_vec(v: Vec2) -> Vec2 {
    let len = v.hypot();
    if len > 1e-12 && len.is_finite() { v / len } else { Vec2::new(1.0, 0.0) }
}

fn nearest_fraction_continued(
    sp: &SubPath,
    target: Point,
    prior_start: f64,
    prior_p: Point,
    branch_tol: f64,
) -> Option<(usize, f64, Point, Vec2, f64)> {
    let global = nearest_fraction(&craft_geom::PathData::single(sp.clone()), target)?;
    let lens = seg_lengths(sp);
    let total: f64 = lens.iter().sum();
    if total <= 1e-12 {
        return Some(global);
    }
    let arc_dist = |a: f64, b: f64| {
        let d = (a - b).abs();
        (if sp.closed { d.min(1.0 - d) } else { d }) * total
    };
    let step = prior_p.distance(target);
    let max_arc = (step * 2.0 + branch_tol).min(0.25 * total);
    if arc_dist(prior_start, global.1) <= max_arc {
        return Some(global);
    }
    let center = prior_start.rem_euclid(1.0) * total;
    let mut best: Option<(f64, Point, Vec2, f64)> = None;
    let mut walked = 0.0;
    for (i, &len) in lens.iter().enumerate() {
        if len <= 1e-12 {
            continue;
        }
        let seg_start = walked;
        let seg_end = walked + len;
        walked = seg_end;
        let seg = sp.segment(i);
        let closed_shifts = [-total, 0.0, total];
        let open_shifts = [0.0];
        let shifts: &[f64] = if sp.closed { &closed_shifts } else { &open_shifts };
        for &shift in shifts {
            let win_lo = center - max_arc + shift;
            let win_hi = center + max_arc + shift;
            let lo = seg_start.max(win_lo);
            let hi = seg_end.min(win_hi);
            if hi <= lo + 1e-12 {
                continue;
            }
            let t0 = seg.inv_arclen((lo - seg_start).clamp(0.0, len), 1e-4);
            let t1 = seg.inv_arclen((hi - seg_start).clamp(0.0, len), 1e-4);
            if t1 <= t0 + 1e-12 {
                continue;
            }
            let sub = seg.subsegment(t0..t1);
            let nr = sub.nearest(target, 1e-9);
            let seg_t = (t0 + (t1 - t0) * nr.t).clamp(0.0, 1.0);
            let q = seg.eval(seg_t);
            let d = q.distance(target);
            if d <= branch_tol && best.is_none_or(|b| d < b.3) {
                let t = fraction_at(sp, i, seg_t);
                best = Some((t, q, tangent(&seg, seg_t), d));
            }
        }
    }
    if let Some((t, q, tan, d)) = best {
        return Some((0, t, q, tan, d));
    }
    Some(global)
}

fn endpoint_side(closed: bool, t: f64) -> Option<bool> {
    if !closed {
        None
    } else if t <= 1e-9 {
        Some(false)
    } else if t >= 1.0 - 1e-9 {
        Some(true)
    } else {
        None
    }
}

fn seg_index_at_fraction(lens: &[f64], total: f64, frac: f64) -> usize {
    let mut target = frac.rem_euclid(1.0) * total;
    for (i, &len) in lens.iter().enumerate() {
        if target <= len || i + 1 == lens.len() {
            return i;
        }
        target -= len;
    }
    0
}

/// True only when a `> 0.5` fraction step moves across the closed path's `0`/`1` seam (adjacent
/// opening/closing segments whose wrapped arc matches the chord distance) rather than jumping
/// straight across a thin shape to a nonadjacent opposite edge.
fn crosses_closed_seam(sp: &SubPath, prev_t: f64, next_t: f64, chord: f64) -> bool {
    let lens = seg_lengths(sp);
    let total: f64 = lens.iter().sum();
    if total <= 1e-12 || lens.is_empty() {
        return false;
    }
    let seg_n = lens.len();
    let mut edge_of = vec![0usize; seg_n];
    let mut last_live: Option<usize> = None;
    let mut cur_edge = 0usize;
    for k in 0..seg_n {
        if lens[k] <= 1e-12 {
            edge_of[k] = cur_edge;
            continue;
        }
        if let Some(prev) = last_live {
            let prev_tan = unit_vec(tangent(&sp.segment(prev), 1.0));
            let next_tan = unit_vec(tangent(&sp.segment(k), 0.0));
            if prev_tan.dot(next_tan) < 1.0 - 1e-4 {
                cur_edge += 1;
            }
        }
        edge_of[k] = cur_edge;
        last_live = Some(k);
    }
    let (s0, s1) = (seg_index_at_fraction(&lens, total, prev_t), seg_index_at_fraction(&lens, total, next_t));
    let (e0, e1) = (edge_of[s0], edge_of[s1]);
    let edge_sum = |range: std::ops::Range<usize>| range.filter(|&k| edge_of[k] != e0 && edge_of[k] != e1).map(|k| lens[k]).sum::<f64>();
    let between_len: f64 = if s0 == s1 || e0 == e1 || (s0 == 0 && s1 + 1 == seg_n) || (s1 == 0 && s0 + 1 == seg_n) {
        0.0
    } else if prev_t > next_t {
        edge_sum(s0 + 1..seg_n) + edge_sum(0..s1)
    } else {
        edge_sum(0..s0) + edge_sum(s1 + 1..seg_n)
    };
    let adjacent = seg_n <= 2 || between_len <= 0.5 * chord + 1e-6;
    let wrap_arc = (1.0 - (next_t - prev_t).abs()) * total;
    adjacent && wrap_arc <= 4.5 * chord + 1e-6
}

fn point_to_seg_dist(p: Point, a: Point, b: Point) -> f64 {
    let ab = b - a;
    let len2 = ab.hypot2();
    if len2 <= 1e-12 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

fn point_to_tri_dist(p: Point, [a, b, c]: [Point; 3]) -> f64 {
    let cross = |o: Point, u: Point, v: Point| (u - o).cross(v - o);
    let (c0, c1, c2) = (cross(a, b, p), cross(b, c, p), cross(c, a, p));
    let inside = (c0 >= 0.0 && c1 >= 0.0 && c2 >= 0.0) || (c0 <= 0.0 && c1 <= 0.0 && c2 <= 0.0);
    if inside {
        return 0.0;
    }
    point_to_seg_dist(p, a, b).min(point_to_seg_dist(p, b, c)).min(point_to_seg_dist(p, c, a))
}

fn snap_start_fraction(sp: &SubPath, t: f64) -> f64 {
    let circ = |a: f64, b: f64| {
        let d = (a - b).abs();
        d.min(1.0 - d)
    };
    let lens = seg_lengths(sp);
    let total: f64 = lens.iter().sum();
    let mut best = 0.0;
    let mut best_d = circ(t, 0.0);
    let mut consider = |c: f64| {
        let d = circ(t, c);
        if d < best_d {
            best = c;
            best_d = d;
        }
    };
    if total > 1e-12 {
        let mut acc = 0.0;
        for len in &lens {
            consider((acc / total).clamp(0.0, 1.0));
            acc += len;
        }
    }
    for k in 0..8 {
        consider(k as f64 / 8.0);
    }
    best
}

fn subpath_control_bounds(sp: &SubPath) -> Option<Rect> {
    let mut r: Option<Rect> = None;
    for a in &sp.anchors {
        for pt in [a.p, a.h_in, a.h_out] {
            let b = Rect::from_points(pt, pt);
            r = Some(r.map_or(b, |acc| acc.union(b)));
        }
    }
    r
}

fn rect_holds(r: Rect, q: Point) -> bool {
    r.x0 <= q.x && q.x <= r.x1 && r.y0 <= q.y && q.y <= r.y1
}

enum ShapeBvh {
    Leaf(usize, usize),
    Split { bounds: Rect, left: Box<ShapeBvh>, right: Box<ShapeBvh> },
}

fn build_shape_bvh(items: &mut [(Rect, &SubPath)], start: usize, end: usize) -> ShapeBvh {
    let bounds = items[start..end].iter().map(|(r, _)| *r).reduce(|a, b| a.union(b)).unwrap_or(Rect::ZERO);
    if end - start <= 8 {
        return ShapeBvh::Leaf(start, end);
    }
    let mid = start + (end - start) / 2;
    let x_axis = bounds.width() >= bounds.height();
    items[start..end].select_nth_unstable_by(mid - start, |a, b| {
        let ca = if x_axis { a.0.x0 + a.0.x1 } else { a.0.y0 + a.0.y1 };
        let cb = if x_axis { b.0.x0 + b.0.x1 } else { b.0.y0 + b.0.y1 };
        ca.total_cmp(&cb)
    });
    let left = Box::new(build_shape_bvh(items, start, mid));
    let right = Box::new(build_shape_bvh(items, mid, end));
    ShapeBvh::Split { bounds, left, right }
}

/// BVH-indexed owner shape so Inside/Outside left-reach probes touch only enclosing subpaths.
struct OwnerFillIndex<'a> {
    rule: FillRule,
    items: Vec<(Rect, &'a SubPath)>,
    root: ShapeBvh,
}

impl<'a> OwnerFillIndex<'a> {
    fn new(doc: &'a Document, owner: NodeId) -> Option<Self> {
        let n = doc.node(owner)?;
        let (rule, mut items) = match &n.kind {
            NodeKind::Path { path, rule, .. } => {
                let items = path.subpaths.iter().filter_map(|sp| subpath_control_bounds(sp).map(|r| (r, sp))).collect();
                (*rule, items)
            }
            NodeKind::Compound { children, rule } => {
                let mut items = Vec::new();
                for c in children {
                    if let Some(p) = c.path_data() {
                        items.extend(p.subpaths.iter().filter_map(|sp| subpath_control_bounds(sp).map(|r| (r, sp))));
                    }
                }
                (*rule, items)
            }
            _ => return None,
        };
        if items.is_empty() {
            return None;
        }
        let len = items.len();
        let root = build_shape_bvh(&mut items, 0, len);
        Some(Self { rule, items, root })
    }

    fn collect(&self, node: &ShapeBvh, q: Point, out: &mut BezPath) {
        match node {
            ShapeBvh::Leaf(start, end) => {
                for (r, sp) in &self.items[*start..*end] {
                    if rect_holds(*r, q) {
                        sp.to_bezpath_into(out);
                    }
                }
            }
            ShapeBvh::Split { bounds, left, right } => {
                if rect_holds(*bounds, q) {
                    self.collect(left, q, out);
                    self.collect(right, q, out);
                }
            }
        }
    }

    fn contains(&self, q: Point, scratch: &mut BezPath) -> bool {
        scratch.truncate(0);
        self.collect(&self.root, q, scratch);
        !scratch.elements().is_empty() && fill_contains(scratch, self.rule, q)
    }

    fn collect_ray_cuts(&self, node: &ShapeBvh, ray: Line, ray_box: Rect, (guide_p, guide_n, max_reach): (Point, Vec2, f64), cuts: &mut Vec<f64>) {
        let overlaps = |b: Rect| b.x1 >= ray_box.x0 && b.x0 <= ray_box.x1 && b.y1 >= ray_box.y0 && b.y0 <= ray_box.y1;
        match node {
            ShapeBvh::Leaf(start, end) => {
                let perp = Vec2::new(-guide_n.y, guide_n.x);
                for (r, sp) in &self.items[*start..*end] {
                    if !overlaps(*r) {
                        continue;
                    }
                    for i in 0..sp.segment_count() {
                        let seg = sp.segment(i);
                        for hit in PathSeg::Cubic(seg).intersect_line(ray) {
                            if (-1e-7..=1.0 + 1e-7).contains(&hit.line_t) {
                                cuts.push((hit.line_t * max_reach).clamp(0.0, max_reach));
                            }
                        }
                        for end_pt in [seg.p0, seg.p3] {
                            let delta = end_pt - guide_p;
                            if delta.dot(perp).abs() <= 1e-5 {
                                let along = delta.dot(guide_n);
                                if (-1e-7..=max_reach + 1e-7).contains(&along) {
                                    cuts.push(along.clamp(0.0, max_reach));
                                }
                            }
                        }
                    }
                }
            }
            ShapeBvh::Split { bounds, left, right } => {
                if overlaps(*bounds) {
                    self.collect_ray_cuts(left, ray, ray_box, (guide_p, guide_n, max_reach), cuts);
                    self.collect_ray_cuts(right, ray, ray_box, (guide_p, guide_n, max_reach), cuts);
                }
            }
        }
    }

    fn outer_painted_reach(&self, guide_p: Point, guide_n: Vec2, max_reach: f64, want_inside: bool, scratch: &mut BezPath) -> f64 {
        if max_reach <= 0.0 {
            return 0.0;
        }
        let ray = Line::new(guide_p, guide_p + guide_n * max_reach);
        let ray_box = Rect::from_points(ray.p0, ray.p1).inflate(1e-5, 1e-5);
        let mut cuts = vec![0.0, max_reach];
        self.collect_ray_cuts(&self.root, ray, ray_box, (guide_p, guide_n, max_reach), &mut cuts);
        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b).abs() <= 1e-9);
        for w in cuts.windows(2).rev() {
            let mid = 0.5 * (w[0] + w[1]);
            if self.contains(guide_p + guide_n * mid, scratch) == want_inside {
                return w[1];
            }
        }
        0.0
    }
}

/// Outer painted left-side reach along the triangle guide at `(guide_p, guide_n)`, respecting
/// discontinuous seam steps and closed-path stroke alignment against the complete owner fill.
fn start_left_reach(
    st: &StrokeLayer,
    sp: &SubPath,
    _start: f64,
    guide_p: Point,
    guide_n: Vec2,
    shape: Option<&OwnerFillIndex<'_>>,
    scratch: &mut BezPath,
) -> f64 {
    let seam_left = st.profile.as_ref().map_or(1.0, |pr| {
        let (b, a) = pr.seam_limits();
        b.0.max(a.0).max(0.0)
    });
    if st.align == StrokeAlign::Center || seam_left <= 0.0 || st.width <= 0.0 {
        return seam_left * if st.align == StrokeAlign::Center { st.width / 2.0 } else { 0.0 };
    }
    let max_reach = seam_left * st.width;
    if let Some(idx) = shape {
        let want_inside = st.align == StrokeAlign::Inside;
        idx.outer_painted_reach(guide_p, guide_n, max_reach, want_inside, scratch)
    } else {
        let outside_left = craft_geom::PathData::single(sp.clone()).to_bezpath().area() >= 0.0;
        max_reach
            * match st.align {
                StrokeAlign::Outside if outside_left => 1.0,
                StrokeAlign::Inside if !outside_left => 1.0,
                _ => 0.0,
            }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct PathGeomSig {
    id: NodeId,
    editable: bool,
    subpaths: usize,
    hash: u64,
}

#[derive(Clone, PartialEq, Eq)]
struct StartHandleKey {
    owner: NodeId,
    revision: (u64, u64),
    profile_start: u64,
    width: u64,
    align: u8,
    seam_left: u64,
    geom_sig: Vec<PathGeomSig>,
}

struct CachedStartHandles {
    key: StartHandleKey,
    handles: Vec<StartHandle>,
}

fn path_geom_hash(sp_list: &[SubPath]) -> u64 {
    let mut h = sp_list.len() as u64;
    let mix = |acc: &mut u64, v: u64| {
        *acc = acc.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ v;
    };
    for sp in sp_list {
        mix(&mut h, u64::from(sp.closed));
        mix(&mut h, sp.anchors.len() as u64);
        if let Some(a) = sp.anchors.first() {
            mix(&mut h, a.p.x.to_bits());
            mix(&mut h, a.p.y.to_bits());
        }
        if let Some(a) = sp.anchors.last() {
            mix(&mut h, a.p.x.to_bits());
            mix(&mut h, a.p.y.to_bits());
        }
    }
    h
}

struct WidthTargets {
    revision: (u64, u64),
    screen: Option<ScreenFrame>,
    owner: NodeId,
    guides_visible: bool,
    hide_templates: bool,
    scope: SnapScope,
    masks: HitOptions,
    targets: Targets,
}

#[derive(Default)]
struct WidthSnap(RefCell<Option<Box<WidthTargets>>>);

impl WidthSnap {
    /// Placement, moving and copying follow the same branch of the stroke at a crossing.
    fn on_stroke(&self, cx: &ToolContext, owner: NodeId, sp: &SubPath, (seg, u, q): (usize, f64, Point)) -> (f64, Point, Vec2) {
        let c = sp.segment(seg);
        let count = sp.segment_count();
        let tol = cx.snap_tol();
        let prev = seg.checked_sub(1).or_else(|| sp.closed.then(|| count - 1)).filter(|&i| i != seg && c.p0.distance(q) <= tol);
        let next = Some(seg + 1).filter(|&i| i < count).or_else(|| sp.closed.then_some(0));
        let next = next.filter(|&i| i != seg && Some(i) != prev && c.p3.distance(q) <= tol);

        // Search the segment under the pointer first, then only its neighbors at reachable anchors.
        // Keep the winning segment for both the path fraction and the handle's normal.
        let mut best: Option<(usize, f64, Point, f64)> = None;
        for i in [Some(seg), prev, next].into_iter().flatten() {
            let curve = sp.segment(i);
            let along = if sp.segment_is_line(i) { PathSeg::Line(Line::new(curve.p0, curve.p3)) } else { PathSeg::Cubic(curve) };
            if let Some(hit) = self.crossing(cx, owner, along, q, None) {
                let t = curve.nearest(hit, 1e-9).t;
                let p = curve.eval(t);
                let distance = p.distance(q);
                if best.is_none_or(|(_, _, _, closest)| distance < closest) {
                    best = Some((i, t, p, distance));
                }
            }
        }
        let (seg, u, q, _) = best.unwrap_or((seg, u, q, f64::INFINITY));
        (fraction_at(sp, seg, u), q, left_normal(tangent(&sp.segment(seg), u)))
    }

    fn crossing(&self, cx: &ToolContext, owner: NodeId, along: PathSeg, p: Point, except: Option<Point>) -> Option<Point> {
        if !cx.smart_guides || cx.grid_overrides_snap_targets() || cx.snaps_to_pixel(crate::PixelOp::Drawing) || cx.snap_tol() <= 0.0 {
            self.0.take();
            return None;
        }
        // Width previews only change the excluded stroke. Gather from the interaction's base
        // so a command that changes the art during the drag can refresh the targets.
        let (doc, revision) = cx.interaction_base.map_or((cx.doc, cx.revision.1), |(_, revision)| (cx.interaction_doc.unwrap_or(cx.doc), revision));
        let revision = (cx.revision.0, revision);
        let art = cx.snap_art();
        let mut cache = self.0.borrow_mut();
        if cache.as_ref().is_none_or(|c| {
            c.owner != owner
                || c.guides_visible != cx.guides_visible
                || c.hide_templates != cx.hide_templates
                || c.scope != art.scope
                || c.masks != art.masks
                || c.revision != revision
                || c.screen != cx.screen
        }) {
            let fixed = ToolContext { doc, ..*cx };
            *cache = Some(Box::new(WidthTargets {
                revision,
                screen: cx.screen,
                owner,
                guides_visible: cx.guides_visible,
                hide_templates: cx.hide_templates,
                scope: art.scope,
                masks: art.masks,
                targets: Targets::for_width(&fixed, owner),
            }));
        }
        cache.as_ref()?.targets.crossing_on(along, p, cx.snap_tol(), except)
    }
}

#[derive(Default)]
pub struct WidthTool {
    snap: WidthSnap,
    hover: Option<Spot>,
    hover_start: Option<(StartHandle, Point)>,
    /// Owner kept visible while the pointer crosses the narrow gap between an unselected stroke
    /// and its starting-point triangle.
    hover_start_owner: Option<NodeId>,
    drag: Option<Drag>,
    start_drag: Option<(StartHandle, Vec2)>,
    /// Selected width points: the stroke's owner and their positions t.
    selected: Option<(NodeId, Vec<f64>)>,
    /// The selected width points when the button went down: a dropped press puts them back.
    before_press: Option<Option<(NodeId, Vec<f64>)>>,
    /// The width points selected before a click on one of them selected just that one, and
    /// whether the button has gone down again since: a double-click on that point edits them all.
    before_click: Option<((NodeId, Vec<f64>), bool)>,
    /// The document's brush library as it was at a revision, so pointer moves and overlays do not
    /// parse it again ([`Self::keeps_size`]).
    brushes: Cell<Option<BrushesAt>>,
    /// Document revision for [`Self::start_cache`], cleared when the revision changes.
    start_cache_rev: Cell<(u64, u64)>,
    /// Cached per-owner start handles for the current document revision, keyed by owner without cap.
    start_cache: RefCell<HashMap<NodeId, CachedStartHandles>>,
    #[cfg(test)]
    start_builds: Cell<usize>,
}

/// A document revision and its brush library ([`WidthTool::keeps_size`]).
type BrushesAt = ((u64, u64), Arc<Vec<Brush>>);

/// The object whose stroke path `id` draws with: its compound path, if it is a member of one.
pub fn stroke_owner(doc: &Document, id: NodeId) -> NodeId {
    doc.parent_of(id).filter(|p| doc.node(*p).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. }))).unwrap_or(id)
}

/// The visible weighted stroke of `owner`.
fn stroke_of(doc: &Document, owner: NodeId) -> Option<&StrokeLayer> {
    doc.node(owner)?.appearance.stroke().filter(|s| s.visible && s.width > 0.0 && !s.paint.is_none())
}

/// The paths a stroke owner draws: itself, or a compound path's members.
fn paths_of(doc: &Document, owner: NodeId) -> Vec<NodeId> {
    let mut out = vec![];
    if let Some(n) = doc.node(owner) {
        n.walk(&mut |c| {
            if matches!(c.kind, NodeKind::Path { guide: false, .. }) {
                out.push(c.id);
            }
        });
    }
    out
}

/// Whether every subpath `owner`'s stroke draws is closed. The two points of its profile's seam
/// pair ([`WidthProfile::seam`](vectorcraft_doc::WidthProfile::seam)) then sit at one place on
/// each subpath.
pub fn closed_stroke(doc: &Document, owner: NodeId) -> bool {
    let mut any = false;
    let all = paths_of(doc, owner).into_iter().all(|id| match doc.node(id).map(|n| &n.kind) {
        Some(NodeKind::Path { path, .. }) => path.subpaths.iter().all(|sp| {
            any = true;
            sp.closed
        }),
        _ => true,
    });
    all && any
}

/// Whether every subpath `owner`'s stroke draws is closed ([`closed_stroke`]) and starts at a
/// smooth anchor: one whose two handles point in opposite directions along one line. A width
/// curve then has no corner of the path to follow at the start.
pub fn smooth_closed_start(doc: &Document, owner: NodeId) -> bool {
    let smooth = |a: &craft_geom::Anchor| {
        let (i, o) = (a.h_in - a.p, a.h_out - a.p);
        let (li, lo) = (i.hypot(), o.hypot());
        li > 1e-9 && lo > 1e-9 && (i.x * o.y - i.y * o.x).abs() <= 1e-6 * li * lo && i.x * o.x + i.y * o.y < 0.0
    };
    closed_stroke(doc, owner)
        && paths_of(doc, owner).into_iter().all(|id| match doc.node(id).map(|n| &n.kind) {
            Some(NodeKind::Path { path, .. }) => path.subpaths.iter().all(|sp| sp.anchors.first().is_some_and(smooth)),
            _ => true,
        })
}

/// Whether an edit of `owner`'s widths keeps them running round its closed subpaths as one loop:
/// its profile has a smooth seam ([`WidthProfile::smooth_seam`]). Points that all have the same
/// widths don't tell a smooth seam from ends of the same width, so those follow the path
/// ([`smooth_closed_start`]).
pub fn runs_round(doc: &Document, owner: NodeId) -> bool {
    doc.node(owner)
        .and_then(|n| n.appearance.stroke()?.profile.as_ref())
        .is_some_and(|pr| pr.smooth_seam() && if pr.is_even() { smooth_closed_start(doc, owner) } else { closed_stroke(doc, owner) })
}

/// `owner`'s width profile, if its widths run round the path ([`runs_round`]).
fn round_profile(doc: &Document, owner: NodeId) -> Option<WidthProfile> {
    stroke_of(doc, owner).and_then(|st| st.profile.clone()).filter(|_| runs_round(doc, owner))
}

/// Whether `owner` (a path or compound path) has at least one closed subpath: `profile_start`
/// applies to its closed subpaths and open subpaths ignore it.
pub fn has_closed_subpath(doc: &Document, owner: NodeId) -> bool {
    paths_of(doc, owner).into_iter().any(|id| match doc.node(id).map(|n| &n.kind) {
        Some(NodeKind::Path { path, .. }) => path.subpaths.iter().any(|sp| sp.closed),
        _ => false,
    })
}

/// The status message for a press on a stroke the tool leaves alone ([`WidthTool::keeps_size`]).
pub const KEEPS_SIZE: &str = "The stroke's brush keeps its own size, so a width profile does not change it. Remove the brush to use a profile.";

/// An unindexed add at this fraction would replace the entries already there.
fn occupied_width_position(st: &StrokeLayer, t: f64) -> bool {
    st.profile.as_ref().is_some_and(|pr| pr.points.iter().any(|q| (q.0 - t).abs() <= SAME_T))
}

/// Side widths (points) of a stroke at fraction `t`.
pub fn sides_at(st: &StrokeLayer, t: f64) -> (f64, f64) {
    let (l, r) = st.profile.as_ref().map(|p| p.at(t)).unwrap_or((1.0, 1.0));
    (l * st.width / 2.0, r * st.width / 2.0)
}

impl WidthTool {
    /// Does `owner`'s stroke draw with a brush that takes no width profile
    /// ([`vectorcraft_brush::keeps_brush_size`])? The tool adds and edits no width points on it. The
    /// library is parsed once per document revision.
    fn keeps_size(&self, cx: &ToolContext, owner: NodeId) -> bool {
        let Some(st) = stroke_of(cx.doc, owner).filter(|s| s.brush.is_some()) else { return false };
        let lib = self
            .brushes
            .take()
            .filter(|(rev, _)| *rev == cx.revision)
            .map(|(_, lib)| lib)
            .unwrap_or_else(|| Arc::new(vectorcraft_brush::library(cx.doc)));
        let keeps = vectorcraft_brush::keeps_brush_size(&lib, st);
        self.brushes.set(Some((cx.revision, lib)));
        keeps
    }

    /// Where a press at `p` lands: the nearest stroke the tool edits ([`Self::spot_at`] without
    /// brushed strokes), so a plain stroke under a selected brushed one stays reachable. `Err(true)`
    /// when only brushed strokes are within reach, `Err(false)` when no stroke is.
    fn edit_spot_at(&self, cx: &ToolContext, p: Point) -> Result<Spot, bool> {
        // `spot_at` asks `skip` only about strokes within reach, so one search tells both apart.
        let passed_over = Cell::new(false);
        let skip = |owner| {
            let keeps = self.keeps_size(cx, owner);
            passed_over.set(passed_over.get() || keeps);
            keeps
        };
        self.spot_at(cx, p, &skip).ok_or_else(|| passed_over.get())
    }

    /// The hovered stroke while the tool still edits it: a brush applied since the last pointer
    /// move takes away its handles and its edit cursor.
    fn live_hover(&self, cx: &ToolContext) -> Option<Spot> {
        let editable = cx.editable_in_isolation();
        self.hover.filter(|s| editable(s.id) && editable(s.owner) && !self.keeps_size(cx, s.owner))
    }

    /// The stroked path nearest to `p` within reach (stroke half-width + a few pixels), in isolation
    /// mode in the isolated object, passing over the strokes whose owner `skip` returns true for.
    /// `skip` is asked only about strokes within reach.
    fn spot_at(&self, cx: &ToolContext, p: Point, skip: &dyn Fn(NodeId) -> bool) -> Option<Spot> {
        let editable = cx.editable_in_isolation();
        let consider = |id: NodeId| {
            if !editable(id) {
                return None;
            }
            let n = cx.doc.node(id)?;
            let NodeKind::Path { path, guide: false, .. } = &n.kind else { return None };
            let owner = stroke_owner(cx.doc, id);
            if !editable(owner) {
                return None;
            }
            let st = stroke_of(cx.doc, owner)?;
            let widest = st.profile.as_ref().map_or(1.0, |pr| pr.points.iter().map(|q| q.1.max(q.2)).fold(1.0, f64::max));
            let reach = widest * st.width / 2.0 + cx.tol(4.0);
            if !path.bounds()?.inflate(reach, reach).contains(p) {
                return None;
            }
            let (sub, seg, u, q, d) = path.nearest(p)?;
            if d > reach || skip(owner) {
                return None;
            }
            Some((d, id, owner, sub, seg, u, q))
        };
        let best_of = |ids: &mut dyn Iterator<Item = NodeId>| ids.filter_map(consider).min_by(|a, b| a.0.total_cmp(&b.0));
        // The selected paths first (a selected compound path: its members).
        let selected = best_of(&mut cx.selection.objects.iter().flat_map(|id| paths_of(cx.doc, *id)));
        let (_, id, owner, sub, seg, u, q) = selected.or_else(|| {
            let mut all = vec![];
            cx.doc.walk(|n| {
                if matches!(n.kind, NodeKind::Path { .. }) {
                    all.push(n.id);
                }
            });
            best_of(&mut all.into_iter().rev())
        })?;
        // Pick the editable stroke first. Only then can a crossing guide the placement,
        // without changing which segment (or branch of a self-crossing) gets edited.
        let st = stroke_of(cx.doc, owner)?;
        let sp = cx.doc.node(id)?.path_data()?.subpaths.get(sub)?;
        let round = runs_round(cx.doc, owner) || (st.profile.is_none() && smooth_closed_start(cx.doc, owner));
        let profile_at = |(raw_t, p, n)| {
            let at = (st.profile_t(raw_t, sp.closed), p, n);
            if round { Self::off_seam(st, st.profile.as_ref(), sp, at) } else { at }
        };
        let mut snapped = profile_at(self.snap.on_stroke(cx, owner, sp, (seg, u, q)));
        // A press just off a hidden weight seam's corner snaps onto the corner, whose
        // placeholders stay hidden; the unindexed edit there rejoins the pair.
        if Self::hidden_weight_seam(cx, owner) {
            let end_t = if snapped.0 <= 0.5 { 0.0 } else { 1.0 };
            if let Some((ep, tan)) = eval_fraction(sp, end_t)
                // Curve projection can put a press exactly 3 px away a few ulps beyond the boundary.
                && snapped.1.distance(ep) <= cx.tol(3.0 + 1e-9)
            {
                snapped = (end_t, ep, left_normal(tan));
            }
        }
        // Only an explicit hit may edit an existing point. A new point near a taken crossing
        // keeps its unsnapped position instead of replacing both entries of a discontinuity.
        let (t, p, n) = if snapped.1 != q && occupied_width_position(st, snapped.0) && !Self::hidden_seam_place(cx, owner, snapped.0) {
            profile_at((fraction_at(sp, seg, u), q, left_normal(tangent(&sp.segment(seg), u))))
        } else {
            snapped
        };
        let (left, right) = sides_at(st, t);
        Some(Spot { owner, id, sub, t, p, n, left, right })
    }

    /// The place (fraction along the profile, point and left normal) of a width point of `st` at
    /// `at` on subpath `sp` when the width runs on across the start: one at the start moves just
    /// inside it, or onto a width point `profile` already has there
    /// ([`WidthProfile::place_off_seam`]), to the point of the path there.
    fn off_seam(st: &StrokeLayer, profile: Option<&WidthProfile>, sp: &SubPath, at: (f64, Point, Vec2)) -> (f64, Point, Vec2) {
        let t = profile.map_or_else(|| WidthProfile::off_seam(at.0), |pr| pr.place_off_seam(at.0));
        if t == at.0 {
            return at;
        }
        eval_fraction(sp, st.path_t(t, sp.closed)).map_or((t, at.1, at.2), |(p, tan)| (t, p, left_normal(tan)))
    }

    /// The seam pair of `owner`'s profile on a closed stroke, when its two points show as one: its
    /// two indices, the first the one that shows. Both have the same widths, so they make no step.
    fn merged_seam(cx: &ToolContext, owner: NodeId) -> Option<(usize, usize)> {
        let pr = stroke_of(cx.doc, owner)?.profile.as_ref()?;
        let (a, b) = pr.seam()?;
        let (p, q) = (pr.points[a], pr.points[b]);
        (p.1 == q.1 && p.2 == q.2 && closed_stroke(cx.doc, owner)).then_some((a, b))
    }

    /// The seam entries omitted from every subpath of this stroke: both when neither has a width a
    /// user placed, as at the stroke's weight or where the width runs round ([`runs_round`]).
    fn hidden_seam(cx: &ToolContext, owner: NodeId) -> [Option<usize>; 2] {
        let Some((a, b)) = Self::merged_seam(cx, owner) else { return [None, None] };
        let at_weight = stroke_of(cx.doc, owner).and_then(|st| st.profile.as_ref()).is_some_and(|pr| pr.seam_is_weight());
        [(at_weight || runs_round(cx.doc, owner)).then_some(a), Some(b)]
    }

    /// Whether `t` is occupied only by both hidden, matched, weight-valued seam placeholders of a
    /// closed stroke. An unindexed edit at 0 or 1 then replaces one placeholder and the engine
    /// rejoins the pair, so it edits the corner instead of blocking it; any other entry at the
    /// place, a visible seam point, or a non-weight seam keeps the occupied protection.
    fn hidden_seam_place(cx: &ToolContext, owner: NodeId, t: f64) -> bool {
        if t.abs() > SAME_T && (1.0 - t).abs() > SAME_T {
            return false;
        }
        // `hidden_seam` already requires a matched pair on a closed stroke and reports both
        // entries only when both are hidden; a round seam keeps its off-seam path in `spot_at`.
        if !Self::hidden_weight_seam(cx, owner) {
            return false;
        }
        let [Some(a), Some(b)] = Self::hidden_seam(cx, owner) else { return false };
        let Some(pr) = stroke_of(cx.doc, owner).and_then(|st| st.profile.as_ref()) else { return false };
        let mut count = 0;
        for (i, q) in pr.points.iter().enumerate() {
            if (q.0 - t).abs() <= SAME_T {
                if i != a && i != b {
                    return false;
                }
                count += 1;
            }
        }
        count == 1
    }

    /// Both seam entries are hidden, matched, weight-valued placeholders of a closed stroke
    /// whose widths do not run round, so the corner is edited unindexed.
    fn hidden_weight_seam(cx: &ToolContext, owner: NodeId) -> bool {
        let [Some(_), Some(_)] = Self::hidden_seam(cx, owner) else { return false };
        !runs_round(cx.doc, owner) && stroke_of(cx.doc, owner).and_then(|st| st.profile.as_ref()).is_some_and(|pr| pr.seam_is_weight())
    }

    /// The single profile entry at `t`, when exactly one entry sits there. A discontinuity
    /// has two entries at one place and returns `None`, so both stay protected.
    fn unique_entry_at(cx: &ToolContext, owner: NodeId, t: f64) -> Option<usize> {
        let pr = stroke_of(cx.doc, owner)?.profile.as_ref()?;
        let mut found = None;
        for (i, q) in pr.points.iter().enumerate() {
            if (q.0 - t).abs() <= SAME_T {
                if found.is_some() {
                    return None;
                }
                found = Some(i);
            }
        }
        found
    }

    /// Visible width points of `owner`'s stroke on subpath `sub` of path `id`, optionally
    /// previewing an active start-handle offset `start_override`.
    fn points_of_at_start(
        cx: &ToolContext,
        owner: NodeId,
        id: NodeId,
        sub: usize,
        hidden: [Option<usize>; 2],
        start_override: Option<f64>,
    ) -> Vec<WPoint> {
        let Some(st) = stroke_of(cx.doc, owner) else { return vec![] };
        let Some(pr) = &st.profile else { return vec![] };
        let Some(NodeKind::Path { path, .. }) = cx.doc.node(id).map(|n| &n.kind) else { return vec![] };
        let Some(sp) = path.subpaths.get(sub) else { return vec![] };
        let mut measured = None;
        pr.points
            .iter()
            .enumerate()
            .filter(|(index, _)| !hidden.contains(&Some(*index)))
            .filter_map(|(index, (t, l, r))| {
                let path_t = match start_override {
                    Some(s) if sp.closed => StrokeLayer::shift_path_t(*t, s),
                    _ => st.path_t(*t, sp.closed),
                };
                let (lengths, total) = measured.get_or_insert_with(|| {
                    let lengths = seg_lengths(sp);
                    let total = lengths.iter().sum();
                    (lengths, total)
                });
                let (p, tan) = super::pathutil::eval_fraction_side_measured(sp, path_t, endpoint_side(sp.closed, *t), lengths, *total)?;
                Some(WPoint { index, t: *t, p, n: left_normal(tan), left: l * st.width / 2.0, right: r * st.width / 2.0 })
            })
            .collect()
    }

    /// Visible width points of `owner`'s stroke on subpath `sub` of path `id`.
    fn points_of(cx: &ToolContext, owner: NodeId, id: NodeId, sub: usize, hidden: [Option<usize>; 2]) -> Vec<WPoint> {
        Self::points_of_at_start(cx, owner, id, sub, hidden, None)
    }

    /// Width points of `owner`'s stroke on every subpath it draws.
    fn all_points_at_start(cx: &ToolContext, owner: NodeId, start_override: Option<f64>) -> Vec<WPoint> {
        let subpaths = |id: NodeId| match cx.doc.node(id).map(|n| &n.kind) {
            Some(NodeKind::Path { path, .. }) => path.subpaths.len(),
            _ => 0,
        };
        let hidden = Self::hidden_seam(cx, owner);
        paths_of(cx.doc, owner)
            .into_iter()
            .flat_map(|id| (0..subpaths(id)).flat_map(move |sub| Self::points_of_at_start(cx, owner, id, sub, hidden, start_override)))
            .collect()
    }

    fn all_points(cx: &ToolContext, owner: NodeId) -> Vec<WPoint> {
        Self::all_points_at_start(cx, owner, None)
    }

    fn build_start_handles(cx: &ToolContext, owner: NodeId, st: &StrokeLayer) -> Vec<StartHandle> {
        let editable = cx.editable_in_isolation();
        let start = st.profile_start_norm();
        let shape = (st.align != StrokeAlign::Center).then(|| OwnerFillIndex::new(cx.doc, owner)).flatten();
        let mut scratch = BezPath::new();
        let mut out = vec![];
        for id in paths_of(cx.doc, owner) {
            if !editable(id) {
                continue;
            }
            let Some(NodeKind::Path { path, .. }) = cx.doc.node(id).map(|n| &n.kind) else { continue };
            for (sub, sp) in path.subpaths.iter().enumerate() {
                if !sp.closed || sp.segment_count() == 0 {
                    continue;
                }
                let lengths = seg_lengths(sp);
                let total: f64 = lengths.iter().sum();
                if total <= 1e-12 {
                    continue;
                }
                if let Some((p, tan)) = super::pathutil::eval_fraction_side_measured(sp, start, None, &lengths, total) {
                    let u = unit_vec(tan);
                    let n = left_normal(u);
                    let left = start_left_reach(st, sp, start, p, n, shape.as_ref(), &mut scratch);
                    out.push(StartHandle { owner, id, sub, start, p, tan: u, n: left_normal(u), left });
                }
            }
        }
        out
    }

    /// Starting-point handles for every closed subpath of `owner`'s profiled stroke; none while
    /// [`ToolContext::width_start_arrow`] is off.
    fn start_handles_for(&self, cx: &ToolContext, owner: NodeId) -> Vec<StartHandle> {
        if !cx.width_start_arrow {
            return vec![];
        }
        let editable = cx.editable_in_isolation();
        if !editable(owner) || self.keeps_size(cx, owner) || !has_closed_subpath(cx.doc, owner) {
            return vec![];
        }
        let Some(st) = stroke_of(cx.doc, owner).filter(|s| s.profile.is_some()) else { return vec![] };
        if self.start_cache_rev.get() != cx.revision {
            self.start_cache.borrow_mut().clear();
            self.start_cache_rev.set(cx.revision);
        }
        let start = st.profile_start_norm();
        let seam_left = st.profile.as_ref().map_or(1.0, |pr| {
            let (b, a) = pr.seam_limits();
            b.0.max(a.0).max(0.0)
        });
        let align = match st.align {
            StrokeAlign::Center => 0,
            StrokeAlign::Inside => 1,
            StrokeAlign::Outside => 2,
        };
        let geom_sig: Vec<PathGeomSig> = paths_of(cx.doc, owner)
            .into_iter()
            .map(|id| {
                let (subpaths, hash) = match cx.doc.node(id).map(|n| &n.kind) {
                    Some(NodeKind::Path { path, .. }) => (path.subpaths.len(), path_geom_hash(&path.subpaths)),
                    _ => (0, 0),
                };
                PathGeomSig { id, editable: editable(id), subpaths, hash }
            })
            .collect();
        let key = StartHandleKey {
            owner,
            revision: cx.revision,
            profile_start: start.to_bits(),
            width: st.width.to_bits(),
            align,
            seam_left: seam_left.to_bits(),
            geom_sig,
        };
        if let Some(hit) = self.start_cache.borrow().get(&owner).filter(|c| c.key == key) {
            return hit.handles.clone();
        }
        #[cfg(test)]
        self.start_builds.set(self.start_builds.get() + 1);
        let handles = Self::build_start_handles(cx, owner, st);
        self.start_cache.borrow_mut().insert(owner, CachedStartHandles { key, handles: handles.clone() });
        handles
    }

    /// The hovered starting-point handle while its stroke still shows it and the pointer still
    /// lies within its hit area (revalidated against isolation, brush state, and Undo).
    fn live_hover_start(&self, cx: &ToolContext) -> Option<StartHandle> {
        let (h, p) = self.hover_start?;
        let cur = self.start_handles_for(cx, h.owner).into_iter().find(|cur| cur.id == h.id && cur.sub == h.sub)?;
        if point_to_tri_dist(p, cur.triangle(cx)) > cx.tol(3.5) {
            return None;
        }
        if self.has_visible_width_hit(cx, p) {
            return None;
        }
        Some(cur)
    }

    /// All currently shown starting-point handles (selected closed profiled strokes, plus hovered).
    fn visible_start_handles(&self, cx: &ToolContext) -> Vec<StartHandle> {
        let mut owners = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut push_owner = |owner: NodeId| {
            if seen.insert(owner) {
                owners.push(owner);
            }
        };
        for &id in &cx.selection.objects {
            push_owner(stroke_owner(cx.doc, id));
        }
        if let Some(s) = self.live_hover(cx) {
            push_owner(s.owner);
        }
        if let Some((owner, _)) = &self.selected {
            push_owner(*owner);
        }
        if let Some(h) = self.live_hover_start(cx) {
            push_owner(h.owner);
        }
        if let Some(owner) = self.hover_start_owner {
            push_owner(owner);
        }
        owners.into_iter().flat_map(|owner| self.start_handles_for(cx, owner)).collect()
    }

    /// The visible starting-point handle under `p`, if within reach of its triangle and not
    /// directly over an existing width point or handle end (which keeps priority).
    fn start_handle_at(&self, cx: &ToolContext, p: Point) -> Option<StartHandle> {
        let tol = cx.tol(3.5);
        let handle = self
            .visible_start_handles(cx)
            .into_iter()
            .map(|h| (point_to_tri_dist(p, h.triangle(cx)), h))
            .filter(|(d, _)| *d <= tol)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, h)| h)?;
        if self.has_visible_width_hit(cx, p) {
            return None;
        }
        Some(handle)
    }

    fn hit_in_points(cx: &ToolContext, pts: impl IntoIterator<Item = WPoint>, p: Point) -> Option<(WPoint, Option<bool>)> {
        let tol = cx.tol(5.0);
        pts.into_iter()
            .flat_map(|w| [(w, None, w.p), (w, Some(true), w.p + w.n * w.left), (w, Some(false), w.p - w.n * w.right)])
            .map(|(w, part, q)| (q.distance(p), w, part))
            .filter(|h| h.0 <= tol)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, w, part)| (w, part))
    }

    /// True when `p` hits any visible width-point centre or handle end (across `selected`,
    /// `live_hover`, and `edit_spot_at`), so it takes priority over a start-point triangle.
    fn has_visible_width_hit(&self, cx: &ToolContext, p: Point) -> bool {
        let editable = cx.editable_in_isolation();
        let mut owners = Vec::with_capacity(3);
        let mut push_owner = |owner: NodeId| {
            if editable(owner) && !self.keeps_size(cx, owner) && !owners.contains(&owner) {
                owners.push(owner);
            }
        };
        if let Some((owner, _)) = &self.selected {
            push_owner(*owner);
        }
        if let Some(spot) = self.live_hover(cx) {
            push_owner(spot.owner);
        }
        if let Ok(spot) = self.edit_spot_at(cx, p) {
            push_owner(spot.owner);
        }
        owners.into_iter().any(|owner| Self::hit_in_points(cx, Self::all_points(cx, owner), p).is_some())
    }

    /// The width point part nearest to `p` within a few pixels: a centre (`None`) or the end of a
    /// left (`Some(true)`) or right (`Some(false)`) handle.
    fn hit(cx: &ToolContext, spot: &Spot, p: Point) -> Option<(WPoint, Option<bool>)> {
        Self::hit_in_points(cx, Self::points_of(cx, spot.owner, spot.id, spot.sub, Self::hidden_seam(cx, spot.owner)), p)
    }

    fn is_selected(&self, id: NodeId, t: f64, seam: bool) -> bool {
        self.selected.as_ref().is_some_and(|(sid, ts)| *sid == id && ts.iter().any(|&s| same_selection_place(s, t, seam)))
    }

    /// Shift-click on the width point at `t` of `id`: add it to the selection or take it out.
    /// → whether it is selected now.
    fn toggle(&mut self, id: NodeId, t: f64, seam: bool) -> bool {
        match &mut self.selected {
            Some((sid, ts)) if *sid == id => match ts.iter().position(|&s| same_selection_place(s, t, seam)) {
                Some(i) => {
                    ts.remove(i);
                    false
                }
                None => {
                    ts.push(t);
                    true
                }
            },
            _ => {
                self.selected = Some((id, vec![t]));
                true
            }
        }
    }

    /// The indices of the selected width points of `id` (both sides of a discontinuous point).
    fn selected_indices(&self, cx: &ToolContext, id: NodeId) -> Vec<usize> {
        if !cx.editable_in_isolation()(id) {
            return vec![];
        }
        let Some(pr) = stroke_of(cx.doc, id).and_then(|s| s.profile.as_ref()) else { return vec![] };
        let seam = Self::merged_seam(cx, id);
        let hidden = Self::hidden_seam(cx, id);
        (0..pr.points.len()).filter(|i| !hidden.contains(&Some(*i)) && self.is_selected(id, pr.points[*i].0, seam.is_some())).collect()
    }

    /// A drag of `id`'s selected points together: a move when more than one profile point is
    /// selected (a discontinuous point moves as one), a width change when several are.
    fn group(&self, cx: &ToolContext, id: NodeId, mode: Mode) -> Option<Group> {
        let st = stroke_of(cx.doc, id)?;
        let mut moving = self.selected_indices(cx, id);
        // Decide group ownership before removing the fixed seam from the moving indices.
        let several = match mode {
            Mode::Move => moving.len() > 1,
            Mode::Width(_) => self.selected.as_ref().is_some_and(|(_, ts)| ts.len() > 1),
            Mode::Copy => false,
        };
        let mut fixed = Vec::new();
        // The seam point of a closed stroke changes its width on both sides of the seam, and keeps
        // its place.
        match (mode, Self::merged_seam(cx, id)) {
            (Mode::Width(_), Some((a, b))) if moving.contains(&a) && !moving.contains(&b) => moving.push(b),
            (Mode::Move, Some((a, b))) => {
                if let Some(profile) = &st.profile {
                    fixed.extend([profile.points[a].0, profile.points[b].0]);
                }
                moving.retain(|i| *i != a && *i != b);
            }
            _ => {}
        }
        several.then(|| Group {
            points: st.profile.as_ref().map(|p| p.points.clone()).unwrap_or_default(),
            moving,
            fixed,
            half: st.width / 2.0,
            smooth: runs_round(cx.doc, id),
        })
    }

    /// Before a Copy press replaces the selection, check whether a plain press at `t` would
    /// move multiple profile points together. Shift presses toggle selection instead.
    fn moves_with_others(&self, cx: &ToolContext, id: NodeId, t: f64, seam: bool, shift: bool, mode: Mode) -> bool {
        mode == Mode::Copy && !shift && self.is_selected(id, t, seam) && self.selected_indices(cx, id).len() > 1
    }

    /// Alt switches a center drag between moving and copying one point outside the closed stroke's seam.
    /// A Move press already has its group. A Copy press checks the prior selection and whether a
    /// Move group would still exist after the press, as with the two halves of a discontinuous point.
    fn switches_with_alt(&self, cx: &ToolContext, id: NodeId, mode: Mode, on_seam: bool, moves_with_others: bool, group: Option<&Group>) -> bool {
        if on_seam {
            return false;
        }
        match mode {
            Mode::Move => group.is_none(),
            Mode::Copy => !moves_with_others && self.group(cx, id, Mode::Move).is_none(),
            Mode::Width(_) => false,
        }
    }

    /// Finish a press and retain the selection using the planned drag, even with deferred previews.
    fn release(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        match (self.drag.take(), self.before_press.take()) {
            (Some(d), before_press) => {
                let dt = d.move_dt;
                self.selected = match (d.group.is_some(), d.moved, self.selected.take()) {
                    // A click on one of several selected points selects just that one, even
                    // if there is only one movable point.
                    (grouped, false, sel) if !ev.mods.shift && (grouped || sel.as_ref().is_some_and(|(_, ts)| ts.len() > 1)) => {
                        if let Some(sel) = sel.filter(|(_, ts)| ts.len() > 1) {
                            self.before_click = Some((sel, false));
                        }
                        Some((d.spot.owner, vec![d.spot.t]))
                    }
                    (_, false, sel) if ev.mods.shift && d.index.is_some() => sel,
                    // Points moved together stay selected.
                    // The seam point of a closed stroke stays where it is ([`Self::group`]).
                    (true, _, Some((id, ts))) if d.mode == Mode::Move => {
                        let fixed = d.group.as_ref().map(|g| g.fixed.as_slice()).unwrap_or_default();
                        let stop = |t: f64| d.group.as_ref().map_or(t, |g| g.stop(t));
                        let stationary = |t: f64| fixed.iter().any(|s| (s - t).abs() <= SAME_T);
                        let selected_seam = ts.iter().any(|t| stationary(*t));
                        let mut places: Vec<_> = ts.into_iter().map(|t| if stationary(t) { t } else { stop(t + dt) }).collect();
                        // A new endpoint step separates the two formerly shared entries. Keep
                        // both selected, including when the selection was stored at the end.
                        if selected_seam && d.group_points().is_some_and(|points| vectorcraft_doc::WidthProfile::matched_seam(&points).is_none()) {
                            for &t in fixed {
                                if !places.iter().any(|s| (s - t).abs() <= SAME_T) {
                                    places.push(t);
                                }
                            }
                        }
                        // Several points can clamp onto the same selected place.
                        places.sort_by(f64::total_cmp);
                        places.dedup_by(|a, b| (*a - *b).abs() <= SAME_T);
                        Some((id, places))
                    }
                    (true, _, sel) => sel.map(|(id, mut places)| {
                        // A grouped width change can merge formerly separate endpoints. Use the
                        // planned profile so deferred previews retain the same single seam pick.
                        if let Some(points) = d
                            .group_points()
                            .filter(|points| closed_stroke(cx.doc, id) && vectorcraft_doc::WidthProfile::matched_seam(points).is_some())
                        {
                            for t in &mut places {
                                if same_selection_place(*t, points[0].0, true) {
                                    *t = points[0].0;
                                }
                            }
                            places.sort_by(f64::total_cmp);
                            places.dedup_by(|a, b| (*a - *b).abs() <= SAME_T);
                        }
                        (id, places)
                    }),
                    // An Alt-click without a drag copies nothing: like a plain click on one of
                    // several selected points, it lets a double-click edit them all.
                    (false, false, _) if d.mode == Mode::Copy && !ev.mods.shift => {
                        let seam = Self::merged_seam(cx, d.spot.owner).is_some();
                        if let Some(sel) = before_press.flatten().filter(|(owner, ts)| {
                            *owner == d.spot.owner && ts.len() > 1 && ts.iter().any(|&t| same_selection_place(t, d.spot.t, seam))
                        }) {
                            self.before_click = Some((sel, false));
                        }
                        Some((d.spot.owner, vec![d.t]))
                    }
                    (false, _, _) => Some((d.spot.owner, vec![d.t])),
                };
                if d.add_on_click && !d.moved { vec![Self::preview(&d, cx.select_width_edited_paths), Action::Commit] } else { vec![Action::Commit] }
            }
            (None, _) => vec![],
        }
    }

    /// Finish an unsampled new width point or an Alt change during a live center drag.
    fn release_with_final_sample(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        if self.drag.as_ref().is_some_and(|d| {
            (d.add_on_click && !d.moved && matches!(d.mode, Mode::Width(_)) && ev.pos.distance(d.press) >= cx.tol(2.0))
                || (d.live_alt && d.moved && (d.mode == Mode::Copy) != d.copies(cx, ev.mods.alt))
        }) {
            let mut acts = self.pointer(cx, &PointerEvent { kind: PointerKind::Drag, ..*ev });
            acts.extend(self.release(cx, ev));
            return acts;
        }
        self.release(cx, ev)
    }

    /// Stop the slid point at the profile limits.
    fn stop_slide(cx: &ToolContext, d: &mut Drag, sp: &SubPath, (mut next_t, mut nq, mut nn): (f64, Point, Vec2)) {
        if let Some(profile) = &d.round
            && let Some(st) = stroke_of(cx.doc, d.spot.owner)
        {
            (next_t, nq, nn) = Self::off_seam(st, Some(profile), sp, (next_t, nq, nn));
        }
        if d.mode == Mode::Move
            && let Some(g) = &d.group
        {
            let unclamped = d.spot.t + d.move_dt;
            let clamped = g.stop(unclamped);
            if unclamped <= 0.0 || unclamped >= 1.0 || clamped != unclamped {
                let cp_t = stroke_of(cx.doc, d.spot.owner).map_or(clamped, |st| st.path_t(clamped, sp.closed));
                if let Some((cp, ctan)) = eval_fraction_side(sp, cp_t, endpoint_side(sp.closed, clamped)) {
                    (next_t, nq, nn) = (clamped, cp, left_normal(ctan));
                }
            }
        }
        (d.t, d.spot.p, d.spot.n) = (next_t, nq, nn);
    }

    fn with_select(mut params: serde_json::Value, select: bool) -> serde_json::Value {
        if select {
            params["select"] = json!(true);
        }
        params
    }

    /// The command previewing drag `d`.
    fn preview(d: &Drag, select: bool) -> Action {
        let id = d.spot.owner.0;
        if let Some(pts) = d.group_points() {
            return Action::Preview("stroke.widthProfile.set".into(), Self::with_select(json!({"ids": [id], "points": pts}), select));
        }
        match (d.mode, d.index) {
            (Mode::Copy, Some(i)) => {
                Action::Preview("stroke.widthPoint.copy".into(), Self::with_select(json!({"id": id, "index": i, "t": d.t}), select))
            }
            (_, index) => {
                let mut v = json!({"id": id, "t": d.t, "left": d.left, "right": d.right});
                if let Some(i) = index {
                    v["index"] = json!(i);
                }
                Action::Preview("stroke.widthPoint.set".into(), Self::with_select(v, select))
            }
        }
    }
}

impl Tool for WidthTool {
    fn id(&self) -> &'static str {
        "width"
    }
    fn hover_ended(&mut self, _cx: &ToolContext) {
        if !self.busy() {
            self.hover = None;
            self.hover_start = None;
            self.hover_start_owner = None;
        }
    }
    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let p = ev.pos;
        match ev.kind {
            PointerKind::Move => {
                if let Some(h) = self.start_handle_at(cx, p) {
                    self.hover_start = Some((h, p));
                    self.hover_start_owner = Some(h.owner);
                    self.hover = None;
                } else {
                    self.hover_start = None;
                    // A brushed stroke takes no width points, so the cursor offers no edit over it.
                    self.hover = self.edit_spot_at(cx, p).ok();
                    if let Some(s) = self.hover {
                        self.hover_start_owner = Some(s.owner);
                    } else if let Some(owner) = self.hover_start_owner {
                        let keep = self
                            .start_handles_for(cx, owner)
                            .iter()
                            .any(|h| point_to_seg_dist(p, h.p, h.tip(cx)) <= cx.tol(8.0) || point_to_tri_dist(p, h.triangle(cx)) <= cx.tol(12.0));
                        if !keep {
                            self.hover_start_owner = None;
                        }
                    }
                }
                vec![]
            }
            PointerKind::TripleClick => vec![],
            PointerKind::DoubleClick => {
                if self.start_handle_at(cx, p).is_some() {
                    return vec![];
                }
                // The double-click's first click selected just the point under it: the points
                // selected before it are selected again.
                let before_click = self.before_click.take().and_then(|(sel, pressed)| pressed.then_some(sel));
                let spot = match self.edit_spot_at(cx, p) {
                    Ok(spot) => spot,
                    Err(false) => return vec![],
                    Err(true) => {
                        if !ev.mods.shift {
                            self.selected = None;
                        }
                        return vec![Action::Status(KEEPS_SIZE.into())];
                    }
                };
                let seam = Self::merged_seam(cx, spot.owner).is_some();
                if ev.mods.alt && ev.mods.shift {
                    if let Some((w, _)) = Self::hit(cx, &spot, p)
                        && !self.is_selected(spot.owner, w.t, seam)
                    {
                        self.selected = Some((spot.owner, vec![w.t]));
                    }
                    return vec![];
                }
                let Some((w, _)) = Self::hit(cx, &spot, p) else {
                    if stroke_of(cx.doc, spot.owner).is_some_and(|st| occupied_width_position(st, spot.t))
                        && !Self::hidden_seam_place(cx, spot.owner, spot.t)
                    {
                        // A press clear of the point and its handle ends edits the one
                        // entry there by index; a discontinuity keeps both entries shut.
                        let Some(index) = Self::unique_entry_at(cx, spot.owner, spot.t) else {
                            return vec![];
                        };
                        self.selected = Some((spot.owner, vec![spot.t]));
                        return vec![Action::Dialog(
                            "widthPoint".into(),
                            json!({"id": spot.owner.0, "index": index, "adjustAdjoining": ev.mods.shift}),
                        )];
                    }
                    self.selected = Some((spot.owner, vec![spot.t]));
                    return vec![Action::Dialog("widthPoint".into(), json!({"id": spot.owner.0, "t": spot.t}))];
                };
                if let Some((owner, ts)) = before_click
                    && owner == spot.owner
                    && self.is_selected(owner, w.t, seam)
                    && ts.iter().any(|&t| same_selection_place(t, w.t, seam))
                {
                    self.selected = Some((owner, ts));
                }
                // A selected point edits every selected point; another one edits itself alone.
                if !self.is_selected(spot.owner, w.t, seam) {
                    self.selected = Some((spot.owner, vec![w.t]));
                }
                // Every selected entry goes to the dialog, which opens one point (or the two
                // halves of a discontinuous point) as `index` would.
                let mut indices = self.selected_indices(cx, spot.owner);
                // With other points, the seam point of a closed stroke goes to the dialog as both of
                // its points, so an edit there changes both. Alone it goes as one `index`, which the
                // command edits on both.
                if let Some((a, b)) = Self::merged_seam(cx, spot.owner)
                    && indices.len() > 1
                    && indices.contains(&a)
                    && !indices.contains(&b)
                {
                    indices.push(b);
                }
                let mut params = json!({"id": spot.owner.0, "adjustAdjoining": ev.mods.shift});
                if indices.len() > 1 {
                    params["indices"] = json!(indices);
                } else {
                    params["index"] = json!(w.index);
                }
                vec![Action::Dialog("widthPoint".into(), params)]
            }
            PointerKind::Down => {
                if let Some(h) = self.start_handle_at(cx, p) {
                    self.start_drag = Some((h, p - h.p));
                    self.hover_start = Some((h, p));
                    self.hover_start_owner = Some(h.owner);
                    self.hover = None;
                    return vec![Action::Begin("Width Profile Start".into())];
                }
                self.before_press = Some(self.selected.clone());
                // Only the press right after the click counts as the double-click's second one.
                self.before_click = self.before_click.take().filter(|(_, pressed)| !pressed).map(|(sel, _)| (sel, true));
                let spot = match self.edit_spot_at(cx, p) {
                    Ok(spot) => spot,
                    Err(brushed) => {
                        if !ev.mods.shift {
                            self.selected = None;
                        }
                        return if brushed { vec![Action::Status(KEEPS_SIZE.into())] } else { vec![] };
                    }
                };
                let drag = match Self::hit(cx, &spot, p) {
                    Some((w, part)) => {
                        let seam = Self::merged_seam(cx, spot.owner);
                        let mode = match part {
                            None if ev.mods.alt => Mode::Copy,
                            None => Mode::Move,
                            Some(left) => Mode::Width(ev.mods.alt.then_some(left)),
                        };
                        let moves_with_others = self.moves_with_others(cx, spot.owner, w.t, seam.is_some(), ev.mods.shift, mode);
                        if ev.mods.shift {
                            if !self.toggle(spot.owner, w.t, seam.is_some()) {
                                return vec![];
                            }
                        } else if mode == Mode::Copy || !self.is_selected(spot.owner, w.t, seam.is_some()) {
                            self.selected = Some((spot.owner, vec![w.t]));
                        }
                        let hidden = Self::hidden_seam(cx, spot.owner);
                        let others = Self::points_of(cx, spot.owner, spot.id, spot.sub, hidden).into_iter().filter(|o| o.index != w.index).collect();
                        let group = self.group(cx, spot.owner, mode);
                        let on_seam = seam.is_some_and(|(a, _)| a == w.index);
                        let fixed = mode == Mode::Move && on_seam;
                        let live_alt = self.switches_with_alt(cx, spot.owner, mode, on_seam, moves_with_others, group.as_ref());
                        let spot = Spot { t: w.t, p: w.p, n: w.n, left: w.left, right: w.right, ..spot };
                        let closed =
                            cx.doc.node(spot.id).and_then(|n| n.path_data()).and_then(|p| p.subpaths.get(spot.sub)).is_some_and(|sp| sp.closed);
                        let path_t = stroke_of(cx.doc, spot.owner).map_or(w.t, |st| st.path_t(w.t, closed));
                        Drag {
                            spot,
                            index: Some(w.index),
                            mode,
                            left: w.left,
                            right: w.right,
                            t: w.t,
                            move_dt: 0.0,
                            path_t,
                            path_p: w.p,
                            group,
                            others,
                            press: p,
                            add_on_click: false,
                            blocks_new_point: false,
                            moved: false,
                            fixed,
                            live_alt,
                            round: round_profile(cx.doc, spot.owner),
                        }
                    }
                    None => {
                        let side = (p - spot.p).dot(spot.n) >= 0.0;
                        let raw_occupied = stroke_of(cx.doc, spot.owner).is_some_and(|st| occupied_width_position(st, spot.t));
                        let hidden = Self::hidden_seam_place(cx, spot.owner, spot.t);
                        // A press clear of the point and handle ends edits the one entry
                        // there by index; a discontinuity keeps both entries protected.
                        let unique = if hidden { None } else { Self::unique_entry_at(cx, spot.owner, spot.t) };
                        let at_existing = raw_occupied && !hidden && unique.is_none();
                        self.selected = Some((spot.owner, vec![spot.t]));
                        let mode = Mode::Width(ev.mods.alt.then_some(side));
                        Drag {
                            spot,
                            index: unique,
                            mode,
                            left: spot.left,
                            right: spot.right,
                            t: spot.t,
                            move_dt: 0.0,
                            path_t: 0.0,
                            path_p: spot.p,
                            group: None,
                            others: vec![],
                            press: p,
                            add_on_click: ev.mods.alt && ev.mods.shift && !raw_occupied,
                            blocks_new_point: at_existing,
                            moved: false,
                            fixed: false,
                            live_alt: false,
                            round: round_profile(cx.doc, spot.owner),
                        }
                    }
                };
                let label = if drag.mode == Mode::Copy { "Copy Width Point" } else { "Width Point" };
                self.drag = Some(drag);
                vec![Action::Begin(label.into())]
            }
            PointerKind::Drag => {
                if let Some((h, grab_offset)) = &mut self.start_drag {
                    let Some(NodeKind::Path { path, .. }) = cx.doc.node(h.id).map(|n| &n.kind) else { return vec![] };
                    let Some(sp) = path.subpaths.get(h.sub) else { return vec![] };
                    let target = p - *grab_offset;
                    let Some((_, mut t, mut q, mut tan, _)) = nearest_fraction_continued(sp, target, h.start, h.p, cx.tol(12.0)) else {
                        return vec![];
                    };
                    if ev.mods.shift {
                        let snapped = snap_start_fraction(sp, t);
                        if (snapped - t).abs() > 1e-12
                            && let Some((sq, stan)) = eval_fraction(sp, snapped)
                        {
                            (t, q, tan) = (snapped, sq, stan);
                        }
                    }
                    let start = normalize_profile_start(t);
                    let u = unit_vec(tan);
                    let n = left_normal(u);
                    let left = stroke_of(cx.doc, h.owner)
                        .map(|st| {
                            let shape = (st.align != StrokeAlign::Center).then(|| OwnerFillIndex::new(cx.doc, h.owner)).flatten();
                            let mut scratch = BezPath::new();
                            start_left_reach(st, sp, start, q, n, shape.as_ref(), &mut scratch)
                        })
                        .unwrap_or(h.left);
                    (h.start, h.p, h.tan, h.n, h.left) = (start, q, u, n, left);
                    return vec![Action::Preview(
                        "stroke.widthProfile.setStart".into(),
                        Self::with_select(json!({"id": h.owner.0, "start": start}), cx.select_width_edited_paths),
                    )];
                }
                let Some(d) = &mut self.drag else { return vec![] };
                if d.blocks_new_point || (d.add_on_click && !d.moved && p.distance(d.press) < cx.tol(2.0)) {
                    return vec![];
                }
                d.follow_alt(cx, ev.mods.alt);
                d.moved = true;
                match d.mode {
                    Mode::Width(side) => d.apply_width(cx, &self.snap, p, side),
                    Mode::Move if d.fixed => return vec![],
                    Mode::Move | Mode::Copy => {
                        let Some(NodeKind::Path { path, .. }) = cx.doc.node(d.spot.id).map(|n| &n.kind) else { return vec![] };
                        let Some(sp) = path.subpaths.get(d.spot.sub) else { return vec![] };
                        let Some((_, seg, u, q, _)) = craft_geom::PathData::single(sp.clone()).nearest(p) else { return vec![] };
                        let stroke = stroke_of(cx.doc, d.spot.owner);
                        // An existing width point has priority over a nearby crossing. Dropping
                        // a single point there still makes a discontinuity.
                        let (raw_t, next_t, nq, nn) = if d.group.is_none()
                            && let Some(o) = d.others.iter().find(|o| o.p.distance(q) <= cx.tol(5.0))
                        {
                            (stroke.map_or(o.t, |st| st.path_t(o.t, sp.closed)), o.t, o.p, o.n)
                        } else {
                            let (t, q, n) = self.snap.on_stroke(cx, d.spot.owner, sp, (seg, u, q));
                            (t, stroke.map_or(t, |st| st.profile_t(t, sp.closed)), q, n)
                        };
                        if sp.closed {
                            let mut step = raw_t - d.path_t;
                            if step.abs() > 0.5 && crosses_closed_seam(sp, d.path_t, raw_t, d.path_p.distance(nq)) {
                                step -= step.signum();
                            }
                            d.move_dt += step;
                            d.path_t = raw_t;
                            d.path_p = nq;
                        } else {
                            d.move_dt = next_t - d.spot.t;
                        }
                        Self::stop_slide(cx, d, sp, (next_t, nq, nn));
                    }
                }
                // An indexed edit keeps its target even when its destination moves to an endpoint.
                d.t = d.t.clamp(0.0, 1.0);
                vec![Self::preview(d, cx.select_width_edited_paths)]
            }
            PointerKind::Up => {
                if let Some((h, _)) = self.start_drag.take() {
                    self.hover_start = Some((h, p));
                    return vec![Action::Commit];
                }
                self.release_with_final_sample(cx, ev)
            }
        }
    }
    /// Escape cancels a drag. Between drags Delete/Backspace remove the selected width points and
    /// Escape deselects them; with none selected the keys do what they do with other tools (Clear
    /// deletes the selected objects, and Escape leaves isolation mode, for one). Width points of a
    /// brushed stroke, which show no handles, count as none selected.
    fn claims_key(&self, cx: &ToolContext, key: ToolKey) -> bool {
        matches!(key, ToolKey::Delete | ToolKey::Backspace | ToolKey::Escape)
            && self.drag.is_none()
            && self.start_drag.is_none()
            && self.selected.as_ref().is_some_and(|(id, _)| !self.selected_indices(cx, *id).is_empty() && !self.keeps_size(cx, *id))
    }
    /// A dropped press ends the drag, and the width points selected when the button went down are
    /// selected again.
    fn drop_press(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.drag = None;
        if self.start_drag.take().is_some() {
            self.hover_start = None;
        }
        if let Some(selected) = self.before_press.take() {
            self.selected = selected;
        }
        vec![]
    }
    fn key(&mut self, cx: &ToolContext, key: ToolKey, _mods: Mods) -> Vec<Action> {
        if key == ToolKey::Escape {
            // During a drag: the stroke and the selected width points go back.
            if self.start_drag.take().is_some() {
                self.hover_start = None;
                return vec![Action::Cancel];
            }
            if self.drag.take().is_some() {
                self.selected = self.before_press.take().flatten();
                return vec![Action::Cancel];
            }
            self.selected = None;
            return vec![];
        }
        if !matches!(key, ToolKey::Delete | ToolKey::Backspace) {
            return vec![];
        }
        let Some(id) = self.selected.as_ref().map(|s| s.0) else { return vec![] };
        let indices = self.selected_indices(cx, id);
        if indices.is_empty() {
            return vec![];
        }
        self.selected = None;
        if self.keeps_size(cx, id) {
            return vec![];
        }
        vec![Action::Exec(
            "stroke.widthPoint.remove".into(),
            Self::with_select(json!({"id": id.0, "indices": indices}), cx.select_width_edited_paths),
        )]
    }
    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let mut out = vec![];
        let r = cx.tol(4.0);
        let hover = self.live_hover(cx);
        let focus = self.drag.as_ref().map(|d| d.spot).or(hover);
        let drag_start = self.start_drag.as_ref().map(|(h, _)| (h.owner, h.start));
        // Every subpath's width points of the stroke under the pointer, and of the selected ones'.
        let show = |owner: NodeId, out: &mut Vec<Overlay>| {
            let seam = Self::merged_seam(cx, owner).is_some();
            let start_override = drag_start.filter(|(o, _)| *o == owner).map(|(_, s)| s);
            for w in Self::all_points_at_start(cx, owner, start_override) {
                let sel = self.is_selected(owner, w.t, seam);
                out.push(Overlay::Line { a: w.p + w.n * w.left, b: w.p - w.n * w.right, color: BLUE, dashed: false });
                out.push(Overlay::Path { path: diamond(w.p, r), color: BLUE, width: if sel { 2.5 } else { 1.0 }, dashed: false });
                out.push(Overlay::Handle { p: w.p + w.n * w.left, color: BLUE });
                out.push(Overlay::Handle { p: w.p - w.n * w.right, color: BLUE });
            }
        };
        if let Some(s) = focus {
            show(s.owner, &mut out);
        }
        // Width points selected before their stroke took a brush show no handles: the tool no
        // longer edits them.
        if let Some((owner, _)) = &self.selected
            && focus.is_none_or(|s| s.owner != *owner)
            && cx.editable_in_isolation()(*owner)
            && !self.keeps_size(cx, *owner)
        {
            show(*owner, &mut out);
        }
        if let Some(d) = &self.drag {
            let q = d.spot.p;
            out.push(Overlay::Line { a: q + d.spot.n * d.left, b: q - d.spot.n * d.right, color: BLUE, dashed: false });
            out.push(Overlay::Path { path: diamond(q, r), color: BLUE, width: 2.0, dashed: false });
            if cx.measurement_labels {
                out.push(Overlay::Measure { p: q + d.spot.n * (d.left + r * 3.0), text: format!("W: {}", cx.stroke_unit.readout(d.left + d.right)) });
            }
        } else if let Some(h) = &hover {
            out.push(Overlay::Line { a: h.p + h.n * h.left, b: h.p - h.n * h.right, color: BLUE, dashed: true });
            out.push(Overlay::Path { path: diamond(h.p, r), color: BLUE, width: 1.0, dashed: false });
        }
        if let Some((h, _)) = &self.start_drag {
            let st_drag = stroke_of(cx.doc, h.owner);
            let shape_drag = st_drag.filter(|s| s.align != StrokeAlign::Center).and_then(|_| OwnerFillIndex::new(cx.doc, h.owner));
            let mut scratch = BezPath::new();
            for mut other in self.visible_start_handles(cx) {
                if other.id != h.id || other.sub != h.sub {
                    if other.owner == h.owner
                        && let Some(st) = st_drag
                        && let Some(NodeKind::Path { path, .. }) = cx.doc.node(other.id).map(|n| &n.kind)
                        && let Some(sp) = path.subpaths.get(other.sub)
                        && let Some((qp, tan)) = eval_fraction(sp, h.start)
                    {
                        let u = unit_vec(tan);
                        let n = left_normal(u);
                        let left = start_left_reach(st, sp, h.start, qp, n, shape_drag.as_ref(), &mut scratch);
                        other = StartHandle { owner: other.owner, id: other.id, sub: other.sub, start: h.start, p: qp, tan: u, n, left };
                    }
                    other.push_overlays(cx, false, false, &mut out);
                }
            }
            h.push_overlays(cx, true, true, &mut out);
            if cx.measurement_labels {
                out.push(Overlay::Measure { p: h.center(cx) + h.n * cx.tol(10.0), text: format!("Start: {:.0}%", h.start * 100.0) });
            }
        } else {
            let live_hs = self.live_hover_start(cx);
            for h in self.visible_start_handles(cx) {
                let hovered = live_hs.is_some_and(|hs| hs.id == h.id && hs.sub == h.sub);
                h.push_overlays(cx, hovered, false, &mut out);
            }
        }
        out
    }
    fn cursor(&self, cx: &ToolContext, p: Point, _mods: Mods) -> Cursor {
        if self.drag.is_some() || self.start_drag.is_some() || self.live_hover_start(cx).is_some() {
            return Cursor::WidthPoint;
        }
        // The stroke under the pointer, as the last move found it (no search every frame).
        match self.live_hover(cx) {
            Some(spot) if Self::hit(cx, &spot, p).is_some() => Cursor::WidthPoint,
            Some(_) => Cursor::WidthAdd,
            None => Cursor::Width,
        }
    }
    fn busy(&self) -> bool {
        self.drag.is_some() || self.start_drag.is_some()
    }
    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.snap = WidthSnap::default();
        self.hover = None;
        self.hover_start = None;
        self.hover_start_owner = None;
        if self.drag.take().is_some() || self.start_drag.take().is_some() { vec![Action::Commit] } else { vec![] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PaintDefaults;
    use crate::testutil::*;
    use craft_geom::Point;
    use craft_geom::{PathData, SubPath};
    use vectorcraft_doc::{Appearance, Node, Selection, WidthProfile};

    /// [`crate::testutil::cx`] with the start arrow on.
    fn cx<'a>(doc: &'a Document, selection: &'a Selection, paint: &'a PaintDefaults) -> ToolContext<'a> {
        ToolContext { width_start_arrow: true, ..crate::testutil::cx(doc, selection, paint) }
    }

    /// Every subpath must be closed and start at a smooth anchor.
    #[test]
    fn smooth_closed_start_requires_smooth_closed_members() {
        let corner = SubPath::polyline(&[Point::new(100.0, 100.0), Point::new(200.0, 100.0), Point::new(200.0, 200.0)], true);
        let mut smooth = corner.clone();
        smooth.anchors[0].h_in = Point::new(80.0, 100.0);
        smooth.anchors[0].h_out = Point::new(130.0, 100.0);
        let mut angled = smooth.clone();
        angled.anchors[0].h_in = Point::new(100.0, 80.0);
        let mut open = smooth.clone();
        open.closed = false;

        for (sp, expected) in [(smooth.clone(), true), (angled, false), (corner.clone(), false), (open, false)] {
            let mut d = Document::new(500.0, 500.0);
            let id = d.alloc_id();
            d.insert(Some(d.layers[0].id), 0, Node::path(id, PathData::single(sp), Appearance::default_art())).unwrap();
            assert_eq!(smooth_closed_start(&d, id), expected);
        }

        for (second, expected) in [(corner, false), (smooth.clone(), true)] {
            let mut d = Document::new(500.0, 500.0);
            let (c, a, b) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
            let first = Arc::new(Node::path(a, PathData::single(smooth.clone()), Appearance::default()));
            let second = Arc::new(Node::path(b, PathData::single(second), Appearance::default()));
            let mut comp = Node::new(c, NodeKind::Compound { children: vec![first, second], rule: Default::default() });
            comp.appearance = Appearance::default_art().into();
            d.insert(Some(d.layers[0].id), 0, comp).unwrap();
            assert_eq!(smooth_closed_start(&d, c), expected);
        }
    }

    #[test]
    fn retained_width_picks_follow_isolation_for_delete_and_overlays() {
        let (mut d, id) = doc_three_points();
        let other = d.alloc_id();
        let mut other_node = d.node(id).unwrap().clone();
        other_node.id = other;
        d.insert(Some(d.layers[0].id), 1, other_node).unwrap();
        let (s, p) = (Selection::default(), paint());
        for scope in [None, Some(id), Some(other)] {
            let mut c = cx(&d, &s, &p);
            c.isolation = scope;
            let mut t = WidthTool { selected: Some((id, vec![0.25])), ..Default::default() };
            let allowed = scope != Some(other);
            for key in [ToolKey::Delete, ToolKey::Backspace, ToolKey::Escape] {
                assert_eq!(t.claims_key(&c, key), allowed);
            }
            assert_eq!(!t.overlays(&c).is_empty(), allowed);
            assert_eq!(!t.key(&c, ToolKey::Delete, Mods::default()).is_empty(), allowed);
        }
        let mut missing = d.clone();
        missing.remove(id).unwrap();
        let c = cx(&missing, &s, &p);
        let mut t = WidthTool { selected: Some((id, vec![0.25])), ..Default::default() };
        assert!(!t.claims_key(&c, ToolKey::Delete));
        assert!(t.key(&c, ToolKey::Delete, Mods::default()).is_empty());
        assert!(t.overlays(&c).is_empty());
    }

    fn doc_line() -> (Document, NodeId) {
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let mut ap = Appearance::default_art();
        ap.stroke_mut().unwrap().width = 10.0;
        let path = PathData::single(SubPath::polyline(&[Point::new(100.0, 200.0), Point::new(300.0, 200.0)], false));
        d.insert(Some(l), 0, Node::path(id, path, ap)).unwrap();
        (d, id)
    }

    /// The line with width points at t = 0.25, 0.5 and 0.75 (x = 150, 200, 250; 5 pt either side,
    /// the stroke's own width).
    fn doc_three_points() -> (Document, NodeId) {
        let (mut d, id) = doc_line();
        let points = vec![(0.0, 1.0, 1.0), (0.25, 1.0, 1.0), (0.5, 1.0, 1.0), (0.75, 1.0, 1.0), (1.0, 1.0, 1.0)];
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().profile = Some(WidthProfile { points });
        (d, id)
    }

    fn ev(kind: PointerKind, x: f64, y: f64, mods: Mods) -> PointerEvent {
        PointerEvent::new(kind, x, y).with_mods(mods)
    }

    fn preview(acts: &[Action]) -> (&str, &serde_json::Value) {
        match acts {
            [Action::Preview(cmd, v)] => (cmd.as_str(), v),
            _ => panic!("{acts:?}"),
        }
    }

    /// A selection stored on the closing side of a matched seam highlights the visible marker.
    /// A group width drag includes both entries, and Delete uses the visible seam index.
    #[test]
    fn a_selection_on_the_closing_side_acts_on_the_visible_seam() {
        let mut d = Document::new(500.0, 500.0);
        let layer = d.layers[0].id;
        let id = d.alloc_id();
        let mut ap = Appearance::default_art();
        let stroke = ap.stroke_mut().unwrap();
        stroke.width = 10.0;
        stroke.profile = Some(WidthProfile { points: vec![(0.0, 2.0, 2.0), (0.5, 1.0, 1.0), (1.0 - SAME_T / 2.0, 2.0, 2.0)] });
        let path = PathData::single(SubPath::polyline(&[Point::new(100.0, 100.0), Point::new(200.0, 100.0), Point::new(200.0, 200.0)], true));
        d.insert(Some(layer), 0, Node::path(id, path, ap)).unwrap();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let mut tool = WidthTool { selected: Some((id, vec![1.0 - SAME_T / 2.0])), ..Default::default() };
        let selected_markers = tool.overlays(&c).into_iter().filter(|o| matches!(o, Overlay::Path { width, .. } if *width > 1.0)).count();
        assert_eq!(selected_markers, 1);
        assert!(tool.toggle(id, 0.5, true));
        let group = tool.group(&c, id, Mode::Width(None)).unwrap();
        assert_eq!(group.moving, vec![0, 1, 2]);
        assert_eq!(
            tool.key(&c, ToolKey::Delete, Mods::default()),
            vec![Action::Exec("stroke.widthPoint.remove".into(), json!({"id": id.0, "indices": [0, 1]}))]
        );
    }

    fn doc_square(points: Vec<(f64, f64, f64)>) -> (Document, NodeId) {
        let (mut d, id) = doc_line();
        let node = d.node_mut(id).unwrap();
        if let NodeKind::Path { path, .. } = &mut node.kind {
            *path = PathData::single(SubPath::polyline(
                &[Point::new(100.0, 100.0), Point::new(300.0, 100.0), Point::new(300.0, 300.0), Point::new(100.0, 300.0)],
                true,
            ));
        }
        node.appearance.stroke_mut().unwrap().profile = Some(WidthProfile { points });
        (d, id)
    }

    /// Both seam placeholders at weight are hidden, so a press on the starting corner edits them
    /// through an unindexed preview and a double-click opens the dialog, at the path start and
    /// with a shifted `profile_start`; a visible or open endpoint keeps its indexed edit.
    #[test]
    fn hidden_weight_seam_placeholders_allow_a_corner_edit() {
        let points = vec![(0.0, 1.0, 1.0), (0.375, 2.0, 2.0), (1.0, 1.0, 1.0)];
        for (start, corner, outward) in [(0.0, (100.0, 100.0), (85.0, 85.0)), (0.25, (300.0, 100.0), (315.0, 85.0))] {
            let (mut d, id) = doc_square(points.clone());
            d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().profile_start = start;
            let (s, p) = (Selection::default(), paint());
            let c = cx(&d, &s, &p);
            let mut tool = WidthTool::default();
            assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Down, corner.0, corner.1)), vec![Action::Begin("Width Point".into())]);
            let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, outward.0, outward.1));
            let (command, widths) = preview(&acts);
            assert_eq!((command, &widths["id"]), ("stroke.widthPoint.set", &json!(id.0)));
            assert!(widths.get("index").is_none(), "hidden placeholders take an unindexed edit: {widths}");
            let t = widths["t"].as_f64().unwrap();
            assert!(t <= SAME_T || (1.0 - t) <= SAME_T, "{widths}");
            assert!((widths["left"].as_f64().unwrap() - 15.0).abs() < 1e-6 && (widths["right"].as_f64().unwrap() - 15.0).abs() < 1e-6, "{widths}");
            assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, outward.0, outward.1)), vec![Action::Commit]);

            let mut tool = WidthTool::default();
            let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::DoubleClick, corner.0, corner.1));
            let [Action::Dialog(name, params)] = acts.as_slice() else { panic!("{acts:?}") };
            assert_eq!(name, "widthPoint");
            assert_eq!(&params["id"], &json!(id.0));
            let t = params["t"].as_f64().unwrap();
            assert!(t <= SAME_T || (1.0 - t) <= SAME_T, "{params}");
        }
    }

    #[test]
    fn an_unmatched_seam_edits_its_visible_side_by_index() {
        // A mismatched seam shows its first entry, so the corner press stays indexed.
        let (d, id) = doc_square(vec![(0.0, 2.0, 2.0), (0.375, 1.0, 1.0), (1.0, 1.0, 1.0)]);
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        // Press the visible endpoint's left handle end, not its centre: a centre press moves it.
        let point = WidthTool::all_points(&c, id).into_iter().find(|w| w.index == 0).unwrap();
        assert_eq!(point.t, 0.0);
        let press = point.p + point.n * point.left;
        let target = point.p + point.n * 15.0;
        let inward = point.p - point.n * 15.0;
        let alt = Mods { alt: true, ..Default::default() };
        let mut tool = WidthTool::default();
        assert_eq!(tool.pointer(&c, &ev(PointerKind::Down, press.x, press.y, alt)), vec![Action::Begin("Width Point".into())]);
        let acts = tool.pointer(&c, &ev(PointerKind::Drag, target.x, target.y, alt));
        let (_, widths) = preview(&acts);
        assert_eq!((&widths["id"], &widths["index"]), (&json!(id.0), &json!(0)), "{widths}");
        assert_eq!(widths["t"], 0.0, "{widths}");
        assert!((widths["left"].as_f64().unwrap() - 15.0).abs() < 1e-6, "{widths}");
        assert_eq!(widths["right"], point.right, "{widths}");
        // The same handle dragged across the centre shrinks only its own side, by signed projection.
        let acts = tool.pointer(&c, &ev(PointerKind::Drag, inward.x, inward.y, alt));
        let (_, widths) = preview(&acts);
        assert_eq!(widths["left"], 0.0, "{widths}");
        assert_eq!(widths["right"], point.right, "{widths}");
        assert_eq!(tool.pointer(&c, &ev(PointerKind::Up, inward.x, inward.y, alt)), vec![Action::Commit]);

        // A duplicate entry at the tolerance boundary is no longer a seam pair: its visible
        // entry at the corner keeps the indexed edit.
        let (d, id) = doc_square(vec![(0.0, 1.0, 1.0), (SAME_T, 2.0, 2.0), (0.375, 2.0, 2.0), (1.0, 1.0, 1.0)]);
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let point = WidthTool::all_points(&c, id).into_iter().find(|w| w.index == 1).unwrap();
        let press = point.p + point.n * point.left;
        let target = point.p + point.n * 15.0;
        let mut tool = WidthTool::default();
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Down, press.x, press.y)), vec![Action::Begin("Width Point".into())]);
        let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, target.x, target.y));
        let (_, widths) = preview(&acts);
        assert_eq!((&widths["id"], &widths["index"]), (&json!(id.0), &json!(1)), "{widths}");
        assert!((widths["t"].as_f64().unwrap() - SAME_T).abs() < 1e-12, "{widths}");
        assert!((widths["left"].as_f64().unwrap() - 15.0).abs() < 1e-6 && (widths["right"].as_f64().unwrap() - 15.0).abs() < 1e-6, "{widths}");
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, target.x, target.y)), vec![Action::Commit]);
    }

    #[test]
    fn a_missed_press_preserves_both_sides_of_an_interior_jump() {
        // An interior discontinuity keeps the occupied protection when the press misses handles.
        let (mut d, id) = doc_line();
        let stroke = d.node_mut(id).unwrap().appearance.stroke_mut().unwrap();
        stroke.width = 40.0;
        stroke.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.25, 1.0, 1.5), (0.25, 2.0, 0.75), (1.0, 1.0, 1.0)] });
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let mut tool = WidthTool::default();
        // 7pt from the centre and at least 13pt from every handle end, so no handle is hit.
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 193.0)), vec![Action::Begin("Width Point".into())]);
        assert!(tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 150.0, 187.0)).is_empty());
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 150.0, 187.0)), vec![Action::Commit]);

        // A seam running round the loop keeps the off-seam place instead of an endpoint edit.
        let mut points = vec![(0.0, 1.0, 1.0), (0.25, 3.0, 3.0), (0.75, 1.0, 1.0), (1.0, 1.0, 1.0)];
        WidthProfile::snap_seam(&mut points);
        let (d, id) = doc_square(points);
        assert!(runs_round(&d, id));
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let mut tool = WidthTool::default();
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 100.0, 100.0)), vec![Action::Begin("Width Point".into())]);
        let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 100.0, 85.0));
        let (_, widths) = preview(&acts);
        assert!(widths.get("index").is_none(), "{widths}");
        assert_eq!(widths["t"], WidthProfile::SEAM_INSET, "{widths}");
        assert!((widths["left"].as_f64().unwrap() - 15.0).abs() < 1e-6 && (widths["right"].as_f64().unwrap() - 15.0).abs() < 1e-6, "{widths}");
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 100.0, 85.0)), vec![Action::Commit]);

        // An open endpoint is not a seam: its visible entry keeps the indexed edit.
        let (mut d, id) = doc_line();
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().profile =
            Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 2.0, 2.0), (1.0, 1.0, 1.0)] });
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let point = WidthTool::all_points(&c, id).into_iter().find(|w| w.index == 0).unwrap();
        assert_eq!(point.t, 0.0);
        let press = point.p + point.n * point.left;
        let target = point.p + point.n * 15.0;
        let mut tool = WidthTool::default();
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Down, press.x, press.y)), vec![Action::Begin("Width Point".into())]);
        let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, target.x, target.y));
        let (_, widths) = preview(&acts);
        assert_eq!((&widths["id"], &widths["index"]), (&json!(id.0), &json!(0)), "{widths}");
        assert_eq!(widths["t"], 0.0, "{widths}");
        assert!((widths["left"].as_f64().unwrap() - 15.0).abs() < 1e-6 && (widths["right"].as_f64().unwrap() - 15.0).abs() < 1e-6, "{widths}");
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, target.x, target.y)), vec![Action::Commit]);
    }

    /// A press clear of a point and its handle ends still edits the one entry at the
    /// snapped place by index, on an open endpoint and in an interior handle gap; a
    /// discontinuity keeps both entries protected, and a hidden seam corner 3 pt away
    /// snaps onto the corner for an unindexed edit.
    #[test]
    fn a_missed_press_edits_the_unique_entry_by_index() {
        let (mut d, id) = doc_line();
        let stroke = d.node_mut(id).unwrap().appearance.stroke_mut().unwrap();
        stroke.width = 40.0;
        stroke.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.25, 1.0, 1.0), (0.5, 2.0, 2.0), (1.0, 1.0, 1.0)] });
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        // Past the open endpoint: 7 pt from the centre, far from both handle ends.
        let mut tool = WidthTool::default();
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 93.0, 200.0)), vec![Action::Begin("Width Point".into())]);
        let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 93.0, 187.0));
        let (command, widths) = preview(&acts);
        assert_eq!(
            (command, &widths["id"], &widths["index"], &widths["t"]),
            ("stroke.widthPoint.set", &json!(id.0), &json!(0), &json!(0.0)),
            "{widths}"
        );
        assert!((widths["left"].as_f64().unwrap() - 13.0).abs() < 1e-6 && (widths["right"].as_f64().unwrap() - 13.0).abs() < 1e-6, "{widths}");
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 93.0, 187.0)), vec![Action::Commit]);
        let mut tool = WidthTool::default();
        let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::DoubleClick, 93.0, 200.0));
        let [Action::Dialog(name, params)] = acts.as_slice() else { panic!("{acts:?}") };
        assert_eq!((name.as_str(), &params["id"], &params["index"]), ("widthPoint", &json!(id.0), &json!(0)), "{params}");
        // Interior handle gap: 7 pt from the centre, at least 13 pt from every handle end.
        let mut tool = WidthTool::default();
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 193.0)), vec![Action::Begin("Width Point".into())]);
        let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 150.0, 187.0));
        let (command, widths) = preview(&acts);
        assert_eq!((command, &widths["id"], &widths["index"]), ("stroke.widthPoint.set", &json!(id.0), &json!(1)), "{widths}");
        assert!((widths["t"].as_f64().unwrap() - 0.25).abs() < 1e-12, "{widths}");
        assert!((widths["left"].as_f64().unwrap() - 13.0).abs() < 1e-6 && (widths["right"].as_f64().unwrap() - 13.0).abs() < 1e-6, "{widths}");
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 150.0, 187.0)), vec![Action::Commit]);
        let mut tool = WidthTool::default();
        let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::DoubleClick, 150.0, 193.0));
        let [Action::Dialog(name, params)] = acts.as_slice() else { panic!("{acts:?}") };
        assert_eq!((name.as_str(), &params["id"], &params["index"]), ("widthPoint", &json!(id.0), &json!(1)), "{params}");

        // A discontinuity at the same press keeps both entries protected.
        let (mut d, id) = doc_line();
        let stroke = d.node_mut(id).unwrap().appearance.stroke_mut().unwrap();
        stroke.width = 40.0;
        stroke.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.25, 1.0, 1.5), (0.25, 2.0, 0.75), (1.0, 1.0, 1.0)] });
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let mut tool = WidthTool::default();
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 193.0)), vec![Action::Begin("Width Point".into())]);
        assert!(tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 150.0, 187.0)).is_empty());
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 150.0, 187.0)), vec![Action::Commit]);
        assert!(WidthTool::default().pointer(&c, &PointerEvent::new(PointerKind::DoubleClick, 150.0, 193.0)).is_empty());

        // A hidden seam corner 3 pt along the edge snaps onto the corner.
        let (d, _) = doc_square(vec![(0.0, 1.0, 1.0), (0.375, 2.0, 2.0), (1.0, 1.0, 1.0)]);
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let mut tool = WidthTool::default();
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 103.0, 100.0)), vec![Action::Begin("Width Point".into())]);
        let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 85.0, 85.0));
        let (command, widths) = preview(&acts);
        assert_eq!(command, "stroke.widthPoint.set");
        assert!(widths.get("index").is_none(), "hidden placeholders take an unindexed edit: {widths}");
        assert!(widths["t"].as_f64().unwrap() <= SAME_T, "{widths}");
        assert!((widths["left"].as_f64().unwrap() - 15.0).abs() < 1e-6 && (widths["right"].as_f64().unwrap() - 15.0).abs() < 1e-6, "{widths}");
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 85.0, 85.0)), vec![Action::Commit]);
        let acts = WidthTool::default().pointer(&c, &PointerEvent::new(PointerKind::DoubleClick, 103.0, 100.0));
        let [Action::Dialog(name, params)] = acts.as_slice() else { panic!("{acts:?}") };
        assert_eq!(name, "widthPoint");
        assert!(params.get("index").is_none(), "{params}");
        assert!(params["t"].as_f64().unwrap() <= SAME_T, "{params}");
    }

    /// A radial guide through a radius-60 circle's centre must not collapse a handle
    /// dragged to 2 pt; a transverse guide crossing the normal still snaps to it.
    #[test]
    fn a_radial_guide_does_not_collapse_a_handle_dragged_to_two_points() {
        let circle = craft_geom::shapes::ellipse(Rect::new(140.0, 140.0, 260.0, 260.0));
        let (mut d, id) = doc_line();
        let node = d.node_mut(id).unwrap();
        let NodeKind::Path { path, .. } = &mut node.kind else { panic!("width stroke path") };
        *path = circle;
        let center = Point::new(200.0, 200.0);
        let dir = Vec2::new(40.0f64.to_radians().cos(), 40.0f64.to_radians().sin());
        let crossing = center + dir * 60.0;
        // A 1.5 degree offset at radius 60 stays within the default 2 pt snap tolerance.
        let place_at = center + Vec2::new(41.5f64.to_radians().cos(), 41.5f64.to_radians().sin()) * 60.0;
        let (a, b) = (crossing - dir * 12.0, crossing + dir * 12.0);
        let guide = add_line(&mut d, (a.x, a.y), (b.x, b.y));
        let guide = d.node_mut(guide).unwrap();
        guide.locked = true;
        let NodeKind::Path { guide, .. } = &mut guide.kind else { panic!("radial guide path") };
        *guide = true;
        let (s, paint) = (Selection::default(), paint());
        let c = ToolContext { width_start_arrow: false, guides_visible: true, ..cx(&d, &s, &paint) };
        let mut tool = WidthTool::default();
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Down, place_at.x, place_at.y)), vec![Action::Begin("Width Point".into())]);
        let placed = tool.drag.as_ref().unwrap().spot;
        // The ellipse uses cubic arcs. Check its intersection with the 40 degree guide.
        let radial = Line::new(a, b);
        let outline = &c.doc.node(id).unwrap().path_data().unwrap().subpaths[0];
        let hit = (0..outline.segment_count())
            .find_map(|i| PathSeg::Cubic(outline.segment(i)).intersect_line(radial).first().map(|hit| radial.eval(hit.line_t)))
            .expect("radial crossing");
        assert!(placed.p.distance(hit) < 1e-5, "{placed:?}");
        let handle = placed.p + placed.n * 6.0;
        let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, handle.x, handle.y));
        let (command, widths) = preview(&acts);
        assert_eq!(command, "stroke.widthPoint.set");
        assert!(widths.get("index").is_none());
        let t = widths["t"].as_f64().unwrap();
        let left = widths["left"].as_f64().unwrap() / 5.0;
        let right = widths["right"].as_f64().unwrap() / 5.0;
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, handle.x, handle.y)), vec![Action::Commit]);
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().profile =
            Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (t, left, right), (t + 0.5, 1.0, 1.0), (1.0, 1.0, 1.0)] });
        let c = ToolContext { width_start_arrow: false, guides_visible: true, ..cx(&d, &s, &paint) };
        let point = WidthTool::points_of(&c, id, id, 0, [None, None])[1];
        for from in [point.left, -point.right] {
            let mut tool = WidthTool::default();
            let (press, drag) = (point.p + point.n * from, point.p + point.n * 2.0);
            assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Down, press.x, press.y)), vec![Action::Begin("Width Point".into())]);
            let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, drag.x, drag.y));
            let (command, widths) = preview(&acts);
            assert_eq!((command, &widths["id"], &widths["index"]), ("stroke.widthPoint.set", &json!(id.0), &json!(1)), "{widths}");
            for side in ["left", "right"] {
                assert!((widths[side].as_f64().unwrap() - 2.0).abs() < 1e-6, "{widths}");
            }
            assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, drag.x, drag.y)), vec![Action::Commit]);
        }
        // Control: a transverse guide crossing the normal 4 pt from the centre still snaps.
        let across = point.p + point.n * 4.0;
        let tan = Vec2::new(-point.n.y, point.n.x);
        let (a, b) = (across - tan * 12.0, across + tan * 12.0);
        let guide = add_line(&mut d, (a.x, a.y), (b.x, b.y));
        let guide = d.node_mut(guide).unwrap();
        guide.locked = true;
        let NodeKind::Path { guide, .. } = &mut guide.kind else { panic!("transverse guide path") };
        *guide = true;
        let c = ToolContext { width_start_arrow: false, guides_visible: true, ..cx(&d, &s, &paint) };
        let mut tool = WidthTool::default();
        let (press, drag) = (point.p + point.n * point.left, point.p + point.n * 4.5);
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Down, press.x, press.y)), vec![Action::Begin("Width Point".into())]);
        let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, drag.x, drag.y));
        let (_, widths) = preview(&acts);
        assert!((widths["left"].as_f64().unwrap() - 4.0).abs() < 1e-6 && (widths["right"].as_f64().unwrap() - 4.0).abs() < 1e-6, "{widths}");
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, drag.x, drag.y)), vec![Action::Commit]);
    }

    #[test]
    fn a_group_move_keeps_the_seam_selected_with_one_movable_point() {
        for seam_t in [0.0, 1.0] {
            let (d, id) = doc_square(vec![(0.0, 2.0, 2.0), (0.25, 1.0, 1.0), (1.0, 2.0, 2.0)]);
            let (s, p) = (Selection::default(), paint());
            let c = cx(&d, &s, &p);
            let original = Some((id, vec![seam_t, 0.25]));
            let mut tool = WidthTool { selected: original.clone(), ..Default::default() };
            // Canceling a group drag restores both selected points.
            tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 300.0, 100.0));
            tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 300.0, 200.0));
            assert_eq!(tool.key(&c, ToolKey::Escape, Mods::default()), vec![Action::Cancel]);
            assert_eq!(tool.selected, original);
            tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 300.0, 100.0));
            let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 300.0, 200.0));
            assert_eq!(preview(&actions).0, "stroke.widthProfile.set");
            tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 300.0, 200.0));
            let (owner, selected) = tool.selected.as_ref().unwrap();
            assert_eq!(*owner, id);
            assert_eq!(selected.len(), 2);
            assert!(selected.contains(&seam_t));
            assert!(selected.iter().any(|t| (t - 0.375).abs() < SAME_T));
            // A single selected interior point still uses the single-point command.
            tool.selected = Some((id, vec![0.25]));
            tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 300.0, 100.0));
            let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 300.0, 200.0));
            assert_eq!(preview(&actions).0, "stroke.widthPoint.set");
        }
    }

    /// Two points slid together along a closed path whose width runs on across the start: the one
    /// that reaches the start stops just short of it and stays selected, and the width still runs
    /// on there.
    #[test]
    fn a_group_move_to_a_smooth_start_stops_short_of_it() {
        let mut points = vec![(0.0, 1.0, 1.0), (0.25, 3.0, 3.0), (0.75, 1.0, 1.0), (1.0, 1.0, 1.0)];
        WidthProfile::snap_seam(&mut points);
        let (mut d, id) = doc_square(points);
        let (s, p) = (Selection::default(), paint());
        let mut tool = WidthTool { selected: Some((id, vec![0.25, 0.75])), ..Default::default() };
        let c = cx(&d, &s, &p);
        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 300.0, 100.0));
        let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 200.0, 300.0));
        let (command, params) = preview(&actions);
        assert_eq!(command, "stroke.widthProfile.set");
        let points = serde_json::from_value::<Vec<(f64, f64, f64)>>(params["points"].clone()).unwrap();
        assert!(WidthProfile::has_smooth_seam(&points), "{points:?}");
        tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 200.0, 300.0));
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().profile = Some(WidthProfile { points });
        assert_eq!(tool.selected_indices(&cx(&d, &s, &p), id), vec![1, 2], "{:?}", tool.selected);
    }

    /// A slide that passes a place where every point has the same width still treats the start as
    /// it did at the press, as the previewed command does.
    #[test]
    fn a_slide_keeps_the_seam_it_began_with() {
        let (mut d, id) = doc_square(vec![(0.0, 2.0, 2.0), (0.25, 2.0, 2.0), (0.75, 1.0, 1.0), (0.75, 2.0, 2.0), (1.0, 2.0, 2.0)]);
        let (s, p) = (Selection::default(), paint());
        assert!(runs_round(&d, id));
        let mut tool = WidthTool::default();
        tool.pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, 300.0, 100.0));
        tool.pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Drag, 100.0, 300.0));
        // The preview dropped the point onto the narrow half of the step.
        let points = vec![(0.0, 2.0, 2.0), (0.75, 2.0, 2.0), (0.75, 2.0, 2.0), (1.0, 2.0, 2.0)];
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().profile = Some(WidthProfile { points });
        assert!(!runs_round(&d, id));
        let actions = tool.pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Drag, 100.0, 100.0));
        let t = preview(&actions).1["t"].as_f64().unwrap();
        assert!(t == WidthProfile::SEAM_INSET || t == 1.0 - WidthProfile::SEAM_INSET, "{t}");
    }

    /// A width point nearer the start than a new one can be, dragged away and back, returns to its
    /// own place, whether or not the stroke shows each preview.
    #[test]
    fn a_point_dragged_back_next_to_a_smooth_start_returns_to_its_place() {
        let round = |mut points: Vec<(f64, f64, f64)>| {
            WidthProfile::snap_seam(&mut points);
            points
        };
        for immediate in [true, false] {
            let (mut d, id) = doc_square(round(vec![(0.0, 1.0, 1.0), (5e-5, 2.0, 2.0), (0.25, 1.0, 1.0), (0.75, 3.0, 3.0), (1.0, 1.0, 1.0)]));
            let (s, p) = (Selection::default(), paint());
            let mut tool = WidthTool::default();
            tool.pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, 100.04, 100.0));
            let actions = tool.pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Drag, 200.0, 300.0));
            let (command, params) = preview(&actions);
            assert_eq!(command, "stroke.widthPoint.set");
            assert!((params["t"].as_f64().unwrap() - 0.625).abs() < 1e-9, "{params}");
            if immediate {
                let points = round(vec![(0.0, 1.0, 1.0), (0.25, 1.0, 1.0), (0.625, 2.0, 2.0), (0.75, 3.0, 3.0), (1.0, 1.0, 1.0)]);
                d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().profile = Some(WidthProfile { points });
            }
            let actions = tool.pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Drag, 100.04, 100.0));
            assert_eq!(preview(&actions).1["t"], 5e-5, "immediate={immediate}");
        }
    }

    /// A seam as wide as every other point keeps its handle on a path that starts at a corner, and
    /// can be selected there.
    #[test]
    fn an_even_wide_seam_at_a_corner_keeps_its_handle() {
        let (s, p) = (Selection::default(), paint());
        for (width, shown) in [(2.0, vec![0, 1]), (1.0, vec![1])] {
            let (d, id) = doc_square(vec![(0.0, width, width), (0.5, width, width), (1.0, width, width)]);
            let c = cx(&d, &s, &p);
            assert_eq!(WidthTool::all_points(&c, id).iter().map(|w| w.index).collect::<Vec<_>>(), shown, "{width}");
            let tool = WidthTool { selected: Some((id, vec![0.0, 0.5])), ..Default::default() };
            assert_eq!(tool.selected_indices(&c, id), shown, "{width}");
        }
    }

    /// A width point slid or copied to a smooth start, and a place pressed there, show where the
    /// command puts the point: just past the start, not at it.
    #[test]
    fn a_point_at_a_smooth_start_shows_where_it_goes() {
        let mut points = vec![(0.0, 1.0, 1.0), (0.25, 3.0, 3.0), (0.75, 1.0, 1.0), (1.0, 1.0, 1.0)];
        WidthProfile::snap_seam(&mut points);
        let (mut d, id) = doc_square(points);
        let node = d.node_mut(id).unwrap();
        if let NodeKind::Path { path, .. } = &mut node.kind {
            let corners = [(0.0, 0.0), (20000.0, 0.0), (20000.0, 20000.0), (0.0, 20000.0)].map(|(x, y)| Point::new(x, y));
            *path = PathData::single(SubPath::polyline(&corners, true));
        }
        // The profile starts half way along the top, and its point at 0.25 is half way down the right.
        node.appearance.stroke_mut().unwrap().profile_start = 0.125;
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let want = Point::new(10000.0 + 80000.0 * WidthProfile::SEAM_INSET, 0.0);
        for alt in [false, true] {
            let mut tool = WidthTool::default();
            let mods = Mods { alt, ..Default::default() };
            tool.pointer(&c, &PointerEvent { mods, ..PointerEvent::new(PointerKind::Down, 20000.0, 10000.0) });
            let actions = tool.pointer(&c, &PointerEvent { mods, ..PointerEvent::new(PointerKind::Drag, 10000.0, 0.0) });
            let (command, params) = preview(&actions);
            assert_eq!(command, if alt { "stroke.widthPoint.copy" } else { "stroke.widthPoint.set" });
            assert_eq!(params["t"], WidthProfile::SEAM_INSET);
            let shown = tool.drag.as_ref().unwrap().spot.p;
            assert!(shown.distance(want) < 1e-6, "{alt}: {shown:?}");
        }
        let spot = WidthTool::default().spot_at(&c, Point::new(10000.0, 0.0), &|_| false).unwrap();
        assert!(spot.t == WidthProfile::SEAM_INSET && spot.p.distance(want) < 1e-6, "{spot:?}");
    }

    #[test]
    fn a_group_width_drag_keeps_a_smooth_seam() {
        let mut points = vec![(0.0, 1.0, 1.0), (0.25, 3.0, 3.0), (0.75, 1.0, 1.0), (1.0, 1.0, 1.0)];
        WidthProfile::snap_seam(&mut points);
        let (d, id) = doc_square(points);
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let mut tool = WidthTool { selected: Some((id, vec![0.25, 0.75])), ..Default::default() };
        let w = WidthTool::all_points(&c, id).into_iter().find(|w| w.t == 0.25).unwrap();
        let from = w.p + w.n * w.left;
        let to = w.p + w.n * (w.left + 5.0);
        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, from.x, from.y));
        let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, to.x, to.y));
        let points = tool.drag.as_ref().unwrap().group_points().unwrap();
        assert!(WidthProfile::has_smooth_seam(&points), "{points:?}");
        assert_eq!(points.len(), 4);
        assert_eq!((points[1].0, points[2].0), (0.25, 0.75));
        assert!(points[1].1 > 3.0 && points[1].2 > 3.0);
        assert!(points[2].1 > 1.0 && points[2].2 > 1.0);
        let (command, params) = preview(&actions);
        assert_eq!(command, "stroke.widthProfile.set");
        let sent = serde_json::from_value::<Vec<(f64, f64, f64)>>(params["points"].clone()).unwrap();
        assert!(WidthProfile::has_smooth_seam(&sent), "{sent:?}");
        assert_eq!(sent, points);
    }

    #[test]
    fn a_group_move_keeps_both_seam_entries_with_immediate_or_deferred_previews() {
        for immediate in [true, false] {
            for matched in [true, false] {
                for seam_t in [0.0, 1.0] {
                    for (from, to, dt) in [((300.0, 100.0), (200.0, 300.0), 0.375), ((100.0, 300.0), (300.0, 200.0), -0.375)] {
                        let points = vec![(0.0, 2.0, 2.0), (0.25, 1.0, 1.0), (0.75, 1.0, 1.0), (1.0, 2.0, if matched { 2.0 } else { 3.0 })];
                        let (mut d, id) = doc_square(points);
                        let (s, p) = (Selection::default(), paint());
                        let mut tool = WidthTool { selected: Some((id, vec![seam_t, 0.25, 0.75])), ..Default::default() };
                        let c = cx(&d, &s, &p);
                        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, from.0, from.1));
                        let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, to.0, to.1));
                        let (command, params) = preview(&actions);
                        assert_eq!(command, "stroke.widthProfile.set");
                        let points = serde_json::from_value::<Vec<(f64, f64, f64)>>(params["points"].clone()).unwrap();
                        if immediate {
                            d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().profile = Some(WidthProfile { points: points.clone() });
                        }
                        tool.pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Up, to.0, to.1));
                        // Commit applies the same planned profile after release in either preview mode.
                        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().profile = Some(WidthProfile { points });
                        let c = cx(&d, &s, &p);
                        assert!(WidthTool::merged_seam(&c, id).is_none());
                        let expected = if matched { seam_t } else { (seam_t + dt).clamp(0.0, 1.0) };
                        let selected = &tool.selected.as_ref().unwrap().1;
                        for t in [expected, (0.25 + dt).clamp(0.0, 1.0), (0.75 + dt).clamp(0.0, 1.0)] {
                            assert!(selected.iter().any(|s| (s - t).abs() < SAME_T), "missing {t}: {selected:?}");
                        }
                        let before_toggle = tool.selected.clone();
                        let endpoint = if dt > 0.0 { 1.0 } else { 0.0 };
                        assert!(!tool.toggle(id, endpoint, false));
                        assert!(!tool.is_selected(id, endpoint, false), "one toggle deselects the clamped place");
                        tool.selected = before_toggle;
                        if matched {
                            assert_eq!(tool.selected_indices(&c, id), vec![0, 1, 2, 3]);
                            assert_eq!(
                                tool.key(&c, ToolKey::Delete, Mods::default()),
                                vec![Action::Exec("stroke.widthPoint.remove".into(), json!({"id": id.0, "indices": [0, 1, 2, 3]}))]
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_group_width_drag_selects_a_newly_matched_seam_once() {
        for immediate in [true, false] {
            for closed in [true, false] {
                for remaining in [0.0, 10.0] {
                    let (mut d, id) = doc_square(vec![(0.0, 2.0, 2.0), (0.5, 1.0, 1.0), (1.0, 3.0, 3.0)]);
                    if let NodeKind::Path { path, .. } = &mut d.node_mut(id).unwrap().kind {
                        path.subpaths[0].closed = closed;
                    }
                    let (s, p) = (Selection::default(), paint());
                    let original = Some((id, vec![0.0, 1.0]));
                    let mut tool = WidthTool { selected: original.clone(), ..Default::default() };
                    let (from, to) = if closed { ((115.0, 100.0), (100.0 + remaining, 100.0)) } else { ((100.0, 285.0), (100.0, 300.0 - remaining)) };
                    // Canceling the gesture keeps the original, separate endpoint picks.
                    let c = cx(&d, &s, &p);
                    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, from.0, from.1));
                    tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, to.0, to.1));
                    assert_eq!(tool.key(&c, ToolKey::Escape, Mods::default()), vec![Action::Cancel]);
                    assert_eq!(tool.selected, original);
                    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, from.0, from.1));
                    let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, to.0, to.1));
                    let (command, params) = preview(&actions);
                    assert_eq!(command, "stroke.widthProfile.set");
                    let points = serde_json::from_value::<Vec<(f64, f64, f64)>>(params["points"].clone()).unwrap();
                    if immediate {
                        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().profile = Some(WidthProfile { points: points.clone() });
                    }
                    tool.pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Up, to.0, to.1));
                    d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().profile = Some(WidthProfile { points });
                    let c = cx(&d, &s, &p);
                    let merged = closed && remaining == 0.0;
                    assert_eq!(WidthTool::merged_seam(&c, id).is_some(), merged);
                    assert_eq!(tool.selected.as_ref().unwrap().1.len(), if merged { 1 } else { 2 });
                    let shift = Mods { shift: true, ..Default::default() };
                    tool.pointer(&c, &ev(PointerKind::Down, 100.0, 100.0, shift));
                    tool.pointer(&c, &ev(PointerKind::Up, 100.0, 100.0, shift));
                    assert!(!tool.is_selected(id, 0.0, merged), "one Shift-click deselects the visible start marker");
                    let deletion = tool.key(&c, ToolKey::Delete, Mods::default());
                    if merged {
                        assert!(deletion.is_empty(), "the deselected seam must not be reset");
                    } else {
                        assert_eq!(deletion, vec![Action::Exec("stroke.widthPoint.remove".into(), json!({"id": id.0, "indices": [2]}))]);
                    }
                }
            }
        }
    }

    #[test]
    fn width_placement_and_handles_snap_to_visible_locked_paths() {
        let (mut d, id) = doc_line();
        // A crossing at x=150 and a sloping path through the handle at (150,220).
        let crossing = add_line(&mut d, (150.0, 100.0), (150.0, 300.0));
        let slope = add_line(&mut d, (140.0, 210.0), (170.0, 240.0));
        for target in [crossing, slope] {
            d.node_mut(target).unwrap().locked = true;
        }
        let (s, p) = (Selection::default(), paint());
        let mut tool = WidthTool::default();
        let cases = [(true, true, 1.0, true), (false, true, 1.0, false), (true, true, 3.0, false), (true, false, 1.0, false)];
        for (smart_guides, visible, zoom, snaps) in cases {
            for target in [crossing, slope] {
                d.node_mut(target).unwrap().visible = visible;
            }
            let c = ToolContext { smart_guides, zoom, revision: (1, u64::from(!visible)), ..cx(&d, &s, &p) };
            assert!(tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 120.0)).is_empty());
            tool.pointer(&c, &PointerEvent::new(PointerKind::Move, 152.0, 201.0));
            let hover = tool.hover.unwrap();
            assert_eq!(hover.owner, id);
            assert!((hover.p.x - if snaps { 150.0 } else { 152.0 }).abs() < 1e-5);
            tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 152.0, 201.0));
            let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 151.0, 218.0));
            let (_, v) = preview(&acts);
            assert_eq!(v["id"], json!(id.0));
            assert!((v["t"].as_f64().unwrap() - if snaps { 0.25 } else { 0.26 }).abs() < 1e-6);
            for side in ["left", "right"] {
                assert!((v[side].as_f64().unwrap() - if snaps { 20.0 } else { 18.0 }).abs() < 1e-5, "{v}");
            }
            assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 151.0, 218.0)), vec![Action::Commit]);
        }
    }

    fn add_line(d: &mut Document, a: (f64, f64), b: (f64, f64)) -> NodeId {
        let id = d.alloc_id();
        let path = PathData::single(SubPath::polyline(&[a.into(), b.into()], false));
        d.insert(Some(d.layers[0].id), 0, Node::path(id, path, Appearance::default_art())).unwrap();
        id
    }

    #[test]
    fn width_crossing_near_an_anchor_uses_the_neighboring_segments_fraction_and_normal() {
        let (mut d, owner) = doc_line();
        let guide = add_line(&mut d, (190.0, 202.0), (210.0, 202.0));
        d.node_mut(guide).unwrap().locked = true;
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let (corner, end) = (Point::new(200.0, 200.0), Point::new(200.0, 300.0));
        let snap = WidthSnap::default();

        let open = SubPath::polyline(&[Point::new(100.0, 200.0), corner, end], false);
        let q = Point::new(197.0, 200.0);
        let t = open.segment(0).nearest(q, 1e-9).t;
        let (fraction, position, normal) = snap.on_stroke(&c, owner, &open, (0, t, q));
        assert!((fraction - 0.51).abs() < 1e-6);
        assert!(position.distance(Point::new(200.0, 202.0)) < 1e-6);
        assert_eq!(normal, left_normal(Vec2::new(0.0, 1.0)));

        let isolated = ToolContext { snap_scope: SnapScope { isolated: Some(owner), ..c.snap_scope }, ..c };
        let (_, position, _) = snap.on_stroke(&isolated, owner, &open, (0, t, q));
        assert_eq!(position, q, "changing snap scope drops the cached crossing outside it");
        let c = cx(&d, &s, &p);

        // At the first anchor, only a closed stroke has a preceding segment.
        let q = Point::new(202.0, 200.0);
        for closed in [false, true] {
            let path = SubPath::polyline(&[corner, Point::new(300.0, 200.0), end], closed);
            let t = path.segment(0).nearest(q, 1e-9).t;
            let (fraction, position, normal) = snap.on_stroke(&c, owner, &path, (0, t, q));
            if closed {
                let length = 200.0 + 100.0 * 2.0_f64.sqrt();
                assert!((fraction - (1.0 - 2.0 / length)).abs() < 1e-6);
                assert!(position.distance(Point::new(200.0, 202.0)) < 1e-6);
                assert_eq!(normal, left_normal(Vec2::new(0.0, -1.0)));
            } else {
                assert_eq!(position, q);
            }
        }
    }

    #[test]
    fn width_point_moves_and_alt_copies_snap_to_crossings_after_existing_width_points() {
        let (mut d, id) = doc_three_points();
        for x in [180.0, 197.0] {
            let guide = add_line(&mut d, (x, 100.0), (x, 300.0));
            d.node_mut(guide).unwrap().locked = true;
        }
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        for alt in [false, true] {
            let mods = Mods { alt, ..Default::default() };
            let mut tool = WidthTool::default();
            tool.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, mods));
            for (x, expected) in [(182.0, 0.4), (197.0, 0.5)] {
                let acts = tool.pointer(&c, &ev(PointerKind::Drag, x, 200.0, mods));
                let (cmd, v) = preview(&acts);
                assert_eq!(cmd, if alt { "stroke.widthPoint.copy" } else { "stroke.widthPoint.set" });
                assert_eq!((&v["id"], &v["index"]), (&json!(id.0), &json!(1)));
                assert!((v["t"].as_f64().unwrap() - expected).abs() < 1e-6, "{v}");
            }
        }
    }

    #[test]
    fn width_handle_snaps_on_its_normal_and_only_samples_new_points_on_release() {
        let (s, p) = (Selection::default(), paint());
        let (mut d, id) = doc_three_points();
        add_line(&mut d, (180.0, 160.0), (220.0, 200.0));
        let near = add_line(&mut d, (180.0, 198.0), (220.0, 198.0));
        d.node_mut(near).unwrap().locked = true;
        let c = cx(&d, &s, &p);
        let mut tool = WidthTool::default();
        let alt = Mods { alt: true, ..Default::default() };
        tool.pointer(&c, &ev(PointerKind::Down, 200.0, 195.0, alt));
        let acts = tool.pointer(&c, &ev(PointerKind::Drag, 204.0, 182.0, alt));
        let (_, v) = preview(&acts);
        assert_eq!(v["id"], json!(id.0));
        assert_eq!(v["index"], 2);
        assert!((v["left"].as_f64().unwrap() - 20.0).abs() < 1e-5);
        assert_eq!(v["right"], 5.0);
        // The free pointer is near the slope, but the actual handle is now out of range.
        let acts = tool.pointer(&c, &ev(PointerKind::Drag, 207.0, 187.0, alt));
        assert!((preview(&acts).1["left"].as_f64().unwrap() - 13.0).abs() < 1e-5);
        let acts = tool.pointer(&c, &ev(PointerKind::Drag, 200.0, 201.0, alt));
        assert_eq!(preview(&acts).1["left"], 0.0, "the opposite side cannot pull an Alt drag back across the stroke");

        let mut tool = WidthTool::default();
        tool.pointer(&c, &ev(PointerKind::Down, 200.0, 195.0, alt));
        assert_eq!(
            tool.pointer(&c, &ev(PointerKind::Up, 200.0, 192.0, alt)),
            vec![Action::Commit],
            "a slightly unsteady click on an existing handle sends no width edit"
        );

        let (mut d, id) = doc_line();
        add_line(&mut d, (180.0, 160.0), (220.0, 200.0));
        let c = cx(&d, &s, &p);
        let mut tool = WidthTool::default();
        let mods = Mods { shift: true, ..alt };
        tool.pointer(&c, &ev(PointerKind::Down, 200.0, 199.0, mods));
        let up = tool.pointer(&c, &ev(PointerKind::Up, 204.0, 182.0, mods));
        let [Action::Preview(_, v), Action::Commit] = up.as_slice() else { panic!("{up:?}") };
        assert_eq!(v["id"], json!(id.0));
        assert!((v["left"].as_f64().unwrap() - 20.0).abs() < 1e-5);
        assert_eq!(v["right"], 5.0);
    }

    #[test]
    fn width_handles_ignore_their_own_center_crossing_on_both_sides() {
        let (mut d, id) = doc_three_points();
        let guide = add_line(&mut d, (180.0, 180.0), (220.0, 220.0));
        let guide = d.node_mut(guide).unwrap();
        guide.locked = true;
        let NodeKind::Path { guide, .. } = &mut guide.kind else { panic!("diagonal guide path") };
        *guide = true;

        let (s, p) = (Selection::default(), paint());
        let c = ToolContext { guides_visible: true, ..cx(&d, &s, &p) };
        for direction in [-1.0, 1.0] {
            let mut tool = WidthTool::default();
            let press = PointerEvent::new(PointerKind::Down, 200.0, 200.0 + direction * 5.0);
            assert_eq!(tool.pointer(&c, &press), vec![Action::Begin("Width Point".into())]);
            let drag = PointerEvent::new(PointerKind::Drag, 200.0, 200.0 + direction * 3.0);
            let acts = tool.pointer(&c, &drag);
            let (command, width) = preview(&acts);
            assert_eq!(command, "stroke.widthPoint.set");
            assert_eq!((&width["id"], &width["index"]), (&json!(id.0), &json!(2)));
            for side in ["left", "right"] {
                assert!((width[side].as_f64().unwrap() - 3.0).abs() < 1e-6, "{width}");
            }
        }
    }

    #[test]
    fn width_handle_excludes_the_reconstructed_center_of_a_circle() {
        let circle = craft_geom::shapes::ellipse(Rect::new(140.0, 140.0, 260.0, 260.0));
        let sp = &circle.subpaths[0];
        let curve = sp.segment(0);
        let diagonal = Vec2::new(1.0, -1.0);
        let normal_cross = |center: Point, normal: Vec2, crossing: Point| (crossing - center).cross(diagonal) / normal.cross(diagonal);
        // This crossing on the first cubic acquires center drift in the arc-length round trip.
        let crossing = curve.eval(0.1);
        let place_at = curve.eval(0.115);
        let (mut d, id) = doc_line();
        let node = d.node_mut(id).unwrap();
        let NodeKind::Path { path, .. } = &mut node.kind else { panic!("width stroke path") };
        *path = circle;
        let (a, b) = (crossing - diagonal * 12.0, crossing + diagonal * 12.0);
        let guide = add_line(&mut d, (a.x, a.y), (b.x, b.y));
        let guide = d.node_mut(guide).unwrap();
        guide.locked = true;
        let NodeKind::Path { guide, .. } = &mut guide.kind else { panic!("diagonal guide path") };
        *guide = true;

        let (s, paint) = (Selection::default(), paint());
        let c = ToolContext { width_start_arrow: false, guides_visible: true, ..cx(&d, &s, &paint) };
        let mut tool = WidthTool::default();
        let press = PointerEvent::new(PointerKind::Down, place_at.x, place_at.y);
        assert_eq!(tool.pointer(&c, &press), vec![Action::Begin("Width Point".into())]);
        let placed = tool.drag.as_ref().unwrap().spot;
        assert!(placed.p.distance(crossing) < 1e-5, "{placed:?}");
        let handle = placed.p + placed.n * 6.0;
        let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, handle.x, handle.y));
        let (command, widths) = preview(&acts);
        assert_eq!(command, "stroke.widthPoint.set");
        assert!(widths.get("index").is_none());
        let t = widths["t"].as_f64().unwrap();
        let left = widths["left"].as_f64().unwrap() / 5.0;
        let right = widths["right"].as_f64().unwrap() / 5.0;
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, handle.x, handle.y)), vec![Action::Commit]);
        let points = vec![(0.0, 1.0, 1.0), (t, left, right), (t + 0.5, 1.0, 1.0), (1.0, 1.0, 1.0)];
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().profile = Some(WidthProfile { points });

        let c = ToolContext { width_start_arrow: false, guides_visible: true, ..cx(&d, &s, &paint) };
        let point = WidthTool::points_of(&c, id, id, 0, [None, None])[1];
        let old_target = normal_cross(point.p, point.n, crossing).abs();
        assert!((1e-6..1e-3).contains(&old_target), "{old_target}");
        for (from, to) in [(point.left, 3.0), (-point.right, -3.0)] {
            let mut tool = WidthTool::default();
            let (press, drag) = (point.p + point.n * from, point.p + point.n * to);
            assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Down, press.x, press.y)), vec![Action::Begin("Width Point".into())]);
            let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, drag.x, drag.y));
            let (command, widths) = preview(&acts);
            assert_eq!((command, &widths["id"], &widths["index"]), ("stroke.widthPoint.set", &json!(id.0), &json!(1)));
            for side in ["left", "right"] {
                assert!((widths[side].as_f64().unwrap() - 3.0).abs() < 1e-6, "{widths}");
            }
            assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, drag.x, drag.y)), vec![Action::Commit]);
        }
    }

    #[test]
    fn a_new_width_point_keeps_both_sides_of_a_discontinuity_at_the_crossing() {
        let (mut d, id) = doc_line();
        let stroke = d.node_mut(id).unwrap().appearance.stroke_mut().unwrap();
        stroke.width = 40.0;
        let old = [(0.25, 1.0, 1.5), (0.25, 2.0, 0.75)];
        stroke.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), old[0], old[1], (1.0, 1.0, 1.0)] });
        for x in [150.0, 190.0] {
            let guide = add_line(&mut d, (x, 100.0), (x, 300.0));
            d.node_mut(guide).unwrap().locked = true;
        }
        let (s, paint) = (Selection::default(), paint());
        let c = cx(&d, &s, &paint);
        for (x, expected) in [(153.0, 0.265), (193.0, 0.45)] {
            let mut tool = WidthTool::default();
            let press = PointerEvent::new(PointerKind::Down, x, 193.0);
            assert_eq!(tool.pointer(&c, &press), vec![Action::Begin("Width Point".into())]);
            let drag = PointerEvent::new(PointerKind::Drag, x, 187.0);
            let acts = tool.pointer(&c, &drag);
            let (command, widths) = preview(&acts);
            assert_eq!((command, &widths["id"]), ("stroke.widthPoint.set", &json!(id.0)));
            assert!(widths.get("index").is_none(), "the press missed the existing handles");
            let t = widths["t"].as_f64().unwrap();
            assert!((t - expected).abs() < 1e-6, "{widths}");
            // The engine removes entries within SAME_T of a new point, before inserting it.
            let existing = &stroke_of(&d, id).unwrap().profile.as_ref().unwrap().points;
            let survivors: Vec<_> = existing.iter().copied().filter(|q| q.0 == 0.25 && (q.0 - t).abs() > SAME_T).collect();
            assert_eq!(survivors, old, "both incoming and outgoing sides survive");
            assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, x, 187.0)), vec![Action::Commit]);
        }

        // A press missing the handles can also project directly onto the occupied fraction.
        let mut tool = WidthTool::default();
        let press = PointerEvent::new(PointerKind::Down, 150.0, 193.0);
        assert_eq!(tool.pointer(&c, &press), vec![Action::Begin("Width Point".into())]);
        assert!(tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 150.0, 187.0)).is_empty());
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 150.0, 187.0)), vec![Action::Commit]);
    }

    #[test]
    fn width_crossings_respect_grid_priority() {
        let (mut d, id) = doc_line();
        let guide = add_line(&mut d, (150.0, 100.0), (150.0, 300.0));
        d.node_mut(guide).unwrap().locked = true;
        let (s, p) = (Selection::default(), paint());
        let mut tool = WidthTool::default();
        for (prefer_snap_targets_over_grid, expected) in [(false, 152.0), (true, 150.0), (false, 152.0)] {
            let c = ToolContext { snap_to_grid: true, prefer_snap_targets_over_grid, ..cx(&d, &s, &p) };
            tool.pointer(&c, &PointerEvent::new(PointerKind::Move, 152.0, 201.0));
            let hover = tool.hover.unwrap();
            assert_eq!(hover.owner, id);
            assert!((hover.p.x - expected).abs() < 1e-6, "{hover:?}");
        }
    }

    #[test]
    fn width_targets_follow_the_rebased_interaction_and_the_view() {
        let (mut before, owner) = doc_line();
        let guide = add_line(&mut before, (150.0, 100.0), (150.0, 300.0));
        before.node_mut(guide).unwrap().locked = true;
        let moved = |dx| {
            let mut d = before.clone();
            d.node_mut(guide).unwrap().transform(craft_geom::Affine::translate(Vec2::new(dx, 0.0)), false);
            d
        };
        let (rebased, preview) = (moved(4.0), moved(2.0));
        let (s, p) = (Selection::default(), paint());
        let c = cx(&before, &s, &p);
        let along = PathSeg::Line(Line::new((140.0, 200.0), (160.0, 200.0)));
        let snap = WidthSnap::default();
        let crossing = |context: &ToolContext| snap.crossing(context, owner, along, Point::new(152.0, 200.0), None);
        let assert_x = |context: &ToolContext, expected: f64| {
            let hit = crossing(context).unwrap();
            assert!((hit.x - expected).abs() < 1e-6, "{hit:?} != {expected}");
        };

        assert_x(&c, 150.0);
        let drag = ToolContext { doc: &preview, revision: (0, 1), interaction_doc: Some(&before), interaction_base: Some((&s, 0)), ..c };
        assert_x(&drag, 150.0);
        let updated = ToolContext { interaction_doc: Some(&rebased), interaction_base: Some((&s, 1)), ..drag };
        assert_x(&updated, 154.0);

        let screen = ScreenFrame {
            origin: Point::new(140.0, 190.0),
            right: Vec2::new(1.0, 0.0),
            down: Vec2::new(0.0, 1.0),
            size: (20.0, 20.0),
            bars: (0.0, 0.0),
        };
        let visible = ToolContext { screen: Some(screen), ..updated };
        assert_x(&visible, 154.0);
        let panned = ToolContext { screen: Some(ScreenFrame { origin: Point::new(133.0, 190.0), ..screen }), ..visible };
        assert!(crossing(&panned).is_none(), "a pan drops the offscreen target during a drag");
        assert_x(&visible, 154.0);

        let end = ToolContext { doc: &preview, revision: (0, 2), ..c };
        assert_x(&end, 152.0);
    }

    #[test]
    fn drag_outward_creates_symmetric_width_point() {
        let (d, id) = doc_line();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let mut t = WidthTool::default();
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 201.0)), vec![Action::Begin("Width Point".into())]);
        let acts = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 150.0, 220.0));
        let (cmd, v) = preview(&acts);
        assert_eq!(cmd, "stroke.widthPoint.set");
        assert_eq!(v["id"], json!(id.0));
        assert!((v["t"].as_f64().unwrap() - 0.25).abs() < 1e-3);
        assert!((v["left"].as_f64().unwrap() - 20.0).abs() < 1e-6 && (v["right"].as_f64().unwrap() - 20.0).abs() < 1e-6);
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 150.0, 220.0)), vec![Action::Commit]);
    }

    /// A stroke drawn with the library's Bristle Round brush is left alone: a press or a double-click
    /// sends no command and says why. A brush name the library lacks draws a plain stroke, which the
    /// tool edits as usual, as it does a stroke with the 3 pt. Round Calligraphic brush.
    #[test]
    fn brushed_stroke_is_left_alone_with_a_reason() {
        let (mut d, id) = doc_line();
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().brush = Some("Bristle Round".into());
        let (s, p) = (Selection::default(), paint());
        let mut t = WidthTool::default();
        let c = cx(&d, &s, &p);
        let refused = vec![Action::Status(KEEPS_SIZE.into())];
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 201.0)), refused);
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 150.0, 220.0)), vec![], "no drag began");
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 150.0, 220.0)), vec![]);
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::DoubleClick, 150.0, 201.0)), refused);

        for brush in ["No Such Brush", "3 pt. Round"] {
            d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().brush = Some(brush.into());
            let (mut t, c) = (WidthTool::default(), cx(&d, &s, &p));
            assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 201.0)), vec![Action::Begin("Width Point".into())], "{brush}");
        }
    }

    /// A selected brushed stroke lying on a plain one does not hide the plain one: a press there
    /// edits the plain stroke.
    #[test]
    fn a_plain_stroke_under_a_selected_brushed_one_stays_reachable() {
        let (mut d, _) = doc_line();
        let l = d.layers[0].id;
        let brushed = d.alloc_id();
        let mut ap = Appearance::default_art();
        let st = ap.stroke_mut().unwrap();
        st.width = 10.0;
        st.brush = Some("Bristle Round".into());
        let path = PathData::single(SubPath::polyline(&[Point::new(100.0, 200.0), Point::new(300.0, 200.0)], false));
        d.insert(Some(l), 0, Node::path(brushed, path, ap)).unwrap();
        let (s, p) = (Selection { objects: vec![brushed], ..Default::default() }, paint());
        let mut t = WidthTool::default();
        let c = cx(&d, &s, &p);
        t.pointer(&c, &PointerEvent::new(PointerKind::Move, 150.0, 201.0));
        assert_eq!(t.cursor(&c, Point::new(150.0, 201.0), Mods::default()), Cursor::WidthAdd);
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 201.0)), vec![Action::Begin("Width Point".into())]);
    }

    #[test]
    fn width_hover_rechecks_isolation_without_pointer_motion() {
        let (d, id) = doc_line();
        let (s, p) = (Selection::default(), paint());
        let mut c = cx(&d, &s, &p);
        let mut t = WidthTool::default();
        t.pointer(&c, &PointerEvent::new(PointerKind::Move, 150.0, 201.0));
        assert_eq!(t.cursor(&c, Point::new(150.0, 201.0), Mods::default()), Cursor::WidthAdd);
        c.isolation = Some(NodeId(u64::MAX));
        assert_eq!(t.cursor(&c, Point::new(150.0, 201.0), Mods::default()), Cursor::Width);
        assert!(t.overlays(&c).is_empty());
        c.isolation = Some(id);
        assert_eq!(t.cursor(&c, Point::new(150.0, 201.0), Mods::default()), Cursor::WidthAdd);
    }

    /// A brush applied to the hovered stroke, with the pointer still, takes away its handles and its
    /// edit cursor before the next pointer move.
    #[test]
    fn a_brush_applied_under_a_still_pointer_takes_away_the_hover() {
        let (mut d, id) = doc_line();
        let (s, p) = (Selection::default(), paint());
        let mut t = WidthTool::default();
        let c = cx(&d, &s, &p);
        t.pointer(&c, &PointerEvent::new(PointerKind::Move, 150.0, 201.0));
        assert_eq!(t.cursor(&c, Point::new(150.0, 201.0), Mods::default()), Cursor::WidthAdd);
        assert!(!t.overlays(&c).is_empty());
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().brush = Some("Bristle Round".into());
        let c = ToolContext { revision: (0, 1), ..cx(&d, &s, &p) };
        assert_eq!(t.cursor(&c, Point::new(150.0, 201.0), Mods::default()), Cursor::Width);
        assert!(t.overlays(&c).is_empty());
    }

    /// The brush library is read once per document revision: a Bristle brush added to the library
    /// under a new revision is seen, so a stroke naming it is then left alone.
    #[test]
    fn a_brush_added_to_the_library_is_seen_at_the_next_revision() {
        let (mut d, id) = doc_line();
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().brush = Some("Added Later".into());
        let (s, p) = (Selection::default(), paint());
        let mut t = WidthTool::default();
        let c = cx(&d, &s, &p);
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 201.0)), vec![Action::Begin("Width Point".into())]);
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 150.0, 201.0));
        let mut lib = vectorcraft_brush::library(&d);
        let mut added = vectorcraft_brush::find(&d, "Bristle Round").unwrap();
        added.name = "Added Later".into();
        lib.push(added);
        vectorcraft_brush::store(&mut d, &lib);
        let c = ToolContext { revision: (0, 1), ..cx(&d, &s, &p) };
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 201.0)), vec![Action::Status(KEEPS_SIZE.into())]);
    }

    /// Width points selected before the stroke took a brush show no handles and count as none
    /// selected: the tool leaves Delete and Escape to the app, and removes none.
    #[test]
    fn delete_leaves_the_width_points_of_a_brushed_stroke() {
        let (mut d, id) = doc_line();
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().profile =
            Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 2.0, 2.0), (1.0, 1.0, 1.0)] });
        let (s, p) = (Selection::default(), paint());
        let mut t = WidthTool::default();
        let c = cx(&d, &s, &p);
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 200.0, 200.0));
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 200.0, 200.0));
        assert!(t.claims_key(&c, ToolKey::Delete), "a width point is selected");
        assert!(!t.overlays(&c).is_empty(), "the selected point shows its handles");
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().brush = Some("Bristle Round".into());
        let c = ToolContext { revision: (0, 1), ..cx(&d, &s, &p) };
        assert!(t.overlays(&c).is_empty(), "no handles show on a stroke the tool no longer edits");
        for key in [ToolKey::Delete, ToolKey::Backspace, ToolKey::Escape] {
            assert!(!t.claims_key(&c, key), "{key:?} is the app's");
        }
        assert_eq!(t.key(&c, ToolKey::Delete, Mods::default()), vec![]);
        assert!(t.selected.is_none());
    }

    /// With Shift held, a press or a double-click on a brushed stroke keeps the width points of
    /// another stroke selected, as a Shift-press that misses every stroke does.
    #[test]
    fn shift_on_a_brushed_stroke_keeps_the_selected_width_points() {
        let (mut d, _) = doc_three_points();
        let l = d.layers[0].id;
        let other = d.alloc_id();
        let mut ap = Appearance::default_art();
        let st = ap.stroke_mut().unwrap();
        st.width = 10.0;
        st.brush = Some("Bristle Round".into());
        let path = PathData::single(SubPath::polyline(&[Point::new(100.0, 400.0), Point::new(300.0, 400.0)], false));
        d.insert(Some(l), 0, Node::path(other, path, ap)).unwrap();
        let (s, p) = (Selection::default(), paint());
        let shift = Mods { shift: true, ..Default::default() };
        let mut t = WidthTool::default();
        let c = cx(&d, &s, &p);
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 200.0, 200.0));
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 200.0, 200.0));
        let kept = t.selected.clone();
        assert!(kept.is_some(), "the plain stroke's width point is selected");
        for kind in [PointerKind::Down, PointerKind::DoubleClick] {
            assert_eq!(t.pointer(&c, &ev(kind, 200.0, 401.0, shift)), vec![Action::Status(KEEPS_SIZE.into())]);
            assert_eq!(t.selected, kept, "{kind:?} with Shift keeps the selection");
        }
        assert_eq!(t.pointer(&c, &ev(PointerKind::DoubleClick, 200.0, 401.0, Mods::default())), vec![Action::Status(KEEPS_SIZE.into())]);
        assert!(t.selected.is_none(), "a double-click without Shift deselects");
    }

    /// A press on a brushed stroke deselects the width points of another stroke, as a press that
    /// misses every stroke does, so a later Delete does not edit that other stroke. The cursor over
    /// a brushed stroke offers no edit.
    #[test]
    fn a_press_on_a_brushed_stroke_deselects_and_its_cursor_offers_no_edit() {
        let (mut d, _) = doc_three_points();
        let l = d.layers[0].id;
        let other = d.alloc_id();
        let mut ap = Appearance::default_art();
        let st = ap.stroke_mut().unwrap();
        st.width = 10.0;
        st.brush = Some("Bristle Round".into());
        let path = PathData::single(SubPath::polyline(&[Point::new(100.0, 400.0), Point::new(300.0, 400.0)], false));
        d.insert(Some(l), 0, Node::path(other, path, ap)).unwrap();
        let (s, p) = (Selection::default(), paint());
        let mut t = WidthTool::default();
        let c = cx(&d, &s, &p);
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 200.0, 200.0));
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 200.0, 200.0));
        assert!(t.claims_key(&c, ToolKey::Delete), "the plain stroke's width point is selected");
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 200.0, 401.0)), vec![Action::Status(KEEPS_SIZE.into())]);
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 200.0, 401.0));
        assert!(!t.claims_key(&c, ToolKey::Delete), "nothing is left to delete");
        assert_eq!(t.key(&c, ToolKey::Delete, Mods::default()), vec![]);

        t.pointer(&c, &PointerEvent::new(PointerKind::Move, 200.0, 401.0));
        assert_eq!(t.cursor(&c, Point::new(200.0, 401.0), Mods::default()), Cursor::Width);
        t.pointer(&c, &PointerEvent::new(PointerKind::Move, 220.0, 201.0));
        assert_eq!(t.cursor(&c, Point::new(220.0, 201.0), Mods::default()), Cursor::WidthAdd, "the plain stroke still offers one");
    }

    #[test]
    fn dragging_an_out_of_range_width_point_side_sends_the_endpoint_and_index() {
        let (mut d, id) = doc_line();
        let points = vec![(0.0, 1.0, 1.0), (1.1, 2.0, 2.0)];
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().profile = Some(WidthProfile { points });
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let mut t = WidthTool::default();
        let alt = Mods { alt: true, ..Default::default() };
        t.pointer(&c, &ev(PointerKind::Down, 300.0, 190.0, alt));
        let acts = t.pointer(&c, &ev(PointerKind::Drag, 300.0, 170.0, alt));
        let (cmd, v) = preview(&acts);
        assert_eq!(cmd, "stroke.widthPoint.set");
        assert_eq!(v["id"], json!(id.0));
        assert_eq!(v["index"], json!(1));
        assert_eq!(v["t"].as_f64(), Some(1.0));
        assert!(v["left"].as_f64().unwrap() > 10.0);
        assert_eq!(v["right"].as_f64(), Some(10.0));

        for (mods, want) in [(Mods::default(), "stroke.widthPoint.set"), (alt, "stroke.widthPoint.copy")] {
            let mut t = WidthTool::default();
            t.pointer(&c, &ev(PointerKind::Down, 100.0, 200.0, mods));
            let acts = t.pointer(&c, &ev(PointerKind::Drag, 300.0, 200.0, mods));
            let (cmd, v) = preview(&acts);
            assert_eq!(cmd, want);
            assert_eq!(v["index"], json!(0));
            assert_eq!(v["t"].as_f64(), Some(1.0));
        }
    }

    #[test]
    fn alt_drag_changes_one_side_and_move_slides() {
        let (mut d, id) = doc_line();
        let n = d.node_mut(id).unwrap();
        n.appearance.stroke_mut().unwrap().profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 2.0, 2.0), (1.0, 1.0, 1.0)] });
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let mut t = WidthTool::default();
        // Alt-drag the left handle end (y = 200 - 10) further up.
        let alt = Mods { alt: true, ..Default::default() };
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 200.0, 190.0).with_mods(alt));
        let acts = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 200.0, 170.0).with_mods(alt));
        let (_, v) = preview(&acts);
        assert_eq!(v["index"], json!(1));
        assert!((v["left"].as_f64().unwrap() - 30.0).abs() < 1e-6 && (v["right"].as_f64().unwrap() - 10.0).abs() < 1e-6);
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 200.0, 170.0));
        let del = t.key(&c, ToolKey::Delete, Mods::default());
        assert_eq!(del, vec![Action::Exec("stroke.widthPoint.remove".into(), json!({"id": id.0, "indices": [1]}))]);
        // Drag the centre along the path.
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 200.0, 200.0));
        let acts = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 250.0, 205.0));
        let (_, v) = preview(&acts);
        assert!((v["t"].as_f64().unwrap() - 0.75).abs() < 1e-3);
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 250.0, 205.0));
        assert!(t.selected.as_ref().is_some_and(|(_, ts)| (ts[0] - 0.75).abs() < 1e-3), "the moved point stays selected");
    }

    #[test]
    fn shift_click_selects_several_points_that_drag_together() {
        let (d, id) = doc_three_points();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let mut t = WidthTool::default();
        let (none, shift) = (Mods::default(), Mods { shift: true, ..Default::default() });
        // Click the point at t = 0.25, Shift-click the one at 0.75.
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, none));
        t.pointer(&c, &ev(PointerKind::Up, 150.0, 200.0, none));
        assert_eq!(t.pointer(&c, &ev(PointerKind::Down, 250.0, 200.0, shift)), vec![Action::Begin("Width Point".into())]);
        t.pointer(&c, &ev(PointerKind::Up, 250.0, 200.0, shift));
        assert_eq!(t.selected_indices(&c, id), vec![1, 3]);
        // Dragging one of them 20 pt along moves both by a tenth of the path, as one command.
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, none));
        let acts = t.pointer(&c, &ev(PointerKind::Drag, 170.0, 203.0, none));
        let (cmd, v) = preview(&acts);
        assert_eq!((cmd, &v["ids"]), ("stroke.widthProfile.set", &json!([id.0])));
        let ts: Vec<f64> = v["points"].as_array().unwrap().iter().map(|q| (q[0].as_f64().unwrap() * 1000.0).round() / 1000.0).collect();
        assert_eq!(ts, vec![0.0, 0.35, 0.5, 0.85, 1.0]);
        t.pointer(&c, &ev(PointerKind::Up, 170.0, 203.0, none));
        let (_, sel) = t.selected.clone().unwrap();
        assert!((sel[0] - 0.35).abs() < 1e-3 && (sel[1] - 0.85).abs() < 1e-3, "the selection moves with them: {sel:?}");
        // Widening one handle widens every selected point by as much.
        let mut t = WidthTool { selected: Some((id, vec![0.25, 0.75])), ..Default::default() };
        t.pointer(&c, &ev(PointerKind::Down, 250.0, 195.0, none));
        let acts = t.pointer(&c, &ev(PointerKind::Drag, 250.0, 190.0, none));
        let pts = preview(&acts).1["points"].as_array().unwrap().clone();
        let w = |i: usize, side: usize| (pts[i][side].as_f64().unwrap() * 1e6).round() / 1e6;
        assert_eq!((w(1, 1), w(3, 2), w(2, 1)), (2.0, 2.0, 1.0));
        t.pointer(&c, &ev(PointerKind::Up, 250.0, 190.0, none));
        // Shift-clicking a selected point takes it out again (and drags nothing).
        assert!(t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, shift)).is_empty());
        assert_eq!(t.selected_indices(&c, id), vec![3]);
        // A plain click on one of several selected points selects just that one.
        let mut t = WidthTool { selected: Some((id, vec![0.25, 0.75])), ..Default::default() };
        t.pointer(&c, &ev(PointerKind::Down, 250.0, 200.0, none));
        t.pointer(&c, &ev(PointerKind::Up, 250.0, 200.0, none));
        assert_eq!(t.selected_indices(&c, id), vec![3]);
    }

    #[test]
    fn alt_drag_copies_and_dropping_onto_a_point_snaps_to_it() {
        let (d, id) = doc_three_points();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let mut t = WidthTool::default();
        let alt = Mods { alt: true, ..Default::default() };
        assert_eq!(t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, alt)), vec![Action::Begin("Copy Width Point".into())]);
        let acts = t.pointer(&c, &ev(PointerKind::Drag, 180.0, 200.0, alt));
        let (cmd, v) = preview(&acts);
        assert_eq!((cmd, &v["id"], &v["index"]), ("stroke.widthPoint.copy", &json!(id.0), &json!(1)));
        assert!((v["t"].as_f64().unwrap() - 0.4).abs() < 1e-3);
        t.pointer(&c, &ev(PointerKind::Up, 180.0, 200.0, alt));
        // Sliding the point at 0.25 to within a few pixels of the one at 0.5 lands exactly on it.
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, Mods::default()));
        let acts = t.pointer(&c, &ev(PointerKind::Drag, 197.0, 200.0, Mods::default()));
        let (cmd, v) = preview(&acts);
        assert_eq!((cmd, v["t"].as_f64(), v["index"].as_u64()), ("stroke.widthPoint.set", Some(0.5), Some(1)));
    }

    #[test]
    fn alt_pressed_during_a_center_drag_copies_and_released_moves_again() {
        let (d, id) = doc_three_points();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let (none, alt) = (Mods::default(), Mods { alt: true, ..Default::default() });
        let mut t = WidthTool::default();
        // A plain press on the point at t = 0.25 slides it.
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, none));
        let acts = t.pointer(&c, &ev(PointerKind::Drag, 170.0, 200.0, none));
        let (cmd, v) = preview(&acts);
        assert_eq!((cmd, &v["index"]), ("stroke.widthPoint.set", &json!(1)));
        // Alt pressed partway makes it a copy, leaving the original in place.
        let acts = t.pointer(&c, &ev(PointerKind::Drag, 180.0, 200.0, alt));
        let (cmd, v) = preview(&acts);
        assert_eq!((cmd, &v["id"], &v["index"]), ("stroke.widthPoint.copy", &json!(id.0), &json!(1)));
        assert!((v["t"].as_f64().unwrap() - 0.4).abs() < 1e-3, "{v}");
        t.pointer(&c, &ev(PointerKind::Up, 180.0, 200.0, alt));
        assert!(t.selected.as_ref().is_some_and(|(_, ts)| ts.len() == 1 && (ts[0] - 0.4).abs() < 1e-3), "the copy is selected");
        // An Alt press, with Alt let go before the mouse comes up, slides the point itself.
        let mut t = WidthTool::default();
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, alt));
        assert_eq!(preview(&t.pointer(&c, &ev(PointerKind::Drag, 170.0, 200.0, alt))).0, "stroke.widthPoint.copy");
        let acts = t.pointer(&c, &ev(PointerKind::Drag, 180.0, 200.0, none));
        let (cmd, v) = preview(&acts);
        assert_eq!((cmd, &v["index"]), ("stroke.widthPoint.set", &json!(1)));
        assert!((v["t"].as_f64().unwrap() - 0.4).abs() < 1e-3, "{v}");
        assert_eq!(t.pointer(&c, &ev(PointerKind::Up, 180.0, 200.0, none)), vec![Action::Commit]);
        // Alt pressed after the last drag sample, as the mouse comes up near the point at 0.5,
        // still makes the copy, and it lands on that point.
        let mut t = WidthTool::default();
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, none));
        t.pointer(&c, &ev(PointerKind::Drag, 180.0, 200.0, none));
        let acts = t.pointer(&c, &ev(PointerKind::Up, 197.0, 200.0, alt));
        assert!(
            matches!(acts.as_slice(), [Action::Preview(cmd, v), Action::Commit]
                if cmd == "stroke.widthPoint.copy" && v["index"] == json!(1) && v["t"].as_f64() == Some(0.5)),
            "{acts:?}"
        );
    }

    #[test]
    fn releasing_alt_at_the_end_of_a_center_drag_moves_the_original() {
        let (d, _) = doc_three_points();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let (none, alt) = (Mods::default(), Mods { alt: true, ..Default::default() });
        let mut t = WidthTool::default();
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, alt));
        assert_eq!(preview(&t.pointer(&c, &ev(PointerKind::Drag, 180.0, 200.0, alt))).0, "stroke.widthPoint.copy");
        let acts = t.pointer(&c, &ev(PointerKind::Up, 197.0, 200.0, none));
        assert!(
            matches!(acts.as_slice(), [Action::Preview(cmd, v), Action::Commit]
                if cmd == "stroke.widthPoint.set" && v["index"] == json!(1) && v["t"].as_f64() == Some(0.5)),
            "{acts:?}"
        );
    }

    /// With [`ToolContext::alt_drag_keeps_copy`] on, a center drag that has shown a copy goes on
    /// copying once Alt is let go. An Alt press let go before the drag starts has shown none, so it
    /// slides the point.
    #[test]
    fn with_the_preference_on_a_center_drag_keeps_its_copy() {
        let (d, _) = doc_three_points();
        let (s, p) = (Selection::default(), paint());
        let c = ToolContext { alt_drag_keeps_copy: true, ..cx(&d, &s, &p) };
        let (none, alt) = (Mods::default(), Mods { alt: true, ..Default::default() });
        let mut t = WidthTool::default();
        for press in [alt, none] {
            t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, press));
            t.pointer(&c, &ev(PointerKind::Drag, 170.0, 200.0, alt));
            assert_eq!(preview(&t.pointer(&c, &ev(PointerKind::Drag, 180.0, 200.0, none))).0, "stroke.widthPoint.copy");
            assert_eq!(t.pointer(&c, &ev(PointerKind::Up, 180.0, 200.0, none)), vec![Action::Commit], "the copy shown is kept");
        }
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, alt));
        assert_eq!(preview(&t.pointer(&c, &ev(PointerKind::Drag, 170.0, 200.0, none))).0, "stroke.widthPoint.set");
    }

    #[test]
    fn changing_alt_without_a_center_drag_commits_without_a_preview() {
        let (d, _) = doc_three_points();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let (none, alt) = (Mods::default(), Mods { alt: true, ..Default::default() });
        let mut t = WidthTool::default();
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, none));
        assert_eq!(t.pointer(&c, &ev(PointerKind::Up, 197.0, 200.0, alt)), vec![Action::Commit]);
    }

    #[test]
    fn alt_shift_adds_a_point_to_the_selection_and_keeps_the_drag_a_copy() {
        let (d, id) = doc_three_points();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let alt_shift = Mods { alt: true, shift: true, ..Default::default() };
        let shift = Mods { shift: true, ..Default::default() };
        let mut t = WidthTool { selected: Some((id, vec![0.75])), ..Default::default() };
        assert_eq!(t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, alt_shift)), vec![Action::Begin("Copy Width Point".into())]);
        assert_eq!(t.selected_indices(&c, id), vec![1, 3]);
        assert_eq!(preview(&t.pointer(&c, &ev(PointerKind::Drag, 160.0, 200.0, alt_shift))).0, "stroke.widthPoint.copy");
        let acts = t.pointer(&c, &ev(PointerKind::Drag, 170.0, 200.0, shift));
        let (cmd, v) = preview(&acts);
        assert_eq!((cmd, &v["index"]), ("stroke.widthPoint.copy", &json!(1)));
        assert_eq!(t.pointer(&c, &ev(PointerKind::Up, 170.0, 200.0, shift)), vec![Action::Commit]);
    }

    #[test]
    fn alt_during_a_group_move_or_a_seam_drag_makes_no_copy() {
        let (d, id) = doc_three_points();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let (none, alt) = (Mods::default(), Mods { alt: true, ..Default::default() });
        // Two selected points dragged together stay a move of both.
        let mut t = WidthTool { selected: Some((id, vec![0.25, 0.75])), ..Default::default() };
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, none));
        t.pointer(&c, &ev(PointerKind::Drag, 160.0, 200.0, none));
        let acts = t.pointer(&c, &ev(PointerKind::Drag, 170.0, 200.0, alt));
        let (cmd, v) = preview(&acts);
        assert_eq!((cmd, &v["ids"]), ("stroke.widthProfile.set", &json!([id.0])));
        let ts: Vec<f64> = v["points"].as_array().unwrap().iter().map(|q| (q[0].as_f64().unwrap() * 1000.0).round() / 1000.0).collect();
        assert_eq!(ts, vec![0.0, 0.35, 0.5, 0.85, 1.0], "both points move and none is added");
        t.pointer(&c, &ev(PointerKind::Up, 170.0, 200.0, alt));
        // An Alt-drag copy of one of them stays a copy when Alt is let go: a plain drag would
        // have moved both.
        let mut t = WidthTool { selected: Some((id, vec![0.25, 0.75])), ..Default::default() };
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, alt));
        t.pointer(&c, &ev(PointerKind::Drag, 160.0, 200.0, alt));
        let acts = t.pointer(&c, &ev(PointerKind::Drag, 170.0, 200.0, none));
        assert_eq!(preview(&acts).0, "stroke.widthPoint.copy");
        assert!(matches!(t.pointer(&c, &ev(PointerKind::Up, 170.0, 200.0, none)).as_slice(), [Action::Commit]));
        // An Alt-drag copy of one half of a discontinuous point stays a copy when Alt is let go,
        // since a plain drag would move both halves.
        let (mut d, id) = doc_line();
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().profile =
            Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 1.0, 1.0), (0.5, 2.0, 2.0), (1.0, 1.0, 1.0)] });
        let c = cx(&d, &s, &p);
        let mut t = WidthTool::default();
        t.pointer(&c, &ev(PointerKind::Down, 200.0, 200.0, alt));
        t.pointer(&c, &ev(PointerKind::Drag, 220.0, 200.0, alt));
        let acts = t.pointer(&c, &ev(PointerKind::Drag, 230.0, 200.0, none));
        assert_eq!(preview(&acts).0, "stroke.widthPoint.copy");
        assert!(matches!(t.pointer(&c, &ev(PointerKind::Up, 230.0, 200.0, none)).as_slice(), [Action::Commit]));
        // The seam point of a closed stroke keeps its place, Alt or not.
        let (d, _) = doc_square(vec![(0.0, 2.0, 2.0), (0.5, 1.0, 1.0), (1.0, 2.0, 2.0)]);
        let c = cx(&d, &s, &p);
        let mut t = WidthTool::default();
        t.pointer(&c, &ev(PointerKind::Down, 100.0, 100.0, none));
        assert!(t.pointer(&c, &ev(PointerKind::Drag, 150.0, 100.0, alt)).is_empty());
        t.pointer(&c, &ev(PointerKind::Up, 150.0, 100.0, alt));
    }

    /// A compound path of two 200 pt lines (y = 200 and 300) with a 10 pt stroke on the compound
    /// (its members carry none), a width point at t = 0.5 → (doc, compound, second member).
    fn doc_compound() -> (Document, NodeId, NodeId) {
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let (c, a, b) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
        let line = |id, y| {
            let path = PathData::single(SubPath::polyline(&[Point::new(100.0, y), Point::new(300.0, y)], false));
            std::sync::Arc::new(Node::path(id, path, Appearance::basic(vectorcraft_color::Paint::None, vectorcraft_color::Paint::None, 0.0)))
        };
        let mut comp = Node::new(c, NodeKind::Compound { children: vec![line(a, 200.0), line(b, 300.0)], rule: Default::default() });
        comp.appearance = Appearance::default_art().into();
        let st = comp.appearance.stroke_mut().unwrap();
        st.width = 10.0;
        st.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 1.0, 1.0), (1.0, 1.0, 1.0)] });
        d.insert(Some(l), 0, comp).unwrap();
        (d, c, b)
    }

    #[test]
    fn compound_path_strokes_are_edited_through_the_compound() {
        let (d, c, b) = doc_compound();
        assert_eq!(stroke_owner(&d, b), c);
        let (s, p) = (Selection { objects: vec![c], ..Default::default() }, paint());
        let cx = cx(&d, &s, &p);
        let mut t = WidthTool::default();
        // Drag out from the second member: the compound's stroke gets the width point.
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Down, 150.0, 301.0, Mods::default())), vec![Action::Begin("Width Point".into())]);
        let acts = t.pointer(&cx, &ev(PointerKind::Drag, 150.0, 320.0, Mods::default()));
        let (cmd, v) = preview(&acts);
        assert_eq!((cmd, &v["id"]), ("stroke.widthPoint.set", &json!(c.0)));
        t.pointer(&cx, &ev(PointerKind::Up, 150.0, 320.0, Mods::default()));
        // The width point in the middle of the first member selects (and deletes) the compound's.
        t.pointer(&cx, &ev(PointerKind::Down, 200.0, 200.0, Mods::default()));
        t.pointer(&cx, &ev(PointerKind::Up, 200.0, 200.0, Mods::default()));
        assert!(t.claims_key(&cx, ToolKey::Delete));
        assert_eq!(
            t.key(&cx, ToolKey::Delete, Mods::default()),
            vec![Action::Exec("stroke.widthPoint.remove".into(), json!({"id": c.0, "indices": [1]}))]
        );
    }

    #[test]
    fn escape_deselects_the_width_points() {
        let (d, id) = doc_three_points();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let mut t = WidthTool::default();
        let (none, shift) = (Mods::default(), Mods { shift: true, ..Default::default() });
        // With nothing selected the tool leaves Escape to the app.
        assert!(!t.claims_key(&c, ToolKey::Escape));
        // Select the points at t = 0.25 and 0.75: Escape is the tool's and deselects both, sending
        // nothing to the document.
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, none));
        t.pointer(&c, &ev(PointerKind::Up, 150.0, 200.0, none));
        t.pointer(&c, &ev(PointerKind::Down, 250.0, 200.0, shift));
        t.pointer(&c, &ev(PointerKind::Up, 250.0, 200.0, shift));
        assert_eq!(t.selected_indices(&c, id), vec![1, 3]);
        t.pointer(&c, &ev(PointerKind::Move, 200.0, 202.0, none));
        let thick = |t: &WidthTool| t.overlays(&c).iter().filter(|o| matches!(o, Overlay::Path { width, .. } if *width > 2.0)).count();
        assert_eq!(thick(&t), 2, "the two selected diamonds are drawn selected");
        assert!(t.claims_key(&c, ToolKey::Escape));
        assert!(t.key(&c, ToolKey::Escape, none).is_empty());
        assert!(t.selected_indices(&c, id).is_empty());
        assert_eq!(thick(&t), 0, "no diamond is drawn selected");
        // Delete then removes nothing, and Escape is the app's again.
        assert!(!t.claims_key(&c, ToolKey::Delete) && !t.claims_key(&c, ToolKey::Escape));
        assert!(t.key(&c, ToolKey::Delete, none).is_empty());
    }

    /// Escape during a drag cancels it: the release keeps nothing, and the width points selected
    /// before the press are selected again.
    #[test]
    fn escape_cancels_a_drag() {
        let (d, id) = doc_three_points();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let mut t = WidthTool::default();
        let none = Mods::default();
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, none));
        t.pointer(&c, &ev(PointerKind::Up, 150.0, 200.0, none));
        // Drags that move a point along the path and that widen the stroke.
        for (from, to) in [((200.0, 200.0), (210.0, 200.0)), ((120.0, 201.0), (120.0, 230.0))] {
            t.pointer(&c, &ev(PointerKind::Down, from.0, from.1, none));
            t.pointer(&c, &ev(PointerKind::Drag, to.0, to.1, none));
            assert!(t.busy());
            assert_eq!(t.key(&c, ToolKey::Escape, none), vec![Action::Cancel]);
            assert!(!t.busy());
            assert!(t.pointer(&c, &ev(PointerKind::Up, to.0, to.1, none)).is_empty());
            assert_eq!(t.selected_indices(&c, id), vec![1]);
        }
    }

    #[test]
    fn dropping_a_press_after_escape_keeps_the_restored_width_point() {
        let (d, id) = doc_three_points();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let mut t = WidthTool::default();
        let none = Mods::default();
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, none));
        t.pointer(&c, &ev(PointerKind::Up, 150.0, 200.0, none));
        t.pointer(&c, &ev(PointerKind::Down, 200.0, 200.0, none));
        t.pointer(&c, &ev(PointerKind::Drag, 210.0, 200.0, none));
        assert_eq!(t.key(&c, ToolKey::Escape, none), vec![Action::Cancel]);
        assert_eq!(t.selected_indices(&c, id), vec![1]);
        t.drop_press(&c);
        assert_eq!(t.selected_indices(&c, id), vec![1]);
    }

    /// A dropped press keeps the width points earlier clicks selected: a press away from the
    /// path, dropped, deselects nothing, and a dropped drag of another point ends with the points
    /// selected before it, and its release commits nothing.
    #[test]
    fn a_dropped_press_keeps_the_selected_width_points() {
        let (d, id) = doc_three_points();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let mut t = WidthTool::default();
        let (none, shift) = (Mods::default(), Mods { shift: true, ..Default::default() });
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, none));
        t.pointer(&c, &ev(PointerKind::Up, 150.0, 200.0, none));
        t.pointer(&c, &ev(PointerKind::Down, 250.0, 200.0, shift));
        t.pointer(&c, &ev(PointerKind::Up, 250.0, 200.0, shift));
        assert_eq!(t.selected_indices(&c, id), vec![1, 3]);
        // The engine sends the release after the drop.
        assert!(t.pointer(&c, &ev(PointerKind::Down, 200.0, 450.0, shift)).is_empty());
        assert!(t.drop_press(&c).is_empty());
        assert!(t.pointer(&c, &ev(PointerKind::Up, 200.0, 450.0, shift)).is_empty());
        assert_eq!(t.selected_indices(&c, id), vec![1, 3]);
        assert!(t.pointer(&c, &ev(PointerKind::Down, 200.0, 450.0, none)).is_empty());
        assert!(t.drop_press(&c).is_empty());
        assert!(t.pointer(&c, &ev(PointerKind::Up, 200.0, 450.0, none)).is_empty());
        assert_eq!(t.selected_indices(&c, id), vec![1, 3]);
        assert_eq!(t.pointer(&c, &ev(PointerKind::Down, 200.0, 200.0, none)), vec![Action::Begin("Width Point".into())]);
        t.pointer(&c, &ev(PointerKind::Drag, 220.0, 200.0, none));
        assert!(t.drop_press(&c).is_empty());
        assert!(!t.busy());
        assert!(t.pointer(&c, &ev(PointerKind::Up, 220.0, 200.0, none)).is_empty(), "the release commits nothing");
        assert_eq!(t.selected_indices(&c, id), vec![1, 3]);
    }

    #[test]
    fn width_points_show_on_every_subpath() {
        let (d, c, _) = doc_compound();
        let (s, p) = (Selection { objects: vec![c], ..Default::default() }, paint());
        let cx = cx(&d, &s, &p);
        let mut t = WidthTool::default();
        let handles = |t: &WidthTool| t.overlays(&cx).iter().filter(|o| matches!(o, Overlay::Handle { .. })).count();
        // Hovering one member shows the 3 width points on both (two handle ends each).
        t.pointer(&cx, &ev(PointerKind::Move, 150.0, 302.0, Mods::default()));
        assert_eq!(handles(&t), 3 * 2 * 2);
        // A selected point shows them on every subpath when the pointer is elsewhere.
        t.pointer(&cx, &ev(PointerKind::Down, 200.0, 300.0, Mods::default()));
        t.pointer(&cx, &ev(PointerKind::Up, 200.0, 300.0, Mods::default()));
        t.pointer(&cx, &ev(PointerKind::Move, 450.0, 450.0, Mods::default()));
        assert_eq!(handles(&t), 3 * 2 * 2);
        // One path of two subpaths: both.
        let (mut d2, id) = doc_line();
        let n = d2.node_mut(id).unwrap();
        if let NodeKind::Path { path, .. } = &mut n.kind {
            path.subpaths.push(SubPath::polyline(&[Point::new(100.0, 260.0), Point::new(300.0, 260.0)], false));
        }
        n.appearance.stroke_mut().unwrap().profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 2.0, 2.0), (1.0, 1.0, 1.0)] });
        let s2 = Selection { objects: vec![id], ..Default::default() };
        let cx2 = crate::testutil::cx(&d2, &s2, &p);
        let mut t = WidthTool::default();
        t.pointer(&cx2, &ev(PointerKind::Down, 200.0, 260.0, Mods::default()));
        t.pointer(&cx2, &ev(PointerKind::Up, 200.0, 260.0, Mods::default()));
        t.pointer(&cx2, &ev(PointerKind::Move, 450.0, 450.0, Mods::default()));
        let ends: Vec<Point> = t.overlays(&cx2).iter().filter_map(|o| if let Overlay::Handle { p, .. } = o { Some(*p) } else { None }).collect();
        assert!(ends.iter().any(|q| q.y < 230.0) && ends.iter().any(|q| q.y > 230.0), "both subpaths: {ends:?}");
    }

    #[test]
    fn the_cursor_says_what_a_drag_does() {
        let (d, _) = doc_three_points();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let mut t = WidthTool::default();
        assert_eq!(t.cursor(&c, Point::new(400.0, 400.0), Mods::default()), Cursor::Width);
        t.pointer(&c, &ev(PointerKind::Move, 170.0, 201.0, Mods::default()));
        assert_eq!(t.cursor(&c, Point::new(170.0, 201.0), Mods::default()), Cursor::WidthAdd, "on the stroke: adds a point");
        t.pointer(&c, &ev(PointerKind::Move, 150.0, 200.0, Mods::default()));
        assert_eq!(t.cursor(&c, Point::new(150.0, 200.0), Mods::default()), Cursor::WidthPoint, "on a width point");
        assert_eq!(t.cursor(&c, Point::new(150.0, 195.0), Mods::default()), Cursor::WidthPoint, "on a handle end");
    }

    #[test]
    fn double_click_on_a_width_point_opens_width_point_edit() {
        let (d, id) = doc_three_points();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        for shift in [false, true] {
            let mut t = WidthTool::default();
            let mods = Mods { shift, ..Default::default() };
            let acts = t.pointer(&c, &ev(PointerKind::DoubleClick, 200.0, 195.0, mods));
            let [Action::Dialog(kind, p)] = acts.as_slice() else { panic!("expected Width Point Edit: {acts:?}") };
            assert_eq!(kind, "widthPoint");
            assert_eq!((&p["id"], &p["index"]), (&json!(id.0), &json!(2)));
            assert_eq!(p.get("adjustAdjoining").and_then(serde_json::Value::as_bool).unwrap_or(false), shift);
            assert!(t.pointer(&c, &ev(PointerKind::DoubleClick, 120.0, 250.0, mods)).is_empty(), "not on a stroked path");
        }
    }

    #[test]
    fn double_click_on_one_of_several_selected_points_edits_them_all() {
        let (d, id) = doc_three_points();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let (none, shift) = (Mods::default(), Mods { shift: true, ..Default::default() });
        let click = |t: &mut WidthTool, x: f64, mods: Mods| {
            t.pointer(&c, &ev(PointerKind::Down, x, 200.0, mods));
            t.pointer(&c, &ev(PointerKind::Up, x, 200.0, mods));
        };
        // The events a double-click sends: two clicks, then the double-click.
        let double_click = |t: &mut WidthTool, x: f64, mods: Mods| {
            click(t, x, mods);
            click(t, x, mods);
            match t.pointer(&c, &ev(PointerKind::DoubleClick, x, 200.0, mods)).as_slice() {
                [Action::Dialog(kind, v)] if kind == "widthPoint" => v.clone(),
                acts => panic!("expected Width Point Edit: {acts:?}"),
            }
        };
        for mods in [none, shift] {
            let mut t = WidthTool::default();
            click(&mut t, 150.0, none);
            click(&mut t, 250.0, shift);
            let v = double_click(&mut t, 250.0, mods);
            assert_eq!((&v["id"], &v["indices"]), (&json!(id.0), &json!([1, 3])), "{mods:?}");
            assert!(v.get("index").is_none());
            assert_eq!(v["adjustAdjoining"], json!(mods.shift));
            assert_eq!(t.selected_indices(&c, id), vec![1, 3], "the selection is kept");
            // A point outside the selection edits itself alone, and is selected alone.
            let v = double_click(&mut t, 200.0, none);
            assert_eq!(v["index"], json!(2));
            assert!(v.get("indices").is_none());
            assert_eq!(t.selected_indices(&c, id), vec![2]);
        }
        // With Alt held, a double-click without a drag edits every selected point too.
        let alt = Mods { alt: true, ..Default::default() };
        let mut t = WidthTool::default();
        click(&mut t, 150.0, none);
        click(&mut t, 250.0, shift);
        let v = double_click(&mut t, 250.0, alt);
        assert_eq!((&v["indices"], v.get("index")), (&json!([1, 3]), None));
        assert_eq!(t.selected_indices(&c, id), vec![1, 3], "the selection is kept");
        // An Alt-drag still copies the one point under the pointer, and selects the copy alone.
        t.pointer(&c, &ev(PointerKind::Down, 250.0, 200.0, alt));
        let acts = t.pointer(&c, &ev(PointerKind::Drag, 270.0, 200.0, alt));
        let (cmd, v) = preview(&acts);
        assert_eq!((cmd, &v["index"]), ("stroke.widthPoint.copy", &json!(3)));
        t.pointer(&c, &ev(PointerKind::Up, 270.0, 200.0, alt));
        assert_eq!(t.selected.as_ref().map(|(_, ts)| ts.len()), Some(1));
        // A discontinuous point among them keeps both halves, and double-clicking it keeps the others.
        let (mut d2, _) = doc_line();
        let points = vec![(0.0, 1.0, 1.0), (0.25, 1.0, 1.0), (0.5, 1.0, 1.0), (0.5, 2.0, 2.0), (0.75, 1.0, 1.0), (1.0, 1.0, 1.0)];
        d2.node_mut(id).unwrap().appearance.stroke_mut().unwrap().profile = Some(WidthProfile { points });
        let c2 = cx(&d2, &s, &p);
        let mut t = WidthTool::default();
        for (x, mods) in [(150.0, none), (200.0, shift), (200.0, none), (200.0, none)] {
            t.pointer(&c2, &ev(PointerKind::Down, x, 200.0, mods));
            t.pointer(&c2, &ev(PointerKind::Up, x, 200.0, mods));
        }
        let acts = t.pointer(&c2, &ev(PointerKind::DoubleClick, 200.0, 200.0, none));
        let [Action::Dialog(_, v)] = acts.as_slice() else { panic!("expected Width Point Edit: {acts:?}") };
        assert_eq!(v["indices"], json!([1, 2, 3]));
        // Three points at nearly one place are selected together and all go to the dialog.
        let (mut d3, _) = doc_line();
        let points = vec![(0.0, 1.0, 1.0), (0.5, 1.0, 1.0), (0.5000005, 2.0, 2.0), (0.5000009, 3.0, 3.0), (1.0, 1.0, 1.0)];
        d3.node_mut(id).unwrap().appearance.stroke_mut().unwrap().profile = Some(WidthProfile { points });
        let c3 = cx(&d3, &s, &p);
        let mut t = WidthTool::default();
        for _ in 0..2 {
            t.pointer(&c3, &ev(PointerKind::Down, 200.0, 200.0, none));
            t.pointer(&c3, &ev(PointerKind::Up, 200.0, 200.0, none));
        }
        let acts = t.pointer(&c3, &ev(PointerKind::DoubleClick, 200.0, 200.0, none));
        let [Action::Dialog(_, v)] = acts.as_slice() else { panic!("expected Width Point Edit: {acts:?}") };
        assert_eq!(v["indices"], json!([1, 2, 3]));
        // A click on one of the selected points, then a double-click on it later, edits that point.
        let mut t = WidthTool::default();
        click(&mut t, 150.0, none);
        click(&mut t, 250.0, shift);
        click(&mut t, 250.0, none);
        click(&mut t, 200.0, none);
        let v = double_click(&mut t, 250.0, none);
        assert_eq!(v["index"], json!(3));
    }

    #[test]
    fn alt_shift_click_adds_width_marker_at_current_width_without_dialog() {
        let (d, id) = doc_line();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let alt_shift = Mods { alt: true, shift: true, ..Default::default() };
        let alt = Mods { alt: true, ..Default::default() };
        let shift = Mods { shift: true, ..Default::default() };
        let none = Mods::default();

        // Alt+Shift+Click on a uniform 10 pt stroke at t = 0.25 adds a marker with (5, 5) and no dialog.
        let mut t = WidthTool::default();
        assert_eq!(t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.5, alt_shift)), vec![Action::Begin("Width Point".into())]);
        let up = t.pointer(&c, &ev(PointerKind::Up, 150.0, 200.5, alt_shift));
        let [Action::Preview(cmd, v), Action::Commit] = up.as_slice() else { panic!("expected preview + commit: {up:?}") };
        assert_eq!(cmd, "stroke.widthPoint.set");
        assert_eq!(v["id"], json!(id.0));
        assert!(v.get("index").is_none());
        assert!((v["t"].as_f64().unwrap() - 0.25).abs() < 1e-3);
        assert!((v["left"].as_f64().unwrap() - 5.0).abs() < 1e-6 && (v["right"].as_f64().unwrap() - 5.0).abs() < 1e-6);
        assert!(t.selected.as_ref().is_some_and(|(oid, ts)| *oid == id && ts.len() == 1 && (ts[0] - 0.25).abs() < 1e-3));

        // Sub-threshold pointer jitter (< 2 pt) and releasing modifiers before Up still adds the marker at current width.
        let mut t = WidthTool::default();
        t.pointer(&c, &ev(PointerKind::Down, 200.0, 200.5, alt_shift));
        assert!(t.pointer(&c, &ev(PointerKind::Drag, 200.0, 201.5, alt_shift)).is_empty(), "sub-threshold jitter stays a click");
        let up = t.pointer(&c, &ev(PointerKind::Up, 200.0, 201.5, none));
        let [Action::Preview(cmd, v), Action::Commit] = up.as_slice() else { panic!("expected preview + commit: {up:?}") };
        assert_eq!(cmd, "stroke.widthPoint.set");
        assert!((v["t"].as_f64().unwrap() - 0.5).abs() < 1e-3);
        assert!((v["left"].as_f64().unwrap() - 5.0).abs() < 1e-6 && (v["right"].as_f64().unwrap() - 5.0).abs() < 1e-6);

        // Dragging past the click threshold with Alt+Shift widens one side as an Alt-drag does.
        let mut t = WidthTool::default();
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 201.0, alt_shift));
        let drag = t.pointer(&c, &ev(PointerKind::Drag, 150.0, 220.0, alt_shift));
        let (cmd, v) = preview(&drag);
        assert_eq!(cmd, "stroke.widthPoint.set");
        assert!((v["left"].as_f64().unwrap() - 5.0).abs() < 1e-6 && (v["right"].as_f64().unwrap() - 20.0).abs() < 1e-6);
        assert_eq!(t.pointer(&c, &ev(PointerKind::Up, 150.0, 220.0, alt_shift)), vec![Action::Commit]);

        // Release past the 2 pt threshold without an intermediate Drag still applies as a final width drag.
        let mut t = WidthTool::default();
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 201.0, alt_shift));
        let up = t.pointer(&c, &ev(PointerKind::Up, 150.0, 203.5, alt_shift));
        let [Action::Preview(cmd, v), Action::Commit] = up.as_slice() else { panic!("expected preview + commit: {up:?}") };
        assert_eq!(cmd, "stroke.widthPoint.set");
        assert!((v["left"].as_f64().unwrap() - 5.0).abs() < 1e-6 && (v["right"].as_f64().unwrap() - 3.5).abs() < 1e-6);

        // Plain, Alt-only, and Shift-only clicks without dragging add no marker.
        for mods in [none, alt, shift] {
            let mut t = WidthTool::default();
            assert_eq!(t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.5, mods)), vec![Action::Begin("Width Point".into())]);
            assert_eq!(t.pointer(&c, &ev(PointerKind::Up, 150.0, 200.5, mods)), vec![Action::Commit], "{mods:?}");
        }

        // On a tapered profile, Alt+Shift+Click samples the interpolated widths at the clicked spot.
        let (mut d_taper, tid) = doc_line();
        d_taper.node_mut(tid).unwrap().appearance.stroke_mut().unwrap().profile =
            Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 3.0, 2.0)] });
        let ct = cx(&d_taper, &s, &p);
        let mut t = WidthTool::default();
        t.pointer(&ct, &ev(PointerKind::Down, 200.0, 200.0, alt_shift));
        let up = t.pointer(&ct, &ev(PointerKind::Up, 200.0, 200.0, alt_shift));
        let [Action::Preview(_, v), Action::Commit] = up.as_slice() else { panic!("expected preview + commit: {up:?}") };
        assert!((v["t"].as_f64().unwrap() - 0.5).abs() < 1e-3);
        assert!((v["left"].as_f64().unwrap() - 10.0).abs() < 1e-6 && (v["right"].as_f64().unwrap() - 7.5).abs() < 1e-6);
    }

    #[test]
    fn alt_shift_click_skips_existing_points_dropped_presses_and_double_click_dialogs() {
        let (d, _) = doc_line();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let alt_shift = Mods { alt: true, shift: true, ..Default::default() };
        let none = Mods::default();

        // On an existing (or discontinuous) width point's t, Alt+Shift+Click does not overwrite or collapse it.
        let (mut d_disc, did) = doc_line();
        d_disc.node_mut(did).unwrap().appearance.stroke_mut().unwrap().width = 40.0;
        d_disc.node_mut(did).unwrap().appearance.stroke_mut().unwrap().profile =
            Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 1.0, 1.0), (0.5, 2.0, 2.0), (1.0, 1.0, 1.0)] });
        let cd = cx(&d_disc, &s, &p);
        let mut t = WidthTool::default();
        // Click along the width bar at x = 200 (t = 0.5) away from the centre and handle ends.
        t.pointer(&cd, &ev(PointerKind::Down, 200.0, 190.0, alt_shift));
        assert_eq!(t.pointer(&cd, &ev(PointerKind::Up, 200.0, 190.0, alt_shift)), vec![Action::Commit]);

        // Dropped press cancels without adding a marker and restores prior selection.
        let (d3, id3) = doc_three_points();
        let c3 = cx(&d3, &s, &p);
        let mut t = WidthTool::default();
        t.pointer(&c3, &ev(PointerKind::Down, 150.0, 200.0, none));
        t.pointer(&c3, &ev(PointerKind::Up, 150.0, 200.0, none));
        assert_eq!(t.selected_indices(&c3, id3), vec![1]);
        t.pointer(&c3, &ev(PointerKind::Down, 175.0, 200.0, alt_shift));
        assert!(t.drop_press(&c3).is_empty());
        assert!(t.pointer(&c3, &ev(PointerKind::Up, 175.0, 200.0, alt_shift)).is_empty());
        assert_eq!(t.selected_indices(&c3, id3), vec![1]);

        // A fast second Alt+Shift click (DoubleClick) keeps the newly added point selected and opens no dialog.
        assert!(t.pointer(&c, &ev(PointerKind::DoubleClick, 150.0, 200.5, alt_shift)).is_empty());
        let mut t = WidthTool { selected: Some((id3, vec![0.25])), ..Default::default() };
        assert!(t.pointer(&c3, &ev(PointerKind::Down, 150.0, 200.0, alt_shift)).is_empty());
        assert!(t.pointer(&c3, &ev(PointerKind::Up, 150.0, 200.0, alt_shift)).is_empty());
        assert!(t.pointer(&c3, &ev(PointerKind::DoubleClick, 150.0, 200.0, alt_shift)).is_empty());
        assert_eq!(t.selected_indices(&c3, id3), vec![1]);
    }

    /// With the start arrow off, a closed profiled stroke shows its width points and no triangle,
    /// and the pointer finds nothing where the triangle would be.
    #[test]
    fn start_arrow_off_draws_nothing_and_takes_no_pointer() {
        let (d, id) = doc_square(vec![(0.0, 2.0, 2.0), (0.5, 1.5, 1.5), (1.0, 2.0, 2.0)]);
        let mut s = Selection::default();
        s.objects.push(id);
        let p = paint();
        let on = cx(&d, &s, &p);
        let off = ToolContext { width_start_arrow: false, ..cx(&d, &s, &p) };
        let triangles = |overlays: &[Overlay]| overlays.iter().filter(|o| matches!(o, Overlay::Highlight { .. })).count();
        let at = WidthTool::default().visible_start_handles(&on)[0].center(&on);

        let mut t = WidthTool { selected: Some((id, vec![0.5])), ..Default::default() };
        t.pointer(&off, &ev(PointerKind::Move, at.x, at.y, Mods::default()));
        let shown = t.overlays(&off);
        assert_eq!(triangles(&shown), 0);
        assert!(!shown.iter().any(|o| matches!(o, Overlay::HoverText { .. })), "no tooltip");
        assert!(shown.iter().any(|o| matches!(o, Overlay::Handle { .. })), "the width points still show");
        assert_eq!(t.cursor(&off, at, Mods::default()), Cursor::Width);
        for kind in [PointerKind::Down, PointerKind::Drag, PointerKind::Up] {
            let x = if kind == PointerKind::Down { at.x } else { at.x + 100.0 };
            let acts = t.pointer(&off, &ev(kind, x, at.y, Mods::default()));
            assert!(acts.is_empty(), "{kind:?}: {acts:?}");
        }

        // Turned off while the triangle is hovered, it goes without another pointer move.
        let mut t = WidthTool::default();
        t.pointer(&on, &ev(PointerKind::Move, at.x, at.y, Mods::default()));
        assert_eq!((triangles(&t.overlays(&on)), t.cursor(&on, at, Mods::default())), (1, Cursor::WidthPoint));
        assert_eq!((triangles(&t.overlays(&off)), t.cursor(&off, at, Mods::default())), (0, Cursor::Width));

        // Turned off during a drag, the dragged triangle stays until the release, which commits the
        // drag. Then it is gone, and the next press finds no triangle.
        assert_eq!(t.pointer(&on, &ev(PointerKind::Down, at.x, at.y, Mods::default())), vec![Action::Begin("Width Profile Start".into())]);
        let acts = t.pointer(&off, &ev(PointerKind::Drag, at.x + 50.0, at.y, Mods::default()));
        let [Action::Preview(cmd, v)] = acts.as_slice() else { panic!("expected a preview: {acts:?}") };
        assert_eq!((cmd.as_str(), &v["id"]), ("stroke.widthProfile.setStart", &json!(id.0)));
        assert!(v["start"].as_f64().unwrap() > 0.0, "{v}");
        assert_eq!((triangles(&t.overlays(&off)), t.cursor(&off, at, Mods::default())), (1, Cursor::WidthPoint));
        assert_eq!(t.pointer(&off, &ev(PointerKind::Up, at.x + 50.0, at.y, Mods::default())), vec![Action::Commit]);
        assert_eq!(triangles(&t.overlays(&off)), 0);
        assert!(t.pointer(&off, &ev(PointerKind::Down, at.x, at.y, Mods::default())).is_empty());
    }

    #[test]
    fn unselected_hover_handles_clear_when_leaving_canvas() {
        let (doc, _) = doc_square(WidthProfile::lens().points);
        let (selection, paint) = (Selection::default(), paint());
        let context = cx(&doc, &selection, &paint);
        let mut tool = WidthTool::default();
        tool.pointer(&context, &ev(PointerKind::Move, 100.0, 100.0, Mods::default()));
        assert!(!tool.visible_start_handles(&context).is_empty());
        tool.hover_ended(&context);
        assert!(tool.overlays(&context).is_empty(), "unselected hover-only handles disappear off canvas");
        tool.pointer(&context, &ev(PointerKind::Move, 100.0, 100.0, Mods::default()));
        assert!(!tool.visible_start_handles(&context).is_empty(), "the start handle returns on reentry");
    }

    #[test]
    fn closed_path_start_triangle_shows_arrows_on_hover_and_drags_start() {
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let mut ap = Appearance::default_art();
        {
            let st = ap.stroke_mut().unwrap();
            st.width = 10.0;
            st.profile = Some(WidthProfile::lens());
        }
        let sq = PathData::single(SubPath::polyline(
            &[Point::new(100.0, 100.0), Point::new(200.0, 100.0), Point::new(200.0, 200.0), Point::new(100.0, 200.0)],
            true,
        ));
        d.insert(Some(l), 0, Node::path(id, sq, ap)).unwrap();
        let mut s = Selection::default();
        s.objects.push(id);
        let p = paint();
        let c = cx(&d, &s, &p);

        // Selected closed profiled path shows the starting-point triangle right away, without arrows.
        let mut t = WidthTool::default();
        let idle = t.overlays(&c);
        assert!(idle.iter().any(|o| matches!(o, Overlay::Highlight { .. })), "idle start triangle fill");
        assert_eq!(idle.iter().filter(|o| matches!(o, Overlay::Line { .. })).count(), 0, "no arrows before hover");

        // Hovering the triangle reveals the dashed guide line, two opposite arrows, and HoverText.
        let handle = t.visible_start_handles(&c)[0];
        let mid = handle.center(&c);
        t.pointer(&c, &ev(PointerKind::Move, mid.x, mid.y, Mods::default()));
        let hovered = t.overlays(&c);
        assert_eq!(hovered.iter().filter(|o| matches!(o, Overlay::Line { dashed: false, .. })).count(), 2, "two opposite arrow shafts");
        assert_eq!(hovered.iter().filter(|o| matches!(o, Overlay::Line { dashed: true, .. })).count(), 1, "dashed guide to path start");
        assert!(hovered.iter().any(|o| matches!(o, Overlay::HoverText { .. })), "hover tooltip");
        assert_eq!(t.cursor(&c, mid, Mods::default()), Cursor::WidthPoint);

        // Clicking directly on the starting point's VSW marker still edits the width point, not the start handle.
        assert!(t.start_handle_at(&c, handle.p).is_none(), "width point marker has priority over start triangle");

        // Dragging the triangle preserves the grab offset, previews `stroke.widthProfile.setStart`, and commits on release.
        assert_eq!(t.pointer(&c, &ev(PointerKind::Down, mid.x, mid.y, Mods::default())), vec![Action::Begin("Width Profile Start".into())]);
        let dragged = t.pointer(&c, &ev(PointerKind::Drag, mid.x + 100.0, mid.y, Mods::default()));
        let [Action::Preview(cmd, val)] = dragged.as_slice() else { panic!("expected preview: {dragged:?}") };
        assert_eq!(cmd, "stroke.widthProfile.setStart");
        assert_eq!(val["id"], json!(id.0));
        assert!((val["start"].as_f64().unwrap() - 0.25).abs() < 1e-3, "{val}");
        assert_eq!(t.pointer(&c, &ev(PointerKind::Up, mid.x + 100.0, mid.y, Mods::default())), vec![Action::Commit]);

        // Revalidating cursor when isolation hides the hovered start handle clears Cursor::WidthPoint.
        let mut c_iso = cx(&d, &s, &p);
        c_iso.isolation = Some(NodeId(999));
        assert_eq!(t.cursor(&c_iso, mid, Mods::default()), Cursor::Width);

        // Moving the cursor to the opposite side of the path keeps the triangle on its original side,
        // leaving the opposite side of the starting width marker completely open to edit.
        t.pointer(&c, &ev(PointerKind::Move, 150.0, 150.0, Mods::default()));
        let after_move = t.visible_start_handles(&c)[0];
        assert_eq!(after_move.center(&c), handle.center(&c), "triangle stays on its fixed side");

        // On a narrow closed path, a 1 pt drag on the triangle preserves grab offset instead of jumping to the opposite edge.
        let mut d_narrow = Document::new(500.0, 500.0);
        let ln = d_narrow.layers[0].id;
        let nid = d_narrow.alloc_id();
        let mut nap = Appearance::default_art();
        {
            let st = nap.stroke_mut().unwrap();
            st.width = 10.0;
            st.profile = Some(WidthProfile::lens());
            st.profile_start = 0.125;
        }
        let rect = PathData::single(SubPath::polyline(
            &[Point::new(100.0, 100.0), Point::new(100.0, 200.0), Point::new(120.0, 200.0), Point::new(120.0, 100.0)],
            true,
        ));
        d_narrow.insert(Some(ln), 0, Node::path(nid, rect, nap)).unwrap();
        let mut sn = Selection::default();
        sn.objects.push(nid);
        let cn = cx(&d_narrow, &sn, &p);
        let mut tn = WidthTool::default();
        let nh = tn.visible_start_handles(&cn)[0];
        let nc = nh.center(&cn);
        tn.pointer(&cn, &ev(PointerKind::Down, nc.x, nc.y, Mods::default()));
        let nd = tn.pointer(&cn, &ev(PointerKind::Drag, nc.x, nc.y + 1.0, Mods::default()));
        let [Action::Preview(_, nval)] = nd.as_slice() else { panic!("expected preview: {nd:?}") };
        assert!((nval["start"].as_f64().unwrap() - 0.125).abs() < 0.02, "small drag must stay near 0.125: {nval}");

        // Hovering an unselected closed stroke keeps its triangle reachable across the gap from stroke to triangle.
        let s_empty = Selection::default();
        let c_unsel = cx(&d, &s_empty, &p);
        let mut tu = WidthTool::default();
        tu.pointer(&c_unsel, &ev(PointerKind::Move, 100.0, 100.0, Mods::default()));
        let uh = tu.visible_start_handles(&c_unsel)[0];
        let gap = uh.p.lerp(uh.center(&c_unsel), 0.45);
        tu.pointer(&c_unsel, &ev(PointerKind::Move, gap.x, gap.y, Mods::default()));
        assert!(!tu.visible_start_handles(&c_unsel).is_empty(), "triangle remains visible while crossing gap");
        // Moving onto a triangle base corner still hits and preserves unselected hover.
        let [_, b1, _] = uh.triangle(&c_unsel);
        tu.pointer(&c_unsel, &ev(PointerKind::Move, b1.x, b1.y, Mods::default()));
        assert!(tu.start_handle_at(&c_unsel, b1).is_some(), "triangle base corner hits");
        assert!(!tu.visible_start_handles(&c_unsel).is_empty(), "base corner keeps unselected hover");
        // Seam reach uses incoming width (Taper Start), Outside alignment uses full stroke width,
        // 1-anchor closed paths show no handle, and Shift-dragging snaps to eighths/anchors.
        let mut d_edge = Document::new(500.0, 500.0);
        let le = d_edge.layers[0].id;
        let eid = d_edge.alloc_id();
        let mut eap = Appearance::default_art();
        {
            let st = eap.stroke_mut().unwrap();
            st.width = 20.0;
            st.align = StrokeAlign::Outside;
            st.profile = Some(WidthProfile::taper_start());
        }
        let sq_edge = PathData::single(SubPath::polyline(
            &[Point::new(100.0, 100.0), Point::new(200.0, 100.0), Point::new(200.0, 200.0), Point::new(100.0, 200.0)],
            true,
        ));
        d_edge.insert(Some(le), 0, Node::path(eid, sq_edge, eap)).unwrap();
        let one_id = d_edge.alloc_id();
        let mut oap = Appearance::default_art();
        oap.stroke_mut().unwrap().profile = Some(WidthProfile::lens());
        d_edge
            .insert(
                Some(le),
                1,
                Node::path(one_id, PathData::single(SubPath::new(vec![craft_geom::Anchor::corner(Point::new(50.0, 50.0))], true)), oap),
            )
            .unwrap();
        let se = Selection { objects: vec![eid, one_id], ..Default::default() };
        let ce = cx(&d_edge, &se, &p);
        let mut te = WidthTool::default();
        let ehs = te.visible_start_handles(&ce);
        assert_eq!(ehs.len(), 1, "1-anchor closed subpath produces no start handle");
        assert!((ehs[0].left - 20.0).abs() < 1e-6, "Taper Start + Outside uses full incoming outer reach: {}", ehs[0].left);
        let ec = ehs[0].center(&ce);
        te.pointer(&ce, &ev(PointerKind::Down, ec.x, ec.y, Mods::default()));
        let sdrag = te.pointer(&ce, &ev(PointerKind::Drag, ec.x + 12.0, ec.y, Mods { shift: true, ..Default::default() }));
        let [Action::Preview(_, sval)] = sdrag.as_slice() else { panic!("expected preview: {sdrag:?}") };
        assert!((sval["start"].as_f64().unwrap() - 0.0).abs() < 1e-6, "Shift-drag near 0.03 snaps to 0.0: {sval}");
        te.pointer(&ce, &ev(PointerKind::Up, ec.x + 12.0, ec.y, Mods { shift: true, ..Default::default() }));

        // Grouped move across a shifted profile_start keeps continuous displacement instead of wrapping by +1.0.
        let mut d_grp = Document::new(500.0, 500.0);
        let lg = d_grp.layers[0].id;
        let gid = d_grp.alloc_id();
        let mut gap = Appearance::default_art();
        {
            let st = gap.stroke_mut().unwrap();
            st.width = 10.0;
            st.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.0125, 1.0, 1.0), (0.5, 2.0, 2.0), (1.0, 1.0, 1.0)] });
            st.profile_start = 0.125;
        }
        let sq2 = PathData::single(SubPath::polyline(
            &[Point::new(100.0, 100.0), Point::new(300.0, 100.0), Point::new(300.0, 300.0), Point::new(100.0, 300.0)],
            true,
        ));
        d_grp.insert(Some(lg), 0, Node::path(gid, sq2, gap)).unwrap();
        let sg = Selection::default();
        let cg = cx(&d_grp, &sg, &p);
        let mut tg = WidthTool { selected: Some((gid, vec![0.0125, 0.5])), ..Default::default() };
        assert!(!tg.pointer(&cg, &ev(PointerKind::Down, 210.0, 100.0, Mods::default())).is_empty());
        let gdrag = tg.pointer(&cg, &ev(PointerKind::Drag, 190.0, 100.0, Mods::default()));
        let [Action::Preview(gcmd, gval)] = gdrag.as_slice() else { panic!("expected group preview: {gdrag:?}") };
        assert_eq!(gcmd, "stroke.widthProfile.set");
        let pts: Vec<Vec<f64>> = serde_json::from_value(gval["points"].clone()).unwrap();
        assert!(pts.iter().any(|pt| (pt[0] - 0.475).abs() < 1e-3 && (pt[1] - 2.0).abs() < 1e-6), "second point moves to 0.475: {pts:?}");
        // Clamped active diamond snaps cleanly to the same (200, 100) seam coordinate as `group_points`.
        assert!(
            tg.drag.as_ref().unwrap().spot.p.distance(Point::new(200.0, 100.0)) < 1e-3,
            "clamped diamond sits at (200, 100): {:?}",
            tg.drag.as_ref().unwrap().spot.p
        );

        // Exact half-circuit reversal (0.25 -> 0.75 -> 0.25) returns move_dt back to 0.0 instead of +1.0.
        let mut t_half = WidthTool { selected: Some((gid, vec![0.25, 0.375])), ..Default::default() };
        let mut d_half = Document::new(500.0, 500.0);
        let lh = d_half.layers[0].id;
        let hid = d_half.alloc_id();
        let mut hap = Appearance::default_art();
        {
            let st = hap.stroke_mut().unwrap();
            st.width = 10.0;
            st.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.25, 1.0, 1.0), (0.375, 2.0, 2.0), (1.0, 1.0, 1.0)] });
        }
        let sq3 = PathData::single(SubPath::polyline(
            &[Point::new(100.0, 100.0), Point::new(300.0, 100.0), Point::new(300.0, 300.0), Point::new(100.0, 300.0)],
            true,
        ));
        d_half.insert(Some(lh), 0, Node::path(hid, sq3, hap)).unwrap();
        let ch = cx(&d_half, &sg, &p);
        t_half.selected = Some((hid, vec![0.25, 0.375]));
        assert!(!t_half.pointer(&ch, &ev(PointerKind::Down, 300.0, 100.0, Mods::default())).is_empty());
        assert!(!t_half.pointer(&ch, &ev(PointerKind::Drag, 100.0, 300.0, Mods::default())).is_empty());
        let back = t_half.pointer(&ch, &ev(PointerKind::Drag, 300.0, 100.0, Mods::default()));
        let [Action::Preview(_, bval)] = back.as_slice() else { panic!("expected group preview: {back:?}") };
        let bpts: Vec<Vec<f64>> = serde_json::from_value(bval["points"].clone()).unwrap();
        assert!(bpts.iter().any(|pt| (pt[0] - 0.375).abs() < 1e-3 && (pt[1] - 2.0).abs() < 1e-6), "returns to 0.375: {bpts:?}");

        // Open profiled path shows no starting-point triangle.
        let (mut d_open, oid) = doc_line();
        d_open.node_mut(oid).unwrap().appearance.stroke_mut().unwrap().profile = Some(WidthProfile::lens());
        let mut s_open = Selection::default();
        s_open.objects.push(oid);
        let c_open = cx(&d_open, &s_open, &p);
        let t_open = WidthTool::default();
        assert!(t_open.visible_start_handles(&c_open).is_empty());
    }

    #[test]
    fn start_drag_keeps_the_grabbed_diagonal_at_a_crossing() {
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let bow_sp =
            SubPath::polyline(&[Point::new(100.0, 100.0), Point::new(300.0, 300.0), Point::new(100.0, 300.0), Point::new(300.0, 100.0)], true);
        // Place the start at (196, 196) on segment 0 (~14.06% of perimeter), just before the crossing at (200, 200).
        let start_t0 = bow_sp.segment(0).nearest(Point::new(196.0, 196.0), 1e-12).t;
        let start_at = fraction_at(&bow_sp, 0, start_t0);
        let mut ap = Appearance::default_art();
        ap.stroke_mut().unwrap().width = 10.0;
        ap.stroke_mut().unwrap().profile = Some(WidthProfile::lens());
        ap.stroke_mut().unwrap().profile_start = start_at;
        d.insert(Some(l), 0, Node::path(id, PathData::single(bow_sp.clone()), ap)).unwrap();
        let mut sel = Selection::default();
        sel.objects.push(id);
        let p = paint();
        let c = cx(&d, &sel, &p);
        let mut t = WidthTool::default();
        let h = t.visible_start_handles(&c)[0];
        assert!(h.p.distance(Point::new(196.0, 196.0)) < 1e-3);
        let center = h.center(&c);
        let down = t.pointer(&c, &ev(PointerKind::Down, center.x, center.y, Mods::default()));
        assert_eq!(down, vec![Action::Begin("Width Profile Start".into())]);
        // Dragging by (7, 1) makes the target (203, 197), closer to the crossing diagonal (~65.1%),
        // but must advance only to (200, 200) on the grabbed diagonal.
        let drag = t.pointer(&c, &ev(PointerKind::Drag, center.x + 7.0, center.y + 1.0, Mods::default()));
        let [Action::Preview(cmd, val)] = drag.as_slice() else { panic!("expected preview: {drag:?}") };
        assert_eq!(cmd, "stroke.widthProfile.setStart");
        let start_mid = val["start"].as_f64().unwrap();
        let expected_mid = fraction_at(&bow_sp, 0, 0.5);
        assert!((start_mid - expected_mid).abs() < 1e-3, "stays on grabbed diagonal at crossing: got {start_mid}, want {expected_mid}");
        assert!(t.start_drag.as_ref().unwrap().0.p.distance(Point::new(200.0, 200.0)) < 1e-2);
        // Pulling far away onto the crossing diagonal ((196,196) + (44,-36) = (240,160)) falls back to ordinary projection.
        let away = t.pointer(&c, &ev(PointerKind::Drag, center.x + 44.0, center.y - 36.0, Mods::default()));
        let [Action::Preview(_, away_val)] = away.as_slice() else { panic!("expected preview: {away:?}") };
        let start_away = away_val["start"].as_f64().unwrap();
        assert!((start_away - 0.65).abs() < 0.08, "moving away switches to global projection: got {start_away}");
    }

    #[test]
    fn closed_path_start_handle_hole_and_hover_revalidation() {
        let p = paint();

        // Compound donut hole (outer CW + inner CCW) with Outside alignment detects the hole side.
        let mut d_hole = Document::new(500.0, 500.0);
        let lh = d_hole.layers[0].id;
        let hole_id = d_hole.alloc_id();
        let mut hap = Appearance::default_art();
        {
            let st = hap.stroke_mut().unwrap();
            st.width = 40.0;
            st.align = StrokeAlign::Outside;
            st.profile = Some(WidthProfile::taper_end());
            st.profile_start = 0.125;
        }
        let outer = SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(100.0, 0.0), Point::new(100.0, 100.0), Point::new(0.0, 100.0)], true);
        let inner = SubPath::polyline(&[Point::new(20.0, 20.0), Point::new(20.0, 80.0), Point::new(80.0, 80.0), Point::new(80.0, 20.0)], true);
        d_hole.insert(Some(lh), 0, Node::path(hole_id, PathData::new(vec![outer, inner]), hap)).unwrap();
        let sh = Selection { objects: vec![hole_id], ..Default::default() };
        let ch = cx(&d_hole, &sh, &p);
        let hhs = WidthTool::default().visible_start_handles(&ch);
        assert_eq!(hhs.len(), 2);
        assert!((hhs[1].left - 40.0).abs() < 1e-6, "inner hole Outside stroke reaches +40 into hole: {}", hhs[1].left);

        // Moving profile_start away (e.g. via Undo) while pointer stays still drops hover state.
        let mut d_mv = Document::new(500.0, 500.0);
        let lm = d_mv.layers[0].id;
        let mid_id = d_mv.alloc_id();
        let mut map = Appearance::default_art();
        map.stroke_mut().unwrap().profile = Some(WidthProfile::lens());
        let msq = PathData::single(SubPath::polyline(
            &[Point::new(100.0, 100.0), Point::new(200.0, 100.0), Point::new(200.0, 200.0), Point::new(100.0, 200.0)],
            true,
        ));
        d_mv.insert(Some(lm), 0, Node::path(mid_id, msq, map)).unwrap();
        let sm = Selection { objects: vec![mid_id], ..Default::default() };
        let cm0 = cx(&d_mv, &sm, &p);
        let mut tm = WidthTool::default();
        let mh0 = tm.visible_start_handles(&cm0)[0];
        let mc0 = mh0.center(&cm0);
        tm.pointer(&cm0, &ev(PointerKind::Move, mc0.x, mc0.y, Mods::default()));
        assert_eq!(tm.cursor(&cm0, mc0, Mods::default()), Cursor::WidthPoint);
        d_mv.node_mut(mid_id).unwrap().appearance.stroke_mut().unwrap().profile_start = 0.5;
        let cm1 = cx(&d_mv, &sm, &p);
        assert_eq!(tm.cursor(&cm1, mc0, Mods::default()), Cursor::Width, "relocated start handle clears hover cursor");
        assert_eq!(
            tm.overlays(&cm1).iter().filter(|o| matches!(o, Overlay::HoverText { .. })).count(),
            0,
            "relocated start handle clears hover arrows/tooltip"
        );

        // Dragging start_handle from an overlapped interior edge (.625) to an exposed outside edge (.125)
        // updates h.left live during the drag for Outside alignment.
        let mut d_ov = Document::new(500.0, 500.0);
        let lo = d_ov.layers[0].id;
        let ov_id = d_ov.alloc_id();
        let mut oap = Appearance::default_art();
        {
            let st = oap.stroke_mut().unwrap();
            st.width = 20.0;
            st.align = StrokeAlign::Outside;
            st.profile = Some(WidthProfile::taper_end());
            st.profile_start = 0.625;
        }
        let r1 = SubPath::polyline(&[Point::new(100.0, 100.0), Point::new(300.0, 100.0), Point::new(300.0, 300.0), Point::new(100.0, 300.0)], true);
        let r2 = SubPath::polyline(&[Point::new(0.0, 200.0), Point::new(250.0, 200.0), Point::new(250.0, 400.0), Point::new(0.0, 400.0)], true);
        d_ov.insert(Some(lo), 0, Node::path(ov_id, PathData::new(vec![r1, r2]), oap)).unwrap();
        let so = Selection { objects: vec![ov_id], ..Default::default() };
        let co = cx(&d_ov, &so, &p);
        let mut to = WidthTool::default();
        let h0 = to.visible_start_handles(&co)[0];
        assert_eq!(h0.left, 0.0, "overlapped bottom edge starts with 0 outer reach");
        let hc0 = h0.tip(&co) + h0.n * co.tol(12.0);
        to.pointer(&co, &ev(PointerKind::Down, hc0.x, hc0.y, Mods::default()));
        // Drag from bottom edge (200, 300) to exposed top edge (200, 100).
        to.pointer(&co, &ev(PointerKind::Drag, hc0.x, hc0.y - 200.0, Mods::default()));
        let active_h = to.start_drag.as_ref().unwrap().0;
        assert!((active_h.left - 20.0).abs() < 1e-6, "exposed top edge recomputes h.left to 20: {}", active_h.left);
        to.pointer(&co, &ev(PointerKind::Up, hc0.x, hc0.y - 200.0, Mods::default()));
    }

    #[test]
    fn start_probe_stays_local_near_overlap() {
        let p = paint();
        // Long edge (10,000 pt) with start at 1/8500 stays clear of an overlapping sibling contour
        // starting just 5 pt past x = 100.
        let mut d = Document::new(11000.0, 500.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let mut ap = Appearance::default_art();
        {
            let st = ap.stroke_mut().unwrap();
            st.width = 20.0;
            st.align = StrokeAlign::Outside;
            st.profile = Some(WidthProfile::taper_end());
            st.profile_start = 1.0 / 8500.0;
        }
        let main_rect =
            SubPath::polyline(&[Point::new(100.0, 100.0), Point::new(10100.0, 100.0), Point::new(10100.0, 200.0), Point::new(100.0, 200.0)], true);
        let sibling =
            SubPath::polyline(&[Point::new(105.0, 50.0), Point::new(500.0, 50.0), Point::new(500.0, 200.0), Point::new(105.0, 200.0)], true);
        d.insert(Some(l), 0, Node::path(id, PathData::new(vec![main_rect, sibling]), ap)).unwrap();
        let sel = Selection { objects: vec![id], ..Default::default() };
        let c = cx(&d, &sel, &p);
        let hs = WidthTool::default().visible_start_handles(&c);
        assert!((hs[0].left - 20.0).abs() < 1e-6, "start near x=102.4 stays outside sibling overlap: {}", hs[0].left);
    }

    #[test]
    fn visible_width_handle_beats_start_triangle() {
        let p = paint();
        let mut d2 = Document::new(500.0, 500.0);
        let l2 = d2.layers[0].id;
        let owner_b = d2.alloc_id();
        let mut ap_b = Appearance::default_art();
        {
            let st = ap_b.stroke_mut().unwrap();
            st.width = 40.0;
            // Start at t=0 has narrow half-width 4 pt (so tri_center is 11 pt off centerline: within
            // `edit_spot_at` reach=24, yet outside `owner_b`'s own width handle tol=5).
            st.profile = Some(WidthProfile { points: vec![(0.0, 0.2, 0.2), (0.5, 1.0, 1.0), (1.0, 0.2, 0.2)] });
        }
        let path_b = PathData::single(SubPath::polyline(
            &[Point::new(100.0, 180.0), Point::new(200.0, 180.0), Point::new(200.0, 240.0), Point::new(100.0, 240.0)],
            true,
        ));
        d2.insert(Some(l2), 0, Node::path(owner_b, path_b, ap_b)).unwrap();
        let sel_b = Selection { objects: vec![owner_b], ..Default::default() };
        let c_tri = cx(&d2, &sel_b, &p);
        let tri_h = WidthTool::default().visible_start_handles(&c_tri)[0];
        let tri_center = tri_h.center(&c_tri);

        let owner_a = d2.alloc_id();
        let mut ap_a = Appearance::default_art();
        {
            let st = ap_a.stroke_mut().unwrap();
            st.width = 40.0;
            st.profile = Some(WidthProfile::lens());
        }
        let path_a = PathData::single(SubPath::polyline(
            &[Point::new(tri_center.x - 50.0, tri_center.y - 20.0), Point::new(tri_center.x + 50.0, tri_center.y - 20.0)],
            false,
        ));
        d2.insert(Some(l2), 1, Node::path(owner_a, path_a, ap_a)).unwrap();
        let mut t2 = WidthTool { selected: Some((owner_a, vec![0.5])), hover_start: Some((tri_h, tri_center)), ..Default::default() };
        let c2 = cx(&d2, &sel_b, &p);
        assert!(t2.live_hover_start(&c2).is_none(), "selected visible handle end clears live_hover_start");
        assert!(t2.start_handle_at(&c2, tri_center).is_none(), "selected visible handle end beats start triangle");
        t2.pointer(&c2, &ev(PointerKind::Move, tri_center.x, tri_center.y, Mods::default()));
        assert!(t2.hover_start.is_none(), "Move must not hover start triangle over selected width handle");
        assert!(!t2.overlays(&c2).iter().any(|o| matches!(o, Overlay::HoverText { .. })), "start hover text must stay hidden");
        t2.pointer(&c2, &ev(PointerKind::Down, tri_center.x, tri_center.y, Mods::default()));
        assert!(t2.start_drag.is_none(), "Down must not drag start triangle over selected width handle");
    }

    #[test]
    fn indexed_start_handles_scale_to_many_subpaths_and_cache() {
        let p = paint();
        let mut d = Document::new(20_000.0, 20_000.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let mut ap = Appearance::default_art();
        {
            let st = ap.stroke_mut().unwrap();
            st.width = 20.0;
            st.align = StrokeAlign::Outside;
            st.profile = Some(WidthProfile::taper_end());
        }
        // 400 disjoint rectangles plus an enclosing outer + inner hole compound check.
        let mut subs: Vec<SubPath> = (0..400)
            .map(|i| {
                let x = (i % 20) as f64 * 200.0 + 10.0;
                let y = (i / 20) as f64 * 200.0 + 10.0;
                SubPath::polyline(&[Point::new(x, y), Point::new(x + 80.0, y), Point::new(x + 80.0, y + 80.0), Point::new(x, y + 80.0)], true)
            })
            .collect();
        subs.push(SubPath::polyline(
            &[Point::new(5000.0, 5000.0), Point::new(5200.0, 5000.0), Point::new(5200.0, 5200.0), Point::new(5000.0, 5200.0)],
            true,
        ));
        subs.push(SubPath::polyline(
            &[Point::new(5040.0, 5040.0), Point::new(5040.0, 5160.0), Point::new(5160.0, 5160.0), Point::new(5160.0, 5040.0)],
            true,
        ));
        d.insert(Some(l), 0, Node::path(id, PathData::new(subs), ap)).unwrap();
        let sel = Selection { objects: vec![id], ..Default::default() };
        let c = cx(&d, &sel, &p);
        let tool = WidthTool::default();
        let hs = tool.start_handles_for(&c, id);
        assert_eq!(hs.len(), 402);
        assert!((hs[0].left - 20.0).abs() < 1e-6);
        assert!((hs[401].left - 20.0).abs() < 1e-6, "inner hole keeps +20 outer reach: {}", hs[401].left);
        assert_eq!(tool.start_cache.borrow().len(), 1);
        let hs_again = tool.start_handles_for(&c, id);
        assert_eq!(hs_again.len(), 402);
        assert!((hs_again[401].left - 20.0).abs() < 1e-6);
    }

    #[test]
    fn group_jump_to_opposite_edge_does_not_unwrap_and_compound_drag_updates_sibling_triangles() {
        let p = paint();
        // 200 x 4 thin rectangle: jumping 4 pt from top edge (50/408) to bottom edge (354/408)
        // must move forward by +304/408 (not unwrap -104/408 across the nonadjacent seam).
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let mut ap = Appearance::default_art();
        {
            let st = ap.stroke_mut().unwrap();
            st.width = 2.0;
            st.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (50.0 / 408.0, 1.5, 1.5), (0.25, 2.0, 2.0), (1.0, 1.0, 1.0)] });
        }
        let thin =
            PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(200.0, 0.0), Point::new(200.0, 4.0), Point::new(0.0, 4.0)], true));
        d.insert(Some(l), 0, Node::path(id, thin, ap)).unwrap();
        let mut t = WidthTool { selected: Some((id, vec![50.0 / 408.0, 0.25])), ..Default::default() };
        let s = Selection::default();
        let c = cx(&d, &s, &p);
        assert!(!t.pointer(&c, &ev(PointerKind::Down, 50.0, 0.0, Mods::default())).is_empty());
        let drag = t.pointer(&c, &ev(PointerKind::Drag, 50.0, 4.0, Mods::default()));
        let [Action::Preview(_, val)] = drag.as_slice() else { panic!("expected group preview: {drag:?}") };
        let pts: Vec<Vec<f64>> = serde_json::from_value(val["points"].clone()).unwrap();
        assert!(
            pts.iter().any(|pt| (pt[0] - 354.0 / 408.0).abs() < 1e-3 && (pt[1] - 1.5).abs() < 1e-6),
            "opposite-edge jump stays positive (+304/408): {pts:?}"
        );

        // Compound path with 2 members: dragging one member's start triangle previews both at new offset.
        let mut dc = Document::new(500.0, 500.0);
        let lc = dc.layers[0].id;
        let m1 = dc.alloc_id();
        let m2 = dc.alloc_id();
        let cid = dc.alloc_id();
        let s1 = PathData::single(SubPath::polyline(
            &[Point::new(0.0, 0.0), Point::new(100.0, 0.0), Point::new(100.0, 100.0), Point::new(0.0, 100.0)],
            true,
        ));
        let s2 = PathData::single(SubPath::polyline(
            &[Point::new(200.0, 0.0), Point::new(300.0, 0.0), Point::new(300.0, 100.0), Point::new(200.0, 100.0)],
            true,
        ));
        let mut cap = Appearance::default_art();
        {
            let st = cap.stroke_mut().unwrap();
            st.profile = Some(WidthProfile::lens());
            st.profile_start = 0.125;
        }
        let mut compound = Node::new(
            cid,
            NodeKind::Compound {
                children: vec![Arc::new(Node::path(m1, s1, Appearance::default())), Arc::new(Node::path(m2, s2, Appearance::default()))],
                rule: FillRule::NonZero,
            },
        );
        compound.appearance = cap.into();
        dc.insert(Some(lc), 0, compound).unwrap();
        let sc = Selection { objects: vec![cid], ..Default::default() };
        let cc = cx(&dc, &sc, &p);
        let mut tc = WidthTool::default();
        let hs0 = tc.visible_start_handles(&cc);
        let center0 = hs0[0].center(&cc);
        tc.pointer(&cc, &ev(PointerKind::Down, center0.x, center0.y, Mods::default()));
        // Drag from x=50 (0.125) on member 1 to bottom-right side x=100, y=50 (0.375).
        tc.pointer(&cc, &ev(PointerKind::Drag, 100.0, 50.0, Mods::default()));
        let handles_after: Vec<Point> = tc
            .overlays(&cc)
            .into_iter()
            .filter_map(|o| match o {
                Overlay::Path { path, .. } => Some(path.bounding_box().center()),
                _ => None,
            })
            .collect();
        // Sibling triangle on member 2 (x = 200..300) at 0.375 sits on right edge (x > 300, y ~ 50), not top edge (x ~ 250, y < 0).
        assert!(handles_after.iter().any(|q| q.x > 300.0 && (q.y - 50.0).abs() < 15.0), "sibling triangle moves to 0.375: {handles_after:?}");

        // Short grouped drag across a redundant anchor near the 0/1 seam unwraps normally (+0.025, not -0.975).
        let mut d_sub = Document::new(500.0, 500.0);
        let l_sub = d_sub.layers[0].id;
        let id_sub = d_sub.alloc_id();
        let mut ap_sub = Appearance::default_art();
        {
            let st = ap_sub.stroke_mut().unwrap();
            st.width = 4.0;
            st.profile_start = 0.125;
            st.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 2.0, 2.0), (0.8625, 1.5, 1.5), (1.0, 1.0, 1.0)] });
        }
        let sub_poly = PathData::single(SubPath::polyline(
            &[Point::new(100.0, 100.0), Point::new(101.0, 100.0), Point::new(300.0, 100.0), Point::new(300.0, 300.0), Point::new(100.0, 300.0)],
            true,
        ));
        d_sub.insert(Some(l_sub), 0, Node::path(id_sub, sub_poly, ap_sub)).unwrap();
        let mut t_sub = WidthTool { selected: Some((id_sub, vec![0.8625, 0.5])), ..Default::default() };
        let c_sub = cx(&d_sub, &s, &p);
        assert!(!t_sub.pointer(&c_sub, &ev(PointerKind::Down, 100.0, 110.0, Mods::default())).is_empty());
        let drag_sub = t_sub.pointer(&c_sub, &ev(PointerKind::Drag, 110.0, 100.0, Mods::default()));
        let [Action::Preview(_, val_sub)] = drag_sub.as_slice() else { panic!("expected group preview: {drag_sub:?}") };
        let pts_sub: Vec<Vec<f64>> = serde_json::from_value(val_sub["points"].clone()).unwrap();
        assert!(
            pts_sub.iter().any(|pt| (pt[0] - 0.8875).abs() < 1e-3 && (pt[1] - 1.5).abs() < 1e-6)
                && pts_sub.iter().any(|pt| (pt[0] - 0.525).abs() < 1e-3 && (pt[1] - 2.0).abs() < 1e-6),
            "subdivided seam crossing stays short (+0.025): {pts_sub:?}"
        );

        // After a clamped grouped move, the next opposite-edge jump uses the prior raw point for the chord test.
        let mut d_tri = Document::new(500.0, 500.0);
        let l_tri = d_tri.layers[0].id;
        let id_tri = d_tri.alloc_id();
        let mut ap_tri = Appearance::default_art();
        {
            let st = ap_tri.stroke_mut().unwrap();
            st.width = 4.0;
            st.profile_start = 0.5;
            st.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.01, 1.5, 1.5), (0.2, 2.0, 2.0), (1.0, 1.0, 1.0)] });
        }
        let tri_sp = SubPath::polyline(&[Point::new(100.0, 100.0), Point::new(300.0, 100.0), Point::new(300.0, 104.0)], true);
        let p_press = eval_fraction(&tri_sp, 0.51).unwrap().0;
        let p_clamp = eval_fraction(&tri_sp, 0.125).unwrap().0;
        let p_jump = eval_fraction(&tri_sp, 0.875).unwrap().0;
        d_tri.insert(Some(l_tri), 0, Node::path(id_tri, PathData::single(tri_sp), ap_tri)).unwrap();
        let mut t_tri = WidthTool { selected: Some((id_tri, vec![0.01, 0.2])), ..Default::default() };
        let c_tri = cx(&d_tri, &s, &p);
        assert!(!t_tri.pointer(&c_tri, &ev(PointerKind::Down, p_press.x, p_press.y, Mods::default())).is_empty());
        assert!(!t_tri.pointer(&c_tri, &ev(PointerKind::Drag, p_clamp.x, p_clamp.y, Mods::default())).is_empty());
        let drag_tri = t_tri.pointer(&c_tri, &ev(PointerKind::Drag, p_jump.x, p_jump.y, Mods::default()));
        let [Action::Preview(_, val_tri)] = drag_tri.as_slice() else { panic!("expected group preview: {drag_tri:?}") };
        let pts_tri: Vec<Vec<f64>> = serde_json::from_value(val_tri["points"].clone()).unwrap();
        assert!(
            pts_tri.iter().any(|pt| (pt[0] - 0.375).abs() < 1e-3 && (pt[1] - 1.5).abs() < 1e-6)
                && pts_tri.iter().any(|pt| (pt[0] - 0.565).abs() < 1e-3 && (pt[1] - 2.0).abs() < 1e-6),
            "opposite-edge jump after clamp keeps raw chord check: {pts_tri:?}"
        );
    }

    #[test]
    fn shifted_corner_seam_normals_and_escape_clearing() {
        let p = paint();
        let s = Selection::default();
        // Shifted corner seam (0.25 at (300, 100)) preserves outgoing tangent for t=0 and incoming tangent for t=1.
        let mut d_corner = Document::new(500.0, 500.0);
        let l_corner = d_corner.layers[0].id;
        let id_corner = d_corner.alloc_id();
        let mut ap_corner = Appearance::default_art();
        {
            let st = ap_corner.stroke_mut().unwrap();
            st.width = 10.0;
            st.profile_start = 0.25;
            st.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 3.0, 3.0)] });
        }
        let sq_corner = PathData::single(SubPath::polyline(
            &[Point::new(100.0, 100.0), Point::new(300.0, 100.0), Point::new(300.0, 300.0), Point::new(100.0, 300.0)],
            true,
        ));
        d_corner.insert(Some(l_corner), 0, Node::path(id_corner, sq_corner, ap_corner)).unwrap();
        let c_corner = cx(&d_corner, &s, &p);
        let wpts = WidthTool::points_of(&c_corner, id_corner, id_corner, 0, [None, None]);
        // t=0 outgoing handle along right edge sits at (305, 100); dragging right to (310, 100) doubles width factor 1 -> 2.
        assert!((wpts[0].p + wpts[0].n * wpts[0].left).distance(Point::new(305.0, 100.0)) < 1e-6, "outgoing handle at (305, 100): {:?}", wpts[0]);
        assert!((wpts[1].p + wpts[1].n * wpts[1].left).distance(Point::new(300.0, 85.0)) < 1e-6, "incoming handle at (300, 85): {:?}", wpts[1]);
        let mut t_corner = WidthTool::default();
        assert!(!t_corner.pointer(&c_corner, &ev(PointerKind::Down, 305.0, 100.0, Mods::default())).is_empty());
        let drag_c = t_corner.pointer(&c_corner, &ev(PointerKind::Drag, 310.0, 100.0, Mods::default()));
        let [Action::Preview(_, val_c)] = drag_c.as_slice() else { panic!("expected width preview: {drag_c:?}") };
        assert!((val_c["left"].as_f64().unwrap() - 10.0).abs() < 1e-6, "horizontal drag updates outgoing corner width to 10 pt: {val_c}");

        // Grouped Move landing exactly on t=0.0 updates d.spot.n to outgoing edge normal and Escape/drop_press clear hover_start.
        let mut t_zero = WidthTool::default();
        assert!(!t_zero.pointer(&c_corner, &ev(PointerKind::Down, 300.0, 200.0, Mods::default())).is_empty());
        // Dragging from t=0.25 (300, 200) relative to start=0.25 (300, 100) upward to corner (300, 100) lands at unclamped=0.0.
        let mut d_g = Document::new(500.0, 500.0);
        let l_g = d_g.layers[0].id;
        let id_g = d_g.alloc_id();
        let mut ap_g = Appearance::default_art();
        {
            let st = ap_g.stroke_mut().unwrap();
            st.width = 10.0;
            st.profile_start = 0.25;
            st.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.125, 2.0, 2.0), (0.5, 1.5, 1.5), (1.0, 1.0, 1.0)] });
        }
        let sq_g = PathData::single(SubPath::polyline(
            &[Point::new(100.0, 100.0), Point::new(300.0, 100.0), Point::new(300.0, 300.0), Point::new(100.0, 300.0)],
            true,
        ));
        d_g.insert(Some(l_g), 0, Node::path(id_g, sq_g, ap_g)).unwrap();
        let c_g = cx(&d_g, &s, &p);
        let mut tg = WidthTool { selected: Some((id_g, vec![0.125, 0.5])), ..Default::default() };
        assert!(!tg.pointer(&c_g, &ev(PointerKind::Down, 300.0, 200.0, Mods::default())).is_empty());
        // Drag by -0.125 along right edge so selected 0.125 lands at exact 0.0 -> (300, 100), outgoing edge goes down so left_normal is (+1, 0).
        let _ = tg.pointer(&c_g, &ev(PointerKind::Drag, 300.0, 100.0, Mods::default()));
        let drag_spot = tg.drag.as_ref().unwrap().spot;
        assert!((drag_spot.n.x - 1.0).abs() < 1e-6 && drag_spot.n.y.abs() < 1e-6, "exact 0.0 grouped endpoint uses outgoing normal: {:?}", drag_spot);

        // Escape and drop_press clear hover_start when cancelling start_drag.
        let h_dummy = StartHandle {
            owner: id_g,
            id: id_g,
            sub: 0,
            start: 0.25,
            p: Point::new(300.0, 100.0),
            tan: Vec2::new(0.0, 1.0),
            n: Vec2::new(1.0, 0.0),
            left: 5.0,
        };
        let mut t_esc =
            WidthTool { start_drag: Some((h_dummy, Vec2::ZERO)), hover_start: Some((h_dummy, Point::new(300.0, 100.0))), ..Default::default() };
        assert_eq!(t_esc.key(&c_g, ToolKey::Escape, Mods::default()), vec![Action::Cancel]);
        assert!(t_esc.hover_start.is_none());
        let mut t_drop =
            WidthTool { start_drag: Some((h_dummy, Vec2::ZERO)), hover_start: Some((h_dummy, Point::new(300.0, 100.0))), ..Default::default() };
        let _ = t_drop.drop_press(&c_g);
        assert!(t_drop.hover_start.is_none());

        // Subdivided straight edge with collinear anchor at (115, 100) still wraps across the seam (moves to .895, .535).
        let mut d_sub2 = Document::new(500.0, 500.0);
        let l_sub2 = d_sub2.layers[0].id;
        let id_sub2 = d_sub2.alloc_id();
        let mut ap_sub2 = Appearance::default_art();
        {
            let st = ap_sub2.stroke_mut().unwrap();
            st.width = 10.0;
            st.profile_start = 0.125;
            st.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 2.0, 2.0), (0.86, 1.5, 1.5), (1.0, 1.0, 1.0)] });
        }
        let sub2_poly = PathData::single(SubPath::polyline(
            &[Point::new(100.0, 100.0), Point::new(115.0, 100.0), Point::new(300.0, 100.0), Point::new(300.0, 300.0), Point::new(100.0, 300.0)],
            true,
        ));
        d_sub2.insert(Some(l_sub2), 0, Node::path(id_sub2, sub2_poly, ap_sub2)).unwrap();
        let c_sub2 = cx(&d_sub2, &s, &p);
        let mut t_sub2 = WidthTool { selected: Some((id_sub2, vec![0.86, 0.5])), ..Default::default() };
        assert!(!t_sub2.pointer(&c_sub2, &ev(PointerKind::Down, 100.0, 112.0, Mods::default())).is_empty());
        let drag_sub2 = t_sub2.pointer(&c_sub2, &ev(PointerKind::Drag, 116.0, 100.0, Mods::default()));
        let [Action::Preview(_, val_sub2)] = drag_sub2.as_slice() else { panic!("expected group preview: {drag_sub2:?}") };
        let pts_sub2: Vec<Vec<f64>> = serde_json::from_value(val_sub2["points"].clone()).unwrap();
        assert!(
            pts_sub2.iter().any(|pt| (pt[0] - 0.895).abs() < 1e-3 && (pt[1] - 1.5).abs() < 1e-6)
                && pts_sub2.iter().any(|pt| (pt[0] - 0.535).abs() < 1e-3 && (pt[1] - 2.0).abs() < 1e-6),
            "collinear subdivision keeps grouped seam crossing (.895, .535): {pts_sub2:?}"
        );

        // Overlapping inner fill rect (y=99..110) on Outside stroke still places start triangle outside y=80.
        let mut d_out = Document::new(500.0, 500.0);
        let l_out = d_out.layers[0].id;
        let id_out = d_out.alloc_id();
        let mut ap_out = Appearance::default_art();
        {
            let st = ap_out.stroke_mut().unwrap();
            st.width = 20.0;
            st.align = StrokeAlign::Outside;
            st.profile_start = 0.125;
            st.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 2.0, 2.0), (1.0, 1.0, 1.0)] });
        }
        let sq_cw =
            SubPath::polyline(&[Point::new(100.0, 100.0), Point::new(300.0, 100.0), Point::new(300.0, 300.0), Point::new(100.0, 300.0)], true);
        let rect_cut =
            SubPath::polyline(&[Point::new(150.0, 99.0), Point::new(250.0, 99.0), Point::new(250.0, 110.0), Point::new(150.0, 110.0)], true);
        d_out.insert(Some(l_out), 0, Node::path(id_out, PathData::new(vec![sq_cw, rect_cut]), ap_out)).unwrap();
        let mut c_out = cx(&d_out, &s, &p);
        c_out.zoom = 1.0;
        let t_out = WidthTool { hover_start_owner: Some(id_out), ..Default::default() };
        let hs = t_out.visible_start_handles(&c_out);
        assert!(hs[0].left >= 19.5, "Outside start handle clears outer painted edge past y=80: {:?}", hs[0]);

        // Start drag previews width-point markers at h.start while document keeps old offset.
        let mut d_ov = Document::new(500.0, 500.0);
        let l_ov = d_ov.layers[0].id;
        let id_ov = d_ov.alloc_id();
        let mut ap_ov = Appearance::default_art();
        {
            let st = ap_ov.stroke_mut().unwrap();
            st.width = 10.0;
            st.profile_start = 0.125;
            st.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 2.0, 2.0), (1.0, 1.0, 1.0)] });
        }
        let sq_ov =
            SubPath::polyline(&[Point::new(100.0, 100.0), Point::new(300.0, 100.0), Point::new(300.0, 300.0), Point::new(100.0, 300.0)], true);
        let p_mid = eval_fraction(&sq_ov, 0.875).unwrap().0; // 0.375 + 0.5 = 0.875
        d_ov.insert(Some(l_ov), 0, Node::path(id_ov, PathData::single(sq_ov), ap_ov)).unwrap();
        let c_ov = cx(&d_ov, &s, &p);
        let h_ov = StartHandle {
            owner: id_ov,
            id: id_ov,
            sub: 0,
            start: 0.375,
            p: Point::new(300.0, 200.0),
            tan: Vec2::new(0.0, 1.0),
            n: Vec2::new(1.0, 0.0),
            left: 5.0,
        };
        let t_ov = WidthTool { selected: Some((id_ov, vec![0.5])), start_drag: Some((h_ov, Vec2::ZERO)), ..Default::default() };
        let ovs = t_ov.overlays(&c_ov);
        let has_preview_line = ovs.iter().any(|ov| matches!(ov, Overlay::Line { a, b, .. } if a.midpoint(*b).distance(p_mid) < 1e-6));
        assert!(has_preview_line, "start drag overlays move width markers to h.start (0.875)");

        // eval_fraction_side(0.2500000005, None/Some(true)) stays on the second edge of a 200 pt square (vertical tangent).
        let sq200 =
            SubPath::polyline(&[Point::new(100.0, 100.0), Point::new(300.0, 100.0), Point::new(300.0, 300.0), Point::new(100.0, 300.0)], true);
        let (_, tan_none) = eval_fraction_side(&sq200, 0.2500000005, None).unwrap();
        let (_, tan_in) = eval_fraction_side(&sq200, 0.2500000005, Some(true)).unwrap();
        assert!(tan_none.x.abs() < 1e-6 && (tan_none.y - 1.0).abs() < 1e-6, "strict None selects second edge: {tan_none:?}");
        assert!(tan_in.x.abs() < 1e-6 && (tan_in.y - 1.0).abs() < 1e-6, "rounding-scale Some(true) selects second edge: {tan_in:?}");

        // Coincident duplicate anchor at (115, 100) still wraps grouped seam drag across top edge.
        let dup_sp = SubPath::polyline(
            &[
                Point::new(100.0, 100.0),
                Point::new(115.0, 100.0),
                Point::new(115.0, 100.0),
                Point::new(300.0, 100.0),
                Point::new(300.0, 300.0),
                Point::new(100.0, 300.0),
            ],
            true,
        );
        assert!(crosses_closed_seam(&dup_sp, 0.985, 0.02, 20.0), "zero-length segment does not split collinear top edge");

        let sharp_sp = SubPath::polyline(&[Point::new(100.0, 100.0), Point::new(300.0, 100.0), Point::new(300.0, 215.47)], true);
        let sharp_chord = eval_fraction(&sharp_sp, 0.95).unwrap().0.distance(eval_fraction(&sharp_sp, 0.05).unwrap().0);
        assert!(crosses_closed_seam(&sharp_sp, 0.95, 0.05, sharp_chord), "short drag across a sharp closed seam corner must retain wrap");

        // NonZero three clockwise rectangles leaving an un-probed outside painted band y=281..289 clear it.
        let mut d_band = Document::new(1200.0, 1400.0);
        let lb = d_band.layers[0].id;
        let ib = d_band.alloc_id();
        let mut apb = Appearance::basic(
            vectorcraft_color::Paint::solid(vectorcraft_color::Color::WHITE),
            vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK),
            160.0,
        );
        {
            let st = apb.stroke_mut().unwrap();
            st.align = StrokeAlign::Outside;
            st.profile_start = 0.125;
            st.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
        }
        let main_cw =
            SubPath::polyline(&[Point::new(100.0, 300.0), Point::new(1100.0, 300.0), Point::new(1100.0, 1300.0), Point::new(100.0, 1300.0)], true);
        let band_top =
            SubPath::polyline(&[Point::new(400.0, 130.0), Point::new(800.0, 130.0), Point::new(800.0, 281.0), Point::new(400.0, 281.0)], true);
        let band_bot =
            SubPath::polyline(&[Point::new(400.0, 289.0), Point::new(800.0, 289.0), Point::new(800.0, 301.0), Point::new(400.0, 301.0)], true);
        d_band.insert(Some(lb), 0, Node::path(ib, PathData::new(vec![main_cw, band_top, band_bot]), apb)).unwrap();
        let mut sb = Selection::default();
        sb.objects.push(ib);
        let cb = cx(&d_band, &sb, &p);
        let tb = WidthTool::default();
        let hb = tb.visible_start_handles(&cb).into_iter().find(|h| h.sub == 0).unwrap();
        assert!((hb.left - 19.0).abs() < 1e-4, "outer painted band y=281..289 gives reach 19.0, got {}", hb.left);

        // Zero-length closed contour gets no start triangle while valid sibling contour keeps one.
        let mut d_zero = Document::new(500.0, 500.0);
        let l_zero = d_zero.layers[0].id;
        let id_zero = d_zero.alloc_id();
        let mut ap_zero = Appearance::default_art();
        ap_zero.stroke_mut().unwrap().profile = Some(WidthProfile::lens());
        let deg_sp = SubPath::polyline(&[Point::new(50.0, 50.0), Point::new(50.0, 50.0), Point::new(50.0, 50.0)], true);
        d_zero.insert(Some(l_zero), 0, Node::path(id_zero, PathData::new(vec![deg_sp, sq200.clone()]), ap_zero)).unwrap();
        let c_zero = cx(&d_zero, &s, &p);
        let t_zero_h = WidthTool { hover_start_owner: Some(id_zero), ..Default::default() };
        let zhs = t_zero_h.visible_start_handles(&c_zero);
        assert_eq!(zhs.len(), 1);
        assert_eq!(zhs[0].sub, 1, "only nonzero sibling contour gets a start triangle");

        // Mixed open + closed compound path shows a start triangle on its closed subpath only.
        let mut d_mix = Document::new(500.0, 500.0);
        let l_mix = d_mix.layers[0].id;
        let closed_id = d_mix.alloc_id();
        let open_id = d_mix.alloc_id();
        let comp_id = d_mix.alloc_id();
        let mut ap_mix = Appearance::default_art();
        ap_mix.stroke_mut().unwrap().width = 8.0;
        ap_mix.stroke_mut().unwrap().profile = Some(WidthProfile::lens());
        ap_mix.stroke_mut().unwrap().profile_start = 0.25;
        let closed_child = Arc::new(Node::path(closed_id, PathData::single(sq200.clone()), Appearance::default()));
        let open_child = Arc::new(Node::path(
            open_id,
            PathData::single(SubPath::polyline(&[Point::new(10.0, 10.0), Point::new(80.0, 10.0)], false)),
            Appearance::default(),
        ));
        let mut comp = Node::new(comp_id, NodeKind::Compound { children: vec![closed_child, open_child], rule: FillRule::NonZero });
        comp.appearance = ap_mix.into();
        d_mix.insert(Some(l_mix), 0, comp).unwrap();
        let s_mix = Selection { objects: vec![comp_id], ..Default::default() };
        let c_mix = cx(&d_mix, &s_mix, &p);
        let t_mix = WidthTool::default();
        let mhs = t_mix.visible_start_handles(&c_mix);
        assert_eq!(mhs.len(), 1);
        assert_eq!(mhs[0].id, closed_id, "mixed compound shows start triangle on closed subpath only");

        // Cache keyed by owner without a 64-entry cap does not thrash with 120 selected profiled paths
        // across repeated overlays, pointer moves, and cursor queries.
        let mut d_many = Document::new(2000.0, 2000.0);
        let l_many = d_many.layers[0].id;
        let mut s_many = Selection::default();
        for k in 0..120 {
            let id = d_many.alloc_id();
            let x = (k % 12) as f64 * 120.0 + 20.0;
            let y = (k / 12) as f64 * 120.0 + 20.0;
            let sp = SubPath::polyline(&[Point::new(x, y), Point::new(x + 80.0, y), Point::new(x + 80.0, y + 80.0), Point::new(x, y + 80.0)], true);
            let mut ap = Appearance::default_art();
            ap.stroke_mut().unwrap().width = 6.0;
            ap.stroke_mut().unwrap().profile = Some(WidthProfile::lens());
            d_many.insert(Some(l_many), k, Node::path(id, PathData::single(sp), ap)).unwrap();
            s_many.objects.push(id);
        }
        let c_many = cx(&d_many, &s_many, &p);
        let mut t_many = WidthTool::default();
        for frame in 0..3 {
            let pt = Point::new(50.0 + frame as f64 * 10.0, 50.0);
            t_many.pointer(&c_many, &ev(PointerKind::Move, pt.x, pt.y, Mods::default()));
            let _ = t_many.overlays(&c_many);
            let _ = t_many.cursor(&c_many, pt, Mods::default());
        }
        assert_eq!(t_many.start_builds.get(), 120, "120 selected paths build start handles once per revision without thrashing");
    }

    #[test]
    fn width_tool_passes_select_flag_only_when_preference_is_on() {
        let (d, id) = doc_three_points();
        let (s, p) = (Selection::default(), paint());
        for enabled in [false, true] {
            let mut c = cx(&d, &s, &p);
            c.select_width_edited_paths = enabled;
            let expected = enabled.then_some(json!(true));

            // Dragging a width handle emits `stroke.widthPoint.set` with `select` only when enabled.
            let mut t = WidthTool::default();
            t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, Mods::default()));
            let acts = t.pointer(&c, &ev(PointerKind::Drag, 170.0, 200.0, Mods::default()));
            let (cmd, v) = preview(&acts);
            assert_eq!(cmd, "stroke.widthPoint.set");
            assert_eq!(v.get("select").cloned(), expected);
            t.pointer(&c, &ev(PointerKind::Up, 170.0, 200.0, Mods::default()));

            // Alt-drag emits `stroke.widthPoint.copy` with `select` only when enabled.
            let alt = Mods { alt: true, ..Default::default() };
            t.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, alt));
            let acts = t.pointer(&c, &ev(PointerKind::Drag, 180.0, 200.0, alt));
            let (cmd, v) = preview(&acts);
            assert_eq!(cmd, "stroke.widthPoint.copy");
            assert_eq!(v.get("select").cloned(), expected);
            t.pointer(&c, &ev(PointerKind::Up, 180.0, 200.0, alt));

            // Multi-point group drag emits `stroke.widthProfile.set` with `select` only when enabled.
            let mut tg = WidthTool { selected: Some((id, vec![0.25, 0.75])), ..Default::default() };
            tg.pointer(&c, &ev(PointerKind::Down, 150.0, 200.0, Mods::default()));
            let acts = tg.pointer(&c, &ev(PointerKind::Drag, 170.0, 200.0, Mods::default()));
            let (cmd, v) = preview(&acts);
            assert_eq!(cmd, "stroke.widthProfile.set");
            assert_eq!(v.get("select").cloned(), expected);
            tg.pointer(&c, &ev(PointerKind::Up, 170.0, 200.0, Mods::default()));

            // Delete emits `stroke.widthPoint.remove` with `select` only when enabled.
            let mut td = WidthTool { selected: Some((id, vec![0.25])), ..Default::default() };
            let del = td.key(&c, ToolKey::Delete, Mods::default());
            let [Action::Exec(cmd, v)] = del.as_slice() else { panic!("expected remove exec: {del:?}") };
            assert_eq!(cmd, "stroke.widthPoint.remove");
            assert_eq!(v.get("select").cloned(), expected);

            // Start-handle drag on a closed profiled path emits `stroke.widthProfile.setStart` with `select` only when enabled.
            let (ds, sid) = doc_square(vec![(0.0, 2.0, 2.0), (0.5, 1.5, 1.5), (1.0, 2.0, 2.0)]);
            let mut cs = cx(&ds, &s, &p);
            cs.select_width_edited_paths = enabled;
            let mut ts = WidthTool::default();
            ts.pointer(&cs, &ev(PointerKind::Move, 100.0, 100.0, Mods::default()));
            let hc = ts.visible_start_handles(&cs)[0].center(&cs);
            ts.pointer(&cs, &ev(PointerKind::Down, hc.x, hc.y, Mods::default()));
            let acts = ts.pointer(&cs, &ev(PointerKind::Drag, hc.x + 100.0, hc.y, Mods::default()));
            let (cmd, v) = preview(&acts);
            assert_eq!(cmd, "stroke.widthProfile.setStart");
            assert_eq!(v["id"], json!(sid.0));
            assert_eq!(v.get("select").cloned(), expected);
        }
    }
}
