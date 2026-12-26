//! Dialogs of VectorCraft's egui frontend that build apart from the app.
//!
//! A dialog here reaches the app only through [`HostApp`], which `vectorcraft-ui-egui` implements. That crate re-exports
//! each module at its place under `dialogs`, serves the open dialogs once per frame, and holds the menus and commands
//! that open them.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]
#![warn(missing_docs)]

/// Translate a UI string literal into the language the UI is drawn in (see [`i18n`]).
macro_rules! tl {
    ($s:expr) => {
        $crate::i18n::t($s)
    };
}

mod app;
pub mod batch;
pub mod circle_options;
pub mod confirm;
pub mod curvature_circle_options;
pub mod edit_selection;
pub mod edit_views;
pub mod file_row;
pub mod form;
pub mod graphic_style_options;
pub mod host;
pub mod i18n;
pub mod indexed_color;
pub mod layer_color;
pub mod lengths;
pub mod live_paint_bucket;
pub mod live_paint_gaps;
pub mod live_paint_selection;
pub mod objects_on_path_options;
pub mod option_form;
pub mod pathfinder_options;
pub mod preview;
pub mod save_brush_library;
pub mod save_library;
pub mod save_style_library;
pub mod save_swatch_library;
pub mod save_symbol_library;
pub mod saved_names;
pub mod select_by_path_options;
pub mod shape_builder_options;
pub mod simplify_slider;
pub mod slices;
pub mod smart_punctuation;
pub mod smooth_slider;
pub mod symbol_delete;
pub mod symbolism_options;
pub mod three_point_arc_options;
pub mod tile_edge_color;
pub mod tool_options;
pub mod variation;

pub use app::{HostApp, OpenDialogs};

/// The app, as the dialogs name it.
pub type VectorcraftApp = dyn HostApp;
