use std::collections::{BTreeMap, HashSet};

use vectorcraft_doc::{Node, NodeKind, RepeatSpec};

use super::{Arc, Document, NodeId, Selection};

#[cfg(test)]
thread_local! {
    /// Tests: how many undo steps were copied on this thread.
    pub(crate) static ENTRY_CLONES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Gives new art painted with `paint` the stroke weight `to` a step moves it to, while it has the weight `from` on the
/// other side of the step: a weight chosen since stays. Returns whether new art had `from`.
pub(crate) fn turn_new_art_weight(paint: &mut vectorcraft_tools::PaintDefaults, from: f64, to: f64) -> bool {
    let turns = (paint.stroke_width - from).abs() < 1e-9;
    if turns {
        paint.stroke_width = to;
    }
    turns
}

/// One undo step.
#[derive(Debug)]
pub struct HistoryEntry {
    /// Whether this redo step reapplies an edit from the open undo group.
    pub(crate) group_redo: bool,
    pub label: String,
    /// Forward identity edits committed by this step, shared by Undo and Redo.
    pub(crate) swatch_edits: Vec<crate::swatch_state::SwatchEdit>,
    /// Identity stamps for SVG Source objects this step restores after Undo frees their numeric IDs.
    pub(crate) svg_source_targets: Vec<(NodeId, u64)>,
    /// The Action Studio entries that made type this redo step brings back ([`vectorcraft_doc::ActionStudio::note_undone`]).
    pub(crate) studio_makers: Vec<u64>,
    /// The document as it was. It keeps no lookup cache ([`Document::drop_lookup_cache`]): a
    /// table per step would add up, and undoing builds it again once.
    pub doc: Arc<Document>,
    /// The selection as it was, shared with the neighbouring steps that have the same one.
    pub selection: Arc<Selection>,
    /// Roughly the memory this step keeps of its own: the unshared document data
    /// ([`Document::retained_bytes`]) plus owned paint snapshots and identity edits.
    pub bytes: usize,
    /// The same the other way round: what that next state keeps that `doc` doesn't share. Undoing
    /// (redoing) this step makes a step that keeps the next state: this is its `bytes`.
    next_bytes: usize,
    /// Which document the figures were taken against (its address): the next state.
    next: usize,
    /// Whether the next state was in symbol editing, even if its document has since changed.
    next_symbol_editing: bool,
    /// Whether the step entered symbol editing and also holds an edit made after that which stays in the document
    /// when the mode is left ([`crate::DocState::note_edit_after_entry`]). Leaving then keeps the step.
    pub(crate) edited_after_entry: bool,
    /// The original serial of this step, preserved across Undo, Redo, and recosting.
    origin: u64,
    /// The template and name `label` was made from ([`Session::edit_named`]).
    pub(crate) named: Option<NamedStep>,
    /// The built-in effect the step applied or edited, when the step is named after it
    /// ([`Session::edit_effect`]).
    pub(crate) effect: Option<&'static str>,
    /// The step name, its objects, and how the step acted on them ([`step_subject`]).
    pub(crate) subject: Option<(&'static str, StepSubject, Acted)>,
    /// A number no other step takes ([`History::step`]).
    serial: u64,
    /// Original and changed new-art paints, only for steps that change them: a document color mode
    /// change, and a pattern Cancel, Delete or rename that clears or renames a pattern paint.
    pub(crate) color_mode_paints: Option<(vectorcraft_tools::PaintDefaults, vectorcraft_tools::PaintDefaults)>,
    /// The stroke weight of new art before and after the step, for one that stepped it along with the selection's
    /// (`stroke.weightUp`): undo and redo put it back while new art still has the weight of the side they leave.
    pub(crate) new_art_weight: Option<(f64, f64)>,
    /// Owned new-art snapshots and identity edits included in both directional estimates.
    metadata_bytes: usize,
    /// The state that changes without an undo step as the next state had it: undo and redo compare
    /// it with `doc` to tell what the step changed.
    pub(crate) unrecorded: Arc<crate::cmd::Unrecorded>,
    /// What edits in the batch that made the step changed of that state, which record a step for it on their own
    /// ([`crate::Interaction::edited_unrecorded`]).
    pub(crate) edited_unrecorded: crate::cmd::UnrecordedParts,
    /// The selected gradient stop, midpoint diamond and freeform point as they were, put back with `doc`; `None` for a
    /// step that keeps them as they are when it is undone or redone.
    pub(crate) gradient_marks: Option<crate::cmd::gradient::GradientMarks>,
    /// Active Appearance row restored with this step; the outer `None` leaves session state alone.
    /// Subject IDs share their immutable allocation with the panel and neighboring snapshots.
    pub(crate) appearance_item: Option<Option<crate::cmd::appearance::ActiveItem>>,
    /// The step remapped rows; ordinary paint edits leave gradient-mark restoration in charge.
    pub(crate) appearance_item_changed: bool,
    /// Row edits accumulated by an open group, so a scope can distinguish its own remaps.
    pub(crate) appearance_item_remaps: u64,
    /// What Transform Again repeated on this step's `doc` side: put back by Undo and Redo while
    /// General › Transform Again Follows Undo History is on.
    pub(crate) transform_again: TransformAgain,
    /// The redo steps that this step cleared while the history is held ([`History::clear_redo`]). They go forward from
    /// `doc`, and a batch that joins the step away puts them back ([`History::put_back_redo`]). None of them keeps
    /// steps of its own here.
    pub(crate) cleared_redo: Option<Arc<Vec<HistoryEntry>>>,
}

/// The [`crate::LastTransform::Matrix`] option that holds the `[dx, dy]` the selected ruler guides
/// move by when it is not the matrix's own move (a nudge along a turned Constrain Angle).
pub(crate) const GUIDE_STEP: &str = "guideStep";

/// The [`crate::LastTransform::Matrix`] option that says a move took points of neighboring shapes along
/// (an entry of its `with` has `select` false), so that Transform Again does too.
pub(crate) const NEIGHBORS: &str = "neighbors";

/// With [`NEIGHBORS`], the option that says those points were found in Outline view (`outline` in the entry), which
/// shows points that clipping masks hide in the other views, so that Transform Again finds them in the same way.
pub(crate) const NEIGHBORS_IN_OUTLINE: &str = "neighborsInOutline";

/// What Object › Transform › Transform Again repeats ([`crate::DocState::last_transform`] and
/// [`crate::DocState::last_perspective`]) on one side of an undo step. Steps with the same repeat
/// share one snapshot.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct TransformAgain(Option<Arc<RepeatSnapshot>>);

#[derive(Debug, PartialEq)]
struct RepeatSnapshot {
    transform: Option<crate::LastTransform>,
    perspective: Option<serde_json::Value>,
}

impl TransformAgain {
    /// What Transform Again repeated at the current undo history state. Use the saved value
    /// ([`crate::DocState::history_transform_again`]) when present, otherwise use the live value.
    pub(crate) fn at(st: &mut crate::DocState) -> Self {
        st.history_transform_again.clone().unwrap_or_else(|| st.live_transform_again())
    }

    /// Capture the live repeat, reusing the cached allocation while the values match.
    pub(crate) fn capture(&self, transform: &Option<crate::LastTransform>, perspective: &Option<serde_json::Value>) -> Self {
        if transform.is_none() && perspective.is_none() {
            return Self::default();
        }
        if self.0.as_ref().is_some_and(|saved| saved.transform == *transform && saved.perspective == *perspective) {
            return self.clone();
        }
        Self(Some(Arc::new(RepeatSnapshot { transform: transform.clone(), perspective: perspective.clone() })))
    }

    /// Whether `self` and `other` are the same snapshot, not only equal ones.
    #[cfg(test)]
    pub(crate) fn shares_with(&self, other: &Self) -> bool {
        matches!((&self.0, &other.0), (Some(a), Some(b)) if Arc::ptr_eq(a, b))
    }

    /// Update the live repeat state. A plain transform replaces both values, and a perspective
    /// transform alone leaves the plain transform intact. When the edit adds or extends a history
    /// step, that state now repeats the new transform. Otherwise, also when the edit left the document
    /// as it was, keep its previous repeat value.
    pub(crate) fn record(st: &mut crate::DocState, edited: bool, transform: Option<crate::LastTransform>, perspective: Option<serde_json::Value>) {
        let edited = edited && st.unchanged_step.is_none();
        st.history_transform_again = (!edited).then(|| Self::at(st));
        if transform.is_some() {
            st.last_transform = transform;
        }
        st.last_perspective = perspective;
        st.batch_transform_again = None;
    }

    /// Whether a transform that a command made in `st` is kept for Transform Again when the command ends
    /// ([`TransformAgain::record_step`]). A drag's or a dialog's preview keeps its own when it is committed.
    pub(crate) fn keeps_step(st: &crate::DocState, in_batch: bool) -> bool {
        in_batch || st.interaction.is_none()
    }

    /// [`TransformAgain::record`] for a command that [`TransformAgain::keeps_step`] is true for. The transform of a
    /// batch's step (`in_batch`) is kept apart, for the later steps of that batch or action: Transform Again after the
    /// batch repeats what it did before it.
    pub(crate) fn record_step(
        st: &mut crate::DocState,
        in_batch: bool,
        edited: bool,
        transform: Option<crate::LastTransform>,
        perspective: Option<serde_json::Value>,
    ) {
        if st.interaction.is_none() {
            Self::record(st, edited, transform, perspective);
        } else if in_batch {
            let transform = transform.or_else(|| st.transform_to_repeat(true).0.cloned());
            st.batch_transform_again = Some(Self(Some(Arc::new(RepeatSnapshot { transform, perspective }))));
        }
    }

    /// The transform and the perspective transform kept.
    pub(crate) fn parts(&self) -> (Option<&crate::LastTransform>, Option<&serde_json::Value>) {
        self.0.as_ref().map_or((None, None), |saved| (saved.transform.as_ref(), saved.perspective.as_ref()))
    }

    /// `st` goes to a history state at which Transform Again repeated this. With `follow`
    /// (General › Transform Again Follows Undo History) on, Transform Again repeats it from now on;
    /// off, Transform Again repeats what it did, and `st` keeps this for the steps it records next.
    pub(crate) fn go_to(self, st: &mut crate::DocState, follow: bool) {
        if follow {
            match &self.0 {
                Some(saved) => {
                    if st.last_transform != saved.transform {
                        st.last_transform.clone_from(&saved.transform);
                    }
                    if st.last_perspective != saved.perspective {
                        st.last_perspective.clone_from(&saved.perspective);
                    }
                }
                None => {
                    st.last_transform = None;
                    st.last_perspective = None;
                }
            }
            st.cache_transform_again(self);
            st.history_transform_again = None;
            st.batch_transform_again = None;
        } else {
            st.history_transform_again = Some(self);
        }
    }
}

/// What Transform Again repeats once the journal drops the entries of a canceled undo group or scope:
/// the values from when the group or scope began, moved on by each Undo or Redo of a step outside the
/// group, whose entry the journal keeps.
#[derive(Clone, Debug)]
pub(crate) struct RepeatBaseline {
    /// What Transform Again repeats.
    live: TransformAgain,
    /// The history state's own value ([`crate::DocState::history_transform_again`]).
    history: Option<TransformAgain>,
    /// How many times a step outside the group was undone or redone in the group.
    moves: usize,
    /// The last of `moves` that followed the history and so changed `live`.
    live_move: usize,
}

impl RepeatBaseline {
    /// What Transform Again repeats now in `st`, with the moves its open undo group has counted.
    pub(crate) fn capture(st: &mut crate::DocState) -> Self {
        let (moves, live_move) = st.undo_group.as_ref().map_or((0, 0), |g| (g.transform_again.moves, g.transform_again.live_move));
        RepeatBaseline { live: st.live_transform_again(), history: st.history_transform_again.clone(), moves, live_move }
    }

    /// Count an Undo or Redo of a step outside the group. `live` is what Transform Again repeats after
    /// one that follows the history, and `history` is the new state's own value.
    pub(crate) fn moved(&mut self, live: Option<TransformAgain>, history: Option<TransformAgain>) {
        self.moves += 1;
        if let Some(live) = live {
            self.live = live;
            self.live_move = self.moves;
        }
        self.history = history;
    }

    /// Whether a step outside the group was undone or redone between this baseline and `later`, one
    /// of the same group.
    pub(crate) fn moved_by(&self, later: &Self) -> bool {
        later.moves > self.moves
    }

    /// This baseline moved on by the Undos and Redos that the group counted after it, up to `group`.
    pub(crate) fn followed_by(self, group: &Self) -> Self {
        RepeatBaseline {
            live: if group.live_move > self.moves { group.live.clone() } else { self.live },
            history: if self.moves < group.moves { group.history.clone() } else { self.history },
            moves: group.moves,
            live_move: group.live_move,
        }
    }

    /// Transform Again and the history state repeat what this baseline holds, whether or not General ›
    /// Transform Again Follows Undo History is on.
    pub(crate) fn restore(self, st: &mut crate::DocState) {
        self.live.go_to(st, true);
        st.history_transform_again = self.history;
    }
}

impl Clone for HistoryEntry {
    fn clone(&self) -> Self {
        #[cfg(test)]
        ENTRY_CLONES.with(|n| n.set(n.get() + 1));
        HistoryEntry {
            group_redo: self.group_redo,
            label: self.label.clone(),
            swatch_edits: self.swatch_edits.clone(),
            svg_source_targets: self.svg_source_targets.clone(),
            studio_makers: self.studio_makers.clone(),
            doc: self.doc.clone(),
            selection: self.selection.clone(),
            bytes: self.bytes,
            next_bytes: self.next_bytes,
            next: self.next,
            next_symbol_editing: self.next_symbol_editing,
            edited_after_entry: self.edited_after_entry,
            origin: self.origin,
            named: self.named.clone(),
            effect: self.effect,
            subject: self.subject.clone(),
            serial: self.serial,
            color_mode_paints: self.color_mode_paints.clone(),
            new_art_weight: self.new_art_weight,
            metadata_bytes: self.metadata_bytes,
            unrecorded: self.unrecorded.clone(),
            edited_unrecorded: self.edited_unrecorded,
            gradient_marks: self.gradient_marks,
            appearance_item: self.appearance_item.clone(),
            appearance_item_changed: self.appearance_item_changed,
            appearance_item_remaps: self.appearance_item_remaps,
            transform_again: self.transform_again.clone(),
            cleared_redo: self.cleared_redo.clone(),
        }
    }
}

/// The next [`HistoryEntry::serial`]: 1 for the first step made, so 0 never names a step.
pub(crate) fn next_serial() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// How a batch began, for the undo step it leaves in each document ([`crate::DocState::join_batch_steps`]).
pub(crate) struct BatchBegan<'a> {
    /// The documents that were open, as they were.
    pub(crate) docs: &'a [crate::DocState],
    /// The selected gradient stop, midpoint diamond and freeform point.
    pub(crate) gradient_marks: crate::cmd::gradient::GradientMarks,
    /// The active Appearance row.
    pub(crate) appearance_item: &'a Option<crate::cmd::appearance::ActiveItem>,
}

impl HistoryEntry {
    /// Leaves out of [`HistoryEntry::unrecorded`] what a command that records no step took back after this step: `later` is
    /// that state after the command, and a part of it that is as before this step counts as one that the step did not
    /// change.
    pub(crate) fn settle_unrecorded(&mut self, later: &crate::cmd::Unrecorded) {
        let settled = self.unrecorded.settled(&crate::cmd::Unrecorded::of(&self.doc), later);
        if settled != *self.unrecorded {
            self.unrecorded = Arc::new(settled);
        }
    }

    /// Joins `later`, the undo step right after this one, into this step. The caller then estimates the memory of the
    /// joined step ([`HistoryEntry::recost_paints`], [`HistoryEntry::recost`]).
    pub(crate) fn join(&mut self, later: Self) {
        let between = crate::cmd::Unrecorded::of(&later.doc);
        self.settle_unrecorded(&between);
        self.unrecorded = Arc::new(self.unrecorded.moved(&between, &later.unrecorded));
        self.edited_unrecorded = self.edited_unrecorded.and(later.edited_unrecorded);
        self.swatch_edits.extend(later.swatch_edits);
        // Undo and Redo of a step with both take the weight from the paints, so each side of them has the weight of its
        // side of the joined step.
        if let Some(mut paints) = later.color_mode_paints {
            match &mut self.color_mode_paints {
                Some((_, after)) => *after = paints.1,
                slot => {
                    if let Some((before, after)) = self.new_art_weight {
                        turn_new_art_weight(&mut paints.0, after, before);
                    }
                    *slot = Some(paints);
                }
            }
        } else if let (Some((_, paint)), Some((before, after))) = (&mut self.color_mode_paints, later.new_art_weight) {
            turn_new_art_weight(paint, before, after);
        }
        if let Some(weight) = later.new_art_weight {
            match &mut self.new_art_weight {
                Some((_, after)) => *after = weight.1,
                slot => *slot = Some(weight),
            }
        }
        if self.appearance_item.is_none() {
            self.appearance_item = later.appearance_item;
        }
        self.appearance_item_changed |= later.appearance_item_changed;
        self.appearance_item_remaps = self.appearance_item_remaps.saturating_add(later.appearance_item_remaps);
    }

    /// Estimates the step with `next` as its next document and gives it a new serial.
    pub(crate) fn recost(&mut self, next: &Document) {
        let (before, after) = self.doc.retained_bytes_each(next);
        self.bytes = before.saturating_add(self.metadata_bytes);
        self.next_bytes = after.saturating_add(self.metadata_bytes);
        self.next = std::ptr::from_ref(next) as usize;
        self.next_symbol_editing = next.symbol_edit.is_some();
        self.serial = next_serial();
    }
}

/// The name of the undo step that applies or edits built-in effect `id`: its menu label without
/// the ellipsis. `None` for an id no built-in effect has.
pub(crate) fn effect_step_label(id: &str) -> Option<&'static str> {
    vectorcraft_render::effects::built_in_effect(id).map(|(_, label)| label.trim_end_matches('…'))
}

/// A step name made by filling the `{name}` placeholder of a template with a name
/// ([`Session::edit_named`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedStep {
    /// The English template, with one `{name}` placeholder (`Apply {name}`).
    pub template: &'static str,
    /// The name in the placeholder, as the document holds it (a style's name).
    pub name: String,
    /// The name is one VectorCraft gives (`[Normal Character Style]`), not one the user typed.
    pub built_in: bool,
}

impl NamedStep {
    /// The step name: the template with the name in its placeholder.
    pub fn label(&self) -> String {
        self.template.replace("{name}", &self.name)
    }
}

/// The objects a step acted on, as its name in History and Edit › Undo and Redo says them
/// ([`HistoryEntry::subject`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepSubject {
    /// One object: its name as the Layers panel holds it, or its kind (`Rectangle`).
    One {
        /// The object's name, at most [`SUBJECT_NAME_CHARS`] characters, else its kind.
        name: String,
        /// `name` is the object's kind, which VectorCraft gives, not a name the user typed.
        built_in: bool,
    },
    /// Two or more objects, by count.
    Many(usize),
}

/// The most characters of an object's own name a step name shows; a longer name ends in `…`.
pub const SUBJECT_NAME_CHARS: usize = 32;

impl StepSubject {
    /// The English step name for step `step` acting on these objects: `Nudge Rectangle`,
    /// `Move “Logo”`, `Move 3 Objects`.
    pub fn label(&self, step: &str) -> String {
        match self {
            StepSubject::One { name, built_in: true } => format!("{step} {name}"),
            StepSubject::One { name, built_in: false } => format!("{step} “{name}”"),
            StepSubject::Many(n) => format!("{step} {n} Objects"),
        }
    }
}

/// Where the objects a step names are found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Acted {
    /// Selected before the step, and changed by it.
    Changed,
    /// Selected before the step, and gone after it.
    Removed,
    /// Selected after the step, and made by it.
    Added,
}

/// The step names that also name the objects they acted on, and where those objects are.
const SUBJECT_STEPS: [(&str, Acted); 17] = [
    ("Nudge", Acted::Changed),
    ("Move", Acted::Changed),
    ("Transform", Acted::Changed),
    ("Rotate", Acted::Changed),
    ("Scale", Acted::Changed),
    ("Reflect", Acted::Changed),
    ("Shear", Acted::Changed),
    ("Fill Color", Acted::Changed),
    ("Stroke Color", Acted::Changed),
    ("Clear", Acted::Removed),
    ("Copy", Acted::Added),
    ("Duplicate", Acted::Added),
    ("Paste", Acted::Added),
    ("Paste in Front", Acted::Added),
    ("Paste in Back", Acted::Added),
    ("Paste in Place", Acted::Added),
    ("Paste on All Artboards", Acted::Added),
];

/// Whether the step names objects it added.
pub(crate) fn names_added_objects(label: &str) -> bool {
    SUBJECT_STEPS.contains(&(label, Acted::Added))
}

/// The most selected objects whose step is checked for [`step_subject`]: a step on more is named
/// by its label alone, so that a large selection costs no lookups.
pub(crate) const SUBJECT_CHECK_LIMIT: usize = 16;

/// The objects step `label` acted on, with the step name they were found for, when the step is
/// one of [`SUBJECT_STEPS`] and acted on whole selected objects: each object selected before a
/// step that changes or removes art was changed or removed by it, and each object selected after a
/// step that adds art is new and the selection covers all added nodes. A change step can also name
/// newly selected copies when the originals are untouched. A container counts as changed when its
/// own fields differ or every member changed.
/// Returns `None` for other steps, steps that add artboards, partial-object selections, selections
/// that include both a container and its descendant, and selections of more than
/// [`SUBJECT_CHECK_LIMIT`] objects.
pub(crate) fn step_subject(
    label: &str,
    before: &Document,
    before_sel: &Selection,
    after: &Document,
    after_sel: &Selection,
) -> Option<(&'static str, StepSubject, Acted)> {
    if after.artboards.len() > before.artboards.len() {
        return None;
    }
    let &(step, mut acted) = SUBJECT_STEPS.iter().find(|(s, _)| *s == label)?;
    let mut sel = match acted {
        Acted::Added => after_sel,
        Acted::Changed | Acted::Removed => before_sel,
    };
    let path_doc = if matches!(acted, Acted::Removed) { before } else { after };
    // Fresh IDs establish that the copies are new without searching for them in the old tree.
    let copy_candidate =
        matches!(acted, Acted::Changed) && valid_subject_selection(after_sel) && after_sel.objects.iter().all(|id| id.0 >= before.peek_next_id());
    let mut paths = subject_paths(sel, |id| path_doc.index_path(id))?;
    let mut shown = None;
    if let Acted::Removed = acted {
        for (&id, path) in sel.objects.iter().zip(&paths) {
            if !removed(before, after, path, id) {
                return None;
            }
            shown = before.node_at(path);
        }
    } else {
        let mut was = before_nodes(before, &sel.objects, &paths);
        if copy_candidate {
            // Shared originals establish that no member of a selected container changed either.
            if !paths.iter().zip(&was).all(|(p, was)| matches!((*was, after.node_at(p)), (Some(a), Some(b)) if std::ptr::eq(a, b))) {
                return None;
            }
            acted = Acted::Added;
            sel = after_sel;
            paths = subject_paths(sel, |id| after.index_path(id))?;
            was = before_nodes(before, &sel.objects, &paths);
        }
        let mut added_nodes = 0;
        for (path, was) in paths.iter().zip(was) {
            let now = after.node_at(path)?;
            let fits = match acted {
                Acted::Added => was.is_none(),
                _ => was.is_some_and(|was| changed(was, now)),
            };
            if !fits {
                return None;
            }
            if acted == Acted::Added {
                added_nodes += subtree_node_count(now);
            }
            shown = Some(now);
        }
        if acted == Acted::Added && after.peek_next_id().checked_sub(before.peek_next_id()) != Some(added_nodes) {
            return None;
        }
    }
    let subject = match sel.objects.len() {
        1 => {
            let node = shown?;
            match node.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
                Some(name) if name.chars().count() > SUBJECT_NAME_CHARS => {
                    StepSubject::One { name: format!("{}…", name.chars().take(SUBJECT_NAME_CHARS - 1).collect::<String>()), built_in: false }
                }
                Some(name) => StepSubject::One { name: name.to_string(), built_in: false },
                None => StepSubject::One { name: node.kind_label().to_string(), built_in: true },
            }
        }
        n => StepSubject::Many(n),
    };
    Some((step, subject, acted))
}

/// Count the nodes given fresh IDs when a subtree is copied, including its opacity masks.
fn subtree_node_count(node: &Node) -> u64 {
    let mut count = 0;
    node.walk(&mut |n| {
        count += 1;
        if let Some(mask) = &n.extras().mask {
            count += subtree_node_count(&mask.art);
        }
    });
    count
}

/// Whether the selection contains a bounded number of whole objects.
fn valid_subject_selection(sel: &Selection) -> bool {
    !sel.objects.is_empty() && sel.objects.len() <= SUBJECT_CHECK_LIMIT && !has_partial_picks(sel)
}

/// Paths to the selected objects when none contains another selected object.
fn subject_paths(sel: &Selection, index_path: impl FnMut(NodeId) -> Option<Vec<usize>>) -> Option<Vec<Vec<usize>>> {
    if !valid_subject_selection(sel) {
        return None;
    }
    let paths: Vec<_> = sel.objects.iter().copied().map(index_path).collect::<Option<_>>()?;
    for (i, path) in paths.iter().enumerate() {
        if paths[..i].iter().any(|other| path.starts_with(other) || other.starts_with(path)) {
            return None;
        }
    }
    Some(paths)
}

/// Whether the object `id`, which `before` holds at `path`, is gone after the step: the group or
/// layer that held it is gone, or no longer holds it. The holder is looked up rather than the
/// object, since a lookup table finds an object that is gone only by walking the whole tree. A
/// layer (a path one long) is never counted as removed.
fn removed(before: &Document, after: &Document, path: &[usize], id: NodeId) -> bool {
    let Some((_, parent)) = path.split_last() else { return false };
    if parent.is_empty() {
        return false;
    }
    let Some(parent) = before.node_at(parent) else { return false };
    after.node(parent.id).is_none_or(|p| !p.children().is_some_and(|members| members.iter().any(|m| m.id == id)))
}

/// Whether the selection includes picks that a whole-object subject would not describe.
pub(crate) fn has_partial_picks(sel: &Selection) -> bool {
    !sel.anchors.is_empty()
        || !sel.segments.is_empty()
        || sel.symbol_part.is_some()
        || sel.on_path_member.is_some()
        || !sel.type_paths.is_empty()
        || !sel.guides.is_empty()
        || !sel.slices.is_empty()
}

/// Whether a node's own fields changed, or every member of a container changed in place.
fn changed(a: &Node, b: &Node) -> bool {
    if std::ptr::eq(a, b) || a.id != b.id {
        return false;
    }
    match (a.children(), b.children()) {
        // Comparing two masks can walk their art even when the snapshots share it.
        (None, None) => (a.extras().mask.is_none() || b.extras().mask.is_none()) && a != b,
        (Some(was), Some(now)) => {
            container_fields_changed(a, b) || (!was.is_empty() && was.len() == now.len() && was.iter().zip(now).all(|(x, y)| changed(x, y)))
        }
        _ => true,
    }
}

/// Whether extras can be compared without comparing two pieces of detached artwork.
fn can_compare_extras(a: &Node, b: &Node) -> bool {
    let (a, b) = (a.extras(), b.extras());
    (a.mask.is_none() || b.mask.is_none()) && (a.mounted_live_source.is_none() || b.mounted_live_source.is_none())
}

/// Whether a container's fields other than its members changed.
fn container_fields_changed(a: &Node, b: &Node) -> bool {
    let Node { id: _, name, visible, locked, opacity, blend, isolate, knockout, knockout_shape, appearance, kind, bbox_angle, extras } = a;
    if *name != b.name
        || *visible != b.visible
        || *locked != b.locked
        || *opacity != b.opacity
        || *blend != b.blend
        || *isolate != b.isolate
        || *knockout != b.knockout
        || *knockout_shape != b.knockout_shape
        || *appearance != b.appearance
        || *bbox_angle != b.bbox_angle
        || (can_compare_extras(a, b) && *extras != b.extras)
    {
        return true;
    }
    match (kind, &b.kind) {
        (
            NodeKind::Layer { color, template, printable, children: _, clip, preview, dim_images, dim_all_art },
            NodeKind::Layer { color: c, template: t, printable: p, children: _, clip: cl, preview: pr, dim_images: d, dim_all_art: da },
        ) => (color, template, printable, clip, preview, dim_images, dim_all_art) != (c, t, p, cl, pr, d, da),
        (NodeKind::Group { children: _, clip: a }, NodeKind::Group { children: _, clip: b }) => a != b,
        (NodeKind::Compound { children: _, rule: a }, NodeKind::Compound { children: _, rule: b }) => a != b,
        (NodeKind::Blend { children: _, spec: a }, NodeKind::Blend { children: _, spec: b }) => a != b,
        (
            NodeKind::Envelope { content: _, kind, fidelity, editing, options, frame },
            NodeKind::Envelope { content: _, kind: k, fidelity: f, editing: e, options: o, frame: fr },
        ) => (kind, fidelity, editing, options, frame) != (k, f, e, o, fr),
        (NodeKind::Repeat(RepeatSpec { kind: a, source: _ }), NodeKind::Repeat(RepeatSpec { kind: b, source: _ })) => a != b,
        _ => std::mem::discriminant(kind) != std::mem::discriminant(&b.kind),
    }
}

/// The nodes `ids` in `before`, `None` for each one it doesn't hold; the document after the step
/// holds them at `paths`. Each is looked for first at that path, then by id without building a
/// lookup table for `before`. IDs at or above the old allocation counter skip the lookup, and
/// older IDs missing at their expected paths are looked up in one batch.
fn before_nodes<'a>(before: &'a Document, ids: &[NodeId], paths: &[Vec<usize>]) -> Vec<Option<&'a Node>> {
    let mut out = Vec::with_capacity(ids.len());
    let mut missing = Vec::new();
    for (&id, path) in ids.iter().zip(paths) {
        let node = before.node_at(path).filter(|n| n.id == id);
        if node.is_none() && id.0 < before.peek_next_id() {
            missing.push(id);
        }
        out.push(node);
    }
    if !missing.is_empty() {
        let paths = before.index_paths(missing);
        for (slot, id) in out.iter_mut().zip(ids) {
            if slot.is_none()
                && let Some(p) = paths.get(id)
            {
                *slot = before.node_at(p);
            }
        }
    }
    out
}

impl HistoryEntry {
    /// A step keeping `doc` and `selection`, as they were before the edit that made `next`.
    pub(crate) fn kept(label: String, doc: Arc<Document>, selection: Arc<Selection>, next: &Document) -> Self {
        doc.drop_lookup_cache();
        let (bytes, next_bytes) = doc.retained_bytes_each(next);
        let serial = next_serial();
        HistoryEntry {
            label,
            swatch_edits: vec![],
            svg_source_targets: vec![],
            studio_makers: vec![],
            doc,
            selection,
            bytes,
            next_bytes,
            next: std::ptr::from_ref(next) as usize,
            next_symbol_editing: next.symbol_edit.is_some(),
            edited_after_entry: false,
            origin: serial,
            named: None,
            effect: None,
            subject: None,
            serial,
            group_redo: false,
            color_mode_paints: None,
            new_art_weight: None,
            metadata_bytes: 0,
            unrecorded: Arc::new(crate::cmd::Unrecorded::of(next)),
            edited_unrecorded: Default::default(),
            gradient_marks: None,
            appearance_item: None,
            appearance_item_changed: false,
            appearance_item_remaps: 0,
            transform_again: TransformAgain::default(),
            cleared_redo: None,
        }
    }

    /// The template and name the step's label was made from, while the label is still the one
    /// they make: `None` for a step named any other way, and for one whose label was changed
    /// since it was recorded.
    pub fn named(&self) -> Option<&NamedStep> {
        self.named.as_ref().filter(|n| n.label() == self.label)
    }

    /// The id of the built-in effect the step applied or edited, while the step's label is still
    /// the effect's name: `None` for any other step, and for one whose label was changed since it
    /// was recorded.
    pub fn effect(&self) -> Option<&'static str> {
        self.effect.filter(|id| effect_step_label(id) == Some(self.label.as_str()))
    }

    /// The objects the step acted on ([`step_subject`]), while the step's label is still the one
    /// they were found for: `None` for any other step, and for one whose label was changed since
    /// it was recorded.
    pub fn subject(&self) -> Option<&StepSubject> {
        self.subject.as_ref().filter(|(step, _, _)| *step == self.label).map(|(_, s, _)| s)
    }

    /// The step's English name: its label, with the objects it acted on when it names them
    /// ([`HistoryEntry::subject`], `Nudge Rectangle`).
    pub fn described(&self) -> String {
        self.subject().map_or_else(|| self.label.clone(), |s| s.label(&self.label))
    }

    /// A number no other step takes ([`History::step`]). Undo and Redo make the step they move
    /// with a new number, and so does an edit merged into the newest step.
    pub fn serial(&self) -> u64 {
        self.serial
    }

    /// The number the step had when it was made, which Undo and Redo keep.
    pub(crate) fn origin(&self) -> u64 {
        self.origin
    }

    /// The step that undoing (redoing) the step `costs` came from makes: it keeps `doc`, the
    /// document before the undo, whose next state is now `now` (that step's document). Its figures
    /// are that step's the other way round when `doc` is still the document they were taken
    /// against (nothing replaced it since), so undo and redo needn't walk the documents again. A
    /// change made to it in place without an undo step (a setting, a refresh) goes unnoticed: a
    /// small error, for an estimate. The original serial stays the same in either direction.
    pub(crate) fn turned(label: String, doc: Arc<Document>, selection: Arc<Selection>, now: &Arc<Document>, costs: StepCosts) -> Self {
        if costs.next != Arc::as_ptr(&doc) as usize {
            let mut entry = Self::kept(label, doc, selection, now);
            entry.origin = costs.origin;
            return entry;
        }
        doc.drop_lookup_cache();
        HistoryEntry {
            label,
            swatch_edits: vec![],
            svg_source_targets: vec![],
            studio_makers: vec![],
            doc,
            selection,
            bytes: costs.next_bytes,
            next_bytes: costs.bytes,
            next: Arc::as_ptr(now) as usize,
            next_symbol_editing: now.symbol_edit.is_some(),
            edited_after_entry: false,
            origin: costs.origin,
            named: None,
            effect: None,
            subject: None,
            serial: next_serial(),
            group_redo: false,
            color_mode_paints: None,
            new_art_weight: None,
            metadata_bytes: 0,
            unrecorded: Arc::new(crate::cmd::Unrecorded::of(now)),
            edited_unrecorded: Default::default(),
            gradient_marks: None,
            appearance_item: None,
            appearance_item_changed: false,
            appearance_item_remaps: 0,
            transform_again: TransformAgain::default(),
            cleared_redo: None,
        }
    }

    /// Recount separately owned paint snapshots and identity edits.
    pub(crate) fn recost_paints(&mut self) {
        let owned = |p: &vectorcraft_tools::PaintDefaults| {
            std::mem::size_of::<vectorcraft_tools::PaintDefaults>()
                + vectorcraft_doc::paint_heap_bytes(&p.fill)
                + vectorcraft_doc::paint_heap_bytes(&p.stroke)
                + p.appearance.as_ref().map_or(0, vectorcraft_doc::appearance_heap_bytes)
                + p.style.as_ref().map_or(0, String::capacity)
                + p.patterns.heap_bytes()
        };
        let bytes = self.color_mode_paints.as_ref().map_or(0, |(before, after)| owned(before).saturating_add(owned(after)));
        let bytes = bytes
            + self.swatch_edits.capacity() * std::mem::size_of::<crate::swatch_state::SwatchEdit>()
            + self.svg_source_targets.capacity() * std::mem::size_of::<(NodeId, u64)>()
            + self.studio_makers.capacity() * std::mem::size_of::<u64>()
            + self.swatch_edits.iter().map(|e| e.heap_bytes()).sum::<usize>();
        self.bytes = self.bytes.saturating_sub(self.metadata_bytes).saturating_add(bytes);
        self.next_bytes = self.next_bytes.saturating_sub(self.metadata_bytes).saturating_add(bytes);
        self.metadata_bytes = bytes;
    }

    /// The original serial and document-only figures [`HistoryEntry::turned`] uses. It counts
    /// owned metadata separately, so swapping direction never doubles its cost.
    pub(crate) fn costs(&self) -> StepCosts {
        StepCosts {
            bytes: self.bytes.saturating_sub(self.metadata_bytes),
            next_bytes: self.next_bytes.saturating_sub(self.metadata_bytes),
            next: self.next,
            origin: self.origin,
        }
    }
}

/// The longest side, in pixels, of the picture of the document the History panel shows for a
/// bookmark.
pub const BOOKMARK_THUMBNAIL_SIDE: u32 = 128;

/// The memory [`History::bytes`] counts for a bookmark's picture: one RGBA image
/// [`BOOKMARK_THUMBNAIL_SIDE`] pixels on each side, the largest the History panel keeps.
pub const BOOKMARK_THUMBNAIL_BYTES: usize = (BOOKMARK_THUMBNAIL_SIDE as usize) * (BOOKMARK_THUMBNAIL_SIDE as usize) * 4;

/// A named mark on one state of the history (a row of the History panel), with a note. It holds
/// the state by identity only ([`std::sync::Weak`]), so it keeps none of the document's memory,
/// and it is removed when its state leaves the history: when the step is trimmed by the History
/// States limit or the memory budget, cleared by Clear History, or cleared from the redo steps by a
/// new edit. Undo and Redo keep it, since they keep the state's document. A bookmark on a redo
/// state that an open undo group sets aside stays in the history while the group is open. It is
/// absent from the list while set aside. Canceling the group restores its redo state and lists it
/// again.
#[derive(Clone, Debug)]
pub struct Bookmark {
    /// A number no other bookmark of the same history takes, from 1.
    pub id: u64,
    /// The name the History panel shows for the state.
    pub name: String,
    /// The note, empty for none.
    pub note: String,
    state: std::sync::Weak<Document>,
}

impl Bookmark {
    /// Whether the bookmark marks the state `doc`.
    pub fn marks(&self, doc: &Arc<Document>) -> bool {
        std::ptr::eq(self.state.as_ptr(), Arc::as_ptr(doc))
    }

    /// The document of the state it marks, while anything still holds it.
    pub fn state(&self) -> Option<Arc<Document>> {
        self.state.upgrade()
    }

    /// The memory [`History::bytes`] counts for it: the bookmark, its name and note, and
    /// [`BOOKMARK_THUMBNAIL_BYTES`] for its picture.
    pub fn bytes(&self) -> usize {
        std::mem::size_of::<Bookmark>() + self.name.capacity() + self.note.capacity() + BOOKMARK_THUMBNAIL_BYTES
    }
}

/// What keeps a state of the history within reach besides the steps the history holds itself. A
/// bookmark stays exactly while its state is within reach ([`History::prune_bookmarks`]).
#[derive(Clone, Copy)]
pub(crate) struct Holds<'a> {
    /// The document now.
    now: &'a Arc<Document>,
    /// The committed document a preview in progress started from.
    baseline: Option<&'a Arc<Document>>,
    /// The open undo group, which can give back the redo steps it set aside.
    group: Option<&'a crate::UndoGroup>,
}

impl<'a> Holds<'a> {
    pub(crate) fn new(now: &'a Arc<Document>, interaction: Option<&'a crate::Interaction>, group: Option<&'a crate::UndoGroup>) -> Self {
        Holds { now, baseline: interaction.map(|it| &it.doc), group }
    }
}

impl crate::cmd::symboledit::Return {
    /// Whether `e` is the step that saved this return, in either direction, while one of its states
    /// is still in symbol editing. An edit merged into the step that leaves symbol editing again
    /// makes it a step that no longer enters the mode.
    pub(crate) fn entered_by(&self, e: &HistoryEntry) -> bool {
        self.entry == Some(e.origin) && (e.next_symbol_editing || e.doc.symbol_edit.is_some())
    }
}

/// The returns of `top`'s chain whose redo steps leaving symbol editing can give back, innermost
/// first: each one while the step that entered it is within reach (`in_reach`) or among the redo
/// steps of the return within reach that holds it.
fn reachable_returns(
    top: &crate::cmd::symboledit::Return,
    in_reach: impl Fn(&crate::cmd::symboledit::Return) -> bool,
) -> Vec<&crate::cmd::symboledit::Return> {
    let mut out: Vec<&crate::cmd::symboledit::Return> = vec![];
    for back in top.chain() {
        let held = out.last().is_some_and(|inner| inner.redo.iter().any(|e| back.entered_by(e)));
        if !held && !in_reach(back) {
            break;
        }
        out.push(back);
    }
    out
}

/// A step's original serial and memory figures ([`HistoryEntry::costs`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct StepCosts {
    bytes: usize,
    next_bytes: usize,
    next: usize,
    /// The original serial of the step being turned around.
    origin: u64,
}

/// The undo history of a document: bounded by a number of steps (Preferences › Performance ›
/// History States) and by the memory the steps keep ([`History::byte_budget`]).
#[derive(Clone, Debug)]
pub struct History {
    pub undo: Vec<HistoryEntry>,
    pub redo: Vec<HistoryEntry>,
    /// Maximum undo depth (Illustrator has no hard limit; snapshots are cheap here).
    pub limit: usize,
    /// About the most memory the steps may keep ([`HistoryEntry::bytes`]): past it the oldest
    /// steps go, but never the last [`History::MIN_STEPS`] undo (and redo) steps. The histories of a
    /// session's open documents also share [`Session::history_budget`](crate::Session::history_budget).
    pub byte_budget: usize,
    /// Counts the changes made in place to steps below the newest ([`History::put_back`]).
    pub(crate) rewrites: u64,
    /// The undo steps let go while the document kept what they did (trimmed, or removed by Clear
    /// History).
    pub(crate) kept: KeptSteps,
    /// Between [`History::hold`] and [`History::let_go`], or [`History::mark`] and
    /// [`History::release`] or [`History::put_back`].
    pub(crate) held: bool,
    /// The first redo stack cleared while held, for rollback to a checkpoint.
    pub(crate) set_aside: Option<Arc<Vec<HistoryEntry>>>,
    /// The history to restore when leaving symbol editing without a change.
    pub(crate) symbol_edit_return: crate::cmd::symboledit::Return,
    /// Applied identity edits from trimmed working undo steps, oldest first. Only script
    /// histories keep this prefix for consolidation; ordinary histories drop unreachable edits.
    pub(crate) swatch_prefix: Option<SwatchPrefix>,
    /// The bookmarks on the states, in the order they were added ([`Bookmark`]).
    pub(crate) bookmarks: Vec<Bookmark>,
    /// The [`Bookmark::id`] the next bookmark takes.
    pub(crate) next_bookmark: u64,
    /// The last tracked current state, adjusted when old steps are trimmed.
    pub(crate) seen_now: Option<SeenNow>,
}

/// The [`HistoryEntry::origin`] of steps, as runs of numbers that follow one another: the last of each run
/// by its first. A step undone and then replaced leaves a gap between two runs.
#[derive(Clone, Debug, Default)]
pub(crate) struct KeptSteps(BTreeMap<u64, u64>);

impl KeptSteps {
    /// Adds `origin`, to the run it follows when there is one.
    fn add(&mut self, origin: u64) {
        let before = self.0.range(..=origin).next_back().map(|(first, last)| (*first, *last));
        let first = match before {
            Some((_, last)) if last >= origin => return,
            Some((first, last)) if last + 1 == origin => first,
            _ => origin,
        };
        self.0.insert(first, origin);
    }

    fn holds(&self, origin: u64) -> bool {
        self.0.range(..=origin).next_back().is_some_and(|(_, last)| *last >= origin)
    }
}

/// The current document, the number of undo and redo steps, and the last undo step's serial.
#[derive(Clone, Debug)]
pub(crate) struct SeenNow {
    doc: std::sync::Weak<Document>,
    undo: usize,
    redo: usize,
    last: Option<u64>,
}

/// Prefix edits and their cached heap cost travel together through history clones and restores.
#[derive(Debug, Default)]
pub(crate) struct SwatchPrefix {
    edits: Vec<crate::swatch_state::SwatchEdit>,
    heap_bytes: usize,
    /// A trimmed step changed the paints or the stroke weight of new art.
    new_art: bool,
}

impl Clone for SwatchPrefix {
    fn clone(&self) -> Self {
        // Cloning the strings may shrink their allocations, so count the copies' heap.
        let edits = self.edits.clone();
        let heap_bytes = edits.iter().map(|e| e.heap_bytes()).sum();
        Self { edits, heap_bytes, new_art: self.new_art }
    }
}

impl SwatchPrefix {
    fn append(&mut self, edits: &mut Vec<crate::swatch_state::SwatchEdit>) {
        self.heap_bytes += edits.iter().map(|e| e.heap_bytes()).sum::<usize>();
        self.edits.append(edits);
    }

    fn bytes(&self) -> usize {
        self.edits.capacity() * std::mem::size_of::<crate::swatch_state::SwatchEdit>() + self.heap_bytes
    }
}

impl Default for History {
    fn default() -> Self {
        History {
            undo: vec![],
            redo: vec![],
            limit: 0,
            byte_budget: default_history_budget(),
            rewrites: 0,
            kept: KeptSteps::default(),
            held: false,
            set_aside: None,
            symbol_edit_return: Default::default(),
            swatch_prefix: None,
            bookmarks: Vec::new(),
            next_bookmark: 1,
            seen_now: None,
        }
    }
}

/// What [`History::put_back`] needs to give a history back as it was when [`History::mark`] took
/// it: the newest undo and redo steps, where each stack stood under them, and a shared reference to
/// the history saved for symbol editing. Taking a mark costs the same however many steps it holds.
pub(crate) struct HistoryMark {
    undo: StackMark,
    redo: StackMark,
    limit: usize,
    byte_budget: usize,
    rewrites: u64,
    symbol_edit_return: crate::cmd::symboledit::Return,
    /// Taken while an enclosing mark held the history: the enclosing mark keeps the hold, its
    /// limits and the redo steps it set aside.
    nested: Option<Nested>,
    /// Current-state tracking before the held edit.
    seen_now: Option<SeenNow>,
}

/// The state of the enclosing hold when a nested [`HistoryMark`] was taken.
struct Nested {
    /// Whether the enclosing hold had already set the redo steps aside.
    set_aside: bool,
}

/// One stack of a [`HistoryMark`].
struct StackMark {
    len: usize,
    /// [`HistoryEntry::serial`] of the step under the newest one, 0 for none.
    below: u64,
    newest: Option<HistoryEntry>,
}

impl StackMark {
    fn of(steps: &[HistoryEntry]) -> Self {
        let len = steps.len();
        StackMark { len, below: len.checked_sub(2).and_then(|i| steps.get(i)).map_or(0, |e| e.serial), newest: steps.last().cloned() }
    }

    /// Puts `steps` back as they were. → `false` when a step under the newest one was removed since.
    fn put_back(self, steps: &mut Vec<HistoryEntry>) -> bool {
        let kept = self.len.saturating_sub(1);
        let intact = steps.len() >= kept && kept.checked_sub(1).is_none_or(|i| steps.get(i).is_some_and(|e| e.serial == self.below));
        steps.truncate(kept);
        steps.extend(self.newest);
        intact
    }
}

impl History {
    /// Undo (and redo) steps kept whatever memory they take.
    pub const MIN_STEPS: usize = 8;

    /// An interaction with no preview keeps its document without making a step. Update both
    /// edges of the current state: Undo reverses these edits, while Redo first reverses them
    /// before applying its own edits. Either direction then keeps the exact opposite edge.
    pub(crate) fn join_swatch_edits(&mut self, edits: Vec<crate::swatch_state::SwatchEdit>) {
        if edits.is_empty() {
            return;
        }
        if let Some(e) = self.redo.last_mut() {
            e.swatch_edits.splice(..0, edits.iter().rev().map(|e| e.reversed()));
            e.serial = next_serial();
            e.recost_paints();
        }
        if let Some(e) = self.undo.last_mut() {
            e.swatch_edits.extend(edits);
            e.serial = next_serial();
            e.recost_paints();
        }
    }

    /// Roughly the memory the steps keep of their own ([`HistoryEntry::bytes`]), plus any
    /// identity prefix kept for script consolidation, the bookmarks ([`Bookmark::bytes`]) and the
    /// redo steps parked by symbol editing entries that were undone.
    pub fn bytes(&self) -> usize {
        let prefix = self.swatch_prefix.as_ref().map_or(0, SwatchPrefix::bytes);
        let bookmarks = self.bookmarks.iter().map(Bookmark::bytes).sum::<usize>();
        let parked = self.symbol_edit_return.chain().skip(self.first_parked_return()).flat_map(|back| back.redo.iter());
        self.undo.iter().chain(&self.redo).chain(parked).map(|e| e.bytes).sum::<usize>().saturating_add(prefix).saturating_add(bookmarks)
    }

    /// Where the parked returns start in the chain of the symbol editing return: 0 once the step
    /// that entered symbol editing for it is among the redo steps, else 1, because leaving symbol
    /// editing now can give its redo steps back. A script's working history parks none: the run can
    /// take its edits back, and the budget applies again to the history the run ends with.
    fn first_parked_return(&self) -> usize {
        if self.swatch_prefix.is_some() {
            return usize::MAX;
        }
        let top = &self.symbol_edit_return;
        usize::from(!self.redo.iter().any(|e| top.entered_by(e)))
    }

    /// The bookmarks, in the order they were added. [`History::bookmark_row`] gives a bookmark
    /// no row if its state leaves the history before the bookmark is removed.
    pub fn bookmarks(&self) -> &[Bookmark] {
        &self.bookmarks
    }

    /// The bookmark numbered `id`.
    pub fn bookmark(&self, id: u64) -> Option<&Bookmark> {
        self.bookmarks.iter().find(|b| b.id == id)
    }

    /// The row of the History panel ([`History::state`]) that `bookmark` marks, `now` being the
    /// committed document on the current row; `None` when its state is no longer in the history.
    pub fn bookmark_row(&self, now: &Arc<Document>, bookmark: &Bookmark) -> Option<usize> {
        self.row_where(now, |doc| bookmark.marks(doc))
    }

    /// The row of the History panel ([`History::state`]) whose state is `state`, `now` being the
    /// document for the current row; `None` when `state` is not in the history.
    pub fn state_row(&self, now: &Arc<Document>, state: &Arc<Document>) -> Option<usize> {
        self.row_where(now, |doc| Arc::ptr_eq(doc, state))
    }

    /// The first row of the History panel whose state `is` picks, with `now` on the current row.
    fn row_where(&self, now: &Arc<Document>, is: impl Fn(&Arc<Document>) -> bool) -> Option<usize> {
        let current = self.undo.len();
        if is(now) {
            return Some(current);
        }
        self.undo.iter().position(|e| is(&e.doc)).or_else(|| self.redo.iter().rev().position(|e| is(&e.doc)).map(|i| current + i + 1))
    }

    /// The bookmark on row `row` of the History panel, with `now` the committed current document.
    pub fn bookmark_at(&self, now: &Arc<Document>, row: usize) -> Option<&Bookmark> {
        let state = self.state(now, row)?;
        self.bookmarks.iter().find(|b| b.marks(state))
    }

    /// Moves bookmarks, current-state tracking, and the symbol editing return state from `was`
    /// to its replacement `now`.
    pub(crate) fn rebind_bookmarks(&mut self, was: *const Document, now: &Arc<Document>) {
        if std::ptr::eq(was, Arc::as_ptr(now)) {
            return;
        }
        for b in self.bookmarks.iter_mut().filter(|b| std::ptr::eq(b.state.as_ptr(), was)) {
            b.state = Arc::downgrade(now);
        }
        if let Some(seen) = &mut self.seen_now
            && std::ptr::eq(seen.doc.as_ptr(), was)
        {
            seen.doc = Arc::downgrade(now);
        }
        self.symbol_edit_return.rebind(was, now);
    }

    /// Adds a bookmark on the state `state` → its id.
    pub(crate) fn add_bookmark(&mut self, state: &Arc<Document>, name: String, note: String) -> u64 {
        let id = self.next_bookmark;
        self.next_bookmark += 1;
        self.bookmarks.push(Bookmark { id, name, note, state: Arc::downgrade(state) });
        id
    }

    /// The bookmark numbered `id`, to change its name or note.
    pub(crate) fn bookmark_mut(&mut self, id: u64) -> Option<&mut Bookmark> {
        self.bookmarks.iter_mut().find(|b| b.id == id)
    }

    /// Removes the bookmark numbered `id` → whether there was one.
    pub(crate) fn remove_bookmark(&mut self, id: u64) -> bool {
        let before = self.bookmarks.len();
        self.bookmarks.retain(|b| b.id != id);
        self.bookmarks.len() != before
    }

    /// Records a new undo entry. Its document is the state before the edit, including changes
    /// made without a step since the last call to [`History::follow_current`]. The document after
    /// the edit is not tracked until [`History::remember_current`], so an Undo that takes this
    /// step straight back does not move the bookmark of the state it restores.
    pub(crate) fn push_undo(&mut self, entry: HistoryEntry) {
        self.rebind_seen_current(&entry.doc);
        self.undo.push(entry);
        self.seen_now = None;
    }

    /// The state that the undo step that entered symbol editing for the return now led to: the one the
    /// next step starts from, or `now`, the document after the newest step. `None` without such a step,
    /// or when that step also holds an edit made after entering ([`HistoryEntry::edited_after_entry`]).
    pub(crate) fn state_after_entry(&self, now: &Arc<Document>) -> Option<Arc<Document>> {
        let index = self.undo.iter().position(|e| self.symbol_edit_return.entered_by(e) && !e.edited_after_entry)?;
        Some(self.undo.get(index + 1).map_or(now, |e| &e.doc).clone())
    }

    /// Records the state Undo left, including changes made without a step.
    pub(crate) fn push_redo(&mut self, entry: HistoryEntry) {
        self.rebind_seen_current(&entry.doc);
        self.redo.push(entry);
    }

    fn rebind_seen_current(&mut self, doc: &Arc<Document>) {
        if let Some(seen) = &self.seen_now
            && !std::ptr::eq(seen.doc.as_ptr(), Arc::as_ptr(doc))
            && !self.has_step_state(seen.doc.as_ptr())
        {
            self.rebind_bookmarks(seen.doc.as_ptr(), doc);
        }
    }

    fn steps(&self) -> impl Iterator<Item = &HistoryEntry> {
        let held = self.undo.iter().chain(&self.redo).filter_map(|e| e.cleared_redo.as_ref());
        let others = held.filter(|steps| self.set_aside.as_ref().is_none_or(|first| !Arc::ptr_eq(first, steps)));
        self.undo.iter().chain(&self.redo).chain(self.set_aside.iter().chain(others).flat_map(|steps| steps.iter()))
    }

    /// Returns the documents that Undo, Redo, and leaving symbol editing can put back.
    pub(crate) fn documents(&self) -> impl Iterator<Item = &Arc<Document>> {
        self.steps().map(|e| &e.doc).chain(self.symbol_edit_return.documents())
    }

    /// Puts back `saved`, the symbol editing return from before edits that were canceled, when the
    /// step that entered symbol editing for the return now is gone. If the current return is for the
    /// same entry, restores its saved redo steps and `outer` chain, including any trimmed parked
    /// redo, and moves its `before` states to the ones that replaced them since.
    pub(crate) fn restore_symbol_edit_return(&mut self, mut saved: crate::cmd::symboledit::Return) {
        let now = &self.symbol_edit_return;
        // An entry's redo steps change only when the memory budget lets them go.
        let same = now.entry == saved.entry && (now.entry.is_some() || Arc::ptr_eq(&now.redo, &saved.redo));
        if same {
            // A saved link that was trimmed since follows the replaced state it shares with a live one.
            let moved: Vec<(Arc<Document>, Arc<Document>)> = now
                .chain()
                .zip(saved.chain())
                .take_while(|(live, snapshot)| live.entry == snapshot.entry)
                .filter_map(|(live, snapshot)| Some((snapshot.before.clone()?, live.before.clone()?)))
                .filter(|(was, to)| !Arc::ptr_eq(was, to))
                .collect();
            for (was, to) in &moved {
                saved.rebind(Arc::as_ptr(was), to);
            }
            self.symbol_edit_return.redo = saved.redo;
            self.symbol_edit_return.outer = saved.outer;
            return;
        }
        if self.steps().any(|e| now.entered_by(e)) {
            return;
        }
        if let Some(e) = self.undo.iter().find(|e| saved.entered_by(e)) {
            // The state may have been replaced since ([`History::rebind_bookmarks`]).
            // The returns held past this one started from the same state when they entered from it.
            if let Some(was) = saved.before.clone().filter(|was| !Arc::ptr_eq(was, &e.doc)) {
                saved.rebind(Arc::as_ptr(&was), &e.doc);
            }
        }
        self.symbol_edit_return = saved;
    }

    fn step_states(&self) -> impl Iterator<Item = *const Document> + '_ {
        self.steps().chain(self.symbol_edit_return.chain().flat_map(|back| back.redo.iter())).map(|e| Arc::as_ptr(&e.doc))
    }

    fn has_step_state(&self, doc: *const Document) -> bool {
        self.step_states().any(|state| std::ptr::eq(doc, state))
    }

    /// Keeps the current state's bookmarks on it when the document changed without an undo step.
    /// A new undo step instead binds them to its prior state before trimming. Not called during
    /// a drag, whose `now` is a preview.
    pub(crate) fn follow_current(&mut self, now: &Arc<Document>) {
        if let Some(seen) = self.seen_now.take()
            && !std::ptr::eq(seen.doc.as_ptr(), Arc::as_ptr(now))
            && (seen.undo, seen.redo) == (self.undo.len(), self.redo.len())
            && seen.last == self.undo.last().map(|e| e.serial)
            && !self.has_step_state(seen.doc.as_ptr())
        {
            self.rebind_bookmarks(seen.doc.as_ptr(), now);
        }
        self.remember_current(now);
    }

    /// Tracks the current state after a history step, including between steps of a batch.
    pub(crate) fn remember_current(&mut self, now: &Arc<Document>) {
        self.seen_now = (!self.bookmarks.is_empty()).then(|| SeenNow {
            doc: Arc::downgrade(now),
            undo: self.undo.len(),
            redo: self.redo.len(),
            last: self.undo.last().map(|e| e.serial),
        });
    }

    /// The states within reach, leaving out the step `without`: those of the undo, redo and
    /// set-aside steps, of the document now and of the last one tracked ([`SeenNow`]) while no step
    /// was made since, the state a preview started from, the redo steps an open undo group can give
    /// back, and the redo steps that leaving symbol editing can give back while the step that
    /// entered it is itself within reach, or is among the redo steps of a return within reach
    /// that holds it ([`crate::cmd::symboledit::Return::outer`]).
    fn reachable_states(&self, holds: Holds<'_>, without: Option<&HistoryEntry>) -> HashSet<*const Document> {
        let group = holds.group;
        let steps = || {
            let other = move |e: &&HistoryEntry| !without.is_some_and(|w| std::ptr::eq(*e, w));
            self.steps().filter(other).chain(group.into_iter().flat_map(crate::UndoGroup::saved_redo))
        };
        let returns = std::iter::once(&self.symbol_edit_return)
            .chain(group.map(|g| &g.symbol_edit_return))
            .flat_map(|top| reachable_returns(top, |back| steps().any(|e| back.entered_by(e))))
            .collect::<Vec<_>>();
        let seen = self
            .seen_now
            .as_ref()
            .filter(|seen| (seen.undo, seen.redo, seen.last) == (self.undo.len(), self.redo.len(), self.undo.last().map(|e| e.serial)));
        steps()
            .chain(returns.into_iter().flat_map(|back| back.redo.iter()))
            .map(|e| Arc::as_ptr(&e.doc))
            .chain(std::iter::once(holds.now).chain(holds.baseline).map(Arc::as_ptr))
            .chain(seen.map(|seen| seen.doc.as_ptr()))
            .collect()
    }

    /// Removes the bookmarks whose states are out of reach ([`Holds`]). While the history is held
    /// ([`History::mark`]) every bookmark stays, since [`History::put_back`] can bring its state
    /// back; the end of the hold prunes them.
    pub(crate) fn prune_bookmarks(&mut self, holds: Holds<'_>) {
        if self.bookmarks.is_empty() || self.held {
            return;
        }
        let kept = self.reachable_states(holds, None);
        self.bookmarks.retain(|b| kept.contains(&b.state.as_ptr()));
    }

    /// Removes every undo and redo step, with the redo steps saved on entry to symbol editing and those set aside while
    /// held. The caller prunes the bookmarks.
    pub(crate) fn clear_steps(&mut self) {
        self.note_kept(self.undo.len());
        self.undo.clear();
        self.redo.clear();
        self.drop_cleared_redo();
        self.symbol_edit_return = Default::default();
    }

    /// Makes this copy the history of a script's run, which starts without steps and bookmarks. What holds the history
    /// it was copied from ([`History::hold`]) does not hold it, so the limits apply during the run.
    pub(crate) fn start_run(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.bookmarks.clear();
        self.held = false;
        self.drop_cleared_redo();
        self.start_swatch_prefix();
    }

    /// Notes that the `n` oldest undo steps go while the document keeps what they did.
    fn note_kept(&mut self, n: usize) {
        for step in self.undo.iter().take(n) {
            self.kept.add(step.origin);
        }
    }

    /// Whether Undo took back the step made with number `origin` ([`HistoryEntry::origin`]). A step
    /// that was trimmed or cleared is still in effect, and one that Undo took back before that is not.
    /// 0 is no step.
    pub(crate) fn undone(&self, origin: u64) -> bool {
        origin != 0 && !self.kept.holds(origin) && !self.undo.iter().any(|e| e.origin == origin)
    }

    /// Start collecting trimmed script edits with an empty allocation and byte count.
    pub(crate) fn start_swatch_prefix(&mut self) {
        self.swatch_prefix = Some(SwatchPrefix::default());
    }

    /// Whether a step trimmed from a script's working history changed the paints or the stroke weight of new art.
    pub(crate) fn trimmed_new_art(&self) -> bool {
        self.swatch_prefix.as_ref().is_some_and(|prefix| prefix.new_art)
    }

    /// Finish collecting trimmed script edits, removing their cached cost with them.
    pub(crate) fn take_swatch_prefix(&mut self) -> Vec<crate::swatch_state::SwatchEdit> {
        self.swatch_prefix.take().map_or_else(Vec::new, |prefix| prefix.edits)
    }

    /// Which step the document is at: the newest undo step and the next redo step, by numbers no
    /// other step takes (0 for none). Every new step, Undo, Redo and edit merged into the newest
    /// step (an undo group) changes it; a selection change does not.
    pub fn step(&self) -> (u64, u64) {
        (self.undo.last().map_or(0, |e| e.serial), self.redo.last().map_or(0, |e| e.serial))
    }

    /// The document at row `row` of the History panel, `now` being the document now: the rows before
    /// it are the undo steps, oldest first, and the rows after it the redo steps, nearest first.
    pub fn state<'a>(&'a self, now: &'a Arc<Document>, row: usize) -> Option<&'a Arc<Document>> {
        let current = self.undo.len();
        match row.cmp(&current) {
            std::cmp::Ordering::Less => self.undo.get(row).map(|e| &e.doc),
            std::cmp::Ordering::Equal => Some(now),
            std::cmp::Ordering::Greater => self.redo.len().checked_sub(row - current).and_then(|i| self.redo.get(i)).map(|e| &e.doc),
        }
    }

    /// Enforces the undo step limit, then the memory budget. For the budget, parked redo steps go
    /// first ([`trim_parked_redo`]), then the oldest undo steps, then the furthest ahead redo steps.
    /// Bookmarks on unreachable states are pruned before each budget check. A history that is held
    /// ([`History::hold`]) lets no step go.
    pub(crate) fn trim(&mut self, holds: Holds<'_>) {
        self.release_unreachable_returns(holds);
        self.prune_bookmarks(holds);
        if self.held {
            return;
        }
        let over = self.undo.len().saturating_sub(self.limit);
        if over > 0 {
            self.trim_undo(over, holds);
        }
        let budget = self.byte_budget;
        let mut total = trim_parked_redo(&mut [(&mut *self, holds)], budget);
        if total <= budget {
            return;
        }
        let mut n = 0;
        while total > budget && self.undo.len() - n > Self::MIN_STEPS {
            total = total.saturating_sub(self.undo.get(n).map_or(0, |e| self.trimmed_bytes(e, false, holds)));
            n += 1;
        }
        self.trim_undo(n, holds);
        total = self.bytes();
        let mut n = 0;
        while total > budget && self.redo.len() - n > Self::MIN_STEPS {
            total = total.saturating_sub(self.redo.get(n).map_or(0, |e| self.trimmed_bytes(e, true, holds)));
            n += 1;
        }
        self.trim_redo(n, holds);
    }

    /// Lets go of the symbol editing return and the returns it holds
    /// ([`crate::cmd::symboledit::Return::outer`]) once their entering steps are out of reach, with
    /// the redo steps they saved. An open undo group keeps its own copy, which canceling it puts
    /// back. A script's working history keeps them all: the entering steps are in the history the
    /// run started from.
    fn release_unreachable_returns(&mut self, holds: Holds<'_>) {
        let top = &self.symbol_edit_return;
        if self.swatch_prefix.is_some() || (top.entry.is_none() && top.outer.is_none()) {
            return;
        }
        let steps = || self.steps().chain(holds.group.into_iter().flat_map(crate::UndoGroup::saved_redo));
        let keep = reachable_returns(top, |back| steps().any(|e| back.entered_by(e))).len();
        if keep == 0 && top.entry.is_some() {
            self.symbol_edit_return = Default::default();
        } else {
            // A return without a recorded entering step stays.
            self.symbol_edit_return.cut_after(keep.max(1));
        }
    }

    /// Dropped undo steps have already been applied. A working script keeps only their
    /// identity edits, separate from the surviving steps so Undo cannot reverse the prefix.
    /// Bookmarks on their states go with them unless something else keeps the state.
    fn trim_undo(&mut self, n: usize, holds: Holds<'_>) {
        if n == 0 {
            return;
        }
        self.note_kept(n);
        let mut dropped: Vec<HistoryEntry> = self.undo.drain(..n).collect();
        if let Some(seen) = &mut self.seen_now {
            // A zero limit can remove even the newest step of the tracked state.
            if self.undo.is_empty() && seen.undo == n && seen.last == dropped.last().map(|e| e.serial) {
                seen.last = None;
            }
            seen.undo = seen.undo.saturating_sub(n);
        }
        if let Some(prefix) = &mut self.swatch_prefix {
            for e in &mut dropped {
                prefix.new_art |= e.color_mode_paints.is_some() || e.new_art_weight.is_some();
                prefix.append(&mut e.swatch_edits);
            }
        }
        self.release_unreachable_returns(holds);
        self.prune_bookmarks(holds);
    }

    /// Lets the `n` redo steps furthest ahead go, along with bookmarks their states alone hold.
    fn trim_redo(&mut self, n: usize, holds: Holds<'_>) {
        if n == 0 {
            return;
        }
        self.redo.drain(..n);
        if let Some(seen) = &mut self.seen_now {
            seen.redo = seen.redo.saturating_sub(n);
        }
        self.release_unreachable_returns(holds);
        self.prune_bookmarks(holds);
    }

    /// Working undo steps retain identity metadata. Conservatively count all their owned
    /// metadata as retained while choosing steps to drop; recount after the prefix is extended.
    /// The bookmarks whose states only this step keeps within reach count with it: those on its own
    /// state, and for the step that entered symbol editing those on the redo steps saved there.
    fn trimmed_bytes(&self, e: &HistoryEntry, redo: bool, holds: Holds<'_>) -> usize {
        let own = if !redo && self.swatch_prefix.is_some() { e.bytes.saturating_sub(e.metadata_bytes) } else { e.bytes };
        let entered = std::iter::once(&self.symbol_edit_return)
            .chain(holds.group.map(|g| &g.symbol_edit_return))
            .flat_map(crate::cmd::symboledit::Return::chain)
            .any(|back| !back.redo.is_empty() && back.entered_by(e));
        if !self.bookmarks.iter().any(|b| entered || b.marks(&e.doc)) {
            return own;
        }
        let kept = self.reachable_states(holds, Some(e));
        self.bookmarks.iter().filter(|b| !kept.contains(&b.state.as_ptr())).fold(own, |bytes, b| bytes.saturating_add(b.bytes()))
    }

    /// Holds the history until [`History::let_go`]: [`History::trim`] lets no step go, also when the
    /// limits change meanwhile, and [`History::clear_redo`] sets the redo steps aside. → `false` when
    /// it is held already: what holds it also lets it go.
    pub(crate) fn hold(&mut self) -> bool {
        if self.held {
            return false;
        }
        self.held = true;
        self.drop_cleared_redo();
        true
    }

    /// Ends what [`History::hold`] began: the limits apply again.
    pub(crate) fn let_go(&mut self, holds: Holds<'_>) {
        self.held = false;
        self.drop_cleared_redo();
        self.trim(holds);
    }

    /// Lets go of the redo steps that were kept while the history was held: those for a rollback, and those that each
    /// step cleared.
    fn drop_cleared_redo(&mut self) {
        for e in self.undo.iter_mut().chain(&mut self.redo) {
            e.cleared_redo = None;
        }
        self.set_aside = None;
    }

    /// A [`HistoryMark`] of the history now, which is held ([`History::hold`]) until
    /// [`History::release`] or [`History::put_back`], so the steps under the newest one stay where
    /// they are.
    /// While the history is already held, the mark is nested: releasing it leaves the enclosing
    /// hold in place, and putting it back restores the stacks and keeps that hold.
    pub(crate) fn mark(&mut self) -> HistoryMark {
        let mut mark = HistoryMark {
            undo: StackMark::of(&self.undo),
            redo: StackMark::of(&self.redo),
            limit: self.limit,
            byte_budget: self.byte_budget,
            rewrites: self.rewrites,
            symbol_edit_return: self.symbol_edit_return.clone(),
            nested: None,
            seen_now: self.seen_now.clone(),
        };
        if !self.hold() {
            mark.nested = Some(Nested { set_aside: self.set_aside.is_some() });
        }
        mark
    }

    /// Clears the redo steps, saving them for a cancelable group when given. A held checkpoint
    /// ([`History::mark`]) keeps its first cleared stack for rollback. With `by_step` it is the newest undo step that
    /// clears them, and while the history is held that step keeps them ([`HistoryEntry::cleared_redo`]). The caller
    /// prunes the bookmarks.
    pub(crate) fn clear_redo(&mut self, by_step: bool, group_redo: Option<&mut Vec<HistoryEntry>>) {
        let sets_aside = self.held && self.set_aside.is_none();
        let keeps = self.held && by_step && !self.redo.is_empty();
        let mut redo = std::mem::take(&mut self.redo);
        for e in &mut redo {
            e.cleared_redo = None;
        }
        let save = sets_aside || keeps;
        let saved = if let Some(group_redo) = group_redo {
            *group_redo = redo;
            save.then(|| Arc::new(group_redo.clone()))
        } else {
            save.then(|| Arc::new(redo))
        };
        if keeps && let Some(step) = self.undo.last_mut() {
            step.cleared_redo.clone_from(&saved);
        }
        if sets_aside {
            self.set_aside = saved;
        }
    }

    /// Puts back `redo`, which a step that a batch joined away had cleared ([`HistoryEntry::cleared_redo`]), unless
    /// Undo has left other steps.
    pub(crate) fn put_back_redo(&mut self, redo: Arc<Vec<HistoryEntry>>) {
        if self.redo.is_empty() {
            self.redo = Arc::unwrap_or_clone(redo);
        }
    }

    /// Keeps the history as it is now: the limits that `mark` held back apply again, with the values
    /// they have now.
    pub(crate) fn release(&mut self, mark: &HistoryMark, holds: Holds<'_>) {
        if mark.nested.is_none() {
            self.let_go(holds);
        }
    }

    /// Gives the history back as it was at `mark`. → `false` when that is not possible: an undo or
    /// redo step under the newest one was removed or changed in place since.
    pub(crate) fn put_back(&mut self, mark: HistoryMark, holds: Holds<'_>) -> bool {
        self.symbol_edit_return = mark.symbol_edit_return;
        // A nested mark gives back only the redo steps set aside after it was taken.
        if mark.nested.as_ref().is_none_or(|n| !n.set_aside)
            && let Some(redo) = self.set_aside.take()
        {
            self.redo = Arc::unwrap_or_clone(redo);
        }
        let undo = mark.undo.put_back(&mut self.undo);
        let redo = mark.redo.put_back(&mut self.redo);
        let intact = self.rewrites == mark.rewrites && undo && redo;
        if intact {
            self.seen_now = mark.seen_now;
        }
        if mark.nested.is_some() {
            return intact;
        }
        self.held = false;
        self.drop_cleared_redo();
        self.limit = mark.limit;
        self.byte_budget = mark.byte_budget;
        self.prune_bookmarks(holds);
        intact
    }

    /// Estimate the newest undo step again, its next state now being `now` (the steps after it were merged into it, or an
    /// undo group extended it). It takes a new number ([`History::step`]) and the state that `now` has for what commands
    /// change without an undo step.
    pub(crate) fn recost_last(&mut self, now: &Document) {
        if let Some(e) = self.undo.last_mut() {
            e.recost(now);
            e.unrecorded = Arc::new(crate::cmd::Unrecorded::of(now));
        }
    }
}

/// The memory `histories` keep together ([`History::bytes`]).
fn total_history_bytes(histories: &[(&mut History, Holds<'_>)]) -> usize {
    histories.iter().fold(0usize, |total, (h, _)| total.saturating_add(h.bytes()))
}

/// Drops redo saved by earlier symbol editing entries, outermost first within each history.
/// Prunes bookmarks after each drop and returns the remaining total.
fn trim_parked_redo(histories: &mut [(&mut History, Holds<'_>)], budget: usize) -> usize {
    let mut total = total_history_bytes(histories);
    while total > budget
        && histories.iter_mut().any(|(h, holds)| {
            if h.held {
                return false;
            }
            let first = h.first_parked_return();
            if !h.symbol_edit_return.drop_outermost_redo(first) {
                return false;
            }
            h.prune_bookmarks(*holds);
            true
        })
    {
        total = total_history_bytes(histories);
    }
    total
}

/// Let steps go while the histories together keep more than `budget` ([`History::bytes`]).
/// Parked redo goes first, then the oldest undo steps across all histories, then live redo steps,
/// the furthest ahead first. Each history keeps its last `least` undo (and redo)
/// steps, and a held one ([`History::mark`]) keeps all of its steps; their memory still counts.
/// Bookmarks on states out of reach go first ([`Holds`]), and the bookmarks of the steps let go
/// follow them.
pub(crate) fn trim_together<'a>(histories: impl IntoIterator<Item = (&'a mut History, Holds<'a>)>, budget: usize, least: usize) {
    let mut all: Vec<(&mut History, Holds<'_>)> = histories.into_iter().collect();
    for (h, holds) in &mut all {
        h.release_unreachable_returns(*holds);
        h.prune_bookmarks(*holds);
    }
    let mut total = trim_parked_redo(&mut all, budget);
    if total <= budget {
        return;
    }
    fn steps(h: &History, redo: bool) -> &[HistoryEntry] {
        if redo { &h.redo } else { &h.undo }
    }
    for redo in [false, true] {
        // How many of each history's oldest steps go.
        let mut gone = vec![0usize; all.len()];
        while total > budget {
            // The oldest step any history may still let go.
            let next = all
                .iter()
                .zip(&gone)
                .enumerate()
                .filter(|(_, ((h, _), n))| !h.held && steps(h, redo).len().saturating_sub(**n) > least)
                .filter_map(|(i, ((h, _), n))| steps(h, redo).get(*n).map(|e| (e.serial, i, *n)))
                .min();
            let Some((_, i, n)) = next else { break };
            let bytes = all.get(i).and_then(|(h, holds)| steps(h, redo).get(n).map(|e| h.trimmed_bytes(e, redo, *holds))).unwrap_or_default();
            total = total.saturating_sub(bytes);
            if let Some(n) = gone.get_mut(i) {
                *n += 1;
            }
        }
        for ((h, holds), n) in all.iter_mut().zip(gone) {
            if redo {
                h.trim_redo(n.min(h.redo.len()), *holds);
            } else {
                h.trim_undo(n.min(h.undo.len()), *holds);
            }
        }
        total = total_history_bytes(&all);
    }
}

/// What [`Session::trim_histories`](crate::Session::trim_histories) last left: the budget, and for
/// each open document its uid and what a new, undone, redone, merged, recosted, removed or put-back
/// step changes in its history, then the closed documents kept
/// ([`Session::closed_documents`](crate::Session::closed_documents)).
pub(crate) type HistoriesSeen = (usize, Vec<(u64, (u64, u64), usize, usize, usize, usize, u64, bool)>, Vec<(u64, bool)>);

impl crate::Session {
    /// Whether the shared history budget can be applied now.
    pub(crate) fn can_trim_histories(&self) -> bool {
        !self.script_in_run && self.docs.iter().all(|d| d.undo_group.is_none())
    }

    /// Whether the session allows bookmark additions and edits that may trim histories.
    pub fn can_change_bookmarks(&self) -> bool {
        !self.script_running() && self.can_trim_histories()
    }

    /// Keeps bookmarks on the committed states of the open documents.
    pub(crate) fn follow_bookmarks(&mut self) {
        for d in self.docs.iter_mut().filter(|d| d.interaction.is_none()) {
            d.history.follow_current(&d.doc);
        }
    }

    /// Trim the open documents' histories to [`Session::history_budget`](crate::Session::history_budget),
    /// dropping parked redo before live steps ([`trim_together`]), after what the closed documents keep
    /// ([`Session::trim_closed`](crate::Session::trim_closed)). While a
    /// script runs, its commands leave the histories as they are: the run's end trims them. While an
    /// undo group is open in any document, the histories stay as they are too, so a canceled group
    /// leaves the other documents' steps in place: closing the groups trims them. When
    /// neither the budget nor any history changed since the last call, the steps are not counted
    /// again. The bookmarks whose states are no longer in their history go
    /// ([`History::prune_bookmarks`]).
    pub(crate) fn trim_histories(&mut self) {
        if self.script_in_run {
            return;
        }
        self.follow_bookmarks();
        if !self.can_trim_histories() {
            return;
        }
        if self.histories_seen.as_ref() == Some(&self.histories_now()) {
            return;
        }
        self.trim_closed();
        let histories = self.docs.iter_mut().map(|d| (&mut d.history, Holds::new(&d.doc, d.interaction.as_ref(), d.undo_group.as_ref())));
        trim_together(histories, self.history_budget, History::MIN_STEPS);
        for d in self.docs.iter_mut().filter(|d| d.interaction.is_none()) {
            d.history.remember_current(&d.doc);
        }
        self.histories_seen = Some(self.histories_now());
    }

    fn histories_now(&self) -> HistoriesSeen {
        let doc = |d: &crate::DocState| {
            let h = &d.history;
            let marks = h.bookmarks.iter().map(Bookmark::bytes).sum::<usize>();
            (d.uid, h.step(), h.undo.len(), h.redo.len(), h.undo.last().map_or(0, |e| e.bytes), marks, h.rewrites, h.held)
        };
        (self.history_budget, self.docs.iter().map(doc).collect(), self.closed.seen())
    }
}

/// The default [`History::byte_budget`] and [`Session::history_budget`](crate::Session::history_budget),
/// which the open documents' histories share: a quarter of the installed memory, or on Linux of the
/// process's cgroup memory limit where that is lower ([`vectorcraft_render::physical_memory`], see
/// [`history_budget_for`]); 1 GiB where the installed memory can't be read, and 256 MiB on the web.
pub fn default_history_budget() -> usize {
    if cfg!(target_arch = "wasm32") {
        return 256 << 20;
    }
    static BUDGET: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *BUDGET.get_or_init(|| history_budget_for(vectorcraft_render::physical_memory()))
}

/// The default [`History::byte_budget`] for a reading of `memory` bytes installed: a quarter of it,
/// at least 64 MiB, and at most a quarter of the address space (on 32-bit builds); 1 GiB when the
/// reading is `None` or 0.
pub(crate) fn history_budget_for(memory: Option<u64>) -> usize {
    memory.filter(|&m| m > 0).map_or(1 << 30, |m| usize::try_from(m / 4).unwrap_or(usize::MAX).clamp(64 << 20, usize::MAX / 4))
}

#[cfg(test)]
mod prefix_tests {
    use super::*;

    #[test]
    fn swatch_prefix_reuse_clears_the_previous_scripts_bytes() {
        let mut h = History::default();
        for run in 0..2 {
            h.start_swatch_prefix();
            assert_eq!(h.bytes(), 0, "script {run} starts with an empty prefix");
            for step in 0..12 {
                let doc = Arc::new(Document::new(100.0, 100.0));
                let mut entry = HistoryEntry::kept("Rename".into(), doc.clone(), Arc::new(Selection::default()), &doc);
                entry
                    .swatch_edits
                    .push(crate::swatch_state::SwatchEdit::Rename { from: format!("Ink {run} {step}"), to: format!("Ink {run} {}", step + 1) });
                h.undo.push(entry);
                h.trim(Holds::new(&doc, None, None));
            }
            assert!(h.bytes() > 0);
            let edits = h.take_swatch_prefix();
            assert_eq!(edits.len(), 12);
            assert_eq!(h.bytes(), 0, "script {run} no longer retains the prefix");
        }
    }

    #[test]
    fn swatch_prefix_accounts_for_appended_edits_without_rescanning() {
        let mut h = History::default();
        h.start_swatch_prefix();
        assert_eq!(h.bytes(), 0);
        for n in 0..12 {
            let doc = Arc::new(Document::new(100.0, 100.0));
            let mut entry = HistoryEntry::kept("Rename".into(), doc.clone(), Arc::new(Selection::default()), &doc);
            let mut from = format!("Ink {n}");
            from.reserve(64);
            entry.swatch_edits.push(crate::swatch_state::SwatchEdit::Rename { from, to: format!("Ink {}", n + 1) });
            h.undo.push(entry);
            h.trim(Holds::new(&doc, None, None));
            let prefix = &h.swatch_prefix.as_ref().unwrap().edits;
            assert_eq!(prefix.len(), n + 1);
            let heap = prefix.iter().map(|e| e.heap_bytes()).sum::<usize>();
            assert!(heap > 0);
            assert_eq!(h.swatch_prefix.as_ref().unwrap().heap_bytes, heap);
            let reads = crate::swatch_state::HEAP_BYTE_READS.with(|n| n.get());
            assert_eq!(h.bytes(), prefix.capacity() * std::mem::size_of::<crate::swatch_state::SwatchEdit>() + heap);
            assert_eq!(crate::swatch_state::HEAP_BYTE_READS.with(|n| n.get()), reads, "accounting must not rescan retained edits");
            let cloned = h.clone();
            let edits = &cloned.swatch_prefix.as_ref().unwrap().edits;
            let heap = edits.iter().map(|e| e.heap_bytes()).sum::<usize>();
            assert_eq!(cloned.bytes(), edits.capacity() * std::mem::size_of::<crate::swatch_state::SwatchEdit>() + heap);
            assert!(cloned.bytes() < h.bytes(), "cloning shrinks the reserved strings");
        }
        let mut ordinary = History::default();
        ordinary.undo.push(HistoryEntry::kept(
            "Empty".into(),
            Arc::new(Document::new(100.0, 100.0)),
            Arc::new(Selection::default()),
            &Document::new(100.0, 100.0),
        ));
        ordinary.trim(Holds::new(&Arc::new(Document::new(100.0, 100.0)), None, None));
        assert_eq!(ordinary.bytes(), 0);
    }
}
