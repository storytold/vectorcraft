//! Applying the edits a framework component reports to the document, one undo step per gesture.

use std::collections::BTreeSet;
use std::sync::{Arc, Weak};

use craft::behavior::{CancelReason, EditEvent, EditEvents, GestureId};
use craft::ui::contract::EditResponse;
use vectorcraft_doc::{Document, NodeId, Selection};
use vectorcraft_engine::UndoScope;
use vectorcraft_engine::journal::JournalEntry;

use crate::VectorcraftApp;
use crate::panels::Live;

/// The undo scope of an [`EditPath::Scope`] gesture in progress, with the commands that other
/// callers (automation, a script, a plug-in) ran in it.
pub(crate) struct OpenScope {
    scope: UndoScope,
    /// The scope's document ([`vectorcraft_engine::DocState::uid`]).
    uid: Option<u64>,
    /// The journal's length and [`vectorcraft_engine::Journal::rewrites`] after the gesture's last
    /// run, or when the scope began.
    journaled: (usize, u64),
    /// What the scope puts back, as the gesture's last run, or the scope's start, left it.
    seen: Option<ScopeState>,
    /// The commands other callers ran in the scope that changed its document or selection, in order.
    others: Vec<OtherEdit>,
    /// Whether a change landed in the scope that cannot run again. That is the case for:
    /// - a change that journaled nothing;
    /// - journal entries changed, removed or already let go;
    /// - a command run while another document was active;
    /// - several commands between two of the gesture's runs that changed the document;
    /// - a command that [`replayable_entry`] does not list.
    unplayable: bool,
    /// Whether anything besides the gesture ran in the scope: another caller's command, whatever it changed, or a
    /// change without one.
    others_ran: bool,
}

/// The engine interaction an [`EditPath::Preview`] gesture opens and its last preview count.
pub(crate) struct OpenPreview {
    /// The interaction's document ([`vectorcraft_engine::DocState::uid`]).
    uid: u64,
    /// The interaction ([`vectorcraft_engine::Interaction::id`]).
    interaction: u64,
    /// The snapshot the engine uses to identify this interaction in its cancellation records.
    selection: Weak<Selection>,
    /// The session's preview count after the gesture's last preview in this interaction.
    preview: u64,
    /// The Type tool's frame, byte range, and whole-story selection state when the gesture opens.
    text_target: Option<(NodeId, usize, usize, bool)>,
}

impl OpenPreview {
    pub(crate) fn matches_text_target(&self, app: &VectorcraftApp) -> bool {
        self.text_target == text_target(app)
    }

    pub(crate) fn was_canceled(&self, state: &vectorcraft_engine::DocState) -> bool {
        state.uid == self.uid && state.was_canceled(&self.selection)
    }
}

/// The Type tool's target, measured against the text the gesture edits.
fn text_target(app: &VectorcraftApp) -> Option<(NodeId, usize, usize, bool)> {
    use crate::panels::character::{text_editing, text_story};

    let (id, start, end) = text_editing(app)?;
    Some((id, start, end, text_story(app).is_some()))
}

/// The active document's open interaction, as an [`OpenPreview`].
fn open_preview(app: &VectorcraftApp) -> Option<OpenPreview> {
    let st = app.session.active()?;
    let interaction = st.interaction.as_ref()?;
    Some(OpenPreview {
        uid: st.uid,
        interaction: interaction.id,
        selection: Arc::downgrade(&interaction.selection),
        preview: app.session.preview_count(),
        text_target: text_target(app),
    })
}

/// Whether `open` is the active document's open interaction.
pub(crate) fn is_open(open: &OpenPreview, app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| st.uid == open.uid && st.interaction.as_ref().is_some_and(|it| it.id == open.interaction))
}

/// A command and the document effects it must reproduce when replayed without the gesture.
struct OtherEdit {
    entry: JournalEntry,
    before: Arc<Document>,
    after: Arc<Document>,
}

/// The journal's length and [`vectorcraft_engine::Journal::rewrites`].
fn journal_mark(app: &VectorcraftApp) -> (usize, u64) {
    (app.session.journal.len(), app.session.journal.rewrites())
}

/// A document, its selection and its character settings for new type, without a preview of others
/// ([`vectorcraft_engine::DocState::chosen_new_type_attrs`]): what canceling an undo scope puts back.
type ScopeState = (Arc<Document>, Selection, Arc<serde_json::Map<String, serde_json::Value>>);

/// The [`ScopeState`] of the document with [`vectorcraft_engine::DocState::uid`] `uid`, as it is now.
fn doc_state(app: &VectorcraftApp, uid: Option<u64>) -> Option<ScopeState> {
    let st = app.session.documents().iter().find(|st| Some(st.uid) == uid)?;
    Some((st.doc.clone(), st.selection.clone(), st.chosen_new_type_attrs().clone()))
}

/// Whether ending a scope may run journal entry `command` again: a paint or stroke command, whose
/// effects besides the document are the paint state that
/// [`vectorcraft_engine::Session::replay_paint_scope`] puts back after the replays.
/// The document writes must also match their original effects. A scope with any other
/// command run in it keeps every edit.
fn replayable_entry((command, _): &JournalEntry) -> bool {
    matches!(
        command.as_str(),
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
}

/// Notes in the scope of gesture `id` the command another caller ran since the gesture's last run
/// when it changed the scope's [`ScopeState`], and any change that cannot run again
/// ([`OpenScope::unplayable`]). A command that left that state as it was keeps its effect when the
/// scope ends and is not run again; when it is not one [`replayable_entry`] lists and an earlier
/// command is to run again, the scope keeps every edit. Any of these also keeps the scope's undo step
/// ([`OpenScope::others_ran`]).
fn note_other_edits(app: &mut VectorcraftApp, id: &GestureId) {
    let Some((uid, (len, rewrites))) = app.edit_scopes.get(id).map(|open| (open.uid, open.journaled)) else { return };
    let (now_len, now_rewrites) = journal_mark(app);
    let entries = app.session.journal.since(len).to_vec();
    let elsewhere = app.session.active().map(|st| st.uid) != uid;
    let now = doc_state(app, uid);
    let Some(open) = app.edit_scopes.get_mut(id) else { return };
    let changed = match (&open.seen, &now) {
        (Some((a, sa, ta)), Some((b, sb, tb))) => !(Arc::ptr_eq(a, b) || **a == **b) || sa != sb || ta != tb,
        (None, None) => false,
        _ => true,
    };
    let rewritten = now_rewrites != rewrites || now_len < len || entries.len() != now_len - len;
    let ran = entries.len();
    let unlisted = entries.iter().any(|entry| !replayable_entry(entry));
    open.others_ran |= rewritten || changed || ran > 0;
    if rewritten || (unlisted && (changed || !open.others.is_empty())) || (changed && (ran != 1 || elsewhere)) {
        open.unplayable = true;
    } else if changed && let (Some((before, ..)), Some((after, ..))) = (&open.seen, &now) {
        open.others.push(OtherEdit { entry: entries[0].clone(), before: before.clone(), after: after.clone() });
    }
    open.journaled = (now_len, now_rewrites);
    open.seen = now;
}

/// Records in the scope of gesture `id` what the journal and the scope's [`ScopeState`] are now.
fn note_own_edit(app: &mut VectorcraftApp, id: &GestureId) {
    let Some(uid) = app.edit_scopes.get(id).map(|open| open.uid) else { return };
    let mark = journal_mark(app);
    let now = doc_state(app, uid);
    if let Some(open) = app.edit_scopes.get_mut(id) {
        open.journaled = mark;
        open.seen = now;
    }
}

/// Ends the scope `open` with what it applied kept as one undo step, or none when it changed nothing
/// ([`end_gesture_scope`]). When something else ran in the scope ([`OpenScope::others_ran`]) the step always stays: a
/// dropped step takes the journal entries of that with it, and their effects may lie outside what the engine compares.
fn keep_scope(app: &mut VectorcraftApp, open: OpenScope) {
    if open.others_ran {
        app.session.end_undo_scope(open.scope, false);
    } else {
        end_gesture_scope(app, open.scope);
    }
}

/// Ends `scope`, in which only a gesture's own commands ran, as one undo step. A gesture that left everything as it
/// began leaves no step ([`vectorcraft_engine::Session::end_undo_scope_dropping_unchanged`]), except while an action
/// records: its steps come from the journal, and a value equal to this object's can change another one when it plays.
fn end_gesture_scope(app: &mut VectorcraftApp, scope: UndoScope) {
    if app.ui.recording.is_some() {
        app.session.end_undo_scope(scope, false);
    } else {
        app.session.end_undo_scope_dropping_unchanged(scope);
    }
}

/// How a gesture reaches the document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditPath {
    /// Every value is a real command run; an undo scope makes the gesture one step.
    Scope,
    /// A value while the gesture runs is an engine preview, the commit one step; the closure picks
    /// the command by value, so the engine's own interaction names the step.
    Preview,
}

/// Keeps `response` in `slot` when it reports events. A body that is laid out more than once in a pass gives its events
/// in one of the runs, and an empty response of another run does not replace them.
pub(crate) fn keep_events<V: Clone>(slot: &mut Option<EditResponse<V>>, response: EditResponse<V>) {
    if !response.events.is_empty() {
        *slot = Some(response);
    }
}

/// Applies the events of `response` in order through `apply`, which gets each value with the phase
/// it arrives in (`Live::Dragging` for a preview, `Live::Released` for a run).
pub(crate) fn apply_edits<V: Clone>(
    app: &mut VectorcraftApp,
    response: &EditResponse<V>,
    path: EditPath,
    mut apply: impl FnMut(&mut VectorcraftApp, &V, Live),
) {
    for event in response.events.iter() {
        apply_event(app, event, &path, &mut apply);
    }
}

/// Applies a number field's edits through `apply`, which previews a value or runs it ([`crate::panels::live_run`]): the
/// art shows each value of a scrub, a wheel run and typing as it comes, and the gesture is one undo step. A blank field
/// has no value to show or run: what the edit previewed goes, and the art is as the edit began with it. A blank value or
/// a cancel leaves the interaction open if another edit has taken over, such as a canvas drag.
pub(crate) fn apply_number(app: &mut VectorcraftApp, edit: &EditResponse<Option<f64>>, mut apply: impl FnMut(&mut VectorcraftApp, f64, Live)) {
    for event in edit.events.iter() {
        apply_number_event(app, event, &mut apply);
    }
}

/// Applies one event of a number field's edit, as [`apply_number`] does. A cancel clears its settled preview record
/// even when the gesture no longer owns a preview.
pub(crate) fn apply_number_event(app: &mut VectorcraftApp, event: &EditEvent<Option<f64>>, apply: &mut impl FnMut(&mut VectorcraftApp, f64, Live)) {
    let owned = event.id().is_some_and(|id| removed_preview_may_commit(app, id));
    if let EditEvent::Cancel { id, .. } = event
        && !owned
    {
        app.edit_previews.remove(id);
        app.settled_previews.remove(id);
        return;
    }
    apply_event(app, event, &EditPath::Preview, &mut |app, value: &Option<f64>, phase| match *value {
        Some(value) => apply(app, value, phase),
        None if owned => {
            if let Some(id) = event.id() {
                app.edit_previews.remove(&id);
            }
            end_preview(app, CancelReason::Dismissed);
        }
        None => {}
    });
}

/// Applies a number field's edits through `apply`, which runs a value's command: the objects follow each value of a scrub,
/// a wheel run and typing, and the gesture is one undo step ([`EditPath::Scope`]). A blank field has no value to run, so
/// each object goes back to what it was when the edit began ([`restart_scope`]), and a field left blank keeps them so.
pub(crate) fn apply_scoped_number<T: Clone>(
    app: &mut VectorcraftApp,
    events: &EditEvents<Option<T>>,
    mut apply: impl FnMut(&mut VectorcraftApp, &T),
) {
    for event in events {
        let blank = blank_commit(event);
        let event = blank.as_ref().unwrap_or(event);
        let id = event.id();
        apply_event(app, event, &EditPath::Scope, &mut |app, value: &Option<T>, _| match (value, id) {
            (Some(value), _) => apply(app, value),
            (None, Some(id)) => {
                restart_scope(app, id);
            }
            (None, None) => {}
        });
    }
}

/// The commit of a field left blank as a cancel, which puts back what the edit began with; `None` for any other event.
pub(crate) fn blank_commit<T>(event: &EditEvent<Option<T>>) -> Option<EditEvent<Option<T>>> {
    match event {
        EditEvent::Commit { id, after: None, .. } => Some(EditEvent::cancel(*id, CancelReason::Dismissed, None)),
        _ => None,
    }
}

/// Takes back what gesture `id` has applied in its undo scope so far and opens the scope again, so the gesture goes on
/// from the document it began with. Call it while an update of the gesture is applied, in place of a value's command.
/// When something besides the gesture ran in the scope ([`OpenScope::others_ran`]), its edits stay until the gesture
/// ends. Returns whether they were taken back.
pub(crate) fn restart_scope(app: &mut VectorcraftApp, id: GestureId) -> bool {
    let Some(scope) = app.edit_scopes.get(&id).filter(|open| !open.others_ran).map(|open| open.scope.clone()) else { return false };
    if !app.session.take_back_undo_scope(scope) {
        return false;
    }
    app.edit_scopes.remove(&id);
    app.sync_views();
    begin_scope(app, id);
    true
}

/// Opens the undo scope of gesture `id` in the active document.
fn begin_scope(app: &mut VectorcraftApp, id: GestureId) {
    let Some(scope) = app.session.begin_undo_scope() else { return };
    let uid = app.session.active().map(|st| st.uid);
    let journaled = journal_mark(app);
    let seen = doc_state(app, uid);
    app.edit_scopes.insert(id, OpenScope { scope, uid, journaled, seen, others: vec![], unplayable: false, others_ran: false });
}

/// Whether `event` is a cancel whose gesture no longer owns the preview in progress. For one, it clears the gesture's
/// preview records, and the caller leaves that preview running.
pub(crate) fn discard_unowned_cancel<V>(app: &mut VectorcraftApp, event: &EditEvent<V>) -> bool {
    let EditEvent::Cancel { id, .. } = event else { return false };
    if owns_preview(app, event) {
        return false;
    }
    app.edit_previews.remove(id);
    app.settled_previews.remove(id);
    true
}

/// Whether the gesture of `event` opened the preview in progress and still owns it.
fn owns_preview<V>(app: &VectorcraftApp, event: &EditEvent<V>) -> bool {
    let (EditEvent::Update { id, .. } | EditEvent::Commit { id, .. } | EditEvent::Cancel { id, .. }) = event else { return false };
    app.edit_previews.get(id).is_some_and(|open| is_open(open, app))
}

/// Ends the preview that a gesture other than `id` opened and still owns, before gesture `id` begins or applies a value,
/// or before a `Set` (`None`) applies, on either [`EditPath`]: that preview's value stays as its own undo step. A step
/// arrow takes no focus, so a value typed in another field and not yet entered keeps its preview open when the arrow's
/// `Set` arrives. The settled gesture's later values are ignored until it ends, so a relative value does not apply
/// twice. Gradient Location and Tabs X use the removal paths to find their moved stops. The undo
/// scopes that other gestures hold open on the [`EditPath::Scope`] path end the same way, each
/// keeping what it applied as its own undo step ([`keep_scope`]).
pub(crate) fn settle_other_preview(app: &mut VectorcraftApp, id: Option<&GestureId>) {
    let scopes: Vec<GestureId> = app.edit_scopes.keys().filter(|other| Some(*other) != id).copied().collect();
    let previews: Vec<GestureId> = app.edit_previews.keys().filter(|other| Some(*other) != id).copied().collect();
    for other in previews {
        // A replacement Location scrub inherits the previous scrub's interaction and ownership.
        if id.is_some_and(|id| crate::panels::gradient::inherits_location_preview(app, *id, other)) {
            continue;
        }
        settle_open_preview(app, other);
    }
    for other in scopes {
        note_other_edits(app, &other);
        if let Some(open) = app.edit_scopes.remove(&other) {
            app.settled_previews.insert(other);
            keep_scope(app, open);
            crate::panels::keep_settled_corner_edit(app, other);
        }
    }
}

/// Ends a gesture's preview as one undo step when it still owns the interaction and its last write.
/// A gesture whose interaction is already closed is also settled, so its later events apply no values.
pub(crate) fn settle_open_preview(app: &mut VectorcraftApp, id: GestureId) {
    if removed_preview_may_commit(app, id) {
        app.settled_previews.insert(id);
        crate::panels::tabs::end_removed_position(app, &[id]);
        if crate::panels::gradient::location_gesture(app) == Some(id) {
            crate::panels::gradient::end_removed_location_scrub(app, &[id]);
        } else {
            end_preview(app, CancelReason::Removed);
        }
    } else if app.edit_previews.get(&id).is_some_and(|open| !is_open(open, app)) {
        app.settled_previews.insert(id);
        crate::panels::tabs::end_removed_position(app, &[id]);
    }
    app.edit_previews.remove(&id);
}

/// Applies one event. Only the events of the pass that received the input are applied, so a rerun
/// pass gives none and nothing runs twice. A gesture whose preview or undo scope another edit settles applies no more values;
/// its Commit or Cancel clears the record and leaves the committed step intact.
///
/// Characters typed on the canvas and still open are kept as their own undo step before a scope opens, so a cancel,
/// which takes the whole scope back, leaves them. A preview keeps them the same way with its first value
/// ([`VectorcraftApp::begin_interaction`]).
pub(crate) fn apply_event<V: Clone>(
    app: &mut VectorcraftApp,
    event: &EditEvent<V>,
    path: &EditPath,
    apply: &mut impl FnMut(&mut VectorcraftApp, &V, Live),
) {
    if let Some(id) = event.id()
        && app.settled_previews.contains(&id)
    {
        if matches!(event, EditEvent::Commit { .. } | EditEvent::Cancel { .. }) {
            app.settled_previews.remove(&id);
        }
        return;
    }
    let scoped = *path == EditPath::Scope;
    match event {
        EditEvent::Begin { id, .. } | EditEvent::Update { id, .. } | EditEvent::Commit { id, .. } => settle_other_preview(app, Some(id)),
        EditEvent::Set { .. } => settle_other_preview(app, None),
        _ => {}
    }
    match event {
        EditEvent::Begin { id, .. } => {
            if scoped {
                crate::panels::character::end_typing(app);
                begin_scope(app, *id);
            }
        }
        EditEvent::Update { id, value, .. } => {
            if scoped {
                note_other_edits(app, id);
                apply(app, value, Live::Released);
                note_own_edit(app, id);
            } else {
                let before = open_preview(app);
                let before_count = app.session.preview_count();
                apply(app, value, Live::Dragging);
                // A gesture records only an interaction it opens or replaces. A preview the gesture writes in that
                // same interaction refreshes its count; an update that writes nothing leaves it. A gesture that joins another interaction leaves the records alone.
                if let Some(open) = open_preview(app) {
                    let opened = before.is_none_or(|before| before.uid != open.uid || before.interaction != open.interaction);
                    if opened {
                        app.edit_previews.insert(*id, open);
                    } else if let Some(recorded) = app.edit_previews.get_mut(id)
                        && recorded.uid == open.uid
                        && recorded.interaction == open.interaction
                        && before_count != open.preview
                    {
                        recorded.preview = open.preview;
                    }
                }
            }
        }
        EditEvent::Commit { id, after, .. } => {
            app.edit_previews.remove(id);
            let open = if scoped {
                note_other_edits(app, id);
                app.edit_scopes.remove(id)
            } else {
                None
            };
            match open {
                Some(open) if !open.others.is_empty() => commit_scope(app, open, after, apply),
                Some(open) => {
                    apply(app, after, Live::Released);
                    keep_scope(app, open);
                }
                None => apply(app, after, Live::Released),
            }
        }
        EditEvent::Cancel { id, reason, .. } => {
            app.edit_previews.remove(id);
            if scoped {
                note_other_edits(app, id);
                if let Some(open) = app.edit_scopes.remove(id) {
                    cancel_scope(app, open, *reason);
                }
            } else {
                end_preview(app, *reason);
            }
        }
        EditEvent::Set { after, .. } => apply(app, after, Live::Released),
        _ => {}
    }
}

/// Ends the scope `open` of a gesture that did not commit: the scope's undo step is taken back.
/// The commands other callers ran in the scope then run again, in order, each as its own undo
/// step. The step stays, with every edit in it, when the document moved under the gesture
/// (`reason`), when another change landed in the scope that cannot run again
/// ([`OpenScope::unplayable`]), when replay would need another document to be active, or when it
/// cannot reproduce the original effects, or rollback would cut another document's journal entries.
/// Replays leave the session's paint defaults, active proxy, and remembered colors as they were
/// immediately before the cancel. A step that would change nothing goes as well ([`keep_scope`]).
fn cancel_scope(app: &mut VectorcraftApp, open: OpenScope, reason: CancelReason) {
    if reason.document_moved() {
        keep_scope(app, open);
    } else if let Some(open) = take_back_scope(app, open) {
        app.session.end_undo_scope(open.scope, false);
    }
}

/// Ends the scope `open` of a gesture that committed with value `after` while other callers ran
/// commands in it ([`OpenScope::others`]): the scope's undo step is taken back, those commands run
/// again, in order, each as its own undo step, and `after` is then applied as the gesture's one
/// step, or none when it changes nothing. When those commands cannot run again
/// ([`OpenScope::unplayable`], or another document is active, rollback would cut another document's
/// journal entries, or replay fails or changes its effects), `after` is applied and the scope's
/// step keeps every edit.
fn commit_scope<V>(app: &mut VectorcraftApp, open: OpenScope, after: &V, apply: &mut impl FnMut(&mut VectorcraftApp, &V, Live)) {
    match take_back_scope(app, open) {
        None => {
            let scope = app.session.begin_undo_scope();
            apply(app, after, Live::Released);
            if let Some(scope) = scope {
                end_gesture_scope(app, scope);
            }
        }
        Some(open) => {
            apply(app, after, Live::Released);
            app.session.end_undo_scope(open.scope, false);
        }
    }
}

/// Takes back the undo step of scope `open` and runs the commands other callers ran in it again,
/// in order, each as its own undo step. Replays leave the session's paint defaults, active proxy,
/// and remembered colors as they were immediately before. Returns `open`, still open, when a
/// change landed in the scope that cannot run again ([`OpenScope::unplayable`]), or when other
/// callers ran commands in it and another document is active, rollback would cut another document's
/// journal entries or leaves entries behind, or replay fails or changes its effects.
fn take_back_scope(app: &mut VectorcraftApp, open: OpenScope) -> Option<OpenScope> {
    let elsewhere = app.session.active().map(|st| st.uid) != open.uid;
    if open.unplayable || (elsewhere && !open.others.is_empty()) {
        return Some(open);
    }
    let entries: Vec<_> = open.others.iter().map(|other| other.entry.clone()).collect();
    if !app.session.replay_paint_scope(open.scope.clone(), &entries, |i, before, after| {
        let other = &open.others[i];
        same_effect(&other.before, &other.after, before, after)
    }) {
        return Some(open);
    }
    app.sync_views();
    None
}

/// Compare the writes, rather than just command names: every field changed by either run must
/// end with the same value. Fields neither run changed may differ because the gesture is absent.
/// A field left out of the file format at its default (an opacity of 100%) is compared as absent.
/// Arrays whose length changes are compared as a whole, conservatively keeping the combined step.
fn same_effect(original_before: &Document, original_after: &Document, before: &Document, after: &Document) -> bool {
    use serde_json::Value;
    fn writes(a: Option<&Value>, b: Option<&Value>, c: Option<&Value>, d: Option<&Value>) -> bool {
        if (a == b && c == d) || b == d {
            return true;
        }
        match (a, b, c, d) {
            (Some(Value::Object(a)), Some(Value::Object(b)), Some(Value::Object(c)), Some(Value::Object(d))) => {
                // Each field once: a repeat would multiply at every level of the document.
                let fields: BTreeSet<&String> = [a, b, c, d].into_iter().flat_map(|object| object.keys()).collect();
                fields.into_iter().all(|k| writes(a.get(k), b.get(k), c.get(k), d.get(k)))
            }
            (Some(Value::Array(a)), Some(Value::Array(b)), Some(Value::Array(c)), Some(Value::Array(d)))
                if a.len() == b.len() && a.len() == c.len() && a.len() == d.len() =>
            {
                a.iter().zip(b).zip(c).zip(d).all(|(((a, b), c), d)| writes(Some(a), Some(b), Some(c), Some(d)))
            }
            _ => false,
        }
    }
    let values = [original_before, original_after, before, after].map(serde_json::to_value);
    match values {
        [Ok(a), Ok(b), Ok(c), Ok(d)] => writes(Some(&a), Some(&b), Some(&c), Some(&d)),
        _ => false,
    }
}

/// Removes a gesture's preview record without committing or canceling any interaction.
pub(crate) fn forget_preview(app: &mut VectorcraftApp, id: GestureId) {
    app.edit_previews.remove(&id);
}

/// Whether removing gesture `id` commits its preview: its record names the open interaction, the session's preview
/// count is the gesture's last one, and no tool drag begins or joins the interaction.
pub(crate) fn removed_preview_may_commit(app: &VectorcraftApp, id: GestureId) -> bool {
    app.edit_previews
        .get(&id)
        .is_some_and(|open| is_open(open, app) && app.session.preview_count() == open.preview && !app.session.interaction_joined_by_tool())
}

/// Keeps the open interaction and settles `owner`, the field that owns its latest preview write,
/// ahead of the final widget event. Return the moved tab-stop pick resolved against the preview's
/// starting Type range so the caller can apply it after handling a possible target change.
pub(crate) fn commit_panel_preview(
    app: &mut VectorcraftApp,
    owner: Option<GestureId>,
) -> vectorcraft_engine::Result<Option<crate::panels::tabs::PositionPick>> {
    let picked = owner.and_then(|id| crate::panels::tabs::owned_position_pick(app, id));
    app.session.commit_interaction()?;
    if let Some(id) = owner {
        app.edit_previews.remove(&id);
        app.settled_previews.insert(id);
        crate::panels::tabs::finish_position(app, id);
    }
    Ok(picked)
}

/// Ends gestures whose component disappears while they run (`FrameOutput::removed_gestures`),
/// whose `Cancel` never arrives. The Layers panel's sweep of a removed gesture ends first. Removed undo scopes end
/// next, keeping their edits as steps ([`keep_scope`]),
/// then the Gradient panel's Location field cleans up its tracked stop, then preview records end.
/// Each removed preview record is removed. Its interaction commits only if the gesture still owns
/// it, its last preview count matches the session's count, and no tool drag begins or joins it.
/// The Gradient ramp then clears its tracking and settles selection if its preview committed, here or by an earlier edit.
/// A preview another edit runs or queues afterward stays open for that edit. An interaction a tool
/// drag begins or joins stays open for that drag. A joining gesture records nothing.
/// The Tabs ruler discards its unapplied drag.
pub(crate) fn end_removed(app: &mut VectorcraftApp, removed: &[GestureId]) {
    crate::panels::layers::end_removed_sweep(app, removed);
    crate::panels::tabs::end_removed_ruler_drag(app, removed);
    crate::panels::tabs::end_removed_position(app, removed);
    for id in removed {
        if app.settled_previews.remove(id)
            && let Some(ramp) = app.ui.gradient_panel.ramp.as_mut().filter(|ramp| ramp.id == *id)
        {
            ramp.committed_on_removal = true;
        }
        note_other_edits(app, id);
        if let Some(open) = app.edit_scopes.remove(id) {
            keep_scope(app, open);
            crate::panels::keep_settled_corner_edit(app, *id);
        }
    }
    crate::panels::gradient::end_removed_location_scrub(app, removed);
    for id in removed {
        let may_commit = removed_preview_may_commit(app, *id);
        app.edit_previews.remove(id);
        if may_commit {
            end_preview(app, CancelReason::Removed);
            if !app.session.in_interaction()
                && let Some(ramp) = app.ui.gradient_panel.ramp.as_mut().filter(|ramp| ramp.id == *id)
            {
                ramp.committed_on_removal = true;
            }
        }
    }
    crate::panels::gradient::end_removed_ramp(app, removed);
}

/// Ends a preview that did not commit: rolled back, except where the document moved or the
/// component went away, which keep what was previewed. The Type tool's typing stays open: a field's preview keeps the
/// typing before it begins, so an open Typing interaction holds no field's preview.
pub(crate) fn end_preview(app: &mut VectorcraftApp, reason: CancelReason) {
    if app.session.active().and_then(|st| st.interaction.as_ref()).is_none_or(|it| it.label == "Typing") {
        return;
    }
    let keep = reason.document_moved() || reason == CancelReason::Removed;
    let ended = if keep { app.session.commit_interaction() } else { app.session.cancel_interaction() };
    if let Err(e) = ended {
        app.status(e.to_string());
    }
    app.sync_views();
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::Arc;

    use craft::behavior::Mixed;
    use serde_json::json;
    use vectorcraft_engine::Session;

    use super::*;
    use crate::Services;

    fn app() -> VectorcraftApp {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.run("file.new", json!({"width": 200, "height": 100, "created": null})).unwrap();
        app
    }

    fn steps(app: &VectorcraftApp) -> usize {
        app.session.active().map_or(0, |st| st.history.undo.len())
    }

    /// A rectangle at `x`: one command run, or one preview.
    fn rectangle(app: &mut VectorcraftApp, x: &f64, phase: Live) {
        crate::panels::live_run(app, "Rectangle", "shape.rectangle", json!({"x": x, "y": 0, "width": 5, "height": 5}), phase);
    }

    fn begin(id: u64) -> EditEvent<f64> {
        EditEvent::begin(GestureId::new(id), Mixed::Same(0.0), Arc::from("Test"), None)
    }
    fn update(id: u64, v: f64) -> EditEvent<f64> {
        EditEvent::update(GestureId::new(id), v)
    }
    fn commit(id: u64, v: f64) -> EditEvent<f64> {
        EditEvent::commit(GestureId::new(id), Mixed::Same(0.0), v)
    }
    fn cancel(id: u64, reason: CancelReason) -> EditEvent<f64> {
        EditEvent::cancel(GestureId::new(id), reason, None)
    }

    fn feed(app: &mut VectorcraftApp, path: EditPath, events: &[EditEvent<f64>]) {
        for event in events {
            apply_event(app, event, &path, &mut |app, v, phase| {
                if path == EditPath::Scope {
                    app.run("shape.rectangle", json!({"x": v, "y": 0, "width": 5, "height": 5})).ok();
                } else {
                    rectangle(app, v, phase);
                }
            });
        }
    }

    #[test]
    fn a_gesture_is_one_undo_step_on_either_path() {
        // Scope: three runs, one step.
        let mut a = app();
        let base = steps(&a);
        feed(&mut a, EditPath::Scope, &[begin(1), update(1, 1.0), update(1, 2.0), commit(1, 3.0)]);
        assert_eq!(steps(&a), base + 1, "a scope joins its runs");

        // Scope, cancelled: reverted; with the document moved, kept.
        let mut a = app();
        let base = steps(&a);
        feed(&mut a, EditPath::Scope, &[begin(1), update(1, 1.0), cancel(1, CancelReason::Escape)]);
        assert_eq!(steps(&a), base, "an Escape reverts");
        feed(&mut a, EditPath::Scope, &[begin(2), update(2, 1.0), cancel(2, CancelReason::UndoDuringGesture)]);
        assert_eq!(steps(&a), base + 1, "the edits stay when the document moved");

        // Preview: an interaction while it runs, one step at the commit.
        let mut a = app();
        let base = steps(&a);
        feed(&mut a, EditPath::Preview, &[begin(1), update(1, 1.0), update(1, 2.0)]);
        assert!(a.session.in_interaction());
        assert_eq!(steps(&a), base, "a preview is not a step");
        feed(&mut a, EditPath::Preview, &[commit(1, 3.0)]);
        assert!(!a.session.in_interaction());
        assert_eq!(steps(&a), base + 1);

        // Preview, cancelled: restored.
        feed(&mut a, EditPath::Preview, &[begin(2), update(2, 1.0), cancel(2, CancelReason::Escape)]);
        assert!(!a.session.in_interaction());
        assert_eq!(steps(&a), base + 1, "a cancelled preview leaves no step");

        // No document: a value on the preview path still runs once, at release.
        let mut none = VectorcraftApp::new(Session::new(), Services::default());
        let phases = Cell::new(Vec::new());
        let set = EditEvent::set(Mixed::Same(0.0), 1.0, Arc::from("Test"), None);
        apply_event(&mut none, &set, &EditPath::Preview, &mut |_, _, phase| {
            let mut seen = phases.take();
            seen.push(phase);
            phases.set(seen);
        });
        assert_eq!(phases.take(), [Live::Released]);
    }

    /// Characters typed with the Type tool before a gesture of an object's or a stroke's value stay when it is canceled,
    /// as their one undo step. A gesture that ends is an undo step after theirs.
    #[test]
    fn a_canceled_object_or_stroke_gesture_keeps_the_typing_before_it() {
        let apply = |a: &mut VectorcraftApp, stroke: bool, v: f64| {
            if stroke {
                crate::panels::character::range_style(a, json!({"strokeOptions": {"weight": v}}));
            } else {
                a.run("object.setProps", json!({"opacity": v})).unwrap();
            }
        };
        for stroke in [false, true] {
            for canceled in [true, false] {
                let case = format!("stroke {stroke}, canceled {canceled}");
                let mut a = app();
                let id = a.run("text.create", json!({"x": 20, "y": 40, "text": "ab", "size": 12})).unwrap()["id"].as_u64().unwrap();
                a.run("select.set", json!({"ids": [id]})).unwrap();
                a.select_tool("type");
                a.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 2, "caret": 2}));
                let base = steps(&a);
                a.session.tool_text("ef", vectorcraft_engine::ViewInfo::default()).unwrap();
                a.session.set_tool_option("select", &json!({"start": 0, "end": 4}));
                let end = if canceled { cancel(1, CancelReason::Escape) } else { commit(1, 30.0) };
                let shown = |a: &VectorcraftApp| {
                    let node = a.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap();
                    let vectorcraft_doc::NodeKind::Text(text) = &node.kind else { panic!("text") };
                    let value = if stroke { text.runs[0].style.stroke_width } else { (f64::from(node.opacity) * 100.0).round() };
                    (text.plain_text(), value)
                };
                let with = |v: f64| ("abef".to_owned(), v);
                let own = if stroke { 0.0 } else { 100.0 };
                assert_eq!(shown(&a), with(own), "{case}: before");
                for event in [begin(1), update(1, 20.0)] {
                    apply_event(&mut a, &event, &EditPath::Scope, &mut |a, v, _| apply(a, stroke, *v));
                }
                assert_eq!(shown(&a), with(20.0), "{case}: while it runs");
                apply_event(&mut a, &end, &EditPath::Scope, &mut |a, v, _| apply(a, stroke, *v));
                assert_eq!(shown(&a), with(if canceled { own } else { 30.0 }), "{case}");
                assert_eq!(steps(&a), base + if canceled { 1 } else { 2 }, "{case}");
            }
        }
    }

    /// Forgetting a gesture's preview record leaves its interaction open, and its later removal ends nothing.
    #[test]
    fn forgetting_a_preview_leaves_its_interaction_open() {
        let mut a = app();
        feed(&mut a, EditPath::Preview, &[begin(1), update(1, 1.0)]);
        assert!(!a.edit_previews.is_empty());

        forget_preview(&mut a, GestureId::new(1));
        assert!(a.edit_previews.is_empty());
        assert!(a.session.in_interaction());

        end_removed(&mut a, &[GestureId::new(1)]);
        assert!(a.session.in_interaction());
    }

    /// A preview gesture whose component went away commits the preview it opened as one step. A
    /// preview it joined, or one another edit opened after the gesture's own ended, stays open.
    #[test]
    fn a_removed_preview_gesture_ends_only_the_preview_it_opened() {
        let mut a = app();
        let base = steps(&a);
        feed(&mut a, EditPath::Preview, &[begin(1), update(1, 1.0), update(1, 2.0)]);
        assert!(a.session.in_interaction());
        end_removed(&mut a, &[GestureId::new(1)]);
        assert!(!a.session.in_interaction(), "the removed gesture's preview ends");
        assert_eq!(steps(&a), base + 1, "the preview it showed is one step");
        assert!(a.edit_previews.is_empty(), "the gesture leaves no record");

        // Joined: another edit's preview was open when the gesture began.
        let mut a = app();
        a.begin_interaction("Other edit").unwrap();
        feed(&mut a, EditPath::Preview, &[begin(1), update(1, 1.0)]);
        end_removed(&mut a, &[GestureId::new(1)]);
        assert!(a.session.in_interaction(), "a joined preview stays open for the edit that opened it");
        assert!(a.edit_previews.is_empty());

        // The gesture's own preview ended, and another edit opened a new one.
        let mut a = app();
        feed(&mut a, EditPath::Preview, &[begin(1), update(1, 1.0)]);
        a.session.commit_interaction().unwrap();
        a.begin_interaction("Other edit").unwrap();
        end_removed(&mut a, &[GestureId::new(1)]);
        assert!(a.session.in_interaction(), "another edit's later preview stays open");

        // A gesture that ended normally leaves no record behind.
        let mut a = app();
        feed(&mut a, EditPath::Preview, &[begin(1), update(1, 1.0), commit(1, 2.0), begin(2), update(2, 1.0), cancel(2, CancelReason::Escape)]);
        assert!(a.edit_previews.is_empty(), "Commit and Cancel drop the gesture's record");
    }

    /// A scope and a preview removed in the same frame stay two undo steps in either order.
    #[test]
    fn removed_scopes_end_before_removed_previews_commit() {
        let mut a = app();
        let base = steps(&a);
        feed(&mut a, EditPath::Scope, &[begin(1), update(1, 1.0)]);
        let scoped = a.session.active().unwrap().selection.objects[0];
        feed(&mut a, EditPath::Preview, &[begin(2), update(2, 2.0)]);
        let previewed = a.session.active().unwrap().selection.objects[0];

        end_removed(&mut a, &[GestureId::new(2), GestureId::new(1)]);
        assert_eq!(steps(&a), base + 2, "the scope and preview are separate steps even when the preview ID comes first");

        a.run("edit.undo", json!({})).unwrap();
        let doc = &a.session.active().unwrap().doc;
        assert!(doc.node(scoped).is_some(), "Undo keeps the scoped edit");
        assert!(doc.node(previewed).is_none(), "Undo takes back only the preview's change");
    }

    /// Another gesture settles the first preview; removing its field leaves the replacement preview open.
    #[test]
    fn a_removed_settled_preview_gesture_leaves_the_replacement_preview_open() {
        let mut a = app();
        let base = steps(&a);
        feed(&mut a, EditPath::Preview, &[begin(1), update(1, 1.0)]);
        feed(&mut a, EditPath::Preview, &[begin(2), update(2, 2.0)]);

        end_removed(&mut a, &[GestureId::new(1)]);
        assert!(a.session.in_interaction(), "the replacement gesture's preview stays open");
        assert_eq!(steps(&a), base + 1, "the first gesture was settled as its own step");
        assert!(!a.settled_previews.contains(&GestureId::new(1)), "removal clears the settled record");

        end_removed(&mut a, &[GestureId::new(2)]);
        assert!(!a.session.in_interaction(), "the replacement gesture owns and commits its interaction");
        assert_eq!(steps(&a), base + 2, "each gesture has its own step");
    }

    #[test]
    fn a_gesture_refreshes_only_the_interaction_it_opened() {
        let mut a = app();
        feed(&mut a, EditPath::Preview, &[begin(1), update(1, 1.0)]);
        a.session.commit_interaction().unwrap();
        a.begin_interaction("Other edit").unwrap();
        feed(&mut a, EditPath::Preview, &[update(1, 3.0)]);
        let base = steps(&a);

        end_removed(&mut a, &[GestureId::new(1)]);
        assert!(a.session.in_interaction(), "writing into another edit's interaction does not transfer ownership");
        assert_eq!(steps(&a), base, "removing the gesture adds no step");
    }

    /// A gesture that writes nothing still settles the previous gesture, and its removal adds no step.
    #[test]
    fn a_preview_gesture_without_a_write_settles_the_previous_preview() {
        let mut a = app();
        let base = steps(&a);
        feed(&mut a, EditPath::Preview, &[begin(1), update(1, 1.0)]);
        for event in [begin(2), update(2, 2.0)] {
            apply_event(&mut a, &event, &EditPath::Preview, &mut |_, _, _| {});
        }

        end_removed(&mut a, &[GestureId::new(2)]);
        assert!(!a.session.in_interaction(), "the previous preview was settled before the gesture began");
        assert_eq!(steps(&a), base + 1, "removing the gesture that writes nothing adds no step");

        end_removed(&mut a, &[GestureId::new(1)]);
        assert!(!a.session.in_interaction(), "the settled gesture leaves no preview open");
        assert_eq!(steps(&a), base + 1, "the previous preview remains one step");
        assert!(a.settled_previews.is_empty(), "removal clears the settled gesture's record");
    }

    /// Removing a preview gesture leaves a later preview from another edit open without an undo step.
    #[test]
    fn a_removed_preview_gesture_leaves_a_later_preview_open() {
        let mut a = app();
        let base = steps(&a);
        feed(&mut a, EditPath::Preview, &[begin(1), update(1, 1.0)]);
        rectangle(&mut a, &5.0, Live::Dragging);

        end_removed(&mut a, &[GestureId::new(1)]);
        assert!(a.session.in_interaction(), "another edit's later preview stays open");
        assert_eq!(steps(&a), base, "removing the gesture adds no step");
    }

    /// Removing a preview gesture after another update leaves the interaction open for a joining tool drag.
    #[test]
    fn a_removed_preview_gesture_leaves_a_joining_tool_drag_open_after_an_update() {
        use vectorcraft_engine::ViewInfo;
        use vectorcraft_engine::tools::{PointerEvent, PointerKind};

        let mut a = app();
        a.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
        let base = steps(&a);
        feed(&mut a, EditPath::Preview, &[begin(1), update(1, 1.0)]);

        let view = ViewInfo::default();
        a.session.select_tool("selection", view).unwrap();
        a.session.pointer(&PointerEvent::new(PointerKind::Down, 30.0, 20.0), view).unwrap();
        a.session.pointer(&PointerEvent::new(PointerKind::Drag, 45.0, 25.0), view).unwrap();
        assert!(a.session.interaction_joined_by_tool(), "the tool drag joins the panel preview");

        feed(&mut a, EditPath::Preview, &[update(1, 2.0)]);
        end_removed(&mut a, &[GestureId::new(1)]);
        assert!(a.session.in_interaction(), "the joining tool drag stays open after the panel updates and disappears");
        assert_eq!(steps(&a), base, "removing the gesture adds no step");
    }

    /// A preview that replaced the interaction open before it (typing that `begin_interaction`
    /// settles first) is the gesture's own: removing the gesture commits it.
    #[test]
    fn a_removed_preview_gesture_ends_the_preview_that_replaced_another() {
        let mut a = app();
        let base = steps(&a);
        a.begin_interaction("Typing").unwrap();
        for event in [begin(1), update(1, 1.0)] {
            apply_event(&mut a, &event, &EditPath::Preview, &mut |app, v, phase| {
                app.session.commit_interaction().unwrap();
                rectangle(app, v, phase);
            });
        }
        assert!(a.session.in_interaction());
        end_removed(&mut a, &[GestureId::new(1)]);
        assert!(!a.session.in_interaction(), "the gesture's own preview ends");
        assert_eq!(steps(&a), base + 1, "the preview it showed is one step");
    }

    /// A removed gesture keeps the preview it opened as one step. It leaves alone a preview it joined, one that began
    /// after its own ended, and the preview of a gesture that was not removed.
    #[test]
    fn a_removed_gesture_keeps_only_the_preview_it_opened() {
        let mut a = app();
        let base = steps(&a);
        feed(&mut a, EditPath::Preview, &[begin(1), update(1, 1.0), update(1, 2.0)]);
        end_removed(&mut a, &[GestureId::new(2)]);
        assert!(a.session.in_interaction(), "another gesture was removed");
        end_removed(&mut a, &[GestureId::new(1)]);
        assert!(!a.session.in_interaction(), "no preview is left open");
        assert_eq!(steps(&a), base + 1, "what it showed is one step");

        a.begin_interaction("Other edit").unwrap();
        feed(&mut a, EditPath::Preview, &[begin(3), update(3, 1.0)]);
        end_removed(&mut a, &[GestureId::new(3)]);
        assert!(a.session.in_interaction(), "the preview it joined stays open");
        a.session.cancel_interaction().unwrap();

        feed(&mut a, EditPath::Preview, &[begin(4), update(4, 1.0)]);
        a.session.cancel_interaction().unwrap();
        a.begin_interaction("Other edit").unwrap();
        end_removed(&mut a, &[GestureId::new(4)]);
        assert!(a.session.in_interaction(), "a later preview is not the gesture's");
        assert_eq!(steps(&a), base + 1);
    }

    /// A value of another gesture, or a `Set`, ends the preview a gesture opened as one step of its own before it
    /// applies. A gesture's own values keep its preview open, and a preview that began after the gesture's ended is
    /// left alone. A settled gesture's later commit adds no step.
    #[test]
    fn another_gesture_settles_the_preview_a_gesture_opened() {
        let mut a = app();
        let base = steps(&a);
        feed(&mut a, EditPath::Preview, &[begin(1), update(1, 1.0), update(1, 2.0)]);
        assert_eq!(steps(&a), base, "the gesture's own values keep its preview");
        feed(&mut a, EditPath::Preview, &[begin(2), update(2, 3.0)]);
        assert_eq!(steps(&a), base + 1, "the first gesture's preview is a step of its own");
        assert!(a.session.in_interaction(), "the second gesture previews");
        let set = EditEvent::set(Mixed::Same(0.0), 4.0, Arc::from("Test"), None);
        feed(&mut a, EditPath::Preview, &[set]);
        assert_eq!(steps(&a), base + 3, "a set keeps the second preview as a step, then is a step of its own");
        assert!(!a.session.in_interaction());
        feed(&mut a, EditPath::Preview, &[commit(2, 3.0)]);
        assert_eq!(steps(&a), base + 3, "the settled gesture's commit leaves its step intact");

        // A preview that is not the gesture's any more stays open.
        feed(&mut a, EditPath::Preview, &[begin(5), update(5, 1.0)]);
        a.session.cancel_interaction().unwrap();
        a.begin_interaction("Other edit").unwrap();
        feed(&mut a, EditPath::Preview, &[begin(6), commit(6, 2.0)]);
        assert_eq!(steps(&a), base + 4, "the other edit takes the value");
        assert!(!a.session.in_interaction(), "the commit ends the edit it joined");
        assert!(a.edit_previews.is_empty());
    }

    /// A value on the Scope path, a step of its own, first ends the preview another gesture opened as a step.
    #[test]
    fn a_scope_value_settles_another_gestures_preview() {
        let mut a = app();
        let base = steps(&a);
        feed(&mut a, EditPath::Preview, &[begin(1), update(1, 1.0)]);
        let set = EditEvent::set(Mixed::Same(0.0), 2.0, Arc::from("Test"), None);
        feed(&mut a, EditPath::Scope, &[set]);
        assert!(!a.session.in_interaction(), "the preview is ended");
        assert_eq!(steps(&a), base + 2, "the preview and the set are a step each");
        feed(&mut a, EditPath::Preview, &[begin(2), update(2, 1.0)]);
        feed(&mut a, EditPath::Scope, &[begin(3), update(3, 2.0), commit(3, 2.0)]);
        assert_eq!(steps(&a), base + 4, "a scope gesture's begin ends the preview first");
    }

    /// Another gesture's value ends a Scope gesture's open undo scope first, so each gesture is its own undo step. The
    /// settled gesture's later values run nothing, and its Escape keeps its step. A Scope gesture that nothing settles
    /// stays one step. A refused edit still ends the earlier scope, and removing that field clears its settled record.
    #[test]
    fn another_gesture_settles_an_open_scope() {
        for end in [commit(1, 3.0), escape()] {
            let mut a = app();
            let base = steps(&a);
            feed(&mut a, EditPath::Scope, &[begin(1), update(1, 1.0)]);
            let set = EditEvent::set(Mixed::Same(0.0), 2.0, Arc::from("Test"), None);
            feed(&mut a, EditPath::Preview, &[set]);
            assert_eq!(steps(&a), base + 2, "the scope and the set are a step each");
            let journaled = a.session.journal.len();
            feed(&mut a, EditPath::Scope, &[update(1, 4.0), end]);
            assert_eq!(steps(&a), base + 2, "the settled gesture adds no step");
            assert_eq!(a.session.journal.len(), journaled, "and runs nothing");
            assert!(a.edit_scopes.is_empty() && a.settled_previews.is_empty());
            a.run("edit.undo", json!({})).unwrap();
            assert_eq!(steps(&a), base + 1, "Undo takes back the set alone");
        }

        let mut a = app();
        let base = steps(&a);
        feed(&mut a, EditPath::Scope, &[begin(1), update(1, 1.0), update(1, 2.0), commit(1, 3.0)]);
        assert_eq!(steps(&a), base + 1, "a scope nothing settles is one step");

        // A refused value still ends the earlier scope, without adding a step or changing its art.
        let mut a = app();
        let base = steps(&a);
        feed(&mut a, EditPath::Scope, &[begin(1), update(1, 1.0)]);
        let before = a.session.active().unwrap().doc.clone();
        let set = EditEvent::set(Mixed::Same(0.0), 2.0, Arc::from("Rotate"), None);
        apply_event(&mut a, &set, &EditPath::Preview, &mut |a, _, _| {
            assert!(a.run("object.rotate", json!({"angle": "invalid"})).is_err());
        });
        assert_eq!(a.session.active().unwrap().doc, before, "a refused rotation keeps the earlier art");
        assert_eq!(steps(&a), base + 1, "only the earlier scope adds a step");
        assert!(a.edit_scopes.is_empty(), "the refusal leaves no scope open");
        assert!(a.settled_previews.contains(&GestureId::new(1)));
        end_removed(&mut a, &[GestureId::new(1)]);
        assert!(a.settled_previews.is_empty(), "removing the settled field clears its record");
        a.run("edit.undo", json!({})).unwrap();
        assert_eq!(steps(&a), base, "the earlier edit can still be undone");
    }

    /// A settled relative shear ignores later values and keeps its step on Commit or Cancel. An unsettled shear
    /// commits normally, and ending or removing a settled gesture clears its record.
    #[test]
    fn a_settled_relative_transform_applies_only_once() {
        let shear = |a: &mut VectorcraftApp, event: EditEvent<Option<f64>>| {
            apply_number_event(a, &event, &mut |a, angle, phase| {
                crate::panels::live_run(a, "Shear", "object.shear", json!({"angle": angle, "axis": "horizontal"}), phase);
            });
        };
        for (settle, reason) in [(false, None), (true, None), (true, Some(CancelReason::Escape)), (true, Some(CancelReason::Removed))] {
            let (mut a, _, _) = rectangle_app();
            let (mut expected, _, _) = rectangle_app();
            // The independently opened documents can fall on different clock seconds.
            let created = a.session.active().unwrap().doc.metadata.created;
            Arc::make_mut(&mut expected.session.active_mut().unwrap().doc).metadata.created = created;
            let base = steps(&a);
            let id = GestureId::new(1);
            shear(&mut a, EditEvent::begin(id, Mixed::Same(Some(0.0)), Arc::from("Shear"), None));
            shear(&mut a, EditEvent::update(id, Some(10.0)));
            expected.run("object.shear", json!({"angle": 10, "axis": "horizontal"})).unwrap();
            if settle {
                let set = EditEvent::set(Mixed::Same(0.0), 5.0, Arc::from("Rotate"), None);
                apply_event(&mut a, &set, &EditPath::Preview, &mut |a, angle, phase| {
                    crate::panels::live_run(a, "Rotate", "object.rotate", json!({"angle": angle}), phase);
                });
                expected.run("object.rotate", json!({"angle": 5})).unwrap();
                assert_eq!(steps(&a), base + 2, "the shear and rotation each have a step");
                shear(&mut a, EditEvent::update(id, Some(20.0)));
                assert_eq!(a.session.active().unwrap().doc, expected.session.active().unwrap().doc, "a settled update changes nothing");
            }
            match reason {
                Some(CancelReason::Removed) => end_removed(&mut a, &[id]),
                Some(reason) => shear(&mut a, EditEvent::cancel(id, reason, None)),
                None => shear(&mut a, EditEvent::commit(id, Mixed::Same(Some(0.0)), Some(10.0))),
            }
            assert_eq!(steps(&a), base + if settle { 2 } else { 1 });
            assert_eq!(a.session.active().unwrap().doc, expected.session.active().unwrap().doc, "the shear applies once");
            assert!(!a.session.in_interaction());
            assert!(!a.settled_previews.contains(&id));
        }
    }

    /// A number field's blank value takes back the preview its gesture opened, and leaves alone an interaction it did
    /// not open.
    #[test]
    fn a_blank_number_takes_back_only_its_own_preview() {
        let feed_number = |a: &mut VectorcraftApp, events: &[EditEvent<Option<f64>>]| {
            for event in events {
                apply_number_event(a, event, &mut |a, v, phase| rectangle(a, &v, phase));
            }
        };
        let id = GestureId::new(1);
        let mut a = app();
        let base = steps(&a);
        feed_number(&mut a, &[EditEvent::begin(id, Mixed::Same(None), Arc::from("Test"), None), EditEvent::update(id, Some(1.0))]);
        assert!(a.session.in_interaction());
        feed_number(&mut a, &[EditEvent::update(id, None)]);
        assert!(!a.session.in_interaction(), "the blank takes the preview back");
        feed_number(&mut a, &[EditEvent::commit(id, Mixed::Same(None), None)]);
        assert_eq!(steps(&a), base, "and records nothing");

        a.begin_interaction("Other edit").unwrap();
        let other = GestureId::new(2);
        feed_number(
            &mut a,
            &[EditEvent::begin(other, Mixed::Same(None), Arc::from("Test"), None), EditEvent::commit(other, Mixed::Same(None), None)],
        );
        assert!(a.session.in_interaction(), "an interaction the field did not open stays open");
        let third = GestureId::new(3);
        feed_number(
            &mut a,
            &[EditEvent::begin(third, Mixed::Same(None), Arc::from("Test"), None), EditEvent::cancel(third, CancelReason::Escape, None)],
        );
        assert!(a.session.in_interaction(), "an Escape leaves it open too");
        a.session.cancel_interaction().unwrap();

        // An Escape takes back the preview the gesture opened.
        let fourth = GestureId::new(4);
        feed_number(&mut a, &[EditEvent::begin(fourth, Mixed::Same(None), Arc::from("Test"), None), EditEvent::update(fourth, Some(1.0))]);
        assert!(a.session.in_interaction());
        feed_number(&mut a, &[EditEvent::cancel(fourth, CancelReason::Escape, None)]);
        assert!(!a.session.in_interaction(), "the Escape takes the preview back");
        assert!(a.edit_previews.is_empty());
        assert_eq!(steps(&a), base);
    }

    /// Object `id`'s stroke and fill, in the document with [`vectorcraft_engine::DocState::uid`] `uid`.
    fn stroke_and_fill(app: &VectorcraftApp, uid: u64, id: u64) -> (String, String) {
        let st = app.session.documents().iter().find(|st| st.uid == uid).unwrap();
        let n = st.doc.node(vectorcraft_doc::NodeId(id)).unwrap();
        (format!("{:?}", n.appearance.stroke()), format!("{:?}", n.appearance.fill()))
    }

    /// Feeds `events` of a stroke gesture on the Scope path. Each value sets the weight and a dash
    /// of that length, in two commands.
    fn feed_stroke(app: &mut VectorcraftApp, events: &[EditEvent<f64>]) {
        for event in events {
            apply_event(app, event, &EditPath::Scope, &mut |app, v, _| {
                app.run("stroke.set", json!({"weight": v})).unwrap();
                app.run("stroke.set", json!({"dash": [v, v]})).unwrap();
            });
        }
    }

    /// A rectangle's app, its document and the rectangle.
    fn rectangle_app() -> (VectorcraftApp, u64, u64) {
        let mut a = app();
        let id = a.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let uid = a.session.active().unwrap().uid;
        (a, uid, id)
    }

    /// An Escape that ends gesture 1.
    fn escape() -> EditEvent<f64> {
        cancel(1, CancelReason::Escape)
    }

    /// A canceled scope gesture takes back its own edits and keeps a paint command another caller
    /// ran meanwhile, as that command's own undo step, with the paint defaults it left.
    #[test]
    fn a_canceled_scope_keeps_an_edit_made_by_another_command_meanwhile() {
        let red = json!({"color": "#ff0000"});

        let (mut a, uid, id) = rectangle_app();
        let (stroke, fill) = stroke_and_fill(&a, uid, id);
        let base = steps(&a);
        feed_stroke(&mut a, &[begin(1), update(1, 4.0)]);
        a.run("paint.setFill", red.clone()).unwrap();
        let filled = stroke_and_fill(&a, uid, id).1;
        assert_ne!(filled, fill);
        feed_stroke(&mut a, &[update(1, 6.0), escape()]);
        assert_eq!(stroke_and_fill(&a, uid, id), (stroke.clone(), filled.clone()), "the stroke goes back and the fill stays");
        assert_eq!(steps(&a), base + 1, "the fill is one step");
        a.run("edit.undo", json!({})).unwrap();
        assert_eq!(stroke_and_fill(&a, uid, id), (stroke.clone(), fill.clone()), "Undo takes back the fill");

        // A swap changes both the object's paints and the defaults, each once.
        let (mut a, uid, id) = rectangle_app();
        assert!(a.session.prefs.new_art_basic);
        let n = a.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap();
        let swapped = (n.appearance.fill_paint(), n.appearance.stroke_paint());
        let base = steps(&a);
        feed_stroke(&mut a, &[begin(1), update(1, 4.0)]);
        let defaults = a.session.paint.clone();
        a.run("paint.swap", json!({})).unwrap();
        let swapped_defaults = a.session.paint.clone();
        assert_eq!(swapped_defaults.fill, defaults.stroke);
        assert_eq!(swapped_defaults.stroke, defaults.fill);
        feed_stroke(&mut a, &[escape()]);
        assert_eq!(a.session.paint, swapped_defaults, "the defaults keep the other caller's swap");
        let n = a.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap();
        assert_eq!((n.appearance.stroke_paint(), n.appearance.fill_paint()), swapped, "the object's paints are swapped once");
        assert_eq!(steps(&a), base + 1, "the swap is one step");
        a.run("edit.undo", json!({})).unwrap();
        assert_eq!(stroke_and_fill(&a, uid, id), (stroke.clone(), fill.clone()), "Undo takes back the object's swap");

        // A later default-only color stays ahead of the replayed fill in Recent Colors.
        let (mut a, uid, id) = rectangle_app();
        feed_stroke(&mut a, &[begin(1), update(1, 4.0)]);
        a.run("paint.setFill", red.clone()).unwrap();
        feed_stroke(&mut a, &[update(1, 6.0)]);
        let filled = stroke_and_fill(&a, uid, id).1;
        a.run("paint.setStroke", json!({"color": "#0000ff", "defaultsOnly": true})).unwrap();
        let defaults = a.session.paint.clone();
        let recent = a.run("paint.recent", json!({})).unwrap();
        let fill_active = a.session.fill_active;
        feed_stroke(&mut a, &[escape()]);
        assert_eq!(a.session.paint, defaults, "the later defaults stay");
        assert_eq!(a.session.fill_active, fill_active, "the later proxy focus stays");
        assert_eq!(a.run("paint.recent", json!({})).unwrap(), recent, "the last paints and recent color order stay");
        assert_eq!(stroke_and_fill(&a, uid, id), (stroke, filled), "the stroke goes back and the fill stays");
    }

    /// A committed scope gesture keeps a paint command another caller ran meanwhile as that
    /// command's own undo step, before the gesture's step, whether the command ran between two of
    /// the gesture's runs or after the last one.
    #[test]
    fn a_committed_scope_keeps_an_edit_made_by_another_command_meanwhile_as_its_own_step() {
        let red = json!({"color": "#ff0000"});
        for late in [false, true] {
            let (mut a, uid, id) = rectangle_app();
            let (stroke, fill) = stroke_and_fill(&a, uid, id);
            let base = steps(&a);
            feed_stroke(&mut a, &[begin(1), update(1, 4.0)]);
            if late {
                feed_stroke(&mut a, &[update(1, 5.0)]);
            }
            a.run("paint.setFill", red.clone()).unwrap();
            let filled = stroke_and_fill(&a, uid, id).1;
            assert_ne!(filled, fill);
            if !late {
                feed_stroke(&mut a, &[update(1, 5.0)]);
            }
            feed_stroke(&mut a, &[commit(1, 6.0)]);
            let committed = stroke_and_fill(&a, uid, id);
            assert_ne!(committed.0, stroke, "the gesture's stroke stays (late: {late})");
            assert_eq!(committed.1, filled, "the fill stays (late: {late})");
            assert_eq!(steps(&a), base + 2, "the fill and the gesture are two steps (late: {late})");
            a.run("edit.undo", json!({})).unwrap();
            assert_eq!(stroke_and_fill(&a, uid, id), (stroke.clone(), filled.clone()), "Undo takes back the gesture alone (late: {late})");
            a.run("edit.undo", json!({})).unwrap();
            assert_eq!(stroke_and_fill(&a, uid, id), (stroke, fill), "a second Undo takes back the fill (late: {late})");
        }

        // A change that cannot run again keeps one step with every edit in it.
        let (mut a, uid, id) = rectangle_app();
        let original = stroke_and_fill(&a, uid, id);
        let base = steps(&a);
        let center =
            |a: &VectorcraftApp| a.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().center();
        let start = center(&a);
        feed_stroke(&mut a, &[begin(1), update(1, 4.0)]);
        a.run("paint.setFill", red).unwrap();
        a.run("object.move", json!({"dx": 7, "dy": 0})).unwrap();
        feed_stroke(&mut a, &[commit(1, 6.0)]);
        assert_eq!(center(&a).x, start.x + 7.0, "the move stays");
        assert_eq!(steps(&a), base + 1, "the step keeps every edit");
        a.run("edit.undo", json!({})).unwrap();
        assert_eq!(stroke_and_fill(&a, uid, id), original, "one Undo takes back the stroke and the fill");
        assert_eq!(center(&a), start, "and the move");
    }

    /// A replay may succeed with different effects or fail after earlier commands already replayed.
    /// Both outcomes keep the original document, history, journal and paint state on Commit and Escape.
    fn check_dependent_scope_edit(command: &str) {
        for committed in [false, true] {
            let (mut a, uid, id) = rectangle_app();
            let other = a.run("shape.rectangle", json!({"x": 50, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
            a.run("select.set", json!({"ids": [id]})).unwrap();
            a.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
            a.run("appearance.removeItem", json!({"index": 1})).unwrap();
            let original = a.session.active().unwrap().doc.clone();
            let base = steps(&a);
            let profile = |app: &mut VectorcraftApp, _: &f64, _: Live| {
                app.run("stroke.set", json!({"profile": "lens"})).unwrap();
            };
            for event in [begin(1), update(1, 1.0)] {
                apply_event(&mut a, &event, &EditPath::Scope, &mut { profile });
            }
            // This independent fill must be rolled back too if the next replay fails.
            a.run("paint.setFill", json!({"id": other, "color": "#0000ff"})).unwrap();
            apply_event(&mut a, &update(1, 1.0), &EditPath::Scope, &mut { profile });
            let params = if command == "stroke.set" { json!({"id": id, "item": 1, "weight": 8}) } else { json!({}) };
            a.run(command, params).unwrap();
            let expected = a.session.active().unwrap().doc.clone();
            let journal = a.session.journal.clone();
            let paint = a.session.paint.clone();
            let remembered = (a.session.fill_active, a.session.last_solid, a.session.last_gradient.clone(), a.session.recent_colors.clone());
            let event = if committed { commit(1, 1.0) } else { escape() };
            apply_event(&mut a, &event, &EditPath::Scope, &mut { profile });
            assert_eq!(a.session.active().unwrap().doc, expected, "{command}, committed: {committed}");
            assert!(a.session.journal.iter().take(journal.iter().len()).eq(journal.iter()), "the original journal entries survive unchanged");
            assert_eq!(a.session.journal.len(), journal.len() + usize::from(committed), "only Commit adds its final profile command");
            assert_eq!(a.session.paint, paint, "the original defaults survive");
            assert_eq!((a.session.fill_active, a.session.last_solid, a.session.last_gradient.clone(), a.session.recent_colors.clone()), remembered);
            assert_eq!(steps(&a), base + 1, "dependent edits keep the combined step");
            a.run("edit.undo", json!({})).unwrap();
            assert_eq!(a.session.active().unwrap().doc, original, "Undo restores the original artwork in {uid}");
            a.run("edit.redo", json!({})).unwrap();
            assert_eq!(a.session.active().unwrap().doc, expected, "Redo restores every original edit");
        }
    }

    #[test]
    fn scope_replay_preserves_dependent_edits() {
        for command in ["paint.swap", "stroke.weightUp"] {
            check_dependent_scope_edit(command);
        }
    }

    #[test]
    fn scope_replay_recovers_partial_failure() {
        check_dependent_scope_edit("stroke.set");
    }

    /// A canceled scope gesture keeps its step with every edit in it when another caller ran a
    /// command that cannot run again, or changed the selection without a command.
    #[test]
    fn a_canceled_scope_keeps_its_step_after_an_edit_that_cannot_run_again() {
        // Cut also copies the gesture's stroke to the clipboard, so the scope keeps every edit.
        let (mut a, uid, id) = rectangle_app();
        let base = steps(&a);
        feed_stroke(&mut a, &[begin(1), update(1, 4.0)]);
        a.run("edit.cut", json!({})).unwrap();
        let copied = format!("{:?}", a.session.clipboard.nodes);
        feed_stroke(&mut a, &[escape()]);
        assert!(a.session.documents().iter().find(|st| st.uid == uid).unwrap().doc.node(vectorcraft_doc::NodeId(id)).is_none());
        assert_eq!(format!("{:?}", a.session.clipboard.nodes), copied, "Cut keeps the clipboard it left");
        assert_eq!(steps(&a), base + 1, "Cut keeps the scope's step");

        // A change that journaled nothing: the step keeps every edit.
        let (mut a, uid, id) = rectangle_app();
        let base = steps(&a);
        feed_stroke(&mut a, &[begin(1), update(1, 4.0)]);
        let stroked = stroke_and_fill(&a, uid, id).0;
        a.session.active_mut().unwrap().selection = Default::default();
        feed_stroke(&mut a, &[escape()]);
        assert_eq!(stroke_and_fill(&a, uid, id).0, stroked, "the stroke stays");
        assert_eq!(steps(&a), base + 1);
    }

    /// Character settings for new type that another caller chose during a scope gesture stay when the
    /// gesture is canceled. Those the gesture chose go back.
    #[test]
    fn a_canceled_scope_keeps_new_type_settings_chosen_meanwhile() {
        for meanwhile in [false, true] {
            let mut a = app();
            let scrub = |app: &mut VectorcraftApp, v: &f64, _: Live| {
                app.run("text.newTypeStyle", json!({"tracking": v})).unwrap();
            };
            for event in [begin(1), update(1, 50.0)] {
                apply_event(&mut a, &event, &EditPath::Scope, &mut { scrub });
            }
            if meanwhile {
                a.run("text.newTypeStyle", json!({"size": 30})).unwrap();
            }
            apply_event(&mut a, &escape(), &EditPath::Scope, &mut { scrub });
            let expected = if meanwhile { json!({"size": 30.0, "tracking": 50.0}) } else { json!({}) };
            assert_eq!(a.run("text.newTypeStyle", json!({})).unwrap()["attrs"], expected);
            assert_eq!(a.session.journal.iter().filter(|(id, _)| id == "text.newTypeStyle").count(), if meanwhile { 2 } else { 0 });
        }
    }

    /// A dialog's preview of settings for new type is no choice of another caller's, so the canceled
    /// gesture still goes back.
    #[test]
    fn a_canceled_scope_goes_back_under_a_preview_of_new_type_settings() {
        let (mut a, uid, id) = rectangle_app();
        let original = stroke_and_fill(&a, uid, id);
        feed_stroke(&mut a, &[begin(1), update(1, 4.0)]);
        a.session.begin_interaction("Warichu").unwrap();
        a.session.preview("text.newTypeStyle", &json!({"tracking": 50})).unwrap();
        feed_stroke(&mut a, &[escape()]);
        assert_eq!(stroke_and_fill(&a, uid, id), original);
    }

    /// A command another caller ran in another document stays as it is through a canceled scope
    /// gesture. A cancel with another document active keeps the scope's step with every edit in it.
    #[test]
    fn a_canceled_scope_with_another_document() {
        // A command that opened another document leaves the scope's document as it was: the stroke
        // goes back and the new document stays open.
        let (mut a, uid, id) = rectangle_app();
        let stroke = stroke_and_fill(&a, uid, id).0;
        feed_stroke(&mut a, &[begin(1), update(1, 4.0)]);
        a.run("file.new", json!({"width": 50, "height": 50})).unwrap();
        feed_stroke(&mut a, &[escape()]);
        assert_eq!(a.session.documents().len(), 2, "the new document stays open");
        assert_eq!(stroke_and_fill(&a, uid, id).0, stroke, "the stroke goes back");

        // A command run in the scope's document, then another document active at the cancel: the
        // step keeps every edit.
        assert!(a.session.set_active(0));
        feed_stroke(&mut a, &[begin(1), update(1, 6.0)]);
        a.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
        feed_stroke(&mut a, &[update(1, 7.0)]);
        let edited = stroke_and_fill(&a, uid, id);
        assert!(a.session.set_active(1));
        feed_stroke(&mut a, &[escape()]);
        assert_eq!(stroke_and_fill(&a, uid, id), edited, "the stroke and the fill stay");
    }

    /// A command another caller ran that left the document as it was keeps its effect through a
    /// canceled scope gesture and does not run again.
    #[test]
    fn a_canceled_scope_runs_a_command_that_left_the_document_as_it_was_once() {
        let (mut a, uid, id) = rectangle_app();
        let (stroke, fill) = stroke_and_fill(&a, uid, id);
        let base = steps(&a);
        let fill_active = a.session.fill_active;
        feed_stroke(&mut a, &[begin(1), update(1, 4.0)]);
        a.run("paint.toggleActive", json!({})).unwrap();
        feed_stroke(&mut a, &[escape()]);
        assert_eq!(a.session.fill_active, !fill_active, "the toggle stays");
        assert_eq!(stroke_and_fill(&a, uid, id), (stroke.clone(), fill), "the stroke goes back");
        assert_eq!(steps(&a), base);

        // A later toggle keeps its effect when an earlier fill would otherwise run again.
        let (mut a, uid, id) = rectangle_app();
        feed_stroke(&mut a, &[begin(1), update(1, 4.0)]);
        a.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
        feed_stroke(&mut a, &[update(1, 6.0)]);
        let filled = stroke_and_fill(&a, uid, id).1;
        let fill_active = a.session.fill_active;
        a.run("paint.toggleActive", json!({})).unwrap();
        feed_stroke(&mut a, &[escape()]);
        assert_eq!(a.session.fill_active, !fill_active, "the later toggle stays");
        assert_eq!(stroke_and_fill(&a, uid, id), (stroke, filled), "the stroke goes back and the fill stays");
    }

    /// A batch another caller ran keeps the canceled scope gesture's step with every edit in it, and
    /// none of its commands runs again.
    #[test]
    fn a_canceled_scope_keeps_its_step_after_a_batch() {
        let red = json!({"color": "#ff0000"});
        // A batch can change the document and state outside its undo step: every edit stays.
        let (mut a, uid, id) = rectangle_app();
        let fill = stroke_and_fill(&a, uid, id).1;
        let base = steps(&a);
        let fill_active = a.session.fill_active;
        feed_stroke(&mut a, &[begin(1), update(1, 4.0)]);
        a.run(
            "command.batch",
            json!({"commands": [
                {"command": "paint.toggleActive", "params": {}},
                {"command": "paint.setFill", "params": {"color": "#ff0000", "focus": false}}
            ]}),
        )
        .unwrap();
        let edited = stroke_and_fill(&a, uid, id);
        assert_ne!(edited.1, fill);
        feed_stroke(&mut a, &[escape()]);
        assert_eq!(a.session.fill_active, !fill_active, "the batch's toggle stays");
        assert_eq!(stroke_and_fill(&a, uid, id), edited, "the stroke and fill stay");
        assert_eq!(steps(&a), base + 1, "the scope keeps its step");

        // A batch that edits two documents and returns to the first runs only once.
        let (mut a, uid, id) = rectangle_app();
        a.run("file.new", json!({"width": 50, "height": 50})).unwrap();
        let other = a.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 5, "height": 5})).unwrap()["id"].as_u64().unwrap();
        let position =
            |a: &VectorcraftApp| a.session.documents()[1].doc.node(vectorcraft_doc::NodeId(other)).unwrap().geometric_bounds().unwrap().center();
        let before = position(&a);
        assert!(a.session.set_active(0));
        let base = steps(&a);
        feed_stroke(&mut a, &[begin(1), update(1, 4.0)]);
        a.run(
            "command.batch",
            json!({"commands": [
                {"command": "paint.setFill", "params": red.clone()},
                {"command": "document.activate", "params": {"index": 1}},
                {"command": "object.move", "params": {"dx": 7, "dy": 0}},
                {"command": "document.activate", "params": {"index": 0}}
            ]}),
        )
        .unwrap();
        let moved = position(&a);
        assert_eq!(moved.x, before.x + 7.0);
        let edited = stroke_and_fill(&a, uid, id);
        let journaled = a.session.journal.len();
        feed_stroke(&mut a, &[escape()]);
        assert_eq!(position(&a), moved, "the other document's object moves once");
        assert_eq!(stroke_and_fill(&a, uid, id), edited, "the scope keeps every edit");
        assert_eq!(steps(&a), base + 1);
        assert_eq!(a.session.journal.len(), journaled, "the batch stays in the journal once");
    }

    /// Feeds `events` of an opacity gesture on the Scope path. Each value sets half of it first, so every run edits.
    fn feed_opacity(app: &mut VectorcraftApp, events: &[EditEvent<f64>]) {
        for event in events {
            apply_event(app, event, &EditPath::Scope, &mut |app, v, _| {
                for opacity in [v / 2.0, *v] {
                    app.run("object.setProps", json!({"opacity": opacity})).unwrap();
                }
            });
        }
    }

    /// The ends of gesture 1 that keep its edits: its commit with `v`, a document that moved under it, another
    /// gesture's value and its field going away.
    const KEEPING_ENDS: [fn(&mut VectorcraftApp, f64); 4] = [
        |app, v| feed_opacity(app, &[commit(1, v)]),
        |app, _| feed_opacity(app, &[cancel(1, CancelReason::UndoDuringGesture)]),
        |app, _| settle_other_preview(app, None),
        |app, _| end_removed(app, &[GestureId::new(1)]),
    ];

    /// A scope gesture that ends on the value it began with leaves no undo step and no journal entry, and the redo
    /// steps from before it stay. Ending on another value, it is one step.
    #[test]
    fn a_scope_gesture_that_returns_to_its_start_leaves_no_step() {
        for (n, end) in KEEPING_ENDS.into_iter().enumerate() {
            let (mut a, _, _) = rectangle_app();
            a.run("object.move", json!({"dx": 5, "dy": 0})).unwrap();
            a.run("edit.undo", json!({})).unwrap();
            let state = |a: &VectorcraftApp| {
                let st = a.session.active().unwrap();
                (st.history.undo.len(), st.history.redo.len(), a.session.journal.len(), st.history_restores)
            };
            let (before, doc) = (state(&a), a.session.active().unwrap().doc.clone());
            feed_opacity(&mut a, &[begin(1), update(1, 60.0)]);
            assert_ne!(a.session.active().unwrap().doc, doc, "end {n}: the gesture shows its value");
            feed_opacity(&mut a, &[update(1, 100.0)]);
            end(&mut a, 100.0);
            assert!(a.edit_scopes.is_empty(), "end {n}");
            assert_eq!(state(&a), before, "end {n}: undo and redo steps, journal entries and restores");
            a.run("edit.redo", json!({})).unwrap();
            assert_ne!(a.session.active().unwrap().doc, doc, "end {n}: Redo makes the earlier move again");

            let (mut a, _, _) = rectangle_app();
            let base = steps(&a);
            feed_opacity(&mut a, &[begin(1), update(1, 60.0)]);
            end(&mut a, 60.0);
            assert_eq!(steps(&a), base + 1, "end {n}: another value is one step");
        }
    }

    /// A scope gesture that returns to its start keeps its step when another caller ran a command in it whose effect
    /// lies outside the document, so that command stays in the journal.
    #[test]
    fn a_scope_gesture_that_returns_to_its_start_keeps_another_callers_command() {
        for (n, end) in KEEPING_ENDS.into_iter().enumerate() {
            let (mut a, _, _) = rectangle_app();
            let base = steps(&a);
            feed_opacity(&mut a, &[begin(1), update(1, 60.0), update(1, 100.0)]);
            a.run("edit.copy", json!({})).unwrap();
            end(&mut a, 100.0);
            assert_eq!(steps(&a), base + 1, "end {n}");
            assert!(a.session.journal.iter().any(|(id, _)| id == "edit.copy"), "end {n}: Copy stays in the journal");
        }
    }

    /// While an action records, a scope gesture that returns to its start keeps its step and its commands in the
    /// journal, which the action's steps come from.
    #[test]
    fn a_scope_gesture_that_returns_to_its_start_stays_in_a_recording() {
        for (n, end) in KEEPING_ENDS.into_iter().enumerate() {
            let (mut a, _, _) = rectangle_app();
            a.run(crate::panels::actions::START_RECORDING, json!({})).unwrap();
            let (base, start) = (steps(&a), crate::panels::actions::recording_start(&a).unwrap());
            feed_opacity(&mut a, &[begin(1), update(1, 60.0), update(1, 100.0)]);
            end(&mut a, 100.0);
            assert_eq!(steps(&a), base + 1, "end {n}");
            let recorded = a.session.journal_for_action(start);
            assert_eq!(recorded.last().map(|(id, p)| (id.as_str(), p["opacity"].as_f64())), Some(("object.setProps", Some(100.0))), "end {n}");
        }
    }

    /// When a commit runs another caller's command again as its own step, the gesture adds a step only if its value
    /// changes something.
    #[test]
    fn a_commit_that_changes_nothing_after_a_replayed_command_adds_no_step() {
        for (value, added) in [(100.0, 1), (80.0, 2)] {
            let (mut a, uid, id) = rectangle_app();
            let fill = stroke_and_fill(&a, uid, id).1;
            let base = steps(&a);
            feed_opacity(&mut a, &[begin(1), update(1, 60.0)]);
            a.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
            feed_opacity(&mut a, &[commit(1, value)]);
            assert_ne!(stroke_and_fill(&a, uid, id).1, fill, "{value}: the fill stays");
            assert_eq!(steps(&a), base + added, "{value}");
        }
    }

    /// A canceled scope gesture with no other command run in it is taken back with no step. After
    /// another caller removed journal entries (a canceled undo group), the gesture goes on and its
    /// Escape runs nothing again.
    #[test]
    fn a_canceled_scope_alone_or_after_removed_entries() {
        let (mut a, uid, id) = rectangle_app();
        let original = stroke_and_fill(&a, uid, id);
        let base = steps(&a);
        feed_stroke(&mut a, &[begin(1), update(1, 4.0), escape()]);
        assert_eq!(stroke_and_fill(&a, uid, id), original, "Escape takes the stroke back");
        assert_eq!(steps(&a), base, "and records no step");

        let (mut a, _, _) = rectangle_app();
        feed_stroke(&mut a, &[begin(1), update(1, 4.0)]);
        a.run("edit.undoGroup.end", json!({"cancel": true})).unwrap();
        let journaled = a.session.journal.len();
        feed_stroke(&mut a, &[update(1, 5.0), escape()]);
        assert_eq!(a.session.journal.len(), journaled + 2, "the journal holds the gesture's two commands");
    }

    /// Two selected rectangles with strokes of 4 pt and 7 pt.
    fn two_weights() -> (VectorcraftApp, [NodeId; 2]) {
        let mut a = app();
        let ids = [(10, 4), (50, 7)].map(|(x, weight)| {
            let id = a.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
            a.run("stroke.set", json!({"weight": weight})).unwrap();
            NodeId(id)
        });
        a.run("select.set", json!({"ids": ids.map(|id| id.0)})).unwrap();
        (a, ids)
    }

    /// The stroke weights of `ids`.
    fn weights(app: &VectorcraftApp, ids: [NodeId; 2]) -> [f64; 2] {
        let doc = &app.session.active().unwrap().doc;
        ids.map(|id| doc.node(id).unwrap().appearance.stroke_width())
    }

    /// Feeds one event of a number field that sets the stroke weight of the selection.
    fn feed_weight(app: &mut VectorcraftApp, event: EditEvent<Option<f64>>) {
        apply_scoped_number(app, &EditEvents::from(event), |app, v| {
            app.run("stroke.set", json!({"weight": v})).unwrap();
        });
    }

    /// Begins gesture 1 in a number field that is blank because the selected objects differ.
    fn begin_blank(app: &mut VectorcraftApp) {
        feed_weight(app, EditEvent::begin(GestureId::new(1), Mixed::Same(None), Arc::from("Test"), None));
    }

    /// A number field cleared while it is typed in gives each object its own number back at once, and the field keeps its
    /// edit target. The next number goes on with the same edit, which is one undo step. A field left blank makes none.
    #[test]
    fn clearing_a_number_gives_each_object_its_own_back() {
        let id = GestureId::new(1);
        for last in [None, Some(3.0)] {
            let (mut a, ids) = two_weights();
            let state = |a: &VectorcraftApp| {
                let st = a.session.active().unwrap();
                (st.doc.clone(), st.history_restores)
            };
            let (before, base) = (state(&a), steps(&a));
            begin_blank(&mut a);
            feed_weight(&mut a, EditEvent::update(id, Some(11.0)));
            assert_eq!(weights(&a, ids), [11.0; 2]);
            feed_weight(&mut a, EditEvent::update(id, None));
            assert_eq!(weights(&a, ids), [4.0, 7.0]);
            assert!(state(&a) == before, "{last:?}: the document and its restore count");
            if last.is_some() {
                feed_weight(&mut a, EditEvent::update(id, last));
            }
            feed_weight(&mut a, EditEvent::commit(id, Mixed::Same(None), last));
            assert!(a.edit_scopes.is_empty(), "{last:?}");
            assert_eq!(steps(&a), base + usize::from(last.is_some()), "{last:?}");
            if let Some(weight) = last {
                assert_eq!(weights(&a, ids), [weight; 2]);
                a.run("edit.undo", json!({})).unwrap();
            }
            assert_eq!(weights(&a, ids), [4.0, 7.0], "{last:?}");
        }
    }

    /// A command another caller ran while a number field is typed in stays when the field is cleared, as an undo step of its
    /// own. The typed number stays with it until the edit ends, and then each object has its own number back.
    #[test]
    fn clearing_a_number_keeps_another_callers_command() {
        let id = GestureId::new(1);
        let (mut a, ids) = two_weights();
        let uid = a.session.active().unwrap().uid;
        let fills = |a: &VectorcraftApp| ids.map(|id| stroke_and_fill(a, uid, id.0).1);
        let base = steps(&a);
        begin_blank(&mut a);
        feed_weight(&mut a, EditEvent::update(id, Some(11.0)));
        let before = fills(&a);
        a.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
        let filled = fills(&a);
        assert_ne!(filled, before);
        feed_weight(&mut a, EditEvent::update(id, None));
        assert_eq!((weights(&a, ids), fills(&a)), ([11.0; 2], filled.clone()));
        feed_weight(&mut a, EditEvent::commit(id, Mixed::Same(None), None));
        assert_eq!((weights(&a, ids), fills(&a)), ([4.0, 7.0], filled));
        assert_eq!(steps(&a), base + 1);
    }
}
