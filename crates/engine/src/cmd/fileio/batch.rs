//! `command.batch`: several commands as one undo step (in each document they edit).

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::Document;

use super::super::actionstudio::{StepOrigins, record_step, take_origin};
use super::super::prefscmds::SavedPrefs;
use super::super::relative_point::RelativePoint;
use super::super::{Result, Session, bad};
use crate::history::{BatchBegan, Holds};
use crate::interaction::BatchStash;
use crate::{BatchStepGroups, DocState, EngineError};

pub(crate) use vectorcraft_script::actions::{KEEP_NEW_ART_PAINTS, RESTORED_SELECTION};

/// Journal metadata for a preview, and the commands run inside it, that a command from outside the interaction took
/// off the document ([`crate::Session::put_back_interaction`]). A replay runs the steps and then puts back the
/// new-art paints, the swatch change record, the selected gradient marks and Appearance row, and the art, the
/// selection, the undo history and open undo group, the current layer, the highlighted rows and variable and the
/// isolation of the document active when the batch began. The preview's paint does not go into Recent Colors. What the
/// steps did elsewhere, such as a copy to the clipboard or a saved file, stays unless
/// [`PREVIEW_OUTPUT_ONLY`] is set. The Caps Lock override the host set stays. Only a replay reads it.
pub(crate) const DISCARDED_PREVIEW: &str = "discardedPreview";
/// Journal metadata for a discarded preview replayed before a save solely to write its output files.
/// The buffered edits still replay when the preview is kept or discarded, so restore their session state.
pub(crate) const PREVIEW_OUTPUT_ONLY: &str = "previewOutputOnly";
/// A batch step whose file output an earlier journal entry already wrote. Action recording removes this flag.
pub(crate) const PREVIEW_OUTPUT_RECORDED: &str = "previewOutputRecorded";
/// Journal metadata next to [`DISCARDED_PREVIEW`]: the live preview left the art as it was, so the dates a save inside
/// it stamped stayed on the document. A replay puts the art back and keeps the created and modified dates the steps
/// left.
pub(crate) const PREVIEW_KEPT_ART: &str = "previewKeptArt";

/// Journal metadata for a kept transform preview followed by commands run directly inside it.
pub(crate) const REPEAT_COMMITTED_TRANSFORM: &str = "repeatCommittedTransform";
/// Journal metadata for a batch whose `standalonePaints` steps each updated the last color, the last gradient and the
/// recent colors. A kept preview remembered only its last paint, as did every batch of an older version, so a replay of
/// an entry without it does too. Only a replay reads it.
pub(crate) const REMEMBERS_EACH_PAINT: &str = "remembersEachPaint";
/// Journal metadata for a batch that plays on in an action that plays in several batches: its Transform Again steps can
/// repeat a transform of the batches before it. Only a replay reads it.
pub(crate) const CONTINUES_ACTION: &str = "continuesAction";

/// Whether the batch with params `p` plays on in an action that an earlier batch began ([`Session::set_action_art`]),
/// and a transform of an earlier batch is there to repeat.
fn continues_action(s: &Session, p: &Value) -> bool {
    s.docs.iter().any(|st| st.batch_transform_again.is_some())
        && s.action_art.as_ref().map_or_else(|| s.replaying && p[CONTINUES_ACTION] == true, crate::action_art::ActionArt::has_played)
}

/// Notes in the journal entry of a batch whether it `continues` an action.
fn note_continued_action(entry: &mut Value, continues: bool) {
    if continues {
        entry[CONTINUES_ACTION] = json!(true);
    } else if let Some(o) = entry.as_object_mut() {
        o.remove(CONTINUES_ACTION);
    }
}

/// The index of the last step in `cmds` that goes through the undo history ([`moves_history`]). `None` in a preview,
/// which records no undo step.
fn last_history_move(s: &Session, cmds: &[Value]) -> Option<usize> {
    if s.previewing {
        return None;
    }
    cmds.iter().rposition(moves_history)
}

/// Whether the batch step `step` is an Undo or Redo, or an `action.batch` that has one among its own steps.
fn moves_history(step: &Value) -> bool {
    match step["command"].as_str() {
        Some("edit.undo" | "edit.redo") => true,
        Some("action.batch") => step["params"]["commands"].as_array().is_some_and(|steps| steps.iter().any(moves_history)),
        _ => false,
    }
}

/// An undo group that is open while a batch runs.
struct OpenGroup {
    /// Its document ([`DocState::uid`]).
    uid: u64,
    /// [`crate::UndoGroup::id`].
    id: Arc<()>,
    /// Whether it was open before the batch.
    earlier: bool,
    /// No step that the batch resolved before this one belongs to the group.
    from: usize,
}

/// The undo groups that are open while a batch runs, each with its first step in the batch's journal entry.
struct OpenGroups(Vec<OpenGroup>);

impl OpenGroups {
    /// The groups open as the batch starts.
    fn at_start(s: &Session) -> Self {
        let mut groups = Self(Vec::new());
        groups.add_begun(s, true, 0);
        groups
    }

    fn add_begun(&mut self, s: &Session, earlier: bool, from: usize) {
        for st in &s.docs {
            if let Some(group) = &st.undo_group
                && !self.0.iter().any(|open| Arc::ptr_eq(&open.id, &group.id))
            {
                self.0.push(OpenGroup { uid: st.uid, id: group.id.clone(), earlier, from });
            }
        }
    }

    /// Whether what the steps before `step` changed is an undo step of its own because `step` begins or ends a group.
    /// A group that begins and ends in the batch without a cancel stays in the batch's undo step, so its end is not such
    /// a step.
    fn ends_undo_step(&self, step: &Value) -> bool {
        match step["command"].as_str() {
            Some("edit.undoGroup.begin") => true,
            Some("edit.undoGroup.end") => step["params"]["cancel"] == true || self.0.iter().any(|open| open.earlier),
            _ => false,
        }
    }

    /// After a step ran: the steps in `resolved` of a group that the step closed belong to no group anymore. A group that
    /// was open before the batch loses its begin and its other entries in the journal when it is canceled, so its steps
    /// go too. A group begun in the batch keeps them, with the steps that begin and end it.
    fn follow(&mut self, s: &Session, resolved: &mut Vec<ResolvedStep>) {
        let is_open = |group: &OpenGroup| {
            s.docs.iter().any(|st| st.uid == group.uid && st.undo_group.as_ref().is_some_and(|open| Arc::ptr_eq(&open.id, &group.id)))
        };
        let (open, closed): (Vec<_>, Vec<_>) = std::mem::take(&mut self.0).into_iter().partition(is_open);
        self.0 = open;
        for group in closed {
            let canceled = s.batch_stash.as_ref().filter(|_| group.earlier).and_then(|stash| stash.canceled_group(&group.id));
            let Some(restored) = canceled else {
                for (_, groups, _) in resolved.iter_mut().skip(group.from) {
                    leave_group(groups, group.uid);
                }
                continue;
            };
            let steps = resolved.len();
            resolved.retain_mut(|step| keep_without_group(step, group.uid, restored));
            for open in &mut self.0 {
                open.from = open.from.saturating_sub(steps - resolved.len());
            }
        }
        self.add_begun(s, false, resolved.len());
    }
}

/// Takes a batch step out of the undo group of document `uid`.
fn leave_group(groups: &mut BatchStepGroups, uid: u64) {
    match groups {
        BatchStepGroups::Command { documents, history_move, .. } => {
            documents.retain(|document| *document != uid);
            *history_move = history_move.filter(|document| *document != uid);
        }
        BatchStepGroups::Selection(group) => *group = group.filter(|document| *document != uid),
    }
}

/// Whether a batch's journal entry keeps `step` once the undo group of document `uid` is canceled. A step of the group
/// that changed the active document becomes that change. A selection goes when the cancel `restored` the one from before
/// the group.
fn keep_without_group(step: &mut ResolvedStep, uid: u64, restored: bool) -> bool {
    let (command, groups, origin) = step;
    match groups {
        BatchStepGroups::Command { documents, switched, .. } if documents.contains(&uid) => {
            let Some(index) = *switched else { return false };
            *command = json!({ "command": "document.activate", "params": { "index": index } });
            documents.clear();
            *origin = None;
            true
        }
        BatchStepGroups::Selection(Some(group)) if *group == uid => {
            leave_group(groups, uid);
            !restored
        }
        _ => {
            leave_group(groups, uid);
            true
        }
    }
}

/// Keeps what the steps of a batch changed so far as an undo step of its own, before a step that uses the undo history or
/// begins or ends an undo group.
fn keep_steps_apart(s: &mut Session) {
    let paint = s.paint.clone();
    for st in &mut s.docs {
        if let Some(it) = st.interaction.take() {
            st.keep_batch_steps(it, &paint);
        }
    }
}

/// After a step of a batch: notes the paint that waits for the recent colors, for a later cancel of an undo group.
/// `group` is the document that the step started in, when an undo group was open there: its paints go with the group.
/// When no group is open after the step, no cancel can take the waiting paint back.
fn note_paint_outside_groups(s: &mut Session, group: Option<u64>) {
    if let Some(stash) = &mut s.batch_stash
        && ((stash.painted && group.is_none()) || s.docs.iter().all(|st| st.undo_group.is_none()))
    {
        stash.paint_outside_groups.clone_from(&s.pending_paint);
    }
}

/// Before a step of a batch: holds the undo histories of the open documents, also of one that the step before it opened.
/// No undo step is let go until the batch joins its steps at its end ([`join_steps`]). A preview records no undo step.
fn hold_histories(s: &mut Session) {
    if s.previewing {
        return;
    }
    let Some(stash) = &mut s.batch_stash else { return };
    stash.held.extend(s.docs.iter_mut().filter_map(|st| st.history.hold().then_some(st.uid)));
}

/// Joins the undo steps that the batch named `label` made in each document, those numbered after `since`, into one
/// ([`DocState::join_batch_steps`]), and applies the limits again to the histories it `held`. The document `restored`
/// gets its history from before the batch back.
fn join_steps(s: &mut Session, label: &str, since: u64, held: &[u64], began: &BatchBegan<'_>, restored: Option<u64>) {
    for st in &mut s.docs {
        if restored != Some(st.uid) {
            st.join_batch_steps(since, label, began, &mut s.batch_paint_docs);
        }
        if held.contains(&st.uid) {
            st.history.let_go(Holds::new(&st.doc, st.interaction.as_ref(), st.undo_group.as_ref()));
        }
    }
}

/// Sets aside the transforms that the steps of earlier batches made as a batch starts, unless it runs as a step of
/// another one or `continues` their action: its Transform Again steps do not repeat them. Returns them with the
/// document ([`DocState::uid`]) of each. The first batch of a new action drops them.
fn set_aside_batch_transforms(s: &mut Session, continues: bool) -> Vec<(u64, crate::history::TransformAgain)> {
    if s.batch_stash.is_some() || continues {
        return Vec::new();
    }
    let starts_action = s.action_art.is_some();
    let taken = s.docs.iter_mut().filter_map(|st| Some((st.uid, st.batch_transform_again.take()?)));
    let taken: Vec<_> = taken.collect();
    if starts_action { Vec::new() } else { taken }
}

/// Puts back what [`set_aside_batch_transforms`] returned, for an action that was paused while the batch with params
/// `p` ran. A document that the batch transformed keeps the new transform, unless the batch is a preview.
fn put_back_batch_transforms(s: &mut Session, p: &Value, aside: Vec<(u64, crate::history::TransformAgain)>) {
    let preview = s.previewing || (s.replaying && p[DISCARDED_PREVIEW] == true);
    if preview && s.batch_stash.is_none() {
        for st in &mut s.docs {
            st.batch_transform_again = None;
        }
    }
    for (uid, again) in aside {
        if let Some(st) = s.docs.iter_mut().find(|st| st.uid == uid) {
            st.batch_transform_again.get_or_insert(again);
        }
    }
}

/// The selection commands emitted when recording a restored selection.
pub(crate) fn restores_selection(id: &str) -> bool {
    matches!(
        id,
        "select.set"
            | "select.typePath"
            | "select.anchorsMany"
            | "select.anchors"
            | "select.segments"
            | "select.key"
            | "guide.select"
            | "layer.target"
            | "layer.setCurrent"
            | "layer.highlight"
            | "object.slice.select"
            | "symbol.instance.selectPart"
            | "object.objectsOnPath.selectMember"
    )
}

/// A recorded restoration can refer to artwork, anchors or layers unavailable during playback.
/// Leave the selection alone when such a step is refused and give it a result at its usual index.
pub(crate) fn skipped_restoration(error: &EngineError) -> Option<Value> {
    match error {
        EngineError::BadParams { .. } | EngineError::NoNode(_) | EngineError::NoDocument | EngineError::Disabled(_, _) => {
            Some(json!({"skipped": true, "reason": error.to_string()}))
        }
        _ => None,
    }
}

pub(super) fn batch(s: &mut Session, p: &Value) -> Result<Value> {
    if !(s.replaying && p[DISCARDED_PREVIEW] == true && p[PREVIEW_OUTPUT_ONLY] == true) {
        return batch_impl(s, p, false, |_| {});
    }
    let saved = crate::cmd::plugin_call::Saved::of(s);
    let caps_lock = (s.caps_lock, s.caps_lock_set);
    let (result, panic) = run_unwinding(s, |s| batch_impl(s, p, false, |_| {}));
    saved.restore(s);
    (s.caps_lock, s.caps_lock_set) = caps_lock;
    if let Some(panic) = panic {
        resume_unwind(panic);
    }
    result
}

/// A point in a batch step that `batch_with` reports to its caller.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(super) enum Step<'a> {
    /// The step is about to run; its command may still be changed.
    Prepare(&'a Session, &'a mut Value),
    /// The step ran and returned this result.
    Completed(&'a Value),
}

/// Prepare each step with the current session and report its result as soon as it runs.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn batch_with(s: &mut Session, p: &Value, hook: impl FnMut(Step<'_>)) -> Result<Value> {
    batch_impl(s, p, false, hook)
}

/// Whether the command `id` can open a document or make another open one active.
fn opens_or_activates(id: &str) -> bool {
    matches!(
        id,
        "document.activate"
            | "file.new"
            | "document.open"
            | "file.newFromTemplate"
            | "edit.newDocumentFromState"
            | "file.newProfiles.edit"
            | "library.editGraphic"
            | "library.editText"
            | "stroke.arrowheads.edit"
            | "threeD.bevels.edit"
            | "addon.document.batchTraceFolder"
    )
}

/// Whether the command can open, activate, or close a document.
pub(crate) fn can_switch_document(id: &str) -> bool {
    opens_or_activates(id) || matches!(id, "file.close" | "file.closeAll" | "document.close")
}

/// A trail is only the basic shape steps the Backtick gesture sends (copies plus the last shape).
pub(crate) fn is_shape_trail(p: &Value) -> bool {
    shape_trail_steps(p).is_some()
}

fn shape_trail_steps(p: &Value) -> Option<&[Value]> {
    let commands = p["commands"].as_array()?;
    ((1..=vectorcraft_tools::shape::MAX_COPIES + 1).contains(&commands.len())
        && commands.iter().all(|step| step["command"].as_str().is_some_and(|id| crate::DRAWS_SHAPE.contains(&id))))
    .then_some(commands.as_slice())
}

pub(crate) fn checked_shape_trail_steps(p: &Value) -> Result<&[Value]> {
    shape_trail_steps(p).ok_or_else(|| bad("shape.drawTrail", "commands must be a nonempty trail of basic shape commands within the copy limit"))
}

/// Is one of `steps`, or of the shapes of a trail among them, a `standalonePaints` step?
pub(super) fn has_standalone_paints(steps: &[Value]) -> bool {
    steps.iter().any(|step| {
        step["standalonePaints"] == true
            || (step["command"] == "shape.drawTrail" && step["params"]["commands"].as_array().is_some_and(|shapes| has_standalone_paints(shapes)))
    })
}

/// Keep a trail as one recorded action, rather than flattening it into individually selected shapes.
pub(crate) fn draw_shape_trail(s: &mut Session, p: &Value) -> Result<Value> {
    let steps = checked_shape_trail_steps(p)?;
    let label = crate::cmd::recorded_text(p, "label", "shape.drawTrail")?.unwrap_or("Draw Shape Trail");
    if s.batch_stash.is_none() {
        return batch_impl(s, p, true, |_| {});
    }
    // The enclosing batch's rollback and undo step cover the trail.
    let mut commands = steps.to_vec();
    let options = StepOptions { keep_shape_selection: true, ..StepOptions::default() };
    let results = run_steps(s, label, options, &mut commands, &mut vec![], None, |_| {})?;
    s.note_journal("commands", Value::Array(commands));
    Ok(json!({ "results": results }))
}

/// Runs a batch's steps `f` → their result, with the payload of a panic that ended them. A panic's result is an error,
/// so the batch is rolled back as after a failed step; the caller then lets the panic carry on to the guard of the
/// command, script or plug-in call that ran the batch. The command depth, the preview and selection restoring flags and
/// the notes for the batch's journal entry go back to how they were before the steps, and the selection commands held
/// for a document switch are dropped.
pub(super) fn run_unwinding<T>(s: &mut Session, f: impl FnOnce(&mut Session) -> Result<T>) -> (Result<T>, Option<Box<dyn Any + Send>>) {
    let (depth, previewing, restoring_selection) = (s.depth, s.previewing, s.restoring_selection);
    let notes = (s.journal_note.clone(), s.note_depth);
    match catch_unwind(AssertUnwindSafe(|| f(s))) {
        Ok(r) => (r, None),
        Err(panic) => {
            (s.depth, s.previewing, s.restoring_selection) = (depth, previewing, restoring_selection);
            (s.journal_note, s.note_depth) = notes;
            s.batch_step_prefix = None;
            let msg = crate::guard::panic_message(panic.as_ref());
            (Err(EngineError::Internal { cmd: "command.batch".into(), msg }), Some(panic))
        }
    }
}

/// Refuses the steps when one of them, or a shape in a trail among them, has options that
/// [`execution_options`] refuses.
fn check_step_options(steps: &[Value]) -> Result<()> {
    for step in steps {
        execution_options(step)?;
        if step["command"] == "shape.drawTrail" {
            for child in checked_shape_trail_steps(&step["params"])? {
                execution_options(child)?;
            }
        }
    }
    Ok(())
}

fn batch_impl(s: &mut Session, p: &Value, keep_shape_selection: bool, hook: impl FnMut(Step<'_>)) -> Result<Value> {
    match p.get("discard") {
        None | Some(Value::Null | Value::Bool(false)) => {}
        Some(Value::Bool(true)) => return discard_batch(s, p),
        Some(_) => return Err(bad("command.batch", "`discard` must be true or false")),
    }
    if p.get("preview").is_some_and(|v| !v.is_null()) {
        return Err(bad("command.batch", "`preview` requires `discard: true`"));
    }
    let mut cmds = p.get("commands").and_then(Value::as_array).ok_or_else(|| bad("command.batch", "missing commands"))?.clone();
    let label = crate::cmd::recorded_text(p, "label", "command.batch")?.unwrap_or("Batch").to_string();
    // The active artboard the app passes, for the steps that act on it. A null counts as left out, as with `discard`.
    let artboard = match p.get("artboard") {
        None | Some(Value::Null) => None,
        Some(_) => crate::cmd::recorded_index(p, "artboard", "command.batch")?.map(|n| n as u64),
    };
    // `fileAccess: false` runs the steps with no file access, as a panel plug-in's answer runs. The
    // journal entry keeps it, so a replay skips the same files.
    let (no_files, require_save_path) = execution_options(p)?;
    check_step_options(&cmds)?;
    // What an error rolls back besides the documents: session-level state a step may change
    // (paint defaults, drawing mode, clipboard, the copied Repeater geometry, the preferences with
    // the presets saved in them and the snap to a marked size, whose mark is in the documents, the
    // Untitled-N count, a begun undo group, the Concept to Vector jobs, the selected gradient stop,
    // midpoint and freeform point, its saved press selection, the Appearance panel's active row, the
    // Caps Lock state and whether `view.capsLock` set it, the last color and gradient and Recent
    // Colors).
    // A drag or typing still in progress is a step of its own, as before Undo: the batch's steps
    // would otherwise run inside it and take its baseline as theirs (#1697).
    if s.active().is_some() && !s.previewing {
        let open = s.holds_interaction() || s.docs.iter().any(|d| d.interaction.is_some());
        super::super::edit::settle_interaction(s)?;
        s.plugin_events_batch_settled(open);
    }
    let saved = (
        s.paint.clone(),
        s.fill_active,
        s.draw_mode,
        s.draw_inside,
        s.draw_mode_picks,
        s.clipboard.clone(),
        s.untitled_counter,
        s.explicit_undo_group.clone(),
    );
    let (clipboard_copied, copies, repeater_geometry) = (s.clipboard_copied, s.copies, s.repeater_geometry_clipboard.clone());
    let remembered = (s.last_solid, s.last_gradient.clone(), s.recent_colors.clone());
    let prefs = SavedPrefs::of(s);
    let repeater_last = s.repeater_last.clone();
    let gradient_marks = s.gradient_marks();
    let press_point = s.press_point;
    let appearance_item = s.active_appearance_item.clone();
    let caps_lock = (s.caps_lock, s.caps_lock_set);
    let concept_jobs = s.concept_jobs_snapshot();
    // The documents as they are now, whole: what a failed step brings back. Their art, history,
    // file, format and saved state share their data with the open ones until a step changes them.
    let start = s.docs.clone();
    // The undo steps that the batch makes have higher numbers.
    let since = crate::history::next_serial();
    let graphic_saves = s.libraries.saves();
    let active = s.active;
    let continues = continues_action(s, p);
    let earlier_transforms = set_aside_batch_transforms(s, continues);
    // A font scan may reflow the Type selection into another frame. On error the old drawing
    // comes back, but the available fonts do not. Keep the original tool range for that rollback.
    let font_selection =
        if cmds.iter().any(|step| step["command"].as_str().is_some_and(crate::refreshes_fonts)) && super::super::font_reflow_selection(s).is_some() {
            Some((s.tool_id(), s.tool_options(), super::super::fonts::generation()))
        } else {
            None
        };
    let style_trail = s.script_in_run.then(|| s.script_style_trail.clone());
    // A rollback puts back the swatch renames recorded before the batch, including any its steps pushed out of the record.
    let swatch_renames = s.swatch_renames.clone();
    let opens = s.plugin_events_mark();
    let remembers_each_paint = !s.previewing && (!s.replaying || p[REMEMBERS_EACH_PAINT] == true);
    // An `action.batch` step runs its own batch inside another one, whose stash comes back after it.
    let item_docs = start.iter().filter(|st| s.libraries.opened(st)).map(|st| st.uid).collect();
    let paint_outside_groups = s.batch_stash.as_ref().and_then(|outer| outer.paint_outside_groups.clone());
    let outer_stash = s.batch_stash.replace(BatchStash { remembers_each_paint, item_docs, paint_outside_groups, ..BatchStash::of(&start) });
    let mut grouped = Vec::new();
    // Recording can be on again when a preview is committed.
    let mut live_steps = (!keep_shape_selection && (s.previewing || s.action_studio_recording())).then(LiveSteps::default);
    // The Type tool keeps what the steps' Undo and Redo change in it, to put back on a rollback.
    s.notify_text_tool("batch.begin");
    let options = StepOptions { artboard, require_save_path, keep_shape_selection };
    let (r, panic) = run_unwinding(s, |s| {
        crate::file_access::confine(no_files.as_ref(), || run_steps(s, &label, options, &mut cmds, &mut grouped, live_steps.as_mut(), hook))
    });
    let mut stash = s.batch_stash.take().unwrap_or_default();
    let held = std::mem::take(&mut stash.held);
    if r.is_ok() {
        s.prune_concept_jobs();
    }
    s.batch_stash = outer_stash;
    let results = match r {
        Ok(results) => {
            // A later step of the enclosing batch can still fail and roll these steps back too.
            if let Some(outer) = &mut s.batch_stash {
                outer.include(stash);
            }
            put_back_batch_transforms(s, p, earlier_transforms);
            s.notify_text_tool("batch.end");
            if !keep_shape_selection {
                s.batch_steps = Some(grouped);
            }
            results
        }
        Err(e) => {
            s.swatch_renames = swatch_renames;
            // Before the documents, which come back to the fonts and the guide lock they had.
            let replaced_prefs = prefs.restore(s);
            roll_back(s, start, &stash.docs, graphic_saves);
            // The undo groups begun before the batch that a step canceled are open again, with their entries.
            if let Some(journal) = stash.journal {
                s.journal.put_back(journal);
            }
            if let Some(mut trail) = style_trail {
                trail.resources_scanned = s.script_style_trail.resources_scanned;
                s.script_style_trail = trail;
            }
            // The documents the steps opened are closed again: plug-ins are not told of them.
            s.forget_plugin_opens_since(opens);
            if let Some((tool, selection, generation)) = font_selection
                && generation != super::super::fonts::generation()
                && s.tool_id() == tool
                && (tool == "eyedropper" || s.tool_options()["editing"] != selection["editing"])
            {
                // The Type tool's rollback notice restores its history and offsets when it edits
                // the original frame again. The next font poll can then reflow that original range.
                s.active = active;
                s.set_tool_option("textSelection", &selection);
                if tool != "eyedropper" {
                    s.set_tool_option("prevTool", &selection["prevTool"]);
                }
            }
            s.notify_text_tool("batch.rollBack");
            s.active = active;
            s.sync_front_profiles();
            (s.paint, s.fill_active, s.draw_mode, s.draw_inside, s.draw_mode_picks, s.clipboard, s.untitled_counter, s.explicit_undo_group) = saved;
            (s.clipboard_copied, s.copies, s.repeater_geometry_clipboard) = (clipboard_copied, copies, repeater_geometry);
            (s.last_solid, s.last_gradient, s.recent_colors) = remembered;
            s.put_back_tool_settings(&replaced_prefs);
            s.repeater_last = repeater_last;
            s.put_gradient_marks(gradient_marks);
            s.press_point = press_point;
            s.active_appearance_item = appearance_item;
            (s.caps_lock, s.caps_lock_set) = caps_lock;
            s.pending_paint = None;
            s.restore_concept_jobs(concept_jobs);
            if let Some(panic) = panic {
                resume_unwind(panic);
            }
            return Err(e);
        }
    };
    let committed = (s.replaying && p[REPEAT_COMMITTED_TRANSFORM] == true && p[DISCARDED_PREVIEW] != true).then(|| cmds.first()).flatten();
    let committed_transform =
        committed.filter(|step| step["command"] == "object.transform").and_then(|step| crate::session::committed_matrix_transform(&step["params"]));
    let committed_artboards = committed.and_then(|step| step["command"].as_str()).is_some_and(crate::cmd::repeats_artboards);
    let committed_doc = active.and_then(|index| start.get(index)).map(|st| st.uid);
    // Each document the steps edited keeps them as one undo step.
    if !s.previewing {
        let discarded = s.replaying && p.get(DISCARDED_PREVIEW) == Some(&Value::Bool(true));
        // The live interaction dropped the preview's paint without adding it to Recent Colors.
        if discarded {
            s.pending_paint = None;
        } else {
            s.remember_pending_paint();
        }
        // The document whose history a discarded preview puts back: its undo tip keeps the paints it recorded.
        let restored = if discarded { active.and_then(|i| start.get(i)).map(|st| st.uid) } else { None };
        for st in &mut s.docs {
            if let Some(mut it) = st.interaction.take() {
                // Redo restores the new-art colors the whole batch left, not the ones right after a
                // color-mode step.
                if let Some((_, after)) = it.color_mode_paints.as_mut().filter(|_| restored != Some(st.uid)) {
                    after.clone_from(&s.paint);
                }
                let batch_replaced_doc = !Arc::ptr_eq(&it.doc, &st.doc);
                st.settle_unchanged_interaction(&it);
                let edited = !Arc::ptr_eq(&it.doc, &st.doc);
                s.batch_paint_docs.extend((edited && it.color_mode_paints.is_some() && restored != Some(st.uid)).then_some(st.uid));
                let perspective_again = it.perspective_again.take();
                let artboards = it.artboards_again.take().filter(|_| committed_artboards);
                st.keep_batch_edits(it);
                let artboards = artboards.map(|again| crate::LastTransform::Artboards(Box::new(again)));
                if Some(st.uid) == committed_doc
                    && batch_replaced_doc
                    && let Some(transform) = committed_transform.clone().or(artboards)
                {
                    crate::history::TransformAgain::record(st, edited, Some(transform), perspective_again);
                }
            }
        }
        let began = BatchBegan { docs: &start, gradient_marks, appearance_item: &appearance_item };
        join_steps(s, &label, since, &held, &began, restored);
        // A discarded preview puts its selection back below, and the live preview never told the tool of a deselection.
        if !discarded && cmds.iter().any(|step| step["command"] == "select.none") {
            s.notify_deselection();
        }
        if discarded {
            s.batch_steps = None;
            s.repeater_last = repeater_last;
            // The live preview's swatch edits were taken back without reaching the frontends.
            s.swatch_renames = swatch_renames;
            s.paint.clone_from(&saved.0);
            s.put_gradient_marks(gradient_marks);
            s.active_appearance_item = appearance_item;
            // Canceling the live preview put the Caps Lock state back, and the preview left the host's override flag alone.
            (s.caps_lock, s.caps_lock_set) = caps_lock;
            if let Some(before) = active.and_then(|i| start.get(i))
                && let Some(st) = s.docs.iter_mut().find(|d| d.uid == before.uid)
            {
                // The document from before the batch comes back, the same one the live session kept. After a preview
                // that kept the art, the dates a save inside it stamped stay.
                let mut back = before.doc.clone();
                let dates = |d: &Document| (d.metadata.created, d.metadata.modified);
                let kept_art = p.get(PREVIEW_KEPT_ART) == Some(&Value::Bool(true));
                if kept_art && dates(&back) != dates(&st.doc) {
                    let restored = Arc::make_mut(&mut back);
                    (restored.metadata.created, restored.metadata.modified) = dates(&st.doc);
                }
                // A document that differs only in the dates a save stamped stays as the save left it, also when the save
                // stamped the dates it already had: it is the document the save marked as saved.
                if !(kept_art && (Arc::ptr_eq(&back, &st.doc) || *back == *st.doc)) {
                    if st.doc.peek_next_id() > before.doc.peek_next_id() {
                        st.rollbacks += 1;
                    }
                    st.doc = back;
                }
                st.selection.clone_from(&before.selection);
                st.history = before.history.clone();
                // Keeping the steps' interaction moved the open undo group's baseline; the live preview never did.
                st.undo_group.clone_from(&before.undo_group);
                st.active_layer = before.active_layer;
                st.layer_rows.clone_from(&before.layer_rows);
                st.variables_highlight.clone_from(&before.variables_highlight);
                st.new_type_attrs.clone_from(&before.new_type_attrs);
                st.isolation = before.isolation;
                st.isolation_changes = before.isolation_changes;
                st.revision += 1;
                super::super::globaledit::follow_history(st);
            }
        }
    }
    if s.previewing || keep_shape_selection {
        // The preview or shape trail records the resolved steps in its own journal entry.
        s.step_origins = live_steps.map(|live| live.origins).unwrap_or_default();
        s.note_journal("commands", Value::Array(cmds));
    } else {
        // The batch journals itself, whichever document it ends in.
        let mut entry = p.clone();
        if let Some(o) = entry.as_object_mut() {
            let standalone_paints = has_standalone_paints(&cmds);
            o.insert("commands".into(), Value::Array(cmds));
            if remembers_each_paint && standalone_paints {
                o.insert(REMEMBERS_EACH_PAINT.into(), json!(true));
            } else {
                o.remove(REMEMBERS_EACH_PAINT);
            }
        }
        note_continued_action(&mut entry, continues);
        s.note_shape_drawn("command.batch", &entry);
        s.journal.push(("command.batch".into(), entry.clone()));
        let art_before = crate::action_art::next_ids(&start);
        s.note_entry_art(&art_before, s.journal.len() - 1);
        let live = if let Some(LiveSteps { commands, made, .. }) = live_steps {
            let mut e = entry;
            if let Some(o) = e.as_object_mut() {
                o.insert("commands".into(), Value::Array(commands));
            }
            let stroke_before = s.active().and_then(|st| start.iter().find(|before| before.uid == st.uid)).and_then(|before| {
                crate::cmd::actionstudio::StrokeSelectionSnapshot::capture(before, &before.doc, &before.selection, "command.batch")
            });
            // Its steps already hold their origins.
            s.step_origins.clear();
            s.record_action_studio_after("command.batch", &e, stroke_before, None, &art_before, made)
        } else {
            None
        };
        s.keep_take_back(live);
    }
    Ok(json!({ "results": results }))
}

/// `discard: true`: the commands run directly in a panel's preview that a cancel or the next preview
/// dropped, as the journal records them ([`Session::journal_dropped_preview_commands`]). The steps
/// run in an interaction of the active document, after `preview` when given, and the interaction is
/// then canceled: their edits to that document are undone, and what they changed outside it (the
/// clipboard) stays, as in the session that recorded them.
fn discard_batch(s: &mut Session, p: &Value) -> Result<Value> {
    if s.previewing {
        return Err(bad("command.batch", "`discard` is not accepted in a preview"));
    }
    let steps = p.get("commands").and_then(Value::as_array).filter(|steps| !steps.is_empty());
    let steps = steps.ok_or_else(|| bad("command.batch", "`discard: true` requires a nonempty `commands`"))?;
    // Bookmark changes, `prefs.import` and undo group commands cannot run in a discarded batch, and a step
    // is no batch. A shape trail and a panel event end a preview they run in, which keeps it, so the
    // journal never records one as dropped; they are refused before they run.
    let unpreviewed = |id: &str| id == "prefs.import" || id.starts_with("edit.undoGroup.") || super::super::bookmarks::changes_bookmarks(id);
    let refused = |id: &str| matches!(id, "command.batch" | "shape.drawTrail" | "plugin.panelEvent") || unpreviewed(id);
    // An unknown command fails before the batch ends a preview that is open, unless a `plugin.*`
    // command runs before it, which may add a plug-in's commands.
    let mut plugins_change = false;
    let mut check_known = |id: &str| {
        if !plugins_change && super::super::find_command(id).is_none() {
            return Err(super::super::params::unknown_command(id));
        }
        plugins_change |= id.starts_with("plugin.");
        Ok(())
    };
    let preview = match p.get("preview") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let command = v.get("command").and_then(Value::as_str).ok_or_else(|| bad("command.batch", "`preview` must be {command, params}"))?;
            if let Some(key) = v.as_object().and_then(|o| o.keys().find(|key| !matches!(key.as_str(), "command" | "params"))) {
                return Err(bad("command.batch", format!("unknown key `{key}` in `preview`; it takes: command, params")));
            }
            let batched = v["params"]["commands"].as_array().filter(|_| command == "command.batch").into_iter().flatten();
            let previewed = batched.filter_map(|step| step.get("command").and_then(Value::as_str)).chain([command]);
            for id in previewed {
                check_known(id)?;
                if unpreviewed(id) {
                    return Err(bad("command.batch", format!("`{id}` is not the preview of a batch with `discard: true`")));
                }
            }
            Some((command, v.get("params").filter(|v| !v.is_null()).cloned().unwrap_or_else(|| json!({}))))
        }
    };
    let mut parsed = Vec::with_capacity(steps.len());
    for step in steps {
        let id = step.get("command").and_then(Value::as_str).ok_or_else(|| bad("command.batch", "each step needs a `command`"))?;
        if refused(id) {
            return Err(bad("command.batch", format!("`{id}` is not a step of a batch with `discard: true`")));
        }
        check_known(id)?;
        if step.get("params").and_then(crate::action_art::without_references).is_some() {
            return Err(bad("command.batch", "`madeArt` and `pickedArt` are not accepted with `discard: true`"));
        }
        parsed.push((id, step.get("params").filter(|v| !v.is_null()).cloned().unwrap_or_else(|| json!({}))));
    }
    if p.get("artboard").is_some_and(|v| !v.is_null()) {
        return Err(bad("command.batch", "`artboard` is not accepted with `discard: true`"));
    }
    let label = crate::cmd::recorded_text(p, "label", "command.batch")?.unwrap_or("Batch");
    // The batch's `fileAccess` and `requireSavePath` apply to every step, a step's own to that step.
    let (no_files, require_save_path) = execution_options(p)?;
    for step in steps {
        execution_options(step)?;
    }
    if s.active().is_some_and(|st| st.interaction.is_some()) || s.holds_interaction() {
        super::super::edit::settle_interaction(s)?;
    }
    let uid = s.doc()?.uid;
    // What a failed step brings back, as a failed batch does: the documents and the session-level
    // state the steps may change.
    let (start, active, journaled, graphic_saves) = (s.docs.clone(), s.active, s.journal.len(), s.libraries.saves());
    let saved = (
        s.paint.clone(),
        s.fill_active,
        s.draw_mode,
        s.draw_inside,
        s.draw_mode_picks,
        s.clipboard.clone(),
        s.untitled_counter,
        s.explicit_undo_group.clone(),
    );
    let (clipboard_copied, copies, appearance_item) = (s.clipboard_copied, s.copies, s.active_appearance_item.clone());
    let prefs = SavedPrefs::of(s);
    let repeater_last = s.repeater_last.clone();
    let (gradient_marks, press_point, caps_lock) = (s.gradient_marks(), s.press_point, (s.caps_lock, s.caps_lock_set));
    let (concept_jobs, swatch_renames, opens) = (s.concept_jobs_snapshot(), s.swatch_renames.clone(), s.plugin_events_mark());
    let refreshes_fonts = parsed.iter().any(|(id, _)| crate::refreshes_fonts(id))
        || preview.as_ref().is_some_and(|(id, params)| {
            crate::refreshes_fonts(id)
                || (*id == "command.batch"
                    && params["commands"].as_array().into_iter().flatten().any(|step| step["command"].as_str().is_some_and(crate::refreshes_fonts)))
        });
    let font_selection =
        refreshes_fonts.then(|| super::super::font_reflow_selection(s)).flatten().map(|range| (range, super::super::fonts::generation()));
    let style_trail = s.script_in_run.then(|| s.script_style_trail.clone());
    // The steps run as they ran in the live preview, not as the steps of a batch (`batch_stash` stays
    // unset): Document Color Mode, for one, leaves the new-art paints to the preview's end.
    s.notify_text_tool("batch.begin");
    // A refused interaction (a running script, an open plug-in call) changes nothing; the Type tool
    // drops the state it kept for the batch.
    if let Err(e) = s.begin_interaction(label) {
        s.notify_text_tool("batch.rollBack");
        return Err(e);
    }
    let interaction = s.active().and_then(|d| d.interaction.as_ref()).map_or(0, |it| it.id);
    let (r, panic) = run_unwinding(s, |s| {
        let confined = || run_discarded(s, (uid, interaction), preview, &parsed, steps, require_save_path);
        let results = crate::file_access::confine(no_files.as_ref(), confined)?;
        s.cancel_interaction()?;
        Ok(results)
    });
    let (results, entry) = match r {
        Ok((results, preview, commands)) => {
            if let Some(trail) = style_trail {
                s.script_style_trail.discard_document(uid, trail);
            }
            if let (Some(before), Some(st)) = (active.and_then(|i| start.get(i)), s.active_mut()) {
                st.document_fonts.clone_from(&before.document_fonts);
                st.looked_for_document_fonts.clone_from(&before.looked_for_document_fonts);
            }
            if let Some((range, generation)) = font_selection
                && generation != super::super::fonts::generation()
            {
                // The available fonts may have changed while the steps ran.
                // Remap the restored range before the outer command's quiet font poll.
                s.notify_text_tool("batch.rollBack");
                if s.measure_type_in_fonts_now(true).0 {
                    s.notify_text_tool("text.relayout");
                    let lost = super::super::restore_font_reflow_selection(s, Some(range));
                    if lost {
                        s.font_reflow_selection_lost.insert(uid);
                    }
                }
            } else {
                s.notify_text_tool("batch.end");
            }
            // The cancel already updated the paints. Keep them through the outer command.
            s.note_defaults_only();
            s.prune_concept_jobs();
            // The entry records what the preview and the steps took from the preferences or the
            // clock, as a batch's own steps do.
            let mut entry = p.clone();
            entry["commands"] = Value::Array(commands);
            if let Some((command, params)) = preview {
                entry["preview"] = json!({ "command": command, "params": params });
            }
            (results, entry)
        }
        Err(e) => {
            s.swatch_renames = swatch_renames;
            let replaced_prefs = prefs.restore(s);
            roll_back(s, start, &[], graphic_saves);
            if let Some(mut trail) = style_trail {
                trail.resources_scanned = s.script_style_trail.resources_scanned;
                s.script_style_trail = trail;
            }
            s.forget_plugin_opens_since(opens);
            s.notify_text_tool("batch.rollBack");
            s.active = active;
            s.sync_front_profiles();
            (s.paint, s.fill_active, s.draw_mode, s.draw_inside, s.draw_mode_picks, s.clipboard, s.untitled_counter, s.explicit_undo_group) = saved;
            (s.clipboard_copied, s.copies, s.active_appearance_item) = (clipboard_copied, copies, appearance_item);
            s.put_back_tool_settings(&replaced_prefs);
            s.repeater_last = repeater_last;
            s.put_gradient_marks(gradient_marks);
            s.press_point = press_point;
            (s.caps_lock, s.caps_lock_set) = caps_lock;
            s.restore_concept_jobs(concept_jobs);
            s.pending_paint = None;
            // A step that ended the preview journaled it as kept.
            if s.journal.len() > journaled {
                s.journal.truncate(journaled);
            }
            if let Some(panic) = panic {
                resume_unwind(panic);
            }
            return Err(e);
        }
    };
    s.journal.push(("command.batch".into(), entry));
    Ok(json!({ "results": results }))
}

/// The results of [`run_discarded`]'s steps, its preview and its steps, each with the params it ran with.
type Discarded = (Vec<Value>, Option<(String, Value)>, Vec<Value>);

/// Run a discarded preview's `preview` and `steps` in the open interaction with
/// [`crate::interaction::Interaction::id`] `interaction` of the document with [`DocState::uid`] `uid`,
/// holding the steps on the interaction as the live preview held them. A preview or a step that ends
/// that interaction is an error. Each
/// step updates the new-art paints as a command run on its own does, and runs with its own
/// `fileAccess` (`given` holds the steps as given); with `require_save_path`, or the step's own, a
/// save step must write a file. Returns the steps' results, the preview and the steps as given with
/// the params each ran with, including what it took from the preferences or the clock.
fn run_discarded(
    s: &mut Session,
    (uid, interaction): (u64, u64),
    preview: Option<(&str, Value)>,
    steps: &[(&str, Value)],
    given: &[Value],
    require_save_path: bool,
) -> Result<Discarded> {
    // The interaction the steps run in is still open in the document.
    let open = |s: &Session| s.active().is_some_and(|st| st.uid == uid && st.interaction.as_ref().is_some_and(|it| it.id == interaction));
    // The preview updates the new-art paints as it did live, where it ran as a command on its own (as
    // the combined batch a kept preview journals marks its preview step `standalonePaints`).
    if let Some((command, params)) = preview {
        let selection = super::super::select::loads_paints(command, &params).then(|| s.active().map(|d| d.selection.clone())).flatten();
        s.preview_step(command, &params)?;
        // A batch preview leaves its own steps' undo groups, which are not the steps of this entry.
        s.batch_steps = None;
        if !open(s) {
            return Err(bad("command.batch", format!("the preview `{command}` ended the preview it ran in")));
        }
        // A color-mode preview puts back the new-art paints it started from after its run took them
        // from the selection ([`Session::preview`]), and the live preview left them so. A batch preview
        // with a color-mode step puts them back too, and keeps its own final paints for a commit.
        let kept_paints = s.active().and_then(|d| d.interaction.as_ref()).is_some_and(|it| it.preview_paint.is_some());
        if !matches!(command, "file.documentColorMode" | "object.convertDocumentColorMode") && !kept_paints {
            // Taken as the preview's own, as live, so the cancel puts back the paints from before it.
            let outer = std::mem::replace(&mut s.previewing, true);
            s.inherit_new_art();
            s.previewing = outer;
        }
        if selection.is_some_and(|was| s.active().is_some_and(|d| d.selection != was)) {
            s.load_selection_paints();
        }
    }
    // The preview as it noted its params.
    let preview = s.active().and_then(|d| d.interaction.as_ref()).and_then(|it| it.preview.clone());
    let mut results = Vec::with_capacity(steps.len());
    let mut commands = Vec::with_capacity(steps.len());
    for (index, ((id, params), step)) in steps.iter().zip(given).enumerate() {
        let step_error = |reason: &str| EngineError::Other(format!("batch step {index} (`{id}`) failed: {reason}"));
        let (no_files, step_require_save_path) = execution_options(step)?;
        s.defaults_only_ran = None;
        s.weight_given_back = None;
        let selection = super::super::select::loads_paints(id, params).then(|| s.active().map(|d| d.selection.clone())).flatten();
        let (v, noted) = crate::file_access::confine(no_files.as_ref(), || s.execute_step(id, params)).map_err(|e| step_error(&e.to_string()))?;
        let ran_defaults_only = s.defaults_only_ran.is_some();
        s.inherit_new_art();
        if selection.is_some_and(|was| s.active().is_some_and(|d| d.selection != was)) {
            s.load_selection_paints();
        }
        if (require_save_path || step_require_save_path)
            && let Some(reason) = save_without_file(id, &v)
        {
            return Err(step_error(reason));
        }
        let st = s.doc_mut()?;
        if st.uid != uid {
            return Err(bad("command.batch", "a step of a batch with `discard: true` cannot switch documents"));
        }
        // A step that ends the preview (a command that settles it first) would leave its edits.
        let Some(it) = st.interaction.as_mut().filter(|it| it.id == interaction) else { return Err(step_error("it ended the preview it ran in")) };
        it.used_defaults_only |= ran_defaults_only || super::super::asks_defaults_only(id, &noted);
        it.preview_commands.push(((*id).to_string(), noted.clone()));
        let mut step = step.clone();
        if *params != noted {
            step["params"] = noted;
        }
        commands.push(step);
        results.push(v);
    }
    Ok((results, preview, commands))
}

/// Restrictions may be attached to individual steps when a preview is combined with standalone
/// commands. A step can add restrictions, but cannot relax those of the batch or automation roots.
fn execution_options(p: &Value) -> Result<(Option<Arc<crate::file_access::AutomationRoots>>, bool)> {
    if p.get("standalonePaints").is_some_and(|v| !v.is_boolean()) {
        return Err(bad("command.batch", "`standalonePaints` must be true or false"));
    }
    let no_files = match p.get("fileAccess") {
        None | Some(Value::Null | Value::Bool(true)) => None,
        Some(Value::Bool(false)) => Some(crate::file_access::AutomationRoots::none()),
        Some(_) => return Err(bad("command.batch", "`fileAccess` must be true or false")),
    };
    let require_save_path = match p.get("requireSavePath") {
        None | Some(Value::Bool(false)) => false,
        Some(Value::Bool(true)) => true,
        Some(_) => return Err(bad("command.batch", "`requireSavePath` must be true or false")),
    };
    Ok((no_files, require_save_path))
}

#[derive(Default)]
struct StepOptions {
    artboard: Option<u64>,
    require_save_path: bool,
    keep_shape_selection: bool,
}

/// Add to the `params` of step `id` the artboards it acts on when it names none, as [`run_steps`] says,
/// with `artboard` the active one of the batch → is it a Fit to Artwork Bounds step that named none?
fn name_artboards(s: &Session, id: &str, params: &mut Value, artboard: Option<u64>) -> bool {
    let key = if crate::ON_ACTIVE_ARTBOARD.contains(&id) { Some("artboard") } else { crate::FIT_ACTIVE_ARTBOARD.contains(&id).then_some("index") };
    // A paste step that names its `artboards` keeps them; one that names neither key, while the
    // Artboard tool is chosen with several artboards selected, pastes on those.
    let names_artboards = id.starts_with("edit.pasteIn")
        && (params.get("artboards").is_some() || (params.get("artboard").is_none() && !crate::cmd::edit::artboard_tool_picks(s).is_empty()));
    // A Fit to Artwork Bounds step that names neither `index` nor `indices`, while the Artboard
    // tool is chosen with two or more artboards selected, fits those.
    let fit_unnamed = id == "artboard.fitToArt" && params.get("index").is_none() && params.get("indices").is_none();
    let fit_picks = if fit_unnamed { crate::cmd::edit::artboard_tool_picks(s) } else { Vec::new() };
    if !fit_picks.is_empty()
        && let Some(o) = params.as_object_mut()
    {
        o.insert("indices".into(), json!(fit_picks));
    }
    if let Some(a) = artboard
        && let Some(key) = key
        && params.get(key).is_none()
        && !(id == "artboard.fitToArt" && params.get("indices").is_some())
        && !names_artboards
        && let Some(last) = s.active().and_then(|d| d.doc.artboards.len().checked_sub(1))
        && let Some(o) = params.as_object_mut()
    {
        o.insert(key.into(), json!(usize::try_from(a).map_or(last, |a| a.min(last))));
    }
    // With neither, the step fits the command's default, the first artboard, named here so the
    // journal records it.
    if fit_unnamed
        && params.get("index").is_none()
        && params.get("indices").is_none()
        && let Some(o) = params.as_object_mut()
    {
        o.insert("index".into(), json!(0));
    }
    fit_unnamed
}

/// Run the steps → their results. Each runs inside an interaction of the document active when it
/// starts (one for all the steps in that document), so a step may open, switch or close documents.
/// A step that acts on the active artboard ([`crate::ON_ACTIVE_ARTBOARD`]) and names none gets
/// `options.artboard`, as the Artboards panel shows it in the document the step runs in: past that
/// document's last artboard, the last one; a Paste in Place, in Front or in Back step that names
/// `artboards` keeps them, and one that names neither, while the Artboard tool is chosen with
/// several artboards selected, pastes on those. A Fit to Artwork Bounds step that names neither
/// `index` nor `indices`, while the Artboard tool is chosen with two or more artboards selected when
/// the step runs, gets those as its `indices`. Otherwise a step that resizes the active artboard
/// ([`crate::FIT_ACTIVE_ARTBOARD`]) and names no `index` (nor `indices`, for Fit to Artwork Bounds)
/// gets that artboard as its `index`. A Fit to Artwork Bounds step that still names neither gets
/// `index` 0, the command's default. A Fit to Artwork Bounds step's journal entry records the
/// `indices` or `index` it got.
/// With `options.require_save_path`, a save step must write a file ([`save_without_file`]).
/// `cmds` becomes the journal's resolved sequence, including selection restored before a
/// document switch. The results still correspond to the requested steps.
/// `grouped` gets each step's undo groups, as [`Session::batch_steps`] keeps them.
/// `hook` sees each step before it runs and its result after.
fn run_steps(
    s: &mut Session,
    label: &str,
    options: StepOptions,
    cmds: &mut Vec<Value>,
    grouped: &mut Vec<BatchStepGroups>,
    mut live: Option<&mut LiveSteps>,
    mut hook: impl FnMut(Step<'_>),
) -> Result<Vec<Value>> {
    let StepOptions { artboard, require_save_path, keep_shape_selection } = options;
    let opening_selection = if keep_shape_selection {
        let doc = s.doc()?;
        Some((doc.uid, doc.selection.clone(), s.active_appearance_item.clone()))
    } else {
        None
    };
    // An action that plays in several batches gives each one the art of the steps before it.
    let (mut art, paced) = s.begin_action_batch();
    s.begin_step_art();
    let links_steps = !s.previewing && live.is_some() && crate::action_art::links_own_steps(cmds);
    let mut results = Vec::with_capacity(cmds.len());
    let mut resolved: Vec<ResolvedStep> = Vec::with_capacity(cmds.len());
    // Undo takes back one step at a time, so each step up to the last Undo or Redo is kept apart.
    let until = last_history_move(s, cmds);
    let mut groups_open = OpenGroups::at_start(s);
    for mut c in std::mem::take(cmds) {
        let id = c.get("command").and_then(Value::as_str).unwrap_or("").to_string();
        if id == "command.batch" {
            return Err(bad("command.batch", "batches cannot nest"));
        }
        if id == "prefs.import" {
            return Err(bad("command.batch", "`prefs.import` runs on its own, not as a batch step"));
        }
        hold_histories(s);
        if s.active().is_some() {
            if until.is_some_and(|until| results.len() <= until) || (!s.previewing && groups_open.ends_undo_step(&c)) {
                keep_steps_apart(s);
            }
            s.begin_interaction(label)?;
        }
        hook(Step::Prepare(s, &mut c));
        // `"params": null` reads as no params, so the artboards below can still be added.
        let mut params = c.get("params").filter(|v| !v.is_null()).cloned().unwrap_or(json!({}));
        let fit_unnamed = name_artboards(s, &id, &mut params, artboard);
        // The documents with an undo group open, held so that the step's first edit in one copies it.
        let start = s.active().map(|d| d.uid);
        let restores = restores_selection(&id);
        let selection_group = s.active().filter(|st| st.undo_group.is_some()).map(|st| st.uid);
        let held: Vec<(u64, Arc<Document>)> = s.docs.iter().filter(|st| st.undo_group.is_some()).map(|st| (st.uid, st.doc.clone())).collect();
        let step_error = |reason: &str| EngineError::Other(format!("batch step {} (`{id}`) failed: {reason}", results.len()));
        let step_art = art.prepare(s, &id, &mut params).map_err(|reason| step_error(&reason))?;
        let requested = step_note_request(s, c.get("params"), &params, &step_art);
        let (no_files, step_require_save_path) = execution_options(&c)?;
        let standalone_paints = c.get("standalonePaints").and_then(Value::as_bool) == Some(true);
        let restored = restores && c[RESTORED_SELECTION] == true;
        let keep_paints = restored && c[KEEP_NEW_ART_PAINTS] == true;
        let previous_guards = standalone_paints.then(|| {
            // Like a top-level command, this step starts without the preceding command's
            // defaults-only guard. Ordinary batch steps keep sharing that guard.
            let chosen = s.batch_stash.as_mut().and_then(|stash| stash.chosen.take());
            (s.defaults_only_ran.take(), s.weight_given_back.take(), chosen)
        });
        let selection =
            (standalone_paints && super::super::select::loads_paints(&id, &params)).then(|| s.active().map(|d| d.selection.clone())).flatten();
        // Keep the preceding edit's marker in this step's stack frame. A shape trail can
        // run its own steps using the same stash.
        let kept = s.batch_stash.as_mut().is_some_and(|stash| {
            stash.noted = false;
            stash.painted = false;
            std::mem::take(&mut stash.characters_edited)
        });
        // Record restoration before a tab switch when the step can run after the departing
        // selection is restored. New Document from State reads art and history, but no selection.
        s.batch_step_prefix = opens_or_activates(&id).then(Vec::new);
        s.restoring_selection = restored;
        let step = crate::file_access::confine(no_files.as_ref(), || {
            if s.replaying() && c[PREVIEW_OUTPUT_RECORDED] == true {
                return Ok((Value::Null, params.clone()));
            }
            s.execute_step(&id, &params)
        });
        s.restoring_selection = false;
        let prefix = s.batch_step_prefix.take().unwrap_or_default();
        let step_succeeded = step.is_ok();
        if !step_succeeded && let Some(stash) = &mut s.batch_stash {
            stash.characters_edited = kept;
        }
        let (v, mut noted) = match step {
            Ok(done) => {
                s.follow_bookmarks();
                crate::script::note_selecting_step(s, &id, &params, &done.0);
                done
            }
            Err(e) => match restored.then(|| skipped_restoration(&e)).flatten() {
                Some(skipped) => (skipped, params),
                None => return Err(step_error(&e.to_string())),
            },
        };
        // Capture requested steps before restored-selection prefixes are inserted or unchanged
        // SVG edits are omitted. Nested shape trails have a different depth and keep their notes.
        if let Some(kept) = &mut s.batch_input_notes
            && kept.depth == s.depth
        {
            super::action_batch::keep_step_note(kept, requested.as_ref().or_else(|| c.get("params")), &noted)
                .map_err(|e| step_error(&e.to_string()))?;
        }
        art.ran(s, &id, &step_art);
        art.keep_references(&mut noted, &step_art);
        s.note_step_art(&step_art, results.len(), &id, &mut noted);
        hook(Step::Completed(&v));
        if !step_succeeded && let Some((guard, weight, chosen)) = previous_guards {
            s.defaults_only_ran = guard;
            s.weight_given_back = weight;
            if let Some(stash) = &mut s.batch_stash {
                stash.chosen = chosen;
            }
        }
        if keep_paints {
            // The enclosing batch inherits after its last step, so note the current source.
            s.note_defaults_only();
        }
        if step_succeeded && let Some(stash) = &mut s.batch_stash {
            stash.ordinary = !stash.noted;
            if stash.ordinary && kept {
                s.defaults_only_ran = stash.chosen.clone();
            }
        }
        if step_succeeded && !keep_paints && standalone_paints {
            // A later step can apply the paint again (Apply Last Color) or take its place as the pending
            // one. A batch that fails puts back what it remembered.
            if s.batch_stash.as_ref().is_some_and(|stash| stash.remembers_each_paint) {
                s.remember_pending_paint();
            }
            s.inherit_new_art();
            if selection.is_some_and(|was| s.active().is_some_and(|d| d.selection != was)) {
                s.load_selection_paints();
            }
        }
        if (require_save_path || step_require_save_path)
            && let Some(reason) = save_without_file(&id, &v)
        {
            return Err(step_error(reason));
        }
        if s.previewing && s.active().map(|d| d.uid) != start {
            return Err(bad("command.batch", "a batch preview cannot switch documents"));
        }
        note_paint_outside_groups(s, selection_group);
        groups_open.follow(s, &mut resolved);
        for (group, (command, params)) in prefix {
            let groups = selection_step_group(&command, group);
            let step = json!({ "command": command, "params": params, (RESTORED_SELECTION): true });
            if let Some(live) = live.as_deref_mut() {
                live.commands.push(step.clone());
            }
            resolved.push((step, groups, None));
        }
        if crate::command_sets::svg_source_unchanged(&id, &v) {
            results.push(v);
            continue;
        }
        let groups = if restores
            || matches!(id.as_str(), "select.add" | "select.toggle" | "select.remove" | "select.storedPath" | "select.recall" | "select.none")
        {
            selection_step_group(&id, selection_group)
        } else {
            step_groups(s, &id, start, &held)
        };
        // The step's journal entry records what it took from the preferences or the clock (a
        // save's date, a new document's), as a command of its own would, and the artboard defaults
        // filled in above. A preview can then append standalone commands without giving them its
        // own artboard default. Resolved fit indices also keep replay independent of tool selection.
        if (c.get("params") != Some(&noted) || fit_unnamed)
            && let Some(c) = c.as_object_mut()
        {
            c.insert("params".into(), noted);
        }
        let origin = live.as_ref().and_then(|_| take_origin(s, &id, &c["params"]));
        // A restoration that was skipped left the selection alone, so Action Studio has nothing of it to play.
        if step_succeeded
            && !s.previewing
            && let Some(live) = live.as_deref_mut()
        {
            if links_steps {
                live.made.extend(s.step_made_type(&step_art, live.commands.len()));
            }
            live.commands.push(recorded_batch_step(&c, origin));
        }
        resolved.push((c, groups, origin));
        results.push(v);
    }
    keep_resolved(resolved, cmds, grouped, live);
    if let Some((uid, selection, appearance_item)) = opening_selection {
        // Draw Behind needs each step's normal selection as the next step's insertion point.
        // Restore only after the last shape, while the batch's undo step is still open.
        s.restore_selection(uid, selection)?;
        s.active_appearance_item = appearance_item;
    }
    s.end_action_batch(art, paced);
    Ok(results)
}

/// Uses this run's referenced ids when comparing a step's notes with its request.
fn step_note_request(s: &Session, requested: Option<&Value>, prepared: &Value, art: &crate::action_art::StepArt) -> Option<Value> {
    s.batch_input_notes.as_ref().filter(|kept| kept.depth == s.depth)?;
    art.resolved_request(requested?, prepared)
}

/// What a batch keeps for the Action Studio list while its steps run.
#[derive(Default)]
struct LiveSteps {
    /// The steps as the list keeps them. A preview's are made from its journal entry when it is committed.
    commands: Vec<Value>,
    /// The type that steps made, when a later step can name it ([`crate::action_art::links_own_steps`]).
    made: Vec<vectorcraft_doc::MadeArt>,
    /// The origins that a preview's steps gave, by the step's place in its journal entry.
    origins: StepOrigins,
}

/// A step that ran, the undo groups it belongs to and the origin it gave.
type ResolvedStep = (Value, BatchStepGroups, Option<RelativePoint>);

/// Moves the steps a batch ran into `cmds` and `grouped`, and their origins into `live`.
fn keep_resolved(resolved: Vec<ResolvedStep>, cmds: &mut Vec<Value>, grouped: &mut Vec<BatchStepGroups>, mut live: Option<&mut LiveSteps>) {
    for (step, groups, origin) in resolved {
        if let (Some(live), Some(origin)) = (live.as_deref_mut(), origin) {
            live.origins.push((cmds.len(), origin));
        }
        cmds.push(step);
        grouped.push(groups);
    }
}

/// `step` as the Action Studio list keeps it ([`record_step`]).
fn recorded_batch_step(step: &Value, origin: Option<RelativePoint>) -> Value {
    let mut step = step.clone();
    record_step(&mut step, origin);
    step
}

/// Why the save command `id` wrote no file, from its `reply`, which holds the bytes instead; none
/// when it wrote one, or when `id` is another command.
pub(crate) fn save_without_file(id: &str, reply: &Value) -> Option<&'static str> {
    if reply.get("path").is_some() || reply.get("dataBase64").is_none() {
        return None;
    }
    match id {
        "document.save" => Some("the document has no file of its own to save to"),
        "file.saveAs" | "file.saveCopy" | "file.saveAsTemplate" => Some("no file to save to was given"),
        _ => None,
    }
}

/// The undo groups a step belongs to, as [`Session::execute`] notes a command's journal entry in
/// them: the group of each document in `held` (the grouped documents before the step) that the step
/// changed, each group it opened and edited, and the group of the document with [`DocState::uid`]
/// `start` when it started there and ended there. With the index of the document it left active
/// when it changed the active document. An Undo or Redo of a step outside the active document's
/// group belongs to no group, and names that document instead.
fn step_groups(s: &Session, id: &str, start: Option<u64>, held: &[(u64, Arc<Document>)]) -> BatchStepGroups {
    let end = s.active().map(|d| d.uid);
    let history_move = s
        .active()
        .filter(|st| start == Some(st.uid) && st.undo_group.as_ref().is_some_and(|g| g.keeps_history_move(id, &st.history)))
        .map(|st| st.uid);
    let documents = s
        .docs
        .iter()
        .filter(|st| {
            st.undo_group.as_ref().is_some_and(|g| {
                let started = start == Some(st.uid) && end == start;
                let edited = match held.iter().find(|(uid, _)| *uid == st.uid) {
                    Some((_, d)) => !Arc::ptr_eq(d, &st.doc),
                    None => g.first.is_some(),
                };
                (edited || started) && history_move != Some(st.uid)
            })
        })
        .map(|st| st.uid)
        .collect();
    BatchStepGroups::Command { documents, switched: if end == start { None } else { s.active }, history_move }
}

fn selection_step_group(id: &str, group: Option<u64>) -> BatchStepGroups {
    let group = group.filter(|_| !matches!(id, "layer.setCurrent" | "layer.highlight"));
    BatchStepGroups::Selection(group)
}

/// The documents as they were before the batch (`start`), whatever the steps did to them: opened
/// ones close, closed or replaced ones (`stash`) come back, and each has its art, selection,
/// history, file, format and saved state again (#1697: undoing the batch's interaction alone left
/// a Save As step's new file and an Undo step's history in place). Files the steps wrote stay
/// written, but for the stored PDF presets' ([`SavedPrefs::restore`]). Lock Guides, Lock Slices and Hide Slices stay as the steps left them (a Lock Guides that
/// Lock Guides by Default set is back already, [`SavedPrefs::restore`]), and the guides and slices
/// they keep from being selected are deselected. `graphic_saves` is the count of saves to library
/// graphics and text items before the batch.
fn roll_back(s: &mut Session, start: Vec<DocState>, stash: &[DocState], graphic_saves: u64) {
    let open = std::mem::take(&mut s.docs);
    s.docs = start;
    for st in &mut s.docs {
        let (mut newest, mut rollbacks, mut replaced) = (st.revision, st.rollbacks, false);
        // The library keeps what a step saved to it, from this document or from another one opened
        // from the same item, and stays without an item a step deleted, so the restored document of
        // that item holds art or text that is saved nowhere.
        if s.libraries.opened(st) && !s.libraries.holds_art_of(st, graphic_saves) {
            st.mark_unsaved();
        }
        for reached in open.iter().chain(stash).filter(|d| d.uid == st.uid) {
            newest = newest.max(reached.revision);
            rollbacks = rollbacks.max(reached.rollbacks);
            replaced |= !Arc::ptr_eq(&reached.doc, &st.doc);
        }
        // Past the newest revision the document reached, so the restored one redraws.
        st.revision = newest.saturating_add(1);
        // An object the steps made can lose its node ID to a new one.
        st.rollbacks = rollbacks.saturating_add(u64::from(replaced));
        crate::deselect_hidden(&s.menu, &st.doc, &mut st.selection);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action_art::{MADE_ART, PICKED_ART};

    #[test]
    fn batch_input_notes_keep_resolved_options_without_repeating_referenced_ids() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let recorded_id = s.doc().unwrap().doc.peek_next_id() + 100;
        // A command that plays the steps of an action keeps the notes, and runs the batch inside it.
        s.depth = 1;
        s.batch_input_notes = Some(crate::BatchInputNotes { depth: 2, notes: Vec::new(), remaining: Some(4096) });
        let params = json!({"commands": [
            {"command": "shape.rectangle", "params": {"x": 100, "y": 100, "width": 20, "height": 20, (MADE_ART): ["rectangle"]}},
            {"command": "object.scale", "params": {"ids": [recorded_id], "sx": 120, (PICKED_ART): {"/ids/0": "rectangle:0/1"}}}
        ]});
        s.execute("command.batch", &params).unwrap();
        let notes = s.batch_input_notes.unwrap().notes;
        assert!(notes[1].get("ids").is_none(), "{notes:?}");
        assert_eq!(notes[1]["basis"], "page");
    }
}
