//! Object › Intertwine: objects that pass over and under each other.
//!
//! An Intertwine group ([`NodeKind::Intertwine`]) keeps its members as they are, in their own
//! stacking order. A member can be drawn over other members in part of the group, at a tier: the
//! area of tier 1 is the member's [`crate::node::NodeExtras::intertwine`], and the areas of tiers 2
//! and up are its [`crate::node::NodeExtras::intertwine_tiers`], in document coordinates. In each
//! place the members are drawn by their tier there (0 outside their areas), and members of one
//! tier in their stacking order, so any order of the members can be set for each overlap area.
//! The group draws (and exports, and is hit) as its live expansion ([`expand`]): the members,
//! then, tier by tier, a copy of each member with an area of that tier clipped to it.
//!
//! The members stay editable, and Release gives them back as they were (the areas let go).
//! Behaviour: <https://helpx.adobe.com/illustrator/using/intertwine-objects.html>.

use std::borrow::Cow;
use std::cell::Cell;
use std::ops::Range;
use std::sync::Arc;

use craft_geom::hit::fill_contains;
use craft_geom::{Anchor, FillRule, PathData, Point};

use crate::random_transform::BlendRoom;
use crate::{AppearanceItem, Node, NodeId, NodeKind};

thread_local! {
    /// Are the copies of raised members marked ([`MarkRaised`])?
    static MARK_RAISED: Cell<bool> = const { Cell::new(false) };
    /// Does [`settle_raised_copies`] leave every mark ([`KeepRaised`])?
    static KEEP_RAISED: Cell<bool> = const { Cell::new(false) };
}

/// Until it is dropped, Intertwine groups on this thread expand with their copies of raised members
/// marked ([`crate::NodeExtras::raised_copy`]). A compound shape and a live Pathfinder effect take the
/// members and leave the marked copies out, as the areas that clip them are no shapes of the art. The
/// effect takes from them where each member is raised ([`raised_runs`]). Effects still measure the
/// copies, and art that is drawn after all keeps them.
pub struct MarkRaised(bool);

impl MarkRaised {
    pub fn enter() -> Self {
        Self(MARK_RAISED.replace(true))
    }

    /// Is the art evaluated on this thread made for an object that takes its members as shapes?
    pub(crate) fn on() -> bool {
        MARK_RAISED.get()
    }
}

impl Drop for MarkRaised {
    fn drop(&mut self) {
        MARK_RAISED.set(self.0);
    }
}

/// Until it is dropped, [`settle_raised_copies`] on this thread leaves the marks in art as they are.
/// Unlike [`MarkRaised`], it marks no more copies. It is held for the art of a symbol, a pattern or an
/// opacity mask, which can be drawn inside an object that takes its members as shapes.
pub struct KeepRaised(bool);

impl KeepRaised {
    pub fn enter() -> Self {
        Self(KEEP_RAISED.replace(true))
    }
}

impl Drop for KeepRaised {
    fn drop(&mut self) {
        KEEP_RAISED.set(self.0);
    }
}

/// Does something take the members of `n` as shapes: is it a compound shape, or a group or layer with
/// a Pathfinder effect, shown or hidden? The effects of a clip group itself do not count.
pub fn takes_shapes(n: &Node) -> bool {
    n.is_compound_shape()
        || (matches!(n.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { .. })
            && n.appearance.effects.iter().any(|e| e.id.starts_with("pathfinder.")))
}

/// `n` without the marked copies of raised members ([`crate::NodeExtras::raised_copy`]) at any depth.
pub fn without_raised_copies(n: &Node) -> Cow<'_, Node> {
    fn holds(n: &Node) -> bool {
        n.children().into_iter().flatten().any(|c| c.extras().raised_copy || holds(c))
    }
    fn drop_copies(n: &mut Node) {
        let Some(children) = n.children_mut() else { return };
        children.retain(|c| !c.extras().raised_copy);
        for c in children.iter_mut().filter(|c| holds(c)) {
            drop_copies(Arc::make_mut(c));
        }
    }
    if !holds(n) {
        return Cow::Borrowed(n);
    }
    let mut n = n.clone();
    drop_copies(&mut n);
    Cow::Owned(n)
}

/// Marked copies of raised objects beside each other, and the objects below them that they pass over.
pub struct RaisedRun {
    /// The places of the objects among the children, from the rearmost one raised here up to the first
    /// copy. Copies of an earlier run can be among them.
    pub members: Range<usize>,
    /// The place of each copy and that of the member it is drawn from, back to front.
    pub copies: Vec<(usize, usize)>,
}

/// The most pairs of a copy and a member that [`raised_runs`] compares, with the lengths of the runs.
const MAX_COMPARED: usize = 1 << 20;

/// The shown copies of raised members ([`crate::NodeExtras::raised_copy`]) among `children`, back to
/// front, each with the member below it that draws the same: one with the same effects too when there
/// is one. A copy that draws anything else is left out: a member can be changed apart from its copy once
/// a document holds both.
pub fn raised_runs(children: &[Arc<Node>]) -> Vec<RaisedRun> {
    let mut runs: Vec<RaisedRun> = vec![];
    let (mut at, mut next, mut compared) = (0, 0, 0);
    for chunk in children.chunk_by(|a, b| a.extras().raised_copy == b.extras().raised_copy) {
        let start = at;
        at += chunk.len();
        if !chunk.first().is_some_and(|c| c.extras().raised_copy) {
            next = start;
            continue;
        }
        let mut copies = vec![];
        for (k, copy) in chunk.iter().enumerate().filter(|(_, c)| c.visible) {
            let Some(art) = copy.children().and_then(|ch| ch.get(1)) else { continue };
            // The copies of one tier are in the order of their members, so the search goes on from the
            // last one found, and then from there to the back.
            let mut nearest = |effects: bool| {
                let mut places = (next..start).chain((0..next).rev()).take_while(|_| {
                    compared += 1;
                    compared <= MAX_COMPARED
                });
                places.find(|&i| children.get(i).is_some_and(|m| !m.extras().raised_copy && draws_alike(m, art, effects)))
            };
            if let Some(member) = nearest(true).or_else(|| nearest(false)) {
                copies.push((start + k, member));
                next = member + 1;
            }
        }
        let Some(mut first) = copies.iter().map(|&(_, member)| member).min() else { continue };
        // The copies here also pass over those of the runs before that raise some of the same members.
        for below in runs.iter().rev() {
            if first >= below.members.end {
                break;
            }
            first = first.min(below.members.start);
        }
        compared += start - first;
        if compared <= MAX_COMPARED {
            runs.push(RaisedRun { members: first..start, copies });
        }
    }
    runs
}

/// Do `a`, a member, and `b`, the art of a copy, hold the same shapes with the same paint and
/// transparency, and with the same effects if `effects` says so? Their ids and names are not compared:
/// a copy holds other ones, and the values that the member takes from its random Transform effects.
fn draws_alike(a: &Node, b: &Node, effects: bool) -> bool {
    let settled = crate::random_transform::settled(a);
    let a = settled.as_ref().unwrap_or(a);
    let (x, y) = (&a.appearance.items, &b.appearance.items);
    let alike = a.visible == b.visible && a.opacity == b.opacity && a.blend == b.blend && (!effects || a.appearance.effects == b.appearance.effects);
    if !alike || x.len() != y.len() || !x.iter().zip(y).all(|(x, y)| x == y || (!effects && paints_alike(x, y))) {
        return false;
    }
    match (&a.kind, &b.kind) {
        (NodeKind::Path { path, rule, clipping, guide, .. }, NodeKind::Path { path: p, rule: r, clipping: c, guide: g, .. }) => {
            (rule, clipping, guide) == (r, c, g) && near(path, p)
        }
        (NodeKind::Compound { rule, .. }, NodeKind::Compound { rule: r, .. }) if rule != r => false,
        // A blend whose keys take random values is copied as the group of its keys and steps.
        (NodeKind::Blend { children: keys, .. }, NodeKind::Group { children: art, clip: false }) => {
            let ends = [(keys.first(), art.first()), (keys.last(), art.last())];
            keys.len() <= art.len() && ends.into_iter().all(|(key, end)| key.zip(end).is_some_and(|(key, end)| draws_alike(key, end, effects)))
        }
        (x, y) => match (a.children(), b.children()) {
            (Some(j), Some(k)) => {
                std::mem::discriminant(x) == std::mem::discriminant(y)
                    && a.clips() == b.clips()
                    && j.len() == k.len()
                    && j.iter().zip(k).all(|(j, k)| draws_alike(j, k, effects))
            }
            (None, None) => x == y,
            _ => false,
        },
    }
}

/// Are `a` and `b` the same fill or stroke but for their effects?
fn paints_alike(a: &AppearanceItem, b: &AppearanceItem) -> bool {
    let plain = |item: &AppearanceItem| {
        let mut item = item.clone();
        item.effects_mut().clear();
        item
    };
    plain(a) == plain(b)
}

/// Are the anchors of `a` and `b` in the same places, but for rounding?
fn near(a: &PathData, b: &PathData) -> bool {
    a.subpaths.len() == b.subpaths.len()
        && a.subpaths.iter().zip(&b.subpaths).all(|(a, b)| {
            let points = |a: &Anchor| [a.p, a.h_in, a.h_out];
            a.closed == b.closed
                && a.anchors.len() == b.anchors.len()
                && a.anchors.iter().zip(&b.anchors).all(|(a, b)| points(a).iter().zip(points(b)).all(|(p, q)| p.distance(q) <= 1e-6))
        })
}

/// Make evaluated art `n` art of a document. The copies of raised members keep their marks
/// ([`crate::NodeExtras::raised_copy`]) in an object that `takes_shapes` says takes its members as
/// shapes, which adds no shapes for them each time it is evaluated, as for the copies of a live Intertwine.
/// They keep them everywhere in `n` while [`MarkRaised`] asks for marks, since `n` is then made for such
/// an object around it. Other objects only draw the copies, which lose their marks and are clip groups
/// like others in a document. Opacity masks are settled as art of their own. While [`KeepRaised`] is
/// held, all marks stay.
pub fn settle_raised_copies(n: &mut Node, takes_shapes: fn(&Node) -> bool) {
    fn marked(n: &Node) -> bool {
        n.extras().raised_copy || n.extras().mask.as_deref().is_some_and(|m| marked(&m.art)) || n.children().into_iter().flatten().any(|c| marked(c))
    }
    fn settle(n: &mut Node, takes_shapes: fn(&Node) -> bool, taken: bool) {
        if !taken && n.extras().raised_copy {
            n.extras_mut().raised_copy = false;
        }
        if n.extras().mask.as_deref().is_some_and(|m| marked(&m.art))
            && let Some(mask) = n.extras_mut().mask.as_mut()
        {
            settle(Arc::make_mut(&mut mask.art), takes_shapes, false);
        }
        let taken = taken || takes_shapes(n);
        for c in n.children_mut().into_iter().flatten().filter(|c| marked(c)) {
            settle(Arc::make_mut(c), takes_shapes, taken);
        }
    }
    if !KEEP_RAISED.get() && marked(n) {
        settle(n, takes_shapes, MarkRaised::on());
    }
}

/// The areas where `n` is drawn over other members of its Intertwine group, each with its tier
/// (1 and up); empty ones are left out.
pub fn tier_areas(n: &Node) -> impl Iterator<Item = (usize, &PathData)> {
    let e = n.extras();
    e.intertwine
        .as_deref()
        .map(|a| (1, a))
        .into_iter()
        .chain(e.intertwine_tiers.iter().enumerate().map(|(k, a)| (k + 2, a)))
        .filter(|(_, a)| !a.is_empty())
}

/// The tier `n` is drawn at at `p`: the highest tier whose area holds `p` (0: none does).
pub fn tier_at(n: &Node, p: Point) -> usize {
    tier_areas(n).filter(|(_, a)| fill_contains(&a.to_bezpath(), FillRule::NonZero, p)).map(|(t, _)| t).max().unwrap_or(0)
}

/// The members of an Intertwine group evaluated as plain art: the members (ids kept), then, for
/// each tier from 1 up, each member with an area of that tier, as a clip group of that area
/// around a copy of it (ids 0: generated art). A copy draws what its member draws: a Transform effect
/// with Random on, whose shares of its values follow from the object's id, holds the values that the
/// member takes ([`crate::random_transform`]). A blend of keys with such effects that does not fit the
/// limit on generated objects or a placement limit stays a blend in the copy, where its keys take the
/// shares of id 0.
pub fn expand(children: &[Arc<Node>]) -> Vec<Node> {
    expand_budgeted(children, None)
}

/// [`expand`], with the objects of the blends in the copies that become groups of their keys and steps
/// ([`crate::random_transform`]) taken by `charge`. A blend it refuses stays a blend. What `charge` took
/// for a blend that stays one is not given back.
pub fn expand_charging_blends(children: &[Arc<Node>], charge: &dyn Fn(usize) -> bool) -> Vec<Node> {
    expand_with(children, None, Some(BlendRoom { charge, give_back: &|_| {} }))
}

/// [`expand`] with the ids of each member and of the objects in it kept in its raised copies too, so
/// a click on raised art finds the member it is drawn from. The clip groups and their areas have
/// id 0.
pub fn expand_keeping_ids(children: &[Arc<Node>]) -> Vec<Node> {
    expand_with(children, None, None)
}

/// Reserve each original member and each tier copy before building the expanded art.
pub(crate) fn expand_budgeted(children: &[Arc<Node>], reserve: Option<&dyn Fn(usize) -> bool>) -> Vec<Node> {
    // What the evaluation running here has left once it takes the group with its raised copies.
    let room = || {
        let made = children.iter().fold(1usize, |total, child| {
            let raised = if child.visible { tier_areas(child).count() } else { 0 };
            let count = child.count();
            total.saturating_add(count).saturating_add(raised.saturating_mul(count.saturating_add(2)))
        });
        crate::live::generation_left().unwrap_or(crate::live::MAX_GENERATED).saturating_sub(made)
    };
    let left: Cell<Option<usize>> = Cell::new(None);
    // `reserve` cannot give objects back: what it took for a blend that stays a blend pays for the next.
    let paid = Cell::new(0usize);
    let charge = |count: usize| {
        let Some(rest) = left.get().unwrap_or_else(room).checked_sub(count) else { return false };
        // A placement limit that is asked for more than it has left refuses all the art.
        if count > crate::live::placement_left() {
            return false;
        }
        let prepaid = paid.get().min(count);
        if !reserve.is_none_or(|charge| charge(count - prepaid)) {
            return false;
        }
        paid.set(paid.get() - prepaid);
        left.set(Some(rest));
        true
    };
    let give_back = |count: usize| {
        left.set(left.get().map(|rest| rest.saturating_add(count)));
        paid.set(paid.get().saturating_add(count));
    };
    expand_with(children, reserve, Some(BlendRoom { charge: &charge, give_back: &give_back }))
}

/// [`expand_budgeted`], whose raised copies have id 0 with `blends`, which takes the objects of the
/// blends that become groups in them, and keep their ids without it.
fn expand_with(children: &[Arc<Node>], reserve: Option<&dyn Fn(usize) -> bool>, blends: Option<BlendRoom>) -> Vec<Node> {
    let mut over = Vec::new();
    for (i, child) in children.iter().enumerate() {
        let count = reserve.map_or(0, |_| child.count_with_masks());
        if !reserve.is_none_or(|charge| charge(count)) {
            return vec![];
        }
        if child.visible {
            for (tier, area) in tier_areas(child) {
                if !reserve.is_none_or(|charge| charge(2 + count)) {
                    return vec![];
                }
                over.push((tier, i, area));
            }
        }
    }
    let mut out: Vec<Node> = children.iter().map(|c| plain(c)).collect();
    over.sort_by_key(|(t, i, _)| (*t, *i));
    for (_, i, area) in over {
        let Some(c) = children.get(i) else { continue };
        let mut clip = Node::new(NodeId(0), NodeKind::Path { path: area.clone(), rule: FillRule::NonZero, live: None, clipping: true, guide: false });
        clip.appearance = crate::Appearance::default().into();
        let mut copy = plain(c);
        if let Some(room) = blends {
            crate::random_transform::settle_deep(&mut copy, room);
            zero_ids(&mut copy);
        }
        let mut raised = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(copy)], clip: true });
        if MARK_RAISED.get() {
            raised.extras_mut().raised_copy = true;
        }
        out.push(raised);
    }
    out
}

/// Reserve the members, raised copies and their clips before expanding, with the anchors of each
/// area that clips where the placement budget counts them.
pub(crate) fn expand_bounded(
    children: &[Arc<Node>],
    reserve: impl FnOnce(usize) -> bool,
    budget: Option<&dyn Fn(usize) -> bool>,
) -> Option<Vec<Node>> {
    let cost = children.iter().fold(0usize, |total, child| {
        let areas = area_anchors(child);
        // The expansion's members and copies do not keep the child's own areas.
        let member = crate::live::placement_size(child).saturating_sub(areas);
        let (raised, clips) = if child.visible { (tier_areas(child).count(), areas) } else { (0, 0) };
        total.saturating_add(member).saturating_add(raised.saturating_mul(member.saturating_add(2))).saturating_add(clips)
    });
    reserve(cost).then(|| expand_budgeted(children, budget))
}

/// The anchors of the Intertwine areas of `n`, where the placement budget counts anchors (0 otherwise).
pub(crate) fn area_anchors(n: &Node) -> usize {
    if !crate::live::placement_counts_anchors() {
        return 0;
    }
    tier_areas(n).fold(0, |total, (_, area)| total.saturating_add(area.anchor_count()))
}

/// `n` without its Intertwine areas (the expansion is plain art).
fn plain(n: &Node) -> Node {
    let mut n = n.clone();
    if n.extras().intertwine.is_some() || !n.extras().intertwine_tiers.is_empty() {
        let mut e = n.extras_mut();
        e.intertwine = None;
        e.intertwine_tiers = Vec::new();
    }
    n
}

fn zero_ids(n: &mut Node) {
    n.resolve_blend_matches();
    n.id = NodeId(0);
    for c in n.children_mut().into_iter().flatten() {
        zero_ids(Arc::make_mut(c));
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{Rect, shapes};

    use super::*;

    fn square(id: u64, x: f64) -> Arc<Node> {
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), crate::Appearance::default()))
    }

    #[test]
    fn members_without_areas_expand_to_themselves() {
        let kids = vec![square(1, 0.0), square(2, 5.0)];
        let out = expand(&kids);
        assert_eq!(out.len(), 2);
        assert_eq!(out.iter().map(|n| n.id).collect::<Vec<_>>(), [NodeId(1), NodeId(2)]);
    }

    #[test]
    fn review_intertwine_placement_reserves_raised_copies_and_clips() {
        let mut raised = (*square(1, 0.0)).clone();
        raised.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(5.0, 0.0, 10.0, 10.0))));
        let mut hidden = raised.clone();
        hidden.visible = false;
        let children = vec![Arc::new(raised), Arc::new(hidden), square(3, 5.0)];
        let expected = expand(&children);
        let cost = expected.iter().map(Node::count_with_masks).sum::<usize>();
        let placed = expand_bounded(&children, |required| required <= cost, None).unwrap();
        assert_eq!(placed, expected);
        assert!(expand_bounded(&children, |required| required < cost, None).is_none());
    }

    #[test]
    fn a_member_with_an_area_is_drawn_again_clipped_to_it_on_top() {
        let mut a = (*square(1, 0.0)).clone();
        a.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(5.0, 0.0, 10.0, 10.0))));
        let kids = vec![Arc::new(a), square(2, 5.0)];
        let out = expand(&kids);
        assert_eq!(out.len(), 3, "both members, then the raised copy");
        assert!(out.iter().all(|n| n.extras().intertwine.is_none()), "the expansion is plain art");
        let NodeKind::Group { children, clip: true } = &out[2].kind else { panic!("a clip group: {:?}", out[2].kind) };
        assert!(matches!(children[0].kind, NodeKind::Path { clipping: true, .. }));
        assert_eq!(children[1].path_data(), kids[0].path_data());
        assert_eq!((out[2].id, children[1].id), (NodeId(0), NodeId(0)), "generated art has no ids of its own");
    }

    /// The copy of a raised member is marked while marks are asked for, also by an outer guard when an
    /// inner one is dropped.
    #[test]
    fn raised_copies_are_marked_while_asked() {
        let mut a = (*square(1, 0.0)).clone();
        a.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(5.0, 0.0, 10.0, 10.0))));
        let kids = vec![Arc::new(a), square(2, 5.0)];
        let marks = || expand(&kids).iter().map(|n| n.extras().raised_copy).collect::<Vec<_>>();
        assert_eq!(marks(), [false, false, false]);
        {
            let _outer = MarkRaised::enter();
            {
                let _inner = MarkRaised::enter();
                assert_eq!(marks(), [false, false, true]);
            }
            assert_eq!(marks(), [false, false, true]);
        }
        assert_eq!(marks(), [false, false, false]);
    }

    /// Marked copies can be taken out of art. In art of a document they stay, marked in an object that
    /// takes shapes and without their marks elsewhere and in opacity masks.
    #[test]
    fn marked_copies_keep_their_marks_where_shapes_are_taken() {
        let mut a = (*square(1, 0.0)).clone();
        a.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(5.0, 0.0, 10.0, 10.0))));
        let marked = || {
            let _marks = MarkRaised::enter();
            Node::group(NodeId(3), expand(&[Arc::new(a.clone()), square(2, 5.0)]).into_iter().map(Arc::new).collect())
        };
        let mut n = Node::group(NodeId(4), vec![Arc::new(marked()), square(5, 20.0)]);
        n.extras_mut().mask = Some(Box::new(crate::OpacityMask::new(marked(), true)));
        let count = |n: &Node| {
            let (mut objects, mut marks) = (0, 0);
            crate::swatches::walk_with_masks(n, &mut |c| {
                objects += 1;
                marks += usize::from(c.extras().raised_copy);
            });
            (objects, marks)
        };
        // The group, its square, and in it and in the mask a group of two squares and the clip group
        // of a path and a copy.
        assert_eq!(count(&n), (14, 2));
        // The mask is not part of the art that shapes are taken from.
        assert_eq!(count(&without_raised_copies(&n)), (11, 1));
        // The clip group in an object that takes shapes keeps its mark, at any depth. The one in the
        // mask of that object loses it.
        let mut taken = n.clone();
        settle_raised_copies(&mut taken, |n| n.id == NodeId(4));
        assert_eq!(count(&taken), (14, 1));
        assert!(matches!(without_raised_copies(&taken), Cow::Owned(_)), "the mark left is in the group");
        // So does art made for such an object around it.
        let mut made = n.clone();
        {
            let _marks = MarkRaised::enter();
            settle_raised_copies(&mut made, |_| false);
        }
        assert_eq!(made, taken);
        // Art of a symbol, a pattern or a mask keeps every mark.
        {
            let _keep = KeepRaised::enter();
            settle_raised_copies(&mut n, |_| false);
        }
        assert_eq!(count(&n), (14, 2));
        settle_raised_copies(&mut n, |_| false);
        assert_eq!(count(&n), (14, 0));
        assert!(matches!(without_raised_copies(&n), Cow::Borrowed(_)));
    }

    /// The expansion that keeps ids is the plain one, with the raised copy under its member's id.
    #[test]
    fn a_raised_copy_can_keep_its_members_id() {
        let mut a = (*square(1, 0.0)).clone();
        a.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(5.0, 0.0, 10.0, 10.0))));
        let kids = vec![Arc::new(a), square(2, 5.0)];
        let mut out = expand_keeping_ids(&kids);
        assert_eq!(out.iter().map(|n| n.id).collect::<Vec<_>>(), [NodeId(1), NodeId(2), NodeId(0)]);
        assert_eq!(out[2].children().unwrap().iter().map(|n| n.id).collect::<Vec<_>>(), [NodeId(0), NodeId(1)], "the area, then the copy");
        zero_ids(&mut out[2]);
        assert_eq!(out, expand(&kids));
    }

    /// `n` with a Transform effect that moves it up to 30 pt to the right at random.
    fn moved(n: &Node) -> Arc<Node> {
        let mut n = n.clone();
        n.appearance.effects =
            vec![crate::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 30, "random": true}), visible: true }];
        Arc::new(n)
    }

    /// The move of the effect of `n`, which is fixed.
    fn fixed_move(n: &Node) -> f64 {
        let p = &n.appearance.effects[0].params;
        assert_eq!(p["random"], serde_json::json!(false));
        p["moveH"].as_f64().unwrap()
    }

    fn raise(mut n: Node) -> Arc<Node> {
        n.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 90.0))));
        Arc::new(n)
    }

    /// The copy of the first of `out`, two members with one raised copy.
    fn raised_copy(out: &[Node]) -> &Node {
        assert_eq!(out.len(), 3);
        &out[2].children().unwrap()[1]
    }

    /// A raised copy, and what it holds at any depth, takes the random moves of the objects it is
    /// copied from, by their ids. The members keep Random.
    #[test]
    fn a_raised_copy_takes_the_random_moves_of_its_member() {
        use crate::random_transform::share;

        let inner = Node::new(NodeId(5), NodeKind::Intertwine { children: vec![moved(&square(6, 0.0)), square(7, 5.0)] });
        let member = moved(&Node::group(NodeId(4), vec![moved(&square(1, 0.0)), Arc::new(inner)]));
        let out = expand(&[raise(Node::clone(&member)), square(2, 5.0)]);
        assert_eq!(out[0].appearance, member.appearance, "the member keeps Random");
        let copy = raised_copy(&out);
        let path: &Node = &copy.children().unwrap()[0];
        let nested: &Node = &copy.children().unwrap()[1].children().unwrap()[0];
        for (n, id) in [(copy, 4), (path, 1), (nested, 6)] {
            assert_eq!(n.id, NodeId(0));
            assert!((fixed_move(n) - 30.0 * share(id, 2)).abs() < 1e-9, "of object {id}");
        }
    }

    /// In a raised copy, a blend whose keys move at random is the group of its keys, with their own
    /// moves, and of its steps, with those of generated art. It stays a blend when its objects are
    /// refused, and one without Random stays a blend.
    #[test]
    fn a_raised_blend_takes_the_random_moves_of_its_keys_and_steps() {
        use crate::random_transform::share;

        let blend = |a: Arc<Node>, b: Arc<Node>| {
            let spec = crate::live::BlendSpec { spacing: crate::live::BlendSpacing::Steps(1), ..Default::default() };
            [raise(Node::new(NodeId(4), NodeKind::Blend { children: vec![a, b], spec: Box::new(spec) })), square(3, 5.0)]
        };
        let random = blend(moved(&square(1, 0.0)), moved(&square(2, 40.0)));
        let out = expand(&random);
        let copy = raised_copy(&out);
        assert!(matches!(copy.kind, NodeKind::Group { clip: false, .. }));
        let moves: Vec<f64> = copy.children().unwrap().iter().map(|n| fixed_move(n)).collect();
        let want = [share(1, 2), share(0, 2), share(2, 2)];
        assert_eq!(moves.len(), want.len());
        assert!(moves.iter().zip(want).all(|(m, share)| (m - 30.0 * share).abs() < 1e-9), "{moves:?}");
        let made = Cell::new(0);
        let count = |n: usize| {
            made.set(made.get() + n);
            true
        };
        assert_eq!((expand_charging_blends(&random, &count), made.get()), (out, 3));
        let refused = expand_charging_blends(&random, &|_| false);
        assert!(matches!(raised_copy(&refused).kind, NodeKind::Blend { .. }));
        // The group, its two members and the copy in its clip group are 10 objects, and the blend adds 3.
        for (limit, grouped) in [(12, false), (13, true)] {
            let out = crate::live::with_generation_budget(limit, || expand(&random));
            assert_eq!(matches!(raised_copy(&out).kind, NodeKind::Group { .. }), grouped, "with room for {limit} objects");
        }
        let mut hidden = Node::clone(&random[0]);
        hidden.extras_mut().intertwine = None;
        hidden.visible = false;
        let group = [raise(Node::group(NodeId(9), vec![Arc::new(hidden)])), square(3, 5.0)];
        made.set(0);
        let out = expand_charging_blends(&group, &count);
        assert!(matches!(raised_copy(&out).children().unwrap()[0].kind, NodeKind::Blend { .. }));
        assert_eq!(made.get(), 0, "a hidden blend makes nothing");
        let plain = expand(&blend(square(1, 0.0), square(2, 40.0)));
        assert!(matches!(raised_copy(&plain).kind, NodeKind::Blend { .. }));
    }

    /// A random blend that does not fit takes nothing from the room of the next one: neither from the
    /// generation limit, nor from the objects its caller reserves, nor from a placement limit.
    #[test]
    fn a_refused_random_blend_leaves_its_room_to_the_next() {
        let blend = |id: u64, steps: u32| {
            let spec = crate::live::BlendSpec { spacing: crate::live::BlendSpacing::Steps(steps), ..Default::default() };
            let keys = vec![moved(&square(id + 1, 0.0)), moved(&square(id + 2, 40.0))];
            Arc::new(Node::new(NodeId(id), NodeKind::Blend { children: keys, spec: Box::new(spec) }))
        };
        let children = [raise(Node::group(NodeId(9), vec![blend(10, 10), blend(20, 1)])), square(3, 5.0)];
        let grouped =
            |out: &[Node]| raised_copy(out).children().unwrap().iter().map(|n| matches!(n.kind, NodeKind::Group { .. })).collect::<Vec<_>>();
        // The group, its two members and the copy in its clip group are 18 objects. The first blend asks
        // for its 2 keys and then for 10 steps, and the second for 3 objects in all.
        for (limit, second) in [(20, false), (21, true)] {
            let out = crate::live::with_generation_budget(limit, || expand(&children));
            assert_eq!(grouped(&out), [false, second], "with room for {limit} objects");
        }
        let reserved = Cell::new(0);
        let reserve = |count: usize| {
            reserved.set(reserved.get() + count);
            true
        };
        let out = crate::live::with_generation_budget(21, || expand_budgeted(&children, Some(&reserve)));
        assert_eq!((grouped(&out), reserved.get()), (vec![false, true], 20), "the members, the copy and the second blend");
        // A placement limit takes the second blend alone. One without room for it keeps the art.
        for (limit, second, rest) in [(100, true, 97), (2, false, 2)] {
            let mut left = limit;
            let placed = crate::live::with_placement_work(&mut left, || (crate::live::with_generation_budget(21, || expand(&children)), 0));
            assert_eq!((grouped(&placed.unwrap().0), left), (vec![false, second], rest), "with {limit} objects to place");
        }
    }

    #[test]
    fn a_refused_tier_is_charged_before_any_art_is_copied() {
        let mut child = (*square(1, 0.0)).clone();
        child.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(5.0, 0.0, 10.0, 10.0))));
        child.extras_mut().mask = Some(Box::new(crate::OpacityMask::new((*square(2, 0.0)).clone(), true)));
        let mask = child.extras().mask.as_ref().unwrap().art.clone();
        let children = [Arc::new(child)];
        let ordinary = expand(&children);
        let exact = ordinary.iter().map(Node::count_with_masks).sum::<usize>();
        for budget in [exact, exact - 1] {
            let left = std::cell::Cell::new(budget);
            let original_refs = Arc::strong_count(&mask);
            let charge = |cost| {
                assert_eq!(Arc::strong_count(&mask), original_refs, "the mask has not been copied");
                left.get().checked_sub(cost).is_some_and(|n| {
                    left.set(n);
                    true
                })
            };
            let art = expand_budgeted(&children, Some(&charge));
            if budget == exact {
                assert_eq!(art, ordinary);
                assert_eq!(left.get(), 0);
            } else {
                assert!(art.is_empty());
            }
        }
    }

    #[test]
    fn copies_are_drawn_tier_by_tier() {
        let over = || shapes::rectangle(Rect::new(5.0, 0.0, 10.0, 10.0));
        // The lower member at tier 2, the upper one at tier 1: the lower one ends on top.
        let mut a = (*square(1, 0.0)).clone();
        a.extras_mut().intertwine_tiers = vec![over()];
        let mut b = (*square(2, 5.0)).clone();
        b.extras_mut().intertwine = Some(Box::new(over()));
        let kids = vec![Arc::new(a), Arc::new(b)];
        assert_eq!((tier_at(&kids[0], Point::new(7.0, 5.0)), tier_at(&kids[1], Point::new(7.0, 5.0))), (2, 1));
        assert_eq!(tier_at(&kids[0], Point::new(2.0, 5.0)), 0);
        let out = expand(&kids);
        assert_eq!(out.len(), 4, "both members, then the copy of tier 1, then the one of tier 2");
        assert!(out.iter().all(|n| n.extras().intertwine.is_none() && n.extras().intertwine_tiers.is_empty()), "the expansion is plain art");
        let copied = |n: &Node| match &n.kind {
            NodeKind::Group { children, clip: true } => children[1].path_data().cloned(),
            k => panic!("a clip group: {k:?}"),
        };
        assert_eq!(copied(&out[2]).as_ref(), kids[1].path_data());
        assert_eq!(copied(&out[3]).as_ref(), kids[0].path_data());
    }

    /// The marked copies are found among the members they are drawn from, also beside other objects and
    /// after a rename, a new id and a rounding error. A copy that is hidden, or whose member has other
    /// paint or points since, belongs to none of them.
    #[test]
    fn copies_are_matched_to_the_members_they_draw() {
        let raised = |n: Arc<Node>| {
            let mut n = Arc::unwrap_or_clone(n);
            n.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(5.0, 0.0, 10.0, 10.0))));
            Arc::new(n)
        };
        let art = {
            let _marks = MarkRaised::enter();
            expand(&[square(1, 0.0), raised(square(2, 5.0)), raised(square(3, 8.0))])
        };
        assert_eq!(art.len(), 5, "three members and two copies");
        let mut list: Vec<Arc<Node>> = [vec![(*square(9, 40.0)).clone()], art].concat().into_iter().map(Arc::new).collect();
        list.push(square(10, 50.0));
        let runs = |list: &[Arc<Node>]| raised_runs(list).into_iter().map(|r| (r.members, r.copies)).collect::<Vec<_>>();
        let all = [(2..4, vec![(4, 2), (5, 3)])];
        assert_eq!(runs(&list), all);
        let changed = |change: &dyn Fn(&mut Node)| {
            let mut list = list.clone();
            change(Arc::make_mut(&mut list[2]));
            runs(&list)
        };
        assert_eq!(changed(&|n| (n.id, n.name) = (NodeId(77), Some("Renamed".into()))), all);
        assert_eq!(changed(&|n| n.path_data_mut().unwrap().subpaths[0].anchors[0].p.x += 1e-9), all);
        let one = [(3..4, vec![(5, 3)])];
        assert_eq!(changed(&|n| n.path_data_mut().unwrap().subpaths[0].anchors[0].p.x += 1.0), one);
        assert_eq!(changed(&|n| n.opacity = 0.5), one);
        assert_eq!(changed(&|n| n.appearance.items.push(AppearanceItem::Fill(crate::FillLayer::new(crate::color::Paint::None)))), one);
        // An object moved between the copies is below the second one only.
        let mut between = list.clone();
        between.insert(5, square(11, 60.0));
        assert_eq!(runs(&between), [(2..4, vec![(4, 2)]), (2..6, vec![(6, 3)])]);
        Arc::make_mut(&mut list[4]).visible = false;
        assert_eq!(runs(&list), one);
    }

    /// Of two members with the same path and paint, a copy belongs to the one that has its effects too,
    /// whose random move it holds as a fixed one. The copy of a blend of keys that move at random, a
    /// group, belongs to the blend.
    #[test]
    fn a_copy_belongs_to_the_member_with_its_effects() {
        let found = |members: &[Arc<Node>]| {
            let _marks = MarkRaised::enter();
            let art: Vec<Arc<Node>> = expand(members).into_iter().map(Arc::new).collect();
            raised_runs(&art).into_iter().flat_map(|r| r.copies).collect::<Vec<_>>()
        };
        let plain = || square(1, 0.0);
        assert_eq!(found(&[plain(), raise(Node::clone(&moved(&square(2, 0.0)))), square(3, 5.0)]), [(3, 1)]);
        assert_eq!(found(&[moved(&square(1, 0.0)), raise(Node::clone(&square(2, 0.0))), square(3, 5.0)]), [(3, 1)]);
        let spec = crate::live::BlendSpec { spacing: crate::live::BlendSpacing::Steps(1), ..Default::default() };
        let keys = vec![moved(&square(1, 0.0)), moved(&square(2, 40.0))];
        let blend = Node::new(NodeId(4), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        assert_eq!(found(&[plain(), raise(blend), square(3, 5.0)]), [(3, 1)]);
    }

    #[test]
    fn a_hidden_member_is_not_drawn_over_the_others() {
        let mut a = (*square(1, 0.0)).clone();
        a.visible = false;
        a.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(5.0, 0.0, 10.0, 10.0))));
        assert_eq!(expand(&[Arc::new(a), square(2, 5.0)]).len(), 2);
    }
}
