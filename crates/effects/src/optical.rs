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
        || n.appearance.blend != Default::default()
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

    let shapes = vectorcraft_effects_shapes(doc, n);
    if shapes.is_empty() {
        return Err(Unsupported::Empty);
    }
    let (mut contours, mut rule) = (Vec::new(), None);
    for (path, fill_rule) in shapes {
        if rule.is_some_and(|old| old != fill_rule) {
            return Err(Unsupported::Appearance);
        }
        rule = Some(fill_rule);
        let path = path.to_bezpath();
        let (mut current, mut malformed) = (Vec::new(), false);
        craft_geom::flatten(path.elements().iter().copied(), FLATNESS, |el| match el {
            PathEl::MoveTo(p) => {
                if !current.is_empty() {
                    malformed = true;
                }
                current = vec![Point::new(p.x, p.y)];
            }
            PathEl::LineTo(p) => current.push(Point::new(p.x, p.y)),
            PathEl::ClosePath => {
                if current.first().is_some_and(|first| current.last().is_some_and(|last| first.distance(*last) > 1e-12))
                    && let Some(first) = current.first().copied()
                {
                    current.push(first);
                }
                if current.len() >= 3 {
                    contours.push(std::mem::take(&mut current));
                }
            }
            PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p) => current.push(Point::new(p.x, p.y)),
        });
        if malformed || !current.is_empty() {
            return Err(Unsupported::OpenContour);
        }
        if contours.len() > 64 || contours.iter().map(|c| c.len().saturating_sub(1)).sum::<usize>() > MAX_EDGES {
            return Err(Unsupported::TooComplex);
        }
    }
    if contours.is_empty() {
        return Err(Unsupported::Empty);
    }
    if contours.iter().any(|c| self_intersects(c)) {
        return Err(Unsupported::IntersectingContours);
    }
    measure_contours(contours, rule.unwrap_or(FillRule::NonZero))
}

// `member_shapes` is the app's existing glyph-outline and compound-fill-rule seam. Its geometry
// contract intentionally omits unsupported image/symbol/group cases above.
fn vectorcraft_effects_shapes(doc: &Document, n: &Node) -> Vec<(PathData, FillRule)> {
    crate::member_shapes(Some(doc), n)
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
        for edge in points.windows(2) {
            let cross = edge[0].x * edge[1].y - edge[1].x * edge[0].y;
            twice += cross;
            sx += (edge[0].x + edge[1].x) * cross;
            sy += (edge[0].y + edge[1].y) * cross;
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
        stats.push((twice * 0.5, Point::new(sx / (3.0 * twice), sy / (3.0 * twice)), bounds));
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
    fn intersecting_or_zero_area_contours_are_refused() {
        let crossing = vec![contour(&[(0.0, 0.0), (3.0, 0.0), (3.0, 3.0), (0.0, 3.0)]), contour(&[(2.0, 1.0), (4.0, 1.0), (4.0, 2.0), (2.0, 2.0)])];
        assert_eq!(measure_contours(crossing, FillRule::NonZero).unwrap_err(), Unsupported::IntersectingContours);
        assert_eq!(measure_contours(vec![contour(&[(0.0, 0.0), (1.0, 1.0), (2.0, 2.0)])], FillRule::NonZero).unwrap_err(), Unsupported::Degenerate);
    }
}
