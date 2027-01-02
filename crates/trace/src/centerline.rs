//! Create Strokes: the parts of a colour layer no wider than the Stroke width, traced as stroked
//! centre lines instead of filled outlines.
//!
//! 1. **Distance**: an exact Euclidean distance transform in each blob crop gives each pixel
//!    its distance to the nearest pixel outside the blob.
//! 2. **Lines**: an 8-connected component whose widest point (twice its largest distance, less
//!    one) is within the stroke width is a line. A wider one keeps as its area every disc wider
//!    than the stroke width that fits in it; each piece outside those discs that reaches out of
//!    them at least one and a half times its own width (and 3 px) is a thin feature of it, and a
//!    line, whose end at the area goes to the cut, its cap reaching into the area.
//! 3. **Skeleton**: Guo–Hall thins the crop to one pixel, preserving diagonal ends, then
//!    staircase corners that don't connect anything are dropped.
//! 4. **Graph**: runs of skeleton pixels between ends and junctions (touching junction pixels
//!    placed at their deepest pixel) become polylines; rings become closed ones. Spurs are
//!    measured beyond each junction's maximal disc. Overlapping or split-crossing junctions
//!    merge, and runs join through nodes left with two ends.
//! 5. **Ink**: the skeleton is right to a pixel only, so each of its points is moved to the middle
//!    of the line's ink, read from the image: across the line (along the pixel column or row most
//!    nearly square to it) each pixel is as much ink as its colour is the line's rather than the
//!    paper's, and the ink's centroid is the line's middle there and its sum the line's width (an
//!    anti-aliased or blurred line says both to a fraction of a pixel). The stroke width is the
//!    median of those widths, and each end is put where the ink ends, less the half width a round
//!    cap adds. With Variable Width, a run whose width changes along it keeps its widths instead
//!    ([`profile`]).
//! 6. **Curves**: each polyline is fitted as outlines are ([`fit::fit_piece`]): a straight line
//!    is two anchors, corners stay corners, the rest is as few curves as Paths allows.

mod distance;
mod graph;
#[cfg(test)]
mod mask_tests;
mod outline;
mod profile;
mod source;
mod thin;

use craft_geom::{PathData, Point};

use crate::Raster;
use crate::fit;
use crate::logo::Style;

/// A fitted branch of a binary shape's medial skeleton, in mask-pixel coordinates.
#[derive(Clone, Debug)]
pub struct CenterlineBranch {
    pub path: PathData,
    /// Mean diameter along the recovered branch, in pixels.
    pub width: f64,
    /// Normalized arc positions and diameter factors relative to `width` (empty for closed rings).
    pub widths: Vec<(f64, f64)>,
    /// Normalized arc positions with the factors of the left and the right side, once
    /// [`follow_outline`] has measured them. Empty until then and for closed rings.
    /// After a split, [`follow_outline`] measures each piece again.
    pub sides: Vec<(f64, f64, f64)>,
    /// Effective projecting-square caps. A disagreement requires two classified free ends.
    pub square_ends: [bool; 2],
    /// A source-supported sharp turn was pinned in the fit.
    pub sharp_corner: bool,
    /// Ends placed one local radius inside a source face found by probing the mask.
    faced: [bool; 2],
    /// Ends carried on to the outline, whose profile closes there.
    open_ends: [bool; 2],
    /// Anchor index and fitted arc fraction at a validated straight, constant-width seam.
    seam: Option<(usize, f64)>,
}

impl CenterlineBranch {
    /// Move each end recovered at a source face so that a stroke of the one mean `width` ends at
    /// that face. A projecting cap reaches half the stroke's width past the path, and the path
    /// was placed for the diameter recovered at the end. For a stroke that keeps `widths`, leave
    /// the path as it is.
    pub fn seat_ends_for_uniform_width(&mut self) {
        let Some(sub) = self.path.subpaths.first_mut().filter(|sub| !sub.closed) else { return };
        let factors = [self.widths.first(), self.widths.last()];
        for (end, factor) in factors.into_iter().enumerate() {
            if let Some(&(_, factor)) = factor
                && self.faced[end]
            {
                move_end(sub, end == 1, (factor - 1.0) * self.width * 0.5);
            }
        }
    }

    /// Divide a mixed-cap branch at its validated seam. Both pieces keep the base diameter.
    /// The width profile is split through a plateau with equal knots on either side. The zero
    /// Hermite slopes at those knots and the seam are invariant under either affine remap.
    /// Both pieces have empty `sides` until measured again with [`follow_outline`].
    pub fn split_mixed(mut self, mut cancelled: impl FnMut() -> bool) -> Result<Option<[Self; 2]>, crate::TraceError> {
        let Some((index, t)) = self.seam.take() else { return Ok(None) };
        if cancelled() {
            return Err(crate::TraceError::Cancelled);
        }
        let Some(sub) = self.path.subpaths.first_mut() else { return Ok(None) };
        let Some(seam_anchor) = sub.anchors.get(index).copied() else { return Ok(None) };
        let mut tail = sub.anchors.drain(index..).collect::<Vec<_>>();
        sub.anchors.push(seam_anchor);
        if let Some(anchor) = sub.anchors.last_mut() {
            anchor.h_out = anchor.p;
        }
        if let Some(anchor) = tail.first_mut() {
            anchor.h_in = anchor.p;
        }

        let knot = self.widths.partition_point(|&(u, _)| u < t);
        let mut right_widths = self.widths.split_off(knot);
        let Some(&(u, f)) = right_widths.first() else { return Ok(None) };
        let plateau = self.widths.last().zip(right_widths.get(1)).is_some_and(|(a, b)| a.1 == f && b.1 == f);
        if !plateau || u != t || t <= 0.0 || t >= 1.0 {
            return Ok(None);
        }
        self.widths.push((t, f));
        for (i, (u, _)) in self.widths.iter_mut().enumerate() {
            if i.is_multiple_of(64) && cancelled() {
                return Err(crate::TraceError::Cancelled);
            }
            *u /= t;
        }
        for (i, (u, _)) in right_widths.iter_mut().enumerate() {
            if i.is_multiple_of(64) && cancelled() {
                return Err(crate::TraceError::Cancelled);
            }
            *u = (*u - t) / (1.0 - t);
        }
        let [a, b] = self.square_ends;
        self.square_ends = [a; 2];
        let [left_faced, right_faced] = self.faced;
        self.faced = [left_faced, false];
        self.sides.clear();
        let right = Self {
            path: PathData::single(craft_geom::SubPath::new(tail, false)),
            width: self.width,
            widths: right_widths,
            sides: vec![],
            square_ends: [b; 2],
            sharp_corner: self.sharp_corner,
            faced: [false, right_faced],
            open_ends: [false; 2],
            seam: None,
        };
        Ok(Some([self, right]))
    }
}

/// Lengthen an open subpath past its first (or `last`) anchor along its end segment, or shorten
/// it when `by` is negative. The end segment of a recovered end is a straight line. Shortening
/// stops where the path leaves that line, which keeps the end's direction and every corner.
fn move_end(sub: &mut craft_geom::SubPath, last: bool, by: f64) {
    use kurbo::{ParamCurve, ParamCurveArclen};

    let n = sub.anchors.len();
    if n < 2 || !sub.segment_is_line(if last { n - 2 } else { 0 }) {
        return;
    }
    let (tip, from) = if last { (sub.anchors[n - 1].p, sub.anchors[n - 2].p) } else { (sub.anchors[0].p, sub.anchors[1].p) };
    let length = tip.distance(from);
    if length <= 1e-6 {
        return;
    }
    let outward = (tip - from) / length;
    if by >= 0.0 {
        sub.anchors[if last { n - 1 } else { 0 }] = craft_geom::Anchor::corner(tip + outward * by);
        return;
    }
    // Curve fitting may leave the axis of a straight run by about a pixel.
    let on_axis = |curve: kurbo::CubicBez| [curve.p1, curve.p2, curve.p3, curve.p0].iter().all(|&p| (p - tip).cross(outward).abs() <= 1.5);
    let mut excess = -by;
    while sub.anchors.len() >= 2 {
        let n = sub.anchors.len();
        let (end, next, segment) = if last { (n - 1, n - 2, n - 2) } else { (0, 1, 0) };
        let curve = sub.segment(segment);
        let line = sub.segment_is_line(segment);
        let length = if line { curve.p0.distance(curve.p3) } else { curve.arclen(1e-4) };
        if excess >= length - 1e-6 && (n == 2 || !on_axis(sub.segment(if last { n - 3 } else { 1 }))) {
            excess = (length - 1.0).max(length * 0.5);
        }
        if excess >= length - 1e-6 {
            sub.anchors.drain(if last { end..n } else { 0..1 });
            let n = sub.anchors.len();
            let anchor = &mut sub.anchors[if last { n - 1 } else { 0 }];
            let p = anchor.p;
            if last {
                anchor.h_out = p;
            } else {
                anchor.h_in = p;
            }
            excess -= length;
            continue;
        }
        if line {
            let t = excess / length;
            let p = if last { curve.p3.lerp(curve.p0, t) } else { curve.p0.lerp(curve.p3, t) };
            sub.anchors[end] = craft_geom::Anchor::corner(p);
        } else if last {
            let cut = curve.subsegment(0.0..curve.inv_arclen(length - excess, 1e-4));
            sub.anchors[next].h_out = cut.p1;
            sub.anchors[end] = craft_geom::Anchor { h_in: cut.p2, ..craft_geom::Anchor::corner(cut.p3) };
        } else {
            let cut = curve.subsegment(curve.inv_arclen(excess, 1e-4)..1.0);
            sub.anchors[next].h_in = cut.p2;
            sub.anchors[end] = craft_geom::Anchor { h_out: cut.p1, ..craft_geom::Anchor::corner(cut.p0) };
        }
        return;
    }
}

/// Fit the medial skeleton of a binary mask. The caller chooses the pixel size in document
/// units. `tolerance` and `minimum_branch_length` are in pixels. Closed skeleton rings retain
/// their topology. Short terminal branches are pruned shortest first, rejoining runs as side
/// branches are removed. Only runs at original line ends are eligible.
pub fn mask_centerlines(
    mask: &[bool],
    width: usize,
    height: usize,
    tolerance: f64,
    minimum_branch_length: f64,
) -> Result<Vec<CenterlineBranch>, crate::TraceError> {
    mask_centerlines_watched(mask, width, height, tolerance, minimum_branch_length, || false)
}

/// Extract centerlines with cooperative cancellation between stages, thinning rounds and branches.
pub fn mask_centerlines_watched(
    mask: &[bool],
    width: usize,
    height: usize,
    tolerance: f64,
    minimum_branch_length: f64,
    cancel_requested: impl FnMut() -> bool,
) -> Result<Vec<CenterlineBranch>, crate::TraceError> {
    extract(mask, width, height, tolerance, minimum_branch_length, false, cancel_requested)
}

/// [`mask_centerlines_watched`] for strokes of varying width: the lines are smooth enough for
/// [`follow_outline`] to measure across them, and a free end with no recovered
/// cap runs on to the outline.
pub fn mask_outline_centerlines_watched(
    mask: &[bool],
    width: usize,
    height: usize,
    tolerance: f64,
    minimum_branch_length: f64,
    cancel_requested: impl FnMut() -> bool,
) -> Result<Vec<CenterlineBranch>, crate::TraceError> {
    extract(mask, width, height, tolerance, minimum_branch_length, true, cancel_requested)
}

/// Measure the `sides` of every branch of one shape: how far the shape in `mask`, the mask the
/// branches came from, reaches on each side of a path. Closed rings stay as they are. The
/// branches share one budget of probes.
pub fn follow_outline(
    lines: &mut [CenterlineBranch],
    mask: &[bool],
    width: usize,
    mut cancel_requested: impl FnMut() -> bool,
) -> Result<(), crate::TraceError> {
    if width == 0 || !mask.len().is_multiple_of(width) {
        return Err(crate::TraceError::Decode("invalid centerline mask".into()));
    }
    let mut cancellation_seen = false;
    let mut cancelled = || {
        cancellation_seen = cancellation_seen || cancel_requested();
        cancellation_seen
    };
    let mut ink = source::Ink::for_outline(mask, width, &mut cancelled);
    lines.iter_mut().try_for_each(|line| outline::follow(&mut ink, line))
}

/// The most junctions and line ends the skeleton of a mask may have, counted together.
const MAX_MASK_NODES: usize = 512;
/// The most branches the skeleton of a mask may have.
const MAX_MASK_BRANCHES: usize = 1024;
/// The most anchors the fitted centerlines of a mask may have together.
const MAX_MASK_ANCHORS: usize = 200_000;

/// `count` anchors and `more`, refused past [`MAX_MASK_ANCHORS`].
fn with_anchors(count: usize, more: usize) -> Result<usize, crate::TraceError> {
    count.checked_add(more).filter(|&n| n <= MAX_MASK_ANCHORS).ok_or(crate::TraceError::TooManyCenterlineAnchors { max: MAX_MASK_ANCHORS })
}

fn extract(
    mask: &[bool],
    width: usize,
    height: usize,
    tolerance: f64,
    minimum_branch_length: f64,
    to_outline: bool,
    mut cancel_requested: impl FnMut() -> bool,
) -> Result<Vec<CenterlineBranch>, crate::TraceError> {
    // The watched passes can stop on cancellation or an internal error. Preserve a cancellation
    // they observed so the next poll can distinguish those outcomes.
    let mut cancellation_seen = false;
    let mut cancelled = || {
        cancellation_seen = cancellation_seen || cancel_requested();
        cancellation_seen
    };
    let invalid = || crate::TraceError::Decode("invalid centerline mask or fitting parameters".into());
    let n = width.checked_mul(height).filter(|&n| n > 0 && n <= 4_000_000 && n == mask.len()).ok_or_else(invalid)?;
    if !tolerance.is_finite() || tolerance <= 0.0 || !minimum_branch_length.is_finite() || minimum_branch_length < 0.0 {
        return Err(invalid());
    }
    if !mask.iter().any(|&on| on) {
        return Ok(vec![]);
    }
    let complex = || crate::TraceError::CenterlineTooComplex;
    let mut grid = Grid::from_mask(mask, width, height).ok_or_else(complex)?;
    if grid.on.len() > n.saturating_mul(4).max(16) {
        return Err(complex());
    }
    if cancelled() {
        return Err(crate::TraceError::Cancelled);
    }
    let distances = distance::squared_watched(&grid.on, grid.w, grid.h, &mut cancelled);
    if cancelled() {
        return Err(crate::TraceError::Cancelled);
    }
    let distances = distances.ok_or_else(complex)?;
    if !thin::thin_watched(&mut grid, &mut cancelled) {
        return Err(crate::TraceError::Cancelled);
    }
    if grid.on.iter().enumerate().any(|(i, &on)| on && grid.degree(i) == 0) {
        return Err(crate::TraceError::Decode("a component is too small to have a centerline".into()));
    }
    let mut limits = graph::Limits::new(MAX_MASK_NODES, MAX_MASK_BRANCHES);
    let graph = graph::build_watched(&grid, &distances, &mut limits, &mut cancelled);
    if cancelled() {
        return Err(crate::TraceError::Cancelled);
    }
    let mut graph = graph.ok_or_else(|| match limits.exceeded {
        Some(graph::Exceeded::Nodes) => crate::TraceError::TooManyJunctions { max: MAX_MASK_NODES },
        Some(graph::Exceeded::Branches) => crate::TraceError::TooManyBranches { max: MAX_MASK_BRANCHES },
        None => complex(),
    })?;
    let simplified = graph.simplify_watched(width.max(height) as f64, &mut cancelled);
    if cancelled() {
        return Err(crate::TraceError::Cancelled);
    }
    simplified.ok_or_else(complex)?;
    let components = branch_component_count(&graph).ok_or_else(complex)?;
    // An endpoint exposed by cleanup of raster corner spurs can be a real terminal.
    // A former attachment exposed by the caller's length filter is not terminal evidence.
    let terminal_degrees = graph.degrees().ok_or_else(complex)?;
    let pruned = graph.drop_short_terminals(minimum_branch_length, &mut cancelled);
    if cancelled() {
        return Err(crate::TraceError::Cancelled);
    }
    pruned.ok_or_else(complex)?;
    // Removing a terminal branch cannot split a component, and joining runs preserves connectivity.
    if branch_component_count(&graph).ok_or_else(complex)? < components {
        return Err(crate::TraceError::Decode("every branch of a component is shorter than the minimum branch length; lower it".into()));
    }
    // A stroke measured to the outline makes up for where its line strays, so a smooth curve is
    // kept there where a stroke of the disc diameters needs the skeleton's own points.
    let max_dev = if to_outline { 2.0 * tolerance } else { tolerance };
    let style = Style { tol: tolerance, max_dev: max_dev.max(0.5), snap: false, restore: None, ..Style::default() };
    let tight_style = Style { max_dev: tolerance.max(0.5), ..style };
    let mut result = vec![];
    let mut anchors = 0usize;
    let mut ink = source::Ink::new(mask, width, &mut cancelled);
    for branch in graph.branches {
        ink.checkpoint()?;
        let free = branch.ends.map(|end| end.is_some_and(|i| terminal_degrees[i] == 1));
        let mut width = 0.0;
        for (i, &d) in branch.d.iter().enumerate() {
            if i.is_multiple_of(256) {
                ink.checkpoint()?;
            }
            width += (2.0 * d - 1.0).max(1.0);
        }
        width /= branch.d.len().max(1) as f64;
        let mut geometry = source::recover(&mut ink, &branch, free, width, to_outline)?;
        let line = if to_outline && !branch.closed {
            outline::fit(&mut ink, geometry, free, width, &style, &tight_style)?
        } else {
            source::fit(&mut ink, &mut geometry, branch.closed, width, &style)?
        };
        // A mixed branch that can split will duplicate just its seam anchor.
        anchors = with_anchors(anchors, line.path.anchor_count() + usize::from(line.seam.is_some()))?;
        result.push(line);
    }
    if cancelled() {
        return Err(crate::TraceError::Cancelled);
    }
    Ok(result)
}

/// Exact squared distances (in pixels²) from each pixel of a `w` × `h` grid to the nearest `seeds`
/// pixel, a very large value everywhere when there is none. `None` for a grid under 3 × 3 or over
/// [`crate::MAX_PIXELS`].
pub fn squared_distances(seeds: &[bool], w: usize, h: usize) -> Option<Vec<f32>> {
    distance::to_seeds(seeds, w, h)
}

/// Branches that share a node are in one component. A branch with no nodes is a component of its own.
fn branch_component_count(graph: &graph::Graph) -> Option<usize> {
    fn root(parent: &mut [usize], mut i: usize) -> Option<usize> {
        while *parent.get(i)? != i {
            let up = *parent.get(*parent.get(i)?)?;
            *parent.get_mut(i)? = up;
            i = up;
        }
        Some(i)
    }
    let mut parent: Vec<usize> = (0..graph.nodes.len()).collect();
    for branch in &graph.branches {
        if let [Some(a), Some(b)] = branch.ends {
            let (a, b) = (root(&mut parent, a)?, root(&mut parent, b)?);
            *parent.get_mut(a)? = b;
        }
    }
    let mut seen = vec![false; graph.nodes.len()];
    let mut count = 0;
    for branch in &graph.branches {
        if let Some(&node) = branch.ends.iter().flatten().next() {
            let seen = seen.get_mut(root(&mut parent, node)?)?;
            if *seen {
                continue;
            }
            *seen = true;
        }
        count += 1;
    }
    Some(count)
}

/// One line of a colour layer: its centre lines and the width to stroke them with.
pub(crate) struct Line {
    pub path: PathData,
    /// Stroke width in pixels (the widest, with `widths`).
    pub width: f64,
    /// Variable Width: how the width changes along `path`, one subpath, as (position 0..1, factor
    /// of `width`). Empty for a line of one width.
    pub widths: Vec<(f64, f64)>,
    pub pixels: usize,
    /// Its ends are cut square (the ink is as long beside the line's middle as along it), not round.
    pub square: bool,
}

/// The lines of colour `label` in `labels` (`w` × `h`, row-major) no wider than `max_width`
/// pixels, and which pixels they cover (to leave out of the filled areas).
/// `ink` is the colour of the layer's ink in `img` (its palette colour; in Black and White the
/// image's own black), which the lines' middles and widths are read against. With `vary`, a line
/// whose width changes along it keeps its widths ([`Line::widths`]), and each of its runs is a line.
#[allow(clippy::too_many_arguments)]
pub(crate) fn lines(
    labels: &[u16],
    label: u16,
    w: usize,
    h: usize,
    (max_width, vary): (f64, bool),
    img: &Raster,
    ink: [f64; 3],
    style: &Style,
) -> (Vec<bool>, Vec<Line>) {
    let mut out = vec![];
    let Some(n) = w.checked_mul(h).filter(|&n| n > 0 && n as u64 <= crate::MAX_PIXELS && n == labels.len()) else {
        return (vec![], out);
    };
    let mut thin = vec![false; n];
    if w == 0 || h == 0 || !max_width.is_finite() || max_width <= 0.0 || !ink.iter().all(|v| v.is_finite()) {
        return (thin, out);
    }
    let mask = |i: usize| labels.get(i) == Some(&label);
    let mut seen = vec![false; w * h];
    let mut stack = vec![];
    // Thin shapes nested in one another have overlapping boxes: the cells of all of them together
    // are bounded, so the work is too (a component past it stays as it is, not a line).
    let mut cells_left = n.saturating_mul(8).max(1 << 22);
    for start in 0..w * h {
        if !mask(start) || seen.get(start).copied().unwrap_or(false) {
            continue;
        }
        let mut comp = vec![];
        if let Some(v) = seen.get_mut(start) {
            *v = true;
        }
        stack.push(start);
        while let Some(i) = stack.pop() {
            comp.push(i);
            for j in neighbours(i, w, h) {
                if mask(j) && !seen.get(j).copied().unwrap_or(false) {
                    if let Some(v) = seen.get_mut(j) {
                        *v = true;
                    }
                    stack.push(j);
                }
            }
        }
        let Some(g) = Grid::from_component(&comp, w) else {
            continue;
        };
        let Some(left) = cells_left.checked_sub(g.w.saturating_mul(g.h)) else {
            break;
        };
        cells_left = left;
        let Some(dt) = distance::squared(&g.on, g.w, g.h) else {
            continue;
        };
        let widest = 2.0 * f64::from(dt.iter().copied().fold(0.0f32, f32::max)).sqrt() - 1.0;
        let found = if widest > max_width {
            // A wider shape keeps its wide part as an area; its thin features are lines.
            arm_lines(&g, &dt, w, (max_width, vary), img, ink, style, &mut cells_left)
        } else {
            trace_line(g, &dt, comp.len(), (max_width, vary), img, ink, style, None).map(|lines| (comp, lines)).into_iter().collect()
        };
        for (pixels, lines) in found {
            for &i in &pixels {
                if let Some(v) = thin.get_mut(i) {
                    *v = true;
                }
            }
            out.extend(lines);
        }
    }
    (thin, out)
}

/// The thin features of component `g` (wider than `max_width` somewhere; `dt` its distances), traced
/// as lines, each with its pixels (indices of the `w`-wide image). A feature that cannot be traced, or
/// past the work left in `cells_left`, stays part of the area.
#[allow(clippy::too_many_arguments)]
fn arm_lines(
    g: &Grid,
    dt: &[f32],
    w: usize,
    (max_width, vary): (f64, bool),
    img: &Raster,
    ink: [f64; 3],
    style: &Style,
    cells_left: &mut usize,
) -> Vec<(Vec<usize>, Vec<Line>)> {
    let mut out = vec![];
    for arm in arms(g, dt, w, max_width).unwrap_or_default() {
        let pixels: Vec<usize> = arm.iter().map(|&(i, _)| i).collect();
        let Some(ag) = Grid::from_component(&pixels, w) else {
            continue;
        };
        let Some(left) = cells_left.checked_sub(ag.w.saturating_mul(ag.h)) else {
            break;
        };
        *cells_left = left;
        let mut cut = vec![false; ag.on.len()];
        for &(i, at_cut) in &arm {
            if let Some(c) = ag.index(i, w).and_then(|k| cut.get_mut(k)) {
                *c = at_cut;
            }
        }
        let Some(adt) = distance::squared(&ag.on, ag.w, ag.h) else {
            continue;
        };
        if 2.0 * f64::from(adt.iter().copied().fold(0.0f32, f32::max)).sqrt() - 1.0 > max_width {
            continue;
        }
        if let Some(lines) = trace_line(ag, &adt, pixels.len(), (max_width, vary), img, ink, style, Some(&cut)) {
            out.push((pixels, lines));
        }
    }
    out
}

/// The thin features of component `g`, which is wider than `max_width` somewhere (`dt` its squared
/// distances to the paper): the pieces of it that lie outside every disc wider than `max_width`
/// that fits in it (the component opened by such a disc) and reach out of those discs at least one
/// and a half times their own width (and 3 px). The rest, with the slivers and corners the discs
/// leave, is the area. Each piece is a list of its pixels (indices of the `w`-wide image), each
/// marked when it touches the area (where the line is cut from it).
fn arms(g: &Grid, dt: &[f32], w: usize, max_width: f64) -> Option<Vec<Vec<(usize, bool)>>> {
    let r = (max_width + 1.0) / 2.0;
    let seeds: Vec<bool> = dt.iter().map(|&d| f64::from(d) > r * r).collect();
    let near = distance::to_seeds(&seeds, g.w, g.h)?;
    drop(seeds);
    // (Half a pixel more than the discs' radius, so pixels the discs cut through are area.)
    let cover = r + 0.5;
    let rest = |i: usize| g.on.get(i) == Some(&true) && near.get(i).is_some_and(|&d| f64::from(d) > cover * cover);
    let mut seen = vec![false; g.on.len()];
    let (mut out, mut stack) = (vec![], vec![]);
    for start in g.interior() {
        if !rest(start) || seen.get(start).copied().unwrap_or(true) {
            continue;
        }
        let mut piece = vec![];
        *seen.get_mut(start)? = true;
        stack.push(start);
        while let Some(i) = stack.pop() {
            let mut at_cut = false;
            for j in g.neighbours(i) {
                if !rest(j) {
                    at_cut = true;
                } else if !seen.get(j).copied().unwrap_or(true) {
                    *seen.get_mut(j)? = true;
                    stack.push(j);
                }
            }
            piece.push((i, at_cut));
        }
        let deepest = piece.iter().filter_map(|&(i, _)| dt.get(i)).copied().fold(0.0f32, f32::max);
        let width = (2.0 * f64::from(deepest).sqrt() - 1.0).max(1.0);
        let farthest = piece.iter().filter_map(|&(i, _)| near.get(i)).copied().fold(0.0f32, f32::max);
        if f64::from(farthest).sqrt() - cover < (1.5 * width).max(3.0) {
            continue;
        }
        let image = |i: usize| {
            let (x, y) = (usize::try_from(g.x0 + (i % g.w) as i64).ok()?, usize::try_from(g.y0 + (i / g.w) as i64).ok()?);
            y.checked_mul(w)?.checked_add(x)
        };
        out.push(piece.into_iter().map(|(i, at_cut)| Some((image(i)?, at_cut))).collect::<Option<Vec<_>>>()?);
    }
    Some(out)
}

/// The 8 neighbours of pixel `i` inside the `w` × `h` image.
fn neighbours(i: usize, w: usize, h: usize) -> impl Iterator<Item = usize> {
    let (x, y) = ((i % w) as i64, (i / w) as i64);
    const AROUND: [(i64, i64); 8] = [(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)];
    AROUND.into_iter().filter_map(move |(dx, dy)| {
        let (nx, ny) = (x + dx, y + dy);
        (nx >= 0 && ny >= 0 && nx < w as i64 && ny < h as i64).then(|| ny as usize * w + nx as usize)
    })
}

/// A valid crop is at most the raster limit plus a one-pixel paper border.
fn crop_size(w: usize, h: usize) -> Option<usize> {
    if w < 3 || h < 3 {
        return None;
    }
    let inner = (w - 2).checked_mul(h - 2)?;
    if inner as u64 > crate::MAX_PIXELS {
        return None;
    }
    w.checked_mul(h).filter(|&n| n <= isize::MAX as usize)
}

/// A grid around one line: its pixels with a one-pixel empty border.
struct Grid {
    on: Vec<bool>,
    w: usize,
    h: usize,
    /// Image position of grid pixel (0, 0).
    x0: i64,
    y0: i64,
}

impl Grid {
    fn from_component(comp: &[usize], image_width: usize) -> Option<Self> {
        if image_width == 0 {
            return None;
        }
        let xs = comp.iter().map(|&i| i % image_width);
        let ys = comp.iter().map(|&i| i / image_width);
        let (x0, x1, y0, y1) = (xs.clone().min()?, xs.max()?, ys.clone().min()?, ys.max()?);
        let (w, h) = (x1.checked_sub(x0)?.checked_add(3)?, y1.checked_sub(y0)?.checked_add(3)?);
        let n = crop_size(w, h)?;
        let mut g = Self { on: vec![false; n], w, h, x0: x0 as i64 - 1, y0: y0 as i64 - 1 };
        for &i in comp {
            *g.on.get_mut((i / image_width - y0 + 1) * w + i % image_width - x0 + 1)? = true;
        }
        Some(g)
    }
    fn from_mask(mask: &[bool], w: usize, h: usize) -> Option<Self> {
        if w.checked_mul(h)? != mask.len() {
            return None;
        }
        let comp: Vec<_> = mask.iter().enumerate().filter_map(|(i, &on)| on.then_some(i)).collect();
        Self::from_component(&comp, w)
    }
    /// The grid index of pixel `i` of the `image_width`-wide image, when the grid holds it.
    fn index(&self, i: usize, image_width: usize) -> Option<usize> {
        let (x, y) = (i64::try_from(i % image_width.max(1)).ok()? - self.x0, i64::try_from(i / image_width.max(1)).ok()? - self.y0);
        let (x, y) = (usize::try_from(x).ok()?, usize::try_from(y).ok()?);
        (x < self.w && y < self.h).then(|| y * self.w + x)
    }
    /// Whether a pixel `cut` marks (`cut` is laid out as the grid) has its center within `radius` of
    /// `p` (image coordinates).
    fn near_cut(&self, cut: &[bool], p: Point, radius: f64) -> bool {
        if !p.x.is_finite() || !p.y.is_finite() || !radius.is_finite() {
            return false;
        }
        let (cx, cy) = (p.x - self.x0 as f64 - 0.5, p.y - self.y0 as f64 - 0.5);
        let span = |c: f64, n: usize| ((c - radius).floor().max(0.0) as usize, ((c + radius).ceil().max(0.0) as usize).min(n.saturating_sub(1)));
        let ((x0, x1), (y0, y1)) = (span(cx, self.w), span(cy, self.h));
        (y0..=y1).any(|y| (x0..=x1).any(|x| (x as f64 - cx).hypot(y as f64 - cy) <= radius && cut.get(y * self.w + x).copied().unwrap_or(false)))
    }
    fn offsets(&self) -> [isize; 8] {
        let w = self.w as isize;
        [-w, -w + 1, 1, w + 1, w, w - 1, -1, -w - 1]
    }
    fn is_interior(&self, i: usize) -> bool {
        self.w > 0 && i < self.on.len() && !i.is_multiple_of(self.w) && i % self.w + 1 < self.w && i / self.w > 0 && i / self.w + 1 < self.h
    }
    /// N, NE, E, SE, S, SW, W, NW, with paper outside the interior.
    fn ring(&self, i: usize) -> [bool; 8] {
        if !self.is_interior(i) {
            return [false; 8];
        }
        self.offsets().map(|o| self.on.get(i.wrapping_add_signed(o)).copied().unwrap_or(false))
    }
    fn interior(&self) -> impl Iterator<Item = usize> + use<> {
        let (w, h) = (self.w, self.h);
        (1..h.saturating_sub(1)).flat_map(move |y| (1..w.saturating_sub(1)).map(move |x| y * w + x))
    }
    fn neighbours(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        self.offsets().into_iter().map(move |o| i.wrapping_add_signed(o)).filter(move |&j| self.is_interior(i) && self.on.get(j) == Some(&true))
    }
    fn degree(&self, i: usize) -> usize {
        self.neighbours(i).count()
    }
    /// The centre of pixel `i` in image coordinates.
    fn centre(&self, i: usize) -> Point {
        Point::new((self.x0 + (i % self.w) as i64) as f64 + 0.5, (self.y0 + (i / self.w) as i64) as f64 + 0.5)
    }
}

/// The center lines of one line component (pixel indices of the `w`-wide image). `cut`, for a thin
/// feature of a wider shape, marks (in `g`) its pixels that touch the shape's area: an end there is
/// not an end of the ink, and goes to the cut, its cap reaching into the area. The center lines are
/// one [`Line`], or with `vary`, when the width of any run changes along it, one for each run.
#[allow(clippy::too_many_arguments)]
fn trace_line(
    mut g: Grid,
    dist: &[f32],
    pixels: usize,
    (max_width, vary): (f64, bool),
    img: &Raster,
    ink: [f64; 3],
    style: &Style,
    cut: Option<&[bool]>,
) -> Option<Vec<Line>> {
    thin::thin(&mut g);
    let mut graph = graph::build(&g, dist)?;
    graph.simplify(max_width)?;
    let meet = graph.degrees()?;
    let mut runs = graph.branches;
    if runs.is_empty() {
        return None;
    }
    // The line's mean width: its pixels over its length (the skeleton stops about half a width
    // short of each end).
    let width = |runs: &[graph::Branch]| {
        let length: f64 = runs.iter().map(graph::Branch::length).sum();
        let px = pixels as f64;
        ((-length + (length * length + 4.0 * px).sqrt()) / 2.0).clamp(1.0, max_width.max(1.0))
    };
    let coarse = width(&runs);
    let ink = Ink { img, color: ink, reach: (max_width / 2.0).ceil().clamp(1.0, 64.0) as i64 + 2 };
    let shape = vary.then_some(Shape { g: &g, dist, most: max_width.max(1.0) });
    let Reading { mut widths, measured, steps, hard } = read_ink(&mut runs, &meet, &ink, shape.as_ref())?;
    // The stroke is as wide as the ink at the line's middle point (where no ink could be read, as
    // wide as its pixels make it).
    widths.sort_by(f64::total_cmp);
    let width = widths.get(widths.len() / 2).copied().unwrap_or(coarse).clamp(0.25, max_width.max(1.0));
    let profiles: Vec<Option<profile::Profile>> = runs
        .iter()
        .zip(measured.iter().zip(steps))
        .map(|(r, (measured, steps))| {
            let ends = [(0, r.pts.first(), r.d.first()), (1, r.pts.last(), r.d.last())].map(|(k, tip, d)| {
                let meets = r.ends[k].is_some_and(|e| meet.get(e).is_some_and(|&n| n > 1));
                let cut = tip.zip(cut).is_some_and(|(&tip, cut)| g.near_cut(cut, tip, width / 2.0 + 1.5));
                if meets || cut { profile::End::Joined(d.copied().unwrap_or(0.0)) } else { profile::End::Free }
            });
            vary.then(|| profile::Profile::read(&r.pts, (measured, &r.d), r.closed, ends, steps)).flatten()
        })
        .collect();
    let varies = profiles.iter().any(Option::is_some);
    // Each run's one width: the line's, or when a run varies, where the runs become lines of their
    // own, the run's.
    let even: Vec<f64> = measured
        .iter()
        .map(|measured| {
            let mut own: Vec<f64> = measured.iter().copied().flatten().filter(|_| varies).collect();
            own.sort_by(f64::total_cmp);
            own.get(own.len() / 2).map_or(width, |w| w.max(0.25))
        })
        .collect();
    // Where to read each profile for each point: a moved end is past, or short of, its old place.
    let mut along: Vec<Vec<f64>> =
        runs.iter().zip(&profiles).map(|(r, p)| p.as_ref().map_or_else(Vec::new, |_| profile::distances(&r.pts))).collect();
    // Each end goes where the ink ends, less the half width its cap adds. The cap is square when
    // the ends wide enough to tell are, taken together: the ink reaches as far a third of the width to either side
    // of the line's middle as along it, where a round end stops short by a seventh of the width.
    let (mut short_by, mut told) = (0.0, 0);
    let own = profiles.iter().zip(&even).zip(&mut along);
    for (r, ((profile, &width), along_run)) in runs.iter_mut().zip(own).filter(|(r, _)| !r.closed && r.pts.len() >= 2) {
        for k in 0..2 {
            if r.ends.get(k).copied().flatten().is_some_and(|e| meet.get(e).is_some_and(|&n| n > 1)) {
                continue;
            }
            let n = r.pts.len();
            let place = if k == 0 { 0 } else { n - 1 };
            // The width at this end.
            let width = profile.as_ref().zip(along_run.get(place)).map_or(width, |(p, &s)| p.at(s));
            let at = |i: usize| {
                if k == 0 { i.min(n - 1) } else { n - 1 - i.min(n - 1) }
            };
            // The last points of a wide line's skeleton turn towards a corner of its end: the end
            // lies where the line was going a width back, and they are put on that line.
            let back = (width.round().clamp(0.0, n as f64) as usize + 2).max(3);
            let (tip, inner) = (*r.pts.get(at(0))?, *r.pts.get(at(back))?);
            // (Only an end that has left that line: over so few pixels the line's direction is known
            // to a few degrees at best, less without anti-aliasing, and an end already on it is
            // better left where it is.)
            let before = inner - *r.pts.get(at(2 * back))?;
            // (At a cut from a wider shape, where the skeleton turns along the cut.)
            let joined = cut.is_some_and(|cut| g.near_cut(cut, tip, width / 2.0 + 1.5));
            let wide = width >= 3.0 && n > 2 * back && (joined || before.cross(tip - inner).abs() > (0.25 * width).max(1.0) * before.hypot());
            let d = if wide { before } else { tip - inner };
            if d.hypot() < 1e-9 {
                continue;
            }
            let along = d / d.hypot();
            let on_line = |p: Point| inner + along * (p - inner).dot(along).max(0.0);
            if wide {
                for i in 0..back {
                    let point = r.pts.get_mut(at(i))?;
                    *point = on_line(*point);
                }
            }
            let tip = on_line(tip);
            if joined {
                // The skeleton stops about half a width short of the cut.
                *r.pts.get_mut(at(0))? = tip + along * (width / 2.0 + 0.5);
                continue;
            }
            let reach = ink.beyond(tip, along);
            if width >= 3.0 {
                let aside = kurbo::Vec2::new(-along.y, along.x) * (0.35 * width);
                let short = reach - (ink.beyond(tip + aside, along) + ink.beyond(tip - aside, along)) / 2.0;
                short_by += short / width;
                told += 1;
            }
            let more = reach - width / 2.0;
            if more.abs() > 0.05 && more > 1.0 - (tip - inner).hypot() {
                *r.pts.get_mut(at(0))? = tip + along * more;
                if let Some(s) = along_run.get_mut(place) {
                    *s += if k == 0 { -more } else { more };
                }
            }
        }
    }
    let mut style = *style;
    if hard {
        // Hard pixels: the middle is only known to about half a pixel (as for outlines).
        style.tol *= 2.5;
        style.line_tol *= 2.5;
        style.sigma = 1.5;
    }
    let square = told > 0 && short_by / f64::from(told) < 0.07;
    let fitted = |r: &graph::Branch| {
        if r.closed { fit::subpath(&fit::fit_closed(&r.pts, &style)?, true) } else { fit::subpath(&fit::fit_piece(&r.pts, &style, false), false) }
    };
    if varies {
        let lines: Vec<Line> = runs
            .iter()
            .zip(&profiles)
            .zip(along.iter().zip(&even))
            .filter_map(|((r, profile), (along, &width))| {
                let sub = fitted(r)?;
                let (width, widths) = profile.as_ref().and_then(|p| p.follow(&r.pts, along, &sub)).unwrap_or((width, vec![]));
                Some(Line { path: PathData::single(sub), width, widths, pixels, square })
            })
            .collect();
        return (!lines.is_empty()).then_some(lines);
    }
    let subs: Vec<_> = runs.iter().filter_map(fitted).collect();
    if subs.is_empty() {
        return None;
    }
    Some(vec![Line { path: PathData::new(subs), width, widths: vec![], pixels, square }])
}

/// The fewest measurements that tell whether a run's own edges are anti-aliased.
const LEAST_TOLD: usize = 20;

/// The widths read along the runs of a line.
struct Reading {
    /// Every width read.
    widths: Vec<f64>,
    /// Variable Width: the width at each point of each run, where it was read.
    measured: Vec<Vec<Option<f64>>>,
    /// Whether each run's widths in `measured` go in steps of whole pixels: the shape's edges have
    /// no anti-aliasing along that run.
    steps: Vec<bool>,
    /// The ink's edges have no anti-aliasing.
    hard: bool,
}

/// Whether a line going along `d` is read across its column, or its row, and the cosine it crosses it with.
fn crossing(d: kurbo::Vec2) -> (bool, f64) {
    let upright = d.x.abs() >= d.y.abs();
    (upright, if upright { d.x.abs() } else { d.y.abs() } / d.hypot())
}

/// How many points at an end of a run turn to a corner of the ink, as the skeleton does where a line is
/// cut at a slant. `points` are (distance from that end, radius of the largest disc of ink), in px, from
/// that end on: from a corner the discs grow by more than a pixel in six steps. Along a line of one
/// width, straight or curved, the pixels' steps change them by up to one. A line that tapers to its end
/// does not turn there: its discs stay small for longer than those of a corner.
fn turned(points: impl Iterator<Item = (f64, f64)> + Clone) -> usize {
    let mut ahead = points.clone().map(|(_, disc)| disc);
    let mut steep = 0;
    for (s, disc) in points {
        ahead.next();
        if ahead.clone().take(6).fold(0.0, f64::max) <= disc + 1.01 {
            break;
        }
        if s > 2.5 * disc + 2.0 {
            return 0;
        }
        steep += 1;
    }
    // (The last pixel that they grow by takes about two steps.)
    if steep > 0 { steep + 2 } else { 0 }
}

/// The two points, four steps apart, that tell the direction of a run of `n` points at its point `i`
/// when a point two steps from it is one of the `turns` at either end ([`turned`]). `None` where the
/// points on either side tell.
fn clear_of_turns(n: usize, turns: [usize; 2], i: usize) -> Option<(usize, usize)> {
    let latest = n.checked_sub(turns[1] + 5).filter(|&latest| latest >= turns[0])?;
    let near = (turns[0] > 0 && i < turns[0] + 2) || (turns[1] > 0 && i > latest + 2);
    let from = i.saturating_sub(2).clamp(turns[0], latest);
    near.then_some((from, from + 4))
}

/// Moves the points of `runs` to the middle of the ink and reads its width there. `meet` is how
/// many runs meet at each node. With `shape`, also reads the width of that shape at each point.
fn read_ink(runs: &mut [graph::Branch], meet: &[usize], ink: &Ink, shape: Option<&Shape>) -> Option<Reading> {
    let (mut widths, mut measured, mut edges, mut soft) = (vec![], vec![], vec![], 0usize);
    for r in runs {
        let (mut told, mut own_soft) = (0usize, 0usize);
        let n = r.pts.len();
        let old = r.pts.clone();
        let mut here = vec![None; shape.map_or(0, |_| n)];
        let free = r.ends.map(|end| shape.is_some() && !r.closed && !end.is_some_and(|e| meet.get(e).is_some_and(|&n| n > 1)));
        let along = if free.contains(&true) { profile::distances(&old) } else { vec![] };
        let length = along.last().copied().unwrap_or(0.0);
        let points = along.iter().copied().zip(r.d.iter().copied());
        let turns =
            [if free[0] { turned(points.clone()) } else { 0 }, if free[1] { turned(points.rev().map(|(s, disc)| (length - s, disc))) } else { 0 }];
        for i in 0..n {
            // A junction stays where its pixels put it.
            let end = if i == 0 {
                r.ends[0]
            } else if i + 1 == n {
                r.ends[1]
            } else {
                None
            };
            if end.is_some_and(|e| meet.get(e).is_some_and(|&n| n > 1)) {
                continue;
            }
            let (a, b) = if r.closed {
                (*old.get((i + n - 2 % n) % n)?, *old.get((i + 2) % n)?)
            } else {
                (*old.get(i.saturating_sub(2))?, *old.get((i + 2).min(n - 1))?)
            };
            let d = b - a;
            if d.hypot() < 1e-9 {
                continue;
            }
            let (upright, slant) = crossing(d);
            let Some(across) = ink.across(*old.get(i)?, upright) else {
                continue;
            };
            *r.pts.get_mut(i)? = *old.get(i)? + if upright { kurbo::Vec2::new(0.0, across.middle) } else { kurbo::Vec2::new(across.middle, 0.0) };
            widths.push(across.width * slant);
            soft += usize::from(across.soft);
            if let (Some(shape), Some(m), Some(&disc)) = (shape, here.get_mut(i), r.d.get(i)) {
                let own = clear_of_turns(n, turns, i).and_then(|(a, b)| Some(*old.get(b)? - *old.get(a)?)).filter(|d| d.hypot() >= 1e-9);
                let (upright, slant) = own.map_or((upright, slant), crossing);
                let read = shape.width(ink, *old.get(i)?, upright, slant, disc);
                *m = read.map(|(width, _)| width);
                told += usize::from(read.is_some());
                own_soft += usize::from(read.is_some_and(|(_, soft)| soft));
            }
        }
        measured.push(here);
        edges.push((own_soft, told));
    }
    let hard = !widths.is_empty() && soft * 4 < widths.len();
    // A run of few measurements goes by those of all the runs.
    let all = edges.iter().fold((0, 0), |all, run| (all.0 + run.0, all.1 + run.1));
    let steps = edges.into_iter().map(|run| if run.1 < LEAST_TOLD { all } else { run }).map(|(soft, told)| soft * 4 < told).collect();
    Some(Reading { widths, measured, steps, hard })
}

/// The pixels of a line, for its width at one point ([`Ink::across`] reads on through a colour
/// beside the line that is between its own and the paper's, and at a bend through the line's other
/// arm: the middle one of a line's widths passes over both, a width of its own at each point does not).
struct Shape<'a> {
    g: &'a Grid,
    /// The squared distance of each of the line's pixels to the nearest other one; 0 off the line.
    dist: &'a [f32],
    /// The widest a line can be.
    most: f64,
}

impl Shape<'_> {
    /// The width of the line at its pixel under `p`, read along its column (`upright`) or row,
    /// which crosses the line with this cosine (`slant`), and whether the line's edges are soft
    /// there. `None` where it crosses more than the line here, whose largest disc of ink has the
    /// radius `disc`, and where a side has no one colour, or one too like the line's.
    fn width(&self, ink: &Ink, p: Point, upright: bool, slant: f64, disc: f64) -> Option<(f64, bool)> {
        let (x, y) = (p.x.floor() as i64, p.y.floor() as i64);
        let on = |k: i64| {
            let (x, y) = if upright { (x, y + k) } else { (x + k, y) };
            let (x, y) = (usize::try_from(x - self.g.x0).ok(), usize::try_from(y - self.g.y0).ok());
            x.zip(y).filter(|&(x, y)| x < self.g.w && y < self.g.h).and_then(|(x, y)| self.dist.get(y * self.g.w + x)).is_some_and(|&d| d > 0.0)
        };
        if !on(0) {
            return None;
        }
        // (Slack for the pixels' steps, and for a line that tapers: its disc touches its edges past
        // the point, where they are closer together.)
        let most = ((2.0 * disc + (0.2 * disc).max(0.7)) / slant.max(0.5)).floor().clamp(1.0, 1e6) as i64;
        let to = |side: i64| (1..=most).take_while(|&k| on(side * k)).last().unwrap_or(0);
        let (before, after) = (to(-1), to(1));
        if before + after + 1 > most {
            return None;
        }
        let far = |k: i64| if upright { ink.far(x, y + k) } else { ink.far(x + k, y) };
        // The pixels nearer to a side are measured against the colour just past the line's edge there.
        let (mut sum, mut soft, count) = (0.0, false, before + after + 1);
        // The line's own ink here, which may be paler than elsewhere. (One or two pixels may all be
        // part paper.)
        let core = if count > 2 { (-before..=after).filter_map(far).fold(f64::MAX, f64::min) } else { 0.0 };
        for (side, edge) in [(-1, before), (1, after)] {
            let (paper, past) = beside(|k| far(side * (edge + k)), disc.clamp(1.0, 64.0).ceil() as i64 + 4)?;
            if paper.is_some_and(|paper| paper - core < 24.0) {
                return None;
            }
            // (Past the image's edge there is nothing: the line's own pixels are all ink.)
            let tone = |k: i64| paper.zip(far(side * k)).map_or(1.0, |(paper, d)| (1.0 - (d - core) / (paper - core)).clamp(0.0, 1.0));
            for k in edge + 1 - count / 2..=edge + past {
                let t = tone(k);
                sum += t;
                soft |= t > 0.1 && t < 0.9;
            }
            if count % 2 == 1 {
                sum += tone(edge - count / 2) / 2.0;
            }
        }
        Some(((sum * slant).min(self.most), soft))
    }
}

/// The colour beside a line, as its distance from the line's, and how many pixels past the edge it
/// starts. `far` gives the distance of the pixel 1, 2, … past the edge, `None` off the image. An
/// edge gets paler for a few pixels at most and then meets one colour: `None` where it goes on for
/// `most` (shading), or turns back to ink before it is as pale as the paper (another line close by).
fn beside(far: impl Fn(i64) -> Option<f64>, most: i64) -> Option<(Option<f64>, i64)> {
    let (mut paper, mut past) = (None, 0);
    while let Some(d) = far(past + 1).filter(|&d| paper.is_none_or(|paper| d > 1.04 * paper)) {
        if past == most {
            return None;
        }
        paper = Some(d);
        past += 1;
    }
    let level = |k: i64| far(past + k).zip(paper).is_none_or(|(d, paper)| (d - paper).abs() <= 0.1 * paper);
    (level(1) && level(2)).then_some((paper, past))
}

/// What the image says of a line's ink.
struct Ink<'a> {
    img: &'a Raster,
    /// The line's colour.
    color: [f64; 3],
    /// How far (pixels) from the skeleton the ink is looked for.
    reach: i64,
}

/// The ink across a line at one point: where its middle lies from the point, how wide it is, and
/// whether its edges are soft (some pixel is part ink, part paper).
struct Across {
    middle: f64,
    width: f64,
    soft: bool,
}

impl Ink<'_> {
    /// How far the colour of pixel `(x, y)` is from the line's (`None` off the image).
    fn far(&self, x: i64, y: i64) -> Option<f64> {
        let (w, h) = (i64::from(self.img.width), i64::from(self.img.height));
        if x < 0 || y < 0 || x >= w || y >= h {
            return None;
        }
        let at = (y as usize).checked_mul(w as usize)?.checked_add(x as usize)?.checked_mul(4)?;
        let p = self.img.rgba.get(at..at.checked_add(3)?)?;
        Some(p.iter().zip(self.color).map(|(&v, c)| (f64::from(v) - c).powi(2)).sum::<f64>().sqrt())
    }
    /// How far the paper's colour is from the line's around pixel `(x, y)`: the farthest colour
    /// within reach, along its row and its column.
    fn paper(&self, x: i64, y: i64) -> f64 {
        (-self.reach..=self.reach).flat_map(|k| [self.far(x + k, y), self.far(x, y + k)]).flatten().fold(0.0, f64::max)
    }
    /// The ink across the line through the pixel `p` lies in: along its column (`upright`) or row.
    fn across(&self, p: Point, upright: bool) -> Option<Across> {
        if !p.x.is_finite() || !p.y.is_finite() {
            return None;
        }
        let (x, y) = (p.x.floor() as i64, p.y.floor() as i64);
        let paper = self.paper(x, y);
        // Paper too like the ink says nothing.
        if paper < 24.0 {
            return None;
        }
        let tone = |k: i64| (if upright { self.far(x, y + k) } else { self.far(x + k, y) }).map_or(0.0, |d| (1.0 - d / paper).clamp(0.0, 1.0));
        // From the pixel with most ink near the skeleton's (thinning leaves it up to a pixel or two
        // off the line's darkest row) out to where the ink ends, or rises again (another line).
        let peak = [0, -1, 1, -2, 2].into_iter().fold(0, |best, k| if tone(k) > tone(best) + 1e-9 { k } else { best });
        let here = tone(peak);
        let (mut sum, mut moment, mut soft) = (here, here * peak as f64, here > 0.1 && here < 0.9);
        for side in [-1, 1] {
            let mut last = here;
            for k in 1..=self.reach {
                let t = tone(peak + side * k);
                if t < 0.04 || t > last + 0.1 {
                    break;
                }
                sum += t;
                moment += t * (peak + side * k) as f64;
                soft |= t > 0.1 && t < 0.9;
                last = t;
            }
        }
        // The pixel's centre is at `p`'s own half-pixel; the middle is measured from `p`.
        let centre = if upright { y as f64 + 0.5 - p.y } else { x as f64 + 0.5 - p.x };
        (sum > 0.0).then_some(Across { middle: centre + moment / sum, width: sum, soft })
    }
    /// How much ink (pixels) lies beyond `tip`, going `dir` (a unit vector).
    fn beyond(&self, tip: Point, dir: kurbo::Vec2) -> f64 {
        if !tip.x.is_finite() || !tip.y.is_finite() || !dir.x.is_finite() || !dir.y.is_finite() {
            return 0.0;
        }
        let paper = self.paper(tip.x.floor() as i64, tip.y.floor() as i64);
        if paper < 24.0 {
            return 0.0;
        }
        let mut sum = 0.0;
        for step in 1..=4 * (self.reach + 2) {
            let q = tip + dir * (step as f64 * 0.25);
            let t = self.far(q.x.floor() as i64, q.y.floor() as i64).map_or(0.0, |d| (1.0 - d / paper).clamp(0.0, 1.0));
            if t < 0.04 {
                break;
            }
            sum += 0.25 * t;
        }
        sum
    }
}
