use super::{BezPath, Rect, kurbo};
use crate::kept_paths::{RUN, end, segment_controls};

/// Most dashes a dotted guide is drawn with (1.5 on, 2.5 off on screen); a longer one is solid.
pub(crate) const MAX_GUIDE_DASHES: f64 = 100_000.0;

/// The length of `p`'s control polygon: at least its own length (infinite when a point is).
pub(crate) fn polygon_length(p: &BezPath) -> f64 {
    let (mut last, mut len): (Option<kurbo::Point>, f64) = (None, 0.0);
    for el in p.elements() {
        let points = match *el {
            kurbo::PathEl::MoveTo(q) => {
                last = Some(q);
                continue;
            }
            kurbo::PathEl::LineTo(q) => [Some(q), None, None],
            kurbo::PathEl::QuadTo(a, b) => [Some(a), Some(b), None],
            kurbo::PathEl::CurveTo(a, b, c) => [Some(a), Some(b), Some(c)],
            kurbo::PathEl::ClosePath => continue,
        };
        for q in points.into_iter().flatten() {
            if let Some(l) = last {
                len += l.distance(q);
            }
            last = Some(q);
        }
    }
    if len.is_nan() { f64::INFINITY } else { len }
}

/// Can the subpaths of `bp`, each closed, go around a point more than once: are there several, or can
/// the only one overlap itself? False only when no point is covered twice, so that the non-zero and
/// the even-odd rule fill the same area.
pub fn may_overlap(bp: &BezPath) -> bool {
    bp.elements().iter().filter(|el| matches!(el, kurbo::PathEl::MoveTo(_))).count() > 1 || turns_twice(bp)
}

/// Can the one subpath of `bp`, closed, go around a point twice? Its line then turns by two full
/// turns or more in all, and the polygon of its control points turns at least as much as its line.
fn turns_twice(bp: &BezPath) -> bool {
    let mut points: Vec<kurbo::Point> = vec![];
    for el in bp.elements() {
        match *el {
            kurbo::PathEl::MoveTo(p) | kurbo::PathEl::LineTo(p) => points.push(p),
            kurbo::PathEl::QuadTo(a, p) => points.extend([a, p]),
            kurbo::PathEl::CurveTo(a, b, p) => points.extend([a, b, p]),
            kurbo::PathEl::ClosePath => {}
        }
    }
    points.dedup();
    let next = points.iter().cycle().skip(1);
    let edges: Vec<kurbo::Vec2> = points.iter().zip(next).map(|(a, b)| *b - *a).filter(|e| *e != kurbo::Vec2::ZERO).collect();
    let turns = edges.iter().zip(edges.iter().cycle().skip(1)).map(|(a, b)| a.cross(*b).atan2(a.dot(*b)).abs());
    turns.sum::<f64>() >= 2.0 * std::f64::consts::TAU - 1e-6
}

/// The pixel size of `region` rendered at `scale` pixels per point (at least 1×1).
pub fn region_pixels(region: Rect, scale: f64) -> (u32, u32) {
    ((region.width() * scale).round().max(1.0) as u32, (region.height() * scale).round().max(1.0) as u32)
}

pub(crate) fn rects_overlap(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

#[cfg(test)]
thread_local! {
    /// How many path elements each [`FillEdge`] read on this thread: all of its path once, and then, for each area that
    /// meets the box of a run, those of the run up to the first that may lie in the area.
    pub(crate) static EDGE_ELEMENTS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The edge of the area that a path fills: the segments of the path and the lines that close its subpaths. It holds a box
/// for each run of elements of the path, and [`Self::may_meet`] reads the elements of a run again where its box is near.
#[derive(Clone)]
pub(crate) struct FillEdge {
    runs: Vec<EdgeRun>,
}

/// The edge along [`RUN`] elements of a path. The last run can be shorter.
#[derive(Clone)]
struct EdgeRun {
    /// The place on the edge where the run starts.
    from: EdgePoint,
    /// The box around that place and the edge along the run.
    bounds: Rect,
}

/// A point on the edge of a filled path and the first point of its subpath.
#[derive(Clone, Copy)]
struct EdgePoint {
    at: kurbo::Point,
    start: kurbo::Point,
}

impl EdgePoint {
    /// Move along `el`, the next element of the path, and return the segment of the edge there. A fill closes each
    /// subpath with a line from its last point to its first, also where a MoveTo or the end of the path follows it.
    fn follow(&mut self, el: kurbo::PathEl) -> Option<kurbo::PathSeg> {
        #[cfg(test)]
        EDGE_ELEMENTS_READ.set(EDGE_ELEMENTS_READ.get() + 1);
        let Self { at, start } = *self;
        let (segment, to) = match el {
            kurbo::PathEl::LineTo(p) => (kurbo::PathSeg::Line(kurbo::Line::new(at, p)), p),
            kurbo::PathEl::QuadTo(a, p) => (kurbo::PathSeg::Quad(kurbo::QuadBez::new(at, a, p)), p),
            kurbo::PathEl::CurveTo(a, b, p) => (kurbo::PathSeg::Cubic(kurbo::CubicBez::new(at, a, b, p)), p),
            kurbo::PathEl::MoveTo(_) | kurbo::PathEl::ClosePath => {
                let next = end(&el).unwrap_or(start);
                *self = Self { at: next, start: next };
                return (at != start).then_some(kurbo::PathSeg::Line(kurbo::Line::new(at, start)));
            }
        };
        self.at = to;
        Some(segment)
    }
}

/// The elements of run number `run` of `path`. A ClosePath follows the last element of the path.
fn run_elements(path: &BezPath, run: usize) -> impl Iterator<Item = kurbo::PathEl> {
    path.elements().iter().copied().chain([kurbo::PathEl::ClosePath]).skip(run * RUN).take(RUN)
}

impl FillEdge {
    pub(crate) fn new(path: &BezPath) -> Self {
        let els = path.elements();
        let Some(first) = els.first().and_then(end) else { return Self { runs: vec![] } };
        let mut place = EdgePoint { at: first, start: first };
        let runs = (0..=els.len() / RUN).map(|run| {
            let from = place;
            let segments = run_elements(path, run).filter_map(|el| place.follow(el));
            let bounds = segments.map(segment_controls).fold(Rect::from_points(from.at, from.at), |a, b| a.union(b));
            EdgeRun { from, bounds }
        });
        Self { runs: runs.collect() }
    }

    /// Can the edge lie in `r`? `path` is the path that the edge was measured from. False only when none of the edge lies
    /// there: an edge that passes close to `r` can count as well, since a segment is halved at most six times to follow it.
    pub(crate) fn may_meet(&self, path: &BezPath, r: Rect) -> bool {
        self.runs.iter().enumerate().any(|(i, run)| {
            let mut place = run.from;
            rects_overlap(run.bounds, r) && run_elements(path, i).filter_map(|el| place.follow(el)).any(|segment| segment_may_meet(segment, r, 6))
        })
    }
}

/// Can `segment` lie in `r`? It is halved at most `halvings` times to follow it.
fn segment_may_meet(segment: kurbo::PathSeg, r: Rect, halvings: u32) -> bool {
    if !rects_overlap(segment_controls(segment), r) {
        return false;
    }
    if halvings == 0 {
        return true;
    }
    let (a, b) = kurbo::ParamCurve::subdivide(&segment);
    segment_may_meet(a, r, halvings - 1) || segment_may_meet(b, r, halvings - 1)
}
