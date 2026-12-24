//! Clips for strokes outside a shape ([`outside_clip`]), in file formats that clip by a path and
//! have no masks.

use std::borrow::Cow;
use std::cell::Cell;

use craft_geom::{FillRule, PathData, SubPath};
use craft_pathops::{BoolOp, DEFAULT_PRECISION};
use kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape};

/// Export warning when the clip of an outside stroke may not follow the area its shape fills.
pub const OUTSIDE_CLIP_INEXACT: &str = "an outside stroke may cover its fill, or stop short, where parts of a complex path overlap";

/// Most steps taken to tell whether a shape overlaps itself.
const MAX_STEPS: usize = 1 << 24;
/// The steps each straight edge of a contour takes before it is compared: about 100 bytes are held
/// for one, so the edges of a shape take at most about 200 MB.
const EDGE_STEPS: usize = 8;
/// Smallest longer side a shape is united at (points).
const UNITED_SIZE: f64 = 1000.0;
/// How closely a contour is followed by straight edges to find where it meets another or itself, as
/// a share of its longer side.
const EDGE_TOL: f64 = 1e-4;
/// The farthest those edges may lie from a contour of any size (points where it is drawn). Two curves
/// that overlap at their edges by less than about twice this, too little to see, may be missed.
const MAX_EDGE_TOL: f64 = 0.01;
/// The closest a contour is followed, however large it is drawn, as a share of its longer side.
const MIN_EDGE_TOL: f64 = 1e-9;
/// How far apart two points of a contour may lie to be one, as a share of the distance its edges
/// follow it at.
const ROUNDING: f64 = 1e-5;
/// Most columns and rows [`any_pair`] sorts boxes into.
const MAX_CELLS: usize = 1024;

/// The path that clips, by the even-odd rule, to what of `frame` lies outside `shape` filled by
/// `rule`: the frame plus [`even_odd_shape`]. The flag is false when the clip may not be exact
/// ([`OUTSIDE_CLIP_INEXACT`]). `stretch` is how many times as large as here the clip is drawn.
pub fn outside_clip(shape: &BezPath, rule: FillRule, frame: Rect, stretch: f64) -> (BezPath, bool) {
    let mut outside = frame.to_path(0.1);
    let (shape, exact) = even_odd_shape(shape, rule, stretch);
    outside.extend(shape.iter());
    (outside, exact)
}

/// A path that covers by the even-odd rule what `shape` covers by `rule`. Where a nonzero shape
/// overlaps itself (a strikethrough over a letter, a five-pointed star drawn in one line), even-odd
/// would leave the overlap out, so such a shape is united; any other is returned as it is. The flag
/// is false when the union could not be made or verified; the path is then the unverified union, or
/// without one the shape as it is. `stretch` is how many times as large as here the path is drawn.
pub fn even_odd_shape(shape: &BezPath, rule: FillRule, stretch: f64) -> (Cow<'_, BezPath>, bool) {
    if rule != FillRule::NonZero || !overlaps_itself(shape, stretch, MAX_STEPS) {
        return (Cow::Borrowed(shape), true);
    }
    match united(shape, stretch) {
        Some((path, verified)) => (Cow::Owned(path), verified),
        None => (Cow::Borrowed(shape), false),
    }
}

/// The outline of `shape` filled by the nonzero rule, and whether it was verified. Uniting drops
/// contours thinner than a fixed width, so a small shape (type of a small size in a scaled text
/// object) is united enlarged, and one drawn `stretch` times as large at that size or larger.
fn united(shape: &BezPath, stretch: f64) -> Option<(BezPath, bool)> {
    let b = shape.bounding_box();
    let scale = (UNITED_SIZE / b.width().max(b.height())).max(stretch).max(1.0);
    if !scale.is_finite() {
        return None;
    }
    let large = PathData::from_bezpath(&(Affine::scale(scale) * shape));
    let rule = FillRule::NonZero;
    let checked = craft_pathops::try_boolean_checked(&large, rule, &PathData::default(), rule, BoolOp::Union, DEFAULT_PRECISION).ok();
    let verified = checked.is_some();
    let mut out = checked.or_else(|| craft_pathops::try_normalize(&large, rule).ok())?.to_bezpath();
    out.apply_affine(Affine::scale(1.0 / scale));
    (!out.elements().is_empty()).then_some((out, verified))
}

/// One contour of a shape.
pub(super) struct Contour {
    path: BezPath,
    /// Signed: the sign tells the direction the contour runs in.
    area: f64,
    bounds: Rect,
    /// The corners of the straight edges that follow it, each apart from the one before.
    pub(super) points: Vec<Point>,
}

impl Contour {
    /// `contour` closed by a straight line, as a fill closes it, and followed as closely as its size
    /// asks for when it is drawn `stretch` times as large. Each edge takes [`EDGE_STEPS`] off `left`;
    /// `None` when too few are left.
    pub(super) fn new(mut contour: SubPath, stretch: f64, left: &Cell<usize>) -> Option<Contour> {
        contour.closed = true;
        let path = PathData::new(vec![contour]).to_bezpath();
        let bounds = path.bounding_box();
        let size = bounds.width().max(bounds.height());
        let tol = (EDGE_TOL * size).min(MAX_EDGE_TOL / stretch.max(1.0)).max(MIN_EDGE_TOL * size);
        let mut points: Vec<Point> = Vec::new();
        // A contour without a size covers nothing.
        if size > 0.0 && size.is_finite() {
            // One element at a time: a shape of many large curves stops before all of its edges are held.
            for el in path.elements() {
                let before = points.len();
                match (*el, points.last().copied()) {
                    (PathEl::MoveTo(p) | PathEl::LineTo(p), _) => points.push(p),
                    (PathEl::QuadTo(..) | PathEl::CurveTo(..), Some(from)) => kurbo::flatten([PathEl::MoveTo(from), *el], tol, |line| {
                        if let PathEl::LineTo(p) = line {
                            points.push(p);
                        }
                    }),
                    _ => {}
                }
                if !take(left, EDGE_STEPS * (points.len() - before)) {
                    return None;
                }
            }
            // A curve can end a rounding error away from the point it closes at. That grows with how
            // far from the origin the contour lies.
            let far = bounds.x0.abs().max(bounds.x1.abs()).max(bounds.y0.abs()).max(bounds.y1.abs());
            let rounding = (ROUNDING * tol).max(8.0 * f64::EPSILON * far);
            let same = |a: Point, b: Point| a.distance(b) <= rounding;
            points.dedup_by(|b, a| same(*a, *b));
            if points.len() > 1 && points.first().zip(points.last()).is_some_and(|(a, b)| same(*a, *b)) {
                points.pop();
            }
        }
        Some(Contour { area: path.area(), bounds, points, path })
    }

    /// May this contour and `other` cover a place twice? Those that run against each other, as a
    /// counter does in its letter, take away from what they cover.
    fn adds_to(&self, other: &Contour) -> bool {
        self.area * other.area > 0.0 && self.bounds.intersect(other.bounds).area() > 0.0
    }

    /// Does the start of `other` lie inside this contour?
    fn holds(&self, other: &Contour) -> bool {
        other.points.first().is_some_and(|p| self.path.winding(*p) != 0)
    }
}

/// A straight edge of a contour.
struct Edge {
    /// The place of its contour in the shape.
    contour: usize,
    /// Its own place in the contour.
    at: usize,
    line: (Point, Point),
}

/// Does `shape` cover a place twice: does a contour meet itself, or one that runs in the same
/// direction, or lie inside such a one? A contour meets itself where it crosses, and where it comes
/// back to one of its points, as a loop that begins and ends at an anchor does. The shape is drawn
/// `stretch` times as large as here. Past `max_steps` steps of the search it is taken to overlap.
pub(super) fn overlaps_itself(shape: &BezPath, stretch: f64, max_steps: usize) -> bool {
    let left = Cell::new(max_steps);
    let contours = PathData::from_bezpath(shape).subpaths.into_iter().map(|c| Contour::new(c, stretch, &left));
    let Some(contours) = contours.collect::<Option<Vec<Contour>>>() else { return true };
    let edges: Vec<Edge> = contours
        .iter()
        .enumerate()
        .flat_map(|(contour, c)| {
            // The last edge closes the contour.
            let ends = c.points.iter().skip(1).chain(c.points.first());
            c.points.iter().zip(ends).enumerate().map(move |(at, (&a, &b))| Edge { contour, at, line: (a, b) })
        })
        .collect();
    let edge_boxes: Vec<Rect> = edges.iter().map(|e| Rect::from_points(e.line.0, e.line.1)).collect();
    let edges_meet = |i: usize, j: usize| {
        let (Some(a), Some(b)) = (edges.get(i), edges.get(j)) else { return false };
        let (Some(of_a), Some(of_b)) = (contours.get(a.contour), contours.get(b.contour)) else { return false };
        let may_overlap = if a.contour == b.contour {
            // Neighbors share a point.
            let apart = a.at.abs_diff(b.at);
            apart > 1 && apart + 1 != of_a.points.len()
        } else {
            of_a.adds_to(of_b)
        };
        may_overlap && lines_meet(a.line, b.line)
    };
    if any_pair(&edge_boxes, &left, edges_meet) {
        return true;
    }
    // No edges meet: of two contours, one holds the start of the other only when it holds all of it.
    let boxes: Vec<Rect> = contours.iter().map(|c| c.bounds).collect();
    any_pair(&boxes, &left, |i, j| {
        let (Some(a), Some(b)) = (contours.get(i), contours.get(j)) else { return false };
        a.adds_to(b) && (!take(&left, a.path.elements().len() + b.path.elements().len()) || a.holds(b) || b.holds(a))
    })
}

/// Do two lines whose boxes overlap meet? Lines on top of each other do.
fn lines_meet(one: (Point, Point), other: (Point, Point)) -> bool {
    // On which side of the line through `a` and `b` the point `p` lies.
    let side = |(a, b): (Point, Point), p: Point| (b - a).cross(p - a);
    let parted = |line: (Point, Point), (p, q): (Point, Point)| side(line, p) * side(line, q) <= 0.0;
    parted(one, other) && parted(other, one)
}

/// Take `steps` off `left`. False when fewer are left.
fn take(left: &Cell<usize>, steps: usize) -> bool {
    let rest = left.get().checked_sub(steps);
    left.set(rest.unwrap_or(0));
    rest.is_some()
}

/// Is `meets` true of two of `boxes` that overlap or touch? The boxes are sorted into the cells of
/// a grid and compared with those in the same cells. Each cell a box is put in and each comparison
/// takes a step off `left`; true when none is left.
fn any_pair(boxes: &[Rect], left: &Cell<usize>, meets: impl Fn(usize, usize) -> bool) -> bool {
    let Some(all) = boxes.iter().copied().reduce(|a, b| a.union(b)) else { return false };
    let side = ((boxes.len() as f64).sqrt().ceil() as usize).clamp(1, MAX_CELLS);
    let mut cells: Vec<Vec<usize>> = vec![Vec::new(); side * side];
    // A grid without a width or height has all in its first column or row.
    let cell = |v: f64, from: f64, size: f64| (((v - from) / size * side as f64) as usize).min(side - 1);
    for (i, b) in boxes.iter().enumerate() {
        let columns = cell(b.x0, all.x0, all.width())..=cell(b.x1, all.x0, all.width());
        for row in cell(b.y0, all.y0, all.height())..=cell(b.y1, all.y0, all.height()) {
            for column in columns.clone() {
                let Some(near) = cells.get_mut(row * side + column) else { continue };
                if !take(left, 1 + near.len()) {
                    return true;
                }
                let touches = |o: &Rect| o.x0 <= b.x1 && b.x0 <= o.x1 && o.y0 <= b.y1 && b.y0 <= o.y1;
                if near.iter().any(|&j| boxes.get(j).is_some_and(touches) && meets(j, i)) {
                    return true;
                }
                near.push(i);
            }
        }
    }
    false
}
