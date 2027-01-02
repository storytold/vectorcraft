//! Object → Flatten Transparency: transparent art becomes opaque art that looks the same.
//!
//! The flattening itself, with its options, presets and report, is in `vectorcraft-flatten`, whose
//! items the other commands use from here. This module holds the commands: `ids` or the selection,
//! the undo step and the warnings.
//!
//! Edit → Transparency Flattener Presets: the built-in presets plus the user's, saved with the
//! preferences ([`crate::Prefs::flattener_presets`]); a `preset` named anywhere options are taken
//! finds both.
//!
//! Window → Flattener Preview: the same plan, worked out without rendering, reports what flattening
//! the document would touch ([`FlattenReport`], `flattener.preview`).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};
pub(crate) use vectorcraft_flatten::{
    Clips, FlattenedArt, GAPS_COVERED, GRADIENTS_RASTERIZED, LayersShow, LiveClipWork, OutputNotes, SPOTS_IN_PROCESS, SeparateClippingPiecesError,
    carry, carry_with_wrap, clips_by, drawn_art_shows_transparency, expand_tiles_noting, flatten_document_noting_in,
    flatten_document_noting_undecoded, flatten_expanded_noting_in, flatten_source_noting_in, holds_graphics, in_clipping_path, is_live_group,
    live_instance_warning, mask_drops_on, needs_graphics_art, outline_text_in_place, painted_clipping_piece, painted_piece_holder, raster_scale,
    see_through_images, separate_clipping_pieces, separate_clipping_type, shown_art, shows_faces, with_three_d_art, without_clear_art,
};
pub use vectorcraft_flatten::{FlattenOptions, FlattenReport, FlattenerPreset, Highlight, OverWhite, Overprints, PRESET_EXTS, PRESET_FORMAT, report};
#[cfg(feature = "craft-objects")]
pub(crate) use vectorcraft_flatten::{draws_faces, instance_group, outlined_text, outlined_text_with_marked_graphics};

use super::edit::{outermost, roots_in_paint_order};
use super::{CommandSpec, EngineError, Result, Session, always, bad, cmd, has_doc, named_ids, str_param, switch_or, targets, unique_name_from};

mod commands;
mod options;
mod presets;
mod report;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use vectorcraft_flatten::testing::{flatten_document, flatten_expanded, with_clips_ignored, with_every_region, with_source_preparations};
#[cfg(test)]
pub(crate) use vectorcraft_flatten::{
    INKS_IN_RGB, brush_art_shows_transparency, has_transparent_tile_images, placed_art_shows_transparency, symbol_art_shows_transparency,
    unexpanded_tiles_show_transparency,
};
#[cfg(test)]
pub(crate) fn scratch_constructions() -> usize {
    vectorcraft_flatten::testing::SCRATCH_CONSTRUCTIONS.with(std::cell::Cell::get)
}

pub use commands::specs;
