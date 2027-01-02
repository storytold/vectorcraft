//! The reader: runs the editing data's operators into a document.
//!
//! - Art space has y up; the first artboard's top left corner is the document's origin.
//! - Layers: `%AI5_BeginLayer`, `visible preview unlocked printing dimmed … colorIndex r g b
//!   template dimPercent … Lb` (ten operands in the legacy format, without the one before the
//!   colour index; see `Reader::layer_attrs`), `(name) Ln`, its art, `LB`. One in an opacity mask's
//!   art, on `%_` lines, opens at its `Lb`.
//! - Multi-layer masks `Mb` <path> `W n` `Md` … `MB`, whose objects can go on past `LB` into the
//!   next layers: a clipping group in each layer, read by [`masks`].
//! - Ruler guides: a straight `(N) *` guide path, directly on a layer, that runs across the whole
//!   canvas (16,383 points around the template box's centre) or from edge to edge of one artboard
//!   is a ruler guide on that layer ([`Document::guides`]), shown or hidden, with the path's name,
//!   lock and visibility; other guide paths stay paths.
//! - Groups `u` … `U`, compound paths `*u` … `*U`, clipping groups `q` … `Q` (the path painted
//!   with `W` clips); a group's transparency and name follow its end. A wraparound group `*w` …
//!   `*W` (version 7 specification §15.4.2) is a group whose objects other than its type wrap
//!   area type, with no offset. Type masks clip around a visible group and stay inside a hidden group.
//! - Paths: `m`, `l`/`L`, `c`/`C`, `v`/`V`, `y`/`Y`, painted by `N n F f S s B b` (lower case
//!   closes), `(op) *` for a guide. A segment's operator in lower case makes the anchor it ends on
//!   smooth, in upper case a corner; a closed path's first anchor takes the kind of the segment
//!   back to it. Stroke `w J j M d`, fill rule `XR`, overprint `O`/`R`.
//! - State: hidden `Xw`, locked `A`, transparency `mode opacity isolate knockout shape Xy`.
//! - Names: an `/ArtDictionary` after an object, its `AI10_ArtUID` the name's XML id. A layer's
//!   dictionary comes right after its `Ln`: its `AI10_ArtUID` names the layer to the variable
//!   library's bindings.
//! - Opacity masks: the `AI9_Mask` of an object's dictionary. The mask of a group that VectorCraft
//!   marks as all of a layer's art is the layer's (`Reader::layer_mask`).
//! - Artboards: the `ArtboardArray` of the `/Document` dictionary, with each one's display
//!   options (in a version 14 file its `CropAreaArray`, which holds no names), else
//!   `%AI3_Cropmarks`, else the art size (`%AI5_ArtSize`; VectorCraft's own default, US Letter, in a `.ai` of versions 3 and 4, which don't give it) around the template box's center (`%AI3_TemplateBox`,
//!   `%%TemplateBox` in older files), which the version 7 specification (§2.2) puts at the
//!   artboard's center, else (a file in the legacy format another app wrote) the bounding box.
//! - Document settings: Document Raster Effects Settings from the `/Document` dictionary's
//!   `AI Auto Rasterize`; the author from the header's `%%For`; swatches for the custom colors of
//!   `%%CMYKCustomColor` and `%%RGBCustomColor` that the document has none of.
//! - Color profile: the ICC profile the `/Document` dictionary holds for the document's color mode,
//!   read by [`profile`].
//! - Variables: the variable library, XML nodes of the `/Document` dictionary: its variables, data
//!   sets, active data set and lock, without bindings; a note gives how many entries were left out
//!   ([`VariableRead`]).
//! - Asset Export: the `/Document` dictionary's collection of assets naming objects by the ids
//!   their dictionaries carry, read by [`assets`].
//! - Objects on Path: a group whose objects' dictionaries carry ids, and a record of the
//!   `/Document` dictionary naming them, read by [`on_path`].
//! - Image Trace: a source image on `%_` lines with the tracing's options in its dictionary, the
//!   drawn tracing, and the plug-in's `XP`, read by [`trace`].
//! - Live Paint: the source paths on `%_` lines, the painted faces and edges, and the plug-in's
//!   `XP`, read by [`live_paint`].
//! - Brushed paths of version 8 files: the path on `%_` lines, what its brush drew, and the brush
//!   tool's `XP` with a record of the brush's settings, read by [`brushed_path`].
//! - Perspective: the grid in the `/Document` dictionary and the plane an object's dictionary puts it
//!   on, read by [`perspective`].
//! - Images: `%AI5_BeginRaster`, the colour space `XN`, `[matrix] bounds w h bits type alpha …`
//!   and the samples after `XI`. 8-bit CMYK samples keep their ink amounts in a CMYK TIFF, and
//!   an alpha channel that hides part of such an image becomes its opacity mask; other samples
//!   become an RGBA PNG. Images larger than 2^25 pixels keep their samples' channels (1-bit gray as
//!   a 1-bit PNG), and are averaged down past a target size ([`raster`]); past the hard limits, one
//!   is a box that the page's art replaces when there is a page ([`read_over_page`]).
//! - Linked images in the version 7 form (§8.2, §8.3): `(path) modified XG`, then `XF` with the
//!   operands `XI` takes and no samples. Each is a linked image of that file showing a placeholder
//!   over the image's place until its file is found. An `XF` without a file name before it, or
//!   with operands `XI` couldn't read, is left out with a warning. An `XI` after `XG` (newer files
//!   write `() 1 XG` before their embedded images) stays an embedded image.
//! - Placed (linked) files, as written in files users sent: `%AI5_BeginPlace`, `[matrix] llx lly urx
//!   ury … (path)` and the operator `` ` ``, the file's preview between `%AI26_BeginPlacedObjectPreview`
//!   and its end (`w h rowBytes 32 n `, then rows of ARGB, the top one first, with straight alpha in
//!   Illustrator's data and in VectorCraft's whose header says so
//!   ([`crate::ai_editing::STRAIGHT_PREVIEWS`]), and premultiplied in other data), `~`. The
//!   box is as large as the file has pixels; the matrix takes them into art space from the canvas
//!   (y down, its centre the template box's), where they start at the point of art space's origin,
//!   the first row the top one. Each is a linked image showing the preview until its file is found.
//!   The dictionary after a placed PDF or `.ai` file has the page shown, from 1, in
//!   `AI11 PlacedPDFPageIndex` and its box in `AI11 PlacedPDFCropTo` (0 Art, 1 Crop, 2 Trim, 3 Bleed,
//!   4 Media, 5 Bounding Box): each is a placed document of that page and box, showing the preview
//!   until its file is found. A value outside those leaves it a linked image.
//!   Versions 10 to 17 write no preview. A file without one that shows is a box, which the page's art
//!   replaces. A raster file (`%%FileType: 1`) becomes a linked image there instead when the page has one
//!   picture at its place, and shows that ([`UnreadLink`]). It shows a placeholder in a hidden group
//!   or layer, on a layer the page doesn't draw (a template or one that doesn't print), or in a file
//!   without a page.
//!   The version 7 form (§16) has no `%AI5_BeginPlace`: `[matrix] llx lly urx ury (path)` and
//!   `` ` ``, then `%%IncludeFile:` or the file between `%%BeginDocument:` and `%%EndDocument`,
//!   then `~`; its box is the file's `%%BoundingBox`. Newer files have three more numbers before
//!   the path. A placed EPS file whose bytes are included between `%%BeginDocument:` and
//!   `%%EndDocument` (DSC 3.0 p. 68) is a placed document that keeps those bytes and draws them,
//!   its file found or not; its box is the
//!   file's bounding box, which the matrix takes from the file's own space (y up) into art space,
//!   as in the version 7 form.
//!   A program in the legacy format writes a linked raster file with `%%FileType: 1` and
//!   `%%IncludeFile:` and no preview, and its page draws nothing there ([`read_program`]): the
//!   matrix takes the box, y down, into art space (the lines of version 8 files), and the file is a
//!   linked image showing a placeholder there until it is found. An EPS file that such a program
//!   only names is one too, its box taken with y up.
//!   Operands of any other shape, a second `` ` `` before `~` or an included document that
//!   doesn't end leave the placed file unread.
//! - Art with an appearance the format can't write as plain art (several fills or strokes,
//!   effects, brushes) comes first as that look, drawn (a group, or an image where an effect
//!   rasterizes it), then the object itself on `%_`
//!   lines and `1 (style) XW`: the object takes the look's place with the style's fills, strokes and
//!   effects when it draws as the look does, else the drawn look is kept, named after the object. It is
//!   kept too where something in the object isn't read (a symbol the file doesn't have, for example),
//!   apart from a path's pattern that the style's own fills or strokes replace. Of a hidden object's
//!   look, the group is hidden and what it draws isn't.
//! - Patterns: `%AI3_BeginPattern: (name)`, `(name) llx lly urx ury` (the tile, in the pattern's
//!   space, y up), the tile's art (on `%_` lines in newer files), `E`, `%AI3_EndPattern`; each is
//!   read by a reader of its own and becomes a pattern swatch. An unpainted path whose dictionary
//!   marks it as the tile's box (`AIPattern_Editor_Backing_Tile_Rect`) is left out of the art. Art
//!   that reaches past the tile comes in as one group clipped to the tile, which masks it, when
//!   there is room within the depth and object limits. An image's matrix there, like a gradient's,
//!   is written about the canvas point of art space's origin (the template box's), not in art
//!   space (`Reader::image_space`), in Illustrator's data
//!   and in VectorCraft's that says so (`%%VectorCraftPatternRasterSpace: CanvasOrigin`); others
//!   are read in the tile's own space, where VectorCraft's earlier saves have it. In
//!   the version 7 form (§3.4) a list
//!   of layers follows the tile, `[ (colors) @ (tile) & … ] E`, each layer's tile read from its
//!   string with the colors' state (`_ &`: the tile's box filled). A fill or stroke with one:
//!   `(name) x y scaleX scaleY angle reflect axis shear shearAxis [matrix] p` (`P`), the matrix
//!   taking the pattern's space to art space (the other operands are what it is made of). With a
//!   pattern defined in the version 7 form, the other operands are applied in order (§5.4.1) before
//!   the initial matrix.
//!
//! - Type in the legacy format (version 7 specification §15): `type To` … `TO`, read by
//!   [`legacy_text`].
//!
//! - Text of an older format version that was never updated: `/ArtLegacyText :`, the old text in
//!   `/Data`, and `X=`, the art that stands for it with its text objects, `X+`, `;`. The art takes
//!   the object's place, read by [`legacy_object`].
//!
//! - Graphs (version 7 specification §17): `%_Gs`, the graph's data and settings on `%_` lines,
//!   its drawn art as ordinary groups, paths and type (each object followed by `%_… Go`), `%_GS`.
//!   The drawn art is read as it is. Its group keeps the data and settings when they read whole
//!   ([`graph`]); otherwise they are left out, with a note. A pattern a graph names as a column or
//!   mark design becomes a graph design, and a pattern swatch only when something paints with it or
//!   the swatches list it.
//!
//! - Swatches: the palette (`%AI5_BeginPalette`), read by [`super::palette`], replaces the
//!   default swatches.
//!
//! - Brushes: the brush plug-in objects and their art sections (`%AI8_BeginBrushPattern`), read by
//!   [`super::brush`], replace the default brushes when the file has any.
//!
//! - Graphic styles: the style list (`%AI9_BeginArtStyleList`), one `(name)` per style in the
//!   panel's order, each the name of an art style. The listed styles whose appearance reads
//!   ([`appearance_from_art_style`](ops::appearance_from_art_style), or in part
//!   [`part_of_art_style`](ops::part_of_art_style)) replace the default graphic styles, and an object read as itself with a listed style (`1 (name) XW`) that has the
//!   style's appearance and transparency is linked to it. A `1` naming a style the list doesn't
//!   have is the object's own appearance, not a link.
//!
//! - Symbols: `%AI14_BeginSymbol`, `(name)`, `0 A 0 Xw 0 Ae`, the art (in the
//!   symbol's space, y down; an image's matrix, a gradient mesh's corners and the space that a
//!   `/ForeignObject`'s `/RTransform` maps onto in the canvas's space turned y up about art space's
//!   origin there, an envelope's contents in its dictionary in the canvas's space, y down), a
//!   dictionary whose `AI13PatternRegistrationType` is the registration point (1 to 9, from the top
//!   left, row by row) and which holds its export type and 9-slice guides
//!   ([`crate::symbol_guides`]), `%AI10_EndSymbol`; each is read by a reader of its own into the
//!   document's symbols. `%AI24_BeginSymbolList` (or `%AI10_`) lists their names in the Symbols
//!   panel's order. An instance: `/SymbolInstance : (name) /SymbolRef , a b c d tx ty
//!   /RTransformMatrix ;`, the matrix taking the symbol's art to art space; in a symbol's art,
//!   it takes it to art space about the canvas point of art space's origin, as a pattern's
//!   gradients are. Files of versions 10 to 13 start a definition with `%AI10_BeginSymbol` and
//!   write its art in art space, and an instance's matrix as `a b c d tx ty /TransformMatrix`: it
//!   takes the symbol's art, moved to the canvas (y down, art space's origin at the canvas point
//!   the template box gives), to its place there; in a symbol's art, to its place in that symbol's
//!   space.
//!   Its hide and lock come before it (`Xw`, `A`) and its transparency (`Xy`) after it. A dynamic
//!   symbol's instance keeps its changes to the symbol's parts in the dictionary after it
//!   ([`dynamic`]).
//!
//! Sections the reader doesn't need (styles, filters) are skipped; type, instances of symbols it
//! can't read, fills with a pattern it can't read, other placed files without a preview and operators
//! it doesn't know are errors. So is data that ends inside a layer, a group or a compound path.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use craft_geom::{AnchorKind, FillRule, PathData};
use kurbo::{Affine, BezPath, PathEl, Point, Rect};
use vectorcraft_color::gradient::Gradient;
use vectorcraft_color::swatch::Swatch;
use vectorcraft_color::{BlendMode, Paint};
use vectorcraft_doc::cmyk::Inks;
use vectorcraft_doc::ink_names::NameLimit;
use vectorcraft_doc::{
    Appearance, AppearanceItem, Artboard, ColorMode, CustomArrowhead, Dash, Document, FillLayer, ImageBlob, ImageObject, Knockout, LayerColor,
    LineCap, LineJoin, LinkInfo, Node, NodeId, NodeKind, OpacityMask, PageBox, PatternDef, StrokeLayer, Unit,
};

use super::super::ate::CANVAS_CENTRE;
use super::super::graphics::HAIRLINE;
use super::lex::{Lexer, Tok};
use super::obj::{self, NameEncoding, Obj, V};
use super::paint::{self, Global, GradientDef, Instance, Named, ShownNames};
use super::type_paint::{FilePaints, TypePaint};
use crate::ps;

mod art;
mod assets;
mod brushed_path;
mod compound_looks;
mod containers;
mod directives;
mod document;
mod dynamic;
mod graph;
mod legacy_object;
mod live_paint;
mod masks;
mod member_looks;
mod on_path;
mod ops;
mod perspective;
mod placed_pdf;
mod profile;
mod raster;
mod trace;
mod types;

pub(crate) use art::{IN_PLACED_EPS, join_and, linked_content_key};
use art::{included_document, preview_png};
#[cfg(test)]
pub(crate) use brushed_path::GROUP_TAGS;
pub(crate) use containers::{GROUP_CLIPS_NOT_JOINED, GROUP_FILLS_CUT, PATH_EFFECTS_LEFT_OUT, with_parts};
#[cfg(test)]
pub(crate) use containers::{GROUPED_TYPE_TAGS, SHARED_TYPE_ASSET, WRAPAROUND_PAINT_CLIP, WRAPAROUND_PATH_PAINT_CUT, WRAPAROUND_TRANSPARENCY};
pub use document::{
    BindingRef, Brushes, GraphicStyles, PaletteSwatches, Symbols, VariableRead, active_artboard, artboards, bindings_note, brushes, graphic_styles,
    palette, symbols, variables,
};
pub(crate) use document::{canvas_scale, data_units, free_swatch_name, link_copies, linked_styles, program_artboard, slot_frame, slot_of};
use graph::Graph;
pub(crate) use graph::{GraphLabels, settle_label_styles};
#[cfg(test)]
pub(crate) use legacy_object::{LEGACY_MASK_LEFT_OUT, LEGACY_TEXT_LEFT_OUT, kept_looks, legacy_data_lines};
#[cfg(test)]
pub(crate) use legacy_text::TYPE_CUT;
pub(crate) use legacy_text::{FONT_NAMES_CUT, NESTED_MASK_LEFT_OUT, PATHS_MASK_LEFT_OUT, TYPE_MASK_LEFT_OUT, font_name};
#[cfg(test)]
pub(crate) use masks::PER_LAYER;
#[cfg(test)]
pub(crate) use on_path::on_path_measured;
pub use ops::MAX_OUTLINE_LINES;
#[cfg(test)]
pub(crate) use ops::array_slots;
pub(super) use ops::same_place;
#[cfg(test)]
pub(crate) use ops::{LOOKS_LIMIT, STYLE_LIMIT};
pub use ops::{
    MAX_FILE_LOOK_PAIRS, ParsedStyle, measure_with_strokes, parse_art_style, parsed_moves_with, parsed_type_color, parsed_type_gradient,
    parsed_type_pattern, puckers_outline, read_panel_style, read_parsed_style, read_style_list, reshapes_whole,
};
pub use ops::{compared_in_mask, effects_countable, outlines_countable};
pub(crate) use ops::{mask_for_look, put_mask, show_look_members, take_attributes};
pub(crate) use perspective::{perspective_grid, scale_perspective, take_plane};
#[cfg(test)]
pub(crate) use raster::with_image_limits;
#[cfg(test)]
pub(crate) use types::DEFINITIONS_LEFT_OUT;
pub use types::MAX_SIDE as MAX_AI_ART_COORD;
pub(crate) use types::default_black;
pub(crate) use types::{APPEARANCE_LEFT_OUT, INSTANCE_CHANGES_LEFT_OUT, STYLES_PAST_LIMIT, TYPE_STYLE_UNREAD};
pub use types::{BLEND_BUDGET, MAX_NODES, MAX_PATTERNS};
use types::{
    BlendArt, BrushArtColors, FLIP, Frame, GState, Kind, LayerMark, LockOrigins, MAX_PLACED_DOCUMENT, ObjectState, PatternHead, PendingEnvelope,
    Place, PlacedTail, Raster, SymbolHead, UnreadMarks,
};
#[cfg(test)]
pub use types::{GRAPH_PATTERN_UNREAD, GRAPH_PLAIN, GRAPH_UNENDED, NON_NATIVE_ART, NON_NATIVE_ART_UNREAD, VERSIONED_UNENDED};
pub use types::{
    LINKED_PAGE_PICTURES, LINKED_PLACEHOLDERS, LINKED_PREVIEWS, PLACED_COPIES_LEFT_OUT, PlacedEps, PlacedPage, STYLES_UNREAD, TypeLeftPlain,
    UnreadLink,
};
pub(crate) use types::{MAX_PLACED_ELSEWHERE, PLACED_FILES};
#[cfg(test)]
pub(crate) use types::{blend_looks, unread_lookups};
pub(super) use types::{blend_mode, blend_name};

#[path = "legacy_text.rs"]
mod legacy_text;

/// What the notes of this reader start with that say something of the file is left out or opens changed, besides
/// those that [`crate::is_loss`] names on their own.
pub(crate) const READ_LOSSES: [&str; 38] = [
    art::IMAGE_CUT_SHORT,
    art::IMAGE_REDUCED,
    art::MESH_LINKS_LIMIT,
    assets::CUT,
    brushed_path::GROUP_TAGS,
    containers::GROUP_EFFECTS_NOT_COPIED,
    containers::GROUP_NOT_CLIPPED,
    containers::GROUPED_TYPE_TAGS,
    containers::PATHS_NOT_CLIPPED,
    containers::SYMBOL_FRAME_PATTERN,
    containers::TYPE_UNCLIPPED,
    containers::WRAPAROUND_PAINT_CLIP,
    containers::WRAPAROUND_PATH_PAINT_CUT,
    directives::DEEP_TILE_NOT_CLIPPED,
    directives::TILE_NOT_CLIPPED,
    document::BINDINGS_UNREAD,
    document::TYPED_TILES_LEFT_OUT,
    document::VARIABLES_UNREAD,
    legacy_object::LEGACY_MASK_LEFT_OUT,
    legacy_object::LEGACY_TEXT_LEFT_OUT,
    legacy_text::DIRECTION_CHANGE_LEFT_OUT,
    legacy_text::JAPANESE_LAYOUT_LEFT_OUT,
    legacy_text::LINE_BREAKING_LEFT_OUT,
    legacy_text::LINKED_AREAS_LEFT_OUT,
    legacy_text::MASK_NOT_CLIPPED,
    legacy_text::STYLES_LEFT_OUT,
    legacy_text::TABS_LEFT_OUT,
    legacy_text::TYPE_CUT,
    legacy_text::TYPE_PATH_PATTERN_LEFT_OUT,
    legacy_text::TYPE_PATTERN_BLACK,
    legacy_text::UNREAD_MASK_NOT_CLIPPED,
    types::DEFINITIONS_LEFT_OUT,
    types::GRAPH_PATTERN_UNREAD,
    types::GRAPH_PLAIN,
    types::IMAGE_TOO_LARGE,
    types::IMAGE_UNREAD,
    types::NON_NATIVE_ART_UNREAD,
    types::STYLES_UNREAD,
];

/// What the notes of objects that came in as the art the file draws of them start with. They are losses for the
/// file's own objects ([`crate::is_loss`]), not for those of a file it places, whose bytes the document keeps.
pub(crate) const DRAWN_NOTES: [&str; 8] = [
    document::DRAWN_LOOKS,
    graph::DRAWN,
    live_paint::DRAWN,
    trace::DRAWN,
    super::blend::DRAWN,
    super::envelope::DRAWN,
    super::envelope::MASKED_LOOKS_DRAWN,
    super::envelope::TYPE_DRAWN,
];

#[cfg(test)]
pub(crate) use legacy_text::UNREAD_MASK_NOT_CLIPPED;

// The version 7 `.ai` writer writes the tab stops and hyphenation languages this reader reads.
pub(crate) use directives::cut_to_tile;
pub use legacy_text::{
    HYPHENATION_LANGUAGES, MAX_SIZE as MAX_LEGACY_SIZE, MAX_STORY_TABS as MAX_LEGACY_STORY_TABS, MAX_TAB_POSITION as MAX_LEGACY_TAB_POSITION,
    MAX_TABS as MAX_LEGACY_TABS,
};
// The `.ai` writer defines symbols and patterns as this reader keeps them.
pub use directives::symbol_art_member;
pub use types::MAX_SYMBOLS;
// The `.ai` writer writes the Asset Export collection within these.
pub use assets::{MAX_ARTS as MAX_ASSET_ARTS, MAX_ASSETS, MAX_MEMBERS as MAX_ASSET_MEMBERS, MAX_TAGGED as MAX_ASSET_TAGGED};
// And Objects on Path groups under this name, within these.
pub use on_path::{MAX_IDS as MAX_ON_PATH_IDS, MAX_RECORDS as MAX_ON_PATH_RECORDS, MAX_TAGGED as MAX_ON_PATH_TAGGED, NAME as ON_PATH_NAME};

/// Paths of parts in a symbol's art, by the id of the symbol's instance.
pub type TypeFills = HashMap<NodeId, HashSet<Vec<u32>>>;

/// What the editing data holds: the document of its art, and where its art space is.
#[derive(Debug)]
pub struct Structure {
    /// The layers, artboards, swatches and colour mode. A text object is an empty group named
    /// [`TEXT_SLOT`] and its story's number, for the importer to fill.
    pub doc: Document,
    /// Art space (y up) → the document.
    pub to_doc: Affine,
    /// The art's bounding box in art space (`%%HiResBoundingBox`, else `%%BoundingBox`).
    pub bbox: Option<[f64; 4]>,
    /// The first artboard in art space.
    pub artboard: Option<Rect>,
    /// `%AI3_TemplateBox`, whose centre is the canvas's for the symbols' art. The text document can have
    /// its own ([`type_center`](super::super::ate::type_center)).
    pub template: Option<[f64; 4]>,
    /// What layers that don't show have that isn't read (operators, objects): left out of them.
    pub hidden_unread: BTreeSet<String>,
    /// What layers that show have that isn't read, left out of them ([`read_leaving_out`]). `None` for
    /// data read another way.
    pub left_out_kinds: Option<BTreeSet<String>>,
    /// Top-level object ids and the unread kinds within them. Empty with [`Self::left_out_kinds`].
    pub unread: Vec<(NodeId, Vec<String>)>,
    /// Other bounds for previewless placed files whose page art uses the file box's corner.
    pub unread_elsewhere: Vec<(NodeId, Rect)>,
    /// The placed raster files among [`Self::unread`], which can show the page's pictures of them: a list for each
    /// top-level object that holds some. An object that also holds a placed file of another kind has none.
    pub unread_links: Vec<Vec<UnreadLink>>,
    /// The symbol instances that another app gave a fill for hidden type, with the paths of that type's slots
    /// in the symbol's art. The fill doesn't overprint, which the type may.
    pub type_fills: TypeFills,
    /// The names of text objects, by their slot's id.
    pub slot_names: HashMap<NodeId, String>,
    /// The frames of area type and the paths of type on a path that text objects carry
    /// ([`super::frames::object_frame`]), by their slot's id: in art space (y up), and in the symbol's
    /// space (y down) for a text object of a symbol's art or in the pattern's (y up) for one of a
    /// pattern's. `None` for one that can't be read.
    pub slot_frames: HashMap<NodeId, Option<BezPath>>,
    /// The clipping groups whose type clips them, by the group's id: the text slot of that type,
    /// the group's last object ([`Reader::end_container`]). Once the slot holds its type, the type
    /// clips the group ([`clip_by_type`]).
    pub type_clips: HashMap<NodeId, NodeId>,
    /// Where the drawn looks lay that objects read with their art style took the place of (the
    /// document's coordinates), by the object: the page draws Illustrator's rendering of those styles
    /// there. Each is cut to the clipping objects round the object, and one in a hidden layer or group
    /// isn't here.
    pub restyled: Vec<(NodeId, Rect)>,
    /// The visible symbol instances, and groups that show one, read with their art style, whose drawn
    /// look shows an instance too: their boxes, measured once their symbols' type is made and cut in
    /// the same way, are left out as [`Self::restyled`] is.
    pub restyled_instances: Vec<NodeId>,
    /// Where linked images whose pixels the data doesn't keep (`XF`) show a placeholder (the
    /// document's coordinates), by the image. A PostScript page doesn't draw them there; a PDF part
    /// draws the image's pixels.
    pub placeholders: Vec<(NodeId, Rect)>,
    /// Placed files whose pixels the file puts at another point too: their image's id and the
    /// move, in its pixels, that places them there (the corner of the box they are written with,
    /// in place of the canvas point of art space's origin).
    pub placed_elsewhere: Vec<(NodeId, Affine)>,
    /// The placed files that are pages of PDF or `.ai` files.
    pub placed_pages: Vec<PlacedPage>,
    /// Included EPS files whose previews wait for variable binding before conversion.
    pub placed_eps: Vec<PlacedEps>,
    /// The live envelopes read from the editing data, by id, with the drawn art each took the place
    /// of: the importer puts that art back when the layers with the envelopes don't draw as the page.
    pub envelopes_drawn: Vec<(NodeId, Node)>,
    /// The warped text objects and those with dashes aligned to corners, checked against their drawn
    /// looks once their type is laid out.
    pub warped_type: super::envelope::WarpedType,
    /// The blends whose key objects hold type, made live once their type is in its slots.
    pub typed_blends: super::blend::TypedBlends,
    /// The text frames (story and frame) that the key objects of blends held which came in as their
    /// drawn steps before their type was read.
    pub frames_of_left_keys: Vec<(u32, usize)>,
    /// The drawn steps of the live blends of the layers and the symbols whose step count can change
    /// where the document is drawn at another scale than it was read at.
    pub drawn_steps: super::blend::DrawnSteps,
    /// The document's graphic styles are those of the file's style list, in place of the defaults.
    pub styles_read: bool,
    /// The paints the text document's characters take in place of their own colors, by the name
    /// of the art style that gives each: the styles that are one paint, a pattern this read or a
    /// gradient, placed in art space, or a color linked to its swatch at its tint (see
    /// `ate::Texts::with_paints`).
    pub text_paints: HashMap<String, Arc<TypePaint>>,
    /// The widths a `.ai`'s PDF part gives the characters of its fonts. They tell copies apart and
    /// can pick the only matching face of a given version when the search is complete (see
    /// `ate::Texts::with_page_widths`). The importer sets them.
    pub page_widths: vectorcraft_pdf::PageWidths,
    /// The file's `%AI24_LargeCanvasScale` (1 when it declares none), applied or not.
    pub canvas_scale: f64,
    /// The data's symbols are at their own size, whatever its scale: VectorCraft wrote it (its
    /// `%%Creator` is [`crate::ai_editing::CREATOR_TEXT`]).
    pub symbols_own_size: bool,
    /// How many times its size in the data the symbols' art is, which the importer makes the type in
    /// it at: a Large Canvas copy's scale, else 1.
    pub symbol_scale: f64,
    /// The data says which objects are hidden (`Xw`). `false` for data whose `%AI5_FileFormat` is
    /// below 6 (versions before 10) and that has no `Xw`: an object hidden in the file is read as
    /// shown.
    pub says_hidden: bool,
    /// The symbols whose 9-slice guides are on, by name, with their grids: the importer gives them
    /// their guides once the type in their art is made ([`crate::symbol_guides::settle`]).
    pub symbol_guides: Vec<(String, Option<crate::symbol_guides::Grid>)>,
    /// The header has [`crate::ai_editing::TEMPLATE_LAYERS_FLAGGED`].
    pub template_layers_flagged: bool,
    /// The objects and layers by their XML id (`AI10_ArtUID`), a text object by its slot's id, and
    /// the slot of a story's first frame by the story's XML id (`AI11_StoryUID`): `None` for an id
    /// two objects have.
    pub xml_ids: HashMap<String, Option<NodeId>>,
    /// The group of a styled text object and its look, by the text object's slot id. The group,
    /// not the type in it, is hidden or locked where the text object was.
    pub text_looks: HashMap<NodeId, NodeId>,
    /// The look beside a styled text object that shares no group with it, by the text object's slot id.
    /// One that drew nothing isn't in the document.
    pub looks_beside: HashMap<NodeId, NodeId>,
    /// The type on the layers and in the symbols' art that comes in without its art style or the
    /// copies its look drew: the importer notes it once it knows which of it came in.
    pub type_left_plain: Vec<TypeLeftPlain>,
    /// The objects the variable library binds to its variables, by their XML ids: the importer
    /// binds those it keeps.
    pub bindings: Vec<BindingRef>,
    /// How many objects the library binds that aren't in `bindings` ([`VariableRead::bindings_skipped`]).
    pub bindings_skipped: usize,
    /// The art read loses or may lose inks that its colors mix: a gradient mesh that mixes a spot
    /// ink with another ink (the colors between them are process colors), non-native art whose PDF import
    /// notes mixed inks ([`vectorcraft_pdf::is_inks_note`]) or that has gradients mixing a spot ink with
    /// another ink and a spot ink that isn't kept (their stops may be unlinked), or a placed file that
    /// shows only its preview, which may lack mixed inks. Only the notes of the file's own page
    /// report them.
    pub mixed_inks: bool,
    /// The live graphs with labels of the text document whose styles the records customize: once the slots
    /// hold their type, the importer gives the graphs those styles ([`settle_label_styles`]).
    pub(crate) graph_labels: GraphLabels,
    /// The strokes of the outlines of lines on the file's page (`graphics::Out::line_strokes`): none
    /// until the importer sets them.
    pub line_strokes: HashMap<NodeId, Arc<Node>>,
    /// The data compares otherwise once its color mode is known: the header gives none, and some paint
    /// waited for its black until everything was read ([`with_known_black`]).
    pub unset_black: bool,
    pub warnings: Vec<String>,
}

/// The most XML ids of objects ([`Structure::xml_ids`]) kept.
const MAX_XML_IDS: usize = 1_000_000;

/// The most bytes of XML ids ([`Structure::xml_ids`]) kept, all ids together.
pub(super) const MAX_XML_ID_BYTES: usize = 16 << 20;

/// Record that the object `id` has the XML id `uid` in `xml_ids`, whose ids take `bytes` bytes. Two
/// objects with one id are neither of them that id's. A new id is left out when `xml_ids` holds
/// [`MAX_XML_IDS`] ids or its bytes would pass [`MAX_XML_ID_BYTES`].
pub(super) fn remember_xml_id(xml_ids: &mut HashMap<String, Option<NodeId>>, bytes: &mut usize, uid: String, id: NodeId) {
    if let Some(seen) = xml_ids.get_mut(&uid) {
        if *seen != Some(id) {
            *seen = None;
        }
    } else if xml_ids.len() < MAX_XML_IDS && bytes.saturating_add(uid.len()) <= MAX_XML_ID_BYTES {
        *bytes += uid.len();
        xml_ids.insert(uid, Some(id));
    }
}

/// [`read_in`], names that aren't UTF-8 read as Windows-1252.
#[cfg(test)]
pub fn read(data: &[u8], large_canvas: bool) -> Result<Structure, String> {
    read_in(data, large_canvas, NameEncoding::default()).map(|structure| *structure)
}

/// Read the structure of the editing data `data`, applying the file's `%AI24_LargeCanvasScale` only
/// when `large_canvas` is set: an EPS's page is drawn at the full size, but a `.ai`'s PDF part may
/// keep the reduced one, which the PDF import reads as it is (#2031). Names that aren't UTF-8
/// (layers, objects, artboards, colors, gradients, patterns, graphic styles, swatches, brushes,
/// symbols, variables and data sets) are read in `names`, each with a warning.
pub fn read_in(data: &[u8], large_canvas: bool, names: NameEncoding) -> Result<Box<Structure>, String> {
    read_with(data, large_canvas, false, names)
}

/// [`read_in`] for a file whose page art replaces the objects the reader doesn't read (see
/// [`Reader::unread_box`]): an image past the hard limits ([`raster::Limits`]) is then such an
/// object, where [`read_in`] leaves it out with a note.
pub(crate) fn read_over_page(data: &[u8], large_canvas: bool, names: NameEncoding) -> Result<Box<Structure>, String> {
    read_with(data, large_canvas, true, names)
}

/// [`read_in`] for a file without page art that opens with the rest of its art: what isn't read on
/// layers that show is left out and named in [`Structure::left_out_kinds`].
pub(crate) fn read_leaving_out(data: &[u8], large_canvas: bool, names: NameEncoding) -> Result<Box<Structure>, String> {
    with_known_black(|mode| {
        Reader::read_as(large_canvas, false, || {
            let mut r = Reader::boxed(data, names, &[], mode);
            r.leave_out_unread = true;
            r
        })
    })
}

/// [`read_over_page`] for the names and locks of the objects alone, which are put on the page's art:
/// it checks no object against its drawn look, so each one the import would check keeps that look,
/// the art the page draws too, and spends no checks a second time.
pub(crate) fn read_locks(data: &[u8], names: NameEncoding) -> Result<Box<Structure>, String> {
    read_locks_with(data, false, false, names)
}

/// [`read_locks`] for the editing copy of an EPS or of a `.ai` in the legacy format, at the page's size
/// when it declares a large canvas scale. `legacy_ai`: read as [`read_program`] does.
pub(crate) fn read_eps_locks(data: &[u8], legacy_ai: bool, names: NameEncoding) -> Result<Box<Structure>, String> {
    read_locks_with(data, true, legacy_ai, names)
}

fn read_locks_with(data: &[u8], large_canvas: bool, legacy_ai: bool, names: NameEncoding) -> Result<Box<Structure>, String> {
    with_known_black(|mode| {
        Reader::read_as(large_canvas, true, || {
            let mut r = Reader::boxed(data, names, &[], mode);
            r.legacy_ai = legacy_ai;
            r.make_no_checks();
            r
        })
    })
}

/// [`read_in`] (or [`read_over_page`] when `page_art`) for a program in the legacy format, whose
/// page draws nothing for a placed file that it only names. That of a `.ai` (`ai_file`) of versions
/// 3 and 4 that has a template box but no art size has a US Letter artboard ([`Reader::sized_board`]).
pub(crate) fn read_program(data: &[u8], page_art: bool, ai_file: bool, names: NameEncoding) -> Result<Box<Structure>, String> {
    with_known_black(|mode| {
        Reader::read_as(true, page_art, || {
            let mut r = Reader::boxed(data, names, &[], mode);
            (r.legacy_program, r.legacy_ai) = (true, ai_file);
            r
        })
    })
}

fn read_with(data: &[u8], large_canvas: bool, page_art: bool, names: NameEncoding) -> Result<Box<Structure>, String> {
    with_known_black(|mode| Reader::read_as(large_canvas, page_art, || Reader::boxed(data, names, &[], mode)))
}

#[cfg(test)]
std::thread_local! {
    static TEST_PLACED_DOCUMENT_LIMIT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// Runs `f` with a test limit for the bytes of an included placed file.
#[cfg(test)]
pub(crate) fn with_placed_document_limit<T>(limit: usize, f: impl FnOnce() -> T) -> T {
    TEST_PLACED_DOCUMENT_LIMIT.with(|budget| {
        let previous = budget.replace(Some(limit));
        let out = f();
        budget.set(previous);
        out
    })
}

/// The most bytes the reader keeps for an included placed file.
fn placed_document_limit() -> usize {
    #[cfg(test)]
    if let Some(limit) = TEST_PLACED_DOCUMENT_LIMIT.get() {
        return limit;
    }
    MAX_PLACED_DOCUMENT
}

/// What `read` reads, given the color mode to take for a header that doesn't give one. Without
/// either, the mode is known only once all the colors are read, and the reader has by then compared
/// paints that wait for its black with those the data sets (the marks of a graph's series, the
/// strokes of clipping paths, runs of legacy type). Data with such paints that also sets that black
/// is read again in the mode found, so that they compare as they end up.
///
/// Clipping paths too many to nest that share a fill in one mode only are read as one on the layers,
/// and the data is refused at the end of the reading when it is in the other mode: an error at the
/// paths would come before the mode is known. A definition with such paths is left out of the first
/// reading, so that its colors don't count toward a mode in which it can't be read, and the data is
/// read again when it is in the mode the definition needs, also when the first reading failed at its
/// end, as it does for art that uses that definition.
///
/// An EPS file included in another included one is read once, so that files inside one another don't
/// double the readings at each level.
fn with_known_black(read: impl Fn(Option<ColorMode>) -> Result<Box<Structure>, Unread>) -> Result<Box<Structure>, String> {
    let once = art::included_depth() > 1;
    let mode = match read(None) {
        Ok(structure) if once || !structure.unset_black => return Ok(structure),
        Ok(structure) => structure.doc.color_mode,
        Err(Unread { again: Some(mode), .. }) if !once => mode,
        Err(unread) => return Err(unread.error),
    };
    // A definition that only the second reading keeps can make it fail: the first one's result then
    // stands. It isn't held meanwhile, so that two aren't in memory at once.
    read(Some(mode)).or_else(|_| read(None)).map_err(|unread| unread.error)
}

/// Why data wasn't read.
struct Unread {
    error: String,
    /// The color mode to read it again in ([`with_known_black`]).
    again: Option<ColorMode>,
}

impl From<String> for Unread {
    fn from(error: String) -> Self {
        Self { error, again: None }
    }
}

impl<'a> Reader<'a> {
    /// [`Self::with_program_header`], taking `mode` as the color mode when it is given
    /// ([`with_known_black`]).
    #[inline(never)]
    fn boxed(data: &'a [u8], encoding: NameEncoding, program_colors: &[Named], mode: Option<ColorMode>) -> Box<Self> {
        let mut r = Self::with_program_header(data, encoding, program_colors);
        r.finishes = true;
        r.set_color_model(mode.map(|m| m == ColorMode::Cmyk));
        r
    }

    /// Check no more objects against their drawn looks: each one that would be checked keeps its look,
    /// and no geometry effect is worked out to compare one. Nor find any more areas that compound paths
    /// with type clip to.
    fn make_no_checks(&mut self) {
        (self.envelope_checks, self.dash_checks, self.move_checks, self.copy_checks) = Default::default();
        (self.look_comparisons, self.member_looks.left, self.member_looks.paint_left, self.type_cut_work) = (0, 0, 0, 0);
        self.look_pairs = 0;
        self.brush_checks = super::brush::ChecksLeft::NONE;
        self.outlines = ops::OutlineChecks::default();
        self.envelope_spent.work = vectorcraft_effects::EffectWork::new(0, 0);
    }

    /// The structure the reader `new` gives reads, the declared large canvas scale applied when
    /// `large_canvas`, the page's art replacing the objects not read when `page_art`
    /// ([`read_over_page`]).
    fn read_as(large_canvas: bool, page_art: bool, new: impl Fn() -> Box<Self>) -> Result<Box<Structure>, Unread> {
        let r = Self::read_whole(|| {
            let mut r = new();
            r.large_canvas = large_canvas.then_some(1.0);
            r.page_art = page_art;
            r
        })?;
        r.finish_boxed()
    }

    /// Whether the graph designs made took the room of other art: the data has more objects than are read
    /// ([`types::NodeRoom`]) with them, or art was left out for that limit that has room without them.
    fn designs_cut_art(&self) -> bool {
        self.design_objects > 0 && (self.nodes > self.node_room.most || self.refused_nodes <= self.node_room.most)
    }

    /// The reader `new` gives, run over its data. When the graph designs it made took the room of other art
    /// ([`Self::designs_cut_art`]), the data is read again without making any: the graphs that
    /// use designs come in as their art, and the designs take no room from the rest.
    fn read_whole(new: impl Fn() -> Box<Self>) -> Result<Box<Self>, String> {
        let mut r = new();
        let read = r.run();
        if !r.designs_cut_art() {
            return read.map(|()| r);
        }
        drop(r);
        let mut r = new();
        r.designs_plain = true;
        r.run()?;
        Ok(r)
    }

    /// [`Self::finish`], apart so that its stack isn't taken while [`Self::run`] reads.
    #[inline(never)]
    fn finish_boxed(self: Box<Self>) -> Result<Box<Structure>, Unread> {
        (*self).finish().map(Box::new)
    }
}

/// Whether the legacy program `data` reads whole ([`read_program`]) with at most `max_objects` objects,
/// the graph designs it makes among them.
pub fn designs_read_within(data: &[u8], max_objects: usize) -> bool {
    let mut r = Reader::boxed(data, NameEncoding::default(), &[], None);
    (r.legacy_program, r.legacy_ai) = (true, true);
    r.run().is_ok() && r.nodes <= max_objects && !r.design_past_limit && !r.designs_cut_art()
}

/// How many objects [`read`] counts against [`MAX_NODES`] in the editing data `data`.
#[cfg(any(test, feature = "work-count"))]
pub fn objects_read(data: &[u8]) -> Result<usize, String> {
    let mut r = Reader::with_program_header(data, NameEncoding::default(), &[]);
    r.run()?;
    Ok(r.nodes)
}

/// [`read`], with `objects` counted against [`MAX_NODES`] before the first of the data's.
#[cfg(test)]
pub(crate) fn read_after(data: &[u8], objects: usize) -> Result<Structure, String> {
    let read = Reader::read_as(false, false, || {
        let mut r = Reader::boxed(data, NameEncoding::default(), &[], None);
        r.nodes = objects;
        r
    });
    read.map(|structure| *structure).map_err(|unread| unread.error)
}

/// [`read`] with room for `left` bytes of the styles of legacy type.
#[cfg(test)]
pub(super) fn read_with_styles_left(data: &[u8], left: usize) -> Result<Box<Structure>, String> {
    let read = Reader::read_as(true, false, || {
        let mut r = Reader::boxed(data, NameEncoding::default(), &[], None);
        r.type_state.totals = legacy_text::TypeTotals::with_styles_left(left);
        r
    });
    read.map_err(|unread| unread.error)
}

/// Returns a map from spot ink names shortened to `limit` to full names. Returns an empty map for
/// another program's data and `None` when we leave out custom colors because the list fills up or
/// we cannot read a name. The names are numbered as the header lists them, those the document leaves
/// out or shortens included; two inks that have one name in the document have it here too.
#[inline(never)]
pub(crate) fn shortened_inks(data: &[u8], names: NameEncoding, limit: NameLimit) -> Option<HashMap<String, String>> {
    let header = Reader::header_of(data, names);
    if !header.symbols_own_size {
        return Some(HashMap::new());
    }
    if header.custom_colors_left_out {
        return None;
    }
    let shortened = limit.shortened(header.listed_inks.iter().map(String::as_str));
    Some(shortened.into_iter().map(|(full, short)| (short, obj::short_swatch_name(full).unwrap_or_else(|| full.to_string()))).collect())
}

/// The spot inks that the header of the editing data `data` lists, when VectorCraft wrote it: those
/// that tint another swatch too, whose palette swatches are plain colors. With them, whether that is
/// all of them: not when we leave out custom colors because the list fills up or we cannot read a
/// name. Empty and complete for another program's data.
#[inline(never)]
pub(crate) fn listed_inks(data: &[u8], names: NameEncoding) -> (HashSet<String>, bool) {
    let header = Reader::header_of(data, names);
    if !header.symbols_own_size {
        return (HashSet::new(), true);
    }
    (header.custom_colors.into_iter().map(|n| n.name).collect(), !header.custom_colors_left_out)
}

/// [`read`] for editing data kept apart from the program `ps` it came with (an EPS's private
/// data): the program's header gives the author and the custom colors the editing data's header
/// doesn't, and the version that decides whether crop areas are artboards when the editing data has
/// no creator line. `page_art`: as [`read_over_page`] reads a file. `names`: the encoding of names
/// that aren't UTF-8.
pub fn read_beside(data: &[u8], large_canvas: bool, ps: &[u8], page_art: bool, names: NameEncoding) -> Result<Box<Structure>, String> {
    with_known_black(|mode| {
        let mut header = Reader::header_of(ps, names);
        if !header.custom_colors.is_empty()
            && let Some(shortened) = shortened_inks(data, names, NameLimit::POSTSCRIPT)
        {
            header.custom_colors.retain(|n| !shortened.contains_key(&n.name));
        }
        let mut read = Reader::read_whole(|| {
            let mut r = Reader::boxed(data, names, &header.custom_colors, mode);
            r.large_canvas = large_canvas.then_some(1.0);
            r.page_art = page_art;
            // A creator line of the editing data's own replaces these as it is read.
            r.crops_are_artboards = header.crops_are_artboards;
            r.straight_previews = header.previews_have_straight_alpha();
            // The program's custom colors have swatches of their names, which no gradient or pattern takes.
            for n in &header.custom_colors {
                r.global_names.reserve(&n.name);
            }
            r
        })?;
        read.program_header(header);
        read.finish_boxed()
    })
}

/// Whether the marker `m` ends what began with `begin` and ends with `end`, `depth` of its kind open
/// inside it.
fn closes(begin: &str, end: &str, depth: &mut usize, m: &str) -> bool {
    if !begin.is_empty() && m == begin {
        *depth += 1;
    } else if m == end {
        match depth.checked_sub(1) {
            Some(d) => *depth = d,
            None => return true,
        }
    }
    false
}

/// The colors of a CMYK document's named colors, found by [`swatch_names`] as it goes over the data.
/// They come from other places than the names: also from symbols, but not from a section nested in a
/// pattern, a symbol or brush art, whose colors the reader drops.
struct InkScan {
    colors: paint::ColorNames,
    /// The nested section being passed over: its markers, and how many of its kind are open in it.
    nested: Option<(&'static str, &'static str, usize)>,
    /// Where the plug-in object being passed over starts.
    plugin_at: Option<usize>,
}

impl InkScan {
    /// Whether the section that starts with the marker `begin` is a pattern, a symbol or brush art.
    fn defines(begin: &str) -> bool {
        matches!(begin, "BeginPattern" | "BeginSymbol" | "BeginBrushPattern")
    }

    /// The top-level section `begin` starts at `at`.
    fn begin(&mut self, begin: &str, at: usize) {
        if Self::defines(begin) {
            self.colors.end_definition();
        }
        match begin {
            "BeginPattern" => self.colors.begin_pattern(),
            "BeginSymbol" => self.colors.begin_symbol(),
            "BeginBrushPattern" => self.colors.begin_brush_art(),
            "BeginPluginObject" => self.plugin_at = Some(at),
            _ => {}
        }
    }

    /// The marker `m` in the top-level section `begin`.
    fn marker(&mut self, begin: &str, m: &str) {
        if let Some((b, e, depth)) = self.nested.as_mut() {
            if closes(b, e, depth, m) {
                self.nested = None;
            }
        } else if Self::defines(begin) {
            self.nested = types::SKIPPED.iter().find(|(b, _)| *b == m).map(|(b, e)| (*b, *e, 0));
        }
    }

    /// The top-level section `begin` of the data `lex` reads ends at `end`.
    fn end(&mut self, begin: &str, lex: &Lexer<'_>, end: usize) {
        if begin == "BeginBrushPattern" {
            self.colors.end_brush_art();
        }
        if Self::defines(begin) {
            self.colors.end_definition();
        }
        if let Some(at) = self.plugin_at.take() {
            self.colors.plugin_object(lex.slice(at, end));
        }
        self.nested = None;
    }

    /// The token `tok`, in the top-level section `section`.
    fn token(&mut self, tok: &Tok<'_>, section: Option<&str>) {
        if self.nested.is_some() || self.plugin_at.is_some() {
            return;
        }
        self.colors.place = match section {
            Some("BeginBrushPattern") => paint::ColorPlace::BrushArt,
            Some("BeginArtStyles" | "BeginArtStyleList") => paint::ColorPlace::Styles,
            _ => paint::ColorPlace::Art,
        };
        self.colors.token(tok.clone());
    }
}

/// What [`swatch_names`] finds: the names, the first art styles section, the raster effects
/// resolution and the [`obj::Names`] to read the data with.
type SwatchNames<'a> = (ShownNames, Option<&'a [u8]>, Option<f64>, obj::Names);

/// The names the gradients and patterns of the editing data `data` get in the document
/// ([`ShownNames`]), with the names its other swatches can have reserved first: Registration, the
/// default swatches of both color modes when the palette the reader keeps is missing or empty, the
/// names that palette gives, the named colors, and the names without a newline of the gradients
/// and patterns. Names come only from what the reader reads: not from the alternates of versioned
/// content, the prolog, resources, sections it skips (such as symbols and the text document) or
/// what follows the trailer. The palette the reader keeps is the last one outside those and the
/// sections it reads on their own. Names that aren't UTF-8 are read in `encoding`. With them, the
/// first art styles section and the raster effects resolution, when the data has them, and the
/// [`obj::Names`] to read the data with, which hold the document's color model and, in a CMYK
/// document, the colors of its named colors, those only symbols' art has too
/// ([`Reader::with_program_header`] adds the header and style colors).
fn swatch_names(data: &[u8], encoding: NameEncoding) -> SwatchNames<'_> {
    let (found, complete) = scan_swatch_names(data, encoding, None);
    if complete { found } else { scan_swatch_names(data, encoding, Some(true)).0 }
}

/// [`swatch_names`] in one pass, and whether it is complete: not when the last color model the data
/// gives is CMYK but comes after content already passed over in another one. `cmyk` is the
/// document's color model when it is known, whatever the data gives.
fn scan_swatch_names(data: &[u8], encoding: NameEncoding, cmyk: Option<bool>) -> (SwatchNames<'_>, bool) {
    /// The sections the reader reads on their own whose definitions and colors it keeps.
    const READ_APART: &[&str] = &["BeginPattern", "BeginBrushPattern", "BeginPluginObject", "BeginArtStyles", "BeginArtStyleList"];
    let mut names = ShownNames::default();
    names.reserve(vectorcraft_color::swatch::REGISTRATION);
    // The reader reads these names again, and keeps the notes on them.
    let mut decoder = obj::Names::new(encoding);
    let mut colors = paint::ColorNames::new(encoding);
    let mut inks = InkScan { colors: paint::ColorNames::inks(encoding), nested: None, plugin_at: None };
    if let Some(cmyk) = cmyk {
        decoder.cmyk = cmyk;
        colors.set_cmyk(cmyk);
        inks.colors.set_cmyk(cmyk);
    }
    // Content was passed over while the color model wasn't CMYK: its inks aren't in `inks`.
    let mut without_inks = false;
    let mut lex = Lexer::new(data);
    // What the reader skips wherever it is (the marker of one of its kind nested in it, its end
    // marker, how many are open inside it, and where reading goes on when it doesn't end), the
    // top-level section being passed over (the first three, and whether the reader reads it on its
    // own), and where the palette being found starts.
    let mut skip: Option<(&str, &str, usize, Option<usize>)> = None;
    let mut section: Option<(&str, &str, usize, bool)> = None;
    let (mut palette_at, mut palette) = (None, None);
    // Where the first art styles section starts, and that section.
    let (mut styles_at, mut styles) = (None, None);
    let mut ppi = document::RasterPpi::default();
    // A pattern's name is the first string of its definition.
    let mut head = false;
    // ASCII85 data in comment lines is skipped past, as the reader skips it.
    let mut dictionaries = ops::Dictionaries::default();
    // The scan's state where the versioned content being skipped starts, to go back to.
    let mut versioned = None;
    loop {
        let before = lex.offset();
        let Some(t) = lex.next_token() else {
            // Versioned content that doesn't end is read whole, as the reader reads it.
            match skip.take() {
                Some((.., Some(at))) => {
                    lex.seek(at);
                    dictionaries = versioned.take().unwrap_or_default();
                    continue;
                }
                _ => break,
            }
        };
        let markers = skip.map(|s| (s.0, s.1)).or(palette_at.map(|_| ("", "EndPalette"))).or(section.map(|s| (s.0, s.1)));
        dictionaries.pass(&t.tok, &mut lex, markers);
        match &t.tok {
            Tok::Comment(c) => {
                let line = String::from_utf8_lossy(c);
                let m = marker(&line);
                if let Some((begin, end, depth, _)) = skip.as_mut() {
                    if closes(begin, end, depth, m) {
                        skip = None;
                    }
                } else if let Some(at) = palette_at {
                    if m == "EndPalette" {
                        palette = Some(lex.slice(at, before));
                        palette_at = None;
                    }
                } else if m.starts_with("Alternate_Content") && section.is_none_or(|s| s.3 || s.0 == "BeginSymbol") {
                    skip = Some(("Begin_Content_if_version_gt", "End_Versioned_Content", 0, Some(lex.offset())));
                    versioned = Some(dictionaries.clone());
                } else if m == "%BeginProlog" {
                    skip = Some(("", "%EndProlog", 0, None));
                } else if m == "%BeginResource" {
                    skip = Some(("", "%EndResource", 0, None));
                } else if let Some((begin, end, depth, _)) = section.as_mut() {
                    inks.marker(begin, m);
                    if closes(begin, end, depth, m) {
                        if let Some(at) = styles_at.take().filter(|_| *begin == "BeginArtStyles") {
                            styles = Some(lex.slice(at, before));
                        }
                        inks.end(begin, &lex, before);
                        section = None;
                    }
                } else if m == "BeginPalette" {
                    palette_at = Some(lex.offset());
                } else if let Some((begin, end)) = types::SKIPPED.iter().find(|(b, _)| *b == m) {
                    section = Some((begin, end, 0, READ_APART.contains(begin)));
                    head = m == "BeginPattern";
                    inks.begin(begin, lex.offset());
                    if m == "BeginArtStyles" && styles.is_none() {
                        styles_at = Some(lex.offset());
                    }
                } else if let Some(model) = cmyk_model(&line) {
                    if cmyk.is_none() {
                        decoder.cmyk = model;
                        colors.set_cmyk(model);
                        inks.colors.set_cmyk(model);
                    }
                } else if matches!(m, "%PageTrailer" | "%Trailer") {
                    break;
                }
                continue;
            }
            // A palette's names are those of the palette kept, as the palette reads them.
            _ if skip.is_some() || palette_at.is_some() || section.is_some_and(|s| !s.3 && s.0 != "BeginSymbol") => continue,
            Tok::Str(s) | Tok::Hex(s) if std::mem::take(&mut head) => {
                let text = decoder.paint_bytes(s, obj::ReadAs::PATTERN);
                if obj::paint_shown_whole(&text) {
                    names.reserve(&text);
                }
            }
            _ => {}
        }
        if section.is_none() {
            ppi.token(&t.tok);
        }
        if decoder.cmyk {
            inks.token(&t.tok, section.map(|s| s.0));
        } else {
            without_inks = true;
        }
        if section.is_none_or(|s| s.3) {
            colors.token(t.tok);
        }
    }
    colors.gradients.iter().filter(|n| obj::paint_shown_whole(n)).for_each(|n| names.reserve(n));
    let palette = palette.map(|p| super::palette::palette(p, &mut decoder)).unwrap_or_default();
    if palette.is_empty() {
        for mode in [ColorMode::Rgb, ColorMode::Cmyk] {
            let (swatches, groups) = vectorcraft_color::default_swatches(mode.model());
            for g in &groups {
                names.reserve(&g.name);
                g.swatches.iter().for_each(|s| names.reserve(&s.name));
            }
            swatches.iter().for_each(|s| names.reserve(&s.name));
        }
    }
    palette.own_names().for_each(|n| names.reserve(n));
    colors.names.iter().for_each(|n| names.reserve(n));
    let complete = !(decoder.cmyk && without_inks);
    ((names, styles, ppi.found, inks.colors.into_names(&palette)), complete)
}

/// What the brushes and brush art read so far give a brushed stroke.
#[derive(Default)]
struct BrushesKept {
    /// The counts of brushes and art sections when this was worked out.
    read: (usize, usize),
    /// Which of [`Reader::brush_drafts`] are kept as brushes.
    kept: Vec<bool>,
    /// Which of them an object has opened with: these stay kept, whatever is read after.
    taken: Vec<std::cell::Cell<bool>>,
    /// What is worked out about the sections of [`Reader::brush_art`] that brushes use, by name, each
    /// once ([`super::brush::note_art`]): a section that replaces another takes the other's out.
    art: HashMap<String, super::brush::BrushArt>,
}

/// What the pages the art may be compared with are worked out from: the move into the document,
/// the number of artboards, the first artboard and the art's bounding box.
type PageSources = (Option<Affine>, usize, Option<Rect>, Option<Rect>);

struct Reader<'a> {
    lex: Lexer<'a>,
    stack: Vec<V>,
    /// Where the `[` marks are on the stack, innermost last (some may have gone with operands).
    marks: Vec<usize>,
    gs: GState,
    frames: Vec<Frame>,
    path: BezPath,
    /// The kind of the anchor each segment of `path` ends on, in order: smooth for a lower-case
    /// segment operator, corner for an upper-case one (version 7 specification §5.3.2).
    path_kinds: Vec<AnchorKind>,
    points: usize,
    /// The path is a clipping path (`W`).
    clip_next: bool,
    doc: Document,
    to_doc: Option<Affine>,
    cropmarks: Option<Rect>,
    artboards: Vec<document::AiArtboard>,
    /// The index in `artboards` of the active artboard (`CropAreaActive`).
    active_board: Option<usize>,
    /// The user the header's `%%For` names.
    author: Option<String>,
    /// The custom colors the header's `%%CMYKCustomColor` and `%%RGBCustomColor` define.
    custom_colors: Vec<Named>,
    /// The names of those colors as the header writes them, the ones `custom_colors` leaves out or
    /// has under a shorter name included: at most as many as `custom_colors` holds.
    listed_inks: Vec<String>,
    /// The reader leaves out a header custom color because the list fills up or it cannot read a name.
    custom_colors_left_out: bool,
    /// The last header comment defined custom colors (CMYK when true), which a `%%+` line continues.
    custom_more: Option<bool>,
    /// The last header comment, when its string goes on in a `%%+` line.
    open_comment: Option<directives::OpenComment>,
    /// How many of the header's custom colors have a name that no line ends.
    unended_strings: usize,
    /// The header ended (`%%EndComments`).
    header_done: bool,
    /// The `/Document` dictionary's variable library.
    variables: VariableRead,
    /// The Objects on Path records of the `/Document` dictionary and the ids of the objects.
    on_path: on_path::OnPath,
    /// The Image Trace object whose source image was read last ([`Reader::end_trace`]).
    trace: Option<trace::PendingTrace>,
    /// The last live tracing named, and the file's name for it, which goes to its drawn look when
    /// that stands for it.
    trace_name: Option<(NodeId, String)>,
    /// The Live Paint group whose source paths were read last ([`Reader::end_live_paint`]).
    live_paint: live_paint::LivePaints,
    /// The linked images whose pixels aren't in the data (`XF`), in reading order: they show a
    /// placeholder.
    placeholder_images: Vec<NodeId>,
    /// The perspective grid of the `/Document` dictionary.
    perspective: perspective::Perspective,
    /// The Asset Export collection of the `/Document` dictionary and the ids of the objects.
    assets: assets::Assets,
    /// The ICC profile of the `/Document` dictionary.
    profile: profile::ProfileRead<'a>,
    /// The keys of the images whose samples are RGB, which have no profile of their own.
    rgb_rasters: HashSet<String>,
    /// The groups of non-native art ([`Reader::foreign_art`]), by their ids, and what a compound path
    /// has of such art without its group.
    foreign_groups: HashMap<NodeId, profile::Foreign>,
    /// The objects in the tiles of placed PDFs' patterns that the document takes, by their ids
    /// ([`Self::finish`]).
    foreign_tiles: HashMap<NodeId, profile::ForeignColors>,
    /// The notes of an opacity mask's art while its block ends ([`Self::end_mask`]): its frame is closed, and its
    /// dictionary, which says whether the mask is enabled, is still open. `None` at any other time.
    closed_mask_notes: Option<Vec<&'static str>>,
    gradients: HashMap<String, Gradient>,
    /// The names the gradients and patterns get in the document, by their names in the file.
    global_names: ShownNames,
    gradient_def: Option<GradientDef>,
    instance: Option<Instance>,
    /// The next fill or stroke gradient, with an error for an instance whose paint was unreadable.
    pending_fill: Option<Result<Paint, ()>>,
    pending_stroke: Option<Result<Paint, ()>>,
    /// The named colors defined by color operators and image separation inks.
    spots: Vec<Named>,
    /// The named colors used by mesh corners, each with the tints that the meshes' points have it at, after
    /// color operators and image inks.
    mesh_spots: Vec<Named>,
    /// The colors gradient stops name. A stop doesn't say whether its color is a spot or global
    /// process color, so these follow color operators, image inks, and mesh corner colors.
    stop_spots: Vec<Named>,
    raster: Option<Raster>,
    /// An image was dropped or replaced before it finished.
    images_incomplete: bool,
    /// The content of a placed PDF was left out.
    foreign_incomplete: bool,
    /// The samples of the image being read are on `%_` lines (`%_%%BeginData`, or hex digits up to
    /// `%_%AI5_EndRaster`): it is the copy of a styled object there, as the other objects on those
    /// lines are.
    image_hidden: bool,
    /// The file `XG` names for the image after it (`XF`), until an image is read.
    image_link: Option<String>,
    /// The placed file being read (`%AI5_BeginPlace` … `~`).
    place: Option<Place>,
    /// The placed files just read, until the dictionary after each: at most one for each depth of
    /// frames, the innermost last.
    placed_tails: Vec<PlacedTail>,
    /// The last object read is the last child of the innermost frame, and nothing started since.
    after_object: bool,
    /// The last object was left out, and its dictionary and style marker can still follow.
    after_unread_object: bool,
    /// An envelope's plugin `XP`, or that of a blend that wasn't made live, was just read, and the
    /// style marker of the object it ended ([`Reader::style_marker`]) may follow. The id of its drawn
    /// art, or of the last child of the innermost frame after a blend, and what ended.
    plugin_ended: Option<(NodeId, types::PluginEnded)>,
    /// The last object read is an image, or one that isn't read ([`Self::unread_image_tail`]), and only the
    /// operators that end its raster (`XH`, `Xr`, `N`, or an image mask's `F`) came since: its name, opacity
    /// mask and style marker still follow.
    image_tail: bool,
    /// The image of [`Self::image_tail`] is a 1-bit image mask, colorized with the fill in effect
    /// until the operator after its `%AI5_EndRaster` says otherwise: `N` leaves it black. An image that
    /// isn't read may be one.
    mask_tail: bool,
    /// The images whose alpha channel became their opacity mask.
    alpha_masked: HashSet<NodeId>,
    /// The images with a Warp or Transforms whose drawn look holds their shadows, glows, feathers and
    /// blurs too.
    shadows_in_look: HashSet<NodeId>,
    nodes: usize,
    /// How many `nodes` there may be.
    node_room: types::NodeRoom,
    /// What layers that show have that this reader doesn't read (errors).
    unsupported: BTreeSet<String>,
    /// Operators the reader doesn't know on layers that show.
    unknown: BTreeSet<String>,
    /// What layers that don't show have that this reader doesn't read.
    hidden_unread: BTreeSet<String>,
    unread: UnreadMarks,
    /// The art boxes (symbol space) of symbols whose definition can be measured but not read
    /// whole, by their name in the file: their instances come in as the page draws them.
    symbol_bounds: HashMap<String, Rect>,
    /// The symbols read, by their name in the file → their name in the document.
    symbol_names: HashMap<String, String>,
    /// The variants among the symbols read, by their name in the document, with the symbols they
    /// name as the file does ([`Reader::keep_variants`]).
    symbol_variants: Vec<(String, vectorcraft_doc::SymbolVariant)>,
    /// The heads of the arrowhead symbols the art styles' strokes name, by the symbol's name in
    /// the file (`None`: not a symbol read, or not one read as a head), read with the styles
    /// ([`Reader::read_arrowheads`]).
    arrowheads: HashMap<String, Option<Arc<CustomArrowhead>>>,
    /// The names the symbols read have in the document, and for each name read more than once,
    /// the number its next copy is tried with.
    symbol_taken: HashSet<String>,
    symbol_suffix: HashMap<String, usize>,
    /// The art boxes (symbol space) of symbols read, by their name in the file, once measured for
    /// an instance that comes in as the page draws it.
    symbol_art_bounds: HashMap<String, Option<Rect>>,
    /// The objects with ids in the art of the symbols read, by the symbol's name in the document.
    symbol_parts: HashMap<String, dynamic::Parts>,
    /// The paths of those that are type with a drawn look that shows beside it ([`Self::looks_beside`]), by
    /// the symbol's name in the document.
    symbol_type_looks: HashMap<String, HashSet<Vec<u32>>>,
    /// The symbol list's names, in the Symbols panel's order (`%AI24_BeginSymbolList`).
    symbol_list: Option<Vec<String>>,
    /// The symbols read were checked for instances of symbols the file doesn't have.
    symbols_checked: bool,
    /// This reader reads a symbol's definition (see [`Reader::define_symbol`]).
    symbol: Option<SymbolHead>,
    /// Depth shared by pattern and symbol readers.
    subreader_depth: usize,
    /// The operator just read ends the placed file ([`Reader::end_place`]).
    place_ended: bool,
    pending_unread_fill: bool,
    pending_unread_stroke: bool,
    /// The header's bounding boxes and template box.
    bbox: Option<[f64; 4]>,
    hires: Option<[f64; 4]>,
    template: Option<[f64; 4]>,
    /// Colours set in each model, when the header doesn't say the document's.
    cmyk_colors: usize,
    rgb_colors: usize,
    color_model: Option<bool>,
    /// The data's own header says it is a CMYK document's. [`Self::color_model`] is also `Some` for a
    /// mode the data is read again in ([`with_known_black`]).
    cmyk_header: bool,
    warnings: Vec<String>,
    /// Objects read as their drawn look (several fills or strokes, effects, brushes).
    drawn_looks: usize,
    /// The objects on `%_` lines read as their drawn look: counted in [`Reader::drawn_looks`] once an
    /// object around them comes in as itself with them in it.
    inner_looks: HashSet<NodeId>,
    /// The objects read as their drawn look in the art of [`Reader::brush_art`], by name: counted in
    /// [`Reader::drawn_looks`] once a brush that is kept uses the art.
    brush_art_looks: HashMap<String, usize>,
    /// The brush art sections with appearance left out, by name.
    brush_art_appearance_left_out: HashSet<String>,
    /// The brush art sections with objects past the limit of [`Self::style_room`], by name.
    brush_art_styles_past_limit: HashSet<String>,
    /// The objects read as their drawn look in the art of the patterns kept, by the name the document
    /// has the pattern by: a pattern defined again counts only its last definition.
    pattern_looks: HashMap<String, usize>,
    /// The patterns kept whose tiles lost appearance, by the name the document has the pattern by: a
    /// pattern defined again counts only its last definition.
    pattern_appearance_left_out: HashSet<String>,
    /// The patterns kept with objects past the limit of [`Self::style_room`], by the same names.
    pattern_styles_past_limit: HashSet<String>,
    /// Nodes read from `%_` lines, but for the objects that came in in place of their drawn look and
    /// what those hold, apart from its text slots ([`Self::kept_type`]).
    hidden_ids: HashSet<NodeId>,
    /// The blend part each object's dictionary names (`ShapeBlendPathType`, `ShapeBlendPathID`).
    blend_roles: super::blend::Roles,
    /// A blend's record being read from the `%` lines after its `XP`: its length and hex digits.
    blend_record: Option<(usize, Vec<u8>)>,
    /// The brushed path of a version 8 file whose record is being read from the `%` lines after its `XP`.
    brushed_path: Option<brushed_path::PendingBrushedPath>,
    /// How many more objects blends may lay out in this import ([`super::blend::live_blend`]).
    blend_budget: usize,
    /// The blends that wait for the type of their key objects ([`super::blend::TypedBlend`]).
    typed_blends: Vec<super::blend::TypedBlend>,
    /// [`Structure::drawn_steps`].
    drawn_steps: super::blend::DrawnSteps,
    /// Those of the blends in symbols that a symbol's art can't have ([`Reader::define_symbol`]): the scale
    /// the file declares may still come, also after its layers.
    barred_steps: super::blend::DrawnSteps,
    /// The objects copied for the steps the blends of the symbols make themselves
    /// ([`super::blend::StepRoom::copies`]).
    step_copies: Vec<(NodeId, NodeId)>,
    /// The document's names of the symbols read that hold a blend that kept its drawn steps.
    symbol_blends_drawn: std::collections::HashSet<String>,
    /// The document's names of the symbols read, each with the notes on its art, until the symbols are
    /// checked ([`Reader::note_kept_symbols`]).
    symbol_notes: Vec<(String, Vec<String>)>,
    /// The symbol names whose artwork lost appearance.
    symbol_appearance_left_out: HashSet<String>,
    /// The names of the symbols with objects past the limit of [`Self::style_room`].
    symbol_styles_past_limit: HashSet<String>,
    /// What was found out about the groups that blend records were read after.
    blend_art: BlendArt,
    /// The group on `%_` lines an envelope's dictionary just took (see [`Reader::drop_envelope_art`]).
    envelope_art: Option<Node>,
    /// Whether an object shows where the `Xw` state around it doesn't say: an envelope's source type,
    /// hidden beside the envelope's drawn art, and the art of text that was never updated, which is
    /// read with a state of its own ([`ops::show_look_members`]).
    own_states: HashMap<NodeId, bool>,
    /// Which lock directive each locked object inherited. A drawn look can carry one lock on many
    /// objects even though only the outer replacement group should keep it.
    lock_origins: LockOrigins,
    lock_serial: u64,
    /// The objects the reader makes where the file has none ([`Reader::joined`]) that hold nothing
    /// shown: that they show says nothing of the `Xw` state around them.
    joined_hidden: HashSet<NodeId>,
    /// The envelope dictionaries whose `AIDeformArtKey` block (`X=` … `X+`) is being read, as how
    /// many frames were open with each one innermost, innermost last. The block's art is art: a
    /// dictionary in it is read as it is in a container ([`Reader::end_obj`]).
    envelope_blocks: Vec<usize>,
    /// Envelopes waiting for their drawn art, innermost last.
    envelopes: Vec<PendingEnvelope>,
    /// How many more envelopes and images, paths and text objects with a Warp this import may draw to
    /// check ([`super::envelope::drawn_alike`]).
    envelope_checks: usize,
    /// How far the live envelopes read so far draw from their drawn art ([`super::envelope::Spent`]).
    envelope_spent: super::envelope::Spent,
    /// [`Self::pages_in_doc`] as last worked out, with what it was worked out from.
    page_cache: Option<(PageSources, Arc<[Rect]>)>,
    /// How many more objects whose strokes have dashes aligned to corners or one centered width
    /// array this import may draw to check ([`super::MAX_DASH_CHECKS`]).
    dash_checks: usize,
    /// What this import may still spend checking paths drawn with their brushes.
    brush_checks: super::brush::ChecksLeft,
    /// What this import may still spend on comparing the outlines that Zig Zag and Pucker & Bloat
    /// draw with the drawn looks', and what the compared objects draw.
    outlines: ops::OutlineChecks,
    /// How much more work this import may do comparing colors with drawn looks
    /// ([`super::brush::MAX_LOOK_COMPARISONS`]).
    look_comparisons: usize,
    /// How much more work this import may do on finding the areas that compound paths with type and several clipping paths
    /// in compound paths clip to ([`containers::MAX_TYPE_CUT_WORK`]).
    type_cut_work: usize,
    /// How many more points the effects on single paths of compound paths may take or make in this import
    /// ([`containers::MAX_RESHAPED_POINTS`]).
    reshaped_points: usize,
    /// The drawn looks of the objects read live in the object on `%_` lines being read
    /// ([`member_looks`]).
    member_looks: member_looks::MemberLooks,
    /// What the placed PDFs in symbols may still take in this read.
    symbol_pdfs: art::SymbolPdfs,
    /// The images of the placed PDFs outside symbols in this read.
    placed_images: art::PlacedPdfImages,
    /// The patterns and spot inks of the placed PDFs read. `None` for a reader that doesn't keep
    /// them: what a placed PDF paints with a pattern is unpainted, and the colors of its spot inks
    /// aren't linked.
    placed_parts: Option<placed_pdf::PlacedParts>,
    /// How many more objects with a Transform that makes copies this import may draw to check, and
    /// how much those may hold ([`super::CopyChecks`]).
    copy_checks: super::CopyChecks,
    /// How much more this import may check objects whose effect moves more than their outline
    /// ([`super::MAX_MOVE_CHECKS`]).
    move_checks: usize,
    /// How many more distances this import may work out to find whether Warps and Twists are measured
    /// with an object's strokes ([`ops::MAX_FILE_LOOK_PAIRS`]).
    look_pairs: usize,
    /// Whether this reader reads only what comes before the first layer (swatches, brushes, styles,
    /// symbols) for a file whose layers another reader reads: it makes no more checks once it
    /// reaches the layers, so it spends none of theirs.
    defs_only: bool,
    /// Whether what this reader reads goes through [`Self::finish`], which settles the colors of
    /// non-native art ([`profile::IntoProfile`]).
    finishes: bool,
    /// The color mode is that of another document, until the header gives one: reading stops at a
    /// header that gives the other mode ([`document::read_definitions`]).
    mode_assumed: bool,
    /// Whether a pattern was left out because its tile holds type, which only the import of a file's
    /// layers makes ([`Self::defs_only`]).
    typed_tile_left_out: bool,
    /// The text objects read with a Warp ([`super::envelope::WarpedType`]).
    warped_type: Vec<super::envelope::WarpedLook>,
    /// The place of each of `warped_type`, by its slot's id.
    warped_slots: HashMap<NodeId, usize>,
    /// The text objects whose style has dashes aligned to corners or an Art brush, no more than there
    /// were checks left for ([`super::envelope::WarpedType::settle_dashed`]).
    dashed_type: Vec<super::envelope::DashedLook>,
    /// The drawn looks of objects that came in with their appearance in the art of opacity masks, by the
    /// objects' ids ([`super::envelope::WarpedType::settle_masked`]). None holds an object of these or a
    /// text slot.
    masked_looks: BTreeMap<NodeId, Node>,
    /// How much more the looks in `masked_looks`, those of copied objects included, and the looks of warped
    /// type with some of those put back in them, may hold in all, as a copy of each would count toward the
    /// objects read ([`types::NodeRoom`]).
    looks_room: usize,
    /// The room for the graphic styles that the objects take, those of definitions included.
    style_room: types::StyleRoom,
    /// The drawn looks of parts that came in with their appearance, by the parts' ids, except for those
    /// kept in [`Reader::masked_looks`]. Used when the compound path ends ([`Reader::take_parts_look`],
    /// [`Reader::parts_beside_drawn`]).
    /// Each took one of the import's checks. Those of parts that no compound path took go unused.
    part_looks: BTreeMap<NodeId, compound_looks::PartLook>,
    /// The drawn looks in the places of parts of compound paths, for the compound path not to paint them as its
    /// live parts ([`Reader::parts_beside_drawn`]).
    drawn_parts: HashSet<NodeId>,
    /// The last compound path in an opacity mask that its parts' looks took the place of, until the marker of
    /// an object with a drawn look of its own ([`Reader::put_compound_back`]).
    replaced_compound: Option<compound_looks::Replaced>,
    /// The envelopes of type read with their drawn art, settled once the type is laid out
    /// ([`super::envelope::TypedEnvelope`]).
    typed_envelopes: Vec<super::envelope::TypedEnvelope>,
    /// The live envelopes made so far and the drawn art each took the place of
    /// ([`Structure::envelopes_drawn`]).
    envelopes_drawn: Vec<(NodeId, Node)>,
    /// A group, a plug-in group, a blend or non-native art just ended, its state (`Xy`, `Xd`, `XW`) not
    /// yet read: also after its dictionary (its name, its opacity mask and the mask's art) and a stroke style.
    group_ended: bool,
    /// The object that just ended, also after its dictionary, after text of an older format version
    /// with no art, and after the `9 () XW` that ends a drawn look, until an operator other than
    /// `Ae` comes: a plug-in's `XP` right after it ends the plug-in group whose drawn art it is.
    look_ended: Option<NodeId>,
    /// The drawn group or live envelope of the plug-in group whose `XP` was read last.
    plugin_group: Option<NodeId>,
    /// The brushed path of a version 8 file that was read last, or its drawn look, and how many of its last
    /// object tags are those of the group whose place it took. Tags that it gets itself go before them.
    group_tags: Option<(NodeId, usize)>,
    /// A gradient mesh just ended (`/End X!`), its own state (`Xy`) not yet read: also after its
    /// dictionary (its name, its opacity mask and the mask's art).
    mesh_ended: bool,
    /// A layer's own state (`Xy` after its art, before `LB`), until something says the art moves on.
    layer_state: Option<ObjectState>,
    /// The state a mesh, blend or plug-in group had before an `Xy` right after its end, which is the
    /// layer's instead when the layer's `LB` follows rather than their own `6 () XW`, and the object's id.
    mesh_undo: Option<(NodeId, ObjectState)>,
    /// The state a layer's last group, compound path, symbol instance, envelope or blend had before
    /// an `Xy` or `Xd` right after its end, which is the layer's instead when the layer's own
    /// `7 () XW` follows, and the object's id.
    container_undo: Option<(NodeId, ObjectState)>,
    /// The fills of compound clipping paths whose subpaths paint differently, as compound paths of their own (drawn
    /// under what they clip).
    clip_fills: HashSet<NodeId>,
    /// Clipping flags cleared when a clipping group's paths join a compound path that does not clip.
    cleared_group_clips: HashSet<NodeId>,
    /// The clipping groups in compound paths that hold several clipping paths and nothing that those clip.
    clip_stacks: HashSet<NodeId>,
    /// The opacity masks of compound paths, and of the fills read apart from them, that were over all their paths in them.
    whole_masks: HashMap<NodeId, OpacityMask>,
    /// Groups closed as an object's drawn look (`9 () XW`).
    looks: HashSet<NodeId>,
    /// How many times, so far, the art had something that didn't come in with its own outline:
    /// something that isn't read, an object that kept its drawn look, a placed file, a blend or an
    /// envelope that didn't come in live (or did in a compound path), another plug-in's group, type used
    /// as a mask that doesn't clip, or paths beside type that lost an opacity mask. A hidden one, one in
    /// a hidden group and one in a disabled opacity mask don't count, except such an envelope, such type
    /// and an operator the reader doesn't know beside a hidden object. One that a clipping path clips
    /// does: it is missing where it shows. [`Frame::unread`] has only what isn't read, by
    /// the object on the layer that holds it, for the page's art to take that object's place.
    skipped: usize,
    /// How many of those, so far, are left out of the art and in no [`Frame::unread`]: images, a
    /// placed PDF's art, type with no story, an opacity mask that isn't read whole, and the unread
    /// pattern of a hidden member of a compound path. A mask with one of them in its art isn't read
    /// whole.
    left_out: usize,
    /// The groups (compound paths, clipping groups and text that was never updated too) with
    /// something [`Self::skipped`] in them, at any depth, and those that are such a thing
    /// themselves (a placed PDF's art, the drawn art of a blend or an envelope, another plug-in's
    /// group), that have an opacity mask that is on and isn't read whole, or that type will clip
    /// ([`Self::type_clips`]). A group's own fills and strokes paint its members' outlines, so
    /// one of these keeps its drawn look when its style has any ([`Self::style_marker`]). Also
    /// records paths with a fill or stroke that couldn't be read, for version 8 brushed paths.
    partly_read: HashSet<NodeId>,
    /// What the copies read so far ([`Self::reads_copies`]) lack of what their drawn looks show, where the look
    /// of none of them stands for it. Hidden objects don't count, as in [`Self::skipped`].
    missing: types::Missing,
    /// The copies that lack some of that: with any style that doesn't give it back, their drawn look
    /// stays ([`Self::style_marker`]).
    missing_in: HashMap<NodeId, types::MissingIn>,
    /// Straight `(N) *` guide paths painted directly on a layer, by id: their two points in art
    /// space. [`Reader::finish`] makes the ruler guides among them guides of their layer.
    ruler_guides: HashMap<NodeId, (Point, Point)>,
    /// Legacy compound member groups, even when followed by the generic `9 () XW` marker.
    compound_groups: HashSet<NodeId>,
    /// Groups of a text object and its look (see [`Self::style_marker`] and, for the art of an opacity
    /// mask, [`Self::end_mask`]), which aren't a look, each with the text object's slot id.
    text_looks: HashMap<NodeId, NodeId>,
    /// [`Structure::looks_beside`].
    looks_beside: HashMap<NodeId, NodeId>,
    /// [`Structure::type_left_plain`]: the [`TypeLeftPlain::beside`] list of each slot.
    type_left_plain: HashMap<NodeId, Vec<NodeId>>,
    /// How many more slots the [`TypeLeftPlain::beside`] lists of `type_left_plain` may hold in all.
    type_beside: usize,
    /// The text slots in [`Self::hidden_ids`] that came in with an object that replaced or joined its
    /// drawn look (see [`Self::style_marker`]), in a live blend's keys, or as the source type of an
    /// envelope with drawn art: the look of an object around them keeps them. They
    /// stay in `hidden_ids`, by which a story also written plainly loses its copy on `%_` lines.
    kept_type: HashSet<NodeId>,
    /// Objects followed by samples of the pen (`(…) Xt n XD`), which aren't read: such an object
    /// whose style has a Calligraphic brush that varies with the pen keeps its drawn look (see
    /// [`Self::style_marker`]).
    pen_samples: HashSet<NodeId>,
    /// The last object whose dictionary says how far it is turned (`BBAccumRotation`: radians,
    /// counterclockwise in art space), with that angle: not a number for one that isn't read.
    turned: Option<(NodeId, f64)>,
    /// The gradient mesh being read (`/Mesh X!` … `/End X!`), and whether it started on a `%_` line.
    mesh: Option<(super::mesh::MeshReader, bool)>,
    /// The bytes of swatch names that the points of the gradient meshes read so far hold, those in
    /// definitions included ([`super::mesh::MAX_LINK_BYTES`]).
    mesh_link_bytes: usize,
    /// [`Structure::mixed_inks`].
    mixed_inks: bool,
    /// A paint that waited for the black of the color mode ([`types::UNSET_BLACK`]) was left out of
    /// the art read because it differed from another ([`Self::clip_union`]).
    unset_black_dropped: bool,
    /// The modes of the layers' clipping paths read as one ([`Self::clip_intersection`]) before the
    /// color mode was known.
    clips_shared: types::SharedIn,
    /// The modes in which definitions left out for such clipping paths can be read.
    left_out_shared: types::SharedIn,
    /// The data sets a fill or stroke to the black of a CMYK document ([`types::default_black`]).
    cmyk_black_set: bool,
    /// The data sets a fill or stroke to the black of an RGB document.
    rgb_black_set: bool,
    /// The art styles (`%AI9_BeginArtStyles`), by name.
    styles: HashMap<String, super::style::ArtStyle>,
    /// The raster effects resolution the art styles' blurs are read at, found before the
    /// `/Document` that gives it ([`document::RasterPpi`]).
    styles_ppi: f64,
    /// The style list (`%AI9_BeginArtStyleList`): the Graphic Styles panel's names, in its order.
    style_list: Vec<Vec<u8>>,
    /// `None` until the style list is read; then whether it holds something other than white space,
    /// whether or not that reads as names.
    style_list_filled: Option<bool>,
    /// The objects read as themselves with the style their `1 (style) XW` names: their id and the
    /// style's name, as written.
    style_links: Vec<(NodeId, String)>,
    /// The swatches (`%AI5_BeginPalette`).
    palette: super::palette::Palette,
    /// See [`Structure::restyled`]: the whole boxes, by the objects' ids.
    restyled: Vec<(NodeId, Rect)>,
    /// See [`Structure::restyled_instances`].
    restyled_instances: Vec<NodeId>,
    /// See [`Structure::placeholders`].
    placeholders: Vec<(NodeId, Rect)>,
    /// See [`Structure::placed_elsewhere`].
    placed_elsewhere: Vec<(NodeId, Affine)>,
    /// See [`Structure::placed_pages`].
    placed_pages: Vec<PlacedPage>,
    /// See [`Structure::placed_eps`].
    placed_eps: Vec<PlacedEps>,
    unread_elsewhere: Vec<(NodeId, Rect)>,
    /// See [`Structure::unread_links`]: each with where the top-level object it is in starts in the data, `None` for one
    /// directly in a layer.
    unread_links: Vec<(Option<usize>, UnreadLink)>,
    /// Where the top-level objects start that hold a placed file that isn't read and isn't one of those.
    unlinked: HashSet<usize>,
    /// See [`Structure::type_fills`].
    type_fills: TypeFills,
    /// A `/ForeignObject`'s `/Data`: its PDF as ASCII85 in comment lines, until the object closes.
    foreign_data: Option<Vec<u8>>,
    /// The page ended: what follows isn't art.
    done: bool,
    /// The dictionary closed last was opened on a `%_` line.
    obj_hidden: bool,
    /// The names of text objects, by their slot's id.
    slot_names: HashMap<NodeId, String>,
    /// The painted frame just read, of the text object whose dictionary is open, and whether its art
    /// sets a transparency of its own.
    painted_frame: Option<(Node, bool)>,
    /// [`Self::painted_frame`] of each text object, by its slot's id.
    painted_frames: HashMap<NodeId, (Node, bool)>,
    /// The transparency (opacity, blending mode, isolation and knockout shape) that each text object of
    /// `painted_frames` had before it took on its groups' ([`Self::ungrouped_type`]), by its slot's id.
    ungrouped_looks: HashMap<NodeId, (f32, BlendMode, bool, bool)>,
    /// The painted frame of each text object in the symbols' art, as an empty text object in it
    /// ([`Self::keep_symbol_frames`]), by its slot's id.
    symbol_frames: HashMap<NodeId, Box<vectorcraft_doc::TextObject>>,
    /// [`Structure::slot_frames`].
    slot_frames: HashMap<NodeId, Option<BezPath>>,
    /// [`Structure::type_clips`].
    type_clips: HashMap<NodeId, NodeId>,
    /// The frames of type in linked areas used as a mask, each with its thread's first frame: they
    /// are one clipping path ([`Self::group_linked_type`]), or one member of a compound clipping path
    /// ([`Self::type_shape`]).
    linked_clips: HashMap<NodeId, NodeId>,
    /// The type used as a mask that went out of wraparound text ([`Self::end_wraparound`]), each with the group of the
    /// other objects of that text, until the container around them ends.
    wrapped_masks: HashMap<NodeId, NodeId>,
    /// The clipping paths that stop clipping, with a warning, where there are otherwise too many to nest: paths left of a
    /// compound clipping path whose type doesn't clip ([`Self::without_type_clips`], [`Self::take_deep_linked_members`]),
    /// and copies of the clipping paths in wraparound text ([`Self::clips_out_of_wraparound`]).
    spare_clips: HashSet<NodeId>,
    /// The copies of the clipping paths in wraparound text ([`Self::clips_out_of_wraparound`]).
    wrap_clips: HashSet<NodeId>,
    /// The groups of wraparound text whose references don't reach all the type masks that went out of it.
    shared_type_stand_ins: HashSet<NodeId>,
    /// The groups of wraparound text that keep other objects and whose type masks that went out of it paint nothing.
    /// Hiding such a group leaves the masks clipping.
    unpainted_type_groups: HashSet<NodeId>,
    /// The groups that stand for a masked layer's art or for a sublayer in it ([`Self::layer_mask`]).
    layer_marks: HashMap<NodeId, LayerMark>,
    /// The groups with an XML id, and those that an asset lists or may list: they stay in the document
    /// ([`Self::layer_mask`]).
    referred_groups: HashSet<NodeId>,
    /// The groups that stand for a layer's art or for a sublayer, as their marks say, while they may be
    /// Objects on Path groups ([`Self::waits_for_records`]).
    waiting_groups: HashMap<NodeId, LayerMark>,
    /// Has the outermost open layer, or the open opacity mask, had type that can wrap around the objects above it:
    /// area type, or a text slot, whose kind isn't known yet?
    type_in_layer: bool,
    /// The transparency that each legacy text object in a compound path was painted with, or was given after the text that
    /// was never updated whose whole art it is, while it has none from a container. Under a second opacity mask that needs a
    /// group, the group's ([`Self::group_masked`]).
    type_looks: HashMap<NodeId, types::PartState>,
    /// The groups made for a second opacity mask of such a text object ([`Self::group_masked`]): each stands for the type in
    /// it, also once it has a transparency from a container.
    masked_types: HashSet<NodeId>,
    /// The legacy text objects that are a whole compound clipping path each ([`Self::type_compound`]).
    type_compounds: HashSet<NodeId>,
    /// The clipping paths and clipping text objects in text that was never updated that were painted with a transparency
    /// carried over from before it, and how many such texts it was set in ([`Self::note_carried_look`]).
    carried_looks: HashMap<NodeId, usize>,
    /// What the type and paths of the clipping paths made of a compound path with type paint, by the
    /// id of the group that clips ([`Self::type_compound`]). For a compound clipping path with type that
    /// doesn't clip, the type and the path's fill.
    type_paints: HashMap<NodeId, containers::TypePaint>,
    /// The paths of each compound path that is a group with type that doesn't clip, and the type painted
    /// with their transparency, by the group's id, while no transparency was written after it
    /// ([`Self::replace_paths_transparency`]). The parts of one that is a group with drawn looks of some
    /// ([`Self::keep_part_states`]) as well.
    paths_beside_type: HashMap<NodeId, containers::PathStates>,
    /// The entry of `paths_beside_type` that the transparency written last took out, with its group.
    paths_undo: Option<(NodeId, containers::PathStates)>,
    /// The opacity masks of the containers in a compound path with type whose parts share one, by the
    /// container's last part, from the innermost container out, each with the number of its parts
    /// ([`Self::parts_take_mask`]).
    masked_parts: HashMap<NodeId, Vec<(usize, vectorcraft_doc::OpacityMask)>>,
    /// The opacity masks of groups of several clipping paths in a compound path, by the last path, which has the outermost
    /// one until the compound path ends ([`Self::settle_paths_masks`]).
    paths_masks: HashMap<NodeId, types::PathsMasks>,
    /// The groups (`u` … `U`) whose only object is a text object, or another such group.
    type_groups: HashSet<NodeId>,
    /// The groups whose type took their place, each with that type's slot id
    /// ([`Self::ungrouped_type`]).
    ungrouped: HashMap<NodeId, NodeId>,
    /// The joined objects (groups and type) that were individually hidden before their visibility
    /// was combined, by the type's slot id ([`Self::ungrouped_type`]).
    ungrouped_hidden: HashMap<NodeId, Vec<NodeId>>,
    /// Groups made around one legacy text slot with its own state.
    legacy_slot_groups: HashSet<NodeId>,
    /// Groups replaced by their clipping text slots, or by the frames of linked type that doesn't clip (the last frame),
    /// for remapping XML ids and asset members in one pass each.
    legacy_slot_ids: HashMap<NodeId, NodeId>,
    /// The empty groups that stand for legacy text with no art until the container they are in closes
    /// ([`Reader::pop_frame`]), and the empty groups in them.
    legacy_left_out: HashSet<NodeId>,
    /// The lone clipping path, or type that clips, that is the whole art of the legacy text read last, or
    /// the type that is a whole compound clipping path: the transparency written after the text or the
    /// compound path is its.
    legacy_clip: Option<NodeId>,
    /// The last object of the legacy text read last, when its art stayed as several objects and no
    /// other started since, and whether any of those objects draws something.
    legacy_apart: Option<(NodeId, bool)>,
    /// The XML ids of the objects in the legacy text being read, remembered when it ends.
    legacy_xml_ids: Vec<(String, NodeId)>,
    /// [`Structure::xml_ids`].
    xml_ids: HashMap<String, Option<NodeId>>,
    /// The bytes of the ids in `xml_ids`.
    xml_id_bytes: usize,
    /// The XML ids that the variable library binds.
    bound_xml_ids: HashSet<String>,
    /// The objects that an Asset Export asset lists or a variable is bound to.
    referenced: HashSet<NodeId>,
    /// The story of each first-frame text slot that has a story XML id, by the slot's id: it tells
    /// the story's other copy from another object with that id.
    story_slots: HashMap<NodeId, u32>,
    /// The artboard's size and centre in files without artboards or crop marks.
    art_size: Option<(f64, f64)>,
    template_center: Option<(f64, f64)>,
    /// The data is the program of a `.ai` in the legacy format ([`read_program`]), not an EPS's:
    /// without an art size, its artboard can be US Letter ([`Reader::sized_board`]).
    legacy_ai: bool,
    /// The data is a program in the legacy format ([`read_program`]), a `.ai`'s or an EPS's: its page
    /// has no art of a placed file that it only names ([`Reader::end_place`]).
    legacy_program: bool,
    /// The header has `%AI5_FileFormat`, which files of version 5 and later write.
    file_format: bool,
    /// `%AI24_LargeCanvasScale`: a Large Canvas document's editing data is written at 1/N scale
    /// (see [`Reader::ensure_space`]); 1 (no scaling) when the file doesn't declare one, `None`
    /// when the declared factor is not applied ([`read`]).
    large_canvas: Option<f64>,
    /// The file has page art to replace the objects that aren't read ([`read_over_page`]).
    page_art: bool,
    /// What isn't read on layers that show is left out of them ([`read_leaving_out`]).
    leave_out_unread: bool,
    /// Owners to drop when their frame closes, with the kinds their masks could not read.
    unread_mask_owners: HashMap<NodeId, Vec<String>>,
    /// The declared `%AI24_LargeCanvasScale` (1 without one), applied or not.
    canvas_scale: f64,
    /// The scale the file declares, looked for once when its first definition is read
    /// ([`Reader::scale_for_definitions`]).
    definitions_scale: Option<f64>,
    /// [`Structure::symbols_own_size`], from the header's `%%Creator`.
    symbols_own_size: bool,
    /// [`Structure::symbol_guides`].
    symbol_guides: Vec<(String, Option<crate::symbol_guides::Grid>)>,
    /// The header's `%%Creator` names Illustrator.
    illustrator_creator: bool,
    /// The previews of placed files have straight alpha by the header's `%%Creator`, as Illustrator writes them,
    /// or by the program that holds this data ([`Self::previews_have_straight_alpha`]).
    straight_previews: bool,
    /// The header has [`crate::ai_editing::STRAIGHT_PREVIEWS`].
    straight_previews_marked: bool,
    /// [`Structure::says_hidden`].
    says_hidden: bool,
    /// The header's `%%Creator` names a version whose crop areas are its artboards.
    crops_are_artboards: bool,
    /// The header has [`crate::ai_editing::PATTERN_RASTER_CANVAS`].
    pattern_raster_canvas: bool,
    /// The header has [`crate::ai_editing::SCRIBBLE_ANGLES`].
    scribble_angles_marked: bool,
    /// [`Structure::template_layers_flagged`].
    template_layers_flagged: bool,
    /// This reader reads a pattern's definition whose images are written about the canvas point of
    /// art space's origin ([`Reader::image_space`]): Illustrator's data, and VectorCraft's that says so.
    tile_images_about_canvas: bool,
    /// `%AI5_RulerUnits` from the header (Illustrator 7 spec table 3, plus centimeters and pixels).
    ruler_units: Option<u8>,
    /// This reader reads a pattern's definition (see [`Reader::define_pattern`]).
    pattern: Option<PatternHead>,
    /// The tile (y down) of each pattern read, by name.
    pattern_tiles: HashMap<String, Rect>,
    /// The patterns read from a definition in the version 7 form, whose fills apply their other
    /// operands before the matrix (see [`Reader::pattern_paint`]).
    v7_patterns: HashSet<String>,
    /// The art and the tile (y down) of each pattern read, by its name in the file, not cut to the
    /// tile: a graph names its designs so.
    design_art: HashMap<String, (Vec<Arc<Node>>, Rect)>,
    /// The design art made of those a graph has named, with how many objects it holds; `None` for a
    /// pattern that makes none.
    built_designs: HashMap<String, Option<(Arc<Node>, usize)>>,
    /// Whether a graph's design was left out because the file had no room for its objects.
    design_past_limit: bool,
    /// The objects counted for the graph designs made.
    design_objects: usize,
    /// The fewest objects the file would have had with art left out for lack of room, excluding the graph
    /// designs made before that art. The value is `usize::MAX` when no art was left out for lack of room.
    refused_nodes: usize,
    /// Whether the symbol or brush art that this reader reads is left out because a placed PDF in it is past
    /// a limit, which doesn't stop the reading.
    definition_past_limit: bool,
    /// Graph designs aren't made: the graphs that use them come in as their art ([`Self::read_whole`]).
    designs_plain: bool,
    /// The graph designs made from patterns, by the pattern's name in the file: the name each has in
    /// the document, and how many objects its art holds, the art of its opacity masks included.
    graph_designs: HashMap<String, (String, usize)>,
    /// The objects the graphs may still draw as copies of their designs.
    design_copies: crate::ai_graph::Copies,
    /// [`Structure::graph_labels`].
    graph_labels: GraphLabels,
    /// The patterns art paints with, by their names in the file: a pattern only graphs name, as a
    /// design, makes no swatch.
    painted_patterns: HashSet<String>,
    /// The legacy text object being read (`To` … `TO`), and the modal type attributes.
    text: Option<legacy_text::LegacyText>,
    type_state: legacy_text::TypeState,
    /// How names that aren't UTF-8 are read, and the notes on them.
    names: obj::Names,
    /// The file has brush objects (the brush manager's order or a brush).
    brush_objects: bool,
    /// The brush manager's order.
    brush_order: Option<Vec<(super::brush::Tool, String)>>,
    /// The brushes read, in the order of their objects.
    brush_drafts: Vec<super::brush::BrushDraft>,
    /// The art of the brushes (`%AI8_BeginBrushPattern`), by name.
    brush_art: HashMap<String, Node>,
    /// The colors of the art in [`Reader::brush_art`], by name.
    brush_art_colors: HashMap<String, BrushArtColors>,
    /// The brush art sections read so far, repeated names included.
    brush_art_sections: usize,
    /// Whether this reader reads a brush's art, where a stroke with one centered width array keeps
    /// its drawn look, an outline that the brush can bend ([`super::brush::art_bends`]), and so do an
    /// object checked for what its effect moves ([`super::MAX_MOVE_CHECKS`]) and a path or compound
    /// path with a Warp or with an effect on a fill or stroke.
    in_brush_art: bool,
    /// What the brushes and brush art read so far give a brushed stroke.
    brushes_kept: BrushesKept,
    /// Brush objects that weren't read.
    brushes_unread: usize,
    /// The graph being read (see [`graph`]).
    graph: Option<Graph>,
    /// The multi-layer mask being read (`Mb` … `MB`), which goes on past a layer's end.
    multi_mask: Option<masks::MultiMask>,
}

/// A section comment's marker without its `AI<version>_` prefix and value (`AI14_BeginSymbol` →
/// `BeginSymbol`); DSC comments (`%%BeginProlog`) keep their `%`.
fn marker(c: &str) -> &str {
    let word = c.split(|ch: char| ch == ':' || ch.is_whitespace()).next().unwrap_or(c);
    word.strip_prefix("AI").map(|r| r.trim_start_matches(|ch: char| ch.is_ascii_digit())).and_then(|r| r.strip_prefix('_')).unwrap_or(word)
}

/// Whether the document's color model that the comment `c` gives (`AI9_ColorModel: 2`) is CMYK; `None`
/// for another comment.
fn cmyk_model(c: &str) -> Option<bool> {
    c.strip_prefix("AI9_ColorModel:").map(|v| v.trim() == "2")
}

/// Is `name` that of a text slot for type that a look draws ([`document::LOOK_SLOT`])?
pub(crate) fn is_look_slot(name: Option<&str>) -> bool {
    name == Some(document::LOOK_SLOT)
}

/// Make the clipping groups of [`Structure::type_clips`] in `n` and its groups clip by their type,
/// once their slots are filled: where a group's slot became one text object (`typed` gives its id by
/// the slot's) that is still the group's last object, that text object moves to the front as its
/// clipping path, and `clipping` is called on it. Where the slot was left empty or became several
/// objects, the group stays as read, unclipped. How many groups clip.
pub(crate) fn clip_by_type(
    n: &mut Node,
    clips: &HashMap<NodeId, NodeId>,
    typed: &impl Fn(NodeId) -> Option<NodeId>,
    clipping: &mut impl FnMut(&mut Node),
) -> usize {
    if clips.is_empty() || matches!(n.kind, NodeKind::Compound { .. }) {
        return 0;
    }
    let mut made = 0;
    if let Some(children) = n.children_mut() {
        for c in children.iter_mut().filter(|c| c.children().is_some_and(|k| !k.is_empty())) {
            made += clip_by_type(Arc::make_mut(c), clips, typed, clipping);
        }
    }
    let Some(text) = clips.get(&n.id).and_then(|slot| typed(*slot)) else { return made };
    if let NodeKind::Group { children, clip } = &mut n.kind
        && !*clip
        && children.last().is_some_and(|last| last.id == text && matches!(last.kind, NodeKind::Text(_)))
        && let Some(mut last) = children.pop()
    {
        clipping(Arc::make_mut(&mut last));
        children.insert(0, last);
        *clip = true;
        made += 1;
    }
    made
}

impl<'a> Reader<'a> {
    /// A reader of the editing data `data` as a whole, with the names its gradients and patterns
    /// get in the document and its art styles found first ([`swatch_names`]): the symbols defined
    /// before the art styles section use them too. The document's color model and the CMYK colors its
    /// named colors have are found first as well: an image or a mesh can use an ink before the art
    /// that gives its CMYK values. Names that aren't UTF-8 are read in `encoding`. For editing data kept
    /// apart from its program, `program_colors` are the custom colors of the program's header: they
    /// count after those of the data's own header.
    fn with_program_header(data: &'a [u8], encoding: NameEncoding, program_colors: &[Named]) -> Box<Self> {
        let mut r = Self::new(data);
        let (names, styles, ppi, colors) = swatch_names(data, encoding);
        r.global_names = names;
        r.names = colors;
        r.styles_ppi = ppi.unwrap_or(super::style::DEFAULT_PPI);
        let header = (styles.is_some() || r.names.cmyk).then(|| Self::header_of(data, encoding));
        if let (Some(section), Some(header)) = (styles, &header) {
            let writer = super::style::StyleWriter { own: header.symbols_own_size, clockwise_scribbles: header.clockwise_scribbles() };
            r.styles = super::style::art_styles_in(section, &mut r.names, r.styles_ppi, writer);
        }
        if r.names.cmyk
            && let Some(mut header) = header
        {
            let of_type: Vec<_> = r.type_colors().into_iter().filter_map(|(_, (_, named))| named.clone()).collect();
            r.names.type_before_mesh(&of_type);
            r.names.add_inks(of_type.iter().map(|n| (n.name.clone(), n.color)));
            header.extend_custom_colors(program_colors.iter().cloned());
            // An RGB one keeps its place, as its swatch does: [`obj::Names::ink`] gives only CMYK colors.
            r.names.add_inks(header.custom_colors.into_iter().map(|n| (n.name, n.color)));
            let styles: Vec<_> = r.style_colors().cloned().collect();
            r.names.add_inks(styles.iter().map(|n| (n.name.clone(), n.color)));
            r.names.add_sources(of_type.into_iter().chain(styles).filter_map(|n| Some((n.name, n.color, n.rgb?))));
        }
        r
    }

    /// Do the data's Scribbles have their angles clockwise: did VectorCraft write it without
    /// [`crate::ai_editing::SCRIBBLE_ANGLES`]? Known once the header is read.
    fn clockwise_scribbles(&self) -> bool {
        self.symbols_own_size && !self.scribble_angles_marked
    }

    /// A reader at the start of `data`, on the heap: it takes about 16 KB, and an included EPS file is
    /// read while the readers around it wait, one inside another. Apart, so that the stack it is made on
    /// is free again before it reads.
    #[inline(never)]
    fn new(data: &'a [u8]) -> Box<Self> {
        // An envelope's saved margins and its check against its drawn art measure type by its
        // glyphs, as the app maps it.
        vectorcraft_text::register_envelope_ink();
        let mut doc = Document::new(1.0, 1.0);
        doc.layers.clear();
        let node_room = types::NodeRoom::of(data.len());
        Box::new(Self {
            lex: Lexer::new(data),
            stack: Vec::new(),
            marks: Vec::new(),
            gs: GState::default(),
            frames: Vec::new(),
            path: BezPath::new(),
            path_kinds: Vec::new(),
            points: 0,
            clip_next: false,
            doc,
            to_doc: None,
            cropmarks: None,
            artboards: Vec::new(),
            active_board: None,
            author: None,
            custom_colors: Vec::new(),
            listed_inks: Vec::new(),
            custom_colors_left_out: false,
            custom_more: None,
            open_comment: None,
            unended_strings: 0,
            header_done: false,
            variables: VariableRead::default(),
            on_path: on_path::OnPath::default(),
            trace: None,
            trace_name: None,
            live_paint: live_paint::LivePaints::default(),
            placeholder_images: vec![],
            perspective: perspective::Perspective::default(),
            assets: assets::Assets::default(),
            profile: profile::ProfileRead::default(),
            rgb_rasters: HashSet::new(),
            foreign_groups: HashMap::new(),
            foreign_tiles: HashMap::new(),
            closed_mask_notes: None,
            gradients: HashMap::new(),
            global_names: ShownNames::default(),
            gradient_def: None,
            instance: None,
            pending_fill: None,
            pending_stroke: None,
            spots: Vec::new(),
            mesh_spots: Vec::new(),
            stop_spots: Vec::new(),
            raster: None,
            images_incomplete: false,
            foreign_incomplete: false,
            image_hidden: false,
            image_link: None,
            place: None,
            foreign_data: None,
            after_object: false,
            after_unread_object: false,
            plugin_ended: None,
            image_tail: false,
            mask_tail: false,
            alpha_masked: HashSet::new(),
            shadows_in_look: HashSet::new(),
            nodes: 0,
            node_room,
            unsupported: BTreeSet::new(),
            unknown: BTreeSet::new(),
            hidden_unread: BTreeSet::new(),
            unread: UnreadMarks::default(),
            symbol_bounds: HashMap::new(),
            symbol_names: HashMap::new(),
            symbol_variants: Vec::new(),
            arrowheads: HashMap::new(),
            symbol_taken: HashSet::new(),
            symbol_suffix: HashMap::new(),
            symbol_art_bounds: HashMap::new(),
            symbol_parts: HashMap::new(),
            symbol_type_looks: HashMap::new(),
            symbol_list: None,
            symbols_checked: false,
            symbol: None,
            subreader_depth: 0,
            place_ended: false,
            pending_unread_fill: false,
            pending_unread_stroke: false,
            bbox: None,
            hires: None,
            template: None,
            cmyk_colors: 0,
            rgb_colors: 0,
            color_model: None,
            cmyk_header: false,
            warnings: Vec::new(),
            drawn_looks: 0,
            inner_looks: HashSet::new(),
            brush_art_looks: HashMap::new(),
            brush_art_appearance_left_out: HashSet::new(),
            brush_art_styles_past_limit: HashSet::new(),
            pattern_looks: HashMap::new(),
            pattern_appearance_left_out: HashSet::new(),
            pattern_styles_past_limit: HashSet::new(),
            hidden_ids: HashSet::new(),
            blend_roles: HashMap::new(),
            blend_record: None,
            brushed_path: None,
            blend_budget: BLEND_BUDGET,
            typed_blends: Vec::new(),
            drawn_steps: Default::default(),
            barred_steps: Default::default(),
            step_copies: vec![],
            symbol_blends_drawn: Default::default(),
            symbol_notes: vec![],
            symbol_appearance_left_out: HashSet::new(),
            symbol_styles_past_limit: HashSet::new(),
            blend_art: BlendArt::default(),
            envelope_art: None,
            own_states: HashMap::new(),
            lock_origins: LockOrigins::default(),
            lock_serial: 0,
            joined_hidden: HashSet::new(),
            envelope_blocks: Vec::new(),
            envelopes: Vec::new(),
            envelope_checks: super::envelope::MAX_CHECKED,
            envelope_spent: super::envelope::Spent::default(),
            page_cache: None,
            dash_checks: super::MAX_DASH_CHECKS,
            brush_checks: super::brush::ChecksLeft::all(),
            outlines: ops::OutlineChecks::new(),
            look_comparisons: super::brush::max_look_comparisons(),
            type_cut_work: containers::MAX_TYPE_CUT_WORK,
            reshaped_points: containers::MAX_RESHAPED_POINTS,
            member_looks: member_looks::MemberLooks::new(member_looks::MAX_WORK),
            symbol_pdfs: art::SymbolPdfs::in_chunks(node_room.chunks),
            placed_images: art::PlacedPdfImages::default(),
            placed_parts: Some(placed_pdf::PlacedParts::default()),
            copy_checks: super::CopyChecks::ALL,
            move_checks: super::MAX_MOVE_CHECKS,
            look_pairs: ops::MAX_FILE_LOOK_PAIRS,
            defs_only: false,
            finishes: false,
            mode_assumed: false,
            typed_tile_left_out: false,
            warped_type: Vec::new(),
            warped_slots: HashMap::new(),
            dashed_type: Vec::new(),
            masked_looks: BTreeMap::new(),
            #[cfg(not(test))]
            looks_room: node_room.most,
            #[cfg(test)]
            looks_room: ops::LOOKS_LIMIT.get(),
            #[cfg(not(test))]
            style_room: types::StyleRoom::of(node_room.most),
            #[cfg(test)]
            style_room: types::StyleRoom::of(ops::STYLE_LIMIT.get().unwrap_or(node_room.most)),
            part_looks: BTreeMap::new(),
            drawn_parts: HashSet::new(),
            replaced_compound: None,
            typed_envelopes: Vec::new(),
            envelopes_drawn: Vec::new(),
            clip_fills: HashSet::new(),
            cleared_group_clips: HashSet::new(),
            clip_stacks: HashSet::new(),
            whole_masks: HashMap::new(),
            looks: HashSet::new(),
            skipped: 0,
            left_out: 0,
            partly_read: HashSet::new(),
            missing: types::Missing::default(),
            missing_in: HashMap::new(),
            ruler_guides: HashMap::new(),
            compound_groups: HashSet::new(),
            text_looks: HashMap::new(),
            looks_beside: HashMap::new(),
            type_left_plain: HashMap::new(),
            type_beside: node_room.most,
            kept_type: HashSet::new(),
            pen_samples: HashSet::new(),
            turned: None,
            group_ended: false,
            look_ended: None,
            plugin_group: None,
            group_tags: None,
            mesh_ended: false,
            layer_state: None,
            mesh_undo: None,
            container_undo: None,
            styles: HashMap::new(),
            styles_ppi: super::style::DEFAULT_PPI,
            style_list: vec![],
            style_list_filled: None,
            style_links: vec![],
            palette: super::palette::Palette::default(),
            restyled: vec![],
            restyled_instances: vec![],
            placeholders: vec![],
            placed_elsewhere: vec![],
            placed_pages: vec![],
            placed_eps: vec![],
            placed_tails: vec![],
            unread_elsewhere: vec![],
            unread_links: vec![],
            unlinked: HashSet::new(),
            type_fills: TypeFills::new(),
            mesh: None,
            mesh_link_bytes: 0,
            mixed_inks: false,
            unset_black_dropped: false,
            clips_shared: types::SharedIn::default(),
            left_out_shared: types::SharedIn::default(),
            cmyk_black_set: false,
            rgb_black_set: false,
            done: false,
            obj_hidden: false,
            slot_names: HashMap::new(),
            painted_frame: None,
            painted_frames: HashMap::new(),
            ungrouped_looks: HashMap::new(),
            symbol_frames: HashMap::new(),
            slot_frames: HashMap::new(),
            type_clips: HashMap::new(),
            linked_clips: HashMap::new(),
            wrapped_masks: HashMap::new(),
            spare_clips: HashSet::new(),
            wrap_clips: HashSet::new(),
            shared_type_stand_ins: HashSet::new(),
            unpainted_type_groups: HashSet::new(),
            layer_marks: HashMap::new(),
            referred_groups: HashSet::new(),
            waiting_groups: HashMap::new(),
            type_in_layer: false,
            type_looks: HashMap::new(),
            masked_types: HashSet::new(),
            type_compounds: HashSet::new(),
            carried_looks: HashMap::new(),
            type_paints: HashMap::new(),
            paths_beside_type: HashMap::new(),
            paths_undo: None,
            masked_parts: HashMap::new(),
            paths_masks: HashMap::new(),
            type_groups: HashSet::new(),
            ungrouped: HashMap::new(),
            ungrouped_hidden: HashMap::new(),
            legacy_slot_groups: HashSet::new(),
            legacy_slot_ids: HashMap::new(),
            legacy_left_out: HashSet::new(),
            legacy_clip: None,
            legacy_apart: None,
            legacy_xml_ids: Vec::new(),
            xml_ids: HashMap::new(),
            xml_id_bytes: 0,
            bound_xml_ids: HashSet::new(),
            referenced: HashSet::new(),
            story_slots: HashMap::new(),
            art_size: None,
            template_center: None,
            legacy_ai: false,
            legacy_program: false,
            file_format: false,
            large_canvas: None,
            page_art: false,
            leave_out_unread: false,
            unread_mask_owners: HashMap::new(),
            canvas_scale: 1.0,
            definitions_scale: None,
            symbols_own_size: false,
            symbol_guides: vec![],
            illustrator_creator: false,
            straight_previews: false,
            straight_previews_marked: false,
            says_hidden: true,
            crops_are_artboards: false,
            pattern_raster_canvas: false,
            scribble_angles_marked: false,
            template_layers_flagged: false,
            tile_images_about_canvas: false,
            ruler_units: None,
            pattern: None,
            pattern_tiles: HashMap::new(),
            v7_patterns: HashSet::new(),
            design_art: HashMap::new(),
            built_designs: HashMap::new(),
            design_past_limit: false,
            design_objects: 0,
            refused_nodes: usize::MAX,
            definition_past_limit: false,
            designs_plain: false,
            graph_designs: HashMap::new(),
            design_copies: crate::ai_graph::Copies::default(),
            graph_labels: GraphLabels::default(),
            painted_patterns: HashSet::new(),
            text: None,
            type_state: legacy_text::TypeState::default(),
            names: obj::Names::default(),
            brush_objects: false,
            brush_order: None,
            brush_drafts: Vec::new(),
            brush_art: HashMap::new(),
            brush_art_colors: HashMap::new(),
            brush_art_sections: 0,
            in_brush_art: false,
            brushes_kept: BrushesKept::default(),
            brushes_unread: 0,
            graph: None,
            multi_mask: None,
        })
    }

    /// The line end just before `doc`, an included document the lexer has just read: the one that
    /// ends its `%%BeginDocument:` line. `None` when `doc` isn't in the data read so far.
    fn line_end_before(&self, doc: &[u8]) -> Option<&'static [u8]> {
        let read = self.lex.slice(0, self.lex.offset());
        let at = doc.as_ptr().addr().checked_sub(read.as_ptr().addr())?;
        let before = read.get(..at)?;
        [&b"\r\n"[..], b"\r", b"\n"].into_iter().find(|e| before.ends_with(e))
    }

    fn run(&mut self) -> Result<(), String> {
        while let Some(t) = self.lex.next_token() {
            if self.done {
                break;
            }
            let hidden = t.hidden;
            match t.tok {
                Tok::Num(v) => self.push(V::Num(v))?,
                Tok::Str(s) | Tok::Hex(s) => self.push(V::Str(s))?,
                Tok::Name(n) => self.push(V::Name(obj::text(n)))?,
                Tok::Word(w) => {
                    // Operators are ASCII; others are unknown words all the same.
                    let w = std::str::from_utf8(w).unwrap_or("?");
                    self.op(w, hidden)?;
                }
                Tok::Comment(c) => self.comment(c, hidden)?,
                Tok::Data(d) => self.image(d, hidden)?,
                Tok::Preview(d) => {
                    let straight = self.previews_have_straight_alpha();
                    if let Some(p) = self.place.as_mut() {
                        p.preview = preview_png(d, straight);
                    }
                }
                // A placed file's document, included whole: its art isn't read here, its bytes are
                // kept for the placed file. When no `%%EndDocument` ends it, the placed file isn't
                // read.
                Tok::Document(d) => {
                    let sep = d.and_then(|d| self.line_end_before(d));
                    if let Some(p) = self.place.as_mut() {
                        p.broken |= d.is_none();
                        if let Some(body) = d.filter(|d| !d.is_empty()) {
                            p.broken |= p.included;
                            p.included = true;
                            p.document = (body.len() <= placed_document_limit()).then(|| included_document(body, hidden, sep));
                        }
                    }
                }
            }
        }
        // A pattern's or symbol's reader opens a group of its own and checks it is the only frame
        // left. In the document, a container still open after the last layer holds art no layer has.
        let in_layer = self.frames.iter().any(|f| matches!(f.kind, Kind::Layer(_)));
        if self.subreader_depth == 0 && !in_layer && self.frames.iter().any(|f| !matches!(f.kind, Kind::Obj(_) | Kind::Mask)) {
            return Err("it ends inside a group or compound path".into());
        }
        if self.frames.iter().any(|f| matches!(f.kind, Kind::Layer(_))) {
            return Err("it ends inside a layer".into());
        }
        if self.multi_mask.is_some() {
            return Err("it ends inside a multi-layer mask".into());
        }
        // A placed file that no `~` ends isn't read.
        if let Some(open) = self.place.take() {
            self.unreadable(PLACED_FILES, open.hidden);
        }
        Ok(())
    }
}
