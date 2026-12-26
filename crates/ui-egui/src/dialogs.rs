//! Dialogs. Each dialog is a file here that the dialog host owns and shows; [`host`] opens held
//! dialogs, serves every module once per frame and reaches the open ones for automation.

pub use vectorcraft_ui_dialogs::{
    circle_options, live_paint_bucket, live_paint_selection, pathfinder_options, save_brush_library, save_style_library, save_swatch_library,
    save_symbol_library, symbol_delete, three_point_arc_options,
};
pub(crate) use vectorcraft_ui_dialogs::{simplify_slider, smooth_slider, tool_options};

pub mod action_batch;
pub mod action_insert_menu_item;
pub mod action_new;
pub mod action_playback;
pub mod action_select_object;
pub mod action_set_options;
pub(crate) mod action_step;
pub mod action_stop;
pub mod action_studio_limit;
pub(crate) mod actions;
pub(crate) mod artboard_guide_label;
pub mod artboard_options;
pub mod attributes_panel_options;
pub(crate) mod batch;
pub mod blend_options;
pub(crate) mod brush_art_options;
pub mod brush_delete;
pub mod brush_options;
pub mod brush_replace_art;
pub mod bullets_numbering;
mod centerline_preview;
pub mod char_style_options;
pub mod check_spelling;
pub mod color_balance;
mod color_context;
pub mod color_group_options;
pub mod color_guide_options;
pub(crate) mod color_picker;
pub(crate) mod command;
pub(crate) mod compare_fonts;
pub mod composite_fonts;
pub mod confirm;
pub mod corners;
pub mod curvature_circle_options {
    pub use vectorcraft_ui_dialogs::curvature_circle_options::*;

    #[cfg(test)]
    mod tests;
}
pub mod custom_dictionary;
pub mod cut;
pub mod dimension;
mod document_setup;
mod duotone;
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
pub(crate) mod effect_adjust;
pub mod effect_gallery;
pub(crate) mod effect_params;
pub(crate) mod effect_rows;
pub mod envelope;
pub mod eps_options;
pub mod expand;
pub(crate) mod export_as;
mod export_for_screens;
pub(crate) mod export_host;
pub mod eyedropper;
pub mod failed_plugins;
pub mod file_info;
pub mod find_links;
pub mod find_replace;
pub mod flare_options;
pub mod flatten;
pub mod flattener_presets;
pub(crate) mod form {
    pub use vectorcraft_ui_dialogs::form::*;

    #[cfg(test)]
    mod plugin_field_tests;
}
pub(crate) mod free_distort;
pub mod freehand;
pub(crate) mod glyph_snap_options;
pub(crate) mod gradient_stop;
pub mod graph_data;
pub mod graph_design;
pub mod graph_type;
pub mod graphic_style_options {
    pub use vectorcraft_ui_dialogs::graphic_style_options::*;

    #[cfg(test)]
    mod tests;
}
pub mod halftone;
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
pub mod javascript_files;
pub mod justification;
pub mod kinsoku_sets;
pub mod layer_options;
pub mod layers_panel_options;
pub mod liquify;
pub mod live_paint_gaps {
    pub use vectorcraft_ui_dialogs::live_paint_gaps::*;

    #[cfg(test)]
    mod tests;
}
pub mod missing_fonts;
pub mod missing_links;
pub mod navigator_panel_options;
pub mod new_brush;
pub mod new_color_group;
mod new_document;
pub mod new_swatch;
pub mod new_text_style;
pub(crate) mod object_dialogs;
pub mod object_mosaic;
pub mod objects_on_path_options;
pub mod office_export;
pub(crate) mod option_form {
    pub use vectorcraft_ui_dialogs::option_form::*;

    #[cfg(test)]
    pub(super) mod tests;
}
pub mod package;
pub mod para_style_options;
pub(crate) mod path_ops;
pub mod pdf_presets;
pub mod perspective_grid;
pub mod perspective_options;
pub mod perspective_plane;
pub mod perspective_presets;
pub mod pixel_snap_options;
pub mod place;
pub mod placement_options;
pub mod plugin;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod plugin_archive;
pub(crate) mod plugin_files;
mod png_options;
pub(crate) mod preset_manager;
pub(crate) mod preview {
    pub use vectorcraft_ui_dialogs::preview::*;

    #[cfg(test)]
    mod tests;
}
pub(crate) mod preview_folders;
pub mod print;
pub mod print_presets;
pub mod profile_mismatch;
pub mod proof_setup;
pub mod psd_import;
mod psd_options;
pub mod raster_effects;
pub mod rearrange_artboards;
pub mod recolor;
pub mod recolor_preset;
pub mod relink;
pub mod rename_artboards;
pub mod repeater_style;
pub(crate) mod revolve;
pub(crate) mod revolve_gizmo;
pub(crate) mod revolve_lights;
pub mod safe_mode;
pub mod saturate;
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
mod screen_extended;
pub(crate) mod screen_formats;
pub mod script_check;
pub mod script_run;
pub mod script_window;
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
pub mod spot_colors;
pub mod step_repeat;
pub mod svg_filter;
pub(crate) mod svg_options;
pub mod swatch_conflict;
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
pub(crate) mod three_d_classic;
pub(crate) mod three_d_materials;
mod tiff_bmp_tga;
pub mod tile_edge_color {
    pub use vectorcraft_ui_dialogs::tile_edge_color::*;

    #[cfg(test)]
    mod tests;
}
mod tools;
pub mod tracing_presets;
pub(crate) mod track_cube;
pub(crate) mod transform;
pub mod transform_each;
pub mod variables;
pub(crate) mod variation {
    pub use vectorcraft_ui_dialogs::variation::*;

    #[cfg(test)]
    mod tests;
}
pub mod warichu;
mod warp_effect;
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
mod tests_messages;
#[cfg(test)]
mod tests_package;
#[cfg(test)]
mod tests_plugin_export;
#[cfg(test)]
mod tests_plugin_fields;
#[cfg(test)]
mod tests_plugin_files;
#[cfg(test)]
mod tests_plugin_generate;
#[cfg(test)]
mod tests_plugin_import;
#[cfg(test)]
mod tests_plugin_tool;
#[cfg(test)]
mod tests_raster_formats;
#[cfg(test)]
mod tests_raster_supplied_options;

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
mod tests_metafile;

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
mod tests_shortcut_import;

#[cfg(test)]
mod tests_warp;
