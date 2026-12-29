//! Edges that anchors of other shapes lie on: an edge listed in `splits` gets an anchor that moves with the others, and
//! an anchor listed in `onEdges` keeps its place on an edge that changes (`with` of `path.moveAnchors` and
//! `object.nudge`, `follow` of `path.setHandle`, `path.moveHandles` and `path.reshapeSegment`).

use super::{
    anchor_in, corner_sources, insert_on_segment, path_mut, read_listed, remap_corner_anchors, repeat_neighbors, transform_live_corner_anchors,
};
use crate::EngineError;
use crate::cmd::oncanvas::{holding, stored_offset};
use crate::cmd::paint::edits_as_one;
use crate::cmd::{Result, Session, bad, given, number_or, ok, switch_or};
use crate::history::{NEIGHBORS, NEIGHBORS_IN_OUTLINE};
use craft_geom::{Affine, CubicBez, EPS, ParamCurve, PathData, Point, Vec2};
use craft_pathops::addons::pathtools::COINCIDENCE;
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use vectorcraft_doc::hit::drawn_transform;
use vectorcraft_doc::{AnchorRef, Document, Node, NodeId, NodeKind, SegmentRef, Selection};
use vectorcraft_tools::shared::{nearest_on_edge, place_on_edge};

/// The most rounds, besides one for each anchor, in which anchors follow edges that end at anchors that follow others.
const ROUNDS: usize = 64;

/// The number `i` entry of the list `key` in an error message.
type Entry<'a> = (&'a str, usize);

/// An anchor to add to an edge.
#[derive(Clone, Copy)]
struct Split {
    segment: SegmentRef,
    /// Where it goes, on the canvas with `drawn`.
    at: Point,
}

/// A follower and its place on one named edge.
#[derive(Clone, Copy)]
struct OnEdge {
    anchor: AnchorRef,
    host: NodeId,
    segment: SegmentRef,
    t: f64,
}

/// An item of `with` or `follow`.
#[derive(Clone)]
pub(super) struct Item {
    raw: Value,
    splits: Vec<Split>,
    on_edges: Vec<OnEdge>,
}

/// Reads the items before any geometry changes.
pub(super) fn read_items(s: &Session, p: &Value, key: &str, cmd: &str, previewing: bool) -> Result<Vec<(NodeId, Item)>> {
    let drawn = switch_or(p, "drawn", false, cmd)?;
    let listed = read_listed(s, p, (key, cmd), previewing, |w, path, i| {
        let mut raw = w.clone();
        let on_edges = listed_on_edges(s, &mut raw, path, (key, i), cmd, (drawn, previewing))?;
        Ok(Item { raw, splits: listed_splits(w, path, (key, i), cmd)?, on_edges })
    })?;
    Ok(listed.items)
}

/// Removes unavailable paths and edges from the params and journal of a preview.
fn preview_params(s: &mut Session, p: &Value, key: &str, items: &[(NodeId, Item)]) -> Option<Value> {
    let before = p.get(key)?.as_array()?;
    if !s.previewing || before.iter().eq(items.iter().map(|(_, item)| &item.raw)) {
        return None;
    }
    let mut q = p.clone();
    let kept = Value::Array(items.iter().map(|(_, item)| item.raw.clone()).collect());
    s.note_journal(key, kept.clone());
    q[key] = kept;
    Some(q)
}

/// The `splits` of an item for `path`.
fn listed_splits(w: &Value, path: &PathData, (key, i): Entry<'_>, cmd: &str) -> Result<Vec<Split>> {
    let Some(list) = given(w, "splits") else { return Ok(vec![]) };
    let wrong = || bad(cmd, format!("{key}[{i}]: `splits` must be an array of [subpath, segment, x, y] entries"));
    let read = |entry: &Value| {
        let Some([subpath, segment, x, y]) = entry.as_array().map(Vec::as_slice) else { return Err(wrong()) };
        let index = |v: &Value| v.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(wrong);
        let number = |v: &Value| v.as_f64().filter(|v| v.is_finite()).ok_or_else(wrong);
        let segment = (index(subpath)?, index(segment)?);
        if path.subpaths.get(segment.0).is_none_or(|sp| segment.1 >= sp.segment_count()) {
            return Err(bad(cmd, format!("{key}[{i}]: no such segment")));
        }
        Ok(Split { segment, at: Point::new(number(x)?, number(y)?) })
    };
    list.as_array().ok_or_else(wrong)?.iter().map(read).collect()
}

/// The `onEdges` of an item for `path`, with stale edges left out during a preview.
fn listed_on_edges(
    s: &Session,
    w: &mut Value,
    path: &PathData,
    (key, i): Entry<'_>,
    cmd: &str,
    (drawn, previewing): (bool, bool),
) -> Result<Vec<OnEdge>> {
    let Some(list) = given(w, "onEdges") else { return Ok(vec![]) };
    let wrong = || bad(cmd, format!("{key}[{i}]: `onEdges` must be an array of [subpath, anchor, id, subpath, segment] entries"));
    let list = list.as_array().ok_or_else(wrong)?;
    let st = s.doc()?;
    let doc = &st.doc;
    let in_scope = st.editable_in_isolation();
    let id = NodeId(w.get("id").and_then(Value::as_u64).ok_or_else(wrong)?);
    let mut entries = Vec::new();
    let mut kept = Vec::new();
    for entry in list {
        let Some([si, ai, host, subpath, segment]) = entry.as_array().map(Vec::as_slice) else { return Err(wrong()) };
        let index = |v: &Value| v.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(wrong);
        let anchor = (index(si)?, index(ai)?);
        let host = NodeId(host.as_u64().ok_or_else(wrong)?);
        let segment = (index(subpath)?, index(segment)?);
        let a = path
            .subpaths
            .get(anchor.0)
            .and_then(|sp| sp.anchors.get(anchor.1))
            .ok_or_else(|| bad(cmd, format!("{key}[{i}]: no such anchor in `onEdges`")))?;
        let at = frame(doc, id, drawn) * a.p;
        let place = || {
            let c = curve_of(doc, host, segment, drawn).ok_or_else(|| bad(cmd, format!("{key}[{i}]: no such edge in `onEdges` on object {host}")))?;
            if !in_scope(host) || super::super::select::locked_guide_path(doc, host, s.menu.guides_locked) {
                return Err(bad(cmd, format!("{key}[{i}]: edge of object {host} is locked, hidden or outside the isolated object")));
            }
            place_on_edge(&c, at).ok_or_else(|| bad(cmd, format!("{key}[{i}]: anchor in `onEdges` is not on segment {} of object {host}", segment.1)))
        };
        match place() {
            Ok(place) => {
                entries.push(OnEdge { anchor, host, segment, t: place.t });
                kept.push(entry.clone());
            }
            Err(_) if previewing => {}
            Err(error) => return Err(error),
        }
    }
    if kept.len() < list.len() {
        w["onEdges"] = Value::Array(kept);
    }
    Ok(entries)
}

/// Runs `run`, a move of anchors with the params it is given, with the edges that `with` lists: they get their anchors
/// first, and those move too, and the anchors that lie on the edges that change follow them. All in one undo step.
pub(super) fn moving_edges(
    s: &mut Session,
    p: &Value,
    cmd: &'static str,
    label: &str,
    run: impl Fn(&mut Session, &Value) -> Result<Value>,
) -> Result<Value> {
    let items = read_items(s, p, "with", cmd, s.previewing)?;
    let preview = preview_params(s, p, "with", &items);
    let p = preview.as_ref().unwrap_or(p);
    let still = number_or(p, "dx", 0.0, cmd)? == 0.0 && number_or(p, "dy", 0.0, cmd)? == 0.0;
    if still || items.iter().all(|(_, item)| item.splits.is_empty() && item.on_edges.is_empty()) {
        return run(s, p);
    }
    let drawn = switch_or(p, "drawn", false, cmd)?;
    let added = items.iter().any(|(_, item)| !item.splits.is_empty());
    let unchanged = Cell::new(false);
    // Transform Again takes edges along as this move does, though the lists of the move itself name anchors for them.
    let st = s.doc()?;
    let mut again = json!({});
    repeat_neighbors(&st.doc, &st.selection, p, &mut again);
    let reply = edits_as_one(s, |s| {
        unchanged.set(false);
        let mut items = items.clone();
        if added {
            split_edges(s, &mut items, (cmd, label), drawn)?;
        }
        let mut q = p.clone();
        q["with"] = items.iter().filter(|(_, item)| !item.raw.is_null()).map(|(_, item)| item.raw.clone()).collect();
        for key in [NEIGHBORS, NEIGHBORS_IN_OUTLINE] {
            if let Some(on) = again.get(key) {
                q[key] = on.clone();
            }
        }
        let st = s.doc()?;
        let resting = Resting::of(&st.doc, &items, drawn);
        let before = st.revision;
        let reply = run(s, &q)?;
        if s.doc()?.revision == before {
            // The move changed nothing, so the edges stay as they are too.
            unchanged.set(added);
            return if added { Err(EngineError::Other("the anchors did not move".into())) } else { Ok(reply) };
        }
        resting.follow(s, label)?;
        Ok(reply)
    });
    if unchanged.get() { ok() } else { reply }
}

/// Runs `edit`, a change of handles or of curves, and then moves the anchors that `follow` lists on edges with those that
/// changed, in one undo step.
pub(super) fn keeping_places(s: &mut Session, p: &Value, cmd: &'static str, edit: impl Fn(&mut Session, &Value) -> Result<Value>) -> Result<Value> {
    let items = read_items(s, p, "follow", cmd, s.previewing)?;
    let preview = preview_params(s, p, "follow", &items);
    let p = preview.as_ref().unwrap_or(p);
    if items.iter().all(|(_, item)| item.on_edges.is_empty()) {
        return edit(s, p);
    }
    let drawn = switch_or(p, "drawn", false, cmd)?;
    edits_as_one(s, |s| {
        let resting = Resting::of(&s.doc()?.doc, &items, drawn);
        let reply = edit(s, p)?;
        resting.follow(s, "Reshape")?;
        Ok(reply)
    })
}

/// Segment `segment` of path `id`, where the canvas shows it with `drawn`.
fn curve_of(doc: &Document, id: NodeId, (si, seg): SegmentRef, drawn: bool) -> Option<CubicBez> {
    let path = doc.node(id)?.anchor_path()?;
    let sp = path.subpaths.get(si).filter(|sp| seg < sp.segment_count())?;
    Some(frame(doc, id, drawn) * sp.segment(seg))
}

/// Anchor `r` of path `id`, where the canvas shows it with `drawn`.
fn place_of(doc: &Document, id: NodeId, (si, ai): AnchorRef, drawn: bool) -> Option<Point> {
    Some(frame(doc, id, drawn) * anchor_in(doc, (id, si, ai))?.p)
}

/// What takes path `id` as it is stored to where the canvas shows it.
fn frame(doc: &Document, id: NodeId, drawn: bool) -> Affine {
    if drawn { drawn_transform(doc, id) } else { Affine::IDENTITY }
}

/// Moves anchor `r` of path `id`, its handles with it, by `by` on the canvas (with `drawn`). Live Corners stay live, and
/// `sel` follows them.
fn shift(d: &mut Document, sel: &mut Selection, (id, r): (NodeId, AnchorRef), by: Vec2, drawn: bool) -> Result<()> {
    let by = if drawn { stored_offset(d, id, by) } else { by };
    let before = corner_sources(d, id);
    if transform_live_corner_anchors(d, id, &BTreeSet::from([r]), Affine::translate(by), false).is_none() {
        let a = path_mut(d, id)?.anchor_mut(r.0, r.1).ok_or_else(|| EngineError::Other("no such anchor".into()))?;
        a.translate(by);
    }
    if let (Some(before), Some(after)) = (before, corner_sources(d, id)) {
        remap_corner_anchors(sel, id, &before, &after);
    }
    Ok(())
}

/// The anchors that the edges of one path get.
struct Plan {
    id: NodeId,
    /// The new anchors: the edge, where on its curve, how near another one is the same, and the place on the canvas, with
    /// whether they join the selection. The last ones of the path first, so that each leaves the numbers of the next ones.
    cuts: Vec<(SegmentRef, f64, f64, Point, bool)>,
    /// The anchors that are there already, with whether they join the selection.
    there: Vec<(AnchorRef, bool)>,
}

/// A split and its parameter on the piece as it was before the split.
struct Cut {
    segment: SegmentRef,
    anchor: AnchorRef,
    t: f64,
}

/// What [`Plan::apply`] did.
struct Made {
    id: NodeId,
    /// The numbers of the new anchors in the order they were added. Each one numbers those after it one higher.
    added: Vec<Cut>,
    /// The anchors on the edges now, with whether they join the selection.
    anchors: Vec<(AnchorRef, bool)>,
}

impl Plan {
    /// The anchors for `splits` of path `id`, each with whether they join the selection. An end of an edge takes the place
    /// of a new anchor next to it.
    fn of(doc: &Document, id: NodeId, splits: &[(Split, bool)], drawn: bool, cmd: &str) -> Result<Self> {
        let (mut cuts, mut there) = (vec![], vec![]);
        for &(Split { segment: (si, seg), at }, select) in splits {
            let off = || bad(cmd, format!("`splits`: ({}, {}) is not on segment {seg} of object {id}", at.x, at.y));
            let count = count_of(doc, id, si).unwrap_or(1);
            let c = curve_of(doc, id, (si, seg), drawn).ok_or_else(off)?;
            let place = place_on_edge(&c, at);
            // A point right at an end has no place between the ends.
            let end = [(c.p0, false), (c.p3, true)].into_iter().find(|(p, _)| p.distance(at) <= COINCIDENCE).map(|(_, last)| last);
            match (end.or(place.and_then(|place| place.at_end)), place) {
                (Some(last), _) => there.push(((si, if last { (seg + 1) % count } else { seg }), select)),
                (None, Some(place)) => cuts.push(((si, seg), place.t, place.reach, at, select)),
                (None, None) => return Err(off()),
            }
        }
        cuts.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)));
        Ok(Self { id, cuts, there })
    }

    fn apply(&self, d: &mut Document, sel: &mut Selection, drawn: bool) -> Result<Made> {
        let id = self.id;
        let missing = || EngineError::Other("no such segment".into());
        let mut made = Made { id, added: vec![], anchors: self.there.clone() };
        let mut last: Option<(SegmentRef, Point)> = None;
        for &(segment, _, reach, at, select) in &self.cuts {
            let c = curve_of(d, id, segment, drawn).ok_or_else(missing)?;
            let place = nearest_on_edge(&c, at);
            // The last new anchor of the edge is at its end now. A point next to it, or across the edge from it, is there
            // too.
            if last.is_some_and(|(on, other)| on == segment && (other.distance(at) <= reach || place.is_none())) {
                made.anchors.push(((segment.0, segment.1 + 1), select));
                continue;
            }
            let (_, t) = place.ok_or_else(missing)?;
            let (ai, _) = insert_on_segment(d, sel, id, segment, t)?;
            let new = (segment.0, ai);
            for (r, _) in &mut made.anchors {
                renumber(r, new);
            }
            made.added.push(Cut { segment, anchor: new, t });
            made.anchors.push((new, select));
            let off = at - place_of(d, id, new, drawn).ok_or_else(missing)?;
            if off.hypot() > EPS {
                shift(d, sel, (id, new), off, drawn)?;
            }
            last = Some((segment, at));
        }
        Ok(made)
    }
}

/// The number that `r`, an anchor or a segment, has after anchor `new` was added.
fn renumber(r: &mut (usize, usize), new: AnchorRef) {
    if r.0 == new.0 && r.1 >= new.1 {
        r.1 = r.1.saturating_add(1);
    }
}

impl Item {
    /// Numbers the anchors and segments on the path that gained an anchor.
    fn renumber(&mut self, new: AnchorRef) {
        for entry in &mut self.on_edges {
            renumber(&mut entry.anchor, new);
        }
        for key in ["anchors", "segments"] {
            for entry in self.raw.get_mut(key).and_then(Value::as_array_mut).into_iter().flatten() {
                let Some([si, n]) = entry.as_array_mut().map(Vec::as_mut_slice) else { continue };
                let number = |v: &Value| v.as_u64().and_then(|n| usize::try_from(n).ok());
                if let Some(mut r) = number(si).zip(number(n)) {
                    renumber(&mut r, new);
                    *n = json!(r.1);
                }
            }
        }
    }
}

impl OnEdge {
    /// Maps the edge and parameter through a split on its host path.
    fn after_cut(&mut self, cut: &Cut) {
        if self.segment != cut.segment {
            renumber(&mut self.segment, cut.anchor);
        } else if self.t <= cut.t && cut.t > 0.0 {
            self.t /= cut.t;
        } else {
            self.segment = cut.anchor;
            if cut.t < 1.0 {
                self.t = (self.t - cut.t) / (1.0 - cut.t);
            }
        }
    }
}

/// Adds the anchors of the `splits` in `items`, and to `items` those anchors, which then move with the others.
fn split_edges(s: &mut Session, items: &mut Vec<(NodeId, Item)>, (cmd, label): (&str, &str), drawn: bool) -> Result<()> {
    let mut splits: BTreeMap<NodeId, Vec<(Split, bool)>> = BTreeMap::new();
    let mut outlined = BTreeSet::new();
    for (id, item) in items.iter_mut().filter(|(_, item)| !item.splits.is_empty()) {
        let select = switch_or(&item.raw, "select", true, cmd)?;
        splits.entry(*id).or_default().extend(item.splits.drain(..).map(|split| (split, select)));
        if switch_or(&item.raw, "outline", false, cmd)? {
            outlined.insert(*id);
        }
        if ["anchors", "segments", "onEdges"].iter().all(|key| given(&item.raw, key).is_none()) {
            item.raw = Value::Null;
        } else if let Some(raw) = item.raw.as_object_mut() {
            raw.remove("splits");
        }
    }
    let doc = &s.doc()?.doc;
    let plans: Vec<Plan> = splits.iter().map(|(id, splits)| Plan::of(doc, *id, splits, drawn, cmd)).collect::<Result<_>>()?;
    let ids: Vec<NodeId> = splits.into_keys().collect();
    let apply = |d: &mut Document, sel: &mut Selection| plans.iter().map(|plan| plan.apply(d, sel, drawn)).collect::<Result<Vec<Made>>>();
    let edit = |s: &mut Session| s.edit_with_unselected_geometry(label, apply, |_| ids.iter().copied());
    let made = if drawn { holding(s, ids.iter().copied(), edit)? } else { edit(s)? };
    for Made { id, added, anchors } in made {
        for (on, item) in &mut *items {
            for cut in &added {
                if *on == id {
                    item.renumber(cut.anchor);
                }
                for entry in item.on_edges.iter_mut().filter(|entry| entry.host == id) {
                    entry.after_cut(cut);
                }
            }
        }
        for select in [true, false] {
            let anchors: BTreeSet<AnchorRef> = anchors.iter().filter(|(_, joins)| *joins == select).map(|(r, _)| *r).collect();
            if anchors.is_empty() {
                continue;
            }
            let mut raw = json!({"id": id.0, "anchors": anchors, "select": select});
            if outlined.contains(&id) {
                raw["outline"] = json!(true);
            }
            items.push((id, Item { raw, splits: vec![], on_edges: vec![] }));
        }
    }
    Ok(())
}

/// Where an anchor lies on an edge that can change.
struct Hold {
    id: NodeId,
    segment: SegmentRef,
    /// The number of anchors of its subpath. An edge that another number of them surrounds is not the same one.
    count: usize,
    /// The corners of a shape with Live Corners that the edge goes between, by which it is found when the corners are
    /// cut anew.
    corners: Option<(usize, usize)>,
    t: f64,
    /// The point of the edge there, before the change.
    at: Point,
    /// How far the anchor is from it.
    off: f64,
}

/// An anchor that keeps its place on an edge.
struct Rest {
    id: NodeId,
    anchor: AnchorRef,
    /// The number of anchors of its subpath.
    count: usize,
    /// Where it is before the change.
    at: Point,
    /// The edges it lies on, the nearest one first.
    holds: Vec<Hold>,
}

/// The anchors that keep their places on the edges that a change moves or bends.
struct Resting {
    drawn: bool,
    anchors: Vec<Rest>,
}

/// The number of anchors in subpath `si` of path `id`.
fn count_of(doc: &Document, id: NodeId, si: usize) -> Option<usize> {
    Some(doc.node(id)?.anchor_path()?.subpaths.get(si)?.anchors.len())
}

/// The corners that each segment of subpath `si` of path `id` goes between ([`corner_sources`]), for a shape with Live
/// Corners.
fn corners_of(doc: &Document, id: NodeId, si: usize) -> Option<Vec<(usize, usize)>> {
    if !matches!(&doc.node(id)?.kind, NodeKind::Path { live: Some(_), .. }) {
        return None;
    }
    let sources = corner_sources(doc, id)?.into_iter().nth(si)?;
    Some(sources.iter().copied().zip(sources.iter().copied().cycle().skip(1)).collect())
}

impl Resting {
    /// Records each follower once, with its places on the named edges after any splits.
    fn of(doc: &Document, items: &[(NodeId, Item)], drawn: bool) -> Self {
        let mut anchors = BTreeMap::new();
        for (id, item) in items {
            for entry in &item.on_edges {
                let OnEdge { anchor, host, segment, t } = *entry;
                let (si, seg) = segment;
                let Some(at) = place_of(doc, *id, anchor, drawn) else { continue };
                let Some(count) = count_of(doc, *id, anchor.0) else { continue };
                let Some(c) = curve_of(doc, host, segment, drawn) else { continue };
                let Some(edge_count) = count_of(doc, host, si) else { continue };
                let rest = anchors.entry((*id, anchor)).or_insert_with(|| Rest { id: *id, anchor, count, at, holds: vec![] });
                // The piece can have a smaller reach than the edge that was validated.
                let (on, t) = nearest_on_edge(&c, at).unwrap_or_else(|| (c.eval(t), t));
                let corners = corners_of(doc, host, si).and_then(|all| all.get(seg).copied()).filter(|(from, to)| from != to);
                rest.holds.push(Hold { id: host, segment, count: edge_count, corners, t, at: on, off: on.distance(at) });
            }
        }
        let mut anchors: Vec<Rest> = anchors.into_values().collect();
        for rest in &mut anchors {
            rest.holds.sort_by(|a, b| a.off.total_cmp(&b.off).then_with(|| (a.id, a.segment).cmp(&(b.id, b.segment))));
            rest.holds.dedup_by_key(|hold| (hold.id, hold.segment));
        }
        Self { drawn, anchors }
    }

    /// How far `rest` has to go from where it was to keep its place on the first of its edges that changed.
    fn due(&self, doc: &Document, rest: &Rest) -> Option<Vec2> {
        let moved = |hold: &Hold| {
            let mut segment = hold.segment;
            let same_count = count_of(doc, hold.id, segment.0) == Some(hold.count);
            if let Some((corners, sides)) = hold.corners.and_then(|corners| Some((corners, corners_of(doc, hold.id, segment.0)?))) {
                if !same_count || sides.get(segment.1) != Some(&corners) {
                    segment.1 = sides.iter().position(|between| *between == corners)?;
                }
            } else if !same_count {
                return None;
            }
            let by = curve_of(doc, hold.id, segment, self.drawn)?.eval(hold.t) - hold.at;
            (by.hypot() > EPS).then_some(by)
        };
        rest.holds.iter().find_map(moved)
    }

    /// Moves the anchors to their places on the edges as they are after the change, as one edit. One that the change moved
    /// itself stays where that put it.
    fn follow(mut self, s: &mut Session, label: &str) -> Result<()> {
        let doc = &s.doc()?.doc;
        let drawn = self.drawn;
        self.anchors.retain(|rest| {
            let stays = place_of(doc, rest.id, rest.anchor, drawn).is_some_and(|p| p.distance(rest.at) <= EPS);
            stays && count_of(doc, rest.id, rest.anchor.0) == Some(rest.count)
        });
        if self.anchors.iter().all(|rest| self.due(doc, rest).is_none()) {
            return Ok(());
        }
        let ids: BTreeSet<NodeId> = self.anchors.iter().map(|rest| rest.id).collect();
        let edit = |s: &mut Session| s.edit_with_unselected_geometry(label, |d, sel| self.settle(d, sel), |()| ids.iter().copied());
        if drawn { holding(s, ids.iter().copied(), edit) } else { edit(s) }
    }

    /// [`Self::follow`] in `d`. An anchor that goes along moves the edges that it ends, and the anchors on them go along
    /// in the next round.
    fn settle(&self, d: &mut Document, sel: &mut Selection) -> Result<()> {
        let mut done = vec![Vec2::ZERO; self.anchors.len()];
        // Each round settles at least one more anchor of a chain. A ring of edges that rest on each other comes nearer to
        // its place with each round.
        let mut step = 0.0_f64;
        for _ in 0..self.anchors.len().saturating_add(ROUNDS) {
            step = 0.0;
            for (rest, done) in self.anchors.iter().zip(&mut done) {
                let by = self.due(d, rest).unwrap_or(Vec2::ZERO);
                let more = by - *done;
                if more.hypot() > EPS {
                    shift(d, sel, (rest.id, rest.anchor), more, self.drawn)?;
                    *done = by;
                    step = step.max(more.hypot());
                }
            }
            if step <= EPS {
                break;
            }
        }
        if step > COINCIDENCE {
            return Err(EngineError::Other("the edges that rest on each other cannot keep their places".into()));
        }
        Ok(())
    }
}
