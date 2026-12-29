//! The Repeater's Grid layout: copies of one or more source shapes on a grid that fills a boundary
//! shape, clipped to it.
//!
//! A Repeater is a Repeat ([`crate::RepeatSpec`]) whose kind is [`crate::RepeatKind::Repeater`].
//! Its last source node is the boundary (a path, compound path, type or image, [`can_bound`]); the
//! nodes before it are the shapes each cell shows. The grid is centered on the boundary's bounds and turned by
//! [`RepeaterGrid::angle`]. Each cell is [`RepeaterGrid::extent_w`] by
//! [`RepeaterGrid::extent_h`], cells are [`RepeaterGrid::space_x`] and [`RepeaterGrid::space_y`]
//! apart, and the source shapes are scaled to fit [`RepeaterGrid::content`] percent of a cell,
//! keeping their proportions.

use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, Point, Rect, Vec2, normalize_deg, rotate_deg};
use serde::{Deserialize, Serialize};

mod backdrop;
mod hex_layout;
mod path_layout;
mod radial_layout;
mod scatter_layout;

use crate::repeater_path::{POSITION_SLACK, covering_steps, nearest_steps};
use crate::repeater_recursion::{RepeaterRecursion, checked_recursion_tiles};
use crate::repeater_shapes::RepeaterShapes;
use crate::repeater_template::{NamedTile, RepeaterTemplate};
pub use backdrop::{BACKDROP_SIDE, BackdropMode, BackdropSample, RepeaterBackdrop};
pub use hex_layout::{HexGrid, HexLayout};
pub use path_layout::{GuideShape, MIN_FIXED_SEGMENT_GAP, PathMode, RepeaterPath};
pub use radial_layout::{RepeaterRadial, SpiralShape, SpiralSide};
pub use scatter_layout::RepeaterScatter;

fn hundred() -> f64 {
    100.0
}

fn yes() -> bool {
    true
}

/// Most copies one Repeater draws. The cells past it, in paint order, are left out.
pub const MAX_REPEATER_CELLS: usize = 100_000;

// Bound traversal even when conservative curve boxes contain mostly rejected centers.
// Count rows too: a dense grid may have millions of rows with no candidate spans.
const MAX_REPEATER_WORK: usize = 1_000_000;

/// The shortest side [`RepeaterGrid::for_source`] gives a cell, in points. It is the shortest
/// step the Repeater tool's spacing handle keeps.
const MIN_DEFAULT_CELL_SIDE: f64 = 0.01;

/// The largest shift in either direction, in percent of the step.
pub const MAX_REPEATER_SHIFT: f64 = 1000.0;

/// The geometry that places a Repeater's copies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RepeaterGeometry {
    #[default]
    Grid,
    AlongPath,
    OffsetPath,
    ZigZag,
    Waves,
    Concentric,
    Spiral,
    OffsetSpiral,
    PolygonalSpiral,
    SwirlingLines,
    Sunflower,
    Random,
    Dispersed,
    Halton,
    Hammersley,
    Scattered,
    Shapes,
    Template,
    Recursion,
}

impl RepeaterGeometry {
    pub fn is_radial(self) -> bool {
        matches!(self, Self::Concentric | Self::Spiral | Self::OffsetSpiral | Self::PolygonalSpiral | Self::SwirlingLines | Self::Sunflower)
    }

    pub fn is_scatter(self) -> bool {
        matches!(self, Self::Random | Self::Dispersed | Self::Halton | Self::Hammersley | Self::Scattered)
    }
}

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
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub geometry: RepeaterGeometry,
    #[serde(default, skip_serializing_if = "RepeaterPath::is_default")]
    pub path_options: Box<RepeaterPath>,
    #[serde(default, skip_serializing_if = "RepeaterRadial::is_default")]
    pub radial_options: Box<RepeaterRadial>,
    #[serde(default, skip_serializing_if = "RepeaterScatter::is_default")]
    pub scatter_options: Box<RepeaterScatter>,
    #[serde(default, skip_serializing_if = "RepeaterShapes::is_default")]
    pub shape_options: Box<RepeaterShapes>,
    #[serde(default, skip_serializing_if = "RepeaterRecursion::is_default")]
    pub recursion_options: Box<RepeaterRecursion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<Box<RepeaterTemplate>>,
    /// The orientation already applied to the source by transforms of the whole Repeater.
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub guide_art_angle: f64,
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub source_selection: crate::repeater_sources::SourceSelection,
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub source_seed: u32,
    /// Apply the boundary's object-level geometry effects to its copies as a group.
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub distorted: bool,
    /// Evaluated by the effects layer and saved for layout and export.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary_distortion: Option<Box<BoundaryDistortion>>,
    /// The area, in document coordinates, of a boundary whose shape this crate cannot measure: the letters of
    /// type, or what art made from a type or image boundary covers. The engine sets it when the boundary
    /// changes. `None` for a path, a compound path and an image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary_region: Option<Box<(craft_geom::PathData, FillRule)>>,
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
    /// The hex grid that sets the spaces and shifts ([`Self::follow_hex`]). None leaves them as given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hex: Option<HexGrid>,
    /// The cell keeps fitting the art of symbol instances after the hex grid was turned off
    /// ([`Self::turn_hex_off`]), so the copies keep their size.
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub symbol_art: bool,
    /// How much of a cell a copy fills, in percent (0 to 1000).
    #[serde(default = "hundred")]
    pub content: f64,
    /// The grid's angle in degrees, clockwise.
    #[serde(default)]
    pub angle: f64,
    /// The turn of every copy about its own center, in degrees clockwise (-360 to 360). The copies
    /// a layout keeps, their positions and the sources they draw do not depend on this turn. In
    /// every layout the copy turn acts in the grid's axes before the stretch that an uneven scale
    /// of the whole Repeater left ([`RepeaterBackdrop::tone_aspect`]). Rotate by Tone adds its
    /// angle in the Grid and guide layouts. The Template and Recursion layouts apply the copy turn
    /// after their unstretched tone turn, so the angles add only without that stretch.
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub copy_rotation: f64,
    /// Fit a whole number of center-to-center steps across and down the boundary's bounds,
    /// leaving the cell extents unchanged. Before shifts, the outer centers sit half a fitted
    /// step inside the edges.
    #[serde(default)]
    pub fixed_tile_count: bool,
    /// Whether a stretch of this Repeater resizes only its boundary, so that more or fewer copies fit, instead of
    /// scaling its copies ([`crate::node::RepeaterExtent::Own`]). It applies to the Grid geometry with no template.
    /// `None` in a Repeater that holds no choice, as in files saved before the option existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resize_changes_count: Option<bool>,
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
    #[serde(default, skip_serializing_if = "RepeaterBackdrop::is_default")]
    pub backdrop: RepeaterBackdrop,
}

impl RepeaterGrid {
    /// The default grid for source shapes measuring `source`: one cell the size of the source,
    /// with gaps a quarter of the cell. A source whose larger side is under 1 pt is scaled up,
    /// keeping its proportions, until that side is 1 pt. After that scaling, a side shorter than
    /// 0.01 pt is raised to 0.01 pt, and a side with no length gets 1 pt. These are VectorCraft's
    /// own defaults.
    pub fn for_source(source: Rect) -> Self {
        let largest = source.width().max(source.height());
        let side = |length: f64| {
            if length > 0.0 { (if largest < 1.0 { length / largest } else { length }).max(MIN_DEFAULT_CELL_SIDE) } else { 1.0 }
        };
        let (w, h) = (side(source.width()), side(source.height()));
        Self {
            geometry: RepeaterGeometry::Grid,
            path_options: Box::default(),
            radial_options: Box::default(),
            scatter_options: Box::default(),
            shape_options: Box::default(),
            recursion_options: Box::default(),
            template: None,
            guide_art_angle: 0.0,
            source_selection: crate::repeater_sources::SourceSelection::Together,
            source_seed: 0,
            distorted: false,
            boundary_distortion: None,
            boundary_region: None,
            extent_w: w,
            extent_h: h,
            space_x: w / 4.0,
            space_y: h / 4.0,
            shift_x: 0.0,
            shift_y: 0.0,
            hex: None,
            symbol_art: false,
            content: 100.0,
            angle: 0.0,
            copy_rotation: 0.0,
            fixed_tile_count: false,
            resize_changes_count: None,
            reverse_rows: false,
            vertical_first: false,
            flips: RepeaterFlips::default(),
            clipped: true,
            backdrop: RepeaterBackdrop::default(),
        }
    }

    /// Whether every option is a value the layout takes: finite numbers, cells wider and taller
    /// than nothing, steps longer than nothing, shifts from -1000 to 1000 percent, a finite hex
    /// grid gap, a content percentage from 0 to 1000 and a copy rotation from -360 to 360 degrees.
    pub fn valid(&self) -> bool {
        let finite = [self.extent_w, self.extent_h, self.space_x, self.space_y, self.shift_x, self.shift_y, self.content, self.angle];
        finite.iter().all(|v| v.is_finite())
            && self.extent_w > 0.0
            && self.extent_h > 0.0
            && self.extent_w + self.space_x > 0.0
            && self.extent_h + self.space_y > 0.0
            && self.step().x.is_finite()
            && self.step().y.is_finite()
            && self.hex.is_none_or(|hex| hex.gap.is_finite())
            && (-MAX_REPEATER_SHIFT..=MAX_REPEATER_SHIFT).contains(&self.shift_x)
            && (-MAX_REPEATER_SHIFT..=MAX_REPEATER_SHIFT).contains(&self.shift_y)
            && (0.0..=1000.0).contains(&self.content)
            && (-360.0..=360.0).contains(&self.copy_rotation)
            && self.backdrop.valid()
            && self.path_options.valid()
            && (!self.fixes_path_gap() || self.path_options.gap >= MIN_FIXED_SEGMENT_GAP)
            && self.radial_options.valid()
            && self.scatter_options.valid()
            && self.guide_art_angle.is_finite()
            && self.shape_options.valid()
            && self.recursion_options.valid()
            && self.template.as_deref().is_none_or(RepeaterTemplate::valid)
            && (self.geometry != RepeaterGeometry::Template || self.template.is_some())
    }

    /// Whether [`Self::copy_rotation`] turns the copies. A whole number of turns leaves them as
    /// they are.
    pub fn copy_turns(&self) -> bool {
        self.copy_turn() != 0.0
    }

    /// [`Self::copy_rotation`] in degrees, in (-180, 180]. A whole turn gives zero.
    fn copy_turn(&self) -> f64 {
        normalize_deg(self.copy_rotation)
    }

    /// The copy turn in stretched grid axes, with `axes` mapping the grid axes to the placement axes.
    fn copy_turn_in(&self, axes: Affine) -> Affine {
        let turn = self.copy_turn();
        if turn == 0.0 {
            return Affine::IDENTITY;
        }
        let aspect = self.backdrop.tone_aspect;
        axes * Affine::scale_non_uniform(aspect, 1.0) * rotate_deg(turn) * Affine::scale_non_uniform(1.0 / aspect, 1.0) * axes.inverse()
    }

    /// The copy turn's largest stretch in stretched grid axes, or 1 without a copy turn.
    pub(crate) fn copy_stretch(&self) -> f64 {
        let [a, b, c, d, ..] = self.copy_turn_in(Affine::IDENTITY).as_coeffs();
        0.5 * (a + d).hypot(b - c) + 0.5 * (a - d).hypot(b + c)
    }

    /// A Recursion layout needs the boundary sample even without a colorizer or size adjustment.
    pub fn needs_backdrop(&self) -> bool {
        self.geometry == RepeaterGeometry::Recursion
            || self.backdrop.reads_art()
            || self.source_selection == crate::repeater_sources::SourceSelection::Backdrop
    }

    /// The normalized luminance of a stored sample, when available.
    pub fn backdrop_luminance_at(&self, center: Point) -> Option<f64> {
        self.backdrop.sample.as_ref().map(|sample| f64::from(backdrop::rgb_lightness(sample.color(center))))
    }

    /// Whether the layout reads `path_options.gap` as a fixed segment gap, which then needs at
    /// least [`MIN_FIXED_SEGMENT_GAP`]. Only ZigZag and Waves with automatic segments do: a nonzero
    /// Fixed Segments count sets the spacing, and radial geometries read the radial gap instead.
    pub fn fixes_path_gap(&self) -> bool {
        let p = &self.path_options;
        p.fixed_segment_gap && p.fixed_segments == 0 && matches!(self.geometry, RepeaterGeometry::ZigZag | RepeaterGeometry::Waves)
    }

    /// The steps from one cell to the next across (x) and down (y), before Fixed Tile Count.
    pub fn step(&self) -> Vec2 {
        Vec2::new(self.extent_w + self.space_x, self.extent_h + self.space_y)
    }

    /// The grid's frame: the boundary's center `origin`, turned by [`Self::angle`]. It maps grid
    /// coordinates (cell centers at multiples of the step) to the document.
    pub fn frame(&self, origin: Point) -> Affine {
        Affine::translate(origin.to_vec2()) * rotate_deg(self.angle)
    }

    /// Document points to the frame the source is measured in ([`repeater_transforms`]).
    /// Automatic tangent-aligned stripes measure thickness across the source's artwork axes.
    pub fn source_frame(&self) -> Affine {
        let path = &self.path_options;
        let uses_artwork_thickness = match self.geometry {
            RepeaterGeometry::OffsetPath => path.fixed_stripes == 0,
            RepeaterGeometry::Waves | RepeaterGeometry::ZigZag => path.fixed_segments == 0 && !path.fixed_segment_gap,
            RepeaterGeometry::Concentric | RepeaterGeometry::Spiral | RepeaterGeometry::OffsetSpiral | RepeaterGeometry::PolygonalSpiral => {
                !path.fixed_segment_gap
            }
            RepeaterGeometry::Sunflower => path.fixed_count == 0 && !self.radial_options.absolute_spacing,
            _ => false,
        };
        let angle = if path.rotate_by_path && uses_artwork_thickness { self.guide_art_angle } else { self.angle };
        rotate_deg(-angle)
    }

    /// Follow a transform `a` of the whole Repeater: the lengths across scale by how much `a`
    /// stretches the grid's across axis, those down by how much it stretches the down axis, and
    /// the angle turns with the across axis. A scale along the grid's axes, a turn and a move then
    /// give the copies the transformed Repeater's copies would have had transformed; a skew is
    /// followed only along the grid's axes.
    pub fn transform(&mut self, a: Affine) {
        self.transform_boundary_outlines(a);
        let axes = a.with_translation(Vec2::ZERO) * rotate_deg(self.angle);
        let across = (axes * Point::new(1.0, 0.0)).to_vec2();
        let down = (axes * Point::new(0.0, 1.0)).to_vec2();
        let (sx, sy) = (across.hypot(), down.hypot());
        if !(sx.is_finite() && sy.is_finite() && sx > 1e-12 && sy > 1e-12) {
            return;
        }
        self.backdrop.tone_aspect *= sx / sy;
        self.extent_w *= sx;
        self.space_x *= sx;
        self.extent_h *= sy;
        self.space_y *= sy;
        self.transform_hex(across, down);
        let angle = across.y.atan2(across.x).to_degrees();
        let reflected = a.determinant() < 0.0;
        let relative = applied_turn(self.guide_art_angle) - applied_turn(self.angle);
        self.guide_art_angle = (angle + if reflected { -relative } else { relative }).rem_euclid(360.0);
        let scale = sx.sqrt() * sy.sqrt();
        if self.geometry == RepeaterGeometry::Shapes {
            self.shape_options.scale(scale);
        }
        if self.geometry == RepeaterGeometry::Recursion {
            self.recursion_options.scale(scale);
        }
        if let Some(template) = &mut self.template {
            template.scale(sx, if reflected { -sy } else { sy });
        }
        if self.geometry != RepeaterGeometry::Grid {
            let min_gap = if self.fixes_path_gap() { MIN_FIXED_SEGMENT_GAP } else { 0.0 };
            let p = &mut self.path_options;
            p.spacing = (p.spacing * sx).clamp(0.001, 1e6);
            p.shift = (p.shift * sx).clamp(-1e6, 1e6);
            p.amplitude = (p.amplitude * sy).clamp(0.0, 1e6);
            p.gap = (p.gap * sy).clamp(min_gap, 1e6);
            if self.geometry.is_radial() {
                let radius_scale = (sx * sy).sqrt();
                self.radial_options.inner_radius = (self.radial_options.inner_radius * radius_scale).clamp(0.0, 1e6);
                self.radial_options.gap = (self.radial_options.gap * radius_scale).clamp(0.001, 1e6);
            }
            if self.geometry.is_scatter() {
                self.scatter_options.minimum_separation = (self.scatter_options.minimum_separation * (sx * sy).sqrt()).clamp(0.0, 1e6);
            }
        }
        // The across axis sets the angle, so a reflection reverses the remaining down axis.
        if reflected {
            self.shift_y = -self.shift_y;
            self.reverse_rows = !self.reverse_rows;
            self.copy_rotation = -self.copy_rotation;
            if self.backdrop.rotate_by_tone {
                self.backdrop.tone_rotation = -self.backdrop.tone_rotation;
            }
        }
        self.angle = angle;
        if let Some(sample) = &mut self.backdrop.sample
            && !Arc::make_mut(sample).transform(a)
        {
            self.backdrop.sample = None;
        }
    }

    /// Move the saved outlines of the boundary, its distorted outline and its region, by `a`.
    fn transform_boundary_outlines(&mut self, a: Affine) {
        let distorted = self.boundary_distortion.as_deref_mut().and_then(|distortion| distortion.outline.as_mut());
        for (outline, _) in distorted.into_iter().chain(self.boundary_region.as_deref_mut()) {
            outline.transform(a);
        }
    }

    /// The saved outlines of the boundary, its distorted outline and its region.
    pub(crate) fn boundary_outlines(&self) -> impl Iterator<Item = &craft_geom::PathData> {
        let distorted = self.boundary_distortion.as_deref().and_then(|distortion| distortion.outline.as_ref());
        distorted.into_iter().chain(self.boundary_region.as_deref()).map(|(outline, _)| outline)
    }

    /// The anchors of the saved outlines of the boundary ([`Self::boundary_outlines`]).
    pub(crate) fn boundary_outline_anchors(&self) -> usize {
        self.boundary_outlines().map(craft_geom::PathData::anchor_count).fold(0, usize::saturating_add)
    }

    /// Follow a transform `a` of the boundary alone: the saved outlines and the backdrop
    /// sample move with it, and the cells, their spacing and the angle stay as they are.
    pub fn transform_boundary_data(&mut self, a: Affine) {
        self.transform_boundary_outlines(a);
        if let Some(sample) = &mut self.backdrop.sample
            && !Arc::make_mut(sample).transform(a)
        {
            self.backdrop.sample = None;
        }
    }
}

/// Whether a Repeater's copies can fill `n`: a path that is not a guide, a compound path, type (its letters) or
/// an image (its frame).
pub fn can_bound(n: &crate::Node) -> bool {
    use crate::NodeKind;
    matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } | NodeKind::Text(_) | NodeKind::Image(_))
}

/// A boundary's outline after its live shape effects, and the effects of the containing object.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoundaryDistortion {
    pub outline: Option<(craft_geom::PathData, FillRule)>,
    pub effects: Vec<crate::Effect>,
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

/// Fill semantics implicitly close every contour, including open input paths.
fn closed_path(path: &BezPath) -> BezPath {
    use craft_geom::kurbo::PathEl;
    let mut out = BezPath::new();
    let mut open = false;
    for el in path.elements() {
        match el {
            PathEl::MoveTo(_) => {
                if open {
                    out.close_path();
                }
                open = true;
            }
            PathEl::ClosePath => open = false,
            _ => {}
        }
        out.push(*el);
    }
    if open {
        out.close_path();
    }
    out
}

#[cfg(test)]
thread_local! { static SEGMENT_QUERIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

/// Local scan allowance and, during exact bounds measurement, the shared allowance for the edit.
struct LayoutWork<'a> {
    left: usize,
    shared: Option<&'a dyn Fn(u64) -> Option<()>>,
    /// Set when the shared allowance, not the local one, refused a charge.
    interrupted: bool,
}

impl<'a> LayoutWork<'a> {
    fn new(left: usize, shared: Option<&'a dyn Fn(u64) -> Option<()>>) -> Self {
        Self { left, shared, interrupted: false }
    }

    fn charge(&mut self, amount: usize) -> Option<()> {
        // A scan that reaches the renderer's own cap draws no copies.
        self.left = self.left.checked_sub(amount)?;
        let charged = self.prepare(amount);
        self.interrupted |= charged.is_none();
        charged
    }

    fn prepare(&self, amount: usize) -> Option<()> {
        self.shared.map_or(Some(()), |charge| charge(amount as u64))
    }

    fn prepare_index(&self, elements: usize) -> Option<()> {
        // The index sorts each level by a segment coordinate, then prepares its leaf paths.
        let levels = sort_levels(elements);
        let comparisons = (levels * (levels + 1) / 2).saturating_sub(6);
        self.prepare(elements.saturating_mul(1 + comparisons))
    }
}

impl crate::repeater_radial::GuideWork for LayoutWork<'_> {
    fn left(&self) -> usize {
        self.left
    }

    fn charge(&mut self, amount: usize) -> Option<()> {
        LayoutWork::charge(self, amount)
    }
}

/// Which side of the boundary a copy on its edge falls on. Turning a Repeater moves its copies by a
/// few units in the last place, far less than `slack`, so the copies on the edge keep their side.
#[derive(Clone, Copy, Debug, Default)]
struct EdgeRule {
    /// Positions closer than this count as the same position.
    slack: f64,
    /// Added to a point before its winding is read. A point on a left or top edge is then inside and
    /// one on a right or bottom edge outside, as winding reads exact coordinates.
    nudge: Vec2,
}

impl EdgeRule {
    /// The rule for a boundary whose bounds in the grid's axes are `bounds`. A reflection reverses the
    /// down axis (`reversed`), and the nudge with it.
    fn new(bounds: Rect, reversed: bool) -> Self {
        // The farthest the boundary can reach from the origin, which a turn around its center keeps.
        let reach = bounds.center().to_vec2().hypot() + bounds.width().hypot(bounds.height()) / 2.0;
        let slack = (reach * POSITION_SLACK).min(bounds.width().min(bounds.height()) * 1e-4);
        // Winding puts a point on a sloped edge at its right, so the nudge across outweighs the one down.
        // A nudge along an edge would leave the point on it, so the ratio is flatter than the edges that a
        // drawing uses, and still many units in the last place.
        let down = slack / 1024.0;
        Self { slack, nudge: Vec2::new(slack, if reversed { -down } else { down }) }
    }
}

/// A spatial index of exact curve segments. Point queries sum only ray crossings, while
/// overlap queries descend only into boxes that meet the candidate cell.
struct BoundaryIndex {
    bounds: Rect,
    children: Vec<BoundaryIndex>,
    /// Each leaf curve paired with its exact winding path, prepared once.
    segments: Vec<(craft_geom::kurbo::PathSeg, BezPath)>,
    rule: FillRule,
    components: Vec<Rect>,
    edge: EdgeRule,
}
impl BoundaryIndex {
    fn new(mut segments: Vec<craft_geom::kurbo::PathSeg>, rule: FillRule) -> Self {
        use craft_geom::kurbo::Shape;
        let bounds = segments.iter().map(|s| s.bounding_box()).reduce(|a, b| a.union(b)).unwrap_or(Rect::ZERO);
        let children = if segments.len() > 8 {
            let across = bounds.width() >= bounds.height();
            segments.sort_unstable_by(|a, b| {
                let a = a.bounding_box().center();
                let b = b.bounding_box().center();
                if across { a.x.total_cmp(&b.x) } else { a.y.total_cmp(&b.y) }
            });
            let right = segments.split_off(segments.len() / 2);
            vec![Self::new(std::mem::take(&mut segments), rule), Self::new(right, rule)]
        } else {
            vec![]
        };
        let segments = segments
            .into_iter()
            .map(|segment| {
                let path = segment.path_elements(0.0).collect();
                (segment, path)
            })
            .collect();
        Self { bounds, children, segments, rule, components: vec![bounds], edge: EdgeRule::default() }
    }
    fn visit(&self, query: Rect, work: &mut LayoutWork<'_>, f: &mut impl FnMut(&craft_geom::kurbo::PathSeg, &BezPath) -> bool) -> Option<bool> {
        use craft_geom::kurbo::Shape;
        fn overlaps(a: Rect, b: Rect) -> bool {
            a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
        }
        work.charge(1)?;
        if !overlaps(self.bounds, query) {
            return Some(false);
        }
        for (s, path) in &self.segments {
            work.charge(1)?;
            if overlaps(s.bounding_box(), query) {
                #[cfg(test)]
                SEGMENT_QUERIES.with(|n| n.set(n.get() + 1));
                if f(s, path) {
                    return Some(true);
                }
            }
        }
        for child in &self.children {
            if child.visit(query, work, f)? {
                return Some(true);
            }
        }
        Some(false)
    }
    #[cfg(test)]
    fn inside(&self, rule: FillRule, p: Point) -> bool {
        use craft_geom::kurbo::Shape;
        let mut winding = 0;
        let mut work = LayoutWork::new(usize::MAX, None);
        self.visit(Rect::new(f64::NEG_INFINITY, p.y, p.x, p.y), &mut work, &mut |_, path| {
            winding += path.winding(p);
            false
        })
        .expect("unlimited test query");
        match rule {
            FillRule::NonZero => winding != 0,
            FillRule::EvenOdd => winding % 2 != 0,
        }
    }
    /// Stop before an incomplete winding sum can be mistaken for an interior witness.
    fn inside_limited(&self, rule: FillRule, p: Point, work: &mut LayoutWork<'_>) -> Option<bool> {
        use craft_geom::kurbo::Shape;
        work.charge(1)?;
        let mut winding = 0;
        self.visit(Rect::new(f64::NEG_INFINITY, p.y, p.x, p.y), work, &mut |_, path| {
            winding += path.winding(p);
            false
        })?;
        Some(match rule {
            FillRule::NonZero => winding != 0,
            FillRule::EvenOdd => winding % 2 != 0,
        })
    }
    /// Whether a copy's center is inside, with a center on the edge placed by the edge rule.
    fn holds_center(&self, center: Point, work: &mut LayoutWork<'_>) -> Option<bool> {
        self.inside_limited(self.rule, center + self.edge.nudge, work)
    }
    /// Whether a box meets the bounds of a boundary segment. Touching them counts.
    fn overlaps(&self, cell: Rect, work: &mut LayoutWork<'_>) -> Option<bool> {
        self.visit(cell.inflate(self.edge.slack, self.edge.slack), work, &mut |_, _| true)
    }
    /// Keep a box inside the fill or one that a boundary segment may cross.
    fn overlaps_fill(&self, bounds: Rect, work: &mut LayoutWork<'_>) -> Option<bool> {
        if self.inside_limited(self.rule, bounds.center(), work)? {
            return Some(true);
        }
        self.overlaps(bounds, work)
    }
    /// Conservative inner-coordinate spans for a row or column. Exact intersections fill
    /// interiors; edge boxes retain small components that none of the probes can see.
    fn spans(&self, at: f64, vertical: bool, outer_pad: f64, inner_pad: f64, work: &mut LayoutWork<'_>) -> Option<Vec<(f64, f64)>> {
        use craft_geom::kurbo::{Line, ParamCurve, ParamCurveExtrema, PathSeg};
        let query = if vertical {
            Rect::new(at - outer_pad, f64::NEG_INFINITY, at + outer_pad, f64::INFINITY)
        } else {
            Rect::new(f64::NEG_INFINITY, at - outer_pad, f64::INFINITY, at + outer_pad)
        };
        let mut spans = vec![];
        let mut crossings: std::collections::HashMap<u64, (f64, i32)> = std::collections::HashMap::new();
        let axis = |p: Point| if vertical { (p.x, p.y) } else { (p.y, p.x) };
        let line = if vertical {
            Line::new((at, self.bounds.y0 - 1.0), (at, self.bounds.y1 + 1.0))
        } else {
            Line::new((self.bounds.x0 - 1.0, at), (self.bounds.x1 + 1.0, at))
        };
        self.visit(query, work, &mut |s, _| {
            // Monotonic pieces give each crossing a direction, including curves whose
            // derivative vanishes on the row. Include the lower endpoint only, as winding
            // queries do, so shared vertices and tangencies do not add extra winding.
            for range in s.extrema_ranges() {
                let piece = s.subsegment(range);
                let (a, b) = (axis(piece.start()), axis(piece.end()));
                if at < a.0.min(b.0) || at >= a.0.max(b.0) {
                    continue;
                }
                let x = if at == a.0 {
                    Some(a.1)
                } else if at == b.0 {
                    Some(b.1)
                } else {
                    piece.intersect_line(line).first().map(|hit| axis(piece.eval(hit.segment_t)).1)
                };
                if let Some(x) = x {
                    crossings.entry(coordinate_key(x)).or_insert((x, 0)).1 += if b.0 < a.0 { 1 } else { -1 };
                }
            }
            let b = s.bounding_box();
            let (mut lo, mut hi) = if vertical { (b.y0, b.y1) } else { (b.x0, b.x1) };
            if let PathSeg::Line(l) = s {
                let (a, b) = (axis(l.p0), axis(l.p1));
                if a.0 != b.0 {
                    let t0 = ((at - outer_pad - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
                    let t1 = ((at + outer_pad - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
                    let (x, y) = (a.1 + t0 * (b.1 - a.1), a.1 + t1 * (b.1 - a.1));
                    lo = x.min(y);
                    hi = x.max(y);
                }
            }
            spans.push((lo - inner_pad, hi + inner_pad));
            false
        })?;
        // Coalesce coincident coordinates before sorting: many copies of one contour
        // must not spend the budget sorting the same two crossings over and over.
        let mut crossings: Vec<_> = crossings.into_values().collect();
        charge_sort(crossings.len(), work)?;
        crossings.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut winding = 0;
        for pair in crossings.windows(2) {
            winding += pair[0].1;
            let filled = match self.rule {
                FillRule::NonZero => winding != 0,
                FillRule::EvenOdd => winding % 2 != 0,
            };
            if filled {
                spans.push((pair[0].0 - inner_pad, pair[1].0 + inner_pad));
            }
        }
        // Identical conservative edge spans need only one entry in the candidate sort.
        let mut seen = std::collections::HashSet::new();
        spans.retain(|(lo, hi)| seen.insert((coordinate_key(*lo), coordinate_key(*hi))));
        Some(spans)
    }
    fn shifted_spans(&self, at: f64, shift: f64, vertical: bool, pad: (f64, f64), work: &mut LayoutWork<'_>) -> Option<Vec<(f64, f64)>> {
        let mut spans = self.spans(at, vertical, pad.0, pad.1, work)?;
        if shift != 0.0 {
            spans.extend(self.spans(at + shift, vertical, pad.0, pad.1, work)?);
        }
        Some(spans)
    }
}

/// Exact coordinate identity, with the two representations of zero coalesced.
fn coordinate_key(x: f64) -> u64 {
    if x == 0.0 { 0 } else { x.to_bits() }
}

/// Charge comparison sorting before doing it, using a conservative n * ceil(log2(n))
/// allowance. Repeated complex rows must share the layout's refusal budget.
fn charge_sort(len: usize, work: &mut LayoutWork<'_>) -> Option<()> {
    work.charge(len.saturating_mul(sort_levels(len)))
}

fn sort_levels(len: usize) -> usize {
    (usize::BITS - len.saturating_sub(1).leading_zeros()) as usize
}

/// The cells of `grid` over a boundary whose bounds, measured in the grid's frame, reach `half`
/// from its center on each side, in paint order.
#[cfg(test)]
fn cells(grid: &RepeaterGrid, half: Vec2, mut keep: impl FnMut(&Cell) -> bool) -> Vec<Cell> {
    cells_indexed(grid, half, None, None, |c, _| Some(keep(c))).unwrap_or_default().into_iter().map(|(cell, _)| cell).collect()
}
// Keep integer indices and the next two-index increment exact in floating-point cell centers.
fn cell_index(value: f64) -> Option<i64> {
    let last = ((1_u64 << f64::MANTISSA_DIGITS) - 2) as f64;
    (value.is_finite() && value.abs() <= last).then_some(value as i64)
}

fn cell_axis(fixed: bool, half: f64, extent: f64, step: f64, shift: f64, reverse: bool) -> Option<(f64, f64, i64, i64)> {
    if fixed {
        let n = cell_index(nearest_steps(2.0 * half / step).max(1.0))?;
        let fitted = if half > 0.0 { 2.0 * half / n as f64 } else { step };
        Some(if reverse { (fitted, half - fitted / 2.0, 1 - n, 0) } else { (fitted, -half + fitted / 2.0, 0, n - 1) })
    } else {
        let k = cell_index(covering_steps(half / step) + covering_steps(extent / 2.0 / step) + (shift.abs() / 100.0).ceil())?;
        Some((step, 0.0, -k, k))
    }
}

fn merge_ranges(mut ranges: Vec<(i64, i64)>, work: &mut LayoutWork<'_>) -> Option<Vec<(i64, i64)>> {
    charge_sort(ranges.len(), work)?;
    ranges.sort_unstable();
    let mut merged: Vec<(i64, i64)> = vec![];
    for (lo, hi) in ranges {
        if let Some(last) = merged.last_mut()
            && lo <= last.1.saturating_add(1)
        {
            last.1 = last.1.max(hi);
        } else {
            merged.push((lo, hi));
        }
    }
    Some(merged)
}

fn cells_indexed(
    grid: &RepeaterGrid,
    half: Vec2,
    index: Option<&BoundaryIndex>,
    shared: Option<&dyn Fn(u64) -> Option<()>>,
    mut keep: impl FnMut(&Cell, &mut LayoutWork<'_>) -> Option<bool>,
) -> Option<Vec<(Cell, u64)>> {
    let step = grid.step();
    if index.is_some()
        && [half.x / step.x, half.y / step.y, grid.extent_w / step.x, grid.extent_h / step.y]
            .iter()
            .any(|v| !v.is_finite() || *v >= (1u64 << 51) as f64)
    {
        return None;
    }
    // With a fixed count the steps fit a whole number of cells across the bounds, and the first
    // center sits half a fitted step inside the edge. Each row and column keeps that count, and
    // a shift moves its cells along it. Otherwise one cell sits on the center and the grid runs past both edges by the
    // cell's half-extent, and by as many more steps as the shift along that axis moves a row or column.
    let (sx, x0, i0, i1) = cell_axis(grid.fixed_tile_count, half.x, grid.extent_w, step.x, grid.shift_x, false)?;
    let (sy, y0, j0, j1) = cell_axis(grid.fixed_tile_count, half.y, grid.extent_h, step.y, grid.shift_y, grid.reverse_rows)?;
    let (shift_x, shift_y) = (grid.shift_x / 100.0 * sx, grid.shift_y / 100.0 * sy);
    if !(shift_x.is_finite() && shift_y.is_finite()) {
        return None;
    }
    let edge = index.map_or(EdgeRule::default(), |index| index.edge);
    // Half a cell across and down, with the slack that keeps a cell touching the bounds.
    let (hw, hh) = (grid.extent_w / 2.0 + edge.slack, grid.extent_h / 2.0 + edge.slack);
    // Whether a cell centered `d` from the center along an axis can reach the bounds.
    let near = |d: f64, cell: f64, half: f64| d.abs() - cell <= half;
    // Intersect an index range with the cells that can reach one axis of the bounds.
    let interval = |range: (i64, i64), origin: f64, step: f64, reach: f64| {
        (range.0.max(((-reach - origin) / step).ceil() as i64), range.1.min(((reach - origin) / step).floor() as i64))
    };
    let mut out = vec![];
    let mut work = LayoutWork::new(MAX_REPEATER_WORK, shared);

    let (outer, inner) = if grid.vertical_first { ((i0, i1), (j0, j1)) } else { ((j0, j1), (i0, i1)) };
    let (o0, os, od, reach, b0, bs, bd, inner_reach) = if grid.vertical_first {
        (x0, sx, shift_x, half.x + hw, y0, sy, shift_y, half.y + hh)
    } else {
        (y0, sy, shift_y, half.y + hh, x0, sx, shift_x, half.x + hw)
    };
    // Only these two intervals can reach the bounds, for even and odd inner indices.
    // Merge them in paint order without visiting the potentially huge gap between them.
    let ranges = if let Some(index) = index {
        index
            .components
            .iter()
            // Unclipped cells need their center inside, so skip a component that holds no
            // center along the inner axis, where the edge rule reads it, before charging its rows.
            .filter(|r| {
                let (lo, hi, nudge) = if grid.vertical_first { (r.y0, r.y1, edge.nudge.y) } else { (r.x0, r.x1, edge.nudge.x) };
                let (center, half) = (lo / 2.0 + hi / 2.0 - nudge, (hi - lo) / 2.0);
                grid.clipped || [interval(inner, b0 - center, bs, half), interval(inner, b0 + bd - center, bs, half)].iter().any(|(a, b)| a <= b)
            })
            .flat_map(|r| {
                let (lo, hi, pad) = if grid.vertical_first { (r.x0, r.x1, hw) } else { (r.y0, r.y1, hh) };
                let center = lo / 2.0 + hi / 2.0;
                let half = (hi - lo) / 2.0 + pad;
                [interval(outer, o0 - center, os, half), interval(outer, o0 + od - center, os, half)]
            })
            .filter(|(lo, hi)| lo <= hi)
            .collect::<Vec<_>>()
    } else {
        vec![interval(outer, o0, os, reach), interval(outer, o0 + od, os, reach)]
    };
    let mut ranges = merge_ranges(ranges, &mut work)?;

    let reverse_outer = grid.reverse_rows && !grid.vertical_first;
    let reverse_inner = grid.reverse_rows && grid.vertical_first;
    // Index into the complete grid before boundary pruning. The indices of interior
    // cells remain the same when clipping adds or removes edge cells. The index ranges can reach
    // 2^51 cells on a side, so the arithmetic wraps instead of overflowing.
    let ordinal = |a: i64, b: i64| {
        let row = if reverse_outer { outer.1.wrapping_sub(a) } else { a.wrapping_sub(outer.0) };
        let column = if reverse_inner { inner.1.wrapping_sub(b) } else { b.wrapping_sub(inner.0) };
        let width = inner.1.wrapping_sub(inner.0).wrapping_add(1);
        (row as u64).wrapping_mul(width as u64).wrapping_add(column as u64)
    };
    if reverse_outer {
        ranges.reverse();
    }
    'all: for a in ranges.into_iter().flat_map(|(lo, hi)| (lo..=hi).map(move |a| if reverse_outer { hi - (a - lo) } else { a })) {
        if out.len() >= MAX_REPEATER_CELLS {
            break;
        }
        work.charge(1)?;
        let origin = b0 + if odd(a) { bd } else { 0.0 };
        let (lo, hi) = interval(inner, origin, bs, inner_reach);
        if lo > hi {
            continue;
        }
        // The other coordinate depends only on the inner index's parity. Visit each allowed
        // parity in order, skipping rejected cells without scanning the entire index range.
        let outer_at = o0 + a as f64 * os;
        let spans = if let Some(index) = index {
            // Unclipped rows are read where the edge rule reads their centers.
            let (at, op, ip) = match (grid.clipped, grid.vertical_first) {
                (false, true) => (outer_at + edge.nudge.x, 0.0, edge.slack),
                (false, false) => (outer_at + edge.nudge.y, 0.0, edge.slack),
                (true, true) => (outer_at, hw, hh),
                (true, false) => (outer_at, hh, hw),
            };
            index
                .shifted_spans(at, od, grid.vertical_first, (op, ip), &mut work)?
                .into_iter()
                .map(|(a, b)| (lo.max(((a - origin) / bs).ceil() as i64), hi.min(((b - origin) / bs).floor() as i64)))
                .filter(|(a, b)| a <= b)
                .collect::<Vec<_>>()
        } else {
            vec![(lo, hi)]
        };
        let mut merged = merge_ranges(spans, &mut work)?;
        if reverse_inner {
            merged.reverse();
        }
        for (lo, hi) in merged {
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
                if out.len() >= MAX_REPEATER_CELLS {
                    break 'all;
                }
                work.charge(1)?;
                let (i, j) = if grid.vertical_first { (a, b) } else { (b, a) };
                let x = x0 + i as f64 * sx + if odd(j) { shift_x } else { 0.0 };
                let y = y0 + j as f64 * sy + if odd(i) { shift_y } else { 0.0 };
                if !near(x, hw, half.x) || !near(y, hh, half.y) {
                    continue;
                }
                let c = Cell { column: i, row: j, at: Point::new(x, y) };
                if keep(&c, &mut work)? {
                    out.push((c, ordinal(a, b)));
                }
            }
        }
    }
    Some(out)
}

/// The grid's frame for `boundary` (grid coordinates, with the center cell at the origin, to the
/// document) and the boundary turned into the grid's axes. The center cell sits on the center
/// of the boundary's bounds measured along the grid's axes, so
/// turning the boundary and the grid together turns the cells with them. None for a boundary
/// with no area, invalid options, or a non-finite frame.
pub fn grid_frame(grid: &RepeaterGrid, boundary: &BezPath, rule: FillRule) -> Option<(Affine, BezPath)> {
    grid_frame_measured(grid, boundary, rule, None)
}

fn grid_frame_measured(
    grid: &RepeaterGrid,
    boundary: &BezPath,
    rule: FillRule,
    shared: Option<&dyn Fn(u64) -> Option<()>>,
) -> Option<(Affine, BezPath)> {
    use craft_geom::kurbo::Shape;
    if !grid.valid() || !boundary_has_area_measured(boundary, rule, shared, false)? {
        return None;
    }
    let to_local = rotate_deg(-grid.angle);
    let local = to_local * closed_path(boundary);
    let b = local.bounding_box();
    if !(b.width() > 0.0 && b.height() > 0.0) || ![b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite()) {
        return None;
    }
    let frame = grid.frame(to_local.inverse() * b.center());
    frame.as_coeffs().iter().all(|v| v.is_finite()).then_some((frame, local))
}

/// Is `p` inside `path` filled by `rule`?
#[cfg(test)]
fn inside(path: &BezPath, rule: FillRule, p: Point) -> bool {
    use craft_geom::kurbo::Shape;
    let w = path.winding(p);
    match rule {
        FillRule::NonZero => w != 0,
        FillRule::EvenOdd => w % 2 != 0,
    }
}

/// Whether the cell fit can be represented by a finite transform.
pub fn fit_scale(grid: &RepeaterGrid, source: Rect) -> Option<f64> {
    let s = grid.content / 100.0 * grid.cell_scale(source);
    (s.is_finite()
        && source.center().x.is_finite()
        && source.center().y.is_finite()
        && (s * source.center().x).is_finite()
        && (s * source.center().y).is_finite())
    .then_some(s)
}

/// Whether a boundary has a filled region under its fill rule. Work in a unit box so tiny
/// positive rectangles and ordinary rectangles receive the same validation.
pub fn boundary_has_area(path: &BezPath, rule: FillRule) -> bool {
    boundary_has_area_measured(path, rule, None, false).unwrap_or(false)
}

/// The longest path, in elements, that [`may_fill_area`] measures.
const MAX_FILL_CHECK: usize = 1_000;

/// Whether `path` filled by `rule` covers an area, where [`boundary_has_area`] can tell. `true` for a
/// path it can't measure or one of more than [`MAX_FILL_CHECK`] elements.
pub(crate) fn may_fill_area(path: &BezPath, rule: FillRule) -> bool {
    path.elements().len() > MAX_FILL_CHECK || boundary_has_area_measured(path, rule, None, true).unwrap_or(true)
}

/// [`boundary_has_area`] within the work allowance `shared`, `None` when that runs out. With `careful`,
/// regions thinner than a hundredth of the path's size count, and the answer is `true` for a path whose
/// contours can't be resolved.
fn boundary_has_area_measured(path: &BezPath, rule: FillRule, shared: Option<&dyn Fn(u64) -> Option<()>>, careful: bool) -> Option<bool> {
    use craft_geom::kurbo::{ParamCurve, Shape};
    let mut work = LayoutWork::new(MAX_REPEATER_WORK, shared);
    work.prepare(path.elements().len())?;
    let b = path.bounding_box();
    if !(b.width() > 0.0 && b.height() > 0.0) || ![b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite()) {
        return Some(false);
    }
    let normalized = Affine::scale_non_uniform(1.0 / b.width(), 1.0 / b.height()) * Affine::translate(-b.origin().to_vec2()) * closed_path(path);
    // An interior witness proves positive area cheaply, including regions narrower than
    // the sweep tolerance. Failure to find a witness does not prove the boundary is empty.
    work.prepare_index(normalized.elements().len())?;
    let index = BoundaryIndex::new(normalized.segments().collect(), rule);
    // Charge probes, index nodes, and segment tests across both passes. Coincident contours
    // defeat spatial pruning, so limiting rows and layout candidates alone is insufficient.
    let has_interior_witness = |candidate: &BezPath, work: &mut LayoutWork<'_>| -> Option<bool> {
        for seg in candidate.segments() {
            work.charge(1)?;
            let mid = seg.eval(0.5);
            let delta = seg.eval(0.51) - seg.eval(0.49);
            let len = delta.hypot();
            if len == 0.0 {
                continue;
            }
            let normal = Vec2::new(-delta.y / len, delta.x / len);
            for e in [1e-5, 1e-8, 1e-11] {
                for p in [mid + normal * (e * len), mid - normal * (e * len)] {
                    if index.inside_limited(rule, p, work)? {
                        return Some(true);
                    }
                }
            }
        }
        Some(false)
    };
    if has_interior_witness(&normalized, &mut work)? {
        return Some(true);
    }
    // The shared curve sweep splits filled contours at intersections and extrema, so their
    // edges expose lobes away from the original midpoints. Check witnesses against the original
    // winding: coincident intersecting curves can leave spurious contours in a sweep result.
    // The checked API bounds arrangement complexity and reports refused geometry.
    let segments = normalized.elements().len();
    work.prepare(segments.saturating_mul(segments))?;
    // The sweep drops contours thinner than a hundredth of a point.
    let size = if careful { 1e4 } else { 1.0 };
    match craft_pathops::try_normalize(&craft_geom::PathData::from_bezpath(&(Affine::scale(size) * &normalized)), rule) {
        Ok(filled) => has_interior_witness(&(Affine::scale(1.0 / size) * filled.to_bezpath()), &mut work),
        Err(_) => Some(careful),
    }
}

/// Where the copies of the source shapes go for a boundary `boundary` filled by `rule`, as
/// transforms from the document to the document, in paint order. `source` is the shapes' bounds
/// measured in [`RepeaterGrid::source_frame`]. In Grid, each transform scales the source to
/// fit [`RepeaterGrid::content`] percent of a cell, flips it across the grid's axes as
/// [`RepeaterGrid::flips`] says, turns it about its center by the backdrop's tone turn and
/// [`RepeaterGrid::copy_rotation`], and centers it on its cell. Apart from those turns, the shapes
/// keep the angle they have, so turning a whole Repeater turns each copy once.
/// Clipped, a cell is kept when its center, a corner or the middle of an edge is inside the
/// boundary, or its box meets the bounds of a boundary segment; unclipped, only when its center
/// is inside. The copies a layout keeps do not depend on the copy rotation.
/// At most [`MAX_REPEATER_CELLS`] are kept. Invalid options, an empty boundary, a source
/// with no size or traversal over the work limit give none, except that a scatter layout keeps
/// its copies as [`checked_repeater_transforms`] says.
pub fn repeater_transforms(grid: &RepeaterGrid, source: Rect, boundary: &BezPath, rule: FillRule) -> Vec<Affine> {
    checked_repeater_transforms(grid, source, boundary, rule).unwrap_or_default()
}

/// A layout whose transforms are all finite. Invalid geometry or options return `None`;
/// traversal beyond the work limit returns `None` too, so edits cannot accept a partial layout.
/// A scatter layout that runs out of work only after its first `count` candidates keeps the
/// copies it placed, which can be fewer than requested. A valid layout with no eligible cells
/// returns an empty vector.
pub fn checked_repeater_transforms(grid: &RepeaterGrid, source: Rect, boundary: &BezPath, rule: FillRule) -> Option<Vec<Affine>> {
    measured_repeater_transforms(grid, source, boundary, rule, None)
}

pub(crate) fn measured_repeater_transforms(
    grid: &RepeaterGrid,
    source: Rect,
    boundary: &BezPath,
    rule: FillRule,
    shared: Option<&dyn Fn(u64) -> Option<()>>,
) -> Option<Vec<Affine>> {
    Some(measured_repeater_instances(grid, source, boundary, rule, shared)?.into_iter().map(|instance| instance.transform).collect())
}

pub(crate) struct RepeatInstance {
    pub transform: Affine,
    /// The point where the layout sampled the backdrop for this copy, also used by backdrop
    /// source selection. With `None`, source selection samples at the copy's transformed source center.
    pub center: Option<Point>,
    pub color: Option<[u8; 3]>,
    pub ordinal: u64,
    /// A named Template area draws this source only; other layouts use the source policy.
    pub source: Option<usize>,
}

/// The backdrop's scale, tone turn in degrees and color for the copy centered at `center`.
fn backdrop_at(grid: &RepeaterGrid, center: Point) -> (f64, f64, Option<[u8; 3]>) {
    let backdrop = &grid.backdrop;
    if !backdrop.reads_art() {
        return (1.0, 0.0, None);
    }
    let rgb = backdrop.sample.as_ref().map_or([255; 3], |sample| sample.color(center));
    let (scale, turn) = backdrop.modifiers(rgb);
    (scale, turn, (backdrop.colorizer == BackdropMode::BackdropContent).then_some(rgb))
}

fn recursion_instances(
    grid: &RepeaterGrid,
    source: Rect,
    region: Rect,
    frame: Affine,
    index: &BoundaryIndex,
    shared: Option<&dyn Fn(u64) -> Option<()>>,
) -> Option<Vec<RepeatInstance>> {
    let handedness = if grid.reverse_rows { -1.0 } else { 1.0 };
    let from_layout = Affine::scale_non_uniform(1.0, handedness);
    let mut work = LayoutWork::new(MAX_REPEATER_WORK, shared);
    // Each backdrop sample takes one unit from the shared allowance; the leaf count limits the
    // samples a render takes.
    let tiles = checked_recursion_tiles(region, grid.recursion_options.spec(), |center| {
        work.prepare(1)?;
        Some(grid.backdrop_luminance_at(frame * (from_layout * center)).unwrap_or(1.0))
    })?;
    let mut result = Vec::new();
    let source_to_doc = grid.source_frame().inverse();
    let doc_to_boundary = frame.inverse();
    let to_origin = Affine::translate(-(source_to_doc * source.center()).to_vec2());
    let copy_turns = grid.copy_turns();
    // The copy turn acts after the tone turn and follows the grid axes' stretch.
    let copy = grid.copy_turn_in(rotate_deg(grid.angle));
    for (ordinal, tile) in tiles.into_iter().enumerate() {
        work.charge(1)?;
        let at = from_layout.transform_rect_bbox(tile.bounds).center();
        if !grid.clipped && !index.holds_center(at, &mut work)? {
            continue;
        }
        let center = frame * at;
        let (scale, tone_turn, mut color) = backdrop_at(grid, center);
        if grid.recursion_options.sample_colors {
            color = Some(grid.backdrop.sample.as_ref().map_or([255; 3], |sample| sample.color(center)));
        }
        let fit = |extent: f64, size: f64| if size > 0.0 { extent / size } else { f64::INFINITY };
        let fit = fit(tile.bounds.width(), source.width()).min(fit(tile.bounds.height(), source.height()));
        let scaling = Affine::scale(fit * grid.path_options.scaling / 100.0 * scale);
        let placed = |copy: Affine| Affine::translate(center.to_vec2()) * copy * rotate_deg(tone_turn) * scaling * to_origin;
        let transform = placed(copy);
        if !transform.is_finite() {
            return None;
        }
        if grid.clipped {
            let judged = if copy_turns { placed(Affine::IDENTITY) } else { transform };
            let bounds = (doc_to_boundary * judged * source_to_doc).transform_rect_bbox(source);
            if !index.overlaps_fill(bounds, &mut work)? {
                continue;
            }
        }
        result.push(RepeatInstance { transform, center: Some(center), color, ordinal: ordinal as u64, source: None });
    }
    Some(result)
}

/// The largest scale and rotation in degrees the backdrop gives a Template copy.
fn largest_template_modifiers(grid: &RepeaterGrid) -> (f64, f64) {
    let darkest = if grid.backdrop.sample.is_some() { [0; 3] } else { [255; 3] };
    grid.backdrop.modifiers(darkest)
}

/// How far the art of a Template copy can reach from the center of its area: fitted art is
/// centered and contained in its area, and the backdrop scales and turns it about that center.
pub(crate) fn template_copy_reach(grid: &RepeaterGrid) -> Option<f64> {
    let template = grid.template.as_deref()?;
    let (max_scale, _) = largest_template_modifiers(grid);
    let half_diagonal = template.areas().iter().fold(0.0_f64, |reach, area| reach.max(area.bounds.width().hypot(area.bounds.height()) / 2.0));
    Some(max_scale.max(1.0) * half_diagonal)
}

fn template_instances(
    grid: &RepeaterGrid,
    region: Rect,
    frame: Affine,
    index: &BoundaryIndex,
    sources: &[NamedTile<'_>],
    shared: Option<&dyn Fn(u64) -> Option<()>>,
) -> Option<Vec<RepeatInstance>> {
    let template = grid.template.as_deref()?;
    let (max_scale, max_rotation) = largest_template_modifiers(grid);
    let candidates = if grid.clipped && (max_scale > 1.0 || max_rotation != 0.0) {
        // Fitted art is centered and contained in its authored area. Account for
        // growth along each axis and for the other axis turning into it.
        let growth = (max_scale - 1.0).max(0.0);
        let turn = max_scale * max_rotation.abs().min(90.0).to_radians().sin();
        let reach = template.areas().iter().fold(Vec2::ZERO, |reach, area| {
            let x = area.bounds.width() / 2.0;
            let y = area.bounds.height() / 2.0;
            Vec2::new(reach.x.max(growth * x + turn * y), reach.y.max(growth * y + turn * x))
        });
        region.inflate(reach.x, reach.y)
    } else {
        region
    };
    let mut work = LayoutWork::new(MAX_REPEATER_WORK, shared);
    let mut result = Vec::new();
    let source_frame = grid.source_frame();
    let copy_turns = grid.copy_turns();
    // The copy turn acts after the tone turn and follows the grid axes' stretch.
    let copy = grid.copy_turn_in(Affine::IDENTITY);
    for placement in template.placements(candidates, sources, grid.reverse_rows)? {
        work.charge(1)?;
        let area = placement.area_transform.transform_rect_bbox(template.areas().get(placement.area)?.bounds);
        if !grid.clipped && !index.holds_center(area.center(), &mut work)? {
            continue;
        }
        let at = area.center().to_vec2();
        let center = frame * area.center();
        let (scale, tone_turn, color) = backdrop_at(grid, center);
        let adjustment = |copy: Affine| Affine::translate(at) * copy * rotate_deg(tone_turn) * Affine::scale(scale) * Affine::translate(-at);
        let turned = adjustment(copy);
        let transform = frame * turned * placement.art_transform * source_frame;
        if !transform.is_finite() {
            return None;
        }
        if grid.clipped {
            let source = sources.get(placement.source)?.bounds;
            let judged = if copy_turns { adjustment(Affine::IDENTITY) } else { turned };
            let bounds = (judged * placement.art_transform).transform_rect_bbox(source);
            if !index.overlaps_fill(bounds, &mut work)? {
                continue;
            }
        }
        result.push(RepeatInstance { transform, center: Some(center), color, ordinal: 0, source: Some(placement.source) });
    }
    Some(result)
}

/// The turn in degrees that [`rotate_deg`] applies for `degrees`. An angle within one whole turn comes
/// back as it is, and a larger one comes back in [-180, 180], so that a small turn added to it counts.
pub fn applied_turn(degrees: f64) -> f64 {
    if degrees.abs() <= 360.0 {
        return degrees;
    }
    let [cos, sin, ..] = rotate_deg(degrees).as_coeffs();
    sin.atan2(cos).to_degrees()
}

fn guide_instances(
    grid: &RepeaterGrid,
    source: Rect,
    local: &BezPath,
    frame: Affine,
    bounds: Rect,
    index: &BoundaryIndex,
    shared: Option<&dyn Fn(u64) -> Option<()>>,
) -> Option<Vec<RepeatInstance>> {
    let p = &grid.path_options;
    let around_boundary = grid.geometry == RepeaterGeometry::AlongPath && p.shape == GuideShape::Default;
    let nudge = index.edge.nudge;
    let reach = index.edge.slack.max(1e-6);
    // Accept points on the edge, where winding alone reports only one side. Each probe replaces the
    // nudge along one axis, so a point farther outside than `reach` stays out.
    let probes = [nudge, Vec2::new(reach, nudge.y), Vec2::new(-reach, nudge.y), Vec2::new(nudge.x, reach), Vec2::new(nudge.x, -reach)];
    let on_boundary = |at: Point, work_left: &mut LayoutWork<'_>| {
        for probe in probes {
            if index.inside_limited(index.rule, at + probe, work_left)? {
                return Some(true);
            }
        }
        Some(false)
    };
    let source_to_doc = grid.source_frame().inverse();
    let to_origin = Affine::translate(-(source_to_doc * source.center()).to_vec2());
    let doc_to_guide = frame.inverse();
    let handedness = if grid.reverse_rows { -1.0 } else { 1.0 };
    let local_to_guide = Affine::scale_non_uniform(1.0, handedness);
    let grid_axes = rotate_deg(grid.angle);
    // Added to a huge angle, the path's direction would round away.
    let art_turn = applied_turn(grid.angle) - applied_turn(grid.guide_art_angle);
    let aspect = grid.backdrop.tone_aspect;
    let copy_turn = grid.copy_turn();
    let mut work = LayoutWork::new(MAX_REPEATER_WORK, shared);
    let mut result = vec![];
    // Set when a copy's transform is not finite, which fails the layout rather than running out of work.
    let non_finite = std::cell::Cell::new(false);
    // The copy at a sampled placement, or `Some(None)` for one that a clipped boundary leaves out.
    // Each candidate is charged, rejected ones included. The caller sets the copy's ordinal, which
    // counts every candidate, so rejecting one does not change the others' sources.
    let instance = |place: crate::repeater_path::PathPlacement, work: &mut LayoutWork<'_>| {
        work.charge(1)?;
        let at = local_to_guide * place.at;
        let center = frame * at;
        let (scale, tone_turn, color) = backdrop_at(grid, center);
        let tangent = if p.rotate_by_path && !grid.geometry.is_scatter() { art_turn + handedness * place.angle.to_degrees() } else { 0.0 };
        // The tone and copy turns follow the grid axes' stretch, as in the Grid layout.
        let placed = |rotation: f64| {
            let turn = grid_axes
                * Affine::scale_non_uniform(aspect, 1.0)
                * rotate_deg(rotation)
                * Affine::scale_non_uniform(1.0 / aspect, 1.0)
                * grid_axes.inverse();
            Affine::translate(center.to_vec2()) * turn * rotate_deg(tangent) * Affine::scale(p.scaling / 100.0 * scale) * to_origin
        };
        let transform = placed(tone_turn + copy_turn);
        if !transform.is_finite() {
            non_finite.set(true);
            return None;
        }
        if !around_boundary && !on_boundary(at, work)? {
            // Judge boundary overlap before copy rotation so each layout keeps the same candidates.
            let judged = if copy_turn != 0.0 { placed(tone_turn) } else { transform };
            let copy = (doc_to_guide * judged * source_to_doc).transform_rect_bbox(source);
            if !(grid.clipped && index.overlaps(copy, work)?) {
                return Some(None);
            }
        }
        Some(Some(RepeatInstance { transform, center: Some(center), color, ordinal: 0, source: None }))
    };
    let mut next_ordinal = 0;
    let visit = |place, work: &mut LayoutWork<'_>| {
        if let Some(mut candidate) = instance(place, work)? {
            candidate.ordinal = next_ordinal;
            result.push(candidate);
        }
        next_ordinal += 1;
        Some(result.len() < MAX_REPEATER_CELLS)
    };
    if grid.geometry.is_scatter() {
        let backdrop = &grid.backdrop;
        let tone_scale = if backdrop.scaling == BackdropMode::BackdropContent { backdrop.scale_min.max(backdrop.scale_max) / 100.0 } else { 1.0 };
        // A tone turn in stretched grid axes can widen a copy by the stretch ratio. The copy rotation
        // is left out, so that it turns the copies where they are.
        let tone_stretch = if backdrop.rotate_by_tone && backdrop.tone_rotation != 0.0 { aspect.max(aspect.recip()) } else { 1.0 };
        let footprint = source.width().hypot(source.height()) * p.scaling / 100.0 * tone_scale * tone_stretch;
        // A candidate counts toward the scatter count only once it passes the boundary test. The
        // first `count` candidates judged must fit the work limit; running out of work on the
        // later ones, which replace candidates the boundary or the minimum separation rejected,
        // keeps the copies placed so far.
        let required = grid.scatter_options.count as usize;
        let mut judged = 0usize;
        let finished = grid.scatter_options.visit(grid.geometry, bounds, footprint, |place| {
            let ordinal = judged as u64;
            judged += 1;
            // A candidate the minimum separation rejects is still charged.
            let Some(place) = place else {
                work.charge(1)?;
                return Some(false);
            };
            let accepted = instance(place, &mut work)?;
            let kept = accepted.is_some();
            result.extend(accepted.map(|copy| RepeatInstance { ordinal, ..copy }));
            Some(kept)
        });
        // An exhausted shared allowance interrupts the measurement, and a copy without a finite
        // transform fails the layout, so the copies found so far are not a finished layout.
        if finished.is_none() && (judged <= required || work.interrupted || non_finite.get()) {
            return None;
        }
        return Some(result);
    } else if grid.geometry == RepeaterGeometry::Sunflower {
        // The selection keeps the copies it tested, so no candidate is measured twice.
        let mut exhausted = false;
        let mut kept = grid.radial_options.sunflower_select(bounds, p, source.height(), |index, place| {
            if exhausted {
                return None;
            }
            let copy = instance(place, &mut work).unwrap_or_else(|| {
                exhausted = true;
                None
            })?;
            Some(RepeatInstance { ordinal: index as u64, ..copy })
        });
        if exhausted {
            return None;
        }
        kept.truncate(MAX_REPEATER_CELLS);
        return Some(kept);
    }
    if grid.geometry.is_radial() {
        grid.radial_options.visit(grid.geometry, bounds, p, source.height(), &mut work, visit)?;
    } else if grid.geometry == RepeaterGeometry::Shapes {
        let guide = local_to_guide * local.clone();
        grid.shape_options.visit(&guide, bounds, p.spacing_mode(), p.shift, &mut work, visit)?;
    } else {
        let guide = local_to_guide * local.clone();
        p.visit(grid.geometry, &guide, bounds, source.height(), &mut work, visit)?;
    }
    Some(result)
}

pub(crate) fn measured_repeater_instances(
    grid: &RepeaterGrid,
    source: Rect,
    boundary: &BezPath,
    rule: FillRule,
    shared: Option<&dyn Fn(u64) -> Option<()>>,
) -> Option<Vec<RepeatInstance>> {
    measured_repeater_instances_with_sources(grid, source, boundary, rule, &[], shared)
}

pub(crate) fn measured_repeater_instances_with_sources(
    grid: &RepeaterGrid,
    source: Rect,
    boundary: &BezPath,
    rule: FillRule,
    sources: &[NamedTile<'_>],
    shared: Option<&dyn Fn(u64) -> Option<()>>,
) -> Option<Vec<RepeatInstance>> {
    if !grid.valid() {
        return None;
    }
    use craft_geom::kurbo::Shape;
    let (frame, local) = grid_frame_measured(grid, boundary, rule, shared)?;
    let bounds = local.bounding_box();
    let half = Vec2::new(bounds.width() / 2.0, bounds.height() / 2.0);
    // The boundary measured in the grid's frame with its bounds' center at the origin, where the
    // cells are, and the bounds of each of its segments.
    let local = Affine::translate(-bounds.center().to_vec2()) * local;
    LayoutWork::new(MAX_REPEATER_WORK, shared).prepare_index(local.elements().len())?;
    let mut index = BoundaryIndex::new(local.segments().collect(), rule);
    index.edge = EdgeRule::new(bounds, grid.reverse_rows);
    let region = Rect::from_center_size(Point::ZERO, bounds.size());
    if grid.geometry == RepeaterGeometry::Template {
        return template_instances(grid, region, frame, &index, sources, shared);
    }
    let size = source.size();
    if !(size.width.is_finite() && size.height.is_finite()) || (size.width <= 0.0 && size.height <= 0.0) {
        return None;
    }
    if grid.geometry == RepeaterGeometry::Recursion {
        return recursion_instances(grid, source, region, frame, &index, shared);
    }
    if grid.geometry != RepeaterGeometry::Grid {
        let guide = if grid.geometry == RepeaterGeometry::AlongPath && grid.path_options.shape == GuideShape::Default {
            frame.inverse() * boundary.clone()
        } else {
            local
        };
        return guide_instances(grid, source, &guide, frame, region, &index, shared);
    }
    let mut contour = BezPath::new();
    let mut components = vec![];
    for el in local.elements() {
        if matches!(el, craft_geom::kurbo::PathEl::MoveTo(_)) && !contour.elements().is_empty() {
            components.push(contour.bounding_box());
            contour = BezPath::new();
        }
        contour.push(*el);
    }
    if !contour.elements().is_empty() {
        components.push(contour.bounding_box());
    }
    index.components = components;
    let (hw, hh) = (grid.extent_w / 2.0, grid.extent_h / 2.0);
    let samples = [(0.0, 0.0), (-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh), (0.0, -hh), (hw, 0.0), (0.0, hh), (-hw, 0.0)];
    let keep = |c: &Cell, work: &mut LayoutWork<'_>| {
        if !grid.clipped {
            return index.holds_center(c.at, work);
        }
        for (dx, dy) in samples {
            if index.inside_limited(rule, Point::new(c.at.x + dx, c.at.y + dy), work)? {
                return Some(true);
            }
        }
        // A clipped cell that a segment of the boundary may cross is kept too: the clip cuts it.
        let cell = Rect::new(c.at.x - hw, c.at.y - hh, c.at.x + hw, c.at.y + hh);
        index.overlaps(cell, work)
    };
    let s = fit_scale(grid, source)?;
    let to_origin = Affine::translate(-source.center().to_vec2());
    let rotate = rotate_deg(grid.angle);
    let unrotate = rotate.inverse();
    cells_indexed(grid, half, Some(&index), shared, keep)?
        .into_iter()
        .map(|(c, ordinal)| {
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
            let center = frame * c.at;
            let backdrop = &grid.backdrop;
            let (scale, tone_turn, color) = backdrop_at(grid, center);
            let transform = Affine::translate(center.to_vec2())
                * rotate
                * Affine::scale_non_uniform(backdrop.tone_aspect, 1.0)
                * rotate_deg(tone_turn + grid.copy_turn())
                * Affine::scale_non_uniform(1.0 / backdrop.tone_aspect, 1.0)
                * flip
                * Affine::scale(s * scale)
                * to_origin
                * unrotate;
            transform.is_finite().then_some(RepeatInstance { transform, center: Some(center), color, ordinal, source: None })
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
    fn open_guide_layout_and_tangent_survive_whole_repeater_transforms() {
        let source = Rect::new(3.0, 7.0, 15.0, 11.0);
        let mut boundary = BezPath::new();
        boundary.move_to((0.0, 0.0));
        boundary.line_to((100.0, 0.0));
        boundary.line_to((100.0, 60.0));
        let mut grid = RepeaterGrid { geometry: RepeaterGeometry::AlongPath, clipped: false, ..RepeaterGrid::for_source(source) };
        grid.path_options.fixed_count = 4;
        grid.path_options.rotate_by_path = true;
        let copies = repeater_transforms(&grid, source, &boundary, FillRule::NonZero);
        let placed = centers(&copies, source);
        assert_eq!(placed.len(), 4);
        assert!(placed.iter().all(|p| p.y.abs() < 1e-8 || (p.x - 100.0).abs() < 1e-8));

        for xf in [Affine::rotate(std::f64::consts::FRAC_PI_4), Affine::scale_non_uniform(-1.0, 1.0)] {
            for original_geometry in [RepeaterGeometry::Grid, RepeaterGeometry::AlongPath] {
                let mut moved = grid.clone();
                moved.geometry = original_geometry;
                moved.transform(xf);
                moved.geometry = RepeaterGeometry::AlongPath;
                let new_source = (moved.source_frame() * xf).transform_rect_bbox(source);
                let new_copies = repeater_transforms(&moved, new_source, &(xf * boundary.clone()), FillRule::NonZero);
                assert_eq!(new_copies.len(), copies.len());
                for (before, after) in copies.iter().zip(new_copies) {
                    for p in [source.origin(), source.center()] {
                        assert!((after * (xf * p) - xf * (*before * p)).hypot() < 1e-7);
                    }
                }
            }
        }
    }

    /// How many copies `grid` places in a `width` by `height` boundary, unturned and then turned about
    /// its center by several angles.
    fn counts_when_turned(grid: &RepeaterGrid, source: Rect, width: f64, height: f64) -> Vec<(f64, usize)> {
        let boundary = square(Rect::new(40.0, 25.0, 40.0 + width, 25.0 + height));
        let center = Vec2::new(40.0 + width / 2.0, 25.0 + height / 2.0);
        [0.0_f64, 7.0, 15.0, 30.0, 33.3, 45.0, 60.0, 90.0, 123.0, 180.0, 211.0, 270.0, 315.0]
            .into_iter()
            .map(|degrees| {
                let turn = Affine::translate(center) * Affine::rotate(degrees.to_radians()) * Affine::translate(-center);
                let mut turned = grid.clone();
                turned.transform(turn);
                let placed = (turned.source_frame() * turn).transform_rect_bbox(source);
                let sources = [NamedTile { name: "tile", bounds: placed }];
                let boundary = turn * boundary.clone();
                let copies = measured_repeater_instances_with_sources(&turned, placed, &boundary, FillRule::NonZero, &sources, None);
                (degrees, copies.unwrap().len())
            })
            .collect()
    }

    #[test]
    fn turning_a_repeater_keeps_its_number_of_copies() {
        use crate::repeater_shapes::ShapeGuide;

        // Every size here divides evenly by the step that fills it, or ends on half a step for the
        // fixed tile count. `expected` is the number of copies in the unturned layout.
        let source = Rect::new(0.0, 0.0, 10.0, 2.5);
        let mut changed = vec![];
        let mut check = |name: &str, (width, height): (f64, f64), expected: usize, set: &dyn Fn(&mut RepeaterGrid)| {
            let mut grid = RepeaterGrid::for_source(source);
            set(&mut grid);
            let counts = counts_when_turned(&grid, source, width, height);
            if counts.iter().any(|(_, count)| *count != expected) {
                changed.push(format!("{name}, {expected} copies: {counts:?}"));
            }
        };
        check("sunflower", (100.0, 100.0), 64, &|g| g.geometry = RepeaterGeometry::Sunflower);
        for (geometry, shape, mode, expected) in [
            (RepeaterGeometry::OffsetPath, GuideShape::Line, PathMode::Distance, 63),
            (RepeaterGeometry::OffsetPath, GuideShape::Line, PathMode::Nodes, 18),
            (RepeaterGeometry::OffsetPath, GuideShape::Rectangle, PathMode::Distance, 40),
            (RepeaterGeometry::OffsetPath, GuideShape::Ellipse, PathMode::Distance, 32),
            (RepeaterGeometry::ZigZag, GuideShape::Line, PathMode::Distance, 96),
            (RepeaterGeometry::ZigZag, GuideShape::Line, PathMode::Nodes, 105),
            (RepeaterGeometry::Waves, GuideShape::Line, PathMode::Distance, 96),
            (RepeaterGeometry::Waves, GuideShape::Line, PathMode::Nodes, 105),
            (RepeaterGeometry::Concentric, GuideShape::Line, PathMode::Distance, 37),
        ] {
            check(&format!("{geometry:?} {shape:?} {mode:?}"), (80.0, 60.0), expected, &|g| {
                g.geometry = geometry;
                g.path_options.shape = shape;
                g.path_options.mode = mode;
                g.path_options.gap = 5.0;
                g.radial_options.gap = 10.0;
            });
        }
        for (guide, ring_spacing, expected) in
            [(ShapeGuide::Circle, 12.5, 65), (ShapeGuide::Rectangle, 12.5, 80), (ShapeGuide::Rectangle, -12.5, 80), (ShapeGuide::Boundary, -12.5, 80)]
        {
            check(&format!("{guide:?} rings {ring_spacing} pt apart"), (100.0, 100.0), expected, &|g| {
                g.geometry = RepeaterGeometry::Shapes;
                g.shape_options.guide = guide;
                g.shape_options.ring_spacing = ring_spacing;
            });
        }
        check("recursion", (96.0, 64.0), 6, &|g| g.geometry = RepeaterGeometry::Recursion);
        check("template", (100.0, 60.0), 15, &|g| {
            let area = crate::repeater_template::TemplateArea { name: "tile".into(), bounds: Rect::new(0.0, 0.0, 20.0, 20.0) };
            g.geometry = RepeaterGeometry::Template;
            g.template = RepeaterTemplate::new(vec![area]).map(Box::new);
        });
        check("grid with a fixed tile count", (90.0, 70.0), 20, &|g| {
            (g.extent_w, g.space_x, g.extent_h, g.space_y) = (16.0, 4.0, 16.0, 4.0);
            g.fixed_tile_count = true;
        });
        assert!(changed.is_empty(), "{}", changed.join("\n"));
    }

    #[test]
    fn copies_on_the_boundarys_edge_follow_a_turn_and_a_mirror() {
        use crate::repeater_shapes::ShapeGuide;

        // Every layout here puts the center or the cell edge of some copies exactly on the edge of the
        // boundary. `expected` is the number of copies in the unturned layout.
        let source = Rect::new(0.0, 0.0, 10.0, 2.5);
        let diamond = |r: Rect| {
            let c = r.center();
            let mut path = BezPath::new();
            path.move_to((c.x, r.y0));
            for corner in [(r.x1, c.y), (c.x, r.y1), (r.x0, c.y)] {
                path.line_to(corner);
            }
            path.close_path();
            path
        };
        let mut changed = vec![];
        let mut check = |name: &str, (width, height): (f64, f64), expected: usize, set: &dyn Fn(&mut RepeaterGrid)| {
            let mut grid = RepeaterGrid::for_source(source);
            set(&mut grid);
            // Documents place boundaries near the origin and far from it.
            for origin in [Point::new(40.0, 25.0), Point::new(-9137.3, 7001.7)] {
                let bounds = Rect::from_origin_size(origin, (width, height));
                let boundary = if name.ends_with("diamond") { diamond(bounds) } else { square(bounds) };
                let center = origin.to_vec2() + Vec2::new(width, height) / 2.0;
                let layout = |xf: Affine| {
                    let mut moved = grid.clone();
                    moved.transform(xf);
                    let placed = (moved.source_frame() * xf).transform_rect_bbox(source);
                    let sources = [NamedTile { name: "tile", bounds: placed }];
                    measured_repeater_instances_with_sources(&moved, placed, &(xf * boundary.clone()), FillRule::NonZero, &sources, None).unwrap()
                };
                let before = layout(Affine::IDENTITY);
                if before.len() != expected {
                    changed.push(format!("{name} at {origin:?}: {} copies instead of {expected}", before.len()));
                }
                let turns = [7.0_f64, 15.0, 30.0, 33.3, 45.0, 60.0, 90.0, 123.0, 180.0, 211.0, 270.0, 315.0].map(|d| Affine::rotate(d.to_radians()));
                let mirrors =
                    [Affine::scale_non_uniform(-1.0, 1.0), Affine::scale_non_uniform(1.0, -1.0), Affine::new([0.6, 0.8, 0.8, -0.6, 0.0, 0.0])];
                for linear in turns.into_iter().chain(mirrors) {
                    let xf = Affine::translate(center) * linear * Affine::translate(-center);
                    let after = layout(xf);
                    // Each copy moves and turns with the Repeater and keeps its place in the paint order.
                    let same = before.len() == after.len()
                        && before.iter().zip(&after).all(|(b, a)| {
                            let moved = |p: Point| (a.transform * (xf * p) - xf * (b.transform * p)).hypot() < 1e-5;
                            moved(source.center()) && moved(source.origin()) && a.ordinal == b.ordinal
                        });
                    if !same {
                        changed.push(format!("{name} at {origin:?}: {} copies became {} under {linear:?}", before.len(), after.len()));
                    }
                }
            }
        };
        for (name, extent, space, shift, clipped, expected) in [
            ("centers on the edges", 20.0, 5.0, 0.0, false, 16),
            ("shifted centers on the edges", 16.0, 4.0, 50.0, false, 25),
            ("cells that end on the edges", 20.0, 0.0, 0.0, true, 49),
            ("overlapping cells", 20.0, -10.0, 0.0, true, 169),
        ] {
            for vertical_first in [false, true] {
                check(&format!("{name}, vertical first {vertical_first}"), (100.0, 100.0), expected, &|g| {
                    (g.extent_w, g.extent_h, g.space_x, g.space_y) = (extent, extent, space, space);
                    (g.shift_x, g.clipped, g.vertical_first) = (shift, clipped, vertical_first);
                });
            }
        }
        // 25 centers lie inside and 16 on the sloped edges, of which the edge rule keeps the 7 on the left.
        check("diamond", (100.0, 100.0), 32, &|g| {
            (g.extent_w, g.extent_h, g.space_x, g.space_y) = (10.0, 10.0, 2.5, 2.5);
            g.clipped = false;
        });
        // Edges that fall 1 in 16: 21 centers inside and 5 of the 10 on the edges.
        check("flat diamond", (200.0, 12.5), 26, &|g| {
            (g.extent_w, g.extent_h, g.space_x, g.space_y) = (10.0, 2.0, 10.0, 0.5);
            g.clipped = false;
        });
        // Edges that fall 2 in 33: 11 centers inside and 3 of the 6 on the edges.
        check("flatter diamond", (165.0, 10.0), 14, &|g| {
            (g.extent_w, g.extent_h, g.space_x, g.space_y) = (10.0, 2.0, 6.5, 2.0);
            g.clipped = false;
        });
        // Edges that fall 1 in 160: 7 centers inside and 2 of the 4 on the edges.
        check("flattest diamond", (1600.0, 10.0), 9, &|g| {
            (g.extent_w, g.extent_h, g.space_x, g.space_y) = (10.0, 2.0, 310.0, 1.0);
            g.clipped = false;
        });
        // The guides have a node on each corner, and the edge rule leaves out the bottom right one.
        for (geometry, expected) in [(RepeaterGeometry::OffsetPath, 17), (RepeaterGeometry::ZigZag, 104), (RepeaterGeometry::Waves, 104)] {
            check(&format!("{geometry:?} on its nodes"), (80.0, 60.0), expected, &|g| {
                g.geometry = geometry;
                g.path_options.mode = PathMode::Nodes;
                g.path_options.gap = 5.0;
                g.path_options.rotate_by_path = true;
                g.clipped = false;
            });
        }
        check("rectangle rings", (100.0, 100.0), 79, &|g| {
            g.geometry = RepeaterGeometry::Shapes;
            g.shape_options.guide = ShapeGuide::Rectangle;
            g.clipped = false;
        });
        check("template", (80.0, 60.0), 12, &|g| {
            let area = crate::repeater_template::TemplateArea { name: "tile".into(), bounds: Rect::new(-10.0, -10.0, 10.0, 10.0) };
            g.geometry = RepeaterGeometry::Template;
            g.template = RepeaterTemplate::new(vec![area]).map(Box::new);
            g.clipped = false;
        });
        assert!(changed.is_empty(), "{}", changed.join("\n"));
    }

    #[test]
    fn copies_just_outside_the_boundary_stay_out_far_from_the_origin() {
        // The outer columns are 0.0008 pt outside a boundary a million points from the origin.
        let source = Rect::new(0.0, 0.0, 20.0, 20.0);
        let center = Vec2::new(1_000_000.0, 0.0);
        let boundary = square(Rect::from_center_size(center.to_point(), (99.9984, 100.0)));
        let mut grid = RepeaterGrid::for_source(source);
        (grid.extent_w, grid.extent_h, grid.space_x, grid.space_y) = (20.0, 20.0, 5.0, 5.0);
        grid.clipped = false;
        for degrees in [0.0_f64, 33.3, 45.0, 90.0] {
            let xf = Affine::translate(center) * Affine::rotate(degrees.to_radians()) * Affine::translate(-center);
            let mut turned = grid.clone();
            turned.transform(xf);
            let placed = (turned.source_frame() * xf).transform_rect_bbox(source);
            let copies = measured_repeater_instances(&turned, placed, &(xf * boundary.clone()), FillRule::NonZero, None).unwrap();
            assert_eq!(copies.len(), 12, "turned {degrees} degrees");
        }
    }

    #[test]
    fn guide_nodes_just_outside_the_boundary_stay_out_far_from_the_origin() {
        // The zigzag's nodes are 0.0008 pt above and below the boundary.
        let source = Rect::new(0.0, 0.0, 4.0, 4.0);
        let mut grid = RepeaterGrid::for_source(source);
        grid.geometry = RepeaterGeometry::ZigZag;
        grid.clipped = false;
        grid.path_options.mode = PathMode::Nodes;
        (grid.path_options.fixed_segments, grid.path_options.frequency, grid.path_options.amplitude) = (1, 1.0, 10.0008);
        let count = |x: f64| {
            let boundary = square(Rect::from_center_size((x, 0.0), (60.0, 20.0)));
            centers(&repeater_transforms(&grid, source, &boundary, FillRule::NonZero), source).len()
        };
        assert_eq!(count(1_000_000.0), count(0.0));
    }

    #[test]
    fn a_narrow_strip_keeps_the_column_on_its_left_edge() {
        // The strip starts at the column 9.9 pt left of the center. The two corner squares give the
        // boundary its bounds.
        let left = -99.0 * 0.1;
        for vertical_first in [false, true] {
            let mut boundary = square(Rect::new(-10.0, -10.0, -9.95, -9.95));
            boundary.extend(square(Rect::new(9.95, 9.95, 10.0, 10.0)));
            boundary.extend(square(Rect::new(left, -1.0, left + 0.03, 1.0)));
            let g = RepeaterGrid { clipped: false, vertical_first, extent_w: 0.1, extent_h: 0.1, ..grid(0.1, 0.0) };
            let source = Rect::new(0.0, 0.0, 0.1, 0.1);
            let column = centers(&repeater_transforms(&g, source, &boundary, FillRule::NonZero), source)
                .iter()
                .filter(|p| (p.x + 9.9).abs() < 1e-6 && p.y.abs() < 0.95)
                .count();
            assert_eq!(column, 19, "vertical first {vertical_first}");
        }
    }

    #[test]
    fn repeater_revision_rejected_boxes_spend_work() {
        let path = square(Rect::new(0.0, 0.0, 10.0, 10.0));
        let index = BoundaryIndex::new(path.segments().collect(), FillRule::NonZero);
        // The root overlaps, but the first segment box does not reach this ray.
        assert_eq!(index.inside_limited(FillRule::NonZero, Point::new(5.0, 5.0), &mut LayoutWork::new(2, None)), None);
        assert_eq!(index.inside_limited(FillRule::NonZero, Point::new(5.0, 5.0), &mut LayoutWork::new(100, None)), Some(true));
        assert_eq!(index.inside_limited(FillRule::NonZero, Point::new(-5.0, 5.0), &mut LayoutWork::new(100, None)), Some(false));
        assert!(index.spans(5.0, false, 0.0, 0.0, &mut LayoutWork::new(2, None)).is_none());
        assert_eq!(index.overlaps(Rect::new(2.0, 2.0, 3.0, 3.0), &mut LayoutWork::new(1, None)), None);
        assert_eq!(index.overlaps(Rect::new(2.0, 2.0, 3.0, 3.0), &mut LayoutWork::new(100, None)), Some(false));
        assert_eq!(index.overlaps(Rect::new(-1.0, -1.0, 1.0, 1.0), &mut LayoutWork::new(100, None)), Some(true));
        let mut complex = path.clone();
        complex.extend(square(Rect::new(20.0, 20.0, 30.0, 30.0)));
        complex.extend(square(Rect::new(40.0, 40.0, 50.0, 50.0)));
        let tree = BoundaryIndex::new(complex.segments().collect(), FillRule::NonZero);
        assert_eq!(tree.inside_limited(FillRule::NonZero, Point::new(5.0, 5.0), &mut LayoutWork::new(2, None)), None);
        assert_eq!(tree.inside_limited(FillRule::NonZero, Point::new(5.0, 5.0), &mut LayoutWork::new(100, None)), Some(true));
    }

    #[test]
    fn repeater_revision_sparse_distant_components() {
        let step = 1.0 / 1024.0;
        let source = Rect::new(0.0, 0.0, step, step);
        let mut g = grid(1.0, 0.0);
        g.extent_w = step;
        g.extent_h = step;
        g.clipped = false;
        for vertical in [false, true] {
            g.vertical_first = vertical;
            let mut boundary = square(Rect::new(0.0, 0.0, 4.0 * step, 4.0 * step));
            boundary.extend(square(Rect::new(3000.0, 0.0, 3000.0 + 4.0 * step, 4.0 * step)));
            let copies = checked_repeater_transforms(&g, source, &boundary, FillRule::NonZero).unwrap();
            assert!(copies.iter().any(|m| (*m * source.center()).x < 1.0));
            assert!(copies.iter().any(|m| (*m * source.center()).x > 2999.0));
            g.extent_w = 1e-30;
            assert!(checked_repeater_transforms(&g, source, &boundary, FillRule::NonZero).is_none());
            g.extent_w = step;
        }
        let ranges = vec![(-3, 0), (0, 2), (5, 8)];
        assert_eq!(merge_ranges(ranges.clone(), &mut LayoutWork::new(100, None)), Some(vec![(-3, 2), (5, 8)]));
        assert!(merge_ranges(ranges, &mut LayoutWork::new(0, None)).is_none());
        assert!(merge_ranges(vec![], &mut LayoutWork::new(0, None)).unwrap().is_empty());
        let fitted = cell_axis(true, 1_500_000.0, 1.0, 1.0, 0.0, false).unwrap();
        assert!(fitted.3 > 1_000_000, "fixed counts are not silently capped either");
        assert!(fitted.0 <= 1.0, "the requested step is preserved when the count fits exactly");
        for reverse in [false, true] {
            assert!(cell_axis(true, 5.0, 1.0, 1.0, 0.0, reverse).is_some());
            assert!(cell_axis(true, 1e30, 1.0, 1.0, 0.0, reverse).is_none());
        }
    }

    #[test]
    fn repeater_revision_fit_uses_every_positive_dimension() {
        let mut g = grid(1.0, 0.0);
        g.extent_w = 1e-10;
        g.extent_h = 10.0;
        assert!(fit_scale(&g, Rect::new(0.0, 0.0, 5e-10, 10.0)).unwrap() < 0.21);
        assert_eq!(fit_scale(&g, Rect::new(0.0, 0.0, 0.0, 10.0)), Some(1.0));
        assert!(fit_scale(&g, Rect::ZERO).is_none());
        g.extent_w = 1.0;
        g.extent_h = 1.0;
        let tiny = Rect::new(0.0, 0.0, 1e-10, 1e-10);
        assert!(!checked_repeater_transforms(&g, tiny, &square(Rect::new(0.0, 0.0, 2.0, 2.0)), FillRule::NonZero).unwrap().is_empty());
    }

    #[test]
    fn repeater_review_scaled_shifts_must_be_finite() {
        let boundary = square(Rect::new(0.0, 0.0, 100.0, 100.0));
        let source = Rect::new(0.0, 0.0, 10.0, 10.0);
        for vertical_first in [false, true] {
            for y_axis in [false, true] {
                let mut g = grid(10.0, 10.0);
                g.vertical_first = vertical_first;
                if y_axis {
                    g.extent_h = 1e308;
                    g.space_y = 0.0;
                    g.shift_y = 1000.0;
                } else {
                    g.extent_w = 1e308;
                    g.space_x = 0.0;
                    g.shift_x = 1000.0;
                }
                assert!(g.valid());
                assert!(checked_repeater_transforms(&g, source, &boundary, FillRule::NonZero).is_none());
                assert!(repeater_transforms(&g, source, &boundary, FillRule::NonZero).is_empty());
                g.fixed_tile_count = true;
                assert!(checked_repeater_transforms(&g, source, &boundary, FillRule::NonZero).is_some(), "fitted steps stay finite");
            }
        }
    }

    #[test]
    fn fixed_closed_offset_stripes_nest_inside_a_rectangle() {
        let source = Rect::new(0.0, 0.0, 10.0, 10.0);
        let area = Rect::new(0.0, 0.0, 160.0, 100.0);
        let boundary = square(area);
        let mut grid = RepeaterGrid { geometry: RepeaterGeometry::OffsetPath, clipped: false, ..RepeaterGrid::for_source(source) };
        grid.path_options.proportional_scaling = false;
        grid.path_options.fixed_stripes = 2;
        grid.path_options.fixed_count = 4;
        for (shape, mode) in [(GuideShape::Rectangle, PathMode::Nodes), (GuideShape::Ellipse, PathMode::Distance)] {
            grid.path_options.shape = shape;
            grid.path_options.mode = mode;
            let copies = repeater_transforms(&grid, source, &boundary, FillRule::NonZero);
            assert_eq!(copies.len(), 8, "{shape:?}");
            let centers = centers(&copies, source);
            let ring_bounds = |points: &[Point]| points.iter().fold(Rect::from_points(points[0], points[0]), |r, &p| r.union_pt(p));
            let outer = ring_bounds(&centers[..4]);
            let inner = ring_bounds(&centers[4..]);
            assert!(area.inflate(-1.0, -1.0).contains_rect(outer), "{shape:?}: {outer:?}");
            assert!(outer.inflate(-1.0, -1.0).contains_rect(inner), "{shape:?}: {inner:?}");
            assert!(outer.width() > outer.height() && inner.width() > inner.height(), "{shape:?}");
        }
    }

    #[test]
    fn along_path_ellipse_does_not_place_two_nodes_at_the_seam() {
        let source = Rect::new(0.0, 0.0, 10.0, 10.0);
        let boundary = square(Rect::new(0.0, 0.0, 160.0, 100.0));
        let mut grid = RepeaterGrid { geometry: RepeaterGeometry::AlongPath, clipped: false, ..RepeaterGrid::for_source(source) };
        grid.path_options.shape = GuideShape::Ellipse;
        grid.path_options.mode = PathMode::Nodes;
        let points = centers(&repeater_transforms(&grid, source, &boundary, FillRule::NonZero), source);
        assert!(points.len() >= 4);
        assert!(points[0].distance(*points.last().unwrap()) > 1e-7);
    }

    #[test]
    fn wave_clipping_keeps_copies_that_reach_the_boundary_from_outside() {
        let source = Rect::new(0.0, 0.0, 10.0, 10.0);
        let boundary = square(Rect::new(0.0, 0.0, 60.0, 20.0));
        let mut grid = RepeaterGrid { geometry: RepeaterGeometry::Waves, clipped: false, ..RepeaterGrid::for_source(source) };
        grid.path_options.fixed_count = 12;
        grid.path_options.fixed_segments = 1;
        grid.path_options.frequency = 1.0;
        grid.path_options.amplitude = 13.0;
        let whole = repeater_transforms(&grid, source, &boundary, FillRule::NonZero);
        grid.clipped = true;
        let clipped = repeater_transforms(&grid, source, &boundary, FillRule::NonZero);
        assert!(!whole.is_empty());
        assert_eq!(clipped.len(), 12);
        assert!(clipped.len() > whole.len());
    }

    #[test]
    fn radial_guide_clipping_reaches_copies_after_a_long_rejected_prefix() {
        let source = Rect::new(-5.0, -5.0, 5.0, 5.0);
        let edge = 950.0;
        let mut boundary = square(Rect::new(edge, -2.0, 1000.0, 2.0));
        boundary.extend(square(Rect::new(-1000.0, 1.0, -999.0, 2.0)));
        let mut grid = RepeaterGrid { geometry: RepeaterGeometry::SwirlingLines, clipped: false, ..RepeaterGrid::for_source(source) };
        // Each rejected candidate's boundary probes are charged to the layout's work allowance, so
        // the prefix is kept within it; radial_layout's tests cover a prefix past the drawing cap.
        grid.path_options.spacing = 0.25;
        grid.radial_options.arms = 1;
        grid.radial_options.twirl = 0.0;
        assert!((edge - source.width() / 2.0) / grid.path_options.spacing > 3_000.0);

        let whole = checked_repeater_transforms(&grid, source, &boundary, FillRule::NonZero).unwrap();
        grid.clipped = true;
        let clipped = checked_repeater_transforms(&grid, source, &boundary, FillRule::NonZero).unwrap();
        assert!(!whole.is_empty());
        assert!(clipped.len() > whole.len());
        assert!((clipped[0] * source.center()).x < edge);
        assert!((whole[0] * source.center()).x >= edge - 1e-6);
    }

    #[test]
    fn sunflower_fills_the_fixed_count_inside_a_circle() {
        let source = Rect::new(0.0, 0.0, 10.0, 10.0);
        let boundary = shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
        let mut grid = RepeaterGrid { geometry: RepeaterGeometry::Sunflower, clipped: false, ..RepeaterGrid::for_source(source) };
        for (count, density) in [(2, 1.0), (24, 1.0), (1000, 8.0)] {
            grid.path_options.fixed_count = count;
            grid.radial_options.density = density;
            let transforms = repeater_transforms(&grid, source, &boundary, FillRule::NonZero);
            let placed = centers(&transforms, source);
            assert_eq!(placed.len(), count as usize);
            assert!(placed.iter().all(|p| inside(&boundary, FillRule::NonZero, *p)));
        }
    }

    #[test]
    fn clipped_sunflower_keeps_copies_overlapping_the_circle_from_outside() {
        let source = Rect::new(0.0, 0.0, 40.0, 40.0);
        let boundary = shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
        let mut grid = RepeaterGrid { geometry: RepeaterGeometry::Sunflower, ..RepeaterGrid::for_source(source) };
        grid.path_options.fixed_count = 24;
        let transforms = repeater_transforms(&grid, source, &boundary, FillRule::NonZero);
        assert_eq!(transforms.len(), 24);
        assert!(centers(&transforms, source).iter().any(|p| !inside(&boundary, FillRule::NonZero, *p)));
    }

    #[test]
    fn repeater_review_rejected_curve_candidates_have_a_work_bound() {
        let mut boundary = BezPath::new();
        boundary.move_to((-1.0, -1.0));
        boundary.curve_to((-1.0, 1.0), (1.0, -1.0), (1.0, 1.0));
        boundary.line_to((1.0 + 1e-9, 1.0));
        boundary.curve_to((1.0 + 1e-9, -1.0), (-1.0 + 1e-9, 1.0), (-1.0 + 1e-9, -1.0));
        boundary.close_path();
        let index = BoundaryIndex::new(boundary.segments().collect(), FillRule::NonZero);
        for vertical_first in [false, true] {
            let g = RepeaterGrid { extent_w: 1e-6, extent_h: 1e-6, vertical_first, clipped: false, ..grid(1.0, 0.0) };
            let mut visited = 0;
            let result = cells_indexed(&g, Vec2::new(1.0, 1.0), Some(&index), None, |_, _| {
                visited += 1;
                // Also stops the deliberately broken version before its trillion-cell scan.
                assert!(visited <= MAX_REPEATER_WORK, "rejected candidates exceeded the work limit");
                Some(visited == 1)
            });
            assert!(visited > MAX_REPEATER_CELLS, "exercise rejected work rather than the copy limit");
            assert!(result.is_none(), "do not return the accepted prefix as a successful layout");
        }
    }

    #[test]
    fn repeater_review_empty_rows_have_a_work_bound() {
        let mut boundary = square(Rect::new(-1.0, -1.0, -1.0 + 1e-9, -1.0 + 1e-9));
        boundary.extend(square(Rect::new(1.0 - 1e-9, 1.0 - 1e-9, 1.0, 1.0)));
        // Keep one broad component to exercise empty rows, independently of component pruning.
        let index = BoundaryIndex::new(boundary.segments().collect(), FillRule::NonZero);
        let g = RepeaterGrid { extent_w: 1e-6, extent_h: 1e-6, clipped: false, ..grid(1.0, 0.0) };
        let mut visited = 0;
        let result = cells_indexed(&g, Vec2::new(1.0, 1.0), Some(&index), None, |_, _| {
            visited += 1;
            Some(false)
        });
        assert!(visited < MAX_REPEATER_CELLS, "the exhausted work was in empty rows");
        assert!(result.is_none());
    }

    #[test]
    fn repeater_review_thin_filled_regions_survive_area_validation() {
        let mut boundary = square(Rect::new(0.0, 0.0, 1.0, 1.0));
        boundary.extend(square(Rect::new(1e-9, 1e-9, 1.0 - 1e-9, 1.0 - 1e-9)));
        assert!(boundary_has_area(&boundary, FillRule::EvenOdd));
    }

    #[test]
    fn repeater_review_intersecting_boundaries_keep_off_midpoint_lobes() {
        let mut curved = BezPath::new();
        curved.move_to((0.0, 0.0));
        curved.curve_to((30.0, 30.0), (70.0, -30.0), (100.0, 0.0));
        curved.line_to((100.0, 100.0));
        curved.line_to((0.0, 100.0));
        curved.close_path();
        let src = Rect::new(0.0, 0.0, 1.0, 1.0);
        for rule in [FillRule::EvenOdd, FillRule::NonZero] {
            let mut boundary = square(Rect::new(0.0, 0.0, 100.0, 100.0));
            boundary.extend(if rule == FillRule::NonZero { curved.reverse_subpaths() } else { curved.clone() });
            for scale in [1e-10, 1.0, 1e10] {
                let boundary = Affine::scale(scale) * &boundary;
                assert!(boundary_has_area(&boundary, rule), "rule={rule:?}, scale={scale}");
                for clipped in [false, true] {
                    let g = RepeaterGrid { extent_w: 5.0 * scale, extent_h: 5.0 * scale, clipped, ..grid(5.0, 0.0) };
                    assert!(!repeater_transforms(&g, src, &boundary, rule).is_empty());
                }
            }
            // An identical second copy really does cancel under parity.
            let mut canceled = boundary.clone();
            canceled.extend(boundary);
            assert!(!boundary_has_area(&canceled, FillRule::EvenOdd));
        }
    }

    #[test]
    fn repeater_review_sparse_components_keep_late_cells() {
        let src = Rect::new(0.0, 0.0, 1.0, 1.0);
        let mut boundary = square(Rect::new(0.0, 0.0, 10.0, 10.0));
        boundary.extend(square(Rect::new(1991.0, 991.0, 2001.0, 1001.0)));
        for vertical_first in [false, true] {
            let g = RepeaterGrid { clipped: false, vertical_first, ..grid(1.0, 0.0) };
            let v = repeater_transforms(&g, src, &boundary, FillRule::NonZero);
            assert_eq!(v.len(), 200);
            assert!(centers(&v, src).iter().any(|p| p.x > 1990.0));
        }
        // Components further from the center than a million steps keep their cells too.
        let mut far = square(Rect::new(-1_500_005.0, 0.0, -1_499_995.0, 10.0));
        far.extend(square(Rect::new(1_499_995.0, 0.0, 1_500_005.0, 10.0)));
        for vertical_first in [false, true] {
            let g = RepeaterGrid { clipped: false, vertical_first, ..grid(1.0, 0.0) };
            let v = repeater_transforms(&g, src, &far, FillRule::NonZero);
            assert_eq!(v.len(), 200);
            let centers = centers(&v, src);
            assert!(centers.iter().any(|p| p.x < -1_499_000.0) && centers.iter().any(|p| p.x > 1_499_000.0));
        }
        // Long strips between two columns hold no cell center and do not use up the work limit.
        let mut strips = square(Rect::new(0.0, 0.0, 10.0, 10.0));
        strips.extend(square(Rect::new(5.2, -3_000_000.0, 5.8, -1_500_000.0)));
        strips.extend(square(Rect::new(5.2, 1_500_000.0, 5.8, 3_000_000.0)));
        let g = RepeaterGrid { clipped: false, ..grid(1.0, 0.0) };
        let v = repeater_transforms(&g, src, &strips, FillRule::NonZero);
        assert!(!v.is_empty());
        assert!(centers(&v, src).iter().all(|p| (0.0..=10.0).contains(&p.y)));
        // Nor do strips that end at a column, closer to it than the rounding the edge rule allows.
        for right in [5.999_999, 6.0, 6.000_2] {
            let mut strips = square(Rect::new(0.0, 0.0, 10.0, 10.0));
            strips.extend(square(Rect::new(5.2, -3_000_000.0, right, -1_500_000.0)));
            strips.extend(square(Rect::new(5.2, 1_500_000.0, right, 3_000_000.0)));
            let v = repeater_transforms(&g, src, &strips, FillRule::NonZero);
            assert!(!v.is_empty(), "{right}");
            assert!(centers(&v, src).iter().all(|p| (0.0..=10.0).contains(&p.y)), "{right}");
        }
    }

    #[test]
    fn repeater_review_diagonal_keeps_cells_after_rejections() {
        let src = Rect::new(0.0, 0.0, 1.0, 1.0);
        let mut diagonal = BezPath::new();
        diagonal.move_to((0.0, 0.0));
        diagonal.line_to((7000.0, 7000.0));
        diagonal.line_to((7010.0, 7000.0));
        diagonal.line_to((10.0, 0.0));
        diagonal.close_path();
        let v = repeater_transforms(&RepeaterGrid { clipped: false, ..grid(10.0, 0.0) }, src, &diagonal, FillRule::NonZero);
        assert!(v.len() > 600);
        assert!(centers(&v, src).iter().any(|p| p.y > 6900.0));
    }

    #[test]
    fn repeater_review_indexed_traversal_matches_unpruned_order() {
        use craft_geom::kurbo::Shape;
        let src = Rect::new(-0.5, -0.5, 0.5, 0.5);
        let mut boundary = square(Rect::new(0.0, 0.0, 100.0, 100.0));
        boundary.extend(square(Rect::new(20.0, 20.0, 80.0, 80.0)));
        for vertical_first in [false, true] {
            for reverse_rows in [false, true] {
                for clipped in [false, true] {
                    for shift in [-150.0, 0.0, 150.0] {
                        let g = RepeaterGrid { vertical_first, reverse_rows, clipped, shift_x: shift, shift_y: -shift, ..grid(10.0, 2.0) };
                        let (frame, local) = grid_frame(&g, &boundary, FillRule::EvenOdd).unwrap();
                        let b = local.bounding_box();
                        let local = Affine::translate(-b.center().to_vec2()) * local;
                        let keep = |c: &Cell| {
                            if !clipped {
                                return inside(&local, FillRule::EvenOdd, c.at + EdgeRule::new(b, reverse_rows).nudge);
                            }
                            let offsets =
                                [(0.0, 0.0), (-5.0, -5.0), (5.0, -5.0), (5.0, 5.0), (-5.0, 5.0), (0.0, -5.0), (5.0, 0.0), (0.0, 5.0), (-5.0, 0.0)];
                            offsets.iter().any(|(x, y)| inside(&local, FillRule::EvenOdd, c.at + Vec2::new(*x, *y)))
                                || local.segments().any(|s| {
                                    let a = s.bounding_box();
                                    let b = Rect::new(c.at.x - 5.0, c.at.y - 5.0, c.at.x + 5.0, c.at.y + 5.0);
                                    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
                                })
                        };
                        let expected: Vec<Point> =
                            cells(&g, Vec2::new(b.width() / 2.0, b.height() / 2.0), keep).iter().map(|c| frame * c.at).collect();
                        let got = centers(&repeater_transforms(&g, src, &boundary, FillRule::EvenOdd), src);
                        assert_eq!(got, expected, "vertical={vertical_first}, reverse={reverse_rows}, clipped={clipped}, shift={shift}");
                    }
                }
            }
        }
    }

    #[test]
    fn repeater_review_index_prunes_distant_segments() {
        let mut path = BezPath::new();
        for i in 0..500 {
            path.extend(square(Rect::new(0.0, i as f64 * 10.0, 2.0, i as f64 * 10.0 + 2.0)));
        }
        let index = BoundaryIndex::new(path.segments().collect(), FillRule::NonZero);
        SEGMENT_QUERIES.with(|n| n.set(0));
        assert!(index.inside(FillRule::NonZero, Point::new(1.0, 1.0)));
        let mut work = LayoutWork::new(MAX_REPEATER_WORK, None);
        assert!(!index.overlaps(Rect::new(100.0, 100.0, 101.0, 101.0), &mut work).unwrap());
        SEGMENT_QUERIES.with(|n| assert!(n.get() < path.segments().count() / 10));
    }

    #[test]
    fn repeater_review_separated_row_contours_have_linear_segment_work() {
        for count in [64, 512] {
            let mut path = BezPath::new();
            for i in 0..count {
                path.extend(square(Rect::new(i as f64 * 4.0, 0.0, i as f64 * 4.0 + 2.0, 2.0)));
            }
            for vertical in [false, true] {
                let path = if vertical { Affine::new([0.0, 1.0, 1.0, 0.0, 0.0, 0.0]) * &path } else { path.clone() };
                for rule in [FillRule::NonZero, FillRule::EvenOdd] {
                    let index = BoundaryIndex::new(path.segments().collect(), rule);
                    let mut work = LayoutWork::new(MAX_REPEATER_WORK, None);
                    SEGMENT_QUERIES.with(|n| n.set(0));
                    let spans = index.spans(1.0, vertical, 0.0, 0.0, &mut work).unwrap();
                    for i in 0..count {
                        let center = i as f64 * 4.0 + 1.0;
                        assert!(spans.iter().any(|(lo, hi)| *lo < center && center < *hi));
                        let gap = center + 2.0;
                        assert!(!spans.iter().any(|(lo, hi)| *lo < gap && gap < *hi));
                    }
                    SEGMENT_QUERIES.with(|n| {
                        eprintln!("row contours={count}, vertical={vertical}, rule={rule:?}: segment visits={}", n.get());
                        assert!(n.get() <= path.segments().count() * 2, "row construction must not query winding per interval");
                    });
                    // Refuse before an unaffordable sort, rather than doing it outside the budget.
                    assert!(index.spans(1.0, vertical, 0.0, 0.0, &mut LayoutWork::new(path.segments().count(), None)).is_none());
                }
            }
        }
    }

    #[test]
    fn repeater_review_row_spans_preserve_overlapping_fill_rules() {
        for reversed in [false, true] {
            let mut path = square(Rect::new(0.0, 0.0, 6.0, 6.0));
            let overlap = square(Rect::new(2.0, 2.0, 8.0, 8.0));
            path.extend(if reversed { overlap.reverse_subpaths() } else { overlap });
            // A coincident third contour exercises signed coalescing, rather than dropping
            // duplicate crossings before their contributions have been accumulated.
            for coincident in [false, true] {
                let mut path = path.clone();
                if coincident {
                    path.extend(square(Rect::new(0.0, 0.0, 6.0, 6.0)));
                }
                for rule in [FillRule::NonZero, FillRule::EvenOdd] {
                    let index = BoundaryIndex::new(path.segments().collect(), rule);
                    for vertical in [false, true] {
                        let mut work = LayoutWork::new(MAX_REPEATER_WORK, None);
                        let spans = index.spans(4.0, vertical, 0.0, 0.0, &mut work).unwrap();
                        for x in [-1.0, 1.0, 3.0, 5.0, 7.0, 9.0] {
                            let p = if vertical { Point::new(4.0, x) } else { Point::new(x, 4.0) };
                            assert_eq!(
                                spans.iter().any(|(lo, hi)| *lo < x && x < *hi),
                                inside(&path, rule, p),
                                "rule={rule:?}, reversed={reversed}, coincident={coincident}, vertical={vertical}, point={p:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn repeater_review_candidate_windings_share_layout_work_limit() {
        let mut path = BezPath::new();
        for _ in 0..512 {
            path.extend(square(Rect::new(-10.0, -10.0, 10.0, 10.0)));
        }
        let g = RepeaterGrid { extent_w: 0.1, extent_h: 0.1, clipped: false, ..grid(1.0, 0.0) };
        SEGMENT_QUERIES.with(|n| n.set(0));
        let result = checked_repeater_transforms(&g, Rect::new(0.0, 0.0, 1.0, 1.0), &path, FillRule::NonZero);
        assert!(result.is_none(), "segment-heavy candidates must refuse instead of returning a partial layout");
        // Include the initial positive-area witness as well as the layout's shared budget.
        SEGMENT_QUERIES.with(|n| assert!(n.get() <= MAX_REPEATER_WORK + path.segments().count()));

        let mut doc = crate::Document::new(100.0, 100.0);
        let appearance = crate::Appearance::default_art();
        let tile = crate::Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), appearance.clone());
        let boundary = crate::Node::path(doc.alloc_id(), craft_geom::PathData::from_bezpath(&path), appearance);
        let repeat = crate::RepeatSpec {
            kind: crate::RepeatKind::Repeater(Box::new(g)),
            source: vec![std::sync::Arc::new(tile), std::sync::Arc::new(boundary)],
        };
        assert!(repeat.transforms(Some(&doc)).is_empty());
        let exact = doc.symbol_boxes().with_exact_geometry();
        assert!(repeat.bounds_in_frame(&exact, Affine::IDENTITY, false).is_none(), "the refused layout draws no copies");
        assert!(!exact.geometric_work_limit_hit(), "the local scan cap leaves the shared allowance available");
    }

    #[test]
    fn repeater_review_area_witness_work_is_bounded() {
        let mut path = BezPath::new();
        for _ in 0..512 {
            path.extend(square(Rect::new(0.0, 0.0, 10.0, 10.0)));
        }
        SEGMENT_QUERIES.with(|n| n.set(0));
        assert!(!boundary_has_area(&path, FillRule::EvenOdd));
        SEGMENT_QUERIES.with(|n| assert!(n.get() <= MAX_REPEATER_WORK + 1, "coincident windings must share a work limit"));
        // Exhaustion midway through a sum must not report an interior from partial winding.
        let index = BoundaryIndex::new(path.segments().collect(), FillRule::EvenOdd);
        assert_eq!(index.inside_limited(FillRule::EvenOdd, Point::new(5.0, 5.0), &mut LayoutWork::new(2, None)), None);
        assert!(boundary_has_area(&path, FillRule::NonZero));
    }

    #[test]
    fn repeater_review_coincident_contours_do_not_repeat_winding_queries() {
        let mut path = BezPath::new();
        for _ in 0..64 {
            path.extend(square(Rect::new(0.0, 0.0, 10.0, 10.0)));
        }
        for rule in [FillRule::NonZero, FillRule::EvenOdd] {
            let index = BoundaryIndex::new(path.segments().collect(), rule);
            for vertical in [false, true] {
                let mut work = LayoutWork::new(MAX_REPEATER_WORK, None);
                SEGMENT_QUERIES.with(|n| n.set(0));
                assert!(!index.spans(5.0, vertical, 0.0, 0.0, &mut work).unwrap().is_empty());
                SEGMENT_QUERIES.with(|n| assert!(n.get() < path.segments().count() * 4));
                SEGMENT_QUERIES.with(|n| n.set(0));
                assert!(index.spans(20.0, vertical, 0.0, 0.0, &mut work).unwrap().is_empty());
                SEGMENT_QUERIES.with(|n| assert_eq!(n.get(), 0));
            }
        }
    }

    #[test]
    fn repeater_review_index_matches_exact_winding_and_keeps_small_components() {
        let mut path = square(Rect::new(0.0, 0.0, 100.0, 100.0));
        path.extend(square(Rect::new(20.0, 20.0, 80.0, 80.0)));
        for rule in [FillRule::EvenOdd, FillRule::NonZero] {
            let index = BoundaryIndex::new(path.segments().collect(), rule);
            for x in [-1.0, 10.0, 50.0, 90.0, 110.0] {
                for y in [-1.0, 10.0, 50.0, 90.0, 110.0] {
                    let p = Point::new(x, y);
                    assert_eq!(index.inside(rule, p), inside(&path, rule, p));
                }
            }
            let mut work = LayoutWork::new(MAX_REPEATER_WORK, None);
            assert!(index.overlaps(Rect::new(-1.0, -1.0, 1.0, 1.0), &mut work).unwrap());
            assert!(!index.overlaps(Rect::new(200.0, 200.0, 201.0, 201.0), &mut work).unwrap());
        }
        let tiny = square(Rect::new(1.0, 1.0, 2.0, 2.0));
        assert!(!repeater_transforms(&grid(100.0, 0.0), Rect::new(0.0, 0.0, 1.0, 1.0), &tiny, FillRule::NonZero).is_empty());
    }

    #[test]
    fn repeater_review_boundaries_require_filled_area() {
        let src = Rect::new(0.0, 0.0, 1.0, 1.0);
        let mut line = BezPath::new();
        line.move_to((0.0, 0.0));
        line.line_to((80.0, 80.0));
        assert!(!boundary_has_area(&line, FillRule::NonZero));
        assert!(repeater_transforms(&grid(10.0, 0.0), src, &line, FillRule::NonZero).is_empty());
    }

    #[test]
    fn repeater_review_tiny_boundary_matches_make_size_rule() {
        let src = Rect::new(0.0, 0.0, 1.0, 1.0);
        let tiny = square(Rect::new(0.0, 0.0, 1e-10, 10.0));
        assert!(boundary_has_area(&tiny, FillRule::NonZero));
        assert!(!repeater_transforms(&grid(10.0, 0.0), src, &tiny, FillRule::NonZero).is_empty());
        let mut cancelled = square(Rect::new(0.0, 0.0, 10.0, 10.0));
        cancelled.extend(cancelled.clone());
        assert!(!boundary_has_area(&cancelled, FillRule::EvenOdd));
        assert!(boundary_has_area(&cancelled, FillRule::NonZero));
        assert!(!may_fill_area(&cancelled, FillRule::EvenOdd));
        assert!(may_fill_area(&cancelled, FillRule::NonZero));
        // Two thin lobes on either side of a chord that crosses the middle of the curve.
        let mut lobes = BezPath::new();
        lobes.move_to((0.0, 0.0));
        lobes.curve_to((35.0, 30.0), (65.0, 70.0), (100.0, 100.0));
        lobes.close_path();
        assert!(may_fill_area(&lobes, FillRule::NonZero));
        // A path past the limit isn't measured.
        while cancelled.elements().len() <= MAX_FILL_CHECK {
            cancelled.extend(cancelled.clone());
        }
        assert!(may_fill_area(&cancelled, FillRule::EvenOdd));
    }

    #[test]
    fn repeater_review_finite_scale_rejects_an_overflowing_composite() {
        let src = Rect::new(0.5, 0.5, 1.5, 1.5);
        let g = RepeaterGrid { extent_w: 1.5e308, extent_h: 1.5e308, angle: 45.0, fixed_tile_count: true, ..grid(1.0, 0.0) };
        let boundary = square(Rect::new(0.0, 0.0, 100.0, 100.0));
        assert!(fit_scale(&g, src).is_some());
        assert!(checked_repeater_transforms(&g, src, &boundary, FillRule::NonZero).is_none());
        assert!(repeater_transforms(&g, src, &boundary, FillRule::NonZero).is_empty());
        let mut source = crate::Node::path(crate::NodeId(1), shapes::rectangle(src), crate::Appearance::default_art());
        source.transform(Affine::rotate(std::f64::consts::FRAC_PI_4), false);
        let boundary = crate::Node::path(crate::NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), crate::Appearance::default_art());
        let mut r = crate::RepeatSpec::repeater(vec![std::sync::Arc::new(source)], std::sync::Arc::new(boundary));
        r.kind = crate::RepeatKind::Repeater(Box::new(g));
        assert!(!r.repeater_fit_valid());
        assert_eq!(r.instances(None), 0);
        let repeated = std::sync::Arc::new(crate::Node::new(crate::NodeId(3), crate::NodeKind::Repeat(r)));
        let mut sources = vec![repeated; 3000];
        sources.push(std::sync::Arc::new(crate::Node::path(
            crate::NodeId(4),
            shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)),
            crate::Appearance::default_art(),
        )));
        let mut outer = crate::RepeatSpec::grid(sources, 0.0, 0.0);
        let crate::RepeatKind::Grid { rows, cols, .. } = &mut outer.kind else { panic!("a grid") };
        (*rows, *cols) = (10, 10);
        assert_eq!(outer.instances(None), 100, "invalid nested layouts do not consume the visible art's budget");
    }

    #[test]
    fn repeater_review_finite_boundary_coordinates_require_a_finite_frame() {
        let boundary = square(Rect::new(1e308, 0.0, 1.1e308, 1e307));
        assert!(boundary_has_area(&boundary, FillRule::NonZero));
        assert!(grid_frame(&grid(1.0, 0.0), &boundary, FillRule::NonZero).is_none());
    }

    #[test]
    fn repeater_review_nonfinite_fit_is_rejected_before_affine_construction() {
        let src = Rect::new(0.0, 0.0, 1.0, 1.0);
        let g =
            RepeaterGrid { extent_w: 1e308, extent_h: 1e308, space_x: 0.0, space_y: 0.0, content: 1000.0, fixed_tile_count: true, ..grid(1.0, 0.0) };
        assert!(g.valid());
        assert!(fit_scale(&g, src).is_none());
        assert!(repeater_transforms(&g, src, &square(Rect::new(0.0, 0.0, 100.0, 100.0)), FillRule::NonZero).is_empty());
        assert!(!repeater_transforms(&grid(10.0, 0.0), src, &square(Rect::new(0.0, 0.0, 100.0, 100.0)), FillRule::NonZero).is_empty());
    }

    #[test]
    fn scattering_uses_the_same_centers_after_a_rotation_or_reflection() {
        let source = Rect::new(0.0, 0.0, 10.0, 10.0);
        let boundary = square(Rect::new(0.0, 0.0, 100.0, 60.0));
        for geometry in [
            RepeaterGeometry::Random,
            RepeaterGeometry::Dispersed,
            RepeaterGeometry::Halton,
            RepeaterGeometry::Hammersley,
            RepeaterGeometry::Scattered,
        ] {
            let grid = RepeaterGrid { geometry, ..RepeaterGrid::for_source(source) };
            let initial = centers(&repeater_transforms(&grid, source, &boundary, FillRule::NonZero), source);
            assert!(initial.len() > 1);
            for movement in [Affine::rotate(std::f64::consts::FRAC_PI_4), Affine::scale_non_uniform(-1.0, 1.0)] {
                let mut turned = grid.clone();
                turned.transform(movement);
                let bounds = (turned.source_frame() * movement).transform_rect_bbox(source);
                let copies = repeater_transforms(&turned, bounds, &(movement * boundary.clone()), FillRule::NonZero);
                assert_eq!(copies.len(), initial.len(), "{geometry:?} keeps the same candidate count");
                for (copy, center) in copies.iter().zip(&initial) {
                    assert!((*copy * (movement * source.center()) - movement * *center).hypot() < 1e-7, "{geometry:?}");
                }
            }
        }
    }

    #[test]
    fn scattered_and_sunflower_copies_count_rejected_candidates_in_their_ordinals() {
        let source = Rect::new(0.0, 0.0, 4.0, 4.0);
        // Half of its bounding box, so the boundary rejects candidates.
        let mut half = BezPath::new();
        half.move_to((0.0, 0.0));
        half.line_to((100.0, 0.0));
        half.line_to((0.0, 100.0));
        half.close_path();
        for geometry in [
            RepeaterGeometry::Random,
            RepeaterGeometry::Dispersed,
            RepeaterGeometry::Halton,
            RepeaterGeometry::Hammersley,
            RepeaterGeometry::Scattered,
            RepeaterGeometry::Sunflower,
        ] {
            let mut grid = RepeaterGrid { geometry, clipped: false, ..RepeaterGrid::for_source(source) };
            grid.scatter_options.count = 60;
            grid.scatter_options.minimum_separation = 6.0;
            grid.path_options.fixed_count = 60;
            let cut = measured_repeater_instances(&grid, source, &half, FillRule::NonZero, None).expect("a layout");
            assert!(cut.len() > 10, "{geometry:?} places {} copies", cut.len());
            assert!(cut.windows(2).all(|pair| pair[0].ordinal < pair[1].ordinal), "{geometry:?} numbers its copies in order");
            assert!(cut.last().unwrap().ordinal >= cut.len() as u64, "{geometry:?} counts the candidates the boundary rejected");
            // Cycle and Random then use more than one source.
            for selection in [crate::repeater_sources::SourceSelection::Cycle, crate::repeater_sources::SourceSelection::Random] {
                let used: std::collections::HashSet<_> = cut.iter().filter_map(|copy| selection.index(3, copy.ordinal, 1, None)).collect();
                assert_eq!(used.len(), 3, "{geometry:?} {selection:?}");
            }
        }
    }

    #[test]
    fn scattering_keeps_searching_until_copies_pass_the_boundary_test() {
        let source = Rect::new(0.0, 0.0, 1.0, 1.0);
        let triangle = BezPath::from_vec(vec![
            craft_geom::kurbo::PathEl::MoveTo(Point::new(0.0, 0.0)),
            craft_geom::kurbo::PathEl::LineTo(Point::new(100.0, 0.0)),
            craft_geom::kurbo::PathEl::LineTo(Point::new(0.0, 100.0)),
            craft_geom::kurbo::PathEl::ClosePath,
        ]);
        for geometry in [
            RepeaterGeometry::Random,
            RepeaterGeometry::Dispersed,
            RepeaterGeometry::Halton,
            RepeaterGeometry::Hammersley,
            RepeaterGeometry::Scattered,
        ] {
            for count in [1, 40] {
                let mut grid = RepeaterGrid { geometry, clipped: false, ..RepeaterGrid::for_source(source) };
                grid.scatter_options.seed = 1;
                grid.scatter_options.count = count;
                let copies = repeater_transforms(&grid, source, &triangle, FillRule::NonZero);
                assert_eq!(copies.len(), count as usize, "{geometry:?} places {count} copies inside the triangle");
            }
        }
        // A candidate inside the triangle costs about 6 work units and one outside it about 26, so
        // the first 45,000 candidates fit the work limit, and the retries that replace the rejected
        // ones run out of work. The copies placed before that are kept.
        let mut grid = RepeaterGrid { geometry: RepeaterGeometry::Random, clipped: false, ..RepeaterGrid::for_source(source) };
        grid.scatter_options.seed = 1;
        grid.scatter_options.count = 45_000;
        let copies = checked_repeater_transforms(&grid, source, &triangle, FillRule::NonZero).unwrap_or_default();
        assert!(copies.len() >= 22_500 && copies.len() < 45_000, "{} copies", copies.len());
    }

    #[test]
    fn a_crowded_scatter_that_runs_out_of_work_keeps_the_copies_it_placed() {
        let source = Rect::new(0.0, 0.0, 1.0, 1.0);
        let triangle = BezPath::from_vec(vec![
            craft_geom::kurbo::PathEl::MoveTo(Point::new(0.0, 0.0)),
            craft_geom::kurbo::PathEl::LineTo(Point::new(100.0, 0.0)),
            craft_geom::kurbo::PathEl::LineTo(Point::new(0.0, 100.0)),
            craft_geom::kurbo::PathEl::ClosePath,
        ]);
        // A separation of 2 pt fits about a thousand copies in the triangle. Once it is full, the
        // separation rejects the candidates inside it, and the ones outside it use up the work
        // limit before 45,000 candidates have been tried. The copies placed before that are kept.
        let mut grid = RepeaterGrid { geometry: RepeaterGeometry::Random, clipped: false, ..RepeaterGrid::for_source(source) };
        grid.scatter_options.seed = 1;
        grid.scatter_options.count = 45_000;
        grid.scatter_options.minimum_separation = 2.0;
        let copies = checked_repeater_transforms(&grid, source, &triangle, FillRule::NonZero).unwrap_or_default();
        let centers: Vec<_> = copies.iter().map(|t| Point::new(t.as_coeffs()[4], t.as_coeffs()[5])).collect();
        assert!(centers.len() >= 100 && centers.len() < 45_000, "{} copies", centers.len());
        for (i, a) in centers.iter().enumerate() {
            assert!(centers[i + 1..].iter().all(|b| a.distance(*b) >= 2.0 - 1e-9), "copies closer than 2 pt");
        }
    }

    #[test]
    fn a_scatter_retry_without_a_finite_transform_fails_the_layout() {
        let source = Rect::new(1e10, 1e10, 1e10 + 1.0, 1e10 + 1.0);
        let triangle = BezPath::from_vec(vec![
            craft_geom::kurbo::PathEl::MoveTo(Point::new(0.0, 0.0)),
            craft_geom::kurbo::PathEl::LineTo(Point::new(100.0, 0.0)),
            craft_geom::kurbo::PathEl::LineTo(Point::new(0.0, 100.0)),
            craft_geom::kurbo::PathEl::ClosePath,
        ]);
        // The quarter of the bounds farthest from the corner lies outside the triangle and is
        // black, so a copy there is turned by the tone in axes stretched by 1e300, which gives it no
        // finite transform. Copies over the white quarters keep finite transforms.
        let white = [255u8; 3];
        let sample = BackdropSample::new(2, 2, Affine::scale(50.0), vec![white, white, white, [0; 3]]);
        let mut failed = 0;
        for seed in 0..64 {
            let mut grid = RepeaterGrid { geometry: RepeaterGeometry::Random, clipped: false, ..RepeaterGrid::for_source(source) };
            grid.scatter_options.seed = seed;
            grid.scatter_options.count = 1;
            grid.backdrop.rotate_by_tone = true;
            grid.backdrop.tone_aspect = 1e300;
            grid.backdrop.sample = sample.clone().map(Arc::new);
            match checked_repeater_transforms(&grid, source, &triangle, FillRule::NonZero) {
                None => failed += 1,
                // Without a failed copy, one copy inside the triangle is found within 24 candidates.
                Some(copies) => assert_eq!(copies.len(), 1, "seed {seed}"),
            }
        }
        assert!(failed > 0, "no seed reached the black quarter");
    }

    #[test]
    fn a_shared_allowance_that_runs_out_during_scatter_retries_interrupts_the_layout() {
        let source = Rect::new(0.0, 0.0, 1.0, 1.0);
        let triangle = BezPath::from_vec(vec![
            craft_geom::kurbo::PathEl::MoveTo(Point::new(0.0, 0.0)),
            craft_geom::kurbo::PathEl::LineTo(Point::new(100.0, 0.0)),
            craft_geom::kurbo::PathEl::LineTo(Point::new(0.0, 100.0)),
            craft_geom::kurbo::PathEl::ClosePath,
        ]);
        let mut grid = RepeaterGrid { geometry: RepeaterGeometry::Random, clipped: false, ..RepeaterGrid::for_source(source) };
        grid.scatter_options.seed = 1;
        grid.scatter_options.count = 40;
        let used = std::cell::Cell::new(0u64);
        let count: &dyn Fn(u64) -> Option<()> = &|amount| {
            used.set(used.get() + amount);
            Some(())
        };
        let all = measured_repeater_transforms(&grid, source, &triangle, FillRule::NonZero, Some(count)).map(|copies| copies.len());
        assert_eq!(all, Some(40));
        // The last charge belongs to a retry, after the first 40 candidates were judged.
        let limit = used.get() - 1;
        let spent = std::cell::Cell::new(0u64);
        let short: &dyn Fn(u64) -> Option<()> = &|amount| {
            spent.set(spent.get() + amount);
            (spent.get() <= limit).then_some(())
        };
        assert_eq!(measured_repeater_transforms(&grid, source, &triangle, FillRule::NonZero, Some(short)), None);
    }

    #[test]
    fn recursion_samples_draw_from_the_shared_allowance() {
        let source = Rect::new(0.0, 0.0, 1.0, 1.0);
        let boundary = square(Rect::new(0.0, 0.0, 64.0, 64.0));
        let layout = |min_size: f64, limit: u64| {
            let mut grid = RepeaterGrid { geometry: RepeaterGeometry::Recursion, clipped: false, ..RepeaterGrid::for_source(source) };
            (grid.recursion_options.min_size, grid.recursion_options.max_size) = (min_size, 32.0);
            let spent = std::cell::Cell::new(0u64);
            let charge: &dyn Fn(u64) -> Option<()> = &|amount| {
                spent.set(spent.get() + amount);
                (spent.get() <= limit).then_some(())
            };
            let copies = measured_repeater_transforms(&grid, source, &boundary, FillRule::NonZero, Some(charge)).map(|copies| copies.len());
            (copies, spent.get())
        };
        // 16 pt leaves: 4 by 4 samples, and the uniform tone merges them into four 32 pt tiles.
        let (small, _) = layout(16.0, 1_000);
        assert_eq!(small, Some(4), "a shallow partition samples fully within the allowance");
        // 1 pt leaves: 64 by 64 samples for the same four tiles.
        let (_, unlimited) = layout(1.0, u64::MAX);
        assert!(unlimited >= 64 * 64, "each sample is charged: {unlimited}");
        let (deep, deep_spent) = layout(1.0, 1_000);
        assert_eq!(deep, None, "a partition whose samples exceed the allowance is interrupted");
        assert_eq!(deep_spent, 1_001, "sampling stops at the first refused charge");
    }

    #[test]
    fn scattered_separation_covers_a_tone_turn_in_stretched_axes() {
        let source = Rect::new(0.0, 0.0, 1.0, 1.0);
        let square = BezPath::from_vec(vec![
            craft_geom::kurbo::PathEl::MoveTo(Point::new(0.0, 0.0)),
            craft_geom::kurbo::PathEl::LineTo(Point::new(100.0, 0.0)),
            craft_geom::kurbo::PathEl::LineTo(Point::new(100.0, 100.0)),
            craft_geom::kurbo::PathEl::LineTo(Point::new(0.0, 100.0)),
            craft_geom::kurbo::PathEl::ClosePath,
        ]);
        let mut grid = RepeaterGrid { geometry: RepeaterGeometry::Scattered, clipped: false, ..RepeaterGrid::for_source(source) };
        grid.scatter_options.seed = 1;
        grid.scatter_options.count = 200;
        grid.backdrop.rotate_by_tone = true;
        grid.backdrop.tone_aspect = 10.0;
        let centers: Vec<_> =
            repeater_transforms(&grid, source, &square, FillRule::NonZero).iter().map(|t| Point::new(t.as_coeffs()[4], t.as_coeffs()[5])).collect();
        assert!(centers.len() > 1);
        // The copy's diagonal, widened by the stretch ratio of 10.
        let separation = 2f64.sqrt() * 10.0;
        for (i, a) in centers.iter().enumerate() {
            assert!(centers[i + 1..].iter().all(|b| a.distance(*b) >= separation - 1e-9), "copies closer than {separation}");
        }
        // Without a tone turn the stretch cannot widen a copy, so the plain diagonal applies.
        grid.backdrop.tone_rotation = 0.0;
        let unturned = repeater_transforms(&grid, source, &square, FillRule::NonZero);
        assert_eq!(unturned.len(), 200, "{} copies", unturned.len());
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
    fn equal_spaces_leave_equal_gaps_around_a_small_tall_source() {
        // A source under 1 pt on its larger side keeps its proportions in the default cell, so
        // equal Space X and Space Y give the same gap between neighboring copies both ways.
        let src = Rect::new(0.0, 0.0, 0.25, 0.75);
        let default = RepeaterGrid::for_source(src);
        assert!((default.extent_h - 1.0).abs() < 1e-12, "the larger side reaches 1 pt: {}", default.extent_h);
        assert!(
            (default.extent_h - 3.0 * default.extent_w).abs() < 1e-12,
            "the cell keeps the source's proportions: {} x {}",
            default.extent_w,
            default.extent_h
        );
        assert_eq!((default.space_x, default.space_y), (default.extent_w / 4.0, default.extent_h / 4.0));
        let g = RepeaterGrid { space_x: 0.5, space_y: 0.5, clipped: false, ..default };
        let v = repeater_transforms(&g, src, &square(Rect::new(0.0, 0.0, 6.0, 6.0)), FillRule::NonZero);
        let boxes: Vec<Rect> = v.iter().map(|m| m.transform_rect_bbox(src)).collect();
        let middle =
            boxes.iter().copied().min_by(|a, b| a.center().distance(Point::new(3.0, 3.0)).total_cmp(&b.center().distance(Point::new(3.0, 3.0))));
        let Some(middle) = middle else { panic!("the boundary holds copies") };
        let gap = |next: fn(&Rect, &Rect) -> Option<f64>| boxes.iter().filter_map(|b| next(&middle, b)).filter(|d| *d > 0.0).min_by(f64::total_cmp);
        let across = gap(|m, b| ((b.center().y - m.center().y).abs() < 1e-9).then_some(b.x0 - m.x1));
        let down = gap(|m, b| ((b.center().x - m.center().x).abs() < 1e-9).then_some(b.y0 - m.y1));
        let (Some(across), Some(down)) = (across, down) else { panic!("the middle copy has neighbors across and down") };
        assert!((across - down).abs() < 1e-9, "gap across {across}, gap down {down}");
    }

    #[test]
    fn the_default_cell_keeps_proportions_within_its_limits() {
        let cell = |w: f64, h: f64| {
            let g = RepeaterGrid::for_source(Rect::new(0.0, 0.0, w, h));
            (g.extent_w, g.extent_h)
        };
        // A larger side of 1 pt or more is not scaled; the narrow side keeps its length.
        assert_eq!(cell(0.25, 2.0), (0.25, 2.0));
        // Without scaling, a side under the shortest default side is raised to it.
        assert_eq!(cell(0.001, 2.0), (0.01, 2.0));
        // A side with no length gets 1 pt, in either orientation, and the other side keeps its length.
        assert_eq!(cell(0.0, 2.0), (1.0, 2.0));
        assert_eq!(cell(2.0, 0.0), (2.0, 1.0));
        // The side with no length gets 1 pt, and the positive side scales to 1 pt.
        assert_eq!(cell(0.0, 0.5), (1.0, 1.0));
        // After scaling, a very thin side is raised to the shortest default side.
        assert_eq!(cell(1e-16, 0.75), (0.01, 1.0));
        // Subnormal sizes keep their proportions instead of overflowing a reciprocal.
        let tiny = f64::MIN_POSITIVE / 8.0;
        assert_eq!(cell(tiny, 2.0 * tiny), (0.5, 1.0));
        // The thin source's default grid steps across by the raised side plus its quarter gap.
        let thin = Rect::new(0.0, 0.0, 1e-16, 0.75);
        let g = RepeaterGrid { clipped: false, ..RepeaterGrid::for_source(thin) };
        let Some(v) = checked_repeater_transforms(&g, thin, &square(Rect::new(0.0, 0.0, 2.0, 2.0)), FillRule::NonZero) else {
            panic!("the thin source's default grid lays out")
        };
        let c = centers(&v, thin);
        let Some(first) = c.first() else { panic!("the boundary holds copies") };
        let pitch = c.iter().filter(|p| (p.y - first.y).abs() < 1e-9).map(|p| (p.x - first.x).abs()).filter(|d| *d > 1e-12).min_by(f64::total_cmp);
        let Some(pitch) = pitch else { panic!("a row holds more than one copy") };
        assert!((pitch - 0.0125).abs() < 1e-9, "pitch {pitch}");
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
    fn copy_rotation_turns_each_copy_about_its_own_center_and_keeps_the_layout() {
        let source = Rect::new(0.0, 0.0, 20.0, 10.0);
        let boundary = square(Rect::new(0.0, 0.0, 100.0, 100.0));
        let turn = 30f64.to_radians();
        let cases = [
            (RepeaterGeometry::Grid, 0.0, false),
            (RepeaterGeometry::Grid, 25.0, false),
            (RepeaterGeometry::Grid, 25.0, true),
            (RepeaterGeometry::AlongPath, 0.0, false),
            (RepeaterGeometry::Random, 0.0, false),
            (RepeaterGeometry::Random, 0.0, true),
            (RepeaterGeometry::Recursion, 0.0, false),
            (RepeaterGeometry::Recursion, 0.0, true),
        ];
        for (geometry, angle, tone) in cases {
            let mut plain = RepeaterGrid { geometry, angle, clipped: false, ..RepeaterGrid::for_source(source) };
            if tone {
                plain.backdrop.rotate_by_tone = true;
                plain.backdrop.tone_rotation = 20.0;
                plain.backdrop.sample = Some(Arc::new(BackdropSample::new(1, 1, Affine::scale(100.0), vec![[0; 3]]).unwrap()));
            }
            let turned = RepeaterGrid { copy_rotation: 30.0, ..plain.clone() };
            let measured = plain.source_frame().transform_rect_bbox(source);
            let before = repeater_transforms(&plain, measured, &boundary, FillRule::NonZero);
            let after = repeater_transforms(&turned, measured, &boundary, FillRule::NonZero);
            assert!(before.len() > 1, "{geometry:?} {angle} tone={tone}");
            assert_eq!(after.len(), before.len(), "{geometry:?} {angle} tone={tone}");
            // The document point the source frame measures as the source's center.
            let center = plain.source_frame().inverse() * measured.center();
            for (b, a) in before.iter().zip(&after) {
                let at = *b * center;
                assert!((*a * center).distance(at) < 1e-9, "{geometry:?} {angle} tone={tone}: the copy stays at {at:?}");
                let about = Affine::translate(at.to_vec2()) * Affine::rotate(turn) * Affine::translate(-at.to_vec2());
                for p in [source.origin(), Point::new(20.0, 0.0), Point::new(0.0, 10.0)] {
                    assert!((*a * p).distance(about * (*b * p)) < 1e-9, "{geometry:?} {angle} tone={tone}: {p:?} turns 30 degrees about {at:?}");
                }
            }
        }
    }

    #[test]
    fn copy_turn_wraps_whole_turns_and_preserves_tiny_signed_turns() {
        let mut grid = RepeaterGrid::for_source(Rect::new(0.0, 0.0, 10.0, 10.0));
        grid.backdrop.tone_aspect = 1e16;
        grid.copy_rotation = 1e-14;
        let positive = grid.copy_turn();
        let clockwise = grid.copy_turn_in(Affine::IDENTITY);
        grid.copy_rotation = -1e-14;
        let negative = grid.copy_turn();
        let counterclockwise = grid.copy_turn_in(Affine::IDENTITY);
        assert!(positive > 0.0 && negative < 0.0);
        assert_eq!(positive, -negative);
        assert_ne!(clockwise, Affine::IDENTITY);
        assert_ne!(counterclockwise, Affine::IDENTITY);
        let mirror = Affine::scale_non_uniform(1.0, -1.0);
        assert_eq!(counterclockwise, mirror * clockwise * mirror);

        for (rotation, turn) in [(180.0, 180.0), (-180.0, 180.0), (190.0, -170.0), (-190.0, 170.0)] {
            grid.copy_rotation = rotation;
            assert_eq!(grid.copy_turn(), turn, "{rotation}");
        }
        for degrees in [360.0, -360.0, 0.0] {
            grid.copy_rotation = degrees;
            assert_eq!(grid.copy_turn(), 0.0, "{degrees}");
            assert!(!grid.copy_turns(), "{degrees}");
            assert_eq!(grid.copy_turn_in(Affine::IDENTITY), Affine::IDENTITY, "{degrees}");
        }
    }

    #[test]
    fn quarter_turned_copies_have_no_shear_in_any_layout() {
        use crate::repeater_template::TemplateArea;

        // Each layout turns its copies by the grid's angle, the copy rotation or the tone turn. On axes
        // stretched four to one, a rounded quarter turn would lean the copies.
        let source = Rect::new(0.0, 0.0, 20.0, 10.0);
        let boundary = square(Rect::new(0.0, 0.0, 100.0, 100.0));
        for geometry in [RepeaterGeometry::Grid, RepeaterGeometry::AlongPath, RepeaterGeometry::Recursion, RepeaterGeometry::Template] {
            for (angle, copy_rotation, tone) in [(0.0, 90.0, false), (90.0, 90.0, false), (90.0, 0.0, true), (180.0, -90.0, true)] {
                let mut grid = RepeaterGrid { geometry, angle, copy_rotation, clipped: false, ..RepeaterGrid::for_source(source) };
                grid.path_options.rotate_by_path = true;
                grid.backdrop.tone_aspect = 4.0;
                if tone {
                    grid.backdrop.rotate_by_tone = true;
                    grid.backdrop.tone_rotation = 90.0;
                    grid.backdrop.sample = Some(Arc::new(BackdropSample::new(1, 1, Affine::scale(100.0), vec![[0; 3]]).unwrap()));
                }
                if geometry == RepeaterGeometry::Template {
                    let area = TemplateArea { name: "Tile".into(), bounds: Rect::new(0.0, 0.0, 10.0, 10.0) };
                    grid.template = RepeaterTemplate::new(vec![area]).map(Box::new);
                }
                let measured = grid.source_frame().transform_rect_bbox(source);
                let sources = [NamedTile { name: "Tile", bounds: measured }];
                let copies = measured_repeater_instances_with_sources(&grid, measured, &boundary, FillRule::NonZero, &sources, None).unwrap();
                assert!(copies.len() > 1, "{geometry:?} {angle} {copy_rotation} tone={tone}");
                for copy in copies {
                    let [a, b, c, d, ..] = copy.transform.as_coeffs();
                    let on_axes = (a == 0.0 && d == 0.0) || (b == 0.0 && c == 0.0);
                    assert!(on_axes, "{geometry:?} {angle} {copy_rotation} tone={tone}: {:?}", copy.transform);
                }
            }
        }
    }

    #[test]
    fn a_grid_with_huge_angles_keeps_its_copies_along_the_path() {
        let source = Rect::new(0.0, 0.0, 12.0, 4.0);
        let mut boundary = BezPath::new();
        boundary.move_to((0.0, 0.0));
        boundary.line_to((50.0, 80.0));
        boundary.line_to((120.0, 80.0));
        let whole = 90.0 * 2f64.powi(55);
        for (angle, guide_art_angle) in [(whole, 0.0), (whole, whole.next_up())] {
            let mut huge =
                RepeaterGrid { geometry: RepeaterGeometry::AlongPath, clipped: false, angle, guide_art_angle, ..RepeaterGrid::for_source(source) };
            huge.path_options.fixed_count = 4;
            huge.path_options.rotate_by_path = true;
            // The same turns, as angles within one whole turn.
            let mut grid = huge.clone();
            (grid.angle, grid.guide_art_angle) = (0.0, applied_turn(guide_art_angle));
            assert!(grid.guide_art_angle.abs() <= 180.0);
            let copies = repeater_transforms(&grid, source, &boundary, FillRule::NonZero);
            assert_eq!(copies.len(), 4);
            assert_eq!(repeater_transforms(&huge, source, &boundary, FillRule::NonZero), copies, "{angle} {guide_art_angle}");

            // Turning the whole Repeater keeps them along the turned path.
            let turn = Affine::rotate(std::f64::consts::FRAC_PI_4);
            grid.transform(turn);
            huge.transform(turn);
            assert_eq!(huge.guide_art_angle, grid.guide_art_angle, "{angle} {guide_art_angle}");
            let turned = turn * boundary.clone();
            let copies = repeater_transforms(&grid, source, &turned, FillRule::NonZero);
            assert_eq!(repeater_transforms(&huge, source, &turned, FillRule::NonZero), copies, "{angle} {guide_art_angle}");
        }
    }

    #[test]
    fn a_stretch_keeps_a_quarter_or_half_turned_grid_on_the_page_axes() {
        for (angle, stretch) in [(90.0, Affine::scale_non_uniform(4.0, 0.25)), (180.0, Affine::scale_non_uniform(0.25, 4.0))] {
            let mut turned = RepeaterGrid { angle, ..grid(10.0, 2.0) };
            turned.transform(stretch);
            assert_eq!(turned.angle, angle);
        }
    }

    #[test]
    fn a_very_long_move_keeps_a_turned_grid() {
        // At this distance a coordinate is only exact to about 1e-4 pt.
        let before = RepeaterGrid { angle: 30.0, ..grid(10.0, 2.0) };
        let mut moved = before.clone();
        moved.transform(Affine::translate((1e12, 1e12)));
        assert!((moved.extent_w - before.extent_w).abs() < 1e-9, "{}", moved.extent_w);
        assert!((moved.space_y - before.space_y).abs() < 1e-9, "{}", moved.space_y);
        assert!((moved.angle - before.angle).abs() < 1e-9, "{}", moved.angle);
    }

    #[test]
    fn copy_rotation_keeps_the_copies_of_stretched_grid_axes_in_place() {
        use crate::repeater_template::TemplateArea;

        // After an uneven scale of the whole Repeater, with or without a tone turn, every layout turns each
        // copy in the grid's axes before the stretch and keeps it where it was, and a whole turn leaves
        // every copy exactly as it was.
        let source = Rect::new(0.0, 0.0, 20.0, 10.0);
        let boundary = square(Rect::new(0.0, 0.0, 100.0, 100.0));
        let sources = [NamedTile { name: "Tile", bounds: source }];
        let copies = |grid: &RepeaterGrid| {
            measured_repeater_instances_with_sources(grid, source, &boundary, FillRule::NonZero, &sources, None)
                .unwrap()
                .into_iter()
                .map(|copy| copy.transform)
                .collect::<Vec<_>>()
        };
        for (geometry, angle, tone) in [
            (RepeaterGeometry::Scattered, 0.0, false),
            (RepeaterGeometry::Grid, 0.0, false),
            (RepeaterGeometry::Recursion, 0.0, false),
            (RepeaterGeometry::Template, 0.0, false),
            (RepeaterGeometry::AlongPath, 0.0, true),
            (RepeaterGeometry::Grid, 0.0, true),
            (RepeaterGeometry::Recursion, 0.0, true),
            (RepeaterGeometry::Template, 0.0, true),
            (RepeaterGeometry::Grid, 25.0, false),
            (RepeaterGeometry::Recursion, 25.0, false),
            (RepeaterGeometry::Template, 25.0, false),
        ] {
            let mut plain = RepeaterGrid { geometry, angle, clipped: false, ..RepeaterGrid::for_source(source) };
            plain.backdrop.tone_aspect = 4.0;
            if tone {
                plain.backdrop.rotate_by_tone = true;
                plain.backdrop.tone_rotation = 90.0;
                plain.backdrop.sample = Some(Arc::new(BackdropSample::new(1, 1, Affine::scale(100.0), vec![[0; 3]]).unwrap()));
            }
            if geometry == RepeaterGeometry::Template {
                let area = TemplateArea { name: "Tile".into(), bounds: Rect::new(0.0, 0.0, 10.0, 10.0) };
                plain.template = RepeaterTemplate::new(vec![area]).map(Box::new);
            }
            // Grid and guide placements rotate the stretch axes by the grid angle. Recursion
            // passes that rotation to the copy turn, and Template's placement frame supplies it.
            let axes = Affine::rotate(plain.angle.to_radians());
            // The source bounds are measured in the source frame, and the copies map document points.
            let center = plain.source_frame().inverse() * source.center();
            let centers = |copies: &[Affine]| copies.iter().map(|copy| *copy * center).collect::<Vec<_>>();
            let before = copies(&plain);
            assert!(before.len() > 1, "{geometry:?} angle={angle} tone={tone}");
            for rotation in [30.0, 360.0, -360.0] {
                let turned = RepeaterGrid { copy_rotation: rotation, ..plain.clone() };
                let after = copies(&turned);
                let (moved, kept) = (centers(&after), centers(&before));
                assert_eq!(moved.len(), kept.len(), "{geometry:?} angle={angle} tone={tone} {rotation}");
                assert!(
                    moved.iter().zip(&kept).all(|(a, b)| a.distance(*b) < 1e-9),
                    "{geometry:?} angle={angle} tone={tone} {rotation}: {moved:?} {kept:?}"
                );
                if rotation == 30.0 {
                    assert_ne!(after, before, "{geometry:?} angle={angle} tone={tone} {rotation}: the copies turn");
                    for (i, c) in kept.iter().enumerate() {
                        let about = Affine::translate(c.to_vec2())
                            * axes
                            * Affine::scale_non_uniform(4.0, 1.0)
                            * Affine::rotate(30f64.to_radians())
                            * Affine::scale_non_uniform(0.25, 1.0)
                            * axes.inverse()
                            * Affine::translate(-c.to_vec2());
                        for p in [source.origin(), Point::new(20.0, 0.0), Point::new(0.0, 10.0)] {
                            assert!(
                                (after[i] * p).distance(about * (before[i] * p)) < 1e-9,
                                "{geometry:?} angle={angle} tone={tone} {rotation}: {p:?} turns about {c:?}"
                            );
                        }
                    }
                } else {
                    assert_eq!(after, before, "{geometry:?} angle={angle} tone={tone} {rotation}: a whole turn changes nothing");
                }
            }
        }
    }

    fn assert_copy_rotation_preserves_tone_judgment(mut grid: RepeaterGrid, tone_rotation: f64, centers_at: impl Fn(&RepeaterGrid) -> Vec<Point>) {
        grid.backdrop.sample = Some(Arc::new(BackdropSample::new(1, 1, Affine::scale(100.0), vec![[0; 3]]).unwrap()));
        let plain = centers_at(&grid);
        grid.backdrop.rotate_by_tone = true;
        grid.backdrop.tone_rotation = tone_rotation;
        let tone_only = centers_at(&grid);
        let missing = |a: &[Point], b: &[Point]| a.iter().any(|p| b.iter().all(|q| p.distance(*q) >= 1e-9));
        assert!(missing(&plain, &tone_only) || missing(&tone_only, &plain), "The tone turn changes which copies are kept.");

        // The copy turn cancels the visible tone turn. The clipping judgment still uses the tone turn.
        grid.copy_rotation = -tone_rotation;
        let both = centers_at(&grid);
        assert_eq!(both.len(), tone_only.len(), "{:?}", grid.geometry);
        assert!(both.iter().zip(&tone_only).all(|(a, b)| a.distance(*b) < 1e-9), "{:?}: {both:?} {tone_only:?}", grid.geometry);
    }

    #[test]
    fn copy_rotation_keeps_the_copies_a_clipped_guide_layout_accepts() {
        let source = Rect::new(0.0, 0.0, 24.0, 4.0);
        let triangle = BezPath::from_vec(vec![
            craft_geom::kurbo::PathEl::MoveTo(Point::new(10.0, 10.0)),
            craft_geom::kurbo::PathEl::LineTo(Point::new(110.0, 10.0)),
            craft_geom::kurbo::PathEl::LineTo(Point::new(10.0, 110.0)),
            craft_geom::kurbo::PathEl::ClosePath,
        ]);
        // The end copies miss the triangle's segment bounds before a 45-degree turn and reach them after it.
        let mut plain = RepeaterGrid { geometry: RepeaterGeometry::AlongPath, angle: 45.0, ..RepeaterGrid::for_source(source) };
        plain.path_options.shape = GuideShape::Line;
        plain.path_options.scaled_path = false;
        plain.path_options.spacing = 15.3;
        let measured = plain.source_frame().transform_rect_bbox(source);
        let center = plain.source_frame().inverse() * measured.center();
        let at =
            |grid: &RepeaterGrid| repeater_transforms(grid, measured, &triangle, FillRule::NonZero).iter().map(|m| *m * center).collect::<Vec<_>>();
        let kept = at(&plain);
        assert!(kept.len() > 1);
        let turned = RepeaterGrid { copy_rotation: 45.0, ..plain.clone() };
        let moved = at(&turned);
        assert_eq!(moved.len(), kept.len());
        assert!(moved.iter().zip(&kept).all(|(a, b)| a.distance(*b) < 1e-9), "{moved:?} {kept:?}");
        assert_copy_rotation_preserves_tone_judgment(plain, 45.0, at);
    }

    #[test]
    fn copy_rotation_keeps_the_copies_a_clipped_recursion_accepts() {
        let source = Rect::new(0.0, 0.0, 24.0, 4.0);
        let boundary = BezPath::from_vec(vec![
            craft_geom::kurbo::PathEl::MoveTo(Point::new(0.0, 0.0)),
            craft_geom::kurbo::PathEl::LineTo(Point::new(100.0, 0.0)),
            craft_geom::kurbo::PathEl::LineTo(Point::new(100.0, 40.0)),
            craft_geom::kurbo::PathEl::LineTo(Point::new(99.0, 40.0)),
            craft_geom::kurbo::PathEl::LineTo(Point::new(99.0, 30.0)),
            craft_geom::kurbo::PathEl::LineTo(Point::new(0.0, 30.0)),
            craft_geom::kurbo::PathEl::ClosePath,
        ]);
        // The three wide bottom-row copies miss the boundary before a 90-degree turn and reach the band after it.
        let plain = RepeaterGrid { geometry: RepeaterGeometry::Recursion, ..RepeaterGrid::for_source(source) };
        let measured = plain.source_frame().transform_rect_bbox(source);
        let center = plain.source_frame().inverse() * measured.center();
        let at =
            |grid: &RepeaterGrid| repeater_transforms(grid, measured, &boundary, FillRule::NonZero).iter().map(|m| *m * center).collect::<Vec<_>>();
        let kept = at(&plain);
        assert!(kept.len() > 1);
        let turned = RepeaterGrid { copy_rotation: 90.0, ..plain.clone() };
        let moved = at(&turned);
        assert_eq!(moved.len(), kept.len());
        assert!(moved.iter().zip(&kept).all(|(a, b)| a.distance(*b) < 1e-9), "{moved:?} {kept:?}");
        assert_copy_rotation_preserves_tone_judgment(plain, 90.0, at);
    }

    #[test]
    fn copy_rotation_keeps_the_copies_a_clipped_template_accepts() {
        use crate::repeater_template::TemplateArea;

        let source = Rect::new(0.0, 0.0, 10.0, 2.0);
        let boundary = square(Rect::new(20.0, 20.0, 28.0, 28.0));
        let area = TemplateArea { name: "Tile".into(), bounds: Rect::new(0.0, 0.0, 10.0, 10.0) };
        let sources = [NamedTile { name: "Tile", bounds: source }];
        let mut plain = RepeaterGrid { geometry: RepeaterGeometry::Template, clipped: true, ..RepeaterGrid::for_source(source) };
        plain.template = RepeaterTemplate::new(vec![area]).map(Box::new);
        plain.backdrop.scaling = BackdropMode::BackdropContent;
        plain.backdrop.scale_min = 100.0;
        plain.backdrop.scale_max = 200.0;
        plain.backdrop.sample = BackdropSample::new(1, 1, Affine::scale(100.0), vec![[0; 3]]).map(Arc::new);

        let copies = |grid: &RepeaterGrid| {
            measured_repeater_instances_with_sources(grid, source, &boundary, FillRule::NonZero, &sources, None)
                .unwrap()
                .into_iter()
                .map(|copy| copy.transform)
                .collect::<Vec<_>>()
        };
        let before = copies(&plain);
        let after = copies(&RepeaterGrid { copy_rotation: 90.0, ..plain.clone() });
        let (kept, moved) = (centers(&before, source), centers(&after, source));
        // The expanded art at (34, 24) reaches the boundary before the turn. After a 90-degree
        // tone turn, it misses the boundary, and the copy at (24, 34) reaches instead.
        assert!(kept.iter().any(|center| center.distance(Point::new(34.0, 24.0)) < 1e-9));
        assert_eq!(moved.len(), kept.len());
        assert!(moved.iter().zip(&kept).all(|(a, b)| a.distance(*b) < 1e-9), "{moved:?} {kept:?}");
        for (unturned, turned) in before.iter().zip(&after) {
            let unturned = unturned.transform_rect_bbox(source);
            let turned = turned.transform_rect_bbox(source);
            assert!(unturned.width() > unturned.height() && turned.height() > turned.width(), "{unturned:?} {turned:?}");
        }
        assert_copy_rotation_preserves_tone_judgment(plain, 90.0, |grid| centers(&copies(grid), source));
    }

    #[test]
    fn copy_rotation_is_saved_only_when_set_and_must_be_within_a_turn() {
        let g = RepeaterGrid::for_source(Rect::new(0.0, 0.0, 10.0, 10.0));
        let saved = serde_json::to_value(&g).unwrap();
        assert!(saved.get("copyRotation").is_none(), "a Repeater without one saves as before: {saved}");
        assert_eq!(serde_json::from_value::<RepeaterGrid>(saved).unwrap().copy_rotation, 0.0);
        for (rotation, valid) in [(-360.0, true), (360.0, true), (360.5, false), (-361.0, false), (f64::NAN, false)] {
            assert_eq!(RepeaterGrid { copy_rotation: rotation, ..g.clone() }.valid(), valid, "{rotation}");
        }
        let turned = RepeaterGrid { copy_rotation: -45.0, ..g };
        assert_eq!(serde_json::to_value(&turned).unwrap()["copyRotation"], -45.0);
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
        let (before, _) = grid_frame(&g, &tri, FillRule::NonZero).unwrap();
        let (after, local) = grid_frame(&RepeaterGrid { angle: 55.0, ..g.clone() }, &(turn * tri.clone()), FillRule::NonZero).unwrap();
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
    fn unrepresentable_index_intervals_refuse_before_parity_adjustments() {
        for vertical_first in [false, true] {
            let plain = RepeaterGrid { vertical_first, ..grid(10.0, 10.0) };
            assert!(cells_indexed(&plain, Vec2::new(50.0, 50.0), None, None, |_, _| Some(true)).is_some());
            // An unrepresentable index is refused instead of truncating the requested range.
            let far = RepeaterGrid { shift_x: -1e300, shift_y: -1e300, ..plain };
            assert!(cells_indexed(&far, Vec2::new(50.0, 50.0), None, None, |_, _| Some(true)).is_none());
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
    #[test]
    fn sparse_components_keep_cells_beyond_former_index_cap() {
        let source = Rect::new(0.0, 0.0, 0.001, 0.001);
        let mut g = grid(0.001, 0.0);
        g.extent_w = 0.001;
        g.extent_h = 0.001;
        g.clipped = false;
        let mut boundary = square(Rect::new(-1500.001, -0.001, -1499.999, 0.001));
        boundary.extend(square(Rect::new(1499.999, -0.001, 1500.001, 0.001)).elements().iter().copied());
        let copies = checked_repeater_transforms(&g, source, &boundary, FillRule::NonZero).unwrap();
        assert!(copies.iter().any(|m| (*m * source.center()).x < -1000.0));
        assert!(copies.iter().any(|m| (*m * source.center()).x > 1000.0));
        g.fixed_tile_count = true;
        let fixed = checked_repeater_transforms(&g, source, &boundary, FillRule::NonZero).unwrap();
        assert!(fixed.iter().any(|m| (*m * source.center()).x < -1000.0));
        assert!(fixed.iter().any(|m| (*m * source.center()).x > 1000.0));
        g.extent_w = 1e-300;
        assert!(checked_repeater_transforms(&g, source, &boundary, FillRule::NonZero).is_none());
    }
}
