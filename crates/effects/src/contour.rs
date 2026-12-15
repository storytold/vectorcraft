//! A bounded raster of the gradient on the boundary of a filled region.

use craft_geom::kurbo::{BezPath, CubicBez, ParamCurve, PathEl, Point, Rect, Shape, Vec2};
use craft_geom::{FillRule, PathData};
use vectorcraft_doc::color::gradient::{Ramp, dither_noise};
use vectorcraft_doc::color::{Color, ContourDirection, GradientPaint};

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
}

impl ContourRaster {
    /// Cheap rejection before doing any work on an oversized outline.
    pub fn can_sample(path: &BezPath) -> bool {
        !path.elements().is_empty() && path.elements().len() <= MAX_EDGES
    }

    /// Sample the fill-rule interior of the path. Outward paints the first stop inside
    /// the shape and reaches the last stop just before the outer edge.
    ///
    /// Resolution decreases with path complexity and extent so one image stays within a
    /// fixed sample budget. Returns None if the path exceeds the outline budget or if
    /// its bounds cannot be rendered.
    pub fn new(
        g: &GradientPaint,
        path: &BezPath,
        even_odd: bool,
        pixels_per_point: f64,
        fill: bool,
        rgb: &dyn Fn(&Color) -> [f32; 3],
    ) -> Option<Self> {
        let contour = g.contour().filter(|c| c.valid())?;
        if !Self::can_sample(path) || g.gradient.stops.is_empty() {
            return None;
        }
        // Resolve nonzero overlaps and holes before measuring distances. An internal edge
        // can cross the original path and still leave the same fill on both sides.
        let rule = if even_odd { FillRule::EvenOdd } else { FillRule::NonZero };
        let path = craft_pathops::try_normalize(&PathData::from_bezpath(path), rule).ok()?.to_bezpath();
        if !Self::can_sample(&path) {
            return None;
        }
        let shape = path.bounding_box();
        let bounds = contour.bounds(shape);
        if !bounds.is_finite() || shape.width() <= 0.0 || shape.height() <= 0.0 || bounds.width() <= 0.0 || bounds.height() <= 0.0 {
            return None;
        }
        let scale = pixels_per_point.min(MAX_SIDE / bounds.width().max(bounds.height()));
        if !scale.is_finite() || scale <= 0.0 {
            return None;
        }
        let outline = edges(&path, (0.25 / scale).min(contour.distance * 0.05).max(1e-7))?;
        let along = |length: f64, k: f64| (length * k).floor().clamp(1.0, MAX_SIDE) as u16;
        let (mut width, mut height) = (along(bounds.width(), scale), along(bounds.height(), scale));
        let budget = MAX_EDGE_SAMPLES / outline.len();
        let cells = |w, h| usize::from(w) * usize::from(h);
        if cells(width, height) > budget {
            let shrink = (budget as f64 / cells(width, height) as f64).sqrt();
            width = along(f64::from(width), shrink);
            height = along(f64::from(height), shrink);
            // A very thin image may have already reached one row or column.
            width = width.min((budget / usize::from(height)).max(1) as u16);
            height = height.min((budget / usize::from(width)).max(1).min(usize::from(u16::MAX)) as u16);
        }
        let dx = bounds.width() / f64::from(width);
        let dy = bounds.height() / f64::from(height);
        let transition = dx.max(dy);
        let ramp = Ramp::new(&g.gradient, rgb);
        let outward = contour.direction == ContourDirection::Outward;
        let dither = fill && g.gradient.dither;
        let mut rgba = Vec::with_capacity(cells(width, height) * 4);
        for y in 0..height {
            for x in 0..width {
                let p = Point::new(bounds.x0 + (f64::from(x) + 0.5) * dx, bounds.y0 + (f64::from(y) + 0.5) * dy);
                let signed = signed_distance(&outline, p);
                let (d, coverage) = if outward { (-signed, signed + contour.distance) } else { (signed, signed) };
                let [r, g, b, a] = ramp.at((d / contour.distance).clamp(0.0, 1.0) as f32);
                let q = |v: f32, noise: f32| (v * 255.0 + noise).round().clamp(0.0, 255.0) as u8;
                let channel = |v, id| q(v, if dither { dither_noise(u32::from(x), u32::from(y), id) } else { 0.0 });
                let a = a * (0.5 + coverage / transition).clamp(0.0, 1.0) as f32;
                rgba.extend([channel(r, 0), channel(g, 1), channel(b, 2), q(a, 0.0)]);
            }
        }
        Some(Self { bounds, width, height, rgba })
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
    let from = p - start;
    let fraction = if length_squared == 0.0 { 0.0 } else { (from.dot(vector) / length_squared).clamp(0.0, 1.0) };
    (from - vector * fraction).hypot2()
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

fn signed_distance(edges: &[Edge], p: Point) -> f64 {
    let mut winding = 0i32;
    let mut squared = f64::INFINITY;
    for &Edge { start, vector, length_squared } in edges {
        squared = squared.min(distance_squared(start, vector, length_squared, p));
        let from = p - start;
        let up = from.y >= 0.0 && from.y < vector.y;
        let down = from.y < 0.0 && from.y >= vector.y;
        if up && vector.cross(from) > 0.0 {
            winding += 1;
        } else if down && vector.cross(from) < 0.0 {
            winding -= 1;
        }
    }
    squared.sqrt().copysign(if winding == 0 { -1.0 } else { 1.0 })
}
