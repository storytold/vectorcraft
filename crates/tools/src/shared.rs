//! Shared points: the anchors, direction handles and segments of several paths that lie on each other,
//! as neighboring shapes of a map share corners and edges. The Shared Points tool, a variant of Direct
//! Selection ([`crate::direct::DirectSelectionTool::shared_points`]), picks, moves, adds and deletes
//! them together.

use std::collections::{BTreeMap, BTreeSet};

use craft_geom::{Anchor, CubicBez, ParamCurve, PathData, PathSeg, Point, Rect, SubPath};
use craft_pathops::addons::pathtools::COINCIDENCE;
use serde_json::{Value, json};
use vectorcraft_doc::hit::walk_drawn;
use vectorcraft_doc::{AnchorRef, Document, Node, NodeId, NodeKind, SegmentRef, Selection};

use crate::direct::{HandleRef, Masks, PickedHandles, anchor_picked, in_selection, in_selection_all};
use crate::{Action, Mods, ToolContext, drawn};

mod edges;
mod groups;
mod marks;
pub use edges::{EdgePlace, nearest_on_edge, place_on_edge};
pub use groups::{Spot, handle_groups};
pub(crate) use marks::{EdgeHover, EdgePress, selected_edges};

use edges::Ties;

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
        self.all_within(p, tol).next()
    }

    /// The values of the points no farther than `tol` from `p`, from left to right.
    pub fn all_within(&self, p: Point, tol: f64) -> impl Iterator<Item = &T> {
        let start = self.0.partition_point(|(q, _)| q.x < p.x - tol);
        let near = self.0.iter().skip(start).take_while(move |(q, _)| q.x <= p.x + tol);
        near.filter(move |(q, _)| q.distance(p) <= tol).map(|(_, v)| v)
    }

    /// The points in `r`, its sides included, with their values, from left to right.
    pub fn inside(&self, r: Rect) -> impl Iterator<Item = &(Point, T)> {
        let start = self.0.partition_point(|(q, _)| q.x < r.x0);
        let near = self.0.iter().skip(start).take_while(move |(q, _)| q.x <= r.x1);
        near.filter(move |(q, _)| (r.y0..=r.y1).contains(&q.y))
    }
}

/// Boxes, each with a value, sorted by their left sides so that the ones that meet a box are found without reading them
/// all.
struct Boxes<T> {
    items: Vec<(Rect, T)>,
    /// How far right the boxes up to each one reach.
    reach: Vec<f64>,
}

impl<T> Boxes<T> {
    fn new(mut items: Vec<(Rect, T)>) -> Self {
        items.sort_by(|a, b| a.0.x0.total_cmp(&b.0.x0));
        let mut far = f64::NEG_INFINITY;
        let reach = items
            .iter()
            .map(|(r, _)| {
                far = far.max(r.x1);
                far
            })
            .collect();
        Self { items, reach }
    }

    /// The values of the boxes that `r` meets, those that only touch it included.
    fn meeting(&self, r: Rect) -> impl Iterator<Item = &T> {
        let end = self.items.partition_point(|(b, _)| b.x0 <= r.x1);
        let near = self.items.iter().zip(&self.reach).take(end).rev().take_while(move |(_, reach)| **reach >= r.x0);
        near.map(|(item, _)| item).filter(move |(b, _)| b.x1 >= r.x0 && b.y0 <= r.y1 && b.y1 >= r.y0).map(|(_, v)| v)
    }
}

/// What the Shared Points tool does with a press while Alt or Cmd/Ctrl is held alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PointEdit {
    /// Alt: it adds an anchor to every path that overlaps there.
    Add,
    /// Cmd on a Mac, Ctrl elsewhere: it deletes every anchor there.
    Delete,
}

impl PointEdit {
    /// Alt alone adds anchors. Cmd/Ctrl without Alt deletes anchors, even with the separate Ctrl flag.
    /// Shift or Space disables both edits.
    pub(crate) fn from_mods(mods: Mods) -> Option<Self> {
        match mods {
            Mods { alt: true, cmd: false, ctrl: false, shift: false, space: false } => Some(Self::Add),
            Mods { alt: false, cmd: true, shift: false, space: false, .. } => Some(Self::Delete),
            _ => None,
        }
    }
}

/// Whether a click of the tool with the modifiers `mods` deletes anchors, so that Cmd lends it no other tool.
pub fn deletes_points(mods: &Mods) -> bool {
    PointEdit::from_mods(*mods) == Some(PointEdit::Delete)
}

/// Anchors of several paths, each path with its anchors.
pub(crate) type SharedAnchors = BTreeMap<NodeId, BTreeSet<AnchorRef>>;

/// The anchors or segments at one place ([`set_at`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SharedSet {
    /// Each path with its anchors there.
    Anchors(BTreeMap<NodeId, BTreeSet<AnchorRef>>),
    /// Each path with its segments there.
    Segments(BTreeMap<NodeId, BTreeSet<SegmentRef>>),
}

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
    /// Both are straight and lie on each other for only a part of the length of one of them.
    pub partly: bool,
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
fn walk_sharing(cx: &ToolContext, f: impl FnMut(NodeId, &PathData)) {
    walk_sharing_in(cx.doc, cx.isolation, f);
}

/// [`walk_sharing`] in the document `doc` with the object `isolation` isolated.
fn walk_sharing_in(doc: &Document, isolation: Option<NodeId>, mut f: impl FnMut(NodeId, &PathData)) {
    #[cfg(test)]
    SEARCHES.set(SEARCHES.get() + 1);
    let editable = doc.editable();
    walk_drawn(
        doc,
        isolation,
        |n| shares(n) && editable(n.id),
        |n, drawn, _| {
            if let Some(path) = drawn.path_data() {
                f(n.id, path);
            }
        },
    );
}

/// Whether `id` is a path whose points can be shared.
pub(crate) fn applies(cx: &ToolContext, id: NodeId) -> bool {
    cx.doc.node(id).is_some_and(shares) && !is_source(cx, id)
}

/// Whether `id` is the source of an envelope that isn't being edited or of a repeat, which can draw
/// it elsewhere than where its points are.
fn is_source(cx: &ToolContext, id: NodeId) -> bool {
    is_source_in(cx.doc, id)
}

/// [`is_source`] in the document `doc`.
fn is_source_in(doc: &Document, id: NodeId) -> bool {
    let redraws = |id: &NodeId| doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Envelope { editing: false, .. } | NodeKind::Repeat(_)));
    doc.ancestry(id).is_some_and(|around| around.iter().any(redraws))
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

/// The other anchors where anchor `anchor` of path `id` is that show through their clipping masks.
pub(crate) fn anchors_with(cx: &ToolContext, id: NodeId, anchor: AnchorRef) -> SharedAnchors {
    visible_anchors_with(cx, &Masks::new(cx), id, anchor)
}

/// Whether anchor `a` has its outgoing (`out`) or incoming handle, and where the handle ends.
fn side(a: &Anchor, out: bool) -> (bool, Point) {
    if out { (a.has_out(), a.h_out) } else { (a.has_in(), a.h_in) }
}

/// What a drag of direction handles takes along ([`handles_with`]).
#[derive(Clone, Default)]
pub(crate) struct Twins {
    /// The same handles of other anchors.
    pub handles: Vec<(NodeId, HandleRef)>,
    /// The other anchors at the places of the dragged handles' anchors, and those on the edges beside them.
    pub follow: Followers,
}

/// The direction handles of other anchors that are the same as one of `handles` ([`handle_groups`]): the anchors are at
/// one place, and the handles are on the same side of an edge that both shapes have, or end at one place. The paths can
/// run either way, so the outgoing handle of one can be the incoming handle of another. A handle on its own anchor has
/// no length to find it by: only one of `picked` takes part. The other anchors at those places come with them. Anchors
/// that a clipping mask hides are left out ([`Masks`]).
pub(crate) fn handles_with(cx: &ToolContext, handles: &[(NodeId, HandleRef)], picked: &PickedHandles) -> Twins {
    // Anchor `r` of path `id`, a part `sp` of it, with the handles that have a length or are picked.
    let spot = |id: NodeId, sp: &SubPath, (si, ai): AnchorRef| {
        let s = Spot::of(sp, ai)?;
        let takes = [false, true].map(|out| side(&s.anchor, out).0 || picked.get(&id).is_some_and(|set| set.contains(&(si, ai, out))));
        Some(Spot { takes, ..s })
    };
    let dragged: BTreeSet<(NodeId, AnchorRef)> = handles.iter().filter(|(id, _)| applies(cx, *id)).map(|&(id, (si, ai, _))| (id, (si, ai))).collect();
    let mut found: Vec<((NodeId, AnchorRef), Spot)> =
        dragged.into_iter().filter_map(|(id, r)| Some(((id, r), drawn::subpath(cx.doc, id, r.0).and_then(|sp| spot(id, &sp, r))?))).collect();
    let listed: BTreeSet<(NodeId, HandleRef)> = handles.iter().copied().collect();
    let drags = |(id, (si, ai)): (NodeId, AnchorRef), side: usize| listed.contains(&(id, (si, ai, side == 1)));
    found.retain(|(at, s)| [0, 1].into_iter().any(|side| s.takes[side] && drags(*at, side)));
    if found.is_empty() {
        return Twins::default();
    }
    let own: BTreeSet<(NodeId, AnchorRef)> = found.iter().map(|(at, _)| *at).collect();
    let places = PointIndex::new(found.iter().map(|(_, s)| (s.anchor.p, ())).collect());
    let masks = Masks::new(cx);
    walk_sharing(cx, |id, path| {
        let shows = masks.show(id);
        for (si, sp) in path.subpaths.iter().enumerate() {
            for (ai, a) in sp.anchors.iter().enumerate() {
                if places.within(a.p, COINCIDENCE).is_some() && !own.contains(&(id, (si, ai))) && shows(a.p) {
                    found.extend(spot(id, sp, (si, ai)).map(|s| ((id, (si, ai)), s)));
                }
            }
        }
    });
    found.retain(|((id, _), _)| !is_source(cx, *id));
    let spots: Vec<Spot> = found.iter().map(|(_, s)| *s).collect();
    let sides: Vec<_> = found
        .iter()
        .zip(handle_groups(&spots))
        .flat_map(|(&(at, s), groups)| [0, 1].into_iter().filter(move |side| s.takes[*side]).map(move |side| (at, side, groups[side])))
        .collect();
    let moving: BTreeSet<usize> = sides.iter().filter(|(at, side, _)| drags(*at, *side)).map(|(.., group)| *group).collect();
    let mut follow = SharedAnchors::new();
    for ((id, r), _) in &found {
        follow.entry(*id).or_default().insert(*r);
    }
    let found: Vec<(NodeId, HandleRef)> = sides
        .into_iter()
        .filter(|(at, side, group)| moving.contains(group) && !drags(*at, *side))
        .map(|((id, (si, ai)), side, _)| (id, (si, ai, side == 1)))
        .collect();
    let moved: BTreeSet<(NodeId, AnchorRef)> = handles.iter().chain(&found).map(|&(id, (si, ai, _))| (id, (si, ai))).collect();
    follow.retain(|id, set| {
        set.retain(|r| !moved.contains(&(*id, *r)));
        !set.is_empty() && !is_source(cx, *id)
    });
    let mut edited = SharedAnchors::new();
    for (id, r) in moved {
        edited.entry(id).or_default().insert(r);
    }
    Twins { handles: found, follow: Followers::beside(cx, follow, edited) }
}

/// The other anchors at the ends of segment `segment` of path `id` and of the segments `with` that bend with it.
/// They follow when the bend turns the other handle of a smooth anchor there. With them, the anchors on the edges that
/// can change. Anchors that a clipping mask hides are left out ([`Masks`]).
pub(crate) fn beside_segments(cx: &ToolContext, (id, subpath, segment): (NodeId, usize, usize), with: &[SharedSegment]) -> Followers {
    if !applies(cx, id) {
        return Followers::default();
    }
    let mut bent = SharedAnchors::new();
    let mut places = vec![];
    let listed = with.iter().filter(|s| !s.partly).map(|s| (s.id, s.subpath, s.segment));
    for (id, si, seg) in std::iter::once((id, subpath, segment)).chain(listed) {
        let Some(sp) = drawn::subpath(cx.doc, id, si).filter(|sp| seg < sp.segment_count()) else { continue };
        let c = sp.segment(seg);
        places.extend([c.p0, c.p3]);
        bent.entry(id).or_default().extend([(si, seg), (si, (seg + 1) % sp.anchors.len())]);
    }
    let mut found = anchors_at(cx, places, |id, r| bent.get(&id).is_some_and(|set| set.contains(&r)));
    let masks = Masks::new(cx);
    found.retain(|id, set| {
        let shows = masks.show(*id);
        let path = drawn::path(cx.doc, *id);
        let at = |(si, ai): &AnchorRef| Some(path.as_ref()?.subpaths.get(*si)?.anchors.get(*ai)?.p);
        set.retain(|r| at(r).is_some_and(&shows));
        !set.is_empty()
    });
    Followers::beside(cx, found, bent)
}

/// The other segments that lie on segment `segment` of path `id`, running either way: those with its
/// ends and about its handles ([`lies_along`]), and when it is straight, the straight ones that lie on it for a part
/// of their length or of its length. Clipping masks have to show a stretch of both.
pub(crate) fn segments_with(cx: &ToolContext, id: NodeId, (subpath, segment): (usize, usize)) -> Vec<SharedSegment> {
    let mut found = vec![];
    if !applies(cx, id) {
        return found;
    }
    let Some(sp) = drawn::subpath(cx.doc, id, subpath).filter(|sp| segment < sp.segment_count()) else { return found };
    let c = sp.segment(segment);
    let back = backward(&c);
    let line = sp.segment_is_line(segment);
    walk_sharing(cx, |other, path| {
        for (si, sp) in path.subpaths.iter().enumerate() {
            for seg in (0..sp.segment_count()).filter(|seg| (other, si, *seg) != (id, subpath, segment)) {
                let s = sp.segment(seg);
                let reversed = lies_along(&s, &back);
                let straight = sp.segment_is_line(seg);
                let partly = !reversed && !lies_along(&s, &c);
                if !partly || line && straight && overlaps((c.p0, c.p3), (s.p0, s.p3)) {
                    found.push(SharedSegment { id: other, subpath: si, segment: seg, reversed, straight, partly });
                }
            }
        }
    });
    let masks = Masks::new(cx);
    found.retain(|s| !is_source(cx, s.id) && shows_on(cx, &masks, (id, subpath, segment), s));
    found
}

/// Whether the straight lines `a` and `b`, each from end to end, lie on each other for more than a point:
/// at both ends of the stretch they have in common, they are within the tolerance of each other.
fn overlaps(a: (Point, Point), b: (Point, Point)) -> bool {
    let (along, other) = (a.1 - a.0, b.1 - b.0);
    let length = along.hypot();
    if length <= COINCIDENCE {
        return false;
    }
    let unit = along / length;
    // Where on `a` the ends of `b` are, and the ends of the common stretch.
    let (from, to) = ((b.0 - a.0).dot(unit), (b.1 - a.0).dot(unit));
    let (start, end) = (from.min(to).max(0.0), from.max(to).min(length));
    // How far from `a` the line `b` is at `s`.
    let off = |s: f64| unit.cross(b.0 + other * ((s - from) / (to - from)) - a.0).abs();
    end - start > COINCIDENCE && off(start) <= COINCIDENCE && off(end) <= COINCIDENCE
}

/// Where on the straight segment `c`, with its handles on its ends, the point `at` on its line is, as a value of its
/// parameter. None at one of its ends or past them.
fn place_along(c: CubicBez, at: Point) -> Option<f64> {
    let along = c.p3 - c.p0;
    let length = along.hypot();
    let from_start = (at - c.p0).dot(along) / length;
    (from_start > COINCIDENCE && length - from_start > COINCIDENCE).then(|| line_parameter(from_start / length))
}

/// The parameter at which a cubic with its handles on its ends is `fraction` of the way from its start
/// to its end: the root of 3t² - 2t³ = `fraction` from 0 to 1.
fn line_parameter(fraction: f64) -> f64 {
    0.5 - ((1.0 - 2.0 * fraction.clamp(0.0, 1.0)).asin() / 3.0).sin()
}

/// Insert and select anchors on the pressed segment and on shared segments visible at their insertion points.
pub(crate) fn add_anchor(cx: &ToolContext, (id, subpath, segment, t): (NodeId, usize, usize, f64)) -> Action {
    let pressed = curve_of(cx, id, (subpath, segment));
    let masks = Masks::new(cx);
    let item = |s: &SharedSegment| {
        let (curve, pressed) = (curve_of(cx, s.id, (s.subpath, s.segment))?, pressed?);
        let clips = masks.around(s.id);
        let (split, matches) = visible_split(curve, pressed, t, s.partly, s.reversed, clips.as_deref())?;
        let mut item = json!({"id": s.id.0, "subpath": s.subpath, "segment": s.segment});
        if let Some(split) = split {
            item["t"] = json!(split);
        } else {
            item["reversed"] = json!(s.reversed);
            if matches {
                item["matchCurve"] = json!(true);
            }
        }
        Some(item)
    };
    let with: Vec<Value> = segments_with(cx, id, (subpath, segment)).iter().filter_map(item).collect();
    insert_anchors(json!({"id": id.0, "subpath": subpath, "segment": segment, "t": t}), with)
}

/// The parameter override and whether to match the pressed curve, if the insertion point is visible.
fn visible_split(
    curve: CubicBez,
    pressed: CubicBez,
    t: f64,
    partly: bool,
    reversed: bool,
    clips: Option<&vectorcraft_doc::hit::AncestorClips>,
) -> Option<(Option<f64>, bool)> {
    let at = pressed.eval(t);
    let split = if partly { Some(place_along(curve, at)?) } else { None };
    let along = if reversed { backward(&pressed) } else { pressed };
    let matches = !partly && !lies_on(&curve, &along);
    let own_t = split.unwrap_or(if reversed { 1.0 - t } else { t });
    let insertion = if matches { at } else { curve.eval(own_t) };
    clips.is_none_or(|clips| clips.contains_inclusive(insertion)).then_some((split, matches))
}

/// Segment `segment` of path `id`, as drawn.
fn curve_of(cx: &ToolContext, id: NodeId, (subpath, segment): SegmentRef) -> Option<CubicBez> {
    drawn::subpath(cx.doc, id, subpath).filter(|sp| segment < sp.segment_count()).map(|sp| sp.segment(segment))
}

/// Insert and select an anchor on each visible straight edge that passes through the pressed anchor.
pub(crate) fn add_at_anchor(cx: &ToolContext, id: NodeId, (subpath, anchor): AnchorRef) -> Option<Action> {
    let at = drawn::subpath(cx.doc, id, subpath)?.anchors.get(anchor)?.p;
    let masks = Masks::new(cx);
    let mut spots = vec![];
    walk_sharing(cx, |id, path| {
        let shows = masks.show(id);
        for (si, sp) in path.subpaths.iter().enumerate() {
            for seg in (0..sp.segment_count()).filter(|seg| sp.segment_is_line(*seg)) {
                let c = sp.segment(seg);
                let along = c.p3 - c.p0;
                let on_line = along.cross(at - c.p0).abs() <= COINCIDENCE * along.hypot();
                if let Some(t) = place_along(c, at).filter(|&t| on_line && shows(c.eval(t))) {
                    spots.push((id, si, seg, t));
                }
            }
        }
    });
    let spots = spots.into_iter().filter(|(id, ..)| !is_source(cx, *id));
    let mut items = spots.map(|(id, subpath, segment, t)| json!({"id": id.0, "subpath": subpath, "segment": segment, "t": t}));
    let first = items.next()?;
    Some(insert_anchors(first, items.collect()))
}

/// `path.insertAnchor` with the params `at` and the segments `with`, the new anchors selected.
fn insert_anchors(mut at: Value, with: Vec<Value>) -> Action {
    at["selectAnchor"] = json!(true);
    if !with.is_empty() {
        at["with"] = with.into();
    }
    Action::Exec("path.insertAnchor".into(), at)
}

/// Delete the pressed anchor and coincident anchors visible through their clipping masks.
pub(crate) fn remove_anchors(cx: &ToolContext, id: NodeId, anchor: AnchorRef) -> Action {
    let mut params = json!({"id": id.0, "subpath": anchor.0, "anchor": anchor.1});
    let masks = Masks::new(cx);
    let with = items(&visible_anchors_with(cx, &masks, id, anchor));
    if !with.is_empty() {
        params["with"] = with.into();
    }
    Action::Exec("path.removeAnchor".into(), params)
}

/// [`anchors_with`], with the clipping masks of `cx` as `masks`.
fn visible_anchors_with(cx: &ToolContext, masks: &Masks<'_, '_>, id: NodeId, anchor: AnchorRef) -> SharedAnchors {
    if !applies(cx, id) {
        return SharedAnchors::new();
    }
    let at = drawn::anchor(cx.doc, id, anchor.0, anchor.1).map(|a| a.p);
    let joined = anchors_at(cx, at.into_iter().collect(), |other, r| other == id && r == anchor);
    without_hidden(cx, masks, joined)
}

/// `anchors` without those that a clipping mask hides.
fn without_hidden(cx: &ToolContext, masks: &Masks<'_, '_>, mut anchors: SharedAnchors) -> SharedAnchors {
    anchors.retain(|&id, set| {
        let shows = masks.show(id);
        let Some(path) = drawn::path(cx.doc, id) else { return false };
        set.retain(|&(si, ai)| path.subpaths.get(si).and_then(|sp| sp.anchors.get(ai)).is_some_and(|a| shows(a.p)));
        !set.is_empty()
    });
    anchors
}

/// Whether clipping masks show a stretch of both the segment `s` and segment `segment` of path `id`, which it lies on.
fn shows_on(cx: &ToolContext, masks: &Masks<'_, '_>, (id, subpath, segment): (NodeId, usize, usize), s: &SharedSegment) -> bool {
    let Some((under, own)) = curve_of(cx, id, (subpath, segment)).zip(curve_of(cx, s.id, (s.subpath, s.segment))) else { return false };
    shown_together(masks, (id, under), (s.id, own), s.reversed, s.partly)
}

/// [`shows_on`] for the curve `own` of a path that lies on the curve `under` of another one, running the other way
/// with `reversed`, and with `partly` for only a part of the length of one of them.
fn shown_together(masks: &Masks<'_, '_>, (id, under): (NodeId, CubicBez), (other, own): (NodeId, CubicBez), reversed: bool, partly: bool) -> bool {
    let under_shown = shown_ranges(masks, id, under);
    let on_shown = |(from, to): (f64, f64)| {
        let (first, last) = if reversed { (1.0 - to, 1.0 - from) } else { (from, to) };
        under_shown.iter().any(|&(start, end)| {
            if partly { overlaps((under.eval(start), under.eval(end)), (own.eval(from), own.eval(to))) } else { first.max(start) < last.min(end) }
        })
    };
    shown_ranges(masks, other, own).into_iter().any(on_shown)
}

/// The stretches of the curve `c` of path `id` that its clipping masks show, as values of its parameter.
fn shown_ranges(masks: &Masks<'_, '_>, id: NodeId, c: CubicBez) -> Vec<(f64, f64)> {
    masks.around(id).map_or_else(|| vec![(0.0, 1.0)], |clips| clips.shown_ranges(&PathSeg::Cubic(c)))
}

/// Find the nearest visible anchor or, failing that, segment within `tol` and its shared set.
/// Fills do not block hits. Clipping masks hide anchors and segments and limit segment hits.
pub fn set_at(cx: &ToolContext, p: Point, tol: f64) -> Option<SharedSet> {
    let mut paths = vec![];
    let mut nearest: Option<(f64, NodeId, AnchorRef)> = None;
    let masks = Masks::new(cx);
    walk_sharing(cx, |id, path| {
        if is_source(cx, id) {
            return;
        }
        paths.push(id);
        let shows = masks.show(id);
        for (si, ai, a) in path.anchors() {
            let d = a.p.distance(p);
            if d <= tol && nearest.is_none_or(|(best, ..)| d < best) && shows(a.p) {
                nearest = Some((d, id, (si, ai)));
            }
        }
    });
    if let Some((_, id, anchor)) = nearest {
        let mut anchors = visible_anchors_with(cx, &masks, id, anchor);
        anchors.entry(id).or_default().insert(anchor);
        return Some(SharedSet::Anchors(anchors));
    }
    // Of two edges as near, the one in front.
    let hit = crate::draw2::nearest_segment(cx, paths.into_iter().rev(), p, tol, |_, _| true)?;
    let mut segments = BTreeMap::from([(hit.id, BTreeSet::from([(hit.subpath, hit.segment)]))]);
    for s in segments_with(cx, hit.id, (hit.subpath, hit.segment)) {
        segments.entry(s.id).or_default().insert((s.subpath, s.segment));
    }
    Some(SharedSet::Segments(segments))
}

/// Whether segment `segment` of path `id` can lie on a straight one ([`segments_with`]): its handles are
/// near its ends. Told without a search of the document.
pub(crate) fn nearly_straight(cx: &ToolContext, id: NodeId, (subpath, segment): (usize, usize)) -> bool {
    drawn::subpath(cx.doc, id, subpath).filter(|sp| segment < sp.segment_count()).is_some_and(|sp| {
        let c = sp.segment(segment);
        // Both ends are within the tolerance of those of the straight segment, whose handles are on them.
        let reach = handle_reach(&c) + COINCIDENCE;
        c.p1.distance(c.p0) <= reach && c.p2.distance(c.p3) <= reach
    })
}

/// `anchors` as the objects a command lists them in: each path's id with its anchors.
pub(crate) fn items(anchors: &SharedAnchors) -> Vec<Value> {
    anchors.iter().map(|(id, set)| json!({"id": id.0, "anchors": set})).collect()
}

/// The anchors that a move takes along.
#[derive(Clone, Default)]
pub(crate) struct Joined {
    /// All joined anchors, those in `apart` included.
    pub anchors: SharedAnchors,
    /// Those among them that move without joining the selection ([`kept_apart`]).
    pub apart: SharedAnchors,
    /// The edges that get an anchor, and the anchors that keep their places on the edges that change.
    pub ties: Ties,
    /// They were found in Outline view, which shows points that clipping masks hide in the other views.
    pub outline: bool,
}

impl Joined {
    /// They as the `with` of `path.moveAnchors`.
    pub(crate) fn items(&self) -> Vec<Value> {
        let mut items = moved_items(&self.anchors, &self.apart, self.outline);
        self.ties.add_to(&mut items, self.outline);
        items
    }

    /// Whether the move takes nothing along.
    pub(crate) fn is_empty(&self) -> bool {
        self.anchors.is_empty() && self.ties.is_empty()
    }

    /// The paths that change with the move.
    pub(crate) fn paths(&self) -> BTreeSet<NodeId> {
        self.anchors.keys().copied().chain(self.ties.paths()).collect()
    }
}

/// What follows an edit of handles or of curves.
#[derive(Clone, Default)]
pub(crate) struct Followers {
    /// The other anchors at the places of the edited ones. They follow when one of those turns its other handle or moves
    /// (`follow` of the commands that move handles).
    pub anchors: SharedAnchors,
    /// The anchors that keep their places on the edges that the edit changes.
    resting: edges::Resting,
}

impl Followers {
    /// `anchors` with what rests on the edges beside them and beside the anchors `edited`.
    fn beside(cx: &ToolContext, anchors: SharedAnchors, mut edited: SharedAnchors) -> Self {
        join(&mut edited, &anchors);
        Self { resting: edges::beside_edit(cx, &edited), anchors }
    }

    /// The paths that can change with the edit.
    pub(crate) fn paths(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.anchors.keys().chain(self.resting.keys()).copied()
    }
}

/// `anchors` as the `with` of a move, those in `apart` in items of their own that join no selection.
fn moved_items(anchors: &SharedAnchors, apart: &SharedAnchors, outline: bool) -> Vec<Value> {
    let mut found = vec![];
    for (id, set) in anchors {
        let (stay, join): (BTreeSet<AnchorRef>, BTreeSet<AnchorRef>) =
            set.iter().copied().partition(|r| apart.get(id).is_some_and(|apart| apart.contains(r)));
        if !join.is_empty() {
            found.push(json!({"id": id.0, "anchors": join}));
        }
        if !stay.is_empty() {
            let mut item = json!({"id": id.0, "anchors": stay});
            stays_apart(&mut item, outline);
            found.push(item);
        }
    }
    found
}

/// Marks `item` of a `with` as a neighbor that moves without joining the selection, found in Outline view or not:
/// Transform Again looks for neighbors in the same way.
fn stays_apart(item: &mut Value, outline: bool) {
    item["select"] = json!(false);
    if outline {
        item["outline"] = json!(true);
    }
}

/// `params` with what `follow` lists, when there is anything: the anchors whose handles follow those the command turns,
/// and the anchors that keep their places on the edges it changes.
pub(crate) fn with_followers(mut params: Value, follow: &Followers) -> Value {
    let paths: BTreeSet<NodeId> = follow.paths().collect();
    let item = |id: NodeId| {
        let mut item = json!({"id": id.0});
        if let Some(set) = follow.anchors.get(&id) {
            item["anchors"] = json!(set);
        }
        if let Some(set) = follow.resting.get(&id) {
            item["onEdges"] = edges::edge_entries(set);
        }
        item
    };
    let items: Vec<Value> = paths.into_iter().map(item).collect();
    if !items.is_empty() {
        params["follow"] = items.into();
    }
    params
}

/// `params` with those of `segments` that have the ends of the pressed one, when there are any, as the
/// `with` of a command that edits them as it does the pressed one.
pub(crate) fn with_segments(mut params: Value, segments: &[SharedSegment]) -> Value {
    let item = |s: &SharedSegment| json!({"id": s.id.0, "subpath": s.subpath, "segment": s.segment, "reversed": s.reversed});
    let with: Vec<Value> = segments.iter().filter(|s| !s.partly).map(item).collect();
    if !with.is_empty() {
        params["with"] = with.into();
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
    let has = |id: NodeId, r: &AnchorRef| anchor_picked(cx, id, *r);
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
    let changes = shared.iter().filter(|s| segment_picked(cx, s) == selected && (selected || whole(cx, id) || !whole(cx, s.id)));
    changes.map(|s| select_segment(s, if selected { "toggle" } else { "add" })).collect()
}

/// Whether segment `s` is picked in its path.
fn segment_picked(cx: &ToolContext, s: &SharedSegment) -> bool {
    cx.selection.segments.get(&s.id).is_some_and(|set| set.contains(&(s.subpath, s.segment)))
}

/// What a press on segment `segment` of path `id` does when it is picked there or in one of the segments
/// `shared` that lie on it: it is picked in the others too, and the rest of the selection stays. None when
/// it is picked in none of them, or only in others while `id` is selected whole.
pub(crate) fn hold_segment(cx: &ToolContext, id: NodeId, (si, seg): SegmentRef, shared: &[SharedSegment]) -> Option<Vec<Action>> {
    let mut out = vec![];
    if !cx.selection.segments.get(&id).is_some_and(|set| set.contains(&(si, seg))) {
        if whole(cx, id) || !shared.iter().any(|s| segment_picked(cx, s)) {
            return None;
        }
        out.push(Action::Exec("select.segments".into(), json!({"id": id.0, "segments": [[si, seg]], "mode": "add"})));
    }
    out.extend(toggle_segments(cx, id, shared, false));
    Some(out)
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

/// The straight edges of the shapes that move whole.
struct Edges(Boxes<(NodeId, (Point, Point))>);

impl Edges {
    fn new(edges: Vec<(NodeId, (Point, Point))>) -> Self {
        Self(Boxes::new(edges.into_iter().map(|(id, e)| (Rect::from_points(e.0, e.1), (id, e))).collect()))
    }

    /// Which ends of the edge `e` of path `id` move with the edges that lie on it for more than a point
    /// ([`overlaps`]), where the clipping masks show both. The masks of such an edge must show it at its place
    /// nearest to the end.
    fn taking(&self, masks: &Masks<'_, '_>, id: NodeId, e: (Point, Point)) -> [bool; 2] {
        let r = Rect::from_points(e.0, e.1).inflate(COINCIDENCE, COINCIDENCE);
        let line = |(from, to): (Point, Point)| CubicBez::new(from, from, to, to);
        let nearest = |(from, to): (Point, Point), p: Point| {
            let way = to - from;
            let t = (p - from).dot(way) / way.hypot2();
            if t <= 0.0 {
                from
            } else if t >= 1.0 {
                to
            } else {
                from + way * t
            }
        };
        let mut taken = [false; 2];
        for &(other, edge) in self.0.meeting(r) {
            if taken == [true; 2] {
                break;
            }
            if overlaps(edge, e) && shown_together(masks, (other, line(edge)), (id, line(e)), false, true) {
                let shows = masks.show(other);
                taken = [taken[0] || shows(nearest(edge, e.0)), taken[1] || shows(nearest(edge, e.1))];
            }
        }
        taken
    }
}

/// The anchors of other shapes that a move of the shapes selected whole takes along: those at the places of
/// their anchors, the ends of the straight edges that lie on theirs, also for a part of the length, and the
/// anchors at the places of those ends. What a clipping mask hides of either shape is left out ([`Masks`]).
fn neighbors(cx: &ToolContext) -> SharedAnchors {
    let (doc, selection, isolation) = (cx.doc, cx.selection, cx.isolation);
    let masks = Masks::new(cx);
    let mut found = SharedAnchors::new();
    if selection.objects.iter().all(|id| selection.partial(*id).is_some()) {
        return found;
    }
    let selected = in_selection_all(doc, selection);
    let whole = |id: NodeId| selected.contains(&id) && selection.partial(id).is_none();
    let (mut places, mut edges) = (vec![], vec![]);
    walk_sharing_in(doc, isolation, |id, path| {
        if whole(id) && !is_source_in(doc, id) {
            let shows = masks.show(id);
            places.extend(path.anchors().filter(|(_, _, a)| shows(a.p)).map(|(_, _, a)| (a.p, ())));
            edges.extend(straight_edges(path).map(|(_, ends)| (id, ends)));
        }
    });
    if places.is_empty() && edges.is_empty() {
        return found;
    }
    let (places, edges) = (PointIndex::new(places), Edges::new(edges));
    let mut ends = vec![];
    walk_sharing_in(doc, isolation, |id, path| {
        if whole(id) {
            return;
        }
        let shows = masks.show(id);
        let mut set: BTreeSet<AnchorRef> =
            path.anchors().filter(|(_, _, a)| places.within(a.p, COINCIDENCE).is_some() && shows(a.p)).map(|(si, ai, _)| (si, ai)).collect();
        let mut beside = vec![];
        for (refs, e) in straight_edges(path) {
            let ends = refs.into_iter().zip([e.0, e.1]).zip(edges.taking(&masks, id, e));
            beside.extend(ends.filter(|((r, p), taken)| *taken && shows(*p) && set.insert(*r)).map(|((_, p), _)| (p, ())));
        }
        if !set.is_empty() && !is_source_in(doc, id) {
            found.insert(id, set);
            ends.extend(beside);
        }
    });
    if !ends.is_empty() {
        let ends = PointIndex::new(ends);
        walk_sharing_in(doc, isolation, |id, path| {
            let shows = masks.show(id);
            let set: BTreeSet<AnchorRef> =
                path.anchors().filter(|(_, _, a)| ends.within(a.p, COINCIDENCE).is_some() && shows(a.p)).map(|(si, ai, _)| (si, ai)).collect();
            if !set.is_empty() && !whole(id) && !is_source_in(doc, id) {
                found.entry(id).or_default().extend(set);
            }
        });
    }
    found
}

/// The straight segments of `path`: the anchors at their ends and where those are.
fn straight_edges(path: &PathData) -> impl Iterator<Item = ([AnchorRef; 2], (Point, Point))> + '_ {
    path.subpaths.iter().enumerate().flat_map(|(si, sp)| {
        (0..sp.segment_count()).filter(|seg| sp.segment_is_line(*seg)).map(move |seg| {
            let c = sp.segment(seg);
            ([(si, seg), (si, (seg + 1) % sp.anchors.len())], (c.p0, c.p3))
        })
    })
}

/// The `with` of `path.moveAnchors` for Transform Again of a move that took neighbors along: what a move of the
/// selection takes along now.
pub fn moved_along(cx: &ToolContext) -> Vec<Value> {
    take_along(cx).joined.items()
}

/// The places of the anchors that are selected themselves. The ends of a picked segment only move with it.
fn picked_places(cx: &ToolContext) -> PointIndex<()> {
    let mut at = vec![];
    for (id, set) in &cx.selection.anchors {
        let Some(path) = drawn::path(cx.doc, *id) else { continue };
        let own = set.iter().filter(|r| anchor_picked(cx, *id, **r));
        at.extend(own.filter_map(|(si, ai)| path.subpaths.get(*si)?.anchors.get(*ai)).map(|a| (a.p, ())));
    }
    PointIndex::new(at)
}

/// Those of `anchors` that move without joining the selection: the ones at none of the places `picked` of the anchors
/// that are selected themselves.
fn kept_apart(cx: &ToolContext, anchors: &SharedAnchors, picked: &PointIndex<()>) -> SharedAnchors {
    let mut apart = anchors.clone();
    apart.retain(|id, set| {
        let path = drawn::path(cx.doc, *id);
        let at = |(si, ai): &AnchorRef| Some(path.as_ref()?.subpaths.get(*si)?.anchors.get(*ai)?.p);
        set.retain(|r| at(r).is_none_or(|p| picked.within(p, COINCIDENCE).is_none()));
        !set.is_empty()
    });
    apart
}

/// Takes the anchors `out` out of `anchors`.
fn leave_out(anchors: &mut SharedAnchors, out: &SharedAnchors) {
    anchors.retain(|id, set| {
        if let Some(out) = out.get(id) {
            set.retain(|r| !out.contains(r));
        }
        !set.is_empty()
    });
}

/// The anchors that share a place with one of `moving`, the direct-selected ones that move, and don't
/// move with them. [`neighbors`] finds those of the shapes selected whole. Anchors that a clipping mask
/// hides are left out.
fn left_behind(cx: &ToolContext, moving: &SharedAnchors) -> SharedAnchors {
    if moving.is_empty() {
        return SharedAnchors::new();
    }
    let mut at = vec![];
    for (id, set) in moving.iter().filter(|(id, _)| applies(cx, **id)) {
        let Some(path) = drawn::path(cx.doc, *id) else { continue };
        at.extend(set.iter().filter_map(|(si, ai)| path.subpaths.get(*si)?.anchors.get(*ai)).map(|a| a.p));
    }
    let selected = in_selection_all(cx.doc, cx.selection);
    let beside = anchors_at(cx, at, |id, r| selected.contains(&id) && moving.get(&id).is_none_or(|set| set.contains(&r)));
    without_hidden(cx, &Masks::new(cx), beside)
}

/// The `with` of `object.nudge` for an arrow key: the anchors that join the direct-selected ones it moves,
/// and the segments that bend with the picked ones. A picked curved segment bends and its ends stay
/// ([`held_ends`]), so no anchors join those. One that lies on a picked segment that moves whole moves with
/// it, as in a drag: its ends are among the anchors listed. An unpicked segment on a picked curved one, whose
/// path another tool picked alone, bends or moves as that one does. Only the anchors at the place of one that is
/// selected itself join the selection ([`kept_apart`]). What lies on an edge that changes is listed as [`edges`] finds it.
pub(crate) fn nudged_along(cx: &ToolContext) -> Vec<Value> {
    let mut moving = cx.selection.anchors.clone();
    for (id, segments) in &cx.selection.segments {
        if let (Some(set), Some(path)) = (moving.get_mut(id), cx.doc.node(*id).and_then(Node::path_data)) {
            let held = held_ends(path, segments);
            set.retain(|r| !held.contains(r));
        }
    }
    let mut beside_whole = neighbors(cx);
    leave_out(&mut beside_whole, &moving);
    join(&mut moving, &beside_whole);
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
    // A path left without anchors stays listed: its others stay behind, so they can still join.
    let mut picks = moving.clone();
    for (id, set) in &mut picks {
        if let Some(out) = beside_whole.get(id) {
            set.retain(|r| !out.contains(r));
        }
    }
    let mut along = left_behind(cx, &picks);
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
    join(&mut along, &beside_whole);
    join(&mut moving, &along);
    let mut bent = bends.clone();
    for own in picked.iter().filter(|own| !own.straight && !own.is_in(&moving)) {
        bent.entry(own.id).or_default().insert(own.ends[0]);
    }
    let places = picked_places(cx);
    let ties = edges::beside_move(cx, &moving, &bent, &places);
    let apart = kept_apart(cx, &along, &places);
    let mut items = moved_items(&along, &apart, cx.outline);
    for (id, segments) in &bends {
        if let Some(item) = items.iter_mut().find(|item| item["id"] == json!(id.0)) {
            item["segments"] = json!(segments);
        } else {
            items.push(json!({"id": id.0, "segments": segments}));
        }
    }
    ties.add_to(&mut items, cx.outline);
    items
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
        lies_along(&self.curve, &other.curve) || lies_along(&self.curve, &backward(&other.curve))
    }

    /// Whether clipping masks show a stretch of both it and `other`, a curve that lies on it.
    fn shows_with(&self, masks: &Masks<'_, '_>, other: &Self) -> bool {
        shown_together(masks, (self.id, self.curve), (other.id, other.curve), !lies_along(&self.curve, &other.curve), false)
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
/// Those of a path selected whole, which moves as an object, are left out, and so are those that clipping masks hide
/// where they lie on the picked one.
fn unpicked_on(cx: &ToolContext, picked: &[DrawnSegment]) -> (Vec<(usize, DrawnSegment)>, BTreeSet<usize>) {
    let (mut found, mut on_straight) = (vec![], BTreeSet::new());
    if picked.iter().all(|s| s.straight) {
        return (found, on_straight);
    }
    let masks = Masks::new(cx);
    walk_sharing(cx, |id, path| {
        let own = cx.selection.segments.get(&id);
        for (si, sp) in path.subpaths.iter().enumerate() {
            for r in (0..sp.segment_count()).map(|seg| (si, seg)).filter(|r| own.is_none_or(|own| !own.contains(r))) {
                let Some(other) = DrawnSegment::of(id, path, r) else { continue };
                let first = picked.partition_point(|s| s.middle() < other.middle() - COINCIDENCE);
                let near = picked.iter().enumerate().skip(first).take_while(|(_, s)| s.middle() <= other.middle() + COINCIDENCE);
                let mut on = near.filter(|(_, s)| !s.straight && s.is_on(&other) && s.shows_with(&masks, &other)).map(|(at, _)| at);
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
pub fn backward(c: &CubicBez) -> CubicBez {
    CubicBez::new(c.p3, c.p2, c.p1, c.p0)
}

/// Whether the ends and the handles of `a` and `b` are at the same places, both running the same way.
fn lies_on(a: &CubicBez, b: &CubicBez) -> bool {
    [(a.p0, b.p0), (a.p1, b.p1), (a.p2, b.p2), (a.p3, b.p3)].iter().all(|(p, q)| p.distance(*q) <= COINCIDENCE)
}

/// Whether `a` and `b` are one edge of two shapes, both running the same way: their ends are at the same places, and
/// their handles are there too or nearly so ([`handle_reach`]). An edit of one shape alone, or of both where they were
/// not found to share a handle, leaves such a small difference, which hardly shows.
pub fn lies_along(a: &CubicBez, b: &CubicBez) -> bool {
    let reach = handle_reach(a).min(handle_reach(b));
    [(a.p0, b.p0), (a.p3, b.p3)].iter().all(|(p, q)| p.distance(*q) <= COINCIDENCE) && a.p1.distance(b.p1) <= reach && a.p2.distance(b.p2) <= reach
}

/// How far from the handles of `c` those of the same edge of another shape can end: a fiftieth of the length of its
/// ends and handles in a row, and at most 1.5 pt.
fn handle_reach(c: &CubicBez) -> f64 {
    let length = c.p0.distance(c.p1) + c.p1.distance(c.p2) + c.p2.distance(c.p3);
    (length / 50.0).clamp(COINCIDENCE, 1.5)
}

/// The anchors that join a move of the direct-selected ones ([`take_along`]).
pub(crate) struct TakenAlong {
    /// Those `path.moveAnchors` lists in `with`.
    pub joined: Joined,
    /// The selection with all of them.
    pub selection: Selection,
    /// That with the anchors and the segments that change without moving along, so that nothing snaps to those.
    pub changing: Selection,
}

/// As a move of the selection begins: the anchors that share a place with one that moves and stay
/// behind so far, such as a third shape's corner at the end of a picked edge, or the corners of the
/// shapes around one selected whole ([`neighbors`]). Only those at the place of an anchor that is selected itself join
/// the selection ([`kept_apart`]). With them, what lies on an edge that changes ([`edges`]).
pub(crate) fn take_along(cx: &ToolContext) -> TakenAlong {
    let mut selection = cx.selection.clone();
    let mut anchors = left_behind(cx, &selection.anchors);
    let mut beside_whole = neighbors(cx);
    leave_out(&mut beside_whole, &selection.anchors);
    join(&mut anchors, &beside_whole);
    let picked = picked_places(cx);
    let apart = kept_apart(cx, &anchors, &picked);
    let mut moving = selection.anchors.clone();
    join(&mut moving, &anchors);
    let ties = edges::beside_move(cx, &moving, &BTreeMap::new(), &picked);
    for id in anchors.keys() {
        let Some(set) = moving.get(id) else { continue };
        selection.add(*id);
        selection.segments.remove(id);
        if cx.doc.node(*id).and_then(Node::path_data).is_some_and(|path| path.anchors().all(|(si, ai, _)| set.contains(&(si, ai)))) {
            selection.anchors.remove(id);
        } else {
            selection.anchors.insert(*id, set.clone());
        }
    }
    for (id, set) in &mut anchors {
        // Adding an anchor to a path lets its picked segments go, and their ends with them: they are
        // added again as anchors.
        if apart.get(id) != Some(&*set) {
            set.extend(cx.selection.partial(*id).into_iter().flatten().copied());
        }
    }
    let mut changing = selection.clone();
    for (id, set) in &ties.resting {
        changing.add(*id);
        changing.anchors.entry(*id).or_default().extend(set.keys().copied());
    }
    for (id, set) in ties.corners.iter().chain(&ties.joined) {
        changing.add(*id);
        changing.anchors.entry(*id).or_default().extend(set);
    }
    for (id, segment) in ties.split_edges() {
        changing.add(id);
        changing.anchors.entry(id).or_default();
        changing.segments.entry(id).or_default().insert(segment);
    }
    TakenAlong { joined: Joined { anchors, apart, ties, outline: cx.outline }, selection, changing }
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

    /// The anchors and edges of a clipped path count as shared only where its mask shows them.
    #[test]
    fn a_mask_hides_shared_anchors_and_edges() {
        use craft_geom::{Rect, shapes};
        use std::sync::Arc;

        for (top, shown) in [(90.0, true), (220.0, false)] {
            let mut doc = Document::new(400.0, 400.0);
            let layer = doc.default_layer();
            let mut rect = |r: Rect| Node::path(doc.alloc_id(), shapes::rectangle(r), vectorcraft_doc::Appearance::default_art());
            let front = rect(Rect::new(100.0, 100.0, 200.0, 200.0));
            let under = rect(Rect::new(200.0, 100.0, 300.0, 300.0));
            let mut mask = rect(Rect::new(190.0, top, 310.0, 310.0));
            mask.set_clipping_path(true);
            let (front_id, under_id) = (front.id, under.id);
            let clip = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(under), Arc::new(mask)], clip: true });
            doc.insert(layer, 0, clip).unwrap();
            doc.insert(layer, 1, front).unwrap();
            let (selection, paint) = (Selection::default(), crate::testutil::paint());
            let cx = crate::testutil::cx(&doc, &selection, &paint);
            let path = doc.node(front_id).and_then(Node::path_data).unwrap();
            let corner = path.anchors().find(|(.., a)| a.p == Point::new(200.0, 100.0)).map(|(si, ai, _)| (si, ai)).unwrap();
            let on_edge = |c: CubicBez| c.p0.x == 200.0 && c.p3.x == 200.0;
            let edge = (0..4).find(|seg| on_edge(path.subpaths[0].segment(*seg))).unwrap();
            let with = |ids: Vec<NodeId>| if shown { vec![under_id] == ids } else { ids.is_empty() };
            assert!(with(anchors_with(&cx, front_id, corner).into_keys().collect()), "anchors, mask from {top}");
            assert!(with(segments_with(&cx, front_id, (0, edge)).iter().map(|s| s.id).collect()), "edges, mask from {top}");
        }
    }
}
