use super::command_sets::{DRAWS_SHAPE, JOURNALED_READS, SELECTS_GIVEN_IDS, TAKES_GUIDE_IDS, given_ids, strip_replay_only, waits_for_tool_edit};
use super::doc_state::DocState;
use super::history::NamedStep;
use super::interaction::{BatchSteps, Interaction, LastTransform, UndoGroup, UndoScope};
use super::prefs::{DrawMode, Prefs};
use super::sanity::{TOO_DEEP, deselect_hidden, doc_sane, objects_in_range};
use super::{
    Arc, Clipboard, Color, CommandInfo, CommandSpec, Document, GradientPaint, Journal, NodeId, NodeKind, PaintDefaults, Selection, Session, Value,
    ViewInfo, cmd, command_specs, file_access, find_command, guard,
};
use super::{EngineError, Result};

pub(crate) mod closed;
mod documents;
mod edit;
pub(crate) mod effect_watch;
mod execute;
#[cfg(feature = "test-access")]
pub(crate) mod fork;
mod plugin_art;
mod undo;

#[cfg(test)]
pub(crate) use documents::remeasure_tree;
pub(crate) use documents::{
    each_text_in, each_text_in_trees, each_text_where, each_text_with, has_text_where, remeasure_trees, sample_loaded_repeaters, text_trees,
    text_trees_mut,
};
pub(crate) use edit::{
    DragNumbers, Edit, EditValidation, OUT_OF_RANGE, TextAffinity, committed_matrix_transform, drag_numbers, drag_selection, drop_lost_targets,
    finish_snap_candidate, moved_whole, pressed_art_renumbered, previews_copy, retain_drag_items, settle,
};
#[cfg(test)]
pub(crate) use edit::{previews_run, snap_candidate_refreshes};
