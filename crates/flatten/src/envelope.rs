//! Envelopes as the art they draw, and what a group keeps of the object it replaces.

use std::sync::Arc;

use vectorcraft_doc::{Document, Knockout, Node, NodeId};
use vectorcraft_engine_base::{EngineError, Result};
use vectorcraft_render::effects::builds_solid;

/// The error for an envelope whose Distort Appearance needs a stroke outline that cannot be made.
pub const ENVELOPE_STROKE_TOO_COMPLEX: &str = "Expand Envelope: the stroke is too complex to outline";

/// The error for an envelope whose content has a geometry effect that could not be applied in full.
pub const ENVELOPE_EFFECT_INCOMPLETE: &str = "Expand Envelope: a geometry effect could not be applied in full";

/// Envelope `n` as a group of its distorted content (type outlined), which `expand` makes, with its
/// id, name, transparency, opacity mask, object effects and object attributes ([`keep_own_look`]);
/// the generated pieces get ids of their own. `clipping` tells whether `n` is a clipping path or in
/// one, where outlined type clips by its flat characters. `solid` tells whether a 3D effect around
/// `n`, a copy that `d` does not hold, builds faces from it: type in the art is one object there
/// ([`settle_object_pieces_in`](vectorcraft_render::effects::settle_object_pieces_in)). An error when
/// `expand` gives one, when Distort Appearance needs the outline of a stroke too complex to outline
/// completely, or when a geometry effect that the distorted content replaces could not be applied in
/// full.
pub fn envelope_art(
    d: &mut Document,
    n: &Node,
    (clipping, solid): (bool, bool),
    expand: impl FnOnce(&Document, &Node) -> Result<Node>,
) -> Result<Node> {
    use vectorcraft_render::effects::{try_live_outlines, try_whole_effects};
    let doc = &*d;
    let mut g = try_live_outlines(|| try_whole_effects(|| expand(doc, n)))
        .map_err(|_| EngineError::Other(ENVELOPE_STROKE_TOO_COMPLEX.into()))?
        .map_err(|_| EngineError::Other(ENVELOPE_EFFECT_INCOMPLETE.into()))??;
    keep_own_look(n, &mut g);
    // Edit Contents keeps this for the envelope only.
    if g.extras().envelope_edit_margin.is_some() {
        g.extras_mut().envelope_edit_margin = None;
    }
    vectorcraft_render::effects::settle_object_pieces_in(d, &mut g, clipping, solid);
    fix_ids(d, &mut g);
    // Outlined type's emoji take their pixels into the document.
    d.adopt_pixels(&mut g);
    // Outlined type repeats its object's id on its pieces.
    vectorcraft_render::effects::fresh_ids(d, &mut g, &mut Default::default());
    Ok(g)
}

/// Give `g`, the group live object `n` expands into ([`live::expanded_group_with_children`]), the
/// object effects, object attributes (text wrap and perspective plane included) and bounding box
/// angle of `n`. Effects that `g` has already apply before those of `n`. A visible Pathfinder effect
/// of `n`, which does nothing on a live object, is left off, as it would combine the art in the
/// group. That of a blend, an envelope or a repeat with a 3D effect stays on for its faces, with the
/// group marked, so the caller settles it ([`Node::take_effects_as_group`]). A live object draws no
/// fills or strokes of its own, so the group gets none. With a visible 3D effect of `n` the group's
/// Knockout Group is Off, so its solids draw as those of `n` ([`builds_solid`]).
pub fn keep_own_look(n: &Node, g: &mut Node) {
    if builds_solid(n) {
        g.knockout = Knockout::Off;
    }
    g.extras = n.extras.clone();
    g.bbox_angle = n.bbox_angle;
    if !n.appearance.effects.is_empty() {
        let first = std::mem::take(&mut g.appearance.effects);
        g.take_effects_as_group(n);
        g.appearance.effects.splice(0..0, first);
    }
}

/// Fresh ids for any id-0 (generated) node in `n`'s subtree; keeps real ids. A Transform effect with
/// Random on takes its shares by the id, so that of a generated node gets the values it draws with
/// under id 0 first.
pub fn fix_ids(d: &mut Document, n: &mut Node) {
    if n.id == NodeId(0) {
        vectorcraft_doc::random_transform::settle_own(n);
        d.set_fresh_id(n);
    }
    n.remap_blend_child_ids(|n| {
        for c in n.children_mut().into_iter().flatten() {
            fix_ids(d, Arc::make_mut(c));
        }
    });
}
