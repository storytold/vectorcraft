//! `command.batch`: several commands as one undo step (in each document they edit).

use std::{collections::HashMap, sync::Arc};

use serde_json::{Value, json};
use vectorcraft_doc::Document;

use super::super::{Result, Session, bad, str_param};
use crate::{DocState, EngineError};

/// A shape allocation followed through Undo and Redo until an ID is reused or the tab is reverted.
#[derive(PartialEq, Eq, Hash)]
struct DrawnShape {
    uid: u64,
    reverts: u64,
    id: crate::NodeId,
}

struct PreviewState {
    paint: vectorcraft_tools::PaintDefaults,
    preview_paint: vectorcraft_tools::PaintDefaults,
    item: Option<crate::cmd::appearance::ActiveItem>,
    defaults_only: bool,
    item_kept: bool,
}

/// The paint handoff between the preview steps and the commands that ran inside it.
struct PreviewBoundary<'a> {
    first_inside: Option<u64>,
    paint_step: Option<u64>,
    state: &'a mut Option<PreviewState>,
    original_paint: &'a vectorcraft_tools::PaintDefaults,
    direct: bool,
}

impl PreviewState {
    fn capture(s: &Session) -> Self {
        Self {
            paint: s.paint.clone(),
            preview_paint: s.paint.clone(),
            item: s.active_appearance_item.clone(),
            defaults_only: s.defaults_only_ran.is_some(),
            item_kept: false,
        }
    }
}

pub(super) fn batch(s: &mut Session, p: &Value) -> Result<Value> {
    if s.previewing && p.get("inside").is_some() {
        return Err(bad("command.batch", "`inside` is not accepted in a preview"));
    }
    if s.previewing && p.get("previewFileAccess").is_some() {
        return Err(bad("command.batch", "`previewFileAccess` is not accepted in a preview"));
    }
    let mut cmds = p.get("commands").and_then(Value::as_array).ok_or_else(|| bad("command.batch", "missing commands"))?.clone();
    if s.previewing && cmds.is_empty() {
        return Err(bad("command.batch", "an empty batch is not accepted in a preview"));
    }
    let label = str_param(p, "label").unwrap_or("Batch").to_string();
    // The active artboard the app passes, for the steps that act on it.
    let artboard = p.get("artboard").and_then(Value::as_u64);
    // `fileAccess: false` confines every step, regardless of the inside index.
    let no_files = match p.get("fileAccess") {
        None | Some(Value::Null | Value::Bool(true)) => None,
        Some(Value::Bool(false)) => Some(crate::file_access::AutomationRoots::none()),
        Some(_) => return Err(bad("command.batch", "`fileAccess` must be true or false")),
    };
    let inside = match p.get("inside") {
        None => None,
        Some(Value::Bool(true)) => Some(0),
        Some(v) => Some(
            v.as_u64()
                .filter(|&index| index <= cmds.len() as u64)
                .ok_or_else(|| bad("command.batch", "`inside` must be true or an integer from 0 to the number of commands"))?,
        ),
    };
    let preview_confined_steps = match p.get("previewFileAccess") {
        None | Some(Value::Null | Value::Bool(true)) => None,
        Some(Value::Bool(false)) => Some(
            p.get("inside")
                .and_then(Value::as_u64)
                .ok_or_else(|| bad("command.batch", "`previewFileAccess: false` requires an integer `inside` index"))?,
        ),
        Some(_) => return Err(bad("command.batch", "`previewFileAccess` must be true or false")),
    };
    // `discard: true`: the starting document goes back with its post-step save metadata, and the steps from the
    // inside index on keep the session state they changed (new-art paints, the clipboard).
    let discard = match p.get("discard") {
        None | Some(Value::Null | Value::Bool(false)) => false,
        Some(Value::Bool(true)) if s.previewing => return Err(bad("command.batch", "`discard` is not accepted in a preview")),
        Some(Value::Bool(true)) => true,
        Some(_) => return Err(bad("command.batch", "`discard` must be true or false")),
    };
    let preserve_paint = match p.get("preservePaint") {
        None => false,
        Some(Value::Bool(value)) if discard => *value,
        Some(Value::Bool(_)) => return Err(bad("command.batch", "`preservePaint` requires `discard: true`")),
        Some(_) => return Err(bad("command.batch", "`preservePaint` must be true or false")),
    };
    let keep_preview_paint = match p.get("keepPreviewPaint") {
        None => false,
        Some(Value::Bool(value)) if discard => *value,
        Some(Value::Bool(_)) => return Err(bad("command.batch", "`keepPreviewPaint` requires `discard: true`")),
        Some(_) => return Err(bad("command.batch", "`keepPreviewPaint` must be true or false")),
    };
    // The step whose new-art paints the paints that `discard` keeps changes are measured from.
    let kept_paint_step = match p.get("inside") {
        Some(Value::Bool(true)) => Some(1),
        _ => inside,
    };
    if discard && kept_paint_step.is_none() {
        return Err(bad("command.batch", "`discard: true` requires `inside`"));
    }
    if discard && cmds.iter().any(|step| step.get("command").and_then(Value::as_str).is_some_and(|id| id.starts_with("edit.undoGroup."))) {
        return Err(bad("command.batch", "`edit.undoGroup.*` steps are not accepted with `discard: true`"));
    }
    if s.previewing && cmds.iter().any(|step| step.get("command").and_then(Value::as_str).is_some_and(|id| id.starts_with("edit.undoGroup."))) {
        return Err(bad("command.batch", "`edit.undoGroup.*` steps are not accepted in a preview"));
    }
    let require_save_path = match p.get("requireSavePath") {
        None | Some(Value::Bool(false)) => false,
        Some(Value::Bool(true)) => true,
        Some(_) => return Err(bad("command.batch", "`requireSavePath` must be true or false")),
    };
    // What an error rolls back besides the documents: session-level state a step may change
    // (paint defaults, drawing mode, clipboard, the Untitled-N count, a begun undo group, the
    // Concept to Vector jobs, the selected gradient stop, midpoint and freeform point, the
    // Appearance panel's active row).
    // A drag or typing still in progress is a step of its own, as before Undo: the batch's steps
    // would otherwise run inside it and take its baseline as theirs (#1697).
    if s.active().is_some() && !s.previewing {
        let open = s.holds_interaction() || s.docs.iter().any(|d| d.interaction.is_some());
        super::super::edit::settle_interaction(s)?;
        s.plugin_events_batch_settled(open);
    }
    let saved = (s.paint.clone(), s.fill_active, s.draw_mode, s.draw_inside, s.clipboard.clone(), s.untitled_counter, s.explicit_undo_group.clone());
    let (clipboard_copied, copies) = (s.clipboard_copied, s.copies);
    let gradient_marks = s.gradient_marks();
    let appearance_item = s.active_appearance_item.clone();
    let concept_jobs = s.concept_jobs_snapshot();
    // The documents as they are now, whole: what a failed step brings back. Their art, history,
    // file, format and saved state share their data with the open ones until a step changes them.
    let start = s.docs.clone();
    let active = s.active;
    // Commands that record a preview transform act in the document active at the start.
    let preview_uid = s.active().map(|st| st.uid);
    let style_trail = s.script_in_run.then(|| s.script_style_trail.clone());
    // A rollback puts back the swatch renames recorded before the batch, including any its steps pushed out of the record.
    let swatch_renames = s.swatch_renames.clone();
    let opens = s.plugin_events_mark();
    s.batch_stash = Some(vec![]);
    let mut grouped = Vec::with_capacity(cmds.len());
    let mut shapes = discard.then(HashMap::new);
    let mut rename_events = discard.then(Vec::new);
    // The Type tool keeps what the steps' Undo and Redo change in it, to put back on a rollback.
    s.notify_text_tool("batch.begin");
    let confined_steps = if no_files.is_some() { cmds.len() as u64 } else { preview_confined_steps.unwrap_or(0) };
    let no_files = no_files.or_else(|| preview_confined_steps.map(|_| crate::file_access::AutomationRoots::none()));
    let mut preview_state = None;
    let confined = no_files.as_ref().map(|roots| (roots, confined_steps));
    if discard {
        s.swatch_renames.clear();
        s.discard_grid_baseline = s.active().map(|st| (st.uid, st.doc.clone()));
    }
    let r = run_steps(
        s,
        &label,
        artboard,
        require_save_path,
        PreviewBoundary {
            first_inside: inside,
            paint_step: kept_paint_step,
            state: &mut preview_state,
            original_paint: &saved.0,
            direct: p.get("inside") == Some(&Value::Bool(true)),
        },
        confined,
        &mut cmds,
        &mut grouped,
        &mut shapes,
        &mut rename_events,
    );
    let grid_baseline = s.discard_grid_baseline.take();
    let stash = s.batch_stash.take().unwrap_or_default();
    // Acceptance uses normal commit snapshot rules, after the batch steps have ended.
    let r = r.and_then(|results| {
        if !s.previewing && !discard {
            finish_preview_paints(s)?;
        }
        Ok(results)
    });
    let results = match r {
        Ok(results) if discard => {
            let mut events = rename_events.unwrap_or_default();
            events.retain(|(uid, _, _)| Some(*uid) != preview_uid && s.docs.iter().any(|st| st.uid == *uid));
            let mut kept = swatch_renames;
            kept.append(&mut events);
            if kept.len() > crate::MAX_SWATCH_RENAMES {
                kept.drain(..kept.len() - crate::MAX_SWATCH_RENAMES);
            }
            s.swatch_renames = kept;
            // A preview reset restores only its own document, if it is still open.
            // Its save metadata stays as the steps left it. If the content was not replaced,
            // the Variables panel's order, Reselect, the recalled selection, the Layers panel
            // row to show and Global Edit also stay as the steps left them.
            // Inside grid view writes go to the independent discard baseline, even when Undo
            // ends the first interaction. Artwork and history still come from the original tab.
            if let Some(mut before) = start.into_iter().find(|st| Some(st.uid) == preview_uid)
                && let Some(after) = s.docs.iter_mut().find(|st| st.uid == before.uid)
            {
                if let Some((_, doc)) = grid_baseline {
                    before.doc = doc;
                }
                before.path.clone_from(&after.path);
                before.format = after.format;
                before.save_options.clone_from(&after.save_options);
                before.save_artboards.clone_from(&after.save_artboards);
                before.converted = after.converted;
                before.recovered = after.recovered;
                before.saved_doc.clone_from(&after.saved_doc);
                if before.reverts == after.reverts {
                    before.variables_sort = after.variables_sort;
                    before.last_selection_cmd.clone_from(&after.last_selection_cmd);
                    before.recalled_selection.clone_from(&after.recalled_selection);
                    before.layers_reveal = after.layers_reveal;
                    before.global_edit.clone_from(&after.global_edit);
                    super::super::globaledit::follow_history(&mut before);
                }
                before.revision = after.revision.saturating_add(1);
                crate::deselect_hidden(&s.menu, &before.doc, &mut before.selection);
                *after = before;
            }
            if let Some(mut trail) = style_trail {
                trail.resources_scanned = s.script_style_trail.resources_scanned;
                s.script_style_trail = trail;
            }
            s.notify_text_tool("batch.rollBack");
            s.sync_front_profiles();
            s.prune_concept_jobs();
            let mut paint = saved.0;
            if let Some(from) = &preview_state {
                if keep_preview_paint {
                    paint.clone_from(&from.preview_paint);
                }
                crate::session::take_changed_paints(&mut paint, &from.paint, &s.paint);
                if !from.item_kept && s.active_appearance_item == from.item {
                    s.active_appearance_item.clone_from(&appearance_item);
                }
            }
            s.paint = paint;
            // Keep the interaction's paint inheritance rule after restoring the selection.
            if !preserve_paint && !preview_state.as_ref().is_some_and(|from| from.defaults_only) {
                s.inherit_new_art();
            } else {
                s.note_defaults_only();
            }
            s.pending_paint = None;
            // Retained tabs commit after paint reconciliation, as an ordinary batch does.
            finish_interactions(s, inside.is_some(), None, None);
            s.batch_steps = Some(grouped);
            results
        }
        Ok(results) => {
            s.notify_text_tool("batch.end");
            s.batch_steps = Some(grouped);
            s.prune_concept_jobs();
            results
        }
        Err(e) => {
            s.swatch_renames = swatch_renames;
            roll_back(s, start, &stash);
            if let Some(mut trail) = style_trail {
                trail.resources_scanned = s.script_style_trail.resources_scanned;
                s.script_style_trail = trail;
            }
            // The documents the steps opened are closed again: plug-ins are not told of them.
            s.forget_plugin_opens_since(opens);
            s.notify_text_tool("batch.rollBack");
            s.active = active;
            s.sync_front_profiles();
            (s.paint, s.fill_active, s.draw_mode, s.draw_inside, s.clipboard, s.untitled_counter, s.explicit_undo_group) = saved;
            (s.clipboard_copied, s.copies) = (clipboard_copied, copies);
            s.put_gradient_marks(gradient_marks);
            s.active_appearance_item = appearance_item;
            s.pending_paint = None;
            s.restore_concept_jobs(concept_jobs);
            return Err(e);
        }
    };
    // Each document the steps edited keeps them as one undo step.
    if !s.previewing && !discard {
        s.remember_pending_paint();
        let preview = (p.get("inside") == Some(&Value::Bool(true))).then(|| cmds.first()).flatten();
        finish_interactions(s, inside.is_some(), preview_uid, preview);
    }
    // A preview keeps the steps as the batch would journal them ([`Session::preview`]).
    if s.previewing {
        s.batch_commands = Some(cmds.clone());
    }
    // The batch journals itself, whichever document it ends in.
    let mut entry = p.clone();
    if let Some(o) = entry.as_object_mut() {
        o.insert("commands".into(), Value::Array(cmds));
    }
    if !s.previewing {
        if !discard {
            s.note_shape_drawn("command.batch", &entry);
        } else if shapes.as_ref().is_some_and(|shapes| shapes.iter().any(|(shape, present)| Some(shape.uid) != preview_uid && *present)) {
            s.note_drawn_shape();
        }
        s.journal.push(("command.batch".into(), entry));
    }
    Ok(json!({ "results": results }))
}

/// Accept paint handoffs before finalization, while the batch can still roll back on an error.
fn finish_preview_paints(s: &mut Session) -> Result<()> {
    let active = s.active;
    // Deferred direct conversions and parked batch paints belong to the tab that previewed them.
    for index in 0..s.docs.len() {
        let pending = s.docs[index]
            .interaction
            .as_ref()
            .is_some_and(|it| it.preview_paint.is_some() || (it.color_mode_paints.is_none() && it.deferred_color_mode.is_some()));
        if !pending {
            continue;
        }
        s.active = Some(index);
        s.sync_front_profiles();
        if let Some(it) = s.active().and_then(|st| st.interaction.as_ref())
            && let Some(mut paint) = it.preview_paint.clone()
        {
            if let Some(before) = it.preview_inside_paint.as_ref().or(it.inside_paint.as_ref()) {
                crate::session::take_changed_paints(&mut paint, before, &s.paint);
            }
            s.paint = paint;
        }
        let result = super::super::colormgmt::commit_new_art_colors(s);
        s.active = active;
        s.sync_front_profiles();
        result?;
    }
    Ok(())
}

/// Finalize each surviving tab with the repeat, paints and placement state of a normal commit.
fn finish_interactions(s: &mut Session, marked: bool, preview_uid: Option<u64>, preview: Option<&Value>) {
    let empty = json!({});
    for st in &mut s.docs {
        if let Some(mut it) = st.interaction.take() {
            let plane_placed = it.plane_placed;
            if marked {
                let preview = preview
                    .filter(|_| preview_uid == Some(st.uid))
                    .and_then(|step| Some((step.get("command")?.as_str()?, step.get("params").filter(|v| !v.is_null()).unwrap_or(&empty))));
                st.record_preview_repeat(preview, !st.same_content(&it.doc), it.perspective_again.take());
            }
            let has_paints = it.color_mode_paints.is_some();
            if let Some((_, after)) = &mut it.color_mode_paints {
                after.clone_from(&s.paint);
            }
            if st.keep_interaction(it) && has_paints {
                s.batch_paint_docs.push(st.uid);
            }
            crate::session::release_placed_plane(st, plane_placed);
        }
    }
}

/// Run the steps → their results. Each runs inside an interaction of the document active when it
/// starts (one for all the steps in that document), so a step may open, switch or close documents.
/// A step that acts on the active artboard ([`crate::ON_ACTIVE_ARTBOARD`]) and names none gets
/// `artboard`, as the Artboards panel shows it in the document the step runs in: past that
/// document's last artboard, the last one; a Paste in Place, in Front or in Back step that names
/// `artboards` keeps them, and one that names neither, while the Artboard tool is chosen with
/// several artboards selected, pastes on those. A Fit to Artwork Bounds step that names neither
/// `index` nor `indices`, while the Artboard tool is chosen with two or more artboards selected when
/// the step runs, gets those as its `indices`. Otherwise a step that resizes the active artboard
/// ([`crate::FIT_ACTIVE_ARTBOARD`]) and names no `index` (nor `indices`, for Fit to Artwork Bounds)
/// gets that artboard as its `index`. A Fit to Artwork Bounds step that still names neither gets
/// `index` 0, the command's default. A Fit to Artwork Bounds step's journal entry records the
/// `indices` or `index` it got.
/// With `require_save_path`, a save step must write a file ([`save_without_file`]).
/// `grouped` gets each step's undo groups, as [`Session::batch_steps`] keeps them. The boundary
/// controls separate-command paint handling and the preview's paint handoff.
#[allow(clippy::too_many_arguments)]
fn run_steps(
    s: &mut Session,
    label: &str,
    artboard: Option<u64>,
    require_save_path: bool,
    boundary: PreviewBoundary<'_>,
    no_files: Option<(&Arc<crate::file_access::AutomationRoots>, u64)>,
    cmds: &mut [Value],
    grouped: &mut Vec<(Vec<u64>, Option<usize>)>,
    shapes: &mut Option<HashMap<DrawnShape, bool>>,
    rename_events: &mut Option<Vec<(u64, String, String)>>,
) -> Result<Vec<Value>> {
    let PreviewBoundary { first_inside: inside, paint_step: kept_paint_step, state: preview_state, original_paint, direct: direct_preview } =
        boundary;
    let mut results = Vec::with_capacity(cmds.len());
    for (index, c) in cmds.iter_mut().enumerate() {
        if kept_paint_step == Some(index as u64) {
            let preview_paint = s.paint.clone();
            if !direct_preview && let Some(it) = s.active_mut().and_then(|st| st.interaction.as_mut()).filter(|it| it.color_mode_paints.is_some()) {
                it.preview_paint = Some(preview_paint.clone());
                it.inside_paint = Some(original_paint.clone());
                s.paint.clone_from(original_paint);
            }
            let mut state = PreviewState::capture(s);
            state.preview_paint = preview_paint;
            *preview_state = Some(state);
        }
        let per_step = inside.is_some_and(|first| index as u64 >= first);
        let id = c.get("command").and_then(Value::as_str).unwrap_or("").to_string();
        if id == "command.batch" {
            return Err(bad("command.batch", "batches cannot nest"));
        }
        if id == "prefs.import" {
            return Err(bad("command.batch", "`prefs.import` runs on its own, not as a batch step"));
        }
        if s.active().is_some() {
            s.begin_interaction(label)?;
        }
        // `"params": null` reads as no params, so the artboards below can still be added.
        let mut params = c.get("params").filter(|v| !v.is_null()).cloned().unwrap_or(json!({}));
        let key = if crate::ON_ACTIVE_ARTBOARD.contains(&id.as_str()) {
            Some("artboard")
        } else {
            crate::FIT_ACTIVE_ARTBOARD.contains(&id.as_str()).then_some("index")
        };
        // A paste step that names its `artboards` keeps them; one that names neither key, while the
        // Artboard tool is chosen with several artboards selected, pastes on those.
        let names_artboards = id.starts_with("edit.pasteIn")
            && (params.get("artboards").is_some() || (params.get("artboard").is_none() && !crate::cmd::edit::artboard_tool_picks(s).is_empty()));
        // A Fit to Artwork Bounds step that names neither `index` nor `indices`, while the Artboard
        // tool is chosen with two or more artboards selected, fits those.
        let fit_unnamed = id == "artboard.fitToArt" && params.get("index").is_none() && params.get("indices").is_none();
        let fit_picks = if fit_unnamed { crate::cmd::edit::artboard_tool_picks(s) } else { Vec::new() };
        let mut gave = false;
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
            gave = true;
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
        // The documents with an undo group open, held so that the step's first edit in one copies it.
        let start = s.active().map(|d| d.uid);
        let held: Vec<(u64, Arc<Document>)> = s.docs.iter().filter(|st| st.undo_group.is_some()).map(|st| (st.uid, st.doc.clone())).collect();
        let selection = (id.starts_with("select.") || id == "layer.target").then(|| s.active().map(|d| d.selection.clone())).flatten();
        let defaults_only = if per_step { s.defaults_only_ran.take() } else { None };
        let roots = no_files.filter(|(_, end)| (index as u64) < *end).map(|(roots, _)| roots);
        // The preview steps precede the integer inside index; with `inside: true`, step 0 is the preview.
        let batch_previewing = s.batch_previewing;
        let batch_direct_preview = s.batch_direct_preview;
        s.batch_direct_preview = direct_preview && index == 0;
        s.batch_previewing = kept_paint_step.is_some_and(|first| (index as u64) < first);
        let draws = crate::command_sets::DRAWS_SHAPE.contains(&id.as_str())
            || (id == "perspective.draw"
                && params.get("command").and_then(Value::as_str).is_some_and(|c| crate::command_sets::DRAWS_SHAPE.contains(&c)));
        // Drawing adds allocations without removing existing ones. Only discard batches consume
        // their lifetimes; for other steps, keep snapshots to identify the tabs that changed.
        let shape_docs = shapes
            .as_ref()
            .filter(|shapes| !shapes.is_empty() && !draws)
            .map(|_| s.docs.iter().map(|st| (st.uid, st.doc.clone())).collect::<Vec<_>>());
        // Restore the enclosing preview mode before a step's panic reaches command recovery.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crate::file_access::confine(roots, || s.execute_step(&id, &params))));
        s.batch_previewing = batch_previewing;
        s.batch_direct_preview = batch_direct_preview;
        let result = result.unwrap_or_else(|payload| std::panic::resume_unwind(payload));
        let step_error = |reason: &str| EngineError::Other(format!("batch step {} (`{id}`) failed: {reason}", results.len()));
        let (v, noted) = result.map_err(|e| step_error(&e.to_string()))?;
        if require_save_path && let Some(reason) = save_without_file(&id, &v) {
            return Err(step_error(reason));
        }
        if s.previewing && s.active().map(|d| d.uid) != start {
            return Err(bad("command.batch", "a batch preview cannot switch documents"));
        }
        let text_only = id == "select.all" && noted.get("editing").or_else(|| params.get("editing")) == Some(&Value::Bool(true));
        if per_step && text_only {
            s.defaults_only_ran = defaults_only;
        } else if per_step && !(direct_preview && index == 0 && matches!(id.as_str(), "file.documentColorMode" | "object.convertDocumentColorMode")) {
            s.command_paints(&id, selection);
        } else if inside == Some(index as u64 + 1) {
            // A flattened plain batch preview inherits paints once after all its steps.
            s.command_paints("command.batch", None);
        }
        if per_step
            && id == "appearance.setActiveItem"
            && let Some(from) = preview_state
        {
            from.item_kept = true;
        }
        if let Some(events) = rename_events {
            events.append(&mut s.swatch_renames);
        }
        grouped.push(step_groups(s, start, &held));
        // The step's journal entry records what it took from the preferences or the clock (a
        // save's date, a new document's), as a command of its own would, and the artboards a Fit to
        // Artwork Bounds step took from the Artboard tool, the batch or the command's default, so a
        // replay does not fit the artboards the Artboard tool has selected then. A step the batch
        // gave its artboard names it, so the step replays on that artboard on its own as well.
        if (noted != params || fit_unnamed || gave)
            && let Some(c) = c.as_object_mut()
        {
            c.insert("params".into(), noted);
        }
        if let Some(shapes) = shapes {
            if let Some(before) = shape_docs {
                let changed: Vec<_> = before
                    .iter()
                    .filter(|(uid, doc)| s.docs.iter().find(|st| st.uid == *uid).is_none_or(|st| !Arc::ptr_eq(doc, &st.doc)))
                    .map(|(uid, _)| *uid)
                    .collect();
                if !changed.is_empty() {
                    // Undo can free an ID that another allocation reuses. Revert can replace
                    // the entire document with other objects bearing the same IDs.
                    shapes.retain(|shape, was_present| {
                        if !changed.contains(&shape.uid) {
                            return true;
                        }
                        let Some(st) = s.docs.iter().find(|st| st.uid == shape.uid && st.reverts == shape.reverts) else { return false };
                        let present = st.doc.node(shape.id).is_some();
                        if !*was_present && present && id != "edit.redo" {
                            return false;
                        }
                        *was_present = present;
                        true
                    });
                }
            }
            if draws && let Some(st) = s.active() {
                for id in &st.selection.objects {
                    // A new drawing can reuse an undone drawing's ID; it is a new allocation.
                    shapes.insert(DrawnShape { uid: st.uid, reverts: st.reverts, id: *id }, true);
                }
            }
        }
        results.push(v);
    }
    if kept_paint_step == Some(cmds.len() as u64) {
        *preview_state = Some(PreviewState::capture(s));
    }
    Ok(results)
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
/// when it changed the active document.
fn step_groups(s: &Session, start: Option<u64>, held: &[(u64, Arc<Document>)]) -> (Vec<u64>, Option<usize>) {
    let end = s.active().map(|d| d.uid);
    let uids = s
        .docs
        .iter()
        .filter(|st| {
            st.undo_group.as_ref().is_some_and(|g| {
                let edited = match held.iter().find(|(uid, _)| *uid == st.uid) {
                    Some((_, d)) => !Arc::ptr_eq(d, &st.doc),
                    None => g.first.is_some(),
                };
                edited || (start == Some(st.uid) && end == start)
            })
        })
        .map(|st| st.uid)
        .collect();
    (uids, if end == start { None } else { s.active })
}

/// The documents as they were before the batch (`start`), whatever the steps did to them: opened
/// ones close, closed or replaced ones (`stash`) come back, and each has its art, selection,
/// history, file, format and saved state again (#1697: undoing the batch's interaction alone left
/// a Save As step's new file and an Undo step's history in place). Files the steps wrote stay
/// written. Lock Guides, Lock Slices and Hide Slices stay as the steps left them, and the guides
/// and slices they keep from being selected are deselected.
fn roll_back(s: &mut Session, start: Vec<DocState>, stash: &[DocState]) {
    let open = std::mem::take(&mut s.docs);
    s.docs = start;
    for st in &mut s.docs {
        // Past the newest revision the document reached, so the restored one redraws.
        let newest = open.iter().chain(stash).filter(|d| d.uid == st.uid).map(|d| d.revision).max().unwrap_or(st.revision);
        st.revision = newest.saturating_add(1);
        crate::deselect_hidden(&s.menu, &st.doc, &mut st.selection);
    }
}
