//! Shared points: the anchors and segments of several paths that lie on each other, as neighboring
//! shapes of a map share corners and edges. The Shared Points tool, a variant of Direct Selection
//! ([`crate::direct::DirectSelectionTool::shared_points`]), picks and moves them together.

use std::collections::{BTreeMap, BTreeSet};

use craft_geom::{CubicBez, Point};
use craft_pathops::addons::pathtools::COINCIDENCE;
use serde_json::{Value, json};
use vectorcraft_doc::hit::walk_drawn;
use vectorcraft_doc::{AnchorRef, Document, Node, NodeId, NodeKind, Selection};

use crate::direct::{in_selection, in_selection_all};
use crate::{Action, ToolContext, drawn};

/// The Shared Points tool's id.
pub const ID: &str = "sharedPoints";

/// Points, each with a value, sorted so that the ones near a place are found without reading them
/// all.
pub struct PointIndex<T>(Vec<(Point, T)>);

impl<T> PointIndex<T> {
    pub fn new(mut points: Vec<(Point, T)>) -> Self {
        points.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
        Self(points)
    }

    /// The value of a point no farther than `tol` from `p`: the leftmost such point's.
    pub fn within(&self, p: Point, tol: f64) -> Option<&T> {
        let start = self.0.partition_point(|(q, _)| q.x < p.x - tol);
        self.0.iter().skip(start).take_while(|(q, _)| q.x <= p.x + tol).find(|(q, _)| q.distance(p) <= tol).map(|(_, v)| v)
    }
}

/// Anchors of several paths, each path with its anchors.
pub(crate) type SharedAnchors = BTreeMap<NodeId, BTreeSet<AnchorRef>>;

/// A segment of another path that lies on the pressed one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SharedSegment {
    pub id: NodeId,
    pub subpath: usize,
    pub segment: usize,
    /// It runs from the pressed segment's end to its start.
    pub reversed: bool,
    /// Its handles are on its anchors.
    pub straight: bool,
}

#[cfg(test)]
thread_local! {
    /// How many times this thread has searched the document for shared points.
    pub(crate) static SEARCHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether the points of `n` are shared with other paths: those of a path that is no guide. A
/// connector's ends follow the objects it is bound to.
fn shares(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { guide: false, .. }) && n.extras().connector.is_none()
}

/// Gives `f` each path whose points can be shared and the tool may edit (visible, unlocked and, in
/// isolation mode, inside the isolated object), as the canvas draws it.
fn walk_sharing(cx: &ToolContext, mut f: impl FnMut(NodeId, &craft_geom::PathData)) {
    #[cfg(test)]
    SEARCHES.set(SEARCHES.get() + 1);
    let editable = cx.doc.editable();
    walk_drawn(
        cx.doc,
        cx.isolation,
        |n| shares(n) && editable(n.id),
        |n, drawn, _| {
            if let Some(path) = drawn.path_data() {
                f(n.id, path);
            }
        },
    );
}

/// Whether `id` is a path whose points can be shared.
fn applies(cx: &ToolContext, id: NodeId) -> bool {
    cx.doc.node(id).is_some_and(shares) && !is_source(cx, id)
}

/// Whether `id` is the source of an envelope that isn't being edited or of a repeat, which can draw
/// it elsewhere than where its points are.
fn is_source(cx: &ToolContext, id: NodeId) -> bool {
    let redraws = |id: &NodeId| cx.doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Envelope { editing: false, .. } | NodeKind::Repeat(_)));
    cx.doc.ancestry(id).is_some_and(|around| around.iter().any(redraws))
}

/// The anchors at the points `at`, except those `skip` accepts.
fn anchors_at(cx: &ToolContext, at: Vec<Point>, skip: impl Fn(NodeId, AnchorRef) -> bool) -> SharedAnchors {
    let mut found = SharedAnchors::new();
    if at.is_empty() {
        return found;
    }
    let index = PointIndex::new(at.into_iter().map(|p| (p, ())).collect());
    walk_sharing(cx, |id, path| {
        for (si, ai, a) in path.anchors() {
            if index.within(a.p, COINCIDENCE).is_some() && !skip(id, (si, ai)) {
                found.entry(id).or_default().insert((si, ai));
            }
        }
    });
    found.retain(|id, _| !is_source(cx, *id));
    found
}

/// Whether anchors are selected and all of them are at one place, as the ones a press picks together
/// are, so that they show as one point.
pub fn shows_one_point(doc: &Document, selection: &Selection) -> bool {
    let mut at: Option<Point> = None;
    let mut here = |p: Point| at.get_or_insert(p).distance(p) <= COINCIDENCE;
    let all_here = selection.objects.iter().all(|&id| {
        let set = selection.partial(id);
        let picked = |si: usize, ai: usize| set.is_none_or(|set| set.contains(&(si, ai)));
        drawn::path(doc, id).is_some_and(|path| path.anchors().filter(|(si, ai, _)| picked(*si, *ai)).all(|(_, _, a)| here(a.p)))
    });
    all_here && at.is_some() && selection.segments.is_empty()
}

/// `cx` as the Shared Points tool reads it: the anchors at one place that are selected together count as the one point they
/// show as, so its handles show and drag with Show handles when multiple anchors are selected off.
pub fn tool_context<'a>(cx: &ToolContext<'a>) -> ToolContext<'a> {
    ToolContext { handles_multiple: cx.handles_multiple || shows_one_point(cx.doc, cx.selection), ..*cx }
}

/// Whether anchors are selected and all of them are where anchor `anchor` of path `id` is, so that
/// they show as one point. False when no other anchor is there.
pub(crate) fn one_point_selected(cx: &ToolContext, id: NodeId, anchor: AnchorRef) -> bool {
    let with = anchors_with(cx, id, anchor);
    let here = |other: NodeId, r: AnchorRef| (other, r) == (id, anchor) || with.get(&other).is_some_and(|set| set.contains(&r));
    let all_here = |other: NodeId| match cx.selection.partial(other) {
        Some(set) => set.iter().all(|r| here(other, *r)),
        // Selected whole: a path of a single anchor is, once that anchor is picked.
        None => cx.doc.node(other).and_then(Node::path_data).is_some_and(|path| path.anchors().all(|(si, ai, _)| here(other, (si, ai)))),
    };
    !with.is_empty() && cx.selection.objects.iter().all(|other| all_here(*other))
}

/// The other anchors where anchor `anchor` of path `id` is.
pub(crate) fn anchors_with(cx: &ToolContext, id: NodeId, anchor: AnchorRef) -> SharedAnchors {
    if !applies(cx, id) {
        return SharedAnchors::new();
    }
    let at = drawn::anchor(cx.doc, id, anchor.0, anchor.1).map(|a| a.p);
    anchors_at(cx, at.into_iter().collect(), |other, r| other == id && r == anchor)
}

/// The other segments with the ends and the handles of segment `segment` of path `id`, running
/// either way.
pub(crate) fn segments_with(cx: &ToolContext, id: NodeId, (subpath, segment): (usize, usize)) -> Vec<SharedSegment> {
    let mut found = vec![];
    if !applies(cx, id) {
        return found;
    }
    let Some(sp) = drawn::subpath(cx.doc, id, subpath).filter(|sp| segment < sp.segment_count()) else { return found };
    let c = sp.segment(segment);
    let back = CubicBez::new(c.p3, c.p2, c.p1, c.p0);
    let lies_on =
        |a: &CubicBez, b: &CubicBez| [(a.p0, b.p0), (a.p1, b.p1), (a.p2, b.p2), (a.p3, b.p3)].iter().all(|(p, q)| p.distance(*q) <= COINCIDENCE);
    walk_sharing(cx, |other, path| {
        for (si, sp) in path.subpaths.iter().enumerate() {
            for seg in (0..sp.segment_count()).filter(|seg| (other, si, *seg) != (id, subpath, segment)) {
                let s = sp.segment(seg);
                let reversed = lies_on(&s, &back);
                if reversed || lies_on(&s, &c) {
                    found.push(SharedSegment { id: other, subpath: si, segment: seg, reversed, straight: sp.segment_is_line(seg) });
                }
            }
        }
    });
    found.retain(|s| !is_source(cx, s.id));
    found
}

/// `anchors` as the objects a command lists them in: each path's id with its anchors.
pub(crate) fn items(anchors: &SharedAnchors) -> Vec<Value> {
    anchors.iter().map(|(id, set)| json!({"id": id.0, "anchors": set})).collect()
}

/// `select.anchorsMany` for `anchors` in `mode` (add or subtract). None without anchors.
fn select_anchors(anchors: &SharedAnchors, mode: &str) -> Option<Action> {
    let items = items(anchors);
    (!items.is_empty()).then(|| Action::Exec("select.anchorsMany".into(), json!({"items": items, "mode": mode})))
}

/// `select.segments` for `segment` in `mode` (add or toggle).
fn select_segment(s: &SharedSegment, mode: &str) -> Action {
    Action::Exec("select.segments".into(), json!({"id": s.id.0, "segments": [[s.subpath, s.segment]], "mode": mode}))
}

/// Whether path `id` is selected whole, itself or in a selected group.
fn whole(cx: &ToolContext, id: NodeId) -> bool {
    in_selection(cx, id) && cx.selection.partial(id).is_none()
}

/// What follows a pick of anchor `anchor` of path `id` alone: the anchors that share its place are
/// picked too.
pub(crate) fn pick_anchors(cx: &ToolContext, id: NodeId, anchor: AnchorRef) -> Option<Action> {
    select_anchors(&anchors_with(cx, id, anchor), "add")
}

/// What a Shift-click on anchor `anchor` of path `id` does: `toggle` for that one alone, and the
/// anchors that share its place leave the selection with it, or join it. A path selected whole has
/// them already.
pub(crate) fn toggle_anchors(cx: &ToolContext, id: NodeId, anchor: AnchorRef, toggle: Action) -> Vec<Action> {
    let mut anchors = anchors_with(cx, id, anchor);
    if anchors.is_empty() {
        return vec![toggle];
    }
    // The end of a picked segment isn't a selected anchor: the click selects it.
    let has = |id: NodeId, r: &AnchorRef| {
        in_selection(cx, id) && !cx.selection.segments.contains_key(&id) && cx.selection.partial(id).is_none_or(|set| set.contains(r))
    };
    let selected = has(id, &anchor);
    if selected {
        // Taking an anchor out of a path lets its picked segments go, so a path without the anchor
        // is left alone.
        anchors.retain(|other, set| {
            set.retain(|r| has(*other, r));
            !set.is_empty()
        });
    } else {
        anchors.retain(|other, _| *other == id || !whole(cx, *other));
    }
    // A path selected itself changes with the others in one command, so each shape keeps or loses the
    // anchor alike. For one inside a selected object, the toggle puts the objects inside in its place.
    let mut out = vec![];
    if cx.selection.contains(id) {
        anchors.entry(id).or_default().insert(anchor);
    } else {
        out.push(toggle);
    }
    out.extend(select_anchors(&anchors, if selected { "subtract" } else { "add" }));
    out
}

/// What follows a pick of a segment alone: the segments `shared` that lie on it are picked too.
pub(crate) fn pick_segments(shared: &[SharedSegment]) -> impl Iterator<Item = Action> + '_ {
    shared.iter().map(|s| select_segment(s, "add"))
}

/// What follows a Shift-click on a segment of path `id`, `selected` before it: the segments `shared`
/// that lie on it leave the selection with it, or join it. A path selected whole has them already;
/// when `id` is selected whole too, the click leaves only the segment of each selected.
pub(crate) fn toggle_segments(cx: &ToolContext, id: NodeId, shared: &[SharedSegment], selected: bool) -> Vec<Action> {
    let has = |s: &SharedSegment| cx.selection.segments.get(&s.id).is_some_and(|set| set.contains(&(s.subpath, s.segment)));
    let changes = shared.iter().filter(|s| has(s) == selected && (selected || whole(cx, id) || !whole(cx, s.id)));
    changes.map(|s| select_segment(s, if selected { "toggle" } else { "add" })).collect()
}

/// The anchors that join a move of the direct-selected ones ([`take_along`]).
pub(crate) struct TakenAlong {
    /// Those `path.moveAnchors` lists in `with`.
    pub anchors: SharedAnchors,
    /// The selection with them.
    pub selection: Selection,
}

/// As a move of the direct-selected anchors begins: the anchors that share a place with one that
/// moves and stay behind so far, such as a third shape's corner at the end of a picked edge. A shape
/// selected whole moves as an object, without its neighbors' points.
pub(crate) fn take_along(cx: &ToolContext) -> TakenAlong {
    let mut selection = cx.selection.clone();
    if selection.anchors.is_empty() {
        return TakenAlong { anchors: SharedAnchors::new(), selection };
    }
    let mut at = vec![];
    for (id, set) in cx.selection.anchors.iter().filter(|(id, _)| applies(cx, **id)) {
        let Some(path) = drawn::path(cx.doc, *id) else { continue };
        at.extend(set.iter().filter_map(|(si, ai)| path.subpaths.get(*si)?.anchors.get(*ai)).map(|a| a.p));
    }
    let selected = in_selection_all(cx);
    let moves = |id: NodeId, r: AnchorRef| selected.contains(&id) && cx.selection.partial(id).is_none_or(|set| set.contains(&r));
    let mut anchors = anchors_at(cx, at, moves);
    for (id, set) in &mut anchors {
        // Adding an anchor to a path lets its picked segments go, and their ends with them: they are
        // added again as anchors.
        set.extend(cx.selection.partial(*id).into_iter().flatten().copied());
        selection.add(*id);
        selection.segments.remove(id);
        if cx.doc.node(*id).and_then(Node::path_data).is_some_and(|path| path.anchors().all(|(si, ai, _)| set.contains(&(si, ai)))) {
            selection.anchors.remove(id);
        } else {
            selection.anchors.insert(*id, set.clone());
        }
    }
    TakenAlong { anchors, selection }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A point is found within the tolerance on every side, the leftmost first, and not beyond it,
    /// also when only its x is near.
    #[test]
    fn a_point_index_finds_the_points_within_the_tolerance() {
        let index = PointIndex::new(vec![
            (Point::new(10.0, 0.0), 'c'),
            (Point::new(0.0, 0.0), 'a'),
            (Point::new(0.5, 0.0), 'b'),
            (Point::new(5.0, 9.0), 'd'),
        ]);
        assert_eq!(index.within(Point::new(0.4, 0.0), 0.5), Some(&'a'), "both 'a' and 'b' are near");
        assert_eq!(index.within(Point::new(1.0, 0.0), 0.5), Some(&'b'));
        assert_eq!(index.within(Point::new(10.0, -0.5), 0.5), Some(&'c'));
        assert_eq!(index.within(Point::new(9.4, 0.0), 0.5), None);
        assert_eq!(index.within(Point::new(5.0, 0.0), 0.5), None);
        assert_eq!(PointIndex::<()>::new(vec![]).within(Point::ZERO, 1.0), None);
    }
}
