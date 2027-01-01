use super::{BezPath, Rect, kurbo};
use crate::kept_paths::{RUN, segment_controls};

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
    /// How many segments each [`FillEdge`] read on this thread: all of its path once, and those of a run again for
    /// each area that meets the box of the run.
    pub(crate) static EDGE_SEGMENTS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The edge of the area that a path fills. [`Self::may_meet`] skips each run of segments whose box is not near.
#[derive(Clone)]
pub(crate) struct FillEdge {
    /// The segments of the path and the lines that close its subpaths.
    segments: Vec<kurbo::PathSeg>,
    /// The box around each run of [`RUN`] segments. The last run can be shorter.
    runs: Vec<Rect>,
}

impl FillEdge {
    pub(crate) fn new(path: &BezPath) -> Self {
        // A fill closes each subpath with a line from its last point to its first.
        let els = path.elements();
        let closed = els.iter().enumerate().flat_map(|(i, el)| {
            let ends_another = i > 0 && matches!(el, kurbo::PathEl::MoveTo(_));
            ends_another.then_some(kurbo::PathEl::ClosePath).into_iter().chain([*el])
        });
        let end = (!els.is_empty()).then_some(kurbo::PathEl::ClosePath);
        let segments: Vec<_> = kurbo::segments(closed.chain(end)).collect();
        #[cfg(test)]
        EDGE_SEGMENTS_READ.set(EDGE_SEGMENTS_READ.get() + segments.len());
        let runs = segments.chunks(RUN).filter_map(|run| run.iter().copied().map(segment_controls).reduce(|a, b| a.union(b))).collect();
        Self { segments, runs }
    }

    /// Can the edge lie in `r`? False only when none of it does: an edge that passes close to `r` can count as well,
    /// since a segment is halved at most six times to follow it.
    pub(crate) fn may_meet(&self, r: Rect) -> bool {
        self.segments.chunks(RUN).zip(&self.runs).any(|(run, bounds)| {
            if !rects_overlap(*bounds, r) {
                return false;
            }
            #[cfg(test)]
            EDGE_SEGMENTS_READ.set(EDGE_SEGMENTS_READ.get() + run.len());
            run.iter().any(|segment| segment_may_meet(*segment, r, 6))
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
