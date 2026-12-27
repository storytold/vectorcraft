//! What art that takes the place of an Intertwine keeps of its marks.

use vectorcraft_doc::intertwine::{KeepRaised, MarkRaised};
use vectorcraft_doc::{Document, Node, NodeId};

use crate::Result;

/// The layer an opacity mask, a pattern or a symbol is edited in, which stays isolated while that
/// mode is on.
pub fn editing_layer(d: &Document) -> Option<NodeId> {
    d.mask_edit.map(|m| m.layer).or_else(|| d.pattern_edit.as_ref().map(|e| e.layer)).or_else(|| d.symbol_edit.as_ref().map(|e| e.layer))
}

/// Hold what this gives while art is made to replace object `id` of `d` or something in it. In a
/// compound shape or a group or layer with a Pathfinder effect around `id`, at any depth, the parts
/// where an Intertwine draws one member over another are marked
/// ([`vectorcraft_doc::NodeExtras::raised_copy`]), and
/// [`settle_raised_copies`](vectorcraft_render::effects::settle_raised_copies) leaves them marked. The
/// operation then takes the same shapes from the art as it took from the live objects, and draws and
/// measures the same art. Elsewhere the marks asked for around this call stay asked for. In the art of
/// a symbol, a pattern or an opacity mask that is being edited, the marks that the art already has stay
/// too.
pub fn marks_around(d: &Document, id: NodeId) -> (Option<MarkRaised>, Option<KeepRaised>) {
    let around = d.ancestry(id).unwrap_or_default();
    let taken = around.iter().any(|a| *a != id && d.node(*a).is_some_and(vectorcraft_render::effects::holds_pathfinder));
    let edited = editing_layer(d).is_some_and(|layer| around.contains(&layer));
    (taken.then(MarkRaised::enter), edited.then(KeepRaised::enter))
}

/// The art that `evaluate` makes for object `id` of `d`, as art of the document ([`marks_around`]).
pub fn evaluated_for(d: &Document, id: NodeId, evaluate: impl FnOnce() -> Result<Node>) -> Result<Node> {
    let _marks = marks_around(d, id);
    let mut art = evaluate()?;
    vectorcraft_render::effects::settle_raised_copies(&mut art);
    Ok(art)
}
