//! Shared points: the anchors and segments of several paths that lie on each other, as neighboring
//! shapes of a map share corners and edges. The Shared Points tool, a variant of Direct Selection
//! ([`crate::direct::DirectSelectionTool::shared_points`]), picks and moves them together.

use std::collections::{BTreeMap, BTreeSet};

use craft_geom::{CubicBez, PathData, Point};
use craft_pathops::addons::pathtools::COINCIDENCE;
use serde_json::{Value, json};
use vectorcraft_doc::hit::walk_drawn;
use vectorcraft_doc::{AnchorRef, Document, Node, NodeId, NodeKind, SegmentRef, Selection};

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
fn walk_sharing(cx: &ToolContext, mut f: impl FnMut(NodeId, &PathData)) {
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
    let back = backward(&c);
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

/// Whether segment `segment` of path `id` can lie on a straight one ([`segments_with`]): its handles are
/// near its ends. Told without a search of the document.
pub(crate) fn nearly_straight(cx: &ToolContext, id: NodeId, (subpath, segment): (usize, usize)) -> bool {
    drawn::subpath(cx.doc, id, subpath).filter(|sp| segment < sp.segment_count()).is_some_and(|sp| {
        let c = sp.segment(segment);
        // An end and its handle are each within the tolerance of the one end of the straight segment.
        c.p1.distance(c.p0) <= 2.0 * COINCIDENCE && c.p2.distance(c.p3) <= 2.0 * COINCIDENCE
    })
}

/// `anchors` as the objects a command lists them in: each path's id with its anchors.
pub(crate) fn items(anchors: &SharedAnchors) -> Vec<Value> {
    anchors.iter().map(|(id, set)| json!({"id": id.0, "anchors": set})).collect()
}

/// `params` with `segments`, when there are any, as the `with` of a command that edits them as it does
/// the pressed one.
pub(crate) fn with_segments(mut params: Value, segments: &[SharedSegment]) -> Value {
    if !segments.is_empty() {
        params["with"] = segments.iter().map(|s| json!({"id": s.id.0, "subpath": s.subpath, "segment": s.segment, "reversed": s.reversed})).collect();
    }
    params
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

/// Whether an anchor where anchor `anchor` of path `id`, selected whole, is would stay behind when the
/// selection moves.
pub(crate) fn parts_anchor(cx: &ToolContext, id: NodeId, anchor: AnchorRef) -> bool {
    whole(cx, id) && anchors_with(cx, id, anchor).iter().any(|(other, set)| set.iter().any(|r| !moves(cx, *other, r)))
}

/// Whether an end of one of the segments `shared`, which lie on one of a path selected whole, would
/// stay behind when the selection moves.
pub(crate) fn parts_segment(cx: &ToolContext, shared: &[SharedSegment]) -> bool {
    shared.iter().any(|s| {
        let count = cx.doc.node(s.id).and_then(Node::path_data).and_then(|path| path.subpaths.get(s.subpath)).map_or(1, |sp| sp.anchors.len());
        [s.segment, (s.segment + 1) % count].iter().any(|&ai| !moves(cx, s.id, &(s.subpath, ai)))
    })
}

/// Whether anchor `r` of path `id` moves with the selection.
fn moves(cx: &ToolContext, id: NodeId, r: &AnchorRef) -> bool {
    in_selection(cx, id) && cx.selection.partial(id).is_none_or(|set| set.contains(r))
}

/// The ends of the curved segments among `segments` of `path`, without those that a straight one among
/// them has too: an arrow key bends the curved ones and leaves these where they are.
pub fn held_ends(path: &PathData, segments: &BTreeSet<SegmentRef>) -> BTreeSet<AnchorRef> {
    let ends = |curved: bool| -> BTreeSet<AnchorRef> {
        let found = segments.iter().filter_map(|&(si, seg)| {
            let sp = path.subpaths.get(si).filter(|sp| seg < sp.segment_count() && sp.segment_is_line(seg) != curved)?;
            Some([(si, seg), (si, (seg + 1) % sp.anchors.len())])
        });
        found.flatten().collect()
    };
    &ends(true) - &ends(false)
}

/// The anchors that share a place with one of `moving`, the direct-selected ones that move, and don't
/// move with them. A shape selected whole moves as an object, without its neighbors' points.
fn left_behind(cx: &ToolContext, moving: &SharedAnchors) -> SharedAnchors {
    if moving.is_empty() {
        return SharedAnchors::new();
    }
    let mut at = vec![];
    for (id, set) in moving.iter().filter(|(id, _)| applies(cx, **id)) {
        let Some(path) = drawn::path(cx.doc, *id) else { continue };
        at.extend(set.iter().filter_map(|(si, ai)| path.subpaths.get(*si)?.anchors.get(*ai)).map(|a| a.p));
    }
    let selected = in_selection_all(cx);
    anchors_at(cx, at, |id, r| selected.contains(&id) && moving.get(&id).is_none_or(|set| set.contains(&r)))
}

/// The `with` of `object.nudge` for an arrow key: the anchors that join the direct-selected ones it moves,
/// and the segments that bend with the picked ones. A picked curved segment bends and its ends stay
/// ([`held_ends`]), so no anchors join those. One that lies on a picked segment that moves whole moves with
/// it, as in a drag: its ends are among the anchors listed. An unpicked segment on a picked curved one, whose
/// path another tool picked alone, bends or moves as that one does.
pub(crate) fn nudged_along(cx: &ToolContext) -> Vec<Value> {
    let mut moving = cx.selection.anchors.clone();
    for (id, segments) in &cx.selection.segments {
        if let (Some(set), Some(path)) = (moving.get_mut(id), cx.doc.node(*id).and_then(Node::path_data)) {
            let held = held_ends(path, segments);
            set.retain(|r| !held.contains(r));
        }
    }
    let picked = picked_segments(cx);
    let (beside, on_straight) = unpicked_on(cx, &picked);
    // A curve on a straight segment moves with it.
    let mut rigid = SharedAnchors::new();
    for own in on_straight.iter().filter_map(|at| picked.get(*at)) {
        own.add_to(&mut rigid);
    }
    join(&mut moving, &rigid);
    join(&mut rigid, &moved_whole(&picked, &moving));
    join(&mut moving, &rigid);
    // This takes along the unpicked segments that lie on one that moves whole.
    let mut along = left_behind(cx, &moving);
    join(&mut moving, &along);
    join(&mut along, &rigid);
    // A curve also moves whole when each of its ends moves with another shape's point.
    join(&mut along, &moved_whole(&picked, &moving));
    let mut bends: BTreeMap<NodeId, BTreeSet<SegmentRef>> = BTreeMap::new();
    for (own, other) in beside.iter().filter_map(|(at, other)| Some((picked.get(*at)?, other))) {
        if own.is_in(&moving) || other.is_in(&moving) {
            own.add_to(&mut along);
            // Listing ends that move already would let the picked segments of that path go.
            if !other.is_in(&moving) {
                other.add_to(&mut along);
            }
        } else {
            bends.entry(other.id).or_default().insert(other.ends[0]);
        }
    }
    let ids: BTreeSet<NodeId> = along.keys().chain(bends.keys()).copied().collect();
    let item = |id: NodeId| {
        let mut item = json!({"id": id.0});
        if let Some(anchors) = along.get(&id) {
            item["anchors"] = json!(anchors);
        }
        if let Some(segments) = bends.get(&id) {
            item["segments"] = json!(segments);
        }
        item
    };
    ids.into_iter().map(item).collect()
}

/// Adds `more` to `anchors`.
fn join(anchors: &mut SharedAnchors, more: &SharedAnchors) {
    for (id, set) in more {
        anchors.entry(*id).or_default().extend(set);
    }
}

/// A segment as drawn, with its path and its ends there. The first of the ends is also its place in the path.
struct DrawnSegment {
    id: NodeId,
    ends: [AnchorRef; 2],
    curve: CubicBez,
    straight: bool,
}

impl DrawnSegment {
    fn of(id: NodeId, path: &PathData, (si, seg): SegmentRef) -> Option<Self> {
        let sp = path.subpaths.get(si).filter(|sp| seg < sp.segment_count())?;
        let ends = [(si, seg), (si, (seg + 1) % sp.anchors.len())];
        Some(Self { id, ends, curve: sp.segment(seg), straight: sp.segment_is_line(seg) })
    }

    /// The x of the middle of its ends, which segments that lie on each other share.
    fn middle(&self) -> f64 {
        self.curve.p0.midpoint(self.curve.p3).x
    }

    /// Whether it and `other` lie on each other, running either way.
    fn is_on(&self, other: &Self) -> bool {
        lies_on(&self.curve, &other.curve) || lies_on(&self.curve, &backward(&other.curve))
    }

    /// Whether both its ends are among `anchors`.
    fn is_in(&self, anchors: &SharedAnchors) -> bool {
        anchors.get(&self.id).is_some_and(|set| self.ends.iter().all(|r| set.contains(r)))
    }

    /// Adds its ends to `anchors`.
    fn add_to(&self, anchors: &mut SharedAnchors) {
        anchors.entry(self.id).or_default().extend(self.ends);
    }
}

/// The picked segments of paths whose points can be shared, by the middle of their ends.
fn picked_segments(cx: &ToolContext) -> Vec<DrawnSegment> {
    let mut picked = vec![];
    for (&id, segments) in cx.selection.segments.iter().filter(|(id, _)| applies(cx, **id)) {
        let Some(path) = drawn::path(cx.doc, id) else { continue };
        picked.extend(segments.iter().filter_map(|r| DrawnSegment::of(id, &path, *r)));
    }
    picked.sort_by(|a, b| a.middle().total_cmp(&b.middle()));
    picked
}

/// The segments that lie on a curved one of `picked` and are not picked themselves, each once with the place in
/// `picked` of the first one it lies on, and the places there of every curved one that such a straight segment lies on.
/// Those of a path selected whole, which moves as an object, are left out.
fn unpicked_on(cx: &ToolContext, picked: &[DrawnSegment]) -> (Vec<(usize, DrawnSegment)>, BTreeSet<usize>) {
    let (mut found, mut on_straight) = (vec![], BTreeSet::new());
    if picked.iter().all(|s| s.straight) {
        return (found, on_straight);
    }
    walk_sharing(cx, |id, path| {
        let own = cx.selection.segments.get(&id);
        for (si, sp) in path.subpaths.iter().enumerate() {
            for r in (0..sp.segment_count()).map(|seg| (si, seg)).filter(|r| own.is_none_or(|own| !own.contains(r))) {
                let Some(other) = DrawnSegment::of(id, path, r) else { continue };
                let first = picked.partition_point(|s| s.middle() < other.middle() - COINCIDENCE);
                let near = picked.iter().enumerate().skip(first).take_while(|(_, s)| s.middle() <= other.middle() + COINCIDENCE);
                let mut on = near.filter(|(_, s)| !s.straight && s.is_on(&other)).map(|(at, _)| at);
                let Some(at) = on.next() else { continue };
                if is_source(cx, id) || whole(cx, id) {
                    return;
                }
                if other.straight {
                    on_straight.extend(on.chain([at]));
                }
                found.push((at, other));
            }
        }
    });
    (found, on_straight)
}

/// The ends of the curved ones of `picked` that lie on another one, when both ends of either are among
/// `moving`: those of a straight one, or of a curve between two picked straight ones.
fn moved_whole(picked: &[DrawnSegment], moving: &SharedAnchors) -> SharedAnchors {
    let mut found = SharedAnchors::new();
    for (i, a) in picked.iter().enumerate() {
        // The ones that lie on each other are next to each other.
        for b in picked[i + 1..].iter().take_while(|b| b.middle() - a.middle() <= COINCIDENCE) {
            if (a.is_in(moving) || b.is_in(moving)) && a.is_on(b) {
                for s in [a, b].into_iter().filter(|s| !s.straight) {
                    s.add_to(&mut found);
                }
            }
        }
    }
    found
}

/// `c` from its end to its start.
fn backward(c: &CubicBez) -> CubicBez {
    CubicBez::new(c.p3, c.p2, c.p1, c.p0)
}

/// Whether the ends and the handles of `a` and `b` are at the same places, both running the same way.
fn lies_on(a: &CubicBez, b: &CubicBez) -> bool {
    [(a.p0, b.p0), (a.p1, b.p1), (a.p2, b.p2), (a.p3, b.p3)].iter().all(|(p, q)| p.distance(*q) <= COINCIDENCE)
}

/// The anchors that join a move of the direct-selected ones ([`take_along`]).
pub(crate) struct TakenAlong {
    /// Those `path.moveAnchors` lists in `with`.
    pub anchors: SharedAnchors,
    /// The selection with them.
    pub selection: Selection,
}

/// As a move of the direct-selected anchors begins: the anchors that share a place with one that
/// moves and stay behind so far, such as a third shape's corner at the end of a picked edge.
pub(crate) fn take_along(cx: &ToolContext) -> TakenAlong {
    let mut selection = cx.selection.clone();
    let mut anchors = left_behind(cx, &selection.anchors);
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
