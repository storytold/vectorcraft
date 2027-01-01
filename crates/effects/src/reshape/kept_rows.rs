//! The effects on the own fill and stroke of a symbol instance, given to the art that takes the instance's
//! place in its document. Objects that can hold the effects stay editable.

use std::cell::Cell;
use std::sync::Arc;

use vectorcraft_doc::{Document, Node, NodeId, NodeKind, live::generation_refusals, placed_document::art_requests};

use super::{
    CarriedFrames, InstanceRowEffects, KeepImages, MarkedCharacterStrokes, MarkedFrames, PaintedType, PendingRowEffects, RowTransfer, TypeOnOnePath,
    TypeRows, add_row_effects, add_to_rows, instance_rows, later_effects_of, outline_type_in, own_later_effects, sharing_generation, unmark_inlines,
};
use crate::{note_incomplete_effect, trial_effects};

/// What [`keep_instance_row_effects`] did to the art.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeptRowEffects {
    /// Type or a live object became the art that the canvas draws for it, whose objects can share an id.
    pub replaced: bool,
    /// The art of such an object is too large for the object's text wrap options ([`Node::take_text_wrap`]).
    pub wrap_dropped: bool,
    /// An object that shows a placed document or makes too many objects stays without the effects on its
    /// instance's fill and stroke.
    pub left_out: bool,
}

/// Give `art`, which takes the place of symbol instance `n` in `doc`, the effects that `n` passes on to its
/// art ([`super::add_instance_row_effects`]), so that it draws as `n` does. Paths, images, groups and the
/// symbol instances in the art stay what they are, with the effects on their own fills and strokes. Type
/// and a live object become the art that the canvas draws for them when a fill or stroke in that art takes
/// some of the effects, and stay as they are otherwise. An object that shows a placed document or makes too
/// many objects stays without the effects and sets [`KeptRowEffects::left_out`].
pub fn keep_instance_row_effects(doc: &Document, n: &Node, art: &mut Node) -> KeptRowEffects {
    let Some(rows) = instance_rows(n) else { return KeptRowEffects::default() };
    let Some(symbol) = rows.symbol.as_deref() else { return KeptRowEffects::default() };
    // The type in the art is outlined as for the canvas.
    let _painted = PaintedType::enter(n);
    let _type_shapes = TypeOnOnePath::in_members_of(n);
    let _type_rows = TypeRows::suspend();
    let _later = own_later_effects(n);
    let marked = MarkedCharacterStrokes::for_instance(n);
    let mut kept = KeptArt { doc, instance: n, symbol, rows: &rows, done: KeptRowEffects::default() };
    sharing_generation(vectorcraft_doc::live::subtree_has_live(art), || kept.add_to(art, MarkedFrames::Members));
    let done = kept.done;
    MarkedCharacterStrokes::finish(marked, art);
    if done.replaced {
        unmark_inlines(art);
    }
    done
}

/// The art that takes the place of a symbol instance, while it takes the instance's effects.
struct KeptArt<'a> {
    doc: &'a Document,
    instance: &'a Node,
    /// The name of the instance's symbol.
    symbol: &'a str,
    rows: &'a InstanceRowEffects,
    done: KeptRowEffects,
}

impl KeptArt<'_> {
    /// Add the effects to `n`, which is in the art, and to what it holds. `frames` is that of
    /// [`outline_type_in`].
    fn add_to(&mut self, n: &mut Node, frames: MarkedFrames) {
        if matches!(n.kind, NodeKind::Text(_)) || vectorcraft_doc::live::is_live(n) {
            self.draw(n, frames);
        } else if matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
            self.add_to_members(n, frames);
        } else {
            add_row_effects(self.symbol, n, self.rows, RowTransfer::new(Some(self.doc), true));
        }
    }

    /// [`Self::add_to`] for group or layer `n`. Its clipping path takes no effects.
    fn add_to_members(&mut self, n: &mut Node, frames: MarkedFrames) {
        add_to_rows(n, &self.rows.fill, &self.rows.stroke, self.rows.around.as_deref());
        let _type_shapes = TypeOnOnePath::in_members_of(n);
        let _later = later_effects_of(n);
        let (frames, _left_out) = frames.in_members_of(n, false);
        let _carried = (frames == MarkedFrames::Carried).then(CarriedFrames::enter);
        let clip = n.clipping_path_index();
        for (_, member) in n.children_mut().into_iter().flatten().enumerate().filter(|(i, _)| Some(*i) != clip) {
            self.add_to(Arc::make_mut(member), frames);
        }
    }

    /// Replace `n`, which is type or a live object, with the art that the canvas draws for it when a fill or
    /// stroke in that art takes some of the effects. An effect in the art that could not be applied in full is
    /// noted then ([`note_incomplete_effect`]). `n` stays, and its loss is noted
    /// ([`KeptRowEffects::left_out`]), when the art takes that of a placed document, and when the generation
    /// budget refuses it.
    fn draw(&mut self, n: &mut Node, frames: MarkedFrames) {
        let requests = art_requests();
        let refusals = generation_refusals();
        let (art, incomplete) = trial_effects(|| self.drawn(n, frames));
        let Some(mut art) = art else {
            self.done.left_out |= generation_refusals() != refusals;
            return;
        };
        if art_requests() != requests {
            self.done.left_out = true;
            return;
        }
        if incomplete {
            note_incomplete_effect();
        }
        art.stand_in_for(n);
        self.done.wrap_dropped |= art.take_text_wrap(n);
        self.done.replaced = true;
        *n = art;
    }

    /// The art that the canvas draws for `n`, which is type or a live object, with the effects. `None` when no
    /// fill or stroke in it takes any of them.
    fn drawn(&self, n: &Node, frames: MarkedFrames) -> Option<Node> {
        let mut holder = Node::group(NodeId(0), vec![Arc::new(n.clone())]);
        let pending = PendingRowEffects::enter(self.instance);
        outline_type_in(Some(self.doc), &mut holder, false, (KeepImages::None, frames));
        drop(pending);
        // Type without an outline draws nothing that could take them.
        let mut art = holder.children_mut()?.pop().map(Arc::unwrap_or_clone).filter(|art| !matches!(art.kind, NodeKind::Text(_)))?;
        let taken = Cell::new(false);
        let transfer = RowTransfer { taken: Some(&taken), ..RowTransfer::new(Some(self.doc), true) };
        add_row_effects(self.symbol, &mut art, self.rows, transfer);
        taken.get().then_some(art)
    }
}
