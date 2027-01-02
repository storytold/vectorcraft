//! The places of effects that a frontend keeps something for, as the 3D and Materials panel keeps the settings
//! of each object type, and whether a command put another effect there.

use vectorcraft_doc::{Document, Effect, NodeId};

use crate::Session;

/// The place of an effect: the document's [`crate::DocState::uid`], the object's id, the row of its appearance
/// (`None`: the object's own effects) and the index in that row's list.
pub type EffectSlot = (u64, u64, Option<usize>, usize);

/// The effect at `slot` in `doc`, the slot's document.
pub fn effect_at<'d>(doc: &'d Document, &(_, id, item, index): &EffectSlot) -> Option<&'d Effect> {
    let n = doc.node(NodeId(id))?;
    match item {
        None => n.appearance.effects.get(index),
        Some(row) => n.appearance.items.get(row)?.effects().get(index),
    }
}

/// Whether `command` can put another effect, or none, in the place of one. An edit of an effect's own settings
/// (`effect.setParams`) is not one of these commands: the effect stays the same one.
fn replaces_effects(command: &str) -> bool {
    matches!(
        command,
        "effect.remove"
            | "effect.duplicate"
            | "effect.move"
            | "effect.expandAppearance"
            | "appearance.removeItem"
            | "appearance.moveItem"
            | "appearance.duplicateItem"
            | "appearance.copyFrom"
            | "appearance.clear"
            | "appearance.reduceToBasic"
            | "appearance.transfer"
            | "graphicStyle.apply"
            | "graphicStyle.redefine"
    )
}

/// The effects in the watched places before a command runs, when it can replace one, and how many places
/// [`Session::replaced_effects`] held.
pub(crate) struct CommandWatch {
    effects: Vec<(EffectSlot, Effect)>,
    replaced: usize,
}

impl Session {
    /// Watches the effect at `slot` until a command puts another effect, or none, in its place
    /// ([`Session::watches_effect`]).
    pub fn watch_effect(&mut self, slot: EffectSlot) {
        self.replaced_effects.retain(|replaced| *replaced != slot);
        self.group_replaced_effects.retain(|replaced| *replaced != slot);
        self.watched_effects.insert(slot);
    }

    /// Whether the effect at `slot` is watched, and no command has replaced it since. A replacement in a
    /// preview counts once the preview is committed.
    pub fn watches_effect(&self, slot: &EffectSlot) -> bool {
        self.watched_effects.contains(slot) && !self.replaced_effects.contains(slot) && !self.group_replaced_effects.contains(slot)
    }

    /// Whether a command in an open undo group replaced the watched effect at `slot`. Canceling the group can
    /// put it back, and it is watched again then.
    pub fn cancel_restores_effect(&self, slot: &EffectSlot) -> bool {
        self.watched_effects.contains(slot) && self.group_replaced_effects.contains(slot)
    }

    /// Stops watching the effects at the places that `keep` turns down.
    pub fn retain_watched_effects(&mut self, keep: impl Fn(&EffectSlot) -> bool) {
        self.watched_effects.retain(keep);
    }

    /// Stops watching the effects at `slots`, which were replaced. Those of a document with an open undo
    /// group wait until the group closes.
    pub(crate) fn unwatch_effects(&mut self, slots: &[EffectSlot]) {
        for slot in slots {
            if self.in_undo_group(slot) {
                self.group_replaced_effects.push(*slot);
            } else {
                self.watched_effects.remove(slot);
            }
        }
    }

    fn in_undo_group(&self, slot: &EffectSlot) -> bool {
        self.docs.iter().any(|st| st.uid == slot.0 && st.undo_group.is_some())
    }

    /// Stops watching the effects that commands replaced in undo groups closed since, except in the documents
    /// `restored` ([`crate::DocState::uid`]), which a canceled group gave back as they were before it.
    pub(crate) fn settle_group_effects(&mut self, restored: &[u64]) {
        for slot in std::mem::take(&mut self.group_replaced_effects) {
            if self.in_undo_group(&slot) {
                self.group_replaced_effects.push(slot);
            } else if !restored.contains(&slot.0) {
                self.watched_effects.remove(&slot);
            }
        }
    }

    fn effect_in(&self, slot: &EffectSlot) -> Option<&Effect> {
        effect_at(&self.docs.iter().find(|st| st.uid == slot.0)?.doc, slot)
    }

    /// Notes that the running command gave objects `ids` of the active document a whole appearance in place of
    /// their own, whose effects can be equal to the ones it replaced.
    pub(crate) fn note_replaced_looks(&mut self, ids: &[NodeId]) {
        let Some(uid) = self.active().map(|st| st.uid) else { return };
        let slots = self.watched_effects.iter().filter(|slot| slot.0 == uid && ids.contains(&NodeId(slot.1)));
        self.replaced_effects.extend(slots.copied());
    }

    /// What [`Session::note_replaced_effects`] compares with after `command` ran.
    pub(crate) fn watch_command(&self, command: &str) -> CommandWatch {
        let slots = self.watched_effects.iter().filter(|_| replaces_effects(command));
        let effects = slots.filter_map(|slot| Some((*slot, self.effect_in(slot)?.clone()))).collect();
        CommandWatch { effects, replaced: self.replaced_effects.len() }
    }

    /// Notes the effects that the command which just ran replaced, and stops watching them when it is not a step
    /// of another command. In a preview, and for a command that runs beside one, that waits for the commit. A
    /// command whose edits were not `kept` replaced none, nor did its steps.
    pub(crate) fn note_replaced_effects(&mut self, watch: CommandWatch, kept: bool) {
        if !kept {
            self.replaced_effects.truncate(watch.replaced);
            return;
        }
        let replaced = watch.effects.into_iter().filter(|(slot, effect)| self.effect_in(slot) != Some(effect));
        let replaced: Vec<EffectSlot> = replaced.map(|(slot, _)| slot).collect();
        self.replaced_effects.extend(replaced);
        if self.previewing || self.depth > 0 {
            return;
        }
        let replaced = std::mem::take(&mut self.replaced_effects);
        if let Some(it) = self.active_mut().and_then(|st| st.interaction.as_mut()) {
            it.replaced_effects.extend(replaced);
        } else {
            self.unwatch_effects(&replaced);
        }
    }
}
