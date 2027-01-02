//! VectorCraft's built-in add-ons: extra tools beyond the standard menus, each a module of its own
//! with commands under `addon.<name>.*` (see `docs/mcp.md`).

mod arrange;
mod cleanup;
mod color;
mod contour;
mod cutting;
mod document;
mod image;
mod packaging;
mod pathtools;
mod pen;
mod select;
mod shapes;
mod typetools;
mod units;

pub use cleanup::selection_has_releasable_container;
pub(in crate::cmd) use cleanup::{keep_clip_paint, keep_out, layers_keeping_out};
pub use pathtools::{CenterlineFound, CenterlineRun, selection_has_corner_target};
pub use select::selection_has_edit_points_target;
pub(super) use typetools::released_text;

pub(crate) use color::screen_marks::{
    LAYER_NAME as SCREEN_MARKS_LAYER, adopt_layer as adopt_screen_marks_layer, copied_owners as screen_marks_copied, layer_id as screen_marks_layer,
    managed_owners as screen_marks_owners, owned_by as screen_marks_of, release as release_screen_marks, retag as retag_screen_marks,
};
pub use image::MASK_NOT_MADE;
pub(crate) use image::{
    DecodedImages, MaskPixels, hides_its_colors, keep_color_mask, mask_colors_in_numbers_of, recolored_color_mask, refresh_color_masks,
    set_hidden_colors,
};
pub use packaging::{FoldAngles, fold_source, print_hidden, selection_fold_angles, selection_fold_lines};
pub(crate) use packaging::{Role, RoleTable, role_swatch_edited, role_swatches_merged, stored_role_swatches};
pub(in crate::cmd) use pathtools::sparse_profile;

use super::CommandSpec;

/// The commands of every built-in add-on.
pub fn specs() -> Vec<CommandSpec> {
    let mut v = arrange::specs();
    v.extend(cleanup::specs());
    v.extend(color::specs());
    v.extend(contour::specs());
    v.extend(cutting::specs());
    v.extend(document::specs());
    v.extend(image::specs());
    v.extend(packaging::specs());
    v.extend(pathtools::specs());
    v.extend(pen::specs());
    v.extend(select::specs());
    v.extend(shapes::specs());
    v.extend(typetools::specs());
    v.extend(units::specs());
    v
}
