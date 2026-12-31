//! Stroke targets for ordinary paths. Oversized work leaves the regular Smart Guide targets usable.

use super::targets::SnapArt;
use super::{Arc, HashSet, Node, NodeId, NodeKind, ParamCurve, ParamCurveNearest, PathSeg, Point, Rect, Shape, Vec2};
use craft_geom::{BezPath, FillRule, PathData, PathEl};
use vectorcraft_color::Paint;
use vectorcraft_doc::{AppearanceItem, LineCap, StrokeAlign, StrokeLayer};
use vectorcraft_effects::stroke::{OUTLINE_TOL, aligned_width, is_closed, line_outline};

const MAX_VISITS: usize = 384;
const MAX_INPUT: usize = 48;
// A nearby curve-rich path can spend more than half the expansion allowance on
// its own. Contour size and boundary complexity remain separately bounded.
const MAX_EXPANSION: usize = 32_768;
const MAX_PROFILE_CURVES: usize = 8;
const MAX_BOUNDARY_INPUT: usize = 128;
const MAX_BOUNDARY_WORK: usize = 32_768;
// One long open stroke can need two fitted offsets plus the join on each side.
const MAX_LARGE_BOUNDARY_INPUT: usize = 256;
const MAX_TARGET_SEGMENTS: usize = 512;

#[derive(Clone, Default)]
pub(super) struct StrokeTargets {
    index: Option<Arc<StrokeIndex>>,
}

struct Candidate {
    node: Arc<Node>,
    reach: Rect,
    // Front-to-back position before the spatial sort.
    order: usize,
}

struct StrokeIndex {
    candidates: Vec<Candidate>,
    tree: CandidateTree,
}

struct CandidateTree {
    reach: Rect,
    first: usize,
    entries: CandidateEntries,
}

enum CandidateEntries {
    Leaf(std::ops::Range<usize>),
    Branch(Box<[CandidateTree; 2]>),
}

type RankedCandidate<'a> = (f64, &'a Candidate);

fn candidate_order(a: (f64, usize), b: (f64, usize)) -> std::cmp::Ordering {
    a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))
}

impl CandidateTree {
    fn build(candidates: &mut [Candidate], start: usize) -> Option<Self> {
        let reach = candidates.iter().map(|c| c.reach).reduce(|a, b| a.union(b))?;
        let first = candidates.iter().map(|c| c.order).min()?;
        let entries = if candidates.len() <= 8 {
            CandidateEntries::Leaf(start..start + candidates.len())
        } else {
            let horizontal = reach.width() >= reach.height();
            let center = |r: Rect| if horizontal { r.x0.midpoint(r.x1) } else { r.y0.midpoint(r.y1) };
            let mid = candidates.len() / 2;
            candidates.select_nth_unstable_by(mid, |a, b| center(a.reach).total_cmp(&center(b.reach)).then(a.order.cmp(&b.order)));
            let (left, right) = candidates.split_at_mut(mid);
            CandidateEntries::Branch(Box::new([Self::build(left, start)?, Self::build(right, start + mid)?]))
        };
        Some(Self { reach, first, entries })
    }

    fn collect<'a>(&self, candidates: &'a [Candidate], distance_sq: &impl Fn(Rect) -> f64, limit: f64, nearby: &mut Vec<RankedCandidate<'a>>) {
        // The union bounds give a lower distance and the first rank gives a lower tie-break
        // than any entry below this node. A full result can therefore prune the entire node.
        let admits = |key: (f64, usize), nearby: &[RankedCandidate<'_>]| {
            key.0 <= limit && (nearby.len() < MAX_VISITS || nearby.last().is_some_and(|&(d, c)| candidate_order(key, (d, c.order)).is_lt()))
        };
        if !admits((distance_sq(self.reach), self.first), nearby) {
            return;
        }
        match &self.entries {
            CandidateEntries::Leaf(range) => {
                for c in &candidates[range.clone()] {
                    let distance = distance_sq(c.reach);
                    let key = (distance, c.order);
                    if !admits(key, nearby) {
                        continue;
                    }
                    let at = nearby.partition_point(|&(d, other)| candidate_order((d, other.order), key).is_lt());
                    if nearby.len() == MAX_VISITS {
                        nearby.pop();
                    }
                    nearby.insert(at, (distance, c));
                }
            }
            CandidateEntries::Branch(children) => {
                let mut nodes = children.each_ref();
                nodes.sort_by(|a, b| candidate_order((distance_sq(a.reach), a.first), (distance_sq(b.reach), b.first)));
                for node in nodes {
                    node.collect(candidates, distance_sq, limit, nearby);
                }
            }
        }
    }
}

impl StrokeIndex {
    fn nearby(&self, tol: f64, distance_sq: &impl Fn(Rect) -> f64) -> Vec<RankedCandidate<'_>> {
        let mut nearby = Vec::with_capacity(MAX_VISITS.min(self.candidates.len()));
        self.tree.collect(&self.candidates, distance_sq, tol * tol, &mut nearby);
        nearby
    }
}

#[derive(Default)]
pub(super) struct StrokeOutlines {
    segments: Vec<(Rect, PathSeg)>,
    #[cfg(test)]
    visits: usize,
    #[cfg(test)]
    expansions: usize,
}

struct Work {
    expansion: usize,
    profile_curves: usize,
    boundary: usize,
    large_boundary_available: bool,
}

fn spend(left: &mut usize, cost: usize) -> bool {
    let Some(rest) = left.checked_sub(cost) else { return false };
    *left = rest;
    true
}

impl StrokeTargets {
    pub(super) fn gather(art: SnapArt<'_>, exclude: &[NodeId], visible: Option<Rect>) -> Self {
        let mut skip = art.outside();
        skip.extend(exclude);
        let mut candidates = Vec::new();
        Self::collect(&art.doc.layers, art, &skip, visible, &mut candidates);
        let index = CandidateTree::build(&mut candidates, 0).map(|tree| Arc::new(StrokeIndex { candidates, tree }));
        Self { index }
    }

    fn collect(nodes: &[Arc<Node>], art: SnapArt<'_>, skip: &HashSet<NodeId>, visible: Option<Rect>, candidates: &mut Vec<Candidate>) {
        for node in nodes.iter().rev() {
            let extra = node.extras();
            if !node.visible
                || node.opacity <= 0.0
                || skip.contains(&node.id)
                || !node.appearance.effects.is_empty()
                || extra.mask.is_some()
                || extra.perspective.is_some()
                || extra.shaper.is_some()
                || extra.compound_shape
            {
                continue;
            }
            match &node.kind {
                NodeKind::Layer { children, clip: false, preview: true, .. } | NodeKind::Group { children, clip: false }
                    if node.appearance.items.is_empty() =>
                {
                    Self::collect(children, art, skip, visible, candidates);
                }
                NodeKind::Path { path, clipping: false, guide: false, .. } => {
                    let Some(stroke) = stroke_of(node) else { continue };
                    if path.subpaths.len() > MAX_INPUT {
                        continue;
                    }
                    let anchors: usize = path.subpaths.iter().map(|p| p.anchors.len().min(MAX_INPUT + 1)).sum();
                    if anchors == 0 || anchors > MAX_INPUT {
                        continue;
                    }
                    let Some(bounds) = path.bounds().filter(|bounds| art.keeps(*bounds)) else { continue };
                    // Cull offscreen art before measuring the painted bounds of nearby paths.
                    let reach = 2.0 * stroke.width * stroke.miter_limit.max(2.0) * if stroke.profile.is_some() { 16.0 } else { 1.0 };
                    let reach = bounds.inflate(reach, reach);
                    if visible.is_some_and(|area| !overlaps(area, reach)) {
                        continue;
                    }
                    let reach = painted_reach(path, stroke, bounds);
                    if visible.is_none_or(|area| overlaps(area, reach)) {
                        candidates.push(Candidate { node: Arc::clone(node), reach, order: candidates.len() });
                    }
                }
                _ => {}
            }
        }
    }

    fn outlines(&self, tol: f64, distance_sq: impl Fn(Rect) -> f64) -> StrokeOutlines {
        let mut out = StrokeOutlines::default();
        let Some(index) = &self.index else { return out };
        let mut work =
            Work { expansion: MAX_EXPANSION, profile_curves: MAX_PROFILE_CURVES, boundary: MAX_BOUNDARY_WORK, large_boundary_available: true };
        for (_, candidate) in index.nearby(tol, &distance_sq) {
            if out.segments.len() == MAX_TARGET_SEGMENTS || work.expansion == 0 || work.boundary == 0 {
                break;
            }
            #[cfg(test)]
            {
                out.visits += 1;
            }
            out.path(&candidate.node, &mut work);
        }
        out
    }

    fn outlines_near(&self, point: Point, tol: f64) -> StrokeOutlines {
        let at = Rect::from_points(point, point);
        self.outlines(tol, |reach| rect_distance_sq(reach, at))
    }

    pub(super) fn nearest(&self, point: Point, tol: f64) -> Option<Point> {
        self.outlines_near(point, tol).nearest_on_segment(point, tol).map(|(p, _)| p)
    }

    #[cfg(test)]
    pub(super) fn move_contact(&self, held: Point, r: Rect, tol: f64) -> Option<(Vec2, Point, PathSeg)> {
        self.move_outlines(held, r, tol).move_contact(held, r, tol)
    }

    pub(super) fn move_outlines(&self, held: Point, r: Rect, tol: f64) -> StrokeOutlines {
        // The grabbed point and the perimeter can make contact. The interior of the moved
        // bounds is not a contact, even when a candidate's own bounds overlap it.
        let contact_bounds = [
            Rect::from_points(held, held),
            Rect::new(r.x0, r.y0, r.x0, r.y1),
            Rect::new(r.x1, r.y0, r.x1, r.y1),
            Rect::new(r.x0, r.y0, r.x1, r.y0),
            Rect::new(r.x0, r.y1, r.x1, r.y1),
        ];
        let distance_sq = |reach| contact_bounds.iter().map(|&side| rect_distance_sq(reach, side)).fold(f64::INFINITY, f64::min);
        self.outlines(tol, distance_sq)
    }
}

fn stroke_of(node: &Node) -> Option<&StrokeLayer> {
    match node.appearance.items.as_slice() {
        [AppearanceItem::Stroke(stroke)] | [AppearanceItem::Fill(_), AppearanceItem::Stroke(stroke)] if eligible(stroke) => Some(stroke),
        _ => None,
    }
}

/// Rank by painted reach before charging any outline work. For a plain round cap
/// keep the cubic control hull too, since the two strokers approximate it differently.
fn painted_reach(path: &PathData, stroke: &StrokeLayer, bounds: Rect) -> Rect {
    let line = path.to_bezpath();
    let mut painted = stroke.bounds_on(&line, bounds);
    if stroke.cap == LineCap::Round
        && stroke.profile.is_none()
        && let [PathEl::MoveTo(_), PathEl::LineTo(_)] = line.elements()
    {
        let reach = 1.15 * (stroke.width * 0.5);
        painted = painted.union(bounds.inflate(reach, reach));
    }
    painted.inflate(OUTLINE_TOL, OUTLINE_TOL)
}

fn rect_distance_sq(a: Rect, b: Rect) -> f64 {
    let dx = (a.x0 - b.x1).max(b.x0 - a.x1).max(0.0);
    let dy = (a.y0 - b.y1).max(b.y0 - a.y1).max(0.0);
    Vec2::new(dx, dy).hypot2()
}

impl StrokeOutlines {
    fn path(&mut self, node: &Node, work: &mut Work) {
        let NodeKind::Path { path, rule, .. } = &node.kind else { return };
        let Some(stroke) = stroke_of(node) else { return };
        let line = path.to_bezpath();
        if !bounded(&line) || !charge_outline(&line, stroke, work) {
            return;
        }
        let width = aligned_width(stroke, is_closed(&line));
        #[cfg(test)]
        {
            self.expansions += 1;
        }
        let band = line_outline(&line, stroke, width, OUTLINE_TOL);
        let Some(outline) = boundary(path, *rule, &line, &band, stroke, work) else { return };
        let room = MAX_TARGET_SEGMENTS - self.segments.len();
        if outline.subpaths.len() > room || outline.subpaths.iter().map(|p| p.anchors.len() + 2).sum::<usize>() > room {
            return;
        }
        let curves = outline.to_bezpath();
        if bounded(&curves) {
            self.segments.extend(curves.segments().map(|segment| (segment.bounding_box(), segment)));
        }
    }

    fn nearest_on_segment(&self, point: Point, tolerance: f64) -> Option<(Point, PathSeg)> {
        self.nearest_matching(point, tolerance, |_, _| true)
    }

    fn nearest_matching(&self, point: Point, tolerance: f64, accept: impl Fn(Point, PathSeg) -> bool) -> Option<(Point, PathSeg)> {
        self.segments
            .iter()
            .filter(|(bounds, _)| bounds.inflate(tolerance, tolerance).contains(point))
            .map(|(_, seg)| (seg, seg.nearest(point, 1e-6)))
            .filter(|(seg, n)| n.distance_sq <= tolerance * tolerance && accept(seg.eval(n.t), **seg))
            .min_by(|a, b| a.1.distance_sq.total_cmp(&b.1.distance_sq))
            .map(|(seg, n)| (seg.eval(n.t), *seg))
    }

    /// Points on the dragged box and the grabbed point can touch the painted contour. Also check
    /// contour ends and axis extrema against the box's sides, including contacts between sample points.
    pub(super) fn move_contact(&self, held: Point, r: Rect, tol: f64) -> Option<(Vec2, Point, PathSeg)> {
        self.contact_where(held, r, tol, |_, _, _| true)
    }

    pub(super) fn contact_where(
        &self,
        held: Point,
        r: Rect,
        tol: f64,
        accept: impl Fn(Vec2, Point, PathSeg) -> bool,
    ) -> Option<(Vec2, Point, PathSeg)> {
        let c = r.center();
        let points = [
            held,
            Point::new(r.x0, r.y0),
            Point::new(r.x0, r.y1),
            Point::new(r.x1, r.y0),
            Point::new(r.x1, r.y1),
            Point::new(c.x, r.y0),
            Point::new(c.x, r.y1),
            Point::new(r.x0, c.y),
            Point::new(r.x1, c.y),
        ];
        // An already occupied edge can be nearest at every sample. Reject it before ranking.
        let points = points.into_iter().filter_map(|p| self.nearest_matching(p, tol, |q, seg| accept(q - p, q, seg)).map(|(q, seg)| (q - p, q, seg)));
        let bounds = r.inflate(tol, tol);
        let sides = self.segments.iter().filter(|(reach, _)| overlaps(*reach, bounds)).flat_map(|(_, seg)| {
            let extrema = craft_geom::kurbo::ParamCurveExtrema::extrema(seg).into_iter().map(move |t| seg.eval(t));
            [seg.start(), seg.end()].into_iter().chain(extrema).flat_map(move |q| {
                let x = q.x.clamp(r.x0, r.x1);
                let y = q.y.clamp(r.y0, r.y1);
                [Point::new(x, r.y0), Point::new(x, r.y1), Point::new(r.x0, y), Point::new(r.x1, y)].map(|p| (q - p, q, *seg))
            })
        });
        let sides = sides.filter(|&(d, q, seg)| d.hypot2() <= tol * tol && accept(d, q, seg));
        points.chain(sides).min_by(|a, b| a.0.hypot2().total_cmp(&b.0.hypot2()))
    }
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && a.x1 >= b.x0 && a.y0 <= b.y1 && a.y1 >= b.y0
}

fn bounded(path: &BezPath) -> bool {
    let point = |p: Point| p.x.abs() <= 1e7 && p.y.abs() <= 1e7;
    path.elements().iter().all(|el| match *el {
        PathEl::MoveTo(p) | PathEl::LineTo(p) => point(p),
        PathEl::QuadTo(a, b) => point(a) && point(b),
        PathEl::CurveTo(a, b, c) => point(a) && point(b) && point(c),
        PathEl::ClosePath => true,
    })
}

fn eligible(s: &StrokeLayer) -> bool {
    s.visible
        && s.opacity > 0.0
        && !s.paint.is_none()
        && s.paint.contour_outset() == 0.0
        && !matches!(&s.paint, Paint::Gradient(gradient) if gradient.has_only_transparent_stops())
        && s.width > 0.0
        && s.width <= 4096.0
        && s.miter_limit.is_finite()
        && s.miter_limit <= 64.0
        && s.brush.is_none()
        && s.dash.is_none()
        && s.start_arrow.is_none()
        && s.end_arrow.is_none()
        && s.effects.is_empty()
        && s.profile.as_ref().is_none_or(|p| {
            p.points.len() <= 8
                && p.points.iter().all(|&(t, l, r)| (0.0..=1.0).contains(&t) && (0.0..=32.0).contains(&l) && (0.0..=32.0).contains(&r))
        })
}

/// Charge expansion before calling the stroker. Kurbo's parallel cubic offsets have a depth-8
/// cap on each side. For a profile, also reserve a separate, whole-curve allowance before each
/// flatten probe. The provider bounds each probe regardless of size. The aggregate sample limit
/// below bounds the repeat flattening and fitting in the real stroker.
fn charge_outline(line: &BezPath, stroke: &StrokeLayer, work: &mut Work) -> bool {
    let profile = stroke.profile.as_ref();
    let contours = line.elements().iter().filter(|e| matches!(e, PathEl::MoveTo(_))).count();
    let extra = profile.map_or(0, |p| 128 * p.points.len() * contours);
    let curves = || line.segments().filter(|s| !matches!(s, PathSeg::Line(_)));
    let curve_count = curves().count();
    if !spend(&mut work.expansion, line.elements().len() + extra + 512 * curve_count) {
        return false;
    }
    if profile.is_none() {
        return true;
    }
    if !spend(&mut work.profile_curves, curve_count) {
        return false;
    }
    let mut samples = 0;
    for segment in curves() {
        craft_geom::flatten([PathEl::MoveTo(segment.start()), segment.as_path_el()], OUTLINE_TOL, |el| {
            samples += usize::from(matches!(el, PathEl::LineTo(_)));
        });
        if samples > MAX_BOUNDARY_INPUT {
            return false;
        }
    }
    spend(&mut work.expansion, samples)
}

fn boundary(path: &PathData, rule: FillRule, line: &BezPath, band: &BezPath, stroke: &StrokeLayer, work: &mut Work) -> Option<PathData> {
    let closed = is_closed(line);
    let aligned = stroke.align != StrokeAlign::Center && closed;
    let n = band.elements().len() + if aligned { line.elements().len() } else { 0 };
    if n > MAX_LARGE_BOUNDARY_INPUT || !bounded(band) {
        return None;
    }
    if n > MAX_BOUNDARY_INPUT {
        let one_open_subpath = !closed && line.elements().iter().filter(|el| matches!(el, PathEl::MoveTo(_))).count() == 1;
        if !one_open_subpath || stroke.profile.is_some() || !std::mem::take(&mut work.large_boundary_available) {
            return None;
        }
    } else if !spend(&mut work.boundary, n * n) {
        return None;
    }
    let band = PathData::from_bezpath(band);
    let inputs = [(&band, FillRule::NonZero), (path, rule)];
    craft_pathops::try_boolean_n(&inputs[..if aligned { 2 } else { 1 }], |inside| {
        inside.contains(&0) && (!aligned || (stroke.align == StrokeAlign::Inside) == inside.contains(&1))
    })
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ToolContext;
    use crate::guides::{DrawSnap, PointSnap, Targets};
    use crate::testutil::{cx, doc_with_rect, paint};
    use vectorcraft_doc::{Appearance, Document, Selection, WidthProfile};

    #[test]
    fn stroke_preparation_is_charged_before_sampling_and_expansion() {
        let (mut doc, rect) = doc_with_rect();
        doc.node_mut(rect).unwrap().appearance.stroke_mut().unwrap().width = 10.0;
        let layer = doc.layers[0].id;
        let oversized = doc.alloc_id();
        let points: Vec<_> = (0..=MAX_INPUT).map(|i| Point::new(250.0 + i as f64, 275.0 + (i % 2) as f64)).collect();
        let path = PathData::single(craft_geom::SubPath::polyline(&points, false));
        doc.insert(Some(layer), 1, Node::path(oversized, path, Appearance::default_art())).unwrap();
        let targets = StrokeTargets::gather((&doc).into(), &[], None);
        let queried = targets.outlines_near(Point::new(95.5, 137.0), 1.0);
        assert_eq!(queried.visits, 1);
        assert_eq!(queried.expansions, 1);
        assert!(targets.nearest(Point::new(95.5, 137.0), 1.0).unwrap().distance(Point::new(95.0, 137.0)) < 1e-6);

        let mut line = BezPath::new();
        line.move_to((300.0, 300.0));
        line.curve_to((310.0, 315.0), (325.0, 315.0), (335.0, 300.0));
        line.curve_to((345.0, 285.0), (360.0, 285.0), (370.0, 300.0));
        let mut appearance = Appearance::default_art();
        appearance.stroke_mut().unwrap().profile = Some(WidthProfile::default());
        let stroke = appearance.stroke().unwrap();
        let mut spent = Work { expansion: MAX_EXPANSION, profile_curves: 1, boundary: MAX_BOUNDARY_WORK, large_boundary_available: true };
        assert!(!charge_outline(&line, stroke, &mut spent));
        assert_eq!(spent.profile_curves, 1);
        assert_eq!(spent.expansion, MAX_EXPANSION - line.elements().len() - 2 * 512);
        let mut enough = Work { profile_curves: 2, ..spent };
        assert!(charge_outline(&line, stroke, &mut enough));
        assert_eq!(enough.profile_curves, 0);
    }

    #[test]
    fn a_plain_path_with_thirty_two_curves_snaps_to_its_painted_edge() {
        let mut line = BezPath::new();
        line.move_to((20.0, 100.0));
        for i in 0..32 {
            let x = 20.0 + 10.0 * f64::from(i);
            line.curve_to((x + 2.0, 100.0), (x + 8.0, 108.0), (x + 10.0, 100.0));
        }
        let appearance = Appearance::default_art();
        let stroke = appearance.stroke().unwrap();
        let mut work =
            Work { expansion: MAX_EXPANSION, profile_curves: MAX_PROFILE_CURVES, boundary: MAX_BOUNDARY_WORK, large_boundary_available: true };
        assert!(charge_outline(&line, stroke, &mut work));
        assert_eq!(work.expansion, MAX_EXPANSION - line.elements().len() - 32 * 512);
        let band_size = line_outline(&line, stroke, stroke.width, OUTLINE_TOL).elements().len();
        assert!(band_size > MAX_BOUNDARY_INPUT && band_size <= MAX_LARGE_BOUNDARY_INPUT, "{band_size} outline elements");

        let mut doc = Document::new(400.0, 200.0);
        let layer = doc.layers[0].id;
        let id = doc.alloc_id();
        doc.insert(Some(layer), 0, Node::path(id, PathData::from_bezpath(&line), appearance)).unwrap();
        // Aim just outside the first butt cap, away from the stroke centerline.
        let probe = Point::new(19.95, 100.32);
        let targets = StrokeTargets::gather((&doc).into(), &[], None);
        let snapped = targets.nearest(probe, 0.12).expect("the 32-curve path has a painted edge");
        assert!(snapped.distance(Point::new(20.0, 100.32)) < OUTLINE_TOL, "{snapped:?}");
    }

    #[test]
    fn a_contour_stroke_with_paint_outside_its_outline_is_not_a_target() {
        use vectorcraft_color::{Color, ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

        let (mut doc, rect) = doc_with_rect();
        let probe = Point::new(95.5, 137.0);
        for (direction, opacity, can_snap) in
            [(ContourDirection::Inward, 1.0, true), (ContourDirection::Outward, 1.0, false), (ContourDirection::Inward, 0.0, false)]
        {
            let stops = [GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
            let stops = stops.into_iter().map(|stop| GradientStop { opacity, ..stop }).collect();
            let mut gradient = GradientPaint::new(Gradient::new(GradientKind::Contour, stops));
            gradient.contour = Some(ContourGradient { direction, ..ContourGradient::default() });
            let stroke = doc.node_mut(rect).unwrap().appearance.stroke_mut().unwrap();
            stroke.width = 10.0;
            stroke.paint = Paint::Gradient(Box::new(gradient));
            let targets = StrokeTargets::gather((&doc).into(), &[], None);
            let outlines = targets.outlines_near(probe, 1.0);
            if !can_snap {
                assert_eq!(outlines.visits, 0, "invisible or outlying paint must be refused before spending the budget");
                assert!(outlines.nearest_on_segment(probe, 1.0).is_none());
            } else {
                let (snapped, _) = outlines.nearest_on_segment(probe, 1.0).expect("inward contour paint keeps its outline");
                assert!(snapped.distance(Point::new(95.0, 137.0)) < OUTLINE_TOL, "{snapped:?}");
            }
        }
    }

    #[test]
    fn an_occupied_edge_cannot_hide_the_free_axis_at_every_sample() {
        use craft_geom::kurbo::Line;

        let mut outlines = StrokeOutlines::default();
        for x in [105.0, 115.0, 125.0] {
            let edge = PathSeg::Line(Line::new((x, 60.0), (x, 180.0)));
            outlines.segments.push((edge.bounding_box(), edge));
        }
        // The ends lie outside the box, so only a sample projected onto this line will find it.
        let top = PathSeg::Line(Line::new((60.0, 105.0), (180.0, 105.0)));
        outlines.segments.push((top.bounding_box(), top));
        let r = Rect::new(105.0, 105.6, 125.0, 125.6);
        assert!(outlines.move_contact(r.center(), r, 4.0).unwrap().0.hypot() < 1e-6);
        let horizontal = |_: Vec2, _: Point, seg: PathSeg| seg.bounding_box().height() < 1e-6;
        let (shift, _, _) = outlines.contact_where(r.center(), r, 4.0, horizontal).unwrap();
        assert!((shift - Vec2::new(0.0, -0.6)).hypot() < 1e-6, "{shift:?}");
    }

    #[test]
    fn a_box_side_can_contact_a_curved_outline_between_the_sample_points() {
        let curve = PathSeg::Cubic(craft_geom::kurbo::CubicBez::new((0.0, 0.0), (100.0, 0.0), (100.0, 60.0), (0.0, 60.0)));
        let outlines = StrokeOutlines { segments: vec![(curve.bounding_box(), curve)], ..Default::default() };
        // The outline reaches x=75 at y=30. The left side spans that point, but neither
        // corner nor its midpoint is at y=30, so those samples cannot give the true contact.
        let moved = Rect::new(76.5, 10.0, 96.5, 42.0);
        let (shift, contact, _) = outlines.move_contact(moved.center(), moved, 4.0).expect("a side contacts the curved outline");
        assert!((shift - Vec2::new(-1.5, 0.0)).hypot() < 1e-9, "{shift:?}");
        assert!(contact.distance(Point::new(75.0, 30.0)) < 1e-9, "{contact:?}");
    }

    #[test]
    fn a_stroke_can_enter_the_view_after_an_anchor_drag_starts() {
        let mut doc = Document::new(1200.0, 400.0);
        let layer = doc.layers[0].id;
        let (moving, target) = (doc.alloc_id(), doc.alloc_id());
        let path = craft_geom::shapes::line(Point::new(100.0, 155.0), Point::new(150.0, 175.0));
        doc.insert(Some(layer), 0, Node::path(moving, path, Appearance::default_art())).unwrap();
        let path = craft_geom::shapes::line(Point::new(800.0, 100.0), Point::new(800.0, 220.0));
        let mut stroke = Appearance::default_art();
        stroke.stroke_mut().unwrap().width = 10.0;
        doc.insert(Some(layer), 1, Node::path(target, path, stroke)).unwrap();

        let (mut selection, paint) = (Selection::default(), paint());
        selection.add(moving);
        selection.anchors.entry(moving).or_default().insert((0, 0));
        let screen =
            crate::ScreenFrame { origin: Point::ZERO, right: Vec2::new(1.0, 0.0), down: Vec2::new(0.0, 1.0), size: (400.0, 400.0), bars: (0.0, 0.0) };
        let cx = ToolContext {
            screen: Some(screen),
            snap_to_stroke_edges: true,
            snap_to_point: false,
            snap_to_grid: false,
            smart_guides: true,
            anchor_path_labels: true,
            snapping_tolerance: 4.0,
            ..cx(&doc, &selection, &paint)
        };
        let drag = PointSnap::moving(&cx, || Targets::for_anchor_drag(cx.snap_art(), &selection));
        let has_stroke_label =
            |guides: &[crate::Overlay]| guides.iter().any(|g| matches!(g, crate::Overlay::Label { text, .. } if text == "stroke edge"));
        let (_, guides) = drag.snap(&cx, Point::new(350.0, 155.0));
        assert!(!has_stroke_label(&guides));

        let shown = ToolContext { screen: Some(crate::ScreenFrame { origin: Point::new(650.0, 0.0), ..screen }), ..cx };
        let probe = Point::new(794.6, 155.0);
        let (moved, guides) = drag.snap(&shown, probe);
        assert!(moved.distance(Point::new(795.0, 155.0)) < OUTLINE_TOL, "{moved:?}");
        assert!(has_stroke_label(&guides));

        let ordinary = PointSnap::moving_without_stroke_edges(&cx, || Targets::for_anchor_drag(cx.snap_art(), &selection));
        let (_, guides) = ordinary.snap(&shown, probe);
        assert!(!has_stroke_label(&guides));
    }

    #[test]
    fn distant_curves_are_skipped_before_outline_expansion() {
        let mut doc = Document::new(600.0, 400.0);
        let layer = doc.layers[0].id;
        let mut appearance = Appearance::default_art();
        appearance.stroke_mut().unwrap().width = 10.0;
        for i in 0..17 {
            let id = doc.alloc_id();
            let x = if i == 0 { 100.0 } else { 150.0 + i as f64 };
            let path = craft_geom::shapes::ellipse(Rect::new(x, 119.0, x + 30.0, 155.0));
            doc.insert(Some(layer), i, Node::path(id, path, appearance.clone())).unwrap();
        }
        let targets = StrokeTargets::gather((&doc).into(), &[], None);
        let queried = targets.outlines_near(Point::new(95.4, 137.0), 1.0);
        assert_eq!(queried.visits, 1);
        assert_eq!(queried.expansions, 1);
    }

    #[test]
    fn unpainted_targets_do_not_use_the_stroke_budget() {
        let (mut doc, rect) = doc_with_rect();
        doc.node_mut(rect).unwrap().appearance.stroke_mut().unwrap().width = 10.0;
        let layer = doc.layers[0].id;
        for i in 0..MAX_VISITS {
            let id = doc.alloc_id();
            let path = craft_geom::shapes::rectangle(Rect::new(310.0, 320.0, 330.0, 340.0));
            doc.insert(Some(layer), i + 1, Node::path(id, path, Appearance::default())).unwrap();
        }
        let (selection, paint) = (Selection::default(), paint());
        let cx = ToolContext { snap_to_stroke_edges: true, ..cx(&doc, &selection, &paint) };
        let targets = Targets::for_drawing(&doc, &[], None, None).with_stroke_edges(&cx, &[]);
        let queried = targets.stroke_edges.outlines_near(Point::new(95.0, 137.0), 1.0);
        assert_eq!(queried.visits, 1);
        assert_eq!(queried.expansions, 1);
        assert_eq!(DrawSnap::default().press(&cx, Point::new(101.0, 99.0), &[], None), Point::new(100.0, 100.0));
    }

    #[test]
    fn nearest_stroke_keeps_its_place_ahead_of_a_crowd_of_frontmost_strokes() {
        let mut doc = Document::new(800.0, 400.0);
        let layer = doc.layers[0].id;
        let mut appearance = Appearance::default_art();
        appearance.stroke_mut().unwrap().width = 1.0;
        let mut add = |i, x| {
            let id = doc.alloc_id();
            let path = craft_geom::shapes::line(Point::new(x, 80.0), Point::new(x, 120.0));
            doc.insert(Some(layer), i, Node::path(id, path, appearance.clone())).unwrap();
            id
        };

        // The reverse drawing-order walk sees the nearer stroke after the entire crowd.
        let nearest = add(0, 101.0);
        let mut frontmost = add(1, 106.0);
        for i in 2..=MAX_VISITS + 64 {
            frontmost = add(i, 106.0);
        }

        let point = Point::new(100.0, 100.0);
        let targets = StrokeTargets::gather((&doc).into(), &[], None);
        let index = targets.index.as_ref().unwrap();
        let at = Rect::from_points(point, point);
        let ranked = index.nearby(8.0, &|reach| rect_distance_sq(reach, at));
        assert_eq!(ranked.len(), MAX_VISITS, "overlapping candidates cannot grow the materialized result");
        assert_eq!(ranked[0].1.node.id, nearest, "the cap cannot hide a closer stroke late in the walk");
        // The shared x bounds of the crowd compare equally. Its first collected peer survives.
        assert_eq!(ranked[1].1.node.id, frontmost);
        assert!(targets.nearest(point, 8.0).unwrap().distance(Point::new(100.5, 100.0)) < OUTLINE_TOL);
    }

    #[test]
    fn strokes_far_from_the_contact_do_not_need_individual_distance_checks() {
        let mut doc = Document::new(100_000.0, 400.0);
        let layer = doc.layers[0].id;
        let mut appearance = Appearance::default_art();
        appearance.stroke_mut().unwrap().width = 1.0;
        for i in 0..1024 {
            let id = doc.alloc_id();
            let x = 100.0 + 80.0 * f64::from(i);
            let path = craft_geom::shapes::line(Point::new(x, 80.0), Point::new(x, 120.0));
            doc.insert(Some(layer), 0, Node::path(id, path, appearance.clone())).unwrap();
        }
        let targets = StrokeTargets::gather((&doc).into(), &[], None);
        let index = targets.index.as_ref().unwrap();
        let at = Rect::from_points(Point::new(100.0, 100.0), Point::new(100.0, 100.0));
        let checks = std::cell::Cell::new(0);
        let ranked = index.nearby(2.0, &|reach| {
            checks.set(checks.get() + 1);
            rect_distance_sq(reach, at)
        });
        assert_eq!(ranked.len(), 1);
        assert!(checks.get() < 64, "distant branches are rejected as a unit: {} checks", checks.get());
    }

    #[test]
    fn strokes_inside_the_moved_box_do_not_hide_a_contact_at_its_edge() {
        let mut doc = Document::new(800.0, 400.0);
        let layer = doc.layers[0].id;
        let target = doc.alloc_id();
        let line = craft_geom::shapes::line(Point::new(506.0, 130.0), Point::new(506.0, 270.0));
        let mut appearance = Appearance::default_art();
        appearance.stroke_mut().unwrap().width = 10.0;
        doc.insert(Some(layer), 0, Node::path(target, line, appearance.clone())).unwrap();

        appearance.stroke_mut().unwrap().width = 1.0;
        let inside = Rect::new(250.0, 175.0, 280.0, 200.0);
        for i in 0..MAX_VISITS {
            let id = doc.alloc_id();
            doc.insert(Some(layer), i + 1, Node::path(id, craft_geom::shapes::ellipse(inside), appearance.clone())).unwrap();
        }

        let targets = StrokeTargets::gather((&doc).into(), &[], None);
        let moved = Rect::new(100.0, 100.0, 500.0, 300.0);
        let (delta, _, _) = targets.move_contact(Point::new(110.0, 110.0), moved, 2.0).unwrap();
        assert!((delta - Vec2::new(1.0, 0.0)).hypot() < 1e-6, "{delta:?}");
    }

    #[test]
    fn thin_strokes_short_of_the_perimeter_do_not_hide_a_reachable_edge() {
        let mut doc = Document::new(800.0, 400.0);
        let layer = doc.layers[0].id;
        let target = doc.alloc_id();
        let mut appearance = Appearance::default_art();
        appearance.stroke_mut().unwrap().width = 10.0;
        let line = craft_geom::shapes::line(Point::new(506.0, 130.0), Point::new(506.0, 270.0));
        doc.insert(Some(layer), 0, Node::path(target, line, appearance.clone())).unwrap();

        appearance.stroke_mut().unwrap().width = 1.0;
        for i in 0..MAX_VISITS {
            let id = doc.alloc_id();
            // These end at x=497.5, short of the moved right side by 2.5.
            let line = craft_geom::shapes::line(Point::new(497.0, 175.0), Point::new(497.0, 200.0));
            doc.insert(Some(layer), i + 1, Node::path(id, line, appearance.clone())).unwrap();
        }

        let targets = StrokeTargets::gather((&doc).into(), &[], None);
        let moved = Rect::new(100.0, 100.0, 500.0, 300.0);
        let (delta, _, _) = targets.move_contact(Point::new(110.0, 110.0), moved, 2.0).unwrap();
        assert!((delta - Vec2::new(1.0, 0.0)).hypot() < 1e-6, "{delta:?}");
    }

    #[test]
    fn a_diagonal_round_cap_bound_contains_both_strokers_control_hulls() {
        use crate::guides::targets::with_bounds;
        use vectorcraft_effects::stroke::with_trim_inner_lobes;

        let path = craft_geom::shapes::line(Point::new(120.0, 110.0), Point::new(320.0, 310.0));
        let mut appearance = Appearance::default_art();
        let stroke = appearance.stroke_mut().unwrap();
        stroke.cap = LineCap::Round;
        stroke.width = 80.0;
        let reach = painted_reach(&path, stroke, path.bounds().unwrap());
        let line = path.to_bezpath();
        for trim in [false, true] {
            let outline = with_trim_inner_lobes(trim, || line_outline(&line, stroke, stroke.width, OUTLINE_TOL));
            let controls = outline.segments().map(|segment| with_bounds(segment).0).reduce(|a, b| a.union(b)).unwrap();
            assert!(
                reach.x0 <= controls.x0 && reach.y0 <= controls.y0 && reach.x1 >= controls.x1 && reach.y1 >= controls.y1,
                "trim={trim}: {reach:?} must contain {controls:?}"
            );
        }
    }

    #[test]
    fn a_cap_inside_the_moved_bounds_can_snap_the_grabbed_point() {
        let mut doc = Document::new(800.0, 400.0);
        let layer = doc.layers[0].id;
        let id = doc.alloc_id();
        let line = craft_geom::shapes::line(Point::new(260.0, 200.0), Point::new(260.0, 240.0));
        let mut appearance = Appearance::default_art();
        appearance.stroke_mut().unwrap().width = 10.0;
        doc.insert(Some(layer), 0, Node::path(id, line, appearance)).unwrap();

        let moved = Rect::new(100.0, 100.0, 500.0, 300.0);
        let held = Point::new(260.0, 194.5);
        for cap in [LineCap::Round, LineCap::Square, LineCap::Butt] {
            doc.node_mut(id).unwrap().appearance.stroke_mut().unwrap().cap = cap;
            let targets = StrokeTargets::gather((&doc).into(), &[], None);
            let contact = targets.move_contact(held, moved, 1.0);
            if cap == LineCap::Butt {
                assert!(contact.is_none());
            } else {
                let (delta, _, _) = contact.unwrap();
                assert!((delta - Vec2::new(0.0, 0.5)).hypot() < 0.02, "{cap:?}: {delta:?}");
            }
        }
    }
}
