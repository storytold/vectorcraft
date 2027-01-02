use std::collections::HashSet;

use crate::command_sets::ends_undo_group;
use crate::history::RepeatBaseline;
use crate::interaction::{BatchUndoStep, ExplicitUndoGroup, HistoryMove, JoinedScope, MovedState, NewTypeStart, RememberedPaints, new_step_id};
use crate::{BatchStepGroups, History, HistoryEntry, swatch_state::Delivery};

use super::{Arc, BatchSteps, Document, Selection, Session, UndoGroup, UndoScope, Value, cmd, deselect_hidden};

impl UndoGroup {
    /// The redo steps set aside while this group is open.
    pub(crate) fn saved_redo(&self) -> impl Iterator<Item = &HistoryEntry> {
        self.redo.iter().chain(&self.earlier_redo)
    }

    pub(crate) fn has_undo_step(&self, history: &History) -> bool {
        self.first.as_ref().is_some_and(|first| history.undo.last().is_some_and(|e| Arc::ptr_eq(&e.doc, first)))
    }

    pub(crate) fn keeps_history_move(&self, id: &str, history: &History) -> bool {
        match id {
            "edit.undo" => history.redo.last().is_some_and(|e| !e.group_redo),
            "edit.redo" => !self.has_undo_step(history),
            _ => false,
        }
    }
}

/// The selection that playback reaches from `selection` through `moves`
/// ([`UndoGroup::moved_states`]) once the journal drops the selections made between them. Undo and
/// Redo keep the selection they leave for the way back, so the steps of `history` that `moves` went
/// through get the one playback gives them.
fn play_back_selections(mut selection: Selection, moves: &[MovedState], history: &mut History) -> Selection {
    let (mut undo, mut redo) = (vec![], vec![]);
    for m in moves {
        let (from, to) = if m.undone { (&mut undo, &mut redo) } else { (&mut redo, &mut undo) };
        let next = from.pop().unwrap_or_else(|| m.selection.clone());
        to.push(std::mem::replace(&mut selection, next));
    }
    for (kept, steps) in [(undo, &mut history.undo), (redo, &mut history.redo)] {
        for (kept, step) in kept.into_iter().rev().zip(steps.iter_mut().rev().filter(|e| !e.group_redo)) {
            step.selection = Arc::new(kept);
        }
    }
    selection
}

impl Session {
    // ---------- undo groups (scrubbed numeric fields) ----------

    /// Open an undo group in the active document: until [`Session::end_undo_group`], the edits
    /// made there (commands, committed interactions) are one undo step. A scrubbed numeric field
    /// applies each value it passes as its own command, as a typed value is applied; the drag is
    /// one step. Its paints and default-paint marks are captured when the group begins; art marks accompany the first edit.
    pub fn begin_undo_group(&mut self) {
        self.begin_named_undo_group(None);
    }

    /// [`Session::begin_undo_group`] with the undo step named `label` (else after its first edit).
    pub fn begin_named_undo_group(&mut self, label: Option<String>) {
        self.open_undo_group(label, false);
    }

    /// Open an undo group in the active document for the group that `edit.undoGroup.begin` began, when one is begun.
    pub(crate) fn open_explicit_undo_group(&mut self) {
        self.forget_unused_undo_group();
        if let Some(ExplicitUndoGroup { label, .. }) = self.explicit_undo_group.clone() {
            self.open_undo_group(label, true);
        }
    }

    /// The group that `edit.undoGroup.begin` began. One that was begun beside a step ([`ExplicitUndoGroup::beside`]) counts
    /// from the first document that opens in it, also after that document closed, as any other group does.
    pub(crate) fn begun_undo_group(&self) -> Option<&ExplicitUndoGroup> {
        let opened = || self.docs.iter().any(|st| st.undo_group.as_ref().is_some_and(|group| group.explicit));
        self.explicit_undo_group.as_ref().filter(|begun| begun.beside.is_none() || begun.recorded || opened())
    }

    /// Forgets the group that was begun beside a step ([`ExplicitUndoGroup::beside`]) when that step is over and no document
    /// has opened in the group.
    pub(crate) fn forget_unused_undo_group(&mut self) {
        if !self.begun_undo_group_is_open() {
            self.explicit_undo_group = None;
        }
    }

    /// Whether a group is begun that still takes edits or documents. One that was begun beside a step
    /// ([`ExplicitUndoGroup::beside`]) is over with that step when no document has opened in it.
    fn begun_undo_group_is_open(&self) -> bool {
        let beside = self.explicit_undo_group.as_ref().and_then(|begun| begun.beside);
        self.begun_undo_group().is_some() || beside.is_some_and(|step| self.step_is_open(step))
    }

    /// The indexes of the open documents that the group of `edit.undoGroup.begin` holds.
    pub(crate) fn begun_undo_group_documents(&self) -> Vec<usize> {
        let held = self.docs.iter().enumerate().filter(|(_, st)| st.undo_group.as_ref().is_some_and(|group| group.explicit));
        held.map(|(index, _)| index).collect()
    }

    /// Records the documents held by a group begun beside a step after the first command that opens any of them.
    /// Playback opens the group in later documents as they open.
    pub(super) fn journal_begin_beside_step(&mut self) {
        if self.explicit_undo_group.as_ref().is_none_or(|begun| begun.recorded) {
            return;
        }
        let documents = self.begun_undo_group_documents();
        let Some(begun) = self.explicit_undo_group.as_mut().filter(|_| !documents.is_empty()) else { return };
        begun.recorded = true;
        let names = [("label", &begun.label), ("owner", &begun.owner)];
        let mut params: serde_json::Map<_, _> =
            names.into_iter().filter_map(|(key, name)| Some((key.to_owned(), Value::from(name.clone()?)))).collect();
        params.insert("documents".to_owned(), serde_json::json!(documents));
        self.journal.push(("edit.undoGroup.begin".to_owned(), Value::Object(params)));
    }

    /// Open an undo group in the active document, unless one is open there. Its undo step is named `label`, and
    /// `explicit` is its [`UndoGroup::explicit`].
    fn open_undo_group(&mut self, label: Option<String>, explicit: bool) {
        let start = self.journal.len();
        let paint = self.paint.clone();
        let gradient_marks = self.gradient_marks();
        let new_type = self.active().map(|st| NewTypeStart::of(st, self.held_interaction.as_deref()));
        if let Some(new_type) = new_type
            && let Some(st) = self.active_mut()
            && st.undo_group.is_none()
        {
            let isolation = st.isolation;
            let isolation_changes = st.isolation_changes;
            let transform_again = RepeatBaseline::capture(st);
            st.undo_group = Some(UndoGroup {
                id: new_step_id(),
                explicit,
                start,
                first: None,
                redo: vec![],
                earlier_redo: vec![],
                symbol_edit_return: st.history.symbol_edit_return.clone(),
                undone_target: None,
                reselect_changed: false,
                journal: vec![],
                steps: vec![],
                history_moves: vec![],
                joined_scopes: vec![],
                moved_states: vec![],
                label,
                paint,
                gradient_marks,
                isolation,
                isolation_changes,
                transform_again,
                new_type,
            });
        }
    }

    /// Between `edit.undoGroup.begin` and `edit.undoGroup.end`, open an undo group with the begun
    /// group's name in each document that the top-level command just run opened or created (its
    /// [`DocState::uid`] is not in `open`). The group takes the edits after that command: the
    /// command's own edits there stay its undo step, and a canceled group keeps them, as the journal
    /// entry that made the document stays. A replayed begin passes the uids of the documents outside
    /// its recorded group as `open`. Paints and gradient marks are captured when each group opens.
    pub(crate) fn open_undo_groups_in_new_documents(&mut self, open: &[u64]) {
        self.forget_unused_undo_group();
        let Some(ExplicitUndoGroup { label, .. }) = &self.explicit_undo_group else { return };
        let start = self.journal.len();
        let paint = self.paint.clone();
        let gradient_marks = self.gradient_marks();
        for st in &mut self.docs {
            if !open.contains(&st.uid) && st.undo_group.is_none() {
                let isolation = st.isolation;
                let isolation_changes = st.isolation_changes;
                let transform_again = RepeatBaseline::capture(st);
                let new_type = NewTypeStart::of(st, self.held_interaction.as_deref());
                st.undo_group = Some(UndoGroup {
                    id: new_step_id(),
                    explicit: true,
                    start,
                    first: None,
                    redo: vec![],
                    earlier_redo: vec![],
                    symbol_edit_return: st.history.symbol_edit_return.clone(),
                    undone_target: None,
                    reselect_changed: false,
                    journal: vec![],
                    steps: vec![],
                    history_moves: vec![],
                    joined_scopes: vec![],
                    moved_states: vec![],
                    label: label.clone(),
                    paint: paint.clone(),
                    gradient_marks,
                    isolation,
                    isolation_changes,
                    transform_again,
                    new_type,
                });
            }
        }
    }

    /// The owner of the open undo group that `edit.undoGroup.begin` began; `None` when none is open or its begin named no
    /// owner.
    pub fn undo_group_owner(&self) -> Option<&str> {
        self.begun_undo_group()?.owner.as_deref()
    }

    /// Whether the undo group or the step with the number `number` ([`crate::interaction::new_step_id`]) is still open, in
    /// whichever document: the group that `edit.undoGroup.begin` began, another undo group of a document, or an
    /// interaction, also one that is set aside while a command runs.
    pub(crate) fn step_is_open(&self, number: u64) -> bool {
        self.explicit_undo_group.as_ref().is_some_and(|group| group.id == number) && self.begun_undo_group_is_open()
            || self.held_interaction.as_ref().is_some_and(|held| held.interaction.id == number)
            || self
                .docs
                .iter()
                .any(|st| st.undo_group.as_ref().is_some_and(|group| group.id == number) || st.interaction.as_ref().is_some_and(|it| it.id == number))
    }

    /// The numbers of the undo groups that [`Session::end_undo_group`] closes, as [`Session::step_is_open`] takes them: that of
    /// the group that `edit.undoGroup.begin` began, which is one in all its documents, also when none has opened in it yet,
    /// and those of the other groups.
    pub(crate) fn undo_group_numbers(&self) -> Vec<u64> {
        let begun = self.explicit_undo_group.as_ref().filter(|_| self.begun_undo_group_is_open()).map(|begun| begun.id);
        let others = self.docs.iter().filter_map(|st| st.undo_group.as_ref()).filter(|group| !group.explicit).map(|group| group.id);
        begun.into_iter().chain(others).collect()
    }

    /// Whether a scope ([`Session::begin_undo_scope`]) is open in the undo group that `edit.undoGroup.begin` began, such as
    /// that of a value the user drags. Once the group ends, canceling the scope takes nothing back.
    pub fn undo_group_holds_scope(&self) -> bool {
        self.docs.iter().filter_map(|st| st.undo_group.as_ref()).any(|group| group.explicit && !group.joined_scopes.is_empty())
    }

    /// The documents with an undo group open ([`DocState::uid`]), each with the document it holds.
    pub(super) fn undo_group_docs(&self) -> Vec<(u64, *const Document)> {
        self.docs.iter().filter(|st| st.undo_group.is_some()).map(|st| (st.uid, Arc::as_ptr(&st.doc))).collect()
    }

    /// Note the journal entries from number `from` on in the undo groups they belong to: the group of
    /// each document in `grouped` ([`Session::undo_group_docs`] before the entries) that they changed,
    /// each group they opened and edited, and the group of the document with [`DocState::uid`] `doc`
    /// when they started in it and it is still the active one. A cancel drops them. The last entry of a command that changed the
    /// active document keeps the index of the document it left active. A `command.batch` entry also
    /// keeps, in each group, the steps that belong to it ([`Session::batch_steps`]), including
    /// selections in documents the batch left. The end of an undo group belongs to no group
    /// ([`ends_undo_group`]).
    pub(super) fn journal_in_undo_groups(&mut self, doc: Option<u64>, grouped: &[(u64, *const Document)], from: usize) {
        let to = self.journal.len();
        let active = self.active().map(|d| d.uid);
        let switched = if active == doc { None } else { self.active };
        let last = self.journal.since(from).last();
        let ends_group = last.is_some_and(|(id, _)| ends_undo_group(id));
        let batch = self.batch_steps.take().filter(|_| last.is_some_and(|(id, _)| id == "command.batch"));
        for st in &mut self.docs {
            let Some(g) = &mut st.undo_group else { continue };
            let started = doc == Some(st.uid) && active == doc;
            // A group the entries opened has an edit of theirs once it has a first edit.
            let edited = match grouped.iter().find(|&&(uid, _)| uid == st.uid) {
                Some(&(_, d)) => !std::ptr::eq(d, Arc::as_ptr(&st.doc)),
                None => g.first.is_some(),
            };
            let owns_command = started || edited;
            let own_steps = batch.as_ref().map(|steps| {
                steps
                    .iter()
                    .enumerate()
                    .filter_map(|(i, step)| match step {
                        BatchStepGroups::Command { documents, switched, .. } if owns_command && documents.contains(&st.uid) => {
                            Some((i, BatchUndoStep::Command(*switched)))
                        }
                        BatchStepGroups::Selection(Some(uid)) if *uid == st.uid => Some((i, BatchUndoStep::Selection)),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            });
            if owns_command || own_steps.as_ref().is_some_and(|steps| !steps.is_empty()) {
                // A group that only owns selection steps takes just the batch entry.
                let from = if owns_command { from } else { to - 1 };
                // A committed interaction inside the command noted its entry already.
                let noted = g.journal.partition_point(|&(n, _)| n < from);
                g.journal.truncate(noted);
                let keep_last = started && last.is_some_and(|(id, _)| g.keeps_history_move(id, &st.history));
                let end = if keep_last || ends_group { to - 1 } else { to };
                g.journal.extend((from..end).map(|n| (n, switched.filter(|_| n + 1 == to))));
                g.steps.retain(|&(n, _)| n < from);
                if let Some(steps) = own_steps {
                    g.steps.push((to - 1, steps));
                }
                if keep_last {
                    g.history_moves.push(HistoryMove { entry: to - 1, switched: None, step: None });
                }
            }
            for (i, step) in batch.iter().flatten().enumerate() {
                if matches!(step, BatchStepGroups::Command { history_move: Some(uid), .. } if *uid == st.uid) {
                    g.history_moves.push(HistoryMove { entry: to - 1, switched, step: Some(i) });
                }
            }
        }
    }

    /// Open an undo group that continues the active document's newest undo step: until
    /// [`Session::end_extended_undo_step`], edits add to it instead of recording a step of their own. For
    /// a caller that makes many edits over time as one step (a running script) and knows nothing
    /// else changed the document since its last one. Without an undo step, or while another group
    /// is open, it does nothing and edits record as usual. Returns whether it opened the group.
    pub fn extend_newest_undo_step(&mut self) -> bool {
        let (start, paint, gradient_marks) = (self.journal.len(), self.paint.clone(), self.gradient_marks());
        let new_type = self.active().map(|st| NewTypeStart::of(st, self.held_interaction.as_deref()));
        let (Some(new_type), Some(st)) = (new_type, self.active_mut().filter(|st| st.undo_group.is_none())) else {
            return false;
        };
        let transform_again = RepeatBaseline::capture(st);
        let Some(newest) = st.history.undo.last() else {
            return false;
        };
        // The paints from before the step's first command: a colour-mode step kept them.
        let paint = newest.color_mode_paints.as_ref().map_or(paint, |(before, _)| before.clone());
        st.undo_group = Some(UndoGroup {
            id: new_step_id(),
            explicit: false,
            start,
            first: Some(newest.doc.clone()),
            redo: vec![],
            earlier_redo: vec![],
            symbol_edit_return: st.history.symbol_edit_return.clone(),
            undone_target: None,
            reselect_changed: false,
            journal: vec![],
            steps: vec![],
            history_moves: vec![],
            joined_scopes: vec![],
            moved_states: vec![],
            label: Some(newest.label.clone()),
            paint,
            gradient_marks: newest.gradient_marks.unwrap_or(gradient_marks),
            isolation: st.isolation,
            isolation_changes: st.isolation_changes,
            transform_again,
            new_type,
        });
        true
    }

    /// Close the group [`Session::extend_newest_undo_step`] opened, leaving other documents' groups
    /// and one begun with `edit.undoGroup.begin` open.
    pub fn end_extended_undo_step(&mut self) {
        if let Some(uid) = self.active().map(|st| st.uid) {
            self.close_undo_groups(false, &[uid], None);
        }
    }

    /// Close the open undo groups: their edits stay one undo step or, `cancel`led (Escape), are
    /// undone and dropped from the journal. A group begun with `edit.undoGroup.begin` ends too, so
    /// documents opened after this open no undo group.
    pub fn end_undo_group(&mut self, cancel: bool) {
        self.explicit_undo_group = None;
        let documents: Vec<u64> = self.docs.iter().filter(|st| st.undo_group.is_some()).map(|st| st.uid).collect();
        self.close_undo_groups(cancel, &documents, None);
    }

    /// End the group begun with `edit.undoGroup.begin` as [`Session::end_undo_group`] does. The groups that something
    /// else opened, such as a number that the user drags, stay open.
    pub(crate) fn end_explicit_undo_group(&mut self, cancel: bool) {
        self.explicit_undo_group = None;
        let explicit = self.docs.iter().filter(|st| st.undo_group.as_ref().is_some_and(|group| group.explicit));
        let documents: Vec<u64> = explicit.map(|st| st.uid).collect();
        self.close_undo_groups(cancel, &documents, None);
    }

    /// [`Session::end_undo_group`] without ending a group begun with `edit.undoGroup.begin`, for the
    /// `documents` ([`DocState::uid`]) alone. The groups that stay open follow the
    /// journal entries and batch steps of theirs that a cancel renumbers. A cancel restores gradient marks with their
    /// document and keeps other documents' default-paint marks only when their fill or stroke stays unchanged.
    /// It puts back the character settings for new type also when the group has no undo step.
    fn close_undo_groups(&mut self, cancel: bool, documents: &[u64], scope_item: Option<Option<crate::cmd::appearance::ActiveItem>>) {
        let documents: HashSet<u64> = documents.iter().copied().collect();
        if cancel {
            cmd::repeater::last::refresh(self);
            let canceled = self.docs.iter().filter(|st| documents.contains(&st.uid));
            let settings: Vec<_> = canceled.filter_map(|st| Some((st.uid, st.undo_group.as_ref()?.new_type.clone()))).collect();
            for (uid, start) in settings {
                self.restore_new_type_attrs(uid, 0, &start);
            }
        }
        let mut journal: Vec<(usize, Option<usize>)> = vec![];
        let mut steps: Vec<BatchSteps> = vec![];
        // The selected gradient stops, midpoints and freeform points and the paints each canceled group began with.
        let mut marks = vec![];
        let mut kept = self.gradient_marks();
        let paint_before = self.paint.clone();
        let mut paints_restored = false;
        let tool_paints = self.tool_paints(false) || self.tool_paints(true);
        let new_art_basic = self.prefs.new_art_basic;
        let mut swatches_restored = vec![];
        let active = self.active().map(|st| st.uid);
        let mut restored_item = None;
        let held = self.held_interaction.as_ref().map(|h| h.uid);
        let mut held_first = None;
        for st in &mut self.docs {
            if !documents.contains(&st.uid) {
                continue;
            }
            let Some(mut g) = st.undo_group.take() else { continue };
            let group_step = g.has_undo_step(&st.history);
            // The journal drops the canceled group's entries.
            let dropped = cancel && (group_step || st.history.redo.iter().chain(&g.redo).any(|e| e.group_redo));
            if cancel {
                if dropped {
                    if held == Some(st.uid) {
                        held_first = g.journal.iter().map(|&(n, _)| n).min();
                    }
                    journal.extend(g.journal);
                    steps.extend(g.steps);
                }
                st.history.redo.retain(|e| !e.group_redo);
                g.earlier_redo.extend(g.redo.into_iter().filter(|e| !e.group_redo));
                if !g.earlier_redo.is_empty() {
                    let mut seen: HashSet<_> = st.history.redo.iter().map(HistoryEntry::serial).collect();
                    g.earlier_redo.retain(|e| seen.insert(e.serial()));
                    g.earlier_redo.append(&mut st.history.redo);
                    st.history.redo = g.earlier_redo;
                }
            } else {
                for step in &mut st.history.redo {
                    step.group_redo = false;
                }
            }
            // Redo of a group that changed document color mode restores the new-art colors the
            // whole group left, not the ones right after the conversion.
            if !cancel
                && let Some(first) = &g.first
                && let Some(e) = st.history.undo.last_mut().filter(|e| Arc::ptr_eq(&e.doc, first))
                && let Some((_, after)) = &mut e.color_mode_paints
            {
                after.clone_from(&self.paint);
                e.recost_paints();
                st.trim_history();
            }
            // Only while the group's step is still the newest one.
            if cancel
                && group_step
                && let Some(e) = st.history.undo.pop()
            {
                if active == Some(st.uid)
                    && e.appearance_item_changed
                    && let Some(item) = e.appearance_item
                {
                    restored_item = Some(scope_item.clone().unwrap_or(item));
                }
                kept = kept.without_art_in(st.uid);
                let canceled_paint = st.interaction.as_ref().and_then(|it| it.canceled_paint(tool_paints, new_art_basic));
                if let Some(m) = e.gradient_marks {
                    // Restoring tentative defaults also restores their saved stop and midpoint marks.
                    marks.push((st.uid, m, g.paint, canceled_paint.is_some() || e.color_mode_paints.is_some()));
                }
                if let Some(paint) = canceled_paint {
                    self.paint = paint;
                    paints_restored = true;
                }
                if let Some((before, _)) = e.color_mode_paints {
                    self.paint = before;
                    paints_restored = true;
                }
                let undone = std::mem::replace(&mut st.doc, e.doc);
                // The restored document no longer belongs to the open preview's snapshot.
                // Discard it so a later update, cancel or commit cannot resurrect the canceled group.
                if active == Some(st.uid)
                    && let Some(changed) = st.interaction.as_mut().and_then(|it| it.active_appearance_item.take())
                    && self.active_appearance_item == changed.after
                {
                    self.active_appearance_item = changed.before;
                }
                if let Some(it) = st.discard_interaction() {
                    self.caps_lock = it.caps_lock.unwrap_or(self.caps_lock);
                    self.pending_paint = None;
                    st.new_type_attrs.clone_from(&g.new_type.chosen);
                }
                st.selection = Arc::unwrap_or_clone(e.selection);
                st.selections = st.selections.wrapping_add(1);
                deselect_hidden(&self.menu, &st.doc, &mut st.selection);
                st.restore_isolation(g.isolation, &undone, g.isolation_changes);
                st.sync_new_art();
                cmd::globaledit::follow_history(st);
                st.drop_stale_variables_highlight();
                st.note_history_restore(undone.peek_next_id());
                swatches_restored.push((st.uid, e.swatch_edits));
                st.revision += 1;
            }
            if cancel {
                st.history.restore_symbol_edit_return(g.symbol_edit_return);
                restore_reselect_target(st, g.undone_target, g.reselect_changed);
                // Restore the repeat state that playback reaches with the group's entries removed,
                // even if Undo has already taken the group's step back.
                if dropped {
                    g.transform_again.restore(st);
                }
            }
            // What only the group could give back is out of reach now.
            st.prune_bookmarks();
        }
        for (uid, edits) in swatches_restored {
            self.deliver_swatch_changes(uid, &edits, Delivery::Undo);
        }
        let restore_gradient_row = restored_item.is_none();
        if let Some(item) = restored_item {
            self.restore_appearance_item(item);
        }
        // Clear current marks on all restored art and on changed default paints before applying any saved marks.
        if paints_restored {
            kept = kept.matching_defaults(&paint_before, &self.paint);
        }
        self.put_gradient_marks(kept);
        for (uid, m, paint, group_paints_restored) in marks {
            let m = if group_paints_restored { m.matching_defaults(&paint, &self.paint) } else { m };
            self.apply_restored_gradient_marks(uid, m, group_paints_restored, restore_gradient_row);
        }
        self.remove_undo_group_journal(journal, &steps, held_first);
        // The shared budget, which waits while an undo group is open, applies again once none is.
        if self.depth == 0 {
            self.trim_histories();
        }
        // A canceled group's Assign Profile is undone with it.
        if cancel {
            self.sync_front_profiles();
        }
    }

    /// Remove canceled entries and steps, keeping the parts of shared batches that still ran. `held_first` is the first
    /// canceled entry of the document of the interaction set aside for the command that cancels the groups.
    fn remove_undo_group_journal(&mut self, mut journal: Vec<(usize, Option<usize>)>, steps: &[BatchSteps], held_first: Option<usize>) {
        // A batch that fails after this step brings the groups back, with their entries.
        if !journal.is_empty()
            && let Some(stash) = &mut self.batch_stash
        {
            stash.journal.get_or_insert_with(|| self.journal.clone());
        }
        // A batch that edited two of the documents is in both groups.
        journal.sort_unstable();
        journal.dedup_by_key(|&mut (n, _)| n);
        // A batch with steps outside the canceled groups keeps those steps.
        let mut live_undo: Vec<(usize, crate::journal::LiveTakeBack)> = Vec::new();
        let mut rewritten: Vec<(usize, Vec<Option<usize>>)> = vec![];
        journal.retain(|&(n, _)| match self.keep_batch_steps(n, steps, &mut live_undo) {
            Some(kept) => {
                rewritten.push((n, kept));
                false
            }
            None => true,
        });
        // An entry that changed the active document becomes that change, so the entries after it run
        // in the same document when the journal is replayed.
        for &(n, index) in &journal {
            if let Some(index) = index {
                if let Some(tb) = self.journal.take_live(n) {
                    live_undo.push((n, tb));
                }
                self.journal.replace(n, ("document.activate".to_string(), serde_json::json!({ "index": index })));
            }
        }
        let gone: Vec<usize> = journal.into_iter().filter(|(_, index)| index.is_none()).map(|(n, _)| n).collect();
        for &n in &gone {
            if let Some(tb) = self.journal.take_live(n) {
                live_undo.push((n, tb));
            }
        }
        // Undo canceled, replaced and rewritten Action Studio entries newest first, matching `take_back_journaled`.
        live_undo.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
        for (_, tb) in live_undo {
            if let Some(st) = self.docs.iter_mut().find(|st| st.uid == tb.doc_uid && st.reverts == tb.reverts) {
                tb.undo(st);
            }
        }
        let below = |n: usize| gone.partition_point(|&m| m < n);
        // The preview of an interaction set aside for the command that cancels the groups acted on what its document's
        // removed, replaced or rewritten entries made, so its entry is left out of the journal. Entries of other
        // documents taken out before it only move it.
        if let Some(held) = &mut self.held_interaction
            && let Some(start) = held.journal_start
        {
            held.journal_start = if held_first.is_some_and(|n| n < start) { None } else { Some(start - below(start)) };
        }
        self.journal.remove(&gone);
        for g in self.docs.iter_mut().filter_map(|st| st.undo_group.as_mut()) {
            g.start -= below(g.start);
            for scope in &mut g.joined_scopes {
                scope.journal -= below(scope.journal);
            }
            g.journal.retain(|(n, _)| gone.binary_search(n).is_err());
            for (n, _) in &mut g.journal {
                *n -= below(*n);
            }
            g.steps.retain(|(n, _)| gone.binary_search(n).is_err());
            for (n, own) in &mut g.steps {
                if let Some((_, kept)) = rewritten.iter().find(|(r, _)| r == n) {
                    own.retain_mut(|(i, _)| kept.get(*i).copied().flatten().map(|k| *i = k).is_some());
                }
                *n -= below(*n);
            }
            g.history_moves.retain_mut(|m| {
                if gone.binary_search(&m.entry).is_ok() {
                    return false;
                }
                if let Some(step) = m.step
                    && let Some((_, kept)) = rewritten.iter().find(|(r, _)| *r == m.entry)
                {
                    m.step = kept.get(step).copied().flatten();
                    if m.step.is_none() {
                        return false;
                    }
                }
                m.entry -= below(m.entry);
                true
            });
        }
    }

    /// Rewrite a `command.batch` journal entry `n` without the `steps` noted in canceled undo
    /// groups. Keep the batch if steps besides activations survive, or if only selection
    /// steps were removed and at least one step survives. A noted step that changed the
    /// active document becomes that switch. Return each step's number in the rewritten commands,
    /// or `None` for a removed step. An empty batch is dropped as a whole.
    fn keep_batch_steps(
        &mut self,
        n: usize,
        steps: &[BatchSteps],
        live_undo: &mut Vec<(usize, crate::journal::LiveTakeBack)>,
    ) -> Option<Vec<Option<usize>>> {
        let noted: Vec<_> = steps.iter().filter(|(e, _)| *e == n).flat_map(|(_, s)| s.iter().copied()).collect();
        let (id, entry) = self.journal.get(n).filter(|(id, _)| id == "command.batch" && steps.iter().any(|(e, _)| *e == n))?;
        let commands = entry.get("commands").and_then(Value::as_array)?;
        let kept = |i: usize| !noted.iter().any(|&(s, _)| s == i);
        let activate = |c: &Value| c.get("command").and_then(Value::as_str) == Some("document.activate");
        let only_selections = !noted.is_empty() && noted.iter().all(|(_, step)| matches!(step, BatchUndoStep::Selection));
        if !only_selections && commands.iter().enumerate().all(|(i, c)| !kept(i) || activate(c)) {
            return None;
        }
        let (mut rewritten, mut numbers) = (Vec::with_capacity(commands.len()), Vec::with_capacity(commands.len()));
        for (i, c) in commands.iter().enumerate() {
            if kept(i) {
                numbers.push(Some(rewritten.len()));
                rewritten.push(c.clone());
            } else {
                numbers.push(None);
                if let Some((_, BatchUndoStep::Command(Some(index)))) = noted.iter().find(|&&(s, _)| s == i) {
                    rewritten.push(serde_json::json!({ "command": "document.activate", "params": { "index": index } }));
                }
            }
        }
        if rewritten.is_empty() {
            return None;
        }
        let (id, mut entry) = (id.clone(), entry.clone());
        if let Some(o) = entry.as_object_mut() {
            o.insert("commands".into(), Value::Array(rewritten));
        }
        if let Some(tb) = self.journal.take_live(n) {
            live_undo.push((n, tb));
        }
        self.journal.replace_batch(n, (id, entry));
        Some(numbers)
    }

    /// Make the edits that follow in the active document one undo step, until
    /// [`Session::end_undo_scope`]: open an undo group there or, when one is open already, join it,
    /// so that the edits are part of its step. `None` without a document.
    pub fn begin_undo_scope(&mut self) -> Option<UndoScope> {
        self.begin_named_undo_scope(None)
    }

    /// [`Session::begin_undo_scope`] with the undo step named `label` when this scope opens the
    /// group (else after its first edit). Joining an already-open group keeps that group's label.
    pub fn begin_named_undo_scope(&mut self, label: Option<String>) -> Option<UndoScope> {
        // An edit the tool computes on another thread is a step before the scope, so the scope's
        // snapshot holds it. A failure to apply it was the edit's own, and the scope begins all the
        // same.
        let _ = self.finish_tool_edit_later();
        let journal = self.journal.len();
        let paint = self.paint.clone();
        let new_type = NewTypeStart::of(self.active()?, self.held_interaction.as_deref());
        let st = self.active_mut()?;
        let uid = st.uid;
        let color_mode_paints = st
            .undo_group
            .as_ref()
            .and_then(|g| g.first.as_ref())
            .and_then(|first| st.history.undo.last().filter(|e| Arc::ptr_eq(&e.doc, first)).and_then(|e| e.color_mode_paints.clone()));
        let swatch_edits = st
            .undo_group
            .as_ref()
            .and_then(|g| g.first.as_ref())
            .and_then(|first| st.history.undo.last().filter(|e| Arc::ptr_eq(&e.doc, first)))
            .map_or(0, |e| e.swatch_edits.len());
        let row_metadata = st
            .undo_group
            .as_ref()
            .and_then(|g| g.first.as_ref())
            .and_then(|first| st.history.undo.last().filter(|e| Arc::ptr_eq(&e.doc, first)))
            .map(|e| (e.appearance_item.clone(), e.appearance_item_changed));
        let row_remaps = st.history.undo.last().map_or(0, |e| e.appearance_item_remaps);
        let edited_after_entry = st.history.undo.last().is_some_and(|e| e.edited_after_entry);
        let subject = st
            .undo_group
            .as_ref()
            .and_then(|g| g.first.as_ref())
            .and_then(|first| st.history.undo.last().filter(|e| Arc::ptr_eq(&e.doc, first)))
            .and_then(|e| e.subject.clone());
        let joined = st.undo_group.as_ref().map(|g| (st.doc.clone(), st.selection.clone(), g.first.clone()));
        let isolation = st.isolation;
        let isolation_changes = st.isolation_changes;
        let symbol_edit_return = st.history.symbol_edit_return.clone();
        let transform_again = RepeatBaseline::capture(st);
        let group_transform_again = st.undo_group.as_ref().map(|g| g.transform_again.clone());
        let step_selections = match &st.undo_group {
            Some(g) if g.has_undo_step(&st.history) => st.history.undo.iter().map(|e| e.selection.clone()).collect(),
            _ => vec![],
        };
        let mut id = new_step_id();
        let (outer_scopes, moved_states) = st.undo_group.as_mut().map_or((vec![], 0), |g| {
            let outer = g.joined_scopes.clone();
            g.joined_scopes.push(JoinedScope { id, journal, kept: cmd::Unrecorded::of(&st.doc) });
            (outer, g.moved_states.len())
        });
        if joined.is_none() {
            self.begin_named_undo_group(label);
            if let Some(g) = self.document_mut(uid).and_then(|st| st.undo_group.as_ref()) {
                id = g.id;
            }
        }
        let appearance_item = self.active_appearance_item.clone();
        let writes = self.appearance_item_writes;
        let preview_moved_row = self
            .document_mut(uid)
            .and_then(|st| st.interaction.as_ref()?.active_appearance_item.as_ref())
            .filter(|row| row.before != row.after && row.after == appearance_item)
            .map(|_| writes);
        let paint_steps = self.paints_kept_elsewhere(uid).map(|(step, _)| step).collect();
        Some(UndoScope {
            uid,
            id,
            outer_scopes,
            new_type,
            appearance_item,
            preview_moved_row,
            row_metadata,
            row_remaps,
            edited_after_entry,
            journal,
            joined,
            symbol_edit_return,
            isolation,
            isolation_changes,
            paint,
            paint_steps,
            color_mode_paints,
            swatch_edits,
            subject,
            transform_again,
            group_transform_again,
            moved_states,
            step_selections,
            remembered_paints: self.remembered_paints(),
        })
    }

    fn remembered_paints(&self) -> RememberedPaints {
        RememberedPaints {
            fill_active: self.fill_active,
            last_solid: self.last_solid,
            last_gradient: self.last_gradient.clone(),
            recent_colors: self.recent_colors.clone(),
            pending_paint: self.pending_paint.clone(),
            gradient_marks: self.gradient_marks(),
        }
    }

    /// [`Session::end_undo_scope`] without `cancel`, except that a scope whose edits ended where they began leaves no
    /// undo step: it is taken back, with its journal entries, and the redo steps and the selection from before it come
    /// back. That needs the scope to have opened its own undo group, no interaction in progress, the document to be back
    /// at its start ([`Document::is_back_at`]), and the paint state, the active Appearance row and the character settings
    /// for new type to equal those the scope began with; otherwise the scope keeps its edits. The document's content stays
    /// the same, so [`crate::DocState::history_restores`] does too, and so does [`crate::DocState::selections`] when the
    /// selection is as it was when this is called. Other session state is not compared, so a scope that ran a
    /// journaled command that changes any, such as Copy, ends with [`Session::end_undo_scope`]. Returns whether the step
    /// was dropped.
    pub fn end_undo_scope_dropping_unchanged(&mut self, scope: UndoScope) -> bool {
        if !self.undo_scope_is_unchanged(&scope) {
            self.end_undo_scope(scope, false);
            return false;
        }
        let (uid, paint, item, marks) = (scope.uid, scope.paint.clone(), scope.appearance_item.clone(), self.gradient_marks());
        let before = self.document_mut(uid).map(|st| (st.history_restores, st.selections, st.selection.clone()));
        self.end_undo_scope(scope, true);
        if let (Some(st), Some((restores, selections, selection))) = (self.document_mut(uid), before) {
            st.history_restores = restores;
            if st.selection == selection {
                st.selections = selections;
            }
        }
        self.paint = paint;
        self.active_appearance_item = item;
        self.put_gradient_marks(marks);
        true
    }

    /// Whether the undo group `scope` opened has a step to drop and nothing it could change differs from its start.
    fn undo_scope_is_unchanged(&self, scope: &UndoScope) -> bool {
        let Some(st) = self.docs.iter().find(|st| st.uid == scope.uid) else { return false };
        let (Some(group), Some(step)) = (&st.undo_group, st.history.undo.last()) else { return false };
        scope.joined.is_none()
            && group.id == scope.id
            && group.has_undo_step(&st.history)
            && group.history_moves.is_empty()
            && group.joined_scopes.is_empty()
            && st.interaction.is_none()
            && self.held_interaction.as_ref().is_none_or(|held| held.uid != scope.uid)
            && step.color_mode_paints.is_none()
            && step.swatch_edits.is_empty()
            && self.paint == scope.paint
            && self.remembered_paints() == scope.remembered_paints
            && self.active_appearance_item == scope.appearance_item
            && st.new_type_attrs == scope.new_type.chosen
            && !self.ended_group_kept_paints_of(scope)
            && (Arc::ptr_eq(&step.doc, &st.doc) || st.doc.is_back_at(&step.doc))
    }

    /// The number ([`HistoryEntry::serial`]) of each step on Undo and Redo that changed the new-art paints, in the documents
    /// other than `uid`, with the paints that Redo gives. The step of an undo group that is open is left out: the end of the
    /// group sets those paints.
    fn paints_kept_elsewhere(&self, uid: u64) -> impl Iterator<Item = (u64, &vectorcraft_tools::PaintDefaults)> {
        self.docs.iter().filter(move |st| st.uid != uid).flat_map(|st| {
            let open = st.undo_group.as_ref().and_then(|group| group.first.as_ref());
            let steps = st.history.undo.iter().chain(&st.history.redo);
            steps
                .filter(move |step| open.is_none_or(|first| !Arc::ptr_eq(&step.doc, first)))
                .filter_map(|step| Some((step.serial(), &step.color_mode_paints.as_ref()?.1)))
        })
    }

    /// The number of the first journal entry of `scope` as the journal is now. A canceled group or scope of another document
    /// takes entries out before it, which the number that `scope` began with does not show.
    fn scope_start(&self, scope: &UndoScope) -> usize {
        let group = self.docs.iter().find(|st| st.uid == scope.uid).and_then(|st| st.undo_group.as_ref());
        let start = group.and_then(|group| match scope.joined {
            Some(_) => group.joined_scopes.iter().find(|own| own.id == scope.id).map(|own| own.journal),
            None => (group.id == scope.id).then_some(group.start),
        });
        start.unwrap_or(scope.journal)
    }

    /// Whether an undo group ended in `scope` and a step of another document keeps, since `scope` began, other new-art paints
    /// for Redo than the ones from before it. The journal without the scope's entries would give that Redo other paints.
    fn ended_group_kept_paints_of(&self, scope: &UndoScope) -> bool {
        self.journal.since(self.scope_start(scope)).iter().any(|ran| command_ids(ran).into_iter().any(ends_undo_group))
            && self.paints_kept_elsewhere(scope.uid).any(|(step, paint)| *paint != scope.paint && !scope.paint_steps.contains(&step))
    }

    /// Cancel a scope and replay paint/stroke commands as separate steps. `accept` must confirm
    /// each command reproduced its original document effects. Any error or rejected effect restores
    /// the documents, histories, journal and paint editing state, leaving the original scope open.
    /// Other command kinds are refused because they may have effects outside this checkpoint.
    /// With entries to replay, the scope's document must still be active. A joined scope refuses
    /// rollback when its journal tail contains steps outside its enclosing group or switches tabs.
    /// The end of another undo group in the scope stays in the journal, before the replayed commands.
    /// Rollback is refused when one of `entries` ran before such an end, and, also without `entries`, when the ended
    /// group's step keeps other new-art paints for Redo than the ones from before the scope.
    /// Returns true after every replay is accepted; false leaves the original scope open.
    pub fn replay_paint_scope(
        &mut self,
        mut scope: UndoScope,
        entries: &[crate::journal::JournalEntry],
        mut accept: impl FnMut(usize, &Document, &Document) -> bool,
    ) -> bool {
        if entries.iter().any(|(id, _)| {
            !matches!(
                id.as_str(),
                "paint.setFill"
                    | "paint.setStroke"
                    | "paint.swap"
                    | "paint.default"
                    | "paint.toggleActive"
                    | "stroke.set"
                    | "stroke.setAdvanced"
                    | "stroke.weightUp"
                    | "stroke.weightDown"
            )
        }) {
            return false;
        }
        // A paint split needs the whole tail removed. An undo group can own only some steps
        // of a batch even when its journal lists the batch entry.
        if scope.joined.is_some() {
            let group = self.docs.iter().find(|st| st.uid == scope.uid).and_then(|st| st.undo_group.as_ref());
            let own = group.and_then(|g| g.joined_scopes.iter().find(|j| j.id == scope.id));
            let (Some(group), Some(own)) = (group, own) else { return false };
            if !self.undo_group_owns_tail(group, own.journal) {
                return false;
            }
        }
        scope.journal = self.scope_start(&scope);
        if self.ended_group_kept_paints_of(&scope) {
            return false;
        }
        if entries.is_empty() {
            self.end_undo_scope(scope, true);
            return true;
        }
        if self.active().is_none_or(|st| st.uid != scope.uid) {
            return false;
        }
        // The end of an undo group keeps the paint it finds for Redo, so a command that ran before it cannot run after it.
        let tail = self.journal.since(scope.journal);
        let first = tail.iter().position(|ran| *ran == entries[0]).unwrap_or(tail.len());
        if tail[first..].iter().any(|ran| command_ids(ran).into_iter().any(ends_undo_group)) {
            return false;
        }
        let docs = self.docs.clone();
        let journal = self.journal.clone();
        let paint = self.paint.clone();
        let remembered = (self.fill_active, self.last_solid, self.last_gradient.clone(), self.recent_colors.clone());
        let pending_paint = self.pending_paint.clone();
        let item = self.active_appearance_item.clone();
        let marks = self.gradient_marks();
        let repeater_last = self.repeater_last.clone();
        let menu = self.menu.clone();
        let start = scope.journal;
        // The replayed steps start from the weight new art had, which their undo puts back.
        let weight = scope.paint.stroke_width;
        self.end_undo_scope(scope, true);
        self.paint.stroke_width = weight;
        // Entries left after rollback belong to other documents, or rollback could not take
        // the scope back. Matching command text cannot establish which edits were removed.
        // Only the ends of other undo groups, which edit nothing in the scope's document, may stay.
        let success = self.journal.since(start).iter().all(|ran| command_ids(ran).into_iter().all(ends_undo_group))
            && entries.iter().enumerate().all(|(i, (command, params))| {
                let Some(before) = self.active().map(|st| st.doc.clone()) else { return false };
                self.replay(command, params).is_ok() && self.active().is_some_and(|st| accept(i, &before, &st.doc))
            });
        if !success {
            self.docs = docs;
            self.journal = journal;
            self.active_appearance_item = item;
            self.put_gradient_marks(marks);
            self.repeater_last = repeater_last;
            self.menu = menu;
            self.histories_seen = None;
            self.sync_front_profiles();
        }
        self.paint = paint;
        self.pending_paint = pending_paint;
        (self.fill_active, self.last_solid, self.last_gradient, self.recent_colors) = remembered;
        success
    }

    /// Whether `group` owns each journal entry from number `start` on, and in a batch each step. The ends of other undo
    /// groups, which belong to none, do not count.
    fn undo_group_owns_tail(&self, group: &UndoGroup, start: usize) -> bool {
        if start < self.journal.first_kept() {
            return false;
        }
        self.journal.since(start).iter().enumerate().all(|(offset, ran)| {
            let command = &ran.0;
            if ends_undo_group(command) {
                return true;
            }
            let entry = start + offset;
            let Ok(index) = group.journal.binary_search_by_key(&entry, |(n, _)| *n) else { return false };
            if group.journal[index].1.is_some() {
                return false;
            }
            if command != "command.batch" {
                return true;
            }
            // A committed preview can package single-document edits into a batch without step groups.
            let Ok(index) = group.steps.binary_search_by_key(&entry, |(n, _)| *n) else { return true };
            let steps = &group.steps[index].1;
            command_ids(ran).into_iter().filter(|id| !ends_undo_group(id)).count() == steps.len()
                && steps.iter().all(|(_, step)| !matches!(step, BatchUndoStep::Command(Some(_))))
        })
    }

    /// End `scope` in its own document, whichever document is active now; undo groups open in other
    /// documents stay open. The undo group the scope opened closes as [`Session::end_undo_group`]
    /// closes it. A scope that joined an open group leaves the group open; with `cancel`, it puts the
    /// document and its selection back as they were when the scope began (only while the group's
    /// step is still the newest one). The journal drops the scope's entries and steps, and an
    /// undo step that the scope's first edit recorded goes too. An Undo or Redo in the scope of a step
    /// from before the group stays when the scope recorded the group's step; the document is then put
    /// back as that Undo or Redo left it. A scope whose group has closed since, opened or joined, does nothing.
    /// The character settings for new type ([`crate::DocState::new_type_attrs`]) have no undo step: `cancel` puts
    /// back those the scope began with, whatever the group's step, and the journal drops their entries.
    pub fn end_undo_scope(&mut self, mut scope: UndoScope, cancel: bool) {
        let (uid, id) = (scope.uid, scope.id);
        let Some(group) = self.document_mut(uid).and_then(|st| st.undo_group.as_ref()) else { return };
        let Some(joined) = scope.joined.take() else {
            if group.id == id {
                self.close_undo_groups(cancel, &[uid], Some(scope.appearance_item));
            }
            return;
        };
        let Some(own) = group.joined_scopes.iter().find(|j| j.id == id) else { return };
        let kept = own.kept.clone();
        scope.journal = own.journal;
        if cancel {
            self.restore_new_type_attrs(uid, scope.journal, &scope.new_type);
        }
        self.end_joined_scope(scope, joined, kept, cancel);
        if let Some(g) = self.document_mut(uid).and_then(|st| st.undo_group.as_mut()) {
            g.joined_scopes.retain(|j| j.id != id);
            if g.joined_scopes.is_empty() {
                g.moved_states = vec![];
            }
        }
    }

    /// Puts back the character settings for new type `start` in document `uid`, ends a preview of others
    /// made since, and removes the entries and batch steps that chose others from the interaction in
    /// progress and from its undo group's part of the journal, from entry `from` on.
    fn restore_new_type_attrs(&mut self, uid: u64, from: usize, start: &NewTypeStart) {
        let Some(st) = self.docs.iter_mut().find(|d| d.uid == uid) else { return };
        // A preview over a step of the group, or with commands run in it, is left to the group's cancel
        // or its own.
        let stepped = st.undo_group.as_ref().is_some_and(|g| g.has_undo_step(&st.history));
        let alone = |it: &crate::Interaction| {
            it.previews_new_type() && !start.began_in(it) && it.preview_commands.is_empty() && Arc::ptr_eq(&it.doc, &st.doc)
        };
        if !stepped && st.interaction.as_ref().is_some_and(alone) {
            st.discard_interaction();
        }
        st.new_type_attrs.clone_from(&start.chosen);
        if let Some(it) = &mut st.interaction {
            st.new_type_attrs = it.cancel_new_type(start);
        }
        // One set aside for the command that cancels goes on from the same settings, which it shows
        // again once the command is done.
        if let Some(held) = self.held_interaction.as_mut().filter(|held| held.uid == uid) {
            held.new_type_shown = held.interaction.cancel_new_type(start);
            held.state.new_type_attrs.clone_from(&start.chosen);
        }
        let Some(g) = &st.undo_group else { return };
        let (mut entries, mut steps) = (vec![], vec![]);
        for &(n, index) in g.journal.iter().filter(|&&(n, _)| n >= from) {
            let Some((id, params)) = self.journal.get(n) else { continue };
            let chose = cmd::newtype::choosing_steps(id, params);
            // The steps of a batch that a kept preview made are not noted: they are all the group's.
            let own: Vec<_> = match g.steps.iter().find(|(e, _)| *e == n) {
                Some((_, own)) => own.iter().copied().filter(|(i, _)| chose.contains(i)).collect(),
                None => chose.into_iter().map(|i| (i, BatchUndoStep::Command(None))).collect(),
            };
            if id == cmd::newtype::ID || !own.is_empty() {
                entries.push((n, index));
                steps.push((n, own));
            }
        }
        self.remove_undo_group_journal(entries, &steps, None);
    }

    /// [`Session::end_undo_scope`] for a scope that joined the open undo group: `joined` is its
    /// [`UndoScope::joined`] and `kept` its [`JoinedScope::kept`]. The group still lists the scope.
    fn end_joined_scope(
        &mut self,
        mut scope: UndoScope,
        (mut doc, mut selection, first): (Arc<Document>, Selection, Option<Arc<Document>>),
        kept: cmd::Unrecorded,
        cancel: bool,
    ) {
        if !cancel {
            return;
        }
        cmd::repeater::last::refresh(self);
        let menu = self.menu.clone();
        let tool_paints = self.tool_paints(false) || self.tool_paints(true);
        let new_art_basic = self.prefs.new_art_basic;
        let active = self.active().map(|st| st.uid);
        let Some(st) = self.document_mut(scope.uid) else { return };
        let Some(g) = &mut st.undo_group else { return };
        let newest = g.first.as_ref().is_some_and(|f| st.history.undo.last().is_some_and(|e| Arc::ptr_eq(&e.doc, f)));
        if !newest {
            return;
        }
        let rows_changed = st
            .history
            .undo
            .last()
            .is_some_and(|e| if first.is_some() { e.appearance_item_remaps != scope.row_remaps } else { e.appearance_item_changed });
        let colors_changed = st.history.undo.last().and_then(|e| e.color_mode_paints.as_ref()) != scope.color_mode_paints.as_ref();
        if first.as_ref().is_some_and(|f| !g.first.as_ref().is_some_and(|now| Arc::ptr_eq(now, f))) {
            return;
        }
        let swatch_edits =
            st.history.undo.last_mut().map(|e| e.swatch_edits.split_off(scope.swatch_edits.min(e.swatch_edits.len()))).unwrap_or_default();
        let mut dropped_moves: Vec<HistoryMove> = vec![];
        match &first {
            // The scope's first edit recorded the group's step.
            None => {
                let step = st.history.undo.pop();
                // The scope restores its own redo stack. The outer group can still restore earlier steps.
                st.history.redo = std::mem::take(&mut g.redo);
                g.first = None;
                // The journal keeps an Undo or Redo of an older step, so go back to where it led.
                if scope.transform_again.moved_by(&g.transform_again)
                    && let Some(e) = step
                {
                    let moved = g.moved_states.get(scope.moved_states..).unwrap_or_default();
                    doc = e.doc;
                    // The journal also drops what the scope changed without an undo step.
                    let was = Arc::as_ptr(&doc);
                    cmd::put_unrecorded(kept, &mut doc);
                    st.history.rebind_bookmarks(was, &doc);
                    selection = play_back_selections(selection, moved, &mut st.history);
                    if let Some((before, _)) = e.color_mode_paints {
                        scope.paint = before;
                    }
                    if let Some(item) = e.appearance_item {
                        scope.appearance_item = item;
                    }
                }
                scope.transform_again = scope.transform_again.followed_by(&g.transform_again);
            }
            Some(f) if g.first.as_ref().is_some_and(|now| Arc::ptr_eq(now, f)) => {
                if let Some(e) = st.history.undo.last_mut() {
                    if let Some((item, changed)) = scope.row_metadata {
                        e.appearance_item = item;
                        e.appearance_item_changed = changed;
                        e.appearance_item_remaps = scope.row_remaps;
                    }
                    e.color_mode_paints = scope.color_mode_paints;
                    e.subject = scope.subject;
                    e.edited_after_entry = scope.edited_after_entry;
                    e.recost_paints();
                }
                // The newest steps line up, as the history may have let go of its oldest ones.
                for (e, kept) in st.history.undo.iter_mut().rev().zip(scope.step_selections.into_iter().rev()) {
                    e.selection = kept;
                }
                // The group's step is back on the document it keeps, so every older step undone in the
                // scope was redone. On playback those entries would move through the group's step instead.
                dropped_moves = g.history_moves.split_off(g.history_moves.partition_point(|m| m.entry < scope.journal));
                g.moved_states.truncate(scope.moved_states);
                for j in &mut g.joined_scopes {
                    if let Some(outer) = scope.outer_scopes.iter().find(|o| o.id == j.id) {
                        j.kept = outer.kept.clone();
                    }
                }
                if let Some(repeat) = scope.group_transform_again {
                    g.transform_again = repeat;
                }
            }
            Some(_) => return,
        }
        let mut journal = g.journal.split_off(g.journal.partition_point(|&(n, _)| n < scope.journal));
        let mut steps = g.steps.split_off(g.steps.partition_point(|&(n, _)| n < scope.journal));
        for m in dropped_moves {
            if let Err(i) = journal.binary_search_by_key(&m.entry, |&(n, _)| n) {
                journal.insert(i, (m.entry, m.switched));
            }
            if let Some(step) = m.step {
                steps.push((m.entry, vec![(step, BatchUndoStep::Command(None))]));
            }
        }
        let undone = std::mem::replace(&mut st.doc, doc);
        // The journal drops the scope's entries: Transform Again goes back to what it repeated
        // before the scope, or to what an Undo or Redo the journal keeps left, as on playback.
        scope.transform_again.restore(st);
        // A joined scope restores its own baseline, just as a canceled group does.
        let interaction = st.discard_interaction();
        let discarded_preview = interaction.is_some();
        if discarded_preview {
            st.new_type_attrs.clone_from(&scope.new_type.chosen);
        }
        let preview_item = interaction.as_ref().and_then(|it| it.active_appearance_item.clone());
        let caps_lock = interaction.as_ref().and_then(|it| it.caps_lock);
        let canceled_paint = interaction.and_then(|it| it.canceled_paint(tool_paints, new_art_basic));
        st.selection = selection;
        st.selections = st.selections.wrapping_add(1);
        st.restore_isolation(scope.isolation, &undone, scope.isolation_changes);
        cmd::globaledit::follow_history(st);
        st.drop_stale_variables_highlight();
        deselect_hidden(&menu, &st.doc, &mut st.selection);
        st.history.recost_last(&st.doc);
        st.history.restore_symbol_edit_return(scope.symbol_edit_return);
        if !Arc::ptr_eq(&undone, &st.doc) {
            st.note_history_restore(undone.peek_next_id());
        }
        st.revision += 1;
        if discarded_preview {
            self.pending_paint = None;
            self.caps_lock = caps_lock.unwrap_or(self.caps_lock);
        }
        if active == Some(scope.uid) {
            if scope.preview_moved_row == Some(self.appearance_item_writes) {
                self.active_appearance_item = scope.appearance_item.clone();
            } else if let Some(changed) = preview_item
                && self.active_appearance_item == changed.after
            {
                self.active_appearance_item = changed.before;
            }
        }
        self.deliver_swatch_changes(scope.uid, &swatch_edits, Delivery::Undo);
        if rows_changed && active == Some(scope.uid) {
            self.restore_appearance_item(scope.appearance_item);
        }
        if colors_changed {
            self.paint = scope.paint;
        } else if let Some(paint) = canceled_paint {
            self.paint = paint;
        }
        let held_first = journal.first().map(|&(n, _)| n).filter(|_| self.held_interaction.as_ref().is_some_and(|h| h.uid == scope.uid));
        self.remove_undo_group_journal(journal, &steps, held_first);
        // A canceled scope's Assign Profile is undone with it.
        self.sync_front_profiles();
    }
}

/// The ids of the commands that a journal entry ran: its own, or those of the steps of a batch.
fn command_ids((command, params): &crate::journal::JournalEntry) -> Vec<&str> {
    match params["commands"].as_array() {
        Some(steps) if command == "command.batch" => steps.iter().filter_map(|step| step["command"].as_str()).collect(),
        _ => vec![command.as_str()],
    }
}

/// Reconciles the Reselect target with the document and history after cancellation.
fn restore_reselect_target(st: &mut crate::DocState, target: Option<crate::NodeId>, reselect_changed: bool) {
    let Some(last) = &mut st.last_selection_cmd else { return };
    if reselect_changed {
        last.target = last.target.or(last.undone_target.take()).or(target).filter(|id| st.doc.node(*id).is_some());
        return;
    }
    if let Some(target) = target
        && last.target.is_none()
        && last.undone_target.is_none()
    {
        if st.doc.node(target).is_some() {
            last.target = Some(target);
        } else if st.history.undo.iter().chain(&st.history.redo).any(|entry| entry.doc.node(target).is_some()) {
            last.undone_target = Some(target);
        }
    }
}
