//! Dialogs, panel code, and helpers for VectorCraft's egui frontend.
//!
//! This code reaches the app through [`HostApp`]. The `vectorcraft-ui-egui` crate implements the trait,
//! re-exports items through modules such as `dialogs` and `panels`, and serves open dialogs each frame.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]
#![warn(missing_docs)]

/// Translate a UI string literal into the language the UI is drawn in (see [`i18n`]).
macro_rules! tl {
    ($s:expr) => {
        $crate::i18n::t($s)
    };
}

/// A UI string literal kept in English here, for code that translates it where it is drawn. The untranslated report lists it
/// with the `tl!` literals.
macro_rules! tl_later {
    ($s:literal) => {
        $s
    };
}

pub mod action_batch;
pub mod action_insert_menu_item;
pub mod action_new;
pub mod action_playback;
pub mod action_select_object;
pub mod action_set_options;
pub mod action_stop;
pub mod action_studio_limit;
pub mod actions;
pub mod addons;
mod app;
pub mod batch;
pub mod brush_delete;
pub mod brush_replace_art;
pub mod caches;
pub mod canvas;
pub mod char_style_options;
pub mod circle_options;
pub mod color_balance;
pub mod color_context;
pub mod composite_fonts;
pub mod confirm;
pub mod control;
pub mod corners;
pub mod curvature_circle_options;
pub mod doc_windows;
pub mod drawing_options;
pub mod duotone;
pub mod edit_selection;
pub mod edit_views;
pub mod effect;
pub mod effect_adjust;
pub mod effect_params;
pub mod effect_rows;
pub mod export_as;
pub mod export_for_screens;
pub mod export_host;
pub mod eyedropper;
pub mod fields;
pub mod file_asks;
pub mod file_row;
pub mod flare_options;
pub mod flatten;
pub mod flattener_presets;
pub mod form;
pub mod free_distort;
pub mod glyph_snap_options;
pub mod graphic_style_options;
pub mod graphics;
pub mod guide_grid;
pub mod halftone;
pub mod halftone_pictures;
pub mod host;
pub mod i18n;
pub mod indexed_color;
pub mod ink_retry;
pub mod io;
pub mod javascript_files;
pub mod keymap;
pub mod layer_color;
pub mod layer_options;
pub mod layers_panel_options;
pub mod lengths;
pub mod liquify;
pub mod live_paint_bucket;
pub mod live_paint_gaps;
pub mod live_paint_selection;
pub mod menus;
pub mod new_color_group;
pub mod new_text_style;
pub mod object_mosaic;
pub mod objects_on_path_options;
pub mod option_form;
pub mod paint_preview;
pub mod panel_drag;
pub mod panels;
pub mod para_style_options;
pub mod pathfinder_options;
pub mod pdf_presets;
pub mod perspective_grid;
pub mod perspective_options;
pub mod perspective_plane;
pub mod perspective_presets;
pub mod pixel_snap_options;
pub mod place;
pub mod placing;
pub mod plugin;
pub mod png_options;
pub mod prefs_dialog;
pub mod preset_keys;
pub mod preset_manager;
pub mod preview;
pub mod preview_folders;
pub mod print_presets;
pub mod psd_options;
pub mod range_note;
pub mod raster_effects;
pub mod rearrange_artboards;
pub mod recolor;
pub mod rename_artboards;
pub mod repeater_options;
pub mod revolve;
pub mod revolve_gizmo;
pub mod revolve_lights;
pub mod rotation_guides;
pub mod row_color;
pub mod saturate;
pub mod save_brush_library;
pub mod save_for_web;
pub mod save_library;
pub mod save_pdf;
pub mod save_style_library;
pub mod save_swatch_library;
pub mod save_symbol_library;
pub mod saved_names;
pub mod screen_color;
pub mod screen_extended;
pub mod screen_formats;
pub mod script_run;
pub mod script_window;
pub mod select_by_path_options;
pub mod set_rules;
pub mod shape_builder_options;
pub mod simplify_slider;
pub mod slices;
pub mod smart_punctuation;
pub mod smooth_slider;
pub mod spot_colors;
pub mod step_repeat;
pub mod svg_options;
pub mod swatch_conflict;
pub mod swatch_options;
pub mod symbol_delete;
pub mod symbolism_options;
pub mod tab_picks;
pub mod text_export;
pub mod theme;
pub mod three_d;
pub mod three_d_classic;
pub mod three_d_materials;
pub mod three_point_arc_options;
pub mod tiff_bmp_tga;
pub mod tile_edge_color;
pub mod tool_options;
pub mod track_cube;
pub mod transform;
pub mod transform_each;
pub mod variables;
pub mod variation;
pub mod warp_effect;

pub use app::{HostApp, HostCalls, HostHooks, HostRecords, OpenDialogs, ThenPath, ThenPicked};

/// The app, as the dialogs name it.
pub type VectorcraftApp = dyn HostApp;
