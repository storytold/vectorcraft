//! What the engine's commands share with the feature crates below the engine: the layout refresh of edited
//! type, and helpers that make, place and paint art.
//!
//! Nothing here knows a session or reads a command's params. The engine re-exports each item where its
//! commands use it.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod art;
pub mod limits;
pub mod outlines;
mod text_file;
pub mod type_layout;

pub use art::{
    char_stroke_scale, clip_group, default_black, default_white, doc_cms, doc_profiles, each_mut, each_mut_with, fitted_to_labels, is_tiled,
    overrides_tiles, place_override_tiles, placed, placed_as_objects, plain_shape, position_in, scale_layer, unplaced, unplaced_in_shape,
};
pub use text_file::{semicolon_separated, semicolon_separated_sheet, separator_line, tab_separated, utf16_order_without_mark};
