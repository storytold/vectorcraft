//! Live effects in the renderer.
//!
//! Geometry effects (object-level, then per fill/stroke) rewrite the path before painting via
//! `vectorcraft-effects`. Raster effects use vello_cpu filter layers. Those only work in
//! single-threaded contexts, so on the multithreaded pipeline each filter layer is rendered
//! offscreen on the calling thread (cropped to its reach) and composited back with the same blend
//! mode and opacity ([`Renderer::with_filters`]):
//!
//! - Drop Shadow / Outer Glow: the object's silhouette, painted below the object with the effect's
//!   blend mode and opacity. It is blurred and tinted as a raster ([`Renderer::shadow_raster`]), and
//!   in a `DropShadowOnly` filter layer where that raster would be too large;
//! - Gaussian Blur: the object painted inside a Gaussian filter layer;
//! - Feather: like Gaussian Blur but clipped to the shape, so the edge fades inward;
//! - Inner Glow: a blurred inverse silhouette (Edge) or the blurred silhouette (Center), clipped
//!   to the shape and painted above it;
//! - Photoshop-style filters (Radial Blur, Smart Blur, Unsharp Mask…): the content is rendered
//!   offscreen and its pixels run through the content-changing effects in stack order (those
//!   filters, Gaussian Blur and Feather, see [`effects::pixel`]), then drawn back
//!   ([`Renderer::pixel_content`]). The result is cached per object while it and the zoom don't
//!   change.
//! - Rasterize: the content drawn again on the image's own grid, as Object › Rasterize draws it
//!   ([`Renderer::rasterize_image`]), then into the content's raster
//!   ([`effects::Rasterize::compose`]; an image too large for that is made from the content's
//!   raster, [`effects::Rasterize::apply`]), clipped to its outline with Create Clipping Mask. The
//!   effects before it in the stack, and the shadows and glows after it, are drawn around it by
//!   splitting the stack there ([`Renderer::raster_fx`]).
//!
//! The effects draw in the order they are listed in, each around what the ones before it paint. One
//! pass draws shadows and outer glows, then the content through the effects that change its pixels,
//! then inner glows. A stack in another order, such as a blur before a shadow, is drawn in several
//! passes, split where [`effects::last_pass`] says.
//!
//! While [`crate::RenderOptions::interacting`], an object whose content only moved draws its
//! cached shadows, glows and filtered content at its new place instead of running the effects
//! again ([`Renderer::move_shadow`], [`Renderer::move_pixel_content`]).
//!
//! While [`crate::RenderOptions::dragging`] is set, the renderer draws filtered content that runs
//! its effects within [`DRAG_PIXEL_BUDGET`] pixels, at a lower resolution where it would need more,
//! and keeps no raster made that way. On the multithreaded pipeline it does the same for shadows
//! and glows. The frame after the drag renders them as a still frame does.
//!
//! A cached raster is made again when something its content reads from outside the object
//! changes ([`Inputs`]): the pattern definitions, symbols, images and brushes it uses, the
//! document's raster resolution and color mode, the substitution highlights, the knockout its
//! object inherits, the color settings and fonts, the plug-ins its plug-in effects run, and the options
//! and layer settings it is drawn with.
//!
//! The same applies to one fill or stroke's own raster effects (around that item alone) and to
//! type, images, symbol instances and live objects ([`Renderer::draw_object_fx`]): their art is
//! drawn offscreen in the filter layers, reshaped first by their geometry effects. Groups and
//! layers with an appearance of their own take the same path with their evaluated art
//! ([`effects::evaluate_container`]: their fills and strokes painting the members, their geometry
//! effects reshaping them), so their raster effects apply to the composite (one combined shadow).

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Weak};

use craft_geom::{Affine, BezPath, FillRule, PathEl, Point, Rect, Shape, Size, Vec2};
use vectorcraft_color::cms::Cms;
use vectorcraft_doc::{AppearanceItem, Document, Effect, Node, NodeId, NodeKind, SymbolBoxes};
use vectorcraft_effects::pixel::{Channels, PixelFx, SmartBlurMode};
use vectorcraft_effects::{self as effects, GeomContext, RasterFx};
use vello_common::filter_effects::{EdgeMode, Filter, FilterPrimitive};
use vello_cpu::RenderContext;
use vello_cpu::peniko;

use crate::ink::Ink;
use crate::{Frame, Renderer, blend_mode, fill_rule, paint};

mod bounds;
mod brush_reach;
mod entries;
mod overlays;
mod painted;
mod pixels;
mod placement;
mod predicates;
mod raster;
mod renderer;
mod row_images;
mod work;

pub use brush_reach::{
    BrushPlace, BrushRoom, beneath_effects, can_hold_brush, each_brushed_stroke, each_brushed_stroke_in_art, kept_brush_art, live_brush_art,
    solid_hides_brushes, solid_keeps_brushes,
};
pub use overlays::{PluginEffectObjects, plugin_overlays};
pub use placement::pinned_appearance_for_geometry_edit;
pub use predicates::casts_alone;

pub(crate) use bounds::{
    LiveBrushes, SideBudget, boxes_beside_brush_art, brush_art_bounds_without, brush_art_meets_without, brush_room_holds, brushed_cull_bounds,
    cull_bounds, drawn_bounds, drawn_outline, drawn_outline_in, drawn_outline_on_pixels, drawn_outline_with, drawn_outlines, drawn_raster_effects,
    effect_cull_bounds, export_clip_bounds, export_cull_bounds, export_measures_paint, instance_painted_brush, made_live_brush_art,
    made_live_brush_art_with, made_live_brush_art_within, made_live_brush_art_without, measuring_left_out, painted_brush_tip, painted_cull_bounds,
    painted_reach, painted_reach_without, paints_in_without, paints_near_each_object, path_cull_bounds, path_outline_with_images,
    placed_type_outline_on_pixels, plain_cull_bounds, rasterize_stage, reach_on_sides, sharing_live_brushes, shown_symbol_art_holds, symbol_art_is,
    three_d_art_bounds, white_box_without, with_reach_around,
};
#[cfg(test)]
pub(crate) use bounds::{effect_cull_bounds_with_budget, visual_bounds};
#[cfg(test)]
pub(crate) use brush_reach::{LIVE_OBJECTS_MEASURED, made_brush_art_bounds};
pub(crate) use brush_reach::{
    brush_art_bounds, brush_art_bounds_each, clip_brush_art_bounds, container_brush_boxes, keeping_brush_art_for, keeping_live_brush_art,
    object_brush_bounds, object_brush_cull_bounds, pieces_bounds, pieces_outline, with_brush_art_bounds,
};
#[cfg(test)]
pub(crate) use entries::Drawn;
pub(crate) use entries::{DocInputs, FxGeom, Inputs, Kept, PlacedImages, PlacedReach, Reads, ShadowEntry, StagePlaces};
#[cfg(test)]
pub(crate) use pixels::SHADOWS_UNSWEPT;
pub(crate) use pixels::{DrawWork, paint_names};
pub use predicates::keeps_undrawn;
pub(crate) use predicates::{
    draws_type_rows, has_drawn_fx, has_fx, has_object_fx, has_own_effects, plain_in_outline, snaps_type_rows, without_member_effects,
    without_own_effects,
};
pub(crate) use raster::{
    BandFallbackImages, BandPixels, PIXEL_BUDGET, PixelEntry, SharedCharges, TileId, add_rasterize_band_fallbacks, band_fallback_images,
    band_work_fallbacks, draws_from_whole_color, draws_in_bands, effects_in_source_colors, linear_key, note_band_fallback_image,
    note_band_work_fallback, restore_band_work_fallbacks, restore_rasterize_band_fallbacks, set_band_fallback_images,
};
#[cfg(test)]
use raster::{DRAG_PIXEL_BUDGET, drag_scale, filter_region, filter_region_within, pan_margin};
#[cfg(test)]
pub(crate) use raster::{FRAME_BANDED_PIXEL_BUDGET, RASTERIZE_BUDGET, RASTERIZED, WHOLE_COLOR_READS};
pub use raster::{
    band_fallback_image_lost, band_fallbacks_given, draws_transparent_bitmap, effect_pixel, give_band_fallbacks, holds_band_fallback,
    leave_out_band_fallback_images, rasterize_band_fallbacks, tracks_band_fallback_images, with_band_fallback_images,
    without_rasterize_band_fallbacks,
};
#[cfg(test)]
pub(crate) use renderer::{PLACED_MEASURES, PLACED_OUTLINES, SHADOW_PIXEL_BUDGET, shape_bounds_measures, silhouettes};
pub(crate) use renderer::{outline_type_art, own_image_grid};
pub(crate) use row_images::{Rows, united};
pub(crate) use work::{RepeatCharge, WorkAsked};
#[cfg(test)]
pub(crate) use {bounds::geometry_evaluations, renderer::FX_ARTS_MADE};

#[cfg(test)]
mod tests;
