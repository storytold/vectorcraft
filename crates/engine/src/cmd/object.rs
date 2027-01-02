//! Object menu: transforms, arrange, group, lock/hide, compound paths, clipping masks, isolation,
//! align & distribute, object properties.

use std::collections::BTreeSet;
use std::sync::Arc;

use craft_geom::shapes::CornerKind;
use craft_geom::{Affine, FillRule, PathData, Point, Rect, Vec2};
use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Paint};
use vectorcraft_doc::corners::{convert_radii_relative, set_corners};
use vectorcraft_doc::{Appearance, Document, Knockout, LiveCorners, LiveShape, Node, NodeId, NodeKind, OrientedBox, Scaling};
use vectorcraft_render::effects;

use super::edit::{duplicate_beside, outermost, outermost_once, selected_roots, selected_roots_to_transform};
use super::opacitymask::percent;
use super::{
    CommandSpec, Result, Session, bad, bool_or, check_numbers, check_switches, cmd, f64_or, f64_req, has_doc, has_multi, has_selection,
    has_selection_or_guides, ids_param, matrix_param, object_param, ok, point_param, str_param, targets,
};
use crate::{EngineError, LastTransform};

mod align;
mod arrange;
mod bounds;
mod clipping;
mod commands;
mod compound;
mod contact;
mod directions;
mod drawn_gradients;
mod length;
mod optical_center;
mod pixelgrid;
mod props;
mod shape;
mod spans;
mod transform;

pub(crate) use align::{PlacedAnchors, align_direction, align_shift, choice, placed_anchors};
pub(super) use arrange::can_ungroup_selection;
pub use arrange::selection_has_ungroup_target;
pub(crate) use arrange::{group_nodes, group_operands, has_whole_clip, take_clips_whole};
pub(crate) use bounds::{add_flat_warning, bounds_rewrite, bounds_work_limit, object_bounds_transform, object_bounds_transform_keeping, refit_drawn};
pub(crate) use clipping::{fit_released as fit_released_clips, mark_replacement, refresh as refresh_clips, released as released_clips};
pub use commands::specs;
pub(super) use compound::can_release_clipping_selection;
pub use compound::selection_has_clipping_release_target;
pub(super) use compound::{
    CopyCount, as_clipping_path, check_copied_objects, check_mask_copies, check_mask_objects, check_moved_masks, check_replacement_copies,
    check_shared_masks, compound_look, copy_transparency, drop_masks_around, give_compound_look, in_compound, is_clipping_path_kind,
    is_masked_compound, make_clipping_path, release_clip, shared_mask_objects, take_compound_look, taken_mask_objects, unmark_but,
};
pub(crate) use drawn_gradients::DrawnGradients;
#[cfg(test)]
pub(crate) use drawn_gradients::drawn_gradients_evaluated;
#[cfg(test)]
pub(crate) use length::lengths_measured;
pub(super) use length::paths_length;
pub(super) use optical_center::brush_pieces_can_draw;
pub(crate) use pixelgrid::{
    GridMoves, align_new_object, aligned_symbol_transforms, aligned_symbols, can_align, grid_moves, in_aligned_compound, keep_aligned_in,
    keep_aligned_in_with, keep_compound_aligned, keep_compound_aligned_drawn, keep_pixel_aligned, keep_pixel_aligned_with,
    keep_symbol_instances_aligned, refresh as refresh_pixel_aligned, resnap, snap_if_aligned, snap_if_aligned_with, snap_symbol_art,
    snaps_after_edit,
};
pub(crate) use props::check_props;
pub(super) use shape::{needs_recut, recut, same_corner_anchor, same_pie_angles};
pub(crate) use transform::{
    ExtentUse, KEY_OBJECT_EACH, ROTATE_TRANSFORM_SWITCHES, RepeaterExtentCheck, apply_move, can_resize_repeater_extent,
    ensure_stayed_on_drawing_area, nudge_step, on_drawing_area, preview_copies, repeater_extent, repeater_extent_option, rotation_from_matrix,
    scaling, transform_character_tiles, transform_node, transform_node_in_frame, transform_patterns, transform_patterns_with_trial,
    transform_with_snap_warning, transforms_each_by, transforms_objects, with_pattern_tiles,
};
pub use transform::{nudge_distance, reflect_axis, scale_factors, shear_matrix, shear_tangent};
