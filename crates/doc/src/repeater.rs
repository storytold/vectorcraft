//! The Repeater's Grid layout: copies of one or more source shapes on a grid that fills a boundary
//! shape, clipped to it.
//!
//! A Repeater is a Repeat ([`crate::RepeatSpec`]) whose kind is [`crate::RepeatKind::Repeater`].
//! Its last source node is the boundary (a path or compound path); the nodes before it are the
//! shapes each cell shows. The grid is centered on the boundary's bounds and turned by
//! [`RepeaterGrid::angle`]. Each cell is [`RepeaterGrid::extent_w`] by
//! [`RepeaterGrid::extent_h`], cells are [`RepeaterGrid::space_x`] and [`RepeaterGrid::space_y`]
//! apart, and the source shapes are scaled to fit [`RepeaterGrid::content`] percent of a cell,
//! keeping their proportions.

use craft_geom::{Affine, BezPath, FillRule, Point, Rect, Vec2};
use serde::{Deserialize, Serialize};

fn hundred() -> f64 {
    100.0
}

fn yes() -> bool {
    true
}

/// Most copies one Repeater draws. The cells past it, in paint order, are left out.
pub const MAX_REPEATER_CELLS: usize = 100_000;

/// The largest shift in either direction, in percent of the step.
pub const MAX_REPEATER_SHIFT: f64 = 1000.0;

/// Most cells the layout looks at before it stops: cells outside the boundary are looked at and
/// left out, so a turned grid looks at more cells than it keeps.
const MAX_REPEATER_CANDIDATES: u64 = 4 * MAX_REPEATER_CELLS as u64;

/// Which alternate copies are flipped. Rows and columns are counted from the cell at the
/// boundary's center, so the flips stay symmetric about it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepeaterFlips {
    /// Every other row is flipped horizontally.
    #[serde(default)]
    pub rows_horizontal: bool,
    /// Every other row is flipped vertically.
    #[serde(default)]
    pub rows_vertical: bool,
    /// Every other column is flipped horizontally.
    #[serde(default)]
    pub columns_horizontal: bool,
    /// Every other column is flipped vertically.
    #[serde(default)]
    pub columns_vertical: bool,
}

/// The options of a Repeater's Grid layout. Lengths are in points, in the grid's own frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepeaterGrid {
    /// The width of a cell.
    pub extent_w: f64,
    /// The height of a cell.
    pub extent_h: f64,
    /// The gap between neighboring cells across.
    #[serde(default)]
    pub space_x: f64,
    /// The gap between neighboring cells down.
    #[serde(default)]
    pub space_y: f64,
    /// How far every other row moves across, in percent of the step from one cell to the next.
    #[serde(default)]
    pub shift_x: f64,
    /// How far every other column moves down, in percent of the step from one row to the next.
    #[serde(default)]
    pub shift_y: f64,
    /// How much of a cell a copy fills, in percent (0 to 1000).
    #[serde(default = "hundred")]
    pub content: f64,
    /// The grid's angle in degrees, clockwise.
    #[serde(default)]
    pub angle: f64,
    /// Fit a whole number of center-to-center steps across and down the boundary's bounds,
    /// leaving the cell extents unchanged. Before shifts, the outer centers sit half a fitted
    /// step inside the edges.
    #[serde(default)]
    pub fixed_tile_count: bool,
    /// Traverse rows in reverse after a reflection, preserving paint order and alternate-row parity.
    #[serde(default)]
    pub reverse_rows: bool,
    /// Draw the copies column by column instead of row by row.
    #[serde(default)]
    pub vertical_first: bool,
    #[serde(default)]
    pub flips: RepeaterFlips,
    /// Clip the copies to the boundary. Off, only the copies whose cell center is inside the
    /// boundary are drawn, whole.
    #[serde(default = "yes")]
    pub clipped: bool,
}

impl RepeaterGrid {
    /// The default grid for source shapes measuring `source`: one cell the size of the source,
    /// at least 1 pt wide and high, with gaps a quarter of the cell. These are VectorCraft's own defaults.
    pub fn for_source(source: Rect) -> Self {
        let (w, h) = (source.width().max(1.0), source.height().max(1.0));
        Self {
            extent_w: w,
            extent_h: h,
            space_x: w / 4.0,
            space_y: h / 4.0,
            shift_x: 0.0,
            shift_y: 0.0,
            content: 100.0,
            angle: 0.0,
            fixed_tile_count: false,
            reverse_rows: false,
            vertical_first: false,
            flips: RepeaterFlips::default(),
            clipped: true,
        }
    }

    /// Whether every option is a value the layout takes: finite numbers, cells wider and taller
    /// than nothing, steps longer than nothing, shifts from -1000 to 1000 percent and a content
    /// percentage from 0 to 1000.
    pub fn valid(&self) -> bool {
        let finite = [self.extent_w, self.extent_h, self.space_x, self.space_y, self.shift_x, self.shift_y, self.content, self.angle];
        finite.iter().all(|v| v.is_finite())
            && self.extent_w > 0.0
            && self.extent_h > 0.0
            && self.extent_w + self.space_x > 0.0
            && self.extent_h + self.space_y > 0.0
            && self.step().x.is_finite()
            && self.step().y.is_finite()
            && (-MAX_REPEATER_SHIFT..=MAX_REPEATER_SHIFT).contains(&self.shift_x)
            && (-MAX_REPEATER_SHIFT..=MAX_REPEATER_SHIFT).contains(&self.shift_y)
            && (0.0..=1000.0).contains(&self.content)
    }

    /// The steps from one cell to the next across (x) and down (y), before Fixed Tile Count.
    pub fn step(&self) -> Vec2 {
        Vec2::new(self.extent_w + self.space_x, self.extent_h + self.space_y)
    }

    /// The grid's frame: the boundary's center `origin`, turned by [`Self::angle`]. It maps grid
    /// coordinates (cell centers at multiples of the step) to the document.
    pub fn frame(&self, origin: Point) -> Affine {
        Affine::translate(origin.to_vec2()) * Affine::rotate(self.angle.to_radians())
    }

    /// Document points to the frame the source is measured in ([`repeater_transforms`]): turned
    /// back by [`Self::angle`].
    pub fn source_frame(&self) -> Affine {
        Affine::rotate(-self.angle.to_radians())
    }

    /// Follow a transform `a` of the whole Repeater: the lengths across scale by how much `a`
    /// stretches the grid's across axis, those down by how much it stretches the down axis, and
    /// the angle turns with the across axis. A scale along the grid's axes, a turn and a move then
    /// give the copies the transformed Repeater's copies would have had transformed; a skew is
    /// followed only along the grid's axes.
    pub fn transform(&mut self, a: Affine) {
        let (sin, cos) = self.angle.to_radians().sin_cos();
        let linear = |v: Vec2| a * Point::new(v.x, v.y) - a * Point::ZERO;
        let across = linear(Vec2::new(cos, sin));
        let down = linear(Vec2::new(-sin, cos));
        let (sx, sy) = (across.hypot(), down.hypot());
        if !(sx.is_finite() && sy.is_finite() && sx > 1e-12 && sy > 1e-12) {
            return;
        }
        self.extent_w *= sx;
        self.space_x *= sx;
        self.extent_h *= sy;
        self.space_y *= sy;
        // The across axis sets the angle, so a reflection reverses the remaining down axis.
        if a.determinant() < 0.0 {
            self.shift_y = -self.shift_y;
            self.reverse_rows = !self.reverse_rows;
        }
        self.angle = across.y.atan2(across.x).to_degrees();
    }
}

/// A cell of the layout: its column and row, counted from the cell at the boundary's center, and
/// its center in the grid's frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    pub column: i64,
    pub row: i64,
    pub at: Point,
}

/// Is `i` odd (negative ones too)?
fn odd(i: i64) -> bool {
    i.rem_euclid(2) == 1
}

/// The cells of `grid` over a boundary whose bounds, measured in the grid's frame, reach `half`
/// from its center on each side, in paint order.
fn cells(grid: &RepeaterGrid, half: Vec2, mut keep: impl FnMut(&Cell) -> bool) -> Vec<Cell> {
    let step = grid.step();
    // With a fixed count the steps fit a whole number of cells across the bounds, and the first
    // center sits half a fitted step inside the edge. Each row and column keeps that count, and
    // a shift moves its cells along it. Otherwise one cell sits on the center and the grid runs past both edges by the
    // cell's half-extent, and by as many more steps as the shift along that axis moves a row or column.
    let axis = |half: f64, extent: f64, step: f64, shift: f64, reverse: bool| -> (f64, f64, i64, i64) {
        if grid.fixed_tile_count {
            let n = (2.0 * half / step).round().clamp(1.0, 1e6) as i64;
            let fitted = if half > 0.0 { 2.0 * half / n as f64 } else { step };
            if reverse {
                // Negating the original indices preserves parity even when the count is even.
                (fitted, half - fitted / 2.0, 1 - n, 0)
            } else {
                (fitted, -half + fitted / 2.0, 0, n - 1)
            }
        } else {
            let k = ((half / step).ceil() + (extent / 2.0 / step).ceil() + (shift.abs() / 100.0).ceil()).min(1e6) as i64;
            (step, 0.0, -k, k)
        }
    };
    let (sx, x0, i0, i1) = axis(half.x, grid.extent_w, step.x, grid.shift_x, false);
    let (sy, y0, j0, j1) = axis(half.y, grid.extent_h, step.y, grid.shift_y, grid.reverse_rows);
    let (shift_x, shift_y) = (grid.shift_x / 100.0 * sx, grid.shift_y / 100.0 * sy);
    let (hw, hh) = (grid.extent_w / 2.0, grid.extent_h / 2.0);
    // Whether a cell centered `d` from the center along an axis can reach the bounds.
    let near = |d: f64, cell: f64, half: f64| d.abs() - cell <= half;
    // Intersect an index range with the cells that can reach one axis of the bounds.
    let interval = |range: (i64, i64), origin: f64, step: f64, reach: f64| {
        (range.0.max(((-reach - origin) / step).ceil() as i64), range.1.min(((reach - origin) / step).floor() as i64))
    };
    let mut out = vec![];
    let mut looked = 0u64;
    let (outer, inner) = if grid.vertical_first { ((i0, i1), (j0, j1)) } else { ((j0, j1), (i0, i1)) };
    let (o0, os, od, reach, b0, bs, bd, inner_reach) = if grid.vertical_first {
        (x0, sx, shift_x, half.x + hw, y0, sy, shift_y, half.y + hh)
    } else {
        (y0, sy, shift_y, half.y + hh, x0, sx, shift_x, half.x + hw)
    };
    // Only these two intervals can reach the bounds, for even and odd inner indices.
    // Merge them in paint order without visiting the potentially huge gap between them.
    let mut ranges = [interval(outer, o0, os, reach), interval(outer, o0 + od, os, reach)];
    ranges.sort_unstable();
    ranges[1].0 = ranges[1].0.max(ranges[0].1.saturating_add(1));
    let mut rows = 0u64;
    let reverse_outer = grid.reverse_rows && !grid.vertical_first;
    let reverse_inner = grid.reverse_rows && grid.vertical_first;
    if reverse_outer {
        ranges.reverse();
    }
    'all: for a in ranges.into_iter().flat_map(|(lo, hi)| (lo..=hi).map(move |a| if reverse_outer { hi - (a - lo) } else { a })) {
        rows += 1;
        if rows > MAX_REPEATER_CANDIDATES {
            break;
        }
        let origin = b0 + if odd(a) { bd } else { 0.0 };
        let (lo, hi) = interval(inner, origin, bs, inner_reach);
        if lo > hi {
            continue;
        }
        // The other coordinate depends only on the inner index's parity. Visit each allowed
        // parity in order, skipping rejected cells without scanning the entire index range.
        let outer_at = o0 + a as f64 * os;
        let mut next = if reverse_inner {
            [hi.saturating_sub(i64::from(odd(hi))), hi.saturating_sub(i64::from(!odd(hi)))]
        } else {
            [lo.saturating_add(i64::from(odd(lo))), lo.saturating_add(i64::from(!odd(lo)))]
        };
        let allowed = [outer_at.abs() <= reach, (outer_at + od).abs() <= reach];
        loop {
            let candidates = (0..2).filter(|&p| allowed[p] && next[p] >= lo && next[p] <= hi).map(|p| next[p]);
            let b = if reverse_inner { candidates.max() } else { candidates.min() };
            let Some(b) = b else { break };
            next[usize::from(odd(b))] = if reverse_inner { b.saturating_sub(2) } else { b.saturating_add(2) };
            looked += 1;
            if looked > MAX_REPEATER_CANDIDATES || out.len() >= MAX_REPEATER_CELLS {
                break 'all;
            }
            let (i, j) = if grid.vertical_first { (a, b) } else { (b, a) };
            let x = x0 + i as f64 * sx + if odd(j) { shift_x } else { 0.0 };
            let y = y0 + j as f64 * sy + if odd(i) { shift_y } else { 0.0 };
            if !near(x, hw, half.x) || !near(y, hh, half.y) {
                continue;
            }
            let c = Cell { column: i, row: j, at: Point::new(x, y) };
            if keep(&c) {
                out.push(c);
            }
        }
    }
    out
}

/// The grid's frame for `boundary` (grid coordinates, with the center cell at the origin, to the
/// document) and the boundary turned into the grid's axes ([`RepeaterGrid::source_frame`]). The
/// center cell sits on the center of the boundary's bounds measured along the grid's axes, so
/// turning the boundary and the grid together turns the cells with them. None for a boundary
/// with no area or invalid options.
pub fn grid_frame(grid: &RepeaterGrid, boundary: &BezPath) -> Option<(Affine, BezPath)> {
    use craft_geom::kurbo::Shape;
    if !grid.valid() {
        return None;
    }
    let local = grid.source_frame() * boundary.clone();
    let b = local.bounding_box();
    if !(b.width() > 1e-9 && b.height() > 1e-9) || ![b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite()) {
        return None;
    }
    Some((grid.frame(grid.source_frame().inverse() * b.center()), local))
}

/// Is `p` inside `path` filled by `rule`?
fn inside(path: &BezPath, rule: FillRule, p: Point) -> bool {
    use craft_geom::kurbo::Shape;
    let w = path.winding(p);
    match rule {
        FillRule::NonZero => w != 0,
        FillRule::EvenOdd => w % 2 != 0,
    }
}

/// Where the copies of the source shapes go for a boundary `boundary` filled by `rule`, as
/// transforms from the document to the document, in paint order. `source` is the shapes' bounds
/// measured in the grid's turned frame ([`RepeaterGrid::source_frame`]). Each transform scales the source to
/// fit [`RepeaterGrid::content`] percent of a cell, flips it across the grid's axes as
/// [`RepeaterGrid::flips`] says and centers it on its cell; the shapes keep the angle they have,
/// so turning a whole Repeater turns each copy once. Clipped, a cell is kept when its
/// center, a corner or the middle of an edge is inside the boundary, or its box meets the bounds
/// of a boundary segment; unclipped, only when its center is. At most [`MAX_REPEATER_CELLS`] are
/// kept. Invalid options, an empty boundary or a source with no size give none.
pub fn repeater_transforms(grid: &RepeaterGrid, source: Rect, boundary: &BezPath, rule: FillRule) -> Vec<Affine> {
    let size = source.size();
    if !grid.valid() || !(size.width.is_finite() && size.height.is_finite()) || (size.width <= 1e-9 && size.height <= 1e-9) {
        return vec![];
    }
    use craft_geom::kurbo::Shape;
    let Some((frame, local)) = grid_frame(grid, boundary) else { return vec![] };
    let bounds = local.bounding_box();
    let half = Vec2::new(bounds.width() / 2.0, bounds.height() / 2.0);
    // The boundary measured in the grid's frame with its bounds' center at the origin, where the
    // cells are, and the bounds of each of its segments.
    let local = Affine::translate(-bounds.center().to_vec2()) * local;
    let segments: Vec<Rect> = local.segments().map(|s| s.bounding_box()).collect();
    let (hw, hh) = (grid.extent_w / 2.0, grid.extent_h / 2.0);
    let samples = [(0.0, 0.0), (-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh), (0.0, -hh), (hw, 0.0), (0.0, hh), (-hw, 0.0)];
    let overlaps = |a: Rect, b: Rect| a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1;
    let keep = |c: &Cell| {
        let probes = if grid.clipped { &samples[..] } else { &samples[..1] };
        if probes.iter().any(|(dx, dy)| inside(&local, rule, Point::new(c.at.x + dx, c.at.y + dy))) {
            return true;
        }
        // A clipped cell that a segment of the boundary may cross is kept too: the clip cuts it.
        let cell = Rect::new(c.at.x - hw, c.at.y - hh, c.at.x + hw, c.at.y + hh);
        grid.clipped && segments.iter().any(|s| overlaps(*s, cell))
    };
    let fit = |extent: f64, length: f64| if length > 1e-9 { extent / length } else { f64::INFINITY };
    let s = grid.content / 100.0 * fit(grid.extent_w, size.width).min(fit(grid.extent_h, size.height));
    let to_origin = Affine::translate(-source.center().to_vec2());
    let rotate = Affine::rotate(grid.angle.to_radians());
    let unrotate = rotate.inverse();
    cells(grid, half, keep)
        .into_iter()
        .map(|c| {
            let f = &grid.flips;
            let mut flip_x = false;
            let mut flip_y = false;
            if odd(c.row) {
                flip_x ^= f.rows_horizontal;
                flip_y ^= f.rows_vertical;
            }
            if odd(c.column) {
                flip_x ^= f.columns_horizontal;
                flip_y ^= f.columns_vertical;
            }
            let flip = Affine::scale_non_uniform(if flip_x { -1.0 } else { 1.0 }, if flip_y { -1.0 } else { 1.0 });
            Affine::translate((frame * c.at).to_vec2()) * rotate * flip * Affine::scale(s) * to_origin * unrotate
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::shapes;

    fn square(r: Rect) -> BezPath {
        shapes::rectangle(r).to_bezpath()
    }

    fn grid(w: f64, space: f64) -> RepeaterGrid {
        RepeaterGrid { space_x: space, space_y: space, ..RepeaterGrid::for_source(Rect::new(0.0, 0.0, w, w)) }
    }

    fn centers(v: &[Affine], source: Rect) -> Vec<Point> {
        v.iter().map(|m| *m * source.center()).collect()
    }

    #[test]
    fn copies_fill_the_boundary_on_the_steps() {
        let src = Rect::new(0.0, 0.0, 10.0, 10.0);
        let g = RepeaterGrid { clipped: false, ..grid(10.0, 10.0) };
        // 100 wide with 20 point steps: centers at -40..=40 around 50.
        let v = repeater_transforms(&g, src, &square(Rect::new(0.0, 0.0, 100.0, 100.0)), FillRule::NonZero);
        assert_eq!(v.len(), 25);
        let c = centers(&v, src);
        assert!(c.iter().all(|p| (p.x - 50.0).rem_euclid(20.0).abs() < 1e-9 && (p.y - 50.0).rem_euclid(20.0).abs() < 1e-9));
        assert!(c.contains(&Point::new(50.0, 50.0)));
        // Row by row: the first two copies share a row.
        assert_eq!(c[0].y, c[1].y);
        assert!(c[0].x < c[1].x);
    }

    #[test]
    fn clipped_keeps_cells_that_overlap_the_edge() {
        let src = Rect::new(0.0, 0.0, 10.0, 10.0);
        let boundary = square(Rect::new(0.0, 0.0, 100.0, 100.0));
        let whole = repeater_transforms(&RepeaterGrid { clipped: false, ..grid(10.0, 3.0) }, src, &boundary, FillRule::NonZero);
        let clipped = repeater_transforms(&grid(10.0, 3.0), src, &boundary, FillRule::NonZero);
        // 13 point steps: the cells centered at 50 ± 52, outside, reach 3 points over the edges.
        // Whole copies: 7 × 7 centers from 11 to 89. Clipped: 9 × 9 from -2 to 102.
        assert_eq!((whole.len(), clipped.len()), (49, 81));
        let c = centers(&clipped, src);
        assert_eq!(c.len(), 81);
        assert!(c.iter().all(|p| (-15.0..=115.0).contains(&p.x) && (-15.0..=115.0).contains(&p.y)));
    }

    #[test]
    fn clipped_keeps_overlapping_cells_with_negative_spacing() {
        let src = Rect::new(0.0, 0.0, 100.0, 100.0);
        let g = grid(100.0, -90.0);
        let v = repeater_transforms(&g, src, &square(Rect::new(0.0, 0.0, 100.0, 100.0)), FillRule::NonZero);
        let c = centers(&v, src);
        // Index -8 is centered at -30 and its 100 point cell still reaches inside the boundary.
        assert!(c.contains(&Point::new(-30.0, 50.0)));
        assert!(c.contains(&Point::new(50.0, -30.0)));
    }

    #[test]
    fn only_cells_inside_a_round_boundary_are_kept() {
        let src = Rect::new(0.0, 0.0, 4.0, 4.0);
        let circle = shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
        let g = RepeaterGrid { clipped: false, ..grid(4.0, 6.0) };
        let v = repeater_transforms(&g, src, &circle, FillRule::NonZero);
        let c = centers(&v, src);
        assert!(!c.is_empty());
        assert!(c.iter().all(|p| p.distance(Point::new(50.0, 50.0)) <= 50.0 + 1e-6));
        // The bounding square's corner cell is left out.
        let in_square = repeater_transforms(&g, src, &square(Rect::new(0.0, 0.0, 100.0, 100.0)), FillRule::NonZero);
        assert!(v.len() < in_square.len());
    }

    #[test]
    fn content_scales_each_copy_into_its_cell() {
        let src = Rect::new(0.0, 0.0, 20.0, 10.0);
        let g = RepeaterGrid { extent_w: 10.0, extent_h: 10.0, content: 50.0, clipped: false, ..grid(10.0, 0.0) };
        let v = repeater_transforms(&g, src, &square(Rect::new(0.0, 0.0, 10.0, 10.0)), FillRule::NonZero);
        assert_eq!(v.len(), 1);
        // The wider side fits half the cell: 20 → 5.
        let b = v[0].transform_rect_bbox(src);
        assert!((b.width() - 5.0).abs() < 1e-9 && (b.height() - 2.5).abs() < 1e-9, "{b:?}");
        assert_eq!(b.center(), Point::new(5.0, 5.0));
    }

    #[test]
    fn shift_staggers_every_other_row() {
        let src = Rect::new(0.0, 0.0, 10.0, 10.0);
        let g = RepeaterGrid { shift_x: 50.0, clipped: false, ..grid(10.0, 10.0) };
        let v = repeater_transforms(&g, src, &square(Rect::new(0.0, 0.0, 100.0, 100.0)), FillRule::NonZero);
        let c = centers(&v, src);
        let row = |y: f64| c.iter().filter(|p| (p.y - y).abs() < 1e-9).map(|p| (p.x - 50.0).rem_euclid(20.0)).collect::<Vec<_>>();
        assert!(row(50.0).iter().all(|d| d.abs() < 1e-9));
        // The rows next to the center one move by half a step.
        assert!(!row(70.0).is_empty() && row(70.0).iter().all(|d| (d - 10.0).abs() < 1e-9));
        assert!(row(30.0).iter().all(|d| (d - 10.0).abs() < 1e-9));
    }

    #[test]
    fn row_flips_mirror_every_other_row_about_its_cell() {
        let src = Rect::new(0.0, 0.0, 10.0, 10.0);
        let flips = RepeaterFlips { rows_horizontal: true, ..Default::default() };
        let g = RepeaterGrid { flips, clipped: false, ..grid(10.0, 10.0) };
        let v = repeater_transforms(&g, src, &square(Rect::new(0.0, 0.0, 60.0, 60.0)), FillRule::NonZero);
        for m in &v {
            let c = *m * src.center();
            let row = ((c.y - 30.0) / 20.0).round() as i64;
            assert_eq!(m.determinant() < 0.0, odd(row), "row {row}");
        }
        // Both flips together on one copy turn it half way: no mirror.
        let both = RepeaterFlips { rows_horizontal: true, rows_vertical: true, ..Default::default() };
        let v = repeater_transforms(&RepeaterGrid { flips: both, ..g }, src, &square(Rect::new(0.0, 0.0, 60.0, 60.0)), FillRule::NonZero);
        assert_eq!(v.len(), 9);
        assert!(v.iter().all(|m| m.determinant() > 0.0));
    }

    #[test]
    fn column_flips_alternate_columns() {
        let src = Rect::new(0.0, 0.0, 10.0, 10.0);
        let flips = RepeaterFlips { columns_vertical: true, ..Default::default() };
        let g = RepeaterGrid { flips, clipped: false, ..grid(10.0, 10.0) };
        let v = repeater_transforms(&g, src, &square(Rect::new(0.0, 0.0, 60.0, 20.0)), FillRule::NonZero);
        let flipped: Vec<bool> = v.iter().map(|m| m.determinant() < 0.0).collect();
        assert_eq!(flipped, [true, false, true], "columns at x 10, 30, 50");
    }

    #[test]
    fn vertical_first_draws_column_by_column() {
        let src = Rect::new(0.0, 0.0, 10.0, 10.0);
        let g = RepeaterGrid { vertical_first: true, clipped: false, ..grid(10.0, 10.0) };
        let v = repeater_transforms(&g, src, &square(Rect::new(0.0, 0.0, 60.0, 60.0)), FillRule::NonZero);
        let c = centers(&v, src);
        assert_eq!(c[0].x, c[1].x);
        assert!(c[0].y < c[1].y);
    }

    #[test]
    fn fixed_tile_count_meets_the_edges() {
        let src = Rect::new(0.0, 0.0, 10.0, 10.0);
        // 100 / 22 is 4.5 steps: five cells across, 20 apart, from 10 to 90.
        let g = RepeaterGrid { fixed_tile_count: true, clipped: false, ..grid(10.0, 12.0) };
        let v = repeater_transforms(&g, src, &square(Rect::new(0.0, 0.0, 100.0, 100.0)), FillRule::NonZero);
        assert_eq!(v.len(), 25);
        let c = centers(&v, src);
        let xs: Vec<f64> = c.iter().filter(|p| (p.y - c[0].y).abs() < 1e-9).map(|p| p.x).collect();
        for (x, want) in xs.iter().zip([10.0, 30.0, 50.0, 70.0, 90.0]) {
            assert!((x - want).abs() < 1e-9, "{xs:?}");
        }
    }

    #[test]
    fn the_angle_turns_the_grid_and_the_copies_keep_their_angle() {
        // `src` is the source measured in the grid's frame; each copy keeps the source's angle.
        let src = Rect::new(0.0, 0.0, 10.0, 10.0);
        let g = RepeaterGrid { angle: 45.0, clipped: false, extent_w: 10.0, extent_h: 10.0, ..grid(10.0, 10.0) };
        let v = repeater_transforms(&g, src, &square(Rect::new(0.0, 0.0, 100.0, 100.0)), FillRule::NonZero);
        // The document point the frame measures as the source's center.
        let center = g.source_frame().inverse() * src.center();
        let next = v.iter().map(|m| *m * center).find(|p| (p.distance(Point::new(50.0, 50.0)) - 20.0).abs() < 1e-9).unwrap();
        let d = next - Point::new(50.0, 50.0);
        assert!((d.x.abs() - d.y.abs()).abs() < 1e-9, "a neighbor along the diagonal: {d:?}");
        let along = v[0] * Point::new(10.0, 5.0) - v[0] * Point::new(0.0, 5.0);
        assert!((along.x - 10.0).abs() < 1e-9 && along.y.abs() < 1e-9, "{along:?}");
    }

    #[test]
    fn a_cell_over_a_ring_is_kept_though_no_probe_is_inside() {
        // A 100 point ring, 20 thick, and one 200 point cell over it: its center is in the hole
        // and its corners and edge middles are outside.
        let mut ring = shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
        ring.extend(shapes::ellipse(Rect::new(20.0, 20.0, 80.0, 80.0)).to_bezpath());
        let src = Rect::new(0.0, 0.0, 10.0, 10.0);
        let g = RepeaterGrid { extent_w: 200.0, extent_h: 200.0, space_x: 50.0, space_y: 50.0, ..grid(10.0, 0.0) };
        let v = repeater_transforms(&g, src, &ring, FillRule::EvenOdd);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0] * src.center(), Point::new(50.0, 50.0));
        assert!(repeater_transforms(&RepeaterGrid { clipped: false, ..g }, src, &ring, FillRule::EvenOdd).is_empty(), "whole: center in the hole");
    }

    #[test]
    fn the_frame_turns_with_an_uneven_boundary() {
        use craft_geom::kurbo::Shape;
        let tri = BezPath::from_vec(vec![
            craft_geom::kurbo::PathEl::MoveTo(Point::new(0.0, 0.0)),
            craft_geom::kurbo::PathEl::LineTo(Point::new(100.0, 0.0)),
            craft_geom::kurbo::PathEl::LineTo(Point::new(0.0, 60.0)),
            craft_geom::kurbo::PathEl::ClosePath,
        ]);
        let g = RepeaterGrid { angle: 10.0, ..grid(10.0, 3.0) };
        let turn = Affine::rotate(45f64.to_radians());
        let (before, _) = grid_frame(&g, &tri).unwrap();
        let (after, local) = grid_frame(&RepeaterGrid { angle: 55.0, ..g.clone() }, &(turn * tri.clone())).unwrap();
        for p in [Point::ZERO, Point::new(13.0, 0.0), Point::new(0.0, 13.0)] {
            assert!((after * p).distance(turn * (before * p)) < 1e-9, "{p:?}");
        }
        assert!(local.bounding_box().area() > 0.0);
    }

    #[test]
    fn a_large_shift_still_fills_every_row() {
        let src = Rect::new(0.0, 0.0, 10.0, 10.0);
        let boundary = square(Rect::new(0.0, 0.0, 100.0, 100.0));
        let plain = repeater_transforms(&RepeaterGrid { clipped: false, ..grid(10.0, 10.0) }, src, &boundary, FillRule::NonZero);
        // Ten whole steps along: every other row lands on the same places.
        let far = repeater_transforms(&RepeaterGrid { shift_x: 1000.0, clipped: false, ..grid(10.0, 10.0) }, src, &boundary, FillRule::NonZero);
        assert_eq!(far.len(), plain.len());
        assert_eq!(far.len(), 25);
    }

    #[test]
    fn shifts_at_both_limits_are_valid_and_fill_the_boundary() {
        let src = Rect::new(0.0, 0.0, 10.0, 10.0);
        let boundary = square(Rect::new(0.0, 0.0, 100.0, 100.0));
        for shift_x in [-1000.0, 1000.0] {
            for shift_y in [-1000.0, 1000.0] {
                let g = RepeaterGrid { shift_x, shift_y, clipped: false, ..grid(10.0, 10.0) };
                assert!(g.valid());
                assert_eq!(repeater_transforms(&g, src, &boundary, FillRule::NonZero).len(), 25);
            }
        }
    }

    #[test]
    fn large_shifts_on_both_axes_skip_unreachable_indices() {
        for vertical_first in [false, true] {
            let plain = RepeaterGrid { vertical_first, ..grid(10.0, 10.0) };
            // An even number of whole steps preserves parity and the visible centers. Scanning
            // the full candidate rectangle would visit trillions of rejected cells.
            let far = RepeaterGrid { shift_x: 50_000_000.0, shift_y: -50_000_000.0, ..plain.clone() };
            let centers = |g: &RepeaterGrid| {
                let mut c: Vec<Point> = cells(g, Vec2::new(50.0, 50.0), |_| true).into_iter().map(|c| c.at).collect();
                c.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
                c
            };
            assert_eq!(centers(&far), centers(&plain));
        }
    }

    #[test]
    fn empty_index_intervals_skip_parity_adjustments() {
        for vertical_first in [false, true] {
            let plain = RepeaterGrid { vertical_first, ..grid(10.0, 10.0) };
            let expected: Vec<Cell> = cells(&plain, Vec2::new(50.0, 50.0), |c| !odd(c.column) && !odd(c.row));
            // Exercise the interval guard directly, even though public layouts reject this shift.
            let far = RepeaterGrid { shift_x: -1e300, shift_y: -1e300, ..plain };
            assert_eq!(cells(&far, Vec2::new(50.0, 50.0), |_| true), expected);
        }
    }

    #[test]
    fn reachable_intervals_preserve_cell_order_and_parity() {
        for vertical_first in [false, true] {
            for (shift_x, shift_y) in [(0.0, 0.0), (-250.0, 130.0), (25.0, -35.0)] {
                let g = RepeaterGrid { vertical_first, shift_x, shift_y, ..grid(10.0, 10.0) };
                let mut expected = vec![];
                for a in -8..=8 {
                    for b in -8..=8 {
                        let (i, j) = if vertical_first { (a, b) } else { (b, a) };
                        let x = i as f64 * 20.0 + if odd(j) { shift_x / 100.0 * 20.0 } else { 0.0 };
                        let y = j as f64 * 20.0 + if odd(i) { shift_y / 100.0 * 20.0 } else { 0.0 };
                        if x.abs() <= 55.0 && y.abs() <= 55.0 {
                            expected.push(Cell { column: i, row: j, at: Point::new(x, y) });
                        }
                    }
                }
                assert_eq!(cells(&g, Vec2::new(50.0, 50.0), |_| true), expected);
            }
        }
    }

    #[test]
    fn the_cell_limit_caps_the_copies() {
        let src = Rect::new(0.0, 0.0, 1.0, 1.0);
        let g = RepeaterGrid { extent_w: 0.1, extent_h: 0.1, space_x: 0.0, space_y: 0.0, clipped: false, ..grid(1.0, 0.0) };
        let v = repeater_transforms(&g, src, &square(Rect::new(0.0, 0.0, 1000.0, 1000.0)), FillRule::NonZero);
        assert_eq!(v.len(), MAX_REPEATER_CELLS);
        // Rows of 200,000 cells: the cells outside the bounds do not use up the cells looked at.
        let dense = RepeaterGrid { extent_w: 0.01, extent_h: 0.01, ..g };
        let v = repeater_transforms(&dense, src, &square(Rect::new(0.0, 0.0, 2000.0, 2000.0)), FillRule::NonZero);
        assert_eq!(v.len(), MAX_REPEATER_CELLS);
    }

    #[test]
    fn degenerate_input_gives_no_copies() {
        let boundary = square(Rect::new(0.0, 0.0, 100.0, 100.0));
        let g = grid(10.0, 10.0);
        assert!(repeater_transforms(&g, Rect::new(5.0, 5.0, 5.0, 5.0), &boundary, FillRule::NonZero).is_empty(), "a source with no size");
        assert!(repeater_transforms(&g, Rect::new(0.0, 0.0, 10.0, 10.0), &BezPath::new(), FillRule::NonZero).is_empty(), "an empty boundary");
        let flat = square(Rect::new(0.0, 0.0, 100.0, 0.0));
        assert!(repeater_transforms(&g, Rect::new(0.0, 0.0, 10.0, 10.0), &flat, FillRule::NonZero).is_empty(), "a boundary with no area");
        for bad in [
            RepeaterGrid { extent_w: 0.0, ..g.clone() },
            RepeaterGrid { space_x: -10.0, ..g.clone() },
            RepeaterGrid { angle: f64::NAN, ..g.clone() },
            RepeaterGrid { extent_w: f64::MAX, space_x: f64::MAX, ..g.clone() },
        ] {
            assert!(!bad.valid());
            assert!(repeater_transforms(&bad, Rect::new(0.0, 0.0, 10.0, 10.0), &boundary, FillRule::NonZero).is_empty());
        }
        // A line (no height) still scales by its length.
        let line = Rect::new(0.0, 0.0, 10.0, 0.0);
        assert!(!repeater_transforms(&g, line, &boundary, FillRule::NonZero).is_empty());
    }

    #[test]
    fn options_read_from_json_take_their_defaults() {
        let g: RepeaterGrid = serde_json::from_str(r#"{"extentW":8,"extentH":6}"#).unwrap();
        assert_eq!((g.content, g.clipped, g.space_x), (100.0, true, 0.0));
        assert!(!g.reverse_rows);
        let s = serde_json::to_string(&grid(10.0, 2.0)).unwrap();
        assert_eq!(serde_json::from_str::<RepeaterGrid>(&s).unwrap(), grid(10.0, 2.0));
    }
}
