//! The Repeater's hex grid: Space and Shift worked out from the cell's size and one gap.

use craft_geom::{CubicBez, PathData, Point, Rect, Shape, Size, Vec2, rotate_deg};
use serde::{Deserialize, Serialize};

use super::{RepeaterGeometry, RepeaterGrid};
use crate::node::NodeKind;
use crate::pattern::RepeatSpec;

/// The height of an equilateral triangle with a side of 1. It is the distance between the rows of a
/// hex grid by row (and the columns of one by column) whose neighboring centers are 1 apart.
const TRIANGLE_HEIGHT: f64 = 0.866_025_403_784_438_6;

/// The part of a hexagon's height that a row steps down in a hex grid by row with no gap.
const HEXAGON_STEP: f64 = 0.75;

/// Half a step, in percent: how far a hex grid moves every other row or column.
const HALF_STEP: f64 = 50.0;

/// Differences under this part of a length come from rounding.
const ROUNDING: f64 = 1e-9;

/// The turn, in degrees, that puts a regular hexagon on itself.
const HEXAGON_TURN: f64 = 60.0;

/// How far a corner may lie from a regular hexagon's, as a part of its radius. It allows for paths
/// whose coordinates were rounded when they were written to a file.
const HEXAGON_TOLERANCE: f64 = 0.005;

/// The sine of the turn at a point up to which an outline runs straight on there.
const STRAIGHT: f64 = 0.1;

/// Angles under this many degrees apart are the same angle.
const SAME_ANGLE: f64 = 1e-6;

/// The steps in a degree that an angle read from a path is rounded to.
const ANGLE_STEPS: f64 = 1e9;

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
    /// Tiles in columns, with the grid turned to an edge of the one regular hexagon it repeats
    /// ([`RepeatSpec::hexagon_angle`]).
    MatchShape,
}

/// The hex grid of a Repeater's Grid layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "SavedHexGrid", into = "SavedHexGrid")]
pub struct HexGrid {
    /// Which way the tiles line up.
    pub layout: HexLayout,
    /// The gap between neighboring tiles, in points, measured across their shared edge. A negative
    /// gap overlaps them.
    pub gap: f64,
}

/// [`HexGrid`] as files hold it. [`HexLayout::MatchShape`] is written as a hex grid by column with a mark
/// of its own, so that versions without that layout still open the file and draw the same copies.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedHexGrid {
    #[serde(default)]
    layout: HexLayout,
    #[serde(default)]
    gap: f64,
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    match_shape: bool,
}

impl From<SavedHexGrid> for HexGrid {
    fn from(saved: SavedHexGrid) -> Self {
        Self { layout: if saved.match_shape { HexLayout::MatchShape } else { saved.layout }, gap: saved.gap }
    }
}

impl From<HexGrid> for SavedHexGrid {
    fn from(hex: HexGrid) -> Self {
        let match_shape = hex.layout == HexLayout::MatchShape;
        Self { layout: if match_shape { HexLayout::HexByColumn } else { hex.layout }, gap: hex.gap, match_shape }
    }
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

/// The points of the closed outline through `points` where it turns a corner, without the ones along a
/// straight edge.
fn corners(points: &[Point]) -> Vec<Point> {
    let n = points.len();
    let turns = |i: usize| {
        let (into, out) = (points[i] - points[(i + n - 1) % n], points[(i + 1) % n] - points[i]);
        into.dot(out) <= 0.0 || into.cross(out).abs() > STRAIGHT * into.hypot() * out.hypot()
    };
    (0..n).filter(|i| turns(*i)).map(|i| points[i]).collect()
}

/// Whether `points` all lie on the edges of the regular hexagon around `center` with a corner at `corner`
/// from it, up to [`HEXAGON_TOLERANCE`].
fn on_hexagon(points: &[Point], center: Vec2, corner: Vec2) -> bool {
    let radius = corner.hypot();
    let normals = [30.0, 90.0, 150.0, 210.0, 270.0, 330.0].map(|turn| (rotate_deg(turn) * (corner / radius).to_point()).to_vec2());
    points.iter().all(|p| {
        let out = normals.iter().map(|normal| (p.to_vec2() - center).dot(*normal)).fold(f64::NEG_INFINITY, f64::max);
        (out - radius * TRIANGLE_HEIGHT).abs() <= HEXAGON_TOLERANCE * radius
    })
}

/// Whether both handles lie within a thousandth of the chord's length from it, and the curve runs along the
/// chord without passing an anchor.
fn straight_edge(segment: CubicBez) -> bool {
    if segment.p0 == segment.p3 {
        return segment.p1 == segment.p0 && segment.p2 == segment.p0;
    }
    let chord = segment.p3 - segment.p0;
    let length_squared = chord.dot(chord);
    let offsets = [segment.p1 - segment.p0, segment.p2 - segment.p0];
    if !offsets.iter().all(|offset| chord.cross(*offset).abs() <= 0.001 * length_squared) {
        return false;
    }
    // Where the handles project, as shares of the chord. A handle can lie past an anchor that the curve does
    // not pass.
    let [first, second] = offsets.map(|offset| Point::new(chord.dot(offset) / length_squared, 0.0));
    let along = CubicBez::new(Point::ZERO, first, second, Point::new(1.0, 0.0)).bounding_box();
    along.x0 >= -1e-9 && along.x1 <= 1.0 + 1e-9
}

/// The direction of an edge of `path` in degrees clockwise, from 0 up to 60, when `path` is one closed
/// regular hexagon with straight edges, which can hold more points along them. None for any other path.
fn regular_hexagon_angle(path: &PathData) -> Option<f64> {
    let [outline] = path.subpaths.as_slice() else { return None };
    if !outline.closed || !(0..outline.segment_count()).all(|i| straight_edge(outline.segment(i))) {
        return None;
    }
    let mut points: Vec<Point> = outline.anchors.iter().map(|anchor| anchor.p).collect();
    // A closing point that repeats the first one adds no corner.
    points.dedup();
    if points.len() > 1 && points.first() == points.last() {
        points.pop();
    }
    let corners: [Point; 6] = corners(&points).try_into().ok()?;
    let center = corners.iter().fold(Vec2::ZERO, |sum, p| sum + p.to_vec2()) / 6.0;
    // Turning each corner back by its place around the center puts all of a regular hexagon's corners
    // on the first one, for the one of the two directions in which the path runs.
    [HEXAGON_TURN, -HEXAGON_TURN].into_iter().find_map(|turn| {
        let mut angle = 0.0;
        let turned = corners.map(|p| {
            let back = rotate_deg(-angle) * (p - center);
            angle += turn;
            back.to_vec2()
        });
        let first = turned.iter().fold(Vec2::ZERO, |sum, v| sum + *v) / 6.0;
        let radius = first.hypot();
        let regular = radius.is_finite()
            && radius > 0.0
            && turned.iter().all(|v| (*v - first).hypot() <= HEXAGON_TOLERANCE * radius)
            && on_hexagon(&points, center, first);
        // A corner's direction is an edge's too, a multiple of 60 degrees further on. Rounding gives a
        // hexagon drawn at a whole angle that angle, and the sum turns -0 into 0.
        regular.then(|| ((first.atan2().to_degrees() * ANGLE_STEPS).round() / ANGLE_STEPS).rem_euclid(HEXAGON_TURN) + 0.0)
    })
}

impl RepeatSpec {
    /// The angle of the hexagon that the instances repeat: the direction of one of its edges in degrees
    /// clockwise, from 0 up to 60. None unless the repeated art is a single path that is a closed regular
    /// hexagon with straight edges, up to a half percent of its radius.
    pub fn hexagon_angle(&self) -> Option<f64> {
        let [shape] = self.repeated() else { return None };
        let NodeKind::Path { path, .. } = &shape.kind else { return None };
        regular_hexagon_angle(path)
    }
}

impl RepeaterGrid {
    /// Whether the grid's angle matches `angle` modulo 60 degrees, within rounding tolerance.
    pub fn has_hexagon_angle(&self, angle: f64) -> bool {
        let past = (self.angle - angle).rem_euclid(HEXAGON_TURN);
        past.min(HEXAGON_TURN - past) <= SAME_ANGLE
    }

    /// With a hex grid that matches its shape, turn the grid to `angle`, the angle of the hexagon it
    /// repeats ([`RepeatSpec::hexagon_angle`]). A grid that already lies along its edges keeps its angle.
    /// None, for art that is not a hexagon, makes the hex grid automatic at the grid's own angle.
    /// Another geometry than Grid uses the angle for a layout of its own, which stays as it is.
    pub fn match_hexagon(&mut self, angle: Option<f64>) {
        let matches = self.geometry == RepeaterGeometry::Grid;
        let Some(hex) = self.hex.filter(|hex| matches && hex.layout == HexLayout::MatchShape) else { return };
        let Some(angle) = angle else {
            self.hex = Some(HexGrid { layout: HexLayout::Auto, ..hex });
            return;
        };
        if !self.has_hexagon_angle(angle) {
            self.angle = angle;
        }
    }

    /// Whether the hex grid lines up in rows rather than columns.
    fn hex_by_row(&self, layout: HexLayout) -> bool {
        match layout {
            HexLayout::Auto => self.extent_h >= self.extent_w * (1.0 - ROUNDING),
            HexLayout::HexByRow => true,
            // A matched grid's across axis lies along an edge of the hexagon.
            HexLayout::HexByColumn | HexLayout::MatchShape => false,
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
    use craft_geom::{Affine, BezPath, FillRule, SubPath, shapes};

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

    /// The angle of the closed path through `points`.
    fn angle_of(points: &[Point]) -> Option<f64> {
        regular_hexagon_angle(&PathData::single(SubPath::polyline(points, true)))
    }

    /// Transformed and mirrored hexagons, drawn in either direction, have the angle of their edges.
    #[test]
    fn a_hexagons_angle_is_read_from_its_corners() {
        let flat = hexagon(20.0, true);
        for (turn, angle) in [(0.0, 0.0), (15.0, 15.0), (30.0, 30.0), (47.0, 47.0), (60.0, 0.0), (-10.0, 50.0)] {
            let placed = Affine::translate((300.0, -40.0)) * rotate_deg(turn) * Affine::scale(3.0);
            let points: Vec<Point> = flat.iter().map(|p| placed * *p).collect();
            assert_eq!(angle_of(&points), Some(angle), "{turn}");
            let mirrored: Vec<Point> = points.iter().map(|p| Point::new(-p.x, p.y)).collect();
            assert_eq!(angle_of(&mirrored), Some((60.0 - angle) % 60.0), "{turn} mirrored");
            let mut closing = points.clone();
            closing.push(points[0]);
            assert_eq!(angle_of(&closing), Some(angle), "{turn} with a closing point");
            let middles: Vec<Point> = (0..6).flat_map(|i| [points[i], points[i].midpoint(points[(i + 1) % 6])]).collect();
            assert_eq!(angle_of(&middles), Some(angle), "{turn} with a point in the middle of each edge");
            let mut cubic = SubPath::polyline(&points, true);
            for (i, anchor) in cubic.anchors.iter_mut().enumerate() {
                anchor.h_in = points[(i + 5) % 6].lerp(points[i], 2.0 / 3.0);
                anchor.h_out = points[i].lerp(points[(i + 1) % 6], 1.0 / 3.0);
            }
            assert_eq!(regular_hexagon_angle(&PathData::single(cubic)), Some(angle), "{turn} with handles along each edge");
            // With handles at 1.1 and 0.7 of each edge the curve still ends at the corner. With ones at 1.5 and
            // 1.2 it passes the corner and comes back.
            for (out, back, expected) in [(1.1, 0.7, Some(angle)), (1.5, 1.2, None)] {
                let mut past = SubPath::polyline(&points, true);
                for (i, anchor) in past.anchors.iter_mut().enumerate() {
                    anchor.h_in = points[(i + 5) % 6].lerp(points[i], back);
                    anchor.h_out = points[i].lerp(points[(i + 1) % 6], out);
                }
                assert_eq!(regular_hexagon_angle(&PathData::single(past)), expected, "{turn} with handles at {out} and {back}");
            }
        }
    }

    /// Coordinates rounded to two decimals still make a hexagon. Uneven, open, curved and empty paths do not.
    #[test]
    fn only_a_regular_hexagon_has_an_angle() {
        let points = hexagon(20.0, true);
        let rounded: Vec<Point> = points.iter().map(|p| Point::new((p.x * 100.0).round() / 100.0, (p.y * 100.0).round() / 100.0)).collect();
        let angle = angle_of(&rounded).unwrap();
        assert!(angle.min(60.0 - angle) < 0.1, "{angle}");
        let mut dented = points.clone();
        dented[2].x += 0.5;
        assert_eq!(angle_of(&dented), None);
        let stretched: Vec<Point> = points.iter().map(|p| Point::new(p.x * 1.1, p.y)).collect();
        assert_eq!(angle_of(&stretched), None);
        // An edge that bows out gently has no corner on it, and is no straight edge.
        let mut bowed = points.clone();
        bowed.insert(1, (points[0].midpoint(points[1]).to_vec2() * 1.02).to_point());
        assert_eq!(angle_of(&bowed), None);
        // Every other corner first: the same six points, but the outline crosses itself.
        assert_eq!(angle_of(&[0, 2, 4, 1, 3, 5].map(|i| points[i])), None);
        assert_eq!(angle_of(&points[..5]), None);
        assert_eq!(angle_of(&[Point::ZERO; 6]), None);
        assert_eq!(regular_hexagon_angle(&PathData::single(SubPath::polyline(&points, false))), None);
        assert_eq!(regular_hexagon_angle(&PathData::new(vec![])), None);
        let mut curved = PathData::single(SubPath::polyline(&points, true));
        curved.subpaths[0].anchors[0].h_out += Vec2::new(1.0, 1.0);
        assert_eq!(regular_hexagon_angle(&curved), None);
    }

    /// A Repeater that is turned or mirrored with its shape still lies along the hexagon's edges, so its angle stays.
    #[test]
    fn a_matched_grid_keeps_its_angle_when_the_repeater_moves() {
        let points: Vec<Point> = hexagon(20.0, true).iter().map(|p| rotate_deg(15.0) * *p).collect();
        let mut grid = hex_grid(outline(&points).bounding_box(), HexGrid { layout: HexLayout::MatchShape, gap: 1.0 });
        grid.match_hexagon(angle_of(&points));
        assert_eq!(grid.angle, 15.0);
        for m in [rotate_deg(100.0), Affine::scale_non_uniform(-1.0, 1.0), Affine::scale_non_uniform(2.0, -2.0)] {
            let mut moved = grid.clone();
            moved.transform(m);
            let before = moved.clone();
            let shape: Vec<Point> = points.iter().map(|p| m * *p).collect();
            assert!(angle_of(&shape).is_some_and(|angle| moved.has_hexagon_angle(angle)), "{m:?}: {}", moved.angle);
            moved.match_hexagon(angle_of(&shape));
            assert_eq!(moved, before, "{m:?}");
        }
        grid.match_hexagon(None);
        assert_eq!((grid.hex, grid.angle), (Some(HexGrid { layout: HexLayout::Auto, gap: 1.0 }), 15.0));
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

    /// A matched hex grid is saved with a layout that older versions read.
    #[test]
    fn a_matched_hex_grid_saves_as_one_by_column() {
        let grid = HexGrid { layout: HexLayout::MatchShape, gap: 1.0 };
        let saved = serde_json::to_value(grid).unwrap();
        assert_eq!(saved, serde_json::json!({"layout": "hexByColumn", "gap": 1.0, "matchShape": true}));
        assert_eq!(serde_json::from_value::<HexGrid>(saved).unwrap(), grid);
    }

    #[test]
    fn a_gap_that_is_not_finite_is_not_valid() {
        let mut grid = hex_grid(Rect::new(0.0, 0.0, 20.0, 24.0), HexGrid::default());
        assert!(grid.valid());
        grid.hex = Some(HexGrid { gap: f64::NAN, ..HexGrid::default() });
        assert!(!grid.valid());
    }
}
