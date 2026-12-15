//! Bounded painted-silhouette measurements for the Align panel's optical mode.
//!
//! This deliberately accepts only visible, filled Path, Compound, and Text roots with no
//! appearance effects or active strokes. Curves are flattened at a fixed document tolerance;
//! callers must surface that limit and reject the whole selection when any root is unsupported.

use craft_geom::{FillRule, PathData, Point, Rect};
use kurbo::PathEl;
use vectorcraft_doc::color::Paint;
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeKind};

const FLATNESS: f64 = 0.001;
const MAX_EDGES: usize = 2000;
const MAX_SELECTION_INPUT_SEGMENTS: usize = 8192;
const MAX_SELECTION_FLATTENED_EDGES: usize = 8192;
const MAX_SELECTION_FLATTEN_WORK: usize = 8_388_608;
const MAX_OPTICAL_GEOMETRY_WORK: usize = 4_000_000;
pub const MAX_OPTICAL_ITEMS: usize = 256;

/// One selection-wide accounting record for optical extraction, measurement and placement.
///
/// Flatten work is precharged by the pinned flattener's per-curve ceiling before it is called.
/// Geometry work is shared by contour validation and spacing, so a selection cannot spend a full
/// quadratic budget at each stage independently.
#[derive(Default)]
pub struct WorkBudget {
    input_segments: usize,
    flattened_edges: usize,
    flatten_work: usize,
    geometry_work: usize,
}

impl WorkBudget {
    fn charge_input_segments(&mut self, segments: usize) -> Result<(), Unsupported> {
        if segments > MAX_EDGES {
            return Err(Unsupported::TooComplex);
        }
        self.input_segments = self.input_segments.checked_add(segments).ok_or(Unsupported::TooComplex)?;
        if self.input_segments > MAX_SELECTION_INPUT_SEGMENTS {
            return Err(Unsupported::TooComplex);
        }
        Ok(())
    }

    fn charge_flatten_work(&mut self, segments: usize) -> Result<(), Unsupported> {
        let bound = segments.checked_mul(craft_geom::MAX_FLATTEN_PER_CURVE as usize).ok_or(Unsupported::TooComplex)?;
        self.flatten_work = self.flatten_work.checked_add(bound).ok_or(Unsupported::TooComplex)?;
        if self.flatten_work > MAX_SELECTION_FLATTEN_WORK {
            return Err(Unsupported::TooComplex);
        }
        Ok(())
    }

    fn charge_flattened_edge(&mut self) -> bool {
        let Some(next) = self.flattened_edges.checked_add(1) else { return false };
        if next > MAX_SELECTION_FLATTENED_EDGES {
            return false;
        }
        self.flattened_edges = next;
        true
    }

    fn charge_geometry_work(&mut self, work: usize) -> Result<(), Unsupported> {
        self.geometry_work = self.geometry_work.checked_add(work).ok_or(Unsupported::TooComplex)?;
        if self.geometry_work > MAX_OPTICAL_GEOMETRY_WORK {
            return Err(Unsupported::TooComplex);
        }
        Ok(())
    }

    /// Charge the same bounded contour-comparison work used by silhouette measurement.
    pub fn charge_placement_work(&mut self, work: usize) -> Option<()> {
        self.charge_geometry_work(work).ok()
    }
}

#[derive(Clone, Debug)]
pub struct Silhouette {
    pub contours: Vec<Vec<Point>>,
    pub fill_rule: FillRule,
    pub area: f64,
    pub centroid: Point,
    pub bounds: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsupported {
    NodeKind,
    Appearance,
    Empty,
    OpenContour,
    Degenerate,
    TooComplex,
    IntersectingContours,
}

/// Measures the complete filled outline of one standalone shape or text object.
///
/// Group composition, clipping, strokes, and effect output are intentionally refused. Path,
/// compound, and glyph outlines are read after their document transforms have been applied by the
/// document model. No bounds fallback is provided.
pub fn silhouette(doc: &Document, n: &Node) -> Result<Silhouette, Unsupported> {
    silhouette_with_budget(doc, n, &mut WorkBudget::default())
}

/// Measure one selected root while charging its work to the shared selection budget.
pub fn silhouette_with_budget(doc: &Document, n: &Node, budget: &mut WorkBudget) -> Result<Silhouette, Unsupported> {
    if !matches!(&n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } | NodeKind::Text(_)) {
        return Err(Unsupported::NodeKind);
    }
    if let NodeKind::Text(t) = &n.kind {
        if matches!(t.kind, vectorcraft_doc::TextKind::OnPath { .. })
            || t.type_path_paint.is_some()
            || t.runs.iter().any(|run| {
                run.inline.is_some()
                    || !matches!(&run.style.fill, Paint::Solid { .. })
                    || run.style.has_stroke()
                    || run.style.underline
                    || run.style.strikethrough
            })
        {
            return Err(Unsupported::Appearance);
        }
    }
    if !n.visible
        || n.opacity != 1.0
        || n.blend != Default::default()
        || !n.appearance.effects.is_empty()
        || n.extras().mask.is_some()
        || n.extras().perspective.is_some()
    {
        return Err(Unsupported::Appearance);
    }
    let mut has_fill = false;
    for item in &n.appearance.items {
        if !item.visible() || item.paint().is_none() || item.opacity() == 0.0 {
            continue;
        }
        if !item.effects().is_empty() || item.opacity() != 1.0 || item.blend() != Default::default() {
            return Err(Unsupported::Appearance);
        }
        match item {
            AppearanceItem::Fill(fill) if matches!(&fill.paint, Paint::Solid { .. }) => has_fill = true,
            AppearanceItem::Fill(_) => return Err(Unsupported::Appearance),
            AppearanceItem::Stroke(_) => return Err(Unsupported::Appearance),
        }
    }
    if !has_fill && !matches!(&n.kind, NodeKind::Text(_)) {
        return Err(Unsupported::Appearance);
    }

    budget.charge_input_segments(input_segments(n))?;
    let shapes = vectorcraft_effects_shapes(doc, n);
    if shapes.is_empty() {
        return Err(Unsupported::Empty);
    }
    let source_segments = shapes
        .iter()
        .try_fold(0usize, |total, (path, _)| {
            let segments = path.subpaths.iter().map(|subpath| subpath.segment_count()).fold(0usize, usize::saturating_add);
            total.checked_add(segments)
        })
        .ok_or(Unsupported::TooComplex)?;
    budget.charge_flatten_work(source_segments)?;
    let (mut contours, mut rule) = (Vec::new(), None);
    let mut root_edges = 0usize;
    let mut too_complex = false;
    for (path, fill_rule) in shapes {
        if rule.is_some_and(|old| old != fill_rule) {
            return Err(Unsupported::Appearance);
        }
        rule = Some(fill_rule);
        let bezpath = path.to_bezpath();
        let (mut current, mut malformed) = (Vec::new(), false);
        craft_geom::flatten(bezpath.elements().iter().copied(), FLATNESS, |el| match el {
            PathEl::MoveTo(p) => {
                if too_complex {
                    return;
                }
                if !current.is_empty() {
                    malformed = true;
                }
                current = vec![Point::new(p.x, p.y)];
            }
            PathEl::LineTo(p) => {
                if too_complex {
                    return;
                }
                if root_edges >= MAX_EDGES || !budget.charge_flattened_edge() {
                    too_complex = true;
                } else {
                    root_edges += 1;
                    current.push(Point::new(p.x, p.y));
                }
            }
            PathEl::ClosePath => {
                if too_complex {
                    return;
                }
                if current.first().is_some_and(|first| current.last().is_some_and(|last| first.distance(*last) > 1e-12))
                    && let Some(first) = current.first().copied()
                {
                    if root_edges >= MAX_EDGES || !budget.charge_flattened_edge() {
                        too_complex = true;
                        return;
                    }
                    root_edges += 1;
                    current.push(first);
                }
                if current.len() >= 3 {
                    if contours.len() >= 64 {
                        too_complex = true;
                        return;
                    }
                    contours.push(std::mem::take(&mut current));
                }
            }
            PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p) => {
                if !too_complex {
                    malformed = true;
                    current.push(Point::new(p.x, p.y));
                }
            }
        });
        if too_complex {
            return Err(Unsupported::TooComplex);
        }
        if malformed || !current.is_empty() {
            return Err(Unsupported::OpenContour);
        }
        if contours.iter().map(|c| c.len().saturating_sub(1)).sum::<usize>() > MAX_EDGES {
            return Err(Unsupported::TooComplex);
        }
    }
    if contours.is_empty() {
        return Err(Unsupported::Empty);
    }
    let edges = contours.iter().map(|c| c.len().saturating_sub(1)).sum::<usize>();
    budget.charge_geometry_work(edges.checked_mul(edges).ok_or(Unsupported::TooComplex)?)?;
    if contours.iter().any(|c| self_intersects(c)) {
        return Err(Unsupported::IntersectingContours);
    }
    measure_contours(contours, rule.unwrap_or(FillRule::NonZero))
}

fn input_segments(n: &Node) -> usize {
    match &n.kind {
        NodeKind::Path { guide: false, path, .. } => path.subpaths.iter().map(|subpath| subpath.segment_count()).fold(0usize, usize::saturating_add),
        NodeKind::Compound { children, .. } => children
            .iter()
            .filter_map(|child| child.path_data())
            .flat_map(|path| path.subpaths.iter())
            .map(|subpath| subpath.segment_count())
            .fold(0usize, usize::saturating_add),
        NodeKind::Text(text) => text.runs.iter().map(|run| run.text.len()).fold(0usize, usize::saturating_add),
        _ => 0,
    }
}

// Root paths retain their root fill rule, compounds use their compound rule, and text uses the
// document's transformed glyph outlines. Container and effect cases remain explicitly unsupported.
fn vectorcraft_effects_shapes(_doc: &Document, n: &Node) -> Vec<(PathData, FillRule)> {
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => crate::reshape::leaf_geometry(n).into_iter().collect(),
        NodeKind::Text(text) => {
            let (_, outlines) = crate::reshape::glyph_outlines(text);
            if outlines.elements().is_empty() {
                Vec::new()
            } else {
                vec![(PathData::from_bezpath(&outlines).transformed(text.xf), FillRule::NonZero)]
            }
        }
        _ => Vec::new(),
    }
}

fn measure_contours(contours: Vec<Vec<Point>>, rule: FillRule) -> Result<Silhouette, Unsupported> {
    let mut stats = Vec::with_capacity(contours.len());
    for points in &contours {
        if points.len() < 4 {
            return Err(Unsupported::Degenerate);
        }
        if points.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) {
            return Err(Unsupported::Degenerate);
        }
        let mut twice = 0.0;
        let mut sx = 0.0;
        let mut sy = 0.0;
        let origin = points[0];
        for edge in points.windows(2) {
            let a = Point::new(edge[0].x - origin.x, edge[0].y - origin.y);
            let b = Point::new(edge[1].x - origin.x, edge[1].y - origin.y);
            let cross = a.x * b.y - b.x * a.y;
            twice += cross;
            sx += (a.x + b.x) * cross;
            sy += (a.y + b.y) * cross;
        }
        if !twice.is_finite() || twice.abs() <= 1e-12 {
            return Err(Unsupported::Degenerate);
        }
        let bounds = points
            .iter()
            .fold(None, |r: Option<Rect>, p| {
                Some(r.map_or(Rect::new(p.x, p.y, p.x, p.y), |r| Rect::new(r.x0.min(p.x), r.y0.min(p.y), r.x1.max(p.x), r.y1.max(p.y))))
            })
            .ok_or(Unsupported::Degenerate)?;
        stats.push((twice * 0.5, Point::new(origin.x + sx / (3.0 * twice), origin.y + sy / (3.0 * twice)), bounds));
    }
    for i in 0..contours.len() {
        for j in i + 1..contours.len() {
            if contours_intersect(&contours[i], &contours[j]) {
                return Err(Unsupported::IntersectingContours);
            }
        }
    }
    let mut weights = vec![0.0; contours.len()];
    for i in 0..contours.len() {
        let p = contours[i][0];
        let ancestors: Vec<usize> = (0..contours.len()).filter(|&j| j != i && contains(&contours[j], p)).collect();
        let parent = ancestors.iter().copied().min_by(|&a, &b| stats[a].2.width().total_cmp(&stats[b].2.width()));
        let mut chain = Vec::new();
        let mut at = parent;
        while let Some(k) = at {
            chain.push(k);
            at = (0..contours.len())
                .filter(|&j| j != i && j != k && contains(&contours[j], contours[k][0]))
                .min_by(|&a, &b| stats[a].2.width().total_cmp(&stats[b].2.width()));
        }
        let outside = match rule {
            FillRule::EvenOdd => chain.len() % 2 != 0,
            FillRule::NonZero => chain.iter().map(|&k| stats[k].0.signum() as i32).sum::<i32>() != 0,
        };
        let inside = match rule {
            FillRule::EvenOdd => !outside,
            FillRule::NonZero => {
                let winding = chain.iter().map(|&k| stats[k].0.signum() as i32).sum::<i32>() + stats[i].0.signum() as i32;
                winding != 0
            }
        };
        weights[i] = f64::from(inside as i8 - outside as i8);
    }
    let mut area = 0.0;
    let (mut mx, mut my) = (0.0, 0.0);
    let mut bounds = None;
    for (i, (signed_area, center, b)) in stats.iter().enumerate() {
        let contribution = weights[i] * signed_area.abs();
        area += contribution;
        mx += contribution * center.x;
        my += contribution * center.y;
        bounds = Some(bounds.map_or(*b, |r: Rect| r.union(*b)));
    }
    if !area.is_finite() || area <= 1e-12 || !mx.is_finite() || !my.is_finite() {
        return Err(Unsupported::Degenerate);
    }
    Ok(Silhouette { contours, fill_rule: rule, area, centroid: Point::new(mx / area, my / area), bounds: bounds.ok_or(Unsupported::Empty)? })
}

fn contains(poly: &[Point], p: Point) -> bool {
    let mut inside = false;
    for edge in poly.windows(2) {
        let (a, b) = (edge[0], edge[1]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
    }
    inside
}

fn contours_intersect(a: &[Point], b: &[Point]) -> bool {
    for x in a.windows(2) {
        for y in b.windows(2) {
            if segments_intersect(x[0], x[1], y[0], y[1]) {
                return true;
            }
        }
    }
    false
}

fn self_intersects(poly: &[Point]) -> bool {
    let n = poly.len().saturating_sub(1);
    for i in 0..n {
        for j in (i + 1)..n {
            if j == i + 1 || (i == 0 && j + 1 == n) {
                continue;
            }
            if segments_intersect(poly[i], poly[i + 1], poly[j], poly[j + 1]) {
                return true;
            }
        }
    }
    false
}

fn segments_intersect(a: Point, b: Point, c: Point, d: Point) -> bool {
    let cross = |u: Point, v: Point, w: Point| (v.x - u.x) * (w.y - u.y) - (v.y - u.y) * (w.x - u.x);
    let (ab_c, ab_d, cd_a, cd_b) = (cross(a, b, c), cross(a, b, d), cross(c, d, a), cross(c, d, b));
    let on = |p: Point, x: Point, y: Point| {
        p.x >= x.x.min(y.x) - 1e-12 && p.x <= x.x.max(y.x) + 1e-12 && p.y >= x.y.min(y.y) - 1e-12 && p.y <= x.y.max(y.y) + 1e-12
    };
    (ab_c.abs() <= 1e-12 && on(c, a, b))
        || (ab_d.abs() <= 1e-12 && on(d, a, b))
        || (cd_a.abs() <= 1e-12 && on(a, c, d))
        || (cd_b.abs() <= 1e-12 && on(b, c, d))
        || ((ab_c > 0.0) != (ab_d > 0.0) && (cd_a > 0.0) != (cd_b > 0.0))
}

/// Minimum distance between every pair of flattened boundary segments.
pub fn contour_distance(a: &Silhouette, b: &Silhouette) -> f64 {
    let mut best = f64::INFINITY;
    for pa in &a.contours {
        for ea in pa.windows(2) {
            for pb in &b.contours {
                for eb in pb.windows(2) {
                    best = best.min(segment_distance(ea[0], ea[1], eb[0], eb[1]));
                }
            }
        }
    }
    best
}

/// Smallest non-negative x or y translation of `b` that reaches `gap` from `a`.
pub fn clearance_shift(a: &Silhouette, b: &Silhouette, horizontal: bool, gap: f64) -> Option<f64> {
    if !gap.is_finite() || gap < 0.0 {
        return None;
    }
    let acceptable = |candidate: &Silhouette| !filled_overlap(a, candidate) && contour_distance(a, candidate) >= gap;
    if acceptable(b) {
        return Some(0.0);
    }
    let move_by = |delta: f64| {
        let mut moved = b.clone();
        for contour in &mut moved.contours {
            for point in contour {
                if horizontal { point.x += delta } else { point.y += delta }
            }
        }
        moved.bounds = if horizontal {
            Rect::new(b.bounds.x0 + delta, b.bounds.y0, b.bounds.x1 + delta, b.bounds.y1)
        } else {
            Rect::new(b.bounds.x0, b.bounds.y0 + delta, b.bounds.x1, b.bounds.y1 + delta)
        };
        moved
    };
    let mut high = 1.0;
    while high < 1.0e9 && !acceptable(&move_by(high)) {
        high *= 2.0;
    }
    if high >= 1.0e9 && !acceptable(&move_by(high)) {
        return None;
    }
    let (mut low, mut upper) = (0.0, high);
    for _ in 0..64 {
        let mid = (low + upper) * 0.5;
        if acceptable(&move_by(mid)) {
            upper = mid;
        } else {
            low = mid;
        }
    }
    upper.is_finite().then_some(upper)
}

/// Whether the fill regions of two measured silhouettes overlap or touch.
pub fn filled_overlap(a: &Silhouette, b: &Silhouette) -> bool {
    if a.contours.iter().flatten().any(|&p| filled_contains(b, p)) || b.contours.iter().flatten().any(|&p| filled_contains(a, p)) {
        return true;
    }
    a.contours.iter().any(|pa| b.contours.iter().any(|pb| contours_intersect(pa, pb)))
}

fn filled_contains(shape: &Silhouette, p: Point) -> bool {
    match shape.fill_rule {
        FillRule::EvenOdd => shape.contours.iter().filter(|c| contains(c, p)).count() % 2 != 0,
        FillRule::NonZero => shape.contours.iter().map(|c| winding_number(c, p)).sum::<i32>() != 0,
    }
}

fn winding_number(poly: &[Point], p: Point) -> i32 {
    let mut winding = 0;
    for edge in poly.windows(2) {
        let (a, b) = (edge[0], edge[1]);
        let cross = (b.x - a.x) * (p.y - a.y) - (p.x - a.x) * (b.y - a.y);
        if a.y <= p.y && b.y > p.y && cross > 0.0 {
            winding += 1;
        } else if a.y > p.y && b.y <= p.y && cross < 0.0 {
            winding -= 1;
        }
    }
    winding
}

fn segment_distance(a: Point, b: Point, c: Point, d: Point) -> f64 {
    if segments_intersect(a, b, c, d) {
        return 0.0;
    }
    point_segment_distance(a, c, d).min(point_segment_distance(b, c, d)).min(point_segment_distance(c, a, b)).min(point_segment_distance(d, a, b))
}

fn point_segment_distance(p: Point, a: Point, b: Point) -> f64 {
    let v = b - a;
    let denom = v.dot(v);
    if denom <= 1e-24 {
        return p.distance(a);
    }
    let t = ((p - a).dot(v) / denom).clamp(0.0, 1.0);
    p.distance(a + v * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{Affine, Vec2};
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, CharStyle, NodeId, TextObject};

    fn contour(points: &[(f64, f64)]) -> Vec<Point> {
        let mut out: Vec<_> = points.iter().map(|&(x, y)| Point::new(x, y)).collect();
        if out.first() != out.last() {
            out.push(out[0]);
        }
        out
    }

    #[test]
    fn optical_star_centroid_differs_from_its_bounds_center() {
        let r = 10.0 * (3.0 - 5.0_f64.sqrt()) / 2.0;
        let points: Vec<_> = (0..10)
            .map(|i| {
                let angle = (90.0 + 36.0 * i as f64).to_radians();
                let radius = if i % 2 == 0 { 10.0 } else { r };
                Point::new(radius * angle.cos(), radius * angle.sin())
            })
            .collect();
        let star = measure_contours(vec![contour(&points.iter().map(|p| (p.x, p.y)).collect::<Vec<_>>())], FillRule::NonZero).unwrap();
        assert!(star.centroid.x.abs() < 1e-10 && star.centroid.y.abs() < 1e-10);
        assert!((star.bounds.center().y - 5.0 * (1.0 - 36.0_f64.to_radians().cos())).abs() < 1e-8);
    }

    #[test]
    fn optical_gap_uses_sloped_triangle_contours() {
        let a = measure_contours(vec![contour(&[(0.0, 0.0), (2.0, 0.0), (1.0, 2.0)])], FillRule::NonZero).unwrap();
        let b = measure_contours(vec![contour(&[(1.0, 2.0), (3.0, 2.0), (2.0, 0.0)])], FillRule::NonZero).unwrap();
        let delta = clearance_shift(&a, &b, true, 0.25).unwrap();
        assert!((delta - 5.0_f64.sqrt() / 8.0).abs() < 1e-8);
        assert!(a.bounds.x1 > b.bounds.x0 + delta);
    }

    #[test]
    fn optical_centroid_accounts_for_compound_hole() {
        let outer = contour(&[(0.0, 0.0), (4.0, 0.0), (4.0, 4.0), (0.0, 4.0)]);
        let hole = contour(&[(0.5, 0.5), (0.5, 1.5), (1.5, 1.5), (1.5, 0.5)]);
        let shape = measure_contours(vec![outer, hole], FillRule::EvenOdd).unwrap();
        assert!((shape.centroid.x - 31.0 / 15.0).abs() < 1e-10);
        assert!((shape.centroid.y - 31.0 / 15.0).abs() < 1e-10);
    }

    #[test]
    fn optical_centroid_uses_local_coordinates_for_small_distant_contours() {
        let origin = 2_000_000.0;
        let side = 1.0 / 1024.0;
        let shape = measure_contours(
            vec![contour(&[(origin, origin), (origin + side, origin), (origin + side, origin + side), (origin, origin + side)])],
            FillRule::NonZero,
        )
        .unwrap();
        assert!((shape.area - side * side).abs() < 1e-14);
        assert!((shape.centroid.x - (origin + side / 2.0)).abs() < 1e-9);
        assert!((shape.centroid.y - (origin + side / 2.0)).abs() < 1e-9);
    }

    #[test]
    fn intersecting_or_zero_area_contours_are_refused() {
        let crossing = vec![contour(&[(0.0, 0.0), (3.0, 0.0), (3.0, 3.0), (0.0, 3.0)]), contour(&[(2.0, 1.0), (4.0, 1.0), (4.0, 2.0), (2.0, 2.0)])];
        assert_eq!(measure_contours(crossing, FillRule::NonZero).unwrap_err(), Unsupported::IntersectingContours);
        assert_eq!(measure_contours(vec![contour(&[(0.0, 0.0), (1.0, 1.0), (2.0, 2.0)])], FillRule::NonZero).unwrap_err(), Unsupported::Degenerate);
    }

    #[test]
    fn silhouette_reads_standalone_path_and_transformed_text_roots() {
        let doc = Document::new(100.0, 100.0);
        let path = Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 4.0)), Appearance::default_art());
        let shape = silhouette(&doc, &path).unwrap();
        assert!((shape.area - 16.0).abs() < 1e-10);
        assert_eq!(shape.centroid, Point::new(2.0, 2.0));

        if vectorcraft_text::CRAFT_FONTS.is_empty() {
            return;
        }
        let style = CharStyle { size: 12.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
        let local = TextObject::point(Point::ZERO, "A", style);
        let local_node = Node::new(NodeId(2), NodeKind::Text(Box::new(local.clone())));
        let local_shape = silhouette(&doc, &local_node).unwrap();
        let mut transformed = local;
        transformed.xf = Affine::translate(Vec2::new(13.0, 17.0));
        let transformed_node = Node::new(NodeId(3), NodeKind::Text(Box::new(transformed)));
        let transformed_shape = silhouette(&doc, &transformed_node).unwrap();
        assert!((transformed_shape.centroid.x - local_shape.centroid.x - 13.0).abs() < 1e-8);
        assert!((transformed_shape.centroid.y - local_shape.centroid.y - 17.0).abs() < 1e-8);
    }

    #[test]
    fn silhouette_applies_compound_even_odd_rule_to_all_child_contours() {
        let doc = Document::new(100.0, 100.0);
        let mut geometry = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 4.0));
        geometry.subpaths.extend(craft_geom::shapes::rectangle(Rect::new(0.5, 0.5, 1.5, 1.5)).subpaths);
        let children = geometry
            .subpaths
            .into_iter()
            .enumerate()
            .map(|(index, subpath)| Arc::new(Node::path(NodeId(10 + index as u64), PathData::single(subpath), Appearance::default_art())))
            .collect();
        let mut compound = Node::path(NodeId(1), PathData::default(), Appearance::default_art());
        compound.kind = NodeKind::Compound { children, rule: FillRule::EvenOdd };
        let shape = silhouette(&doc, &compound).unwrap();
        assert!((shape.area - 15.0).abs() < 1e-10);
        assert!((shape.centroid.x - 31.0 / 15.0).abs() < 1e-10);
        assert!((shape.centroid.y - 31.0 / 15.0).abs() < 1e-10);
    }

    #[test]
    fn optical_work_budget_caps_root_selection_flattening_and_pair_checks() {
        let mut budget = WorkBudget::default();
        assert_eq!(budget.charge_input_segments(MAX_EDGES + 1), Err(Unsupported::TooComplex));

        let mut budget = WorkBudget::default();
        for _ in 0..4 {
            budget.charge_input_segments(MAX_EDGES).unwrap();
        }
        assert_eq!(budget.charge_input_segments(193), Err(Unsupported::TooComplex));

        let mut budget = WorkBudget::default();
        budget.charge_flatten_work(MAX_SELECTION_FLATTEN_WORK / craft_geom::MAX_FLATTEN_PER_CURVE as usize).unwrap();
        assert_eq!(budget.charge_flatten_work(1), Err(Unsupported::TooComplex));
        assert_eq!(budget.charge_geometry_work(MAX_OPTICAL_GEOMETRY_WORK + 1), Err(Unsupported::TooComplex));
    }
}
