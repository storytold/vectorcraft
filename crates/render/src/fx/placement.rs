//! Stored gradient fits for geometry edits on the renderer's ordinary shape/container paths.

use vectorcraft_doc::{Appearance, Document, Node, NodeKind};
use vectorcraft_effects as effects;

use super::predicates::has_non_container_art_fx;

/// Store the current renderer fit of gradients that can be represented by the existing appearance.
///
/// Alternate materialized art, visible plug-ins, Rasterize and path-coordinate stroke gradients
/// keep their existing fit behavior. An unsupported or non-roundtripping carry also leaves its row
/// unchanged; this neither flattens art nor changes persisted effects. `None` makes no change.
pub fn pinned_appearance_for_geometry_edit(doc: &Document, n: &Node) -> Option<Appearance> {
    if !n.appearance.has_unplaced_gradient() || effects::fits_gradients_otherwise(n) || has_non_container_art_fx(n) {
        return None;
    }
    // Enclosing geometry effects change the fit outside this node-local pass.
    // Without that context, leave the paint fitted rather than storing a false frame.
    if doc.ancestry(n.id)?.into_iter().filter(|&id| id != n.id).any(|id| {
        doc.node(id).is_some_and(|ancestor| {
            matches!(ancestor.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && effects::has_geometry(&ancestor.appearance.effects)
        })
    }) {
        return None;
    }
    match &n.kind {
        NodeKind::Group { .. } | NodeKind::Layer { .. } => effects::pinned_container_appearance(doc, n),
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => effects::pinned_shape_appearance(Some(doc), n),
        _ => None,
    }
}
