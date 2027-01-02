//! Object → Flatten Transparency: transparent art becomes opaque art that looks the same.
//!
//! The targets split into groups: each object with transparency with the
//! objects it overlaps, and the objects without transparency whose stacking order with a member
//! would change if the group took its topmost object's place. `place::Places` finds the place that
//! the flat art takes, and splits a group that has none. Objects without transparency
//! that overlap only others without it stay as they are (their type and strokes are outlined on
//! request), as do groups without transparency. The others are
//! cut into atomic regions: the faces of the planar arrangement of every fill, outlined stroke and
//! clipping path in them ([`po::regions`]) but those that lie wholly under an opaque fill
//! (`compose::Builder::leave_out_hidden`). Where the paints are solid, one exact color represents
//! the region: those paints composited as the renderer composites them (`compose::Composer`, blend modes by
//! [`composite`]; a placed document's are those of the art it shows), with white under the finished art (or nothing with Preserve Alpha); in CMYK documents their inks
//! composite, plane by plane ([`cmyk_planes`]), and the color is CMYK. With Preserve Overprints, spot
//! inks composite on planes of their own ([`compose::SpotInks`]): a region with one of them gets a
//! tint of its swatch, and one that a CMYK document mixes with process inks a gradient of two equal
//! stops, each with the tint and the process plates. Each constant region becomes a path
//! filled with that flat color. A region with one eligible linear or radial gradient keeps its
//! geometry and gets stops fitted to its sampled composite colors. Other gradients, patterns,
//! images, opacity masks and raster effects are rendered into an image of each separate area that
//! they reach, clipped to the regions there with Clip Complex Regions (else the image is a rectangle
//! that takes in the regions it overlaps). Areas near each other can share an image. A region and an
//! image go a little way under the opaque regions painted after them, so that no light line shows
//! along the edge they share (`underlap`).
//! Opaque objects that no transparency over them touches can stay whole among the regions
//! (`apply::group`). The raster/vector balance rasterizes each area of connected transparency that
//! splits the art into more regions than it allows (all of the art at 0). For files without
//! transparency (PDF/X-1a, PDF/X-3) a CMYK document's images are opaque CMYK: its colours keep their
//! inks there too.
//!
//! Window → Flattener Preview: the same plan, worked out without rendering, reports what flattening
//! the document would touch ([`FlattenReport`]).
//!
//! The other modules hold what flattening makes plain art of first, which the engine's commands
//! use too:
//!
//! - `outline`: strokes and type as paths; `clipping`: art as clipping paths.
//! - `expand`: pattern fills as their tiles; `repeats`: Repeats as their copies; `envelope`:
//!   envelopes as the art they draw; `symbols`: symbol instances as their art.
//! - `own_paint`: the own fills and strokes of groups as art, where expanding their members would
//!   change what they paint.
//! - `placed`: placed documents as editable art, with the resources the art uses (`families`: its
//!   composite fonts, `plates`: its image plates, `names`: free names, `loops`: the order of
//!   definitions that use each other).
//! - `wraps`: the text wrap options of the art that takes the place of other art.
//! - `intertwine`: the marks of the parts that an Intertwine draws over others.
//! - `spots` and `inks`: the images of art in spot inks, and of its ink amounts.
//!
//! Nothing here knows a session. `vectorcraft-engine` holds the commands and re-exports each item
//! where its commands use it.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

use std::collections::BTreeSet;
use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Rect, shapes};
use craft_pathops as po;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vectorcraft_color::blend::{cmyk_planes, composite, planes_cmyk};
use vectorcraft_color::{BlendMode, Color, Paint, Swatch};
use vectorcraft_doc::appearance::{AppearanceItem, FillLayer};
use vectorcraft_doc::cmyk::Inks;
use vectorcraft_doc::{Appearance, ColorMode, Document, Effect, ImageBlob, ImageObject, Knockout, Node, NodeId, NodeKind, PlacedDocument};
use vectorcraft_engine_base::{EngineError, Result};
use vectorcraft_render::effects;

use art::{MAX_PIXELS, isolated_doc, unique_key};
use outline::{leaves, node_path, separate, shape_node, stroke_brush, try_outline_strokes_with_retry};
use spots::blends_inks;

mod analysis;
mod apply;
pub mod art;
mod clear_art;
pub mod clipping;
mod compose;
pub mod envelope;
pub mod expand;
mod fades;
pub mod families;
mod files;
pub mod gradient_inks;
pub mod inks;
pub mod intertwine;
mod kept_regions;
pub mod loops;
pub mod names;
mod options;
pub mod outline;
pub mod own_paint;
mod place;
pub mod placed;
pub mod plates;
mod presets;
mod reach;
pub mod repeats;
mod replaced;
mod report;
pub mod spots;
pub mod symbols;
mod tile_depth;
mod underlap;
pub mod wraps;

pub use analysis::{
    Clips, LayersShow, LiveClipWork, SeparateClippingPiecesError, SeparatedPieces, carry, carry_with_wrap, clips_by, draws_faces, holds_graphics,
    in_clipping_path, instance_group, instance_group_as_drawn, needs_graphics_art, outline_text_in_place, outlined_text,
    outlined_text_with_marked_graphics, painted_clipping_piece, painted_piece_holder, see_through_images, separate_clipping_pieces,
    separate_clipping_type, shown_art, shows_faces, with_three_d_art,
};
pub use apply::{
    Applied, ExpandedTiles, OutputNotes, Plan, apply, apply_with_repeat_placement, brush_art_shows_transparency, document_shows_transparency,
    drawn_art_shows_transparency, expand_tiles_noting, flatten_document_noting_in, flatten_document_noting_undecoded, flatten_expanded_noting_in,
    flatten_source_noting_in, flattened_clip_layers, group_clip_layers, group_flattened_layers, has_transparent_tile_images, is_live_group,
    mask_drops_on, needs_selected_repeat_placement, open_knockout_groups, place_selected_repeat_sources, placed_art_shows_transparency, plan,
    plan_placed_sources, raster_scale, remove_emptied_groups, see_through_clip_layers, symbol_art_shows_transparency,
    unexpanded_tiles_show_transparency,
};
pub use clear_art::{draws_nothing, without_clear_art};
pub use files::{live_instance_warning, unread_warning};
pub use kept_regions::RegionRoom;
pub use options::{FlattenOptions, OverWhite, can_hold_group_effects};
pub use presets::{FlattenerPreset, PRESET_EXTS, PRESET_FORMAT};
pub use replaced::FlattenedArt;
pub use report::{
    FlattenReport, Highlight, LayerGroup, Overprints, Targets, document_targets, flattenable, flattens_whole, report, report_targets, whole_document,
};

/// The export warning given when flattening writes a gradient or mesh as an image.
pub const GRADIENTS_RASTERIZED: &str = "gradients or meshes that meet transparency are written as images: see the flattener preset";

/// The warning given when flattening writes art in a spot ink in process inks.
pub const SPOTS_IN_PROCESS: &str = "some transparent art in spot colors is written in process colors, without its spot inks";

/// The export warning given when the outline of a flattened opaque image can cover gaps in its art.
pub const GAPS_COVERED: &str =
    "transparent art is too complex to outline exactly: its opaque image can cover gaps in the art, which simpler paths or clipping paths avoid";

/// The warning given when the image of flattened art in a CMYK document is made in RGB, in print and EPS. CMYK
/// PostScript and EPS files hold its colors converted back to CMYK.
pub const INKS_IN_RGB: &str =
    "transparent art is too detailed for a CMYK image: its colors go through RGB, so they can print in other inks, black in all four";

/// What the engine's tests of flattening read.
#[cfg(feature = "test-access")]
#[doc(hidden)]
pub mod testing {
    pub use super::analysis::{
        OBJECT_LIMIT, OutlineOutput, SCRATCH_CONSTRUCTIONS, Scratch, TOO_MANY_MASK_OBJECTS, TOO_MANY_SYMBOL_OBJECTS, draws_image, graphics_left,
        live_clip_work, painted,
    };
    pub use super::apply::{
        EFFECT_INCOMPLETE, GUIDES_SEEN, KEPT_SEEN, coverage_document, drop_overprints, expand_see_through, flatten_document, flatten_expanded,
        held_guides, layers_show_transparency, opaque, render_raster, split_placed_source_groups, with_clips_ignored, with_every_region,
    };
    pub use super::compose::with_source_preparations;
    pub use super::families::PASSES;
    pub use super::files::{Files, Holds, places_files};
    pub use super::kept_regions::regions_made;
    pub use super::placed::live_art::with_placed_art;
    pub use super::repeats::finish_copies;
    pub use super::spots::repainted::with_copied_objects;
}
