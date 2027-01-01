//! Dialogs. Each dialog is a file here that the dialog host owns and shows; [`host`] opens held
//! dialogs, serves every module once per frame and reaches the open ones for automation.

pub use vectorcraft_ui_dialogs::{
    circle_options, live_paint_bucket, live_paint_selection, pathfinder_options, save_brush_library, save_style_library, save_swatch_library,
    save_symbol_library, symbol_delete, three_point_arc_options,
};
pub(crate) use vectorcraft_ui_dialogs::{row_color, set_rules, simplify_slider, smooth_slider, tool_options};

pub mod action_batch {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::action_batch::testing::*;
    pub use vectorcraft_ui_dialogs::action_batch::*;

    #[cfg(test)]
    mod tests;
}
pub mod action_insert_menu_item {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::action_insert_menu_item::testing::*;
    pub use vectorcraft_ui_dialogs::action_insert_menu_item::*;

    #[cfg(test)]
    mod tests;
}
pub mod action_new {
    pub use vectorcraft_ui_dialogs::action_new::*;

    #[cfg(test)]
    mod tests;
}
pub use vectorcraft_ui_dialogs::action_playback;
pub use vectorcraft_ui_dialogs::action_select_object;
pub use vectorcraft_ui_dialogs::action_set_options;
pub(crate) mod action_step;
pub use vectorcraft_ui_dialogs::action_stop;
pub use vectorcraft_ui_dialogs::action_studio_limit;
pub(crate) use vectorcraft_ui_dialogs::actions;
pub(crate) mod added_fonts;
pub(crate) mod artboard_guide_label;
pub mod artboard_options;
pub mod attributes_panel_options;
pub(crate) mod batch;
pub mod blend_options;
pub(crate) mod brush_art_options;
pub mod brush_delete {
    pub use vectorcraft_ui_dialogs::brush_delete::*;

    #[cfg(test)]
    pub(super) mod tests;
}
pub mod brush_options;
pub mod brush_replace_art {
    pub use vectorcraft_ui_dialogs::brush_replace_art::*;

    #[cfg(test)]
    mod tests;
}
pub mod bullets_numbering;
mod centerline_preview;
pub mod char_style_options {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::char_style_options::testing::*;
    pub use vectorcraft_ui_dialogs::char_style_options::*;

    #[cfg(test)]
    mod tests;
}
pub mod check_spelling;
pub mod color_balance {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::color_balance::testing::*;
    pub use vectorcraft_ui_dialogs::color_balance::*;

    #[cfg(test)]
    mod tests;
}
mod color_context {
    pub use vectorcraft_ui_dialogs::color_context::*;

    #[cfg(test)]
    mod tests;
}
pub mod color_group_options;
pub mod color_guide_options;
pub(crate) mod color_picker;
pub(crate) mod command;
pub(crate) mod compare_fonts;
pub mod composite_fonts;
pub mod confirm;
pub mod corners {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::corners::testing::*;
    pub use vectorcraft_ui_dialogs::corners::*;

    #[cfg(test)]
    mod tests;
}
pub mod curvature_circle_options {
    pub use vectorcraft_ui_dialogs::curvature_circle_options::*;

    #[cfg(test)]
    mod tests;
}
pub mod custom_dictionary;
pub mod cut;
pub mod dimension;
pub(crate) mod document_setup;
mod duotone {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::duotone::testing::*;
    pub use vectorcraft_ui_dialogs::duotone::*;

    #[cfg(test)]
    mod tests;
}
pub mod dxf_import;
pub mod dxf_options;
pub mod edit_selection {
    pub use vectorcraft_ui_dialogs::edit_selection::*;

    #[cfg(test)]
    mod tests;
}
pub mod edit_views {
    pub use vectorcraft_ui_dialogs::edit_views::*;

    #[cfg(test)]
    mod tests;
}
pub(crate) mod effect;
mod offset_preview;
pub(crate) mod effect_adjust {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::effect_adjust::testing::*;
    pub use vectorcraft_ui_dialogs::effect_adjust::*;

    #[cfg(test)]
    mod tests;
}
pub mod effect_gallery;
pub(crate) mod effect_params {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::effect_params::testing::*;
    pub use vectorcraft_ui_dialogs::effect_params::*;
}
pub(crate) mod effect_rows {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::effect_rows::testing::*;
    pub use vectorcraft_ui_dialogs::effect_rows::*;

    #[cfg(test)]
    mod tests;
}
pub mod envelope;
pub mod eps_options;
pub mod expand;
pub(crate) mod export_as;
pub(crate) use vectorcraft_ui_dialogs::export_for_screens;
pub(crate) mod export_host;
pub mod eyedropper {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::eyedropper::testing::*;
    pub use vectorcraft_ui_dialogs::eyedropper::*;

    #[cfg(test)]
    mod tests;
}
pub mod failed_plugins;
pub mod file_info;
pub mod find_links;
pub mod find_replace;
pub mod flare_options {
    pub use vectorcraft_ui_dialogs::flare_options::*;

    #[cfg(test)]
    mod tests;
}
pub mod flatten {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::flatten::testing::*;
    pub use vectorcraft_ui_dialogs::flatten::*;

    #[cfg(test)]
    mod tests;
}
pub mod flattener_presets {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::flattener_presets::testing::*;
    pub use vectorcraft_ui_dialogs::flattener_presets::*;

    #[cfg(test)]
    mod tests;
}
pub(crate) mod form {
    pub use vectorcraft_ui_dialogs::form::*;

    #[cfg(test)]
    mod plugin_field_tests;
}
pub(crate) mod free_distort {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::free_distort::testing::*;
    pub use vectorcraft_ui_dialogs::free_distort::*;

    #[cfg(test)]
    mod tests;
}
pub mod freehand;
pub(crate) use vectorcraft_ui_dialogs::glyph_snap_options;
pub(crate) mod gradient_stop;
pub mod graph_data;
pub mod graph_design;
pub mod graph_type;
pub mod graphic_style_options {
    pub use vectorcraft_ui_dialogs::graphic_style_options::*;

    #[cfg(test)]
    mod tests;
}
pub mod guide_grid {
    pub use vectorcraft_ui_dialogs::guide_grid::*;

    #[cfg(test)]
    mod tests;
}
pub mod halftone {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::halftone::testing::*;
    pub use vectorcraft_ui_dialogs::halftone::*;

    #[cfg(test)]
    mod tests;
}
mod halftone_pictures;
pub(crate) mod host;
pub mod hpgl_options;
pub mod hyphenation;
pub(crate) mod import_opens;
pub mod import_pdf;
pub mod indexed_color {
    pub use vectorcraft_ui_dialogs::indexed_color::*;

    #[cfg(test)]
    mod tests;
}
pub mod javascript_files {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::javascript_files::testing::*;
    pub use vectorcraft_ui_dialogs::javascript_files::*;

    #[cfg(test)]
    mod tests;
}
pub mod justification;
pub mod kinsoku_sets;
pub mod layer_options {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::layer_options::testing::*;
    pub use vectorcraft_ui_dialogs::layer_options::*;

    #[cfg(test)]
    mod tests;
}
pub mod layers_panel_options {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::layers_panel_options::testing::*;
    pub use vectorcraft_ui_dialogs::layers_panel_options::*;

    #[cfg(test)]
    mod tests;
}
pub use vectorcraft_ui_dialogs::liquify;
pub mod live_paint_gaps {
    pub use vectorcraft_ui_dialogs::live_paint_gaps::*;

    #[cfg(test)]
    mod tests;
}
pub mod missing_fonts;
pub mod missing_links;
pub mod mojikumi_sets;
pub mod navigator_panel_options;
pub mod new_brush;
pub use vectorcraft_ui_dialogs::new_color_group;
mod new_document;
pub mod new_swatch;
pub mod new_text_style;
pub(crate) mod object_dialogs;
pub mod object_mosaic {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::object_mosaic::testing::*;
    pub use vectorcraft_ui_dialogs::object_mosaic::*;

    #[cfg(test)]
    mod tests;
}
pub mod objects_on_path_options;
pub mod office_export;
pub(crate) mod option_form {
    pub use vectorcraft_ui_dialogs::option_form::*;

    #[cfg(test)]
    pub(super) mod tests;
}
pub mod package;
pub mod paired_pdf;
pub mod para_style_options;
pub(crate) mod path_ops;
pub mod pdf_presets {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::pdf_presets::testing::*;
    pub use vectorcraft_ui_dialogs::pdf_presets::*;

    #[cfg(test)]
    mod tests;
}
pub use vectorcraft_ui_dialogs::perspective_grid;
pub mod perspective_options {
    pub use vectorcraft_ui_dialogs::perspective_options::*;

    #[cfg(test)]
    mod tests;
}
pub mod perspective_plane {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::perspective_plane::testing::*;
    pub use vectorcraft_ui_dialogs::perspective_plane::*;

    #[cfg(test)]
    mod tests;
}
pub mod perspective_presets {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::perspective_presets::testing::*;
    pub use vectorcraft_ui_dialogs::perspective_presets::*;

    #[cfg(test)]
    mod tests;
}
pub use vectorcraft_ui_dialogs::pixel_snap_options;
pub use vectorcraft_ui_dialogs::place;
pub mod placement_options;
pub mod plugin;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod plugin_archive;
pub(crate) mod plugin_files;
mod png_options;
pub(crate) mod preset_manager {
    pub use vectorcraft_ui_dialogs::preset_manager::*;

    #[cfg(test)]
    mod tests;
}
pub(crate) mod preview {
    pub use vectorcraft_ui_dialogs::preview::*;

    #[cfg(test)]
    mod tests;
}
pub(crate) use vectorcraft_ui_dialogs::preview_folders;
pub mod print;
pub mod print_presets;
pub mod profile_mismatch;
pub mod proof_setup;
pub mod psd_import;
use vectorcraft_ui_dialogs::psd_options;
pub mod raster_effects {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::raster_effects::testing::*;
    pub use vectorcraft_ui_dialogs::raster_effects::*;

    #[cfg(test)]
    mod tests;
}
pub mod rearrange_artboards;
pub mod recolor;
pub mod recolor_preset;
pub mod relink;
pub mod rename_artboards {
    pub use vectorcraft_ui_dialogs::rename_artboards::*;

    #[cfg(test)]
    mod tests;
}
pub use vectorcraft_ui_dialogs::repeater_options;
pub(crate) mod revolve {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::revolve::testing::*;
    pub use vectorcraft_ui_dialogs::revolve::*;

    #[cfg(test)]
    mod tests;
}
pub(crate) mod revolve_gizmo {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::revolve_gizmo::testing::*;
    pub use vectorcraft_ui_dialogs::revolve_gizmo::*;

    #[cfg(test)]
    mod tests;
}
pub mod safe_mode;
pub mod saturate {
    pub use vectorcraft_ui_dialogs::saturate::*;
}
pub mod save_for_web;
#[cfg(test)]
mod save_library {
    mod tests;
}
pub(crate) mod save_options;
pub(crate) mod save_pdf;
pub(crate) mod saved_names {
    pub use vectorcraft_ui_dialogs::saved_names::*;

    #[cfg(test)]
    mod tests;
}
pub(crate) mod screen_formats {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::screen_formats::testing::*;
    pub use vectorcraft_ui_dialogs::screen_formats::*;

    #[cfg(test)]
    mod tests;
}
pub mod script_check;
pub mod script_run;
pub use vectorcraft_ui_dialogs::script_window;
pub mod selection_tool_settings;
pub mod select_by_path_options {
    pub use vectorcraft_ui_dialogs::select_by_path_options::*;

    #[cfg(test)]
    mod tests;
}
pub mod shape_builder_options {
    pub use vectorcraft_ui_dialogs::shape_builder_options::*;

    #[cfg(test)]
    mod tests;
}
pub(crate) mod shapes;
mod shared;
pub(crate) mod shared_hooks;
mod shared_impls;
pub mod shortcut_import;
pub mod slices {
    pub use vectorcraft_ui_dialogs::slices::*;

    #[cfg(test)]
    mod tests;
}
pub mod smart_punctuation {
    pub use vectorcraft_ui_dialogs::smart_punctuation::*;

    #[cfg(test)]
    mod tests;
}
pub use vectorcraft_ui_dialogs::spot_colors;
pub mod step_repeat {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::step_repeat::testing::*;
    pub use vectorcraft_ui_dialogs::step_repeat::*;

    #[cfg(test)]
    mod tests;
}
pub mod svg_filter;
pub(crate) mod svg_options;
pub mod swatch_conflict {
    pub use vectorcraft_ui_dialogs::swatch_conflict::*;
}
pub mod swatch_options;
pub mod symbol_options;
pub mod symbolism_options {
    pub use vectorcraft_ui_dialogs::symbolism_options::*;

    #[cfg(test)]
    mod tests;
}
pub mod tate_chu_yoko;
mod text_export;
pub mod text_import;
mod text_range_picker;
pub(crate) mod three_d;
pub(crate) mod three_d_classic {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::three_d_classic::testing::*;
    pub use vectorcraft_ui_dialogs::three_d_classic::*;

    #[cfg(test)]
    mod tests;
}
pub(crate) mod three_d_materials {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::three_d_materials::testing::*;
    pub use vectorcraft_ui_dialogs::three_d_materials::*;

    #[cfg(test)]
    mod tests;
}
use vectorcraft_ui_dialogs::tiff_bmp_tga;
pub mod tile_edge_color {
    pub use vectorcraft_ui_dialogs::tile_edge_color::*;

    #[cfg(test)]
    mod tests;
}
mod tools;
pub mod tracing_presets;
#[cfg(test)]
mod track_cube {
    use vectorcraft_ui_dialogs::track_cube::testing::*;

    mod precision_tests;
}
pub(crate) mod transform {
    pub use vectorcraft_ui_dialogs::transform::*;

    #[cfg(test)]
    mod tests;
}
pub mod transform_each {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::transform_each::testing::*;
    pub use vectorcraft_ui_dialogs::transform_each::*;

    #[cfg(test)]
    mod tests;
}
pub mod variables {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::variables::testing::*;
    pub use vectorcraft_ui_dialogs::variables::*;

    #[cfg(test)]
    mod tests;
}
pub(crate) mod variation {
    pub use vectorcraft_ui_dialogs::variation::*;

    #[cfg(test)]
    mod tests;
}
pub mod warichu;
use vectorcraft_ui_dialogs::warp_effect;
pub mod width_point;
pub mod workspace_options;

pub use document_setup::open as open_document_setup;
pub use effect::open as open_effect_dialog;
pub(crate) use effect_params::{FILM_GRAIN_FIELDS, PAINT_DAUB_BRUSH_TYPE_LABELS};
pub use export_as::{export_selection, open as open_export_as};
pub(crate) use export_for_screens::drop_unread_screen_settings;
pub use export_for_screens::open as open_export_for_screens;
pub(crate) use export_for_screens::{
    ExportForScreensDialog, drop_preset as drop_screens_preset, open_assets as open_export_for_screens_assets, saved_options as screen_saved_options,
    saved_rows as screen_saved_rows,
};
pub(crate) use new_document::preset_name;
pub use new_document::{create_without_dialog as new_document_without_dialog, open as open_new_document};
pub(crate) use shared::install_catalogs;
pub use text_range_picker::open as open_color_picker;

/// The words the window's shell shows its dialogs under: the rows of the open dialogs whose framework words VectorCraft
/// changes for now (`print::title_words`, `new_document::name_words`), or `None` when no such dialog is open.
pub(crate) fn shell_words(app: &crate::VectorcraftApp) -> Option<craft::ui::runtime::env::WordRows> {
    [print::title_words(app), new_document::name_words(app)]
        .into_iter()
        .flatten()
        .reduce(|rows, more| more.iter().fold(rows, |rows, (word, text)| rows.row(word, text)))
}
pub use png_options::open as open_raster_options;
pub(crate) use png_options::{open_with as open_raster_options_with_selection, scale_ppi};
pub use save_pdf::{open as open_save_pdf, open_preset as open_pdf_preset};
pub use tools::open_tool_dialog;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_accessibility;
#[cfg(test)]
mod tests_export;
#[cfg(test)]
mod tests_export_selection;
#[cfg(test)]
mod tests_import_pdf;
#[cfg(test)]
mod tests_moved_path;
#[cfg(test)]
mod tests_package;
#[cfg(test)]
mod tests_plugin_export;
#[cfg(test)]
mod tests_plugin_fields;
#[cfg(test)]
mod tests_plugin_import;
#[cfg(test)]
mod tests_plugin_tool;
#[cfg(test)]
mod tests_raster_formats;
#[cfg(test)]
mod tests_tool_reset;

#[cfg(test)]
mod tests_custom_rows;
#[cfg(test)]
mod tests_dxf;
#[cfg(test)]
mod tests_screen_assets;
#[cfg(test)]
mod tests_screens;
#[cfg(test)]
mod tests_screens_extended;

#[cfg(test)]
mod tests_eps;

#[cfg(test)]
mod tests_hpgl;

#[cfg(test)]
mod tests_tiff_bmp_tga;

#[cfg(test)]
mod tests_psd;

#[cfg(test)]
mod tests_print;

#[cfg(test)]
mod tests_print_ppd;

#[cfg(test)]
mod tests_print_presets;

#[cfg(test)]
mod tests_print_advanced;

#[cfg(test)]
mod tests_perspective;

#[cfg(test)]
mod tests_modal;

#[cfg(test)]
mod tests_rectangular_grid;

#[cfg(test)]
mod tests_refused_values;

#[cfg(test)]
mod tests_shortcut_import;

#[cfg(test)]
mod tests_warp;
