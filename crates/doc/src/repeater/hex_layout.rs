//! The Repeater's hex grid: Space and Shift worked out from the cell's size and one gap.

use craft_geom::{Rect, Size, Vec2};
use serde::{Deserialize, Serialize};

use super::RepeaterGrid;

/// The height of an equilateral triangle with a side of 1. It is the distance between the rows of a
/// hex grid by row (and the columns of one by column) whose neighboring centers are 1 apart.
const TRIANGLE_HEIGHT: f64 = 0.866_025_403_784_438_6;

/// The part of a hexagon's height that a row steps down in a hex grid by row with no gap.
const HEXAGON_STEP: f64 = 0.75;

/// Half a step, in percent: how far a hex grid moves every other row or column.
const HALF_STEP: f64 = 50.0;

/// Differences under this part of a length come from rounding.
const ROUNDING: f64 = 1e-9;

/// Which way the tiles of a hex grid line up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HexLayout {
    /// By row for a cell at least as tall as it is wide, otherwise by column.
    #[default]
    Auto,
    /// Tiles in rows, every other row half a step across.
    HexByRow,
    /// Tiles in columns, every other column half a step down.
    HexByColumn,
}

/// The hex grid of a Repeater's Grid layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexGrid {
    /// Which way the tiles line up.
    #[serde(default)]
    pub layout: HexLayout,
    /// The gap between neighboring tiles, in points, measured across their shared edge. A negative
    /// gap overlaps them.
    #[serde(default)]
    pub gap: f64,
}

/// Whether `a` and `b` differ by rounding only, for values of the size of `scale`.
fn close(a: f64, b: f64, scale: f64) -> bool {
    (a - b).abs() <= ROUNDING * scale.abs()
}

/// How far the extents `extent` scale a source of `size` to fit it inside them.
fn fit(extent: Vec2, size: Size) -> f64 {
    let side = |extent: f64, length: f64| if length > 0.0 { extent / length } else { f64::INFINITY };
    side(extent.x, size.width).min(side(extent.y, size.height))
}

impl RepeaterGrid {
    /// Whether the hex grid lines up in rows rather than columns.
    fn hex_by_row(&self, layout: HexLayout) -> bool {
        match layout {
            HexLayout::Auto => self.extent_h >= self.extent_w * (1.0 - ROUNDING),
            HexLayout::HexByRow => true,
            HexLayout::HexByColumn => false,
        }
    }

    /// The side of the cell that the gap adds to: the width by row, the height by column. The hex
    /// grid needs a gap above minus this length. None with the hex grid off.
    pub fn hex_side(&self) -> Option<f64> {
        self.hex.map(|hex| if self.hex_by_row(hex.layout) { self.extent_w } else { self.extent_h })
    }

    /// With the hex grid on, set Space and Shift from the cell and the gap, and turn Fixed Tile Count
    /// off, since it would stretch the steps. Values that already match up to rounding stay as they are.
    ///
    /// By row, neighbors in a row are the cell's width plus the gap apart. The rows are then three
    /// quarters of the cell's height apart plus the gap's share, which leaves an even gap around a
    /// regular hexagon. A cell shorter than a regular hexagon of its width, such as a circle's,
    /// spaces the rows so that all six neighbors are the same distance away. By column swaps the
    /// width and the height.
    pub fn follow_hex(&mut self) {
        let Some(hex) = self.hex else { return };
        let by_row = self.hex_by_row(hex.layout);
        let (across, along) = if by_row { (self.extent_w, self.extent_h) } else { (self.extent_h, self.extent_w) };
        let step = (along * HEXAGON_STEP).max(across * TRIANGLE_HEIGHT) + hex.gap * TRIANGLE_HEIGHT;
        let space = |old: f64, new: f64, extent: f64| if close(old, new, extent.max(extent + new)) { old } else { new };
        // A reflection reverses the shift, which moves the row or column onto the same tiles.
        let half = |old: f64| if close(old.abs(), HALF_STEP, HALF_STEP) { old } else { HALF_STEP };
        if by_row {
            (self.space_x, self.space_y) = (space(self.space_x, hex.gap, across), space(self.space_y, step - along, along));
            (self.shift_x, self.shift_y) = (half(self.shift_x), 0.0);
        } else {
            (self.space_x, self.space_y) = (space(self.space_x, step - along, along), space(self.space_y, hex.gap, across));
            (self.shift_x, self.shift_y) = (0.0, half(self.shift_y));
        }
        self.fixed_tile_count = false;
    }

    /// How much the cell scales source art measuring `source` in [`Self::source_frame`] at 100
    /// percent Content. Infinite for art with no width and no height.
    pub fn cell_scale(&self, source: Rect) -> f64 {
        fit(Vec2::new(self.extent_w, self.extent_h), source.size())
    }

    /// Make the cell the size of a copy at 100 percent Content, with no room around it, for source
    /// art measuring `source` in [`Self::source_frame`]. `wide` and `tall` say which extents hold: the
    /// copy fits inside them, and with neither it is scaled by `scale`. A side where the art has no
    /// length keeps its extent. The cell stays as it is when it already matches up to rounding. Returns
    /// false, and leaves the cell, when the size would not be finite and above 0.
    #[must_use]
    pub fn fit_cell(&mut self, source: Rect, wide: bool, tall: bool, scale: f64) -> bool {
        let held = |held: bool, extent: f64| if held { extent } else { f64::INFINITY };
        let fitted = fit(Vec2::new(held(wide, self.extent_w), held(tall, self.extent_h)), source.size());
        let sized = (wide && source.width() > 0.0) || (tall && source.height() > 0.0);
        let scale = if sized { fitted } else { scale };
        let side = |length: f64, extent: f64| if length > 0.0 { length * scale } else { extent };
        let (w, h) = (side(source.width(), self.extent_w), side(source.height(), self.extent_h));
        if ![w, h].iter().all(|side| side.is_finite() && *side > 0.0) {
            return false;
        }
        if !close(self.extent_w, w, w) || !close(self.extent_h, h, h) {
            (self.extent_w, self.extent_h) = (w, h);
        }
        true
    }

    /// Whether `space` and `shift` are this grid's, up to rounding.
    pub fn has_spacing(&self, space: Vec2, shift: Vec2) -> bool {
        let step = self.step();
        close(self.space_x, space.x, self.extent_w.max(step.x))
            && close(self.space_y, space.y, self.extent_h.max(step.y))
            && close(self.shift_x, shift.x, HALF_STEP)
            && close(self.shift_y, shift.y, HALF_STEP)
    }

    /// Follow a transform of the whole Repeater that stretches the grid's axes to `across` and
    /// `down`. A turn, a reflection or an even scale keeps the hex grid and scales its gap. Any other
    /// one stretches the tiles, so their gaps are no longer even, and turns the hex grid off. Space
    /// and Shift then keep the stretched steps.
    pub(super) fn transform_hex(&mut self, across: Vec2, down: Vec2) {
        let (sx, sy) = (across.hypot(), down.hypot());
        if let Some(hex) = &mut self.hex {
            if close(sx, sy, sx) && across.dot(down).abs() <= ROUNDING * sx * sy {
                hex.gap *= sx;
            } else {
                self.turn_hex_off();
            }
        }
    }

    /// Turn the hex grid off. The cell, Space and Shift stay, and the copies keep the size and place
    /// the hex grid gave them.
    pub fn turn_hex_off(&mut self) {
        self.symbol_art = self.fits_symbol_art();
        self.hex = None;
    }

    /// Whether the cell fits symbol instances by their symbols' art: with a hex grid on, or left by
    /// one. Otherwise it fits the square that stands for a symbol, placed as the instance.
    pub fn fits_symbol_art(&self) -> bool {
        self.hex.is_some() || self.symbol_art
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::kurbo::Shape as _;
    use craft_geom::{Affine, BezPath, FillRule, Point, shapes};

    use super::*;
    use crate::repeater::repeater_transforms;

    /// The corners of a regular hexagon around the origin whose flats are `flats` apart, with a corner
    /// at the top or, `flat_top`, an edge.
    fn hexagon(flats: f64, flat_top: bool) -> Vec<Point> {
        let radius = flats / 3f64.sqrt();
        let first = if flat_top { 0.0 } else { 90.0 };
        (0..6).map(|i| Point::ZERO + Vec2::from_angle((first + 60.0 * f64::from(i)).to_radians()) * radius).collect()
    }

    fn outline(points: &[Point]) -> BezPath {
        let mut path = BezPath::new();
        path.move_to(points[0]);
        points[1..].iter().for_each(|p| path.line_to(*p));
        path.close_path();
        path
    }

    /// A grid with one hexagon-sized cell and `hex` on.
    fn hex_grid(source: Rect, hex: HexGrid) -> RepeaterGrid {
        let mut grid = RepeaterGrid { hex: Some(hex), clipped: false, ..RepeaterGrid::for_source(source) };
        grid.follow_hex();
        grid
    }

    /// The placed copies' transforms over a 200 point square.
    fn placed(grid: &RepeaterGrid, source: Rect) -> Vec<Affine> {
        let boundary = shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)).to_bezpath();
        repeater_transforms(grid, source, &boundary, FillRule::NonZero)
    }

    /// The distances from the copy nearest the boundary's center to the others, nearest first.
    fn distances(copies: &[Affine], source: Rect) -> Vec<f64> {
        let middle = Point::new(100.0, 100.0);
        let centers: Vec<Point> = copies.iter().map(|m| *m * source.center()).collect();
        let from = *centers.iter().min_by(|a, b| a.distance(middle).total_cmp(&b.distance(middle))).unwrap();
        let mut all: Vec<f64> = centers.iter().map(|p| p.distance(from)).filter(|d| *d > 1e-9).collect();
        all.sort_by(f64::total_cmp);
        all
    }

    /// The gap between two convex polygons: the largest distance that separates them along the
    /// normal of one of `a`'s edges. Negative when they overlap.
    fn separation(a: &[Point], b: &[Point]) -> f64 {
        (0..a.len())
            .map(|i| {
                let (p, q) = (a[i], a[(i + 1) % a.len()]);
                let normal = (q - p).turn_90().normalize();
                let reach = |points: &[Point], by: Vec2| points.iter().map(|p| p.to_vec2().dot(by)).fold(f64::NEG_INFINITY, f64::max);
                [normal, -normal].into_iter().map(|n| -reach(a, n) - reach(b, -n)).fold(f64::NEG_INFINITY, f64::max)
            })
            .fold(f64::NEG_INFINITY, f64::max)
    }

    /// Six tiles sit around each one at the same distance, whichever way up the hexagon is, and the
    /// gap is what the edges measure: none at 0, an even overlap when negative.
    #[test]
    fn hexagons_keep_an_even_gap_to_all_six_neighbors() {
        for flat_top in [false, true] {
            let points = hexagon(20.0, flat_top);
            let source = outline(&points).bounding_box();
            for gap in [0.0, 3.0, -2.0] {
                let grid = hex_grid(source, HexGrid { layout: HexLayout::Auto, gap });
                let copies = placed(&grid, source);
                let near = distances(&copies, source);
                assert!(near[..6].iter().all(|d| (d - (20.0 + gap)).abs() < 1e-9), "flat top {flat_top}, gap {gap}: {near:?}");
                assert!(near[6] > near[0] * 1.5, "only six are nearest: {near:?}");
                let middle = copies.iter().min_by(|a, b| {
                    let far = |m: &Affine| (*m * source.center()).distance(Point::new(100.0, 100.0));
                    far(a).total_cmp(&far(b))
                });
                let tile = |m: &Affine| points.iter().map(|p| *m * *p).collect::<Vec<_>>();
                let middle = tile(middle.unwrap());
                let mut gaps: Vec<f64> = copies.iter().map(|m| separation(&middle, &tile(m))).collect();
                gaps.sort_by(f64::total_cmp);
                assert!(gaps.len() > 7, "{} tiles", gaps.len());
                // The first is the tile against itself.
                assert!(gaps[1..7].iter().all(|g| (g - gap).abs() < 1e-9), "flat top {flat_top}, gap {gap}: {:?}", &gaps[..8]);
            }
        }
    }

    /// A circle's cell is as wide as it is tall: the tiles pack at the diameter plus the gap.
    #[test]
    fn circles_pack_at_their_diameter_plus_the_gap() {
        let source = Rect::new(0.0, 0.0, 20.0, 20.0);
        for layout in [HexLayout::Auto, HexLayout::HexByRow, HexLayout::HexByColumn] {
            let near = distances(&placed(&hex_grid(source, HexGrid { layout, gap: 1.5 }), source), source);
            assert!(near[..6].iter().all(|d| (d - 21.5).abs() < 1e-9) && near[6] > near[0] * 1.5, "{layout:?}: {near:?}");
        }
    }

    /// A cell taller than a regular hexagon keeps the three-quarter step, which nests stretched hexagons.
    #[test]
    fn a_tall_cell_keeps_the_three_quarter_step() {
        let grid = hex_grid(Rect::new(0.0, 0.0, 10.0, 40.0), HexGrid::default());
        assert!((grid.step().y - 0.75 * grid.extent_h).abs() < 1e-9 && grid.step().x == grid.extent_w, "{:?}", grid.step());
    }

    #[test]
    fn following_the_hex_grid_again_changes_nothing() {
        let mut grid = hex_grid(Rect::new(0.0, 0.0, 20.0, 23.094_010_767_585_03), HexGrid { layout: HexLayout::Auto, gap: 0.7 });
        grid.transform(Affine::scale(1.7));
        let before = grid.clone();
        grid.follow_hex();
        assert_eq!(grid, before);
    }

    /// A width of 1 for art 1e-200 by 1e200 would need a height of 1e400.
    #[test]
    fn a_cell_too_large_to_represent_is_not_fitted() {
        let mut grid = RepeaterGrid::for_source(Rect::new(0.0, 0.0, 1.0, 1.0));
        let before = grid.clone();
        assert!(!grid.fit_cell(Rect::new(0.0, 0.0, 1e-200, 1e200), true, false, 1.0));
        assert_eq!(grid, before);
        // The scale itself is past the largest number for a width of 1e308.
        let mut wide = RepeaterGrid { extent_w: 1e308, ..before };
        assert!(!wide.fit_cell(Rect::new(0.0, 0.0, 0.5, 10.0), true, false, 1.0));
        assert!(grid.fit_cell(Rect::new(0.0, 0.0, 2.0, 4.0), true, false, 1.0));
        assert_eq!((grid.extent_w, grid.extent_h), (1.0, 2.0));
    }

    #[test]
    fn a_wide_cell_follows_a_small_gap_change() {
        let source = Rect::new(0.0, 0.0, 1000.0, 0.000001);
        let mut grid = RepeaterGrid {
            extent_h: source.height(),
            hex: Some(HexGrid { layout: HexLayout::HexByColumn, gap: 0.0 }),
            ..RepeaterGrid::for_source(source)
        };
        grid.follow_hex();
        assert_eq!(grid.space_y, 0.0);
        let gap = 0.0000005;
        let shift = Vec2::new(grid.shift_x, grid.shift_y);
        assert!(!grid.has_spacing(Vec2::new(grid.space_x, gap), shift));
        grid.hex = Some(HexGrid { layout: HexLayout::HexByColumn, gap });
        grid.follow_hex();
        assert_eq!(grid.space_y, gap);
        let before = grid.clone();
        grid.follow_hex();
        assert_eq!(grid, before);
    }

    /// Turns, reflections and even scales carry the hex grid along with its gap. A stretch leaves plain
    /// steps where the stretched tiles are.
    #[test]
    fn transforms_keep_or_drop_the_hex_grid() {
        for flat_top in [false, true] {
            let source = outline(&hexagon(20.0, flat_top)).bounding_box();
            let grid = hex_grid(source, HexGrid { layout: HexLayout::Auto, gap: 2.0 });
            for (m, scale) in [
                (Affine::scale(2.0), 2.0),
                (Affine::rotate(0.4), 1.0),
                (Affine::scale_non_uniform(-1.0, 1.0), 1.0),
                (Affine::scale_non_uniform(0.5, -0.5), 0.5),
            ] {
                let mut moved = grid.clone();
                moved.transform(m);
                assert!(moved.hex.is_some_and(|hex| (hex.gap - 2.0 * scale).abs() < 1e-9), "{m:?}: {:?}", moved.hex);
                let kept = moved.clone();
                moved.follow_hex();
                assert_eq!(moved, kept, "{m:?} leaves the spacing the hex grid sets");
            }
            for m in [Affine::scale_non_uniform(2.0, 1.0), Affine::skew(0.5, 0.0)] {
                let mut moved = grid.clone();
                moved.transform(m);
                assert_eq!(moved.hex, None, "{m:?}");
            }
            let mut wide = grid.clone();
            wide.transform(Affine::scale_non_uniform(2.0, 1.0));
            assert!((wide.step().x - 2.0 * grid.step().x).abs() < 1e-9 && (wide.step().y - grid.step().y).abs() < 1e-9);
            assert_eq!((wide.shift_x, wide.shift_y), (grid.shift_x, grid.shift_y));
        }
    }

    /// A grid without a hex grid writes no `hex` key, and one without the key reads as off.
    #[test]
    fn the_hex_grid_saves_only_while_it_is_on() {
        let source = Rect::new(0.0, 0.0, 20.0, 24.0);
        let plain = serde_json::to_value(RepeaterGrid::for_source(source)).unwrap();
        assert!(plain.get("hex").is_none());
        assert_eq!(serde_json::from_value::<RepeaterGrid>(plain).unwrap().hex, None);
        let grid = hex_grid(source, HexGrid { layout: HexLayout::HexByColumn, gap: 1.0 });
        let saved = serde_json::to_value(&grid).unwrap();
        assert_eq!(saved["hex"], serde_json::json!({"layout": "hexByColumn", "gap": 1.0}));
        assert_eq!(serde_json::from_value::<RepeaterGrid>(saved).unwrap(), grid);
    }

    #[test]
    fn a_gap_that_is_not_finite_is_not_valid() {
        let mut grid = hex_grid(Rect::new(0.0, 0.0, 20.0, 24.0), HexGrid::default());
        assert!(grid.valid());
        grid.hex = Some(HexGrid { gap: f64::NAN, ..HexGrid::default() });
        assert!(!grid.valid());
    }
}
