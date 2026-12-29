//! Path tools: the Anchor Eraser Brush, the paths under objects, and dashes.

pub mod bounding;
pub mod bridge;
pub mod centerline;
pub mod corners;
pub mod tangents;
#[cfg(test)]
mod tests;
pub mod trim;

use std::collections::BTreeSet;

use craft_geom::{PathData, Point, SubPath};
use serde_json::Value;
use vectorcraft_doc::{AnchorRef, Document, NodeId, NodeKind};
use vectorcraft_engine_base::Result;
use vectorcraft_engine_base::params::{bad, finite_numbers};
use vectorcraft_tools::addons::box3d::CustomShape;

/// Most points one brush stroke carries.
const MAX_STROKE_POINTS: usize = 100_000;
/// The tests after which an Anchor Eraser Brush stroke is refused, counted after each anchor: one
/// per anchor, and one per brush segment that [`Brush`] lists near an anchor and that is tried
/// against it.
pub const MAX_BRUSH_TESTS: usize = 100_000_000;
/// Tests the Anchor Eraser Brush makes before it checks for a cancel again, at the next anchor.
pub const CANCEL_EVERY: usize = 65_536;
/// The narrowest a brush gets at the lightest pen pressure (pt).
const MIN_RADIUS: f64 = 0.05;

/// Where anchor `(si, ai)` of `path` comes among `pieces`, the paths that take its place: the index
/// of the piece, and the anchor of that piece. `from` gives, for each subpath of the pieces in
/// turn, the subpath of `path` it was cut from. An anchor of a cut subpath is found by its point,
/// among the ones there in the same order; `None` when the pieces have more anchors there, or
/// fewer, or when a closed subpath, which a cut may start elsewhere, has more than one there.
pub fn anchor_in_pieces(path: &PathData, (si, ai): AnchorRef, pieces: &[PathData], from: &[usize]) -> Option<(usize, AnchorRef)> {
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
pub fn paths_under(d: &Document, roots: &[NodeId]) -> Vec<NodeId> {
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
pub fn set_path(d: &mut Document, id: NodeId, np: PathData) {
    let Some(n) = d.node_mut(id) else { return };
    CustomShape::anchors_edited(n);
    if let NodeKind::Path { path, live, .. } = &mut n.kind {
        *path = np;
        *live = None;
    }
}

// ---------- Anchor Eraser Brush ----------

/// The brush's points (with the radius each has), from `points`.
pub fn stroke(p: &Value, radius: f64, cmd: &str) -> Result<Vec<(Point, f64)>> {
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
pub struct Brush {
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
    pub fn new(pts: &[(Point, f64)], (total, anchors): (usize, impl Iterator<Item = Point> + Clone)) -> Result<Self> {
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
    pub fn covers(&self, q: Point, tests: &mut usize) -> bool {
        self.near(q).iter().any(|&i| {
            *tests = tests.saturating_add(1);
            self.segments.get(i as usize).is_some_and(|&(a, b)| segment_covers(a, b, q))
        })
    }
}

/// The anchors of `sp` that go when the brush passes over those marked, removed without refitting
/// the handles beside them: open ends stay, and the subpath keeps two anchors (three closed).
/// Returns the subpath and the original index of each surviving anchor.
pub fn delete_marked(sp: &SubPath, marked: &[bool]) -> (SubPath, Vec<usize>) {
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

// ---------- Expand Dashes into Paths ----------

/// The paths and compound paths under `roots` whose top stroke is dashed: a compound path's
/// members stand for it, which holds their paint. Clipping paths are left alone.
pub fn dashed_paths(d: &Document, roots: &[NodeId]) -> Vec<NodeId> {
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
