//! The visual bounds of a document's art, kept from one version of the document to the next:
//! [`KeptArtBounds`] measures again only the objects that changed.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use craft_geom::{Rect, union_opt};

use crate::symbols::{KeptKey, Reads};
use crate::{Document, Node, NodeId, SYMBOL_SIZES, SymbolBoxes};

/// A group or layer that holds fewer objects than this, at any depth, keeps its own box alone: when
/// something in it changes, all of it is measured again.
const KEPT_OBJECTS: usize = 32;

#[cfg(any(test, feature = "visual-box-count"))]
thread_local! {
    /// How many objects have been measured for their visual box on this thread ([`Node::visual`]).
    pub(crate) static VISUAL_BOXES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many objects have been measured for their visual box on this thread, for other crates' tests
/// that count how much of a document is measured (the `visual-box-count` feature, dev-dependencies
/// only).
#[cfg(any(test, feature = "visual-box-count"))]
#[doc(hidden)]
pub fn visual_boxes_measured() -> usize {
    VISUAL_BOXES.with(std::cell::Cell::get)
}

/// The visual box of one object, and what it was measured from.
///
/// While the weak pointer is held, nothing else can be at the object's address, and the object
/// can't be changed in place (`Arc::get_mut` refuses it and `Arc::make_mut` moves it), so an object
/// changed in any way, or that holds a changed object, no longer matches.
#[derive(Default)]
struct Measured {
    node: Weak<Node>,
    id: NodeId,
    rect: Option<Rect>,
    /// What the box was measured from besides the object.
    reads: Reads,
    /// How many boxes `rect` was made from: one, or those of the members of a group or layer.
    objects: usize,
    /// The boxes of the members ([`Node::united_members`]) of a group or layer that holds
    /// [`KEPT_OBJECTS`] or more.
    members: Vec<Measured>,
}

impl Measured {
    fn is_of(&self, node: &Arc<Node>) -> bool {
        std::ptr::eq(self.node.as_ptr(), Arc::as_ptr(node))
    }
}

/// What the boxes of symbol instances depend on in a document: the symbols' names and art, their
/// 9-slice guides and their natural sizes.
struct SymbolsKey {
    symbols: KeptKey,
    sizes: Option<serde_json::Value>,
    placed_sizes: Arc<std::collections::BTreeMap<String, serde_json::Value>>,
}

impl SymbolsKey {
    fn of(doc: &Document, regions: (u64, bool)) -> Self {
        Self {
            symbols: KeptKey::of(doc, regions),
            sizes: doc.unknown.get(SYMBOL_SIZES).cloned(),
            placed_sizes: doc.placed_reads.symbol_sizes.clone(),
        }
    }

    fn is_of(&self, doc: &Document, regions: (u64, bool)) -> bool {
        self.symbols.is_of(doc, regions)
            && self.sizes.as_ref() == doc.unknown.get(SYMBOL_SIZES)
            && (Arc::ptr_eq(&self.placed_sizes, &doc.placed_reads.symbol_sizes) || self.placed_sizes == doc.placed_reads.symbol_sizes)
    }
}

/// What boxes depend on outside the document: the caller's font number, the inputs of the regions
/// that clipping paths with live effects or member overlap clip to, and the number that changes
/// with what envelopes measure type by.
type Outside = (u64, (u64, bool), Option<u64>);

/// [`Document::art_bounds`] kept with the boxes of the objects it was made from. The next version of
/// the document measures the objects that changed and takes the boxes of the others.
#[derive(Default)]
pub struct KeptArtBounds {
    outside: Option<Outside>,
    symbols: Option<SymbolsKey>,
    layers: Vec<Measured>,
}

impl KeptArtBounds {
    /// [`Document::art_bounds`] of `doc`, which can be any document: objects that `doc` shares with
    /// the one measured last keep their boxes. `fonts` is a number that changes with the installed
    /// fonts. Everything is measured when it changes.
    ///
    /// A group or layer with paint or a clipping path of its own is measured whole when something
    /// in it changes. Symbol instances are measured when the document's symbols change.
    pub fn measure(&mut self, doc: &Document, fonts: u64) -> Option<Rect> {
        let regions = crate::hit::clip_region_inputs();
        let outside = (fonts, regions, crate::live::type_ink_inputs());
        if self.outside != Some(outside) {
            *self = Self { outside: Some(outside), ..Self::default() };
        }
        let same_symbols = self.symbols.as_ref().is_some_and(|s| s.is_of(doc, regions));
        if !same_symbols {
            self.symbols = Some(SymbolsKey::of(doc, regions));
        }
        let symbols = doc.symbol_boxes();
        Walk { symbols: &symbols, same_symbols }.update(&mut self.layers, &doc.layers);
        if symbols.geometric_work_limit_hit() {
            // Past the limit an instance's box is an estimate, which depends on what was measured
            // before it.
            *self = Self::default();
            return doc.art_bounds();
        }
        united(&self.layers)
    }
}

/// The box round `boxes`.
fn united(boxes: &[Measured]) -> Option<Rect> {
    boxes.iter().fold(None, |acc, m| union_opt(acc, m.rect))
}

/// One measuring of a document.
struct Walk<'a> {
    symbols: &'a SymbolBoxes<'a>,
    /// Are the document's symbols those the kept boxes were measured with?
    same_symbols: bool,
}

impl Walk<'_> {
    /// Whether `kept` holds for the object it was measured from.
    ///
    /// Boxes that share a limited amount of work with others ([`Reads::SharedWork`]) are measured
    /// each time, in drawing order, as [`Document::art_bounds`] measures them.
    fn holds(&self, kept: &Measured) -> bool {
        match kept.reads {
            Reads::Object => true,
            Reads::Symbols => self.same_symbols,
            Reads::SharedWork => false,
        }
    }

    /// Makes `kept`, the boxes of one version of a list of objects, those of `nodes`, its next
    /// version.
    fn update(&self, kept: &mut Vec<Measured>, nodes: &[Arc<Node>]) {
        let first = kept.iter().zip(nodes).take_while(|(m, n)| m.is_of(n)).count();
        let (_, old) = kept.split_at(first);
        let (_, new) = nodes.split_at(first);
        let last = old.iter().rev().zip(new.iter().rev()).take_while(|(m, n)| m.is_of(n)).count();
        let (old_end, new_end) = (kept.len() - last, nodes.len() - last);

        for (m, n) in kept.iter_mut().zip(nodes).take(first) {
            self.refresh(m, n);
        }
        let changed: Vec<Measured> = {
            let old = kept.get_mut(first..old_end).unwrap_or_default();
            let new = nodes.get(first..new_end).unwrap_or_default();
            let mut by_id: Option<HashMap<NodeId, usize>> = None;
            new.iter()
                .enumerate()
                .map(|(i, n)| {
                    // An edit in place keeps the object's position.
                    let at = match old.get(i) {
                        Some(m) if m.id == n.id => Some(i),
                        _ => by_id.get_or_insert_with(|| old.iter().enumerate().map(|(i, m)| (m.id, i)).collect()).get(&n.id).copied(),
                    };
                    self.measure(n, at.and_then(|i| old.get_mut(i)).map(std::mem::take).unwrap_or_default())
                })
                .collect()
        };
        kept.splice(first..old_end, changed);
        for (m, n) in kept.iter_mut().zip(nodes).skip(new_end) {
            self.refresh(m, n);
        }
    }

    /// Measures `node` again into `kept`, its box, when that no longer holds.
    fn refresh(&self, kept: &mut Measured, node: &Arc<Node>) {
        if !self.holds(kept) {
            *kept = self.measure(node, std::mem::take(kept));
        }
    }

    /// The box of `node`, where `kept` is the box of the object with its id before.
    fn measure(&self, node: &Arc<Node>, mut kept: Measured) -> Measured {
        if kept.is_of(node) && self.holds(&kept) {
            return kept;
        }
        let of = |rect, reads, objects, members| Measured { node: Arc::downgrade(node), id: node.id, rect, reads, objects, members };
        let Some(nodes) = node.united_members() else {
            let (rect, reads) = self.symbols.reading(|| node.visual_bounds_with(self.symbols));
            return of(rect, reads, 1, vec![]);
        };
        let mut members = std::mem::take(&mut kept.members);
        self.update(&mut members, nodes);
        let rect = united(&members);
        let reads = members.iter().map(|m| m.reads).max().unwrap_or_default();
        let objects = members.iter().map(|m| m.objects).fold(0, usize::saturating_add);
        if objects < KEPT_OBJECTS {
            members = vec![];
        }
        of(rect, reads, objects, members)
    }
}

#[cfg(test)]
mod tests;
