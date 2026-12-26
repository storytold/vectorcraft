//! Path Precision Tools (`addon.pathtools.*`), a built-in add-on: the Anchor Eraser Brush's stroke,
//! the Extend Path tool's extension, the Measure & Inspect tool's readouts, the Anchor Inspector's
//! anchor edits, Split / Add Points at Crossings, Slide Anchor Along Path, the Corner Tool's corners
//! ([`corners`]), the Parametric Shape Tool's shapes ([`shape`]), the Shared Edge Merge Tool's
//! merges with Keep Shared Points Together ([`shared_edge`]), Divide into Dashes, Expand Dashes
//! into Paths, Trim at Crossings ([`trim`]), Smooth Bridge ([`bridge`]), Common Tangents
//! ([`tangents`]), Tangent Circle ([`tangent_circle`]), Add Bounding Rectangle and Add
//! Bounding Circle ([`bounding`]) and Add Inscribed Circle ([`inscribed`]).
//! Its tools, panels and submenu (Object › Plug-ins › Path Precision Tools) are the tools crate's
//! and the UI's.

mod bounding;
mod bridge;
mod centerline;
mod corners;
#[cfg(test)]
mod effect_tests;
mod inscribed;
mod parallel_offset;
mod shape;
mod shared_edge;
mod tangent_circle;
mod tangents;
#[cfg(test)]
mod tests;
mod trim;

pub(in crate::cmd) use centerline::sparse_profile;
pub use centerline::{CenterlineFound, CenterlineRun};
pub use corners::selection_has_corner_target;

use std::collections::{BTreeMap, BTreeSet};

use craft_geom::{PathData, Point, SubPath};
use craft_pathops::addons::{self as po, pathtools as pt};
use serde_json::{Value, json};
use vectorcraft_doc::{AnchorRef, Appearance, AppearanceItem, Document, LineCap, NodeId, NodeKind, Selection};
use vectorcraft_tools::addons::box3d::CustomShape;

use super::super::draw2::{pieces_in_place, replace_with_pieces, usize_opt};
use super::super::pathops::{Beside, as_one_key};
use super::super::{
    CommandSpec, bad, checked_id, checked_ids_or_selection, cmd, finite_numbers, has_doc, has_selection, number_or, switch_or, text_param,
};
use crate::{EngineError, Result, Session};

/// The Anchor Eraser Brush's tolerance by default (the scale Simplify Anchors (Keep Shape) uses).
const ERASE_TOLERANCE: f64 = 10.0;
/// Most points one brush stroke carries.
const MAX_STROKE_POINTS: usize = 100_000;
/// Most anchors one command edits at once.
const MAX_ANCHORS: usize = 2_000_000;
/// The tests after which an Anchor Eraser Brush stroke is refused, counted after each anchor: one
/// per anchor, and one per brush segment that [`Brush`] lists near an anchor and that is tried
/// against it.
const MAX_BRUSH_TESTS: usize = 100_000_000;
/// Tests the Anchor Eraser Brush makes before it checks for a cancel again, at the next anchor.
const CANCEL_EVERY: usize = 65_536;
/// The narrowest a brush gets at the lightest pen pressure (pt).
const MIN_RADIUS: f64 = 0.05;
/// The widest brush (pt).
const MAX_DIAMETER: f64 = 2500.0;
/// The farthest an end is extended at once (pt).
const MAX_EXTEND: f64 = 1e6;
/// Most pieces Divide into Dashes and Expand Dashes into Paths make at once.
const MAX_PIECES: usize = 100_000;
/// Most anchors Add Points puts on each segment.
const MAX_ADD: u64 = pt::MAX_ADDED_PER_SEGMENT as u64;

pub fn specs() -> Vec<CommandSpec> {
    let mut v = vec![
        cmd!(
            "addon.pathtools.erase",
            "Anchor Eraser Brush",
            [],
            None,
            "{points: [[x, y] | [x, y, pressure 0..1]…] (the brush's path, at most 100000 points), diameter?: pt 0.1..2500 (20; a point's pressure scales it), tolerance?: 1..100 (10; the outline may move up to tolerance × 0.02 pt), ignoreTolerance?: bool (false: every anchor under the brush that can go goes, its neighbors refitted), plain?: bool (false: true deletes them without refitting the handles beside them), ids?: [id…] (default: the selection)} remove the anchors of the paths under the objects that the brush passes over and that can go while the outline stays within the tolerance, as one undo step; open ends stay; a stroke is refused once it has made more than 100000000 tests (one per anchor, and one per brush segment near an anchor tried against it) → {ids, removed}",
            has_selection,
            erase
        ),
        cmd!(
            "addon.pathtools.extend",
            "Extend Path",
            [],
            None,
            "{id, subpath?: index (0), end: \"start\"|\"end\", length?: pt (negative shortens; never all of it), to?: [x, y] (instead of length: the length that brings the end nearest this point), mode?: \"straight\"|\"bezier\" (stretch the last segment's curve, no anchor added)|\"arc\" (along the circle the end curves on, at most half way round) (\"straight\")} lengthen an open path at an end the way it runs there, or shorten it back along itself, as one undo step; with Keep Shared Points Together on, anchors coincident with an end that moves go with it → {id, length (pt)}",
            has_doc,
            extend
        ),
        cmd!(
            query "addon.pathtools.inspect",
            "Measure & Inspect",
            [],
            None,
            "{id, x, y, tolerance?: pt (3; how near an anchor counts as over it)} what the path reads at the point nearest (x, y): {subpath, closed, anchors, length, area (pt², an open subpath closed by a straight line), segment, t, point: [x, y], segmentLength, tangent (degrees counter-clockwise), radius (of curvature, null where straight), anchor?: {index, x, y, smooth, angle (at the anchor, null at an open end), in?: {length, angle}, out?: {length, angle}}}",
            has_doc,
            inspect
        ),
        cmd!(
            "addon.pathtools.setAnchor",
            "Set Anchor",
            [],
            None,
            "{x?, y?: pt (on the page), inLength?, outLength?: pt (0 retracts), inAngle?, outAngle?: degrees counter-clockwise} move the selected anchors (with their handles) and set their handles, as one undo step: direct-selected anchors, or every anchor of a path selected whole; a smooth anchor's other handle turns with the one set; with Keep Shared Points Together on, anchors coincident with one that moves go with it → {anchors}",
            has_selection,
            set_anchor
        ),
        cmd!(
            "addon.pathtools.smooth",
            "Make Smooth",
            ["Object", "Plug-ins", "Path Precision Tools"],
            None,
            "{ratio?: 0.1..0.5 (0.3905: a square's corners make a circle)} make the selected anchors smooth: a lone handle is mirrored; without handles, both stand at right angles to the bisector of the angle at the anchor, ratio × the nearer neighbour's distance long; two handles are put in line; an open end without handles aims at its neighbour's handle. One undo step → {anchors (changed)}",
            has_selection,
            smooth
        ),
        cmd!(
            "addon.pathtools.corner",
            "Make Corner",
            ["Object", "Plug-ins", "Path Precision Tools"],
            None,
            "{retract?: bool (true: the handles go; false: they stay where they are and move apart)} make the selected anchors corners, as one undo step → {anchors (changed)}",
            has_selection,
            corner
        ),
        cmd!(
            "addon.pathtools.equalize",
            "Equalize Handles",
            ["Object", "Plug-ins", "Path Precision Tools"],
            None,
            "{} give each selected anchor's two handles their average length (a missing one is made opposite the other), as one undo step → {anchors (changed)}",
            has_selection,
            equalize
        ),
        cmd!(
            "addon.pathtools.removeKeepShape",
            "Remove Points, Keep Shape",
            ["Object", "Plug-ins", "Path Precision Tools"],
            None,
            "{} remove the direct-selected anchors, refitting the handles beside each so the outline keeps its shape as best it can, as one undo step; open ends stay → {removed}",
            has_selection,
            remove_keep_shape
        ),
        cmd!(
            "addon.pathtools.addPoints",
            "Add Points to Segments…",
            ["Object", "Plug-ins", "Path Precision Tools"],
            None,
            "{count?: 1..100 (1)} add count anchors to each selected segment (a segment between two selected anchors, or every segment of a path selected whole), splitting it into pieces of equal length; the shape doesn't change. One undo step → {added}",
            has_selection,
            add_points
        ),
        cmd!(
            "addon.pathtools.close",
            "Close Path",
            ["Object", "Plug-ins", "Path Precision Tools"],
            None,
            "{mode?: \"handles\" (keep the ends' handles)|\"straight\" (a straight closing segment)|\"smooth\" (the ends made smooth), ratio?: 0.1..0.5 (0.3905, for smooth)} close the open subpaths of the selected paths, as one undo step → {closed}",
            has_selection,
            close
        ),
        cmd!(
            "addon.pathtools.crossings",
            "Add Points at Crossings",
            ["Object", "Plug-ins", "Path Precision Tools"],
            None,
            "{cut?: bool (false: add anchors where the paths cross; true: also cut them there), selfCrossings?: bool (false: where a path crosses itself too, a curved segment that loops over itself included), ids?: [id…] (default: the selection)} where the paths under the objects cross one another, an open end that lies within 0.001 pt of another path counting as crossing it there, as one undo step; at most 10000 segments → {ids, crossings (anchors placed)}",
            has_selection,
            crossings
        ),
        cmd!(
            "addon.pathtools.slideAnchor",
            "Slide Anchor Along Path",
            [],
            None,
            "{id, subpath?: index (0), anchor: index, t: -0.98..0.98 (where to: positive, a curve parameter on the segment after the anchor; negative, back from the end of the one before)} move an anchor along its path, the segments beside it refitted so the outline stays, as one undo step; ends of open paths don't slide; with Keep Shared Points Together on, anchors coincident with it go with it → {id, strayed (pt)}",
            has_doc,
            slide_anchor
        ),
        cmd!(
            "addon.pathtools.divideDashes",
            "Divide into Dashes",
            ["Object", "Plug-ins", "Path Precision Tools"],
            None,
            "{dash?: pt 0.01..1000000 (10), gap?: pt 0..1000000 (0: the pieces touch), fit?: bool (false: exact lengths, the last piece of each run what is left; true: fit to corners and ends, every run between corners and ends holding whole dashes, all stretched or squeezed alike so it starts and ends on a dash), removeGaps?: bool (true: the gaps are left empty; false: they stay as pieces too)} cut the selected paths into separate open paths along the curve, each dash long with gap between them and keeping the path's appearance, as one undo step. Only the direct-selected segments (or those between two direct-selected anchors) are divided when there are any, the dash pattern running on across segments that follow one another; the rest of such a path stays, as pieces of its own. A key of a blend stays one path, with the pieces as its subpaths. The pieces are selected; at most 100000 → {ids, dashes}",
            has_selection,
            divide_dashes
        ),
        cmd!(
            "addon.pathtools.expandDashes",
            "Expand Dashes into Paths",
            ["Object", "Plug-ins", "Path Precision Tools"],
            None,
            "{ids?: [id…] (default: the selection)} turn the dashed stroke of each path and compound path under the objects into separate open paths, one per dash, laid out as the stroke draws them (its dash pattern, offset and Align Dashes to Corners and Path Ends), each keeping the path's appearance with the dashes off, so the gaps are real gaps: a dash running all the way round a closed path stays closed, and with a round or projecting cap a dash of no length (a dot) becomes a path on its point. The top stroke's dashes are the ones expanded; its arrowheads go, and the path's fills stay on it, below its dashes. A key of a blend stays one object: a path with the dashes as its subpaths, or a group of the fill and the dashes. Paths without a dashed stroke stay as they are. One undo step; the dashes are selected; at most 100000 → {ids, dashes (how many)}",
            has_selection,
            expand_dashes
        ),
    ];
    v.extend(shape::specs());
    v.extend(corners::specs());
    v.extend(shared_edge::specs());
    v.extend(trim::specs());
    v.extend(bridge::specs());
    v.extend(tangent_circle::specs());
    v.extend(tangents::specs());
    v.extend(bounding::specs());
    v.extend(inscribed::specs());
    v.extend(parallel_offset::specs());
    v.extend(centerline::specs());
    v
}

/// The key anchor, when it is on path `id`.
fn key_on(sel: &Selection, id: NodeId) -> Option<AnchorRef> {
    sel.key_anchor.filter(|(key, _)| *key == id).map(|(_, r)| r)
}

/// Where anchor `(si, ai)` of `path` comes among `pieces`, the paths that take its place: the index
/// of the piece, and the anchor of that piece. `from` gives, for each subpath of the pieces in
/// turn, the subpath of `path` it was cut from. An anchor of a cut subpath is found by its point,
/// among the ones there in the same order; `None` when the pieces have more anchors there, or
/// fewer, or when a closed subpath, which a cut may start elsewhere, has more than one there.
fn anchor_in_pieces(path: &PathData, (si, ai): AnchorRef, pieces: &[PathData], from: &[usize]) -> Option<(usize, AnchorRef)> {
    let sp = path.subpaths.get(si)?;
    let subpaths = pieces.iter().enumerate().flat_map(|(n, piece)| piece.subpaths.iter().enumerate().map(move |(i, q)| (n, i, q)));
    let cut: Vec<_> = subpaths.zip(from).filter(|(_, from)| **from == si).map(|(q, _)| q).collect();
    if let [(n, i, q)] = cut.as_slice()
        && *q == sp
    {
        return Some((*n, (*i, ai)));
    }
    let p = sp.anchors.get(ai)?.p;
    let at = |sp: &SubPath| -> Vec<usize> { (0..sp.anchors.len()).filter(|&k| sp.anchors.get(k).is_some_and(|a| a.p.distance(p) <= 1e-6)).collect() };
    let was = at(sp);
    let now: Vec<_> = cut.iter().flat_map(|(n, i, q)| at(q).into_iter().map(|k| (*n, (*i, k)))).collect();
    let in_order = !sp.closed || was.len() == 1;
    if in_order && was.len() == now.len() { was.iter().position(|k| *k == ai).and_then(|nth| now.get(nth).copied()) } else { None }
}

/// The distinct editable paths (not guides) under `roots`, in traversal order, compound path members included.
fn paths_under(d: &Document, roots: &[NodeId]) -> Vec<NodeId> {
    let editable = d.editable();
    let mut seen = std::collections::HashSet::new();
    let mut out = vec![];
    for n in roots.iter().filter_map(|id| d.node(*id)) {
        n.walk(&mut |c| {
            if matches!(c.kind, NodeKind::Path { guide: false, .. }) && editable(c.id) && seen.insert(c.id) {
                out.push(c.id);
            }
        });
    }
    out
}

/// Put `np` in path `id`'s place; its live shape goes (its anchors are edited).
fn set_path(d: &mut Document, id: NodeId, np: PathData) {
    let Some(n) = d.node_mut(id) else { return };
    CustomShape::anchors_edited(n);
    if let NodeKind::Path { path, live, .. } = &mut n.kind {
        *path = np;
        *live = None;
    }
}

/// Returns the total anchor count or an error if it exceeds [`MAX_ANCHORS`].
fn check_size<'a>(paths: impl IntoIterator<Item = &'a PathData>, cmd: &str) -> Result<usize> {
    let total = paths.into_iter().map(PathData::anchor_count).sum::<usize>();
    if total > MAX_ANCHORS {
        return Err(bad(cmd, "the paths have too many anchors to edit at once"));
    }
    Ok(total)
}

// ---------- Anchor Eraser Brush ----------

/// The brush's points (with the radius each has), from `points`.
fn stroke(p: &Value, radius: f64, cmd: &str) -> Result<Vec<(Point, f64)>> {
    let list = p.get("points").and_then(Value::as_array).ok_or_else(|| bad(cmd, "`points` must be a list of [x, y] points"))?;
    if list.len() > MAX_STROKE_POINTS {
        return Err(bad(cmd, "too many `points` (at most 100000)"));
    }
    list.iter()
        .map(|v| {
            let point = |[x, y]: [f64; 2], pressure: f64| (Point::new(x, y), (radius * pressure.clamp(0.0, 1.0)).max(MIN_RADIUS));
            finite_numbers::<2>(v)
                .map(|xy| point(xy, 1.0))
                .or_else(|| finite_numbers::<3>(v).map(|[x, y, f]| point([x, y], f)))
                .ok_or_else(|| bad(cmd, format!("bad point {v}: expected [x, y] or [x, y, pressure]")))
        })
        .collect()
}

/// Is `q` within the brush's radius of the nearest point to it on the segment from `(a, ra)` to
/// `(b, rb)` (point, radius), the radius there taken in proportion between `ra` and `rb`?
fn segment_covers((a, ra): (Point, f64), (b, rb): (Point, f64), q: Point) -> bool {
    let ab = b - a;
    let len2 = ab.hypot2();
    let t = if len2 > 0.0 { ((q - a).dot(ab) / len2).clamp(0.0, 1.0) } else { 0.0 };
    q.distance(a + ab * t) <= ra + (rb - ra) * t
}

/// The brush's sweep through its points, with a lone point treated as a zero-length segment.
/// The uniform top grid lists each segment in the cells its box, grown by its wider radius, overlaps.
/// The brush skips reading anchors if the total anchor count gives a zero budget upper bound
/// or if no top cell has more than 64 segment entries and a segment box that fails to cover it.
/// The first pass counts anchors within the top grid's bounds and tallies them by cell for cells
/// with more than 64 segment entries. Anchors covered by their top cell's first segment count
/// toward the budget and are excluded from the cell tallies and the anchor buffer. They take one
/// try at every depth because the first segment's box contains the anchor and the lists keep
/// stroke order. These planning checks add nothing to the brush test count.
/// The exact subdivision budget is 64 times the smaller of the segment count and the inside
/// anchor count, plus the top cell count, minus the top grid's entries, saturating at zero.
/// The brush plans subdivision one level at a time, up to six levels below the top grid. At each
/// level it visits cells with anchors in descending anchor count across all grids at that level.
/// It skips cells with too few segments, more segments than the remaining budget, or segment boxes
/// that all cover the cell. It sizes and coarsens proposed layouts like the top grid and discards
/// layouts with one cell or with every segment in every cell. It skips layouts whose entries
/// exceed the remaining budget and charges only kept layouts. Planning stops if the budget runs out.
/// If any top layouts are kept, the second pass buffers eligible anchors in cells with a kept layout.
/// At each level, the brush stores kept layouts in cell index order and groups anchors in place
/// using counts and ranges only for cells with a kept layout.
/// It builds sub-grids whose entries fit in the remaining budget and passes their anchors down.
/// The brush checks for cancellation during planning and at least every 65,536 anchors during
/// counting, collection, and assignment.
/// The deepest list is a subset of the top cell's list and includes every segment whose box
/// contains the anchor. Both lists are in stroke order, so stopping at the first covering
/// segment tries at most as many segments as the top grid alone. Cell lookups add no tests.
struct Brush {
    segments: Vec<((Point, f64), (Point, f64))>,
    grid: BrushGrid,
}

#[derive(Default)]
struct BrushCell {
    segments: Vec<u32>,
    subgrid: Option<Box<BrushGrid>>,
}

struct BrushGrid {
    bounds: [f64; 4],
    cell: f64,
    cols: usize,
    rows: usize,
    cells: Vec<BrushCell>,
}

type SubgridLayout = (BrushGrid, usize);
type SplitLayouts = Vec<(usize, SubgridLayout)>;

/// Returns the cell that `v` falls in, clamped to the first or last cell at either end.
fn cell_index(v: f64, origin: f64, cell: f64, n: usize) -> usize {
    (((v - origin) / cell).floor().max(0.0) as usize).min(n.saturating_sub(1))
}

impl BrushGrid {
    /// This limits the number of cells along the longer side.
    const MAX_SIDE: usize = 512;
    /// Only cells with more entries than this can be subdivided.
    const SUBDIVIDE: usize = 64;
    /// This limits the number of levels below the top grid.
    const MAX_DEPTH: usize = 6;

    /// Chooses the grid dimensions and counts the entries before allocating the cell lists.
    fn layout(bounds: [f64; 4], boxes: &[[f64; 4]], indices: impl ExactSizeIterator<Item = usize> + Clone) -> (Self, usize) {
        let [x0, y0, x1, y1] = bounds;
        let extent = (x1 - x0).max(y1 - y0);
        let len = indices.len();
        let mut side = if extent.is_finite() && extent > 0.0 { (len as f64).sqrt().ceil().clamp(1.0, Self::MAX_SIDE as f64) as usize } else { 1 };
        // Coarsen the cells until the number of entries stays in proportion to the number of segments.
        loop {
            let cell = extent / side as f64;
            let span = |lo: f64, hi: f64, n: usize| cell_index(hi, lo, cell, n) + 1;
            let (cols, rows) = if side > 1 { (span(x0, x1, side), span(y0, y1, side)) } else { (1, 1) };
            let grid = Self { bounds, cell, cols, rows, cells: Vec::new() };
            let listed = indices.clone().filter_map(|i| boxes.get(i)).fold(0usize, |sum, &r| {
                let (cols, rows) = grid.overlap(r);
                sum.saturating_add(cols.len() * rows.len())
            });
            if side == 1 || listed <= 16 * len + cols * rows {
                return (grid, listed);
            }
            side /= 2;
        }
    }

    fn overlap(&self, [left, top, right, bottom]: [f64; 4]) -> (std::ops::Range<usize>, std::ops::Range<usize>) {
        let [x0, y0, ..] = self.bounds;
        let cols = cell_index(left, x0, self.cell, self.cols)..cell_index(right, x0, self.cell, self.cols) + 1;
        let rows = cell_index(top, y0, self.cell, self.rows)..cell_index(bottom, y0, self.cell, self.rows) + 1;
        (cols, rows)
    }

    fn list(&mut self, boxes: &[[f64; 4]], indices: impl Iterator<Item = usize>) {
        self.cells.resize_with(self.cols * self.rows, BrushCell::default);
        for (i, &r) in indices.filter_map(|i| boxes.get(i).map(|r| (i, r))) {
            let (cols, rows) = self.overlap(r);
            for row in rows {
                for col in cols.clone() {
                    if let Some(cell) = self.cells.get_mut(row * self.cols + col) {
                        cell.segments.push(i as u32);
                    }
                }
            }
        }
    }

    fn subdivide(&mut self, boxes: &[[f64; 4]], anchors: &mut [Point], layouts: SplitLayouts, mut remaining: usize) -> Result<()> {
        if anchors.is_empty() {
            return Ok(());
        }
        let mut level = vec![(self, anchors)];
        let mut layouts = vec![layouts];
        for depth in 0..Self::MAX_DEPTH {
            if level.is_empty() || remaining == 0 {
                break;
            }
            if depth > 0 {
                let mut counts = Vec::with_capacity(level.len());
                for (grid, anchors) in &level {
                    let mut cell_counts = vec![0; grid.cells.len()];
                    for (i, &q) in anchors.iter().enumerate() {
                        if i % CANCEL_EVERY == 0 {
                            vectorcraft_doc::cancel::check()?;
                        }
                        grid.count_anchor(q, &mut cell_counts, |_| true);
                    }
                    counts.push((&**grid, cell_counts));
                }
                layouts = Self::split_layouts(boxes, remaining, counts)?;
            }
            let mut candidates = Vec::new();
            for ((grid, anchors), layouts) in level.into_iter().zip(std::mem::take(&mut layouts)) {
                if layouts.is_empty() {
                    vectorcraft_doc::cancel::check()?;
                    continue;
                }
                candidates.extend(grid.cells_to_subdivide(anchors, layouts)?);
            }
            candidates.sort_by_key(|(_, _, anchors)| std::cmp::Reverse(anchors.len()));

            let mut next = Vec::new();
            for (cell, layout, anchors) in candidates {
                if remaining == 0 {
                    break;
                }
                vectorcraft_doc::cancel::check()?;
                if let Some((subgrid, listed)) = Self::build_subgrid(layout, boxes, &cell.segments, remaining) {
                    remaining -= listed;
                    let subgrid = cell.subgrid.insert(Box::new(subgrid));
                    next.push((subgrid.as_mut(), anchors));
                }
            }
            level = next;
        }
        Ok(())
    }

    fn count_anchor(&self, q: Point, counts: &mut [u32], eligible: impl FnOnce(&BrushCell) -> bool) {
        let at = self.index(q);
        if self.cells.get(at).is_some_and(|cell| cell.segments.len() > Self::SUBDIVIDE && eligible(cell))
            && let Some(count) = counts.get_mut(at)
        {
            *count += 1;
        }
    }

    /// Returns only the kept layouts for each grid, sorted by cell index.
    fn split_layouts<'a>(boxes: &[[f64; 4]], budget: usize, grids: impl IntoIterator<Item = (&'a Self, Vec<u32>)>) -> Result<Vec<SplitLayouts>> {
        let mut layouts = Vec::new();
        let mut candidates = Vec::new();
        for (grid_index, (grid, counts)) in grids.into_iter().enumerate() {
            layouts.push(Vec::new());
            for (at, count) in counts.into_iter().enumerate() {
                if at % CANCEL_EVERY == 0 {
                    vectorcraft_doc::cancel::check()?;
                }
                if count > 0 {
                    candidates.push((grid_index, grid, at, count));
                }
            }
        }
        candidates.sort_unstable_by_key(|&(grid_index, _, at, count)| (std::cmp::Reverse(count), grid_index, at));

        let mut remaining = budget;
        for (grid_index, grid, at, _) in candidates {
            if remaining == 0 {
                break;
            }
            vectorcraft_doc::cancel::check()?;
            if let Some(layout) = grid.split_layout(boxes, at, remaining)
                && layout.1 <= remaining
                && let Some(layouts) = layouts.get_mut(grid_index)
            {
                remaining -= layout.1;
                layouts.push((at, layout));
            }
        }
        for layouts in &mut layouts {
            layouts.sort_unstable_by_key(|(at, _)| *at);
        }
        Ok(layouts)
    }

    fn split_layout(&self, boxes: &[[f64; 4]], at: usize, budget: usize) -> Option<SubgridLayout> {
        let cell = self.cells.get(at)?;
        if cell.segments.len() > budget {
            return None;
        }
        let bounds = self.split_bounds(boxes, at, cell)?;
        let indices = cell.segments.iter().map(|&i| i as usize);
        let (subgrid, listed) = Self::layout(bounds, boxes, indices.clone());
        if subgrid.cols * subgrid.rows == 1 {
            return None;
        }
        let all_cells_hold_every_segment = indices.filter_map(|i| boxes.get(i)).all(|&bounds| {
            let (cols, rows) = subgrid.overlap(bounds);
            cols == (0..subgrid.cols) && rows == (0..subgrid.rows)
        });
        (!all_cells_hold_every_segment).then_some((subgrid, listed))
    }

    fn has_split_candidate(&self, boxes: &[[f64; 4]]) -> Result<bool> {
        for (at, cell) in self.cells.iter().enumerate() {
            if at % CANCEL_EVERY == 0 {
                vectorcraft_doc::cancel::check()?;
            }
            if self.split_bounds(boxes, at, cell).is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn split_bounds(&self, boxes: &[[f64; 4]], at: usize, cell: &BrushCell) -> Option<[f64; 4]> {
        if cell.segments.len() <= Self::SUBDIVIDE {
            return None;
        }
        let [x0, y0, x1, y1] = self.bounds;
        let width = self.cell;
        let (cols, rows) = (self.cols, self.rows);
        let edge = |start: f64, end: f64, i: usize, count: usize| {
            if i == count { end } else { (start + i as f64 * width).min(end) }
        };
        let (col, row) = (at % cols, at / cols);
        let bounds @ [left, top, right, bottom] =
            [edge(x0, x1, col, cols), edge(y0, y1, row, rows), edge(x0, x1, col + 1, cols), edge(y0, y1, row + 1, rows)];
        let all_cover_cell = cell
            .segments
            .iter()
            .filter_map(|&i| boxes.get(i as usize))
            .all(|&[x0, y0, x1, y1]| x0 <= left && y0 <= top && x1 >= right && y1 >= bottom);
        (!all_cover_cell).then_some(bounds)
    }

    fn cells_to_subdivide<'a, 'b>(
        &'a mut self,
        mut anchors: &'b mut [Point],
        layouts: SplitLayouts,
    ) -> Result<impl Iterator<Item = (&'a mut BrushCell, SubgridLayout, &'b mut [Point])>> {
        let layout_index = |q| layouts.binary_search_by_key(&self.index(q), |(at, _)| *at).ok();
        // Move eligible anchors to the front and count the anchors for each cell.
        let mut counts = vec![0; layouts.len()];
        let mut kept = 0;
        for i in 0..anchors.len() {
            if i % CANCEL_EVERY == 0 {
                vectorcraft_doc::cancel::check()?;
            }
            if let Some(&q) = anchors.get(i)
                && let Some(index) = layout_index(q)
                && let Some(count) = counts.get_mut(index)
            {
                anchors.swap(i, kept);
                kept += 1;
                *count += 1;
            }
        }

        // Place each anchor in the next open slot for its cell.
        let mut slots: Vec<_> = counts
            .iter()
            .scan(0, |start, &count| {
                let end = *start + count;
                let range = *start..end;
                *start = end;
                Some(range)
            })
            .collect();
        let mut placed = 0;
        for index in 0..slots.len() {
            while let Some(i) = slots.get(index).and_then(|range| range.clone().next()) {
                if placed % CANCEL_EVERY == 0 {
                    vectorcraft_doc::cancel::check()?;
                }
                let Some(&q) = anchors.get(i) else { break };
                let Some(slot) = layout_index(q).and_then(|index| slots.get_mut(index)).and_then(Iterator::next) else { break };
                anchors.swap(i, slot);
                placed += 1;
            }
        }
        let mut cells = self.cells.iter_mut();
        let mut next_cell = 0;
        Ok(layouts.into_iter().zip(counts).filter_map(move |((at, layout), count)| {
            if count == 0 {
                return None;
            }
            let cell = cells.nth(at - next_cell)?;
            next_cell = at + 1;
            let cell_anchors = anchors.split_off_mut(..count)?;
            Some((cell, layout, cell_anchors))
        }))
    }

    fn build_subgrid((mut subgrid, listed): SubgridLayout, boxes: &[[f64; 4]], segments: &[u32], remaining: usize) -> Option<(Self, usize)> {
        if listed > remaining {
            return None;
        }
        subgrid.list(boxes, segments.iter().map(|&i| i as usize));
        Some((subgrid, listed))
    }

    fn contains(&self, q: Point) -> bool {
        let [x0, y0, x1, y1] = self.bounds;
        (x0..=x1).contains(&q.x) && (y0..=y1).contains(&q.y)
    }

    fn index(&self, q: Point) -> usize {
        let [x0, y0, ..] = self.bounds;
        cell_index(q.y, y0, self.cell, self.rows) * self.cols + cell_index(q.x, x0, self.cell, self.cols)
    }

    fn at(&self, q: Point) -> Option<&BrushCell> {
        self.cells.get(self.index(q))
    }
}

impl Brush {
    /// Takes the total anchor count alongside the iterator so callers can stream anchors across paths.
    fn new(pts: &[(Point, f64)], (total, anchors): (usize, impl Iterator<Item = Point> + Clone)) -> Result<Self> {
        let segments: Vec<_> = match pts {
            [only] => vec![(*only, *only)],
            _ => pts.windows(2).filter_map(|w| if let [a, b] = w { Some((*a, *b)) } else { None }).collect(),
        };
        let boxes: Vec<_> = segments.iter().map(|&s| Self::reach(s)).collect();
        let bounds = boxes.iter().fold([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], |[a, b, c, d], &[x0, y0, x1, y1]| {
            [a.min(x0), b.min(y0), c.max(x1), d.max(y1)]
        });
        let (mut grid, listed) = BrushGrid::layout(bounds, &boxes, 0..segments.len());
        grid.list(&boxes, 0..segments.len());
        let budget = |count| 64usize.saturating_mul(segments.len().min(count)).saturating_add(grid.cells.len()).saturating_sub(listed);
        let upper_bound = budget(total);
        if upper_bound == 0 || !grid.has_split_candidate(&boxes)? {
            vectorcraft_doc::cancel::check()?;
            return Ok(Self { segments, grid });
        }
        let mut inside = 0;
        let mut counts = vec![0; grid.cells.len()];
        let first_covers =
            |cell: &BrushCell, q| cell.segments.first().and_then(|&i| segments.get(i as usize)).is_some_and(|&(a, b)| segment_covers(a, b, q));
        for (i, q) in anchors.clone().enumerate() {
            if i % CANCEL_EVERY == 0 {
                vectorcraft_doc::cancel::check()?;
            }
            if grid.contains(q) {
                inside += 1;
                grid.count_anchor(q, &mut counts, |cell| !first_covers(cell, q));
            }
        }
        let remaining = budget(inside);
        let layouts = BrushGrid::split_layouts(&boxes, remaining, [(&grid, counts)])?.pop().unwrap_or_default();
        if layouts.is_empty() {
            vectorcraft_doc::cancel::check()?;
            return Ok(Self { segments, grid });
        }
        let mut candidates = Vec::new();
        for (i, q) in anchors.enumerate() {
            if i % CANCEL_EVERY == 0 {
                vectorcraft_doc::cancel::check()?;
            }
            if grid.contains(q) {
                let at = grid.index(q);
                if layouts.binary_search_by_key(&at, |(at, _)| *at).is_ok() && grid.cells.get(at).is_some_and(|cell| !first_covers(cell, q)) {
                    candidates.push(q);
                }
            }
        }
        grid.subdivide(&boxes, &mut candidates, layouts, remaining)?;
        Ok(Self { segments, grid })
    }

    /// Returns the box `[x0, y0, x1, y1]` holding every point the segment covers, with room for rounding.
    fn reach(((a, ra), (b, rb)): ((Point, f64), (Point, f64))) -> [f64; 4] {
        let r = ra.max(rb);
        let grow = r + 1e-6 * (1.0 + r + a.x.abs().max(a.y.abs()).max(b.x.abs()).max(b.y.abs()));
        [a.x.min(b.x) - grow, a.y.min(b.y) - grow, a.x.max(b.x) + grow, a.y.max(b.y) + grow]
    }

    /// Returns the deepest cell's segment list, or an empty list outside the top grid.
    fn near(&self, q: Point) -> &[u32] {
        if !self.grid.contains(q) {
            return &[];
        }
        let mut grid = &self.grid;
        while let Some(cell) = grid.at(q) {
            let Some(subgrid) = &cell.subgrid else { return &cell.segments };
            grid = subgrid;
        }
        &[]
    }

    /// Returns whether the brush covers `q` and adds the number of segments tried to `tests`.
    fn covers(&self, q: Point, tests: &mut usize) -> bool {
        self.near(q).iter().any(|&i| {
            *tests = tests.saturating_add(1);
            self.segments.get(i as usize).is_some_and(|&(a, b)| segment_covers(a, b, q))
        })
    }
}

/// The anchors of `sp` that go when the brush passes over those marked, removed without refitting
/// the handles beside them: open ends stay, and the subpath keeps two anchors (three closed).
/// Returns the subpath and the original index of each surviving anchor.
fn delete_marked(sp: &SubPath, marked: &[bool]) -> (SubPath, Vec<usize>) {
    let n = sp.anchors.len();
    let min = if sp.closed { 3 } else { 2 };
    let mut left = n.saturating_sub(min);
    let mut out = sp.clone();
    let keep: Vec<bool> = (0..n)
        .map(|i| {
            let end = !sp.closed && (i == 0 || i + 1 == n);
            let go = !end && left > 0 && marked.get(i).copied().unwrap_or(false);
            left -= usize::from(go);
            !go
        })
        .collect();
    let mut it = keep.iter();
    out.anchors.retain(|_| it.next().copied().unwrap_or(true));
    let origin = keep.iter().enumerate().filter_map(|(i, &keep)| keep.then_some(i)).collect();
    (out, origin)
}

fn erase(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.erase";
    let diameter = number_or(p, "diameter", 20.0, C)?;
    if !(0.1..=MAX_DIAMETER).contains(&diameter) {
        return Err(bad(C, "`diameter` must be from 0.1 to 2500 pt"));
    }
    let tolerance = number_or(p, "tolerance", ERASE_TOLERANCE, C)?;
    if !(1.0..=100.0).contains(&tolerance) {
        return Err(bad(C, "`tolerance` must be from 1 to 100"));
    }
    let (ignore, plain) = (switch_or(p, "ignoreTolerance", false, C)?, switch_or(p, "plain", false, C)?);
    let pts = stroke(p, diameter / 2.0, C)?;
    let roots = checked_ids_or_selection(s, p, C)?;
    let d = &s.doc()?.doc;
    let ids = paths_under(d, &roots);
    let paths: Vec<(NodeId, &PathData)> = ids.iter().filter_map(|id| Some((*id, d.node(*id)?.path_data()?))).collect();
    let total = check_size(paths.iter().map(|(_, p)| *p), C)?;
    let anchors = paths.iter().flat_map(|(_, p)| p.subpaths.iter()).flat_map(|sp| sp.anchors.iter()).map(|a| a.p);
    let tol = if ignore { f64::INFINITY } else { tolerance * po::PT_PER_TOLERANCE };
    vectorcraft_doc::cancel::check()?;
    let brush = Brush::new(&pts, (total, anchors))?;
    let (mut tests, mut next_check) = (0usize, CANCEL_EVERY);
    let mut removed = 0;
    let mut changed = vec![];
    for (id, path) in paths {
        let mut key = s.doc()?.selection.key_anchor.filter(|(k, _)| *k == id).map(|(_, r)| r);
        let mut subs = Vec::with_capacity(path.subpaths.len());
        for (si, sp) in path.subpaths.iter().enumerate() {
            vectorcraft_doc::cancel::check()?;
            let mut marked = Vec::with_capacity(sp.anchors.len());
            for a in &sp.anchors {
                // Each anchor counts as one test too, so anchors far from the brush reach a check.
                tests = tests.saturating_add(1);
                if tests >= next_check {
                    vectorcraft_doc::cancel::check()?;
                    next_check = tests.saturating_add(CANCEL_EVERY);
                }
                marked.push(brush.covers(a.p, &mut tests));
                if tests > MAX_BRUSH_TESTS {
                    return Err(bad(C, "the stroke passes over too many anchors to erase at once; use a shorter stroke or fewer paths"));
                }
            }
            if !marked.contains(&true) {
                subs.push(sp.clone());
                continue;
            }
            let (out, origin) =
                if plain { delete_marked(sp, &marked) } else { po::keep_shape::simplify_anchors_keep_shape_with_origin(sp, tol, &marked) };
            if let Some((sub, ai)) = key
                && sub == si
            {
                key = origin.iter().position(|&old| old == ai).map(|i| (si, i));
            }
            subs.push(out);
        }
        let np = PathData::new(subs);
        if np != *path {
            removed += path.anchor_count().saturating_sub(np.anchor_count());
            changed.push((id, np, key));
        }
    }
    vectorcraft_doc::cancel::check()?;
    edit_whole(s, "Anchor Eraser Brush", changed)?;
    Ok(json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "removed": removed }))
}

/// Replace paths with the new data given, as one step (none when there is nothing to change); each
/// is selected whole, with its key anchor at the given index, or cleared when no index is given.
fn edit_whole(s: &mut Session, label: &str, changed: Vec<(NodeId, PathData, Option<AnchorRef>)>) -> Result<()> {
    if changed.is_empty() {
        return Ok(());
    }
    s.edit(label, |d, sel| {
        for (id, np, key) in changed {
            sel.anchors.remove(&id);
            sel.segments.remove(&id);
            sel.renumber_key_anchor(id, |_| key);
            set_path(d, id, np);
        }
        Ok(())
    })
}

// ---------- Extend Path ----------

/// The subpath a request names: (path id, subpath index, its data).
fn named_subpath(s: &Session, p: &Value, cmd: &str) -> Result<(NodeId, usize, SubPath)> {
    let id = checked_id(s, p.get("id").unwrap_or(&Value::Null), cmd)?;
    let si = usize_opt(p, "subpath", cmd)?.unwrap_or(0);
    let d = &s.doc()?.doc;
    if !d.is_editable(id) {
        return Err(bad(cmd, "the path is locked or hidden"));
    }
    let path = d.node(id).and_then(|n| n.path_data()).ok_or_else(|| bad(cmd, "`id` is not a path"))?;
    let sp = path.subpaths.get(si).ok_or_else(|| bad(cmd, "no such subpath"))?;
    Ok((id, si, sp.clone()))
}

/// Put `new` in place of the subpath `old` (from [`named_subpath`]) as one step labelled `label`
/// (none when it is the same), with what Keep Shared Points Together moves too; the path's direct
/// selection goes, and `key` maps its key anchor's old index to its new index, or clears it with
/// `None`. Keys on other subpaths keep their indices.
fn set_subpath(
    s: &mut Session,
    label: &str,
    (id, si, old): (NodeId, usize, SubPath),
    new: SubPath,
    key: impl FnOnce(usize) -> Option<usize>,
) -> Result<()> {
    if new == old {
        return Ok(());
    }
    let st = s.doc()?;
    let path = st.doc.node(id).and_then(|n| n.path_data()).ok_or(EngineError::NoNode(id))?;
    let mut np = path.clone();
    if let Some(slot) = np.subpaths.get_mut(si) {
        *slot = new;
    }
    let shared = shared_edge::shared_points(s, [(id, &np)])?;
    s.edit(label, |d, sel| {
        sel.anchors.remove(&id);
        sel.segments.remove(&id);
        sel.renumber_key_anchor(id, |(sub, ai)| if sub == si { key(ai).map(|ai| (si, ai)) } else { Some((sub, ai)) });
        set_path(d, id, np);
        shared_edge::move_shared(d, shared);
        Ok(())
    })
}

fn extend(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.extend";
    let (id, si, sp) = named_subpath(s, p, C)?;
    if sp.closed || sp.anchors.len() < 2 {
        return Err(bad(C, "the subpath has no ends to extend (it is closed or a single point)"));
    }
    let at_start = match text_param(p, "end", C)? {
        Some("start") => true,
        Some("end") => false,
        _ => return Err(bad(C, "`end` must be \"start\" or \"end\"")),
    };
    let mode = match text_param(p, "mode", C)? {
        None => pt::ExtendMode::Straight,
        Some(m) => pt::ExtendMode::parse(m).ok_or_else(|| bad(C, "`mode` must be \"straight\", \"bezier\" or \"arc\""))?,
    };
    let length = match (p.get("to").filter(|v| !v.is_null()), p.get("length").filter(|v| !v.is_null())) {
        (Some(to), None) => {
            let [x, y] = finite_numbers::<2>(to).ok_or_else(|| bad(C, "`to` must be [x, y]"))?;
            pt::extend_length_to(&sp, at_start, Point::new(x, y), mode).ok_or_else(|| bad(C, "the path can't be extended"))?
        }
        (None, Some(_)) => number_or(p, "length", 0.0, C)?,
        _ => return Err(bad(C, "give `length` or `to`")),
    };
    if !length.is_finite() || length.abs() > MAX_EXTEND {
        return Err(bad(C, "`length` must be a number of at most 1000000 pt either way"));
    }
    let new = pt::extend_open(&sp, at_start, length, mode).ok_or_else(|| bad(C, "the path is too short to shorten that much"))?;
    let (before, after) = (sp.anchors.len(), new.anchors.len());
    // Shortening removes the anchors beyond the cut, including the cut end unless it lands on
    // an original anchor. A positive extension keeps every anchor, even when its end moves.
    let point = |sp: &SubPath, i: Option<usize>| i.and_then(|i| sp.anchors.get(i)).map(|a| a.p);
    let cut_end_stays = length < 0.0
        && if at_start {
            point(&sp, before.checked_sub(after)).is_some_and(|p| Some(p) == point(&new, Some(0)))
        } else {
            point(&sp, after.checked_sub(1)).is_some_and(|p| Some(p) == point(&new, after.checked_sub(1)))
        };
    set_subpath(s, "Extend Path", (id, si, sp), new, |ai| {
        if length >= 0.0 {
            Some(ai + if at_start { after.saturating_sub(before) } else { 0 })
        } else if at_start {
            ai.checked_sub(before.saturating_sub(after)).filter(|&i| i != 0 || cut_end_stays)
        } else {
            (ai < after && (ai + 1 < after || cut_end_stays)).then_some(ai)
        }
    })?;
    Ok(json!({ "id": id.0, "length": length }))
}

// ---------- Slide Anchor Along Path ----------

fn slide_anchor(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.slideAnchor";
    let (id, si, sp) = named_subpath(s, p, C)?;
    let anchor = usize_opt(p, "anchor", C)?.ok_or_else(|| bad(C, "give `anchor`, the index of the anchor to slide"))?;
    let t = number_or(p, "t", f64::NAN, C)?;
    if t.is_nan() || t.abs() > pt::MAX_SLIDE {
        return Err(bad(C, "`t` must be a number from -0.98 to 0.98"));
    }
    let (new, strayed) =
        pt::slide_anchor(&sp, anchor, t).ok_or_else(|| bad(C, "that anchor can't slide: an end of an open path has nowhere to go"))?;
    set_subpath(s, "Slide Anchor Along Path", (id, si, sp), new, Some)?;
    Ok(json!({ "id": id.0, "strayed": strayed }))
}

// ---------- Measure & Inspect ----------

fn polar(h: Option<(f64, f64)>) -> Value {
    h.map_or(Value::Null, |(length, angle)| json!({ "length": length, "angle": angle }))
}

fn inspect(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.inspect";
    let id = checked_id(s, p.get("id").unwrap_or(&Value::Null), C)?;
    let (x, y) = (number_or(p, "x", f64::NAN, C)?, number_or(p, "y", f64::NAN, C)?);
    let tolerance = number_or(p, "tolerance", 3.0, C)?;
    if !(x.is_finite() && y.is_finite() && tolerance >= 0.0 && tolerance.is_finite()) {
        return Err(bad(C, "give `x` and `y` (and a `tolerance` of 0 or more)"));
    }
    let path = s.doc()?.doc.node(id).and_then(|n| n.path_data()).ok_or_else(|| bad(C, "`id` is not a path"))?;
    let i = pt::inspect(path, Point::new(x, y), tolerance).ok_or_else(|| bad(C, "the path has no segments to measure"))?;
    let anchor = i.anchor.map(|a| {
        json!({ "index": a.index, "x": a.p.x, "y": a.p.y, "smooth": a.smooth, "angle": a.angle, "in": polar(a.handle_in), "out": polar(a.handle_out) })
    });
    Ok(json!({
        "subpath": i.subpath, "closed": i.closed, "anchors": i.anchors, "length": i.length, "area": i.area,
        "segment": i.segment, "t": i.t, "point": [i.point.x, i.point.y], "segmentLength": i.segment_length,
        "tangent": i.tangent, "radius": i.radius, "anchor": anchor,
    }))
}

// ---------- Anchor Inspector ----------

/// The anchors the Anchor Inspector acts on, per path: each path's direct-selected anchors, or
/// every anchor of a path selected whole (with `whole`), keyed by subpath.
type Picked = Vec<(NodeId, BTreeMap<usize, BTreeSet<usize>>)>;

/// The selected anchors ([`Picked`]); `whole` counts the anchors of paths selected whole.
fn picked_anchors(s: &Session, whole: bool) -> Result<Picked> {
    let st = s.doc()?;
    let (d, sel) = (&st.doc, &st.selection);
    let roots = super::super::edit::selected_roots(s)?;
    let mut out = vec![];
    for id in paths_under(d, &roots) {
        let Some(path) = d.node(id).and_then(|n| n.path_data()) else {
            continue;
        };
        let refs: Vec<AnchorRef> = match sel.anchors.get(&id).filter(|a| !a.is_empty()) {
            Some(set) => set.iter().copied().collect(),
            None if whole => path.anchors().map(|(si, ai, _)| (si, ai)).collect(),
            None => continue,
        };
        let mut by_sub: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        for (si, ai) in refs.into_iter().filter(|(si, ai)| path.subpaths.get(*si).is_some_and(|sp| *ai < sp.anchors.len())) {
            by_sub.entry(si).or_default().insert(ai);
        }
        if !by_sub.is_empty() {
            out.push((id, by_sub));
        }
    }
    Ok(out)
}

/// Edit each selected anchor ([`picked_anchors`]) in place with `f` (true when it changed one), as
/// one step labelled `label`; the selection stays. → how many anchors changed.
fn edit_anchors(s: &mut Session, label: &str, cmd: &str, f: impl Fn(&mut SubPath, usize) -> bool) -> Result<usize> {
    let picked = picked_anchors(s, true)?;
    if picked.is_empty() {
        return Err(bad(cmd, "select paths or anchor points"));
    }
    let d = &s.doc()?.doc;
    check_size(picked.iter().filter_map(|(id, _)| d.node(*id)?.path_data()), cmd)?;
    let mut count = 0;
    let mut changed = vec![];
    for (id, by_sub) in &picked {
        let Some(mut np) = d.node(*id).and_then(|n| n.path_data()).cloned() else {
            continue;
        };
        let before = count;
        for (si, anchors) in by_sub {
            let Some(sp) = np.subpaths.get_mut(*si) else {
                continue;
            };
            count += anchors.iter().filter(|&&i| f(sp, i)).count();
        }
        if count > before {
            changed.push((*id, np));
        }
    }
    if !changed.is_empty() {
        let shared = shared_edge::shared_points(s, changed.iter().map(|(id, np)| (*id, np)))?;
        s.edit(label, |d, _| {
            for (id, np) in changed {
                set_path(d, id, np);
            }
            shared_edge::move_shared(d, shared);
            Ok(())
        })?;
    }
    Ok(count)
}

/// A smoothing `ratio` param (default [`pt::SMOOTH_RATIO`]).
pub(super) fn ratio(p: &Value, cmd: &str) -> Result<f64> {
    let r = number_or(p, "ratio", pt::SMOOTH_RATIO, cmd)?;
    let (lo, hi) = pt::SMOOTH_RATIO_RANGE;
    if !(lo..=hi).contains(&r) {
        return Err(bad(cmd, "`ratio` must be from 0.1 to 0.5"));
    }
    Ok(r)
}

fn smooth(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.smooth";
    let r = ratio(p, C)?;
    let n = edit_anchors(s, "Make Smooth", C, |sp, i| pt::auto_smooth(sp, i, r))?;
    Ok(json!({ "anchors": n }))
}

fn corner(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.corner";
    let retract = switch_or(p, "retract", true, C)?;
    let n = edit_anchors(s, "Make Corner", C, |sp, i| pt::make_corner(sp, i, retract))?;
    Ok(json!({ "anchors": n }))
}

fn equalize(s: &mut Session, _: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.equalize";
    let n = edit_anchors(s, "Equalize Handles", C, pt::equalize_handles)?;
    Ok(json!({ "anchors": n }))
}

/// A number param that is given, finite, and (with `range`) inside it.
fn given(p: &Value, key: &str, range: Option<(f64, f64)>, cmd: &str) -> Result<Option<f64>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let x = v.as_f64().filter(|x| x.is_finite()).ok_or_else(|| bad(cmd, format!("`{key}` must be a number")))?;
            match range {
                Some((lo, hi)) if !(lo..=hi).contains(&x) => Err(bad(cmd, format!("`{key}` must be from {lo} to {hi}"))),
                _ => Ok(Some(x)),
            }
        }
    }
}

fn set_anchor(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.setAnchor";
    const LIMIT: Option<(f64, f64)> = Some((-1e7, 1e7));
    // A position goes as far out as an infinite canvas allows.
    let reach = crate::coord_limit().max(1e7);
    let (x, y) = (given(p, "x", Some((-reach, reach)), C)?, given(p, "y", Some((-reach, reach)), C)?);
    let lengths = [given(p, "inLength", Some((0.0, 1e7)), C)?, given(p, "outLength", Some((0.0, 1e7)), C)?];
    let angles = [given(p, "inAngle", LIMIT, C)?, given(p, "outAngle", LIMIT, C)?];
    if [x, y].iter().chain(&lengths).chain(&angles).all(Option::is_none) {
        return Err(bad(C, "give x, y, or a handle's length or angle"));
    }
    let n = edit_anchors(s, "Set Anchor", C, |sp, i| {
        let Some(a) = sp.anchors.get_mut(i) else {
            return false;
        };
        let before = *a;
        let to = Point::new(x.unwrap_or(a.p.x), y.unwrap_or(a.p.y));
        a.translate(to - a.p);
        for (out, (len, ang)) in [false, true].into_iter().zip(lengths.into_iter().zip(angles)) {
            if len.is_none() && ang.is_none() {
                continue;
            }
            let h = if out { a.h_out } else { a.h_in };
            let (l0, a0) = pt::handle_polar(a.p, h).unwrap_or((0.0, if out { 0.0 } else { 180.0 }));
            let (l, deg) = (len.unwrap_or(l0), ang.unwrap_or(a0));
            // A length alone keeps a smooth anchor's other handle where it is; an angle turns it too.
            let other = if out { a.h_in } else { a.h_out };
            a.set_handle(out, pt::handle_at(a.p, l, deg), false);
            if ang.is_none() {
                if out { a.h_in = other } else { a.h_out = other }
            }
        }
        *a != before
    })?;
    Ok(json!({ "anchors": n }))
}

fn remove_keep_shape(s: &mut Session, _: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.removeKeepShape";
    let picked = picked_anchors(s, false)?;
    if picked.is_empty() {
        return Err(bad(C, "direct-select the anchor points to remove"));
    }
    let d = &s.doc()?.doc;
    check_size(picked.iter().filter_map(|(id, _)| d.node(*id)?.path_data()), C)?;
    let mut removed = 0;
    let mut changed = vec![];
    for (id, by_sub) in &picked {
        let Some(mut np) = d.node(*id).and_then(|n| n.path_data()).cloned() else {
            continue;
        };
        let mut key = s.doc()?.selection.key_anchor.filter(|(k, _)| k == id).map(|(_, r)| r);
        for (si, anchors) in by_sub {
            let Some(sp) = np.subpaths.get_mut(*si) else {
                continue;
            };
            // From the last back, so the indexes left stay right.
            for &i in anchors.iter().rev() {
                if let Some((out, _)) = po::remove_anchor_keep_shape(sp, i) {
                    key = key.and_then(|(sub, ai)| {
                        if sub != *si {
                            Some((sub, ai))
                        } else if ai == i {
                            None
                        } else {
                            Some((sub, ai - usize::from(ai > i)))
                        }
                    });
                    *sp = out;
                    removed += 1;
                }
            }
        }
        if np != *d.node(*id).and_then(|n| n.path_data()).ok_or(EngineError::NoNode(*id))? {
            changed.push((*id, np, key));
        }
    }
    edit_whole(s, "Remove Points, Keep Shape", changed)?;
    Ok(json!({ "removed": removed }))
}

/// The segments of subpath `si` (`sp`) picked: the direct-selected segments `segments` of its
/// path, else those between two of its selected `anchors`.
fn picked_segments(segments: Option<&BTreeSet<(usize, usize)>>, si: usize, sp: &SubPath, anchors: &BTreeSet<usize>) -> BTreeSet<usize> {
    let n = sp.anchors.len().max(1);
    match segments.filter(|set| !set.is_empty()) {
        Some(set) => super::super::path::subpath_refs(set, si).collect(),
        None => (0..sp.segment_count()).filter(|k| anchors.contains(k) && anchors.contains(&((k + 1) % n))).collect(),
    }
}

fn add_points(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.addPoints";
    let count = number_or(p, "count", 1.0, C)?;
    if !(1.0..=MAX_ADD as f64).contains(&count) || count.fract() != 0.0 {
        return Err(bad(C, "`count` must be a whole number from 1 to 100"));
    }
    let picked = picked_anchors(s, true)?;
    let st = s.doc()?;
    let d = &st.doc;
    check_size(picked.iter().filter_map(|(id, _)| d.node(*id)?.path_data()), C)?;
    let mut added = 0;
    let mut changed = vec![];
    for (id, by_sub) in &picked {
        let Some(path) = d.node(*id).and_then(|n| n.path_data()) else {
            continue;
        };
        let mut np = path.clone();
        let mut key = st.selection.key_anchor.filter(|(k, _)| k == id).map(|(_, r)| r);
        for (si, sp) in np.subpaths.iter_mut().enumerate() {
            let Some(anchors) = by_sub.get(&si) else {
                continue;
            };
            let segs = picked_segments(st.selection.segments.get(id), si, sp, anchors);
            let (out, marks) = pt::add_points(sp, Some(&segs), count as usize);
            if let Some((sub, ai)) = &mut key
                && *sub == si
            {
                // Each inserted index at or before the key pushes it one place farther along.
                for &index in &marks {
                    if index > *ai {
                        break;
                    }
                    *ai += 1;
                }
            }
            added += marks.len();
            *sp = out;
        }
        if np != *path {
            changed.push((*id, np, key));
        }
    }
    if added == 0 {
        return Err(bad(C, "select segments, or paths, to add points to"));
    }
    edit_whole(s, "Add Points to Segments", changed)?;
    Ok(json!({ "added": added }))
}

pub(super) fn close(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.close";
    let mode = match text_param(p, "mode", C)? {
        None => pt::CloseMode::Handles,
        Some(m) => pt::CloseMode::parse(m).ok_or_else(|| bad(C, "`mode` must be \"handles\", \"straight\" or \"smooth\""))?,
    };
    let r = ratio(p, C)?;
    let roots = super::super::edit::selected_roots(s)?;
    let d = &s.doc()?.doc;
    let mut closed = 0;
    let mut changed = vec![];
    for id in paths_under(d, &roots) {
        let Some(path) = d.node(id).and_then(|n| n.path_data()) else {
            continue;
        };
        let mut np = path.clone();
        let n = np.subpaths.iter_mut().map(|sp| pt::close(sp, mode, r)).filter(|c| *c).count();
        if n > 0 {
            closed += n;
            changed.push((id, np));
        }
    }
    if changed.is_empty() {
        return Err(bad(C, "select open paths to close"));
    }
    s.edit("Close Path", |d, _| {
        for (id, np) in changed {
            set_path(d, id, np);
        }
        Ok(())
    })?;
    Ok(json!({ "closed": closed }))
}

// ---------- Split / Add Points at Crossings ----------

/// The crossing places `on` of one path, as `(segment, t)` for each of its `subpaths` subpaths in
/// the order they come in `on`. A place on a subpath past the last is left out.
fn places_by_subpath(on: &[(usize, usize, f64)], subpaths: usize) -> Vec<Vec<(usize, f64)>> {
    let mut by_sub = vec![vec![]; subpaths];
    for &(si, seg, t) in on {
        if let Some(here) = by_sub.get_mut(si) {
            here.push((seg, t));
        }
    }
    by_sub
}

fn crossings(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.crossings";
    let (cut, self_crossings) = (switch_or(p, "cut", false, C)?, switch_or(p, "selfCrossings", false, C)?);
    let roots = checked_ids_or_selection(s, p, C)?;
    let d = &s.doc()?.doc;
    let ids = paths_under(d, &roots);
    let paths: Vec<&PathData> = ids.iter().filter_map(|id| d.node(*id)?.path_data()).collect();
    if paths.len() != ids.len() {
        return Err(EngineError::Other("Add Points at Crossings: a path went missing".into()));
    }
    let places = pt::crossings(&paths, self_crossings)
        .ok_or_else(|| bad(C, "the paths are too many or too tangled to find where they cross (at most 10000 segments)"))?;
    let mut count = 0;
    // Each crossed path keeps its new subpaths, crossing anchors, and old anchor indices mapped per subpath.
    struct ChangedPath {
        id: NodeId,
        subs: Vec<SubPath>,
        marks: Vec<BTreeSet<usize>>,
        moved: Vec<Vec<usize>>,
    }
    let mut changed = vec![];
    for ((id, path), on) in ids.iter().zip(&paths).zip(places) {
        if on.is_empty() {
            continue;
        }
        let mut subs = vec![];
        let mut marks = vec![];
        let mut moved = vec![];
        for (sp, here) in path.subpaths.iter().zip(places_by_subpath(&on, path.subpaths.len())) {
            let (out, m, map) = pt::insert_at_mapped(sp, &here);
            count += m.len();
            subs.push(out);
            marks.push(m);
            moved.push(map);
        }
        changed.push(ChangedPath { id: *id, subs, marks, moved });
    }
    if changed.is_empty() {
        return Ok(json!({ "ids": [], "crossings": 0 }));
    }
    let label = if cut { "Split at Crossings" } else { "Add Points at Crossings" };
    let out = s.edit(label, |d, sel| {
        let mut all = vec![];
        let mut beside = Beside::replacing(d, &changed.iter().map(|p| p.id).collect::<Vec<_>>());
        for ChangedPath { id, subs, marks, moved } in changed {
            if !cut {
                sel.renumber_key_anchor(id, |(si, ai)| moved.get(si)?.get(ai).copied().map(|ai| (si, ai)));
                sel.anchors.remove(&id);
                sel.segments.remove(&id);
                set_path(d, id, PathData::new(subs));
                all.push(id);
                continue;
            }
            let mut pieces: Vec<SubPath> = vec![];
            let mut from = vec![];
            for (si, (sp, m)) in subs.iter().zip(&marks).enumerate() {
                pieces.extend(sp.cut_at(m));
                from.resize(pieces.len(), si);
            }
            // A path of one subpath becomes a path per piece; the pieces of a compound shape, and of
            // a key of a blend, stay its subpaths.
            let one = subs.len() == 1;
            let pieces: Vec<PathData> =
                if one { pieces_in_place(d, id, pieces.into_iter().map(PathData::single).collect()) } else { vec![PathData::new(pieces)] };
            let spot = key_on(sel, id).and_then(|r| anchor_in_pieces(d.node(id)?.path_data()?, r, &pieces, &from));
            sel.select_path_whole(id);
            if one {
                let made = replace_with_pieces(d, &mut beside, id, pieces)?;
                if let Some((n, r)) = spot {
                    sel.key_anchor = made.get(n).map(|id| (*id, r));
                }
                for n in &made {
                    if !sel.contains(*n) {
                        sel.add(*n);
                    }
                }
                all.extend(made);
            } else if let Some(piece) = pieces.into_iter().next() {
                set_path(d, id, piece);
                if let Some((_, r)) = spot {
                    sel.key_anchor = Some((id, r));
                }
                all.push(id);
            }
        }
        beside.finish(d)?;
        Ok(all)
    })?;
    Ok(json!({ "ids": out.iter().map(|i| i.0).collect::<Vec<_>>(), "crossings": count }))
}

// ---------- Divide into Dashes ----------

fn divide_dashes(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.divideDashes";
    let spec = pt::DashSpec {
        dash: given(p, "dash", Some((0.01, 1e6)), C)?.unwrap_or(10.0),
        gap: given(p, "gap", Some((0.0, 1e6)), C)?.unwrap_or(0.0),
        fit: switch_or(p, "fit", false, C)?,
    };
    let remove_gaps = switch_or(p, "removeGaps", true, C)?;
    let picked = picked_anchors(s, true)?;
    let st = s.doc()?;
    let d = &st.doc;
    check_size(picked.iter().filter_map(|(id, _)| d.node(*id)?.path_data()), C)?;
    let (mut made, mut dashes) = (0, 0);
    // Each path divided: what stays of it (the subpaths not divided, as one path) and its pieces.
    let mut changed: Vec<(NodeId, Vec<PathData>)> = vec![];
    for (id, by_sub) in &picked {
        let Some(path) = d.node(*id).and_then(|n| n.path_data()) else {
            continue;
        };
        let (mut kept, mut pieces) = (vec![], vec![]);
        for (si, sp) in path.subpaths.iter().enumerate() {
            let segs = by_sub.get(&si).map(|anchors| picked_segments(st.selection.segments.get(id), si, sp, anchors)).unwrap_or_default();
            if segs.is_empty() {
                kept.push(sp.clone());
                continue;
            }
            let only = (segs.len() < sp.segment_count()).then_some(&segs);
            let out = pt::divide_dashes(sp, only, spec, MAX_PIECES.saturating_sub(made)).ok_or_else(|| {
                bad(C, "that makes too many pieces (at most 100000) or dash steps: simplify the dash pattern or make the dashes longer")
            })?;
            made += out.len();
            for (piece, kind) in out.into_iter().filter(|(_, k)| !(remove_gaps && *k == pt::Piece::Gap)) {
                dashes += usize::from(kind == pt::Piece::Dash);
                pieces.push(PathData::single(piece));
            }
        }
        if !pieces.is_empty() {
            changed.push((*id, (!kept.is_empty()).then(|| PathData::new(kept)).into_iter().chain(pieces).collect()));
        }
    }
    if changed.is_empty() {
        return Err(bad(C, "select paths, or segments, to divide"));
    }
    let ids = s.edit("Divide into Dashes", |d, sel| {
        let mut all = vec![];
        let mut beside = Beside::replacing(d, &changed.iter().map(|(id, _)| *id).collect::<Vec<_>>());
        for (id, pieces) in changed {
            all.extend(replace_with_pieces(d, &mut beside, id, pieces)?);
        }
        beside.finish(d)?;
        // The pieces join the objects selected (whole, in one go: there may be many).
        let before = std::mem::take(&mut sel.objects);
        sel.set(before.into_iter().chain(all.iter().copied()));
        Ok(all)
    })?;
    Ok(json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "dashes": dashes }))
}

// ---------- Expand Dashes into Paths ----------

/// The paths and compound paths under `roots` whose top stroke is dashed: a compound path's
/// members stand for it, which holds their paint. Clipping paths are left alone.
fn dashed_paths(d: &Document, roots: &[NodeId]) -> Vec<NodeId> {
    let editable = d.editable();
    let mut seen = BTreeSet::new();
    let mut out = vec![];
    for id in paths_under(d, roots) {
        let compound = d.parent_of(id).and_then(|p| d.node(p)).filter(|p| matches!(p.kind, NodeKind::Compound { .. }));
        let Some(n) = compound.or_else(|| d.node(id)) else {
            continue;
        };
        let dashed = n.appearance.stroke().and_then(|st| st.dash.as_ref()).is_some_and(|dash| dash.is_dashed());
        if dashed && !matches!(n.kind, NodeKind::Path { clipping: true, .. }) && editable(n.id) && seen.insert(n.id) {
            out.push(n.id);
        }
    }
    out
}

fn expand_dashes(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.expandDashes";
    let too_many = || bad(C, "that makes too many pieces (at most 100000) or dash steps: simplify the dash pattern or make the dashes longer");
    let roots = checked_ids_or_selection(s, p, C)?;
    let d = &s.doc()?.doc;
    // Each dashed path and its dashes, as the canvas draws them.
    let mut changed: Vec<(NodeId, Vec<SubPath>)> = vec![];
    let mut count = 0;
    for id in dashed_paths(d, &roots) {
        let Some(n) = d.node(id) else { continue };
        let (Some(st), Some(bp)) = (n.appearance.stroke(), n.stroke_path()) else {
            continue;
        };
        let Some(dash) = &st.dash else { continue };
        // The line the stroke draws: the path, its ends trimmed under any arrowheads.
        let line = vectorcraft_render::effects::stroke::stroke_pieces(&bp, st).line;
        // A pattern too fine to draw is drawn solid: it has too many dashes to expand.
        let dashed = vectorcraft_render::effects::stroke::dash(&line, dash).ok_or_else(too_many)?;
        let mut pieces = PathData::from_bezpath(&dashed.path).subpaths;
        // A dot paints its cap; a path that stays on its point is drawn so too. Under a butt cap it
        // paints nothing.
        if st.cap != LineCap::Butt {
            pieces.extend(dashed.dots.iter().map(|dot| SubPath::polyline(&[dot.at, dot.at], false)));
        }
        count += pieces.len();
        if count > MAX_PIECES {
            return Err(too_many());
        }
        if !pieces.is_empty() {
            changed.push((id, pieces));
        }
    }
    if changed.is_empty() {
        return Err(bad(C, "select paths with dashed strokes to expand"));
    }
    let dashes: usize = changed.iter().map(|(_, pieces)| pieces.len()).sum();
    let ids = s.edit("Expand Dashes into Paths", |d, sel| {
        let mut all = vec![];
        let mut beside = Beside::replacing(d, &changed.iter().map(|(id, _)| *id).collect::<Vec<_>>());
        for (id, pieces) in changed {
            let n = d.node(id).cloned().ok_or(EngineError::NoNode(id))?;
            let (NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. }) = &n.kind else { continue };
            let rule = *rule;
            let filled = |i: &AppearanceItem| matches!(i, AppearanceItem::Fill(f) if f.visible && !f.paint.is_none());
            // The dashes: open paths with the strokes (the top one's dashes and arrowheads off).
            let mut look = Appearance::clone(&n.appearance);
            look.items.retain(|i| !matches!(i, AppearanceItem::Fill(_)));
            if let Some(st) = look.stroke_mut() {
                (st.dash, st.start_arrow, st.end_arrow) = (None, None, None);
            }
            let mut dash = n.clone();
            dash.kind = NodeKind::Path { path: PathData::default(), rule, live: None, clipping: false, guide: false };
            dash.appearance = look.into();
            // The fills stay on the path, below its dashes; without fills it goes.
            let mut parts = vec![];
            if n.appearance.items.iter().any(filled) {
                let mut fill = n.clone();
                let mut look = Appearance::clone(&n.appearance);
                look.items.retain(filled);
                fill.appearance = look.into();
                parts.push(fill);
            }
            let mut dash_ids = vec![];
            for sp in pieces {
                let mut piece = d.reid(&dash);
                if let NodeKind::Path { path, .. } = &mut piece.kind {
                    *path = PathData::single(sp);
                }
                dash_ids.push(piece.id);
                parts.push(piece);
            }
            let parts = as_one_key(d, id, parts);
            // The dashes of a key of a blend can be one path, with the key's id.
            match &parts[..] {
                [one] if one.id == id => all.push(id),
                _ => all.extend(dash_ids),
            }
            beside.put(d, id, parts)?;
        }
        beside.finish(d)?;
        // The dashes join the objects selected (whole, in one go: there may be many).
        let before = std::mem::take(&mut sel.objects);
        sel.set(before.into_iter().filter(|id| d.node(*id).is_some()).chain(all.iter().copied()));
        Ok(all)
    })?;
    Ok(json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "dashes": dashes }))
}
