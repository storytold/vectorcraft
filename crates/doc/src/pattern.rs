//! Pattern swatches (Object → Pattern) and live Repeats (Object → Repeat): data and pure math.
//!
//! **Patterns.** A [`PatternDef`] is a named tile: art plus a tile rectangle and a tile type
//! (grid, brick by row/column, hex by column/row). Pattern space has the tile's top-left at the
//! origin; instance `(i, j)` is the art translated by `-tile.origin + tile_offset(i, j)`. A
//! [`Paint::Pattern`] maps pattern space into the document with its own `xf` (identity = tiles
//! anchored at the document origin, like Illustrator's ruler origin). Every tiling is periodic
//! on a rectangular *super-tile* ([`PatternDef::period`]), which is what renderers rasterize and
//! what SVG `<pattern>` elements repeat.
//!
//! **Repeats.** A [`RepeatSpec`] holds source art and a radial / grid / mirror arrangement; the
//! instances are the source under [`repeat_transforms`] (evaluated on demand like blends).

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::kurbo::PathEl;
use craft_geom::{Affine, BezPath, FillRule, Point, Rect, Vec2};
use serde::{Deserialize, Serialize};
use vectorcraft_color::freeform::PAGE_PX;
use vectorcraft_color::{BlendMode, Color, GradientKind, Paint};

use crate::appearance::{Appearance, AppearanceItem, FillLayer, LineCap, StrokeLayer};
use crate::node::{MaskChange, Node, NodeId, NodeKind, Scaling, TransformedMasks};
use crate::repeater::{RepeatInstance, RepeaterGeometry, RepeaterGrid};
use crate::repeater_sources::SourceSelection;
use crate::repeater_template::{NamedTile, positive, template_name_in};
use crate::symbols::Reads;
use crate::{Document, SymbolBoxes, swatches};

/// The most pattern tiles drawn one inside another, on the canvas and in every file format. A
/// pattern inside that many tiles is drawn in one paint ([`PatternDef::stand_in_paint`]).
pub const MAX_TILE_DEPTH: u32 = 4;
/// The longest side, in pixels, of the image the canvas draws a tiling's period
/// ([`PatternDef::period`]) as.
pub const MAX_TILE_PX: f64 = 2048.0;
/// The most objects an export compares to tell how those in the tiles of an overprinting pattern overlap.
pub const MAX_COMPARED_TILE_OBJECTS: usize = 512;
/// The most objects an export looks at in a pattern's art for that, those in its symbols included.
pub const MAX_SEARCHED_TILE_OBJECTS: usize = 1 << 14;
/// The deepest groups and symbols of a pattern's art are looked into for that.
pub const MAX_SEARCHED_TILE_LEVELS: usize = 32;
/// How far the boxes of two objects in a pattern's tiles reach into each other before the objects
/// overlap: more than rounding moves the shared side of two boxes. A pattern can be placed at a large
/// scale.
pub const TOUCHING_TILE_OBJECTS: f64 = 1e-9;
/// [`TOUCHING_TILE_OBJECTS`] for tiles drawn up to `stretch` times as large: an overlap that shows on
/// the page counts, down to the distances that rounding makes.
pub fn touching_tile_objects(stretch: f64) -> f64 {
    (TOUCHING_TILE_OBJECTS / stretch.max(1.0)).max(1e-13)
}
/// What an export says about the patterns nested past [`MAX_TILE_DEPTH`].
pub const NESTED_WARNING: &str = "patterns nested more than 4 deep are written as one color";
/// What an export of a separation's plate says about those it has no color for
/// ([`PatternDef::stand_in_paint`]).
pub const NESTED_OFF_PLATE_WARNING: &str =
    "patterns nested more than 4 deep are left out of plates when their art is an image, a symbol, type, a brush or another pattern";

fn half() -> f64 {
    0.5
}
fn five() -> u32 {
    5
}
fn seventy() -> f32 {
    70.0
}
fn yes() -> bool {
    true
}
fn three() -> u32 {
    3
}
fn full_turn() -> f64 {
    360.0
}

// =====================================================================================
// Patterns
// =====================================================================================

/// Pattern Options → Tile Type.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum TileType {
    #[default]
    Grid,
    /// Rows shifted horizontally by `offset` × tile width (0.5 = half brick).
    BrickByRow {
        #[serde(default = "half")]
        offset: f64,
    },
    /// Columns shifted vertically by `offset` × tile height.
    BrickByColumn {
        #[serde(default = "half")]
        offset: f64,
    },
    /// Hexagonal tiles in columns: columns ¾ tile width apart, odd columns shifted half a tile down.
    HexByColumn,
    /// Hexagonal tiles in rows: rows ¾ tile height apart, odd rows shifted half a tile right.
    HexByRow,
}

impl TileType {
    pub fn id(&self) -> &'static str {
        match self {
            TileType::Grid => "grid",
            TileType::BrickByRow { .. } => "brickByRow",
            TileType::BrickByColumn { .. } => "brickByColumn",
            TileType::HexByColumn => "hexByColumn",
            TileType::HexByRow => "hexByRow",
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            TileType::Grid => "Grid",
            TileType::BrickByRow { .. } => "Brick by Row",
            TileType::BrickByColumn { .. } => "Brick by Column",
            TileType::HexByColumn => "Hex by Column",
            TileType::HexByRow => "Hex by Row",
        }
    }
    /// Parse an id (`grid`, `brickByRow`, `brick-row`, …) with an optional brick offset.
    pub fn parse(s: &str, offset: Option<f64>) -> Option<Self> {
        let o = offset.unwrap_or(0.5);
        Some(match s.to_ascii_lowercase().replace(['-', '_', ' '], "").as_str() {
            "grid" => TileType::Grid,
            "brickbyrow" | "brickrow" | "brick" => TileType::BrickByRow { offset: o },
            "brickbycolumn" | "brickcolumn" | "brickcol" => TileType::BrickByColumn { offset: o },
            "hexbycolumn" | "hexcolumn" | "hexcol" | "hex" => TileType::HexByColumn,
            "hexbyrow" | "hexrow" => TileType::HexByRow,
            _ => return None,
        })
    }
    pub const IDS: [&'static str; 5] = ["grid", "brickByRow", "brickByColumn", "hexByColumn", "hexByRow"];

    /// Column / row steps for a `w`×`h` tile (the hex types pack columns/rows at ¾).
    pub fn steps(&self, w: f64, h: f64) -> (f64, f64) {
        match self {
            TileType::HexByColumn => (w * 0.75, h),
            TileType::HexByRow => (w, h * 0.75),
            _ => (w, h),
        }
    }
}

/// Do boxes `a` and `b` touch or overlap?
fn near(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && a.x1 >= b.x0 && a.y0 <= b.y1 && a.y1 >= b.y0
}

/// Instance indices `(i0, i1, j0, j1)`: columns `i0..=i1` of rows `j0..=j1`.
type IndexRange = (i64, i64, i64, i64);

/// Counts the positions in the ranges once, splitting the rows wherever a range starts or ends.
fn position_count(ranges: &[IndexRange]) -> i64 {
    let mut rows: Vec<_> = ranges.iter().flat_map(|r| [r.2, r.3 + 1]).collect();
    rows.sort_unstable();
    rows.dedup();
    let mut columns = ranges.to_vec();
    columns.sort_unstable_by_key(|r| r.0);

    let mut total = 0;
    for strip in rows.windows(2) {
        let mut width = 0;
        let mut end = i64::MIN;
        for &(i0, i1, j0, j1) in &columns {
            if (j0..=j1).contains(&strip[0]) {
                width += (i1 + 1).saturating_sub(i0.max(end)).max(0);
                end = end.max(i1 + 1);
            }
        }
        total += width * strip[1].saturating_sub(strip[0]);
    }
    total
}

/// The most boxes of painted art far from its tile that [`extend_far_boxes`] keeps apart.
const MAX_FAR_BOXES: usize = 32;

/// Add the boxes `far` of painted art that lies far from its tile, without those inside another.
/// Past [`MAX_FAR_BOXES`], the two boxes with the least empty space in the box around both are
/// joined, so boxes close together are joined before distant ones.
fn extend_far_boxes(boxes: &mut Vec<Rect>, mut far: Vec<Rect>) {
    // A containing box sorts ahead of the boxes it contains, so later boxes cannot replace it.
    let key = |b: &Rect| [b.x0, -b.x1, b.y0, -b.y1];
    far.sort_unstable_by(|a, b| key(a).partial_cmp(&key(b)).unwrap_or(std::cmp::Ordering::Equal));
    let start = boxes.len();
    for b in far {
        if boxes[start..].iter().any(|held| held.contains_rect(b)) {
            continue;
        }
        boxes.push(b);
        if boxes.len() - start > MAX_FAR_BOXES {
            let (i, j) = closest_pair(&boxes[start..]);
            let joined = boxes.swap_remove(start + j);
            boxes[start + i] = boxes[start + i].union(joined);
        }
    }
}

/// The indices, in ascending order, of the two boxes with the least empty space in the box around
/// both. `boxes` has at least two.
fn closest_pair(boxes: &[Rect]) -> (usize, usize) {
    let mut best = (0, 1);
    let mut least = f64::INFINITY;
    for (j, b) in boxes.iter().enumerate() {
        for (i, a) in boxes[..j].iter().enumerate() {
            let empty = a.union(*b).area() - a.area() - b.area();
            if empty < least {
                (best, least) = ((i, j), empty);
            }
        }
    }
    best
}

/// The integers in the closed ranges `spans`, each once, ascending (`up`) or descending.
fn walk(spans: impl IntoIterator<Item = (i64, i64)>, up: bool) -> Vec<i64> {
    let mut spans: Vec<(i64, i64)> = spans.into_iter().collect();
    spans.sort_unstable();
    let mut out: Vec<i64> = vec![];
    for (a, b) in spans {
        let a = out.last().map_or(a, |&l| a.max(l + 1));
        out.extend(a..=b);
    }
    if !up {
        out.reverse();
    }
    out
}

/// Position of instance (column `i`, row `j`) for a `w`×`h` tile. `(0, 0)` is at the origin.
pub fn tile_offset(tt: TileType, w: f64, h: f64, i: i64, j: i64) -> Vec2 {
    let (i_f, j_f) = (i as f64, j as f64);
    let frac = |v: f64| v - v.floor();
    match tt {
        TileType::Grid => Vec2::new(i_f * w, j_f * h),
        TileType::BrickByRow { offset } => Vec2::new(i_f * w + frac(j_f * offset) * w, j_f * h),
        TileType::BrickByColumn { offset } => Vec2::new(i_f * w, j_f * h + frac(i_f * offset) * h),
        TileType::HexByColumn => Vec2::new(i_f * w * 0.75, j_f * h + if i.rem_euclid(2) == 1 { h / 2.0 } else { 0.0 }),
        TileType::HexByRow => Vec2::new(i_f * w + if j.rem_euclid(2) == 1 { w / 2.0 } else { 0.0 }, j_f * h * 0.75),
    }
}

/// Smallest `q` in 1..=24 with `q·offset` (almost) an integer (24 when none is).
fn brick_repeat(offset: f64) -> f64 {
    for q in 1..=24 {
        let v = q as f64 * offset;
        if (v - v.round()).abs() < 1e-6 {
            return q as f64;
        }
    }
    24.0
}

/// Size of the rectangular super-tile a tiling repeats on.
pub fn tile_period(tt: TileType, w: f64, h: f64) -> (f64, f64) {
    match tt {
        TileType::Grid => (w, h),
        TileType::BrickByRow { offset } => (w, h * brick_repeat(offset)),
        TileType::BrickByColumn { offset } => (w * brick_repeat(offset), h),
        TileType::HexByColumn => (w * 1.5, h),
        TileType::HexByRow => (w, h * 1.5),
    }
}

/// Returns the raster pixels per pattern unit along x and y. `placed` maps pattern space to canvas
/// pixels. The shared base rounds the placement's geometric mean scale up to a power of two and caps
/// it at [`MAX_TILE_PX`] over the longer period. Each axis can increase its scale to its own rounded
/// canvas scale, capped by its own period.
/// An axis's own canvas scale is the distance between the sides of a placed unit square across that
/// axis. This is the axis's unit length on the canvas if the placement leaves the axes perpendicular.
/// Before rounding, a scale that is NaN or below `1e-3` counts as `1e-3`. A scale above `1000` counts
/// as `1000`.
pub fn raster_scale(placed: Affine, period: (f64, f64)) -> (f64, f64) {
    let [a, b, c, d, _, _] = placed.as_coeffs();
    let area = placed.determinant().abs();
    let rounded = |s: f64| {
        // Treat NaN as zero. Allow for roundoff just above a power of two.
        let s = (s.max(0.0) * (1.0 - 1e-6)).clamp(1e-3, 1e3);
        2f64.powf(s.log2().ceil())
    };
    let cap = |len: f64| MAX_TILE_PX / len.max(1e-6);
    let base = rounded(area.sqrt()).min(cap(period.0.max(period.1)));
    let along = |side: f64, len: f64| {
        // Area divided by the other axis's unit length gives the spacing between parallel sides.
        let own = rounded(area / side).min(cap(len));
        // Keep the scale positive even when the period is infinite.
        base.max(own).max(f64::MIN_POSITIVE)
    };
    (along(c.hypot(d), period.0), along(a.hypot(b), period.1))
}

/// Pattern Options → Overlap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Overlap {
    /// Right in front (default: left in front).
    #[serde(default)]
    pub right_in_front: bool,
    /// Bottom in front (default: top in front).
    #[serde(default)]
    pub bottom_in_front: bool,
}

/// A pattern swatch definition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatternDef {
    pub name: String,
    /// Tile rectangle in the art's coordinates.
    pub tile: Rect,
    #[serde(default)]
    pub tile_type: TileType,
    pub art: Vec<Arc<Node>>,
    #[serde(default)]
    pub overlap: Overlap,
    /// Size Tile to Art: the tile is the art bounds grown by the spacing.
    #[serde(default)]
    pub size_tile_to_art: bool,
    /// Move Tile with Art: in pattern editing mode, a move of all of the tile art moves the tile by
    /// the same offset.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub move_tile_with_art: bool,
    #[serde(default)]
    pub h_spacing: f64,
    #[serde(default)]
    pub v_spacing: f64,
    /// Pattern editing preview: copies per side (3, 5, 7, 9).
    #[serde(default = "five")]
    pub copies: u32,
    /// Dim Copies to (percent opacity of the preview copies).
    #[serde(default = "seventy")]
    pub dim_copies: f32,
    #[serde(default = "yes")]
    pub show_tile_edge: bool,
    /// Show Swatch Bounds: pattern editing mode outlines the part of the tiling the swatch repeats
    /// (the tile, or the period of a brick or hex tiling), dashed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub show_swatch_bounds: bool,
    /// Art that shows the stand-in paint of [`Self::art`] as it was before a file's images of raster
    /// effects took its place: images have no color to look up ([`Self::stand_in_paint`]). Only copies of
    /// a document made for output have it, and it isn't saved.
    #[serde(skip)]
    pub stand_in_art: Option<Arc<Node>>,
}

/// `tile` with a side that has no length, as a level or upright line gives it, made 1 pt long around
/// its middle: a tile next to nothing high would need too many rows to fill anything.
fn with_sides(tile: Rect) -> Rect {
    let side = |a: f64, b: f64| if (b - a).abs() < 1e-3 { ((a + b) / 2.0 - 0.5, (a + b) / 2.0 + 0.5) } else { (a, b) };
    let ((x0, x1), (y0, y1)) = (side(tile.x0, tile.x1), side(tile.y0, tile.y1));
    Rect::new(x0, y0, x1, y1)
}

impl PatternDef {
    /// The pattern that `v` holds. Outside this crate, use this instead of `serde_json::from_value`,
    /// for the reason [`Node::from_value`] gives.
    #[inline(never)]
    pub fn from_value(v: serde_json::Value) -> Result<PatternDef, serde_json::Error> {
        serde_json::from_value(v)
    }

    /// A pattern of `art` whose tile is the art's bounds, each symbol instance in it measured by its
    /// art in `doc`. A side on which the art has no length is 1 pt.
    pub fn sized_to_art(name: &str, art: Vec<Arc<Node>>, doc: &Document) -> Self {
        let tile = crate::live::nodes_bounds_with(&art, doc);
        let mut def = Self::new(name, art);
        def.tile = with_sides(tile.unwrap_or(def.tile));
        def
    }
    /// A pattern of `art` whose tile is the art's bounds. A symbol instance is measured by a
    /// 20 × 20 square ([`Node::geometric_bounds`]): use [`Self::sized_to_art`] for art that can
    /// hold one, unless the tile is set afterwards.
    pub fn new(name: &str, art: Vec<Arc<Node>>) -> Self {
        let tile = crate::live::nodes_bounds(&art).unwrap_or(Rect::new(0.0, 0.0, 10.0, 10.0));
        Self {
            name: name.to_string(),
            tile,
            tile_type: TileType::Grid,
            art,
            overlap: Overlap::default(),
            size_tile_to_art: false,
            move_tile_with_art: false,
            h_spacing: 0.0,
            v_spacing: 0.0,
            copies: 5,
            dim_copies: 70.0,
            show_tile_edge: true,
            show_swatch_bounds: false,
            stand_in_art: None,
        }
    }
    /// The roots of [`Self::art`] and [`Self::stand_in_art`] to visit when changing colors or
    /// overprints, or looking for inks or colors.
    pub fn color_roots(&self) -> impl Iterator<Item = &Arc<Node>> {
        self.art.iter().chain(&self.stand_in_art)
    }
    /// [`Self::color_roots`], for a change of the colors or overprints of both.
    pub fn color_roots_mut(&mut self) -> impl Iterator<Item = &mut Arc<Node>> {
        self.art.iter_mut().chain(&mut self.stand_in_art)
    }
    pub fn width(&self) -> f64 {
        self.tile.width().max(1e-3)
    }
    pub fn height(&self) -> f64 {
        self.tile.height().max(1e-3)
    }
    /// Visual bounds of the art (stroke included).
    pub fn art_bounds(&self) -> Option<Rect> {
        self.art.iter().fold(None, |acc, n| craft_geom::union_opt(acc, n.visual_bounds()))
    }
    /// The color that stands for the pattern in formats without tiles: the first solid fill its art
    /// paints. Template layers, guides, hidden objects and fills, and objects and fills at 0%
    /// opacity are left out.
    pub fn first_solid(&self) -> Option<Color> {
        fn first(n: &Node) -> Option<Color> {
            if !n.visible || n.opacity <= 0.0 || n.is_template() || n.is_guide() {
                return None;
            }
            let own = n.appearance.items.iter().find_map(|i| match i {
                AppearanceItem::Fill(f) if f.visible && f.opacity > 0.0 => f.paint.color(),
                _ => None,
            });
            own.or_else(|| n.children().into_iter().flatten().find_map(|c| first(c)))
        }
        self.art.iter().find_map(|n| first(n))
    }
    /// Re-derive the tile from the art (Size Tile to Art), each symbol instance in it measured by its
    /// art in `doc`. A side that the art and the spacing leave without a length is 1 pt.
    pub fn fit_tile_to_art(&mut self, doc: &Document) {
        if let Some(b) = crate::live::nodes_bounds_with(&self.art, doc) {
            let (h, v) = (self.h_spacing / 2.0, self.v_spacing / 2.0);
            self.tile = with_sides(Rect::new(b.x0 - h, b.y0 - v, b.x1 + h, b.y1 + v));
        }
    }
    /// Offset of instance (column `i`, row `j`) in pattern space.
    pub fn offset(&self, i: i64, j: i64) -> Vec2 {
        tile_offset(self.tile_type, self.width(), self.height(), i, j)
    }
    /// The rectangular period of the tiling (the super-tile).
    pub fn period(&self) -> (f64, f64) {
        tile_period(self.tile_type, self.width(), self.height())
    }
    /// Whether the tiling repeats after [`Self::period`]. Bricks whose offset adds up to no whole tile in
    /// 24 rows or columns don't.
    pub fn repeats(&self) -> bool {
        let (TileType::BrickByRow { offset } | TileType::BrickByColumn { offset }) = self.tile_type else { return true };
        let shift = brick_repeat(offset) * offset;
        (shift - shift.round()).abs() < 1e-6
    }
    /// `area`, the bounds of a fill in pattern space, less the strip along its edges as wide as rounding can
    /// move them against the tiles. An object that only touches the edge of the fill lies outside of it, also
    /// where the pattern is placed far away.
    pub fn surely_in(&self, area: Rect) -> Rect {
        let far = [area.x0, area.y0, area.x1, area.y1, self.tile.x0, self.tile.y0].into_iter().fold(0.0, |far: f64, v| far.max(v.abs()));
        let strip = 8.0 * f64::EPSILON * far;
        area.inflate(-strip, -strip)
    }
    /// The width and height, in whole pixels, of the image the canvas draws the tiling's period as at
    /// `scale` pixels a unit along x and y ([`raster_scale`]).
    pub fn raster_size(&self, scale: (f64, f64)) -> (u16, u16) {
        let (w, h) = self.period();
        let along = |len: f64, scale: f64| (len * scale).ceil().clamp(1.0, MAX_TILE_PX) as u16;
        (along(w, scale.0), along(h, scale.1))
    }
    /// Maps the page to the space the canvas draws the tiles' image in at two pixels a point
    /// ([`Self::raster_size`]), for tiles that `placed` maps to the page. The map measures lengths and
    /// leaves out the placement's translation. A length is longer there where the scale or the
    /// image's size is rounded up, and shorter where a period would pass [`MAX_TILE_PX`]. `around` is
    /// this map for the surrounding tiles and is the identity outside of tiles. Returns `around` if
    /// the placement has no inverse or a period is too long to represent as a finite number.
    pub fn drawn_space(&self, placed: Affine, around: Affine) -> Affine {
        let (w, h) = self.period();
        let placed = placed.with_translation(Vec2::ZERO);
        let (cols, rows) = self.raster_size(raster_scale(Affine::scale(PAGE_PX) * around * placed, (w, h)));
        let (x, y) = (f64::from(cols) / w / PAGE_PX, f64::from(rows) / h / PAGE_PX);
        let space = Affine::scale_non_uniform(x, y) * placed.inverse();
        if x > 0.0 && y > 0.0 && space.is_finite() { space } else { around }
    }
    /// The swatch bounds (Show Swatch Bounds): the period of the tiling from the tile's origin.
    pub fn swatch_bounds(&self) -> Rect {
        let (w, h) = self.period();
        Rect::from_origin_size(self.tile.origin(), (w, h))
    }
    /// Maps the art's coordinates into pattern space for instance offset `o`.
    pub fn instance_xf(&self, o: Vec2) -> Affine {
        Affine::translate(o - self.tile.origin().to_vec2())
    }
    /// Offsets (pattern space) of every instance whose art touches `region` (pattern space), in
    /// paint order: the instances "in front" per [`Overlap`] come last.
    pub fn offsets_covering(&self, region: Rect) -> Vec<Vec2> {
        self.offsets_reaching(region, &[])
    }
    /// [`Self::offsets_covering`] with the instances whose `painted` boxes touch `region` too: the
    /// box of what each object paints with its effects, in the art's coordinates. The boxes add
    /// instances only where `region` and a whole [period](Self::period) both fit the limits on
    /// positions and on copies of the art ([`Self::copies_fit`]).
    pub fn offsets_reaching(&self, region: Rect, painted: &[Rect]) -> Vec<Vec2> {
        self.offsets_as_drawn(region, painted).unwrap_or_else(|| self.offsets_of_art(region))
    }

    /// The instances that show in `region` where the canvas draws a whole [period](Self::period)
    /// with the instances of [`Self::offsets_reaching`] and repeats it: these instances too, or
    /// those of [`Self::offsets_covering`] when a whole period with the `painted` boxes is past a
    /// limit. `None` when the period fits the limits and `region` does not.
    pub fn offsets_as_drawn(&self, region: Rect, painted: &[Rect]) -> Option<Vec<Vec2>> {
        if painted.iter().any(|b| b.is_finite() && !self.tile.contains_rect(*b)) {
            let (w, h) = self.period();
            let period = Rect::new(0.0, 0.0, w, h);
            let offsets = self.offsets_with_painted(region, painted);
            let period_fits = if region == period { offsets.is_some() } else { self.offsets_with_painted(period, painted).is_some() };
            if period_fits {
                return offsets;
            }
        }
        Some(self.offsets_of_art(region))
    }

    /// The offsets at which the box of the art or the tile touches `region`.
    fn offsets_of_art(&self, region: Rect) -> Vec<Vec2> {
        self.covering_ranges(region).map(|(boxes, ranges)| self.offsets_in(region, &boxes, &ranges)).unwrap_or_default()
    }

    /// How many positions [`Self::offsets_reaching`] visits for the `painted` boxes at most, in
    /// `region` and in a whole [period](Self::period). Boxes past the limit on positions visit none.
    pub fn painted_positions(&self, region: Rect, painted: &[Rect]) -> usize {
        let (w, h) = self.period();
        let count = |region| self.ranges_reaching(region, painted).map_or(0, |(_, ranges)| position_count(&ranges));
        usize::try_from(count(region) + count(Rect::new(0.0, 0.0, w, h))).unwrap_or(usize::MAX)
    }

    /// Returns the offsets with painted bounds when the region fits both limits.
    fn offsets_with_painted(&self, region: Rect, painted: &[Rect]) -> Option<Vec<Vec2>> {
        let (boxes, ranges) = self.ranges_reaching(region, painted)?;
        let offsets = self.offsets_in(region, &boxes, &ranges);
        self.copies_fit(offsets.len()).then_some(offsets)
    }

    /// Whether the `painted` boxes show art from more instances in a whole [period](Self::period) than
    /// those of [`Self::offsets_covering`], and [`Self::offsets_reaching`] leaves them out because the
    /// period with them is past a limit.
    pub fn leaves_out_painted(&self, painted: &[Rect]) -> bool {
        let (w, h) = self.period();
        let period = Rect::new(0.0, 0.0, w, h);
        let Some((own, own_ranges)) = self.covering_ranges(period) else { return false };
        // The boxes that the art's own box does not hold take the positions past the limit.
        let Some((boxes, ranges)) = self.ranges_reaching(period, painted) else { return true };
        let count = self.offsets_in(period, &boxes, &ranges).len();
        !self.copies_fit(count) && count > self.offsets_in(period, &own, &own_ranges).len()
    }

    /// The offsets in `ranges` at which one of `boxes` touches `region` ([`Self::ranges_reaching`]),
    /// in paint order.
    fn offsets_in(&self, region: Rect, boxes: &[Rect], ranges: &[IndexRange]) -> Vec<Vec2> {
        let hits = |o: Vec2| {
            boxes.iter().any(|&ab| {
                let r = ab + o;
                r.x0 < region.x1 && r.x1 > region.x0 && r.y0 < region.y1 && r.y1 > region.y0
            })
        };
        // Paint order: rows, then columns, each in the order [`Overlap`] puts in front last. The
        // walk visits each position of the boxes' ranges once, and none between them; the hits come
        // in that order, with no set and no sort of the hits.
        let mut out = vec![];
        for j in walk(ranges.iter().map(|r| (r.2, r.3)), self.overlap.bottom_in_front) {
            let cols = ranges.iter().filter(|r| (r.2..=r.3).contains(&j)).map(|r| (r.0, r.1));
            for i in walk(cols, self.overlap.right_in_front) {
                let o = self.offset(i, j);
                if hits(o) {
                    out.push(o);
                }
            }
        }
        out
    }
    /// [`Self::offsets_covering`] for `region` in the space `paint_xf` places the pattern in. Empty
    /// for a placement that can't be undone; one at a very small scale can be.
    pub fn offsets_placed(&self, paint_xf: Affine, region: Rect) -> Vec<Vec2> {
        let inverse = paint_xf.inverse();
        if !paint_xf.determinant().is_finite() || !inverse.is_finite() {
            return vec![];
        }
        self.offsets_covering(inverse.transform_rect_bbox(region))
    }
    /// The boxes (pattern space, relative to an instance's offset) [`Self::offsets_covering`]
    /// tests against `region`, with the index ranges `(i0, i1, j0, j1)` it walks for each, or
    /// `None` where it places nothing.
    fn covering_ranges(&self, region: Rect) -> Option<(Vec<Rect>, Vec<IndexRange>)> {
        self.ranges_reaching(region, &[])
    }

    /// Returns separate boxes and index ranges for art that can reach the region.
    fn ranges_reaching(&self, region: Rect, painted: &[Rect]) -> Option<(Vec<Rect>, Vec<IndexRange>)> {
        let (w, h) = (self.width(), self.height());
        let origin = self.tile.origin().to_vec2();
        let tile = self.tile - origin;
        let nearby = tile.inflate(w, h);
        // The tile and the art's own bounds share a box when they are close. Separate boxes avoid
        // counting the positions between the tile and distant art.
        let mut boxes = match self.art_bounds().map(|b| b - origin) {
            Some(art) if near(art, nearby) => vec![art.union(tile)],
            Some(art) => vec![art, tile],
            None => vec![tile],
        };
        let painted = painted.iter().map(|&b| b - origin).filter(|b| b.is_finite() && !boxes.iter().any(|held| held.contains_rect(*b)));
        let (close, far): (Vec<_>, Vec<_>) = painted.partition(|&b| near(b, nearby));
        boxes.extend(close.into_iter().reduce(|a, b| a.union(b)));
        extend_far_boxes(&mut boxes, far);
        let (sx, sy) = self.tile_type.steps(w, h);
        // Brick and hex shifts span less than one tile. The ranges include room for those shifts
        // and round outward to whole indices. A range that exceeds the position limit on its own
        // makes the whole walk too large.
        let index = |v: f64| (v.abs() < 9.0e18).then_some(v as i64);
        let mut ranges = Vec::with_capacity(boxes.len());
        for ab in &boxes {
            let i0 = index(((region.x0 - ab.x1 - w) / sx).floor())? - 1;
            let i1 = index(((region.x1 - ab.x0 + w) / sx).ceil())? + 1;
            let j0 = index(((region.y0 - ab.y1 - h) / sy).floor())? - 1;
            let j1 = index(((region.y1 - ab.y0 + h) / sy).ceil())? + 1;
            let span = |a: i64, b: i64| b.saturating_sub(a).saturating_add(1);
            if i1 <= i0 || j1 <= j0 || span(i0, i1).saturating_mul(span(j0, j1)) > 250_000 {
                return None;
            }
            ranges.push((i0, i1, j0, j1));
        }
        (position_count(&ranges) <= 250_000).then_some((boxes, ranges))
    }
    /// Offsets of the pattern-editing preview copies (`copies`×`copies` around the tile, the
    /// centre `(0, 0)` excluded), in row-major order (not paint order).
    pub fn preview_offsets(&self) -> Vec<Vec2> {
        let k = (self.copies.clamp(1, 15) / 2) as i64;
        let mut out = vec![];
        for j in -k..=k {
            for i in -k..=k {
                if (i, j) != (0, 0) {
                    out.push(self.offset(i, j));
                }
            }
        }
        out
    }
    /// Offsets of every pattern-editing preview copy, including the centre tile, in the same paint
    /// order [`offsets_covering`] uses for [`Overlap`].
    pub fn preview_offsets_in_paint_order(&self) -> Vec<Vec2> {
        let k = (self.copies.clamp(1, 15) / 2) as i64;
        let (i0, i1, j0, j1) = (-k, k, -k, k);
        let mut out = vec![];
        let rows: Vec<i64> = if self.overlap.bottom_in_front { (j0..=j1).collect() } else { (j0..=j1).rev().collect() };
        for &j in &rows {
            let cols: Vec<i64> = if self.overlap.right_in_front { (i0..=i1).collect() } else { (i0..=i1).rev().collect() };
            for i in cols {
                out.push(self.offset(i, j));
            }
        }
        out
    }
    /// Preview copies drawn before and after the centre tile in [`Self::preview_offsets_in_paint_order`],
    /// for one dimmed composite each (the centre tile is drawn at full strength between them).
    pub fn preview_offsets_dimmed_sides(&self) -> (Vec<Vec2>, Vec<Vec2>) {
        let mut before = vec![];
        let mut after = vec![];
        let mut past_center = false;
        for o in self.preview_offsets_in_paint_order() {
            if o.x == 0.0 && o.y == 0.0 {
                past_center = true;
            } else if past_center {
                after.push(o);
            } else {
                before.push(o);
            }
        }
        (before, after)
    }
    /// Instances covering `region` (document space) as plain nodes for a pattern painted with
    /// `paint_xf` (pattern space → document), fresh-id-less (id 0). The pattern paints of the art
    /// move with it, as the canvas draws them, and its strokes keep their weight: a writer draws the
    /// art of a scaled pattern under [`Self::instance_xf`] instead, and Expand uses
    /// [`Self::instances_at`].
    pub fn instances_in(&self, paint_xf: Affine, region: Rect) -> Vec<Node> {
        let offsets = self.offsets_covering(paint_xf.inverse().transform_rect_bbox(region));
        self.instances_at(&offsets, paint_xf, Scaling { patterns: true, ..Default::default() })
    }
    /// The instances at `offsets` under `paint_xf` as plain nodes, without ids (id 0), each placed
    /// with `scaling` (what scales with `paint_xf` besides geometry).
    pub fn instances_at(&self, offsets: &[Vec2], paint_xf: Affine, scaling: impl Into<Scaling>) -> Vec<Node> {
        self.place_tiles(&self.art, offsets, paint_xf, scaling.into())
    }

    /// The tile's art where it is stored, without ids (id 0), for a writer that places it itself:
    /// [`Self::instance_xf`] maps it to each offset of [`Self::offsets_covering`].
    pub fn tile_art(&self) -> Vec<Node> {
        let bare = |a: &Arc<Node>| {
            let mut n = (**a).clone();
            zero_ids(&mut n);
            n
        };
        self.art.iter().map(bare).collect()
    }

    /// Whether [`Self::instances_in`] gives no instances for the same arguments because the walk over
    /// `region` would visit more tile positions than a fill places. `false` for a pattern without
    /// art, a placement that can't be inverted and a region that isn't finite, which draw nothing.
    pub fn exceeds_tile_limit(&self, paint_xf: Affine, region: Rect) -> bool {
        let inverse = paint_xf.inverse();
        !self.art.is_empty() && inverse.is_finite() && region.is_finite() && self.covering_ranges(inverse.transform_rect_bbox(region)).is_none()
    }

    /// Whether a fill placed by `paint_xf` inside `depth` other tiles is past [`MAX_TILE_DEPTH`].
    /// `false` for a pattern without art and a placement that can't be inverted, which draw nothing.
    pub fn nests_too_deep(&self, paint_xf: Affine, depth: u32) -> bool {
        depth >= MAX_TILE_DEPTH && !self.art.is_empty() && paint_xf.inverse().is_finite()
    }

    /// One paint for a fill whose tiles aren't placed ([`Self::exceeds_tile_limit`],
    /// [`Self::nests_too_deep`]): the first solid fill or stroke its art shows, or the first visible
    /// stop of a gradient (the first visible point of a freeform one that has its own). `Paint::None`
    /// for art that paints nothing, and `None` for art whose color isn't looked up (images, symbols,
    /// type, brushed strokes, other patterns, freeform gradients without points or stops, and art with
    /// an opacity mask, unless the mask is black all over and hides it). `brushed` tells whether a
    /// stroke draws with a brush: one that names a brush the document lacks draws as a plain line. In a
    /// document separated for one plate (`plate`), an overprinting item without a paint is one that
    /// puts no ink on that plate, and is the first there too, so that every plate takes the same item.
    /// The art is [`Self::stand_in_art`] where the definition has one.
    pub fn stand_in_paint(&self, plate: bool, brushed: &dyn Fn(&StrokeLayer) -> bool) -> Option<StandIn> {
        self.find_stand_in(StandInSearch { plate, brushed, keeps_gradients: false, other: false, reshaped: false })
    }

    /// What `search` finds in the art that [`Self::stand_in_paint`] searches.
    fn find_stand_in(&self, mut search: StandInSearch) -> Option<StandIn> {
        let first = self.stand_in_roots().iter().find_map(|a| search.object(a, None));
        first.or_else(|| (!search.other).then(|| StandIn::plain(Paint::None)))
    }

    /// The art that [`Self::stand_in_paint`] searches.
    fn stand_in_roots(&self) -> &[Arc<Node>] {
        self.stand_in_art.as_ref().map_or(&self.art[..], std::slice::from_ref)
    }

    /// [`Self::stand_in_art`] for a copy of this definition whose art becomes images: with it, the copy has
    /// the stand-in paint that this has, on each plate too. A gradient is kept whole for that, since the
    /// plates it puts ink on depend on all of its stops. `None` for art whose color isn't looked up.
    /// `brushed` is for [`Self::stand_in_paint`].
    pub fn art_to_stand_in(&self, brushed: &dyn Fn(&StrokeLayer) -> bool) -> Option<Arc<Node>> {
        self.stand_in_art.clone().or_else(|| {
            let search = StandInSearch { plate: false, brushed, keeps_gradients: true, other: false, reshaped: false };
            self.find_stand_in(search).map(|found| Arc::new(found.art()))
        })
    }

    /// Whether `tiles` copies of the tile's art hold at most [`MAX_TILE_WORK`] ([`art_size`]).
    pub fn copies_fit(&self, tiles: usize) -> bool {
        art_copies_fit(&self.art, tiles)
    }

    /// Whether a fill whose tiles aren't placed draws anything: a color its art shows
    /// ([`Self::stand_in_paint`], which `brushed` is for), or the gray for art whose color isn't looked
    /// up. `false` only for art that paints nothing.
    pub fn stand_in_draws(&self, brushed: &dyn Fn(&StrokeLayer) -> bool) -> bool {
        self.stand_in_paint(false, brushed).is_none_or(|found| !found.paint.is_none())
    }

    /// How many objects a search of the tile's art for its color looks at at most
    /// ([`Self::stand_in_paint`]), for callers that limit their work.
    pub fn stand_in_work(&self) -> usize {
        self.stand_in_roots().iter().map(|a| a.count_with_masks()).fold(1, usize::saturating_add)
    }

    /// Place tiles for an envelope, each instance of the art as `art` evaluates it, once, where the
    /// pattern stores it, with `scaling`. A bounded expansion reserves the tiles' artwork before
    /// cloning it. `None` when the expansion has no room for the art or the tiles, for a fill that
    /// needs too many tiles ([`Self::exceeds_tile_limit`]), and when the tiles are too detailed, as
    /// stored ([`Self::copies_fit`]) or as evaluated, so the caller keeps the pattern fill. A placement
    /// that can't be inverted lays none. The tiles are those of [`Self::offsets_covering`].
    pub fn instances_in_for_warp(&self, paint_xf: Affine, region: Rect, scaling: impl Into<Scaling>, art: crate::live::TileArt) -> Option<Vec<Node>> {
        self.instances_in_for_warp_reserving(paint_xf, region, scaling, art, |_| Vec::new(), |_| true)
    }

    /// [`Self::instances_in_for_warp`] with the instances that only the painted art shows in
    /// `region` too ([`Self::offsets_as_drawn`]): `painted` measures the box of what each evaluated
    /// object paints with its effects, once, in the art's coordinates. `None` also when a whole period
    /// with these instances fits the limits and `region` with them does not. `reserve` is charged for
    /// the objects of the tiles: those of the art as it is stored before it is evaluated, and, before
    /// any tile is cloned, what evaluating adds to them and the objects of the tiles that the painted
    /// boxes add. `None` also when it refuses.
    pub fn instances_in_for_warp_reserving(
        &self,
        paint_xf: Affine,
        region: Rect,
        scaling: impl Into<Scaling>,
        art: crate::live::TileArt,
        painted: impl Fn(&[Arc<Node>]) -> Vec<Rect>,
        reserve: impl Fn(usize) -> bool,
    ) -> Option<Vec<Node>> {
        if self.exceeds_tile_limit(paint_xf, region) {
            return None;
        }
        let near = paint_xf.inverse().transform_rect_bbox(region);
        let covering = self.offsets_covering(near).len();
        if covering == 0 {
            return Some(vec![]);
        }
        if !self.copies_fit(covering) {
            return None;
        }
        let size = |art: &[Arc<Node>], of: fn(&Node) -> usize| art.iter().map(|a| of(a)).fold(0usize, usize::saturating_add);
        // Evaluating the art spends its work an object at a time, which is lost where the tiles then
        // do not fit: look for room for the tiles first.
        let work = crate::live::TileWork::start(|| size(&self.art, crate::live::placement_size), covering)?;
        let stored = size(&self.art, Node::count_with_masks);
        if !reserve(stored.saturating_mul(covering)) {
            return None;
        }
        let refusals = crate::live::generation_refusals();
        let art = self.art.iter().map(|a| art(a).map(Arc::new)).collect::<Option<Vec<_>>>()?;
        // Measuring evaluates the effects that are left on the art again.
        let boxes = crate::live::without_second_charge(refusals, || painted(&art));
        let offsets = self.offsets_as_drawn(near, &boxes)?;
        if !art_copies_fit(&art, offsets.len()) {
            return None;
        }
        let evaluated = size(&art, Node::count_with_masks);
        let added = evaluated.saturating_sub(stored);
        let objects = size(&art, Node::count);
        let masked = evaluated.saturating_sub(objects).saturating_sub(stored.saturating_sub(size(&self.art, Node::count)));
        let work_fits = work.reserve_copies(|| size(&art, crate::live::placement_size), objects, masked, offsets.len());
        let more = stored.saturating_mul(offsets.len().saturating_sub(covering));
        let fits = work_fits && reserve(added.saturating_mul(offsets.len()).saturating_add(more));
        fits.then(|| self.place_tiles(&art, &offsets, paint_xf, scaling.into()))
    }

    /// `art` placed at each of `offsets` ([`Self::instance_xf`]) under `paint_xf`.
    fn place_tiles(&self, art: &[Arc<Node>], offsets: &[Vec2], paint_xf: Affine, scaling: Scaling) -> Vec<Node> {
        let instance = |&o: &Vec2| {
            let m = paint_xf * self.instance_xf(o);
            art.iter().map(move |a| placed_copy(a, m, scaling))
        };
        offsets.iter().flat_map(instance).collect()
    }
}

/// Whether `tiles` copies of `art` hold at most [`MAX_TILE_WORK`] ([`art_size`]).
fn art_copies_fit(art: &[Arc<Node>], tiles: usize) -> bool {
    let size = art.iter().map(|a| art_size(a)).fold(0, usize::saturating_add);
    tiles.saturating_mul(size) <= MAX_TILE_WORK
}

/// A copy of pattern art `a` placed by `m` with `scaling` ([`place_art`]), without ids (id 0).
pub fn placed_copy(a: &Node, m: Affine, scaling: impl Into<crate::node::Scaling>) -> Node {
    let mut n = a.clone();
    place_art(&mut n, m, scaling);
    zero_ids(&mut n);
    n
}

/// The work of placing one turned copy of `art` and measuring it, for
/// [`SymbolBoxes::charge_placed_copy`]: its objects, path points and nested copies, the shapes that
/// live clipping paths in it are evaluated to, and, for each Repeat in it, the objects in the art of
/// every symbol it shows, which laying out the Repeat can measure again.
pub(crate) fn placed_copy_work(art: &[Arc<Node>], symbols: &SymbolBoxes<'_>) -> u64 {
    let own = art.iter().fold(0_u64, |work, n| work.saturating_add(crate::symbols::copy_measurement_cost(n, false)));
    let (mut clips, mut repeats, mut objects) = (0_u64, 0_u64, 0_u64);
    let mut seen = HashSet::new();
    let mut left: Vec<&Arc<Node>> = art.iter().collect();
    while let Some(n) = left.pop() {
        objects += 1;
        match &n.kind {
            NodeKind::Repeat(_) => repeats += 1,
            NodeKind::SymbolInstance { symbol, .. } if seen.insert(symbol.as_str()) => left.extend(symbols.symbol_art(symbol)),
            _ => {}
        }
        if let Some(mask) = n.clipping_path() {
            for c in mask.clip_objects().into_iter().filter(|c| c.clips_in_part()) {
                let size = c.evaluated_clip().map_or(crate::hit::LIVE_KEPT_SIZE, |shapes| shapes.size);
                clips = clips.saturating_add(size as u64);
            }
        }
        left.extend(n.children().into_iter().flatten());
    }
    own.saturating_add(clips).saturating_add(objects.saturating_mul(repeats))
}

/// The paint that stands in for the tiles of a pattern fill ([`PatternDef::stand_in_paint`]), and how
/// the art it comes from draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct StandIn {
    pub paint: Paint,
    pub overprint: bool,
    /// Whether the object it comes from, or a group around that in the tile, isolates blending. The paint
    /// then overprints only inside that object, in a file that has a group for it.
    pub isolated: bool,
    /// The mode it blends with what is below the tiles in.
    pub blend: BlendMode,
    /// The blend mode of the fill or stroke itself, without those of the objects it is in.
    pub row_blend: BlendMode,
    /// The opacity of the gradient stop, the fill or stroke, the object and its groups together.
    pub opacity: f32,
}

impl StandIn {
    /// `paint` in Normal mode at full opacity, knocking out.
    pub fn plain(paint: Paint) -> Self {
        Self { paint, overprint: false, isolated: false, blend: BlendMode::Normal, row_blend: BlendMode::Normal, opacity: 1.0 }
    }

    /// A square that [`PatternDef::stand_in_paint`] reads this from ([`PatternDef::stand_in_art`]).
    fn art(mut self) -> Node {
        if let Paint::Gradient(g) = &mut self.paint {
            // Its first color shows alone: no hues between its stops mix a spot ink.
            g.gradient.method = Default::default();
        }
        let mut fill = FillLayer::new(self.paint);
        (fill.overprint, fill.blend, fill.opacity) = (self.overprint, self.row_blend, self.opacity);
        let appearance = Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() };
        let mut square = Node::path(NodeId(0), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), appearance);
        square.isolate = self.isolated;
        // The mode of an object that has one, or isolates its blending, counts instead of its fill's.
        if self.isolated || self.blend != self.row_blend {
            square.blend = self.blend;
        }
        square
    }
}

/// The search for the first color a pattern's art shows, in paint order
/// ([`PatternDef::stand_in_paint`]). Each step takes the box of the clips around the art, if any.
struct StandInSearch<'a> {
    plate: bool,
    brushed: &'a dyn Fn(&StrokeLayer) -> bool,
    /// Whether the paint found for a gradient is the whole gradient, and not its first color.
    keeps_gradients: bool,
    /// Whether art that has no color to give shows, such as a brushed stroke.
    other: bool,
    /// Whether effects of the object searched, or of one around it, can change its shape.
    reshaped: bool,
}

impl StandInSearch<'_> {
    /// The first color `n` shows.
    fn object(&mut self, n: &Node, clip: Option<Rect>) -> Option<StandIn> {
        if n.draws_nothing() || n.is_guide() {
            return None;
        }
        let mask = n.extras().mask.as_deref().filter(|m| !m.disabled);
        if mask.is_some_and(Self::hides_all) {
            return None;
        }
        // Effects can move the art they draw, and give it another shape.
        let outer = self.reshaped;
        let changed = any_shown(&n.appearance.effects);
        self.reshaped |= changed;
        let found = self.inside(n, clip.filter(|_| !changed));
        self.reshaped = outer;
        let mut found = found?;
        if mask.is_some() {
            // The mask decides how much of the color shows, and where.
            self.other = true;
            return None;
        }
        // Blending inside an object reaches what is below it unless the object has a mode of its own or
        // isolates it.
        if n.blend != BlendMode::Normal || n.isolate {
            found.blend = n.blend;
        }
        found.isolated |= n.isolate;
        found.opacity *= n.opacity;
        Some(found)
    }

    /// [`Self::object`] without the blending mode, opacity and mask of `n` itself.
    fn inside(&mut self, n: &Node, clip: Option<Rect>) -> Option<StandIn> {
        // An instance's own fill only stains its symbol's art.
        if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
            self.other = true;
            return None;
        }
        let drawn = Self::shaped(n, Extent::Point, self.reshaped);
        let reaches = clip.is_none_or(|c| {
            let in_clip = |b: Rect| b.x0 < c.x1 && c.x0 < b.x1 && b.y0 < c.y1 && c.y0 < b.y1;
            !Self::boxed(n) || n.visual_bounds().is_none_or(in_clip)
        });
        let (below, above) = n.appearance.split_contents();
        self.rows(n, below, drawn && reaches).or_else(|| self.contents(n, clip, reaches)).or_else(|| self.rows(n, above, drawn && reaches))
    }

    /// Whether the boxes of `n` hold all that it draws. Those of type, symbols and live art are
    /// estimates, and effects and brushes draw past them.
    fn boxed(n: &Node) -> bool {
        let plain = |i: &AppearanceItem| !any_shown(i.effects()) && !matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some());
        let kind = matches!(
            n.kind,
            NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Image(_) | NodeKind::Group { .. } | NodeKind::Layer { .. }
        );
        kind && !any_shown(&n.appearance.effects)
            && n.appearance.items.iter().all(plain)
            && n.children().into_iter().flatten().all(|c| Self::boxed(c))
    }

    /// Whether the clipping path `path`, which has no effects, clips to less than `extent`: it has no
    /// shape as large as that, or an overlap in it has a member without one. A clipping path without an
    /// area hides all that it clips.
    fn clips_below(path: &Node, extent: Extent) -> bool {
        !path.clip_area(None).holds(&|shapes| shapes.iter().any(|(shape, rule)| extent.fits(shape, *rule)))
    }

    /// Whether `n` has a shape for its fills and strokes to paint, at least as large as `extent`. A
    /// point or a straight line covers no area until an effect changes it, nor do contours that cancel
    /// out under the fill rule. A group paints the shapes of its visible members, or the region it clips
    /// to. Images and symbols among them have none unless they are `outlined`, as in a compound shape
    /// and under an effect.
    fn shaped(n: &Node, extent: Extent, outlined: bool) -> bool {
        let changed = any_shown(&n.appearance.effects);
        let extent = if changed { Extent::Point } else { extent };
        let outlined = outlined || changed || n.is_compound_shape();
        let has = |p: &craft_geom::PathData, rule: FillRule| match extent {
            Extent::Point => p.subpaths.iter().any(|s| !s.anchors.is_empty()),
            _ => extent.fits(&p.to_bezpath(), rule),
        };
        match &n.kind {
            NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. } => false,
            NodeKind::Path { path, rule, .. } => has(path, *rule),
            // The rule fills the contours of all the members together.
            NodeKind::Compound { children, rule } if extent == Extent::Area => {
                let mut whole = BezPath::new();
                children.iter().filter_map(|c| c.path_data()).for_each(|p| whole.extend(p.to_bezpath()));
                extent.fits(&whole, *rule)
            }
            NodeKind::Compound { children, rule } => children.iter().filter_map(|c| c.path_data()).any(|p| has(p, *rule)),
            NodeKind::Group { .. } | NodeKind::Layer { .. } if n.clips() => {
                n.clipping_path().is_some_and(|c| c.has_clip_shapes() && !(extent != Extent::Point && Self::boxed(c) && Self::clips_below(c, extent)))
            }
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().filter(|c| c.visible).any(|c| {
                let changed = c.appearance.items.iter().any(|i| any_shown(i.effects()));
                match &c.kind {
                    NodeKind::Image(_) | NodeKind::SymbolInstance { .. } => outlined || changed || any_shown(&c.appearance.effects),
                    _ => Self::shaped(c, if changed { Extent::Point } else { extent }, outlined),
                }
            }),
            _ => true,
        }
    }

    /// Whether the opacity mask `mask` hides all of its object: it clips, and all its art is black.
    fn hides_all(mask: &crate::OpacityMask) -> bool {
        fn black(n: &Node) -> bool {
            let row = |i: &AppearanceItem| match i.paint() {
                Paint::None => true,
                Paint::Solid { color, .. } => color.to_rgb().iter().all(|v| *v <= 0.0),
                _ => false,
            };
            let rows = n.appearance.items.iter().filter(|i| i.visible()).all(row);
            rows && !matches!(n.kind, NodeKind::Image(_)) && n.children().into_iter().flatten().filter(|c| c.visible).all(|c| black(c))
        }
        mask.clip && !mask.invert && Self::boxed(&mask.art) && black(&mask.art)
    }

    /// Whether the shape of `n` is large enough for its fill or stroke `row` to paint, or effects can
    /// make it so.
    fn fits(n: &Node, row: &AppearanceItem, reshaped: bool, brushed: &dyn Fn(&StrokeLayer) -> bool) -> bool {
        reshaped || any_shown(row.effects()) || Self::shaped(n, Extent::needed_by(row, brushed), false)
    }

    /// The first color the fills and strokes `items` of `n` show, where `n` has a shape to paint that
    /// can reach the clips around it (`drawn`).
    fn rows(&mut self, n: &Node, items: &[AppearanceItem], drawn: bool) -> Option<StandIn> {
        // A row on an image draws only with a shape of its own ([`crate::overprint::image_row_draws`]).
        let image = matches!(n.kind, NodeKind::Image(_));
        let reshaped = self.reshaped;
        // A stroke whose brush the document doesn't have is drawn plain.
        let brushed = self.brushed;
        let brushed = |s: &StrokeLayer| s.brush.is_some() && brushed(s);
        let plate = self.plate;
        let shows = |i: &&AppearanceItem| {
            i.visible()
                && i.opacity() > 0.0
                && (!i.paint().is_none() || (plate && i.overprint()))
                && drawn
                && !matches!(i, AppearanceItem::Stroke(s) if s.width <= 0.0)
                && Self::fits(n, i, reshaped, &brushed)
                && (!image || i.effects().iter().any(crate::Effect::gives_image_shape))
        };
        let keeps_gradients = self.keeps_gradients;
        for i in items.iter().filter(shows) {
            let shown = |paint: Paint, opacity: f32| {
                let (paint, opacity) = match i.paint() {
                    gradient @ Paint::Gradient(_) if keeps_gradients => (gradient.clone(), 1.0),
                    _ => (paint, opacity),
                };
                let blend = i.blend();
                Some(StandIn { paint, overprint: i.overprint(), isolated: false, blend, row_blend: blend, opacity: i.opacity() * opacity })
            };
            match i.paint() {
                // On a plate that it puts no ink on.
                Paint::None => return shown(Paint::None, 1.0),
                _ if matches!(i, AppearanceItem::Stroke(s) if brushed(s)) => self.other = true,
                p @ Paint::Solid { .. } => return shown(p.clone(), 1.0),
                // A freeform gradient with points of its own is drawn from them, not from its stops.
                Paint::Gradient(g) if g.gradient.kind == GradientKind::Freeform && g.has_freeform_points() => {
                    if let Some(p) = g.freeform.iter().flat_map(|f| &f.points).find(|p| p.opacity > 0.0) {
                        return shown(Paint::solid(p.color), p.opacity);
                    }
                }
                // One without points or stops is drawn from the points placed automatically.
                Paint::Gradient(g) if g.gradient.kind == GradientKind::Freeform && g.gradient.stops.is_empty() => self.other = true,
                Paint::Gradient(g) => {
                    if let Some(s) = g.gradient.stops.iter().find(|s| s.opacity > 0.0) {
                        // A spot ink mixed with process inks is written as the mix looks.
                        let (swatch, tint) = if s.plates.is_some() { (None, 1.0) } else { (s.swatch.clone(), s.tint) };
                        return shown(Paint::Solid { color: s.color, swatch, tint }, s.opacity);
                    }
                }
                Paint::Pattern { .. } => self.other = true,
            }
        }
        None
    }

    /// The first color the contents of `n` show, between its rows.
    fn contents(&mut self, n: &Node, clip: Option<Rect>, reaches: bool) -> Option<StandIn> {
        match &n.kind {
            // The members of a compound path or shape are drawn with its own paints.
            NodeKind::Path { .. } | NodeKind::Compound { .. } => None,
            NodeKind::Group { .. } if n.is_compound_shape() => None,
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } if n.clips() => {
                let (path, mut clipped) = crate::split_clipping_path(children)?;
                let paint = path.clip_paint_on(self.plate);
                if let Some(found) = paint.background.and_then(|b| self.object(&b, clip)) {
                    return Some(found);
                }
                // Nothing to clip by hides the clipped art.
                if !path.has_clip_shapes() {
                    return None;
                }
                // So does a clipping path without an area, whose stroke still shows.
                if !self.reshaped && Self::boxed(path) && Self::clips_below(path, Extent::Area) {
                    return paint.stroke.and_then(|s| self.object(&s, clip));
                }
                let area = match (path.clip_shapes_box(&|n| n.geometric_bounds()).filter(|_| Self::boxed(path)), clip) {
                    (Some(b), Some(c)) => Some(b.intersect(c)),
                    (b, c) => b.or(c),
                };
                if area.is_none_or(|a| !a.is_zero_area())
                    && let Some(found) = paint.fill.and_then(|f| self.object(&f, area)).or_else(|| clipped.find_map(|c| self.object(c, area)))
                {
                    return Some(found);
                }
                paint.stroke.and_then(|s| self.object(&s, clip))
            }
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().find_map(|c| self.object(c, clip)),
            _ => {
                self.other |= reaches;
                None
            }
        }
    }
}

/// Whether `n` has a shape for its fill or stroke `row` to paint, as [`PatternDef::stand_in_paint`]
/// asks: a fill needs an area, and a plain stroke with a butt cap a line. `reshaped` tells whether
/// something around `n`, such as an effect of its group, can change its shape, so that a line or a
/// point counts too, and `brushed` whether a stroke that names a brush draws with one.
pub fn row_has_shape(n: &Node, row: &AppearanceItem, reshaped: bool, brushed: &dyn Fn(&StrokeLayer) -> bool) -> bool {
    let reshaped = reshaped || any_shown(&n.appearance.effects);
    let brushed = |s: &StrokeLayer| s.brush.is_some() && brushed(s);
    StandInSearch::shaped(n, Extent::Point, reshaped) && StandInSearch::fits(n, row, reshaped, &brushed)
}

/// Whether any of `effects` is on.
fn any_shown(effects: &[crate::Effect]) -> bool {
    effects.iter().any(|e| e.visible)
}

/// How large a shape must be for a fill or stroke to paint it.
#[derive(Clone, Copy, PartialEq)]
enum Extent<'a> {
    Point,
    Line,
    /// A line on which the dashes of the stroke paint something.
    Dashes(&'a StrokeLayer),
    Area,
}

impl<'a> Extent<'a> {
    /// How large a shape `item` needs to paint, where `brushed` tells whether a stroke draws with a
    /// brush. A plain stroke draws a dot at a point, with a butt cap none. Its dashes can leave out all
    /// of a line.
    fn needed_by(item: &'a AppearanceItem, brushed: &dyn Fn(&StrokeLayer) -> bool) -> Self {
        let AppearanceItem::Stroke(s) = item else { return Self::Area };
        if brushed(s) || s.start_arrow.is_some() || s.end_arrow.is_some() {
            Self::Point
        } else if s.dash.is_some() {
            Self::Dashes(s)
        } else if s.cap == LineCap::Butt {
            Self::Line
        } else {
            Self::Point
        }
    }

    /// Whether `path`, filled by `rule`, is at least this large.
    fn fits(self, path: &BezPath, rule: FillRule) -> bool {
        match self {
            Self::Point => !path.elements().is_empty(),
            Self::Line => has_length(path),
            Self::Dashes(s) => {
                let dots = s.cap != LineCap::Butt;
                match s.dash.as_ref().and_then(|d| crate::stroke_geometry::dash(path, d)) {
                    // A point has no length for a dash, so only the dots of the pattern draw there.
                    Some(d) => !d.path.elements().is_empty() || (dots && !d.dots.is_empty()),
                    // Without dashes that can be drawn, the line is solid.
                    None => has_length(path) || (dots && !path.elements().is_empty()),
                }
            }
            Self::Area => has_area(path) && crate::repeater::may_fill_area(path, rule),
        }
    }
}

/// Whether one of the contours of `path` leaves the point it starts at.
fn has_length(path: &BezPath) -> bool {
    let mut at = Point::ZERO;
    path.elements().iter().any(|el| match *el {
        PathEl::MoveTo(p) => {
            at = p;
            false
        }
        PathEl::LineTo(p) => p != at,
        PathEl::QuadTo(a, p) => a != at || p != at,
        PathEl::CurveTo(a, b, p) => a != at || b != at || p != at,
        PathEl::ClosePath => false,
    })
}

/// Whether one of the contours of `path` can enclose an area: whether its points do not all lie on one
/// line.
fn has_area(path: &BezPath) -> bool {
    let bends = |points: &[Point]| {
        let Some(&from) = points.first() else { return false };
        let far = |p: &&Point| from.distance_squared(**p);
        let Some(&to) = points.iter().max_by(|a, b| far(a).total_cmp(&far(b))) else { return false };
        let (line, len) = (to - from, from.distance(to));
        // Points this near to the line are off it by rounding, which grows with their distance from the origin.
        let near = 8.0 * f64::EPSILON * from.to_vec2().hypot().max(to.to_vec2().hypot());
        len > 0.0 && points.iter().any(|p| (line / len).cross(*p - from).abs() > near)
    };
    let mut points = vec![];
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                if bends(&points) {
                    return true;
                }
                points = vec![p];
            }
            PathEl::LineTo(p) => points.push(p),
            PathEl::QuadTo(a, p) => points.extend([a, p]),
            PathEl::CurveTo(a, b, p) => points.extend([a, b, p]),
            PathEl::ClosePath => {}
        }
    }
    bends(&points)
}

/// The most objects, path and mesh points and bytes of text the tiles of a pattern may hold where they are
/// copied or written one by one. VectorCraft's own limit.
pub const MAX_TILE_WORK: usize = 10_000_000;

/// The objects, anchor points, mesh points and bytes of text `n` holds (the readings of ruby included),
/// with the art of its opacity masks, the paths its objects keep (the frame or path of type, the spine
/// of a blend, the shape of an envelope) and its Intertwine areas.
pub fn art_size(n: &Node) -> usize {
    let text = match &n.kind {
        NodeKind::Text(t) => {
            let readings = t.ruby.iter().map(|r| r.text.len());
            t.runs.iter().map(|r| r.text.len()).chain(readings).fold(0, usize::saturating_add)
        }
        _ => 0,
    };
    let areas = crate::intertwine::tier_areas(n).map(|(_, area)| area.anchor_count()).fold(0, usize::saturating_add);
    let mask = n.extras().mask.as_deref().map_or(0, |m| art_size(&m.art));
    let own = [n.own_anchors(), text, areas, mask].into_iter().fold(1, usize::saturating_add);
    n.children().into_iter().flatten().map(|c| art_size(c)).fold(own, usize::saturating_add)
}

/// Transform pattern art `n` by `m` with `scaling`, as a pattern places its art: the opacity masks
/// in it move with it, unlinked ones included (the canvas draws a tile's art and masks together).
pub fn place_art(n: &mut Node, m: Affine, scaling: impl Into<crate::node::Scaling>) {
    place_art_with(n, m, scaling, &mut TransformedMasks::default());
}

/// [`place_art`] for one object of several that are placed: `masks` is for all of them, and those
/// that share an opacity mask and take the same transform go on sharing it.
pub fn place_art_with(n: &mut Node, m: Affine, scaling: impl Into<crate::node::Scaling>, masks: &mut TransformedMasks) {
    let scaling = scaling.into();
    n.transform_with(m, scaling, masks);
    place_unlinked_in(n, m, &scaling, MaskScope::default(), masks);
}

/// Transform the art of the unlinked opacity masks of `n` and its descendants by `m`, the masks
/// inside mask art included. The masks that [`Node::transform`] moves with `n` stay
/// ([`MaskScope::moves`]): whatever moves `n` moves them. `masks` is for all the objects that are
/// placed together, which go on sharing their masks.
pub fn place_unlinked_masks(n: &mut Node, m: Affine, scaling: impl Into<crate::node::Scaling>, masks: &mut TransformedMasks) {
    place_unlinked_in(n, m, &scaling.into(), MaskScope::default(), masks);
}

/// [`place_unlinked_masks`] for `n` in the scope `outer`.
fn place_unlinked_in(n: &mut Node, m: Affine, scaling: &Scaling, outer: MaskScope, masks: &mut TransformedMasks) {
    if masks.is_stopped() {
        return;
    }
    let scope = outer.at(n);
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        // Linked and unlinked masks with the same art go on sharing it: both are transformed first.
        if !scope.moves(mask) {
            masks.transform(&mut mask.art, m, scaling);
        }
        let scope = scope.mask_art();
        if masks.has_unlinked_masks(&mask.art, scope) {
            masks.change(&mut mask.art, MaskChange::Unlinked(scope), m, scaling, |art, masks| place_unlinked_in(art, m, scaling, scope, masks));
        }
    }
    for c in n.children_mut().into_iter().flatten() {
        place_unlinked_in(Arc::make_mut(c), m, scaling, scope, masks);
    }
}

/// Which opacity masks [`Node::transform`], an envelope, a geometry effect and Free Distort move
/// or bend with an object, for a walk from the object they apply to down through its children and
/// mask art. They take the linked masks and, in a graph, every mask of the copies of its marker and
/// column designs: a graph draws a design's art and masks together, so a copy's unlinked masks stay
/// unlinked and follow the graph. A copy outside a graph (the graph was ungrouped) and a copy
/// changed on its own leave their unlinked masks in place, as other objects do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct MaskScope {
    /// The objects around are in a graph.
    graph: bool,
    /// The objects around are in a graph's copy of a design, or in a pattern's tile.
    design: bool,
}

impl MaskScope {
    /// The scope of a graph's children.
    pub const GRAPH: Self = Self { graph: true, design: false };

    /// The scope of the art of a pattern's tile, which its placement moves with all its masks
    /// ([`place_art`]).
    pub const TILE: Self = Self { graph: false, design: true };

    /// The scope of `n`'s own mask and children, where `self` is the scope around `n`.
    pub fn at(self, n: &Node) -> Self {
        let e = n.extras();
        Self { graph: self.graph || e.graph.is_some(), design: self.design || (self.graph && e.graph_design_art) }
    }

    /// Whether the mask of an object in this scope moves with the object.
    pub fn moves(self, mask: &crate::OpacityMask) -> bool {
        mask.linked || self.design
    }

    /// The scope around the art of a mask in this scope.
    pub fn mask_art(self) -> Self {
        if self.design { self } else { Self::default() }
    }

    /// Transform `n`, taken from this scope, as a transform of the object the scope starts at
    /// moves it.
    pub fn transform(self, n: &mut Node, a: Affine, scaling: impl Into<crate::node::Scaling>) {
        let (scaling, mut masks) = (scaling.into(), TransformedMasks::default());
        n.transform_with(a, scaling, &mut masks);
        if self.design {
            place_unlinked_in(n, a, &scaling, Self::default(), &mut masks);
        } else if self.graph {
            place_design_masks(n, a, &scaling, &mut masks);
        }
    }
}

/// Transform the unlinked masks of the design copies in `n`, art of a graph that
/// [`Node::transform`] moved by `a` without the graph around it. A graph in `n` moved its own.
/// `masks` is that transform's.
pub(crate) fn place_design_masks(n: &mut Node, a: Affine, scaling: &Scaling, masks: &mut TransformedMasks) {
    if n.extras().graph_design_art {
        place_unlinked_in(n, a, scaling, MaskScope::default(), masks);
    } else if n.extras().graph.is_none() {
        for c in n.children_mut().into_iter().flatten() {
            place_design_masks(Arc::make_mut(c), a, scaling, masks);
        }
    }
}

/// Change the visible paints of a generated copy without adding a fill or stroke.
pub(crate) fn color_repeat_copy(node: &mut Node, color: &Paint) {
    color_repeat_copy_for_plate(node, color, color);
}

/// `nodes` with every visible paint in solid black, as the copies of a Repeater that samples colors
/// ([`RepeatSpec::samples_colors`]) have one color.
pub(crate) fn in_one_color(nodes: &[Arc<Node>]) -> Vec<Arc<Node>> {
    in_solid_colors(nodes, &[Color::BLACK])
}

/// `nodes` with every visible paint of the first one in the first solid color of `colors`, of the second one
/// in the second color, and so on, starting over after the last color.
pub fn in_solid_colors(nodes: &[Arc<Node>], colors: &[Color]) -> Vec<Arc<Node>> {
    let mut art = nodes.to_vec();
    for (n, color) in art.iter_mut().zip(colors.iter().cycle()) {
        color_repeat_copy(Arc::make_mut(n), &Paint::solid(*color));
    }
    art
}

/// [`color_repeat_copy`] with `plate` as the source paint that brushed strokes keep for print
/// plates: the sampled paint before a plate separated `color` from it.
pub(crate) fn color_repeat_copy_for_plate(node: &mut Node, color: &Paint, plate: &Paint) {
    if matches!(node.kind, NodeKind::SymbolInstance { .. }) {
        // Resolve paints lazily with the symbol, retaining the renderer's symbol work budget.
        let mut extras = node.extras_mut();
        extras.repeater_color = Some(Box::new(color.clone()));
        extras.plate_repeater_color = (plate != color).then(|| Box::new(plate.clone()));
        return;
    }
    let colorize = |paint: &mut Paint, inks: &mut crate::PaintSources| {
        if !paint.is_none() {
            *paint = color.clone();
            *inks = None;
        }
    };
    let colorize_items = |items: &mut [AppearanceItem]| {
        for item in items {
            match item {
                AppearanceItem::Fill(fill) => {
                    colorize(&mut fill.paint, &mut fill.source_inks);
                    fill.mesh_inks = None;
                }
                AppearanceItem::Stroke(stroke) => {
                    if stroke.visible
                        && !stroke.paint.is_none()
                        && let Some(source) = stroke.plate_source.as_deref_mut()
                    {
                        *source = plate.clone();
                    }
                    colorize(&mut stroke.paint, &mut stroke.source_inks);
                }
            }
        }
    };
    if !node.appearance.items.is_empty() {
        colorize_items(&mut node.appearance.items);
    }
    if let NodeKind::Text(text) = &mut node.kind {
        if let Some(path) = &mut text.type_path_paint {
            colorize_items(&mut path.items);
        }
        for style in text.runs.iter_mut().map(|run| &mut run.style) {
            color_repeat_run_sources(style, plate);
            colorize(&mut style.fill, &mut style.fill_source_inks);
            colorize(&mut style.stroke, &mut style.stroke_source_inks);
        }
    }
    if let NodeKind::Mesh(mesh) = &mut node.kind {
        for point in &mut mesh.points {
            point.set_paint(color);
        }
    }
    if let NodeKind::Repeat(spec) = &mut node.kind {
        let len = spec.repeated().len();
        for child in &mut spec.source[..len] {
            color_repeat_copy_for_plate(Arc::make_mut(child), color, plate);
        }
    } else if let Some(children) = node.children_mut() {
        for child in children {
            color_repeat_copy_for_plate(Arc::make_mut(child), color, plate);
        }
    }
}

/// Replace retained run paints for the channels that the repeat copy paints.
fn color_repeat_run_sources(style: &mut crate::CharStyle, plate: &Paint) {
    for (paint, source) in [(&style.fill, &mut style.fill_plate_source), (&style.stroke, &mut style.stroke_plate_source)] {
        if !paint.is_none()
            && let Some(source) = source.as_deref_mut()
        {
            *source = plate.clone();
        }
    }
}

fn zero_ids(n: &mut Node) {
    n.resolve_blend_matches();
    n.id = NodeId(0);
    if let Some(ch) = n.children_mut() {
        for c in ch.iter_mut() {
            zero_ids(Arc::make_mut(c));
        }
    }
    if let Some(mask) = n.extras_if_any().and_then(|extras| extras.mask.as_mut()) {
        zero_ids(Arc::make_mut(&mut mask.art));
    }
}

/// Pattern editing mode state (lives in the document so undo and the renderer see it).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatternEdit {
    /// Pattern being edited.
    pub pattern: String,
    /// The temporary layer holding the tile art while editing.
    pub layer: NodeId,
    /// The definition before editing (restored by Cancel); `None` when Make created it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<PatternDef>,
}

/// Name of the temporary pattern-editing layer.
pub const PATTERN_EDIT_LAYER: &str = "Pattern Editing Mode";

/// A pattern paint (identity placement).
pub fn pattern_paint(name: &str) -> Paint {
    Paint::Pattern { pattern: name.to_string(), xf: Affine::IDENTITY }
}

/// Add pattern `def` and its swatch.
pub fn add_pattern(d: &mut Document, def: PatternDef) {
    d.swatches.push(vectorcraft_color::Swatch { name: def.name.clone(), paint: pattern_paint(&def.name), global: false, spot: false });
    d.patterns.push(def);
}

/// Does `n` (not its children) paint any fill/stroke with pattern `name` (any pattern for `None`)?
/// Type counts with the fills and strokes of its characters and of its type path.
pub fn uses_pattern(n: &Node, name: Option<&str>) -> bool {
    items_use_pattern(n, name) || characters_use_pattern(n, name)
}

/// Whether `n` has a fill or stroke of pattern `name` (any pattern for `None`), those of type's type
/// path included and those of its characters left out.
fn items_use_pattern(n: &Node, name: Option<&str>) -> bool {
    let type_path = match &n.kind {
        NodeKind::Text(t) => t.type_path_paint.as_deref().map_or(&[][..], |a| a.items.as_slice()),
        _ => &[],
    };
    n.appearance.items.iter().chain(type_path).any(|it| {
        let p = match it {
            AppearanceItem::Fill(f) => &f.paint,
            AppearanceItem::Stroke(s) => &s.paint,
        };
        paints_with(p, name)
    })
}

/// Whether `p` is pattern `name` (any pattern for `None`).
fn paints_with(p: &Paint, name: Option<&str>) -> bool {
    matches!(p, Paint::Pattern { pattern, .. } if name.is_none_or(|nm| nm == pattern))
}

/// Whether the characters of type `n` have a fill or stroke of pattern `name` (any pattern for
/// `None`). False for every other object.
pub fn characters_use_pattern(n: &Node, name: Option<&str>) -> bool {
    matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| paints_with(&r.style.fill, name) || paints_with(&r.style.stroke, name)))
}

/// Whether [`transform_patterns_only`] or [`transform_character_patterns`] has something to change in
/// `n`: a pattern paint, or generated art, which keeps the transform for the art it draws next. Its
/// descendants and the art of the opacity masks that move with them ([`MaskScope`]) count too. The
/// characters of type flattened to a line or a point do not: their tiles have no place to move to.
pub fn keeps_pattern_transform(n: &Node) -> bool {
    fn keeps(n: &Node, outer: MaskScope) -> bool {
        let scope = outer.at(n);
        let e = n.extras();
        items_use_pattern(n, None)
            || (characters_use_pattern(n, None) && matches!(&n.kind, NodeKind::Text(t) if t.xf.inverse().is_finite()))
            || e.generated.is_some()
            || e.mask.as_deref().is_some_and(|m| scope.moves(m) && keeps(&m.art, scope.mask_art()))
            || n.children().into_iter().flatten().any(|c| keeps(c, scope))
    }
    keeps(n, MaskScope::default())
}

/// Whether the node, its descendants or the art of the opacity masks that move with them
/// ([`MaskScope`]) uses a pattern fill or stroke that follows a transform of the node.
pub fn uses_pattern_with_linked_masks(n: &Node) -> bool {
    fn uses(n: &Node, outer: MaskScope) -> bool {
        let scope = outer.at(n);
        uses_pattern(n, None)
            || n.extras().mask.as_deref().is_some_and(|m| scope.moves(m) && uses(&m.art, scope.mask_art()))
            || n.children().into_iter().flatten().any(|c| uses(c, scope))
    }
    uses(n, MaskScope::default())
}

/// The number of objects at and under `n`, and in the art of the opacity masks that move with them
/// ([`MaskScope`]), with a pattern fill or stroke: those whose tiles [`transform_patterns_only`] and
/// [`transform_character_patterns`] move.
pub fn count_patterned_with_linked_masks(n: &Node) -> usize {
    fn count(n: &Node, outer: MaskScope) -> usize {
        let scope = outer.at(n);
        usize::from(uses_pattern(n, None))
            + n.extras().mask.as_deref().filter(|m| scope.moves(m)).map_or(0, |m| count(&m.art, scope.mask_art()))
            + n.children().into_iter().flatten().map(|c| count(c, scope)).sum::<usize>()
    }
    count(n, MaskScope::default())
}

/// Transform Patterns without Transform Objects: `m` moves the pattern tiles of `n` and of
/// everything inside it, the art of the opacity masks that move with it ([`MaskScope`]) included,
/// and the art stays where it is. A generated art object keeps the move, so its art drawn again has
/// its tiles moved too. The tiles on the characters of type stay on them:
/// [`transform_character_patterns`] moves those.
pub fn transform_patterns_only(n: &mut Node, m: Affine) {
    transform_patterns_only_with(n, m, &mut TransformedMasks::default());
}

/// [`transform_patterns_only`] for one object of an edit that changes several: `masks` is for all of
/// them, and those that share an opacity mask and take the same transform go on sharing it.
pub fn transform_patterns_only_with(n: &mut Node, m: Affine, masks: &mut TransformedMasks) {
    fn transform(n: &mut Node, m: Affine, outer: MaskScope, masks: &mut TransformedMasks) {
        let scope = outer.at(n);
        transform_pattern_paints(n, m);
        if let Some(g) = n.extras_if_any().and_then(|e| e.generated.as_deref_mut()) {
            g.pattern_transform = m * g.pattern_transform;
        }
        for c in n.children_mut().into_iter().flatten() {
            transform(Arc::make_mut(c), m, scope, masks);
        }
        if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut())
            && scope.moves(mask)
        {
            let scope = scope.mask_art();
            masks.change(&mut mask.art, MaskChange::Tiles(scope), m, &Scaling::default(), |art, masks| transform(art, m, scope, masks));
        }
    }
    transform(n, m, MaskScope::default(), masks);
}

/// Apply `m` to the pattern placement of every pattern paint of `n` (Transform Patterns), those of
/// type's type path included. The pattern paints of type's characters are placed in the type's own
/// space, so they follow its transform and are left out ([`transform_character_patterns`]).
pub fn transform_pattern_paints(n: &mut Node, m: Affine) {
    // Without pattern paints there is nothing to change: don't copy the shared appearance.
    let patterned = |it: &AppearanceItem| {
        matches!(it, AppearanceItem::Fill(f) if matches!(f.paint, Paint::Pattern { .. }))
            || matches!(it, AppearanceItem::Stroke(s) if matches!(s.paint, Paint::Pattern { .. })
                || matches!(s.plate_source.as_deref(), Some(Paint::Pattern { .. })))
    };
    if n.appearance.items.iter().any(patterned) {
        move_pattern_tiles(n.appearance.items.iter_mut(), m);
    }
    if let NodeKind::Text(t) = &mut n.kind
        && let Some(ap) = t.type_path_paint.as_deref_mut()
    {
        move_pattern_tiles(ap.items.iter_mut(), m);
    }
}

/// The pattern placement `xf` moved by `m`: `m * xf`. A placement that flattens its tile to a line or
/// a point paints nothing, and still does once moved: where rounding would make a thin sliver of it,
/// which paints, it becomes a point at its origin.
pub fn moved_placement(m: Affine, xf: Affine) -> Affine {
    let moved = m * xf;
    let sliver = xf.is_finite() && xf.determinant() == 0.0 && moved.is_finite() && moved.determinant() != 0.0;
    if sliver { Affine::scale(0.0).then_translate(moved.translation()) } else { moved }
}

/// Apply `m`, a transform of the space `n` is stored in, to the pattern placement of every pattern
/// paint of the characters of type `n`, which stay where they are. A placement is in the type's own
/// space, so it takes `m` through the type's transform; type flattened to a line or a point has no
/// inverse for that, and its placements stay as they are. Other objects have nothing to change.
pub fn transform_character_patterns(n: &mut Node, m: Affine) {
    if !characters_use_pattern(n, None) {
        return;
    }
    let NodeKind::Text(t) = &mut n.kind else { return };
    let to_type = t.xf.inverse();
    if !to_type.is_finite() {
        return;
    }
    let in_type = to_type * m * t.xf;
    for style in t.runs.iter_mut().map(|r| &mut r.style) {
        let sources = [style.fill_plate_source.as_deref_mut(), style.stroke_plate_source.as_deref_mut()].into_iter().flatten();
        for p in [&mut style.fill, &mut style.stroke].into_iter().chain(sources) {
            if let Paint::Pattern { xf, .. } = p {
                *xf = moved_placement(in_type, *xf);
            }
        }
    }
}

/// Apply `m` to the pattern placement of each pattern paint of `items`, a stroke's plate source
/// included.
pub fn move_pattern_tiles<'a>(items: impl Iterator<Item = &'a mut AppearanceItem>, m: Affine) {
    let transform = |p: &mut Paint| {
        if let Paint::Pattern { xf, .. } = p {
            *xf = moved_placement(m, *xf);
        }
    };
    for it in items {
        match it {
            AppearanceItem::Fill(f) => transform(&mut f.paint),
            AppearanceItem::Stroke(s) => {
                transform(&mut s.paint);
                s.plate_source.as_deref_mut().into_iter().for_each(transform);
            }
        }
    }
}

/// Whether every pattern placement `n` itself stores is finite: those of its paints, of the paints
/// kept for its print plates, of the paints a graph or a symbol instance keeps, and the one its
/// generated art is drawn again with.
fn placements_finite(n: &Node) -> bool {
    let finite = |p: &Paint| !matches!(p, Paint::Pattern { xf, .. } if !xf.is_finite());
    let rows_finite = n.appearance.items.iter().all(|it| match it {
        AppearanceItem::Fill(f) => finite(&f.paint) && f.plate_source.as_deref().is_none_or(finite),
        AppearanceItem::Stroke(s) => finite(&s.paint) && s.plate_source.as_deref().is_none_or(finite),
    });
    // Most objects keep paints only in the rows of their appearance.
    if !rows_finite || (n.extras.0.is_none() && !matches!(n.kind, NodeKind::Text(_))) {
        return rows_finite;
    }
    let (runs, type_path) = match &n.kind {
        NodeKind::Text(t) => (t.runs.as_slice(), t.type_path_paint.as_deref().map_or(&[][..], |a| a.items.as_slice())),
        _ => (&[][..], &[][..]),
    };
    let plates = type_path.iter().filter_map(|it| match it {
        AppearanceItem::Fill(f) => f.plate_source.as_deref(),
        AppearanceItem::Stroke(s) => s.plate_source.as_deref(),
    });
    let characters = runs.iter().flat_map(|r| [r.style.fill_plate_source.as_deref(), r.style.stroke_plate_source.as_deref()]).flatten();
    let kept = swatches::graph_paints(n).chain(swatches::override_paints(n));
    swatches::node_paints(n).chain(plates).chain(characters).chain(kept).all(finite)
        && n.extras().generated.as_deref().is_none_or(|g| g.pattern_transform.is_finite())
}

/// The lists of objects `d` holds: its layers, and the art of its symbols, graph designs and
/// patterns, each kind apart.
fn art_lists(d: &Document) -> [Vec<&[Arc<Node>]>; 4] {
    [
        vec![&d.layers[..]],
        d.symbols.iter().map(|s| std::slice::from_ref(&s.art)).collect(),
        d.graph_designs.iter().map(|g| std::slice::from_ref(&g.art)).collect(),
        d.patterns.iter().map(|p| &p.art[..]).collect(),
    ]
}

impl Document {
    /// Whether an object of `self`, `before` after an edit, stores a pattern placement that is not
    /// finite, unless that object stored one in `before`. JSON has no such number, so a native file
    /// saved with one doesn't open. Looks only at what the edit changed; run it on a document that
    /// isn't [`too_deep`](Self::too_deep), since it recurses.
    pub fn breaks_pattern_placement(&self, before: &Document) -> bool {
        fn find(before: &[Arc<Node>], after: &[Arc<Node>], broken: &mut Vec<NodeId>) {
            for (_, n, was) in crate::changed_nodes(before, after) {
                if !placements_finite(n) {
                    broken.push(n.id);
                }
                if let Some(children) = n.children() {
                    find(was.and_then(|w| w.children()).map_or(&[][..], Vec::as_slice), children, broken);
                }
                if let Some(mask) = n.extras().mask.as_deref() {
                    let was = was.and_then(|w| w.extras().mask.as_deref()).map_or(&[][..], |m| std::slice::from_ref(&m.art));
                    find(was, std::slice::from_ref(&mask.art), broken);
                }
            }
        }
        let mut broken = vec![];
        let was = art_lists(before);
        for (was, now) in was.iter().zip(art_lists(self)) {
            for (i, now) in now.into_iter().enumerate() {
                find(was.get(i).copied().unwrap_or_default(), now, &mut broken);
            }
        }
        if broken.is_empty() {
            return false;
        }
        let mut already = HashSet::new();
        for n in was.iter().flatten().copied().flatten() {
            swatches::walk_with_masks(n, &mut |n| {
                if !placements_finite(n) {
                    already.insert(n.id);
                }
            });
        }
        broken.iter().any(|id| !already.contains(id))
    }
}

// =====================================================================================
// Repeat
// =====================================================================================

/// The arrangement of a Repeat object.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum RepeatKind {
    /// Copies rotated around `center`; the source's centre is kept `radius` from it.
    #[serde(rename_all = "camelCase")]
    Radial {
        instances: u32,
        radius: f64,
        center: Point,
        #[serde(default)]
        reverse_overlap: bool,
        #[serde(default)]
        start_angle: f64,
        #[serde(default = "full_turn")]
        end_angle: f64,
    },
    /// Copies on a grid (tile = source bounds + spacing), optionally brick/hex offset and with
    /// alternate rows/columns flipped.
    #[serde(rename_all = "camelCase")]
    Grid {
        h_spacing: f64,
        v_spacing: f64,
        #[serde(default = "three")]
        rows: u32,
        #[serde(default = "three")]
        cols: u32,
        #[serde(default)]
        grid_type: TileType,
        /// Flip alternate rows vertically.
        #[serde(default)]
        flip_rows: bool,
        /// Flip alternate columns horizontally.
        #[serde(default)]
        flip_cols: bool,
    },
    /// The source plus its reflection across the axis through `center` at `angle` degrees
    /// (90 = vertical axis).
    Mirror { angle: f64, center: Point },
    /// Copies of the source shapes on a grid that fills the last source node, the boundary
    /// ([`crate::repeater`]). Box the options so they do not enlarge every document node.
    Repeater(Box<RepeaterGrid>),
}

/// The same fields read through the streaming tagged-map reader. This lets the backdrop
/// sample enforce its pixel limit before an oversized sequence has been buffered.
#[derive(Deserialize)]
#[serde(remote = "RepeatKind", rename_all = "camelCase")]
enum RepeatKindDef {
    #[serde(rename_all = "camelCase")]
    Radial {
        instances: u32,
        radius: f64,
        center: Point,
        #[serde(default)]
        reverse_overlap: bool,
        #[serde(default)]
        start_angle: f64,
        #[serde(default = "full_turn")]
        end_angle: f64,
    },
    #[serde(rename_all = "camelCase")]
    Grid {
        h_spacing: f64,
        v_spacing: f64,
        #[serde(default = "three")]
        rows: u32,
        #[serde(default = "three")]
        cols: u32,
        #[serde(default)]
        grid_type: TileType,
        #[serde(default)]
        flip_rows: bool,
        #[serde(default)]
        flip_cols: bool,
    },
    Mirror {
        angle: f64,
        center: Point,
    },
    Repeater(Box<RepeaterGrid>),
}

impl crate::node::TaggedKind for RepeatKind {
    fn read_kind<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        RepeatKindDef::deserialize(d)
    }
}

impl<'de> Deserialize<'de> for RepeatKind {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        crate::node::deserialize_tagged_kind(d)
    }
}

impl RepeatKind {
    pub fn label(&self) -> &'static str {
        match self {
            RepeatKind::Radial { .. } => "Radial Repeat",
            RepeatKind::Grid { .. } => "Grid Repeat",
            RepeatKind::Mirror { .. } => "Mirror Repeat",
            RepeatKind::Repeater(_) => "Repeater",
        }
    }
    /// How many instances [`repeat_transforms`] makes (with its clamps). A Repeater's count
    /// depends on its boundary: [`RepeatSpec::transforms`] lays it out.
    pub(crate) fn count(&self) -> usize {
        match self {
            RepeatKind::Radial { instances, .. } => (*instances).clamp(1, 1000) as usize,
            RepeatKind::Grid { rows, cols, .. } => (*rows).clamp(1, 500) as usize * (*cols).clamp(1, 500) as usize,
            RepeatKind::Mirror { .. } => 2,
            RepeatKind::Repeater(_) => crate::repeater::MAX_REPEATER_CELLS,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RepeatSpec {
    pub kind: RepeatKind,
    pub source: Vec<Arc<Node>>,
}

/// Repeater boundary `boundary` as the path `path` filled by `rule`. A path or compound path keeps all its
/// attributes. Type, an image or other art keeps those that every object has, its opacity mask and its
/// attributes note, and loses the ones that belong to its kind, such as an image's distortion.
fn as_area(boundary: &Node, path: craft_geom::PathData, rule: FillRule) -> Node {
    let mut area = boundary.clone();
    area.kind = NodeKind::Path { path, rule, live: None, clipping: false, guide: false };
    if !matches!(boundary.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        let extras = boundary.extras();
        let (mask, attrs) = (extras.mask.clone(), extras.attrs.clone());
        *area.extras_mut() = crate::node::NodeExtras { mask, attrs, ..Default::default() };
    }
    area
}

/// What the clipping path of a clipped Repeater with `boundary` costs. A compound boundary clips as one
/// path with its own opacity mask, without the masks of its members.
fn clip_cost(count: &NestedCount, boundary: &Arc<Node>) -> Cost {
    if !matches!(boundary.kind, NodeKind::Compound { .. }) {
        return count.nodes(std::slice::from_ref(boundary));
    }
    let mut path = Cost { instances: 0, copies: 1 };
    boundary.walk(&mut |member| path.copies = path.copies.saturating_add(member.path_data().map_or(0, |p| p.anchor_count())));
    match boundary.extras().mask.as_ref().filter(|mask| !mask.disabled) {
        Some(mask) => path.plus(count.nodes(std::slice::from_ref(&mask.art))),
        None => path,
    }
}

/// Most instances a Repeat makes in all, those of the Repeats nested in its source included: as
/// many as one 500 × 500 grid, the budget [`PatternDef::offsets_covering`] also keeps.
const MAX_REPEAT_INSTANCES: usize = 250_000;

/// Most nodes and anchors a Repeat copies in all, those of the Repeats nested in its source and
/// of the opacity masks in it included: each instance copies the whole source, so a large source
/// keeps fewer instances than [`MAX_REPEAT_INSTANCES`] allows (a 500 × 500 grid of a shape of up
/// to 39 anchors keeps them all).
const MAX_REPEAT_COPIES: usize = 10_000_000;

/// The most work that measuring one Repeat copy by copy takes ([`RepeatSpec::drawn_bounds_in`]),
/// that of the Repeats nested in it included: copies laid out, and nodes and anchors copied, those
/// of the symbols in the copies too.
const MAX_DRAWN_COPIES_WORK: u64 = 100_000;

/// What the Repeats in some art make in all ([`NestedCount::nodes`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Cost {
    /// Instances the Repeats make (0 when there are none).
    instances: usize,
    /// Nodes and path anchors drawn, each Repeat's source counted once per instance it keeps.
    copies: usize,
}

impl Cost {
    fn plus(self, o: Cost) -> Cost {
        Cost { instances: self.instances.saturating_add(o.instances), copies: self.copies.saturating_add(o.copies) }
    }
}

/// Counts the instances Repeats make, and the nodes they copy, in all, following symbol instances into their symbol's art
/// in `doc`: each symbol's art is counted once, and a missing symbol, or an instance of a symbol
/// inside its own art, counts as none.
///
/// Limitation: symbols that show each other (A's art holds an instance of B and B's holds one of
/// A) are counted along the first path that reaches them. While A is counted, the instance of A
/// in B's art counts as none, and B keeps that count; had B been counted first, A's count would
/// include B's Repeats and B's would not. So within one count, what such symbols add can depend on
/// which of them came first. A symbol whose art reaches no such loop always counts the same.
struct NestedCount<'a> {
    doc: Option<&'a Document>,
    /// The counts made so far, by symbol name (`None` while that symbol's art is being counted).
    symbols: RefCell<HashMap<String, Option<usize>>>,
    /// Costs already measured in this immutable budget walk, by borrowed specification address.
    repeat_costs: RefCell<HashMap<usize, Cost>>,
    /// Source layout keeps legacy symbol boxes except when fitting named Template artwork.
    geometry_counts: Option<Box<NestedCount<'a>>>,
    template_symbols: Option<&'a SymbolBoxes<'a>>,
    /// The boxes whose work measuring art with `template_symbols` takes ([`Self::art_bounds`]).
    /// `None` when `template_symbols` spend their own.
    work_from: Option<&'a SymbolBoxes<'a>>,
    /// Scalar layout measurements shared by bounds, frame measurement, and budget walks.
    /// Keyed by specification address and whether the copies are measured by their symbols' art.
    layouts: RefCell<HashMap<(usize, bool), Arc<RepeatLayout>>>,
    /// Bounds of live art evaluated after moving it into a Warp's axes.
    warp_bounds: RefCell<HashMap<WarpBoundsKey, Option<Rect>>>,
    /// [`turned_grid_excess`] of single nodes, by node address and placing bound.
    turned_excess: RefCell<HashMap<TurnedExcessKey, (f64, f64)>>,
    /// [`RepeatSpec::drawn_bounds_in`], by specification address and frame.
    drawn_bounds: RefCell<HashMap<WarpBoundsKey, Option<Rect>>>,
    /// Whether this walk measures the copies of one Repeat within [`MAX_DRAWN_COPIES_WORK`].
    follows_copies: bool,
    /// Whether a layout whose work is refused makes no placements because the walk discards its
    /// result. Other walks still place a Grid, Radial or Mirror to estimate bounds.
    stops_when_refused: bool,
    charge_layout: Option<&'a dyn Fn(u64) -> Option<()>>,
}

type TurnedExcessKey = (usize, [u64; 4], [bool; 3]);

/// A node or specification address and the coefficients of the transform it is measured in.
type WarpBoundsKey = (usize, [u64; 6]);

impl<'a> NestedCount<'a> {
    fn new(doc: Option<&'a Document>) -> Self {
        Self::with_charge(doc, None)
    }

    fn with_charge(doc: Option<&'a Document>, charge_layout: Option<&'a dyn Fn(u64) -> Option<()>>) -> Self {
        let geometry_counts = doc.map(|_| Box::new(Self::with_charge(None, charge_layout)));
        Self {
            doc,
            symbols: RefCell::default(),
            repeat_costs: RefCell::default(),
            geometry_counts,
            template_symbols: None,
            work_from: None,
            layouts: RefCell::default(),
            warp_bounds: RefCell::default(),
            turned_excess: RefCell::default(),
            drawn_bounds: RefCell::default(),
            follows_copies: false,
            stops_when_refused: false,
            charge_layout,
        }
    }

    /// This walk, which makes no placements for a layout whose work is refused.
    fn stopping_when_refused(mut self) -> Self {
        self.stops_when_refused = true;
        if let Some(geometry) = &mut self.geometry_counts {
            geometry.stops_when_refused = true;
        }
        self
    }

    /// A walk that measures the copies of one Repeat, charged to `charge`. It shares the symbol art
    /// and no measurements, so the work it takes does not depend on what was measured before.
    fn for_copies<'b>(&self, charge: Option<&'b dyn Fn(u64) -> Option<()>>) -> NestedCount<'b>
    where
        'a: 'b,
    {
        let &NestedCount { template_symbols, work_from, .. } = self.geometry();
        let count = NestedCount::with_charge(None, charge).with_template_symbols(template_symbols).taking_work_from(work_from);
        NestedCount { follows_copies: true, ..count }
    }

    fn with_template_symbols(mut self, symbols: Option<&'a SymbolBoxes<'a>>) -> Self {
        if let Some(geometry) = &mut self.geometry_counts {
            geometry.template_symbols = symbols;
        } else {
            self.template_symbols = symbols;
        }
        self
    }

    /// This walk, whose layouts measure the art of symbols with the work `symbols` have left
    /// ([`Self::art_bounds`]). `symbols` are not the boxes of [`Self::with_template_symbols`].
    fn taking_work_from(mut self, symbols: Option<&'a SymbolBoxes<'a>>) -> Self {
        if let Some(geometry) = &mut self.geometry_counts {
            geometry.work_from = symbols;
        } else {
            self.work_from = symbols;
        }
        self
    }

    /// The box of `node`, with symbol instances measured by their art. Placing the art of a turned
    /// instance takes work from the boxes of [`Self::taking_work_from`], and `interrupted` is set when
    /// they run out of it, since the box is then an estimate.
    fn art_bounds(&self, node: &Node, interrupted: &Cell<bool>) -> Option<Rect> {
        let Some((layout, symbols)) = self.template_symbols.zip(self.work_from) else {
            return node.geometric(self.template_symbols);
        };
        let (bounds, reads) = symbols.reading(|| symbols.charging_layout(layout, || node.geometric(Some(layout))));
        if reads == Reads::SharedWork && symbols.geometric_work_limit_hit() {
            interrupted.set(true);
        }
        bounds
    }

    /// The name that matches Template source `node` to an area.
    fn template_name<'n>(&'n self, node: &'n Node) -> Option<&'n str> {
        template_name_in(node, self.template_symbols.map(SymbolBoxes::document).or(self.doc))
    }

    fn charge(&self, work: u64) -> Option<()> {
        self.charge_layout.map_or(Some(()), |charge| charge(work))
    }

    fn geometry(&self) -> &Self {
        self.geometry_counts.as_deref().unwrap_or(self)
    }

    /// Charges copying and measuring `node` in `copies` copies, with the art of its symbols, which
    /// every copy that is not placed upright measures again. Repeats that this walk lays out are
    /// charged there. The others (`outside`) are charged the art of every copy they lay out: those in
    /// an Envelope, a symbol, a clipping path of overlapping members or live art that clips only in
    /// part, and those among sources that a Repeater without a hex grid places one at a time. None when
    /// the work ran out, or when one of the others is a hex grid of Repeats, which sets a limit of its
    /// own. `depth` stops symbols that hold themselves.
    fn charge_placed_art(&self, node: &Node, outside: bool, mut copies: u64, depth: usize) -> Option<()> {
        if depth > crate::depth::MAX_DRAWN_DEPTH {
            return None;
        }
        self.charge(crate::symbols::own_copy_work(node).saturating_mul(copies))?;
        let outside = match &node.kind {
            NodeKind::SymbolInstance { symbol, .. } => {
                let art = self.template_symbols.and_then(|symbols| symbols.symbol_art(symbol));
                return art.map_or(Some(()), |art| self.charge_placed_art(art, true, copies, depth + 1));
            }
            NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
                let clip = crate::split_clipping_path(children).map(|(clip, _)| clip);
                let overlap = clip.is_some_and(|clip| clip.holds_clip_overlap());
                if !outside && !overlap {
                    // The shapes these clip by are evaluated, on top of the copy charged below.
                    let mut in_part = clip.into_iter().flat_map(|clip| clip.clip_objects()).filter(|c| c.clips_in_part());
                    in_part.try_for_each(|c| self.charge_placed_art(c, true, copies, depth + 1))?;
                }
                // The overlap is measured outside this walk, and the art that it clips is only copied.
                return children.iter().try_for_each(|child| {
                    let measured = overlap && clip.is_some_and(|clip| Arc::ptr_eq(clip, child));
                    self.charge_placed_art(child, outside || measured, copies, depth + 1)
                });
            }
            NodeKind::Repeat(r) if outside => {
                if r.fits_symbol_art() && r.repeated().iter().any(|n| holds_repeat(n)) {
                    return None;
                }
                let laid_out = match &r.kind {
                    // The count of a Repeater is the most it can draw.
                    RepeatKind::Repeater(_) => {
                        let layout = r.measured_layout(self);
                        if layout.interrupted {
                            return None;
                        }
                        layout.placement_count
                    }
                    kind => kind.count(),
                };
                copies = copies.saturating_mul(laid_out as u64);
                self.charge(copies)?;
                true
            }
            NodeKind::Repeat(r) => r.individual_grid().is_some() && !r.fits_symbol_art(),
            NodeKind::Envelope { .. } => true,
            _ => outside,
        };
        node.children().into_iter().flatten().try_for_each(|child| self.charge_placed_art(child, outside, copies, depth + 1))
    }

    fn warp_bounds(&self, n: &Node, to: Affine) -> Option<Rect> {
        let key = (n as *const Node as usize, to.as_coeffs().map(f64::to_bits));
        if let Some(bounds) = self.warp_bounds.borrow().get(&key).copied() {
            return bounds;
        }
        let mut moved = n.clone();
        moved.transform(to, true);
        let bounds = moved.geometric_bounds();
        self.warp_bounds.borrow_mut().insert(key, bounds);
        bounds
    }

    /// Instances the Repeats in the art of symbol `name` make in all.
    fn symbol(&self, name: &str) -> usize {
        if let Some(known) = self.symbols.borrow().get(name) {
            return known.unwrap_or(0);
        }
        let Some(sym) = self.doc.and_then(|d| d.symbols.iter().find(|s| s.name == name)) else { return 0 };
        self.symbols.borrow_mut().insert(name.to_owned(), None);
        let n = self.nodes(std::slice::from_ref(&sym.art)).instances;
        self.symbols.borrow_mut().insert(name.to_owned(), Some(n));
        n
    }

    /// What the Repeats in `nodes` make in all, in the art of their enabled opacity masks too
    /// (drawn again with each copy of the object they mask).
    fn nodes(&self, nodes: &[Arc<Node>]) -> Cost {
        let mut sum = Cost::default();
        for n in nodes {
            let own = match (&n.kind, n.children()) {
                (NodeKind::Repeat(r), _) => r.in_all(self),
                (NodeKind::SymbolInstance { symbol, .. }, _) => Cost { instances: self.symbol(symbol), copies: 1 },
                (NodeKind::Path { path, .. }, _) => Cost { instances: 0, copies: path.anchor_count().saturating_add(1) },
                // A ruler guide draws nothing, so a repeat makes no copies of it.
                (NodeKind::RulerGuide { .. }, _) => Cost::default(),
                (_, Some(c)) => self.nodes(c).plus(Cost { instances: 0, copies: 1 }),
                _ => Cost { instances: 0, copies: 1 },
            };
            sum = sum.plus(own);
            if let Some(m) = n.extras().mask.as_ref().filter(|m| !m.disabled) {
                sum = sum.plus(self.nodes(std::slice::from_ref(&m.art)));
            }
        }
        sum
    }
}

/// How many instances each Repeat in `n` draws without symbols ([`RepeatSpec::instances`]), in the
/// order of [`Node::walk`]. The Repeats in the opacity masks of a source count toward its limit.
pub(crate) fn kept_instances(n: &Node) -> Vec<usize> {
    let count = NestedCount::new(None);
    let mut kept = vec![];
    n.walk(&mut |c| {
        if let NodeKind::Repeat(r) = &c.kind {
            kept.push(r.kept(&count, count.nodes(r.repeated())).min(r.count_from(&count)));
        }
    });
    kept
}

/// A bound on the linear parts of the transforms that place some art.
#[derive(Clone, Copy)]
struct Placing {
    /// The largest magnitudes of the coefficients `a`, `b`, `c` and `d` ([`Affine::as_coeffs`]).
    most: [f64; 4],
    /// Whether every placement is a uniform scale that keeps the direction of the x axis.
    keeps_x: bool,
    /// Whether every placement is a uniform scale that keeps the direction of the y axis.
    keeps_y: bool,
    /// Whether every placement scales the art evenly, in whatever direction it turns or flips it.
    even: bool,
}

impl Placing {
    fn of(m: Affine) -> Self {
        let [a, b, c, d, _, _] = m.as_coeffs();
        let uniform = b == 0.0 && c == 0.0 && a.abs() == d.abs();
        // Both columns have one length and stand square to each other, up to rounding.
        let rounding = 1e-12 * (a * a + b * b + c * c + d * d);
        let even = uniform || ((a * a + b * b - c * c - d * d).abs() <= rounding && (a * c + b * d).abs() <= rounding);
        Self { most: [a.abs(), b.abs(), c.abs(), d.abs()], keeps_x: uniform && a > 0.0, keeps_y: uniform && d > 0.0, even }
    }

    /// A bound on the placements of both.
    fn or(self, o: Self) -> Self {
        Self {
            most: std::array::from_fn(|i| self.most[i].max(o.most[i])),
            keeps_x: self.keeps_x && o.keeps_x,
            keeps_y: self.keeps_y && o.keeps_y,
            even: self.even && o.even,
        }
    }

    /// These placements, some of them followed by a flip across (`x`) or down (`y`).
    fn flipped(self, x: bool, y: bool) -> Self {
        Self { keeps_x: self.keeps_x && !x, keeps_y: self.keeps_y && !y, ..self }
    }

    /// These placements, some of them followed by the reflection of a Mirror Repeat at `angle`
    /// degrees, whose axis turns with the placement ([`RepeatSpec::transform`]).
    fn reflected(self, angle: f64) -> Self {
        if self.keeps_axis(angle) { self.flipped(true, true) } else { self.turned(1.0) }
    }

    /// Whether every placement keeps an upright or level axis at `angle` degrees upright or level.
    fn keeps_axis(&self, angle: f64) -> bool {
        let [a, b, c, d] = self.most;
        angle.rem_euclid(90.0) == 0.0 && ((b == 0.0 && c == 0.0) || (a == 0.0 && d == 0.0))
    }

    /// The placements of art that `xf` places before these do.
    fn after(self, xf: Affine) -> Self {
        let [a, b, c, d] = self.most;
        let first = Self::of(xf);
        let [e, f, g, h] = first.most;
        Self {
            most: [a * e + c * f, b * e + d * f, a * g + c * h, b * g + d * h],
            keeps_x: self.keeps_x && first.keeps_x,
            keeps_y: self.keeps_y && first.keeps_y,
            even: self.even && first.even,
        }
    }

    /// A bound of the same kind with coefficients of 0 and 1, and the scale of at least 1 that
    /// makes it hold these placements.
    fn unit(self) -> (Self, f64) {
        let scale = self.most.into_iter().fold(1.0, f64::max);
        (Self { most: self.most.map(|k| if k == 0.0 { 0.0 } else { 1.0 }), ..self }, scale)
    }

    /// Whether every placement only moves and uniformly scales.
    fn keeps_layout(&self) -> bool {
        self.keeps_x && self.keeps_y
    }

    /// How a Repeater places its copies, each scaled by up to `stretch`. The grid's angle alone
    /// moves the cells, not the artwork in them. In a turned grid a flip reflects the artwork
    /// across a turned line. Only a Grid layout flips its copies, and only a layout along guides
    /// turns them with the guide. Any layout turns them by a tone turn or a copy rotation.
    fn of_copies(grid: &RepeaterGrid, stretch: f64) -> Self {
        let f = &grid.flips;
        // A tone or copy turn in stretched grid axes stretches the copy unevenly.
        let even = !turns_copies(grid) || grid.backdrop.tone_aspect == 1.0;
        let scaled = Self { even, ..Self::of(Affine::scale(stretch)) };
        if grid.geometry != RepeaterGeometry::Grid {
            return if turns_copies(grid) || grid.path_options.rotate_by_path { scaled.turned(1.0) } else { scaled };
        }
        let (flips_x, flips_y) = (f.rows_horizontal || f.columns_horizontal, f.rows_vertical || f.columns_vertical);
        if turns_copies(grid) || ((flips_x || flips_y) && grid.angle.rem_euclid(360.0) != 0.0) {
            scaled.turned(1.0)
        } else {
            scaled.flipped(flips_x, flips_y)
        }
    }

    /// These placements, each followed by a turn or flip and a scale of up to `k`.
    fn turned(self, k: f64) -> Self {
        // A turn keeps how far each axis of the art reaches, in whatever direction.
        let [a, b, c, d] = self.most;
        let (x, y) = (k * a.hypot(b), k * c.hypot(d));
        Self { most: [x, x, y, y], keeps_x: false, keeps_y: false, even: self.even }
    }

    /// How far a `w` × `h` box reaches across and down from its placed center.
    fn half(&self, w: f64, h: f64) -> (f64, f64) {
        let [a, b, c, d] = self.most;
        ((a * w + c * h) / 2.0, (b * w + d * h) / 2.0)
    }

    /// How far across and down a placed reach of `x` across and `y` down goes.
    fn reach(&self, x: f64, y: f64) -> (f64, f64) {
        let [a, b, c, d] = self.most;
        // An axis that adds nothing adds nothing of an infinite reach either.
        let times = |k: f64, reach: f64| if k == 0.0 { 0.0 } else { k * reach };
        (times(a, x) + times(c, y), times(b, x) + times(d, y))
    }

    /// The most a placement moves a point one unit from another, across or down.
    fn stretch(&self) -> f64 {
        let [a, b, c, d] = self.most;
        (a + c).max(b + d)
    }

    /// The most a placement scales a Grid's spacing ([`RepeatSpec::transform`]).
    fn spacing(&self) -> f64 {
        let [a, b, c, d] = self.most;
        (a * d + b * c).sqrt()
    }
}

/// How far `nodes` can draw past their measured boxes, across and down, when copies place them
/// as `placing` bounds. A nested Repeat lays its copies out again from its placed source
/// ([`RepeatSpec::transform`]). A Grid Repeat lays its tiles out along the document's axes, so the
/// turned or flipped copy of a Grid is not the turned or flipped Grid: it measures its placed tile
/// again and steps it across and down from there. The tiles a Grid flips, the copies of a Mirror or
/// Radial Repeat, and those of an unclipped Repeater are placed again by their own flips and turns.
/// Symbol instances are followed into their symbol's art when `count` has symbol boxes. Boxes are
/// measured with `count`, which also gives the tiles each Grid keeps.
///
/// Limitation: art that an instance draws through 9-slice guides scaled more than the instance adds
/// no reach of its own.
fn turned_grid_excess(nodes: &[Arc<Node>], placing: Placing, count: &NestedCount) -> (f64, f64) {
    let measure = |nodes: &[Arc<Node>]| {
        let interrupted = Cell::new(false);
        nodes.iter().filter_map(|n| measured_node_bounds(n, Affine::IDENTITY, count, None, &interrupted)).reduce(|a, b| a.union(b))
    };
    let (mut across, mut down) = (0.0_f64, 0.0_f64);
    for n in nodes {
        // Each node is walked once per bound, however many Repeats hold it.
        let key = (Arc::as_ptr(n) as usize, placing.most.map(f64::to_bits), [placing.keeps_x, placing.keeps_y, placing.even]);
        let cached = count.turned_excess.borrow().get(&key).copied();
        if let Some((x, y)) = cached {
            (across, down) = (across.max(x), down.max(y));
            continue;
        }
        let (x, y) = match &n.kind {
            // Copies that only move and uniformly scale a Repeat keep its own copies in their
            // measured places. What each of those draws past its measured box still counts.
            NodeKind::Repeat(r) if placing.keeps_layout() => {
                let copies = match &r.kind {
                    RepeatKind::Grid { flip_rows, flip_cols, .. } => Some(placing.flipped(*flip_cols, *flip_rows)),
                    RepeatKind::Mirror { angle, .. } => Some(placing.reflected(*angle)),
                    RepeatKind::Radial { .. } => Some(placing.turned(1.0)),
                    RepeatKind::Repeater(g) => r.fitted_copies(g, count).map(|(stretch, _)| Placing::of_copies(g, stretch * placing.stretch())),
                };
                copies.map_or((0.0, 0.0), |copies| turned_grid_excess(&r.drawn_art_in(count), copies, count))
            }
            NodeKind::Repeat(r) => match &r.kind {
                RepeatKind::Grid { h_spacing, v_spacing, cols, grid_type, flip_rows, flip_cols, .. } => {
                    let (ix, iy) = turned_grid_excess(r.repeated(), placing.flipped(*flip_cols, *flip_rows), count);
                    let Some(tile) = measure(r.repeated()) else { continue };
                    let kept = r.kept(count, count.nodes(r.repeated())).min(r.kind.count()).max(1);
                    // The steps from the first tile to the farthest kept one ([`tile_offset`]),
                    // counting a brick or hex shift as a whole step.
                    let cols = (*cols).clamp(1, 500) as usize;
                    let (steps_x, steps_y) = (kept.min(cols) - 1, (kept - 1) / cols);
                    let shifts_rows = steps_y > 0 && matches!(grid_type, TileType::BrickByRow { .. } | TileType::HexByRow);
                    let shifts_cols = steps_x > 0 && matches!(grid_type, TileType::BrickByColumn { .. } | TileType::HexByColumn);
                    let steps_x = (steps_x + usize::from(shifts_rows)) as f64;
                    let steps_y = (steps_y + usize::from(shifts_cols)) as f64;
                    // Each placed tile reaches this far from where its center goes. A negative
                    // spacing only brings the tiles closer.
                    let (hx, hy) = placing.half(tile.width(), tile.height());
                    let step =
                        |half: f64, inner: f64, spacing: f64| (2.0 * (half + inner) + placing.spacing() * spacing.max(0.0)).max(MIN_GRID_PITCH);
                    // Along an axis every placement keeps, the tiles step the way the measured
                    // Grid's do, each step longer by no more than the tiles' own excess.
                    let x = if placing.keeps_x { 2.0 * ix * steps_x } else { steps_x * step(hx, ix, *h_spacing) };
                    let y = if placing.keeps_y { 2.0 * iy * steps_y } else { steps_y * step(hy, iy, *v_spacing) };
                    (ix + x, iy + y)
                }
                RepeatKind::Mirror { angle, center } => {
                    let (x, y) = turned_grid_excess(r.repeated(), placing.reflected(*angle), count);
                    // The mirrored copy of art stretched across a slanted axis is not the stretched
                    // mirrored copy. Each lies about as far from the axis as the source does.
                    let moved = match measure(r.repeated()) {
                        Some(b) if !placing.even && !placing.keeps_axis(*angle) => {
                            let far =
                                (center.x - b.x0).abs().max((center.x - b.x1).abs()).hypot((center.y - b.y0).abs().max((center.y - b.y1).abs()));
                            (1.0 + std::f64::consts::SQRT_2) * placing.stretch() * far
                        }
                        _ => 0.0,
                    };
                    (x + moved, y + moved)
                }
                RepeatKind::Radial { radius, start_angle, end_angle, .. } => {
                    let turned = placing.turned(1.0);
                    let (x, y) = turned_grid_excess(r.repeated(), turned, count);
                    // A source that draws elsewhere has another center, which can move each copy
                    // anywhere on its circle. So can a flip of copies that leave part of the circle
                    // open, since the copies still go around in the same direction, and an uneven
                    // stretch.
                    let closed = start_angle.rem_euclid(360.0) == 0.0 && ((end_angle - start_angle).abs() - 360.0).abs() < 1e-9;
                    match measure(r.repeated()) {
                        Some(b) if x > 0.0 || y > 0.0 || !closed || !placing.even => {
                            let (hx, hy) = turned.half(b.width(), b.height());
                            let reach = 2.0 * turned.stretch() * radius.max(0.0) + std::f64::consts::SQRT_2 * (hx.hypot(hy) + x.hypot(y));
                            (reach, reach)
                        }
                        _ => (0.0, 0.0),
                    }
                }
                // A Repeater turns its cells with the copy and fits its copies again, each within
                // `radius` of its cell's center, and each copy lays its own Grids out again.
                RepeatKind::Repeater(g) => match r.fitted_copies(g, count) {
                    Some((stretch, radius)) => {
                        let (x, y) = turned_grid_excess(&r.drawn_art_in(count), placing.turned(stretch.max(1.0)), count);
                        let source = (1.0 + stretch) * x.hypot(y);
                        // An uneven stretch lays the centers out again inside the boundary, and the
                        // layouts other than Grid also space their guides by the source's size.
                        let moved = match r.clipping_bounds(g) {
                            Some(b) if !placing.even || g.geometry != RepeaterGeometry::Grid => b.width().hypot(b.height()),
                            _ => 0.0,
                        };
                        let reach = if source > 0.0 || !placing.even { placing.stretch() * (2.0 * radius + moved) + source } else { 0.0 };
                        (reach, reach)
                    }
                    None => (0.0, 0.0),
                },
            },
            // A clipping group measures as the objects in its clipping path that clip. Hidden members
            // of other layers count, since visual bounds measure them.
            NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
                turned_grid_excess(&clip_objects_of(children), placing, count)
            }
            NodeKind::Group { children, .. }
            | NodeKind::Layer { children, .. }
            | NodeKind::Compound { children, .. }
            | NodeKind::Intertwine { children }
            | NodeKind::Blend { children, .. } => turned_grid_excess(children, placing, count),
            // Every reach grows with the placement no faster than its scale above 1, so the art is
            // walked for one unit bound of each kind, however many instances show it. A symbol that
            // shows itself adds none.
            NodeKind::SymbolInstance { symbol, xf } => {
                let (unit, scale) = placing.after(*xf).unit();
                let art =
                    count.template_symbols.and_then(|s| s.measure_art(symbol, |art| turned_grid_excess(std::slice::from_ref(art), unit, count)));
                art.map_or((0.0, 0.0), |(x, y)| (scale * x, scale * y))
            }
            _ => (0.0, 0.0),
        };
        // A product of zero and a reach that overflows is not a number, and `max` would drop it.
        let [x, y] = [x, y].map(|reach| if reach.is_nan() { f64::INFINITY } else { reach });
        count.turned_excess.borrow_mut().insert(key, (x, y));
        (across, down) = (across.max(x), down.max(y));
    }
    (across, down)
}

/// The objects that a clip group or clipping layer with these `children` is measured by
/// ([`Node::clip_objects`]).
fn clip_objects_of(children: &[Arc<Node>]) -> Vec<Arc<Node>> {
    crate::split_clipping_path(children).into_iter().flat_map(|(c, _)| c.clip_objects()).cloned().collect()
}

/// How far the copy of `nodes` at each of `transforms` can draw past its placed box, across and down
/// ([`turned_grid_excess`], measured with `count`), infinitely far when that overflows. Copies that
/// turn or flip the source are bounded apart from those that only move and scale it.
fn excess_of_copies(nodes: &[Arc<Node>], transforms: &[Affine], count: &NestedCount) -> impl Fn(Affine) -> (f64, f64) + use<> {
    let excess = |keeps: bool| {
        let placing = transforms.iter().map(|m| Placing::of(*m)).filter(|p| p.keeps_layout() == keeps).reduce(Placing::or);
        placing.map_or((0.0, 0.0), |placing| turned_grid_excess(nodes, placing, count))
    };
    let (kept, turned) = (excess(true), excess(false));
    move |m| if Placing::of(m).keeps_layout() { kept } else { turned }
}

/// The box in `to_frame` of `placed` grown by `x` across and `y` down. A reach that overflows along
/// one axis leaves the sides that it does not move finite.
fn grown_in_frame(to_frame: Affine, placed: Rect, x: f64, y: f64) -> Rect {
    let (x, y) = Placing::of(to_frame).reach(x, y);
    to_frame.transform_rect_bbox(placed).inflate(x, y)
}

/// `estimate`, which is `placed` grown by how far the copies can draw past it, with finite
/// coordinates. The copies can still draw at finite coordinates when that reach overflows, so a side
/// that overflows goes to the largest finite number. An axis whose size overflows, also between
/// finite sides, while `placed` has a finite size along it, holds `placed` and as much of the
/// estimate as leaves a finite size: a length just under the largest number, centered on `placed`
/// and then moved to lie inside the estimate. `None` when both rectangles overflow.
fn finite_estimate(estimate: Rect, placed: Rect) -> Option<Rect> {
    // Less than the largest number by a few units in the last place, so rounding cannot overflow
    // the size.
    const SPAN: f64 = (1.0 - 2.0 * f64::EPSILON) * f64::MAX;
    let axis = |lo: f64, hi: f64, from: f64, to: f64| {
        let lo = if lo.is_finite() { lo } else { -f64::MAX };
        let hi = if hi.is_finite() { hi } else { f64::MAX };
        if (hi - lo).is_finite() || !(to - from).is_finite() {
            return (lo, hi);
        }
        let center = 0.5 * from + 0.5 * to;
        let start = (center - 0.5 * SPAN).max(lo).min(hi - SPAN);
        (start.min(from), (start + SPAN).min(hi).max(to))
    };
    let (x0, x1) = axis(estimate.x0, estimate.x1, placed.x0, placed.x1);
    let (y0, y1) = axis(estimate.y0, estimate.y1, placed.y0, placed.y1);
    placed.is_finite().then(|| Rect::new(x0, y0, x1, y1))
}

/// Whether a Repeater's copy rotation or its backdrop can turn its copies.
fn turns_copies(grid: &RepeaterGrid) -> bool {
    grid.copy_turns() || tone_turns(grid)
}

/// Whether a Repeater's backdrop can turn its copies. Without a sample every cell reads as white,
/// which turns no copy.
fn tone_turns(grid: &RepeaterGrid) -> bool {
    let backdrop = &grid.backdrop;
    backdrop.rotate_by_tone && backdrop.tone_rotation != 0.0 && backdrop.sample.is_some()
}

/// Whether a Repeater can shear its copies: a tone or copy turn in stretched grid axes stretches the
/// copy unevenly. A copy rotation of a half turn does not.
fn turns_shear(grid: &RepeaterGrid) -> bool {
    (tone_turns(grid) && grid.backdrop.tone_aspect != 1.0) || grid.copy_stretch() > 1.0 + 1e-9
}

/// The most ways in which sheared copies stretch a source with 9-slice guides that
/// [`RepeatSpec::reach_of_copies`] measures one by one. A tone turn can give every copy its own.
const MAX_SHEARED_MEASURED: usize = 64;

/// How many times as much `a` stretches its most stretched direction as its least stretched one: 1 for
/// a transform that scales evenly, and for one that flattens the art, which draws nothing. The 9-slice
/// guides of a symbol size its cells first and shear them after that, so a cell that keeps its size in
/// a copy that is squeezed takes the whole shear. A cell of an instance, sheared or not, stretches at
/// most this many times as much under `a` as under an even scale by the most that `a` stretches.
fn uneven_stretch(a: Affine) -> f64 {
    let long = crate::image_quad::max_stretch(a);
    let uneven = long * long / a.determinant().abs();
    if uneven.is_finite() { uneven.max(1.0) } else { 1.0 }
}

/// How much larger than the largest copy [`RepeatSpec::reach_of_copies`] measures a source with 9-slice
/// guides: this much, and twice this much when an instance in the source is at its natural size then
/// ([`shows_natural_size`]) and the source holds no Repeat. An instance counts as being at its natural
/// size within a tenth of this, so each one is placed through the guides in one of the two.
const SLICED_STEP: f64 = 1e-8;

/// Whether an instance in `source` for which `counts` holds is at its natural size when `source` is
/// scaled by `size`. An instance at that size, which a shear along one axis can have too, is placed
/// without the 9-slice guides of its symbol, and one of any other size with them. The instances in the
/// art of the symbols that `source` shows are not looked at.
fn shows_natural_size(symbols: &SymbolBoxes<'_>, source: &Node, size: f64, counts: impl Fn(&Node) -> bool) -> bool {
    use std::ops::ControlFlow::{Break, Continue};
    let natural = |n: &Node| {
        let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return false };
        let sliced = |size: f64| symbols.slice_map(symbol, Affine::scale(size) * *xf).is_some();
        // A symbol without guides has no slices at any size.
        !sliced(size) && sliced(2.0 * size) && counts(n)
    };
    source.try_walk(&mut |n| if natural(n) { Break(()) } else { Continue(()) }).is_break()
}

/// How the copies that draw a source of a Repeater stretch it.
struct CopyStretches {
    /// The most that one stretches its most stretched direction, at least 1.
    most: f64,
    /// The greatest [`uneven_stretch`].
    uneven: f64,
    /// Whether one is not the size of the source.
    resized: bool,
    /// The different linear parts, when they were asked for, up to one past [`MAX_SHEARED_MEASURED`].
    ways: Vec<Affine>,
    seen: HashSet<[u64; 6]>,
}

impl Default for CopyStretches {
    fn default() -> Self {
        Self { most: 1.0, uneven: 1.0, resized: false, ways: vec![], seen: HashSet::new() }
    }
}

impl CopyStretches {
    /// Counts a copy placed by `transform`, and with `ways` the way it stretches the source.
    fn add(&mut self, transform: Affine, ways: bool) {
        let (stretch, uneven) = (crate::image_quad::max_stretch(transform), uneven_stretch(transform));
        self.most = self.most.max(stretch);
        self.uneven = self.uneven.max(uneven);
        self.resized |= (stretch - 1.0).abs() > 1e-9 || uneven > 1.0 + 1e-9;
        if ways && self.ways.len() <= MAX_SHEARED_MEASURED {
            let linear = transform.with_translation(Vec2::ZERO);
            if self.seen.insert(linear.as_coeffs().map(f64::to_bits)) {
                self.ways.push(linear);
            }
        }
    }
}

/// Reflection across the line through `c` with direction angle `deg`. At a multiple of 45° its linear part
/// is exact.
pub fn reflect_about(c: Point, deg: f64) -> Affine {
    let mirror = craft_geom::rotate_deg(2.0 * deg) * Affine::FLIP_Y;
    Affine::translate(c.to_vec2()) * mirror * Affine::translate(-c.to_vec2())
}

/// The minimum tile pitch of a Grid Repeat, in document units.
pub(crate) const MIN_GRID_PITCH: f64 = 1e-3;

/// Reaches already found in one [`clamped_grid_reach`] walk.
#[derive(Default)]
struct ReachMemo {
    /// By symbol name (`None` while that symbol's art is being walked).
    symbols: HashMap<String, Option<f64>>,
    /// By Repeat address and scale range, for sources shared by several Repeats.
    repeats: HashMap<(usize, u64, u64), f64>,
    /// When set, symbol art is walked at the scale its instance places it at, not at any scale
    /// below 1: holds the symbols whose art is being walked. Reaches are kept in `scaled`.
    scaled_symbols: Option<HashSet<String>>,
    /// By symbol name and the least scale its art is placed at.
    scaled: HashMap<(String, u64), f64>,
}

/// How far the Grid Repeats in `nodes`, placed at a scale from `least` to `most`, can reach past
/// their measured box placed at that scale. A Grid keeps its tiles at least [`MIN_GRID_PITCH`]
/// apart, so below that pitch its tiles stop moving closer as the source and spacing shrink. Only
/// a scale below 1 moves them. A nested Repeater fits its copies at a scale of its own, so the
/// Grids in its source count at any scale below 1. Only the tiles each Grid keeps within the copy
/// budget ([`RepeatSpec::kept`], counted with `count`) move. Symbol instances are followed into
/// their symbol's art in the document `count` has. `memo` keeps each symbol's and Repeat's reach.
fn clamped_grid_reach(nodes: &[Arc<Node>], least: f64, most: f64, count: &NestedCount, memo: &mut ReachMemo) -> f64 {
    let mut reach = 0.0_f64;
    for n in nodes {
        reach = reach.max(node_grid_reach(n, least, most, count, memo));
    }
    reach
}

/// For a placement `m` that shrinks art in some direction, the scale that [`shrunk_grid_reach`]
/// measures its reach at: the power of two at or below an even scale, so that nearby scales share one
/// measurement, and 0 for an uneven scale. `None` when `m` shrinks no direction, up to rounding.
pub(crate) fn shrinking_scale(m: Affine) -> Option<f64> {
    let (even, det) = (Placing::of(m).even, m.determinant().abs());
    let least = if even { det.sqrt() } else { det / crate::image_quad::max_stretch(m) };
    if least >= 1.0 - 1e-9 {
        return None;
    }
    Some(if even && least > 0.0 { least.log2().floor().exp2() } else { 0.0 })
}

/// How far the Grid Repeats in `art`, placed at any scale from `least` ([`shrinking_scale`]) to 1,
/// can reach past their placed box because they keep the minimum pitch ([`clamped_grid_reach`]).
pub(crate) fn shrunk_grid_reach(art: &[Arc<Node>], least: f64, symbols: &SymbolBoxes<'_>) -> f64 {
    let layout = symbols.unmeasured();
    let count = NestedCount::new(Some(symbols.document())).with_template_symbols(Some(&layout));
    clamped_grid_reach(art, least, 1.0, &count, &mut ReachMemo { scaled_symbols: Some(HashSet::new()), ..ReachMemo::default() })
}

/// Whether `m` only moves and evenly scales art, so that the Grid Repeats in it keep their layout.
pub(crate) fn keeps_layout(m: Affine) -> bool {
    Placing::of(m).keeps_layout()
}

/// How far across and down `art` can draw past its placed box because a placement that stretches it by
/// up to 1, however it turns, flips or slants it, lays out the Grid Repeats in it again
/// ([`turned_grid_excess`]).
pub(crate) fn most_turned_excess(art: &[Arc<Node>], symbols: &SymbolBoxes<'_>) -> (f64, f64) {
    let layout = symbols.unmeasured();
    let count = NestedCount::new(Some(symbols.document())).with_template_symbols(Some(&layout));
    turned_grid_excess(art, Placing { most: [1.0; 4], keeps_x: false, keeps_y: false, even: false }, count.geometry())
}

/// [`clamped_grid_reach`] for one node.
fn node_grid_reach(n: &Node, least: f64, most: f64, count: &NestedCount, memo: &mut ReachMemo) -> f64 {
    match &n.kind {
        NodeKind::Repeat(r) => {
            let key = (r as *const RepeatSpec as usize, least.to_bits(), most.to_bits());
            if let Some(reach) = memo.repeats.get(&key) {
                return *reach;
            }
            let reach = repeat_grid_reach(r, least, most, count, memo);
            memo.repeats.insert(key, reach);
            reach
        }
        // Each symbol's art is walked once, at any scale below 1, and its reach is kept by name;
        // a symbol inside its own art counts as none while it is walked.
        NodeKind::SymbolInstance { symbol, xf } => {
            if memo.scaled_symbols.is_some() {
                return scaled_symbol_reach(symbol, *xf, least, count, memo);
            }
            if let Some(reach) = memo.symbols.get(symbol) {
                return reach.unwrap_or(0.0);
            }
            let Some(sym) = count.doc.and_then(|d| d.symbols.iter().find(|s| s.name == *symbol)) else { return 0.0 };
            memo.symbols.insert(symbol.clone(), None);
            let reach = node_grid_reach(&sym.art, 0.0, 1.0, count, memo);
            memo.symbols.insert(symbol.clone(), Some(reach));
            reach
        }
        // A clipping group measures as the objects in its clipping path that clip.
        NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
            clamped_grid_reach(&clip_objects_of(children), least, most, count, memo)
        }
        // Hidden layer members are not measured.
        NodeKind::Layer { .. } => {
            let mut reach = 0.0_f64;
            for c in n.editing_children().iter().filter(|c| c.visible) {
                reach = reach.max(node_grid_reach(c, least, most, count, memo));
            }
            reach
        }
        _ => n.children().map_or(0.0, |children| clamped_grid_reach(children, least, most, count, memo)),
    }
}

/// [`node_grid_reach`] for an instance of `symbol` placed by `xf`, in art placed at a scale of `least`
/// or more ([`ReachMemo::scaled_symbols`]). A symbol with 9-slice guides counts at any scale, since
/// its guides can shrink the middle of the art. A symbol inside its own art counts as none.
fn scaled_symbol_reach(symbol: &str, xf: Affine, least: f64, count: &NestedCount, memo: &mut ReachMemo) -> f64 {
    let Some(sym) = count.doc.and_then(|d| d.symbols.iter().find(|s| s.name == symbol)) else { return 0.0 };
    let sliced = count.doc.is_some_and(|d| d.symbol_nine_slice(symbol).is_some());
    // An instance that enlarges the art takes back some of the shrinking around it.
    let least = if sliced { 0.0 } else { shrinking_scale(xf * Affine::scale(least)).unwrap_or(1.0) };
    let key = (symbol.to_string(), least.to_bits());
    if let Some(reach) = memo.scaled.get(&key) {
        return *reach;
    }
    if !memo.scaled_symbols.as_mut().is_some_and(|walked| walked.insert(symbol.to_string())) {
        return 0.0;
    }
    let reach = node_grid_reach(&sym.art, least, 1.0, count, memo);
    if let Some(walked) = &mut memo.scaled_symbols {
        walked.remove(symbol);
    }
    memo.scaled.insert(key, reach);
    reach
}

/// [`clamped_grid_reach`] for one Repeat.
fn repeat_grid_reach(r: &RepeatSpec, least: f64, most: f64, count: &NestedCount, memo: &mut ReachMemo) -> f64 {
    match &r.kind {
        RepeatKind::Grid { h_spacing, v_spacing, cols, grid_type, .. } => {
            let tile = clamped_grid_reach(&r.source, least, most, count, memo);
            // The tile's measured box, as the layout uses it, when the tile holds no Repeats to
            // lay out; otherwise only the spacing bounds the pitch from below.
            let plain = count.nodes(r.repeated()).instances == 0;
            let (source, interrupted) = if plain { r.budget_source_bounds(count.geometry()) } else { (None, true) };
            let (w, h) = source.filter(|_| !interrupted).map_or((0.0, 0.0), |b| (b.width(), b.height()));
            // Each step of the pitch can grow by the floor's gap and by the tile's own reach.
            let step = |pitch: f64| (MIN_GRID_PITCH - least * pitch.max(MIN_GRID_PITCH)).max(0.0) + 2.0 * tile;
            // The steps from the first tile to the farthest kept one, row by row
            // ([`tile_offset`]), counting a brick or hex shift of a whole step.
            let cols = (*cols).clamp(1, 500) as usize;
            let kept = r.kept(count, count.nodes(r.repeated())).min(r.kind.count()).max(1);
            let (across, down) = (kept.min(cols) - 1, (kept - 1) / cols);
            let shifts_rows = down > 0 && matches!(grid_type, TileType::BrickByRow { .. } | TileType::HexByRow);
            let shifts_cols = across > 0 && matches!(grid_type, TileType::BrickByColumn { .. } | TileType::HexByColumn);
            let across = (across + usize::from(shifts_rows)) as f64;
            let down = (down + usize::from(shifts_cols)) as f64;
            (across * step(w + h_spacing)).max(down * step(h + v_spacing)) + tile
        }
        // A clipped Repeater measures as its boundary.
        RepeatKind::Repeater(g) if g.clipped => 0.0,
        RepeatKind::Repeater(_) => clamped_grid_reach(r.repeated(), 0.0, 1.0, count, memo),
        RepeatKind::Radial { radius, .. } => {
            let source = clamped_grid_reach(&r.source, least, most, count, memo);
            // A grown source moves its center, which can turn the direction from the pivot
            // and move each copy anywhere on its circle. That needs a scale below 1.
            if source > 0.0 { 3.0 * source + 2.0 * radius.max(0.0) * most.min(1.0) } else { 0.0 }
        }
        // A mirrored copy of the grown source reaches less than three times as far.
        RepeatKind::Mirror { .. } => 3.0 * clamped_grid_reach(&r.source, least, most, count, memo),
    }
}

/// Instance transforms of a repeat (source space → document), in paint order. Gives none for a
/// Repeater, whose transforms come from [`RepeatSpec::transforms`].
pub fn repeat_transforms(kind: &RepeatKind, source_bounds: Option<Rect>) -> Vec<Affine> {
    repeat_transform_prefix(kind, source_bounds, kind.count())
}

fn repeat_transform_prefix(kind: &RepeatKind, source_bounds: Option<Rect>, kept: usize) -> Vec<Affine> {
    let b = source_bounds.unwrap_or(Rect::new(0.0, 0.0, 1.0, 1.0));
    match kind {
        RepeatKind::Radial { instances, radius, center, reverse_overlap, start_angle, end_angle } => {
            let n = (*instances).clamp(1, 1000);
            let c0 = b.center();
            let mut d = c0 - *center;
            if d.hypot() < 1e-9 {
                d = Vec2::new(0.0, -1.0);
            }
            let pre = Affine::translate(*center + d.normalize() * radius.max(0.0) - c0);
            let sweep = end_angle - start_angle;
            let full = (sweep.abs() - 360.0).abs() < 1e-9;
            let step = if full || n == 1 { sweep / n as f64 } else { sweep / (n - 1) as f64 };
            (0..n)
                .take(kept)
                .map(|k| {
                    let index = if *reverse_overlap { n - 1 - k } else { k };
                    let turn = craft_geom::rotate_deg(start_angle + step * index as f64);
                    Affine::translate(center.to_vec2()) * turn * Affine::translate(-center.to_vec2()) * pre
                })
                .collect()
        }
        RepeatKind::Grid { h_spacing, v_spacing, rows, cols, grid_type, flip_rows, flip_cols } => {
            let (w, h) = ((b.width() + h_spacing).max(MIN_GRID_PITCH), (b.height() + v_spacing).max(MIN_GRID_PITCH));
            let cols = (*cols).clamp(1, 500) as usize;
            let size = (*rows).clamp(1, 500) as usize * cols;
            let c = b.center();
            (0..size.min(kept))
                .map(|index| {
                    let (i, j) = ((index % cols) as i64, (index / cols) as i64);
                    let o = tile_offset(*grid_type, w, h, i, j);
                    let mut flip = Affine::IDENTITY;
                    if *flip_cols && i % 2 == 1 {
                        flip = reflect_about(c, 90.0) * flip;
                    }
                    if *flip_rows && j % 2 == 1 {
                        flip = reflect_about(c, 0.0) * flip;
                    }
                    Affine::translate(o) * flip
                })
                .collect()
        }
        RepeatKind::Mirror { angle, center } => [Affine::IDENTITY, reflect_about(*center, *angle)].into_iter().take(kept).collect(),
        // A Repeater's copies depend on its boundary: [`RepeatSpec::transforms`] lays them out.
        RepeatKind::Repeater(_) => vec![],
    }
}

struct RepeatLayout {
    /// Placement count before copy-cost limits; document-aware costs can allow more copies.
    placement_count: usize,
    bounds: Option<Rect>,
    /// An enclosing Repeater needs an estimate if any part of its source layout was interrupted.
    interrupted: bool,
    /// Bounds in this Repeat's measurement frame, retained for an enclosing Repeater.
    frame_bounds: Option<Rect>,
    frame_to_doc: Affine,
}

impl RepeatLayout {
    /// The measured box in `m`, taken from the box in the Repeat's own frame instead of laying out
    /// a transformed clone. An interrupted layout has a box along the document's axes alone.
    fn bounds_in(&self, m: Affine) -> Option<Rect> {
        if m == Affine::IDENTITY {
            return self.bounds;
        }
        self.frame_bounds.filter(|_| !self.interrupted).map(|b| (m * self.frame_to_doc).transform_rect_bbox(b))
    }
}

struct TemplateSources<'a> {
    tiles: Vec<NamedTile<'a>>,
    /// Maps the measured source coordinates back to the original artwork.
    to_document: Affine,
    /// Set when a nested layout or the shared measurement allowance stopped a source measurement.
    interrupted: bool,
}

impl TemplateSources<'_> {
    fn footprint(&self, instance: &RepeatInstance) -> Option<(Affine, Rect)> {
        let bounds = self.tiles.get(instance.source?)?.bounds;
        Some((instance.transform * self.to_document, bounds))
    }
}

/// One source of a Repeater that places its sources one at a time.
#[derive(Clone, Copy)]
struct SourceBox {
    /// Along the document's axes, for measuring the placed copies.
    bounds: Rect,
    /// Along the axes of the Repeater's source frame, which turn with the Repeater. Its center is
    /// the point of the source that goes to the middle of a cell.
    framed: Option<Rect>,
}

impl SourceBox {
    /// The enclosing box of a source known only by its document box `bounds`. A copy centered by
    /// it stays inside the placed box, wherever the source lies in `bounds`.
    fn enclosing(bounds: Rect, frame: Affine) -> Self {
        if frame == Affine::IDENTITY {
            return Self { bounds, framed: Some(bounds) };
        }
        let framed = frame.transform_rect_bbox(bounds);
        Self { bounds: frame.inverse().transform_rect_bbox(framed), framed: Some(framed) }
    }
}

struct SourceChoices<'a> {
    grid: &'a RepeaterGrid,
    anchor: Point,
    /// Maps the source frame back to the document.
    to_document: Affine,
    boxes: Vec<Option<SourceBox>>,
}

impl<'a> SourceChoices<'a> {
    fn new(grid: &'a RepeaterGrid, source: Rect, boxes: Vec<Option<SourceBox>>) -> Self {
        let to_document = grid.source_frame().inverse();
        Self { grid, anchor: to_document * source.center(), to_document, boxes }
    }

    /// The document box of source `index`.
    fn bounds(&self, index: usize) -> Option<Rect> {
        Some((*self.boxes.get(index)?)?.bounds)
    }

    /// The point of source `index` that goes to the middle of a cell, in the document.
    fn center(&self, index: usize) -> Option<Point> {
        let source = (*self.boxes.get(index)?)?;
        Some(source.framed.map_or_else(|| source.bounds.center(), |framed| self.to_document * framed.center()))
    }

    fn place(&self, instance: &RepeatInstance) -> (Affine, Option<usize>) {
        if instance.source.is_some() {
            return (instance.transform, instance.source);
        }
        let grid = self.grid;
        let tone = if grid.source_selection == SourceSelection::Backdrop {
            grid.backdrop_luminance_at(instance.center.unwrap_or_else(|| instance.transform * self.anchor))
        } else {
            None
        };
        let source = grid.source_selection.index(self.boxes.len(), instance.ordinal, u64::from(grid.source_seed), tone);
        let centered = source
            .and_then(|index| self.center(index))
            .map(|center| instance.transform * Affine::translate(self.anchor - center))
            .filter(|transform| transform.is_finite());
        (centered.unwrap_or(instance.transform), source)
    }

    fn placements<'b>(&'b self, instances: &'b [RepeatInstance]) -> impl Iterator<Item = (Affine, usize)> + 'b {
        instances.iter().filter_map(|instance| {
            let (m, source) = self.place(instance);
            Some((m, source?))
        })
    }
}

/// The union of the copies' fitted boxes in `to_frame`, each grown across and down by what `pad`
/// gives for the copy.
fn fitted_boxes<F>(sources: &TemplateSources<'_>, instances: &[RepeatInstance], to_frame: Affine, pad: F) -> Option<Rect>
where
    F: Fn(&RepeatInstance) -> (f64, f64),
{
    instances
        .iter()
        .filter_map(|instance| Some((sources.footprint(instance)?, pad(instance))))
        .map(|((m, bounds), (x, y))| {
            let fitted = (to_frame * m).transform_rect_bbox(bounds);
            // A source far from its copy can overflow in the frame although the copy does not.
            let fitted = if fitted.is_finite() { fitted } else { to_frame.transform_rect_bbox(m.transform_rect_bbox(bounds)) };
            fitted.inflate(x, y)
        })
        .reduce(|a, b| a.union(b))
}

/// Whether `a` maps the page axes to page axes, swapped ones included.
pub(crate) fn keeps_axes(a: Affine) -> bool {
    let [a, b, c, d, ..] = a.as_coeffs();
    let least = 1e-9 * a.hypot(b).max(c.hypot(d));
    (b.abs() <= least && c.abs() <= least) || (a.abs() <= least && d.abs() <= least)
}

/// Whether `node` is a Repeat or holds one, symbols aside.
fn holds_repeat(node: &Node) -> bool {
    matches!(node.kind, NodeKind::Repeat(_)) || node.children().into_iter().flatten().any(|child| holds_repeat(child))
}

/// Whether `node` holds Repeats, or symbol instances, whose art can hold them.
fn may_hold_repeat(node: &Node) -> bool {
    matches!(node.kind, NodeKind::Repeat(_) | NodeKind::SymbolInstance { .. })
        || node.children().into_iter().flatten().any(|child| may_hold_repeat(child))
}

/// The factor by which the linear part `linear` of a placement scales art that it neither turns nor
/// flips, up to the rounding of a few products. None for any other linear part: a turn far smaller than
/// art still moves art that lies far from the origin.
fn even_scale([a, b, c, d]: [f64; 4]) -> Option<f64> {
    let least = 8.0 * f64::EPSILON * a;
    (a > 0.0 && (a - d).abs() <= least && b.abs() <= least && c.abs() <= least).then_some(a)
}

/// The least and the most that `transforms` scale art, by area.
fn scale_range(transforms: &[Affine]) -> (f64, f64) {
    let scales = transforms.iter().map(|m| m.determinant().abs().sqrt());
    (scales.clone().fold(f64::INFINITY, f64::min), scales.fold(0.0, f64::max))
}

fn resets_envelope_frame(content: &[Arc<Node>], transform: Affine) -> bool {
    content.iter().any(|child| {
        if let NodeKind::Envelope { frame, .. } = &child.kind {
            let moved = transform * **frame;
            if crate::live::envelope_frame(moved) != moved {
                return true;
            }
        }
        child.children().is_some_and(|children| resets_envelope_frame(children, transform))
    })
}

/// The object that a Repeat measures to lay out the copies of `n`, an object of its source
/// ([`crate::NodeExtras::laid_out_as`]).
fn laid_out(n: &Arc<Node>) -> &Arc<Node> {
    n.extras().laid_out_as.as_ref().unwrap_or(n)
}

/// How far the art of `n` can stand from the box of the object that a Repeat measures in its place
/// ([`crate::NodeExtras::laid_out_as`]), in any direction, with the strokes of its type
/// ([`Node::letters_past_bounds`]) and with what the Repeats in `n` draw past the boxes of theirs
/// ([`RepeatSpec::outlined_letters_past`]).
fn outlines_past(n: &Node, symbols: Option<&SymbolBoxes<'_>>) -> f64 {
    let nested = match &n.kind {
        NodeKind::Repeat(repeat) => repeat.outlined_letters_past(symbols),
        _ => n.children().into_iter().flatten().map(|c| outlines_past(c, symbols)).fold(0.0, f64::max),
    };
    let Some(measured) = &n.extras().laid_out_as else { return nested };
    let box_of = |n: &Node| match symbols {
        Some(symbols) => symbols.quickly(|| n.geometric_bounds_with(symbols)),
        None => n.geometric_bounds(),
    };
    let past = box_of(n).zip(box_of(measured)).map_or(0.0, |(art, b)| {
        let across = (b.x0 - art.x0).max(art.x1 - b.x1).max(0.0);
        let down = (b.y0 - art.y0).max(art.y1 - b.y1).max(0.0);
        across.hypot(down)
    });
    let past = if past.is_finite() { past } else { 0.0 };
    nested + past.max(measured.letters_past_bounds(symbols))
}

/// Share nested layout measurements across source bounds and copy budgeting. Sets
/// `interrupted` when a nested layout or the shared measurement allowance stopped early; the
/// bounds returned at the document's own axes are then the nested layouts' estimates.
fn measured_node_bounds(n: &Arc<Node>, m: Affine, count: &NestedCount, blank_type: Option<bool>, interrupted: &Cell<bool>) -> Option<Rect> {
    // An envelope measures the art that it bends.
    let n = if blank_type.is_none() { laid_out(n) } else { n };
    match &n.kind {
        // The Warp measures moving art into its axes before evaluating live layouts. In
        // particular a Grid Repeat still lays out along those axes after its source is rotated.
        NodeKind::Repeat(_) | NodeKind::Blend { .. } | NodeKind::Intertwine { .. } | NodeKind::Envelope { .. }
            if blank_type.is_some() && m != Affine::IDENTITY =>
        {
            count.warp_bounds(n, m)
        }
        NodeKind::Repeat(r) if m != Affine::IDENTITY && matches!(&r.kind, RepeatKind::Repeater(g) if g.clipped) => {
            let layout = r.measured_layout(count);
            if layout.interrupted {
                interrupted.set(true);
                return None;
            }
            layout.bounds?;
            let boundary = r.boundary()?;
            if count.charge(crate::symbols::geometric_measurement_cost(boundary, true)).is_none() {
                interrupted.set(true);
                return None;
            }
            let RepeatKind::Repeater(grid) = &r.kind else { return None };
            let (mut path, _) = r.layout_outline(grid)?;
            path.transform(m);
            path.bounds()
        }
        NodeKind::Repeat(r) => {
            let layout = r.measured_layout(count);
            if layout.interrupted {
                interrupted.set(true);
            }
            layout.bounds_in(m)
        }
        NodeKind::Envelope { content, kind, .. }
            if m != Affine::IDENTITY && matches!(&**kind, crate::live::EnvelopeKind::Warp { .. }) && resets_envelope_frame(content, m) =>
        {
            // Measuring original art in transformed axes misses normalized descendant frames.
            count.warp_bounds(n, m)
        }
        NodeKind::Envelope { content, kind, frame, options, .. } => {
            crate::live::envelope_bounds_with(content, kind, **frame, *options, m, |content, to| {
                let pass = |blank| {
                    content.iter().fold(None, |acc, n| craft_geom::union_opt(acc, measured_node_bounds(n, to, count, Some(blank), interrupted)))
                };
                pass(false).or_else(|| pass(true))
            })
        }
        NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. }
            if crate::split_clipping_path(children).is_some_and(|(c, _)| !c.holds_clip_overlap()) =>
        {
            // The box of the objects in the clipping path that clip, as in [`Node::clip_box`].
            let (mask, _) = crate::split_clipping_path(children)?;
            if count.charge_layout.is_some() {
                for c in mask.clip_objects().into_iter().filter(|c| c.clips_in_part()) {
                    // The evaluation stops at `LIVE_KEPT_SIZE`.
                    let work = crate::symbols::geometric_measurement_cost(c, true)
                        .saturating_add(count.geometry().nodes(std::slice::from_ref(c)).copies as u64)
                        .min(crate::hit::LIVE_KEPT_SIZE as u64);
                    // The steps of a blend are counted once they are made.
                    let made = || c.evaluated_clip().map_or(0, |shapes| shapes.size as u64);
                    if count.charge(work).and_then(|()| count.charge(made().saturating_sub(work))).is_none() {
                        interrupted.set(true);
                        if m != Affine::IDENTITY {
                            return None;
                        }
                        // The boxes of the whole objects are the estimate.
                        let whole = mask.clip_objects().into_iter().map(|c| measured_node_bounds(c, m, count, blank_type, interrupted));
                        return whole.fold(None, craft_geom::union_opt);
                    }
                }
            }
            let clip = mask.clip_measured();
            clip.iter().fold(None, |acc, c| craft_geom::union_opt(acc, measured_node_bounds(c, m, count, blank_type, interrupted)))
        }
        // The region of an overlap is measured outside this walk. The layouts and the live art in it are
        // charged first, and the region is not measured when their work is refused.
        NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. }
            if count.charge_layout.is_some() && crate::split_clipping_path(children).is_some_and(|(c, _)| c.holds_clip_overlap()) =>
        {
            let (mask, _) = crate::split_clipping_path(children)?;
            let stopped = Cell::new(false);
            let estimate = overlap_member_bounds(mask, m, count, blank_type, &stopped);
            if stopped.get() {
                interrupted.set(true);
                return estimate.filter(|_| m == Affine::IDENTITY);
            }
            own_node_bounds(n, m, blank_type)
        }
        NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. } | NodeKind::Compound { .. } => n
            .editing_children()
            .iter()
            .filter(|c| c.visible || !n.is_layer())
            .fold(None, |acc, c| craft_geom::union_opt(acc, measured_node_bounds(c, m, count, blank_type, interrupted))),
        NodeKind::Intertwine { children } => {
            children.iter().fold(None, |acc, c| craft_geom::union_opt(acc, measured_node_bounds(c, m, count, None, interrupted)))
        }
        NodeKind::Blend { children, spec } => {
            let children = children.iter().fold(None, |acc, c| craft_geom::union_opt(acc, measured_node_bounds(c, m, count, None, interrupted)));
            let spine = spec.spine.as_ref().and_then(|s| {
                let mut s = s.clone();
                s.transform(m);
                s.bounds()
            });
            craft_geom::union_opt(children, spine)
        }
        _ => own_node_bounds(n, m, blank_type),
    }
}

/// The bounds of `n` in `m` as [`measured_node_bounds`] gives them for art that it does not walk into.
fn own_node_bounds(n: &Arc<Node>, m: Affine, blank_type: Option<bool>) -> Option<Rect> {
    if let Some(blank) = blank_type {
        return crate::live::envelope_content_geometry(n, m, blank);
    }
    if m == Affine::IDENTITY {
        return n.geometric_bounds();
    }
    let mut c = (**n).clone();
    c.transform(m, false);
    c.geometric_bounds()
}

/// An estimate of the box of the region of `clip`, a clipping path that clips to an overlap or holds
/// one ([`Node::holds_clip_overlap`]), from the boxes that the walk of `count` measures its members by.
/// Every member is measured, so `interrupted` is set when the work of any of them is refused. A member
/// without a box does not limit the overlap, as the measurement of it can have stopped.
fn overlap_member_bounds(clip: &Arc<Node>, m: Affine, count: &NestedCount, blank_type: Option<bool>, interrupted: &Cell<bool>) -> Option<Rect> {
    if !clip.holds_clip_overlap() {
        let alone = Node::new(clip.id, NodeKind::Group { children: vec![clip.clone()], clip: true });
        return measured_node_bounds(&Arc::new(alone), m, count, blank_type, interrupted);
    }
    let members: Vec<Rect> = clip.clip_members().filter_map(|c| overlap_member_bounds(c, m, count, blank_type, interrupted)).collect();
    if clip.clips_by_overlap() {
        let (first, rest) = members.split_first()?;
        rest.iter().try_fold(*first, |acc, b| crate::node::shared_box(acc, *b))
    } else {
        members.into_iter().reduce(|a, b| a.union(b))
    }
}

/// The bounds of source art in `m`: with `symbol_art`, symbol instances are measured by the art of
/// their symbols, otherwise by the square that stands for a symbol.
fn source_node_bounds(n: &Arc<Node>, m: Affine, symbol_art: bool, count: &NestedCount, interrupted: &Cell<bool>) -> Option<Rect> {
    if symbol_art { fitted_node_bounds(n, m, true, count, interrupted) } else { measured_node_bounds(n, m, count, None, interrupted) }
}

/// The bounds of source art that a Repeater fits by its symbols' art, in the Repeater's source
/// frame: named Template sources, and the shapes of a hex grid. Plain art is measured with the
/// symbol art the walk carries. With `drawn_repeats`, as for a hex grid, so are the copies a nested
/// Repeat draws, each where it draws ([`RepeatSpec::drawn_bounds_in`]). Other live art, and nested
/// Repeats without it, use [`measured_node_bounds`].
///
/// Limitation: [`measured_node_bounds`] places the measured box of a Repeat's source at each copy, and
/// turns the box of the Repeat to `m`, so an Envelope measures the Repeats in it that way, as the art
/// of a symbol does. The box of turned copies can be larger than their art, and flipped copies of a
/// Grid can draw past it ([`turned_grid_excess`]).
fn fitted_node_bounds(n: &Arc<Node>, m: Affine, drawn_repeats: bool, count: &NestedCount, interrupted: &Cell<bool>) -> Option<Rect> {
    let n = laid_out(n);
    match &n.kind {
        NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. } | NodeKind::Compound { .. } | NodeKind::Intertwine { .. } => n
            .editing_children()
            .iter()
            .filter(|c| c.visible || !n.is_layer())
            .fold(None, |acc, c| craft_geom::union_opt(acc, fitted_node_bounds(c, m, drawn_repeats, count, interrupted))),
        NodeKind::Blend { children, spec } => {
            let children =
                children.iter().fold(None, |acc, c| craft_geom::union_opt(acc, fitted_node_bounds(c, m, drawn_repeats, count, interrupted)));
            let spine = spec.spine.as_ref().and_then(|s| {
                let mut s = s.clone();
                s.transform(m);
                s.bounds()
            });
            craft_geom::union_opt(children, spine)
        }
        // A clipped Repeater measures as its boundary.
        NodeKind::Repeat(r) if drawn_repeats && !matches!(&r.kind, RepeatKind::Repeater(g) if g.clipped) => r.drawn_bounds_in(m, count, interrupted),
        // The Repeats in a clipping path, as [`measured_node_bounds`] finds them. Live art that clips
        // only in part ([`Node::clips_in_part`]) is measured there, by the shapes it clips by.
        NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. }
            if drawn_repeats && crate::split_clipping_path(children).is_some_and(|(c, _)| !c.holds_clip_overlap()) =>
        {
            clip_objects_of(children).iter().fold(None, |acc, c| {
                let bounds = if c.clips_in_part() {
                    let clip = Node::new(c.id, NodeKind::Group { children: vec![c.clone()], clip: true });
                    measured_node_bounds(&Arc::new(clip), m, count, None, interrupted)
                } else {
                    fitted_node_bounds(c, m, drawn_repeats, count, interrupted)
                };
                craft_geom::union_opt(acc, bounds)
            })
        }
        NodeKind::Repeat(_) | NodeKind::Envelope { .. } | NodeKind::Group { .. } | NodeKind::Layer { .. } => {
            measured_node_bounds(n, m, count, None, interrupted)
        }
        _ if m == Affine::IDENTITY => count.art_bounds(n, interrupted),
        _ => {
            let mut local = (**n).clone();
            local.transform(m, false);
            count.art_bounds(&local, interrupted)
        }
    }
}

/// Retained placements (transforms, or instances that also carry sampled colors), with the
/// layout's count before the copy limit.
struct RepeatPlacements<T = Affine> {
    kept: Vec<T>,
    generated: usize,
    /// Source measured along a Repeater's grid axes during layout.
    grid_source: Option<Rect>,
}

impl<T> Default for RepeatPlacements<T> {
    fn default() -> Self {
        Self { kept: Vec::new(), generated: 0, grid_source: None }
    }
}

#[cfg(test)]
thread_local! {
    static GENERATED_PLACEMENTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Does `a` scale along two perpendicular axes by positive factors, without a turn, a skew or a
/// reflection, and with any translation? Its linear part is symmetric and positive definite. The
/// two off-diagonal terms may differ by up to 1e-9 of the scales, as rounding leaves them when a
/// scale's axes are turned.
pub fn is_stretch(a: Affine) -> bool {
    let [m0, m1, m2, m3, ..] = a.as_coeffs();
    let off = (m1 + m2) / 2.0;
    a.is_finite() && (m1 - m2).abs() <= 1e-9 * (m0 * m3).abs().sqrt() && m0 > 0.0 && m0 * m3 - off * off > 0.0
}

/// Whether `a` is a stretch ([`is_stretch`]) that does more than move ([`only_moves`]).
pub fn is_resizing_stretch(a: Affine) -> bool {
    is_stretch(a) && !only_moves(a)
}

/// Whether `a` moves art without turning, scaling or flipping it: its linear part differs from the identity's
/// by less than 1e-9.
pub(crate) fn only_moves(a: Affine) -> bool {
    let [m0, m1, m2, m3, ..] = a.as_coeffs();
    ![m0 - 1.0, m1, m2, m3 - 1.0].iter().any(|d| d.abs() >= 1e-9)
}

/// Copies of a Repeat that differ only in where they are ([`RepeatSpec::copy_spans`]).
pub(crate) struct CopySpan {
    /// The source they draw, by its place in [`RepeatSpec::repeated`]. `None`: all of them.
    source: Option<usize>,
    /// How they turn, scale and flip the art, without the move after it.
    linear: Affine,
    /// The moves after `linear`, one for each copy.
    moves: Vec<Vec2>,
    /// The box round `moves`, as points.
    offsets: Rect,
}

impl CopySpan {
    /// Do the copies draw source `index`?
    pub(crate) fn draws(&self, index: usize) -> bool {
        self.source.is_none_or(|source| source == index)
    }

    /// How the copies turn, scale and flip the art, without the move after it.
    pub(crate) fn linear(&self) -> Affine {
        self.linear
    }

    /// The move of each copy after [`Self::linear`].
    pub(crate) fn moves(&self) -> &[Vec2] {
        &self.moves
    }

    /// The box round all the copies of art that has the box `art` once it is turned, scaled and flipped.
    pub(crate) fn moved(&self, art: Rect) -> Rect {
        let by = self.offsets;
        Rect::new(art.x0 + by.x0, art.y0 + by.y0, art.x1 + by.x1, art.y1 + by.y1)
    }
}

impl RepeatSpec {
    /// The art each instance copies: the whole source, except a Repeater's boundary.
    pub fn repeated(&self) -> &[Arc<Node>] {
        match self.kind {
            RepeatKind::Repeater(_) => &self.source[..self.source.len().saturating_sub(1)],
            _ => &self.source,
        }
    }

    /// Whether this is a Repeater that clips its copies to its boundary.
    pub(crate) fn clips_copies(&self) -> bool {
        matches!(&self.kind, RepeatKind::Repeater(grid) if grid.clipped)
    }

    /// The art the instances can draw: [`Self::repeated`], without a Template's sources that share
    /// no name with an area. Of several sources with one name a Template draws the first that
    /// measures an area, which only a measurement tells, so all of them count. `doc` names the
    /// symbols of sources without a name of their own.
    pub fn drawn_art(&self, doc: Option<&Document>) -> Cow<'_, [Arc<Node>]> {
        self.drawn_art_in(&NestedCount::new(doc))
    }

    /// [`Self::drawn_art`] with the document of `count`.
    fn drawn_art_in(&self, count: &NestedCount) -> Cow<'_, [Arc<Node>]> {
        match &self.kind {
            RepeatKind::Repeater(grid) if grid.geometry == RepeaterGeometry::Template => {
                let areas = grid.template.as_deref().map_or(&[][..], |template| template.areas());
                let names: HashSet<_> = areas.iter().map(|area| area.name.as_str()).collect();
                Cow::Owned(
                    self.repeated().iter().filter(|node| count.template_name(node).is_some_and(|name| names.contains(name))).cloned().collect(),
                )
            }
            _ => Cow::Borrowed(self.repeated()),
        }
    }

    /// The sources drawn by individual placements and their counts, or `None` if every placement draws the same art.
    pub fn selected_source_counts(&self, doc: Option<&Document>) -> Option<Vec<(&Arc<Node>, usize)>> {
        let selects =
            self.individual_grid().is_some() || matches!(&self.kind, RepeatKind::Repeater(grid) if grid.geometry == RepeaterGeometry::Template);
        if !selects {
            return None;
        }

        let mut counts = vec![0; self.repeated().len()];
        let mut together = 0;
        for placed in self.placed_instances(doc) {
            match placed.source {
                Some(index) => {
                    if let Some(count) = counts.get_mut(index) {
                        *count += 1;
                    }
                }
                None => together += 1,
            }
        }
        let drawn = self.repeated().iter().zip(counts).map(|(source, count)| (source, count + together));
        Some(drawn.filter(|(_, count)| *count > 0).collect())
    }

    /// Whether every copy takes one color, sampled from the Repeater's backdrop, in place of each
    /// visible paint.
    pub fn samples_colors(&self) -> bool {
        use crate::repeater::BackdropMode;
        matches!(&self.kind, RepeatKind::Repeater(g) if g.backdrop.colorizer == BackdropMode::BackdropContent
            || (g.geometry == RepeaterGeometry::Recursion && g.recursion_options.sample_colors))
    }

    /// Whether the copies can be scaled unevenly or sheared.
    pub fn shears_copies(&self) -> bool {
        matches!(&self.kind, RepeatKind::Repeater(g) if turns_shear(g))
    }

    /// [`Self::repeated`] with the kinds of paint its copies have: solid black stands for the color
    /// that a copy samples.
    pub fn repeated_as_painted(&self) -> Cow<'_, [Arc<Node>]> {
        if self.samples_colors() { Cow::Owned(in_one_color(self.repeated())) } else { Cow::Borrowed(self.repeated()) }
    }

    /// The source selected by a placement, or the complete source when it carries no selection.
    pub(crate) fn instance_art(&self, source: Option<usize>) -> &[Arc<Node>] {
        match source {
            Some(index) => self.repeated().get(index).map_or(&[], std::slice::from_ref),
            None => self.repeated(),
        }
    }
    /// A Repeater's boundary, its last source node; none for the other kinds.
    pub fn boundary(&self) -> Option<&Arc<Node>> {
        if matches!(self.kind, RepeatKind::Repeater(_)) { self.source.last() } else { None }
    }

    /// The region the engine saved for the boundary ([`RepeaterGrid::boundary_region`]), for a boundary that is
    /// not a path, compound path or image, whose shape is read from the object.
    fn saved_region<'a>(&self, grid: &'a RepeaterGrid) -> Option<&'a (craft_geom::PathData, FillRule)> {
        let own = matches!(self.boundary()?.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Image(_));
        grid.boundary_region.as_deref().filter(|_| !own)
    }

    /// The boundary's shape before its live shape effects: its path or paths, an image's frame, or the saved
    /// region. `None` for another object without one.
    fn boundary_shape(&self, grid: &RepeaterGrid) -> Option<(craft_geom::PathData, FillRule)> {
        if let Some(region) = self.saved_region(grid) {
            return Some(region.clone());
        }
        let boundary = self.boundary()?;
        if let Some(frame) = boundary.image_frame() {
            return Some((craft_geom::PathData::from_bezpath(&frame), FillRule::NonZero));
        }
        crate::blend::node_path(boundary).map(|(path, rule, _)| (path, rule))
    }

    /// The boundary of a Repeater as a path or compound path, before its live shape effects: type as its letters
    /// and an image as its frame, with the boundary's id, name, opacity and mask. `None` for the other kinds
    /// and for a boundary without a shape.
    pub fn boundary_area(&self) -> Option<Node> {
        let RepeatKind::Repeater(grid) = &self.kind else { return None };
        let boundary = self.boundary()?;
        if matches!(boundary.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
            return Some((**boundary).clone());
        }
        let (path, rule) = self.boundary_shape(grid)?;
        Some(as_area(boundary, path, rule))
    }

    fn layout_outline(&self, grid: &RepeaterGrid) -> Option<(craft_geom::PathData, FillRule)> {
        if !grid.distorted
            && let Some(distortion) = &grid.boundary_distortion
        {
            return distortion.outline.clone();
        }
        self.boundary_shape(grid)
    }

    fn clipping_bounds(&self, grid: &RepeaterGrid) -> Option<Rect> {
        if !grid.distorted
            && let Some(distortion) = &grid.boundary_distortion
        {
            return distortion.outline.as_ref()?.0.bounds();
        }
        if let Some((region, _)) = self.saved_region(grid) {
            return region.bounds();
        }
        self.boundary()?.geometric_bounds()
    }

    /// [`Self::clipping_bounds`] measured in `to_frame`.
    fn clipping_bounds_in(&self, grid: &RepeaterGrid, symbols: &SymbolBoxes<'_>, to_frame: Affine) -> Option<Rect> {
        if to_frame == Affine::IDENTITY {
            return self.clipping_bounds(grid);
        }
        if !grid.distorted
            && let Some(distortion) = &grid.boundary_distortion
        {
            let mut outline = distortion.outline.as_ref()?.0.clone();
            outline.transform(to_frame);
            return outline.bounds();
        }
        if let Some((region, _)) = self.saved_region(grid) {
            let mut region = region.clone();
            region.transform(to_frame);
            return region.bounds();
        }
        self.boundary()?.bounds_in_frame(symbols, to_frame, false)
    }
    pub fn source_bounds(&self) -> Option<Rect> {
        self.budget_source_bounds(&NestedCount::new(None)).0
    }
    /// Where the instances go, counting toward the budget the Repeats in the art of the symbols
    /// of `doc` that instances in the source show (none without a document).
    pub fn transforms(&self, doc: Option<&Document>) -> Vec<Affine> {
        let symbols = doc.map(Document::symbol_boxes);
        self.transforms_in(&NestedCount::new(doc).with_template_symbols(symbols.as_ref()))
    }

    /// Where the instances draw their sources, each with the index in [`Self::repeated`] of the one source that
    /// it draws when the sources are drawn apart ([`Self::draws_sources_apart`]). An instance without an index
    /// draws all of them.
    pub fn transforms_by_source(&self, doc: Option<&Document>) -> Vec<(Affine, Option<usize>)> {
        self.first_transforms_by_source(doc, usize::MAX)
    }

    /// The first `most` of the [`Self::transforms_by_source`]. Only a Repeater lays out the others.
    pub fn first_transforms_by_source(&self, doc: Option<&Document>, most: usize) -> Vec<(Affine, Option<usize>)> {
        self.first_instances(doc, most).into_iter().map(|instance| (instance.transform, instance.source)).collect()
    }

    /// Whether copies can lie at another angle than the sources, other than a mirror image across a
    /// page axis or a diagonal.
    pub fn turns_copies(&self) -> bool {
        match &self.kind {
            RepeatKind::Grid { .. } => false,
            RepeatKind::Mirror { angle, .. } => !keeps_axes(reflect_about(Point::ZERO, *angle)),
            RepeatKind::Radial { .. } => true,
            // As [`Placing::of_copies`] places them.
            RepeatKind::Repeater(grid) if grid.geometry != RepeaterGeometry::Grid => turns_copies(grid) || grid.path_options.rotate_by_path,
            RepeatKind::Repeater(grid) => {
                let f = &grid.flips;
                let flips = f.rows_horizontal || f.columns_horizontal || f.rows_vertical || f.columns_vertical;
                turns_copies(grid) || (flips && !keeps_axes(craft_geom::rotate_deg(grid.angle)))
            }
        }
    }

    /// Whether a copy of this Repeat, or of one in its sources, can turn or flip a Repeat, which then
    /// lays its own copies out again ([`turned_grid_excess`]), past the placed box of the source.
    /// Any Repeat in the sources of a Template counts.
    pub(crate) fn turns_nested_repeats(&self, symbols: &SymbolBoxes<'_>) -> bool {
        let turned = match &self.kind {
            RepeatKind::Grid { flip_rows, flip_cols, .. } => *flip_rows || *flip_cols,
            RepeatKind::Mirror { .. } | RepeatKind::Radial { .. } => true,
            RepeatKind::Repeater(grid) => self.template_layout() || !Placing::of_copies(grid, 1.0).keeps_layout(),
        };
        self.repeated().iter().any(|n| symbols.turns_repeats(n, turned))
    }

    /// How far the paint of the sources reaches past the copies in the frame `to_frame`.
    fn paint_outset(&self, symbols: &SymbolBoxes<'_>, to_frame: Affine) -> f64 {
        let turned = self.turns_copies() || !keeps_axes(to_frame);
        let strokes = crate::live::max_outset_reshaped(self.repeated(), Some(symbols), turned, crate::brush_room::Reshaping::by_repeat(self));
        strokes + self.outlined_letters_past(Some(symbols))
    }

    /// How far the art that print outlined in the source can stand from the box of the objects that this
    /// Repeat measures in its place ([`crate::NodeExtras::laid_out_as`]), stretched as its copies are:
    /// the letters of area type and type on a path can leave the frame or path, also in perspective. 0
    /// for a clipped Repeater, whose copies do not paint past its boundary, and where the copies are
    /// measured by the outlines themselves: with `symbols`, in the layouts that do not place their
    /// sources by box ([`Self::places_sources_by_box`]).
    pub(crate) fn outlined_letters_past(&self, symbols: Option<&SymbolBoxes<'_>>) -> f64 {
        let outlined = self.repeated().iter().any(|n| n.extras().laid_out_as.is_some());
        if !outlined || self.clips_copies() || (symbols.is_some() && !self.places_sources_by_box()) {
            return 0.0;
        }
        // The type that stays live beside the outlined art can leave its frame or path too.
        let past = |n: &Node| outlines_past(n, symbols).max(n.letters_past_bounds(symbols));
        match symbols {
            Some(symbols) => self.reach_of_copies(symbols, past),
            None => self.reach_of_stretched_copies(past),
        }
    }

    /// [`Self::reach_of_copies`] without symbol boxes: the farthest that `reach` measures past a source,
    /// times the most that a copy of a Repeater stretches it.
    pub(crate) fn reach_of_stretched_copies(&self, reach: impl Fn(&Node) -> f64) -> f64 {
        let most = self.repeated().iter().map(|n| reach(n)).fold(0.0, f64::max);
        if most > 0.0 && matches!(self.kind, RepeatKind::Repeater(_)) {
            self.transforms(None).into_iter().map(|t| most * crate::image_quad::max_stretch(t)).fold(most, f64::max)
        } else {
            most
        }
    }

    /// The farthest paint that reaches `reach` past each source ([`Self::repeated`]) can reach past
    /// the copies that draw that source, stretched as [`Self::transforms`] places them. A source that
    /// shows a symbol with 9-slice guides can stretch more than its copies do. When the copies scale
    /// evenly, `reach` measures such a source once more, as large as the largest copy: a cell between
    /// the guides stretches the more, the larger the copy is. It is placed through the guides then,
    /// although the largest copy may not be ([`SLICED_STEP`]), as the smaller ones are. When the copies can
    /// be sheared, it measures the source as each copy stretches it, once for the copies that stretch it
    /// alike. When they stretch it in more than [`MAX_SHEARED_MEASURED`] ways, or it holds a Repeat
    /// itself, it is measured only as large as the largest copy, and the most uneven copy estimates how
    /// much farther the shear takes it ([`uneven_stretch`]). The named symbols of Templates are measured
    /// by `symbols`, so nested symbols keep the boxes it has made.
    pub fn reach_of_copies(&self, symbols: &SymbolBoxes<'_>, reach: impl Fn(&Node) -> f64) -> f64 {
        // Only a Repeater scales its copies. A clipped Repeater measures as its boundary, which its
        // copies do not paint past.
        match &self.kind {
            RepeatKind::Repeater(grid) if grid.clipped => return 0.0,
            RepeatKind::Repeater(_) => {}
            _ => return self.repeated().iter().map(|n| reach(n)).fold(0.0, f64::max),
        }
        use std::ops::ControlFlow::{Break, Continue};
        let holds = |n: &Node, test: &dyn Fn(&Node) -> bool| n.try_walk(&mut |n| if test(n) { Break(()) } else { Continue(()) }).is_break();
        // Whether paint in a source can reach past it: only type does, also in symbol art and as the
        // outlines that print made of it, and an envelope can bend the type of the instances in it.
        let can_reach = |n: &Node| match n.kind {
            NodeKind::Text(_) | NodeKind::Envelope { .. } => true,
            NodeKind::SymbolInstance { .. } => reach(n) > 0.0,
            _ => n.extras().laid_out_as.is_some(),
        };
        // Each source, whether it shows guides, and its reach as it is. `None` for one with guides that
        // holds a Repeat and can reach past itself: measuring it here and below would double the work
        // at each level of Repeats.
        let measure = |source| {
            let guided = symbols.draws_sliced_symbols(source);
            let own = if !guided || !holds(source, &|n| matches!(n.kind, NodeKind::Repeat(_))) {
                Some(reach(source))
            } else {
                (!holds(source, &can_reach)).then_some(0.0)
            };
            (source, guided, own)
        };
        let sources: Vec<(&Node, bool, Option<f64>)> = self.repeated().iter().map(|n| measure(&**n)).collect();
        // Paint that reaches nowhere needs no layout.
        if sources.iter().all(|(_, _, own)| own.is_some_and(|own| own <= 0.0)) {
            return 0.0;
        }
        let count = NestedCount::new(Some(symbols.document())).with_template_symbols(Some(symbols));
        let (bounds, interrupted) = self.budget_source_bounds(count.geometry());
        let placed = self.placed_in(bounds, interrupted, count.geometry(), self.kept(&count, count.nodes(self.repeated()))).unwrap_or_default();
        let shears = self.shears_copies();
        let placed_reach = |index: usize, transform: Affine| {
            let copy = RepeatInstance { transform, center: None, color: None, ordinal: 0, source: Some(index) };
            reach(&self.copy(copy, false))
        };
        // The copies that draw every source, and those of each source, in one pass over them all.
        let mut drawing_all = CopyStretches::default();
        let mut drawing: Vec<CopyStretches> = sources.iter().map(|_| CopyStretches::default()).collect();
        let ways = |guided: bool, own: Option<f64>| shears && guided && own.is_some_and(|own| own > 0.0);
        let any_ways = sources.iter().any(|(_, guided, own)| ways(*guided, *own));
        for copy in &placed.kept {
            match copy.source {
                None => drawing_all.add(copy.transform, any_ways),
                Some(index) => {
                    if let (Some(stretches), Some((_, guided, own))) = (drawing.get_mut(index), sources.get(index)) {
                        stretches.add(copy.transform, ways(*guided, *own));
                    }
                }
            }
        }
        let farthest = |index: usize, measured: &(&Node, bool, Option<f64>), stretches: &CopyStretches| {
            let (source, guided, own) = measured;
            if own.is_some_and(|own| own <= 0.0) {
                return 0.0;
            }
            let stretch = drawing_all.most.max(stretches.most);
            if let (Some(own), false) = (own, guided) {
                return own * stretch;
            }
            // The different ways in which sheared copies stretch the source, when they are few.
            if let Some(own) = own.filter(|own| ways(*guided, Some(*own)) && drawing_all.ways.len() + stretches.ways.len() <= MAX_SHEARED_MEASURED) {
                return drawing_all.ways.iter().chain(&stretches.ways).map(|t| placed_reach(index, *t)).fold(own, f64::max);
            }
            let enlarged = if (drawing_all.resized || stretches.resized) && stretch.is_finite() {
                let size = |steps: f64| stretch * (1.0 + steps * SLICED_STEP);
                let at = |size: f64| placed_reach(index, Affine::scale(size));
                let first = at(size(1.0)).max(own.unwrap_or(0.0));
                // A source that holds a Repeat is measured once here, as the work would double at each
                // level of Repeats.
                let again =
                    !holds(source, &|n| matches!(n.kind, NodeKind::Repeat(_))) && shows_natural_size(symbols, source, size(1.0), |n| reach(n) > 0.0);
                if again { first.max(at(size(2.0))) } else { first }
            } else {
                own.unwrap_or_else(|| reach(source)) * stretch
            };
            enlarged * if shears { drawing_all.uneven.max(stretches.uneven) } else { 1.0 }
        };
        sources.iter().zip(&drawing).enumerate().map(|(index, (measured, stretches))| farthest(index, measured, stretches)).fold(0.0, f64::max)
    }

    fn transforms_in(&self, count: &NestedCount) -> Vec<Affine> {
        let (bounds, interrupted) = self.budget_source_bounds(count.geometry());
        self.laid_out_in(bounds, interrupted, count.geometry(), self.kept(count, count.nodes(self.repeated()))).unwrap_or_default().kept
    }

    /// A Repeater's grid frame: grid coordinates, with the center cell at the origin, to the
    /// document ([`crate::repeater::grid_frame`]). None for the other kinds, and for a boundary
    /// without a shape ([`Self::boundary_area`]) or whose shape has no area.
    pub fn repeater_frame(&self) -> Option<Affine> {
        let RepeatKind::Repeater(grid) = &self.kind else { return None };
        let (path, rule) = self.layout_outline(grid)?;
        crate::repeater::grid_frame(grid, &path.to_bezpath(), rule).map(|(frame, _)| frame)
    }
    /// Source geometry measured in the Repeater's source frame. Clipped nested Repeaters use their
    /// boundary geometry directly, avoiding a second bounding box around document bounds.
    #[cfg(test)]
    fn repeater_source(&self, grid: &RepeaterGrid, bounds: Option<Rect>) -> Option<Rect> {
        self.source_in_frame(grid, bounds, &NestedCount::new(None)).ok().flatten()
    }
    /// The bounds of a Repeater's shapes measured in the source frame of `grid`
    /// ([`RepeaterGrid::source_frame`]), as the Grid layout measures them: by the art of the
    /// symbols that instances show when [`RepeaterGrid::fits_symbol_art`] is true. None when the
    /// shapes have no geometry, or when nested layouts or the art of symbols take more work to
    /// measure than the limits allow.
    pub fn repeater_source_bounds(&self, grid: &RepeaterGrid, doc: &Document) -> Option<Rect> {
        self.source_bounds_with(grid, &doc.symbol_boxes())
    }
    /// [`Self::repeater_source_bounds`], with the measuring work `symbols` has left.
    fn source_bounds_with(&self, grid: &RepeaterGrid, symbols: &SymbolBoxes<'_>) -> Option<Rect> {
        let count = NestedCount::new(None).with_template_symbols(Some(symbols));
        let interrupted = Cell::new(false);
        let measure = |n| source_node_bounds(n, grid.source_frame(), grid.fits_symbol_art(), &count, &interrupted);
        let bounds = self.repeated().iter().fold(None, |acc, n| craft_geom::union_opt(acc, measure(n)));
        // Symbol art measured after the work ran out is an estimate, which can be larger than the art.
        bounds.filter(|_| !interrupted.get() && !symbols.geometric_work_limit_hit())
    }
    /// Whether the layout measures symbol instances in the source by their symbols' art. A hex grid
    /// spaces the drawn shapes evenly; the other layouts keep the square that stands for a symbol.
    fn fits_symbol_art(&self) -> bool {
        matches!(&self.kind, RepeatKind::Repeater(grid) if grid.fits_symbol_art() && grid.geometry == RepeaterGeometry::Grid)
    }
    /// An interrupted walk returns an error even if some source art contributed bounds.
    fn source_in_frame(&self, grid: &RepeaterGrid, bounds: Option<Rect>, count: &NestedCount) -> Result<Option<Rect>, ()> {
        let m = grid.source_frame();
        if bounds.is_none() || m == Affine::IDENTITY {
            return Ok(bounds);
        }
        let interrupted = Cell::new(false);
        self.repeated().iter().try_fold(None, |acc, n| {
            let bounds = source_node_bounds(n, m, self.fits_symbol_art(), count, &interrupted);
            if interrupted.get() { Err(()) } else { Ok(craft_geom::union_opt(acc, bounds)) }
        })
    }
    /// Source bounds for a budget walk, using cached nested layouts and their estimates.
    /// Carry any interruption alongside the bounds, even when other source art contributes a box.
    fn budget_source_bounds(&self, count: &NestedCount) -> (Option<Rect>, bool) {
        let interrupted = Cell::new(false);
        let measure = |n| source_node_bounds(n, Affine::IDENTITY, self.fits_symbol_art(), count, &interrupted);
        let bounds = self.repeated().iter().fold(None, |acc, n| craft_geom::union_opt(acc, measure(n)));
        (bounds, interrupted.get())
    }
    pub fn template_layout(&self) -> bool {
        matches!(&self.kind, RepeatKind::Repeater(grid) if grid.geometry == RepeaterGeometry::Template)
    }

    /// Whether this is a Repeater that draws one source in each copy: a Template, or a Repeater that
    /// draws one of several sources in each cell.
    pub fn draws_sources_apart(&self) -> bool {
        self.template_layout() || self.individual_grid().is_some()
    }

    /// Whether this is a Repeater that places its copies by a box of its sources in which a symbol
    /// instance has the box of its symbol's art: one that draws one source in each copy
    /// ([`Self::draws_sources_apart`]), or one whose cell fits the art of symbols, as a hex grid's
    /// does ([`RepeaterGrid::fits_symbol_art`]).
    pub fn places_sources_by_box(&self) -> bool {
        self.draws_sources_apart() || self.fits_symbol_art()
    }

    /// Whether this is a Template Repeater with a source that one of its areas can place: art with
    /// the area's name and finite, positive width and height along the Repeater's own axes, as the
    /// layout measures it. Also true when the measurement is interrupted, so the sources are not
    /// known.
    pub fn has_template_source(&self, symbols: &SymbolBoxes<'_>) -> bool {
        let count = NestedCount::new(None).with_template_symbols(Some(symbols));
        self.template_sources(&count).is_some_and(|sources| sources.interrupted || sources.tiles.iter().any(|tile| positive(tile.bounds)))
    }

    /// The name of the area in which this Template Repeater can place `node` as a source, by the
    /// rule of [`Self::has_template_source`], and the box of `node` along the Repeater's own axes that
    /// the area fits. The box is `None` when its measurement is interrupted. `node` need not be one of
    /// the Repeater's shapes. `None` when it can't place `node`, or is not a Template Repeater.
    pub fn as_template_source(&self, node: &Arc<Node>, symbols: &SymbolBoxes<'_>) -> Option<(&str, Option<Rect>)> {
        let RepeatKind::Repeater(grid) = &self.kind else { return None };
        let frame = grid.source_frame();
        let template = grid.template.as_deref().filter(|_| self.template_layout() && frame.is_finite())?;
        let count = NestedCount::new(None).with_template_symbols(Some(symbols));
        let name = count.template_name(node)?;
        let area = template.areas().iter().find(|area| area.name == name)?;
        let interrupted = Cell::new(false);
        let bounds = fitted_node_bounds(node, frame, false, &count, &interrupted);
        if interrupted.get() {
            return Some((area.name.as_str(), None));
        }
        bounds.filter(|b| positive(*b)).map(|b| (area.name.as_str(), Some(b)))
    }

    fn template_sources(&self, count: &NestedCount) -> Option<TemplateSources<'_>> {
        self.template_sources_in(self.repeated(), count)
    }

    /// `nodes` as the sources of this Template Repeater.
    fn template_sources_in(&self, nodes: &[Arc<Node>], count: &NestedCount) -> Option<TemplateSources<'_>> {
        let RepeatKind::Repeater(grid) = &self.kind else { return None };
        if grid.geometry != RepeaterGeometry::Template {
            return None;
        }
        let frame = grid.source_frame();
        let Some(template) = grid.template.as_deref().filter(|_| frame.is_finite()) else {
            return Some(TemplateSources { tiles: Vec::new(), to_document: Affine::IDENTITY, interrupted: false });
        };
        let names: HashSet<_> = template.areas().iter().map(|area| area.name.as_str()).collect();
        let interrupted = Cell::new(false);
        let tiles = nodes
            .iter()
            .map(|node| {
                let name = count.template_name(node).and_then(|name| names.get(name).copied()).unwrap_or_default();
                let bounds = if name.is_empty() {
                    None
                } else {
                    // Use the same cached placements when the named source is another Repeater.
                    fitted_node_bounds(node, frame, false, count, &interrupted)
                };
                NamedTile { name, bounds: bounds.filter(|b| b.width() > 0.0 && b.height() > 0.0).unwrap_or(Rect::ZERO) }
            })
            .collect();
        Some(TemplateSources { tiles, to_document: frame.inverse(), interrupted: interrupted.get() })
    }

    /// Whether the source, boundary, and options produce finite copy transforms within the work limit.
    pub fn repeater_fit_valid(&self) -> bool {
        self.repeater_fit_count(None).is_some()
    }

    /// The same check with the actual art of symbols available for Template placement.
    pub fn repeater_fit_valid_with_doc(&self, doc: &Document) -> bool {
        self.repeater_fit_count_with_doc(doc).is_some()
    }

    /// The copy count retained by a valid Repeater layout, up to the layout's copy limit.
    pub fn repeater_fit_count_with_doc(&self, doc: &Document) -> Option<usize> {
        self.repeater_fit_count(Some(&doc.symbol_boxes()))
    }

    fn repeater_fit_count(&self, symbols: Option<&SymbolBoxes<'_>>) -> Option<usize> {
        let RepeatKind::Repeater(grid) = &self.kind else { return Some(0) };
        let count = NestedCount::new(None).with_template_symbols(symbols);
        if let Some(sources) = self.template_sources(&count) {
            if sources.interrupted {
                return None;
            }
            return self.template_placements(grid, &sources, None).map(|copies| copies.len());
        }
        let (bounds, _) = self.budget_source_bounds(&count);
        let source = self.source_in_frame(grid, bounds, &count).ok().flatten()?;
        // The copies of a hex grid fit its cell only by the art itself. The layout can run out of the
        // work to measure it after the cell was fitted, since it measures along the document's axes too.
        // With the hex grid turned off the copies keep no even gap and may fit an estimate, so that a
        // hex grid of art that grew too complex can still be turned off.
        let hex = grid.hex.is_some() && grid.geometry == RepeaterGeometry::Grid;
        if hex && symbols.is_some_and(SymbolBoxes::geometric_work_limit_hit) {
            return None;
        }
        let (path, rule) = self.layout_outline(grid)?;
        crate::repeater::checked_repeater_transforms(grid, source, &path.to_bezpath(), rule).map(|copies| copies.len())
    }

    /// Lay out a Template from its measured named sources. `None` when the layout is refused.
    fn template_placements(
        &self,
        grid: &RepeaterGrid,
        sources: &TemplateSources<'_>,
        charge: Option<&dyn Fn(u64) -> Option<()>>,
    ) -> Option<Vec<RepeatInstance>> {
        let (path, rule) = self.layout_outline(grid)?;
        let source = sources.tiles.iter().map(|source| source.bounds).reduce(|a, b| a.union(b))?;
        crate::repeater::measured_repeater_instances_with_sources(grid, source, &path.to_bezpath(), rule, &sources.tiles, charge)
    }
    /// The transforms the options make for a source measuring `bounds`, before the budget. A
    /// Repeater measures its shapes in its source frame instead.
    #[cfg(test)]
    fn laid_out(&self, bounds: Option<Rect>) -> Vec<Affine> {
        self.laid_out_in(bounds, false, &NestedCount::new(None), self.kind.count()).unwrap_or_default().kept
    }

    /// Retained placements and the layout count before the copy limit. An interrupted
    /// measurement has no placement vector, even when it has enough information for a readout.
    fn laid_out_in(&self, bounds: Option<Rect>, source_interrupted: bool, count: &NestedCount, kept: usize) -> Option<RepeatPlacements> {
        let RepeatPlacements { kept, generated, grid_source } = self.placed_in(bounds, source_interrupted, count, kept)?;
        Some(RepeatPlacements { kept: kept.into_iter().map(|instance| instance.transform).collect(), generated, grid_source })
    }

    /// [`Self::laid_out_in`] with each copy's sampled color.
    fn placed_in(
        &self,
        bounds: Option<Rect>,
        source_interrupted: bool,
        count: &NestedCount,
        kept: usize,
    ) -> Option<RepeatPlacements<RepeatInstance>> {
        let template = self.template_sources(count);
        self.placed_with(bounds, source_interrupted, count, kept, template.as_ref())
    }

    /// [`Self::placed_in`] with a Template's named sources already measured. A Template lays
    /// out each named source by its own bounds, so `bounds` applies only to the other layouts.
    fn placed_with(
        &self,
        bounds: Option<Rect>,
        source_interrupted: bool,
        count: &NestedCount,
        kept: usize,
        template: Option<&TemplateSources<'_>>,
    ) -> Option<RepeatPlacements<RepeatInstance>> {
        match &self.kind {
            RepeatKind::Repeater(grid) => {
                #[cfg(test)]
                tests::SOURCE_LAYOUTS.with(|n| n.set(n.get() + 1));
                let has_shape = |n: &&Arc<Node>| {
                    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Image(_)) || self.saved_region(grid).is_some()
                };
                let Some(boundary) = self.boundary().filter(|_| grid.valid()).filter(has_shape) else {
                    return Some(RepeatPlacements::default());
                };
                if let Some(sources) = template {
                    if sources.interrupted {
                        return None;
                    }
                    count.charge(crate::symbols::geometric_measurement_cost(boundary, true))?;
                    let Some(mut placements) = self.template_placements(grid, sources, count.charge_layout) else {
                        return count.charge(0).map(|()| RepeatPlacements::default());
                    };
                    let generated = placements.len();
                    let _ = count.charge(generated as u64);
                    // Charge a Template copy for the whole source, including artwork it may not select.
                    placements.truncate(kept);
                    return Some(RepeatPlacements { kept: placements, generated, grid_source: None });
                }
                if source_interrupted {
                    return None;
                }
                if bounds.is_none() {
                    return Some(RepeatPlacements::default());
                }
                let source = self.source_in_frame(grid, bounds, count).ok()?;
                // Only the Grid layout scales the source to fit a cell.
                let grid_fits = |b: &Rect| grid.geometry != crate::repeater::RepeaterGeometry::Grid || crate::repeater::fit_scale(grid, *b).is_some();
                let Some(b) = source.filter(grid_fits) else {
                    return Some(RepeatPlacements::default());
                };
                count.charge(crate::symbols::geometric_measurement_cost(boundary, true))?;
                let Some((path, rule)) = self.layout_outline(grid) else { return Some(RepeatPlacements::default()) };
                let Some(mut placements) = crate::repeater::measured_repeater_instances(grid, b, &path.to_bezpath(), rule, count.charge_layout)
                else {
                    return count.charge(0).map(|()| RepeatPlacements::default());
                };
                let generated = placements.len();
                let _ = count.charge(generated as u64);
                placements.truncate(kept);
                Some(RepeatPlacements { kept: placements, generated, grid_source: Some(b) })
            }
            kind => {
                let total = kind.count();
                // A walk that follows the copies falls back to the layout's box when its work runs out,
                // and the result of one that stops is not used. The others estimate from the copies.
                if count.charge(total.min(kept) as u64).is_none() && (count.follows_copies || count.stops_when_refused) {
                    return None;
                }
                let copies = repeat_transform_prefix(kind, bounds, kept);
                #[cfg(test)]
                GENERATED_PLACEMENTS.with(|n| n.set(n.get() + copies.len()));
                let kept = copies
                    .into_iter()
                    .enumerate()
                    .map(|(ordinal, transform)| RepeatInstance { transform, center: None, color: None, ordinal: ordinal as u64, source: None })
                    .collect();
                Some(RepeatPlacements { kept, generated: total, grid_source: None })
            }
        }
    }

    /// [`Self::transforms`] with the source's bounds (as [`Self::source_bounds`] measures them)
    /// already at hand: measuring them again, at every level of nested Repeats, doubles the work.
    #[cfg(test)]
    fn transforms_from(&self, doc: Option<&Document>, bounds: Option<Rect>) -> Vec<Affine> {
        self.instances_from(doc, bounds).into_iter().map(|instance| instance.transform).collect()
    }

    #[cfg(test)]
    fn instances_from(&self, doc: Option<&Document>, bounds: Option<Rect>) -> Vec<RepeatInstance> {
        let symbols = doc.map(Document::symbol_boxes);
        let count = NestedCount::new(doc).with_template_symbols(symbols.as_ref());
        // Each instance draws the Repeats in the source again, so nested ones multiply (a 500 × 500
        // grid of one is 62.5 billion instances): keep the first that fit the budget.
        self.placed_in(bounds, false, count.geometry(), self.kept(&count, count.nodes(self.repeated()))).unwrap_or_default().kept
    }

    /// The instances [`Self::transforms`] places for `doc`, each with its sampled color and, when
    /// the Repeater places its sources one at a time, the source it draws centered on its cell.
    fn placed_instances(&self, doc: Option<&Document>) -> Vec<RepeatInstance> {
        self.first_instances(doc, usize::MAX)
    }

    /// The first `most` of the [`Self::placed_instances`]. Only a Repeater lays out the others.
    fn first_instances(&self, doc: Option<&Document>, most: usize) -> Vec<RepeatInstance> {
        let symbols = doc.map(Document::symbol_boxes);
        let count = NestedCount::new(doc).with_template_symbols(symbols.as_ref());
        let (bounds, interrupted) = self.budget_source_bounds(count.geometry());
        let kept = self.kept(&count, count.nodes(self.repeated())).min(most);
        let placements = self.placed_in(bounds, interrupted, count.geometry(), kept).unwrap_or_default();
        let mut kept = placements.kept;
        if !kept.is_empty()
            && let Some(choices) = self.source_choices(placements.grid_source, count.geometry(), symbols.as_ref())
        {
            for instance in &mut kept {
                (instance.transform, instance.source) = choices.place(instance);
            }
        }
        kept
    }

    /// What the first instance draws, as a group with the ids of the source. A clipped Repeater gives a clip
    /// group of its boundary and that instance. The group is empty when no instance is drawn.
    pub fn first_instance(&self) -> NodeKind {
        let group = self.expand_placed(self.first_instances(None, 1), true, |_| true).and_then(|mut art| art.pop());
        let Some(mut group) = group else { return NodeKind::Group { children: vec![], clip: false } };
        if group.clips()
            && let Some(children) = group.children_mut()
            && let Some(copy) = children.pop()
        {
            children.extend(copy.children().into_iter().flatten().cloned());
        }
        group.kind
    }

    fn individual_grid(&self) -> Option<&RepeaterGrid> {
        let RepeatKind::Repeater(grid) = &self.kind else { return None };
        (grid.geometry != RepeaterGeometry::Template && grid.source_selection != SourceSelection::Together && self.repeated().len() >= 2)
            .then_some(grid)
    }

    fn source_choices(&self, source: Option<Rect>, count: &NestedCount, symbols: Option<&SymbolBoxes<'_>>) -> Option<SourceChoices<'_>> {
        let grid = self.individual_grid()?;
        Some(SourceChoices::new(grid, source?, self.individual_boxes(grid, self.fits_symbol_art(), count, symbols)))
    }

    /// The work of fitting the sources that an area of a Template names, which measures them in the
    /// Template's axes ([`Self::template_sources`]). 0 for the other layouts.
    fn template_fitting_cost(&self, doc: &Document) -> u64 {
        let RepeatKind::Repeater(grid) = &self.kind else { return 0 };
        if !self.template_layout() {
            return 0;
        }
        let names: HashSet<_> = grid.template.as_deref().map(|t| t.areas().iter().map(|area| area.name.as_str()).collect()).unwrap_or_default();
        self.repeated()
            .iter()
            .filter(|node| template_name_in(node, Some(doc)).is_some_and(|name| names.contains(name)))
            .fold(0_u64, |work, node| work.saturating_add(crate::symbols::geometric_measurement_cost(node, true)))
    }

    /// The work of measuring each source on its own to center its copies ([`Self::individual_boxes`]).
    fn source_choices_cost(&self) -> u64 {
        self.repeated().iter().fold(0_u64, |work, n| work.saturating_add(crate::symbols::geometric_measurement_cost(n, true)))
    }

    /// Each source's boxes, with symbol instances measured by their art when `symbols` is given. With
    /// `symbol_art`, or without `symbols`, they are measured in the walk of `count`
    /// ([`source_node_bounds`]), so a hex grid centers each source by the box that its cell fits.
    fn individual_boxes(
        &self,
        grid: &RepeaterGrid,
        symbol_art: bool,
        count: &NestedCount,
        symbols: Option<&SymbolBoxes<'_>>,
    ) -> Vec<Option<SourceBox>> {
        let frame = grid.source_frame();
        let measure = |node: &Arc<Node>, to: Affine| match symbols {
            Some(symbols) if !symbol_art => node.bounds_in_frame(symbols, to, false),
            _ => source_node_bounds(node, to, symbol_art, count, &Cell::new(false)),
        };
        self.repeated()
            .iter()
            .map(|node| {
                let node = laid_out(node);
                let bounds = measure(node, Affine::IDENTITY)?;
                let framed = if frame == Affine::IDENTITY { Some(bounds) } else { measure(node, frame) };
                Some(SourceBox { bounds, framed })
            })
            .collect()
    }
    /// How many instances the options budget. Repeater sources must have size; eligibility
    /// reuses nested costs collected in the same geometry budget walk.
    #[cfg(test)]
    fn count(&self) -> usize {
        self.count_from(&NestedCount::new(None))
    }
    fn count_from(&self, count: &NestedCount) -> usize {
        match &self.kind {
            RepeatKind::Repeater(_) => {
                #[cfg(test)]
                tests::BUDGET_LAYOUTS.with(|n| n.set(n.get() + 1));
                self.measured_layout(count.geometry()).placement_count
            }
            _ => self.kind.count(),
        }
    }
    /// How many of its instances this Repeat keeps when its source costs `nested`, plus one
    /// group per instance: as many as fit
    /// in [`MAX_REPEAT_INSTANCES`] and [`MAX_REPEAT_COPIES`], at least one (a Repeater keeps none
    /// when its options make none).
    fn kept(&self, count: &NestedCount, nested: Cost) -> usize {
        let floor = usize::from(!matches!(self.kind, RepeatKind::Repeater(_)));
        // A clipped Repeater copies its boundary and the Repeat and clip groups once, before any
        // copy. The boundary is counted with `count`, sharing its cached costs as [`Self::in_all`] does.
        let fixed = match (&self.kind, self.boundary()) {
            (RepeatKind::Repeater(g), Some(b)) if g.clipped => clip_cost(count, b).copies.saturating_add(2),
            _ => 0,
        };
        let copies = MAX_REPEAT_COPIES.saturating_sub(fixed);
        self.kind.count().min(MAX_REPEAT_INSTANCES / nested.instances.max(1)).min(copies / nested.copies.saturating_add(1)).max(floor)
    }
    /// How many instances this Repeat draws ([`Self::transforms`] for `doc`): as many as its
    /// options make, fewer when the Repeats in its source would take it past
    /// [`MAX_REPEAT_INSTANCES`], or the copies of its source past [`MAX_REPEAT_COPIES`].
    pub fn instances(&self, doc: Option<&Document>) -> usize {
        let symbols = doc.map(Document::symbol_boxes);
        let count = NestedCount::new(doc).with_template_symbols(symbols.as_ref());
        match self.kind {
            RepeatKind::Repeater(_) => self.measured_layout(count.geometry()).placement_count.min(self.kept(&count, count.nodes(self.repeated()))),
            _ => self.kept(&count, count.nodes(self.repeated())).min(self.kind.count()),
        }
    }

    /// Instances made and nodes copied in all, those of the Repeats nested in the source included.
    fn in_all(&self, count: &NestedCount) -> Cost {
        let key = self as *const Self as usize;
        if let Some(cost) = count.repeat_costs.borrow().get(&key).copied() {
            return cost;
        }
        let nested = count.nodes(self.repeated());
        let kept = self.kept(count, nested).min(self.count_from(count));
        let mut cost = Cost {
            instances: kept.saturating_mul(nested.instances.max(1)),
            copies: kept.saturating_mul(nested.copies.saturating_add(1)).saturating_add(1),
        };
        if kept > 0
            && matches!(&self.kind, RepeatKind::Repeater(g) if g.clipped)
            && let Some(boundary) = self.boundary()
        {
            cost = cost.plus(clip_cost(count, boundary)).plus(Cost { instances: 0, copies: 1 });
        }
        count.repeat_costs.borrow_mut().insert(key, cost);
        cost
    }
    /// One placed copy of the repeated art.
    fn copy(&self, instance: RepeatInstance, keep_source_ids: bool) -> Node {
        #[cfg(test)]
        tests::COPIES_MADE.with(|n| n.set(n.get() + 1));
        let paint = instance.color.map(|rgb| {
            let rgb = rgb.map(|value| f32::from(value) / 255.0);
            let lab = vectorcraft_color::cms::lab::srgb_to_lab(rgb);
            Paint::solid(Color::lab(lab.l, lab.a, lab.b))
        });
        let children = self
            .instance_art(instance.source)
            .iter()
            .map(|s| {
                let mut n = (**s).clone();
                place_art(&mut n, instance.transform, false);
                if let Some(own) = crate::placed_document::laid_out_space(s) {
                    crate::placed_document::keep_laid_out_space(&mut n, &own);
                }
                if let Some(paint) = &paint {
                    color_repeat_copy(&mut n, paint);
                }
                if !keep_source_ids {
                    zero_ids(&mut n);
                }
                Arc::new(n)
            })
            .collect();
        Node::group(NodeId(0), children)
    }
    /// Evaluated instances: one group of the (transformed) source per instance (ids 0), as many
    /// as [`Self::transforms`] keeps for `doc`. A clipped Repeater gives one clip group instead:
    /// its boundary, unpainted, clipping the copies.
    pub fn expand(&self, doc: Option<&Document>) -> Vec<Node> {
        self.expand_measured(doc, &|n| crate::live::drawn_anchors(n, &HashSet::new()), None)
    }

    /// [`Self::expand`] with the copies there is room for ([`crate::live::with_copy_room`]), each of
    /// the anchors that `held` counts in its source. With `reserve`, the cost of the output is
    /// reserved before any source art is cloned, and a refusal gives no art.
    pub(crate) fn expand_measured(
        &self,
        doc: Option<&Document>,
        held: &dyn Fn(&Node) -> usize,
        reserve: Option<&dyn Fn(usize) -> bool>,
    ) -> Vec<Node> {
        let instances = self.in_copy_room(self.placed_instances(doc), held);
        match reserve {
            Some(reserve) => self.expand_placed_bounded(instances, false, reserve),
            None => self.expand_placed(instances, false, |_| true),
        }
        .unwrap_or_default()
    }

    /// The same expansion, reserving the cost of its output before cloning any source art.
    pub(crate) fn expand_bounded(&self, doc: Option<&Document>, keep_source_ids: bool, reserve: impl FnOnce(usize) -> bool) -> Option<Vec<Node>> {
        self.expand_placed_bounded(self.placed_instances(doc), keep_source_ids, reserve)
    }

    /// [`Self::expand_bounded`], keeping source ids, with each copy drawing `drawn` in place of the
    /// repeated art ([`Self::repeated`]), one node for each source in the same order. The layout
    /// still measures the repeated art, so every copy is placed as in the plain expansion.
    pub(crate) fn expand_drawing_bounded(
        &self,
        doc: Option<&Document>,
        drawn: Vec<Arc<Node>>,
        reserve: impl FnOnce(usize) -> bool,
    ) -> Option<Vec<Node>> {
        let source = drawn.into_iter().chain(self.boundary().cloned()).collect();
        Self { kind: self.kind.clone(), source }.expand_placed_bounded(self.placed_instances(doc), true, reserve)
    }

    /// [`Self::expand_placed`], reserving the cost of its output before cloning any source art.
    fn expand_placed_bounded(&self, instances: Vec<RepeatInstance>, keep_source_ids: bool, reserve: impl FnOnce(usize) -> bool) -> Option<Vec<Node>> {
        self.expand_placed(instances, keep_source_ids, |instances| {
            if instances.is_empty() {
                return true;
            }
            // Each copy is a group of the source it places, or of every source.
            let sources: Vec<usize> = self.repeated().iter().map(|node| crate::live::placement_size(node)).collect();
            let every = sources.iter().fold(1usize, |count, source| count.saturating_add(*source));
            let copies = instances.iter().fold(0usize, |total, instance| {
                let copy = instance.source.map_or(every, |index| sources.get(index).map_or(1, |source| source.saturating_add(1)));
                total.saturating_add(copy)
            });
            // The clip path and its group. The boundary, compound or not, becomes one path that
            // keeps only its own opacity mask ([`Self::expand_placed`]).
            let clipping = match (&self.kind, self.boundary()) {
                (RepeatKind::Repeater(g), Some(b)) if g.clipped => {
                    let mask = b.extras().mask.as_ref().map_or(0, |m| crate::live::placement_size(&m.art));
                    // The reshaped outline of the boundary, or its saved region, replaces its paths.
                    let reshaped = if g.distorted { None } else { g.boundary_distortion.as_ref().and_then(|d| d.outline.as_ref()) };
                    let reshaped = reshaped.or_else(|| self.saved_region(g));
                    let mut anchors = crate::intertwine::area_anchors(b);
                    if crate::live::placement_counts_anchors() {
                        let mut add = |count: usize| anchors = anchors.saturating_add(count);
                        match (reshaped, &b.kind) {
                            (Some((path, _)), _) => add(path.anchor_count()),
                            // An image clips by the corners of its frame.
                            (None, NodeKind::Image(_)) => add(4),
                            // The one path of a compound boundary has no uncut outlines of its members.
                            (None, NodeKind::Compound { .. }) => b.walk(&mut |c| add(c.path_data().map_or(0, |path| path.anchor_count()))),
                            // A path keeps its live shape with the uncut outline.
                            (None, _) => b.walk(&mut |c| add(c.own_anchors())),
                        }
                    }
                    mask.saturating_add(anchors).saturating_add(2)
                }
                _ => 0,
            };
            // The group that carries the boundary's distortion effects; a clipped Repeater's clip
            // group carries them itself.
            let distortion = usize::from(self.distortion_effects().is_some_and(|(clipped, _)| !clipped));
            reserve(copies.saturating_add(clipping).saturating_add(distortion))
        })
    }

    /// The `instances` whose copies there is room for ([`crate::live::with_copy_room`]): the first
    /// that draws the source, or each source placed on its own, is no copy and always stays. A copy of
    /// a source takes the anchors that `held` counts in it, in the one color of a copy that samples its
    /// color: such a copy has no gradients.
    fn in_copy_room(&self, mut instances: Vec<RepeatInstance>, held: &dyn Fn(&Node) -> usize) -> Vec<RepeatInstance> {
        if !crate::live::copy_room_limited() {
            return instances;
        }
        // Each source is counted for its first copy, once for all of them, and once more in one color. A
        // source that no copy draws isn't counted, as counting takes from the room that measuring art has.
        let repeated = self.repeated();
        let counts: Vec<std::cell::OnceCell<usize>> = vec![std::cell::OnceCell::new(); repeated.len()];
        let colored = counts.clone();
        let source_anchors = |index: usize, in_color: bool| {
            let counts = if in_color { &colored } else { &counts };
            let count = |n: &Arc<Node>| {
                if in_color { in_one_color(std::slice::from_ref(n)).iter().fold(0, |all: usize, n| all.saturating_add(held(n))) } else { held(n) }
            };
            counts.get(index).zip(repeated.get(index)).map_or(0, |(counted, n)| *counted.get_or_init(|| count(n)))
        };
        let anchors_of = |instance: &RepeatInstance| {
            let source_anchors = |index| source_anchors(index, instance.color.is_some());
            let every = || (0..repeated.len()).fold(0, |all: usize, index| all.saturating_add(source_anchors(index)));
            instance.source.map_or_else(every, source_anchors)
        };
        // The first instance around a circle is drawn last with Reverse Overlap on.
        let reversed = matches!(&self.kind, RepeatKind::Radial { reverse_overlap: true, .. });
        if reversed {
            instances.reverse();
        }
        let mut drawn = HashSet::new();
        instances.retain(|instance| drawn.insert(instance.source) || crate::live::take_copy(|| anchors_of(instance)));
        if reversed {
            instances.reverse();
        }
        instances
    }

    /// The source copied to each of `instances`; `None` when they do not fit.
    fn expand_placed(
        &self,
        instances: Vec<RepeatInstance>,
        keep_source_ids: bool,
        fits: impl FnOnce(&[RepeatInstance]) -> bool,
    ) -> Option<Vec<Node>> {
        if !fits(&instances) {
            return None;
        }
        // The copies are placed, so the objects that the layout measured are not copied with the art.
        let mut plain = None;
        if self.repeated().iter().any(|n| n.extras().laid_out_as.is_some()) {
            let art: &mut Self = plain.insert(self.clone());
            for n in art.source.iter_mut().filter(|n| n.extras().laid_out_as.is_some()) {
                Arc::make_mut(n).extras_mut().laid_out_as = None;
            }
        }
        let drawn = plain.as_ref().unwrap_or(self);
        let copies: Vec<Node> = instances.into_iter().map(|instance| drawn.copy(instance, keep_source_ids)).collect();
        let mut art = match (&self.kind, self.boundary()) {
            (RepeatKind::Repeater(g), Some(b)) if g.clipped && !copies.is_empty() => {
                let outline = if g.distorted { None } else { g.boundary_distortion.as_ref().and_then(|d| d.outline.clone()) };
                let clip_path = match (&b.kind, outline) {
                    // Without Distorted, the layout fills the reshaped boundary, so the copies
                    // clip to that outline.
                    (_, Some(reshaped)) => Some(reshaped),
                    // A compound boundary clips as one path with the member paths and fill rule
                    // the layout reads, so no member paint or effect changes the clipped region.
                    (NodeKind::Compound { .. }, None) => crate::blend::node_path(b).map(|(path, rule, _)| (path, rule)),
                    // A path keeps its live shape, so the expanded clip stays editable.
                    (NodeKind::Path { .. }, None) => None,
                    // Type clips as its letters and an image as its frame, the region the layout fills.
                    _ => self.boundary_shape(g),
                };
                // The clip keeps the boundary's name and other attributes.
                let mut clip = match clip_path {
                    Some((path, rule)) => as_area(b, path, rule),
                    None => (**b).clone(),
                };
                if !keep_source_ids {
                    zero_ids(&mut clip);
                }
                clip.appearance = crate::Appearance::basic(Paint::None, Paint::None, 0.0).into();
                clip.set_clipping_path(true);
                let children = std::iter::once(clip).chain(copies).map(Arc::new).collect();
                vec![Node::new(NodeId(0), NodeKind::Group { children, clip: true })]
            }
            _ => copies,
        };
        if !art.is_empty()
            && let Some((clipped, effects)) = self.distortion_effects()
        {
            let mut group = if clipped { art.remove(0) } else { Node::group(NodeId(0), art.drain(..).map(Arc::new).collect()) };
            group.appearance.effects.clone_from(effects);
            art.push(group);
        }
        Some(art)
    }

    /// With Distorted on, the boundary's object-level shape effects, which the expanded copies
    /// take as one group, and whether that group is the clip group.
    fn distortion_effects(&self) -> Option<(bool, &Vec<crate::Effect>)> {
        let RepeatKind::Repeater(grid) = &self.kind else { return None };
        let distortion = grid.boundary_distortion.as_deref().filter(|_| grid.distorted)?;
        (!distortion.effects.is_empty()).then_some((grid.clipped, &distortion.effects))
    }

    /// Whether the boundary's distortion effects apply to the expanded copies as one group.
    pub fn distorted(&self) -> bool {
        self.distortion_effects().is_some()
    }

    /// Whether Expand turns the one group of the expanded copies into the Repeater itself: a
    /// clipped Repeater's clip group, or the group that carries the boundary's distortion effects.
    /// Drawing gives that group the Repeater's id too, so Random in a Transform effect takes the
    /// same seed live and expanded.
    pub fn expands_to_one_group(&self) -> bool {
        matches!(&self.kind, RepeatKind::Repeater(grid) if grid.clipped) || self.distorted()
    }
    /// Geometric bounds of all instances ([`Self::transforms`] for `doc`).
    pub fn bounds(&self, doc: Option<&Document>) -> Option<Rect> {
        match doc {
            None => self.measured_layout(&NestedCount::new(None)).bounds,
            Some(doc) if self.template_layout() => self.template_bounds(&doc.symbol_boxes(), Affine::IDENTITY, 0.0),
            Some(doc) => {
                // Copies draw the authored artwork of symbol instances, not the layout's
                // placeholder squares. Source without instances keeps the shared layout walk.
                let symbols = doc.symbol_boxes();
                let mut instances = false;
                for n in self.repeated() {
                    n.walk(&mut |c| instances |= matches!(c.kind, NodeKind::SymbolInstance { .. }) || c.extras().laid_out_as.is_some());
                }
                let authored = || self.repeated().iter().filter_map(|n| n.geometric_bounds_with(&symbols)).reduce(|a, b| a.union(b));
                self.copies_bounds(|| if instances { authored() } else { self.source_bounds() }, &symbols)
            }
        }
    }

    /// A Template's laid out copies, with the named sources measured once for both layout and
    /// bounds. The symbol boxes are shared with the enclosing walk, including when it visits a
    /// nested Template or symbol. `None` too when `symbols` charge for layouts and run out of work.
    fn template_copies(&self, symbols: &SymbolBoxes<'_>) -> Option<(TemplateSources<'_>, Vec<RepeatInstance>)> {
        let charge = |work| symbols.charge_repeat_measurement(work);
        let count = NestedCount::with_charge(Some(symbols.document()), symbols.charges_layouts().then_some(&charge))
            .with_template_symbols(Some(symbols))
            .stopping_when_refused();
        self.template_copies_in(&count)
    }

    /// [`Self::template_copies`] with nested layouts counted by `count`.
    fn template_copies_in(&self, count: &NestedCount) -> Option<(TemplateSources<'_>, Vec<RepeatInstance>)> {
        let sources = self.template_sources(count.geometry())?;
        let kept = self.kept(count, count.nodes(self.repeated()));
        let instances = self.placed_with(None, false, count.geometry(), kept, Some(&sources))?.kept;
        Some((sources, instances))
    }

    /// The bounds of a Template's copies in `to_frame`. Each copy draws one named source, so each
    /// fitted box is measured on its own; unclipped boxes grow by `pad` on every side. A clipped
    /// Template with at least one copy measures as its boundary.
    pub(crate) fn template_bounds(&self, symbols: &SymbolBoxes<'_>, to_frame: Affine, pad: f64) -> Option<Rect> {
        let (sources, instances) = self.template_copies(symbols)?;
        if instances.is_empty() {
            return None;
        }
        if let RepeatKind::Repeater(grid) = &self.kind
            && grid.clipped
        {
            return self.clipping_bounds_in(grid, symbols, to_frame);
        }
        fitted_boxes(&sources, &instances, to_frame, |_| (pad, pad))
    }

    /// A Template's copies measured by the artwork each one draws, in `to_frame`. A clipped
    /// Template with at least one copy measures as its boundary. Copies of one source that differ
    /// only by translation (and, for `visual`, share a sampled color) are measured once. The copies
    /// are laid out with the symbol boxes [`Self::expand`] uses, so they are the copies it draws.
    /// Nested layouts and copies are charged to the shared measurement allowance. When it runs
    /// out, the fitted boxes of [`Self::template_bounds`], grown by how far the layouts nested in the
    /// sources can reach past them, are the estimate, or before the layout finishes,
    /// [`Self::interrupted_repeater_bounds`]. Symbol boxes that do not measure exact geometry
    /// measure the fitted boxes.
    fn template_bounds_in_frame(&self, symbols: &SymbolBoxes<'_>, to_frame: Affine, visual: bool) -> Option<Rect> {
        let pad = || if visual { self.paint_outset(symbols, to_frame) } else { 0.0 };
        if !symbols.measures_exact_geometry() {
            return self.template_bounds(symbols, to_frame, pad());
        }
        let RepeatKind::Repeater(grid) = &self.kind else { return None };
        // The kept boxes share the symbol art measured for layout with the other Templates measured
        // on this thread, except in a measurement made apart.
        let layout = symbols.layout_boxes();
        let charge = |work| symbols.charge_repeat_measurement(work);
        let count =
            NestedCount::with_charge(Some(symbols.document()), Some(&charge)).with_template_symbols(Some(&*layout)).taking_work_from(Some(symbols));
        if symbols.charge_repeat_measurement(self.template_fitting_cost(symbols.document())).is_none() {
            return self.interrupted_repeater_bounds(to_frame, pad, &count);
        }
        let Some((sources, instances)) = self.template_copies_in(&count) else {
            return if symbols.geometric_work_limit_hit() { self.interrupted_repeater_bounds(to_frame, pad, &count) } else { None };
        };
        if instances.is_empty() {
            return None;
        }
        if grid.clipped {
            return self.clipping_bounds_in(grid, symbols, to_frame);
        }
        let estimate = || {
            let mut placed: HashMap<_, Vec<Affine>> = HashMap::new();
            for instance in &instances {
                placed.entry(instance.source).or_default().push(instance.transform);
            }
            // Each copy grows by the reach of the one source it draws.
            let mut memo = ReachMemo::default();
            let reaches: HashMap<_, _> = placed
                .into_iter()
                .map(|(source, transforms)| {
                    let art = self.instance_art(source);
                    let (least, most) = scale_range(&transforms);
                    let reach = clamped_grid_reach(art, least, most, &count, &mut memo);
                    (source, (excess_of_copies(art, &transforms, count.geometry()), reach))
                })
                .collect();
            let (frame, pad) = (Placing::of(to_frame), pad());
            let grown = |instance: &RepeatInstance| {
                let (x, y) = reaches.get(&instance.source).map_or((0.0, 0.0), |(excess, reach)| {
                    let (x, y) = excess(instance.transform);
                    frame.reach(x + reach, y + reach)
                });
                (x + pad, y + pad)
            };
            // The nested layouts' reach can overflow while the copies draw at finite coordinates.
            let placed = fitted_boxes(&sources, &instances, to_frame, |_| (pad, pad))?;
            fitted_boxes(&sources, &instances, to_frame, grown).and_then(|estimate| finite_estimate(estimate, placed)).or(Some(placed))
        };
        if symbols.geometric_work_limit_hit() {
            return estimate();
        }
        let mut measured = HashMap::new();
        let mut bounds = None;
        for instance in &instances {
            let [a, b, c, d, x, y] = instance.transform.as_coeffs();
            let linear = [a, b, c, d];
            // A sampled color replaces the copy's paints, which can change what it draws past its outline.
            let color = if visual { instance.color } else { None };
            let copy = measured.entry((instance.source, linear.map(f64::to_bits), color)).or_insert_with(|| {
                let work = self
                    .instance_art(instance.source)
                    .iter()
                    .fold(0_u64, |work, node| work.saturating_add(crate::symbols::copy_measurement_cost(node, symbols.measures_exact_geometry())));
                symbols.charge_repeat_measurement(work)?;
                let placed = self.copy(RepeatInstance { transform: Affine::new([a, b, c, d, 0.0, 0.0]), color, ..*instance }, false);
                placed.bounds_in_frame(symbols, to_frame, visual)
            });
            if symbols.geometric_work_limit_hit() {
                return estimate();
            }
            let offset = to_frame * Point::new(x, y) - to_frame * Point::ZERO;
            let mut copy = copy.map(|b| b + offset);
            if copy.is_some_and(|b| !b.is_finite()) {
                copy = self.placed_copy_bounds(RepeatInstance { color, ..*instance }, symbols, to_frame, visual);
                if symbols.geometric_work_limit_hit() {
                    return estimate();
                }
            }
            bounds = craft_geom::union_opt(bounds, copy);
        }
        bounds
    }

    /// The bounds in `to_frame` of the copy at `instance`, measured where it draws. Measuring one
    /// source or copy and moving its box to the others can overflow on the way, although the
    /// copies draw at finite coordinates. Charged to the shared measurement allowance: `None` when
    /// it runs out.
    fn placed_copy_bounds(&self, instance: RepeatInstance, symbols: &SymbolBoxes<'_>, to_frame: Affine, visual: bool) -> Option<Rect> {
        let art = self.instance_art(instance.source);
        let work = art.iter().fold(0_u64, |work, node| work.saturating_add(crate::symbols::copy_measurement_cost(node, true)));
        symbols.charge_repeat_measurement(work)?;
        self.copy(instance, false).bounds_in_frame(symbols, to_frame, visual)
    }

    /// The bounds of all instances of a source measuring `source`, each placed by its transform
    /// ([`Self::transforms`] for the document of `symbols`). A clipped Repeater with at least one
    /// copy measures as its clipping outline's geometric bounds, matching its expanded clip group;
    /// without copies, `None`. A Repeater that places its sources one at a time measures each
    /// placed source by its own box instead, and one with a hex grid measures the source as its cell
    /// fits it, so `source` is only read for the other layouts.
    ///
    /// When `symbols` charge for layouts, the layout takes their work. `None` once it ran out
    /// ([`SymbolBoxes::charging_layout`]).
    pub(crate) fn copies_bounds(&self, source: impl FnOnce() -> Option<Rect>, symbols: &SymbolBoxes<'_>) -> Option<Rect> {
        let charge = |work| symbols.charge_repeat_measurement(work);
        let charges = symbols.charges_layouts();
        let ran_out = || charges && symbols.geometric_work_limit_hit();
        if ran_out() {
            return None;
        }
        let count = NestedCount::with_charge(Some(symbols.document()), charges.then_some(&charge))
            .with_template_symbols(Some(symbols))
            .stopping_when_refused();
        if self.individual_grid().is_some_and(|grid| !grid.clipped) {
            let (bounds, interrupted) = self.budget_source_bounds(count.geometry());
            let kept = self.kept(&count, count.nodes(self.repeated()));
            let placements = self.placed_in(bounds, interrupted, count.geometry(), kept)?;
            if placements.kept.is_empty() {
                return None;
            }
            let choices = self.source_choices(placements.grid_source, count.geometry(), Some(symbols))?;
            return choices.placements(&placements.kept).fold(None, |acc, (m, index)| {
                let copy = choices.bounds(index).map(|b| m.transform_rect_bbox(b));
                craft_geom::union_opt(acc, copy)
            });
        }
        let transforms = self.transforms_in(&count);
        if transforms.is_empty() || ran_out() {
            return None;
        }
        // A clipped Repeater measures as its outline, so its source is not measured.
        let clipped = matches!(&self.kind, RepeatKind::Repeater(g) if g.clipped);
        let source = if clipped {
            Rect::ZERO
        } else if self.fits_symbol_art() {
            // The box that the copies were sized and centered by.
            self.budget_source_bounds(count.geometry()).0?
        } else {
            source()?
        };
        self.placed_boxes(source, &transforms)
    }

    /// The bounds of all instances. For the copies that only move and evenly scale a source, the
    /// source is measured once with `symbols` and its box placed by each copy's transform. A copy
    /// that turns, flips or stretches the source is measured as it is placed, since a Grid in it lays
    /// its tiles out again. So is a copy that shrinks a Grid whose tiles could then keep the minimum
    /// pitch ([`shrunk_grid_reach`]). Once the work for that runs out
    /// ([`SymbolBoxes::charge_placed_copy`]), such a copy has the box of the placed source box, grown by
    /// how far the Grids can reach past it. The copies are laid out as [`Self::unclipped_copy_reach`]
    /// does, so what envelopes draw past their surfaces does not move them. A clipped Repeater
    /// measures as in [`Self::copies_bounds`].
    pub(crate) fn drawn_copies_bounds(&self, symbols: &SymbolBoxes<'_>) -> Option<Rect> {
        let layout = symbols.unmeasured();
        if matches!(&self.kind, RepeatKind::Repeater(g) if g.clipped) {
            return if self.template_layout() { self.template_bounds(&layout, Affine::IDENTITY, 0.0) } else { self.copies_bounds(|| None, &layout) };
        }
        // The art is a part of the repeat's sources, so its place among them names it.
        let (mut boxes, mut works) = (HashMap::new(), HashMap::new());
        let mut shrunk = HashMap::new();
        let mut estimate = None;
        self.unclipped_copy_reach(symbols, |art, m| {
            let key = (art.as_ptr(), art.len());
            let placing = Placing::of(m);
            let relaid = !placing.keeps_layout();
            let past = shrinking_scale(m)
                .map_or(0.0, |least| *shrunk.entry((key, least.to_bits())).or_insert_with(|| shrunk_grid_reach(art, least, symbols)));
            let mut work = || *works.entry(key).or_insert_with(|| placed_copy_work(art, symbols));
            // A copy that only shrinks leaves the work it does not fit in to the turned copies.
            if (relaid && symbols.charge_placed_copy(work())) || (!relaid && past > 0.0 && symbols.charge_shrunk_copy(work())) {
                return art.iter().fold(None, |acc, n| craft_geom::union_opt(acc, placed_copy(n, m, false).geometric(Some(symbols))));
            }
            let measure = || art.iter().fold(None, |acc, n| craft_geom::union_opt(acc, n.geometric(Some(symbols))));
            let source: Option<Rect> = *boxes.entry(key).or_insert_with(measure);
            let placed = m.transform_rect_bbox(source?);
            if !relaid {
                return if past > 0.0 { finite_estimate(placed.inflate(past, past), placed).or(Some(placed)) } else { Some(placed) };
            }
            let count = estimate.get_or_insert_with(|| NestedCount::new(Some(symbols.document())).with_template_symbols(Some(&layout)));
            // The art is walked for one unit bound of each kind, however many copies there are.
            let (unit, scale) = placing.unit();
            let (x, y) = turned_grid_excess(art, unit, count.geometry());
            finite_estimate(placed.inflate(x * scale + past, y * scale + past), placed).or(Some(placed))
        })
    }

    fn placed_boxes(&self, source: Rect, transforms: &[Affine]) -> Option<Rect> {
        if let RepeatKind::Repeater(g) = &self.kind
            && g.clipped
        {
            return (!transforms.is_empty()).then(|| self.clipping_bounds(g)).flatten();
        }
        transforms.iter().map(|m| m.transform_rect_bbox(source)).reduce(|a, b| a.union(b))
    }

    /// Reach of the actual placements without clipping the copies to the boundary.
    /// Measure each source and linear transform once, then move its box to each cell. The copies are
    /// laid out with boxes of their own, whose measuring work nothing measured before has used, as
    /// [`Self::expand`] lays them out.
    pub(crate) fn unclipped_copy_reach(&self, symbols: &SymbolBoxes<'_>, reach: impl FnMut(&[Arc<Node>], Affine) -> Option<Rect>) -> Option<Rect> {
        self.copy_reach(symbols, None, reach)
    }

    /// [`Self::unclipped_copy_reach`], with the layout charged to the work left in `symbols` when they
    /// measure exactly. `None` when the layout stops for lack of it, without measuring the copies.
    pub(crate) fn charged_copy_reach(&self, symbols: &SymbolBoxes<'_>, reach: impl FnMut(&[Arc<Node>], Affine) -> Option<Rect>) -> Option<Rect> {
        let charge = |work| symbols.charge_repeat_measurement(work);
        self.copy_reach(symbols, symbols.measures_exact_geometry().then_some(&charge), reach)
    }

    /// When `charge` is given, the layout is charged to `charge` and the symbol art it measures is
    /// charged to `symbols`. Otherwise, the layout boxes use their own allowance.
    fn copy_reach(
        &self,
        symbols: &SymbolBoxes<'_>,
        charge: Option<&dyn Fn(u64) -> Option<()>>,
        mut reach: impl FnMut(&[Arc<Node>], Affine) -> Option<Rect>,
    ) -> Option<Rect> {
        let mut measured = HashMap::new();
        let mut bounds = None;
        let mut placed_any = false;
        self.each_copy(symbols, charge, |m, source| {
            placed_any = true;
            let [a, b, c, d, x, y] = m.as_coeffs();
            let linear = [a, b, c, d];
            let box_at_origin = measured
                .entry((source, linear.map(f64::to_bits)))
                .or_insert_with(|| reach(self.instance_art(source), Affine::new([a, b, c, d, 0.0, 0.0])));
            bounds = craft_geom::union_opt(bounds, box_at_origin.map(|b| b + Vec2::new(x, y)));
        })?;
        // The boundary itself is part of the expanded clipped group's outline.
        if placed_any && let Some(clip) = self.clip_bounds() {
            bounds = craft_geom::union_opt(bounds, Some(clip));
        }
        bounds
    }

    /// The box of the outline that a clipped Repeater clips its copies to: `None` for another Repeat
    /// and for an outline without a box.
    pub(crate) fn clip_bounds(&self) -> Option<Rect> {
        match &self.kind {
            RepeatKind::Repeater(grid) if grid.clipped => self.clipping_bounds(grid),
            _ => None,
        }
    }

    /// Where the copies are, one entry for the copies of the same sources that are turned, scaled and
    /// flipped alike.
    pub(crate) fn copy_spans(&self, symbols: &SymbolBoxes<'_>) -> Vec<CopySpan> {
        let mut found: HashMap<(Option<usize>, [u64; 4]), usize> = HashMap::new();
        let mut spans: Vec<CopySpan> = vec![];
        let laid_out = self.each_copy(symbols, None, |m, source| {
            let [a, b, c, d, x, y] = m.as_coeffs();
            let at = *found.entry((source, [a, b, c, d].map(f64::to_bits))).or_insert(spans.len());
            let to = Point::new(x, y);
            match spans.get_mut(at) {
                Some(span) => {
                    span.moves.push(to.to_vec2());
                    span.offsets = span.offsets.union_pt(to);
                }
                None => spans.push(CopySpan {
                    source,
                    linear: Affine::new([a, b, c, d, 0.0, 0.0]),
                    moves: vec![to.to_vec2()],
                    offsets: Rect::from_points(to, to),
                }),
            }
        });
        if laid_out.is_some() { spans } else { vec![] }
    }

    /// Calls `add` with the placement of each copy and the source it draws (`None`: all of them), laid
    /// out as in [`Self::unclipped_copy_reach`] and charged to `charge` when it is given. `None` when
    /// the copies cannot be laid out.
    fn each_copy(
        &self,
        symbols: &SymbolBoxes<'_>,
        charge: Option<&dyn Fn(u64) -> Option<()>>,
        mut add: impl FnMut(Affine, Option<usize>),
    ) -> Option<()> {
        // The kept boxes measure as those [`Self::expand`] uses, and share the symbol art measured
        // for layout with the Repeats in the art of nested symbols.
        let layout = symbols.layout_boxes();
        let count = NestedCount::with_charge(Some(symbols.document()), charge)
            .with_template_symbols(Some(&*layout))
            .taking_work_from(charge.map(|_| symbols))
            .stopping_when_refused();
        let ran_out = || charge.is_some() && symbols.geometric_work_limit_hit();
        if self.individual_grid().is_some() || self.template_layout() {
            // A Template measures its named sources itself, so the shared source bounds do not apply.
            let (source, interrupted) = if self.template_layout() { (None, false) } else { self.budget_source_bounds(count.geometry()) };
            if let Some(charge) = charge {
                charge(self.template_fitting_cost(symbols.document()))?;
            }
            let kept = self.kept(&count, count.nodes(self.repeated()));
            let placements = self.placed_in(source, interrupted, count.geometry(), kept)?;
            if ran_out() {
                return None;
            }
            // Only a Repeater that places its sources one at a time measures them to center them. A
            // Template's placements already fit the source each one draws.
            let centers = self.individual_grid().is_some() && placements.grid_source.is_some() && !placements.kept.is_empty();
            let choose = || self.source_choices(placements.grid_source, count.geometry(), Some(&*layout));
            let choices = match charge {
                _ if !centers => None,
                Some(charge) => {
                    charge(self.source_choices_cost())?;
                    let choices = symbols.charging_layout(&layout, choose);
                    if ran_out() {
                        return None;
                    }
                    choices
                }
                None => choose(),
            };
            for instance in &placements.kept {
                let (m, source) = choices.as_ref().map_or((instance.transform, instance.source), |choices| choices.place(instance));
                add(m, source);
            }
        } else {
            let transforms = self.transforms_in(&count);
            if ran_out() {
                return None;
            }
            for m in transforms {
                add(m, None);
            }
        }
        Some(())
    }

    /// The bounds in `to_frame` of unclipped `copies`, each a placement and the box of the art it
    /// places, for an estimate: a copy that turns or flips the source lays its nested Grids out
    /// again, and so do the flips and turns inside the source, so each box grows by `reach` and by
    /// how far they can reach ([`excess_of_copies`]).
    fn estimated_boxes(&self, copies: &[(Affine, Rect)], to_frame: Affine, reach: f64, count: &NestedCount) -> Option<Rect> {
        let transforms: Vec<Affine> = copies.iter().map(|(m, _)| *m).collect();
        let excess = excess_of_copies(self.repeated(), &transforms, count);
        copies
            .iter()
            .map(|(m, source)| {
                let (x, y) = excess(*m);
                grown_in_frame(to_frame, m.transform_rect_bbox(*source), x + reach, y + reach)
            })
            .reduce(|a, b| a.union(b))
    }

    /// Measure copies in a rotated frame after laying them out in document space.
    pub(crate) fn bounds_in_frame(&self, symbols: &crate::SymbolBoxes, to_frame: Affine, visual: bool) -> Option<Rect> {
        if self.template_layout() {
            return self.template_bounds_in_frame(symbols, to_frame, visual);
        }
        // Charge nested source layouts as well as the root. Keep an interrupted source's estimate
        // so that a Grid, Radial or Mirror can still lay out a readout without measuring it again.
        let charge = |work| symbols.charge_repeat_measurement(work);
        // Nested Templates fit their named symbols, and sources placed one at a time are centered,
        // with the symbol boxes [`Self::expand`] uses.
        let layout = symbols.own_layout_boxes();
        let charges = symbols.charges_layouts();
        let count = NestedCount::with_charge(Some(symbols.document()), charges.then_some(&charge))
            .with_template_symbols(Some(&layout))
            .taking_work_from(Some(symbols));
        let (source, interrupted) = self.budget_source_bounds(count.geometry());
        let outset = || if visual { self.paint_outset(symbols, to_frame) } else { 0.0 };
        let clipped = matches!(&self.kind, RepeatKind::Repeater(g) if g.clipped);
        let estimate = |instances: &[RepeatInstance], choices: Option<&SourceChoices<'_>>| {
            let transforms: Vec<Affine> = instances.iter().map(|instance| instance.transform).collect();
            let copies: Vec<(Affine, Rect)> = match choices {
                // Each copy draws one source, already centered on its cell.
                Some(choices) => instances.iter().filter_map(|instance| Some((instance.transform, choices.bounds(instance.source?)?))).collect(),
                None => {
                    let source = if interrupted || self.fits_symbol_art() {
                        source
                    } else {
                        symbols.quickly(|| self.repeated().iter().filter_map(|n| n.geometric_bounds_with(symbols)).reduce(|a, b| a.union(b)))
                    }?;
                    transforms.iter().map(|m| (*m, source)).collect()
                }
            };
            let pad = outset();
            // Copies placed at a small scale keep their nested Grids' minimum pitch, and flipped
            // or turned copies lay them out again ([`Self::estimated_boxes`]).
            let (least, most) = scale_range(&transforms);
            let reach = if clipped { 0.0 } else { clamped_grid_reach(self.repeated(), least, most, &count, &mut ReachMemo::default()) };
            let in_frame = |b: Rect| to_frame.transform_rect_bbox(b).inflate(pad, pad);
            if clipped {
                return self.placed_boxes(Rect::ZERO, &transforms).map(in_frame);
            }
            // The nested Grids' reach can overflow while the copies draw at finite coordinates. Each
            // box goes into the frame on its own, as the estimate's do, so the estimate holds them.
            let placed = copies.iter().map(|(m, source)| in_frame(m.transform_rect_bbox(*source))).reduce(|a, b| a.union(b))?;
            self.estimated_boxes(&copies, to_frame, reach, count.geometry())
                .and_then(|estimate| finite_estimate(estimate.inflate(pad, pad), placed))
                .or(Some(placed))
        };
        let kept = self.kept(&count, count.nodes(self.repeated()));
        let Some(RepeatPlacements { kept: mut instances, grid_source, .. }) = self.placed_in(source, interrupted, count.geometry(), kept) else {
            return self.interrupted_repeater_bounds(to_frame, outset, &count);
        };
        if instances.is_empty() {
            return None;
        }
        // Sources placed one at a time are measured one at a time, centered on their cells as the
        // drawn copies are. Without allowance left to measure them, the copies are centered by
        // boxes that enclose the sources, and a source whose layout stopped early keeps its estimate.
        let choices = self.individual_grid().filter(|_| !clipped).zip(grid_source).map(|(grid, layout_source)| {
            let measures = !symbols.geometric_work_limit_hit() && symbols.charge_repeat_measurement(self.source_choices_cost()).is_some();
            let measure = || self.individual_boxes(grid, self.fits_symbol_art(), count.geometry(), Some(&layout));
            let mut boxes = if measures { symbols.charging_layout(&layout, measure) } else { vec![] };
            if symbols.geometric_work_limit_hit() {
                let frame = grid.source_frame();
                let enclosing = |node: &Arc<Node>| {
                    let stopped = Cell::new(false);
                    let estimated = measured_node_bounds(node, Affine::IDENTITY, count.geometry(), None, &stopped);
                    let bounds = if stopped.get() { estimated } else { symbols.quickly(|| laid_out(node).geometric_bounds_with(symbols)) };
                    Some(SourceBox::enclosing(bounds?, frame))
                };
                boxes = self.repeated().iter().map(enclosing).collect();
            }
            SourceChoices::new(grid, layout_source, boxes)
        });
        if let Some(choices) = &choices {
            for instance in &mut instances {
                (instance.transform, instance.source) = choices.place(instance);
            }
        }
        if symbols.geometric_work_limit_hit() {
            return estimate(&instances, choices.as_ref());
        }
        if let RepeatKind::Repeater(grid) = &self.kind
            && grid.clipped
        {
            return self.clipping_bounds_in(grid, symbols, to_frame);
        }
        let source_work =
            self.repeated().iter().fold(0_u64, |work, node| work.saturating_add(crate::symbols::geometric_measurement_cost(node, charges)));
        // A placed copy also moves the art of unlinked masks. Translated copies make no copy.
        let copy_work = std::cell::OnceCell::new();
        // Grid offsets commonly differ only by translation. Measure each distinct linear copy of
        // each source once.
        let mut measured = HashMap::new();
        let mut bounds = None;
        for instance in &instances {
            let [a, b, c, d, x, y] = instance.transform.as_coeffs();
            let linear = [a, b, c, d];
            let copy = measured.entry((linear.map(f64::to_bits), instance.source)).or_insert_with(|| {
                if linear == [1.0, 0.0, 0.0, 1.0] {
                    symbols.charge_repeat_measurement(source_work)?;
                    self.instance_art(instance.source).iter().filter_map(|n| n.bounds_in_frame(symbols, to_frame, visual)).reduce(|a, b| a.union(b))
                } else {
                    let work = *copy_work.get_or_init(|| {
                        self.repeated().iter().fold(0_u64, |work, node| work.saturating_add(crate::symbols::copy_measurement_cost(node, charges)))
                    });
                    symbols.charge_repeat_measurement(work)?;
                    let placed = self.copy(RepeatInstance { transform: Affine::new([a, b, c, d, 0.0, 0.0]), color: None, ..*instance }, false);
                    placed.bounds_in_frame(symbols, to_frame, visual)
                }
            });
            if symbols.geometric_work_limit_hit() {
                return estimate(&instances, choices.as_ref());
            }
            let offset = to_frame * Point::new(x, y) - to_frame * Point::ZERO;
            let mut copy = copy.map(|b| b + offset);
            if copy.is_some_and(|b| !b.is_finite()) {
                // Boxes that lay out copies keep the estimate that [`Self::expand`] places them by.
                if !symbols.measures_exact_geometry() {
                    return estimate(&instances, choices.as_ref());
                }
                copy = self.placed_copy_bounds(RepeatInstance { color: None, ..*instance }, symbols, to_frame, visual);
                if symbols.geometric_work_limit_hit() {
                    return estimate(&instances, choices.as_ref());
                }
            }
            bounds = craft_geom::union_opt(bounds, copy);
        }
        bounds
    }

    /// Enclose possible copies without restarting a boundary scan. A clipped Repeater measures as
    /// its boundary. Unclipped centers lie inside the boundary and their artwork can extend by half
    /// a cell diagonal, or by the radius that [`Self::fitted_copies`] gives when that is more, plus
    /// the reach of nested Grids held at their minimum pitch and of those that flipped or turned
    /// copies lay out again. A Template has no cells: its artwork lies within a radius of
    /// [`crate::repeater::template_copy_reach`] times the copy turn's largest stretch.
    fn interrupted_repeater_bounds(&self, to_frame: Affine, outset: impl FnOnce() -> f64, count: &NestedCount) -> Option<Rect> {
        let RepeatKind::Repeater(grid) = &self.kind else { return None };
        let bounds = self.clipping_bounds(grid)?;
        if grid.clipped {
            return Some(to_frame.transform_rect_bbox(bounds)).filter(Rect::is_finite);
        }
        let radius = if grid.geometry == RepeaterGeometry::Template {
            crate::repeater::template_copy_reach(grid)? * grid.copy_stretch()
        } else {
            let cell = grid.extent_w.hypot(grid.extent_h) * (grid.content / 200.0);
            self.fitted_copies(grid, count.geometry()).map_or(cell, |(_, radius)| cell.max(radius))
        };
        let art = self.drawn_art_in(count);
        let (x, y) = self.turned_copy_excess(grid, &art, count.geometry());
        let pad = radius + clamped_grid_reach(&art, 0.0, 1.0, count, &mut ReachMemo::default()) + outset();
        finite_estimate(grown_in_frame(to_frame, bounds, x + pad, y + pad), to_frame.transform_rect_bbox(bounds))
    }

    /// How far the copies of an unclipped Repeater, which draw `art`, can draw past their placed
    /// source boxes ([`turned_grid_excess`], measured with `count`), infinitely far when that
    /// overflows.
    fn turned_copy_excess(&self, grid: &RepeaterGrid, art: &[Arc<Node>], count: &NestedCount) -> (f64, f64) {
        let excess = |stretch| turned_grid_excess(art, Placing::of_copies(grid, stretch), count);
        // Art that draws inside its box at its own size does so at any size, so its fit is not measured.
        if excess(1.0) == (0.0, 0.0) {
            return (0.0, 0.0);
        }
        self.fitted_copies(grid, count).map_or((0.0, 0.0), |(stretch, _)| excess(stretch))
    }

    /// For an unclipped Repeater, the most a copy stretches its source and how far a copy can
    /// reach from its center, with the source measured with `count`.
    ///
    /// In a Grid layout a copy's source frame fits its cell, and in a Recursion layout a tile no
    /// larger than the largest one. Before the backdrop's tone scale and stretch no length of the
    /// copy is then more than twice the larger cell extent times the content share over the source
    /// box's diagonal, and the copy lies within the content share of half the cell's diagonal. The
    /// other layouts scale every copy by the same share, about the center of a box turned with the
    /// source frame, whose diagonal is at most √2 times the source box's. A Template fits each
    /// named source whole into its areas, so the bound of a Grid cell holds for each of them.
    fn fitted_copies(&self, grid: &RepeaterGrid, count: &NestedCount) -> Option<(f64, f64)> {
        use crate::repeater::BackdropMode;
        if grid.clipped {
            return None;
        }
        let (cell, content) = match grid.geometry {
            RepeaterGeometry::Grid => (Some((grid.extent_w, grid.extent_h)), grid.content),
            RepeaterGeometry::Recursion => (Some((grid.recursion_options.max_size, grid.recursion_options.max_size)), grid.path_options.scaling),
            RepeaterGeometry::Template => (None, 100.0),
            _ => (None, grid.path_options.scaling),
        };
        let backdrop = &grid.backdrop;
        let tone_scale = if backdrop.scaling == BackdropMode::BackdropContent { backdrop.scale_min.max(backdrop.scale_max) / 100.0 } else { 1.0 };
        if grid.geometry == RepeaterGeometry::Template {
            let interrupted = Cell::new(false);
            let radius = crate::repeater::template_copy_reach(grid)? * grid.copy_stretch();
            let mut extents = HashMap::new();
            for area in grid.template.as_deref()?.areas() {
                let extent: &mut f64 = extents.entry(area.name.as_str()).or_default();
                *extent = extent.max(area.bounds.width()).max(area.bounds.height());
            }
            let fit = |node: &Arc<Node>| {
                let extent = extents.get(count.template_name(node)?)?;
                let source = fitted_node_bounds(node, Affine::IDENTITY, false, count, &interrupted)?;
                let diagonal = source.width().hypot(source.height());
                (diagonal > 0.0).then(|| 2.0 * extent / diagonal)
            };
            let fit = self.repeated().iter().filter_map(fit).reduce(f64::max)?;
            return Some((tone_scale * grid.copy_stretch() * fit, radius));
        }
        let (source, _) = self.budget_source_bounds(count);
        let diagonal = source.map(|b| b.width().hypot(b.height())).filter(|d| *d > 0.0)?;
        // The stretch ratio bounds any tone turn in stretched axes. The tone turns of Recursion and
        // Template are plain rotations, so only the copy turn stretches their copies.
        let stretch = if grid.geometry != RepeaterGeometry::Recursion && tone_turns(grid) {
            backdrop.tone_aspect.max(backdrop.tone_aspect.recip())
        } else {
            grid.copy_stretch()
        };
        let share = content / 100.0 * tone_scale * stretch;
        Some(match cell {
            Some((w, h)) => (2.0 * share * w.max(h) / diagonal, share * 0.5 * w.hypot(h)),
            None => (share, share * diagonal * std::f64::consts::FRAC_1_SQRT_2),
        })
    }

    /// The bounds of the placed sources in the document and in the source frame, with the map from
    /// that frame to the document.
    fn measured_choices(choices: &SourceChoices<'_>, kept: &[RepeatInstance]) -> (Option<Rect>, Option<Rect>, Affine) {
        let frame = choices.grid.source_frame();
        let to_doc = choices.to_document;
        let (mut bounds, mut frame_bounds) = (None, None);
        for (m, index) in choices.placements(kept) {
            let Some(source) = choices.boxes[index] else { continue };
            bounds = craft_geom::union_opt(bounds, Some(m.transform_rect_bbox(source.bounds)));
            frame_bounds = craft_geom::union_opt(frame_bounds, source.framed.map(|b| (frame * m * to_doc).transform_rect_bbox(b)));
        }
        (bounds, frame_bounds, to_doc)
    }

    /// Measure each immutable nested source once. The same walk supplies geometry to frame
    /// measurement and copy budgets, including cached empty and invalid layouts.
    fn measured_layout(&self, count: &NestedCount) -> Arc<RepeatLayout> {
        self.layout_measured_by(self.fits_symbol_art(), count)
    }

    /// The layout of [`Self::measured_layout`], with the copies measured by the art of the symbols
    /// they show. The copies stay where the Repeat draws them, spaced by the boxes it lays out with.
    fn drawn_layout(&self, count: &NestedCount) -> Arc<RepeatLayout> {
        self.layout_measured_by(true, count)
    }

    /// The box in `m` of the copies this unclipped Repeat draws, each measured where it draws: a turned
    /// copy by its turned art, and a flipped or turned copy of a nested Grid Repeat as that Grid lays
    /// its tiles out again. A Repeat that takes more than [`MAX_DRAWN_COPIES_WORK`] to measure this way,
    /// or whose work has no such limit ([`NestedCount::charge_placed_art`]), has the box of its layout
    /// instead, so every walk that finishes gives a Repeat the same box. The work is charged to `count`,
    /// and `interrupted` is set when that stopped the measurement.
    fn drawn_bounds_in(&self, m: Affine, count: &NestedCount, interrupted: &Cell<bool>) -> Option<Rect> {
        let key = (self as *const Self as usize, m.as_coeffs().map(f64::to_bits));
        let known = count.drawn_bounds.borrow().get(&key).copied();
        if let Some(bounds) = known {
            return bounds;
        }
        let drawn = if count.follows_copies {
            self.copies_as_drawn(m, count)
        } else if count.charge(0).is_none() {
            None
        } else {
            let (spent, refused) = (Cell::new(0_u64), Cell::new(false));
            let charge = |work: u64| {
                let total = spent.get().saturating_add(work);
                refused.set(refused.get() || total > MAX_DRAWN_COPIES_WORK);
                (!refused.get()).then(|| spent.set(total))
            };
            let drawn = self.copies_as_drawn(m, &count.for_copies(Some(&charge)));
            // Once the work ran out, a measurement that did not notice is not whole.
            let drawn = drawn.filter(|_| !refused.get());
            count.charge(spent.get()).and(drawn)
        };
        let bounds = match drawn {
            Some(bounds) => bounds,
            // The whole Repeat that such a walk measures falls back to the box of its layout.
            None if count.follows_copies => {
                interrupted.set(true);
                return None;
            }
            None => {
                let layout = if self.measures_by_boxes_alone() { self.measured_layout(count) } else { self.drawn_layout(count) };
                let bounds = layout.bounds_in(m);
                if layout.interrupted || count.charge(0).is_none() {
                    interrupted.set(true);
                    return bounds;
                }
                bounds
            }
        };
        count.drawn_bounds.borrow_mut().insert(key, bounds);
        bounds
    }

    /// [`Self::drawn_bounds_in`] in a walk made by [`NestedCount::for_copies`]. None when the walk ran
    /// out of work, when it cannot limit the work of a copy ([`NestedCount::charge_placed_art`]), or
    /// when a copy has no finite box.
    fn copies_as_drawn(&self, m: Affine, count: &NestedCount) -> Option<Option<Rect>> {
        let template = self.template_sources(count);
        let (source, stopped) = if template.is_some() { (None, false) } else { self.budget_source_bounds(count) };
        if stopped {
            return None;
        }
        let kept = self.kept(count, count.nodes(self.repeated()));
        let RepeatPlacements { kept: mut instances, grid_source, .. } = self.placed_with(source, stopped, count, kept, template.as_ref())?;
        // Sources placed one at a time without a hex grid are measured outside this walk.
        if self.individual_grid().is_some() && !self.fits_symbol_art() {
            self.repeated().iter().try_for_each(|node| count.charge_placed_art(node, true, 1, 0))?;
        }
        // The sources that a Repeater places one at a time go where [`Self::expand`] puts them.
        if let Some(choices) = self.source_choices(grid_source, count, count.template_symbols) {
            for instance in &mut instances {
                (instance.transform, instance.source) = choices.place(instance);
            }
        }
        // Copies that only move and evenly scale a source share the box of the source, and the other
        // copies share one box for each linear part. A scaled copy of a Grid is laid out again with its
        // tiles at least [`MIN_GRID_PITCH`] apart, so sources with Repeats share by scale too.
        let laid_out_again = self.repeated().iter().any(|node| may_hold_repeat(node));
        let placed_by = |instance: &RepeatInstance| {
            let [a, b, c, d, ..] = instance.transform.as_coeffs();
            match even_scale([a, b, c, d]) {
                Some(scale) if !laid_out_again || (scale - 1.0).abs() <= 1e-12 => ([1.0, 0.0, 0.0, 1.0], scale),
                _ => ([a, b, c, d], 1.0),
            }
        };
        // All of the copies to measure are charged before the first one is.
        let shapes: HashSet<_> = instances.iter().map(|instance| (instance.source, placed_by(instance).0.map(f64::to_bits))).collect();
        let mut copies = HashMap::new();
        for (source, _) in &shapes {
            *copies.entry(*source).or_insert(0_u64) += 1;
        }
        for (source, copies) in copies {
            self.instance_art(source).iter().try_for_each(|node| count.charge_placed_art(node, false, copies, 0))?;
        }
        let origin = m * Point::ZERO;
        let mut measured = HashMap::with_capacity(shapes.len());
        let mut bounds = None;
        for instance in &instances {
            let [.., x, y] = instance.transform.as_coeffs();
            let (linear, scale) = placed_by(instance);
            let key = (instance.source, linear.map(f64::to_bits));
            let known = measured.get(&key).copied();
            let shape: Option<Rect> = match known {
                Some(shape) => shape,
                None => {
                    let shape = self.copy_as_drawn(instance, linear, m, count)?;
                    measured.insert(key, shape);
                    shape
                }
            };
            let Some(shape) = shape else { continue };
            let place = Affine::translate((m * Point::new(x, y)).to_vec2()) * Affine::scale(scale) * Affine::translate(-origin.to_vec2());
            let placed = place.transform_rect_bbox(shape);
            if !placed.is_finite() {
                return None;
            }
            bounds = craft_geom::union_opt(bounds, Some(placed));
        }
        Some(bounds)
    }

    /// The box in `m` of the art that the copy at `instance` draws, placed by the linear part `linear`
    /// alone, in a walk made by [`NestedCount::for_copies`] that was charged for the copy. None when
    /// the walk ran out of work.
    fn copy_as_drawn(&self, instance: &RepeatInstance, linear: [f64; 4], m: Affine, count: &NestedCount) -> Option<Option<Rect>> {
        let art = self.instance_art(instance.source);
        let interrupted = Cell::new(false);
        let bounds = if linear == [1.0, 0.0, 0.0, 1.0] {
            art.iter().fold(None, |acc, n| craft_geom::union_opt(acc, fitted_node_bounds(n, m, true, count, &interrupted)))
        } else {
            let [a, b, c, d] = linear;
            let transform = Affine::new([a, b, c, d, 0.0, 0.0]);
            let copy = Arc::new(self.copy(RepeatInstance { transform, color: None, ..*instance }, false));
            // Measurements are kept by address, so those of this copy go when it does.
            // The copy's symbol art was already charged by `charge_placed_art` in `copies_as_drawn`.
            let copy_count = count.for_copies(count.charge_layout).taking_work_from(None);
            fitted_node_bounds(&copy, m, true, &copy_count, &interrupted)
        };
        (!interrupted.get()).then_some(bounds)
    }

    /// Whether the art in the copies has no part in this Repeat's measured box: a clipped Repeater
    /// measures as its boundary, and a Template as the boxes it fits to its areas.
    fn measures_by_boxes_alone(&self) -> bool {
        self.template_layout() || matches!(&self.kind, RepeatKind::Repeater(grid) if grid.clipped)
    }

    /// Lays the Repeat out once in the walk of `count`, and measures its copies by the boxes that
    /// `symbol_art` picks ([`source_node_bounds`]). Only the measured boxes depend on it.
    fn layout_measured_by(&self, symbol_art: bool, count: &NestedCount) -> Arc<RepeatLayout> {
        let key = (self as *const Self as usize, symbol_art);
        if let Some(layout) = count.layouts.borrow().get(&key) {
            return layout.clone();
        }
        // A Template measures its named sources itself, so the shared source bounds do not apply.
        let template = self.template_sources(count);
        let (source, source_interrupted) = if template.is_some() { (None, false) } else { self.budget_source_bounds(count) };
        let placements = self.placed_with(source, source_interrupted, count, self.kept(count, count.nodes(self.repeated())), template.as_ref());
        let refused = placements.is_none();
        let RepeatPlacements { kept: instances, generated: placement_count, grid_source } = placements.unwrap_or_default();
        let transforms: Vec<Affine> = instances.iter().map(|instance| instance.transform).collect();
        let clipped = matches!(&self.kind, RepeatKind::Repeater(g) if g.clipped);
        // The source as the copies are measured: again when that is not how the layout measured it.
        let stopped = Cell::new(false);
        let remeasured = symbol_art != self.fits_symbol_art() && !refused && !instances.is_empty() && !self.measures_by_boxes_alone();
        let copied = |laid_out: Option<Rect>, frame: Affine| {
            if !remeasured {
                return laid_out;
            }
            self.repeated().iter().fold(None, |acc, n| craft_geom::union_opt(acc, source_node_bounds(n, frame, symbol_art, count, &stopped)))
        };
        // Each unclipped Template copy is a fitted box: measure the boxes in a frame one at a time.
        let footprints = |frame: Affine| {
            let sources = template.as_ref()?;
            instances
                .iter()
                .filter_map(|instance| sources.footprint(instance))
                .map(|(m, b)| (frame * m).transform_rect_bbox(b))
                .reduce(|a, b| a.union(b))
        };
        // Sources placed one at a time are measured by their own boxes, centered on their cells,
        // in the document and, for an enclosing Repeater, in this Repeater's source frame.
        let selected = match self.individual_grid().zip(grid_source) {
            Some((grid, layout_source)) if !refused && !clipped && !instances.is_empty() => {
                let choices = SourceChoices::new(grid, layout_source, self.individual_boxes(grid, symbol_art, count, None));
                Some(Self::measured_choices(&choices, &instances))
            }
            _ => None,
        };
        let bounds = if refused {
            self.interrupted_repeater_bounds(Affine::IDENTITY, || 0.0, count)
        } else if template.is_some() && !clipped {
            footprints(Affine::IDENTITY)
        } else if template.is_some() {
            self.placed_boxes(Rect::ZERO, &transforms)
        } else if let Some((bounds, ..)) = selected {
            bounds
        } else {
            copied(source, Affine::IDENTITY).and_then(|source| self.placed_boxes(source, &transforms))
        };
        let (frame_bounds, frame_to_doc) = match &self.kind {
            _ if selected.is_some() => selected.map_or((None, Affine::IDENTITY), |(_, frame_bounds, frame_to_doc)| (frame_bounds, frame_to_doc)),
            RepeatKind::Repeater(grid) if !grid.clipped && template.is_some() && !refused => {
                let frame = grid.source_frame();
                (footprints(frame), frame.inverse())
            }
            RepeatKind::Repeater(grid) if !grid.clipped && !transforms.is_empty() => {
                let frame = grid.source_frame();
                let bounds = copied(grid_source, frame).and_then(|source| {
                    transforms
                        .iter()
                        .fold(None, |acc, m| craft_geom::union_opt(acc, Some((frame * *m * frame.inverse()).transform_rect_bbox(source))))
                });
                (bounds, frame.inverse())
            }
            _ => (bounds, Affine::IDENTITY),
        };
        let interrupted = refused || stopped.get() || (source_interrupted && !matches!(self.kind, RepeatKind::Repeater(_)));
        let layout = Arc::new(RepeatLayout { placement_count, bounds, interrupted, frame_bounds, frame_to_doc });
        count.layouts.borrow_mut().insert(key, layout.clone());
        layout
    }
    /// Whether this is a Repeater with Grid geometry, no template and a boundary after its shapes.
    pub fn is_extent_grid(&self) -> bool {
        self.source.len() >= 2
            && matches!(&self.kind, RepeatKind::Repeater(grid) if grid.geometry == RepeaterGeometry::Grid && grid.template.is_none())
    }

    /// Whether a stretch under `extent` changes the number of copies of this Repeater: one that
    /// [`Self::is_extent_grid`] accepts, whose choice ([`RepeaterGrid::resize_changes_count`]) `extent` follows or
    /// overrides.
    pub fn resizes_by_count(&self, extent: crate::node::RepeaterExtent) -> bool {
        self.is_extent_grid() && matches!(&self.kind, RepeatKind::Repeater(grid) if extent.changes_count(grid.resize_changes_count))
    }

    /// Whether `a` resizes only the boundary of this Repeater under `extent`
    /// ([`crate::node::Scaling::repeater_extent`]): a stretch ([`is_stretch`]) of a Repeater
    /// [`Self::resizes_by_count`] accepts.
    pub fn resizes_boundary_alone(&self, a: Affine, extent: crate::node::RepeaterExtent) -> bool {
        self.resizes_by_count(extent) && is_stretch(a)
    }

    /// Apply a document transform (source + arrangement parameters).
    /// Where [`crate::node::Scaling::repeater_extent`] says so, a stretch ([`is_stretch`]) of a Grid Repeater
    /// with no template resizes only its boundary. The shapes keep their size and move as far as the
    /// center of the boundary's bounds moves. The cells keep their size, spacing and angle, so more or
    /// fewer copies fit. Fixed Tile Count fits the steps to the resized boundary. The source art of a
    /// Repeat transforms with [`crate::node::Scaling::with_repeaters_whole`], so a Grid Repeater in it scales whole.
    /// A Repeater [`Self::is_extent_grid`] accepts that has no choice of its own takes
    /// [`crate::node::Scaling::repeater_choice`] from a stretch that resizes it ([`is_resizing_stretch`]).
    pub fn transform(&mut self, a: Affine, scaling: impl Into<crate::node::Scaling>) {
        self.transform_scaled(a, &scaling.into(), &mut TransformedMasks::default());
    }

    /// [`Self::transform`] with `masks`, the shared art that the transform around it has reached so far.
    pub(crate) fn transform_scaled(&mut self, a: Affine, scaling: &Scaling, masks: &mut TransformedMasks) {
        let source_scaling = scaling.with_repeaters_whole();
        if let Some(choice) = scaling.repeater_choice
            && self.is_extent_grid()
            && is_resizing_stretch(a)
            && let RepeatKind::Repeater(grid) = &mut self.kind
        {
            grid.resize_changes_count.get_or_insert(choice);
        }
        if self.resizes_boundary_alone(a, scaling.repeater_extent) && self.resize_repeater_extent(a, &source_scaling, masks) {
            return;
        }
        for c in self.source.iter_mut() {
            Arc::make_mut(c).transform_scaled(a, &source_scaling, masks);
        }
        let s = a.determinant().abs().sqrt();
        match &mut self.kind {
            RepeatKind::Radial { radius, center, .. } => {
                *center = a * *center;
                *radius *= s;
            }
            RepeatKind::Grid { h_spacing, v_spacing, .. } => {
                *h_spacing *= s;
                *v_spacing *= s;
            }
            RepeatKind::Mirror { angle, center } => {
                *center = a * *center;
                let d = a.with_translation(Vec2::ZERO) * craft_geom::rotate_deg(*angle) * Point::new(1.0, 0.0);
                *angle = d.y.atan2(d.x).to_degrees();
            }
            RepeatKind::Repeater(g) => g.transform(a),
        }
    }

    /// Resizes the boundary by the stretch `a` and moves the shapes as far as the center of its bounds
    /// moves. False for a Repeat with no boundary.
    fn resize_repeater_extent(&mut self, a: Affine, source_scaling: &Scaling, masks: &mut TransformedMasks) -> bool {
        let RepeatKind::Repeater(grid) = &mut self.kind else { return false };
        let Some((boundary, shapes)) = self.source.split_last_mut() else { return false };
        // The mean of the off-diagonal terms drops the rounding that turning a scale's axes leaves.
        let [m0, m1, m2, m3, m4, m5] = a.as_coeffs();
        let off = (m1 + m2) / 2.0;
        let a = Affine::new([m0, off, off, m3, m4, m5]);
        grid.transform_boundary_data(a);
        let before = boundary.geometric_bounds();
        Arc::make_mut(boundary).transform_scaled(a, source_scaling, masks);
        if let (Some(before), Some(after)) = (before, boundary.geometric_bounds()) {
            let shift = Affine::translate(after.center() - before.center());
            for c in shapes {
                Arc::make_mut(c).transform_scaled(shift, source_scaling, masks);
            }
        }
        true
    }
    /// A Repeater of `shapes` filling `boundary`, with [`RepeaterGrid::for_source`]'s options.
    pub fn repeater(shapes: Vec<Arc<Node>>, boundary: Arc<Node>) -> Self {
        let b = crate::live::nodes_bounds(&shapes).unwrap_or(Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut source = shapes;
        source.push(boundary);
        Self { kind: RepeatKind::Repeater(Box::new(RepeaterGrid::for_source(b))), source }
    }
    /// Default radial repeat around the source (centre below it, radius = its height × 1.2).
    pub fn radial(source: Vec<Arc<Node>>, instances: u32, radius: Option<f64>) -> Self {
        let b = crate::live::nodes_bounds(&source).unwrap_or(Rect::new(0.0, 0.0, 10.0, 10.0));
        let r = radius.unwrap_or((b.height().max(b.width()) * 1.2).max(10.0));
        let center = b.center() + Vec2::new(0.0, r);
        Self { kind: RepeatKind::Radial { instances, radius: r, center, reverse_overlap: false, start_angle: 0.0, end_angle: 360.0 }, source }
    }
    pub fn grid(source: Vec<Arc<Node>>, h_spacing: f64, v_spacing: f64) -> Self {
        Self {
            kind: RepeatKind::Grid { h_spacing, v_spacing, rows: 3, cols: 3, grid_type: TileType::Grid, flip_rows: false, flip_cols: false },
            source,
        }
    }
    /// Mirror across an axis at `angle` through a point `offset` beyond the source's right edge
    /// (vertical axis) or below it (other angles pass through the right-edge midpoint).
    pub fn mirror(source: Vec<Arc<Node>>, angle: f64, offset: f64) -> Self {
        let b = crate::live::nodes_bounds(&source).unwrap_or(Rect::new(0.0, 0.0, 10.0, 10.0));
        let center = Point::new(b.x1 + offset, b.center().y);
        Self { kind: RepeatKind::Mirror { angle, center }, source }
    }
}

/// Is this a Repeat object?
pub fn is_repeat(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Repeat(_))
}

#[cfg(test)]
mod tests {
    #[test]
    fn transform_review_nested_grid_measurement_generates_only_retained_placements() {
        let d = Document::new(200.0, 200.0);
        let mut tile =
            Arc::new(Node::path(crate::NodeId(99), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), crate::Appearance::default_art()));
        for id in 1..=4 {
            let mut repeat = RepeatSpec::grid(vec![tile], 5.0, 5.0);
            let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("expected a grid") };
            (*rows, *cols) = (500, 500);
            tile = Arc::new(Node::new(crate::NodeId(id), NodeKind::Repeat(repeat)));
        }
        let frame = Affine::rotate(0.3);
        let symbols = d.symbol_boxes().with_exact_geometry();
        GENERATED_PLACEMENTS.with(|n| n.set(0));
        let bounds = tile.bounds_in_frame(&symbols, frame, false).unwrap();
        assert!(!symbols.geometric_work_limit_hit());
        assert!(!bounds.is_zero_area());
        let generated = GENERATED_PLACEMENTS.with(|n| n.get());
        assert!(generated < 5 * MAX_REPEAT_INSTANCES, "generated {generated} placements");

        let limited = d.symbol_boxes().with_exact_geometry();
        // The outer grid retains one placement. The nested source still has to lay out its tiles.
        limited.charge_repeat_measurement(crate::MAX_SYMBOL_NODES - 10).unwrap();
        let estimate = tile.bounds_in_frame(&limited, frame, false).unwrap();
        assert!(limited.geometric_work_limit_hit());
        let padded = estimate.inflate(1e-6, 1e-6);
        assert_eq!(padded.union(bounds), padded);
    }

    use super::*;
    use crate::{Appearance, RepeaterExtent};
    use craft_geom::shapes;

    thread_local! {
        pub(super) static COPIES_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        pub(super) static SOURCE_LAYOUTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        pub(super) static BUDGET_LAYOUTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    fn sq(x: f64, y: f64, s: f64) -> Arc<Node> {
        Arc::new(Node::path(NodeId(1), shapes::rectangle(Rect::new(x, y, x + s, y + s)), Appearance::default()))
    }

    #[test]
    fn repeater_source_selection_cycles_and_centers_individual_artwork() {
        let mut first = sq(-18.0, -9.0, 4.0);
        let mut second = sq(8.0, 12.0, 7.0);
        Arc::make_mut(&mut first).name = Some("First".into());
        Arc::make_mut(&mut second).name = Some("Second".into());
        let mut spec = RepeatSpec::repeater(vec![first, second], sq(0.0, 0.0, 110.0));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("missing Repeater") };
        grid.clipped = false;
        let group = spec.expand(None);
        assert!(group.len() > 1);
        assert!(group.iter().all(|copy| copy.children().is_some_and(|children| children.len() == 2)));

        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("missing Repeater") };
        grid.source_selection = crate::repeater_sources::SourceSelection::Cycle;
        let source_center = spec.source_bounds().expect("source bounds").center();
        let positions: Vec<_> = spec.transforms(None).into_iter().map(|transform| transform * source_center).collect();
        let cycled = spec.expand(None);
        assert_eq!(cycled.len(), group.len());
        for (copy, at) in cycled.iter().zip(positions) {
            let children = copy.children().expect("copy group");
            assert_eq!(children.len(), 1);
            assert!(matches!(children[0].name.as_deref(), Some("First" | "Second")));
            assert!(children[0].geometric_bounds().expect("copy bounds").center().distance(at) < 1e-9);
        }
        assert!(cycled.iter().filter_map(|copy| copy.children()?.first()?.name.as_deref()).any(|name| name == "First"));
        assert!(cycled.iter().filter_map(|copy| copy.children()?.first()?.name.as_deref()).any(|name| name == "Second"));
    }

    /// A placement that flattens its tile to a line stays flat when it is moved, and one that is not
    /// flat takes the move as it is, however thin it is.
    #[test]
    fn a_moved_flat_placement_stays_flat() {
        let line = Affine::new([1.0, 3.0, 3.0, 9.0, 5.0, 6.0]);
        let tenth = Affine::scale(0.1);
        // GUARDS: the products round apart, and the line became a sliver that paints.
        assert_ne!((tenth * line).determinant(), 0.0);
        let moved = moved_placement(tenth, line);
        assert_eq!(moved.determinant(), 0.0);
        assert_eq!(moved.translation(), (tenth * line).translation());
        let thin = Affine::new([1.0, 1.0, 1.0, 1.0 + f64::EPSILON, 5.0, 6.0]);
        assert_eq!(moved_placement(tenth, thin), tenth * thin);
        let infinite = Affine::scale(f64::INFINITY);
        assert!(!moved_placement(infinite, line).is_finite());
    }

    /// The tiles on characters take a transform of the document through the type's own transform;
    /// type flattened to a line keeps them as they are, with finite placements.
    #[test]
    fn character_tiles_take_a_transform_through_the_types_own() {
        let pattern = |n: &Node| {
            let NodeKind::Text(t) = &n.kind else { panic!("not type") };
            let Paint::Pattern { xf, .. } = &t.runs[0].style.fill else { panic!("not a pattern") };
            *xf
        };
        let typed = |xf: Affine| {
            let mut t = crate::TextObject::point(Point::ZERO, "A", crate::CharStyle { fill: pattern_paint("Dots"), ..Default::default() });
            t.xf = xf;
            Node::new(crate::NodeId(1), NodeKind::Text(Box::new(t)))
        };
        let mut n = typed(Affine::scale(2.0));
        assert!(uses_pattern(&n, None) && uses_pattern(&n, Some("Dots")) && !uses_pattern(&n, Some("Lines")));
        transform_character_patterns(&mut n, Affine::translate((10.0, 4.0)));
        assert_eq!(pattern(&n), Affine::translate((5.0, 2.0)));
        // The object's own paints are none, so this has nothing to move.
        transform_pattern_paints(&mut n, Affine::translate((10.0, 4.0)));
        assert_eq!(pattern(&n), Affine::translate((5.0, 2.0)));
        let mut flat = typed(Affine::scale_non_uniform(1.0, 0.0));
        transform_character_patterns(&mut flat, Affine::translate((10.0, 4.0)));
        assert_eq!(pattern(&flat), Affine::IDENTITY);
    }

    /// A placement that is not finite counts where the edit put it: in an object's paint, a plate
    /// source of the object or of its type path, its mask's art, its generated art or a symbol's
    /// art. An object that had one already doesn't, wherever the edit moves it, and neither does a
    /// finite one.
    #[test]
    fn an_edit_breaks_a_pattern_placement_only_when_it_makes_one_not_finite() {
        let infinite = Affine::scale(f64::INFINITY);
        let filled = |id: u64, xf: Affine| {
            let mut n = Node::clone(&sq(0.0, 0.0, 10.0));
            n.id = NodeId(id);
            n.appearance = Appearance::basic(Paint::Pattern { pattern: "Dots".into(), xf }, Paint::None, 0.0).into();
            Arc::new(n)
        };
        let doc = |nodes: Vec<Arc<Node>>| {
            let mut d = Document::new(100.0, 100.0);
            *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = nodes;
            d
        };
        let before = doc(vec![filled(101, Affine::IDENTITY), filled(102, Affine::IDENTITY)]);
        assert!(!before.breaks_pattern_placement(&before));
        assert!(!doc(vec![filled(101, Affine::scale(1e300)), filled(102, Affine::IDENTITY)]).breaks_pattern_placement(&before));
        assert!(doc(vec![filled(101, infinite), filled(102, Affine::IDENTITY)]).breaks_pattern_placement(&before));

        let plain = |edit: &dyn Fn(&mut Node)| {
            let mut n = Node::clone(&filled(101, Affine::IDENTITY));
            edit(&mut n);
            doc(vec![Arc::new(n), filled(102, Affine::IDENTITY)])
        };
        let plate = || {
            let source = Paint::Pattern { pattern: "Dots".into(), xf: infinite };
            AppearanceItem::Stroke(crate::StrokeLayer { plate_source: Some(Box::new(source)), ..crate::StrokeLayer::new(Paint::None, 1.0) })
        };
        assert!(plain(&|n| n.appearance.items.push(plate())).breaks_pattern_placement(&before));
        let fill_plate = plain(&|n| {
            let AppearanceItem::Fill(fill) = &mut n.appearance.items[0] else { panic!("the square has a fill") };
            fill.plate_source = Some(Box::new(Paint::Pattern { pattern: "Dots".into(), xf: infinite }));
        });
        assert!(fill_plate.breaks_pattern_placement(&before));
        let type_path = plain(&|n| {
            let mut t = crate::TextObject::point(Point::ZERO, "A", crate::CharStyle::default());
            t.type_path_paint = Some(Box::new(Appearance { items: vec![plate()], ..Default::default() }));
            n.kind = NodeKind::Text(Box::new(t));
        });
        assert!(type_path.breaks_pattern_placement(&before));
        let masked = plain(&|n| n.extras_mut().mask = Some(Box::new(crate::OpacityMask::new(Node::clone(&filled(103, infinite)), true))));
        assert!(masked.breaks_pattern_placement(&before));
        let generated = plain(&|n| {
            let mut g = crate::generated::GeneratedArt::new("test.gen", "Test", Default::default());
            g.pattern_transform = infinite;
            n.extras_mut().generated = Some(Box::new(g));
        });
        assert!(generated.breaks_pattern_placement(&before));
        let mut symbol = before.clone();
        symbol.symbols.push(crate::Symbol { name: "Star".into(), art: filled(104, infinite), dynamic: false });
        assert!(symbol.breaks_pattern_placement(&before));

        // Object 101 had one: deleting an object beside it and grouping it are not refused.
        let had = doc(vec![filled(102, Affine::IDENTITY), filled(101, infinite)]);
        assert!(!doc(vec![filled(101, infinite)]).breaks_pattern_placement(&had));
        assert!(!doc(vec![Arc::new(Node::group(NodeId(105), vec![filled(101, infinite)]))]).breaks_pattern_placement(&had));
        assert!(doc(vec![filled(102, infinite), filled(101, infinite)]).breaks_pattern_placement(&had));
    }

    #[test]
    fn repeater_backdrop_source_selection_stays_fixed_under_copy_rotation() {
        let mut first = sq(105.2, -10.0, 20.0);
        let mut second = sq(110.2, -5.0, 10.0);
        Arc::make_mut(&mut first).name = Some("First".into());
        Arc::make_mut(&mut second).name = Some("Second".into());
        let mut spec = RepeatSpec::repeater(vec![first, second], sq(0.0, 0.0, 100.0));
        let source = spec.source_bounds().expect("source bounds");
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("missing Repeater") };
        grid.clipped = false;
        grid.source_selection = SourceSelection::Backdrop;
        (grid.extent_w, grid.extent_h, grid.space_x, grid.space_y) = (20.0, 20.0, 20.0, 20.0);
        // The middle cell is at (50, 50), on the left edge of the black pixel.
        let to_document = Affine::translate((-14.0, 0.0)) * Affine::scale_non_uniform(64.0, 128.0);
        grid.backdrop.sample = Some(Arc::new(crate::repeater::BackdropSample::new(2, 1, to_document, vec![[255; 3], [0; 3]]).unwrap()));

        let edge = Point::new(50.0, 50.0);
        let instances = spec.instances_from(None, Some(source));
        let middle = instances.iter().position(|copy| copy.center == Some(edge)).expect("a copy on the pixel edge");
        let names = |spec: &RepeatSpec| {
            spec.expand(None)
                .iter()
                .map(|copy| {
                    let [art] = copy.children().expect("a copy group").as_slice() else { panic!("one source per copy") };
                    art.name.clone().expect("a named source")
                })
                .collect::<Vec<_>>()
        };
        let expected = names(&spec);
        assert_eq!(expected[middle], "First");
        assert!(expected.iter().any(|name| name == "Second"));

        let mut rounded_into_white = false;
        for degrees in 1..360 {
            let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("missing Repeater") };
            grid.copy_rotation = f64::from(degrees);
            let instances = spec.instances_from(None, Some(source));
            let copy = &instances[middle];
            assert_eq!(copy.center, Some(edge), "{degrees} degrees");
            let reconstructed = copy.transform * source.center();
            let RepeatKind::Repeater(grid) = &spec.kind else { panic!("missing Repeater") };
            rounded_into_white |= reconstructed.x < edge.x && grid.backdrop_luminance_at(reconstructed) > grid.backdrop_luminance_at(edge);
            assert_eq!(names(&spec), expected, "{degrees} degrees");
        }
        assert!(rounded_into_white, "reconstructing the center from a turned copy must sample the white pixel at some angle");
    }

    #[test]
    fn repeater_selected_source_bounds_match_expanded_art() {
        let mut spec = RepeatSpec::repeater(vec![sq(-800.0, -400.0, 4.0), sq(800.0, 400.0, 7.0)], sq(0.0, 0.0, 100.0));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("missing Repeater") };
        grid.clipped = false;
        grid.extent_w = 20.0;
        grid.extent_h = 20.0;
        grid.space_x = 4.0;
        grid.space_y = 4.0;
        spec.transform(Affine::rotate(std::f64::consts::FRAC_PI_2), false);
        let doc = Document::new(100.0, 100.0);
        let symbols = doc.symbol_boxes();
        let assert_bounds = |measured: Option<Rect>, expanded: Rect| {
            let measured = measured.expect("measured copies");
            assert!(measured.origin().distance(expanded.origin()) < 1e-8, "{measured:?} vs {expanded:?}");
            assert!((measured.width() - expanded.width()).abs() < 1e-8, "{measured:?} vs {expanded:?}");
            assert!((measured.height() - expanded.height()).abs() < 1e-8, "{measured:?} vs {expanded:?}");
        };
        for policy in [SourceSelection::Cycle, SourceSelection::Random, SourceSelection::Backdrop] {
            let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("missing Repeater") };
            grid.source_selection = policy;
            let frame = grid.source_frame();
            let expanded = |doc| {
                let art = spec.expand(doc);
                assert!(art.len() > 1);
                art
            };
            let mut art = expanded(None);
            let expanded_bounds = |art: &[Node]| art.iter().filter_map(Node::geometric_bounds).reduce(|a, b| a.union(b)).expect("expanded copies");
            let cached_bounds = expanded_bounds(&art);
            for copy in &mut art {
                copy.transform(frame, false);
            }
            let nested = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(spec.clone())));
            let count = NestedCount::new(None);
            let interrupted = Cell::new(false);
            SOURCE_LAYOUTS.with(|n| n.set(0));
            assert_bounds(measured_node_bounds(&nested, Affine::IDENTITY, &count, None, &interrupted), cached_bounds);
            let layouts = SOURCE_LAYOUTS.with(|n| n.get());
            assert_bounds(measured_node_bounds(&nested, frame, &count, None, &interrupted), expanded_bounds(&art));
            SOURCE_LAYOUTS.with(|n| assert_eq!(n.get(), layouts, "source-frame measurement reuses the layout"));
            let bounds = expanded(Some(&doc))
                .iter()
                .filter_map(|copy| copy.geometric_bounds_with(&symbols))
                .reduce(|a, b| a.union(b))
                .expect("expanded copies with a document");
            assert_bounds(nested.geometric_bounds_with(&symbols), bounds);
            assert_bounds(spec.bounds(Some(&doc)), bounds);
        }
    }

    /// The corners of the one path each expanded copy draws, in paint order.
    fn copy_corners(copies: &[Node]) -> Vec<Vec<Point>> {
        let corners = |copy: &Node| {
            let [art] = copy.children().expect("a copy group").as_slice() else { panic!("one source per copy") };
            let NodeKind::Path { path, .. } = &art.kind else { panic!("a path") };
            path.subpaths.iter().flat_map(|s| s.anchors.iter().map(|a| a.p)).collect()
        };
        copies.iter().map(corners).collect()
    }

    /// Turning a Repeater that places its sources one at a time gives the copies it had before,
    /// turned, although the box of a triangle has another center along the document's axes.
    #[test]
    fn turning_a_repeater_turns_each_selected_source_in_its_cell() {
        let triangle = |x: f64, y: f64, w: f64, h: f64| {
            let mut path = craft_geom::BezPath::new();
            path.move_to((x, y));
            path.line_to((x + w, y));
            path.line_to((x, y + h));
            path.close_path();
            Arc::new(Node::path(NodeId(1), craft_geom::PathData::from_bezpath(&path), Appearance::default()))
        };
        let about = |m: Affine| Affine::translate((50.0, 50.0)) * m * Affine::translate((-50.0, -50.0));
        let doc = Document::new(100.0, 100.0);
        let mut turns: Vec<Affine> = [20.0, 45.0, 90.0, 137.0].into_iter().map(|deg: f64| about(Affine::rotate(deg.to_radians()))).collect();
        turns.push(about(Affine::scale_non_uniform(-1.0, 1.0) * Affine::rotate(0.4)));
        for geometry in [RepeaterGeometry::Grid, RepeaterGeometry::Random, RepeaterGeometry::Halton, RepeaterGeometry::Sunflower] {
            for policy in [SourceSelection::Cycle, SourceSelection::Random] {
                let mut spec = RepeatSpec::repeater(vec![triangle(30.0, 40.0, 12.0, 5.0), triangle(-9.0, 3.5, 4.0, 14.0)], sq(0.0, 0.0, 100.0));
                let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
                (grid.geometry, grid.source_selection, grid.clipped) = (geometry, policy, false);
                (grid.extent_w, grid.extent_h, grid.space_x, grid.space_y) = (17.0, 13.0, 3.0, 2.0);
                // The boundary's area is not a whole number of Sunflower steps, so rounding keeps the count.
                grid.path_options.spacing = 12.0;
                let before = spec.expand(None);
                assert!(before.len() > 4, "{geometry:?}");
                for m in &turns {
                    let expected: Vec<Node> = before
                        .iter()
                        .map(|copy| {
                            let mut copy = copy.clone();
                            copy.transform(*m, false);
                            copy
                        })
                        .collect();
                    let mut turned = spec.clone();
                    turned.transform(*m, false);
                    let bounds = expected.iter().filter_map(Node::geometric_bounds).reduce(|a, b| a.union(b)).expect("turned copies");
                    for doc in [None, Some(&doc)] {
                        let after = turned.expand(doc);
                        assert_eq!(after.len(), expected.len(), "{geometry:?} {policy:?} {m:?}");
                        for (a, b) in copy_corners(&after).into_iter().flatten().zip(copy_corners(&expected).into_iter().flatten()) {
                            assert!(a.distance(b) < 1e-6, "{geometry:?} {policy:?} {m:?}: {a:?} {b:?}");
                        }
                        let measured = turned.bounds(doc).expect("measured copies");
                        assert!(measured.inflate(1e-6, 1e-6).contains_rect(bounds), "{geometry:?} {policy:?}: {measured:?} holds {bounds:?}");
                    }
                    let exact = doc.symbol_boxes().with_exact_geometry();
                    let measured = turned.bounds_in_frame(&exact, Affine::IDENTITY, false).expect("exact bounds");
                    assert!(
                        measured.inflate(1e-6, 1e-6).contains_rect(bounds) && bounds.inflate(1e-6, 1e-6).contains_rect(measured),
                        "{geometry:?} {policy:?}: {measured:?} {bounds:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn repeater_estimates_center_the_selected_sources() {
        // The box of a turned instance is larger than its art and has another center, and a turned
        // Repeater centers its sources along its own axes.
        for xf in [Affine::IDENTITY, Affine::rotate(0.6)] {
            for angle in [0.0, 25.0, 45.0] {
                repeater_estimate_centers_a_far_symbol(xf, angle);
            }
        }
    }

    fn repeater_estimate_centers_a_far_symbol(xf: Affine, angle: f64) {
        let mut doc = Document::new(100.0, 100.0);
        let mut triangle = craft_geom::BezPath::new();
        triangle.move_to((400.0, 300.0));
        triangle.line_to((408.0, 300.0));
        triangle.line_to((400.0, 306.0));
        triangle.close_path();
        let art = Arc::new(Node::path(NodeId(1), craft_geom::PathData::from_bezpath(&triangle), Appearance::default_art()));
        doc.symbols.push(crate::Symbol { name: "Far".into(), art, dynamic: false });
        let symbol = Arc::new(Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Far".into(), xf }));
        let mut spec = RepeatSpec::repeater(vec![symbol, sq(0.0, 0.0, 5.0)], sq(0.0, 0.0, 100.0));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        (grid.clipped, grid.source_selection, grid.angle) = (false, SourceSelection::Cycle, angle);
        let drawn = {
            let symbols = doc.symbol_boxes();
            let copies = spec.expand(Some(&doc));
            copies.iter().filter_map(|copy| copy.geometric_bounds_with(&symbols)).reduce(|a, b| a.union(b)).expect("expanded copies")
        };
        assert!(drawn.x1 < 200.0, "each source is centered on its cell: {drawn:?}");
        let exact = doc.symbol_boxes().with_exact_geometry();
        let measured = spec.bounds_in_frame(&exact, Affine::IDENTITY, false).expect("measured copies");
        assert!(!exact.geometric_work_limit_hit());
        assert!(measured.inflate(1e-6, 1e-6).contains_rect(drawn) && drawn.inflate(1e-6, 1e-6).contains_rect(measured), "{measured:?} {drawn:?}");

        // The work that laying the copies out takes, without measuring them.
        let work = Cell::new(0);
        let charge = |amount| {
            work.set(work.get() + amount);
            Some(())
        };
        let meter = NestedCount::with_charge(Some(&doc), Some(&charge));
        let (source, interrupted) = spec.budget_source_bounds(&meter);
        assert!(!interrupted);
        assert!(spec.placed_in(source, false, &meter, spec.kept(&meter, meter.nodes(spec.repeated()))).is_some());
        // The allowance runs out while the sources are measured, then while their copies are, and
        // then is enough.
        for left in 0..40 {
            let limited = doc.symbol_boxes().with_exact_geometry();
            limited.charge_repeat_measurement(crate::MAX_SYMBOL_NODES - work.get() - left).unwrap();
            let estimate = spec.bounds_in_frame(&limited, Affine::IDENTITY, false).expect("an estimate");
            assert!(left > 0 || limited.geometric_work_limit_hit());
            assert!(estimate.inflate(1e-9, 1e-9).contains_rect(drawn), "{estimate:?} holds {drawn:?}");
            // A box turned to the Repeater's axes and back is up to twice as large.
            let near = if angle == 0.0 { 8.0 } else { 16.0 };
            assert!(drawn.inflate(near, near).contains_rect(estimate), "{estimate:?} stays near {drawn:?}");
        }
        // An allowance used up before the copies are laid out.
        let spent = doc.symbol_boxes().with_exact_geometry();
        assert!(spent.charge_repeat_measurement(u64::MAX).is_none());
        let estimate = spec.bounds_in_frame(&spent, Affine::IDENTITY, false).expect("an estimate");
        assert!(estimate.inflate(1e-9, 1e-9).contains_rect(drawn), "{estimate:?} holds {drawn:?}");
    }

    #[test]
    fn repeater_reuses_source_choices_when_clipping_adds_edge_cells() {
        let mut first = sq(0.0, 0.0, 8.0);
        let mut second = sq(11.0, 0.0, 6.0);
        Arc::make_mut(&mut first).name = Some("First".into());
        Arc::make_mut(&mut second).name = Some("Second".into());
        let boundary = Node::path(NodeId(2), shapes::ellipse(Rect::new(0.0, 0.0, 111.0, 97.0)), Appearance::default());
        let mut spec = RepeatSpec::repeater(vec![first, second], Arc::new(boundary));
        fn index_copies(copies: &[Arc<Node>]) -> HashMap<(i64, i64), String> {
            copies
                .iter()
                .map(|copy| {
                    let art = &copy.children().expect("one copy group")[0];
                    let center = art.geometric_bounds().expect("source bounds").center();
                    let key = ((center.x * 1e6).round() as i64, (center.y * 1e6).round() as i64);
                    (key, art.name.clone().expect("named source"))
                })
                .collect()
        }
        for policy in [crate::repeater_sources::SourceSelection::Cycle, crate::repeater_sources::SourceSelection::Random] {
            let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("missing Repeater") };
            grid.clipped = true;
            grid.source_selection = policy;
            let clipped = spec.expand(None);
            let before = index_copies(&clipped[0].children().expect("clipping group")[1..]);
            let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("missing Repeater") };
            grid.clipped = false;
            let unclipped: Vec<_> = spec.expand(None).into_iter().map(Arc::new).collect();
            let after = index_copies(&unclipped);
            assert!(!after.is_empty() && before.len() > after.len());
            assert!(after.iter().all(|(center, source)| before.get(center) == Some(source)));
        }
    }

    fn close(a: Vec2, b: Vec2) -> bool {
        (a - b).hypot() < 1e-9
    }

    #[test]
    fn review_color_leaves_nested_boundary_unchanged() {
        let mut spec = repeater(false);
        Arc::make_mut(&mut spec.source[0]).appearance = Appearance::default_art().into();
        let before = spec.boundary().unwrap().clone();
        let mut n = Node::new(NodeId(99), NodeKind::Repeat(spec.clone()));
        let color = Paint::solid(crate::color::Color::rgb(1.0, 0.0, 0.0));
        color_repeat_copy(&mut n, &color);
        let NodeKind::Repeat(r) = &n.kind else { panic!("repeat") };
        assert_eq!(r.boundary().unwrap(), &before);
        assert_eq!(r.repeated()[0].appearance.fill_paint(), color);
        spec = r.clone();
        assert!(!spec.expand(None).is_empty());
    }

    #[test]
    fn review_print_budget_refuses_repeat_before_copying() {
        let mask = || Box::new(crate::node::OpacityMask::new((*sq(0.0, 0.0, 10.0)).clone(), true));
        let mut spec = repeater(true);
        Arc::make_mut(&mut spec.source[0]).extras_mut().mask = Some(mask());
        let mut repeated = Node::new(NodeId(20), NodeKind::Repeat(spec));
        repeated.extras_mut().mask = Some(mask());
        let repeated = Arc::new(repeated);
        let envelope = Node::new(
            NodeId(21),
            NodeKind::Envelope {
                content: vec![Arc::clone(&repeated)],
                kind: Box::new(crate::live::EnvelopeKind::Warp { style: "arc".into(), bend: 30.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                frame: Box::new(Affine::IDENTITY),
                options: Default::default(),
                fidelity: 50.0,
                editing: false,
            },
        );
        for live in [repeated.as_ref(), &envelope] {
            let expected = crate::live::expanded_group_hooks(live, Default::default());
            let need = expected.count_with_masks();
            COPIES_MADE.with(|n| n.set(0));
            assert!(crate::live::expanded_group_bounded(live, Default::default(), need - 1).is_none());
            COPIES_MADE.with(|n| assert_eq!(n.get(), 0, "refusing a layout must precede copying"));

            let (placed, used) = crate::live::expanded_group_bounded(live, Default::default(), need).unwrap();
            assert_eq!(placed, expected);
            assert_eq!(used, need);
        }
    }

    #[test]
    fn review_transformed_clipped_repeater_bounds_include_lone_anchors() {
        let mut r = repeater(true);
        let boundary = Arc::make_mut(r.source.last_mut().unwrap());
        let NodeKind::Path { path, .. } = &mut boundary.kind else { panic!("boundary path") };
        let anchor = Point::new(200.0, 200.0);
        path.subpaths.push(craft_geom::SubPath::polyline(&[anchor], false));
        let n = Arc::new(Node::new(NodeId(20), NodeKind::Repeat(r)));
        let to = Affine::rotate(0.3);
        let actual = measured_node_bounds(&n, to, &NestedCount::new(None), None, &Cell::new(false)).unwrap();
        let point = to * anchor;
        assert!(actual.x1 >= point.x && actual.y1 >= point.y, "{actual:?} excludes {point:?}");
    }

    #[test]
    fn review_warp_wrappers_share_layout_measurements() {
        let mut source = sq(0.0, 0.0, 10.0);
        for depth in 1..=5 {
            let r = RepeatSpec::repeater(vec![source], sq(0.0, 0.0, 20.0));
            let inner = Arc::new(Node::new(NodeId(20), NodeKind::Repeat(r.clone())));
            source = Arc::new(Node::new(
                NodeId(21),
                NodeKind::Envelope {
                    content: vec![inner],
                    kind: Box::new(crate::live::EnvelopeKind::Warp { style: "arc".into(), bend: 0.2, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                    frame: Box::new(Affine::IDENTITY),
                    options: Default::default(),
                    fidelity: 1.0,
                    editing: false,
                },
            ));
            let outer = RepeatSpec::repeater(vec![source.clone()], sq(0.0, 0.0, 50.0));
            SOURCE_LAYOUTS.with(|n| n.set(0));
            assert!(outer.bounds(None).is_some());
            SOURCE_LAYOUTS.with(|n| assert_eq!(n.get(), depth + 1, "one measurement per layout at depth {depth}"));
        }
    }

    #[test]
    fn review_rotated_warp_measures_grid_in_warp_axes() {
        for angle in [0.0, std::f64::consts::FRAC_PI_2] {
            let grid = RepeatSpec {
                kind: RepeatKind::Grid {
                    h_spacing: 3.0,
                    v_spacing: 0.0,
                    rows: 1,
                    cols: 4,
                    grid_type: TileType::Grid,
                    flip_rows: false,
                    flip_cols: false,
                },
                source: vec![sq(0.0, 0.0, 10.0)],
            };
            let content = vec![Arc::new(Node::new(NodeId(20), NodeKind::Repeat(grid)))];
            let kind = crate::live::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
            let frame = Affine::rotate(angle);
            let expected = crate::live::envelope_bounds(&content, &kind, frame, Default::default()).unwrap();
            let warp = Arc::new(Node::new(
                NodeId(21),
                NodeKind::Envelope {
                    content,
                    kind: Box::new(kind),
                    frame: Box::new(frame),
                    options: Default::default(),
                    fidelity: 1.0,
                    editing: false,
                },
            ));
            let outer = RepeatSpec::repeater(vec![warp], sq(0.0, 0.0, 50.0));
            let actual = outer.source_bounds().unwrap();
            assert!((actual.width() - expected.width()).abs() < 1e-9, "{angle}: {actual:?} vs {expected:?}");
            assert!((actual.height() - expected.height()).abs() < 1e-9, "{angle}: {actual:?} vs {expected:?}");
        }
    }

    #[test]
    fn review_warp_grid_bounds_use_the_straightened_frame() {
        let grid = RepeatSpec {
            kind: RepeatKind::Grid {
                h_spacing: 9.0,
                v_spacing: 0.0,
                rows: 1,
                cols: 4,
                grid_type: TileType::Grid,
                flip_rows: false,
                flip_cols: false,
            },
            source: vec![sq(0.0, 0.0, 10.0)],
        };
        let angle = 0.4;
        let frame = Affine::rotate(angle) * Affine::scale_non_uniform(2.0, 0.75);
        let to = Affine::rotate(-angle);
        let mut warp = Node::new(
            NodeId(21),
            NodeKind::Envelope {
                content: vec![Arc::new(Node::new(NodeId(20), NodeKind::Repeat(grid)))],
                kind: Box::new(crate::live::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                frame: Box::new(Affine::IDENTITY),
                options: Default::default(),
                fidelity: 1.0,
                editing: false,
            },
        );
        warp.transform(frame, false);
        let mut transformed = warp.clone();
        transformed.transform(to, false);
        let NodeKind::Envelope { frame, .. } = &transformed.kind else { panic!("Warp") };
        assert_eq!(**frame, Affine::IDENTITY);
        let expected = transformed.geometric_bounds().unwrap();
        let mut outer = RepeatSpec::repeater(vec![Arc::new(warp)], sq(0.0, 0.0, 100.0));
        let RepeatKind::Repeater(grid) = &mut outer.kind else { panic!("Repeater") };
        grid.angle = angle.to_degrees();
        let RepeatKind::Repeater(grid) = &outer.kind else { panic!("Repeater") };
        let measured = outer.source_in_frame(grid, outer.source_bounds(), &NestedCount::new(None)).unwrap().unwrap();
        assert!((expected.width() - measured.width()).abs() < 1e-9, "{measured:?} vs {expected:?}");
        assert!((expected.height() - measured.height()).abs() < 1e-9, "{measured:?} vs {expected:?}");
    }

    #[test]
    fn repeater_measurement_keeps_a_nested_envelopes_frame_reset() {
        let angle = std::f64::consts::FRAC_PI_2;
        let envelope = |id, content, bend, frame| {
            Arc::new(Node::new(
                NodeId(id),
                NodeKind::Envelope {
                    content,
                    kind: Box::new(crate::live::EnvelopeKind::Warp { style: "arc".into(), bend, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
                    frame: Box::new(frame),
                    options: Default::default(),
                    fidelity: 50.0,
                    editing: false,
                },
            ))
        };
        let inner = envelope(30, vec![sq(0.0, 0.0, 100.0)], 100.0, Affine::rotate(-angle) * Affine::scale_non_uniform(2.0, 1.0));
        let outer = envelope(31, vec![inner], 0.0, Affine::rotate(angle));
        let to = Affine::rotate(angle);
        let mut transformed = (*outer).clone();
        transformed.transform(to, true);
        let expected = transformed.geometric_bounds().unwrap();
        let measured = measured_node_bounds(&outer, to, &NestedCount::new(None), None, &Cell::new(false)).unwrap();
        assert!((expected.width() - measured.width()).abs() < 1e-9, "{measured:?} vs {expected:?}");
        assert!((expected.height() - measured.height()).abs() < 1e-9, "{measured:?} vs {expected:?}");
    }

    #[test]
    fn review_warp_empty_and_invalid_measurements_remain_cached() {
        for invalid in [false, true] {
            let mut inner = repeater(false);
            if invalid {
                let RepeatKind::Repeater(g) = &mut inner.kind else { panic!("grid") };
                g.extent_w = 0.0;
            } else {
                inner.source.remove(0);
            }
            let envelope = Arc::new(Node::new(
                NodeId(30),
                NodeKind::Envelope {
                    content: vec![Arc::new(Node::new(NodeId(31), NodeKind::Repeat(inner)))],
                    kind: Box::new(crate::live::EnvelopeKind::Warp { style: "arc".into(), bend: 0.2, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                    frame: Box::new(Affine::IDENTITY),
                    options: Default::default(),
                    fidelity: 1.0,
                    editing: false,
                },
            ));
            let outer = RepeatSpec::repeater(vec![envelope], sq(0.0, 0.0, 50.0));
            let count = NestedCount::new(None);
            assert!(outer.measured_layout(&count).bounds.is_none());
            let measured = SOURCE_LAYOUTS.with(|n| n.get());
            assert!(outer.measured_layout(&count).bounds.is_none());
            SOURCE_LAYOUTS.with(|n| assert_eq!(n.get(), measured));
        }
    }

    #[test]
    fn review_rotated_warp_reuses_failed_layout_for_blank_type_pass() {
        let mut inner = repeater(false);
        let RepeatKind::Repeater(grid) = &mut inner.kind else { panic!("grid") };
        grid.extent_w = 0.0;
        let envelope = Arc::new(Node::new(
            NodeId(30),
            NodeKind::Envelope {
                content: vec![Arc::new(Node::new(NodeId(31), NodeKind::Repeat(inner)))],
                kind: Box::new(crate::live::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                frame: Box::new(Affine::rotate(0.5)),
                options: Default::default(),
                fidelity: 1.0,
                editing: false,
            },
        ));
        let outer = RepeatSpec::repeater(vec![envelope], sq(0.0, 0.0, 50.0));
        SOURCE_LAYOUTS.with(|n| n.set(0));
        assert!(outer.source_bounds().is_none());
        SOURCE_LAYOUTS.with(|n| assert_eq!(n.get(), 1, "both type passes share the refused layout"));
    }

    #[test]
    fn repeater_review_boundary_allows_only_insertion_below() {
        let mut doc = Document::new(200.0, 200.0);
        let mut r = repeater(true);
        for child in &mut r.source {
            Arc::make_mut(child).id = doc.alloc_id();
        }
        let boundary = r.boundary().unwrap().id;
        let parent = doc.alloc_id();
        doc.insert(None, 0, Node::new(parent, NodeKind::Repeat(r))).unwrap();
        let copy = || Node::path(NodeId(100), shapes::rectangle(Rect::new(0.0, 0.0, 2.0, 2.0)), Appearance::default());
        let before = doc.clone();
        assert!(doc.insert_beside(vec![(boundary, vec![copy()])], false).is_err());
        assert!(doc.insert_beside(vec![(boundary, vec![copy()])], true).is_err());
        assert!(doc.remove_many(&[boundary]).is_err());
        assert_eq!(doc, before);
        doc.insert_below(vec![(boundary, vec![copy()])]).unwrap();
        let NodeKind::Repeat(r) = &doc.node(parent).unwrap().kind else { panic!("repeat") };
        assert_eq!(r.boundary().unwrap().id, boundary);
        assert_eq!(r.repeated().last().unwrap().id, NodeId(100));
        let before = doc.clone();
        assert!(doc.insert_below(vec![(NodeId(999), vec![copy()])]).is_err());
        assert!(doc.insert_below(vec![(boundary, vec![]), (boundary, vec![])]).is_err());
        assert_eq!(doc, before);
    }

    /// Room for copies is taken for the sources that the copies draw, each counted once: a source that
    /// no copy draws on its own isn't counted.
    #[test]
    fn only_the_sources_that_are_copied_are_counted_for_the_room() {
        let mut repeat = repeater(false);
        let first = Arc::new(Node { id: NodeId(11), ..(*repeat.source[0]).clone() });
        let second = Arc::new(Node { id: NodeId(12), ..(*first).clone() });
        repeat.source.splice(0..1, [first, second]);
        let placed = |source| RepeatInstance { transform: Affine::IDENTITY, center: None, color: None, ordinal: 0, source };
        for (source, counted) in [(Some(1), vec![NodeId(12)]), (None, vec![NodeId(11), NodeId(12)])] {
            let asked = std::cell::RefCell::new(vec![]);
            let held = |n: &Node| {
                asked.borrow_mut().push(n.id);
                4
            };
            let instances = vec![placed(source), placed(source), placed(source)];
            let (kept, made) = crate::live::with_copy_room(100, || repeat.in_copy_room(instances, &held));
            assert_eq!((kept.len(), made.copied, made.cut), (3, true, false), "source {source:?}");
            assert_eq!(asked.into_inner(), counted, "source {source:?}");
        }
    }

    /// A copy that samples its color takes room for the anchors of its source alone. One that keeps the
    /// source's gradient takes room for the stops too.
    #[test]
    fn a_copy_in_one_sampled_color_takes_no_room_for_gradient_stops() {
        use vectorcraft_color::{Gradient, GradientPaint, GradientStop};
        let mut repeat = repeater(false);
        let stops = (0..=100u8).map(|i| GradientStop::new(f32::from(i) / 100.0, Color::BLACK)).collect();
        let fill = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        Arc::make_mut(&mut repeat.source[0]).appearance = Appearance::basic(fill, Paint::None, 0.0).into();
        let held = |n: &Node| crate::live::drawn_anchors(n, &HashSet::new());
        let placed = |color| RepeatInstance { transform: Affine::IDENTITY, center: None, color, ordinal: 0, source: None };
        for (color, copies) in [(Some([10, 20, 30]), 3), (None, 1)] {
            // The room is four times this: enough for two copies of 4 anchors, not for one with 99 stops more.
            let instances = vec![placed(color), placed(color), placed(color)];
            let (kept, made) = crate::live::with_copy_room(2, || repeat.in_copy_room(instances, &held));
            assert_eq!((kept.len(), made.cut), (copies, copies == 1), "{color:?}");
        }
    }

    #[test]
    fn wrap_keeps_a_template_repeaters_last_source() {
        use crate::repeater_template::{RepeaterTemplate, TemplateArea};
        let mut doc = Document::new(200.0, 200.0);
        let mut r = repeater(true);
        for child in &mut r.source {
            Arc::make_mut(child).id = doc.alloc_id();
        }
        Arc::make_mut(&mut r.source[0]).name = Some("Tile".into());
        let source = r.source[0].id;
        let RepeatKind::Repeater(grid) = &mut r.kind else { panic!("a Repeater") };
        grid.geometry = RepeaterGeometry::Template;
        grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "Tile".into(), bounds: Rect::new(0.0, 0.0, 20.0, 20.0) }]).map(Box::new);
        let (parent, group) = (doc.alloc_id(), doc.alloc_id());
        doc.insert(None, 0, Node::new(parent, NodeKind::Repeat(r))).unwrap();

        let before = doc.clone();
        assert!(doc.wrap(&[source], |nodes| Node::group(group, nodes)).is_err(), "an unnamed group matches no area");
        assert_eq!(doc, before);

        let named = |nodes| Node { name: Some("Tile".into()), ..Node::group(group, nodes) };
        assert_eq!(doc.wrap(&[source], named), Ok(group));
        assert_eq!(doc.parent_of(source), Some(group));
    }

    #[test]
    fn wrap_measures_template_sources_along_the_repeaters_axes() {
        use crate::repeater_template::{RepeaterTemplate, TemplateArea};
        for (angle, placed) in [(0.0, false), (45.0, true)] {
            let mut doc = Document::new(200.0, 200.0);
            let mut r = repeater(true);
            let mut line = Node::path(NodeId(0), shapes::line(Point::new(0.0, 20.0), Point::new(10.0, 20.0)), Appearance::default());
            line.name = Some("Tile".into());
            r.source.insert(0, Arc::new(line));
            for child in &mut r.source {
                Arc::make_mut(child).id = doc.alloc_id();
            }
            Arc::make_mut(&mut r.source[1]).name = Some("Tile".into());
            let square = r.source[1].id;
            let RepeatKind::Repeater(grid) = &mut r.kind else { panic!("a Repeater") };
            grid.angle = angle;
            grid.geometry = RepeaterGeometry::Template;
            grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "Tile".into(), bounds: Rect::new(0.0, 0.0, 20.0, 20.0) }]).map(Box::new);
            let (parent, group) = (doc.alloc_id(), doc.alloc_id());
            doc.insert(None, 0, Node::new(parent, NodeKind::Repeat(r))).unwrap();
            // The level line that is left has a height only along turned axes.
            assert_eq!(doc.wrap(&[square], |nodes| Node::group(group, nodes)).is_ok(), placed, "angle {angle}");
        }
    }

    #[test]
    fn transform_review_interrupted_nested_repeaters_keep_outer_bounds() {
        let doc = Document::new(200.0, 200.0);
        let frame = Affine::rotate(0.2);
        for (clipped, wrapped) in [(false, false), (true, false), (true, true)] {
            for empty in [false, true] {
                let mut inner = repeater(clipped);
                if empty {
                    inner.source[0] = sq(0.0, 0.0, 0.0);
                }
                let inner = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(inner)));
                let source = if wrapped {
                    let group = Arc::new(Node::group(NodeId(4), vec![inner]));
                    let grid = RepeatSpec::grid(vec![group], 5.0, 5.0);
                    if !empty {
                        let exact = grid.bounds_in_frame(&doc.symbol_boxes().with_exact_geometry(), frame, false).unwrap();
                        let limited = doc.symbol_boxes().with_exact_geometry();
                        limited.charge_repeat_measurement(crate::MAX_SYMBOL_NODES - 10).unwrap();
                        SOURCE_LAYOUTS.with(|n| n.set(0));
                        let estimate = grid.bounds_in_frame(&limited, frame, false).unwrap();
                        assert_eq!(SOURCE_LAYOUTS.with(std::cell::Cell::get), 1, "reuse the interrupted source estimate");
                        assert!(estimate.inflate(1e-9, 1e-9).contains_rect(exact));
                    }
                    Arc::new(Node::new(NodeId(5), NodeKind::Repeat(grid)))
                } else {
                    inner
                };
                let mut outer = repeater(clipped);
                outer.source[0] = source;
                let RepeatKind::Repeater(grid) = &mut outer.kind else { panic!("expected a Repeater") };
                grid.angle = 23.0;
                let exact = outer.bounds_in_frame(&doc.symbol_boxes().with_exact_geometry(), frame, false);
                assert_eq!(exact.is_none(), empty);

                let limited = doc.symbol_boxes().with_exact_geometry();
                limited.charge_repeat_measurement(crate::MAX_SYMBOL_NODES - 10).unwrap();
                let estimate = outer.bounds_in_frame(&limited, frame, false);
                if !empty {
                    assert!(limited.geometric_work_limit_hit());
                }
                assert_eq!(estimate.is_none(), empty, "clipped={clipped}, wrapped={wrapped}, empty={empty}");
                if let (Some(estimate), Some(exact)) = (estimate, exact) {
                    assert!(estimate.inflate(1e-9, 1e-9).contains_rect(exact));
                }
            }
        }
    }

    #[test]
    fn repeater_estimates_cover_nested_grids_in_flipped_copies() {
        // A Grid lays its tiles out along the document's axes from wherever its placed source
        // is, so a flipped copy of a Grid does not draw the flipped box of the Grid it copies. In
        // a turned grid the flips reflect the copies across turned lines.
        use crate::repeater::RepeaterFlips;
        let doc = Document::new(200.0, 200.0);
        let flipped = RepeaterFlips { columns_horizontal: true, rows_vertical: true, ..RepeaterFlips::default() };
        let across = RepeaterFlips { columns_horizontal: true, ..RepeaterFlips::default() };
        for (flips, angle) in [(flipped, 0.0), (across, 90.0), (flipped, 30.0)] {
            let mut nested = RepeatSpec::grid(vec![sq(0.0, 0.0, 10.0)], 0.0, 0.0);
            let RepeatKind::Grid { rows, cols, .. } = &mut nested.kind else { panic!("expected a grid") };
            (*rows, *cols) = (1, 3);
            let nested = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(nested)));
            let mut outer = repeater(false);
            outer.source[0] = nested;
            let RepeatKind::Repeater(grid) = &mut outer.kind else { panic!("expected a Repeater") };
            (grid.flips, grid.angle) = (flips, angle);
            let node = Node::new(NodeId(4), NodeKind::Repeat(outer.clone()));

            let exact = doc.symbol_boxes().with_exact_geometry();
            let copies = outer.expand(Some(&doc));
            assert!(copies.len() > 1);
            let drawn = copies.iter().filter_map(|copy| copy.geometric_bounds_with(&exact)).reduce(|a, b| a.union(b)).unwrap();
            assert!(!exact.geometric_work_limit_hit());
            assert!(node.geometric_bounds_with(&exact).unwrap().inflate(1e-9, 1e-9).contains_rect(drawn));

            // With the measurement allowance used up, the estimate still encloses every drawn copy.
            let limited = doc.symbol_boxes().with_exact_geometry();
            limited.charge_repeat_measurement(crate::MAX_SYMBOL_NODES - 10).unwrap();
            let estimate = node.geometric_bounds_with(&limited).unwrap();
            assert!(limited.geometric_work_limit_hit());
            assert!(estimate.inflate(1e-9, 1e-9).contains_rect(drawn), "flips={flips:?} angle={angle}: {estimate:?} {drawn:?}");

            // So does the estimate made before the copies are laid out.
            let interrupted = outer.interrupted_repeater_bounds(Affine::IDENTITY, || 0.0, &NestedCount::new(Some(&doc))).unwrap();
            assert!(interrupted.inflate(1e-9, 1e-9).contains_rect(drawn), "flips={flips:?} angle={angle}: {interrupted:?} {drawn:?}");

            // And the estimate made after they are laid out.
            let laid_out = estimate_after_layout(&doc, &outer);
            assert!(laid_out.inflate(1e-9, 1e-9).contains_rect(drawn), "flips={flips:?} angle={angle}: {laid_out:?} {drawn:?}");
        }
    }

    /// The bounds of a Repeater when the measurement allowance runs out once its copies are laid out.
    fn estimate_after_layout(doc: &Document, repeat: &RepeatSpec) -> Rect {
        let work = std::cell::Cell::new(0);
        let charge = |amount| {
            work.set(work.get() + amount);
            Some(())
        };
        let meter = NestedCount::with_charge(None, Some(&charge));
        let (source, interrupted) = repeat.budget_source_bounds(&meter);
        let kept = repeat.kept(&meter, meter.nodes(repeat.repeated()));
        assert!(repeat.laid_out_in(source, interrupted, &meter, kept).is_some_and(|placements| !placements.kept.is_empty()));
        let limited = doc.symbol_boxes().with_exact_geometry();
        limited.charge_repeat_measurement(crate::MAX_SYMBOL_NODES - work.get()).unwrap();
        let laid_out = repeat.bounds_in_frame(&limited, Affine::IDENTITY, false).unwrap();
        assert!(limited.geometric_work_limit_hit());
        let interrupted = repeat.interrupted_repeater_bounds(Affine::IDENTITY, || 0.0, &NestedCount::new(Some(doc)));
        assert_ne!(Some(laid_out), interrupted, "the copies were laid out");
        laid_out
    }

    /// A one-row Grid Repeat of `source` with `cols` columns.
    fn row_of(source: Arc<Node>, cols: u32, flip: bool) -> RepeatSpec {
        let mut row = RepeatSpec::grid(vec![source], 0.0, 0.0);
        let RepeatKind::Grid { rows, cols: columns, flip_cols, .. } = &mut row.kind else { panic!("expected a grid") };
        (*rows, *columns, *flip_cols) = (1, cols, flip);
        row
    }

    #[test]
    fn estimates_cover_flips_inside_copies_that_only_move() {
        // A row that flips its second copy of a three-tile Grid draws to x = 80, past its measured
        // box, which ends at 60. The copies of that row are not flipped themselves.
        let doc = Document::new(200.0, 200.0);
        let inner = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(row_of(sq(0.0, 0.0, 10.0), 3, false))));
        let flipping = Arc::new(Node::new(NodeId(4), NodeKind::Repeat(row_of(inner, 2, true))));
        // The centers of the Repeater's outer columns are half a unit inside its boundary.
        let boundary = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 121.0, 10.0)), Appearance::default_art());
        let mut repeater = RepeatSpec::repeater(vec![flipping.clone()], Arc::new(boundary));
        let RepeatKind::Repeater(grid) = &mut repeater.kind else { panic!("expected a Repeater") };
        (grid.extent_w, grid.extent_h, grid.space_x, grid.space_y, grid.content, grid.clipped) = (60.0, 10.0, 0.0, 0.0, 100.0, false);
        for outer in [row_of(flipping, 1, false), repeater] {
            let exact = doc.symbol_boxes().with_exact_geometry();
            let drawn = outer.expand(Some(&doc)).iter().filter_map(|copy| copy.geometric_bounds_with(&exact)).reduce(|a, b| a.union(b)).unwrap();
            assert!(!exact.geometric_work_limit_hit());

            let limited = doc.symbol_boxes().with_exact_geometry();
            limited.charge_repeat_measurement(crate::MAX_SYMBOL_NODES - 10).unwrap();
            let mut estimates = vec![outer.bounds_in_frame(&limited, Affine::IDENTITY, false).unwrap()];
            assert!(limited.geometric_work_limit_hit());
            if matches!(outer.kind, RepeatKind::Repeater(_)) {
                estimates.push(estimate_after_layout(&doc, &outer));
            }
            for estimate in estimates {
                assert!(estimate.inflate(1e-9, 1e-9).contains_rect(drawn), "{:?}: {estimate:?} {drawn:?}", outer.kind);
            }
        }
    }

    #[test]
    fn estimates_cover_flipped_bricks_with_a_custom_offset() {
        // The second row or column of the nested bricks is shifted by 9 units, so the flipped copy
        // steps its farthest brick 29 units past the box of the bricks it copies.
        let doc = Document::new(200.0, 200.0);
        for by_row in [true, false] {
            let (offset, size) = (0.9, if by_row { (2, 3) } else { (3, 2) });
            let mut bricks = row_of(sq(0.0, 0.0, 10.0), 1, false);
            let RepeatKind::Grid { rows, cols, grid_type, .. } = &mut bricks.kind else { panic!("expected a grid") };
            (*rows, *cols) = size;
            *grid_type = if by_row { TileType::BrickByRow { offset } } else { TileType::BrickByColumn { offset } };
            let mut outer = row_of(Arc::new(Node::new(NodeId(3), NodeKind::Repeat(bricks))), 1, false);
            let RepeatKind::Grid { rows, cols, flip_rows, flip_cols, .. } = &mut outer.kind else { panic!("expected a grid") };
            (*rows, *cols, *flip_rows, *flip_cols) = if by_row { (1, 2, false, true) } else { (2, 1, true, false) };
            let exact = doc.symbol_boxes().with_exact_geometry();
            let drawn = outer.expand(Some(&doc)).iter().filter_map(|copy| copy.geometric_bounds_with(&exact)).reduce(|a, b| a.union(b)).unwrap();
            assert!(!exact.geometric_work_limit_hit());
            let limited = doc.symbol_boxes().with_exact_geometry();
            assert!(limited.charge_repeat_measurement(u64::MAX).is_none());
            let estimate = outer.bounds_in_frame(&limited, Affine::IDENTITY, false).unwrap();
            assert!(estimate.inflate(1e-9, 1e-9).contains_rect(drawn), "by_row={by_row}: {estimate:?} {drawn:?}");
        }
    }

    #[test]
    fn estimates_cover_flipped_grids_placed_one_source_at_a_time() {
        let doc = Document::new(200.0, 200.0);
        let grid_of_three = |id| Arc::new(Node::new(NodeId(id), NodeKind::Repeat(row_of(sq(0.0, 0.0, 10.0), 3, false))));
        let boundary = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 61.0, 10.0)), Appearance::default_art());
        let mut outer = RepeatSpec::repeater(vec![grid_of_three(3), grid_of_three(4)], Arc::new(boundary));
        let RepeatKind::Repeater(grid) = &mut outer.kind else { panic!("expected a Repeater") };
        (grid.extent_w, grid.extent_h, grid.space_x, grid.space_y, grid.content, grid.clipped) = (30.0, 10.0, 0.0, 0.0, 100.0, false);
        (grid.flips.columns_horizontal, grid.source_selection) = (true, SourceSelection::Cycle);
        let exact = doc.symbol_boxes().with_exact_geometry();
        let copies = outer.expand(Some(&doc));
        let sources: Vec<_> = copies.iter().map(|copy| copy.children().map_or(0, |sources| sources.len())).collect();
        assert_eq!(sources, [1, 1, 1]);
        let drawn = copies.iter().filter_map(|copy| copy.geometric_bounds_with(&exact)).reduce(|a, b| a.union(b)).unwrap();
        let laid_out = estimate_after_layout(&doc, &outer);
        assert!(laid_out.inflate(1e-9, 1e-9).contains_rect(drawn), "{laid_out:?} {drawn:?}");
        let interrupted = outer.interrupted_repeater_bounds(Affine::IDENTITY, || 0.0, &NestedCount::new(Some(&doc))).unwrap();
        assert!(interrupted.inflate(1e-9, 1e-9).contains_rect(drawn), "{interrupted:?} {drawn:?}");
    }

    #[test]
    fn the_reach_of_a_nested_repeater_covers_its_flipped_copies() {
        let doc = Document::new(200.0, 200.0);
        let inner = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(row_of(sq(0.0, 0.0, 10.0), 3, false))));
        let boundary = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 61.0, 10.0)), Appearance::default_art());
        let mut nested = RepeatSpec::repeater(vec![inner], Arc::new(boundary));
        let RepeatKind::Repeater(grid) = &mut nested.kind else { panic!("expected a Repeater") };
        (grid.extent_w, grid.extent_h, grid.space_x, grid.space_y, grid.content, grid.clipped) = (30.0, 10.0, 0.0, 0.0, 100.0, false);
        grid.flips.columns_horizontal = true;
        let exact = doc.symbol_boxes().with_exact_geometry();
        let drawn = nested.expand(Some(&doc)).iter().filter_map(|copy| copy.geometric_bounds_with(&exact)).reduce(|a, b| a.union(b)).unwrap();
        let count = NestedCount::new(None);
        let measured = nested.measured_layout(&count).bounds.unwrap();
        assert!(!measured.inflate(1e-9, 1e-9).contains_rect(drawn), "{measured:?} {drawn:?}");
        let node = [Arc::new(Node::new(NodeId(4), NodeKind::Repeat(nested)))];
        let (x, y) = turned_grid_excess(&node, Placing::of(Affine::IDENTITY), &count);
        assert!(measured.inflate(x + 1e-9, y + 1e-9).contains_rect(drawn), "{measured:?} {x} {y} {drawn:?}");
    }

    #[test]
    fn estimates_follow_only_the_clipping_path_of_a_clipping_group() {
        let doc = Document::new(200.0, 200.0);
        let inner = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(row_of(sq(0.0, 0.0, 10.0), 3, false))));
        let flipping = Arc::new(Node::new(NodeId(4), NodeKind::Repeat(row_of(inner, 2, true))));
        let children = vec![sq(0.0, 0.0, 20.0), flipping];
        let clipped = Arc::new(Node::new(NodeId(5), NodeKind::Group { children, clip: true }));
        let limited = doc.symbol_boxes().with_exact_geometry();
        assert!(limited.charge_repeat_measurement(u64::MAX).is_none());
        let estimate = row_of(clipped, 2, true).bounds_in_frame(&limited, Affine::IDENTITY, false).unwrap();
        let drawn = Rect::new(0.0, 0.0, 40.0, 20.0);
        assert!(estimate.inflate(1e-9, 1e-9).contains_rect(drawn) && drawn.inflate(1e-9, 1e-9).contains_rect(estimate), "{estimate:?}");
    }

    /// A Repeat of a clip group measures and spaces its copies by the objects in the clipping path
    /// that clip: a symbol instance, a guide and a hidden member beside the square change nothing.
    #[test]
    fn a_repeat_of_a_clip_group_is_spaced_by_what_clips() {
        let doc = Document::new(400.0, 400.0);
        let square = sq(0.0, 0.0, 10.0);
        let xf = Affine::translate((300.0, 0.0));
        let instance = Arc::new(Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Dot".into(), xf }));
        let (mut guide, mut hidden) = (sq(300.0, 0.0, 10.0), sq(300.0, 0.0, 10.0));
        if let NodeKind::Path { guide, .. } = &mut Arc::make_mut(&mut guide).kind {
            *guide = true;
        }
        Arc::make_mut(&mut hidden).visible = false;
        let clip = |mask: Node| Arc::new(Node::new(NodeId(5), NodeKind::Group { children: vec![Arc::new(mask), sq(0.0, 0.0, 400.0)], clip: true }));
        let plain = RepeatSpec::grid(vec![square.clone()], 5.0, 2.0);
        let turn = Affine::rotate(0.5);
        let measured = |n: &Arc<Node>| measured_node_bounds(n, turn, &NestedCount::new(None), None, &Cell::new(false));
        for other in [instance.clone(), guide, hidden] {
            let group = Node::group(NodeId(3), vec![square.clone(), other]);
            let nested = (*clip(group.clone())).clone();
            for mask in [group, nested] {
                let source = clip(mask);
                assert_eq!(measured(&source), measured(&square), "in a turned frame");
                let repeat = RepeatSpec::grid(vec![source], 5.0, 2.0);
                assert_eq!(repeat.transforms(None), plain.transforms(None));
                assert_eq!(repeat.bounds(None), Some(Rect::new(0.0, 0.0, 40.0, 34.0)));
                let node = Node::new(NodeId(6), NodeKind::Repeat(repeat));
                assert_eq!(node.geometric_bounds_with(&doc.symbol_boxes()), Some(Rect::new(0.0, 0.0, 40.0, 34.0)));
            }
        }
        // Nothing clips, so nothing shows and the source has no box.
        assert_eq!(measured(&clip(Node::group(NodeId(3), vec![instance]))), None);
    }

    /// Evaluating a Repeat that clips only in part counts its copies toward the measuring allowance: a
    /// refused charge interrupts the measurement.
    #[test]
    fn measuring_a_partial_live_clip_charges_for_its_copies() {
        use craft_geom::kurbo::Shape as _;

        let instance = Arc::new(Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::translate((300.0, 0.0)) }));
        let mask = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(RepeatSpec::grid(vec![sq(0.0, 0.0, 20.0), instance], 5.0, 5.0))));
        let source_work = crate::symbols::geometric_measurement_cost(&mask, true);
        let group = Arc::new(Node::group(NodeId(4), vec![mask.clone()]));
        let clip = Arc::new(Node::new(NodeId(5), NodeKind::Group { children: vec![group, sq(0.0, 0.0, 400.0)], clip: true }));
        let measure = |allowance: u64| {
            let remaining = Cell::new(allowance);
            let charge = |work| {
                remaining.set(remaining.get().checked_sub(work)?);
                Some(())
            };
            let count = NestedCount::with_charge(None, Some(&charge));
            let interrupted = Cell::new(false);
            let bounds = measured_node_bounds(&clip, Affine::IDENTITY, &count, None, &interrupted);
            (bounds, interrupted.get())
        };
        assert!(mask.clips_in_part());
        assert!(measure(source_work).1);
        let region = mask.clip_shapes(None).into_iter().map(|(path, _)| path.bounding_box()).reduce(|a, b| a.union(b));
        assert!(region.is_some());
        assert_eq!(measure(100_000), (region, false));
    }

    /// Evaluating a blend that clips only in part counts the shapes of its steps toward the measuring
    /// allowance: an allowance that takes no more than its keys interrupts the measurement, which then
    /// gives the box of the whole blend as an estimate.
    #[test]
    fn measuring_a_partial_blend_clip_charges_for_its_steps() {
        use craft_geom::kurbo::Shape as _;

        let key = |id: u64, y: f64| {
            let instance = Node::new(NodeId(id + 1), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::translate((300.0, y)) });
            Arc::new(Node::group(NodeId(id), vec![sq(0.0, y, 20.0), Arc::new(instance)]))
        };
        let spec = crate::live::BlendSpec { spacing: crate::live::BlendSpacing::Steps(100), ..Default::default() };
        let mask = Arc::new(Node::new(NodeId(3), NodeKind::Blend { children: vec![key(10, 0.0), key(20, 60.0)], spec: Box::new(spec) }));
        let clip = Arc::new(Node::new(NodeId(5), NodeKind::Group { children: vec![mask.clone(), sq(0.0, 0.0, 400.0)], clip: true }));
        let measure = |allowance: u64| {
            let remaining = Cell::new(allowance);
            let charge = |work| {
                remaining.set(remaining.get().checked_sub(work)?);
                Some(())
            };
            let count = NestedCount::with_charge(None, Some(&charge));
            let interrupted = Cell::new(false);
            let bounds = measured_node_bounds(&clip, Affine::IDENTITY, &count, None, &interrupted);
            (bounds, interrupted.get())
        };
        let keys = crate::symbols::geometric_measurement_cost(&mask, true)
            + NestedCount::new(None).geometry().nodes(std::slice::from_ref(&mask)).copies as u64;
        let shapes = mask.evaluated_clip().unwrap().size as u64;
        assert!(shapes > keys, "{shapes} for the shapes, {keys} for the keys");
        let region = mask.clip_shapes(None).into_iter().map(|(path, _)| path.bounding_box()).reduce(|a, b| a.union(b));
        let whole = measured_node_bounds(&mask, Affine::IDENTITY, &NestedCount::new(None), None, &Cell::new(false));
        assert!(region.unwrap().width() + 10.0 < whole.unwrap().width(), "{region:?} in {whole:?}");
        assert_eq!(measure(shapes - 1), (whole, true));
        assert_eq!(measure(shapes), (region, false));
    }

    /// A Grid hidden in the clipping path of a clip group adds no reach to the group's copies.
    #[test]
    fn a_hidden_grid_in_a_clipping_path_adds_no_reach() {
        let mut row = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(row_of(sq(0.0, 0.0, 10.0), 3, false))));
        let count = NestedCount::new(None);
        let flipped = Placing::of(Affine::FLIP_X);
        let reach = |n: &Arc<Node>| clamped_grid_reach(std::slice::from_ref(n), 0.0, 1.0, &count, &mut ReachMemo::default());
        let excess = |n: &Arc<Node>| turned_grid_excess(std::slice::from_ref(n), flipped, &count);
        assert!(excess(&row).0 > 0.0 && reach(&row) > 0.0, "the Grid shown on its own");
        Arc::make_mut(&mut row).visible = false;
        let mask = Arc::new(Node::group(NodeId(4), vec![sq(0.0, 0.0, 20.0), row]));
        let clip = Arc::new(Node::new(NodeId(5), NodeKind::Group { children: vec![mask, sq(0.0, 0.0, 20.0)], clip: true }));
        assert_eq!(excess(&clip), (0.0, 0.0));
        assert_eq!(reach(&clip), 0.0);
    }

    /// A clip group whose clipping path clips to an overlap, itself or in a group in it, measures as that
    /// overlap, and a Grid that it clips adds no reach to the group's copies.
    #[test]
    fn a_clip_group_measures_as_the_overlap_in_its_clipping_path() {
        let mut overlap = Node::group(NodeId(4), vec![sq(0.0, 0.0, 20.0), sq(10.0, 0.0, 20.0)]);
        overlap.extras_mut().clip_intersect = true;
        // This effect keeps the box on the plain geometry when another test registers a region.
        overlap.appearance.effects.push(crate::Effect { id: "test.plain".into(), params: serde_json::json!({}), visible: true });
        let nested = Node::group(NodeId(6), vec![Arc::new(overlap.clone())]);
        let row = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(row_of(sq(0.0, 0.0, 10.0), 3, false))));
        let (count, interrupted) = (NestedCount::new(None), Cell::new(false));
        for (place, mask) in [("the clipping path", overlap), ("in a group", nested)] {
            let clip = Arc::new(Node::new(NodeId(5), NodeKind::Group { children: vec![Arc::new(mask), row.clone()], clip: true }));
            let moved = Affine::translate((5.0, 0.0));
            assert_eq!(measured_node_bounds(&clip, Affine::IDENTITY, &count, None, &interrupted), Some(Rect::new(10.0, 0.0, 20.0, 20.0)), "{place}");
            assert_eq!(measured_node_bounds(&clip, moved, &count, None, &interrupted), Some(Rect::new(15.0, 0.0, 25.0, 20.0)), "{place}, moved");
            assert_eq!(
                fitted_node_bounds(&clip, Affine::IDENTITY, true, &count, &interrupted),
                Some(Rect::new(10.0, 0.0, 20.0, 20.0)),
                "{place}, fitted"
            );
            let clip = std::slice::from_ref(&clip);
            assert_eq!(turned_grid_excess(clip, Placing::of(Affine::FLIP_X), &count), (0.0, 0.0), "{place}");
            assert_eq!(clamped_grid_reach(clip, 0.0, 1.0, &count, &mut ReachMemo::default()), 0.0, "{place}");
        }
        assert!(!interrupted.get());
    }

    /// The layouts in the overlap that a clip group clips to are charged to the walk that measures the
    /// group. A refused charge interrupts it, before a Grid makes placements in a walk that then stops.
    /// Enough allowance leaves the box of the overlap.
    #[test]
    fn measuring_a_clip_group_charges_for_the_layouts_in_its_overlap() {
        let clip_of = |kind: RepeatSpec, nested: bool| {
            let repeat = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(kind)));
            let mut overlap = Node::group(NodeId(4), vec![repeat, sq(10.0, 0.0, 15.0)]);
            overlap.extras_mut().clip_intersect = true;
            // This effect keeps the box on the plain geometry when another test registers a region.
            overlap.appearance.effects.push(crate::Effect { id: "test.plain".into(), params: serde_json::json!({}), visible: true });
            let mask = if nested { Node::group(NodeId(6), vec![Arc::new(overlap)]) } else { overlap };
            Arc::new(Node::new(NodeId(5), NodeKind::Group { children: vec![Arc::new(mask), sq(0.0, 0.0, 400.0)], clip: true }))
        };
        let moved = Affine::translate((5.0, 0.0));
        let refused = |_: u64| -> Option<()> { None };
        let allowed = |_: u64| -> Option<()> { Some(()) };
        for nested in [false, true] {
            let clip = clip_of(row_of(sq(0.0, 0.0, 10.0), 3, false), nested);
            let overlap = Rect::new(10.0, 0.0, 25.0, 10.0);
            assert_eq!(clip.geometric_bounds(), Some(overlap), "nested={nested}");
            for (m, bounds) in [(Affine::IDENTITY, overlap), (moved, overlap + Vec2::new(5.0, 0.0))] {
                for fitted in [false, true] {
                    let measure = |charge: &dyn Fn(u64) -> Option<()>| {
                        let (count, interrupted) = (NestedCount::with_charge(None, Some(charge)).stopping_when_refused(), Cell::new(false));
                        let bounds = source_node_bounds(&clip, m, fitted, &count, &interrupted);
                        (bounds, interrupted.get())
                    };
                    let case = format!("nested={nested} fitted={fitted} {m:?}");
                    GENERATED_PLACEMENTS.with(|n| n.set(0));
                    assert!(measure(&refused).1, "{case}");
                    assert_eq!(GENERATED_PLACEMENTS.with(Cell::get), 0, "{case}");
                    assert_eq!(measure(&allowed), (Some(bounds), false), "{case}");
                }
            }

            // The estimate for a Repeater whose layout is refused stays within the other member.
            let clip = clip_of(repeater(false), nested);
            let (count, interrupted) = (NestedCount::with_charge(None, Some(&refused)), Cell::new(false));
            let estimate = measured_node_bounds(&clip, Affine::IDENTITY, &count, None, &interrupted);
            assert_eq!((estimate, interrupted.get()), (Some(Rect::new(10.0, 0.0, 25.0, 15.0)), true), "nested={nested}");
        }
    }

    /// Checks that the bounds of `repeat` hold every copy it draws, whatever is left of the
    /// measurement allowance: none, enough to lay the copies out, or enough to measure them.
    fn assert_estimates_hold_the_copies(doc: &Document, repeat: &RepeatSpec, case: &str) {
        let exact = doc.symbol_boxes().with_exact_geometry();
        let drawn = repeat.expand(Some(doc)).iter().filter_map(|copy| copy.geometric_bounds_with(&exact)).reduce(|a, b| a.union(b)).unwrap();
        assert!(!exact.geometric_work_limit_hit());
        let mut left = 0;
        loop {
            let limited = doc.symbol_boxes().with_exact_geometry();
            limited.charge_repeat_measurement(crate::MAX_SYMBOL_NODES - left).unwrap();
            let estimate = repeat.bounds_in_frame(&limited, Affine::IDENTITY, false).unwrap();
            assert!(estimate.inflate(1e-9, 1e-9).contains_rect(drawn), "{case}, {left} left: {estimate:?} {drawn:?}");
            if !limited.geometric_work_limit_hit() {
                break;
            }
            left += 1;
        }
        assert!(left > 1, "{case}: the allowance ran out at more than one stage");
    }

    /// An unclipped Repeater of `source` with a 100-unit square boundary, laid out as `geometry`.
    fn laid_out_as(geometry: RepeaterGeometry, source: Arc<Node>) -> RepeatSpec {
        let mut repeat = repeater(false);
        repeat.source[0] = source;
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("expected a Repeater") };
        grid.geometry = geometry;
        grid.path_options.spacing = 25.0;
        repeat
    }

    #[test]
    fn estimates_cover_nested_grids_turned_by_other_layouts() {
        let doc = Document::new(200.0, 200.0);
        let row = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(row_of(sq(0.0, 0.0, 4.0), 5, false))));
        for geometry in [RepeaterGeometry::AlongPath, RepeaterGeometry::Waves, RepeaterGeometry::Concentric, RepeaterGeometry::Spiral] {
            let mut turning = laid_out_as(geometry, row.clone());
            let RepeatKind::Repeater(grid) = &mut turning.kind else { panic!("expected a Repeater") };
            grid.path_options.rotate_by_path = true;
            assert_estimates_hold_the_copies(&doc, &turning, &format!("{geometry:?}"));
            // Copies of the whole Repeater that move or flip it keep or repeat those turns.
            let nested = Arc::new(Node::new(NodeId(4), NodeKind::Repeat(turning)));
            for flip in [false, true] {
                assert_estimates_hold_the_copies(&doc, &row_of(nested.clone(), 2, flip), &format!("{geometry:?} in a row, flip={flip}"));
            }
        }
    }

    #[test]
    fn estimates_cover_grown_copies_of_every_layout() {
        // Each copy draws at three times the size the layout gives it, in a small cell.
        let doc = Document::new(200.0, 200.0);
        let geometries = [
            RepeaterGeometry::Grid,
            RepeaterGeometry::AlongPath,
            RepeaterGeometry::Concentric,
            RepeaterGeometry::Sunflower,
            RepeaterGeometry::Recursion,
        ];
        for geometry in geometries {
            let mut grown = laid_out_as(geometry, sq(0.0, 0.0, 20.0));
            let RepeatKind::Repeater(grid) = &mut grown.kind else { panic!("expected a Repeater") };
            (grid.extent_w, grid.extent_h) = (10.0, 10.0);
            grid.backdrop.scaling = crate::repeater::BackdropMode::BackdropContent;
            (grid.backdrop.scale_min, grid.backdrop.scale_max) = (100.0, 300.0);
            grid.backdrop.sample = Some(Arc::new(crate::repeater::BackdropSample::new(1, 1, Affine::scale(100.0), vec![[0; 3]]).unwrap()));
            assert_estimates_hold_the_copies(&doc, &grown, &format!("{geometry:?}"));
        }
    }

    #[test]
    fn estimates_cover_grids_in_symbol_art() {
        let mut doc = Document::new(200.0, 200.0);
        // The art lies inside the square that stands for a symbol while a Repeater is laid out.
        let row = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(row_of(sq(-9.0, -3.0, 6.0), 3, false))));
        doc.symbols.push(crate::Symbol { name: "Row".into(), art: row, dynamic: false });
        let instance = |symbol: &str, xf| Arc::new(Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: symbol.into(), xf }));
        doc.symbols.push(crate::Symbol { name: "Holder".into(), art: instance("Row", Affine::scale(0.5)), dynamic: false });
        for symbol in ["Row", "Holder"] {
            for xf in [Affine::IDENTITY, Affine::rotate(0.5), Affine::scale_non_uniform(-3.0, 0.5)] {
                let grid = row_of(instance(symbol, xf), 2, true);
                let mirror = RepeatSpec::mirror(vec![instance(symbol, xf)], 30.0, 40.0);
                let repeater = laid_out_as(RepeaterGeometry::Grid, instance(symbol, xf));
                for repeat in [grid, mirror, repeater] {
                    assert_estimates_hold_the_copies(&doc, &repeat, &format!("{symbol} {xf:?} in a {}", repeat.kind.label()));
                }
            }
        }
    }

    /// A document with the symbol "Art", whose 10 by 30 art does not fill the 20 point square that
    /// stands for a symbol, and an instance of it turned by `turn` radians.
    fn placed_symbol(turn: f64) -> (Document, Arc<Node>) {
        let mut doc = Document::new(200.0, 200.0);
        let art = Arc::new(Node::path(NodeId(6), shapes::rectangle(Rect::new(-5.0, -15.0, 5.0, 15.0)), Appearance::default()));
        doc.symbols.push(crate::Symbol { name: "Art".into(), art, dynamic: false });
        let instance = Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::rotate(turn) });
        (doc, Arc::new(instance))
    }

    /// `repeat` as an object.
    fn repeat_node(repeat: RepeatSpec) -> Arc<Node> {
        Arc::new(Node::new(NodeId(7), NodeKind::Repeat(repeat)))
    }

    /// The box a Repeater of `source` fits into its cell, turned by `angle`, with a hex grid or without one.
    fn fitted_source(doc: &Document, source: &Arc<Node>, angle: f64, hex: bool) -> Rect {
        let outer = laid_out_as(RepeaterGeometry::Grid, source.clone());
        let RepeatKind::Repeater(grid) = &outer.kind else { panic!("expected a Repeater") };
        let grid = RepeaterGrid { angle, hex: hex.then(Default::default), ..(**grid).clone() };
        outer.repeater_source_bounds(&grid, doc).unwrap()
    }

    /// Checks that `measured` is `expected`, to rounding.
    fn assert_box(measured: Rect, expected: Rect, case: &str) {
        let same = measured.inflate(1e-6, 1e-6).contains_rect(expected) && expected.inflate(1e-6, 1e-6).contains_rect(measured);
        assert!(same, "{case}: {measured:?} is not {expected:?}");
    }

    #[test]
    fn a_hex_grid_measures_a_nested_repeat_by_the_symbol_art_it_draws() {
        let (doc, instance) = placed_symbol(0.0);
        // The row steps by the 20 point square, so its two copies draw from -5 to 25.
        let row = repeat_node(row_of(instance.clone(), 2, false));
        assert_box(fitted_source(&doc, &row, 0.0, true), Rect::new(-5.0, -15.0, 25.0, 15.0), "a hex grid");
        assert_box(fitted_source(&doc, &row, 0.0, false), Rect::new(-10.0, -10.0, 30.0, 10.0), "no hex grid");

        let mut cycled = laid_out_as(RepeaterGeometry::Grid, instance.clone());
        cycled.source.insert(1, sq(0.0, 0.0, 8.0));
        let RepeatKind::Repeater(grid) = &mut cycled.kind else { panic!("expected a Repeater") };
        grid.source_selection = SourceSelection::Cycle;
        let symbols = doc.symbol_boxes();
        for nested in [
            row_of(row, 2, false),
            RepeatSpec::mirror(vec![instance.clone()], 90.0, 4.0),
            RepeatSpec::radial(vec![instance.clone()], 5, Some(40.0)),
            laid_out_as(RepeaterGeometry::Grid, instance.clone()),
            cycled,
        ] {
            let case = format!("{} of {}", nested.kind.label(), nested.repeated().len());
            let node = repeat_node(nested);
            let drawn = node.geometric_bounds_with(&symbols).unwrap();
            let stood_for = node.geometric_bounds().unwrap();
            assert!((drawn.height() - stood_for.height()).abs() > 1e-3, "{case}: the art and the square measure alike");
            assert_box(fitted_source(&doc, &node, 0.0, true), drawn, &case);
            assert_box(fitted_source(&doc, &node, 0.0, false), stood_for, &case);
            // A quarter turn measures the copies on their side.
            let turned = fitted_source(&doc, &node, 90.0, true);
            assert!((turned.width() - drawn.height()).abs() < 1e-6 && (turned.height() - drawn.width()).abs() < 1e-6, "{case}: {turned:?} {drawn:?}");
        }

        // A clipped Repeater measures as its boundary, whatever its copies show.
        let mut clipped = laid_out_as(RepeaterGeometry::Grid, instance);
        let RepeatKind::Repeater(grid) = &mut clipped.kind else { panic!("expected a Repeater") };
        grid.clipped = true;
        assert_box(fitted_source(&doc, &repeat_node(clipped), 0.0, true), Rect::new(0.0, 0.0, 100.0, 100.0), "clipped");
    }

    /// A Repeater of `source` with cells of 20 by 20 points, a hex grid and its axes turned by `angle`.
    fn hex_repeater(source: Arc<Node>, angle: f64) -> RepeatSpec {
        let mut repeat = laid_out_as(RepeaterGeometry::Grid, source);
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("expected a Repeater") };
        (grid.extent_w, grid.extent_h, grid.angle) = (20.0, 20.0, angle);
        grid.hex = Some(Default::default());
        grid.follow_hex();
        repeat
    }

    #[test]
    fn a_turned_hex_grid_draws_a_nested_round_repeat_as_large_as_its_cell() {
        let doc = Document::new(200.0, 200.0);
        let circle = Arc::new(Node::path(NodeId(1), shapes::ellipse(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default()));
        let one = repeat_node(row_of(circle, 1, false));
        let repeat = hex_repeater(one.clone(), 45.0);
        let copies = repeat.expand(Some(&doc));
        assert!(copies.len() > 7, "{} copies", copies.len());
        for copy in &copies {
            let b = copy.geometric_bounds().unwrap();
            // The outline of a circle is up to 0.03 percent off a true circle.
            assert!((b.width() - 20.0).abs() < 0.02 && (b.height() - 20.0).abs() < 0.02, "{b:?}");
        }
        // Without a hex grid the turned box of the Repeat fits the cell, as it did before.
        let plain = fitted_source(&doc, &one, 45.0, false);
        assert!((plain.width() - 20.0 * std::f64::consts::SQRT_2).abs() < 1e-6, "{plain:?}");
    }

    #[test]
    fn a_hex_grid_measures_the_copies_of_a_nested_repeat_where_they_draw() {
        let doc = Document::new(200.0, 200.0);
        let tile = sq(0.0, 0.0, 10.0);
        let tiles = repeat_node(row_of(tile.clone(), 3, false));
        // The second copy is flipped, so its three tiles start at 50 and go right.
        let flipped = repeat_node(row_of(tiles.clone(), 2, true));
        assert_box(fitted_source(&doc, &flipped, 0.0, true), Rect::new(0.0, 0.0, 80.0, 10.0), "flipped columns");
        assert_box(fitted_source(&doc, &flipped, 0.0, false), Rect::new(0.0, 0.0, 60.0, 10.0), "no hex grid");

        let mut turned = laid_out_as(RepeaterGeometry::Grid, tiles.clone());
        let RepeatKind::Repeater(grid) = &mut turned.kind else { panic!("expected a Repeater") };
        (grid.angle, grid.copy_rotation) = (20.0, 35.0);
        let mut cycled = turned.clone();
        cycled.source.insert(1, flipped.clone());
        let RepeatKind::Repeater(grid) = &mut cycled.kind else { panic!("expected a Repeater") };
        grid.source_selection = SourceSelection::Cycle;
        let clipping = Arc::new(Node::new(NodeId(8), NodeKind::Group { children: vec![flipped.clone(), tile.clone()], clip: true }));
        for (case, node) in [
            ("a radial", repeat_node(RepeatSpec::radial(vec![tiles.clone()], 5, Some(40.0)))),
            ("a mirror", repeat_node(RepeatSpec::mirror(vec![tiles.clone()], 30.0, 4.0))),
            ("a repeater", repeat_node(turned)),
            ("a repeater of two sources", repeat_node(cycled)),
            ("a template", repeat_node(template_of(&tiles, 10.0, 10.0))),
            ("a hex grid", repeat_node(hex_repeater(flipped, 15.0))),
            ("a clipping path", clipping),
        ] {
            for angle in [0.0, 30.0] {
                let exact = doc.symbol_boxes().with_exact_geometry();
                let drawn = node.bounds_in_frame(&exact, Affine::rotate(-f64::to_radians(angle)), false).unwrap();
                assert!(!exact.geometric_work_limit_hit());
                assert_box(fitted_source(&doc, &node, angle, true), drawn, &format!("{case} at {angle} degrees"));
            }
        }
    }

    #[test]
    fn a_hex_grid_measures_a_slightly_turned_copy_of_distant_art_where_it_draws() {
        let doc = Document::new(200.0, 200.0);
        let mut radial = RepeatSpec::radial(vec![sq(-0.0005, 1e8, 0.001)], 1, Some(0.0));
        let RepeatKind::Radial { center, start_angle, end_angle, .. } = &mut radial.kind else { panic!("expected a Radial Repeat") };
        // The turn moves the source by 1.7e-5 points, and the copy is centered on the pivot.
        (*center, *start_angle, *end_angle) = (Point::ZERO, 1e-11, 360.0);
        let drawn = Rect::from_center_size(Point::ZERO, (0.001, 0.001));
        assert_box(fitted_source(&doc, &repeat_node(radial), 0.0, true), drawn, "a copy turned by 1e-11 degrees");

        // Copies whose linear parts differ from a scale by rounding alone share one measurement.
        assert_eq!(even_scale([2.0, 4e-16, -4e-16, 2.0 + 2.0 * f64::EPSILON]), Some(2.0));
        assert_eq!(even_scale([1.0, 1e-13, -1e-13, 1.0]), None);
        assert_eq!(even_scale([1.0, 0.0, 0.0, 1.0 + 1e-13]), None);
    }

    /// A square of 10 points at `x`, 0 that is a guide, which clips nothing.
    fn guide_at(x: f64) -> Arc<Node> {
        let mut square = sq(x, 0.0, 10.0);
        let NodeKind::Path { guide, .. } = &mut Arc::make_mut(&mut square).kind else { panic!("expected a path") };
        *guide = true;
        square
    }

    #[test]
    fn a_hex_grid_measures_a_repeat_that_clips_in_part_by_its_shapes() {
        let doc = Document::new(200.0, 200.0);
        let mut row = row_of(sq(0.0, 0.0, 20.0), 1, false);
        row.source.push(guide_at(300.0));
        let row = repeat_node(row);
        assert_box(fitted_source(&doc, &row, 0.0, true), Rect::new(0.0, 0.0, 310.0, 20.0), "the Repeat on its own");

        // Beside a Repeat that clips in full, whose flipped copy draws up to 80 points across.
        let flipped = repeat_node(row_of(repeat_node(row_of(sq(0.0, 0.0, 10.0), 3, false)), 2, true));
        let both = Arc::new(Node::group(NodeId(9), vec![row.clone(), flipped]));
        let (square, tiles) = (Rect::new(0.0, 0.0, 20.0, 20.0), Rect::new(0.0, 0.0, 80.0, 10.0));
        for (mask, shapes) in [(row, vec![square]), (both, vec![square, tiles])] {
            let members = vec![mask, sq(0.0, 0.0, 400.0)];
            let group = Node::new(NodeId(8), NodeKind::Group { children: members.clone(), clip: true });
            let mut layer = Node::layer(NodeId(8), "Clipped", crate::LayerColor::Preset(0));
            let NodeKind::Layer { children, clip, .. } = &mut layer.kind else { panic!("expected a layer") };
            (*children, *clip) = (members, true);
            for (case, node) in [("a clip group", Arc::new(group)), ("a clipping layer", Arc::new(layer))] {
                for angle in [0.0, 30.0] {
                    let frame = Affine::rotate(-f64::to_radians(angle));
                    let clips = shapes.iter().map(|shape| frame.transform_rect_bbox(*shape)).reduce(|a, b| a.union(b)).unwrap();
                    let case = format!("{case} of {} shapes at {angle} degrees", shapes.len());
                    assert_box(fitted_source(&doc, &node, angle, true), clips, &case);
                }
            }
        }
    }

    #[test]
    fn a_hex_grid_measures_a_nested_grid_scaled_below_the_minimum_pitch_where_it_draws() {
        let doc = Document::new(200.0, 200.0);
        // Fitted to its area, the 200 point row has a pitch of 0.0005, and its copy draws at MIN_GRID_PITCH.
        let row = repeat_node(row_of(sq(0.0, 0.0, 10.0), 20, false));
        let mut template = template_of(&row, 0.01, 0.01);
        *template.source.last_mut().unwrap() = sq(-0.004, -0.004, 0.008);
        let copies = template.expand(Some(&doc));
        assert_eq!(copies.len(), 1);
        let node = repeat_node(template);
        for angle in [0.0, 45.0] {
            let exact = doc.symbol_boxes().with_exact_geometry();
            let drawn = copies[0].bounds_in_frame(&exact, Affine::rotate(-f64::to_radians(angle)), false).unwrap();
            assert_box(fitted_source(&doc, &node, angle, true), drawn, &format!("{angle} degrees"));
        }
        let width = fitted_source(&doc, &node, 0.0, true).width();
        assert!(width > 0.019, "{width} is the width of the area, not of the 19 steps between the tiles");
    }

    #[test]
    fn a_nested_grid_past_the_work_limit_is_laid_out_once() {
        let mut grid = RepeatSpec::grid(vec![sq(0.0, 0.0, 10.0)], 0.0, 0.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut grid.kind else { panic!("expected a grid") };
        (*rows, *cols) = (500, 500);
        let m = Affine::rotate(-0.5);
        GENERATED_PLACEMENTS.with(|n| n.set(0));
        let boxes = grid.drawn_layout(&NestedCount::new(None)).bounds_in(m);
        let once = GENERATED_PLACEMENTS.with(|n| n.replace(0));
        assert!(once as u64 > MAX_DRAWN_COPIES_WORK, "{once} placements");
        let interrupted = Cell::new(false);
        assert_eq!(grid.drawn_bounds_in(m, &NestedCount::new(None), &interrupted), boxes);
        assert!(!interrupted.get());
        assert_eq!(GENERATED_PLACEMENTS.with(Cell::get), once);
    }

    /// Where the first copies of a grid go is found without placing the others.
    #[test]
    fn the_first_copies_of_a_grid_are_placed_alone() {
        let doc = Document::new(200.0, 200.0);
        let mut grid = RepeatSpec::grid(vec![sq(0.0, 0.0, 10.0)], 5.0, 5.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut grid.kind else { panic!("expected a grid") };
        (*rows, *cols) = (20, 30);
        let all = grid.transforms_by_source(Some(&doc));
        assert_eq!(all.len(), 600);
        for (most, placed) in [(0, 0), (45, 45), (600, 600), (601, 600)] {
            GENERATED_PLACEMENTS.set(0);
            assert_eq!(grid.first_transforms_by_source(Some(&doc), most), all[..placed], "the first {most}");
            assert_eq!(GENERATED_PLACEMENTS.get(), placed, "the first {most}");
        }
    }

    #[test]
    fn a_hex_grid_of_a_nested_repeat_has_the_box_of_the_copies_it_draws() {
        let doc = Document::new(200.0, 200.0);
        let flipped = repeat_node(row_of(repeat_node(row_of(sq(0.0, 0.0, 10.0), 3, false)), 2, true));
        let repeat = hex_repeater(flipped, 0.0);
        let symbols = doc.symbol_boxes();
        // The copies draw 80 by 10 points, so each fills 20 by 2.5 points around the center of its cell.
        let cells = repeat.placed_instances(Some(&doc)).into_iter().map(|copy| Rect::from_center_size(copy.center.unwrap(), (20.0, 2.5)));
        let drawn = cells.reduce(|a, b| a.union(b)).unwrap();
        assert_box(repeat_node(repeat).geometric_bounds_with(&symbols).unwrap(), drawn, "the whole Repeater");
    }

    #[test]
    fn a_hex_grid_centers_a_nested_repeat_by_the_art_it_draws() {
        let doc = Document::new(200.0, 200.0);
        let flipped = repeat_node(row_of(repeat_node(row_of(sq(0.0, 0.0, 10.0), 3, false)), 2, true));
        for angle in [0.0, 30.0] {
            let mut repeat = hex_repeater(flipped.clone(), angle);
            repeat.source.insert(1, sq(0.0, 0.0, 40.0));
            let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("expected a Repeater") };
            grid.source_selection = SourceSelection::Cycle;
            let frame = grid.source_frame();
            let symbols = doc.symbol_boxes().with_exact_geometry();
            let (instances, copies) = (repeat.placed_instances(Some(&doc)), repeat.expand(Some(&doc)));
            assert!(copies.len() > 7 && instances.len() == copies.len(), "{} copies", copies.len());
            for (instance, copy) in instances.iter().zip(&copies) {
                let drawn = copy.bounds_in_frame(&symbols, frame, false).unwrap();
                let cell = frame * instance.center.unwrap();
                assert!(drawn.center().distance(cell) < 1e-6, "{angle} degrees: {drawn:?} is not centered on {cell:?}");
            }
        }
    }

    #[test]
    fn a_nested_repeat_too_large_to_follow_copy_by_copy_has_its_layouts_box() {
        // Each of the 40 by 40 turned copies takes 2,000 points.
        let points: Vec<Point> = (0..2000).map(|i| Point::new(f64::from(i % 50), f64::from(i % 7))).collect();
        let path = craft_geom::PathData { subpaths: vec![craft_geom::SubPath::polyline(&points, false)] };
        let art = Arc::new(Node::path(NodeId(1), path, Appearance::default()));
        let inner = repeat_node(RepeatSpec::radial(vec![art], 40, Some(100.0)));
        let outer = RepeatSpec::radial(vec![inner], 40, Some(300.0));
        let m = Affine::rotate(-0.5);
        let boxes = outer.drawn_layout(&NestedCount::new(None)).bounds_in(m).unwrap();
        COPIES_MADE.with(|n| n.set(0));
        let (count, interrupted) = (NestedCount::new(None), Cell::new(false));
        assert_eq!(outer.drawn_bounds_in(m, &count, &interrupted), Some(boxes));
        assert!(!interrupted.get());
        let made = COPIES_MADE.with(Cell::get);
        // The outer copies leave too little work for the inner ones, so the box of the outer layout
        // follows the inner Repeat alone: about 40 copies instead of 1,600.
        assert!((1..100).contains(&made), "{made} copies");
        assert_eq!(outer.drawn_bounds_in(m, &count, &interrupted), Some(boxes));
        assert_eq!(COPIES_MADE.with(Cell::get), made, "the box is kept");

        // Work that runs out for the caller is reported.
        let refused = |_| None;
        outer.drawn_bounds_in(m, &NestedCount::with_charge(None, Some(&refused)), &interrupted);
        assert!(interrupted.get());
    }

    #[test]
    fn a_hex_grid_measures_many_turned_copies_of_a_large_symbol_by_their_layout() {
        let mut doc = Document::new(200.0, 200.0);
        let points: Vec<Point> = (0..30_000).map(|i| Point::new(f64::from(i % 50), f64::from(i % 7))).collect();
        let path = craft_geom::PathData { subpaths: vec![craft_geom::SubPath::polyline(&points, false)] };
        let art = Arc::new(Node::path(NodeId(1), path, Appearance::default()));
        doc.symbols.push(crate::Symbol { name: "Large".into(), art, dynamic: false });
        let instance = Arc::new(Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Large".into(), xf: Affine::IDENTITY }));
        // Measuring the symbol again at each of the 1,000 turns would pass the limit of the whole measurement.
        let radial = RepeatSpec::radial(vec![instance], 1000, Some(300.0));
        let frame = Affine::rotate(-f64::to_radians(30.0));
        let symbols = doc.symbol_boxes();
        let boxes = radial.drawn_layout(&NestedCount::new(None).with_template_symbols(Some(&symbols))).bounds_in(frame).unwrap();
        assert_box(fitted_source(&doc, &repeat_node(radial), 30.0, true), boxes, "a radial of a large symbol");
    }

    #[test]
    fn a_nested_hex_grid_that_is_measured_apart_leaves_its_repeat_to_the_layouts_box() {
        let mut doc = Document::new(200.0, 200.0);
        let hex = repeat_node(hex_repeater(repeat_node(row_of(sq(0.0, 0.0, 10.0), 3, false)), 15.0));
        doc.symbols.push(crate::Symbol { name: "Hex".into(), art: hex.clone(), dynamic: false });
        let grid = repeat_node(laid_out_as(RepeaterGeometry::Grid, sq(0.0, 0.0, 10.0)));
        doc.symbols.push(crate::Symbol { name: "Grid".into(), art: grid, dynamic: false });
        let rows = repeat_node(row_of(repeat_node(row_of(sq(0.0, 0.0, 0.1), 300, false)), 300, false));
        doc.symbols.push(crate::Symbol { name: "Many".into(), art: rows, dynamic: false });
        let many = Arc::new(Node::new(NodeId(9), NodeKind::SymbolInstance { symbol: "Many".into(), xf: Affine::IDENTITY }));
        let plain = Arc::new(Node::new(NodeId(9), NodeKind::SymbolInstance { symbol: "Grid".into(), xf: Affine::IDENTITY }));
        let kind = crate::live::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
        let envelope = NodeKind::Envelope {
            content: vec![hex.clone()],
            kind: Box::new(kind),
            frame: Box::new(Affine::IDENTITY),
            options: Default::default(),
            fidelity: 1.0,
            editing: false,
        };
        let mut cycled = laid_out_as(RepeaterGeometry::Grid, hex.clone());
        cycled.source.insert(1, sq(0.0, 0.0, 10.0));
        let RepeatKind::Repeater(grid) = &mut cycled.kind else { panic!("expected a Repeater") };
        grid.source_selection = SourceSelection::Cycle;
        let m = Affine::rotate(-0.5);
        // Whether the five turned copies of `source` are measured by the box of their layout.
        let by_layout = |source: Arc<Node>| {
            let symbols = doc.symbol_boxes();
            let count = NestedCount::new(None).with_template_symbols(Some(&symbols));
            let (radial, interrupted) = (RepeatSpec::radial(vec![source], 5, Some(300.0)), Cell::new(false));
            let measured = radial.drawn_bounds_in(m, &count, &interrupted).unwrap();
            assert!(!interrupted.get());
            measured == radial.drawn_layout(&count).bounds_in(m).unwrap()
        };
        assert!(by_layout(Arc::new(Node::new(NodeId(9), envelope))), "in an envelope");
        assert!(by_layout(Arc::new(Node::new(NodeId(9), NodeKind::SymbolInstance { symbol: "Hex".into(), xf: Affine::IDENTITY }))), "in a symbol");
        assert!(by_layout(repeat_node(cycled)), "one of the sources of a plain Repeater");
        let mut overlap = Node::new(NodeId(10), NodeKind::Group { children: vec![hex.clone(), sq(0.0, 0.0, 90.0)], clip: false });
        overlap.extras_mut().clip_intersect = true;
        let nested = Node::group(NodeId(11), vec![Arc::new(overlap.clone())]);
        for (place, mask) in
            [("in a clipping path of overlapping members", overlap), ("in a group of overlapping members in a clipping path", nested)]
        {
            let clipped = NodeKind::Group { children: vec![Arc::new(mask), sq(0.0, 0.0, 10.0)], clip: true };
            assert!(by_layout(Arc::new(Node::new(NodeId(9), clipped))), "{place}");
        }
        let row = repeat_node(row_of(sq(0.0, 0.0, 10.0), 3, false));
        let mut overlap = Node::group(NodeId(10), vec![row.clone(), sq(0.0, 0.0, 90.0)]);
        overlap.extras_mut().clip_intersect = true;
        let clipped = NodeKind::Group { children: vec![Arc::new(overlap), hex.clone()], clip: true };
        assert!(!by_layout(Arc::new(Node::new(NodeId(9), clipped))), "a hex grid clipped by overlapping members");
        let in_part = repeat_node(hex_repeater(Arc::new(Node::group(NodeId(10), vec![row, guide_at(40.0)])), 15.0));
        let clipped = NodeKind::Group { children: vec![in_part, sq(0.0, 0.0, 10.0)], clip: true };
        assert!(by_layout(Arc::new(Node::new(NodeId(9), clipped))), "in a clipping path that clips in part");
        // Only what clips in part is measured apart, not the art beside it or the art it clips.
        let square = sq(0.0, 0.0, 10.0);
        let in_part = repeat_node(row_of(Arc::new(Node::group(NodeId(10), vec![square, guide_at(40.0)])), 3, false));
        let clipped = NodeKind::Group { children: vec![in_part, hex.clone()], clip: true };
        assert!(!by_layout(Arc::new(Node::new(NodeId(9), clipped))), "a hex grid clipped by a path that clips in part");
        // 90,000 copies of a square for each turned copy, laid out by Repeats in a symbol, are more than the limit.
        assert!(by_layout(many), "Repeats of Repeats in a symbol");
        assert!(!by_layout(hex), "placed by the radial itself");
        // A Repeater in a symbol or in a mask counts by the copies it draws, not by the most it can.
        let mut masked = (*sq(0.0, 0.0, 10.0)).clone();
        let mask = repeat_node(laid_out_as(RepeaterGeometry::Grid, sq(0.0, 0.0, 10.0)));
        masked.extras_mut().mask = Some(Box::new(crate::OpacityMask::new(Node::clone(&mask), true)));
        assert!(!by_layout(Arc::new(masked)), "a square with a Repeater in its mask");
        assert!(!by_layout(plain), "a Repeater in a symbol");
    }

    #[test]
    fn nested_repeats_in_a_hex_grid_are_laid_out_at_most_twice_each() {
        const DEPTH: usize = 8;
        let (doc, mut node) = placed_symbol(0.0);
        for _ in 0..DEPTH {
            let mut nested = laid_out_as(RepeaterGeometry::Grid, node);
            let RepeatKind::Repeater(grid) = &mut nested.kind else { panic!("expected a Repeater") };
            // Only the middle cell reaches the 100 point boundary.
            (grid.extent_w, grid.extent_h) = (300.0, 300.0);
            node = repeat_node(nested);
        }
        SOURCE_LAYOUTS.with(|n| n.set(0));
        fitted_source(&doc, &node, 0.0, true);
        let layouts = SOURCE_LAYOUTS.with(std::cell::Cell::get);
        assert!((DEPTH..=2 * DEPTH).contains(&layouts), "{layouts} layouts at depth {DEPTH}");
    }

    #[test]
    fn a_hex_grid_refuses_symbol_art_it_has_no_work_left_to_measure() {
        // A turned instance measures its art in its own axes, which takes work.
        let (doc, instance) = placed_symbol(0.5);
        for source in [instance.clone(), repeat_node(row_of(instance, 2, false))] {
            let mut outer = laid_out_as(RepeaterGeometry::Grid, source);
            let RepeatKind::Repeater(grid) = &mut outer.kind else { panic!("expected a Repeater") };
            grid.hex = Some(Default::default());
            let grid = grid.clone();
            let spent = || {
                let symbols = doc.symbol_boxes().with_exact_geometry();
                symbols.charge_repeat_measurement(crate::MAX_SYMBOL_NODES).unwrap();
                symbols
            };
            assert!(outer.source_bounds_with(&grid, &doc.symbol_boxes()).is_some());
            assert_eq!(outer.source_bounds_with(&grid, &spent()), None);
            // The layout is checked with the work it takes itself.
            assert!(outer.repeater_fit_count(Some(&doc.symbol_boxes())).is_some());
            assert_eq!(outer.repeater_fit_count(Some(&spent())), None);
            // The hex grid can still be turned off.
            let mut off = (*grid).clone();
            off.turn_hex_off();
            outer.kind = RepeatKind::Repeater(Box::new(off));
            assert!(outer.repeater_fit_count(Some(&spent())).is_some());
            // Without a hex grid the shapes measure by the square, which takes no work.
            let plain = RepeaterGrid { hex: None, ..(*grid).clone() };
            assert!(outer.source_bounds_with(&plain, &spent()).is_some());
            outer.kind = RepeatKind::Repeater(Box::new(plain));
            assert!(outer.repeater_fit_count(Some(&spent())).is_some());
        }
    }

    #[test]
    fn symbol_art_is_walked_once_for_each_kind_of_placement() {
        // Each symbol shows the one before it twice, at two turns, so the last one draws the row
        // 2^20 times.
        let mut doc = Document::new(200.0, 200.0);
        let row = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(row_of(sq(0.0, 0.0, 10.0), 3, false))));
        doc.symbols.push(crate::Symbol { name: "0".into(), art: row, dynamic: false });
        let instance = |symbol: String, turn| Arc::new(Node::new(NodeId(5), NodeKind::SymbolInstance { symbol, xf: Affine::rotate(turn) }));
        for level in 1..=20 {
            let shown = |turn| instance((level - 1).to_string(), turn);
            let art = Arc::new(Node::group(NodeId(6), vec![shown(0.1), shown(0.2 * f64::from(level))]));
            doc.symbols.push(crate::Symbol { name: level.to_string(), art, dynamic: false });
        }
        // A symbol that shows itself adds no reach.
        doc.symbols.push(crate::Symbol { name: "Loop".into(), art: instance("Loop".into(), 0.3), dynamic: false });
        let symbols = doc.symbol_boxes();
        let count = NestedCount::new(Some(&doc)).with_template_symbols(Some(&symbols));
        let (last, itself) = ([instance("20".into(), 0.0)], [instance("Loop".into(), 0.0)]);
        let (x, y) = turned_grid_excess(&last, Placing::of(Affine::IDENTITY), count.geometry());
        // A turned row still steps its tiles across.
        assert!(x.is_finite() && x > 0.0 && y == 0.0, "{x} {y}");
        assert!(count.geometry().turned_excess.borrow().len() < 200);
        assert_eq!(turned_grid_excess(&itself, Placing::of(Affine::IDENTITY), count.geometry()), (0.0, 0.0));
    }

    #[test]
    fn estimates_cover_mirrors_and_radials_in_unevenly_stretched_copies() {
        // A tone or copy turn in stretched grid axes scales each copy unevenly along slanted axes, so the
        // upright axis of a nested Mirror no longer lies along the copy's axes.
        let doc = Document::new(200.0, 200.0);
        let row = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(row_of(sq(0.0, 0.0, 4.0), 5, false))));
        let upright = RepeatSpec::mirror(vec![row.clone()], 90.0, 4.0);
        let level = RepeatSpec::mirror(vec![row.clone()], 0.0, 4.0);
        let radial = RepeatSpec::radial(vec![row], 5, Some(12.0));
        for nested in [upright, level, radial] {
            for (aspect, turn) in [(4.0, 30.0), (4.0, 60.0), (0.2, 45.0), (3.0, 90.0)] {
                let case = format!("{} aspect={aspect} turn={turn}", nested.kind.label());
                let mut outer = laid_out_as(RepeaterGeometry::Grid, Arc::new(Node::new(NodeId(4), NodeKind::Repeat(nested.clone()))));
                let RepeatKind::Repeater(grid) = &mut outer.kind else { panic!("expected a Repeater") };
                (grid.extent_w, grid.extent_h, grid.space_x, grid.space_y) = (90.0, 90.0, 0.0, 0.0);
                (grid.backdrop.rotate_by_tone, grid.backdrop.tone_rotation, grid.backdrop.tone_aspect) = (true, turn, aspect);
                grid.backdrop.sample = Some(Arc::new(crate::repeater::BackdropSample::new(1, 1, Affine::scale(100.0), vec![[0; 3]]).unwrap()));
                assert_estimates_hold_the_copies(&doc, &outer, &case);

                let RepeatKind::Repeater(grid) = &mut outer.kind else { panic!("expected a Repeater") };
                grid.backdrop.rotate_by_tone = false;
                grid.backdrop.sample = None;
                grid.copy_rotation = turn;
                assert_estimates_hold_the_copies(&doc, &outer, &format!("{case} with copy rotation"));
            }
        }
    }

    #[test]
    fn estimates_cover_a_flipped_radial_that_leaves_its_circle_open() {
        // A flipped copy of the arc still goes around clockwise, so it is not the flipped arc.
        let doc = Document::new(200.0, 200.0);
        let mut arc = RepeatSpec::radial(vec![sq(0.0, 0.0, 4.0)], 4, Some(30.0));
        let RepeatKind::Radial { end_angle, .. } = &mut arc.kind else { panic!("expected a Radial Repeat") };
        *end_angle = 90.0;
        let arc = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(arc)));
        assert_estimates_hold_the_copies(&doc, &row_of(arc, 2, true), "an open arc");
    }

    /// Whether both the coordinates and the size of `r` are finite.
    fn has_finite_size(r: &Rect) -> bool {
        r.is_finite() && r.width().is_finite() && r.height().is_finite()
    }

    #[test]
    fn an_estimate_whose_size_overflows_is_cut_to_a_finite_size() {
        let transposed = |r: Rect| Rect::new(r.y0, r.x0, r.y1, r.x1);
        for (estimate, placed) in [
            // Both sides are finite, but not the distance between them.
            (Rect::new(-1.1e308, 0.0, 1.2e308, 1.0), Rect::new(-1e307, 0.0, 2e307, 1.0)),
            // The placed boxes are nearly as long as the largest number.
            (Rect::new(-1.5e308, 0.0, 1.5e308, 1.0), Rect::new(-8.9e307, 0.0, 8.9e307, 1.0)),
            (Rect::new(f64::NEG_INFINITY, 0.0, f64::INFINITY, 1.0), Rect::new(1e308, 0.0, 1.1e308, 1.0)),
        ] {
            for (estimate, placed) in [(estimate, placed), (transposed(estimate), transposed(placed))] {
                let cut = finite_estimate(estimate, placed).unwrap();
                assert!(has_finite_size(&cut) && cut.contains_rect(placed) && estimate.contains_rect(cut), "{estimate:?} {placed:?}: {cut:?}");
                assert!(cut.width().max(cut.height()) > 1.79e308, "{estimate:?} {placed:?}: {cut:?}");
            }
        }
        // A side that the reach does not move stays, which leaves more of the other side.
        let cut = finite_estimate(Rect::new(-1e307, 0.0, f64::INFINITY, 1.0), Rect::new(-1e307, 0.0, 1e308, 1.0)).unwrap();
        assert!(has_finite_size(&cut) && cut.x0 == -1e307 && cut.x1 > 1.69e308, "{cut:?}");
        // An estimate of a finite size stays as it is.
        let estimate = Rect::new(-8e307, -1.0, 8e307, 2.0);
        assert_eq!(finite_estimate(estimate, Rect::new(0.0, 0.0, 1.0, 1.0)), Some(estimate));
    }

    #[test]
    fn estimates_whose_grid_reach_overflows_keep_the_placed_boxes() {
        let doc = Document::new(200.0, 200.0);
        let mut wide = row_of(sq(0.0, 0.0, 1.0), 2, false);
        let RepeatKind::Grid { h_spacing, .. } = &mut wide.kind else { panic!("expected a grid") };
        *h_spacing = 1e308;
        let wide = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(wide)));
        let mirror = RepeatSpec { kind: RepeatKind::Mirror { angle: 90.0, center: Point::ZERO }, source: vec![wide.clone()] };
        let limited = doc.symbol_boxes().with_exact_geometry();
        assert!(limited.charge_repeat_measurement(u64::MAX).is_none());
        let estimate = mirror.bounds_in_frame(&limited, Affine::IDENTITY, false).unwrap();
        assert!(estimate.is_finite() && estimate.x0 <= -1e308 && estimate.x1 >= 1e308, "{estimate:?}");

        // A mirrored row lays its tiles out to the right again, past the mirrored box of the row.
        // The estimate holds them and leaves the row's height alone.
        let mirrored_row = |spacing: f64| {
            let mut row = row_of(sq(0.0, 0.0, 1.0), 3, false);
            let RepeatKind::Grid { h_spacing, .. } = &mut row.kind else { panic!("expected a grid") };
            *h_spacing = spacing;
            let row = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(row)));
            let mirror = RepeatSpec { kind: RepeatKind::Mirror { angle: 90.0, center: Point::new(5e306, 0.0) }, source: vec![row] };
            let exact = doc.symbol_boxes().with_exact_geometry();
            let copies = mirror.expand(Some(&doc));
            let drawn = copies.iter().filter_map(|copy| copy.geometric_bounds_with(&exact)).reduce(|a, b| a.union(b)).unwrap();
            let limited = doc.symbol_boxes().with_exact_geometry();
            assert!(limited.charge_repeat_measurement(u64::MAX).is_none());
            (mirror.bounds_in_frame(&limited, Affine::IDENTITY, false).unwrap(), drawn)
        };
        let (estimate, drawn) = mirrored_row(8e307);
        assert!(drawn.is_finite() && drawn.x1 > 1.65e308, "{drawn:?}");
        assert!(estimate.is_finite() && estimate.x1 >= drawn.x1 && estimate.height() < 1e300, "{estimate:?} {drawn:?}");
        // With closer tiles both sides of the estimate are finite, but not the distance between
        // them. Coordinates this large round to about 1e292.
        let (estimate, drawn) = mirrored_row(3.2e307);
        assert!(has_finite_size(&estimate) && estimate.inflate(1e294, 1e294).contains_rect(drawn), "{estimate:?} {drawn:?}");
        // In a turned frame the box around both copies overflows at a corner that neither reaches.
        let mirror = RepeatSpec { kind: RepeatKind::Mirror { angle: 45.0, center: Point::ZERO }, source: vec![sq(1.5e308, 9e307, 1e300)] };
        let to_frame = Affine::rotate(std::f64::consts::FRAC_PI_4);
        let exact = doc.symbol_boxes().with_exact_geometry();
        let copies = mirror.expand(Some(&doc));
        let drawn = copies.iter().filter_map(|copy| copy.bounds_in_frame(&exact, to_frame, false)).reduce(|a, b| a.union(b)).unwrap();
        assert!(has_finite_size(&drawn), "{drawn:?}");
        let limited = doc.symbol_boxes().with_exact_geometry();
        assert!(limited.charge_repeat_measurement(u64::MAX).is_none());
        let estimate = mirror.bounds_in_frame(&limited, to_frame, false).unwrap();
        assert!(has_finite_size(&estimate) && estimate.inflate(1e294, 1e294).contains_rect(drawn), "{estimate:?} {drawn:?}");

        // The estimate made before a Repeater's copies are laid out.
        let boundary = Node::path(NodeId(4), shapes::rectangle(Rect::new(0.0, 0.0, 1e308, 10.0)), Appearance::default_art());
        let mut repeat = RepeatSpec::repeater(vec![wide], Arc::new(boundary));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("expected a Repeater") };
        (grid.extent_w, grid.extent_h, grid.content, grid.clipped, grid.flips.columns_horizontal) = (1e308, 1.0, 40.0, false, true);
        let interrupted = repeat.interrupted_repeater_bounds(Affine::IDENTITY, || 0.0, &NestedCount::new(Some(&doc))).unwrap();
        assert!(interrupted.x0 <= 0.0 && interrupted.x1 >= 1e308, "{interrupted:?}");

        // Copies whose possible radius overflows get a finite estimate around the boundary.
        let mut stretched = laid_out_as(RepeaterGeometry::Grid, sq(0.0, 0.0, 10.0));
        let RepeatKind::Repeater(grid) = &mut stretched.kind else { panic!("expected a Repeater") };
        (grid.backdrop.rotate_by_tone, grid.backdrop.tone_aspect) = (true, 1e308);
        grid.backdrop.sample = Some(Arc::new(crate::repeater::BackdropSample::new(1, 1, Affine::scale(100.0), vec![[0; 3]]).unwrap()));
        let interrupted = stretched.interrupted_repeater_bounds(Affine::IDENTITY, || 0.0, &NestedCount::new(Some(&doc))).unwrap();
        assert!(interrupted.is_finite() && interrupted.contains_rect(Rect::new(0.0, 0.0, 100.0, 100.0)), "{interrupted:?}");

        // A tiny copy turn in extremely stretched axes shears the copies by a finite amount, and the estimate holds them.
        for (geometry, rotate_by_tone) in [(RepeaterGeometry::Recursion, false), (RepeaterGeometry::Grid, false), (RepeaterGeometry::Recursion, true)]
        {
            let mut stretched = laid_out_as(geometry, sq(0.0, 0.0, 10.0));
            let RepeatKind::Repeater(grid) = &mut stretched.kind else { panic!("expected a Repeater") };
            grid.copy_rotation = 1e-305;
            grid.backdrop.tone_aspect = 1e308;
            grid.backdrop.rotate_by_tone = rotate_by_tone;
            if rotate_by_tone {
                grid.backdrop.sample = Some(Arc::new(crate::repeater::BackdropSample::new(1, 1, Affine::scale(100.0), vec![[0; 3]]).unwrap()));
            }
            let exact = doc.symbol_boxes().with_exact_geometry();
            let copies = stretched.expand(Some(&doc));
            let drawn = copies.iter().filter_map(|copy| copy.geometric_bounds_with(&exact)).reduce(|a, b| a.union(b)).unwrap();
            let interrupted = stretched.interrupted_repeater_bounds(Affine::IDENTITY, || 0.0, &NestedCount::new(Some(&doc))).unwrap();
            assert!(
                interrupted.is_finite() && interrupted.inflate(1e-9, 1e-9).contains_rect(drawn),
                "{geometry:?}, rotate_by_tone={rotate_by_tone}: {interrupted:?} {drawn:?}"
            );
        }

        // A thin source's copies stay finite when the possible radius overflows, and the estimate holds them.
        let thin = Arc::new(Node::path(NodeId(5), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 0.1)), Appearance::default_art()));
        for (geometry, copy_rotation) in [(RepeaterGeometry::Grid, 90.0), (RepeaterGeometry::Recursion, 90.0), (RepeaterGeometry::Grid, 0.0)] {
            let mut stretched = laid_out_as(geometry, thin.clone());
            let RepeatKind::Repeater(grid) = &mut stretched.kind else { panic!("expected a Repeater") };
            grid.copy_rotation = copy_rotation;
            grid.backdrop.tone_aspect = 1e308;
            if copy_rotation == 0.0 {
                (grid.backdrop.rotate_by_tone, grid.backdrop.tone_rotation) = (true, 90.0);
                grid.backdrop.sample = Some(Arc::new(crate::repeater::BackdropSample::new(1, 1, Affine::scale(100.0), vec![[0; 3]]).unwrap()));
            }
            let exact = doc.symbol_boxes().with_exact_geometry();
            let copies = stretched.expand(Some(&doc));
            for to_frame in [Affine::IDENTITY, Affine::translate((1e308, 0.0)), Affine::translate((-1e308, 0.0))] {
                let case = format!("{geometry:?}, copy_rotation={copy_rotation}, {to_frame:?}");
                let drawn = copies.iter().filter_map(|copy| copy.bounds_in_frame(&exact, to_frame, false)).reduce(|a, b| a.union(b)).unwrap();
                assert!(drawn.is_finite() && drawn.width() > 1e305, "{case}: {drawn:?}");
                let interrupted = stretched.interrupted_repeater_bounds(to_frame, || 0.0, &NestedCount::new(Some(&doc))).unwrap();
                assert!(has_finite_size(&interrupted) && interrupted.contains_rect(drawn), "{case}: {interrupted:?} {drawn:?}");
            }
        }
    }

    /// Area type in `frame` whose letters fill the box `letters`, named "Tile".
    fn tile_type(frame: Rect, letters: Rect) -> Node {
        let mut text = crate::TextObject::point(craft_geom::Point::ZERO, "H", Default::default());
        text.kind = crate::TextKind::Area { frame: shapes::rectangle(frame) };
        text.cached_bounds = Some(letters);
        let mut typed = Node::new(NodeId(20), NodeKind::Text(Box::new(text)));
        typed.name = Some("Tile".into());
        typed
    }

    /// The outlines that print makes of `typed`, in the box `letters`.
    fn outlined_type(typed: Node, letters: Rect) -> Arc<Node> {
        let mut outlined = Node::path(NodeId(21), shapes::rectangle(letters), Appearance::default_art());
        outlined.extras_mut().laid_out_as = Some(Arc::new(typed));
        Arc::new(outlined)
    }

    /// An unclipped Repeater of `source`, with a 10-unit square beside it when they are placed "in turn".
    fn repeater_placing(source: Arc<Node>, layout: &str) -> RepeatSpec {
        use crate::repeater_template::{RepeaterTemplate, TemplateArea};

        let mut repeat = repeater(false);
        repeat.source[0] = source;
        if layout == "in turn" {
            repeat.source.insert(1, sq(0.0, 0.0, 10.0));
        }
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("expected a Repeater") };
        match layout {
            "symbol art" => grid.symbol_art = true,
            "in turn" => grid.source_selection = SourceSelection::Cycle,
            "Template" => {
                let area = TemplateArea { name: "Tile".into(), bounds: Rect::new(0.0, 0.0, 10.0, 10.0) };
                grid.geometry = RepeaterGeometry::Template;
                grid.template = RepeaterTemplate::new(vec![area]).map(Box::new);
            }
            _ => {}
        }
        repeat
    }

    /// Copies laid out by area type that print outlined are drawn where its letters are, here beside its
    /// frame, also for type in perspective. The visual box of the Repeater holds them, also along turned
    /// axes, and so does that of a Repeat of the Repeater.
    #[test]
    fn visual_bounds_hold_outlined_letters_outside_the_frame_that_places_them() {
        let doc = Document::new(200.0, 200.0);
        let symbols = doc.symbol_boxes();
        let letters = Rect::new(20.0, 0.0, 30.0, 10.0);
        let flat = tile_type(Rect::new(0.0, 0.0, 10.0, 10.0), letters);
        let mut projected = flat.clone();
        let projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
        projected.extras_mut().perspective = Some(Box::new(crate::PerspectiveAttachment { projection, ..Default::default() }));
        for (perspective, typed) in [(false, flat), (true, projected)] {
            let outlined = outlined_type(typed, letters);
            for layout in ["together", "symbol art", "in turn", "Template"] {
                let case = format!("{layout}, in perspective: {perspective}");
                let holds = |measured: Option<Rect>, drawn: Rect, what: &str| {
                    let measured = measured.expect("the copies have a box");
                    assert!(measured.inflate(1e-9, 1e-9).contains_rect(drawn), "{case}, {what}: {measured:?} {drawn:?}");
                };
                let repeat = repeater_placing(outlined.clone(), layout);
                let copies = repeat.expand(Some(&doc));
                let around = |frame: Affine| copies.iter().filter_map(|n| n.bounds_in_frame(&symbols, frame, true)).reduce(|a, b| a.union(b));
                let drawn = around(Affine::IDENTITY).expect("the Repeater draws copies");
                let node = Node::new(NodeId(22), NodeKind::Repeat(repeat));
                holds(node.visual_bounds_with(&symbols), drawn, "with symbol boxes");
                holds(node.visual_bounds(), drawn, "without symbol boxes");
                let turn = craft_geom::rotate_deg(30.0);
                holds(node.bounds_in_frame(&symbols, turn, true), around(turn).unwrap(), "along turned axes");

                let outer = RepeatSpec::grid(vec![Arc::new(node)], 5.0, 7.0);
                let moves = outer.transforms(Some(&doc));
                let all = moves.iter().map(|m| m.transform_rect_bbox(drawn)).reduce(|a, b| a.union(b)).expect("the Grid draws copies");
                let outer = Node::new(NodeId(23), NodeKind::Repeat(outer));
                holds(outer.visual_bounds_with(&symbols), all, "in a Grid with symbol boxes");
                holds(outer.visual_bounds(), all, "in a Grid without symbol boxes");
            }
        }
    }

    /// Type that print leaves live in a source beside an outlined one has room for its letters too.
    #[test]
    fn visual_bounds_hold_the_letters_of_live_type_beside_an_outlined_source() {
        let doc = Document::new(200.0, 200.0);
        let (frame, letters) = (Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(20.0, 0.0, 30.0, 10.0));
        let mut repeat = repeater_placing(outlined_type(tile_type(frame, frame), frame), "in turn");
        repeat.source[1] = Arc::new(tile_type(frame, letters));
        let placed = repeat.transforms_by_source(Some(&doc));
        let live = placed.iter().filter(|(_, source)| *source == Some(1)).map(|(m, _)| m.transform_rect_bbox(letters));
        let live = live.reduce(|a, b| a.union(b)).expect("copies of the live type");
        let node = Node::new(NodeId(22), NodeKind::Repeat(repeat));
        for measured in [node.visual_bounds_with(&doc.symbol_boxes()), node.visual_bounds()] {
            let measured = measured.expect("the copies have a box");
            assert!(measured.inflate(1e-9, 1e-9).contains_rect(live), "{measured:?} {live:?}");
        }
    }

    /// The copies of a clipped Repeater do not paint past its boundary, so its visual box has no room for
    /// the outlined letters that leave their frame.
    #[test]
    fn the_visual_bounds_of_a_clipped_repeater_have_no_room_for_outlined_letters() {
        let letters = Rect::new(20.0, 0.0, 30.0, 10.0);
        let outlined = outlined_type(tile_type(Rect::new(0.0, 0.0, 10.0, 10.0), letters), letters);
        let mut plain = Node::clone(&outlined);
        plain.extras_mut().laid_out_as = None;
        let [measured, without] = [outlined, Arc::new(plain)].map(|source| {
            let mut repeat = repeater(true);
            repeat.source[0] = source;
            Node::new(NodeId(22), NodeKind::Repeat(repeat)).visual_bounds().expect("the copies have a box")
        });
        assert!(near(measured, without), "{measured:?} {without:?}");
    }

    /// Once the measuring work runs out, a Repeater that places its sources one at a time still centers its
    /// copies by the type that print outlined, whose frame is narrower than its letters here.
    #[test]
    fn bounds_without_work_left_center_outlined_letters_by_their_type() {
        let doc = Document::new(200.0, 200.0);
        let letters = Rect::new(20.0, 0.0, 60.0, 10.0);
        let typed = tile_type(Rect::new(0.0, 0.0, 10.0, 10.0), letters);
        let outlined = outlined_type(typed.clone(), letters);
        let repeats = [Arc::new(typed), outlined].map(|source| repeater_placing(source, "in turn"));
        let exact = || doc.symbol_boxes().with_exact_geometry();
        let whole = repeats[0].bounds_in_frame(&exact(), Affine::IDENTITY, false).expect("the copies have a box");
        let most = exact().geometric_work_left().unwrap();
        let (mut work, mut placed) = (1, false);
        while work < most {
            let [canvas, print] = [&repeats[0], &repeats[1]].map(|repeat| {
                let symbols = exact();
                symbols.charge_repeat_measurement(most - work).unwrap();
                let bounds = repeat.bounds_in_frame(&symbols, Affine::IDENTITY, false).expect("the copies have a box");
                symbols.geometric_work_limit_hit().then_some(bounds)
            });
            if let (Some(canvas), Some(print)) = (canvas, print) {
                assert!(near(canvas, print), "{work}: {canvas:?} {print:?}");
                placed |= near(canvas, whole);
            }
            work += work / 20 + 1;
        }
        assert!(placed, "the work can run out after the copies are laid out");
    }

    /// A copy that turns a Repeat of type that print outlined also turns the type, which lays out the copies
    /// of that Repeat.
    #[test]
    fn a_turned_repeat_of_outlined_type_lays_out_its_copies_by_the_turned_type() {
        let doc = Document::new(200.0, 200.0);
        let letters = Rect::new(2.0, 2.0, 8.0, 12.0);
        let typed = tile_type(Rect::new(0.0, 0.0, 10.0, 30.0), letters);
        let outlined = outlined_type(typed.clone(), letters);
        let [canvas, print] = [Arc::new(typed), outlined].map(|source| {
            let mut repeat = Node::new(NodeId(22), NodeKind::Repeat(RepeatSpec::grid(vec![source], 5.0, 7.0)));
            place_art(&mut repeat, craft_geom::rotate_deg(90.0), false);
            let NodeKind::Repeat(repeat) = &repeat.kind else { panic!("the Repeat stays live") };
            repeat.transforms(Some(&doc))
        });
        assert_eq!((canvas.len(), print.len()), (9, 9));
        for (canvas, print) in canvas.iter().zip(&print) {
            let off = (canvas.translation() - print.translation()).hypot();
            assert!(off < 1e-9, "{print:?} in print, {canvas:?} on the canvas");
        }
    }

    /// An unclipped Template of `source` whose one area measures `w` × `h`, with one copy, at the
    /// middle of an 8-unit square boundary around the origin.
    fn template_of(source: &Arc<Node>, w: f64, h: f64) -> RepeatSpec {
        use crate::repeater_template::{RepeaterTemplate, TemplateArea};
        let mut source = source.clone();
        Arc::make_mut(&mut source).name = Some("Tile".into());
        let mut repeat = RepeatSpec::repeater(vec![source], sq(-4.0, -4.0, 8.0));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("expected a Repeater") };
        (grid.geometry, grid.clipped) = (RepeaterGeometry::Template, false);
        grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "Tile".into(), bounds: Rect::new(0.0, 0.0, w, h) }]).map(Box::new);
        repeat
    }

    #[test]
    fn template_estimates_cover_nested_grids_in_turned_copies() {
        let doc = Document::new(200.0, 200.0);
        let row = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(row_of(sq(0.0, 0.0, 10.0), 3, false))));
        let mut template = template_of(&row, 30.0, 10.0);
        let RepeatKind::Repeater(grid) = &mut template.kind else { panic!("expected a Repeater") };
        grid.copy_rotation = 90.0;
        assert_eq!(template.instances(Some(&doc)), 1);
        assert_estimates_hold_the_copies(&doc, &template, "a copy turn");
        // So do those in a frame where the row's possible reach overflows on one side only.
        let to_frame = Affine::translate((-1.5e308, 0.0)) * Affine::scale(3e306);
        let exact = doc.symbol_boxes().with_exact_geometry();
        let copies = template.expand(Some(&doc));
        let drawn = copies.iter().filter_map(|copy| copy.bounds_in_frame(&exact, to_frame, false)).reduce(|a, b| a.union(b)).unwrap();
        assert!(has_finite_size(&drawn), "{drawn:?}");
        let mut left = 0;
        loop {
            let limited = doc.symbol_boxes().with_exact_geometry();
            limited.charge_repeat_measurement(crate::MAX_SYMBOL_NODES - left).unwrap();
            let estimate = template.bounds_in_frame(&limited, to_frame, false).unwrap();
            // Coordinates this large round to about 1e292.
            assert!(has_finite_size(&estimate) && estimate.inflate(1e294, 1e294).contains_rect(drawn), "{left} left: {estimate:?} {drawn:?}");
            if !limited.geometric_work_limit_hit() {
                break;
            }
            left += 1;
        }
        assert!(left > 1, "the allowance ran out at more than one stage");
        // A nested layout in a source that no area names adds no reach.
        let mut unnamed = template_of(&sq(0.0, 0.0, 10.0), 10.0, 10.0);
        let RepeatKind::Repeater(grid) = &mut unnamed.kind else { panic!("expected a Repeater") };
        grid.copy_rotation = 90.0;
        let estimate = |repeat: &RepeatSpec| repeat.interrupted_repeater_bounds(Affine::IDENTITY, || 0.0, &NestedCount::new(Some(&doc))).unwrap();
        let alone = estimate(&unnamed);
        unnamed.source.insert(1, row.clone());
        assert_eq!(estimate(&unnamed), alone);
        let nested = [Arc::new(Node::new(NodeId(4), NodeKind::Repeat(unnamed)))];
        let excess = turned_grid_excess(&nested, Placing::of(Affine::rotate(0.5)), NestedCount::new(Some(&doc)).geometry());
        assert_eq!(excess, (0.0, 0.0));
        // Copies of the whole Template that move or flip it lay the turned row out again.
        let nested = Arc::new(Node::new(NodeId(4), NodeKind::Repeat(template.clone())));
        for flip in [false, true] {
            assert_estimates_hold_the_copies(&doc, &row_of(nested.clone(), 2, flip), &format!("a Template in a row, flip={flip}"));
        }

        let RepeatKind::Repeater(grid) = &mut template.kind else { panic!("expected a Repeater") };
        (grid.copy_rotation, grid.backdrop.tone_aspect) = (30.0, 4.0);
        assert_estimates_hold_the_copies(&doc, &template, "a copy turn in stretched axes");
        let RepeatKind::Repeater(grid) = &mut template.kind else { panic!("expected a Repeater") };
        (grid.copy_rotation, grid.backdrop.rotate_by_tone, grid.backdrop.tone_rotation) = (0.0, true, 90.0);
        grid.backdrop.sample = Some(Arc::new(crate::repeater::BackdropSample::new(1, 1, Affine::scale(100.0), vec![[0; 3]]).unwrap()));
        assert_estimates_hold_the_copies(&doc, &template, "a tone turn");
    }

    #[test]
    fn measured_copies_stay_finite_in_a_frame_where_their_source_overflows() {
        let doc = Document::new(200.0, 200.0);
        let far = sq(1000.0, 0.0, 10.0);
        let to_frame = Affine::scale(1e306);
        for (case, mut repeat) in [("a Template", template_of(&far, 10.0, 10.0)), ("a Grid layout", laid_out_as(RepeaterGeometry::Grid, far))] {
            for turn in [0.0, 90.0] {
                let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("expected a Repeater") };
                grid.copy_rotation = turn;
                let exact = doc.symbol_boxes().with_exact_geometry();
                let copies = repeat.expand(Some(&doc));
                let drawn = copies.iter().filter_map(|copy| copy.bounds_in_frame(&exact, to_frame, false)).reduce(|a, b| a.union(b)).unwrap();
                assert!(has_finite_size(&drawn), "{case}, turned {turn}: {drawn:?}");
                let measured = repeat.bounds_in_frame(&exact, to_frame, false).unwrap();
                assert!(!exact.geometric_work_limit_hit());
                // Coordinates this large round to about 1e290.
                let near = |a: Rect, b: Rect| a.inflate(1e294, 1e294).contains_rect(b);
                assert!(
                    has_finite_size(&measured) && near(measured, drawn) && near(drawn, measured),
                    "{case}, turned {turn}: {measured:?} {drawn:?}"
                );
                // A quick measurement has no allowance to measure each copy, so it gives the placed boxes.
                let quick = repeat.bounds_in_frame(&doc.symbol_boxes(), to_frame, false).unwrap();
                assert!(has_finite_size(&quick) && near(quick, drawn), "{case}, turned {turn}: {quick:?} {drawn:?}");
            }
        }
    }

    #[test]
    fn template_estimates_cover_a_nested_grid_scaled_below_the_minimum_pitch() {
        // The fitted pitch of 0.0005 is below MIN_GRID_PITCH, so the drawn copy reaches past its area.
        let doc = Document::new(200.0, 200.0);
        let row = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(row_of(sq(0.0, 0.0, 10.0), 20, false))));
        let mut template = template_of(&row, 0.01, 0.01);
        // One copy, so the areas next to it have no centers inside the boundary.
        *template.source.last_mut().unwrap() = sq(-0.004, -0.004, 0.008);
        assert_eq!(template.instances(Some(&doc)), 1);
        assert_estimates_hold_the_copies(&doc, &template, "a small row");
    }

    #[test]
    fn grid_and_mirror_estimates_cover_nested_grids_in_flipped_copies() {
        let doc = Document::new(200.0, 200.0);
        let mut nested = RepeatSpec::grid(vec![sq(0.0, 0.0, 10.0)], 0.0, 0.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut nested.kind else { panic!("expected a grid") };
        (*rows, *cols) = (1, 3);
        let nested = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(nested)));
        let mut grid = RepeatSpec::grid(vec![nested.clone()], 0.0, 0.0);
        let RepeatKind::Grid { rows, cols, flip_cols, .. } = &mut grid.kind else { panic!("expected a grid") };
        (*rows, *cols, *flip_cols) = (1, 2, true);
        let mirror = RepeatSpec::mirror(vec![nested], 30.0, 40.0);
        for outer in [grid, mirror] {
            let node = Node::new(NodeId(4), NodeKind::Repeat(outer.clone()));
            let exact = doc.symbol_boxes().with_exact_geometry();
            let drawn = outer.expand(Some(&doc)).iter().filter_map(|copy| copy.geometric_bounds_with(&exact)).reduce(|a, b| a.union(b)).unwrap();
            assert!(!exact.geometric_work_limit_hit());
            assert!(node.geometric_bounds_with(&exact).unwrap().inflate(1e-9, 1e-9).contains_rect(drawn));

            // With the measurement allowance used up, the estimate still encloses every drawn copy.
            let limited = doc.symbol_boxes().with_exact_geometry();
            limited.charge_repeat_measurement(crate::MAX_SYMBOL_NODES - 10).unwrap();
            let estimate = node.geometric_bounds_with(&limited).unwrap();
            assert!(limited.geometric_work_limit_hit());
            assert!(estimate.inflate(1e-9, 1e-9).contains_rect(drawn), "{:?}: {estimate:?} {drawn:?}", outer.kind);
        }
    }

    /// A row of two copies of a three-tile Grid, 0..30 across, the second one flipped. The flipped
    /// Grid lays its tiles out to the right from the one it places at 50..60, up to 80.
    fn flipping_row() -> Arc<Node> {
        let inner = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(row_of(sq(0.0, 0.0, 10.0), 3, false))));
        Arc::new(Node::new(NodeId(4), NodeKind::Repeat(row_of(inner, 2, true))))
    }

    /// The box round what `node` draws, with every Repeat in it, except in the art of symbols,
    /// expanded into its copies.
    fn drawn_by_copies(doc: &Document, node: &Node) -> Option<Rect> {
        match &node.kind {
            NodeKind::Repeat(r) => r.expand(Some(doc)).iter().filter_map(|copy| drawn_by_copies(doc, copy)).reduce(|a, b| a.union(b)),
            NodeKind::Group { children, clip: false } => children.iter().filter_map(|c| drawn_by_copies(doc, c)).reduce(|a, b| a.union(b)),
            _ => node.geometric_bounds_with(&doc.symbol_boxes().with_exact_geometry()),
        }
    }

    fn near(a: Rect, b: Rect) -> bool {
        [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 1e-6)
    }

    #[test]
    fn quick_drawn_bounds_hold_the_repeats_that_copies_turn() {
        let mut doc = Document::new(200.0, 200.0);
        let row = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(row_of(sq(0.0, 0.0, 10.0), 3, false))));
        doc.symbols.push(crate::Symbol { dynamic: false, name: "Row".into(), art: row.clone() });
        let instance = Arc::new(Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Row".into(), xf: Affine::IDENTITY }));
        // Each cell draws one of the two sources, centered by the box the layout measures.
        let mut one_at_a_time = repeater(false);
        one_at_a_time.source.insert(0, flipping_row());
        let RepeatKind::Repeater(grid) = &mut one_at_a_time.kind else { panic!("expected a Repeater") };
        grid.source_selection = SourceSelection::Cycle;
        let mut template = template_of(&row, 30.0, 10.0);
        let RepeatKind::Repeater(grid) = &mut template.kind else { panic!("expected a Repeater") };
        grid.copy_rotation = 90.0;
        for (what, repeat) in [
            ("a flipped copy", row_of(row.clone(), 2, true)),
            ("a flipped copy of a symbol instance", row_of(instance, 2, true)),
            ("copies that move a row with a flipped copy", row_of(flipping_row(), 2, false)),
            ("a mirrored copy", RepeatSpec::mirror(vec![row.clone()], 30.0, 40.0)),
            ("turned copies", RepeatSpec::radial(vec![row], 5, Some(60.0))),
            ("a Repeater that draws one source in each cell", one_at_a_time.clone()),
            ("a mirrored one", RepeatSpec::mirror(vec![Arc::new(Node::new(NodeId(8), NodeKind::Repeat(one_at_a_time)))], 90.0, 40.0)),
            ("a Template", template),
        ] {
            let node = Node::new(NodeId(9), NodeKind::Repeat(repeat));
            let drawn = drawn_by_copies(&doc, &node).unwrap();
            for symbols in [doc.symbol_boxes(), doc.symbol_boxes().quick()] {
                let measured = crate::live::geometric_with_drawn_envelopes(&node, &symbols).unwrap();
                assert!(near(measured, drawn), "{what}: {measured:?}, drawn {drawn:?}");
            }
        }
    }

    #[test]
    fn a_repeat_that_flips_another_keeps_the_box_it_is_placed_by() {
        let doc = Document::new(200.0, 200.0);
        let row = flipping_row();
        let symbols = doc.symbol_boxes();
        assert_eq!(crate::live::geometric_with_drawn_envelopes(&row, &symbols), Some(Rect::new(0.0, 0.0, 80.0, 10.0)));
        assert_eq!(row.geometric_bounds_with(&symbols), Some(Rect::new(0.0, 0.0, 60.0, 10.0)));
        // Without an envelope in it, the box with drawn envelopes is the same one.
        assert_eq!(row.drawn_geometric_bounds_with(&symbols), Some(Rect::new(0.0, 0.0, 60.0, 10.0)));
    }

    /// Three nested Radial Repeats of 30 copies each, round a row of three tiles: 27,000 rows.
    fn many_turned_rows() -> Node {
        let mut node = Node::new(NodeId(3), NodeKind::Repeat(row_of(sq(0.0, 0.0, 10.0), 3, false)));
        for _ in 0..3 {
            node = Node::new(NodeId(4), NodeKind::Repeat(RepeatSpec::radial(vec![Arc::new(node)], 30, Some(100.0))));
        }
        node
    }

    #[test]
    fn quick_drawn_bounds_place_a_limited_number_of_copies() {
        let doc = Document::new(200.0, 200.0);
        let node = many_turned_rows();
        let copies_made = |measure: &dyn Fn() -> Option<Rect>| {
            COPIES_MADE.with(|n| n.set(0));
            let bounds = measure().unwrap();
            (bounds, COPIES_MADE.with(std::cell::Cell::get))
        };
        let exact = doc.symbol_boxes().with_exact_geometry();
        let (drawn, all) = copies_made(&|| node.geometric_bounds_with(&exact));
        assert!(!exact.geometric_work_limit_hit() && all > 20_000, "{all} copies");

        let symbols = doc.symbol_boxes();
        let (bounds, made) = copies_made(&|| node.visual_bounds_with(&symbols));
        assert!(made > 0 && made < 10_000, "{made} copies");
        assert!(bounds.is_finite() && bounds.inflate(1e-6, 1e-6).contains_rect(drawn), "{bounds:?} does not hold {drawn:?}");
        assert!(!symbols.geometric_work_limit_hit(), "the shared work is left alone");
        let work = symbols.bounds_work_used();
        assert!(work > made as u64, "{work} for {made} copies");
        // The box is kept, for an equal Repeat of the same source too.
        assert_eq!(copies_made(&|| node.clone().visual_bounds_with(&symbols)), (bounds, 0));
        assert_eq!(symbols.bounds_work_used(), work);
        let (_, ran_out) = symbols.measured_apart(|apart| node.geometric_bounds_with(apart)).unwrap();
        assert!(ran_out);
    }

    /// A turned Repeater that draws one source in each cell measures each source along its own axes, to
    /// center it. The Repeats in the sources take the work of the measurement for that.
    #[test]
    fn centering_the_sources_of_a_turned_repeater_takes_the_work_of_the_measurement() {
        let doc = Document::new(200.0, 200.0);
        let mut repeat = repeater(false);
        repeat.source.insert(0, Arc::new(many_turned_rows()));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("expected a Repeater") };
        grid.source_selection = SourceSelection::Cycle;
        grid.angle = 30.0;
        let symbols = doc.symbol_boxes();
        let measured = |what: &str, measure: &dyn Fn(&SymbolBoxes<'_>) -> Option<Rect>| {
            COPIES_MADE.with(|n| n.set(0));
            let (bounds, ran_out) = symbols.measured_apart(|apart| measure(apart)).unwrap();
            let made = COPIES_MADE.with(std::cell::Cell::get);
            assert!(ran_out && made > 0 && made < 10_000, "{what}: {made} copies");
            bounds
        };
        let bounds = measured("bounds", &|apart| repeat.bounds_in_frame(apart, Affine::IDENTITY, false));
        assert!(bounds.is_some_and(|b| b.is_finite()), "{bounds:?}");
        assert_eq!(measured("reach", &|apart| repeat.charged_copy_reach(apart, |_, _| Some(Rect::ZERO))), None);
    }

    /// The boxes that lay out copies measure a Repeat with the work of the boxes that measure the outer
    /// one, along the document's axes and turned.
    #[test]
    fn boxes_that_lay_out_copies_take_the_work_of_the_measurement() {
        let doc = Document::new(200.0, 200.0);
        let row = Node::new(NodeId(3), NodeKind::Repeat(row_of(sq(0.0, 0.0, 10.0), 400, false)));
        for frame in [Affine::IDENTITY, Affine::rotate(0.5)] {
            let exact = doc.symbol_boxes().with_exact_geometry();
            let layout = exact.own_layout_boxes();
            let alone = row.bounds_in_frame(&layout, frame, false);
            assert!(alone.is_some());
            assert_eq!((exact.bounds_work_used(), layout.bounds_work_used()), (0, 0), "nothing is charged outside a measurement");
            assert_eq!(exact.charging_layout(&layout, || row.bounds_in_frame(&layout, frame, false)), alone);
            let work = exact.bounds_work_used();
            assert!((400..4000).contains(&work), "{work} for 400 copies in {frame:?}");
            assert_eq!(layout.bounds_work_used(), 0, "the layout keeps its own work");
        }
    }

    /// A Template and a hex grid size their copies by the art of a turned symbol instance. Placing that
    /// art takes the work of the measurement, and once it runs out the bounds are an estimate.
    #[test]
    fn fitting_a_turned_symbol_instance_takes_the_work_of_the_measurement() {
        let mut doc = Document::new(200.0, 200.0);
        let points: Vec<Point> = (0..20_000).map(|i| Point::new(f64::from(i % 50), f64::from(i % 7))).collect();
        let path = craft_geom::PathData { subpaths: vec![craft_geom::SubPath::polyline(&points, false)] };
        let art = Arc::new(Node::path(NodeId(1), path, Appearance::default()));
        doc.symbols.push(crate::Symbol { name: "Large".into(), art, dynamic: false });
        let turned = NodeKind::SymbolInstance { symbol: "Large".into(), xf: Affine::rotate(0.5) };
        let turned = Arc::new(Node::new(NodeId(3), turned));
        let boxes = || doc.symbol_boxes().with_exact_geometry();
        let used = |symbols: &SymbolBoxes<'_>| crate::MAX_SYMBOL_NODES - symbols.geometric_work_left().unwrap();
        let alone = boxes();
        assert!(turned.geometric(Some(&alone)).is_some());
        let once = used(&alone);
        assert!(once >= 20_000, "{once} for 20,000 points");

        let limited_to = |work| {
            let symbols = boxes();
            symbols.charge_repeat_measurement(crate::MAX_SYMBOL_NODES - work).unwrap();
            symbols
        };
        for angle in [0.0, 30.0] {
            let mut template = template_of(&turned, 10.0, 10.0);
            let RepeatKind::Repeater(grid) = &mut template.kind else { panic!("expected a Repeater") };
            grid.angle = angle;
            for (layout, repeat) in [("Template", template), ("hex grid", hex_repeater(turned.clone(), angle))] {
                let what = format!("{layout} at {angle} degrees");
                // The reach measures no copies here, so its work is that of the layout.
                let reach = |_: &[Arc<Node>], m: Affine| Some(m.transform_rect_bbox(Rect::new(0.0, 0.0, 1.0, 1.0)));
                let symbols = boxes();
                assert!(repeat.charged_copy_reach(&symbols, reach).is_some(), "{what}");
                assert!(used(&symbols) >= once, "{what}: {} for the layout, {once} for the art", used(&symbols));

                let symbols = boxes();
                let bounds = repeat.bounds_in_frame(&symbols, Affine::IDENTITY, false).unwrap();
                assert!(!symbols.geometric_work_limit_hit(), "{what}");
                if angle == 0.0 {
                    // The bounds place the art to lay the copies out and again to measure them.
                    assert!(used(&symbols) >= 2 * once, "{what}: {} for the bounds, {once} for the art", used(&symbols));
                }

                let assert_estimate = |work| {
                    let reach = |_: &[Arc<Node>], _: Affine| panic!("{what}: reach called after the layout ran out of work");
                    assert_eq!(repeat.charged_copy_reach(&limited_to(work), reach), None, "{what}");
                    let limited = limited_to(work);
                    let estimate = repeat.bounds_in_frame(&limited, Affine::IDENTITY, false).unwrap();
                    assert!(limited.geometric_work_limit_hit(), "{what}");
                    assert!(estimate.inflate(1e-9, 1e-9).contains_rect(bounds), "{what}: {estimate:?} does not hold {bounds:?}");
                };
                assert_estimate(once / 2);

                if angle != 0.0 && !repeat.template_layout() {
                    // The first fit finishes in document axes. The fit in grid axes needs a new measurement.
                    let limited = limited_to(once);
                    let layout = limited.own_layout_boxes();
                    let count = NestedCount::new(None).with_template_symbols(Some(&layout)).taking_work_from(Some(&limited));
                    let (source, interrupted) = repeat.budget_source_bounds(&count);
                    assert!(source.is_some() && !interrupted && !limited.geometric_work_limit_hit(), "{what}");
                    let RepeatKind::Repeater(grid) = &repeat.kind else { panic!("expected a Repeater") };
                    assert_eq!(repeat.source_in_frame(grid, source, &count), Err(()), "{what}");
                    assert!(limited.geometric_work_limit_hit(), "{what}");
                    assert_estimate(once);
                }
            }
        }
    }

    /// Hovers and clicks make new boxes each time. They take the measurement of an unchanged Repeat
    /// from the last ones, and measure one that has moved.
    #[test]
    fn quick_drawn_bounds_are_kept_for_the_next_boxes_until_the_repeat_changes() {
        let doc = Document::new(200.0, 200.0);
        let mut row = (*flipping_row()).clone();
        let measure = |row: &Node| {
            COPIES_MADE.with(|n| n.set(0));
            let bounds = crate::live::geometric_with_drawn_envelopes(row, &doc.kept_symbol_boxes()).unwrap();
            (bounds, COPIES_MADE.with(std::cell::Cell::get))
        };
        let (bounds, made) = measure(&row);
        assert!(near(bounds, Rect::new(0.0, 0.0, 80.0, 10.0)) && made > 0, "{bounds:?}, {made} copies");
        assert_eq!(measure(&row), (bounds, 0));
        row.transform(Affine::translate((5.0, 0.0)), false);
        let (moved, made) = measure(&row);
        assert!(near(moved, Rect::new(5.0, 0.0, 85.0, 10.0)) && made > 0, "{moved:?}, {made} copies");
    }

    /// An unnamed instance of a variant fills the Template area named after the variant's base
    /// symbol. Once the symbol is no variant, no area draws it, and the kept box is not used.
    #[test]
    fn quick_drawn_bounds_of_a_template_follow_the_bases_of_symbol_variants() {
        let mut doc = Document::new(200.0, 200.0);
        let row = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(row_of(sq(0.0, 0.0, 10.0), 3, false))));
        for (name, art) in [("Tile", sq(0.0, 0.0, 10.0)), ("Row", row)] {
            doc.symbols.push(crate::Symbol { dynamic: false, name: name.into(), art });
        }
        doc.set_symbol_variant("Row", Some(&crate::SymbolVariant { of: "Tile".into(), swaps: vec![] }));
        let instance = Arc::new(Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Row".into(), xf: Affine::IDENTITY }));
        let mut template = template_of(&instance, 30.0, 10.0);
        Arc::make_mut(&mut template.source[0]).name = None;
        let node = Node::new(NodeId(9), NodeKind::Repeat(template));
        let kept = |doc: &Document| crate::live::geometric_with_drawn_envelopes(&node, &doc.kept_symbol_boxes());
        assert!(kept(&doc).is_some());
        doc.set_symbol_variant("Row", None);
        assert_eq!(kept(&doc), None);
    }

    #[test]
    fn quick_drawn_bounds_do_not_depend_on_what_was_measured_before() {
        let mut doc = Document::new(200.0, 200.0);
        doc.symbols.push(crate::Symbol { dynamic: false, name: "Row".into(), art: flipping_row() });
        let instance = Arc::new(Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Row".into(), xf: Affine::IDENTITY }));
        let nodes = [
            many_turned_rows(),
            (*flipping_row()).clone(),
            Node::new(NodeId(6), NodeKind::Repeat(RepeatSpec::mirror(vec![instance.clone()], 30.0, 40.0))),
            (*instance).clone(),
        ];
        let alone = nodes.each_ref().map(|n| n.visual_bounds_with(&doc.symbol_boxes()));
        let forward = doc.symbol_boxes();
        assert_eq!(nodes.each_ref().map(|n| n.visual_bounds_with(&forward)), alone);
        assert_eq!(nodes.each_ref().map(|n| n.visual_bounds_with(&forward)), alone, "measured again");
        let backward = doc.symbol_boxes();
        for (n, alone) in nodes.iter().zip(alone).rev() {
            assert_eq!(n.visual_bounds_with(&backward), alone);
        }
    }

    #[test]
    fn transform_review_partial_repeater_source_in_frame_keeps_an_estimate() {
        let doc = Document::new(200.0, 200.0);
        let inner = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(repeater(true))));
        let point = sq(10.0, 10.0, 0.0);
        let mut outer = repeater(true);
        outer.source[0] = inner;
        outer.source.insert(1, point);
        let RepeatKind::Repeater(grid) = &mut outer.kind else { panic!("expected a Repeater") };
        grid.angle = 23.0;

        let work = std::cell::Cell::new(0);
        let charge = |amount| {
            work.set(work.get() + amount);
            Some(())
        };
        let meter = NestedCount::with_charge(None, Some(&charge));
        let (source, interrupted) = outer.budget_source_bounds(&meter);
        assert!(source.is_some() && !interrupted);
        let exact = doc.symbol_boxes().with_exact_geometry();
        let bounds = outer.bounds_in_frame(&exact, Affine::IDENTITY, false).unwrap();
        assert!(!exact.geometric_work_limit_hit());

        // Leave enough work for the document-space source, but none for its turned boundary.
        let limited = doc.symbol_boxes().with_exact_geometry();
        limited.charge_repeat_measurement(crate::MAX_SYMBOL_NODES - work.get()).unwrap();
        let estimate = outer.bounds_in_frame(&limited, Affine::IDENTITY, false);
        assert!(limited.geometric_work_limit_hit());
        assert_eq!(estimate, Some(bounds));

        outer.source.remove(0);
        let exact = doc.symbol_boxes().with_exact_geometry();
        assert!(outer.bounds_in_frame(&exact, Affine::IDENTITY, false).is_none(), "a completed point-only source cannot fit");
        assert!(!exact.geometric_work_limit_hit());
        assert!(outer.bounds_in_frame(&limited, Affine::IDENTITY, false).is_none(), "the point can still be measured without shared work");
    }

    #[test]
    fn repeater_estimates_cover_a_nested_grid_scaled_below_the_minimum_pitch() {
        // A 20 × 20 Grid of 10-unit squares fitted into 0.01-unit cells has a scaled pitch of at
        // most 0.0006, below MIN_GRID_PITCH, so each drawn copy reaches past its cell. The
        // second case has spacing.
        for spacing in [0.0, 2.0] {
            repeater_estimate_covers_a_small_nested_grid(spacing);
        }
    }

    fn repeater_estimate_covers_a_small_nested_grid(spacing: f64) {
        let doc = Document::new(200.0, 200.0);
        let mut nested = RepeatSpec::grid(vec![sq(0.0, 0.0, 10.0)], spacing, spacing);
        let RepeatKind::Grid { rows, cols, .. } = &mut nested.kind else { panic!("expected a grid") };
        (*rows, *cols) = (20, 20);
        let nested = Arc::new(Node::new(NodeId(2), NodeKind::Repeat(nested)));
        let mut outer = RepeatSpec::repeater(vec![nested], sq(0.0, 0.0, 0.05));
        let RepeatKind::Repeater(grid) = &mut outer.kind else { panic!("expected a Repeater") };
        (grid.extent_w, grid.extent_h, grid.space_x, grid.space_y, grid.angle, grid.clipped) = (0.01, 0.01, 0.0, 0.0, 0.0, false);
        let node = Node::new(NodeId(3), NodeKind::Repeat(outer.clone()));

        let exact = doc.symbol_boxes().with_exact_geometry();
        let copies = outer.expand(Some(&doc));
        assert!(!copies.is_empty());
        let drawn = copies.iter().filter_map(|copy| copy.geometric_bounds_with(&exact)).reduce(|a, b| a.union(b)).unwrap();
        assert!(!exact.geometric_work_limit_hit());
        assert!(drawn.width() > 0.05 + 0.009, "the drawn copies reach past the cells: {drawn:?}");

        // With the measurement allowance used up, the estimate still encloses every drawn copy.
        let limited = doc.symbol_boxes().with_exact_geometry();
        limited.charge_repeat_measurement(crate::MAX_SYMBOL_NODES - 10).unwrap();
        let estimate = node.geometric_bounds_with(&limited).unwrap();
        assert!(limited.geometric_work_limit_hit());
        assert!(estimate.inflate(1e-9, 1e-9).contains_rect(drawn), "{estimate:?} {drawn:?}");

        // So does the estimate made before the copies are laid out.
        let interrupted = outer.interrupted_repeater_bounds(Affine::IDENTITY, || 0.0, &NestedCount::new(Some(&doc))).unwrap();
        assert!(interrupted.inflate(1e-9, 1e-9).contains_rect(drawn), "{interrupted:?} {drawn:?}");

        // Leave enough work to lay the copies out but not to measure them.
        let work = std::cell::Cell::new(0);
        let charge = |amount| {
            work.set(work.get() + amount);
            Some(())
        };
        let meter = NestedCount::with_charge(None, Some(&charge));
        let (source, source_interrupted) = outer.budget_source_bounds(&meter);
        let kept = outer.kept(&meter, meter.nodes(outer.repeated()));
        assert!(outer.laid_out_in(source, source_interrupted, &meter, kept).is_some_and(|placements| !placements.kept.is_empty()));
        let limited = doc.symbol_boxes().with_exact_geometry();
        limited.charge_repeat_measurement(crate::MAX_SYMBOL_NODES - work.get()).unwrap();
        let laid_out = node.geometric_bounds_with(&limited).unwrap();
        assert!(limited.geometric_work_limit_hit());
        assert_ne!(laid_out, interrupted, "the copies were laid out");
        assert!(laid_out.inflate(1e-9, 1e-9).contains_rect(drawn), "{laid_out:?} {drawn:?}");
    }

    #[test]
    fn repeater_fallback_uses_the_existing_layout_and_retains_empty_results() {
        let doc = Document::new(200.0, 200.0);
        let frame = Affine::rotate(0.2);
        for repeat in [repeater(true), repeater(false), RepeatSpec::repeater(vec![sq(0.0, 0.0, 0.0)], sq(0.0, 0.0, 100.0))] {
            let exact = repeat.bounds_in_frame(&doc.symbol_boxes().with_exact_geometry(), frame, false);
            let limited = doc.symbol_boxes().with_exact_geometry();
            assert!(limited.charge_repeat_measurement(u64::MAX).is_none());
            SOURCE_LAYOUTS.with(|n| n.set(0));
            let fallback = repeat.bounds_in_frame(&limited, frame, false);
            assert_eq!(SOURCE_LAYOUTS.with(std::cell::Cell::get), 1);
            assert_eq!(fallback.is_some(), exact.is_some());
            if let (Some(bounds), Some(outline)) = (fallback, exact) {
                let bounds = bounds.inflate(1e-9, 1e-9);
                assert_eq!(bounds.union(outline), bounds);
            }
        }
    }

    #[test]
    fn repeater_review_layout_cache_retains_only_measurements() {
        // A budget walk may visit hundreds of large nested grids. Its summaries must not
        // own placement buffers, including buffers for empty or rejected layouts.
        assert!(!std::mem::needs_drop::<RepeatLayout>(), "cached measurements must not own allocations");
        let valid = repeater(true);
        let empty = RepeatSpec::repeater(vec![sq(0.0, 0.0, 0.0)], sq(0.0, 0.0, 100.0));
        let mut invalid = repeater(false);
        let RepeatKind::Repeater(g) = &mut invalid.kind else { panic!("repeater") };
        g.extent_w = f64::NAN;
        let count = NestedCount::new(None);
        for r in [&valid, &empty, &invalid] {
            let layout = r.measured_layout(&count);
            assert_eq!(layout.placement_count, r.transforms(None).len());
            assert_eq!(layout.bounds.is_some(), std::ptr::eq(r, &valid));
            assert!(Arc::ptr_eq(&layout, &r.measured_layout(&count)));
        }
    }

    #[test]
    fn grid_offsets() {
        assert!(close(tile_offset(TileType::Grid, 10.0, 20.0, 2, 3), Vec2::new(20.0, 60.0)));
        assert!(close(tile_offset(TileType::Grid, 10.0, 20.0, -1, -1), Vec2::new(-10.0, -20.0)));
        assert_eq!(tile_period(TileType::Grid, 10.0, 20.0), (10.0, 20.0));
    }

    #[test]
    fn brick_by_row_offsets() {
        let t = TileType::BrickByRow { offset: 0.5 };
        assert!(close(tile_offset(t, 10.0, 20.0, 0, 1), Vec2::new(5.0, 20.0)));
        assert!(close(tile_offset(t, 10.0, 20.0, 0, 2), Vec2::new(0.0, 40.0)));
        assert!(close(tile_offset(t, 10.0, 20.0, 1, -1), Vec2::new(15.0, -20.0)));
        assert_eq!(tile_period(t, 10.0, 20.0), (10.0, 40.0));
        let t3 = TileType::BrickByRow { offset: 1.0 / 3.0 };
        assert_eq!(tile_period(t3, 10.0, 20.0), (10.0, 60.0));
    }

    #[test]
    fn brick_by_column_offsets() {
        let t = TileType::BrickByColumn { offset: 0.25 };
        assert!(close(tile_offset(t, 10.0, 20.0, 1, 0), Vec2::new(10.0, 5.0)));
        assert!(close(tile_offset(t, 10.0, 20.0, 3, 1), Vec2::new(30.0, 35.0)));
        assert_eq!(tile_period(t, 10.0, 20.0), (40.0, 20.0));
    }

    #[test]
    fn bricks_repeat_when_their_offsets_add_up_to_a_tile_in_24_rows_or_columns() {
        let repeats = |tile_type: TileType| PatternDef { tile_type, ..PatternDef::new("Tile", vec![]) }.repeats();
        for (offset, expected) in [(0.0, true), (0.25, true), (2.0 / 3.0, true), (1.0 / 24.0, true), (1.0 / 25.0, false), (0.01, false)] {
            let bricks = [TileType::BrickByRow { offset }, TileType::BrickByColumn { offset }];
            assert_eq!(bricks.map(repeats), [expected; 2], "{offset}");
        }
        assert_eq!([TileType::Grid, TileType::HexByRow, TileType::HexByColumn].map(repeats), [true; 3]);
    }

    /// Next to the origin the strip is far thinner than what counts as an overlap. At 1e8 it is wider than the
    /// distance between two numbers there, 1.5e-8.
    #[test]
    fn the_strip_left_out_of_a_fill_is_as_wide_as_rounding_there() {
        let strip = |def: &PatternDef, x: f64| x + 10.0 - def.surely_in(Rect::new(x, 0.0, x + 10.0, 10.0)).x1;
        let def = PatternDef::new("Tile", vec![]);
        let far_tile = PatternDef { tile: Rect::new(1e8, 0.0, 1e8 + 10.0, 10.0), ..def.clone() };
        let near = strip(&def, 0.0);
        assert!((0.0..1e-13).contains(&near), "{near}");
        for (case, strip) in [("the fill", strip(&def, 1e8)), ("the tile", strip(&far_tile, 0.0))] {
            assert!((1.5e-8..1e-6).contains(&strip), "{case}: {strip}");
        }
    }

    #[test]
    fn hex_offsets() {
        let c = TileType::HexByColumn;
        assert!(close(tile_offset(c, 10.0, 20.0, 1, 0), Vec2::new(7.5, 10.0)));
        assert!(close(tile_offset(c, 10.0, 20.0, 2, 1), Vec2::new(15.0, 20.0)));
        assert!(close(tile_offset(c, 10.0, 20.0, -1, 0), Vec2::new(-7.5, 10.0)));
        assert_eq!(tile_period(c, 10.0, 20.0), (15.0, 20.0));
        let r = TileType::HexByRow;
        assert!(close(tile_offset(r, 10.0, 20.0, 0, 1), Vec2::new(5.0, 15.0)));
        assert!(close(tile_offset(r, 10.0, 20.0, 1, 2), Vec2::new(10.0, 30.0)));
        assert_eq!(tile_period(r, 10.0, 20.0), (10.0, 30.0));
    }

    #[test]
    fn tilings_are_periodic_on_their_period() {
        // Every instance shifted by the period is again an instance.
        for tt in [
            TileType::Grid,
            TileType::BrickByRow { offset: 0.5 },
            TileType::BrickByColumn { offset: 0.25 },
            TileType::HexByColumn,
            TileType::HexByRow,
        ] {
            let (w, h) = (10.0, 20.0);
            let (pw, ph) = tile_period(tt, w, h);
            let all: Vec<Vec2> = (-8..8).flat_map(|j| (-8..8).map(move |i| tile_offset(tt, w, h, i, j))).collect();
            for o in all.iter().filter(|o| o.x.abs() < 30.0 && o.y.abs() < 30.0) {
                for d in [Vec2::new(pw, 0.0), Vec2::new(0.0, ph)] {
                    assert!(all.iter().any(|p| close(*p, *o + d)), "{tt:?} {o:?}+{d:?}");
                }
            }
        }
    }

    /// The pixels a unit of pattern space has along x and y in the image of `def`'s tiles at two
    /// pixels a point, for tiles `placed` on the page inside the tiles drawn in the space `around`.
    fn drawn_pixels(def: &PatternDef, placed: Affine, around: Affine) -> [f64; 2] {
        let [a, b, c, d, _, _] = (Affine::scale(PAGE_PX) * def.drawn_space(placed, around) * placed).as_coeffs();
        assert!(b.abs() < 1e-9 && c.abs() < 1e-9, "the image's axes are the tile's: {b}, {c}");
        [a, d]
    }

    fn assert_drawn(got: [f64; 2], want: [f64; 2], case: &str) {
        assert!(got.iter().zip(want).all(|(got, want)| (got / want - 1.0).abs() < 1e-6), "{case}: {got:?}, not {want:?}");
    }

    /// An axis whose period would pass the longest side is drawn smaller, and the other one is not.
    #[test]
    fn tiles_are_drawn_smaller_where_their_period_passes_the_longest_side() {
        let mut def = PatternDef::new("tile", vec![]);
        def.tile = Rect::new(0.0, 0.0, 512.0, 100.0);
        for (scale, want) in [(1.0, [2.0, 2.0]), (2.0, [4.0, 4.0]), (8.0, [4.0, 16.0])] {
            assert_drawn(drawn_pixels(&def, Affine::scale(scale), Affine::IDENTITY), want, &format!("scale {scale}"));
        }
        // A period of four columns.
        def.tile_type = TileType::BrickByColumn { offset: 0.25 };
        for (scale, want) in [(0.5, [1.0, 1.0]), (1.0, [1.0, 2.0])] {
            assert_drawn(drawn_pixels(&def, Affine::scale(scale), Affine::IDENTITY), want, &format!("four columns at scale {scale}"));
        }
        // Tiles placed without an inverse keep the space around them.
        for scale in [0.0, f64::INFINITY, f64::NAN] {
            assert_eq!(def.drawn_space(Affine::scale(scale), Affine::scale(3.0)), Affine::scale(3.0), "scale {scale}");
        }
    }

    /// Tiles inside others are drawn at the scale of the image of the tiles around them, along each
    /// axis: 12 pixels a unit are rounded up to 16, and 1.25 times as many to 32.
    #[test]
    fn tiles_inside_stretched_tiles_are_drawn_at_the_scale_of_the_image_around_them() {
        let mut def = PatternDef::new("tile", vec![]);
        def.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        let (outer, inner) = (Affine::scale_non_uniform(6.0, 1.0), Affine::scale_non_uniform(1.25, 1.0));
        assert_drawn(drawn_pixels(&def, outer, Affine::IDENTITY), [16.0, 8.0], "the outer tiles");
        let around = def.drawn_space(outer, Affine::IDENTITY);
        assert_drawn(drawn_pixels(&def, outer * inner, around), [32.0, 16.0], "the inner tiles");
        assert_drawn(drawn_pixels(&def, outer * inner, Affine::IDENTITY), [16.0, 8.0], "the same tiles inside no others");
    }

    /// Three pixels a unit are drawn as four, up to the longest side, and a scale of a power of two
    /// that comes out a little larger is not drawn twice as large.
    #[test]
    fn tiles_are_drawn_larger_where_their_scale_is_rounded_up() {
        let mut def = PatternDef::new("tile", vec![]);
        def.tile = Rect::new(0.0, 0.0, 200.0, 200.0);
        for (scale, pixels) in [(1.5, 4.0), (3.0, 8.0), (4.5, 10.24), (2.0 * (1.0 + 1e-8), 4.0)] {
            assert_drawn(drawn_pixels(&def, Affine::scale(scale), Affine::IDENTITY), [pixels, pixels], &format!("scale {scale}"));
        }
        // A period of 80.5 by 80 pixels is drawn 81 by 80 pixels large.
        def.tile = Rect::new(0.0, 0.0, 40.25, 40.0);
        assert_eq!(def.raster_size((2.0, 2.0)), (81, 80));
        assert_drawn(drawn_pixels(&def, Affine::IDENTITY, Affine::IDENTITY), [81.0 / 40.25, 2.0], "a size rounded up");
    }

    /// A period of millions of units still gets an image of at most the longest side, and the space of
    /// the size it has there.
    #[test]
    fn the_longest_periods_are_drawn_at_the_longest_side() {
        let mut def = PatternDef::new("tile", vec![]);
        for side in [2_048_001.0, 1e9, 1e200] {
            def.tile = Rect::new(0.0, 0.0, side, side);
            let longest = MAX_TILE_PX as u16;
            assert_eq!(def.raster_size(raster_scale(Affine::scale(PAGE_PX), def.period())), (longest, longest), "{side}");
            assert_drawn(drawn_pixels(&def, Affine::IDENTITY, Affine::IDENTITY), [MAX_TILE_PX / side; 2], &format!("side {side}"));
        }
        // The width of a brick tiling's period can pass the largest number.
        def.tile = Rect::new(0.0, 0.0, 1e308, 10.0);
        def.tile_type = TileType::BrickByColumn { offset: 0.25 };
        let (cols, rows) = def.raster_size(raster_scale(Affine::scale(PAGE_PX), def.period()));
        assert_eq!((cols, rows), (MAX_TILE_PX as u16, 20));
        let around = Affine::scale(2.0);
        assert_eq!(def.drawn_space(Affine::IDENTITY, around), around);
    }

    #[test]
    fn raster_scale_is_power_of_two_and_capped() {
        let even = |s: f64| raster_scale(Affine::scale(s), (10.0, 10.0));
        assert_eq!(even(1.0), (1.0, 1.0));
        assert_eq!(even(1.5), (2.0, 2.0));
        assert_eq!(even(3.0), (4.0, 4.0));
        // Turning art by a degree a few times leaves its scale a rounding error above 2.
        assert_eq!(even(2.0 + 4.0 * f64::EPSILON), (2.0, 2.0));
        // A change within 2× keeps the raster.
        assert_eq!(even(2.1), even(3.9));
        // Only the axis with the long period is capped.
        assert_eq!(raster_scale(Affine::scale(64.0), (1000.0, 10.0)), (MAX_TILE_PX / 1000.0, 64.0));
    }

    #[test]
    fn raster_scale_limits_a_subpixel_axis_when_the_longer_period_caps_the_base() {
        let placed = Affine::scale_non_uniform(0.25, 64.0);
        assert_eq!(raster_scale(placed, (1.0, 2048.0)), (1.0, 1.0));
    }

    /// The longer axis of a stretched tile has the pixels its length on the canvas asks for, however
    /// the tile is turned, and the other one those of the mean scale. A placement that is not a number,
    /// or shows nothing, still gives a scale.
    #[test]
    fn raster_scale_follows_the_stretch_of_the_longer_axis() {
        let scale = |placed: Affine| raster_scale(placed, (10.0, 10.0));
        let stretched = Affine::scale_non_uniform(16.0, 1.0 / 16.0);
        assert_eq!(scale(stretched), (16.0, 1.0));
        assert_eq!(scale(craft_geom::rotate_deg(30.0) * stretched), (16.0, 1.0));
        assert_eq!(scale(Affine::scale_non_uniform(-0.5, 8.0)), (2.0, 8.0));
        // A slant makes a unit along y longer and leaves its rows as far apart as they were. Squeezed
        // along a line between its axes, a tile has two long sides close together.
        assert_eq!(scale(Affine::new([1.0, 0.0, 8.0, 1.0, 0.0, 0.0])), (1.0, 1.0));
        assert_eq!(scale(Affine::scale_non_uniform(0.002, 7500.0) * craft_geom::rotate_deg(37.0)), (4.0, 4.0));
        for placed in [Affine::scale(0.0), Affine::scale_non_uniform(0.0, 1.0), Affine::scale(f64::NAN), Affine::scale(f64::INFINITY)] {
            let (x, y) = scale(placed);
            assert!(x.is_finite() && x > 0.0 && y.is_finite() && y > 0.0, "{placed:?}: {x}, {y}");
        }
    }

    #[test]
    fn tile_type_parse() {
        assert_eq!(TileType::parse("brickByRow", Some(0.25)), Some(TileType::BrickByRow { offset: 0.25 }));
        assert_eq!(TileType::parse("hex-by-row", None), Some(TileType::HexByRow));
        assert_eq!(TileType::parse("nope", None), None);
        for id in TileType::IDS {
            assert_eq!(TileType::parse(id, None).unwrap().id(), id);
        }
    }

    #[test]
    fn preview_paint_order_respects_overlap() {
        let mut def = PatternDef::new("p", vec![sq(0.0, 0.0, 10.0)]);
        def.copies = 3;
        assert!(close(*def.preview_offsets_in_paint_order().last().unwrap(), Vec2::new(-10.0, -10.0)));
        let mut d2 = def.clone();
        d2.overlap = Overlap { right_in_front: true, bottom_in_front: true };
        assert!(close(*d2.preview_offsets_in_paint_order().last().unwrap(), Vec2::new(10.0, 10.0)));
        assert_eq!(def.preview_offsets_in_paint_order().len(), 9);
        let (before, after) = def.preview_offsets_dimmed_sides();
        assert_eq!(before.len() + after.len(), 8);
        assert!(before.iter().all(|o| *o != Vec2::ZERO) && after.iter().all(|o| *o != Vec2::ZERO));
    }

    #[test]
    fn covering_offsets_and_overlap_order() {
        let def = PatternDef::new("p", vec![sq(0.0, 0.0, 10.0)]);
        let offs = def.offsets_covering(Rect::new(0.0, 0.0, 30.0, 20.0));
        // 3×2 tiles fully inside, plus neighbours touching the edges are excluded (strict overlap).
        assert_eq!(offs.len(), 6, "{offs:?}");
        // Left/top in front: the top-left tile is drawn last.
        assert!(close(*offs.last().unwrap(), Vec2::ZERO));
        let mut d2 = def.clone();
        d2.overlap = Overlap { right_in_front: true, bottom_in_front: true };
        assert!(close(*d2.offsets_covering(Rect::new(0.0, 0.0, 30.0, 20.0)).last().unwrap(), Vec2::new(20.0, 10.0)));
    }

    /// Art far from its tile is placed only where it touches the region: the positions between
    /// the tile and the art don't count.
    #[test]
    fn art_far_from_its_tile_covers_only_where_it_touches() {
        let near = PatternDef::new("near", vec![sq(0.0, 0.0, 10.0)]);
        let far = PatternDef { tile: near.tile, ..PatternDef::new("far", vec![sq(-1000.0, -1000.0, 10.0)]) };
        let region = Rect::new(0.0, 0.0, 30.0, 20.0);
        let (near, far) = (near.offsets_covering(region), far.offsets_covering(region));
        assert!(!far.is_empty() && far.len() <= 2 * near.len(), "{} vs {}", far.len(), near.len());
    }

    /// The 250,000-position budget is shared by the art's box and the tile's: a region each box
    /// alone could count, but not both, gives none.
    #[test]
    fn far_art_and_its_tile_share_one_position_budget() {
        let near = PatternDef::new("near", vec![sq(0.0, 0.0, 10.0)]);
        // Far enough that the two boxes' index ranges don't overlap.
        let far = PatternDef { tile: near.tile, ..PatternDef::new("far", vec![sq(-10000.0, -10000.0, 10.0)]) };
        // 160,801 positions for each box, 321,602 for both.
        let big = Rect::new(0.0, 0.0, 3950.0, 3950.0);
        assert!(!near.offsets_covering(big).is_empty());
        assert!(far.offsets_covering(big).is_empty());
        assert!(!far.offsets_covering(Rect::new(0.0, 0.0, 3000.0, 3000.0)).is_empty());
    }

    /// Positions in both boxes' ranges count once: art whose range overlaps the tile's is placed
    /// where the union of the two ranges fits under the budget, though the ranges add up to more.
    #[test]
    fn positions_both_far_boxes_reach_count_once_in_the_budget() {
        let near = PatternDef::new("near", vec![sq(0.0, 0.0, 10.0)]);
        let far = PatternDef { tile: near.tile, ..PatternDef::new("far", vec![sq(-1000.0, -1000.0, 10.0)]) };
        // 160,801 positions for each box, 231,001 for both together.
        assert_eq!(far.offsets_covering(Rect::new(0.0, 0.0, 3950.0, 3950.0)).len(), 225_025);
    }

    /// The box of what the art paints adds the instances that it touches the region from, in paint
    /// order. One that is not finite, or too large to walk the positions of, adds none.
    #[test]
    fn the_painted_box_adds_the_instances_that_reach_the_region() {
        let base = PatternDef::new("p", vec![sq(0.0, 0.0, 10.0)]);
        let region = Rect::new(1.0, 1.0, 9.0, 9.0);
        let own = [Vec2::ZERO];
        assert_eq!(base.offsets_covering(region), own);
        let painted = Rect::new(20.0, 0.0, 30.0, 10.0);
        let left = Vec2::new(-20.0, 0.0);
        for (right_in_front, expected) in [(true, [left, Vec2::ZERO]), (false, [Vec2::ZERO, left])] {
            let def = PatternDef { overlap: Overlap { right_in_front, bottom_in_front: true }, ..base.clone() };
            assert_eq!(def.offsets_reaching(region, &[painted]), expected, "right in front: {right_in_front}");
        }
        // The box is in the coordinates of the art, whose tile can start anywhere.
        let shift = Vec2::new(300.0, -70.0);
        let far = PatternDef { tile: base.tile + shift, ..PatternDef::new("p", vec![sq(300.0, -70.0, 10.0)]) };
        let found = far.offsets_reaching(region, &[painted + shift]);
        assert!(found.len() == 2 && found.contains(&left) && found.contains(&Vec2::ZERO), "{found:?}");
        for refused in [Rect::new(-1e6, -1e6, 1e6, 1e6), Rect::new(0.0, 0.0, f64::INFINITY, 10.0), Rect::new(f64::NAN, 0.0, 10.0, 10.0)] {
            assert_eq!(base.offsets_reaching(region, &[refused]), own, "{refused:?}");
        }
    }

    /// Repeats count as left out only where a painted box outside the art shows them and takes a period
    /// past a limit: on positions, or on copies of the art.
    #[test]
    fn repeats_are_left_out_where_painted_boxes_pass_a_limit() {
        let def = PatternDef::new("p", vec![sq(0.0, 0.0, 10.0)]);
        let points: Vec<Point> = (0..4_000).map(|i| Point::new(f64::from(i % 2) * 10.0, 5.0)).collect();
        let detailed = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, false));
        let heavy = PatternDef { tile: def.tile, ..PatternDef::new("p", vec![Arc::new(Node::path(NodeId(1), detailed, Appearance::default()))]) };
        let (near, past) = (Rect::new(-10.0, 0.0, 20.0, 10.0), Rect::new(-3_000.0, -3_000.0, 3_000.0, 3_000.0));
        // A period with this box takes about 10,000 tiles: few positions, but many copies of detailed art.
        let wide = Rect::new(0.0, 0.0, 1_000.0, 1_000.0);
        let unbounded = Rect::new(0.0, 0.0, f64::INFINITY, 10.0);
        let rows = [
            ("no box", &def, vec![], false),
            ("a box inside the tile", &def, vec![Rect::new(2.0, 2.0, 8.0, 8.0)], false),
            ("a box over the tiles beside it", &def, vec![near], false),
            ("a box past the positions", &def, vec![near, past], true),
            ("a box without an end", &def, vec![unbounded], false),
            ("plain art over many tiles", &def, vec![wide], false),
            ("detailed art over the tiles beside it", &heavy, vec![near], false),
            ("detailed art over many tiles", &heavy, vec![wide], true),
        ];
        let period = Rect::new(0.0, 0.0, 10.0, 10.0);
        for (what, def, painted, expected) in rows {
            assert_eq!(def.leaves_out_painted(&painted), expected, "{what}");
            if expected {
                assert_eq!(def.offsets_reaching(period, &painted), def.offsets_covering(period), "{what}");
            }
        }
    }

    /// Separate painted boxes can add repeats even when their enclosing box exceeds the position limit.
    #[test]
    fn diagonally_separated_painted_boxes_add_their_own_repeats() {
        let def = PatternDef::new("p", vec![sq(0.0, 0.0, 20.0)]);
        let region = Rect::new(1.0, 1.0, 9.0, 9.0);
        let a = Rect::new(12000.0, 12000.0, 12010.0, 12010.0);
        let b = Rect::new(-12000.0, -12000.0, -11990.0, -11990.0);
        assert_eq!(def.offsets_reaching(region, &[a.union(b)]), [Vec2::ZERO]);
        assert_eq!(def.offsets_reaching(region, &[a, b]), [Vec2::new(12000.0, 12000.0), Vec2::ZERO, Vec2::new(-12000.0, -12000.0)]);
    }

    /// Distant places add their own repeats and none between them, also with more boxes than are kept
    /// apart. The boxes of one place are joined first, even where one place alone has too many.
    #[test]
    fn distant_groups_of_painted_boxes_add_their_own_repeats() {
        let def = PatternDef::new("p", vec![sq(0.0, 0.0, 20.0)]);
        let region = Rect::new(1.0, 1.0, 9.0, 9.0);
        for (groups, boxes_per_group) in [(9, 1), (9, 5), (2, 40)] {
            let mut painted = Vec::new();
            let mut expected = vec![Vec2::ZERO];
            for k in 1..=groups {
                let y = 12_000.0 * f64::from(k);
                for i in 0..boxes_per_group {
                    let x = y + 20.0 * f64::from(i);
                    painted.push(Rect::new(x, y, x + 10.0, y + 10.0));
                    expected.push(Vec2::new(-x, -y));
                }
            }
            let offsets = def.offsets_reaching(region, &painted);
            assert_eq!(offsets.len(), expected.len(), "{groups} groups of {boxes_per_group}");
            for offset in expected {
                assert!(offsets.contains(&offset), "{offset:?} with {groups} groups of {boxes_per_group}");
            }
            // The walk of each place is short, for the region and for the period.
            let positions = def.painted_positions(region, &painted);
            assert!((2 * offsets.len()..10_000).contains(&positions), "{positions} positions");
        }
        // A box past the limit is not walked.
        assert_eq!(def.painted_positions(region, &[Rect::new(0.0, 0.0, 1e6, 1e6)]), 0);
    }

    /// The positions that the ranges of three boxes share count once in the budget. A painted box
    /// that takes the three past it adds no instances, and one that fits adds its own.
    #[test]
    fn positions_three_boxes_reach_count_once_in_the_budget() {
        let near = PatternDef::new("near", vec![sq(0.0, 0.0, 10.0)]);
        let far = PatternDef { tile: near.tile, ..PatternDef::new("far", vec![sq(-1000.0, -1000.0, 10.0)]) };
        let region = Rect::new(0.0, 0.0, 3950.0, 3950.0);
        let count = |x: f64, y: f64| far.offsets_reaching(region, &[Rect::new(x, y, x + 10.0, y + 10.0)]).len();
        // 231,001 positions for the art and the tile, 256,051 with this box.
        assert_eq!(count(500.0, -500.0), far.offsets_covering(region).len());
        // 241,001 with this one.
        assert!(count(-1000.0, 0.0) > far.offsets_covering(region).len());
        // Two painted boxes with overlapping ranges also fit together with the art and tile.
        let painted = [Rect::new(-1000.0, 0.0, -990.0, 10.0), Rect::new(-1000.0, -10.0, -990.0, 0.0)];
        assert!(far.offsets_reaching(region, &painted).len() > far.offsets_covering(region).len());
    }

    /// A painted box adds no instances where the copies of the art would hold more objects and points
    /// than a fill places. The same box adds its instances for art with fewer points.
    #[test]
    fn a_painted_box_adds_no_more_copies_than_a_fill_places() {
        let region = Rect::new(1.0, 1.0, 9.0, 9.0);
        // The box meets the region from about 10,000 instances.
        let painted = Rect::new(0.0, 0.0, 1000.0, 1000.0);
        let small = PatternDef::new("small", vec![sq(0.0, 0.0, 10.0)]);
        assert!(small.offsets_reaching(region, &[painted]).len() > 5_000);
        let on_circle = |i: u32| Point::new(5.0, 5.0) + Vec2::from_angle(f64::from(i) * std::f64::consts::TAU / 4_000.0) * 4.0;
        let points: Vec<Point> = (0..4_000).map(on_circle).collect();
        let ring = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, true));
        let many = PatternDef { tile: small.tile, ..PatternDef::new("many", vec![Arc::new(Node::path(NodeId(1), ring, Appearance::default()))]) };
        assert_eq!(many.offsets_reaching(region, &[painted]), [Vec2::ZERO]);
        // A box that a small region takes can be too much for the whole period, here 24 rows.
        let wide = Rect::new(0.0, 0.0, 400.0, 400.0);
        let rows = PatternDef { tile_type: TileType::BrickByRow { offset: 1.0 / 24.0 }, ..many };
        let (w, h) = rows.period();
        let period = Rect::new(0.0, 0.0, w, h);
        assert!(rows.offsets_with_painted(region, &[wide]).unwrap().len() > 1_000);
        assert!(rows.offsets_with_painted(period, &[wide]).is_none());
        assert_eq!(rows.offsets_reaching(region, &[wide]), rows.offsets_covering(region));
        assert_eq!(rows.offsets_reaching(period, &[wide]), rows.offsets_covering(period));
        let narrower = Rect::new(0.0, 0.0, 200.0, 200.0);
        assert!(rows.offsets_reaching(period, &[narrower]).len() > rows.offsets_covering(period).len());
        // Where the box is too much for the period, the canvas draws the instances that cover each
        // region. Where only the region is too large for it, the instances cannot be listed.
        assert_eq!(rows.offsets_as_drawn(region, &[wide]), Some(rows.offsets_covering(region)));
        assert_eq!(rows.offsets_as_drawn(period, &[wide]), Some(rows.offsets_covering(period)));
        let tall = Rect::new(0.0, 0.0, 10.0, h * 5.0);
        assert!(!rows.offsets_covering(tall).is_empty());
        assert_eq!(rows.offsets_as_drawn(tall, &[narrower]), None);
        assert_eq!(rows.offsets_reaching(tall, &[narrower]), rows.offsets_covering(tall));
        let (w, h) = small.period();
        let period = Rect::new(0.0, 0.0, w, h);
        assert!(small.offsets_reaching(period, &[painted]).len() > small.offsets_covering(period).len());
    }

    /// The cap bounds the positions the walk visits, both ends of each range included: a region
    /// whose ranges hold exactly 250,000 positions is placed, one whose ranges hold 250,001 isn't.
    #[test]
    fn the_position_cap_counts_every_position_the_walk_visits() {
        let def = PatternDef::new("p", vec![sq(0.0, 0.0, 10.0)]);
        let count = |r: Rect| def.covering_ranges(r).map(|(_, v)| v.iter().map(|r| (r.1 - r.0 + 1) * (r.3 - r.2 + 1)).sum::<i64>());
        // 500 x 500 positions.
        let full = Rect::new(0.0, 0.0, 4940.0, 4940.0);
        assert_eq!(count(full), Some(250_000));
        assert!(!def.offsets_covering(full).is_empty());
        // 53 x 4,716 = 249,948 positions; one row more is 53 x 4,717 = 250,001.
        assert_eq!(count(Rect::new(0.0, 0.0, 470.0, 47_100.0)), Some(249_948));
        assert!(def.offsets_covering(Rect::new(0.0, 0.0, 470.0, 47_110.0)).is_empty());
    }

    /// An envelope gets no tiles, instead of an empty list of them, for a region past the position
    /// cap, so it keeps the pattern fill there.
    #[test]
    fn tiles_past_the_position_cap_leave_the_pattern_fill_to_the_envelope() {
        let def = PatternDef::new("p", vec![sq(0.0, 0.0, 10.0)]);
        let past = Rect::new(0.0, 0.0, 470.0, 47_110.0);
        let as_stored = |a: &Node| Some(a.clone());
        assert!(def.instances_in_for_warp(Affine::IDENTITY, past, false, &as_stored).is_none());
        assert!(def.instances_in_for_warp_reserving(Affine::IDENTITY, past, false, &as_stored, |_| Vec::new(), |_| true).is_none());
        let near = Rect::new(1.0, 1.0, 9.0, 9.0);
        assert_eq!(def.instances_in_for_warp(Affine::IDENTITY, near, false, &as_stored).map(|tiles| tiles.len()), Some(1));
        let tiles = def.instances_in_for_warp_reserving(Affine::IDENTITY, near, false, &as_stored, |_| Vec::new(), |_| true);
        assert_eq!(tiles.map(|tiles| tiles.len()), Some(1));
        assert!(def.instances_in(Affine::IDENTITY, past).is_empty());
    }

    /// An envelope gets the tiles whose painted boxes touch the region too, and its caller is charged
    /// for them. With boxes too large for a whole period it gets the tiles of the art alone, and where
    /// only the region is too large it gets none.
    #[test]
    fn a_warp_takes_the_tiles_that_painted_boxes_add() {
        let def = PatternDef::new("p", vec![sq(0.0, 0.0, 10.0)]);
        let as_stored = |a: &Node| Some(a.clone());
        let placed = |region: Rect, painted: Rect| {
            let charged = std::cell::Cell::new(0);
            let reserve = |count: usize| {
                charged.set(charged.get() + count);
                true
            };
            let tiles = def.instances_in_for_warp_reserving(Affine::IDENTITY, region, false, &as_stored, |_| vec![painted], reserve);
            (tiles.map(|tiles| tiles.len()), charged.get())
        };
        let near = Rect::new(1.0, 1.0, 9.0, 9.0);
        let rows = [
            (near, Rect::new(2.0, 2.0, 8.0, 8.0), (Some(1), 1)),
            // The tile to the left paints into the region.
            (near, Rect::new(10.0, 0.0, 20.0, 10.0), (Some(2), 2)),
            (near, Rect::new(0.0, 0.0, 6_000.0, 6_000.0), (Some(1), 1)),
            // 40 by 40 tiles, which the painted box widens by 480 in each direction.
            (Rect::new(0.0, 0.0, 400.0, 400.0), Rect::new(0.0, 0.0, 4_800.0, 4_800.0), (None, 1_600)),
        ];
        for (region, painted, expected) in rows {
            assert_eq!(placed(region, painted), expected, "{region:?} with {painted:?}");
        }
    }

    /// A caller is charged for the tiles' objects as the art is stored before it is evaluated, and
    /// then for what evaluating adds to every tile. When it refuses the first, nothing is evaluated.
    #[test]
    fn a_warp_asks_its_caller_for_the_objects_of_the_tiles() {
        let def = PatternDef::new("p", vec![sq(0.0, 0.0, 10.0)]);
        let evaluated = std::cell::Cell::new(0);
        // The object in a group: two objects for the one stored.
        let grouped = |a: &Node| {
            evaluated.set(evaluated.get() + 1);
            Some(Node::group(NodeId(0), vec![Arc::new(a.clone())]))
        };
        let placed = |room: usize| {
            let charged = std::cell::RefCell::new(vec![]);
            let reserve = |count: usize| {
                charged.borrow_mut().push(count);
                charged.borrow().iter().sum::<usize>() <= room
            };
            evaluated.set(0);
            let tiles =
                def.instances_in_for_warp_reserving(Affine::IDENTITY, Rect::new(1.0, 1.0, 19.0, 19.0), false, &grouped, |_| Vec::new(), reserve);
            (tiles.map(|tiles| tiles.len()), charged.into_inner(), evaluated.get())
        };
        assert_eq!(placed(8), (Some(4), vec![4, 4], 1));
        assert_eq!(placed(7), (None, vec![4, 4], 1));
        assert_eq!(placed(3), (None, vec![4], 0));
    }

    /// A region far too large to count for either box gives none, though the two boxes' counts
    /// and the positions they share are all too large to hold. Checked on the ranges, not by
    /// walking them, so a regression fails instead of running out of memory.
    #[test]
    fn far_art_in_a_region_too_large_for_either_box_has_no_offsets() {
        let far = PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 10.0), ..PatternDef::new("far", vec![sq(-1000.0, -1000.0, 10.0)]) };
        assert!(far.covering_ranges(Rect::new(0.0, 0.0, 1e12, 1e12)).is_none());
    }

    /// Where the art's box and the tile's both reach the region, each instance comes once, in
    /// paint order.
    #[test]
    fn far_art_instances_come_once_in_paint_order() {
        let base = PatternDef::new("near", vec![sq(0.0, 0.0, 10.0)]);
        let region = Rect::new(0.0, 0.0, 2000.0, 20.0);
        // Art in the tile's rows, and art 3 rows up, so some rows are in only one box's range.
        // The tile reaches the region from (0, 0), the art up to `last`.
        let cases = [(-1000.0, 0.0, Vec2::new(2990.0, 10.0)), (-1000.0, -30.0, Vec2::new(2990.0, 40.0))];
        for ((x, y, last), (right, down)) in
            cases.into_iter().flat_map(|c| [(false, false), (true, false), (false, true), (true, true)].map(|o| (c, o)))
        {
            let far = PatternDef {
                tile: base.tile,
                overlap: Overlap { right_in_front: right, bottom_in_front: down },
                ..PatternDef::new("far", vec![sq(x, y, 10.0)])
            };
            let offs = far.offsets_covering(region);
            assert!(offs.contains(&Vec2::ZERO) && offs.contains(&last), "{y}");
            for p in offs.windows(2) {
                let row = if down { p[0].y.total_cmp(&p[1].y) } else { p[1].y.total_cmp(&p[0].y) };
                let col = if right { p[0].x.total_cmp(&p[1].x) } else { p[1].x.total_cmp(&p[0].x) };
                assert_eq!(row.then(col), std::cmp::Ordering::Less, "{y} {right} {down}: {:?}", p);
            }
        }
    }

    /// A symbol instance is measured without its symbol's art: where its tile reaches the region,
    /// the instance is counted though its measured box doesn't.
    #[test]
    fn a_symbol_instance_in_the_tile_is_counted_where_its_tile_reaches() {
        let inst = Arc::new(Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "s".into(), xf: Default::default() }));
        let def = PatternDef { tile: Rect::new(0.0, 0.0, 100.0, 100.0), ..PatternDef::new("p", vec![inst]) };
        assert!(def.offsets_covering(Rect::new(50.0, 50.0, 60.0, 60.0)).contains(&Vec2::ZERO));
    }

    /// An effect paints past the art's box (which leaves effects out): where the tile reaches the
    /// region, the instance is placed there.
    #[test]
    fn art_whose_shadow_paints_in_the_tile_is_placed_where_the_tile_reaches() {
        let mut dot = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        dot.appearance.effects.push(crate::Effect {
            id: "stylize.dropShadow".into(),
            params: serde_json::json!({"x": 50, "y": 0, "blur": 0}),
            visible: true,
        });
        let def = PatternDef { tile: Rect::new(0.0, 0.0, 100.0, 100.0), ..PatternDef::new("p", vec![Arc::new(dot)]) };
        assert_eq!(def.instances_in(Affine::IDENTITY, Rect::new(52.0, 2.0, 58.0, 8.0)).len(), 1);
    }

    /// Art crossing the tile's edge whose drop shadow paints outside both the art's box and the
    /// tile: the copy whose shadow reaches the region is placed, as the box round art and tile
    /// places it.
    #[test]
    fn a_shadow_of_art_crossing_the_tile_edge_is_placed_where_it_paints() {
        let mut dot = Node::path(NodeId(1), shapes::rectangle(Rect::new(90.0, 40.0, 110.0, 50.0)), Appearance::default());
        dot.appearance.effects.push(crate::Effect {
            id: "stylize.dropShadow".into(),
            params: serde_json::json!({"x": 7, "y": 7, "blur": 0}),
            visible: true,
        });
        let def = PatternDef { tile: Rect::new(0.0, 0.0, 100.0, 100.0), ..PatternDef::new("p", vec![Arc::new(dot)]) };
        // The copy one tile left paints its shadow at (-3, 47)-(17, 57).
        assert!(def.offsets_covering(Rect::new(0.0, 52.0, 300.0, 300.0)).contains(&Vec2::new(-100.0, 0.0)));
    }

    /// A symbol instance on the tile's edge, measured without its symbol as a small square: the
    /// copy one tile left, whose symbol may paint in the region, is placed.
    #[test]
    fn a_symbol_instance_on_the_tile_edge_is_placed_where_its_symbol_may_paint() {
        let inst = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::translate((100.0, 50.0)) });
        let def = PatternDef { tile: Rect::new(0.0, 0.0, 100.0, 100.0), ..PatternDef::new("p", vec![Arc::new(inst)]) };
        assert!(def.offsets_covering(Rect::new(0.0, 65.0, 300.0, 300.0)).contains(&Vec2::new(-100.0, 0.0)));
    }

    #[test]
    fn a_region_too_large_to_count_has_no_offsets() {
        // A pattern scaled by 1e-20 covers a 100 pt square with a region of 1e22 pt.
        let def = PatternDef::new("p", vec![sq(0.0, 0.0, 10.0)]);
        assert!(def.offsets_covering(Rect::new(-1e22, -1e22, 1e22, 1e22)).is_empty());
        assert!(def.offsets_covering(Rect::new(f64::NEG_INFINITY, 0.0, f64::INFINITY, 10.0)).is_empty());
        // Far out, a region one tile wide and 1e12 pt tall still counts its rows.
        assert!(def.offsets_covering(Rect::new(1e18, 0.0, 1e18, 1e12)).is_empty());
        let tiny = Affine::scale(1e-20);
        assert!(def.instances_in(tiny, Rect::new(0.0, 0.0, 100.0, 100.0)).is_empty());
    }

    /// Only a fill that needs too many tiles exceeds the limit: one that draws nothing for another
    /// reason (no art, a collapsed placement, a region that isn't finite) doesn't.
    #[test]
    fn a_fill_of_too_many_tiles_exceeds_the_tile_limit() {
        let def = PatternDef::new("p", vec![sq(0.0, 0.0, 10.0)]);
        let region = Rect::new(0.0, 0.0, 100.0, 100.0);
        assert!(!def.exceeds_tile_limit(Affine::IDENTITY, region));
        // A tile of 0.01 pt: a hundred million positions.
        assert!(def.exceeds_tile_limit(Affine::scale(1e-3), region));
        assert!(def.exceeds_tile_limit(Affine::scale(1e-20), region));
        assert!(!def.exceeds_tile_limit(Affine::scale(0.0), region));
        assert!(!def.exceeds_tile_limit(Affine::IDENTITY, Rect::new(f64::NEG_INFINITY, 0.0, f64::INFINITY, 10.0)));
        assert!(!PatternDef::new("empty", vec![]).exceeds_tile_limit(Affine::scale(1e-3), region));
    }

    /// An envelope is told that a fill needs too many tiles, apart from one that lays none. The art is
    /// evaluated once for all the tiles, and not for a fill that lays none.
    #[test]
    fn a_warp_gets_no_tiles_for_a_fill_of_too_many() {
        let def = PatternDef::new("p", vec![sq(0.0, 0.0, 10.0)]);
        let region = Rect::new(0.0, 0.0, 100.0, 100.0);
        let evaluated = std::cell::Cell::new(0);
        let tiles = |xf: Affine| {
            evaluated.set(0);
            let art = |a: &Node| {
                evaluated.set(evaluated.get() + 1);
                Some(a.clone())
            };
            (def.instances_in_for_warp(xf, region, false, &art), evaluated.get())
        };
        assert_eq!(tiles(Affine::scale(1e-3)), (None, 0));
        let (placed, times) = tiles(Affine::IDENTITY);
        assert!(placed.is_some_and(|tiles| tiles.len() >= 100));
        assert_eq!(times, 1, "the art is evaluated once for all the tiles");
        assert_eq!(tiles(Affine::scale(0.0)), (Some(vec![]), 0));
        assert_eq!(def.instances_in_for_warp(Affine::IDENTITY, region, false, &|_| None), None, "art that the budget refuses");
    }

    /// The tiles of a warp have the work of evaluating their art counted for the first of them, and
    /// the live art in every one of them, without spending what is left when they do not fit.
    #[test]
    fn a_warp_charges_the_tiles_it_places() {
        use crate::live::{charge_generated, generation_left, reserve_placement_work, with_generation_budget, with_placement_work};
        let def = PatternDef::new("p", vec![sq(0.0, 0.0, 10.0)]);
        // Four tiles of one object each.
        let place = |art: crate::live::TileArt| def.instances_in_for_warp(Affine::IDENTITY, Rect::new(1.0, 1.0, 19.0, 19.0), false, art);
        let bounded = |mut left: usize| {
            let evaluate = |a: &Node| reserve_placement_work(|| 1).then(|| a.clone());
            let placed = with_placement_work(&mut left, || (place(&evaluate).map_or(0, |tiles| tiles.len()), 0));
            (placed.map(|(tiles, _)| tiles), left)
        };
        assert_eq!((bounded(4), bounded(3)), ((Some(4), 0), (None, 3)));
        // Evaluating the art generates 10 objects, and each tile is an object of the finished art.
        let generated = |budget: usize| {
            let evaluate = |a: &Node| charge_generated(10).then(|| a.clone());
            with_generation_budget(budget, || (place(&evaluate).map(|tiles| tiles.len()), generation_left()))
        };
        assert_eq!((generated(44), generated(43)), ((Some(4), Some(4)), (None, Some(33))));
        // Evaluating the art gives 3 objects that nothing is charged for.
        let uncharged = |budget: usize| {
            let evaluate = |a: &Node| Some(Node::group(NodeId(9), vec![Arc::new(a.clone()), Arc::new(a.clone())]));
            with_generation_budget(budget, || (place(&evaluate).map(|tiles| tiles.len()), generation_left()))
        };
        assert_eq!((uncharged(12), uncharged(11)), ((Some(4), Some(12)), (None, Some(11))));
        // Evaluating the art gives it a mask of 3 objects, which the finished art's charge leaves out:
        // each tile is one object and those 3.
        let masked = |budget: usize| {
            let evaluate = |a: &Node| {
                let mask = Node::group(NodeId(9), vec![Arc::new(a.clone()), Arc::new(a.clone())]);
                let mut n = a.clone();
                n.extras_mut().mask = Some(Box::new(crate::OpacityMask::new(mask, true)));
                Some(n)
            };
            with_generation_budget(budget, || (place(&evaluate).map(|tiles| tiles.len()), generation_left()))
        };
        assert_eq!((masked(16), masked(15)), ((Some(4), Some(4)), (None, Some(15))));
    }

    /// The tiles of a detailed pattern are counted with their path points: 100 tiles that hold
    /// exactly the limit are placed, and one more is not.
    #[test]
    fn a_warp_gets_no_tiles_for_a_fill_of_too_much_detail() {
        // One object with 99,999 points on a line across the 10 pt tile.
        let points: Vec<Point> = (0..99_999).map(|i| Point::new(f64::from(i) / 1e4, 5.0)).collect();
        let line = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, false));
        let art = Node::path(NodeId(1), line, Appearance::basic(Paint::None, Paint::None, 1.0));
        let mut def = PatternDef::new("p", vec![Arc::new(art)]);
        def.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        assert_eq!(art_size(&def.art[0]), 100_000);
        assert!(def.copies_fit(100) && !def.copies_fit(101));
        assert!(!def.copies_fit(usize::MAX));
        // 101 tiles in a row.
        assert_eq!(def.offsets_covering(Rect::new(0.0, 0.0, 1010.0, 10.0)).len(), 101);
        let tiles = |width: f64| def.instances_in_for_warp(Affine::IDENTITY, Rect::new(0.0, 0.0, width, 10.0), false, &|a| Some(a.clone()));
        assert_eq!(tiles(1010.0), None);
        assert!(tiles(20.0).is_some_and(|tiles| tiles.len() == 2));
    }

    /// The paths that objects of other kinds keep count toward the detail of a tile as a path's own do:
    /// each copy of an object holds them too.
    #[test]
    fn a_tiles_detail_counts_the_paths_its_objects_keep() {
        use crate::{BlendSpec, CharStyle, EnvelopeKind, LiveShape, TextKind, TextObject};
        let line = |points: u32| {
            let points: Vec<Point> = (0..points).map(|i| Point::new(f64::from(i) / 1e4, 5.0)).collect();
            craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, false))
        };
        let text = |kind: Option<TextKind>| {
            let mut t = TextObject::point(Point::ZERO, "A", CharStyle::default());
            t.kind = kind.unwrap_or(t.kind);
            Node::new(NodeId(1), NodeKind::Text(Box::new(t)))
        };
        assert_eq!(art_size(&text(None)), 2, "the type and its one byte");
        let mut read = TextObject::point(Point::ZERO, "A", CharStyle::default());
        read.ruby.push(crate::RubySpan::new(0, 1, "reading"));
        assert_eq!(art_size(&Node::new(NodeId(1), NodeKind::Text(Box::new(read)))), 2 + 7, "and the bytes of its ruby");
        // The type, its one byte and the frame's points: 100 tiles hold exactly the limit.
        let mut def = PatternDef::new("p", vec![Arc::new(text(Some(TextKind::Area { frame: line(99_998) })))]);
        def.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        assert_eq!(art_size(&def.art[0]), 100_000);
        assert!(def.copies_fit(100) && !def.copies_fit(101));
        assert_eq!(art_size(&text(Some(TextKind::OnPath { path: line(7), start: 0.0, end: None }))), 2 + 7);

        let square = || (*sq(0.0, 0.0, 10.0)).clone();
        let plain = art_size(&square());
        assert_eq!(plain, 5);
        let mut live = square();
        let NodeKind::Path { live: shape, .. } = &mut live.kind else { panic!("expected a path") };
        *shape = Some(Box::new(LiveShape::Path { base: line(7), radii: vec![], kinds: vec![], radii_relative: false }));
        assert_eq!(art_size(&live), plain + 7, "the uncut outline of a live path");
        let mut woven = square();
        woven.extras_mut().intertwine = Some(Box::new(line(7)));
        woven.extras_mut().intertwine_tiers = vec![line(3)];
        assert_eq!(art_size(&woven), plain + 7 + 3, "the Intertwine areas");

        let children = vec![Arc::new(square()), Arc::new(square())];
        let spec = BlendSpec { spine: Some(line(7)), ..Default::default() };
        let blend = Node::new(NodeId(2), NodeKind::Blend { children, spec: Box::new(spec) });
        assert_eq!(art_size(&blend), 1 + 7 + 2 * plain, "the spine of a blend");
        let envelope = |kind: EnvelopeKind| {
            let kind = NodeKind::Envelope {
                content: vec![Arc::new(square())],
                kind: Box::new(kind),
                frame: Box::new(Affine::IDENTITY),
                options: Default::default(),
                fidelity: 50.0,
                editing: false,
            };
            art_size(&Node::new(NodeId(3), kind))
        };
        assert_eq!(envelope(EnvelopeKind::TopObject { path: line(7), corners: None, axes: None }), 1 + 7 + plain);
        assert_eq!(envelope(EnvelopeKind::Mesh { rows: 1, cols: 1, points: vec![Point::ZERO; 4], handles: vec![] }), 1 + 4 + plain);
    }

    /// The paint that stands in for a pattern is the first one its art shows; art that paints
    /// nothing gives no paint, and art without a color of its own gives none to use.
    #[test]
    fn the_stand_in_paint_is_the_first_the_art_shows() {
        let (red, blue) = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
        let square = |fill: Paint, stroke: Paint| {
            Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(fill, stroke, 1.0))
        };
        // The document has one brush, Leaves.
        let brushed = |s: &crate::StrokeLayer| s.brush.as_deref() == Some("Leaves");
        let of = |art: Vec<Node>, plate: bool| PatternDef::new("p", art.into_iter().map(Arc::new).collect()).stand_in_paint(plate, &brushed);
        let stand_in = |art: Vec<Node>| of(art, false).map(|found| found.paint);
        let hidden = Node { visible: false, ..square(red.clone(), Paint::None) };
        let clear = Node { opacity: 0.0, ..square(red.clone(), Paint::None) };
        let frame = square(Paint::None, Paint::None);
        let lines = Node::group(NodeId(2), vec![Arc::new(square(Paint::None, blue.clone()))]);
        assert_eq!(stand_in(vec![frame.clone(), hidden.clone(), clear.clone(), lines, square(red.clone(), Paint::None)]), Some(blue));
        assert_eq!(stand_in(vec![frame.clone(), hidden, clear]), Some(Paint::None));
        let line = |brush: &str| {
            let mut n = square(Paint::None, red.clone());
            n.appearance.stroke_mut().unwrap().brush = Some(brush.into());
            n
        };
        assert_eq!(stand_in(vec![line("Leaves")]), None, "the brush draws its own art");
        assert_eq!(stand_in(vec![line("Missing")]), Some(red.clone()), "without its brush the stroke is a plain line");
        // On a plate, an overprinting item left without a paint is the first one with no ink there.
        let mut cleared = frame.clone();
        cleared.appearance.items.iter_mut().for_each(|i| *i.overprint_mut() = true);
        let mut over = square(red.clone(), Paint::None);
        over.appearance.items.iter_mut().for_each(|i| *i.overprint_mut() = true);
        assert_eq!(of(vec![cleared.clone(), over.clone()], true), Some(StandIn { overprint: true, ..StandIn::plain(Paint::None) }));
        assert_eq!(of(vec![cleared, over], false), Some(StandIn { overprint: true, ..StandIn::plain(red.clone()) }));
        let symbol = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::IDENTITY });
        assert_eq!(stand_in(vec![frame, symbol.clone()]), None);
        let mut stained = symbol;
        stained.appearance = Appearance::basic(red.clone(), Paint::None, 0.0).into();
        assert_eq!(stand_in(vec![stained]), None, "the stain only tints the symbol's art");
        // A photo's own fill row doesn't draw until an effect gives it a shape.
        let im = crate::ImageObject {
            key: "photo".into(),
            width: 1,
            height: 1,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut photo = Node::new(NodeId(4), NodeKind::Image(Box::new(im)));
        photo.appearance = Appearance::basic(red.clone(), Paint::None, 0.0).into();
        assert_eq!(stand_in(vec![photo.clone()]), None);
        let shape = crate::Effect { id: "convertToShape.rectangle".into(), params: Default::default(), visible: true };
        photo.appearance.fill_mut().unwrap().effects.push(shape);
        assert_eq!(stand_in(vec![photo]), Some(red));
    }

    /// The opacities on the way to the stand-in paint multiply. Its fill's blending mode counts until
    /// an object or group has a mode of its own or isolates its blending.
    #[test]
    fn the_stand_in_paint_blends_as_its_art_does() {
        let art = |blend: BlendMode, opacity: f32| {
            let mut n = Node::clone(&sq(0.0, 0.0, 10.0));
            n.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
            let fill = n.appearance.fill_mut().unwrap();
            (fill.blend, fill.opacity) = (BlendMode::Darken, 0.5);
            Node { blend, opacity, ..n }
        };
        let found = |art: Node| PatternDef::new("p", vec![Arc::new(art)]).stand_in_paint(false, &|_| false).map(|s| (s.blend, s.opacity));
        let grouped = |n: Node, isolate: bool| Node { isolate, ..Node::group(NodeId(2), vec![Arc::new(n)]) };
        assert_eq!(found(art(BlendMode::Normal, 1.0)), Some((BlendMode::Darken, 0.5)));
        assert_eq!(found(art(BlendMode::Multiply, 1.0)), Some((BlendMode::Multiply, 0.5)));
        assert_eq!(found(art(BlendMode::Normal, 0.5)), Some((BlendMode::Darken, 0.25)));
        assert_eq!(found(Node { isolate: true, ..art(BlendMode::Normal, 0.5) }), Some((BlendMode::Normal, 0.25)));
        assert_eq!(found(Node { isolate: true, ..art(BlendMode::Normal, 1.0) }), Some((BlendMode::Normal, 0.5)));
        assert_eq!(found(Node { isolate: true, ..art(BlendMode::Multiply, 1.0) }), Some((BlendMode::Multiply, 0.5)));
        assert_eq!(found(grouped(art(BlendMode::Multiply, 0.5), false)), Some((BlendMode::Multiply, 0.25)));
        assert_eq!(found(grouped(art(BlendMode::Multiply, 0.5), true)), Some((BlendMode::Normal, 0.25)));
    }

    /// The stand-in paint keeps the overprint of the fill it comes from, and tells whether the object
    /// that has the fill or a group around it isolates blending, which keeps the overprint inside.
    #[test]
    fn the_stand_in_paint_tells_when_its_art_isolates_its_overprint() {
        let art = |isolate: bool| {
            let mut n = Node::clone(&sq(0.0, 0.0, 10.0));
            n.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
            n.appearance.fill_mut().unwrap().overprint = true;
            Node { isolate, ..n }
        };
        let grouped = |n: Node, isolate: bool| Node { isolate, ..Node::group(NodeId(2), vec![Arc::new(n)]) };
        for (case, n, isolated) in [
            ("a plain object", art(false), false),
            ("an isolated object", art(true), true),
            ("an object in a plain group", grouped(art(false), false), false),
            ("an object in an isolated group", grouped(art(false), true), true),
            ("an isolated object in a plain group", grouped(art(true), false), true),
        ] {
            let found = PatternDef::new("p", vec![Arc::new(n)]).stand_in_paint(false, &|_| false).unwrap();
            assert_eq!((found.overprint, found.isolated), (true, isolated), "{case}");
        }
    }

    /// A definition whose art becomes an image keeps its stand-in paint, blended, overprinting and as
    /// opaque as its art drew it. Art that paints nothing still paints nothing, and art without a color to
    /// look up still gives none.
    #[test]
    fn a_pattern_whose_art_becomes_an_image_keeps_its_stand_in_paint() {
        use vectorcraft_color::{Freeform, FreeformPoint, Gradient, GradientPaint, GradientStop};
        let im = crate::ImageObject {
            key: "effect".into(),
            width: 1,
            height: 1,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let image = Arc::new(Node::new(NodeId(3), NodeKind::Image(Box::new(im))));
        let art = |paint: Paint, blend: BlendMode| {
            let mut n = Node::clone(&sq(0.0, 0.0, 10.0));
            n.appearance = Appearance::basic(paint, Paint::None, 0.0).into();
            let fill = n.appearance.fill_mut().unwrap();
            (fill.blend, fill.opacity, fill.overprint) = (BlendMode::Darken, 0.5, true);
            Node { blend, opacity: 0.5, ..n }
        };
        let isolated = |n: Node, blend: BlendMode| Node { isolate: true, blend, ..Node::group(NodeId(2), vec![Arc::new(n)]) };
        let ink = Paint::Solid { color: Color::BLACK, swatch: Some("Ink".into()), tint: 0.5 };
        let mix = GradientStop { opacity: 0.5, swatch: Some("Ink".into()), plates: Some([0.5; 4]), ..GradientStop::new(0.0, Color::BLACK) };
        let stops = vec![GradientStop { opacity: 0.0, ..mix.clone() }, mix, GradientStop::new(1.0, Color::WHITE)];
        let radial = GradientPaint::new(Gradient::new(GradientKind::Radial, stops.clone()));
        let points = [0.0, 0.5].map(|opacity| FreeformPoint { opacity, ..FreeformPoint::new(Point::new(5.0, 5.0), Color::BLACK) }).to_vec();
        let mut freeform = GradientPaint::new(Gradient::new(GradientKind::Freeform, stops));
        freeform.freeform = Some(Freeform { points, ..Default::default() });
        let gradient = |g: GradientPaint| Paint::Gradient(Box::new(g));
        for (case, n) in [
            ("a plain object", art(ink.clone(), BlendMode::Normal)),
            ("a gradient whose first visible stop mixes inks", art(gradient(radial), BlendMode::Normal)),
            ("a freeform gradient", art(gradient(freeform), BlendMode::Normal)),
            ("an object with a mode of its own", art(ink.clone(), BlendMode::Multiply)),
            ("an isolated group", isolated(art(ink.clone(), BlendMode::Multiply), BlendMode::Normal)),
            ("an isolated group with a mode of its own", isolated(art(ink, BlendMode::Normal), BlendMode::Screen)),
            ("art without a paint", art(Paint::None, BlendMode::Normal)),
        ] {
            let mut def = PatternDef::new("p", vec![Arc::new(n)]);
            let found = def.stand_in_paint(false, &|_| false);
            assert!(found.is_some(), "{case}");
            def.stand_in_art = def.art_to_stand_in(&|_| false);
            def.art = vec![image.clone()];
            assert_eq!(def.stand_in_paint(false, &|_| false), found, "{case}");
            assert_eq!(def.art_to_stand_in(&|_| false), def.stand_in_art, "{case}: images made of the image");
        }
        assert_eq!(PatternDef::new("p", vec![image]).art_to_stand_in(&|_| false), None);
    }

    /// A gradient's stand-in paint is its first visible stop, with the stop's swatch unless the stop
    /// mixes that ink with process inks.
    #[test]
    fn the_stand_in_paint_of_a_gradient_is_its_first_visible_stop() {
        use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
        let clear = GradientStop { opacity: 0.0, ..GradientStop::new(0.0, Color::BLACK) };
        let gold = GradientStop { swatch: Some("Gold".into()), tint: 0.2, ..GradientStop::new(0.5, Color::WHITE) };
        let mixed = GradientStop { plates: Some([1.0, 0.0, 0.0, 0.0]), ..gold.clone() };
        let stand_in = |stops: Vec<GradientStop>| {
            let ramp = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
            let art = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(ramp, Paint::None, 0.0));
            PatternDef::new("p", vec![Arc::new(art)]).stand_in_paint(false, &|_| false).map(|found| found.paint)
        };
        let last = GradientStop::new(1.0, Color::BLACK);
        let linked = Paint::Solid { color: Color::WHITE, swatch: Some("Gold".into()), tint: 0.2 };
        assert_eq!(stand_in(vec![clear.clone(), gold, last.clone()]), Some(linked));
        assert_eq!(stand_in(vec![clear.clone(), mixed, last]), Some(Paint::solid(Color::WHITE)));
        let faded = GradientStop { offset: 1.0, ..clear.clone() };
        assert_eq!(stand_in(vec![clear, faded]), Some(Paint::None));
    }

    /// A freeform gradient is drawn from its points, so its stand-in paint is the first visible one,
    /// not a stop. One without points of its own takes the colors of its stops.
    #[test]
    fn the_stand_in_paint_of_a_freeform_gradient_is_its_first_visible_point() {
        use vectorcraft_color::{Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint, GradientStop};
        let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
        let stand_in = |points: Vec<FreeformPoint>| {
            let stops = vec![GradientStop::new(0.0, Color::WHITE), GradientStop::new(1.0, Color::BLACK)];
            let mut g = GradientPaint::new(Gradient::new(GradientKind::Freeform, stops));
            g.freeform = Some(Freeform { points, ..Freeform::default() });
            let look = Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0);
            let art = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
            PatternDef::new("p", vec![Arc::new(art)]).stand_in_paint(false, &|_| false)
        };
        let clear = FreeformPoint { opacity: 0.0, ..FreeformPoint::new(Point::new(2.0, 5.0), blue) };
        let shown = FreeformPoint { opacity: 0.5, ..FreeformPoint::new(Point::new(8.0, 5.0), red) };
        assert_eq!(stand_in(vec![clear, shown]), Some(StandIn { opacity: 0.5, ..StandIn::plain(Paint::solid(red)) }));
        assert_eq!(stand_in(vec![clear]), Some(StandIn::plain(Paint::None)));
        assert_eq!(stand_in(vec![]), Some(StandIn::plain(Paint::solid(Color::WHITE))));
    }

    /// Guides, paths without anchors and art that a clip hides give no paint, and art with an opacity
    /// mask gives none to use.
    #[test]
    fn the_stand_in_paint_skips_art_that_does_not_show() {
        let (red, blue) = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
        let square = |x: f64, fill: &Paint| {
            let shape = shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
            Node::path(NodeId(1), shape, Appearance::basic(fill.clone(), Paint::None, 0.0))
        };
        let clip_group =
            |members: Vec<Node>| Node::new(NodeId(2), NodeKind::Group { children: members.into_iter().map(Arc::new).collect(), clip: true });
        let stand_in =
            |art: Vec<Node>| PatternDef::new("p", art.into_iter().map(Arc::new).collect()).stand_in_paint(false, &|_| false).map(|found| found.paint);
        let blank = Some(Paint::None);
        let mut path_guide = square(0.0, &red);
        let NodeKind::Path { guide, .. } = &mut path_guide.kind else { panic!("a path") };
        *guide = true;
        let ruler_guide = Node::new(NodeId(3), NodeKind::RulerGuide { vertical: true, pos: 5.0, angle: 0.0, artboard: None });
        for guide in [&path_guide, &ruler_guide] {
            assert_eq!(stand_in(vec![guide.clone()]), blank, "guides are not art");
        }
        let empty = Node { kind: Node::path(NodeId(4), craft_geom::PathData::default(), Appearance::default()).kind, ..square(0.0, &red) };
        assert_eq!(stand_in(vec![empty.clone()]), blank, "no anchors");
        assert_eq!(stand_in(vec![empty.clone(), square(0.0, &blue)]), Some(blue.clone()));
        let empty_group = Node { appearance: square(0.0, &red).appearance, ..Node::group(NodeId(5), vec![]) };
        assert_eq!(stand_in(vec![empty_group]), blank, "a group paints the shapes in it");

        let frame = square(0.0, &Paint::None);
        assert_eq!(stand_in(vec![clip_group(vec![frame.clone(), square(5.0, &red)])]), Some(red.clone()));
        assert_eq!(stand_in(vec![clip_group(vec![frame.clone(), square(50.0, &red)])]), blank, "outside the clip");
        assert_eq!(stand_in(vec![clip_group(vec![frame.clone(), square(50.0, &red), square(5.0, &blue)])]), Some(blue.clone()));
        assert_eq!(stand_in(vec![clip_group(vec![ruler_guide, square(0.0, &red)])]), blank, "nothing to clip by");
        // The group inside is clipped by both paths, which do not meet.
        let inner = clip_group(vec![square(20.0, &Paint::None), square(20.0, &red)]);
        assert_eq!(stand_in(vec![clip_group(vec![frame, inner])]), blank, "outside the outer clip");
        assert_eq!(stand_in(vec![clip_group(vec![square(0.0, &blue), square(5.0, &red)])]), Some(blue.clone()), "the fill of the clipping path");

        let mut masked = square(0.0, &red);
        masked.extras_mut().mask = Some(Box::new(crate::OpacityMask::new(square(0.0, &blue), true)));
        assert_eq!(stand_in(vec![masked.clone()]), None, "the mask decides what shows");
        masked.extras_mut().mask.as_mut().unwrap().disabled = true;
        assert_eq!(stand_in(vec![masked]), Some(red));
    }

    /// A clipping path that covers no area hides its fill and the art in its group, and its stroke
    /// still shows.
    #[test]
    fn the_stand_in_paint_skips_the_art_of_a_clip_without_an_area() {
        let (red, blue, gold) =
            (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::solid(Color::rgb(1.0, 0.8, 0.0)));
        let shape = |svg: &str| craft_geom::PathData::from_bezpath(&BezPath::from_svg(svg).unwrap());
        let path = |svg: &str, fill: &Paint, stroke: &Paint| Node::path(NodeId(1), shape(svg), Appearance::basic(fill.clone(), stroke.clone(), 1.0));
        let square = "M0 0H10V10H0Z";
        let empty = Node::new(NodeId(3), NodeKind::Compound { children: vec![], rule: FillRule::NonZero });
        let line = path("M0 0L10 10", &blue, &Paint::None);
        let stroked = path("M0 0L10 10Z", &blue, &gold);
        let whole = path(square, &Paint::None, &gold);
        for (name, frame, want) in [
            ("an empty compound path", empty, &Paint::None),
            ("a line", line, &Paint::None),
            ("a line with a stroke", stroked, &gold),
            ("a square", whole, &red),
        ] {
            let children = vec![Arc::new(frame), Arc::new(path(square, &red, &Paint::None))];
            let group = Node::new(NodeId(2), NodeKind::Group { children, clip: true });
            let found = PatternDef::new("p", vec![Arc::new(group)]).stand_in_paint(false, &|_| false).unwrap();
            assert_eq!(&found.paint, want, "clipped by {name}");
        }
    }

    /// A fill of straight lines paints nothing until an effect gives it an area. A stroke does, that of
    /// a single point included.
    #[test]
    fn the_stand_in_paint_skips_the_fill_of_a_line() {
        let (red, blue) = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
        let shape = |svg: &str| craft_geom::PathData::from_bezpath(&BezPath::from_svg(svg).unwrap());
        let path = |svg: &str, fill: &Paint, stroke: &Paint| Node::path(NodeId(1), shape(svg), Appearance::basic(fill.clone(), stroke.clone(), 1.0));
        let stand_in = |first: Node| {
            let art = vec![Arc::new(first), Arc::new(path("M0 0H10V10H0Z", &red, &Paint::None))];
            PatternDef::new("p", art).stand_in_paint(false, &|_| false).unwrap().paint
        };
        let blue_fill = |svg: &str| path(svg, &blue, &Paint::None);
        for flat in ["M0 5L10 5", "M0.1 0.2L3.3 6.6L10.1 20.2Z", "M0 0C1 1 2 2 9 9", "M0 0L10 0M0 5L10 5"] {
            assert_eq!(stand_in(blue_fill(flat)), red, "the fill of {flat}");
        }
        for filled in ["M0 0L10 0L0 1Z", "M0 0H2000000000V0.001H0Z", "M0 0C5 5 10 5 15 0", "M0 0L10 0M0 0L10 0L0 1Z"] {
            assert_eq!(stand_in(blue_fill(filled)), blue, "the fill of {filled}");
        }
        assert_eq!(stand_in(path("M0 5L10 5", &Paint::None, &blue)), blue, "a stroke");
        // Contours that cancel out under the even-odd rule leave nothing to fill or to clip to, in one
        // path or in the members of a compound path.
        let twice = "M0 0H10V10H0ZM0 0H10V10H0Z";
        for (rule, want) in [(FillRule::EvenOdd, &red), (FillRule::NonZero, &blue)] {
            let mut whole = blue_fill(twice);
            let NodeKind::Path { rule: own, .. } = &mut whole.kind else { panic!("a path") };
            *own = rule;
            let square = || Arc::new(blue_fill("M0 0H10V10H0Z"));
            let compound = Node {
                appearance: whole.appearance.clone(),
                ..Node::new(NodeId(2), NodeKind::Compound { children: vec![square(), square()], rule })
            };
            for (name, filled) in [("a path", whole), ("a compound path", compound)] {
                assert_eq!(&stand_in(filled.clone()), want, "the fill of {name} with the rule {rule:?}");
                let mut frame = filled;
                frame.appearance = Appearance::default().into();
                let group = Node::new(NodeId(3), NodeKind::Group { children: vec![Arc::new(frame), square()], clip: true });
                assert_eq!(&stand_in(group), want, "clipped by {name} with the rule {rule:?}");
            }
        }
        // A stroke draws a dot at a point only with a cap that reaches past it.
        for (cap, want) in [(LineCap::Butt, &red), (LineCap::Round, &blue), (LineCap::Square, &blue)] {
            let mut dot = path("M5 5L5 5M8 5L8 5", &Paint::None, &blue);
            dot.appearance.stroke_mut().unwrap().cap = cap;
            // So does one whose brush the document doesn't have, which is drawn plain.
            let mut unbrushed = dot.clone();
            unbrushed.appearance.stroke_mut().unwrap().brush = Some("Missing".into());
            for dot in [dot, unbrushed] {
                assert_eq!(&stand_in(dot), want, "the stroke of points with the cap {cap:?}");
            }
        }
        // Dashes that draw nothing on the line give no color: dots with a butt cap, or a line that ends
        // in the first gap.
        for (dashes, offset, cap, want) in [
            (vec![0.0, 4.0], 0.0, LineCap::Butt, &red),
            (vec![0.0, 4.0], 0.0, LineCap::Round, &blue),
            (vec![0.0, 4.0], 0.0, LineCap::Square, &blue),
            (vec![0.0, 0.0], 0.0, LineCap::Butt, &blue),
            (vec![0.0, 4.0, 2.0], 0.0, LineCap::Butt, &blue),
            (vec![5.0, 100.0], 20.0, LineCap::Butt, &red),
            (vec![5.0, 100.0], 20.0, LineCap::Round, &red),
            (vec![5.0, 100.0], 0.0, LineCap::Butt, &blue),
        ] {
            let mut line = path("M0 5L10 5", &Paint::None, &blue);
            let stroke = line.appearance.stroke_mut().unwrap();
            (stroke.cap, stroke.dash) = (cap, Some(crate::Dash { pattern: dashes.clone(), offset, align_corners: false }));
            assert_eq!(&stand_in(line), want, "dashes {dashes:?} from {offset} with the cap {cap:?}");
        }
        // A point has no length for a dash to cover. Only a dot of the pattern draws there, and a pattern
        // that can't be drawn leaves the solid stroke's own dot.
        for (dashes, offset, want) in
            [(vec![5.0, 100.0], 20.0, &red), (vec![5.0, 100.0], 0.0, &red), (vec![0.0, 4.0], 0.0, &blue), (vec![0.0, 0.0], 0.0, &blue)]
        {
            let mut dot = path("M5 5L5 5", &Paint::None, &blue);
            let stroke = dot.appearance.stroke_mut().unwrap();
            (stroke.cap, stroke.dash) = (LineCap::Round, Some(crate::Dash { pattern: dashes.clone(), offset, align_corners: false }));
            assert_eq!(&stand_in(dot), want, "dashes {dashes:?} from {offset} at a point");
        }
        // The stroke of a clip group runs along its clipping path, which needs a length for a butt cap.
        for (frame, cap, want) in [("M5 5L5 5", LineCap::Butt, &red), ("M5 5L5 5", LineCap::Round, &blue), ("M0 5L10 5", LineCap::Butt, &blue)] {
            let children = vec![Arc::new(path(frame, &Paint::None, &Paint::None)), Arc::new(path("M0 0H10V10H0Z", &blue, &Paint::None))];
            let mut group = Node::new(NodeId(2), NodeKind::Group { children, clip: true });
            group.appearance = Appearance::basic(Paint::None, blue.clone(), 1.0).into();
            group.appearance.stroke_mut().unwrap().cap = cap;
            assert_eq!(&stand_in(group), want, "the stroke of a group clipped by {frame} with the cap {cap:?}");
        }
        // A template layer is not drawn.
        let mut layer = Node::layer(NodeId(6), "Template", crate::LayerColor::Preset(0));
        *layer.children_mut().unwrap() = vec![Arc::new(blue_fill("M0 0H10V10H0Z"))];
        assert_eq!(stand_in(layer.clone()), blue, "a layer");
        let NodeKind::Layer { template, .. } = &mut layer.kind else { panic!("a layer") };
        *template = true;
        assert_eq!(stand_in(layer), red, "a template layer");

        let line = || Arc::new(blue_fill("M0 5L10 5"));
        let compound = Node {
            appearance: line().appearance.clone(),
            ..Node::new(NodeId(2), NodeKind::Compound { children: vec![line(), line()], rule: FillRule::NonZero })
        };
        assert_eq!(stand_in(compound), red, "a compound path of lines");
        let own = Node { appearance: line().appearance.clone(), ..Node::group(NodeId(3), vec![line()]) };
        assert_eq!(stand_in(own), red, "the fill of a group of lines");
        // A group fills the shapes it shows.
        let square = |visible: bool| Arc::new(Node { visible, ..path("M0 0H10V10H0Z", &Paint::None, &Paint::None) });
        for (members, want, name) in [
            (vec![square(false)], &red, "a hidden square"),
            (vec![square(false), line()], &red, "a hidden square and a line"),
            (vec![Arc::new(Node::group(NodeId(4), vec![square(false)]))], &red, "a group of a hidden square"),
            (vec![square(false), square(true)], &blue, "a hidden square and one that shows"),
        ] {
            let filled = Node { appearance: line().appearance.clone(), ..Node::group(NodeId(3), members) };
            assert_eq!(&stand_in(filled), want, "the fill of a group of {name}");
        }
        // Symbols and images give it a shape in a compound shape or under an effect.
        let symbol = Arc::new(Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::IDENTITY }));
        // Beside a line in a plain group they add nothing for its fill to paint.
        let unpainted = Arc::new(path("M0 0L10 0", &Paint::None, &Paint::None));
        let beside = Node { appearance: line().appearance.clone(), ..Node::group(NodeId(3), vec![unpainted, symbol.clone()]) };
        assert_eq!(stand_in(beside), red, "the fill of a group of a line and a symbol");
        let inner = Arc::new(Node::group(NodeId(4), vec![symbol]));
        let mut outer = Node { appearance: line().appearance.clone(), ..Node::group(NodeId(3), vec![inner]) };
        assert_eq!(stand_in(outer.clone()), red, "the fill of a group of a symbol");
        outer.appearance.effects.push(crate::Effect { id: "pathfinder.add".into(), params: Default::default(), visible: true });
        assert_eq!(stand_in(outer.clone()), blue, "the fill of a group of a symbol under an effect");
        outer.appearance.effects.clear();
        outer.extras_mut().compound_shape = true;
        assert_eq!(stand_in(outer), blue, "the fill of a compound shape of a symbol");

        // Effects can give a line an area: those of the fill, of the line or of a group around it.
        let effect = crate::Effect { id: "convertToShape.rectangle".into(), params: Default::default(), visible: true };
        let mut shaped = blue_fill("M0 5L10 5");
        shaped.appearance.fill_mut().unwrap().effects.push(effect.clone());
        assert_eq!(stand_in(shaped.clone()), blue, "an effect of the fill");
        shaped.appearance.fill_mut().unwrap().effects[0].visible = false;
        assert_eq!(stand_in(shaped), red, "an effect of the fill that is off");
        let mut shaped = blue_fill("M0 5L10 5");
        shaped.appearance.effects.push(effect.clone());
        assert_eq!(stand_in(shaped.clone()), blue, "an effect of the line");
        shaped.appearance.effects[0].visible = false;
        assert_eq!(stand_in(shaped), red, "an effect of the line that is off");
        let mut group = Node::group(NodeId(3), vec![line()]);
        group.appearance.effects.push(effect);
        assert_eq!(stand_in(group), blue, "an effect of its group");
    }

    /// Art whose clipping opacity mask is black all over does not show. Any other mask can show some of
    /// it.
    #[test]
    fn the_stand_in_paint_skips_art_that_its_mask_hides() {
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let square = |fill: Paint| {
            let shape = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
            Node::path(NodeId(1), shape, Appearance::basic(fill, Paint::None, 0.0))
        };
        let stand_in = |mask: Node, change: &dyn Fn(&mut crate::OpacityMask)| {
            let mut mask = crate::OpacityMask::new(mask, true);
            change(&mut mask);
            let mut art = square(red.clone());
            art.extras_mut().mask = Some(Box::new(mask));
            PatternDef::new("p", vec![Arc::new(art)]).stand_in_paint(false, &|_| false).map(|found| found.paint)
        };
        let black = || square(Paint::solid(Color::rgb(0.0, 0.0, 0.0)));
        assert_eq!(stand_in(black(), &|_| ()), Some(Paint::None));
        assert_eq!(stand_in(Node::group(NodeId(2), vec![Arc::new(black())]), &|_| ()), Some(Paint::None), "a group of black art");
        assert_eq!(stand_in(square(Paint::solid(Color::rgb(0.1, 0.1, 0.1))), &|_| ()), None, "a gray mask");
        assert_eq!(stand_in(black(), &|m| m.invert = true), None, "an inverted mask");
        assert_eq!(stand_in(black(), &|m| m.clip = false), None, "a mask that does not clip");
        assert_eq!(stand_in(black(), &|m| m.disabled = true), Some(red.clone()), "a disabled mask");
        let mut blurred = black();
        blurred.appearance.effects.push(crate::Effect { id: "blur.gaussian".into(), params: Default::default(), visible: true });
        assert_eq!(stand_in(blurred, &|_| ()), None, "a mask with an effect");
    }

    /// Art outside the box of a clip counts where the box, or that of the art, is not all that is
    /// drawn: an effect moves the clipping path, or live art is measured only roughly.
    #[test]
    fn the_stand_in_paint_keeps_art_whose_place_in_a_clip_is_not_known() {
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let square = |x: f64, fill: &Paint| {
            let shape = shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
            Node::path(NodeId(1), shape, Appearance::basic(fill.clone(), Paint::None, 0.0))
        };
        let stand_in = |frame: &Node, inside: Node| {
            let clip = Node::new(NodeId(2), NodeKind::Group { children: vec![Arc::new(frame.clone()), Arc::new(inside)], clip: true });
            PatternDef::new("p", vec![Arc::new(clip)]).stand_in_paint(false, &|_| false).map(|found| found.paint)
        };
        let frame = square(0.0, &Paint::None);
        assert_eq!(stand_in(&frame, square(50.0, &red)), Some(Paint::None), "outside the clip");
        let mut moved = frame.clone();
        let shift = crate::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 50.0}), visible: true };
        moved.appearance.effects.push(shift);
        assert_eq!(stand_in(&moved, square(50.0, &red)), Some(red.clone()), "the effect moves the clip over the square");
        let symbol = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::translate((50.0, 0.0)) });
        let live = Node::new(NodeId(4), NodeKind::Intertwine { children: vec![Arc::new(symbol)] });
        assert_eq!(stand_in(&frame, live), None, "the size of the symbol is not known");
    }

    /// A compound shape is painted with its own fills and strokes, not with those of the shapes in it.
    #[test]
    fn the_stand_in_paint_of_a_compound_shape_is_its_own() {
        let (red, blue) = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
        let look = |fill: &Paint| Appearance::basic(fill.clone(), Paint::None, 0.0);
        let member = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look(&red));
        let mut shape = Node::group(NodeId(2), vec![Arc::new(member)]);
        shape.extras_mut().compound_shape = true;
        for (own, want) in [(&blue, &blue), (&Paint::None, &Paint::None)] {
            shape.appearance = look(own).into();
            let found = PatternDef::new("p", vec![Arc::new(shape.clone())]).stand_in_paint(false, &|_| false).unwrap();
            assert_eq!(&found.paint, want);
        }
    }

    /// A clip group is searched inside its clipping path wherever that lies: art outside the clipping
    /// path gives no color, and the clipping path is not taken for art.
    #[test]
    fn the_stand_in_paint_of_a_clip_group_is_inside_its_clipping_path_wherever_it_lies() {
        let (red, blue) = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
        let filled = |id: u64, at: f64, fill: &Paint| {
            let r = Rect::new(at, at, at + 10.0, at + 10.0);
            Node::path(NodeId(id), shapes::rectangle(r), Appearance::basic(fill.clone(), Paint::None, 0.0))
        };
        let (outside, inside) = (filled(1, 50.0, &red), filled(2, 0.0, &blue));
        let mut mask = filled(3, 0.0, &Paint::None);
        mask.set_clipping_path(true);
        for order in [[&mask, &outside, &inside], [&outside, &mask, &inside], [&outside, &inside, &mask]] {
            let children = order.map(|n| Arc::new(n.clone())).to_vec();
            let group = Node::new(NodeId(4), NodeKind::Group { children, clip: true });
            let found = PatternDef::new("p", vec![Arc::new(group)]).stand_in_paint(false, &|_| false).unwrap();
            assert_eq!(found.paint, blue, "{:?}", order.map(|n| n.id));
        }
    }

    /// The fills and strokes of a group are found where they are painted: below or above its contents.
    #[test]
    fn the_stand_in_paint_follows_the_order_in_a_group() {
        let (red, blue) = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
        let mut inside = Node::clone(&sq(0.0, 0.0, 10.0));
        inside.appearance = Appearance::basic(blue.clone(), Paint::None, 0.0).into();
        for (contents_at, want) in [(1, &red), (0, &blue)] {
            let mut group = Node::group(NodeId(2), vec![Arc::new(inside.clone())]);
            group.appearance = Appearance { items: Appearance::basic(red.clone(), Paint::None, 0.0).items, ..Appearance::default() }.into();
            group.appearance.items.truncate(1);
            group.appearance.set_contents_at(contents_at);
            let found = PatternDef::new("p", vec![Arc::new(group)]).stand_in_paint(false, &|_| false).unwrap();
            assert_eq!(&found.paint, want, "the contents above {contents_at} rows");
        }
    }

    /// A large tile at a very small scale is placed like any other; a flat placement and one of
    /// numbers too large to undo place nothing.
    #[test]
    fn a_placement_at_a_very_small_scale_has_its_offsets() {
        let def = PatternDef::new("p", vec![sq(0.0, 0.0, 1e8)]);
        let page = Rect::new(0.0, 0.0, 80.0, 80.0);
        let small = Affine::scale(4e-7);
        assert!(small.determinant() < 1e-12);
        let offsets = def.offsets_placed(small, page);
        assert!(offsets.contains(&Vec2::ZERO) && offsets.len() < 30, "{offsets:?}");
        assert!(!def.exceeds_tile_limit(small, page));
        for xf in [Affine::new([1.0, 1.0, 1.0, 1.0, 0.0, 0.0]), Affine::scale(0.0), Affine::scale(1e200)] {
            assert!(def.offsets_placed(xf, page).is_empty(), "{xf:?}");
        }
    }

    #[test]
    fn instances_follow_paint_xf() {
        let def = PatternDef::new("p", vec![sq(100.0, 100.0, 10.0)]);
        let n = def.instances_in(Affine::translate((3.0, 0.0)), Rect::new(0.0, 0.0, 20.0, 10.0));
        let xs: Vec<f64> = n.iter().filter_map(|n| n.geometric_bounds()).map(|b| b.x0).collect();
        assert!(xs.contains(&3.0) && xs.contains(&-7.0) && xs.contains(&13.0), "{xs:?}");
        assert!(!n.is_empty() && n.iter().all(|n| n.id == NodeId(0)));
    }

    /// The canvas draws a tile's art under the tile's placement, the patterns painting that art
    /// included, wherever in pattern space the tile starts.
    #[test]
    fn instances_move_the_patterns_in_the_tile_with_its_art() {
        let mut art = (*sq(33.0, 0.0, 20.0)).clone();
        art.appearance.set_fill(pattern_paint("inner"));
        let def = PatternDef::new("p", vec![Arc::new(art)]);
        let paint_xf = Affine::translate((100.0, 50.0)) * Affine::rotate(0.5) * Affine::scale(2.0);
        let region = paint_xf.transform_rect_bbox(Rect::new(0.0, 0.0, 20.0, 20.0));
        let placed = def.instances_in(paint_xf, region);
        assert!(placed.len() > 1, "{}", placed.len());
        let close = |a: Affine, b: Affine| a.as_coeffs().iter().zip(b.as_coeffs()).all(|(a, b)| (a - b).abs() < 1e-9);
        // The square's corner is at the start of the tile.
        for n in &placed {
            let Paint::Pattern { xf, .. } = n.appearance.fill_paint() else { panic!("a pattern fill") };
            let corner = n.path_data().unwrap().subpaths[0].anchors[0].p;
            assert!((xf * Point::new(33.0, 0.0)).distance(corner) < 1e-9, "{xf:?} does not place the corner at {corner:?}");
        }
        let first = paint_xf * Affine::translate((-33.0, 0.0));
        let at_origin = |n: &Node| matches!(n.appearance.fill_paint(), Paint::Pattern { xf, .. } if close(xf, first));
        assert!(placed.iter().any(at_origin), "the instance at the pattern's origin");
    }

    #[test]
    fn pattern_detection_follows_only_linked_masks_at_every_level() {
        let mut paint = (*sq(0.0, 0.0, 5.0)).clone();
        paint.appearance.set_fill(pattern_paint("tiles"));
        let mut inner = (*sq(0.0, 0.0, 10.0)).clone();
        inner.extras_mut().mask = Some(Box::new(crate::node::OpacityMask::new(paint, true)));
        let mut root = (*sq(0.0, 0.0, 20.0)).clone();
        root.extras_mut().mask = Some(Box::new(crate::node::OpacityMask::new(inner.clone(), true)));
        assert!(uses_pattern_with_linked_masks(&root));
        root.extras_mut().mask.as_mut().unwrap().linked = false;
        assert!(!uses_pattern_with_linked_masks(&root));
        inner.extras_mut().mask.as_mut().unwrap().linked = false;
        root.extras_mut().mask = Some(Box::new(crate::node::OpacityMask::new(inner, true)));
        assert!(!uses_pattern_with_linked_masks(&root));
    }

    #[test]
    fn instances_carry_unlinked_masks_with_them() {
        let mut art = (*sq(100.0, 100.0, 10.0)).clone();
        let mut mask = crate::node::OpacityMask::new((*sq(100.0, 100.0, 5.0)).clone(), true);
        mask.linked = false;
        art.extras_mut().mask = Some(Box::new(mask));
        let def = PatternDef::new("p", vec![Arc::new(art)]);
        for n in def.instances_in(Affine::translate((3.0, 0.0)), Rect::new(0.0, 0.0, 20.0, 10.0)) {
            let (b, m) = (n.geometric_bounds().unwrap(), n.extras().mask.as_ref().unwrap());
            assert_eq!(m.art.geometric_bounds().unwrap().origin(), b.origin(), "the mask moves with its art");
            assert!(!m.linked, "the mask stays unlinked");
        }
        // An unlinked mask inside a linked mask's art moves too.
        let mut inner = (*sq(100.0, 100.0, 5.0)).clone();
        let mut nested = crate::node::OpacityMask::new((*sq(100.0, 100.0, 2.0)).clone(), true);
        nested.linked = false;
        inner.extras_mut().mask = Some(Box::new(nested));
        let mut art = (*sq(100.0, 100.0, 10.0)).clone();
        art.extras_mut().mask = Some(Box::new(crate::node::OpacityMask::new(inner, true)));
        let def = PatternDef::new("p", vec![Arc::new(art)]);
        for n in def.instances_in(Affine::translate((3.0, 0.0)), Rect::new(0.0, 0.0, 20.0, 10.0)) {
            let outer = n.extras().mask.as_ref().unwrap();
            let nested = outer.art.extras().mask.as_ref().unwrap();
            assert_eq!(nested.art.geometric_bounds().unwrap().origin(), n.geometric_bounds().unwrap().origin());
        }
    }

    #[test]
    fn repeat_copies_carry_unlinked_masks_with_them() {
        let mut art = (*sq(-5.0, -105.0, 10.0)).clone();
        let mut mask = crate::node::OpacityMask::new((*sq(-2.5, -102.5, 5.0)).clone(), true);
        mask.linked = false;
        art.extras_mut().mask = Some(Box::new(mask));
        let r = RepeatSpec::radial(vec![Arc::new(art)], 4, Some(100.0));
        let copies = r.expand(None);
        assert_eq!(copies.len(), 4);
        for copy in &copies {
            for n in copy.children().into_iter().flatten() {
                let m = n.extras().mask.as_ref().unwrap();
                let (art, mask) = (n.geometric_bounds().unwrap(), m.art.geometric_bounds().unwrap());
                assert!((mask.center() - art.center()).hypot() < 1e-9, "the mask moves with its copy: {art:?} {mask:?}");
                assert!(!m.linked, "the mask stays unlinked");
            }
        }
    }

    /// A 10 pt square at (`x`, 0) with an unlinked mask of the same shape, whose art has one too;
    /// with `design`, a graph's copy of a design.
    fn masked_square(x: f64, design: bool) -> Node {
        let mut art = (*sq(x, 0.0, 10.0)).clone();
        for _ in 0..2 {
            let mut mask = crate::node::OpacityMask::new(art, true);
            mask.linked = false;
            art = (*sq(x, 0.0, 10.0)).clone();
            art.extras_mut().mask = Some(Box::new(mask));
        }
        art.extras_mut().graph_design_art = design;
        art
    }

    /// Where `n`, its mask's art and the art of the mask in that lie, from the left.
    fn mask_lefts(n: &Node) -> [f64; 3] {
        let mask = &n.extras().mask.as_ref().unwrap().art;
        let inner = &mask.extras().mask.as_ref().unwrap().art;
        [n, &**mask, &**inner].map(|n| n.geometric_bounds().unwrap().x0)
    }

    #[test]
    fn graphs_carry_the_unlinked_masks_of_their_design_copies() {
        let group = |children: Vec<Node>| {
            Node::new(crate::NodeId(0), NodeKind::Group { children: children.into_iter().map(Arc::new).collect(), clip: false })
        };
        let mut graph = group(vec![group(vec![masked_square(0.0, true)]), masked_square(20.0, false)]);
        let ungrouped = graph.clone();
        graph.extras_mut().graph = Some(Box::default());
        let lefts = |n: &Node| {
            let c = n.children().unwrap();
            [mask_lefts(&c[0].children().unwrap()[0]), mask_lefts(&c[1])]
        };
        let moved = |n: &Node, place: bool| {
            let mut n = n.clone();
            let by = Affine::translate((100.0, 0.0));
            if place {
                place_art(&mut n, by, false);
            } else {
                n.transform(by, false);
            }
            lefts(&n)
        };
        // The masks of the design's copy move with the graph, once; another object's stay.
        assert_eq!(moved(&graph, false), [[100.0; 3], [120.0, 20.0, 20.0]]);
        assert_eq!(moved(&graph, true), [[100.0; 3], [120.0; 3]]);
        // A graph in a design's copy, or in a group of a graph, moves its copies' masks once too.
        for flagged in [false, true] {
            let mut held = graph.clone();
            held.extras_mut().graph_design_art = flagged;
            let mut outer = group(vec![held]);
            outer.extras_mut().graph = Some(Box::default());
            outer.transform(Affine::translate((100.0, 0.0)), false);
            let plain = if flagged { [120.0; 3] } else { [120.0, 20.0, 20.0] };
            assert_eq!(lefts(&outer.children().unwrap()[0]), [[100.0; 3], plain], "flagged {flagged}");
        }
        // Out of a graph the copy's masks stay, as any unlinked mask does.
        assert_eq!(moved(&ungrouped, false), [[100.0, 0.0, 0.0], [120.0, 20.0, 20.0]]);
        assert_eq!(moved(&ungrouped, true), [[100.0; 3], [120.0; 3]]);
    }

    /// A pattern fill in the unlinked mask of a graph's design copy follows a transform of the graph's
    /// patterns, and counts as one that does; outside a graph it does neither.
    #[test]
    fn graphs_carry_the_patterns_in_the_unlinked_masks_of_their_design_copies() {
        for in_graph in [true, false] {
            let mut art = (*sq(0.0, 0.0, 10.0)).clone();
            art.appearance.set_fill(pattern_paint("tiles"));
            let mut mask = crate::node::OpacityMask::new(art, true);
            mask.linked = false;
            let mut copy = (*sq(0.0, 0.0, 10.0)).clone();
            copy.extras_mut().mask = Some(Box::new(mask));
            copy.extras_mut().graph_design_art = true;
            let mut n = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(copy)], clip: false });
            n.extras_mut().graph = in_graph.then(Box::default);
            assert_eq!(uses_pattern_with_linked_masks(&n), in_graph);
            let by = Affine::translate((100.0, 0.0));
            transform_patterns_only(&mut n, by);
            let fill = n.children().unwrap()[0].extras().mask.as_ref().unwrap().art.appearance.fill_paint();
            let want = if in_graph { by } else { Affine::IDENTITY };
            assert_eq!(fill, Paint::Pattern { pattern: "tiles".into(), xf: want }, "in a graph {in_graph}");
        }
    }

    #[test]
    fn preview_offsets_count() {
        let mut def = PatternDef::new("p", vec![sq(0.0, 0.0, 10.0)]);
        assert_eq!(def.preview_offsets().len(), 24);
        def.copies = 3;
        assert_eq!(def.preview_offsets().len(), 8);
    }

    #[test]
    fn radial_transforms() {
        let r = RepeatSpec::radial(vec![sq(-5.0, -105.0, 10.0)], 4, Some(100.0));
        let RepeatKind::Radial { center, .. } = r.kind else { panic!() };
        assert!((center - Point::new(0.0, -0.0)).hypot() < 1e-9, "{center:?}");
        let cs: Vec<Point> = r.transforms(None).iter().map(|m| *m * Point::new(0.0, -100.0)).collect();
        assert!((cs[0] - Point::new(0.0, -100.0)).hypot() < 1e-9);
        assert!((cs[1] - Point::new(100.0, 0.0)).hypot() < 1e-9, "{cs:?}");
        assert!((cs[2] - Point::new(0.0, 100.0)).hypot() < 1e-9);
        assert_eq!(r.expand(None).len(), 4);
    }

    #[test]
    fn radial_radius_is_authoritative() {
        let mut r = RepeatSpec::radial(vec![sq(-5.0, -105.0, 10.0)], 6, Some(100.0));
        if let RepeatKind::Radial { radius, .. } = &mut r.kind {
            *radius = 50.0;
        }
        let m = r.transforms(None)[0];
        assert!((m * Point::new(0.0, -100.0) - Point::new(0.0, -50.0)).hypot() < 1e-9);
    }

    #[test]
    fn grid_repeat_transforms() {
        let g = RepeatSpec::grid(vec![sq(0.0, 0.0, 10.0)], 5.0, 2.0);
        let t = g.transforms(None);
        assert_eq!(t.len(), 9);
        assert!((t[1] * Point::ZERO - Point::new(15.0, 0.0)).hypot() < 1e-9);
        assert!((t[3] * Point::ZERO - Point::new(0.0, 12.0)).hypot() < 1e-9);
        assert_eq!(g.bounds(None), Some(Rect::new(0.0, 0.0, 40.0, 34.0)));
    }

    #[test]
    fn grid_repeat_flip() {
        let mut g = RepeatSpec::grid(vec![sq(0.0, 0.0, 10.0)], 0.0, 0.0);
        if let RepeatKind::Grid { flip_cols, .. } = &mut g.kind {
            *flip_cols = true;
        }
        let t = g.transforms(None);
        // Column 1 is mirrored about the source centre, then moved one tile right.
        assert!((t[1] * Point::new(0.0, 0.0) - Point::new(20.0, 0.0)).hypot() < 1e-9);
    }

    #[test]
    fn mirror_transforms() {
        let m = RepeatSpec::mirror(vec![sq(0.0, 0.0, 10.0)], 90.0, 5.0);
        let t = m.transforms(None);
        assert_eq!(t.len(), 2);
        assert!((t[1] * Point::new(0.0, 3.0) - Point::new(30.0, 3.0)).hypot() < 1e-9);
        let b = m.bounds(None).unwrap();
        assert!((b.x1 - 30.0).abs() < 1e-9 && b.x0.abs() < 1e-9 && (b.y1 - 10.0).abs() < 1e-9, "{b:?}");
        // Horizontal axis.
        let h = reflect_about(Point::new(0.0, 10.0), 0.0);
        assert!((h * Point::new(4.0, 0.0) - Point::new(4.0, 20.0)).hypot() < 1e-9);
    }

    #[test]
    fn upright_and_diagonal_reflections_have_no_rounding() {
        // Across a vertical axis x changes sign; across the diagonal x and y change places.
        assert_eq!(reflect_about(Point::ZERO, 90.0).as_coeffs(), [-1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        assert_eq!(reflect_about(Point::ZERO, 45.0).as_coeffs(), [0.0, 1.0, 1.0, 0.0, 0.0, 0.0]);
        // Any other axis keeps its own points and swaps the two sides.
        let axis = reflect_about(Point::ZERO, 30.0);
        let along = Point::new(3f64.sqrt(), 1.0);
        assert!((axis * along - along).hypot() < 1e-9);
        assert!((axis * Point::new(-1.0, 3f64.sqrt()) - Point::new(1.0, -(3f64.sqrt()))).hypot() < 1e-9);
    }

    #[test]
    fn radial_copies_a_quarter_turn_apart_have_no_rounding() {
        let t = RepeatSpec::radial(vec![sq(-5.0, -105.0, 10.0)], 4, Some(100.0)).transforms(None);
        assert_eq!(t[1].as_coeffs()[..4], [0.0, 1.0, -1.0, 0.0]);
        assert_eq!(t[2].as_coeffs()[..4], [-1.0, 0.0, 0.0, -1.0]);
    }

    #[test]
    fn an_upright_mirror_axis_stays_upright() {
        // The move is so long that a point 1 pt away rounds to the same place.
        for (what, xf) in [("a stretch", Affine::scale_non_uniform(4.0, 0.25)), ("a long move", Affine::translate((0.0, 1e17)))] {
            let mut m = RepeatSpec::mirror(vec![sq(0.0, 0.0, 10.0)], 90.0, 5.0);
            m.transform(xf, false);
            let RepeatKind::Mirror { angle, .. } = m.kind else { panic!("a Mirror") };
            assert_eq!(angle, 90.0, "{what}");
        }
    }

    #[test]
    fn repeat_transform_moves_arrangement() {
        let mut r = RepeatSpec::radial(vec![sq(-5.0, -105.0, 10.0)], 4, Some(100.0));
        let before = r.bounds(None).unwrap();
        r.transform(Affine::translate((50.0, 0.0)), false);
        let after = r.bounds(None).unwrap();
        assert!((after.x0 - before.x0 - 50.0).abs() < 1e-9);
        let mut m = RepeatSpec::mirror(vec![sq(0.0, 0.0, 10.0)], 90.0, 5.0);
        m.transform(Affine::rotate(std::f64::consts::FRAC_PI_2), false);
        let RepeatKind::Mirror { angle, .. } = m.kind else { panic!() };
        assert!((angle.rem_euclid(180.0) - 0.0).abs() < 1e-9 || (angle.rem_euclid(180.0) - 180.0).abs() < 1e-9, "{angle}");
    }

    #[test]
    fn nested_repeats_share_one_instance_budget() {
        // Instances made in all, counted from the transforms without drawing any.
        fn made(r: &RepeatSpec) -> usize {
            let each: usize = r.source.iter().map(|s| if let NodeKind::Repeat(n) = &s.kind { made(n) } else { 1 }).sum();
            r.transforms(None).len().saturating_mul(each)
        }
        let grid = |source: Arc<Node>| {
            let mut g = RepeatSpec::grid(vec![source], 0.0, 0.0);
            if let RepeatKind::Grid { rows, cols, .. } = &mut g.kind {
                *rows = 500;
                *cols = 500;
            }
            g
        };
        let repeat = |r: RepeatSpec| Arc::new(Node::new(NodeId(2), NodeKind::Repeat(r)));
        // One grid keeps all its instances.
        let inner = grid(sq(0.0, 0.0, 1.0));
        assert_eq!(made(&inner), 250_000);
        // A 500 × 500 grid of it made 62.5 billion.
        let outer = grid(repeat(inner.clone()));
        assert!(made(&outer) <= 250_000, "{} instances", made(&outer));
        assert_eq!(outer.expand(None).len(), outer.transforms(None).len());
        assert!(made(&RepeatSpec::mirror(vec![repeat(inner)], 90.0, 5.0)) <= 250_000);
        // Small nests are left as they are.
        let small = RepeatSpec::mirror(vec![repeat(RepeatSpec::grid(vec![sq(0.0, 0.0, 10.0)], 1.0, 1.0))], 90.0, 5.0);
        assert_eq!(made(&small), 18);
    }

    #[test]
    fn repeats_in_opacity_masks_share_the_instance_budget() {
        let grid = |source: Arc<Node>| {
            let mut g = RepeatSpec::grid(vec![source], 0.0, 0.0);
            if let RepeatKind::Grid { rows, cols, .. } = &mut g.kind {
                *rows = 500;
                *cols = 500;
            }
            g
        };
        // A shape masked by a 500 × 500 grid draws the grid again for each copy.
        let inner = Node::new(NodeId(3), NodeKind::Repeat(grid(sq(0.0, 0.0, 1.0))));
        let mut masked = (*sq(0.0, 0.0, 1.0)).clone();
        masked.extras_mut().mask = Some(Box::new(crate::node::OpacityMask::new(inner, true)));
        let outer = grid(Arc::new(masked.clone()));
        assert_eq!(outer.transforms(None).len(), 1);
        // A disabled mask is not drawn, so it costs nothing.
        if let Some(m) = &mut masked.extras_mut().mask {
            m.disabled = true;
        }
        assert_eq!(grid(Arc::new(masked)).transforms(None).len(), 250_000);
    }

    #[test]
    fn a_large_source_keeps_fewer_copies() {
        let mut g = RepeatSpec::grid((0..1000).map(|i| sq(i as f64, 0.0, 1.0)).collect(), 0.0, 0.0);
        if let RepeatKind::Grid { rows, cols, .. } = &mut g.kind {
            *rows = 500;
            *cols = 500;
        }
        // Each copy is 1000 paths of 4 anchors: far fewer than 250 000 of them fit.
        let kept = g.transforms(None).len();
        assert!(kept.saturating_mul(5000) <= MAX_REPEAT_COPIES, "{kept} copies kept");
        assert!(kept > 1);
    }

    #[test]
    fn serde_roundtrip() {
        let mut def = PatternDef::new("Dots", vec![sq(0.0, 0.0, 10.0)]);
        def.tile_type = TileType::HexByRow;
        let s = serde_json::to_string(&def).unwrap();
        assert_eq!(serde_json::from_str::<PatternDef>(&s).unwrap(), def);
        let n = Node::new(NodeId(5), NodeKind::Repeat(RepeatSpec::grid(vec![sq(0.0, 0.0, 10.0)], 1.0, 2.0)));
        let s = serde_json::to_string(&n).unwrap();
        assert_eq!(serde_json::from_str::<Node>(&s).unwrap(), n);
        // Old pattern paints (no xf) still load.
        let p: Paint = serde_json::from_str(r#"{"type":"pattern","pattern":"Dots"}"#).unwrap();
        assert_eq!(p, pattern_paint("Dots"));
    }

    fn repeater(clipped: bool) -> RepeatSpec {
        let boundary = Arc::new(Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art()));
        let mut r = RepeatSpec::repeater(vec![sq(0.0, 0.0, 10.0)], boundary);
        if let RepeatKind::Repeater(g) = &mut r.kind {
            g.clipped = clipped;
        }
        r
    }

    /// The width of the widest copy a Repeater draws, and how many copies it draws.
    fn copy_width_and_count(repeat: &RepeatSpec) -> (f64, usize) {
        let copies = repeat.expand(None);
        let width = copies.iter().filter_map(Node::geometric_bounds).map(|b| b.width()).fold(0.0, f64::max);
        (width, copies.len())
    }

    #[test]
    fn resizing_a_grid_repeater_with_repeater_extent_changes_the_copy_count() {
        let extent = crate::node::Scaling { repeater_extent: RepeaterExtent::All, ..Default::default() };
        let (width, count) = copy_width_and_count(&repeater(false));
        assert!(count > 1 && width > 0.0);

        // Twice as wide: about twice as many copies, each the size it was.
        let mut wider = repeater(false);
        wider.transform(Affine::translate((5.0, 7.0)) * Affine::scale_non_uniform(2.0, 1.0), extent);
        let (wider_width, wider_count) = copy_width_and_count(&wider);
        assert!((wider_width - width).abs() < 1e-9, "{wider_width} vs {width}");
        assert!(wider_count > count + count / 2, "{wider_count} copies from {count}");
        let RepeatKind::Repeater(grid) = &wider.kind else { panic!("a Repeater") };
        let RepeatKind::Repeater(before) = &repeater(false).kind else { panic!("a Repeater") };
        assert_eq!((grid.extent_w, grid.space_x, grid.extent_h), (before.extent_w, before.space_x, before.extent_h));
        let boundary = wider.boundary().and_then(|b| b.geometric_bounds()).unwrap();
        assert!((boundary.width() - 200.0).abs() < 1e-9 && (boundary.x0 - 5.0).abs() < 1e-9, "{boundary:?}");
        // The repeated shape moves with the boundary's center and keeps its size.
        let shape = crate::live::nodes_bounds(wider.repeated()).unwrap();
        assert!((shape.width() - 10.0).abs() < 1e-9 && (shape.center().x - 60.0).abs() < 1e-9, "{shape:?}");

        // Off-axis terms left by rounding (a box turned a quarter turn) count as none.
        let mut rounded = repeater(false);
        rounded.transform(Affine::new([2.0, 1e-16, -1e-16, 1.0, 5.0, 7.0]), extent);
        assert_eq!(copy_width_and_count(&rounded), (wider_width, wider_count));

        let t = 30_f64.to_radians();
        let turned = Affine::rotate(t) * Affine::scale_non_uniform(2.0, 1.0) * Affine::rotate(-t);
        let mut kept = repeater(false);
        let mut scaled = kept.clone();
        kept.transform(turned, extent);
        scaled.transform(turned, crate::node::Scaling::default());
        let (kept_width, kept_count) = copy_width_and_count(&kept);
        let (scaled_width, _) = copy_width_and_count(&scaled);
        assert!((kept_width - width).abs() < 1e-9 && kept_count > count, "{kept_count} copies of {kept_width}");
        assert!(scaled_width > kept_width, "{scaled_width} vs {kept_width}");

        // Smaller: fewer copies, still the same size.
        let mut smaller = repeater(false);
        smaller.transform(Affine::scale(0.5), extent);
        let (smaller_width, smaller_count) = copy_width_and_count(&smaller);
        assert!((smaller_width - width).abs() < 1e-9 && smaller_count < count, "{smaller_count} copies of {smaller_width}");

        // Without it, the copies stretch and their count stays.
        let mut stretched = repeater(false);
        stretched.transform(Affine::scale_non_uniform(2.0, 1.0), crate::node::Scaling::default());
        let (stretched_width, stretched_count) = copy_width_and_count(&stretched);
        assert!((stretched_width - 2.0 * width).abs() < 1e-9 && stretched_count == count, "{stretched_count} copies of {stretched_width}");

        // A turn, a skew, a reflection or another geometry transforms the whole Repeater as before.
        for (a, geometry) in [
            (Affine::rotate(0.5), RepeaterGeometry::Grid),
            (Affine::skew(0.5, 0.0), RepeaterGeometry::Grid),
            (Affine::new([0.001, 0.001, 0.0, 1_000_000.0, 0.0, 0.0]), RepeaterGeometry::Grid),
            (Affine::scale_non_uniform(-2.0, 1.0), RepeaterGeometry::Grid),
            (Affine::scale_non_uniform(2.0, 1.0), RepeaterGeometry::Random),
        ] {
            let mut plain = repeater(false);
            let mut kept = repeater(false);
            for r in [&mut plain, &mut kept] {
                let RepeatKind::Repeater(grid) = &mut r.kind else { panic!("a Repeater") };
                grid.geometry = geometry;
            }
            plain.transform(a, crate::node::Scaling::default());
            kept.transform(a, extent);
            assert_eq!(kept, plain, "{a:?} {geometry:?}");
        }

        // So does a stretch of a Template Repeater.
        let area = crate::repeater_template::TemplateArea { name: "a".into(), bounds: Rect::new(0.0, 0.0, 10.0, 10.0) };
        let mut plain = repeater(false);
        let RepeatKind::Repeater(grid) = &mut plain.kind else { panic!("a Repeater") };
        grid.template = crate::repeater_template::RepeaterTemplate::new(vec![area]).map(Box::new);
        assert!(grid.template.is_some());
        let mut kept = plain.clone();
        plain.transform(Affine::scale_non_uniform(2.0, 1.0), crate::node::Scaling::default());
        kept.transform(Affine::scale_non_uniform(2.0, 1.0), extent);
        assert_eq!(kept, plain, "a Template Repeater");
    }

    /// A graph scales the Repeaters in its art and in the unlinked masks of its design copies whole,
    /// as it draws both again together. The same group outside a graph resizes its Repeater's boundary.
    #[test]
    fn transforming_a_graph_scales_the_repeaters_in_its_art_and_masks_whole() {
        let grid = |id| Node::new(NodeId(id), NodeKind::Repeat(repeater(false)));
        let mut copy = (*sq(0.0, 0.0, 10.0)).clone();
        copy.extras_mut().graph_design_art = true;
        let mut mask = crate::node::OpacityMask::new(grid(3), true);
        mask.linked = false;
        copy.extras_mut().mask = Some(Box::new(mask));
        let group = Node::new(NodeId(4), NodeKind::Group { children: vec![Arc::new(grid(5)), Arc::new(copy)], clip: false });
        let scaled = |n: &Node, repeater_extent| {
            let mut n = n.clone();
            n.transform(Affine::scale_non_uniform(2.0, 1.0), crate::node::Scaling { repeater_extent, ..Default::default() });
            n
        };
        let mut graph = group.clone();
        graph.extras_mut().graph = Some(Box::default());
        assert_eq!(scaled(&graph, RepeaterExtent::All), scaled(&graph, RepeaterExtent::Whole));
        assert_ne!(scaled(&group, RepeaterExtent::All), scaled(&group, RepeaterExtent::Whole));
    }

    /// `n`'s Repeater with `choice` as its own.
    fn choosing(mut repeat: RepeatSpec, choice: Option<bool>) -> RepeatSpec {
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
        grid.resize_changes_count = choice;
        repeat
    }

    /// Under [`RepeaterExtent::Own`] a Repeater follows its own choice, and one without a choice follows the fallback.
    /// The other two apply to every Repeater, whatever its choice.
    #[test]
    fn a_stretch_follows_each_repeaters_own_choice() {
        use RepeaterExtent::{All, Own, Whole};
        for (extent, choice, by_count) in [
            (Own(Some(false)), Some(true), true),
            (Own(Some(true)), Some(false), false),
            (Own(Some(true)), None, true),
            (Own(Some(false)), None, false),
            (Own(None), None, false),
            (Own(None), Some(true), true),
            (All, Some(false), true),
            (Whole, Some(true), false),
        ] {
            let a = Affine::scale_non_uniform(2.0, 1.0);
            let mut resized = choosing(repeater(false), choice);
            resized.transform(a, crate::node::Scaling { repeater_extent: extent, ..Default::default() });
            let mut expected = choosing(repeater(false), choice);
            let expected_extent = if by_count { All } else { Whole };
            expected.transform(a, crate::node::Scaling { repeater_extent: expected_extent, ..Default::default() });
            assert_eq!(resized, expected, "{extent:?} {choice:?}");
            assert_eq!(resized.resizes_by_count(extent), by_count, "{extent:?} {choice:?}");
        }
    }

    /// A stretch leaves `repeater_choice` with a Repeater that has no choice of its own. A move, a turn, another
    /// geometry and a Repeater in another Repeat's source leave it without one.
    #[test]
    fn a_stretch_leaves_its_choice_only_with_the_repeaters_it_resizes() {
        let own = |repeat: &RepeatSpec| {
            let RepeatKind::Repeater(grid) = &repeat.kind else { panic!("a Repeater") };
            grid.resize_changes_count
        };
        let wider = Affine::scale_non_uniform(2.0, 1.0);
        for choice in [false, true] {
            let extent = RepeaterExtent::Own(Some(choice));
            let scaling = crate::node::Scaling { repeater_extent: extent, repeater_choice: Some(choice), ..Default::default() };
            let after = |mut repeat: RepeatSpec, a| {
                repeat.transform(a, scaling);
                repeat
            };
            assert_eq!(own(&after(repeater(false), Affine::translate((5.0, 7.0)) * wider)), Some(choice));
            assert_eq!(own(&after(choosing(repeater(false), Some(!choice)), wider)), Some(!choice));
            assert_eq!(own(&after(repeater(false), Affine::translate((5.0, 7.0)))), None);
            assert_eq!(own(&after(repeater(false), Affine::rotate(0.5))), None);

            let mut random = repeater(false);
            let RepeatKind::Repeater(grid) = &mut random.kind else { panic!("a Repeater") };
            grid.geometry = RepeaterGeometry::Random;
            random.source[0] = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(repeater(false))));
            let random = after(random, wider);
            let NodeKind::Repeat(nested) = &random.source[0].kind else { panic!("a Repeat") };
            assert_eq!((own(&random), own(nested)), (None, None));
        }
    }

    /// A Repeater keeps its choice in its saved form. One saved without the option holds no choice, and saving it
    /// again adds none.
    #[test]
    fn a_repeaters_resize_choice_round_trips_and_older_ones_have_none() {
        for choice in [Some(true), Some(false), None] {
            let node = Node::new(NodeId(3), NodeKind::Repeat(choosing(repeater(false), choice)));
            let saved = serde_json::to_string(&node).unwrap();
            assert_eq!(saved.contains("resizeChangesCount"), choice.is_some(), "{choice:?}");
            assert_eq!(serde_json::from_str::<Node>(&saved).unwrap(), node, "{choice:?}");
        }
    }

    #[test]
    fn transforming_a_random_repeater_scales_its_nested_grid_whole() {
        let mut outer = repeater(false);
        let RepeatKind::Repeater(grid) = &mut outer.kind else { panic!("a Repeater") };
        grid.geometry = RepeaterGeometry::Random;
        outer.source[0] = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(repeater(false))));
        let mut scaled = outer.clone();
        let a = Affine::scale_non_uniform(2.0, 1.0);
        scaled.transform(a, crate::node::Scaling::default());
        outer.transform(a, crate::node::Scaling { repeater_extent: RepeaterExtent::All, ..Default::default() });
        assert_eq!(outer, scaled);
    }

    #[test]
    fn resizing_a_grid_repeater_boundary_keeps_the_repeaters_stroke_weight() {
        let mut kept = Node::new(NodeId(3), NodeKind::Repeat(repeater(false)));
        kept.appearance = Appearance::default_art().into();
        let weight = kept.appearance.stroke_width();
        let mut scaled = kept.clone();
        let a = Affine::scale(2.0);
        let scaling = crate::node::Scaling { strokes: true, ..Default::default() };
        kept.transform(a, crate::node::Scaling { repeater_extent: RepeaterExtent::All, ..scaling });
        scaled.transform(a, scaling);
        assert_eq!((kept.appearance.stroke_width(), scaled.appearance.stroke_width()), (weight, 2.0 * weight));
    }

    #[test]
    fn unclipped_reach_uses_the_actual_repeater_sources_and_placements() {
        let doc = Document::new(200.0, 200.0);
        let first = sq(0.0, 0.0, 10.0);
        let second = sq(30.0, 20.0, 20.0);
        let boundary = sq(0.0, 0.0, 100.0);
        let mut repeat = RepeatSpec::repeater(vec![first, second], boundary);
        for clipped in [false, true] {
            for selection in [SourceSelection::Together, SourceSelection::Cycle] {
                let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
                grid.clipped = clipped;
                grid.source_selection = selection;
                let symbols = doc.symbol_boxes();
                let reach = repeat
                    .unclipped_copy_reach(&symbols, |nodes, transform| {
                        nodes
                            .iter()
                            .filter_map(|n| n.geometric_bounds_with(&symbols).map(|b| transform.transform_rect_bbox(b)))
                            .reduce(|a, b| a.union(b))
                    })
                    .unwrap();
                let expanded = repeat.expand(Some(&doc));
                assert!(!expanded.is_empty());
                let drawn = if clipped {
                    expanded[0].children().unwrap().iter().filter_map(|n| n.geometric_bounds_with(&symbols)).reduce(|a, b| a.union(b))
                } else {
                    expanded.iter().filter_map(|n| n.geometric_bounds_with(&symbols)).reduce(|a, b| a.union(b))
                }
                .unwrap();
                assert!(reach.inflate(1e-6, 1e-6).contains_rect(drawn));
                assert!(drawn.inflate(1e-6, 1e-6).contains_rect(reach));
            }
        }
    }

    /// The reach of the copies measures each source as it is, and one that shows a symbol with 9-slice
    /// guides once more, as large as its copies, however many copies there are. A source that reaches
    /// nowhere is not measured again. The copies of a clipped Repeater reach nowhere, and its sources
    /// are not measured.
    #[test]
    fn the_reach_of_copies_measures_a_source_with_guides_once_more_at_its_largest() {
        let mut doc = Document::new(200.0, 200.0);
        doc.symbols.push(crate::Symbol { dynamic: false, name: "Panel".into(), art: sq(0.0, 0.0, 10.0) });
        let instance = Arc::new(Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::IDENTITY }));
        let mut repeat = RepeatSpec::repeater(vec![sq(0.0, 0.0, 10.0), instance], sq(0.0, 0.0, 200.0));
        // What the copies reach when every source reaches `each` at any size, and the scale of the
        // instance in each source measured (0 for the square).
        let measured = |repeat: &RepeatSpec, doc: &Document, each: f64| {
            let scales = RefCell::new(vec![]);
            let reach = repeat.reach_of_copies(&doc.symbol_boxes(), |n| {
                let mut scale = 0.0;
                n.walk(&mut |n| {
                    if let NodeKind::SymbolInstance { xf, .. } = &n.kind {
                        scale = xf.as_coeffs()[0];
                    }
                });
                scales.borrow_mut().push((scale * 1e6_f64).round() / 1e6);
                each
            });
            ((reach * 1e6).round() / 1e6, scales.into_inner())
        };
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
        grid.content = 300.0;
        assert_eq!(measured(&repeat, &doc, 1.0), (0.0, vec![]), "clipped");
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
        grid.clipped = false;
        assert!(repeat.transforms(Some(&doc)).len() > 1, "setup: several copies");
        assert_eq!(measured(&repeat, &doc, 1.0), (3.0, vec![0.0, 1.0]), "without guides");
        doc.set_symbol_nine_slice("Panel", Some(crate::SymbolNineSlice::default()));
        assert_eq!(measured(&repeat, &doc, 1.0), (3.0, vec![0.0, 1.0, 3.0]), "with guides");
        assert_eq!(measured(&repeat, &doc, 0.0), (0.0, vec![0.0, 1.0]), "nothing that reaches");
    }

    /// An instance sheared along one axis is at its natural size, which shows its art without the 9-slice
    /// guides. Its smaller copies are placed through them, and a cell stretches farther there than the
    /// source does. The largest copy can be the one at its natural size.
    #[test]
    fn the_reach_of_smaller_copies_holds_the_cells_that_guides_stretch_in_them() {
        let mut doc = Document::new(200.0, 200.0);
        doc.symbols.push(crate::Symbol { dynamic: false, name: "Panel".into(), art: sq(0.0, 0.0, 10.0) });
        doc.symbols.push(crate::Symbol { dynamic: false, name: "Far".into(), art: sq(0.0, 0.0, 10.0) });
        doc.set_symbol_nine_slice("Panel", Some(crate::SymbolNineSlice::default()));
        doc.set_symbol_nine_slice("Far", Some(crate::SymbolNineSlice::default()));
        let xf = Affine::new([1.0, 1.0, 0.0, 1.0, 0.0, 0.0]);
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Panel".into(), xf });
        let mut repeat = RepeatSpec::repeater(vec![Arc::new(instance)], sq(0.0, 0.0, 200.0));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
        (grid.clipped, grid.content) = (false, 95.0);
        let symbols = doc.symbol_boxes();
        let stretch = |n: &Node| {
            let mut most = 0.0_f64;
            n.walk(&mut |n| {
                if let NodeKind::SymbolInstance { symbol, xf } = &n.kind {
                    most = most.max(symbols.placed_stretch(symbol, *xf));
                }
            });
            most
        };
        let drawn = repeat.expand(Some(&doc)).iter().map(stretch).fold(0.0, f64::max);
        let own = symbols.placed_stretch("Panel", xf);
        assert!(drawn > 1.1 * own, "setup: {drawn} {own}");
        let reach = repeat.reach_of_copies(&symbols, stretch);
        assert!((drawn..1.2 * drawn).contains(&reach), "{reach} {drawn}");

        // Copies twice as large as a source of half the size show it at its natural size.
        let half = Affine::scale(0.5) * xf;
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: half });
        let mut repeat = RepeatSpec::repeater(vec![Arc::new(instance)], sq(0.0, 0.0, 200.0));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
        (grid.clipped, grid.content) = (false, 200.0);
        let [largest, smaller] = [2.0, 1.9].map(|k| symbols.placed_stretch("Panel", Affine::scale(k) * half));
        assert!(smaller > 1.1 * largest, "setup: {smaller} {largest}");
        let reach = repeat.reach_of_copies(&symbols, stretch);
        assert!((smaller..1.2 * smaller).contains(&reach), "{reach} {smaller}");

        // Two instances in a group, one at its natural size at each of the two sizes that the source can be
        // measured at. The copies are not at that size, so the guides stretch them. "Far" reaches ten
        // times as far as "Panel", and each of the two sizes places it without the guides once.
        let reach_of = |n: &Node| {
            let mut most = 0.0_f64;
            n.walk(&mut |n| {
                if let NodeKind::SymbolInstance { symbol, xf } = &n.kind {
                    most = most.max(symbols.placed_stretch(symbol, *xf) * if symbol == "Far" { 10.0 } else { 1.0 });
                }
            });
            most
        };
        for (far, near) in [(1.0, 2.0), (2.0, 1.0)] {
            let instance = |id: u64, symbol: &str, steps: f64| {
                let xf = Affine::scale(0.5 / (1.0 + steps * SLICED_STEP)) * xf;
                Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf }))
            };
            let group = Node::group(NodeId(9), vec![instance(4, "Far", far), instance(5, "Panel", near)]);
            let mut repeat = RepeatSpec::repeater(vec![Arc::new(group)], sq(0.0, 0.0, 200.0));
            let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
            (grid.clipped, grid.content) = (false, 200.0);
            let drawn = repeat.expand(Some(&doc)).iter().map(reach_of).fold(0.0, f64::max);
            assert!(drawn > 11.0 * own, "setup: {drawn} {own}");
            let reach = repeat.reach_of_copies(&symbols, reach_of);
            assert!(reach > drawn * (1.0 - 1e-6) && reach < 1.2 * drawn, "\"Far\" at size {far}: {reach} {drawn}");
        }
    }

    /// An unclipped Repeater of `source` that shears its copies.
    fn shearing_repeater(source: Node) -> RepeatSpec {
        let mut repeat = RepeatSpec::repeater(vec![Arc::new(source)], sq(0.0, 0.0, 200.0));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
        (grid.clipped, grid.copy_rotation, grid.backdrop.tone_aspect) = (false, 45.0, 10.0);
        repeat
    }

    /// The reach of sheared copies is that of the source with 9-slice guides as the copies place it.
    /// The shear does not multiply the cells that the guides enlarge.
    #[test]
    fn the_reach_of_sheared_copies_is_measured_as_they_place_their_source() {
        let mut doc = Document::new(200.0, 200.0);
        doc.symbols.push(crate::Symbol { dynamic: false, name: "Panel".into(), art: sq(0.0, 0.0, 10.0) });
        doc.set_symbol_nine_slice("Panel", Some(crate::SymbolNineSlice::default()));
        let repeat = shearing_repeater(Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::IDENTITY }));
        let symbols = doc.symbol_boxes();
        // How much the guides stretch the instance in `n`.
        let stretch = |n: &Node| {
            let mut most = 0.0_f64;
            n.walk(&mut |n| {
                if let NodeKind::SymbolInstance { symbol, xf } = &n.kind {
                    most = most.max(symbols.placed_stretch(symbol, *xf));
                }
            });
            most
        };
        let copies = repeat.expand(Some(&doc));
        let drawn = copies.iter().map(stretch).fold(0.0, f64::max);
        let even = repeat.transforms(Some(&doc)).into_iter().map(crate::image_quad::max_stretch).fold(0.0, f64::max);
        assert!(copies.len() > 1 && drawn > 1.1 * even, "setup: {} copies, {drawn} {even}", copies.len());
        let reach = repeat.reach_of_copies(&symbols, stretch);
        assert!((reach - drawn).abs() < 1e-6 * drawn, "{reach} {drawn}");
    }

    /// Copies that shear a source with guides alike measure it once more for all of them. A source that
    /// holds a Repeat is itself measured only once, so the work does not double at each level of nested
    /// Repeats.
    #[test]
    fn the_reach_of_sheared_copies_measures_copies_that_are_alike_once() {
        let mut doc = Document::new(200.0, 200.0);
        doc.symbols.push(crate::Symbol { dynamic: false, name: "Panel".into(), art: sq(0.0, 0.0, 10.0) });
        doc.set_symbol_nine_slice("Panel", Some(crate::SymbolNineSlice::default()));
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::IDENTITY });
        let inner = RepeatSpec::repeater(vec![Arc::new(instance.clone())], sq(0.0, 0.0, 20.0));
        for (source, holds_repeat) in [(instance, false), (Node::new(NodeId(4), NodeKind::Repeat(inner)), true)] {
            let repeat = shearing_repeater(source);
            let copies = repeat.transforms(Some(&doc));
            let alike: HashSet<_> = copies.iter().map(|t| t.with_translation(Vec2::ZERO).as_coeffs().map(f64::to_bits)).collect();
            assert!(alike.len() < copies.len(), "setup: copies that are alike");
            let measured = Cell::new(0);
            repeat.reach_of_copies(&doc.symbol_boxes(), |_| {
                measured.set(measured.get() + 1);
                1.0
            });
            // The instance in the Repeat shows that the source reaches past itself, which is then measured.
            assert_eq!(measured.get(), if holds_repeat { 2 } else { 1 + alike.len() });
            // Art that reaches nowhere is measured once and not placed, in a nested Repeat too.
            measured.set(0);
            let reach = repeat.reach_of_copies(&doc.symbol_boxes(), |_| {
                measured.set(measured.get() + 1);
                0.0
            });
            assert_eq!((reach, measured.get()), (0.0, 1));
        }
    }

    /// Copies that a tone turn shears in many different ways do not each measure their source. The
    /// estimate holds what they draw.
    #[test]
    fn the_reach_of_copies_sheared_in_many_ways_is_estimated() {
        let mut doc = Document::new(200.0, 200.0);
        doc.symbols.push(crate::Symbol { dynamic: false, name: "Panel".into(), art: sq(0.0, 0.0, 10.0) });
        doc.set_symbol_nine_slice("Panel", Some(crate::SymbolNineSlice::default()));
        let mut repeat = shearing_repeater(Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::IDENTITY }));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
        (grid.extent_w, grid.extent_h, grid.space_x, grid.space_y) = (10.0, 10.0, 0.0, 0.0);
        (grid.copy_rotation, grid.backdrop.rotate_by_tone, grid.backdrop.tone_rotation) = (0.0, true, 90.0);
        let grays: Vec<[u8; 3]> = (0..400).map(|i| [(i % 256) as u8; 3]).collect();
        grid.backdrop.sample = Some(Arc::new(crate::repeater::BackdropSample::new(20, 20, Affine::scale(10.0), grays).unwrap()));
        let copies = repeat.transforms(Some(&doc));
        let ways: HashSet<_> = copies.iter().map(|t| t.with_translation(Vec2::ZERO).as_coeffs().map(f64::to_bits)).collect();
        assert!(ways.len() > MAX_SHEARED_MEASURED, "setup: {} ways", ways.len());
        let symbols = doc.symbol_boxes();
        let measured = Cell::new(0);
        let reach = repeat.reach_of_copies(&symbols, |n| {
            measured.set(measured.get() + 1);
            let mut most = 0.0_f64;
            n.walk(&mut |n| {
                if let NodeKind::SymbolInstance { symbol, xf } = &n.kind {
                    most = most.max(symbols.placed_stretch(symbol, *xf));
                }
            });
            most
        });
        let drawn = copies.iter().map(|t| symbols.placed_stretch("Panel", *t)).fold(0.0, f64::max);
        assert_eq!(measured.get(), 2, "as it is and as large as the largest copy");
        assert!(drawn > 1.5 && reach >= drawn, "{reach} {drawn}");
    }

    /// Art in the cells of 9-slice guides of a copy that is squeezed at any angle stretches at most as
    /// far as in a copy enlarged evenly as much as the most stretched direction, times
    /// [`uneven_stretch`], for an instance that is sheared itself too. Without that factor it stretches
    /// farther. Even scales and turns have none.
    #[test]
    fn uneven_stretch_bounds_the_cells_of_squeezed_copies() {
        let mut doc = Document::new(200.0, 200.0);
        doc.symbols.push(crate::Symbol { dynamic: false, name: "Panel".into(), art: sq(0.0, 0.0, 10.0) });
        doc.set_symbol_nine_slice("Panel", Some(crate::SymbolNineSlice { left: 0.05, top: 0.05, right: 0.05, bottom: 0.05 }));
        let symbols = doc.symbol_boxes();
        for shear in [0.0, 2.0, -2.0] {
            let source = Affine::new([1.0, 0.0, shear, 1.0, 0.0, 0.0]);
            let even = symbols.placed_stretch("Panel", Affine::scale(3.0) * source);
            let mut past = false;
            for degrees in [0.0_f64, 10.0, 45.0, 80.0, 135.0] {
                let squeezed = Affine::scale_non_uniform(3.0, 0.1) * Affine::rotate(degrees.to_radians());
                let drawn = symbols.placed_stretch("Panel", squeezed * source);
                assert!(drawn <= even * uneven_stretch(squeezed) + 1e-9, "{shear} {degrees}: {drawn} {even}");
                past |= drawn > even;
            }
            assert!(past, "setup, {shear}: a squeeze stretches a cell farther");
        }
        assert!((uneven_stretch(Affine::rotate(0.7) * Affine::scale(4.0)) - 1.0).abs() < 1e-6);
        assert_eq!(uneven_stretch(Affine::scale_non_uniform(3.0, 0.0)), 1.0, "flat");
    }

    /// A turned copy of a Grid is measured as it is drawn. Without work left to place it, its box is an
    /// estimate that holds the drawn copy.
    #[test]
    fn drawn_copies_are_measured_as_placed_within_a_limit() {
        let doc = Document::new(200.0, 200.0);
        let mut column = RepeatSpec::grid(vec![sq(100.0, 0.0, 20.0)], 0.0, 0.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut column.kind else { panic!("a Grid") };
        (*rows, *cols) = (5, 1);
        let column = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(column)));
        let mirror = RepeatSpec { kind: RepeatKind::Mirror { angle: 45.0, center: Point::ZERO }, source: vec![column] };
        // The copy's first tile is at (0, 100), and the others are below it.
        let drawn = Rect::new(0.0, 0.0, 120.0, 200.0);
        let symbols = doc.symbol_boxes().quick().with_drawn_envelopes();
        let exact = mirror.drawn_copies_bounds(&symbols).unwrap();
        assert!(exact.inflate(1e-9, 1e-9).contains_rect(drawn) && drawn.inflate(1e-9, 1e-9).contains_rect(exact), "{exact:?}");

        assert!(!symbols.charge_placed_copy(u64::MAX));
        assert!(!symbols.charge_placed_copy(0), "the work stays used up");
        let estimate = mirror.drawn_copies_bounds(&symbols).unwrap();
        assert!(estimate.inflate(1e-9, 1e-9).contains_rect(drawn), "{estimate:?}");
    }

    /// A Grid keeps its tiles at least [`MIN_GRID_PITCH`] apart, so a copy or an instance that shrinks
    /// it below that pitch draws past the shrunk box of its source.
    #[test]
    fn drawn_boxes_hold_grids_shrunk_below_the_minimum_pitch() {
        let mut doc = Document::new(200.0, 200.0);
        let row = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(row_of(sq(0.0, 0.0, 10.0), 20, false))));
        doc.symbols.push(crate::Symbol { name: "Row".into(), art: row.clone(), dynamic: false });
        let instance = |xf| Arc::new(Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Row".into(), xf }));
        let drawn_boxes = || doc.symbol_boxes().quick().with_drawn_envelopes();
        let holds = |a: Rect, b: Rect| a.inflate(1e-9, 1e-9).contains_rect(b);

        for (case, source) in [("a Grid", row.clone()), ("an instance of a Grid", instance(Affine::IDENTITY))] {
            // The one copy is fitted to a width of 0.01, for a pitch of 0.0005.
            let mut template = template_of(&source, 0.01, 0.01);
            *template.source.last_mut().unwrap() = sq(-0.004, -0.004, 0.008);
            let exact = doc.symbol_boxes().with_exact_geometry();
            let drawn = template.expand(Some(&doc)).iter().filter_map(|copy| copy.geometric_bounds_with(&exact)).reduce(|a, b| a.union(b)).unwrap();
            assert!(!exact.geometric_work_limit_hit() && drawn.width() > 0.019, "{case}: {drawn:?}");
            let symbols = drawn_boxes();
            let measured = template.drawn_copies_bounds(&symbols).unwrap();
            assert!(holds(measured, drawn) && measured.width() < 0.05, "{case}: {measured:?} {drawn:?}");
            assert!(!symbols.charge_placed_copy(u64::MAX));
            let estimate = template.drawn_copies_bounds(&symbols).unwrap();
            assert!(holds(estimate, drawn) && estimate.width() < 0.05, "{case}, no work left: {estimate:?} {drawn:?}");
        }
        // The copy of the Grid itself is measured as it is placed.
        let mut template = template_of(&row, 0.01, 0.01);
        *template.source.last_mut().unwrap() = sq(-0.004, -0.004, 0.008);
        let measured = template.drawn_copies_bounds(&drawn_boxes()).unwrap();
        assert!((measured.width() - (19.0 * MIN_GRID_PITCH + 0.0005)).abs() < 1e-9, "{measured:?}");

        // So is the art of an instance, which has the shrunk box alone when the pitch stays above the
        // minimum.
        let width = |scale| instance(Affine::scale(scale)).geometric_bounds_with(&drawn_boxes()).unwrap().width();
        for (scale, expected) in [(0.5, 100.0), (0.00005, 19.0 * MIN_GRID_PITCH + 0.0005)] {
            assert!((width(scale) - expected).abs() < 1e-9, "scale {scale}: {}", width(scale));
        }
    }

    /// The box of an instance whose art shrinks nested Grids holds the tiles that keep the minimum
    /// pitch, and reaches no farther than the art draws while their pitch stays above it.
    #[test]
    fn shrunk_instances_of_nested_grids_are_measured_as_placed() {
        let mut doc = Document::new(200.0, 200.0);
        let show = |symbol: &str, xf| Arc::new(Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: symbol.into(), xf }));
        let row = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(row_of(sq(0.0, 0.0, 10.0), 20, false))));
        let ring = RepeatSpec::radial(vec![show("Row", Affine::IDENTITY)], 1, Some(300.0));
        let ring = Arc::new(Node::new(NodeId(5), NodeKind::Repeat(ring)));
        let mut hidden = Node::clone(&ring);
        hidden.visible = false;
        let symbols = [
            ("Row", row),
            ("Ring", ring),
            ("Flipped", show("Row", Affine::scale_non_uniform(-0.0005, 0.0005))),
            ("Hidden", Arc::new(Node::group(NodeId(6), vec![sq(0.0, 0.0, 10.0), Arc::new(hidden)]))),
        ];
        for (name, art) in symbols {
            doc.symbols.push(crate::Symbol { name: name.into(), art, dynamic: false });
        }
        let bounds = |symbol: &str, xf| show(symbol, xf).geometric_bounds_with(&doc.symbol_boxes().quick().with_drawn_envelopes()).unwrap();

        // The flipped row has a pitch of 0.005, which a tenth of it takes below the minimum. Its first
        // tile ends at 0, and the others are to the right of it.
        let flipped = bounds("Flipped", Affine::scale(0.1));
        assert!((flipped.x1 - 19.0 * MIN_GRID_PITCH).abs() < 1e-9, "{flipped:?}");
        // Without work left to place the art, the box still holds the tiles.
        let spent = doc.symbol_boxes().quick().with_drawn_envelopes();
        assert!(!spent.charge_placed_copy(u64::MAX));
        let estimate = show("Row", Affine::scale_non_uniform(-0.00005, 0.00005)).geometric_bounds_with(&spent).unwrap();
        assert!(estimate.x1 >= 19.0 * MIN_GRID_PITCH, "{estimate:?}");
        // The pitch in the ring stays at 5 or more, so its radius adds nothing to its box.
        for (xf, expected) in [(Affine::scale(0.9), 180.0), (Affine::scale_non_uniform(0.5, 1.0), 100.0)] {
            let width = bounds("Ring", xf).width();
            assert!((width - expected).abs() < 1e-6, "{width}, expected {expected}");
        }
        let hidden = bounds("Hidden", Affine::scale_non_uniform(0.5, 1.0));
        assert!((hidden.width() - 5.0).abs() < 1e-9 && (hidden.height() - 10.0).abs() < 1e-9, "{hidden:?}");
    }

    /// Where the box of an instance of a Grid overflows on one side, it still holds the tiles at finite
    /// coordinates that lie past the placed box of the symbol's art.
    #[test]
    fn overflowing_boxes_of_shrunk_instances_hold_the_finite_tiles() {
        let mut doc = Document::new(200.0, 200.0);
        for (name, shape, spacing) in [("Grid", (2, 3), (1e307, 2e307)), ("Column", (4, 1), (0.0, 1e307))] {
            let mut grid = RepeatSpec::grid(vec![sq(0.0, 0.0, 1.0)], spacing.0, spacing.1);
            let RepeatKind::Grid { rows, cols, .. } = &mut grid.kind else { panic!("a Grid") };
            (*rows, *cols) = shape;
            let art = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(grid)));
            doc.symbols.push(crate::Symbol { name: name.into(), art, dynamic: false });
        }
        let show = |symbol: &str, xf| Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: symbol.into(), xf });
        let stretched = Affine::scale_non_uniform(100.0, 0.5);
        let both = vec![Arc::new(show("Tall", Affine::scale(2.0))), Arc::new(show("Grid", Affine::scale_non_uniform(-1.0, 0.5)))];
        for (name, art) in [("Tall", show("Column", stretched)), ("Both", Node::group(NodeId(5), both))] {
            doc.symbols.push(crate::Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
        }
        let drawn_boxes = || doc.symbol_boxes().quick().with_drawn_envelopes();

        // The flipped Grid lays its tiles out to the right again, past its placed box, which ends at 0.
        // The estimate made without work left overflows below the Grid only.
        let flipped = show("Grid", Affine::new([-1.0, 0.0, 0.0, 0.5, 0.0, 1.6e308]));
        let drawn = flipped.geometric_bounds_with(&drawn_boxes()).unwrap();
        assert!(drawn.is_finite() && drawn.x1 > 1.4e307, "{drawn:?}");
        let spent = drawn_boxes();
        assert!(!spent.charge_placed_copy(u64::MAX));
        let estimate = flipped.geometric_bounds_with(&spent).unwrap();
        assert!(estimate.is_finite() && estimate.contains_rect(drawn), "{estimate:?} {drawn:?}");

        // The last tiles go past the largest finite number, here because of where the Grid is placed.
        let far = show("Grid", Affine::new([-1.0, 0.0, 0.0, 0.5, 1.79e308, 0.0])).geometric_bounds_with(&drawn_boxes()).unwrap();
        assert!(far.is_finite() && far.x1 > 1.79e308, "{far:?}");
        // Here the stretch spaces the tiles about 7.07e307 apart, so the third is at about 1.41e308 and
        // the fourth overflows.
        let tall = show("Column", stretched).geometric_bounds_with(&drawn_boxes()).unwrap();
        assert!(tall.is_finite() && tall.y1 > 1.41e308, "{tall:?}");
        // In one symbol, the overflowing column leaves the reach of the flipped Grid beside it.
        let both = show("Both", Affine::IDENTITY).geometric_bounds_with(&drawn_boxes()).unwrap();
        assert!(both.is_finite() && both.x1 > 1.4e307, "{both:?}");
    }

    #[test]
    fn template_accepts_tiny_sources() {
        use crate::repeater_template::{RepeaterTemplate, TemplateArea};
        let mut source = sq(0.0, 0.0, 1e-10);
        Arc::make_mut(&mut source).name = Some("Tile".into());
        let mut repeat = RepeatSpec::repeater(vec![source], sq(0.0, 0.0, 30.0));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
        grid.geometry = RepeaterGeometry::Template;
        grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "Tile".into(), bounds: Rect::new(0.0, 0.0, 10.0, 10.0) }]).map(Box::new);
        assert!(repeat.repeater_fit_valid(), "tiny positive sources must fit");
        assert!(repeat.instances(None) > 0);
        let empty = RepeatSpec::repeater(vec![sq(0.0, 0.0, 0.0)], sq(0.0, 0.0, 30.0));
        assert!(!empty.repeater_fit_valid(), "a Grid still refuses a source with no size");
    }

    #[test]
    fn template_keeps_paint_order_after_reflection() {
        use crate::repeater_template::{RepeaterTemplate, TemplateArea};
        let mut source = sq(0.0, 0.0, 10.0);
        Arc::make_mut(&mut source).name = Some("Tile".into());
        let mut repeat = RepeatSpec::repeater(vec![source], sq(0.0, 0.0, 30.0));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
        grid.geometry = RepeaterGeometry::Template;
        grid.clipped = false;
        grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "Tile".into(), bounds: Rect::new(0.0, 0.0, 10.0, 10.0) }]).map(Box::new);
        assert!(repeat.repeater_fit_valid());
        let before = repeat.expand(None);
        assert!(before.len() > 1);
        let mirror = Affine::scale_non_uniform(1.0, -1.0);
        repeat.transform(mirror, false);
        let after = repeat.expand(None);
        assert_eq!(before.len(), after.len());
        for (before, after) in before.iter().zip(after) {
            let expected = mirror * before.geometric_bounds().unwrap().center();
            assert!(expected.distance(after.geometric_bounds().unwrap().center()) < 1e-6, "reflected paint order");
        }
    }

    #[test]
    fn rotating_a_template_repeater_preserves_the_fit() {
        use crate::repeater_template::{RepeaterTemplate, TemplateArea};

        let authored = Rect::new(23.0, 2.0, 27.0, 11.0);
        let mut path = Node::path(NodeId(10), shapes::rectangle(authored), Appearance::default_art());
        path.name = Some("Tile".into());
        let art = Arc::new(path);
        let mut doc = Document::new(100.0, 100.0);
        doc.symbols.push(crate::Symbol { name: "Tile".into(), art: art.clone(), dynamic: false });
        let symbol = Arc::new(Node::new(NodeId(11), NodeKind::SymbolInstance { symbol: "Tile".into(), xf: Affine::IDENTITY }));
        let area = Rect::new(0.0, 0.0, 20.0, 12.0);
        for (source, doc) in [(art, None), (symbol, Some(&doc))] {
            let mut repeat = RepeatSpec::repeater(vec![source], sq(0.0, 0.0, 8.0));
            let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
            grid.geometry = RepeaterGeometry::Template;
            grid.clipped = false;
            grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "Tile".into(), bounds: area }]).map(Box::new);

            let before = repeat.transforms(doc);
            assert_eq!(before.len(), 1);
            let fitted = before[0].transform_rect_bbox(authored);
            assert!((fitted.height() - area.height()).abs() < 1e-9);

            let turn = Affine::rotate(0.63);
            repeat.transform(turn, false);
            let after = repeat.transforms(doc);
            assert_eq!(after.len(), 1);
            for p in [Point::new(authored.x0, authored.y0), Point::new(authored.x1, authored.y1)] {
                assert!((after[0] * (turn * p)).distance(turn * (before[0] * p)) < 1e-9);
            }
            let expected = turn.transform_rect_bbox(fitted);
            let measured = repeat.bounds(doc).unwrap();
            assert!(measured.inflate(1e-9, 1e-9).contains_rect(expected), "{measured:?} {expected:?}");
            assert!(expected.inflate(1e-9, 1e-9).contains_rect(measured), "{measured:?} {expected:?}");
        }
    }

    #[test]
    fn exact_bounds_of_an_unclipped_template_measure_the_drawn_artwork() {
        use crate::repeater_template::{RepeaterTemplate, TemplateArea};

        let mut triangle = craft_geom::BezPath::new();
        triangle.move_to((0.0, 0.0));
        triangle.line_to((10.0, 0.0));
        triangle.line_to((0.0, 10.0));
        triangle.close_path();
        let mut source = Node::path(NodeId(1), craft_geom::PathData::from_bezpath(&triangle), Appearance::default_art());
        source.name = Some("Tile".into());
        let mut repeat = RepeatSpec::repeater(vec![Arc::new(source)], sq(0.0, 0.0, 30.0));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
        grid.geometry = RepeaterGeometry::Template;
        grid.clipped = false;
        grid.angle = 30.0;
        grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "Tile".into(), bounds: Rect::new(0.0, 0.0, 10.0, 10.0) }]).map(Box::new);

        let doc = Document::new(100.0, 100.0);
        let node = Node::new(NodeId(20), NodeKind::Repeat(repeat.clone()));
        let copies = repeat.expand(Some(&doc));
        assert!(!copies.is_empty());
        let frame = Affine::rotate(0.4);
        for to_frame in [Affine::IDENTITY, frame] {
            let symbols = doc.symbol_boxes().with_exact_geometry();
            let drawn = copies.iter().filter_map(|copy| copy.bounds_in_frame(&symbols, to_frame, false)).reduce(|a, b| a.union(b)).unwrap();
            let fitted = repeat.template_bounds(&doc.symbol_boxes(), to_frame, 0.0).unwrap();
            assert!(fitted.width() > drawn.width() + 1e-3, "the fitted boxes reach past the triangles: {fitted:?} {drawn:?}");
            let measured = node.bounds_in_frame(&symbols, to_frame, false).unwrap();
            assert!(measured.inflate(1e-9, 1e-9).contains_rect(drawn) && drawn.inflate(1e-9, 1e-9).contains_rect(measured), "{measured:?} {drawn:?}");
        }
        let symbols = doc.symbol_boxes().with_exact_geometry();
        let drawn = copies.iter().filter_map(|copy| copy.geometric_bounds_with(&symbols)).reduce(|a, b| a.union(b)).unwrap();
        let measured = node.geometric_bounds_with(&symbols).unwrap();
        assert!(measured.inflate(1e-9, 1e-9).contains_rect(drawn) && drawn.inflate(1e-9, 1e-9).contains_rect(measured), "{measured:?} {drawn:?}");

        // Out of measurement work, the estimates still enclose the drawn copies.
        let limited = doc.symbol_boxes().with_exact_geometry();
        limited.charge_repeat_measurement(crate::MAX_SYMBOL_NODES).unwrap();
        let estimate = node.geometric_bounds_with(&limited).unwrap();
        assert!(limited.geometric_work_limit_hit());
        assert!(estimate.inflate(1e-9, 1e-9).contains_rect(drawn), "{estimate:?} {drawn:?}");
        let count = NestedCount::new(Some(&doc));
        let interrupted = repeat.interrupted_repeater_bounds(Affine::IDENTITY, || 0.0, &count).unwrap();
        assert!(interrupted.inflate(1e-9, 1e-9).contains_rect(drawn), "{interrupted:?} {drawn:?}");

        // Copy turns can reach past the area's half diagonal, even with finite bounds at extreme stretches.
        for (copy_rotation, tone_aspect) in [(90.0, 4.0), (1e-308, 1e308), (90.0, 1e80)] {
            let mut repeat = repeat.clone();
            let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
            grid.copy_rotation = copy_rotation;
            grid.backdrop.tone_aspect = tone_aspect;
            let copies = repeat.expand(Some(&doc));
            let drawn = copies.iter().filter_map(|copy| copy.geometric_bounds_with(&symbols)).reduce(|a, b| a.union(b)).unwrap();
            let interrupted = repeat.interrupted_repeater_bounds(Affine::IDENTITY, || 0.0, &NestedCount::new(Some(&doc))).unwrap();
            assert!(interrupted.is_finite() && interrupted.inflate(1e-9, 1e-9).contains_rect(drawn), "{interrupted:?} {drawn:?}");
        }

        // A thin source's copies stay finite when the area's stretched reach overflows, and the estimate holds them.
        let mut thin = Node::path(NodeId(1), shapes::rectangle(Rect::new(-5.0, -0.05, 5.0, 0.05)), Appearance::default_art());
        thin.name = Some("Tile".into());
        let mut stretched = RepeatSpec::repeater(vec![Arc::new(thin)], sq(-4.0, -4.0, 8.0));
        let RepeatKind::Repeater(grid) = &mut stretched.kind else { panic!("a Repeater") };
        grid.geometry = RepeaterGeometry::Template;
        grid.clipped = false;
        grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "Tile".into(), bounds: Rect::new(-5.0, -5.0, 5.0, 5.0) }]).map(Box::new);
        grid.copy_rotation = 90.0;
        grid.backdrop.tone_aspect = 1e308;
        let copies = stretched.expand(Some(&doc));
        // A frame can also move them far from its origin.
        for to_frame in [Affine::IDENTITY, frame, Affine::translate((1e308, 0.0)), Affine::translate((-1e308, 0.0))] {
            let drawn = copies.iter().filter_map(|copy| copy.bounds_in_frame(&symbols, to_frame, false)).reduce(|a, b| a.union(b)).unwrap();
            assert!(drawn.is_finite() && drawn.width() > 1e306, "{drawn:?}");
            let interrupted = stretched.interrupted_repeater_bounds(to_frame, || 2.0, &NestedCount::new(Some(&doc))).unwrap();
            assert!(has_finite_size(&interrupted) && interrupted.contains_rect(drawn), "{to_frame:?}: {interrupted:?} {drawn:?}");
        }

        // A clipped Template still measures as its boundary.
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
        grid.clipped = true;
        let clipped = Node::new(NodeId(21), NodeKind::Repeat(repeat));
        assert_eq!(clipped.geometric_bounds_with(&symbols), Some(Rect::new(0.0, 0.0, 30.0, 30.0)));
    }

    #[test]
    fn exact_template_bounds_reserve_fitting_only_for_named_sources() {
        use crate::repeater_template::{RepeaterTemplate, TemplateArea};

        let mut tile = sq(0.0, 0.0, 10.0);
        Arc::make_mut(&mut tile).name = Some("Tile".into());
        // A source no area names is not fitted, however dense it is.
        let anchors = 200_000;
        let mut dense = craft_geom::BezPath::new();
        dense.move_to((0.0, 0.0));
        for i in 1..anchors {
            dense.line_to((i as f64 * 1e-3, (i % 2) as f64));
        }
        let unnamed = Arc::new(Node::path(NodeId(3), craft_geom::PathData::from_bezpath(&dense), Appearance::default_art()));
        let mut repeat = RepeatSpec::repeater(vec![tile, unnamed], sq(0.0, 0.0, 30.0));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
        grid.geometry = RepeaterGeometry::Template;
        grid.clipped = false;
        grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "Tile".into(), bounds: Rect::new(0.0, 0.0, 10.0, 10.0) }]).map(Box::new);
        let doc = Document::new(100.0, 100.0);
        let node = Node::new(NodeId(20), NodeKind::Repeat(repeat.clone()));
        let drawn = repeat.expand(Some(&doc)).iter().filter_map(|copy| copy.geometric_bounds()).reduce(|a, b| a.union(b)).unwrap();

        // Leave less work than measuring the unnamed source takes.
        let limited = doc.symbol_boxes().with_exact_geometry();
        limited.charge_repeat_measurement(crate::MAX_SYMBOL_NODES - anchors / 2).unwrap();
        let measured = node.geometric_bounds_with(&limited).unwrap();
        assert!(!limited.geometric_work_limit_hit());
        assert!(measured.inflate(1e-9, 1e-9).contains_rect(drawn) && drawn.inflate(1e-9, 1e-9).contains_rect(measured), "{measured:?} {drawn:?}");
    }

    /// Once laying out copies has run out of work, none of them is measured, and a Grid whose work is
    /// refused makes no placements. Fitting the sources that the areas of a Template name takes work
    /// before the sources are measured.
    #[test]
    fn copies_are_not_measured_once_their_layout_runs_out_of_work() {
        let doc = Document::new(100.0, 100.0);
        let mut tiles = RepeatSpec::grid(vec![sq(0.0, 0.0, 10.0)], 0.0, 0.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut tiles.kind else { panic!("a Grid") };
        (*rows, *cols) = (100, 100);
        let mut dense = craft_geom::BezPath::new();
        dense.move_to((0.0, 0.0));
        for i in 1..20_000 {
            dense.line_to((f64::from(i) / 2000.0, f64::from(i % 2)));
        }
        let dense = Arc::new(Node::path(NodeId(3), craft_geom::PathData::from_bezpath(&dense), Appearance::default_art()));
        for (what, repeat) in [("a Grid", tiles), ("a Template with a dense source", template_of(&dense, 10.0, 10.0))] {
            let measured = Cell::new(0);
            let reach = |_: &[Arc<Node>], m: Affine| {
                measured.set(measured.get() + 1);
                Some(m.transform_rect_bbox(Rect::new(0.0, 0.0, 10.0, 10.0)))
            };
            let symbols = doc.symbol_boxes().with_exact_geometry();
            assert!(repeat.charged_copy_reach(&symbols, reach).is_some() && measured.get() > 0, "{what}");
            let limited = doc.symbol_boxes().with_exact_geometry();
            limited.charge_repeat_measurement(crate::MAX_SYMBOL_NODES - 5000).unwrap();
            measured.set(0);
            GENERATED_PLACEMENTS.with(|n| n.set(0));
            assert_eq!(repeat.charged_copy_reach(&limited, reach), None, "{what}");
            assert_eq!(GENERATED_PLACEMENTS.with(Cell::get), 0, "{what} made placements after a refused charge");
            assert_eq!(measured.get(), 0, "{what}");
            if matches!(repeat.kind, RepeatKind::Grid { .. }) {
                let limited = doc.symbol_boxes().with_exact_geometry();
                limited.charge_repeat_measurement(crate::MAX_SYMBOL_NODES - 5000).unwrap();
                GENERATED_PLACEMENTS.with(|n| n.set(0));
                assert_eq!(repeat.copies_bounds(|| repeat.source_bounds(), &limited), None);
                assert_eq!(GENERATED_PLACEMENTS.with(Cell::get), 0, "copies_bounds made placements after a refused charge");
            }
        }
    }

    /// The placed copies of a Template take no work for centering its sources, however dense they are,
    /// and none for laying out a Repeat in a source that no area names. A Repeater that draws one source
    /// in each cell takes work for each of them, and none when it places no copies.
    #[test]
    fn placed_copies_take_centering_work_only_where_sources_are_centered() {
        use crate::repeater_template::{RepeaterTemplate, TemplateArea};

        let mut tile = sq(0.0, 0.0, 10.0);
        Arc::make_mut(&mut tile).name = Some("Tile".into());
        let anchors = 200_000_u32;
        let mut dense = craft_geom::BezPath::new();
        dense.move_to((0.0, 0.0));
        for i in 1..anchors {
            dense.line_to((f64::from(i) * 10.0 / f64::from(anchors), f64::from(i % 2)));
        }
        let unnamed = Arc::new(Node::path(NodeId(3), craft_geom::PathData::from_bezpath(&dense), Appearance::default_art()));
        let mut cycle = RepeatSpec::repeater(vec![tile, unnamed], sq(0.0, 0.0, 30.0));
        let RepeatKind::Repeater(grid) = &mut cycle.kind else { panic!("a Repeater") };
        grid.clipped = false;
        grid.source_selection = SourceSelection::Cycle;
        let mut template = cycle.clone();
        let RepeatKind::Repeater(grid) = &mut template.kind else { panic!("a Repeater") };
        grid.geometry = RepeaterGeometry::Template;
        grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "Tile".into(), bounds: Rect::new(0.0, 0.0, 10.0, 10.0) }]).map(Box::new);

        let doc = Document::new(100.0, 100.0);
        let symbols = doc.symbol_boxes();
        let reach = |art: &[Arc<Node>], m: Affine| {
            let source = art.iter().filter_map(|n| n.geometric_bounds()).reduce(|a, b| a.union(b))?;
            Some(m.transform_rect_bbox(source))
        };
        // Less work than measuring the dense source takes.
        let allowed = u64::from(anchors / 2);
        let work = Cell::new(0_u64);
        let charge = |more: u64| {
            work.set(work.get().saturating_add(more));
            (work.get() < allowed).then_some(())
        };

        // No cell of this far apart Repeater has its center in the thin arms of its boundary.
        let mut corner = craft_geom::BezPath::new();
        corner.move_to((0.0, 0.0));
        for point in [(30.0, 0.0), (30.0, 2.0), (2.0, 2.0), (2.0, 30.0), (0.0, 30.0)] {
            corner.line_to(point);
        }
        corner.close_path();
        let mut empty = cycle.clone();
        *empty.source.last_mut().unwrap() = Arc::new(Node::path(NodeId(4), craft_geom::PathData::from_bezpath(&corner), Appearance::default_art()));
        let RepeatKind::Repeater(grid) = &mut empty.kind else { panic!("a Repeater") };
        (grid.space_x, grid.space_y) = (100.0, 100.0);
        assert!(empty.expand(Some(&doc)).is_empty());
        assert_eq!(empty.copy_reach(&symbols, Some(&charge), reach), None);
        assert!(work.get() < allowed, "{} work for no copies", work.get());

        // Laying out the 250,000 tiles of a Grid that no area names takes more than the work allowed too.
        let mut tiles = RepeatSpec::grid(vec![sq(0.0, 0.0, 10.0)], 0.0, 0.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut tiles.kind else { panic!("a Grid") };
        (*rows, *cols) = (500, 500);
        let mut beside_a_grid = template.clone();
        beside_a_grid.source[1] = Arc::new(Node::new(NodeId(5), NodeKind::Repeat(tiles)));

        for (what, repeat, centers) in
            [("a Template", template, false), ("a Template with a Grid", beside_a_grid, false), ("one source in each cell", cycle, true)]
        {
            work.set(0);
            let all = repeat.unclipped_copy_reach(&symbols, reach);
            assert!(all.is_some(), "{what}");
            let charged = repeat.copy_reach(&symbols, Some(&charge), reach);
            assert_eq!(charged, if centers { None } else { all }, "{what}: {} work", work.get());
        }
    }

    #[test]
    fn clipped_template_keeps_tone_expanded_art_from_outside_the_boundary_box() {
        use crate::repeater::{BackdropMode, BackdropSample};
        use crate::repeater_template::{RepeaterTemplate, TemplateArea};

        let mut source = sq(0.0, 0.0, 10.0);
        Arc::make_mut(&mut source).name = Some("Tile".into());
        let mut repeat = RepeatSpec::repeater(vec![source], sq(0.0, 0.0, 8.0));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
        grid.geometry = RepeaterGeometry::Template;
        grid.clipped = true;
        let area = Rect::new(0.0, 0.0, 10.0, 10.0);
        grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "Tile".into(), bounds: area }]).map(Box::new);
        grid.backdrop.scaling = BackdropMode::BackdropContent;
        grid.backdrop.scale_min = 100.0;
        grid.backdrop.sample = BackdropSample::new(1, 1, Affine::scale(32.0), vec![[0; 3]]).map(Arc::new);

        // This tile starts at x = 9, past the boundary's right edge at x = 8.
        let outside_center = Point::new(14.0, 4.0);
        let has_copy = |repeat: &RepeatSpec| repeat.transforms(None).iter().any(|m| (*m * area.center()).distance(outside_center) < 1e-9);
        assert!(!has_copy(&repeat));

        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
        grid.backdrop.scale_max = 200.0;
        assert!(has_copy(&repeat), "the expanded artwork overlaps the boundary");
    }

    #[test]
    fn clipped_recursion_keeps_scaled_art_that_reaches_the_boundary() {
        let mut path = craft_geom::BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((40.0, 0.0));
        path.line_to((40.0, 8.0));
        path.line_to((8.0, 8.0));
        path.line_to((8.0, 40.0));
        path.line_to((0.0, 40.0));
        path.close_path();
        let boundary = Arc::new(Node::path(NodeId(2), craft_geom::PathData::from_bezpath(&path), Appearance::default_art()));
        let mut repeater = RepeatSpec::repeater(vec![sq(0.0, 0.0, 10.0)], boundary);
        let doc = Document::new(40.0, 40.0);

        let mut has_copy = |scaling, clipped| {
            let RepeatKind::Repeater(grid) = &mut repeater.kind else { panic!("a Repeater") };
            grid.geometry = RepeaterGeometry::Recursion;
            grid.recursion_options.min_size = 10.0;
            grid.recursion_options.max_size = 10.0;
            grid.path_options.scaling = scaling;
            grid.clipped = clipped;
            // This tile starts at y = 10, beyond the horizontal arm ending at y = 8.
            let center = Point::new(35.0, 15.0);
            repeater.transforms(Some(&doc)).iter().any(|m| (*m * Point::new(5.0, 5.0)).distance(center) < 1e-9)
        };
        assert!(!has_copy(100.0, true), "the fitted art falls outside the fill");
        assert!(has_copy(200.0, true), "the enlarged art reaches the fill");
        assert!(!has_copy(200.0, false), "the placement center is outside the fill");
    }

    #[test]
    fn recursion_fits_a_tiny_positive_source() {
        let mut repeater = RepeatSpec::repeater(vec![sq(0.0, 0.0, 5e-10)], sq(0.0, 0.0, 10.0));
        let RepeatKind::Repeater(grid) = &mut repeater.kind else { panic!("a Repeater") };
        grid.geometry = RepeaterGeometry::Recursion;
        grid.recursion_options.min_size = 10.0;
        grid.recursion_options.max_size = 10.0;
        assert!(repeater.repeater_fit_valid(), "a source with positive size fits its tile");
        let copies = repeater.transforms(None);
        assert_eq!(copies.len(), 1);
        let fitted = copies[0].transform_rect_bbox(Rect::new(0.0, 0.0, 5e-10, 5e-10));
        assert!((fitted.width() - 10.0).abs() < 1e-6, "{fitted:?}");
    }

    #[test]
    fn a_path_layout_ignores_the_grid_cell_fit() {
        // Grid extents and content that no finite cell fit can scale to, on a layout that never
        // reads them.
        let mut r = repeater(false);
        if let RepeatKind::Repeater(g) = &mut r.kind {
            g.geometry = crate::repeater::RepeaterGeometry::AlongPath;
            (g.extent_w, g.extent_h, g.content) = (1e308, 1e308, 1000.0);
        }
        assert!(r.repeater_fit_valid());
        assert!(!r.transforms(None).is_empty(), "the copies the check accepts are drawn");
    }

    #[test]
    fn an_outer_repeat_budgets_a_clipped_repeaters_boundary() {
        let mut inner = repeater(true);
        inner.source.pop();
        inner.source.push(Arc::new(Node::new(
            NodeId(2),
            NodeKind::Compound { children: (0..2000).map(|_| sq(0.0, 0.0, 100.0)).collect(), rule: craft_geom::FillRule::NonZero },
        )));
        let count = NestedCount::new(None);
        // The clip group draws the 2,000 squares as one path of four anchors each.
        let boundary_cost = 2000 * 4 + 1;
        let copy_cost = count.nodes(inner.repeated()).copies;
        let expanded_cost = inner.instances(None) * (copy_cost + 1) + boundary_cost + 2;
        assert_eq!(inner.in_all(&count).copies, expanded_cost, "the boundary and clip group are copied once per Repeater");
        let mut outer = RepeatSpec::grid(vec![Arc::new(Node::new(NodeId(3), NodeKind::Repeat(inner)))], 0.0, 0.0);
        if let RepeatKind::Grid { rows, cols, .. } = &mut outer.kind {
            (*rows, *cols) = (500, 500);
        }
        let kept = outer.instances(None);
        assert!(kept > 0);
        assert!(kept * expanded_cost <= MAX_REPEAT_COPIES, "the outer copies include the complex boundary");
    }

    #[test]
    fn a_compound_clip_costs_its_own_opacity_mask_and_not_its_members() {
        let mask = || Box::new(crate::OpacityMask::new(sq(0.0, 0.0, 100.0).as_ref().clone(), true));
        let cost = |on_member: bool, on_shape: bool| {
            let mut member = sq(0.0, 0.0, 100.0);
            if on_member {
                Arc::make_mut(&mut member).extras_mut().mask = Some(mask());
            }
            let kind = NodeKind::Compound { children: vec![member, sq(20.0, 20.0, 10.0)], rule: craft_geom::FillRule::EvenOdd };
            let mut boundary = Node::new(NodeId(2), kind);
            if on_shape {
                boundary.extras_mut().mask = Some(mask());
            }
            let mut r = repeater(true);
            r.source.pop();
            r.source.push(Arc::new(boundary));
            r.in_all(&NestedCount::new(None)).copies
        };
        let plain = cost(false, false);
        assert_eq!(cost(true, false), plain, "the clip leaves a member's mask out");
        assert_eq!(cost(false, true), plain + 5, "the clip keeps the mask of the compound path, a square");
    }

    #[test]
    fn a_clipped_repeater_reserves_its_boundary_before_keeping_copies() {
        let boundary = Arc::new(Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default()));
        // 999 squares of 5 units and 4 empty groups of 1: 5,000 units a copy, a whole divisor of the allowance.
        let source = (0..999).map(|_| sq(0.0, 0.0, 1.0)).chain((0..4).map(|_| Arc::new(Node::group(NodeId(3), vec![])))).collect();
        let mut r = RepeatSpec::repeater(source, boundary);
        if let RepeatKind::Repeater(g) = &mut r.kind {
            (g.extent_w, g.extent_h, g.space_x, g.space_y) = (1.0, 1.0, 0.0, 0.0);
        }
        let count = NestedCount::new(None);
        let per_copy = count.nodes(r.repeated()).copies + 1;
        assert_eq!(per_copy, 5000);
        assert!(r.count_from(&count) * per_copy > MAX_REPEAT_COPIES, "the copy allowance limits this Repeater: {}", r.count_from(&count));
        assert!(r.in_all(&count).copies <= MAX_REPEAT_COPIES, "{} copies with the clip", r.in_all(&count).copies);
        if let RepeatKind::Repeater(g) = &mut r.kind {
            g.clipped = false;
        }
        assert_eq!(r.kept(&count, count.nodes(r.repeated())), MAX_REPEAT_COPIES / per_copy, "the unclipped allowance is unchanged");
    }

    #[test]
    fn reflecting_overlapping_copies_preserves_their_paint_order() {
        for fixed_tile_count in [false, true] {
            for vertical_first in [false, true] {
                let mut r = repeater(false);
                if let RepeatKind::Repeater(g) = &mut r.kind {
                    g.content = 250.0;
                    g.space_x = -2.0;
                    g.space_y = -2.0;
                    g.fixed_tile_count = fixed_tile_count;
                    g.vertical_first = vertical_first;
                    g.shift_x = 25.0;
                    g.shift_y = 35.0;
                }
                let mirror = Affine::scale_non_uniform(1.0, -1.0);
                let mut expected = r.expand(None);
                assert!(expected.len() > 1);
                for copy in &mut expected {
                    copy.transform(mirror, false);
                }
                r.transform(mirror, false);
                let actual = r.expand(None);
                assert_eq!(actual.len(), expected.len());
                for (a, b) in actual.iter().zip(&expected) {
                    let a = a.geometric_bounds().unwrap();
                    let b = b.geometric_bounds().unwrap();
                    assert!(a.center().distance(b.center()) < 1e-6, "paint order: {a:?}, {b:?}");
                }
            }
        }
    }

    #[test]
    fn a_clipped_repeater_expands_to_its_boundary_clipping_the_copies() {
        let r = repeater(true);
        assert_eq!(r.repeated().len(), 1);
        assert_eq!(r.boundary().map(|b| b.id), Some(NodeId(2)));
        let out = r.expand(None);
        let [g] = out.as_slice() else { panic!("one clip group: {}", out.len()) };
        let NodeKind::Group { children, clip: true } = &g.kind else { panic!("a clip group") };
        let NodeKind::Path { clipping: true, .. } = &children[0].kind else { panic!("the boundary clips") };
        assert_eq!(children[0].appearance.fill_paint(), Paint::None, "the clipping path paints nothing");
        assert_eq!(children.len() - 1, r.instances(None));
        assert!(children.iter().all(|c| c.id == NodeId(0)));
        // The copies show the shape only: 12.5 point steps over 100 points, past both edges.
        assert!(r.instances(None) > 1);
        let b = r.bounds(None).unwrap();
        assert_eq!(b, Rect::new(0.0, 0.0, 100.0, 100.0), "clipped to the boundary");
    }

    /// The first instance alone keeps the source's ids, and a clipped Repeater's boundary clips it.
    #[test]
    fn the_first_instance_of_a_repeat_is_a_group_of_its_source() {
        let grid = RepeatSpec::grid(vec![sq(0.0, 0.0, 10.0), sq(20.0, 0.0, 5.0)], 0.0, 0.0);
        let NodeKind::Group { children, clip: false } = grid.first_instance() else { panic!("a plain group") };
        let placed = |art: &[Arc<Node>]| art.iter().map(|n| (n.id, n.geometric_bounds())).collect::<Vec<_>>();
        assert_eq!(placed(&children), placed(&grid.source));

        let clipped = repeater(true);
        let NodeKind::Group { children, clip: true } = clipped.first_instance() else { panic!("a clip group") };
        assert_eq!(children.iter().map(|c| (c.id, c.is_clipping_path())).collect::<Vec<_>>(), [(NodeId(2), true), (NodeId(1), false)]);
    }

    #[test]
    fn a_repeater_reserves_the_source_each_copy_places() {
        let pair = Arc::new(Node::group(NodeId(3), vec![sq(0.0, 0.0, 10.0), sq(0.0, 0.0, 5.0)]));
        let mut r = RepeatSpec::repeater(vec![sq(0.0, 0.0, 10.0), pair], sq(0.0, 0.0, 100.0));
        for selection in [SourceSelection::Together, SourceSelection::Cycle] {
            let RepeatKind::Repeater(grid) = &mut r.kind else { panic!("a Repeater") };
            grid.source_selection = selection;
            let reserved = Cell::new(0);
            let bounded = r.expand_bounded(None, false, |n| {
                reserved.set(n);
                true
            });
            let made: usize = bounded.unwrap().iter().map(Node::count_with_masks).sum();
            assert!(made > 0);
            assert_eq!(reserved.get(), made, "{selection:?}");
        }
    }

    #[test]
    fn a_compound_boundary_clips_with_the_geometry_the_layout_reads() {
        let mut r = repeater(true);
        let boundary = Arc::make_mut(r.source.last_mut().unwrap());
        let mut member = sq(0.0, 0.0, 100.0);
        Arc::make_mut(&mut member).appearance = Appearance::basic(Paint::None, pattern_paint("Member"), 4.0).into();
        boundary.kind = NodeKind::Compound { children: vec![member], rule: craft_geom::FillRule::EvenOdd };
        boundary.name = Some("Frame".into());
        let (path, rule, _) = crate::blend::node_path(r.boundary().unwrap()).unwrap();
        let out = r.expand(None);
        let [g] = out.as_slice() else { panic!("one clip group: {}", out.len()) };
        let NodeKind::Group { children, clip: true } = &g.kind else { panic!("a clip group") };
        let NodeKind::Path { path: clip, rule: clip_rule, clipping: true, .. } = &children[0].kind else {
            panic!("the compound boundary clips as one unpainted path")
        };
        assert_eq!(clip, &path, "the clip uses the member paths the layout reads");
        assert_eq!(*clip_rule, rule);
        assert_eq!(children[0].name.as_deref(), Some("Frame"), "the clip keeps the boundary's name");
        assert_eq!(children[0].appearance.fill_paint(), Paint::None);
        assert_eq!(children[0].appearance.stroke_paint(), Paint::None, "no member paint or effect reaches the clip");
        let reserved = Cell::new(0);
        let bounded = r.expand_bounded(None, false, |n| {
            reserved.set(n);
            true
        });
        let made: usize = bounded.unwrap().iter().map(Node::count_with_masks).sum();
        assert_eq!(reserved.get(), made, "the reservation counts the one clip path, not the compound's members");

        // Without Distorted, the reshaped outline replaces the boundary's paths and nothing else.
        let RepeatKind::Repeater(grid) = &mut r.kind else { panic!("a Repeater") };
        let outline = shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0));
        let distortion = crate::repeater::BoundaryDistortion { outline: Some((outline.clone(), craft_geom::FillRule::NonZero)), effects: vec![] };
        grid.boundary_distortion = Some(Box::new(distortion));
        let out = r.expand(None);
        let [g] = out.as_slice() else { panic!("one clip group") };
        let NodeKind::Group { children, clip: true } = &g.kind else { panic!("a clip group") };
        let NodeKind::Path { path: clip, clipping: true, .. } = &children[0].kind else { panic!("the reshaped outline clips") };
        assert_eq!(clip, &outline);
        assert_eq!(children[0].name.as_deref(), Some("Frame"), "the reshaped clip keeps the boundary's name");
        assert_eq!(children[0].appearance.fill_paint(), Paint::None);

        // A single path boundary keeps its live shape on the clip.
        let mut r = repeater(true);
        let live = Box::new(crate::LiveShape::Line { a: Point::ZERO, b: Point::new(100.0, 100.0) });
        if let NodeKind::Path { live: l, .. } = &mut Arc::make_mut(r.source.last_mut().unwrap()).kind {
            *l = Some(live.clone());
        }
        let out = r.expand(None);
        let [g] = out.as_slice() else { panic!("one clip group") };
        let NodeKind::Group { children, clip: true } = &g.kind else { panic!("a clip group") };
        let NodeKind::Path { live: kept, clipping: true, .. } = &children[0].kind else { panic!("the boundary clips") };
        assert_eq!(kept.as_ref(), Some(&live), "the expanded clip stays a live shape");
    }

    #[test]
    fn generated_nested_repeaters_keep_transformed_samples_with_stationary_patterns() {
        use crate::OpacityMask;
        use crate::repeater::BackdropSample;

        let sample = Arc::new(BackdropSample::new(1, 1, Affine::IDENTITY, vec![[0, 0, 0]]).unwrap());
        for placement in ["fill", "stroke", "compound", "mask", "disabled mask", "solid"] {
            let mut r = repeater(false);
            let boundary = Arc::make_mut(r.source.last_mut().unwrap());
            let patterned = Appearance::basic(pattern_paint("Backdrop"), Paint::None, 0.0);
            match placement {
                "fill" => boundary.appearance = patterned.into(),
                "stroke" => boundary.appearance = Appearance::basic(Paint::None, pattern_paint("Backdrop"), 1.0).into(),
                "compound" => {
                    let mut child = sq(0.0, 0.0, 100.0);
                    Arc::make_mut(&mut child).appearance = patterned.into();
                    boundary.kind = NodeKind::Compound { children: vec![child], rule: craft_geom::FillRule::NonZero };
                }
                "mask" | "disabled mask" => {
                    let mut art = sq(0.0, 0.0, 100.0);
                    Arc::make_mut(&mut art).appearance = patterned.into();
                    let mut mask = OpacityMask::new((*art).clone(), true);
                    mask.disabled = placement == "disabled mask";
                    boundary.extras_mut().mask = Some(Box::new(mask));
                }
                _ => {}
            }
            if let RepeatKind::Repeater(g) = &mut r.kind {
                g.backdrop.sample = Some(sample.clone());
            }
            let outer = RepeatSpec::grid(vec![Arc::new(Node::new(NodeId(3), NodeKind::Repeat(r)))], 10.0, 10.0);
            let transforms = outer.transforms(None);
            assert!(transforms.iter().any(|m| *m != Affine::IDENTITY));
            let copies = outer.expand(None);
            assert_eq!(copies.len(), transforms.len());
            for (copy, transform) in copies.iter().zip(transforms) {
                let [inner] = copy.children().unwrap().as_slice() else { panic!("one nested source") };
                let NodeKind::Repeat(r) = &inner.kind else { panic!("a nested Repeat") };
                let RepeatKind::Repeater(g) = &r.kind else { panic!("a Repeater") };
                let expected = BackdropSample::new(1, 1, transform, vec![[0, 0, 0]]).unwrap();
                assert_eq!(g.backdrop.sample.as_deref(), Some(&expected), "{placement}: generated copies retain their sampled pixels");
            }
        }
    }

    #[test]
    fn an_unclipped_repeater_expands_to_whole_copies() {
        let r = repeater(false);
        let out = r.expand(None);
        assert_eq!(out.len(), r.instances(None));
        assert!(out.iter().all(|c| matches!(c.kind, NodeKind::Group { clip: false, .. })));
        let b = r.bounds(None).unwrap();
        assert!(b.x0 >= -5.0 && b.x1 <= 105.0, "whole copies centered inside: {b:?}");
        assert_ne!(r.bounds(None), repeater(true).bounds(None), "unclipped copies are not cut at the edge");
    }

    #[test]
    fn a_clipped_repeater_with_one_small_copy_keeps_its_bounds_when_expanded() {
        let mut r = repeater(true);
        if let RepeatKind::Repeater(g) = &mut r.kind {
            (g.space_x, g.space_y) = (200.0, 200.0);
        }
        assert_eq!(r.instances(None), 1);
        let out = r.expand(None);
        let [g] = out.as_slice() else { panic!("one clip group") };
        let NodeKind::Group { children, clip: true } = &g.kind else { panic!("a clip group") };
        let boundary = children[0].geometric_bounds().unwrap();
        let copy = children[1].geometric_bounds().unwrap();
        assert_eq!(copy.center(), boundary.center());
        assert!(copy.width() < boundary.width() && copy.height() < boundary.height());
        assert_eq!(r.bounds(None), g.geometric_bounds());
    }

    #[test]
    fn repeater_review_nested_boundary_strokes_do_not_inflate_outer_bounds() {
        let inner = repeater(true);
        let mut outer = RepeatSpec::repeater(vec![Arc::new(Node::new(NodeId(30), NodeKind::Repeat(inner)))], sq(0.0, 0.0, 200.0));
        let before = Node::new(NodeId(40), NodeKind::Repeat(outer.clone())).visual_bounds();
        let NodeKind::Repeat(inner) = &mut Arc::make_mut(&mut outer.source[0]).kind else { panic!("repeat") };
        let last = inner.source.len() - 1;
        Arc::make_mut(&mut inner.source[last]).appearance =
            Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), 200.0).into();
        assert_eq!(Node::new(NodeId(40), NodeKind::Repeat(outer)).visual_bounds(), before);
    }

    #[test]
    fn repeater_review_nested_source_preserves_grid_frame_after_rotation() {
        let inner = RepeatSpec::repeater(vec![sq(0.0, 0.0, 5.0)], sq(0.0, 0.0, 20.0));
        let mut outer = RepeatSpec::repeater(vec![Arc::new(Node::new(NodeId(30), NodeKind::Repeat(inner)))], sq(0.0, 0.0, 100.0));
        outer.transform(Affine::rotate(std::f64::consts::FRAC_PI_4), false);
        let RepeatKind::Repeater(g) = &outer.kind else { panic!("repeat") };
        let b = outer.repeater_source(g, outer.source_bounds()).unwrap();
        assert!((b.width() - 20.0).abs() < 1e-8 && (b.height() - 20.0).abs() < 1e-8, "{b:?}");
    }

    #[test]
    fn repeater_review_empty_nested_grids_do_not_charge_visible_siblings() {
        let inner = RepeatSpec::repeater(vec![sq(0.0, 0.0, 0.0)], sq(0.0, 0.0, 100.0));
        assert_eq!(inner.in_all(&NestedCount::new(None)).instances, 0);
        let outer = RepeatSpec {
            kind: RepeatKind::Grid {
                rows: 10,
                cols: 10,
                h_spacing: 0.0,
                v_spacing: 0.0,
                grid_type: TileType::Grid,
                flip_rows: false,
                flip_cols: false,
            },
            source: vec![Arc::new(Node::new(NodeId(30), NodeKind::Repeat(inner))), sq(0.0, 0.0, 10.0)],
        };
        assert_eq!(outer.instances(None), 100);
        assert!(repeater(true).in_all(&NestedCount::new(None)).instances > 0);
    }

    #[test]
    fn repeater_review_budget_memo_reuses_valid_empty_and_invalid_layouts() {
        BUDGET_LAYOUTS.with(|n| n.set(0));
        let r = repeater(true);
        let count = NestedCount::new(None);
        let first = r.in_all(&count);
        let reads = BUDGET_LAYOUTS.with(|n| n.get());
        let again = r.in_all(&count);
        assert_eq!((first.instances, first.copies), (again.instances, again.copies));
        BUDGET_LAYOUTS.with(|n| assert_eq!(n.get(), reads));
        let empty = RepeatSpec::repeater(vec![sq(0.0, 0.0, 0.0)], sq(0.0, 0.0, 100.0));
        assert_eq!(empty.in_all(&count).instances, 0);
        let empty_reads = BUDGET_LAYOUTS.with(|n| n.get());
        assert_eq!(empty.in_all(&count).instances, 0);
        BUDGET_LAYOUTS.with(|n| assert_eq!(n.get(), empty_reads));
        let mut invalid = repeater(true);
        let RepeatKind::Repeater(g) = &mut invalid.kind else { panic!("a Repeater") };
        g.extent_w = f64::NAN;
        assert_eq!(invalid.in_all(&count).instances, 0);
        let invalid_reads = BUDGET_LAYOUTS.with(|n| n.get());
        assert_eq!(invalid.in_all(&count).instances, 0);
        assert_eq!(empty.in_all(&count).instances, 0);
        BUDGET_LAYOUTS.with(|n| assert_eq!(n.get(), invalid_reads));
        assert_eq!(r.in_all(&NestedCount::new(None)).instances, first.instances);
        BUDGET_LAYOUTS.with(|n| assert!(n.get() > invalid_reads));
        let nested = RepeatSpec::repeater(vec![Arc::new(Node::new(NodeId(31), NodeKind::Repeat(r.clone())))], sq(0.0, 0.0, 200.0));
        let doc = Document::new(500.0, 500.0);
        let with_doc = NestedCount::new(Some(&doc));
        let cost = nested.in_all(&with_doc);
        let reference = nested.in_all(&NestedCount::new(None));
        assert_eq!((cost.instances, cost.copies), (reference.instances, reference.copies));
        let reads = BUDGET_LAYOUTS.with(|n| n.get());
        assert_eq!(nested.in_all(&with_doc).instances, cost.instances);
        BUDGET_LAYOUTS.with(|n| assert_eq!(n.get(), reads));
    }

    #[test]
    fn repeater_review_empty_placements_do_not_charge_an_outer_grid() {
        for clipped in [false, true] {
            let boundary = Arc::new(Node::new(
                NodeId(20),
                NodeKind::Compound { children: vec![sq(0.0, 0.0, 1.0), sq(99.0, 99.0, 1.0)], rule: craft_geom::FillRule::NonZero },
            ));
            let mut empty = RepeatSpec::repeater(vec![sq(0.0, 0.0, 10.0)], boundary);
            let RepeatKind::Repeater(g) = &mut empty.kind else { panic!("a Repeater") };
            g.extent_w = 1.0;
            g.extent_h = 1.0;
            g.space_x = 199.0;
            g.space_y = 199.0;
            g.clipped = clipped;
            assert_eq!(empty.instances(None), 0, "no cell reaches either component");
            let outer = RepeatSpec::repeater(vec![Arc::new(Node::new(NodeId(30), NodeKind::Repeat(empty)))], sq(0.0, 0.0, 200.0));
            assert_eq!(outer.instances(None), 0);
            assert_eq!(outer.in_all(&NestedCount::new(None)).instances, 0);
        }
    }

    #[test]
    fn repeater_review_clipped_source_without_area_has_no_budget() {
        let clipped = Arc::new(Node::new(NodeId(20), NodeKind::Group { children: vec![sq(0.0, 0.0, 0.0), sq(0.0, 0.0, 10.0)], clip: true }));
        let r = RepeatSpec::repeater(vec![clipped], sq(0.0, 0.0, 100.0));
        assert_eq!(r.instances(None), 0);
        assert_eq!(r.in_all(&NestedCount::new(None)).instances, 0);
    }

    #[test]
    fn repeater_review_all_repeat_copy_groups_share_the_node_budget() {
        let mut source = sq(0.0, 0.0, 10.0);
        let NodeKind::Path { path, .. } = &mut Arc::make_mut(&mut source).kind else { panic!("a path") };
        let corners = path.subpaths[0].anchors.clone();
        path.subpaths[0].anchors = (0..48).map(|i| corners[i % corners.len()]).collect();
        let per_copy = path.anchor_count() + 2; // The path node and its copy group.
        let mut r = RepeatSpec::grid(vec![source], 0.0, 0.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut r.kind else { panic!("a grid") };
        (*rows, *cols) = (500, 500);
        let kept = r.instances(None);
        assert!(kept > 0 && kept < 500 * 500);
        assert!(kept * per_copy <= MAX_REPEAT_COPIES);
        assert!(r.in_all(&NestedCount::new(None)).copies >= kept * per_copy);
    }

    #[test]
    fn repeater_review_budget_counts_each_repeater_cell_group() {
        let r = repeater(false);
        let n = r.count();
        let art = NestedCount::new(None).nodes(r.repeated()).copies;
        let cost = r.in_all(&NestedCount::new(None));
        assert!(cost.copies >= n * (art + 1));
    }

    #[test]
    fn a_repeaters_visual_bounds_exclude_its_boundary_stroke() {
        let stroke = Paint::solid(vectorcraft_color::Color::BLACK);
        for clipped in [false, true] {
            let mut r = repeater(clipped);
            Arc::make_mut(&mut r.source[0]).appearance = Appearance::basic(Paint::None, stroke.clone(), 2.0).into();
            let last = r.source.len() - 1;
            Arc::make_mut(&mut r.source[last]).appearance = Appearance::basic(Paint::None, stroke.clone(), 80.0).into();
            let n = Node::new(NodeId(3), NodeKind::Repeat(r.clone()));
            let with_boundary_stroke = n.visual_bounds().unwrap();
            let geometric = n.geometric_bounds().unwrap();
            assert!(with_boundary_stroke.width() > geometric.width(), "the shape's stroke still counts");
            Arc::make_mut(&mut r.source[last]).appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
            let unpainted = Node::new(NodeId(3), NodeKind::Repeat(r));
            assert_eq!(Some(with_boundary_stroke), unpainted.visual_bounds(), "the boundary's stroke does not count");
        }
    }

    #[test]
    fn a_repeater_scales_and_turns_with_its_transform() {
        let mut r = repeater(true);
        r.transform(Affine::rotate(30f64.to_radians()) * Affine::scale(2.0), false);
        let RepeatKind::Repeater(g) = &r.kind else { panic!("a repeater") };
        assert!((g.extent_w - 20.0).abs() < 1e-9 && (g.space_x - 5.0).abs() < 1e-9);
        assert!((g.angle - 30.0).abs() < 1e-9, "{}", g.angle);
        assert_eq!(r.boundary().and_then(|b| b.geometric_bounds()).map(|b| b.width() > 150.0), Some(true));
    }

    #[test]
    fn automatic_guide_spacing_measures_tangent_artwork_thickness() {
        use crate::repeater::RepeaterGeometry;

        let source = Rect::new(7.0, 13.0, 107.0, 23.0);
        let art = Arc::new(Node::path(NodeId(1), shapes::rectangle(source), Appearance::default()));
        let mut r = RepeatSpec::repeater(vec![art], sq(0.0, 0.0, 190.0));
        let geometries = [RepeaterGeometry::OffsetPath, RepeaterGeometry::Waves, RepeaterGeometry::ZigZag];
        for (geometry, angle) in geometries.into_iter().flat_map(|geometry| [0.0, 90.0].map(|angle| (geometry, angle))) {
            let RepeatKind::Repeater(grid) = &mut r.kind else { panic!("a Repeater") };
            grid.geometry = geometry;
            grid.angle = angle;
            grid.clipped = false;
            grid.path_options.rotate_by_path = true;
            grid.path_options.fixed_count = 1;
            grid.path_options.amplitude = 0.0;
            grid.path_options.fixed_segment_gap = false;
            let gap = grid.path_options.gap;
            let copies = r.transforms(None);
            assert!(copies.len() > 2, "geometry={geometry:?}, angle={angle}");
            for pair in copies.windows(2) {
                let step = (pair[1] * source.center()).distance(pair[0] * source.center());
                assert!((step - (source.height() + gap)).abs() < 1e-8, "geometry={geometry:?}, angle={angle}, step={step}");
            }

            for xf in [Affine::translate((30.0, 15.0)) * Affine::rotate(0.37), Affine::scale_non_uniform(-1.0, 1.0)] {
                let mut moved = r.clone();
                moved.transform(xf, false);
                let moved_copies = moved.transforms(None);
                assert_eq!(moved_copies.len(), copies.len());
                for (before, after) in copies.iter().zip(moved_copies) {
                    for p in [source.center(), source.origin()] {
                        assert!((after * (xf * p)).distance(xf * (*before * p)) < 1e-8);
                    }
                }
            }
        }
    }

    #[test]
    fn automatic_radial_spacing_measures_tangent_artwork_thickness() {
        use crate::repeater::RepeaterGeometry;

        let source = Rect::new(7.0, 13.0, 107.0, 23.0);
        let art = Arc::new(Node::path(NodeId(1), shapes::rectangle(source), Appearance::default()));
        let mut r = RepeatSpec::repeater(vec![art], sq(0.0, 0.0, 200.0));
        let center = Point::new(100.0, 100.0);
        let mut radii_at = |angle| {
            let RepeatKind::Repeater(grid) = &mut r.kind else { panic!("a Repeater") };
            grid.geometry = RepeaterGeometry::Concentric;
            grid.angle = angle;
            grid.clipped = false;
            grid.path_options.fixed_count = 4;
            grid.path_options.fixed_segment_gap = false;
            grid.path_options.rotate_by_path = true;
            grid.radial_options.gap = 10.0;
            grid.radial_options.inner_radius = 1.0;
            r.transforms(None).iter().map(|copy| (*copy * source.center()).distance(center)).collect::<Vec<_>>()
        };
        let straight = radii_at(0.0);
        let turned = radii_at(90.0);
        assert!(straight.len() > 10);
        assert_eq!(straight.len(), turned.len());
        assert!(straight.iter().zip(turned).all(|(a, b)| (a - b).abs() < 1e-7));
    }

    /// Turning a whole Repeater turns each copy once: the copies are those of the Repeater before,
    /// turned.
    #[test]
    fn turning_a_repeater_turns_its_copies_as_expanding_first_would() {
        let about = |m: Affine| Affine::translate((50.0, 50.0)) * m * Affine::translate((-50.0, -50.0));
        // Turns and reflections at different grid angles, and a stretch along the grid's axes.
        for (angle, m) in [
            (10.0, about(Affine::rotate(25f64.to_radians()))),
            (0.0, about(Affine::scale_non_uniform(2.0, 0.5))),
            (0.0, about(Affine::scale_non_uniform(-1.0, 1.0))),
            (0.0, about(Affine::scale_non_uniform(1.0, -1.0))),
            (10.0, about(Affine::scale_non_uniform(1.0, -1.0))),
        ] {
            for fixed_tile_count in [false, true] {
                transformed_copies_match(angle, m, fixed_tile_count);
            }
        }
    }

    fn transformed_copies_match(angle: f64, m: Affine, fixed_tile_count: bool) {
        let mut r = repeater(false);
        r.source.insert(1, sq(12.0, 2.0, 3.0));
        if let RepeatKind::Repeater(g) = &mut r.kind {
            g.flips.rows_horizontal = true;
            g.flips.columns_vertical = true;
            g.angle = angle;
            g.fixed_tile_count = fixed_tile_count;
            (g.shift_x, g.shift_y) = (25.0, 35.0);
            // Fixed grids have four rows and columns at zero degrees, covering even-count parity.
            // Otherwise 13 point steps keep every cell center clear of the boundary's edges.
            let space = if fixed_tile_count { 15.0 } else { 3.0 };
            (g.space_x, g.space_y) = (space, space);
        }
        let before: Vec<Node> = r.expand(None);
        let mut turned = r.clone();
        turned.transform(m, false);
        let after = turned.expand(None);
        assert_eq!(before.len(), after.len());
        assert!(before.len() > 4);
        // Compare the placed geometry as well as the paint order checked by the overlapping-copy test.
        let mut remaining = after;
        for b in &before {
            let mut b = b.clone();
            b.transform(m, false);
            let pb = b.geometric_bounds().unwrap();
            let at = remaining.iter().position(|a| a.geometric_bounds().unwrap().center().distance(pb.center()) < 1e-6);
            let a = remaining.swap_remove(at.expect("a copy at the transformed center"));
            let pa = a.geometric_bounds().unwrap();
            for (x, y) in [(pb.x0, pa.x0), (pb.y0, pa.y0), (pb.x1, pa.x1), (pb.y1, pa.y1)] {
                assert!((x - y).abs() < 1e-6, "{pb:?} {pa:?}");
            }
            // Asymmetric source art also checks the source reflection and alternate flips.
            for (b, a) in b.children().unwrap().iter().zip(a.children().unwrap()) {
                let (pb, pa) = (b.geometric_bounds().unwrap(), a.geometric_bounds().unwrap());
                for (x, y) in [(pb.x0, pa.x0), (pb.y0, pa.y0), (pb.x1, pa.x1), (pb.y1, pa.y1)] {
                    assert!((x - y).abs() < 1e-6, "{pb:?} {pa:?}");
                }
            }
        }
    }

    #[test]
    fn repeater_layout_reuses_supplied_source_bounds_in_the_identity_frame() {
        let r = repeater(false);
        // A caller has already measured the source. The layout must use that measurement,
        // including its center and fit, rather than reading the source nodes again.
        let source = Rect::new(20.0, 30.0, 60.0, 50.0);
        let RepeatKind::Repeater(grid) = &r.kind else { panic!("a repeater") };
        let (path, rule, _) = crate::blend::node_path(r.boundary().unwrap()).unwrap();
        let expected = crate::repeater::repeater_transforms(grid, source, &path.to_bezpath(), rule);
        assert!(!expected.is_empty());
        assert_eq!(r.laid_out(Some(source)), expected);
        assert_eq!(r.transforms_from(None, Some(source)), expected);
        assert!(r.laid_out(None).is_empty());
    }

    #[test]
    fn repeater_document_bounds_measure_the_authored_symbol_art() {
        let mut doc = Document::new(100.0, 100.0);
        let artwork = Rect::new(-50.0, -5.0, 50.0, 5.0);
        let art = Arc::new(Node::path(NodeId(1), shapes::rectangle(artwork), Appearance::default_art()));
        doc.symbols.push(crate::Symbol { name: "Wide".into(), art, dynamic: false });
        let symbol = Arc::new(Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Wide".into(), xf: Affine::translate((50.0, 50.0)) }));
        let mut spec = RepeatSpec::repeater(vec![symbol], sq(0.0, 0.0, 100.0));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.clipped = false;
        let symbols = doc.symbol_boxes();
        let expanded = spec.expand(Some(&doc)).iter().filter_map(|copy| copy.geometric_bounds_with(&symbols)).reduce(|a, b| a.union(b));
        let expanded = expanded.expect("expanded copies");
        let measured = spec.bounds(Some(&doc)).expect("measured copies");
        assert!(measured.inflate(1e-9, 1e-9).contains_rect(expanded), "{measured:?} holds the expanded art's {expanded:?}");
    }

    #[test]
    fn outer_repeater_fits_the_authored_art_in_a_nested_template() {
        use crate::repeater_template::{RepeaterTemplate, TemplateArea};

        let mut doc = Document::new(100.0, 100.0);
        let artwork = Rect::new(0.0, 0.0, 40.0, 5.0);
        let art = Arc::new(Node::path(NodeId(1), shapes::rectangle(artwork), Appearance::default_art()));
        doc.symbols.push(crate::Symbol { name: "Wide".into(), art, dynamic: false });
        let symbol = Arc::new(Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Wide".into(), xf: Affine::IDENTITY }));
        let mut inner = RepeatSpec::repeater(vec![symbol], sq(0.0, 0.0, 6.0));
        let RepeatKind::Repeater(grid) = &mut inner.kind else { panic!("a Repeater") };
        grid.geometry = RepeaterGeometry::Template;
        grid.clipped = false;
        grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "Wide".into(), bounds: Rect::new(0.0, 0.0, 40.0, 10.0) }]).map(Box::new);

        let inner = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(inner)));
        let source = inner.geometric_bounds_with(&doc.symbol_boxes()).unwrap();
        assert!((source.width() - artwork.width()).abs() < 1e-9);
        let group = Arc::new(Node::group(NodeId(4), vec![inner]));
        let mut outer = RepeatSpec::repeater(vec![group], sq(0.0, 0.0, 80.0));
        let RepeatKind::Repeater(grid) = &mut outer.kind else { panic!("a Repeater") };
        grid.extent_w = 20.0;
        grid.extent_h = 20.0;
        grid.space_x = 0.0;
        grid.space_y = 0.0;
        grid.clipped = false;

        let placements = outer.transforms(Some(&doc));
        let copies = outer.expand(Some(&doc));
        assert!(!copies.is_empty());
        assert_eq!(copies.len(), placements.len());
        let symbols = doc.symbol_boxes();
        for (copy, transform) in copies.iter().zip(placements) {
            let drawn = copy.geometric_bounds_with(&symbols).unwrap();
            let fitted = transform.transform_rect_bbox(source);
            assert!((fitted.width() - 20.0).abs() < 1e-9, "{fitted:?}");
            assert!((drawn.width() - fitted.width()).abs() < 1e-9, "{drawn:?} {fitted:?}");
        }
    }

    #[test]
    fn nested_template_bounds_reuse_each_measured_source() {
        use crate::repeater_template::{RepeaterTemplate, TemplateArea};

        let width = 10.0;
        let bounds = Rect::new(0.0, 0.0, width, width);
        let mut source = sq(0.0, 0.0, width);
        Arc::make_mut(&mut source).name = Some("Tile".into());
        let template = RepeaterTemplate::new(vec![TemplateArea { name: "Tile".into(), bounds }]).unwrap();
        let depth = 8;
        for id in 0..depth {
            let grid = RepeaterGrid {
                geometry: RepeaterGeometry::Template,
                template: Some(Box::new(template.clone())),
                clipped: false,
                ..RepeaterGrid::for_source(bounds)
            };
            let spec = RepeatSpec { kind: RepeatKind::Repeater(Box::new(grid)), source: vec![source, sq(0.0, 0.0, width)] };
            let mut node = Node::new(NodeId(100 + id), NodeKind::Repeat(spec));
            node.name = Some("Tile".into());
            source = Arc::new(node);
        }
        let doc = Document::new(100.0, 100.0);
        SOURCE_LAYOUTS.with(|n| n.set(0));
        assert_eq!(source.geometric_bounds_with(&doc.symbol_boxes()), Some(bounds));
        let layouts = SOURCE_LAYOUTS.with(|n| n.get());
        assert!(layouts <= (depth * (depth + 1) / 2) as usize, "{layouts} nested layouts");
    }

    #[test]
    fn nested_repeaters_lay_out_each_source_once() {
        let mut source = sq(0.0, 0.0, 10.0);
        for depth in 1..=6 {
            let r = RepeatSpec {
                kind: RepeatKind::Repeater(Box::new(RepeaterGrid {
                    extent_w: 10.0,
                    extent_h: 10.0,
                    space_x: 0.0,
                    space_y: 0.0,
                    fixed_tile_count: true,
                    ..RepeaterGrid::for_source(Rect::new(0.0, 0.0, 10.0, 10.0))
                })),
                source: vec![source, sq(0.0, 0.0, 20.0)],
            };
            SOURCE_LAYOUTS.with(|n| n.set(0));
            assert_eq!(r.in_all(&NestedCount::new(None)).instances, 4usize.pow(depth));
            SOURCE_LAYOUTS.with(|n| assert_eq!(n.get(), depth as usize, "budget counts share each nested layout"));
            SOURCE_LAYOUTS.with(|n| n.set(0));
            assert_eq!(r.instances(None), 4);
            SOURCE_LAYOUTS.with(|n| assert_eq!(n.get(), depth as usize));
            SOURCE_LAYOUTS.with(|n| n.set(0));
            assert_eq!(r.bounds(None), Some(Rect::new(0.0, 0.0, 20.0, 20.0)));
            SOURCE_LAYOUTS.with(|n| assert_eq!(n.get(), depth as usize));
            source = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(r)));
        }

        let mut source = sq(0.0, 0.0, 10.0);
        for depth in 1..=6 {
            let r = RepeatSpec {
                kind: RepeatKind::Repeater(Box::new(RepeaterGrid {
                    angle: depth as f64 * 7.0,
                    extent_w: 10.0,
                    extent_h: 10.0,
                    space_x: 0.0,
                    space_y: 0.0,
                    fixed_tile_count: true,
                    ..RepeaterGrid::for_source(Rect::new(0.0, 0.0, 10.0, 10.0))
                })),
                source: vec![source, sq(0.0, 0.0, 20.0)],
            };
            SOURCE_LAYOUTS.with(|n| n.set(0));
            assert!(r.instances(None) > 0);
            SOURCE_LAYOUTS.with(|n| assert_eq!(n.get(), depth as usize));
            SOURCE_LAYOUTS.with(|n| n.set(0));
            assert!(r.bounds(None).is_some());
            SOURCE_LAYOUTS.with(|n| assert_eq!(n.get(), depth as usize));
            // A group also checks for live Repeats below the repeated node itself.
            let repeat = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(r)));
            source = Arc::new(Node::group(NodeId(4), vec![repeat]));
        }
    }

    #[test]
    fn repeater_review_unclipped_nested_layout_work_is_linear() {
        for wrapper in 0..4 {
            for rotated in [false, true] {
                let mut source = sq(0.0, 0.0, 10.0);
                for depth in 1..=5 {
                    let r = RepeatSpec {
                        kind: RepeatKind::Repeater(Box::new(RepeaterGrid {
                            clipped: false,
                            angle: if rotated { depth as f64 * 7.0 } else { 0.0 },
                            extent_w: 10.0,
                            extent_h: 10.0,
                            space_x: 0.0,
                            space_y: 0.0,
                            fixed_tile_count: true,
                            ..RepeaterGrid::for_source(Rect::new(0.0, 0.0, 10.0, 10.0))
                        })),
                        source: vec![source, sq(0.0, 0.0, 20.0)],
                    };
                    for entry in 0..4 {
                        SOURCE_LAYOUTS.with(|n| n.set(0));
                        BUDGET_LAYOUTS.with(|n| n.set(0));
                        match entry {
                            0 => assert!(r.bounds(None).is_some()),
                            1 => assert!(r.in_all(&NestedCount::new(None)).instances > 0),
                            2 => assert!(Node::new(NodeId(7), NodeKind::Repeat(r.clone())).geometric_bounds().is_some()),
                            _ => {
                                let doc = Document::new(100.0, 100.0);
                                assert!(!r.transforms(Some(&doc)).is_empty());
                            }
                        }
                        let layouts = SOURCE_LAYOUTS.with(|n| n.get()) + BUDGET_LAYOUTS.with(|n| n.get());
                        let limit = if entry == 3 { 3 * depth } else { 2 * depth };
                        assert!(layouts <= limit, "wrapper={wrapper}, depth={depth}, rotated={rotated}, entry={entry}: {layouts} layouts");
                    }
                    let children = vec![Arc::new(Node::new(NodeId(3), NodeKind::Repeat(r)))];
                    let kind = match wrapper {
                        0 => NodeKind::Group { children, clip: false },
                        1 => NodeKind::Blend { children, spec: Box::default() },
                        2 => NodeKind::Compound { children, rule: craft_geom::FillRule::NonZero },
                        _ => NodeKind::Intertwine { children },
                    };
                    source = Arc::new(Node::new(NodeId(4), kind));
                }
            }
        }
    }

    #[test]
    fn repeater_review_blend_spine_and_empty_layouts_share_memo() {
        for state in 0..3 {
            let mut inner = repeater(false);
            if state == 1 {
                inner.source[0] = sq(0.0, 0.0, 0.0);
            } else if state == 2 {
                let RepeatKind::Repeater(g) = &mut inner.kind else { panic!("repeater") };
                g.extent_w = f64::NAN;
            }
            for with_spine in [false, true] {
                let spine = with_spine.then(|| shapes::rectangle(Rect::new(-200.0, -100.0, 200.0, 100.0)));
                let blend = Arc::new(Node::new(
                    NodeId(50),
                    NodeKind::Blend {
                        children: vec![Arc::new(Node::new(NodeId(51), NodeKind::Repeat(inner.clone())))],
                        spec: Box::new(crate::live::BlendSpec { spine: spine.clone(), ..Default::default() }),
                    },
                ));
                let outer = RepeatSpec::repeater(vec![blend.clone()], sq(0.0, 0.0, 500.0));
                let count = NestedCount::new(None);
                SOURCE_LAYOUTS.with(|n| n.set(0));
                let (bounds, interrupted) = outer.budget_source_bounds(&count);
                assert!(!interrupted);
                let grid = RepeaterGrid { angle: 23.0, ..RepeaterGrid::for_source(Rect::new(0.0, 0.0, 10.0, 10.0)) };
                let frame_bounds = outer.source_in_frame(&grid, bounds, &count).unwrap();
                let cost = count.nodes(outer.repeated());
                SOURCE_LAYOUTS.with(|n| assert_eq!(n.get(), 1, "state={state}, spine={with_spine}"));
                assert_eq!(bounds, blend.geometric_bounds());
                assert_eq!(bounds.is_some(), state == 0 || with_spine);
                assert_eq!(cost.instances > 0, state == 0);
                if let Some(mut spine) = spine {
                    spine.transform(grid.source_frame());
                    assert!(frame_bounds.unwrap().contains_rect(spine.bounds().unwrap()));
                } else {
                    assert_eq!(frame_bounds.is_some(), state == 0);
                }
            }
        }
    }

    #[test]
    fn repeater_review_document_budget_can_restore_placements() {
        let mut doc = Document::new(1000.0, 1000.0);
        let mut art = RepeatSpec::grid(vec![sq(0.0, 0.0, 1.0)], 0.0, 0.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut art.kind else { panic!("grid") };
        *rows = 500;
        *cols = 500;
        doc.symbols.push(crate::Symbol { dynamic: false, name: "busy".into(), art: Arc::new(Node::new(NodeId(40), NodeKind::Repeat(art))) });
        let symbol = Arc::new(Node::new(NodeId(41), NodeKind::SymbolInstance { symbol: "busy".into(), xf: Affine::IDENTITY }));
        for clipped in [false, true] {
            let mut inner = repeater(clipped);
            inner.source = vec![symbol.clone(), symbol.clone(), sq(0.0, 0.0, 100.0)];
            assert!(inner.instances(None) > 0);
            assert_eq!(inner.instances(Some(&doc)), 0);
            let source = vec![Arc::new(Node::new(NodeId(42), NodeKind::Repeat(inner))), sq(0.0, 0.0, 10.0)];
            let mut grid = RepeatSpec::grid(source.clone(), 0.0, 0.0);
            let RepeatKind::Grid { rows, cols, .. } = &mut grid.kind else { panic!("grid") };
            *rows = 100;
            *cols = 100;
            let mut fill = RepeatSpec::repeater(source, sq(0.0, 0.0, 1000.0));
            let RepeatKind::Repeater(g) = &mut fill.kind else { panic!("repeater") };
            g.clipped = false;
            g.extent_w = 10.0;
            g.extent_h = 10.0;
            g.space_x = 0.0;
            g.space_y = 0.0;
            for outer in [grid, fill] {
                let placements = outer.transforms(Some(&doc));
                assert!(placements.len() > outer.transforms(None).len());
                assert_eq!(placements.len(), outer.instances(Some(&doc)));
                assert_eq!(placements.len(), outer.in_all(&NestedCount::new(Some(&doc))).instances);
                assert_eq!(placements.len(), outer.expand(Some(&doc)).len());
                assert!(outer.bounds(Some(&doc)).is_some());
            }
        }
    }

    #[test]
    fn repeater_review_unclipped_nested_frame_and_empty_cache() {
        let mut inner = repeater(false);
        let RepeatKind::Repeater(g) = &mut inner.kind else { panic!("repeater") };
        // Keep cell centers clear of the boundary edges, as in the transform regression above.
        g.space_x = 3.0;
        g.space_y = 3.0;
        let mut outer = RepeatSpec::repeater(vec![Arc::new(Node::new(NodeId(30), NodeKind::Repeat(inner)))], sq(0.0, 0.0, 200.0));
        let RepeatKind::Repeater(g) = &outer.kind else { panic!("repeater") };
        let before = outer.repeater_source(g, outer.source_bounds()).unwrap();
        outer.transform(Affine::rotate(std::f64::consts::FRAC_PI_4), false);
        let RepeatKind::Repeater(g) = &outer.kind else { panic!("repeater") };
        let after = outer.repeater_source(g, outer.source_bounds()).unwrap();
        assert!((before.width() - after.width()).abs() < 1e-8, "{before:?} {after:?}");
        assert!((before.height() - after.height()).abs() < 1e-8, "{before:?} {after:?}");

        for invalid in [false, true] {
            let mut empty = repeater(false);
            if invalid {
                let RepeatKind::Repeater(g) = &mut empty.kind else { panic!("repeater") };
                g.extent_w = f64::NAN;
            } else {
                empty.source[0] = sq(0.0, 0.0, 0.0);
            }
            let count = NestedCount::new(None);
            assert_eq!(empty.measured_layout(&count).placement_count, 0);
            assert_eq!(empty.measured_layout(&count).bounds, None);
            SOURCE_LAYOUTS.with(|n| n.set(0));
            assert_eq!(empty.measured_layout(&count).placement_count, 0);
            assert_eq!(empty.in_all(&count).instances, 0);
            SOURCE_LAYOUTS.with(|n| assert_eq!(n.get(), 0, "empty and failed layouts stay cached"));
        }
    }

    #[test]
    fn a_repeater_round_trips_through_json() {
        let n = Node::new(NodeId(5), NodeKind::Repeat(repeater(true)));
        let s = serde_json::to_string(&n).unwrap();
        assert!(s.contains(r#""type":"repeater""#), "{s}");
        assert_eq!(serde_json::from_str::<Node>(&s).unwrap(), n);
    }

    #[test]
    fn a_repeater_without_a_path_boundary_draws_nothing() {
        let mut r = repeater(true);
        let last = r.source.len() - 1;
        r.source[last] = Arc::new(Node::group(NodeId(3), vec![sq(0.0, 0.0, 100.0)]));
        assert!(r.expand(None).is_empty());
        assert_eq!(r.instances(None), 0);
        assert_eq!(r.bounds(None), None);
    }
    #[test]
    fn copies_move_unlinked_and_linked_masks() {
        for linked in [false, true] {
            let mut r = repeater(false);
            let source = Arc::make_mut(&mut r.source[0]);
            let mut mask = crate::OpacityMask::new(source.clone(), true);
            mask.linked = linked;
            source.extras_mut().mask = Some(Box::new(mask));
            let copies = r.expand(None);
            assert!(copies.len() > 1);
            for copy in copies {
                let n = &copy.children().unwrap()[0];
                let mask = n.extras().mask.as_ref().unwrap();
                assert_eq!(mask.linked, linked);
                assert_eq!(mask.art.geometric_bounds(), n.geometric_bounds());
            }
        }
    }

    #[test]
    fn sampled_color_replaces_type_path_paints() {
        use crate::{CharStyle, TextKind, TextObject};

        let original = Paint::solid(vectorcraft_color::Color::BLACK);
        let sampled = Paint::solid(vectorcraft_color::Color::WHITE);
        let frame = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
        let mut text = TextObject::point(Point::ZERO, "Type", CharStyle::default());
        text.kind = TextKind::Area { frame };
        text.type_path_paint = Some(Box::new(Appearance::basic(original.clone(), Paint::None, 0.0)));
        let source = Node::new(NodeId(5), NodeKind::Text(Box::new(text)));
        let mut copy = source.clone();
        color_repeat_copy(&mut copy, &sampled);

        let path = copy.type_path_shape().unwrap();
        assert_eq!(path.appearance.fill_paint(), sampled);
        assert!(path.appearance.stroke_paint().is_none());
        assert_eq!(source.type_path_shape().unwrap().appearance.fill_paint(), original);
    }

    #[test]
    fn colorizes_resolved_gradient_symbol() {
        let mut doc = Document::new(100.0, 100.0);
        let mut art = (*sq(0.0, 0.0, 10.0)).clone();
        art.appearance.set_fill(Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default()))));
        doc.symbols.push(crate::Symbol { name: "Tone".into(), art: Arc::new(art.clone()), dynamic: false });
        let mut instance = Node::new(NodeId(99), NodeKind::SymbolInstance { symbol: "Tone".into(), xf: Affine::IDENTITY });
        let paint = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        instance.appearance.set_fill(paint.clone());
        let ordinary = crate::symbol_overrides::instance_art(&art, &instance);
        assert!(matches!(ordinary.appearance.fill_paint(), Paint::Gradient(_)));
        instance.appearance.set_fill(Paint::None);
        color_repeat_copy(&mut instance, &paint);
        assert!(crate::swatches::node_paints(&instance).any(|p| p == &paint));
        let mut repainted = instance.clone();
        let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
        for p in crate::swatches::node_paints_mut(&mut repainted) {
            if *p == paint {
                *p = green.clone();
            }
        }
        assert_eq!(crate::symbol_overrides::instance_art(&art, &repainted).appearance.fill_paint(), green);
        crate::inks::visit_node_colors(&mut repainted, &mut |color, _, _, _| *color = Color::BLACK);
        assert_eq!(crate::symbol_overrides::instance_art(&art, &repainted).appearance.fill_paint(), Paint::solid(Color::BLACK));
        let placed = crate::symbol_overrides::instance_art(&art, &instance);
        assert_eq!(placed.appearance.fill_paint(), paint);
        // Generated symbol colors survive saving expanded copies.
        let reopened: Node = serde_json::from_value(serde_json::to_value(&instance).unwrap()).unwrap();
        assert_eq!(crate::symbol_overrides::instance_art(&art, &reopened).appearance.fill_paint(), paint);
        let mut nested = Node::group(NodeId(100), vec![Arc::new(instance.clone())]);
        color_repeat_copy(&mut nested, &paint);
        assert_eq!(nested.children().unwrap()[0].extras().repeater_color.as_deref(), Some(&paint));
        assert!(matches!(doc.symbols[0].art.appearance.fill_paint(), Paint::Gradient(_)));
    }

    #[test]
    fn sampled_symbol_stroke_updates_its_retained_plate_paint() {
        let mut instance = Node::new(NodeId(99), NodeKind::SymbolInstance { symbol: "Tone".into(), xf: Affine::IDENTITY });
        let sampled = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        color_repeat_copy(&mut instance, &sampled);
        let original_plate = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        for (visible, paint, retained, expected) in [
            (true, Paint::solid(Color::BLACK), Some(&original_plate), Some(&sampled)),
            (true, Paint::solid(Color::BLACK), None, None),
            (false, Paint::solid(Color::BLACK), Some(&original_plate), Some(&original_plate)),
            (true, Paint::None, Some(&original_plate), Some(&original_plate)),
        ] {
            let mut art = (*sq(0.0, 0.0, 10.0)).clone();
            let mut stroke = crate::StrokeLayer::new(paint.clone(), 1.0);
            stroke.brush = Some("Pen".into());
            stroke.visible = visible;
            stroke.plate_source = retained.cloned().map(Box::new);
            art.appearance.items.push(AppearanceItem::Stroke(stroke));

            let placed = crate::symbol_overrides::instance_art(&art, &instance);
            let AppearanceItem::Stroke(stroke) = placed.appearance.items.last().unwrap() else { panic!("expected sampled stroke") };
            assert_eq!(stroke.plate_source.as_deref(), expected);
            if paint.is_none() {
                assert!(stroke.paint.is_none());
            } else if visible {
                assert_eq!(stroke.paint, sampled);
            }
        }
    }

    /// On a print plate, a sampled symbol's brushed strokes keep the sampled paint from before the
    /// plate separated it, and so do the symbols nested in its art.
    #[test]
    fn plate_separated_sampled_symbol_keeps_its_source_paint_for_brushes() {
        let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let coverage = Paint::solid(Color::Gray { k: 0.0 });
        let mut instance = Node::new(NodeId(99), NodeKind::SymbolInstance { symbol: "Tone".into(), xf: Affine::IDENTITY });
        instance.extras_mut().repeater_color = Some(Box::new(coverage.clone()));
        instance.extras_mut().plate_repeater_color = Some(Box::new(cyan.clone()));
        let mut stroked = (*sq(0.0, 0.0, 10.0)).clone();
        let mut stroke = crate::StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        stroke.brush = Some("Pen".into());
        stroke.plate_source = Some(Box::new(Paint::solid(Color::BLACK)));
        stroked.appearance.items.push(AppearanceItem::Stroke(stroke));
        let nested = Node::new(NodeId(98), NodeKind::SymbolInstance { symbol: "Inner".into(), xf: Affine::IDENTITY });
        let art = Node::group(NodeId(97), vec![Arc::new(stroked), Arc::new(nested)]);

        let placed = crate::symbol_overrides::instance_art(&art, &instance);
        let children = placed.children().unwrap_or_else(|| panic!("the art stays a group"));
        let AppearanceItem::Stroke(stroke) = children[0].appearance.items.last().unwrap() else { panic!("expected the brushed stroke") };
        assert_eq!(stroke.paint, coverage);
        assert_eq!(stroke.plate_source.as_deref(), Some(&cyan));
        assert_eq!(children[1].extras().repeater_color.as_deref(), Some(&coverage));
        assert_eq!(children[1].extras().plate_repeater_color.as_deref(), Some(&cyan));
    }

    #[test]
    fn tone_rotation_follows_uneven_stretch() {
        let mut r = repeater(false);
        if let RepeatKind::Repeater(g) = &mut r.kind {
            g.backdrop.rotate_by_tone = true;
            g.backdrop.tone_rotation = 90.0;
            g.backdrop.sample = Some(Arc::new(crate::repeater::BackdropSample::new(1, 1, Affine::scale(100.0), vec![[0; 3]]).unwrap()));
        }
        let stretch = Affine::scale_non_uniform(2.0, 1.0);
        let mut expected = r.expand(None);
        for copy in &mut expected {
            copy.transform(stretch, false);
        }
        r.transform(stretch, false);
        r = serde_json::from_value(serde_json::to_value(&r).unwrap()).unwrap();
        let actual = r.expand(None);
        assert_eq!(actual.len(), expected.len());
        for (a, b) in actual.iter().zip(expected) {
            let (a, b) = (a.geometric_bounds().unwrap(), b.geometric_bounds().unwrap());
            assert!(a.origin().distance(b.origin()) < 1e-6 && (a.size().to_vec2() - b.size().to_vec2()).hypot() < 1e-6, "{a:?} {b:?}");
        }
    }

    #[test]
    fn copy_rotation_follows_a_turn_mirror_or_uneven_scale_of_the_whole_repeater() {
        // The turned triangle's bounds track the whole Repeater's turn, mirror or uneven scale.
        let triangle = craft_geom::kurbo::BezPath::from_vec(vec![
            craft_geom::kurbo::PathEl::MoveTo(Point::new(0.0, 0.0)),
            craft_geom::kurbo::PathEl::LineTo(Point::new(20.0, 0.0)),
            craft_geom::kurbo::PathEl::LineTo(Point::new(0.0, 10.0)),
            craft_geom::kurbo::PathEl::ClosePath,
        ]);
        let source = Arc::new(Node::path(NodeId(1), craft_geom::PathData::from_bezpath(&triangle), Appearance::default()));
        let boundary = Arc::new(Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art()));
        for xf in
            [Affine::scale_non_uniform(-1.0, 1.0), Affine::scale_non_uniform(1.0, -1.0), Affine::rotate(0.7), Affine::scale_non_uniform(2.0, 1.0)]
        {
            let mut r = RepeatSpec::repeater(vec![source.clone()], boundary.clone());
            if let RepeatKind::Repeater(g) = &mut r.kind {
                g.clipped = false;
                g.copy_rotation = 30.0;
            }
            let mut expected = r.expand(None);
            assert!(expected.len() > 1, "{xf:?}");
            for copy in &mut expected {
                copy.transform(xf, false);
            }
            r.transform(xf, false);
            r = serde_json::from_value(serde_json::to_value(&r).unwrap()).unwrap();
            let actual = r.expand(None);
            assert_eq!(actual.len(), expected.len(), "{xf:?}");
            let bounds = |nodes: &[Node]| nodes.iter().map(|n| n.geometric_bounds().unwrap()).collect::<Vec<_>>();
            let (mut actual, expected) = (bounds(&actual), bounds(&expected));
            // A mirror reverses the order in which the rows are drawn, so each expected copy is matched
            // with a copy at the same place.
            for b in &expected {
                let same = |a: &Rect| a.origin().distance(b.origin()) < 1e-6 && (a.size().to_vec2() - b.size().to_vec2()).hypot() < 1e-6;
                let found = actual.iter().position(same);
                assert!(found.is_some(), "{xf:?}: no copy matches {b:?} in {actual:?}");
                actual.swap_remove(found.unwrap_or_default());
            }
        }
    }
}
