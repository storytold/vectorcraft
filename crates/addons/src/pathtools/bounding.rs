//! The smallest rectangle or circle around the art.

#[cfg(test)]
mod tests;

use craft_geom::kurbo::ParamCurveExtrema;
use craft_geom::{Affine, CubicBez, ParamCurve, PathSeg, Point, Rect, shapes};
use vectorcraft_doc::{Document, LiveShape, Node, NodeId, NodeKind, SymbolBoxes};
use vectorcraft_engine_art::limits::rect_in_range;

/// How far a curve may stray from the points the circle is fitted to, in points. The circle's
/// radius grows by as much, so it holds the curves themselves.
const FLATNESS: f64 = 0.01;

/// The shape a command draws.
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Rectangle,
    Circle,
}

/// What [`shape_around`] finds.
pub enum Around {
    Shape(LiveShape),
    /// The objects have no bounds or no outline.
    NoOutline,
    /// The rectangle would have no width or no height, or the circle no radius.
    NoSize,
    /// An edge of the shape would exceed the active canvas's coordinate limit ([`rect_in_range`])
    /// along either axis.
    PastCanvas,
}

/// The live rectangle or circle around `ids`, grown by `offset`. A circle halves its curves as
/// `splits` allows.
pub fn shape_around(d: &Document, symbols: &SymbolBoxes, ids: &[NodeId], kind: Kind, offset: f64, splits: Splits) -> Around {
    match kind {
        Kind::Rectangle => {
            let Some(r) = d.bounds_of_with(ids, false, symbols) else { return Around::NoOutline };
            let r = r.inflate(offset, offset);
            if !rect_in_range(r) {
                return Around::PastCanvas;
            }
            if r.width() <= 0.0 || r.height() <= 0.0 {
                return Around::NoSize;
            }
            Around::Shape(LiveShape::Rectangle {
                w: r.width(),
                h: r.height(),
                radii: [0.0; 4],
                kinds: Default::default(),
                radii_relative: false,
                xf: Affine::translate(r.origin().to_vec2()),
            })
        }
        Kind::Circle => {
            let mut gathered = Gathered::new();
            gathered.splits = splits;
            for n in ids.iter().filter_map(|id| d.node(*id)) {
                outline_points(n, symbols, &mut gathered, 0);
                gathered.compact();
            }
            let Some((center, radius)) = shapes::enclosing_circle(&gathered.points) else { return Around::NoOutline };
            if radius + offset <= 0.0 {
                return Around::NoSize;
            }
            let r = radius + FLATNESS + offset;
            let b = Rect::new(center.x - r, center.y - r, center.x + r, center.y + r);
            if !rect_in_range(b) {
                return Around::PastCanvas;
            }
            Around::Shape(LiveShape::Ellipse {
                w: b.width(),
                h: b.height(),
                pie: (0.0, 360.0),
                xf: Affine::translate(b.origin().to_vec2()),
                anchors: 4,
            })
        }
    }
}

/// Adds to `out` points on the outline of `n`, as its geometric bounds measure it: the points of
/// its paths ([`curve_points`]); the objects in the clipping path of a clip group, or of a sublayer
/// that clips its contents, that clip ([`Node::clip_objects`]), a live one that clips only in part
/// ([`Node::clips_in_part`]) by the corners of the box of what clips; the shown contents of a
/// sublayer (a layer that an opened file put inside a group); the corners of an image; and the
/// corners of the geometric bounding box of anything else, a clip group that clips by the overlap of
/// its clipping path's members included. A group or layer `depth` levels below the selected object
/// that is nested deeper than a document holds ([`vectorcraft_doc::MAX_DEPTH`]) counts by the
/// corners of its geometric bounding box.
fn outline_points(n: &Node, symbols: &SymbolBoxes, out: &mut Gathered, depth: usize) {
    let nests = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Compound { .. });
    if nests && depth >= vectorcraft_doc::MAX_DEPTH {
        out.points.extend(n.geometric_bounds_with(symbols).map(corners).into_iter().flatten());
        return;
    }
    match &n.kind {
        NodeKind::Path { path, .. } => {
            // The anchors count too, so a path of one anchor, which has no segments, is held.
            for p in path.subpaths.iter().flat_map(|sp| sp.anchors.iter().map(|a| a.p)) {
                out.points.push(p);
                out.compact();
            }
            for seg in path.to_bezpath().segments() {
                match seg {
                    PathSeg::Line(l) => out.points.extend([l.p0, l.p1]),
                    _ => curve_points(seg.to_cubic(), 0, &mut out.points, &mut out.splits),
                }
                out.compact();
            }
        }
        NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. } => {
            let clip = n.clipping_path();
            if clip.is_some_and(|c| c.holds_clip_overlap()) {
                out.points.extend(n.geometric_bounds_with(symbols).map(corners).into_iter().flatten());
                return;
            }
            for c in clip.into_iter().flat_map(|c| c.clip_objects()) {
                if c.clips_in_part() {
                    out.points.extend(c.clip_box(Some(symbols)).map(corners).into_iter().flatten());
                } else {
                    outline_points(c, symbols, out, depth + 1);
                }
                out.compact();
            }
        }
        NodeKind::Layer { .. } | NodeKind::Group { .. } | NodeKind::Compound { .. } => {
            let layer = matches!(n.kind, NodeKind::Layer { .. });
            for c in n.editing_children().iter().filter(|c| c.visible || !layer) {
                outline_points(c, symbols, out, depth + 1);
                out.compact();
            }
        }
        NodeKind::Image(im) => {
            let r = Rect::new(0.0, 0.0, im.width as f64, im.height as f64);
            out.points.extend(corners(r).map(|p| im.xf * p));
        }
        _ => out.points.extend(n.geometric_bounds_with(symbols).map(corners).into_iter().flatten()),
    }
}

/// Adds to `out` points whose convex hull, grown by [`FLATNESS`], holds the curve `c`: the ends of
/// pieces whose control points lie within [`FLATNESS`] of their chord, and for pieces still curved
/// after [`MAX_SPLITS`] halvings, or when `splits` allows no more ([`Splits::take`]), the corners of
/// [`held`]. A flat piece that ends where it starts adds its control points too, so a small loop is
/// not taken for a single point. A curve with a point that is not finite adds nothing.
fn curve_points(c: CubicBez, depth: u32, out: &mut Vec<Point>, splits: &mut Splits) {
    if ![c.p0, c.p1, c.p2, c.p3].iter().all(|p| p.is_finite()) {
        return;
    }
    let flat = [c.p1, c.p2].iter().all(|p| distance_to_segment(*p, c.p0, c.p3) <= FLATNESS);
    if flat {
        out.extend([c.p0, c.p3]);
        if c.p0 == c.p3 {
            out.extend([c.p1, c.p2]);
        }
    } else if depth >= MAX_SPLITS || !splits.take(depth) {
        out.extend(held(c));
    } else {
        let (a, b) = c.subdivide();
        curve_points(a, depth + 1, out, splits);
        curve_points(b, depth + 1, out, splits);
    }
}

/// The corners of the convex hull of `c`'s control points cut down to `c`'s bounding box. Each of
/// the two holds the curve, so the part they share holds it too. When the cut leaves nothing, which
/// rounding can cause, it gives the box's corners.
fn held(c: CubicBez) -> Vec<Point> {
    let b = ParamCurveExtrema::bounding_box(&c);
    let mut poly = shapes::convex_hull(vec![c.p0, c.p1, c.p2, c.p3]);
    for (x, bound, below) in [(true, b.x0, false), (true, b.x1, true), (false, b.y0, false), (false, b.y1, true)] {
        poly = clip(&poly, x, bound, below);
    }
    if poly.is_empty() { corners(b).to_vec() } else { poly }
}

/// The convex polygon `poly` cut at `bound` on the x axis (`x`) or the y axis: the part at or below
/// `bound` when `below`, else at or above it.
fn clip(poly: &[Point], x: bool, bound: f64, below: bool) -> Vec<Point> {
    let v = |p: Point| if x { p.x } else { p.y };
    let inside = |p: Point| if below { v(p) <= bound } else { v(p) >= bound };
    let mut out = vec![];
    for (&a, &b) in poly.iter().zip(poly.iter().cycle().skip(1)) {
        if inside(a) {
            out.push(a);
        }
        if inside(a) != inside(b) {
            let mut p = a.lerp(b, (bound - v(a)) / (v(b) - v(a)));
            if x {
                p.x = bound;
            } else {
                p.y = bound;
            }
            out.push(p);
        }
    }
    out
}

/// How many halvings [`curve_points`] makes for one command, over every curve it measures, before
/// it halves each further curve [`MIN_SPLITS`] times only; with `each`, every shape gets an equal
/// share ([`split_share`]).
const TOTAL_SPLITS: usize = 1 << 20;

/// How many more halvings [`curve_points`] makes for one command once [`TOTAL_SPLITS`] is used up,
/// each within the first [`MIN_SPLITS`] halvings of a curve; with `each`, shared as
/// [`TOTAL_SPLITS`] is. After that, curves count by [`held`] whole.
const EARLY_SPLITS: usize = 7 << 20;

/// How many times [`curve_points`] halves a curve once [`TOTAL_SPLITS`] is used up: 8 pieces, which
/// keeps the circle fitted to a circle of four curves less than 0.3% larger than that circle.
const MIN_SPLITS: u32 = 3;

/// The halvings [`curve_points`] may still make.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Splits {
    /// Halvings at any depth.
    any: usize,
    /// Halvings within the first [`MIN_SPLITS`] of a curve, once `any` is used up.
    early: usize,
}

impl Splits {
    /// Takes one halving of a piece `depth` halvings into its curve; false when none is left.
    fn take(&mut self, depth: u32) -> bool {
        if self.any > 0 {
            self.any -= 1;
        } else if depth < MIN_SPLITS && self.early > 0 {
            self.early -= 1;
        } else {
            return false;
        }
        true
    }
}

/// The points that a circle around `n` is measured by.
#[cfg(any(test, feature = "test-access"))]
pub(crate) fn gathered(n: &Node, symbols: &SymbolBoxes) -> Vec<Point> {
    let mut out = Gathered::new();
    outline_points(n, symbols, &mut out, 0);
    out.points
}

/// The halvings each of `shapes` shapes may make: an equal share of [`TOTAL_SPLITS`] and of
/// [`EARLY_SPLITS`].
pub fn split_share(shapes: usize) -> Splits {
    let n = shapes.max(1);
    Splits { any: TOTAL_SPLITS / n, early: EARLY_SPLITS / n }
}

/// How many points [`outline_points`] gathers before it keeps only the corners of their convex hull.
const COMPACT_AT: usize = 1 << 16;

/// Points gathered for a circle, kept down to the corners of their convex hull whenever they grow
/// past `limit`: only the hull decides the circle. The points held stay within about twice the
/// hull's corners, and grow only with the anchors and objects measured and the halvings
/// ([`TOTAL_SPLITS`] and [`EARLY_SPLITS`]).
struct Gathered {
    points: Vec<Point>,
    limit: usize,
    /// The halvings [`curve_points`] may still make (one shape's whole share at first).
    splits: Splits,
}

impl Gathered {
    fn new() -> Self {
        Self { points: vec![], limit: COMPACT_AT, splits: split_share(1) }
    }

    /// Keeps only the hull's corners once there are more than `limit` points; the next time waits
    /// until there are twice as many as the hull has, so each point is sorted a few times at most.
    fn compact(&mut self) {
        if self.points.len() > self.limit {
            self.points = shapes::convex_hull(std::mem::take(&mut self.points));
            self.limit = (self.points.len() * 2).max(COMPACT_AT);
        }
    }
}

/// How many times [`curve_points`] halves a curve at most: up to 1,024 pieces.
const MAX_SPLITS: u32 = 10;

/// The distance from `p` to the segment from `a` to `b`.
fn distance_to_segment(p: Point, a: Point, b: Point) -> f64 {
    let ab = b - a;
    let len2 = ab.hypot2();
    let t = if len2 > 0.0 { ((p - a).dot(ab) / len2).clamp(0.0, 1.0) } else { 0.0 };
    (p - (a + ab * t)).hypot()
}

fn corners(r: Rect) -> [Point; 4] {
    [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)]
}
