//! Strokes as filled geometry outside the canvas:
//!
//! - [`for_writer`]: what a file format whose strokes only have a weight, caps, joins, a miter
//!   limit and a dash array (SVG, PDF) writes so a stroke looks as it does on the canvas: a plain
//!   stroke where that is exact, else the filled path that Outline Stroke makes (arrowheads,
//!   width profiles, dashes fitted to corners, dots, and trimmed inner lobes);
//! - [`outline_region`]: the area a stroke paints as one clean path, used by the live Outline
//!   Stroke effect. The Outline Stroke command uses [`try_outline_region`]. A trimmed body that
//!   exceeds the union limit retries with its lobes.

use std::cell::{LazyCell, RefCell};
#[cfg(not(target_arch = "wasm32"))]
use std::panic::{AssertUnwindSafe, catch_unwind};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::image_quad::max_stretch;
use crate::{Dash, LineCap, LineJoin, StrokeAlign, StrokeLayer, WidthProfile};
use craft_geom::bez::subpaths;
use craft_geom::hit::{fill_contains, stroke_contains};
use craft_geom::{FillRule, PathData, Point, SubPath};
use craft_pathops::{BoolOp, DEFAULT_PRECISION, PathOpsError, stroke_region, try_boolean, try_unite_all};
use kurbo::{Affine, BezPath, Line, ParamCurve, ParamCurveNearest, PathEl, PathSeg, Rect, Shape, Vec2};

use super::expand::expand_lobes;
#[cfg(not(target_arch = "wasm32"))]
use super::kept_region::RegionLookup;
use super::kept_region::kept_region;
use super::width::{corner_outline, flatten, starts_along};
use super::{
    StrokePieces, aligned_width, is_closed, line_outline, line_outline_pieces, line_outline_untrimmed, lobe_outline, note_lobe_fallback,
    note_trimmed_outline, outline_by, plain_outline, point_dots, profile_outline, stroke_pieces, trim_key, trims_inner_lobes,
    width_outline_untrimmed, with_enlarged_lobe_cutoff,
};

/// Flattening/fitting tolerance of written and outlined strokes (document points).
pub const OUTLINE_TOL: f64 = 0.01;

/// What a writer draws for one stroke (in the coordinate space of its path).
#[derive(Clone, Debug)]
pub struct Written {
    pub shape: WrittenShape,
    /// `Some` for an inside or outside stroke of a closed path drawn twice as wide: the shape is
    /// clipped to the path's interior (inside) or has the interior removed (outside). `None` when
    /// the shape is the outline that [`try_outline_region`] already keeps on its side.
    pub side: Option<StrokeAlign>,
}

/// The geometry of a [`Written`] stroke.
#[derive(Clone, Debug)]
pub enum WrittenShape {
    /// A plain stroke of the path itself at `width`, with the layer's caps, joins, miter limit
    /// and dash pattern.
    Stroke { width: f64 },
    /// Filled outlines (non-zero rule): the one path of [`try_outline_region`], already on its
    /// side of an aligned stroke's path. A stroke whose line and arrowheads can't be united, or
    /// whose line is too thin to keep there, has the line's own outline followed by each arrowhead.
    /// The outlines can overlap and take the stroke's opacity as a group. A gradient along or across the stroke ([`StrokeLayer::path_gradient`])
    /// paints its [`gradient_slices`](super::gradient_slices) clipped to the outlines instead.
    Fill(Vec<BezPath>),
}

/// Is `st` a plain centered stroke style? Use [`is_plain_along`] to check a specific path.
pub fn is_plain(st: &StrokeLayer) -> bool {
    st.align == StrokeAlign::Center
        && st.start_arrow.is_none()
        && st.end_arrow.is_none()
        && st.profile.is_none()
        && st.brush.is_none()
        && !needs_outline_dashes(st)
        && st.path_gradient().is_none()
}

/// Does `st` draw as a plain centered stroke along `bp`: [`is_plain`], and the outline leaves out no
/// inner lobe of a turn tighter than half the stroke's width ([`super::set_trim_inner_lobes`]),
/// which a plain stroke would paint?
pub fn is_plain_along(bp: &BezPath, st: &StrokeLayer) -> bool {
    is_plain(st) && (!trims_inner_lobes() || lobe_outline(bp, st, st.width, OUTLINE_TOL).is_none())
}

/// [`is_plain_along`] for a stroke that `placed` places: whether it has an inner lobe is decided at
/// the size `placed` enlarges it to.
pub fn is_plain_along_placed(bp: &BezPath, st: &StrokeLayer, placed: Affine) -> bool {
    is_plain(st) && enlarged(bp, st, placed).map_or_else(|| is_plain_along(bp, st), |(path, st, _)| is_plain_along(&path, &st))
}

/// How many times wider a stroke along a path is once the path and its stroke are placed by `a`.
/// `None` where `a` widens it more in one direction than in another (or flattens it): no pen of one
/// width draws that, only the stroke's placed outline does.
pub fn placed_width_scale(a: Affine) -> Option<f64> {
    let [a, b, c, d, ..] = a.as_coeffs();
    let (x, y) = (a.hypot(b), c.hypot(d));
    let tol = 1e-9 * x.max(y);
    (x.is_finite() && y.is_finite() && x > 0.0 && (x - y).abs() <= tol && (a * c + b * d).abs() <= tol * x).then_some(x)
}

/// Dashes a plain stroke can't draw like the canvas: fitted to corners, or zero-length dashes
/// (dots) with a cap that paints them.
fn needs_outline_dashes(st: &StrokeLayer) -> bool {
    st.dash.as_ref().is_some_and(|d| d.is_dashed() && (d.align_corners || (st.cap != LineCap::Butt && d.pattern.contains(&0.0))))
}

/// Do these pieces of `st` need filled outlines (see [`is_plain`])? Alignment alone doesn't; a
/// gradient along or across the stroke paints slices clipped to them.
pub(super) fn needs_outline(pieces: &StrokePieces, st: &StrokeLayer) -> bool {
    !pieces.heads.is_empty() || st.profile.is_some() || needs_outline_dashes(st) || st.path_gradient().is_some()
}

/// Does the trimmed stroke paint within `tol` of `p`, where `p` is in an inner lobe that trimming
/// removes? `Some` reports whether the trimmed body or a kept arrowhead paints there.
/// `None` leaves the decision to the untrimmed tester. The caller checks for brushes.
pub fn trimmed_stroke_hit(st: &StrokeLayer, bp: &BezPath, rule: FillRule, p: Point, tol: f64) -> Option<bool> {
    if !trims_inner_lobes() || (st.profile.is_some() && !st.hits(bp, rule, p, tol)) {
        return None;
    }
    let closed = is_closed(bp);
    let aligned = closed && st.align != StrokeAlign::Center;
    let on_side = !aligned
        || fill_contains(bp, rule, p) == (st.align == StrokeAlign::Inside)
        || fill_edges(bp).any(|edge| Shape::bounding_box(&edge).inflate(tol, tol).contains(p) && edge.nearest(p, 1e-9).distance_sq.sqrt() <= tol);
    hit_outline(st, bp, aligned_width(st, closed), |outline| {
        outline
            .hit(|path| on_side && paints_near(path, p, tol))
            .map(|head_hit| head_hit && (!aligned || st.heads_hit_on_side(bp, rule, (p, tol), &outline.heads, None)))
    })
}

/// Along a crossing segment, `Some` reports whether the trimmed body or a kept arrowhead
/// meets the probe. `None` leaves the decision to the untrimmed tester.
pub fn trimmed_stroke_hit_segment(st: &StrokeLayer, bp: &BezPath, rule: FillRule, probe: Line) -> Option<bool> {
    if !trims_inner_lobes() {
        return None;
    }
    if probe.p0 == probe.p1 {
        return trimmed_stroke_hit(st, bp, rule, probe.p0, 0.0);
    }
    let closed = is_closed(bp);
    let width = aligned_width(st, closed);
    let Some(inside) = (closed && st.align != StrokeAlign::Center).then_some(st.align == StrokeAlign::Inside) else {
        return hit_outline(st, bp, width, |outline| outline.hit(|path| segment_meets_outline(path, probe)));
    };
    hit_outline(st, bp, width, |outline| {
        let untrimmed = outline.untrimmed.as_ref()?;
        if !probe_bounds(untrimmed).overlaps(probe.bounding_box()) || !segment_meets_outline(untrimmed, probe) {
            return None;
        }
        let (parts, mut touches) = probe_on_side(probe, bp, rule, inside);
        touches.extend(ends_at_side(probe, bp, rule, inside));
        outline.hit(|path| {
            let bounds = probe_bounds(path);
            parts.iter().any(|part| bounds.overlaps(part.bounding_box()) && segment_meets_outline(path, *part))
                || touches.iter().any(|p| bounds.contains(*p) && paints_near(path, *p, PROBE_TOL))
        })
    })
}

/// Tolerance for a crossing probe endpoint or an aligned span on a boundary.
pub(crate) const PROBE_TOL: f64 = 1e-6;

/// The ends of `probe` within [`PROBE_TOL`] of an edge where the side `inside` or outside the fill of `path`
/// with `rule` starts. [`probe_on_side`] gives only the points between them.
pub(crate) fn ends_at_side(probe: Line, path: &BezPath, rule: FillRule, inside: bool) -> impl Iterator<Item = Point> {
    [probe.p0, probe.p1].into_iter().filter(move |&p| {
        fill_edges(path).any(|edge| edge.nearest(p, 1e-9).distance_sq <= PROBE_TOL * PROBE_TOL)
            && (0..8_i32).any(|k| {
                let off = Vec2::from_angle(f64::from(k) * std::f64::consts::FRAC_PI_4) * (2.0 * PROBE_TOL);
                fill_contains(path, rule, p + off) == inside
            })
    })
}

/// Bounds with room for endpoint tolerance and the intersection solver's parameter slack.
fn probe_bounds(path: &BezPath) -> Rect {
    let bounds = path.control_box();
    let pad = PROBE_TOL + 1e-8 * bounds.width().max(bounds.height());
    bounds.inflate(pad, pad)
}

/// Hit a filled outline along `probe`, whether the segment starts inside or reaches its boundary.
pub(crate) fn segment_meets_outline(path: &BezPath, probe: Line) -> bool {
    fill_contains(path, FillRule::NonZero, probe.p0)
        || path.segments().any(|seg| !seg.intersect_line(probe).is_empty())
        || stroke_contains(path, 0.0, PROBE_TOL, probe.p0)
        || stroke_contains(path, 0.0, PROBE_TOL, probe.p1)
}

/// The edges of the fill of `path`: its segments, and the line that closes the fill of each open
/// subpath, which is not one of them.
pub(crate) fn fill_edges(path: &BezPath) -> impl Iterator<Item = PathSeg> {
    let els = path.elements();
    let closing = subpaths(path).into_iter().filter(|(_, closed)| !closed).filter_map(move |(r, _)| {
        let (start, end) = (els[r.start].end_point()?, els[r.end - 1].end_point()?);
        Some(PathSeg::Line(Line::new(end, start)))
    });
    path.segments().chain(closing)
}

/// The winding number of a path's fill all along an unbounded line.
struct Windings {
    /// Each place where an edge of the fill goes from one side of the line to the other, in order: its
    /// position along the line, and the winding number just before it.
    crossings: Vec<(f64, i32)>,
}

impl Windings {
    /// The winding number along `line`, whose ends are at 0 and 1, of the fill with the edges `edges`
    /// ([`fill_edges`]). A point on the line always counts as on the same side of it, so two edges that
    /// meet there cross the line together once, or not at all.
    fn along(edges: &[PathSeg], line: Line) -> Self {
        #[cfg(test)]
        WINDING_EDGES.with(|looked_at| looked_at.set(looked_at.get() + edges.len()));
        let dir = line.p1 - line.p0;
        let side = |p: Point| dir.cross(p - line.p0);
        let mut crossings: Vec<(f64, i32)> = Vec::new();
        for edge in edges {
            // Between these turns the edge moves to one side only, so it crosses the line at most once.
            let mut turns = crate::reach::curve_tangent_extrema(*edge, Vec2::new(-dir.y, dir.x));
            if turns[0] > turns[1] {
                turns.swap(0, 1);
            }
            let (mut from, mut from_side) = (0.0, side(edge.start()));
            for (to, end) in turns.into_iter().flatten().map(|t| (t, edge.eval(t))).chain([(1.0, edge.end())]) {
                let to_side = side(end);
                if (from_side < 0.0) != (to_side < 0.0) {
                    let at = if let PathSeg::Line(_) = edge {
                        from_side / (from_side - to_side)
                    } else {
                        let (mut lo, mut hi) = (from, to);
                        for _ in 0..52 {
                            let mid = 0.5 * (lo + hi);
                            if (side(edge.eval(mid)) < 0.0) == (from_side < 0.0) { lo = mid } else { hi = mid }
                        }
                        hi
                    };
                    let t = (edge.eval(at) - line.p0).dot(dir) / dir.hypot2();
                    crossings.push((t, if from_side < 0.0 { 1 } else { -1 }));
                }
                (from, from_side) = (to, to_side);
            }
        }
        crossings.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        // The winding number at a point is the sum of the crossings past it.
        let mut winding = 0;
        for crossing in crossings.iter_mut().rev() {
            winding += crossing.1;
            crossing.1 = winding;
        }
        Self { crossings }
    }

    /// The winding number between crossing `k` and the one before it.
    fn before(&self, k: usize) -> i32 {
        self.crossings.get(k).map_or(0, |crossing| crossing.1)
    }

    /// The winding number at `t`.
    fn at(&self, t: f64) -> i32 {
        self.before(self.crossings.partition_point(|crossing| crossing.0 <= t))
    }

    /// The stretches between crossings that have a winding number `test` holds for, in order. Those no longer
    /// than `rounding` do not count: edges on top of each other can cross the line that far apart.
    fn stretches(&self, rounding: f64, test: impl Fn(i32) -> bool) -> Vec<(f64, f64)> {
        #[cfg(test)]
        WINDING_STRETCHES.with(|looked_at| looked_at.set(looked_at.get() + self.crossings.len() + 1));
        let starts = std::iter::once(f64::NEG_INFINITY).chain(self.crossings.iter().map(|crossing| crossing.0));
        let ends = self.crossings.iter().map(|crossing| crossing.0).chain(std::iter::once(f64::INFINITY));
        let stretches = starts.zip(ends).enumerate();
        stretches.filter(|(k, (start, end))| end - start > rounding && test(self.before(*k))).map(|(_, stretch)| stretch).collect()
    }
}

/// The parts of `probe` that are inside (`inside`) or outside the fill of `path` with `rule`, in order. A part
/// within [`PROBE_TOL`] of an edge of the fill that this side starts at counts too, as far as that edge runs
/// beside it. A strip of the side that lies between `probe` and the lines [`PROBE_TOL`] from it does not count,
/// since nothing painted there can be seen. The points are those between the ends of `probe` that are in none of
/// the parts, where it only touches the side, such as at a corner of the fill.
/// The winding calculation scans the fill edges up to three times.
pub(crate) fn probe_on_side(probe: Line, path: &BezPath, rule: FillRule, inside: bool) -> (Vec<Line>, Vec<Point>) {
    #[cfg(test)]
    PROBE_SPLITS.with(|splits| splits.set(splits.get() + 1));
    let dir = probe.p1 - probe.p0;
    let len = dir.hypot();
    if len.is_nan() || len <= 0.0 {
        return (Vec::new(), Vec::new());
    }
    let on_side = |winding: i32| {
        let filled = match rule {
            FillRule::NonZero => winding != 0,
            FillRule::EvenOdd => winding % 2 != 0,
        };
        filled == inside
    };
    let edges: Vec<PathSeg> = fill_edges(path).collect();
    let windings = Windings::along(&edges, probe);
    // Beside the probe on both sides: where it only touches the side, or runs along an edge of it.
    let beside = LazyCell::new(|| {
        let off = Vec2::new(-dir.y, dir.x) * (PROBE_TOL / len);
        [off, -off].map(|off| Windings::along(&edges, Line::new(probe.p0 + off, probe.p1 + off)))
    });
    // Between these cuts the probe stays on one side of the path.
    let mut cuts = vec![0.0, 1.0];
    cuts.extend(edges.iter().flat_map(|seg| seg.intersect_line(probe)).map(|hit| hit.line_t.clamp(0.0, 1.0)));
    cuts.extend(windings.crossings.iter().map(|crossing| crossing.0).filter(|t| (0.0..=1.0).contains(t)));
    // A curve can touch the probe where it turns without an intersection that the solver finds.
    let turns = |edge: &PathSeg| {
        let edge = *edge;
        crate::reach::curve_tangent_extrema(edge, Vec2::new(-dir.y, dir.x)).into_iter().flatten().map(move |t| edge.eval(t) - probe.p0)
    };
    let touching = edges.iter().flat_map(turns).filter(|v| dir.cross(*v).abs() <= PROBE_TOL * len);
    cuts.extend(touching.map(|v| v.dot(dir) / dir.hypot2()).filter(|t| (0.0..=1.0).contains(t)));
    cuts.sort_unstable_by(f64::total_cmp);
    // Edges that cross the probe at one point can differ there by rounding.
    let rounding = (1e-9 + 1e-12 * (probe.p0.to_vec2().hypot() + probe.p1.to_vec2().hypot())) / len;
    cuts.dedup_by(|t, before| *t - *before <= rounding);
    // A probe no longer than that still runs from one end to the other.
    if cuts.len() == 1 {
        cuts.push(1.0);
    }
    // A corner of the side reaches a line beside the probe this near, unless it is almost along the probe.
    let around = 1e3 * PROBE_TOL / len;
    let near = LazyCell::new(|| beside.each_ref().map(|along| along.stretches(rounding, on_side)));
    let mut spans: Vec<(f64, f64)> = Vec::new();
    for t in cuts.windows(2) {
        let (start, end) = (t[0], t[1]);
        let mid = 0.5 * (start + end);
        let mut parts: Vec<(f64, f64)> = Vec::new();
        if on_side(windings.at(mid)) {
            parts.push((start, end));
        } else {
            // An edge beside the probe can start and end between two cuts, so only what is along it counts.
            for stretches in near.iter() {
                let first = stretches.partition_point(|stretch| stretch.1 <= start);
                for stretch in stretches[first..].iter().take_while(|stretch| stretch.0 < end) {
                    let part = (stretch.0.max(start), stretch.1.min(end));
                    // Short stretches near interior cuts can come from crossings or touches.
                    let apart = (start <= 0.0 || part.0 - start > around) && (end >= 1.0 || end - part.1 > around);
                    if apart || part.1 - part.0 > around || (part.0..=part.1).contains(&mid) {
                        parts.push(part);
                    }
                }
            }
            parts.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        }
        for part in parts {
            match spans.last_mut() {
                Some(last) if part.0 <= last.1 => last.1 = last.1.max(part.1),
                _ => spans.push(part),
            }
        }
    }
    let touches = |t: f64| {
        let next = spans.partition_point(|span| span.1 < t);
        spans.get(next).is_none_or(|span| t < span.0)
            && near.iter().any(|stretches| {
                let next = stretches.partition_point(|stretch| stretch.1 <= t - around);
                stretches.get(next).is_some_and(|stretch| stretch.0 <= t + around)
            })
    };
    let points = cuts.iter().filter(|t| **t > 0.0 && **t < 1.0 && touches(**t)).map(|t| probe.eval(*t)).collect();
    let parts = spans.iter().map(|(t0, t1)| probe.subsegment(*t0..*t1)).filter(|span| span.p0 != span.p1).collect();
    (parts, points)
}

/// The outlines and input key for a stroke probed on this thread.
struct HitOutline {
    /// The path, stroke layer, effective width, and trimming key.
    key: (BezPath, StrokeLayer, f64, u64),
    /// The trimmed body, when it may affect a hit.
    trimmed: Option<BezPath>,
    /// The untrimmed body, kept with the trimmed one.
    untrimmed: Option<BezPath>,
    /// The filled arrowhead outlines.
    heads: Vec<BezPath>,
}

impl HitOutline {
    /// The number of path elements retained by the key and all its outlines.
    fn elements(&self) -> usize {
        self.trimmed.iter().chain(&self.untrimmed).chain(&self.heads).map(|path| path.elements().len()).sum::<usize>() + self.key.0.elements().len()
    }

    /// Keep the existing tester unless the probe lands only in a removed lobe, where the
    /// arrowheads alone can still paint.
    fn hit(&self, hits: impl Fn(&BezPath) -> bool) -> Option<bool> {
        if hits(self.trimmed.as_ref()?) || !hits(self.untrimmed.as_ref()?) {
            return None;
        }
        Some(self.heads.iter().any(hits))
    }
}

/// The number of recently probed strokes to keep on each thread.
const HIT_OUTLINE_LIMIT: usize = 32;

/// The number of recently probed corners to keep on each thread: enough for the sides of a marquee and
/// their ends to probe different corners.
const CORNER_OUTLINE_LIMIT: usize = 256;

/// The path elements kept per thread, unless the newest entry alone exceeds this limit.
pub(super) const HIT_OUTLINE_ELEMENT_LIMIT: usize = 65_536;

thread_local! {
    /// Reuses stroke geometry across point and segment probes, most recently probed first.
    static HIT_OUTLINE: RefCell<Vec<HitOutline>> = const { RefCell::new(Vec::new()) };

    /// The number of misses in this thread's hit outline memo.
    #[cfg(test)]
    pub(super) static HIT_OUTLINE_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };

    /// How many probes [`probe_on_side`] split on this thread.
    #[cfg(test)]
    pub(crate) static PROBE_SPLITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };

    /// How many edges of fills [`Windings::along`] looked at on this thread.
    #[cfg(test)]
    pub(crate) static WINDING_EDGES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };

    /// How many stretches between crossings [`Windings::stretches`] looked at on this thread.
    #[cfg(test)]
    pub(crate) static WINDING_STRETCHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The boundary of the area `outline` fills with the non-zero rule, without the edges that cancel
/// out inside it (such as a spoke where two curves of a trimmed outline meet). `outline` itself
/// when the area is too complex to unite.
fn filled_boundary(outline: BezPath) -> BezPath {
    let region = craft_pathops::stroke_region(std::slice::from_ref(&outline));
    let path = if region.is_empty() { outline } else { region.to_bezpath() };
    // A line that turns straight back over the line before it encloses nothing: it is such an edge,
    // and probes along it would hit paint that is not there.
    let mut kept: Vec<PathEl> = Vec::with_capacity(path.elements().len());
    for &el in path.elements() {
        if let PathEl::LineTo(c) = el
            && let [.., before, PathEl::LineTo(b)] = kept[..]
            && let Some(a) = before.end_point()
        {
            let ab = b - a;
            let len = ab.hypot();
            if len > 0.0 && (ab.cross(c - a) / len).abs() <= 1e-6 && (c - b).dot(ab) < 0.0 {
                kept.pop();
                if (c - a).hypot() > 1e-9 {
                    kept.push(PathEl::LineTo(c));
                }
                continue;
            }
        }
        kept.push(el);
    }
    BezPath::from_vec(kept)
}

/// Reuse recent hit outlines, building both boundaries only for a stroke with inner lobes.
fn hit_outline(st: &StrokeLayer, bp: &BezPath, width: f64, probe: impl FnOnce(&HitOutline) -> Option<bool>) -> Option<bool> {
    let trim = trim_key();
    HIT_OUTLINE.with(|memo| {
        let mut memo = memo.borrow_mut();
        if let Some(index) = memo.iter().position(|entry| {
            let (path, layer, weight, trim_at_build) = &entry.key;
            *trim_at_build == trim && *weight == width && layer == st && path.elements() == bp.elements()
        }) {
            memo[..=index].rotate_right(1);
        } else {
            #[cfg(test)]
            HIT_OUTLINE_BUILDS.with(|builds| builds.set(builds.get() + 1));
            let pieces = stroke_pieces(bp, st);
            let trimmed = lobe_outline(&pieces.line, st, width, OUTLINE_TOL).map(filled_boundary);
            let untrimmed = trimmed.is_some().then(|| filled_boundary(line_outline_untrimmed(&pieces.line, st, width, OUTLINE_TOL)));
            let entry = HitOutline {
                key: (bp.clone(), st.clone(), width, trim),
                trimmed,
                untrimmed,
                heads: pieces.heads.iter().map(|head| crate::hit::close_open_subpaths(&head.outline).into_owned()).collect(),
            };
            keep_recent(&mut memo, entry, HIT_OUTLINE_LIMIT, HitOutline::elements);
        }
        probe(memo.first()?)
    })
}

/// Put `entry` first in `memo` and drop the oldest entries past `limit` or past
/// [`HIT_OUTLINE_ELEMENT_LIMIT`] of what `elements` counts.
pub(super) fn keep_recent<T>(memo: &mut Vec<T>, entry: T, limit: usize, elements: impl Fn(&T) -> usize) {
    let mut total = elements(&entry);
    let kept = memo
        .iter()
        .take(limit - 1)
        .take_while(|older| {
            total += elements(older);
            total <= HIT_OUTLINE_ELEMENT_LIMIT
        })
        .count();
    memo.truncate(kept);
    memo.insert(0, entry);
}

/// How far an outline made at tolerance `tol` can lie inside the exact edge of its stroke: the curve
/// is flattened and its side is fitted, each within `tol`.
fn outline_slack(tol: f64) -> f64 {
    2.0 * tol
}

/// The tolerance at which a stroke `width` wide is flattened for the canvas at 100%, on a display
/// with one pixel for each point. Strokes narrower than a pixel are flattened more finely, and with
/// trimming on ([`trims_inner_lobes`]) no stroke is flattened more coarsely than [`OUTLINE_TOL`].
fn canvas_tol(width: f64) -> f64 {
    let tol = if width < 1.0 { (width / 32.0).max(1e-4) } else { 0.25 };
    if trims_inner_lobes() { tol.min(OUTLINE_TOL) } else { tol }
}

/// A corner of a subpath with the segments that meet there, or both corners of a closed subpath of two.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Corner {
    /// Where a closed subpath of one curve closes.
    Loop(PathSeg),
    /// Both ends of the two segments of a closed subpath.
    Both([PathSeg; 2]),
    /// Where the first segment ends and the second starts: `at` is the fraction of their subpath's length
    /// there and that length (`closed`: a closed subpath, whose last corner is at 1), for the outline at
    /// [`OUTLINE_TOL`] and the one at [`canvas_tol`].
    Joint { segs: [PathSeg; 2], at: [(f64, f64); 2], closed: bool },
}

/// Does `seg`, part of a path whose stroke reaches `half` from it at full width, draw a line of its own
/// at [`canvas_tol`]? One that ends where it starts can flatten to a point.
pub(crate) fn flattens_to_a_line(seg: &PathSeg, half: f64) -> bool {
    flatten(std::slice::from_ref(seg), false, canvas_tol(2.0 * half)).pts.len() > 1
}

/// Where each of the segments `segs` of a subpath (`closed`: a closed one) starts in the outlines of
/// [`CornerOutline`], the written one first: fractions of the length of the flattened subpath, and that
/// length. `profile` is the width profile of `st`, which reaches `half` from the subpath at full width.
pub(crate) fn flattened_starts(st: &StrokeLayer, profile: &WidthProfile, segs: &[PathSeg], (closed, half): (bool, f64)) -> [(Vec<f64>, f64); 2] {
    let width = 2.0 * half;
    [OUTLINE_TOL, canvas_tol(width)].map(|tol| starts_along(segs, closed, width, profile, st, tol))
}

impl Corner {
    /// The corner's point, or the points of [`Self::Both`].
    fn points(&self) -> [Point; 2] {
        match self {
            Self::Loop(seg) | Self::Joint { segs: [_, seg], .. } => [seg.start(); 2],
            Self::Both(segs) => segs.map(|seg| seg.start()),
        }
    }

    /// The outline at `tol` of what `st`, a stroke with a width profile, paints `width` wide along the
    /// segments of this corner: without its dashes and caps, before an aligned stroke is kept on its
    /// side, and with the inner lobes of tight turns, which [`trimmed_stroke_hit`] takes out.
    fn outline(&self, st: &StrokeLayer, width: f64, profile: &WidthProfile, tol: f64) -> BezPath {
        let closed = |segs: &[PathSeg]| {
            let start = segs.first().map(|seg| PathEl::MoveTo(seg.start()));
            let line = BezPath::from_vec(start.into_iter().chain(segs.iter().map(PathSeg::as_path_el)).chain([PathEl::ClosePath]).collect());
            width_outline_untrimmed(&line, width, profile, st, tol)
        };
        match *self {
            Self::Loop(seg) => closed(&[seg]),
            Self::Both(segs) => closed(&segs),
            Self::Joint { segs, at: [written, drawn], closed } => {
                let at = if tol == OUTLINE_TOL { written } else { drawn };
                corner_outline(segs, at, closed, width, profile, st, tol)
            }
        }
    }
}

/// The outlines that show what a stroke with a width profile paints at a corner. The inner side of
/// the corner joins the widths of the two ends that meet there in one of two ways: they meet on the
/// line that halves the corner, or both run on through the corner, which paints more. They always run on
/// where the width steps. Elsewhere it depends on how long the flattened pieces beside the corner are,
/// and so on the tolerance.
struct CornerOutline {
    /// The corner, how far the stroke reaches from it at full width, the stroke layer and the trimming key.
    key: (Corner, f64, StrokeLayer, u64),
    /// The outline at [`OUTLINE_TOL`], as strokes are written.
    written: BezPath,
    /// The outline at [`canvas_tol`] and that tolerance, when it is another one.
    drawn: Option<(BezPath, f64)>,
}

impl CornerOutline {
    /// The number of path elements and profile points retained by the key and the outlines.
    fn elements(&self) -> usize {
        self.written.elements().len()
            + self.drawn.as_ref().map_or(0, |(body, _)| body.elements().len())
            + self.key.2.profile.as_ref().map_or(0, |profile| profile.points.len())
    }

    /// Does the outline of the canvas paint within `tol` of `p`? It counts as wide as the exact edge
    /// ([`outline_slack`]).
    fn drawn_near(&self, p: Point, tol: f64) -> bool {
        self.drawn.as_ref().is_none_or(|(body, drawn_tol)| paints_near(body, p, tol + outline_slack(*drawn_tol)))
    }
}

/// Is `p` in the filled `outline` or within `tol` of its edge?
pub(crate) fn paints_near(outline: &BezPath, p: Point, tol: f64) -> bool {
    fill_contains(outline, FillRule::NonZero, p) || stroke_contains(outline, 0.0, tol, p)
}

thread_local! {
    /// The outlines of recently probed corners, most recently probed first.
    static CORNER_OUTLINE: RefCell<Vec<CornerOutline>> = const { RefCell::new(Vec::new()) };
}

/// Run `probe` on the outlines of what `st`, a stroke with a width profile that reaches `half` from its
/// path at full width, paints at `corner` ([`Corner::outline`]).
fn with_corner_outline<R>(st: &StrokeLayer, (corner, half): (&Corner, f64), probe: impl FnOnce(&CornerOutline) -> R) -> Option<R> {
    let trim = trim_key();
    CORNER_OUTLINE.with_borrow_mut(|memo| {
        let kept = memo.iter().position(|entry| {
            let (at, reach, layer, trim_at_build) = &entry.key;
            *trim_at_build == trim && at == corner && reach.to_bits() == half.to_bits() && layer == st
        });
        if let Some(index) = kept {
            memo[..=index].rotate_right(1);
        } else {
            let profile = st.profile.as_ref()?;
            let width = 2.0 * half;
            let tol = canvas_tol(width);
            let entry = CornerOutline {
                key: (*corner, half, st.clone(), trim),
                written: corner.outline(st, width, profile, OUTLINE_TOL),
                drawn: (tol != OUTLINE_TOL).then(|| (corner.outline(st, width, profile, tol), tol)),
            };
            keep_recent(memo, entry, CORNER_OUTLINE_LIMIT, CornerOutline::elements);
        }
        Some(probe(memo.first()?))
    })
}

/// Does `st`, a stroke with a width profile, paint within `tol` of `p` in both outlines of
/// a corner ([`CornerOutline`]), given with how far the stroke reaches from its path at full width? An
/// aligned stroke counts on both sides of the path. The caller asks this only where the profile's exact
/// width at the nearest point of a segment does not tell.
pub(crate) fn corner_outline_hit(st: &StrokeLayer, corner: (&Corner, f64), p: Point, tol: f64) -> bool {
    with_corner_outline(st, corner, |outline| paints_near(&outline.written, p, tol + outline_slack(OUTLINE_TOL)) && outline.drawn_near(p, tol))
        .unwrap_or(false)
}

/// Does the stroke of [`corner_outline_hit`], which reaches `half` from its path at full width, paint
/// along part of `probe` where `at_corner` holds? For
/// an aligned stroke `side` is the whole path, its fill rule and whether the stroke paints inside it.
pub(crate) fn corner_outline_hit_segment(
    st: &StrokeLayer,
    (corner, half): (&Corner, f64),
    probe: Line,
    side: Option<(&BezPath, FillRule, bool)>,
    at_corner: impl Fn(Point) -> bool,
) -> bool {
    with_corner_outline(st, (corner, half), |outline| {
        if !probe_bounds(&outline.written).overlaps(probe.bounding_box()) {
            return false;
        }
        // Between these cuts the probe stays in or out of each outline and on one side of the path.
        // It is nearest to the canvas's round join where it is nearest to the corner.
        let crossings = |s: PathSeg| s.intersect_line(probe).into_iter().map(|x| x.line_t.clamp(0.0, 1.0));
        let [first, second] = corner.points().map(|at| probe.nearest(at, 1e-9).t);
        let mut cuts = vec![0.0, 1.0, first, second];
        cuts.extend(outline.written.segments().flat_map(crossings));
        if let Some((body, _)) = &outline.drawn {
            cuts.extend(body.segments().flat_map(crossings));
        }
        if let Some((path, ..)) = side {
            cuts.extend(fill_edges(path).flat_map(crossings));
        }
        cuts.sort_unstable_by(f64::total_cmp);
        cuts.windows(2).filter(|t| t[1] - t[0] > 1e-9).any(|t| {
            let mid = 0.5 * (t[0] + t[1]);
            let at = probe.eval(mid);
            fill_contains(&outline.written, FillRule::NonZero, at)
                && side.is_none_or(|(path, rule, inside)| fill_contains(path, rule, at) == inside)
                && [t[0], mid, t[1]].into_iter().map(|t| probe.eval(t)).any(|p| at_corner(p) && outline.drawn_near(p, 0.0))
        })
    })
    .unwrap_or(false)
}

/// How a writer draws stroke `st` along `bp` (fill rule `rule`, brushes aside).
/// A filled stroke uses the same clean region as [`try_outline_region`] ([`written_region`]).
/// Otherwise it uses the line's own outline and each arrowhead, clipped to its side.
pub fn for_writer(bp: &BezPath, rule: FillRule, st: &StrokeLayer) -> Written {
    let trim = trims_inner_lobes();
    if is_plain(st) && !trim {
        return Written { shape: WrittenShape::Stroke { width: st.width }, side: None };
    }
    let closed = is_closed(bp);
    let side = (st.align != StrokeAlign::Center && closed).then_some(st.align);
    let width = aligned_width(st, closed);
    let pieces = stroke_pieces(bp, st);
    // Width profiles already need a fill. A removed lobe also requires a fill.
    let trimmed = if trim && st.profile.is_none() { lobe_outline(&pieces.line, st, width, OUTLINE_TOL) } else { None };
    if trimmed.is_none() && !needs_outline(&pieces, st) {
        return Written { shape: WrittenShape::Stroke { width }, side };
    }
    if let Some(region) = written_region(&PathData::from_bezpath(bp), rule, st) {
        return Written { shape: WrittenShape::Fill(vec![region.to_bezpath()]), side: None };
    }
    let line = trimmed.unwrap_or_else(|| line_outline(&pieces.line, st, width, OUTLINE_TOL));
    let mut fills = vec![line];
    fills.extend(pieces.heads.into_iter().map(|head| head.outline));
    fills.retain(|fill| !fill.elements().is_empty());
    Written { shape: WrittenShape::Fill(fills), side }
}

impl Written {
    /// Bounds of what is drawn before the alignment clip, for a path with bounds `path_bounds`
    /// (covers miter spikes and projecting caps).
    pub fn reach(&self, st: &StrokeLayer, path_bounds: Rect) -> Rect {
        match &self.shape {
            WrittenShape::Stroke { width } => {
                let miter = if st.join == LineJoin::Miter { st.miter_limit.max(1.0) } else { 1.0 };
                let cap = if st.cap == LineCap::Square { std::f64::consts::SQRT_2 } else { 1.0 };
                let r = width / 2.0 * miter.max(cap);
                path_bounds.inflate(r, r)
            }
            WrittenShape::Fill(fills) => fills.iter().map(Shape::bounding_box).fold(path_bounds, |a, b| a.union(b)),
        }
    }

    /// The stroke for PDF and PostScript, whose stroke operators paint a subpath that never leaves
    /// its first point only with round caps (ISO 32000-1, 8.5.3.2): one that would lose the square
    /// dot of a projecting cap there is its filled outline. With `all_dots`, for a file that can't
    /// hold the stroke of a path all in one point, so is one with the round dot of such a path.
    /// Dashed strokes have no dots there on the canvas either ([`line_outline`]). `bp` and `st` are
    /// those given to [`for_writer`].
    pub fn with_dots(self, bp: &BezPath, st: &StrokeLayer, all_dots: bool) -> Self {
        let dashed = st.dash.as_ref().is_some_and(|d| d.is_dashed());
        let lost = match st.cap {
            LineCap::Butt => false,
            LineCap::Round => all_dots,
            LineCap::Square => all_dots || !point_dots(bp).is_empty(),
        };
        match self.shape {
            WrittenShape::Stroke { width } if lost && !dashed => {
                Self { shape: WrittenShape::Fill(vec![line_outline(bp, st, width, OUTLINE_TOL)]), ..self }
            }
            _ => self,
        }
    }
}

/// `path` and `st` as large as `placed` draws them, and what takes that size back to their own
/// space. `None` where `placed` doesn't enlarge them.
pub(super) fn enlarged(path: &BezPath, st: &StrokeLayer, placed: Affine) -> Option<(BezPath, StrokeLayer, Affine)> {
    let k = max_stretch(placed);
    if !(k > 1.0 && k.is_finite()) {
        return None;
    }
    // A head at the least weight ([`StrokeLayer::arrow_weight`]) is that size before it is enlarged.
    let head = |end: bool, scale: f64| {
        let (weight, least) = (st.width * scale / 100.0, st.arrow_weight(end));
        let raised = 100.0 * least / st.width;
        if least > weight && raised.is_finite() { raised } else { scale }
    };
    let arrow_scale = (head(false, st.arrow_scale.0), head(true, st.arrow_scale.1));
    // Dashes too short to draw at their own size stay a solid line.
    let dash = st.dash.clone().filter(Dash::is_drawn);
    let mut st = StrokeLayer { width: st.width * k, arrow_scale, dash, ..st.clone() };
    if let Some(dash) = &mut st.dash {
        dash.scale(k);
    }
    Some((Affine::scale(k) * path, st, Affine::scale(k.recip())))
}

/// [`enlarged`] of `path`, which is left as it is where `placed` doesn't enlarge it.
fn enlarged_data(path: &PathData, st: &StrokeLayer, placed: Affine) -> Option<(BezPath, StrokeLayer, Affine)> {
    (max_stretch(placed) > 1.0).then(|| enlarged(&path.to_bezpath(), st, placed)).flatten()
}

/// [`for_writer`] for a stroke the writer draws under `placed`: its outlines are as close to the
/// stroke there as other outlines are, however much `placed` enlarges them.
pub fn for_writer_placed(bp: &BezPath, rule: FillRule, st: &StrokeLayer, placed: Affine) -> Written {
    let Some((path, large, back)) = enlarged(bp, st, placed) else { return for_writer(bp, rule, st) };
    let mut written = for_writer(&path, rule, &large);
    match &mut written.shape {
        WrittenShape::Stroke { width } => *width *= st.width / large.width,
        WrittenShape::Fill(fills) => fills.iter_mut().for_each(|fill| fill.apply_affine(back)),
    }
    written
}

/// [`outline_region`] for a stroke that `placed` places: as close to the stroke there as other
/// outlines are, however much `placed` enlarges it.
pub fn outline_region_placed(path: &PathData, rule: FillRule, st: &StrokeLayer, placed: Affine) -> PathData {
    match enlarged_data(path, st, placed) {
        Some((large, st, back)) => outline_region(&PathData::from_bezpath(&large), rule, &st).transformed(back),
        None => outline_region(path, rule, st),
    }
}

/// [`contour_region`] for a stroke that `placed` places, as [`outline_region_placed`] makes it.
pub fn contour_region_placed(path: &PathData, rule: FillRule, st: &StrokeLayer, placed: Affine) -> Result<PathData, PathOpsError> {
    match enlarged_data(path, st, placed) {
        Some((large, st, back)) => contour_region(&PathData::from_bezpath(&large), rule, &st, 0.0).map(|region| region.transformed(back)),
        None => contour_region(path, rule, st, 0.0),
    }
}

/// The area stroke `st` paints along `path` (fill rule `rule`) as one clean path, as on the
/// canvas: the line (width profile, dashes, caps, joins) united with the arrowheads, and kept
/// inside or outside a closed path for inside or outside alignment. Brushes are not drawn.
/// Clean the body and each arrowhead as separate parts, then unite the parts that could be cleaned.
/// If the trimmed body cannot be cleaned, united or clipped, retry with the untrimmed stroke.
/// If a piece of the body cannot be cleaned in the fallback, drop the entire body. If uniting the
/// body with the arrowheads fails, return the body alone. A failed alignment leaves an empty outline.
/// [`try_outline_region`] reports these failures instead.
pub fn outline_region(path: &PathData, rule: FillRule, st: &StrokeLayer) -> PathData {
    region_by(path, rule, st, trims_inner_lobes(), true, &clean, &clip_region).map(|(region, _)| region).unwrap_or_default()
}

/// [`outline_region`] with the inner lobes of tight turns kept, including for width profiles,
/// regardless of [`super::trims_inner_lobes`]. Use for geometry a file defines, such as arrowhead art.
pub fn outline_region_untrimmed(path: &PathData, rule: FillRule, st: &StrokeLayer) -> PathData {
    region_by(path, rule, st, false, true, &clean, &clip_region).map(|(region, _)| region).unwrap_or_default()
}

/// A path operation failed, cleanup erased a nonempty piece of a cut outline, or a union of nonempty regions came back empty.
/// A whole stroke that cleans to nothing paints no area and yields an empty path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooComplex;

/// The same stroke area as [`outline_region`], with an error if cleanup or a path operation fails and the outline
/// cannot be completed. A stroke that paints no area returns an empty path.
pub fn try_outline_region(path: &PathData, rule: FillRule, st: &StrokeLayer) -> Result<PathData, TooComplex> {
    region_by(path, rule, st, trims_inner_lobes(), false, &clean, &clip_region).map(|(region, _)| region)
}

/// [`try_outline_region`] for a stroke that `placed` places, as close to the stroke there as
/// [`outline_region_placed`] makes it. Of a stroke without a width profile, the inner lobes that it loses at
/// its own size are trimmed.
pub fn try_outline_region_placed(path: &PathData, rule: FillRule, st: &StrokeLayer, placed: Affine) -> Result<PathData, TooComplex> {
    let Some((large, st, back)) = enlarged_data(path, st, placed) else { return try_outline_region(path, rule, st) };
    let region = with_enlarged_lobe_cutoff(max_stretch(placed), || try_outline_region(&PathData::from_bezpath(&large), rule, &st))?;
    Ok(region.transformed(back))
}

/// Apply the alignment Boolean, preserving the distinction between failure and an empty region.
fn clip_region(region: &PathData, path: &PathData, rule: FillRule, op: BoolOp) -> Result<PathData, PathOpsError> {
    craft_pathops::try_boolean(region, FillRule::NonZero, path, rule, op, DEFAULT_PRECISION)
}

/// [`clip_region`] that fails when precision cleanup removes a contour of the result.
fn checked_clip_region(region: &PathData, path: &PathData, rule: FillRule, op: BoolOp) -> Result<PathData, PathOpsError> {
    craft_pathops::try_boolean_checked(region, FillRule::NonZero, path, rule, op, DEFAULT_PRECISION)
}

/// The clean region a writer fills for stroke `st` along `path` (fill rule `rule`), already on its
/// side of an aligned stroke's path: [`try_outline_region`] when it keeps the line. `None` when the
/// line is lost, the outline fails, or the side Boolean drops a contour of the region; the writer
/// then draws the line's own outline clipped to its side.
pub fn written_region(path: &PathData, rule: FillRule, st: &StrokeLayer) -> Option<PathData> {
    match region_by(path, rule, st, trims_inner_lobes(), false, &clean, &checked_clip_region) {
        Ok((region, true)) => Some(region),
        _ => None,
    }
}

/// The outline behind [`outline_region`] (`allow_partial`) and [`try_outline_region`], with the
/// requested trimming, and whether its body survived. `clean` cleans one outline ([`clean`]) and
/// `clip` applies the alignment Boolean ([`clip_region`]). Report a fallback when retrying without
/// trimming preserves the body. An untrimmed body without a width profile whose cleanup fails or
/// returns an empty path is tried again as kurbo's compact outline, then as outlines of short runs
/// ([`line_outline_pieces`], [`united`]). If the compact outline cleans to nothing and the fallback
/// produces one piece, clean it as a whole outline.
fn region_by(
    path: &PathData,
    rule: FillRule,
    st: &StrokeLayer,
    trim: bool,
    allow_partial: bool,
    clean: &impl Fn(&BezPath) -> Result<PathData, TooComplex>,
    clip: &impl Fn(&PathData, &PathData, FillRule, BoolOp) -> Result<PathData, PathOpsError>,
) -> Result<(PathData, bool), TooComplex> {
    if !(st.width > 0.0 && st.width.is_finite()) || path.is_empty() {
        return Ok((PathData::default(), false));
    }
    let bez = path.to_bezpath();
    let closed = is_closed(&bez);
    let width = aligned_width(st, closed);
    let pieces = stroke_pieces(&bez, st);
    let keep = |result: Result<PathData, TooComplex>| if allow_partial { Ok(result.unwrap_or_default()) } else { result };
    // The whole region without trimming, when it is not empty, and whether it kept the body.
    let untrimmed = || match region_by(path, rule, st, false, allow_partial, clean, clip) {
        Ok((region, kept_body)) if !region.is_empty() => Some((region, kept_body)),
        _ => None,
    };
    let mut had_lobes = false;
    let stroker = |line: &BezPath, style: &kurbo::Stroke, tol| {
        let (outline, lobes) = expand_lobes(line, style, tol, trim);
        had_lobes = lobes;
        outline
    };
    let body = match &st.profile {
        Some(_) if st.profile_max() == 0.0 => BezPath::new(),
        Some(profile) => {
            let (outline, lobes) = profile_outline(&pieces.line, profile, st, width, OUTLINE_TOL, trim);
            had_lobes = lobes;
            outline
        }
        None => outline_by(stroker, &pieces.line, st, width, OUTLINE_TOL, trim),
    };
    let trimmed_lobes = trim && had_lobes;
    let mut region = clean(&body);
    let mut recovered_in_pieces = false;
    if !region.as_ref().is_ok_and(|r| !r.is_empty()) && st.profile.is_none() && !body.elements().is_empty() && !trimmed_lobes {
        let whole = region;
        // After a failed or empty cleanup, try kurbo's compact outline, which needs fewer points, keeps
        // the lobes of tight turns and leaves out a closed loop's inner contour when the stroke is wider
        // than the loop, then unite outlines of short runs.
        region = clean(&outline_by(plain_outline, &pieces.line, st, width, OUTLINE_TOL, false));
        if !region.as_ref().is_ok_and(|r| !r.is_empty())
            && let Some(runs) = line_outline_pieces(&pieces.line, st, width, OUTLINE_TOL, PIECE_SEGMENTS)
        {
            region = match runs.as_slice() {
                [run] if region.is_ok() => clean(run),
                _ => united(runs),
            };
            recovered_in_pieces = region.as_ref().is_ok_and(|r| !r.is_empty());
        }
        // If the fallbacks fail, keep a whole body that cleaned to nothing.
        region = region.or(whole);
    }
    let body_failed = !region.as_ref().is_ok_and(|r| !r.is_empty());
    let trimmed_body = trimmed_lobes && !body_failed;
    if trimmed_lobes
        && body_failed
        && let Some((untrimmed, kept_body)) = untrimmed()
    {
        if kept_body {
            note_lobe_fallback();
        }
        return Ok((untrimmed, kept_body));
    }
    let region = keep(region)?;
    let mut parts = Vec::new();
    for head in &pieces.heads {
        let head = keep(clean(&head.outline))?;
        if !head.is_empty() {
            parts.push(head);
        }
    }
    let region = if parts.is_empty() {
        region
    } else {
        let whole = if recovered_in_pieces {
            // Sweeping the whole recovered body could exceed the budget again.
            union_clean(parts, clean).and_then(|heads| unite_two(&region, &heads))
        } else {
            if !region.is_empty() {
                parts.push(region.clone());
            }
            union_clean(parts, clean)
        };
        match whole {
            Err(TooComplex) if trimmed_body => match untrimmed() {
                Some((untrimmed, true)) => {
                    note_lobe_fallback();
                    return Ok((untrimmed, true));
                }
                _ if allow_partial => region,
                _ => return Err(TooComplex),
            },
            Err(TooComplex) if allow_partial => region,
            whole => whole?,
        }
    };
    let kept_body = |region: &PathData| !body_failed && !region.is_empty();
    let op = match st.align {
        StrokeAlign::Inside if closed && !region.is_empty() => BoolOp::Intersect,
        StrokeAlign::Outside if closed && !region.is_empty() => BoolOp::Difference,
        _ => {
            if trimmed_body && !region.is_empty() {
                note_trimmed_outline();
            }
            let kept = kept_body(&region);
            return Ok((region, kept));
        }
    };
    let region = match clip(&region, path, rule, op) {
        Ok(region) => region,
        Err(_) if trimmed_body => {
            // The untrimmed stroke is returned even when it is empty, as the clipped result.
            if let Ok((untrimmed, kept)) = region_by(path, rule, st, false, allow_partial, clean, clip) {
                if kept {
                    note_lobe_fallback();
                }
                return Ok((untrimmed, kept));
            }
            return Err(TooComplex);
        }
        Err(_) => return Err(TooComplex),
    };
    if trimmed_body && !region.is_empty() {
        note_trimmed_outline();
    }
    let kept = kept_body(&region);
    Ok((region, kept))
}

/// The stroke region for contour sampling. Empty coverage succeeds, and incomplete geometry returns an error.
pub fn contour_region(path: &PathData, rule: FillRule, st: &StrokeLayer, min_width: f64) -> Result<PathData, PathOpsError> {
    if !(st.width > 0.0 && st.width.is_finite()) || path.is_empty() {
        return Ok(PathData::default());
    }
    let bp = path.to_bezpath();
    let closed = is_closed(&bp);
    let pieces = stroke_pieces(&bp, st);
    let width = aligned_width(st, closed).max(min_width);
    let body = try_tidy_contour_outline(line_outline(&pieces.line, st, width, OUTLINE_TOL)).or_else(|err| {
        if st.profile.is_some() {
            return Err(err);
        }
        try_tidy_contour_outline(outline_by(plain_outline, &pieces.line, st, width, OUTLINE_TOL, false))
    })?;
    let region = if pieces.heads.is_empty() {
        body
    } else {
        let parts: Vec<_> = std::iter::once(body).chain(pieces.heads.iter().map(|head| PathData::from_bezpath(&head.outline))).collect();
        let refs: Vec<_> = parts.iter().map(|part| (part, FillRule::NonZero)).collect();
        try_tidy_contour_outline(try_unite_all(&refs)?.to_bezpath())?
    };
    // Both alignment operations leave an empty stroke empty, regardless of the clip's complexity.
    if region.is_empty() {
        return Ok(region);
    }
    match alignment_clip(st.align, closed) {
        Some(op) => try_boolean(&region, FillRule::NonZero, path, rule, op, DEFAULT_PRECISION),
        None => Ok(region),
    }
}

/// Use the shared stroke refit, which removes surplus anchors and chooses the sweep axis.
fn try_tidy_contour_outline(outline: BezPath) -> Result<PathData, PathOpsError> {
    if outline.elements().is_empty() {
        return Ok(PathData::default());
    }
    // With one outline the cleanup can only fail as a whole. A fallible sweep is needed
    // when its empty result could also represent genuinely empty coverage.
    let region = stroke_region(std::slice::from_ref(&outline));
    if region.is_empty() {
        return try_unite_all(&[(&PathData::from_bezpath(&outline), FillRule::NonZero)]);
    }
    Ok(region)
}

fn alignment_clip(align: StrokeAlign, closed: bool) -> Option<BoolOp> {
    match align {
        StrokeAlign::Inside if closed => Some(BoolOp::Intersect),
        StrokeAlign::Outside if closed => Some(BoolOp::Difference),
        _ => None,
    }
}

/// Clean a single outline, using normalization to distinguish a sliver from a failed sweep.
fn clean(outline: &BezPath) -> Result<PathData, TooComplex> {
    if outline.elements().is_empty() {
        return Ok(PathData::default());
    }
    let region = kept_region(outline);
    if region.is_empty() {
        craft_pathops::try_normalize(&PathData::from_bezpath(outline), FillRule::NonZero).map_err(|_| TooComplex)?;
    }
    Ok(region)
}

/// Union clean, consistently wound regions in one sweep. Appending their contours into a
/// single operand ensures that the sweep either includes all of them or fails. `clean` cleans
/// the combined outline ([`clean`]).
fn union_clean(mut parts: Vec<PathData>, clean: &impl Fn(&BezPath) -> Result<PathData, TooComplex>) -> Result<PathData, TooComplex> {
    if parts.len() <= 1 {
        return Ok(parts.pop().unwrap_or_default());
    }
    let mut all = BezPath::new();
    for part in parts {
        all.extend(part.to_bezpath());
    }
    let region = clean(&all)?;
    if region.is_empty() {
        return Err(TooComplex);
    }
    Ok(region)
}

/// Minimum segments per run when [`outline_region`] falls back to [`line_outline_pieces`].
const PIECE_SEGMENTS: usize = 2;

/// The union of the filled outlines `pieces` (non-zero rule) as one clean path. Each piece is
/// cleaned on its own, then neighbors in the list are united in pairs, level by level. Skip outlines
/// with no elements. Fail if cleanup erases a piece with elements or if any cleanup or union errors.
pub(super) fn united(pieces: Vec<BezPath>) -> Result<PathData, TooComplex> {
    let cleaned = each(&pieces, |piece| {
        let region = clean(piece)?;
        if region.is_empty() && !piece.elements().is_empty() {
            return Err(TooComplex);
        }
        Ok(region)
    })?;
    let mut regions: Vec<PathData> = cleaned.into_iter().filter(|r| !r.is_empty()).collect();
    while regions.len() > 1 {
        let pairs: Vec<&[PathData]> = regions.chunks(2).collect();
        regions = each(&pairs, |pair| match pair {
            [a, b] => unite_two(a, b),
            [a] => Ok(a.clone()),
            _ => Ok(PathData::default()),
        })?;
    }
    Ok(regions.pop().unwrap_or_default())
}

/// The union of clean regions `a` and `b`. Only the contours of each whose bounds meet the other's
/// bounds are united; the rest cannot overlap the other region and are kept as they are. A hole
/// lies inside the bounds of the contour around it, so a hole that is united always goes with that
/// contour. A union error or an empty union of nonempty contours fails the operation.
pub(super) fn unite_two(a: &PathData, b: &PathData) -> Result<PathData, TooComplex> {
    let (Some(ba), Some(bb)) = (bounds(&a.subpaths), bounds(&b.subpaths)) else {
        return Ok(PathData::new(a.subpaths.iter().chain(&b.subpaths).cloned().collect()));
    };
    let meets = |sp: &SubPath, other: Rect| bounds(std::slice::from_ref(sp)).is_some_and(|h| h.overlaps(other));
    let (near_a, far_a): (Vec<SubPath>, Vec<SubPath>) = a.subpaths.iter().cloned().partition(|sp| meets(sp, bb));
    let (near_b, far_b): (Vec<SubPath>, Vec<SubPath>) = b.subpaths.iter().cloned().partition(|sp| meets(sp, ba));
    if near_a.is_empty() || near_b.is_empty() {
        return Ok(PathData::new(a.subpaths.iter().chain(&b.subpaths).cloned().collect()));
    }
    let near = craft_pathops::try_boolean(
        &PathData::new(near_a),
        FillRule::NonZero,
        &PathData::new(near_b),
        FillRule::NonZero,
        BoolOp::Union,
        craft_pathops::DEFAULT_PRECISION,
    )
    .map_err(|_| TooComplex)?;
    if near.is_empty() {
        return Err(TooComplex);
    }
    Ok(PathData::new(near.subpaths.into_iter().chain(far_a).chain(far_b).collect()))
}

/// The union of the Bézier bounding boxes of subpaths with segments. Returns `None` if every
/// subpath has no segments.
pub(super) fn bounds(subpaths: &[SubPath]) -> Option<Rect> {
    subpaths
        .iter()
        .filter(|sp| sp.segment_count() > 0)
        .map(|sp| PathData::new(vec![sp.clone()]).to_bezpath())
        .map(|bp| bp.bounding_box())
        .reduce(|r, b| r.union(b))
}

/// `f` of each of `items`, in order, spread over the available threads where there are threads.
fn each<T: Sync, U: Send>(items: &[T], f: impl Fn(&T) -> Result<U, TooComplex> + Sync) -> Result<Vec<U>, TooComplex> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let lookup = RegionLookup::capture();
        let available = crate::processors::usable_threads();
        let results = each_shared(items, &f, &lookup, || lookup.threads(available));
        lookup.count_made();
        results
    }
    #[cfg(target_arch = "wasm32")]
    {
        items.iter().map(f).collect()
    }
}

/// `f` of each of `items`, in order, on this thread and on others that `lookup` prepares. `threads` gives how
/// many threads may work now. It is asked again after each item that this thread has done, so more threads
/// join when the number grows. A panic in `f` fails the whole list like an error.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn each_shared<T: Sync, U: Send>(
    items: &[T],
    f: &(impl Fn(&T) -> Result<U, TooComplex> + Sync),
    lookup: &RegionLookup,
    threads: impl Fn() -> usize,
) -> Result<Vec<U>, TooComplex> {
    let (next, failed) = (AtomicUsize::new(0), AtomicBool::new(false));
    // What `f` makes of the next item, with the index of the item. None are left after a failure.
    let take = || {
        let i = next.fetch_add(1, Ordering::Relaxed);
        let item = items.get(i).filter(|_| !failed.load(Ordering::Relaxed))?;
        let result = catch_unwind(AssertUnwindSafe(|| f(item))).unwrap_or(Err(TooComplex));
        if result.is_err() {
            failed.store(true, Ordering::Relaxed);
        }
        Some(result.map(|result| (i, result)))
    };
    let mut results = std::thread::scope(|scope| -> Result<Vec<(usize, U)>, TooComplex> {
        let (mut helpers, mut done) = (vec![], vec![]);
        loop {
            while helpers.len() + 1 < threads().min(items.len()) && next.load(Ordering::Relaxed) + 1 < items.len() {
                let work = || lookup.run(|| std::iter::from_fn(take).collect::<Result<Vec<_>, _>>());
                // Where no more threads start, the ones that did do the rest.
                let Ok(helper) = std::thread::Builder::new().spawn_scoped(scope, work) else { break };
                helpers.push(helper);
            }
            let Some(result) = take() else { break };
            done.push(result?);
        }
        for helper in helpers {
            done.extend(helper.join().map_err(|_| TooComplex)??);
        }
        Ok(done)
    })?;
    results.sort_unstable_by_key(|(i, _)| *i);
    Ok(results.into_iter().map(|(_, result)| result).collect())
}

#[cfg(test)]
#[test]
fn rejected_trimmed_union_recovers_the_untrimmed_body() {
    use std::cell::Cell;

    use super::{with_lobe_fallback, with_trim_inner_lobes};
    use vectorcraft_color::{Color, Paint};

    let curve = kurbo::Arc::new(Point::ZERO, (30.0, 30.0), 0.0, 1.5 * std::f64::consts::PI, 0.0);
    let mut arc = BezPath::new();
    arc.move_to((30.0, 0.0));
    curve.to_cubic_beziers(OUTLINE_TOL, |a, b, c| arc.curve_to(a, b, c));
    let path = PathData::from_bezpath(&arc);
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 150.0);
    st.cap = LineCap::Butt;
    let lobe = Point::new(14.0, -14.0);
    let band = Point::new(-42.0, 42.0);
    let calls = Cell::new(0);
    let union = |part: &BezPath| {
        calls.set(calls.get() + 1);
        assert!(fill_contains(part, FillRule::NonZero, band));
        Ok(if fill_contains(part, FillRule::NonZero, lobe) { craft_pathops::stroke_region(std::slice::from_ref(part)) } else { PathData::default() })
    };
    let (outline, reported) = with_trim_inner_lobes(true, || {
        with_lobe_fallback(|| region_by(&path, FillRule::NonZero, &st, trims_inner_lobes(), true, &union, &clip_region))
    });
    let (region, kept_body) = outline.expect("the outline completes");
    assert_eq!(calls.get(), 2);
    assert!(kept_body && reported);
    let recovered = region.to_bezpath();
    assert!(fill_contains(&recovered, FillRule::NonZero, band));
    assert!(fill_contains(&recovered, FillRule::NonZero, lobe));
}

#[cfg(test)]
#[test]
fn a_trimmed_lobe_hit_needs_a_head_on_the_fill_side() {
    use super::with_trim_inner_lobes;
    use crate::{ArrowAlign, Arrowhead};
    use vectorcraft_color::{Color, Paint};

    let mut path = BezPath::new();
    path.move_to((30.0, 0.0));
    let arc = kurbo::Arc::new(Point::ZERO, (30.0, 30.0), 0.0, 1.5 * std::f64::consts::PI, 0.0);
    arc.to_cubic_beziers(OUTLINE_TOL, |a, b, c| path.curve_to(a, b, c));
    path.extend(Rect::new(1200.0, -214.0, 1600.0, 186.0).to_path(OUTLINE_TOL));
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 75.0);
    (st.cap, st.align, st.start_arrow, st.arrow_align) = (LineCap::Butt, StrokeAlign::Inside, Some(Arrowhead::Triangle), ArrowAlign::Extend);
    st.arrow_scale.0 = 100.0 * 20.0 / st.width;

    // The click lies in the removed lobe of radius 75 - 30. The 80 pt triangle has tip
    // (30, -40) and left edge 2x + y = 20, 2.2/sqrt(5) pt away. The closing chord x - y = 30
    // clips the nearest point. The nearest kept point is (50/3, -40/3), about 1.016 pt away.
    let p = Point::new(15.9, -14.0);
    with_trim_inner_lobes(true, || {
        assert_eq!(trimmed_stroke_hit(&st, &path, FillRule::NonZero, p, 1.0), Some(false));
        assert_eq!(trimmed_stroke_hit(&st, &path, FillRule::NonZero, p, 1.1), Some(true));
        // In the same lobe, 0.2/sqrt(2) pt past the chord and still 2.2/sqrt(5) pt from the uncut
        // head. The nearest kept point is the same corner, now sqrt(269)/15 pt away.
        let past_chord = Point::new(16.0, -14.2);
        assert_eq!(trimmed_stroke_hit(&st, &path, FillRule::NonZero, past_chord, 1.0), Some(false));
    });
}

/// If both body unions fail, the arrowhead survives without a kept-lobes report.
#[cfg(test)]
#[test]
fn arrowheads_alone_do_not_report_a_lobe_fallback() {
    use super::{loses_inner_lobe, with_lobe_fallback, with_trim_inner_lobes};
    use crate::{ArrowAlign, Arrowhead};
    use vectorcraft_color::{Color, Paint};

    let mut arc = BezPath::new();
    arc.move_to((30.0, 0.0));
    let curve = kurbo::Arc::new(Point::ZERO, (30.0, 30.0), 0.0, 1.5 * std::f64::consts::PI, 0.0);
    curve.to_cubic_beziers(OUTLINE_TOL, |a, b, c| arc.curve_to(a, b, c));
    let path = PathData::from_bezpath(&arc);
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 150.0);
    (st.cap, st.end_arrow, st.arrow_align) = (LineCap::Butt, Some(Arrowhead::Triangle), ArrowAlign::Extend);
    assert!(loses_inner_lobe(&path.to_bezpath(), &st));
    let pieces = stroke_pieces(&path.to_bezpath(), &st).heads;
    let [head] = pieces.as_slice() else { panic!("the fixture has one arrowhead") };
    let head_region = PathData::from_bezpath(&head.outline);
    assert!(!head_region.is_empty());
    let union = |part: &BezPath| Ok(if part.elements() == head.outline.elements() { head_region.clone() } else { PathData::default() });
    for trim in [false, true] {
        with_trim_inner_lobes(trim, || {
            let (outline, reported) =
                with_lobe_fallback(|| region_by(&path, FillRule::NonZero, &st, trims_inner_lobes(), true, &union, &clip_region));
            let (region, kept_body) = outline.expect("the outline completes");
            assert_eq!(region.to_bezpath().elements(), head_region.to_bezpath().elements());
            assert!(!kept_body);
            assert!(!reported);
        });
    }
}

#[cfg(test)]
#[test]
fn rejected_trimmed_union_keeps_the_body_after_an_arrowhead_only_retry() {
    use super::{with_lobe_fallback, with_trim_inner_lobes};
    use crate::{ArrowAlign, Arrowhead};
    use vectorcraft_color::{Color, Paint};

    let mut arc = BezPath::new();
    arc.move_to((30.0, 0.0));
    let curve = kurbo::Arc::new(Point::ZERO, (30.0, 30.0), 0.0, 1.5 * std::f64::consts::PI, 0.0);
    curve.to_cubic_beziers(OUTLINE_TOL, |a, b, c| arc.curve_to(a, b, c));
    let path = PathData::from_bezpath(&arc);
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 150.0);
    (st.cap, st.end_arrow, st.arrow_align) = (LineCap::Butt, Some(Arrowhead::Triangle), ArrowAlign::Extend);
    let bez = path.to_bezpath();
    let pieces = stroke_pieces(&bez, &st);
    let [head] = pieces.heads.as_slice() else { panic!("the fixture has one arrowhead") };
    let trimmed = lobe_outline(&pieces.line, &st, st.width, OUTLINE_TOL).expect("the fixture has an inner lobe");
    let trimmed_region = PathData::from_bezpath(&trimmed);
    let clean = |part: &BezPath| {
        Ok(if part.elements() == trimmed.elements() {
            trimmed_region.clone()
        } else if part.elements() == head.outline.elements() {
            PathData::from_bezpath(part)
        } else {
            PathData::default()
        })
    };

    with_trim_inner_lobes(true, || {
        let (outline, reported) = with_lobe_fallback(|| region_by(&path, FillRule::NonZero, &st, trims_inner_lobes(), true, &clean, &clip_region));
        let (region, kept_body) = outline.expect("the outline completes");
        assert_eq!(region.to_bezpath().elements(), trimmed_region.to_bezpath().elements());
        assert!(kept_body);
        assert!(!reported);

        let (outline, reported) = with_lobe_fallback(|| region_by(&path, FillRule::NonZero, &st, trims_inner_lobes(), false, &clean, &clip_region));
        assert!(matches!(outline, Err(TooComplex)));
        assert!(!reported);
    });
}

/// A failed alignment clip retries the body with its lobes, while an empty clip is final.
#[cfg(test)]
#[test]
fn alignment_clip_retries_only_on_failure() {
    use std::cell::Cell;

    use super::{loses_inner_lobe, with_lobe_fallback, with_trim_inner_lobes};
    use vectorcraft_color::{Color, Paint};

    let path = craft_geom::shapes::ellipse(Rect::new(-30.0, -30.0, 30.0, 30.0));
    let union = |part: &BezPath| Ok(PathData::from_bezpath(part));
    for align in [StrokeAlign::Inside, StrokeAlign::Outside] {
        let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 75.0);
        st.align = align;
        with_trim_inner_lobes(true, || {
            assert!(loses_inner_lobe(&path.to_bezpath(), &st));
            for fail in [false, true] {
                let calls = Cell::new(0);
                let clip = |region: &PathData, _: &PathData, _: FillRule, _: BoolOp| {
                    let call = calls.get();
                    calls.set(call + 1);
                    match (call, fail) {
                        (0, true) => Err(PathOpsError::TooComplex),
                        (0, false) => Ok(PathData::default()),
                        _ => Ok(region.clone()),
                    }
                };
                let (outline, reported) = with_lobe_fallback(|| region_by(&path, FillRule::NonZero, &st, trims_inner_lobes(), true, &union, &clip));
                let (region, kept_body) = outline.expect("the outline completes");
                assert_eq!(calls.get(), if fail { 2 } else { 1 });
                assert_eq!(!region.is_empty(), fail);
                assert_eq!(kept_body, fail);
                assert_eq!(reported, fail);
            }
        });
    }
}
