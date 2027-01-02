//! The type objects that an export writes as paths because effects or perspective reshape their characters.

use std::collections::HashSet;
use std::mem::{Discriminant, discriminant};

use serde_json::Value;
use vectorcraft_doc::live::without_copy_room;
use vectorcraft_doc::symbol_overrides::instance_art;

use super::{
    Document, Node, NodeId, NodeKind, geometry_effects, has_geometry, has_item_geometry, has_own_paint, has_pathfinder, only_moves_type,
    transform_moves, type_offsets, without_type_adjustments,
};
use crate::group::cuts_members;

/// How many type objects in the layers of `doc`, and in the symbols that these show, [`super::bake_document`]
/// makes paths of because a geometry or Pathfinder effect, or perspective, reshapes their characters: one of
/// the type itself, or of a group, layer or symbol instance around it. Each object counts once. Type without
/// visible characters or at 0% opacity does not count, and neither does type in a clipping path, a compound
/// shape, a live object, an opacity mask or a pattern, nor type that a 3D, Vector Bevel, Vector Halftone or
/// Rasterize effect draws as other art. Type under any other raster effect counts, so a writer that makes
/// images of such objects takes them out of `doc` first.
pub fn type_outlined_by_effects(doc: &Document) -> usize {
    let mut search = Search { doc, found: HashSet::new(), symbols: HashSet::new() };
    for layer in &doc.layers {
        search.node(layer, &Around::Plain);
    }
    search.found.len()
}

/// What the objects around an object do with the type in it.
enum Around {
    /// Nothing.
    Plain,
    /// Their Transform effects, with these params, move it ([`transform_moves`]).
    Moves(Vec<Value>),
    /// Their effects reshape its outlines.
    Reshapes,
}

struct Search<'a> {
    doc: &'a Document,
    /// The type objects found.
    found: HashSet<NodeId>,
    /// The symbols looked through, each with what is around the art of their instance and with the
    /// instance's own changes to that art as JSON, which is empty without any.
    symbols: HashSet<(&'a str, Discriminant<Around>, String)>,
}

impl Search<'_> {
    fn node(&mut self, n: &Node, around: &Around) {
        if n.opacity <= 0.0 || draws_other_art(self.doc, n) {
            return;
        }
        match &n.kind {
            NodeKind::Text(t) => {
                let shows = t.runs.iter().any(|run| run.text.chars().any(|c| !c.is_whitespace()));
                if shows && self.reshapes_type(n, around) {
                    self.found.insert(n.id);
                }
            }
            NodeKind::Group { .. } | NodeKind::Layer { .. } if !n.is_compound_shape() => self.members(n, around),
            NodeKind::SymbolInstance { symbol, .. } => {
                let reshapes = has_geometry(&n.appearance.effects) || n.projection().is_some() || has_item_geometry(n);
                // An instance moves as one object, with its type in it.
                let around = if reshapes || matches!(around, Around::Reshapes) { &Around::Reshapes } else { &Around::Plain };
                let overrides = &n.extras().symbol_overrides;
                let changes = if overrides.is_empty() { String::new() } else { serde_json::to_string(overrides).unwrap_or_default() };
                if let Some(symbol) = self.doc.symbol(symbol)
                    && self.symbols.insert((&symbol.name, discriminant(around), changes))
                {
                    if overrides.is_empty() {
                        self.node(&symbol.art, around);
                    } else {
                        self.node(&instance_art(&symbol.art, n), around);
                    }
                }
            }
            _ => {}
        }
    }

    /// Look through the members of group or layer `n` but its clipping path.
    fn members(&mut self, n: &Node, around: &Around) {
        let inside = match around {
            Around::Reshapes => Around::Reshapes,
            _ if cuts_members(n) => Around::Reshapes,
            _ if !geometry_effects(n).is_empty() => match (around, transform_moves(&geometry_effects(n))) {
                (Around::Plain, Some(moves)) if !has_own_paint(n) && !has_pathfinder(n) && self.copies_keep_type(n) => Around::Moves(moves),
                _ => Around::Reshapes,
            },
            Around::Moves(_) if has_own_paint(n) || has_pathfinder(n) => Around::Reshapes,
            Around::Moves(moves) => Around::Moves(moves.clone()),
            // So it is with a Trap effect alone, which adds its paths above the members.
            Around::Plain => Around::Plain,
        };
        let clip = n.clipping_path_index();
        for (_, c) in n.children().into_iter().flatten().enumerate().filter(|(i, _)| Some(*i) != clip) {
            self.node(c, &inside);
        }
    }

    /// Can the type in group or layer `n` stay type in copies of `n` that carry the raster effects and Crop Marks
    /// listed before their Transform effect ([`super::container_keeping_type`])? Also true when the copies carry
    /// none or `n` holds no type.
    fn copies_keep_type(&self, n: &Node) -> bool {
        crate::reshape::copied_container_raster_at(n).is_none_or(|t| {
            !super::container_copies_reshape_type(n, t) && (!super::holds_type(n) || super::container_marks_apart(self.doc, n, t).is_some())
        })
    }

    /// Do the effects or the perspective of type `n`, or those `around` it, reshape its characters?
    fn reshapes_type(&self, n: &Node, around: &Around) -> bool {
        match around {
            Around::Reshapes => true,
            Around::Moves(moves) => {
                // Color adjustments recolor the type before it moves.
                let group = Node::group(n.id, vec![std::sync::Arc::new(n.clone())]);
                let plain = without_type_adjustments(&group, &mut |_| None);
                let plain = plain.as_ref().and_then(|group| group.children()?.first()).map_or(n, |text| &**text);
                without_copy_room(|| type_offsets(plain, moves)).is_none()
            }
            Around::Plain => {
                let effects = has_geometry(&n.appearance.effects) && !without_copy_room(|| only_moves_type(self.doc, n));
                effects || n.projection().is_some() || n.combines_letters()
            }
        }
    }
}

/// Does an effect of `n` draw art of another kind than the outlines of the type in it: shaded faces, halftone
/// dots or an image? A 3D effect that does not take the art of `n` leaves it flat ([`crate::takes_three_d_art`],
/// with the symbols of `doc`).
fn draws_other_art(doc: &Document, n: &Node) -> bool {
    crate::takes_three_d_art(Some(doc), n)
        || crate::has_vector_bevel(n)
        || crate::addons::halftone::has_halftone(n)
        || n.appearance.effects.iter().any(|e| e.visible && e.id == crate::RASTERIZE)
}
