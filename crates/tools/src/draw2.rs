//! Drawing and path-editing tools (pencil, curvature, anchor tools, scissors, knife, line family…).
//!
//! Like every tool these only emit [`crate::Action`]s; the geometry work happens in the engine's
//! `path.*` commands (`crates/engine/src/cmd/draw2.rs`), so gestures replay through the journal.

mod anchor;
mod curvature;
mod family;
mod gesture;

use std::collections::{HashMap, HashSet};

use craft_geom::{Affine, Anchor, AnchorKind, BezPath, CubicBez, PathData, Point, Rect, SubPath, Vec2};
use craft_pathops as po;
use craft_pathops::{Cap, Join};
use serde_json::{Value, json};
use vectorcraft_brush::Variation;
use vectorcraft_doc::hit::walk_drawn;
use vectorcraft_doc::{NodeId, NodeKind};

use crate::direct::Masks;
use crate::{Action, PenPose, Tool, ToolContext, drawn};

pub use anchor::AnchorTool;
pub use curvature::{
    CurvatureTool, EndCurve, curvature_close, curvature_extend, curvature_insert, curvature_insert_move, curvature_move, curvature_move_reflow,
    curvature_remove, curvature_smooth,
};
pub use family::{FamilyTool, ease_arc_ends};
pub use gesture::{GestureTool, can_smooth};

/// Colour of tool feedback (Illustrator's selection blue).
pub const FEEDBACK: [u8; 3] = [0x4f, 0x9d, 0xff];

/// The lowest Fidelity the Pencil and Paintbrush take (#3328; screen pixels, points for the Blob
/// Brush); the Smooth tool keeps [`SMOOTH_MIN_FIDELITY`].
pub const MIN_FIDELITY: f64 = 0.01;

/// The finest tolerance (points) `path.freehand` fits a Pencil or Paintbrush stroke at: the lowest
/// Fidelity at the highest zoom (64000 %), whose screen pixels the tools send in points (#5729).
pub const MIN_FIT_TOLERANCE: f64 = MIN_FIDELITY / 640.0;

/// The coarsest tolerance (points) `path.freehand` fits a Pencil or Paintbrush stroke at: the highest
/// Fidelity the tools and their Tool Options take (100 px) at the lowest zoom (3.13 %), about 3195 pt.
/// A change to either range changes this bound with it.
pub const MAX_FIT_TOLERANCE: f64 = 100.0 / 0.0313;

/// How near (points) the other end of the path it continues a closing `path.freehand` stroke fitted
/// at `fidelity` ends on that end: four Fidelities, at least 6 pt and at most 400 pt.
pub fn closing_reach(fidelity: f64) -> f64 {
    (fidelity * 4.0).clamp(6.0, 400.0)
}

/// The lowest Fidelity (screen pixels) the Smooth tool takes.
pub const SMOOTH_MIN_FIDELITY: f64 = 0.05;

/// The finest tolerance (points) `path.smoothRegion` refits at: the Smooth tool's lowest Fidelity at
/// the highest zoom (64000 %), whose screen pixels the tools send in points.
pub const SMOOTH_MIN_TOLERANCE: f64 = SMOOTH_MIN_FIDELITY / 640.0;

/// The coarsest tolerance (points) `path.smoothRegion` refits at: the highest Fidelity (100 screen
/// pixels) at the lowest zoom (3.13 %).
pub const SMOOTH_MAX_TOLERANCE: f64 = 100.0 / 0.0313;

/// The range (points) of `path.smoothRegion`'s `radius`, `path.joinScrub`'s `tolerance` and
/// `path.eraseSegments`' `width`, which the tools send as screen pixels divided by the zoom.
/// VectorCraft's own range.
pub const REACH_RANGE: (f64, f64) = (0.001, 1000.0);

/// Whether segment `i` of `sp` is straight, so the Smooth tool leaves it as it is: its handles lie
/// on the line through its ends, and the segment runs from one end to the other without turning back.
pub fn segment_is_straight(sp: &SubPath, i: usize) -> bool {
    let c = sp.segment(i);
    let chord = c.p3 - c.p0;
    let len = chord.hypot();
    if len < 1e-9 {
        return c.p1.distance(c.p0) < 1e-9 && c.p2.distance(c.p0) < 1e-9;
    }
    // A millionth of a point, and the rounding error of a very long segment's coordinates.
    let eps = 1e-6 + 1e-9 * len;
    let off = |q: Point| chord.cross(q - c.p0).abs() / len;
    if off(c.p1) > eps || off(c.p2) > eps {
        return false;
    }
    // How far along the line the segment moves at its start, middle and end (the Bernstein
    // coefficients of its speed along it): it never moves backward when these allow no negative.
    let along = |q: Point| chord.dot(q - c.p0) / len;
    let (a, b, e) = (along(c.p1), along(c.p2) - along(c.p1), len - along(c.p2));
    a >= -eps && e >= -eps && (b >= -eps || b * b <= a * e + eps)
}

/// The lowest Fidelity tool `id` takes.
pub fn min_fidelity(id: &str) -> f64 {
    if id == "smooth" { SMOOTH_MIN_FIDELITY } else { MIN_FIDELITY }
}

/// The Blob Brush's or the Eraser's width at pen `pressure` (0..1) with Size set to Pressure: `size` −
/// `variation` at the lightest pressure to `size` + `variation` at the heaviest, at least
/// [`MIN_BRUSH_SIZE`].
pub fn pressure_size(size: f64, variation: f64, pressure: f64) -> f64 {
    (size + variation * (2.0 * pressure.clamp(0.0, 1.0) - 1.0)).max(MIN_BRUSH_SIZE)
}

/// The status message when a stroke that varies with pressure could not follow the pen because it
/// read full pressure at every point, as with a mouse or a pen whose driver sends no pressure.
pub const NO_PEN_PRESSURE: &str = "No pen pressure arrived, so the stroke did not follow the pen's pressure. On Windows, install the tablet maker's driver, or turn on Windows Ink in the tablet settings";

/// Show [`NO_PEN_PRESSURE`] when a released stroke that varies with pressure read full pressure at
/// every point (`Some(false)`). Clear it when any point
/// read less (`Some(true)`). Return no action when the release kept no pressure samples (`None`).
/// The input comes from [`GestureTool::released_light`].
pub fn pressure_status(released_light: Option<bool>) -> Option<Action> {
    match released_light? {
        false => Some(Action::Status(NO_PEN_PRESSURE.into())),
        true => Some(Action::ClearStatus(NO_PEN_PRESSURE.into())),
    }
}

/// The narrowest a Blob Brush or Eraser stroke gets, in points (their Size field's minimum).
pub const MIN_BRUSH_SIZE: f64 = 0.1;

/// The least half-length, in points, of the short axis of a Blob Brush tip that `path.blob` paints as
/// the area between neighboring tips. A thinner sliver is below what uniting those areas resolves.
pub const MIN_HALF_AXIS: f64 = 0.005;

/// A pen's tilt or rotation, in degrees, as a stroke sends it to its command: to a hundredth. The tip
/// outlines read it so too ([`pen_controls`], [`pen_bearing`]). A bearing and a rotation make a value
/// jump at 180°, where a hundredth decides between the two ends of its range.
pub(crate) fn sent_degrees(v: f32) -> f64 {
    (f64::from(v) * 100.0).round() / 100.0
}

/// A pen's pressure or wheel (0..1) as a stroke sends it to its command: to a thousandth. The tip
/// outlines read it so too ([`pen_controls`]).
pub(crate) fn sent_fraction(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// Does `path.blob` paint a stroke as the area between neighboring tips along it, each at least
/// twice [`MIN_HALF_AXIS`] thick? `modes`: how the tip's angle, roundness and size vary, Fixed for
/// Random and for what the pen gave no reading of anywhere along the stroke. It does when the
/// `roundness` (percent), or the angle of a tip that is not round, follows the pen, and when the size
/// follows the tilt, bearing or rotation. The drag's outlines read the same rule.
pub fn blob_paints_between_tips([angle, roundness_mode, size]: [Variation; 3], roundness: f64) -> bool {
    roundness_mode != Variation::Fixed
        || (angle != Variation::Fixed && roundness < 100.0)
        || !matches!(size, Variation::Fixed | Variation::Pressure | Variation::StylusWheel)
}

/// A pen's `tilt` (tiltX and tiltY in degrees) as a lean on the page (each tilt's tangent) and its
/// angle from upright in degrees, as Pointer Events' tiltX and tiltY convert to an altitude and an
/// azimuth.
fn pen_lean(tilt: [f64; 2]) -> ([f64; 2], f64) {
    let [x, y] = tilt.map(|d| d.to_radians().tan());
    ([x, y], x.hypot(y).atan().to_degrees())
}

/// How far a pen at `tilt` (tiltX and tiltY in degrees) leans from upright, in degrees.
pub fn tilt_from_upright(tilt: [f64; 2]) -> f64 {
    pen_lean(tilt).1
}

/// Which way a pen at `tilt` (tiltX and tiltY in degrees) leans, in degrees counter-clockwise on the
/// page from leaning to the right (above −180 up to 180), when it leans 1° or more from upright. A
/// pen nearer upright leans no way in particular: its bearing is the one before it.
pub fn tilt_bearing(tilt: [f64; 2]) -> Option<f64> {
    let ([x, y], from_upright) = pen_lean(tilt);
    // Leaning straight left is 180°, also where `-y` is -0 and `atan2` gives -180°.
    (from_upright >= 1.0).then(|| craft_geom::normalize_deg((-y).atan2(x).to_degrees()))
}

/// Which way pose `q` leans ([`tilt_bearing`]), with its tilt as a stroke sends it
/// ([`sent_degrees`]).
pub(crate) fn pen_bearing(q: PenPose) -> Option<f64> {
    tilt_bearing(q.tilt?.map(sent_degrees))
}

/// The 0..1 that each of the Blob Brush's and the Eraser's variation modes Pressure, Tilt, Bearing,
/// Rotation and Stylus Wheel reads, in that order, from a pen at `pressure` (0..1) held as `pose`,
/// leaning toward `bearing` (degrees, from [`pen_bearing`]): 0 gives the value less its variation and
/// 1 the value plus it, as `path.blob` and `path.eraseRegion` read a stroke's points. Tilt reads 1
/// upright and 0 lying flat;
/// Bearing and Rotation read ½ plus the angle over 360°, the rotation turned counter-clockwise;
/// Stylus Wheel reads the pen's wheel (0..1). What the pen does not give reads ½, the value itself.
/// Every reading is the rounded one a stroke sends ([`sent_fraction`], [`sent_degrees`]).
pub(crate) fn pen_controls(pressure: f64, pose: Option<PenPose>, bearing: Option<f64>) -> [f64; 5] {
    let tilt = pose.and_then(|q| q.tilt).map_or(0.5, |t| 1.0 - tilt_from_upright(t.map(sent_degrees)) / 90.0);
    let rotation = pose.and_then(|q| q.rotation).map_or(0.5, |r| 0.5 + craft_geom::normalize_deg(-sent_degrees(r)) / 360.0);
    let bearing = bearing.map_or(0.5, |b| 0.5 + b / 360.0);
    let wheel = pose.and_then(|q| q.wheel).map_or(0.5, |w| sent_fraction(f64::from(w)));
    [sent_fraction(pressure), tilt, bearing, rotation, wheel].map(|c| if c.is_finite() { c.clamp(0.0, 1.0) } else { 0.5 })
}

/// Create a drawing tool by id (None = not one of ours).
pub fn create(id: &str) -> Option<Box<dyn Tool>> {
    Some(match id {
        "pencil" | "paintbrush" | "blobBrush" | "eraser" | "knife" | "smooth" | "pathEraser" | "join" => Box::new(GestureTool::new(id)),
        "curvature" => Box::new(CurvatureTool::default()),
        "addAnchor" | "deleteAnchor" | "anchorPoint" | "scissors" => Box::new(AnchorTool::new(id)),
        "arc" | "spiral" | "rectangularGrid" | "polarGrid" => Box::new(FamilyTool::new(id)),
        _ => return None,
    })
}

/// A handle's length as a fraction of its segment's chord where the handle runs along the chord.
/// It grows as the handle turns away from the chord ([`arc_handle`]).
pub(crate) const HANDLE_K: f64 = 1.0 / 3.0;

/// How long a handle leaving along `dir` should be for its segment, `chord`, to follow a circular
/// arc: `|chord| / (3 cos²(α/2))`, `α` the angle between the handle and the chord. A third of the
/// chord along it, up to two thirds at 90° (the cap: a handle turned further is treated as at 90°).
fn arc_handle(chord: Vec2, dir: Vec2) -> f64 {
    let (l, ld) = (chord.hypot(), dir.hypot());
    if !(l > 1e-9 && ld > 1e-12) {
        return 0.0;
    }
    // cos²(α/2) = (1 + cos α) / 2.
    let cos = (dir.dot(chord) / (ld * l)).clamp(0.0, 1.0);
    2.0 * HANDLE_K * l / (1.0 + cos)
}

/// The sine of half the angle between a smooth point's chords (sin 15°) below which its handles
/// shorten: a turn tighter than 30° is cut back toward a corner instead of swinging round the
/// circle through the three points, which for a narrow V is a near-whole circle.
pub(crate) const TIGHT_TURN: f64 = 0.258_819_045_102_520_8;

/// The handles `(in, out)` of a smooth point `p` between `prev` and `next`, so the curve through
/// the three follows the circle through them: both along that circle's tangent at `p`, the
/// direction of `(next − p)/|next − p|² − (prev − p)/|prev − p|²` (the shorter side weighs more),
/// each as long as [`arc_handle`] says for its own segment; in a turn tighter than 30°
/// ([`TIGHT_TURN`]) shorter, by the square of how far it is under, so a narrow V comes to a point.
/// Three points in a line give a straight tangent. None when there is no direction: a chord of no length, or a fold straight back on
/// itself. The point is then a corner.
pub(crate) fn smooth_handles(prev: Point, p: Point, next: Point) -> Option<(Point, Point)> {
    let (a, b) = (prev - p, next - p);
    let (la2, lb2) = (a.hypot2(), b.hypot2());
    if !(la2.is_finite() && lb2.is_finite()) || la2 <= 1e-18 || lb2 <= 1e-18 {
        return None;
    }
    // In a line with `p` not between its neighbours, the path folds straight back.
    if a.cross(b).abs() <= 1e-9 * la2.sqrt() * lb2.sqrt() && a.dot(b) > 0.0 {
        return None;
    }
    let t = b / lb2 - a / la2;
    let lt = t.hypot();
    if !lt.is_finite() || lt * la2.sqrt().min(lb2.sqrt()) <= 1e-9 {
        return None;
    }
    let u = t / lt;
    // sin(φ/2) = √((1 − cos φ) / 2), φ the angle at `p` between the chords.
    let cos = (a.dot(b) / (la2.sqrt() * lb2.sqrt())).clamp(-1.0, 1.0);
    let k = (((1.0 - cos) / 2.0).sqrt() / TIGHT_TURN).min(1.0).powi(2);
    let (h_in, h_out) = (p - u * (k * arc_handle(a, -u)), p + u * (k * arc_handle(b, u)));
    finite(h_in, h_out)
}

/// The one handle an end `p` of an open path gets so its segment, to the neighbour `q`, follows
/// the same circle as the curve at `q`: `q`'s tangent mirrored in the chord, so the end leaves the
/// chord at the angle the curve meets `q` at, and as long as [`arc_handle`] says. Where `q`'s own
/// handle on their segment falls short of the circle's (a tight turn at `q`), the end handle turns
/// toward the chord and shortens in that share, so the end segment straightens too. `forward` when
/// `p` comes before `q` on the path (its first anchor), else after it (its last). None when `q`
/// has no handle to take a tangent from (a corner): the segment stays straight.
pub(crate) fn end_handle(p: Point, q: &Anchor, forward: bool) -> Option<Point> {
    let t = if q.has_out() {
        q.h_out - q.p
    } else if q.has_in() {
        q.p - q.h_in
    } else {
        return None;
    };
    let (t, chord) = (if forward { t } else { -t }, q.p - p);
    let (lt, lc) = (t.hypot(), chord.hypot());
    if !(lt > 1e-12 && lc > 1e-9) {
        return None;
    }
    let (t, c) = (t / lt, chord / lc);
    let d = c * (2.0 * t.dot(c)) - t;
    let back = if forward { q.h_in } else { q.h_out } - q.p;
    let full = arc_handle(p - q.p, back);
    let share = if back.hypot() > 1e-9 && full > 1e-9 { (back.hypot() / full).min(1.0) } else { 1.0 };
    // Short of the circle, the end also turns toward its chord in that share.
    let d = c * (1.0 - share) + d * share;
    let d = d / d.hypot().max(1e-12);
    let h = p + d * (share * arc_handle(chord, d));
    (h.x.is_finite() && h.y.is_finite()).then_some(h)
}

/// `(a, b)` when every coordinate is finite.
fn finite(a: Point, b: Point) -> Option<(Point, Point)> {
    (a.x.is_finite() && a.y.is_finite() && b.x.is_finite() && b.y.is_finite()).then_some((a, b))
}

/// A spline through `points` (Catmull-Rom converted to cubic Béziers). Points flagged `true` are
/// corners (no handles); open ends have no handles either. Used by the freehand fitting (Pencil,
/// Paintbrush); the Curvature tool has its own rule, [`curvature_spline`].
pub fn catmull_rom(points: &[(Point, bool)], closed: bool) -> SubPath {
    let n = points.len();
    let mut anchors = Vec::with_capacity(n);
    for i in 0..n {
        let (p, corner) = points[i];
        let ends = !closed && (i == 0 || i + 1 == n);
        if corner || ends || n < 3 {
            anchors.push(Anchor::corner(p));
            continue;
        }
        let prev = points[(i + n - 1) % n].0;
        let next = points[(i + 1) % n].0;
        let t = (next - prev) / 6.0;
        if t.hypot() < 1e-9 {
            anchors.push(Anchor::corner(p));
            continue;
        }
        anchors.push(Anchor { p, h_in: p - t, h_out: p + t, kind: AnchorKind::Smooth });
    }
    SubPath::new(anchors, closed && n > 2)
}

/// A spline through `points` by the Curvature tool's rule (not a uniform Catmull-Rom: see
/// [`catmull_rom`], which the freehand fitting keeps): each stretch of three points follows the
/// circle through them. Every smooth point takes [`smooth_handles`] from its neighbours (a corner,
/// or one with no direction, gets none); with three or more points the ends of an open path get
/// [`end_handle`] into the curve unless flagged `true`, and a closed path has no ends. Points flagged `true` are corners; two points are a straight line. The
/// drawing, its preview and the engine's `path.curvature` all build the path with this.
pub fn curvature_spline(points: &[(Point, bool)], closed: bool) -> SubPath {
    let n = points.len();
    let mut anchors: Vec<Anchor> = Vec::with_capacity(n);
    for (i, &(p, corner)) in points.iter().enumerate() {
        let open_end = !closed && (i == 0 || i + 1 == n);
        let neighbours = (n >= 3 && !corner && !open_end)
            .then(|| (points.get((i + n - 1) % n), points.get((i + 1) % n)))
            .and_then(|(prev, next)| Some((prev?.0, next?.0)));
        anchors.push(match neighbours.and_then(|(prev, next)| smooth_handles(prev, p, next)) {
            Some((h_in, h_out)) => Anchor { p, h_in, h_out, kind: AnchorKind::Smooth },
            None => Anchor::corner(p),
        });
    }
    if n >= 3 && !closed {
        // The end handles mirror the neighbours' tangents, which are in place by now.
        let (first, last) = (points.first().is_some_and(|f| !f.1), points.last().is_some_and(|l| !l.1));
        let head = match (anchors.first(), anchors.get(1)) {
            (Some(a), Some(b)) if first => end_handle(a.p, b, true),
            _ => None,
        };
        let tail = match (anchors.last(), n.checked_sub(2).and_then(|j| anchors.get(j))) {
            (Some(a), Some(b)) if last => end_handle(a.p, b, false),
            _ => None,
        };
        if let (Some(h), Some(a)) = (head, anchors.first_mut()) {
            a.h_out = h;
        }
        if let (Some(h), Some(a)) = (tail, anchors.last_mut()) {
            a.h_in = h;
        }
    }
    SubPath::new(anchors, closed && n > 2)
}

/// `[[x, y], …]` for command params.
pub fn points_json(pts: &[Point]) -> Value {
    Value::Array(pts.iter().map(|p| json!([p.x, p.y])).collect())
}

/// A polyline preview path.
pub fn polyline(pts: &[Point]) -> BezPath {
    let mut bp = BezPath::new();
    if let Some(f) = pts.first() {
        bp.move_to(*f);
        for p in &pts[1..] {
            bp.line_to(*p);
        }
    }
    bp
}

/// The map that takes a circle about the origin to the Eraser's tip of the same size: an ellipse
/// whose long axis runs at `angle` degrees counter-clockwise on the page (y-down document space)
/// and whose short axis is `roundness` percent of the long one (kept within 1–100).
pub fn eraser_tip(angle: f64, roundness: f64) -> Affine {
    ellipse_tip(angle, roundness.clamp(1.0, 100.0))
}

/// Map a round brush tip to a page-oriented ellipse. 0 percent Roundness is drawn as
/// 0.1 percent so its inverse is defined.
pub fn blob_tip(angle: f64, roundness: f64) -> Affine {
    ellipse_tip(angle, roundness.clamp(0.1, 100.0))
}

fn ellipse_tip(angle: f64, roundness: f64) -> Affine {
    let t = angle.to_radians();
    let u = Vec2::new(t.cos(), -t.sin());
    let v = Vec2::new(-u.y, u.x);
    let r = roundness / 100.0;
    let (xx, xy, yy) = (u.x * u.x + r * v.x * v.x, u.x * u.y + r * v.x * v.y, u.y * u.y + r * v.y * v.y);
    Affine::new([xx, xy, xy, yy, 0.0, 0.0])
}

/// The area the Eraser's tip (`size` across its long axis, [`eraser_tip`]'s `angle` and
/// `roundness`) covers along `pts`: a round stroke along the points squashed by the tip's map,
/// stretched back.
pub fn eraser_area(pts: &[Point], size: f64, angle: f64, roundness: f64) -> PathData {
    swept_tip_area(pts, size, eraser_tip(angle, roundness))
}

/// The filled area covered by a Blob Brush's page-oriented elliptical tip.
pub fn blob_area(pts: &[Point], size: f64, angle: f64, roundness: f64) -> PathData {
    swept_tip_area(pts, size, blob_tip(angle, roundness))
}

fn swept_tip_area(pts: &[Point], size: f64, stretch: Affine) -> PathData {
    let squash = stretch.inverse();
    let mut round: Vec<Point> = pts.iter().map(|p| squash * *p).collect();
    if let [p] = round[..] {
        round.push(p + Vec2::new(0.01, 0.0));
    }
    po::outline_stroke(&PathData::single(SubPath::polyline(&round, false)), size, Cap::Round, Join::Round, 4.0).transformed(stretch)
}

/// Visit `n` and everything inside it, depth first in paint order, but a Shaper Group's original
/// shapes (its first child), which are not shown.
pub(crate) fn walk_shown<'a>(n: &'a vectorcraft_doc::Node, f: &mut impl FnMut(&'a vectorcraft_doc::Node)) {
    f(n);
    for c in n.children().into_iter().flatten().skip(usize::from(n.extras().shaper.is_some())) {
        walk_shown(c, f);
    }
}

/// Visit the nodes the anchor tools and the Lasso may pick, bottom to top ([`walk_shown`]). In
/// isolation mode that is the isolated object and its contents, so in Construction mode, where a
/// Shaper Group's original shapes are isolated, it visits them.
pub(crate) fn walk_pickable<'a>(cx: &ToolContext<'a>, mut f: impl FnMut(&'a vectorcraft_doc::Node)) {
    if let Some(id) = cx.isolation
        && let Some(n) = cx.doc.node(id)
    {
        walk_shown(n, &mut f);
    } else if cx.isolation.is_none() {
        for l in &cx.doc.layers {
            walk_shown(l, &mut f);
        }
    }
}

/// Editable path nodes, selected ones first, then the rest top-most first ([`walk_pickable`]).
pub(crate) fn candidate_paths(cx: &ToolContext) -> Vec<NodeId> {
    candidates(cx, false)
}

/// [`candidate_paths`], with selected type on a path outside perspective among the selected ones:
/// the objects whose anchors the Add, Delete and Anchor Point tools edit (#10862).
pub(crate) fn anchor_owners(cx: &ToolContext) -> Vec<NodeId> {
    candidates(cx, true)
}

fn candidates(cx: &ToolContext, path_type: bool) -> Vec<NodeId> {
    let picks = |n: &vectorcraft_doc::Node| n.path_data().is_some() || (path_type && crate::select::is_path_type(n));
    let mut v: Vec<NodeId> = cx.selection.objects.iter().copied().filter(|id| cx.doc.node(*id).is_some_and(picks)).collect();
    let mut rest = vec![];
    walk_pickable(cx, |n| {
        if let NodeKind::Path { guide: false, .. } = &n.kind {
            rest.push(n.id);
        }
    });
    rest.reverse();
    // The loop skips ids that are already listed.
    let mut seen: std::collections::HashSet<NodeId> = v.iter().copied().collect();
    for id in rest {
        if seen.insert(id) {
            v.push(id);
        }
    }
    let editable = cx.doc.editable();
    v.retain(|id| editable(*id));
    v
}

/// The selected paths the Pen and the Curvature tool edit (not guides, nor locked or hidden ones).
pub(crate) fn editable_paths<'a>(cx: &'a ToolContext) -> impl Iterator<Item = NodeId> + 'a {
    let editable = cx.doc.editable();
    cx.selection
        .objects
        .iter()
        .copied()
        .filter(move |&id| editable(id) && cx.doc.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Path { guide: false, .. })))
}

/// [`editable_paths`] with selected type on a path outside perspective: the objects the Pen's Auto
/// Add/Delete adds anchors to and deletes them from (#10862).
pub(crate) fn editable_anchor_owners<'a>(cx: &'a ToolContext) -> impl Iterator<Item = NodeId> + 'a {
    let editable = cx.doc.editable();
    cx.selection.objects.iter().copied().filter(move |&id| {
        editable(id) && cx.doc.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Path { guide: false, .. }) || crate::select::is_path_type(n))
    })
}

/// The paths whose anchors show with the Pen: the selected ones, and those inside selected groups
/// and compound paths (not guides, nor locked or hidden ones).
pub(crate) fn shown_paths(cx: &ToolContext) -> Vec<NodeId> {
    shown(cx, false)
}

/// [`shown_paths`] with selected type on a path outside perspective, as the Anchor Point tool the
/// Pen lends takes it ([`anchor_owners`]): the objects whose anchors Pen + Alt converts (#10862).
pub(crate) fn shown_anchor_owners(cx: &ToolContext) -> Vec<NodeId> {
    shown(cx, true)
}

fn shown(cx: &ToolContext, path_type: bool) -> Vec<NodeId> {
    fn inside(n: &vectorcraft_doc::Node, v: &mut Vec<NodeId>) {
        match &n.kind {
            NodeKind::Path { guide: false, .. } => v.push(n.id),
            // A Shape Builder group's first child is its shaper, not art.
            NodeKind::Group { children, .. } | NodeKind::Compound { children, .. } => {
                for c in children.iter().skip(usize::from(n.extras().shaper.is_some())) {
                    inside(c, v);
                }
            }
            _ => {}
        }
    }
    let mut v = vec![];
    for n in cx.selection.objects.iter().filter_map(|id| cx.doc.node(*id)) {
        if path_type && crate::select::is_path_type(n) {
            v.push(n.id);
        } else {
            inside(n, &mut v);
        }
    }
    let editable = cx.doc.editable();
    v.retain(|id| editable(*id));
    v
}

/// Nearest anchor within `tol` on the [`anchor_owners`], selected type on a path's path included:
/// (path, subpath, anchor).
pub(crate) fn hit_owner_anchor(cx: &ToolContext, p: Point, tol: f64) -> Option<(NodeId, usize, usize)> {
    anchor_in(cx, anchor_owners(cx), p, tol)
}

/// Nearest anchor within `tol` on the first of `ids` that has one: (path, subpath, anchor). Type on
/// a path among `ids` offers its path's anchors ([`vectorcraft_doc::Node::anchor_path`]). Each
/// anchor is picked where the canvas draws it ([`crate::drawn`]); one that a clipping mask hides is
/// passed over ([`Masks`]).
pub(crate) fn anchor_in(cx: &ToolContext, ids: impl IntoIterator<Item = NodeId>, p: Point, tol: f64) -> Option<(NodeId, usize, usize)> {
    let masks = Masks::new(cx);
    let mut best: Option<((NodeId, usize, usize), f64)> = None;
    for id in ids {
        let Some(pd) = drawn::anchor_path(cx.doc, id) else { continue };
        let shows = masks.show(id);
        for (si, ai, a) in pd.anchors() {
            let d = a.p.distance(p);
            if d <= tol && best.is_none_or(|b| d < b.1 - 1e-9) && shows(a.p) {
                best = Some(((id, si, ai), d));
            }
        }
        if best.is_some() {
            break;
        }
    }
    best.map(|b| b.0)
}

/// Nearest point on a path segment within `tol`: (path, subpath, segment, t).
pub(crate) fn hit_segment(cx: &ToolContext, p: Point, tol: f64) -> Option<(NodeId, usize, usize, f64)> {
    segment_in(cx, candidate_paths(cx), p, tol)
}

/// [`hit_segment`] on the [`anchor_owners`], selected type on a path's path included.
pub(crate) fn hit_owner_segment(cx: &ToolContext, p: Point, tol: f64) -> Option<(NodeId, usize, usize, f64)> {
    segment_in(cx, anchor_owners(cx), p, tol)
}

/// Nearest point within `tol` on a segment of the first of `ids` that passes there: (path,
/// subpath, segment, t). Type on a path among `ids` offers its path's segments. Each segment is
/// picked where the canvas draws it, on the parts of it that no clipping mask hides ([`Masks`]).
pub(crate) fn segment_in(cx: &ToolContext, ids: impl IntoIterator<Item = NodeId>, p: Point, tol: f64) -> Option<(NodeId, usize, usize, f64)> {
    let masks = Masks::new(cx);
    ids.into_iter().find_map(|id| {
        let pd = drawn::anchor_path(cx.doc, id)?;
        masks.nearest_segment(id, &pd, p, tol).map(|(si, seg, t, _)| (id, si, seg, t))
    })
}

/// A segment that [`nearest_segment`] found: its path, subpath and index, the place of the nearest
/// point on it, and the segment where the canvas draws it.
pub(crate) struct SegmentHit {
    pub(crate) id: NodeId,
    pub(crate) subpath: usize,
    pub(crate) segment: usize,
    pub(crate) t: f64,
    pub(crate) curve: CubicBez,
}

/// The segment of any of the paths `ids` that passes nearest to `p`, within `tol`; of paths at the
/// same distance, the first of `ids`. Each path is measured where the canvas draws it
/// ([`crate::drawn`]), on the parts that no clipping mask hides ([`Masks`]). A path whose nearest
/// point `usable`, given the segment and the point's place on it, turns down is passed over.
pub(crate) fn nearest_segment(
    cx: &ToolContext,
    ids: impl IntoIterator<Item = NodeId>,
    p: Point,
    tol: f64,
    usable: impl Fn(&CubicBez, f64) -> bool,
) -> Option<SegmentHit> {
    let masks = Masks::new(cx);
    let ranks: HashMap<NodeId, usize> = ids.into_iter().enumerate().map(|(rank, id)| (id, rank)).collect();
    // The nearest hit, with its distance and its path's place among `ids`.
    let mut best: Option<(SegmentHit, f64, usize)> = None;
    let mut measure = |id: NodeId, rank: usize, path: &PathData| {
        // A path whose control points' box, with its edges, lies out of reach holds no point within
        // reach.
        let near = |b: Rect| p.x >= b.x0 - tol && p.x <= b.x1 + tol && p.y >= b.y0 - tol && p.y <= b.y1 + tol;
        if !path.control_bounds().is_some_and(near) {
            return;
        }
        let Some((subpath, segment, t, d)) = masks.nearest_segment(id, path, p, tol) else { return };
        if best.as_ref().is_some_and(|(_, nearest, first)| (d, rank) >= (*nearest, *first)) {
            return;
        }
        let Some(curve) = path.subpaths.get(subpath).map(|sp| sp.segment(segment)) else { return };
        if usable(&curve, t) {
            best = Some((SegmentHit { id, subpath, segment, t, curve }, d, rank));
        }
    };
    // One walk places each blend once, however many of its keys are among `ids`.
    let mut walked = HashSet::new();
    walk_drawn(
        cx.doc,
        cx.isolation,
        |n| ranks.contains_key(&n.id),
        |n, at_drawn, _| {
            walked.insert(n.id);
            if let (Some(rank), Some(path)) = (ranks.get(&n.id), at_drawn.path_data()) {
                measure(n.id, *rank, path);
            }
        },
    );
    // The walk leaves out a Shaper Group's original shapes, which can be selected.
    for (id, rank) in ranks.iter().filter(|(id, _)| !walked.contains(*id)) {
        if let Some(path) = drawn::path(cx.doc, *id) {
            measure(*id, *rank, &path);
        }
    }
    best.map(|(hit, ..)| hit)
}

/// Add an anchor where [`hit_segment`] or [`segment_in`] found a segment.
pub(crate) fn insert_anchor((id, si, seg, t): (NodeId, usize, usize, f64)) -> Action {
    Action::Exec("path.insertAnchor".into(), json!({"id": id.0, "subpath": si, "segment": seg, "t": t}))
}

/// Delete the anchor [`hit_owner_anchor`] or [`anchor_in`] found.
pub(crate) fn remove_anchor((id, si, ai): (NodeId, usize, usize)) -> Action {
    Action::Exec("path.removeAnchor".into(), json!({"id": id.0, "subpath": si, "anchor": ai}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::ParamCurve;

    /// A segment is straight only when its handles lie on its line between its ends; a bend of 50 pt
    /// on a segment 100,000,000 pt long is a curve.
    #[test]
    fn segment_is_straight_needs_handles_on_the_line_between_the_ends() {
        let seg = |h1: (f64, f64), h2: (f64, f64), end: f64| {
            let a = Anchor::with_handles(Point::new(0.0, 0.0), Point::new(0.0, 0.0), Point::new(h1.0, h1.1));
            let b = Anchor::with_handles(Point::new(end, 0.0), Point::new(h2.0, h2.1), Point::new(end, 0.0));
            segment_is_straight(&SubPath::new(vec![a, b], false), 0)
        };
        assert!(seg((0.0, 0.0), (100.0, 0.0), 100.0));
        assert!(seg((30.0, 0.0), (70.0, 0.0), 100.0));
        assert!(!seg((30.0, 1.0), (70.0, 0.0), 100.0));
        assert!(!seg((150.0, 0.0), (-50.0, 0.0), 100.0), "turns back along its line");
        assert!(!seg((3e7, 50.0), (7e7, 50.0), 1e8), "a long, gentle bend");
    }

    #[test]
    fn catmull_rom_passes_through_points() {
        let pts = [(Point::new(0.0, 0.0), false), (Point::new(50.0, 50.0), false), (Point::new(100.0, 0.0), false)];
        let sp = catmull_rom(&pts, false);
        assert_eq!(sp.anchors.len(), 3);
        assert_eq!(sp.anchors[1].p, Point::new(50.0, 50.0));
        assert_eq!(sp.anchors[1].kind, AnchorKind::Smooth);
        // The middle tangent is horizontal (parallel to first → last).
        assert!((sp.anchors[1].h_out.y - 50.0).abs() < 1e-9);
        assert!(!sp.anchors[0].has_out());
    }

    /// The freehand fitting (Pencil, Paintbrush) keeps its rule: a symmetric handle of a sixth of
    /// the chord between the neighbours, corners and open ends without handles.
    #[test]
    fn catmull_rom_keeps_the_freehand_rule() {
        let pts = [(pt(0.0, 0.0), false), (pt(10.0, 0.0), false), (pt(200.0, 100.0), false), (pt(150.0, 160.0), true), (pt(0.0, 200.0), false)];
        let sp = catmull_rom(&pts, false);
        let t = (pts[2].0 - pts[0].0) / 6.0;
        assert_eq!((sp.anchors[1].h_in, sp.anchors[1].h_out), (pts[1].0 - t, pts[1].0 + t));
        let t = (pts[3].0 - pts[1].0) / 6.0;
        assert_eq!((sp.anchors[2].h_in, sp.anchors[2].h_out), (pts[2].0 - t, pts[2].0 + t));
        for i in [0, 3, 4] {
            assert_eq!(sp.anchors[i], Anchor::corner(pts[i].0), "anchor {i}");
        }
        // Closed: every smooth point wraps round.
        let t = (pts[1].0 - pts[4].0) / 6.0;
        let closed = catmull_rom(&pts, true);
        assert_eq!((closed.anchors[0].h_in, closed.anchors[0].h_out), (pts[0].0 - t, pts[0].0 + t));
    }

    #[test]
    fn three_points_curve_through_all_of_them() {
        let pts = [(pt(0.0, 0.0), false), (pt(50.0, 50.0), false), (pt(100.0, 0.0), false)];
        let sp = curvature_spline(&pts, false);
        assert_eq!(sp.anchors.len(), 3);
        assert_eq!((sp.anchors[1].p, sp.anchors[1].kind), (pt(50.0, 50.0), AnchorKind::Smooth));
        // The middle tangent is horizontal.
        assert!((sp.anchors[1].h_out.y - 50.0).abs() < 1e-9);
        // Both ends get one handle into the curve, none on the outer side.
        let (first, last) = (sp.anchors[0], sp.anchors[2]);
        assert!(first.has_out() && !first.has_in() && last.has_in() && !last.has_out());
        assert!(!sp.segment_is_line(0) && !sp.segment_is_line(1));
    }

    fn pt(x: f64, y: f64) -> Point {
        Point::new(x, y)
    }

    fn smooth(points: &[(f64, f64)]) -> Vec<(Point, bool)> {
        points.iter().map(|&(x, y)| (pt(x, y), false)).collect()
    }

    fn finite(sp: &SubPath) -> bool {
        sp.anchors.iter().all(|a| [a.p, a.h_in, a.h_out].iter().all(|q| q.x.is_finite() && q.y.is_finite()))
    }

    /// The point at `deg` degrees on the circle of radius `r` round `c`.
    fn on_circle(c: Point, r: f64, deg: f64) -> Point {
        let a = deg.to_radians();
        Point::new(c.x + r * a.cos(), c.y + r * a.sin())
    }

    /// The largest relative error of the curve's distance from `c` against `r`, sampled.
    fn off_circle(sp: &SubPath, c: Point, r: f64) -> f64 {
        (0..sp.segment_count())
            .flat_map(|i| (0..=50).map(move |k| (i, f64::from(k) / 50.0)))
            .map(|(i, t)| (sp.segment(i).eval(t).distance(c) - r).abs() / r)
            .fold(0.0, f64::max)
    }

    /// The angle between two directions, in degrees.
    fn angle(a: Vec2, b: Vec2) -> f64 {
        a.cross(b).abs().atan2(a.dot(b)).to_degrees()
    }

    /// Three points on a circle give a curve that stays on it, the ends included, however they
    /// are spaced along it (a J or a U as much as an even arc).
    #[test]
    fn three_points_on_a_circle_follow_it() {
        let c = pt(300.0, 300.0);
        for degs in [[210.0, 270.0, 330.0], [180.0, 230.0, 340.0], [150.0, 270.0, 30.0], [100.0, 180.0, 280.0]] {
            let pts: Vec<(Point, bool)> = degs.iter().map(|&d| (on_circle(c, 100.0, d), false)).collect();
            let sp = curvature_spline(&pts, false);
            assert_eq!(sp.segment_count(), 2, "{degs:?}");
            let e = off_circle(&sp, c, 100.0);
            assert!(e < 0.01, "{degs:?}: {:.3}% off the circle", e * 100.0);
        }
    }

    /// Three points: both ends get a handle, leaving the chord at the angle the curve meets the
    /// middle point at, measured from the same chord.
    #[test]
    fn the_ends_leave_their_chord_as_the_curve_meets_the_middle() {
        let pts = smooth(&[(100.0, 100.0), (130.0, 400.0), (420.0, 430.0)]);
        let sp = curvature_spline(&pts, false);
        let (first, mid, last) = (sp.anchors[0], sp.anchors[1], sp.anchors[2]);
        assert!(first.has_out() && last.has_in());
        let t = mid.h_out - mid.p;
        let c = mid.p - first.p;
        assert!((angle(first.h_out - first.p, c) - angle(t, c)).abs() < 1e-9);
        let c = last.p - mid.p;
        assert!((angle(last.p - last.h_in, c) - angle(t, c)).abs() < 1e-9);
    }

    /// The middle tangent is the circle's: for points symmetric about a vertical axis it is
    /// horizontal, and the handle on the shorter side is the shorter.
    #[test]
    fn the_tangent_is_the_circles() {
        let sp = curvature_spline(&smooth(&[(0.0, 0.0), (50.0, 80.0), (100.0, 0.0)]), false);
        let m = sp.anchors[1];
        assert!((m.h_out.y - m.p.y).abs() < 1e-9 && (m.h_in.y - m.p.y).abs() < 1e-9);
        assert!(m.h_out.x > m.p.x && m.h_in.x < m.p.x);
        let (prev, p, next) = (pt(0.0, 0.0), pt(10.0, 0.0), pt(200.0, 100.0));
        let (h_in, h_out) = smooth_handles(prev, p, next).unwrap();
        assert!(p.distance(h_in) < p.distance(h_out));
        assert!((h_in - p).cross(h_out - p).abs() < 1e-9 && (h_in - p).dot(h_out - p) < 0.0, "in line, on either side");
        // A handle along its chord is a third of it; turned 90° from it, two thirds.
        assert!((arc_handle(Vec2::new(30.0, 0.0), Vec2::new(1.0, 0.0)) - 10.0).abs() < 1e-12);
        assert!((arc_handle(Vec2::new(30.0, 0.0), Vec2::new(0.0, 1.0)) - 20.0).abs() < 1e-12);
        assert!((arc_handle(Vec2::new(30.0, 0.0), Vec2::new(-1.0, 0.1)) - 20.0).abs() < 1e-12, "capped at 90°");
    }

    /// A narrow V comes to a point at its foot instead of swinging round the circle through its
    /// three points, ends included; a turn of 30° or more keeps the circle's handles.
    #[test]
    fn a_narrow_v_comes_to_a_point() {
        let sp = curvature_spline(&smooth(&[(0.0, 0.0), (35.0, 800.0), (70.0, 10.0)]), false);
        for seg in 0..2 {
            for k in 0..=40 {
                let x = sp.segment(seg).eval(f64::from(k) / 40.0).x;
                assert!((-3.0..=73.0).contains(&x), "segment {seg} reaches x = {x}");
            }
        }
        let m = sp.anchors[1];
        assert!(m.p.distance(m.h_out) < 0.1 * m.p.distance(pt(70.0, 10.0)));
        // A U whose chords meet at about 45° still follows its circle.
        let c = pt(300.0, 300.0);
        let pts: Vec<(Point, bool)> = [225.0, 90.0, 315.0].iter().map(|&d| (on_circle(c, 100.0, d), false)).collect();
        let sp = curvature_spline(&pts, false);
        assert_eq!(sp.segment_count(), 2);
        assert!(off_circle(&sp, c, 100.0) < 0.01);
    }

    /// Two line segments `(a, b)` and `(c, d)` cross.
    fn crosses(a: Point, b: Point, c: Point, d: Point) -> bool {
        let side = |p: Point, q: Point, r: Point| (q - p).cross(r - p);
        let (d1, d2, d3, d4) = (side(c, d, a), side(c, d, b), side(a, b, c), side(a, b, d));
        d1 * d2 < 0.0 && d3 * d4 < 0.0
    }

    /// Very uneven spacing: no NaN, and the curve never crosses itself.
    #[test]
    fn very_uneven_spacing_stays_finite_and_simple() {
        for pts in [
            vec![(0.0, 0.0), (1.0, 0.0), (1000.0, 500.0), (1001.0, 520.0), (1500.0, 0.0)],
            vec![(0.0, 0.0), (800.0, 10.0), (802.0, 400.0), (0.5, 410.0)],
            vec![(0.0, 0.0), (0.001, 0.001), (300.0, 0.0), (300.0, 900.0), (299.0, 901.0)],
        ] {
            let sp = curvature_spline(&smooth(&pts), false);
            assert!(finite(&sp), "{pts:?}");
            let poly: Vec<Point> =
                (0..sp.segment_count()).flat_map(|i| (0..30).map(move |k| (i, f64::from(k) / 30.0))).map(|(i, t)| sp.segment(i).eval(t)).collect();
            for i in 0..poly.len() - 1 {
                for j in i + 2..poly.len() - 1 {
                    assert!(!crosses(poly[i], poly[i + 1], poly[j], poly[j + 1]), "{pts:?} crosses itself near {:?}", poly[i]);
                }
            }
        }
    }

    #[test]
    fn two_points_are_a_line_and_corners_have_no_handles() {
        let sp = curvature_spline(&smooth(&[(0.0, 0.0), (80.0, 40.0)]), false);
        assert!(sp.anchors.iter().all(|a| !a.has_in() && !a.has_out()) && sp.segment_is_line(0));
        // An Alt-clicked middle point is a corner; its neighbours keep their end handle only where
        // the neighbour has a handle on that segment, so both segments here stay straight.
        let pts = [(pt(0.0, 0.0), false), (pt(50.0, 50.0), true), (pt(100.0, 0.0), false)];
        let sp = curvature_spline(&pts, false);
        assert!(!sp.anchors[1].has_in() && !sp.anchors[1].has_out());
        assert!(sp.segment_is_line(0) && sp.segment_is_line(1));
        // An Alt-clicked end stays a corner while the other end curves in.
        let pts = [(pt(0.0, 0.0), true), (pt(50.0, 50.0), false), (pt(100.0, 0.0), false), (pt(150.0, 50.0), false)];
        let sp = curvature_spline(&pts, false);
        assert!(!sp.anchors[0].has_out() && sp.anchors[3].has_in());
    }

    #[test]
    fn a_closed_path_is_smooth_all_round() {
        let pts = smooth(&[(0.0, 0.0), (100.0, 10.0), (120.0, 90.0), (10.0, 100.0)]);
        let sp = curvature_spline(&pts, true);
        assert!(sp.closed);
        for a in &sp.anchors {
            assert_eq!(a.kind, AnchorKind::Smooth);
            assert!((a.h_in - a.p).cross(a.h_out - a.p).abs() < 1e-9 * a.p.distance(a.h_out).max(1.0) * a.p.distance(a.h_in).max(1.0));
        }
    }

    #[test]
    fn degenerate_points_become_corners_without_nan() {
        // A repeated point, and a fold straight back on itself.
        let dup = curvature_spline(&smooth(&[(0.0, 0.0), (50.0, 0.0), (50.0, 0.0), (100.0, 40.0)]), false);
        let fold = curvature_spline(&smooth(&[(0.0, 0.0), (100.0, 0.0), (0.0, 0.0)]), false);
        let same = curvature_spline(&smooth(&[(5.0, 5.0), (5.0, 5.0), (5.0, 5.0)]), true);
        for sp in [&dup, &fold, &same] {
            assert!(finite(sp));
        }
        assert_eq!(fold.anchors[1].kind, AnchorKind::Corner);
        assert!(!fold.anchors[1].has_in() && !fold.anchors[1].has_out());
        assert!(smooth_handles(pt(0.0, 0.0), pt(0.0, 0.0), pt(1.0, 0.0)).is_none());
    }

    #[test]
    fn all_tools_exist() {
        for id in [
            "pencil",
            "paintbrush",
            "blobBrush",
            "eraser",
            "knife",
            "smooth",
            "pathEraser",
            "join",
            "curvature",
            "addAnchor",
            "deleteAnchor",
            "anchorPoint",
            "scissors",
            "arc",
            "spiral",
            "rectangularGrid",
            "polarGrid",
        ] {
            assert_eq!(create(id).unwrap().id(), id);
        }
        assert!(create("selection").is_none());
    }
}
