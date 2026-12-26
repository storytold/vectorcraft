//! Object → Flatten Transparency: transparent art becomes opaque art that looks the same.
//!
//! The targets (`ids` or the selection) split into groups: each object with transparency with the
//! objects it overlaps, and the objects without transparency whose stacking order with a member
//! would change when the group takes its topmost object's place. Objects without transparency
//! that overlap only others without it stay as they are (their type and strokes are outlined on
//! request), as do groups without transparency. The others are
//! cut into atomic regions: the faces of the planar arrangement of every fill, outlined stroke and
//! clipping path in them ([`po::regions`]) but those that lie wholly under an opaque fill
//! ([`compose::Builder::leave_out_hidden`]). Where the paints are solid, one exact color represents
//! the region: those paints composited as the renderer composites them ([`Composer`], blend modes by
//! [`composite`]; a placed document's are those of the art it shows), with white under the finished art (or nothing with Preserve Alpha); in CMYK documents their inks
//! composite, plane by plane ([`cmyk_planes`]), and the color is CMYK. With Preserve Overprints, spot
//! inks composite on planes of their own ([`compose::SpotInks`]): a region with one of them gets a
//! tint of its swatch, and one that a CMYK document mixes with process inks a gradient of two equal
//! stops, each with the tint and the process plates. Each constant region becomes a path
//! filled with that flat color. A region with one eligible linear or radial gradient keeps its
//! geometry and gets stops fitted to its sampled composite colors. Other gradients, patterns,
//! images, opacity masks and raster effects are rendered into one image per group,
//! clipped to them with Clip Complex Regions (else the image is a rectangle that takes in the
//! regions it overlaps). A region and the image go a little way under the opaque regions painted
//! after them, so that no light line shows along the edge they share ([`underlap`]).
//! The raster/vector balance rasterizes whole groups that split into more regions than it allows
//! (all of them at 0). For files without transparency (PDF/X-1a, PDF/X-3) a CMYK document's images
//! are opaque CMYK: its colours keep their inks there too.
//!
//! Edit → Transparency Flattener Presets: the built-in presets plus the user's, saved with the
//! preferences ([`crate::Prefs::flattener_presets`]); a `preset` named anywhere options are taken
//! finds both.
//!
//! Window → Flattener Preview: the same plan, worked out without rendering, reports what flattening
//! the document would touch ([`FlattenReport`], `flattener.preview`).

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
use vectorcraft_render::effects;

use super::edit::roots_of;
use super::menucmds::{MAX_PIXELS, isolated_doc, unique_key};
use super::pathops::{leaves, node_path, separate, shape_node, stroke_brush, try_outline_strokes_with_retry};
use super::rasterfx::blends_inks;
use super::{CommandSpec, EngineError, Result, Session, always, bad, bool_or, cmd, has_doc, str_param, targets, unique_name};

mod analysis;
mod apply;
mod commands;
mod compose;
mod files;
mod options;
mod presets;
mod reach;
mod report;
mod underlap;

pub(crate) use analysis::{
    Clips, LayersShow, LiveClipWork, carry, carry_with_wrap, clips_by, holds_graphics, in_clipping_path, instance_group_as_drawn, needs_graphics_art,
    outline_text_in_place, see_through_images, separate_clipping_type, shows_faces, with_three_d_art,
};
#[cfg(feature = "craft-objects")]
pub(crate) use analysis::{draws_faces, instance_group, outlined_text, outlined_text_with_marked_graphics};
pub(crate) use apply::{
    OutputNotes, brush_art_shows_transparency, expand_transparent_tile_images, flatten_document_noting_in, flatten_document_noting_undecoded,
    flatten_expanded_noting_in, has_transparent_tile_images, mask_drops_on, placed_art_shows_transparency, raster_scale,
    symbol_art_shows_transparency,
};
#[cfg(test)]
pub(crate) use apply::{flatten_document, flatten_expanded};
#[cfg(test)]
pub(crate) use apply::{with_clips_ignored, with_every_region};
#[cfg(test)]
pub(crate) fn scratch_constructions() -> usize {
    analysis::SCRATCH_CONSTRUCTIONS.with(std::cell::Cell::get)
}

pub use commands::specs;
#[cfg(test)]
pub(crate) use compose::with_source_preparations;
pub(crate) use files::live_instance_warning;
pub use options::{FlattenOptions, OverWhite};
pub use presets::{FlattenerPreset, PRESET_EXTS, PRESET_FORMAT};
pub use report::{FlattenReport, Highlight, Overprints, report};

/// The export warning given when flattening writes a gradient or mesh as an image.
pub(crate) const GRADIENTS_RASTERIZED: &str = "gradients or meshes that meet transparency are written as images: see the flattener preset";

/// The warning given when flattening writes art in a spot ink in process inks.
pub(crate) const SPOTS_IN_PROCESS: &str = "some transparent art in spot colors is written in process colors, without its spot inks";

/// The export warning given when the outline of a flattened opaque image can cover gaps in its art.
pub(crate) const GAPS_COVERED: &str =
    "transparent art is too complex to outline exactly: its opaque image can cover gaps in the art, which simpler paths or clipping paths avoid";

/// The warning given when the image of flattened art in a CMYK document is made in RGB, in print and EPS. CMYK
/// PostScript and EPS files hold its colors converted back to CMYK.
pub(crate) const INKS_IN_RGB: &str =
    "transparent art is too detailed for a CMYK image: its colors go through RGB, so they can print in other inks, black in all four";
