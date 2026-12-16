//! Strokes as filled geometry outside the canvas:
//!
//! - [`for_writer`]: what a file format whose strokes only have a weight, caps, joins, a miter
//!   limit and a dash array (SVG, PDF) writes so a stroke looks as it does on the canvas: a plain
//!   stroke where that is exact, else the filled path that Outline Stroke makes (arrowheads,
//!   width profiles, dashes fitted to corners, dots);
//! - [`outline_region`]: the area a stroke paints as one clean path, used by the live Outline
//!   Stroke effect. The Outline Stroke command uses [`try_outline_region`].

use craft_geom::{FillRule, PathData, SubPath};
use craft_pathops::{BoolOp, DEFAULT_PRECISION, PathOpsError, stroke_region, try_boolean, try_unite_all};
use kurbo::{BezPath, Rect, Shape};
use vectorcraft_doc::{LineCap, LineJoin, StrokeAlign, StrokeLayer};

use super::{StrokePieces, aligned_width, is_closed, line_outline, line_outline_pieces, outline_by, plain_outline, stroke_pieces};

/// Flattening/fitting tolerance of written and outlined strokes (document points).
pub const OUTLINE_TOL: f64 = 0.01;

/// What a writer draws for one stroke (in the coordinate space of its path).
#[derive(Clone, Debug)]
pub struct Written {
    pub shape: WrittenShape,
    /// `Some` for an inside or outside stroke of a closed path drawn twice as wide: the shape is
    /// clipped to the path's interior (inside) or has the interior removed (outside). `None` when
    /// the shape is the outline that [`try_outline_region`] already keeps on its side.
    pub side: Option<StrokeAlign>,
}

/// The geometry of a [`Written`] stroke.
#[derive(Clone, Debug)]
pub enum WrittenShape {
    /// A plain stroke of the path itself at `width`, with the layer's caps, joins, miter limit
    /// and dash pattern.
    Stroke { width: f64 },
    /// Filled outlines (non-zero rule): the one path of [`try_outline_region`], already on its
    /// side of an aligned stroke's path. A stroke whose line and arrowheads can't be united, or
    /// whose line is too thin to keep there, has the line's own outline, then each arrowhead. Those overlap, so they take the stroke's opacity
    /// once, as a group. A gradient along or across the stroke ([`StrokeLayer::path_gradient`])
    /// paints its [`gradient_slices`](super::gradient_slices) clipped to the outlines instead.
    Fill(Vec<BezPath>),
}

/// Does `st` draw as a plain centred stroke on every path (no alignment, arrowheads, width
/// profile, brush, fitted dashes, dots or gradient along or across it)? Writers then need no
/// geometry for it.
pub fn is_plain(st: &StrokeLayer) -> bool {
    st.align == StrokeAlign::Center
        && st.start_arrow.is_none()
        && st.end_arrow.is_none()
        && st.profile.is_none()
        && st.brush.is_none()
        && !needs_outline_dashes(st)
        && st.path_gradient().is_none()
}

/// Dashes a plain stroke can't draw like the canvas: fitted to corners, or zero-length dashes
/// (dots) with a cap that paints them.
fn needs_outline_dashes(st: &StrokeLayer) -> bool {
    st.dash.as_ref().is_some_and(|d| d.is_dashed() && (d.align_corners || (st.cap != LineCap::Butt && d.pattern.contains(&0.0))))
}

/// Do these pieces of `st` need filled outlines (see [`is_plain`])? Alignment alone doesn't; a
/// gradient along or across the stroke paints slices clipped to them.
fn needs_outline(pieces: &StrokePieces, st: &StrokeLayer) -> bool {
    !pieces.heads.is_empty() || st.profile.is_some() || needs_outline_dashes(st) || st.path_gradient().is_some()
}

/// How a writer draws stroke `st` along `bp` (fill rule `rule`, brushes aside) to match the
/// canvas. Filled outlines are the one path of [`try_outline_region`], so a file holds the
/// anchors that Expand and Outline Stroke give. When that fails, or drops the whole line as too
/// thin, they are the line's own outline and each arrowhead (see [`WrittenShape::Fill`]).
pub fn for_writer(bp: &BezPath, rule: FillRule, st: &StrokeLayer) -> Written {
    if is_plain(st) {
        return Written { shape: WrittenShape::Stroke { width: st.width }, side: None };
    }
    let closed = is_closed(bp);
    let side = (st.align != StrokeAlign::Center && closed).then_some(st.align);
    let width = aligned_width(st, closed);
    let pieces = stroke_pieces(bp, st);
    if !needs_outline(&pieces, st) {
        return Written { shape: WrittenShape::Stroke { width }, side };
    }
    if let Ok(Outlined { region, line_dropped: false }) = outline(&PathData::from_bezpath(bp), rule, st, false)
        && !region.is_empty()
    {
        return Written { shape: WrittenShape::Fill(vec![region.to_bezpath()]), side: None };
    }
    let mut fills = vec![line_outline(&pieces.line, st, width, OUTLINE_TOL)];
    fills.extend(pieces.heads.into_iter().map(|h| h.outline));
    fills.retain(|f| !f.elements().is_empty());
    Written { shape: WrittenShape::Fill(fills), side }
}

impl Written {
    /// Bounds of what is drawn before the alignment clip, for a path with bounds `path_bounds`
    /// (covers miter spikes and projecting caps).
    pub fn reach(&self, st: &StrokeLayer, path_bounds: Rect) -> Rect {
        match &self.shape {
            WrittenShape::Stroke { width } => {
                let miter = if st.join == LineJoin::Miter { st.miter_limit.max(1.0) } else { 1.0 };
                let cap = if st.cap == LineCap::Square { std::f64::consts::SQRT_2 } else { 1.0 };
                let r = width / 2.0 * miter.max(cap);
                path_bounds.inflate(r, r)
            }
            WrittenShape::Fill(fills) => fills.iter().map(Shape::bounding_box).fold(path_bounds, |a, b| a.union(b)),
        }
    }
}

/// The area stroke `st` paints along `path` (fill rule `rule`) as one clean path, as on the
/// canvas: the line (width profile, dashes, caps, joins) united with the arrowheads, and kept
/// inside or outside a closed path for inside or outside alignment. Brushes are not drawn.
/// Clean the body and each arrowhead as separate parts, then unite the parts that could be cleaned.
/// If a piece of the body cannot be cleaned in the fallback, drop the entire body. If uniting the
/// body with the arrowheads fails, return the body alone. A failed alignment leaves an empty outline.
/// [`try_outline_region`] reports these failures instead.
pub fn outline_region(path: &PathData, rule: FillRule, st: &StrokeLayer) -> PathData {
    outline(path, rule, st, true).map(|o| o.region).unwrap_or_default()
}

/// A path operation failed, cleanup erased a nonempty piece of a cut outline, or a union of nonempty regions came back empty.
/// A whole stroke that cleans to nothing paints no area and yields an empty path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooComplex;

/// The same stroke area as [`outline_region`], with an error if cleanup or a path operation fails and the outline
/// cannot be completed. A stroke that paints no area returns an empty path.
pub fn try_outline_region(path: &PathData, rule: FillRule, st: &StrokeLayer) -> Result<PathData, TooComplex> {
    outline(path, rule, st, false).map(|o| o.region)
}

/// What [`outline`] makes of a stroke.
struct Outlined {
    region: PathData,
    /// The line's outline has elements and cleans to nothing (a sliver), so `region` holds at
    /// most the arrowheads.
    line_dropped: bool,
}

/// The outline behind [`outline_region`] (`allow_partial`) and [`try_outline_region`]. A body
/// without a width profile whose cleanup fails or returns an empty path is tried again as kurbo's compact
/// outline, then as outlines of short runs ([`line_outline_pieces`], [`united`]).
/// If the compact outline cleans to nothing and the fallback produces one piece, clean it as a whole outline.
fn outline(path: &PathData, rule: FillRule, st: &StrokeLayer, allow_partial: bool) -> Result<Outlined, TooComplex> {
    if !(st.width > 0.0 && st.width.is_finite()) || path.is_empty() {
        return Ok(Outlined { region: PathData::default(), line_dropped: false });
    }
    let bez = path.to_bezpath();
    let closed = is_closed(&bez);
    let width = aligned_width(st, closed);
    let pieces = stroke_pieces(&bez, st);
    let keep = |result: Result<PathData, TooComplex>| if allow_partial { Ok(result.unwrap_or_default()) } else { result };
    let body = line_outline(&pieces.line, st, width, OUTLINE_TOL);
    let mut region = clean(&body);
    let mut recovered_in_pieces = false;
    if !region.as_ref().is_ok_and(|r| !r.is_empty()) && st.profile.is_none() && !body.elements().is_empty() {
        let whole = region;
        // After a failed or empty cleanup, try kurbo's compact outline, then unite outlines of short runs.
        region = clean(&outline_by(plain_outline, &pieces.line, st, width, OUTLINE_TOL));
        if !region.as_ref().is_ok_and(|r| !r.is_empty())
            && let Some(runs) = line_outline_pieces(&pieces.line, st, width, OUTLINE_TOL, PIECE_SEGMENTS)
        {
            region = match runs.as_slice() {
                [run] if region.is_ok() => clean(run),
                _ => united(runs),
            };
            recovered_in_pieces = region.as_ref().is_ok_and(|r| !r.is_empty());
        }
        // If the fallbacks fail, keep a whole body that cleaned to nothing.
        region = region.or(whole);
    }
    let region = keep(region)?;
    let line_dropped = region.is_empty() && !body.elements().is_empty();
    let mut parts = Vec::new();
    for head in &pieces.heads {
        let head = keep(clean(&head.outline))?;
        if !head.is_empty() {
            parts.push(head);
        }
    }
    let region = if parts.is_empty() {
        region
    } else {
        let whole = if recovered_in_pieces {
            // Sweeping the whole recovered body could exceed the budget again.
            union_clean(parts).and_then(|heads| unite_two(&region, &heads))
        } else {
            if !region.is_empty() {
                parts.push(region.clone());
            }
            union_clean(parts)
        };
        match whole {
            Err(TooComplex) if allow_partial => region,
            whole => whole?,
        }
    };

    if !closed || region.is_empty() {
        return Ok(Outlined { region, line_dropped });
    }
    let op = match st.align {
        StrokeAlign::Inside => BoolOp::Intersect,
        StrokeAlign::Outside => BoolOp::Difference,
        StrokeAlign::Center => return Ok(Outlined { region, line_dropped }),
    };
    let region = craft_pathops::try_boolean(&region, FillRule::NonZero, path, rule, op, craft_pathops::DEFAULT_PRECISION).map_err(|_| TooComplex)?;
    Ok(Outlined { region, line_dropped })
}

/// The stroke region for contour sampling. Empty coverage succeeds, and incomplete geometry returns an error.
pub fn contour_region(path: &PathData, rule: FillRule, st: &StrokeLayer, min_width: f64) -> Result<PathData, PathOpsError> {
    if !(st.width > 0.0 && st.width.is_finite()) || path.is_empty() {
        return Ok(PathData::default());
    }
    let bp = path.to_bezpath();
    let closed = is_closed(&bp);
    let pieces = stroke_pieces(&bp, st);
    let width = aligned_width(st, closed).max(min_width);
    let body = try_tidy_contour_outline(line_outline(&pieces.line, st, width, OUTLINE_TOL)).or_else(|err| {
        if st.profile.is_some() {
            return Err(err);
        }
        try_tidy_contour_outline(outline_by(plain_outline, &pieces.line, st, width, OUTLINE_TOL))
    })?;
    let region = if pieces.heads.is_empty() {
        body
    } else {
        let parts: Vec<_> = std::iter::once(body).chain(pieces.heads.iter().map(|head| PathData::from_bezpath(&head.outline))).collect();
        let refs: Vec<_> = parts.iter().map(|part| (part, FillRule::NonZero)).collect();
        try_tidy_contour_outline(try_unite_all(&refs)?.to_bezpath())?
    };
    // Both alignment operations leave an empty stroke empty, regardless of the clip's complexity.
    if region.is_empty() {
        return Ok(region);
    }
    match alignment_clip(st.align, closed) {
        Some(op) => try_boolean(&region, FillRule::NonZero, path, rule, op, DEFAULT_PRECISION),
        None => Ok(region),
    }
}

/// Use the shared stroke refit, which removes surplus anchors and chooses the sweep axis.
fn try_tidy_contour_outline(outline: BezPath) -> Result<PathData, PathOpsError> {
    if outline.elements().is_empty() {
        return Ok(PathData::default());
    }
    // With one outline the cleanup can only fail as a whole. A fallible sweep is needed
    // when its empty result could also represent genuinely empty coverage.
    let region = stroke_region(std::slice::from_ref(&outline));
    if region.is_empty() {
        return try_unite_all(&[(&PathData::from_bezpath(&outline), FillRule::NonZero)]);
    }
    Ok(region)
}

fn alignment_clip(align: StrokeAlign, closed: bool) -> Option<BoolOp> {
    match align {
        StrokeAlign::Inside if closed => Some(BoolOp::Intersect),
        StrokeAlign::Outside if closed => Some(BoolOp::Difference),
        _ => None,
    }
}

/// Clean a single outline, using normalization to distinguish a sliver from a failed sweep.
fn clean(outline: &BezPath) -> Result<PathData, TooComplex> {
    if outline.elements().is_empty() {
        return Ok(PathData::default());
    }
    let region = craft_pathops::stroke_region(std::slice::from_ref(outline));
    if region.is_empty() {
        craft_pathops::try_normalize(&PathData::from_bezpath(outline), FillRule::NonZero).map_err(|_| TooComplex)?;
    }
    Ok(region)
}

/// Union clean, consistently wound regions in one sweep. Appending their contours into a
/// single operand ensures that the sweep either includes all of them or fails.
fn union_clean(mut parts: Vec<PathData>) -> Result<PathData, TooComplex> {
    if parts.len() <= 1 {
        return Ok(parts.pop().unwrap_or_default());
    }
    let mut all = BezPath::new();
    for part in parts {
        all.extend(part.to_bezpath());
    }
    let region = clean(&all)?;
    if region.is_empty() {
        return Err(TooComplex);
    }
    Ok(region)
}

/// Minimum segments per run when [`outline_region`] falls back to [`line_outline_pieces`].
const PIECE_SEGMENTS: usize = 2;

/// The union of the filled outlines `pieces` (non-zero rule) as one clean path. Each piece is
/// cleaned on its own, then neighbors in the list are united in pairs, level by level. Skip outlines
/// with no elements. Fail if cleanup erases a piece with elements or if any cleanup or union errors.
pub(super) fn united(pieces: Vec<BezPath>) -> Result<PathData, TooComplex> {
    let cleaned = each(&pieces, |piece| {
        let region = clean(piece)?;
        if region.is_empty() && !piece.elements().is_empty() {
            return Err(TooComplex);
        }
        Ok(region)
    })?;
    let mut regions: Vec<PathData> = cleaned.into_iter().filter(|r| !r.is_empty()).collect();
    while regions.len() > 1 {
        let pairs: Vec<&[PathData]> = regions.chunks(2).collect();
        regions = each(&pairs, |pair| match pair {
            [a, b] => unite_two(a, b),
            [a] => Ok(a.clone()),
            _ => Ok(PathData::default()),
        })?;
    }
    Ok(regions.pop().unwrap_or_default())
}

/// The union of clean regions `a` and `b`. Only the contours of each whose bounds meet the other's
/// bounds are united; the rest cannot overlap the other region and are kept as they are. A hole
/// lies inside the bounds of the contour around it, so a hole that is united always goes with that
/// contour. A union error or an empty union of nonempty contours fails the operation.
pub(super) fn unite_two(a: &PathData, b: &PathData) -> Result<PathData, TooComplex> {
    let (Some(ba), Some(bb)) = (bounds(&a.subpaths), bounds(&b.subpaths)) else {
        return Ok(PathData::new(a.subpaths.iter().chain(&b.subpaths).cloned().collect()));
    };
    let meets = |sp: &SubPath, other: Rect| bounds(std::slice::from_ref(sp)).is_some_and(|h| h.overlaps(other));
    let (near_a, far_a): (Vec<SubPath>, Vec<SubPath>) = a.subpaths.iter().cloned().partition(|sp| meets(sp, bb));
    let (near_b, far_b): (Vec<SubPath>, Vec<SubPath>) = b.subpaths.iter().cloned().partition(|sp| meets(sp, ba));
    if near_a.is_empty() || near_b.is_empty() {
        return Ok(PathData::new(a.subpaths.iter().chain(&b.subpaths).cloned().collect()));
    }
    let near = craft_pathops::try_boolean(
        &PathData::new(near_a),
        FillRule::NonZero,
        &PathData::new(near_b),
        FillRule::NonZero,
        BoolOp::Union,
        craft_pathops::DEFAULT_PRECISION,
    )
    .map_err(|_| TooComplex)?;
    if near.is_empty() {
        return Err(TooComplex);
    }
    Ok(PathData::new(near.subpaths.into_iter().chain(far_a).chain(far_b).collect()))
}

/// The union of the Bézier bounding boxes of subpaths with segments. Returns `None` if every
/// subpath has no segments.
pub(super) fn bounds(subpaths: &[SubPath]) -> Option<Rect> {
    subpaths
        .iter()
        .filter(|sp| sp.segment_count() > 0)
        .map(|sp| PathData::new(vec![sp.clone()]).to_bezpath())
        .map(|bp| bp.bounding_box())
        .reduce(|r, b| r.union(b))
}

/// `f` of each of `items`, in order, spread over the available threads where there are threads.
fn each<T: Sync, U: Send>(items: &[T], f: impl Fn(&T) -> Result<U, TooComplex> + Sync) -> Result<Vec<U>, TooComplex> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let threads = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
        if threads > 1 && items.len() > 1 {
            let f = &f;
            let per = items.len().div_ceil(threads);
            return std::thread::scope(|s| {
                // A run whose thread does not start is done on this thread.
                let runs: Vec<_> = items
                    .chunks(per)
                    .map(|run| (run, std::thread::Builder::new().spawn_scoped(s, move || run.iter().map(f).collect::<Result<Vec<U>, _>>()).ok()))
                    .collect();
                // Join every started thread even when an earlier run failed.
                let results: Vec<_> = runs
                    .into_iter()
                    .map(|(run, thread)| match thread {
                        Some(t) => t.join().map_err(|_| TooComplex)?,
                        None => run.iter().map(f).collect(),
                    })
                    .collect();
                Ok(results.into_iter().collect::<Result<Vec<_>, _>>()?.into_iter().flatten().collect())
            });
        }
    }
    items.iter().map(f).collect()
}
