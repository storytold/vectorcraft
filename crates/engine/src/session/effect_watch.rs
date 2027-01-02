//! The places of effects that a frontend keeps something for, as the 3D and Materials panel keeps the settings
//! of each object type, and whether a command put another effect there.

use std::cell::LazyCell;
use std::collections::HashMap;
use std::sync::Arc;

use vectorcraft_doc::{Document, Effect, Node, NodeId};

use crate::{DocState, HistoryEntry, Session, UndoGroup};

/// The place of an effect: the document's [`crate::DocState::uid`], the object's id, the row of its appearance
/// (`None`: the object's own effects) and the index in that row's list.
pub type EffectSlot = (u64, u64, Option<usize>, usize);

/// Names one watched effect ([`Session::watch_effect`]). An effect that takes its place gets another one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EffectWatch(u64);

/// The effect at `slot` in `doc`, the slot's document.
pub fn effect_at<'d>(doc: &'d Document, &(_, id, item, index): &EffectSlot) -> Option<&'d Effect> {
    effect_on(doc.node(NodeId(id))?, item, index)
}

/// The effect at `index` in the list of row `item` of the appearance of `n`, or in the object's own list.
fn effect_on(n: &Node, item: Option<usize>, index: usize) -> Option<&Effect> {
    match item {
        None => n.appearance.effects.get(index),
        Some(row) => n.appearance.items.get(row)?.effects().get(index),
    }
}

/// The effects of `n`, an object of document `uid`, each with its place.
fn effects_of(uid: u64, n: &Node) -> impl Iterator<Item = (EffectSlot, &Effect)> {
    let own = std::iter::once((None, &n.appearance.effects));
    let rows = n.appearance.items.iter().enumerate().map(|(row, item)| (Some(row), item.effects()));
    own.chain(rows).flat_map(move |(item, effects)| effects.iter().enumerate().map(move |(index, effect)| ((uid, n.id.0, item, index), effect)))
}

/// The places in document `uid` that held an effect in `before` and hold another one, or none, in `now`. Objects that
/// the two share are passed over.
fn changed_effects(uid: u64, before: &Document, now: &Document) -> Vec<EffectSlot> {
    fn children(n: &Node) -> &[Arc<Node>] {
        n.children().map_or(&[][..], Vec::as_slice)
    }
    let by_id = LazyCell::new(|| {
        let mut nodes = HashMap::new();
        now.walk(|n| {
            nodes.entry(n.id).or_insert(n);
        });
        nodes
    });
    let mut changed = vec![];
    let mut left = vec![(&before.layers[..], &now.layers[..])];
    while let Some((olds, news)) = left.pop() {
        for (i, old) in olds.iter().enumerate() {
            // Most objects are still at the same place among the objects beside them.
            let new = news.get(i).map(|new| &**new).filter(|new| new.id == old.id).or_else(|| by_id.get(&old.id).copied());
            if new.is_some_and(|new| std::ptr::eq(&**old, new)) {
                continue;
            }
            let replaced =
                effects_of(uid, old).filter(|((_, _, item, index), effect)| new.and_then(|n| effect_on(n, *item, *index)) != Some(*effect));
            changed.extend(replaced.map(|(slot, _)| slot));
            left.push((children(old), new.map_or(&[][..], children)));
        }
    }
    changed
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
            | "file.newProfiles.applyDefaults"
    )
}

/// What a command that runs found before it.
pub(crate) struct CommandWatch {
    /// The active document, by its [`crate::DocState::uid`], when the command can replace an effect.
    before: Option<(u64, Arc<Document>)>,
    /// How many places [`Session::replaced_effects`] held.
    replaced: usize,
    /// The newest undo step of each document ([`crate::HistoryEntry::serial`]), for a command that is no step of
    /// another one.
    steps: Vec<(u64, Option<u64>)>,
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

    /// Stops watching the effects at `slots`, which an edit that began with the newest undo steps `steps` replaced.
    /// The edit's own undo step keeps the places ([`Session::made_step`]). An edit that made none leaves the older
    /// steps as they are.
    pub(crate) fn unwatch_effects(&mut self, slots: &[EffectSlot], steps: &[(u64, Option<u64>)]) {
        self.end_effect_watches(slots);
        for slot in slots {
            if !self.made_step(slot.0, steps) {
                continue;
            }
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

    /// Notes that the running command gave objects `ids` of the active document a whole appearance in place of
    /// their own, whose effects can be equal to the ones it replaced.
    pub(crate) fn note_replaced_looks(&mut self, ids: &[NodeId]) {
        let Some(st) = self.active() else { return };
        let equal = ids.iter().filter_map(|id| st.doc.node(*id)).flat_map(|n| effects_of(st.uid, n)).map(|(slot, _)| slot);
        let watched = self.watched_effects.keys().filter(|slot| slot.0 == st.uid && ids.contains(&NodeId(slot.1)));
        let slots: Vec<EffectSlot> = equal.chain(watched.copied()).collect();
        self.replaced_effects.extend(slots);
    }

    /// What [`Session::note_replaced_effects`] compares with after `command` ran.
    pub(crate) fn watch_command(&self, command: &str) -> CommandWatch {
        let before = self.active().filter(|_| replaces_effects(command)).map(|st| (st.uid, st.doc.clone()));
        let newest = |st: &DocState| (st.uid, st.history.undo.last().map(HistoryEntry::serial));
        let steps = if self.depth == 0 { self.docs.iter().map(newest).collect() } else { vec![] };
        CommandWatch { before, replaced: self.replaced_effects.len(), steps }
    }

    /// Whether the command that began with the newest undo steps `steps` made one in document `uid`, or ran in an undo
    /// group that has one.
    fn made_step(&self, uid: u64, steps: &[(u64, Option<u64>)]) -> bool {
        let Some(st) = self.docs.iter().find(|st| st.uid == uid) else { return false };
        let before = steps.iter().find(|(doc, _)| *doc == uid).and_then(|(_, step)| *step);
        // Each step made gets a higher number, while Undo leaves an older step as the newest one.
        st.history.undo.last().map(HistoryEntry::serial) > before || st.undo_group.as_ref().is_some_and(|g| g.has_undo_step(&st.history))
    }

    /// Notes the effects that the command which just ran replaced, watched or not, and stops watching them when it
    /// is not a step of another command. In a preview, and for a command that runs beside one, that waits for the
    /// commit. A command whose edits were not `kept` replaced none, nor did its steps.
    pub(crate) fn note_replaced_effects(&mut self, watch: CommandWatch, kept: bool) {
        if !kept {
            self.replaced_effects.truncate(watch.replaced);
            return;
        }
        if let Some((uid, before)) = watch.before
            && let Some(now) = self.docs.iter().find(|st| st.uid == uid).map(|st| st.doc.clone())
        {
            if Arc::ptr_eq(&before, &now) {
                // The command changed nothing, and an effect that is not watched is noted only for an undo step.
                let noted = self.replaced_effects.split_off(watch.replaced.min(self.replaced_effects.len()));
                self.replaced_effects.extend(noted.into_iter().filter(|slot| self.watched_effects.contains_key(slot)));
            } else {
                self.replaced_effects.extend(changed_effects(uid, &before, &now));
            }
        }
        if self.previewing || self.depth > 0 {
            return;
        }
        let replaced = std::mem::take(&mut self.replaced_effects);
        if let Some(it) = self.active_mut().and_then(|st| st.interaction.as_mut()) {
            it.replaced_effects.extend(replaced);
        } else {
            self.unwatch_effects(&replaced, &watch.steps);
        }
    }
}
