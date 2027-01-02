//! The gaps a stroke leaves inside its own shape. The two sides of a stroke about as wide as the
//! stem of a letter all but meet along the middle of the stem, and the stroke's area has a narrow
//! hole there. A bevel would open such a hole into a groove as wide as the bevel, so the solid's
//! walls stay straight there ([`vectorcraft_three_d::Extrude::upright_holes`]).

use craft_geom::{BezPath, FillRule, Line, PathData, Point, Rect, Shape, SubPath};
use vectorcraft_doc::{AppearanceItem, StrokeAlign};
use vectorcraft_three_d::spend_geometry_work;

use crate::stroke::ends_closed;

/// The widest gap, as a share of the stroke's width. Where two stems as wide as the stroke cross,
/// the gap is the area between four quarter circles, (4 - π) / 2π = 0.137 of the width across on
/// average. Slightly wider stems leave a little more.
const WIDEST: f64 = 1.0 / 6.0;

/// How far the limit stays below the width of the narrowest hole of the art, as a share of that
/// width, for the rounding of the solid's own measure of the hole.
const CLEAR: f64 = 0.9;

/// How far a measured length may be from the length of the curve, in points.
const LENGTH_TOLERANCE: f64 = 1e-4;

/// The steps of 3D geometry one anchor of the stroke's area counts as: its curve measured, and
/// crossed by the lines that look for a point inside its contour.
const ANCHOR_WORK: usize = 8;

/// The most steps [`ClosedShape::contains`] takes for one shape: one for the bounds of each contour,
/// and [`WINDING_ELEMENT_WORK`] for each element of a contour around the point.
/// [`AreaContours::within`] takes at most as many for one area: one for the bounds of each contour
/// it compares, and [`ANCHOR_WORK`] for each anchor of a contour it returns.
const MAX_CONTAINMENT_STEPS: usize = 1 << 24;
const WINDING_ELEMENT_WORK: usize = 8;

/// The average width below which the holes of `area`, the area stroke `item` paints on `path`
/// (fill rule `rule`), are gaps inside both the closed contours' fill and the full path's fill.
/// The limit stays below the width of every narrow hole in the art so it keeps its bevel.
/// Returns zero for fills, when there are no gaps, or when a work budget runs out.
pub(super) fn width_limit(path: &PathData, rule: FillRule, item: &AppearanceItem, area: &PathData) -> f64 {
    let AppearanceItem::Stroke(stroke) = item else { return 0.0 };
    // A stroke outside its shape leaves the whole shape open. On a path that ends open, the
    // alignment has no effect and the stroke is centered.
    let outside = stroke.align == StrokeAlign::Outside && ends_closed(std::iter::once(path));
    if area.subpaths.len() < 2 || outside {
        return 0.0;
    }
    let anchors = area.subpaths.iter().map(|sp| sp.anchors.len()).fold(0usize, usize::saturating_add);
    if !spend_geometry_work(anchors.saturating_mul(ANCHOR_WORK)) {
        return 0.0;
    }
    let most = stroke.width * WIDEST;
    let mut shape = None;
    let mut contours = None;
    let mut gaps = false;
    let mut limit = most;
    // The holes run against the outlines. Subpath areas are measured relative to their start.
    let turn = area.subpaths.iter().map(SubPath::signed_area).sum::<f64>();
    for (contour, signed_area) in area.subpaths.iter().map(|c| (c, c.signed_area())).filter(|(_, a)| a * turn < 0.0) {
        let outline = PathData::new(vec![contour.clone()]).to_bezpath();
        let across = average_width(signed_area, &outline);
        if across >= most {
            continue;
        }
        let nested = contours.get_or_insert_with(|| AreaContours::of(area)).within(outline.bounding_box(), signed_area.abs());
        let Some(nested) = nested else { return 0.0 };
        // The edge of a hole can run along the shape's own edge, so a point off both decides. The
        // fill of an island in the hole says nothing about the hole, so the point is off islands too.
        let inside = match point_within(&outline, &nested) {
            Some(p) => match shape.get_or_insert_with(|| ClosedShape::of(path, rule)).contains(p) {
                Some(inside) => inside,
                None => return 0.0,
            },
            None => false,
        };
        if inside {
            gaps = true;
        } else {
            limit = limit.min(across * CLEAR);
        }
    }
    if gaps { limit } else { 0.0 }
}

/// Twice the absolute area over the perimeter of the outline.
fn average_width(signed_area: f64, outline: &BezPath) -> f64 {
    let length = outline.perimeter(LENGTH_TOLERANCE);
    if length > 0.0 { 2.0 * signed_area.abs() / length } else { 0.0 }
}

/// A point inside `outline`, outside every contour in `nested` and off their edges: halfway across
/// the widest such part of a line over the outline's shorter side. A line can touch a corner without
/// crossing the edge there, or run through a nested contour all the way, so up to three lines are
/// tried. `None` when none of them gives a point.
fn point_within(outline: &BezPath, nested: &[BezPath]) -> Option<Point> {
    let b = outline.bounding_box();
    [0.4871, 0.3137, 0.7219].into_iter().find_map(|share| {
        let (x, y) = (b.x0 + b.width() * share, b.y0 + b.height() * share);
        let line = if b.height() > b.width() { Line::new((b.x0 - 1.0, y), (b.x1 + 1.0, y)) } else { Line::new((x, b.y0 - 1.0), (x, b.y1 + 1.0)) };
        // Where the line crosses each contour. The outline is contour 0.
        let mut at: Vec<(f64, usize)> = Vec::new();
        for (i, contour) in std::iter::once(outline).chain(nested).enumerate() {
            at.extend(contour.segments().flat_map(|s| s.intersect_line(line)).map(|hit| (hit.line_t, i)));
        }
        at.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let (from, to) = widest_open_span(&at, nested.len() + 1)?;
        Some(line.p0.lerp(line.p1, (from + to) / 2.0)).filter(|p| outline.winding(*p) != 0 && nested.iter().all(|n| n.winding(*p) == 0))
    })
}

/// The widest span between two neighbors of `crossings` that is inside contour 0 and outside every
/// other one. `crossings` holds where a line crosses which of the `contours` contours, in order
/// along the line.
fn widest_open_span(crossings: &[(f64, usize)], contours: usize) -> Option<(f64, f64)> {
    let mut entered = vec![false; contours];
    let mut covers = 0usize;
    let mut widest: Option<(f64, f64)> = None;
    for (&(from, contour), &(to, _)) in crossings.iter().zip(crossings.iter().skip(1)) {
        entered[contour] = !entered[contour];
        if contour != 0 {
            covers = if entered[contour] { covers + 1 } else { covers - 1 };
        }
        if entered[0] && covers == 0 && widest.is_none_or(|(a, b)| to - from >= b - a) {
            widest = Some((from, to));
        }
    }
    widest
}

/// The contours of a stroke's area with their bounds and absolute areas, by the left edge of the
/// bounds.
struct AreaContours<'a> {
    by_left: Vec<(Rect, f64, &'a SubPath)>,
    steps: usize,
}

impl<'a> AreaContours<'a> {
    fn of(area: &'a PathData) -> Self {
        let bounds = |sp: &SubPath| {
            let mut contour = BezPath::new();
            sp.to_bezpath_into(&mut contour);
            contour.bounding_box()
        };
        let mut by_left: Vec<_> = area.subpaths.iter().map(|sp| (bounds(sp), sp.signed_area().abs(), sp)).collect();
        by_left.sort_by(|a, b| a.0.x0.total_cmp(&b.0.x0));
        Self { by_left, steps: MAX_CONTAINMENT_STEPS }
    }

    /// The contours that can be nested in a hole with these bounds and this absolute area: those
    /// within its bounds and smaller than it. One beside the hole can be among them, which covers no
    /// part of the hole. Returns `None` if a budget runs out.
    fn within(&mut self, hole: Rect, hole_area: f64) -> Option<Vec<BezPath>> {
        let from = self.by_left.partition_point(|c| c.0.x0 < hole.x0);
        let to = self.by_left.partition_point(|c| c.0.x0 <= hole.x1);
        let near = self.by_left.get(from..to)?;
        let is_nested = |b: Rect, area: f64| b.y0 >= hole.y0 && b.x1 <= hole.x1 && b.y1 <= hole.y1 && area < hole_area;
        let mut steps = self.steps.checked_sub(near.len())?;
        if !spend_geometry_work(near.len()) {
            return None;
        }
        let mut nested = Vec::new();
        for (_, _, sp) in near.iter().filter(|(b, area, _)| is_nested(*b, *area)) {
            let work = sp.anchors.len().saturating_mul(ANCHOR_WORK);
            steps = steps.checked_sub(work)?;
            if !spend_geometry_work(work) {
                return None;
            }
            let mut contour = BezPath::new();
            sp.to_bezpath_into(&mut contour);
            nested.push(contour);
        }
        self.steps = steps;
        Some(nested)
    }
}

/// The path's fill contours, with bounds and the original closed flags.
struct ClosedShape {
    contours: Vec<(Rect, BezPath, bool)>,
    rule: FillRule,
    steps: usize,
}

impl ClosedShape {
    fn of(path: &PathData, rule: FillRule) -> Self {
        let contours = path
            .subpaths
            .iter()
            .filter(|sp| sp.anchors.len() >= 2)
            .map(|sp| {
                let mut contour = BezPath::new();
                sp.to_bezpath_into(&mut contour);
                if !sp.closed {
                    contour.close_path();
                }
                (contour.bounding_box(), contour, sp.closed)
            })
            .collect();
        Self { contours, rule, steps: MAX_CONTAINMENT_STEPS }
    }

    /// Checks both the closed-only fill and the full fill. Returns `None` if a budget runs out.
    fn contains(&mut self, p: Point) -> Option<bool> {
        if self.steps == 0 {
            return None;
        }
        self.steps = self.steps.checked_sub(self.contours.len())?;
        if !spend_geometry_work(self.contours.len()) {
            return None;
        }
        let (mut closed_winding, mut full_winding) = (0, 0);
        for (_, contour, closed) in self.contours.iter().filter(|(bounds, _, _)| bounds.contains(p)) {
            let work = contour.elements().len().saturating_mul(WINDING_ELEMENT_WORK);
            self.steps = self.steps.checked_sub(work)?;
            if !spend_geometry_work(work) {
                return None;
            }
            let winding = contour.winding(p);
            full_winding += winding;
            if *closed {
                closed_winding += winding;
            }
        }
        let filled = |winding| match self.rule {
            FillRule::NonZero => winding != 0,
            FillRule::EvenOdd => winding % 2 != 0,
        };
        Some(filled(closed_winding) && filled(full_winding))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use vectorcraft_doc::color::{Color, Paint};
    use vectorcraft_doc::{LineCap, LineJoin, NodeId, StrokeLayer};

    use super::super::{
        CLASSIC_EXTRUDE, Cast, EXTRUDE, MAX_OBJECT_FACES, Profile, beveled_parts, built_solids, built_solids_cast, cast_built, cast_shadow, region,
        shadow, solid_parts, union_bounds,
    };
    use super::*;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> SubPath {
        SubPath::polyline(&[Point::new(x, y), Point::new(x + w, y), Point::new(x + w, y + h), Point::new(x, y + h)], true)
    }

    /// A stem a little wider than a 10 pt stroke, which leaves a gap 1.5 pt wide and 90 pt high.
    fn stem(x: f64) -> SubPath {
        rect(x, 0.0, 11.5, 100.0)
    }

    fn stroke(align: StrokeAlign) -> AppearanceItem {
        let layer = StrokeLayer { align, join: LineJoin::Round, ..StrokeLayer::new(Paint::solid(Color::BLACK), 10.0) };
        AppearanceItem::Stroke(layer)
    }

    fn limit(path: &PathData, item: &AppearanceItem) -> f64 {
        let (area, _) = region(path, FillRule::EvenOdd, item);
        width_limit(path, FillRule::EvenOdd, item, &area)
    }

    /// The bounds of the holes in the front cap of the stroke's solid on `path`, from the left,
    /// seen straight on.
    fn cap_holes(id: &str, path: &PathData, params: &serde_json::Value) -> Vec<Rect> {
        let shapes = [Profile::new(path.clone(), FillRule::EvenOdd, vec![stroke(StrokeAlign::Center)])];
        let mut p = json!({"depth": 20.0, "bevelWidth": 3.0, "bevelHeight": 3.0, "rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0});
        p.as_object_mut().unwrap().extend(params.as_object().unwrap().clone());
        let p = crate::merged_params(id, &p);
        let (parts, bounds) = beveled_parts(id, &p, &shapes, union_bounds(&shapes).unwrap());
        let solids: Vec<_> = built_solids(id, &p, &parts, bounds, MAX_OBJECT_FACES).map(|f| f.unwrap().unwrap()).collect();
        let contours: Vec<Rect> = solids
            .iter()
            .flatten()
            .filter(|f| f.contours.len() > 1)
            .flat_map(|f| &f.contours)
            .map(|c| c.iter().map(|q| Rect::from_points(*q, *q)).reduce(|a, b| a.union(b)).unwrap())
            .collect();
        let inside = |a: &Rect, b: &Rect| a.x0 > b.x0 && a.x1 < b.x1 && a.y0 > b.y0 && a.y1 < b.y1;
        let mut holes: Vec<Rect> = contours.iter().filter(|a| contours.iter().any(|b| inside(a, b))).copied().collect();
        holes.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        holes
    }

    fn near(a: Rect, b: Rect) -> bool {
        [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 0.01)
    }

    #[test]
    fn the_gap_search_retries_a_scan_through_a_retraced_edge() {
        // The first scan crosses the retraced edge between the two filled areas.
        let points = [(0.0, 0.0), (0.4, 0.0), (0.6, 0.0), (1.0, 0.0), (1.0, 0.25), (0.6, 0.25), (0.6, 0.0), (0.4, 0.0), (0.4, 0.25), (0.0, 0.25)];
        let outline = PathData::new(vec![SubPath::polyline(&points.map(Point::from), true)]).to_bezpath();
        let p = point_within(&outline, &[]).expect("a later line crosses the filled area");
        assert!(p.x > 0.0 && p.x < 0.4 && outline.winding(p) != 0, "{p:?}");
    }

    #[test]
    fn a_contour_without_area_has_no_inside_point() {
        let outline = PathData::new(vec![SubPath::polyline(&[Point::ZERO, Point::new(1.0, 0.0)], true)]).to_bezpath();
        assert_eq!(point_within(&outline, &[]), None);
    }

    /// The point is off the whole island in a hole, the open middle of the island's stroke included.
    #[test]
    fn the_point_in_a_hole_is_outside_the_islands_in_it() {
        let outline = |sp: SubPath| PathData::new(vec![sp]).to_bezpath();
        let hole = outline(rect(0.0, 0.0, 4.0, 40.0));
        let x = |nested: &[BezPath]| point_within(&hole, nested).map(|p| (p.x * 1000.0).round());
        assert_eq!(x(&[]), Some(2000.0));
        let ring = [outline(rect(0.5, 5.0, 2.5, 30.0)), outline(rect(1.0, 6.0, 1.5, 28.0))];
        assert_eq!(x(&ring), Some(3500.0));
        // An island over the first line alone leaves the next one free.
        assert_eq!(x(&[outline(rect(-1.0, 18.0, 6.0, 3.0))]), Some(2000.0));
        assert_eq!(x(&[outline(rect(-1.0, 5.0, 6.0, 30.0))]), None);
    }

    #[test]
    fn only_smaller_contours_within_a_hole_are_nested_in_it() {
        let hole = Rect::new(10.0, 10.0, 14.0, 50.0);
        let area = PathData::new(vec![
            rect(0.0, 0.0, 60.0, 60.0),
            rect(10.0, 10.0, 4.0, 40.0),
            rect(11.0, 20.0, 1.0, 2.0),
            rect(12.0, 45.0, 1.0, 9.0),
            rect(13.0, 20.0, 5.0, 2.0),
            rect(30.0, 20.0, 1.0, 2.0),
        ]);
        let mut contours = AreaContours::of(&area);
        let bounds = |nested: Vec<BezPath>| nested.iter().map(Shape::bounding_box).collect::<Vec<_>>();
        assert_eq!(contours.within(hole, 160.0).map(bounds), Some(vec![Rect::new(11.0, 20.0, 12.0, 22.0)]));
        // Four contours start in the hole's width, and the nested one has four anchors.
        let needed = 4 + 4 * ANCHOR_WORK;
        assert_eq!(MAX_CONTAINMENT_STEPS - contours.steps, needed);
        contours.steps = needed - 1;
        assert_eq!(contours.within(hole, 160.0).map(bounds), None);
        contours.steps = 3;
        assert_eq!(contours.within(hole, 160.0).map(bounds), None);
        contours.steps = needed;
        assert_eq!(vectorcraft_three_d::within_geometry_work(3, || contours.within(hole, 160.0).map(bounds)), None);
        assert_eq!(vectorcraft_three_d::within_geometry_work(4, || contours.within(hole, 160.0).map(bounds)), None);
    }

    /// A filled island in a counter leaves the counter a hole of the art, alone and beside a stem
    /// with a gap.
    #[test]
    fn an_island_in_a_counter_keeps_the_counters_bevel() {
        let item = stroke(StrokeAlign::Inside);
        let counter = vec![rect(0.0, 0.0, 80.0, 100.0), rect(30.0, 20.0, 1.5, 60.0)];
        // The first line that looks for a point crosses the counter at 20 + 60 * 0.4871 = 49.2.
        let island = rect(30.5, 48.7, 0.5, 1.0);
        let gapped = rect(200.0, 0.0, 21.5, 100.0);
        // The counter's average width is 2 * 90 / 123.
        let beside_a_gap = 2.0 * 90.0 / 123.0 * CLEAR;
        for (stems, expected) in [(vec![], 0.0), (vec![gapped], beside_a_gap)] {
            let plain = PathData::new([counter.clone(), stems].concat());
            let mut filled = plain.clone();
            filled.subpaths.push(island.clone());
            let (without, _) = region(&plain, FillRule::EvenOdd, &item);
            let (with, _) = region(&filled, FillRule::EvenOdd, &item);
            assert_eq!(with.subpaths.len(), without.subpaths.len() + 1);
            for (path, area) in [(&plain, &without), (&filled, &with)] {
                let limit = width_limit(path, FillRule::EvenOdd, &item, area);
                assert!((limit - expected).abs() < 0.01, "{limit} is not {expected}");
            }
        }
    }

    #[test]
    fn a_bevel_with_zero_depth_or_width_spends_no_work_on_gaps() {
        let shapes = [Profile::new(PathData::new(vec![stem(0.0)]), FillRule::EvenOdd, vec![stroke(StrokeAlign::Center)])];
        let bounds = union_bounds(&shapes).unwrap();
        let before = vectorcraft_three_d::geometry_work();
        solid_parts(&shapes, bounds);
        let outlining = vectorcraft_three_d::geometry_work() - before;
        let work = |id, depth, width| {
            let p = crate::merged_params(id, &json!({"depth": depth, "bevel": "classic", "bevelWidth": width, "bevelHeight": 4.0}));
            let before = vectorcraft_three_d::geometry_work();
            let (parts, _) = beveled_parts(id, &p, &shapes, bounds);
            (vectorcraft_three_d::geometry_work() - before, parts[0].6)
        };
        for id in [EXTRUDE, CLASSIC_EXTRUDE] {
            assert_eq!(work(id, 0.0, 4.0), (outlining, 0.0));
            let (steps, limit) = work(id, 20.0, 4.0);
            assert!(steps > outlining && limit > 0.0, "{id}: {steps}, {limit}");
        }
        assert_eq!(work(EXTRUDE, 20.0, 0.0), (outlining, 0.0));
    }

    #[test]
    fn both_shadow_builds_keep_the_gap_left_by_a_stroke() {
        let shapes = [Profile::new(PathData::new(vec![stem(0.0)]), FillRule::EvenOdd, vec![stroke(StrokeAlign::Center)])];
        let p = crate::merged_params(
            EXTRUDE,
            &json!({"depth": 20.0, "bevel": "classic", "bevelWidth": 0.5, "bevelHeight": 3.0, "bevelInside": false,
                "rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "lightHeight": 90.0, "shadow": true}),
        );
        let fallback = union_bounds(&shapes).unwrap();
        let (parts, bounds) = beveled_parts(EXTRUDE, &p, &shapes, fallback);
        let built_shadow = |parts: &[_]| {
            let built = built_solids_cast(EXTRUDE, &p, parts, bounds, MAX_OBJECT_FACES, true, false, None)
                .map(|r| r.unwrap().and_then(|(_, faces)| faces))
                .collect();
            cast_built(EXTRUDE, &p, &shapes, built).unwrap().unwrap()
        };
        let path = |(caster, settings, cast): Cast<'_>| {
            let art = shadow::scoped_art(NodeId(1), &caster, settings, cast, false);
            art[0].path_data().unwrap().clone()
        };
        let alone = path(cast_shadow(EXTRUDE, &p, &shapes).unwrap().unwrap());
        assert_eq!(alone, path(built_shadow(&parts)));
        let (unlimited, _) = solid_parts(&shapes, fallback);
        let beveled = path(built_shadow(&unlimited));
        // The outside bevel narrows the gap in silhouette.
        let edge_of_gap = Point::new(6.25, 50.0);
        assert_eq!(alone.to_bezpath().winding(edge_of_gap), 0);
        assert_ne!(beveled.to_bezpath().winding(edge_of_gap), 0);
    }

    /// A fill closes an open contour, so an open slot in a frame is a hole of the art.
    #[test]
    fn an_open_slot_in_a_closed_frame_keeps_its_bevel() {
        let points = [(30.5, 20.0), (30.0, 20.0), (30.0, 80.0), (31.0, 80.0), (31.0, 20.0), (30.75, 20.0)].map(Point::from);
        let path = PathData::new(vec![SubPath::polyline(&points, false), rect(0.0, 0.0, 80.0, 100.0)]);
        let item = AppearanceItem::Stroke(StrokeLayer {
            align: StrokeAlign::Inside,
            cap: LineCap::Round,
            join: LineJoin::Round,
            ..StrokeLayer::new(Paint::solid(Color::BLACK), 10.0)
        });
        let (area, _) = region(&path, FillRule::EvenOdd, &item);
        let outline = area.to_bezpath();
        assert_eq!(outline.winding(Point::new(30.5, 50.0)) % 2, 0);
        assert_ne!(outline.winding(Point::new(29.5, 50.0)) % 2, 0);
        assert_eq!(width_limit(&path, FillRule::EvenOdd, &item, &area), 0.0);
    }

    #[test]
    fn nonzero_containment_depends_on_the_inner_contours_direction() {
        let mut path = PathData::new(vec![rect(0.0, 0.0, 20.0, 20.0), rect(5.0, 5.0, 10.0, 10.0)]);
        let p = Point::new(10.0, 10.0);
        assert_eq!(ClosedShape::of(&path, FillRule::NonZero).contains(p), Some(true));
        path.subpaths[1].anchors.reverse();
        assert_eq!(ClosedShape::of(&path, FillRule::NonZero).contains(p), Some(false));
    }

    #[test]
    fn containment_stops_when_its_own_budget_runs_out() {
        let path = PathData::new(vec![stem(0.0)]);
        let mut shape = ClosedShape::of(&path, FillRule::EvenOdd);
        let p = Point::new(5.0, 50.0);
        assert_eq!(shape.contains(p), Some(true));
        shape.steps = WINDING_ELEMENT_WORK * shape.contours[0].1.elements().len();
        assert_eq!(shape.contains(p), None);
        shape.steps = 0;
        assert_eq!(shape.contains(p), None);
    }

    /// A bevel leaves the gap between the two sides of a stem's stroke as it is, carved into the
    /// solid or added around it.
    #[test]
    fn a_bevel_does_not_open_the_gap_inside_a_stem() {
        let path = PathData::new(vec![stem(0.0)]);
        let gap = Rect::new(5.0, 5.0, 6.5, 95.0);
        for id in [EXTRUDE, CLASSIC_EXTRUDE] {
            for params in [
                json!({"bevel": "none"}),
                json!({"bevel": "cove", "bevelInside": true}),
                json!({"bevel": "step", "bevelInside": true}),
                json!({"bevel": "cove", "bevelInside": false}),
            ] {
                let holes = cap_holes(id, &path, &params);
                assert!(holes.len() == 1 && near(holes[0], gap), "{id} {params}: {holes:?}");
            }
        }
    }

    /// A slot drawn in a frame keeps its bevel, however narrow its stroke leaves it, also beside a
    /// stem with a wider gap.
    #[test]
    fn a_bevel_still_opens_a_slot_of_the_art() {
        let params = json!({"bevel": "cove", "bevelInside": true});
        let slotted = |slot: f64| vec![rect(0.0, 0.0, 80.0, 100.0), rect(30.0, 20.0, slot, 60.0)];
        let holes = cap_holes(EXTRUDE, &PathData::new(slotted(11.0)), &params);
        // The stroke leaves 1 pt of the 11 pt slot open, and the bevel widens that by 3 pt all around.
        let slot = Rect::new(35.0 - 3.0, 25.0 - 3.0, 36.0 + 3.0, 75.0 + 3.0);
        assert!(holes.iter().any(|h| near(*h, slot)), "{holes:?}");
        let mut both = slotted(11.0);
        both.push(stem(200.0));
        let path = PathData::new(both);
        let limit = limit(&path, &stroke(StrokeAlign::Center));
        assert!(limit > 0.0 && limit < 2.0 * 50.0 / 102.0, "{limit}");
        assert!(cap_holes(EXTRUDE, &path, &params).iter().any(|h| near(*h, slot)));
    }

    /// The limit covers the gap where two stems cross, and is 0 without a gap: for a fill, a shape
    /// with room inside, an open path, a slot alone and a stroke outside its shape.
    #[test]
    fn only_a_gap_inside_a_closed_shape_sets_a_limit() {
        let most = 10.0 * WIDEST;
        // Two stems 10.2 pt wide.
        let (a, b, c) = (20.0, 30.2, 50.2);
        let cross = [(a, 0.0), (b, 0.0), (b, a), (c, a), (c, b), (b, b), (b, c), (a, c), (a, b), (0.0, b), (0.0, a), (a, a)].map(Point::from);
        let cross = PathData::new(vec![SubPath::polyline(&cross, true)]);
        assert_eq!(limit(&cross, &stroke(StrokeAlign::Center)), most);
        let one = |sp: SubPath| PathData::new(vec![sp]);
        assert_eq!(limit(&one(stem(0.0)), &stroke(StrokeAlign::Center)), most);
        assert_eq!(limit(&one(rect(0.0, 0.0, 21.5, 100.0)), &stroke(StrokeAlign::Inside)), most);
        // A short line in the same path paints a narrow bar, which is no hole and leaves the limit.
        let line = SubPath::polyline(&[Point::new(50.0, 0.0), Point::new(51.0, 0.0)], false);
        assert_eq!(limit(&PathData::new(vec![stem(0.0), line]), &stroke(StrokeAlign::Center)), most);
        // On a path that ends open, a stroke set outside is centered and leaves the gap of a stem.
        let line = SubPath::polyline(&[Point::new(50.0, 0.0), Point::new(80.0, 0.0)], false);
        assert_eq!(limit(&PathData::new(vec![stem(0.0), line]), &stroke(StrokeAlign::Outside)), most);
        let item = stroke(StrokeAlign::Center);
        let (area, _) = region(&one(stem(0.0)), FillRule::EvenOdd, &item);
        // Without steps left the gap is not looked for.
        assert_eq!(vectorcraft_three_d::within_geometry_work(0, || width_limit(&one(stem(0.0)), FillRule::EvenOdd, &item, &area)), 0.0);
        let mut open = stem(0.0);
        open.anchors.push(open.anchors[0]);
        open.closed = false;
        let slot = PathData::new(vec![rect(0.0, 0.0, 80.0, 100.0), rect(30.0, 20.0, 11.0, 60.0)]);
        // A stroke inside the frame leaves the slot as it was drawn, on the edge of the shape.
        let edged = |x: f64, y: f64, w: f64, h: f64| PathData::new(vec![rect(0.0, 0.0, 80.0, 100.0), rect(x, y, w, h)]);
        for (path, align) in [
            (edged(30.0, 20.0, 1.0, 60.0), StrokeAlign::Inside),
            (edged(20.0, 30.0, 40.0, 1.0), StrokeAlign::Inside),
            (one(rect(0.0, 0.0, 50.0, 100.0)), StrokeAlign::Center),
            (one(open), StrokeAlign::Center),
            (slot, StrokeAlign::Center),
            (one(rect(0.0, 0.0, 1.5, 100.0)), StrokeAlign::Outside),
        ] {
            assert_eq!(limit(&path, &stroke(align)), 0.0, "{path:?} {align:?}");
        }
        let fill = AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK)));
        assert_eq!(limit(&one(stem(0.0)), &fill), 0.0);
    }
}
