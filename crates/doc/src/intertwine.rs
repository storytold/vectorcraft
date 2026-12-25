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
use std::sync::Arc;

use craft_geom::hit::fill_contains;
use craft_geom::{FillRule, PathData, Point};

use crate::{Node, NodeId, NodeKind};

thread_local! {
    /// Are the copies of raised members marked ([`MarkRaised`])?
    static MARK_RAISED: Cell<bool> = const { Cell::new(false) };
}

/// Until it is dropped, Intertwine groups on this thread expand with their copies of raised members
/// marked ([`crate::NodeExtras::raised_copy`]). A compound shape and a live Pathfinder effect take the
/// members in their stacking order and leave the marked copies out, as the areas that clip them are no
/// shapes of the art. Effects still measure the copies, and art that is drawn after all keeps them.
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

/// Make evaluated art `n` art of a document. The copies of raised members keep their marks
/// ([`crate::NodeExtras::raised_copy`]) in an object that `takes_shapes` says takes its members as
/// shapes, which leaves them out each time it is evaluated, as it does the copies of a live Intertwine.
/// They keep them everywhere in `n` while [`MarkRaised`] asks for marks, since `n` is then made for such
/// an object around it. Other objects only draw the copies, which lose their marks and are clip groups
/// like others in a document. Opacity masks are settled as art of their own.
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
    if marked(n) {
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
/// around a copy of it (ids 0: generated art).
pub fn expand(children: &[Arc<Node>]) -> Vec<Node> {
    expand_budgeted(children, None)
}

/// [`expand`] with the ids of each member and of the objects in it kept in its raised copies too, so
/// a click on raised art finds the member it is drawn from. The clip groups and their areas have
/// id 0.
pub fn expand_keeping_ids(children: &[Arc<Node>]) -> Vec<Node> {
    expand_with(children, None, true)
}

/// Reserve each original member and each tier copy before building the expanded art.
pub(crate) fn expand_budgeted(children: &[Arc<Node>], reserve: Option<&dyn Fn(usize) -> bool>) -> Vec<Node> {
    expand_with(children, reserve, false)
}

/// [`expand_budgeted`], whose raised copies keep their ids with `keep_ids`.
fn expand_with(children: &[Arc<Node>], reserve: Option<&dyn Fn(usize) -> bool>, keep_ids: bool) -> Vec<Node> {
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
        if !keep_ids {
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

    #[test]
    fn a_hidden_member_is_not_drawn_over_the_others() {
        let mut a = (*square(1, 0.0)).clone();
        a.visible = false;
        a.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(5.0, 0.0, 10.0, 10.0))));
        assert_eq!(expand(&[Arc::new(a), square(2, 5.0)]).len(), 2);
    }
}
