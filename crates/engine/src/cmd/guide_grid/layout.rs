//! The settings of a guide grid and where they put its guides in an area.

use craft_geom::Rect;
use serde::{Deserialize, Serialize};

/// The most columns, and the most rows, of a guide grid.
pub const MAX_CELLS: usize = 500;
/// The most parts [`GuideGrid::grid_units`] divides an area into.
pub const MAX_UNITS: usize = 10_000;
/// The minimum column width and row height, in points.
const MIN_CELL: f64 = 0.001;
/// Two guides nearer than this, in points, are one guide.
pub(super) const SAME_PLACE: f64 = 1e-6;

/// Where columns or rows of a set size stand when they leave room over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Align {
    /// At the left or top margin.
    #[default]
    Start,
    /// Centered between the margins.
    Center,
    /// At the right or bottom margin.
    End,
}

impl Align {
    /// The share of the room left over that is before the first cell.
    fn before(self) -> f64 {
        match self {
            Self::Start => 0.0,
            Self::Center => 0.5,
            Self::End => 1.0,
        }
    }
}

/// The columns or the rows of a grid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Cells {
    /// How many there are. Without a [`Self::size`] they fill the area between the margins.
    pub count: Option<usize>,
    /// The width of a column or the height of a row, in points. Without a [`Self::count`] there are
    /// as many as fit. The minimum is 0.001 points.
    pub size: Option<f64>,
    /// The space between two of them, in points.
    pub gutter: f64,
    /// Where fixed-size cells sit if there is room left over.
    pub align: Align,
}

/// The settings of a guide grid: what a preset keeps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GuideGrid {
    /// The vertical divisions of the grid.
    pub columns: Cells,
    /// The horizontal divisions of the grid.
    pub rows: Cells,
    /// The top inset in points.
    pub margin_top: f64,
    /// The left inset in points.
    pub margin_left: f64,
    /// The bottom inset in points.
    pub margin_bottom: f64,
    /// The right inset in points.
    pub margin_right: f64,
    /// The parts the width, and separately the height, between the margins is divided into, for a
    /// gutter of [`Self::gutter_units`] of them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grid_units: Option<usize>,
    /// The number of grid units in each gutter. Requires grid units and defaults to zero.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gutter_units: Option<usize>,
}

/// The guides of a grid.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Lines {
    /// The number of columns that fit.
    pub(super) columns: usize,
    /// The number of rows that fit.
    pub(super) rows: usize,
    /// The x of each vertical guide, ascending.
    pub(super) vertical: Vec<f64>,
    /// The y of each horizontal guide, ascending.
    pub(super) horizontal: Vec<f64>,
}

impl GuideGrid {
    /// Why the settings make no grid in any area, if they don't.
    pub fn check(&self) -> Result<(), String> {
        for (key, cells, size) in [("columns", self.columns, "columnWidth"), ("rows", self.rows, "rowHeight")] {
            if cells.count.is_some_and(|n| n > MAX_CELLS) {
                return Err(format!("`{key}` must be from 0 to {MAX_CELLS}"));
            }
            if cells.size.is_some_and(|v| !valid_cell_size(v)) {
                return Err(format!("`{size}` must be at least {MIN_CELL} pt"));
            }
            if cells.count == Some(0) && cells.size.is_some() {
                return Err(format!("`{size}` needs `{key}` of 1 or more, or none"));
            }
        }
        for (key, v) in [
            ("columnGutter", self.columns.gutter),
            ("rowGutter", self.rows.gutter),
            ("marginTop", self.margin_top),
            ("marginLeft", self.margin_left),
            ("marginBottom", self.margin_bottom),
            ("marginRight", self.margin_right),
        ] {
            if !(v.is_finite() && v >= 0.0) {
                return Err(format!("`{key}` must be 0 or more"));
            }
        }
        self.check_units()
    }

    fn check_units(&self) -> Result<(), String> {
        let Some(units) = self.grid_units else {
            return if self.gutter_units.is_some() { Err("`gutterUnits` needs `gridUnits`".into()) } else { Ok(()) };
        };
        if !(1..=MAX_UNITS).contains(&units) {
            return Err(format!("`gridUnits` must be from 1 to {MAX_UNITS}"));
        }
        let gutter_units = self.gutter_units.unwrap_or(0);
        if gutter_units > units {
            return Err("`gutterUnits` must not be more than `gridUnits`".into());
        }
        for (cells, count, gutter, size) in [(self.columns, "columns", "columnGutter", "columnWidth"), (self.rows, "rows", "rowGutter", "rowHeight")]
        {
            if cells.gutter != 0.0 || cells.size.is_some() {
                return Err(format!("`gridUnits` sets the gutters of a number of columns and rows: leave out `{gutter}` and `{size}`"));
            }
            if cells.count.is_some_and(|n| n.saturating_sub(1) * gutter_units >= units) {
                return Err(format!("`gutterUnits` leaves no room for `{count}`"));
            }
        }
        Ok(())
    }

    /// The guides in `area`: those at the margins, and those at both sides of each column and row.
    pub(super) fn lines(&self, area: Rect) -> Result<Lines, String> {
        self.check()?;
        let (x0, x1) = (area.x0 + self.margin_left, area.x1 - self.margin_right);
        let (y0, y1) = (area.y0 + self.margin_top, area.y1 - self.margin_bottom);
        let has_room = |extent: f64| extent + SAME_PLACE >= MIN_CELL;
        if !(has_room(x1 - x0) && has_room(y1 - y0)) {
            return Err("the margins leave no room in the area".into());
        }
        let by_units = |extent: f64| self.grid_units.map(|n| extent * self.gutter_units.unwrap_or(0) as f64 / n as f64);
        let cells = |c: Cells, extent: f64| Cells { gutter: by_units(extent).unwrap_or(c.gutter), ..c };
        let (columns, vertical) = sides(x0, x1, cells(self.columns, x1 - x0), "columns")?;
        let (rows, horizontal) = sides(y0, y1, cells(self.rows, y1 - y0), "rows")?;
        Ok(Lines { columns, rows, vertical, horizontal })
    }
}

/// Whether a cell size meets the minimum.
fn valid_cell_size(size: f64) -> bool {
    size.is_finite() && size >= MIN_CELL
}

/// How long `n` cells of `size` are with their gutters.
fn length(n: usize, size: f64, gutter: f64) -> f64 {
    n as f64 * size + n.saturating_sub(1) as f64 * gutter
}

/// How many `cells` there are from `lo` to `hi`, and the places of `lo`, `hi` and the sides of each
/// cell, ascending and once each. `named` is what an error calls them.
fn sides(lo: f64, hi: f64, cells: Cells, named: &str) -> Result<(usize, Vec<f64>), String> {
    let extent = hi - lo;
    let Cells { gutter, align, .. } = cells;
    let fits = |n: usize, size: f64| length(n, size, gutter) <= extent + SAME_PLACE;
    let (count, size) = match (cells.count, cells.size) {
        (Some(0), _) | (None, None) => return Ok((0, vec![lo, hi])),
        (Some(n), None) => (n, (extent - length(n, 0.0, gutter)) / n as f64),
        (Some(n), Some(size)) => (n, size),
        (None, Some(size)) => (whole_cells(extent, size, gutter), size),
    };
    if count > MAX_CELLS {
        return Err(format!("more than {MAX_CELLS} {named} fit"));
    }
    // A calculated size is large enough where cells of the minimum size fit: the area's rounding can
    // leave it just below the minimum. [`GuideGrid::check`] has checked a size that is given.
    if count == 0 || !fits(count, cells.size.unwrap_or(MIN_CELL)) {
        return Err(format!("the {named} do not fit between the margins"));
    }
    let start = lo + (extent - length(count, size, gutter)).max(0.0) * align.before();
    let near = (0..count).map(|i| start + i as f64 * (size + gutter));
    let mut places: Vec<f64> = near.flat_map(|at| [at, at + size]).chain([lo, hi]).collect();
    places.sort_by(f64::total_cmp);
    places.dedup_by(|b, a| (*b - *a).abs() <= SAME_PLACE);
    Ok((count, places))
}

/// How many whole cells of `size` fit in `extent`, counted no further than one past [`MAX_CELLS`].
fn whole_cells(extent: f64, size: f64, gutter: f64) -> usize {
    let cells = 1..=MAX_CELLS + 1;
    cells.take_while(|n| length(*n, size, gutter) <= extent + SAME_PLACE).last().unwrap_or(0)
}
