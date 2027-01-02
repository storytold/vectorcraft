use std::collections::BTreeSet;

use super::{Affine, Arc, Document, NodeId, Selection, Value};
use crate::cmd::actionstudio::StepOrigins;
use crate::cmd::relative_point::RelativePoint;
use vectorcraft_tools::meshedit::MeshPointSelection;

#[derive(Clone, Debug)]
pub(crate) struct MeshPickSnapshot {
    pub(crate) doc: Arc<Document>,
    pub(crate) picks: MeshPointSelection,
    /// The empty selection left by a preview that selects objects whole.
    pub(crate) cleared: Option<MeshPointSelection>,
}

/// Error returned when a transformation would move an on-canvas object completely outside the drawing area.
pub const OFF_DRAWING_AREA_ERR: &str = "Objects cannot be moved completely outside the drawing area";

/// Error returned when an artboard edit would move an on-canvas artboard outside the drawing area.
pub const ARTBOARD_OFF_DRAWING_AREA_ERR: &str = "Artboards cannot be moved outside the drawing area; the result would exceed the canvas";

/// The centers that [`crate::Session::box_centers`] measured, with all it measured them by.
#[derive(Clone, Debug)]
pub(crate) struct OwnCenters {
    pub(crate) doc: std::sync::Weak<Document>,
    pub(crate) ids: Vec<NodeId>,
    pub(crate) drawn: bool,
    pub(crate) measure: vectorcraft_render::effects::preview::Measure,
    pub(crate) square: bool,
    /// The [`vectorcraft_doc::stroke_geometry::trim_key`] the strokes were measured with.
    pub(crate) trim: u64,
    pub(crate) centers: Vec<(NodeId, craft_geom::Point)>,
}

/// An in-progress drag: the snapshot the previews are applied to.
#[derive(Clone, Debug)]
pub struct Interaction {
    /// Unique identity of this gesture, unchanged when its baseline is replaced.
    pub id: u64,
    pub label: String,
    pub(crate) swatch_edits: Vec<crate::swatch_state::SwatchEdit>,
    /// Identity edits already sent to subscribers, including any preview prefix needed by later commands.
    pub(crate) delivered_swatch_edits: Vec<crate::swatch_state::SwatchEdit>,
    /// The built-in effect the last preview applied or edited ([`crate::Session::edit_effect`]):
    /// the step the interaction records keeps it when `label` is the effect's name.
    pub(crate) effect: Option<&'static str>,
    /// Whether the current preview should keep its plain step label.
    pub(crate) suppress_subject: bool,
    /// The last centers measured on the baseline, which later previews of the same objects take, so a drag
    /// measures them once.
    pub(crate) own_centers: Arc<std::sync::Mutex<Option<OwnCenters>>>,
    pub doc: Arc<Document>,
    /// The selection the previews start from (shared, so a preview frame copies nothing).
    pub selection: Arc<Selection>,
    /// The baseline document and mesh picks before the first drop, for the active and lending tools respectively.
    pub(crate) mesh_picks_before_drop: [Option<MeshPickSnapshot>; 2],
    /// This preview's row snapshots, discarded on an explicit panel choice.
    pub(crate) active_appearance_item: Option<PreviewAppearanceItem>,
    /// The selected freeform point before and after the preview on show removed a point. The next preview and a cancel
    /// bring that point back, and its selection with it.
    pub(crate) preview_removed_point: Option<PreviewPointSelection>,
    /// Row at the document baseline, independent of panel actions during a preview.
    pub(crate) appearance_item_baseline: Option<crate::cmd::appearance::ActiveItem>,
    /// A command remapped the baseline rows, even if the user subsequently reselected a row.
    pub(crate) appearance_rows_changed: bool,
    /// The state right after symbol editing was entered in this interaction. The step of a batch or
    /// a plug-in run that entered is compared with it in [`crate::DocState::keep_interaction`].
    pub(crate) symbol_entered: Option<Arc<Document>>,
    /// What edits in a batch changed of the state that other commands change without an undo step
    /// ([`crate::cmd::Unrecorded`]). Such an edit records a step for it on its own (`perspective.grid.set` of `visible`),
    /// so the batch does too.
    pub(crate) edited_unrecorded: crate::cmd::UnrecordedParts,
    /// How far [`crate::DocState::rollbacks`] advanced while the preview on show was away and came back as it was, set
    /// aside for a command ([`crate::Session::put_back_interaction`]) or put back after one failed
    /// ([`crate::DocState::note_preview_put_back`]): what the preview made kept its IDs.
    pub(crate) resumed_rollbacks: u64,
    /// How often previews had been taken back ([`Interaction::taken_back`]) when the interaction was kept, or
    /// [`Interaction::NOT_KEPT`]. A file read for a layer or group that only a preview has made shares it
    /// ([`crate::cmd::place::PlaceJob`]), to tell whether that layer or group stayed.
    pub(crate) kept_rollbacks: Arc<std::sync::atomic::AtomicU64>,
    /// The baseline document's [`crate::DocState::revision`]. Replacing or editing the baseline advances it to the
    /// document's next revision. Previews and save dates keep this value.
    pub revision: u64,
    pub preview: Option<(String, Value)>,
    /// The `object.setBounds` request that the matrix in [`Interaction::preview`] was found for. On another baseline
    /// the request is applied again, since the same matrix gives art of another size other bounds.
    pub(crate) preview_request: Option<(String, Value)>,
    /// The art drawn or changed by the current stroke preview.
    pub(crate) preview_stroke_art: Option<NodeId>,
    /// Whether the stored matrix should report pixel alignment when reapplied.
    pub(crate) preview_warn_on_snap: bool,
    /// The preview is queued for release rather than already applied.
    pub(crate) preview_queued: bool,
    /// The latest preview is one of the tool's drag, applied or queued. In an interaction the drag only joined, a
    /// caller's preview can be the latest.
    pub(crate) tool_preview: bool,
    /// The drag lost all its targets. Release can still close the interaction.
    pub(crate) tool_targets_lost: bool,
    /// The drag's baseline before its first outside edit.
    pub(crate) tool_start_doc: Option<Arc<Document>>,
    /// Successful direct commands already applied, retained for replay on commit.
    /// A replacement preview discards them along with the document they changed.
    pub(crate) preview_commands: Vec<(String, Value)>,
    /// The origins that the preview's steps and then `preview_commands` gave, numbered through both: the
    /// objects can have moved by the time the commit records them in the Action Studio list.
    pub(crate) origins: StepOrigins,
    /// The watched effects that the preview and `preview_commands` replaced, which counts once the
    /// interaction is committed ([`crate::Session::watches_effect`]).
    pub(crate) replaced_effects: Vec<crate::EffectSlot>,
    /// Counts each replacement of the preview, which drops `preview_commands`.
    pub(crate) preview_run: u64,
    /// Indices of buffered screen exports that finished writing to disk.
    pub(crate) screen_exports_written: BTreeSet<usize>,
    /// A direct command changed the drawing preview's selection.
    pub(crate) preview_selection_changed: bool,
    /// The drawing preview has explicit new-art paints that automatic reselection should keep.
    pub(crate) preview_defaults_only: bool,
    /// The active tool began it (a drag): a command from outside the tool runs as a step of its
    /// own under it ([`crate::Session::outside_interaction`]). A dialog or a panel that begins an
    /// interaction runs its commands inside it.
    pub(crate) tool: bool,
    /// A dialog's live preview began it: a command from outside the dialog runs as a step of its
    /// own under it, as it does under a drag, so the next preview, OK and Cancel keep its edit
    /// (commands that read the preview, such as Copy and Export, still run inside it).
    pub dialog: bool,
    /// A dialog's live preview began this interaction and still owns it.
    /// A canvas press or the start of a tool edit cancels it, including a failed preview. A panel gesture
    /// that takes over the interaction clears it, and saves then write the drawing on show.
    pub dialog_preview: bool,
    /// A tool edit whose start or press canceled a dialog's live preview
    /// ([`crate::Session::leave_dialog_preview`]). The dialog waits for the edit to end.
    pub over_dialog_preview: bool,
    /// A tool began or joined this interaction through `Action::Begin`.
    pub(crate) tool_joined: bool,
    /// A replaced or canceled preview restores these new-art paints from before the interaction.
    pub(crate) paint: vectorcraft_tools::PaintDefaults,
    /// A preview or direct command gave `defaultsOnly: true`: every later preview and a cancel put
    /// `paint` back, whichever preview is the latest.
    pub(crate) used_defaults_only: bool,
    /// A Flood Fill Artboards preview ran: a cancel puts `paint` back and does not take the
    /// selection's appearance as the new-art paints.
    pub(crate) preserve_paint_on_cancel: bool,
    /// The preview inherited new-art paints from a selection absent at interaction start: the
    /// new-art paints from before that, which the next preview starts from.
    pub(crate) inherited_preview_paint: Option<vectorcraft_tools::PaintDefaults>,
    /// A successful preview started from `inherited_preview_paint`: the new-art paints changed
    /// during the interaction, so a cancel, or a commit after a failed preview, puts `paint` back.
    pub(crate) inherited_preview_paint_used: bool,
    /// The new-art paints before the successful previews that built on each other, with the
    /// changes made outside the previews, and the paints the last of them left. A failed preview
    /// puts back the first where a field still holds what the previews left.
    pub(crate) last_preview_paint: Option<(vectorcraft_tools::PaintDefaults, vectorcraft_tools::PaintDefaults)>,
    /// An accepted batch preview uses these final paints after changing the document color mode.
    pub(crate) preview_paint: Option<vectorcraft_tools::PaintDefaults>,
    /// Conversion of new-art paints waits until a color-mode preview is accepted.
    pub(crate) deferred_color_mode: Option<crate::cmd::colormgmt::DeferredColorMode>,
    pub(crate) color_mode_paints: Option<(vectorcraft_tools::PaintDefaults, vectorcraft_tools::PaintDefaults)>,
    /// The stroke weight of new art before the weight steps made in this interaction, and the weight they give it
    /// (`stroke.weightUp`). A command run directly or in a previewed batch gives it at once, and another preview when it
    /// is committed. The undo step keeps both.
    pub(crate) new_art_weight: Option<(f64, f64)>,
    /// A preview ran while the active tool painted with the chosen fill or stroke
    /// ([`crate::Session::tool_paints`]): the next preview and a cancel put back the new-art paints
    /// from before the interaction, whichever tool is active then.
    pub(crate) tool_paints: bool,
    /// Per-document state restored on cancel (current layer, highlighted Layers panel rows,
    /// character settings for new type, isolation).
    pub active_layer: Option<NodeId>,
    pub layer_rows: Vec<NodeId>,
    pub variables_highlight: Option<String>,
    /// [`crate::DocState::new_type_attrs`], which each preview starts from as well.
    pub new_type_attrs: Arc<serde_json::Map<String, Value>>,
    pub isolation: Option<NodeId>,
    pub(crate) isolation_changes: crate::doc_state::IsolationChanges,
    /// The perspective transform the previews make (`perspective.transform` params): Transform
    /// Again repeats it once the drag is committed.
    pub perspective_again: Option<Value>,
    /// The artboard move or copy the previews make: Transform Again repeats it once the drag is
    /// committed. None while the artboards are back where the drag began.
    pub(crate) artboards_again: Option<ArtboardsAgain>,
    /// The point Automatic Plane Positioning held when a preview drew an object on, or attached
    /// one to, the plane: the plane goes back to its place once the drag is committed, if it still
    /// holds this point. An inference made during the interaction starts a new hold and clears it.
    pub(crate) plane_placed: Option<[f64; 3]>,
    /// The Caps Lock state ([`crate::Session::caps_lock`]) before a preview changed it, which a cancel puts
    /// back. A `view.capsLock` call outside a preview keeps its state and clears this.
    pub(crate) caps_lock: Option<bool>,
    /// The last Repeater made, changed or released by a preview or a command run directly in this
    /// interaction, or else the session's last Repeater once another command in it (a scale)
    /// changed it. Its settings are available within the interaction and are remembered for the
    /// session on commit ([`crate::Prefs::repeater_last_settings`]).
    pub(crate) repeater_last: Option<crate::cmd::repeater::last::LastRepeater>,
    /// A transform or a perspective edit with `copy` keeps the copies it made of the snapshot here
    /// ([`PreviewCopies`]).
    pub(crate) copies: Option<Arc<PreviewCopies>>,
    /// Whether the last preview made a copy. One that failed, or that asked for a copy and changed
    /// nothing, made none.
    pub(crate) preview_copied: bool,
    /// Whether this interaction has shown a copy: a preview made one, and it was the last of its batch
    /// where [`crate::Session::pointer_samples`] fed one.
    pub(crate) copy_shown: bool,
    /// The bounding box of `selection` in `doc` for a move drag ([`crate::Session::move_drag_box`]).
    /// It is measured once for the starting document and again when a command or a patch replaces
    /// that document. Each step offsets it by the drag's move.
    pub(crate) move_box: std::sync::OnceLock<Option<vectorcraft_doc::OrientedBox>>,
    /// A switch to another document keeps the previews as one undo step in this one, as a panel field's scrub keeps
    /// its edits; otherwise the switch cancels the interaction, as it does a drag.
    pub keep_on_switch: bool,
    /// A Character or Paragraph panel field's gesture on the Type tool's text began it: a command from outside it runs as
    /// its own undo step and the field's preview is applied again on that command's result, and typing or a key for the
    /// active tool keeps the preview first as its own undo step.
    pub field_preview: bool,
    /// The selected gradient stop, midpoint and freeform point for the interaction's document baseline: the undo step
    /// keeps them. Rebasing onto an outside command's document also takes the marks that command left.
    pub(crate) gradient_marks: crate::cmd::gradient::GradientMarks,
    /// The gradient stop the previews show as selected ([`crate::Session::preview_stop`]), until the interaction ends.
    pub(crate) shown_stop: Option<crate::cmd::gradient::ShownStop>,
    /// The Type tool's place in threaded type after the last preview ([`crate::Session::preview_text_place`]): the frame,
    /// selection or marked range the tool held then, and its byte positions in the story without the preview.
    pub(crate) text_place: Option<(TextPlace, TextPlace)>,
    /// An edit of the Type tool's text moved its place into the document without the preview
    /// ([`crate::Session::text_place_to_baseline`]). Stores the art selection and the editing frame on show before the move.
    pub(crate) text_place_on_baseline: Option<(Selection, NodeId)>,
    /// A preview rejected with an error (e.g. moving off the drawing area): committing the
    /// interaction fails with the same error so the user is alerted, instead of silently dropping
    /// the drag.
    pub rejected: Option<String>,
}

/// A frame of type with an anchor and a caret: bytes in that frame's text, or byte positions in its story.
pub(crate) type TextPlace = (NodeId, usize, usize);

impl Interaction {
    /// [`Interaction::kept_rollbacks`] of an interaction in progress, canceled or dropped.
    pub(crate) const NOT_KEPT: u64 = u64::MAX;

    /// Notes that the interaction, taken from its document, is not kept. A rollback can bring back one that a step it
    /// takes back had kept.
    pub(crate) fn note_not_kept(&self) {
        self.kept_rollbacks.store(Self::NOT_KEPT, std::sync::atomic::Ordering::Relaxed);
    }

    /// `rollbacks`, its document's [`crate::DocState::rollbacks`], without the advances that left this interaction's
    /// preview on show as it was.
    pub(crate) fn taken_back(&self, rollbacks: u64) -> u64 {
        rollbacks.saturating_sub(self.resumed_rollbacks)
    }

    /// Sends the coordinates of the tool's preview as the canvas's (`drawn`) when the baseline that replaced the one it
    /// was made for draws an object it edits away from where it is stored. The tool gives the points the user sees, and
    /// leaves `drawn` out while both places are the same.
    pub(crate) fn keep_preview_on_canvas(&mut self) {
        if self.tool_preview {
            for (cmd, params) in self.preview.iter_mut().chain(&mut self.preview_request) {
                crate::cmd::oncanvas::mark_drawn(cmd, params, &self.doc, &self.selection);
            }
        }
    }

    /// The command and params that apply the preview again on another baseline, and whether to report pixel alignment
    /// for them. A request ([`Interaction::preview_request`]) decides that itself.
    pub(crate) fn preview_to_repeat(&self) -> Option<((String, Value), bool)> {
        let preview = self.preview.as_ref()?;
        Some(match &self.preview_request {
            Some(request) => (request.clone(), false),
            None => (preview.clone(), self.preview_warn_on_snap),
        })
    }

    /// Whether what is on show follows the active tool's drag: its preview is the latest, or the drag it began has none.
    pub(crate) fn follows_tool(&self) -> bool {
        self.tool_preview || (self.tool && self.preview.is_none())
    }

    /// Whether the preview on show is of character settings for new type.
    pub(crate) fn previews_new_type(&self) -> bool {
        self.preview.as_ref().is_some_and(|(id, _)| id == crate::cmd::newtype::ID)
    }

    /// How many times `text.newTypeStyle` ran in the interaction beside its preview. A batch is never
    /// one of these commands, as it ends the interaction first.
    fn new_type_choices(&self) -> usize {
        self.preview_commands.iter().filter(|(id, _)| id == crate::cmd::newtype::ID).count()
    }

    /// Takes out the settings for new type chosen or previewed since `start`, the start of a canceled
    /// undo group or scope → the settings to show. A preview from before `start` that is still the
    /// interaction's stays.
    pub(crate) fn cancel_new_type(&mut self, start: &NewTypeStart) -> Arc<serde_json::Map<String, Value>> {
        let open = start.open.as_ref().filter(|open| open.id == self.id);
        // A later preview drops the choices made before it.
        let same = open.filter(|open| open.run == self.preview_run);
        let kept = same.map_or(0, |open| open.choices);
        // The places of the commands stay, as `screen_exports_written` counts them.
        for (_, p) in self.preview_commands.iter_mut().filter(|(id, _)| id == crate::cmd::newtype::ID).skip(kept) {
            *p = serde_json::json!({});
        }
        let blank = |(id, p): &(String, Value)| id == crate::cmd::newtype::ID && crate::cmd::newtype::only_reads(p);
        while self.preview_commands.last().is_some_and(blank) && self.new_type_choices() > kept {
            self.preview_commands.pop();
        }
        self.new_type_attrs.clone_from(open.map_or(&start.chosen, |open| &open.before));
        if let Some(open) = same {
            return open.shown.clone();
        }
        if self.previews_new_type() {
            self.preview = None;
            // The commands that ran beside the preview move up into its place.
            for (step, _) in &mut self.origins {
                *step = step.saturating_sub(1);
            }
        }
        start.chosen.clone()
    }

    /// Keeps the `origins` that the preview's steps gave, unless the preview failed.
    pub(crate) fn note_preview_origins(&mut self, origins: StepOrigins) {
        self.origins = if self.preview.is_some() { origins } else { Vec::new() };
    }

    /// Keeps the `origin` that the last of `preview_commands` gave, by the place that command gets after
    /// the preview's own steps in the journal entry of a commit.
    pub(crate) fn note_direct_origin(&mut self, origin: Option<RelativePoint>) {
        let previewed = match &self.preview {
            None => 0,
            Some((command, params)) if command == "command.batch" => params["commands"].as_array().map_or(0, Vec::len),
            Some(_) => 1,
        };
        let step = previewed + self.preview_commands.len().saturating_sub(1);
        self.origins.extend(origin.map(|origin| (step, origin)));
    }

    pub(crate) fn clear_preview_commands(&mut self) {
        self.preview_run += 1;
        self.preview_commands.clear();
        self.origins.clear();
        self.replaced_effects.clear();
        self.screen_exports_written.clear();
        self.preview_selection_changed = false;
        self.preview_defaults_only = false;
    }

    /// Tentative new-art paints restored when this preview is canceled or its scope is rolled back.
    pub(crate) fn canceled_paint(&self, tool_paints: bool, new_art_basic: bool) -> Option<vectorcraft_tools::PaintDefaults> {
        (tool_paints
            || self.tool_paints
            || self.used_defaults_only
            || self.preserve_paint_on_cancel
            || self
                .preview
                .iter()
                .chain(&self.preview_commands)
                .any(|(id, p)| id == "command.batch" || crate::cmd::asks_defaults_only(id, p) || crate::cmd::gradient::reorders_stops(id, p))
            || self.color_mode_paints.is_some()
            || self.inherited_preview_paint.is_some()
            || self.inherited_preview_paint_used
            || (!new_art_basic && (self.preview.is_some() || !self.preview_commands.is_empty()) && self.selection.is_empty()))
        .then(|| self.paint.clone())
    }

    /// The active tool began it (a drag).
    pub fn by_tool(&self) -> bool {
        self.tool
    }
}

/// A freeform point selection ([`crate::Session::freeform_point`]) that a preview changed.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PreviewPointSelection {
    pub(crate) before: Option<(usize, crate::cmd::gradient::StopOwner)>,
    pub(crate) after: Option<(usize, crate::cmd::gradient::StopOwner)>,
}

#[derive(Clone, Debug)]
pub(crate) struct PreviewAppearanceItem {
    pub(crate) before: Option<crate::cmd::appearance::ActiveItem>,
    pub(crate) after: Option<crate::cmd::appearance::ActiveItem>,
}

/// An interaction that a command from outside the tool set aside while it runs
/// ([`crate::Session::outside_interaction`]).
#[derive(Debug)]
pub(crate) struct HeldInteraction {
    /// The [`crate::DocState::uid`] of the interaction's document.
    pub(crate) uid: u64,
    pub(crate) interaction: Interaction,
    /// The frame the Type tool edits when the command begins during a field gesture without a preview.
    pub(crate) field_editing: Option<u64>,
    /// The document and the selection on show when the command began, when a preview had changed
    /// them from the interaction's snapshot.
    pub(crate) shown: Option<(Arc<Document>, Selection)>,
    /// [`crate::DocState::rollbacks`] when the command began, before the preview was set aside.
    pub(crate) rollbacks: u64,
    /// Stamps for objects set aside with the preview, restored only with that preview.
    pub(crate) svg_source_targets: Vec<(NodeId, u64)>,
    /// The document's current layer, highlighted Layers panel rows, highlighted variable and
    /// isolation when the command began; a cancel puts back the ones it changed as it left them.
    pub(crate) state: ViewState,
    /// [`crate::DocState::new_type_attrs`] as a preview showed them when the command began.
    pub(crate) new_type_shown: Arc<serde_json::Map<String, Value>>,
    /// The row on show with `shown`, restored when an outside command preserves the baseline row.
    pub(crate) appearance_item: Option<crate::cmd::appearance::ActiveItem>,
    /// The new-art paints when the command began: a change the command makes to them stays when
    /// the interaction's next preview or a cancel puts back the paints it began with.
    pub(crate) paint: vectorcraft_tools::PaintDefaults,
    /// New art had the weight that steps of the preview gave it ([`Interaction::new_art_weight`]): the command runs with
    /// the one from before them, and the preview on show again gives it back.
    pub(crate) weight_set_aside: bool,
    /// The command's own selection steps went into the journal before it ran.
    pub(crate) journaled: bool,
    /// The journal's length before the command's selection steps and the command's own entries, or `None` once the
    /// command took entries of the interaction's document made before that out of the journal (a canceled undo group).
    pub(crate) journal_start: Option<usize>,
    /// The document had an open undo group when the command began.
    pub(crate) undo_grouped: bool,
    /// The command returned an error.
    pub(crate) refused: bool,
}

/// The character settings for new type when an undo group or scope began.
#[derive(Clone, Debug)]
pub(crate) struct NewTypeStart {
    /// Those chosen, without what the interaction in progress previewed or a command run in it chose.
    pub(crate) chosen: Arc<serde_json::Map<String, Value>>,
    /// The interaction in progress, if any.
    open: Option<NewTypeInteraction>,
}

/// The interaction in progress when an undo group or scope began ([`NewTypeStart`]).
#[derive(Clone, Debug)]
struct NewTypeInteraction {
    /// [`Interaction::id`].
    id: u64,
    /// [`Interaction::preview_run`].
    run: u64,
    /// How many of the interaction's commands had chosen settings.
    choices: usize,
    /// [`Interaction::new_type_attrs`].
    before: Arc<serde_json::Map<String, Value>>,
    /// The settings on show.
    shown: Arc<serde_json::Map<String, Value>>,
}

impl NewTypeStart {
    /// The settings of `st`, whose interaction can be `held`, set aside for the command that begins
    /// the group.
    pub(crate) fn of(st: &crate::DocState, held: Option<&HeldInteraction>) -> Self {
        // Once the command has chosen others, the preview set aside no longer shows what it would show.
        let held = held.filter(|h| h.uid == st.uid && h.state.new_type_attrs == st.new_type_attrs).map(|h| (&h.interaction, &h.new_type_shown));
        let open = st.interaction.as_ref().map(|it| (it, &st.new_type_attrs)).or(held);
        let open = open.map(|(it, shown)| (it, NewTypeInteraction::of(it, shown)));
        let chosen = match &open {
            Some((it, open)) if open.choices > 0 || it.previews_new_type() => &it.new_type_attrs,
            _ => &st.new_type_attrs,
        };
        NewTypeStart { chosen: chosen.clone(), open: open.map(|(_, open)| open) }
    }

    /// Whether interaction `it` was in progress already.
    pub(crate) fn began_in(&self, it: &Interaction) -> bool {
        self.open.as_ref().is_some_and(|open| open.id == it.id)
    }
}

impl NewTypeInteraction {
    fn of(it: &Interaction, shown: &Arc<serde_json::Map<String, Value>>) -> Self {
        NewTypeInteraction { id: it.id, run: it.preview_run, choices: it.new_type_choices(), before: it.new_type_attrs.clone(), shown: shown.clone() }
    }
}

/// The per-document state an interaction puts back when it is canceled, besides the document and
/// the selection.
#[derive(Debug, PartialEq)]
pub(crate) struct ViewState {
    pub(crate) active_layer: Option<NodeId>,
    pub(crate) layer_rows: Vec<NodeId>,
    pub(crate) variables_highlight: Option<String>,
    pub(crate) new_type_attrs: Arc<serde_json::Map<String, Value>>,
    pub(crate) isolation: Option<NodeId>,
    pub(crate) isolation_changes: crate::doc_state::IsolationChanges,
}

impl ViewState {
    pub(crate) fn of(st: &crate::DocState) -> Self {
        ViewState {
            active_layer: st.active_layer,
            layer_rows: st.layer_rows.clone(),
            variables_highlight: st.variables_highlight.clone(),
            new_type_attrs: st.new_type_attrs.clone(),
            isolation: st.isolation,
            isolation_changes: st.isolation_changes,
        }
    }

    /// Give `it` the parts of `now` that differ from `self`, the state before a command.
    pub(crate) fn rebase(&self, now: ViewState, it: &mut Interaction) {
        if now.active_layer != self.active_layer {
            it.active_layer = now.active_layer;
        }
        if now.layer_rows != self.layer_rows {
            it.layer_rows = now.layer_rows;
        }
        if now.variables_highlight != self.variables_highlight {
            it.variables_highlight = now.variables_highlight;
        }
        if now.new_type_attrs != self.new_type_attrs {
            it.new_type_attrs = now.new_type_attrs;
        }
        if now.isolation_changes != self.isolation_changes {
            it.isolation_changes = now.isolation_changes;
        }
        if now.isolation != self.isolation {
            it.isolation = now.isolation;
        }
    }

    /// Puts the settings for new type that a preview showed back on show, unless a command changed
    /// them from `self`'s. False when it did and the preview showed others, which has to run again.
    pub(crate) fn show_new_type(&self, st: &mut crate::DocState, shown: Arc<serde_json::Map<String, Value>>) -> bool {
        if st.new_type_attrs != self.new_type_attrs {
            return shown == self.new_type_attrs;
        }
        st.new_type_attrs = shown;
        true
    }
}

/// What Object → Transform → Transform Again (⌘D) repeats ([`SessionState::last_transform`]).
#[derive(Clone, Debug, PartialEq)]
pub enum LastTransform {
    /// The last transform command's matrix, and the options Transform Again passes with it.
    Matrix(Affine, Value),
    /// The last Transform Each's parameters: each object transforms about its own bounds, so the
    /// repeat runs the command on the selection of the moment rather than one matrix.
    Each(Value),
    /// The last move or copy of artboards, which is repeated on those artboards or copies.
    Artboards(Box<ArtboardsAgain>),
}

/// A move or copy of artboards that Transform Again repeats: a repeated copy copies the copies, so
/// the artboards make an evenly spaced row.
#[derive(Clone, Debug, PartialEq)]
pub struct ArtboardsAgain {
    /// The ids of the artboards that were moved, or of the copies.
    pub ids: Vec<u32>,
    /// The `artboard.move` params without the artboards, with the value each option had.
    pub params: Value,
    /// The object transform before it ([`crate::DocState::last_transform`]), which
    /// `object.transformAgain {artboards: false}` repeats.
    pub objects: Option<LastTransform>,
    /// The perspective transform before it ([`crate::DocState::last_perspective`]).
    pub perspective: Option<Value>,
}

impl ArtboardsAgain {
    /// The repeat of an artboard move with `params` that left the artboards `ids` in `st`. `in_batch`: a step of a
    /// batch made the move ([`crate::DocState::transform_to_repeat`]).
    pub(crate) fn new(st: &crate::DocState, in_batch: bool, ids: Vec<u32>, params: Value) -> Self {
        let (last, perspective) = st.transform_to_repeat(in_batch);
        let (objects, before) = match last {
            Some(LastTransform::Artboards(again)) => (again.objects.clone(), again.perspective.clone()),
            last => (last.cloned(), None),
        };
        Self { ids, params, objects, perspective: perspective.cloned().or(before) }
    }
}

/// This holds the copies that a transform or a perspective edit with `copy` made of an
/// interaction's snapshot ([`cmd::object::preview_copies`]; `persp_edit` and `plane_move` in
/// `cmd::distortcmds`). A later transform or perspective edit with `copy` of the same objects,
/// while the document is still that snapshot, starts from `doc` and transforms only the copies.
#[derive(Debug)]
pub(crate) struct PreviewCopies {
    /// The copies were made from this snapshot.
    pub(crate) from: Arc<Document>,
    /// The transform or perspective edit copied these objects.
    pub(crate) roots: Vec<NodeId>,
    /// Each copy is directly below its original, not above it.
    pub(crate) below: bool,
    /// This is `from` with the copies added, untransformed.
    pub(crate) doc: Arc<Document>,
    /// This is the selection after copying, with the copies selected.
    pub(crate) selection: Selection,
    /// These are the copies' ids, in the order of `roots`.
    pub(crate) ids: Vec<NodeId>,
}

/// An open undo group ([`Session::begin_undo_group`]): the edits made in it are one undo step.
#[derive(Clone, Debug)]
pub struct UndoGroup {
    /// What tells the group from a later one in the same document.
    pub(crate) id: Arc<()>,
    /// A scope ([`Session::begin_undo_scope`]) or a command opened it for its own edits. A cancel of it leaves the last
    /// color and the recent colors of a batch as they are.
    pub(crate) own_step: bool,
    /// The new-art paints from before the group's first command.
    pub(crate) paint: vectorcraft_tools::PaintDefaults,
    /// The selected gradient stop, midpoint and freeform point when the group began.
    pub(crate) gradient_marks: crate::cmd::gradient::GradientMarks,
    /// The document snapshot in the group's current undo step, while that step is on Undo.
    pub(crate) first: Option<Arc<Document>>,
    /// The redo steps cleared by the group's latest undo step, which a joined scope can restore.
    pub(crate) redo: Vec<crate::HistoryEntry>,
    /// The earlier cleared redo steps that remain valid if the group is canceled.
    pub(crate) earlier_redo: Vec<crate::HistoryEntry>,
    /// The symbol editing return when the group began, which a canceled group puts back.
    pub(crate) symbol_edit_return: crate::cmd::symboledit::Return,
    /// The saved Reselect layer target cleared by an edit in this group.
    pub(crate) undone_target: Option<NodeId>,
    pub(crate) reselect_changed: bool,
    /// The numbers of the journal entries made in the group's document while it was open: a canceled
    /// group drops them. An entry that changed the active document has the index of the document it
    /// left active, and a canceled group turns it into that change.
    pub(crate) journal: Vec<(usize, Option<usize>)>,
    /// For each `command.batch` entry in `journal`, the steps of its `commands` that belong to the
    /// group (by number), each with the index of the document it left active when it changed the
    /// active document: a canceled group drops those steps and keeps the batch's other ones.
    pub(crate) steps: Vec<BatchSteps>,
    /// The journal entries and batch steps in which Undo or Redo moved through steps outside the group,
    /// by entry number. A canceled group keeps them. A canceled scope that puts back the document of
    /// the group's own step drops its own, as they ended where they began.
    pub(crate) history_moves: Vec<HistoryMove>,
    /// The open scopes that joined the group, outermost first ([`UndoScope::joined`]).
    pub(crate) joined_scopes: Vec<JoinedScope>,
    /// What each Undo or Redo of a step outside the group left while one of `joined_scopes` was open,
    /// in order. The last of those scopes to end empties it.
    pub(crate) moved_states: Vec<MovedState>,
    /// The undo step's name; else the first edit's.
    pub(crate) label: Option<String>,
    /// The first edit that a batch step made in the group: it names the group's undo step when the group has no `label`
    /// and began in that batch.
    pub(crate) first_edit: Option<FirstEdit>,
    /// The isolated object when the group began: a canceled group isolates it again when the
    /// group's edits removed it or ended isolation ([`crate::DocState::restore_isolation`]).
    pub(crate) isolation: Option<NodeId>,
    pub(crate) isolation_changes: crate::doc_state::IsolationChanges,
    /// What Transform Again repeated when the group began, updated by Undo or Redo of a step outside
    /// the group. Cancellation restores it when it drops the group's journal entries, matching journal
    /// playback.
    pub(crate) transform_again: crate::history::RepeatBaseline,
    /// The character settings for new type when the group began, which a cancel puts back.
    pub(crate) new_type: NewTypeStart,
}

/// What names an undo step after an edit ([`UndoGroup::first_edit`]).
#[derive(Clone, Debug)]
pub(crate) struct FirstEdit {
    pub(crate) label: String,
    /// The template and the name in `label` ([`crate::HistoryEntry::named`]).
    pub(crate) named: Option<crate::NamedStep>,
    /// The effect that the edit applied or changed ([`crate::HistoryEntry::effect`]).
    pub(crate) effect: Option<&'static str>,
}

/// An Undo or Redo of a step outside the open undo group ([`UndoGroup::history_moves`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct HistoryMove {
    /// The number of its journal entry.
    pub(crate) entry: usize,
    /// The index of the document the entry left active, when it changed the active document.
    pub(crate) switched: Option<usize>,
    /// Its step in a `command.batch` entry.
    pub(crate) step: Option<usize>,
}

/// What an Undo or Redo of a step outside the open undo group left ([`UndoGroup::moved_states`]).
#[derive(Clone, Debug)]
pub(crate) struct MovedState {
    /// Whether it was an Undo.
    pub(crate) undone: bool,
    pub(crate) selection: Selection,
}

/// An open scope that joined an undo group ([`UndoGroup::joined_scopes`]).
#[derive(Clone, Debug)]
pub(crate) struct JoinedScope {
    /// [`UndoScope::id`].
    pub(crate) id: Arc<()>,
    /// The number of the scope's first journal entry, moved down when a canceled group or scope of
    /// another document takes out entries before it.
    pub(crate) journal: usize,
    /// The state that also changes without an undo step, from when the scope began, moved on by each
    /// Undo and Redo of a step outside the group: what playback reaches without the scope's own changes.
    pub(crate) kept: crate::cmd::Unrecorded,
}

/// A `command.batch` journal entry's number and the steps of it that belong to an undo group
/// ([`UndoGroup::steps`]).
pub(crate) type BatchSteps = (usize, Vec<(usize, BatchUndoStep)>);

#[derive(Clone, Copy, Debug)]
pub(crate) enum BatchUndoStep {
    Command(Option<usize>),
    Selection,
}

/// What a running `command.batch` keeps for its steps, for paint inheritance and remembered paints, or for an error to
/// bring back ([`Session::batch_stash`]).
#[derive(Debug, Default)]
pub(crate) struct BatchStash {
    /// A step since the last paint note (or batch start) neither chose nor kept the defaults.
    pub(crate) ordinary: bool,
    /// A character edit is keeping these paints until a successful step runs without noting paints.
    pub(crate) characters_edited: bool,
    /// The current step noted a new-art paint choice or kept it during a character edit.
    pub(crate) noted: bool,
    pub(crate) chosen: Option<Option<crate::cmd::newart::NewArtSource>>,
    /// The documents open when it started ([`crate::DocState::uid`]).
    pub(crate) open: Vec<u64>,
    /// The documents of `open` that its steps closed or replaced (Revert).
    pub(crate) docs: Vec<crate::DocState>,
    /// The documents of `open` that library items were opened in and that had no file of their own when it started
    /// ([`crate::cmd::library::Libraries::opened`]).
    pub(crate) item_docs: Vec<u64>,
    /// The documents, by [`crate::DocState::uid`], whose undo histories it holds ([`crate::History::hold`]) until it
    /// joins the undo steps it made into one.
    pub(crate) held: Vec<u64>,
    /// The new art on locked artboards that was selected in the documents of `open` when it started
    /// ([`Selection::new_art`]), by [`crate::DocState::uid`] and [`crate::DocState::reverts`]: a step that puts the
    /// selection back can keep it editable, until a Revert replaces the document.
    pub(crate) new_art: std::collections::HashMap<(u64, u64), Arc<std::collections::HashSet<NodeId>>>,
    /// The journal as it was before the first `edit.undoGroup.end {cancel: true}` step that took entries out of it.
    /// `None` until then, so other batches copy nothing.
    pub(crate) journal: Option<crate::Journal>,
    /// The undo groups that its steps canceled and whose journal entries went ([`UndoGroup::id`]), each with whether the
    /// cancel put back the selection from before the group.
    pub(crate) canceled_groups: Vec<(Arc<()>, bool)>,
    /// Each of its `standalonePaints` steps updates the last color, the last gradient and the recent colors as it ends.
    /// Otherwise only the last paint of the batch does, as it ends.
    pub(crate) remembers_each_paint: bool,
    /// The current step started in a document with an open undo group, whose cancel takes back the paints that the step
    /// applies ([`crate::cmd::paint::groups_paints`]).
    pub(crate) step_in_group: bool,
    /// The last color, the last gradient, the recent colors and the paint that waits for them, without the paints of the
    /// open undo groups. A canceled group puts it back. `None` while no group is open.
    pub(crate) paints_outside_groups: Option<crate::cmd::paint::PaintMemory>,
}

impl BatchStash {
    /// The stash of a batch that starts with `docs` open.
    pub(crate) fn of(docs: &[crate::DocState]) -> Self {
        let new_art =
            docs.iter().filter(|st| !st.selection.new_art.is_empty()).map(|st| ((st.uid, st.reverts), st.selection.new_art.clone())).collect();
        Self { open: docs.iter().map(|st| st.uid).collect(), new_art, ..Self::default() }
    }

    /// Keeps `st`, which a step closed or replaced. An error does not bring back a document the batch opened itself, so
    /// that one is let go: an `action.batch` step can open and close thousands of files.
    pub(crate) fn keep(&mut self, st: crate::DocState) {
        if self.open.contains(&st.uid) {
            self.docs.push(st);
        }
    }

    /// Adds what a batch that ran as a step of this one kept. What its last step noted of the paint defaults is what
    /// the step of this one noted.
    pub(crate) fn include(&mut self, step: Self) {
        self.noted = step.noted;
        self.characters_edited = step.characters_edited;
        if step.chosen.is_some() {
            self.chosen = step.chosen;
        }
        for st in step.docs {
            self.keep(st);
        }
        if self.journal.is_none() {
            self.journal = step.journal;
        }
        self.canceled_groups.extend(step.canceled_groups);
        self.paints_outside_groups = step.paints_outside_groups;
    }

    /// Whether canceling the undo group `id` put back the selection from before it. `None` when no step canceled the
    /// group, or when the journal kept its entries.
    pub(crate) fn canceled_group(&self, id: &Arc<()>) -> Option<bool> {
        self.canceled_groups.iter().find(|(group, _)| Arc::ptr_eq(group, id)).map(|&(_, restored)| restored)
    }
}

/// One undo step begun with [`Session::begin_undo_scope`], which [`Session::end_undo_scope`] ends.
#[derive(Clone, Debug)]
pub struct UndoScope {
    /// The document ([`DocState::uid`]).
    pub(crate) uid: u64,
    /// What tells the scope from the others that joined its undo group ([`JoinedScope::id`]), or the
    /// group the scope opened from a later one ([`UndoGroup::id`]).
    pub(crate) id: Arc<()>,
    /// The group's [`UndoGroup::joined_scopes`] when the scope began.
    pub(crate) outer_scopes: Vec<JoinedScope>,
    /// The character settings for new type when the scope began, which canceling it puts back.
    pub(crate) new_type: NewTypeStart,
    /// The active Appearance row when the scope began.
    pub(crate) appearance_item: Option<crate::cmd::appearance::ActiveItem>,
    /// [`Session::appearance_item_writes`] when the scope began, if the interaction in progress had moved that row. A
    /// canceled joined scope keeps what the interaction changed by then, so the row goes back to where it was moved
    /// unless one was chosen since.
    pub(crate) preview_moved_row: Option<u64>,
    /// Enclosing step metadata, restored when a joined scope is canceled.
    pub(crate) row_metadata: Option<(Option<Option<crate::cmd::appearance::ActiveItem>>, bool)>,
    pub(crate) row_remaps: u64,
    /// The newest step's [`crate::HistoryEntry::edited_after_entry`] when the scope began, restored when a
    /// joined scope is canceled.
    pub(crate) edited_after_entry: bool,
    /// The journal's length when the scope began. [`JoinedScope::journal`] follows it in a joined scope.
    pub(crate) journal: usize,
    /// Number of identity edits already committed in a joined group.
    pub(crate) swatch_edits: usize,
    /// When the document's undo group was open already: the document, its selection and the document
    /// that the group's undo step keeps, as they were when the scope began; `None` when the scope
    /// opened the group.
    pub(crate) joined: Option<(Arc<Document>, Selection, Option<Arc<Document>>)>,
    /// The symbol editing return when the scope began, which canceling a joined scope puts back.
    pub(crate) symbol_edit_return: crate::cmd::symboledit::Return,
    /// The isolated object when the scope began: canceling a joined scope isolates it again when
    /// the scope's edits removed it or ended isolation.
    pub(crate) isolation: Option<NodeId>,
    pub(crate) isolation_changes: crate::doc_state::IsolationChanges,
    /// The new-art colors and the group's color-mode history metadata at the scope's start.
    /// Only used when cancelling a joined scope that converted those colors.
    pub(crate) paint: vectorcraft_tools::PaintDefaults,
    pub(crate) color_mode_paints: Option<(vectorcraft_tools::PaintDefaults, vectorcraft_tools::PaintDefaults)>,
    /// The objects the group's step named at the scope's start ([`crate::HistoryEntry::subject`]),
    /// restored when a joined scope is canceled.
    pub(crate) subject: Option<(&'static str, crate::history::StepSubject, crate::history::Acted)>,
    /// What Transform Again repeated when the scope began: a canceled scope whose journal entries go
    /// puts it back, moved on by the Undos and Redos the journal keeps.
    pub(crate) transform_again: crate::history::RepeatBaseline,
    /// The joined group's own baseline ([`UndoGroup::transform_again`]) when the scope began.
    pub(crate) group_transform_again: Option<crate::history::RepeatBaseline>,
    /// The length of the joined group's [`UndoGroup::moved_states`] when the scope began.
    pub(crate) moved_states: usize,
    /// The selection of each step on Undo when the scope joined a group whose step was the newest one,
    /// else none: an Undo and Redo in the scope changes it.
    pub(crate) step_selections: Vec<Arc<Selection>>,
    /// The rest of the paint state when the scope began, which [`Session::end_undo_scope_dropping_unchanged`]
    /// compares.
    pub(crate) remembered_paints: RememberedPaints,
}

/// The session's paint state besides [`crate::Session::paint`].
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RememberedPaints {
    pub(crate) fill_active: bool,
    pub(crate) last_solid: vectorcraft_color::Color,
    pub(crate) last_gradient: vectorcraft_color::GradientPaint,
    pub(crate) recent_colors: Vec<vectorcraft_color::Color>,
    pub(crate) pending_paint: Option<vectorcraft_color::Paint>,
    /// The selected gradient stop, midpoint and freeform point.
    pub(crate) gradient_marks: crate::cmd::gradient::GradientMarks,
}
