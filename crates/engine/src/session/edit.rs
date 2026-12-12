use super::{
    Arc, Document, EngineError, Interaction, LastTransform, NamedStep, NodeKind, Result, Selection, Session, TOO_DEEP, Value, cmd, deselect_hidden,
    doc_sane, objects_in_range,
};
use crate::doc_state::{kept_from, objects_only};

struct DroppedInside {
    paints: Option<(vectorcraft_tools::PaintDefaults, vectorcraft_tools::PaintDefaults)>,
    journal: usize,
}

/// Release the point used by a kept interaction as view state if it is still held. Undoing the
/// step holds it again.
pub(crate) fn release_placed_plane(st: &mut crate::DocState, plane_placed: Option<[f64; 3]>) {
    if plane_placed.is_some()
        && vectorcraft_tools::distort::perspective::PerspectiveGrid::positioning(&st.doc)
        && vectorcraft_tools::distort::perspective::PerspectiveGrid::current(&st.doc).inferred == plane_placed
    {
        vectorcraft_tools::distort::perspective::PerspectiveGrid::end_positioning(Arc::make_mut(&mut st.doc));
        st.revision += 1;
    }
}

#[cfg(test)]
thread_local! {
    /// How many times [`Session::preview`] ran on this thread.
    static PREVIEWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many times [`Session::preview`] has run on this thread.
#[cfg(test)]
pub(crate) fn previews_run() -> usize {
    PREVIEWS.get()
}

impl Session {
    /// Takes committed swatch renames as (document uid, old name, new name) in execution order and leaves the record empty.
    /// The uid identifies the originating document through [`crate::DocState::uid`].
    pub fn take_swatch_renames(&mut self) -> Vec<(u64, String, String)> {
        std::mem::take(&mut self.swatch_renames)
    }

    /// Run `f` on a mutable copy of the active document. Outside an interaction this records one
    /// undo step labelled `label`; inside one it just mutates (the interaction commits later).
    pub fn edit<T>(&mut self, label: &str, f: impl FnOnce(&mut Document, &mut Selection) -> Result<T>) -> Result<T> {
        self.revealing(|s| s.edit_unwatched(label, f))
    }

    fn edit_unwatched<T>(&mut self, label: &str, f: impl FnOnce(&mut Document, &mut Selection) -> Result<T>) -> Result<T> {
        if self.script_running() {
            return Err(EngineError::Busy);
        }
        if self.plugin_calls_open() {
            return Err(EngineError::PluginBusy);
        }
        // An edit made while typing (the Transform panel) is a step of its own: inside the typing
        // session, the next keystroke's preview would start again from before it (#1881).
        if !self.previewing && cmd::typing_in_progress(self) {
            cmd::settle_interaction(self)?;
        }
        let menu = self.menu.clone();
        let gradient_marks = self.gradient_marks();
        let st = self.doc_mut()?;
        let before = st.doc.clone();
        let before_sel = st.selection.clone();
        let doc = Arc::make_mut(&mut st.doc);
        // The Global Edit members the edit reached besides the selection.
        let mut spread = vec![];
        let mut dim_changed = false;
        // Objects attached to a path follow it, and dimensions follow the art they measure.
        let result = match f(doc, &mut st.selection).and_then(|v| {
            // Global Edit: the other members take what the edit changed about the one it edited.
            if let Some(ge) = &st.global_edit {
                spread = cmd::globaledit::propagate(&before, doc, ge, [&before_sel.objects, &st.selection.objects]);
            }
            // Pixel-aligned objects the edit changed go back on the pixel grid.
            cmd::refresh_pixel_aligned(&before, doc);
            // Color masks of images whose own pixels the edit replaced are made for the new ones.
            cmd::refresh_color_masks(Some(&*before), doc);
            let placed = cmd::objects_on_path::refresh(&before, doc);
            // Pixel-aligned members that placing moved go back on the pixel grid.
            cmd::keep_aligned_in(doc, &placed);
            dim_changed = cmd::dimension::refresh(&before, doc)?;
            Ok(v)
        }) {
            Ok(v) => match cmd::shaper::refresh(&before, Arc::make_mut(&mut st.doc)) {
                Err(e) => Err(e),
                Ok(shaper_changed) => {
                    // Attached Shaper groups whose art was rebuilt go back on their path.
                    if shaper_changed || dim_changed {
                        let doc = Arc::make_mut(&mut st.doc);
                        let placed = cmd::objects_on_path::refresh(&before, doc);
                        cmd::keep_aligned_in(doc, &placed);
                    }
                    // Symbol editing: the symbol follows its art on the editing layer, before
                    // inline graphics follow their symbols.
                    let mut symbol_synced =
                        if st.doc.symbol_edit.is_some() { cmd::symboledit::sync(&before, Arc::make_mut(&mut st.doc)) } else { Ok(()) };
                    // Inline graphics in text follow their symbols.
                    let measured = cmd::inline::refresh(st.inline_resolved.as_ref(), &before, Arc::make_mut(&mut st.doc));
                    let mut resolved = measured.map(|m| (st.doc.clone(), m));
                    // The document the passes below start from, for the symbol to follow what they
                    // change on its editing layer.
                    let synced = st.doc.symbol_edit.is_some().then(|| st.doc.clone());
                    // Text Wrap: area type follows its wrap objects; then threads re-flow.
                    cmd::textwrap::refresh(&before, Arc::make_mut(&mut st.doc));
                    // Type in no thread numbers its list paragraphs from 1 (before the mask copies
                    // its editing layer's art).
                    cmd::threads::restart_unthreaded_counts(&mut st.doc);
                    // Opacity-mask editing: the mask follows its art on the editing layer.
                    if st.doc.mask_edit.is_some() {
                        cmd::maskedit::sync(Arc::make_mut(&mut st.doc));
                    }
                    // Threaded text re-flows when any of its frames changed.
                    if !st.doc.text_threads.is_empty() {
                        cmd::threads::reflow(&before, Arc::make_mut(&mut st.doc));
                    }
                    // Symbol editing: the symbol also takes the text wrap, list numbering and
                    // re-flow those passes gave its editing layer; when that changes the symbol, its
                    // inline graphics follow it and the threads they are in re-flow.
                    let editing = st.doc.symbol_edit.as_ref().map(|e| e.layer);
                    if let Some(synced) = &synced
                        && symbol_synced.is_ok()
                        && editing.is_some()
                        && before.symbol_edit.as_ref().map(|e| e.layer) == editing
                    {
                        let art =
                            |d: &Document| d.symbol_edit.as_ref().and_then(|e| d.symbols.iter().find(|x| x.name == e.symbol)).map(|x| x.art.clone());
                        let old = art(&st.doc);
                        symbol_synced = cmd::symboledit::sync(synced, Arc::make_mut(&mut st.doc));
                        let new = art(&st.doc);
                        if symbol_synced.is_ok() && !matches!((&old, &new), (Some(a), Some(b)) if Arc::ptr_eq(a, b)) {
                            let resynced = st.doc.clone();
                            let last = resolved.as_ref().or(st.inline_resolved.as_ref());
                            if let Some(m) = cmd::inline::refresh(last, synced, Arc::make_mut(&mut st.doc)) {
                                resolved = Some((st.doc.clone(), m));
                            }
                            if !st.doc.text_threads.is_empty() {
                                cmd::threads::reflow(&resynced, Arc::make_mut(&mut st.doc));
                            }
                        }
                    }
                    // Asset Export: assets let go of deleted art.
                    if !st.doc.assets.is_empty() {
                        Arc::make_mut(&mut st.doc).prune_assets();
                    }
                    // Variables: bindings let go of deleted art.
                    if !st.doc.variables.bindings.is_empty() {
                        Arc::make_mut(&mut st.doc).prune_variable_bindings();
                    }
                    st.inline_resolved = resolved;
                    if let Err(e) = symbol_synced {
                        Err(e)
                    } else if st.doc.too_deep(Some(&before)) {
                        // Deeper trees overflow the stack of what walks them.
                        Err(EngineError::Other(TOO_DEEP.into()))
                    } else if doc_sane(&st.doc, &st.selection) && objects_in_range(&st.doc, &spread) {
                        Ok(v)
                    } else {
                        Err(EngineError::Other("result would exceed the canvas (coordinates out of range)".into()))
                    }
                }
            },
            Err(e) => Err(e),
        };
        let r = match result {
            Ok(v) => {
                st.selection.prune(&st.doc);
                // An edit that selects what it unlocks, shows or pastes leaves locked guides out,
                // and one that selects the slices it makes leaves them out while they are locked
                // or hidden.
                deselect_hidden(&menu, &st.doc, &mut st.selection);
                // The art on a locked artboard can't stay selected, however it got there, except
                // the new art this edit made and new art still selected.
                st.protect_locked_artboards(&before_sel.objects, &before_sel.new_art, Some(&*before));
                // Symbol or opacity mask editing ended because the edit deleted its layer:
                // isolation on the layer or inside it leaves too, out of symbol editing to what it
                // was before.
                let mode_layer = before.symbol_edit.as_ref().map(|e| e.layer).or(before.mask_edit.map(|m| m.layer));
                if let Some(layer) = mode_layer
                    && st.doc.node(layer).is_none()
                    && st.isolation.is_some_and(|i| i == layer || st.doc.node(i).is_none())
                {
                    if let Some(se) = &before.symbol_edit {
                        cmd::symboledit::go_back(st, se);
                    } else {
                        st.isolation = None;
                        st.active_layer = st.doc.default_layer();
                    }
                }
                st.leave_isolation_if_gone();
                st.revision += 1;
                if st.interaction.is_none() {
                    let selection = match st.history.undo.last() {
                        Some(l) if *l.selection == before_sel => l.selection.clone(),
                        _ => Arc::new(before_sel),
                    };
                    st.push_undo(label.to_string(), before, selection, Some(gradient_marks));
                }
                Ok(v)
            }
            Err(e) => {
                st.doc = before;
                st.selection = before_sel;
                cmd::globaledit::follow_history(st);
                Err(e)
            }
        };
        // An edit a frontend makes itself, outside a command, keeps to the shared budget too.
        if r.is_ok() && self.depth == 0 && !self.in_tool_actions {
            self.trim_histories();
        }
        r
    }

    /// [`Session::edit`] with the step named `template`, its `{name}` placeholder filled with `name`
    /// (a style's name). The undo step it records keeps the template and the name
    /// ([`HistoryEntry::named`]), and a frontend shows the template's translation with the name in
    /// it. An edit that records no step of its own (inside an interaction, or a later edit of an
    /// undo group) keeps neither, and neither does a step an undo group names.
    pub fn edit_named<T>(
        &mut self,
        template: &'static str,
        name: &str,
        built_in: bool,
        f: impl FnOnce(&mut Document, &mut Selection) -> Result<T>,
    ) -> Result<T> {
        let named = NamedStep { template, name: name.to_string(), built_in };
        let step = named.label();
        // The step this edit records keeps the document as it is now.
        let now = Arc::as_ptr(&self.doc()?.doc);
        let v = self.edit(&step, f)?;
        if let Ok(st) = self.doc_mut()
            && let Some(e) = st.history.undo.last_mut()
            && Arc::as_ptr(&e.doc) == now
            && e.label == step
        {
            e.named = Some(named);
        }
        Ok(v)
    }

    /// Run `f`, an edit that applies or edits built-in effect `effect`. The undo step it records,
    /// when named after the effect, keeps the effect's id ([`crate::HistoryEntry::effect`]), so a
    /// frontend names it as the Effect menu names the effect. Run as an interaction's preview
    /// itself, not as one command of a batch the preview runs, the step the interaction records
    /// keeps it instead, while that preview is the last one. A later edit of an undo group keeps
    /// none.
    pub(crate) fn edit_effect<T>(&mut self, effect: &str, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let id = vectorcraft_render::effects::built_in_effect(effect).map(|(id, _)| id);
        let previewed = self.previewing && self.depth == 1;
        let outer = std::mem::replace(&mut self.doc_mut()?.effect_step, id);
        let v = f(self);
        if let Ok(st) = self.doc_mut() {
            st.effect_step = outer;
            if v.is_ok()
                && previewed
                && let Some(it) = &mut st.interaction
            {
                it.effect = id;
            }
        }
        v
    }

    /// Change only the selection (not an undo step).
    pub fn select(&mut self, f: impl FnOnce(&Document, &mut Selection)) -> Result<()> {
        self.revealing(|s| s.select_unwatched(f))
    }

    fn select_unwatched(&mut self, f: impl FnOnce(&Document, &mut Selection)) -> Result<()> {
        self.active_appearance_item = None;
        let uid = self.doc()?.uid;
        self.select_document_unwatched(uid, f)
    }

    /// Change the selection in an open document without switching the active document.
    pub fn select_in_document(&mut self, uid: u64, f: impl FnOnce(&Document, &mut Selection)) -> Result<()> {
        if self.active().is_some_and(|st| st.uid == uid) {
            return self.select(f);
        }
        self.select_document_unwatched(uid, f)
    }

    /// Give document `uid` back a selection it had, new art included, through the selection
    /// filters as they are now: guides locked since, hidden or locked slices and art on a locked
    /// artboard that is not new art are left out. In the active document, outside a command and an
    /// interaction, the journal records the selection that comes back, with the current layer kept,
    /// in the open undo groups too, and the paints for new art load from it as `select.set` loads
    /// them (with New Art Has Basic Appearance on, a symbol part or an Objects on Path member does
    /// not load its paints, as `symbol.instance.selectPart` and
    /// `object.objectsOnPath.selectMember` do not), so a recorded action replays as it ran.
    pub fn restore_selection(&mut self, uid: u64, selection: Selection) -> Result<()> {
        let active = self.active().is_some_and(|st| st.uid == uid && st.interaction.is_none()) && self.depth == 0;
        let st = self.document_mut(uid).ok_or(EngineError::NoDocument)?;
        let (made, layer) = (st.selection.clone(), st.active_layer);
        st.selection_record = None;
        st.selection = selection;
        self.select_in_document(uid, |_, _| {})?;
        if !active {
            return Ok(());
        }
        let Some(st) = self.document_mut(uid) else { return Ok(()) };
        if st.selection == made {
            return Ok(());
        }
        let steps = selection_steps(&st.selection, &made, &st.doc, layer, &st.highlighted_rows());
        // Only the selection commands load paints on replay: a symbol part comes back through
        // `symbol.instance.selectPart` and an Objects on Path member through
        // `object.objectsOnPath.selectMember`, which load none.
        let loads = steps.iter().any(|(id, _)| id.starts_with("select.") || id == "layer.target");
        let (from, grouped) = (self.journal.len(), self.undo_group_docs());
        for step in steps {
            self.journal.push(step);
        }
        self.journal_in_undo_groups(Some(uid), &grouped, from);
        // As `Session::execute` does after a selection command, which starts without the marker
        // of a defaults-only paint that ran before it.
        self.defaults_only_ran = None;
        self.inherit_new_art();
        if loads {
            self.load_selection_paints();
        }
        Ok(())
    }

    /// Apply the selection filters and update the editing state of document `uid`.
    fn select_document_unwatched(&mut self, uid: u64, f: impl FnOnce(&Document, &mut Selection)) -> Result<()> {
        let menu = self.menu.clone();
        let st = self.document_mut(uid).ok_or(EngineError::NoDocument)?;
        let before = st.selection.objects.clone();
        let new_art = st.selection.new_art.clone();
        let record = if st.selection_record().is_some() { st.selection_record.take() } else { None };
        f(&st.doc, &mut st.selection);
        // Objects this checked in the same document, kept in their order, with Lock Guides as it
        // was then and no art on a locked artboard to protect, need no check again: only the
        // objects after them are checked, by the rules `prune` and `deselect_hidden` apply to an
        // object.
        let settled = record.as_ref().is_some_and(|r| r.settled == Some(menu.guides_locked))
            && objects_only(&st.selection)
            && st.selection.new_art.is_empty()
            && st.doc.new_art.get().is_empty()
            && !st.doc.artboards.iter().any(|a| a.locked);
        if settled {
            let doc = &st.doc;
            let (kept, _) = kept_from(&before, &st.selection.objects);
            let tail = st.selection.objects.split_off(kept);
            st.selection.objects.extend(tail.into_iter().filter(|id| {
                doc.node(*id).is_some_and(|n| !n.is_ruler_guide() && !(menu.guides_locked && matches!(n.kind, NodeKind::Path { guide: true, .. })))
            }));
        } else {
            st.selection.prune(&st.doc);
            // Lock Guides locks the paths made into guides too (#1534), and Lock Slices and Hide
            // Slices keep the slices out, whatever selects them.
            deselect_hidden(&menu, &st.doc, &mut st.selection);
            // The art on a locked artboard can't be selected, whatever selects it, except new art
            // that was selected and still is.
            st.protect_locked_artboards(&before, &new_art, None);
        }
        st.record_selection(record, menu.guides_locked);
        // Selecting art makes its layer (or sublayer) the current one, as in the Layers panel of
        // the reference app: new art then goes beside it.
        if st.selection.objects != before
            && let Some(layer) = st.selection.objects.last().and_then(|id| st.doc.layer_containing(*id)).filter(|l| st.doc.is_editable(*l))
            && st.active_layer != Some(layer)
        {
            st.active_layer = Some(layer);
            st.layer_rows.clear();
        }
        st.revision += 1;
        st.selections = st.selections.wrapping_add(1);
        // Puppet Warp pins belong to the art they were placed on: another selection starts afresh.
        if st.doc.puppet.as_ref().is_some_and(|p| p.ids != st.selection.objects) {
            cmd::distortcmds::drop_puppet_pins(st);
        }
        Ok(())
    }

    // ---------- interactions (live drags) ----------

    pub(crate) fn clear_deferred_overlay_cache(&mut self) {
        self.deferred_overlay_cache = None;
    }

    /// The interaction's latest preview command when the document is still its snapshot (deferred
    /// Real-time Drawing), regardless of the preference at commit or overlay time.
    pub(crate) fn unapplied_interaction_preview(&self) -> Option<(String, Value)> {
        self.active().and_then(|d| d.interaction.as_ref().filter(|it| std::sync::Arc::ptr_eq(&it.doc, &d.doc)).and_then(|it| it.preview.clone()))
    }

    /// Keep `warning`, from a preview that settling an interaction applied, for whatever collects
    /// such warnings now ([`Session::collect_settled_warnings`]). Nothing keeps it when nothing
    /// collects, so it is never reported with a later, unrelated command.
    pub(crate) fn note_settled_warning(&mut self, warning: &str) {
        if let Some(kept) = &mut self.settled_warnings
            && !kept.iter().any(|w| w == warning)
        {
            kept.push(warning.to_string());
        }
    }

    /// Run `f`, and → its result with the warnings of the previews that settling an interaction
    /// applied while it ran ([`Session::note_settled_warning`]). Warnings an outer `f` collects are
    /// kept for it.
    pub(crate) fn collect_settled_warnings<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> (R, Vec<String>) {
        let outer = self.settled_warnings.replace(Vec::new());
        let r = f(self);
        let settled = std::mem::replace(&mut self.settled_warnings, outer).unwrap_or_default();
        (r, settled)
    }

    /// Run `f`, the top-level command `id` with `params` from outside the tool (a panel, a menu
    /// item, an automation client), with the active document's tool drag set aside: the command
    /// runs on the document the drag started from and records its own undo step and journal entry.
    /// The drag then starts from what the command left, and its preview is applied again, so the
    /// next preview, the commit and a cancel keep the command's edit, and Undo takes back the drag's
    /// step before the command's. While the command runs, [`Session::in_interaction`] is false, so
    /// it updates Recent Colors and converts or remaps the new-art paints at once, as it does with
    /// no drag in progress.
    ///
    /// A dialog's live preview ([`crate::Interaction::dialog`]) is set aside the same way, except
    /// for a command that acts on the drawing on show ([`reads_preview`]). Outside commands use
    /// the shown selection with objects absent from the base document removed, and without a path
    /// whose selected anchors the preview renumbered. A selection of only preview objects becomes
    /// empty. The journal records that selection before the command, and records the dialog's
    /// own selection again when the command is refused. The interaction stays as it is, and the command runs
    /// inside it, for an interaction a panel or
    /// another dialog began (it builds its preview from commands), for typing in progress
    /// ([`Session::edit`] keeps it as a step of its own), for the Quick Pen (an edit made outside
    /// it ends the path it draws), and for a copy made with `object.transform` during a drag that
    /// copies (it copies the document as the drag's move left it). A command that runs inside is
    /// journaled when a commit keeps what it did ([`crate::Interaction::inside_steps`]). A command that settles,
    /// commits or cancels the interaction, or that hands the active tool actions to apply, gets it
    /// back first ([`Session::put_back_interaction`]), as it found it.
    pub(crate) fn outside_interaction(&mut self, id: &str, params: &Value, f: impl FnOnce(&mut Self) -> Result<Value>) -> Result<Value> {
        let dialog = self.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.dialog);
        if cmd::typing_in_progress(self) || (!dialog && self.tool_id() == vectorcraft_tools::quickpen::ID) {
            return f(self);
        }
        let Some(st) = self.active_mut() else { return f(self) };
        let Some(it) = st.interaction.as_ref().filter(|it| it.tool || (it.dialog && !reads_preview(id))) else { return f(self) };
        // A drag that copies: its latest preview, applied or held back by Real-time Drawing off, copies.
        let copying = it.preview.as_ref().is_some_and(|(c, p)| c == "object.transform" && p.get("copy").and_then(Value::as_bool) == Some(true));
        if copying && id == "object.transform" && params.get("copy").and_then(Value::as_bool) == Some(true) {
            return f(self);
        }
        let Some(interaction) = st.interaction.take() else { return f(self) };
        // The document and selection on show, when a preview changed them.
        let previewed = !Arc::ptr_eq(&st.doc, &interaction.doc) || st.selection != *interaction.selection;
        let shown = previewed.then(|| (st.doc.clone(), st.selection.clone()));
        if previewed {
            if st.doc.peek_next_id() > interaction.doc.peek_next_id() {
                st.rollbacks += 1;
            }
            st.doc = interaction.doc.clone();
            if let Some((shown_doc, _)) = shown.as_ref().filter(|_| interaction.dialog) {
                shown_base_selection(&mut st.selection, shown_doc, &st.doc);
            } else {
                st.selection.clone_from(&interaction.selection);
            }
            st.revision += 1;
            cmd::globaledit::follow_history(st);
        }
        // The journal holds the dialog's base selection, so the command replays on the one it acts on.
        let reselect = (interaction.dialog && st.selection != *interaction.selection)
            .then(|| selection_steps(&st.selection, &interaction.selection, &st.doc, st.active_layer, &st.highlighted_rows()));
        let (uid, state) = (st.uid, crate::interaction::ViewState::of(st));
        let paint = self.paint.clone();
        let journal_start = self.journal.len();
        let journaled = reselect.is_some();
        if let Some(steps) = reselect {
            let (from, grouped) = (self.journal.len(), self.undo_group_docs());
            for step in steps {
                self.journal.push(step);
            }
            self.journal_in_undo_groups(Some(uid), &grouped, from);
        }
        self.held_interaction = Some(crate::HeldInteraction { uid, interaction, shown, state, paint, journaled, journal_start, refused: false });
        if previewed {
            self.sync_front_profiles();
        }
        let r = f(self);
        if let Some(held) = self.held_interaction.as_mut().filter(|_| r.is_err()) {
            held.refused = true;
        }
        self.put_back_interaction();
        r
    }

    /// Put back the interaction [`Session::outside_interaction`] set aside. When the command left
    /// the document and the selection as it found them, the preview on show before it is on show
    /// again. Otherwise its undo baseline takes the document and gradient marks the command left,
    /// and a tool drag starts from that document and from its own selection, without the objects the command removed, hid or locked. The preview that
    /// Real-time Drawing showed is applied to it again. The warning or the error of that preview goes to
    /// the command's result ([`Session::note_settled_warning`]); a preview that fails leaves the
    /// interaction with nothing to commit. An interaction whose document the command closed ends,
    /// and so does one with anchors or segments selected on a path the command changed in more
    /// than a move. A document the command left an interaction of its own on keeps that one.
    /// A dialog adopts the command's selection and paints and reruns its preview on its next pass.
    pub(crate) fn put_back_interaction(&mut self) {
        let Some(crate::HeldInteraction { uid, interaction: mut it, shown, state, paint, journaled, journal_start, refused }) =
            self.held_interaction.take()
        else {
            return;
        };
        // A selection command loaded the paints of the selection it made into the fill and stroke
        // proxies. The drag goes on with its own selection, so they show its paints again.
        if !it.dialog
            && self.paint != paint
            && let Some(st) = self.active_mut().filter(|d| d.uid == uid && d.interaction.is_none())
        {
            let own = drag_selection(&it.selection, &st.doc);
            if st.selection != own {
                let made = std::mem::replace(&mut st.selection, own);
                self.inherit_new_art();
                self.load_selection_paints();
                if let Some(st) = self.active_mut() {
                    st.selection = made;
                }
            }
        }
        // A change the command made to the new-art paints stays when the next preview or a cancel
        // puts back the paints the interaction began with (the Live Paint Bucket's colors); the
        // parts it left alone keep the interaction's. The pattern lists every field, so a field
        // added to `PaintDefaults` does not compile until it is handled here. The paints a preview
        // took its new-art paints over from take the change as well.
        let vectorcraft_tools::PaintDefaults { fill, stroke, stroke_width, appearance, opacity, blend, style, style_doc, inherited } = &self.paint;
        for start in std::iter::once(&mut it.paint).chain(it.inherited_preview_paint.as_mut()) {
            if *fill != paint.fill {
                start.fill.clone_from(fill);
            }
            if *stroke != paint.stroke {
                start.stroke.clone_from(stroke);
            }
            if *stroke_width != paint.stroke_width {
                start.stroke_width = *stroke_width;
            }
            if *appearance != paint.appearance {
                start.appearance.clone_from(appearance);
            }
            if *opacity != paint.opacity {
                start.opacity = *opacity;
            }
            if *blend != paint.blend {
                start.blend = *blend;
            }
            if *style != paint.style || *style_doc != paint.style_doc {
                start.style.clone_from(style);
                start.style_doc = *style_doc;
            }
            if *inherited != paint.inherited {
                start.inherited = *inherited;
            }
        }
        let active = self.active().is_some_and(|d| d.uid == uid);
        let gradient_marks = self.gradient_marks();
        let Some(st) = self.docs.iter_mut().find(|d| d.uid == uid) else { return };
        if st.interaction.is_some() {
            return;
        }
        // A change the command made to the current layer, the highlighted rows or variable, or
        // isolation stays when the interaction is canceled.
        state.rebase(crate::interaction::ViewState::of(st), &mut it);
        let previewed = shown.is_some();
        // A refused command leaves the selection it was given: a dialog's is the one on show without
        // preview objects. A command that ran (Deselect) and left that selection keeps it.
        let given = match shown.as_ref().filter(|_| it.dialog && refused) {
            Some((shown_doc, selection)) => {
                let mut given = selection.clone();
                shown_base_selection(&mut given, shown_doc, &it.doc);
                given
            }
            None => (*it.selection).clone(),
        };
        if Arc::ptr_eq(&st.doc, &it.doc) && st.selection == given {
            // The journal goes back to the dialog's base selection, as the preview on show again holds it.
            let back = (journaled && active).then(|| selection_steps(&it.selection, &given, &st.doc, st.active_layer, &st.highlighted_rows()));
            if let Some((doc, selection)) = shown {
                st.doc = doc;
                st.selection = selection;
                st.revision += 1;
                cmd::globaledit::follow_history(st);
            }
            st.interaction = Some(it);
            if let Some(steps) = back {
                let (from, grouped) = (self.journal.len(), self.undo_group_docs());
                for step in steps {
                    self.journal.push(step);
                }
                self.journal_in_undo_groups(Some(uid), &grouped, from);
            }
            if previewed {
                self.sync_front_profiles();
            }
            return;
        }
        // The drag's anchors and segments are numbered in the paths it began on. When the command
        // changed one of those paths in more than a move, the numbers can name other points, and
        // the drag ends without a step.
        let ends = renumbered(&it.selection, &it.doc, &st.doc);
        self.journal_rebased_inside(&mut it, journal_start);
        if ends {
            self.clear_deferred_overlay_cache();
            return;
        }
        let Some(st) = self.docs.iter_mut().find(|d| d.uid == uid) else { return };
        let began = std::mem::replace(&mut it.doc, st.doc.clone());
        it.gradient_marks = gradient_marks;
        st.revision += 1;
        it.revision = st.revision;
        // The commands that ran inside acted on the preview, which starts again from what the command left.
        it.inside_paint = None;
        it.preview_inside_paint = None;
        // The drag acts on the objects it began with: a selection the command made (a paste, a
        // duplicate, Select All) does not change what the drag moves. A dialog's preview acts on
        // the selection the command left, and its dialog previews again on its next pass, from the
        // values it shows then, so nothing is applied here.
        if it.dialog {
            if st.selection != *it.selection {
                it.selection = Arc::new(st.selection.clone());
            }
            it.preview = None;
            it.deferred_color_mode = None;
            it.preview_paint = None;
            it.color_mode_paints = None;
        } else {
            it.selection = Arc::new(drag_selection(&it.selection, &st.doc));
        }
        // The journal holds the selection the command left. The drag's own selection is journaled
        // after it, so the drag and the commands after it replay on the objects they act on.
        let reselect = (active && st.selection != *it.selection)
            .then(|| selection_steps(&it.selection, &st.selection, &st.doc, st.active_layer, &st.highlighted_rows()));
        // The objects the drag's preview names leave out those the command removed, hid or locked.
        // A preview left naming none has nothing to apply, and the drag records no step.
        if it.preview.as_mut().is_some_and(|(_, p)| !drag_targets(p, &began, &st.doc)) {
            it.preview = None;
            it.deferred_color_mode = None;
            it.preview_paint = None;
            it.color_mode_paints = None;
        }
        it.copies = None;
        it.move_box = std::sync::OnceLock::new();
        // With Real-time Drawing off the preview waits for the commit, as it did before the command.
        let again = it.preview.clone().filter(|_| previewed && active);
        // Without a preview to apply, the drag's own selection is on show, as a preview would leave
        // it before it acts.
        if again.is_none() && st.selection != *it.selection {
            st.selection.clone_from(&it.selection);
            st.revision += 1;
        }
        st.interaction = Some(it);
        if let Some(steps) = reselect {
            let (from, grouped) = (self.journal.len(), self.undo_group_docs());
            for step in steps {
                self.journal.push(step);
            }
            self.journal_in_undo_groups(Some(uid), &grouped, from);
        }
        self.clear_deferred_overlay_cache();
        if let Some((cmd, p)) = again {
            match self.preview(&cmd, &p) {
                Ok(v) => {
                    if let Some(w) = v.get("warning").and_then(Value::as_str) {
                        self.note_settled_warning(w);
                    }
                }
                Err(e) => self.note_settled_warning(&e.to_string()),
            }
        }
    }

    /// While a command from outside the tool runs: the interaction it set aside
    /// ([`Session::outside_interaction`]).
    pub(crate) fn holds_interaction(&self) -> bool {
        self.held_interaction.is_some()
    }

    /// [`Session::begin_interaction`] for a dialog or a panel that starts a preview → the warnings
    /// of the preview that keeping typing in progress applied, for its status bar.
    pub fn begin_interaction_warned(&mut self, label: &str) -> Result<Vec<String>> {
        let (r, settled) = self.collect_settled_warnings(|s| s.begin_interaction(label));
        r.map(|()| settled)
    }

    /// Keep typing in progress as one undo step, applying the preview Real-time Drawing off left
    /// unapplied, and end the Type tool's typing session → the applied preview's warnings. Nothing
    /// changes when no typing is in progress.
    pub fn keep_typing(&mut self) -> Result<Vec<String>> {
        let (r, settled) = self.collect_settled_warnings(|s| if cmd::typing_in_progress(s) { cmd::settle_interaction(s) } else { Ok(()) });
        r.map(|()| settled)
    }

    pub fn begin_interaction(&mut self, label: &str) -> Result<()> {
        if self.script_running() {
            return Err(EngineError::Busy);
        }
        if self.plugin_calls_open() {
            return Err(EngineError::PluginBusy);
        }
        // Typing in progress is kept first: a drag or a dialog's preview would otherwise start
        // from the snapshot taken before the typing, and drop it (#1881).
        if label != "Typing" && cmd::typing_in_progress(self) {
            cmd::settle_interaction(self)?;
        }
        // A command from outside the tool that begins an interaction during a drag joins the drag's.
        self.put_back_interaction();
        // An edit the tool computes on another thread (a Shape Builder merge) is applied first too,
        // so the snapshot the interaction previews from and goes back to holds it.
        if !self.in_interaction() {
            self.finish_tool_edit_later()?;
        }
        self.clear_deferred_overlay_cache();
        let paint = self.paint.clone();
        let serial = self.interactions_begun;
        let gradient_marks = self.gradient_marks();
        let st = self.doc_mut()?;
        if st.interaction.is_some() {
            return Ok(());
        }
        st.interaction = Some(Interaction {
            label: label.to_string(),
            serial,
            effect: None,
            doc: st.doc.clone(),
            selection: Arc::new(st.selection.clone()),
            active_appearance_item: None,
            revision: st.revision,
            preview: None,
            tool: false,
            dialog: false,
            tool_joined: false,
            paint,
            used_defaults_only: false,
            preserve_paint_on_cancel: false,
            inherited_preview_paint: None,
            inherited_preview_paint_used: false,
            last_preview_paint: None,
            preview_paint: None,
            color_mode_paints: None,
            tool_paints: false,
            deferred_color_mode: None,
            active_layer: st.active_layer,
            layer_rows: st.layer_rows.clone(),
            variables_highlight: st.variables_highlight.clone(),
            isolation: st.isolation,
            perspective_again: None,
            plane_placed: None,
            grid_view: Default::default(),
            copies: None,
            move_box: std::sync::OnceLock::new(),
            keep_on_switch: false,
            gradient_marks,
            shown_stop: None,
            inside_steps: None,
            inside_paint: None,
            preview_inside_paint: None,
        });
        self.interactions_begun += 1;
        Ok(())
    }

    /// Re-apply `cmd` on top of the interaction snapshot (replacing the previous preview).
    pub fn preview(&mut self, cmd: &str, params: &Value) -> Result<Value> {
        if cmd.starts_with("edit.undoGroup.") {
            return Err(cmd::bad(cmd, "`edit.undoGroup.*` commands are not accepted in a preview"));
        }
        if cmd == "prefs.import" {
            return Err(cmd::bad(cmd, "`prefs.import` is not accepted in a preview"));
        }
        #[cfg(test)]
        PREVIEWS.set(PREVIEWS.get() + 1);
        self.put_back_interaction();
        if self.script_running() {
            return Err(EngineError::Busy);
        }
        self.restore_preview_appearance_item();
        let before_item = self.active_appearance_item.clone();
        let inside_paints = self.journal_dropped_inside();
        // While the active tool paints with the chosen fill or stroke (the Live Paint Bucket, the
        // Shape Builder), paint previews of that kind change only the colors it paints with, so each
        // preview starts from the colors the interaction began with; so does a preview with
        // `defaultsOnly: true`, and one after it.
        let tool_paints = self.tool_paints(false) || self.tool_paints(true);
        let new_art_basic = self.prefs.new_art_basic;
        let (paint, restore_paint, inherited, last_preview_paint, discarded_uid, freed_ids, discarded) = {
            let menu = self.menu.clone();
            let st = self.doc_mut()?;
            let Some(it) = &mut st.interaction else { return Err(EngineError::Other("no interaction in progress".into())) };
            // Undoing the previous preview counts as a change, so views redraw even when the command
            // below returns without an edit.
            let selection_changed = st.selection != *it.selection;
            if !Arc::ptr_eq(&st.doc, &it.doc) || selection_changed {
                st.revision += 1;
            }
            let undone = std::mem::replace(&mut st.doc, it.doc.clone());
            let freed_ids = undone.peek_next_id() > it.doc.peek_next_id();
            let discarded = !Arc::ptr_eq(&undone, &it.doc);
            let isolation = it.isolation;
            // A batch, or a preview that changed the new-art paints (a pattern rename), started from
            // the paints the interaction began with.
            it.used_defaults_only |= cmd::asks_defaults_only(params);
            it.preserve_paint_on_cancel |= cmd == "addon.document.floodFillArtboards";
            it.tool_paints |= tool_paints;
            let restore_paint = it.tool_paints
                || cmd == "command.batch"
                || it.used_defaults_only
                || it.preview.as_ref().is_some_and(|(id, p)| id == "command.batch" || cmd::asks_defaults_only(p))
                || it.color_mode_paints.is_some()
                || (!new_art_basic && it.selection.is_empty() && it.preview.is_some() && cmd.starts_with("paint."));
            let paint = it.paint.clone();
            let last_preview_paint = it.last_preview_paint.take().filter(|_| it.preview.is_some());
            // A preview that took the new-art paints from the art it drew puts back the paints it
            // started from, which an earlier paint preview may have set.
            let inherited = it.inherited_preview_paint.take();
            it.preview_paint = None;
            it.color_mode_paints = None;
            it.deferred_color_mode = None;
            it.plane_placed = None;
            it.grid_view = Default::default();
            // The effect the preview below applies or edits marks the step, not an earlier one's.
            it.effect = None;
            if selection_changed {
                st.selection.clone_from(&it.selection);
            }
            st.active_layer = it.active_layer;
            st.layer_rows.clone_from(&it.layer_rows);
            st.variables_highlight.clone_from(&it.variables_highlight);
            // Guides locked and slices locked or hidden during the interaction stay deselected,
            // even when the preview fails.
            deselect_hidden(&menu, &st.doc, &mut st.selection);
            // The previous preview's end of isolation mode, when it removed the isolated object, is
            // undone with it.
            st.restore_isolation(isolation, &undone);
            cmd::globaledit::follow_history(st);
            (paint, restore_paint, inherited, last_preview_paint, st.uid, freed_ids, discarded)
        };
        // The paints before the previews that build on each other: a preview that starts from the
        // interaction's paints (or from the inherited ones) starts a new run of them. A field that
        // no longer holds what the last preview left was changed outside the previews.
        let base = if restore_paint || inherited.is_some() {
            None
        } else {
            last_preview_paint.map(|(mut base, left)| {
                take_changed_paints(&mut base, &left, &self.paint);
                base
            })
        };
        if restore_paint {
            self.paint = paint.clone();
        } else if let Some(before) = &inherited {
            self.paint.clone_from(before);
        }
        // The new-art paints the commands that ran inside changed stay, as the journal replays them.
        if let Some((before, after)) = inside_paints.as_ref().and_then(|dropped| dropped.paints.as_ref()) {
            take_changed_paints(&mut self.paint, before, after);
        }
        let base = base.unwrap_or_else(|| self.paint.clone());
        self.pending_paint = None;
        // The previous preview's Assign Profile is undone with it.
        self.sync_front_profiles();
        cmd::compositefonts::sync(self);
        let rw = cmd::distortcmds::perspective_rewrite(self, cmd, params).or_else(|| cmd::bounds_rewrite(self, cmd, params));
        let (cmd, params) = rw.as_ref().map_or((cmd, params), |(c, p)| (c.as_str(), p));
        // A selected object's converted appearance must not replace the current paints while
        // this tentative color-mode preview is still cancellable.
        let color_mode_paint = matches!(cmd, "file.documentColorMode" | "object.convertDocumentColorMode").then(|| self.paint.clone());
        let outer = std::mem::replace(&mut self.previewing, true);
        let r = self.execute(cmd, params);
        self.previewing = outer;
        // A step inside a batch that changed only the defaults counts as well.
        let ran_defaults_only = self.defaults_only_ran.is_some();
        if let Some(paint) = color_mode_paint {
            self.paint = paint;
        }
        let mut params = self.noted(params);
        // A batch's entry has its steps as the batch journals them, each naming the artboard it took.
        if let Some(commands) = self.batch_commands.take()
            && cmd == "command.batch"
            && let Some(o) = params.as_object_mut()
        {
            o.insert("commands".into(), Value::Array(commands));
        }
        let batch_paint = (r.is_ok() && cmd == "command.batch").then(|| self.paint.clone());
        // A failed preview leaves the document at the snapshot, so the new-art paints that earlier
        // previews changed (a `paint.*` preview with nothing selected) go back to the paints from
        // before them as well. A change made outside the previews stays.
        if r.is_err() {
            self.paint.clone_from(&base);
        }
        // A failed replacement keeps the paint baseline from before the discarded preview.
        self.finish_dropped_inside(inside_paints, r.is_ok() && !restore_paint && inherited.is_none(), true);
        let after_paint = r.is_ok().then(|| (base, self.paint.clone()));
        let after_item = self.active_appearance_item.clone();
        // A preview advances rollbacks when it discards an earlier preview that allocated node IDs, or
        // fails after discarding an earlier preview's document change, even when the command activates
        // another document.
        if let Some(st) = self.docs.iter_mut().find(|d| d.uid == discarded_uid)
            && (freed_ids || (r.is_err() && discarded))
        {
            st.rollbacks += 1;
        }
        let st = self.doc_mut()?;
        if let Some(it) = &mut st.interaction {
            it.active_appearance_item =
                (before_item != after_item).then_some(crate::interaction::PreviewAppearanceItem { before: before_item, after: after_item });
            it.used_defaults_only |= ran_defaults_only;
            // A failed preview leaves the document at the snapshot, so nothing is left to commit
            // (not even an earlier successful preview, which the reset above already undid).
            it.preview = r.is_ok().then(|| (cmd.to_string(), params));
            it.last_preview_paint = after_paint;
            // After a failed preview a cancel still puts back the paints the interaction began with.
            if r.is_err() && !restore_paint && it.inherited_preview_paint.is_none() {
                it.inherited_preview_paint.clone_from(&inherited);
            }
            if r.is_ok() && !restore_paint && inherited.is_some() {
                it.inherited_preview_paint_used = true;
            }
            if it.color_mode_paints.is_some() {
                it.preview_paint = batch_paint.clone();
            }
        }
        if batch_paint.is_some() && self.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.preview_paint.is_some()) {
            self.paint = paint;
        }
        r
    }

    pub fn commit_interaction(&mut self) -> Result<()> {
        // The interaction is taken below, so its starting state is read first: the commit is what
        // the previews that came before it changed.
        let before = (self.depth == 0).then(|| self.active().and_then(|st| st.interaction.as_ref().map(|it| st.layers_view_before(it)))).flatten();
        // Plug-in events wait for an open interaction only: a commit with none open ends nothing.
        let open = self.in_interaction() || self.holds_interaction();
        let r = self.commit_interaction_unwatched();
        if let Some(before) = before {
            self.reveal_since(&before);
        }
        if r.is_ok() && open {
            self.plugin_events_interaction_ended();
        }
        r
    }

    fn commit_interaction_unwatched(&mut self) -> Result<()> {
        self.clear_deferred_overlay_cache();
        self.decoded_images.empty();
        self.put_back_interaction();
        if let Some(it) = self.active().and_then(|st| st.interaction.as_ref())
            && let Some(mut paint) = it.preview_paint.clone()
        {
            if let Some(before) = it.preview_inside_paint.as_ref().or(it.inside_paint.as_ref()) {
                take_changed_paints(&mut paint, before, &self.paint);
            }
            self.paint = paint;
        }
        // A failed last preview leaves nothing to commit, so the paints an earlier preview set go too.
        if let Some(it) = self
            .active()
            .and_then(|st| st.interaction.as_ref())
            .filter(|it| it.preview.is_none() && (it.inherited_preview_paint.is_some() || it.inherited_preview_paint_used))
        {
            let mut paint = it.paint.clone();
            if let Some(before) = &it.inside_paint {
                take_changed_paints(&mut paint, before, &self.paint);
            }
            self.paint = paint;
        }
        self.remember_pending_paint();
        cmd::colormgmt::commit_new_art_colors(self)?;
        let paint = self.paint.clone();
        let st = self.doc_mut()?;
        let Some(mut it) = st.interaction.take() else { return Ok(()) };
        let inside = crate::interaction::InsideStep::in_order(it.inside_steps.take().as_ref());
        let Some(preview) = it.preview.take() else {
            // Edits made by the commands that ran inside are one undo step, as in a batch.
            if !inside.is_empty() {
                let label = it.label.clone();
                let changed = !st.same_content(&it.doc);
                let plane_placed = it.plane_placed;
                st.record_preview_repeat(None, changed, it.perspective_again.take());
                if let Some((_, after)) = &mut it.color_mode_paints {
                    after.clone_from(&paint);
                }
                st.keep_interaction(it);
                release_placed_plane(st, plane_placed);
                self.journal_kept(&label, None, inside, false);
            }
            if self.depth == 0 {
                self.trim_histories();
            }
            return Ok(());
        };
        if let Some((_, after)) = &mut it.color_mode_paints {
            after.clone_from(&paint);
        }
        let perspective_again = it.perspective_again.take();
        let plane_placed = it.plane_placed;
        let copy = preview.0 == "object.transform" && preview.1.get("copy").and_then(Value::as_bool).unwrap_or(false);
        // Alt pressed or released during a move drag turns it into a copy or back: name it for
        // what it did in the end.
        match (it.label.as_str(), copy) {
            ("Move", true) => it.label = "Copy".into(),
            ("Copy", false) if preview.0 == "object.transform" => it.label = "Move".into(),
            _ => {}
        }
        let label = it.label.clone();
        let changed = !st.same_content(&it.doc);
        st.keep_interaction(it);
        release_placed_plane(st, plane_placed);
        st.record_preview_repeat(Some((&preview.0, &preview.1)), changed, perspective_again);
        self.journal_kept(&label, Some(preview), inside, false);
        if self.depth == 0 {
            self.trim_histories();
        }
        Ok(())
    }

    /// Journal what an interaction named `label` kept as one undo step: its last `preview`, then the
    /// commands that ran inside it after that preview ([`crate::Interaction::inside_steps`]), which
    /// acted on what the preview showed. With such commands, the entry is a `command.batch` named
    /// `label`, which replays as the one undo step the commit made. A batch preview's steps join
    /// the others, as batches do not nest. `inside: true` makes step 0 the kept preview and records
    /// Transform Again as a commit does; later steps get separate-command paint handling. An integer
    /// marks the first inside step (0 means no preview); earlier steps form a batch preview with no
    /// Transform Again and one paint refresh afterward. Inside steps get separate-command paint
    /// handling, and a marked batch also records the perspective repeat its steps left. With
    /// `discard`, for commands the next preview or a cancel takes back, the entry has `discard: true`:
    /// a replay puts the interaction's document back after the steps, as the live session does.
    fn journal_kept(&mut self, label: &str, preview: Option<(String, Value)>, inside: Vec<(String, Value)>, discard: bool) {
        let preview =
            preview.filter(|(id, p)| id != "command.batch" || p.get("commands").and_then(Value::as_array).is_some_and(|steps| !steps.is_empty()));
        let entry = if inside.is_empty() {
            let Some((id, mut params)) = preview else { return };
            if id == "command.batch" {
                let steps = params.get("commands").and_then(Value::as_array).map_or(0, Vec::len);
                if let Some(o) = params.as_object_mut() {
                    o.entry("inside").or_insert_with(|| serde_json::json!(steps));
                }
            }
            (id, params)
        } else {
            let mut commands = Vec::with_capacity(inside.len() + 1);
            let mut first_inside = serde_json::json!(0);
            let mut preview_file_access = false;
            match preview {
                Some((id, p)) if id == "command.batch" => {
                    preview_file_access = p.get("fileAccess") == Some(&Value::Bool(false));
                    commands.extend(p.get("commands").and_then(Value::as_array).into_iter().flatten().cloned());
                    first_inside = p.get("inside").cloned().unwrap_or_else(|| serde_json::json!(commands.len()));
                }
                Some((id, p)) => {
                    first_inside = Value::Bool(true);
                    commands.push(serde_json::json!({ "command": id, "params": p }));
                }
                None => {}
            }
            commands.extend(inside.into_iter().map(|(id, p)| serde_json::json!({ "command": id, "params": p })));
            let mut params = serde_json::json!({ "label": label, "commands": commands, "inside": first_inside });
            if preview_file_access {
                params["previewFileAccess"] = Value::Bool(false);
            }
            if discard {
                params["discard"] = Value::Bool(true);
                let preserve_paint =
                    self.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.used_defaults_only || it.preserve_paint_on_cancel);
                params["preservePaint"] = Value::Bool(preserve_paint);
            }
            ("command.batch".to_string(), params)
        };
        let (doc, journal, grouped) = (self.active().map(|d| d.uid), self.journal.len(), self.undo_group_docs());
        if !discard {
            self.note_shape_drawn(&entry.0, &entry.1);
        }
        self.journal.push(entry);
        self.journal_in_undo_groups(doc, &grouped, journal);
    }

    /// Remember the paint a live preview applied (as its interaction is kept).
    pub(crate) fn remember_pending_paint(&mut self) {
        if let Some(p) = self.pending_paint.take() {
            self.remember_paint_now(&p);
        }
    }

    fn restore_preview_appearance_item(&mut self) {
        let changed = self.active_mut().and_then(|st| st.interaction.as_mut()).and_then(|it| it.active_appearance_item.take());
        if let Some(changed) = changed
            && self.active_appearance_item == changed.after
        {
            self.active_appearance_item = changed.before;
        }
    }

    pub fn cancel_interaction(&mut self) -> Result<()> {
        let open = self.in_interaction() || self.holds_interaction();
        self.put_back_interaction();
        self.restore_preview_appearance_item();
        let inside_paints = self.journal_dropped_inside();
        self.clear_deferred_overlay_cache();
        self.decoded_images.empty();
        self.pending_paint = None;
        // A color previewed while the active tool painted with the chosen fill or stroke is the
        // tool's color, which the cancel puts back as well, also after another tool was chosen, as
        // it does a color previewed with `defaultsOnly: true`.
        let tool_paints = self.tool_paints(false) || self.tool_paints(true);
        let used_defaults_only = self.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.used_defaults_only);
        let preserve_paint = self.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.preserve_paint_on_cancel);
        // With New Art Has Basic Appearance off, a preview that selected new art from an empty
        // selection gave that art's appearance to the new-art paints; after the undo nothing is
        // selected to take them from, so the cancel puts back the paints the interaction began with.
        let restored_paint = self
            .active()
            .and_then(|st| st.interaction.as_ref())
            .filter(|it| {
                tool_paints
                    || it.tool_paints
                    || it.used_defaults_only
                    || it.preserve_paint_on_cancel
                    || it.preview.as_ref().is_some_and(|(id, p)| id == "command.batch" || cmd::asks_defaults_only(p))
                    || it.color_mode_paints.is_some()
                    || it.inherited_preview_paint.is_some()
                    || it.inherited_preview_paint_used
                    || (!self.prefs.new_art_basic && it.preview.is_some() && it.selection.is_empty())
            })
            .map(|it| it.paint.clone());
        if let Some(paint) = &restored_paint {
            self.paint.clone_from(paint);
        }
        // The new-art paints the commands that ran inside changed stay, as the journal replays them.
        if let Some((before, after)) = inside_paints.as_ref().and_then(|dropped| dropped.paints.as_ref()) {
            take_changed_paints(&mut self.paint, before, after);
        }
        let menu = self.menu.clone();
        let st = self.doc_mut()?;
        st.undo_interaction();
        // Guides locked and slices locked or hidden during the interaction stay deselected.
        deselect_hidden(&menu, &st.doc, &mut st.selection);
        // A canceled preview's Assign Profile is undone with it.
        self.sync_front_profiles();
        cmd::compositefonts::sync(self);
        // With New Art Has Basic Appearance off, new art takes the appearance of the selection as
        // the document has it again, not as a preview left it. An interaction that changed only the
        // defaults (`defaultsOnly: true`) leaves the defaults it began with.
        if !used_defaults_only && !preserve_paint {
            self.inherit_new_art();
        }
        self.finish_dropped_inside(inside_paints, restored_paint.is_none(), used_defaults_only || preserve_paint);
        if open {
            self.plugin_events_interaction_ended();
        }
        Ok(())
    }

    /// Before the next preview or a cancel takes back the commands that ran inside the interaction
    /// ([`crate::Interaction::inside_steps`]): journal them after the preview they acted on, as a
    /// `command.batch` with `discard: true`, which a replay runs and then puts the interaction's document back,
    /// keeping the session state the commands changed (the new-art paints, the clipboard), as the
    /// live session keeps it. Returns the paint changes to keep and the entry to finish after the reset.
    fn journal_dropped_inside(&mut self) -> Option<DroppedInside> {
        let after = self.paint.clone();
        let it = self.active_mut().and_then(|st| st.interaction.as_mut())?;
        let before = it.inside_paint.take();
        it.preview_inside_paint = None;
        let inside = crate::interaction::InsideStep::in_order(it.inside_steps.take().as_ref());
        if inside.is_empty() {
            return None;
        }
        // The paints that later previews and a cancel put back keep the fields those commands changed.
        if let Some(before) = &before {
            take_changed_paints(&mut it.paint, before, &after);
        }
        let (label, preview) = (it.label.clone(), it.preview.clone());
        let journal = self.journal.len();
        self.journal_kept(&label, preview, inside, true);
        Some(DroppedInside { paints: before.map(|before| (before, after)), journal })
    }

    /// When a command run outside the interaction changes its document, journal the commands that
    /// ran inside its preview as a discard batch at `journal_start`, before the outside command's
    /// selection steps and edit, so a replay runs them against the preview they acted on.
    fn journal_rebased_inside(&mut self, it: &mut Interaction, journal_start: usize) {
        let inside = crate::interaction::InsideStep::in_order(it.inside_steps.take().as_ref());
        if inside.is_empty() {
            return;
        }
        let last = self.journal.len();
        self.journal_kept(&it.label, it.preview.clone(), inside, true);
        self.finish_dropped_inside(Some(DroppedInside { paints: None, journal: last }), true, true);
        let Some(entry) = self.journal.get(last).cloned() else { return };
        for n in (journal_start..last).rev() {
            if let Some(entry) = self.journal.get(n).cloned() {
                self.journal.replace(n + 1, entry);
            }
        }
        self.journal.replace(journal_start, entry);
        // Undo groups keep referring to the same entries after the discard entry moves before them.
        for g in self.docs.iter_mut().filter_map(|st| st.undo_group.as_mut()) {
            for n in g.journal.iter_mut().map(|(n, _)| n).chain(g.steps.iter_mut().map(|(n, _)| n)) {
                if *n == last {
                    *n = journal_start;
                } else if *n >= journal_start && *n < last {
                    *n += 1;
                }
            }
            g.journal.sort_unstable_by_key(|(n, _)| *n);
            g.steps.sort_unstable_by_key(|(n, _)| *n);
        }
    }

    /// Record which paint baseline the reset used and whether it refreshed from the restored selection.
    fn finish_dropped_inside(&mut self, dropped: Option<DroppedInside>, keep_preview_paint: bool, preserve_paint: bool) {
        if let Some(dropped) = dropped
            && let Some((id, mut params)) = self.journal.get(dropped.journal).cloned()
        {
            params["keepPreviewPaint"] = Value::Bool(keep_preview_paint);
            params["preservePaint"] = Value::Bool(preserve_paint);
            self.journal.replace(dropped.journal, (id, params));
        }
    }

    pub fn in_interaction(&self) -> bool {
        self.active().is_some_and(|d| d.interaction.is_some())
    }
}

/// Copy into `target` each field of `now` that differs from `left`. The pattern lists every field,
/// so a field added to `PaintDefaults` does not compile until it is handled here.
pub(crate) fn take_changed_paints(
    target: &mut vectorcraft_tools::PaintDefaults,
    left: &vectorcraft_tools::PaintDefaults,
    now: &vectorcraft_tools::PaintDefaults,
) {
    let vectorcraft_tools::PaintDefaults { fill, stroke, stroke_width, appearance, opacity, blend, style, style_doc, inherited } = now;
    if left.fill != *fill {
        target.fill.clone_from(fill);
    }
    if left.stroke != *stroke {
        target.stroke.clone_from(stroke);
    }
    if left.stroke_width != *stroke_width {
        target.stroke_width = *stroke_width;
    }
    if left.appearance != *appearance {
        target.appearance.clone_from(appearance);
    }
    if left.opacity != *opacity {
        target.opacity = *opacity;
    }
    if left.blend != *blend {
        target.blend = *blend;
    }
    if left.style != *style || left.style_doc != *style_doc {
        target.style.clone_from(style);
        target.style_doc = *style_doc;
    }
    if left.inherited != *inherited {
        target.inherited = *inherited;
    }
}

/// Whether command `id` acts on the drawing as a dialog's preview shows it (a copy, a save, a
/// revert), so it runs inside that preview rather than as a step of its own. Place adds art, so
/// it runs on the document without the preview, as other edits do.
fn reads_preview(id: &str) -> bool {
    id == "edit.copy" || (id.starts_with("file.") && id != "file.documentColorMode" && id != "file.place")
}

/// The selection on show in a dialog's preview `shown`, as a command from outside the dialog acts
/// on it in the base document `base`: without the objects the preview made, and without a path
/// whose selected anchors or segments are numbered in a shape the preview changed in more than a
/// move (Set Corners recut it), since those numbers can name other points in `base`.
fn shown_base_selection(selection: &mut Selection, shown: &Document, base: &Document) {
    selection.prune(base);
    let recut: Vec<_> = selection
        .anchors
        .keys()
        .chain(selection.segments.keys())
        .copied()
        .filter(|&id| {
            let path = |d: &Document| d.node(id).and_then(|n| n.path_data()).map(|p| p.subpaths.clone());
            match (path(shown), path(base)) {
                (Some(now), Some(was)) => !moved_whole(&was, &now),
                (now, was) => now.is_some() != was.is_some(),
            }
        })
        .collect();
    for id in recut {
        selection.objects.retain(|o| *o != id);
        selection.anchors.remove(&id);
        selection.segments.remove(&id);
    }
    selection.prune(base);
}

/// The selection a drag began with, without the objects that a command run during it removed,
/// hid or locked in `doc`.
fn drag_selection(began: &Selection, doc: &Document) -> Selection {
    let mut selection = began.clone();
    selection.prune(doc);
    let editable = doc.editable();
    let held: Vec<_> = selection.objects.iter().copied().filter(|&id| !editable(id)).collect();
    selection.remove_all(held);
    selection
}

/// Take out of the `ids` of a drag's preview `params` the objects that a command run during the
/// drag removed from `doc`, or hid or locked there while they were editable in `began` → false
/// when the preview named objects and none of them is left.
fn drag_targets(params: &mut Value, began: &Document, doc: &Document) -> bool {
    let Some(ids) = params.get_mut("ids").and_then(Value::as_array_mut) else { return true };
    if ids.is_empty() {
        return true;
    }
    let (was, now) = (began.editable(), doc.editable());
    ids.retain(|v| v.as_u64().map(vectorcraft_doc::NodeId).is_none_or(|id| doc.node(id).is_some() && (now(id) || !was(id))));
    !ids.is_empty()
}

/// Whether a path with anchors or segments in `selection` is other in `doc` than in `began`, the
/// document a drag began from, in more than a move: its anchors added, removed, put in another
/// order (Reverse Path Direction) or reshaped, or a subpath opened or closed. A path the command
/// moved as a whole keeps its numbers.
fn renumbered(selection: &Selection, began: &Document, doc: &Document) -> bool {
    fn path(d: &Document, id: vectorcraft_doc::NodeId) -> Option<&[craft_geom::SubPath]> {
        d.node(id).and_then(|n| n.path_data()).map(|p| p.subpaths.as_slice())
    }
    selection.anchors.keys().chain(selection.segments.keys()).any(|&id| match (path(began, id), path(doc, id)) {
        (Some(was), Some(now)) => !moved_whole(was, now),
        (was, now) => was.is_some() != now.is_some(),
    })
}

/// Whether the subpaths `now` are the subpaths `was` moved by one offset: the same number of each,
/// each opened or closed as before, every anchor of the same kind, and every anchor and handle
/// offset alike.
fn moved_whole(was: &[craft_geom::SubPath], now: &[craft_geom::SubPath]) -> bool {
    if was.len() != now.len() || was.iter().zip(now).any(|(a, b)| a.closed != b.closed || a.anchors.len() != b.anchors.len()) {
        return false;
    }
    let mut pairs = was.iter().zip(now).flat_map(|(a, b)| a.anchors.iter().zip(b.anchors.iter()));
    let Some((a0, b0)) = pairs.next() else { return true };
    let (dx, dy) = (b0.p.x - a0.p.x, b0.p.y - a0.p.y);
    let alike = |a: craft_geom::Point, b: craft_geom::Point| (b.x - a.x - dx).abs() <= craft_geom::EPS && (b.y - a.y - dy).abs() <= craft_geom::EPS;
    std::iter::once((a0, b0)).chain(pairs).all(|(a, b)| a.kind == b.kind && alike(a.p, b.p) && alike(a.h_in, b.h_in) && alike(a.h_out, b.h_out))
}

/// The journal entries that select `selection` again in `doc` after `made`, the selection a
/// command left with `layer` current and `rows` highlighted in the Layers panel ([`object_steps`]).
/// When selecting the objects would make another layer current, `layer.setCurrent` makes `layer`
/// current again, as the drag leaves it, and `layer.highlight` gives back the highlighted rows.
fn selection_steps(
    selection: &Selection,
    made: &Selection,
    doc: &Document,
    layer: Option<vectorcraft_doc::NodeId>,
    rows: &[vectorcraft_doc::NodeId],
) -> Vec<(String, Value)> {
    let mut steps = object_steps(selection, doc);
    // `layer.target` on a layer makes it current; any other change to the selected objects makes
    // the layer of the last selected object current.
    let targeted = steps.first().is_some_and(|(id, _)| id == "layer.target");
    let selects = match selection.target.filter(|t| targeted && doc.node(*t).is_some_and(|n| n.is_layer())) {
        Some(t) => Some(t),
        None if selection.objects != made.objects => {
            selection.objects.last().and_then(|id| doc.layer_containing(*id)).filter(|l| doc.is_editable(*l))
        }
        None => None,
    };
    if let Some(layer) = layer.filter(|l| selects.is_some_and(|s| s != *l)) {
        steps.push(("layer.setCurrent".into(), serde_json::json!({ "id": layer.0 })));
        // `layer.setCurrent` highlights the layer's row. `layer.highlight` sets the rows the command
        // left instead; it keeps `layer` current while the last of them is on `layer`, or none is left.
        if rows != [layer] && rows.last().is_none_or(|r| doc.layer_containing(*r) == Some(layer)) {
            let ids: Vec<u64> = rows.iter().map(|r| r.0).collect();
            steps.push(("layer.highlight".into(), serde_json::json!({ "ids": ids, "mode": "set" })));
        }
    }
    steps
}

/// The journal entries that select `selection` in `doc`: the selections made on their own (its
/// slices with `object.slice.select`, its target with `layer.target`, its symbol part with
/// `symbol.instance.selectPart`, its Objects on Path member with
/// `object.objectsOnPath.selectMember`), or its objects in their order (`select.set`), the anchors
/// left out on paths that are not selected whole (`select.anchorsMany`), the anchors of paths with
/// every anchor selected (`select.anchors`) and its segments (`select.segments`); after its objects
/// or its target, its ruler guides (`guide.select`) and its key object, key guide or key anchor
/// (`select.key`).
fn object_steps(selection: &Selection, doc: &Document) -> Vec<(String, Value)> {
    use serde_json::json;
    if !selection.slices.is_empty() {
        let slices: Vec<u64> = selection.slices.iter().map(|id| id.0).collect();
        return vec![("object.slice.select".into(), json!({ "slices": slices }))];
    }
    // A target is selected again only while targeting it selects the same objects: when a command
    // added art to a targeted layer, `select.set` selects the drag's objects.
    let targets = |t: vectorcraft_doc::NodeId| match doc.node(t) {
        Some(n) if n.is_layer() => n.layer_art(true) == selection.objects,
        _ => selection.objects == [t],
    };
    let json_refs = |refs: &mut dyn Iterator<Item = &(usize, usize)>| Value::Array(refs.map(|&(a, b)| json!([a, b])).collect());
    // A targeted object keeps the ruler guides and the key selected beside it.
    let mut steps = if let Some(t) = selection.target.filter(|&t| targets(t)) {
        vec![("layer.target".to_string(), json!({ "id": t.0 }))]
    } else if let Some(part) = &selection.symbol_part {
        return vec![("symbol.instance.selectPart".into(), json!({ "id": part.instance.0, "path": part.path }))];
    } else if let Some(member) = selection.on_path_member {
        return vec![("object.objectsOnPath.selectMember".into(), json!({ "member": member.0 }))];
    } else {
        let ids: Vec<u64> = selection.objects.iter().map(|id| id.0).collect();
        let mut steps = vec![("select.set".to_string(), json!({ "ids": ids }))];
        // `select.set` selects each path whole: subtracting the anchors that are not selected leaves
        // the ones that are, and keeps the order of the objects. A path with every anchor selected
        // as anchors gets them back with `select.anchors`, which keeps them all as anchors.
        let mut every = Vec::new();
        let partial: Vec<Value> = selection
            .objects
            .iter()
            .filter_map(|id| {
                let refs = selection.anchors.get(id)?;
                let path = doc.node(*id)?.path_data()?;
                let out: Vec<(usize, usize)> = path.anchors().map(|(s, i, _)| (s, i)).filter(|r| !refs.contains(r)).collect();
                if out.is_empty() {
                    every.push(("select.anchors".to_string(), json!({ "id": id.0, "anchors": json_refs(&mut refs.iter()), "mode": "add" })));
                    return None;
                }
                Some(json!({ "id": id.0, "anchors": json_refs(&mut out.iter()) }))
            })
            .collect();
        if !partial.is_empty() {
            // A path selected beside the group around it leaves that group selected.
            steps.push(("select.anchorsMany".into(), json!({ "items": partial, "mode": "subtract", "openGroups": false })));
        }
        steps.extend(every);
        for (id, refs) in &selection.segments {
            steps.push(("select.segments".into(), json!({ "id": id.0, "segments": json_refs(&mut refs.iter()), "mode": "add" })));
        }
        steps
    };
    if !selection.guides.is_empty() {
        let indexes = cmd::guide_indexes(doc, &selection.guides);
        steps.push(("guide.select".into(), json!({ "indexes": indexes, "toggle": true })));
    }
    if let Some((id, (s, i))) = selection.key_anchor {
        steps.push(("select.key".into(), json!({ "id": id.0, "anchor": [s, i] })));
    } else if let Some(g) = selection.key_guide.and_then(|g| cmd::guide_indexes(doc, &[g]).first().copied()) {
        steps.push(("select.key".into(), json!({ "guide": g })));
    } else if let Some(key) = selection.key {
        steps.push(("select.key".into(), json!({ "id": key.0 })));
    }
    steps
}

impl crate::DocState {
    /// Records the kept preview's transform and any perspective repeat from its interaction.
    pub(crate) fn record_preview_repeat(&mut self, preview: Option<(&str, &Value)>, changed: bool, perspective_again: Option<Value>) {
        if let Some((command, params)) = preview {
            let moved = craft_geom::Vec2::new(
                params.get("dx").and_then(Value::as_f64).unwrap_or(0.0),
                params.get("dy").and_then(Value::as_f64).unwrap_or(0.0),
            );
            if command == "object.transform" && changed {
                let m = cmd::matrix_param(params, "matrix");
                if let Some(m) = m {
                    // The options are the last preview's params with the values it noted, without the
                    // matrix, the ids and `drawBehind` (Transform Again puts its copies above).
                    let mut options = params.clone();
                    if let Some(o) = options.as_object_mut() {
                        o.remove("matrix");
                        o.remove("ids");
                        o.remove("drawBehind");
                    }
                    self.last_transform = Some(LastTransform::Matrix(m, options));
                    self.last_perspective = None;
                }
            } else if command == "path.moveAnchors" && (moved.x != 0.0 || moved.y != 0.0) {
                // A drag of direct-selected anchors (from an anchor, or from a fill with anchors
                // selected): Transform Again moves the selected anchors and the objects selected whole
                // by the same distance. A drag that ends where it began leaves the last transform.
                let mut options = serde_json::json!({ "copy": false });
                for key in ["patterns", "interpolate"] {
                    if let Some(v) = params.get(key) {
                        options[key] = v.clone();
                    }
                }
                self.last_transform = Some(LastTransform::Matrix(craft_geom::Affine::translate(moved), options));
                self.last_perspective = None;
            } else if command == "object.transformEach" && changed {
                // Transform Again repeats it as it stood when OK was pressed.
                self.last_transform = Some(LastTransform::Each(params.clone()));
                self.last_perspective = None;
            }
        }
        if perspective_again.is_some() {
            self.last_perspective = perspective_again;
        }
    }
}
