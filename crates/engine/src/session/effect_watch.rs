//! The places of effects that a frontend keeps something for, as the 3D and Materials panel keeps the settings
//! of each object type, and whether a command put another effect there.

use std::collections::HashSet;
use std::sync::Arc;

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

/// The watched places before a command runs, and the effects in them when it can replace one.
pub(crate) struct CommandWatch {
    watched: Arc<HashSet<EffectSlot>>,
    effects: Vec<(EffectSlot, Effect)>,
}

impl Session {
    /// Watches the effect at `slot` until a command puts another effect, or none, in its place
    /// ([`Session::watches_effect`]).
    pub fn watch_effect(&mut self, slot: EffectSlot) {
        Arc::make_mut(&mut self.watched_effects).insert(slot);
    }

    /// Whether the effect at `slot` is watched, and no command has replaced it since. A replacement in a
    /// preview counts once the preview is committed.
    pub fn watches_effect(&self, slot: &EffectSlot) -> bool {
        self.watched_effects.contains(slot)
    }

    /// Stops watching the effects at the places that `keep` turns down.
    pub fn retain_watched_effects(&mut self, keep: impl Fn(&EffectSlot) -> bool) {
        if !self.watched_effects.iter().all(&keep) {
            Arc::make_mut(&mut self.watched_effects).retain(keep);
        }
    }

    /// Stops watching the effects at `slots`, which were replaced.
    pub(crate) fn unwatch_effects(&mut self, slots: &[EffectSlot]) {
        if !slots.is_empty() {
            let watched = Arc::make_mut(&mut self.watched_effects);
            for slot in slots {
                watched.remove(slot);
            }
        }
    }

    fn effect_in(&self, slot: &EffectSlot) -> Option<&Effect> {
        effect_at(&self.docs.iter().find(|st| st.uid == slot.0)?.doc, slot)
    }

    /// What [`Session::note_replaced_effects`] compares with after `command` ran.
    pub(crate) fn watch_command(&self, command: &str) -> CommandWatch {
        let slots = self.watched_effects.iter().filter(|_| replaces_effects(command));
        let effects = slots.filter_map(|slot| Some((*slot, self.effect_in(slot)?.clone()))).collect();
        CommandWatch { watched: self.watched_effects.clone(), effects }
    }

    /// Stops watching the effects that the command which just ran replaced. In a preview, that waits for the
    /// commit. A command whose edits were not `kept` replaced none, nor did its steps.
    pub(crate) fn note_replaced_effects(&mut self, watch: CommandWatch, kept: bool) {
        if !kept {
            self.watched_effects = watch.watched;
            self.preview_replaced_effects.clear();
            return;
        }
        let replaced = watch.effects.into_iter().filter(|(slot, effect)| self.effect_in(slot) != Some(effect));
        let replaced: Vec<EffectSlot> = replaced.map(|(slot, _)| slot).collect();
        if self.previewing {
            self.preview_replaced_effects.extend(replaced);
        } else if self.depth == 0 && self.in_interaction() {
            // A command that runs beside a preview is dropped with it.
            if let Some(it) = self.active_mut().and_then(|st| st.interaction.as_mut()) {
                it.replaced_effects.extend(replaced);
            }
        } else {
            self.unwatch_effects(&replaced);
        }
    }
}
