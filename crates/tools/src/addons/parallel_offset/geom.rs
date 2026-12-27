//! Single-sided parallel curve offset geometry (open and closed paths).
//!
//! - Open subpaths produce a single clean, continuous, loop-free open parallel curve on the chosen
//!   side via a four-stage CAD-style pipeline:
//!   1. Sanitize degenerate micro-segments and near-zero endpoint handles on the input curve.
//!   2. Compute the raw piecewise parallel offset (`kurbo::offset::offset_cubic` with a finite
//!      sampled fallback for curved segments, exact normal shift for straight segments) plus
//!      `Miter`, `Round`, or `Bevel` outer joins.
//!   3. Trim all self-intersecting cusp loops and inner-corner folds globally using distance to
//!      the source curve so tight inner bends (`R < |d|`) and repeated re-offsets stay clean.
//!   4. Refit smooth runs into minimal cubic Béziers (`craft_pathops::fit_cubics`) while keeping
//!      straight runs exact and preserving hard corners (`Miter`, `Bevel`, trimmed inner corners).
//! - Closed subpaths delegate to `craft_pathops::try_offset_path`, which handles self-intersection
//!   trimming cleanly when insetting or expanding closed contours.

use craft_geom::{BezPath, PathData, Point, SubPath, Vec2};
use craft_pathops::{Join, fit_cubics, try_offset_path};
use kurbo::{Arc as KurboArc, CubicBez, Line, ParamCurve, ParamCurveArclen, ParamCurveDeriv, ParamCurveNearest, PathEl, PathSeg, Shape};

/// Curve-offset fitting tolerance for `kurbo::offset::offset_cubic` (pt).
const OFFSET_TOL: f64 = 0.02;
/// Threshold below which a cubic's control handles are treated as collinear with its chord (pt).
const STRAIGHT_TOL: f64 = 1e-4;
/// Shortest non-degenerate segment length (pt).
const MIN_SEG_LEN: f64 = 1e-4;
/// Fallback sample count when `offset_cubic` emits non-finite coordinates on a degenerate curve.
const FALLBACK_STEPS: usize = 64;
/// Angle threshold (radians, ~22°) above which a polyline vertex is preserved as a sharp corner.
const CORNER_ANGLE_RAD: f64 = 0.38;
/// Maximum cubic refit error tolerance (pt).
const REFIT_TOL: f64 = 0.06;
/// Safety cap on flattened raw polyline points to keep interactive live preview responsive.
const MAX_POLY_PTS: usize = 4096;

/// Corner join style for parallel offsets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CornerJoin {
    #[default]
    Miter,
    Round,
    Bevel,
}

impl CornerJoin {
    pub fn from_key(s: &str) -> Option<Self> {
        match s {
            "miter" => Some(Self::Miter),
            "round" => Some(Self::Round),
            "bevel" => Some(Self::Bevel),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Miter => "miter",
            Self::Round => "round",
            Self::Bevel => "bevel",
        }
    }

    pub const fn to_kurbo(self) -> Join {
        match self {
            Self::Miter => Join::Miter,
            Self::Round => Join::Round,
            Self::Bevel => Join::Bevel,
        }
    }
}

/// A sampled vertex of the offset polyline, with a flag marking hard corners (Miter/Bevel/trimmed
/// inner corners) that cubic refitting must preserve exactly.
#[derive(Clone, Copy, Debug)]
struct PolyPt {
    p: Point,
    corner: bool,
}

/// Geometry parameters for an outer join between two adjacent offset pieces.
struct OuterJoin {
    prev_end: Point,
    t_end: Vec2,
    next_start: Point,
    t_start: Vec2,
    vertex: Point,
    radius: f64,
    join: CornerJoin,
    miter_limit: f64,
    flat_tol: f64,
}
/// One offset segment piece as flattened points with endpoint tangents.
struct Piece {
    pts: Vec<Point>,
    t_start: Vec2,
    t_end: Vec2,
    vertex_start: Point,
    straight: bool,
}

/// A line segment with precomputed AABB for fast intersection & distance queries.
#[derive(Clone, Copy)]
struct SegBox {
    a: Point,
    b: Point,
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
}

impl SegBox {
    fn new(a: Point, b: Point) -> Self {
        Self { a, b, min_x: a.x.min(b.x), min_y: a.y.min(b.y), max_x: a.x.max(b.x), max_y: a.y.max(b.y) }
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.min_x <= other.max_x && self.max_x >= other.min_x && self.min_y <= other.max_y && self.max_y >= other.min_y
    }

    fn box_dist_sq(&self, p: Point) -> f64 {
        let dx = if p.x < self.min_x {
            self.min_x - p.x
        } else if p.x > self.max_x {
            p.x - self.max_x
        } else {
            0.0
        };
        let dy = if p.y < self.min_y {
            self.min_y - p.y
        } else if p.y > self.max_y {
            p.y - self.max_y
        } else {
            0.0
        };
        dx * dx + dy * dy
    }

    fn dist_sq(&self, p: Point) -> f64 {
        let ab = self.b - self.a;
        let len2 = ab.hypot2();
        if len2 <= 1e-18 {
            return (p - self.a).hypot2();
        }
        let t = ((p - self.a).dot(ab) / len2).clamp(0.0, 1.0);
        let proj = self.a + ab * t;
        (p - proj).hypot2()
    }
}

/// Error returned when an open-path offset exceeds the interactive complexity limit rather than
/// collapsing legitimately to nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OffsetError {
    /// The simplified raw offset polyline exceeded [`MAX_POLY_PTS`].
    TooComplex,
}

/// Compute `count` parallel offset copies of `sp` at `1*signed_distance, 2*signed_distance, ...,
/// count*signed_distance`, returning [`OffsetError::TooComplex`] if any copy exceeds the point cap.
pub fn try_offset_subpath_copies(
    sp: &SubPath,
    signed_distance: f64,
    count: u32,
    join: CornerJoin,
    miter_limit: f64,
) -> Result<Vec<PathData>, OffsetError> {
    if !signed_distance.is_finite() || signed_distance.abs() < 1e-6 || count == 0 {
        return Ok(vec![]);
    }
    let mut out = Vec::with_capacity(count as usize);
    for k in 1..=count {
        let d = signed_distance * f64::from(k);
        if let Some(path) = try_offset_subpath(sp, d, join, miter_limit)? {
            out.push(path);
        }
    }
    Ok(out)
}

/// Compute `count` parallel offset copies of `sp` at `1*signed_distance, 2*signed_distance, ...,
/// count*signed_distance`, each computed from the original `sp` to avoid cumulative drift.
pub fn offset_subpath_copies(sp: &SubPath, signed_distance: f64, count: u32, join: CornerJoin, miter_limit: f64) -> Vec<PathData> {
    try_offset_subpath_copies(sp, signed_distance, count, join, miter_limit).unwrap_or_default()
}

/// Offset a single subpath by `signed_distance`, distinguishing complexity-limit rejection from a
/// legitimately collapsed offset (`Ok(None)`).
pub fn try_offset_subpath(sp: &SubPath, signed_distance: f64, join: CornerJoin, miter_limit: f64) -> Result<Option<PathData>, OffsetError> {
    if !signed_distance.is_finite() || signed_distance.abs() < 1e-6 || sp.anchors.len() < 2 {
        return Ok(None);
    }
    let miter = miter_limit.clamp(1.0, 500.0);
    if sp.closed {
        let Ok(res) = try_offset_path(&PathData::single(sp.clone()), signed_distance, join.to_kurbo(), miter) else {
            return Ok(None);
        };
        return Ok((!res.is_empty()).then_some(res));
    }
    offset_open_subpath(sp, signed_distance, join, miter)
}

/// Offset a single subpath by `signed_distance`.
///
/// - For closed subpaths, `signed_distance > 0` expands outward and `< 0` insets inward.
/// - For open subpaths, `signed_distance > 0` shifts along `tangent.turn_90()` and `< 0` shifts
///   along `-tangent.turn_90()`.
pub fn offset_subpath(sp: &SubPath, signed_distance: f64, join: CornerJoin, miter_limit: f64) -> Option<PathData> {
    try_offset_subpath(sp, signed_distance, join, miter_limit).ok().flatten()
}

/// Snap tiny endpoint handles onto their anchors so `offset_cubic` never divides by near-zero speed.
fn sanitize_cubic(mut c: CubicBez) -> CubicBez {
    if c.p1.distance(c.p0) < MIN_SEG_LEN {
        c.p1 = c.p0;
    }
    if c.p2.distance(c.p3) < MIN_SEG_LEN {
        c.p2 = c.p3;
    }
    c
}

/// True if cubic `c` is visually straight (both interior control points lie on the chord).
fn is_straight_cubic(c: CubicBez) -> bool {
    let chord = c.p3 - c.p0;
    let len = chord.hypot();
    if len < MIN_SEG_LEN {
        return c.p1.distance(c.p0) < MIN_SEG_LEN && c.p2.distance(c.p3) < MIN_SEG_LEN;
    }
    let u = chord / len;
    let d1 = (c.p1 - c.p0).cross(u).abs();
    let d2 = (c.p2 - c.p0).cross(u).abs();
    let p1 = (c.p1 - c.p0).dot(u);
    let p2 = (c.p2 - c.p0).dot(u);
    d1 <= STRAIGHT_TOL && d2 <= STRAIGHT_TOL && p1 >= -STRAIGHT_TOL && p1 <= len + STRAIGHT_TOL && p2 >= -STRAIGHT_TOL && p2 <= len + STRAIGHT_TOL
}

/// Compute `kurbo::offset::offset_cubic`, falling back to sampled normal points if any coordinate
/// is non-finite.
fn safe_offset_cubic(c: CubicBez, d: f64, tol: f64, out: &mut BezPath) {
    kurbo::offset::offset_cubic(c, d, tol, out);
    if out.elements().iter().all(el_is_finite) && out.elements().len() >= 2 {
        return;
    }
    let (tan0, tan1) = cubic_tangents(c);
    let mut dir = unit(tan0).unwrap_or(Vec2::new(1.0, 0.0));
    let last_dir = unit(tan1).unwrap_or(dir);
    let deriv = c.deriv();
    out.truncate(0);
    out.move_to(c.p0 + dir.turn_90() * d);
    for i in 1..FALLBACK_STEPS {
        let t = i as f64 / FALLBACK_STEPS as f64;
        if let Some(u) = unit(deriv.eval(t).to_vec2()) {
            dir = u;
        }
        out.line_to(c.eval(t) + dir.turn_90() * d);
    }
    out.line_to(c.p3 + last_dir.turn_90() * d);
}

fn el_is_finite(el: &PathEl) -> bool {
    let ok = |p: Point| p.x.is_finite() && p.y.is_finite();
    match *el {
        PathEl::MoveTo(p) | PathEl::LineTo(p) => ok(p),
        PathEl::QuadTo(a, b) => ok(a) && ok(b),
        PathEl::CurveTo(a, b, c) => ok(a) && ok(b) && ok(c),
        PathEl::ClosePath => true,
    }
}

/// Flatten a `BezPath` into a single contiguous point sequence (ignoring stray `MoveTo` splits).
fn flatten_to_points(bp: &BezPath, tol: f64) -> Vec<Point> {
    let mut pts = Vec::new();
    let mut push = |p: Point| {
        if p.x.is_finite() && p.y.is_finite() && pts.last().is_none_or(|q: &Point| q.distance(p) > 1e-6) {
            pts.push(p);
        }
    };
    kurbo::flatten(bp.iter(), tol, |el| match el {
        PathEl::MoveTo(p) | PathEl::LineTo(p) => push(p),
        _ => {}
    });
    pts
}

/// Offset a single open subpath along one side by `d`, trimming all cusp loops and inner-corner
/// self-intersections and refitting smooth runs into clean cubic Béziers.
fn offset_open_subpath(sp: &SubPath, d: f64, join: CornerJoin, miter_limit: f64) -> Result<Option<PathData>, OffsetError> {
    let n = sp.anchors.len();
    if n < 2 {
        return Ok(None);
    }
    let abs_d = d.abs();
    let flat_tol = (abs_d * 0.004).clamp(0.03, 0.15);

    // Stage 1 & 2: Build raw offset pieces for each non-degenerate segment.
    let mut pieces: Vec<Piece> = Vec::with_capacity(n - 1);
    let mut buf = BezPath::new();
    for i in 0..n - 1 {
        let a = &sp.anchors[i];
        let b = &sp.anchors[i + 1];
        let c = sanitize_cubic(CubicBez::new(a.p, a.h_out, b.h_in, b.p));
        if is_straight_cubic(c) {
            let chord = c.p3 - c.p0;
            let len = chord.hypot();
            if len < MIN_SEG_LEN {
                continue;
            }
            let t = chord / len;
            let normal = t.turn_90();
            let s = c.p0 + normal * d;
            let e = c.p3 + normal * d;
            pieces.push(Piece { pts: vec![s, e], t_start: t, t_end: t, vertex_start: c.p0, straight: true });
        } else {
            if c.arclen(0.1) < MIN_SEG_LEN {
                continue;
            }
            let (tan0, tan1) = cubic_tangents(c);
            let (Some(t_start), Some(t_end)) = (unit(tan0), unit(tan1)) else {
                continue;
            };
            safe_offset_cubic(c, d, OFFSET_TOL, &mut buf);
            let pts = flatten_to_points(&buf, flat_tol);
            if pts.len() >= 2 {
                pieces.push(Piece { pts, t_start, t_end, vertex_start: c.p0, straight: false });
            }
        }
    }
    if pieces.is_empty() {
        return Ok(None);
    }

    // Assemble one continuous raw offset polyline with explicit hard-corner flags at joins.
    let mut raw: Vec<PolyPt> = Vec::new();
    let push_pt = |raw: &mut Vec<PolyPt>, p: Point, corner: bool| {
        if !p.x.is_finite() || !p.y.is_finite() {
            return;
        }
        if let Some(last) = raw.last_mut()
            && last.p.distance(p) <= 1e-5
        {
            last.corner |= corner;
            return;
        }
        raw.push(PolyPt { p, corner });
    };

    for (idx, piece) in pieces.iter().enumerate() {
        if idx > 0 {
            let prev = &pieces[idx - 1];
            let prev_end = prev.pts[prev.pts.len() - 1];
            let next_start = piece.pts[0];
            if prev_end.distance(next_start) > 1e-4 {
                let cross = prev.t_end.cross(piece.t_start);
                if d * cross < -1e-7 {
                    append_outer_join_pts(
                        &mut raw,
                        &OuterJoin {
                            prev_end,
                            t_end: prev.t_end,
                            next_start,
                            t_start: piece.t_start,
                            vertex: piece.vertex_start,
                            radius: abs_d,
                            join,
                            miter_limit,
                            flat_tol,
                        },
                    );
                } else {
                    // Inner fold: mark end of prev and connect directly so Stage 3 trims the fold.
                    if let Some(last) = raw.last_mut() {
                        last.corner = true;
                    }
                    push_pt(&mut raw, next_start, true);
                }
            } else if (prev.straight != piece.straight || prev.t_end.cross(piece.t_start).abs() > 0.15)
                && let Some(last) = raw.last_mut()
            {
                last.corner = true;
            }
        }
        for (j, &p) in piece.pts.iter().enumerate() {
            let is_end = j == 0 || j + 1 == piece.pts.len();
            push_pt(&mut raw, p, piece.straight && is_end);
        }
    }

    if raw.len() < 2 {
        return Ok(None);
    }
    raw[0].corner = true;
    if let Some(last) = raw.last_mut() {
        last.corner = true;
    }

    // Collapse redundant collinear vertices on straight runs before loop trimming so finely
    // subdivided polylines keep minimal point counts and never exceed `MAX_POLY_PTS` needlessly.
    let raw = simplify_collinear_pts(raw);
    if raw.len() < 2 {
        return Ok(None);
    }
    if raw.len() > MAX_POLY_PTS {
        return Err(OffsetError::TooComplex);
    }

    // Flatten the source curve tightly once for accurate distance-to-source loop validation.
    let src_flat_tol = (abs_d * 0.0005).clamp(0.002, 0.02);
    let src_bp = PathData::single(sp.clone()).to_bezpath();
    let src_pts = flatten_to_points(&src_bp, src_flat_tol);
    let src_segs: Vec<SegBox> = src_pts.windows(2).map(|w| SegBox::new(w[0], w[1])).collect();

    // Stage 3: Trim all invalid self-intersecting cusp loops and inner-corner folds globally.
    let trim_ctx = LoopTrimCtx { src_segs: &src_segs, radius: abs_d, flat_tol, src_flat_tol };
    let trimmed = if !src_segs.is_empty() { trim_invalid_loops(&raw, &trim_ctx) } else { raw };
    if trimmed.len() < 2 {
        return Ok(None);
    }

    // Stage 4: Refit smooth runs into clean cubic Béziers while keeping straight runs and hard corners exact.
    let bp = fit_clean_polyline(&trimmed);
    let mut path = PathData::from_bezpath(&bp);
    for sub in &mut path.subpaths {
        sub.closed = false;
    }
    Ok((!path.is_empty()).then_some(path))
}

/// Drop redundant collinear interior vertices along straight runs while preserving every real turn
/// whose positional error from the replacement segment exceeds [`STRAIGHT_TOL`].
fn simplify_collinear_pts(pts: Vec<PolyPt>) -> Vec<PolyPt> {
    if pts.len() < 3 {
        return pts;
    }
    let mut out = Vec::with_capacity(pts.len());
    out.push(pts[0]);
    for i in 1..pts.len() - 1 {
        let prev = out[out.len() - 1].p;
        let cur = pts[i];
        let next = pts[i + 1].p;
        if let (Some(u0), Some(u1)) = (unit(cur.p - prev), unit(next - cur.p))
            && u0.dot(u1) > 1.0 - 1e-9
            && u0.cross(u1).abs() < 1e-6
            && SegBox::new(prev, next).dist_sq(cur.p) <= STRAIGHT_TOL * STRAIGHT_TOL
        {
            continue;
        }
        out.push(cur);
    }
    out.push(pts[pts.len() - 1]);
    out
}

/// Append outer join vertices (`Miter`, `Round`, `Bevel`) connecting `prev_end` to `next_start`.
fn append_outer_join_pts(raw: &mut Vec<PolyPt>, j: &OuterJoin) {
    match j.join {
        CornerJoin::Bevel => {
            if let Some(last) = raw.last_mut() {
                last.corner = true;
            }
            raw.push(PolyPt { p: j.next_start, corner: true });
        }
        CornerJoin::Miter => {
            if let Some(m) = ray_intersection(j.prev_end, j.t_end, j.next_start, -j.t_start)
                && m.distance(j.vertex) <= j.miter_limit * j.radius + 1e-6
            {
                raw.push(PolyPt { p: m, corner: true });
            } else {
                if let Some(last) = raw.last_mut() {
                    last.corner = true;
                }
                raw.push(PolyPt { p: j.next_start, corner: true });
            }
        }
        CornerJoin::Round => {
            let start_angle = (j.prev_end - j.vertex).atan2();
            let sweep = j.t_end.cross(j.t_start).atan2(j.t_end.dot(j.t_start));
            if sweep.abs() < 1e-6 || !sweep.is_finite() {
                raw.push(PolyPt { p: j.next_start, corner: true });
                return;
            }
            let arc = KurboArc::new(j.vertex, Vec2::splat(j.radius), start_angle, sweep, 0.0);
            let mut arc_bp = BezPath::new();
            arc_bp.move_to(j.prev_end);
            arc.to_cubic_beziers(OFFSET_TOL, |p1, p2, p3| arc_bp.curve_to(p1, p2, p3));
            for p in flatten_to_points(&arc_bp, j.flat_tol).into_iter().skip(1) {
                raw.push(PolyPt { p, corner: false });
            }
        }
    }
}

/// Minimum Euclidean distance from point `p` to any segment in `src_segs`.
fn min_dist_to_source(p: Point, src_segs: &[SegBox]) -> f64 {
    let mut best_sq = f64::INFINITY;
    for seg in src_segs {
        if seg.box_dist_sq(p) >= best_sq {
            continue;
        }
        let d2 = seg.dist_sq(p);
        if d2 < best_sq {
            best_sq = d2;
        }
    }
    best_sq.sqrt()
}

/// Parameters for distance-validated self-intersection loop trimming.
struct LoopTrimCtx<'a> {
    src_segs: &'a [SegBox],
    radius: f64,
    flat_tol: f64,
    src_flat_tol: f64,
}

/// True if the sub-chain `raw[i+1..=j]` closed at `ipt` is an invalid inner-corner fold or
/// tight-curvature cusp loop rather than a legitimate self-crossing of a looping source curve.
fn is_invalid_fold_loop(raw: &[PolyPt], i: usize, j: usize, ipt: Point, ctx: &LoopTrimCtx<'_>) -> bool {
    let count = j - i;
    if count == 0 {
        return false;
    }
    // Find the loop's maximum excursion from the crossing point `ipt`.
    let mut max_r = 0.0f64;
    let mut far_pt = raw[i + 1].p;
    for pt in &raw[i + 1..=j] {
        let r = pt.p.distance(ipt);
        if r > max_r {
            max_r = r;
            far_pt = pt.p;
        }
    }
    // Tiny micro-folds (e.g. shallow inner corners or numerical cusp wiggles) are always trimmed.
    if max_r <= (ctx.flat_tol * 4.0).max(0.5) {
        return true;
    }
    let tol = (ctx.src_flat_tol * 1.5).max(1e-3);
    let threshold = ctx.radius - tol;
    if threshold <= 0.0 {
        return false;
    }
    // The loop's furthest point from `ipt` must lie strictly inside the offset tube; on a valid
    // figure-8 lobe, the far side of the lobe sits at distance ≈ `radius` from the source curve.
    if min_dist_to_source(far_pt, ctx.src_segs) >= threshold {
        return false;
    }
    // Skip vertices right next to `ipt` (where distance to source approaches `radius` continuously),
    // and confirm all interior samples along the loop lie strictly inside the offset tube.
    let skip_r = (max_r * 0.15).max(ctx.flat_tol);
    let step = (count / 24).max(1);
    let mut k = i + 1;
    while k <= j {
        let p = raw[k].p;
        if p.distance(ipt) > skip_r && min_dist_to_source(p, ctx.src_segs) >= threshold {
            return false;
        }
        if k < j {
            let mid = p.lerp(raw[k + 1].p, 0.5);
            if mid.distance(ipt) > skip_r && min_dist_to_source(mid, ctx.src_segs) >= threshold {
                return false;
            }
        }
        k += step;
    }
    true
}

/// Remove all invalid self-intersecting cusp loops and inner-corner folds from `raw`.
fn trim_invalid_loops(raw: &[PolyPt], ctx: &LoopTrimCtx<'_>) -> Vec<PolyPt> {
    let seg_count = raw.len().saturating_sub(1);
    if seg_count < 3 {
        return raw.to_vec();
    }
    let boxes: Vec<SegBox> = (0..seg_count).map(|i| SegBox::new(raw[i].p, raw[i + 1].p)).collect();

    let mut out: Vec<PolyPt> = Vec::with_capacity(raw.len());
    out.push(raw[0]);

    let mut i = 0usize;
    let mut cur_start = raw[0].p;
    while i < seg_count {
        let seg_i = SegBox::new(cur_start, raw[i + 1].p);
        let mut best_shortcut: Option<(usize, Point, bool)> = None;

        // Search from furthest `j` backward so nested inner loops collapse in one clean step.
        for j in (i + 2..seg_count).rev() {
            if !seg_i.overlaps(&boxes[j]) {
                continue;
            }
            if let Some((ta, tb, ipt)) = line_segment_intersection(Line::new(seg_i.a, seg_i.b), Line::new(boxes[j].a, boxes[j].b))
                && ta > 1e-6
                && (tb < 1.0 - 1e-6 || j + 1 == seg_count)
                && is_invalid_fold_loop(raw, i, j, ipt, ctx)
            {
                best_shortcut = Some((j, ipt, tb >= 1.0 - 1e-6));
                break;
            }
        }

        if let Some((j, ipt, at_end)) = best_shortcut {
            if out.last().is_none_or(|q| q.p.distance(ipt) > 1e-5) {
                out.push(PolyPt { p: ipt, corner: true });
            } else if let Some(last) = out.last_mut() {
                last.corner = true;
            }
            if at_end {
                break;
            }
            cur_start = ipt;
            i = j;
        } else {
            let next = raw[i + 1];
            if out.last().is_none_or(|q| q.p.distance(next.p) > 1e-5) {
                out.push(next);
            } else if let Some(last) = out.last_mut() {
                last.corner |= next.corner;
            }
            i += 1;
            if i < seg_count {
                cur_start = raw[i].p;
            }
        }
    }

    if let Some(first) = out.first_mut() {
        first.corner = true;
    }
    if let Some(last) = out.last_mut() {
        last.corner = true;
    }
    out
}

/// Refit the cleaned polyline into a single open `BezPath`, keeping straight runs as exact lines
/// and smooth curved runs as minimal cubic Béziers while preserving hard corners.
fn fit_clean_polyline(pts: &[PolyPt]) -> BezPath {
    let mut bp = BezPath::new();
    if pts.len() < 2 {
        return bp;
    }
    // Mark any sharp interior turn as a hard corner so cubics never overshoot sharp vertices.
    let mut corners = vec![false; pts.len()];
    corners[0] = true;
    corners[pts.len() - 1] = true;
    for i in 1..pts.len() - 1 {
        if pts[i].corner {
            corners[i] = true;
            continue;
        }
        if let (Some(u0), Some(u1)) = (unit(pts[i].p - pts[i - 1].p), unit(pts[i + 1].p - pts[i].p)) {
            let angle = u0.cross(u1).atan2(u0.dot(u1)).abs();
            if angle > CORNER_ANGLE_RAD {
                corners[i] = true;
            }
        }
    }

    bp.move_to(pts[0].p);
    let mut run_start = 0usize;
    for i in 1..pts.len() {
        if !corners[i] {
            continue;
        }
        let run: Vec<Point> = pts[run_start..=i].iter().map(|v| v.p).collect();
        emit_fitted_run(&mut bp, &run);
        run_start = i;
    }
    bp
}

/// Emit a single straight line if `run` is collinear within tolerance, otherwise fit smooth cubics.
fn emit_fitted_run(bp: &mut BezPath, run: &[Point]) {
    if run.len() < 2 {
        return;
    }
    if run.len() == 2 || is_straight_run(run) {
        bp.line_to(run[run.len() - 1]);
        return;
    }
    let t0 = run_start_tangent(run);
    let t1 = run_end_tangent(run);
    let cubics = fit_cubics(run, t0, t1, REFIT_TOL);
    if cubics.is_empty() {
        for &p in &run[1..] {
            bp.line_to(p);
        }
    } else {
        for c in cubics {
            bp.curve_to(c.p1, c.p2, c.p3);
        }
    }
}

fn is_straight_run(run: &[Point]) -> bool {
    let a = run[0];
    let b = run[run.len() - 1];
    let chord = b - a;
    let len = chord.hypot();
    if len < 1e-6 {
        return true;
    }
    let u = chord / len;
    run[1..run.len() - 1].iter().all(|&p| {
        let d = (p - a).cross(u).abs();
        let proj = (p - a).dot(u);
        d <= 0.02 && proj >= -0.02 && proj <= len + 0.02
    })
}

fn run_start_tangent(run: &[Point]) -> Vec2 {
    for &p in &run[1..] {
        if let Some(u) = unit(p - run[0]) {
            return u;
        }
    }
    Vec2::new(1.0, 0.0)
}

fn run_end_tangent(run: &[Point]) -> Vec2 {
    let last = run[run.len() - 1];
    for &p in run[..run.len() - 1].iter().rev() {
        if let Some(u) = unit(last - p) {
            return u;
        }
    }
    Vec2::new(1.0, 0.0)
}

/// Intersect ray `p0 + s * d0` (`s > 0`) with ray `p1 + u * d1` (`u > 0`).
fn ray_intersection(p0: Point, d0: Vec2, p1: Point, d1: Vec2) -> Option<Point> {
    let det = d0.cross(d1);
    if det.abs() < 1e-9 {
        return None;
    }
    let delta = p1 - p0;
    let s = delta.cross(d1) / det;
    let u = delta.cross(d0) / det;
    (s > 0.0 && u > 0.0 && s.is_finite() && u.is_finite()).then(|| p0 + d0 * s)
}

/// Exact intersection of two finite line segments, returning `(ta, tb, point)` for `ta, tb in [0, 1]`.
fn line_segment_intersection(a: Line, b: Line) -> Option<(f64, f64, Point)> {
    let da = a.p1 - a.p0;
    let db = b.p1 - b.p0;
    let det = da.cross(db);
    if det.abs() < 1e-9 {
        return None;
    }
    let delta = b.p0 - a.p0;
    let ta = delta.cross(db) / det;
    let tb = delta.cross(da) / det;
    ((0.0..=1.0).contains(&ta) && (0.0..=1.0).contains(&tb)).then(|| (ta, tb, a.p0 + da * ta))
}

/// Nearest point on `sp` to `query`, plus the curve's unit normal (`tangent.turn_90()`) and squared
/// distance. Returns `None` for empty or degenerate subpaths.
pub fn nearest_with_normal(sp: &SubPath, query: Point) -> Option<(Point, Vec2, f64)> {
    let bp = PathData::single(sp.clone()).to_bezpath();
    let mut best: Option<(Point, Vec2, f64)> = None;
    for seg in bp.segments() {
        let hit = seg.nearest(query, 1e-3);
        let d2 = hit.distance_sq;
        if best.is_none_or(|(_, _, b)| d2 < b) {
            let pt = seg.eval(hit.t);
            let tan = tangent_at(seg, hit.t);
            if let Some(u) = unit(tan) {
                best = Some((pt, u.turn_90(), d2));
            }
        }
    }
    best
}

fn tangent_at(seg: PathSeg, t: f64) -> Vec2 {
    match seg {
        PathSeg::Line(l) => l.p1 - l.p0,
        PathSeg::Quad(q) => {
            let d = q.deriv().eval(t).to_vec2();
            if d.hypot() > MIN_SEG_LEN { d } else { q.p2 - q.p0 }
        }
        PathSeg::Cubic(c) => {
            let d = c.deriv().eval(t).to_vec2();
            if d.hypot() > MIN_SEG_LEN {
                d
            } else {
                let (t0, t1) = cubic_tangents(c);
                if t < 0.5 { t0 } else { t1 }
            }
        }
    }
}

fn cubic_tangents(c: CubicBez) -> (Vec2, Vec2) {
    let t0 = if (c.p1 - c.p0).hypot() > MIN_SEG_LEN {
        c.p1 - c.p0
    } else if (c.p2 - c.p0).hypot() > MIN_SEG_LEN {
        c.p2 - c.p0
    } else {
        c.p3 - c.p0
    };
    let t1 = if (c.p3 - c.p2).hypot() > MIN_SEG_LEN {
        c.p3 - c.p2
    } else if (c.p3 - c.p1).hypot() > MIN_SEG_LEN {
        c.p3 - c.p1
    } else {
        c.p3 - c.p0
    };
    (t0, t1)
}

fn unit(v: Vec2) -> Option<Vec2> {
    let len = v.hypot();
    (len > 1e-12 && len.is_finite()).then(|| v / len)
}

/// Determine the signed offset multiplier (`+1.0` or `-1.0`) for `side_pt` relative to `sp`.
///
/// - Closed subpath: `-1.0` (inward) when `side_pt` is inside `sp`, `+1.0` (outward) when outside.
/// - Open subpath: `+1.0` when `side_pt` lies on the `+normal` (`tangent.turn_90()`) side of the
///   nearest point on `sp`, `-1.0` on the opposite side.
pub fn side_for_point(sp: &SubPath, side_pt: Point) -> f64 {
    if sp.closed {
        let bp = PathData::single(sp.clone()).to_bezpath();
        return if bp.winding(side_pt) != 0 { -1.0 } else { 1.0 };
    }
    let Some((near, normal, _)) = nearest_with_normal(sp, side_pt) else {
        return 1.0;
    };
    if (side_pt - near).dot(normal) >= 0.0 { 1.0 } else { -1.0 }
}

/// The outward-oriented normal at `at` for a closed subpath (or the curve's `+normal` for an open
/// subpath), used to highlight which of the two perpendicular direction arrows matches `side`.
pub fn arrow_normal(sp: &SubPath, at: Point, normal: Vec2) -> Vec2 {
    if !sp.closed {
        return normal;
    }
    let bp = PathData::single(sp.clone()).to_bezpath();
    let probe = at + normal * 1e-2;
    if bp.winding(probe) != 0 { -normal } else { normal }
}

/// Check that every point in `path` is finite and within `limit` of the origin.
pub fn within_limit(path: &PathData, limit: f64) -> bool {
    path.subpaths.iter().all(|sp| {
        sp.anchors
            .iter()
            .all(|a| [a.p, a.h_in, a.h_out].into_iter().all(|p| p.x.is_finite() && p.y.is_finite() && p.x.abs() <= limit && p.y.abs() <= limit))
    })
}

#[cfg(test)]
mod tests {
    use craft_geom::{Anchor, PathData, Point, SubPath};

    use super::*;

    fn line_sp(a: (f64, f64), b: (f64, f64)) -> SubPath {
        SubPath::new(vec![Anchor::corner(Point::new(a.0, a.1)), Anchor::corner(Point::new(b.0, b.1))], false)
    }

    fn rect_sp(x: f64, y: f64, w: f64, h: f64) -> SubPath {
        SubPath::new(
            vec![
                Anchor::corner(Point::new(x, y)),
                Anchor::corner(Point::new(x + w, y)),
                Anchor::corner(Point::new(x + w, y + h)),
                Anchor::corner(Point::new(x, y + h)),
            ],
            true,
        )
    }

    #[test]
    fn straight_open_line_shifts_parallel_to_clicked_side() {
        let sp = line_sp((100.0, 0.0), (100.0, 100.0));
        let left_side = side_for_point(&sp, Point::new(80.0, 50.0));
        let right_side = side_for_point(&sp, Point::new(120.0, 50.0));
        assert_eq!(left_side, 1.0);
        assert_eq!(right_side, -1.0);

        let shifted = offset_subpath(&sp, 10.0 * left_side, CornerJoin::Miter, 4.0).expect("offset line");
        assert_eq!(shifted.subpaths.len(), 1);
        assert!(!shifted.subpaths[0].closed, "open line stays open");
        assert_eq!(shifted.subpaths[0].anchors.len(), 2, "straight line stays 2 anchors");
        assert!((shifted.subpaths[0].anchors[0].p.x - 90.0).abs() < 1e-6);
        assert!((shifted.subpaths[0].anchors[1].p.x - 90.0).abs() < 1e-6);
    }

    #[test]
    fn open_cubic_s_curve_stays_open_and_equidistant() {
        let sp = SubPath::new(
            vec![
                Anchor::with_handles(Point::new(0.0, 0.0), Point::new(0.0, 0.0), Point::new(60.0, 0.0)),
                Anchor::with_handles(Point::new(100.0, 100.0), Point::new(40.0, 100.0), Point::new(100.0, 100.0)),
            ],
            false,
        );
        let out = offset_subpath(&sp, 10.0, CornerJoin::Miter, 4.0).expect("offset s-curve");
        assert_eq!(out.subpaths.len(), 1);
        assert!(!out.subpaths[0].closed, "open S-curve stays open");
        let bp = PathData::single(sp).to_bezpath();
        for a in &out.subpaths[0].anchors {
            let best = bp.segments().map(|s| s.nearest(a.p, 1e-4).distance_sq.sqrt()).fold(f64::INFINITY, f64::min);
            assert!((best - 10.0).abs() < 0.2, "offset anchor at {:?} is {best} pt from source, expected 10", a.p);
        }
    }

    fn has_self_intersection(bp: &BezPath) -> bool {
        let pts = flatten_to_points(bp, 0.2);
        if pts.len() < 4 {
            return false;
        }
        for i in 0..pts.len() - 1 {
            let a = Line::new(pts[i], pts[i + 1]);
            for j in i + 2..pts.len() - 1 {
                let b = Line::new(pts[j], pts[j + 1]);
                if let Some((ta, tb, _)) = line_segment_intersection(a, b)
                    && ta > 1e-4
                    && ta < 1.0 - 1e-4
                    && tb > 1e-4
                    && tb < 1.0 - 1e-4
                {
                    return true;
                }
            }
        }
        false
    }

    #[test]
    fn tight_s_curve_repeated_reoffset_stays_single_clean_continuous_curve() {
        // S-curve with tight bends where offset distance exceeds local inner radius of curvature.
        let base = SubPath::new(
            vec![
                Anchor::with_handles(Point::new(50.0, 40.0), Point::new(50.0, 40.0), Point::new(10.0, 110.0)),
                Anchor::with_handles(Point::new(130.0, 200.0), Point::new(50.0, 210.0), Point::new(200.0, 190.0)),
                Anchor::with_handles(Point::new(160.0, 80.0), Point::new(190.0, 130.0), Point::new(140.0, 30.0)),
                Anchor::with_handles(Point::new(260.0, 50.0), Point::new(210.0, 10.0), Point::new(260.0, 50.0)),
            ],
            false,
        );
        let orig_len = PathData::single(base.clone()).to_bezpath().segments().map(|s| s.arclen(0.1)).sum::<f64>();
        for &d in &[15.0, -15.0] {
            let mut cur = base.clone();
            for step in 0..3 {
                let next = offset_subpath(&cur, d, CornerJoin::Round, 4.0).expect("repeated offset");
                assert_eq!(next.subpaths.len(), 1, "d={d} step {step}: must stay a single continuous subpath");
                assert!(!next.subpaths[0].closed, "d={d} step {step}: must stay open");
                assert!(within_limit(&next, 1e6), "d={d} step {step}: all coordinates finite");
                let bp = next.to_bezpath();
                assert!(!has_self_intersection(&bp), "d={d} step {step}: must not contain cusp/fold self-intersections");
                let next_len = bp.segments().map(|s| s.arclen(0.1)).sum::<f64>();
                assert!(next_len > orig_len * 0.4, "d={d} step {step}: no large chunks deleted ({next_len} vs {orig_len})");
                cur = next.subpaths.into_iter().next().expect("one subpath");
            }
        }
    }

    #[test]
    fn open_l_polyline_handles_miter_round_bevel_and_inner_trim() {
        let sp = SubPath::new(
            vec![Anchor::corner(Point::new(0.0, 0.0)), Anchor::corner(Point::new(100.0, 0.0)), Anchor::corner(Point::new(100.0, 100.0))],
            false,
        );
        let inner = offset_subpath(&sp, 10.0, CornerJoin::Miter, 4.0).expect("inner offset");
        assert!(!inner.subpaths[0].closed);
        let mid = inner.subpaths[0].anchors[1].p;
        assert!((mid.x - 90.0).abs() < 1e-4 && (mid.y - 10.0).abs() < 1e-4, "trimmed inner corner: {mid:?}");

        let miter = offset_subpath(&sp, -10.0, CornerJoin::Miter, 4.0).expect("miter outer");
        assert!(miter.subpaths[0].anchors.iter().any(|a| (a.p.x - 110.0).abs() < 1e-4 && (a.p.y + 10.0).abs() < 1e-4));

        let bevel = offset_subpath(&sp, -10.0, CornerJoin::Bevel, 4.0).expect("bevel outer");
        assert!(!bevel.subpaths[0].anchors.iter().any(|a| (a.p.x - 110.0).abs() < 1e-4 && (a.p.y + 10.0).abs() < 1e-4));

        let round = offset_subpath(&sp, -10.0, CornerJoin::Round, 4.0).expect("round outer");
        assert!(round.subpaths[0].anchors.iter().any(|a| a.h_out != a.p || a.h_in != a.p), "round join produces curved arc");
    }

    #[test]
    fn zero_chord_loop_cubic_offsets_as_curved_segment() {
        let sp = SubPath::new(
            vec![
                Anchor::with_handles(Point::new(0.0, 0.0), Point::new(0.0, 0.0), Point::new(100.0, 0.0)),
                Anchor::with_handles(Point::new(0.0, 0.0), Point::new(100.0, 100.0), Point::new(0.0, 0.0)),
            ],
            false,
        );
        let out = offset_subpath(&sp, 10.0, CornerJoin::Miter, 4.0).expect("offset loop cubic");
        assert_eq!(out.subpaths.len(), 1);
        assert!(!out.subpaths[0].closed);
        assert!(within_limit(&out, 1e6));

        // Same zero-chord loop cubic embedded inside a longer path is preserved, not dropped.
        let longer = SubPath::new(
            vec![
                Anchor::corner(Point::new(-50.0, 0.0)),
                Anchor::with_handles(Point::new(0.0, 0.0), Point::new(0.0, 0.0), Point::new(100.0, 0.0)),
                Anchor::with_handles(Point::new(0.0, 0.0), Point::new(100.0, 100.0), Point::new(0.0, 0.0)),
                Anchor::corner(Point::new(0.0, -50.0)),
            ],
            false,
        );
        let longer_out = offset_subpath(&longer, 10.0, CornerJoin::Miter, 4.0).expect("offset path with loop");
        let len = longer_out.to_bezpath().segments().map(|s| s.arclen(0.1)).sum::<f64>();
        assert!(len > 150.0, "loop segment stays in longer path (arclen={len})");
    }

    #[test]
    fn over_cap_wavy_open_path_returns_error_instead_of_untrimmed_folds() {
        // Non-collinear zigzag exceeding MAX_POLY_PTS cannot be collapsed and must return TooComplex.
        let mut anchors = Vec::with_capacity(MAX_POLY_PTS + 200);
        for i in 0..MAX_POLY_PTS + 200 {
            let y = if i % 2 == 0 { 0.0 } else { 20.0 };
            anchors.push(Anchor::corner(Point::new(i as f64 * 5.0, y)));
        }
        let sp = SubPath::new(anchors, false);
        assert_eq!(try_offset_subpath(&sp, 10.0, CornerJoin::Miter, 4.0), Err(OffsetError::TooComplex));
    }

    #[test]
    fn shallow_turn_on_long_span_keeps_middle_vertex_within_positional_tolerance() {
        let sp = SubPath::new(
            vec![Anchor::corner(Point::new(0.0, 0.0)), Anchor::corner(Point::new(2_000_000.0, 0.0)), Anchor::corner(Point::new(4_000_000.0, 1.0))],
            false,
        );
        let out = offset_subpath(&sp, 10.0, CornerJoin::Miter, 4.0).expect("offset long shallow turn");
        assert_eq!(out.subpaths[0].anchors.len(), 3, "middle vertex must be kept when dropping it shifts the path by ~0.5 pt");
        let mid = out.subpaths[0].anchors[1].p;
        assert!((mid.x - 2_000_000.0).abs() < 0.01 && (mid.y - 10.0).abs() < 0.01, "unexpected middle vertex: {mid:?}");
    }

    #[test]
    fn heavily_subdivided_l_polyline_still_trims_inner_corner() {
        let mut anchors = Vec::with_capacity(4200);
        for i in 0..2100 {
            anchors.push(Anchor::corner(Point::new(100.0 * (i as f64 / 2100.0), 0.0)));
        }
        for i in 0..=2100 {
            anchors.push(Anchor::corner(Point::new(100.0, 100.0 * (i as f64 / 2100.0))));
        }
        let sp = SubPath::new(anchors, false);
        let inner = offset_subpath(&sp, 10.0, CornerJoin::Miter, 4.0).expect("subdivided inner offset");
        let bp = inner.to_bezpath();
        assert!(!has_self_intersection(&bp), "inner fold must be trimmed");
        let mid = inner.subpaths[0].anchors[1].p;
        assert!((mid.x - 90.0).abs() < 1e-4 && (mid.y - 10.0).abs() < 1e-4, "trimmed inner corner: {mid:?}");
    }

    #[test]
    fn closed_square_insets_when_clicked_inside_and_expands_when_clicked_outside() {
        let sq = rect_sp(0.0, 0.0, 100.0, 100.0);
        assert_eq!(side_for_point(&sq, Point::new(50.0, 50.0)), -1.0);
        assert_eq!(side_for_point(&sq, Point::new(120.0, 50.0)), 1.0);

        let inset = offset_subpath(&sq, 10.0 * side_for_point(&sq, Point::new(50.0, 50.0)), CornerJoin::Miter, 4.0).expect("inset square");
        let bb = inset.to_bezpath().bounding_box();
        assert!((bb.width() - 80.0).abs() < 0.2 && (bb.height() - 80.0).abs() < 0.2, "inset bbox: {bb:?}");

        let copies = offset_subpath_copies(&sq, 10.0, 3, CornerJoin::Miter, 4.0);
        assert_eq!(copies.len(), 3);
        let outer_bb = copies[2].to_bezpath().bounding_box();
        assert!((outer_bb.width() - 160.0).abs() < 0.2, "3rd copy bbox: {outer_bb:?}");
    }
}
