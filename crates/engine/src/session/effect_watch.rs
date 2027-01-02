//! The places of effects that a frontend keeps something for, as the 3D and Materials panel keeps the settings
//! of each object type, and whether a command put another effect there.

use std::collections::HashMap;

use vectorcraft_doc::{Document, Effect, NodeId};

use crate::{Session, UndoGroup};

/// The place of an effect: the document's [`crate::DocState::uid`], the object's id, the row of its appearance
/// (`None`: the object's own effects) and the index in that row's list.
pub type EffectSlot = (u64, u64, Option<usize>, usize);

/// Names one watched effect ([`Session::watch_effect`]). An effect that takes its place gets another one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EffectWatch(u64);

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

impl UndoGroup {
    /// Puts the watches that changed in the group back into `watched` as they were before it, when closing the
    /// group `restored` its document.
    pub(crate) fn put_back_effect_watches(&mut self, restored: bool, watched: &mut HashMap<EffectSlot, EffectWatch>) {
        for (slot, before) in std::mem::take(&mut self.effect_watches).into_iter().filter(|_| restored) {
            match before {
                Some(watch) => watched.insert(slot, watch),
                None => watched.remove(&slot),
            };
        }
    }
}

impl Session {
    /// Watches the effect at `slot` until a command puts another effect, or none, in its place. Returns the
    /// watch that the effect has already, if any. A watch that begins in an undo group ends when the group is
    /// canceled.
    pub fn watch_effect(&mut self, slot: EffectSlot) -> EffectWatch {
        if let Some(watch) = self.effect_watch(&slot) {
            return watch;
        }
        self.replaced_effects.retain(|replaced| *replaced != slot);
        self.effect_watches_made += 1;
        let watch = EffectWatch(self.effect_watches_made);
        let before = self.watched_effects.insert(slot, watch);
        self.keep_for_cancel(slot, before);
        watch
    }

    /// The watch of the effect at `slot`, unless a command has replaced the effect since. A replacement in a
    /// preview counts once the preview is committed.
    pub fn effect_watch(&self, slot: &EffectSlot) -> Option<EffectWatch> {
        self.watched_effects.get(slot).copied().filter(|_| !self.replaced_effects.contains(slot))
    }

    /// Whether the effect of `watch` was at `slot` before the open undo group of its document replaced it.
    /// Canceling the group can put it back, and it has the same watch again then.
    pub fn cancel_restores_effect(&self, slot: &EffectSlot, watch: EffectWatch) -> bool {
        let group = self.docs.iter().find(|st| st.uid == slot.0).and_then(|st| st.undo_group.as_ref());
        group.is_some_and(|g| g.effect_watches.get(slot) == Some(&Some(watch)))
    }

    /// Stops watching the effects whose watches `keep` turns down.
    pub fn retain_watched_effects(&mut self, keep: impl Fn(EffectWatch) -> bool) {
        self.watched_effects.retain(|_, watch| keep(*watch));
    }

    /// Stops watching the effects at `slots`, which the newest undo step of their document replaced.
    pub(crate) fn unwatch_effects(&mut self, slots: &[EffectSlot]) {
        self.end_effect_watches(slots);
        for slot in slots {
            let step = self.docs.iter_mut().find(|st| st.uid == slot.0).and_then(|st| st.history.undo.last_mut());
            if let Some(step) = step {
                step.replaced_effects.push(*slot);
            }
        }
    }

    /// Stops watching the effects at `slots`. Canceling an open undo group of their document watches them again.
    pub(crate) fn end_effect_watches(&mut self, slots: &[EffectSlot]) {
        for slot in slots {
            let before = self.watched_effects.remove(slot);
            self.keep_for_cancel(*slot, before);
        }
    }

    /// Stops watching the effects at `slots`, which a step that Undo took back had put there. Canceling the open
    /// undo group of their document watches them again only when the step was the group's own (`group_step`):
    /// it leaves an older step undone.
    pub(crate) fn undo_effect_watches(&mut self, slots: &[EffectSlot], group_step: bool) {
        self.end_effect_watches(slots);
        let uid = slots.first().filter(|_| !group_step).map(|slot| slot.0);
        if let Some(g) = self.docs.iter_mut().find(|st| Some(st.uid) == uid).and_then(|st| st.undo_group.as_mut()) {
            g.effect_watches.extend(slots.iter().map(|slot| (*slot, None)));
        }
    }

    /// Keeps `before`, the watch that `slot` had until now, for a cancel of the open undo group of its document.
    /// The first one kept in a group is the one from before the group.
    fn keep_for_cancel(&mut self, slot: EffectSlot, before: Option<EffectWatch>) {
        if let Some(g) = self.docs.iter_mut().find(|st| st.uid == slot.0).and_then(|st| st.undo_group.as_mut()) {
            g.effect_watches.entry(slot).or_insert(before);
        }
    }

    fn effect_in(&self, slot: &EffectSlot) -> Option<&Effect> {
        effect_at(&self.docs.iter().find(|st| st.uid == slot.0)?.doc, slot)
    }

    /// Notes that the running command gave objects `ids` of the active document a whole appearance in place of
    /// their own, whose effects can be equal to the ones it replaced.
    pub(crate) fn note_replaced_looks(&mut self, ids: &[NodeId]) {
        let Some(uid) = self.active().map(|st| st.uid) else { return };
        let slots = self.watched_effects.keys().filter(|slot| slot.0 == uid && ids.contains(&NodeId(slot.1)));
        self.replaced_effects.extend(slots.copied());
    }

    /// What [`Session::note_replaced_effects`] compares with after `command` ran.
    pub(crate) fn watch_command(&self, command: &str) -> CommandWatch {
        let slots = self.watched_effects.keys().filter(|_| replaces_effects(command));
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
