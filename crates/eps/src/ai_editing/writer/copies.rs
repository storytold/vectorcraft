//! How many anchors the copies of art hold, and the definitions there was no room for.
//!
//! The object limit counts a path by its subpaths, as the reader does, so a path of many anchors is
//! one object however large it is. The document's own paths are each written as often as the document
//! holds them, but a symbol instance written as its art, an inline graphic, a brushed stroke written
//! as its brush's art and a pattern fill written as its tiles repeat the paths of one symbol, brush or
//! pattern. The anchors of these copies have a limit of their own ([`MAX_COPIED_ANCHORS`]), which the
//! document's own art doesn't count against. The copies a Transform effect, a Repeater or a blend
//! makes of an object count as the document's own art, as does the art of a symbol instance in it
//! where baking gives a copy an id of its own.

use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::SubPath;
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

use super::{Charges, OBJECT_LIMIT, Writer};

/// The most anchors the copies of art hold in all: 400 copies of a path of 10,000 anchors, or 40 of
/// one of 100,000. An anchor of a curve takes 63 to 75 bytes in most drawings, so the copies take up
/// to about 300 MB of the data, of which the reader opens at least 512 MB on a 64-bit computer.
pub(in crate::ai_editing) const MAX_COPIED_ANCHORS: usize = 4_000_000;

#[cfg(test)]
thread_local! {
    /// [`MAX_COPIED_ANCHORS`] for the writers made on this thread.
    pub(in crate::ai_editing) static COPIED_ANCHOR_LIMIT: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_COPIED_ANCHORS) };
    /// How many times the art of a symbol's or pattern's definition has been written on this thread.
    pub(in crate::ai_editing) static DEFINITIONS_WRITTEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many symbol instances have had their art placed on this thread, to be written as that art.
    pub(in crate::ai_editing) static INSTANCES_PLACED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// [`Writer::max_copied_anchors`] of a new writer.
pub(super) fn copied_anchor_limit() -> usize {
    #[cfg(test)]
    {
        COPIED_ANCHOR_LIMIT.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        MAX_COPIED_ANCHORS
    }
}

/// The room there was for a definition whose art didn't all fit: the room for objects when it held
/// too many of them, and the room for the anchors of copies when it held too many of those.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Shortfall {
    objects: Option<usize>,
    anchors: Option<usize>,
}

/// The anchors of `subpaths`.
pub(super) fn anchor_count<'a>(subpaths: impl IntoIterator<Item = &'a SubPath>) -> usize {
    subpaths.into_iter().fold(0, |n, sp| n.saturating_add(sp.anchors.len()))
}

/// The ids of `doc`'s symbol instances, on its layers and in its symbols' and patterns' art, their
/// opacity masks' art included. Baking replaces an instance with live effects by its art, which keeps
/// the instance's id. An id that another kind of object has too is not among them.
pub(in crate::ai_editing) fn instance_ids(doc: &Document) -> HashSet<NodeId> {
    let roots = || doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art)).chain(doc.patterns.iter().flat_map(|p| p.art.iter()));
    let instance = |n: &Node| matches!(n.kind, NodeKind::SymbolInstance { .. });
    let mut ids = HashSet::new();
    for n in roots() {
        walk_with_masks(n, &mut |n| {
            if instance(n) {
                ids.insert(n.id);
            }
        });
    }
    if !ids.is_empty() {
        for n in roots() {
            walk_with_masks(n, &mut |n| {
                if !instance(n) {
                    ids.remove(&n.id);
                }
            });
        }
    }
    ids
}

/// Is `n` made only of paths and groups of them, without a pattern's tiles, whose art can hold other
/// objects?
fn only_paths(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => !vectorcraft_doc::pattern::uses_pattern(n, None),
        NodeKind::Group { children, .. } | NodeKind::Blend { children, .. } | NodeKind::Intertwine { children } => {
            children.iter().all(|c| only_paths(c))
        }
        NodeKind::Repeat(r) => r.source.iter().all(|c| only_paths(c)),
        _ => false,
    }
}

/// The anchors of the paths `n` is made of ([`only_paths`]).
fn anchors_in(n: &Node) -> usize {
    let members: &[Arc<Node>] = match &n.kind {
        NodeKind::Path { path, .. } => return anchor_count(&path.subpaths),
        NodeKind::Repeat(r) => &r.source,
        _ => n.children().map(Vec::as_slice).unwrap_or_default(),
    };
    members.iter().map(|c| anchors_in(c)).fold(0, usize::saturating_add)
}

impl Writer<'_> {
    /// How many more objects fit ([`Writer::max_objects`]).
    fn object_room(&self) -> usize {
        self.max_objects.saturating_sub(self.objects)
    }

    /// How many more anchors of copies fit ([`Writer::max_copied_anchors`]): none once the paths made
    /// for copies and then left out hold twice as many anchors as may be written, so the work on
    /// copies that aren't written stays bounded too.
    pub(super) fn copied_anchor_room(&self) -> usize {
        if self.refused_anchors >= self.max_copied_anchors.saturating_mul(2) {
            return 0;
        }
        self.max_copied_anchors.saturating_sub(self.copied_anchors)
    }

    /// How many objects and anchors of copies are worth making for one stroke: one more than fit.
    pub(super) fn copies_worth_making(&self) -> usize {
        self.object_room().saturating_add(self.copied_anchor_room()).saturating_add(1)
    }

    /// Whether `count` more objects with paths of `anchors` anchors stay within the limits. The
    /// anchors count in a copy of art only.
    pub(super) fn has_art_room(&self, count: usize, anchors: usize) -> bool {
        self.has_room(count) && (self.copied == 0 || anchors <= self.copied_anchor_room())
    }

    /// [`Writer::take_objects`] for `count` objects with paths of `anchors` anchors, which are charged
    /// in a copy of art. Without room for either, the art is left out, with a warning.
    pub(super) fn take_art(&mut self, count: usize, anchors: usize) -> bool {
        let anchors = if self.copied == 0 { 0 } else { anchors };
        if anchors > self.copied_anchor_room() {
            // One path counts as no more than the limit, so it can't stop the copies that fit alone.
            self.refused_anchors = self.refused_anchors.saturating_add(anchors.min(self.max_copied_anchors));
            self.leave_out(true);
            return false;
        }
        if !self.take_objects(count) {
            return false;
        }
        self.copied_anchors += anchors;
        true
    }

    /// Whether a copy of `art` is left out before it is made: `art` has only paths, of more anchors
    /// than fit, and there is no more room for anchors or the paths made and then left out hold as many
    /// as may be written. It is then counted as left out.
    pub(super) fn copies_left_out<'n>(&mut self, art: impl Iterator<Item = &'n Node> + Clone) -> bool {
        let room = self.copied_anchor_room();
        if room > 0 && self.refused_anchors < self.max_copied_anchors {
            return false;
        }
        let out = art.clone().all(only_paths) && art.map(anchors_in).fold(0, usize::saturating_add) > room;
        if out {
            self.leave_out(true);
        }
        out
    }

    /// Art is left out at a limit, with a warning: that on the anchors of copies (`anchors`), or that
    /// on objects.
    pub(super) fn leave_out(&mut self, anchors: bool) {
        self.warn(OBJECT_LIMIT);
        self.left_out += 1;
        self.left_out_anchors += usize::from(anchors);
    }

    /// Whether a definition that fell short as `short` still can't fit: there is no more room than
    /// there was then. Its art then counts as left out again, without being written.
    pub(super) fn still_short(&mut self, short: Option<Shortfall>) -> bool {
        let Some(Shortfall { objects, anchors }) = short else { return false };
        let objects = objects.is_some_and(|room| self.object_room() <= room);
        let anchors = anchors.is_some_and(|room| self.copied_anchor_room() <= room);
        if !objects && !anchors {
            return false;
        }
        self.leave_out(!objects);
        true
    }

    /// What a definition that started at `c`, whose art didn't all fit and has been given back, fell
    /// short of, with the room there is for it now. `earlier` is what it fell short of before.
    pub(super) fn shortfall(&self, c: Charges, earlier: Option<Shortfall>) -> Shortfall {
        let anchors = self.left_out_anchors - c.left_out_anchors;
        let objects = self.left_out - c.left_out - anchors;
        let earlier = earlier.unwrap_or_default();
        Shortfall {
            objects: if objects > 0 { Some(self.object_room()) } else { earlier.objects },
            anchors: if anchors > 0 { Some(self.copied_anchor_room()) } else { earlier.anchors },
        }
    }
}
