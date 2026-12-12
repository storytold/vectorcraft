//! Stroke targets for ordinary paths. Oversized work leaves the regular Smart Guide targets usable.

use super::{Arc, HashSet, Node, NodeId, NodeKind, ParamCurve, ParamCurveNearest, PathSeg, Point, Rect, Shape, Vec2};
use craft_geom::{BezPath, FillRule, PathData, PathEl};
use vectorcraft_doc::{AppearanceItem, StrokeAlign, StrokeLayer};
use vectorcraft_effects::stroke::{OUTLINE_TOL, aligned_width, is_closed, line_outline};

const MAX_VISITS: usize = 384;
const MAX_INPUT: usize = 48;
const MAX_EXPANSION: usize = 16_384;
const MAX_PROFILE_CURVES: usize = 8;
const MAX_BOUNDARY_INPUT: usize = 128;
const MAX_BOUNDARY_WORK: usize = 32_768;
const MAX_TARGET_SEGMENTS: usize = 512;

#[derive(Default)]
pub(super) struct StrokeTargets {
    segments: Vec<(Rect, PathSeg)>,
    #[cfg(test)]
    pub(super) visits: usize,
    #[cfg(test)]
    pub(super) expansions: usize,
}

struct Work {
    visits: usize,
    expansion: usize,
    profile_curves: usize,
    boundary: usize,
}

fn spend(left: &mut usize, cost: usize) -> bool {
    let Some(rest) = left.checked_sub(cost) else { return false };
    *left = rest;
    true
}

impl StrokeTargets {
    pub(super) fn gather(roots: &[Arc<Node>], exclude: &[NodeId], visible: Option<Rect>, keeps: impl Fn(Rect) -> bool) -> Self {
        let mut out = Self::default();
        if exclude.len() <= MAX_VISITS {
            let mut work = Work { visits: MAX_VISITS, expansion: MAX_EXPANSION, profile_curves: MAX_PROFILE_CURVES, boundary: MAX_BOUNDARY_WORK };
            out.visit(roots, &exclude.iter().copied().collect(), visible, &keeps, &mut work);
        }
        out
    }

    fn visit(&mut self, nodes: &[Arc<Node>], exclude: &HashSet<NodeId>, visible: Option<Rect>, keeps: &impl Fn(Rect) -> bool, work: &mut Work) {
        for node in nodes.iter().rev() {
            if self.segments.len() == MAX_TARGET_SEGMENTS || !spend(&mut work.visits, 1) {
                return;
            }
            #[cfg(test)]
            {
                self.visits += 1;
            }
            let extra = node.extras();
            if !node.visible
                || node.opacity <= 0.0
                || exclude.contains(&node.id)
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
                    self.visit(children, exclude, visible, keeps, work);
                }
                NodeKind::Path { path, rule, clipping: false, guide: false, .. } => {
                    self.path(node, path, *rule, visible, keeps, work);
                }
                _ => {}
            }
        }
    }

    fn path(&mut self, node: &Node, path: &PathData, rule: FillRule, visible: Option<Rect>, keeps: &impl Fn(Rect) -> bool, work: &mut Work) {
        if path.subpaths.len() > MAX_INPUT || node.appearance.items.len() > 2 {
            return;
        }
        let stroke = match node.appearance.items.as_slice() {
            [AppearanceItem::Stroke(stroke)] | [AppearanceItem::Fill(_), AppearanceItem::Stroke(stroke)] if eligible(stroke) => stroke,
            _ => return,
        };
        let anchors: usize = path.subpaths.iter().map(|p| p.anchors.len().min(MAX_INPUT + 1)).sum();
        if anchors == 0 || anchors > MAX_INPUT || !spend(&mut work.expansion, anchors) {
            return;
        }
        let line = path.to_bezpath();
        if !bounded(&line) {
            return;
        }
        let Some(bounds) = path.bounds().filter(|bounds| keeps(*bounds)) else { return };
        let width = aligned_width(stroke, is_closed(&line));
        let reach = width * stroke.miter_limit.max(2.0) * if stroke.profile.is_some() { 16.0 } else { 1.0 };
        if visible.is_some_and(|area| !overlaps(bounds.inflate(reach, reach), area)) || !charge_outline(&line, stroke, work) {
            return;
        }
        #[cfg(test)]
        {
            self.expansions += 1;
        }
        let band = line_outline(&line, stroke, width, OUTLINE_TOL);
        let Some(outline) = boundary(path, rule, &line, &band, stroke.align, work) else { return };
        let room = MAX_TARGET_SEGMENTS - self.segments.len();
        if outline.subpaths.len() > room || outline.subpaths.iter().map(|p| p.anchors.len() + 2).sum::<usize>() > room {
            return;
        }
        let curves = outline.to_bezpath();
        if bounded(&curves) {
            self.segments.extend(curves.segments().map(|segment| (segment.bounding_box(), segment)));
        }
    }

    pub(super) fn nearest(&self, point: Point, tolerance: f64) -> Option<Point> {
        self.nearest_on_segment(point, tolerance).map(|(point, _)| point)
    }

    fn nearest_on_segment(&self, point: Point, tolerance: f64) -> Option<(Point, PathSeg)> {
        self.segments
            .iter()
            .filter(|(bounds, _)| bounds.inflate(tolerance, tolerance).contains(point))
            .map(|(_, seg)| (seg, seg.nearest(point, 1e-6)))
            .filter(|(_, n)| n.distance_sq <= tolerance * tolerance)
            .min_by(|a, b| a.1.distance_sq.total_cmp(&b.1.distance_sq))
            .map(|(seg, n)| (seg.eval(n.t), *seg))
    }

    /// Points on the dragged box and the grabbed point can touch the painted contour. Also check
    /// contour ends against the box's sides, for a short stroke opposite a longer dragged edge.
    pub(super) fn move_contact(&self, held: Point, r: Rect, tol: f64) -> Option<(Vec2, Point, PathSeg)> {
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
        let points = points.into_iter().filter_map(|p| self.nearest_on_segment(p, tol).map(|(q, seg)| (q - p, q, seg)));
        let ends = self.segments.iter().filter(|(bounds, _)| overlaps(*bounds, r.inflate(tol, tol))).flat_map(|(_, seg)| {
            [seg.start(), seg.end()].into_iter().flat_map(move |q| {
                let x = q.x.clamp(r.x0, r.x1);
                let y = q.y.clamp(r.y0, r.y1);
                [Point::new(x, r.y0), Point::new(x, r.y1), Point::new(r.x0, y), Point::new(r.x1, y)].map(|p| (q - p, q, *seg))
            })
        });
        points.chain(ends).filter(|(d, ..)| d.hypot2() <= tol * tol).min_by(|a, b| a.0.hypot2().total_cmp(&b.0.hypot2()))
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

fn boundary(path: &PathData, rule: FillRule, line: &BezPath, band: &BezPath, align: StrokeAlign, work: &mut Work) -> Option<PathData> {
    let aligned = align != StrokeAlign::Center && is_closed(line);
    let n = band.elements().len() + if aligned { line.elements().len() } else { 0 };
    if n > MAX_BOUNDARY_INPUT || !spend(&mut work.boundary, n * n) || !bounded(band) {
        return None;
    }
    let band = PathData::from_bezpath(band);
    let inputs = [(&band, FillRule::NonZero), (path, rule)];
    vectorcraft_pathops::try_boolean_n(&inputs[..if aligned { 2 } else { 1 }], |inside| {
        inside.contains(&0) && (!aligned || (align == StrokeAlign::Inside) == inside.contains(&1))
    })
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ToolContext;
    use crate::guides::{DrawSnap, Targets};
    use crate::testutil::{cx, doc_with_rect, paint};
    use vectorcraft_doc::{Appearance, Selection, WidthProfile};

    #[test]
    fn stroke_preparation_is_charged_before_sampling_and_expansion() {
        let (mut doc, rect) = doc_with_rect();
        doc.node_mut(rect).unwrap().appearance.stroke_mut().unwrap().width = 10.0;
        let layer = doc.layers[0].id;
        let oversized = doc.alloc_id();
        let points: Vec<_> = (0..=MAX_INPUT).map(|i| Point::new(250.0 + i as f64, 275.0 + (i % 2) as f64)).collect();
        let path = PathData::single(craft_geom::SubPath::polyline(&points, false));
        doc.insert(Some(layer), 1, Node::path(oversized, path, Appearance::default_art())).unwrap();
        let targets = StrokeTargets::gather(&doc.layers, &[], None, |_| true);
        assert_eq!(targets.visits, 3);
        assert_eq!(targets.expansions, 1);
        assert!(targets.nearest(Point::new(95.5, 137.0), 1.0).unwrap().distance(Point::new(95.0, 137.0)) < 1e-6);

        let mut line = BezPath::new();
        line.move_to((300.0, 300.0));
        line.curve_to((310.0, 315.0), (325.0, 315.0), (335.0, 300.0));
        line.curve_to((345.0, 285.0), (360.0, 285.0), (370.0, 300.0));
        let mut appearance = Appearance::default_art();
        appearance.stroke_mut().unwrap().profile = Some(WidthProfile::default());
        let stroke = appearance.stroke().unwrap();
        let mut spent = Work { visits: 1, expansion: MAX_EXPANSION, profile_curves: 1, boundary: MAX_BOUNDARY_WORK };
        assert!(!charge_outline(&line, stroke, &mut spent));
        assert_eq!(spent.profile_curves, 1);
        assert_eq!(spent.expansion, MAX_EXPANSION - line.elements().len() - 2 * 512);
        let mut enough = Work { profile_curves: 2, ..spent };
        assert!(charge_outline(&line, stroke, &mut enough));
        assert_eq!(enough.profile_curves, 0);
    }

    #[test]
    fn the_stroke_scan_cap_leaves_ordinary_anchors_usable() {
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
        assert_eq!(targets.stroke_edges.visits, MAX_VISITS);
        assert_eq!(targets.stroke_edges.expansions, 0);
        assert_eq!(DrawSnap::default().press(&cx, Point::new(101.0, 99.0), &[], None), Point::new(100.0, 100.0));
    }
}
