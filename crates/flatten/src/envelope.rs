//! Envelopes as the art they draw, and what a group keeps of the object it replaces.

use std::collections::HashSet;
use std::sync::Arc;

use vectorcraft_doc::{Document, Knockout, Node, NodeId, live};
use vectorcraft_engine_base::{EngineError, Result};
use vectorcraft_render::effects::builds_solid;

use crate::expand::reads_own_paint;

/// The error for an envelope whose Distort Appearance needs a stroke outline that cannot be made.
pub const ENVELOPE_STROKE_TOO_COMPLEX: &str = "Expand Envelope: the stroke is too complex to outline";

/// The error for an envelope whose content has a geometry effect that could not be applied in full.
pub const ENVELOPE_EFFECT_INCOMPLETE: &str = "Expand Envelope: a geometry effect could not be applied in full";

/// Envelope `n` as a group of its distorted content (type outlined), which `expand` makes, with its
/// id, name, transparency, opacity mask, object effects and object attributes ([`keep_own_look`],
/// which takes `enclosing`); the generated pieces get ids of their own, and so does the art of
/// placed documents, whose resources join `d`
/// ([`with_placed_art`](crate::placed::live_art::with_placed_art)). `clipping` tells whether `n`
/// is a clipping path or in one, where outlined type clips by its flat characters. `solid` tells
/// whether a 3D effect around `n`, a copy that `d` does not hold, builds faces from it: type in the
/// art is one object there
/// ([`settle_object_pieces_in`](vectorcraft_render::effects::settle_object_pieces_in)), and the group
/// keeps the own fills and strokes that shape the faces. An error when
/// `expand` gives one, when Distort Appearance needs the outline of a stroke too complex to outline
/// completely, when a geometry effect that the distorted content replaces could not be applied in
/// full, or when the resources of a placed document can't join `d`: that one starts with `label`.
/// The raised parts of an Intertwine in it stay marked for a compound shape or a Pathfinder effect
/// around them ([`crate::intertwine::evaluated_for`]).
pub fn envelope_art(
    d: &mut Document,
    n: &Node,
    enclosing: bool,
    (clipping, solid): (bool, bool),
    label: &str,
    expand: impl FnOnce(&Document, &Node) -> Result<Node>,
) -> Result<Node> {
    use vectorcraft_render::effects::{fresh_ids_with, plain_transforms, try_live_outlines, try_whole_effects};
    // The ids of the envelope's objects, those in mask art included, and 0, of generated objects.
    let mut own = HashSet::from([NodeId(0)]);
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
        own.insert(n.id);
    });
    let placed = crate::placed::live_art::with_placed_art(d, n, &own, label)?;
    let doc = placed.as_ref().unwrap_or(&*d);
    // The composite fonts that came with the placed documents draw their type.
    let lent = placed.as_ref().map(|doc| vectorcraft_text::FontDb::global().lend_document_composite_fonts(&doc.composite_fonts));
    let mut g = crate::intertwine::evaluated_for(doc, n.id, || {
        try_live_outlines(|| try_whole_effects(|| expand(doc, n)))
            .map_err(|_| EngineError::Other(ENVELOPE_STROKE_TOO_COMPLEX.into()))?
            .map_err(|_| EngineError::Other(ENVELOPE_EFFECT_INCOMPLETE.into()))?
    })?;
    drop(lent);
    keep_own_look(d, n, &mut g, enclosing, solid);
    // Edit Contents keeps this for the envelope only.
    if g.extras().envelope_edit_margin.is_some() {
        g.extras_mut().envelope_edit_margin = None;
    }
    // The ids that the objects of placed documents and symbols have in their files and symbols.
    let mut foreign = HashSet::new();
    if let Some(placed) = &placed {
        // The objects with new ids below keep the random values that they were drawn with.
        vectorcraft_doc::random_transform::settle_where(&mut g, &|id| id == NodeId(0) || !own.contains(&id));
        // The Transform effects left on the art can be edited now.
        plain_transforms(&mut g);
        crate::placed::adopt::copy_added(d, placed, &mut g);
        vectorcraft_doc::swatches::walk_with_masks(&g, &mut |n| {
            if !own.contains(&n.id) {
                foreign.insert(n.id);
            }
        });
    }
    vectorcraft_render::effects::settle_object_pieces_in(d, &mut g, clipping, solid);
    fix_ids(d, &mut g);
    // Outlined type's emoji take their pixels into the document.
    d.adopt_pixels(&mut g);
    // Outlined type repeats its object's id on its pieces.
    let masks = (!foreign.is_empty()).then(|| foreign.clone());
    fresh_ids_with(d, &mut g, &mut foreign, masks.as_ref(), &mut |_, _| {});
    d.release_moved_connector_ends(&mut g);
    Ok(g)
}

/// Give `g`, the group live object `n` expands into ([`live::expanded_group_with_children`]), the
/// object effects, object attributes (text wrap and perspective plane included) and bounding box
/// angle of `n`. Effects that `g` has already apply before those of `n`. A visible Pathfinder effect
/// of `n`, which does nothing on a live object, is left off, as it would combine the art in the
/// group. That of a blend, an envelope or a repeat with a 3D effect stays on for its faces, with the
/// group marked, so the caller settles it ([`Node::take_effects_as_group`]). A live object draws no
/// fills or strokes of its own, so the group gets none, unless the faces that a 3D effect builds from
/// `n` follow them ([`reads_own_paint`], which takes `solid`). The group's Knockout Group is Off when the
/// parts of `n` never knock each other out but those of the group would, `enclosing` being whether
/// the objects around `n` do ([`live::group_knockout`]), and with a visible 3D effect of `n`, so its
/// solids draw as those of `n` ([`builds_solid`]).
pub fn keep_own_look(d: &Document, n: &Node, g: &mut Node, enclosing: bool, solid: bool) {
    if reads_own_paint(d, n, solid) {
        g.appearance.items = n.appearance.items.clone();
        g.appearance.contents_index = n.appearance.contents_index;
    }
    if builds_solid(n) || live::group_knockout(n, enclosing) == Knockout::Off {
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

/// Whether object `id` of `d` is in a knockout group: do the objects next to it knock each other out
/// ([`Node::members_knock_out`])?
pub fn in_knockout_group(d: &Document, id: NodeId) -> bool {
    let around = d.ancestry(id).unwrap_or_default();
    around.iter().filter(|a| **a != id).filter_map(|a| d.node(*a)).fold(d.page_knockout, |enclosing, n| n.members_knock_out(enclosing))
}

/// The Knockout Group that the groups replacing the live objects in `n` which `expands` picks need
/// ([`live::group_knockout`]), set on those objects before they are replaced. `enclosing` is
/// whether the objects around `n` knock each other out. Only what holds such an object is copied.
/// The art of opacity masks is left as it is.
pub fn settle_knockouts(n: &mut Node, enclosing: bool, expands: &dyn Fn(&Node) -> bool) {
    if expands(n) {
        n.knockout = live::group_knockout(n, enclosing);
    }
    let within = n.members_knock_out(enclosing);
    for child in n.children_mut().into_iter().flatten() {
        let mut holds = false;
        child.walk(&mut |c| holds |= expands(c));
        if holds {
            settle_knockouts(Arc::make_mut(child), within, expands);
        }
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
