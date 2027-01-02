//! The type objects that an export writes as paths because effects or perspective reshape their characters.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::mem::{Discriminant, discriminant};

use craft_geom::Affine;
use serde_json::Value;
use vectorcraft_doc::depth::MAX_DEPTH;
use vectorcraft_doc::live::without_copy_room;
use vectorcraft_doc::symbol_overrides::instance_art;
use vectorcraft_doc::{Symbol, TextObject};

use super::{
    Document, Node, NodeId, NodeKind, geometry_effects, glyph_outlines, has_geometry, has_instance_row_raster, has_item_geometry, has_own_paint,
    has_pathfinder, only_moves_type, transform_moves, type_offsets, without_type_adjustments,
};
use crate::group::{cuts_members, is_pathfinder, reaches_instances, replaces_members};

/// How many type objects in the layers of `doc`, and in the symbols that these show, [`super::bake_document`]
/// makes paths of because a geometry or Pathfinder effect, or perspective, reshapes their characters: one of
/// the type itself, or of a group, layer or symbol instance around it. A raster effect on the active fill or stroke of
/// an instance, which the art of its symbol takes, makes paths of the type in that art too. Each object counts once.
/// Type that draws no character, underline, strikethrough or tab leader, or is at 0% opacity, does not count, and
/// neither does type in a clipping path, a compound shape, a live object, an opacity mask or a pattern, nor type that a
/// 3D, Vector Bevel or Vector Halftone effect draws as other art. Type under a raster effect counts, so a writer that
/// makes images of such objects takes them out of `doc` first. Vector Bevel makes no facets of a symbol instance
/// ([`crate::vector_bevel_art`]), so the type in the symbol counts as it does without the bevel, unless effects before
/// the bevel of a group make paths of the instance first.
///
/// The type in a symbol is looked at where each instance places it, as the scale of the instance can decide whether it
/// stays type. Art that would take what is placed for this past [`crate::SYMBOL_ART_MAX_NODES`] objects is looked at as
/// the symbol holds it.
pub fn type_outlined_by_effects(doc: &Document) -> usize {
    let (found, symbols, placing_matters) = Default::default();
    let mut search = Search { doc, found, symbols, placing_matters, room: crate::SYMBOL_ART_MAX_NODES, depth: 0, beveled: None };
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

/// Which symbol instances in a group or layer with a Vector Bevel, on it or around it, become facets: those that the
/// effects before the bevel make paths of. The others stay instances.
#[derive(Clone, Copy, PartialEq)]
enum Faceted {
    Nothing,
    /// Those with geometry effects of their own.
    Reshaped,
    All,
}

struct Search<'a> {
    doc: &'a Document,
    /// The type objects found.
    found: HashSet<NodeId>,
    /// The symbols looked through, each with what is around the art of their instance, with the
    /// instance's own changes to that art as JSON, which is empty without any, and with the scale and angle that the
    /// art is placed at, when they matter.
    symbols: HashSet<(&'a str, Discriminant<Around>, String, Option<Linear>)>,
    /// Whether the scale and angle of an instance can decide what becomes of the type in the symbol, by its name.
    placing_matters: HashMap<&'a str, bool>,
    /// How many more objects of symbol art the search may place.
    room: u64,
    /// How many instances are around the art that is looked at.
    depth: usize,
    /// What becomes facets when a group or layer around the object that is looked at has a Vector Bevel, with no
    /// instance between them.
    beveled: Option<Faceted>,
}

/// The bits of the coefficients that scale and turn in a transform.
type Linear = [u64; 4];

/// Does type `t` draw a character, an underline, a strikethrough or a tab leader?
fn shows(t: &TextObject) -> bool {
    let blank = |c: char| c.is_whitespace() || c.is_control() || vectorcraft_doc::blend::never_draws(c);
    // Only what is drawn beside blank characters takes a layout to find.
    t.runs.iter().any(|run| !run.text.chars().all(blank)) || !glyph_outlines(t).elements().is_empty()
}

impl<'a> Search<'a> {
    fn node(&mut self, n: &Node, around: &Around) {
        if n.opacity <= 0.0 || draws_other_art(self.doc, n) {
            return;
        }
        match &n.kind {
            NodeKind::Text(t) => {
                // A bevel draws facets in place of the characters.
                let shaded = self.beveled.is_some() || crate::has_vector_bevel(n);
                if !shaded && self.reshapes_type(n, around) && shows(t) {
                    self.found.insert(n.id);
                }
            }
            NodeKind::Group { .. } | NodeKind::Layer { .. } if !n.is_compound_shape() => self.members(n, around),
            NodeKind::SymbolInstance { symbol, xf } => self.instance(n, symbol, *xf, around),
            _ => {}
        }
    }

    /// Look through the art that instance `n` of the symbol named `name` places by `xf`.
    fn instance(&mut self, n: &Node, name: &str, xf: Affine, around: &Around) {
        let doc: &'a Document = self.doc;
        let Some(symbol) = doc.symbol(name) else { return };
        if self.beveled == Some(Faceted::Reshaped) && (has_geometry(&n.appearance.effects) || has_item_geometry(n)) {
            return;
        }
        let reshapes = has_geometry(&n.appearance.effects) || n.projection().is_some() || has_item_geometry(n) || has_instance_row_raster(n);
        // An instance moves as one object, with its type in it.
        let around = if reshapes || matches!(around, Around::Reshapes) { &Around::Reshapes } else { &Around::Plain };
        let overrides = &n.extras().symbol_overrides;
        let changes = if overrides.is_empty() { String::new() } else { serde_json::to_string(overrides).unwrap_or_default() };
        // All type in art that is reshaped becomes paths, wherever it is placed. A symbol that holds itself is placed
        // as deep as instances are drawn.
        let placed = matches!(around, Around::Plain) && self.room > 0 && self.depth < MAX_DEPTH && self.placing_matters(symbol);
        let [a, b, c, d, ..] = xf.as_coeffs();
        let linear = placed.then(|| [a, b, c, d].map(f64::to_bits)).filter(|linear| *linear != [1.0, 0.0, 0.0, 1.0].map(f64::to_bits));
        if !self.symbols.insert((&symbol.name, discriminant(around), changes, linear)) {
            return;
        }
        let art = if overrides.is_empty() { Cow::Borrowed(&*symbol.art) } else { Cow::Owned(instance_art(&symbol.art, n)) };
        let room = self.room;
        let moved = linear
            .filter(|_| art.count_with_masks() as u64 <= room)
            .and_then(|_| doc.place_symbol_art_reserving(name, &art, xf, |pieces| pieces <= room));
        if let Some(moved) = &moved {
            self.room = self.room.saturating_sub(moved.count_with_masks() as u64);
        }
        self.depth += 1;
        let beveled = std::mem::take(&mut self.beveled);
        self.node(moved.as_ref().unwrap_or(&art), around);
        self.beveled = beveled;
        self.depth -= 1;
    }

    /// Can the scale and angle of an instance of `symbol` decide whether type in its art stays type: does the art hold
    /// geometry effects, which Transform effects are among, or other instances?
    fn placing_matters(&mut self, symbol: &'a Symbol) -> bool {
        *self.placing_matters.entry(&symbol.name).or_insert_with(|| {
            let mut found = false;
            symbol.art.walk(&mut |n| found |= has_geometry(&n.appearance.effects) || matches!(n.kind, NodeKind::SymbolInstance { .. }));
            found
        })
    }

    /// Look through the members of group or layer `n` but its clipping path.
    fn members(&mut self, n: &Node, around: &Around) {
        let beveled = self.faceted_in(n);
        if beveled == Some(Faceted::All) {
            return;
        }
        let inside = match around {
            Around::Reshapes => Around::Reshapes,
            // The instances that do not become facets stay as they are.
            _ if beveled.is_some() => Around::Plain,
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
        let outer = std::mem::replace(&mut self.beveled, beveled);
        for (_, c) in n.children().into_iter().flatten().enumerate().filter(|(i, _)| Some(*i) != clip) {
            self.node(c, &inside);
        }
        self.beveled = outer;
    }

    /// Which instances in group or layer `n` a Vector Bevel on `n`, or around it, makes facets of. `None` without a
    /// bevel. Before the bevel, a Pathfinder effect that replaces the members makes paths of them all. Where a
    /// Pathfinder effect or a fill or stroke of `n` makes art of the members, geometry effects do so with the instances
    /// that have such effects of their own, and with all when they reach instances ([`reaches_instances`]). Without
    /// such art, geometry effects leave instances as they are.
    fn faceted_in(&self, n: &Node) -> Option<Faceted> {
        let effects = &n.appearance.effects[..];
        // The bevel of a group around `n` comes after all effects of `n`.
        let before = match effects.iter().rposition(|e| e.visible && e.id == crate::VECTOR_BEVEL) {
            Some(at) if self.beveled.is_none() => effects.get(..at)?,
            None if self.beveled.is_none() => return None,
            _ => effects,
        };
        // A clip group has none that runs.
        let combines = has_pathfinder(n);
        let made_art = has_own_paint(n) || (combines && before.iter().any(|e| e.visible && is_pathfinder(&e.id)));
        Some(if (combines && before.iter().any(replaces_members)) || (made_art && reaches_instances(before)) {
            Faceted::All
        } else if made_art && has_geometry(before) {
            Faceted::Reshaped
        } else {
            self.beveled.unwrap_or(Faceted::Nothing)
        })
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

/// Does an effect of `n` draw art of another kind than the outlines of all type in it, that of symbols included: the
/// faces of a solid or halftone dots? A 3D effect that does not take the art of `n` leaves it flat
/// ([`crate::takes_three_d_art`], with the symbols of `doc`).
fn draws_other_art(doc: &Document, n: &Node) -> bool {
    crate::takes_three_d_art(Some(doc), n) || crate::addons::halftone::has_halftone(n)
}
