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

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, FillRule, Point, Rect, Vec2};
use serde::{Deserialize, Serialize};
use vectorcraft_color::{Color, Paint};

use crate::appearance::AppearanceItem;
use crate::node::{Node, NodeId, NodeKind};
use crate::repeater::{RepeatInstance, RepeaterGeometry, RepeaterGrid};
use crate::repeater_sources::SourceSelection;
use crate::repeater_template::{NamedTile, template_name};
use crate::{Document, SymbolBoxes};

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
}

impl PatternDef {
    /// A pattern of `art` whose tile is the art's bounds.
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
        }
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
    /// Re-derive the tile from the art (Size Tile to Art).
    pub fn fit_tile_to_art(&mut self) {
        if let Some(b) = crate::live::nodes_bounds(&self.art) {
            self.tile = Rect::new(b.x0 - self.h_spacing / 2.0, b.y0 - self.v_spacing / 2.0, b.x1 + self.h_spacing / 2.0, b.y1 + self.v_spacing / 2.0);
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
        let Some((boxes, ranges)) = self.covering_ranges(region) else {
            return vec![];
        };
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
    /// The boxes (pattern space, relative to an instance's offset) [`Self::offsets_covering`]
    /// tests against `region`, with the index ranges `(i0, i1, j0, j1)` it walks for each, or
    /// `None` where it places nothing.
    fn covering_ranges(&self, region: Rect) -> Option<(Vec<Rect>, Vec<IndexRange>)> {
        let (w, h) = (self.width(), self.height());
        let origin = self.tile.origin().to_vec2();
        // An instance is counted where the box round its art and its tile reaches the region: the
        // art's own box can fall short of what the art paints (effects, symbol instances measured
        // without their symbols), and the box round both reaches farther.
        // Art that lies more than a tile's size from its tile (images in the tiles of some .ai
        // files come in thousands of points away) is counted where its own box or the tile
        // reaches the region, each apart: the box round both would count every position in
        // between, thousands of instances whose art lies far outside the region. There, what
        // paints outside both boxes isn't counted.
        let tile = self.tile - origin;
        let boxes = match self.art_bounds().map(|b| b - origin) {
            Some(art) if near(art, tile.inflate(w, h)) => vec![art.union(tile)],
            Some(art) => vec![art, tile],
            None => vec![tile],
        };
        let (sx, sy) = self.tile_type.steps(w, h);
        // Shifts of brick/hex rows or columns are < one tile.
        // A region whose tile indices do not fit in integers (or are not finite) gives none, as does
        // one with no positions, or whose walk would visit more than 250,000 positions for any box
        // or for all boxes together (positions both boxes' ranges hold count once). Ranges are
        // inclusive: `i0..=i1` is `i1 - i0 + 1` columns.
        let index = |v: f64| (v.abs() < 9.0e18).then_some(v as i64);
        let mut ranges: Vec<IndexRange> = Vec::with_capacity(boxes.len());
        let mut total = 0i64;
        for ab in &boxes {
            let (Some(i0), Some(i1), Some(j0), Some(j1)) = (
                index(((region.x0 - ab.x1 - w) / sx).floor()),
                index(((region.x1 - ab.x0 + w) / sx).ceil()),
                index(((region.y0 - ab.y1 - h) / sy).floor()),
                index(((region.y1 - ab.y0 + h) / sy).ceil()),
            ) else {
                return None;
            };
            let (i0, i1, j0, j1) = (i0 - 1, i1 + 1, j0 - 1, j1 + 1);
            let span = |a: i64, b: i64| b.saturating_sub(a).saturating_add(1).max(0);
            let (ni, nj) = (span(i0, i1), span(j0, j1));
            // Each box is checked alone first: counts that saturate would cancel in the total.
            if i1 <= i0 || j1 <= j0 || ni.saturating_mul(nj) > 250_000 {
                return None;
            }
            let shared: i64 = ranges.iter().map(|r| span(i0.max(r.0), i1.min(r.1)).saturating_mul(span(j0.max(r.2), j1.min(r.3)))).sum();
            total = total.saturating_add(ni.saturating_mul(nj)).saturating_sub(shared);
            ranges.push((i0, i1, j0, j1));
        }
        (total <= 250_000).then_some((boxes, ranges))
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
    /// `paint_xf` (pattern space → document), fresh-id-less (id 0). Used by exporters and Distort
    /// Pattern Fills; Expand uses [`Self::instances_in_with`].
    pub fn instances_in(&self, paint_xf: Affine, region: Rect) -> Vec<Node> {
        self.instances_in_with(paint_xf, region, false)
    }
    /// [`Self::instances_in`], each instance placed with `scaling` (what scales with `paint_xf`
    /// besides geometry).
    pub fn instances_in_with(&self, paint_xf: Affine, region: Rect, scaling: impl Into<crate::node::Scaling>) -> Vec<Node> {
        let scaling = scaling.into();
        let inv = paint_xf.inverse();
        let pr = inv.transform_rect_bbox(region);
        let mut out = vec![];
        for o in self.offsets_covering(pr) {
            let m = paint_xf * self.instance_xf(o);
            for a in &self.art {
                let mut n = (**a).clone();
                place_art(&mut n, m, scaling);
                zero_ids(&mut n);
                out.push(n);
            }
        }
        out
    }
}

/// Transform pattern art `n` by `m` with `scaling`, as a pattern places its art: the opacity masks
/// in it move with it, unlinked ones included (the canvas draws a tile's art and masks together).
pub fn place_art(n: &mut Node, m: Affine, scaling: impl Into<crate::node::Scaling>) {
    let scaling = scaling.into();
    n.transform(m, scaling);
    place_unlinked_masks(n, m, scaling);
}

/// Transform the art of the unlinked opacity masks of `n` and its descendants by `m`, the masks
/// inside mask art included.
fn place_unlinked_masks(n: &mut Node, m: Affine, scaling: crate::node::Scaling) {
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        let linked = mask.linked;
        let art = Arc::make_mut(&mut mask.art);
        // A linked mask's art moved with `n`; an unlinked one's moves here.
        if !linked {
            art.transform(m, scaling);
        }
        place_unlinked_masks(art, m, scaling);
    }
    for c in n.children_mut().into_iter().flatten() {
        place_unlinked_masks(Arc::make_mut(c), m, scaling);
    }
}

/// Change the visible paints of a generated copy without adding a fill or stroke.
fn color_repeat_copy(node: &mut Node, color: &Paint) {
    if matches!(node.kind, NodeKind::SymbolInstance { .. }) {
        node.appearance.set_fill(color.clone());
        if let Some(fill) = node.appearance.fill_mut() {
            fill.visible = true;
            fill.opacity = 1.0;
            fill.source_inks = None;
        }
        return;
    }
    let colorize = |paint: &mut Paint, inks: &mut crate::PaintSources| {
        if !paint.is_none() {
            *paint = color.clone();
            *inks = None;
        }
    };
    if !node.appearance.items.is_empty() {
        for item in &mut node.appearance.items {
            match item {
                AppearanceItem::Fill(fill) => colorize(&mut fill.paint, &mut fill.source_inks),
                AppearanceItem::Stroke(stroke) => colorize(&mut stroke.paint, &mut stroke.source_inks),
            }
        }
    }
    if let NodeKind::Text(text) = &mut node.kind {
        for run in &mut text.runs {
            colorize(&mut run.style.fill, &mut run.style.fill_source_inks);
            colorize(&mut run.style.stroke, &mut run.style.stroke_source_inks);
        }
    }
    if let NodeKind::Mesh(mesh) = &mut node.kind {
        for point in &mut mesh.points {
            point.set_paint(color);
        }
    }
    if let Some(children) = node.children_mut() {
        for child in children {
            color_repeat_copy(Arc::make_mut(child), color);
        }
    }
}

fn zero_ids(n: &mut Node) {
    n.id = NodeId(0);
    if let Some(ch) = n.children_mut() {
        for c in ch.iter_mut() {
            zero_ids(Arc::make_mut(c));
        }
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

/// Does `n` (not its children) paint any fill/stroke with pattern `name` (any pattern for `None`)?
pub fn uses_pattern(n: &Node, name: Option<&str>) -> bool {
    n.appearance.items.iter().any(|it| {
        let p = match it {
            AppearanceItem::Fill(f) => &f.paint,
            AppearanceItem::Stroke(s) => &s.paint,
        };
        matches!(p, Paint::Pattern { pattern, .. } if name.is_none_or(|nm| nm == pattern))
    })
}

/// Transform Patterns without Transform Objects: `m` moves the pattern tiles of `n` and of
/// everything inside it, and the art stays where it is. A generated art object keeps the move, so
/// its art drawn again has its tiles moved too.
pub fn transform_patterns_only(n: &mut Node, m: Affine) {
    transform_pattern_paints(n, m);
    if let Some(g) = n.extras_if_any().and_then(|e| e.generated.as_deref_mut()) {
        g.pattern_transform = m * g.pattern_transform;
    }
    for c in n.children_mut().into_iter().flatten() {
        transform_patterns_only(Arc::make_mut(c), m);
    }
}

/// Apply `m` to the pattern placement of every pattern paint of `n` (Transform Patterns).
pub fn transform_pattern_paints(n: &mut Node, m: Affine) {
    // Without pattern paints there is nothing to change: don't copy the shared appearance.
    let patterned = |it: &AppearanceItem| {
        matches!(it, AppearanceItem::Fill(f) if matches!(f.paint, Paint::Pattern { .. }))
            || matches!(it, AppearanceItem::Stroke(s) if matches!(s.paint, Paint::Pattern { .. }))
    };
    if !n.appearance.items.iter().any(patterned) {
        return;
    }
    for it in n.appearance.items.iter_mut() {
        let p = match it {
            AppearanceItem::Fill(f) => &mut f.paint,
            AppearanceItem::Stroke(s) => &mut s.paint,
        };
        if let Paint::Pattern { xf, .. } = p {
            *xf = m * *xf;
        }
    }
}

// =====================================================================================
// Repeat
// =====================================================================================

/// The arrangement of a Repeat object.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
    fn count(&self) -> usize {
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

/// Most instances a Repeat makes in all, those of the Repeats nested in its source included: as
/// many as one 500 × 500 grid, the budget [`PatternDef::offsets_covering`] also keeps.
const MAX_REPEAT_INSTANCES: usize = 250_000;

/// Most nodes and anchors a Repeat copies in all, those of the Repeats nested in its source and
/// of the opacity masks in it included: each instance copies the whole source, so a large source
/// keeps fewer instances than [`MAX_REPEAT_INSTANCES`] allows (a 500 × 500 grid of a shape of up
/// to 39 anchors keeps them all).
const MAX_REPEAT_COPIES: usize = 10_000_000;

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
    /// Geometry and placements shared by bounds, frame measurement, and budget walks.
    layouts: RefCell<HashMap<usize, Arc<RepeatLayout>>>,
}

impl<'a> NestedCount<'a> {
    fn new(doc: Option<&'a Document>) -> Self {
        let geometry_counts = doc.map(|_| Box::new(Self::new(None)));
        Self {
            doc,
            symbols: RefCell::default(),
            repeat_costs: RefCell::default(),
            geometry_counts,
            template_symbols: None,
            layouts: RefCell::default(),
        }
    }

    fn with_template_symbols(mut self, symbols: Option<&'a SymbolBoxes<'a>>) -> Self {
        if let Some(geometry) = &mut self.geometry_counts {
            geometry.template_symbols = symbols;
        } else {
            self.template_symbols = symbols;
        }
        self
    }

    fn geometry(&self) -> &Self {
        self.geometry_counts.as_deref().unwrap_or(self)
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

/// Reflection across the line through `c` with direction angle `deg`.
pub fn reflect_about(c: Point, deg: f64) -> Affine {
    let t = (2.0 * deg).to_radians();
    let (s2, c2) = t.sin_cos();
    Affine::translate(c.to_vec2()) * Affine::new([c2, s2, s2, -c2, 0.0, 0.0]) * Affine::translate(-c.to_vec2())
}

/// Instance transforms of a repeat (source space → document), in paint order. Gives none for a
/// Repeater, whose transforms come from [`RepeatSpec::transforms`].
pub fn repeat_transforms(kind: &RepeatKind, source_bounds: Option<Rect>) -> Vec<Affine> {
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
            let mut v: Vec<Affine> = (0..n)
                .map(|k| {
                    let a = (start_angle + step * k as f64).to_radians();
                    Affine::translate(center.to_vec2()) * Affine::rotate(a) * Affine::translate(-center.to_vec2()) * pre
                })
                .collect();
            if *reverse_overlap {
                v.reverse();
            }
            v
        }
        RepeatKind::Grid { h_spacing, v_spacing, rows, cols, grid_type, flip_rows, flip_cols } => {
            let (w, h) = ((b.width() + h_spacing).max(1e-3), (b.height() + v_spacing).max(1e-3));
            let mut v = vec![];
            for j in 0..(*rows).clamp(1, 500) as i64 {
                for i in 0..(*cols).clamp(1, 500) as i64 {
                    let o = tile_offset(*grid_type, w, h, i, j);
                    let c = b.center();
                    let mut flip = Affine::IDENTITY;
                    if *flip_cols && i % 2 == 1 {
                        flip = reflect_about(c, 90.0) * flip;
                    }
                    if *flip_rows && j % 2 == 1 {
                        flip = reflect_about(c, 0.0) * flip;
                    }
                    v.push(Affine::translate(o) * flip);
                }
            }
            v
        }
        RepeatKind::Mirror { angle, center } => vec![Affine::IDENTITY, reflect_about(*center, *angle)],
        // A Repeater's copies depend on its boundary: [`RepeatSpec::transforms`] lays them out.
        RepeatKind::Repeater(_) => vec![],
    }
}

struct RepeatLayout {
    /// Placements before copy-cost limits; document-aware costs can allow more copies.
    placements: Vec<Affine>,
    bounds: Option<Rect>,
    /// Bounds in this Repeat's measurement frame, retained for an enclosing Repeater.
    frame_bounds: Option<Rect>,
    frame_to_doc: Affine,
    /// The fitted boxes of an unclipped Template, with their transforms to document space.
    template_footprints: Vec<(Affine, Rect)>,
}

struct TemplateSources<'a> {
    tiles: Vec<NamedTile<'a>>,
    /// Maps the measured source coordinates back to the original artwork.
    to_document: Affine,
}

impl TemplateSources<'_> {
    fn footprint(&self, instance: &RepeatInstance) -> Option<(Affine, Rect)> {
        let bounds = self.tiles.get(instance.source?)?.bounds;
        Some((instance.transform * self.to_document, bounds))
    }
}

struct SourceChoices<'a> {
    grid: &'a RepeaterGrid,
    anchor: Point,
    bounds: Vec<Option<Rect>>,
}

impl<'a> SourceChoices<'a> {
    fn new(grid: &'a RepeaterGrid, source: Rect, bounds: Vec<Option<Rect>>) -> Self {
        Self { grid, anchor: grid.source_frame().inverse() * source.center(), bounds }
    }

    fn place(&self, instance: &RepeatInstance) -> (Affine, Option<usize>) {
        if instance.source.is_some() {
            return (instance.transform, instance.source);
        }
        let grid = self.grid;
        let tone =
            if grid.source_selection == SourceSelection::Backdrop { grid.backdrop_luminance_at(instance.transform * self.anchor) } else { None };
        let source = grid.source_selection.index(self.bounds.len(), instance.ordinal, u64::from(grid.source_seed), tone);
        let centered = source
            .and_then(|index| self.bounds[index])
            .map(|bounds| instance.transform * Affine::translate(self.anchor - bounds.center()))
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

impl RepeatSpec {
    /// The art each instance copies: the whole source, except a Repeater's boundary.
    pub fn repeated(&self) -> &[Arc<Node>] {
        match self.kind {
            RepeatKind::Repeater(_) => &self.source[..self.source.len().saturating_sub(1)],
            _ => &self.source,
        }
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

    fn layout_outline(&self, grid: &RepeaterGrid) -> Option<(craft_geom::PathData, FillRule)> {
        if !grid.distorted
            && let Some(distortion) = &grid.boundary_distortion
        {
            return distortion.outline.clone();
        }
        let (path, rule, _) = crate::blend::node_path(self.boundary()?)?;
        Some((path, rule))
    }

    fn clipping_bounds(&self, grid: &RepeaterGrid) -> Option<Rect> {
        if !grid.distorted
            && let Some(distortion) = &grid.boundary_distortion
        {
            return distortion.outline.as_ref()?.0.bounds();
        }
        self.boundary()?.geometric_bounds()
    }
    pub fn source_bounds(&self) -> Option<Rect> {
        self.budget_source_bounds(&NestedCount::new(None))
    }
    /// Where the instances go, counting toward the budget the Repeats in the art of the symbols
    /// of `doc` that instances in the source show (none without a document).
    pub fn transforms(&self, doc: Option<&Document>) -> Vec<Affine> {
        let symbols = doc.map(Document::symbol_boxes);
        self.transforms_in(&NestedCount::new(doc).with_template_symbols(symbols.as_ref()))
    }

    fn transforms_in(&self, count: &NestedCount) -> Vec<Affine> {
        let mut transforms = self.measured_layout(count.geometry()).placements.clone();
        transforms.truncate(self.kept(count.nodes(self.repeated())));
        transforms
    }
    /// A Repeater's grid frame: grid coordinates, with the center cell at the origin, to the
    /// document ([`crate::repeater::grid_frame`]). None for the other kinds, and for a boundary
    /// that is not a path or compound path or has no area.
    pub fn repeater_frame(&self) -> Option<Affine> {
        let RepeatKind::Repeater(grid) = &self.kind else { return None };
        let (path, rule) = self.layout_outline(grid)?;
        crate::repeater::grid_frame(grid, &path.to_bezpath(), rule).map(|(frame, _)| frame)
    }
    /// Source geometry measured in the Repeater's source frame. Clipped nested Repeaters use their
    /// boundary geometry directly, avoiding a second bounding box around document bounds.
    #[cfg(test)]
    fn repeater_source(&self, grid: &RepeaterGrid, bounds: Option<Rect>) -> Option<Rect> {
        self.source_in_frame(grid, bounds, &NestedCount::new(None))
    }
    fn source_in_frame(&self, grid: &RepeaterGrid, bounds: Option<Rect>, count: &NestedCount) -> Option<Rect> {
        bounds?;
        let m = grid.source_frame();
        if m == Affine::IDENTITY {
            return bounds;
        }
        self.repeated().iter().fold(None, |acc, n| craft_geom::union_opt(acc, Self::node_in_frame(n, m, count, false)))
    }

    fn layout_source(&self, bounds: Option<Rect>, count: &NestedCount) -> Option<Rect> {
        match &self.kind {
            RepeatKind::Repeater(grid) => self.source_in_frame(grid, bounds, count),
            _ => bounds,
        }
    }

    fn node_in_frame(n: &Node, m: Affine, count: &NestedCount, template_source: bool) -> Option<Rect> {
        match &n.kind {
            NodeKind::Repeat(r) if matches!(&r.kind, RepeatKind::Repeater(g) if g.clipped) => {
                let RepeatKind::Repeater(grid) = &r.kind else { return None };
                let (path, rule) = r.layout_outline(grid)?;
                let path = path.to_bezpath();
                if !crate::repeater::boundary_has_area(&path, rule) || r.in_all(count).instances == 0 {
                    return None;
                }
                use craft_geom::kurbo::Shape;
                Some((m * path).bounding_box())
            }
            // Reuse the measured box instead of restarting layout on a transformed clone.
            NodeKind::Repeat(r) => {
                let layout = r.measured_layout(count);
                if !layout.template_footprints.is_empty() {
                    return layout
                        .template_footprints
                        .iter()
                        .fold(None, |acc, &(transform, bounds)| craft_geom::union_opt(acc, Some((m * transform).transform_rect_bbox(bounds))));
                }
                layout.frame_bounds.map(|b| (m * layout.frame_to_doc).transform_rect_bbox(b))
            }
            NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. } | NodeKind::Compound { .. } | NodeKind::Intertwine { .. } => n
                .editing_children()
                .iter()
                .filter(|c| c.visible || !n.is_layer())
                .fold(None, |acc, c| craft_geom::union_opt(acc, Self::node_in_frame(c, m, count, template_source))),
            NodeKind::Blend { children, spec } => {
                let children = children.iter().fold(None, |acc, c| craft_geom::union_opt(acc, Self::node_in_frame(c, m, count, template_source)));
                let spine = spec.spine.as_ref().and_then(|s| {
                    let mut s = s.clone();
                    s.transform(m);
                    s.bounds()
                });
                craft_geom::union_opt(children, spine)
            }
            _ => {
                let symbols = if template_source { count.template_symbols } else { None };
                if m == Affine::IDENTITY {
                    n.geometric(symbols)
                } else {
                    let mut local = n.clone();
                    local.transform(m, false);
                    local.geometric(symbols)
                }
            }
        }
    }
    /// Source bounds for a budget walk. A nested Repeat contributes only when its cached
    /// layout actually places copies, including the limits of its own nested art.
    fn budget_source_bounds(&self, count: &NestedCount) -> Option<Rect> {
        self.repeated().iter().fold(None, |acc, n| craft_geom::union_opt(acc, Self::budget_node_bounds(n, count)))
    }

    fn budget_node_bounds(n: &Node, count: &NestedCount) -> Option<Rect> {
        match &n.kind {
            NodeKind::Repeat(r) => r.measured_layout(count).bounds,
            NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. } | NodeKind::Compound { .. } | NodeKind::Intertwine { .. } => n
                .editing_children()
                .iter()
                .filter(|c| c.visible || !n.is_layer())
                .fold(None, |acc, n| craft_geom::union_opt(acc, Self::budget_node_bounds(n, count))),
            NodeKind::Blend { children, spec } => {
                let children = children.iter().fold(None, |acc, c| craft_geom::union_opt(acc, Self::budget_node_bounds(c, count)));
                craft_geom::union_opt(children, spec.spine.as_ref().and_then(|s| s.bounds()))
            }
            _ => n.geometric_bounds(),
        }
    }
    pub(crate) fn template_layout(&self) -> bool {
        matches!(&self.kind, RepeatKind::Repeater(grid) if grid.geometry == RepeaterGeometry::Template)
    }

    fn template_sources(&self, count: &NestedCount) -> Option<TemplateSources<'_>> {
        let RepeatKind::Repeater(grid) = &self.kind else { return None };
        if grid.geometry != RepeaterGeometry::Template {
            return None;
        }
        let frame = grid.source_frame();
        let Some(template) = grid.template.as_deref().filter(|_| frame.is_finite()) else {
            return Some(TemplateSources { tiles: Vec::new(), to_document: Affine::IDENTITY });
        };
        let names: HashSet<_> = template.areas().iter().map(|area| area.name.as_str()).collect();
        let tiles = self
            .repeated()
            .iter()
            .map(|node| {
                let name = template_name(node).filter(|name| names.contains(name)).unwrap_or_default();
                let bounds = if name.is_empty() {
                    None
                } else {
                    // Use the same cached placements when the named source is another Repeater.
                    Self::node_in_frame(node, frame, count, true)
                };
                NamedTile { name, bounds: bounds.filter(|b| b.width() > 0.0 && b.height() > 0.0).unwrap_or(Rect::ZERO) }
            })
            .collect();
        Some(TemplateSources { tiles, to_document: frame.inverse() })
    }

    /// Whether the source, boundary, and options produce finite copy transforms within the work limit.
    pub fn repeater_fit_valid(&self) -> bool {
        self.repeater_fit_valid_in(None)
    }

    /// The same check with the actual art of symbols available for Template placement.
    pub fn repeater_fit_valid_with_doc(&self, doc: &Document) -> bool {
        self.repeater_fit_valid_in(Some(&doc.symbol_boxes()))
    }

    fn repeater_fit_valid_in(&self, symbols: Option<&SymbolBoxes<'_>>) -> bool {
        let RepeatKind::Repeater(grid) = &self.kind else { return true };
        let count = NestedCount::new(None).with_template_symbols(symbols);
        let sources = self.template_sources(&count);
        let bounds = if sources.is_none() { self.budget_source_bounds(&count) } else { None };
        self.repeater_instances(grid, self.layout_source(bounds, &count), sources.as_ref()).is_some()
    }

    fn repeater_instances(
        &self,
        grid: &RepeaterGrid,
        source: Option<Rect>,
        template_sources: Option<&TemplateSources<'_>>,
    ) -> Option<Vec<RepeatInstance>> {
        let (path, rule) = self.layout_outline(grid)?;
        if let Some(sources) = template_sources {
            let source = sources.tiles.iter().map(|source| source.bounds).reduce(|a, b| a.union(b))?;
            return crate::repeater::checked_repeater_instances_with_sources(grid, source, &path.to_bezpath(), rule, &sources.tiles);
        }
        crate::repeater::checked_repeater_instances(grid, source?, &path.to_bezpath(), rule)
    }
    /// The transforms the options make for a source measuring `bounds`, before the budget. A
    /// Repeater measures its shapes in its source frame instead.
    #[cfg(test)]
    fn laid_out(&self, bounds: Option<Rect>) -> Vec<Affine> {
        self.laid_out_in(bounds, &NestedCount::new(None))
    }
    #[cfg(test)]
    fn laid_out_in(&self, bounds: Option<Rect>, count: &NestedCount) -> Vec<Affine> {
        let sources = self.template_sources(count);
        self.placed_in(self.layout_source(bounds, count), sources.as_ref()).into_iter().map(|instance| instance.transform).collect()
    }

    fn placed_in(&self, source: Option<Rect>, template_sources: Option<&TemplateSources<'_>>) -> Vec<RepeatInstance> {
        match &self.kind {
            RepeatKind::Repeater(grid) => {
                #[cfg(test)]
                tests::SOURCE_LAYOUTS.with(|n| n.set(n.get() + 1));
                self.repeater_instances(grid, source, template_sources).unwrap_or_default()
            }
            kind => repeat_transforms(kind, source)
                .into_iter()
                .enumerate()
                .map(|(ordinal, transform)| RepeatInstance { transform, color: None, ordinal: ordinal as u64, source: None })
                .collect(),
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
        let geometry = count.geometry();
        let sources = self.template_sources(geometry);
        let bounds = if doc.is_some() && sources.is_none() { self.budget_source_bounds(geometry) } else { bounds };
        self.instances_in(self.layout_source(bounds, geometry), &count, sources.as_ref())
    }

    fn instances_in(&self, source: Option<Rect>, count: &NestedCount, template_sources: Option<&TemplateSources<'_>>) -> Vec<RepeatInstance> {
        let mut v = self.placed_in(source, template_sources);
        // Each instance draws the Repeats in the source again, so nested ones multiply (a 500 × 500
        // grid of one is 62.5 billion instances): keep the first that fit the budget.
        // Charge a Template copy for the whole source, including artwork it may not select.
        v.truncate(self.kept(count.nodes(self.repeated())));
        v
    }

    fn individual_grid(&self) -> Option<&RepeaterGrid> {
        let RepeatKind::Repeater(grid) = &self.kind else { return None };
        (grid.geometry != RepeaterGeometry::Template && grid.source_selection != SourceSelection::Together && self.repeated().len() >= 2)
            .then_some(grid)
    }

    fn source_choices(&self, source: Option<Rect>, count: &NestedCount, symbols: Option<&SymbolBoxes<'_>>) -> Option<SourceChoices<'_>> {
        let grid = self.individual_grid()?;
        Some(SourceChoices::new(grid, source?, self.individual_bounds(count, symbols)))
    }

    fn individual_bounds(&self, count: &NestedCount, symbols: Option<&SymbolBoxes<'_>>) -> Vec<Option<Rect>> {
        self.repeated()
            .iter()
            .map(|node| match symbols {
                Some(symbols) => node.geometric_bounds_with(symbols),
                None => Self::budget_node_bounds(node, count),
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
                self.measured_layout(count.geometry()).placements.len()
            }
            _ => self.kind.count(),
        }
    }
    /// How many of its instances this Repeat keeps when its source costs `nested`, plus one
    /// group per instance: as many as fit
    /// in [`MAX_REPEAT_INSTANCES`] and [`MAX_REPEAT_COPIES`], at least one (a Repeater keeps none
    /// when its options make none).
    fn kept(&self, nested: Cost) -> usize {
        let floor = usize::from(!matches!(self.kind, RepeatKind::Repeater(_)));
        self.kind.count().min(MAX_REPEAT_INSTANCES / nested.instances.max(1)).min(MAX_REPEAT_COPIES / nested.copies.saturating_add(1)).max(floor)
    }
    /// How many instances this Repeat draws ([`Self::transforms`] for `doc`): as many as its
    /// options make, fewer when the Repeats in its source would take it past
    /// [`MAX_REPEAT_INSTANCES`], or the copies of its source past [`MAX_REPEAT_COPIES`].
    pub fn instances(&self, doc: Option<&Document>) -> usize {
        let symbols = doc.map(Document::symbol_boxes);
        let count = NestedCount::new(doc).with_template_symbols(symbols.as_ref());
        match self.kind {
            RepeatKind::Repeater(_) => self.measured_layout(count.geometry()).placements.len().min(self.kept(count.nodes(self.repeated()))),
            _ => self.kept(count.nodes(self.repeated())).min(self.kind.count()),
        }
    }

    /// Instances made and nodes copied in all, those of the Repeats nested in the source included.
    fn in_all(&self, count: &NestedCount) -> Cost {
        let key = self as *const Self as usize;
        if let Some(cost) = count.repeat_costs.borrow().get(&key).copied() {
            return cost;
        }
        let nested = count.nodes(self.repeated());
        let kept = self.kept(nested).min(self.count_from(count));
        let mut cost = Cost {
            instances: kept.saturating_mul(nested.instances.max(1)),
            copies: kept.saturating_mul(nested.copies.saturating_add(1)).saturating_add(1),
        };
        if kept > 0
            && matches!(&self.kind, RepeatKind::Repeater(g) if g.clipped)
            && let Some(boundary) = self.boundary()
        {
            cost = cost.plus(count.nodes(std::slice::from_ref(boundary))).plus(Cost { instances: 0, copies: 1 });
        }
        count.repeat_costs.borrow_mut().insert(key, cost);
        cost
    }
    /// One copy of the repeated art placed by `m` (ids 0).
    fn copy(&self, instance: RepeatInstance) -> Node {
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
                n.transform(instance.transform, false);
                if let Some(paint) = &paint {
                    color_repeat_copy(&mut n, paint);
                }
                zero_ids(&mut n);
                Arc::new(n)
            })
            .collect();
        Node::group(NodeId(0), children)
    }
    /// Evaluated instances: one group of the (transformed) source per instance (ids 0), as many
    /// as [`Self::transforms`] keeps for `doc`. A clipped Repeater gives one clip group instead:
    /// its boundary, unpainted, clipping the copies.
    pub fn expand(&self, doc: Option<&Document>) -> Vec<Node> {
        let symbols = doc.map(Document::symbol_boxes);
        let count = NestedCount::new(doc).with_template_symbols(symbols.as_ref());
        let templates = self.template_sources(count.geometry());
        let bounds = if templates.is_none() { self.budget_source_bounds(count.geometry()) } else { None };
        let source = self.layout_source(bounds, count.geometry());
        let mut placements = self.instances_in(source, &count, templates.as_ref());
        if !placements.is_empty()
            && let Some(choices) = self.source_choices(source, count.geometry(), symbols.as_ref())
        {
            for instance in &mut placements {
                (instance.transform, instance.source) = choices.place(instance);
            }
        }
        let copies: Vec<Node> = placements.into_iter().map(|instance| self.copy(instance)).collect();
        let mut art = match (&self.kind, self.boundary()) {
            (RepeatKind::Repeater(g), Some(b)) if g.clipped && !copies.is_empty() => {
                let mut clip = if !g.distorted
                    && let Some((path, rule)) = g.boundary_distortion.as_ref().and_then(|d| d.outline.clone())
                {
                    let kind = NodeKind::Path { path, rule, live: None, clipping: true, guide: false };
                    Node::new(NodeId(0), kind)
                } else {
                    (**b).clone()
                };
                zero_ids(&mut clip);
                clip.appearance = crate::Appearance::basic(Paint::None, Paint::None, 0.0).into();
                if let NodeKind::Path { clipping, .. } = &mut clip.kind {
                    *clipping = true;
                }
                let children = std::iter::once(clip).chain(copies).map(Arc::new).collect();
                vec![Node::new(NodeId(0), NodeKind::Group { children, clip: true })]
            }
            _ => copies,
        };
        if !art.is_empty()
            && let RepeatKind::Repeater(grid) = &self.kind
            && grid.distorted
            && let Some(distortion) = &grid.boundary_distortion
            && !distortion.effects.is_empty()
        {
            let mut group = if grid.clipped { art.remove(0) } else { Node::group(NodeId(0), art.drain(..).map(Arc::new).collect()) };
            group.appearance.effects.clone_from(&distortion.effects);
            art.push(group);
        }
        art
    }
    /// Geometric bounds of all instances ([`Self::transforms`] for `doc`).
    pub fn bounds(&self, doc: Option<&Document>) -> Option<Rect> {
        match doc {
            None => self.measured_layout(&NestedCount::new(None)).bounds,
            Some(doc) if self.template_layout() => self.template_bounds(&doc.symbol_boxes()),
            Some(doc) => {
                let symbols = doc.symbol_boxes();
                let count = NestedCount::new(Some(doc)).with_template_symbols(Some(&symbols));
                self.copies_bounds_in(|| self.budget_source_bounds(count.geometry()), &count, &symbols)
            }
        }
    }

    /// Use the same measured sources for both layout and its resulting bounds. The symbol boxes
    /// are shared with the enclosing walk, including when it visits a nested Template or symbol.
    pub(crate) fn template_bounds(&self, symbols: &SymbolBoxes<'_>) -> Option<Rect> {
        let count = NestedCount::new(Some(symbols.document())).with_template_symbols(Some(symbols));
        let sources = self.template_sources(count.geometry())?;
        let instances = self.instances_in(None, &count, Some(&sources));
        let copies = instances
            .iter()
            .filter_map(|instance| sources.footprint(instance))
            .fold(None, |acc, (m, bounds)| craft_geom::union_opt(acc, Some(m.transform_rect_bbox(bounds))));
        self.clip_bounds(copies)
    }

    /// The bounds of the artwork placed by a document-aware layout. Defer the supplied combined
    /// box so individually placed sources can each be measured once with the document's symbols.
    pub(crate) fn copies_bounds(&self, source: impl FnOnce() -> Option<Rect>, symbols: &SymbolBoxes<'_>) -> Option<Rect> {
        let count = NestedCount::new(Some(symbols.document())).with_template_symbols(Some(symbols));
        self.copies_bounds_in(source, &count, symbols)
    }

    fn copies_bounds_in(&self, source: impl FnOnce() -> Option<Rect>, count: &NestedCount, symbols: &SymbolBoxes<'_>) -> Option<Rect> {
        if self.individual_grid().is_some_and(|grid| !grid.clipped) {
            let bounds = self.budget_source_bounds(count.geometry());
            let source = self.layout_source(bounds, count.geometry());
            let instances = self.instances_in(source, count, None);
            if instances.is_empty() {
                return None;
            }
            let choices = self.source_choices(source, count.geometry(), Some(symbols))?;
            return choices.placements(&instances).fold(None, |acc, (m, index)| {
                let copy = choices.bounds[index].map(|b| m.transform_rect_bbox(b));
                craft_geom::union_opt(acc, copy)
            });
        }
        let source = source()?;
        let copies = self.transforms_in(count).into_iter().fold(None, |acc, m| craft_geom::union_opt(acc, Some(m.transform_rect_bbox(source))));
        self.clip_bounds(copies)
    }

    fn clip_bounds(&self, copies: Option<Rect>) -> Option<Rect> {
        match (&self.kind, self.boundary()) {
            (RepeatKind::Repeater(g), Some(_)) if g.clipped => {
                copies?;
                self.clipping_bounds(g)
            }
            _ => copies,
        }
    }

    fn measured_choices(
        choices: &SourceChoices<'_>,
        kept: &[RepeatInstance],
        frame_sources: Option<&[Option<Rect>]>,
    ) -> (Option<Rect>, Option<Rect>, Affine) {
        let frame = choices.grid.source_frame();
        let to_doc = frame.inverse();
        let (mut bounds, mut frame_bounds) = (None, None);
        for (m, index) in choices.placements(kept) {
            bounds = craft_geom::union_opt(bounds, choices.bounds[index].map(|b| m.transform_rect_bbox(b)));
            if let Some(b) = frame_sources.and_then(|sources| sources[index]) {
                frame_bounds = craft_geom::union_opt(frame_bounds, Some((frame * m * to_doc).transform_rect_bbox(b)));
            }
        }
        (bounds, if frame_sources.is_none() { bounds } else { frame_bounds }, to_doc)
    }

    /// Measure each immutable nested source once. The same walk supplies geometry to frame
    /// measurement and copy budgets, including cached empty and invalid layouts.
    fn measured_layout(&self, count: &NestedCount) -> Arc<RepeatLayout> {
        let key = self as *const Self as usize;
        if let Some(layout) = count.layouts.borrow().get(&key) {
            return layout.clone();
        }
        let template_sources = self.template_sources(count);
        let individual_grid = self.individual_grid().filter(|grid| !grid.clipped);
        let individual_bounds = individual_grid.map(|_| self.individual_bounds(count, None));
        let source = match &individual_bounds {
            Some(bounds) => bounds.iter().copied().flatten().reduce(|a, b| a.union(b)),
            None if template_sources.is_none() => self.budget_source_bounds(count),
            None => None,
        };
        // Reuse the individual boxes in the layout frame when measuring the resulting copies.
        let frame_sources = individual_grid
            .filter(|_| source.is_some())
            .map(RepeaterGrid::source_frame)
            .filter(|&frame| frame != Affine::IDENTITY)
            .map(|frame| self.repeated().iter().map(|n| Self::node_in_frame(n, frame, count, false)).collect::<Vec<_>>());
        let layout_source = match &frame_sources {
            Some(bounds) => bounds.iter().copied().flatten().reduce(|a, b| a.union(b)),
            None => self.layout_source(source, count),
        };
        let instances = self.placed_in(layout_source, template_sources.as_ref());
        let kept = &instances[..instances.len().min(self.kept(count.nodes(self.repeated())))];
        let mut template_footprints = Vec::new();
        let mut selected_frame = None;
        let bounds = if kept.is_empty() {
            None
        } else if let RepeatKind::Repeater(grid) = &self.kind
            && grid.clipped
        {
            self.clipping_bounds(grid)
        } else if let Some(sources) = &template_sources {
            template_footprints.extend(kept.iter().filter_map(|instance| sources.footprint(instance)));
            template_footprints.iter().fold(None, |acc, &(m, bounds)| craft_geom::union_opt(acc, Some(m.transform_rect_bbox(bounds))))
        } else if let (Some(grid), Some(bounds), Some(layout_source)) = (individual_grid, individual_bounds, layout_source) {
            let choices = SourceChoices::new(grid, layout_source, bounds);
            let (bounds, frame_bounds, frame_to_doc) = Self::measured_choices(&choices, kept, frame_sources.as_deref());
            selected_frame = Some((frame_bounds, frame_to_doc));
            bounds
        } else {
            source.and_then(|b| kept.iter().fold(None, |acc, i| craft_geom::union_opt(acc, Some(i.transform.transform_rect_bbox(b)))))
        };
        let (frame_bounds, frame_to_doc) = match (&self.kind, selected_frame) {
            (_, Some(frame)) => frame,
            (RepeatKind::Repeater(grid), None) if !grid.clipped && grid.geometry != RepeaterGeometry::Template => {
                let frame = grid.source_frame();
                let bounds = layout_source.and_then(|source| {
                    kept.iter()
                        .fold(None, |acc, i| craft_geom::union_opt(acc, Some((frame * i.transform * frame.inverse()).transform_rect_bbox(source))))
                });
                (bounds, frame.inverse())
            }
            _ => (bounds, Affine::IDENTITY),
        };
        let placements = instances.into_iter().map(|instance| instance.transform).collect();
        let layout = Arc::new(RepeatLayout { placements, bounds, frame_bounds, frame_to_doc, template_footprints });
        count.layouts.borrow_mut().insert(key, layout.clone());
        layout
    }
    /// Apply a document transform (source + arrangement parameters).
    pub fn transform(&mut self, a: Affine, scaling: impl Into<crate::node::Scaling>) {
        let scaling = scaling.into();
        for c in self.source.iter_mut() {
            Arc::make_mut(c).transform(a, scaling);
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
                let d = a * Point::new(angle.to_radians().cos(), angle.to_radians().sin()) - a * Point::ZERO;
                *angle = d.y.atan2(d.x).to_degrees();
            }
            RepeatKind::Repeater(g) => g.transform(a),
        }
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
    use super::*;
    use crate::Appearance;
    use craft_geom::shapes;

    thread_local! {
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
            let nested = Node::new(NodeId(3), NodeKind::Repeat(spec.clone()));
            let count = NestedCount::new(None);
            SOURCE_LAYOUTS.with(|n| n.set(0));
            assert_bounds(RepeatSpec::budget_node_bounds(&nested, &count), cached_bounds);
            let layouts = SOURCE_LAYOUTS.with(|n| n.get());
            assert_bounds(RepeatSpec::node_in_frame(&nested, frame, &count, false), expanded_bounds(&art));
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

    #[test]
    fn instances_follow_paint_xf() {
        let def = PatternDef::new("p", vec![sq(100.0, 100.0, 10.0)]);
        let n = def.instances_in(Affine::translate((3.0, 0.0)), Rect::new(0.0, 0.0, 20.0, 10.0));
        let xs: Vec<f64> = n.iter().filter_map(|n| n.geometric_bounds()).map(|b| b.x0).collect();
        assert!(xs.contains(&3.0) && xs.contains(&-7.0) && xs.contains(&13.0), "{xs:?}");
        assert!(n.iter().all(|n| n.id == NodeId(0)));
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
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
        grid.geometry = RepeaterGeometry::Grid;
        assert!(!repeat.repeater_fit_valid(), "ordinary size guard remains active");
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
    fn an_outer_repeat_budgets_a_clipped_repeaters_boundary() {
        let mut inner = repeater(true);
        inner.source.pop();
        inner.source.push(Arc::new(Node::new(
            NodeId(2),
            NodeKind::Compound { children: (0..2000).map(|_| sq(0.0, 0.0, 100.0)).collect(), rule: craft_geom::FillRule::NonZero },
        )));
        let count = NestedCount::new(None);
        let boundary_cost = count.nodes(std::slice::from_ref(inner.boundary().unwrap())).copies;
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
                let bounds = outer.budget_source_bounds(&count);
                let grid = RepeaterGrid { angle: 23.0, ..RepeaterGrid::for_source(Rect::new(0.0, 0.0, 10.0, 10.0)) };
                let frame_bounds = outer.source_in_frame(&grid, bounds, &count);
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
            assert!(empty.measured_layout(&count).placements.is_empty());
            assert_eq!(empty.measured_layout(&count).bounds, None);
            SOURCE_LAYOUTS.with(|n| n.set(0));
            assert!(empty.measured_layout(&count).placements.is_empty());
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
}
