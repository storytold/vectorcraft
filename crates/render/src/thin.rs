//! Art thinner than a pixel of a supersampled frame.
//!
//! A supersampled export draws a frame a few times larger with hard edges, where a pixel is painted
//! when a shape covers at least half of it, and averages its pixels. A shape thinner than a pixel of
//! that frame can lie across two of them and cover less than half of each. [`fill`] fills such a shape
//! with smooth edges, so it is as dark as its area, also beside many others.
//!
//! Smooth edges let the background through where shapes meet. Thin strips that lie side by side
//! ([`side_by_side`]) are drawn at least one pixel wide with hard edges instead ([`shown`]). The outline
//! that cuts the pixels of an effect reaches half a pixel past the art ([`covering`]).
//!
//! A shape is measured as a whole. A thin part of a shape that is thicker elsewhere, or the thin end
//! of a taper, can still fall between pixels. Shapes thinner than 1/64 of a pixel can also be left out.
//! A path that folds over itself many times is not taken apart: all of it has smooth edges when one of
//! its subpaths is thin for its length, and hard edges otherwise.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use craft_geom::kurbo::{CubicBez, Line, ParamCurveArea, ParamCurveNearest, PathSeg, QuadBez};
use craft_geom::{Affine, BezPath, FillRule, ParamCurve, PathData, PathEl, Point, Rect, Shape, Vec2};
use vectorcraft_doc::hit::BoxIndex;
use vectorcraft_doc::{AppearanceItem, Node, NodeKind};
use vello_cpu::RenderContext;

use crate::AntiAlias;
use crate::paint::fill_rule;

/// The least thickness a long shape is drawn with, in pixels: enough over one that a shape lying evenly
/// across two pixels covers more than half of both.
pub(crate) const LEAST: f64 = 1.05;

/// The least width and height a shape is drawn with when it is short as well: a dot in the corner
/// between four pixels covers more than half of each.
const LEAST_DOT: f64 = 1.6;

/// A shape at least this many pixels long covers the pixels it crosses from side to side, wherever its
/// ends lie.
const LONG: f64 = 2.0;

/// A shape thinner than this many pixels stays as it is: smooth edges do not show it.
const UNSEEN: f64 = 1.0 / 64.0;

/// How far a flattened curve can be from the curve, in pixels.
const TOLERANCE: f64 = 0.02;

/// How far the lines that a shape with smooth edges is drawn with can be from its curves, in pixels, however
/// small the shape is.
const FINE: f64 = 0.005;

/// How far the drawing library's own lines can be from a curve, in pixels.
const COARSE: f64 = 0.25;

/// How far the lines of a shape can be from its curves, as a part of its area for each pixel of its edges.
/// Lines on the inner side of every curve leave out less than this part of the area. They can leave out more of a
/// shape so small that this is less than [`FINE`], and of a path that needs more than [`MAX_LINES`].
const LOSS: f64 = 0.04;

/// The number of lines that the curves of a path are made into before their lines are made longer. A path of
/// many curves gets [`CURVE_LINES`] for each when that is more.
const MAX_LINES: usize = 1 << 17;

/// The lines that a curve always gets when it needs them. A quarter of a small dot needs fewer.
const CURVE_LINES: u32 = 8;

/// The most that a curve can bend ([`bend`]), in pixels, for the drawing library to make it into lines: a
/// thousand of them. The number of lines that [`craft_geom::flatten`] makes of a longer one is limited.
const MAX_BEND: f64 = COARSE * 1024.0 * 1024.0;

/// The most subpaths of a path whose holes are looked for. In a path with more of them that run both
/// ways, those that run against the largest one stay as they are.
const MAX_NESTED: usize = 1024;

/// The furthest apart the boxes of the two sides of a thin closed line are, in pixels: its width and the
/// miters of its corners.
const BESIDE: f64 = 16.0;

/// The most edges, and pairs of edges, compared to find subpaths whose edges meet. Past it, they are taken
/// to meet.
const MAX_EDGE_WORK: usize = 1 << 22;

/// The parts of a curve whose boxes are compared to find where edges meet.
const CURVE_PARTS: u32 = 8;

/// The most pairs of edges that cross, for each edge of a path, with which its fill is resolved into outlines
/// that do not cross. Each crossing takes time. Type and most drawn shapes have far fewer. An outline that a live
/// effect folds over itself can have a hundred for each edge.
const MAX_CROSSINGS: usize = 1;

/// The most edge comparisons and nearest-point checks per edge of a path. The search for nearby edges takes at most as
/// many steps.
const MAX_COMPARED: usize = 1024;

/// The most times that two curves are divided, counted together, to see whether they cross.
const MAX_DIVISIONS: u32 = 32;

/// The number of equal parameter intervals between samples on the shorter edge.
const SIDE_PARTS: u32 = 32;

/// The precision of the nearest point's position along the longer edge, as a fraction of its parameter range.
const NEAREST_PARAM_ACCURACY: f64 = 1e-9;

/// The two parts of a curve that is divided. A crossing at the end of a part looks like a touch, so the parts overlap:
/// each point between the ends of the curve is between the ends of one of them.
const PARTS: [Range<f64>; 2] = [0.0..0.501, 0.499..1.0];

/// The most anchors of a shape that can be a [`Strip`].
const MAX_STRIP_ANCHORS: usize = 16;

/// The least part of the rectangle round a [`Strip`] that it fills.
const STRIP_FILLS: f64 = 0.9;

/// The widest gap between two strips that meet, in pixels.
const STRIP_GAP: f64 = 0.05;

/// What a path outlines.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Outline {
    /// A fill with this rule.
    Fill(FillRule),
    /// A stroke, filled with the nonzero rule. With `half`, only one side of it shows.
    Stroke { half: bool },
}

/// The parts of a path that are filled apart, each with its rule: the shapes that hard edges show as they
/// are, and the thinner ones, which smooth edges show.
struct Parts<'p> {
    hard: Option<(Cow<'p, BezPath>, FillRule)>,
    smooth: Option<(Cow<'p, BezPath>, FillRule)>,
}

/// Which shapes of a path are thinner than a pixel.
#[derive(Debug, PartialEq)]
enum Split {
    None,
    /// All of them, or some of a stroke, which is not taken apart.
    All,
    /// Some or all of a fill that is not taken apart. Its subpaths can overlap and leave parts thinner than they
    /// are.
    Overlaps,
    /// The path in pixels without its thin shapes, and those alone, both filled with the nonzero rule.
    Some(BezPath, BezPath),
}

/// The parts of `path`, drawn under the transform `view`.
fn parts(view: Affine, path: Cow<'_, BezPath>, outline: Outline) -> Parts<'_> {
    let rule = outline.rule();
    let fine = {
        let pixels = view * &*path;
        let shapes = Shapes::new(&pixels, outline);
        match shapes.split() {
            Split::None => return Parts { hard: Some((path, rule)), smooth: None },
            Split::Some(hard, smooth) => {
                let back = view.inverse();
                let fine = Shapes::new(&smooth, Outline::Fill(FillRule::NonZero)).finely();
                let (hard, smooth) = (back * hard, back * fine.unwrap_or(smooth));
                if hard.is_finite() && smooth.is_finite() {
                    let owned = |path| Some((Cow::Owned(path), FillRule::NonZero));
                    return Parts { hard: owned(hard), smooth: owned(smooth) };
                }
                in_lines(&pixels, &[])
            }
            Split::All => shapes.finely(),
            Split::Overlaps => in_lines(&pixels, &[]),
        }
    };
    Parts { hard: None, smooth: Some((placed(view, fine, path), rule)) }
}

/// `fine`, in the pixels of `view`, in the space of `path`, or `path` when there is none.
fn placed<'p>(view: Affine, fine: Option<BezPath>, path: Cow<'p, BezPath>) -> Cow<'p, BezPath> {
    match fine.map(|fine| view.inverse() * fine) {
        Some(fine) if fine.is_finite() => Cow::Owned(fine),
        _ => path,
    }
}

/// Fill `path` in the space that `ctx` draws in, with its paint: `draw` fills a path with the rule that is
/// set. With `view`, the transform of a frame with hard edges that shows thin shapes, `draw` runs once for
/// the shapes that are a pixel thick and once, with smooth edges, for the thinner ones.
pub(crate) fn fill(
    ctx: &mut RenderContext,
    view: Option<Affine>,
    path: Cow<'_, BezPath>,
    outline: Outline,
    mut draw: impl FnMut(&mut RenderContext, &BezPath),
) {
    let parts = match view {
        Some(view) => parts(view, path, outline),
        None => Parts { hard: Some((path, outline.rule())), smooth: None },
    };
    if let Some((path, rule)) = parts.hard {
        ctx.set_fill_rule(fill_rule(rule));
        draw(ctx, &path);
    }
    if let Some((path, rule)) = parts.smooth {
        ctx.set_fill_rule(fill_rule(rule));
        with_smooth_edges(ctx, true, |ctx| draw(ctx, &path));
    }
}

/// Run `draw` on a frame with hard edges, with smooth edges when `smooth`.
pub(crate) fn with_smooth_edges(ctx: &mut RenderContext, smooth: bool, draw: impl FnOnce(&mut RenderContext)) {
    if smooth {
        ctx.set_aliasing_threshold(None);
    }
    draw(ctx);
    if smooth {
        ctx.set_aliasing_threshold(AntiAlias::None.threshold());
    }
}

/// `path` to clip to with smooth edges, filled by the rule it has: when it has a shape thinner than a pixel
/// under the transform `view`.
pub(crate) fn smooth_clip(view: Affine, path: &BezPath, outline: Outline) -> Option<Cow<'_, BezPath>> {
    let pixels = view * path;
    let shapes = Shapes::new(&pixels, outline);
    let fine = match shapes.split() {
        Split::None => return None,
        Split::All => shapes.finely(),
        Split::Overlaps | Split::Some(..) => in_lines(&pixels, &[]),
    };
    Some(placed(view, fine, Cow::Borrowed(path)))
}

/// Check whether the path has any shapes drawn with smooth edges under the transform `view`.
pub(crate) fn has_smooth_shapes(view: Affine, path: &BezPath, outline: Outline) -> bool {
    Shapes::new(&(view * path), outline).split() != Split::None
}

/// `path` with its curves as lines within [`FINE`] of them in the pixels of `view`, to cut a line that is
/// thin itself along its edge. Curves are otherwise drawn as lines up to [`COARSE`] from them.
pub(crate) fn finely(view: Affine, path: Cow<'_, BezPath>) -> Cow<'_, BezPath> {
    let fine = in_lines(&(view * &*path), &[]);
    placed(view, fine, path)
}

/// The point that each element of `path` starts at.
fn starts(path: &BezPath) -> impl Iterator<Item = Point> {
    path.elements().iter().scan((Point::ZERO, Point::ZERO), |(start, at), el| {
        let from = *at;
        if let PathEl::MoveTo(p) = *el {
            *start = p;
        }
        *at = el.end_point().unwrap_or(*start);
        Some(from)
    })
}

/// How far the line between the ends of `el`, which starts at `from`, can be from it, zero for a line. Divided
/// into `n` parts of the same length in its parameter, a curve is within `1 / (n * n)` of this from their lines.
fn bend(from: Point, el: PathEl) -> f64 {
    let turn = |a: Point, b: Point, c: Point| ((a - b) + (c - b)).hypot();
    match el {
        PathEl::QuadTo(a, p) => turn(from, a, p) / 4.0,
        PathEl::CurveTo(a, b, p) => 0.75 * turn(from, a, b).max(turn(a, b, p)),
        _ => 0.0,
    }
}

/// `path`, in pixels, with its curves as lines. `tolerances` has how far those of each element can be from
/// it, and [`FINE`] applies to elements without one. A curve that can be [`COARSE`] away stays a curve, which
/// the drawing library makes into its own lines, up to [`MAX_BEND`]. `None` when all curves stay. When the others
/// need more than [`MAX_LINES`], those that need more than [`CURVE_LINES`] get fewer: all of the lines made here
/// are twice the limit at most. Curves that can then be [`COARSE`] away are left to the drawing library too.
fn in_lines(path: &BezPath, tolerances: &[f64]) -> Option<BezPath> {
    const MOST: f64 = craft_geom::MAX_FLATTEN_PER_CURVE;
    let edges = || {
        let tolerances = tolerances.iter().copied().chain(std::iter::repeat(FINE));
        path.elements().iter().zip(starts(path)).zip(tolerances).map(|((el, from), tolerance)| {
            let bend = bend(from, *el);
            // No curve gets more lines than the most for one.
            (*el, from, bend, tolerance.max(bend / (MOST * MOST)))
        })
    };
    let into_lines = |bend: f64, tolerance: f64| (bend > 0.0 && tolerance < COARSE) || bend > MAX_BEND;
    let (mut curves, mut lines) = (0_usize, 0.0_f64);
    for (_, _, bend, tolerance) in edges().filter(|(_, _, bend, tolerance)| into_lines(*bend, *tolerance)) {
        curves += 1;
        lines += (bend / tolerance).sqrt().ceil().min(MOST);
    }
    // The number of lines changes with the root of the tolerance.
    let wider = (lines / curves.saturating_mul(CURVE_LINES as usize).max(MAX_LINES) as f64).powi(2);
    let mut fine = BezPath::new();
    let mut divided = false;
    for (el, from, bend, tolerance) in edges() {
        let few = tolerance.max(bend / f64::from(CURVE_LINES * CURVE_LINES));
        let tolerance = if wider > 1.0 { few.min(tolerance * wider) } else { tolerance };
        if into_lines(bend, tolerance) || bend.is_nan() {
            divided = true;
            // A curve gets the same lines in either of its two forms.
            let el = match el {
                PathEl::QuadTo(a, p) => {
                    let cubic = QuadBez::new(from, a, p).raise();
                    PathEl::CurveTo(cubic.p1, cubic.p2, cubic.p3)
                }
                el => el,
            };
            craft_geom::flatten([PathEl::MoveTo(from), el], tolerance, |line| {
                if matches!(line, PathEl::LineTo(_)) {
                    fine.push(line);
                }
            });
        } else {
            fine.push(el);
        }
    }
    divided.then_some(fine)
}

/// A path in pixels with its subpaths and the shapes that they outline.
struct Shapes<'p> {
    path: &'p BezPath,
    outline: Outline,
    rings: Vec<Ring>,
    shapes: Vec<Vec<usize>>,
}

impl<'p> Shapes<'p> {
    fn new(path: &'p BezPath, outline: Outline) -> Self {
        let rings = rings(path);
        let shapes = shapes(path, &rings, outline);
        Self { path, outline, rings, shapes }
    }

    /// Whether each of the shapes is thin.
    fn thin(&self) -> impl Iterator<Item = bool> {
        self.shapes.iter().map(|shape| flat_thin(self.path, &self.rings, shape, self.outline).is_some())
    }

    /// The path taken apart into its thin and its other shapes.
    fn split(&self) -> Split {
        let count = self.thin().filter(|thin| *thin).count();
        let rule = match self.outline {
            Outline::Stroke { .. } => return if count > 0 { Split::All } else { Split::None },
            Outline::Fill(rule) => rule,
        };
        if count > 0 && count == self.shapes.len() {
            return if self.may_leave_thinner(rule) { Split::Overlaps } else { Split::All };
        }
        if !may_have_thin(self.path, &self.rings, &self.shapes, rule) {
            return Split::None;
        }
        let Some(clean) = cleaned(self.path, &self.rings, rule) else {
            return if count > 0 { Split::Overlaps } else { Split::None };
        };
        let clean = Shapes::new(&clean, Outline::Fill(FillRule::NonZero));
        let thin: Vec<bool> = clean.thin().collect();
        if !thin.contains(&true) {
            return Split::None;
        }
        // Rings of no shape are holes whose shape was not looked for.
        if !thin.contains(&false) || clean.shapes.iter().map(Vec::len).sum::<usize>() < clean.rings.len() {
            return Split::Overlaps;
        }
        let (mut hard, mut smooth) = (BezPath::new(), BezPath::new());
        for (shape, thin) in clean.shapes.iter().zip(thin) {
            let part = if thin { &mut smooth } else { &mut hard };
            for &i in shape {
                part.extend(clean.path.elements()[clean.rings[i].elements.clone()].iter().copied());
            }
        }
        Split::Some(hard, smooth)
    }

    /// Could the shapes overlap each other or themselves and, filled by `rule`, leave parts thinner than they are?
    /// Yes as well when there are too many subpaths to find out.
    fn may_leave_thinner(&self, rule: FillRule) -> bool {
        // The even-odd rule leaves out what one subpath goes round twice, which its area counts twice.
        if rule == FillRule::EvenOdd && self.rings.iter().any(|ring| may_go_round_twice(self.path, ring)) {
            return true;
        }
        let same_way = || self.rings.iter().all(|r| r.area >= 0.0) || self.rings.iter().all(|r| r.area <= 0.0);
        if self.shapes.len() < 2 || rule == FillRule::NonZero && same_way() {
            return false;
        }
        self.rings.len() > MAX_NESTED || may_leave_strip(self.path, &self.rings, rule, MAX_EDGE_WORK)
    }

    /// The path with its curves as lines ([`in_lines`]) that are close to them for how much area each shape has
    /// inside its edges: a line half a pixel from the edge of a dot leaves out most of it, and little of a
    /// wide band.
    fn finely(&self) -> Option<BezPath> {
        in_lines(self.path, &self.tolerances())
    }

    /// How far the lines that each element of the path is drawn with can be from it, in pixels.
    fn tolerances(&self) -> Vec<f64> {
        let times = if matches!(self.outline, Outline::Stroke { half: true }) { 2.0 } else { 1.0 };
        let within = |(area, length): (f64, f64)| {
            let wide = area / length;
            if wide > 0.0 { (LOSS * wide / times).clamp(FINE, COARSE) } else { FINE }
        };
        let mut out = vec![FINE; self.path.elements().len()];
        // A ring of no shape is measured alone.
        for ring in &self.rings {
            out[ring.elements.clone()].fill(within((ring.area.abs(), ring.length)));
        }
        for shape in &self.shapes {
            let tolerance = within(whole(shape.iter().map(|&i| (self.rings[i].area, self.rings[i].length)), self.outline));
            for &i in shape {
                out[self.rings[i].elements.clone()].fill(tolerance);
            }
        }
        // Curves with the same ends can be the edge that two shapes share. They get the same lines, so no gap
        // opens between the shapes.
        if out.iter().any(|tolerance| *tolerance != FINE) {
            let curves = || {
                let ends = self.path.elements().iter().zip(starts(self.path)).map(|(el, from)| match *el {
                    PathEl::QuadTo(_, to) | PathEl::CurveTo(_, _, to) => {
                        let [a, b] = [from, to].map(|p| (p.x.to_bits(), p.y.to_bits()));
                        Some((a.min(b), a.max(b)))
                    }
                    _ => None,
                });
                ends.enumerate().filter_map(|(i, ends)| Some((i, ends?)))
            };
            let mut closest = HashMap::new();
            for (i, ends) in curves() {
                let tolerance = closest.entry(ends).or_insert(COARSE);
                *tolerance = out[i].min(*tolerance);
            }
            for (i, ends) in curves() {
                out[i] = closest.get(&ends).copied().unwrap_or(out[i]);
            }
        }
        out
    }
}

/// A thin straight strip, in pixels.
struct Strip {
    points: Vec<Point>,
    /// The direction of its longest edge.
    along: Vec2,
    /// Its box in the axes along it and across it.
    bounds: Rect,
}

/// The box of `points` in the axes `along`, of length one, and across it.
fn bounds_along(points: &[Point], along: Vec2) -> Rect {
    let turned = |p: &Point| Point::new(along.dot(p.to_vec2()), along.cross(p.to_vec2()));
    let first = points.first().map_or(Point::ZERO, turned);
    points.iter().map(turned).fold(Rect::from_points(first, first), |r, p| r.union_pt(p))
}

impl Strip {
    /// The strip that `path`, in pixels, outlines.
    fn of(path: &BezPath) -> Option<Self> {
        let rings = rings(path);
        let [ring] = rings.as_slice() else { return None };
        flat_thin(path, &rings, &[0], Outline::Fill(FillRule::NonZero))?;
        let closed = closed(path, ring);
        let longest = closed.segments().filter_map(|s| if let PathSeg::Line(l) = s { Some(l.p1 - l.p0) } else { None });
        let longest = longest.max_by(|a, b| a.hypot2().total_cmp(&b.hypot2())).filter(|l| l.hypot2() > 0.0)?;
        let along = longest.normalize();
        let mut points = Vec::new();
        for el in path.elements() {
            match *el {
                PathEl::MoveTo(p) | PathEl::LineTo(p) => points.push(p),
                PathEl::QuadTo(a, p) => points.extend([a, p]),
                PathEl::CurveTo(a, b, p) => points.extend([a, b, p]),
                PathEl::ClosePath => {}
            }
        }
        let bounds = bounds_along(&points, along);
        (ring.area.abs() >= STRIP_FILLS * bounds.area()).then_some(Self { points, along, bounds })
    }

    /// Does `other` lie beside this strip, along at least half of it, with no gap between them? One that
    /// lies on more than half of the other does not lie beside it.
    fn meets(&self, other: &Self) -> bool {
        let (a, b) = (self.bounds, bounds_along(&other.points, self.along));
        let across = a.y1.min(b.y1) - a.y0.max(b.y0);
        let along = a.x1.min(b.x1) - a.x0.max(b.x0);
        // Two strips that cross do not lie side by side.
        b.height() < 2.0 * LEAST_DOT && (-STRIP_GAP..=a.height().min(b.height()) / 2.0).contains(&across) && along >= a.width() / 2.0
    }
}

/// Check whether the path at `index` is a thin filled strip that meets either neighbor in drawing order.
/// Measure in pixels under `view` and use `paints` to check which paths contribute to the frame.
pub(crate) fn side_by_side(view: Affine, nodes: &[Arc<Node>], index: usize, paints: impl Fn(&Node) -> bool) -> bool {
    let strip = |n: &Arc<Node>| {
        let NodeKind::Path { path, guide: false, .. } = &n.kind else { return None };
        let small = path.subpaths.len() == 1 && path.subpaths[0].anchors.len() <= MAX_STRIP_ANCHORS;
        let filled = || {
            n.appearance.items.iter().any(|item| {
                matches!(item, AppearanceItem::Fill(fill) if fill.visible && fill.opacity > 0.0 && vectorcraft_doc::coverage::draws_color(&fill.paint))
            })
        };
        if small && n.extras().mask.is_none() && paints(n) && filled() && !crate::fx::has_fx(n) && !crate::fx::has_object_fx(n) {
            Strip::of(&(view * path.to_bezpath()))
        } else {
            None
        }
    };
    let Some(current) = nodes.get(index).and_then(strip) else { return false };
    let meets = |i| nodes.get(i).and_then(strip).is_some_and(|other| current.meets(&other));
    index.checked_sub(1).is_some_and(meets) || meets(index + 1)
}

/// `path` with its shapes that are thinner than a pixel under the transform `view` drawn at least a pixel
/// thick (twice that for a stroke of which half shows), and the rule that fills it.
pub(crate) fn shown(view: Affine, path: Cow<'_, BezPath>, outline: Outline) -> (Cow<'_, BezPath>, FillRule) {
    shown_by(view, path, outline, None)
}

/// Move the edges of thin shapes in `path` out by half a pixel under `view`, and return the path and its fill rule.
pub(crate) fn covering(view: Affine, path: Cow<'_, BezPath>, outline: Outline) -> (Cow<'_, BezPath>, FillRule) {
    shown_by(view, path, outline, Some(0.5))
}

/// Widen thin shapes by the given distance in pixels, or to their minimum thickness when it is absent.
fn shown_by(view: Affine, path: Cow<'_, BezPath>, outline: Outline, reach: Option<f64>) -> (Cow<'_, BezPath>, FillRule) {
    match widened_by(&(view * &*path), outline, reach).map(|wide| view.inverse() * wide) {
        Some(wide) if wide.is_finite() => (Cow::Owned(wide), FillRule::NonZero),
        _ => (path, outline.rule()),
    }
}

impl Outline {
    /// The rule that fills the path.
    pub(crate) fn rule(self) -> FillRule {
        match self {
            Outline::Fill(rule) => rule,
            Outline::Stroke { .. } => FillRule::NonZero,
        }
    }
}

/// One subpath: its elements, its signed area, the length of its control polygon (closed) and the box of its edges.
struct Ring {
    elements: Range<usize>,
    area: f64,
    length: f64,
    bounds: Rect,
}

/// The signed area under the line from `a` to `b`, and its length.
fn line(a: Point, b: Point) -> (f64, f64) {
    (a.to_vec2().cross(b.to_vec2()) / 2.0, a.distance(b))
}

/// The subpaths of `path`.
fn rings(path: &BezPath) -> Vec<Ring> {
    let mut out: Vec<Ring> = Vec::new();
    let (mut start, mut at) = (Point::ZERO, Point::ZERO);
    for (i, el) in path.elements().iter().enumerate() {
        if let PathEl::MoveTo(p) = *el {
            if let Some(ring) = out.last_mut() {
                ring.add(line(at, start));
            }
            out.push(Ring { elements: i..i, area: 0.0, length: 0.0, bounds: Rect::from_points(p, p) });
            (start, at) = (p, p);
        }
        let Some(ring) = out.last_mut() else { continue };
        ring.elements.end = i + 1;
        let (measure, curve, to) = match *el {
            PathEl::MoveTo(p) => ((0.0, 0.0), None, p),
            PathEl::LineTo(p) => (line(at, p), None, p),
            PathEl::QuadTo(a, p) => {
                let curve = QuadBez::new(at, a, p);
                ((curve.signed_area(), at.distance(a) + a.distance(p)), Some(PathSeg::Quad(curve)), p)
            }
            PathEl::CurveTo(a, b, p) => {
                let curve = CubicBez::new(at, a, b, p);
                ((curve.signed_area(), at.distance(a) + a.distance(b) + b.distance(p)), Some(PathSeg::Cubic(curve)), p)
            }
            PathEl::ClosePath => (line(at, start), None, start),
        };
        ring.add(measure);
        ring.bounds = curve.map_or(ring.bounds.union_pt(to), |curve| ring.bounds.union(curve.bounding_box()));
        at = to;
    }
    if let Some(ring) = out.last_mut() {
        ring.add(line(at, start));
    }
    out
}

impl Ring {
    fn add(&mut self, (area, length): (f64, f64)) {
        self.area += area;
        self.length += length;
    }

    /// Does the box of this ring hold that of `other`? The two can touch, and the sides of a curve's box are rounded.
    fn holds(&self, other: &Ring) -> bool {
        let bounds = self.bounds.inflate(TOLERANCE, TOLERANCE);
        bounds.union(other.bounds) == bounds
    }

    /// How far each side of this ring's box is from the matching side of `other`'s box.
    fn apart(&self, other: &Ring) -> [f64; 4] {
        let (a, b) = (self.bounds, other.bounds);
        [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].map(f64::abs)
    }

    /// Does each side of this ring's box lie within [`BESIDE`] of the matching side of `other`'s box?
    fn beside(&self, other: &Ring) -> bool {
        self.apart(other).iter().all(|d| *d <= BESIDE)
    }

    /// How far this ring and `other` are from being the two sides of a hairline: the thickness between them
    /// and the largest distance between their boxes. `None` when they cannot be the sides of a thin closed
    /// line: they run the same way, lie further apart, or do not enclose a line that runs as `way`, an area,
    /// does.
    fn gap(&self, other: &Ring, way: f64) -> Option<f64> {
        let area = self.area + other.area;
        (self.area * other.area < 0.0 && area * way > 0.0 && self.beside(other))
            .then(|| thickness(area.abs(), self.length + other.length) + self.apart(other).into_iter().fold(0.0, f64::max))
    }
}

/// Boxes that hold the edges of `ring`, a subpath of `path`: one for a line and [`CURVE_PARTS`] for a curve.
fn edges(path: &BezPath, ring: &Ring) -> Vec<Rect> {
    let part = 1.0 / f64::from(CURVE_PARTS);
    let mut out = Vec::new();
    for segment in closed(path, ring).segments() {
        let parts = if matches!(segment, PathSeg::Line(_)) { 1 } else { CURVE_PARTS };
        for i in 0..parts {
            let from = f64::from(i) * part;
            let piece = if parts == 1 { segment } else { segment.subsegment(from..from + part) };
            out.push(piece.bounding_box().inflate(TOLERANCE, TOLERANCE));
        }
    }
    out
}

/// `ring`, a subpath of `path`, as a closed path.
fn closed(path: &BezPath, ring: &Ring) -> BezPath {
    path.elements()[ring.elements.clone()].iter().copied().chain([PathEl::ClosePath]).collect()
}

/// Could an edge of `a` meet one of `b` within `area`? The boxes of the edges are compared, so the answer
/// can be yes for edges that only pass close by. It is also yes once `left`, the comparisons still
/// allowed, runs out.
fn may_meet(a: &[Rect], b: &[Rect], area: Rect, left: &mut usize) -> bool {
    let within = |edges: &[Rect]| edges.iter().copied().filter(|e| e.overlaps(area)).collect::<Vec<Rect>>();
    let (near_a, near_b) = (within(a), within(b));
    let work = near_a.len().saturating_mul(near_b.len()).saturating_add(a.len()).saturating_add(b.len());
    let Some(rest) = left.checked_sub(work) else { return true };
    *left = rest;
    near_a.iter().any(|a| near_b.iter().any(|b| a.overlaps(*b)))
}

/// Could two of the `rings` of `path`, filled by `rule`, cancel each other in part and leave a strip apart
/// from the rest? Their edges meet at the ends of such a strip, however far apart their boxes are. Yes as
/// well when finding out takes more than `left` edges and comparisons.
fn may_leave_strip(path: &BezPath, rings: &[Ring], rule: FillRule, mut left: usize) -> bool {
    let mut flat: Vec<Option<Vec<Rect>>> = vec![None; rings.len()];
    let too_many = path.elements().len().saturating_mul(CURVE_PARTS as usize) > left;
    for (i, ring) in rings.iter().enumerate() {
        for (j, other) in rings[..i].iter().enumerate() {
            let area = ring.bounds.intersect(other.bounds);
            if area.area() <= 0.0 || (rule == FillRule::NonZero && ring.area * other.area >= 0.0) {
                continue;
            }
            if too_many {
                return true;
            }
            let a = flat[i].take().unwrap_or_else(|| edges(path, ring));
            let b = flat[j].get_or_insert_with(|| edges(path, other));
            if may_meet(&a, b, area, &mut left) {
                return true;
            }
            flat[i] = Some(a);
        }
    }
    false
}

/// Could `ring`, a subpath of `path`, go round some place twice? A closed curve that does turns by two full turns or
/// more, left and right added up, and the lines between its control points turn by no less. The answer can be yes
/// for one that only winds to and fro.
fn may_go_round_twice(path: &BezPath, ring: &Ring) -> bool {
    let mut points = Vec::new();
    for el in &path.elements()[ring.elements.clone()] {
        match *el {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => points.push(p),
            PathEl::QuadTo(a, p) => points.extend([a, p]),
            PathEl::CurveTo(a, b, p) => points.extend([a, b, p]),
            PathEl::ClosePath => {}
        }
    }
    let steps = points.iter().zip(points.iter().cycle().skip(1)).map(|(a, b)| *b - *a);
    let steps: Vec<Vec2> = steps.filter(|step| *step != Vec2::ZERO).collect();
    let corners = steps.iter().zip(steps.iter().cycle().skip(1));
    let turned: f64 = corners.map(|(a, b)| a.cross(*b).atan2(a.dot(*b)).abs()).sum();
    turned.is_nan() || turned > 2.0 * std::f64::consts::TAU - 1e-6
}

/// The shapes that `rings`, the subpaths of `path`, outline: the ring round each, then its holes. A ring
/// of a fill is a hole of the smallest ring round it, unless that is a hole itself or, with the nonzero
/// rule, runs the same way.
fn shapes(path: &BezPath, rings: &[Ring], outline: Outline) -> Vec<Vec<usize>> {
    if matches!(outline, Outline::Stroke { .. }) {
        return lines(rings);
    }
    let nonzero = outline.rule() == FillRule::NonZero;
    let one_way = rings.iter().all(|r| r.area >= 0.0) || rings.iter().all(|r| r.area <= 0.0);
    if nonzero && one_way || rings.len() < 2 {
        return (0..rings.len()).map(|i| vec![i]).collect();
    }
    let mut by_size: Vec<usize> = (0..rings.len()).collect();
    by_size.sort_by(|a, b| rings[*b].area.abs().total_cmp(&rings[*a].area.abs()));
    if rings.len() > MAX_NESTED {
        let first = rings[by_size[0]].area;
        return by_size.into_iter().filter(|i| !nonzero || rings[*i].area * first > 0.0).map(|i| vec![i]).collect();
    }
    let closed: Vec<BezPath> = rings.iter().map(|ring| closed(path, ring)).collect();
    // The shape whose hole each ring is, by the ring round that shape.
    let mut hole_of: Vec<Option<usize>> = vec![None; rings.len()];
    for (k, &i) in by_size.iter().enumerate() {
        // Rings can share a corner, so the point looked for is one between two.
        let Some(point) = closed[i].segments().next().map(|s| s.eval(0.5)) else { continue };
        let around = by_size[..k].iter().rev().copied().find(|&o| rings[o].holds(&rings[i]) && closed[o].winding(point) != 0);
        hole_of[i] = around.filter(|&o| hole_of[o].is_none() && (!nonzero || rings[o].area * rings[i].area < 0.0));
    }
    let mut out: Vec<Vec<usize>> = (0..rings.len()).map(|i| vec![i]).collect();
    for (i, around) in hole_of.iter().enumerate() {
        if let Some(o) = *around {
            out[o].push(i);
            out[i].clear();
        }
    }
    out.retain(|shape| !shape.is_empty());
    out
}

/// The lines that the `rings` of a stroke outline. The two sides of a closed line follow each other, run
/// opposite ways and lie close together when it is thin. Any other line has one ring, which runs the same way
/// as the outer side of a closed one. The rings are paired so that the fewest are left over that run against
/// the largest one, then so that the pairs lie closest together. Such a ring left over is a side of a thick
/// line.
fn lines(rings: &[Ring]) -> Vec<Vec<usize>> {
    let largest = rings.iter().map(|r| r.area).max_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap_or(0.0);
    // For the rings from each one on: how many are left over, the gaps in the pairs, and whether the first
    // is paired with the next.
    let mut best = vec![(0_usize, 0.0_f64, false); rings.len() + 2];
    for (i, ring) in rings.iter().enumerate().rev() {
        let (left, gaps, _) = best[i + 1];
        let alone = (left + usize::from(ring.area * largest <= 0.0), gaps, false);
        let (left, gaps, _) = best[i + 2];
        let pair = rings.get(i + 1).and_then(|next| ring.gap(next, largest)).map(|gap| (left, gaps + gap, true));
        best[i] = pair.filter(|pair| (pair.0, pair.1) <= (alone.0, alone.1)).unwrap_or(alone);
    }
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(ring) = rings.get(i) {
        if best[i].2 {
            out.push(vec![i, i + 1]);
            i += 2;
            continue;
        }
        if ring.area * largest > 0.0 {
            out.push(vec![i]);
        }
        i += 1;
    }
    out
}

/// The area and the edges' length of a shape of `outline` from the signed areas and the lengths of its
/// rings: for a fill, the ring round it and then its holes.
fn whole(rings: impl Iterator<Item = (f64, f64)>, outline: Outline) -> (f64, f64) {
    let mut sum = (0.0, 0.0);
    for (k, (area, length)) in rings.enumerate() {
        sum.1 += length;
        sum.0 += match outline {
            Outline::Fill(_) if k == 0 => area.abs(),
            Outline::Fill(_) => -area.abs(),
            Outline::Stroke { .. } => area,
        };
    }
    (if matches!(outline, Outline::Stroke { .. }) { f64::abs(sum.0) } else { sum.0 }, sum.1)
}

/// The shorter side of the rectangle with this area and perimeter, or the side of the square with this
/// area when no rectangle has so short a perimeter. A longer perimeter never gives a longer side.
fn thickness(area: f64, perimeter: f64) -> f64 {
    let half = perimeter / 2.0;
    let square = half * half - 4.0 * area;
    if square > 0.0 { 2.0 * area / (half + square.sqrt()) } else { area.max(0.0).sqrt() }
}

/// How far out to move the edges of a shape with this area and perimeter, in pixels. `None` when it is
/// thick enough, or too thin to show with smooth edges.
fn missing(area: f64, perimeter: f64, times: f64) -> Option<f64> {
    let thick = thickness(area, perimeter);
    let long = (perimeter / 2.0 - thick).max(thick) + (LEAST - thick).max(0.0) >= LONG;
    let least = times * if long { LEAST } else { LEAST_DOT };
    (thick >= UNSEEN && thick < least).then_some((least - thick) / 2.0)
}

/// The signed area and the perimeter of the closed polygon `ring`.
pub(crate) fn measured(ring: &[Point]) -> (f64, f64) {
    ring.iter().zip(ring.iter().cycle().skip(1)).map(|(a, b)| line(*a, *b)).fold((0.0, 0.0), |(area, length), (a, l)| (area + a, length + l))
}

/// The subpaths of `path` as polygons within `tolerance` of it, without points that repeat.
pub(crate) fn polygons(path: impl IntoIterator<Item = PathEl>, tolerance: f64) -> Vec<Vec<Point>> {
    let mut rings: Vec<Vec<Point>> = Vec::new();
    craft_geom::flatten(path, tolerance, |el| match el {
        PathEl::MoveTo(p) => rings.push(vec![p]),
        PathEl::LineTo(p) => {
            if let Some(r) = rings.last_mut()
                && r.last().is_none_or(|q| (*q - p).hypot() > 1e-9)
            {
                r.push(p);
            }
        }
        _ => {}
    });
    for r in &mut rings {
        if r.len() > 1 && r.first().zip(r.last()).is_some_and(|(a, b)| (*a - *b).hypot() <= 1e-9) {
            r.pop();
        }
    }
    rings
}

/// Add the closed polygon `r` to `out` with its edges moved by `grow` along their normals (mitred, the
/// mitre capped at twice `grow`). With `side` 1 a ring of positive area grows and one of negative area
/// shrinks; -1 does the opposite. A ring of fewer than three points adds nothing.
pub(crate) fn push_grown(out: &mut BezPath, r: &[Point], side: f64, grow: f64) {
    let n = r.len();
    if n < 3 {
        return;
    }
    // (d.y, -d.x) points out of a ring with a positive shoelace sum (clockwise on a y-down screen).
    let normal = |a: Point, b: Point| {
        let d = b - a;
        let l = d.hypot();
        if l > 1e-12 { Vec2::new(d.y, -d.x) * (side / l) } else { Vec2::ZERO }
    };
    for i in 0..n {
        let (prev, p, next) = (r[(i + n - 1) % n], r[i], r[(i + 1) % n]);
        let (a, b) = (normal(prev, p), normal(p, next));
        let sum = a + b;
        let k = 1.0 + a.dot(b);
        let mut d = if k > 1e-6 { sum * (grow / k) } else { a * grow };
        if d.hypot() > 2.0 * grow {
            d = d * (2.0 * grow / d.hypot());
        }
        let q = p + d;
        if i == 0 {
            out.move_to(q);
        } else {
            out.line_to(q);
        }
    }
    out.close_path();
}

/// [`widened_by`] as far as each shape needs.
#[cfg(test)]
fn widened(path: &BezPath, outline: Outline) -> Option<BezPath> {
    widened_by(path, outline, None)
}

/// `path`, in pixels, with the edges of each thin shape moved out to its minimum thickness or by
/// `reach` when given. The holes shrink or close. The result is filled with the nonzero
/// rule. `None` when the path has no such shape, or when its shapes cannot be told apart.
fn widened_by(path: &BezPath, outline: Outline, reach: Option<f64>) -> Option<BezPath> {
    let rings = rings(path);
    let shapes = shapes(path, &rings, outline);
    let Outline::Fill(rule) = outline else { return widen(path, &rings, &shapes, outline, reach) };
    if !may_have_thin(path, &rings, &shapes, rule) {
        return None;
    }
    let clean = cleaned(path, &rings, rule)?;
    let rings = self::rings(&clean);
    let outline = Outline::Fill(FillRule::NonZero);
    widen(&clean, &rings, &self::shapes(&clean, &rings, outline), outline, reach)
}

/// What `path`, whose subpaths are `rings`, fills by `rule`, as outlines that do not cross. `None` when its
/// edges cross too often, or when the outlines cannot be told apart.
fn cleaned(path: &BezPath, rings: &[Ring], rule: FillRule) -> Option<BezPath> {
    if !crosses_seldom(path, rings) {
        return None;
    }
    craft_pathops::try_normalize(&PathData::from_bezpath(path), rule).ok().map(|clean| clean.to_bezpath())
}

/// Do at most [`MAX_CROSSINGS`] pairs of edges for each edge of `rings`, the subpaths of `path`, cross? Also no
/// when finding out takes more than [`MAX_COMPARED`] comparisons or steps for each.
fn crosses_seldom(path: &BezPath, rings: &[Ring]) -> bool {
    let mut edges = Vec::new();
    for ring in rings {
        edges.extend(closed(path, ring).segments());
    }
    crossings_within(&edges, edges.len().saturating_mul(MAX_CROSSINGS), edges.len().saturating_mul(MAX_COMPARED))
}

/// Do at most `most` pairs of `edges` [`cross`]? Also no when finding out takes more than `comparisons`, or more than
/// [`MAX_COMPARED`] steps for each edge to find those near it.
fn crossings_within(edges: &[PathSeg], mut most: usize, mut comparisons: usize) -> bool {
    let boxes = || edges.iter().enumerate().filter_map(|(i, &edge)| crossing_hull(edge).map(|bounds| (bounds, i)));
    let Some(near) = BoxIndex::new(boxes().collect()) else { return true };
    let mut steps = edges.len().saturating_mul(MAX_COMPARED);
    boxes().all(|(bounds, i)| {
        near.visit_within(bounds, &mut steps, &mut |&other| {
            // Each pair is compared once.
            if other <= i {
                return true;
            }
            let crosses = cross(edges[i], edges[other], &mut comparisons);
            let left = crosses.and_then(|crosses| most.checked_sub(usize::from(crosses)));
            most = left.unwrap_or(0);
            left.is_some()
        })
    })
}

/// Do `a` and `b` pass through each other, or lie on each other along a part of their length? Edges that only
/// touch, as at a corner of a path, do not. Sampling can miss a shallow or short pass through. `None` when
/// `comparisons` runs out.
fn cross(a: PathSeg, b: PathSeg, comparisons: &mut usize) -> Option<bool> {
    // Resolve close parts with one check of the original edges. If it finds only a touch, keep looking for a crossing.
    let mut pair = Some((a, b));
    find_crossing(a, b, MAX_DIVISIONS, comparisons, &mut |comparisons| match pair.take() {
        Some((a, b)) => passes_through(a, b, comparisons),
        None => Some(false),
    })
}

/// What one comparison finds.
enum Found {
    Nothing,
    Crossing,
    /// The chords cross, but the edges may only touch.
    Close,
    /// The edge with the larger bow and the edge it is compared with.
    Divide(PathSeg, PathSeg),
}

/// Looks for a crossing, dividing the edges at most `divisions` times along each branch of the search.
fn find_crossing(
    a: PathSeg,
    b: PathSeg,
    divisions: u32,
    comparisons: &mut usize,
    check_close: &mut impl FnMut(&mut usize) -> Option<bool>,
) -> Option<bool> {
    *comparisons = comparisons.checked_sub(1)?;
    match compare_edges(a, b, divisions == 0) {
        Found::Nothing => Some(false),
        Found::Crossing => Some(true),
        Found::Close => check_close(comparisons),
        Found::Divide(curve, other) => {
            for part in PARTS {
                if find_crossing(curve.subsegment(part), other, divisions - 1, comparisons, check_close)? {
                    return Some(true);
                }
            }
            Some(false)
        }
    }
}

/// Compares the outlines and their chords to find a crossing or choose a curve to divide.
fn compare_edges(a: PathSeg, b: PathSeg, last: bool) -> Found {
    let (Some(bounds_a), Some(bounds_b)) = (crossing_hull(a), crossing_hull(b)) else { return Found::Nothing };
    if !bounds_a.overlaps(bounds_b) {
        return Found::Nothing;
    }
    if a == b || a == b.reverse() {
        return Found::Crossing;
    }

    let (bow_a, bow_b) = (bow(a), bow(b));
    let (line_a, line_b) = (Line::new(a.start(), a.end()), Line::new(b.start(), b.end()));
    let bows = bow_a + bow_b;
    if !bows.is_finite() {
        return Found::Nothing;
    }
    let (ends_a, ends_b) = (sides(line_b, line_a), sides(line_a, line_b));
    let apart = |[p, q]: [f64; 2], off: f64, l: Line| p.abs().min(q.abs()) > off * (l.p1 - l.p0).hypot();
    let opposite = |[p, q]: [f64; 2]| p * q < 0.0;
    // Each curve stays within its bow of its line. So two curves cross when the ends of each lie on both sides
    // of the other, and do not when both ends of one lie on one side.
    if opposite(ends_a) && opposite(ends_b) && apart(ends_a, bow_b, line_b) && apart(ends_b, bow_a, line_a) {
        return Found::Crossing;
    }
    if last || bows <= FINE {
        let found = if bows > 0.0 { Found::Close } else { Found::Crossing };
        return if lines_cross(line_a, line_b) { found } else { Found::Nothing };
    }
    if (!opposite(ends_a) && apart(ends_a, bows, line_b)) || (!opposite(ends_b) && apart(ends_b, bows, line_a)) {
        return Found::Nothing;
    }
    if bow_a > bow_b { Found::Divide(a, b) } else { Found::Divide(b, a) }
}

/// Samples the edge with the smaller box extent. Samples more than [`FINE`] to both sides of the other edge show a
/// crossing. If the samples along the other edge show neither side, the edges count as overlapping. Samples whose nearest
/// point is within [`FINE`] of an end of the other edge do not count, so an edge that ends on another one only touches it.
fn passes_through(a: PathSeg, b: PathSeg, comparisons: &mut usize) -> Option<bool> {
    let extent = |edge: PathSeg| hull(edge).width() + hull(edge).height();
    let (long, short) = if extent(a) < extent(b) { (b, a) } else { (a, b) };
    let (mut beside, mut left, mut right) = (false, false, false);
    for i in 0..=SIDE_PARTS {
        *comparisons = comparisons.checked_sub(1)?;
        let point = short.eval(f64::from(i) / f64::from(SIDE_PARTS));
        let near = long.nearest(point, NEAREST_PARAM_ACCURACY);
        let foot = long.eval(near.t);
        if foot.distance(long.start()).min(foot.distance(long.end())) <= FINE || !near.distance_sq.is_finite() {
            continue;
        }
        beside = true;
        if near.distance_sq > FINE * FINE {
            let along = long.eval((near.t + 1e-3).min(1.0)) - long.eval((near.t - 1e-3).max(0.0));
            let side = along.cross(point - foot);
            left |= side > 0.0;
            right |= side < 0.0;
            if left && right {
                return Some(true);
            }
        }
    }
    Some(beside && !left && !right)
}

/// The box of an edge with finite control points and a nonzero extent.
fn crossing_hull(edge: PathSeg) -> Option<Rect> {
    if !edge.is_finite() {
        return None;
    }
    let bounds = hull(edge);
    let extent = bounds.width() + bounds.height();
    (extent.is_finite() && extent > 0.0).then_some(bounds)
}

/// [`cross`] for lines.
fn lines_cross(a: Line, b: Line) -> bool {
    let (ends_a, ends_b) = (sides(b, a), sides(a, b));
    if ends_a == [0.0; 2] {
        let shared = a.bounding_box().intersect(b.bounding_box());
        return shared.width() > 0.0 || shared.height() > 0.0;
    }
    ends_a[0] * ends_a[1] < 0.0 && ends_b[0] * ends_b[1] < 0.0
}

/// How far the ends of `of` lie from the line through `line`, times its length: positive on one side of it and
/// negative on the other.
fn sides(line: Line, of: Line) -> [f64; 2] {
    [of.p0, of.p1].map(|p| (line.p1 - line.p0).cross(p - line.p0))
}

/// How far `edge` is from the line between its ends, at most.
fn bow(edge: PathSeg) -> f64 {
    let bend = |a: Point, b: Point, c: Point| ((a - b) + (c - b)).hypot();
    match edge {
        PathSeg::Line(_) => 0.0,
        PathSeg::Quad(q) => 0.25 * bend(q.p0, q.p1, q.p2),
        PathSeg::Cubic(c) => 0.75 * bend(c.p0, c.p1, c.p2).max(bend(c.p1, c.p2, c.p3)),
    }
}

/// A box that holds `edge`.
fn hull(edge: PathSeg) -> Rect {
    let ends = Rect::from_points(edge.start(), edge.end());
    match edge {
        PathSeg::Line(_) => ends,
        PathSeg::Quad(q) => ends.union_pt(q.p1),
        PathSeg::Cubic(c) => ends.union_pt(c.p1).union_pt(c.p2),
    }
}

/// Could `path`, filled by `rule`, have a thin shape once its fill is resolved? `rings` and `shapes` are
/// those it has before.
fn may_have_thin(path: &BezPath, rings: &[Ring], shapes: &[Vec<usize>], rule: FillRule) -> bool {
    // Small signed area can also come from lobes that cancel each other.
    let candidate = shapes.iter().any(|shape| {
        let (area, length) = whole(shape.iter().map(|&i| (rings[i].area, rings[i].length)), Outline::Fill(rule));
        let bounds = rings[shape[0]].bounds;
        bounds.width() > 0.0 && bounds.height() > 0.0 && thickness(area, length) < LEAST_DOT
    });
    // Two thick rings can overlap and leave thin strips after their fill is resolved.
    candidate || rings.len() <= MAX_NESTED && may_leave_strip(path, rings, rule, MAX_EDGE_WORK)
}

/// The polygons forming one flattened ring.
type Polygons = Vec<Vec<Point>>;

/// The flattened rings of a shape and the distance to widen them.
type FlatShape = (Vec<Polygons>, f64);

/// Add the signed areas and edge lengths of the polygons in a flattened ring.
fn sum(ring: &[Vec<Point>]) -> (f64, f64) {
    ring.iter().map(|p| measured(p)).fold((0.0, 0.0), |(area, length), (a, l)| (area + a, length + l))
}

/// The rings of `shape`, one of the shapes of `path`, flattened, and how far out to move its edges
/// ([`missing`]). `None` when it is thick enough or has no area.
fn flat_thin(path: &BezPath, rings: &[Ring], shape: &[usize], outline: Outline) -> Option<FlatShape> {
    let times = if matches!(outline, Outline::Stroke { half: true }) { 2.0 } else { 1.0 };
    // The control polygon is no shorter than the outline, so a shape that is thick by it is thick.
    let (area, length) = whole(shape.iter().map(|&i| (rings[i].area, rings[i].length)), outline);
    if !(area > 0.0 && thickness(area, length) < times * LEAST_DOT) {
        return None;
    }
    let flat = |i: usize| polygons(path.elements()[rings[i].elements.clone()].iter().copied(), TOLERANCE);
    let flat: Vec<_> = shape.iter().map(|&i| flat(i)).collect();
    let (area, length) = whole(flat.iter().map(|ring| sum(ring)), outline);
    missing(area, length, times).map(|grow| (flat, grow))
}

/// [`widened_by`] for a path with these `rings` and `shapes`.
fn widen(path: &BezPath, rings: &[Ring], shapes: &[Vec<usize>], outline: Outline, reach: Option<f64>) -> Option<BezPath> {
    let mut grown: Vec<Option<BezPath>> = Vec::new();
    for shape in shapes {
        let Some((flat, grow)) = flat_thin(path, rings, shape, outline) else { continue };
        let grow = reach.unwrap_or(grow);
        grown.resize(rings.len(), None);
        // The ring round the shape and its holes run opposite ways, so all their edges move to the same side.
        let run: f64 = match outline {
            Outline::Fill(_) => sum(&flat[0]).0,
            Outline::Stroke { .. } => flat.iter().map(|ring| sum(ring).0).sum(),
        };
        let side = if run < 0.0 { -1.0 } else { 1.0 };
        for (&i, ring) in shape.iter().zip(&flat) {
            let size = rings[i].bounds.size();
            let mut out = BezPath::new();
            if sum(ring).0 * run < 0.0 && size.width.max(size.height) <= 2.0 * grow {
                // A hole this small is closed: its edges would pass each other and open it again.
                grown[i] = Some(out);
                continue;
            }
            for p in ring {
                push_grown(&mut out, p, side, grow);
            }
            grown[i] = Some(out);
        }
    }
    if grown.is_empty() {
        return None;
    }
    let mut out = BezPath::new();
    for (ring, grown) in rings.iter().zip(grown) {
        match grown {
            Some(grown) => out.extend(grown),
            None => out.extend(path.elements()[ring.elements.clone()].iter().copied()),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: [FillRule; 2] = [FillRule::NonZero, FillRule::EvenOdd];
    const FILL: Outline = Outline::Fill(FillRule::NonZero);

    fn filled(path: &BezPath, x: f64, y: f64) -> bool {
        path.winding(Point::new(x, y)) != 0
    }

    /// `path`, in pixels, taken apart into its thin and its other shapes.
    fn split(path: &BezPath, outline: Outline) -> Split {
        Shapes::new(path, outline).split()
    }

    /// The rectangle, its corners in the opposite order when `reversed`.
    fn rect(r: Rect, reversed: bool) -> BezPath {
        let path = r.to_path(0.1);
        if reversed { path.reverse_subpaths() } else { path }
    }

    #[test]
    fn a_thin_shape_becomes_a_pixel_thick_whichever_way_it_runs_and_a_thick_one_stays() {
        for reversed in [false, true] {
            let sliver = rect(Rect::new(10.0, 5.0, 60.0, 5.4), reversed);
            for rule in RULES {
                let b = widened(&sliver, Outline::Fill(rule)).expect("a sliver is widened").bounding_box();
                assert!(b.height() > 1.0 && b.height() < 1.2, "{rule:?}: {b:?}");
                assert!((b.center().y - 5.2).abs() < 1e-3, "{rule:?}: it stays in its place: {b:?}");
            }
            assert_eq!(widened(&rect(Rect::new(10.0, 5.0, 60.0, 8.0), reversed), FILL), None);
        }
    }

    /// Check that the covering outline reaches both rows that a thin strip crosses.
    #[test]
    fn a_covering_outline_reaches_half_a_pixel_past_a_thin_shape() {
        // It crosses rows 0 and 1 and ends 0.62 pixels short of the center of row 2.
        let strip = rect(Rect::new(0.0, 0.88, 50.0, 1.88), false);
        let (cover, rule) = covering(Affine::IDENTITY, Cow::Borrowed(&strip), FILL);
        assert_eq!(rule, FillRule::NonZero);
        for y in [0.5, 1.5] {
            assert_ne!(cover.winding(Point::new(20.5, y)), 0, "the row at {y}");
        }
        assert_eq!(cover.winding(Point::new(20.5, 2.5)), 0, "a row that it does not touch");
    }

    #[test]
    fn a_shape_is_measured_in_the_pixels_it_is_drawn_on() {
        let strip = rect(Rect::new(0.0, 0.0, 50.0, 2.0), false);
        let flat = Affine::scale_non_uniform(4.0, 0.25);
        let (wide, rule) = shown(flat, Cow::Borrowed(&strip), Outline::Fill(FillRule::EvenOdd));
        let b = (flat * &*wide).bounding_box();
        assert!(b.height() > 1.0 && b.height() < 1.2, "half a pixel tall in the view: {b:?}");
        assert_eq!(rule, FillRule::NonZero);
        let (same, rule) = shown(Affine::IDENTITY, Cow::Borrowed(&strip), Outline::Fill(FillRule::EvenOdd));
        assert!(matches!(same, Cow::Borrowed(_)));
        assert_eq!(rule, FillRule::EvenOdd);
        let (half, _) = shown(Affine::scale(0.75), Cow::Borrowed(&strip), Outline::Stroke { half: true });
        let b = (Affine::scale(0.75) * &*half).bounding_box();
        assert!(b.height() > 2.0, "a pixel is left when half of it is cut off: {b:?}");
    }

    /// The thin shapes of a fill are taken apart from the thick ones, with their holes. A stroke and a fill
    /// of thin shapes alone stay whole.
    #[test]
    fn thin_shapes_are_split_from_thick_ones() {
        let thick = rect(Rect::new(0.0, 0.0, 50.0, 50.0), false);
        let sliver = rect(Rect::new(0.0, 60.0, 50.0, 60.4), false);
        assert_eq!(split(&thick, FILL), Split::None);
        assert_eq!(split(&BezPath::new(), FILL), Split::None);
        assert_eq!(split(&sliver, FILL), Split::All);
        for rule in RULES {
            let mut path = thick.clone();
            path.extend(rect(Rect::new(10.0, 10.0, 40.0, 40.0), true));
            path.extend(sliver.iter());
            let Split::Some(hard, smooth) = split(&path, Outline::Fill(rule)) else { panic!("{rule:?}: the fill is taken apart") };
            assert!(filled(&hard, 5.0, 5.0) && !filled(&hard, 25.0, 25.0) && !filled(&hard, 25.0, 60.2), "{rule:?}");
            assert!(filled(&smooth, 25.0, 60.2) && !filled(&smooth, 5.0, 5.0), "{rule:?}");
        }
        let mut lines = rect(Rect::new(0.0, 0.0, 50.0, 6.0), false);
        lines.extend(sliver.iter());
        assert_eq!(split(&lines, Outline::Stroke { half: false }), Split::All);
    }

    /// A star whose edges each cross all others but two: 5 crossings for 5 `points`, 14 for 7 and 4,949 for 101.
    fn star(points: u32, edge: impl Fn(Point) -> PathEl) -> BezPath {
        let corner = |i: u32| {
            let turn = std::f64::consts::TAU * f64::from(i * (points / 2) % points) / f64::from(points);
            Point::new(100.0 + 40.0 * turn.cos(), 25.0 + 40.0 * turn.sin())
        };
        let first = PathEl::MoveTo(corner(0));
        std::iter::once(first).chain((1..points).map(|i| edge(corner(i)))).chain([PathEl::ClosePath]).collect()
    }

    /// A path whose edges cross many times is not taken apart, and its thin parts are not widened.
    #[test]
    fn a_path_that_folds_over_itself_often_stays_whole() {
        let with_star = |points: u32| {
            let mut path = rect(Rect::new(0.0, 0.0, 50.0, 50.0), false);
            path.extend(rect(Rect::new(0.0, 60.0, 50.0, 60.4), false));
            path.extend(star(points, PathEl::LineTo));
            path
        };
        let crossed = with_star(5);
        assert!(matches!(split(&crossed, FILL), Split::Some(..)) && widened(&crossed, FILL).is_some(), "5 crossings");
        let folded = with_star(101);
        assert!(split(&folded, FILL) == Split::Overlaps && widened(&folded, FILL).is_none(), "4,949 crossings");
    }

    /// Thin slanted strips that lie apart are taken out of a path and widened, however many of their boxes
    /// overlap.
    #[test]
    fn slanted_strips_that_lie_apart_do_not_count_as_crossing() {
        let mut path = rect(Rect::new(0.0, 0.0, 50.0, 50.0), false);
        for x in (0..60).map(f64::from) {
            path.extend(BezPath::from_vec(vec![
                PathEl::MoveTo(Point::new(x, 60.0)),
                PathEl::LineTo(Point::new(x + 0.3, 60.0)),
                PathEl::LineTo(Point::new(x + 80.3, 140.0)),
                PathEl::LineTo(Point::new(x + 80.0, 140.0)),
                PathEl::ClosePath,
            ]));
        }
        assert!(matches!(split(&path, FILL), Split::Some(..)) && widened(&path, FILL).is_some());
    }

    /// The edges of `paths`.
    fn edges_of(paths: impl IntoIterator<Item = BezPath>) -> Vec<PathSeg> {
        paths.into_iter().flat_map(|path| path.segments().collect::<Vec<_>>()).collect()
    }

    /// Crossings are counted up to a limit, with no more comparisons than allowed.
    #[test]
    fn crossings_are_counted_within_a_limit() {
        let rows = [0.0, 2.0, 4.0].map(|y| PathSeg::Line(Line::new((0.0, y), (100.0, y))));
        let columns = [10.0, 20.0, 30.0].map(|x| PathSeg::Line(Line::new((x, -1.0), (x, 99.0))));
        let grid = [rows, columns].concat();
        assert!(crossings_within(&grid, 9, 9), "three rows cross three columns");
        assert!(!crossings_within(&grid, 8, 9) && !crossings_within(&grid, 9, 8), "one crossing or one comparison too few");
        assert!(crossings_within(&rows, 0, 0) && crossings_within(&columns, 0, 0), "lines side by side are not compared");
    }

    #[test]
    fn nearest_point_checks_use_the_crossing_budget() {
        let line = PathSeg::Line(Line::new((0.0, 0.0), (10.0, 0.0)));
        let curve = PathSeg::Quad(QuadBez::new((2.0, 0.0), (5.0, 0.004), (8.0, 0.0)));
        assert!(!crossings_within(&[line, curve], 1, 1), "the chord comparison leaves no room for sampling");
        assert!(crossings_within(&[line, curve], 1, 100), "the shallow curve lies along the line");
        assert!(!crossings_within(&[line, curve], 0, 100), "the overlap counts once");
    }

    #[test]
    fn edges_without_finite_length_do_not_affect_crossing_counts() {
        let line = PathSeg::Line(Line::new((0.0, 0.0), (10.0, 0.0)));
        let point = (5.0, 0.0);
        for edge in [
            PathSeg::Line(Line::new(point, point)),
            PathSeg::Quad(QuadBez::new(point, point, point)),
            PathSeg::Cubic(CubicBez::new(point, point, point, point)),
            PathSeg::Quad(QuadBez::new((0.0, 0.0), (5.0, f64::NAN), (10.0, 0.0))),
            PathSeg::Cubic(CubicBez::new((0.0, 0.0), (3.0, f64::INFINITY), (7.0, 0.0), (10.0, 0.0))),
        ] {
            assert_eq!(cross(edge, edge, &mut 1), Some(false), "{edge:?}");
            assert!(crossings_within(&[line, edge, edge], 0, 0), "{edge:?} leaves the crossing budget alone");
        }
    }

    /// Of many level strips in one corner of a path and many upright ones in another, only the edges that meet are
    /// compared: two at each corner of a strip.
    #[test]
    fn edges_that_lie_apart_are_not_compared() {
        let strips = (0..100).map(f64::from).flat_map(|i| {
            let (level, upright) = (Rect::new(0.0, 2.0 * i, 200.0, 2.0 * i + 1.0), Rect::new(300.0 + 2.0 * i, 300.0, 301.0 + 2.0 * i, 500.0));
            [rect(level, false), rect(upright, false)]
        });
        let edges = edges_of(strips);
        assert_eq!(edges.len(), 800);
        assert!(crossings_within(&edges, 0, 800) && !crossings_within(&edges, 0, 799));
    }

    /// The edges near each other are found among many long strips that lie close above each other, each moved
    /// sideways: a little, or by more than the height of all of them.
    #[test]
    fn long_strips_above_each_other_are_searched_within_the_limit() {
        let layouts: [fn(u32) -> [f64; 3]; 2] =
            [|i| [f64::from(i * 37 % 100), 0.05 * f64::from(i), 500.0], |i| [2.0 * f64::from(i), 0.05 * f64::from(i * 3163 % 8192), 16000.0]];
        for (layout, place) in layouts.into_iter().enumerate() {
            let strips = (0..8192).map(|i| {
                let [x, y, length] = place(i);
                rect(Rect::new(x, y, x + length, y + 0.02), false)
            });
            let edges = edges_of(strips);
            assert!(crossings_within(&edges, 0, edges.len()), "layout {layout}: one comparison for each corner");
        }
    }

    /// A circle of four curves that starts at the angle `turn`.
    fn circle(center: Point, radius: f64, turn: f64) -> BezPath {
        let spoke = |i: u32| radius * Vec2::from_angle(turn + std::f64::consts::FRAC_PI_2 * f64::from(i % 4));
        let along = |spoke: Vec2| 0.5523 * Vec2::new(-spoke.y, spoke.x);
        let curve = |i: u32| {
            let (from, to) = (spoke(i), spoke(i + 1));
            PathEl::CurveTo(center + from + along(from), center + to - along(to), center + to)
        };
        std::iter::once(PathEl::MoveTo(center + spoke(0))).chain((0..4).map(curve)).chain([PathEl::ClosePath]).collect()
    }

    /// Two circles side by side cross at two places. In equal ones, each curve lies on its twin and touches the ones
    /// beside it.
    #[test]
    fn each_pair_of_curves_that_cross_counts_once() {
        for (circles, apart, crossings) in [(2, 0.0, 4), (3, 0.5, 6), (12, 0.5, 132)] {
            let edges = edges_of((0..circles).map(|i| circle(Point::new(apart * f64::from(i), 0.0), 40.0, 0.0)));
            let counted = |most: usize| crossings_within(&edges, most, 1 << 20);
            assert!(counted(crossings) && !counted(crossings - 1), "{circles} circles of {} curves, {apart} apart", edges.len());
        }
    }

    #[test]
    fn exact_overlap_counts_after_subdivision_even_for_shallow_parts() {
        let curve = PathSeg::Quad(QuadBez::new((0.0, 0.0), (50.0, 0.0), (100.0, 0.02)));
        let part = curve.subsegment(PARTS[0].clone());
        assert!(bow(curve) + bow(part) > FINE && 2.0 * bow(part) < FINE);
        assert!(matches!(compare_edges(part, part.reverse(), false), Found::Crossing));
        assert_eq!(cross(curve, part, &mut 2), Some(true), "the equal subsegment needs no sampling");
    }

    #[test]
    fn a_curve_crosses_near_the_end_of_a_long_line() {
        let line = PathSeg::Line(Line::new((0.0, 0.0), (10_000.0, 0.0)));
        let curve = PathSeg::Quad(QuadBez::new((0.005, -10.0), (0.006, 0.0), (0.005, 10.0)));
        for (a, b) in [(curve, line), (line, curve)] {
            assert_eq!(cross(a, b, &mut 1), Some(true));
        }
        // The line goes 0.0085 pixels past the first curve. It starts on the second one.
        for (control, crosses) in [(0.013, true), (-0.004, false)] {
            let curve = PathSeg::Quad(QuadBez::new((0.004, -10.0), (control, 0.0), (0.004, 10.0)));
            for (a, b) in [(curve, line), (line, curve)] {
                assert_eq!(cross(a, b, &mut 100), Some(crosses), "{control}");
            }
        }
    }

    #[test]
    fn samples_count_overlaps_along_long_cubics() {
        let curve = PathSeg::Cubic(CubicBez::new((0.0, 0.0), (0.0, 250.0), (1000.0, 750.0), (1000.0, 1000.0)));
        assert_eq!(passes_through(curve, curve.subsegment(0.3..0.6), &mut 1000), Some(true));

        let flat = PathSeg::Cubic(CubicBez::new((0.0, 0.0), (0.0, 0.0), (0.0, 0.0), (1000.0, 0.0)));
        let shallow = PathSeg::Cubic(CubicBez::new((400.0, 0.004), (500.0, 0.003), (700.0, 0.004), (800.0, 0.004)));
        assert_eq!(passes_through(flat, shallow, &mut 1000), Some(true));
    }

    #[test]
    fn a_close_candidate_does_not_hide_a_later_crossing() {
        let a = PathSeg::Cubic(CubicBez::new((0.0, 0.0), (5.0, 0.0), (15.0, 4.0), (23.0, 3.0)));
        let b = PathSeg::Cubic(CubicBez::new((0.0, 0.0), (6.0, 0.0), (20.0, 6.0), (21.7, 3.07)));
        assert_eq!(passes_through(a, b, &mut 1000), Some(false));
        let mut close_checks = 0;
        let found = find_crossing(a, b, MAX_DIVISIONS, &mut 1000, &mut |_| {
            close_checks += 1;
            Some(false)
        });
        assert_eq!(found, Some(true));
        assert!(close_checks > 0);
        for (a, b) in [(a, b), (b, a), (a.reverse(), b), (a, b.reverse())] {
            assert_eq!(cross(a, b, &mut 1000), Some(true));
        }
    }

    /// Curves that leave one point in the same direction lie close together there. They cross only where they pass through
    /// each other. One that is a part of the other lies on it.
    #[test]
    fn curves_that_share_an_end_cross_where_they_pass_through_each_other() {
        let quad = |end: (f64, f64)| PathSeg::Quad(QuadBez::new((0.0, 0.0), (5.0, 0.0), end));
        let cubic = |[b, c, d]: [(f64, f64); 3]| PathSeg::Cubic(CubicBez::new((0.0, 0.0), b, c, d));
        let arc = cubic([(0.0, 22.0), (18.0, 40.0), (40.0, 40.0)]);
        let cases = [
            ("one bends twice as much", quad((10.0, 10.0)), quad((10.0, 20.0)), false),
            ("one bends a little more", quad((10.0, 10.0)), quad((10.0, 11.0)), false),
            ("they meet again", cubic([(4.0, 0.0), (10.0, 10.0), (20.0, 10.0)]), cubic([(6.0, 0.0), (14.0, 2.0), (18.0, 14.0)]), true),
            ("a flat figure eight", cubic([(3.0, 0.1), (6.0, -0.1), (9.0, 0.0)]), cubic([(3.0, -0.1), (6.0, 0.1), (9.0, 0.0)]), true),
            ("a shallow pass", cubic([(9.0, 0.075), (18.0, 0.0), (27.0, 0.06)]), cubic([(9.0, 0.075), (18.0, 0.03), (27.0, 0.045)]), true),
            ("one is the first half of the other", arc, arc.subsegment(0.0..0.5), true),
        ];
        for (name, a, b, expected) in cases {
            for (a, b) in [(a, b), (b, a), (a.reverse(), b), (a, b.reverse())] {
                assert_eq!(cross(a, b, &mut 1000), Some(expected), "{name}");
            }
        }
        // Two hairs with sharp ends that cross each other once.
        let hair = |place: fn(f64, f64) -> Point| {
            BezPath::from_vec(vec![
                PathEl::MoveTo(place(0.0, 0.0)),
                PathEl::CurveTo(place(7.0, 0.0), place(18.0, 6.0), place(20.0, 16.0)),
                PathEl::CurveTo(place(17.6, 4.0), place(8.0, 0.0), place(0.0, 0.0)),
                PathEl::ClosePath,
            ])
        };
        let edges = edges_of([hair(Point::new), hair(|x, y| Point::new(x, 16.0 - y))]);
        let counted = |most: usize| crossings_within(&edges, most, 1 << 20);
        assert!(counted(4) && !counted(3), "each side of one hair crosses both sides of the other");
    }

    /// A curve can cross a line between two ends that lie on one side of it.
    #[test]
    fn a_curve_crosses_a_line_that_it_reaches_past() {
        let level = PathSeg::Line(Line::new((0.0, 0.0), (10.0, 0.0)));
        let crosses = |a: PathSeg, b: PathSeg| cross(a, b, &mut 1000);
        for (lowest, middle, expected) in [("past the line", -3.0, true), ("short of the line", -0.5, false)] {
            let curve = PathSeg::Quad(QuadBez::new((0.0, 1.0), (5.0, middle), (10.0, 1.0)));
            assert_eq!((crosses(level, curve), crosses(curve, level)), (Some(expected), Some(expected)), "its lowest point is {lowest}");
        }
    }

    /// A line can cross a curve at any point of it, also where the curve is divided. One that only reaches its highest
    /// point does not cross it.
    #[test]
    fn a_line_crosses_a_curve_where_the_curve_is_divided() {
        let arch = PathSeg::Quad(QuadBez::new((0.0, 0.0), (12.5, 10.0), (25.0, 0.0)));
        let crosses = |line: Line| {
            let line = PathSeg::Line(line);
            [(arch, line), (line, arch)].map(|(a, b)| cross(a, b, &mut 1000))
        };
        for part in [0.25, 0.48, 0.499, 0.5, 0.501] {
            let x = 25.0 * part;
            assert_eq!(crosses(Line::new((x, 1.0), (x, 10.0))), [Some(true); 2], "{part} of the curve");
        }
        assert_eq!(crosses(Line::new((0.0, 5.0), (25.0, 5.0))), [Some(false); 2], "its highest point");
    }

    /// The two sides of a round ring lie closer together than the lines between points on them.
    #[test]
    fn a_thin_round_ring_is_widened() {
        let center = Point::new(50.0, 50.0);
        let mut ring = circle(center, 40.0, 0.0);
        ring.extend(circle(center, 39.9, std::f64::consts::PI / 32.0).reverse_subpaths());
        let wide = widened(&ring, FILL).expect("the ring is taken apart");
        let shown = [89.2, 89.6, 90.3, 90.7].map(|x| filled(&wide, x, 50.0));
        assert_eq!(shown, [false, true, true, false], "a pixel thick round its middle");
    }

    /// Lines that pass through each other or lie on each other cross. Those that touch at an end do not.
    #[test]
    fn lines_cross_within_their_length_only() {
        let level = Line::new((0.0, 0.0), (10.0, 0.0));
        for (name, other, crosses) in [
            ("through the middle", Line::new((5.0, -5.0), (6.0, 5.0)), true),
            ("on a part of it", Line::new((8.0, 0.0), (12.0, 0.0)), true),
            ("the same line backward", Line::new((10.0, 0.0), (0.0, 0.0)), true),
            ("from its end", Line::new((10.0, 0.0), (15.0, 5.0)), false),
            ("on from its end", Line::new((10.0, 0.0), (15.0, 0.0)), false),
            ("from its middle", Line::new((5.0, 0.0), (5.0, 5.0)), false),
            ("beside it", Line::new((0.0, 1.0), (10.0, 1.0)), false),
            ("past its end", Line::new((11.0, -5.0), (11.0, 5.0)), false),
            ("without a length", Line::new((5.0, 0.0), (5.0, 0.0)), false),
        ] {
            assert_eq!((lines_cross(level, other), lines_cross(other, level)), (crosses, crosses), "{name}");
        }
    }

    /// The edges that close open subpaths count, and a curve counts as one edge.
    #[test]
    fn every_filled_edge_of_a_path_is_looked_at() {
        let seldom = |path: &BezPath| crosses_seldom(path, &rings(path));
        // Cups inside each other, open at the top: the lines that close them slant up and down by turns.
        let cups = |count: u32| {
            let mut path = BezPath::new();
            for i in 1..=count {
                let (out, down) = (f64::from(i), if i % 2 == 0 { 0.5 } else { -0.5 });
                path.extend([
                    PathEl::MoveTo(Point::new(-out, down)),
                    PathEl::LineTo(Point::new(-out, 10.0 + out)),
                    PathEl::LineTo(Point::new(out, 10.0 + out)),
                    PathEl::LineTo(Point::new(out, -down)),
                ]);
            }
            path
        };
        assert!(seldom(&cups(4)) && !seldom(&cups(40)));
        assert!(seldom(&star(5, PathEl::LineTo)) && !seldom(&star(7, PathEl::LineTo)));
        let curve = |p: Point| PathEl::QuadTo(p, p);
        assert!(seldom(&star(5, curve)) && !seldom(&star(7, curve)));
    }

    /// Only strips that touch along their sides lie side by side.
    #[test]
    fn strips_that_touch_along_their_sides_are_found() {
        use vectorcraft_color::{Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

        let black = || vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        let path = |r: Rect, look| Arc::new(Node::path(vectorcraft_doc::NodeId(0), PathData::from_bezpath(&rect(r, false)), look));
        let node = |r: Rect| path(r, vectorcraft_doc::Appearance::basic(black(), vectorcraft_color::Paint::None, 0.0));
        let column = |x: f64, y: f64| node(Rect::new(x, y, x + 0.4, y + 20.0));
        let found_in =
            |view, nodes: &[Arc<Node>]| (0..nodes.len()).map(|i| side_by_side(view, nodes, i, |n| n.visible && n.opacity > 0.0)).collect::<Vec<_>>();
        let found = |nodes: &[Arc<Node>]| found_in(Affine::IDENTITY, nodes);
        assert_eq!(found(&[]), [false; 0]);
        assert_eq!(found(&[column(0.0, 0.0), column(0.4, 0.0), column(1.2, 0.0)]), [true, true, false], "a gap ends the row");
        assert_eq!(found(&[column(0.0, 0.0), column(0.0, 20.0)]), [false; 2], "end to end");
        assert_eq!(found(&[column(0.0, 0.0), column(0.0, 0.0)]), [false; 2], "one on the other");
        assert_eq!(found(&[column(0.0, 0.0), column(0.3, 0.0)]), [true; 2], "a small overlap");
        assert_eq!(found(&[column(0.0, 0.0), node(Rect::new(-10.0, 10.0, 10.0, 10.4))]), [false; 2], "crossing");
        assert_eq!(found(&[column(0.0, 0.0), node(Rect::new(0.4, 0.0, 30.0, 20.0))]), [false; 2], "beside a thick shape");
        let line = path(Rect::new(0.4, 0.0, 0.8, 20.0), vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::None, black(), 0.1));
        assert_eq!(found(&[column(0.0, 0.0), line]), [false; 2], "beside a path without a fill");
        let mut nodes = [column(0.0, 0.0), column(0.4, 0.0)];
        assert_eq!(found_in(Affine::rotate(0.5), &nodes), [true; 2], "at an angle");
        assert_eq!(found_in(Affine::scale(4.0), &nodes), [false; 2], "wider than a pixel in the view");
        assert!(!side_by_side(Affine::IDENTITY, &nodes, 0, |n| !std::ptr::eq(n, nodes[1].as_ref())), "excluded by the frame");
        let mut masked = (*nodes[1]).clone();
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new((*nodes[0]).clone(), false)));
        assert_eq!(found(&[nodes[0].clone(), Arc::new(masked)]), [false; 2], "beside a masked object");
        Arc::make_mut(&mut nodes[1]).opacity = 0.0;
        assert_eq!(found(&nodes), [false; 2], "beside a transparent object");
        let stops = [0.0, 1.0].map(|offset| GradientStop { opacity: 0.0, ..GradientStop::new(offset, vectorcraft_color::Color::BLACK) });
        let beside = |g| {
            let strip = path(Rect::new(0.4, 0.0, 0.8, 20.0), vectorcraft_doc::Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0));
            found(&[column(0.0, 0.0), strip])
        };
        let linear = GradientPaint::new(Gradient::new(GradientKind::Linear, stops.to_vec()));
        assert_eq!(beside(linear), [false; 2], "beside a transparent linear gradient");
        let freeform = |opacity| {
            let mut g = GradientPaint::new(Gradient::new(GradientKind::Freeform, stops.to_vec()));
            let point = FreeformPoint { opacity, ..FreeformPoint::new(Point::ZERO, vectorcraft_color::Color::BLACK) };
            g.freeform = Some(Freeform { points: vec![point], ..Default::default() });
            g
        };
        assert_eq!(beside(freeform(1.0)), [true; 2], "beside a visible freeform point");
        assert_eq!(beside(freeform(0.0)), [false; 2], "beside a transparent freeform point");
    }

    #[test]
    fn a_shape_without_area_and_an_empty_path_stay() {
        let mut line = BezPath::new();
        line.move_to((0.0, 0.0));
        line.line_to((50.0, 0.0));
        for path in [line, BezPath::new()] {
            assert_eq!(widened(&path, FILL), None);
        }
    }

    #[test]
    fn a_view_that_flattens_the_shape_leaves_it() {
        let strip = rect(Rect::new(0.0, 0.0, 50.0, 0.2), false);
        let (same, _) = shown(Affine::scale_non_uniform(1.0, 0.0), Cow::Borrowed(&strip), FILL);
        assert!(matches!(same, Cow::Borrowed(_)));
    }

    #[test]
    fn a_thin_slit_in_a_shape_is_not_widened_but_a_thin_part_beside_it_is() {
        for rule in RULES {
            let mut path = rect(Rect::new(0.0, 0.0, 50.0, 50.0), false);
            path.extend(rect(Rect::new(10.0, 20.0, 40.0, 20.3), true));
            assert_eq!(widened(&path, Outline::Fill(rule)), None);
            path.extend(rect(Rect::new(0.0, 60.0, 50.0, 60.3), false));
            let wide = widened(&path, Outline::Fill(rule)).expect("the thin part is widened");
            assert!(!filled(&wide, 25.0, 20.15), "{rule:?}: the slit stays open");
            assert!(filled(&wide, 25.0, 20.4), "{rule:?}: and is no wider");
            assert!(filled(&wide, 25.0, 60.5), "{rule:?}: the thin part reaches further");
        }
    }

    #[test]
    fn same_way_strip_inside_a_thick_fill_adds_no_bump() {
        let mut path = rect(Rect::new(0.0, 0.0, 50.0, 50.0), false);
        path.extend(rect(Rect::new(5.0, 0.05, 45.0, 0.25), false));
        assert_eq!(widened(&path, FILL), None);
    }

    #[test]
    fn a_bow_tie_with_equal_lobes_is_widened() {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((60.0, 0.4));
        path.line_to((60.0, 0.0));
        path.line_to((0.0, 0.4));
        path.close_path();
        for rule in RULES {
            let wide = widened(&path, Outline::Fill(rule)).expect("both lobes are widened");
            for x in [10.0, 50.0] {
                assert!(filled(&wide, x, -0.2) && filled(&wide, x, 0.6), "{rule:?} at {x}");
            }
        }
    }

    /// Two strips under a pixel apart come to overlap when they are widened, and both stay filled.
    #[test]
    fn thin_parts_that_come_to_overlap_do_not_cancel_each_other() {
        for (rule, reversed) in [(FillRule::EvenOdd, false), (FillRule::EvenOdd, true), (FillRule::NonZero, true)] {
            let mut path = rect(Rect::new(0.0, 0.03, 50.0, 0.49), false);
            path.extend(rect(Rect::new(0.0, 0.51, 50.0, 0.97), reversed));
            let wide = widened(&path, Outline::Fill(rule)).expect("both are widened");
            for y in [-0.2, 0.25, 0.5, 0.75, 1.2] {
                assert!(filled(&wide, 25.0, y), "{rule:?} {reversed}: {y}");
            }
        }
    }

    /// A thin strip in the empty corner of an L is no hole of it, though it lies in its box.
    #[test]
    fn a_thin_part_in_the_box_of_a_thick_one_is_widened() {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        for p in [(10.0, 0.0), (10.0, 40.0), (50.0, 40.0), (50.0, 50.0), (0.0, 50.0)] {
            path.line_to(p);
        }
        path.close_path();
        path.extend(rect(Rect::new(20.0, 20.0, 45.0, 20.4), true));
        for rule in RULES {
            let wide = widened(&path, Outline::Fill(rule)).expect("the strip is widened");
            assert!(filled(&wide, 30.0, 19.8) && filled(&wide, 30.0, 20.6), "{rule:?}");
            assert!(filled(&wide, 5.0, 25.0) && !filled(&wide, 30.0, 30.0), "{rule:?}: the L stays");
        }
    }

    /// The hole of a frame that is thinner than a pixel altogether closes, whether it is long or a dot.
    #[test]
    fn a_hole_smaller_than_the_edges_move_is_closed() {
        for (outer, hole) in
            [(Rect::new(0.0, 0.0, 50.0, 0.4), Rect::new(0.1, 0.1, 49.9, 0.3)), (Rect::new(0.0, 0.0, 0.6, 0.6), Rect::new(0.25, 0.25, 0.35, 0.35))]
        {
            for rule in RULES {
                let mut path = rect(outer, false);
                path.extend(rect(hole, true));
                let wide = widened(&path, Outline::Fill(rule)).expect("the frame is widened");
                assert!(filled(&wide, hole.center().x, hole.center().y), "{rule:?}: {hole:?}");
            }
        }
    }

    /// Neither side of a line that crosses itself lies round the other.
    #[test]
    fn a_thin_closed_stroke_that_crosses_itself_is_widened_all_along() {
        let mut eight = BezPath::new();
        eight.move_to((0.0, 0.0));
        for p in [(40.0, 40.0), (40.0, 0.0), (0.0, 40.0)] {
            eight.line_to(p);
        }
        eight.close_path();
        let line = craft_geom::kurbo::stroke(eight, &craft_geom::kurbo::Stroke::new(0.3), &Default::default(), 0.01);
        let wide = widened(&line, Outline::Stroke { half: false }).expect("the line is widened");
        for x in [-0.4, 0.0, 0.4] {
            assert!(filled(&wide, x, 30.0) && filled(&wide, 40.0 + x, 30.0), "{x}");
        }
        assert!(!filled(&wide, 5.0, 20.0) && !filled(&wide, 35.0, 20.0), "the loops stay open");
    }

    #[test]
    fn thin_open_and_closed_strokes_are_measured_separately() {
        let square = rect(Rect::new(0.0, 0.0, 50.0, 50.0), false);
        let mut open = BezPath::new();
        open.move_to((0.0, 70.0));
        open.line_to((50.0, 70.0));
        let stroke =
            |path: &BezPath, width| craft_geom::kurbo::stroke(path.iter(), &craft_geom::kurbo::Stroke::new(width), &Default::default(), 0.01);
        let outline = Outline::Stroke { half: false };
        for (closed_width, open_width) in [(6.0, 0.3), (0.3, 6.0)] {
            let closed = stroke(&square, closed_width);
            let open = stroke(&open, open_width);
            let mut path = closed.clone();
            path.extend(open.iter());
            let wide = widened(&path, outline).expect("the thin stroke is widened");
            assert!(filled(&wide, 25.0, -0.4) && filled(&wide, 25.0, 70.4));
            assert!(!filled(&wide, 25.0, 25.0));
            let unchanged =
                if closed_width > open_width { wide.elements().starts_with(closed.elements()) } else { wide.elements().ends_with(open.elements()) };
            assert!(unchanged, "the thick stroke stays as it was");
        }
    }

    /// The outline of an open line runs against the inner side of a closed one near it, but is no side of it.
    #[test]
    fn a_thin_open_stroke_beside_a_small_closed_one_is_widened_with_it() {
        let mut open = BezPath::new();
        open.move_to((0.0, -2.0));
        open.line_to((14.0, -2.0));
        let stroke = |path: &BezPath| craft_geom::kurbo::stroke(path.iter(), &craft_geom::kurbo::Stroke::new(0.3), &Default::default(), 0.01);
        for reversed in [false, true] {
            let closed = rect(Rect::new(0.0, 0.0, 14.0, 14.0), reversed);
            for open in [open.clone(), open.reverse_subpaths()] {
                for (first, second) in [(&open, &closed), (&closed, &open)] {
                    let mut path = stroke(first);
                    path.extend(stroke(second));
                    let wide = widened(&path, Outline::Stroke { half: false }).expect("both strokes are widened");
                    for (x, y) in [(7.0, -2.4), (7.0, -1.6), (7.0, -0.4), (7.0, 0.4), (13.6, 7.0), (14.4, 7.0)] {
                        assert!(filled(&wide, x, y), "closed reversed {reversed}: ({x}, {y})");
                    }
                    assert!(!filled(&wide, 7.0, 7.0) && !filled(&wide, 7.0, -1.0), "closed reversed {reversed}: the gaps stay");
                }
            }
        }
    }

    /// The sides that two closed lines turn to each other can lie closer together than the sides of each.
    #[test]
    fn thin_closed_strokes_round_each_other_are_widened_each_on_its_own() {
        let stroke =
            |r: Rect, reversed: bool| craft_geom::kurbo::stroke(rect(r, reversed), &craft_geom::kurbo::Stroke::new(0.3), &Default::default(), 0.01);
        let outer = Rect::new(0.0, 0.0, 20.0, 20.0);
        for inset in [0.2, 0.3, 0.4] {
            let inner = outer.inset(-inset);
            for (first, second) in [(outer, inner), (inner, outer)] {
                for (one, other) in [(false, false), (false, true), (true, false), (true, true)] {
                    let mut path = stroke(first, one);
                    path.extend(stroke(second, other));
                    let wide = widened(&path, Outline::Stroke { half: false }).expect("both strokes are widened");
                    assert!(filled(&wide, 10.0, -0.4) && filled(&wide, 10.0, inset + 0.4), "{inset} {one} {other}");
                    assert!(!filled(&wide, 10.0, 10.0), "{inset} {one} {other}: the middle stays clear");
                }
            }
        }
    }

    /// The inner edge of a thick closed stroke round a small shape is no thin line.
    #[test]
    fn the_small_hole_of_a_thick_closed_stroke_stays() {
        let square = rect(Rect::new(0.0, 0.0, 40.5, 40.5), false);
        let ring = craft_geom::kurbo::stroke(square, &craft_geom::kurbo::Stroke::new(40.0), &Default::default(), 0.01);
        assert_eq!(widened(&ring, Outline::Stroke { half: false }), None);
    }

    /// A path with more parts than are looked at for holes still has its thin parts widened.
    #[test]
    fn a_path_of_many_thin_marks_is_widened() {
        for rule in RULES {
            let mut path = rect(Rect::new(0.0, 30.0, 50.0, 90.0), false);
            path.extend(rect(Rect::new(10.0, 50.0, 40.0, 50.3), true));
            for i in 0..=u32::try_from(MAX_NESTED).unwrap() {
                let x = 4.0 * f64::from(i);
                path.extend(rect(Rect::new(x, 0.0, x + 0.4, 20.0), false));
            }
            let wide = widened(&path, Outline::Fill(rule)).expect("the marks are widened");
            assert!(filled(&wide, -0.2, 10.0) && filled(&wide, 4000.6, 10.0), "{rule:?}");
            assert!(!filled(&wide, 25.0, 50.15) && filled(&wide, 25.0, 50.4), "{rule:?}: the slit stays");
        }
    }

    #[test]
    fn both_edges_of_a_thin_ring_move_apart() {
        for (rule, reversed) in [(FillRule::NonZero, true), (FillRule::EvenOdd, true), (FillRule::EvenOdd, false)] {
            let mut ring = rect(Rect::new(0.0, 0.0, 50.0, 50.0), false);
            ring.extend(rect(Rect::new(0.4, 0.4, 49.6, 49.6), reversed));
            let wide = widened(&ring, Outline::Fill(rule)).expect("a thin ring is widened");
            assert!(filled(&wide, 25.0, -0.2), "{rule:?} {reversed}: outside");
            assert!(filled(&wide, 25.0, 0.6), "{rule:?} {reversed}: inside");
            assert!(!filled(&wide, 25.0, 25.0), "{rule:?} {reversed}: the hole stays");
        }
    }

    #[test]
    fn overlapping_squares_leave_two_strips_that_widen() {
        let mut path = rect(Rect::new(0.0, 0.0, 50.0, 50.0), false);
        path.extend(rect(Rect::new(0.0, 0.4, 50.0, 50.4), false));
        let wide = widened(&path, Outline::Fill(FillRule::EvenOdd)).expect("both strips are widened");
        assert!(filled(&wide, 25.0, -0.2));
        assert!(filled(&wide, 25.0, 50.6));
        assert!(!filled(&wide, 25.0, 25.0));

        let mut path = rect(Rect::new(0.0, 0.0, 50.0, 50.0), false);
        path.extend(rect(Rect::new(0.4, 0.0, 100.0, 50.0), false));
        let wide = widened(&path, Outline::Fill(FillRule::EvenOdd)).expect("the strip at the left is widened");
        assert!(filled(&wide, -0.2, 25.0) && filled(&wide, 0.6, 25.0));
        assert!(!filled(&wide, 25.0, 25.0) && filled(&wide, 75.0, 25.0));

        // Boxes on each other: a notch 0.4 deep at the top of one square is all that is left.
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        for p in [(10.0, 0.0), (10.0, 0.4), (40.0, 0.4), (40.0, 0.0), (50.0, 0.0), (50.0, 50.0), (0.0, 50.0)] {
            path.line_to(p);
        }
        path.close_path();
        path.extend(rect(Rect::new(0.0, 0.0, 50.0, 50.0), false));
        let wide = widened(&path, Outline::Fill(FillRule::EvenOdd)).expect("the notch is widened");
        assert!(filled(&wide, 25.0, -0.2) && filled(&wide, 25.0, 0.6));
        assert!(!filled(&wide, 25.0, 25.0));
    }

    /// Two thick shapes whose boxes are far apart on every side leave a thin strip between their notches.
    #[test]
    fn a_strip_left_far_inside_the_boxes_of_two_shapes_is_widened() {
        let closed = |points: [(f64, f64); 8]| {
            let mut path = BezPath::new();
            path.move_to(points[0]);
            for p in &points[1..] {
                path.line_to(*p);
            }
            path.close_path();
            path
        };
        let inner = closed([(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (40.0, 10.0), (40.0, 0.0), (50.0, 0.0), (50.0, 50.0), (0.0, 50.0)]);
        let outer = closed([(-10.0, -10.0), (10.0, -10.0), (10.0, 10.4), (40.0, 10.4), (40.0, -10.0), (60.0, -10.0), (60.0, 60.0), (-10.0, 60.0)]);
        for (rule, reversed) in [(FillRule::EvenOdd, false), (FillRule::EvenOdd, true), (FillRule::NonZero, true)] {
            let mut path = inner.clone();
            path.extend(if reversed { outer.reverse_subpaths() } else { outer.clone() });
            let wide = widened(&path, Outline::Fill(rule)).expect("the strip is widened");
            assert!(filled(&wide, 25.0, 9.8) && filled(&wide, 25.0, 10.6), "{rule:?} {reversed}");
            assert!(!filled(&wide, 25.0, 30.0) && !filled(&wide, 25.0, 5.0), "{rule:?} {reversed}: the rest stays clear");
            assert!(filled(&wide, -5.0, 25.0), "{rule:?} {reversed}: and the frame filled");
        }
    }

    /// The edges of a hole clear of the shape round it do not meet that shape's. Those of crossing shapes do,
    /// and any may once the comparisons run out.
    #[test]
    fn edges_meet_where_shapes_cross_or_when_too_many_are_compared() {
        let sides = |r: Rect| {
            let path = r.to_path(0.1);
            edges(&path, &rings(&path)[0])
        };
        let (square, area) = (sides(Rect::new(0.0, 0.0, 50.0, 50.0)), Rect::new(0.0, 0.0, 50.0, 50.0));
        let hole = sides(Rect::new(1.0, 1.0, 49.0, 49.0));
        let crossing = sides(Rect::new(20.0, -10.0, 30.0, 60.0));
        let mut left = 1000;
        assert!(!may_meet(&square, &hole, area, &mut left));
        assert_eq!(left, 1000 - 4 * 4 - 8, "every pair of sides is compared");
        assert!(may_meet(&square, &crossing, area, &mut left));
        assert!(may_meet(&square, &hole, area, &mut 23));
        let mut frame = rect(Rect::new(0.0, 0.0, 50.0, 50.0), false);
        frame.extend(rect(Rect::new(10.0, 10.0, 40.0, 40.0), true));
        let strip = |left: usize| may_leave_strip(&frame, &rings(&frame), FillRule::NonZero, left);
        assert_eq!([strip(MAX_EDGE_WORK), strip(8)], [false, true], "a path with too many edges is not measured");
        // The boxes follow a curve, so a round hole does not meet the round shape it lies in.
        let round = |radius: f64| {
            let path = craft_geom::kurbo::Circle::new((0.0, 0.0), radius).to_path(0.1);
            edges(&path, &rings(&path)[0])
        };
        let mut left = MAX_EDGE_WORK;
        assert!(!may_meet(&round(20.0), &round(12.0), Rect::new(-20.0, -20.0, 20.0, 20.0), &mut left));
        assert!(left < MAX_EDGE_WORK, "their edges are compared");
    }

    /// Two thick squares that run opposite ways are no thin ring, though their areas cancel.
    #[test]
    fn thick_shapes_that_run_opposite_ways_stay() {
        let mut path = rect(Rect::new(0.0, 0.0, 20.0, 20.0), false);
        path.extend(rect(Rect::new(30.0, 0.0, 50.0, 20.0), true));
        for rule in RULES {
            assert_eq!(widened(&path, Outline::Fill(rule)), None);
        }
    }

    fn dot(diameter: f64) -> BezPath {
        craft_geom::kurbo::Circle::new((5.0, 5.0), diameter / 2.0).to_path(1e-3)
    }

    /// What `path` is filled with, all of it with smooth edges.
    fn smooth(path: &BezPath, outline: Outline) -> BezPath {
        let Parts { hard: None, smooth: Some((lines, _)) } = parts(Affine::IDENTITY, Cow::Borrowed(path), outline) else {
            panic!("all of the path has smooth edges")
        };
        lines.into_owned()
    }

    fn curves(path: &BezPath) -> usize {
        path.elements().iter().filter(|el| matches!(el, PathEl::QuadTo(..) | PathEl::CurveTo(..))).count()
    }

    /// A band `width` tall along `n` bows, whose two sides have a curve for each bow.
    fn bows(n: u32, width: f64) -> BezPath {
        let mut band = BezPath::new();
        band.move_to((0.0, 0.0));
        for x in (0..n).map(|i| f64::from(i) * 40.0) {
            band.curve_to((x + 10.0, 8.0), (x + 30.0, 8.0), (x + 40.0, 0.0));
        }
        band.line_to((f64::from(n) * 40.0, width));
        for x in (0..n).rev().map(|i| f64::from(i) * 40.0) {
            band.curve_to((x + 30.0, 8.0 + width), (x + 10.0, 8.0 + width), (x, width));
        }
        band.close_path();
        band
    }

    /// The lines that dots, a thin ring and a hairline are drawn with leave out less than 1/25 of them.
    #[test]
    fn small_shapes_keep_their_area_in_lines() {
        let stroke = |path: BezPath, width| {
            let style = craft_geom::kurbo::Stroke::new(width);
            craft_geom::kurbo::stroke(path, &style, &Default::default(), 1e-3)
        };
        let ring = stroke(craft_geom::kurbo::Circle::new((30.0, 30.0), 20.0).to_path(1e-3), 0.5);
        let mut bow = BezPath::new();
        bow.move_to((0.0, 0.0));
        bow.curve_to((0.0, 40.0), (40.0, 60.0), (80.0, 60.0));
        let line = Outline::Stroke { half: false };
        for (what, path, outline) in [
            ("half a pixel wide", dot(0.5), FILL),
            ("a pixel and a half wide", dot(1.5), FILL),
            ("a ring", ring, line),
            ("a hairline", stroke(bow, 0.8), line),
        ] {
            let lines = smooth(&path, outline);
            assert!(curves(&path) > 1 && curves(&lines) == 0, "{what}: {} curves", curves(&lines));
            let (all, left) = (path.area().abs(), lines.area().abs());
            assert!((left - all).abs() < LOSS * all, "{what}: {left} of {all}");
        }
    }

    /// The curves of a wide outline that has smooth edges for a dot in it stay as they are, and those of a
    /// narrower one get fewer lines than a hairline's.
    #[test]
    fn a_wide_shape_beside_a_dot_is_not_drawn_finely() {
        let line = Outline::Stroke { half: false };
        let drawn = |width: f64| {
            let mut path = bows(50, width);
            path.extend(Affine::translate((0.0, -30.0)) * dot(0.5));
            let lines = smooth(&path, line);
            (curves(&lines), lines.elements().len() / curves(&path))
        };
        assert_eq!(drawn(40.0).0, 100, "the dot alone is made into lines");
        let ((narrow, few), (hairline, many)) = (drawn(8.0), drawn(0.8));
        assert_eq!((narrow, hairline), (0, 0));
        assert!(few > 1 && 2 * few <= many, "{few} lines for each curve of the narrow shape, {many} of the hairline");
    }

    /// A long hairline gets a limited number of lines for each curve, and a dot in the same path all of its own.
    #[test]
    fn a_path_of_very_many_curves_gets_few_lines_for_each() {
        let line = Outline::Stroke { half: false };
        let drawn = |n: u32| {
            let mut path = bows(n, 0.8);
            path.extend(Affine::translate((0.0, -30.0)) * dot(0.5));
            let lines = smooth(&path, line);
            assert_eq!(curves(&lines), 0, "{n} bows");
            let last = rings(&lines).pop().expect("the dot");
            (lines.elements().len() / curves(&path), last.area.abs())
        };
        let ((short, whole), (long, kept)) = (drawn(50), drawn(10_000));
        let most = CURVE_LINES as usize + 1;
        assert!(short > most && long > 1 && long <= most, "{short} lines for each of 100 curves, {long} of 20,000");
        assert!((whole - dot(0.5).area().abs()).abs() < LOSS * whole && (kept - whole).abs() < 1e-9, "{kept} of {whole}");
    }

    /// Two discs of which only thin crescents are filled, also in a path with too many crossings to take apart
    /// and when the discs are thin dots themselves, and a disc that cuts a thin line along its edge, are drawn
    /// with lines that stay close to their edges, however wide the discs are. Dots apart from each other have
    /// lines for their own width.
    #[test]
    fn edges_that_leave_thin_parts_are_followed_closely() {
        let disc = |x: f64| craft_geom::kurbo::Circle::new((x, 30.0), 20.0).to_path(1e-3);
        let mut discs = disc(30.0);
        discs.extend(disc(30.4));
        let crescents = Outline::Fill(FillRule::EvenOdd);
        let mut crowded = discs.clone();
        crowded.extend(rect(Rect::new(0.0, 60.0, 50.0, 60.4), false));
        crowded.extend(star(101, PathEl::LineTo));
        let two_dots = |apart: f64| -> BezPath { dot(1.4).iter().chain((Affine::translate((apart, 0.0)) * dot(1.4)).iter()).collect() };
        let dots = two_dots(0.05);
        for path in [&discs, &crowded, &dots] {
            assert_eq!(split(path, crescents), Split::Overlaps);
        }
        assert_eq!(split(&two_dots(5.0), crescents), Split::All);
        let cut = finely(Affine::IDENTITY, Cow::Owned(disc(30.0))).into_owned();
        let around = disc(30.0).perimeter(1e-3);
        let drawn = [
            (&discs, smooth(&discs, crescents), 2.0 * around),
            (&crowded, smooth(&crowded, crescents), 2.0 * around),
            (&dots, smooth(&dots, crescents), 2.0 * dot(1.4).perimeter(1e-3)),
            (&disc(30.0), cut, around),
        ];
        for (path, lines, length) in drawn {
            assert_eq!(curves(&lines), 0);
            let off = (path.area() - lines.area()).abs();
            assert!(off > 1e-6 && off < FINE * length, "{off}");
        }
        // The crescents on the left and on the right are filled, and what lies between them is not.
        for (path, across, y) in [(&discs, [10.2, 30.2, 50.2], 30.1), (&dots, [4.325, 5.025, 5.725], 5.01)] {
            let lines = smooth(path, crescents);
            assert_eq!(across.map(|x| lines.winding(Point::new(x, y)) % 2 != 0), [true, false, true]);
        }
    }

    /// A dot that one subpath goes round twice, filled with the even-odd rule, is drawn with lines that stay close
    /// to its curves, whether the two rounds cross, touch in a point or lie apart. One round has fewer lines, for
    /// the width of the dot, and so do two with the nonzero rule.
    #[test]
    fn a_dot_gone_round_twice_by_one_subpath_is_followed_closely() {
        let center = Point::new(5.0, 5.0);
        // `second` continues the subpath of `first`.
        let joined = |first: &BezPath, second: &BezPath| -> BezPath {
            let open = |path: &BezPath| path.elements().iter().copied().filter(|el| *el != PathEl::ClosePath).collect::<Vec<_>>();
            let next = open(second).into_iter().map(|el| if let PathEl::MoveTo(p) = el { PathEl::LineTo(p) } else { el });
            let back = first.elements()[0].end_point().map(PathEl::LineTo);
            open(first).into_iter().chain(next).chain(back).chain([PathEl::ClosePath]).collect()
        };
        let dot = circle(center, 0.7, 0.0);
        let even_odd = Outline::Fill(FillRule::EvenOdd);
        let drawn = |path: &BezPath, outline: Outline| {
            let lines = smooth(path, outline);
            assert_eq!((curves(&lines), rings(&lines).len()), (0, 1));
            ((path.area() - lines.area()).abs(), lines.elements().len())
        };
        let (_, once) = drawn(&dot, even_odd);
        let most = 2.0 * FINE * dot.perimeter(1e-3);
        for (what, second) in [
            ("turned a little and moved", circle(center + Vec2::new(0.005, 0.0), 0.7, 0.17)),
            ("touching in a point", circle(center + Vec2::new(0.05, 0.0), 0.65, 0.0)),
            ("inside", circle(center, 0.6, 0.0)),
        ] {
            let twice = joined(&dot, &second);
            assert_eq!((split(&twice, even_odd), split(&twice, FILL)), (Split::Overlaps, Split::All), "{what}");
            let (off, lines) = drawn(&twice, even_odd);
            assert!(off < most && lines > 2 * once, "{what}: {off}, {lines} lines, {once} for one round");
            assert!(drawn(&twice, FILL).1 < lines, "{what}: the nonzero rule fills all of it");
        }
        assert_eq!(split(&dot, even_odd), Split::All);
    }

    /// A curve with a control point far away gets a limited number of lines, also where others stay curves. One
    /// too far away to measure is a line to its end.
    #[test]
    fn a_curve_with_a_far_control_point_gets_limited_lines() {
        let most = 3 * craft_geom::MAX_FLATTEN_PER_CURVE as usize;
        for (far, lines) in [(1e9, 100..most), (f64::MAX, 1..2)] {
            let mut path = BezPath::new();
            path.move_to((0.0, 0.0));
            path.curve_to((far, far), (-far, far), (1.0, 0.0));
            for tolerance in [FINE, COARSE] {
                let drawn = in_lines(&path, &[tolerance; 2]).expect("it is made into lines");
                assert_eq!((curves(&drawn), drawn.elements().last()), (0, Some(&PathEl::LineTo(Point::new(1.0, 0.0)))), "{far}");
                let count = drawn.elements().len() - 1;
                assert!(lines.contains(&count), "{count} lines for a point {far} away");
            }
        }
    }

    /// Many curves with far control points share the limit for a path.
    #[test]
    fn many_curves_with_far_control_points_get_few_lines_each() {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        for _ in 0..10_000 {
            path.curve_to((1e9, 1e9), (-1e9, 1e9), (1.0, 0.0));
        }
        let drawn = in_lines(&path, &[]).expect("they are made into lines");
        let each = drawn.elements().len() / 10_000;
        assert!(curves(&drawn) == 0 && each > 1 && each < 50, "{each} lines for each curve");
    }

    /// Curves that the drawing library makes into lines leave the limit for a path to the others.
    #[test]
    fn curves_that_stay_take_no_lines_from_a_thin_one() {
        let drawn = |wide: usize| {
            let mut path = BezPath::new();
            path.move_to((0.0, 0.0));
            for _ in 0..wide {
                path.curve_to((0.0, 3000.0), (3000.0, 3000.0), (0.0, 0.0));
            }
            path.curve_to((10.0, 8.0), (30.0, 8.0), (40.0, 0.0));
            let mut tolerances = vec![COARSE; wide + 1];
            tolerances.push(FINE);
            let lines = in_lines(&path, &tolerances).expect("the thin one is made into lines");
            (curves(&lines), lines.elements().len() - 1 - curves(&lines))
        };
        let (stay, alone) = drawn(0);
        assert!(stay == 0 && alone > 2 * CURVE_LINES as usize, "{alone} lines");
        assert_eq!(drawn(2000), (2000, alone));
    }

    /// Two bands of different widths that share a curved edge get the same lines along it.
    #[test]
    fn shapes_that_share_an_edge_have_the_same_lines_there() {
        let band = |from: f64, to: f64| {
            let mut band = BezPath::new();
            band.move_to((0.0, from));
            band.curve_to((10.0, from + 8.0), (30.0, from + 8.0), (40.0, from));
            band.line_to((40.0, to));
            band.curve_to((30.0, to + 8.0), (10.0, to + 8.0), (0.0, to));
            band.close_path();
            band
        };
        let (thin, wide) = (band(0.0, 0.3), band(0.3, 6.3));
        let path: BezPath = thin.iter().chain(wide.iter()).collect();
        let tolerances = Shapes::new(&path, Outline::Fill(FillRule::EvenOdd)).tolerances();
        let curved: Vec<f64> = path.iter().zip(tolerances).filter(|(el, _)| matches!(el, PathEl::CurveTo(..))).map(|(_, t)| t).collect();
        let [outer, shared, same, far] = curved[..] else { panic!("four curves, not {curved:?}") };
        assert!(outer == shared && shared == same && same < far, "{curved:?}");
    }

    /// The corners along an edge that two shapes share are the same when one has it as a quadratic curve and the
    /// other as a cubic curve in the other direction.
    #[test]
    fn the_two_forms_of_a_shared_edge_have_the_same_corners() {
        let quad = QuadBez::new((0.0, 0.3), (17.0, 12.3), (40.0, 0.3));
        let cubic = quad.raise();
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to(quad.p0);
        path.quad_to(quad.p1, quad.p2);
        path.close_path();
        path.move_to(cubic.p3);
        path.curve_to(cubic.p2, cubic.p1, cubic.p0);
        path.line_to((0.0, 20.0));
        path.close_path();
        let drawn = in_lines(&path, &[]).expect("they are made into lines");
        // The corners on the shared edge of each subpath, from left to right.
        let mut edges = [vec![], vec![]];
        let mut part = 0;
        for el in drawn.iter() {
            match el {
                PathEl::ClosePath => part += 1,
                PathEl::MoveTo(p) | PathEl::LineTo(p) if p.y > 0.0 && p.y < 20.0 => edges[part].push(p),
                _ => {}
            }
        }
        edges[1].reverse();
        let [first, second] = edges;
        assert!(first.len() > 8 && first.len() == second.len(), "{} and {} corners", first.len(), second.len());
        let apart = first.iter().zip(&second).map(|(a, b)| a.distance(*b)).fold(0.0, f64::max);
        assert!(apart < 1e-9, "{apart} apart");
    }

    /// A dot in the corner between four pixels covers half of each.
    #[test]
    fn a_small_dot_covers_the_pixels_round_it() {
        assert_eq!(widened(&dot(2.5), FILL), None);
        for path in [dot(0.4), rect(Rect::new(4.8, 4.8, 5.2, 5.2), false)] {
            let wide = widened(&path, FILL).expect("a dot under a pixel is widened");
            assert!(wide.area().abs() / 4.0 > 0.5, "a quarter of it: {}", wide.area());
            assert!(wide.bounding_box().width() < 2.0, "{:?}", wide.bounding_box());
        }
    }
}
