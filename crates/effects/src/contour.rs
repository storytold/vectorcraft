//! A bounded raster of the gradient on the boundary of a filled region.

use craft_geom::kurbo::{Affine, BezPath, CubicBez, ParamCurve, PathEl, Point, Rect, Shape, Vec2};
use craft_geom::{FillRule, PathData};
use vectorcraft_doc::MAX_COORD;
use vectorcraft_doc::color::gradient::{Ramp, dither_noise, shown_area};
use vectorcraft_doc::color::{Color, ContourDirection, ContourGradient, GradientPaint};

/// Paths whose thickest subpath is thinner than this, in points, are enlarged to about this size
/// while their overlaps are resolved ([`enlargement`]).
const REGION_SIDE: f64 = 10.0;
const MAX_EDGES: usize = 4096;
const MAX_CURVE_DEPTH: u8 = 8;
const MAX_SIDE: f64 = 1024.0;
const MAX_EDGE_SAMPLES: usize = 8_000_000;

/// One baked RGBA image in the path's coordinate space.
pub struct ContourRaster {
    pub bounds: Rect,
    pub width: u16,
    pub height: u16,
    /// Unpremultiplied RGBA, top to bottom.
    pub rgba: Vec<u8>,
    /// Whether any covered cell sampled ramp opacity below one, before applying coverage.
    pub has_stop_transparency: bool,
    /// Whether any covered cell sampled positive ramp opacity, before quantizing alpha.
    pub has_visible_samples: bool,
    /// When present, the image carries only stop opacity. The renderer fills this path
    /// with the image to apply geometry coverage on its output grid.
    pub hard_edge_path: Option<BezPath>,
}

/// The contour could not be sampled within the geometry or raster limits.
#[derive(Debug)]
pub struct ContourRasterError;

impl ContourRaster {
    /// Cheap rejection before doing any work on an oversized outline.
    pub fn can_sample(path: &BezPath) -> bool {
        !path.elements().is_empty() && path.elements().len() <= MAX_EDGES
    }

    /// Sample the fill-rule interior of the path. Outward paints the first stop inside
    /// the shape and reaches the last stop just before the outer edge.
    ///
    /// Resolution decreases with path complexity and extent so one image stays within a
    /// fixed sample budget. An empty filled region returns `Ok(None)`.
    pub fn new(
        g: &GradientPaint,
        path: &BezPath,
        even_odd: bool,
        pixels_per_point: f64,
        fill: bool,
        rgb: &dyn Fn(&Color) -> [f32; 3],
    ) -> Result<Option<Self>, ContourRasterError> {
        Self::sample(g, path, even_odd, pixels_per_point, fill, false, rgb)
    }

    /// [`Self::new`] for a file that shows `page` of the path's space. When the sample budget would
    /// make the image coarser, it covers only what `page` shows of the contour, and a sample
    /// around it. `Ok(None)` when `page` shows none of a contour that large.
    pub fn on_page(
        g: &GradientPaint,
        path: &BezPath,
        even_odd: bool,
        pixels_per_point: f64,
        fill: bool,
        page: Rect,
        rgb: &dyn Fn(&Color) -> [f32; 3],
    ) -> Result<Option<Self>, ContourRasterError> {
        Self::sample_shown(g, path, even_odd, (pixels_per_point, Some(page)), fill, false, rgb)
    }

    /// Sample with optional separate geometry for hard edges. Soft images bake coverage
    /// into their alpha channel.
    pub fn sample(
        g: &GradientPaint,
        path: &BezPath,
        even_odd: bool,
        pixels_per_point: f64,
        fill: bool,
        hard_edges: bool,
        rgb: &dyn Fn(&Color) -> [f32; 3],
    ) -> Result<Option<Self>, ContourRasterError> {
        Self::sample_shown(g, path, even_odd, (pixels_per_point, None), fill, hard_edges, rgb)
    }

    /// [`Self::sample`], or [`Self::on_page`] with a page.
    fn sample_shown(
        g: &GradientPaint,
        path: &BezPath,
        even_odd: bool,
        (pixels_per_point, page): (f64, Option<Rect>),
        fill: bool,
        hard_edges: bool,
        rgb: &dyn Fn(&Color) -> [f32; 3],
    ) -> Result<Option<Self>, ContourRasterError> {
        if path.elements().is_empty() {
            return Ok(None);
        }
        let contour = g.contour().filter(|c| c.valid()).ok_or(ContourRasterError)?;
        if !Self::can_sample(path) || g.gradient.stops.is_empty() {
            return Err(ContourRasterError);
        }
        let rule = if even_odd { FillRule::EvenOdd } else { FillRule::NonZero };
        let outward = contour.direction == ContourDirection::Outward;
        let grow = (hard_edges && outward).then_some(contour.distance);
        // The region with its measures, resolved at the size of `large`.
        let measured = |large: Enlarged| {
            let Some(region) = clean_region(path, rule, grow, large)? else { return Ok(None) };
            let shape = region.path.bounding_box();
            let bounds = contour.bounds(shape);
            if !bounds.is_finite() || shape.width() <= 0.0 || shape.height() <= 0.0 || bounds.width() <= 0.0 || bounds.height() <= 0.0 {
                return Err(ContourRasterError);
            }
            let whole = SampledArea::new(&region.path, contour, bounds, pixels_per_point).ok_or(ContourRasterError)?;
            Ok(Some((region, whole)))
        };
        let large = enlargement(path, contour);
        let mut region = measured(large);
        if region.is_err() && large.scale > 1.0 {
            // The enlarged path keeps pieces that merge at its own size, which can be too many.
            region = measured(Enlarged::NOT);
        }
        let Some((CleanRegion { path, grown }, whole)) = region? else { return Ok(None) };
        let shown = match page {
            Some(page) => whole.on_page(&path, contour, pixels_per_point, page),
            None => Some(whole),
        };
        let Some(SampledArea { bounds, scale, outline }) = shown else { return Ok(None) };
        let budget = MAX_EDGE_SAMPLES / outline.len();
        let (width, height) = raster_size(bounds, scale, pixels_per_point, contour, budget);
        let dx = bounds.width() / f64::from(width);
        let dy = bounds.height() / f64::from(height);
        let ramp = Ramp::new(&g.gradient, rgb);
        let hard_edge_path = grown.or_else(|| hard_edges.then_some(path));
        let dither = fill && g.gradient.dither;
        let mut rgba = Vec::with_capacity(usize::from(width) * usize::from(height) * 4);
        let mut has_stop_transparency = false;
        let mut has_visible_samples = false;
        for y in 0..height {
            for x in 0..width {
                let p = Point::new(bounds.x0 + (f64::from(x) + 0.5) * dx, bounds.y0 + (f64::from(y) + 0.5) * dy);
                let (signed, normal) = signed_distance(&outline, p);
                let (d, coverage) = if outward { (-signed, signed + contour.distance) } else { (signed, signed) };
                let [r, g, b, a] = ramp.at((d / contour.distance).clamp(0.0, 1.0) as f32);
                let q = |v: f32, noise: f32| (v * 255.0 + noise).round().clamp(0.0, 255.0) as u8;
                let channel = |v, id| q(v, if dither { dither_noise(u32::from(x), u32::from(y), id) } else { 0.0 });
                let coverage = if hard_edges {
                    1.0
                } else {
                    let footprint = normal.x.abs() * dx + normal.y.abs() * dy;
                    (0.5 + coverage / footprint).clamp(0.0, 1.0) as f32
                };
                has_stop_transparency |= coverage > 0.0 && a < 1.0;
                has_visible_samples |= coverage > 0.0 && a > 0.0;
                let a = a * coverage;
                rgba.extend([channel(r, 0), channel(g, 1), channel(b, 2), q(a, 0.0)]);
            }
        }
        Ok(Some(Self { bounds, width, height, rgba, has_stop_transparency, has_visible_samples, hard_edge_path }))
    }

    /// The area covered by cells at or above `alpha`, for output formats without soft masks.
    /// Neighboring cells on a row share one rectangle. None if the outline would exceed
    /// the writer's path budget.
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
}

/// The region a path fills, without overlaps, at the path's own size.
struct CleanRegion {
    path: BezPath,
    /// The region grown by the distance asked for.
    grown: Option<BezPath>,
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
}

/// The region `path` fills, resolved and grown by `grow` at the size of `large`. `None` for a path
/// that fills nothing.
fn clean_region(path: &BezPath, rule: FillRule, grow: Option<f64>, large: Enlarged) -> Result<Option<CleanRegion>, ContourRasterError> {
    let Enlarged { scale, center } = large;
    let there = Affine::scale(scale) * Affine::translate(-center);
    // Resolve nonzero overlaps and holes before measuring distances. An internal edge
    // can cross the original path and still leave the same fill on both sides.
    let region = craft_pathops::try_normalize(&PathData::from_bezpath(&(there * path)), rule).map_err(|_| ContourRasterError)?;
    if region.is_empty() {
        return Ok(None);
    }
    let back = Affine::translate(center) * Affine::scale(scale.recip());
    let clean = back * region.to_bezpath();
    if !ContourRaster::can_sample(&clean) {
        return Err(ContourRasterError);
    }
    let grown = match grow {
        Some(distance) => {
            let grown = craft_pathops::try_offset_path(&region, distance * scale, craft_pathops::Join::Round, 4.0).map_err(|_| ContourRasterError)?;
            Some(back * grown.to_bezpath())
        }
        None => None,
    };
    Ok(Some(CleanRegion { path: clean, grown }))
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

/// The area an image covers and the outline its samples measure their distance to.
struct SampledArea {
    bounds: Rect,
    /// Samples a unit of the path's space, before the edge budget.
    scale: f64,
    outline: Vec<Edge>,
}

impl SampledArea {
    fn new(path: &BezPath, contour: ContourGradient, bounds: Rect, pixels_per_point: f64) -> Option<Self> {
        let scale = pixels_per_point.min(MAX_SIDE / bounds.width().max(bounds.height()));
        if !scale.is_finite() || scale <= 0.0 {
            return None;
        }
        let outline = edges(path, (0.25 / scale).min(contour.distance * 0.05).max(1e-7))?;
        Some(Self { bounds, scale, outline })
    }

    /// The area itself when its image has all of its samples, else what `page` shows of it and a
    /// sample around that. `None` when `page` shows none of an area that large.
    fn on_page(self, path: &BezPath, contour: ContourGradient, pixels_per_point: f64, page: Rect) -> Option<Self> {
        let fits = |bounds: Rect, scale: f64, budget: usize| {
            scale >= pixels_per_point && samples(bounds.width(), pixels_per_point) * samples(bounds.height(), pixels_per_point) <= budget
        };
        if fits(self.bounds, self.scale, MAX_EDGE_SAMPLES / self.outline.len()) {
            return Some(self);
        }
        let page = page.abs();
        let visible = page.intersect(self.bounds);
        if page.is_finite() && (visible.width() <= 0.0 || visible.height() <= 0.0) {
            return None;
        }
        let part = shown_area(self.bounds, page, [pixels_per_point; 2])?;
        if part == self.bounds {
            return Some(self);
        }
        // A finer outline has more edges and so fewer samples: it is used where the samples still lie
        // at least as close together as in an image of the whole area.
        let finer = Self::new(path, contour, part, pixels_per_point)
            .filter(|fine| fine.outline.len() as f64 * part.area() <= self.outline.len() as f64 * self.bounds.area());
        let outline = finer.map_or(self.outline, |fine| fine.outline);
        let scale = |part: Rect| pixels_per_point.min(MAX_SIDE / part.width().max(part.height()));
        let budget = MAX_EDGE_SAMPLES / outline.len();
        if fits(part, scale(part), budget) {
            return Some(Self { bounds: part, scale: scale(part), outline });
        }

        let spacing = |bounds: Rect| {
            let (width, height) = raster_size(bounds, scale(bounds), pixels_per_point, contour, budget);
            [bounds.width() / f64::from(width), bounds.height() / f64::from(height)]
        };
        let padded = |[dx, dy]: [f64; 2]| shown_area(self.bounds, page, [dx.recip(), dy.recip()]);
        let mut bounds = part.union(padded(spacing(part))?);
        loop {
            let [dx, dy] = spacing(bounds);
            // Check the centers again because padding changes the grid.
            if (bounds.x0 == self.bounds.x0 || bounds.x0 + dx / 2.0 < page.x0)
                && (bounds.x1 == self.bounds.x1 || bounds.x1 - dx / 2.0 > page.x1)
                && (bounds.y0 == self.bounds.y0 || bounds.y0 + dy / 2.0 < page.y0)
                && (bounds.y1 == self.bounds.y1 || bounds.y1 - dy / 2.0 > page.y1)
            {
                return Some(Self { bounds, scale: scale(bounds), outline });
            }
            let expanded = bounds.union(padded([dx, dy])?);
            bounds = if expanded == bounds { self.bounds } else { expanded };
        }
    }
}

/// How many samples at `pitch` a unit lie along `length`.
fn samples(length: f64, pitch: f64) -> usize {
    (length * pitch).floor().clamp(1.0, MAX_SIDE) as usize
}

fn raster_size(bounds: Rect, scale: f64, pixels_per_point: f64, contour: ContourGradient, budget: usize) -> (u16, u16) {
    let (long, short) = (bounds.width().max(bounds.height()), bounds.width().min(bounds.height()));
    let mut along = samples(long, scale);
    let mut across = samples(short, scale);
    if along * across > budget {
        let shrink = (budget as f64 / (along * across) as f64).sqrt();
        along = samples(along as f64, shrink);
        across = samples(across as f64, shrink);
    }
    if contour.direction == ContourDirection::Outward {
        // A shared scale can center the only cross-axis texel inside the shape. Reserve a
        // square share of the budget at a pitch suited to the band.
        let band_pitch = pixels_per_point.min(2.0 / contour.distance);
        let mut reserved = samples(short, band_pitch).min((budget as f64).sqrt() as usize);
        let band_diameter = 2.0 * contour.distance;
        let keep_along = if short / band_diameter < across as f64 {
            // The cross-axis edge samples already reach the band. Preserve the long-axis
            // pitch so its edge samples still reach the same part of the ramp.
            along as f64
        } else {
            // While gaining cross-axis coverage, keep long-axis samples inside the band
            // if they already reach it.
            (long / band_diameter).floor() + 1.0
        };
        if keep_along <= along as f64 {
            reserved = reserved.min(budget / keep_along as usize);
        }
        across = across.max(reserved);
    }
    across = across.min(budget);
    along = along.min(budget / across);
    if bounds.width() >= bounds.height() { (along as u16, across as u16) } else { (across as u16, along as u16) }
}

#[derive(Clone, Copy)]
struct Edge {
    start: Point,
    vector: Vec2,
    length_squared: f64,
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
        edges.push(Edge { start, vector, length_squared });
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

fn signed_distance(edges: &[Edge], p: Point) -> (f64, Vec2) {
    let mut winding = 0i32;
    let mut squared = f64::INFINITY;
    let mut normal = Vec2::new(1.0, 0.0);
    for &Edge { start, vector, length_squared } in edges {
        let offset = edge_offset(start, vector, length_squared, p);
        let distance = offset.hypot2();
        if distance < squared {
            squared = distance;
            normal = if distance == 0.0 { Vec2::new(-vector.y, vector.x) } else { offset };
        }
        let from = p - start;
        let up = from.y >= 0.0 && from.y < vector.y;
        let down = from.y < 0.0 && from.y >= vector.y;
        if up && vector.cross(from) > 0.0 {
            winding += 1;
        } else if down && vector.cross(from) < 0.0 {
            winding -= 1;
        }
    }
    (squared.sqrt().copysign(if winding == 0 { -1.0 } else { 1.0 }), normal.normalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_doc::color::{Gradient, GradientKind, GradientStop};

    /// A shape of a hundredth of a point, as a glyph of tiny type that is shown a thousandfold, has
    /// the image and the outer edge that the same shape has at the size it is shown at.
    #[test]
    fn a_tiny_shape_is_sampled_as_the_same_shape_at_its_shown_size() {
        let sampled = |side: f64, direction: ContourDirection| {
            let g = GradientPaint {
                contour: Some(ContourGradient { distance: side / 4.0, direction }),
                ..GradientPaint::new(Gradient::new(
                    GradientKind::Contour,
                    vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)],
                ))
            };
            let square = Rect::new(side, side, 2.0 * side, 2.0 * side).to_path(0.1);
            ContourRaster::sample(&g, &square, false, 64.0 / side, true, true, &Color::to_rgb).unwrap().expect("the shape is not empty")
        };
        for (direction, shown) in [(ContourDirection::Inward, 1.0), (ContourDirection::Outward, 1.5)] {
            let (tiny, large) = (sampled(0.008, direction), sampled(8.0, direction));
            assert!(tiny.width.abs_diff(large.width) <= 1 && tiny.height.abs_diff(large.height) <= 1, "{direction:?}: {} px", tiny.width);
            let middle = |r: &ContourRaster| {
                let at = 4 * (usize::from(r.height / 2) * usize::from(r.width) + usize::from(r.width / 2));
                [r.rgba[at], r.rgba[at + 1], r.rgba[at + 2], r.rgba[at + 3]]
            };
            assert_eq!(middle(&tiny), middle(&large), "{direction:?}");
            let edge = tiny.hard_edge_path.expect("hard edges").bounding_box();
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
        let image = ContourRaster::sample(&g, &path, false, 100.0, true, true, &Color::to_rgb).unwrap().expect("the bars are kept");
        let edge = image.hard_edge_path.expect("hard edges");
        assert_eq!(PathData::from_bezpath(&edge).subpaths.len(), 40);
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
            let image = ContourRaster::sample(&g, &path, false, 100.0, true, true, &Color::to_rgb).unwrap();
            let edge = image.unwrap_or_else(|| panic!("the bar at {degrees} degrees and {x} is kept")).hard_edge_path.expect("hard edges");
            let area = (Affine::translate((-x, 0.0)) * edge).area();
            assert!((area.abs() - 0.08).abs() < 0.001, "{degrees} at {x}: {area}");
        }
    }

    #[test]
    fn thin_outward_contour_samples_both_long_edges() {
        let mut first = GradientStop::new(0.0, Color::BLACK);
        first.opacity = 0.0;
        let g = GradientPaint {
            contour: Some(ContourGradient { distance: 0.4, direction: ContourDirection::Outward }),
            ..GradientPaint::new(Gradient::new(GradientKind::Contour, vec![first, GradientStop::new(1.0, Color::BLACK)]))
        };
        for bounds in [Rect::new(0.0, 0.0, 1000.0, 0.1), Rect::new(0.0, 0.0, 0.1, 1000.0), Rect::new(0.0, 0.0, 1000.0, 10.0)] {
            for hard_edges in [false, true] {
                let image = ContourRaster::sample(&g, &bounds.to_path(0.1), false, 8.0, true, hard_edges, &Color::to_rgb).unwrap().unwrap();
                let (w, h) = (usize::from(image.width), usize::from(image.height));
                assert!(w.max(h) <= MAX_SIDE as usize);
                let alpha = |x, y| image.rgba[4 * (y * w + x) + 3];
                let (a, b) = if w > h { (alpha(w / 2, 0), alpha(w / 2, h - 1)) } else { (alpha(0, h / 2), alpha(w - 1, h / 2)) };
                assert!(a > 0 && b > 0, "both outward bands carry visible ramp samples");
            }
        }
        let (w, h) = raster_size(Rect::new(0.0, 0.0, 1000.0, 0.9), 1.0, 8.0, g.contour().unwrap(), 32);
        assert!(usize::from(w) * usize::from(h) <= 32 && h > 1, "the total work budget preserves samples across the band");
    }

    #[test]
    fn outward_band_reservation_keeps_samples_on_the_long_axis() {
        let mut first = GradientStop::new(0.0, Color::BLACK);
        first.opacity = 0.0;
        let mut clear = GradientStop::new(0.02, Color::BLACK);
        clear.opacity = 0.0;
        let g = GradientPaint {
            contour: Some(ContourGradient { distance: 8.49, direction: ContourDirection::Outward }),
            ..GradientPaint::new(Gradient::new(GradientKind::Contour, vec![first, clear, GradientStop::new(1.0, Color::BLACK)]))
        };
        let mut path = Rect::new(0.0, 0.0, 1000.0, 800.0).to_path(0.1);
        for i in 0..600 {
            let x = 100.0 + f64::from(i % 30) * 25.0;
            let y = 100.0 + f64::from(i / 30) * 30.0;
            path.extend(Rect::new(x, y, x + 4.0, y + 4.0).to_path(0.1));
        }
        let image = ContourRaster::new(&g, &path, true, 1.0, true, &Color::to_rgb).unwrap().unwrap();
        let (w, h) = (usize::from(image.width), usize::from(image.height));
        assert!(w * h * (601 * 4) <= MAX_EDGE_SAMPLES);
        let alpha = |x, y| image.rgba[4 * (y * w + x) + 3];
        assert!(alpha(0, h / 2) > 0 && alpha(w - 1, h / 2) > 0, "the left and right bands still carry visible ramp samples");
        assert!(alpha(w / 2, 0) > 0 && alpha(w / 2, h - 1) > 0, "the top and bottom bands carry visible ramp samples");
    }

    /// Past the limit on samples a side, or on samples and edges, the image covers what the page
    /// shows at full resolution, with each sample at its distance from the whole outline. An image
    /// within the limits is the same with a page, and one off the page is left out.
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
        assert!(f64::from(whole(&large).width) < 0.3 * 4000.0, "coarser than a sample a point");
        let image = on_page(&large, page).unwrap();
        assert_eq!((image.bounds, image.width, image.height), (Rect::new(100.0, -1.0, 201.0, 201.0), 101, 202));
        for x in 0..101 {
            let want = 255.0 * ((x as f64 + 0.5) / 100.0).min(1.0);
            let got = image.rgba[4 * (100 * 101 + x)];
            assert!((f64::from(got) - want).abs() <= 2.0, "sample {x}: {got}, not {want}");
        }

        // A page that has too many samples itself: the outermost ones are still centered off it.
        let wide = Rect::new(0.0, 0.0, 3000.0, 200.0);
        let image = on_page(&Rect::new(-20000.0, -900.0, 23000.0, 1100.0).to_path(0.1), wide).unwrap();
        let half = image.bounds.width() / f64::from(image.width) / 2.0;
        assert!(half > 1.0 && image.bounds.x0 + half < 0.0 && image.bounds.x1 - half > 3000.0, "{:?}, {} samples", image.bounds, image.width);

        let mut holes = Rect::new(0.0, 0.0, 1000.0, 800.0).to_path(0.1);
        for i in 0..600 {
            let (x, y) = (100.0 + f64::from(i % 30) * 25.0, 100.0 + f64::from(i / 30) * 30.0);
            holes.extend(Rect::new(x, y, x + 4.0, y + 4.0).to_path(0.1));
        }
        assert!(whole(&holes).width < 200, "coarser for its many edges");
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
                contour: Some(ContourGradient { distance, direction: ContourDirection::Outward }),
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
        let g = GradientPaint::new(Gradient::new(
            GradientKind::Contour,
            vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)],
        ));
        for bounds in [Rect::new(0.0, 0.0, 1000.0, 0.1), Rect::new(0.0, 0.0, 0.1, 1000.0)] {
            let image = ContourRaster::new(&g, &bounds.to_path(0.1), false, 64.0, true, &Color::to_rgb).unwrap().unwrap();
            let (w, h) = (usize::from(image.width), usize::from(image.height));
            assert!(w.min(h) == 1 && w.max(h) <= 1024);
            assert_eq!(image.rgba[4 * (h / 2 * w + w / 2) + 3], 255, "the thin interior stays opaque");
        }
        assert!(matches!(ContourRaster::new(&g, &BezPath::new(), false, 64.0, true, &Color::to_rgb), Ok(None)));
    }
}
