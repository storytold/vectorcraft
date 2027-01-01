use std::collections::BTreeSet;
use std::sync::Arc;

use vectorcraft_doc::Document;
use vectorcraft_engine_base::params::given;
use vectorcraft_tools::meshedit::{EditPoints, MeshPointSelection};

use super::{
    CommandSpec, DRAWS_SHAPE, DocState, EngineError, Interaction, JOURNALED_READS, NodeId, Result, SELECTS_GIVEN_IDS, Selection, Session,
    TAKES_GUIDE_IDS, Value, cmd, find_command, given_ids, guard, strip_replay_only, waits_for_tool_edit,
};
use crate::action_art::document_of;
use crate::cmd::actionstudio::StrokeSelectionSnapshot;
use crate::command_sets::{find_selects, only_finds};
use crate::interaction::MeshPickSnapshot;
use crate::journaled_file_query;

/// Add `warning` to the `warning` of a command's reply `fields`, and to its `warningDetails` when it lists
/// some, unless it is there. False, changing nothing, when `warning` is no text.
fn add_warning(fields: &mut serde_json::Map<String, Value>, warning: &str) -> bool {
    match fields.get_mut("warning") {
        Some(Value::String(existing)) => {
            if !existing.contains(warning) {
                if !existing.is_empty() {
                    existing.push_str("; ");
                }
                existing.push_str(warning);
            }
        }
        None | Some(Value::Null) => {
            fields.insert("warning".into(), Value::String(warning.into()));
        }
        _ => return false,
    }
    if let Some(details) = fields.get_mut("warningDetails").and_then(Value::as_array_mut).filter(|list| !list.is_empty())
        && !details.iter().any(|detail| detail.as_str() == Some(warning))
    {
        details.push(Value::String(warning.into()));
    }
    true
}

/// The keys whose noted value replaces the one the params give ([`Session::note_journal`]).
const NOTE_WINS: [&str; 10] =
    ["defaultsOnly", "editing", "commands", "with", "follow", "meshPoints", "kerning", "kerningBefore", "story", crate::cmd::KEY_OBJECT_EACH];

/// A command's result `r` with the warnings of the edits it made and of the previews that settling
/// an interaction applied before it ran: `previewWarning` holds them joined. When the command gives no warning of its own,
/// `warning` holds them too and `warningDetails` lists each one, so the status bar shows the command's own warning when
/// there is one. A null result becomes an object holding them; any other result that isn't an object is returned as it is.
fn with_settled_warnings(mut r: Value, settled: &[String]) -> Value {
    if settled.is_empty() {
        return r;
    }
    if r.is_null() {
        r = Value::Object(serde_json::Map::new());
    }
    if let Value::Object(m) = &mut r {
        let w = Value::String(settled.join("; "));
        if m.get("warning").is_none_or(Value::is_null) {
            m.insert("warning".into(), w.clone());
            m.insert("warningDetails".into(), settled.into());
        }
        m.insert("previewWarning".into(), w);
    }
    r
}

/// What [`Session::execute`] compares to tell that a command changed the selection: the counts of
/// what is selected and the first and last object, guide and slice, read in constant time.
type SelectionSummary = ([usize; 5], [Option<NodeId>; 6], bool);

fn selection_summary(s: &Selection) -> SelectionSummary {
    let counts = [s.objects.len(), s.anchors.len(), s.segments.len(), s.guides.len(), s.slices.len()];
    let ends = [s.objects.first(), s.objects.last(), s.guides.first(), s.guides.last(), s.slices.first(), s.slices.last()].map(|id| id.copied());
    (counts, ends, s.symbol_part.is_some())
}

/// Font settings and glyph assignments that changed nothing are not journaled.
fn unchanged_font_settings(id: &str, r: &Value) -> bool {
    (matches!(id, "document.setFontSettings" | "document.assignFontGlyphs" | crate::font_auto_kern::COMMAND)
        && r.get("changed").and_then(Value::as_bool) == Some(false))
        || (id == "document.addGlyphArtboards" && r.get("indices").and_then(Value::as_array).is_some_and(Vec::is_empty))
}

/// Buffer a direct command along with any completed screen export it made.
fn buffer_preview_command(
    it: &mut Interaction,
    id: &str,
    params: Value,
    result: &Value,
    ran_defaults_only: bool,
    basic: bool,
    (selection_changed, defaults_changed): (bool, bool),
) {
    // A confirmation request (an export or package that would replace files) leaves the settings untouched.
    // Replaying it could write files or remember settings if the original collision no longer exists.
    if result.get("replaces").is_some() {
        return;
    }
    if id == "document.exportForScreens" {
        // Folder exports report file names or a ZIP byte count. In-memory exports return file objects or ZIP data.
        if result.get("dataBase64").is_none() && (result["bytes"].is_number() || result["files"].get(0).is_some_and(Value::is_string)) {
            it.screen_exports_written.insert(it.preview_commands.len());
        }
    }
    // An unapplied tool preview is replaced by the direct edit.
    if it.preview_queued {
        it.preview = None;
        it.preview_warn_on_snap = false;
        it.preview_queued = false;
    }
    // Cancellation must preserve the baseline defaults even when the restored selection
    // would otherwise replace them through appearance inheritance.
    it.used_defaults_only |= ran_defaults_only || cmd::asks_defaults_only(id, &params);
    it.preview_selection_changed |= selection_changed;
    it.preview_defaults_only = defaults_changed || ((basic || ran_defaults_only) && it.preview_defaults_only);
    it.preview_commands.push((id.to_string(), params));
}

/// IDs of picked objects whose points have other numbers in the second document ([`EditPoints::keeps_numbers`]), or that
/// are missing from either.
pub(crate) fn renumbered_mesh_picks(before: &Document, after: &Document, picked: &MeshPointSelection) -> Vec<NodeId> {
    if std::ptr::eq(before, after) {
        return Vec::new();
    }
    let ids: BTreeSet<NodeId> = picked.iter().map(|(id, _)| *id).collect();
    let paths = (ids.len() > 1).then(|| before.index_paths(ids.iter().copied()));
    let old_node = |id| match &paths {
        Some(paths) => paths.get(&id).and_then(|p| before.node_at(p)),
        None => before.node_uncached(id),
    };
    let renumbered = |old, new| match (EditPoints::of(old), EditPoints::of(new)) {
        (Some(old), Some(new)) => !old.keeps_numbers(&new),
        (old, new) => old.is_some() != new.is_some(),
    };
    ids.into_iter()
        .filter(|id| match (old_node(*id), after.node(*id)) {
            (Some(old), Some(new)) => old != new && renumbered(old, new),
            _ => true,
        })
        .collect()
}

impl Session {
    /// Run a command callback and keep warnings from every preview it settles or restores.
    pub(crate) fn command_with_settled_warnings(&mut self, f: impl FnOnce(&mut Self) -> Result<Value>) -> Result<Value> {
        let (r, settled) = self.collect_settled_warnings(f);
        r.map(|v| with_settled_warnings(v, &settled))
    }

    /// A command's `enabled` with a temporary selection, leaving the editing state alone.
    fn enabled_with_selection(&mut self, enabled: cmd::Enabled, selection: Selection) -> std::result::Result<(), String> {
        let Some(d) = self.active_mut() else { return enabled(self) };
        let old = std::mem::replace(&mut d.selection, selection);
        let r = enabled(self);
        if let Some(d) = self.active_mut() {
            d.selection = old;
        }
        r
    }

    /// Apply `select.set`'s selection filters to already validated object IDs.
    pub(crate) fn selection_for_given_ids(&self, ids: Option<&[NodeId]>) -> Selection {
        let mut selection = Selection::default();
        selection.set(ids.unwrap_or_default().iter().copied());
        if let Some(st) = self.active() {
            self.filter_given_selection(st, &st.doc.locked_artboards(), &mut selection);
        }
        selection
    }

    /// Checks whether any validated object ID survives the selection filters.
    pub(crate) fn any_selectable_given_id(&self, mut ids: impl Iterator<Item = NodeId>) -> bool {
        let Some(st) = self.active() else { return ids.next().is_some() };
        let locks = st.doc.locked_artboards();
        let mut selection = Selection::default();
        ids.any(|id| {
            selection.objects.push(id);
            self.filter_given_selection(st, &locks, &mut selection);
            !selection.objects.is_empty()
        })
    }

    fn filter_given_selection(&self, st: &DocState, locks: &vectorcraft_doc::LockedArtboards<'_>, selection: &mut Selection) {
        crate::sanity::deselect_hidden(&self.menu, &st.doc, selection);
        if !locks.is_empty() && !selection.objects.is_empty() {
            let new_art = st.new_art_on_locked_artboards(locks, &selection.objects, &st.selection.objects, &st.selection.new_art, None);
            selection.objects.retain(|id| st.doc.layer_object(*id).is_none_or(|n| new_art.contains(&n.id) || !locks.overlaps(n)));
            selection.new_art = std::sync::Arc::new(new_art);
        }
    }

    /// Error, under the command's own id, at the first of `ids` that is malformed, else at the first
    /// that names no node or names a layer or sublayer: a command in [`SELECTS_GIVEN_IDS`] acts on
    /// objects.
    fn check_given_ids(&self, id: &str, params: &Value) -> Result<()> {
        let (Some(st), Some(ids)) = (self.active(), params.get("ids")) else { return Ok(()) };
        let Some(given) = ids.as_array() else { return cmd::checked_ids_param(self, params, "ids", id).map(drop) };
        // A malformed entry anywhere in the list is refused first, under the key and the entry.
        cmd::ids_param(params, "ids", id)?;
        for value in given {
            let node = cmd::checked_id(self, value, id)?;
            if st.doc.node(node).is_some_and(|n| n.is_layer()) {
                return Err(if id.starts_with("object.arrange.") {
                    cmd::bad(id, format!("id {value} is a layer, not an object; move layers with layer.move"))
                } else {
                    cmd::bad(id, format!("id {value} is a layer, not an object"))
                });
            }
        }
        Ok(())
    }

    /// Execute a command by id. This is THE entry point for every frontend.
    pub fn execute(&mut self, id: &str, params: &Value) -> Result<Value> {
        self.execute_with(id, params, cmd::run_spec)
    }

    /// Run a command with a supplied implementation under its usual validation, guards and journal.
    pub(crate) fn execute_with(
        &mut self,
        id: &str,
        params: &Value,
        run_spec: impl FnOnce(&mut Self, &CommandSpec, &Value) -> Result<Value>,
    ) -> Result<Value> {
        self.execute_with_preview(id, params, run_spec, None)
    }

    /// Execute `file.print` with the artwork and layout from a confirmed Print dialog preview.
    /// The params still describe the job in the command journal and control its output format and delivery.
    pub fn execute_print_preview(&mut self, params: &Value, preview: &cmd::print::PreviewArtwork) -> Result<Value> {
        self.execute_with_preview("file.print", params, cmd::run_spec, Some(preview))
    }

    fn execute_with_preview(
        &mut self,
        id: &str,
        params: &Value,
        run_spec: impl FnOnce(&mut Self, &CommandSpec, &Value) -> Result<Value>,
        preview: Option<&cmd::print::PreviewArtwork>,
    ) -> Result<Value> {
        // Plug-ins still loading on other threads ([`Session::load_plugins_in_background`]) are
        // installed before a plug-in command, its own commands included, and before a command that
        // may edit, as they would have been before the window showed; a step of a batch waits for
        // the plug-ins an earlier step started loading.
        if self.plugins_loading() && crate::waits_for_plugin_loads(id) && !only_finds(id, params) {
            self.finish_plugin_loads();
        }
        // Type laid out while the installed fonts were still being read is laid out in them, by the
        // poll below, before a command that edits it or writes it out.
        let waits = crate::waits_for_fonts(id);
        if waits && crate::writes_artwork(id) && self.depth == 0 && !self.previewing {
            self.finish_fonts()?;
        } else if waits && self.awaits_fonts() {
            vectorcraft_text::FontDb::global().wait_for_installed_or_cancel()?;
        }
        let _fonts = waits.then(|| vectorcraft_text::FontWait::current().waiting().enter());
        // A command, a step of a batch included, that leaves the active document with another
        // selection counts as a selection change ([`crate::DocState::selections`]), whichever way
        // it wrote the selection. The selections are compared by a summary that takes constant time.
        let before = self.active().map(|st| (st.uid, st.selections, selection_summary(&st.selection)));
        let picks = [Some(&self.tool), self.lender.as_ref()]
            .map(|tool| tool.and_then(|tool| tool.held_mesh_points()).filter(|points| !points.is_empty()).cloned());
        let points_before = self.active().filter(|_| picks.iter().any(Option::is_some)).map(|st| (st.uid, st.doc.clone(), picks));
        // A document measured before the fonts changed (in another session, or brought back by a
        // canceled preview) is laid out in the fonts now before the command reads it.
        let history_font_poll = self.poll_fonts_before_command(id, params);
        // So are Repeaters evaluated before a plug-in was installed or removed.
        self.poll_plugin_art();
        // The Repeater new Repeaters start from keeps the settings it has before the command.
        cmd::repeater::last::refresh(self);
        let font_warning_revision = self.active().map(|st| (st.uid, st.revision));
        // A saved step reads an explicit null as an omitted value, as it did when it was recorded;
        // anything else that gives null where a value is optional is refused.
        let restoration = self.replaying && params[cmd::fileio::RESTORED_SELECTION] == true && cmd::fileio::restores_selection(id);
        let was_restoring = self.restoring_selection;
        self.restoring_selection |= restoration;
        let r = self.revealing(|s| {
            let saved = s.replaying;
            // The exports a command makes measure type against their pages' edges only with the preference on.
            let edges = s.prefs.warn_type_over_artboard_edge;
            cmd::reading_saved_step(saved, || cmd::rasterfx::checking_type_edges(edges, || s.execute_unwatched(id, params, run_spec, preview)))
        });
        self.restoring_selection = was_restoring;
        if r.is_err()
            && let Some(poll) = history_font_poll
        {
            self.restore_font_selection_after_failed_history_poll(poll);
        }
        // Each step of a batch that ran has unpicked what it renumbered itself, and the steps together say less: a
        // point moved to where another one was looks like that one.
        let steps_checked = id == "command.batch" && r.is_ok() && !self.previewing;
        if let Some((uid, doc, picks)) = points_before.filter(|_| !steps_checked) {
            for (slot, picked) in picks.into_iter().enumerate() {
                if let Some(picked) = picked {
                    self.keep_valid_mesh_picks(uid, &doc, picked, r.is_err(), slot);
                }
            }
        }
        if let Some((uid, selections, summary)) = before
            && let Some(st) = self.document_mut(uid)
            && st.selections == selections
            && selection_summary(&st.selection) != summary
        {
            st.selections = st.selections.wrapping_add(1);
        }
        let mut r = match r {
            Err(e) if restoration => cmd::fileio::skipped_restoration(&e).ok_or(e),
            r => r,
        };
        // A top-level command may have noticed a change to the available fonts before the
        // window's next poll. Report the lost range, and area type that kept its wrap shapes, to
        // automation too, in replies to actual edits or font refreshes. Hybrid commands' query
        // results may be used as dialog parameters, so even an object reply to a read must keep
        // its exact schema.
        if self.depth == 0
            && let Some((uid, key)) = self.active().map(|st| (st.uid, document_of(st)))
            && (self.font_reflow_selection_lost.contains(&uid) || self.type_wrap_warnings.contains_key(&key))
            && (crate::refreshes_fonts(id)
                || (font_warning_revision != self.active().map(|st| (st.uid, st.revision)) && find_command(id).is_some_and(|spec| spec.journal)))
            && let Ok(Value::Object(fields)) = &mut r
        {
            if self.font_reflow_selection_lost.contains(&uid) && add_warning(fields, cmd::FONT_REFLOW_SELECTION_WARNING) {
                self.font_reflow_selection_lost.remove(&uid);
            }
            if self.type_wrap_warnings.get(&key).is_some_and(|warning| add_warning(fields, warning)) {
                self.type_wrap_warnings.remove(&key);
            }
        }
        r
    }

    /// After a command, a step of a batch included, unpick the held mesh points on each
    /// object of document `uid` whose points have other numbers than in `doc`, the document from
    /// before it: an edit, Undo or Redo can renumber them. A command that failed (`failed`: a batch
    /// that rolled back) gives back `picked`, the points picked before it, where their layout still
    /// matches. During an interaction, save the baseline with the first dropped picks for restoration.
    fn keep_valid_mesh_picks(&mut self, uid: u64, doc: &Arc<Document>, picked: MeshPointSelection, failed: bool, slot: usize) {
        let Some(st) = self.active().filter(|st| st.uid == uid) else { return };
        let tool = if slot == 0 { Some(&self.tool) } else { self.lender.as_ref() };
        let Some(tool) = tool else { return };
        let (same_doc, now) = (Arc::ptr_eq(doc, &st.doc), tool.held_mesh_points().filter(|points| !points.is_empty()));
        if same_doc && (!failed || now.is_some_and(|now| Arc::ptr_eq(now, &picked))) {
            return;
        }
        let picked = if failed { picked } else { now.cloned().unwrap_or_default() };
        let renumbered = renumbered_mesh_picks(doc, &st.doc, &picked);
        let picked = if !renumbered.is_empty() {
            if let Some(it) = self.active_mut().and_then(|st| st.interaction.as_mut()) {
                let saved = &mut it.mesh_picks_before_drop[slot];
                if saved.as_ref().and_then(|saved| saved.cleared.as_ref()).is_some_and(|cleared| !Arc::ptr_eq(cleared, &picked)) {
                    *saved = Some(MeshPickSnapshot { doc: doc.clone(), picks: picked.clone(), cleared: None });
                } else {
                    saved.get_or_insert_with(|| MeshPickSnapshot { doc: it.doc.clone(), picks: picked.clone(), cleared: None });
                }
            }
            Arc::new(picked.iter().copied().filter(|(id, _)| !renumbered.contains(id)).collect())
        } else if failed {
            picked
        } else {
            return;
        };
        let tool = if slot == 0 { Some(&mut self.tool) } else { self.lender.as_mut() };
        if let Some(tool) = tool {
            tool.keep_mesh_points(picked);
        }
    }

    /// Run `f`, a top-level entry that changes the active document's rows, current layer or
    /// selection, then ask the Layers panel to reveal what it changed ([`DocState::request_reveal`]).
    /// Nothing is asked inside a command, while an interaction is open or while a tool is busy: the
    /// entry that ends them asks.
    pub(super) fn revealing<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let before = (self.depth == 0 && !self.tool_busy()).then(|| self.active().map(crate::DocState::layers_view)).flatten();
        let r = f(self);
        if let Some(before) = before {
            self.reveal_since(&before);
        }
        r
    }

    /// Ask the Layers panel of the active document to reveal what changed since `before`.
    pub(super) fn reveal_since(&mut self, before: &crate::doc_state::LayersView) {
        if let Some(st) = self.active_mut() {
            st.request_reveal(before);
        }
    }

    fn execute_unwatched(
        &mut self,
        id: &str,
        params: &Value,
        run_spec: impl FnOnce(&mut Self, &CommandSpec, &Value) -> Result<Value>,
        preview: Option<&cmd::print::PreviewArtwork>,
    ) -> Result<Value> {
        let spec = find_command(id).ok_or_else(|| cmd::params::unknown_command(id))?;
        // A clipboard import or a copy of Repeater geometry is a query that replaces what the end of a run sets too.
        let replaces_clipboard = crate::command_sets::query_replaces_clipboard(id);
        let waits = waits_for_tool_edit(id) && !only_finds(id, params);
        if self.depth == 0 && self.script_running() && (waits || replaces_clipboard) {
            return Err(EngineError::Busy);
        }
        // A command-calling plug-in run blocks external document, selection and preference changes.
        // Its completion command can still apply the output.
        let find_selects = find_selects(id, params);
        let changes = (waits && !JOURNALED_READS.contains(&id)) || replaces_clipboard;
        if self.depth == 0 && self.plugin_calls_open() && !self.plugin_calls_end_with(id) && changes {
            return Err(EngineError::PluginBusy);
        }
        // A step of a batch a script runs is held to the same rule as the script's own commands.
        if self.script_in_run && crate::script::refused_call(id, params) && self.script_unfenced != Some(id) {
            return Err(EngineError::Other(crate::script::refused_text(id)));
        }
        // An edit the active tool is computing on another thread (a Shape Builder merge) is
        // applied before a command that may edit, select, save or give a document a new revision,
        // as the click came first. Queries that only read do not wait for it.
        if self.depth == 0 && waits {
            self.finish_tool_edit_later()?;
        }
        let gesture = if self.depth == 0 { self.unrecorded_gesture() } else { None };
        if self.depth == 0
            && let Some(st) = self.active_mut()
        {
            // It belongs to an edit of an earlier command.
            st.unchanged_step = None;
        }
        let outer = std::mem::replace(&mut self.reading, !spec.journal || JOURNALED_READS.contains(&id));
        // A command from outside the tool, while the tool's drag is in progress, is a step of its
        // own before the drag's ([`Session::outside_interaction`]). A find that selects
        // ([`find_selects`]) is journaled (`Session::journal_query`), so it is one too, and so is a
        // font export that writes a file at `path`.
        let writes_file = journaled_file_query(id, params);
        let outside = (spec.journal || find_selects || writes_file) && !self.previewing && !self.in_tool_actions;
        // A preview that a top-level command applied first (a drag with Real-time Drawing off, kept
        // before Undo) reports its warning in the command's result.
        let targeted = params.get("ids").is_some_and(|v| !v.is_null()) || params.get("id").is_some_and(|v| !v.is_null());
        // Restore the caller's suppression before an outside command resumes the preview.
        let outer_suppression = self.suppress_step_subject;
        let execute = |s: &mut Session| {
            s.suppress_step_subject |= targeted;
            let r = s.execute_spec(spec, id, params, run_spec, preview);
            s.suppress_step_subject = outer_suppression;
            r
        };
        // A panic in a command that a plug-in calls passes through here to the guard around that
        // call, after which the session runs on: both flags are put back before it carries on.
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if self.depth == 0 {
                self.command_with_settled_warnings(|s| if outside { s.outside_interaction(id, params, execute) } else { execute(s) })
            } else {
                execute(self)
            }
        }));
        self.suppress_step_subject = outer_suppression;
        self.reading = outer;
        let r = r.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        if self.script_in_run && self.depth > 0 && r.is_ok() {
            crate::script::note_style_lists(self);
        }
        if r.is_ok()
            && let Some(gesture) = gesture
        {
            self.drop_gesture_after_history(gesture);
        }
        // An edit from outside a plug-in's tool ends the tool's gesture at once.
        if self.depth == 0 && self.plugin_tool_gesture_outdated() {
            self.drop_plugin_tool_gesture();
        }
        if self.depth == 0 {
            self.plugin_events_after_command();
        }
        r
    }

    /// Whether these command-specific targets require only an open document.
    pub(crate) fn names_its_target(&self, id: &str, params: &Value, has_given_ids: bool) -> bool {
        let has = |key: &str| params.get(key).is_some_and(|v| !v.is_null());
        match id {
            "edit.clear" => params.get("ids").is_some() || ["points", "meshPoints"].iter().any(|key| given(params, key).is_some()),
            "edit.copy" | "edit.cut" => params.get("selectedArtboards").is_some(),
            "type.changeCase" => !has_given_ids && has("selectedText"),
            "graph.setData" | "graph.setType" | "graph.column" | "graph.marker" | "object.mockup.release" => has("id"),
            "object.mockup.make" => has("photo"),
            "object.mockup.replaceArtwork" => has("id") || (has("ids") && cmd::mockup::selected_mockup(self).is_some()),
            _ => false,
        }
    }

    /// Is command `id` available with `params`, which name the objects `given`? `selects_first` tells that it
    /// selects those objects before it runs.
    fn enabled_for_params(
        &mut self,
        spec: &CommandSpec,
        id: &str,
        params: &Value,
        given: Option<Vec<NodeId>>,
        selects_first: bool,
    ) -> std::result::Result<(), String> {
        if self.names_its_target(id, params, given.is_some()) {
            return cmd::has_doc(self);
        }
        if selects_first {
            return self.enabled_with_selection(spec.enabled, self.selection_for_given_ids(given.as_deref()));
        }
        // These two take an empty `ids` as no objects, never as the selection.
        let none_named = || params.get("ids").and_then(Value::as_array).is_some_and(Vec::is_empty);
        let given = given.or_else(|| (matches!(id, "type.insert" | "type.pathOptions") && none_named()).then(Vec::new));
        match given {
            // A path of a compound path given in `ids` is the object itself; selected, it stands for
            // the compound path.
            Some(objects) if id == "object.textWrap.release" => cmd::textwrap::can_release(self, &objects),
            // Objects given as `ids` (or `id`) stand in for the selection: the command is enabled
            // as it is with them selected (#1575). Insert then leaves the Type tool's caret alone.
            Some(objects) => {
                let enabled: cmd::Enabled = if id == "type.insert" { cmd::typemenu::has_selected_text } else { spec.enabled };
                self.enabled_with_selection(enabled, Selection { objects, ..Selection::default() })
            }
            None => (spec.enabled)(self),
        }
    }

    /// The guide commands take ruler guides by index; an object command given one's id is refused.
    fn refuse_ruler_guides(&self, id: &str, ids: &[NodeId]) -> Result<()> {
        if TAKES_GUIDE_IDS.contains(&id) {
            return Ok(());
        }
        let Some(st) = self.active() else { return Ok(()) };
        match ids.iter().find(|i| st.doc.node(**i).is_some_and(|n| n.is_ruler_guide())) {
            Some(NodeId(guide)) => Err(cmd::bad(id, format!("id {guide} is a ruler guide, not an object"))),
            None => Ok(()),
        }
    }

    fn execute_spec(
        &mut self,
        spec: &'static CommandSpec,
        id: &str,
        params: &Value,
        run_spec: impl FnOnce(&mut Self, &CommandSpec, &Value) -> Result<Value>,
        preview: Option<&cmd::print::PreviewArtwork>,
    ) -> Result<Value> {
        // Coordinates the command checks without the document are checked against the active
        // document's limit (an infinite canvas reaches further); a command with no document open
        // uses a standard canvas's.
        let _limit = vectorcraft_doc::canvas::CoordLimit::set(self.active().map_or(crate::MAX_COORD, |st| st.doc.coord_limit()));
        // A key the command's params description doesn't name is a parameter error (#1442), before
        // anything runs, for the commands other commands run too. A `command.batch` or an
        // `action.batch` checks its steps before the first one runs, and each step is checked again
        // as it runs, against the document the steps before it left (the effects `effect.setParams`
        // edits). Of saved steps played with `replay`, only the files the command reads and the words
        // that say how an effect's value counts are checked, the latter in all steps of a batch before
        // the first one.
        if self.replaying {
            cmd::params::check_saved_file_values(id, spec.params, params)?;
            cmd::params::check_saved_effect_value_words(id, params)?;
        } else {
            self.check_params(id, params)?;
        }
        // A command with a parameter schema runs only with params that pass it, and with the
        // defaults of omitted values filled in; the journal keeps the params as given. Saved steps
        // keep their keys the schema doesn't name, as above.
        let checked = crate::schemas::check(spec, params, self.replaying)?;
        let run_params = checked.as_ref().unwrap_or(params);
        // Objects given as `id` (where it stands for `ids` of one) or as `ids` beside it are checked
        // before anything else: a malformed one, or one naming no object, is an error under this
        // command's id, never the selection in its place. `effect.apply {id: "stylize.dropShadow"}`
        // without `effect` names the effect (its older key), not an object.
        let effect_named = id == "effect.apply"
            && params.get("effect").is_none()
            && params.get("ids").is_none_or(Value::is_null)
            && params.get("id").and_then(Value::as_str).is_some_and(|e| !e.starts_with('$'));
        if cmd::params::id_stands_for_ids(spec.params) && !effect_named && self.active().is_some() {
            // `effect.refreshDeferred` and `links.unembed` look their objects up themselves: they
            // can also be in the art of a symbol, pattern, brush or opacity mask.
            if matches!(id, "effect.refreshDeferred" | "links.unembed") {
                cmd::given_object_ids(params, id)?;
            } else {
                cmd::given_nodes(self, params, id, TAKES_GUIDE_IDS.contains(&id))?;
            }
        }
        if SELECTS_GIVEN_IDS.contains(&id) {
            self.check_given_ids(id, params)?;
        }
        // An `ids` list with an entry that is not an object id, or an `ids` that is not a list, is
        // refused under the command's id before the menu check, which would otherwise run on the
        // other entries or on the selection. This holds with no document open too, where commands
        // such as `effect.list` still run.
        if cmd::params::takes_key(spec.params, "ids") {
            cmd::ids_param(params, "ids", id)?;
        }
        // Clear's menu needs a selection; an agent supplying explicit targets only needs a
        // document. The command validates those targets before making any edit. Cut and Copy given
        // the artboards the journal recorded need only a document too, whatever is selected and
        // whichever tool is chosen, and so does Change Case given the characters the journal recorded.
        let given = given_ids(spec.params, params);
        if let Some(ids) = &given {
            self.refuse_ruler_guides(id, ids)?;
        }
        // Selection-only commands apply `select.set` before running. Check enablement against
        // the objects that selection will keep, including when the requested list is empty.
        let select_first = SELECTS_GIVEN_IDS
            .contains(&id)
            .then(|| {
                params
                    .get("ids")
                    .filter(|v| !v.is_null())
                    .cloned()
                    .or_else(|| given.as_ref().map(|ids| ids.iter().map(|i| i.0).collect::<Vec<_>>().into()))
            })
            .flatten();
        if let Err(why) = self.enabled_for_params(spec, id, params, given, select_first.is_some()) {
            return Err(EngineError::Disabled(id.to_string(), why));
        }
        // Only top-level commands are journaled (commands that call other commands would otherwise
        // be recorded twice and replay differently).
        if self.depth == 0 {
            self.journal_note.clear();
            self.batch_input_notes = None;
            self.note_depth = 1;
            self.journal_query = false;
            self.defaults_only_ran = None;
            self.weight_given_back = None;
            // A frontend can set the paints between commands.
            self.settle_new_art_patterns(false);
            self.batch_stash = None;
            self.batch_step_prefix = None;
            self.batch_steps = None;
        }
        // A selection-only command given `ids` (or `id`) selects them first, in the same undo step
        // (#2130); when the command then fails, the selection (and the current layer selecting
        // them made current) goes back to how it was, as when the ids are refused.
        let selected_before = select_first.as_ref().and(self.active()).map(|d| (d.uid, d.selection.clone(), d.active_layer, d.selections));
        // Only a selection command that changes the selection loads its paints for new art: other
        // commands, and clicking what is already selected, keep a sampled paint in the proxies.
        let selection_was = cmd::select::loads_paints(id, run_params).then(|| self.active().map(|d| d.selection.clone())).flatten();
        let drawing_state = self
            .active()
            .filter(|d| {
                !self.previewing && self.depth == 0 && d.interaction.as_ref().is_some_and(|it| it.tool_joined && !it.preview_selection_changed)
            })
            .map(|d| (d.selection.clone(), self.paint.clone()));
        let run = |s: &mut Session| {
            // A step of an action takes the text that is selected now.
            let on_selection = cmd::type_selection::resolved(s, id, run_params)?;
            let run_params = on_selection.as_ref().unwrap_or(run_params);
            if let Some(ids) = &select_first {
                s.execute("select.set", &serde_json::json!({ "ids": ids }))?;
            }
            let run_it = |s: &mut Session| match preview {
                Some(_) => cmd::print::print_with_art(s, run_params, preview),
                None => run_spec(s, spec, run_params),
            };
            // A command that writes the document as it looks reads it laid out in the fonts now, also
            // while an interaction or a tool keeps the open document from being.
            let r = if crate::command_sets::reads_layout(id) { s.with_layout_now(run_it) } else { run_it(s) };
            if r.is_err()
                && let Some((uid, selection, layer, selections)) = selected_before
                && let Some(st) = s.docs.iter_mut().find(|d| d.uid == uid)
            {
                st.selection = selection;
                st.active_layer = layer;
                st.selections = selections;
                st.revision += 1;
            }
            r
        };
        // The entries the command journals belong to the undo groups of the documents it edits, and to
        // the group of the document it starts in when it ends there too.
        let (doc, mut journal, grouped) = (self.active().map(|d| d.uid), self.journal.len(), self.undo_group_docs());
        let open = (self.depth == 0).then(|| self.docs.iter().map(|d| d.uid).collect::<Vec<_>>());
        let (art_before, art_from) = (self.next_art_ids(), journal);
        let stroke_before = self.action_studio_stroke_selection(id);
        let r = if self.depth == 0 { self.run_guarded(id, run) } else { self.run_nested(run) };
        // Colors are drawn and converted through the profiles of the document in front now, also
        // after an undone or redone Assign Profile, a failed or panicked command's documents put
        // back, and a batch step, before the next step converts through them.
        self.sync_front_profiles();
        if self.depth != 0 {
            // The next batch step can measure/outline definitions this step adopted.
            cmd::compositefonts::sync(self);
            // It can read Repeaters whose boundary draws a plug-in effect too.
            self.evaluate_plugin_art_after_step();
        }
        if r.is_err() && self.depth == 0 {
            self.batch_paint_docs.clear();
            // A failed or panicked command's documents are put back: type is drawn in their
            // composite fonts again, not in those the command set.
            cmd::compositefonts::sync(self);
        }
        let r = r?;
        if self.in_tool_actions {
            self.mark_pen_endpoint(id);
        }
        if self.depth == 0 {
            // A color-mode history step restores exact new-art colors; selection inheritance
            // must not immediately replace that restoration.
            let restored = self.active().is_some_and(|d| match id {
                "edit.undo" => d.history.redo.last().is_some_and(|e| e.color_mode_paints.is_some()),
                "edit.redo" => d.history.undo.last().is_some_and(|e| e.color_mode_paints.is_some()),
                _ => false,
            });
            if !restored {
                let keep_paints = self.restoring_selection && run_params[cmd::fileio::KEEP_NEW_ART_PAINTS] == true;
                if keep_paints {
                    self.note_defaults_only();
                }
                self.inherit_new_art();
                if !keep_paints && selection_was.is_some_and(|was| self.active().is_some_and(|d| d.selection != was)) {
                    self.load_selection_paints();
                }
            }
            for uid in std::mem::take(&mut self.batch_paint_docs) {
                if let Some(st) = self.docs.iter_mut().find(|d| d.uid == uid)
                    && let Some(e) = st.history.undo.last_mut()
                    && let Some((_, after)) = &mut e.color_mode_paints
                {
                    after.clone_from(&self.paint);
                    e.recost_paints();
                    st.trim_history();
                }
            }
        }
        if let Some(open) = open {
            self.finish_opened_command(id, &open);
        }
        let journaled = spec.journal || (self.depth == 0 && std::mem::take(&mut self.journal_query));
        let typing = cmd::typing_in_progress(self);
        let unchanged_settings = unchanged_font_settings(id, &r) || (id == cmd::newtype::ID && cmd::newtype::only_reads(params));
        // Selecting the typed text must leave its pending preview intact. Every other journaled
        // command is recorded, including commands that only change defaults or preferences.
        if journaled
            && !unchanged_settings
            && !crate::command_sets::svg_source_unchanged(id, &r)
            && self.depth == 0
            && !(id == "select.all" && self.tool_wants_text() && typing)
            && (!self.previewing || self.active().is_none_or(|d| d.interaction.is_none()))
        {
            // Session::preview takes the notes for previews itself, after execute returns.
            let p = self.noted(params);
            let ran_defaults_only = self.defaults_only_ran.is_some();
            let basic = self.prefs.new_art_basic;
            // Refreshing fonts changes shared font state and measured bounds, not artwork. It
            // survives preview cancellation and must not turn layout cache changes into an undo step.
            // Commands that leave typing active are already accepted independently of its
            // replaceable text preview. Journal them now without consuming that preview.
            let changes = drawing_state.map_or((false, false), |(selection, paint)| {
                (self.active().is_some_and(|st| st.selection != selection), ran_defaults_only && self.paint != paint)
            });
            let buffered = self.active_mut().and_then(|d| d.interaction.as_mut()).filter(|it| super::edit::journals_in_preview(it, id, typing));
            if let Some(it) = buffered {
                buffer_preview_command(it, id, p, &r, ran_defaults_only, basic, changes);
            } else {
                self.journal_preview_output_before_save(id, &mut journal);
                self.note_shape_drawn(id, &p);
                self.journal.push((id.to_string(), p.clone()));
                self.note_entry_art(&art_before, art_from);
                // The Action Studio list records what the journal records, into the document
                // the command leaves in front, bound to this exact journal entry slot.
                let live = self.record_action_studio_after(id, &p, stroke_before, cmd::actionstudio::stroke_art(id, &r), &art_before, Vec::new());
                self.keep_take_back(live);
            }
        }
        if self.depth == 0 {
            self.journal_in_undo_groups(doc, &grouped, journal);
            self.trim_histories();
            self.after_command(Some(id));
        } else if matches!(id, "edit.undo" | "edit.redo") {
            // A step of `command.batch`: the tool hears of it as it does of the command alone.
            self.notify_text_tool(id);
        }
        Ok(r)
    }

    /// Sync open undo groups, composite fonts, and font/plug-in relayout after a command leaves
    /// documents open.
    fn finish_opened_command(&mut self, id: &str, open: &[u64]) {
        self.open_undo_groups_in_new_documents(open);
        // Type is drawn in the composite fonts of the documents open now, an undone or opened
        // document's included.
        cmd::compositefonts::sync(self);
        // A document the command brought back measured in other fonts (Undo, Redo, leaving
        // symbol editing, New Document from State) is laid out in the fonts now, in those
        // composite fonts, also where no frame polls for it (the automation interface), and
        // before the active tool hears of the command below. The Type tool keeps its caret within
        // the text that flowed; Undo and Redo place it by the text as it ends.
        let relaid = self.poll_fonts_quietly().0;
        // The same for Repeaters evaluated before a plug-in was installed or removed, by this
        // command included.
        if (self.poll_plugin_art_quietly().0 || relaid) && !matches!(id, "edit.undo" | "edit.redo") {
            self.notify_text_tool("text.relayoutAfterCommand");
        }
    }

    /// Is the interface in Japanese? Then new type starts with em box top-to-top leading and em
    /// box centre character alignment (#432).
    pub fn japanese_interface(&self) -> bool {
        self.ui_language.as_deref().unwrap_or(&self.prefs.interface_language).eq_ignore_ascii_case("ja")
    }

    /// Record `key: value` in the running top-level command's journal entry (or its interaction's
    /// preview, or its step in a batch) unless its params give `key`. A null gives nothing, and
    /// a noted key of [`NOTE_WINS`] replaces the params' own value.
    pub fn note_journal(&mut self, key: &str, value: Value) {
        if self.depth == self.note_depth {
            self.journal_note.insert(key.to_string(), value);
        }
    }

    /// Whether a command can take a value from the preferences and note it for a replay ([`Session::note_journal`]):
    /// not in a replay, nor in a command that a running filter plug-in calls, whose notes are not kept.
    pub(crate) fn notes_preferences(&self) -> bool {
        !self.replaying() && self.keeps_notes()
    }

    /// Whether a journal entry or a batch step keeps what the running command notes ([`Session::note_journal`]). It
    /// keeps nothing from a command that a running filter plug-in calls, live or in a replay.
    pub(crate) fn keeps_notes(&self) -> bool {
        self.depth == 0 || self.depth == self.note_depth
    }

    /// Journal the running query command when it is the top-level command: it changed the
    /// selection (`document.find {select: true}`), so an action recorded around it repeats that.
    pub(crate) fn journal_query(&mut self) {
        if self.depth == 1 {
            self.journal_query = true;
        }
    }

    /// Run `id` as a step of the running command, which journals its steps (`command.batch`):
    /// → the step's result and its params with what it noted ([`Session::note_journal`]), for the
    /// step in the running command's journal entry.
    pub(crate) fn execute_step(&mut self, id: &str, params: &Value) -> Result<(Value, Value)> {
        let outer = (std::mem::take(&mut self.journal_note), self.note_depth);
        self.note_depth = self.depth + 1;
        let resolved;
        let run_params = if self.replaying
            && crate::cmd::actionstudio::EFFECT_TARGET_COMMANDS.contains(&id)
            && params.get("params").and_then(|p| p.get("originRel")).is_some()
        {
            let mut p = params.clone();
            crate::cmd::actionstudio::resolve_effect_origin(self, &mut p);
            resolved = p;
            &resolved
        } else if self.replaying
            && matches!(id, "object.scale" | "object.reflect" | "object.shear" | "object.transform")
            && params.get("originRel").is_some()
        {
            let mut p = params.clone();
            crate::cmd::actionstudio::resolve_transform_origin(self, id, &mut p);
            resolved = p;
            &resolved
        } else {
            params
        };
        let r = self.execute(id, run_params);
        let noted = self.noted(params);
        (self.journal_note, self.note_depth) = outer;
        Ok((r?, noted))
    }

    /// [`Session::preview`] run by a command: the preview notes what it took from the preferences or
    /// the clock in its own params, as [`Session::execute_step`] runs a step.
    pub(crate) fn preview_step(&mut self, id: &str, params: &Value) -> Result<Value> {
        let outer = (std::mem::take(&mut self.journal_note), self.note_depth);
        self.note_depth = self.depth + 1;
        let r = self.preview(id, params);
        (self.journal_note, self.note_depth) = outer;
        r
    }

    /// [`Session::execute`] for saved steps: a journal entry or an action's steps, recorded by this
    /// version or an older one. Keys a command's params description doesn't name (a key it no longer
    /// reads, an effect parameter it no longer takes) are taken, by the commands it runs too, so what
    /// was recorded still plays (#1442). An explicit null for an optional value that the shared
    /// param readers read (a switch, a number, a string, an index, a color or the objects), or for
    /// `data` in `object.repeater.make`, reads as
    /// omitted, as it did before those readers refused it. So does a value of another type for a switch, a
    /// text or a list of names that an older version recorded without checking it, such as `locked` in
    /// `variable.lock`, and for some other params of older steps. A number outside a range checked by
    /// `in_range` reads as the nearest end, and one below the least value checked by `at_least` as that
    /// value. Grid-repeat counts are truncated first. `graph.create` reads a negative side without
    /// its sign before applying the lower limit. Everything else is checked as `execute` checks it.
    pub fn replay(&mut self, id: &str, params: &Value) -> Result<Value> {
        let outer = self.set_replaying(true);
        let r = self.execute(id, params);
        self.set_replaying(outer);
        r
    }

    /// Commands the Action Studio list never records: selection changes (including
    /// anchor picks), new documents, live-shape property edits, undo and redo, printing,
    /// text edits, proxy toggles, and tool and export parameter settings. They journal (and
    /// so undo and replay) as usual; they just leave no entry behind.
    const ACTION_STUDIO_SILENT: [&str; 20] = [
        "select.all",
        "select.none",
        "select.set",
        "select.toggle",
        "select.anchors",
        "select.anchorsMany",
        "object.setLiveShape",
        "path.appendAnchor",
        "path.curvature",
        "path.curvatureEdit",
        "path.split",
        "file.new",
        "edit.undo",
        "edit.redo",
        "edit.undoGroup.begin",
        "edit.undoGroup.end",
        "print.setup",
        "file.print",
        "paint.toggleActive",
        "text.editRange",
    ];

    /// Whether a command id stays out of the Action Studio list: a silenced id, or a
    /// parameter-settings command (`brush.options`, `pattern.options` and the like).
    pub(crate) fn action_studio_silent(id: &str) -> bool {
        Self::ACTION_STUDIO_SILENT.contains(&id) || id.ends_with(".options") || id.ends_with(".objectOptions") || id.ends_with(".settings")
    }

    /// Whether the active document is currently recording into Action Studio (not replaying
    /// saved steps and not paused).
    pub(crate) fn action_studio_recording(&self) -> bool {
        !self.replaying && self.active().is_some_and(|st| !st.action_studio.recording_paused)
    }

    /// Attach `live`, what the newest journal entry recorded in Action Studio, to that entry, and let
    /// go of the take-back info of old entries that no open undo group can cancel.
    pub(crate) fn keep_take_back(&mut self, live: Option<crate::journal::LiveTakeBack>) {
        let Some(slot) = self.journal.len().checked_sub(1) else { return };
        self.journal.set_live(slot, live);
        // Both lists of a group are in entry order.
        let groups = self.docs.iter().filter_map(|st| st.undo_group.as_ref());
        let open = groups.flat_map(|g| g.journal.first().map(|&(n, _)| n).into_iter().chain(g.steps.first().map(|&(n, _)| n))).min();
        self.journal.trim_live(open);
    }

    /// Record a journaled command in the active document's Action Studio list, named by its
    /// command's label: what the journal block above and the preview commit both do.
    /// Nothing is recorded while saved steps play, while paused, or for the Action Studio
    /// commands, which are not journaled anyway. Returns the take-back target bound to the
    /// journal slot.
    pub(crate) fn record_action_studio(&mut self, id: &str, params: &Value) -> Option<crate::journal::LiveTakeBack> {
        self.record_action_studio_after(id, params, self.action_studio_stroke_selection(id), None, &[], Vec::new())
    }

    /// Capture the newest stroke's selection before the top-level command `id` runs.
    fn action_studio_stroke_selection(&self, id: &str) -> Option<StrokeSelectionSnapshot> {
        if self.depth != 0 || self.previewing || !self.action_studio_recording() {
            return None;
        }
        let st = self.active()?;
        StrokeSelectionSnapshot::capture(st, &st.doc, &st.selection, id)
    }

    /// Record a command with its starting stroke selection and any art it drew. `art_before` holds the
    /// next object ids from before it ran, and is empty when they are not known. `steps_made` is the
    /// type that the steps of a `command.batch` made, for [`Session::made_with_type`].
    pub(crate) fn record_action_studio_after(
        &mut self,
        id: &str,
        params: &Value,
        stroke_before: Option<StrokeSelectionSnapshot>,
        stroke_art: Option<NodeId>,
        art_before: &[crate::action_art::NextId],
        steps_made: Vec<vectorcraft_doc::MadeArt>,
    ) -> Option<crate::journal::LiveTakeBack> {
        let is_xform = matches!(id, "object.rotate" | "object.scale" | "object.reflect" | "object.shear" | "object.transform" | "command.batch");
        if !self.action_studio_recording() || id.starts_with("actionStudio.") || Self::action_studio_silent(id) {
            if is_xform {
                self.rotate_pivot_rel = None;
            }
            return None;
        }
        // A PDF password is never recorded: an action does not keep PDF passwords either.
        if Self::has_pdf_password(params) {
            if is_xform {
                self.rotate_pivot_rel = None;
            }
            return None;
        }
        let rotate_rel = if is_xform { self.rotate_pivot_rel.take() } else { None };
        let unselected = self.drawn_by_hand && crate::cmd::actionstudio::is_unselected_stroke(id, params);
        let selecting = (self.drawn_by_hand && !unselected && !self.prefs.select_newly_drawn_objects)
            .then(|| crate::cmd::actionstudio::selecting_new_art(id, params.clone()));
        let (id, params) = selecting.as_ref().map_or((id, params), |(id, params)| (*id, params));
        let (rec_id, recorded_params) = if self.updating_changed_links && id == "links.update" {
            // Played back, it looks for what has changed then.
            ("links.updateChanged", serde_json::json!({}))
        } else if id == "object.transform"
            && let Some(rotated) = crate::cmd::actionstudio::rotate_params_from_transform(params, rotate_rel)
        {
            ("object.rotate", rotated)
        } else {
            let mut recorded_params = params.clone();
            // Record transform origins relative to the object instead of artboard coordinates,
            // so playing them on another object acts about the equivalent relative point.
            if matches!(id, "object.rotate" | "object.scale" | "object.reflect" | "object.shear")
                && let Some(obj) = recorded_params.as_object_mut()
                && obj.remove("origin").is_some()
                && let Some([rx, ry]) = rotate_rel
                && (rx.abs() > 1e-9 || ry.abs() > 1e-9)
            {
                obj.insert("originRel".to_string(), serde_json::json!([rx, ry]));
            } else if id == "object.transform"
                && params.get("ids").is_none_or(Value::is_null)
                && params.get("anchors").and_then(Value::as_bool) != Some(true)
                && let Some([rx, ry]) = rotate_rel
                && let Some(obj) = recorded_params.as_object_mut()
            {
                obj.insert("originRel".to_string(), serde_json::json!([rx, ry]));
            } else if id == "command.batch"
                && let Some([rx, ry]) = rotate_rel
                && let Some(steps) = recorded_params.get_mut("commands").and_then(Value::as_array_mut)
            {
                // Committed preview batches keep the pivot on the single transform step they ran.
                let mut xform_indices = steps.iter().enumerate().filter_map(|(i, step)| {
                    let cmd = step.get("command").and_then(Value::as_str)?;
                    let _ = step.get("params").filter(|v| !v.is_null())?;
                    matches!(cmd, "object.rotate" | "object.scale" | "object.reflect" | "object.shear" | "object.transform").then_some(i)
                });
                if let Some(idx) = xform_indices.next()
                    && xform_indices.next().is_none()
                    && let Some(step) = steps.get_mut(idx)
                {
                    let cmd = step.get("command").and_then(Value::as_str).unwrap_or("").to_string();
                    let step_p = step.get("params").filter(|v| !v.is_null()).cloned().unwrap_or_else(|| serde_json::json!({}));
                    if cmd == "object.transform"
                        && let Some(rotated) = crate::cmd::actionstudio::rotate_params_from_transform(&step_p, Some([rx, ry]))
                        && let Some(obj) = step.as_object_mut()
                    {
                        obj.insert("command".to_string(), Value::String("object.rotate".to_string()));
                        obj.insert("params".to_string(), rotated);
                    } else if cmd == "object.transform"
                        && step_p.get("ids").is_none_or(Value::is_null)
                        && step_p.get("anchors").and_then(Value::as_bool) != Some(true)
                        && let Some(obj) = step.get_mut("params").and_then(Value::as_object_mut)
                    {
                        obj.insert("originRel".to_string(), serde_json::json!([rx, ry]));
                    } else if matches!(cmd.as_str(), "object.rotate" | "object.scale" | "object.reflect" | "object.shear")
                        && (rx.abs() > 1e-9 || ry.abs() > 1e-9)
                        && let Some(obj) = step.get_mut("params").and_then(Value::as_object_mut)
                        && obj.remove("origin").is_some()
                    {
                        obj.insert("originRel".to_string(), serde_json::json!([rx, ry]));
                    }
                }
            } else if let Some(rel) = crate::cmd::actionstudio::relative_effect_params(self, id, &recorded_params) {
                recorded_params = rel;
            }
            (id, recorded_params)
        };
        // Coalesce repeated setter updates inside one open undo scope (e.g. dragging Opacity in
        // Properties): take back the previous intermediate entry (restoring anything it evicted)
        // before recording the latest value, so a drag leaves one entry and never pushes out old ones.
        let coalesce_slot = self.active().and_then(|st| {
            if !Self::is_coalescible_in_scope(rec_id) {
                return None;
            }
            let g = st.undo_group.as_ref()?;
            let min_slot = g.joined_scopes.last().map_or(0, |j| j.journal);
            let &(prev_slot, None) = g.journal.last()? else { return None };
            if prev_slot < min_slot {
                return None;
            }
            let (prev_cmd, prev_params) = self.journal.get(prev_slot)?;
            if prev_cmd != rec_id
                || !Self::same_object_keys(prev_params, params)
                || ["id", "ids", "meshPoints", "item", "index", "target"].iter().any(|key| prev_params.get(key) != params.get(key))
            {
                return None;
            }
            Some(prev_slot)
        });
        let mut replaced_link = None;
        if let Some(prev_slot) = coalesce_slot
            && let Some(prev_tb) = self.journal.take_live(prev_slot)
            && let Some(st) = self.docs.iter_mut().find(|st| st.uid == prev_tb.doc_uid && st.reverts == prev_tb.reverts)
        {
            replaced_link = prev_tb.recorded.id.and_then(|entry| st.action_studio.find_entry(entry)).and_then(|entry| entry.ran_on_stroke);
            prev_tb.undo(st);
        }
        let label = crate::cmd::find_command(rec_id).map(|spec| spec.label)?;
        let made = self.made_with_type(id, params, art_before, steps_made);
        let st = self.active_mut()?;
        let ran_on_stroke = replaced_link.or_else(|| stroke_before.and_then(|snapshot| snapshot.entry_for(st, rec_id, &recorded_params)));
        st.record_live_entry(label, rec_id, recorded_params, ran_on_stroke, stroke_art.filter(|_| unselected), made)
    }

    /// Whether `params` hold a non-empty PDF password anywhere in them (`openPassword`,
    /// `permissionsPassword` from export, or `password` from `file.place`).
    pub(crate) fn has_pdf_password(params: &Value) -> bool {
        match params {
            Value::Object(m) => {
                m.iter().any(|(k, v)| {
                    matches!(k.as_str(), "openPassword" | "permissionsPassword" | "password") && v.as_str().is_some_and(|p| !p.is_empty())
                }) || m.values().any(Self::has_pdf_password)
            }
            Value::Array(items) => items.iter().any(Self::has_pdf_password),
            _ => false,
        }
    }

    /// Whether [`Session::execute`] plays saved steps as [`Session::replay`] does. A frontend that
    /// runs saved steps through its own path to `execute` sets it around that call, and puts back the
    /// value this returns, which it had before.
    pub fn set_replaying(&mut self, on: bool) -> bool {
        std::mem::replace(&mut self.replaying, on)
    }

    /// Whether saved steps are playing ([`Session::set_replaying`]).
    pub fn replaying(&self) -> bool {
        self.replaying
    }

    /// Whether the commands that run now draw what a person draws with a tool or in its dialog. Their
    /// `select: false` then comes from Select Newly Drawn Objects, and the Action Studio list leaves it
    /// out. A dialog that draws sets it around its command, and puts back the value this returns.
    pub fn set_drawn_by_hand(&mut self, on: bool) -> bool {
        std::mem::replace(&mut self.drawn_by_hand, on)
    }

    /// Note that journal entry `id` with `params` drew a shape ([`DRAWS_SHAPE`], also on the active
    /// perspective plane as `perspective.draw` naming one, and as a step of `command.batch`), unless
    /// saved steps are playing or a script runs.
    pub(crate) fn note_shape_drawn(&mut self, id: &str, params: &Value) {
        let shape = |id: &str| DRAWS_SHAPE.contains(&id) || id == "shape.drawTrail";
        let draws = |id: &str, params: Option<&Value>| {
            shape(id) || (id == "perspective.draw" && params.and_then(|p| p.get("command")).and_then(Value::as_str).is_some_and(shape))
        };
        let in_batch = || {
            params.get("commands").and_then(Value::as_array).is_some_and(|steps| {
                steps.iter().any(|step| step.get("command").and_then(Value::as_str).is_some_and(|c| draws(c, step.get("params"))))
            })
        };
        if !self.replaying && !self.script_in_run && (draws(id, Some(params)) || (id == "command.batch" && in_batch())) {
            self.shape_drawn = true;
        }
    }

    /// Whether a shape was drawn since the last call: a drag of a shape tool that was committed, OK
    /// in its dialog, or a [`DRAWS_SHAPE`] command (alone or as a batch step). Saved steps that play
    /// ([`Session::replay`]) and a script's commands do not count. A frontend that shows the
    /// Transform panel after a new shape asks this.
    pub fn take_shape_drawn(&mut self) -> bool {
        std::mem::take(&mut self.shape_drawn)
    }

    /// The files the engine's own save commands (on their own or as steps of a batch, an action or a
    /// script) wrote since the last call as their documents' own, the last one for each document. A
    /// frontend that watches its documents' files asks this. A save the frontend writes itself
    /// ([`cmd::fileio::SaveJob`]) is not listed.
    pub fn take_saved_files(&mut self) -> Vec<cmd::fileio::SavedFile> {
        std::mem::take(&mut self.saved_files)
    }

    /// Keeps `saved` for [`Session::take_saved_files`], under the document's own path, when it is its
    /// document's own file (also reached through `..` or a link). A copy written to another file
    /// leaves what is kept as it is.
    pub(crate) fn note_saved_file(&mut self, mut saved: cmd::fileio::SavedFile) {
        let docs = &self.docs;
        let own = docs.iter().find(|d| d.uid == saved.uid).and_then(|d| d.path.as_ref());
        let Some(own) = own.filter(|own| **own == saved.path || cmd::fileio::same_file(own, &saved.path)) else { return };
        saved.path.clone_from(own);
        self.saved_files.retain(|f| f.uid != saved.uid && docs.iter().any(|d| d.uid == f.uid));
        self.saved_files.push(saved);
    }

    /// The journal from entry `start` on, as an action records it: without the params that only
    /// pin a replay to the original run ([`REPLAY_ONLY`]) or skip file output already written before a save.
    /// Omit preview entries a replay takes back from the document ([`cmd::fileio::DISCARDED_PREVIEW`]).
    /// A step on the Type tool's selection leaves its text out ([`cmd::type_selection`]).
    /// A step that names only art that earlier steps made while the journal was held
    /// ([`crate::Journal::hold`]) says which steps made it, next to the ids ([`crate::action_art`]).
    pub fn journal_for_action(&self, start: usize) -> Vec<(String, Value)> {
        let first = start.max(self.journal.first_kept());
        let mut steps: Vec<_> = self
            .journal
            .since(start)
            .iter()
            .enumerate()
            .filter(|(_, (id, p))| Self::action_records(id, p))
            .map(|(i, (id, p))| {
                let mut p = p.clone();
                strip_replay_only(id, &mut p);
                (first + i, (id.clone(), p))
            })
            .collect();
        crate::action_art::link(&self.journal, &mut steps);
        // After the references: text that an earlier step made stays named.
        for (_, (id, p)) in &mut steps {
            cmd::type_selection::leave_out_step_targets(id, p);
        }
        steps.into_iter().map(|(_, step)| step).collect()
    }

    /// Whether an action records the journal entry `(id, params)`. The commands a canceled or replaced
    /// preview dropped (a `command.batch` with `discard: true`) are left out, as the preview is. So are
    /// the preview entries a replay takes back from the document ([`cmd::fileio::DISCARDED_PREVIEW`]):
    /// an action plays a batch's steps as steps of its own, so a preview a replay takes back again would stay.
    pub fn action_records(id: &str, params: &Value) -> bool {
        !(id == "command.batch" && (params["discard"] == true || params.get(cmd::fileio::DISCARDED_PREVIEW) == Some(&Value::Bool(true))))
    }

    /// Journals command `id` with `params` for a file the frontend wrote itself rather than through
    /// [`Session::execute`] (a save or an export through a save panel, an options dialog or a
    /// background write), so an action that records around it writes the file again when it plays.
    /// The entry goes in the open undo groups as [`Session::execute`] puts it there, and the undo
    /// history is left as it is. Only a command that [`Session::execute`] journals is journaled, and
    /// not while a command runs → whether it was journaled.
    pub fn journal_written(&mut self, id: &str, params: &Value) -> bool {
        if self.depth != 0 || !find_command(id).is_some_and(|c| c.journal) {
            return false;
        }
        let (doc, from, grouped) = (self.active().map(|d| d.uid), self.journal.len(), self.undo_group_docs());
        self.journal.push((id.to_string(), params.clone()));
        self.journal_in_undo_groups(doc, &grouped, from);
        // The final accepted command (with its file) is what Action Studio records.
        let live = self.record_action_studio(id, params);
        self.keep_take_back(live);
        true
    }

    /// Takes back the last journal entry when it is number `at` or later and command `id` journaled
    /// it: a frontend that ran `id` for its bytes, before it knows the file they go to, journals it
    /// with that file once written ([`Session::journal_written`]). Entries the command journaled
    /// before its own (a pending tool edit it committed first) stay. The open undo groups forget the
    /// entry too → the params it was journaled with, None when it was not taken back.
    pub fn take_back_journaled(&mut self, at: usize, id: &str) -> Option<Value> {
        let last = self.journal.len().checked_sub(1).filter(|&last| last >= at)?;
        self.journal.get(last).filter(|(entry, _)| entry == id)?;
        let ((_, params), live) = self.journal.pop_provisional()?;
        // Undo only the Action Studio entry bound to this exact journal slot and document
        // version; never search other documents or touch a reverted document.
        if let Some(take_back) = live
            && let Some(st) = self.docs.iter_mut().find(|st| st.uid == take_back.doc_uid && st.reverts == take_back.reverts)
        {
            take_back.undo(st);
        }
        for st in &mut self.docs {
            if let Some(g) = &mut st.undo_group {
                g.journal.retain(|&(n, _)| n < last);
                g.steps.retain(|&(n, _)| n < last);
                g.history_moves.retain(|m| m.entry < last);
            }
        }
        Some(params)
    }

    /// Commands whose repeated updates inside one undo scope (such as dragging a numeric field in
    /// Properties) coalesce into a single Action Studio entry holding the final value.
    fn is_coalescible_in_scope(id: &str) -> bool {
        matches!(
            id,
            "object.setProps"
                | "stroke.set"
                | "stroke.setAdvanced"
                | "paint.setFill"
                | "paint.setStroke"
                | "object.setLiveShape"
                | "effect.setParams"
                | "text.setStyle"
                | "text.setPara"
                | "text.setFrame"
        )
    }

    /// Whether two JSON values are objects with the exact same set of keys, and so are the objects
    /// they hold under the same key (an effect's `params`): the later one then sets everything the
    /// earlier one set.
    fn same_object_keys(a: &Value, b: &Value) -> bool {
        let (Some(a), Some(b)) = (a.as_object(), b.as_object()) else { return false };
        let same = |(k, v): (&String, &Value)| b.get(k).is_some_and(|w| !(v.is_object() || w.is_object()) || Self::same_object_keys(v, w));
        a.len() == b.len() && a.iter().all(same)
    }

    /// `params` with the noted values added (see [`Session::note_journal`]).
    pub(super) fn noted(&mut self, params: &Value) -> Value {
        let mut note = std::mem::take(&mut self.journal_note);
        match params {
            // The params' own values win, except a null: it reads as a key left out, so the
            // noted value is the one the command resolved. A noted `defaultsOnly` wins too: the
            // Live Paint Bucket kept the command to the defaults although the params gave `false`.
            // So do a noted `editing` (the text frame Select All selected) and `commands`
            // (the steps a batch preview or shape trail ran, with their resolved params), and `with`
            // or `follow` (the paths a drag took along, without those locked or hidden during it),
            // `kerning` and `kerningBefore` (the one that the caret's place takes), and `story`
            // (the Type tool selected the whole story).
            // A noted `keep` replaces the given one whole: a patch beneath a drag adds to it what
            // the drag changed.
            // An object noted for an object the params give (`effect.apply`'s `params`) is merged
            // by the same rule, so the keys the command filled in stay.
            Value::Object(m) if !note.is_empty() => {
                for (k, v) in m {
                    if k == "keep" && note.contains_key(k) {
                        continue;
                    }
                    if let (Some(Value::Object(resolved)), Value::Object(given)) = (note.get_mut(k), v) {
                        for (gk, gv) in given {
                            if !gv.is_null() || !resolved.contains_key(gk) {
                                resolved.insert(gk.clone(), gv.clone());
                            }
                        }
                        continue;
                    }
                    if (!v.is_null() && !NOTE_WINS.contains(&k.as_str())) || !note.contains_key(k) {
                        note.insert(k.clone(), v.clone());
                    }
                }
                Value::Object(note)
            }
            Value::Null if !note.is_empty() => Value::Object(note),
            _ => params.clone(),
        }
    }

    pub(crate) fn run_nested(&mut self, f: impl FnOnce(&mut Self) -> Result<Value>) -> Result<Value> {
        self.depth += 1;
        let r = f(self);
        self.depth -= 1;
        r
    }

    /// A top-level command turns a panic into [`EngineError::Internal`]. It restores the art,
    /// selection and interaction of each document that is still open. The guard restores undo
    /// history outside script runs. During a script run, the run's own rollback restores it.
    /// The guard also restores the active document, drawing mode and Draw Inside target if that
    /// document is still open. If it stayed closed, the surviving active document can resume
    /// Draw Inside. A `command.batch` rolls back before its panic gets here, so the documents its
    /// steps closed are open again and the ones they opened are closed.
    pub(crate) fn run_guarded(&mut self, id: &str, f: impl FnOnce(&mut Self) -> Result<Value>) -> Result<Value> {
        // In a script's run a panic ends the run, and the run's rollback puts the histories back.
        let in_run = self.script_in_run;
        let snapshot: Vec<_> = self
            .docs
            .iter()
            .map(|d| {
                let history = (!in_run).then(|| d.history.clone());
                let preview = (d.interaction.clone(), d.rollbacks);
                (d.uid, d.doc.clone(), d.selection.clone(), preview, history, d.svg_source_targets.clone(), d.draw_inside_left)
            })
            .collect();
        let active = self.active().map(|d| d.uid);
        let drawing = (self.draw_mode, self.draw_inside, self.draw_mode_picks);
        let swatch_renames = self.swatch_renames.clone();
        let repeater_last = self.repeater_last.clone();
        // An interaction set aside for the command is in no snapshot.
        let held = self.held_interaction.as_ref().map(|held| held.interaction.kept_rollbacks.clone());
        let r = match guard::catch_panic(|| self.run_nested(f)) {
            Ok(r) => r,
            Err(msg) => {
                // The command may have kept that interaction, and the rollback takes back what it made.
                if let Some(kept) = held {
                    kept.store(crate::Interaction::NOT_KEPT, std::sync::atomic::Ordering::Relaxed);
                }
                self.swatch_renames = swatch_renames;
                self.repeater_last = repeater_last;
                self.depth = 0;
                self.journal_note.clear();
                self.batch_step_prefix = None;
                self.restoring_selection = false;
                for st in &mut self.docs {
                    if !snapshot.iter().any(|saved| saved.0 == st.uid) {
                        st.draw_inside_left = None;
                    }
                }
                for (uid, doc, selection, (interaction, rollbacks), history, svg_source_targets, draw_inside_left) in snapshot {
                    // A document the command closed stays closed.
                    let Some(st) = self.docs.iter_mut().find(|d| d.uid == uid) else { continue };
                    if !std::sync::Arc::ptr_eq(&st.doc, &doc) {
                        st.rollbacks += 1;
                    }
                    st.doc = doc;
                    st.svg_source_targets = svg_source_targets;
                    st.selection = selection;
                    // A batch can lock or hide guides and slices before a later step panics.
                    crate::deselect_hidden(&self.menu, &st.doc, &mut st.selection);
                    st.interaction = interaction;
                    st.note_preview_put_back(rollbacks);
                    st.draw_inside_left = draw_inside_left;
                    st.effect_step = None;
                    if let Some(history) = history {
                        st.history = history;
                    }
                    cmd::globaledit::follow_history(st);
                    st.drop_stale_variables_highlight();
                    st.revision += 1;
                }
                if let Some(i) = active.and_then(|uid| self.docs.iter().position(|d| d.uid == uid)) {
                    self.active = Some(i);
                }
                (self.draw_mode, self.draw_inside, self.draw_mode_picks) = drawing;
                if self.active().map(|d| d.uid) != active {
                    // Drop the closed document's target, then check the fallback tab's parked target.
                    if self.draw_mode == crate::DrawMode::Inside {
                        self.draw_mode = crate::DrawMode::Normal;
                        self.draw_inside = None;
                    }
                    self.resume_draw_inside();
                }
                Err(EngineError::Internal { cmd: id.to_string(), msg })
            }
        };
        // Undo, Redo and a failed batch bring back documents with their selections: each document
        // gets its selection's new art on a locked artboard.
        for st in &mut self.docs {
            st.sync_new_art();
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Session, with_settled_warnings};

    #[test]
    fn settled_preview_collects_warning_details_and_legacy_warning() {
        let mut session = Session::new();
        let (_, settled) = session.collect_settled_warnings(|s| {
            s.note_settled_preview_warnings(&json!({"warning": "two warnings", "warningDetails": ["first", "second"]}));
            s.note_settled_preview_warnings(&json!({"warning": "legacy; with punctuation"}));
        });
        assert_eq!(
            with_settled_warnings(json!(null), &settled),
            json!({
                "warning": "first; second; legacy; with punctuation",
                "warningDetails": ["first", "second", "legacy; with punctuation"],
                "previewWarning": "first; second; legacy; with punctuation"
            })
        );
    }

    /// The command's own warning stays the one the status bar shows, and the settled preview's is
    /// kept beside it; a null result holds the preview's; other results are left as they are.
    #[test]
    fn settled_warnings_join_the_result() {
        let settled = ["a".to_string(), "b".to_string()];
        assert_eq!(
            with_settled_warnings(json!({"ran": 1, "warning": "own"}), &settled),
            json!({"ran": 1, "warning": "own", "previewWarning": "a; b"})
        );
        assert_eq!(
            with_settled_warnings(json!({"warning": null}), &settled),
            json!({"warning": "a; b", "warningDetails": ["a", "b"], "previewWarning": "a; b"})
        );
        assert_eq!(with_settled_warnings(json!(null), &settled[..1]), json!({"warning": "a", "warningDetails": ["a"], "previewWarning": "a"}));
        assert_eq!(with_settled_warnings(json!([1]), &settled), json!([1]));
        assert_eq!(with_settled_warnings(json!({"ran": 1}), &[]), json!({"ran": 1}));
    }
}
