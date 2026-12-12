use super::{Affine, Arc, Document, NodeId, Selection, Value};

/// An in-progress drag: the snapshot the previews are applied to.
#[derive(Clone, Debug)]
pub struct Interaction {
    pub label: String,
    /// The number the session gave the interaction as it began ([`crate::Session::begin_interaction`]):
    /// a command that changes its snapshot (a grid view change) still runs inside it.
    pub(crate) serial: u64,
    /// The built-in effect the last preview applied or edited ([`crate::Session::edit_effect`]):
    /// the step the interaction records keeps it when `label` is the effect's name.
    pub(crate) effect: Option<&'static str>,
    pub doc: Arc<Document>,
    /// The selection the previews start from (shared, so a preview frame copies nothing).
    pub selection: Arc<Selection>,
    pub(crate) active_appearance_item: Option<PreviewAppearanceItem>,
    /// The baseline document's [`crate::DocState::revision`]. Previews keep this value; replacing or changing the
    /// baseline advances it to the document's next revision.
    pub revision: u64,
    pub preview: Option<(String, Value)>,
    /// The active tool began it (a drag): a command from outside the tool runs as a step of its
    /// own under it ([`crate::Session::outside_interaction`]). A dialog or a panel that begins an
    /// interaction runs its commands inside it.
    pub(crate) tool: bool,
    /// A dialog's live preview began it: a command from outside the dialog runs as a step of its
    /// own under it, as it does under a drag, so the next preview, OK and Cancel keep its edit
    /// (a `file.*` command still runs inside it).
    pub dialog: bool,
    /// A tool began or joined this interaction through `Action::Begin`.
    pub(crate) tool_joined: bool,
    /// A replaced or canceled preview restores these new-art paints from before the interaction.
    pub(crate) paint: vectorcraft_tools::PaintDefaults,
    /// A preview of the interaction gave `defaultsOnly: true`: every later preview and a cancel put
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
    /// A preview ran while the active tool painted with the chosen fill or stroke
    /// ([`crate::Session::tool_paints`]): the next preview and a cancel put back the new-art paints
    /// from before the interaction, whichever tool is active then.
    pub(crate) tool_paints: bool,
    /// Per-document state restored on cancel (current layer, highlighted Layers panel rows,
    /// isolation).
    pub active_layer: Option<NodeId>,
    pub layer_rows: Vec<NodeId>,
    pub variables_highlight: Option<String>,
    pub isolation: Option<NodeId>,
    /// The perspective transform the previews make (`perspective.transform` params): Transform
    /// Again repeats it once the drag is committed.
    pub perspective_again: Option<Value>,
    /// The point held by Automatic Plane Positioning when a command in the interaction last drew an
    /// object on, or attached one to, the plane; a change of the held point clears it. Committing
    /// releases the plane if it still holds this point.
    pub(crate) plane_placed: Option<[f64; 3]>,
    /// Grid view fields changed by preview commands that leave the snapshot alone.
    pub(crate) grid_view: GridViewChanges,
    /// A transform or a perspective edit with `copy` keeps the copies it made of the snapshot here
    /// ([`PreviewCopies`]).
    pub(crate) copies: Option<Arc<PreviewCopies>>,
    /// The bounding box of `selection` in `doc`, measured once for a move drag
    /// ([`crate::Session::move_drag_box`]): each step offsets it by the drag's move.
    pub(crate) move_box: std::sync::OnceLock<Option<vectorcraft_doc::OrientedBox>>,
    /// A switch to another document keeps the previews as one undo step in this one, as a panel field's scrub keeps
    /// its edits; otherwise the switch cancels the interaction, as it does a drag.
    pub keep_on_switch: bool,
    /// The selected gradient stop, midpoint and freeform point for the interaction's document baseline: the undo step
    /// keeps them. Rebasing onto an outside command's document also takes the marks that command left.
    pub(crate) gradient_marks: crate::cmd::gradient::GradientMarks,
    /// The gradient stop the previews show as selected ([`crate::Session::preview_stop`]), until the interaction ends.
    pub(crate) shown_stop: Option<crate::cmd::gradient::ShownStop>,
    /// The journal entries of the top-level commands that ran inside the interaction since its
    /// latest preview (a selection an automation client made while a panel previews), the latest
    /// first. A commit journals them after the preview, as they acted on what it showed. The next
    /// preview and a cancel take back what they did to the documents, and journal them so that a
    /// replay does the same ([`crate::Session::preview`]).
    pub(crate) inside_steps: Option<Arc<InsideStep>>,
    /// The new-art paints before the first command in `inside_steps`: the paints those commands
    /// changed stay when a commit, the next preview or a cancel puts back other paints.
    pub(crate) inside_paint: Option<vectorcraft_tools::PaintDefaults>,
    /// The inside-paint baseline converted with the parked preview, used only when merging paints at commit.
    pub(crate) preview_inside_paint: Option<vectorcraft_tools::PaintDefaults>,
}

/// The latest values a preview wrote to grid view fields without an undo step.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct GridViewChanges {
    pub(crate) visible: Option<bool>,
    pub(crate) plane: Option<vectorcraft_tools::distort::perspective::Plane>,
    pub(crate) inferred: Option<Option<[f64; 3]>>,
    pub(crate) locked: Option<bool>,
    pub(crate) lock_station: Option<bool>,
    pub(crate) snap: Option<bool>,
    pub(crate) rulers: Option<bool>,
}

impl GridViewChanges {
    pub(crate) fn is_empty(self) -> bool {
        self.visible.is_none()
            && self.plane.is_none()
            && self.inferred.is_none()
            && self.locked.is_none()
            && self.lock_station.is_none()
            && self.snap.is_none()
            && self.rulers.is_none()
    }
}

/// A command that ran inside an interaction, linked to the ones that ran before it, so a copy of
/// the interaction shares them ([`Interaction::inside_steps`]).
#[derive(Debug)]
pub(crate) struct InsideStep {
    pub(crate) id: String,
    pub(crate) params: Value,
    pub(crate) before: Option<Arc<InsideStep>>,
}

impl InsideStep {
    /// The steps from the first to `last`.
    pub(crate) fn in_order(last: Option<&Arc<InsideStep>>) -> Vec<(String, Value)> {
        let mut steps = Vec::new();
        let mut at = last;
        while let Some(step) = at {
            steps.push((step.id.clone(), step.params.clone()));
            at = step.before.as_ref();
        }
        steps.reverse();
        steps
    }
}

impl Drop for InsideStep {
    /// Drops the steps before this one one at a time, so a long list does not use the stack.
    fn drop(&mut self) {
        let mut next = self.before.take();
        while let Some(step) = next {
            next = Arc::try_unwrap(step).ok().and_then(|mut s| s.before.take());
        }
    }
}

impl Interaction {
    /// The active tool began it (a drag).
    pub fn by_tool(&self) -> bool {
        self.tool
    }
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
    /// The document and the selection on show when the command began, when a preview had changed
    /// them from the interaction's snapshot.
    pub(crate) shown: Option<(Arc<Document>, Selection)>,
    /// The document's current layer, highlighted Layers panel rows, highlighted variable and
    /// isolation when the command began; a cancel puts back the ones it changed as it left them.
    pub(crate) state: ViewState,
    /// The new-art paints when the command began: a change the command makes to them stays when
    /// the interaction's next preview or a cancel puts back the paints it began with.
    pub(crate) paint: vectorcraft_tools::PaintDefaults,
    /// The command's own selection steps went into the journal before it ran.
    pub(crate) journaled: bool,
    /// The journal position before the outside command's selection and command entries.
    pub(crate) journal_start: usize,
    /// The command returned an error.
    pub(crate) refused: bool,
}

/// The per-document state an interaction puts back when it is canceled, besides the document and
/// the selection.
#[derive(Debug, PartialEq)]
pub(crate) struct ViewState {
    pub(crate) active_layer: Option<NodeId>,
    pub(crate) layer_rows: Vec<NodeId>,
    pub(crate) variables_highlight: Option<String>,
    pub(crate) isolation: Option<NodeId>,
}

impl ViewState {
    pub(crate) fn of(st: &crate::DocState) -> Self {
        ViewState {
            active_layer: st.active_layer,
            layer_rows: st.layer_rows.clone(),
            variables_highlight: st.variables_highlight.clone(),
            isolation: st.isolation,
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
        if now.isolation != self.isolation {
            it.isolation = now.isolation;
        }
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
}

/// This holds the copies that a transform or a perspective edit with `copy` made of an
/// interaction's snapshot ([`cmd::object::apply_transform`]; `persp_edit` and `plane_move` in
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
    /// Whether the journal records boundaries that recreate this group.
    pub(crate) replayable: bool,
    /// The new-art paints from before the group's first command.
    pub(crate) paint: vectorcraft_tools::PaintDefaults,
    /// The selected gradient stop, midpoint and freeform point when the group began.
    pub(crate) gradient_marks: crate::cmd::gradient::GradientMarks,
    /// The document before the group's first edit, as the undo step that edit recorded keeps it.
    pub(crate) first: Option<Arc<Document>>,
    /// The numbers of the journal entries made in the group's document while it was open: a canceled
    /// group drops them. An entry that changed the active document has the index of the document it
    /// left active, and a canceled group turns it into that change.
    pub(crate) journal: Vec<(usize, Option<usize>)>,
    /// For each `command.batch` entry in `journal`, the steps of its `commands` that belong to the
    /// group (by number), each with the index of the document it left active when it changed the
    /// active document: a canceled group drops those steps and keeps the batch's other ones.
    pub(crate) steps: Vec<BatchSteps>,
    /// The undo step's name; else the first edit's.
    pub(crate) label: Option<String>,
    /// The isolated object when the group began: a canceled group isolates it again when the
    /// group's edits removed it ([`crate::DocState::restore_isolation`]).
    pub(crate) isolation: Option<NodeId>,
}

/// A `command.batch` journal entry's number and the steps of it that belong to an undo group, each
/// with the index of the document it left active when it changed the active document
/// ([`UndoGroup::steps`]).
pub(crate) type BatchSteps = (usize, Vec<(usize, Option<usize>)>);

/// One undo step begun with [`Session::begin_undo_scope`], which [`Session::end_undo_scope`] ends.
#[derive(Clone, Debug)]
pub struct UndoScope {
    /// The document ([`DocState::uid`]).
    pub(crate) uid: u64,
    /// The journal's length when the scope began.
    pub(crate) journal: usize,
    /// When the document's undo group was open already: the document, its selection and the document
    /// that the group's undo step keeps, as they were when the scope began; `None` when the scope
    /// opened the group.
    pub(crate) joined: Option<(Arc<Document>, Selection, Option<Arc<Document>>)>,
    /// The isolated object when the scope began: canceling a joined scope isolates it again when
    /// the scope's edits removed it.
    pub(crate) isolation: Option<NodeId>,
    /// The new-art colors and the group's color-mode history metadata at the scope's start.
    /// Only used when cancelling a joined scope that converted those colors.
    pub(crate) paint: vectorcraft_tools::PaintDefaults,
    pub(crate) color_mode_paints: Option<(vectorcraft_tools::PaintDefaults, vectorcraft_tools::PaintDefaults)>,
}
