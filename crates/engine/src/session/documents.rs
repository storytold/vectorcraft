use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::{Value, json};
use vectorcraft_doc::{ChangedMasks, Node, NodeId, TextObject, TextRun};
use vectorcraft_render::effects::{stroke, whole_geometry_work};

use crate::action_art::document_of;

use super::{
    Arc, Clipboard, Color, CommandInfo, DocState, Document, DrawMode, EngineError, GradientPaint, Journal, NodeKind, PaintDefaults, Prefs, Result,
    Session, ViewInfo, cmd, command_specs, file_access,
};

/// A story range captured before a history-first batch's initial font poll.
pub(super) struct HistoryFontPoll {
    document: u64,
    range: (NodeId, usize, usize),
}

/// An open document replaced by a copy laid out in the fonts now ([`Session::lend_layout`]).
struct LentLayout {
    /// Its uid.
    document: u64,
    /// The document as it was.
    kept: Arc<Document>,
    /// The copy in its place.
    lent: Arc<Document>,
}

impl Session {
    /// A session with no document open, the default preferences and the Selection tool. It also
    /// installs the hooks the document and effects crates call back into: the loader and file reader
    /// of placed documents, where an image's effects draw its fills and strokes, for clicks, and how
    /// Vector Halftone's dots are sampled, for exports.
    pub fn new() -> Self {
        // Placed documents are read by the native format's loader.
        vectorcraft_doc::placed_document::set_loader(cmd::place::document::read_document);
        vectorcraft_doc::placed_document::set_file_reader(cmd::place::document::read_file_again);
        vectorcraft_doc::placed_document::set_read_check(|path| file_access::check_read(path).is_ok());
        // Callers that may read different files get reads of their own of a placed document.
        vectorcraft_doc::placed_document::set_read_scope(|| std::sync::Arc::new(file_access::ScopeHandle::capture_now()));
        // The background workers of placed documents and the threads with a deep stack read files in
        // the scope that asked.
        vectorcraft_doc::placed_document::set_scope_capture(|| {
            let scope = file_access::ScopeHandle::capture();
            Box::new(move |f: &mut dyn FnMut()| scope.run(f))
        });
        // The document crate keeps what the hooks for clicks and bounds give it, so they evaluate
        // effects in full also while the geometry of a plug-in's output is limited.
        // Clicks find an image's own fills and strokes where their effects draw them.
        vectorcraft_doc::hit::set_image_paint(|doc, n| whole_geometry_work(|| vectorcraft_render::effects::image_paint(doc, n)));
        // Clicks and marquees find the letters that stand out of a type area or off a type path.
        vectorcraft_doc::hit::set_letter_boxes(vectorcraft_render::effects::preview::letter_boxes);
        // An image that a renderer found it can't decode covers nothing.
        vectorcraft_doc::hit::set_image_decodes(
            |blob| vectorcraft_render::image_known_decodable(blob) != Some(false),
            vectorcraft_render::undecodable_images_noted,
        );
        vectorcraft_doc::hit::set_text_outline(|symbols, text, reserve, place_inline| {
            vectorcraft_render::effects::outline_text_with_inlines(
                symbols,
                &symbols.document().inline_bounds(),
                text,
                &vectorcraft_render::effects::InstanceRowEffects::default(),
                |count| reserve(count).then_some(()).ok_or(()),
                |art, placement| Ok(place_inline(art, placement)),
            )
            .ok()
            .flatten()
        });
        // Direct Selection picks and outlines the parts of a dynamic symbol's instance where the
        // effects of the instance's fill and stroke draw them.
        vectorcraft_doc::hit::set_instance_row_art(vectorcraft_render::effects::add_instance_row_effects_to_parts);
        vectorcraft_doc::hit::set_instance_reshapes(vectorcraft_render::effects::has_item_geometry);
        // The 9-slice guides of a symbol place an object with mapped symbols in one piece.
        vectorcraft_doc::set_draws_mapped_symbols(|doc, n| whole_geometry_work(|| vectorcraft_render::effects::draws_mapped_symbols(doc, n)));
        // Clicks inside a clip group fall in the region its clipping path's effects give it.
        vectorcraft_doc::hit::set_clip_region(|clip| whole_geometry_work(|| vectorcraft_render::effects::reshaped_clip_outline(clip)));
        // Clicks and marquees reach the art in a mask of type where the letters cover it.
        vectorcraft_doc::hit::set_type_region(|clip| whole_geometry_work(|| vectorcraft_render::effects::clip_outline(clip)));
        // Clicks and marquees find paths, compound paths, groups, layers and live objects where their
        // geometry effects draw them.
        vectorcraft_doc::hit::set_drawn_art(|symbols, n| whole_geometry_work(|| vectorcraft_render::effects::preview::drawn_art(symbols, n)));
        vectorcraft_doc::hit::set_live_reshapes(|n| vectorcraft_render::effects::has_geometry(&n.appearance.effects));
        // The Crop Marks of a clipping path go around what plug-in effects make of its shape.
        vectorcraft_doc::hit::set_plugin_reshapes(vectorcraft_render::effects::is_geometry_only);
        vectorcraft_doc::hit::set_trimmed_stroke_hit(
            stroke::trimmed_stroke_hit,
            stroke::trimmed_stroke_hit_segment,
            stroke::trims_inner_lobes,
            stroke::curve_may_have_inner_lobe,
        );
        // Clicks find a blend's steps and an envelope's distorted art where the canvas draws them,
        // evaluated again when the fonts, hyphenation exceptions, plug-ins or stroke trimming change.
        vectorcraft_doc::hit::set_live_art(
            |doc, n| whole_geometry_work(|| vectorcraft_render::effects::expand_live(doc, n)),
            || {
                let mut h = std::hash::DefaultHasher::new();
                std::hash::Hash::hash(
                    &(vectorcraft_text::layout_inputs(), vectorcraft_render::effects::plugin_revision(), stroke::trim_key()),
                    &mut h,
                );
                std::hash::Hasher::finish(&h)
            },
        );
        // Envelopes map type from the bounds of its glyph outlines, underlines and strikethroughs.
        vectorcraft_text::register_envelope_ink();
        // Exports bake Vector Halftone into the dots the renderer samples.
        vectorcraft_render::effects::addons::halftone::set_art(vectorcraft_render::addons::halftone::art);
        // OpenType SVG glyphs are drawn as the SVG importer reads their documents.
        vectorcraft_text::set_svg_glyph_reader(vectorcraft_svg::glyph_art);
        Self {
            docs: vec![],
            active: None,
            preview_count: 0,
            prefs: Prefs::default(),
            unit_overrides: crate::units::UnitOverrides::default(),
            keyboard_increment_override: None,
            caps_lock: false,
            caps_lock_set: false,
            can_invert_text_selection: false,
            artboard_deletion_guard: None,
            paint: PaintDefaults::default(),
            fill_active: true,
            clipboard: Clipboard::default(),
            repeater_geometry_clipboard: None,
            repeater_last: None,
            copies: 0,
            clipboard_copied: false,
            clipboard_metafile: false,
            region_paper: vectorcraft_pdf::Media::Letter,
            journal: Journal::default(),
            history_budget: crate::default_history_budget(),
            histories_seen: None,
            tool: vectorcraft_tools::create("selection"),
            lender: None,
            returning_lender: None,
            back_to_painter: None,
            stop_pick: None,
            freeform_point_pick: None,
            held_input: Default::default(),
            held_hover: None,
            input_count: 0,
            edit_started_by: None,
            settling_tool_edit: false,
            held_ui: vec![],
            tool_step: None,
            history_steps: 0,
            selection_at_lend: None,
            lent_selection: None,
            last_selection_tool: None,
            lent_selection_override: None,
            last_part_selection_tool: None,
            press_lent: None,
            behind_armed: None,
            hover_lent: None,
            borrowed_handle_hover: None,
            last_view: ViewInfo::default(),
            press_shown: None,
            shown_picks: None,
            preview_memo: Default::default(),
            depth: 0,
            suppress_step_subject: false,
            replaying: false,
            drawn_by_hand: false,
            updating_changed_links: false,
            shape_drawn: false,
            prefs_resets: Vec::new(),
            setter: vectorcraft_doc::process_setting::Setter::unique(),
            deleted_export_presets: Default::default(),
            saved_files: Vec::new(),
            tool_panic: None,
            tool_resets: 0,
            tool_set_since_reset: false,
            draw_mode: DrawMode::Normal,
            draw_inside: None,
            draw_mode_picks: 0,
            untitled_counter: 0,
            menu: Default::default(),
            gradient_stop: None,
            gradient_stop_writes: 0,
            gradient_selections: Vec::new(),
            gradient_mid: None,
            gradient_midpoint_writes: 0,
            active_appearance_item: None,
            appearance_item_writes: 0,
            eyedropper_sample: None,
            last_solid: Color::WHITE,
            last_gradient: GradientPaint::new(Default::default()),
            recent_colors: vec![],
            pending_paint: None,
            swatch_libraries: Default::default(),
            material_library_dir: None,
            #[cfg(not(target_arch = "wasm32"))]
            prepared_material_source: None,
            graph_design_libraries: Default::default(),
            freeform_point: None,
            style_libraries: Default::default(),
            symbol_libraries: Default::default(),
            brush_libraries: Default::default(),
            arrowheads: Default::default(),
            bevels: Default::default(),
            shown_library_ids: Default::default(),
            libraries: Default::default(),
            pdf_preset_dir: None,
            dictionary_file: None,
            profile_dir: None,
            color_settings_file: None,
            plugin_dir: None,
            plugin_loads: Default::default(),
            plugin_loads_in_background: false,
            scripts_dir: None,
            startup_scripts_dir: None,
            script_listing_clock: Default::default(),
            metadata_templates_dir: None,
            new_doc_profile_dir: None,
            proof_setup_dir: None,
            proof_setup_saves: 0,
            script_data_dir: None,
            plugin_output: None,
            plugin_files: None,
            #[cfg(not(target_arch = "wasm32"))]
            own_dirs: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            own_fonts: None,
            panel_states: Default::default(),
            plugin_checked: Vec::new(),
            plugin_calling: None,
            plugin_install_approval: None,
            plugin_grants_from_requests: false,
            recent_urls: vec![],
            trace_preset_changes: Default::default(),
            export_presets_revision: 0,
            activations: 0,
            ui_language: None,
            journal_note: Default::default(),
            batch_input_notes: None,
            note_depth: 1,
            journal_query: false,
            defaults_only_ran: None,
            weight_given_back: None,
            explicit_undo_group: None,
            batch_stash: None,
            action_art: None,
            step_art: Vec::new(),
            rotate_pivot_rel: None,
            step_origins: Vec::new(),
            watched_effects: Default::default(),
            replaced_effects: Vec::new(),
            closed: Default::default(),
            batch_step_prefix: None,
            restoring_selection: false,
            batch_steps: None,
            batch_paint_docs: Vec::new(),
            swatch_renames: Default::default(),
            composite_names: Vec::new(),
            composite_names_registered: HashSet::new(),
            reading: false,
            place_hand_off: None,
            image_only: std::cell::Cell::new(None),
            vector_only: std::cell::Cell::new(None),
            queue_hand_off: None,
            place_queue_roots: None,
            place_queue_loads: 0,
            image_hand_off: None,
            art_hand_off: None,
            embed_hand_off: None,
            relink_hand_off: None,
            update_hand_off: None,
            trace_hand_off: None,
            centerline_hand_off: None,
            concept: Default::default(),
            retype_hand_off: None,
            place_cursor_requests: false,
            package_hand_off: None,
            screens_hand_off: None,
            mesh_hand_off: None,
            print_hand_off: None,
            web_hand_off: None,
            replace_check: None,
            recovery: Default::default(),
            in_tool_actions: false,
            pending_deselection: false,
            plugin_events: Default::default(),
            plugin_event_frames: false,
            settled_warnings: None,
            held_interaction: None,
            previewing: false,
            checking_before_edit: false,
            held_keys: None,
            decoded_images: Default::default(),
            envelope_defaults: None,
            liquify_stroke: None,
            plane_widget_press: false,
            pointer_held: false,
            tool_pressed: false,
            holds_previews: false,
            sampled_preview: None,
            feeds_samples: false,
            tool_drag: None,
            ended_gesture: false,
            pressed_art_in: None,
            press_drag: None,
            press_options: None,
            press_options_stored: false,
            press_type_selection: None,
            press_point: None,
            press_left_dialog_preview: false,
            ruler_guide: None,
            ruler_origin: None,
            port_marks: Default::default(),
            font_search: None,
            font_reflow_selection_lost: HashSet::new(),
            type_wrap_warnings: HashMap::new(),
            link_search: None,
            search_rules: None,
            deferred_overlay_cache: None,
            original_outlines: None,
            search_threads: None,
            link_stamps: Default::default(),
            newer_link_updates: Default::default(),
            link_scan: None,
            link_comparison: None,
            link_update_asked: Default::default(),
            plate_scan: None,
            link_checks_requested: false,
            preflight_print_art: Default::default(),
            global_edit_options: Default::default(),
            select_similar: crate::cmd::SIMILAR[0].0,
            keyboard_text: false,
            toasts: Default::default(),
            script_key: None,
            script_user_text: None,
            script_text_left: None,
            script_engines: crate::script::EnginesKey::new(),
            script_stop: vectorcraft_js::Interrupt::new(),
            script_report: None,
            script_console: Default::default(),
            script_runs: 0,
            script_frames: false,
            script_queue: Default::default(),
            script_queue_scope: None,
            script_queue_then: None,
            startup_loading: None,
            startup_failures: vec![],
            script_high_water: Default::default(),
            script_style_trail: Default::default(),
            script_in_run: false,
            script_palettes: Default::default(),
            overprint_after_run: false,
            script_unfenced: None,
            script_local_offset: crate::script::local_time::system,
            script_printers: None,
            script_prints: Vec::new(),
            script_workspaces: None,
            script_workspace_changes: Vec::new(),
            saving_files: Vec::new(),
            window_views: vec![],
            script_copy_first: cfg!(target_arch = "wasm32"),
        }
    }

    pub fn documents(&self) -> &[DocState] {
        &self.docs
    }

    /// The open document with [`DocState::uid`] `uid` (it may have closed since it was looked up).
    pub fn document_mut(&mut self, uid: u64) -> Option<&mut DocState> {
        self.docs.iter_mut().find(|d| d.uid == uid)
    }

    pub fn active_index(&self) -> Option<usize> {
        self.active
    }

    /// The index of the open document whose own file ([`DocState::path`]) `is_file` accepts. When
    /// there is none and `converted` is set, a document without a file of its own that was
    /// converted from such a file counts ([`DocState::converted_from`]), unless the file has
    /// changed on disk since. Of several, the active document when it is one of them, else the
    /// first.
    pub fn index_of_file(&self, is_file: impl Fn(&str) -> bool, converted: bool) -> Option<usize> {
        let find = |from_file: &dyn Fn(&DocState) -> bool| {
            self.active.filter(|&i| self.docs.get(i).is_some_and(from_file)).or_else(|| self.docs.iter().position(from_file))
        };
        let own = find(&|st| st.path.as_deref().is_some_and(&is_file));
        if own.is_some() || !converted {
            return own;
        }
        find(&|st| st.converted_from().is_some_and(|source| is_file(&source.path) && !source.changed()))
    }

    /// What opening a file answers when it brings the open document `index` to the front instead
    /// of reading the file: `activated: true` with the keys of `document.open`'s result that
    /// describe the document; `format` is the file's for a document converted from it. `restored`
    /// and the link reports belong to a read, so they are left out. `None`: no such document.
    pub fn activated_reply(&self, index: usize) -> Option<Value> {
        let st = self.docs.get(index)?;
        Some(json!({
            "index": index,
            "title": st.title(),
            "fileInfoTitle": st.doc.info_title(),
            "format": st.converted_from().map_or(st.format, |source| source.format.as_str()),
            "warnings": [],
            "activated": true,
        }))
    }

    pub fn active(&self) -> Option<&DocState> {
        self.active.and_then(|i| self.docs.get(i))
    }

    pub fn active_mut(&mut self) -> Option<&mut DocState> {
        self.active.and_then(|i| self.docs.get_mut(i))
    }

    /// The active document with its content now, to compare with [`Session::active_has_content`].
    pub fn active_content_stamp(&self) -> Option<crate::ContentStamp> {
        self.active().map(DocState::content_stamp)
    }

    /// Whether the active document is still the one `stamp` was taken of, with the same content
    /// ([`DocState::has_content`]); for `None`, whether still no document is active.
    pub fn active_has_content(&self, stamp: Option<&crate::ContentStamp>) -> bool {
        match (self.active(), stamp) {
            (Some(st), Some(stamp)) => st.has_content(stamp),
            (None, None) => true,
            _ => false,
        }
    }

    pub fn doc(&self) -> Result<&DocState> {
        self.active().ok_or(EngineError::NoDocument)
    }

    pub fn doc_mut(&mut self) -> Result<&mut DocState> {
        self.active_mut().ok_or(EngineError::NoDocument)
    }

    /// Persist measured-unit defaults without copying the whole tool style into the document.
    pub(crate) fn save_dimension_measurement(&mut self, options: &vectorcraft_doc::dimension::DimensionOptions) -> Result<()> {
        if !self.prefs.dimension_options_per_document {
            return Ok(());
        }
        let measurement = vectorcraft_doc::dimension::DimensionMeasurement::from_options(options);
        let Some(active) = self.active() else { return Ok(()) };
        if active.doc.dimension_measurement.as_ref() == Some(&measurement) {
            return Ok(());
        }
        self.edit("Dimension Tool Options", |doc, _| {
            doc.dimension_measurement = Some(measurement);
            Ok(())
        })
    }

    /// Finish the tool's pending work in the current document and give it fresh state, so nothing
    /// (e.g. uncommitted typing) leaks into the document we are switching to. Draw Inside ends as
    /// well: the object it draws into belongs to the document being left, and node ids start again
    /// at 1 in every document, so the same id names an unrelated object in the next one. Draw
    /// Inside goes back to Draw Normal, and the document being left keeps its object for
    /// [`Self::resume_draw_inside`]; Draw Behind, which names no object, stays.
    pub(super) fn reset_tool_for_doc_switch(&mut self) {
        if self.active.is_none() {
            return;
        }
        self.leave_user_text();
        self.restart_tool();
        let inside = self.draw_inside.take().filter(|_| self.draw_mode == crate::DrawMode::Inside);
        if self.draw_mode == crate::DrawMode::Inside {
            self.draw_mode = crate::DrawMode::Normal;
        }
        let picks = self.draw_mode_picks;
        if let Some(st) = self.active_mut() {
            st.draw_inside_left = inside.map(|t| (t, picks));
        }
    }

    /// Draw Inside comes back on the object the current document drew into when another document
    /// became current ([`DocState::draw_inside_left`]), unless a drawing mode was picked meanwhile,
    /// Draw Inside or Draw Behind is on, or the object is no longer in the document.
    pub(super) fn resume_draw_inside(&mut self) {
        let picks = self.draw_mode_picks;
        let idle = self.draw_mode == crate::DrawMode::Normal && self.draw_inside.is_none();
        let Some(st) = self.active_mut() else { return };
        let left = st.draw_inside_left.take();
        if let Some((t, _)) = left.filter(|(t, at)| idle && *at == picks && st.doc.node(*t).is_some()) {
            self.draw_mode = crate::DrawMode::Inside;
            self.draw_inside = Some(t);
        }
    }

    /// Finish the tool's pending work in the current document and give it fresh state.
    pub(crate) fn restart_tool(&mut self) {
        if self.active.is_none() {
            return;
        }
        self.press_type_selection = None;
        self.press_lent = None;
        self.behind_armed = None;
        let view = self.last_view;
        // The edit the tool computes on another thread and the input held for it belong to the
        // document being left. The switch goes on whatever they did, as for the deactivation.
        let _ = self.finish_tool_edit_later();
        // The switch goes on whatever the lent tool's last actions did, as for the deactivation.
        let _ = self.give_back_tool(view);
        let _ = self.deactivate_tool(view);
        // A batch leaves its interaction open in the document it leaves, to keep or roll back with
        // the rest of the batch; one that keeps on a switch is kept; anything else in progress (a
        // drag) is cancelled.
        if self.batch_stash.is_none() {
            let interaction = self.active().and_then(|st| {
                st.interaction.as_ref().or_else(|| self.held_interaction.as_ref().filter(|held| held.uid == st.uid).map(|held| &held.interaction))
            });
            let _ = if interaction.is_some_and(|it| it.keep_on_switch) { self.commit_interaction() } else { self.cancel_interaction() };
        }
        self.keep_tool_settings();
        self.tool = self.make_tool(self.tool.id());
        self.tool_pressed = false;
        self.tool_resets = self.tool_resets.wrapping_add(1);
        self.tool_set_since_reset = false;
    }

    /// Finish the tool's pending work and give it fresh state, as a switch to another document
    /// does, while the current document stays the same (a switch to another view of it). Draw
    /// Inside keeps drawing into the same object.
    pub fn reset_tool(&mut self) {
        self.leave_user_text();
        self.restart_tool();
    }

    /// The tab indices of the open documents from the front: the current document first, then
    /// the others from the one that was current most recently to the one current longest ago
    /// (tab order among documents that have not been current).
    pub fn front_order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.docs.len()).collect();
        order.sort_by_key(|&i| (Some(i) != self.active, std::cmp::Reverse(self.docs[i].activated)));
        order
    }

    /// How many times another document became the current one: by a switch, by opening a document, or by closing
    /// the current one. Switches inside a batch or a script count, also when a failed batch puts the documents back,
    /// so a caller that compares two readings learns whether another document was current in between.
    pub fn activations(&self) -> u64 {
        self.activations
    }

    /// Marks the document in tab `index` as the one current most recently ([`Session::front_order`]), and counts
    /// the switch to it ([`Session::activations`]).
    pub(super) fn stamp_activated(&mut self, index: usize) {
        self.activations = self.activations.wrapping_add(1);
        let next = self.docs.iter().map(|d| d.activated).max().unwrap_or(0) + 1;
        if let Some(st) = self.docs.get_mut(index) {
            st.activated = next;
        }
    }

    pub fn set_active(&mut self, index: usize) -> bool {
        if index < self.docs.len() {
            let switched = self.active != Some(index);
            if switched {
                self.reset_tool_for_doc_switch();
                self.stamp_activated(index);
            }
            self.active = Some(index);
            if switched {
                self.sync_front_composite_fonts();
                self.sync_front_profiles();
                self.resume_draw_inside();
            }
            true
        } else {
            false
        }
    }

    /// Make the profiles the document in front is assigned the ones colors are drawn and converted
    /// through, in place of the working spaces (with no document open, or none assigned: the working
    /// spaces), after a switch, an open, a close, a revert or a restored document brought another
    /// document or another assignment to the front. The open documents redraw when the active color
    /// settings change. New art is left no paint of a pattern that document lacks, and its untouched
    /// default paints take the color mode of a document that came to the front
    /// ([`Session::settle_new_art_patterns`]).
    pub(crate) fn sync_front_profiles(&mut self) {
        if self.prefs.dimension_options_per_document {
            self.refresh_dimension_style();
        }
        cmd::colormgmt::use_front_profiles(self);
        self.settle_new_art_patterns(false);
    }

    /// Register the composite fonts of the document now in front ([`cmd::compositefonts::sync`]),
    /// after a switch or a close brought it there. Its type set in a composite font that differs
    /// from the one of that name before (added, changed or removed) is measured again, and type not
    /// measured yet is measured now. Type that [`Session::replace_document`] measured in the
    /// document's own composite fonts while it was in the back is not measured again when the
    /// document is unchanged since.
    fn sync_front_composite_fonts(&mut self) {
        let mut changed: HashSet<String> = cmd::compositefonts::sync(self).into_iter().collect();
        let Some(index) = self.active else { return };
        if let Some(st) = self.docs.get_mut(index)
            && let Some((doc, own)) = st.measured_in_own.take()
            && std::ptr::eq(doc.as_ptr(), Arc::as_ptr(&st.doc))
        {
            changed.retain(|n| !own.contains(n));
        }
        self.refresh_document_text_bounds(index, |t| t.cached_bounds.is_none() || sets_in_any(t, &changed));
    }

    /// The name [`Session::next_untitled`] gives next (New Document's Name field).
    pub fn peek_untitled(&self) -> String {
        format!("Untitled-{}", self.untitled_counter + 1)
    }

    pub fn next_untitled(&mut self) -> String {
        self.untitled_counter += 1;
        format!("Untitled-{}", self.untitled_counter)
    }

    /// Lay out `doc`, a copy about to be written, in the fonts now, as [`Session::poll_fonts`] does an
    /// open document: its type when it was measured before the fonts last changed, and the font names
    /// it still has as its file gave them ([`Document::unresolved_fonts`]). The open document and its
    /// interaction stay as they are. A save has waited for the installed fonts by now
    /// ([`Session::finish_fonts`]); a recovery copy made without them (as the app closes, say) keeps
    /// the names the file gave, and its details list them. `threads_wait` is the open document's
    /// [`DocState::threads_wait_for_packs`].
    pub(crate) fn lay_out_to_write(doc: &mut Arc<Document>, threads_wait: bool) {
        Self::lay_out_copy(doc, |doc| {
            measure_type(doc, threads_wait);
            sample_repeaters(doc, &mut Default::default(), &mut None, cmd::repeater::RenderInputs::Fonts)
        });
    }

    /// [`Session::lay_out_to_write`] with the layout itself (`lay_out` → the document with its Repeater
    /// backdrops sampled again, if they changed) given, so that a test can change the fonts during it.
    pub(crate) fn lay_out_copy(doc: &mut Arc<Document>, lay_out: impl FnOnce(&mut Arc<Document>) -> Result<Option<Arc<Document>>>) {
        // Read before measuring: a copy the fonts changed under is not marked as laid out in them.
        let now = cmd::fonts::generation();
        let fonts = vectorcraft_text::FontDb::global();
        let unresolved = !doc.unresolved_fonts.is_empty() && !fonts.answers_without_installed();
        if !unresolved && doc.type_measured.get() == now {
            return;
        }
        let kept = doc.clone();
        // It can be a document in the back, which has composite fonts of its own.
        let _lent = fonts.lend_document_composite_fonts(&kept.composite_fonts);
        let _limit = vectorcraft_doc::canvas::CoordLimit::set(kept.coord_limit());
        match crate::guard::catch_panic(|| lay_out(doc)) {
            Ok(Ok(Some(sampled))) => *doc = sampled,
            Ok(Ok(None)) => {}
            Ok(Err(e)) => log::warn!("Repeater backdrops are written with their previous samples: {e}"),
            // A panic (a bug) leaves the copy as it was.
            Err(_) => *doc = kept.clone(),
        }
        // The open document may still be `kept`: it is marked when it is laid out itself.
        if !Arc::ptr_eq(doc, &kept) {
            doc.type_measured.set(now);
        }
    }

    /// Run `read`, which writes, prints or copies out the active document, with the document laid out
    /// in the fonts now, also while something under way keeps the open one from being
    /// ([`Session::finish_fonts`]). `read` then finds a laid-out copy in its place, and the document is
    /// put back afterward, with the export settings that `read` left in the copy, also when `read`
    /// panics.
    pub fn with_layout_now<T>(&mut self, read: impl FnOnce(&mut Self) -> T) -> T {
        let Some(layout) = self.lend_layout() else { return read(self) };
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read(self)));
        self.return_layout(layout);
        r.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    }

    /// Put a copy of the active document laid out in the fonts now in its place. `None` when it is laid
    /// out in them already; else [`Session::return_layout`] puts the document back.
    fn lend_layout(&mut self) -> Option<LentLayout> {
        let st = self.active_mut()?;
        let mut lent = st.doc.clone();
        Self::lay_out_to_write(&mut lent, st.threads_wait_for_packs);
        if Arc::ptr_eq(&lent, &st.doc) {
            return None;
        }
        let kept = std::mem::replace(&mut st.doc, lent.clone());
        Some(LentLayout { document: st.uid, kept, lent })
    }

    /// Put back the document that [`Session::lend_layout`] replaced. An export may have kept its
    /// settings in the copy: the document takes them. A copy with any other change stays.
    fn return_layout(&mut self, layout: LentLayout) {
        let LentLayout { document, mut kept, mut lent } = layout;
        let Some(st) = self.document_mut(document) else { return };
        if !Arc::ptr_eq(&st.doc, &lent) {
            Arc::make_mut(&mut lent).export_settings = st.doc.export_settings.clone();
            if *lent != *st.doc {
                return;
            }
            Arc::make_mut(&mut kept).export_settings = st.doc.export_settings.clone();
        }
        st.doc = kept;
    }

    /// Look up the font names that `doc` still has as its file gave them
    /// ([`Document::unresolved_fonts`]) → whether there were some and the installed fonts could be
    /// looked in.
    pub(crate) fn resolve_fonts_if_read(doc: &mut Document) -> bool {
        let looks = !doc.unresolved_fonts.is_empty() && !vectorcraft_text::FontDb::global().answers_without_installed();
        if looks {
            resolve_fonts(doc);
        }
        looks
    }

    /// Look up the font names that `runs`, copied out of `doc`, still have as its file gave them
    /// ([`Document::unresolved_fonts`]). A copy does not carry the list of those names, so this waits
    /// for the installed fonts when `runs` have some.
    pub(crate) fn resolve_copied_fonts(doc: &Document, runs: &mut [TextRun]) {
        if !doc.unresolved_fonts.is_empty() {
            let _fonts = vectorcraft_text::FontWait::current().waiting().enter();
            NamedFonts::of(&doc.unresolved_fonts).resolve(runs);
        }
    }

    /// Resolve copied font names, carry their composite definitions, and refresh cached text bounds.
    pub(crate) fn resolve_clipboard_fonts(doc: &Document, mut clip: Clipboard) -> Clipboard {
        if doc.unresolved_fonts.is_empty() {
            return clip;
        }
        let _fonts = vectorcraft_text::FontWait::current().waiting().enter();
        let mut d = clip.measuring_document();
        let names = NamedFonts::of(&doc.unresolved_fonts);
        let mut found = names.resolve_in_trees(&mut d);
        // The type in brush art gets its fonts but, as in a document, no measured bounds.
        for art in clip.brushes.iter_mut().flat_map(vectorcraft_brush::Brush::art_mut) {
            let mut root = Arc::new(art.clone());
            if names.resolve_tree(&mut root, &mut ChangedMasks::default()) {
                *art = Arc::unwrap_or_clone(root);
                found = true;
            }
        }
        if !found {
            return clip;
        }
        // Measured at the coordinates `doc` allows.
        let source_canvas = clip.source_canvas;
        let mut named = Clipboard { source_canvas: doc.canvas, ..clip.with_type_of(d) };
        named.refresh_composite_fonts_from(doc);
        let measured = clipboard_in_fonts_now(&named).unwrap_or(named);
        Clipboard { source_canvas, ..measured }
    }

    /// Text layout bounds are a cache (not saved): compute them after its fonts are registered, or
    /// selection boxes and hit testing would use the rough estimate until each text is edited, and
    /// what is fitted to type's bounds (an envelope warping it) would come out differently. That
    /// holds for the type in symbol definitions, pattern tiles, graph designs and opacity masks too,
    /// not only in the layers (#1738).
    pub(crate) fn refresh_text_bounds(doc: &mut Document) -> Vec<String> {
        Self::refresh_text_bounds_after_font_load(doc, false)
    }

    /// Refresh text bounds before opening, including already measured type when fonts were loaded.
    pub(crate) fn refresh_text_bounds_after_font_load(doc: &mut Document, fonts_loaded: bool) -> Vec<String> {
        Self::measure_and_wrap_text(doc, fonts_loaded, None)
    }

    /// Measure type and resolve wrap, recording changed graph designs for clipboard placement when requested.
    pub(crate) fn measure_and_wrap_text(doc: &mut Document, fonts_loaded: bool, rewrapped_designs: Option<&mut BTreeSet<String>>) -> Vec<String> {
        // The document is not open yet: the limit set is another document's.
        let _limit = vectorcraft_doc::canvas::CoordLimit::set(doc.coord_limit());
        let before = cmd::repeater::stored_art_has_wrap(doc).then(|| doc.clone());
        let mut warnings = Self::refresh_text_bounds_keeping_wrap(doc, fonts_loaded);
        let refresh = |doc: &mut Document| cmd::textwrap::refresh_all_after_measurement(before.as_ref(), doc);
        let warning = match rewrapped_designs {
            Some(names) => cmd::textwrap::track_rewrapped_designs(doc, names, refresh),
            None => refresh(doc),
        };
        if let Some(warning) = warning {
            warnings.push(warning.into());
        }
        // With the fonts and wrap shapes settled, type that keeps its file's lines can tell which
        // composer finds them, for when an edit lays it out again.
        let mut from_file = |t: &TextObject| t.source_lines.is_some();
        each_text_in_trees(text_trees_mut(doc), &mut from_file, &mut |t| {
            if vectorcraft_text::take_source_composer(vectorcraft_text::FontDb::global(), t) {
                cmd::typecmd::refresh_bounds_for_first_frame(t);
            }
        });
        warnings
    }

    /// [`Session::refresh_text_bounds_after_font_load`] with area type left in the wrap shapes it is
    /// stored with.
    pub(crate) fn refresh_text_bounds_keeping_wrap(doc: &mut Document, fonts_loaded: bool) -> Vec<String> {
        // The document is not open yet: the limit set is another document's.
        let _limit = vectorcraft_doc::canvas::CoordLimit::set(doc.coord_limit());
        // The fonts files carried for their type draw it ([`vectorcraft_doc::FileFonts`]).
        let warnings = vectorcraft_text::FontDb::global().bind_document_file_fonts(doc);
        // Inline graphics in text take their size from their symbols' art (not saved either).
        doc.resolve_inline_art();
        let mut uncached = |t: &TextObject| t.cached_bounds.is_none();
        if fonts_loaded {
            remeasure_trees(text_trees_mut(doc));
        } else {
            each_text_in_trees(text_trees_mut(doc), &mut uncached, &mut cmd::typecmd::refresh_bounds_for_first_frame);
        }
        // The symbols' type is measured now: the inline graphics showing those symbols take their
        // art's measured size, a symbol's type before the type that shows that symbol inline.
        doc.resolve_inline_art_with(&mut cmd::typecmd::refresh_bounds_for_first_frame);
        warnings
    }

    /// Measure the type in open document `index` that `stale` picks (in its trees as
    /// [`Session::refresh_text_bounds`] walks them), as a change that is not an edit: a saved
    /// document stays saved, and its undo history keeps its documents as they are. The document is
    /// left as it is when `stale` picks nothing.
    pub(crate) fn refresh_document_text_bounds(&mut self, index: usize, mut stale: impl FnMut(&TextObject) -> bool) {
        let Some(st) = self.docs.get_mut(index) else { return };
        if !text_trees(&st.doc).any(|n| has_text_where(n, &mut stale)) {
            return;
        }
        // The document can be in the back, or no command can be under way.
        let _limit = vectorcraft_doc::canvas::CoordLimit::set(st.doc.coord_limit());
        st.change_unsaved(|doc| {
            let compared = cmd::tile_fit::has_fitted_tiles(doc) || cmd::repeater::stored_art_has_wrap(doc) || !doc.graph_designs.is_empty();
            let before = compared.then(|| doc.clone());
            let doc = Arc::make_mut(doc);
            let mut masks = ChangedMasks::default();
            for tree in text_trees_mut(doc) {
                change_text(tree, &mut masks, &mut |t| stale(t).then(|| measured_again(t)));
            }
            // Inline graphics take their size from their symbols' art, whose type may just have
            // been measured again: the text holding one whose size changed is measured again too,
            // a symbol's type before the type that shows that symbol inline.
            doc.resolve_inline_art_with(&mut cmd::typecmd::refresh_bounds_for_first_frame);
            if let Some(warning) = cmd::textwrap::refresh_all_after_measurement(before.as_deref(), doc) {
                log::warn!("{warning}");
            }
            if let Some(before) = &before {
                refit_graphs(before, doc);
                // The graphs in tiles and symbols have their new size now.
                cmd::tile_fit::follow_measuring(before, doc);
            }
        });
        if st.interaction.is_none() {
            st.history.follow_current(&st.doc);
        }
    }

    /// Lays out again the type of each open document, and of the clipboard, measured before the
    /// fonts or the Language packs last changed (Refresh Font List, or a pack installed or removed,
    /// in this session or another of the process) → whether some of it still waits, so the app looks
    /// again. It is a change that is not an edit: no undo step, and a saved document stays saved.
    /// Only what measuring changes is replaced, and live Repeater backdrops that may draw text are
    /// sampled again. A document that draws no type keeps its revision, so that work started on it
    /// goes on. Only threads with a frame that changed flow again, and after a change of the
    /// packs those with type in a language that hyphenates with one; only area type on a layer that
    /// changed takes new wrap shapes, as after an edit. A document with an interaction open (a
    /// drag, a dialog's preview, typing) waits until it ends, and every document waits while a
    /// command, a script, a plug-in call or a tool's gesture is under way. A state that comes back
    /// later (Undo, Redo, a canceled preview, leaving symbol editing) is measured once it is
    /// current. The app calls it as its frames go by, and every command calls it before it runs
    /// and once it has run ([`Session::execute`]). The active tool hears of type that changed in its document
    /// (the Type tool's caret follows the text that flowed).
    pub fn poll_fonts(&mut self) -> bool {
        self.poll_fonts_with_selection_remap(true).1
    }

    /// Whether an open document has type that may be laid out without the installed fonts, whose
    /// first scan has not ended yet ([`vectorcraft_text::FontWait::not_waiting`]).
    pub fn awaits_fonts(&self) -> bool {
        self.docs.iter().any(DocState::awaits_fonts)
    }

    /// Before the documents are written out: wait for the installed fonts when some type may be laid
    /// out without them ([`Session::awaits_fonts`]), and lay out the type measured before the fonts
    /// last changed ([`Session::poll_fonts`]). Typing that keeps the active document from it is kept
    /// first, as one undo step; under another interaction, the document on show is laid out. While a
    /// script, a plug-in call or a tool holds the documents, they stay as they are, and a copy laid out
    /// in the fonts now is written ([`Session::with_layout_now`]). An error, with the documents as they
    /// were, when the work around it is canceled while it waits.
    pub fn finish_fonts(&mut self) -> Result<()> {
        if self.awaits_fonts() {
            vectorcraft_text::FontDb::global().wait_for_installed_or_cancel()?;
        }
        self.poll_fonts();
        if self.holds_type_layout() {
            return Ok(());
        }
        if self.type_out_of_date() && cmd::typing_in_progress(self) {
            cmd::settle_interaction(self)?;
            self.poll_fonts();
        }
        if self.type_out_of_date() {
            self.measure_type_in_fonts_now(false);
        }
        Ok(())
    }

    /// [`Session::finish_fonts`], which does not wait for the installed fonts where lookups do not
    /// ([`vectorcraft_text::FontWait::not_waiting`]) → whether the active document is laid out in the
    /// fonts now, or draws no type. Work that is given the document and applies only while it keeps its
    /// revision starts once it is: until then the end of the fonts' first scan, or of what holds the
    /// type as it is ([`Session::poll_fonts`]), can give the document a new one. The call starts the
    /// scan unless something did before.
    pub fn try_finish_fonts(&mut self) -> Result<bool> {
        let loading = vectorcraft_text::FontDb::global().answers_without_installed();
        if !loading {
            self.finish_fonts()?;
        }
        let laid_out = !loading && !self.type_out_of_date();
        Ok(laid_out || self.active().is_none_or(|st| !follows_fonts(&st.doc)))
    }

    /// Whether the active document's type was measured before the fonts last changed. Laying it out
    /// again waits while something is under way in it ([`Session::poll_fonts`]).
    pub fn type_out_of_date(&self) -> bool {
        self.fonts_not_laid_out_in().is_some()
    }

    /// While the active document's type is out of date ([`Session::type_out_of_date`]): the count of
    /// font changes now. What is made of a copy laid out in the fonts now
    /// ([`Session::with_layout_now`]) is out of date once this is another.
    pub fn fonts_not_laid_out_in(&self) -> Option<u64> {
        let now = cmd::fonts::generation();
        self.active().is_some_and(|st| st.doc.type_measured.get() != now).then_some(now)
    }

    /// Whether something under way needs every document's type left as it is.
    fn holds_type_layout(&self) -> bool {
        self.depth > 0 || self.holds_interaction() || self.script_running() || self.plugin_calls_open() || self.tool_busy()
    }

    /// History restores its own selected objects. Keep the current Type frame until the
    /// history notification places its caret in the restored text. An ordinary batch that
    /// fails can still need the story range from before this poll.
    pub(super) fn poll_fonts_before_command(&mut self, id: &str, params: &Value) -> Option<HistoryFontPoll> {
        // An ordinary batch starts with the same font-poll contract as its first step.
        // Discarded previews retain their existing font polling path.
        let history_command =
            if id == "command.batch" && matches!(params.get("discard"), None | Some(Value::Null | Value::Bool(false))) && params["preview"].is_null()
            {
                params["commands"].as_array().and_then(|steps| steps.first()).and_then(|step| step["command"].as_str()).unwrap_or(id)
            } else {
                id
            };
        let restoring_history = match history_command {
            "edit.undo" => cmd::can_undo(self).is_ok(),
            "edit.redo" => cmd::can_redo(self).is_ok(),
            _ => false,
        };
        if !restoring_history {
            self.poll_fonts();
            return None;
        }
        let before = if id == "command.batch" {
            self.active().and_then(|st| cmd::font_reflow_selection(self).map(|range| HistoryFontPoll { document: st.uid, range }))
        } else {
            None
        };
        let (changed, _) = self.poll_fonts_with_selection_remap(false);
        before.filter(|_| changed)
    }

    /// The history-first batch's initial font poll survives even if its steps fail.
    pub(super) fn restore_font_selection_after_failed_history_poll(&mut self, poll: HistoryFontPoll) {
        if self.active().is_some_and(|st| st.uid == poll.document) {
            let lost = cmd::restore_font_reflow_selection(self, Some(poll.range));
            self.after_command(None);
            self.note_font_reflow_selection_loss(lost);
        }
    }

    fn poll_fonts_with_selection_remap(&mut self, remap_selection: bool) -> (bool, bool) {
        // A batch can close a document temporarily and then restore it. Once it has ended,
        // forget pending warnings for documents that really closed.
        if self.batch_stash.is_none() {
            self.font_reflow_selection_lost.retain(|uid| self.docs.iter().any(|st| st.uid == *uid));
            self.type_wrap_warnings.retain(|key, _| self.docs.iter().any(|st| document_of(st) == *key));
        }
        let (changed, waits, selection_lost) = self.poll_fonts_inner(true, remap_selection);
        self.note_font_reflow_selection_loss(selection_lost);
        (changed, waits)
    }

    fn note_font_reflow_selection_loss(&mut self, selection_lost: bool) {
        if selection_lost && let Some(uid) = self.active().map(|st| st.uid) {
            log::warn!("{}", cmd::FONT_REFLOW_SELECTION_WARNING);
            self.font_reflow_selection_lost.insert(uid);
        }
    }

    /// Runs `follow`, which keeps up with type that was just laid out again, such as the selection of its
    /// characters → its result. The revisions it gives the active document are no edit either
    /// ([`DocState::revision_but_for_type`]).
    pub(crate) fn follow_type_layout<T>(&mut self, follow: impl FnOnce(&mut Session) -> T) -> T {
        let before = self.active().map(|st| (st.uid, st.revision_but_for_type()));
        let result = follow(self);
        if let Some((uid, before)) = before
            && let Some(st) = self.active_mut().filter(|st| st.uid == uid)
        {
            st.type_revisions += st.revision_but_for_type().saturating_sub(before);
        }
        result
    }

    /// Poll the font layout and report a selection that could not follow the reflowed text, so the
    /// window's automatic polling can show the same warning as Refresh Font List.
    pub fn poll_fonts_with_warning(&mut self) -> (bool, Option<&'static str>) {
        let waits = self.poll_fonts();
        let selection_lost = self.active().map(|st| st.uid).is_some_and(|uid| self.font_reflow_selection_lost.remove(&uid));
        (waits, selection_lost.then_some(cmd::FONT_REFLOW_SELECTION_WARNING))
    }

    /// The warning, given once, that area type of the active document kept the wrap shapes it had when its
    /// type was last measured in changed fonts, for the window's status bar and the replies of commands
    /// that change the fonts.
    pub fn take_type_wrap_warning(&mut self) -> Option<&'static str> {
        let key = document_of(self.active()?);
        self.type_wrap_warnings.remove(&key)
    }

    /// [`Session::poll_fonts`] without telling the active tool → (whether the type of the
    /// active document changed, whether some document still waits).
    pub(crate) fn poll_fonts_quietly(&mut self) -> (bool, bool) {
        let (changed, waits, _) = self.poll_fonts_inner(false, false);
        (changed, waits)
    }

    fn poll_fonts_inner(&mut self, notify: bool, remap_selection: bool) -> (bool, bool, bool) {
        let now = cmd::fonts::generation();
        if self.docs.iter().all(|st| st.doc.type_measured.get() == now) && type_is_measured(&self.clipboard, now) {
            return (false, false, false);
        }
        if self.holds_type_layout() {
            return (false, true, false);
        }
        let before = remap_selection.then(|| cmd::font_reflow_selection(self)).flatten();
        let (active_changed, waits) = self.measure_type_in_fonts_now(true);
        self.follow_bookmarks();
        let selection_lost = if active_changed && notify {
            let lost = self.follow_font_reflow_selection(before);
            self.after_command(None);
            lost
        } else {
            false
        };
        (active_changed, waits, selection_lost)
    }

    /// Lay out type in the current fonts before a script reads it, keeping the Type tool's selection.
    pub(crate) fn measure_type_for_script(&mut self) {
        let before = cmd::font_reflow_selection(self);
        if self.measure_type_in_fonts_now(false).0 {
            let selection_lost = self.follow_font_reflow_selection(before);
            self.note_font_reflow_selection_loss(selection_lost);
        }
    }

    fn follow_font_reflow_selection(&mut self, before: Option<(NodeId, usize, usize)>) -> bool {
        self.notify_text_tool("text.relayout");
        cmd::restore_font_reflow_selection(self, before)
    }

    /// Measure the type of each open document measured before the fonts last changed, in the
    /// fonts now; with `wait_for_interactions`, not that of a document with an interaction open →
    /// (whether the type of the active document changed, whether some document waits). Refresh Font
    /// List measures every document at once, the one a command's interaction holds (a step of
    /// `command.batch`) included: only the document on show is measured, and the one the
    /// interaction goes back to is measured once it comes back. The clipboard's type is measured
    /// with them.
    pub(crate) fn measure_type_in_fonts_now(&mut self, wait_for_interactions: bool) -> (bool, bool) {
        let (mut active_changed, mut waits) = (false, false);
        for index in 0..self.docs.len() {
            // Read before measuring: a change made meanwhile is measured by the next call.
            let now = cmd::fonts::generation();
            let Some(st) = self.docs.get(index) else { continue };
            if st.doc.type_measured.get() == now {
                continue;
            }
            if wait_for_interactions && st.interaction.is_some() {
                waits = true;
                continue;
            }
            // A document in the back is measured in its own composite fonts, lent for the
            // measuring, as `measure_back_document` does.
            let back_fonts = (self.active != Some(index)).then(|| st.doc.composite_fonts.clone());
            let lent = back_fonts.as_ref().map(|fonts| vectorcraft_text::FontDb::global().lend_document_composite_fonts(fonts));
            let Some(st) = self.docs.get_mut(index) else { continue };
            let kept = st.doc.clone();
            match crate::guard::catch_panic(|| measure_document(st, now)) {
                Ok((changed, warning)) => {
                    active_changed |= changed && self.active == Some(index);
                    let key = document_of(st);
                    if let Some(warning) = warning {
                        self.type_wrap_warnings.insert(key, warning);
                    } else if changed && self.type_wrap_warnings.contains_key(&key) && cmd::textwrap::wrapped_now(&st.doc) {
                        // Other changed type says nothing of the shapes that the warning is about.
                        self.type_wrap_warnings.remove(&key);
                    }
                }
                Err(_) => st.measuring_failed(kept, now),
            }
            drop(lent);
        }
        self.measure_clipboard_type();
        (active_changed, waits)
    }

    /// Measure the clipboard's type measured before the fonts last changed, in the fonts now, so
    /// it pastes with the bounds the same type of an open document has. When a panic (a bug)
    /// stops that, the clipboard stays as it was, counted as measured. So does one whose objects share
    /// too large an opacity mask ([`Clipboard::check_document_masks`]): measuring copies the mask of each
    /// object.
    fn measure_clipboard_type(&mut self) {
        // Read before measuring: a change made meanwhile is measured by the next call.
        let now = cmd::fonts::generation();
        if type_is_measured(&self.clipboard, now) {
            return;
        }
        if self.clipboard.check_document_masks().is_ok()
            && let Ok(Some(measured)) = crate::guard::catch_panic(|| clipboard_in_fonts_now(&self.clipboard))
        {
            self.clipboard = measured;
        }
        self.clipboard.type_measured.set(now);
    }

    /// Register the composite fonts of open document `index`, which is in front, and measure its
    /// type not measured yet and its type set in a font of a name that a composite font of an open
    /// document or of the font database has, or had before: that type may have been laid out in
    /// another document's composite fonts (those registered while its file was read for opening).
    pub(super) fn sync_opened_composite_fonts(&mut self, index: usize) {
        let mut names = cmd::compositefonts::names_in_use(self);
        names.extend(cmd::compositefonts::sync(self));
        self.refresh_document_text_bounds(index, |t| t.cached_bounds.is_none() || sets_in_any(t, &names));
    }

    /// Add a document and make it active. Between `edit.undoGroup.begin` and `edit.undoGroup.end`,
    /// an undo group with the begun group's name opens in it: here outside a command, and after the
    /// command that adds it otherwise ([`Session::execute`]).
    pub fn add_document(&mut self, mut doc: Document, path: Option<String>) -> usize {
        // Every edit is checked against the document before it, so the first one is within the cap
        // (importers and the native reader have seen to theirs already, with a warning).
        doc.limit_depth();
        cmd::compositefonts::filter_loaded(&mut doc);
        // Importers report binding failures; programmatic additions still need owned resources.
        let _ = vectorcraft_text::FontDb::global().bind_document_file_fonts(&mut doc);
        // Inline graphics in text take their size from their symbols' art (not saved).
        doc.resolve_inline_art();
        // Ruler guides a reader left in the saved list become nodes on their layers.
        doc.guides_into_nodes();
        // Clipping paths go on top of their art, where Make Clipping Mask leaves them, whatever
        // file the document came from (after the ruler guides: they go under them).
        vectorcraft_format::put_clipping_paths(&mut doc, vectorcraft_doc::ClippingPathAt::Top);
        cmd::dimension::conform(&mut doc);
        // Type in no thread numbers its list paragraphs from 1 (an edit checks only what it changed).
        cmd::threads::restart_all_unthreaded_counts(&mut doc);
        // A plane held by Automatic Plane Positioning when the file was saved is back in its place.
        vectorcraft_tools::distort::perspective::PerspectiveGrid::end_positioning(&mut doc);
        self.reset_tool_for_doc_switch();
        let mut st = DocState::new(doc, path);
        st.history.limit = self.prefs.history_states as usize;
        st.opened_as_tab = self.prefs.open_documents_as_tabs;
        std::sync::Arc::make_mut(&mut st.action_studio).recording_paused = !self.prefs.action_studio_auto_record;
        self.docs.push(st);
        let i = self.docs.len() - 1;
        self.active = Some(i);
        self.stamp_activated(i);
        self.sync_opened_composite_fonts(i);
        self.sync_front_profiles();
        self.evaluate_plugin_art(i);
        if self.depth == 0
            && let Some(label) = self.explicit_undo_group.clone()
        {
            self.begin_named_undo_group(label);
        }
        self.plugin_events_see_new_documents();
        i
    }

    /// Replace the document in tab `index` (File → Revert): new content, cleared history and
    /// selection, saved state. The tab keeps its place, path, format, view and character settings for
    /// new type.
    /// Replacing the current document ends Draw Inside.
    pub fn replace_document(&mut self, index: usize, mut doc: Document) -> bool {
        if index >= self.docs.len() {
            return false;
        }
        doc.limit_depth();
        cmd::compositefonts::filter_loaded(&mut doc);
        doc.resolve_inline_art();
        doc.guides_into_nodes();
        vectorcraft_format::put_clipping_paths(&mut doc, vectorcraft_doc::ClippingPathAt::Top);
        cmd::dimension::conform(&mut doc);
        cmd::threads::restart_all_unthreaded_counts(&mut doc);
        vectorcraft_tools::distort::perspective::PerspectiveGrid::end_positioning(&mut doc);
        // In the back, type set in a font named like a composite font is measured again below, in
        // the document's own composite fonts, not in the front document's.
        let back = self.active != Some(index);
        if back {
            let mut names = cmd::compositefonts::names_in_use(self);
            names.extend(doc.composite_fonts.iter().map(|f| f.name.to_lowercase()));
            each_text_in_trees(text_trees_mut(&mut doc), &mut |t| t.cached_bounds.is_some() && sets_in_any(t, &names), &mut |t| {
                t.cached_bounds = None;
                t.cached_baselines.clear();
            });
        } else {
            // Pending tool work (typing, a drag) belongs to the content being thrown away.
            self.reset_tool_for_doc_switch();
        }
        cmd::repeater::last::refresh(self);
        let old = &self.docs[index];
        let mut st = DocState::new(doc, old.path.clone());
        st.history.limit = old.history.limit;
        let live = std::sync::Arc::make_mut(&mut st.action_studio);
        live.limit = old.action_studio.limit;
        live.recording_paused = old.action_studio.recording_paused;
        // Same open document (caches keyed by uid stay valid); a new revision redraws it.
        st.uid = old.uid;
        st.activated = old.activated;
        // Work started for the content being thrown away is dropped when it finishes.
        st.reverts = old.reverts + 1;
        st.opened_as_tab = old.opened_as_tab;
        st.revision = old.revision + 1;
        st.format = old.format;
        // What scripts' commands did to the document stays until the person saves it.
        st.by_script = old.by_script.clone();
        st.save_options = old.save_options.clone();
        // The remembered artboard pick follows the artboards it named when the file read back has
        // the artboards the document had at the save, in the same order and with the same ids (a
        // native file keeps them; a PDF's pages get new ids in page order); otherwise it is left
        // out.
        if old.save_artboards.is_empty() || st.doc.artboards.iter().map(|a| a.id).eq(old.save_artboards.iter().copied()) {
            st.save_artboards = old.save_artboards.clone();
        } else {
            for k in cmd::fileio::ARTBOARD_PARAMS {
                st.save_options.remove(k);
            }
        }
        st.converted = old.converted;
        st.imported_from = old.imported_from.clone();
        st.also_imported_from = old.also_imported_from.clone();
        st.import_losses = old.import_losses.clone();
        st.source_file = old.source_file.clone();
        st.own_file = old.own_file.clone();
        st.other_losses = old.other_losses.clone();
        st.view = old.view.clone();
        st.new_type_attrs.clone_from(old.chosen_new_type_attrs());
        st.layers_open = old.layers_open.clone();
        // The fonts from the files that came with the document stay in use.
        st.document_fonts = old.document_fonts.clone();
        let old = std::mem::replace(&mut self.docs[index], st);
        if let Some(stash) = &mut self.batch_stash {
            stash.keep(old);
        }
        if back {
            self.measure_back_document(index);
        } else {
            self.sync_opened_composite_fonts(index);
            self.sync_front_profiles();
            // The document in front is the same one, so settling new art does not look at its mode.
            self.paint.follow_color_mode(self.docs[index].doc.color_mode);
        }
        self.evaluate_plugin_art(index);
        true
    }

    /// Measure the type not measured yet in the open document with [`DocState::uid`] `uid` when it is
    /// in the back, as [`Session::measure_back_document`] does, so bounds read from it are the ones
    /// it has once it comes to the front. A document in front, or one with all its type measured,
    /// is left as it is. A document unchanged since it was last measured or checked here is not
    /// walked again ([`DocState::measured_in_own`]; with no composite font names kept, its coming
    /// to the front measures again what it would have measured without the check).
    pub(crate) fn measure_back_type(&mut self, uid: u64) {
        let Some(index) = self.docs.iter().position(|d| d.uid == uid) else { return };
        if self.active == Some(index) {
            return;
        }
        let st = &mut self.docs[index];
        if st.measured_in_own.as_ref().is_some_and(|(doc, _)| std::ptr::eq(doc.as_ptr(), Arc::as_ptr(&st.doc))) {
            return;
        }
        if text_trees(&st.doc).any(|n| has_text_where(n, &mut |t| t.cached_bounds.is_none())) {
            self.measure_back_document(index);
        } else {
            st.measured_in_own = Some((Arc::downgrade(&st.doc), HashSet::new()));
        }
    }

    /// Measure the type not measured yet in open document `index`, which is in the back, in its own
    /// composite fonts, lent for the measuring, so its type has the bounds it will have when the
    /// document comes to the front: type naming a composite font the document does not define is
    /// measured as in a missing font, also when the front document defines one of that name, and
    /// also when the document defines none. The front document stays the one whose composite fonts
    /// are registered. The names of the document's composite fonts its type was measured in are
    /// kept, so its coming to the front does not measure that type again.
    fn measure_back_document(&mut self, index: usize) {
        let Some(st) = self.docs.get(index) else { return };
        let fonts = st.doc.composite_fonts.clone();
        let db = vectorcraft_text::FontDb::global();
        let lent = db.lend_document_composite_fonts(&fonts);
        // A name another loan holds with a different definition is not lent: type set in it is
        // measured again when the document comes to the front.
        let own: HashSet<String> =
            fonts.iter().filter(|f| db.composite_font(&f.name).is_some_and(|have| *have == **f)).map(|f| f.name.to_lowercase()).collect();
        self.refresh_document_text_bounds(index, |t| t.cached_bounds.is_none());
        drop(lent);
        if let Some(st) = self.docs.get_mut(index) {
            st.measured_in_own = Some((Arc::downgrade(&st.doc), own));
        }
    }

    /// Close the document in tab `index` (`file.close`). Closing a tab other than the current one
    /// keeps the current document current, and its tool keeps its state: no document is switched
    /// to. Closing the current document makes the tab now at `index` current, or the last tab when
    /// it was the last one. False, changing nothing, when `index` is past the last document.
    /// Inside [`Session::keep_closed`] the document can be reopened.
    pub fn close_document(&mut self, index: usize) -> bool {
        if index >= self.docs.len() {
            return false;
        }
        let front = self.active().map(|d| d.uid).filter(|_| self.active != Some(index));
        if front.is_none() {
            self.reset_tool_for_doc_switch();
        }
        cmd::repeater::last::refresh(self);
        // Closed (saved or discarded): nothing left to recover.
        let uid = self.docs[index].uid;
        self.preflight_print_art.forget_document(uid);
        cmd::recovery::forget(self, uid);
        // In a batch, the jobs are dropped when the batch ends without an error.
        if self.batch_stash.is_none() {
            self.forget_concept_jobs(uid);
            self.font_reflow_selection_lost.remove(&uid);
            self.type_wrap_warnings.retain(|key, _| key.0 != uid);
        }
        // Fonts from the document's own files that another open document is drawn in stay with that one.
        cmd::documentfonts::hand_over(&mut self.docs, index);
        let tabs = self.docs.iter().map(|d| d.uid).collect();
        let old = self.docs.remove(index);
        if let Some(stash) = &mut self.batch_stash {
            stash.keep(old);
        } else if self.keeps_closed() {
            self.list_closed(old, tabs);
        }
        if let Some(uid) = front {
            self.active = self.docs.iter().position(|d| d.uid == uid);
            return true;
        }
        self.active = if self.docs.is_empty() { None } else { Some(index.min(self.docs.len() - 1)) };
        if let Some(i) = self.active {
            self.stamp_activated(i);
        }
        self.sync_front_composite_fonts();
        self.sync_front_profiles();
        self.resume_draw_inside();
        true
    }

    /// Move the document in tab `from` to tab `to` (a document tab dragged along the strip,
    /// `document.move`); the documents between them shift by one. The current document stays the
    /// current one, wherever it moves to, and its tool keeps its state: no document is switched to.
    /// False, changing nothing, when either index is past the last document.
    pub fn move_document(&mut self, from: usize, to: usize) -> bool {
        let n = self.docs.len();
        if from >= n || to >= n {
            return false;
        }
        if from == to {
            return true;
        }
        let active = self.active().map(|d| d.uid);
        let d = self.docs.remove(from);
        self.docs.insert(to, d);
        if let Some(uid) = active {
            self.active = self.docs.iter().position(|d| d.uid == uid);
        }
        true
    }

    /// Commands with enablement (for menus, palette, MCP `list_commands`), the installed plug-ins'
    /// commands last.
    pub fn commands(&self) -> Vec<CommandInfo> {
        command_specs().iter().chain(crate::cmd::plugin::command_specs()).map(|c| c.info(self)).collect()
    }
}

/// Whether some of type `t` is set in a font named (in any case) one of `names`, lowercased.
fn sets_in_any(t: &TextObject, names: &HashSet<String>) -> bool {
    !names.is_empty() && t.runs.iter().any(|r| names.contains(&r.style.font_family.to_lowercase()))
}

impl DocState {
    /// Go back to `kept`, the document before measuring it at count `now` panicked (a bug). It counts
    /// as measured, so that it is not tried again until the fonts or the Language packs next change.
    /// When the packs had changed, its threads flow again then.
    pub(crate) fn measuring_failed(&mut self, kept: Arc<Document>, now: u64) {
        self.threads_wait_for_packs |= measured_before_packs(&kept);
        self.doc = kept;
        self.doc.type_measured.set(now);
        self.count_type_revision();
    }

    /// Count a revision that only laid type out again ([`DocState::revision_but_for_type`]).
    fn count_type_revision(&mut self) {
        self.revision += 1;
        self.type_revisions += 1;
    }
}

/// Whether `doc` was last measured before the Language packs last changed.
fn measured_before_packs(doc: &Document) -> bool {
    doc.type_measured.get() < cmd::fonts::packs_generation()
}

/// The threads of `doc` that may break between their frames elsewhere since the Language packs
/// changed, as a frame of each: those with type in a language whose breaks a pack changes, by its
/// patterns or its exception words, when the document was measured before that change or measuring
/// it since then failed (`threads_wait`: [`DocState::threads_wait_for_packs`]). A word that moves
/// to another frame can leave every frame measuring as before.
fn threads_pack_changes_reach(doc: &Document, threads_wait: bool) -> Vec<NodeId> {
    use vectorcraft_text::hyphen::language_breaks_change_with_a_pack;
    if !threads_wait && !measured_before_packs(doc) {
        return vec![];
    }
    let reads_a_pack = |t: &TextObject| t.runs.iter().any(|r| language_breaks_change_with_a_pack(r.style.language.as_deref()));
    let frame = |thread: &Vec<NodeId>| thread.iter().copied().find(|id| cmd::threads::text_of(doc, *id).is_some_and(reads_a_pack));
    doc.text_threads.iter().filter_map(frame).collect()
}

/// Measure the type of `st`'s document in the fonts and with the Language packs now
/// ([`Session::poll_fonts`]) → whether it changed. Only the type whose measuring differs is
/// replaced, with the nodes on the way to it; when none differs and no thread flows again, the
/// document is left as it is, marked measured. The document gets a new revision when it changed and
/// when it [`follows_fonts`]. Also the warning of [`measure_type`].
fn measure_document(st: &mut DocState, now: u64) -> (bool, Option<&'static str>) {
    // Outside a command, or for a document in the back, the limit set is not this document's.
    let _limit = vectorcraft_doc::canvas::CoordLimit::set(st.doc.coord_limit());
    let (mut changed, mut warning) = (false, None);
    let threads_wait = st.threads_wait_for_packs;
    st.change_unsaved(|doc| (changed, warning) = measure_type(doc, threads_wait));
    let sampled_changed = refresh_repeaters(st, cmd::repeater::RenderInputs::Fonts).unwrap_or_else(|e| {
        log::warn!("Repeater backdrops keep their previous samples after refreshing fonts: {e}");
        false
    });
    st.threads_wait_for_packs = false;
    st.doc.type_measured.set(now);
    let changed = changed || sampled_changed;
    // The canvas redraws type that measures as it did too: a face may draw differently in the same
    // measurements.
    if changed || follows_fonts(&st.doc) {
        st.count_type_revision();
    }
    (changed, warning)
}

/// Whether a change of the fonts can change how `doc` is laid out or drawn: it has type
/// ([`has_type`]), its brushes' art or a placed document can have type
/// ([`vectorcraft_render::draws_type`]), or it has font names still as its file gave them
/// ([`Document::unresolved_fonts`]).
fn follows_fonts(doc: &Document) -> bool {
    !doc.unresolved_fonts.is_empty() || has_type(doc) || vectorcraft_render::draws_type(doc)
}

/// Whether one of `doc`'s [`text_trees`] holds type.
fn has_type(doc: &Document) -> bool {
    text_trees(doc).any(|tree| has_text_where(tree, &mut |_| true))
}

/// Measure the type of `doc` in the fonts and with the Language packs now, with the font names it
/// still has as its file gave them looked up first ([`Document::unresolved_fonts`]) → whether it
/// changed ([`measure_document`]), and the warning when area type keeps the wrap shapes it had because
/// wrapping it again takes too much work. `threads_wait` as in [`threads_pack_changes_reach`].
fn measure_type(doc: &mut Arc<Document>, threads_wait: bool) -> (bool, Option<&'static str>) {
    let resolves = !doc.unresolved_fonts.is_empty() && !vectorcraft_text::FontDb::global().answers_without_installed();
    if resolves {
        resolve_fonts(Arc::make_mut(doc));
    }
    let mut masks = ChangedMasks::default();
    let mut trees = vec![];
    for (i, tree) in text_trees(doc).enumerate() {
        let mut tree = tree.clone();
        if change_text(&mut tree, &mut masks, &mut remeasured) {
            trees.push((i, tree));
        }
    }
    // Cancel in pattern editing mode puts back the pattern's art from before editing.
    let mut original = vec![];
    for (i, art) in doc.pattern_edit.iter().filter_map(|e| e.original.as_ref()).flat_map(|p| p.art.iter()).enumerate() {
        let mut art = art.clone();
        if change_text(&mut art, &mut masks, &mut remeasured) {
            original.push((i, art));
        }
    }
    let flowing = threads_pack_changes_reach(doc, threads_wait);
    if trees.is_empty() && original.is_empty() && flowing.is_empty() {
        return (resolves, None);
    }
    let before = doc.clone();
    let d = Arc::make_mut(doc);
    let mut trees = trees.into_iter().peekable();
    for (i, tree) in text_trees_mut(d).enumerate() {
        if let Some((_, measured)) = trees.next_if(|(j, _)| *j == i) {
            *tree = measured;
        }
    }
    if let Some(p) = d.pattern_edit.as_mut().and_then(|e| e.original.as_mut()) {
        for (i, art) in original {
            if let Some(slot) = p.art.get_mut(i) {
                *slot = art;
            }
        }
    }
    // Inline graphics take their size from their symbols' art, measured above.
    d.resolve_inline_art_with(&mut cmd::typecmd::refresh_bounds_for_first_frame);
    // Area type in the art of symbols, graph designs and patterns and in opacity masks follows the
    // wrap objects measured in that art. Then the graphs fit their designs at the size these have now.
    let stored = cmd::textwrap::refresh_stored_after_measurement(&before, d);
    let (_, fitted) = cmd::graph::refit_measured_designs(&before, d, cmd::textwrap::refresh_stored_after_measurement);
    // As after an edit: area type follows its wrap objects within the limit on the wrap work, threads
    // with a frame that changed flow again, and the symbol or opacity mask being edited takes what
    // its editing layer has now.
    let layers = cmd::textwrap::refresh_layers_after_measurement(&before, d);
    let warning = stored.or(fitted).or(layers);
    if let Some(warning) = warning {
        log::warn!("{warning}");
    }
    // A thread flows again when a frame of it is another node than in `before`.
    for id in flowing {
        let _ = d.node_mut(id);
    }
    if !d.text_threads.is_empty() {
        cmd::fileio::reflow_threads_keeping_file_fonts(&before, d);
    }
    // Measuring is not an edit of the symbol: leaving with no edit still takes the entering
    // step back.
    let edited = d.symbol_edit.as_ref().map(|e| e.changed);
    let symbol_art = |d: &Document| d.symbol_edit.as_ref().and_then(|e| d.symbols.iter().find(|x| x.name == e.symbol)).map(|x| x.art.clone());
    let old_art = symbol_art(d);
    if d.symbol_edit.is_some() {
        let mut staged = d.clone();
        match cmd::symboledit::sync(&before, &mut staged, &mut cmd::textwrap::WrapRefreshBudget::new()) {
            Ok(_) => *d = staged,
            Err(e) => log::warn!("the symbol being edited keeps its type as measured before: {e}"),
        }
    }
    // When that changes the symbol (its area type took new wrap shapes), its inline graphics
    // follow it and the threads they are in flow again, as after an edit.
    if let (Some(old), Some(new)) = (&old_art, &symbol_art(d))
        && !Arc::ptr_eq(old, new)
    {
        let synced = d.clone();
        d.resolve_inline_art_with(&mut cmd::typecmd::refresh_bounds_for_first_frame);
        if !d.text_threads.is_empty() {
            cmd::fileio::reflow_threads_keeping_file_fonts(&synced, d);
        }
    }
    if let (Some(e), Some(edited)) = (d.symbol_edit.as_mut(), edited) {
        e.changed = edited;
    }
    if d.mask_edit.is_some() {
        cmd::maskedit::sync(d);
    }
    cmd::tile_fit::follow_measuring(&before, d);
    (true, warning)
}

impl DocState {
    /// Whether the document has type that may be laid out without the installed fonts, whose first
    /// scan has not ended yet ([`vectorcraft_text::FontWait::not_waiting`]).
    pub fn awaits_fonts(&self) -> bool {
        vectorcraft_text::FontDb::global().stands_in() && has_type(&self.doc)
    }
}

type FontStyles<'a> = HashMap<&'a str, OnceCell<(String, String)>>;

/// File font names and their styles, with resolutions cached on first use.
struct NamedFonts<'a>(HashMap<&'a str, FontStyles<'a>>);

impl<'a> NamedFonts<'a> {
    fn of(names: &'a BTreeSet<(String, String)>) -> Self {
        let mut fonts = HashMap::<&str, FontStyles<'_>>::new();
        for (name, style) in names {
            fonts.entry(name).or_default().insert(style, OnceCell::new());
        }
        Self(fonts)
    }

    /// The font of `run`, when it has one of the names.
    fn of_run(&self, run: &TextRun) -> Option<&OnceCell<(String, String)>> {
        self.0.get(run.style.font_family.as_str())?.get(run.style.font_style.as_str())
    }

    /// Give the `runs` that have one of the names its family and style. Shapes in them stay on the
    /// baseline of the text.
    fn resolve(&self, runs: &mut [TextRun]) {
        for run in runs {
            if let Some(font) = self.of_run(run) {
                let (family, style) = font.get_or_init(|| cmd::fileio::freehand_font(&run.style.font_family, &run.style.font_style));
                run.style.font_family.clone_from(family);
                run.style.font_style.clone_from(style);
                cmd::fileio::seat_shape(run);
            }
        }
    }

    /// Resolve the names in a tree, one of a pass with `masks`, and report whether it held any.
    fn resolve_tree(&self, tree: &mut Arc<Node>, masks: &mut ChangedMasks) -> bool {
        change_text(tree, masks, &mut |t| {
            t.runs.iter().any(|r| self.of_run(r).is_some()).then(|| {
                let mut named = t.clone();
                self.resolve(&mut named.runs);
                named
            })
        })
    }

    /// Resolve font names in the document's trees and in the original art of an edited pattern.
    fn resolve_in_trees(&self, doc: &mut Document) -> bool {
        let mut masks = ChangedMasks::default();
        let mut found = false;
        for tree in text_trees_mut(doc) {
            found |= self.resolve_tree(tree, &mut masks);
        }
        let art = doc.pattern_edit.iter_mut().filter_map(|e| e.original.as_mut()).flat_map(|p| p.art.iter_mut());
        for tree in art {
            found |= self.resolve_tree(tree, &mut masks);
        }
        found
    }

    /// Resolve font names in the document's art, including brushes stored as JSON.
    fn resolve_in(&self, doc: &mut Document) {
        if self.0.is_empty() {
            return;
        }
        self.resolve_in_trees(doc);
        if let Some(entries) = doc.unknown.get_mut(vectorcraft_brush::DOC_KEY).and_then(Value::as_array_mut) {
            for entry in entries {
                let Ok(brush) = vectorcraft_brush::Brush::from_json(entry.clone()) else { continue };
                for (key, art) in brush.art_fields() {
                    let mut root = Arc::new(art.clone());
                    if self.resolve_tree(&mut root, &mut ChangedMasks::default())
                        && let Some(raw) = entry.get_mut(key)
                        && let (Ok(before), Ok(after)) = (serde_json::to_value(art), serde_json::to_value(root))
                    {
                        write_font_changes(raw, &before, after);
                    }
                }
            }
        }
    }
}

/// Write changed font fields into the original art JSON, preserving fields the decoder skips.
fn write_font_changes(raw: &mut Value, before: &Value, after: Value) {
    if *before == after {
        return;
    }
    match (raw, before, after) {
        (Value::Object(raw), Value::Object(before), Value::Object(after)) => {
            for (key, value) in after {
                match before.get(&key) {
                    Some(old) if *old != value => write_font_changes(raw.entry(key).or_insert(Value::Null), old, value),
                    None => {
                        raw.insert(key, value);
                    }
                    _ => {}
                }
            }
        }
        (Value::Array(raw), Value::Array(before), Value::Array(after)) if raw.len() == before.len() && before.len() == after.len() => {
            for ((raw, old), new) in raw.iter_mut().zip(before).zip(after) {
                write_font_changes(raw, old, new);
            }
        }
        (raw, _, after) => *raw = after,
    }
}

/// Give the type of `doc` that still has a font name as its file gave it
/// ([`Document::unresolved_fonts`]) the family and style reading the file now would give it.
fn resolve_fonts(doc: &mut Document) {
    let names = std::mem::take(&mut doc.unresolved_fonts);
    // Seating shapes in the text reads their bounds, which a recovered document does not have yet.
    doc.resolve_inline_art();
    NamedFonts::of(&names).resolve_in(doc);
}

/// Fit the graphs of `doc` to the size that measuring the type of `before` gave their designs
/// ([`cmd::graph::refit_measured_designs`]), wrap the type in the layers around those that changed, and
/// flow the threads again whose frames that changes.
fn refit_graphs(before: &Document, doc: &mut Document) {
    if doc.graph_designs.is_empty() {
        return;
    }
    let measured = doc.clone();
    let (changed, stored) = cmd::graph::refit_measured_designs(before, doc, cmd::textwrap::refresh_stored_after_measurement);
    if !changed {
        return;
    }
    let layers = cmd::textwrap::refresh_layers_after_measurement(&measured, doc);
    if let Some(warning) = stored.or(layers) {
        log::warn!("{warning}");
    }
    if !doc.text_threads.is_empty() {
        cmd::fileio::reflow_threads_keeping_file_fonts(&measured, doc);
    }
}

/// Whether `clip` holds no type measured before the fonts changed to those of count `now`
/// ([`cmd::fonts::generation`]).
fn type_is_measured(clip: &Clipboard, now: u64) -> bool {
    clip.is_empty() || clip.type_measured.get() == now
}

/// `clip` with its type measured in the fonts now, in the clipboard's own composite fonts, as
/// [`measure_document`] measures a document's: inline graphics, text wrap and complete threads
/// follow. `None` when none of its type has been measured yet: pasting measures that.
fn clipboard_in_fonts_now(clip: &Clipboard) -> Option<Clipboard> {
    let before = clip.measuring_document();
    if !text_trees(&before).any(|n| has_text_where(n, &mut |t| t.cached_bounds.is_some())) {
        return None;
    }
    let _limit = vectorcraft_doc::canvas::CoordLimit::set(before.coord_limit().max(clip.source_canvas.coord_limit()));
    let _fonts = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&before.composite_fonts);
    let mut d = before.clone();
    let mut masks = ChangedMasks::default();
    for tree in text_trees_mut(&mut d) {
        change_text(tree, &mut masks, &mut remeasured);
    }
    d.resolve_inline_art_with(&mut cmd::typecmd::refresh_bounds_for_first_frame);
    // Symbols, graph designs, patterns and opacity masks are copied whole, with the wrap objects of
    // their area type. Area type copied with its wrap objects follows the type in them. The clipboard
    // holds objects of several layers in one, where type can lie under wrap objects of another layer:
    // then it keeps its shapes until it is pasted.
    let mut rewrapped_designs = clip.rewrapped_designs.clone();
    let (stored, objects) = cmd::textwrap::track_rewrapped_designs(&mut d, &mut rewrapped_designs, |d| {
        // The copied graphs draw their designs in the size these have now.
        let mut wrap_stored = |wrap: fn(&Document, &mut Document) -> Option<&'static str>| {
            let stored = wrap(&before, d);
            let (_, fitted) = cmd::graph::refit_measured_designs(&before, d, wrap);
            stored.or(fitted)
        };
        if cmd::textwrap::wrapped_as_stored(&before) {
            let stored = wrap_stored(cmd::textwrap::refresh_stored_after_measurement);
            (stored, cmd::textwrap::refresh_after_measurement(d))
        } else {
            (wrap_stored(cmd::textwrap::refresh_stored_alone_after_measurement), None)
        }
    });
    let warning = stored.or(objects);
    if let Some(warning) = warning {
        log::warn!("{warning}");
    }
    let mut read_warnings = clip.read_warnings.clone();
    if let Some(warning) = warning.filter(|warning| !read_warnings.iter().any(|note| note.as_str() == *warning)) {
        read_warnings.push(warning.into());
    }
    if !d.text_threads.is_empty() {
        cmd::fileio::reflow_threads_keeping_file_fonts(&before, &mut d);
    }
    cmd::tile_fit::follow_measuring(&before, &mut d);
    Some(Clipboard { rewrapped_designs, read_warnings, ..clip.with_type_of(d) })
}

/// Refresh what the Repeaters of `st`'s document store of their boundaries after `inputs` changed →
/// whether the document changed, outside edit history.
pub(super) fn refresh_repeaters(st: &mut DocState, inputs: cmd::repeater::RenderInputs) -> Result<bool> {
    let mut selection = st.selection.clone();
    let mut inline = st.inline_resolved.clone();
    let Some(sampled) = sample_repeaters(&st.doc, &mut selection, &mut inline, inputs)? else { return Ok(false) };
    st.change_unsaved(|doc| *doc = sampled);
    st.selection = selection;
    st.inline_resolved = inline;
    Ok(true)
}

/// The warning of an opened document whose Repeaters keep the letters saved for them.
const SAVED_LETTERS_KEPT: &str = "The letters that a Repeater fills could not be laid out again, so its copies fill the letters saved in the file";

/// `doc`, just read, with the letters that its Repeaters fill laid out in the fonts now, and a warning when that
/// fails and the saved letters stay.
pub(crate) fn sample_loaded_repeaters(doc: Document) -> Result<(Document, Option<&'static str>)> {
    fn holds_text_boundary(n: &Node) -> bool {
        matches!(&n.kind, NodeKind::Repeat(spec) if spec.boundary().is_some_and(|b| matches!(b.kind, NodeKind::Text(_))))
            || n.extras().mask.as_ref().is_some_and(|mask| holds_text_boundary(&mask.art))
            || n.children().is_some_and(|children| children.iter().any(|child| holds_text_boundary(child)))
    }

    let in_brushes = || vectorcraft_brush::library(&doc).iter().any(|brush| brush.art().into_iter().any(holds_text_boundary));
    if !text_trees(&doc).any(|tree| holds_text_boundary(tree)) && !in_brushes() {
        return Ok((doc, None));
    }
    let _fonts = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&doc.composite_fonts);
    let _limit = vectorcraft_doc::canvas::CoordLimit::set(doc.coord_limit());
    // A file does not hold the sizes of the symbols that type shows inline, which its letters are set around.
    let mut doc = doc;
    let read = doc.clone();
    let _ = cmd::inline::refresh(None, &read, &mut doc);
    let doc = Arc::new(doc);
    let (doc, warning) = match sample_repeaters(&doc, &mut Default::default(), &mut None, cmd::repeater::RenderInputs::Fonts) {
        Ok(Some(sampled)) => (sampled, None),
        Ok(None) => (doc, None),
        Err(EngineError::Cancelled) => return Err(EngineError::Cancelled),
        Err(e) => {
            log::warn!("Repeaters opened with their previous boundary samples: {e}");
            (doc, Some(SAVED_LETTERS_KEPT))
        }
    };
    Ok((Arc::unwrap_or_clone(doc), warning))
}

/// `doc` with what its Repeaters store of their boundaries refreshed after `inputs` changed, `None`
/// when that is as it was. Stage sampling and everything it invalidates together. `selection` and
/// `inline` are what the document's state holds of it ([`DocState::selection`]).
fn sample_repeaters(
    doc: &Arc<Document>,
    selection: &mut crate::Selection,
    inline: &mut Option<cmd::inline::Resolved>,
    inputs: cmd::repeater::RenderInputs,
) -> Result<Option<Arc<Document>>> {
    let mut sampled = doc.clone();
    let mut wrap = cmd::textwrap::WrapRefreshBudget::new();
    // A tile that fits a variant made again here can be in the art that a Repeater samples.
    for _ in 0..vectorcraft_doc::depth::MAX_DRAWN_DEPTH {
        super::edit::refresh_repeater_dependents(&mut sampled, selection, inline, doc, &HashSet::new(), &mut wrap, Some(inputs))?;
        if Arc::ptr_eq(&sampled, doc) {
            return Ok(None);
        }
        let settled = sampled.clone();
        cmd::refresh_symbol_variants(doc, &mut sampled, &mut wrap)?;
        if !cmd::tile_fit::follow_edit(&settled, &mut sampled) {
            break;
        }
    }
    if let (Some(before), Some(after)) = (&doc.symbol_edit, &mut Arc::make_mut(&mut sampled).symbol_edit) {
        after.changed = before.changed;
    }
    Ok(Some(sampled))
}

/// Measure the type in `trees` (opacity mask art included) in the fonts now. Only the type that measures
/// differently and the nodes on the way to it are copied, and an opacity mask that objects share once.
pub(crate) fn remeasure_trees<'a>(trees: impl IntoIterator<Item = &'a mut Arc<Node>>) {
    let mut masks = ChangedMasks::default();
    for tree in trees {
        change_text(tree, &mut masks, &mut remeasured);
    }
}

/// [`remeasure_trees`] for one tree → whether any of its type measured differently.
#[cfg(test)]
pub(crate) fn remeasure_tree(n: &mut Arc<Node>) -> bool {
    change_text(n, &mut ChangedMasks::default(), &mut remeasured)
}

/// `t` measured in the fonts now, `None` when it measures as it did.
fn remeasured(t: &TextObject) -> Option<TextObject> {
    let measured = measured_again(t);
    (measured != *t).then_some(measured)
}

/// A copy of `t` measured in the fonts now.
fn measured_again(t: &TextObject) -> TextObject {
    let mut measured = t.clone();
    cmd::typecmd::refresh_bounds_for_first_frame(&mut measured);
    measured
}

/// Give the type in tree `n` (opacity mask art included) what `change` makes of it, `None` for type that
/// stays → whether any changed. Only that type and the nodes on the way to it are copied. `change` gives
/// equal type the same result: it sees the type in a mask that objects share once.
fn change_text(n: &mut Arc<Node>, masks: &mut ChangedMasks, change: &mut dyn FnMut(&TextObject) -> Option<TextObject>) -> bool {
    change_nodes(n, masks, &mut |n| {
        let NodeKind::Text(t) = &n.kind else { return false };
        let Some(new) = change(t) else { return false };
        if let NodeKind::Text(t) = &mut Arc::make_mut(n).kind {
            **t = new;
        }
        true
    })
}

/// Run `act` on the type of `n` itself when `pick` picks it → whether it did.
fn edit_text(n: &mut Arc<Node>, pick: &mut dyn FnMut(&TextObject) -> bool, act: &mut dyn FnMut(&mut TextObject)) -> bool {
    if !matches!(&n.kind, NodeKind::Text(t) if pick(t)) {
        return false;
    }
    if let NodeKind::Text(t) = &mut Arc::make_mut(n).kind {
        act(t);
    }
    true
}

/// Run `change` on each object of tree `n` (opacity mask art included), which it changes alone and says
/// whether it did → whether any changed. Only those objects and the nodes on the way to them are copied.
/// `change` gives equal objects the same result: it sees the art of a mask that objects share once.
fn change_nodes(n: &mut Arc<Node>, masks: &mut ChangedMasks, change: &mut dyn FnMut(&mut Arc<Node>) -> bool) -> bool {
    let mut changed = change(n);
    let art = match n.extras().mask.as_deref() {
        Some(mask) => masks.changed(&mask.art, |art, masks| {
            let mut art = art.clone();
            change_nodes(&mut art, masks, change).then_some(art)
        }),
        None => None,
    };
    if let Some(art) = art {
        if let Some(m) = Arc::make_mut(n).extras_if_any().and_then(|e| e.mask.as_deref_mut()) {
            m.art = art;
        }
        changed = true;
    }
    let mut children = vec![];
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        let mut c = c.clone();
        if change_nodes(&mut c, masks, change) {
            children.push((i, c));
        }
    }
    if !children.is_empty() {
        if let Some(ch) = Arc::make_mut(n).children_mut() {
            for (i, c) in children {
                ch[i] = c;
            }
        }
        changed = true;
    }
    changed
}

/// The trees of `doc` that hold type: its layers, symbol definitions, graph designs and pattern
/// tiles.
pub(crate) fn text_trees(doc: &Document) -> impl Iterator<Item = &Arc<Node>> {
    let trees = doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art));
    let trees = trees.chain(doc.graph_designs.iter().map(|g| &g.art));
    trees.chain(doc.patterns.iter().flat_map(|p| p.art.iter()))
}

/// [`text_trees`], to change.
pub(crate) fn text_trees_mut(doc: &mut Document) -> impl Iterator<Item = &mut Arc<Node>> {
    let trees = doc.layers.iter_mut().chain(doc.symbols.iter_mut().map(|s| &mut s.art));
    let trees = trees.chain(doc.graph_designs.iter_mut().map(|g| &mut g.art));
    trees.chain(doc.patterns.iter_mut().flat_map(|p| p.art.iter_mut()))
}

/// Whether tree `n` (opacity mask art included) holds type that `pick` picks. `pick` gets the type in an
/// opacity mask that objects share once.
pub(crate) fn has_text_where(n: &Node, pick: &mut dyn FnMut(&TextObject) -> bool) -> bool {
    has_text_outside(n, &mut HashSet::new(), pick)
}

/// [`has_text_where`], without the type in the mask art that `searched` has. The art searched is added to it.
fn has_text_outside(n: &Node, searched: &mut HashSet<*const Node>, pick: &mut dyn FnMut(&TextObject) -> bool) -> bool {
    matches!(&n.kind, NodeKind::Text(t) if pick(t))
        || n.extras().mask.as_deref().is_some_and(|m| searched.insert(Arc::as_ptr(&m.art)) && has_text_outside(&m.art, searched, pick))
        || n.children().is_some_and(|ch| ch.iter().any(|c| has_text_outside(c, searched, pick)))
}

/// Run `act` on the type in tree `n` (opacity mask art included) that `pick` picks. Only the nodes
/// on the way to such type are copied. The type in an opacity mask that objects share is changed once.
pub(crate) fn each_text_where(n: &mut Arc<Node>, pick: &mut dyn FnMut(&TextObject) -> bool, act: &mut dyn FnMut(&mut TextObject)) {
    each_text_with(n, &mut ChangedMasks::default(), pick, act);
}

/// [`each_text_where`] for each of `trees`, whose objects go on sharing their opacity masks.
pub(crate) fn each_text_in_trees<'a>(
    trees: impl IntoIterator<Item = &'a mut Arc<Node>>,
    pick: &mut dyn FnMut(&TextObject) -> bool,
    act: &mut dyn FnMut(&mut TextObject),
) {
    let mut masks = ChangedMasks::default();
    for tree in trees {
        each_text_with(tree, &mut masks, pick, act);
    }
}

/// [`each_text_where`] for one tree of a pass over several, with `masks` for all of them.
pub(crate) fn each_text_with(
    n: &mut Arc<Node>,
    masks: &mut ChangedMasks,
    pick: &mut dyn FnMut(&TextObject) -> bool,
    act: &mut dyn FnMut(&mut TextObject),
) {
    change_nodes(n, masks, &mut |n| edit_text(n, pick, act));
}

/// [`each_text_with`] for a node that is already the caller's to change.
pub(crate) fn each_text_in(n: &mut Node, masks: &mut ChangedMasks, pick: &mut dyn FnMut(&TextObject) -> bool, act: &mut dyn FnMut(&mut TextObject)) {
    if let NodeKind::Text(t) = &mut n.kind
        && pick(t)
    {
        act(t);
    }
    let mut change = |n: &mut Arc<Node>| edit_text(n, pick, act);
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_deref_mut()) {
        let art = masks.changed(&m.art, |art, masks| {
            let mut art = art.clone();
            change_nodes(&mut art, masks, &mut change).then_some(art)
        });
        if let Some(art) = art {
            m.art = art;
        }
    }
    for c in n.children_mut().into_iter().flatten() {
        change_nodes(c, masks, &mut change);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Finding the font of type in an opacity mask that objects share, in the layers and in a pattern,
    /// makes one copy of the mask, which they all share.
    #[test]
    fn a_font_name_in_a_shared_opacity_mask_is_resolved_once_for_all_its_objects() {
        let style = vectorcraft_doc::CharStyle { font_family: "Stored-Name".into(), ..Default::default() };
        let names = BTreeSet::from([(style.font_family.clone(), style.font_style.clone())]);
        let text = TextObject::point(craft_geom::Point::ZERO, "Mask", style);
        let art = Node::new(NodeId(100), NodeKind::Text(Box::new(text)));
        let mask = vectorcraft_doc::OpacityMask::new(art, true);
        let before = mask.art.clone();
        let object = |id: u64| {
            let path = Node::path(NodeId(id), craft_geom::PathData::default(), vectorcraft_doc::Appearance::default());
            path.with_mask(Some(Box::new(mask.clone())))
        };
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        for id in 200..203 {
            d.insert(Some(layer), usize::MAX, object(id)).unwrap();
        }
        d.patterns.push(vectorcraft_doc::PatternDef::new("Marks", vec![Arc::new(object(203))]));

        assert!(NamedFonts::of(&names).resolve_in_trees(&mut d));
        let objects = d.layers[0].children().unwrap().iter().chain(&d.patterns[0].art);
        let after: Vec<&Arc<Node>> = objects.map(|n| &n.extras().mask.as_ref().unwrap().art).collect();
        assert_eq!(after.len(), 4);
        assert!(!Arc::ptr_eq(after[0], &before), "the document has a copy of the mask");
        for art in &after[1..] {
            assert!(Arc::ptr_eq(art, after[0]));
        }
    }

    /// Passes over the type of several objects change the type in an opacity mask that they share once, and
    /// they go on sharing it.
    #[test]
    fn type_in_a_shared_opacity_mask_is_laid_out_once_for_all_its_objects() {
        let text = TextObject::point(craft_geom::Point::ZERO, "Mask", Default::default());
        let mask = vectorcraft_doc::OpacityMask::new(Node::new(NodeId(100), NodeKind::Text(Box::new(text))), true);
        let masked = |id: u64| Node::group(NodeId(id), vec![]).with_mask(Some(Box::new(mask.clone())));
        let art = |n: &Node| n.extras().mask.as_deref().unwrap().art.clone();
        let measured = |n: &Node| has_text_where(n, &mut |t| t.cached_bounds.is_some());

        let mut trees = [200, 201, 202].map(|id| Arc::new(masked(id)));
        remeasure_trees(&mut trees);
        assert_eq!([0, 1, 2].map(|i| (measured(&trees[i]), Arc::ptr_eq(&art(&trees[i]), &art(&trees[0])))), [(true, true); 3]);

        let changes = std::cell::Cell::new(0);
        let mut change = |t: &mut TextObject| {
            t.cached_bounds = None;
            changes.set(changes.get() + 1);
        };
        each_text_in_trees(&mut trees, &mut |_| true, &mut change);
        assert_eq!([0, 1, 2].map(|i| (measured(&trees[i]), Arc::ptr_eq(&art(&trees[i]), &art(&trees[0])))), [(false, true); 3]);
        let (mut nodes, mut masks) = ([200, 201, 202].map(masked), ChangedMasks::default());
        for n in &mut nodes {
            each_text_in(n, &mut masks, &mut |_| true, &mut change);
        }
        assert_eq!([1, 2].map(|i| Arc::ptr_eq(&art(&nodes[i]), &art(&nodes[0]))), [true; 2]);
        assert_eq!(changes.get(), 2, "one change for each pass");
    }

    /// A search for type looks once at each of the opacity masks that objects share at 40 levels.
    #[test]
    fn type_is_searched_for_once_in_deeply_shared_masks() {
        let text = TextObject::point(craft_geom::Point::ZERO, "Mask", Default::default());
        let mut art = Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(text))));
        for id in (2..122).step_by(3) {
            let mask = vectorcraft_doc::OpacityMask { art, clip: true, invert: false, disabled: false, linked: true };
            let children = [id + 1, id + 2].map(|id| Arc::new(Node::group(NodeId(id), vec![]).with_mask(Some(Box::new(mask.clone())))));
            art = Arc::new(Node::group(NodeId(id), children.into()));
        }
        for picked in [false, true] {
            let mut asked = 0;
            let found = has_text_where(&art, &mut |_| {
                asked += 1;
                picked
            });
            assert_eq!((found, asked), (picked, 1));
        }
    }
}
