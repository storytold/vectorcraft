//! Anchors on the edges of other shapes: an edge that a moving anchor lies on gets an anchor there that moves with it,
//! and an anchor that lies on an edge that changes shape keeps its place on it.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use craft_geom::kurbo::{ParamCurveDeriv, ParamCurveNearest};
use craft_geom::{CubicBez, ParamCurve, PathData, Point, Rect, SubPath};
use craft_pathops::addons::pathtools::COINCIDENCE;
use serde_json::{Value, json};
use vectorcraft_doc::{AnchorRef, NodeId, SegmentRef};

use super::{Boxes, PointIndex, SharedAnchors, anchors_with, applies, backward, held_ends, is_source, place_along, walk_sharing};
use crate::direct::{Masks, in_selection_all, press_keeps_selection};
use crate::{ToolContext, drawn};

/// The largest distance from an edge at which a point counts as on it, in points of the document.
const MAX_REACH: f64 = 0.25;

/// Where on an edge a point lies.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgePlace {
    /// The parameter of the edge's curve.
    pub t: f64,
    /// Set when the place is as near an end of the edge as a point on the edge can be off it: true for its last end,
    /// false for its first.
    pub at_end: Option<bool>,
    /// How far from the edge a point can be to count as on it. Two places on the edge that are as near each other are one.
    pub reach: f64,
}

/// How far from the edge `c` a point can be to count as on it: 1/5000 of the length of its ends and handles in a row,
/// from [`COINCIDENCE`] to [`MAX_REACH`]. A circle drawn with four curves is off the true one by about as much.
fn reach(c: &CubicBez) -> f64 {
    let length = c.p0.distance(c.p1) + c.p1.distance(c.p2) + c.p2.distance(c.p3);
    (length / 5000.0).clamp(COINCIDENCE, MAX_REACH)
}

/// The place of `p` on the edge `c`. None away from the edge, and at an end of it or past one.
pub fn place_on_edge(c: &CubicBez, p: Point) -> Option<EdgePlace> {
    if !around(c).contains(p) {
        return None;
    }
    let reach = reach(c);
    let (at, t) = nearest_on_edge(c, p)?;
    if at.distance(p) > reach || at.distance(c.p0) <= COINCIDENCE || at.distance(c.p3) <= COINCIDENCE {
        return None;
    }
    let at_end = if at.distance(c.p0) <= reach { Some(false) } else { (at.distance(c.p3) <= reach).then_some(true) };
    Some(EdgePlace { t, at_end, reach })
}

/// The point of `c` nearest to `p` and its parameter. None past the ends of a straight edge.
pub fn nearest_on_edge(c: &CubicBez, p: Point) -> Option<(Point, f64)> {
    if c.p0 == c.p1 && c.p2 == c.p3 {
        let t = place_along(*c, p)?;
        return Some((c.eval(t), t));
    }
    // A coarse search, and then a few steps to where the line to `p` is at right angles to the curve.
    let mut t = c.nearest(p, 1e-3).t;
    let (first, second) = (c.deriv(), c.deriv().deriv());
    for _ in 0..4 {
        let (off, along) = (c.eval(t) - p, first.eval(t).to_vec2());
        let slope = along.hypot2() + off.dot(second.eval(t).to_vec2());
        if slope > 0.0 {
            t = (t - off.dot(along) / slope).clamp(0.0, 1.0);
        }
    }
    Some((c.eval(t), t))
}

/// Whether the edges beside anchor `ai` of `sp` leave the edge `c` on its two sides, so that the shapes cross there
/// instead of touching. An edge that runs along `c` is on neither side.
fn crosses(sp: &SubPath, ai: usize, c: &CubicBez) -> bool {
    let before = if ai > 0 { Some(ai - 1) } else { sp.anchors.len().checked_sub(1) };
    let edge = |seg: usize| (seg < sp.segment_count()).then(|| sp.segment(seg));
    let branches = [before.and_then(edge).map(|b| backward(&b)), edge(ai)];
    let [Some(a), Some(b)] = branches.map(|branch| side_of(&branch?, c)) else { return false };
    a != b
}

/// The side of the edge `c` that the curve `branch`, which starts on it, leaves it to. None while it runs along `c`.
fn side_of(branch: &CubicBez, c: &CubicBez) -> Option<bool> {
    let off = 2.0 * reach(c);
    [0.001, 0.004, 0.016, 0.0625, 0.25, 0.5, 1.0].into_iter().find_map(|t| {
        let q = branch.eval(t);
        // Past the ends of a straight edge, the line it is on has the same sides.
        let (at, along) = nearest_on_edge(c, q).unwrap_or((c.p0, 0.0));
        let mut tangent = c.deriv().eval(along).to_vec2();
        if tangent.hypot() <= COINCIDENCE {
            tangent = c.p3 - c.p0;
        }
        let away = tangent.cross(q - at) / tangent.hypot();
        (away.abs() > off).then_some(away > 0.0)
    })
}

/// An edge to add an anchor to.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Split {
    segment: SegmentRef,
    /// Where the anchor goes.
    at: Point,
    /// The anchor joins the selection, because the one that it is added for is selected itself.
    select: bool,
}

type EdgeRef = (NodeId, SegmentRef);

/// The edges each anchor of a path rests on.
pub(super) type Resting = BTreeMap<NodeId, BTreeMap<AnchorRef, BTreeSet<EdgeRef>>>;

/// The named edges of the anchors in one item of `with` or `follow`.
pub(super) fn edge_entries(anchors: &BTreeMap<AnchorRef, BTreeSet<EdgeRef>>) -> Value {
    anchors.iter().flat_map(|(&(si, ai), edges)| edges.iter().map(move |(id, (subpath, seg))| json!([si, ai, id.0, subpath, seg]))).collect()
}

/// What a move does to the edges that the moving anchors lie on, and to the anchors on the edges it changes.
#[derive(Clone, Debug, Default)]
pub(crate) struct Ties {
    /// The edges of each path that get an anchor, which moves too.
    splits: BTreeMap<NodeId, Vec<Split>>,
    /// The existing anchors at the ends of `splits` that move in place of new ones.
    pub(super) corners: SharedAnchors,
    /// The other paths' anchors that move with `corners`.
    pub(super) joined: SharedAnchors,
    /// The anchors that keep their places on edges that change.
    pub(super) resting: Resting,
}

impl Ties {
    /// Whether the move has no edge ties.
    pub(super) fn is_empty(&self) -> bool {
        self.splits.is_empty() && self.joined.is_empty() && self.resting.is_empty()
    }

    /// The paths that they change.
    pub(super) fn paths(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.splits.keys().chain(self.joined.keys()).chain(self.resting.keys()).copied()
    }

    /// The edges that get an anchor.
    pub(super) fn split_edges(&self) -> impl Iterator<Item = (NodeId, SegmentRef)> + '_ {
        self.splits.iter().flat_map(|(id, splits)| splits.iter().map(|split| (*id, split.segment)))
    }

    /// Adds them to `items`, the `with` of a move, found in Outline view or not.
    pub(super) fn add_to(&self, items: &mut Vec<Value>, outline: bool) {
        for (id, splits) in &self.splits {
            for select in [true, false] {
                let list: Vec<Value> =
                    splits.iter().filter(|s| s.select == select).map(|s| json!([s.segment.0, s.segment.1, s.at.x, s.at.y])).collect();
                if !list.is_empty() {
                    add_to_item(items, *id, select, outline, ("splits", list.into()));
                }
            }
        }
        for (id, anchors) in &self.joined {
            let mut item = json!({"id": id.0, "anchors": anchors});
            super::stays_apart(&mut item, outline);
            items.push(item);
        }
        for (id, anchors) in &self.resting {
            add_to_item(items, *id, false, outline, ("onEdges", edge_entries(anchors)));
        }
    }
}

/// Sets `list` in the item of `items` for path `id` whose anchors join the selection or not as `select` says. Adds the
/// item when there is none.
fn add_to_item(items: &mut Vec<Value>, id: NodeId, select: bool, outline: bool, list: (&str, Value)) {
    let is_it = |item: &&mut Value| item["id"] == json!(id.0) && item["select"].as_bool().unwrap_or(true) == select;
    let item = if let Some(item) = items.iter_mut().find(is_it) {
        item
    } else {
        let mut item = json!({"id": id.0});
        if !select {
            item["select"] = json!(false);
        }
        items.push(item);
        let Some(item) = items.last_mut() else { return };
        item
    };
    item[list.0] = list.1;
    if outline {
        item["outline"] = json!(true);
    }
}

/// A moving anchor that can lie on an edge that stays.
struct Tip {
    id: NodeId,
    anchor: AnchorRef,
    /// It is selected itself.
    select: bool,
}

/// An edge that changes.
struct Host {
    id: NodeId,
    segment: SegmentRef,
    curve: CubicBez,
}

/// Moving anchors with their places.
type Tips = Vec<(Point, Tip)>;

/// Changing edges with the boxes round them ([`around`]).
type Hosts = Vec<(Rect, Host)>;

/// The box round the edge `c`, as far out as a point on it can be.
fn around(c: &CubicBez) -> Rect {
    Rect::from_points(c.p0, c.p3).union(Rect::from_points(c.p1, c.p2)).inflate(MAX_REACH, MAX_REACH)
}

/// Segment `segment` of `path`.
fn curve(path: &PathData, (si, seg): SegmentRef) -> Option<CubicBez> {
    path.subpaths.get(si).filter(|sp| seg < sp.segment_count()).map(|sp| sp.segment(seg))
}

/// The segments of path `id` beside the anchors `set`, and those beside the ends of the curves `bent`: a curve that
/// bends turns the other handle of a smooth anchor at its end.
fn changed(id: NodeId, path: &PathData, set: &BTreeSet<AnchorRef>, bent: Option<&BTreeSet<SegmentRef>>) -> Hosts {
    let ends = bent.map(|bent| held_ends(path, bent)).unwrap_or_default();
    let mut segments: BTreeSet<SegmentRef> = BTreeSet::new();
    for &(si, ai) in set.iter().chain(&ends) {
        let last = path.subpaths.get(si).and_then(|sp| sp.anchors.len().checked_sub(1));
        segments.insert((si, ai));
        segments.extend(ai.checked_sub(1).or(last).map(|before| (si, before)));
    }
    let hosts = segments.into_iter().filter_map(|r| Some(Host { id, segment: r, curve: curve(path, r)? }));
    hosts.map(|host| (around(&host.curve), host)).collect()
}

/// The anchors that change on their own in an edit, which the search for the others goes by.
struct Search<'a, 'd> {
    cx: &'a ToolContext<'d>,
    masks: Masks<'a, 'd>,
    /// The anchors that move, or whose handles change.
    taken: &'a SharedAnchors,
    /// The curves of each path that bend.
    bent: &'a BTreeMap<NodeId, BTreeSet<SegmentRef>>,
    /// The objects that move whole, with what is in them.
    whole: HashSet<NodeId>,
}

impl Search<'_, '_> {
    /// Whether the edit already moves this anchor or its handles.
    fn takes(&self, id: NodeId, r: AnchorRef) -> bool {
        self.taken.get(&id).is_some_and(|set| set.contains(&r))
    }

    /// Whether the edges of path `id` can take part. One of a shape that moves whole moves with it.
    fn can_change(&self, id: NodeId) -> bool {
        !self.whole.contains(&id) && !is_source(self.cx, id)
    }

    /// The moving anchors that can lie on other edges, with the places `picked` of the ones selected themselves, and the
    /// edges that the move changes. Of the shapes that move whole, only the ends of open paths add anchors to edges.
    fn moved(&self, picked: &PointIndex<()>) -> (Tips, Hosts) {
        let (mut tips, mut hosts) = (vec![], vec![]);
        let none = BTreeSet::new();
        let ids: BTreeSet<NodeId> = self.taken.keys().chain(self.bent.keys()).copied().collect();
        for id in ids.into_iter().filter(|id| applies(self.cx, *id)) {
            let Some(path) = drawn::path(self.cx.doc, id) else { continue };
            let set = self.taken.get(&id).unwrap_or(&none);
            let shows = self.masks.show(id);
            for &anchor in set {
                if let Some(a) = path.subpaths.get(anchor.0).and_then(|sp| sp.anchors.get(anchor.1)).filter(|a| shows(a.p)) {
                    tips.push((a.p, Tip { id, anchor, select: picked.within(a.p, COINCIDENCE).is_some() }));
                }
            }
            hosts.extend(changed(id, &path, set, self.bent.get(&id)));
        }
        if self.whole.is_empty() {
            return (tips, hosts);
        }
        walk_sharing(self.cx, |id, path| {
            if !self.whole.contains(&id) || is_source(self.cx, id) {
                return;
            }
            let shows = self.masks.show(id);
            for (si, sp) in path.subpaths.iter().enumerate() {
                let edges = (0..sp.segment_count()).map(|seg| Host { id, segment: (si, seg), curve: sp.segment(seg) });
                hosts.extend(edges.map(|host| (around(&host.curve), host)));
                if !sp.closed {
                    let ends = BTreeSet::from([0, sp.anchors.len().saturating_sub(1)]);
                    let ends = ends.into_iter().filter_map(|ai| Some((sp.anchors.get(ai)?.p, ai))).filter(|(p, _)| shows(*p));
                    tips.extend(ends.map(|(p, ai)| (p, Tip { id, anchor: (si, ai), select: false })));
                }
            }
        });
        (tips, hosts)
    }

    /// The edges that `tips` lie on, except those of their own subpaths and those that move or bend already.
    fn splits(&self, tips: Tips) -> BTreeMap<NodeId, Vec<Split>> {
        let mut found: BTreeMap<NodeId, Vec<Split>> = BTreeMap::new();
        if tips.is_empty() {
            return found;
        }
        let ids: BTreeSet<NodeId> = tips.iter().map(|(_, tip)| tip.id).collect();
        let paths: BTreeMap<NodeId, _> = ids.into_iter().filter_map(|id| Some((id, drawn::path(self.cx.doc, id)?))).collect();
        let crossing = |tip: &Tip, c: &CubicBez| {
            let sp = paths.get(&tip.id).and_then(|path| path.subpaths.get(tip.anchor.0));
            sp.is_some_and(|sp| crosses(sp, tip.anchor.1, c))
        };
        let tips = PointIndex::new(tips);
        walk_sharing(self.cx, |id, path| {
            let shows = self.masks.show(id);
            let mut splits: Vec<Split> = vec![];
            for (si, sp) in path.subpaths.iter().enumerate() {
                for seg in 0..sp.segment_count() {
                    let c = sp.segment(seg);
                    let ends = [seg, (seg + 1) % sp.anchors.len()].map(|ai| self.takes(id, (si, ai)));
                    if ends == [true; 2] || self.bent.get(&id).is_some_and(|set| set.contains(&(si, seg))) {
                        continue;
                    }
                    for (at, tip) in tips.inside(around(&c)).filter(|(_, tip)| (tip.id, tip.anchor.0) != (id, si)) {
                        let Some(place) = place_on_edge(&c, *at) else { continue };
                        // An end of the edge that moves is there already.
                        let moves = place.at_end.is_some_and(|last| ends[usize::from(last)]);
                        if !moves && shows(c.eval(place.t)) && !crossing(tip, &c) {
                            add_split(&mut splits, Split { segment: (si, seg), at: *at, select: tip.select });
                        }
                    }
                }
            }
            if !splits.is_empty() && self.can_change(id) {
                found.insert(id, splits);
            }
        });
        found
    }

    /// Finds stationary anchors of other paths that share a moving corner's place.
    fn shared_corners(&self, corners: &SharedAnchors) -> SharedAnchors {
        let mut joined = SharedAnchors::new();
        for (&id, set) in corners {
            for &r in set {
                for (other, mut anchors) in super::visible_anchors_with(self.cx, &self.masks, id, r) {
                    if other != id && self.can_change(other) {
                        anchors.retain(|r| !self.takes(other, *r) && !corners.get(&other).is_some_and(|set| set.contains(r)));
                        if !anchors.is_empty() {
                            joined.entry(other).or_default().extend(anchors);
                        }
                    }
                }
            }
        }
        joined
    }

    /// Whether the point `p` of anchor `r` of path `id`, `path` as drawn, lies on the edge `host`.
    fn rests(&self, (id, r): (NodeId, AnchorRef), path: &PathData, p: Point, host: &Host) -> bool {
        let place = place_on_edge(&host.curve, p).filter(|_| (host.id, host.segment.0) != (id, r.0));
        place.is_some_and(|place| self.masks.show(host.id)(host.curve.eval(place.t)))
            && path.subpaths.get(r.0).is_some_and(|sp| !crosses(sp, r.1, &host.curve))
    }

    /// Records the anchors on the first edges and returns the edges beside those anchors.
    fn first_resting(&self, edges: &Boxes<Host>, found: &mut Resting) -> Hosts {
        let mut hosts = vec![];
        walk_sharing(self.cx, |id, path| {
            if !self.can_change(id) {
                return;
            }
            let shows = self.masks.show(id);
            let mut set = BTreeSet::new();
            for (si, ai, anchor) in path.anchors() {
                let (r, p) = ((si, ai), anchor.p);
                if self.takes(id, r) || !shows(p) {
                    continue;
                }
                let holds: BTreeSet<EdgeRef> = edges
                    .meeting(Rect::from_points(p, p))
                    .filter(|host| self.rests((id, r), path, p, host))
                    .map(|host| (host.id, host.segment))
                    .collect();
                if !holds.is_empty() {
                    set.insert(r);
                    found.entry(id).or_default().insert(r, holds);
                }
            }
            hosts.extend(changed(id, path, &set, None));
        });
        hosts
    }

    /// Finds the anchors on changing edges, then searches the edges beside newly found anchors.
    fn resting(&self, hosts: Hosts) -> Resting {
        let mut found = Resting::new();
        if hosts.is_empty() {
            return found;
        }
        let mut seen: BTreeSet<EdgeRef> = hosts.iter().map(|(_, host)| (host.id, host.segment)).collect();
        let mut hosts = self.first_resting(&Boxes::new(hosts), &mut found);
        if hosts.is_empty() {
            return found;
        }
        // Index the anchors once for the rest of the search.
        let mut all = vec![];
        walk_sharing(self.cx, |id, path| {
            if self.can_change(id) {
                let shows = self.masks.show(id);
                all.extend(path.anchors().filter_map(|(si, ai, a)| {
                    let r = (si, ai);
                    (!self.takes(id, r) && shows(a.p)).then_some((a.p, (id, r)))
                }));
            }
        });
        let all = PointIndex::new(all);
        while !hosts.is_empty() {
            let mut more = SharedAnchors::new();
            for (around, host) in std::mem::take(&mut hosts) {
                if !seen.insert((host.id, host.segment)) {
                    continue;
                }
                for &(p, (id, r)) in all.inside(around) {
                    if drawn::path(self.cx.doc, id).is_some_and(|path| self.rests((id, r), &path, p, &host)) {
                        let anchors = found.entry(id).or_default();
                        let holds = anchors.entry(r).or_insert_with(|| {
                            more.entry(id).or_default().insert(r);
                            BTreeSet::new()
                        });
                        holds.insert((host.id, host.segment));
                    }
                }
            }
            for (id, set) in more {
                if let Some(path) = drawn::path(self.cx.doc, id) {
                    hosts.extend(changed(id, &path, &set, None));
                }
            }
        }
        found
    }
}

/// Adds `split` to `splits`, or to the one of the same edge at its place.
fn add_split(splits: &mut Vec<Split>, split: Split) {
    match splits.iter_mut().find(|s| s.segment == split.segment && s.at.distance(split.at) <= COINCIDENCE) {
        Some(same) => same.select |= split.select,
        None => splits.push(split),
    }
}

/// The objects selected whole, with what is in them.
fn selected_whole(cx: &ToolContext) -> HashSet<NodeId> {
    if cx.selection.objects.iter().all(|id| cx.selection.partial(*id).is_some()) {
        return HashSet::new();
    }
    let mut whole = in_selection_all(cx.doc, cx.selection);
    whole.retain(|id| cx.selection.partial(*id).is_none());
    whole
}

/// What a move ties together: `moving` are the anchors that move on their own, `bent` the curves that bend, and `picked`
/// the places of the anchors selected themselves. The shapes selected whole move too.
pub(super) fn beside_move(cx: &ToolContext, moving: &SharedAnchors, bent: &BTreeMap<NodeId, BTreeSet<SegmentRef>>, picked: &PointIndex<()>) -> Ties {
    let search = Search { cx, masks: Masks::new(cx), taken: moving, bent, whole: selected_whole(cx) };
    let (tips, mut hosts) = search.moved(picked);
    let splits = search.splits(tips);
    let corners = split_hosts(cx, &splits, &mut hosts);
    if corners.is_empty() {
        return Ties { resting: search.resting(hosts), splits, ..Ties::default() };
    }
    let joined = search.shared_corners(&corners);
    let mut taken = moving.clone();
    for (id, set) in &joined {
        if let Some(path) = drawn::path(cx.doc, *id) {
            hosts.extend(changed(*id, &path, set, None));
        }
    }
    super::join(&mut taken, &corners);
    super::join(&mut taken, &joined);
    let search = Search { taken: &taken, ..search };
    Ties { resting: search.resting(hosts), splits, corners, joined }
}

/// Adds the edges affected by the splits and finds the existing corners that move in place of new anchors.
fn split_hosts(cx: &ToolContext, splits: &BTreeMap<NodeId, Vec<Split>>, hosts: &mut Hosts) -> SharedAnchors {
    let mut corners = SharedAnchors::new();
    for (&id, on_path) in splits {
        let Some(path) = drawn::path(cx.doc, id) else { continue };
        let mut set = BTreeSet::new();
        for split in on_path {
            let (si, seg) = split.segment;
            let Some(sp) = path.subpaths.get(si).filter(|sp| seg < sp.segment_count()) else { continue };
            let c = sp.segment(seg);
            if let Some(last) = place_on_edge(&c, split.at).and_then(|place| place.at_end) {
                set.insert((si, if last { (seg + 1) % sp.anchors.len() } else { seg }));
            } else {
                hosts.push((around(&c), Host { id, segment: split.segment, curve: c }));
            }
        }
        hosts.extend(changed(id, &path, &set, None));
        if !set.is_empty() {
            corners.insert(id, set);
        }
    }
    corners
}

/// The anchors that lie on an edge beside one of `edited`, whose handles change. `edited` are not among them.
pub(super) fn beside_edit(cx: &ToolContext, edited: &SharedAnchors) -> Resting {
    let mut hosts = vec![];
    for (id, set) in edited.iter().filter(|(id, _)| applies(cx, **id)) {
        if let Some(path) = drawn::path(cx.doc, *id) {
            hosts.extend(changed(*id, &path, set, None));
        }
    }
    let search = Search { cx, masks: Masks::new(cx), taken: edited, bent: &BTreeMap::new(), whole: HashSet::new() };
    search.resting(hosts)
}

/// The edges that a drag of anchor `anchor` of path `id`, and of those at its place, adds an anchor to. Where the
/// press keeps the selection ([`press_keeps_selection`]), what is selected moves with the anchor and gets none.
pub(super) fn under_anchor(cx: &ToolContext, id: NodeId, anchor: AnchorRef) -> Vec<(NodeId, SegmentRef)> {
    let Some(at) = drawn::anchor(cx.doc, id, anchor.0, anchor.1).filter(|_| applies(cx, id)).map(|a| a.p) else { return vec![] };
    let mut moving = anchors_with(cx, id, anchor);
    moving.entry(id).or_default().insert(anchor);
    let tips = moving.iter().flat_map(|(id, set)| set.iter().map(|anchor| (at, Tip { id: *id, anchor: *anchor, select: false }))).collect();
    let mut whole = HashSet::new();
    if press_keeps_selection(cx, id, anchor, true) {
        whole = selected_whole(cx);
        super::join(&mut moving, &cx.selection.anchors);
    }
    let search = Search { cx, masks: Masks::new(cx), taken: &moving, bent: &BTreeMap::new(), whole };
    Ties { splits: search.splits(tips), ..Ties::default() }.split_edges().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A quarter of a circle of radius 100 round (0, 0), from (100, 0) to (0, 100).
    fn quarter() -> CubicBez {
        let k = 55.228_474_983_079_34;
        CubicBez::new((100.0, 0.0), (100.0, k), (k, 100.0), (0.0, 100.0))
    }

    /// A point of the true circle is on the curve drawn for it, one 0.2 pt off is not, and one at an end of the edge or
    /// past it is not either.
    #[test]
    fn a_point_is_on_an_edge_between_its_ends() {
        let c = quarter();
        for degrees in [10.0, 22.5, 45.0, 80.0] {
            let at = craft_geom::rotate_deg(degrees) * Point::new(100.0, 0.0);
            let place = place_on_edge(&c, at).unwrap_or_else(|| panic!("{degrees} degrees is on the circle"));
            assert!(c.eval(place.t).distance(at) < 0.03, "{degrees}: {place:?}");
            assert_eq!(place.at_end, None, "{degrees}");
            let off = craft_geom::rotate_deg(degrees) * Point::new(100.2, 0.0);
            assert_eq!(place_on_edge(&c, off), None, "0.2 pt off at {degrees}");
        }
        assert_eq!(place_on_edge(&c, c.p0), None);
        assert_eq!([1e200, f64::MAX].map(|x| place_on_edge(&c, Point::new(x, x))), [None; 2], "far away");
        let line = CubicBez::new((0.0, 0.0), (0.0, 0.0), (100.0, 0.0), (100.0, 0.0));
        assert_eq!(place_on_edge(&line, Point::new(-0.01, 0.0)), None, "past the first end");
        let place = place_on_edge(&line, Point::new(25.0, 0.0)).unwrap();
        assert!(line.eval(place.t).distance(Point::new(25.0, 0.0)) < 1e-9, "{place:?}");
        let ends = [0.01, 99.99].map(|x| place_on_edge(&line, Point::new(x, 0.0)).and_then(|place| place.at_end));
        assert_eq!(ends, [Some(false), Some(true)]);
        assert_eq!([1e200, f64::MAX].map(|x| place_on_edge(&line, Point::new(x, 0.0))), [None; 2], "far away");
    }

    /// An edge with handles along it is found by its curve, whose parameter does not run evenly.
    #[test]
    fn a_line_with_handles_along_it_has_places_too() {
        let c = CubicBez::new((0.0, 0.0), (20.0, 0.0), (90.0, 0.0), (100.0, 0.0));
        let place = place_on_edge(&c, Point::new(60.0, 0.001)).unwrap();
        assert!((c.eval(place.t).x - 60.0).abs() < 1e-6, "{place:?}");
    }

    /// Edges that leave on both sides of the line cross it. A corner that touches it and one with an edge along it do
    /// not, whichever way the path runs.
    #[test]
    fn a_corner_crosses_an_edge_when_its_edges_leave_on_both_sides() {
        let line = CubicBez::new((0.0, 0.0), (0.0, 0.0), (100.0, 0.0), (100.0, 0.0));
        let corner = |from: (f64, f64), to: (f64, f64)| {
            let points = [Point::from(from), Point::new(50.0, 0.0), Point::from(to)];
            let back = [points[2], points[1], points[0]];
            [points, back].map(|points| crosses(&SubPath::polyline(&points, false), 1, &line))
        };
        assert_eq!(corner((40.0, 40.0), (60.0, -40.0)), [true; 2]);
        assert_eq!(corner((40.0, 40.0), (60.0, 40.0)), [false; 2]);
        assert_eq!(corner((40.0, 40.0), (80.0, 0.0)), [false; 2]);
        let past = SubPath::polyline(&[Point::new(60.0, -40.0), Point::new(99.99, 0.0), Point::new(140.0, 40.0)], false);
        assert!(crosses(&past, 1, &line), "next to the end of the edge");
        let end = SubPath::polyline(&[Point::new(50.0, 0.0), Point::new(50.0, 80.0)], false);
        assert!(!crosses(&end, 0, &line), "an open end");
    }
}
