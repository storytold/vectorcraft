//! The program's art and swatches (see [`super`] for the form).

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;
use std::rc::Rc;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, PathData, Shape, SubPath, shapes};
use craft_pathops::BoolOp;
use vectorcraft_color::cms::Cms;
use vectorcraft_color::swatch::{REGISTRATION, Swatch};
use vectorcraft_color::{BlendMode, Color, GradientKind, Paint};
use vectorcraft_doc::swatches::walk_with_masks_once;
use vectorcraft_doc::{
    Appearance, AppearanceItem, Document, FillLayer, Knockout, LayerColor, Node, NodeId, NodeKind, OpacityMask, PatternDef, StandIn, StrokeLayer,
    Symbol, TextWrap,
};
/// Given when an effect could not be applied in full in art baked for the editing data, in the words that
/// the pages of the same file give it in. Copies left out at the anchor limit give [`OBJECT_LIMIT`]
/// instead.
pub(super) use vectorcraft_effects::INCOMPLETE_EFFECTS;
use vectorcraft_effects::{TileWork, TileWriter, stroke};
use vectorcraft_eps_read::ai_editing::PATTERN_SPACE_KEY;

use super::program::{PAYLOAD, Payloads};
use crate::ai_ops::{self, unit};
use crate::ps;

mod assets;
mod blends;
mod brush_marks;
mod brushes;
mod copies;
mod effect_looks;
mod envelopes;
mod expanded;
mod folds;
mod gradient_art;
mod images;
mod meshes;
mod on_path;
mod paints;
mod styles;
mod symbols;
mod texts;
mod variables;

#[cfg(test)]
pub(super) use blends::FILE_OBJECTS_LOOKED_AT;
pub(super) use blends::{BLENDS, FileBlends, counted_at_full_size, symbols_at_full_size, unbaked_blends};
#[cfg(test)]
pub(super) use brush_marks::{BRUSH_ART_KNOCKS_OUT, TILES_KNOCK_OUT};
#[cfg(test)]
pub(super) use brushes::{BRUSH_EFFECTS, BRUSH_SEEDS, BRUSHES};
#[cfg(test)]
pub(super) use copies::{
    COPIED_ANCHOR_LIMIT, COPIED_NAME_LIMIT, DEFINITIONS_WRITTEN, INSTANCES_PLACED, MAX_COPIED_ANCHORS, MAX_COPIED_NAMES, NAMES_COPIED, PIECES_MADE,
    SHORT_TEXT, TILE_CLIP_ANCHORS, TILES_MADE, TYPE_FITTED, TYPE_OUTLINED,
};
pub(super) use copies::{copied_anchor_limit, instance_ids, own_names, without_long_names};
pub(super) use envelopes::ENVELOPES;
pub(super) use expanded::{ExpandedType, ShapedSymbols, outlines_instance_type, type_back};
#[cfg(test)]
pub(super) use folds::FOLD_LIMIT;
#[cfg(test)]
pub(super) use gradient_art::{FREEFORM_LIMIT, GRADIENT_ART};
pub(super) use meshes::own_meshes;
#[cfg(test)]
pub(super) use meshes::{MESH_LINKS, MESH_RECORDS, MESHES, REGIONS_CUT};
#[cfg(test)]
pub(super) use on_path::ON_PATH;
pub(super) use on_path::unbaked_on_path;
#[cfg(test)]
pub(super) use styles::{
    APPLIED_PATHFINDERS, COPY_WORK, DEFINITION_STYLES, FOLDED_STYLES, MASK_COMPARISONS, OUTLINE_WORK, OUTLINES_READ, PANEL_DISTORTS, PANEL_EMPTY,
    PANEL_STYLES, REPARSE, STYLE_LINKS, TYPE_DISTORTS, TYPE_STYLES_TRIED, WARPED_IMAGES, same_appearance,
};
pub(super) use styles::{
    DISTORTED_PATHS, LARGE_CANVAS_STYLES, StyledMap, UnbakedType, WARPED_PATHS, WarpedArt, applied_groups, baked_copies_lose_distort,
    baked_copies_lose_warp, defined_groups, distorted_tiles, style_links, styled_definitions, styled_objects, unbaked_type, unstyled_distorts,
    unstyled_warps, warped_patterns,
};
pub(super) use texts::{CHARACTER_STYLES, PARAGRAPH_STYLES, in_styles, with_frames_apart, with_own_strokes, wraps_held};
pub(super) use variables::marked_objects;

#[cfg(test)]
pub(super) use assets::{ASSET_LIMITS, ASSETS};
#[cfg(test)]
pub(super) use images::{
    COLORIZED, COLORIZED_LINKS, COLORIZED_OVERPRINT, IMAGE_DATA, IMAGE_DATA_LIMIT, IMAGE_DEPTH, IMAGE_INKS, IMAGES, LAST_SAMPLES_ONLY,
    LINKS_EMBEDDED, LINKS_EMBEDDED_OLDER, SAMPLE_LIMITS, SAMPLE_READS, SAMPLES_KEPT, file_name_start,
};
#[cfg(test)]
pub(super) use paints::{
    CONIC, GRADIENT_COMPARISONS, GRADIENT_DITHER, GRADIENT_HUE, GRADIENT_MIDPOINTS, GRADIENT_PERCEPTUAL, GRADIENT_SHAPES, GRADIENTS,
    GRADIENTS_UNDONE, MASK_SWATCH, MAX_NAME, MAX_TILE_CHECKS, MIXES_PAST_LIMIT, SCANNED_DEFINITIONS, STOP_LINKS, STOP_MIXES, SWATCH_PLACEMENT,
    TILE_CHECK_LIMIT, TILES_WRITTEN, free_gradient_name, written_name,
};
#[cfg(test)]
pub(super) use styles::{EARLIER_WARPS, GROUP_STYLES_TRIED};
#[cfg(test)]
pub(super) use symbols::{MISSING_SYMBOL, OVERRIDE_SERIALIZATIONS, SYMBOL_ART, SYMBOL_CHANGES, SYMBOL_COUNT, SYMBOL_GUIDES};
pub(super) use symbols::{outlined_stroke, redrawn};
#[cfg(test)]
pub(super) use texts::{FONT_RESOLVES, MAX_DOC_TABS, RESOLVE_EACH_RUN, TYPE_ATTRIBUTES};
#[cfg(test)]
pub(super) use variables::{ACTIVE, BINDINGS, LIMITS, VALUES};

/// How deep symbols, live objects and pattern tiles may nest in one another (deeper art is left
/// out). The document's groups and layers need no limit of their own: a document is never deeper than
/// [`vectorcraft_doc::MAX_DEPTH`]. [`Writer::warp_pieces`] checks it for the groups it adds.
pub(super) const MAX_NEST: u32 = 8;

pub(super) const PATTERNS: &str = "pattern fills in another pattern's tile or in a large canvas's symbol, and pattern fills whose tiles aren't a grid or whose art reaches past the tile when one repeat of them is empty, holds more than 20,000 objects or nests too deep, are written as their tiles cut to the shape in the editing data for other apps";
pub(super) const PATTERN_UNDEFINED: &str =
    "pattern fills and strokes whose definitions cannot be written are written mid gray in the editing data for other apps";
pub(super) const PATTERN_FOLDED: &str = "patterns whose tiles aren't a grid or whose art reaches past the tile are written as one repeat of their tiles, cut at its edge, in the editing data for other apps";
pub(super) const PATTERN_DETAIL: &str =
    "pattern fills whose tiles would take the editing data for other apps past 10,000,000 objects and points are written there as one color";
pub(super) const PATTERN_TILES: &str = "pattern fills with more tiles than a fill places are written as one color in the editing data for other apps";
pub(super) const PATTERN_NESTED: &str = "patterns nested more than 4 deep, or 8 deep in symbols, live objects and pattern tiles together, are written as one color in the editing data for other apps";
pub(super) const TYPE: &str = "threaded type in opacity masks, type there and in pattern tiles with attributes the editing data doesn't hold, type in the opacity masks of symbols' art, type in the pattern tiles of a large canvas, in patterns that an envelope distorts and in art cut to a clipping object, type in the art of a symbol instance that is in perspective or has geometry effects, color adjustments or effects on a fill or stroke of its own (type without a thread, outside live objects and nested symbols, stays type in the art of an instance on the layers, a large canvas aside, that has only color adjustments and Transforms that move it without copies), mirrored type, area type and type on a path that is turned or unevenly scaled or whose frame or path has several parts, area type in an open frame, type on an open path whose ends meet, area type whose text wrap cannot be preserved from the saved objects, point type of only white space without an underline or a strikethrough on a space or a tab, type of only white space that has a painted frame or path or draws a tab leader or a list marker, threads of type on a path, threads whose frames differ in orientation or hold a frame written as outlines, type of sizes past what the reader reads, stories past what the reader reads (1,048,576 bytes a story, 16,777,216 bytes in all, and the size of text document it reads), gradients of type past what the reader reads (67,108,864 bytes in all, each run's counted), gradient-painted type in a symbol's definition or an envelope's contents, type painted with a pattern or a gradient in a pattern's tile, type painted with a pattern that can't be written as a pattern or a gradient that can't be written as a gradient (a freeform or contour one, for example), type with inline graphics, ruby or translucent character paint, and type with fills, strokes or effects of the object's own that is in perspective, a blend, an opacity mask or a pattern's tile, that is threaded or in an instance's art in a graph, that is in an instance's art on a large canvas, that is in the definition of a symbol where another object has the type's id, that has geometry effects and is a clipping path in a symbol's art, that has effects, gradients or patterns in an envelope, that has gradients, patterns, brushes, dashes aligned to corners or Warps in a symbol, a graph or on a large canvas, or whose fills, strokes or effects an art style doesn't hold (patterns that can't be written as patterns or placed, lie at more than one place or are moved by an effect, Scatter, Pattern and Bristle brushes, brushes the document doesn't have, Calligraphic and Art brushes the Brushes panel is written without or that a stroke has other settings for, Art brushes that scale their art proportionately, whose art doesn't bend along a path, is too thin or too hidden to compare or is more than the reader draws, or that are on type with effects, gradients, patterns, dashes, arrowheads, width profiles the brush follows and alignments inside or outside the path on brushed strokes, dashes aligned to corners that are on several strokes, on a hidden stroke alone, on a frame of a thread, too fine to compare with the outlines, of five or more than six lengths, beside a brushed stroke, shadow, glow, feather or Warp, in version 14 data, past 256 objects with such dashes, paths among them, or after 512 of them were compared with their outlines, Warps that show and bend and that an earlier version of VectorCraft made, Warps beside effects that the drawn look is written without (shadows, glows, feathers and blurs) or beside a Calligraphic brush that varies at random, Warps on type that draws unlike its drawn look or whose comparison with it the reader has no room for (256 envelopes, images with a Warp or a Transform, paths with a Warp or an effect on a fill or stroke and objects of type with a Warp a file, 2,048 comparisons with artboards, and effects that make 8 million points or 32 million lines in all the comparisons), gradients on strokes in version 14 and 15 data, and gradients that are freeform or contour gradients, have no stops, more than 256 stops or no length, repeat, reflect, run along or across a stroke, paint a stroke beside a Warp or a Free Distort or a stroke and a hidden fill or stroke, are bent by a Warp or a Free Distort, are moved by a Transform that makes copies or moves at random, are moved by a Transform or paint several fills and strokes beside an effect that reshapes the outline (such as Offset Path), are scaled or turned by a Transform on a stroke that a plain line can't draw or to about a seventh of their size or less, are at one place on a stroke and another fill or stroke that Transforms of their own move apart, are shared or moved on more than 64 fills and strokes or are hidden and placed by hand among them), or that has attributes the editing data leaves out (lists and a painted type path among them), is written as its outlines in the editing data for other apps";
pub(super) const PATTERN_PLACEMENT: &str =
    "pattern fills and strokes whose placement cannot be read are written gray in the editing data for other apps";
pub(super) const CLIPPING: &str = "clipping groups and clipping layers whose clipping object isn't a path, and the clipping groups inside them, are written as their art cut to that object in the editing data for other apps";
pub(super) const NOT_CUT: &str = "art and clipping objects that cannot be cut to each other are left out of the editing data for other apps";
pub(super) const CLIP_PAINT: &str = "the fills and strokes of clipping paths that a plain fill and line can't draw are written as paths of their own inside the clipping (fills under the clipped art, strokes over it) in the editing data for other apps";
pub(super) const LIVE: &str =
    "repeats, placed documents, intertwines and distorted images are written as their art in the editing data for other apps";
pub(super) const DEEP_DISTORTED: &str = "images changed by Perspective Distort or Free Distort nested 8 deep in opacity masks, symbols, live objects and pattern tiles are written as the nearest parallelogram in the editing data for other apps";
pub(super) const GRAPHS: &str = "graphs are written as their art, without their data or settings, in the editing data for other apps";
pub(super) const SERIES_PAINT: &str = "some fills or strokes kept for graph series, gradients among them, are left out of the graph's records in the editing data for other apps, where the drawn art keeps those it shows";
pub(super) const STROKES: &str = "strokes a plain line can't draw (inside or outside the path, variable width, complex dash patterns, dots, gradients, patterns, arrowheads, and dashes fitted to corners on objects that an art style doesn't hold with them) are written as filled outlines (dashes fitted to corners in lists of five or more than six lengths, on strokes that are arrowed, overprinted or painted with a gradient or a pattern, beside such strokes, brushed strokes, pattern fills, several gradients or fills and strokes with effects of their own, on objects with a shadow, glow, feather, Warp, Distort & Transform or Blur effect or with a knockout shape, on clipping paths, in graphs, live objects, symbols' and pattern tiles' own art, groups with effects and art cut to a clipping object, on a large canvas, in version 14 data, where the object would not draw as its outlines, past 256 objects with such dashes, type among them, and after 512 of them were compared with their outlines), and brushed strokes as their brush's art, hidden ones left out, in the editing data for other apps";
pub(super) const MASKED_SUBLAYERS: &str = "sublayers of layers with opacity masks are written as groups, without the color and the Template, Preview, Print and Dim Images settings that only layers have, in the editing data for other apps";
pub(super) const DEEP_MASKS: &str =
    "opacity masks more than 8 deep in opacity masks, symbols, live objects and pattern tiles are left out of the editing data for other apps";
pub(super) const EFFECTS: &str = "live effects other than geometry effects are left out of the editing data for other apps";
pub(super) const EFFECT_LOOKS: &str = "some shadows, glows, feathers and blurs show in other apps only once their object is edited: those of images, symbol instances, meshes, blends and envelopes, of the members of a group with effects or a style, of brushed strokes, strokes of varying width and dashes aligned to corners, of objects with patterns, several gradients, effects on a fill or stroke, other live effects beside them or two shadows, glows or blurs, and those past the first 33,554,432 pixels of them. Looks that need opacity masks nested too deep keep only their vector art. Feather looks that keep a gradient may show sharp color edges";
pub(super) const CMYK_EFFECT_LOOKS: &str = "some effect looks in this CMYK document use RGB pixels and lose their original inks";
pub(super) const HIDDEN_EFFECTS: &str = "hidden objects in a group, layer or compound shape with a Pathfinder operation, a 3D effect or a Vector Halftone are written without the effects that change its shape or place, and those other than plain paths are left out of symbols and patterns, in the editing data for other apps";
pub(super) const SWATCHES: &str = "freeform gradient swatches, gradient swatches of more than 256 stops, and pattern swatches whose patterns the data can't define, are left out of the editing data for other apps";
pub(super) const SYMBOL_LIMIT: &str = "symbol instances past 16,000,000 objects of symbol art in all are left out of the editing data for other apps";
pub(super) const SYMBOL_SLICE_EFFECTS: &str =
    "symbol artwork can look different in the editing data for other apps when 9-slice guides cut it after effects are applied";
pub(super) const SYMBOL_SIZE_EFFECTS: &str = "effects that change the shape of symbol artwork can have another size or direction in the editing data for other apps, where the artwork has an opacity mask with effects, template layers or a color adjustment beside images, and in pattern tiles and symbols on a large canvas";
pub(super) const OBJECT_LIMIT: &str = "art past 4,000,000 objects in all, copies of symbol, brush and pattern art and those made by Transform effects, repeats and blends past 4,000,000 anchor points, bytes of text and gradient stops in all, and the names of the objects in those copies past 4,000,000 bytes in all are left out of the editing data for other apps";
/// The warnings of the limits a save has in all, which art is left out for.
pub(super) const SAVE_LIMITS: [&str; 3] = [OBJECT_LIMIT, images::IMAGE_DATA, SYMBOL_LIMIT];
pub(super) const DYNAMIC_TEXT: &str = "Dynamic Text is written as the sizes and word spacing the type is drawn at in the editing data for other apps";

/// The transparency `mode opacity isolate knockout shape Xy` sets: the blending mode ([`blend_code`]),
/// the opacity, Isolate Blending, Knockout Group (0 off, 1 on, 2 neutral) and Opacity & Mask Define
/// Knockout Shape. It stays set for the objects that follow, as the lock and hidden state do; a
/// group, a clipping group or a layer takes it after its end.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Xy {
    blend: BlendMode,
    opacity: f32,
    isolate: bool,
    knockout: Knockout,
    shape: bool,
}

impl Xy {
    /// The state before any `Xy`, and an opaque path's.
    const OPAQUE: Xy = Xy { blend: BlendMode::Normal, opacity: 1.0, isolate: false, knockout: Knockout::Off, shape: false };
    /// A group's or a layer's without transparency of its own (no `Xy` after its end).
    const PLAIN: Xy = Xy { knockout: Knockout::Neutral, ..Self::OPAQUE };

    /// `n`'s transparency.
    fn of(n: &Node) -> Xy {
        Xy { blend: n.blend, opacity: opacity(n.opacity), isolate: n.isolate, knockout: n.knockout, shape: n.knockout_shape }
    }

    /// Fill or stroke `i`'s own transparency.
    fn of_item(i: &AppearanceItem) -> Xy {
        Xy { blend: i.blend(), opacity: opacity(i.opacity()), ..Self::PLAIN }
    }

    /// Does a single object draw the same with and without this transparency (knockout is among
    /// several)?
    fn draws_plain(self) -> bool {
        Xy { knockout: Knockout::Neutral, ..self } == Self::PLAIN
    }

    /// As a path's own: isolation and knockout are a group's.
    fn object(self) -> Xy {
        Xy { isolate: false, knockout: Knockout::Off, ..self }
    }
}

/// Opacity `v` as `Xy` holds it: 0 to 1, and 1 for a value that is not a number.
fn opacity(v: f32) -> f32 {
    if v.is_finite() { v.clamp(0.0, 1.0) } else { 1.0 }
}

/// Does fill or stroke `i` have an opacity or a blending mode of its own?
fn translucent(i: &AppearanceItem) -> bool {
    i.opacity() < 1.0 || i.blend() != BlendMode::Normal
}

/// The number `Xy` gives blending mode `b`.
fn blend_code(b: BlendMode) -> u8 {
    match b {
        BlendMode::Normal => 0,
        BlendMode::Multiply => 1,
        BlendMode::Screen => 2,
        BlendMode::Overlay => 3,
        BlendMode::SoftLight => 4,
        BlendMode::HardLight => 5,
        BlendMode::ColorDodge => 6,
        BlendMode::ColorBurn => 7,
        BlendMode::Darken => 8,
        BlendMode::Lighten => 9,
        BlendMode::Difference => 10,
        BlendMode::Exclusion => 11,
        BlendMode::Hue => 12,
        BlendMode::Saturation => 13,
        BlendMode::Color => 14,
        BlendMode::Luminosity => 15,
    }
}

/// A graph to write live when its art and the definitions of its graph designs have room
/// ([`Writer::graph_end`]).
struct LiveGraph {
    records: crate::ai_graph::Records,
    /// The patterns that paint the series' drawn marks.
    patterns: Vec<Paint>,
    /// The definitions its designs still need, each with its design's name, and the objects they count as.
    definitions: Vec<(String, String)>,
    objects: usize,
    /// When its records style its labels, which the reader takes from its type: how many type objects had
    /// been written as their outlines before it.
    outlined: Option<usize>,
}

/// What the writer had charged when a part of the art started ([`Writer::charges`]).
#[derive(Clone, Copy)]
struct Charges {
    objects: usize,
    symbol_nodes: u64,
    kept_objects: usize,
    kept_symbol_nodes: u64,
    /// What [`Writer::tile_work`] had left, and what the definitions written had taken of it.
    tile_work: usize,
    kept_tile_work: usize,
    copied_anchors: usize,
    kept_copied_anchors: usize,
    left_out: usize,
    /// [`on_path::OnPath::cut`].
    on_path_cut: usize,
    replaced: usize,
    left_out_anchors: usize,
    missing_anchors: usize,
    /// [`Writer::depth_refusals`].
    depth_refusals: usize,
    symbols_left_out: usize,
    /// The objects written with the graphic style they are linked to, and those of them in the
    /// definitions written.
    links: usize,
    kept_links: usize,
    /// The objects written with a style ([`styles::Styles::used`]).
    styled: usize,
    /// What the reader spends on brushed paths ([`brushes::Brushes::compared`]), and what it spends on
    /// those in the definitions written.
    compared: crate::import::BrushWork,
    kept_compared: crate::import::BrushWork,
    /// The reader's checks left ([`Writer::checks_left`]), and those the definitions written took.
    checks_left: usize,
    kept_checks: usize,
    /// [`Writer::page_comparisons`] and [`Writer::mask_comparisons_left`], which the art in definitions
    /// takes none of.
    page_comparisons: usize,
    mask_comparisons_left: usize,
    /// The images written without their Warp for lack of a check, and those in the definitions written.
    drawn_warps: usize,
    kept_drawn_warps: usize,
    /// [`Writer::image_shapes`], and those in the definitions written.
    image_shapes: ImageRoom,
    kept_image_shapes: ImageRoom,
    /// [`Writer::objects_left_out`] and [`Writer::image_bytes_left_out`].
    objects_left_out: usize,
    image_bytes_left_out: usize,
    /// [`Writer::image_effects_short`] and [`Writer::image_effects_crowded`], and those of them in the
    /// definitions written.
    image_effects_short: usize,
    kept_image_effects_short: usize,
    image_effects_crowded: usize,
    kept_image_effects_crowded: usize,
    /// [`Writer::shaped_effects_written`], and how many of them are in the definitions written.
    shaped_effects_written: usize,
    kept_shaped_effects_written: usize,
    /// [`Writer::effects_left_out`], and those of them in the definitions written.
    effects_left_out: usize,
    kept_effects_left_out: usize,
    /// [`Writer::painted`], and the Repeaters written without their distortion with those of them in
    /// the definitions written.
    painted: usize,
    undistorted: usize,
    kept_undistorted: usize,
    /// [`Writer::dash_checks_left`], and the checks taken in the definitions written.
    dash_checks_left: usize,
    kept_dash_checks: usize,
    /// [`Writer::freeform_patches`] and [`Writer::piece_stops`], and those the definitions written
    /// used.
    freeform_patches: usize,
    kept_freeform_patches: usize,
    piece_stops: usize,
    kept_piece_stops: usize,
    /// The lengths of [`Writer::mesh_order`] and [`Writer::name_order`].
    meshes: usize,
    names: usize,
    /// The length of [`Writer::named`], 0 without it.
    named: usize,
    /// [`Writer::mesh_link_bytes`], and those of the meshes in the definitions written.
    mesh_link_bytes: usize,
    kept_mesh_link_bytes: usize,
    /// [`Writer::mesh_link_spare`].
    mesh_link_spare: usize,
    /// The reader's checks of Transform's copies left ([`Writer::copies_left`]), and those that the
    /// definitions written took.
    copies_left: crate::import::CopyChecks,
    kept_copies: crate::import::CopyChecks,
}

#[derive(Clone, Copy)]
struct EnvelopeContents {
    level: (u32, u32),
    copied: bool,
    member: NodeId,
}

/// Which images may keep their effects in an art style, which holds their pixels twice or more, but
/// for a Warp alone ([`Writer::check_left`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ImageEffects {
    /// Those with shadows, glows, feathers, blurs and Transforms, with a Warp beside the others, with
    /// several Warps, and with a Warp under an opacity mask.
    All,
    /// Those with shadows, glows, feathers and blurs alone, for one of them that the others left no
    /// room for its effects ([`Writer::image_effects_short`]): how many objects lost their effects then
    /// ([`Writer::effects_left_out`]).
    RasterTried(usize),
    /// The same as [`Self::All`], where [`Self::RasterTried`] left other art without room, or no fewer
    /// objects without their effects.
    AllAgain,
    /// Those with shadows, glows, feathers and blurs alone.
    Raster,
    /// None.
    None,
}

impl ImageEffects {
    /// Whether images with Transforms, or with a Warp and other effects, may keep them.
    fn shapes(self) -> bool {
        matches!(self, Self::All | Self::AllAgain)
    }
}

/// Which images' effects were given up for the object limit ([`Writer::image_effects_crowd`]), and
/// not for the limit on image data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ImagesCrowded {
    /// Those of images with Transforms, or with a Warp and other effects ([`ImageEffects::shapes`]).
    shapes: bool,
    /// Those of images with shadows, glows, feathers and blurs alone.
    raster: bool,
}

impl ImagesCrowded {
    /// The same once `now` gives way to `fewer`, for the object limit with `objects`: what was given up
    /// before was given up for the reason it had then.
    pub(super) fn after(self, now: ImageEffects, fewer: ImageEffects, objects: bool) -> Self {
        let shapes = if now.shapes() { objects } else { self.shapes };
        let raster = if now == ImageEffects::None { self.raster } else { objects };
        Self { shapes: shapes && !fewer.shapes(), raster: raster && fewer == ImageEffects::None }
    }
}

/// Room within the object limit and the limit on image data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ImageRoom {
    objects: usize,
    bytes: usize,
}

impl ImageRoom {
    /// `self` with `other` added.
    fn plus(self, other: Self) -> Self {
        Self { objects: self.objects.saturating_add(other.objects), bytes: self.bytes.saturating_add(other.bytes) }
    }

    /// `self` with `other` taken off.
    fn less(self, other: Self) -> Self {
        Self { objects: self.objects.saturating_sub(other.objects), bytes: self.bytes.saturating_sub(other.bytes) }
    }
}

/// The room that the art of opacity masks taken out again took: all of it, and the part of it in
/// [`Writer::image_shapes`].
#[derive(Clone, Copy, Default)]
struct MaskRoom {
    total: ImageRoom,
    shapes: ImageRoom,
}

pub(super) struct Writer<'a> {
    /// Template layers are written with their own Print and Dim Images settings, as in an EPS's data.
    pub(super) template_settings: bool,
    /// A Scribble was made into an art style's text, so the header says which way its angle turns
    /// ([`super::SCRIBBLE_ANGLES`]). The style may be left out after all: the comment then says
    /// nothing of the data.
    pub(super) scribbles: bool,
    /// The page of an EPS that carries the data, which its reader compares the art with.
    pub(super) eps_page: Option<craft_geom::Rect>,
    doc: &'a Document,
    /// Swatches by name for each document whose linked mesh points need them.
    mesh_palettes: RefCell<HashMap<*const Document, HashMap<&'a str, &'a Swatch>>>,
    /// The document → art space.
    to_art: Affine,
    /// Which `.ai` files' form the data takes.
    pub(super) version: super::AiVersion,
    cms: Arc<Cms>,
    /// The profiles the samples of images are read through: those the document is assigned, whichever
    /// ones are active, and the active ones when it has none ([`images::image_profiles`]).
    image_cms: Arc<Cms>,
    /// Reduction applied to the document canvas; definitions keep their coordinate spaces.
    pub(super) mask_canvas_scale: f64,
    /// Expanded pattern tiles already reach layer units through to_art.
    pattern_mask_art: bool,
    pub(super) body: String,
    pub(super) warnings: Vec<String>,
    /// The lock and hidden state (`A`, `Xw`) the last operators set; `None` at a layer's start.
    state: Option<(bool, bool)>,
    /// The transparency the last `Xy` set; `None` when it isn't known (after an opacity mask, whose
    /// art's last `Xy` stays set).
    gs: Option<Xy>,
    /// Where the state block of the group ended last starts and ends in [`Self::body`].
    block_start: usize,
    block_end: usize,
    /// The region the art being written is cut to (a clipping path's, in document space).
    clip: Option<PathData>,
    /// Symbols, live objects and pattern tiles being written inside one another.
    nest: u32,
    /// Do the objects of the group or layer being written knock each other out?
    knocks_out: bool,
    /// Pattern tiles being written inside one another, a pattern's definition counted as its tiles.
    pattern_depth: u32,
    /// How many objects the one being written is inside, itself included: at least as deep as it is
    /// read back ([`vectorcraft_doc::MAX_DEPTH`]). The art of a symbol, a pattern or a brush is
    /// counted from its own definition.
    depth: usize,
    /// The objects written with their names so far in the parts a clipping path paints, in the order
    /// written, while those are written ([`Self::clip_part`]). Art taken back out takes its objects off
    /// the end ([`Self::give_back`]).
    named: Option<Vec<NodeId>>,
    /// The XML ids objects are named with so far.
    ids: HashSet<String>,
    /// The number the next object named after each XML id tries first.
    next: HashMap<String, u64>,
    /// The document's brushes, read the first time a brushed stroke is written.
    brushes: Option<Vec<vectorcraft_brush::Brush>>,
    /// How the art being written follows an overprinting brush stroke. The art of definitions, of opacity
    /// masks and of a pattern's tiles keeps its own overprint.
    brush_marks: brush_marks::BrushMarks,
    /// How many more objects the symbols in the art of overprinting brush strokes may be written as.
    marked_symbol_room: usize,
    /// The objects of the symbol art written so far, within [`vectorcraft_doc::MAX_SYMBOL_NODES`].
    symbol_nodes: u64,
    /// The objects written so far, counted as the reader counts the objects it reads.
    objects: usize,
    /// How many objects were written that are not groups, unpainted clipping paths or the paths
    /// that carry a clipping object's dictionary. The objects of
    /// definitions and of opacity masks count only while those are written.
    painted: usize,
    /// How many times a Repeater's copies were written without its distortion
    /// ([`Self::note_undistorted`]).
    undistorted: usize,
    /// The art being written has the copies of distorted Repeaters in groups
    /// ([`vectorcraft_effects::UndistortedCopies::Groups`]).
    undistorted_groups: bool,
    /// How many copies of art that repeats in the data the art being written is in: the art of a
    /// symbol instance or an inline graphic written as that art, the pieces of a stroke of a brush
    /// with art of its own and a pattern's tiles. The anchors of the paths in it, the bytes of the text
    /// of the type in it ([`vectorcraft_brush::type_size`]) and the lines of its gradients
    /// ([`vectorcraft_doc::live::gradient_lines`]) are charged ([`Self::take_art`]).
    copied: u32,
    /// The anchors and bytes of text of such copies written so far, and of those in the definitions
    /// written.
    copied_anchors: usize,
    definition_copied_anchors: usize,
    /// The anchors and bytes of text of the paths and type made for copies and left out for
    /// [`Self::max_copied_anchors`].
    refused_anchors: usize,
    /// The bytes of the changes of live instances in copies that were serialized and didn't fit
    /// ([`Self::refuse_text`]).
    refused_texts: usize,
    /// The anchors and bytes of text of the copies made, the anchors of the outlines made of their
    /// type, the bytes of the long texts of their images, and the objects of the pieces of brushes among
    /// them, written or not ([`Self::copy_left_out`], [`Self::outlines_made`],
    /// [`Self::image_text_made`]).
    made_anchors: usize,
    /// The boxes of the symbols' art, once objects are measured ([`Self::cut_away`]).
    symbol_boxes: Option<vectorcraft_doc::SymbolBoxes<'a>>,
    /// The most anchors of copies written ([`copies::MAX_COPIED_ANCHORS`]).
    max_copied_anchors: usize,
    /// The bytes of the names written for objects and layers in such copies and in those that effects,
    /// repeats and blends make ([`Self::name_in_room`]), and the most of them
    /// ([`copies::MAX_COPIED_NAMES`]).
    copied_names: usize,
    max_copied_names: usize,
    /// The document's symbol instances ([`copies::instance_ids`]).
    pub(super) instances: HashSet<NodeId>,
    /// What the symbols and patterns whose definitions didn't fit fell short of, by name
    /// ([`Self::still_short`]).
    short_symbols: HashMap<String, copies::Shortfall>,
    short_patterns: HashMap<String, copies::Shortfall>,
    /// How many times art was left out for [`Self::max_objects`] or [`Self::max_copied_anchors`], or a
    /// copy of an image for the limit on image data ([`Self::image_data_fits`]), and for
    /// [`Self::max_copied_anchors`] alone.
    left_out: usize,
    left_out_anchors: usize,
    /// How many of the times in [`Self::left_out`] were in definitions, live blends, live envelopes
    /// or objects with their art style ([`styles::Styling::Cut`]) that something else is written in
    /// place of ([`Self::replaced_since`]).
    replaced: usize,
    /// How many times art was left out for [`Self::max_copied_anchors`], without those that count in
    /// [`Self::replaced`]: the art missing from the copies written ([`Self::copy_whole`]).
    missing_anchors: usize,
    /// How many times a symbol wasn't defined because [`MAX_NEST`] others were being defined, or
    /// because it fell short for that ([`Self::still_short`]).
    depth_refusals: usize,
    /// Which images may keep their effects in an art style ([`Self::check_left`]).
    pub(super) image_effects: ImageEffects,
    /// Which of the others may not for the object limit.
    pub(super) images_crowded: ImagesCrowded,
    /// An image was written so with shadows, glows, feathers and blurs alone.
    image_effects_written: bool,
    /// An image was written so with Transforms, or with a Warp and such effects, another Warp or an
    /// opacity mask.
    image_shapes_written: bool,
    /// What those images take beside their drawn looks: the image itself and the group of the look.
    image_shapes: ImageRoom,
    /// That room in the pattern and symbol definitions written.
    definition_image_shapes: ImageRoom,
    /// Room returned when opacity mask art is cut for a limit, including the share of its shaped images.
    mask_taken_out: MaskRoom,
    /// How many images with shadows, glows, feathers and blurs alone were written without them for the
    /// limit on image data, where there is room for them without [`Self::image_shapes`]
    /// ([`Self::room_without_shapes`]), and how many of them are in the pattern and symbol definitions
    /// written.
    image_effects_short: usize,
    definition_image_effects_short: usize,
    /// The same for the object limit alone.
    pub(super) image_effects_crowded: usize,
    definition_image_effects_crowded: usize,
    /// How many images with Transforms or a Warp also have shadows, glows, feathers or blurs that
    /// their drawn looks leave out, and how many of them are in the definitions written.
    shaped_effects_written: usize,
    definition_shaped_effects_written: usize,
    /// The objects needed by art left out for a limit. A refusal without an object count needs at
    /// least one. Art written again another way no longer counts ([`Self::replaced_since`]).
    objects_left_out: usize,
    /// The image data of images left out for the limit on it. Images written again another way no
    /// longer count ([`Self::replaced_since`]).
    image_bytes_left_out: usize,
    /// How many objects were written without their effects ([`Self::effects`], [`EFFECTS`]), and how
    /// many of them are in the pattern and symbol definitions written.
    effects_left_out: usize,
    definition_effects_left_out: usize,
    /// An image was left out for the limit on image data.
    image_left_out: bool,
    /// How many times a definition fell short of a limit ([`Self::shortfall`]).
    shortfalls: usize,
    /// How many times something was written another way at the object limit ([`Self::warn_of_limit`]).
    limits_told: usize,
    /// How many times a symbol's art, an instance's or an inline graphic's, was left out for
    /// [`vectorcraft_doc::MAX_SYMBOL_NODES`].
    symbols_left_out: usize,
    /// The objects of the pattern and symbol definitions written so far, which stay written when
    /// the art that first used them is not ([`Self::give_back`]).
    definition_objects: usize,
    /// The objects of symbol art in those definitions ([`Self::symbol_nodes`]).
    definition_symbol_nodes: u64,
    /// What the pattern tiles written one by one may still hold.
    pub(super) tile_work: TileWork,
    /// What the tiles in those definitions took of it.
    definition_tile_work: usize,
    /// The objects in those definitions written with the graphic style they are linked to.
    definition_links: usize,
    /// What the reader spends on the brushed paths in those definitions.
    definition_compared: crate::import::BrushWork,
    /// The reader's checks the art in those definitions takes ([`Self::checks_left`]).
    definition_checks: usize,
    /// How many images with a Warp or Transforms were written as their drawn look with too few checks
    /// left ([`Self::check_left`]) or too little left for their effects ([`Self::object_style`]), and how
    /// many of them are in those definitions.
    drawn_warps: usize,
    definition_drawn_warps: usize,
    /// The Repeaters in those definitions written without their distortion ([`Self::undistorted`]).
    definition_undistorted: usize,
    /// How many of [`Self::dash_checks_left`] the definitions written took.
    definition_dash_checks: usize,
    /// The mesh patches and piece stops of the gradients in those definitions
    /// ([`Self::freeform_patches`], [`Self::piece_stops`]).
    definition_freeform_patches: usize,
    definition_piece_stops: usize,
    /// The bytes of swatch names of the meshes in those definitions ([`Self::mesh_link_bytes`]).
    definition_mesh_link_bytes: usize,
    /// The largest [`Self::mesh_link_spare`] when a definition was written. It stays reserved
    /// when art that uses the definition is given back.
    definition_mesh_link_spare: usize,
    /// The reader's checks of Transform's copies that those definitions take ([`Self::copies_left`]).
    definition_copies: crate::import::CopyChecks,
    /// The most objects written ([`Self::take_objects`]): the most the reader reads,
    /// [`crate::import::MAX_EDITING_OBJECTS`].
    pub(super) max_objects: usize,
    /// The document → the space gradients' matrices (`Xm`, `Bm`, `Bc`) and focal points are
    /// written in: art space, and in a pattern's definition [`Self::tile_grad_space`].
    grad_space: Affine,
    /// The pattern's space (y down) → the space a pattern's definition writes gradients' matrices
    /// in: the canvas's (y down), from art space's origin there.
    tile_grad_space: Affine,
    /// The document → the canvas (y down), the space of a gradient's transformation in `Bg`; in a
    /// pattern's definition, the pattern's space turned y up.
    canvas: Affine,
    /// The gradient definitions, in the order they are first used.
    gradients: paints::GradientDefs,
    /// The gradients whose stops mix a spot ink with process inks, in process colors.
    mixed_ink_ramps: ai_ops::MixedInkRamps,
    /// The number the next new gradient definition's name tries first (1 is `Gradient`).
    next_gradient: u64,
    /// The pattern definitions written, each after those its art uses.
    patterns: paints::PatternDefs,
    /// What each pattern's definition holds and how deep its tiles nest, by pattern name. The tiles
    /// are those of [`Self::symbol_doc`], whatever document is being written.
    pattern_forms: RefCell<HashMap<String, folds::NestedForm>>,
    /// The patterns whose definitions are being written.
    defining: Vec<String>,
    /// Writing the palette: the definitions it adds are for its swatches only.
    in_palette: bool,
    /// Art space's origin on the canvas (y down), where a placed file's box starts.
    canvas_origin: (f64, f64),
    /// The binary parts of the program (images' samples, placed files' previews), each in the
    /// text as a mark ([`PAYLOAD`], its index, [`PAYLOAD`]).
    pub(super) payloads: Payloads,
    /// How many bytes [`Self::payloads`] puts in the program.
    payload_bytes: usize,
    /// How many parts of the data written on `%_` lines (opacity masks' art, patterns' tiles) the
    /// art being written is in.
    hidden: u32,
    /// The `hidden` and `nest` values at which the objects of the opacity mask's art being written
    /// are written: objects there may be written with their art styles, and type in it or in its
    /// groups as type ([`Self::text`]).
    mask_level: Option<(u32, u32)>,
    /// The `hidden` and `nest` values at which the objects of the art of a placed file on the layers are
    /// written: brushed paths there keep their brush ([`Self::placed_with_style`]).
    placed_file_level: Option<(u32, u32)>,
    /// The `hidden` value at which the art of the pattern's tile being written is written: type there
    /// and in the opacity masks of its objects is written as type ([`Self::text`]).
    tile_level: Option<u32>,
    /// The patterns that an envelope of the document distorts with its contents
    /// ([`distorted_patterns`]). The reader checks a live envelope against its drawn art before it
    /// makes the type of the tiles, so type in these tiles is written as its outlines.
    pub(super) distorted_patterns: HashSet<String>,
    /// The envelope contents currently being written ([`Self::envelope`]). Its level allows text
    /// objects to keep their type, and only the direct member can keep a text-variable binding.
    contents_level: Option<EnvelopeContents>,
    /// The `hidden` and `nest` values at which a live blend's key objects are written
    /// ([`Self::blend`]): text objects there keep their type.
    blend_level: Option<(u32, u32)>,
    /// How many text objects were written as their outlines ([`Self::text`]).
    outlined: usize,
    /// The image just written was written as a placed file.
    placed: bool,
    /// The editing copy holds the RGB profile assigned to the document, so the RGB samples of its
    /// images are written as numbers in it ([`Self::image`]).
    pub(super) images_in_profile: bool,
    /// The art being written is what an envelope draws, which the reader compares with the envelope's
    /// contents ([`Self::envelope`]): with [`Self::images_in_profile`] its linked images are embedded,
    /// as they are there, and else their previews keep the numbers they have there.
    envelope_look: bool,
    /// The `%_` lines and nesting ([`Self::hidden`], [`Self::nest`]) at which the copy of a styled
    /// object on the layers is being written after its drawn look: an image that is that object or in
    /// that group is written there as a placed file when it is linked ([`Self::styled_object`]).
    styled_copy: Option<(u32, u32)>,
    /// The images being written are those of a styled image, checked against the limit on image
    /// data as a whole after writing ([`Self::styled_object`]).
    images_fit: bool,
    /// The art being written is that of a piece of a warped or distorted image
    /// ([`vectorcraft_doc::NodeExtras::warp_piece`]).
    in_piece: bool,
    /// The type just written was written as type, not as its outlines.
    typed: bool,
    /// The group just written is a graph's art, which its records go with ([`Self::graph_end`]).
    graphed: bool,
    /// The `%_` lines and nesting ([`Self::hidden`], [`Self::nest`]) at which an object of the
    /// document's own tree, or its copy in a layer of its own ([`Self::layered`]), is being written
    /// after its art style's drawn look ([`Self::styled_object`]).
    own_level: Option<(u32, u32)>,
    /// The `%_` lines and nesting ([`Self::hidden`], [`Self::nest`]) at which the members of a group
    /// written with an art style are being written, in its drawn look and then in the group itself
    /// ([`Self::styled_object`]), where a blend and an envelope may be written live and type as type
    /// ([`Self::at_group`]).
    group_level: Option<(u32, u32)>,
    /// That group's effects leave its members' outlines as they are, so its members may be written
    /// with art styles of their own.
    member_styles: bool,
    /// A member of that group isn't written as itself: a gradient mesh, blend, envelope or symbol
    /// instance that isn't live, type that isn't type, an image that isn't an image, an object
    /// without its live effects, or a gradient that is its average color in the drawn look for the
    /// object limit or that is art in the drawn look alone ([`Self::gradients_flat`]). The group is
    /// written without the style.
    member_lost: bool,
    /// The object at the top level that is being written in a layer of its own ([`Self::layer`]):
    /// the layer has its visibility variables, and its copy in the layer the others
    /// ([`Self::bound_variables`]).
    layered: Option<NodeId>,
    /// While the group of a masked layer's art is being written ([`Self::masked_layer_art`]), the
    /// [`Self::nest`] of its objects: sublayers there are groups ([`Self::sublayer_group`]), and those of
    /// masks', brushes', live objects' and patterns' art, which are nested deeper, are layers.
    sublayers_grouped: Option<u32>,
    /// The layers and objects bound to variables so far, in the order they are written: each one's
    /// id ([`Self::bound_id`]), its XML id and the variables it is bound to
    /// ([`Self::bound_variables`]), or no variables for a copy of bound type that is written as its
    /// outlines ([`Self::note_outlined_copy`]).
    bound: Vec<(vectorcraft_doc::NodeId, String, Vec<String>)>,
    /// The objects in a group that their Crop Marks, a Transform or the effects of their frame make,
    /// each with the id the group took from it ([`variables::marked_objects`]).
    pub(super) marked: HashMap<NodeId, NodeId>,
    /// The changed copies of the widened pieces being written ([`Self::warp_pieces`]: each piece and
    /// its clipping path), and the objects of an envelope's contents whose type is written with its
    /// characters' stroke as the object's, each with the object it is written in place of.
    widened: HashMap<*const Node, *const Node>,
    /// The text document: the stories of the type written as text.
    pub(super) texts: texts::TextDoc,
    /// The area type with wrap shapes that may be written as type ([`texts::wraps_held`]).
    pub(super) wraps_held: HashSet<NodeId>,
    /// The type whose characters' stroke is a stroke of its own here: on the layers
    /// ([`texts::with_own_strokes`]), and while they are written in the art of the symbol being defined
    /// ([`Self::own_symbol_strokes`]) or in an envelope's contents ([`texts::own_contents_strokes`]).
    pub(super) own_strokes: HashSet<NodeId>,
    /// Such type in the instances written as their symbols' art ([`Self::placed_type`]), by ids that no
    /// other object has.
    pub(super) placed_strokes: HashSet<NodeId>,
    /// The containers whose hidden members are kept without the geometry effects of the others, or
    /// left out of a definition, as baking left them ([`super::note_moved_from_hidden`]).
    pub(super) hidden_moved: HashSet<NodeId>,
    /// Area type with wrap shapes was written as type.
    wrapped_typed: bool,
    /// Symbol instances on the layers may be written as instances ([`Self::live_instance`]); false
    /// on a large canvas, where they are written as their art.
    pub(super) symbols_live: bool,
    /// The document symbols and patterns are defined from: on a large canvas, the document at its own
    /// size (their art is in its own space, which the canvas's scale doesn't change).
    pub(super) symbol_doc: &'a Document,
    /// The document before baking, whose symbols' art the canvas places ([`Self::placing_doc`]).
    pub(super) live: &'a Document,
    /// The art of a symbol of the document holds type ([`Self::define_mask_symbols`]).
    typed_symbols: bool,
    /// What the art of each symbol that is an inline graphic places ([`Self::define_placed_symbols`]).
    inline_symbols: HashMap<&'a str, symbols::PlacedSymbols<'a>>,
    /// What the document's brushes and placed documents draw, once worked out
    /// ([`Self::resource_symbols`]).
    resource_symbols: Option<Arc<symbols::ResourceSymbols<'a>>>,
    /// A symbol's art is being written ([`Self::define_symbol`]).
    in_symbol: bool,
    /// The document → the space an instance's `RTransformMatrix` takes its symbol's art to: art
    /// space, and in a symbol's art the canvas's turned y up about art space's origin there.
    instance_space: Affine,
    /// The symbol definitions written (`%AI14_BeginSymbol` … `%AI10_EndSymbol`), each after those
    /// its art uses, and their names.
    symbol_defs: Vec<String>,
    defined_symbols: HashSet<String>,
    /// How many of them hold type written as type, which names stories of [`Self::texts`].
    typed_definitions: usize,
    /// The symbols whose definitions are being written.
    defining_symbols: Vec<String>,
    /// Whether each symbol's own art paints with a pattern, and the symbols its instances use
    /// ([`Self::symbol_own_patterns`]).
    pattern_symbols: HashMap<String, (bool, Vec<String>)>,
    /// Whether each symbol's art paints with a pattern, nested symbols included
    /// ([`Self::symbol_paints_pattern`]).
    patterned_symbols: HashMap<String, bool>,
    symbol_omissions: HashMap<*const Node, symbols::OmissionFacts>,
    /// The objects of the art of each symbol, brush and pattern copied that show in no copy, by the
    /// art's address and whether it is cut to a region ([`Self::unshown_in`]).
    unshown: HashMap<(*const Node, bool), Rc<HashSet<*const Node>>>,
    /// Pattern references or tiles were written in the art ([`Self::define_symbol`] starts it over
    /// for each symbol's art).
    wrote_pattern: bool,
    /// The symbols whose definitions write pattern paint: a brushed stroke's brush art or a live
    /// object's art can paint with a pattern that the symbol's own objects don't name.
    pattern_written: HashSet<String>,
    /// Art that draws as it should only where it is was written in the art being written
    /// ([`Self::define_symbol`] starts it over for each symbol's art): a stroke as its outline or its
    /// brush's art, type as its outlines, a live object or a symbol instance as its art, or a shape
    /// with rounded live corners.
    wrote_fixed: bool,
    /// The symbols whose definitions hold such art, nested symbols' included, or are without the
    /// 9-slice guides the canvas cuts their instances by ([`Self::keeps_scale`]).
    fixed_symbols: HashSet<String>,
    /// The 9-slice guides of the symbols that have them, as their definitions hold them.
    pub(super) symbol_grids: crate::symbol_guides::Grids,
    /// The largest scale a live instance in the art being written applies, nested symbols' scales
    /// included, and that of each symbol's definition.
    inner_scale: f64,
    symbol_scales: HashMap<String, f64>,
    /// The entries a symbol's dictionary adds to its art's dictionary, and the art's id.
    root_entries: Option<(vectorcraft_doc::NodeId, String)>,
    /// The entries that go first in the dictionary of the object of this id: a symbol instance's
    /// overrides ([`Self::live_instance`]), or the marks of a masked layer's art and of the sublayers in
    /// it ([`Self::layer_group`]).
    instance_entries: Option<(vectorcraft_doc::NodeId, String)>,
    /// The objects that may be written with an art style, as they were before baking, by id
    /// ([`styles::styled_objects`]).
    /// Those of an instance's art and of an envelope's contents are among them while these are written
    /// ([`Self::lend_styles`]).
    pub(super) styled: HashMap<NodeId, Arc<Node>>,
    /// The type in each symbol's art and the objects of the opacity masks' art there and in each
    /// pattern's tile art that may be written with an art style, by the symbol's or pattern's name
    /// ([`styles::styled_definitions`]). [`Self::define_symbol`] and [`Self::define_pattern`] write
    /// a definition's art with its own as [`Self::styled`].
    pub(super) symbol_styled: BTreeMap<String, styles::StyledMap>,
    pub(super) pattern_styled: BTreeMap<String, styles::StyledMap>,
    /// The type in each symbol's art that baking changed, as it was before, by the symbol's name
    /// ([`styles::unbaked_type`]).
    pub(super) unbaked_type: BTreeMap<String, styles::UnbakedType>,
    /// The symbols whose art has effects that change its shape.
    pub(super) shaped_symbols: ShapedSymbols,
    /// The type in the art that baking made of instances on the layers that may be written with an art
    /// style, as it was before baking, by the instance's id ([`expanded::type_back`]).
    pub(super) expanded_type: expanded::ExpandedType,
    /// The art of the symbols in [`Self::unbaked_type`] with that type, and how many objects baking made
    /// of it ([`Self::unbaked_art`]). It is kept because [`Self::symbol_omissions`] names its groups by
    /// their address.
    unbaked_symbols: HashMap<String, (Arc<Node>, u64)>,
    /// The type written with an art style so far in the definition being written
    /// ([`Self::note_definition_type`]), and that of each definition by its symbol's name.
    definition_type: HashSet<NodeId>,
    symbol_type: HashMap<String, HashSet<NodeId>>,
    /// The type of symbols' art whose Transforms' copies didn't fit in an instance's art, by its id in
    /// the symbol ([`Self::baked_type`]).
    uncopied_type: HashSet<NodeId>,
    /// The document that [`Self::scratch_doc`] makes.
    scratch: Option<Document>,
    /// The symbols of the live document and its placed files before baking, collected once per writer.
    /// Swapped into the scratch document while baking placed art.
    live_symbols: Option<Vec<Symbol>>,
    /// Names of symbols whose art grew past the symbol budget when baked where an instance placed it.
    over_budget_baked_symbols: HashSet<String>,
    /// The patterns whose tile art loses the Warp of a path ([`styles::warped_patterns`]), and those
    /// defined by one repeat of their tiling whose opacity masks do ([`styles::copy_loses_warp`]).
    pub(super) warped_patterns: HashSet<String>,
    /// The patterns whose tile art loses another geometry effect of a path ([`styles::distorted_tiles`]),
    /// and those defined by one repeat whose opacity masks do ([`styles::copy_loses_distort`]).
    pub(super) distorted_tiles: HashSet<String>,
    /// The symbols and patterns whose art loses the Warp of a path where [`Self::drawn_art`] has a copy
    /// of it.
    pub(super) warped_art: styles::WarpedArt<'a>,
    /// The symbols and patterns whose art loses another geometry effect of a path there.
    pub(super) distorted_art: styles::WarpedArt<'a>,
    /// The groups whose pieces may be written with a style of the effects beside their Pathfinder effects
    /// ([`styles::applied_groups`]).
    pub(super) applied_groups: HashSet<NodeId>,
    /// On a large canvas, such groups in symbols' and patterns' art ([`styles::defined_groups`]): their
    /// pieces have a style in the definitions, which are at their own size, and none where the art is
    /// drawn on the layers. On an ordinary canvas they are among [`Self::applied_groups`].
    pub(super) defined_groups: HashSet<NodeId>,
    /// The art styles written ([`styles`]).
    styles: styles::Styles,
    /// An object's drawn look is being written: no object in it is written with a style, and its
    /// effects are the style's.
    in_look: bool,
    /// How many objects with an art style hold the art being written on their `%_` lines, after their
    /// drawn looks ([`Self::styled_object`]).
    styled_around: usize,
    /// Drawn looks hold what shadows, glows, feathers and blurs draw ([`effect_looks`]).
    pub(super) effect_pixels: bool,
    /// How many more pixels of them the looks may hold.
    look_pixels_left: usize,
    /// How many more pixels may be drawn for looks that are then nested too deep to be written.
    unwritten_pixels_left: usize,
    /// The document they are drawn in, made for the first of them.
    effect_stage: Option<Box<effect_looks::EffectStage>>,
    /// How many parts of art drawn for an object (a live object's art, a symbol instance's art, a
    /// brushed stroke's pieces) the art being written is in. Text wrap options are written only
    /// outside them, since only the document's own objects wrap type.
    drawn: u32,
    /// The type just written as outlines, or the symbol instance or live object just written as a
    /// group of its art, has its text wrap options on the rectangle of its bounds
    /// ([`Self::wrap_bounds`]), not in the group's dictionary.
    wrap_moved: bool,
    /// The brushes written ([`brushes`]).
    brush_set: brushes::Brushes,
    /// Freeform gradients may be written as gradient meshes; false on a large canvas, where they are
    /// their average color.
    pub(super) meshes_live: bool,
    /// The art of a live envelope or blend or a pattern's tile is being written, or the paint of a
    /// clipping path with an opacity mask (which only the path itself keeps), where freeform
    /// gradients and gradients along or across strokes are their average color: the reader compares
    /// what an envelope's contents draw, their patterns included, with its drawn art, and reads a
    /// blend's keys as the objects it blends.
    flat_gradients: bool,
    /// A freeform gradient, or one along or across a stroke, was written in the art being written
    /// ([`Self::define_symbol`] starts it over for each symbol's art).
    wrote_gradient_art: bool,
    /// The symbols whose definitions hold such gradients, nested symbols' included.
    gradient_symbols: HashSet<String>,
    /// [`Self::wrote_gradient_art`] and [`Self::gradient_symbols`] for freeform gradients alone.
    wrote_freeform: bool,
    freeform_symbols: HashSet<String>,
    /// How many more patches the meshes of freeform gradients may have, and how many more gradient
    /// stops the pieces of strokes may show between them.
    freeform_patches: usize,
    piece_stops: usize,
    /// How many of those gradients were written as their average color for want of room: past those
    /// patches or stops, or past the object limit, which in the drawn look of a group written with an
    /// art style also costs the group the style ([`Self::member_lost`]). A gradient of a group written
    /// after its art style's drawn look counts once ([`Self::styled_object`]), and one in a definition
    /// doesn't count.
    gradients_flat: usize,
    /// How many of them were for the object limit. One of a group that keeps its art style, which is
    /// its average color for another reason in the drawn look, doesn't count.
    gradients_limited: usize,
    /// How many of the saved document's gradient meshes are not written yet, by id, from before
    /// baking, which copies them ([`meshes::own_meshes`]), in each place one is written
    /// ([`Self::art_place`]). Each counts as one object, and every other mesh as its patches
    /// ([`Self::write_mesh`]).
    pub(super) own_meshes: HashMap<NodeId, [usize; 2 * meshes::PLACES]>,
    /// The meshes taken from [`Self::own_meshes`], in the order written, so art taken back out puts
    /// them back ([`Self::give_back`]). Those of a definition that stays are not among them
    /// ([`Self::keep_since`]).
    mesh_order: Vec<(NodeId, usize)>,
    /// The bytes of swatch names the reader keeps at the points of the stitched meshes written so far.
    mesh_link_bytes: usize,
    /// The largest excess of the temporary swatch name bound over the kept bytes of any mesh written
    /// so far. Giving back art restores the previous spare and preserves the spare reserved by
    /// definitions ([`Self::give_back`]).
    mesh_link_spare: usize,
    /// How many of the saved document's objects and layers with each name are not written yet, from
    /// before baking, which copies them ([`copies::own_names`]), in each place one is written
    /// ([`Self::art_place`]). Every other name counts as that of a copy ([`Self::name_in_room`]).
    pub(super) own_names: HashMap<&'a str, [usize; 2 * meshes::PLACES]>,
    /// The names taken from [`Self::own_names`], in the order written, as in [`Self::mesh_order`].
    name_order: Vec<(&'a str, usize)>,
    /// The long names that short ones stand for in the document as it is baked
    /// ([`copies::without_long_names`]) and in the art that copies are made of ([`Self::art_to_copy`]).
    pub(super) stand_ins: copies::StandIns,
    /// The art of symbols and patterns by its address, held here so that no other art gets that
    /// address, and as copies are made of it ([`Self::art_to_copy`]).
    copied_art: HashMap<*const Node, (Arc<Node>, Arc<Node>)>,
    /// The brushes with long names in their art as pieces are made with them, by name
    /// ([`Self::brush_to_copy`]).
    copied_brushes: HashMap<String, Option<Rc<vectorcraft_brush::Brush>>>,
    /// The object just written is an envelope's distorted art, which the plugin's `XP` follows
    /// ([`Self::envelope`]).
    deform: bool,
    /// How many more checks envelopes, images with a Warp or Transforms, paths and compound paths with a
    /// Warp or an effect on a fill or stroke, and objects of type with a Warp, outside threads, written
    /// live may take: as many as the reader makes in one file ([`crate::import::ENVELOPE_CHECKS`]), one
    /// or more for an image ([`crate::import::image_checks`]) and one for each of the others.
    checks_left: usize,
    /// How often the reader compares the envelopes and the images with a Warp or Transforms written live
    /// with a page they are on, of the [`crate::import::MAX_PAGE_COMPARISONS`] it makes for one file, and
    /// those pages once one of them is written ([`Self::compared_pages`]).
    page_comparisons: usize,
    compared_pages: Option<Arc<[craft_geom::Rect]>>,
    /// How many pages the reader compares each object that shows in the layers' opacity masks with, by
    /// id ([`Self::weigh_masked`]), and how many more comparisons it makes for such objects written live.
    mask_pages: HashMap<NodeId, usize>,
    mask_comparisons_left: usize,
    /// The comparisons of paths (with a Warp or an effect on a fill or stroke) and type (with a Warp)
    /// with their drawn looks, once there is one ([`Self::path_reads`], [`Self::warp_reads`]).
    warped_type: Option<crate::import::WarpedTypeSave>,
    /// Work left for inferring stroke bounds from drawn looks.
    stroke_bound_pairs: usize,
    /// What geometry effects may still make to compare objects with their drawn looks
    /// ([`crate::import::save_work`]), until [`Self::warped_type`] holds it.
    effect_work: vectorcraft_effects::EffectWork,
    /// How much of it objects that turned out not to fit may still give back.
    work_refunds: vectorcraft_effects::EffectWork,
    /// The objects whose outline the reader compares with their drawn look's, the images with one Warp and
    /// the other objects in opacity masks that are compared with pages, each with what one drawing of it
    /// takes and how many times more that was taken for the drawings after it ([`Self::outline_fits`],
    /// [`Self::drawings_fit`]). `None`: that didn't fit in what was left.
    outlines_fit: HashMap<NodeId, styles::FittedWork>,
    /// What the reader may still spend on outline comparisons for this file.
    outline_work_left: styles::OutlineWork,
    /// How many more strokes of type with an Art brush may be written live, and how much more brush
    /// art they may draw: what the reader has for one file ([`crate::import::MAX_BRUSHED_TYPE`],
    /// [`crate::import::MAX_BRUSHED_ART`]).
    art_left: (usize, usize),
    /// How many more bytes of text the reader may lay out to find what the frames of threads with an
    /// Art brush show ([`crate::import::MAX_FLOWED_TEXT`]).
    flow_left: usize,
    /// How many more objects (type, paths and compound paths) with dashes aligned to corners may be
    /// written with those strokes in their art style: as many as the reader checks in one file
    /// ([`crate::import::MAX_DASH_CHECKS`]), which it spends on all of them.
    dash_checks_left: usize,
    /// How many more such objects may be drawn to compare them with their drawn looks, written
    /// so or not ([`Self::dashes_read`], [`Self::dashed_style`]).
    dash_compares_left: usize,
    /// How many more objects with a Transform that makes copies may be written live, and how much
    /// those may hold: as much as the reader checks in one file.
    copies_left: crate::import::CopyChecks,
    /// How many more such objects may be drawn to see whether their last copy shows, and how much
    /// they may hold: three times what the reader checks in one file, written or not. A member of a
    /// group with live effects in another one is drawn for the outer group, for its own group when
    /// that one is taken out again, and alone.
    copy_draws: crate::import::CopyChecks,
    /// The images read so far and their pixels: an image placed again, and each piece of a warped
    /// image, is read once.
    read_samples: images::SampleCache,
    /// The pixels read last that were written colorized, what colorized them, and the pixels
    /// written ([`Self::colorized`]).
    last_colorized: Option<(images::Read, images::Colorize, images::Read)>,
    /// The images written whole so far, by the address of their data.
    whole_images: HashMap<usize, images::Whole>,
    /// The images written as placed files so far, by the address of their data (which each entry
    /// keeps), each with the indices of its previews in [`Self::payloads`].
    placed_images: images::Written,
    /// The outlines of the clipping groups the art being written is in, in the document (empty in
    /// a definition, an opacity mask's art and a brush's art, which are written apart from them).
    shown: Vec<craft_geom::BezPath>,
    /// The copy of an image that the last [`Self::image`] wrote as a window, when it did.
    windowed: Option<images::Windowed>,
    /// Writing a graph's art with its records ([`Self::graph_records`]): a graph inside it is written
    /// as its art.
    in_graph: bool,
    /// The value of [`Self::nest`] in the art of a symbol whose instance on the layers is written as
    /// that art ([`Self::instance_art`]).
    instance_nest: Option<u32>,
    /// The `Go` line the next object, a graph's series group, is followed by.
    series_tag: Option<String>,
    /// Where the `Go` lines of the graph being written start in [`Self::body`].
    graph_tags: Vec<usize>,
    /// The document's graph designs, and by name the definitions of those the graphs written with
    /// their records so far use.
    designs: crate::ai_graph::Designs<'a>,
    design_definitions: BTreeMap<String, String>,
    /// Graphs with graph designs may be written live; false on a large canvas, where a definition would
    /// hold the design's art at another scale than its copies.
    pub(super) designs_live: bool,
    /// The symbols of the instances beside a graph's painted axis lines may be defined before the graph's art
    /// ([`Self::kept_instances`]), and whether one was.
    pub(super) symbols_ahead: bool,
    symbol_ahead: bool,
    /// The scale of the large canvas the layers are written on, at 1/`canvas_scale`
    /// ([`super::canvas_scale`]); 1 on a plain canvas.
    pub(super) canvas_scale: f64,
    /// On a large canvas, the objects whose blends are drawn from the document at its own size
    /// ([`blends::counted_at_full_size`]): those of the layers, or of the art that
    /// [`Self::node_on_canvas`] is writing.
    pub(super) full_size: blends::FullSize,
    /// The value of [`Self::drawn`] at which [`Self::full_size`]'s objects are written.
    full_size_drawn: u32,
    /// On a large canvas, the symbols whose art is placed at the document's own size
    /// ([`blends::symbols_at_full_size`]).
    pub(super) full_size_symbols: HashSet<String>,
    /// On a large canvas, whether the art of the placed files met so far is drawn at the document's
    /// own size.
    pub(super) file_blends: blends::FileBlends,
    /// How many more objects the reader's blends may lay out ([`crate::import::BLEND_BUDGET`]).
    blend_budget: usize,
    /// How many blends with type in their key objects were written live, and how many text objects
    /// those key objects hold: the reader makes so many of each live
    /// ([`crate::import::MAX_TYPED_BLENDS`], [`crate::import::MAX_KEY_SLOTS`]).
    typed_blends: (usize, usize),
    /// The blends in the key objects of the blend being written, as they are to be written
    /// ([`blends::LiveBlend::inner`]).
    planned_blends: HashMap<NodeId, blends::LiveBlend>,
    /// A blend in a key object of the blend being written couldn't be written live, so neither can
    /// the blend around it.
    key_blend_lost: bool,
    /// Has an object of the document text wrap options? Looked for with the first blend of area type.
    has_text_wrap: Option<bool>,
    /// The place in the document's text threads of the thread each threaded frame is in
    /// ([`Self::thread_of`]). Collected with the first text object looked for.
    threaded_frames: Option<HashMap<NodeId, usize>>,
    /// The entries naming a blend's key object in its dictionary, and the key's id.
    blend_role: Option<(NodeId, String)>,
    /// The visibility variables that the dictionary of the object of this id is written with: of a
    /// clipping path, for its paint written apart ([`Self::clip_paint_part`]).
    lent_bound: Option<(NodeId, Vec<String>)>,
    /// The blends baking left as they are ([`blends::unbaked_blends`]); only these are written live.
    pub(super) unbaked_blends: HashSet<NodeId>,
    /// The Objects on Path groups whose path baking left as it is, and the objects in them that it
    /// left as they are ([`on_path::unbaked_on_path`]); only these groups are written live.
    pub(super) unbaked_on_path: HashSet<NodeId>,
    /// The Objects on Path groups written ([`on_path`]).
    on_path: on_path::OnPath,
    /// The objects in the live objects that baking replaced by their art ([`super::ExpandedLive`]),
    /// which that art holds only copies of.
    pub(super) expanded: HashSet<NodeId>,
    /// The id each object an asset holds is written with ([`assets`]).
    asset_ids: HashMap<NodeId, u64>,
    /// The objects of assets written with their id, and the same in the order they were written,
    /// so art taken back out takes its ids with it ([`Writer::assets_back`]).
    asset_written: HashSet<NodeId>,
    asset_order: Vec<NodeId>,
    /// The objects of assets written without their id, past the ids the reader keeps.
    asset_refused: HashSet<NodeId>,
}

impl<'a> Writer<'a> {
    /// A writer of `doc`'s art through `to_art`; `origin` is art space's origin on the canvas.
    pub(super) fn new(doc: &'a Document, to_art: Affine, origin: (f64, f64)) -> Self {
        Self {
            template_settings: false,
            scribbles: false,
            eps_page: None,
            doc,
            mesh_palettes: RefCell::new(HashMap::new()),
            to_art,
            version: super::AiVersion::Current,
            mask_canvas_scale: 1.0,
            pattern_mask_art: false,
            grad_space: to_art,
            tile_grad_space: Affine::translate((-origin.0, origin.1)),
            canvas: Affine::new([1.0, 0.0, 0.0, -1.0, origin.0, origin.1]) * to_art,
            gradients: paints::GradientDefs::default(),
            mixed_ink_ramps: ai_ops::MixedInkRamps::default(),
            next_gradient: 1,
            patterns: paints::PatternDefs::default(),
            pattern_forms: RefCell::default(),
            defining: vec![],
            in_palette: false,
            canvas_origin: origin,
            payloads: Payloads::default(),
            payload_bytes: 0,
            hidden: 0,
            mask_level: None,
            placed_file_level: None,
            tile_level: None,
            distorted_patterns: HashSet::new(),
            contents_level: None,
            blend_level: None,
            outlined: 0,
            placed: false,
            images_in_profile: false,
            envelope_look: false,
            styled_copy: None,
            images_fit: false,
            in_piece: false,
            typed: false,
            graphed: false,
            own_level: None,
            group_level: None,
            member_styles: false,
            member_lost: false,
            layered: None,
            sublayers_grouped: None,
            bound: vec![],
            marked: HashMap::new(),
            widened: HashMap::new(),
            asset_ids: assets::art_ids(doc),
            asset_written: HashSet::new(),
            asset_order: vec![],
            asset_refused: HashSet::new(),
            texts: texts::TextDoc::for_document(doc),
            wraps_held: HashSet::new(),
            own_strokes: HashSet::new(),
            placed_strokes: HashSet::new(),
            hidden_moved: HashSet::new(),
            wrapped_typed: false,
            cms: vectorcraft_color::cms::active(),
            image_cms: images::image_profiles(doc),
            body: String::new(),
            warnings: vec![],
            state: None,
            gs: Some(Xy::OPAQUE),
            block_start: 0,
            block_end: usize::MAX,
            clip: None,
            nest: 0,
            knocks_out: false,
            pattern_depth: 0,
            depth: 0,
            named: None,
            ids: HashSet::new(),
            next: HashMap::new(),
            brushes: None,
            brush_marks: brush_marks::BrushMarks::default(),
            marked_symbol_room: brush_marks::MAX_MARKED_SYMBOL_OBJECTS,
            symbol_nodes: 0,
            symbols_live: true,
            symbol_doc: doc,
            live: doc,
            typed_symbols: doc.symbols.iter().any(|s| holds_text(&s.art)),
            inline_symbols: HashMap::new(),
            resource_symbols: None,
            in_symbol: false,
            instance_space: to_art,
            symbol_defs: vec![],
            defined_symbols: HashSet::new(),
            typed_definitions: 0,
            defining_symbols: vec![],
            pattern_symbols: HashMap::new(),
            patterned_symbols: HashMap::new(),
            symbol_omissions: HashMap::new(),
            unshown: HashMap::new(),
            wrote_pattern: false,
            pattern_written: HashSet::new(),
            wrote_fixed: false,
            fixed_symbols: HashSet::new(),
            symbol_grids: HashMap::new(),
            inner_scale: 1.0,
            symbol_scales: HashMap::new(),
            root_entries: None,
            instance_entries: None,
            styled: HashMap::new(),
            symbol_styled: BTreeMap::new(),
            unbaked_type: BTreeMap::new(),
            shaped_symbols: ShapedSymbols::default(),
            expanded_type: HashMap::new(),
            unbaked_symbols: HashMap::new(),
            definition_type: HashSet::new(),
            symbol_type: HashMap::new(),
            uncopied_type: HashSet::new(),
            scratch: None,
            live_symbols: None,
            over_budget_baked_symbols: HashSet::new(),
            pattern_styled: BTreeMap::new(),
            warped_patterns: HashSet::new(),
            distorted_tiles: HashSet::new(),
            warped_art: styles::WarpedArt::default(),
            distorted_art: styles::WarpedArt::default(),
            applied_groups: HashSet::new(),
            defined_groups: HashSet::new(),
            styles: styles::Styles::new(doc),
            in_look: false,
            styled_around: 0,
            effect_pixels: false,
            look_pixels_left: effect_looks::MAX_LOOK_PIXELS,
            unwritten_pixels_left: effect_looks::MAX_LOOK_PIXELS,
            effect_stage: None,
            drawn: 0,
            wrap_moved: false,
            brush_set: brushes::Brushes::default(),
            meshes_live: true,
            flat_gradients: false,
            wrote_gradient_art: false,
            gradient_symbols: HashSet::new(),
            wrote_freeform: false,
            freeform_symbols: HashSet::new(),
            freeform_patches: gradient_art::max_freeform_patches(),
            piece_stops: gradient_art::MAX_FILE_STOPS,
            gradients_flat: 0,
            gradients_limited: 0,
            own_meshes: HashMap::new(),
            mesh_order: vec![],
            mesh_link_bytes: 0,
            mesh_link_spare: 0,
            own_names: HashMap::new(),
            name_order: vec![],
            stand_ins: copies::StandIns::default(),
            copied_art: HashMap::new(),
            copied_brushes: HashMap::new(),
            deform: false,
            checks_left: crate::import::ENVELOPE_CHECKS,
            page_comparisons: 0,
            compared_pages: None,
            mask_pages: HashMap::new(),
            mask_comparisons_left: crate::import::MAX_PAGE_COMPARISONS,
            warped_type: None,
            stroke_bound_pairs: crate::import::MAX_FILE_LOOK_PAIRS,
            effect_work: crate::import::save_work(),
            work_refunds: crate::import::save_work(),
            outlines_fit: HashMap::new(),
            outline_work_left: styles::OutlineWork::FILE,
            art_left: (crate::import::MAX_BRUSHED_TYPE, crate::import::MAX_BRUSHED_ART),
            flow_left: crate::import::MAX_FLOWED_TEXT,
            dash_checks_left: crate::import::MAX_DASH_CHECKS,
            dash_compares_left: 2 * crate::import::MAX_DASH_CHECKS,
            copies_left: crate::import::CopyChecks::ALL,
            copy_draws: crate::import::CopyChecks::ALL.plus(crate::import::CopyChecks::ALL).plus(crate::import::CopyChecks::ALL),
            objects: 0,
            painted: 0,
            undistorted: 0,
            undistorted_groups: false,
            copied: 0,
            copied_anchors: 0,
            definition_copied_anchors: 0,
            refused_anchors: 0,
            refused_texts: 0,
            made_anchors: 0,
            symbol_boxes: None,
            max_copied_anchors: copies::copied_anchor_limit(),
            copied_names: 0,
            max_copied_names: copies::copied_name_limit(),
            instances: HashSet::new(),
            short_symbols: HashMap::new(),
            short_patterns: HashMap::new(),
            left_out: 0,
            left_out_anchors: 0,
            replaced: 0,
            missing_anchors: 0,
            depth_refusals: 0,
            image_effects: ImageEffects::All,
            images_crowded: ImagesCrowded::default(),
            image_effects_written: false,
            image_shapes_written: false,
            image_shapes: ImageRoom::default(),
            definition_image_shapes: ImageRoom::default(),
            mask_taken_out: MaskRoom::default(),
            image_effects_short: 0,
            definition_image_effects_short: 0,
            image_effects_crowded: 0,
            definition_image_effects_crowded: 0,
            shaped_effects_written: 0,
            definition_shaped_effects_written: 0,
            objects_left_out: 0,
            image_bytes_left_out: 0,
            effects_left_out: 0,
            definition_effects_left_out: 0,
            image_left_out: false,
            shortfalls: 0,
            limits_told: 0,
            symbols_left_out: 0,
            definition_objects: 0,
            definition_links: 0,
            definition_compared: crate::import::BrushWork::default(),
            definition_checks: 0,
            drawn_warps: 0,
            definition_drawn_warps: 0,
            definition_undistorted: 0,
            definition_dash_checks: 0,
            definition_copies: crate::import::CopyChecks::default(),
            definition_symbol_nodes: 0,
            definition_freeform_patches: 0,
            definition_piece_stops: 0,
            definition_mesh_link_bytes: 0,
            definition_mesh_link_spare: 0,
            tile_work: TileWork::default(),
            definition_tile_work: 0,
            max_objects: crate::import::MAX_EDITING_OBJECTS,
            read_samples: images::SampleCache::default(),
            last_colorized: None,
            whole_images: HashMap::new(),
            placed_images: HashMap::new(),
            shown: vec![],
            windowed: None,
            in_graph: false,
            instance_nest: None,
            series_tag: None,
            graph_tags: vec![],
            designs: crate::ai_graph::Designs::new(doc),
            design_definitions: BTreeMap::new(),
            designs_live: true,
            symbols_ahead: true,
            symbol_ahead: false,
            canvas_scale: 1.0,
            full_size: HashMap::new(),
            full_size_drawn: 0,
            full_size_symbols: HashSet::new(),
            file_blends: blends::FileBlends::default(),
            blend_budget: crate::import::BLEND_BUDGET,
            typed_blends: (0, 0),
            planned_blends: HashMap::new(),
            key_blend_lost: false,
            has_text_wrap: None,
            threaded_frames: None,
            blend_role: None,
            lent_bound: None,
            unbaked_blends: HashSet::new(),
            unbaked_on_path: HashSet::new(),
            on_path: on_path::OnPath::default(),
            expanded: HashSet::new(),
        }
    }

    /// Was area type with wrap shapes written as type, and art left out at the object limit
    /// ([`Self::take_objects`])? The reader may then wrap that type by fewer objects than it had. The
    /// objects type wraps around are the document's own ([`texts::wraps_held`]), which the limit on the
    /// anchors of copies never leaves out.
    pub(super) fn wrapped_type_cut(&self) -> bool {
        self.wrapped_typed && self.left_out_objects() > 0
    }

    /// Was a graph's design defined, or a symbol before the art of the graph it is in, and art left out at the
    /// object limit ([`Self::take_objects`])? Without those definitions there may be room for that art.
    pub(super) fn designs_cut_art(&self) -> bool {
        (self.symbol_ahead || !self.design_definitions.is_empty()) && self.left_out_objects() > 0
    }

    /// Whether `count` more objects stay within [`Self::max_objects`]. It counts nothing
    /// ([`Self::take_objects`]).
    fn has_room(&self, count: usize) -> bool {
        self.objects.saturating_add(count) <= self.max_objects
    }

    /// Was art left out at the object limit so far ([`Self::take_objects`])?
    pub(super) fn art_left_out(&self) -> bool {
        self.left_out > 0
    }

    /// Whether `count` more objects may be written: the objects written so far, counted as the
    /// reader counts them ([`object_count`]; a copy of a gradient mesh counts as its patches), stay
    /// within [`Self::max_objects`]. Past it the art is left out, with a warning, and all `count`
    /// objects count as missing.
    fn take_objects(&mut self, count: usize) -> bool {
        if !self.has_room(count) {
            self.warn(OBJECT_LIMIT);
            self.left_out += 1;
            self.objects_left_out = self.objects_left_out.saturating_add(count);
            return false;
        }
        self.objects += count;
        self.painted += count;
        true
    }

    /// Group `n` of drawn art with its own fills and strokes as art among its members
    /// ([`vectorcraft_effects::evaluate_container`]), as baking makes them for the document's own
    /// groups: a step of a blend can have such paint when no key does. `None` for other objects and
    /// art, and, with a warning, when the group and that paint do not fit within the object limit:
    /// the group is then written without it. The objects count when they are written
    /// ([`Self::take_objects`]).
    #[inline(never)]
    fn drawn_group(&mut self, n: &Node) -> Option<Box<Node>> {
        if self.drawn == 0 || !vectorcraft_effects::has_plain_group_paint(n) || !self.has_room(1) {
            return None;
        }
        let paint = own_paint_objects(self.doc, n);
        if !self.has_room(paint.saturating_add(1)) {
            self.leave_out(false);
            return None;
        }
        vectorcraft_effects::evaluate_container(Some(self.doc), n).map(Box::new)
    }

    /// Start a group with `op` (`u`, or `q` for a clipping group), counted as one object
    /// ([`Self::take_objects`]). False, writing nothing, when there is no room for it.
    fn open_group(&mut self, op: &str) -> bool {
        if !self.take_objects(1) {
            return false;
        }
        self.painted -= 1;
        self.line(op);
        true
    }

    /// Whether `n`, an instance of `symbol` placed by `xf`, is written as a live instance
    /// ([`Self::live_instance`]). The instance is one object, without the art of its definition,
    /// and room for it is kept before the definition is written. Not in the art of an overprinting
    /// brush stroke ([`Self::expands_marked_symbols`]).
    fn live_instance_in_room(&mut self, n: &Node, symbol: &str, xf: Affine) -> bool {
        if self.expands_marked_symbols() || !self.take_objects(1) {
            return false;
        }
        if self.live_instance(n, symbol, xf) {
            return true;
        }
        self.objects -= 1;
        self.painted -= 1;
        false
    }

    /// What has been charged so far, for [`Self::keep_since`] and [`Self::give_back`].
    fn charges(&self) -> Charges {
        Charges {
            objects: self.objects,
            symbol_nodes: self.symbol_nodes,
            kept_objects: self.definition_objects,
            kept_symbol_nodes: self.definition_symbol_nodes,
            tile_work: self.tile_work.left(),
            kept_tile_work: self.definition_tile_work,
            copied_anchors: self.copied_anchors,
            kept_copied_anchors: self.definition_copied_anchors,
            left_out: self.left_out,
            on_path_cut: self.on_path.cut,
            replaced: self.replaced,
            left_out_anchors: self.left_out_anchors,
            missing_anchors: self.missing_anchors,
            depth_refusals: self.depth_refusals,
            symbols_left_out: self.symbols_left_out,
            links: self.styles.links_written,
            kept_links: self.definition_links,
            styled: self.styles.used(),
            compared: self.brush_set.compared(),
            kept_compared: self.definition_compared,
            checks_left: self.checks_left,
            kept_checks: self.definition_checks,
            page_comparisons: self.page_comparisons,
            mask_comparisons_left: self.mask_comparisons_left,
            drawn_warps: self.drawn_warps,
            kept_drawn_warps: self.definition_drawn_warps,
            image_shapes: self.image_shapes,
            kept_image_shapes: self.definition_image_shapes,
            objects_left_out: self.objects_left_out,
            image_bytes_left_out: self.image_bytes_left_out,
            image_effects_short: self.image_effects_short,
            kept_image_effects_short: self.definition_image_effects_short,
            image_effects_crowded: self.image_effects_crowded,
            kept_image_effects_crowded: self.definition_image_effects_crowded,
            shaped_effects_written: self.shaped_effects_written,
            kept_shaped_effects_written: self.definition_shaped_effects_written,
            effects_left_out: self.effects_left_out,
            kept_effects_left_out: self.definition_effects_left_out,
            painted: self.painted,
            undistorted: self.undistorted,
            kept_undistorted: self.definition_undistorted,
            dash_checks_left: self.dash_checks_left,
            kept_dash_checks: self.definition_dash_checks,
            freeform_patches: self.freeform_patches,
            kept_freeform_patches: self.definition_freeform_patches,
            piece_stops: self.piece_stops,
            kept_piece_stops: self.definition_piece_stops,
            meshes: self.mesh_order.len(),
            names: self.name_order.len(),
            named: self.named.as_ref().map_or(0, Vec::len),
            mesh_link_bytes: self.mesh_link_bytes,
            kept_mesh_link_bytes: self.definition_mesh_link_bytes,
            mesh_link_spare: self.mesh_link_spare,
            copies_left: self.copies_left,
            kept_copies: self.definition_copies,
        }
    }

    /// The images that may keep their effects when the data is written again, fewer than now
    /// ([`Self::image_effects`]): Transforms and Warps are given up before the shadows, glows, feathers
    /// and blurs of images without them. Where they were given up only for such an effect of another
    /// image, they are kept instead. `None` when no image was written with effects.
    fn fewer_image_effects(&self) -> Option<ImageEffects> {
        if matches!(self.image_effects, ImageEffects::RasterTried(_)) {
            return Some(ImageEffects::AllAgain);
        }
        if self.image_shapes_written {
            return Some(ImageEffects::Raster);
        }
        self.image_effects_written.then_some(ImageEffects::None)
    }

    /// [`Self::fewer_image_effects`] when data that holds images with effects twice or more left an
    /// image out for the limit on image data, or went past it with the first copies of other images:
    /// without those effects the limit may have room for every image.
    pub(super) fn image_effects_cut(&self) -> Option<ImageEffects> {
        self.fewer_image_effects().filter(|_| self.image_left_out || self.payload_bytes > images::max_image_data())
    }

    /// [`Self::fewer_image_effects`] when data that holds images with effects, which take two more
    /// objects each, left art out for the object limit with nothing else written in its place
    /// ([`Self::replaced`]): there is room for more of it without those effects. Art left out for the
    /// anchors of copies alone ([`Self::missing_anchors`]) doesn't count.
    pub(super) fn image_effects_crowd(&self) -> Option<ImageEffects> {
        let left_out = self.left_out.saturating_sub(self.replaced) > self.missing_anchors;
        self.fewer_image_effects().filter(|_| left_out)
    }

    /// The images that may keep their effects when the data, whose layers and definitions are all
    /// written, is written again for the shadows, glows, feathers and blurs of an image: without the
    /// Transforms and Warps that left no room for them ([`Self::image_effects_short`],
    /// [`Self::image_effects_crowded`]), unless an image with Transforms or a Warp has such effects too,
    /// which it would lose; then with them again, where no fewer objects are left without their effects.
    pub(super) fn image_effects_tried(&self) -> Option<ImageEffects> {
        let short = self.image_shapes_written && self.image_effects_short + self.image_effects_crowded > 0 && self.shaped_effects_written == 0;
        match self.image_effects {
            ImageEffects::All => short.then_some(ImageEffects::RasterTried(self.effects_left_out)),
            ImageEffects::RasterTried(before) => (self.effects_left_out >= before).then_some(ImageEffects::AllAgain),
            _ => None,
        }
    }

    /// Count an image written without its effects that has room for them without
    /// [`Self::image_shapes`], for the limit on image data or, when it lacked no `data`, for the object
    /// limit.
    fn count_short(&mut self, data: bool) {
        if data {
            self.image_effects_short += 1;
        } else {
            self.image_effects_crowded += 1;
        }
    }

    /// Whether `more` would fit if shaped images in the written art and in `mask_shapes` took only
    /// the room of their drawn looks. Returns `false` without such images.
    fn room_without_shapes(&self, more: ImageRoom, mask_shapes: ImageRoom) -> bool {
        let shapes = self.image_shapes.plus(mask_shapes);
        let needed = ImageRoom { objects: self.objects, bytes: self.payload_bytes }.plus(more).less(shapes);
        shapes != ImageRoom::default() && needed.objects <= self.max_objects && needed.bytes <= images::max_image_data()
    }

    /// The room that art still missing since `c` needs: the objects it asks for and its image data.
    fn missing_since(&self, c: Charges) -> ImageRoom {
        let objects = self.objects_left_out.saturating_sub(c.objects_left_out);
        ImageRoom { objects, bytes: self.image_bytes_left_out - c.image_bytes_left_out }
    }

    /// Discard the image window and count its bytes and clipping objects as missing.
    /// [`Self::write_whole`] counts the image object and the additional bytes the whole copy needs.
    fn discard_image_window(&mut self, c: Charges, lines: &str) {
        let before = ImageRoom { objects: self.objects, bytes: self.payload_bytes };
        self.give_back(c, lines);
        let after = ImageRoom { objects: self.objects, bytes: self.payload_bytes };
        let returned = before.less(after);
        self.image_bytes_left_out = self.image_bytes_left_out.saturating_add(returned.bytes);
        self.objects_left_out = self.objects_left_out.saturating_add(returned.objects.saturating_sub(1));
    }

    /// [`Self::image_effects_crowd`] for the definitions, once all of them are written: whether a
    /// symbol, pattern or brush is missing from its panel for the object limit. Art that uses it is
    /// written another way, but nothing stands in the panel for it.
    pub(super) fn image_effects_crowd_panels(&self) -> Option<ImageEffects> {
        let symbols = self.short_symbols.iter().any(|(name, short)| short.lacked_objects() && !self.defined_symbols.contains(name));
        let patterns = self.short_patterns.iter().any(|(name, short)| short.lacked_objects() && self.patterns.written_name(name).is_none());
        self.fewer_image_effects().filter(|_| symbols || patterns || self.brush_set.lacked_objects)
    }

    /// Whether art was left out for a limit ([`Self::left_out`]) since `c`.
    fn left_out_since(&self, c: Charges) -> bool {
        self.left_out != c.left_out
    }

    /// The same for art that nothing else is written in place of ([`Self::replaced`]).
    fn art_left_out_since(&self, c: Charges) -> bool {
        self.left_out - c.left_out != self.replaced - c.replaced
    }

    /// A definition that started at `c` is written: what was charged since stays charged when the
    /// art that first used it is given back ([`Self::give_back`]).
    fn keep_since(&mut self, c: Charges) {
        self.definition_objects = c.kept_objects + (self.objects - c.objects);
        self.definition_symbol_nodes = c.kept_symbol_nodes + (self.symbol_nodes - c.symbol_nodes);
        self.definition_tile_work = c.kept_tile_work + (c.tile_work - self.tile_work.left());
        self.definition_copied_anchors = c.kept_copied_anchors + (self.copied_anchors - c.copied_anchors);
        self.definition_links = c.kept_links + (self.styles.links_written - c.links);
        self.styles.keep_uses(c.styled);
        self.definition_compared = c.kept_compared.plus(self.brush_set.compared().less(c.compared));
        self.definition_checks = c.kept_checks + (c.checks_left - self.checks_left);
        self.definition_drawn_warps = c.kept_drawn_warps + (self.drawn_warps - c.drawn_warps);
        self.definition_image_shapes = c.kept_image_shapes.plus(self.image_shapes.less(c.image_shapes));
        self.definition_image_effects_short = c.kept_image_effects_short + (self.image_effects_short - c.image_effects_short);
        self.definition_image_effects_crowded = c.kept_image_effects_crowded + (self.image_effects_crowded - c.image_effects_crowded);
        self.definition_shaped_effects_written = c.kept_shaped_effects_written + (self.shaped_effects_written - c.shaped_effects_written);
        self.definition_effects_left_out = c.kept_effects_left_out + (self.effects_left_out - c.effects_left_out);
        self.definition_undistorted = c.kept_undistorted + (self.undistorted - c.undistorted);
        self.definition_dash_checks = c.kept_dash_checks + (c.dash_checks_left - self.dash_checks_left);
        self.definition_freeform_patches = c.kept_freeform_patches + (c.freeform_patches - self.freeform_patches);
        self.definition_piece_stops = c.kept_piece_stops + (c.piece_stops - self.piece_stops);
        self.definition_mesh_link_bytes = c.kept_mesh_link_bytes + (self.mesh_link_bytes - c.mesh_link_bytes);
        self.definition_mesh_link_spare = self.definition_mesh_link_spare.max(self.mesh_link_spare);
        self.definition_copies = c.kept_copies.plus(c.copies_left.less(self.copies_left));
        self.painted = c.painted;
        self.mesh_order.truncate(c.meshes);
        self.name_order.truncate(c.names);
    }

    /// No definition written since `c` is used: nothing charged for one ([`Self::keep_since`]) stays
    /// charged when the art since `c` is given back ([`Self::give_back`]).
    fn forget_definitions(&mut self, c: &Charges) {
        self.definition_objects = c.kept_objects;
        self.definition_symbol_nodes = c.kept_symbol_nodes;
        self.definition_tile_work = c.kept_tile_work;
        self.definition_copied_anchors = c.kept_copied_anchors;
        self.definition_links = c.kept_links;
        self.styles.forget_uses(c.styled);
        self.definition_compared = c.kept_compared;
        self.definition_checks = c.kept_checks;
        self.definition_dash_checks = c.kept_dash_checks;
        self.definition_drawn_warps = c.kept_drawn_warps;
        self.definition_image_shapes = c.kept_image_shapes;
        self.definition_image_effects_short = c.kept_image_effects_short;
        self.definition_image_effects_crowded = c.kept_image_effects_crowded;
        self.definition_shaped_effects_written = c.kept_shaped_effects_written;
        self.definition_effects_left_out = c.kept_effects_left_out;
        self.definition_undistorted = c.kept_undistorted;
        self.definition_freeform_patches = c.kept_freeform_patches;
        self.definition_piece_stops = c.kept_piece_stops;
        self.definition_copies = c.kept_copies;
    }

    /// Art written since `c` as `lines` is not used: the objects, symbol art, pattern tiles and anchors
    /// of copies charged since, the mesh patches and piece stops its gradients used, the bytes of swatch
    /// names of its gradient meshes ([`Self::mesh_link_bytes`]), the objects counted as
    /// written with a style, what the reader spends on brushed paths ([`Self::compare_back`]), its checks ([`Self::checks_left`], [`Self::copies_left`],
    /// [`Self::dash_checks_left`]) and its comparisons with pages ([`Self::page_comparisons`],
    /// [`Self::mask_comparisons_left`]), the room
    /// taken by images with Transforms or a Warp ([`Self::image_shapes`]), the images
    /// they left no room for their effects ([`Self::image_effects_short`],
    /// [`Self::image_effects_crowded`]), the shaped images with effects
    /// ([`Self::shaped_effects_written`]), the objects written without their effects
    /// ([`Self::effects_left_out`]) and the document's own meshes ([`Self::own_meshes`]) are given back,
    /// except those of the definitions written since. The spare for mesh swatch names
    /// ([`Self::mesh_link_spare`]) returns to the larger of the spare at `c` and the spare reserved by
    /// definitions. The images `lines` marks are emptied (the others keep their indices) and no longer count in [`Self::payload_bytes`]. An image whose
    /// whole copies are all among them is no longer written whole ([`Self::whole_images`]), nor one
    /// whose previews are as a placed file ([`Self::placed_images`]). The warnings of
    /// [`Self::note_undistorted`] and
    /// [`Self::check_left`] go when no Repeater or image they are about is left.
    fn give_back(&mut self, c: Charges, lines: &str) {
        self.objects = c.objects + (self.definition_objects - c.kept_objects);
        self.symbol_nodes = c.symbol_nodes + (self.definition_symbol_nodes - c.kept_symbol_nodes);
        self.tile_work.give_back(c.tile_work - (self.definition_tile_work - c.kept_tile_work));
        self.copied_anchors = c.copied_anchors + (self.definition_copied_anchors - c.kept_copied_anchors);
        self.styles.links_written = c.links + (self.definition_links - c.kept_links);
        self.styles.take_back_uses(c.styled);
        self.compare_back(c);
        self.checks_left = c.checks_left - (self.definition_checks - c.kept_checks);
        (self.page_comparisons, self.mask_comparisons_left) = (c.page_comparisons, c.mask_comparisons_left);
        self.drawn_warps = c.drawn_warps + (self.definition_drawn_warps - c.kept_drawn_warps);
        self.image_shapes = c.image_shapes.plus(self.definition_image_shapes.less(c.kept_image_shapes));
        if self.drawn_warps == 0 {
            self.warnings.retain(|w| w != styles::WARPED_IMAGES);
        }
        self.undistorted = c.undistorted + (self.definition_undistorted - c.kept_undistorted);
        self.dash_checks_left = c.dash_checks_left - (self.definition_dash_checks - c.kept_dash_checks);
        self.freeform_patches = c.freeform_patches - (self.definition_freeform_patches - c.kept_freeform_patches);
        self.piece_stops = c.piece_stops - (self.definition_piece_stops - c.kept_piece_stops);
        self.mesh_link_bytes = c.mesh_link_bytes + (self.definition_mesh_link_bytes - c.kept_mesh_link_bytes);
        self.mesh_link_spare = c.mesh_link_spare.max(self.definition_mesh_link_spare);
        self.image_effects_short = c.image_effects_short + (self.definition_image_effects_short - c.kept_image_effects_short);
        self.image_effects_crowded = c.image_effects_crowded + (self.definition_image_effects_crowded - c.kept_image_effects_crowded);
        self.shaped_effects_written = c.shaped_effects_written + (self.definition_shaped_effects_written - c.kept_shaped_effects_written);
        self.effects_left_out = c.effects_left_out + (self.definition_effects_left_out - c.kept_effects_left_out);
        self.copies_left = c.copies_left.less(self.definition_copies.less(c.kept_copies));
        self.painted = c.painted;
        for (id, place) in self.mesh_order.drain(c.meshes.min(self.mesh_order.len())..) {
            if let Some(left) = self.own_meshes.get_mut(&id).and_then(|l| l.get_mut(place)) {
                *left += 1;
            }
        }
        self.names_back(c.names);
        if let Some(named) = &mut self.named {
            named.truncate(c.named);
        }
        if self.undistorted == 0 {
            self.warnings.retain(|w| w != vectorcraft_effects::REPEATER_UNDISTORTED);
        }
        let mut emptied = HashSet::new();
        for index in lines.split(PAYLOAD).skip(1).step_by(2) {
            let Ok(i) = index.parse::<usize>() else { continue };
            let size = self.payloads.size(i);
            if self.payloads.empty(i) {
                self.payload_bytes -= size;
                emptied.insert(i);
            }
        }
        if !emptied.is_empty() {
            self.whole_images.retain(|_, whole| whole.keeps_a_copy(&emptied));
            self.placed_images.retain(|_, (_, copies)| {
                copies.retain(|i| !emptied.contains(i));
                !copies.is_empty()
            });
        }
    }

    /// Whether the art of a symbol, `art`, may be written: the objects of the symbol art written
    /// so far stay within [`vectorcraft_doc::MAX_SYMBOL_NODES`], as in the PDF part (instances of
    /// symbols that hold instances multiply). Past it the art is left out, with a warning. With
    /// `masks`, for art that [`Self::node_on_canvas`] looks through with its opacity masks, their
    /// objects count too.
    fn take_symbol(&mut self, art: &Node, masks: bool) -> bool {
        let objects = if masks { art.count_with_masks() } else { art.count() };
        let total = self.symbol_nodes.saturating_add(objects as u64);
        if total > vectorcraft_doc::MAX_SYMBOL_NODES {
            self.symbols_left_out += 1;
            self.warn(SYMBOL_LIMIT);
            return false;
        }
        self.symbol_nodes = total;
        true
    }

    /// Whether the document has an object with this `id`, also one in a live object that is written
    /// as its art ([`Self::expanded`]).
    fn in_document(&self, id: NodeId) -> bool {
        self.expanded.contains(&id) || self.doc.node(id).is_some()
    }

    pub(super) fn warn(&mut self, w: &str) {
        if !self.warnings.iter().any(|x| x == w) {
            self.warnings.push(w.to_string());
        }
    }

    #[cfg(test)]
    pub(super) fn outline_comparison_budget(&mut self) -> (&mut usize, &mut usize) {
        (&mut self.outline_work_left.lines, &mut self.outline_work_left.pairs)
    }

    /// Give back what the reader spends on the brushed paths checked since `c`, except those of the
    /// definitions written since.
    fn compare_back(&mut self, c: Charges) {
        self.brush_set.compare_back(c.compared.plus(self.definition_compared.less(c.kept_compared)));
    }

    /// Take back the warnings after the first `before`, whose art is written again another way. Those
    /// of [`Self::check_left`] and [`Self::note_undistorted`] stay while an image or a Repeater they
    /// are about does, as one in a definition written since.
    fn warnings_back(&mut self, before: usize) {
        self.warnings.truncate(before);
        if self.drawn_warps > 0 {
            self.warn(styles::WARPED_IMAGES);
        }
        if self.undistorted > 0 {
            self.warn(vectorcraft_effects::REPEATER_UNDISTORTED);
        }
    }

    /// Report a Repeater written without its distortion when some of its copies were written, after
    /// the first `painted` objects ([`Self::painted`]): past the object limit none of them are, or
    /// only the groups they are in. [`Self::give_back`] takes the report back together with the
    /// copies.
    fn note_undistorted(&mut self, painted: usize) {
        if self.painted > painted {
            self.undistorted += 1;
            self.warn(vectorcraft_effects::REPEATER_UNDISTORTED);
        }
    }

    /// [`Self::note_undistorted`] for `n` when it is the group of a Repeater's copies in art that
    /// holds them in groups ([`Self::undistorted_groups`]).
    fn note_undistorted_group(&mut self, n: &Node, painted: usize) {
        if self.undistorted_groups && vectorcraft_effects::is_undistorted_group(n) {
            self.note_undistorted(painted);
        }
    }

    fn line(&mut self, s: &str) {
        self.body.push_str(s);
        self.body.push('\n');
    }

    /// The `0 Ae` line before a blend's parts, which an older version's data doesn't have.
    fn blend_state(&mut self) {
        if self.version.number().is_none() {
            self.line("0 Ae");
        }
    }

    // ---------- layers and objects ----------

    /// A top-level layer. A layer that baking its effects made a group of the layer and the art an
    /// effect adds (Crop Marks) is written as that layer holding the added art too, with the group's
    /// transparency and opacity mask, and any other object at the top level in a layer of its own. The
    /// layer written has the variables that `n`, which has the document layer's id, is bound to.
    pub(super) fn layer(&mut self, n: &Node) {
        if n.is_layer() {
            return self.write_layer(n, n, &[], false);
        }
        let members = n.children().map(Vec::as_slice).unwrap_or_default();
        self.effects(n);
        if let [l, added @ ..] = members
            && takes_group_look(n, l, added)
        {
            // The group took the layer's name, hidden state, transparency and opacity mask, and left it
            // its knockout settings. The added art is outside the layer's clipping.
            let layer = Node {
                name: l.name.clone().or_else(|| n.name.clone()),
                visible: n.visible,
                opacity: n.opacity,
                blend: n.blend,
                isolate: n.isolate,
                ..(**l).clone()
            };
            return self.write_layer(&layer.with_mask(n.extras().mask.clone()), n, added, false);
        }
        let mut layer = Node::layer(n.id, n.name.as_deref().unwrap_or("Layer"), LayerColor::Preset(0));
        (layer.visible, layer.locked) = (n.visible, n.locked);
        // The layer hides and locks the object, so showing or unlocking the layer again is
        // enough, also when the object is written with an art style.
        let object = Node { visible: true, locked: false, ..n.clone() };
        if let Some(orig) = self.styled.get_mut(&n.id) {
            let orig = Arc::make_mut(orig);
            (orig.visible, orig.locked) = (true, false);
        }
        self.layered = Some(n.id);
        self.write_layer(&layer, n, &[Arc::new(object)], true);
        self.layered = None;
    }

    /// A layer or sublayer: `%AI5_BeginLayer`, its options `Lb`, its name `Ln` and as an XML id, its art (its
    /// clipping path last, with `W`, when it clips), `after` (outside the clipping path), its transparency
    /// (`Xy`, `0 0 Xd`, `7 () XW`) when it has any, `LB`, `%AI5_EndLayer--`. `whole` is the
    /// document's object that `n` is written for: its variables are bound to the layer. A synthetic
    /// layer uses the object's name without charging it to the name budget.
    fn write_layer(&mut self, n: &Node, whole: &Node, after: &[Arc<Node>], synthetic: bool) {
        let NodeKind::Layer { color, template, printable, children, clip, preview, dim_images, dim_all_art } = &n.kind else { return };
        self.depth += 1;
        let (index, [r, g, b]) = ai_ops::layer_color(*color);
        self.effects(n);
        let flag = |b: bool| u8::from(b);
        let dim = dim_images.unwrap_or(50);
        let name = n.name.as_deref().and_then(|s| self.name_in_room(s, synthetic));
        let name = name.as_deref().unwrap_or("Layer");
        // Ruler guides are kept in the document's native copy only.
        let children: Vec<Arc<Node>> = children.iter().filter(|c| !c.is_ruler_guide()).cloned().collect();
        let children = &children;
        // The last flag makes the layer a clipping layer: its top object clips the rest. Only a
        // clipping path or compound path, outside any art cut to a clipping object, is written as
        // one ([`Self::clip_group`] writes the others). The art of a layer with an opacity mask is
        // clipped in its group ([`Self::masked_layer_art`]). A mask nested too deep is left out
        // ([`Self::dictionary`]), and the layer is written as one without a mask.
        let mut mask = n.extras().mask.clone();
        if mask.is_some() && self.nest >= MAX_NEST {
            self.warn(DEEP_MASKS);
            mask = None;
        }
        let own_path = || clipping_object(children).is_some_and(|c| clip_path(c).is_some());
        let clips = *clip && mask.is_none() && after.is_empty() && self.clip.is_none() && own_path();
        // A template layer doesn't print and shows dimmed, and has a flag of its own. An EPS's data
        // has the layer's own Print and Dim Images settings beside the flag.
        let dimmed_template = *template && !self.template_settings;
        let _ = writeln!(
            self.body,
            "%AI5_BeginLayer\n{} {} {} {} {} 0 1 {index} {r} {g} {b} {} {dim} {} Lb\n{} Ln",
            flag(n.visible),
            flag(*preview),
            flag(!n.locked),
            flag(*printable && !dimmed_template),
            flag(dim_images.is_some() || dimmed_template),
            flag(*template),
            flag(clips),
            ps::bytes(name.as_bytes()),
        );
        let id = self.layer_dict(if name.is_empty() { "Layer" } else { name }, *dim_all_art);
        let bound = self.bound_variables(whole, false, false, false);
        if !bound.is_empty() {
            self.bound.push((whole.id, id, bound));
        }
        self.state = None;
        let around = self.knocks_out;
        self.knocks_out = n.knockout.resolve(around);
        // A layer's opacity mask covers the added art too.
        let beside: &[Arc<Node>] = if mask.is_some() { &[] } else { after };
        if mask.is_some() {
            self.masked_layer_art(mask, children, *clip, after);
        } else if clips {
            self.clipped(children);
        } else if *clip && !children.is_empty() {
            // The added art lies outside the clipping path, or the clipping object isn't a path:
            // the clipped art is a clipping group, or a group of the art cut to the object.
            self.depth += 1;
            self.clip_group(children, Xy::PLAIN);
            self.depth -= 1;
        } else {
            for c in children {
                self.node(c);
            }
        }
        for c in beside {
            self.node(c);
        }
        self.knocks_out = around;
        self.depth -= 1;
        let xy = Xy::of(n);
        if xy != Xy::PLAIN {
            // Always written: the layer takes the `Xy` its own state block has.
            self.write_xy(xy);
            self.line("0 0 Xd\n7 () XW");
        }
        self.line("LB\n%AI5_EndLayer--");
        // The reader's state carries over into the art that follows.
        self.state = None;
    }

    /// The art `children` of a layer with opacity mask `mask`, as one group that has the mask, clipped
    /// by its first object when the layer clips (`clip`). With art `after` it, which lies outside the
    /// clipping, the clipped art is a clipping group in that group. The group's dictionary has
    /// [`super::LAYER_MASK_KEY`]: the reader gives the layer the mask and the art back.
    fn masked_layer_art(&mut self, mask: Option<Box<OpacityMask>>, children: &[Arc<Node>], clip: bool, after: &[Arc<Node>]) {
        let held = Node::group(NodeId(0), vec![]).with_mask(mask);
        let entry = format!("%_1 /Bool ({}) ,\n", super::LAYER_MASK_KEY);
        let grouped = self.sublayers_grouped.replace(self.nest);
        if after.is_empty() {
            self.layer_group(&held, children, clip, entry, vec![]);
        } else {
            let mut art = children.to_vec();
            if clip && !art.is_empty() {
                art = vec![Arc::new(Node::new(NodeId(0), NodeKind::Group { children: art, clip: true }))];
            }
            art.extend_from_slice(after);
            self.layer_group(&held, &art, false, entry, vec![]);
        }
        self.sublayers_grouped = grouped;
    }

    /// Sublayer `n` in the group of a masked layer's art ([`Self::masked_layer_art`]), where the
    /// format has no layers: a group with its name, lock, visibility, transparency, opacity mask and
    /// variables. Its other settings are in [`super::SUBLAYER_KEY`], by which the reader makes it a
    /// sublayer again.
    #[inline(never)]
    fn sublayer_group(&mut self, n: &Node) {
        let NodeKind::Layer { color, template, printable, children, clip, preview, dim_images, dim_all_art } = &n.kind else { return };
        self.effects(n);
        self.warn(MASKED_SUBLAYERS);
        // Ruler guides are kept in the document's native copy only.
        let children: Vec<Arc<Node>> = children.iter().filter(|c| !c.is_ruler_guide()).cloned().collect();
        let settings = serde_json::to_string(&(color, template, printable, preview, dim_images)).unwrap_or_default();
        let dim_entry = if *dim_all_art { format!("%_1 /Bool ({}) ,\n", super::LAYER_DIM_ALL_ART_KEY) } else { String::new() };
        let entry = format!("{dim_entry}%_{} /String ({}) ,\n", ps::bytes(settings.as_bytes()), super::SUBLAYER_KEY);
        let bound = self.bound_variables(n, false, false, false);
        self.depth += 1;
        self.layer_group(&copies::emptied(n), &children, *clip, entry, bound);
        self.depth -= 1;
    }

    /// `children`, a layer's or sublayer's art, as a group with the lock, visibility, transparency and
    /// dictionary of the empty group `held`: a clipping group when it clips (`clip`,
    /// [`Self::clip_group`]). Its dictionary has `entry` first and is bound to the variables `bound`.
    fn layer_group(&mut self, held: &Node, children: &[Arc<Node>], clip: bool, entry: String, bound: Vec<String>) {
        self.state(held.locked, !held.visible);
        let start = self.body.len();
        let xy = Xy::of(held);
        self.depth += 1;
        if clip && !children.is_empty() {
            self.clip_group(children, xy);
        } else if self.open_group("u") {
            for c in children {
                self.node(c);
            }
            self.end_group("U", xy);
        }
        self.depth -= 1;
        if self.body.len() == start {
            return;
        }
        // Between the group's end and its state block, as an object's own dictionary.
        let block = (self.block_end == self.body.len() && self.block_start >= start).then(|| self.body.split_off(self.block_start));
        self.block_end = usize::MAX;
        self.instance_entries = Some((held.id, entry));
        self.lent_bound = Some((held.id, bound));
        self.dictionary(held);
        if let Some(block) = block {
            self.body.push_str(&block);
        }
    }

    /// Set the lock and hidden state of the object that follows.
    fn state(&mut self, locked: bool, hidden: bool) {
        let (was_locked, was_hidden) = match self.state {
            Some((l, h)) => (Some(l), Some(h)),
            None => (None, None),
        };
        if was_locked != Some(locked) {
            self.line(if locked { "1 A" } else { "0 A" });
        }
        if was_hidden != Some(hidden) {
            self.line(if hidden { "1 Xw" } else { "0 Xw" });
        }
        self.state = Some((locked, hidden));
    }

    /// Set the transparency of the object that follows to `xy` (`Xy`, when it isn't set already).
    fn set_xy(&mut self, xy: Xy) {
        if self.gs != Some(xy) {
            self.write_xy(xy);
        }
    }

    /// [`Self::set_xy`] for an object that writes no paint before its transparency (type, an image,
    /// a guide): `XR` comes first, as in [`Self::paint_state`], because an `Xy` right after a compound
    /// path or a text object would be theirs.
    fn set_object_xy(&mut self, xy: Xy) {
        if self.gs != Some(xy) {
            self.line("0 XR");
            self.write_xy(xy);
        }
    }

    /// `mode opacity isolate knockout shape Xy`.
    fn write_xy(&mut self, xy: Xy) {
        let knockout = match xy.knockout {
            Knockout::Off => 0,
            Knockout::On => 1,
            Knockout::Neutral => 2,
        };
        let _ = write!(self.body, "{} ", blend_code(xy.blend));
        ps::push_num(&mut self.body, f64::from(xy.opacity));
        let _ = writeln!(self.body, " {} {knockout} {} Xy", u8::from(xy.isolate), u8::from(xy.shape));
        self.gs = Some(xy);
    }

    /// The end `close` (`U` or `Q`) of a group of transparency `xy`, then its state block: when it
    /// has transparency of its own, `Xy`, `0 0 Xd` and `6 () XW`; else `9 () XW`. The group's
    /// dictionary goes between the two ([`Self::node`]).
    fn end_group(&mut self, close: &str, xy: Xy) {
        self.line(close);
        self.state_block(xy);
    }

    /// The state block of the group or text object just written ([`Self::end_group`]).
    fn state_block(&mut self, xy: Xy) {
        self.block_start = self.body.len();
        if xy == Xy::PLAIN {
            self.line("9 () XW");
        } else {
            self.write_xy(xy);
            self.line("0 0 Xd\n6 () XW");
        }
        self.block_end = self.body.len();
    }

    /// Warn when a copy of symbol `name`'s art loses the Warp or another geometry effect of a path in
    /// its opacity masks ([`styles::copy_loses_warp`], [`styles::copy_loses_distort`]).
    fn warn_symbol_copy(&mut self, name: &str) {
        if styles::copy_loses_warp(self.symbol_styled.get(name)) {
            self.warn(WARPED_PATHS);
        }
        if styles::copy_loses_distort(self.symbol_styled.get(name)) {
            self.warn(DISTORTED_PATHS);
        }
    }

    /// Warn when pattern `name`, written as its tiles, loses the Warp or another geometry effect of a
    /// path in its art or in the opacity masks there.
    fn warn_tile_copy(&mut self, name: &str) {
        if self.warped_patterns.contains(name) || styles::copy_loses_warp(self.pattern_styled.get(name)) {
            self.warn(WARPED_PATHS);
        }
        if self.distorted_tiles.contains(name) || styles::copy_loses_distort(self.pattern_styled.get(name)) {
            self.warn(DISTORTED_PATHS);
        }
    }

    /// Warn when object `n` of `doc`, written as its art, has an envelope that copies art which loses
    /// the Warp or another geometry effect of a path ([`styles::WarpedArt::bent_in`]).
    fn warn_bent_copy(&mut self, doc: &Document, n: &Node) {
        if self.warped_art.bent_in(doc, n) {
            self.warn(WARPED_PATHS);
        }
        if self.distorted_art.bent_in(doc, n) {
            self.warn(DISTORTED_PATHS);
        }
    }

    /// Warn when hidden members of `n` are written without the geometry effects of its others, or
    /// left out of the definition `n` is in.
    fn hidden_effects(&mut self, n: &Node) {
        if self.hidden_moved.contains(&n.id) {
            self.warn(HIDDEN_EFFECTS);
        }
    }

    /// Warn when `n` has effects the data leaves out, also on its hidden members alone.
    fn effects(&mut self, n: &Node) {
        if self.in_look {
            return;
        }
        self.hidden_effects(n);
        let items = n.appearance.items.iter().filter(|i| i.visible()).flat_map(|i| i.effects());
        if n.appearance.effects.iter().chain(items).any(|e| e.visible) {
            self.effects_left_out += 1;
            self.warn(EFFECTS);
        }
        // Cut to a clipping object, a path or compound path has no art style to hold its geometry
        // effects or those of its fills and strokes, which baking took off `n`.
        if self.clip.is_some()
            && let Some(orig) = self.styled.get(&n.id).cloned()
        {
            self.lost_path_effects(&orig);
        }
    }

    /// The members `children` of group `n`: of an opaque mesh-warped image with its pieces joined
    /// ([`Self::warp_pieces`]), of an Objects on Path group with their part in it ([`on_path`]), or of
    /// a graph written with the records `graph`, each series' group with its tag.
    fn members(&mut self, n: &Node, children: &[Arc<Node>], graph: Option<&crate::ai_graph::Records>) {
        self.in_graph |= graph.is_some();
        // The effects written with the group take the paths written for its type.
        let _shapes = vectorcraft_effects::TypeOnOnePath::in_members_of(n);
        if opaque_warp_pieces(self.doc, n) {
            self.warp_pieces(children);
        } else if !self.on_path_members(n, children) {
            for c in children {
                self.series_tag = graph.and_then(|g| g.tags.get(&c.id).cloned());
                self.node(c);
            }
        }
        self.in_graph &= graph.is_none();
    }

    /// One object or sublayer ([`Self::object`]), a level deeper than what holds it. An object that
    /// baking made of a symbol instance is a copy of the symbol's art ([`Self::copied`]) with the
    /// instance's own name and opacity mask, which are no part of the copy. When the art is left out,
    /// they stay on an empty group, as an instance's that is written as its art do. On the layers, type
    /// in the copy keeps its art styles: the type put back there ([`expanded::type_back`]), and that
    /// which baking left as it is ([`styles::styled_copies`]).
    fn node(&mut self, n: &Node) {
        let (knocks_out, depth) = (self.knocks_out, self.depth);
        self.knocks_out = n.knockout.resolve(knocks_out);
        // A sublayer counts itself ([`Self::write_layer`], [`Self::layer_group`]).
        self.depth += usize::from(!n.is_layer());
        self.node_in(n, knocks_out);
        (self.knocks_out, self.depth) = (knocks_out, depth);
    }

    /// [`Self::node`], where `knocks_out` is whether the objects next to `n` knock each other out.
    fn node_in(&mut self, n: &Node, knocks_out: bool) {
        let baked = !matches!(n.kind, NodeKind::SymbolInstance { .. }) && self.instances.contains(&n.id);
        if baked { self.copied_node(n, knocks_out) } else { self.object(n, self.copied, knocks_out) }
    }

    /// [`Self::node_in`] for `n` that baking made of a symbol instance.
    #[inline(never)]
    fn copied_node(&mut self, n: &Node, knocks_out: bool) {
        let around = self.copied;
        self.copied += 1;
        if self.made_art_left_out(n) {
            // An art style's drawn look would be empty.
            let entry = self.styled.remove(&n.id);
            self.object(&copies::emptied(n), around, knocks_out);
            // As in [`Self::with_style`]: what is around it may be written once more, with more room.
            if self.nest <= styles::MAX_RETRY_NEST {
                self.styled.extend(entry.map(|e| (n.id, e)));
            }
        } else {
            let mut lent = if !self.on_live_layers() {
                HashMap::new()
            } else if let Some(put_back) = self.expanded_type.get(&n.id) {
                put_back.clone()
            } else {
                styles::styled_copies(&[Arc::new(n.clone())])
            };
            // An instance with a style of its own is written with that first ([`Self::with_style`]).
            lent.retain(|id, _| *id != n.id || !self.styled.contains_key(id));
            let lent = self.lend_styles(lent);
            self.object(n, around, knocks_out);
            self.styles_back(lent);
        }
        self.copied = around;
    }

    /// The document that tells how the canvas places the art of symbol `symbol`: the one before baking
    /// ([`Self::live`]), or the one being written for a symbol that it doesn't have.
    fn placing_doc(&self, symbol: &str) -> &'a Document {
        if self.live.symbols.iter().any(|s| s.name == symbol) {
            self.live
        } else if self.places_at_full_size(symbol) {
            self.symbol_doc
        } else {
            self.doc
        }
    }

    /// One object: its state before it, its transparency, and its name and opacity mask after it,
    /// which are in `around` copies of art ([`Self::copied`]). `knocks_out` is whether the objects
    /// next to `n` knock each other out.
    fn object(&mut self, n: &Node, around: u32, knocks_out: bool) {
        let tag = self.series_tag.take();
        if let NodeKind::Layer { .. } = n.kind {
            let grouped = self.sublayers_grouped == Some(self.nest) && !self.in_symbol;
            return if grouped { self.sublayer_group(n) } else { self.write_layer(n, n, &[], false) };
        }
        if self.tries_marked_art(n) {
            return self.marked_instance(n, around, knocks_out, tag);
        }
        self.write_object(n, around, knocks_out, tag);
    }

    /// The members `children` of a group, the pieces of an opaque mesh-warped image
    /// ([`opaque_warp_pieces`]), each reaching [`PIECE_REACH`] past its triangle. The pieces that
    /// follow each other are in a clipping group cut by the image's outline, so its outer edge is
    /// drawn once however many pieces meet there. A piece that can't be drawn so
    /// ([`vectorcraft_render::joined_warp_pieces`]) is a member of its own, inside its image's own
    /// frame, as are all of them in art cut to a clipping object. So is a piece in which the
    /// clipping group would put anything past [`vectorcraft_doc::MAX_DEPTH`]: its clipping path, or
    /// hidden art in a piece that shows nothing. The one path of a masked piece's opacity mask is as
    /// deep as a clipping path.
    #[inline(never)]
    fn warp_pieces(&mut self, children: &[Arc<Node>]) {
        if self.clip.is_some() || self.depth + 3 > vectorcraft_doc::MAX_DEPTH {
            return children.iter().for_each(|c| self.wide_piece(c));
        }
        let joined = vectorcraft_render::joined_warp_pieces(children, PIECE_REACH);
        // One contour around what the pieces show, not one for each piece.
        let outlines: Vec<Option<PathData>> = joined
            .outlines
            .iter()
            .map(|o| craft_pathops::try_normalize(&PathData::from_bezpath(o), FillRule::NonZero).ok().filter(|o| !o.is_empty()))
            .collect();
        // The image of the pieces in `run`, and each of them with the piece it is written in place of.
        let mut run: (usize, Vec<(&Arc<Node>, Node)>) = (0, vec![]);
        for (c, piece) in children.iter().zip(joined.pieces) {
            let piece = piece.filter(|(image, _)| {
                outlines.get(*image).is_some_and(Option::is_some) && !vectorcraft_doc::depth::nested_deeper(std::slice::from_ref(c), self.depth + 2)
            });
            if piece.as_ref().is_none_or(|(image, _)| *image != run.0) {
                self.joined_pieces(outlines.get(run.0).and_then(Option::as_ref), std::mem::take(&mut run.1));
            }
            match piece {
                Some((image, wide)) => {
                    run.0 = image;
                    run.1.push((c, wide));
                }
                None => self.wide_piece(c),
            }
        }
        self.joined_pieces(outlines.get(run.0).and_then(Option::as_ref), run.1);
    }

    /// Pieces of a mesh-warped image that follow each other, as a clipping group cut by `outline`:
    /// each with the piece it is written in place of.
    fn joined_pieces(&mut self, outline: Option<&PathData>, pieces: Vec<(&Arc<Node>, Node)>) {
        let (Some(outline), Some((first, _))) = (outline, pieces.first()) else { return };
        let mut clip = Node::path(first.id, outline.clone(), Default::default());
        clip.set_clipping_path(true);
        let mut children = vec![Arc::new(clip)];
        let mut copies = HashMap::new();
        for (c, wide) in pieces {
            let wide = Arc::new(wide);
            copies.extend(piece_copies(&wide, c));
            children.push(wide);
        }
        let outer = std::mem::replace(&mut self.widened, copies);
        self.state(false, false);
        // The pieces are a level deeper than the clipping group.
        self.depth += 1;
        self.clip_group(&children, Xy::PLAIN);
        self.depth -= 1;
        self.widened = outer;
    }

    /// Piece `c` of an opaque mesh-warped image reaching [`PIECE_REACH`] past its triangle, inside
    /// its image's own frame, with the variables `c` and its clipping path are bound to.
    fn wide_piece(&mut self, c: &Node) {
        let Some(wide) = vectorcraft_effects::widened_warp_piece(c, PIECE_REACH) else { return self.node(c) };
        let outer = std::mem::replace(&mut self.widened, piece_copies(&wide, c).collect());
        self.node(&wide);
        self.widened = outer;
    }

    /// [`Self::object`] of an object that is no layer, with the tag of the graph series it is. Nested art
    /// keeps the frame of this function and of those down to [`Self::node`] on the stack once for each
    /// level, up to [`vectorcraft_doc::MAX_DEPTH`] times. What only some objects need is therefore written
    /// by functions that are not inlined here, and the larger values are boxed.
    fn write_object(&mut self, n: &Node, around: u32, knocks_out: bool, tag: Option<String>) {
        // Ruler guides are kept in the document's native copy only: no object, state or style.
        if n.is_ruler_guide() {
            return;
        }
        let at_group = self.at_group();
        // The group this is a member of is taken out again.
        if at_group && self.member_lost {
            return;
        }
        let painted = self.drawn_group(n);
        let n = painted.as_deref().unwrap_or(n);
        if self.in_symbol {
            self.wrote_fixed |= symbols::redrawn(n);
        }
        let graph = if n.extras().graph.is_some() && !self.in_look { self.graph_records(n) } else { None };
        if n.extras().graph.is_some() && !self.in_look && graph.is_none() {
            self.warn(GRAPHS);
        }
        if !self.in_look && self.placed_with_style(n, graph.is_some()) {
            return;
        }
        // A member written without its own live effects would lose them for the effects of its group.
        if at_group && !self.in_look && self.has_effects(n) {
            self.member_lost = true;
            return;
        }
        self.effects(n);
        // A gradient mesh the reader reads as it is; else it is written as its drawn look.
        let mesh = self.live_mesh(n);
        self.state(n.locked, !n.visible);
        let xy = Xy { knockout: written_knockout(n, mesh.is_some(), knocks_out), ..Xy::of(n) };
        self.knocks_out = xy.knockout.resolve(knocks_out);
        let start = self.body.len();
        // An image's copy written as the part that its opacity mask, among other regions, shows.
        let mut mask_window = None;
        // The clipping group a gradient mesh cut to a region is in.
        let mut mesh_cut = None;
        let (charged, bound, assets) = (self.charges(), self.bound.len(), self.asset_order.len());
        // The art baking made of a symbol instance ([`Self::node`]).
        let copy = self.copy_begun(around);
        match &n.kind {
            NodeKind::Layer { .. } => {}
            NodeKind::Mesh(_) if mesh.is_some() => mesh_cut = self.write_mesh(n.id, mesh, xy),
            NodeKind::Group { children, clip: true } => {
                let in_piece = std::mem::replace(&mut self.in_piece, n.extras().warp_piece);
                self.clip_group(children, xy);
                self.in_piece = in_piece;
            }
            NodeKind::Group { children, clip: false } => {
                if self.open_group("u") {
                    self.members(n, children, graph.as_ref().map(|g| &g.records));
                    self.end_group("U", xy);
                }
            }
            NodeKind::Path { path, guide: true, .. } => self.guide_path(path, xy),
            NodeKind::Path { path, rule, .. } => self.shape(n, path, *rule, xy),
            NodeKind::Compound { rule, .. } => self.shape(n, &compound_path(n), *rule, xy),
            NodeKind::Text(_) => self.write_type(n, xy),
            NodeKind::Image(im) if n.is_distorted_image() => self.distorted_image(n, im, xy),
            NodeKind::Image(im) => mask_window = self.masked_image(n, im, xy, at_group),
            NodeKind::SymbolInstance { symbol, xf } if self.live_instance_in_room(n, symbol, *xf) => self.symbol_instance(n, symbol, *xf, xy),
            _ if self.live_or_lost(n, xy) => {}
            NodeKind::SymbolInstance { symbol, xf } => {
                if !self.instance_as_art(n, symbol, *xf, xy, charged) {
                    return;
                }
            }
            NodeKind::Envelope { .. } => self.drawn_art(n, xy, Some(envelopes::ENVELOPES), true),
            NodeKind::Mesh(m) => self.drawn_art(n, xy, Some(self.mesh_drawn_why(m)), true),
            NodeKind::Blend { .. } => self.drawn_art(n, xy, Some(blends::BLENDS), true),
            NodeKind::Repeat(_) | NodeKind::PlacedDocument(_) | NodeKind::Intertwine { .. } => {
                self.drawn_art(n, xy, Some(LIVE), true);
            }
            // Ruler guides are kept in the document's native copy only.
            NodeKind::RulerGuide { .. } => {}
        }
        if !self.copy_ended(copy) {
            // Its name and own opacity mask stay on an empty group.
            self.series_tag = tag;
            return self.write_emptied(n, around, knocks_out);
        }
        self.note_undistorted_group(n, charged.painted);
        // Taken before the dictionary, whose opacity mask art may hold envelopes of its own.
        let deform = std::mem::take(&mut self.deform);
        if self.body.len() > start {
            // A group's dictionary goes between its end and its state block.
            let block = (self.block_end == self.body.len() && self.block_start >= start).then(|| self.body.split_off(self.block_start));
            self.block_end = usize::MAX;
            // A graph's series group is tagged right after its end, before its dictionary.
            if let Some(t) = tag {
                self.graph_tags.push(self.body.len());
                self.line(&t);
            }
            let copied = std::mem::replace(&mut self.copied, around);
            self.graphed = graph.is_some();
            let mask_written = self.dictionary(n);
            self.copied = copied;
            if let Some(b) = block {
                self.body.push_str(&b);
            }
            // Without its opacity mask, the image shows whole; without room for that, it is left out.
            if let Some(w) = mask_window.filter(|_| !mask_written)
                && !self.write_whole(&w)
            {
                let lines = self.body.split_off(start);
                self.discard_image_window(charged, &lines);
                self.bound.truncate(bound);
                self.assets_back(assets);
                self.gs = None;
            }
        }
        // After the mesh's own dictionary, so its name and opacity mask are the mesh's.
        self.end_mesh_cut(mesh_cut);
        // An envelope's plugin `XP` follows its distorted art, after the art's state block.
        if deform {
            self.line(&envelopes::plugin_line());
        }
        if let Some(mut g) = graph {
            self.graph_end(self.bound_id(n), &mut g, start, charged);
        }
    }

    /// Where the copy of art that the object written next is starts ([`Self::copy_start`]), when it is one:
    /// when it is in more than `around` copies.
    #[inline(never)]
    fn copy_begun(&self, around: u32) -> Option<Box<copies::CopyStart>> {
        (self.copied > around).then(|| Box::new(self.copy_start()))
    }

    /// Whether `copy` was written whole ([`Self::copy_whole`]). True for an object that is none.
    #[inline(never)]
    fn copy_ended(&mut self, copy: Option<Box<copies::CopyStart>>) -> bool {
        copy.is_none_or(|copy| self.copy_whole(*copy))
    }

    /// Writes type `n` of transparency `xy`, as it is marked where it needs that ([`Self::marked_type`]).
    #[inline(never)]
    fn write_type(&mut self, n: &Node, xy: Xy) {
        self.text(self.marked_type(n).as_ref().unwrap_or(n), xy);
    }

    /// Writes image `n` (`im`) of transparency `xy`. Returns the part of it that its opacity mask, among
    /// other regions, shows, when its copy is written as that. `at_group`: [`Self::at_group`].
    #[inline(never)]
    fn masked_image(&mut self, n: &Node, im: &vectorcraft_doc::ImageObject, xy: Xy, at_group: bool) -> Option<Box<images::Windowed>> {
        // An opacity mask that clips shows the image within what its art paints only (its effects and its
        // symbol instances' art included, as the renderer measures it).
        let masked = n
            .extras()
            .mask
            .as_ref()
            .filter(|m| m.clip && !m.invert && !m.disabled && self.nest < MAX_NEST)
            .and_then(|m| vectorcraft_render::painted_bounds(self.doc, &self.mask_art_in_layer(m)));
        if let Some(b) = masked {
            self.shown.push(b.to_path(0.1));
        }
        self.windowed = None;
        // An image in a group with an art style is read as an image, not as its gray outline.
        self.member_lost |= !self.image(n, &self.doc.shown_image(n, im), xy) && at_group && !self.in_look;
        masked?;
        self.shown.pop();
        self.windowed.take().map(Box::new)
    }

    /// Writes instance `n` of `symbol`, placed by `xf`, of transparency `xy`, as its art. `charged` is what
    /// was charged before it. False, writing nothing, when there is no room for it.
    #[inline(never)]
    fn instance_as_art(&mut self, n: &Node, symbol: &str, xf: Affine, xy: Xy, charged: Charges) -> bool {
        // Without room for one object, the instance already counts as the one missing.
        if self.left_out_since(charged) && !self.has_room(1) || !self.open_group("u") {
            return false;
        }
        let state = self.state;
        let moved = self.wrap_on_bounds(n, state);
        // The canvas places an instance inside a symbol's art where the outer instance puts it (9-slice
        // guides, stains and patterns included), and this art doesn't move with it.
        self.wrote_fixed |= self.in_symbol;
        let (doc, xf, _) = self.symbol_placement(symbol, xf);
        if doc.symbols.iter().any(|s| s.name == symbol) {
            self.warn(symbols::SYMBOL_ART);
        } else {
            self.warn(symbols::MISSING_SYMBOL);
        }
        if let Some(sym) = doc.symbols.iter().find(|s| s.name == symbol)
            && self.nest < MAX_NEST
            && !self.cut_away(n)
            // An override can paint a clipping object of the art, or widen a stroke.
            && !self.copy_left_out([&*sym.art], n.extras().symbol_overrides.is_empty())
        {
            #[cfg(test)]
            INSTANCES_PLACED.with(|c| c.set(c.get() + 1));
            self.expanded_instance(n, symbol, xf, &sym.art);
        }
        self.wrap_moved = moved;
        self.end_group("U", xy);
        true
    }

    /// Writes `n` without its art ([`copies::emptied`]), as [`Self::object`] does.
    #[inline(never)]
    fn write_emptied(&mut self, n: &Node, around: u32, knocks_out: bool) {
        self.object(&copies::emptied(n), around, knocks_out);
    }

    /// The document that the art of `symbol`, placed by `xf` at the scale of the art being written, is
    /// taken from and the transform that places it there. True with them for art with blends, 9-slice
    /// guides, unlinked opacity masks or envelopes that bend pattern tiles, placed at the document's
    /// own size, where its blends make the steps and its corners have the size that the canvas draws,
    /// and scaled when it is written ([`Self::places_at_full_size`]).
    fn symbol_placement(&self, symbol: &str, xf: Affine) -> (&'a Document, Affine, bool) {
        if self.places_at_full_size(symbol) { (self.symbol_doc, Affine::scale(self.canvas_scale) * xf, true) } else { (self.doc, xf, false) }
    }

    /// Write `art`, a symbol's art placed for an instance or an inline graphic, where
    /// [`Self::symbol_placement`] (`full`: true with it) puts it. `lent` and `on_layers`: as
    /// [`Self::instance_art`] takes them. True when this copy of the art was written whole
    /// ([`Self::copy_whole`]).
    fn placed_symbol_art(&mut self, art: Arc<Node>, lent: StyledMap, full: bool, on_layers: bool) -> bool {
        self.copied += 1;
        let copy = self.copy_start();
        if full {
            self.node_on_canvas(art);
        } else {
            self.instance_art(&art, lent, on_layers);
        }
        let kept = self.copy_whole(copy);
        self.copied -= 1;
        kept
    }

    /// Is the object being written a member, at any depth in its groups, of a group being written with
    /// an art style, in its drawn look or in the group itself ([`Self::group_level`])?
    fn at_group(&self) -> bool {
        self.group_level == Some((self.hidden, self.nest))
    }

    /// Is the object being written, on `%_` lines, the copy of a styled object on the layers or a
    /// member of that group ([`Self::styled_copy`])?
    fn at_styled_copy(&self) -> bool {
        self.styled_copy == Some((self.hidden, self.nest))
    }

    /// Has `n` live effects, before baking where it may be written with an art style
    /// ([`Self::styled`]), else as it is?
    fn has_effects(&self, n: &Node) -> bool {
        !self.styled.get(&n.id).map_or(n, Arc::as_ref).appearance.effects.is_empty()
    }

    /// Blend or envelope `n` written live, or in a drawn look as its art, without a warning, as the
    /// object is written after the look. A blend, envelope, gradient mesh or symbol instance that isn't
    /// written live and is a member of a group being written with an art style writes nothing: the group
    /// is written without the style ([`Self::member_lost`]). False, writing nothing, for any other
    /// object, which is written as its kind is.
    #[inline(never)]
    fn live_or_lost(&mut self, n: &Node, xy: Xy) -> bool {
        match n.kind {
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } if self.in_look => {
                self.live_look(n, xy);
                return true;
            }
            NodeKind::Blend { .. } if self.blend(n, xy) => return true,
            NodeKind::Envelope { .. } if self.envelope(n, xy) => return true,
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Mesh(_) | NodeKind::SymbolInstance { .. } => {}
            _ => return false,
        }
        let lost = self.at_group();
        self.member_lost |= lost;
        lost
    }

    /// Blend or envelope `n`, of transparency `xy`, as its art in a drawn look, with its gradients as
    /// the live object after the look has them ([`Self::flat_gradients`]).
    fn live_look(&mut self, n: &Node, xy: Xy) {
        let flat = std::mem::replace(&mut self.flat_gradients, true);
        self.drawn_art(n, xy, None, false);
        self.flat_gradients = flat;
    }

    /// The records of graph `n` ([`crate::ai_graph::records`]) when it is written as a graph: on the
    /// layers, outside art cut to a clipping object, symbols' art, live objects' art and another
    /// graph, and without an art style anywhere in it but on type and on objects that a graph's art has
    /// without one ([`styles::plain_in_graphs`]): all of these but type are written so there
    /// ([`Self::with_style`]). `None` when it is written as its art.
    /// They come with the definitions of its graph designs ([`Self::design_texts`]).
    #[inline(never)]
    fn graph_records(&mut self, n: &Node) -> Option<Box<LiveGraph>> {
        if !self.graph_placed(n) {
            return None;
        }
        let mut kept = HashSet::new();
        if self.symbols_ahead && n.extras().graph.as_ref().is_some_and(|g| g.label_styles.axis_rows.is_some()) {
            let defined = self.symbol_defs.len();
            self.kept_instances(n, &mut kept);
            self.symbol_ahead |= self.symbol_defs.len() > defined;
        }
        let cmyk = self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk;
        let form = self.graph_form(n, kept);
        let mut records = crate::ai_graph::records(n, self.to_art, cmyk, &mut self.designs, Some(&form))?;
        if !records.labels_as_text(n, &|label, t| texts::holds(label, t, false)) {
            self.designs.give_back(&records);
            return None;
        }
        let outlined = records.styles_labels().then_some(self.outlined);
        records.paint_axes(|p| {
            let body = std::mem::take(&mut self.body);
            self.color(p, true);
            std::mem::replace(&mut self.body, body)
        });
        records.style_labels(|st| {
            let body = std::mem::take(&mut self.body);
            self.color(&st.fill, false);
            (std::mem::replace(&mut self.body, body), crate::legacy_ai::font_line(st))
        });
        let Some((definitions, objects)) = self.design_texts(&records.designs) else {
            self.designs.give_back(&records);
            return None;
        };
        Some(Box::new(LiveGraph { records, patterns: form.patterns, definitions, objects, outlined }))
    }

    /// What this data writes of graph `n` as it is, with the symbol instances in `kept_instances`.
    fn graph_form(&self, n: &Node, kept_instances: HashSet<NodeId>) -> crate::ai_graph::EditingForm {
        let writable = |p: &Paint| matches!(p, Paint::Pattern { pattern, .. } if self.pattern_writable(pattern));
        let patterns = crate::ai_graph::series_patterns(n).into_iter().filter(writable).collect();
        crate::ai_graph::EditingForm { kept_instances, gradient_strokes: self.version.holds(16), patterns }
    }

    /// Is `n` where a graph is written as a graph, without an art style in it that keeps it from that
    /// ([`Self::graph_records`])?
    fn graph_placed(&self, n: &Node) -> bool {
        fn has_style(n: &Node, styled: &HashMap<NodeId, Arc<Node>>, doc: &Document) -> bool {
            styled.get(&n.id).is_some_and(|orig| !styles::plain_in_graphs(orig, doc))
                || n.children().is_some_and(|c| c.iter().any(|c| has_style(c, styled, doc)))
        }
        let placed = self.hidden == 0 && self.nest == 0 && self.drawn == 0 && self.clip.is_none() && !self.in_symbol && !self.in_graph;
        placed && !has_style(n, &self.styled, self.doc)
    }

    /// Will graph `n` be written as a graph ([`Self::graph_records`])? For what the file's paths may
    /// use, before anything is written: this defines nothing and takes the copies of graph designs from
    /// `designs`. A graph is taken for one also when a symbol instance or a design in it then can't be
    /// defined.
    fn writes_graph(&self, n: &Node, designs: &mut crate::ai_graph::Designs<'_>) -> bool {
        if n.extras().graph.is_none() || !self.graph_placed(n) {
            return false;
        }
        let mut instances = HashSet::new();
        n.walk(&mut |c| {
            if matches!(c.kind, NodeKind::SymbolInstance { .. }) && c.extras().symbol_overrides.is_empty() {
                instances.insert(c.id);
            }
        });
        let cmyk = self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk;
        let form = self.graph_form(n, instances);
        let Some(records) = crate::ai_graph::records(n, self.to_art, cmyk, designs, Some(&form)) else { return false };
        let graph = (records.designs.is_empty() || self.designs_live) && records.labels_as_text(n, &|label, t| texts::holds(label, t, false));
        if !graph {
            designs.give_back(&records);
        }
        graph
    }

    /// Add to `kept` the symbol instances in the groups of graph `n`, outside series' groups, that are
    /// written as instances ([`Self::live_instance`]), whose symbols are defined for them here. One with
    /// changes of its own to its symbol's art is left out.
    fn kept_instances(&mut self, n: &Node, kept: &mut HashSet<NodeId>) {
        let NodeKind::Group { children, clip } = &n.kind else { return };
        // Members cut to a clipping object of another kind are written as their art ([`Self::clip_group`]).
        if *clip && clipping_object(children).is_none_or(|c| clip_path(c).is_none()) {
            return;
        }
        for c in children.iter().filter(|c| c.extras().series_index.is_none()) {
            match &c.kind {
                NodeKind::SymbolInstance { symbol, xf } if c.extras().symbol_overrides.is_empty() => {
                    if self.live_instance(c, symbol, *xf) {
                        kept.insert(c.id);
                    }
                }
                _ => self.kept_instances(c, kept),
            }
        }
    }

    /// The definitions ([`crate::ai_graph::definition`]) of the graph designs `names` that have none yet,
    /// each with its name, and the objects they count as: the reader counts the objects of a definition,
    /// and those of the design it makes of them, up to two more. `None` on a large canvas, when a
    /// pattern of the document has the name of one, when they and the document's patterns are more than the
    /// reader reads, or when a design can't be defined.
    fn design_texts(&mut self, names: &[String]) -> Option<(Vec<(String, String)>, usize)> {
        (names.is_empty() || self.designs_live).then_some(())?;
        // The reader reads no pattern definition past its limit. Every pattern of the document counts, as
        // which of them the file defines isn't known until its art and swatches are written.
        let new = names.iter().filter(|name| !self.design_definitions.contains_key(*name)).count();
        let defined = self.doc.patterns.len().saturating_add(self.design_definitions.len());
        (new == 0 || defined.saturating_add(new) <= crate::import::MAX_PATTERNS).then_some(())?;
        let mut made = vec![];
        let mut objects = 0usize;
        for name in names {
            if self.design_definitions.contains_key(name) {
                continue;
            }
            self.doc.pattern(name).is_none().then_some(())?;
            let art = self.designs.art(name)?;
            let text = crate::ai_graph::definition(name, &art, true, |p, stroke| {
                let body = std::mem::take(&mut self.body);
                self.color(p, stroke);
                std::mem::replace(&mut self.body, body)
            })?;
            objects = objects.saturating_add((art.objects() + 1) * 2);
            made.push((name.clone(), text));
        }
        Some((made, objects))
    }

    /// The graph bound by `id` ([`Self::bound_id`]), whose art was written from `start` on, charged
    /// from `charged`, ends: its records go before the art and `%_GS` after it, and its designs are
    /// defined. When art in it was left out ([`Self::take_objects`]), type in it was outlined while the
    /// records give the style of its labels, a series pattern is unavailable to the reader, or
    /// the graph designs have no room beside the art, its `Go` lines are taken out and it stays its
    /// art, with a warning, bound to no graph variable. The art defines its patterns as it draws them.
    /// Graph designs are charged after the art.
    #[inline(never)]
    fn graph_end(&mut self, id: NodeId, graph: &mut LiveGraph, start: usize, charged: Charges) {
        let LiveGraph { records, patterns, definitions, objects, outlined } = graph;
        let tags = std::mem::take(&mut self.graph_tags);
        let room = self.objects.saturating_add(*objects) <= self.max_objects;
        let labeled = outlined.is_none_or(|before| self.outlined == before);
        let series_painted = patterns.iter().all(|p| matches!(p, Paint::Pattern { pattern, xf } if self.graph_pattern_placed(pattern, *xf)));
        if self.body.len() > start && !self.left_out_since(charged) && room && labeled && series_painted {
            records.paint_series(|p, stroke| {
                let body = std::mem::take(&mut self.body);
                self.color(p, stroke);
                std::mem::replace(&mut self.body, body)
            });
            let before = self.charges();
            self.objects += *objects;
            self.keep_since(before);
            self.design_definitions.extend(definitions.drain(..));
            self.body.insert_str(start, &records.head);
            self.line(crate::ai_graph::END);
            if records.paint_left_out {
                self.warn(SERIES_PAINT);
            }
            if records.gradient_anchoring_changes {
                self.warn(crate::ai_graph::SERIES_GRADIENT_ANCHORING);
            }
            return;
        }
        self.designs.give_back(records);
        for at in tags.into_iter().rev() {
            if let Some(len) = self.body.get(at..).and_then(|rest| rest.find('\n')) {
                self.body.replace_range(at..=at + len, "");
            }
        }
        self.unbind_graph(id);
        self.warn(GRAPHS);
    }

    /// Distorted image `n` (`im`), of transparency `xy`: the mesh of its pieces while the art may
    /// nest further, else one image at the placement nearest its corners, with a warning.
    #[inline(never)]
    fn distorted_image(&mut self, n: &Node, im: &vectorcraft_doc::ImageObject, xy: Xy) {
        if self.nest < MAX_NEST {
            return self.drawn_art(n, xy, Some(LIVE), true);
        }
        let Some(near) = vectorcraft_doc::image_quad::nearest_affine(n) else { return };
        self.warn(DEEP_DISTORTED);
        self.windowed = None;
        self.image(n, &vectorcraft_doc::ImageObject { xf: near, ..self.doc.shown_image(n, im).into_owned() }, xy);
    }

    /// Live object `n`, of transparency `xy`, as a group of its art, with `warning` when it is given.
    /// With `bounds`, `n`'s text wrap options go on the rectangle of its bounds, the group's first
    /// member ([`Self::wrap_on_bounds`]); without it, in the group's dictionary.
    fn drawn_art(&mut self, n: &Node, xy: Xy, warning: Option<&str>, bounds: bool) {
        if !self.open_group("u") {
            return;
        }
        self.rebound();
        let state = self.state;
        if let Some(w) = warning {
            self.warn(w);
        }
        let moved = bounds && self.wrap_on_bounds(n, state);
        // A gradient mesh's drawn look is paths, and a distorted image's is clipped copies of its
        // image, which hold nothing: they are written at any depth.
        if self.nest < MAX_NEST || matches!(n.kind, NodeKind::Mesh(_)) || n.is_distorted_image() {
            let written = vectorcraft_effects::WrittenArt { hidden: true, ..Default::default() };
            // Art that would come out different at the canvas's scale, such as blends with other
            // steps, is drawn at its own size and then scaled, an object at a time.
            let full = self.at_full_size(n);
            let (doc, drawn, placed) = match &full {
                Some(full) => (self.symbol_doc, &**full, Affine::scale(1.0 / self.canvas_scale)),
                None => (self.doc, n, Affine::IDENTITY),
            };
            let expand = || vectorcraft_effects::expand_with_undistorted_copies(doc, drawn, written, placed);
            let ((g, copies), made) = self.expanded_in_room(expand, |(g, _)| g);
            self.take_made_copies(made);
            // Without a warning, `n` itself is in the data too, with what it shows.
            if warning.is_some() {
                self.warn_bent_copy(doc, n);
            }
            let groups = std::mem::replace(&mut self.undistorted_groups, copies == vectorcraft_effects::UndistortedCopies::Groups);
            let painted = self.painted;
            let placed_file = matches!(n.kind, NodeKind::PlacedDocument(_)) && self.on_live_layers() && self.canvas_scale == 1.0;
            self.nest += 1;
            self.drawn += 1;
            let level = std::mem::replace(&mut self.placed_file_level, placed_file.then_some((self.hidden, self.nest)));
            for c in g.children().map(Vec::as_slice).unwrap_or_default() {
                if full.is_some() {
                    self.node_on_canvas(c.clone());
                } else {
                    self.node(c);
                }
            }
            self.placed_file_level = level;
            self.drawn -= 1;
            self.nest -= 1;
            self.undistorted_groups = groups;
            if copies == vectorcraft_effects::UndistortedCopies::All {
                self.note_undistorted(painted);
            }
        }
        self.wrap_moved = moved;
        self.end_group("U", xy);
    }

    /// In the group that object `n` is written as, when the group's dictionary would hold `n`'s text
    /// wrap options: the rectangle of `n`'s bounds with them ([`Self::wrap_bounds`]), then lock and
    /// hidden state `state` again. True when the group's dictionary is to leave the options out
    /// ([`Self::wrap_moved`]), so the group wraps type by `n`'s bounds, as `n` does
    /// ([`vectorcraft_doc::text::resolve_wrap`]), not by its members. Written before the group's
    /// members, the rectangle is below any area type among them and does not wrap it. False,
    /// writing nothing, when `n` has no finite bounds, and the group's dictionary keeps the options.
    fn wrap_on_bounds(&mut self, n: &Node, state: Option<(bool, bool)>) -> bool {
        let Some(w) = n.extras().wrap.filter(|_| self.drawn == 0 && !self.in_look) else { return false };
        if finite_bounds(n).is_none() {
            return false;
        }
        self.wrap_bounds(n, w);
        // An instance's rectangle isn't the bounds of its symbol's art.
        self.rebound();
        if let Some((locked, hidden)) = state {
            self.state(locked, hidden);
        }
        true
    }

    /// `n`'s `/ArtDictionary`, after it, when it has a name (`AI10_ArtUID`, see [`Self::take_id`]),
    /// is bound to variables ([`Self::lent_bound`], else [`Self::bound_variables`]; without a name, it
    /// gets an XML id and an empty `AIArtName`), has text wrap options ([`Self::text_wrap`]), has an
    /// opacity mask (`AI9_Mask`, see [`Self::mask`]), is a symbol's art (its symbol's entries first,
    /// see [`Self::define_symbol`]), or is a blend's key object (its part and id after the name, see
    /// [`blends`]) or a member of an Objects on Path group ([`on_path`]). There may be no room for the
    /// name of a copy ([`Self::name_in_room`]); `n` is then written as an object without one.
    /// False when `n` has an opacity mask that is left out: nested too deep, or its art doesn't fit.
    fn dictionary(&mut self, n: &Node) -> bool {
        let name = n.name.as_deref().filter(|s| !s.is_empty()).and_then(|s| self.name_in_room(s, false));
        let moved = std::mem::take(&mut self.wrap_moved);
        let wrap = n.extras().wrap.filter(|_| self.drawn == 0 && !self.in_look && !moved);
        let placed = std::mem::take(&mut self.placed);
        let typed = std::mem::take(&mut self.typed);
        let graphed = std::mem::take(&mut self.graphed);
        self.note_outlined_copy(n, typed);
        let bound = match self.lent_bound.take_if(|(id, _)| *id == n.id) {
            Some((_, names)) => names,
            None => self.bound_variables(n, placed, typed, graphed),
        };
        let mut mask = n.extras().mask.as_deref();
        let mut mask_written = true;
        // Masks nested too deep are left out (an empty mask would hide the object).
        if mask.is_some() && self.nest >= MAX_NEST {
            self.warn(DEEP_MASKS);
            mask = None;
            mask_written = false;
        }
        let symbol_root = self.root_entries.as_ref().is_some_and(|(id, _)| *id == n.id);
        let entries = match &self.root_entries {
            Some((id, _)) if *id == n.id => self.root_entries.take().map(|(_, e)| e),
            _ => None,
        };
        let entries = match &self.instance_entries {
            Some((id, _)) if *id == n.id => entries.or_else(|| self.instance_entries.take().map(|(_, e)| e)),
            _ => entries,
        };
        let role = match &self.blend_role {
            Some((id, _)) if *id == n.id => self.blend_role.take().map(|(_, e)| e),
            _ => self.on_path_role(n.id),
        };
        let art_id = self.asset_id(n.id);
        if name.is_none() && mask.is_none() && bound.is_empty() && entries.is_none() && wrap.is_none() && role.is_none() && art_id.is_none() {
            return mask_written;
        }
        let start = self.body.len();
        let has_id = name.is_some() || !bound.is_empty();
        let has_entries = entries.is_some();
        self.body.push_str("%_/ArtDictionary :\n");
        if let Some(e) = entries {
            self.body.push_str(&e);
        }
        if has_id {
            let id = self.take_id(name.as_deref().unwrap_or("XMLID"));
            let _ = writeln!(self.body, "%_/XMLUID : {} ; (AI10_ArtUID) ,", ps::bytes(id.as_bytes()));
            if let Some(named) = self.named.as_mut().filter(|_| name.is_some()) {
                named.push(n.id);
            }
            if name.is_none() {
                // The XML id names the object unless the dictionary gives it another name.
                self.body.push_str("%_() /String (AIArtName) ,\n");
            }
            if !bound.is_empty() {
                self.bound.push((self.bound_id(n), id, bound));
            }
        }
        if let Some(id) = art_id {
            let _ = writeln!(self.body, "%_{id} /Real (artId) ,");
        }
        let has_role = role.is_some();
        if let Some(r) = role {
            self.body.push_str(&r);
        }
        if let Some(w) = wrap {
            self.text_wrap(w);
        }
        // A mask whose art doesn't fit is left out, and with nothing else in it the dictionary too.
        if let Some(m) = mask
            && !self.mask(m)
        {
            if !has_id && !has_entries && wrap.is_none() && !has_role && art_id.is_none() {
                self.body.truncate(start);
                return false;
            }
            mask_written = false;
        }
        // A pattern may first be written by the root's mask, so declare its space afterwards.
        if symbol_root && self.in_symbol && self.symbols_live && self.wrote_pattern {
            let _ = writeln!(self.body, "%_1 /Int ({PATTERN_SPACE_KEY}) ,");
        }
        self.body.push_str("%_;\n%_\n");
        mask_written
    }

    /// Text wrap options, as entries of their object's dictionary: the offset in art space's points
    /// (`AI11TextWrapOffset`, `/Real`; a value that isn't finite is written as the default 6 pt,
    /// and one past the -1000 to 1000 pt the reader keeps as the nearer end of that range) and
    /// Invert Wrap (`AI11TextWrapInvert`, `/Bool`, 1 or 0), as the reader reads them back.
    fn text_wrap(&mut self, w: TextWrap) {
        let offset = if w.offset.is_finite() { w.offset.clamp(-1000.0, 1000.0) } else { TextWrap::default().offset };
        self.body.push_str("%_");
        ps::push_num(&mut self.body, offset);
        let _ = writeln!(self.body, " /Real (AI11TextWrapOffset) ,\n%_{} /Bool (AI11TextWrapInvert) ,", u8::from(w.invert));
    }

    /// An `/ArtDictionary` for a layer, recording [`super::LAYER_DIM_ALL_ART_KEY`] when enabled
    /// and its `AI10_ArtUID`, which it returns.
    fn layer_dict(&mut self, name: &str, dim_all_art: bool) -> String {
        let id = self.take_id(name);
        let extra = if dim_all_art { format!("%_1 /Bool ({}) ,\n", super::LAYER_DIM_ALL_ART_KEY) } else { String::new() };
        let _ = writeln!(self.body, "%_/ArtDictionary :\n{extra}%_/XMLUID : {} ; (AI10_ArtUID) ,\n%_;\n%_", ps::bytes(id.as_bytes()));
        id
    }

    /// `name` as an XML id no layer or object has yet, numbered (`_` and 20 digits, `_`) when one
    /// has it.
    fn take_id(&mut self, name: &str) -> String {
        let base = vectorcraft_doc::xml_id::from_object_name(name);
        let mut id = base.clone();
        let next = self.next.entry(base.clone()).or_insert(0);
        while self.ids.contains(&id) {
            *next += 1;
            id = format!("{base}_{next:020}_");
        }
        self.ids.insert(id.clone());
        id
    }

    fn reduces_mask(&self, mask: &OpacityMask) -> bool {
        !mask.linked && self.on_reduced_canvas()
    }

    /// Is `art`, an opacity mask's, a plain group: not a clipping one, without a transparency, name,
    /// lock, opacity mask or art style of its own? [`Self::mask`] writes the members of one alone,
    /// unless it has one member.
    fn plain_mask_root(&self, art: &Node) -> bool {
        matches!(art.kind, NodeKind::Group { clip: false, .. })
            && Xy::of(art) == Xy::PLAIN
            && !art.locked
            && art.name.as_deref().is_none_or(str::is_empty)
            && art.extras().mask.is_none()
            && !self.styled.contains_key(&art.id)
    }

    /// The mask's geometry in the same units as its owner, for the dictionary and image clipping.
    fn mask_art_in_layer(&self, mask: &OpacityMask) -> Arc<Node> {
        let mut art = mask.art.clone();
        if self.reduces_mask(mask) && !self.pattern_mask_art {
            let k = 1.0 / self.mask_canvas_scale;
            let reduced = Arc::make_mut(&mut art);
            reduced.transform(
                Affine::scale(k),
                vectorcraft_doc::Scaling { strokes: true, effects: Some(vectorcraft_effects::scale_effect), patterns: true, ..Default::default() },
            );
            crate::import::scale_blend_distances(reduced, k);
        }
        art
    }

    /// Writes the definitions of the symbols that `art`, a mask's or an object written with an art
    /// style, asks for ([`symbols::asked_symbols`]), when it, a symbol or a brush has type. They outlive
    /// a mask or an object that is left out, so they are written before the stories of its type, which
    /// go with it ([`Self::mask`]).
    fn define_mask_symbols(&mut self, art: &Node) {
        if self.typed_symbols || holds_text(art) || self.resource_symbols().typed {
            self.define_asked_symbols(art);
        }
    }

    /// Writes the definitions of the symbols that `art`, a mask's or an envelope, asks for
    /// ([`symbols::asked_symbols`]), before the marks of what may be left out. One that doesn't fit
    /// leaves no art out yet: writing an instance of it counts it ([`Self::still_short`]).
    fn define_asked_symbols(&mut self, art: &Node) {
        // The art of a pattern's tile, and of a large canvas's layers, holds no live instances. A
        // symbol's definition has written those of the symbols in its art already.
        if self.in_symbol || !self.symbols_live || !self.defining.is_empty() {
            return;
        }
        let charges = self.charges();
        self.define_placed_symbols(art);
        self.forget_left_out(charges);
    }

    /// Writes the definitions of the patterns that may have type in their tiles and that the art of the
    /// layers and symbols is painted with, before that art. A pattern's definition stays whatever becomes
    /// of the art that uses it, so its stories come before those of a mask, an envelope or a symbol that
    /// may be left out and take its own out again ([`texts::TextDoc::take_back`]). A symbol instance, a
    /// placed document and a stroke with a brush in a tile count as type: their art isn't looked into, as
    /// many tiles can place one symbol.
    pub(super) fn typed_patterns(&mut self) {
        let doc = self.doc;
        let art = doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art)).map(|a| &**a).collect();
        let painted = painted_patterns(doc, art, true);
        for def in doc.patterns.iter().filter(|def| painted.contains(&def.name)) {
            let (mut typed, mut seen) = (false, HashSet::new());
            for art in &def.art {
                walk_with_masks_once(art, &mut seen, &mut |n| {
                    typed |= matches!(n.kind, NodeKind::Text(_) | NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_))
                        || n.appearance.painted_strokes().any(|s| s.brush.is_some());
                });
            }
            if typed {
                // One that doesn't fit leaves no art out yet: painting with it counts it.
                let charges = self.charges();
                let _ = self.define_pattern(&def.name);
                self.forget_left_out(charges);
            }
        }
    }

    /// Writes the definitions of every symbol that `art` places, those that its brushes, inline graphics
    /// and placed documents place included, before art that may be left out around them.
    fn define_placed_symbols(&mut self, art: &Node) {
        let resources = self.resource_symbols();
        let mut inline = std::mem::take(&mut self.inline_symbols);
        let asked = symbols::asked_symbols(self.symbol_doc, art, &resources, &mut inline);
        self.inline_symbols = inline;
        for symbol in asked {
            self.define_symbol(symbol);
        }
    }

    /// What the document's brushes and placed documents draw, worked out once. Empty for a document
    /// without symbols.
    fn resource_symbols(&mut self) -> Arc<symbols::ResourceSymbols<'a>> {
        if let Some(known) = &self.resource_symbols {
            return known.clone();
        }
        let doc = self.symbol_doc;
        let names: HashSet<&'a str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
        let mut found = symbols::ResourceSymbols::default();
        // A brush's art is looked through without its own strokes' brushes, which it isn't drawn with.
        let no_brushes = symbols::ResourceSymbols { doc: Some(self.doc), names: names.clone(), ..Default::default() };
        if !names.is_empty() {
            let library = self.brushes.take().unwrap_or_else(|| vectorcraft_brush::library(self.doc));
            let mut known = vectorcraft_brush::Known::new();
            let mut drawn = |symbol: &str| names.get(symbol).copied().filter(|s| !vectorcraft_brush::draws_brushed(doc, (false, *s), &mut known));
            for brush in &library {
                let mut placed = symbols::PlacedSymbols::default();
                for art in brush.art() {
                    found.typed |= holds_text(art);
                    let own = symbols::PlacedSymbols::of(art, &no_brushes);
                    placed.asked.extend(own.asked.into_iter().filter_map(&mut drawn));
                    placed.drawn.extend(own.drawn.into_iter().filter_map(&mut drawn));
                }
                if !placed.asked.is_empty() || !placed.drawn.is_empty() {
                    found.brushes.entry(brush.name.clone()).or_insert(placed);
                }
            }
            self.brushes = Some(library);
        }
        (found.doc, found.names) = (Some(self.doc), names);
        self.resource_symbols.insert(Arc::new(found)).clone()
    }

    /// An opacity mask, as an entry of its object's dictionary: `/Mask :`, `X=`, its art on `%_`
    /// lines (from the state a dictionary's art starts in: unlocked, shown, opaque), `X+`, `(Art) ,`,
    /// its options as the `/Bool` entries `Clipping`, `Inverted`, `Disabled` and `Linked`, and
    /// `; (AI9_Mask) ,`. The art is in document coordinates, as the object's is. False, writing
    /// nothing, when some of the art is left out for the object limit ([`Self::take_objects`]): a
    /// mask without all its art would change what it shows. A pattern or symbol without room for its
    /// definition, or an object cut with its art style ([`styles::Styling::Cut`]), leaves none out by
    /// itself: it is written another way ([`Self::replaced_since`]).
    fn mask(&mut self, m: &OpacityMask) -> bool {
        let mask_taken_out = self.mask_taken_out;
        let _shapes = vectorcraft_effects::TypeOnOnePath::separate();
        self.define_mask_symbols(&m.art);
        let outer = std::mem::take(&mut self.body);
        let (state, gs, clip) = (self.state, self.gs, self.clip.take());
        let shown_by = std::mem::take(&mut self.shown);
        let (charges, bound, assets) = (self.charges(), self.bound.len(), self.asset_order.len());
        let (texts, typed) = (self.texts.written(), self.typed_definitions);
        (self.state, self.gs) = (Some((false, false)), Some(Xy::OPAQUE));
        // The canvas draws the art's root even when it is hidden, and the reader puts a hidden object
        // in a group that doesn't draw it, so a hidden root is written shown.
        let reduced = self.reduces_mask(m);
        let mut art = self.mask_art_in_layer(m);
        if !art.visible {
            Arc::make_mut(&mut art).visible = true;
        }
        // A plain group of two or more objects, or of none, is the group the art is read into. A group
        // of one object is written as a group, because the reader makes one shown object the art.
        // A group that may be written with its art style is written as one object, and so is one that
        // is written with the style of what its applied Pathfinder effects leave.
        let plain = self.plain_mask_root(&art);
        let applied = plain && !self.in_look && self.applied_style(&art).is_some();
        let plain = plain && !applied;
        let members = match art.children() {
            Some(c) if plain && c.len() != 1 => {
                // What the group itself loses: it isn't written as an object, which warns about it.
                self.effects(&art);
                c.as_slice()
            }
            _ => std::slice::from_ref(&art),
        };
        self.nest += 1;
        self.hidden += 1;
        // The art's objects (not those inside its symbols, live objects or pattern tiles, which are
        // deeper) may be written with their art styles.
        let level = self.mask_level.replace((self.hidden, self.nest));
        // The art takes no part in a knockout group around the object, as on the canvas.
        let (rebound, knocks_out) = (self.on_path.rebound, std::mem::take(&mut self.knocks_out));
        // The reader groups several objects again.
        self.depth += 1;
        let marks = std::mem::take(&mut self.brush_marks);
        for c in members {
            self.node(c);
        }
        self.brush_marks = marks;
        self.depth -= 1;
        (self.on_path.rebound, self.knocks_out) = (rebound, knocks_out);
        self.mask_level = level;
        self.hidden -= 1;
        self.nest -= 1;
        let lines = std::mem::replace(&mut self.body, outer);
        self.shown = shown_by;
        if self.art_left_out_since(charges) {
            // The art isn't written, nor are the variable bindings of its objects or its type's stories.
            let before = ImageRoom { objects: self.objects, bytes: self.payload_bytes };
            let shapes_before = self.image_shapes;
            self.give_back(charges, &lines);
            let after = ImageRoom { objects: self.objects, bytes: self.payload_bytes };
            self.mask_taken_out.total = self.mask_taken_out.total.plus(before.less(after));
            self.mask_taken_out.shapes = self.mask_taken_out.shapes.plus(shapes_before.less(self.image_shapes));
            self.bound.truncate(bound);
            self.assets_back(assets);
            self.texts_back(texts, typed);
            (self.state, self.gs, self.clip, self.block_end) = (state, gs, clip, usize::MAX);
            // Without its style ([`Self::with_applied_style`]) the group may fit as its members,
            // which take one object less than the group.
            if applied && !self.takes_applied_style(art.id) {
                self.forget_left_out(charges);
                self.mask_taken_out = mask_taken_out;
                return self.mask(m);
            }
            return false;
        }
        self.painted = charges.painted;
        self.body.push_str("%_/Mask :\n%_X=\n");
        hide(&lines, &mut self.body);
        self.body.push_str("%_X+\n%_(Art) ,\n");
        for (key, on) in [("Clipping", m.clip), ("Inverted", m.invert), ("Disabled", m.disabled), ("Linked", m.linked)] {
            let _ = writeln!(self.body, "%_{} /Bool ({key}) ,", u8::from(on));
        }
        if reduced {
            let _ = writeln!(self.body, "%_1 /Bool ({}) ,", super::COMPACT_UNLINKED_MASK);
        }
        self.body.push_str("%_; (AI9_Mask) ,\n");
        // The dictionary ends with the state before it, except the transparency its art set last.
        (self.state, self.gs, self.clip, self.block_end) = (state, None, clip, usize::MAX);
        true
    }

    /// Warn that art is cut to clipping object `first` when it isn't a path or compound path (a path
    /// without points cuts everything away, as it clips everything away).
    fn warn_cut(&mut self, first: Option<&Arc<Node>>) {
        if first.is_some_and(|c| !matches!(c.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. })) {
            self.warn(CLIPPING);
        }
    }

    /// A clipping group: `q`, its members, its clipping path or compound path last (the top object:
    /// a mask shows the objects beneath it, §5.6.2) with `W`, `Q`, then the group's transparency.
    /// `Q` sets back the locked and hidden state at `q`, but not the transparency: the last `Xy` in
    /// the group stays in force after it, as the reader reads it. A clipping object of another kind
    /// cuts the members instead, in a group ([`Self::clip_contents`]). A clipping group without
    /// members is an empty group.
    fn clip_group(&mut self, children: &[Arc<Node>], xy: Xy) {
        let clipping = clipping_object(children);
        if self.clip.is_some() || clipping.is_none_or(|c| clip_path(c).is_none()) {
            self.warn_cut(clipping);
            // Inside art cut to a clipping object, a clipping path cuts its art too.
            if self.clip.is_some() && !children.is_empty() {
                self.warn(CLIPPING);
            }
            self.rebound();
            if self.open_group("u") {
                self.clip_contents(children);
                self.end_group("U", xy);
            }
            return;
        }
        let at_q = self.state;
        if !self.open_group("q") {
            return;
        }
        self.clipped(children);
        self.state = at_q;
        self.end_group("Q", xy);
    }

    /// The members of a clipping group or layer, its clipping path ([`clipping_object`]) clipping
    /// the others: the others, then the clipping path (see [`Self::clip_group`]), its name after it.
    /// Fills and strokes the clipping path can't paint itself are paths of their own, the fills under
    /// the others and the strokes over them. Without room for the clipping path, nothing is written
    /// ([`Self::take_objects`]).
    fn clipped(&mut self, children: &[Arc<Node>]) {
        let Some((first, rest)) = vectorcraft_doc::split_clipping_path(children) else { return };
        let Some((path, rule)) = clip_path(first) else {
            self.warn_cut(Some(first));
            return self.clip_contents(children);
        };
        // Only the clipping path itself holds its opacity mask.
        let masked = self.flat_gradients || first.extras().mask.is_some();
        let flat = std::mem::replace(&mut self.flat_gradients, masked);
        let items = self.items(first, &path.to_bezpath());
        self.flat_gradients = flat;
        let painted = self.plain_paint(&items, Xy::of(first));
        // The clipping path goes after the others, so its objects are counted first.
        let subpaths: Vec<&SubPath> = path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).collect();
        let (fill, stroke, xy) = painted.unwrap_or((None, None, Xy::of(first)));
        let painted_before = self.painted;
        let anchors = copies::anchor_count(subpaths.iter().copied()).saturating_add(self.look_text(fill, stroke));
        if !self.take_art(clip_object_count(&subpaths, fill, stroke), anchors) {
            return;
        }
        if fill.is_none() && stroke.is_none() {
            self.painted = painted_before;
        }
        // Paint the clipping path can't carry: its fills under the others, its strokes over them.
        let (fills, strokes): (Vec<&AppearanceItem>, Vec<&AppearanceItem>) =
            if painted.is_none() { items.iter().partition(|i| matches!(i, AppearanceItem::Fill(_))) } else { (vec![], vec![]) };
        if painted.is_none() {
            self.warn(CLIP_PAINT);
        }
        self.clip_paint_part(first, &path, rule, &fills);
        self.shown.push(path.to_bezpath());
        for c in rest {
            self.node(c);
        }
        self.shown.pop();
        self.clip_paint_part(first, &path, rule, &strokes);
        self.state(first.locked, !first.visible);
        let start = self.body.len();
        self.paint_state(fill, stroke, xy.object(), rule);
        let op = paint_op(fill.is_some(), stroke.is_some());
        let several = subpaths.len() > 1;
        if several {
            self.line("*u");
        }
        let last = subpaths.len().saturating_sub(1);
        let outline = path.to_bezpath();
        for (i, sp) in subpaths.into_iter().enumerate() {
            ai_ops::subpath(&mut self.body, self.to_art, sp);
            let _ = writeln!(self.body, "{}\nW", if sp.closed { 'h' } else { 'H' });
            let gradients = if i == last { (gradient(fill.map(|f| &f.paint)), gradient(stroke.map(|s| &s.paint))) } else { (None, None) };
            self.painted(op, sp.closed, gradients, stroke.is_some(), true, &outline);
        }
        if several {
            self.line("*U");
        }
        if self.body.len() > start {
            self.dictionary(first);
        }
    }

    /// The fills or the strokes `items` of clipping path `first` (outline `path`) that it can't paint
    /// itself, locked and hidden as it is, with its transparency once for all of them, as the canvas
    /// draws them ([`Node::clip_paint`], [`Self::paint_items`]), and with its opacity mask and
    /// visibility variables, which show and hide them as they do the clipping path.
    fn clip_paint_part(&mut self, first: &Node, path: &PathData, rule: FillRule, items: &[&AppearanceItem]) {
        if items.is_empty() {
            return;
        }
        self.state(first.locked, !first.visible);
        let objects = self.objects;
        let start = self.body.len();
        self.paint_items(path, rule, items, Xy::of(first));
        let bound = self.bound_variables(first, false, false, false);
        if self.objects == objects || (bound.is_empty() && first.extras().mask.is_none()) {
            return;
        }
        // Between a group's end and its state block, as an object's own dictionary.
        let block = (self.block_end == self.body.len() && self.block_start >= start).then(|| self.body.split_off(self.block_start));
        self.block_end = usize::MAX;
        let mut held = Node::group(NodeId(0), vec![]);
        if let Some(mask) = &first.extras().mask {
            held.extras_mut().mask = Some(mask.clone());
        }
        self.lent_bound = Some((held.id, bound));
        self.dictionary(&held);
        if let Some(block) = block {
            self.body.push_str(&block);
        }
    }

    /// A container's members, its clipping object's ([`clipping_object`]) outline cutting the
    /// others: its fills painted behind them (cut to the region outside too), its strokes over them,
    /// not cut by it. Its name, variables and text wrap options are written once, under them all,
    /// with its opacity mask ([`Self::object_carrier`]), and not with its fills or strokes, which may
    /// be cut or left out and keep only the opacity mask they are drawn through.
    fn clip_contents(&mut self, children: &[Arc<Node>]) {
        let Some((first, rest)) = vectorcraft_doc::split_clipping_path(children) else { return };
        self.object_carrier(first);
        // Its fills and strokes have its id, and those of its members have theirs: an art style would
        // write the whole object for each part.
        first.walk(&mut |n| {
            self.styled.remove(&n.id);
        });
        // Nothing to clip by hides the clipped art.
        let mut paint = first.clip_paint();
        for part in [&mut paint.background, &mut paint.fill, &mut paint.stroke].into_iter().flatten() {
            part.extras_mut().wrap = None;
            part.name = None;
        }
        let mut named = Vec::new();
        if let Some(background) = paint.background {
            self.clip_part(background, &mut named);
        }
        let Some((outline, rule)) = vectorcraft_effects::clip_outline(first) else { return };
        let outer = self.clip.clone();
        let region = self.cut(&PathData::from_bezpath(&outline), rule);
        self.clip = Some(region);
        if let Some(fill) = paint.fill {
            self.clip_part(fill, &mut named);
        }
        for c in rest {
            self.node(c);
        }
        self.clip = outer;
        if let Some(stroke) = paint.stroke {
            self.clip_part(stroke, &mut named);
        }
    }

    /// `part`, what a clipping path paints behind or over the art it cuts. The members of a group are
    /// in more than one part: each is written with its name once, and `named` holds those that were.
    fn clip_part(&mut self, mut part: Node, named: &mut Vec<NodeId>) {
        fn unname(n: &mut Node, named: &HashSet<NodeId>) {
            if named.contains(&n.id) {
                n.name = None;
            }
            for c in n.children_mut().into_iter().flatten() {
                unname(Arc::make_mut(c), named);
            }
        }
        if !named.is_empty() {
            unname(&mut part, &named.iter().copied().collect());
        }
        let outer = self.named.replace(std::mem::take(named));
        self.node(&part);
        *named = std::mem::replace(&mut self.named, outer).unwrap_or_default();
        // The part around this one can be written again with the same members.
        if let Some(outer) = &mut self.named {
            outer.extend(named.iter().copied());
        }
    }

    /// The dictionary of clipping object `first` ([`Self::dictionary`]: its name, visibility
    /// variables, text wrap options and opacity mask), when it has one, on an unpainted path (a
    /// compound path for several subpaths), uncut, locked and hidden as `first` is. The path is the
    /// outline area type wraps around when `first` has text wrap options, or a group of a path for
    /// each member of that outline when it has several
    /// ([`vectorcraft_doc::text::clipping_wrap_members`]), so where two members overlap no hole is
    /// left for type; else, and without the options when that outline is empty, `first`'s clipping
    /// outline, or the rectangle of its bounds when it has none. Nothing is written without such a
    /// path, or without room for the path or the whole group ([`Self::take_objects`]), or when the
    /// dictionary would be empty (an opacity mask left out with nothing else in it).
    fn object_carrier(&mut self, first: &Arc<Node>) {
        let points = |p: &PathData| p.subpaths.iter().any(|sp| !sp.anchors.is_empty());
        let wrap = first.extras().wrap.filter(|_| self.drawn == 0 && !self.in_look);
        let mut members = wrap.map(|_| vectorcraft_doc::text::clipping_wrap_members(first)).unwrap_or_default();
        members.retain(points);
        let wrapped = !members.is_empty();
        let named = first.name.as_deref().is_some_and(|s| !s.is_empty());
        let bound = !self.bound_variables(first, false, false, false).is_empty();
        if !wrapped && !named && !bound && first.extras().mask.is_none() {
            return;
        }
        if !wrapped {
            let outline = vectorcraft_effects::clip_outline(first)
                .map(|(o, _)| PathData::from_bezpath(&o))
                .filter(points)
                .or_else(|| finite_bounds(first).map(shapes::rectangle));
            members.extend(outline);
        }
        let (start, state, gs, charged) = (self.body.len(), self.state, self.gs, self.charges());
        self.block_end = usize::MAX;
        match members.as_slice() {
            [] => return,
            [outline] => {
                self.state(first.locked, !first.visible);
                self.plain_object(outline, FillRule::NonZero, None, None, Xy::of(first).object());
            }
            members => self.carrier_group(first, members),
        }
        // The path or group carries the dictionary and is not one of the object's copies.
        self.painted = charged.painted;
        if self.objects == charged.objects {
            // Without the path, its lock and hidden lines are taken out too, and no dictionary follows.
            self.body.truncate(start);
            self.state = state;
            return;
        }
        // A group's dictionary goes between its end and its state block.
        let block = (self.block_end == self.body.len()).then(|| self.body.split_off(self.block_start));
        self.block_end = usize::MAX;
        let path_end = self.body.len();
        // Text wrap options go only on the outline area type wraps around.
        self.wrap_moved = !wrapped;
        self.dictionary(first);
        if self.body.len() == path_end {
            // The path goes, but the definitions that the art of a mask left out has written stay.
            let lines = self.body.split_off(start);
            self.give_back(charged, &lines);
            (self.state, self.gs) = (state, gs);
        } else if let Some(b) = block {
            self.body.push_str(&b);
        }
    }

    /// A group of an unpainted path for each of `members`, with clipping object `first`'s lock and
    /// hidden state and transparency ([`Self::object_carrier`]). Nothing without room for all of it
    /// ([`Self::take_objects`]): with a member left out, type would run where that member is.
    fn carrier_group(&mut self, first: &Node, members: &[PathData]) {
        let (objects, copied_anchors) = (self.objects, self.copied_anchors);
        let count = |p: &PathData| object_count(p.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).count());
        let anchors = copies::anchor_count(members.iter().flat_map(|p| &p.subpaths));
        if !self.take_art(members.iter().map(count).fold(1, usize::saturating_add), anchors) {
            return;
        }
        // The group and its paths count themselves, in the room there is for them.
        (self.objects, self.copied_anchors) = (objects, copied_anchors);
        self.state(first.locked, !first.visible);
        if !self.open_group("u") {
            return;
        }
        self.state(false, false);
        for member in members {
            self.plain_object(member, FillRule::NonZero, None, None, Xy::PLAIN.object());
        }
        self.end_group("U", Xy::of(first));
    }

    /// `path` (filled by `rule`) cut to the region the art is cut to, as a non-zero path. Empty, with a
    /// warning, when the two cannot be combined.
    fn cut(&mut self, path: &PathData, rule: FillRule) -> PathData {
        let (clip, clip_rule) = self.clip.as_ref().map_or((path, rule), |clip| (clip, FillRule::NonZero));
        let cut = craft_pathops::try_boolean(path, rule, clip, clip_rule, BoolOp::Intersect, craft_pathops::DEFAULT_PRECISION);
        cut.unwrap_or_else(|_| {
            self.warn(NOT_CUT);
            PathData::default()
        })
    }

    // ---------- paths ----------

    /// The guide `path`: a path for each subpath with points, with the guide's own transparency `xy`,
    /// not the one the object before it set.
    #[inline(never)]
    fn guide_path(&mut self, path: &PathData, xy: Xy) {
        let subpaths = path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).count();
        if subpaths > 0 && self.take_art(subpaths, copies::anchor_count(&path.subpaths)) {
            self.set_object_xy(xy.object());
            ai_ops::guide(&mut self.body, self.to_art, path, true);
        }
    }

    /// A path's fills and strokes, with the path's transparency `xy`: one object with one fill and
    /// a plain stroke over it where it can be, else [`Self::paint_items`].
    fn shape(&mut self, n: &Node, path: &PathData, rule: FillRule, xy: Xy) {
        // A copy there is no more room for is left out before its strokes are outlined and it is cut.
        if path.is_empty() || self.cut_away(n) || (self.copied > 0 && self.path_left_out(copies::anchor_count(&path.subpaths))) {
            return;
        }
        // All its fills and strokes that don't fit count as one path of the most anchors at most.
        let refused = self.refused_anchors.saturating_add(self.max_copied_anchors);
        self.painted_shape(n, path, rule, xy);
        self.refused_anchors = self.refused_anchors.min(refused);
    }

    /// [`Self::shape`] for a path that isn't empty.
    fn painted_shape(&mut self, n: &Node, path: &PathData, rule: FillRule, xy: Xy) {
        let items = self.items(n, &path.to_bezpath());
        match self.plain_paint(&items, xy) {
            Some((fill, stroke, xy)) => self.path_object(path, rule, fill, stroke, xy),
            None => self.paint_items(path, rule, &items.iter().collect::<Vec<_>>(), xy),
        }
    }

    /// The fills and strokes `items` of a path of transparency `xy`, each with its own opacity and
    /// blending mode: a single one as one object where one transparency holds both, else a group of
    /// an object for each (in paint order), of transparency `xy`. In a group of translucent ones none
    /// knocks out those below it, also inside a knockout group: they are one object's paint.
    fn paint_items(&mut self, path: &PathData, rule: FillRule, items: &[&AppearanceItem], mut xy: Xy) {
        match items {
            [] => return,
            [one] if !translucent(one) => return self.item(path, rule, one, xy),
            [one] if xy.draws_plain() => return self.item(path, rule, one, Xy::of_item(one)),
            _ => {}
        }
        if items.len() > 1 && items.iter().any(|i| translucent(i)) {
            xy.knockout = Knockout::Off;
        }
        if self.open_group("u") {
            for i in items {
                self.item(path, rule, i, Xy::of_item(i));
            }
            self.end_group("U", xy);
        }
    }

    /// One fill or stroke of a path as an object of its own, of transparency `xy`.
    fn item(&mut self, path: &PathData, rule: FillRule, item: &AppearanceItem, xy: Xy) {
        match item {
            AppearanceItem::Fill(f) => self.fill_object(path, rule, f, xy),
            AppearanceItem::Stroke(s) if self.direct_stroke(s) => self.path_object(path, rule, None, Some(s), xy),
            AppearanceItem::Stroke(s) => {
                // In a styled path's or compound path's drawn look the stroke, brushed or not, is kept
                // by the object's art style, which is written only when the reader reads the object's
                // appearance (and its brush) back from it. A styled group's style holds no fills or
                // strokes: its members are written again after the look, and warn there.
                if !self.in_look {
                    self.warn(STROKES);
                }
                self.wrote_fixed = true;
                self.rebound();
                if self.brush_art(path, s, xy) {
                    return;
                }
                let outline = stroke::outline_region(path, rule, s);
                if self.stroke_gradient_art(path, rule, s, &outline, xy) {
                    return;
                }
                let paint = match s.path_gradient() {
                    Some(g) => {
                        self.warn(paints::GRADIENTS);
                        Paint::solid(ai_ops::average(&g.gradient))
                    }
                    None => s.paint.clone(),
                };
                let fill = FillLayer { overprint: s.overprint, blend: s.blend, ..FillLayer::new(paint) };
                self.fill_object(&outline, FillRule::NonZero, &fill, xy);
            }
        }
    }

    /// The pieces of the stroke `st` of `path`, an object at the scale of `doc`, with brush `b`. Those
    /// of a brush with art of its own are made only as far as there is room for them, with a warning past
    /// that, and `None` is given when they are left out before any is made: there is no room for the group
    /// they go in, or for the anchors of their art ([`Self::copy_in_room`]). `None` is given without a
    /// warning where the region the art is cut to has nothing left, so that none would show.
    fn brush_pieces(&mut self, doc: &Document, b: &vectorcraft_brush::Brush, path: &PathData, st: &StrokeLayer) -> Option<Vec<Node>> {
        if !b.has_art() {
            return Some(vectorcraft_brush::stroke_pieces(doc, b, &path.to_bezpath(), st));
        }
        if self.clip.as_ref().is_some_and(|c| c.subpaths.iter().all(|sp| sp.anchors.is_empty())) {
            return None;
        }
        if !self.has_room(1) {
            self.leave_out(false);
            return None;
        }
        // Art and Pattern brushes bend their art along the path.
        let whole = matches!(b.kind, vectorcraft_brush::BrushKind::Scatter(_));
        let anchors = self.copy_in_room(b.art(), whole)? > 0;
        let most = self.copies_worth_making(anchors);
        let mut left = most;
        let short = self.brush_to_copy(b);
        let art = vectorcraft_brush::stroke_pieces_within_lines(doc, short.as_deref().unwrap_or(b), &path.to_bezpath(), st, &mut left);
        if anchors {
            self.made_anchors = self.made_anchors.saturating_add(most - left);
        }
        #[cfg(test)]
        PIECES_MADE.with(|c| c.set(c.get() + art.len()));
        #[cfg(test)]
        NAMES_COPIED.with(|c| c.set(c.get() + art.iter().map(copies::long_names).sum::<usize>()));
        if left == 0 {
            // Pieces with anchors that don't fit as objects count as such when they are written.
            self.leave_out(anchors);
        }
        Some(art)
    }

    /// A brushed stroke `st` of `path` as a group of its brush's art, of transparency `xy`. False
    /// when it has no brush the document knows (or brushes nest too deep). Without room for the
    /// group ([`Self::take_objects`]), the stroke is left out. On a large canvas the art is drawn along
    /// the stroke at the document's own size, where the canvas draws it, and then scaled: a brush's art
    /// isn't proportional to the path and the weight together (random copies are seeded by the path's
    /// place, art scaled proportionately grows with both, and bristles have a least thickness).
    fn brush_art(&mut self, path: &PathData, st: &StrokeLayer, xy: Xy) -> bool {
        if self.nest >= MAX_NEST {
            return false;
        }
        let (doc, reduced) = (self.doc, self.writes_reduced_art());
        let brushes = self.brushes.take().unwrap_or_else(|| vectorcraft_brush::library(doc));
        let found = st.brush.as_deref().and_then(|name| brushes.iter().find(|b| b.name == name));
        let made = found.and_then(|b| {
            // The strokes of the other brushes are outlines made from the path, not copies of art.
            let copies = u32::from(b.has_art());
            if !reduced {
                return Some((self.brush_pieces(doc, b, path, st), copies));
            }
            let look = Appearance { items: vec![AppearanceItem::Stroke(st.clone())], ..Appearance::default() };
            let mut own = Node::path(NodeId(0), path.clone(), look);
            crate::import::scale_art(&mut own, self.canvas_scale, true);
            let (path, st) = own.path_data().zip(own.appearance.stroke())?;
            Some((self.brush_pieces(self.symbol_doc, b, path, st), copies))
        });
        self.brushes = Some(brushes);
        let Some((art, copies)) = made else { return false };
        let Some(art) = art else { return true };
        let state = self.state;
        if !self.open_group("u") {
            return true;
        }
        let marks = self.marks_of(st, &art);
        let outer = std::mem::replace(&mut self.brush_marks, marks);
        self.nest += 1;
        self.drawn += 1;
        self.copied += copies;
        for piece in art {
            if reduced {
                self.node_on_canvas(Arc::new(piece));
            } else {
                self.node(&piece);
            }
        }
        self.brush_marks = outer;
        self.copied -= copies;
        self.drawn -= 1;
        if let Some((locked, hidden)) = state {
            self.state(locked, hidden);
        }
        self.end_group("U", xy);
        self.nest -= 1;
        true
    }

    /// Fill `path` as `f` does with one paint for its pattern `def`, whose tiles aren't written, as
    /// `warning` says ([`PatternDef::stand_in_paint`]), gray for art without a color to take. For art
    /// that paints nothing the path is written without paint, which keeps its name and other settings.
    fn one_paint_pattern(&mut self, path: &PathData, rule: FillRule, f: &FillLayer, def: &PatternDef, xy: Xy, warning: &str) {
        let doc = self.doc;
        let brushes = vectorcraft_brush::BrushLookup::default();
        let found = def.stand_in_paint(false, &|st| brushes.stroke(doc, st).is_some());
        let found = found.unwrap_or_else(|| StandIn::plain(Paint::solid(Color::gray(0.5))));
        if found.paint.is_none() {
            return self.path_object(path, rule, None, None, xy);
        }
        self.warn(warning);
        // The tiles of an opaque Normal fill blend with what is below as their art does, unless the fill
        // is a group of its own.
        let blend = if xy.blend == BlendMode::Normal && xy.opacity >= 1.0 && !xy.isolate { found.blend } else { xy.blend };
        let xy = Xy { blend, opacity: opacity(xy.opacity * found.opacity), ..xy };
        self.path_object(path, rule, Some(&FillLayer { paint: found.paint, overprint: f.overprint || found.overprint, ..f.clone() }), None, xy);
    }

    /// A fill as an object of its own, of transparency `xy`: a color, a placed gradient or a
    /// pattern the data can define as the path's fill, another pattern as its tiles cut to the path,
    /// a freeform gradient as a gradient mesh clipped to it ([`Self::freeform_art`]).
    fn fill_object(&mut self, path: &PathData, rule: FillRule, f: &FillLayer, xy: Xy) {
        if !matches!(f.paint, Paint::None) && self.direct(&f.paint) {
            return self.path_object(path, rule, Some(f), None, xy);
        }
        match &f.paint {
            Paint::Gradient(g) if g.gradient.kind == GradientKind::Freeform && self.freeform_art(path, rule, g, xy) => {}
            // A gradient not placed yet: placed on the path, or its average color.
            Paint::Solid { .. } | Paint::Gradient(_) => {
                let flat = self.placed(&f.paint, path.to_bezpath().bounding_box());
                if let AppearanceItem::Fill(fill) = self.with_brush_mark(AppearanceItem::Fill(FillLayer { paint: flat, ..f.clone() })) {
                    self.path_object(path, rule, Some(&fill), None, xy);
                }
            }
            Paint::Pattern { pattern, xf } => {
                // The tiles are written in the pattern's space, which a large canvas's scale doesn't
                // change: `xf` holds it. So their art, and the symbols in it, are at their own size.
                let doc = self.symbol_doc;
                let Some(def) = doc.pattern(pattern) else {
                    self.warn(PATTERNS);
                    let flat = FillLayer { paint: Paint::solid(Color::gray(0.5)), ..f.clone() };
                    return self.path_object(path, rule, Some(&flat), None, xy);
                };
                if def.nests_too_deep(*xf, self.pattern_depth) || self.nest >= MAX_NEST {
                    return self.one_paint_pattern(path, rule, f, def, xy, PATTERN_NESTED);
                }
                self.warn(PATTERNS);
                let area = path.to_bezpath().bounding_box();
                let offsets = def.offsets_covering(xf.inverse().transform_rect_bbox(area));
                if offsets.is_empty() && !def.art.is_empty() {
                    if def.exceeds_tile_limit(*xf, area) {
                        self.one_paint_pattern(path, rule, f, def, xy, PATTERN_TILES);
                    }
                    return;
                }
                let page_doc = std::mem::replace(&mut self.doc, doc);
                let anchors = self.copy_in_room(def.art.iter().map(|a| &**a), true);
                let fit = anchors.is_some() && self.tiles_fit(def, offsets.len());
                self.doc = page_doc;
                let Some(anchors) = anchors else { return };
                if !fit {
                    return self.one_paint_pattern(path, rule, f, def, xy, PATTERN_DETAIL);
                }
                let state = self.state;
                if !self.open_group("u") {
                    return;
                }
                self.wrote_pattern = true;
                self.rebound();
                let outer = self.clip.clone();
                let region = self.cut(path, rule);
                let shown = std::mem::take(&mut self.shown);
                // Draw each tile in the space its art is stored in, as the canvas does: the patterns
                // in that art, and in the symbol, brush and live art it draws, are placed there.
                // Strokes are outlined and clipped there before the pattern's affine applies. Moving
                // just their centerlines first kept 2pt strokes at 2pt under a 20% pattern scale;
                // scaling by one mean factor would still distort nonuniform/sheared patterns.
                let art = self.printed_tile(f, def);
                let marks = std::mem::take(&mut self.brush_marks);
                let spaces = (self.to_art, self.grad_space, self.canvas, self.instance_space);
                self.nest += 1;
                self.pattern_depth += 1;
                self.drawn += 1;
                self.copied += 1;
                let pattern_mask_art = std::mem::replace(&mut self.pattern_mask_art, true);
                self.warn_tile_copy(pattern);
                let page_doc = std::mem::replace(&mut self.doc, doc);
                // The region in the pattern's space, where the offsets are.
                let mut clip = region.clone();
                clip.transform(xf.inverse());
                self.clip = Some(clip.clone());
                let flat = std::mem::replace(&mut self.flat_gradients, true);
                // Each tile is made when it is written, and none once there is no more room for its
                // anchors. Tiles without anchors stop once more of them in a row have been left out whole
                // at the object limit than there is room for objects. Once many anchors are made, the
                // tiles the shape cuts away whole are passed over.
                let mut reach = None;
                let mut short = 0;
                let mut parts = self.tile_clips(def, &clip, &offsets);
                for (i, o) in offsets.iter().copied().enumerate() {
                    if self.made_many()
                        && let Some((region, tile)) = reach.get_or_insert_with(|| {
                            self.clip = Some(clip.clone());
                            self.tile_reach(def)
                        })
                        && !region.meets(*tile + (o - def.tile.origin().to_vec2()))
                    {
                        continue;
                    }
                    if self.copy_left_out(def.art.iter().map(|a| &**a), true) {
                        break;
                    }
                    #[cfg(test)]
                    TILES_MADE.with(|c| c.set(c.get() + 1));
                    let (objects, left_out) = (self.objects, self.left_out_objects());
                    let m = *xf * def.instance_xf(o);
                    let inverse = m.inverse();
                    self.to_art = spaces.0 * m;
                    self.grad_space = spaces.1 * m;
                    self.canvas = spaces.2 * m;
                    self.instance_space = spaces.3 * m;
                    self.clip = Some(copies::tile_clip(&mut parts, i, (def, o), (&region, inverse)));
                    self.shown = shown.iter().map(|p| inverse * p).collect();
                    for n in &art {
                        self.node(n);
                    }
                    if self.objects > objects {
                        short = 0;
                    } else if anchors == 0 && self.left_out_objects() > left_out {
                        short += 1;
                        if short > self.object_room() {
                            break;
                        }
                    }
                }
                self.flat_gradients = flat;
                self.doc = page_doc;
                self.pattern_mask_art = pattern_mask_art;
                self.brush_marks = marks;
                self.pattern_depth -= 1;
                self.copied -= 1;
                self.drawn -= 1;
                if let Some((locked, hidden)) = state {
                    self.state(locked, hidden);
                }
                self.end_group("U", xy);
                self.nest -= 1;
                self.clip = outer;
                self.shown = shown;
                (self.to_art, self.grad_space, self.canvas, self.instance_space) = spaces;
            }
            Paint::None => {}
        }
    }

    /// Whether the data has room for `count` tiles of `def` written one by one ([`TileWork::reserve`]).
    /// They are cut to the shape they fill, so their type and strokes are written as outlines. The
    /// strokes in opacity masks, which may be written as lines, count as outlines too.
    fn tiles_fit(&mut self, def: &PatternDef, count: usize) -> bool {
        let writer = TileWriter {
            hidden: true,
            masks: true,
            disabled_masks: true,
            type_outlines: true,
            inline_depth: MAX_NEST,
            clear: true,
            guides: true,
            stroke_outlines: true,
            ..TileWriter::default()
        };
        let doc = self.doc;
        let brushes = self.brushes.get_or_insert_with(|| vectorcraft_brush::library(doc));
        let mut art = |path: Option<&BezPath>, st: &StrokeLayer, left: &mut usize| {
            let (name, path) = (st.brush.as_deref()?, path?);
            let brush = brushes.iter().find(|b| b.name == name)?;
            Some(vectorcraft_brush::stroke_pieces_within(doc, brush, path, st, left))
        };
        self.tile_work.reserve(doc, def, count, writer, &mut art)
    }

    /// A path object of transparency `xy` painted with `fill` (a color) and `stroke` (a plain line
    /// of a color) over it; several subpaths make a compound path. Where the art is cut to a
    /// clipping path, the fill is the path's region cut to it and the stroke its outline cut to it,
    /// filled.
    fn path_object(&mut self, path: &PathData, rule: FillRule, fill: Option<&FillLayer>, stroke: Option<&StrokeLayer>, xy: Xy) {
        if self.clip.is_none() {
            return self.plain_object(path, rule, fill, stroke, xy.object());
        }
        let both = fill.is_some() && stroke.is_some();
        let own = if both { Xy::OPAQUE } else { xy.object() };
        if both && !self.open_group("u") {
            return;
        }
        if fill.is_some() || stroke.is_none() {
            let region = self.cut(path, rule);
            self.plain_object(&region, FillRule::NonZero, fill, None, own);
        }
        if let Some(s) = stroke {
            self.wrote_fixed = true;
            let outline = stroke::outline_region(path, rule, s);
            let region = self.cut(&outline, FillRule::NonZero);
            let fill = FillLayer { overprint: s.overprint, ..FillLayer::new(s.paint.clone()) };
            self.plain_object(&region, FillRule::NonZero, Some(&fill), None, own);
        }
        if both {
            self.end_group("U", xy);
        }
    }

    /// The paint of a path of transparency `xy` filled by `rule`: its fill color and `O`, its stroke
    /// color and `R`, `Xy`, the line style, `XR`. Without paint, `XR` comes first: an `Xy` right
    /// after a compound path or a text object would be theirs.
    fn paint_state(&mut self, fill: Option<&FillLayer>, stroke: Option<&StrokeLayer>, xy: Xy, rule: FillRule) {
        let rule = if rule == FillRule::EvenOdd { "1 XR" } else { "0 XR" };
        if let Some(f) = fill {
            self.color(&f.paint, false);
            self.line(if f.overprint { "1 O" } else { "0 O" });
        }
        if let Some(s) = stroke {
            self.color(&s.paint, true);
            self.line(if s.overprint { "1 R" } else { "0 R" });
        }
        if fill.is_none() && stroke.is_none() {
            self.line(rule);
            return self.set_xy(xy);
        }
        self.set_xy(xy);
        if let Some(s) = stroke {
            ai_ops::line_style(&mut self.body, s);
        }
        self.line(rule);
    }

    /// [`Self::path_object`] without cutting: the paint ([`Self::paint_state`]), each subpath's
    /// points and painting operator (`*u` … `*U` around several).
    fn plain_object(&mut self, path: &PathData, rule: FillRule, fill: Option<&FillLayer>, stroke: Option<&StrokeLayer>, xy: Xy) {
        let subpaths: Vec<&SubPath> = path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).collect();
        if subpaths.is_empty() {
            return;
        }
        let anchors = copies::anchor_count(subpaths.iter().copied()).saturating_add(self.look_text(fill, stroke));
        if !self.take_art(object_count(subpaths.len()), anchors) {
            return;
        }
        self.paint_state(fill, stroke, xy, rule);
        let op = paint_op(fill.is_some(), stroke.is_some());
        let several = subpaths.len() > 1;
        if several {
            self.line("*u");
        }
        // A gradient's instance paints the last subpath; the compound path takes its paint.
        let last = subpaths.len().saturating_sub(1);
        let outline = path.to_bezpath();
        for (i, sp) in subpaths.into_iter().enumerate() {
            ai_ops::subpath(&mut self.body, self.to_art, sp);
            let gradients = if i == last { (gradient(fill.map(|f| &f.paint)), gradient(stroke.map(|s| &s.paint))) } else { (None, None) };
            self.painted(op, sp.closed, gradients, stroke.is_some(), false, &outline);
        }
        if several {
            self.line("*U");
        }
    }

    // ---------- type ----------

    /// The thread that text frame `id` is in (its frames in order), if it is in one.
    fn thread_of(&mut self, id: NodeId) -> Option<&'a Vec<NodeId>> {
        let threads = &self.doc.text_threads;
        let frames = self.threaded_frames.get_or_insert_with(|| {
            let mut frames = HashMap::new();
            for (i, thread) in threads.iter().enumerate() {
                for id in thread {
                    frames.entry(*id).or_insert(i);
                }
            }
            frames
        });
        threads.get(*frames.get(&id)?)
    }

    /// Reports story options dropped for space and out-of-range weights on type without strokes.
    pub(super) fn lost_type_options(&mut self) {
        if self.texts.options_dropped() || self.texts.lost_unpainted_weight() {
            self.warn(texts::TYPE_ATTRIBUTES);
        }
    }

    /// Type `n`: a text object stub naming its story in the text document ([`texts`]) when the
    /// text document can hold it, on the layers (in a group written with an art style too), in the
    /// opacity masks of their objects, in a pattern's tile or the masks there, in a symbol's definition,
    /// in an envelope's contents or in a live blend's key objects, outside envelopes and opacity masks in
    /// symbols' art, opacity masks in envelopes' art, the tiles of a large canvas's patterns and of
    /// patterns that an envelope distorts, and art cut to a clipping object; else its outlines
    /// ([`Self::outlined_text`]). So is type on the layers whose hidden fills or strokes no art style
    /// held ([`texts::hides_paint`]): with its warning they aren't lost unsaid. In a group written with
    /// an art style, nothing is written instead of outlines: the group is written again without the style
    /// ([`Self::member_lost`]). A frame of
    /// threaded area type names the story of its thread, which its first frame holds
    /// ([`Self::placed_in_thread`]); one with an art style is written by [`Self::with_style`]. In a
    /// drawn look, type is its outlines: the type itself follows the look ([`Self::styled_object`]).
    /// Type whose characters' stroke is a stroke of the object's own ([`Self::has_own_stroke`]) is written
    /// with that stroke on its characters when it has no art style.
    fn text(&mut self, n: &Node, xy: Xy) {
        if self.in_look {
            return self.outlined_text(n, xy);
        }
        // Without an art style for the stroke of its characters, the type keeps it on them.
        let on_characters = self.on_characters(n);
        let n = on_characters.as_ref().unwrap_or(n);
        let NodeKind::Text(t) = &n.kind else { return };
        // Dynamic Text is written as the sizes its layout draws the type at, and area type's as its
        // word spacing too (the text document's `block_spaced`). It is laid out below, once it is known
        // that the text document can hold it but for those sizes, and that there is room for it.
        let unfitted = texts::before_fitting(t);
        let contents = self.contents_level.filter(|contents| contents.level == (self.hidden, self.nest));
        // The reader fills the type of the masks on the layers' objects, each text object a story of
        // its own. It leaves out a symbol whose masks hold type, and compares an envelope with its
        // drawn art before the type in the masks of its contents is made: with outlines there, the
        // envelope is written as its art ([`Self::envelope`]).
        let in_mask = self.mask_level.is_some_and(|(hidden, _)| hidden == self.hidden)
            && !self.in_symbol
            && self.defining.is_empty()
            && self.contents_level.is_none();
        // It also fills the type of a pattern's tile, that of the masks there included, in the tile's
        // own space, which a large canvas's scale leaves as it is.
        let in_tile = self.tile_level.is_some_and(|tile| tile == self.hidden || self.mask_level.is_some_and(|(hidden, _)| hidden == self.hidden))
            && !self.in_symbol
            && self.texts.canvas_scale == 1.0
            && !self.defining.last().is_some_and(|pattern| self.distorted_patterns.contains(pattern));
        // Each text object in a symbol or a tile is a story of its own.
        let thread = if self.in_symbol || in_tile { None } else { self.thread_of(n.id) };
        let apart = in_mask || in_tile;
        // A tile's art may hold an object with the id of a wrap object on the layers. Drawn art, such as
        // an instance written as its symbol's art, has no wrap options.
        let wrap_held = !in_tile && self.drawn == 0 && self.wraps_held.contains(&n.id);
        // Type that can't be a stub is written as its outlines, which count their own objects. The
        // reader doesn't open a symbol whose art holds an envelope of type: such type is written as
        // its outlines, which writes the envelope as its art.
        let at_group = self.at_group();
        let blend_key = self.blend_level == Some((self.hidden, self.nest));
        let on_layers = at_group || (self.hidden == 0 && self.nest == 0 && !self.in_symbol && !self.in_graph);
        let paint_lost = on_layers && thread.is_none() && texts::hides_paint(n);
        if (self.hidden > 0 && contents.is_none() && !at_group && !blend_key && !(apart && thread.is_none()))
            || paint_lost
            || self.clip.is_some()
            || (self.in_symbol && contents.is_some())
            || (thread.is_none() && !(texts::holds(n, &unfitted, wrap_held) && self.texts.has_room(t)))
        {
            if at_group {
                self.member_lost = true;
                return;
            }
            self.outlined += 1;
            return self.outlined_text(n, xy);
        }
        // The stub's objects ([`texts::stub_objects`], [`Self::take_objects`]), and the copy the
        // reader reads of it in an envelope's dictionary; without room for them, or in a copy of art
        // for its text, the type is left out before Dynamic Text lays it out and before its story goes
        // into the text document. The sizes Dynamic Text sets change neither count.
        let stub = texts::stub_objects(t) + usize::from(contents.is_some_and(|contents| contents.copied));
        let copied_anchors = self.copied_anchors;
        if !self.take_art(stub, texts::stub_anchors(t).saturating_add(vectorcraft_brush::type_size(t))) {
            return;
        }
        let copied_anchors = self.copied_anchors - copied_anchors;
        #[cfg(test)]
        TYPE_FITTED.with(|c| c.set(c.get() + usize::from(t.dynamic_text)));
        let fitted = t.dynamic_text.then(|| vectorcraft_text::drawn(t));
        let t = fitted.as_deref().unwrap_or(&**t);
        if fitted.is_some() && thread.is_none() && !texts::holds(n, t, wrap_held) {
            // The text document can't hold the sizes it is drawn at: the outlines count their own objects.
            self.objects -= stub;
            self.painted -= stub;
            self.copied_anchors -= copied_anchors;
            if at_group {
                self.member_lost = true;
                return;
            }
            self.outlined += 1;
            return self.outlined_text(n, xy);
        }
        // The art styles that hold the swatch links of its colors, its patterns and its gradients, those
        // of a whole thread with the first of its frames written ([`Self::plan_thread`]). Type with a
        // pattern or gradient that no style holds is written as its outlines ([`Self::held_texts`]), and
        // so is such type in a pattern's tile: a style places its paint in the document, which a tile
        // isn't drawn in.
        let paint_bytes = self.texts.paint_bytes;
        let placed = if let Some(thread) = thread {
            self.placed_in_thread(thread, n.id)
        } else if in_tile && texts::placed_paints(t) {
            None
        } else if let Some(own) = self.held_texts(&[t]).and_then(|held| held.into_iter().next()) {
            if apart {
                // Type whose attributes the text document can't all hold (a painted frame, say) would
                // change what its mask shows or its tile draws. The canvas's space turned y up about art
                // space's origin is a pattern's space as written.
                let canvas = if in_tile { Affine::translate(self.canvas_origin) } else { self.canvas };
                self.texts.add_whole(&own, canvas).map(|story| ((story, 0), false))
            } else {
                self.texts.add(&own, self.canvas).map(|story| ((story, 0), self.texts.take_lost() || self.texts.loses(&own)))
            }
        } else {
            None
        };
        let Some(((story, frame), lost)) = placed else {
            // The text document can't hold it: the outlines count their own objects, and leave the
            // room for the paints of type to other type.
            self.texts.paint_bytes = paint_bytes;
            self.objects -= stub;
            self.painted -= stub;
            self.copied_anchors -= copied_anchors;
            if at_group {
                self.member_lost = true;
                return;
            }
            self.outlined += 1;
            return self.outlined_text(n, xy);
        };
        self.typed = true;
        self.wrapped_typed |= !t.wrap.is_empty();
        if lost {
            self.warn(texts::TYPE_ATTRIBUTES);
        }
        if fitted.is_some() {
            self.warn(DYNAMIC_TEXT);
        }
        // The stub takes the transparency set before it, as a path does. Its isolation and knockout
        // are read only from a state block after it, as a group's are.
        self.set_object_xy(xy.object());
        texts::stub(&mut self.body, story, frame, t, self.to_art, self.version.holds(15));
        if xy.isolate || xy.knockout != Knockout::Neutral {
            self.state_block(xy);
        }
    }

    /// Type `n` as a group of what Type › Create Outlines makes of it
    /// ([`vectorcraft_effects::outline_text_to_paint`]): each run's glyphs with their underline and
    /// strikethrough, its color glyphs, and the object's own fills and strokes; then its inline
    /// graphics as their symbols' art where the layout places them, as the PDF page draws them;
    /// last, with text wrap options, the rectangle of its bounds ([`Self::wrap_bounds`]). The group
    /// has the type's transparency `xy`. In a copy of art, type whose glyphs and inline graphics
    /// don't all fit the limit on its anchors is left out whole, before it is laid out where that is known
    /// ([`Self::outlines_left_out`]), and type cut away whole is passed over.
    fn outlined_text(&mut self, n: &Node, xy: Xy) {
        if self.copied > 0 && (self.cut_away(n) || self.outlines_left_out(n)) {
            return;
        }
        let (written, missing, refused) = (self.copy_start(), self.missing_anchors, self.refused_anchors);
        if !self.open_group("u") {
            return;
        }
        self.rebound();
        if !self.in_look {
            self.warn(TYPE);
            // The outlines keep the sizes Dynamic Text draws the type at, but not the setting.
            if matches!(&n.kind, NodeKind::Text(t) if t.dynamic_text) {
                self.warn(DYNAMIC_TEXT);
            }
        }
        // An inline graphic is as tall as its symbol's art with its strokes, which only the symbols at
        // their own size give: a large canvas's reduced symbols have full-size paths and thin strokes.
        let doc = self.symbol_doc;
        let resolved = match &n.kind {
            NodeKind::Text(t) => Some(doc.inline_resolved(t).into_owned()),
            _ => None,
        };
        let node = match &resolved {
            Some(t) => Node { kind: NodeKind::Text(Box::new(t.clone())), ..n.clone() },
            None => n.clone(),
        };
        let state = self.state;
        #[cfg(test)]
        TYPE_OUTLINED.with(|c| c.set(c.get() + 1));
        let outlined = vectorcraft_effects::outline_text_to_paint(&node);
        let pieces = outlined.as_ref().and_then(|o| o.children()).map(Vec::as_slice).unwrap_or_default();
        // The inline graphics go under the object's fills and strokes above the Characters row, as the
        // PDF page draws them.
        let (under, over) = pieces.split_at(pieces.len() - Self::pieces_above(&node, pieces));
        let anchors = self.outlines_made(pieces);
        let mut whole = self.glyphs(under);
        if let Some(t) = resolved.as_ref().filter(|_| whole && self.nest < MAX_NEST && !self.cut_away(n)) {
            let layout = vectorcraft_text::laid_out(t);
            for ig in &layout.inlines {
                let Some(art) = t.runs.get(ig.run).and_then(|r| r.inline.as_ref()) else { continue };
                let (from, xf, full) = self.symbol_placement(&art.symbol, t.xf * ig.xf);
                let Some(sym) = from.symbols.iter().find(|x| x.name == art.symbol) else { continue };
                // Strokes scale with the type, as on the canvas. Those of a large canvas's reduced art
                // are at its scale already, so they take the scale that `xf` has besides it.
                let mut placement = doc.inline_placement(&art.symbol, xf);
                if !full && self.writes_reduced_art() {
                    placement.stroke_scale *= self.canvas_scale;
                }
                // Effects that change its shape are applied where the type puts the graphic.
                let live = self.live_shaped_art(&art.symbol, placement.xf);
                if self.copy_left_out([&**live.unwrap_or(&sym.art)], true) {
                    // Type in a copy goes with a graphic there is no room for, not with one that shows nothing.
                    whole = self.copied == 0 || self.missing_anchors == missing;
                    if whole {
                        continue;
                    }
                    break;
                }
                // The limit on symbol art leaves out the graphic alone, as it does a symbol instance.
                let source = live.map_or((&sym.art, false), |live| (live, true));
                let Some(mut art_node) = self.placed_inline_art(&art.symbol, source, full, |art| placement.place(art)) else { continue };
                self.warn(LIVE);
                (art_node.visible, art_node.locked, art_node.name) = (true, false, None);
                self.nest += 1;
                self.drawn += 1;
                self.warn_symbol_copy(&art.symbol);
                let kept = self.placed_symbol_art(Arc::new(art_node), StyledMap::new(), full, false);
                self.drawn -= 1;
                self.nest -= 1;
                if !kept && self.copied > 0 {
                    whole = false;
                    break;
                }
            }
        }
        whole = whole && self.glyphs(over);
        if !whole {
            // The stories of its inline graphics' type go with it.
            self.take_out(written);
            self.refuse_outlines(refused, anchors);
            return;
        }
        // Type wraps by its bounds.
        self.wrap_moved = self.wrap_on_bounds(n, state);
        if let Some((locked, hidden)) = state {
            self.state(locked, hidden);
        }
        self.end_group("U", xy);
    }

    /// How many of `pieces`, the outlines of type `n`, draw its fills and strokes above the Characters
    /// row: the last ones, when the type has letters.
    fn pieces_above(n: &Node, pieces: &[Arc<Node>]) -> usize {
        // The first piece of type with a painted frame or path is that one.
        let framed = matches!(&n.kind, NodeKind::Text(t) if t.type_path_appearance().is_some());
        let letters = pieces.get(usize::from(framed)..).unwrap_or_default();
        vectorcraft_effects::pieces_of_rows(letters, n.appearance.split_contents().1)
    }

    /// An unpainted closed rectangle at the geometric bounds of type, a symbol instance or a live
    /// object `n`, the region its text wraps around ([`vectorcraft_doc::text::resolve_wrap`]), with
    /// `n`'s lock and hidden state and text wrap options `w` in its dictionary. Nothing
    /// when `n` has no finite bounds, or without room for it ([`Self::take_objects`]).
    fn wrap_bounds(&mut self, n: &Node, w: TextWrap) {
        let Some(b) = finite_bounds(n) else { return };
        self.state(n.locked, !n.visible);
        let objects = self.objects;
        self.plain_object(&shapes::rectangle(b), FillRule::NonZero, None, None, Xy::PLAIN);
        if self.objects == objects {
            return;
        }
        self.body.push_str("%_/ArtDictionary :\n");
        self.text_wrap(w);
        self.body.push_str("%_;\n%_\n");
    }

    // ---------- color ----------

    /// Set the fill (or with `stroke`, the stroke) to paint `p`: a spot or global swatch by its
    /// name, Registration, the color itself, or a pattern ([`Self::pattern_paint`]). A gradient sets
    /// nothing: its instance paints ([`Self::painted`]).
    fn color(&mut self, p: &Paint, stroke: bool) {
        let (color, swatch, tint) = match p {
            Paint::Solid { color, swatch, tint } => (color, swatch, tint),
            Paint::Pattern { pattern, xf } => return self.pattern_paint(pattern, *xf, stroke),
            Paint::Gradient(_) => return,
            Paint::None => return self.plain_color(Color::gray(1.0), stroke),
        };
        if swatch.as_deref() == Some(REGISTRATION) {
            let mut s = String::from("1 1 1 1 ");
            s.push_str(&ps::bytes(REGISTRATION.as_bytes()));
            s.push(' ');
            ps::push_num(&mut s, f64::from(1.0 - unit(*tint)));
            s.push_str(if stroke { " XS" } else { " Xs" });
            return self.line(&s);
        }
        if let Some(name) = swatch
            && let Some((full, spot)) = ai_ops::full_color(self.doc, name)
        {
            let mut s = String::new();
            let rgb = ai_ops::rgb_ink(self.doc, name).filter(|_| ai_ops::given_in_rgb(*color, *tint));
            self.named(&mut s, name, (full, spot), rgb, *tint, stroke);
            return self.body.push_str(&s);
        }
        self.plain_color(*color, stroke);
    }

    /// A color that names no swatch, in the document's color model ([`ai_ops::in_mode`]): `g`
    /// (gray), `k` (CMYK, and any color but gray in a CMYK document), else `c m y k r g b Xa` (RGB,
    /// and Lab as RGB, in the working RGB space), with its CMYK equivalent (an RGB color's from its
    /// values as written, a Lab color's from its Lab values).
    fn plain_color(&mut self, color: Color, stroke: bool) {
        let s = &mut self.body;
        let op = |fill: &'static str, line: &'static str| if stroke { line } else { fill };
        match ai_ops::in_mode(color, self.doc.color_mode) {
            // Gray is ink coverage; the format's gray is lightness.
            Color::Gray { k } => {
                ps::push_num(s, f64::from(1.0 - unit(k)));
                let _ = writeln!(s, " {}", op("g", "G"));
            }
            Color::Cmyk { c, m, y, k } => {
                ps::push_nums(s, &[c, m, y, k].map(|v| f64::from(unit(v))));
                let _ = writeln!(s, "{}", op("k", "K"));
            }
            Color::Rgb { .. } | Color::Lab { .. } => {
                let source = if matches!(color, Color::Rgb { .. }) { ai_ops::as_written(color) } else { color };
                let cmyk = self.cms.to_cmyk(&source, self.cms.settings().intent).map(unit);
                ps::push_nums(s, &cmyk.map(f64::from));
                ps::push_nums(s, &ai_ops::rgb_values(color).map(f64::from));
                let _ = writeln!(s, "{}", op("Xa", "XA"));
            }
        }
    }

    /// A spot (`spot`) or global process color `name` of full color `full` at `tint`, written to
    /// `s`: its CMYK equivalent (from its RGB or Lab values as written), its RGB or Lab values
    /// (clamped as [`ai_ops::as_written`] clamps them), the name, how much lighter than the full
    /// color, and for any but a CMYK spot color (`x`) the model (0 CMYK, 1 RGB, 2 Lab) before `Xx`
    /// (spot) or `Xk` (global process). A CMYK spot color with `rgb`, the RGB color its tints are mixed
    /// from ([`ai_ops::rgb_ink`]), has those RGB values beside its CMYK ones, as an RGB spot color does.
    /// Below 100%, the CMYK values of an RGB-defined spot show its RGB tint.
    fn named(&self, s: &mut String, name: &str, (full, spot): (Color, bool), rgb: Option<Color>, tint: f32, stroke: bool) {
        let full = ai_ops::as_written(full);
        let shown = match rgb.unwrap_or(full) {
            rgb @ Color::Rgb { .. } if spot && tint < 1.0 => rgb.tinted(tint),
            _ => self.doc.linked_color(full, spot),
        };
        let cmyk = self.cms.to_cmyk(&shown, self.cms.settings().intent).map(unit);
        ps::push_nums(s, &cmyk.map(f64::from));
        let model = match rgb.unwrap_or(full) {
            Color::Rgb { r, g, b } => {
                ps::push_nums(s, &[r, g, b].map(|v| f64::from(unit(v))));
                Some(1)
            }
            Color::Lab { l, a, b } => {
                ps::push_nums(s, &[f64::from(l), f64::from(a), f64::from(b)]);
                Some(2)
            }
            _ if spot => None,
            _ => Some(0),
        };
        s.push_str(&ps::bytes(name.as_bytes()));
        s.push(' ');
        ps::push_num(s, f64::from(1.0 - unit(tint)));
        let op = match (model, spot) {
            (None, _) => "x",
            (Some(_), true) => "Xx",
            (Some(_), false) => "Xk",
        };
        if let Some(m) = model {
            let _ = write!(s, " {m}");
        }
        let op = if stroke { op.to_ascii_uppercase() } else { op.to_string() };
        let _ = writeln!(s, " {op}");
    }

    // ---------- swatches ----------

    /// The swatches: `%AI5_BeginPalette`, `0 0 Pb`, the Registration swatch, each color swatch's color and `(name) Pc`
    /// (the ungrouped ones first, then each color group's after `0 (name) count Pg`), `PB`,
    /// `%AI5_EndPalette`.
    pub(super) fn palette(&mut self, s: &mut String) {
        self.in_palette = true;
        s.push_str("%AI5_BeginPalette\n0 0 Pb\n");
        self.registration_cell(s);
        let doc = self.doc;
        for sw in doc.swatches.iter() {
            self.swatch(s, sw);
        }
        for g in doc.swatch_groups.iter() {
            let mut cells = String::new();
            let count = g.swatches.iter().filter(|sw| self.swatch(&mut cells, sw)).count();
            let _ = writeln!(s, "0 {} {count} Pg", ps::bytes(g.name.as_bytes()));
            s.push_str(&cells);
        }
        s.push_str("PB\n%AI5_EndPalette\n");
        self.in_palette = false;
    }

    /// The Registration swatch, which every palette in the files users sent starts with: in a
    /// CMYK document `1 1 1 1 ([Registration]) 0 Xs`, in an RGB one black's CMYK equivalent,
    /// `0 0 0 ([Registration]) 0 1 Xz`; then `([Registration]) Pc`.
    fn registration_cell(&self, s: &mut String) {
        let name = ps::bytes(REGISTRATION.as_bytes());
        if self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk {
            let _ = writeln!(s, "1 1 1 1 {name} 0 Xs");
        } else {
            let black = Color::rgb(0.0, 0.0, 0.0);
            let cmyk = self.cms.to_cmyk(&black, self.cms.settings().intent).map(unit);
            ps::push_nums(s, &cmyk.map(f64::from));
            let _ = writeln!(s, "0 0 0 {name} 0 1 Xz");
        }
        let _ = writeln!(s, "{name} Pc");
    }

    /// One swatch of the palette: a color swatch's color, a gradient swatch's or pattern swatch's
    /// paint ([`Self::swatch_paint`]), then `(name) Pc`. False when it isn't written: Registration
    /// (written first), the None swatch, and paint the data can't hold (with a warning).
    fn swatch(&mut self, s: &mut String, sw: &Swatch) -> bool {
        if sw.name == REGISTRATION || matches!(sw.paint, Paint::None) {
            return false;
        }
        match &sw.paint {
            Paint::Solid { color, swatch, .. } => {
                if swatch.is_none() && (sw.global || sw.spot) {
                    self.named(s, &sw.name, (*color, sw.spot), ai_ops::rgb_ink(self.doc, &sw.name), 1.0, false);
                } else {
                    let body = std::mem::take(&mut self.body);
                    self.plain_color(*color, false);
                    s.push_str(&std::mem::replace(&mut self.body, body));
                }
            }
            _ if self.swatch_paint(s, sw) => {}
            _ => {
                self.warn(SWATCHES);
                return false;
            }
        }
        let _ = writeln!(s, "{} Pc", ps::bytes(sw.name.as_bytes()));
        true
    }

    /// The spot color swatches, with their full colors' CMYK equivalents (as the palette writes
    /// them), for the header: those of [`vectorcraft_doc::ink_names::ink_names`], in its order. Tints
    /// of other swatches are among them, as a page writes each as an ink of its own.
    pub(super) fn spot_swatches(&self) -> Vec<(String, [f32; 4])> {
        let intent = self.cms.settings().intent;
        self.doc
            .swatches_iter()
            .filter(|sw| sw.spot)
            .filter_map(|sw| {
                let color = ai_ops::as_written(sw.paint.color()?);
                Some((sw.name.clone(), self.cms.to_cmyk(&self.doc.linked_color(color, true), intent).map(unit)))
            })
            .collect()
    }
}

/// Can `l`, the first member of the top-level group `n`, be written as a layer with the transparency
/// and the opacity mask of `n` that holds the group's other members, `added`, too? It is the layer in
/// the group its Crop Marks make ([`vectorcraft_effects::crop_marks_art`]): the group has no clipping
/// or knockout settings, and the layer is shown and has no other transparency and no opacity mask.
fn takes_group_look(n: &Node, l: &Node, added: &[Arc<Node>]) -> bool {
    let group = Xy::of(n);
    let own = Xy { knockout: Knockout::Neutral, shape: false, ..Xy::of(l) };
    l.is_layer()
        && l.visible
        && !added.iter().any(|c| c.is_layer())
        && !n.clips()
        && (group.knockout, group.shape) == (Knockout::Neutral, false)
        && own == Xy::PLAIN
        && l.extras().mask.is_none()
}

/// The patterns that the contents of an envelope in `doc` are painted with, those of what they place
/// included ([`walk_placed`]), where the envelope distorts pattern fills. Those of inline graphics and
/// painted frames in type aren't: such type is written as outlines, and an envelope of it isn't live.
pub(super) fn distorted_patterns(doc: &Document) -> HashSet<String> {
    let (mut contents, mut seen): (Vec<&Node>, _) = (vec![], HashSet::new());
    for art in doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art)) {
        walk_with_masks_once(art, &mut seen, &mut |n| {
            if let NodeKind::Envelope { content, options, .. } = &n.kind
                && options.patterns()
            {
                contents.extend(content.iter().map(|c| &**c));
            }
        });
    }
    painted_patterns(doc, contents, false)
}

/// The patterns that the objects of `art` are painted with ([`walk_placed`]).
fn painted_patterns(doc: &Document, art: Vec<&Node>, in_type: bool) -> HashSet<String> {
    use vectorcraft_doc::swatches::{node_paints, override_paints};
    let mut patterns = HashSet::new();
    walk_placed(doc, art, in_type, &mut |n| {
        patterns.extend(node_paints(n).chain(override_paints(n)).filter_map(|p| match p {
            Paint::Pattern { pattern, .. } => Some(pattern.clone()),
            _ => None,
        }));
    });
    patterns
}

/// Visit the objects of `art`, those in opacity masks included, then once each those of the symbols
/// placed there, of the brushes that strokes there name and of the documents placed there. With
/// `in_type`, those of the inline graphics in type and of the brushes on its frames and paths too. The art
/// of an opacity mask that objects share is visited once, in each placed document too.
pub(crate) fn walk_placed(doc: &Document, art: Vec<&Node>, in_type: bool, f: &mut dyn FnMut(&Node)) {
    let brushes = vectorcraft_brush::library(doc);
    let (mut placed, mut brushed, mut files) = (HashSet::new(), HashSet::new(), HashSet::new());
    let mut art: Vec<Cow<'_, Node>> = art.into_iter().map(Cow::Borrowed).collect();
    let mut seen = HashSet::new();
    while let Some(root) = art.pop() {
        // The art of a placed document is in memory for its own visit only.
        let mut own = HashSet::new();
        let seen = if matches!(root, Cow::Owned(_)) { &mut own } else { &mut seen };
        walk_with_masks_once(&root, seen, &mut |n| {
            f(n);
            let mut place = |symbol: &str| {
                if placed.insert(symbol.to_string()) {
                    art.extend(doc.symbols.iter().filter(|s| s.name == symbol).map(|s| Cow::Borrowed(&*s.art)));
                }
            };
            let mut frame = None;
            match &n.kind {
                NodeKind::SymbolInstance { symbol, .. } => place(symbol),
                NodeKind::Text(t) if in_type => {
                    t.runs.iter().filter_map(|r| r.inline.as_ref()).for_each(|i| place(&i.symbol));
                    frame = t.type_path_paint.as_deref();
                }
                NodeKind::PlacedDocument(p) if files.insert(p.key.clone()) => {
                    art.extend(p.art_in(n, Some(doc)).into_iter().map(Cow::Owned));
                }
                _ => {}
            }
            for item in n.appearance.items.iter().chain(frame.into_iter().flat_map(|a| &a.items)) {
                if let AppearanceItem::Stroke(s) = item
                    && s.visible
                    && let Some(b) = s.brush.as_deref().and_then(|name| brushes.iter().find(|b| b.name == name))
                    && brushed.insert(b.name.as_str())
                {
                    art.extend(b.art().into_iter().map(Cow::Borrowed));
                }
            }
        });
    }
}

/// Is `art`, an object in it or one in its opacity masks type, or a placed document, whose art may hold
/// type?
fn holds_text(art: &Node) -> bool {
    let mut found = false;
    walk_with_masks_once(art, &mut HashSet::new(), &mut |n| found |= matches!(n.kind, NodeKind::Text(_) | NodeKind::PlacedDocument(_)));
    found
}

/// `n`'s geometric bounds, when they are finite.
fn finite_bounds(n: &Node) -> Option<craft_geom::Rect> {
    n.geometric_bounds().filter(|b| [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite()))
}

/// The gradient of paint `p`, when it has one.
fn gradient(p: Option<&Paint>) -> Option<&vectorcraft_color::GradientPaint> {
    match p {
        Some(Paint::Gradient(g)) => Some(g),
        _ => None,
    }
}

/// Are `n`'s fills and strokes a group of objects in its drawn look, whatever their paint
/// ([`Writer::paint_items`]): all of several but an opaque fill under an opaque stroke, and a single
/// one with an opacity or a blending mode of its own on an object with transparency of its own?
fn splits(n: &Node) -> bool {
    match visible_items(n).as_slice() {
        [] => false,
        [one] => translucent(one) && !Xy::of(n).draws_plain(),
        items @ [AppearanceItem::Fill(_), AppearanceItem::Stroke(_)] => items.iter().any(|i| translucent(i)),
        _ => true,
    }
}

/// Does `n`'s drawn look have its one shown fill or stroke on a path in a group ([`splits`])? The
/// group, not the path, has `n`'s text wrap options.
fn one_in_group(n: &Node) -> bool {
    visible_items(n).len() == 1 && splits(n)
}

/// `n`'s fills and strokes that paint.
fn visible_items(n: &Node) -> Vec<&AppearanceItem> {
    n.appearance
        .items
        .iter()
        .filter(|i| match i {
            AppearanceItem::Fill(f) => f.visible && !f.paint.is_none(),
            AppearanceItem::Stroke(s) => s.visible && !s.paint.is_none() && s.width > 0.0 && s.width.is_finite(),
        })
        .collect()
}

/// The painting operator of a closed subpath (§5.3.3): `b` fill and stroke, `f` fill, `s`
/// stroke, `n` neither; an open one's is upper case.
fn paint_op(fill: bool, stroke: bool) -> char {
    match (fill, stroke) {
        (true, true) => 'b',
        (true, false) => 'f',
        (false, true) => 's',
        (false, false) => 'n',
    }
}

/// The objects the reader makes of a path object of `subpaths` subpaths with points: a path for
/// each, and a compound path holding them when there are several.
fn object_count(subpaths: usize) -> usize {
    match subpaths {
        0 => 0,
        1 => 1,
        n => n + 1,
    }
}

/// The objects that group `n`'s own fills and strokes
/// ([`vectorcraft_effects::has_plain_group_paint`]) are written as, at least: for each that draws,
/// the shapes of `n`'s members that it paints ([`object_count`]), in a group when there are several.
fn own_paint_objects(doc: &Document, n: &Node) -> usize {
    let shapes = vectorcraft_effects::own_paint_shapes(Some(doc), n, vectorcraft_effects::draws);
    let count = |p: &PathData| object_count(p.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).count());
    let objects = |shapes: &[(PathData, FillRule)]| shapes.iter().map(|(p, _)| count(p)).fold(usize::from(shapes.len() > 1), usize::saturating_add);
    n.appearance.items.iter().filter(|i| vectorcraft_effects::draws(i)).map(|i| objects(shapes.of(i))).fold(0, usize::saturating_add)
}

/// [`own_paint_objects`] of `n` and of the groups in it.
fn paint_objects_in(doc: &Document, n: &Node) -> usize {
    let own = if vectorcraft_effects::has_plain_group_paint(n) { own_paint_objects(doc, n) } else { 0 };
    n.children().into_iter().flatten().map(|c| paint_objects_in(doc, c)).fold(own, usize::saturating_add)
}

/// The objects the reader counts for clipping path `subpaths` (those with points) painted with
/// `fill` and `stroke` ([`Writer::clipped`]). Its last subpath carries a gradient fill's or
/// stroke's gradient, so the subpaths of a filled compound clipping path with a gradient paint
/// differently, and the reader reads their fills apart from it: a compound path of a copy of each,
/// which counts the copy and its points but no gradient stops ([`object_count`] for the clipping
/// path itself).
fn clip_object_count(subpaths: &[&SubPath], fill: Option<&FillLayer>, stroke: Option<&StrokeLayer>) -> usize {
    let own = object_count(subpaths.len());
    let apart = subpaths.len() > 1 && fill.is_some() && (gradient(fill.map(|f| &f.paint)).is_some() || gradient(stroke.map(|s| &s.paint)).is_some());
    if !apart {
        return own;
    }
    subpaths.iter().fold(own.saturating_add(1), |n, sp| n.saturating_add(1).saturating_add(sp.anchors.len()))
}

/// The subpaths of compound path `n`'s members, as one path.
fn compound_path(n: &Node) -> PathData {
    let mut subpaths = vec![];
    for p in n.children().map(Vec::as_slice).unwrap_or_default().iter().filter_map(|c| c.path_data()) {
        subpaths.extend(p.subpaths.iter().cloned());
    }
    PathData::new(subpaths)
}

/// Is object `id` of `doc` in (or inside) a clipping group or clipping layer whose clipping object
/// isn't a path or compound path (its art is written cut to that object, [`Writer::clip_group`])?
/// Type that is a clipping object is one of these: it isn't a path.
fn cut_to_clipping_object(doc: &Document, id: NodeId) -> bool {
    let ancestry = doc.ancestry(id).unwrap_or_default();
    let above = ancestry.split_last().map(|(_, a)| a).unwrap_or_default();
    above.iter().filter_map(|a| doc.node(*a)).any(|p| {
        matches!(p.kind, NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. })
            && p.children().map(Vec::as_slice).and_then(clipping_object).is_none_or(|c| clip_path(c).is_none())
    })
}

/// The clipping object of a clipping group or clipping layer whose members are `children`: its
/// marked member, else its first ([`vectorcraft_doc::clipping_path_in`]).
fn clipping_object(children: &[Arc<Node>]) -> Option<&Arc<Node>> {
    children.get(vectorcraft_doc::clipping_path_in(children)?)
}

/// The outline and fill rule a clipping path or compound path `n` clips by; `None` for other
/// clipping objects and for a path without points (it clips everything away, see
/// [`Writer::clip_contents`]).
fn clip_path(n: &Node) -> Option<(PathData, FillRule)> {
    let (path, rule) = match &n.kind {
        NodeKind::Path { path, rule, guide: false, .. } => (path.clone(), *rule),
        NodeKind::Compound { rule, .. } => (compound_path(n), *rule),
        _ => return None,
    };
    path.subpaths.iter().any(|sp| !sp.anchors.is_empty()).then_some((path, rule))
}

/// The Knockout Group that `n` is written with, where `around` is whether the objects next to it
/// knock each other out and `mesh` whether it is written as a gradient mesh.
fn written_knockout(n: &Node, mesh: bool, around: bool) -> Knockout {
    // The reader gives the pieces no mark, and a knockout group's member then knocks out what it
    // paints without its opacity mask: each piece would hide the pieces below it. Without knockout,
    // a partly transparent image draws its alpha twice only where the pieces overlap.
    if masked_warp_pieces(n) {
        return Knockout::Off;
    }
    // Of the live objects written as a group of their art, only the steps of a blend knock each
    // other out.
    if mesh { n.knockout } else { vectorcraft_doc::live::group_knockout(n, around) }
}

/// Is `n` a knockout group of the pieces of a mesh-warped image cut by opacity masks
/// ([`vectorcraft_doc::live::mesh_warp_image`] with Preserve Shape Using Transparency)? Each piece
/// knocks out its triangle ([`Node::knockout_outline`]); read from the data, a piece knocks out all
/// that its image paints instead.
fn masked_warp_pieces(n: &Node) -> bool {
    n.knockout == Knockout::On
        && matches!(&n.kind, NodeKind::Group { children, clip: false }
            if !children.is_empty() && children.iter().all(|c| c.extras().warp_piece && c.extras().mask.is_some()))
}

/// Piece `wide` and its parts, each with the piece `c` or the part of it that it is a copy of.
fn piece_copies(wide: &Node, c: &Node) -> impl Iterator<Item = (*const Node, *const Node)> {
    let parts = |n: &Node| n.children().into_iter().flatten().map(Arc::as_ptr).collect::<Vec<_>>();
    std::iter::once((std::ptr::from_ref(wide), std::ptr::from_ref(c))).chain(parts(wide).into_iter().zip(parts(c)))
}

/// How far (in points) each piece of an opaque mesh-warped image is written past its triangle: no
/// seams show between them in the file drawn at a pixel a point or larger.
const PIECE_REACH: f64 = vectorcraft_doc::image_quad::Density::PAGE.overlap;

/// Is `n` a knockout group of the pieces of a mesh-warped image that is opaque in `doc`? What is
/// read from the data draws each piece over the ones below it, so a wider overlap of partly
/// transparent pieces would show.
fn opaque_warp_pieces(doc: &Document, n: &Node) -> bool {
    let NodeKind::Group { children, clip: false } = &n.kind else { return false };
    if n.knockout != Knockout::On || children.is_empty() || !children.iter().all(|c| c.extras().warp_piece) {
        return false;
    }
    let pieces: Vec<&Node> = children.iter().map(|c| &**c).collect();
    !vectorcraft_effects::warp_pieces_translucent(doc, &pieces)
}

/// `text`'s lines on `%_` lines, as a part of the data that readers of the printed form skip (an
/// opacity mask's art, a pattern's tile) has them. An image's samples stay as they are after an
/// `XI` without `%_`, and `%_%%EndData` ends them, as in the files users sent. Samples hidden
/// already (an opacity mask's art in a pattern's tile) keep their one `%_`.
pub(super) fn hide(text: &str, out: &mut String) {
    for l in text.lines() {
        if l.starts_with(images::SAMPLES_LINE) {
            match l.strip_suffix("%%EndData") {
                Some(samples) if !samples.ends_with("%_") => {
                    out.push_str(samples);
                    out.push_str("%_%%EndData");
                }
                _ => out.push_str(l),
            }
        } else {
            if !l.starts_with("%_") {
                out.push_str("%_");
            }
            out.push_str(l);
        }
        out.push('\n');
    }
}

/// The ICC profile the image `bytes` embeds, if any.
fn icc_profile(bytes: &[u8]) -> Option<Vec<u8>> {
    image::ImageDecoder::icc_profile(&mut vectorcraft_doc::cmyk::image_reader(bytes)?.into_decoder().ok()?).ok().flatten()
}

/// The image `bytes` decoded, when its header gives at most `max` pixels; the decoder may allocate
/// at most 8 bytes a pixel.
fn decode_bounded(bytes: &[u8], max: u64) -> Option<image::DynamicImage> {
    let reader = || {
        let mut r = vectorcraft_doc::cmyk::image_reader(bytes)?;
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(max * 8);
        r.limits(limits);
        Some(r)
    };
    let (w, h) = reader()?.into_dimensions().ok()?;
    if u64::from(w) * u64::from(h) > max {
        return None;
    }
    reader()?.decode().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::Rect;
    use vectorcraft_doc::Symbol;
    use vectorcraft_doc::live::{GradientMesh, MeshPoint, grid_points, smooth_handles};

    /// The objects in shared opacity masks are visited once each, and the patterns of an envelope there and type
    /// in it are found.
    #[test]
    fn placed_art_in_shared_masks_is_visited_once() {
        use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions, WARP_NET};
        use vectorcraft_doc::{CharStyle, TextObject};

        let mut ids = Document::new(100.0, 100.0);
        let dots = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let dotted = Node::path(ids.alloc_id(), square, Appearance::basic(dots, Paint::None, 0.0));
        let arc = EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: WARP_NET };
        let kind = NodeKind::Envelope {
            content: vec![Arc::new(dotted)],
            kind: Box::new(arc),
            fidelity: 50.0,
            editing: false,
            options: EnvelopeOptions { distort_pattern_fills: true, ..EnvelopeOptions::NEW },
            frame: Box::default(),
        };
        let envelope = Node::new(ids.alloc_id(), kind);
        let text = TextObject::point(craft_geom::Point::ZERO, "A", CharStyle::default());
        let text = Node::new(ids.alloc_id(), NodeKind::Text(Box::new(text)));
        for (object, patterns, typed) in [(&envelope, HashSet::from(["Dots".to_string()]), false), (&text, HashSet::new(), true)] {
            for row in vectorcraft_doc::shared_mask_art::rows(&mut ids, object) {
                assert_eq!(holds_text(&row.art), typed, "{}", row.name);
                let mut doc = Document::new(100.0, 100.0);
                doc.layers = vec![Arc::new(row.art)];
                assert_eq!(distorted_patterns(&doc), patterns, "{}", row.name);
                let mut visits = 0;
                walk_placed(&doc, vec![&doc.layers[0]], true, &mut |n| visits += usize::from(n.id == object.id));
                assert_eq!(visits, row.copies, "{}", row.name);
            }
        }
    }

    #[test]
    fn giving_back_mesh_art_preserves_the_spare_for_definitions() {
        let mut doc = Document::new(200.0, 100.0);
        let color = Color::rgb(0.8, 0.3, 0.2);
        let mut mesh = |name: &str| {
            doc.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: false });
            let paint = Paint::Solid { color, swatch: Some(name.into()), tint: 1.0 };
            let grid = grid_points(Rect::new(20.0, 20.0, 80.0, 60.0), 1, 2);
            let points = grid
                .iter()
                .zip(smooth_handles(1, 2, &grid))
                .map(|(&p, handles)| {
                    let mut point = MeshPoint::new(p, color, 1.0, handles);
                    point.set_paint(&paint);
                    point
                })
                .collect();
            Node::new(doc.alloc_id(), NodeKind::Mesh(GradientMesh { rows: 1, cols: 2, points }))
        };
        let page_mesh = mesh("Longer swatch name");
        let symbol_mesh = mesh("Ink");
        doc.symbols.push(Symbol { dynamic: false, name: "Patch".into(), art: Arc::new(symbol_mesh) });

        let mut writer = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        let before = writer.charges();
        let initial_spare = writer.mesh_link_spare;
        writer.node(&page_mesh);
        let page_spare = writer.mesh_link_spare;
        assert!(page_spare > initial_spare);
        let lines = std::mem::take(&mut writer.body);
        writer.give_back(before, &lines);
        assert_eq!(writer.mesh_link_spare, initial_spare);

        assert!(writer.define_symbol("Patch"));
        let definition_spare = writer.mesh_link_spare;
        assert!(definition_spare > initial_spare && definition_spare < page_spare);
        let start = writer.body.len();
        writer.node(&page_mesh);
        assert_eq!(writer.mesh_link_spare, page_spare);
        let lines = writer.body.split_off(start);
        writer.give_back(before, &lines);
        assert_eq!(writer.mesh_link_spare, definition_spare);
    }

    /// An object whose lines are taken back out of one part of a clipping path keeps its name for the
    /// next part, and an object that stays in the first part is not named again.
    #[test]
    fn giving_back_the_art_of_a_clipping_part_frees_its_names() {
        let doc = Document::new(200.0, 100.0);
        let square = |id: u64, name: &str| {
            let look = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
            n.name = Some(name.into());
            n
        };
        let (kept, taken) = (square(1, "Kept"), square(2, "Taken"));
        let mut writer = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        writer.named = Some(Vec::new());
        writer.node(&kept);
        let before = writer.charges();
        let start = writer.body.len();
        writer.node(&taken);
        let lines = writer.body.split_off(start);
        assert!(lines.contains("(AI10_ArtUID)"), "the object is written with its name: {lines}");
        writer.give_back(before, &lines);

        let mut named = writer.named.take().expect("the names of the first part");
        let start = writer.body.len();
        writer.clip_part(Node::group(NodeId(3), vec![Arc::new(kept), Arc::new(taken)]), &mut named);
        let next = &writer.body[start..];
        assert_eq!(next.matches("(AI10_ArtUID)").count(), 1, "{next}");
        assert!(next.contains("Taken") && !next.contains("Kept"), "{next}");
    }
}
