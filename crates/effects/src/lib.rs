//! VectorCraft live effects (Illustrator's Effect menu).
//!
//! Effects live in appearance stacks as [`Effect`] `{id, params, visible}` records. This crate
//! interprets them:
//!
//! - **Geometry effects** (Distort & Transform, Path, Convert to Shape, Round Corners, Scribble,
//!   Warp) rewrite a path: [`apply_geometry`] evaluates them in stack order.
//! - **Raster effects** (Drop Shadow, Inner/Outer Glow, Feather, Gaussian Blur, Rasterize, and the
//!   Photoshop-style filters of [`pixel`]: Radial Blur, Smart Blur, Color Halftone, Crystallize, Mezzotint, Pointillize, Halftone Pattern,
//!   Unsharp Mask and Glowing Edges, and the SVG filters of [`svg_filter`]) are described by
//!   [`raster_effects`] and painted by the renderer; [`outset`] says how far they reach beyond
//!   the geometry.
//! - **Stroke geometry** ([`stroke`]): arrowheads, dash patterns and width profiles, shared by the
//!   renderer, the exporters and Outline Stroke.
//! - [`effect_catalog`] lists every effect with its menu path, parameter documentation and
//!   default values. Missing parameters always fall back to those defaults.
//! - [`reshape`] applies geometry effects to type, images, symbol instances and live objects
//!   through their outlines.
//! - [`evaluate_container`] turns a group's or layer's own fills, strokes and geometry effects into
//!   art painting its members (its raster effects then apply to the composite).
//! - [`clip_outline`] is the region a clip group clips to, shared by the renderer and the SVG and
//!   PDF writers.
//! - [`preview`] measures objects as they are drawn, with their geometry effects (Use Preview
//!   Bounds).
//! - **Plug-in effects** (`plugin.<plug-in id>`, Effect › Plug-ins) are geometry effects run by an
//!   installed WebAssembly plug-in (`vectorcraft-plugins`); [`effect_info`] describes them like
//!   built-in ones, and an effect whose plug-in isn't installed leaves the geometry as it is.
//! - **Colour adjustments** (Brightness/Contrast, Curves, Levels, Hue/Saturation, Shift to Color,
//!   Temperature/Tint) recolour what an object paints with: [`adjust`] evaluates them for the
//!   renderer and the exporters.
//!
//! Everything is deterministic: "random" effects (Roughen, Tweak, Scribble) use a seeded hash
//! noise (`seed` parameter, default 0); the random Pixelate filters hash their pattern's cells,
//! anchored at the object's centre.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod addons;
mod adjust;
mod bake;
mod brush_box;
mod brush_overprint;
pub mod carry;
mod choices;
mod clip;
pub mod contour;
pub mod dataurl;
mod distort;
mod drawn;
mod group;
mod lighting;
mod lighting_presets;
mod live;
mod marks;
mod member_images;
mod offset;
pub mod open_operands;
mod passes;
mod piece_boxes;
pub mod pixel;
mod placed;
mod placed_image;
mod placement;
pub mod preview;
mod raster;
pub mod render_allowance;
mod reshape;
mod revolve;
mod solids;
pub mod stroke;
mod stylize;
pub mod svg_filter;
mod tile_work;
mod touching;
pub mod trap;
mod type_combine;
mod type_overlap;
mod type_paths;
mod type_reach;
mod type_room;
mod type_rows;
mod util;
pub mod vector_bevel;
mod warp;
mod warp_pieces;
mod work;

#[cfg(test)]
mod tests;

use craft_geom::{BezPath, FillRule, PathData, Rect};
use serde_json::{Map, Value, json};
use vectorcraft_doc::{Appearance, AppearanceItem, Effect, Node, NodeKind, StrokeLayer};

pub use adjust::{
    ADJUSTMENTS, ADJUSTMENTS_LEFT_OUT, CHANNELS, CURVE_POINT_LIMIT, ColorMap, ImageHook, RecoloredImage, SPOT_PLATES_RECOLORED, adjust,
    adjust_evaluated_art, adjust_in_document, adjusted_image_counts, adjustments_left_out, adjusts_evaluated_art, color_map, curve_at, curve_points,
    evaluate_to_adjust, has_adjustment, hide_adjustments, holds_adjustment, is_adjustment, is_channel, normalized_curve_points,
    restore_adjusted_image_counts, spot_plates_recolored, with_recolored_images,
};
#[doc(hidden)]
pub use bake::with_repeater_allowance;
pub use bake::{
    ART_LEFT_OUT, ArtAllowance, BLEND_STEPS_LEFT_OUT, BakedCopies, BrushArtBaker, ClipLimit, GROUP_EFFECTS_LEFT_OUT, IncompleteResources,
    REPEATER_UNDISTORTED, RasterStagingWork, StrokeArt, UndistortedCopies, WrittenArt, WrittenLayers, art_left_out, bake_appearance, bake_art,
    bake_art_within, bake_container_appearance, bake_copies_again, bake_document, bake_document_leaving_files, bake_document_leaving_files_within,
    bake_document_placing_symbols, bake_document_placing_symbols_by_layer, bake_document_without_masks, bake_isolated_document, bake_type_appearance,
    blend_steps_left_out, blends_left_out_since, builds_faces, copied_size, count_effects_left_incomplete, drawn_container_before_raster,
    drawn_definitions, drawn_files, drawn_patterns, draws_live_brush_art, draws_members, draws_without_knockout, evaluating_before_raster,
    expand_art, expand_carrying_solids, expand_finding_undistorted, expand_leaf, expand_leaf_rows, expand_leaf_solids,
    expand_with_undistorted_copies, finding_gradient_meshes, fresh_ids, fresh_ids_with, group_effects_kept, group_effects_left_out, hoists_blend,
    holds_copying_effects, holds_distorted_repeater, in_faces, incomplete_in_isolated_document, inline_placement_key, inline_symbols,
    is_undistorted_group, keep_knockout_element, keeping_failed_outlines, keeping_spot_blends, keeps_spot_blends, keeps_spot_blends_in_scope,
    layers_left_incomplete, leaves_effect_incomplete, list_face_readers, needs_bake, needs_reshaping, paints_twice,
    paints_type_in_more_than_one_look, paints_with_a_brush, preserving_shared_mask_ids, raster_staging_losses, raster_staging_work,
    replay_raster_staging_losses, reserved_symbol_names, resources_left_incomplete, separate_type_path, settle_document_pieces, settle_object_pieces,
    settle_object_pieces_in, take_group_effects, take_live_effects, try_bake_appearance, try_bake_appearance_noting_meshes, with_copied_anchor_limit,
    with_own_inline_symbols, without_slice_clips, written_anchors,
};
pub use bake::{
    ClipRoom, HiddenClips, MeasuredClips, OpenedClip, bake_art_for_export_within, clip_copies, clip_copies_pass_limit, clip_region,
    clip_without_copies, clips_by_copies, drawn_clip, layers_with_open_clips, measured_layers_without_clip_copies, measured_without_clip_copies,
    open_copied_clips, sized_clip_copies_pass_limit,
};
pub use bake::{UNMEASURED_REACH, adjusted_image_losses};
pub use brush_box::{BrushBox, brush_art_box};
pub use brush_overprint::{darken_overprinting_art, drawn_brush_pieces};
pub use choices::{ChoiceWords, choice_words};
pub use clip::{
    ElementSeams, PieceAlpha, WarpSeams, blends_with_its_group, clip_has_effects, clip_members, clip_outline, clip_outline_for_output,
    clip_paint_effects, clip_paints, clip_paints_kept, clipped_warp_piece, clips_partly, expand_clipping, expanded_clip, geometric_clip_outline,
    intersect as intersect_regions, knockout_outline_box, knockout_silhouette, moved_clip_region, outline_clip_glyphs,
    paints_within_knockout_outline, reads_strokes, reshaped_clip_outline, shown_clip_paint, shows_linked_stand_in, shows_white, unread_warp_pieces,
    warp_pieces_show_through, warp_pieces_translucent, without_clipped_raster,
};
pub use distort::{
    TransformGrowth, edit_settled, forget_reference_maps, has_reference_maps, keep_reference_maps, moves_patterns, pick_reference,
    same_reference_maps, transform_growth, transform_move, valid_placement_map,
};
pub use drawn::{BrushArt, MAX_LOOKED_AT, any_blend_step, art_draws, crop_marks_draw, item_draws};
pub use group::{
    OutlineHook, OwnPaintShapes, PATHFINDER_AFTER_PAINT, PATHFINDER_EFFECT_PRECISION, PATHFINDER_EFFECTS, PATHFINDER_MAX_SEGMENTS,
    PATHFINDER_OPTION_KEYS, PATHFINDER_OPTIONS_DOC, PaintRows, PathfinderEffectOptions, SharedSymbolArt, SymbolArtBudget, after_paint_matters,
    applies_after_paint, clipped_area, clips_result, combines_members, compound_shape_area, compound_shape_art, compound_shape_too_complex,
    counting_three_d_members, cuts_members, draw_three_d_on_page, drawing_three_d_members, draws, draws_effects, draws_member_solids,
    each_own_paint_art, each_own_paint_art_in, evaluate_container, evaluate_container_rows, evaluate_container_unprojected,
    evaluate_container_with_paint_budget, finish_solids, has_container_appearance, has_own_paint, has_pathfinder, has_paths_only_effects_around,
    has_plain_group_paint, holds_or_clips_members, holds_pathfinder, holds_shapes, is_clear_path, is_pathfinder, is_unpainted_path,
    keeps_members_three_d, leaves_members_apart, measuring_three_d_members, member_leaves, member_shapes, merged_from, only_holds_members,
    own_paint_shapes, paint_groups, paints, paints_when_shown, pathfinder_children, pinned_container_appearance, raised_weaves, reaches_instances,
    remakes_members, remakes_members_expanded, replaces_members, reshapes_three_d_members, settle_raised_copies, shape_art,
    shape_art_with_raised_copies, solids_may_carry_raster, takes_part, takes_pathfinder_options, within_budget as pathfinder_within_budget,
};
pub use lighting::opaque_paint;
pub use lighting_presets::{LIGHTING_PRESETS, LightingPreset, lighting_preset_params, matching_lighting_preset};
pub use live::{
    GROUP_PAINT_LEFT_OUT, bake_clip_appearance, clip_region_hooks, draws_item_solids, expand_knockout_blend_mounted, expand_live,
    expand_live_counted, expand_live_deep, expand_live_deep_for_drawing, expand_live_deep_mounted, expand_live_deep_placed,
    expand_live_deep_to_check, expand_live_for_drawing, expand_painted, expanded_clipping_live_group, expanded_live_group,
    expanded_live_group_bounded, expanded_live_group_charged, expanded_live_group_charged_with, expanded_live_group_for_drawing, files_shown_unbaked,
    outline_object, paint_groups_charged, paint_groups_charged_where, text_outliner,
};
pub use marks::{
    CROP_MARKS, crop_marks_art, has_crop_marks, has_outer_crop_marks, is_marked_copy, remove_measured_groups, remove_measured_paint,
    without_carried_marks, without_outer_crop_marks,
};
pub use member_images::drawn_container;
pub use offset::kept::OffsetRoom;
pub use offset::offset_filled;
/// Counts the Offset Path results this thread made because the store did not have them, including results it made
/// again after the store removed them to make room.
#[cfg(feature = "work-count")]
pub fn offsets_made() -> usize {
    offset::kept::OFFSETS_MADE.get()
}
pub use params::{blend_mode_id, parse_blend_mode, takes_blend_mode};
pub use passes::{beside_pixels, draws_art_again, inner_glow_over_soft_paint, last_pass, paints_silhouette};
pub use piece_boxes::PieceBoxes;
pub use pixel::{ArtBounds, PIXEL_EFFECTS, PixelFx, PixelSpace, drawn_length_range};
pub use placed::{
    SymbolLook, TileSlices, draw_mask_art, draw_rendered_mask_art, drop_stale_around, effect_reach, inline_art_moves, place_as_objects,
    place_from_file, place_symbol_effects, placed_art_as_drawn, placed_symbol_effects, plain_transforms, symbol_looks,
};
pub use placed_image::PlacedImage;
pub use placement::{ShownGradients, fits_gradients_otherwise, keeps_fit, piece_look, pinned_gradient_item, pinned_shape_appearance};
pub use raster::{
    GAUSSIAN_BLUR_MAX_RADIUS, MAX_IMAGE_DRAWS, OutlinePlacements, PixelGrid, RASTERIZE, RasterFx, Rasterize, SHADOW_MAX_OFFSET, below_only_from,
    blend_mode, changes_pixels, color_param, drawn_rasterize, effect_mode, follow_items, has_raster_effects, item_effects_in,
    item_paints_without_input, members_outline, nested_places, outline_in_places, outset, over_art_without_frame, paints_with_mode,
    paints_without_art, paints_without_input, pin_transforms, pixels_blend, placed_outline, raster_effects, raster_effects_draw, raster_effects_of,
    raster_fx_below, rasterize_stage, stage_maps, staged, valid_stored_raster_effects, white_image_outline, without_geometry,
};
pub use reshape::FittedGradients;
pub use reshape::PendingRowEffects;
pub use reshape::builds_solid;
pub use reshape::clear_clipping_text_paint;
pub use reshape::inline_graphics_held;
pub use reshape::painting_plugin_draws;
pub use reshape::type_path_draws;
pub use reshape::{
    InstanceEffectTransfer, InstanceRowEffects, MarkedFrames, MarkedFramesAround, SYMBOL_ART_MAX_NODES, TypeRowLayout, add_instance_row_effects,
    add_instance_row_effects_to_parts, art_stage_maps, canvas_art, carry_marks_without_region, clip_region_path, clipping_text_outline,
    clipping_text_runs, clipping_type_art, container_outer_effects, copies_carry_raster, cuts_to_stroke, darkens_as_picture, draw_print_members,
    drawn_inline_graphics_art, drawn_outer_effects, expand_outlined, expand_outlined_with_type_row_raster, follows_image_pixels,
    framed_group_art_within, framed_group_copies, framed_type_group, geometry_copies, geometry_makes_copies, gives_image_shape,
    has_copied_row_raster, has_gradient_copies, has_instance_row_raster, has_item_geometry, has_painted_effects, has_painted_stroke_effect,
    has_painted_type_frame, has_stroked_letters, has_transform_art, has_transform_copies, has_transform_options, has_type_row_raster, image_paint,
    images_copies, images_transform_art, inline_graphics_art, instance_as_art, instance_as_drawn, is_piece_of, is_similarity, item_image_group,
    keep_pieces_told, keeps_canvas_type, makes_separate_copies, mark_clip_paint, needs_outline, outer_effects, outline_art,
    outline_art_with_complete_inlines, outline_text, outline_text_to_paint, outline_text_with_complete_graphics, outline_text_with_graphics,
    outline_text_with_inlines, outline_text_with_instances, outlining_clip_in, paint_groups_of_shared_ids, paint_run_piece, paint_type_piece,
    painted_row_effects, passes_row_effects, placed_image_group, places_art_images, places_item_images, project_leaves, project_leaves_reserving,
    remove_marked_type_frame, reshape, reshape_type_checked, reshape_type_rows_as, reshape_type_with_inline_art_checked,
    reshape_with_complete_inlines, run_effects_on_flat_art, separate_clipping_text_paint, separate_type_clip, shares_ids, split_type_rows,
    stroke_boundary, take_row_copies, try_separate_type_clip, try_separate_type_clip_reserving, type_outline, type_row_split_fits,
    unmark_empty_type_clip, unmark_inlines, unpainted_clipping_text_runs, whole_type_outline, whole_type_outline_of,
};
pub use revolve::{
    CLASSIC_REVOLVE, REVOLVE, has_revolve, is_revolve, revolve_art, revolve_art_draft_in, revolve_art_drawn_in, revolve_art_in, revolve_options,
    validate_revolve, validate_revolve_in,
};
pub use solids::rendered::{
    members_rendered_warning, own_rendered_warning, rendered_warning, reshapes_paths_only, three_d_art_drawn_in, three_d_bounds_art_in,
};
pub use solids::{
    BEVEL_NAME, BEVEL_PROFILE, CLASSIC_EXTRUDE, CLASSIC_ROTATE, EXTRUDE, GRAPHICS, GraphicFrame, INFLATE, MATERIAL, MAX_GRAPHICS, MappedGraphic,
    MeshGraphics, MeshPaint, RENDER, RENDER_BACKGROUNDS, RENDER_COLOR_MODELS, RENDER_MODES, RENDER_QUALITIES, ROTATE, ROTATE_SURFACES,
    ROTATION_PRESETS, RenderSettings, SHADING_COLORS, SOLIDS, SolidMesh, THREE_D_TYPES, WireStrokes, classic_extrude_options, classic_shading,
    extrude_options, graphic_bounds, graphic_frame, graphic_symbols, has_solid, inflate_options, is_classic_three_d, is_solid_effect, is_three_d,
    mapped_graphics, mesh_graphics_art, mesh_graphics_read, missing_symbol, render_settings, rendered, renders_image, renders_wireframe, solid_art,
    solid_art_draft_in, solid_art_drawn_in, solid_art_in, takes_graphics, three_d_meshes, three_d_meshes_in, three_d_meshes_of, three_d_meshes_of_in,
    three_d_meshes_to_export, three_d_params_as, three_d_wireframe_in, three_d_wireframe_with, validate_solid, validate_solid_in, validate_three_d,
    validate_three_d_at, validate_three_d_at_in, validate_three_d_in, validate_three_d_params, view_options, with_graphic, with_symbol_renamed,
};
pub use solids::{
    GRAPHIC_MAX_OFFSET, GRAPHIC_SCALE_RANGE, GRAPHICS_NOT_TAKEN, MAX_THREE_D_MEMBERS, SymbolArt, any_placed_document, appearance_graphic_symbols,
    draws_mapped_symbols, exports_three_d, graphic_fitting_scale, graphic_frame_at, graphic_side_size, graphics_reshaped_after, painted_type_path,
    rename_appearance_graphic_symbol, shown_graphic_symbols, shows_placed_document, takes_three_d_art, three_d_document,
};
pub use solids::{
    MAP_ART, MAP_ART_NOT_TAKEN, MAP_INVISIBLE, MAP_RUNS, MAP_SHADE, MAX_MAP_SURFACE, MAX_MAPS, MAX_REACH_STEPS, MAX_RUN_SURFACES, MapSurface,
    MeshMap, SIDE_STAYS_WHOLE, SurfaceKind, SurfaceMap, divide_mapped, graphics_work, map_surfaces_at, map_surfaces_at_checked, map_surfaces_with,
    map_surfaces_with_checked, maps_runs, paths_reach, split_side_map, surface_maps, takes_map_art, validate_map_art, with_surface_map,
};
pub use solids::{MappedFacets, mapped_facets, mapped_spare, spend_mapped};
pub use stylize::{ScribbleSetting, scribble_setting_id, scribble_settings};
pub use svg_filter::SVG_FILTER;
pub use tile_work::{
    DashPen, FREE_PERIOD_COPIES, MIN_GRADIENT_BAND, PeriodCopies, TILES_TOO_DETAILED, TILES_TOO_DETAILED_OFF_PLATE, TileWork, TileWriter, TypeArt,
    TypePieces, TypeStrokes, type_as_outlines, type_beside_text,
};
pub use touching::{TooManyEdges, WIDEST_CLOSED_GAP, close_gaps, close_shape_gaps, joining_precision};
pub use trap::TRAP;
pub use type_combine::{combined_type_outline, combined_type_pieces, has_letters};
pub use type_overlap::{glyphs_overlap, run_fills_overlap, run_strokes_overlap, split_run_fills_overlap};
pub use type_paths::{TypeOnOnePath, TypePaths, outlines_as_one_path, pieces_of_rows};
pub use type_reach::{
    ProjectedBounds, blend_instance_reach, blend_type_reach, clipping_type, clipping_type_in, glyphs_box, has_bars, paints_beside_letters, past_box,
    placed_type_reach, stretches_type, type_reach_past, type_reach_within, united_type, without_bars,
};
pub use type_room::{draws_type_live, fits_letters, most_letters_room, outlines_type, with_letters_room, with_letters_room_of};
pub use type_rows::{TypeRows, reshapes_letters};
pub use util::flag;
pub use vector_bevel::{VECTOR_BEVEL, has_vector_bevel, vector_bevel_art};
pub use vectorcraft_doc::appearance::takes_on_art;
pub use vectorcraft_three_d::PlanarFace;
pub use vectorcraft_three_d::{BevelProfile, Mesh, MeshPart};
pub use vectorcraft_three_d::{geometry_work, whole_geometry_work, within_geometry_work};
pub use warp::{WARP_NET, WarpNet, WarpStyle, bends as warp_bends, map_version, takes_map_version, warp_point, warp_version};
pub use warp_pieces::{
    Sides, collapsed_warp_piece, page_warp_piece, spread_warp_piece, warp_piece_images, warp_pieces_edge_over, warp_pieces_outline,
    widened_warp_piece,
};
pub use work::EffectWork;

mod catalog;
mod geometry;
mod params;

pub use catalog::{
    EffectInfo, Lengths, WARP_STYLES, built_in_effect, effect_catalog, effect_info, is_length, length_range, level_range, number_range,
    plugin_effects, raster_px_range, texture_surface_range,
};
pub use distort::{transform_from_result, transform_places, transform_translation};
pub(crate) use geometry::{Budget, HiddenArt, apply_counted, painted_run_needs_document, spend_painted_run, trial_effects};
pub use geometry::{
    Carry, GeomContext, INCOMPLETE_EFFECTS, IncompleteEffect, STROKE_BOUNDS, Steps, apply_geometry, apply_geometry_bez, apply_geometry_bez_carrying,
    apply_geometry_bez_showing, apply_geometry_carrying, apply_geometry_with, counting_incomplete_bakes, incomplete_bakes, incomplete_brush_art,
    is_id_seeded, keep_parts, live_outlines_failed, measuring_effects, note_incomplete_effect, noting_incomplete_effects,
    noting_incomplete_effects_as_drawn, requires_complete_outlines, requires_whole_effects, takes_stroke_bounds, try_live_outline_region,
    try_live_outlines, try_whole_effects, whole_effects_failed, with_outlines_placed,
};
#[cfg(test)]
pub(crate) use geometry::{MAX_EFFECT_LINES, apply_geometry_within};
pub use params::{
    any_plugin_paints_output, check_returned_effect, default_params, drawn_params, has_effect_shaped_by_paint, has_geometry,
    has_painted_plugin_effect, has_plugin_effect, is_geometry, is_geometry_only, is_optional_switch, is_raster, merged_params, new_effect,
    plugin_revision, scale_effect, type_params, upgrade_params,
};
/// What a live-effect plug-in shows besides its geometry: lines the canvas draws above the artwork
/// and nothing else does ([`apply_geometry_bez_showing`]).
pub use vectorcraft_plugins::effect::Overlay;
