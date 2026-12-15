//! `command.batch`: several commands as one undo step (in each document they edit).

use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::Document;

use super::super::{Result, Session, bad, str_param};
use crate::{DocState, EngineError};

pub(super) fn batch(s: &mut Session, p: &Value) -> Result<Value> {
    batch_impl(s, p, false)
}

/// A trail is only the basic shape steps the Backtick gesture sends (copies plus the last shape).
pub(crate) fn is_shape_trail(p: &Value) -> bool {
    p["commands"].as_array().is_some_and(|commands| {
        (1..=vectorcraft_tools::shape::MAX_COPIES + 1).contains(&commands.len())
            && commands.iter().all(|step| step["command"].as_str().is_some_and(|id| crate::DRAWS_SHAPE.contains(&id)))
    })
}

/// Keep a trail as one recorded action, rather than flattening it into individually selected shapes.
pub(crate) fn draw_shape_trail(s: &mut Session, p: &Value) -> Result<Value> {
    if !is_shape_trail(p) {
        return Err(bad("shape.drawTrail", "commands must be a nonempty trail of basic shape commands within the copy limit"));
    }
    if s.batch_stash.is_none() {
        return batch_impl(s, p, true);
    }
    // Playback can already be in a batch. Its rollback and undo step cover the trail as well.
    let mut commands = p["commands"].as_array().cloned().unwrap_or_default();
    let label = str_param(p, "label").unwrap_or("Draw Shape Trail");
    let results = run_steps(s, label, None, false, &mut commands, &mut vec![], true)?;
    Ok(json!({ "results": results }))
}

fn batch_impl(s: &mut Session, p: &Value, keep_shape_selection: bool) -> Result<Value> {
    let mut cmds = p.get("commands").and_then(Value::as_array).ok_or_else(|| bad("command.batch", "missing commands"))?.clone();
    let label = str_param(p, "label").unwrap_or("Batch").to_string();
    // The active artboard the app passes, for the steps that act on it.
    let artboard = p.get("artboard").and_then(Value::as_u64);
    // `fileAccess: false` runs the steps with no file access, as a panel plug-in's answer runs. The
    // journal entry keeps it, so a replay skips the same files.
    let (no_files, require_save_path) = execution_options(p)?;
    for step in &cmds {
        execution_options(step)?;
    }
    // What an error rolls back besides the documents: session-level state a step may change
    // (paint defaults, drawing mode, clipboard, the Untitled-N count, a begun undo group, the
    // Concept to Vector jobs, the selected gradient stop, midpoint and freeform point, its saved
    // press selection, the Appearance panel's active row, the Caps Lock state and whether
    // `view.capsLock` set it).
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
    let press_point = s.press_point;
    let appearance_item = s.active_appearance_item.clone();
    let caps_lock = (s.caps_lock, s.caps_lock_set);
    let concept_jobs = s.concept_jobs_snapshot();
    // The documents as they are now, whole: what a failed step brings back. Their art, history,
    // file, format and saved state share their data with the open ones until a step changes them.
    let start = s.docs.clone();
    let active = s.active;
    let style_trail = s.script_in_run.then(|| s.script_style_trail.clone());
    // A rollback puts back the swatch renames recorded before the batch, including any its steps pushed out of the record.
    let swatch_renames = s.swatch_renames.clone();
    let opens = s.plugin_events_mark();
    s.batch_stash = Some(vec![]);
    let mut grouped = Vec::with_capacity(cmds.len());
    // The Type tool keeps what the steps' Undo and Redo change in it, to put back on a rollback.
    s.notify_text_tool("batch.begin");
    let r = crate::file_access::confine(no_files.as_ref(), || {
        run_steps(s, &label, artboard, require_save_path, &mut cmds, &mut grouped, keep_shape_selection)
    });
    let stash = s.batch_stash.take().unwrap_or_default();
    let results = match r {
        Ok(results) => {
            s.notify_text_tool("batch.end");
            if !keep_shape_selection {
                s.batch_steps = Some(grouped);
            }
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
            s.press_point = press_point;
            s.active_appearance_item = appearance_item;
            (s.caps_lock, s.caps_lock_set) = caps_lock;
            s.pending_paint = None;
            s.restore_concept_jobs(concept_jobs);
            return Err(e);
        }
    };
    // Each document the steps edited keeps them as one undo step.
    if !s.previewing {
        s.remember_pending_paint();
        for st in &mut s.docs {
            if let Some(mut it) = st.interaction.take() {
                // Redo restores the new-art colors the whole batch left, not the ones right after a
                // color-mode step.
                if let Some((_, after)) = &mut it.color_mode_paints {
                    after.clone_from(&s.paint);
                    s.batch_paint_docs.push(st.uid);
                }
                st.keep_interaction(it);
            }
        }
        if cmds.iter().any(|step| step["command"] == "select.none") {
            s.notify_deselection();
        }
    }
    // The batch journals itself, whichever document it ends in.
    let mut entry = p.clone();
    if let Some(o) = entry.as_object_mut() {
        o.insert("commands".into(), Value::Array(cmds));
    }
    if s.previewing {
        // The preview journals the resolved steps, including the artboard defaults each ran with.
        s.note_journal("commands", entry["commands"].clone());
    } else if !keep_shape_selection {
        // The shape-trail command journals itself as one action rather than a generic batch.
        s.note_shape_drawn("command.batch", &entry);
        s.journal.push(("command.batch".into(), entry));
    }
    Ok(json!({ "results": results }))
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
/// `grouped` gets each step's undo groups, as [`Session::batch_steps`] keeps them.
fn run_steps(
    s: &mut Session,
    label: &str,
    artboard: Option<u64>,
    require_save_path: bool,
    cmds: &mut [Value],
    grouped: &mut Vec<(Vec<u64>, Option<usize>)>,
    keep_shape_selection: bool,
) -> Result<Vec<Value>> {
    let opening_selection = if keep_shape_selection {
        let doc = s.doc()?;
        Some((doc.uid, doc.selection.clone(), s.active_appearance_item.clone()))
    } else {
        None
    };
    let mut results = Vec::with_capacity(cmds.len());
    for c in cmds {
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
        // The documents with an undo group open, held so that the step's first edit in one copies it.
        let start = s.active().map(|d| d.uid);
        let held: Vec<(u64, Arc<Document>)> = s.docs.iter().filter(|st| st.undo_group.is_some()).map(|st| (st.uid, st.doc.clone())).collect();
        let step_error = |reason: &str| EngineError::Other(format!("batch step {} (`{id}`) failed: {reason}", results.len()));
        let (no_files, step_require_save_path) = execution_options(c)?;
        let standalone_paints = c.get("standalonePaints").and_then(Value::as_bool) == Some(true);
        if standalone_paints {
            // Like a top-level command, this step starts without the preceding command's
            // defaults-only guard. Ordinary batch steps keep sharing that guard.
            s.defaults_only_ran = None;
        }
        let selection =
            (standalone_paints && (id.starts_with("select.") || id == "layer.target")).then(|| s.active().map(|d| d.selection.clone())).flatten();
        let (v, noted) = crate::file_access::confine(no_files.as_ref(), || s.execute_step(&id, &params)).map_err(|e| step_error(&e.to_string()))?;
        if standalone_paints {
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
        grouped.push(step_groups(s, start, &held));
        // The step's journal entry records what it took from the preferences or the clock (a
        // save's date, a new document's), as a command of its own would, and the artboard defaults
        // filled in above. A preview can then append standalone commands without giving them its
        // own artboard default. Resolved fit indices also keep replay independent of tool selection.
        if (c.get("params") != Some(&noted) || fit_unnamed)
            && let Some(c) = c.as_object_mut()
        {
            c.insert("params".into(), noted);
        }
        results.push(v);
    }
    if let Some((uid, selection, appearance_item)) = opening_selection {
        // Draw Behind needs each step's normal selection as the next step's insertion point.
        // Restore only after the last shape, while the batch's undo step is still open.
        s.restore_selection(uid, selection)?;
        s.active_appearance_item = appearance_item;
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
