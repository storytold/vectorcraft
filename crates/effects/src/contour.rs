//! The gradient on the boundary of a filled region, sampled as cells of any grid.
//!
//! [`ContourField`] measures how far a point is from the region's outline. The canvas samples the
//! cells its view shows ([`ContourField::colors`]), and an export samples one bounded image of the
//! whole shape ([`ContourRaster`]). A block of cells only measures the edges that can be the nearest
//! to one of its cells, so the work mostly follows the cells and not the number of edges. Where many
//! edges are about as near to every cell, as in a stack of thin bars stretched along one axis, a
//! limit on the work stops the sampling and the caller takes fewer cells
//! ([`ContourField::fewer_cells`]).

use craft_geom::kurbo::{Affine, BezPath, CubicBez, ParamCurve, PathEl, Point, Rect, Shape, Vec2};
use craft_geom::{FillRule, PathData};
use vectorcraft_doc::MAX_COORD;
use vectorcraft_doc::color::gradient::{Ramp, dither_noise, shown_area};
use vectorcraft_doc::color::{Color, ContourDirection, ContourGradient, GradientPaint};
use vectorcraft_doc::contour_corners::{OutwardCorner, spiked_box};

/// Paths whose thickest subpath is thinner than this, in points, are enlarged to about this size
/// while their overlaps are resolved ([`enlargement`]).
const REGION_SIDE: f64 = 10.0;
const MAX_EDGES: usize = 4096;
const MAX_CURVE_DEPTH: u8 = 8;
/// Cells along the longer side of an exported image that every file is asked to hold.
const COARSE_SIDE: f64 = 1024.0;
/// The coarsest an exported image becomes when its file has no room for that, in cells along the
/// longer side.
const LEAST_SIDE: f64 = 32.0;
/// Sides of the nested blocks that narrow down the nearest edges, in cells.
const BLOCKS: [i64; 3] = [128, 32, 8];
/// Distances a smallest block may measure before it measures fewer points and mixes between them.
const MAX_BLOCK_WORK: usize = 2048;
/// Most work for one exported image ([`ContourField::colors`]). An outline of 4000 edges spread over
/// an image of 4096 by 4096 cells stays within it.
const MAX_IMAGE_WORK: usize = 1 << 28;
/// Most cells times edges of an image of a whole paint in a file that shows only a part of it.
const MAX_WHOLE_WORK: usize = 8_000_000;

/// The contour could not be sampled within the geometry or raster limits.
#[derive(Debug)]
pub struct ContourRasterError;

/// A range of grid cells: columns `x0..x1` and rows `y0..y1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cells {
    pub x0: i64,
    pub y0: i64,
    pub x1: i64,
    pub y1: i64,
}

impl Cells {
    /// The cells that `r`, in cell units, touches.
    pub fn covering(r: Rect) -> Self {
        Self { x0: r.x0.floor() as i64, y0: r.y0.floor() as i64, x1: r.x1.ceil() as i64, y1: r.y1.ceil() as i64 }
    }

    /// The cells in both ranges (empty when they are apart).
    pub fn intersect(self, o: Self) -> Self {
        Self { x0: self.x0.max(o.x0), y0: self.y0.max(o.y0), x1: self.x1.min(o.x1), y1: self.y1.min(o.y1) }
    }

    pub fn is_empty(self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }

    /// Number of columns.
    pub fn width(self) -> usize {
        self.x1.saturating_sub(self.x0).max(0) as usize
    }

    /// Number of rows.
    pub fn height(self) -> usize {
        self.y1.saturating_sub(self.y0).max(0) as usize
    }

    /// Where the cell at column `x` and row `y` of this range is in a buffer of its rows.
    pub fn index(self, x: i64, y: i64) -> usize {
        (y - self.y0) as usize * self.width() + (x - self.x0) as usize
    }
}

/// The color of one cell ([`ContourField::colors`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContourCell {
    /// Unpremultiplied color, its alpha the opacity of the stops times `coverage`.
    pub rgba: [u8; 4],
    /// The opacity of the stops alone.
    pub opacity: f32,
    /// How much of the cell the gradient paints, always 1 when coverage was not asked for.
    pub coverage: f32,
}

/// The distances and colors of a contour gradient on one filled region.
pub struct ContourField {
    bounds: Rect,
    region: PathData,
    /// The size the region was resolved at.
    large: Enlarged,
    edges: Vec<Edge>,
    /// The corners the ramp runs to a point at, none for a ramp with round corners.
    corners: Vec<OutwardCorner>,
    ramp: Ramp,
    contour: ContourGradient,
    /// Depth ranges where cells need exact distances, sorted and joined where they touch.
    exact_depths: Vec<(f64, f64)>,
    dither: bool,
    /// The value of a color channel without ink: 1, or 0 for channels that are ink amounts. Dither's
    /// noise leaves such a channel as it is.
    paper: f32,
    has_translucent_stops: bool,
}

impl ContourField {
    /// Cheap rejection before doing any work on an oversized outline.
    pub fn can_sample(path: &BezPath) -> bool {
        !path.elements().is_empty() && path.elements().len() <= MAX_EDGES
    }

    /// The field of `g` on the fill of `path`, for grids of up to `cells_per_point` cells a point.
    /// `fill` keeps the noise of a dithered gradient, which strokes leave out. A path that fills
    /// nothing returns `Ok(None)`.
    pub fn new(
        g: &GradientPaint,
        path: &BezPath,
        even_odd: bool,
        cells_per_point: f64,
        fill: bool,
        rgb: &dyn Fn(&Color) -> [f32; 3],
    ) -> Result<Option<Self>, ContourRasterError> {
        if path.elements().is_empty() {
            return Ok(None);
        }
        let contour = g.contour().filter(|c| c.valid()).ok_or(ContourRasterError)?;
        if !Self::can_sample(path) || g.gradient.stops.is_empty() || !cells_per_point.is_finite() || cells_per_point <= 0.0 {
            return Err(ContourRasterError);
        }
        let rule = if even_odd { FillRule::EvenOdd } else { FillRule::NonZero };
        let mut large = enlargement(path, contour);
        let mut region = measured(path, rule, contour, cells_per_point, large);
        if region.is_err() && large.scale > 1.0 {
            // The enlarged path keeps pieces that merge at its own size, which can be too many.
            large = Enlarged::NOT;
            region = measured(path, rule, contour, cells_per_point, large);
        }
        let Some(Measured { region, corners, bounds, edges }) = region? else { return Ok(None) };
        let ramp = Ramp::new(&g.gradient, rgb);
        let mut ranges = Vec::new();
        for pair in g.gradient.stops.windows(2) {
            let [a, b] = pair else { continue };
            let (start, end) = (f64::from(a.offset), f64::from(b.offset));
            let mut record = |a_offset: f64, b_offset: f64| {
                let span = (b_offset - a_offset).abs();
                // An error of 1/256 of the ramp exceeds 1/16 of a span this narrow.
                if span < 1.0 / 16.0 && (span > 0.0 || a.color != b.color || a.opacity != b.opacity) {
                    ranges.push((a_offset.min(b_offset) * contour.distance, a_offset.max(b_offset) * contour.distance));
                }
            };
            record(start, end);
            if a.has_moved_midpoint() {
                let midpoint = f64::from(a.half_mix_offset(b));
                record(start, midpoint);
                record(midpoint, end);
            }
        }
        ranges.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut exact_depths: Vec<(f64, f64)> = Vec::new();
        for (start, end) in ranges {
            if let Some(last) = exact_depths.last_mut().filter(|last| start <= last.1) {
                last.1 = last.1.max(end);
            } else {
                exact_depths.push((start, end));
            }
        }
        let has_translucent_stops = g.gradient.stops.iter().any(|stop| stop.opacity < 1.0);
        let dither = fill && g.gradient.dither;
        Ok(Some(Self { bounds, region, large, edges, corners, ramp, contour, exact_depths, dither, paper: 1.0, has_translucent_stops }))
    }

    /// The box around what the gradient paints.
    pub fn bounds(&self) -> Rect {
        self.bounds
    }

    /// Whether the gradient paints past the region.
    pub fn is_outward(&self) -> bool {
        self.contour.direction == ContourDirection::Outward
    }

    /// The outward gradient outline for a nonzero fill. The corner spikes overlap the grown region.
    /// `None` when the region cannot be grown.
    ///
    /// The grown path is fitted within an absolute distance, so the region is grown at the size
    /// that `cells_per_point` draws it at, or at the size its overlaps were resolved at when that is
    /// larger.
    pub fn outer_edge(&self, cells_per_point: f64) -> Option<BezPath> {
        let Enlarged { scale: resolved, center } = self.large;
        let scale = cells_per_point.max(1.0).max(resolved);
        let there = Affine::scale(scale) * Affine::translate(-center);
        let region = self.region.transformed(there);
        let mut grown = craft_pathops::try_offset_path(&region, self.contour.distance * scale, craft_pathops::Join::Round, 4.0).ok()?;
        let turn = grown.subpaths.iter().map(|s| s.signed_area()).sum::<f64>().signum();
        for corner in &self.corners {
            let around: Vec<Point> = corner.spike(self.contour.distance).into_iter().map(|p| there * p).collect();
            let mut spike = craft_geom::SubPath::polyline(&around, true);
            if spike.signed_area().signum() != turn {
                spike.reverse();
            }
            grown.subpaths.push(spike);
        }
        Some(grown.transformed(Affine::translate(center) * Affine::scale(scale.recip())).to_bezpath())
    }

    /// About how many bytes the field holds.
    pub fn bytes(&self) -> usize {
        let anchors: usize = self.region.subpaths.iter().map(|s| s.anchors.len()).sum();
        let region =
            self.region.subpaths.capacity() * std::mem::size_of::<craft_geom::SubPath>() + anchors * std::mem::size_of::<craft_geom::Anchor>();
        std::mem::size_of::<Self>()
            + self.edges.capacity() * std::mem::size_of::<Edge>()
            + self.corners.capacity() * std::mem::size_of::<OutwardCorner>()
            + self.exact_depths.capacity() * std::mem::size_of::<(f64, f64)>()
            + region
            + self.ramp.heap_bytes()
    }

    /// How many cells to sample in place of `cells`, once `max_work` stopped [`Self::colors`] after
    /// this `share` of them: at most a quarter, and at least as many as can measure every edge and
    /// sharp corner.
    pub fn fewer_cells(&self, cells: usize, share: f64, max_work: usize) -> usize {
        // Larger cells have more edges near them: with half the cells along a side, half the work
        // may be left.
        let expected = (cells as f64 * share * share) as usize;
        // Finding the edges near a block takes less than measuring them for its cells.
        let sure = max_work / (2 * (self.edges.len() + self.corners.len()).max(1));
        expected.max(sure).min(cells / 4)
    }

    /// The part of the paint that an image for a file that shows `page` covers, at `pixels_per_point`
    /// with at most `max_side` cells along a side: the whole paint when it is small and quick to
    /// sample, else what `page` shows of it and a cell around that. `None` when `page` shows none of a
    /// paint that large.
    fn shown_on(&self, page: Rect, pixels_per_point: f64, max_side: f64) -> Option<Rect> {
        let size = |bounds: Rect| raster_size(bounds, pixels_per_point, self.contour, max_side);
        let fits = |bounds: Rect, side: f64| bounds.width().max(bounds.height()) * pixels_per_point <= side;
        let work = |(width, height): (u16, u16)| (usize::from(width) * usize::from(height)).saturating_mul(self.edges.len());
        if fits(self.bounds, max_side.min(COARSE_SIDE)) && work(size(self.bounds)) <= MAX_WHOLE_WORK {
            return Some(self.bounds);
        }
        let page = page.abs();
        let visible = page.intersect(self.bounds);
        if page.is_finite() && (visible.width() <= 0.0 || visible.height() <= 0.0) {
            return None;
        }
        let part = shown_area(self.bounds, page, [pixels_per_point; 2])?;
        if part == self.bounds || fits(part, max_side) {
            return Some(part);
        }
        let cell = |bounds: Rect| {
            let (width, height) = size(bounds);
            [bounds.width() / f64::from(width), bounds.height() / f64::from(height)]
        };
        let padded = |[dx, dy]: [f64; 2]| shown_area(self.bounds, page, [dx.recip(), dy.recip()]);
        let mut bounds = part.union(padded(cell(part))?);
        loop {
            let [dx, dy] = cell(bounds);
            // Check the centers again because padding changes the grid.
            if (bounds.x0 == self.bounds.x0 || bounds.x0 + dx / 2.0 < page.x0)
                && (bounds.x1 == self.bounds.x1 || bounds.x1 - dx / 2.0 > page.x1)
                && (bounds.y0 == self.bounds.y0 || bounds.y0 + dy / 2.0 < page.y0)
                && (bounds.y1 == self.bounds.y1 || bounds.y1 - dy / 2.0 > page.y1)
            {
                return Some(bounds);
            }
            let expanded = bounds.union(padded([dx, dy])?);
            bounds = if expanded == bounds { self.bounds } else { expanded };
        }
    }

    /// The image for a file that shows `page`, or of the whole paint without a `page`.
    fn image_within(&self, pixels_per_point: f64, max_side: f64, page: Option<Rect>) -> Result<Option<ContourRaster>, ContourRasterError> {
        match page {
            Some(_) => self.image_on(pixels_per_point, max_side, page, MAX_IMAGE_WORK),
            None => self.image(pixels_per_point, max_side, MAX_IMAGE_WORK).map(Some),
        }
    }

    /// The image of the whole paint at `pixels_per_point`, with at most `max_side` cells along a
    /// side, and with larger cells when those would take more than `max_work`.
    fn image(&self, pixels_per_point: f64, max_side: f64, max_work: usize) -> Result<ContourRaster, ContourRasterError> {
        self.image_on(pixels_per_point, max_side, None, max_work)?.ok_or(ContourRasterError)
    }

    /// [`Self::image`], or for a file that shows `page` an image of the part that [`Self::shown_on`]
    /// gives. `Ok(None)` when `page` shows none of the paint.
    fn image_on(
        &self,
        pixels_per_point: f64,
        max_side: f64,
        page: Option<Rect>,
        max_work: usize,
    ) -> Result<Option<ContourRaster>, ContourRasterError> {
        if max_side.is_nan() {
            return Err(ContourRasterError);
        }
        let mut max_side = max_side.clamp(1.0, ContourRaster::MAX_SIDE);
        let mut took_too_long = false;
        loop {
            // Larger cells reach farther past the page.
            let shown = page.map_or(Some(self.bounds), |page| self.shown_on(page, pixels_per_point, max_side));
            let Some(bounds) = shown else { return Ok(None) };
            let full = raster_size(bounds, pixels_per_point, self.contour, ContourRaster::MAX_SIDE);
            let (width, height) = raster_size(bounds, pixels_per_point, self.contour, max_side);
            let is_reduced = (width, height) != full;
            let (columns, rows) = (f64::from(width), f64::from(height));
            let to_cells =
                Affine::scale_non_uniform(columns / bounds.width(), rows / bounds.height()) * Affine::translate(-bounds.origin().to_vec2());
            if !to_cells.is_finite() || !to_cells.inverse().is_finite() {
                return Err(ContourRasterError);
            }
            let cells = Cells { x0: 0, y0: 0, x1: width.into(), y1: height.into() };
            let count = cells.width() * cells.height();
            let mut rgba = vec![0; count * 4];
            let mut given = 0usize;
            let mut has_stop_transparency = took_too_long && self.has_translucent_stops;
            let mut has_visible_samples = false;
            let work = self.colors(to_cells, cells, true, max_work, |x, y, cell| {
                given += 1;
                has_stop_transparency |= cell.coverage > 0.0 && cell.opacity < 1.0;
                has_visible_samples |= cell.coverage > 0.0 && cell.opacity > 0.0;
                if let Some(pixel) = rgba.as_chunks_mut::<4>().0.get_mut(cells.index(x, y)) {
                    *pixel = cell.rgba;
                }
            });
            if work.is_some() {
                // Larger cells that step over all of the paint are no picture of it. The caller
                // reports an error, and leaves out paint that is known to show nothing.
                if took_too_long && !has_visible_samples {
                    return Err(ContourRasterError);
                }
                return Ok(Some(ContourRaster { bounds, width, height, rgba, has_stop_transparency, has_visible_samples, is_reduced }));
            }
            let fewer = self.fewer_cells(count, given as f64 / count as f64, max_work);
            max_side = (columns.max(rows) * (fewer as f64 / count as f64).sqrt()).floor();
            if max_side < 1.0 {
                return Err(ContourRasterError);
            }
            took_too_long = true;
        }
    }

    /// Give `put` the column, row and color of each of `cells`, in no set order. `to_cells` maps the
    /// path's space to the grid, where a cell is one unit wide and high, and must have an inverse. An
    /// outward gradient paints its first stop inside the region and reaches its last stop at its
    /// outer edge. With `soft`, the alpha fades over the cells that the edge of the paint crosses;
    /// without it, the caller clips the cells to that edge.
    ///
    /// A cell has the same color whatever `cells` it is sampled with. Returns the work: how many
    /// distances to an edge or sharp corner were measured, and how often an edge was looked up for a
    /// row. `None` when that passed `max_work`, and then `put` did not get every cell.
    pub fn colors(&self, to_cells: Affine, cells: Cells, soft: bool, max_work: usize, mut put: impl FnMut(i64, i64, ContourCell)) -> Option<usize> {
        let [a, b, c, d, _, _] = to_cells.inverse().as_coeffs();
        let (across, down) = (Vec2::new(a, b), Vec2::new(c, d));
        let outward = self.is_outward();
        let mut last = (f32::NAN, [0.0; 4]);
        self.distances(to_cells, cells, max_work, |x, y, signed, normal| {
            let (depth, inside) = if outward { (-signed, signed + self.contour.distance) } else { (signed, signed) };
            let t = (depth / self.contour.distance).clamp(0.0, 1.0) as f32;
            if t != last.0 {
                last = (t, self.ramp.at(t));
            }
            let [r, g, b, opacity] = last.1;
            let q = |v: f32, noise: f32| (v * 255.0 + noise).round().clamp(0.0, 255.0) as u8;
            let channel = |v, id| q(v, if self.dither { dither_noise(v, self.paper, (x as u32, y as u32), id) } else { 0.0 });
            let coverage = if soft {
                let footprint = normal.dot(across).abs() + normal.dot(down).abs();
                (0.5 + inside / footprint).clamp(0.0, 1.0) as f32
            } else {
                1.0
            };
            put(x, y, ContourCell { rgba: [channel(r, 0), channel(g, 1), channel(b, 2), q(opacity * coverage, 0.0)], opacity, coverage });
        })
    }

    /// Give `put` each of `cells` with the distance of its center from the outline, positive inside
    /// the region, and how fast the distance grows across the grid. Past the reach of the gradient the
    /// distance is only known to be past it. Around a sharp corner, the distance is the one whose
    /// spike has the cell on its edge. Returns the work, or `None` past `max_work`, as
    /// [`Self::colors`] does.
    fn distances(&self, to_cells: Affine, cells: Cells, max_work: usize, put: impl FnMut(i64, i64, f64, Vec2)) -> Option<usize> {
        if cells.is_empty() {
            return Some(0);
        }
        let to_path = to_cells.inverse();
        let [a, b, c, d, _, _] = to_path.as_coeffs();
        let diagonal = Vec2::new(a + c, b + d).hypot().max(Vec2::new(a - c, b - d).hypot());
        let placed: Vec<(Point, Point)> = self.edges.iter().map(|e| (to_cells * e.start, to_cells * e.end)).collect();
        let mut sampler = Sampler {
            to_path,
            cells,
            radius: BLOCKS.map(|side| 0.5 * side as f64 * diagonal),
            reach: self.contour.distance,
            exact_depths: &self.exact_depths,
            outward: self.is_outward(),
            near: [self.edges.clone(), Vec::new(), Vec::new(), Vec::new()],
            corners: [self.corners.clone(), Vec::new(), Vec::new(), Vec::new()],
            squares: Vec::new(),
            first_row: 0,
            crossings: Vec::new(),
            work: 0,
            max_work,
            put,
        };
        // Blocks start at multiples of their side, so a cell is in the same block in every range.
        let [side, ..] = BLOCKS;
        let mut y = cells.y0.div_euclid(side) * side;
        while y < cells.y1 && sampler.work <= max_work {
            sampler.cross(&placed, y.max(cells.y0)..(y + side).min(cells.y1));
            let mut x = cells.x0.div_euclid(side) * side;
            while x < cells.x1 {
                sampler.block(0, x, y);
                x += side;
            }
            y += side;
        }
        (sampler.work <= max_work).then_some(sampler.work)
    }
}

/// The walk over the blocks of a range of cells ([`ContourField::distances`]).
struct Sampler<'a, F> {
    to_path: Affine,
    cells: Cells,
    /// How far a block of each side in [`BLOCKS`] reaches from its center, in the path's space.
    radius: [f64; BLOCKS.len()],
    /// The gradient's distance.
    reach: f64,
    /// Sorted, disjoint depth ranges where cells need exact distances.
    exact_depths: &'a [(f64, f64)],
    outward: bool,
    /// All edges, then the ones that can be nearest to a cell of the current block of each side.
    near: [Vec<Edge>; BLOCKS.len() + 1],
    /// All sharp corners, then the ones whose spikes can reach the current block of each side.
    corners: [Vec<OutwardCorner>; BLOCKS.len() + 1],
    /// Squared distances of the edges from the center of a block.
    squares: Vec<f64>,
    /// The row `crossings` starts at.
    first_row: i64,
    /// Where each row passes into or out of the region, from right to left.
    crossings: Vec<Vec<f64>>,
    /// The work so far ([`ContourField::colors`]).
    work: usize,
    /// The work past which no other block is sampled.
    max_work: usize,
    put: F,
}

impl<F: FnMut(i64, i64, f64, Vec2)> Sampler<'_, F> {
    /// Find where the centers of `rows` cross the edges, given in cells.
    fn cross(&mut self, edges: &[(Point, Point)], rows: std::ops::Range<i64>) {
        let mut found: Vec<Vec<(f64, i32)>> = vec![Vec::new(); (rows.end - rows.start) as usize];
        for &(p, q) in edges {
            let (top, bottom, turn) = if p.y <= q.y { (p, q, 1) } else { (q, p, -1) };
            // An edge holds the centers from its top up to, but not at, its bottom.
            let (first, end) = ((top.y - 0.5).ceil() as i64, (bottom.y - 0.5).ceil() as i64);
            for row in first.max(rows.start)..end.min(rows.end) {
                let along = (row as f64 + 0.5 - top.y) / (bottom.y - top.y);
                if let Some(found) = found.get_mut((row - rows.start) as usize) {
                    found.push((top.x + (bottom.x - top.x) * along, turn));
                }
            }
        }
        self.work += edges.len() + found.iter().map(Vec::len).sum::<usize>();
        self.first_row = rows.start;
        self.crossings.clear();
        self.crossings.extend(found.into_iter().map(|mut row| {
            row.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
            let mut winding = 0;
            row.retain(|(_, turn)| {
                let was = winding != 0;
                winding += turn;
                was != (winding != 0)
            });
            row.into_iter().map(|(x, _)| x).collect()
        }));
    }

    /// Whether the center of a cell of the current rows is inside the region.
    fn inside(&self, x: i64, y: i64) -> bool {
        let center = x as f64 + 0.5;
        self.crossings.get((y - self.first_row) as usize).is_some_and(|row| row.partition_point(|at| *at > center) % 2 == 1)
    }

    /// Sample the cells of the block of side `BLOCKS[level]` that starts at column `x` and row `y`.
    fn block(&mut self, level: usize, x: i64, y: i64) {
        let (Some(&side), Some(&radius)) = (BLOCKS.get(level), self.radius.get(level)) else { return };
        let cells = Cells { x0: x, y0: y, x1: x + side, y1: y + side }.intersect(self.cells);
        if cells.is_empty() || self.work > self.max_work {
            return;
        }
        let half = 0.5 * side as f64;
        let center = self.to_path * Point::new(x as f64 + half, y as f64 + half);
        let (from, to) = self.near.split_at_mut(level + 1);
        let (Some(from), Some(to)) = (from.last(), to.first_mut()) else { return };
        self.work += from.len();
        self.squares.clear();
        self.squares.extend(from.iter().map(|e| e.offset(center).hypot2()));
        let distance = self.squares.iter().copied().fold(f64::INFINITY, f64::min).sqrt();
        // A cell is at most `radius` from the center, so an edge this much farther than the nearest
        // one is not the nearest to any cell.
        let limit = ((distance + 2.0 * radius) * (1.0 + 1e-9)).powi(2);
        to.clear();
        to.extend(from.iter().zip(&self.squares).filter(|(_, square)| **square <= limit).map(|(e, _)| *e));
        let (from, to) = self.corners.split_at_mut(level + 1);
        let (Some(from), Some(to)) = (from.last(), to.first_mut()) else { return };
        self.work += from.len();
        to.clear();
        // Only the spikes that can be nearer than the outline and than every spike that has the block.
        let least = from.iter().filter_map(|corner| corner.most_within(center, radius)).fold(self.reach.min(distance + radius), f64::min);
        to.extend(from.iter().filter(|corner| corner.may_reach(center, 2.0 * radius, least)));
        let spiked = !to.is_empty();
        // No edge crosses a block that is farther from all of them than it reaches.
        let side_of_outline = (distance > radius).then(|| self.inside(cells.x0, cells.y0));
        if let Some(inside) = side_of_outline {
            // The ramp runs on one side of the outline, up to its distance.
            let past = if inside == self.outward { 0.0 } else { self.reach };
            if distance > past + 2.0 * radius && (inside || !spiked) {
                let signed = if inside { distance } else { -distance };
                for y in cells.y0..cells.y1 {
                    for x in cells.x0..cells.x1 {
                        (self.put)(x, y, signed, Vec2::new(1.0, 0.0));
                    }
                }
                return;
            }
        }
        if let Some(&step) = BLOCKS.get(level + 1) {
            for y in (y..y + side).step_by(step as usize) {
                for x in (x..x + side).step_by(step as usize) {
                    self.block(level + 1, x, y);
                }
            }
            return;
        }
        self.leaf(x, y, cells, distance, side_of_outline);
    }

    /// Sample `cells`, those of the smallest block that starts at column `x` and row `y`.
    /// `distance` is the distance from its center to the nearest edge.
    /// `side_of_outline` tells whether a block that no edge crosses is inside the region.
    fn leaf(&mut self, x: i64, y: i64, cells: Cells, distance: f64, side_of_outline: Option<bool>) {
        let [.., side] = BLOCKS;
        let count = self.near.last().map_or(0, Vec::len) + self.corners.last().map_or(0, Vec::len);
        let points = |step: i64| ((side / step + 1) * (side / step + 1)) as usize;
        // A mix misses the distance by at most half the diagonal between the points it mixes. Points
        // are only as far apart as keeps that within 1/256 of the ramp.
        let [.., radius] = self.radius;
        let close = |step: i64| radius * step as f64 / side as f64 <= self.reach / 256.0;
        let mixes = count * (side * side) as usize > MAX_BLOCK_WORK && close(2);
        // Every cell's distance from the outline is within `radius` of the one of the block's center. A
        // spike can be any amount nearer.
        let spiked = side_of_outline == Some(false) && self.corners.last().is_some_and(|corners| !corners.is_empty());
        let nearest = if spiked { 0.0 } else { distance - radius };
        let exact = || {
            let next = self.exact_depths.partition_point(|&(_, end)| end < nearest);
            self.exact_depths.get(next).is_some_and(|&(start, _)| start <= distance + radius)
        };
        let mixes = mixes && !exact();
        if let Some(inside) = side_of_outline.filter(|_| mixes) {
            // Many edges about as near as each other, as around the center of a circle: measure a few
            // points and mix between them.
            let mut steps = [2, 4, side].into_iter().filter(|step| close(*step));
            let step = steps.clone().find(|step| count * points(*step) <= MAX_BLOCK_WORK).or_else(|| steps.next_back()).unwrap_or(2);
            let along = side / step + 1;
            let mut measured = Vec::with_capacity(points(step));
            for j in 0..along {
                for i in 0..along {
                    measured.push(self.signed(Point::new((x + i * step) as f64, (y + j * step) as f64), inside).0);
                }
            }
            let half = 0.5 * side as f64;
            let normal = self.signed(Point::new(x as f64 + half, y as f64 + half), inside).1;
            let at = |i: i64, j: i64| measured.get((j * along + i) as usize).copied().unwrap_or_default();
            let mix = |a: f64, b: f64, t: f64| a + (b - a) * t;
            for row in cells.y0..cells.y1 {
                let (j, v) = ((row - y) / step, ((row - y) % step) as f64);
                let v = (v + 0.5) / step as f64;
                for column in cells.x0..cells.x1 {
                    let (i, u) = ((column - x) / step, ((column - x) % step) as f64);
                    let u = (u + 0.5) / step as f64;
                    let signed = mix(mix(at(i, j), at(i + 1, j), u), mix(at(i, j + 1), at(i + 1, j + 1), u), v);
                    (self.put)(column, row, signed, normal);
                }
            }
            return;
        }
        for row in cells.y0..cells.y1 {
            for column in cells.x0..cells.x1 {
                let inside = side_of_outline.unwrap_or_else(|| self.inside(column, row));
                let (signed, normal) = self.signed(Point::new(column as f64 + 0.5, row as f64 + 0.5), inside);
                (self.put)(column, row, signed, normal);
            }
        }
    }

    /// The distance of `p`, in cells, from the outline, or outside the region from a nearer spike of
    /// the current smallest block, and how fast it grows. It is positive with `inside`.
    fn signed(&mut self, p: Point, inside: bool) -> (f64, Vec2) {
        let mut found = self.nearest(p);
        if inside {
            return found;
        }
        let p = self.to_path * p;
        let corners = self.corners.last().map_or(&[][..], Vec::as_slice);
        self.work += corners.len();
        for (distance, across) in corners.iter().filter_map(|corner| corner.distance(p)) {
            if distance < found.0 {
                found = (distance, across);
            }
        }
        (-found.0, found.1)
    }

    /// The distance from `p`, in cells, to the nearest edge of the current smallest block, and the
    /// direction across that edge.
    fn nearest(&mut self, p: Point) -> (f64, Vec2) {
        let p = self.to_path * p;
        let mut square = f64::INFINITY;
        let mut normal = Vec2::new(1.0, 0.0);
        let edges = self.near.last().map_or(&[][..], Vec::as_slice);
        self.work += edges.len();
        for e in edges {
            let offset = e.offset(p);
            let distance = offset.hypot2();
            if distance < square {
                square = distance;
                normal = if distance == 0.0 { Vec2::new(-e.vector.y, e.vector.x) } else { offset };
            }
        }
        (square.sqrt(), normal.normalize())
    }
}

/// One baked RGBA image in the path's coordinate space.
#[derive(Clone)]
pub struct ContourRaster {
    pub bounds: Rect,
    pub width: u16,
    pub height: u16,
    /// Unpremultiplied RGBA, top to bottom, with the coverage of the shape in its alpha.
    pub rgba: Vec<u8>,
    /// Whether any covered cell sampled ramp opacity below one, before applying coverage.
    /// An image that was sampled again with larger cells, because the first ones took too long, also
    /// flags any stop below full opacity, which they may have missed.
    pub has_stop_transparency: bool,
    /// Whether any covered cell sampled positive ramp opacity, before quantizing alpha.
    pub has_visible_samples: bool,
    /// Whether the cells are larger than its resolution and [`Self::MAX_SIDE`] ask for, because a
    /// dense outline takes too long to sample or because of the limit of [`Self::within`]. Parts of the paint that
    /// are thinner than a cell may be missing.
    pub is_reduced: bool,
}

impl ContourRaster {
    /// The warning for a file that holds an image with [`Self::is_reduced`].
    pub const REDUCED_WARNING: &str = "a contour gradient is exported at a lower resolution, and thin parts of it may be missing";

    /// Most cells along a side of an image, as for the other gradients that are exported as images.
    pub const MAX_SIDE: f64 = 4096.0;
    /// The least that a limit on the size of one image leaves along a side. Only an image that its
    /// file has no room for ([`Self::coarser_side`]) or that takes too long has fewer cells.
    pub const MIN_SIDE_LIMIT: f64 = COARSE_SIDE;

    /// Cheap rejection before doing any work on an oversized outline.
    pub fn can_sample(path: &BezPath) -> bool {
        ContourField::can_sample(path)
    }

    /// Sample the fill-rule interior of the path. Outward paints the first stop inside
    /// the shape and reaches the last stop just before the outer edge.
    ///
    /// The image has `pixels_per_point`, or fewer when a side would pass [`Self::MAX_SIDE`] or when
    /// the distances to a dense outline would take too long. An empty filled region returns
    /// `Ok(None)`.
    pub fn new(
        g: &GradientPaint,
        path: &BezPath,
        even_odd: bool,
        pixels_per_point: f64,
        fill: bool,
        rgb: &dyn Fn(&Color) -> [f32; 3],
    ) -> Result<Option<Self>, ContourRasterError> {
        Self::within(g, path, even_odd, pixels_per_point, fill, Self::MAX_SIDE, rgb)
    }

    /// [`Self::new`] for a file that shows `page` of the path's space. A large image, or one that takes
    /// long to sample, covers only what `page` shows of the contour, and a sample around it.
    /// `Ok(None)` when `page` shows none of a contour that large.
    pub fn on_page(
        g: &GradientPaint,
        path: &BezPath,
        even_odd: bool,
        pixels_per_point: f64,
        fill: bool,
        page: Rect,
        rgb: &dyn Fn(&Color) -> [f32; 3],
    ) -> Result<Option<Self>, ContourRasterError> {
        Self::within_on_page(g, path, even_odd, pixels_per_point, fill, (Self::MAX_SIDE, Some(page)), rgb)
    }

    /// [`Self::new`] with at most `max_side` cells along a side. A NaN limit returns an error
    /// when there is a contour to rasterize.
    pub fn within(
        g: &GradientPaint,
        path: &BezPath,
        even_odd: bool,
        pixels_per_point: f64,
        fill: bool,
        max_side: f64,
        rgb: &dyn Fn(&Color) -> [f32; 3],
    ) -> Result<Option<Self>, ContourRasterError> {
        Self::within_on_page(g, path, even_odd, pixels_per_point, fill, (max_side, None), rgb)
    }

    /// [`Self::within`], or [`Self::on_page`] with at most `max_side` cells along a side.
    pub fn within_on_page(
        g: &GradientPaint,
        path: &BezPath,
        even_odd: bool,
        pixels_per_point: f64,
        fill: bool,
        (max_side, page): (f64, Option<Rect>),
        rgb: &dyn Fn(&Color) -> [f32; 3],
    ) -> Result<Option<Self>, ContourRasterError> {
        let Some(field) = ContourField::new(g, path, even_odd, pixels_per_point, fill, rgb)? else {
            return Ok(None);
        };
        field.image_within(pixels_per_point, max_side, page)
    }

    /// [`Self::within_on_page`] of a fill whose channels are as `inks` gives them. A channel without ink is
    /// `paper`: 0 for ink amounts, and 1 for colors and complemented amounts. Dither's noise adds no ink to it.
    pub fn of_inks(
        g: &GradientPaint,
        path: &BezPath,
        even_odd: bool,
        pixels_per_point: f64,
        (max_side, page): (f64, Option<Rect>),
        paper: f32,
        inks: &dyn Fn(&Color) -> [f32; 3],
    ) -> Result<Option<Self>, ContourRasterError> {
        let Some(mut field) = ContourField::new(g, path, even_odd, pixels_per_point, true, inks)? else {
            return Ok(None);
        };
        field.paper = paper;
        field.image_within(pixels_per_point, max_side, page)
    }

    /// The area covered by cells at or above `alpha`, for output formats without soft masks.
    /// Neighboring cells on a row share one rectangle. None if the outline would exceed the
    /// writer's path budget; an image of [`Self::coarser_side`] has a shorter one.
    pub fn coverage_path(&self, alpha: u8, max_elements: usize) -> Option<BezPath> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let width = usize::from(self.width);
        let (dx, dy) = (self.bounds.width() / f64::from(self.width), self.bounds.height() / f64::from(self.height));
        let mut mask = BezPath::new();
        for (y, row) in self.rgba.chunks_exact(width * 4).enumerate() {
            let mut x = 0;
            while x < width {
                let start = x;
                while x < width && row[4 * x + 3] >= alpha {
                    x += 1;
                }
                if start < x {
                    let y0 = self.bounds.y0 + y as f64 * dy;
                    let x0 = self.bounds.x0 + start as f64 * dx;
                    let x1 = self.bounds.x0 + x as f64 * dx;
                    mask.extend(Rect::new(x0, y0, x1, y0 + dy).to_path(0.1));
                    if mask.elements().len() > max_elements {
                        return None;
                    }
                }
                x += 1;
            }
        }
        Some(mask)
    }

    /// The most cells along a side to sample the gradient with next ([`Self::within`]) when the file
    /// has no room for this image or for its outline. None when the image is already a coarse one.
    pub fn coarser_side(&self) -> Option<f64> {
        let long = f64::from(self.width.max(self.height));
        Some((0.5 * long).floor()).filter(|side| *side >= LEAST_SIDE)
    }

    /// Whether this coarser image of the same paint shows the parts that `finer` does and the gaps
    /// between them. The cells at or above `alpha` count as painted. A part or a gap that is at least
    /// as large as a cell of this image keeps some of its cells. Three quarters of the painted cells
    /// stay painted, which holds for bars two cells of this image wide, and the filled gaps take at
    /// most half as many cells as the paint. The images can cover different boxes, as those of what a
    /// page shows do: only the cells of `finer` in this one's box are compared.
    pub fn keeps_parts_of(&self, finer: &Self, alpha: u8) -> bool {
        let (width, height) = (usize::from(finer.width), usize::from(finer.height));
        let (columns, rows) = (usize::from(self.width), usize::from(self.height));
        if width == 0 || height == 0 || columns == 0 || rows == 0 {
            return true;
        }
        let covers = |image: &Self, i: usize| image.rgba.get(4 * i + 3).is_some_and(|a| *a >= alpha);
        // The column or row here around the center of each one of `finer`, and how many of those one here
        // is as long as.
        let along = |here: (f64, f64, usize), there: (f64, f64, usize)| -> (Vec<Option<usize>>, usize) {
            let ((from, length, cells), (start, extent, count)) = (here, there);
            if (from, length) == (start, extent) {
                return ((0..count).map(|i| Some((2 * i + 1) * cells / (2 * count))).collect(), count.div_ceil(cells));
            }
            let pitch = extent / count as f64;
            let at = |i: usize| (start + (i as f64 + 0.5) * pitch - from) / length * cells as f64;
            let inside = |at: f64| (at >= 0.0 && at < cells as f64).then_some(at as usize);
            ((0..count).map(|i| inside(at(i))).collect(), (length / cells as f64 / pitch).ceil().max(1.0) as usize)
        };
        let (here, there) = (self.bounds, finer.bounds);
        let (column_of, per_column) = along((here.x0, here.width(), columns), (there.x0, there.width(), width));
        let (row_of, per_row) = along((here.y0, here.height(), rows), (there.y0, there.height(), height));
        // Is the cell here around the center of a cell of `finer` painted? None past this image's box.
        let painted_here = |i: usize| {
            let (column, row) = ((*column_of.get(i % width)?)?, (*row_of.get(i / width)?)?);
            Some(covers(self, row * columns + column))
        };
        let painted: Vec<bool> = (0..width * height).map(|i| covers(finer, i)).collect();
        // The clear cells with paint on both sides, at most four cells of this image apart. A wider
        // gap always keeps some of its cells.
        let mut gaps = vec![false; painted.len()];
        let across = (height, width, width, 1, 4 * per_column);
        let down = (width, 1, height, width, 4 * per_row);
        for (lines, next_line, cells, next_cell, widest) in [across, down] {
            for line in 0..lines {
                let at = |cell: usize| line * next_line + cell * next_cell;
                let mut last = None;
                for cell in (0..cells).filter(|cell| painted.get(at(*cell)) == Some(&true)) {
                    if let Some(last) = last.replace(cell)
                        && cell - last <= widest
                    {
                        for gap in last + 1..cell {
                            if let Some(gap) = gaps.get_mut(at(gap)) {
                                *gap = true;
                            }
                        }
                    }
                }
            }
        }
        // Paint past this image's box is not compared.
        let painted: Vec<bool> = painted.into_iter().enumerate().map(|(i, paint)| paint && painted_here(i).is_some()).collect();
        let cell = if here == there { (width * height).div_ceil(columns * rows) } else { per_column * per_row };
        let Some((paint, lost)) = lost_cells(painted, width, cell, |i| painted_here(i) != Some(false)) else { return false };
        let Some((_, filled)) = lost_cells(gaps, width, cell, |i| painted_here(i) != Some(true)) else { return false };
        4 * lost <= paint && 2 * filled <= paint
    }
}

/// The region a path fills, without overlaps, at the path's own size, with its measures.
struct Measured {
    region: PathData,
    corners: Vec<OutwardCorner>,
    bounds: Rect,
    edges: Vec<Edge>,
}

/// How a path is enlarged while its overlaps are resolved: `scale` times about `center`.
#[derive(Clone, Copy)]
struct Enlarged {
    scale: f64,
    center: Vec2,
}

impl Enlarged {
    /// A path at its own size and place.
    const NOT: Self = Self { scale: 1.0, center: Vec2::ZERO };

    /// How a path is brought to this size.
    fn map(self) -> Affine {
        Affine::scale(self.scale) * Affine::translate(-self.center)
    }
}

/// The region `path` fills, without overlaps, as `contour` is measured on it: enlarged by the map
/// given with it, which scales by the number given last. `None` when the gradient cannot be measured
/// on the path, which then shows the first stop inside it, or the path fills nothing.
pub(crate) fn enlarged_region(path: &BezPath, rule: FillRule, contour: ContourGradient) -> Option<(PathData, Affine, f64)> {
    if !ContourField::can_sample(path) {
        return None;
    }
    let mut large = enlargement(path, contour);
    let mut found = measured(path, rule, contour, 1.0, large);
    if found.is_err() && large.scale > 1.0 {
        large = Enlarged::NOT;
        found = measured(path, rule, contour, 1.0, large);
    }
    let there = large.map();
    Some((found.ok()??.region.transformed(there), there, large.scale))
}

/// The region `path` fills, resolved at the size of `large` and measured for `contour`. `None` for a
/// path that fills nothing.
fn measured(
    path: &BezPath,
    rule: FillRule,
    contour: ContourGradient,
    cells_per_point: f64,
    large: Enlarged,
) -> Result<Option<Measured>, ContourRasterError> {
    let Enlarged { scale, center } = large;
    let there = Affine::scale(scale) * Affine::translate(-center);
    // Resolve nonzero overlaps and holes before measuring distances. An internal edge
    // can cross the original path and still leave the same fill on both sides.
    let region = craft_pathops::try_normalize(&PathData::from_bezpath(&(there * path)), rule).map_err(|_| ContourRasterError)?;
    if region.is_empty() {
        return Ok(None);
    }
    let region = region.transformed(Affine::translate(center) * Affine::scale(scale.recip()));
    let path = region.to_bezpath();
    if !ContourField::can_sample(&path) {
        return Err(ContourRasterError);
    }
    let shape = path.bounding_box();
    let corners = if contour.is_sharp() { OutwardCorner::of(&region) } else { Vec::new() };
    let bounds = if contour.is_sharp() { spiked_box(shape, &corners, contour.distance) } else { contour.bounds(shape) };
    if !bounds.is_finite() || shape.width() <= 0.0 || shape.height() <= 0.0 || bounds.width() <= 0.0 || bounds.height() <= 0.0 {
        return Err(ContourRasterError);
    }
    let tolerance = |cell: f64| (0.25 * cell).min(contour.distance * 0.05).max(1e-7);
    let edges = flattened(&path, tolerance(cells_per_point.recip()), tolerance(bounds.width().max(bounds.height()) / COARSE_SIDE));
    Ok(Some(Measured { region, corners, bounds, edges: edges.ok_or(ContourRasterError)? }))
}

/// How far `points` reach across the direction they are spread along most, so a thin shape is as thin
/// at any angle, or across an axis when that is less.
fn thickness(points: &[Point]) -> f64 {
    let count = points.len().max(1) as f64;
    let middle = points.iter().map(|p| p.to_vec2()).sum::<Vec2>() / count;
    let (mut xx, mut yy, mut xy) = (0.0, 0.0, 0.0);
    for p in points {
        let v = p.to_vec2() - middle;
        (xx, yy, xy) = (xx + v.x * v.x, yy + v.y * v.y, xy + v.x * v.y);
    }
    let along = 0.5 * (2.0 * xy).atan2(xx - yy);
    let reach = |across: Vec2| {
        let at = points.iter().map(|p| (p.to_vec2() - middle).dot(across));
        let (low, high) = at.fold((0.0_f64, 0.0_f64), |(low, high), v| (low.min(v), high.max(v)));
        high - low
    };
    reach(Vec2::new(1.0, 0.0)).min(reach(Vec2::new(0.0, 1.0))).min(reach(Vec2::new(-along.sin(), along.cos())))
}

/// How many times to enlarge `path` before its overlaps are resolved and it is grown by `contour`:
/// both keep a fixed precision that a tiny path, such as a glyph of type drawn a thousandfold, is
/// lost in. The thickest subpath decides, since a whole line of tiny type is one path: a path with
/// one at least [`REGION_SIDE`] thick keeps its size. The view's zoom takes no part, so a path looks
/// the same at every zoom. The path is enlarged about its middle, so one far from the origin is
/// enlarged as much. A power of two about a whole point, which keeps the rounding on the way back
/// small.
fn enlargement(path: &BezPath, contour: ContourGradient) -> Enlarged {
    let mut thickest = 0.0_f64;
    let mut subpath: Vec<Point> = vec![];
    for el in path.elements() {
        match el {
            PathEl::MoveTo(p) => {
                thickest = thickest.max(thickness(&subpath));
                subpath.clear();
                subpath.push(*p);
            }
            PathEl::LineTo(p) => subpath.push(*p),
            PathEl::QuadTo(a, p) => subpath.extend([*a, *p]),
            PathEl::CurveTo(a, b, p) => subpath.extend([*a, *b, *p]),
            PathEl::ClosePath => {}
        }
    }
    thickest = thickest.max(thickness(&subpath));
    let grown = contour.bounds(path.control_box());
    let center = grown.center().round().to_vec2();
    let near = grown - center;
    let reach = near.x0.abs().max(near.x1.abs()).max(near.y0.abs()).max(near.y1.abs());
    let scale = (REGION_SIDE / thickest).log2().ceil().min((MAX_COORD / reach).log2().floor());
    if scale.is_finite() && scale > 0.0 { Enlarged { scale: scale.exp2(), center } } else { Enlarged::NOT }
}

/// How many cells are set in `cells`, rows of `width`, and how many of those `kept` refuses. None
/// when it refuses every cell of a connected part of at least `least` cells.
fn lost_cells(mut cells: Vec<bool>, width: usize, least: usize, kept: impl Fn(usize) -> bool) -> Option<(usize, usize)> {
    let (mut all, mut lost) = (0, 0);
    let mut stack = vec![];
    for start in 0..cells.len() {
        if !cells.get_mut(start).is_some_and(std::mem::take) {
            continue;
        }
        let (mut part, mut part_lost) = (0, 0);
        stack.push(start);
        while let Some(i) = stack.pop() {
            part += 1;
            part_lost += usize::from(!kept(i));
            let x = i % width;
            let sides = [(x > 0).then(|| i - 1), (x + 1 < width).then_some(i + 1), i.checked_sub(width), Some(i + width)];
            for next in sides.into_iter().flatten() {
                if cells.get_mut(next).is_some_and(std::mem::take) {
                    stack.push(next);
                }
            }
        }
        if part_lost == part && part >= least {
            return None;
        }
        all += part;
        lost += part_lost;
    }
    Some((all, lost))
}

/// The cells across and down an image of `bounds` at `pixels_per_point`, at most `max_side` a side.
fn raster_size(bounds: Rect, pixels_per_point: f64, contour: ContourGradient, max_side: f64) -> (u16, u16) {
    let samples = |length: f64, pitch: f64| (length * pitch).floor().clamp(1.0, max_side) as u16;
    let (long, short) = (bounds.width().max(bounds.height()), bounds.width().min(bounds.height()));
    let scale = pixels_per_point.min(max_side / long);
    let along = samples(long, scale);
    let mut across = samples(short, scale);
    if contour.direction == ContourDirection::Outward {
        // The scale of a long shape can leave the only cell across it inside the shape. Two cells
        // in the band keep the band visible.
        across = across.max(samples(short, pixels_per_point.min(2.0 / contour.distance)));
    }
    if bounds.width() >= bounds.height() { (along, across) } else { (across, along) }
}

#[derive(Clone, Copy)]
struct Edge {
    start: Point,
    /// The very point the next edge starts at, so a row through it crosses the outline once there.
    end: Point,
    vector: Vec2,
    length_squared: f64,
}

impl Edge {
    /// From the nearest point of the edge to `p`.
    fn offset(&self, p: Point) -> Vec2 {
        edge_offset(self.start, self.vector, self.length_squared, p)
    }
}

fn push_edge(edges: &mut Vec<Edge>, start: Point, end: Point) -> Option<()> {
    if !start.is_finite() || !end.is_finite() || edges.len() >= MAX_EDGES {
        return None;
    }
    let vector = end - start;
    let length_squared = vector.hypot2();
    if !length_squared.is_finite() {
        return None;
    }
    if length_squared > 0.0 {
        edges.push(Edge { start, end, vector, length_squared });
    }
    Some(())
}

fn distance_squared(start: Point, vector: Vec2, length_squared: f64, p: Point) -> f64 {
    edge_offset(start, vector, length_squared, p).hypot2()
}

fn edge_offset(start: Point, vector: Vec2, length_squared: f64, p: Point) -> Vec2 {
    let from = p - start;
    let fraction = if length_squared == 0.0 { 0.0 } else { (from.dot(vector) / length_squared).clamp(0.0, 1.0) };
    from - vector * fraction
}

fn curve_edges(edges: &mut Vec<Edge>, curve: CubicBez, tolerance_squared: f64, depth: u8) -> Option<()> {
    if !curve.is_finite() {
        return None;
    }
    let vector = curve.p3 - curve.p0;
    let len = vector.hypot2();
    let close = |p| distance_squared(curve.p0, vector, len, p) <= tolerance_squared;
    if depth == MAX_CURVE_DEPTH || (close(curve.p1) && close(curve.p2)) {
        return push_edge(edges, curve.p0, curve.p3);
    }
    let (first, second) = curve.subdivide();
    curve_edges(edges, first, tolerance_squared, depth + 1)?;
    curve_edges(edges, second, tolerance_squared, depth + 1)
}

/// The edges of `path` within `fine` of its curves, or within a looser tolerance, up to `coarse`,
/// when they would be too many.
fn flattened(path: &BezPath, fine: f64, coarse: f64) -> Option<Vec<Edge>> {
    let mut tolerance = fine;
    loop {
        let found = edges(path, tolerance);
        if found.is_some() || tolerance >= coarse {
            return found;
        }
        tolerance = (4.0 * tolerance).min(coarse);
    }
}

fn edges(path: &BezPath, tolerance: f64) -> Option<Vec<Edge>> {
    let mut out = Vec::new();
    let (mut start, mut last) = (Point::ORIGIN, Point::ORIGIN);
    for el in path.elements() {
        last = match *el {
            PathEl::MoveTo(p) => {
                push_edge(&mut out, last, start)?;
                start = p;
                p
            }
            PathEl::LineTo(p) => {
                push_edge(&mut out, last, p)?;
                p
            }
            PathEl::QuadTo(p, end) => {
                let curve = CubicBez::new(last, last + (p - last) * (2.0 / 3.0), end + (p - end) * (2.0 / 3.0), end);
                curve_edges(&mut out, curve, tolerance * tolerance, 0)?;
                end
            }
            PathEl::CurveTo(p1, p2, end) => {
                curve_edges(&mut out, CubicBez::new(last, p1, p2, end), tolerance * tolerance, 0)?;
                end
            }
            PathEl::ClosePath => {
                push_edge(&mut out, last, start)?;
                start
            }
        };
    }
    // The fill of an open subpath implicitly closes with a straight edge.
    push_edge(&mut out, last, start)?;
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::shapes;
    use vectorcraft_doc::color::{ContourCorners, Gradient, GradientKind, GradientStop};

    /// A shape of a hundredth of a point, as a glyph of tiny type that is shown a thousandfold, has
    /// the image and the outer edge that the same shape has at the size it is shown at.
    #[test]
    fn a_tiny_shape_is_sampled_as_the_same_shape_at_its_shown_size() {
        let sampled = |side: f64, direction: ContourDirection| {
            let square = Rect::new(side, side, 2.0 * side, 2.0 * side).to_path(0.1);
            let field = field(&square, side / 4.0, direction, 64.0 / side);
            let image = field.image(64.0 / side, ContourRaster::MAX_SIDE, MAX_IMAGE_WORK).expect("the shape is sampled");
            // The outer edge at the size of the path: the grown region keeps the size it was resolved at.
            (image, if field.is_outward() { field.outer_edge(1.0).expect("the shape grows") } else { field.region.to_bezpath() })
        };
        for (direction, shown) in [(ContourDirection::Inward, 1.0), (ContourDirection::Outward, 1.5)] {
            let ((tiny, edge), (large, _)) = (sampled(0.008, direction), sampled(8.0, direction));
            assert!(tiny.width.abs_diff(large.width) <= 1 && tiny.height.abs_diff(large.height) <= 1, "{direction:?}: {} px", tiny.width);
            let middle = |r: &ContourRaster| {
                let at = 4 * (usize::from(r.height / 2) * usize::from(r.width) + usize::from(r.width / 2));
                [r.rgba[at], r.rgba[at + 1], r.rgba[at + 2], r.rgba[at + 3]]
            };
            assert_eq!(middle(&tiny), middle(&large), "{direction:?}");
            let edge = edge.bounding_box();
            assert!((edge.width() / 0.008 - shown).abs() < 0.01, "{direction:?}: {edge:?}");
        }
    }

    /// The thin strokes of a line of tiny type, one path wider than a tiny shape, stay in the image.
    #[test]
    fn thin_parts_of_a_wide_path_that_is_shown_enlarged_are_kept() {
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        let g = GradientPaint::new(Gradient::new(GradientKind::Contour, stops));
        // 40 bars of 0.004 by 0.1 pt over 20 pt, each 0.4 by 10 pt at 100 times their size.
        let mut path = BezPath::new();
        for i in 0..40 {
            let x = 0.5 * f64::from(i);
            path.extend(Rect::new(x, 0.0, x + 0.004, 0.1).to_path(0.1));
        }
        let field = ContourField::new(&g, &path, false, 100.0, true, &Color::to_rgb).unwrap().expect("the bars are kept");
        assert!(field.image(100.0, ContourRaster::MAX_SIDE, MAX_IMAGE_WORK).unwrap().has_visible_samples);
        assert_eq!(field.region.subpaths.len(), 40);
        let edge = field.region.to_bezpath();
        assert!((edge.bounding_box().width() - 19.504).abs() < 0.001, "{:?}", edge.bounding_box());
    }

    /// A thin shape stays in the image at any angle, also far from the origin.
    #[test]
    fn a_thin_shape_that_is_shown_enlarged_is_kept_at_any_angle() {
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        let g = GradientPaint::new(Gradient::new(GradientKind::Contour, stops));
        let bar = Rect::new(0.0, 0.0, 20.0, 0.004).to_path(0.1);
        for (degrees, x) in [(0.0_f64, 0.0), (30.0, 0.0), (45.0, 0.0), (90.0, 0.0), (0.0, 3e6), (30.0, 3e6)] {
            let path = Affine::translate((x, 0.0)) * Affine::rotate(degrees.to_radians()) * &bar;
            let field = ContourField::new(&g, &path, false, 100.0, true, &Color::to_rgb).unwrap();
            let field = field.unwrap_or_else(|| panic!("the bar at {degrees} degrees and {x} is kept"));
            assert!(field.image(100.0, ContourRaster::MAX_SIDE, MAX_IMAGE_WORK).is_ok(), "{degrees} at {x}");
            let area = (Affine::translate((-x, 0.0)) * field.region.to_bezpath()).area();
            assert!((area.abs() - 0.08).abs() < 0.001, "{degrees} at {x}: {area}");
        }
    }

    /// Dither changes the levels of an ink but puts none of it where the gradient has none, for amounts
    /// that are 0 without ink and for complemented ones.
    #[test]
    fn dither_adds_no_ink_to_a_channel_without_it() {
        let stops = vec![GradientStop::new(0.0, Color::cmyk(0.0, 1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::cmyk(0.0, 0.5, 0.0, 0.0))];
        let square = Rect::new(0.0, 0.0, 64.0, 64.0).to_path(0.1);
        let image = |dither: bool, paper: f32| {
            let g = GradientPaint::new(Gradient { dither, ..Gradient::new(GradientKind::Contour, stops.clone()) });
            let inks = |c: &Color| {
                let [c, m, y, _] = c.to_cmyk();
                [c, m, y].map(|v| (paper - v).abs())
            };
            let raster = ContourRaster::of_inks(&g, &square, false, 1.0, (ContourRaster::MAX_SIDE, None), paper, &inks);
            raster.unwrap().expect("the square is sampled").rgba
        };
        for (paper, level) in [(0.0, 0), (1.0, 255)] {
            let (plain, dithered) = (image(false, paper), image(true, paper));
            assert_ne!(plain, dithered, "the magenta has noise");
            let pixels = dithered.as_chunks::<4>().0;
            assert_eq!(pixels.iter().filter(|p| [p[0], p[2]] != [level; 2]).count(), 0, "cyan and yellow stay without ink");
        }
    }

    /// Dither leaves the full channels of colors as they are, white ones and those of a magenta tint.
    #[test]
    fn dither_leaves_the_full_channels_of_colors() {
        let square = Rect::new(0.0, 0.0, 64.0, 64.0).to_path(0.1);
        let image = |dither: bool| {
            let stops = vec![GradientStop::new(0.0, Color::WHITE), GradientStop::new(1.0, Color::rgb(1.0, 0.5, 1.0))];
            let g = GradientPaint::new(Gradient { dither, ..Gradient::new(GradientKind::Contour, stops) });
            ContourRaster::new(&g, &square, false, 1.0, true, &Color::to_rgb).unwrap().expect("the square is sampled").rgba
        };
        let (plain, dithered) = (image(false), image(true));
        assert_ne!(plain, dithered, "the green has noise");
        let pixels = dithered.as_chunks::<4>().0;
        assert_eq!(pixels.iter().filter(|p| [p[0], p[2]] != [255; 2]).count(), 0, "red and blue stay full");
    }

    fn paint(distance: f64, direction: ContourDirection) -> GradientPaint {
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        let contour = Some(ContourGradient { distance, direction, ..Default::default() });
        GradientPaint { contour, ..GradientPaint::new(Gradient::new(GradientKind::Contour, stops)) }
    }

    /// The field of an outward gradient with sharp corners.
    fn sharp_field(path: &BezPath, distance: f64, scale: f64) -> ContourField {
        let mut g = paint(distance, ContourDirection::Outward);
        g.contour = g.contour.map(|c| ContourGradient { corners: ContourCorners::Sharp, ..c });
        ContourField::new(&g, path, true, scale, true, &Color::to_rgb).unwrap().expect("the path fills an area")
    }

    fn polygon(points: &[(f64, f64)]) -> BezPath {
        let points: Vec<Point> = points.iter().map(|p| Point::from(*p)).collect();
        PathData::single(craft_geom::SubPath::polyline(&points, true)).to_bezpath()
    }

    /// A star with a flat bar, a curved side and a corner of 12 degrees, which passes the miter limit.
    fn spiky() -> BezPath {
        let mut path = polygon(&[(50.0, 0.0), (62.0, 38.0), (100.0, 38.0), (70.0, 60.0), (80.0, 100.0), (50.0, 75.0), (20.0, 100.0), (30.0, 60.0)]);
        path.extend(polygon(&[(0.0, 150.0), (95.0, 160.0), (0.0, 170.0)]));
        path.move_to((120.0, 100.0));
        path.curve_to((150.0, 90.0), (170.0, 120.0), (160.0, 160.0));
        path.line_to((120.0, 160.0));
        path.close_path();
        path
    }

    fn field(path: &BezPath, distance: f64, direction: ContourDirection, scale: f64) -> ContourField {
        let even_odd = true;
        ContourField::new(&paint(distance, direction), path, even_odd, scale, true, &Color::to_rgb).unwrap().expect("the path fills an area")
    }

    /// The colors of `cells`, row by row, and how many distances they took.
    fn sampled(field: &ContourField, to_cells: Affine, cells: Cells) -> (Vec<ContourCell>, usize) {
        let mut out = vec![None; cells.width() * cells.height()];
        let work = field.colors(to_cells, cells, true, usize::MAX, |x, y, cell| {
            let old = out[cells.index(x, y)].replace(cell);
            assert!(old.is_none(), "cell ({x}, {y}) is given once");
        });
        (out.into_iter().map(|c| c.expect("every cell is given")).collect(), work.expect("no limit"))
    }

    /// Horizontal bars half a `pitch` high, `pitch` apart and `width` long.
    fn bars(count: u32, pitch: f64, width: f64) -> BezPath {
        let bar = |i| Rect::from_origin_size((0.0, f64::from(i) * pitch), (width, 0.5 * pitch));
        (0..count).flat_map(|i| bar(i).to_path(0.1)).collect()
    }

    /// Long bars that a view squeezes along their length are all about as near to every cell. The
    /// limit on the work stops them early, and the number of cells to take instead stays within it.
    #[test]
    fn a_stretched_dense_outline_stops_at_the_work_limit() {
        let field = field(&bars(500, 2.0, 1e6), 5.0, ContourDirection::Inward, 0.256);
        let limit = 1 << 20;
        let sampled = |k: f64| {
            let cells = Cells::covering(Rect::new(0.0, 0.0, 512.0 * k, 256.0 * k));
            let mut given = 0;
            let work = field.colors(Affine::scale_non_uniform(512e-6 * k, 0.256 * k), cells, false, limit, |_, _, _| given += 1);
            (cells.width() * cells.height(), given, work)
        };
        let (cells, given, work) = sampled(1.0);
        assert!(work.is_none() && given < cells / 10, "{given} of {cells} cells, {work:?}");
        let fewer = field.fewer_cells(cells, given as f64 / cells as f64, limit);
        assert!(fewer > 0 && fewer <= cells / 4, "{fewer} of {cells} cells");
        let (coarse, given, work) = sampled((fewer as f64 / cells as f64).sqrt());
        assert!(given == coarse && work.is_some_and(|work| work <= limit), "{given} of {coarse} cells, {work:?}");
    }

    /// An image whose cells would take more than the limit has larger ones and still shows the shape.
    #[test]
    fn an_image_past_the_work_limit_has_larger_cells() {
        let mut g = paint(5.0, ContourDirection::Inward);
        // The translucent band is deeper than any part of the bars.
        g.gradient.stops = vec![
            GradientStop::new(0.0, Color::BLACK),
            GradientStop::new(0.49, Color::BLACK),
            GradientStop { opacity: 0.5, ..GradientStop::new(0.5, Color::BLACK) },
            GradientStop::new(0.51, Color::BLACK),
            GradientStop::new(1.0, Color::WHITE),
        ];
        let bars = bars(200, 1.0, 200.0);
        let field = ContourField::new(&g, &bars, true, 2.0, true, &Color::to_rgb).unwrap().expect("the bars fill an area");
        let fine = field.image(2.0, ContourRaster::MAX_SIDE, usize::MAX).unwrap();
        let coarse = field.image(2.0, ContourRaster::MAX_SIDE, 400_000).unwrap();
        assert!(coarse.width < fine.width && coarse.height < fine.height, "{} by {}", coarse.width, coarse.height);
        assert!(coarse.has_visible_samples);
        assert!(coarse.is_reduced && !fine.is_reduced, "a writer can report the larger cells");
        assert!(!fine.has_stop_transparency && coarse.has_stop_transparency);
        assert_eq!(coarse.bounds, fine.bounds);
        assert!(field.image(2.0, ContourRaster::MAX_SIDE, 10).is_err(), "no image is within so little work");
        let mut unseen = paint(5.0, ContourDirection::Inward);
        unseen.gradient.stops.iter_mut().for_each(|stop| stop.opacity = 0.0);
        let unseen = ContourField::new(&unseen, &bars, true, 2.0, true, &Color::to_rgb).unwrap().expect("the bars fill an area");
        assert!(!unseen.image(2.0, ContourRaster::MAX_SIDE, usize::MAX).unwrap().has_visible_samples);
        assert!(unseen.image(2.0, ContourRaster::MAX_SIDE, 400_000).is_err(), "larger cells that show nothing may have missed the paint");
    }

    /// The size that a cache counts for a field includes the stops of its ramp.
    #[test]
    fn the_size_of_a_field_counts_its_stops() {
        let square = Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1);
        let bytes = |count: u16| {
            let stops = (0..count).map(|i| GradientStop::new(f32::from(i) / f32::from(count - 1), Color::BLACK)).collect();
            let g = GradientPaint { gradient: Gradient::new(GradientKind::Contour, stops), ..paint(5.0, ContourDirection::Inward) };
            ContourField::new(&g, &square, false, 1.0, true, &Color::to_rgb).unwrap().expect("the square fills an area").bytes()
        };
        assert!(bytes(1000) - bytes(2) > 900 * std::mem::size_of::<(f32, [f32; 4])>());
    }

    /// An ellipse with a square hole.
    fn ring() -> BezPath {
        let mut path = shapes::ellipse(Rect::new(10.0, 20.0, 90.0, 70.0)).to_bezpath();
        path.extend(Rect::new(40.0, 35.0, 60.0, 55.0).to_path(0.1));
        path
    }

    /// Narrowing down the edges by blocks finds the distance and the side that measuring every edge
    /// for every cell finds, on a turned grid too.
    #[test]
    fn blocks_find_the_nearest_of_all_edges() {
        for (direction, turn) in [(ContourDirection::Inward, 0.0), (ContourDirection::Outward, 0.4)] {
            let field = field(&ring(), 12.0, direction, 4.0);
            let to_cells = Affine::scale(4.0) * Affine::rotate(turn);
            let cells = Cells::covering(to_cells.transform_rect_bbox(field.bounds()));
            let outline = field.region.to_bezpath();
            let to_path = to_cells.inverse();
            let mut compared = 0;
            field.distances(to_cells, cells, usize::MAX, |x, y, signed, _| {
                let p = to_path * Point::new(x as f64 + 0.5, y as f64 + 0.5);
                let nearest = field.edges.iter().map(|e| e.offset(p).hypot()).fold(f64::INFINITY, f64::min);
                // The edges stay within a sixteenth of a point of the curves they stand for.
                if nearest > 0.1 {
                    assert_eq!(signed > 0.0, outline.winding(p) != 0, "{direction:?}: the side of ({x}, {y})");
                }
                let ramped = (signed > 0.0) != field.is_outward();
                if ramped && nearest < 12.0 {
                    assert!((signed.abs() - nearest).abs() < 0.05, "{direction:?}: ({x}, {y}) is {signed} from the outline, not {nearest}");
                    compared += 1;
                }
            });
            assert!(compared > 1000, "{direction:?}: the ramp covers {compared} cells");
        }
    }

    /// A narrow band and a single hard jump near the center of a dense polygon keep their edges.
    #[test]
    fn a_dense_outline_keeps_a_narrow_band_between_hard_stops() {
        let polygon: Vec<_> = (0..256)
            .map(|i| {
                let angle = std::f64::consts::TAU * f64::from(i) / 256.0;
                Point::new(4.0 + 64.0 * angle.cos(), 4.0 + 64.0 * angle.sin())
            })
            .collect();
        let mut path = BezPath::new();
        path.move_to(polygon[0]);
        for &point in &polygon[1..] {
            path.line_to(point);
        }
        path.close_path();

        let reach = 2048.0;
        let start = 60.0;
        let mut g = paint(reach, ContourDirection::Inward);
        let make_field =
            |g: &GradientPaint| ContourField::new(g, &path, false, 1.0, true, &Color::to_rgb).unwrap().expect("the polygon fills an area");
        // All 256 edges are nearly equidistant from the block center, so 256 * 8 * 8 exceeds
        // MAX_BLOCK_WORK, as do the nine points of a 4-cell step. The ramp-wide allowance alone
        // is 8 cells, enough for a 2-cell step (half diagonal 1.41) or an 8-cell step (5.66).
        // The latter mixes the four corner distances, about 58.34 from the outline and thus
        // below the band, while the center of cell (4, 0) is about 60.46 from it, inside the band.
        let cells = Cells { x0: 0, y0: 0, x1: 8, y1: 8 };
        let (_, plain_work) = sampled(&make_field(&g), Affine::IDENTITY, cells);
        for end in [62.0, f64::INFINITY] {
            let stop = |depth: f64, color| GradientStop::new((depth / reach) as f32, color);
            g.gradient.stops = vec![stop(0.0, Color::BLACK), stop(start, Color::BLACK), stop(start, Color::WHITE)];
            if end.is_finite() {
                g.gradient.stops.extend([stop(end, Color::WHITE), stop(end, Color::BLACK), stop(reach, Color::BLACK)]);
            } else {
                g.gradient.stops.push(stop(reach, Color::WHITE));
            }
            let (colors, work) = sampled(&make_field(&g), Affine::IDENTITY, cells);
            if end.is_finite() {
                assert!(plain_work < work, "the plain ramp takes less work than the band");
            }
            let mut white = 0;
            for y in cells.y0..cells.y1 {
                for x in cells.x0..cells.x1 {
                    let p = Point::new(x as f64 + 0.5, y as f64 + 0.5);
                    let distance = polygon
                        .iter()
                        .zip(polygon.iter().cycle().skip(1))
                        .map(|(&a, &b)| {
                            let edge = b - a;
                            let t = ((p - a).dot(edge) / edge.hypot2()).clamp(0.0, 1.0);
                            (p - (a + edge * t)).hypot()
                        })
                        .fold(f64::INFINITY, f64::min);
                    let inside = (start..end).contains(&distance);
                    white += usize::from(inside);
                    let expected = if inside { [255, 255, 255, 255] } else { [0, 0, 0, 255] };
                    assert_eq!(colors[cells.index(x, y)].rgba, expected, "cell ({x}, {y}) is {distance} from the outline");
                }
            }
            assert!(white > 0 && white < colors.len());
        }
    }

    /// Beside the corners of many bars, where the points between which a block mixes are too far apart to
    /// show how the lines of both sides meet, a hard edge stays where the spikes have it.
    #[test]
    fn a_hard_edge_in_the_spikes_of_many_corners_stays_in_place() {
        let (reach, edge) = (2048.0, 100.9);
        let mut g = paint(reach, ContourDirection::Outward);
        g.contour = g.contour.map(|c| ContourGradient { corners: ContourCorners::Sharp, ..c });
        let stop = |depth: f64, color| GradientStop::new((depth / reach) as f32, color);
        g.gradient.stops = vec![stop(0.0, Color::BLACK), stop(edge, Color::BLACK), stop(edge, Color::WHITE), stop(reach, Color::WHITE)];
        let field = ContourField::new(&g, &bars(64, 0.1, 50.0), true, 1.0, true, &Color::to_rgb).unwrap().expect("the bars fill an area");
        // The outline is about 141 away from here, and the spike of the first bar's corner, at the
        // origin, about 100.
        let cells = Cells { x0: -104, y0: -104, x1: -96, y1: -96 };
        let (colors, _) = sampled(&field, Affine::IDENTITY, cells);
        for y in cells.y0..cells.y1 {
            for x in cells.x0..cells.x1 {
                let depth = -(x.min(y) as f64 + 0.5);
                let expected = if depth < edge { 0 } else { 255 };
                assert_eq!(colors[cells.index(x, y)].rgba[0], expected, "cell ({x}, {y}) is {depth} into the ramp");
            }
        }
    }

    /// A row of cells whose centers are level with corners passes into the shape once there.
    #[test]
    fn a_corner_level_with_cell_centers_keeps_the_side_of_its_row() {
        for step in 0..200 {
            let top = -250.0 - 0.1 * f64::from(step);
            let field = field(&Rect::new(100.0, top, 300.0, 0.5).to_path(0.1), 20.0, ContourDirection::Outward, 1.0);
            let left = Cells { x0: 60, y0: -8, x1: 100, y1: 8 };
            let outside = |x: i64, y: i64, signed: f64, _: Vec2| assert!(signed < 0.0, "top {top}: ({x}, {y}) is outside, not {signed}");
            field.distances(Affine::IDENTITY, left, usize::MAX, outside);
        }
    }

    /// A cell keeps its color when it is sampled in another range, so a kept picture can be extended.
    #[test]
    fn a_cell_has_the_same_color_in_every_range() {
        // Around the center of the circle, blocks mix between the points that they measure.
        let circle = shapes::ellipse(Rect::new(0.0, 0.0, 50.0, 50.0)).to_bezpath();
        let (middle, inner) = (Cells { x0: 380, y0: 380, x1: 620, y1: 620 }, Cells { x0: 443, y0: 445, x1: 561, y1: 559 });
        let (wide, some) = (Cells { x0: 60, y0: 150, x1: 740, y1: 570 }, Cells { x0: 301, y0: 203, x1: 498, y1: 371 });
        for (path, distance, scale, all, part) in [(ring(), 30.0, 8.0, wide, some), (circle, 25.0, 20.0, middle, inner)] {
            let field = field(&path, distance, ContourDirection::Inward, scale);
            let to_cells = Affine::scale(scale);
            let ((whole, _), (cells, _)) = (sampled(&field, to_cells, all), sampled(&field, to_cells, part));
            for y in part.y0..part.y1 {
                for x in part.x0..part.x1 {
                    assert_eq!(whole[all.index(x, y)], cells[part.index(x, y)], "{scale} cells a point: cell ({x}, {y})");
                }
            }
            let empty = Cells { x0: 5, y0: 5, x1: 5, y1: 9 };
            assert_eq!(sampled(&field, to_cells, empty), (vec![], 0));
        }
    }

    /// The middle of a small round shape with many edges keeps the depth it has, although all of the
    /// edges are about as near to it.
    #[test]
    fn a_small_round_shape_reaches_its_full_depth() {
        let corners = 400;
        let mut path = BezPath::new();
        for i in 0..corners {
            // The middle of a block of 8 cells.
            let p = Point::new(44.0, 44.0) + 40.0 * Vec2::from_angle(std::f64::consts::TAU * f64::from(i) / f64::from(corners));
            if i == 0 { path.move_to(p) } else { path.line_to(p) }
        }
        path.close_path();
        let field = field(&path, 40.0, ContourDirection::Inward, 1.0);
        let mut deepest = 0.0f64;
        field.distances(Affine::IDENTITY, Cells { x0: 0, y0: 0, x1: 88, y1: 88 }, usize::MAX, |_, _, signed, _| deepest = deepest.max(signed));
        // The nearest cell centers are 0.71 cells from the middle.
        assert!(deepest > 39.0, "the deepest cell is {deepest} from the outline");
    }

    /// The work follows the cells: a view of an enlarged shape with many edges measures a few of
    /// them for each cell, also around the center of a circle, which all of them are as near to.
    #[test]
    fn an_enlarged_shape_measures_few_edges_for_each_cell() {
        let circle = shapes::ellipse(Rect::new(0.0, 0.0, 200.0, 200.0)).to_bezpath();
        let field = field(&circle, 100.0, ContourDirection::Inward, 20.0);
        for (place, x, y) in [("center", 1500, 1500), ("edge", 0, 1500)] {
            let cells = Cells { x0: x, y0: y, x1: x + 1000, y1: y + 1000 };
            let (_, work) = sampled(&field, Affine::scale(20.0), cells);
            let every = field.edges.len() * cells.width() * cells.height();
            assert!(work < every / 4, "{place}: {work} distances, {every} for every edge of every cell");
        }
    }

    /// Far from a comb, where the spikes of all its teeth overlap, a cell measures a few of them.
    #[test]
    fn overlapping_spikes_are_narrowed_down() {
        let teeth = (0..300).flat_map(|i| [(4.0 * f64::from(i), 0.0), (4.0 * f64::from(i) + 2.0, -30.0)]);
        let comb: Vec<(f64, f64)> = teeth.chain([(1200.0, 0.0), (1200.0, 20.0), (0.0, 20.0)]).collect();
        let field = sharp_field(&polygon(&comb), 200.0, 1.0);
        assert!(field.corners.len() > 300, "{} corners", field.corners.len());
        let cells = Cells::covering(field.bounds());
        let (_, work) = sampled(&field, Affine::IDENTITY, cells);
        let every = (field.edges.len() + field.corners.len()) * cells.width() * cells.height();
        assert!(work < every / 10, "{work} distances, {every} for every edge and corner of every cell");
    }

    /// An outline that has too many edges at a high zoom is measured with fewer of them.
    #[test]
    fn a_curved_outline_is_still_sampled_at_a_very_high_zoom() {
        let mut path = BezPath::new();
        for i in 0..100 {
            let x = 30.0 * f64::from(i);
            path.extend(shapes::ellipse(Rect::new(x, 0.0, x + 20.0, 20.0)).to_bezpath());
        }
        assert!(edges(&path, 0.25 / 100_000.0).is_none(), "the finest edges are too many");
        let field = field(&path, 5.0, ContourDirection::Inward, 100_000.0);
        assert!(field.edges.len() <= MAX_EDGES);
    }

    #[test]
    fn a_nan_side_limit_returns_a_raster_error() {
        let path = Rect::new(0.0, 0.0, 20.0, 20.0).to_path(0.1);
        let g = paint(5.0, ContourDirection::Inward);
        assert!(matches!(ContourRaster::within(&g, &path, false, 1.0, true, f64::NAN, &Color::to_rgb), Err(ContourRasterError)));
    }

    /// An export of a large shape has a cell for each pixel, however many edges the shape has.
    #[test]
    fn an_image_keeps_its_resolution_with_many_edges() {
        let mut path = Rect::new(0.0, 0.0, 1000.0, 800.0).to_path(0.1);
        for i in 0..600 {
            let x = 100.0 + f64::from(i % 30) * 25.0;
            let y = 100.0 + f64::from(i / 30) * 30.0;
            path.extend(Rect::new(x, y, x + 4.0, y + 4.0).to_path(0.1));
        }
        let g = paint(8.0, ContourDirection::Inward);
        let size = |ppp, max_side| {
            let image = ContourRaster::within(&g, &path, true, ppp, true, max_side, &Color::to_rgb).unwrap().unwrap();
            (usize::from(image.width), usize::from(image.height))
        };
        let (w, h) = size(2.0, ContourRaster::MAX_SIDE);
        assert!(w.abs_diff(2000) <= 1 && h.abs_diff(1600) <= 1, "two cells a point: {w} by {h}");
        let (w, h) = size(2.0, 500.0);
        assert!(w <= 500 && w.abs_diff(500) <= 1 && h.abs_diff(400) <= 1, "a tighter limit keeps the shape's proportions: {w} by {h}");
    }

    /// Coarser images of a shape whose coverage outline passes a limit end with one within it, which
    /// still has every part of the shape and every gap.
    #[test]
    fn a_coarser_image_has_a_shorter_coverage_outline_of_the_same_parts() {
        let bars: Vec<Rect> = (0..20).map(|i| Rect::from_origin_size((8.0 * f64::from(i), 0.0), (4.0, 1000.0))).collect();
        let path: BezPath = bars.iter().flat_map(|bar| bar.to_path(0.1)).collect();
        let g = paint(5.0, ContourDirection::Inward);
        let image = |side| ContourRaster::within(&g, &path, false, 4.0, true, side, &Color::to_rgb).unwrap().unwrap();
        let limit = 65_000;
        let first = image(ContourRaster::MAX_SIDE);
        assert!(first.coverage_path(128, limit).is_none(), "the outline of the finest image is past the limit");
        let mut sides = vec![first.height];
        let mut last = first;
        let mask = loop {
            if let Some(mask) = last.coverage_path(128, limit) {
                break mask;
            }
            last = image(last.coarser_side().expect("a coarser image is left"));
            sides.push(last.height);
        };
        assert!(sides.is_sorted_by(|a, b| a > b) && mask.elements().len() <= limit, "{sides:?}");
        for bar in bars {
            let middle = bar.center();
            assert!(mask.winding(middle) != 0, "the bar at {middle:?}");
            assert_eq!(mask.winding(middle + (4.0, 0.0)), 0, "the gap after the bar at {middle:?}");
        }
        assert!(last.keeps_parts_of(&image(ContourRaster::MAX_SIDE), 128), "{sides:?}");
        let small = ContourRaster::within(&g, &path, false, 4.0, true, 40.0, &Color::to_rgb).unwrap().unwrap();
        assert_eq!(small.coarser_side(), None, "an image of 40 cells has no coarser one");
    }

    /// An image of a part of the shape is compared over its own box: clear where the finer one has
    /// paint, it has lost all of that part.
    #[test]
    fn a_clear_image_of_a_part_loses_the_paint_in_its_own_box() {
        let image = |bounds: Rect, width: u16, height: u16, alpha: u8| ContourRaster {
            bounds,
            width,
            height,
            rgba: [0, 0, 0, alpha].repeat(usize::from(width) * usize::from(height)),
            has_stop_transparency: false,
            has_visible_samples: alpha > 0,
            is_reduced: false,
        };
        let whole = image(Rect::new(0.0, 0.0, 8.0, 2.0), 8, 2, 255);
        let part = Rect::new(6.0, 0.0, 8.0, 2.0);
        assert!(!image(part, 1, 1, 0).keeps_parts_of(&whole, 1), "a clear part");
        assert!(image(part, 1, 1, 255).keeps_parts_of(&whole, 1), "a painted part");
    }

    /// A coarser image that misses a part of the shape between its cells, or most of a thin shape, is
    /// told from one that has every part.
    #[test]
    fn a_coarser_image_tells_when_it_loses_a_part() {
        let g = paint(5.0, ContourDirection::Inward);
        let keeps = |shapes: &[Rect], side: f64| {
            let path: BezPath = shapes.iter().flat_map(|shape| shape.to_path(0.1)).collect();
            let image = |side| ContourRaster::within(&g, &path, false, 4.0, true, side, &Color::to_rgb).unwrap().unwrap();
            image(side).keeps_parts_of(&image(ContourRaster::MAX_SIDE), 128)
        };
        let block = Rect::new(0.0, 0.0, 400.0, 400.0);
        // At 50 cells a side, a cell is 10 points wide, and their centers are at 5, 15, ...
        let between = Rect::new(496.5, 0.0, 500.0, 400.0);
        assert!(keeps(&[block], 40.0), "one block");
        assert!(keeps(&[block, between], 500.0), "cells of one point");
        assert!(!keeps(&[block, between], 50.0), "the thin part falls between the cells");
        let mut bars: Vec<Rect> = (0..50).map(|i| Rect::from_origin_size((10.0 * f64::from(i), 0.0), (1.0, 500.0))).collect();
        assert!(!keeps(&bars, 128.0), "some bars have no cell");
        bars.push(Rect::new(0.0, 0.0, 491.0, 10.0));
        assert!(!keeps(&bars, 128.0), "most teeth of a comb have no cell, though the comb is one part");
        let halves = [Rect::new(0.0, 0.0, 249.0, 500.0), Rect::new(251.0, 0.0, 500.0, 500.0)];
        assert!(keeps(&halves, 500.0), "the slit is two cells wide");
        // At 50 cells a side, the centers next to the slit are at 245 and 255.
        assert!(!keeps(&halves, 50.0), "the slit falls between the cells");
    }

    /// The outer edge of an outward gradient is as far from the region as the gradient reaches, to a
    /// fraction of a cell at a high zoom.
    #[test]
    fn the_outer_edge_is_exact_at_the_scale_it_is_drawn_at() {
        use craft_geom::kurbo::ParamCurveNearest;

        let scale = 64.0;
        let ellipse = shapes::ellipse(Rect::new(0.0, 0.0, 300.0, 200.0)).to_bezpath();
        let field = field(&ellipse, 40.0, ContourDirection::Outward, scale);
        let outline = field.region.to_bezpath();
        let edge = field.outer_edge(scale).expect("the ellipse grows");
        let mut points = 0;
        for segment in edge.segments() {
            for t in [0.1, 0.35, 0.6, 0.85] {
                let p = segment.eval(t);
                let distance = outline.segments().map(|s| s.nearest(p, 1e-9).distance_sq).fold(f64::INFINITY, f64::min).sqrt();
                assert!((distance - 40.0).abs() * scale < 0.25, "{p:?} is {distance} from the outline");
                points += 1;
            }
        }
        assert!(points > 0);
    }

    /// Sharp corners change the distance past corners that point out and nowhere else: past the corner
    /// of a square it is that of the farther side's line, and beside a side, past a notch and inside
    /// the shape it is the distance to the outline.
    #[test]
    fn sharp_corners_measure_the_lines_of_both_sides() {
        let frame = polygon(&[(0.0, 0.0), (40.0, 0.0), (40.0, 20.0), (20.0, 20.0), (20.0, 40.0), (0.0, 40.0)]);
        let field = sharp_field(&frame, 10.0, 1.0);
        let (bounds, expected) = (field.bounds(), Rect::new(-10.0, -10.0, 50.0, 50.0));
        assert!(bounds.inflate(1e-6, 1e-6).contains_rect(expected) && expected.inflate(1e-6, 1e-6).contains_rect(bounds), "{bounds:?}");
        let cells = Cells { x0: -10, y0: -10, x1: 50, y1: 50 };
        let mut signed = vec![0.0; cells.width() * cells.height()];
        field.distances(Affine::IDENTITY, cells, usize::MAX, |x, y, d, _| signed[cells.index(x, y)] = d);
        let at = |x, y| signed[cells.index(x, y)];
        // The centers of the cells are half a point past their columns and rows.
        for (x, y, expected) in [(-8, -5, -7.5), (-3, -9, -8.5), (44, -3, -4.5), (10, -6, -5.5), (-4, 20, -3.5), (24, 28, -4.5), (5, 8, 5.5)] {
            assert!((at(x, y) - expected).abs() < 1e-6, "({x}, {y}) is {}, not {expected}", at(x, y));
        }
    }

    /// Narrowing down the corners by blocks finds the least distance that measuring every edge and
    /// every corner for every cell finds, and the outer edge holds the cells within the gradient's
    /// distance, on corners past the miter limit too.
    #[test]
    fn blocks_and_the_outer_edge_agree_on_sharp_corners() {
        let field = sharp_field(&spiky(), 12.0, 8.0);
        let cut = field.corners.iter().filter(|corner| corner.is_cut()).count();
        let whole = field.corners.len() - cut;
        assert!(cut > 0 && whole > 5, "{cut} cut and {whole} whole corners");
        let outer = field.outer_edge(8.0).expect("the shape grows");
        let to_cells = Affine::scale(2.0) * Affine::rotate(0.4);
        let to_path = to_cells.inverse();
        let mut spiked = 0;
        field.distances(to_cells, Cells::covering(to_cells.transform_rect_bbox(field.bounds())), usize::MAX, |x, y, signed, _| {
            let p = to_path * Point::new(x as f64 + 0.5, y as f64 + 0.5);
            if signed >= 0.0 {
                return;
            }
            let round = field.edges.iter().map(|e| e.offset(p).hypot()).fold(f64::INFINITY, f64::min);
            let nearest = field.corners.iter().filter_map(|corner| corner.distance(p)).map(|d| d.0).fold(round, f64::min);
            if nearest < 12.0 {
                assert!((signed + nearest).abs() < 0.05, "({x}, {y}) is {signed} from the outline, not {nearest}");
                spiked += usize::from(round > 12.5);
            } else {
                assert!(signed < -11.95, "({x}, {y}) is {signed} from the outline, not {nearest}");
            }
            if (nearest - 12.0).abs() > 0.1 {
                assert_eq!(outer.winding(p) != 0, nearest < 12.0, "the outer edge at {p:?}, {nearest} away");
            }
        });
        assert!(spiked > 100, "{spiked} cells are only in the spikes");
        assert!(field.bounds().contains_rect(outer.bounding_box().inflate(-0.05, -0.05)), "{:?} holds {:?}", field.bounds(), outer.bounding_box());
    }

    #[test]
    fn an_outward_image_keeps_a_sharp_tip() {
        let top = Point::new(20.0, 0.0);
        let height = 20.0;
        let half_width = height / 3.0_f64.sqrt();
        let path = polygon(&[(top.x, top.y), (top.x + half_width, height), (top.x - half_width, height)]);
        let distance = 10.0;
        let mut g = paint(distance, ContourDirection::Outward);
        let image = |g: &GradientPaint| ContourRaster::new(g, &path, false, 8.0, true, &Color::to_rgb).unwrap().unwrap();
        let round = image(&g);
        g.contour = g.contour.map(|c| ContourGradient { corners: ContourCorners::Sharp, ..c });
        let sharp = image(&g);

        assert!((round.bounds.y0 - (top.y - distance)).abs() < 1e-6, "{:?}", round.bounds);
        assert!((sharp.bounds.y0 - (top.y - 2.0 * distance)).abs() < 1e-6, "{:?}", sharp.bounds);
        let x = ((top.x - sharp.bounds.x0) * f64::from(sharp.width) / sharp.bounds.width()) as usize;
        let y = ((top.y - 1.6 * distance - sharp.bounds.y0) * f64::from(sharp.height) / sharp.bounds.height()) as usize;
        assert_eq!(sharp.rgba[4 * (y * usize::from(sharp.width) + x) + 3], 255);
    }

    #[test]
    fn thin_outward_contour_samples_both_long_edges() {
        let mut first = GradientStop::new(0.0, Color::BLACK);
        first.opacity = 0.0;
        let g = GradientPaint {
            contour: Some(ContourGradient { distance: 0.4, direction: ContourDirection::Outward, ..Default::default() }),
            ..GradientPaint::new(Gradient::new(GradientKind::Contour, vec![first, GradientStop::new(1.0, Color::BLACK)]))
        };
        for bounds in [Rect::new(0.0, 0.0, 1000.0, 0.1), Rect::new(0.0, 0.0, 0.1, 1000.0), Rect::new(0.0, 0.0, 1000.0, 10.0)] {
            let image = ContourRaster::within(&g, &bounds.to_path(0.1), false, 8.0, true, 1024.0, &Color::to_rgb).unwrap().unwrap();
            let (w, h) = (usize::from(image.width), usize::from(image.height));
            assert!(w.max(h) <= 1024);
            let alpha = |x, y| image.rgba[4 * (y * w + x) + 3];
            let (a, b) = if w > h { (alpha(w / 2, 0), alpha(w / 2, h - 1)) } else { (alpha(0, h / 2), alpha(w - 1, h / 2)) };
            assert!(a > 0 && b > 0, "both outward bands carry visible ramp samples");
        }
    }

    /// An image of a large paint, or of one with many samples and edges, covers what the page shows at
    /// full resolution, with each sample at its distance from the whole outline. A small image is the
    /// same with a page, and a large one off the page is left out.
    #[test]
    fn an_image_past_the_sample_limits_covers_what_the_page_shows() {
        let g = GradientPaint {
            contour: Some(ContourGradient { distance: 100.0, ..ContourGradient::default() }),
            ..GradientPaint::new(Gradient::new(
                GradientKind::Contour,
                vec![GradientStop::new(0.0, Color::rgb(0.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(1.0, 1.0, 1.0))],
            ))
        };
        let page = Rect::new(0.0, 0.0, 200.0, 200.0);
        let on_page = |path: &BezPath, page| ContourRaster::on_page(&g, path, true, 1.0, true, page, &Color::to_rgb).unwrap();
        let whole = |path: &BezPath| ContourRaster::new(&g, path, true, 1.0, true, &Color::to_rgb).unwrap().unwrap();

        let large = Rect::new(100.0, -1900.0, 4100.0, 2100.0).to_path(0.1);
        assert_eq!(whole(&large).width, 4000, "a sample a point for all of it");
        let image = on_page(&large, page).unwrap();
        assert_eq!((image.bounds, image.width, image.height), (Rect::new(100.0, -1.0, 201.0, 201.0), 101, 202));
        for x in 0..101 {
            let want = 255.0 * ((x as f64 + 0.5) / 100.0).min(1.0);
            let got = image.rgba[4 * (100 * 101 + x)];
            assert!((f64::from(got) - want).abs() <= 2.0, "sample {x}: {got}, not {want}");
        }

        // A page that has too many samples itself: the outermost ones are still centered off it.
        let wide = Rect::new(0.0, 0.0, 9000.0, 200.0);
        let image = on_page(&Rect::new(-20000.0, -900.0, 23000.0, 1100.0).to_path(0.1), wide).unwrap();
        let half = image.bounds.width() / f64::from(image.width) / 2.0;
        assert!(half > 1.0 && image.bounds.x0 + half < 0.0 && image.bounds.x1 - half > 9000.0, "{:?}, {} samples", image.bounds, image.width);

        let mut holes = Rect::new(0.0, 0.0, 1000.0, 800.0).to_path(0.1);
        for i in 0..600 {
            let (x, y) = (100.0 + f64::from(i % 30) * 25.0, 100.0 + f64::from(i / 30) * 30.0);
            holes.extend(Rect::new(x, y, x + 4.0, y + 4.0).to_path(0.1));
        }
        assert_eq!(whole(&holes).width, 1000, "a sample a point with its many edges");
        let image = on_page(&holes, Rect::new(400.0, 300.0, 440.0, 340.0)).unwrap();
        assert_eq!((image.bounds, image.width, image.height), (Rect::new(399.0, 299.0, 441.0, 341.0), 42, 42));

        let within = Rect::new(-400.0, 20.0, 100.0, 520.0).to_path(0.1);
        let (image, same) = (on_page(&within, page).unwrap(), whole(&within));
        assert_eq!((image.bounds, image.width, image.height), (same.bounds, same.width, same.height));
        assert!(image.rgba == same.rgba, "the same samples");
        assert!(on_page(&Rect::new(300.0, 0.0, 4300.0, 4000.0).to_path(0.1), page).is_none(), "none of it shows");
        assert!(on_page(&Rect::new(200.5, 0.0, 4300.0, 4000.0).to_path(0.1), page).is_none(), "only the margin reaches it");
    }

    /// The rows or columns kept for an outward contour's band leave the samples of the other axis
    /// farther apart, and the image reaches that much farther past the page.
    #[test]
    fn an_outward_contour_keeps_the_outermost_samples_off_the_page() {
        let mut path = Rect::new(-1000.0, -1000.0, 4000.0, 4000.0).to_path(0.1);
        for i in 0..99 {
            let x = 400.0 + 20.0 * f64::from(i);
            path.extend(Rect::new(x, -100.0, x + 4.0, -96.0).to_path(0.1));
        }
        let pages =
            [(Rect::new(0.0, 0.0, 3000.0, 200.0), 1.0), (Rect::new(0.0, 0.0, 200.0, 3000.0), 1.0), (Rect::new(0.0, 0.0, 3000.0, 0.125), 100.0)];
        for (page, distance) in pages {
            let g = GradientPaint {
                contour: Some(ContourGradient { distance, direction: ContourDirection::Outward, ..ContourGradient::default() }),
                ..GradientPaint::new(Gradient::new(
                    GradientKind::Contour,
                    vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)],
                ))
            };
            let image = ContourRaster::on_page(&g, &path, true, 1.0, true, page, &Color::to_rgb).unwrap().unwrap();
            let dx = image.bounds.width() / f64::from(image.width);
            let dy = image.bounds.height() / f64::from(image.height);
            assert!(image.bounds.x0 + dx / 2.0 < page.x0 && image.bounds.x1 - dx / 2.0 > page.x1);
            assert!(image.bounds.y0 + dy / 2.0 < page.y0 && image.bounds.y1 - dy / 2.0 > page.y1);
        }
    }

    #[test]
    fn thin_contour_coverage_uses_the_cross_edge_pixel_pitch() {
        let g = paint(12.0, ContourDirection::Inward);
        for bounds in [Rect::new(0.0, 0.0, 1000.0, 0.1), Rect::new(0.0, 0.0, 0.1, 1000.0)] {
            let image = ContourRaster::new(&g, &bounds.to_path(0.1), false, 64.0, true, &Color::to_rgb).unwrap().unwrap();
            let (w, h) = (usize::from(image.width), usize::from(image.height));
            assert!(w.min(h) == 1 && w.max(h) as f64 <= ContourRaster::MAX_SIDE);
            assert_eq!(image.rgba[4 * (h / 2 * w + w / 2) + 3], 255, "the thin interior stays opaque");
        }
        assert!(matches!(ContourRaster::new(&g, &BezPath::new(), false, 64.0, true, &Color::to_rgb), Ok(None)));
    }
}
