//! What the dialogs and panels of this crate use of the app's `panels::layers::rows`.

use super::model::DocLayers;
use super::{Document, Node, NodeId, NodeKind, Value, json};
use std::collections::HashSet;
use vectorcraft_tools::intertwine::{in_intertwine, refused_member};

/// Whether row `n` can take what is moved (`moving`, objects only when `objects`) inside it. A
/// layer takes them; a group or an Intertwine group takes objects; an Intertwine group, or a group
/// in one, only objects that can be intertwined.
pub(super) fn takes(n: &Node, objects: bool, moving: &[NodeId], doc: &Document) -> bool {
    match n.kind {
        NodeKind::Layer { .. } => true,
        NodeKind::Group { .. } | NodeKind::Intertwine { .. } => {
            objects && (!in_intertwine(doc, n.id) || moving.iter().filter_map(|i| doc.node(*i)).all(|m| refused_member(m).is_none()))
        }
        _ => false,
    }
}

/// Context menu Others action for `ids`: Lock Others / Unlock All Layers or Hide Others / Show All Layers.
/// When any other layer is unlocked (visible), returns `lockOthers` (`hideOthers`) preserving all layers holding
/// `ids`. When all other layers are locked (hidden) already, returns `unlockAll` (`showAll`).
pub(crate) fn multi_others_action(doc: &Document, ids: &[u64], eye: bool) -> (String, Value, bool) {
    let own_layers: std::collections::HashSet<NodeId> = ids.iter().filter_map(|&id| doc.layer_of(NodeId(id))).collect();
    let has_other_active = if eye {
        doc.layers.iter().any(|l| !own_layers.contains(&l.id) && l.visible)
    } else {
        doc.layers.iter().any(|l| !own_layers.contains(&l.id) && !l.locked)
    };
    let cmd = match (eye, has_other_active) {
        (true, true) => "layer.hideOthers",
        (true, false) => "layer.showAll",
        (false, true) => "layer.lockOthers",
        (false, false) => "layer.unlockAll",
    };
    let enabled = match (eye, has_other_active) {
        (true, true) | (false, true) => true,
        (true, false) => any_layer_state(doc, |n| !n.visible),
        (false, false) => any_layer_state(doc, |n| n.locked),
    };
    let params = if cmd.ends_with("Others") { json!({ "ids": ids }) } else { json!({}) };
    (cmd.into(), params, enabled)
}

fn any_layer_state(doc: &Document, pred: impl Fn(&Node) -> bool) -> bool {
    let mut found = false;
    doc.walk(|n| {
        if !found && n.is_layer() && pred(n) {
            found = true;
        }
    });
    found
}

/// Whether Locate Layer can highlight a row the panel lists: outside isolation mode, or with a
/// layer or sublayer isolated (`root`). An isolated group or object holds no layer row, and the
/// layer holding it is not listed.
pub(super) fn locate_layer_listed(doc: &Document, root: Option<NodeId>) -> bool {
    root.is_none_or(|r| doc.node(r).is_some_and(Node::is_layer))
}

/// Whether `n`'s target circle shows as targeted: `n` is the one target, or, with nothing
/// targeted, it is selected. A layer is never selected itself (its art is), so with nothing
/// targeted a layer shows as targeted while all of its visible, unlocked art is selected, as an
/// object added to the selection from its circle does (#8646).
pub(super) fn shows_targeted(tree: &DocLayers<'_>, n: &Node, is_sel: bool) -> bool {
    match tree.state().selection.target {
        Some(id) => id == n.id,
        None if n.is_layer() => tree.is_full(n.id),
        None => is_sel,
    }
}

/// The layers and sublayers of `doc` whose [`Node::layer_art`] with `editable` is not empty and
/// all in `sel`, found in one pass over the layers and their direct children.
pub(super) fn full_layers(doc: &Document, sel: &HashSet<NodeId>) -> HashSet<NodeId> {
    /// Adds `layer` to `out` when it is full, and returns its art's count and selected count.
    fn visit(layer: &Node, sel: &HashSet<NodeId>, out: &mut HashSet<NodeId>) -> (usize, usize) {
        let (mut art, mut selected) = (0, 0);
        for c in layer.children().into_iter().flatten() {
            let counts = !(c.is_ruler_guide() || !c.visible || c.locked || c.is_template());
            if c.is_layer() {
                let (a, s) = visit(c, sel, out);
                if counts {
                    art += a;
                    selected += s;
                }
            } else if counts {
                art += 1;
                selected += usize::from(sel.contains(&c.id));
            }
        }
        if art > 0 && selected == art {
            out.insert(layer.id);
        }
        (art, selected)
    }
    let mut out = HashSet::new();
    if !sel.is_empty() {
        for layer in doc.layers.iter().filter(|l| l.is_layer()) {
            visit(layer, sel, &mut out);
        }
    }
    out
}

#[cfg(any(test, feature = "testing"))]
thread_local! {
    /// How many nodes [`holding`] visited on this thread.
    pub static HOLDING_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The nodes of `doc` that hold an object of `sel` below them, found in one pass over the tree: the rows whose
/// selection square shows the small mark when they are not full.
pub(super) fn holding(doc: &Document, sel: &HashSet<NodeId>) -> HashSet<NodeId> {
    /// Adds `n` to `out` when an object of `sel` is below it, and returns whether `n` or one below it is in `sel`.
    fn visit(n: &Node, sel: &HashSet<NodeId>, out: &mut HashSet<NodeId>) -> bool {
        #[cfg(any(test, feature = "testing"))]
        HOLDING_VISITS.with(|v| v.set(v.get() + 1));
        let mut below = false;
        for c in n.children().into_iter().flatten() {
            below |= visit(c, sel, out);
        }
        if below {
            out.insert(n.id);
        }
        below || sel.contains(&n.id)
    }
    let mut out = HashSet::new();
    if !sel.is_empty() {
        for n in &doc.layers {
            visit(n, sel, &mut out);
        }
    }
    out
}

/// The radius of a target circle's outer ring.
pub(super) const TARGET_RADIUS: f32 = 5.0;

/// The radius of the inner ring of a targeted item's target circle (the double ring).
pub(super) const TARGET_RING: f32 = 2.8;

/// The radius of the outlined diamond marking an item's own appearance or transparency.
pub(super) const APPEARANCE_MARK: f32 = 2.5;

/// A mitered thin stroke extends a diamond's corner by width / sqrt(2). Radius 1 keeps
/// the diamond clear of the targeted ring's inner edge (#8711).
pub(super) const APPEARANCE_MARK_IN_RING: f32 = 1.0;

/// The inner target ring's radius and the own-appearance diamond's radius. Each of the four
/// combinations differs, and the diamond inside a targeted ring leaves that ring visible.
pub(super) fn target_marks(targeted: bool, styled: bool) -> (Option<f32>, Option<f32>) {
    let mark = if targeted { APPEARANCE_MARK_IN_RING } else { APPEARANCE_MARK };
    (targeted.then_some(TARGET_RING), styled.then_some(mark))
}

/// Whether an object's target circle shows its appearance mark: its appearance is not basic (a group, layer or
/// blend: it has fills, strokes or effects of its own) or its transparency (opacity, blend mode,
/// isolation, knockout or an opacity mask) is not the default.
pub(super) fn has_styled_target(n: &Node) -> bool {
    !n.appearance.is_basic()
        || (matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Blend { .. }) && !n.appearance.items.is_empty())
        || !n.has_default_transparency()
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::{DocLayers, Document, HashSet, Node, NodeId, Value};

    /// `APPEARANCE_MARK` of this module.
    pub const APPEARANCE_MARK: f32 = super::APPEARANCE_MARK;

    /// `APPEARANCE_MARK_IN_RING` of this module.
    pub const APPEARANCE_MARK_IN_RING: f32 = super::APPEARANCE_MARK_IN_RING;

    /// `TARGET_RING` of this module.
    pub const TARGET_RING: f32 = super::TARGET_RING;

    /// `full_layers` of this module.
    pub fn full_layers(doc: &Document, sel: &HashSet<NodeId>) -> HashSet<NodeId> {
        super::full_layers(doc, sel)
    }

    /// `has_styled_target` of this module.
    pub fn has_styled_target(n: &Node) -> bool {
        super::has_styled_target(n)
    }

    /// `multi_others_action` of this module.
    pub fn multi_others_action(doc: &Document, ids: &[u64], eye: bool) -> (String, Value, bool) {
        super::multi_others_action(doc, ids, eye)
    }

    /// `shows_targeted` of this module.
    pub fn shows_targeted(tree: &DocLayers<'_>, n: &Node, is_sel: bool) -> bool {
        super::shows_targeted(tree, n, is_sel)
    }

    /// `target_marks` of this module.
    pub fn target_marks(targeted: bool, styled: bool) -> (Option<f32>, Option<f32>) {
        super::target_marks(targeted, styled)
    }
}
