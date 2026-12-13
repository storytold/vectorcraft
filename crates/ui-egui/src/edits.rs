//! Applying the edits a framework component reports to the document, one undo step per gesture.

use std::sync::{Arc, Weak};

use craft::behavior::{CancelReason, EditEvent, GestureId};
use craft::ui::contract::EditResponse;
use vectorcraft_doc::{Document, Selection};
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
    /// The document and its selection as the gesture's last run, or the scope's start, left them.
    seen: Option<(Arc<Document>, Selection)>,
    /// The commands other callers ran in the scope that changed its document or selection, in order.
    others: Vec<OtherEdit>,
    /// Whether a change landed in the scope that cannot run again. That is the case for:
    /// - a change that journaled nothing;
    /// - journal entries changed, removed or already let go;
    /// - a command run while another document was active;
    /// - several commands between two of the gesture's runs that changed the document;
    /// - a command that [`replayable_entry`] does not list.
    unplayable: bool,
}

/// The engine interaction an [`EditPath::Preview`] gesture opens and its last preview count.
pub(crate) struct OpenPreview {
    /// The interaction's document ([`vectorcraft_engine::DocState::uid`]).
    uid: u64,
    /// The interaction's selection snapshot, which no other interaction shares.
    selection: Weak<Selection>,
    /// The session's preview count after the gesture's last preview in this interaction.
    preview: u64,
}

/// The active document's open interaction, as an [`OpenPreview`].
fn open_preview(app: &VectorcraftApp) -> Option<OpenPreview> {
    let st = app.session.active()?;
    let interaction = st.interaction.as_ref()?;
    Some(OpenPreview { uid: st.uid, selection: Arc::downgrade(&interaction.selection), preview: app.session.preview_count() })
}

/// Whether `open` is the active document's open interaction.
pub(crate) fn is_open(open: &OpenPreview, app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| {
        st.uid == open.uid && st.interaction.as_ref().is_some_and(|interaction| open.selection.as_ptr() == Arc::as_ptr(&interaction.selection))
    })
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

/// The document with [`vectorcraft_engine::DocState::uid`] `uid` and its selection, as they are now.
fn doc_state(app: &VectorcraftApp, uid: Option<u64>) -> Option<(Arc<Document>, Selection)> {
    let st = app.session.documents().iter().find(|st| Some(st.uid) == uid)?;
    Some((st.doc.clone(), st.selection.clone()))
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
/// when it changed the scope's document or selection, and any change that cannot run again
/// ([`OpenScope::unplayable`]). A command that left the document and its selection as they were
/// keeps its effect when the scope ends and is not run again; when it is not one [`replayable_entry`]
/// lists and an earlier command is to run again, the scope keeps every edit.
fn note_other_edits(app: &mut VectorcraftApp, id: &GestureId) {
    let Some((uid, (len, rewrites))) = app.edit_scopes.get(id).map(|open| (open.uid, open.journaled)) else { return };
    let (now_len, now_rewrites) = journal_mark(app);
    let entries = app.session.journal.since(len).to_vec();
    let elsewhere = app.session.active().map(|st| st.uid) != uid;
    let now = doc_state(app, uid);
    let Some(open) = app.edit_scopes.get_mut(id) else { return };
    let changed = match (&open.seen, &now) {
        (Some((a, sa)), Some((b, sb))) => !(Arc::ptr_eq(a, b) || **a == **b) || sa != sb,
        (None, None) => false,
        _ => true,
    };
    let rewritten = now_rewrites != rewrites || now_len < len || entries.len() != now_len - len;
    let ran = entries.len();
    let unlisted = entries.iter().any(|entry| !replayable_entry(entry));
    if rewritten || (unlisted && (changed || !open.others.is_empty())) || (changed && (ran != 1 || elsewhere)) {
        open.unplayable = true;
    } else if changed && let (Some((before, _)), Some((after, _))) = (&open.seen, &now) {
        open.others.push(OtherEdit { entry: entries[0].clone(), before: before.clone(), after: after.clone() });
    }
    open.journaled = (now_len, now_rewrites);
    open.seen = now;
}

/// Records in the scope of gesture `id` what the journal, the document and its selection are now.
fn note_own_edit(app: &mut VectorcraftApp, id: &GestureId) {
    let Some(uid) = app.edit_scopes.get(id).map(|open| open.uid) else { return };
    let mark = journal_mark(app);
    let now = doc_state(app, uid);
    if let Some(open) = app.edit_scopes.get_mut(id) {
        open.journaled = mark;
        open.seen = now;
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

/// Applies one event. Only the events of the pass that received the input are applied, so a rerun
/// pass gives none and nothing runs twice.
pub(crate) fn apply_event<V: Clone>(
    app: &mut VectorcraftApp,
    event: &EditEvent<V>,
    path: &EditPath,
    apply: &mut impl FnMut(&mut VectorcraftApp, &V, Live),
) {
    let scoped = *path == EditPath::Scope;
    match event {
        EditEvent::Begin { id, .. } => {
            if scoped && let Some(scope) = app.session.begin_undo_scope() {
                let uid = app.session.active().map(|st| st.uid);
                let journaled = journal_mark(app);
                let seen = doc_state(app, uid);
                app.edit_scopes.insert(*id, OpenScope { scope, uid, journaled, seen, others: vec![], unplayable: false });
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
                    let opened = before.is_none_or(|before| before.uid != open.uid || !before.selection.ptr_eq(&open.selection));
                    if opened {
                        app.edit_previews.insert(*id, open);
                    } else if let Some(recorded) = app.edit_previews.get_mut(id)
                        && recorded.uid == open.uid
                        && recorded.selection.ptr_eq(&open.selection)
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
                    app.session.end_undo_scope(open.scope, false);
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
/// immediately before the cancel.
fn cancel_scope(app: &mut VectorcraftApp, open: OpenScope, reason: CancelReason) {
    if reason.document_moved() {
        app.session.end_undo_scope(open.scope, false);
    } else if let Some(open) = take_back_scope(app, open) {
        app.session.end_undo_scope(open.scope, false);
    }
}

/// Ends the scope `open` of a gesture that committed with value `after` while other callers ran
/// commands in it ([`OpenScope::others`]): the scope's undo step is taken back, those commands run
/// again, in order, each as its own undo step, and `after` is then applied as the gesture's one
/// step. When those commands cannot run again ([`OpenScope::unplayable`], or another document is
/// active, rollback would cut another document's journal entries, or replay fails or changes its
/// effects), `after` is applied and the scope's step keeps every edit.
fn commit_scope<V>(app: &mut VectorcraftApp, open: OpenScope, after: &V, apply: &mut impl FnMut(&mut VectorcraftApp, &V, Live)) {
    match take_back_scope(app, open) {
        None => {
            let scope = app.session.begin_undo_scope();
            apply(app, after, Live::Released);
            if let Some(scope) = scope {
                app.session.end_undo_scope(scope, false);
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
/// Container shape changes are compared as a whole, conservatively keeping the combined step.
fn same_effect(original_before: &Document, original_after: &Document, before: &Document, after: &Document) -> bool {
    fn writes(a: &serde_json::Value, b: &serde_json::Value, c: &serde_json::Value, d: &serde_json::Value) -> bool {
        use serde_json::Value;
        if (a == b && c == d) || b == d {
            return true;
        }
        match (a, b, c, d) {
            (Value::Object(a), Value::Object(b), Value::Object(c), Value::Object(d))
                if a.keys().eq(b.keys()) && a.keys().eq(c.keys()) && a.keys().eq(d.keys()) =>
            {
                a.iter().all(|(k, a)| writes(a, &b[k], &c[k], &d[k]))
            }
            (Value::Array(a), Value::Array(b), Value::Array(c), Value::Array(d))
                if a.len() == b.len() && a.len() == c.len() && a.len() == d.len() =>
            {
                a.iter().zip(b).zip(c).zip(d).all(|(((a, b), c), d)| writes(a, b, c, d))
            }
            _ => false,
        }
    }
    let values = [original_before, original_after, before, after].map(serde_json::to_value);
    match values {
        [Ok(a), Ok(b), Ok(c), Ok(d)] => writes(&a, &b, &c, &d),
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

/// Ends gestures whose component disappears while they run (`FrameOutput::removed_gestures`),
/// whose `Cancel` never arrives. The Layers panel's sweep of a removed gesture ends first. Removed undo scopes end
/// next, keeping their edits as steps,
/// then the Gradient panel's Location field cleans up its tracked stop, then preview records end.
/// Each removed preview record is removed. Its interaction commits only if the gesture still owns
/// it, its last preview count matches the session's count, and no tool drag begins or joins it.
/// The Gradient ramp then clears its tracking and settles selection if its preview committed.
/// A preview another edit runs or queues afterward stays open for that edit. An interaction a tool
/// drag begins or joins stays open for that drag. A joining gesture records nothing.
pub(crate) fn end_removed(app: &mut VectorcraftApp, removed: &[GestureId]) {
    crate::panels::layers::end_removed_sweep(app, removed);
    for id in removed {
        if let Some(open) = app.edit_scopes.remove(id) {
            app.session.end_undo_scope(open.scope, false);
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
/// component went away, which keep what was previewed.
pub(crate) fn end_preview(app: &mut VectorcraftApp, reason: CancelReason) {
    if !app.session.in_interaction() {
        return;
    }
    let keep = reason.document_moved() || reason == CancelReason::Removed;
    let ended = if keep { app.session.commit_interaction() } else { app.session.cancel_interaction() };
    if let Err(e) = ended {
        app.ui.status = e.to_string();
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
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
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

    /// Removing either gesture leaves a joining gesture's preview open without an undo step.
    #[test]
    fn a_removed_preview_gesture_leaves_a_joining_gestures_preview_open() {
        let mut a = app();
        let base = steps(&a);
        feed(&mut a, EditPath::Preview, &[begin(1), update(1, 1.0)]);
        feed(&mut a, EditPath::Preview, &[begin(2), update(2, 2.0)]);

        end_removed(&mut a, &[GestureId::new(1)]);
        assert!(a.session.in_interaction(), "the joining gesture's later preview stays open");
        assert_eq!(steps(&a), base, "removing the gesture that opened the interaction adds no step");

        end_removed(&mut a, &[GestureId::new(2)]);
        assert!(a.session.in_interaction(), "the joining gesture does not own the interaction");
        assert_eq!(steps(&a), base, "removing the joining gesture adds no step");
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

    /// A gesture that writes nothing leaves the preview open for the gesture that writes it on removal.
    #[test]
    fn a_joining_preview_gesture_without_a_write_leaves_the_preview_open() {
        let mut a = app();
        let base = steps(&a);
        feed(&mut a, EditPath::Preview, &[begin(1), update(1, 1.0)]);
        for event in [begin(2), update(2, 2.0)] {
            apply_event(&mut a, &event, &EditPath::Preview, &mut |_, _, _| {});
        }

        end_removed(&mut a, &[GestureId::new(2)]);
        assert!(a.session.in_interaction(), "removing the gesture that writes nothing leaves the preview open");
        assert_eq!(steps(&a), base, "removing the gesture that writes nothing adds no step");

        end_removed(&mut a, &[GestureId::new(1)]);
        assert!(!a.session.in_interaction(), "the remaining gesture's removal ends the preview");
        assert_eq!(steps(&a), base + 1, "the preview is one step");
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
}
