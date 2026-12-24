//! Level guides while rotating: with Smart Guides › Level Guides While Rotating on, a rotation drag
//! snaps its turn to one that lines two of the turned anchors up horizontally or vertically, so a
//! flat edge, or a pair of anchors on either side of an axis of symmetry, comes to lie level. A
//! line through the anchors that line up shows the level ([`LevelSnap::overlays`]).

use std::collections::HashSet;

use craft_geom::{Affine, Point};
use vectorcraft_doc::{Node, NodeId, NodeKind};

use crate::guides::GuideStyle;
use crate::{Overlay, ToolContext};

/// At most this many anchors of the selection are compared in pairs (2,016 pairs).
const MAX_ANCHORS: usize = 64;

/// A turn snaps to a level within Snapping Tolerance measured around a circle of at least this
/// radius (screen px) about the pivot.
const MIN_RADIUS_PX: f64 = 24.0;

/// Two anchors nearer than this (document units) are not a pair: anchors that coincide, as where a
/// path ends on its start, have no direction between them.
const MIN_PAIR: f64 = 0.01;

/// A level line reaches this far (screen px) past the anchors at its ends.
const OVERHANG_PX: f64 = 24.0;

/// At most this many level lines show at once.
const MAX_LINES: usize = 8;

/// Two pairs whose levels lie this close (degrees) level at the same turn.
const SAME_LEVEL_DEG: f64 = 1e-6;

/// Do rotation drags snap to levels and show level lines: Smart Guides and Smart Guides › Level
/// Guides While Rotating both on.
pub(crate) fn level_guides_on(cx: &ToolContext) -> bool {
    cx.smart_guides && cx.rotation_level_guides
}

/// The levels of a rotation drag, gathered from the selection when the drag begins: each pair of
/// the selection's anchors lies level at the turns (degrees, counter-clockwise as
/// [`crate::bbox::rotate_for_drag`] gives them) that are its direction plus a multiple of 90°.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LevelSnap {
    points: Vec<Point>,
    /// Each pair of `points` as its level turn modulo 90° and the indices of its two anchors,
    /// sorted by the turn.
    pairs: Vec<(f64, usize, usize)>,
}

/// The snapping tolerance and minimum radius in document units.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LevelSettings {
    tol: f64,
    min_radius: f64,
}

/// The levels and snapping distances used to solve a rotation.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LevelTurn<'a> {
    levels: &'a LevelSnap,
    settings: LevelSettings,
}

impl LevelSnap {
    /// Computes levels from the anchors a rotation turns. With `turned`, this uses picked anchors
    /// from Direct Selection and all anchors from paths selected whole, including those in layers,
    /// groups, intertwines and compound paths. Otherwise, it uses all anchors from whole selected objects.
    /// Connector paths contribute no anchors because refreshing a connector can move its bound
    /// endpoints after rotation. Objects on Path groups with connector or pixel-aligned spines
    /// also contribute no anchors because refreshing or pixel-aligning the spine places the
    /// members again. Returns `None` when level guides are off or no pair of anchors is at least
    /// [`MIN_PAIR`] apart.
    pub(crate) fn begin(cx: &ToolContext, turned: bool) -> Option<Self> {
        if !level_guides_on(cx) {
            return None;
        }
        let points = selection_anchors(cx, turned);
        let mut pairs = vec![];
        for (i, a) in points.iter().enumerate() {
            for (j, b) in points.iter().enumerate().skip(i + 1) {
                let d = *b - *a;
                if d.hypot() >= MIN_PAIR {
                    pairs.push((d.y.atan2(d.x).to_degrees().rem_euclid(90.0), i, j));
                }
            }
        }
        if pairs.is_empty() {
            return None;
        }
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        Some(Self { points, pairs })
    }

    /// Uses the current view's snapping distances. Returns `None` when level guides are off.
    pub(crate) fn at(&self, cx: &ToolContext) -> Option<LevelTurn<'_>> {
        level_guides_on(cx).then(|| self.with_settings(LevelSettings { tol: cx.snap_tol(), min_radius: cx.tol(MIN_RADIUS_PX) }))
    }

    /// Uses the snapping distances saved at a drag sample.
    pub(crate) fn with_settings(&self, settings: LevelSettings) -> LevelTurn<'_> {
        LevelTurn { levels: self, settings }
    }

    /// The level turn nearest `deg` (degrees), whichever way round.
    fn nearest(&self, deg: f64) -> Option<f64> {
        let r = deg.rem_euclid(90.0);
        let i = self.pairs.partition_point(|(level, _, _)| *level < r);
        // The levels on either side of `r`, and the first and last a turn past 0° or 90° away.
        let first = self.pairs.first().map(|(level, _, _)| level + 90.0);
        let last = self.pairs.last().map(|(level, _, _)| level - 90.0);
        let near = [i.checked_sub(1).and_then(|i| self.pairs.get(i)).map(|p| p.0), self.pairs.get(i).map(|p| p.0), first, last];
        let level = near.into_iter().flatten().min_by(|a, b| (a - r).abs().total_cmp(&(b - r).abs()))?;
        Some(deg + (level - r))
    }

    /// The level lines of a rotation about `center` by `deg` (degrees, counter-clockwise): a line
    /// through each row of turned anchors that lie level at that turn, reaching
    /// [`OVERHANG_PX`] past its end anchors, in the Smart Guides color, with a "level" label at
    /// the end of the first while Anchor/Path Labels are on. At most [`MAX_LINES`] lines. Empty
    /// when no pair of anchors lies level at `deg`, or while [`level_guides_on`] is not.
    pub(crate) fn overlays(&self, cx: &ToolContext, center: Point, deg: f64) -> Vec<Overlay> {
        if !deg.is_finite() || !level_guides_on(cx) {
            return vec![];
        }
        let r = deg.rem_euclid(90.0);
        let turn = Affine::translate(center.to_vec2()) * Affine::rotate(-deg.to_radians()) * Affine::translate(-center.to_vec2());
        let same = cx.tol(0.5);
        // Each row: horizontal or not, its place across that axis, and its ends along it.
        let mut rows: Vec<(bool, f64, f64, f64)> = vec![];
        let level = |l: f64| {
            let d = (l - r).rem_euclid(90.0);
            d.min(90.0 - d) <= SAME_LEVEL_DEG
        };
        for &(_, i, j) in self.pairs.iter().filter(|(l, _, _)| level(*l)) {
            let (a, b) = (turn * self.points[i], turn * self.points[j]);
            let horizontal = (b.x - a.x).abs() >= (b.y - a.y).abs();
            let (across, lo, hi) = if horizontal { (a.y, a.x.min(b.x), a.x.max(b.x)) } else { (a.x, a.y.min(b.y), a.y.max(b.y)) };
            if let Some(row) = rows.iter_mut().find(|(h, at, _, _)| *h == horizontal && (at - across).abs() <= same) {
                (row.2, row.3) = (row.2.min(lo), row.3.max(hi));
            } else if rows.len() < MAX_LINES {
                rows.push((horizontal, across, lo, hi));
            }
        }
        let style = GuideStyle::of(cx);
        let overhang = cx.tol(OVERHANG_PX);
        let mut out = vec![];
        for &(horizontal, across, lo, hi) in &rows {
            let (lo, hi) = (lo - overhang, hi + overhang);
            let (a, b) = if horizontal { (Point::new(lo, across), Point::new(hi, across)) } else { (Point::new(across, lo), Point::new(across, hi)) };
            out.push(Overlay::Line { a, b, color: style.color, dashed: false });
        }
        if let (Some(Overlay::Line { b, .. }), true) = (out.first(), style.labels) {
            let p = *b;
            out.push(Overlay::Label { p, text: "level".into(), color: style.color });
        }
        out
    }
}

impl LevelTurn<'_> {
    /// Returns the snapping settings used for this turn.
    pub(crate) fn settings(self) -> LevelSettings {
        self.settings
    }

    /// The turn `deg` (degrees) of a rotation drag snapped to the nearest level, when the pointer
    /// at `radius` from the pivot lies within Snapping Tolerance of where that level's turn puts it,
    /// measured around a circle of at least [`MIN_RADIUS_PX`] on screen. `None` when the tolerance
    /// is not positive, `deg` is not a number or no level is that near.
    pub(crate) fn turn(self, deg: f64, radius: f64) -> Option<f64> {
        let LevelSettings { tol, min_radius } = self.settings;
        if tol <= 0.0 || !deg.is_finite() {
            return None;
        }
        let level = self.levels.nearest(deg)?;
        let radius = if radius.is_finite() { radius.max(min_radius) } else { min_radius };
        let distance = 2.0 * ((level - deg).to_radians() / 2.0).sin().abs() * radius;
        (distance <= tol).then_some(level + 0.0)
    }
}

/// Collects up to [`MAX_ANCHORS`] anchors that a rotation of the selection turns. With `turned`, it
/// collects anchors from fully selected objects and picked anchors from paths selected with Direct
/// Selection. Otherwise, it collects anchors from whole selected objects. It skips hidden nodes,
/// pixel-aligned nodes, dimensions, and their descendants. It also skips guide and connector paths,
/// Shaper Group originals, Objects on Path groups with connector or pixel-aligned spines and their
/// descendants, and attached members selected separately from their Objects on Path group. A
/// directly selected spine can contribute anchors when it is an ordinary path without pixel alignment.
/// It only follows layers, groups, intertwines and compound paths to reach selected objects.
fn selection_anchors(cx: &ToolContext, turned: bool) -> Vec<Point> {
    let selected: HashSet<NodeId> = cx.selection.objects.iter().copied().collect();
    let mut points = vec![];
    for &id in &cx.selection.objects {
        if turned && cx.selection.partial(id).is_some() {
            continue;
        }
        if let Some(node) = selected_node(cx, &selected, id, false) {
            push_anchors(node, &mut points);
            if points.len() == MAX_ANCHORS {
                return points;
            }
        }
    }
    if !turned {
        return points;
    }
    let finite = |p: &Point| p.x.is_finite() && p.y.is_finite();
    for (id, set) in &cx.selection.anchors {
        let Some(node) = selected_node(cx, &selected, *id, true).filter(|n| n.extras().connector.is_none()) else { continue };
        let NodeKind::Path { path, guide: false, .. } = &node.kind else { continue };
        let picked = set.iter().filter_map(|&(si, ai)| path.subpaths.get(si)?.anchors.get(ai)).map(|a| a.p).filter(finite);
        points.extend(picked.take(MAX_ANCHORS.saturating_sub(points.len())));
        if points.len() == MAX_ANCHORS {
            break;
        }
    }
    points
}

/// Returns a visible node inside visible layers, groups, intertwines or compound paths. Skips Shaper Group
/// construction originals, attached members of Objects on Path groups, and descendants of Objects
/// on Path groups with connector or pixel-aligned spines. A selected ancestor also excludes the
/// node, except that for picked anchors the ancestor must be selected whole.
/// Returns `None` if the node or any ancestor is pixel-aligned or is a dimension.
fn selected_node<'a>(cx: &ToolContext<'a>, selected: &HashSet<NodeId>, id: NodeId, picked_anchors: bool) -> Option<&'a Node> {
    let node = cx.doc.node(id).filter(|n| allows_anchors(n))?;
    let chain = cx.doc.ancestry(id)?;
    let allowed = chain.iter().zip(chain.iter().skip(1)).all(|(&parent, &child)| {
        if selected.contains(&parent) && (!picked_anchors || cx.selection.partial(parent).is_none()) {
            return false;
        }
        cx.doc.node(parent).filter(|n| allows_anchors(n) && !has_moving_spine(n)).is_some_and(|n| match &n.kind {
            NodeKind::Layer { .. } => true,
            NodeKind::Group { children, .. } | NodeKind::Intertwine { children } | NodeKind::Compound { children, .. } => {
                (!matches!(n.kind, NodeKind::Group { .. }) || n.extras().objects_on_path.as_ref().is_none_or(|record| record.path == child))
                    && (n.extras().shaper.is_none() || children.first().is_none_or(|originals| originals.id != child))
            }
            _ => false,
        })
    });
    allowed.then_some(node)
}

/// Returns whether the node is visible and neither pixel-aligned nor a dimension.
fn allows_anchors(node: &Node) -> bool {
    let extras = node.extras();
    node.visible && !extras.pixel_aligned && extras.dimension.is_none()
}

/// Returns whether the Objects on Path spine is a connector or pixel-aligned path that can move
/// after rotation and cause the attached members to be placed again.
fn has_moving_spine(node: &Node) -> bool {
    let NodeKind::Group { children, .. } = &node.kind else { return false };
    node.extras().objects_on_path.as_ref().is_some_and(|record| {
        children.iter().any(|child| {
            let extras = child.extras();
            child.id == record.path && matches!(child.kind, NodeKind::Path { .. }) && (extras.connector.is_some() || extras.pixel_aligned)
        })
    })
}

/// Adds anchors from visible paths and walks visible groups, intertwines and compound paths until
/// `points` holds [`MAX_ANCHORS`] anchors. Skips pixel-aligned nodes, dimensions, and their descendants.
/// Also skips guide and connector paths, the construction originals of Shaper Groups, and entire
/// Objects on Path groups with connector or pixel-aligned spines.
fn push_anchors(node: &Node, points: &mut Vec<Point>) {
    if !allows_anchors(node) || has_moving_spine(node) {
        return;
    }
    match &node.kind {
        NodeKind::Path { path, guide: false, .. } if node.extras().connector.is_none() => {
            let room = MAX_ANCHORS.saturating_sub(points.len());
            points.extend(path.anchors().map(|(_, _, a)| a.p).filter(|p| p.x.is_finite() && p.y.is_finite()).take(room));
        }
        NodeKind::Group { children, .. } | NodeKind::Intertwine { children } | NodeKind::Compound { children, .. } => {
            for child in children.iter().skip(usize::from(node.extras().shaper.is_some())) {
                push_anchors(child, points);
                if points.len() == MAX_ANCHORS {
                    break;
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::{Appearance, Document, Selection};

    use super::*;
    use crate::testutil::{cx, doc_with_tilted_triangle, paint};

    /// Levels at 10° and 85°.
    fn levels() -> LevelSnap {
        LevelSnap { points: vec![], pairs: vec![(10.0, 0, 1), (85.0, 0, 1)] }
    }

    /// A turn snaps to the nearest level, either way and past 0° or 90°, only within the tolerance
    /// measured around the pointer's circle (at least 24 pt out). No tolerance and a turn that is
    /// not a number snap to none.
    #[test]
    fn a_turn_snaps_to_the_nearest_level_within_the_tolerance() {
        let levels = levels();
        let s = levels.with_settings(LevelSettings { tol: 4.0, min_radius: 24.0 });
        assert_eq!(s.turn(12.0, 100.0), Some(10.0));
        assert_eq!(s.turn(190.5, 100.0), Some(190.0));
        // 87° lies 2° from 85°, 3.49 pt at 100 pt; -3° is 87° a turn back.
        assert_eq!(s.turn(-3.0, 100.0), Some(-5.0));
        // 1° lies 6° from the 85° level a quarter turn back: 10.5 pt at 100 pt, 3.14 pt at 30 pt.
        assert_eq!(s.turn(1.0, 100.0), None);
        assert_eq!(s.turn(1.0, 30.0), Some(-5.0));
        // Inside the least radius the circle is 24 pt: 2 sin(5°) × 24 pt is 4.18 pt.
        assert_eq!(s.turn(20.0, 1.0), None);
        assert_eq!(s.turn(f64::NAN, 100.0), None);
        assert_eq!(levels.with_settings(LevelSettings { tol: 0.0, ..s.settings() }).turn(10.0, 100.0), None);
    }

    /// The distances follow the view's zoom when the snap is measured, not when the drag began:
    /// at 200% a 4 px tolerance is 2 pt, and 2° at 100 pt (3.49 pt) no longer snaps. With Smart
    /// Guides or the preference turned off since, the levels pull nothing and show nothing.
    #[test]
    fn a_level_snaps_with_the_view_and_preferences_now() {
        let (d, s, p) = (Document::new(500.0, 500.0), Selection::default(), paint());
        let levels = levels();
        let turn = |c: &ToolContext| levels.at(c).and_then(|l| l.turn(12.0, 100.0));
        assert_eq!(turn(&ToolContext { rotation_level_guides: true, ..cx(&d, &s, &p) }), Some(10.0));
        assert_eq!(turn(&ToolContext { rotation_level_guides: true, zoom: 2.0, ..cx(&d, &s, &p) }), None);
        assert_eq!(turn(&ToolContext { rotation_level_guides: true, smart_guides: false, ..cx(&d, &s, &p) }), None);
        assert_eq!(turn(&cx(&d, &s, &p)), None);
    }

    /// The levels come from the selection's anchors only while Smart Guides and the preference are
    /// both on. A triangle has one level per side.
    #[test]
    fn the_levels_come_from_the_selection_with_the_preference_on() {
        let (d, id) = doc_with_tilted_triangle();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let on = ToolContext { rotation_level_guides: true, ..cx(&d, &s, &p) };
        let levels: Vec<f64> = LevelSnap::begin(&on, true).map(|l| l.pairs.iter().map(|p| p.0).collect()).unwrap_or_default();
        let want = [30f64.atan2(100.0), 100f64.atan2(40.0), 70f64.atan2(-60.0) - std::f64::consts::FRAC_PI_2].map(f64::to_degrees);
        assert_eq!(levels.len(), 3, "{levels:?}");
        for w in want {
            assert!(levels.iter().any(|l| (l - w).abs() < 1e-9), "{w} in {levels:?}");
        }
        assert_eq!(LevelSnap::begin(&cx(&d, &s, &p), true), None, "off by default");
        assert_eq!(LevelSnap::begin(&ToolContext { rotation_level_guides: true, smart_guides: false, ..cx(&d, &s, &p) }, true), None);
        assert_eq!(LevelSnap::begin(&ToolContext { rotation_level_guides: true, ..cx(&d, &Selection::default(), &p) }, true), None);
    }

    /// Align to Pixel Grid moves a pixel-aligned object's anchors after the turn, so a
    /// pixel-aligned triangle gives no levels.
    #[test]
    fn a_selected_pixel_aligned_triangle_gives_no_levels() {
        let (mut d, id) = doc_with_tilted_triangle();
        d.node_mut(id).unwrap().extras_mut().pixel_aligned = true;
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let on = ToolContext { rotation_level_guides: true, ..cx(&d, &s, &p) };
        assert_eq!(LevelSnap::begin(&on, false), None);
        assert_eq!(LevelSnap::begin(&on, true), None);
    }

    /// Connector refresh moves a bound end back onto its port after the turn, so a connector gives
    /// no levels, selected whole or by its anchors.
    #[test]
    fn a_selected_connector_gives_no_levels() {
        use craft_geom::{Rect, Vec2};
        use vectorcraft_doc::connector::{Binding, Connector, Port, Route};

        let mut d = Document::new(500.0, 500.0);
        let (layer, target, id) = (d.layers[0].id, d.alloc_id(), d.alloc_id());
        let target_path = craft_geom::shapes::rectangle(Rect::new(20.0, 20.0, 40.0, 40.0));
        d.insert(Some(layer), 0, Node::path(target, target_path, Appearance::default_art())).unwrap();
        let route = Route::Straight;
        let path = route.path(Point::ZERO, Point::new(30.0, 30.0), Vec2::ZERO, Vec2::ZERO);
        let mut wire = Node::path(id, path, Appearance::default_art());
        wire.extras_mut().connector =
            Some(Connector { route, start: None, end: Some(Binding { object: target, port: Port::Center }), keep_copied_route: false, radius: None });
        d.insert(Some(layer), 1, wire).unwrap();

        let p = paint();
        let snap = |s: &Selection, turned| LevelSnap::begin(&ToolContext { rotation_level_guides: true, ..cx(&d, s, &p) }, turned);
        let mut s = Selection::default();
        s.add(id);
        assert_eq!(snap(&s, false), None);
        assert_eq!(snap(&s, true), None);
        s.anchors.insert(id, [(0, 0), (0, 1)].into());
        assert_eq!(snap(&s, true), None);
    }

    /// A linked dimension contributes no anchors even when its generated path is selected directly.
    #[test]
    fn a_linked_dimension_gives_no_anchors() {
        use std::sync::Arc;

        use craft_geom::shapes::line;
        use vectorcraft_doc::dimension::{Dimension, DimensionMode, DimensionSource, Orientation, SegmentRef};

        let mut d = Document::new(500.0, 500.0);
        let (layer, art, path, dimension, group) = (d.layers[0].id, d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id());
        let (a, b) = (Point::new(10.0, 10.0), Point::new(110.0, 30.0));
        d.insert(Some(layer), 0, Node::path(art, line(a, b), Appearance::default_art())).unwrap();
        let mut recipe = Dimension {
            mode: DimensionMode::Linear,
            a,
            b,
            vertex: Point::ZERO,
            offset: 40.0,
            length: 0.0,
            options: Default::default(),
            source: Some(DimensionSource::Segment { edge: SegmentRef { node: art, subpath: 0, segment: 0 } }),
            orientation: Orientation::Horizontal,
            moved: None,
            inks: Default::default(),
        };
        recipe.resolve(&d).unwrap();
        let (from, to) = recipe.line_ends();
        let generated = Node::path(path, line(from, to), Appearance::default_art());
        let mut node = Node::group(dimension, vec![Arc::new(generated)]);
        node.extras_mut().dimension = Some(Box::new(recipe));
        d.insert(Some(layer), 1, Node::group(group, vec![Arc::new(node)])).unwrap();

        let p = paint();
        let anchors = |s: &Selection, turned| selection_anchors(&cx(&d, s, &p), turned);
        for id in [group, dimension, path] {
            let mut s = Selection::default();
            s.add(id);
            assert!(anchors(&s, false).is_empty());
            assert!(anchors(&s, true).is_empty());
        }
        let mut s = Selection::default();
        s.add(path);
        s.anchors.insert(path, [(0, 0), (0, 1)].into());
        assert!(anchors(&s, true).is_empty());
    }

    /// An Objects on Path member gives anchors through its group. The spine also gives anchors on its own.
    #[test]
    fn an_objects_on_path_member_gives_anchors_through_its_group() {
        use std::sync::Arc;

        use craft_geom::shapes::line;
        use vectorcraft_doc::objects_on_path::{CENTER, ObjectsOnPath};

        let mut d = Document::new(500.0, 500.0);
        let (layer, spine, member, group) = (d.layers[0].id, d.alloc_id(), d.alloc_id(), d.alloc_id());
        let member_start = Point::new(40.0, 30.0);
        let spine_node = Node::path(spine, line(Point::ZERO, Point::new(100.0, 0.0)), Appearance::default_art());
        let member_node = Node::path(member, line(member_start, Point::new(60.0, 30.0)), Appearance::default_art());
        let record = ObjectsOnPath::new(spine, &[&member_node], CENTER, 0.0);
        let mut group_node = Node::group(group, vec![Arc::new(spine_node), Arc::new(member_node)]);
        group_node.extras_mut().objects_on_path = Some(Box::new(record));
        d.insert(Some(layer), 0, group_node).unwrap();

        let p = paint();
        let anchors = |s: &Selection| selection_anchors(&cx(&d, s, &p), true);
        let mut s = Selection::default();
        s.add(member);
        assert!(anchors(&s).is_empty());
        s.set([spine]);
        assert_eq!(anchors(&s), [Point::ZERO, Point::new(100.0, 0.0)]);
        s.set([group]);
        assert!(anchors(&s).contains(&member_start));
    }

    /// A selected Objects on Path group with a connector or pixel-aligned spine gives no anchors.
    #[test]
    fn an_objects_on_path_group_with_a_connector_spine_gives_no_anchors() {
        use std::sync::Arc;

        use craft_geom::shapes::line;
        use vectorcraft_doc::connector::{Binding, Connector, Port, Route};
        use vectorcraft_doc::objects_on_path::{CENTER, ObjectsOnPath};

        let (mut d, target) = doc_with_tilted_triangle();
        let (layer, spine, member, group) = (d.layers[0].id, d.alloc_id(), d.alloc_id(), d.alloc_id());
        let mut spine_node = Node::path(spine, line(Point::ZERO, Point::new(100.0, 0.0)), Appearance::default_art());
        spine_node.extras_mut().connector = Some(Connector {
            route: Route::Straight,
            start: None,
            end: Some(Binding { object: target, port: Port::Center }),
            keep_copied_route: false,
            radius: None,
        });
        let member_node = Node::path(member, line(Point::new(40.0, 30.0), Point::new(60.0, 30.0)), Appearance::default_art());
        let record = ObjectsOnPath::new(spine, &[&member_node], CENTER, 0.0);
        let mut group_node = Node::group(group, vec![Arc::new(spine_node), Arc::new(member_node)]);
        group_node.extras_mut().objects_on_path = Some(Box::new(record));
        d.insert(Some(layer), 1, group_node).unwrap();

        let p = paint();
        let mut s = Selection::default();
        s.add(group);
        let context = cx(&d, &s, &p);
        assert!(selection_anchors(&context, false).is_empty());
        assert!(selection_anchors(&context, true).is_empty());

        {
            let mut extras = d.node_mut(spine).unwrap().extras_mut();
            extras.connector = None;
            extras.pixel_aligned = true;
        }
        let context = cx(&d, &s, &p);
        assert!(selection_anchors(&context, false).is_empty());
        assert!(selection_anchors(&context, true).is_empty());
    }

    /// With one anchor of the triangle selected with Direct Selection, a turn of that anchor alone
    /// has no pair to level, and a turn of the whole object levels its sides.
    #[test]
    fn direct_selected_anchors_level_alone_only_when_turned_alone() {
        let (d, id) = doc_with_tilted_triangle();
        let mut s = Selection::default();
        s.add(id);
        s.anchors.insert(id, [(0, 1)].into());
        let p = paint();
        let on = ToolContext { rotation_level_guides: true, ..cx(&d, &s, &p) };
        assert_eq!(LevelSnap::begin(&on, true), None);
        assert_eq!(LevelSnap::begin(&on, false).map(|l| l.pairs.len()), Some(3));
    }

    /// A selected group gives its paths' levels, the same three as the triangle selected alone; a
    /// hidden path in it gives none.
    #[test]
    fn a_selected_group_gives_the_levels_of_its_visible_paths() {
        let (alone, id) = doc_with_tilted_triangle();
        let p = paint();
        let triangle = alone.node(id).cloned().unwrap_or_else(|| panic!("the triangle"));
        let grouped = |visible: bool| {
            let mut d = Document::new(500.0, 500.0);
            // The new document hands out the same ids, so the group takes the one after the triangle's.
            let (l, _, g) = (d.layers[0].id, d.alloc_id(), d.alloc_id());
            assert_ne!(g, id);
            let mut member = triangle.clone();
            member.visible = visible;
            d.insert(Some(l), 0, Node::group(g, vec![std::sync::Arc::new(member)])).unwrap();
            let mut s = Selection::default();
            s.add(g);
            LevelSnap::begin(&ToolContext { rotation_level_guides: true, ..cx(&d, &s, &p) }, false)
        };
        let mut one = Selection::default();
        one.add(id);
        let single = LevelSnap::begin(&ToolContext { rotation_level_guides: true, ..cx(&alone, &one, &p) }, false);
        assert!(single.is_some());
        assert_eq!(grouped(true), single);
        assert_eq!(grouped(false), None);
    }

    /// An intertwine and its selected path each give the same levels as the path on its own.
    #[test]
    fn an_intertwine_gives_the_levels_of_its_path() {
        let (alone, id) = doc_with_tilted_triangle();
        let triangle = alone.node(id).cloned().unwrap();
        let mut d = Document::new(500.0, 500.0);
        let (layer, _, group) = (d.layers[0].id, d.alloc_id(), d.alloc_id());
        let intertwine = Node::new(group, NodeKind::Intertwine { children: vec![std::sync::Arc::new(triangle)] });
        d.insert(Some(layer), 0, intertwine).unwrap();

        let p = paint();
        let snap = |doc: &Document, selected| {
            let mut s = Selection::default();
            s.add(selected);
            LevelSnap::begin(&ToolContext { rotation_level_guides: true, ..cx(doc, &s, &p) }, false)
        };
        let single = snap(&alone, id);
        assert!(single.is_some());
        assert_eq!(snap(&d, group), single);
        assert_eq!(snap(&d, id), single);
    }

    /// A selected group supplies the same levels when its path or one of its anchors is also selected.
    #[test]
    fn a_selected_group_counts_a_selected_path_once() {
        let (alone, id) = doc_with_tilted_triangle();
        let triangle = alone.node(id).cloned().unwrap();
        let mut d = Document::new(500.0, 500.0);
        let (layer, _, group) = (d.layers[0].id, d.alloc_id(), d.alloc_id());
        d.insert(Some(layer), 0, Node::group(group, vec![std::sync::Arc::new(triangle)])).unwrap();
        let p = paint();
        let snap = |s: &Selection, turned| LevelSnap::begin(&ToolContext { rotation_level_guides: true, ..cx(&d, s, &p) }, turned);
        let mut group_only = Selection::default();
        group_only.add(group);
        let mut both = group_only.clone();
        both.add(id);
        let expected = snap(&group_only, false);
        assert!(expected.is_some());
        assert_eq!(snap(&both, false), expected);
        let expected = snap(&group_only, true);
        assert!(expected.is_some());
        assert_eq!(snap(&both, true), expected);
        both.anchors.insert(id, [(0, 1)].into());
        assert_eq!(snap(&both, true), expected);
    }

    /// A guide path contributes no levels through a selected group or through picked anchors.
    #[test]
    fn guide_paths_give_no_levels() {
        let mut d = Document::new(500.0, 500.0);
        let (l, id, g) = (d.layers[0].id, d.alloc_id(), d.alloc_id());
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[Point::new(10.0, 10.0), Point::new(20.0, 20.0)], false));
        let mut member = Node::path(id, path, Appearance::default_art());
        let NodeKind::Path { guide, .. } = &mut member.kind else { panic!("the guide path") };
        *guide = true;
        d.insert(Some(l), 0, Node::group(g, vec![std::sync::Arc::new(member)])).unwrap();
        let p = paint();
        let mut s = Selection::default();
        s.add(g);
        assert_eq!(LevelSnap::begin(&ToolContext { rotation_level_guides: true, ..cx(&d, &s, &p) }, false), None);

        let mut s = Selection::default();
        s.add(id);
        s.anchors.insert(id, [(0, 0), (0, 1)].into());
        assert_eq!(LevelSnap::begin(&ToolContext { rotation_level_guides: true, ..cx(&d, &s, &p) }, true), None);
    }

    /// Anchors closer than 0.01 pt make no pair, and a path with more anchors than the limit gives
    /// only the first 64.
    #[test]
    fn near_anchors_make_no_pair_and_many_anchors_are_capped() {
        let p = paint();
        let doc_with = |points: &[Point]| {
            let mut d = Document::new(500.0, 500.0);
            let (l, id) = (d.layers[0].id, d.alloc_id());
            let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(points, false));
            d.insert(Some(l), 0, Node::path(id, path, Appearance::default_art())).unwrap();
            (d, id)
        };
        let (d, id) = doc_with(&[Point::new(10.0, 10.0), Point::new(10.005, 10.0)]);
        let mut s = Selection::default();
        s.add(id);
        assert_eq!(LevelSnap::begin(&ToolContext { rotation_level_guides: true, ..cx(&d, &s, &p) }, true), None);
        let many: Vec<Point> = (0..100).map(|i| Point::new(f64::from(i) * 4.0, f64::from(i * i) * 0.05)).collect();
        let (d, id) = doc_with(&many);
        let mut s = Selection::default();
        s.add(id);
        let level = LevelSnap::begin(&ToolContext { rotation_level_guides: true, ..cx(&d, &s, &p) }, true);
        assert_eq!(level.map(|l| l.points), Some(many[..MAX_ANCHORS].to_vec()));
    }

    /// At a level turn, a line runs level through the side that lies level, 24 px past both of its
    /// corners, labeled "level" while Anchor/Path Labels are on. At another turn nothing shows.
    #[test]
    fn a_level_turn_shows_a_line_through_the_level_anchors() {
        let (d, id) = doc_with_tilted_triangle();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let on = ToolContext { rotation_level_guides: true, ..cx(&d, &s, &p) };
        let level = LevelSnap::begin(&on, false).unwrap_or_else(|| panic!("levels"));
        let center = Point::new(150.0, 150.0);
        let deg = level.at(&on).and_then(|l| l.turn(16.0, 100.0)).unwrap_or_else(|| panic!("a level near 16°"));
        let o = level.overlays(&on, center, deg);
        let [Overlay::Line { a, b, color, dashed: false }, Overlay::Label { p: at, text, .. }] = o.as_slice() else { panic!("{o:?}") };
        assert!((a.y - b.y).abs() < 1e-9, "{a:?} {b:?}");
        assert!(((*b - *a).hypot() - (100f64.hypot(30.0) + 48.0)).abs() < 1e-9, "{a:?} {b:?}");
        let turn = Affine::translate(center.to_vec2()) * Affine::rotate(-deg.to_radians()) * Affine::translate(-center.to_vec2());
        assert!(((turn * Point::new(100.0, 100.0)).y - a.y).abs() < 1e-9);
        assert_eq!((*color, at, text.as_str()), (on.smart_guide_color, b, "level"));
        let unlabeled = level.overlays(&ToolContext { rotation_level_guides: true, anchor_path_labels: false, ..cx(&d, &s, &p) }, center, deg);
        assert!(matches!(unlabeled.as_slice(), [Overlay::Line { .. }]), "{unlabeled:?}");
        assert_eq!(level.overlays(&on, center, 20.0), vec![]);
        assert_eq!(level.overlays(&ToolContext { rotation_level_guides: true, smart_guides: false, ..cx(&d, &s, &p) }, center, deg), vec![]);
    }
}
