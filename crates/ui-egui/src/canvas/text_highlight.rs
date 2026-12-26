//! The highlight of selected text ([`Overlay::TextSelection`]): a tint, or with Preferences › Type › Invert Colors
//! Under Selected Text the inverse of the colors under the text, in windows whose renderer can invert them
//! ([`InvertTriangles`]).
//!
//! Inverting twice gives the first colors back, so the highlight's quads, which overlap where lines are set tight or
//! type is warped, are cut into pieces that do not. The inverse of a middle gray is nearly the same gray, so a light
//! line with a dark halo outlines the highlight using the theme's overlay colors.

use std::collections::BTreeMap;
use std::sync::Arc;

use craft::behavior::CanvasView;
use craft::ui::canvas::canvas_space;
use craft::ui::contract::{Common, Component, Cx, Input, MeasureCx, PaintUi, Role};
use craft::ui::primitives::{Draw, PaintShape, StrokeWidth};
use craft::ui::style::{ComponentStyle, Metrics, StyleColor, StyleCx};
use craft_geom::{Point, Rect, Vec2};
use egui::{Pos2, Rect as ScreenRect, Response};
use vectorcraft_tools::Overlay;

/// Makes the shape that inverts the colors under triangles that do not overlap, inside a rectangle; both are in the
/// window's points.
pub type InvertTriangles = Arc<dyn Fn(ScreenRect, &[[Pos2; 3]]) -> egui::Shape + Send + Sync>;

/// The tint over selected text, RGBA.
const TINT: [u8; 4] = [60, 120, 255, 90];
/// Screen-point tolerance for finding touching neighbors and drawing the outline.
const TOUCH: f64 = 1e-3;
/// Screen-point tolerance for rounding error in polygon cuts.
const SPLIT_EPSILON: f64 = 1e-6;
/// Screen-point tolerance for matching corners to edges after polygon cuts.
const CORNER_EPSILON: f64 = 4.0 * SPLIT_EPSILON;
/// How far outside the canvas a highlight is cut off, in points, so that no line shows at the cut.
const BEYOND: f64 = 8.0;
/// The work budget for input quads, grid entries, polygon comparisons, cuts, and corner checks in one frame.
const MAX_STEPS: usize = 2_000_000;
/// The most outline segments painted per frame. Each segment takes two strokes.
const MAX_OUTLINE_SEGMENTS: usize = 20_000;
/// The steps to check the edges of two polygons whose bounds meet.
const EDGE_CHECK_STEPS: usize = 4;
/// The steps to process a pair of neighboring quads or cut one piece.
const OVERLAP_STEPS: usize = 16;

/// A convex polygon in screen points whose inside is on the same side of every edge ([`side`] is positive).
type Convex = Vec<Point>;

/// The style of the highlight of selected text: the line around inverted text.
#[derive(Clone, Debug, PartialEq, ComponentStyle)]
#[non_exhaustive]
pub struct SelectedTextStyle {
    #[style(metrics)]
    metrics: Metrics,
    halo: StyleColor,
    line: StyleColor,
}

/// The inverted highlight of the selected text in a tool's overlays ([`paint`]).
#[derive(craft::ui::contract::Component, craft::ui::contract::Props)]
#[component(canvas_control, content_painter)]
pub(super) struct SelectedText<'a> {
    #[common]
    common: Common,
    region: &'a Region,
    /// Inverts the colors under the text.
    invert: &'a InvertTriangles,
}

impl<'a> SelectedText<'a> {
    pub(super) fn new(region: &'a Region, invert: &'a InvertTriangles) -> Self {
        Self { common: Common::new(), region, invert }
    }
}

impl Component for SelectedText<'_> {
    const ROLE: Role = Role::None;
    const INPUT: Input = Input::Display;
    const PARTS: bool = false;
    const STOPS: bool = false;
    const SHOWS_LABEL: bool = false;
    const OVERLAYS: bool = false;
    type Style = SelectedTextStyle;
    type Output = Response;

    fn style(cx: &StyleCx<'_>, _: SelectedTextStyleKey) -> SelectedTextStyle {
        let overlay = &cx.tokens.color.overlay;
        SelectedTextStyle { metrics: Metrics::new(), halo: cx.color(overlay.halo), line: cx.color(overlay.marquee) }
    }

    fn measure(&mut self, _: &MeasureCx<'_, Self>) -> egui::Vec2 {
        egui::Vec2::ZERO
    }

    fn paint(&mut self, ui: &mut PaintUi<'_>, cx: &Cx<'_, Self>) {
        let Some(space) = canvas_space(&cx.env) else { return };
        let content = ui.content_painter(cx);
        paint(&content.painter, &ui.draw(), space.view.rect, self.region, self.invert, cx.style);
    }

    fn finish(self, cx: Cx<'_, Self>) -> Response {
        cx.response.clone()
    }
}

/// Paints the tint over one `quad` of selected text.
pub(super) fn tint(draw: &Draw<'_>, view: &CanvasView, quad: &[Point; 4]) {
    draw.data_fill(&PaintShape::Polygon(quad.iter().map(|q| view.to_screen(*q)).collect()), super::overlays::data_rgba(TINT));
}

/// Paints `region` on the canvas of `canvas`: inverted by `invert`, with a two-tone outline.
fn paint(painter: &egui::Painter, draw: &Draw<'_>, canvas: ScreenRect, region: &Region, invert: &InvertTriangles, style: &SelectedTextStyle) {
    if !region.triangles.is_empty() {
        painter.add(invert(canvas, &region.triangles));
    }
    for line in &region.rim {
        draw.stroke_path(line.to_vec(), StrokeWidth::Thick, style.halo);
    }
    for line in &region.rim {
        draw.stroke_path(line.to_vec(), StrokeWidth::Thin, style.line);
    }
}

/// What a highlight covers on the canvas.
#[derive(Debug, Default)]
pub(super) struct Region {
    /// Triangles that cover it without overlapping.
    triangles: Vec<[Pos2; 3]>,
    /// The lines around it, without the edges its quads share or cover.
    rim: Vec<[Pos2; 2]>,
}

impl Region {
    /// The region to invert for the selected text in `overlays`, shown in `view`; `None` without selected text, or when
    /// the region exceeds the work or outline limit and the text keeps its tint.
    pub(super) fn to_invert(overlays: &[Overlay], view: &CanvasView) -> Option<Self> {
        let affine = view.affine();
        let mut quads = overlays.iter().filter_map(|o| if let Overlay::TextSelection { quad } = o { Some(quad.map(|p| affine * p)) } else { None });
        let first = quads.next()?;
        Self::new(std::iter::once(first).chain(quads), view.rect).filter(|region| region.rim.len() <= MAX_OUTLINE_SEGMENTS)
    }

    /// The region the input quads (convex, in screen points, in either direction) cover on `canvas`; `None` when finding it
    /// takes more than [`MAX_STEPS`].
    fn new(input: impl Iterator<Item = [Point; 4]>, canvas: ScreenRect) -> Option<Self> {
        let mut steps = MAX_STEPS;
        let [left, top, right, bottom] = [canvas.left(), canvas.top(), canvas.right(), canvas.bottom()].map(f64::from);
        let edge = Rect::new(left, top, right, bottom).inflate(BEYOND, BEYOND);
        let clip = [(edge.x0, edge.y0), (edge.x1, edge.y0), (edge.x1, edge.y1), (edge.x0, edge.y1)].map(Point::from);
        let mut quads = Vec::new();
        for quad in input {
            steps = steps.checked_sub(1)?;
            let quad_bounds = bounds(&quad);
            if !edge.overlaps(quad_bounds) {
                continue;
            }
            let Some(quad) = oriented(quad) else { continue };
            if edge.contains_rect(quad_bounds) {
                quads.push(quad);
            } else {
                steps = steps.checked_sub(OVERLAP_STEPS)?;
                quads.extend(intersection(quad, &clip));
            }
        }
        let near = neighbors(&quads, &mut steps)?;
        let mut region = Self::default();
        let mut pieces_by_quad = Vec::with_capacity(quads.len());
        for (i, (quad, near)) in quads.iter().zip(&near).enumerate() {
            let mut pieces = vec![quad.clone()];
            for &j in near.iter().filter(|&&j| j < i) {
                steps = steps.checked_sub(OVERLAP_STEPS.checked_mul(pieces.len())?)?;
                pieces = pieces.into_iter().flat_map(|piece| difference(piece, &quads[j])).collect();
                if pieces.is_empty() {
                    break;
                }
            }
            pieces_by_quad.push(pieces);
            // The outline follows the clipped quads. Subtracting overlaps from the fill adds no outline segments.
            for (a, b) in edges(quad, TOUCH) {
                let others = near.iter().filter_map(|&j| covered(a, b, &quads[j], j < i));
                region.rim.extend(uncovered(others).into_iter().map(|(from, to)| [on_screen(a.lerp(b, from)), on_screen(a.lerp(b, to))]));
            }
        }
        for (i, pieces) in pieces_by_quad.iter().enumerate() {
            if pieces.is_empty() || (pieces.len() == 1 && near[i].is_empty()) {
                region.triangles.extend(pieces.iter().flat_map(|piece| fan(piece)));
                continue;
            }
            let nearby_pieces: Vec<_> = pieces.iter().chain(near[i].iter().flat_map(|&j| &pieces_by_quad[j])).collect();
            for piece in pieces {
                let boundary = add_edge_corners(piece, &nearby_pieces, &mut steps)?;
                if boundary.len() == piece.len() {
                    region.triangles.extend(fan(piece));
                } else {
                    // Give each segment of the divided edge its own triangle.
                    let origin = boundary[0];
                    let sum = boundary.iter().fold(Vec2::new(0.0, 0.0), |sum, &p| sum + (p - origin));
                    let center = on_screen(origin + sum / boundary.len() as f64);
                    region.triangles.extend(edges(&boundary, 0.0).map(|(a, b)| [center, on_screen(a), on_screen(b)]));
                }
            }
        }
        Some(region)
    }
}

/// Adds corners where other pieces meet the middle of an edge, using their original coordinates on both sides.
fn add_edge_corners(piece: &Convex, nearby_pieces: &[&Convex], steps: &mut usize) -> Option<Convex> {
    let mut boundary = Vec::with_capacity(piece.len());
    let mut corners = Vec::new();
    for (&a, &b) in piece.iter().zip(piece.iter().skip(1).chain(piece.first())) {
        boundary.push(a);
        let edge = b - a;
        let length = edge.hypot();
        if length <= 2.0 * CORNER_EPSILON {
            continue;
        }
        let along = edge / length;
        for other in nearby_pieces.iter().copied().filter(|&other| !std::ptr::eq(piece, other)) {
            *steps = steps.checked_sub(other.len())?;
            for &corner in other {
                let offset = corner - a;
                let distance = offset.dot(along);
                if distance > CORNER_EPSILON && distance < length - CORNER_EPSILON && along.cross(offset).abs() <= CORNER_EPSILON {
                    corners.push((distance, corner));
                }
            }
        }
        corners.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        corners.dedup_by(|next, previous| next.0 - previous.0 <= CORNER_EPSILON || on_screen(next.1) == on_screen(previous.1));
        boundary.extend(corners.drain(..).map(|(_, corner)| corner).filter(|&corner| {
            let corner = on_screen(corner);
            corner != on_screen(a) && corner != on_screen(b)
        }));
    }
    Some(boundary)
}

fn on_screen(p: Point) -> Pos2 {
    Pos2::new(p.x as f32, p.y as f32)
}

/// How far `p` is from the line through `a` and `b`, positive on the inside of a [`Convex`] with that edge.
fn side(a: Point, b: Point, p: Point) -> f64 {
    (b - a).cross(p - a) / a.distance(b)
}

/// The edges of `polygon` longer than `min_length` screen points.
fn edges(polygon: &[Point], min_length: f64) -> impl Iterator<Item = (Point, Point)> + '_ {
    let ends = polygon.iter().skip(1).chain(polygon.first());
    polygon.iter().copied().zip(ends.copied()).filter(move |(a, b)| a.distance(*b) > min_length)
}

/// `quad` with its inside on the positive side of its edges; `None` when it is no thicker than a line or a corner is not
/// finite.
fn oriented(mut quad: [Point; 4]) -> Option<Convex> {
    let doubled_area = (quad[2] - quad[0]).cross(quad[3] - quad[1]);
    if !doubled_area.is_finite() || !quad.iter().all(|p| p.is_finite()) {
        return None;
    }
    if doubled_area < 0.0 {
        quad.reverse();
    }
    let longest = quad[0].distance(quad[2]).max(quad[1].distance(quad[3]));
    (doubled_area.abs() > SPLIT_EPSILON * longest).then(|| quad.to_vec())
}

/// The parts of `polygon` outside and inside the line through `a` and `b`; `None` for a part with no area.
fn split(polygon: &[Point], a: Point, b: Point) -> (Option<Convex>, Option<Convex>) {
    let sides: Vec<f64> = polygon.iter().map(|p| side(a, b, *p)).map(|d| if d.abs() < SPLIT_EPSILON { 0.0 } else { d }).collect();
    let (mut outside, mut inside) = (Convex::new(), Convex::new());
    for (i, (&p, &d)) in polygon.iter().zip(&sides).enumerate() {
        if d <= 0.0 {
            outside.push(p);
        }
        if d >= 0.0 {
            inside.push(p);
        }
        let next = (i + 1) % polygon.len();
        if d * sides[next] < 0.0 {
            let crossing = p.lerp(polygon[next], d / (d - sides[next]));
            outside.push(crossing);
            inside.push(crossing);
        }
    }
    (sides.iter().any(|d| *d < 0.0).then_some(outside), sides.iter().any(|d| *d > 0.0).then_some(inside))
}

/// The part of `polygon` inside `other`.
fn intersection(polygon: Convex, other: &[Point]) -> Option<Convex> {
    edges(other, 0.0).try_fold(polygon, |inside, (a, b)| split(&inside, a, b).1)
}

/// The parts of `polygon` outside `other`, which do not overlap.
fn difference(polygon: Convex, other: &[Point]) -> Vec<Convex> {
    if bounds(&polygon).intersect(bounds(other)).area() == 0.0 {
        return vec![polygon];
    }
    let mut parts = Vec::new();
    let mut rest = polygon;
    for (a, b) in edges(other, 0.0) {
        let (outside, inside) = split(&rest, a, b);
        parts.extend(outside);
        let Some(inside) = inside else { return parts };
        rest = inside;
    }
    parts
}

fn bounds(polygon: &[Point]) -> Rect {
    let first = polygon.first().copied().unwrap_or_default();
    polygon.iter().fold(Rect::from_points(first, first), |r, p| r.union_pt(*p))
}

/// Do `a` and `b` meet, or lie within [`TOUCH`] of each other?
fn near(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 + TOUCH && b.x0 <= a.x1 + TOUCH && a.y0 <= b.y1 + TOUCH && b.y0 <= a.y1 + TOUCH
}

/// Checks whether an edge of either convex polygon separates it from the other by more than [`TOUCH`].
fn separated(a: &[Point], b: &[Point]) -> bool {
    [(a, b), (b, a)].into_iter().any(|(polygon, other)| edges(polygon, TOUCH).any(|(start, end)| other.iter().all(|&p| side(start, end, p) < -TOUCH)))
}

/// Finds neighbors in a grid aligned with the first polygon's first usable edge, or the screen axes if it has none.
/// Cells use the mean projected width and height. Each polygon enters all cells covered by its bounds widened by
/// [`TOUCH`]. Each pair is tested in its first shared cell. Touching pairs stay for rim coverage. Returns `None` if
/// the work exceeds `steps`.
fn neighbors(polygons: &[Convex], steps: &mut usize) -> Option<Vec<Vec<usize>>> {
    let Some(first) = polygons.first() else { return Some(Vec::new()) };
    if polygons.len() > *steps {
        return None;
    }
    let (origin, end) = edges(first, TOUCH).next().unwrap_or((Point::new(0.0, 0.0), Point::new(1.0, 0.0)));
    let edge = end - origin;
    let along = edge / edge.hypot();
    let across = Vec2::new(-along.y, along.x);
    let bounds: Vec<Rect> = polygons
        .iter()
        .map(|polygon| {
            let mut projected = polygon.iter().map(|&p| {
                let offset = p - origin;
                Point::new(offset.dot(along), offset.dot(across))
            });
            let first = projected.next().unwrap_or_default();
            projected.fold(Rect::from_points(first, first), |r, p| r.union_pt(p))
        })
        .collect();
    let count = bounds.len() as f64;
    let width = (bounds.iter().map(|r| r.width()).sum::<f64>() / count).max(TOUCH);
    let height = (bounds.iter().map(|r| r.height()).sum::<f64>() / count).max(TOUCH);
    // Center one cell at the origin. Float-to-integer casts saturate at the i64 limits.
    let cell = |x: f64, y: f64| ((x / width + 0.5).floor() as i64, (y / height + 0.5).floor() as i64);
    let mut grid: BTreeMap<(i64, i64), Vec<usize>> = BTreeMap::new();
    let mut starts = Vec::with_capacity(bounds.len());
    let mut out = vec![Vec::new(); polygons.len()];
    for (i, r) in bounds.iter().enumerate() {
        let (left, top) = cell(r.x0 - TOUCH, r.y0 - TOUCH);
        let (right, bottom) = cell(r.x1 + TOUCH, r.y1 + TOUCH);
        let cols = usize::try_from(left.abs_diff(right)).ok()?.checked_add(1)?;
        let rows = usize::try_from(top.abs_diff(bottom)).ok()?.checked_add(1)?;
        *steps = steps.checked_sub(cols.checked_mul(rows)?)?;
        starts.push((left, top));
        for x in left..=right {
            for y in top..=bottom {
                let occupants = grid.entry((x, y)).or_default();
                for &j in occupants.iter() {
                    // Charge each visit, including the ownership check on a repeated pair.
                    *steps = steps.checked_sub(1)?;
                    let (other_left, other_top) = starts[j];
                    if (x, y) != (left.max(other_left), top.max(other_top)) || !near(*r, bounds[j]) {
                        continue;
                    }
                    *steps = steps.checked_sub(EDGE_CHECK_STEPS)?;
                    if !separated(&polygons[i], &polygons[j]) {
                        *steps = steps.checked_sub(OVERLAP_STEPS)?;
                        out[i].push(j);
                        out[j].push(i);
                    }
                }
                occupants.push(i);
            }
        }
        // Earlier neighbors arrived in cell order. Later neighbors arrive in polygon order.
        out[i].sort_unstable();
    }
    Some(out)
}

/// The part of the edge from `a` to `b` that `other` covers, as fractions of the edge. An edge two polygons have in
/// common with both on the same side of it stays with the one that is `other` when it comes `earlier`.
fn covered(a: Point, b: Point, other: &[Point], earlier: bool) -> Option<(f64, f64)> {
    let (mut from, mut to) = (0.0_f64, 1.0_f64);
    for (c, d) in edges(other, 0.0) {
        let (at_a, at_b) = (side(c, d, a), side(c, d, b));
        if at_a.abs() <= TOUCH && at_b.abs() <= TOUCH {
            if !earlier && (b - a).dot(d - c) > 0.0 {
                return None;
            }
            continue;
        }
        let (at_a, at_b) = (at_a + TOUCH, at_b + TOUCH);
        if at_a < 0.0 && at_b < 0.0 {
            return None;
        }
        if at_a < 0.0 {
            from = from.max(at_a / (at_a - at_b));
        } else if at_b < 0.0 {
            to = to.min(at_a / (at_a - at_b));
        }
    }
    (from < to).then_some((from, to))
}

/// The parts of `0.0..1.0` in none of `covered`.
fn uncovered(covered: impl Iterator<Item = (f64, f64)>) -> Vec<(f64, f64)> {
    let mut covered: Vec<(f64, f64)> = covered.collect();
    covered.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut out, mut at) = (Vec::new(), 0.0);
    for (from, to) in covered {
        if from > at {
            out.push((at, from));
        }
        at = to.max(at);
    }
    if at < 1.0 {
        out.push((at, 1.0));
    }
    out
}

/// Triangles that cover the convex `polygon`.
fn fan(polygon: &[Point]) -> impl Iterator<Item = [Pos2; 3]> + '_ {
    let first = polygon.first().copied().unwrap_or_default();
    polygon.iter().skip(1).zip(polygon.iter().skip(2)).map(move |(a, b)| [first, *a, *b].map(on_screen))
}

#[cfg(test)]
mod tests;
