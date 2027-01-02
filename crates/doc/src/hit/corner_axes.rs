//! Corner axes ([`crate::live::CornerAxes`]) for top object envelopes saved without them that a blend
//! draws turned. Such an envelope's corners are found along the page where the blend draws it, so an edit
//! that turns the stored envelope starts the axes there.

use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{Affine, Vec2};

use super::drawn::{lineage_at, places_keys};
use crate::live::envelope_frame;
use crate::pattern::MaskScope;
use crate::{Document, Node, NodeId, NodeKind, RepeaterExtent};

/// Whether `m` turns, reflects or slants art, so that contents found along the page would not follow it.
fn turns(m: Affine) -> bool {
    envelope_frame(m) != Affine::IDENTITY
}

/// Whether `xf` only moves art.
fn only_moves(xf: Option<(Affine, RepeaterExtent)>) -> bool {
    xf.is_some_and(|(a, _)| a.with_translation(Vec2::ZERO) == Affine::IDENTITY)
}

/// Whether the edit reaches a top object envelope without corner axes in `n` or its mask art.
fn awaits_axes(n: &Node, outer: MaskScope, by_points: Option<&dyn Fn(&Node) -> bool>) -> bool {
    let by_points = by_points.filter(|maps| maps(n));
    let scope = if by_points.is_some() { outer } else { outer.at(n) };
    matches!(&n.kind, NodeKind::Envelope { kind, .. } if kind.lacks_axes())
        || n.children().into_iter().flatten().any(|c| awaits_axes(c, scope, by_points))
        || by_points.is_none() && n.extras().mask.as_ref().is_some_and(|m| scope.moves(m) && awaits_axes(&m.art, scope.mask_art(), None))
}

/// The transform from where each key of blend `n` is stored to where it is drawn, when `placement` draws
/// the blend. Empty for a blend that leaves its keys where they are stored and for other objects.
fn key_placements(n: &Node, placement: Affine) -> Vec<Affine> {
    if !places_keys(n) {
        return vec![];
    }
    let placed = if placement == Affine::IDENTITY {
        super::placed_blend(n)
    } else {
        // A nested blend places its keys from where the outer one draws them.
        let mut drawn = n.clone();
        drawn.transform(placement, false);
        super::placed_blend(&drawn)
    };
    placed.map_or_else(Vec::new, |placed| placed.transforms.iter().map(|m| *m * placement).collect())
}

/// [`Node::start_corner_axes`] of `n`, which holds an envelope without axes.
fn start(n: &mut Node, placement: Affine, xf: Option<(Affine, RepeaterExtent)>, outer: MaskScope, by_points: Option<&dyn Fn(&Node) -> bool>) {
    let by_points = by_points.filter(|maps| maps(n));
    let scope = if by_points.is_some() { outer } else { outer.at(n) };
    let whole = xf.map(|(a, _)| (a, RepeaterExtent::Whole));
    let xf = if n.extras().graph.is_some() { whole } else { xf };
    let keys = key_placements(n, placement);
    if let NodeKind::Envelope { kind, .. } = &mut n.kind
        && turns(placement)
        && xf.is_none_or(|(a, _)| turns(a) || turns(placement * a * placement.inverse()))
    {
        kind.start_axes(placement);
    }
    // A Repeat transforms its own source art, with nested Repeaters scaling whole. A boundary-only
    // resize only moves the art it copies, and transforms the boundary after it.
    let (visit_children, only_moved, child_xf) = match &n.kind {
        NodeKind::Repeat(spec) => {
            let boundary_alone = xf.is_some_and(|(a, extent)| spec.resizes_boundary_alone(a, extent));
            (turns(placement), if boundary_alone { spec.repeated().len() } else { 0 }, whole)
        }
        _ => (true, 0, xf),
    };
    if visit_children {
        for (i, c) in n.children_mut().into_iter().flatten().enumerate().skip(only_moved) {
            if awaits_axes(c, scope, by_points) {
                start(Arc::make_mut(c), keys.get(i).copied().unwrap_or(placement), child_xf, scope, by_points);
            }
        }
    }
    if by_points.is_none()
        && let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut())
        && scope.moves(m)
        && awaits_axes(&m.art, scope.mask_art(), None)
    {
        start(Arc::make_mut(&mut m.art), placement, xf, scope.mask_art(), None);
    }
}

impl Node {
    /// Give the top object envelopes in this node that have no corner axes, and that a blend draws turned,
    /// axes along the page as they are drawn. Call it before an edit with the stored affine transform
    /// and its Repeater resize policy in `xf`, or `None` for a distortion with no single transform.
    /// `placement` takes the node from where it is stored to where it is drawn. The envelopes look the
    /// same until the edit. Ones that the edit only moves or stretches along the page both as stored and
    /// as drawn stay without axes. [`Node::transform`] with [`crate::node::Scaling::for_edit`] starts the axes of
    /// envelopes drawn as stored.
    /// A boundary-only Repeater resize leaves the axes of the art it repeats alone, and visits the
    /// boundary with its opacity mask. Repeaters inside a Repeat's source art or a graph scale whole.
    /// Opacity masks that move with the object are visited even when the edit skips the source art.
    pub fn start_corner_axes(&mut self, placement: Affine, xf: Option<(Affine, RepeaterExtent)>) {
        self.start_corner_axes_in(placement, xf, None);
    }

    /// Start axes as in [`Self::start_corner_axes`]. A warp with `by_points` visits the children of
    /// each object the predicate matches and skips its mask. It transforms other objects whole,
    /// including their masks that move with them.
    pub fn start_corner_axes_in(&mut self, placement: Affine, xf: Option<(Affine, RepeaterExtent)>, by_points: Option<&dyn Fn(&Node) -> bool>) {
        let scope = MaskScope::default();
        if !only_moves(xf) && awaits_axes(self, scope, by_points) {
            start(self, placement, xf, scope, by_points);
        }
    }
}

impl Document {
    /// The transform from where object `id` is stored to where blends draw it, when it holds a top object
    /// envelope without corner axes and blends draw it turned, mirrored or slanted. The identity for any
    /// other object, also one that a blend only moves ([`crate::hit::drawn_transform`] gives its transform).
    pub fn corner_placement(&self, id: NodeId) -> Affine {
        self.corner_placements([id]).remove(&id).unwrap_or(Affine::IDENTITY)
    }

    /// [`Self::corner_placement`] of each of the objects `ids` that a blend draws turned. Looks all of `ids`
    /// up in at most one walk of the tree. An edit of several keys takes them before it changes the first,
    /// which can turn the others.
    pub fn corner_placements(&self, ids: impl IntoIterator<Item = NodeId>) -> HashMap<NodeId, Affine> {
        let placed = |(id, path): (NodeId, Vec<usize>)| {
            let nodes = lineage_at(self, &path)?;
            awaits_axes(nodes.last()?, MaskScope::default(), None).then(|| (id, super::lineage_transform(&nodes)))
        };
        self.index_paths(ids).into_iter().filter_map(placed).filter(|(_, m)| turns(*m)).collect()
    }

    /// [`Node::start_corner_axes`] for the objects `ids` with the edit's stored transform and Repeater
    /// resize policy in `xf`. Skips objects that no blend draws turned. Their own turned keys
    /// are handled by [`Node::start_corner_axes`] or [`Node::transform`].
    pub fn start_corner_axes(&mut self, ids: impl IntoIterator<Item = NodeId>, xf: Option<(Affine, RepeaterExtent)>) {
        if only_moves(xf) {
            return;
        }
        for (id, placement) in self.corner_placements(ids) {
            if let Some(n) = self.node_mut(id) {
                n.start_corner_axes(placement, xf);
            }
        }
    }
}
