//! Stroke geometry shared by the canvas, the PDF/SVG exporters and Outline Stroke, so every
//! consumer paints the same shapes:
//!
//! - [`stroke_pieces`]: the centre line (trimmed under the arrowheads) and the arrowheads as
//!   filled outlines (hollow kinds are rings), placed by [`ArrowAlign`](vectorcraft_doc::ArrowAlign);
//! - [`dash`]: the dash pattern, exact or fitted to corners and path ends; zero-length dashes
//!   become [`Dot`]s that a round or projecting cap turns into discs or squares ([`dot_outline`]);
//! - [`expand`]: constant-width strokes, whose parts add up where they overlap;
//! - [`width_outline`]: variable-width (profile) strokes, with the stroke's joins at corners;
//! - [`line_outline`]: the line part of a stroke as one filled outline (profile, dashes, dots,
//!   caps and joins);
//! - [`for_writer`] and [`outline_region`]: strokes for the SVG/PDF writers and Outline Stroke;
//! - [`gradient_slices`] and [`gradient_meshes`]: gradients laid along or across a stroke.

mod dash;
mod expand;
mod gradient;
mod outline;
mod width;

pub(crate) use craft_geom::bez::{kink, segments, subpaths, tangent, unit};
use kurbo::{BezPath, ParamCurve, ParamCurveArclen, ParamCurveNearest, PathEl, PathSeg, Rect, Shape};
use vectorcraft_doc::arrow;
use vectorcraft_doc::{LineCap, LineJoin, StrokeAlign, StrokeLayer};

pub(crate) use arrow::push_seg;
pub use arrow::{Arrow, StrokePieces, cap_extent, stroke_pieces};
pub use dash::{Dashed, Dot, dash, dash_kept, dot_outline};
pub use expand::expand;
pub use gradient::{Slice, WrittenSlices, gradient_meshes, gradient_slices, written_slices};
pub use outline::{OUTLINE_TOL, TooComplex, Written, WrittenShape, contour_region, for_writer, is_plain, outline_region, try_outline_region};
pub use width::width_outline;

/// Arc-length accuracy for dashing and trimming (document points).
const ARCLEN_ACCURACY: f64 = 1e-6;

/// Does `bp` end with a `ClosePath`?
pub fn is_closed(bp: &BezPath) -> bool {
    bp.elements().last().is_some_and(|e| matches!(e, PathEl::ClosePath))
}

/// The width actually stroked: inside/outside strokes of closed paths are drawn twice as wide
/// and clipped to one side; open paths always stroke centred.
pub fn aligned_width(st: &StrokeLayer, closed: bool) -> f64 {
    match st.align {
        StrokeAlign::Inside | StrokeAlign::Outside if closed => st.width * 2.0,
        _ => st.width,
    }
}

/// The stroke style (cap, join, miter limit) of `st` at `width`, without dashes.
pub fn style(st: &StrokeLayer, width: f64) -> kurbo::Stroke {
    kurbo::Stroke::new(width)
        .with_join(match st.join {
            LineJoin::Miter => kurbo::Join::Miter,
            LineJoin::Round => kurbo::Join::Round,
            LineJoin::Bevel => kurbo::Join::Bevel,
        })
        .with_caps(match st.cap {
            LineCap::Butt => kurbo::Cap::Butt,
            LineCap::Round => kurbo::Cap::Round,
            LineCap::Square => kurbo::Cap::Square,
        })
        .with_miter_limit(st.miter_limit)
}

/// The filled outline of the line part of `st` along `line` (usually [`StrokePieces::line`]) at
/// `width` (see [`aligned_width`]), flattened/fitted to `tol`: the dash pattern with its dots and
/// the width profile (each dash and dot as wide as the profile where it sits along the path), with
/// the stroke's caps and joins. Fill it with the non-zero rule. Arrowheads are not included.
pub fn line_outline(line: &BezPath, st: &StrokeLayer, width: f64, tol: f64) -> BezPath {
    outline_by(expand, line, st, width, tol)
}

/// What outlines a constant-width stroke: the path, the stroke's style and the tolerance.
type Stroker = fn(&BezPath, &kurbo::Stroke, f64) -> BezPath;

/// [`line_outline`], with `stroker` outlining the parts of one width.
fn outline_by(stroker: Stroker, line: &BezPath, st: &StrokeLayer, width: f64, tol: f64) -> BezPath {
    // A zero-reach profile would only trace coincident edges, even at the display width floor.
    if line.elements().is_empty() || width <= 0.0 || !width.is_finite() || st.profile_max() == 0.0 {
        return BezPath::new();
    }
    let tol = tol.max(1e-4);
    let dashed = st.dash.as_ref().and_then(|d| dash(line, d));
    match (st.profile.as_ref(), dashed) {
        (Some(profile), None) => width_outline(line, width, profile, st, tol),
        (Some(profile), Some(d)) => {
            let mut out = width::outline_spans(&d.path, &d.spans, width, profile, st, tol);
            for dot in &d.dots {
                // The dot spans the profile's left and right widths there.
                let (l, r) = profile.at(dot.t);
                let (l, r) = (l.max(0.0), r.max(0.0));
                let at = dot.at + width::left(dot.dir) * (width * (l - r) / 4.0);
                out.extend(dot_outline(&[Dot { at, ..*dot }], width * (l + r) / 2.0, st.cap, tol).iter());
            }
            out
        }
        (None, Some(d)) => dashed_outline(stroker, &d, st, width, tol),
        (None, None) => {
            let mut out = stroker(line, &style(st, width), tol);
            out.extend(dot_outline(&point_dots(line), width, st.cap, tol).iter());
            out
        }
    }
}

/// [`line_outline`] of a stroke without a width profile as pieces whose union is the whole outline.
/// After dashing, cut runs once they have at least `per` segments and reach the stroke width,
/// or have at least [`MAX_RUN_SEGMENTS`] segments and reach [`MIN_SPLIT_WIDTH`]. Merge a short
/// tail if it has fewer than `per` segments, is shorter than [`MIN_SPLIT_WIDTH`], or is shorter
/// than the stroke width and fits in the previous run within the segment cap.
/// Skip stationary segments and include the preceding segment for the join at each cut.
/// Cuts use butt caps. Open subpath ends keep the stroke's caps. Uncut subpaths share batches
/// with dots (see [`dot_outline`]). The subpaths of strokes thinner than [`MIN_SPLIT_WIDTH`]
/// stay uncut.
/// Returns `None` for strokes with a width profile, whose widths are measured along the whole line.
pub(crate) fn line_outline_pieces(line: &BezPath, st: &StrokeLayer, width: f64, tol: f64, per: usize) -> Option<Vec<BezPath>> {
    if st.profile.is_some() {
        return None;
    }
    if line.elements().is_empty() || width <= 0.0 || !width.is_finite() {
        return Some(vec![]);
    }
    let (tol, per) = (tol.max(1e-4), per.max(1));
    let arclen_accuracy = (width * 1e-2).max(1e-3);
    let style = style(st, width);
    let (path, dots) = match st.dash.as_ref().and_then(|d| dash(line, d)) {
        Some(d) => (d.path, d.dots),
        None => (line.clone(), point_dots(line)),
    };
    let els = path.elements();
    let mut out = vec![];
    // Batch whole subpath outlines so one cleanup call can handle many small subpaths.
    let mut batch = BezPath::new();
    let mut add = |out: &mut Vec<BezPath>, outline: BezPath| {
        batch.extend(outline.iter());
        if batch.elements().len() >= BATCH_ELEMENTS {
            out.push(std::mem::take(&mut batch));
        }
    };
    for (r, closed) in subpaths(&path) {
        let Some(sub) = els.get(r) else { continue };
        if width < MIN_SPLIT_WIDTH {
            add(&mut out, expand(&BezPath::from_vec(sub.to_vec()), &style, tol));
            continue;
        }
        // Segments that never leave their start draw nothing and have no direction: a cut next to
        // one would lose the join or the cap there.
        let segs: Vec<PathSeg> = kurbo::segments(sub.iter().copied()).filter(|s| !still(s)).collect();
        let n = segs.len();
        let mut cuts = vec![0];
        let (mut count, mut run) = (0, 0.0);
        for (i, s) in segs.iter().enumerate() {
            count += 1;
            run += s.arclen(arclen_accuracy);
            let full = (count >= per && run >= width) || (count >= MAX_RUN_SEGMENTS && run >= MIN_SPLIT_WIDTH);
            if full && i + 1 < n {
                cuts.push(i + 1);
                (count, run) = (0, 0.0);
            }
        }
        if let [.., previous, _] = cuts.as_slice()
            && (run < MIN_SPLIT_WIDTH || count < per || (run < width && n - *previous <= MAX_RUN_SEGMENTS))
        {
            cuts.pop();
        }
        cuts.push(n);
        if cuts.len() <= 2 {
            add(&mut out, expand(&BezPath::from_vec(sub.to_vec()), &style, tol));
            continue;
        }
        for w in cuts.windows(2) {
            let [start, end] = [w[0], w[1]];
            // The segment before the piece, for the join at its start: the closing segment for the
            // first piece of a closed subpath, none at the start of an open one.
            let before = match start {
                0 if closed => segs.last(),
                0 => None,
                _ => segs.get(start - 1),
            };
            let mut piece = BezPath::new();
            let Some(first) = before.or(segs.get(start)) else { continue };
            piece.move_to(first.start());
            for s in before.into_iter().chain(segs.get(start..end).unwrap_or_default()) {
                push_seg(&mut piece, s);
            }
            let mut cut = style.clone();
            if closed || start > 0 {
                cut.start_cap = kurbo::Cap::Butt;
            }
            if closed || end < n {
                cut.end_cap = kurbo::Cap::Butt;
            }
            out.push(expand(&piece, &cut, tol));
        }
    }
    for d in &dots {
        add(&mut out, dot_outline(std::slice::from_ref(d), width, st.cap, tol));
    }
    out.push(batch);
    out.retain(|o| !o.elements().is_empty());
    Some(out)
}

/// Minimum stroke width for cutting into runs. Short pieces of thinner strokes can have a mean
/// width below [`craft_pathops::DEFAULT_PRECISION`] and be discarded as slivers during cleanup.
const MIN_SPLIT_WIDTH: f64 = 5.0 * craft_pathops::DEFAULT_PRECISION;

/// Segment count that triggers a cut once the run is long enough to survive cleanup.
const MAX_RUN_SEGMENTS: usize = 64;

/// Element count at which [`line_outline_pieces`] flushes a batch of whole subpath outlines and dots.
const BATCH_ELEMENTS: usize = 1024;

/// Does segment `s` stay at its start point, control points included?
fn still(s: &PathSeg) -> bool {
    match s {
        PathSeg::Line(l) => l.p1 == l.p0,
        PathSeg::Quad(q) => q.p1 == q.p0 && q.p2 == q.p0,
        PathSeg::Cubic(c) => c.p1 == c.p0 && c.p2 == c.p0 && c.p3 == c.p0,
    }
}

/// The variable-width outline near `near`, with its profile positions measured on the whole
/// undashed line. Returns `None` when no segment is omitted or the stroke is dashed.
pub fn line_outline_profile_near(line: &BezPath, st: &StrokeLayer, width: f64, tol: f64, near: Rect) -> Option<BezPath> {
    if st.dash.is_some() || line.elements().is_empty() || width <= 0.0 || !width.is_finite() {
        return None;
    }
    width::width_outline_near(line, width, st.profile.as_ref()?, st, tol, near)
}

/// [`line_outline`] of a dashed line without a width profile, made of only the dashes and dots on
/// the segments of `line` that `keep` accepts ([`dash_kept`]). `None` when `st` has no dash
/// pattern or has a width profile, or when its pattern draws the line solid.
pub fn dashed_line_outline_kept(line: &BezPath, st: &StrokeLayer, width: f64, tol: f64, keep: &dyn Fn(&PathSeg) -> bool) -> Option<BezPath> {
    if st.profile.is_some() {
        return None;
    }
    let d = dash_kept(line, st.dash.as_ref()?, keep)?;
    if width <= 0.0 || !width.is_finite() {
        return Some(BezPath::new());
    }
    Some(dashed_outline(expand, &d, st, width, tol.max(1e-4)))
}

/// The filled outline of the dashes and dots `d` of a stroke `st` without a width profile, at
/// `width` and flattened/fitted to `tol`, the dashes outlined by `stroker`.
fn dashed_outline(stroker: Stroker, d: &Dashed, st: &StrokeLayer, width: f64, tol: f64) -> BezPath {
    let mut out = stroker(&d.path, &style(st, width), tol);
    out.extend(dot_outline(&d.dots, width, st.cap, tol).iter());
    out
}

/// kurbo offsets a closed subpath to both sides, as two contours. Once half the weight is more
/// than the shape can hold (its inradius), the inner one has crossed the middle and comes out
/// the far side: wound against the outer contour it would cut a hole where the pen in fact
/// overlaps itself (#1396). Such a contour is left out, so the stroke paints solid.
pub(super) fn plain_outline(line: &BezPath, style: &kurbo::Stroke, tol: f64) -> BezPath {
    let stroke = |els: &[PathEl]| kurbo::stroke(els.iter().copied(), style, &kurbo::StrokeOpts::default(), tol);
    let els = line.elements();
    // Only a stroke at least as wide as a closed subpath's bounds can cross over: everything
    // else takes the one call it always did.
    let may_cross = |sub: &[PathEl]| {
        let b = BezPath::from_vec(sub.to_vec()).bounding_box();
        style.width >= b.width().min(b.height())
    };
    let subs = subpaths(line);
    if !subs.iter().any(|(r, closed)| *closed && els.get(r.clone()).is_some_and(may_cross)) {
        return stroke(els);
    }
    let reach = style.width / 2.0 - 2.0 * tol;
    let mut out = BezPath::new();
    for (r, closed) in subs {
        let Some(sub) = els.get(r) else { continue };
        let outline = stroke(sub);
        if !(closed && may_cross(sub)) {
            out.extend(outline.iter());
            continue;
        }
        let sub = BezPath::from_vec(sub.to_vec());
        for (c, _) in subpaths(&outline) {
            let Some(contour) = outline.elements().get(c) else { continue };
            if reaches_edge(contour, &sub, reach) {
                out.extend(contour.iter().copied());
            }
        }
    }
    out
}

/// Whether some point of `contour` lies at least `reach` from `path`: an offset contour that
/// never does is nowhere the edge of the stroke.
fn reaches_edge(contour: &[PathEl], path: &BezPath, reach: f64) -> bool {
    let far = |p: kurbo::Point| path.segments().all(|s| s.nearest(p, 1e-6).distance_sq >= reach * reach);
    kurbo::segments(contour.iter().copied()).any(|s| far(s.eval(0.0)) || far(s.eval(0.5)))
}

/// The subpaths of `line` that never leave their first point (`m` then `L` to the same point, as
/// `.ai` files write dots, #1613), as dots: kurbo strokes nothing for them, where PDF and SVG
/// viewers paint the cap. They lie along the x axis, which a projecting cap's square follows
/// (SVG 2, "Path data": zero-length path segments).
fn point_dots(line: &BezPath) -> Vec<Dot> {
    let els = line.elements();
    subpaths(line)
        .into_iter()
        .filter_map(|(r, _)| {
            let sub = els.get(r)?;
            let at = sub.first()?.end_point()?;
            let still = sub.iter().all(|e| match e {
                PathEl::MoveTo(p) | PathEl::LineTo(p) => *p == at,
                PathEl::QuadTo(a, b) => *a == at && *b == at,
                PathEl::CurveTo(a, b, c) => *a == at && *b == at && *c == at,
                PathEl::ClosePath => true,
            });
            still.then_some(Dot { at, dir: kurbo::Vec2::new(1.0, 0.0), t: 0.0 })
        })
        .collect()
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_arrows;
#[cfg(test)]
mod tests_fit;
#[cfg(test)]
mod tests_gradient;
#[cfg(test)]
mod tests_reach;
#[cfg(test)]
mod tests_union;
