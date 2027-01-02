//! Document file I/O for every frontend (desktop, web, CLI, control channel, headless MCP): open,
//! save, export and serialize by path or bytes (base64), the format table, `command.batch` and
//! `action.batch` (the Actions panel menu's Batch…).
//!
//! - `load`: `document.open` (native, legacy, SVG/SVGZ, PDF/.ai/.ait, DXF, HP-GL, raster images).
//! - `losses`: what reading each of a document's files left out, which a write over it would lose.
//! - `action_batch`: play an action on every file in a folder or every data set.
//! - `encode`: one encoder per writable format, with typed options parsed from the params.
//! - `svg`: the SVG Options (styling, fonts, images, object ids, artboards…).
//! - `export`: `document.export` / `serialize` / `exportSelection` / `exportForOffice`.
//! - `screens`: Export for Screens (`document.exportForScreens`, `document.exportSettings`); `zip`
//!   packs its files as one download, and reads the files of Word documents placed as type.
//! - `save`: `document.save`, Save As / a Copy / as Template, New from Template, Revert and the
//!   per-format options (`file.formatOptions`); [`save_with`] is the one save path of every frontend.
//! - `pdf`: PDF settings and presets for every PDF export, `document.exportPdf`.
//! - `pdfimport`: the PDF pages, box and password `document.open` and Place read, `document.pdfInfo`.
//! - `outlines`: type as outlines in all the art of a document read from an editor's own copy.
//! - `pattern_repeats`: the warning of raster files about a pattern fill that lacks repeats of its art.
//! - `dxf`: DXF and DWG export options, `document.exportDxf`, and the formats that can't be written (PageMaker).
//! - `eps`: EPS export options (flattened transparency, previews, the embedded document), `document.exportEps`.
//! - `dxfimport`: the DXF options `document.open` and Place read, `document.dxfInfo`.
//! - `metafile`: EMF and WMF export, open and place; PICT and CGM open and place.
//! - `cmx`: `.cmx` export (a page for each chosen artboard, a layer for each layer with art on it).
//! - `hpgl`: HP-GL export options and plots.
//! - `importer`: files that importer plug-ins open (`document.open {importer}`, and extensions no
//!   built-in format reads).
//! - `in_order`: BMP, Targa, PCX and Pixar files, read a part at a time.
//! - `mesh3d`: 3D assets as OBJ, glTF, USDA and USDZ mesh files (`assets.export3D`).
//!
//! `vectorcraft-import` decodes the files that need no session: images, PSD layers, `.pcraft`,
//! Affinity, FreeHand and `.cdr` documents.
//!
//! [`FORMATS`] is the single list of formats (append-only); open dialogs use [`open_filters`],
//! agents query `document.formats`.

mod action_batch;
mod batch;
mod bundles;
mod cmx;
mod crop;
pub mod dxf;
pub mod dxfimport;
mod encode;
pub mod eps;
mod export;
pub(crate) use freehand::{freehand_font, seat_shape};

/// The bytes after which a file that is read whole is refused when it is a FreeHand drawing. Where the
/// free memory is known, a drawing may have any number of chunks, so this is `usize::MAX`. Elsewhere, as
/// in the web app, a drawing is one chunk, and this is the limit of its reader.
pub fn freehand_input_limit() -> usize {
    match vectorcraft_doc::source::free_memory() {
        Some(_) if !cfg!(target_family = "wasm") => usize::MAX,
        _ => vectorcraft_freehand::Limits::default().max_input,
    }
}
pub(crate) mod imagemap;
mod imagepolicy;
pub use imagepolicy::ImagePolicies;
pub(crate) use imagepolicy::{keep_policy_note, linked_colors, note_untagged, rgb_icc, set_shown_profile, unusable_profile_note};
pub(crate) mod importer;
pub use importer::MAX_HELD_DRAWING;
mod in_order;
mod legacy_ai;
mod load;
mod losses;
mod mesh3d;
pub(crate) use load::{
    MAX_RASTER_ALLOC, file_clipped, fit_in_edited_fonts, fitted_in_story_fonts, has_dcs_identity, image_clip, in_story_fonts, name_story_fonts,
    pixels_png, preview_dcs_clip, preview_dcs_key, preview_dcs_stamps, preview_with_clip, preview_with_metadata, reflow_edited_threads,
    reflow_threads_keeping_file_fonts, size_note,
};
pub mod hpgl;
mod metafile;
mod naming;
mod native;
mod outlines;
mod own_file;
mod pattern_repeats;
pub(crate) use pattern_repeats::repeats_left_out_warning;
#[cfg(test)]
pub(crate) use pattern_repeats::{PATTERN_REPEATS_LEFT_OUT, shadowed_tile_fill};
pub mod pdf;
mod pdfimport;
pub mod progress;
mod psdinfo;
mod reader;
mod save;
mod screens;
mod screens_last;
mod svg;
mod text;
mod tiffread;
pub use vectorcraft_zip as zip;

use serde_json::{Value, json};
#[cfg(test)]
use vectorcraft_import::test_access::{jp2read, pcraftread, pcxread, psdlayers, pxrread};
use vectorcraft_import::{affinity, avifread, cdr, freehand, heifread, psdcomps, psdslices, tgaread};
#[cfg(not(test))]
use vectorcraft_import::{jp2read, pcraftread, pcxread, psdlayers, pxrread};
pub use vectorcraft_import::{jxlread, pngtext, ppi, psdread};

pub(crate) use action_batch::action_step;
pub use action_batch::batch_overwrites_one_file;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use action_batch::normalized_absolute_path;
pub(crate) use batch::{
    CONTINUES_ACTION, DISCARDED_PREVIEW, KEEP_NEW_ART_PAINTS, PREVIEW_KEPT_ART, PREVIEW_OUTPUT_ONLY, PREVIEW_OUTPUT_RECORDED, REMEMBERS_EACH_PAINT,
    REPEAT_COMMITTED_TRANSFORM, RESTORED_SELECTION, can_switch_document, checked_shape_trail_steps, draw_shape_trail, is_shape_trail,
    restores_selection, save_without_file, skipped_restoration,
};
pub use dxf::{UNSUPPORTED, Unsupported, unsupported, write_hint};
pub use encode::{
    ARTBOARD_PARAMS, ArtboardPick, EDITING_LEFT_OUT, Encoded, Note, NoteKind, encode, encode_all, encode_all_with_base, encode_with_notes,
    encode_with_warnings, export_art_bounds, note_texts, output_art_bounds, writes_native,
};
pub(crate) use encode::{anti_alias, background, encode_with_notes_and_base, encode_with_warnings_and_base, folder_of, with_single_artboard};
pub(crate) use export::{
    EXPORT_PARAMS, HeldArt, HiddenArtwork, ObjectCrops, OutputCrops, drawn_definitions, drawn_ids, ids_with_masks, shown_art, shows_blend_left_out,
    shows_incomplete_effect,
};
pub use export::{
    NativeSelection, encode_native_into, expand_export_presets, export_doc, export_source, for_format, selection_doc, selection_page_params,
    unused_option_notes, write_native_with,
};
pub(crate) use export::{
    contour_warnings_over, counting_cuts_over, flattened_contour_warnings_over, include_artboard_fill, keep_clip_outline, png_dimensions,
    rasterize_band_fallback_over, uncut_strokes_warning_over, writes_blend_loss,
};
pub(crate) use load::clear_resolved_preview_notices;
pub(crate) use load::decode_native_file;
use load::err;
pub(crate) use load::import_svg;
use load::is_loss_of;
pub(crate) use load::is_placeholder;
pub(crate) use load::is_raster_image;
pub(crate) use load::load_library_document;
pub(crate) use load::load_shared_with_pdf;
pub(crate) use load::load_source;
pub(crate) use load::load_source_with;
pub(crate) use load::open_stored;
pub(crate) use load::page_or_editing_data;
pub(crate) use load::recover_type_sizes;
pub(crate) use load::samples_png;
pub(crate) use load::source;
pub(crate) use load::wait_for_native_type_fonts;
pub use load::{
    FileBytes, KEPT_LINKS, Loaded, OLD_INK_COLORS, RasterImage, ReadFile, ReadFrom, TemplatePrefs, check_opens_placeholder,
    check_opens_without_pdf_part, detect, detects_readable, file_name, gives_import_options, load, load_with, open_bytes, open_bytes_with, open_read,
    open_template, raster_image, read_file_for_open, read_for_open, read_for_open_asking, read_for_template, read_input_for_open,
    read_input_for_template, read_open_file_for_open, read_shared_for_open, read_shared_for_template, read_stamped_for_open, share_file,
    texture_image, trimmed,
};
pub(crate) use load::{InkColors, kept_bytes, lost_images, with_ink_colors};
pub(crate) use load::{KnownFiles, check_files_not_lossy_overwrite, check_not_lossy_overwrite};
pub(crate) use load::{
    PSD_KEEP_SPOTS, PSD_LAYERS_UNREAD, PSD_MERGED_AFTER_SPOT_DAMAGE, psd_comp_spot_note, psd_composite, psd_composite_before_layers, psd_spot_image,
};
use load::{check_drawing_kept, check_losses_kept};
pub(crate) use load::{image_to_place, listed_losses, page_to_place, psd_image, recognized};
pub use load::{losses_summary, lossy_source, overwrite_losses, same_file, source_overwrite_losses};
pub use losses::{FileLosses, LossySource, MAX_ACKNOWLEDGED, MAX_OTHER_FILES, OtherLosses, check_acknowledge_loss};
#[cfg(test)]
pub(crate) use mesh3d::MAX_TEXTURE_PIXELS;
pub use mesh3d::{DEFAULT_FORMAT_3D, FORMATS_3D, draws_textures, format_3d_label};
pub(crate) use mesh3d::{
    LibrarySurfaces, TEXTURE_SIZE, TEXTURE_SIZES, Texture, TextureBudget, TextureReads, image_maps, may_match_larger, mesh_file_names, mesh_files_in,
    textures,
};
pub use naming::{NameParts as FileNameParts, parse_date as parse_file_date, render as render_file_name, uses_clock as screen_name_uses_clock};
#[cfg(test)]
pub(crate) use native::preview_png;
pub(super) use native::save_attachment;
pub(crate) use native::small_preview_png;
pub use native::{BEYOND_CANVAS, with_compression_pref};
#[cfg(not(target_arch = "wasm32"))]
pub use own_file::write_atomic;
pub use own_file::{OwnFile, OwnFileCell, comparing_own_file, one_file};
pub(crate) use own_file::{check_replaceable, over_own_file_at, will_write_beside};
pub(crate) use pdfimport::opened_page_document;
pub use pdfimport::{LoadOptions, any_page_holds_art, carries_copy, page_document, pages_can_link, pages_hold_art, shared_page_document};
pub(crate) use psdcomps::chosen as psd_chosen_comp;
pub use psdcomps::{CompChoice as PsdCompChoice, LayerComp as PsdLayerComp, comps as psd_layer_comps};
pub(crate) use psdlayers::import_active as psd_layers;
pub use psdlayers::{LAYER_WARNINGS as PSD_LAYER_WARNINGS, MERGED_WARNING as PSD_MERGED_WARNING, PsdInfo, info as psd_info};
pub(crate) use psdread::SpotError;
pub(crate) use psdread::uses_cmyk_context as psd_uses_cmyk_context;
pub(crate) use psdslices::over as psd_slices;
pub(crate) use reader::read_library_file;
pub use reader::{FileInput, OpenFile, Read, ReadImage, ReadSource, Reader, Reading, file_opens_in_parts, imports_in_parts, opens_in_parts};
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use save::COPY_INCOMPLETE;
pub use save::{
    SAVE_FORMATS, SaveJob, SaveMode, SavePlan, SavedFile, StreamWrite, TEMPLATE_FORMATS, add_save_warnings, check_not_open_elsewhere, dialog_folder,
    documents_dialog_folder, export_folder, file_reads, leave_out_unreadable_save_paths, reads_option as save_reads_option, remembered_save_options,
    save_filters, save_format, save_job, save_plan, save_with, saves_library_graphic, stamp_save_dates, template_filters, templates_dialog_folder,
    templates_folder,
};
pub(crate) use save::{job_for, save_to_new_names, tells_of_previews};
pub use screens::{
    OFF_ARTBOARDS as SCREEN_OFF_ARTBOARDS, PAST_ARTBOARD as SCREEN_PAST_ARTBOARD, PRESET_FILE_EXTS as SCREEN_EXPORT_PRESET_EXTS,
    PRESET_FILE_FORMAT as SCREEN_EXPORT_PRESET_FORMAT, PRESET_KEYS as SCREEN_EXPORT_PRESET_KEYS, PRESETS as SCREEN_PRESETS,
    SHARED_KEYS as SCREEN_SETTINGS_KEYS, ScreenExport, ScreenExportPreset, ScreenExportSettings, ScreenSize,
    builtin_presets as screen_export_builtin_presets, file_names as screen_file_names, first_file as screen_first_file,
    first_file_at as screen_first_file_at, layers_with_art as screen_layers_with_art, naming_time as screen_naming_time,
    preset_list as screen_export_preset_list, preset_rows as screen_preset_rows, readable_settings as readable_screen_settings,
    validate_naming as validate_screen_naming, written_stem,
};
pub(crate) use screens::{
    PARAM_KEYS as SCREEN_PARAM_KEYS, REMEMBER_ONLY as SCREEN_EXPORT_REMEMBER_ONLY, ROW_KEYS as SCREEN_ROW_KEYS,
    check_settings as check_screen_settings, export as export_screens, file_names_of as screen_file_names_of, fold, is_row_key as is_screen_row_key,
    safe_file_name, sharing_names as sharing_screen_names, store_settings as store_screen_settings, with_export_preset as with_screen_export_preset,
    writes as writes_for_screens,
};
pub(crate) use screens_last::first_folders as first_screen_folders;
pub(crate) use svg::{
    art_page_bounds as svg_art_page_bounds, lost_artboards_warning as svg_lost_artboards_warning, preserves_editing as svg_preserves_editing,
};
pub use vectorcraft_import::psdsource::PsdSource;

/// Does a save in `format` (a format id) with options `p` write a legacy version 7 `.ai` file,
/// which holds the artboards its own options pick? An unknown version counts as one.
pub(crate) fn saves_legacy_ai(format: &str, p: &serde_json::Value) -> bool {
    format == "ai" && formats::format(format).is_none_or(|f| legacy_ai::wanted("file.saveAs", f, p).unwrap_or(true))
}
pub use svg::options_map as svg_options;

use super::{CommandSpec, Result, Session, always, bad, cmd, has_doc, has_selection};
use crate::EngineError;

/// Converts a cancellation message of the PSD reader's layer comps or slices to the engine's
/// cancellation error.
pub(super) fn psd_comp_cancelled(error: &str) -> Option<EngineError> {
    let cancelled = vectorcraft_doc::cancel::Cancelled;
    (error == cancelled.to_string()).then_some(cancelled.into())
}

mod access;
mod commands;
mod data_file;
mod export_names;
mod formats;
mod new_names;

pub use data_file::check_data_file;
pub(crate) use data_file::{DataFiles, write_data_file};

pub use new_names::{NewNames, asking_if_taken, asks_about_taken, expect_new, expects_new, settle_new};

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use access::FILES_READ;
pub(crate) use access::check_svg_source_images;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use access::list_dir;
pub(crate) use access::write_export_file;
#[cfg(not(target_arch = "wasm32"))]
pub use access::write_new_file_with;
pub(crate) use access::{
    READ_TOO_LARGE, check_document_data, check_images_in, check_scripts_of, read_limit, set_read_limit, with_read_limit,
    with_readable_settings_folder,
};
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use access::{SCRIPT_OPEN_MAX_BYTES, SCRIPT_OPEN_TOO_LARGE};
pub use access::{
    check_document_prefix, check_linked_images, check_linked_scripts, document_prefix_limit, importer_probe, importer_reach, naming_copies_left,
    past_importer_limit, read_document_stream, read_document_stream_for, refuse_read_only, write_file_with, write_save_file, write_save_file_with,
};

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests_readonly;
use access::naming_kept_copies;
#[cfg(any(unix, windows))]
pub(crate) use access::naming_refused;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use access::{FOLDERS_SILENT, WRITES_LEAVE};
pub(crate) use access::{
    Left, UNNAMED, WriteFailed, absolute_path, create_dir, create_dir_noted, document_path, file_created, file_stamp, folder_flushed, hash_file,
    naming_as, naming_in_error, read_document_file, read_file, read_file_head, shown_link, shown_path, source_stamp, write_file, write_file_leaving,
    write_new_file,
};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use access::{Placed, copy_new, file_metadata, hash_file_from_metadata, hash_read_allowed};
pub(crate) use access::{can_read, file_sha256, same_contents};
#[cfg(all(test, windows))]
pub(crate) use access::{document_path_on, document_path_with};
#[cfg(test)]
pub(crate) use access::{drive_share_of, share_of};
#[cfg(test)]
pub(crate) use access::{drive_share_path, share_path, touched};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use access::{may_read, may_write};
pub use commands::specs;

/// An export failure for a folder obtained from saved settings: hide its path outside the read roots.
pub fn name_export_error(error: EngineError, folder: &str) -> EngineError {
    access::naming_in_error(error, folder)
}

pub use export_names::{
    ReplaceCheck, artboard_file_names, export_destination_key, in_document_portal, portal_grants_only, replaced, with_black_output,
};
pub(crate) use export_names::{
    artboard_file_names_keeping_dots, default_name, merge, replaces_reply, unique_file_names_keeping_dots, write_kept_or_return, write_or_return,
};
use export_names::{distinct_names_by, write_encoded};
use formats::{ARTBOARD, ARTBOARDS, RANGE, USE_ARTBOARDS, import_name, writable};
pub use formats::{
    DOC_EXTS, DOCX_EXTS, DialogFilter, FORMATS, Format, FormatOption, OPEN_EXTS, PLACE_EXTS, RTF_EXTS, TEXT_DOCUMENT_EXTS, TEXT_EXTS,
    UNASSOCIATED_EXTS, builtin_open_filters, export_extensions, extension, file_stem, format, format_for_name, has_own_title, importer_formats,
    label_sort_key, library_open_filters, open_extensions, open_exts, open_filters, open_filters_with, opens_as_other, opens_with_importer,
    place_dialog_filters, place_exts, place_filters, places_with_importer, plugin_formats, read_extensions, read_formats, readable_format,
    readable_format_for_name, reads_as_dwg, title_file_stem, title_stem, titled_for_export, unwritten_in_this_build, writable_format,
    written_formats,
};
pub(crate) use formats::{DOC_FILE, DOCX_FILE, RTF_FILE, TEXT_FILE, described, is_own_title, reads, writes};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_artboard_fill;
#[cfg(test)]
mod tests_brushpage;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests_bundles;
#[cfg(test)]
mod tests_cdr;
#[cfg(test)]
mod tests_drawinginks;
#[cfg(test)]
mod tests_freehand;
#[cfg(test)]
mod tests_pdf;
#[cfg(test)]
mod tests_pdfedit;
#[cfg(test)]
mod tests_pdfimport;
#[cfg(test)]
mod tests_svg;
#[cfg(test)]
mod tests_svgedit;

#[cfg(test)]
mod tests_raster;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests_reader;

#[cfg(test)]
mod tests_exportas;

#[cfg(test)]
mod tests_jpeg;

#[cfg(test)]
mod tests_palette;

#[cfg(test)]
mod tests_batch;
#[cfg(test)]
mod tests_screens;
#[cfg(test)]
mod tests_selexport;
#[cfg(test)]
mod tests_text;

#[cfg(test)]
mod tests_dxf;

#[cfg(test)]
mod tests_svgenc;
#[cfg(test)]
mod tests_svgimport;

#[cfg(test)]
mod tests_eps;

#[cfg(test)]
mod tests_dwgimport;
#[cfg(test)]
mod tests_dxfimport;
#[cfg(test)]
mod tests_dxfxref;
#[cfg(test)]
mod tests_metafile;

#[cfg(test)]
mod tests_tiffbmp;

#[cfg(test)]
mod tests_pdfx;
#[cfg(test)]
mod tests_psd;
#[cfg(test)]
mod tests_psdlayers;
#[cfg(test)]
pub(crate) mod tests_psdread;

#[cfg(test)]
mod tests_avifread;
#[cfg(test)]
mod tests_heifread;
#[cfg(test)]
mod tests_jp2read;
#[cfg(test)]
mod tests_pcraftread;
#[cfg(test)]
mod tests_pcxread;
#[cfg(test)]
mod tests_pxrread;

#[cfg(test)]
mod tests_epsimport;

#[cfg(test)]
mod tests_aiimport;

#[cfg(test)]
mod tests_outlines;

#[cfg(test)]
mod tests_pdfwebview;

#[cfg(test)]
mod tests_pdf13;
