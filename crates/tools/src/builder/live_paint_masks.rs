//! What the clipping masks around a Live Paint group show of its faces and edges.

use std::borrow::Cow;

use kurbo::{ParamCurve, PathSeg};
use vectorcraft_doc::hit::{AncestorClips, HitOptions, WHOLE_SEGMENT};

use super::clipped::{lines_of, try_shown};
use super::fill_area::Masks;
use super::lookup::{edges_along, lp_segments};
use super::*;

/// How far (pt) the end of a drag's stretch lies inside the mask that ends it, so that a face or edge
/// that only touches the mask from outside is not crossed.
const INSIDE: f64 = 1e-6;

/// The clipping masks around `group`, following hit testing in outline view and on layers whose
/// Preview is off. Masks the view does not draw hide nothing.
pub fn live_paint_masks(doc: &Document, group: NodeId, isolation: Option<NodeId>, outline: bool) -> AncestorClips {
    AncestorClips::new(doc, group, HitOptions { scope: isolation, outline, ..Default::default() })
}

/// The face of `group` under `p` (front-most) among its faces that are not hidden, where `masks`
/// ([`live_paint_masks`]) show `p`. A point on the edge of a mask counts by the rule that puts a
/// point on the line between two faces in one of them, so a face that only meets the mask there is
/// not found.
pub fn shown_face_at<'a>(group: &'a Node, masks: &AncestorClips, p: Point) -> Option<&'a Arc<Node>> {
    visible_face_at(group, p).filter(|_| masks.contains(p))
}

/// Whether a Live Paint group made or merged from the objects `roots` (back to front) shows its
/// face at `p` in the view `opt`: the masks around the place where the group goes show `p`, and so
/// do those around an object that holds `p`, when one does. The group goes where the first Live
/// Paint group among `roots` is, else where the front-most object is.
pub fn made_face_shows(doc: &Document, roots: &[NodeId], p: Point, opt: HitOptions) -> bool {
    let masks = |id: NodeId| AncestorClips::new(doc, id, opt);
    let target = roots.iter().find(|r| doc.node(**r).is_some_and(is_live_paint)).or(roots.last());
    if target.is_some_and(|r| !masks(*r).contains(p)) {
        return false;
    }
    let holds = |id: NodeId| {
        let mut parts = vec![];
        if let Some(n) = doc.node(id) {
            shown_paths(n, &mut parts);
        }
        parts.iter().any(|s| path_contains(&s.path, s.rule, p))
    };
    let (hidden, shown): (Vec<NodeId>, Vec<NodeId>) = roots.iter().copied().partition(|r| !masks(*r).contains(p));
    hidden.is_empty() || !hidden.into_iter().any(holds) || shown.into_iter().any(holds)
}

/// The edge of `group` whose part that `masks` ([`live_paint_masks`]) show is nearest to `p`, within
/// `tol`, with its distance. Only the edges that are not hidden and that `takes` accepts count, and
/// the first one wins a tie.
pub fn shown_edge_near<'a>(
    group: &'a Node,
    masks: &AncestorClips,
    p: Point,
    tol: f64,
    takes: impl Fn(NodeId) -> bool,
) -> Option<(&'a Arc<Node>, f64)> {
    let distance = |pd: &PathData| {
        if masks.is_empty() {
            return pd.nearest(p).map(|(.., d)| d).filter(|d| *d <= tol);
        }
        let shown = lp_segments(pd).into_iter().filter_map(|c| crate::direct::nearest_shown(Some(masks), c, p, tol));
        shown.map(|(_, d)| d).min_by(f64::total_cmp)
    };
    let near = edges(group).into_iter().filter(|e| e.visible && takes(e.id)).filter_map(|e| Some((e, distance(e.path_data()?)?)));
    near.min_by(|a, b| a.1.total_cmp(&b.1))
}

/// The stretches of the polylines `chunks` that `masks` ([`live_paint_masks`]) show, in order. A
/// chunk that a mask cuts gives one polyline for each part of it that shows.
pub fn shown_stretches<'a>(masks: &AncestorClips, chunks: &'a [Vec<Point>]) -> Cow<'a, [Vec<Point>]> {
    if masks.is_empty() {
        return Cow::Borrowed(chunks);
    }
    Cow::Owned(chunks.iter().flat_map(|chunk| stretches_of(masks, chunk, false)).collect())
}

/// The visible edges of `group` whose shown parts the shown stretches of `chunks` reach.
pub fn shown_edges_along<'a>(group: &'a Node, masks: &AncestorClips, chunks: &[Vec<Point>]) -> Vec<&'a Arc<Node>> {
    if masks.is_empty() {
        return visible_edges_along(group, chunks);
    }
    let stretches: Vec<_> = chunks.iter().flat_map(|chunk| stretches_of(masks, chunk, true)).collect();
    edges_along(group, &stretches, |pd| {
        lp_segments(pd).into_iter().flat_map(|c| masks.clip_segment(PathSeg::Cubic(c))).map(|s| s.to_cubic()).collect()
    })
}

/// Cuts the polyline to the fill for faces and includes the mask boundary for strokes.
fn stretches_of(masks: &AncestorClips, pts: &[Point], include_boundary: bool) -> Vec<Vec<Point>> {
    let contains = |p| if include_boundary { masks.contains_inclusive(p) } else { masks.contains(p) };
    let mut out: Vec<Vec<Point>> = vec![];
    // The stretch that reaches the current point of the polyline.
    let mut open: Vec<Point> = vec![];
    for pair in pts.windows(2) {
        let &[a, b] = pair else { continue };
        let line = kurbo::Line::new(a, b);
        let len = a.distance(b);
        if len == 0.0 {
            continue;
        }
        let seg = PathSeg::Line(line);
        let ranges = if include_boundary { masks.shown_ranges(&seg) } else { masks.filled_ranges(&seg) };
        if ranges.first().is_none_or(|(from, _)| *from > WHOLE_SEGMENT.0) {
            out.extend(take_stretch(&mut open));
        }
        for (from, to) in ranges {
            let inside = (INSIDE / len).min((to - from) / 4.0);
            if open.is_empty() {
                open.push(if from == WHOLE_SEGMENT.0 && contains(a) { a } else { line.eval(from + inside) });
            }
            if to == WHOLE_SEGMENT.1 && contains(b) {
                open.push(b);
            } else {
                open.push(line.eval(to - inside));
                out.extend(take_stretch(&mut open));
            }
        }
    }
    out.extend(take_stretch(&mut open));
    // A drag that has not moved is the point of its press.
    if out.is_empty()
        && let Some(&first) = pts.first()
        && contains(first)
    {
        out.push(vec![first]);
    }
    out
}

/// The points of `open`, which is empty afterward. None when it has none.
fn take_stretch(open: &mut Vec<Point>) -> Option<Vec<Point>> {
    (!open.is_empty()).then(|| std::mem::take(open))
}

/// Finds what a marquee touches of the parts of one Live Paint group where the clipping masks around
/// the group show them.
pub(super) struct ShownParts<'a> {
    doc: &'a Document,
    masks: AncestorClips,
    /// The group with the containers around it whose masks count.
    line: Vec<NodeId>,
    areas: Masks,
}

impl<'a> ShownParts<'a> {
    /// Prepares the masks around `group` for marquee hit testing in the view `opt`.
    pub(super) fn new(doc: &'a Document, group: &Node, opt: HitOptions) -> Self {
        let masks = AncestorClips::new(doc, group.id, opt);
        let mut line = vec![];
        if !masks.is_empty() {
            line = lines_of(doc, &[group]).pop().unwrap_or_default();
            // Outline view, and a layer whose Preview is off, leave out some masks.
            line.retain(|id| *id == group.id || !AncestorClips::as_drawn_where(doc, group.id, opt, |n| n.id == *id).is_empty());
        }
        Self { doc, masks, line, areas: Masks::new() }
    }

    /// Whether marquee `r` touches the path `pd` of a face (`face`) or an edge where it shows.
    pub(super) fn touched(&mut self, pd: &PathData, face: bool, r: Rect) -> bool {
        let holds_center = |pd: &PathData, rule: FillRule| face && path_contains(pd, rule, r.center());
        if !craft_geom::hit::intersects_rect(pd, r) && !holds_center(pd, FillRule::NonZero) {
            return false;
        }
        if self.masks.is_empty() {
            return true;
        }
        if !self.masks.may_show(r) {
            return false;
        }
        if !face {
            return self.outline_shows(pd, r);
        }
        let whole = po::Shape::new(pd.clone(), FillRule::NonZero, 0);
        match try_shown(self.doc, &self.line, whole, &mut self.areas) {
            Ok(Some(part)) => craft_geom::hit::intersects_rect(&part.path, r) || holds_center(&part.path, part.rule),
            Ok(None) => false,
            Err(_) => self.uncut_face_shows(pd, r),
        }
    }

    /// Whether a part of the outline `pd` that the masks show lies in `r` or crosses its sides.
    fn outline_shows(&self, pd: &PathData, r: Rect) -> bool {
        let shown = lp_segments(pd).into_iter().flat_map(|c| self.masks.clip_segment(PathSeg::Cubic(c)));
        craft_geom::hit::intersects_rect(&PathData::from_bezpath(&BezPath::from_path_segments(shown)), r)
    }

    /// Whether `r` touches a face `pd` that could not be cut to a mask: its outline shows in `r`, or it
    /// shows at the center of `r`.
    fn uncut_face_shows(&self, pd: &PathData, r: Rect) -> bool {
        self.outline_shows(pd, r) || self.masks.contains(r.center()) && path_contains(pd, FillRule::NonZero, r.center())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{cx, paint};
    use craft_geom::shapes;
    use vectorcraft_doc::{Appearance, Selection};

    /// The parts of [`masked_doc`].
    struct Parts {
        /// The group below the clip group, and its one face.
        below: NodeId,
        below_face: NodeId,
        /// The group in the clip group.
        masked: NodeId,
        left: NodeId,
        right: NodeId,
        middle_edge: NodeId,
        level_edge: NodeId,
        right_edge: NodeId,
    }

    /// Adds to `kids` a part of a Live Paint group with path `pd`, and returns its id.
    fn add(d: &mut Document, kids: &mut Vec<Arc<Node>>, name: &str, pd: PathData) -> NodeId {
        let mut part = Node::path(d.alloc_id(), pd, Appearance::default());
        part.name = Some(name.into());
        let id = part.id;
        kids.push(Arc::new(part));
        id
    }

    /// The Live Paint group of `kids`, with an empty sources group.
    fn live(d: &mut Document, mut kids: Vec<Arc<Node>>) -> Node {
        let mut hidden = Node::group(d.alloc_id(), vec![]);
        hidden.name = Some(SOURCES_NAME.into());
        hidden.visible = false;
        kids.insert(0, Arc::new(hidden));
        let mut group = Node::group(d.alloc_id(), kids);
        group.name = Some(LIVE_PAINT_NAME.into());
        group
    }

    fn clipped(d: &mut Document, group: Node, mask: PathData) {
        let mut clip = Node::path(d.alloc_id(), mask, Appearance::default());
        clip.set_clipping_path(true);
        let mut around = Node::group(d.alloc_id(), vec![Arc::new(group), Arc::new(clip)]);
        around.set_clips(true);
        d.insert(Some(d.layers[0].id), usize::MAX, around).unwrap();
    }

    /// A Live Paint group of one face from x 65 to 100, 50 pt tall. In front of it, in a clip group
    /// that shows the left 60 pt, one with two faces 50 pt wide, a level edge at y 40 across both,
    /// and upright edges at x 50 and x 100.
    fn masked_doc() -> (Document, Parts) {
        let mut d = Document::new(500.0, 500.0);
        let layer = d.layers[0].id;
        let mut kids = vec![];
        let below_face = add(&mut d, &mut kids, FACE_NAME, shapes::rectangle(Rect::new(65.0, 0.0, 100.0, 50.0)));
        let group = live(&mut d, kids);
        let below = group.id;
        d.insert(Some(layer), usize::MAX, group).unwrap();
        let mut kids = vec![];
        let left = add(&mut d, &mut kids, FACE_NAME, shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)));
        let right = add(&mut d, &mut kids, FACE_NAME, shapes::rectangle(Rect::new(50.0, 0.0, 100.0, 50.0)));
        let line = |x0: f64, y0: f64, x1: f64, y1: f64| shapes::line(Point::new(x0, y0), Point::new(x1, y1));
        let middle_edge = add(&mut d, &mut kids, EDGE_NAME, line(50.0, 0.0, 50.0, 50.0));
        let level_edge = add(&mut d, &mut kids, EDGE_NAME, line(0.0, 40.0, 100.0, 40.0));
        let right_edge = add(&mut d, &mut kids, EDGE_NAME, line(100.0, 0.0, 100.0, 50.0));
        let group = live(&mut d, kids);
        let masked = group.id;
        clipped(&mut d, group, shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 50.0)));
        (d, Parts { below, below_face, masked, left, right, middle_edge, level_edge, right_edge })
    }

    fn drag(t: &mut dyn Tool, cx: &ToolContext, from: (f64, f64), to: (f64, f64)) -> Vec<Action> {
        let mut acts = t.pointer(cx, &PointerEvent::new(PointerKind::Down, from.0, from.1));
        if from != to {
            acts.extend(t.pointer(cx, &PointerEvent::new(PointerKind::Drag, to.0, to.1)));
        }
        acts.extend(t.pointer(cx, &PointerEvent::new(PointerKind::Up, to.0, to.1)));
        acts
    }

    fn set(ids: &[NodeId]) -> Vec<Action> {
        vec![Action::Exec("select.set".into(), json!({ "ids": json_ids(ids) }))]
    }

    #[test]
    fn layer_preview_and_template_control_live_paint_masks() {
        let (mut d, parts) = masked_doc();
        let hidden = Point::new(90.0, 20.0);
        assert!(!live_paint_masks(&d, parts.masked, None, false).contains(hidden));

        let layer = d.layers[0].id;
        let NodeKind::Layer { preview, .. } = &mut d.node_mut(layer).unwrap().kind else { panic!("expected a layer") };
        *preview = false;
        assert!(live_paint_masks(&d, parts.masked, None, false).is_empty());

        let NodeKind::Layer { preview, template, .. } = &mut d.node_mut(layer).unwrap().kind else { panic!("expected a layer") };
        *preview = true;
        *template = true;
        let masks = live_paint_masks(&d, parts.masked, None, true);
        assert!(masks.contains(Point::new(25.0, 20.0)));
        assert!(!masks.contains(hidden));
    }

    /// A click where the mask hides the group reaches the group below. An edge is reached by its
    /// part that shows, also from outside the mask. In outline view the mask hides nothing.
    #[test]
    fn selection_clicks_reach_what_a_mask_shows() {
        let (d, parts) = masked_doc();
        let (s, p) = (Selection::default(), paint());
        let mut cx = cx(&d, &s, &p);
        let mut t = LivePaintSelectionTool::default();
        for ((x, y), part) in [
            ((25.0, 20.0), parts.left),
            ((55.0, 20.0), parts.right),
            ((51.0, 20.0), parts.middle_edge),
            ((90.0, 20.0), parts.below_face),
            ((99.0, 20.0), parts.below_face),
            ((63.0, 40.0), parts.level_edge),
            ((70.0, 40.0), parts.below_face),
        ] {
            assert_eq!(drag(&mut t, &cx, (x, y), (x, y)), set(&[part]), "({x}, {y})");
        }
        cx.outline = true;
        assert_eq!(drag(&mut t, &cx, (90.0, 20.0), (90.0, 20.0)), set(&[parts.right]));
        assert_eq!(drag(&mut t, &cx, (99.0, 20.0), (99.0, 20.0)), set(&[parts.right_edge]));
    }

    /// A marquee takes the faces and edges that show in it.
    #[test]
    fn a_selection_marquee_takes_what_a_mask_shows() {
        let (d, parts) = masked_doc();
        let (s, p) = (Selection::default(), paint());
        let mut cx = cx(&d, &s, &p);
        let mut t = LivePaintSelectionTool::default();
        assert_eq!(drag(&mut t, &cx, (65.0, 5.0), (95.0, 45.0)), set(&[parts.below_face]));
        assert_eq!(drag(&mut t, &cx, (52.0, 5.0), (90.0, 20.0)), set(&[parts.below_face, parts.right]));
        let shown = [parts.below_face, parts.left, parts.right, parts.middle_edge, parts.level_edge];
        assert_eq!(drag(&mut t, &cx, (-10.0, -10.0), (200.0, 100.0)), set(&shown));
        cx.outline = true;
        assert_eq!(drag(&mut t, &cx, (65.0, 5.0), (95.0, 45.0)), set(&[parts.below_face, parts.right, parts.level_edge]));
    }

    #[test]
    fn a_marquee_inside_a_mask_hole_skips_the_face_in_it() {
        let mut d = Document::new(500.0, 500.0);
        let mut kids = vec![];
        let face = add(&mut d, &mut kids, FACE_NAME, shapes::rectangle(Rect::new(30.0, 30.0, 70.0, 70.0)));
        let group = live(&mut d, kids);
        let mask = BezPath::from_svg("M0 0 H100 V100 H0 Z M20 20 V80 H80 V20 Z").unwrap();
        clipped(&mut d, group, PathData::from_bezpath(&mask));
        let (s, p) = (Selection::default(), paint());
        let mut cx = cx(&d, &s, &p);
        let mut t = LivePaintSelectionTool::default();
        let (from, to) = ((25.0, 25.0), (75.0, 75.0));
        assert_eq!(drag(&mut t, &cx, from, to), [Action::Exec("select.none".into(), json!({}))]);
        cx.outline = true;
        assert_eq!(drag(&mut t, &cx, from, to), set(&[face]));
    }

    /// The Live Paint Bucket paints the group below where the mask hides the group in front, and
    /// tells the command when the view is in outline.
    #[test]
    fn the_bucket_paints_what_a_mask_shows() {
        let (d, parts) = masked_doc();
        let (s, p) = (Selection::default(), paint());
        let mut cx = cx(&d, &s, &p);
        let mut t = LivePaintBucketTool::default();
        let mut pressed = |cx: &ToolContext, x: f64| {
            let acts = drag(&mut t, cx, (x, 20.0), (x, 20.0));
            let [Action::Begin(_), Action::Preview(id, params), Action::Commit] = acts.as_slice() else { panic!("{acts:?}") };
            assert_eq!(id, "livePaint.fill");
            (params["group"].as_u64(), params.get("outline").cloned())
        };
        assert_eq!(pressed(&cx, 25.0), (Some(parts.masked.0), None));
        assert_eq!(pressed(&cx, 90.0), (Some(parts.below.0), None));
        cx.outline = true;
        assert_eq!(pressed(&cx, 90.0), (Some(parts.masked.0), Some(json!(true))));
    }

    #[test]
    fn bucket_stroke_gestures_use_the_shown_edges() {
        let (d, parts) = masked_doc();
        let (s, p) = (Selection::default(), paint());
        let mut cx = cx(&d, &s, &p);
        let mut t = LivePaintBucketTool::default();
        let ev = |kind, x, y| PointerEvent::new(kind, x, y).with_mods(Mods { shift: true, ..Default::default() });
        for (kind, x, y) in [
            (PointerKind::Down, 50.0, 20.0),
            (PointerKind::Up, 50.0, 20.0),
            (PointerKind::Down, 50.0, 20.0),
            (PointerKind::Drag, 55.0, 40.0),
            (PointerKind::Drag, 100.0, 40.0),
            (PointerKind::Up, 50.0, 20.0),
        ] {
            t.pointer(&cx, &ev(kind, x, y));
        }
        let acts = t.pointer(&cx, &ev(PointerKind::DoubleClick, 50.0, 20.0));
        let [Action::Exec(id, params)] = acts.as_slice() else { panic!("{acts:?}") };
        assert_eq!(id, "livePaint.strokeEdge");
        assert_eq!(params["group"], json!(parts.masked.0));
        assert_eq!(params["through"], json!([parts.level_edge.0]));

        cx.outline = true;
        let acts = t.pointer(&cx, &ev(PointerKind::Down, 100.0, 20.0));
        let [Action::Begin(_), Action::Preview(id, params)] = acts.as_slice() else { panic!("{acts:?}") };
        assert_eq!(id, "livePaint.strokeEdge");
        assert_eq!(params["outline"], json!(true));
        t.pointer(&cx, &ev(PointerKind::Up, 100.0, 20.0));
        let acts = t.pointer(&cx, &ev(PointerKind::DoubleClick, 100.0, 20.0));
        let [Action::Exec(id, params)] = acts.as_slice() else { panic!("{acts:?}") };
        assert_eq!(id, "livePaint.strokeEdge");
        assert_eq!(params["outline"], json!(true));
    }

    /// Over the hidden part of a selected path in a clip group, the Bucket highlights no region and a
    /// press makes no group.
    #[test]
    fn the_bucket_makes_no_group_where_a_mask_hides_the_selected_path() {
        let mut d = Document::new(500.0, 500.0);
        let layer = d.layers[0].id;
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), Appearance::default_art());
        let id = art.id;
        let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 50.0)), Appearance::default());
        clip.set_clipping_path(true);
        let mut around = Node::group(d.alloc_id(), vec![Arc::new(art), Arc::new(clip)]);
        around.set_clips(true);
        d.insert(Some(layer), usize::MAX, around).unwrap();
        let (mut s, p) = (Selection::default(), paint());
        s.set([id]);
        let cx = cx(&d, &s, &p);
        let mut t = LivePaintBucketTool::default();
        for (x, cursor, presses) in [(30.0, Cursor::LivePaintBucketFace, true), (90.0, Cursor::LivePaintBucket, false)] {
            t.pointer(&cx, &PointerEvent::new(PointerKind::Move, x, 20.0));
            assert_eq!(matches!(t.hover, LpHover::Region(_)), presses, "{x}");
            assert_eq!(t.cursor(&cx, Point::new(x, 20.0), Mods::default()), cursor, "{x}");
            let acts = drag(&mut t, &cx, (x, 20.0), (x, 20.0));
            assert_eq!(matches!(acts.as_slice(), [Action::Begin(_), Action::Preview(..), Action::Commit]), presses, "{acts:?}");
        }
    }

    /// A point on the edge of the mask that runs along the line between two faces is in neither the
    /// face the mask hides nor an edge that only meets the mask there.
    #[test]
    fn a_face_and_an_edge_that_only_meet_the_mask_are_not_reached() {
        let (d, parts) = masked_doc();
        let group = d.node(parts.masked).unwrap();
        let mask = |x0: f64, x1: f64| {
            let mut clip = Node::path(NodeId(9000), shapes::rectangle(Rect::new(x0, 0.0, x1, 50.0)), Appearance::default());
            clip.set_clipping_path(true);
            let mut around = Node::group(NodeId(9001), vec![Arc::new(group.clone()), Arc::new(clip)]);
            around.set_clips(true);
            AncestorClips::of_lineage(&[&around, group], HitOptions::default())
        };
        let seam = Point::new(50.0, 20.0);
        assert!(shown_face_at(group, &mask(0.0, 50.0), seam).is_none());
        assert_eq!(shown_face_at(group, &mask(0.0, 51.0), seam).map(|f| f.id), Some(parts.right));
        // The level edge starts where the mask on its left ends.
        let left = vec![vec![Point::new(-10.0, 40.0), Point::new(0.0, 40.0)]];
        assert_eq!(visible_edges_along(group, &left).iter().map(|e| e.id).collect::<Vec<_>>(), [parts.level_edge]);
        assert!(shown_edges_along(group, &mask(-20.0, 0.0), &left).is_empty());
    }

    /// A mask with a lower edge at `y` that steps down to 50 pt at x 80.
    fn stepped_mask(group: &Node, y: f64) -> AncestorClips {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        for p in [(100.0, 0.0), (100.0, 50.0), (80.0, 50.0), (80.0, y), (0.0, y)] {
            path.line_to(p);
        }
        path.close_path();
        let mut clip = Node::path(NodeId(9000), PathData::from_bezpath(&path), Appearance::default());
        clip.set_clipping_path(true);
        let mut around = Node::group(NodeId(9001), vec![Arc::new(group.clone()), Arc::new(clip)]);
        around.set_clips(true);
        AncestorClips::of_lineage(&[&around, group], HitOptions::default())
    }

    #[test]
    fn a_drag_only_reaches_the_shown_part_of_an_edge() {
        let (d, parts) = masked_doc();
        let group = d.node(parts.masked).unwrap();
        let masks = stepped_mask(group, 40.0 - 0.00005);
        let y = 39.99994;
        let drag = |a, b| vec![vec![Point::new(a, y), Point::new(b, y)]];
        let near = drag(10.0, 20.0);
        assert_eq!(visible_edges_along(group, &near)[0].id, parts.level_edge);
        assert!(shown_edges_along(group, &masks, &near).is_empty());
        assert_eq!(shown_edges_along(group, &masks, &drag(85.0, 95.0))[0].id, parts.level_edge);
    }

    #[test]
    fn a_drag_down_the_right_mask_boundary_reaches_both_edges() {
        let mut d = Document::new(500.0, 500.0);
        let mut kids = vec![];
        let edge = |y0, y1| shapes::line(Point::new(60.0, y0), Point::new(60.0, y1));
        let top = add(&mut d, &mut kids, EDGE_NAME, edge(0.0, 25.0));
        let bottom = add(&mut d, &mut kids, EDGE_NAME, edge(25.0, 50.0));
        let group = live(&mut d, kids);
        let id = group.id;
        clipped(&mut d, group, shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 50.0)));
        let masks = live_paint_masks(&d, id, None, false);
        let path = [vec![Point::new(60.0, 5.0), Point::new(60.0, 45.0)]];
        let reached = shown_edges_along(d.node(id).unwrap(), &masks, &path);
        assert_eq!(reached.iter().map(|e| e.id).collect::<Vec<_>>(), [top, bottom]);
    }

    #[test]
    fn a_drag_along_an_excluded_boundary_keeps_its_inside_stretch() {
        let (d, parts) = masked_doc();
        let masks = stepped_mask(d.node(parts.masked).unwrap(), 40.0);
        let path = [vec![Point::new(10.0, 40.0), Point::new(90.0, 40.0)]];
        let cut = shown_stretches(&masks, &path);
        let [inside] = cut.as_ref() else { panic!("{cut:?}") };
        let [start, end] = inside.as_slice() else { panic!("{inside:?}") };
        assert!(start.x > 80.0 && start.distance(Point::new(80.0, 40.0)) < 1e-5, "{start:?}");
        assert_eq!(*end, path[0][1]);
    }

    /// A face that cannot be cut to its mask counts by its outline and by the center of the marquee,
    /// each where it shows.
    #[test]
    fn a_face_that_cannot_be_cut_counts_where_it_shows() {
        let (d, parts) = masked_doc();
        let shown = ShownParts::new(&d, d.node(parts.masked).unwrap(), HitOptions::default());
        let right = d.node(parts.right).and_then(Node::path_data).unwrap();
        assert!(!shown.uncut_face_shows(right, Rect::new(70.0, 10.0, 110.0, 30.0)), "its outline is hidden there");
        assert!(!shown.uncut_face_shows(right, Rect::new(70.0, 10.0, 90.0, 30.0)), "its inside is hidden there");
        assert!(shown.uncut_face_shows(right, Rect::new(45.0, 10.0, 80.0, 30.0)), "its left side shows");
        assert!(shown.uncut_face_shows(right, Rect::new(52.0, 10.0, 58.0, 30.0)), "its inside shows");
    }

    /// A drag that leaves the mask and comes back gives a stretch for each part that shows.
    #[test]
    fn a_drag_is_cut_to_the_stretches_a_mask_shows() {
        let (d, parts) = masked_doc();
        let masks = live_paint_masks(&d, parts.masked, None, false);
        let chunk = |pts: &[(f64, f64)]| vec![pts.iter().map(|&p| Point::from(p)).collect::<Vec<_>>()];
        let path = chunk(&[(25.0, 20.0), (90.0, 20.0), (90.0, 10.0), (30.0, 10.0), (20.0, 10.0)]);
        let cut = shown_stretches(&masks, &path);
        let [out, back] = cut.as_ref() else { panic!("{cut:?}") };
        let near = |got: &[Point], want: &[(f64, f64)]| {
            assert_eq!(got.len(), want.len(), "{got:?}");
            for (g, w) in got.iter().zip(want) {
                assert!(g.distance(Point::from(*w)) < 1e-5, "{got:?}");
            }
        };
        near(out, &[(25.0, 20.0), (60.0, 20.0)]);
        near(back, &[(60.0, 10.0), (30.0, 10.0), (20.0, 10.0)]);
        assert!(out[1].x < 60.0 && back[0].x < 60.0, "the ends lie inside the mask: {cut:?}");
        // A press that has not moved is a point.
        let press = chunk(&[(25.0, 20.0)]);
        assert_eq!(shown_stretches(&masks, &press).as_ref(), press);
        assert_eq!(shown_stretches(&masks, &chunk(&[(90.0, 20.0)])).as_ref(), Vec::<Vec<Point>>::new());
        // A drag that ends on the edge of the mask stops inside it, and one along that edge is not
        // in the art inside it.
        let cut = shown_stretches(&masks, &chunk(&[(25.0, 20.0), (60.0, 20.0), (60.0, 30.0)])).into_owned();
        let [out] = cut.as_slice() else { panic!("{cut:?}") };
        near(out, &[(25.0, 20.0), (60.0, 20.0)]);
        assert!(out[1].x < 60.0, "{out:?}");
        // Without masks, the path stays as it is.
        assert_eq!(shown_stretches(&AncestorClips::default(), &path).as_ref(), path);
    }
}
