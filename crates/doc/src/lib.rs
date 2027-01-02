//! VectorCraft document model: artboards, layers and objects, appearance, swatches (pure data + serde).
//!
//! Documents are persistent trees: children are `Arc<Node>`, and edits go through
//! [`Document::node_mut`], which clones only the nodes on the path from the root to the edited node.
//! Keeping the previous `Document` value around is therefore a cheap undo snapshot.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod appearance;
pub mod arrow;
mod art_bounds;
mod art_trees;
pub mod stroke_geometry;
pub use art_bounds::KeptArtBounds;
#[cfg(any(test, feature = "visual-box-count"))]
#[doc(hidden)]
pub use art_bounds::visual_boxes_measured;
pub use art_trees::{ArtTrees, same_art_exactly};
pub mod assets;
pub mod blend;
pub mod brush_room;
pub mod cancel;
pub mod canvas;
pub mod clipnest;
pub mod cmyk;
pub mod coarse_images;
pub mod color_mask;
pub mod compound_shape;
pub mod connector;
pub mod contour_corners;
pub mod corners;
pub mod coverage;
pub mod decode;
pub mod dependencies;
pub mod depth;
pub mod dimension;
pub mod fitted_text;
pub mod flare;
pub mod generated;
pub mod graph;
mod halftone_radii;
pub mod handles;
pub mod hit;
mod id_index;
pub mod image_quad;
pub use id_index::{IdMap, IdSet, path_copies, path_lookups, tree_walks};
pub mod ink_names;
pub mod inks;
mod inline;
pub mod intertwine;
pub mod kept_results;
pub mod shared;
mod symbol_export_type;
mod symbol_nine_slice;
pub mod symbol_overrides;
mod symbol_pixel_aligned;
mod symbol_registration;
mod symbol_variants;
pub use inline::{InlineBounds, InlineMeasured, InlinePass, InlinePlacement, MAX_INLINE_DEPTH, SYMBOL_HALF, SYMBOL_SIZES, name_symbol_copy};
pub use shared::Shared;
pub use symbol_export_type::{SYMBOL_EXPORT_TYPE, SymbolExportType};
pub use symbol_nine_slice::{
    CornerPieces, DrawsMappedSymbols, EditedNineSlice, InstancePieces, MAX_GUIDE_FRACTION, MAX_SLICE_GROWTH, MIN_CENTER_BAND, NineSliceGuide,
    NineSliceMap, PAINTED_EFFECTS, SYMBOL_NINE_SLICE, SliceCell, SymbolNineSlice, charge_symbol_art, keeps_slices, set_draws_mapped_symbols,
};
pub use symbol_overrides::SymbolOverride;
pub use symbol_pixel_aligned::SYMBOL_PIXEL_ALIGNED;
pub use symbol_registration::{SYMBOL_REGISTRATION, SymbolRegistration};
pub use symbol_variants::{
    SYMBOL_VARIANTS, SymbolSwap, SymbolVariant, VariantBases, VariantLookup, art_symbol_references, name_template_sources_in,
    name_template_sources_in_with, name_template_sources_with,
};
pub mod action_studio;
pub mod links;
pub mod live;
pub use action_studio::{ActionStudio, LiveEntry, LiveGroup, LiveNode, Lock, MadeArt, RecordedEntry};
pub mod live_paint;
pub mod lost;
pub mod marks;
mod mem;
pub use mem::{appearance_heap_bytes, paint_heap_bytes};
pub mod metadata;
pub mod mockup;
mod mojikumi_names;
pub mod named_space;
mod nearest;
pub use nearest::NearestFinder;
pub mod node;
pub mod objects_on_path;
pub mod open_fills;
pub mod orient;
pub mod overprint;
pub mod path_outline;
pub mod pattern;
pub mod perspective;
mod pixels;
pub use pixels::{DarknessAndAlpha, GraySource, ImageObjectSample, NotCmyk, PixelPick, bilevel_coverage, header_size};
mod painted_styles;
pub mod placed_document;
pub mod plugin_data;
pub mod png_rows;
pub mod ppi;
pub mod process_setting;
pub mod profiles;
pub mod pucker_bloat;
pub mod puppet;
pub mod random_transform;
pub mod range;
mod raster_limit;
#[cfg(any(test, feature = "image-room"))]
#[doc(hidden)]
pub use raster_limit::with_max_raster_alloc;
pub use raster_limit::{
    MAX_RASTER_ALLOC, allowance_for_len, drawn_allowance, drawn_whole_limit, follow_memory, length_reads_in_parts, max_raster_alloc, most_decoded,
    raster_allowance, reads_in_parts, too_large_to_draw,
};
pub mod rastersettings;
mod reach;
pub mod read_notes;
pub mod recolor;
pub mod repeater;
pub mod repeater_path;
pub mod repeater_radial;
pub mod repeater_recursion;
pub mod repeater_scatter;
pub mod repeater_shapes;
pub mod repeater_sources;
pub mod repeater_template;
pub mod resample;
pub mod scribble;
pub mod segment_length;
pub mod selection;
pub mod separated;
pub mod setup;
pub mod shape_data;
pub mod shaper;
mod shown_search;
pub use shown_search::search_shown;
pub mod slices;
pub mod source;
pub mod source_icc;
mod stored_brush;
pub use stored_brush::find_stored_brush;
pub mod style_libs;
pub mod swatches;
mod symbols;
pub use symbols::{ArtChange, BrushReach, EmptyInstances, NodeBoxes, SymbolBoxes, SymbolIndex, SymbolState, without_hidden_members};
#[cfg(any(test, feature = "symbol-read-count"))]
#[doc(hidden)]
pub use symbols::{art_boxes_measured, symbols_read};
pub mod text;
mod tiff_page;
pub mod tiff_parts;
pub mod tile_overprint;
pub mod trace;
pub mod twist;
pub mod variables;
pub mod xml_id;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

/// `skip_serializing_if` predicates: fields equal to their serde default are not written.
pub(crate) mod skip;

pub use appearance::StrokeGradientMode;
pub use appearance::{
    AngleProfile, Appearance, AppearanceItem, ArrowAlign, Arrowhead, CustomArrowhead, CutMesh, Dash, Effect, FillLayer, LineCap, LineJoin,
    MeshCorner, MeshInks, MeshSource, PaintSources, PressureProfile, ProfilePreset, SavedProfile, StepClusters, StrokeAlign, StrokeLayer,
    WidthProfile, existing_mesh_ink_losses, miter_limit_in_range, normalize_profile_start, note_recolored_meshes, recolor_with_mesh_sources,
    stroke_width_in_range, with_mesh_inks, with_mesh_sources,
};
pub use assets::ExportAsset;
pub use compound_shape::ShapeMode;
pub use corners::{LiveCorners, edit_corner_anchors, insert_corner_anchor, rebase_relative_radii, remove_corner_anchors};
pub use craft_geom as geom;
pub use depth::{MAX_DEPTH, MAX_SYMBOL_NODES};
pub use document::owns_members_appearance;
pub use graph::{
    ColumnDesign, ColumnType, DEFAULT_FILLED_LINE_WIDTH, FILLED_LINE_OUTLINE_WIDTH, Fractions, GraphDesign, GraphKind, GraphSpec, LabelRows,
    LabelStyles, MAX_FILLED_LINE_WIDTH, MAX_GRAPH_CATEGORIES, MAX_GRAPH_SERIES, MIN_FILLED_LINE_WIDTH, PiePosition, PieSort, SERIES_GRAYS,
    SERIES_LINE_WIDTH, SeriesPaint, SeriesStrokeStyle, TickLength, ValueAxisSide, default_gray, default_series_color,
};
pub use hit::{Hit, HitKind};
pub use links::{LinkInfo, LinkedPixels, PlacementOptions};
pub use live::{
    BlendEase, BlendEaseType, BlendFold, BlendMatch, BlendOrientation, BlendPairMatches, BlendSpacing, BlendSpec, BlendSplit, EnvelopeKind,
    GradientMesh, MeshPoint,
};
pub use live_paint::{GapOptions, GapSize};
pub use metadata::{CopyrightStatus, DocMetadata};
pub use node::Knockout;
pub use node::ellipse_arc_with_anchors;
pub use node::{
    BentType, ChangedMasks, ClipPaintBounds, Clipped, Extras, ExtrasMut, HiddenTextPaint, ImageMarks, ImageObject, LAYER_COLORS, LayerColor,
    LiveShape, MaskId, Node, NodeExtras, NodeId, NodeKind, OpacityMask, ShapeSource, SnappedArt, TransformedMasks, WovenPart, clipping_path_in,
    split_clipping_path,
};
pub use node::{ForeignAttribute, ImageMap, MAX_SVG_SCRIPTS, MAX_TAG_TEXT, MAX_TAGS, ObjectAttributes, ObjectTag, SVG_EVENTS, attribute_copies};
pub use node::{MAX_THREE_D_MEMBERS, fewest_solid_members};
pub use node::{RepeaterExtent, Scaling};
pub use node::{changed_nodes, changed_nodes_where};
pub use orient::OrientedBox;
pub use pattern::{Overlap, PatternDef, PatternEdit, RepeatKind, RepeatSpec, StandIn, TileType};
pub use perspective::PerspectiveAttachment;
pub use placed_document::{PageBox, PlacedDocument};
pub use profiles::ColorProfiles;
pub use puppet::{PuppetPin, PuppetPins};
pub use rastersettings::{RasterColorModel, RasterEffectsSettings};
pub use selection::{AnchorRef, SegmentRef, Selection, SymbolPart};
pub use setup::{Background, DocSetup, ExportText, GridSize, QuoteContext, Quotes};
pub use slices::{CellAlign, CellVAlign, Slice, SliceArea, SliceKind, SliceOptions, SliceSource};
pub use style_libs::StyleLibrary;
pub use text::FontHeightReference;
pub use text::GlyphChoice;
pub use text::GlyphForm;
pub use text::OpticalSpacing;
pub use text::PATH_LEAD_MAX;
pub use text::WarichuAlign;
pub use text::{
    AreaFit, AreaOptions, Burasagari, CharAlign, CharPosition, CharStyle, Composer, Digits, FILE_FONT_MIME, FileFont, FileFontFace, FileFonts,
    FirstBaseline, HyphenationOptions, InlineArt, JustificationOptions, Justify, Kinsoku, KinsokuShoriType, LeadingModel, Mojikumi, ParaDirection,
    ParaStyle, PathAlign, PathEffect, PolytonicEnds, RubyAlign, RubyPosition, RubySpan, ScriptMetrics, ShownText, SingleWordJustify, SourceLines,
    SourceSpacing, TabAlign, TabStop, TextFlow, TextKind, TextObject, TextRun, TextStyleDef, TextWrap, TypeFragment, VerticalAlign, WrapShape,
};
pub use text::{
    CharClass, CompositeClass, CompositeFont, CompositePart, CompositeParts, CustomCharSet, KinsokuSet, MojikumiClass, MojikumiSet, MojikumiSpacing,
};
pub use trace::{TRACE_NAME, TraceMade, TraceView, is_trace_group};
pub use variables::{DataSet, DataValue, Variable, VariableKind, Variables};
pub use vectorcraft_color as color;

use craft_geom::{Affine, Point, Rect, Vec2};
use serde::{Deserialize, Serialize};
use vectorcraft_color::{Swatch, SwatchGroup};

mod artboard;
mod canvas_range;
mod clipping_paths;
mod document;
mod document_ext;
mod materials;
pub use materials::{MaterialAlpha, MaterialMap, MaterialMapPixels, MaterialMapRole, MaterialPreset, MaterialSource, MaterialWrap, SurfaceMaterial};
mod document_guides;
mod graphic_style;
mod guides;
mod limits;
mod records;
mod stored_art;
mod units;

#[cfg(any(test, feature = "locked-artboard-count"))]
#[doc(hidden)]
pub use artboard::locked_artboard_measures;
pub use artboard::{ARTBOARD_GAP, Artboard, ArtboardSide, LockedArtboards, RetiredArtboardId, VIDEO_PIXEL_ASPECT_RANGE, VIDEO_SAFE_INSETS};
pub use canvas::{CanvasKind, MAX_COORD_INFINITE};
pub use canvas_range::BeyondCanvas;
pub use clipping_paths::{ClippingPathAt, ClippingPathCache, child_index_after_move};
pub use document_ext::edit_branches_where;
#[cfg(test)]
use document_ext::free_id;
pub use document_guides::{AngledGuides, GuideTransform, SYMBOL_SET, is_symbol_set, with_settled_symbol_sets};
pub use graphic_style::{DEFAULT_GRAPHIC_STYLE, GraphicStyle};
pub use guides::{GridPrefs, Guide, RulerMode};
#[cfg(test)]
use limits::MAX_NEXT_ID;
pub use limits::{DRAWING_AREA_HALF, DRAWING_AREA_SIDE, DocError, FORMAT_VERSION, LARGE_CANVAS_HALF, LARGE_CANVAS_SIDE, MAX_COORD};
pub use records::{ImageBlob, MaskEdit, NewArtIds, SavedSelection, SavedView, SvgFilter, Symbol, SymbolEdit, TypeMeasured};
pub use stored_art::{CopiedArtIds, StoredPlace, StoredRoot, comparable_art, numbered_by_place};
pub use units::{ColorMode, Unit, arithmetic_signs, ascii_digits, ascii_digits_one_number, decimal_point, finite_in_every_unit, parse_number};

/// The emitted identifier for a native object after an SVG Source ID edit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SvgSourceId {
    pub node: NodeId,
    /// The sanitized name or custom SVG ID used when this assignment was retained.
    pub base: String,
    pub id: String,
}

/// The ink conversion applied to generated brush art in a prepared print plate.
#[derive(Clone)]
pub struct BrushPlate {
    data: Arc<BrushPlateData>,
    spot_ink: bool,
    postscript: bool,
    /// Made by [`Self::drawn`].
    drawn: bool,
    /// The keys of the copies of placed files whose art overprints, by those of the files
    /// ([`Self::with_overprinting_files`]).
    overprinting_files: Arc<BTreeMap<String, String>>,
    /// Given by [`Self::with_overprints`].
    overprints: Option<Arc<PieceEdit>>,
}

/// A change to a piece of brush art.
type PieceEdit = dyn Fn(&mut Node) + Send + Sync;

struct BrushPlateData {
    convert: Box<PieceEdit>,
    discard_white: Option<overprint::DiscardWhite>,
    symbols: BTreeMap<String, Arc<Node>>,
    /// The names of the symbols that [`BrushPlate::repaints_with_pattern`] looks for.
    pattern_repaints: OnceLock<BTreeSet<String>>,
    /// What [`BrushPlate::recolors_overprints`] looks for in the symbols.
    recolored: OnceLock<overprint::RecoloredOverprints>,
}

impl BrushPlate {
    /// Keep the ink conversion and source-ink overprint policy for deferred strokes.
    pub fn new(convert: impl Fn(&mut Node) + Send + Sync + 'static, discard_white: Option<overprint::DiscardWhite>) -> Self {
        Self::with_source_symbols(convert, discard_white, Default::default())
    }

    /// Keep source symbol paints for classifying the instances stamped by overprinting brushes, and those that
    /// recolor overprinting art ([`Self::recolors_overprints`]).
    pub fn with_source_symbols(
        convert: impl Fn(&mut Node) + Send + Sync + 'static,
        discard_white: Option<overprint::DiscardWhite>,
        symbols: BTreeMap<String, Arc<Node>>,
    ) -> Self {
        let data =
            BrushPlateData { convert: Box::new(convert), discard_white, symbols, pattern_repaints: OnceLock::new(), recolored: OnceLock::new() };
        Self { data: Arc::new(data), spot_ink: false, postscript: false, drawn: false, overprinting_files: Arc::default(), overprints: None }
    }

    /// The same with `overprints`, which prepares the overprints of art in its source colors for the plate
    /// ([`Self::prepare_overprints`]).
    #[must_use]
    pub fn with_overprints(self, overprints: impl Fn(&mut Node) + Send + Sync + 'static) -> Self {
        Self { overprints: Some(Arc::new(overprints)), ..self }
    }

    /// Prepare the overprints of `piece`, which still has its source colors, as those of the document's art
    /// are prepared: a paint without the plate's ink is left out, and one with it is drawn with Darken. Changes
    /// nothing on a plate without [`Self::with_overprints`].
    pub fn prepare_overprints(&self, piece: &mut Node) {
        if let Some(overprints) = &self.overprints {
            overprints(piece);
        }
    }

    /// The same with `files`, the keys of copies of placed files whose fills, strokes and type are set to
    /// overprint, by those of the files. An overprinting brush stamps the copies
    /// ([`Self::overprinting_file`]).
    #[must_use]
    pub fn with_overprinting_files(self, files: BTreeMap<String, String>) -> Self {
        Self { overprinting_files: Arc::new(files), ..self }
    }

    /// The key of the copy of the placed file under `key` whose art overprints
    /// ([`Self::with_overprinting_files`]).
    pub fn overprinting_file(&self, key: &str) -> Option<&str> {
        self.overprinting_files.get(key).map(String::as_str)
    }

    /// The same for a spot ink's plate when `spot_ink`: brush art blends on it with the modes the
    /// ink takes ([`inks::tree_blends_on_spot_ink`]).
    #[must_use]
    pub fn on_spot_ink(self, spot_ink: bool) -> Self {
        Self { spot_ink, ..self }
    }

    /// Whether this is a spot ink's plate ([`Self::on_spot_ink`]).
    pub fn is_spot_ink(&self) -> bool {
        self.spot_ink
    }

    pub fn source_symbol_art(&self, name: &str) -> Option<&Node> {
        self.data.symbols.get(name).map(Arc::as_ref)
    }

    pub fn has_source_symbols(&self) -> bool {
        !self.data.symbols.is_empty()
    }

    /// Whether symbol instance `n`, or an instance at any depth in the art of its symbol, gives its
    /// symbol's art a pattern. The pattern overprints where the paint it replaces does.
    pub fn repaints_with_pattern(&self, n: &Node) -> bool {
        let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return false };
        let symbols = || self.data.symbols.iter().map(|(name, art)| (name.as_str(), art.as_ref()));
        swatches::overrides_with_pattern(n)
            || self.data.pattern_repaints.get_or_init(|| swatches::symbols_repainted_with_patterns(symbols())).contains(symbol)
    }

    /// Whether symbol instance `n`, or an instance at any depth in the art of its symbol, changes the colors of
    /// overprinting art. Each paint of that art then overprints or knocks out by the color it is drawn in.
    pub fn recolors_overprints(&self, n: &Node) -> bool {
        let symbols = || self.data.symbols.iter().map(|(name, art)| (name.as_str(), art.as_ref()));
        matches!(n.kind, NodeKind::SymbolInstance { .. })
            && self.data.recolored.get_or_init(|| overprint::RecoloredOverprints::of(symbols())).drawn_by(n)
    }

    /// Keep a converter for brush artwork drawn on PostScript plates.
    pub fn postscript(
        convert: impl Fn(&mut Node) + Send + Sync + 'static,
        discard_white: overprint::DiscardWhite,
        symbols: BTreeMap<String, Arc<Node>>,
    ) -> Self {
        let made = Self::with_source_symbols(convert, Some(discard_white), symbols);
        Self { postscript: true, ..made }
    }

    /// Whether the plate goes to a PostScript writer, which marks overprinting art itself.
    pub fn is_postscript(&self) -> bool {
        self.postscript && !self.drawn
    }

    /// Whether overprinting art that puts some of the ink down replaces the ink below it, as on
    /// every PostScript plate, drawn ([`Self::drawn`]) or not.
    pub fn replaces_ink(&self) -> bool {
        self.postscript
    }

    /// Whether this is a PostScript plate that is drawn before it is written ([`Self::drawn`]).
    pub fn is_drawn(&self) -> bool {
        self.drawn
    }

    /// The same conversion for drawing a PostScript plate where its transparency is flattened: the
    /// drawn art shows the ink its overprints leave as it is
    /// ([`overprint::darken_uneven_overprints`]).
    pub fn drawn(&self) -> Self {
        Self { drawn: true, ..self.clone() }
    }

    pub fn discards_white(&self, paint: &vectorcraft_color::Paint) -> bool {
        self.data.discard_white.as_ref().is_some_and(|policy| policy.discards(paint))
    }

    pub fn convert(&self, piece: &mut Node) {
        (self.data.convert)(piece);
    }
}

impl std::fmt::Debug for BrushPlate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BrushPlate")
    }
}

impl PartialEq for BrushPlate {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.data, &other.data)
            && (self.spot_ink, self.postscript, self.drawn) == (other.spot_ink, other.postscript, other.drawn)
            && self.overprinting_files == other.overprinting_files
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Document {
    pub version: u32,
    #[serde(default)]
    pub title: String,
    /// Saved with File → Save as Template: opening it starts a new untitled document.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub template: bool,
    #[serde(default)]
    pub units: Unit,
    /// Optional measurement defaults for new dimensions in this document.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dimension_measurement: Option<dimension::DimensionMeasurement>,
    /// The rulers' zero point in document coordinates. Moving it changes measurements, never art.
    #[serde(default, skip_serializing_if = "skip::is_default")]
    pub ruler_origin: Point,
    /// View › Rulers › Change to Global / Artboard Rulers: whether the rulers and position fields
    /// measure from [`Self::ruler_origin`] (global) or from the active artboard's own origin.
    /// Documents saved before the choice existed measured globally and open that way.
    #[serde(default = "RulerMode::legacy")]
    pub rulers: RulerMode,
    /// Artboard rulers' zero point of each artboard (by [`Artboard::id`]), as an offset from its
    /// top-left corner; an artboard not listed measures from that corner.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub artboard_ruler_origins: BTreeMap<u32, Vec2>,
    #[serde(default)]
    pub color_mode: ColorMode,
    /// The implicit Normal character fill. An absent value is the original RGB black.
    /// Keep the actual color across non-converting color-mode changes and convert it with the art.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal_char_default_color: Option<vectorcraft_color::Color>,
    /// A standard canvas or an infinite one. Not written for a standard canvas, so its files are
    /// as before.
    #[serde(default, skip_serializing_if = "skip::is_default")]
    pub canvas: CanvasKind,
    /// Center of the document's drawing area (canvas).
    /// Fixed at document creation time so moving or resizing artboards does not move the canvas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canvas_center: Option<Point>,
    pub artboards: Vec<Artboard>,
    /// Top-level layers, bottom first.
    pub layers: Vec<Arc<Node>>,
    // The document-wide resources below are [`Shared`]: an edit copies the document (copy-on-write)
    // and the undo history keeps every version, so what an edit doesn't change stays one copy.
    // Reads, writes and the saved form are those of the value itself.
    #[serde(default)]
    pub swatches: Shared<Vec<Swatch>>,
    #[serde(default)]
    pub swatch_groups: Shared<Vec<SwatchGroup>>,
    /// By name, the spot swatches whose tints are mixed from an RGB color and not from the CMYK color
    /// the swatch shows ([`Document::own_ink`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tint_sources: Shared<BTreeMap<String, vectorcraft_color::gradient::TintSource>>,
    #[serde(default)]
    pub graphic_styles: Shared<Vec<GraphicStyle>>,
    /// Materials available in this document. Applied surfaces are copied into the 3D effect.
    #[serde(default, skip_serializing_if = "skip::is_empty_vec", deserialize_with = "materials::read_materials")]
    pub materials: Shared<Vec<MaterialPreset>>,
    /// Character styles (besides the built-in [Normal Character Style], which may be redefined here).
    #[serde(default, skip_serializing_if = "skip::is_empty_vec")]
    pub char_styles: Shared<Vec<TextStyleDef>>,
    /// Paragraph styles (besides the built-in [Normal Paragraph Style]).
    #[serde(default, skip_serializing_if = "skip::is_empty_vec")]
    pub para_styles: Shared<Vec<TextStyleDef>>,
    /// Type › Composite Fonts…: the composite fonts defined in the document, by name.
    #[serde(default, skip_serializing_if = "skip::is_empty_vec")]
    pub composite_fonts: Shared<Vec<CompositeFont>>,
    /// Type › Kinsoku Shori Settings…: the custom Kinsoku Shori sets defined in the document, by
    /// name. A paragraph using one holds a copy of it ([`ParaStyle::kinsoku_set`]).
    #[serde(default, skip_serializing_if = "skip::is_empty_vec", deserialize_with = "text::read_kinsoku_sets")]
    pub kinsoku_sets: Shared<Vec<KinsokuSet>>,
    /// Named Mojikumi sets defined in this document, including sets with no current paragraph.
    #[serde(default, skip_serializing_if = "skip::is_empty_vec")]
    pub mojikumi_sets: Shared<Vec<MojikumiSet>>,
    /// Threaded text: area-type frames one story flows through, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub text_threads: Vec<Vec<NodeId>>,
    #[serde(default)]
    pub symbols: Vec<Symbol>,
    /// Object › Graph › Design…: art graphs can draw as markers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub graph_designs: Vec<GraphDesign>,
    /// The saved form of the ruler guides: read from a file, then made into
    /// [`NodeKind::RulerGuide`] nodes on their layers ([`Document::guides_into_nodes`]), and
    /// written from those nodes when saving ([`Document::guides_to_saved`]). Empty in between.
    /// Each entry read counts as an object against the read's node budget.
    #[serde(default, rename = "guides", deserialize_with = "crate::node::counted_list")]
    saved_guides: Vec<Guide>,
    /// View → New View… (at most [`SavedView::MAX`]); saved with the document.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub views: Vec<SavedView>,
    /// Select → Save Selection… (at most [`SavedSelection::MAX`]); saved with the document.
    #[serde(default, skip_serializing_if = "skip::is_empty_vec")]
    pub saved_selections: Shared<Vec<SavedSelection>>,
    /// Variables (data merge): named values bound to objects, applied per dataset.
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub variables: Shared<Variables>,
    #[serde(default)]
    pub grid: GridPrefs,
    #[serde(default = "ppi72")]
    pub raster_effects_ppi: f64,
    #[serde(default)]
    pub images: BTreeMap<String, ImageBlob>,
    /// Pattern swatch definitions (Object → Pattern).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patterns: Vec<PatternDef>,
    /// Pattern editing mode, while active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern_edit: Option<PatternEdit>,
    /// Opacity-mask editing mode, while active. Never saved (see [`Document::without_edit_modes`]);
    /// still read so files saved mid-edit by older versions load without the editing layer.
    #[serde(default, skip_serializing)]
    pub mask_edit: Option<MaskEdit>,
    /// Symbol editing mode, while active. Never saved (see [`Document::without_edit_modes`]): the
    /// symbol already holds the art of its editing layer. Never read either: a value in file data
    /// is dropped, so the layer it names is kept and saving does not write the value again.
    #[serde(default, skip_serializing, deserialize_with = "skip::read_as_none")]
    pub symbol_edit: Option<SymbolEdit>,
    next_id: u64,
    /// Foreign data preserved on round-trip.
    #[serde(default, skip_serializing_if = "skip::is_empty_map")]
    pub unknown: Shared<serde_json::Map<String, serde_json::Value>>,
    /// Named Repeater geometry saved with this drawing.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub repeater_styles: Shared<std::collections::BTreeMap<String, repeater::RepeaterGrid>>,
    /// Transparency panel → Page Isolated Blending: the page is an isolated transparency group,
    /// so top-level blend modes don't blend with what lies under the page.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub page_isolate: bool,
    /// Transparency panel → Page Knockout Group: the page's elements (its layers; neutral layers
    /// pass their contents through) knock each other out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub page_knockout: bool,
    /// Swatches panel → Spot Colors: spot colours defined in Lab show and separate from their Lab
    /// values (on, the default) or from their working-CMYK equivalents (off)
    /// ([`Document::linked_color`]).
    #[serde(default = "yes", skip_serializing_if = "skip::is_true")]
    pub spot_use_lab: bool,
    /// File → Document Setup (bleed, transparency grid, paper, type options).
    #[serde(default, skip_serializing_if = "skip::is_default")]
    pub setup: DocSetup,
    /// Layers panel → Paste Remembers Layers: pasted objects go back into the layers and
    /// sublayers they were copied from instead of the current layer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paste_remembers_layers: bool,
    /// File → File Info (its title is [`Document::info_title`]).
    #[serde(default, skip_serializing_if = "skip::is_default")]
    pub metadata: DocMetadata,
    /// Effect → Document Raster Effects Settings besides the resolution
    /// ([`Document::raster_effects_ppi`]).
    #[serde(default, skip_serializing_if = "skip::is_default")]
    pub raster_effects: RasterEffectsSettings,
    /// The view (zoom, centre, rotation) the document was saved with; it reopens there. Written at
    /// save time only, so changing the view never marks the document modified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_view: Option<SavedView>,
    /// The saved View → Show Transparency Grid choice, if the document overrides the preference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transparency_grid: Option<bool>,
    /// The layers, sublayers and groups open in the Layers panel when the document was saved; they
    /// reopen that way. `None`: the default, only the top-level layers open. Written at save time
    /// only, like [`Document::last_view`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layers_open: Option<Vec<NodeId>>,
    /// Edit → Assign Profile: the profiles the document is tagged with (files before format v3
    /// kept them in `unknown`, see [`Document::migrate_color_profiles`]).
    #[serde(default, skip_serializing_if = "ColorProfiles::is_empty")]
    pub color_profiles: ColorProfiles,
    /// The profiles in [`Document::color_profiles`] that the file the document was read from
    /// carried ([`vectorcraft_color::cms::register_document_icc`]): their bytes stay available
    /// while the document or a copy of it lives. Runtime state, never saved as such (a native save
    /// embeds the bytes of the profiles the document is tagged with).
    #[serde(skip)]
    pub profile_owners: vectorcraft_color::cms::ProfileOwners,
    /// File → Export for Screens: the settings it last exported with (`document.exportForScreens`
    /// params), so the dialog reopens on them.
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub export_settings: serde_json::Map<String, serde_json::Value>,
    /// Whether this document was created or imported in Large Canvas mode (10x canvas scale,
    /// 163,830 pt Drawing Area). When false, a document with artboards > 16,383 pt still qualifies
    /// via [`Document::is_large_canvas`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub large_canvas: bool,
    /// Top-level keys this version doesn't know (written by a newer one), kept so saving doesn't
    /// lose them. Separate from [`Document::unknown`], which holds foreign data by design.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
    /// User slices (Slice tool, Object → Slice); object slices are [`Node::slice`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slices: Vec<Slice>,
    /// Object → Slice → Clip to Artboard: slices are clipped to the artboards and auto slices fill
    /// them (on, the default); off, auto slices cover the art and the slices.
    #[serde(default = "yes", skip_serializing_if = "skip::is_true")]
    pub slices_clip_to_artboard: bool,
    /// File → Print: the print settings saved with the document (`vectorcraft_pdf::PrintSettings`
    /// as JSON: the print engine sits above this crate); `None` until they are set up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub print_setup: Option<serde_json::Value>,
    /// Window → Asset Export: art collected for export ([`ExportAsset`]), in panel order. Their
    /// export settings are Export for Screens' ([`Document::export_settings`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assets: Vec<ExportAsset>,
    /// Window › SVG Interactivity › Link JavaScript Files: the JavaScript files (paths or URLs, as
    /// given) SVG export links with `<script>` elements, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub svg_scripts: Vec<String>,
    /// Existing IDs the SVG Source draft kept, alongside the objects' name or custom ID inputs.
    #[serde(default, skip_serializing_if = "skip::is_empty_vec", deserialize_with = "document::read_svg_source_ids")]
    svg_source_ids: Shared<Vec<SvgSourceId>>,
    /// Effect › SVG Filters: the SVG filters the document holds (at most [`SvgFilter::MAX`]), in
    /// the order the submenu lists them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub svg_filters: Vec<SvgFilter>,
    /// Puppet Warp pins on the selected artwork while the tool edits it ([`PuppetPins`]): editing
    /// state, never saved.
    #[serde(skip)]
    pub puppet: Option<Arc<PuppetPins>>,
    /// New art on a locked artboard: objects of layers on a locked artboard that an edit made and
    /// left selected (a group with selected members counts), kept while they stay selected and on
    /// one. They and their contents can be selected and edited ([`LockedArtboards::holds`]). The
    /// engine sets it from the selection's ([`Selection::new_art`]). Editing state, never saved.
    #[serde(skip)]
    pub new_art: NewArtIds,
    /// The highest artboard id given out ([`Document::next_artboard_id`]) or deleted from the
    /// document ([`Document::retire_artboard_id`]): a new artboard takes a higher one. Shared by
    /// every copy of the document, the undo history's included, so an undo does not lower it.
    /// Never saved.
    #[serde(skip)]
    pub retired_artboard_id: RetiredArtboardId,
    /// When the document's type was last measured as a whole, in the fonts available then
    /// ([`TypeMeasured`]). Copies of the document carry it, the undo history's included. Never
    /// saved.
    #[serde(skip)]
    pub type_measured: TypeMeasured,
    /// The font names, each with the style asked for, that the document's type still has as its file
    /// gave them because the installed fonts were not cataloged yet: they become a family and a
    /// style once they are. Copies of the document carry them, the undo history's included. Never
    /// saved.
    #[serde(skip)]
    pub unresolved_fonts: BTreeSet<(String, String)>,
    /// The count of plug-in changes when what the document's Repeaters store of their boundaries'
    /// plug-in effects ([`repeater::RepeaterGrid::boundary_distortion`] and the backdrop sample) was
    /// last evaluated as a whole, or 0 when not yet. Copies of the document carry it, the undo
    /// history's included. Never saved.
    #[serde(skip)]
    pub plugins_evaluated: TypeMeasured,
    /// The id of the artboard an imported file names as its active one (a `.ai` file's
    /// `CropAreaActive`): the document opens with that artboard active. A `.ai` save or export
    /// names it as the file's active artboard. `None`: the first. Native files do not keep it.
    #[serde(skip)]
    pub opened_artboard: Option<u32>,
    /// The file this document was read from recorded its units (a `.ai` file's
    /// `%AI5_RulerUnits`): it opens in them. A file that records none opens in Preferences ›
    /// Units › General (#5820). Native files do not keep it: they always keep their units.
    #[serde(skip)]
    pub units_from_file: bool,
    /// How much of its text each area type object showed in the file this document was read from (a
    /// `.ai` or EPS file's text document), by its id here: whoever takes the document in compares it
    /// with what shows in the fonts available then, and says which objects hide text (#6332). Empty
    /// once a file is open. Never saved.
    #[serde(skip)]
    pub text_shown: BTreeMap<NodeId, ShownText>,
    /// Some object is a dimension (the Dimension tool): edits refresh dimensions only while this
    /// is set, so documents without any pay nothing for them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dimensions: bool,
    /// The SVG this document was opened from gave its root `width` in points (`216pt`): while
    /// the document is in Points, an SVG export without `units` writes its size in `pt`, not as
    /// bare numbers a browser reads as pixels (#11605). Native files keep it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub svg_size_in_points: bool,
    /// Some object is a connector. Ordinary edits skip connector refresh while this is false.
    #[serde(skip)]
    pub connectors: bool,
    /// Where each node is in the tree, for lookups by id ([`id_index`]): a cache, never saved.
    #[serde(skip)]
    index: id_index::IdIndex,
    /// The Template Repeaters whose sources the current edit checked
    /// ([`Document::recheck_template_sources`]): never saved.
    #[serde(skip)]
    checked_templates: document::CheckedTemplates,
    /// The ruler guides as [`Document::ruler_guides`] lists them: a cache, never saved.
    #[serde(skip)]
    guide_cache: document_guides::GuideCache,
    /// The objects as Don't Fill Open Paths draws them ([`Document::with_open_fills_hidden`]): a
    /// cache, never saved.
    #[serde(skip)]
    open_fill_cache: open_fills::OpenFillCache,
    /// This is a document as [`Document::with_open_fills_hidden`] gives it. Never saved.
    #[serde(skip)]
    open_fills_hidden: bool,
    /// The symbols that show themselves inline ([`Document::inline_art_bounds`]): a cache, never
    /// saved.
    #[serde(skip)]
    inline_cycles: inline::InlineCycles,
    /// The sizes that the inline graphics of a copy for output keep
    /// ([`Document::keep_inline_sizes_of`]), never saved.
    #[serde(skip)]
    kept_inline_sizes: inline::KeptInlineSizes,
    /// The boxes that the symbols' 9-slice guides cut in a copy for output
    /// ([`Document::keep_slice_boxes_of`]), never saved.
    #[serde(skip)]
    kept_slice_boxes: symbol_nine_slice::KeptSliceBoxes,
    /// Art kept elsewhere in the document's data (the art of the stored brushes, which
    /// `vectorcraft-brush` reads from [`Self::unknown`]) while it is set here, each root with the
    /// `owner` the Links panel names for it, so the stored-art lookups ([`StoredRoot::Mounted`])
    /// find its objects too. Empty otherwise; never saved.
    #[serde(skip)]
    pub mounted_art: Vec<(Arc<Node>, serde_json::Value)>,
    /// During an edit, each clipping path a conversion replaced with the object that takes its
    /// place, in the order they were replaced. The clips are settled by it at the end of the edit,
    /// which empties it; never saved.
    #[serde(skip)]
    pub clipping_replacements: Vec<(NodeId, NodeId)>,
    /// During an edit, the unchanged copies of clipping paths that [`Document::reid`] made. Such a copy
    /// has the mark of its source, which makes it no replacement for the clipping path of the clip it
    /// goes into. Emptied with [`Self::clipping_replacements`]; never saved.
    #[serde(skip)]
    pub clipping_copies: Vec<NodeId>,
    /// During an edit, the blends whose explicit starts ([`crate::BlendSpec::starts`]) count the
    /// anchors of their keys as the edit leaves them, so the end of the edit does not move them
    /// along with reordered members. Emptied with [`Self::clipping_replacements`]; never saved.
    #[serde(skip)]
    pub numbered_starts: Vec<NodeId>,
    /// The links given to objects while the document is open: one linked by a command, a copy of a
    /// linked object ([`Document::set_fresh_id`]), or one whose file was read again since the document
    /// was read. Any other object has the link it holds. Undo brings back the links of the document it
    /// brings back. Never saved.
    #[serde(skip)]
    pub link_given: links::LinksGiven,
    /// Verified placed art kept alive by an output document and its copies, never saved.
    #[serde(skip)]
    prepared_placed: Arc<BTreeMap<String, Arc<placed_document::ReadDocument>>>,
    /// For the document of a placed file's read that leaves out template sublayers: the document
    /// and art with them ([`Document::keep_editable_read`]), never saved.
    #[serde(skip)]
    editable_read: Option<placed_document::EditableRead>,
    /// Image keys of placements replaced by their saved previews for output, never saved.
    #[serde(skip)]
    placed_preview_keys: BTreeSet<String>,
    /// Output previews whose source search hit the read limit, never saved.
    #[serde(skip)]
    placed_preview_read_limit: BTreeSet<String>,
    /// Linked raster previews whose output search did not reach every enclosing copy.
    #[serde(skip)]
    image_preview_read_limit: BTreeSet<String>,
    /// Placement reads retained by a prepared document while its mounted resources are in use.
    #[serde(skip)]
    placed_reads: placed_document::PlacedReads,
    /// Ink conversion for brushes evaluated when drawing this print plate. Never saved.
    #[serde(skip)]
    pub brush_plate: Option<BrushPlate>,
}

fn ppi72() -> f64 {
    72.0
}

fn yes() -> bool {
    true
}

/// Is point `p` on the artboard at `rect`, its edges included, within a millionth of a point? This
/// is the rule [`Document::art_on_artboard`] applies to art flush with an edge (#890), where
/// `Rect::contains` leaves out the right and bottom edges.
pub fn artboard_holds(rect: Rect, p: Point) -> bool {
    let r = rect.inflate(1e-6, 1e-6);
    r.x0 <= p.x && p.x <= r.x1 && r.y0 <= p.y && p.y <= r.y1
}

/// Listed nodes by parent: the parent's index path (empty for the top-level layers), then the index
/// of each listed child in it, in order, with the child's place in the list.
type Places = BTreeMap<Vec<usize>, Vec<(usize, usize)>>;

#[cfg(test)]
mod tests;
