//! File → Place: another file's art into the active document as one undo step that never touches
//! the clipboard.
//!
//! - A raster image becomes one image at 100% of its physical size: its pixels at the resolution
//!   the file declares ([`fileio::ppi`]; 72 ppi when it declares none), linked to its file with
//!   `link` ([`super::links`]).
//! - A PSD or PSB file placed with `layers` becomes one group of its layers as objects, embedded
//!   ([`fileio::psd_layers`]); otherwise it places its merged image. A file with supported spot
//!   channels places its merged image and spot channels even with `layers`. An
//!   embedded one brings its slices in as user slices, placed with its art (`importSlices`,
//!   [`fileio::psd_slices`]).
//! - An SVG becomes one group of its art; so does a DXF drawing, read with the DXF options
//!   (`dxf`, [`fileio::dxfimport`]), and an HP-GL plot file (`vectorcraft_cad::hpgl`).
//! - An EMF, WMF, PICT or CGM picture becomes one group, clipped to its frame (`crop: "crop"`) or
//!   bounded by its art (`crop: "bounding"`).
//! - An EPS file (or a PostScript .ai) becomes one group, clipped to its bounding box or bounded by
//!   its art: the document an EPS file of ours carries, else what its PostScript draws, else its
//!   preview ([`fileio::load`]). With Link, one placed from a file becomes a placed document
//!   instead, as a PDF page does.
//! - A DCS file, an EPS file with one program per printing plate, becomes one linked image of its
//!   plates ([`dcs`]); it is never embedded.
//! - A PDF/.ai/.ait page or a native document's artboard becomes one group, clipped to the page
//!   (`crop: "crop"`; a PDF page's `art`, `trim`, `bleed` or `media` box too) or bounded by its art
//!   (`crop: "bounding"`). With Link, a PDF/.ai/.ait page placed from a file becomes a placed
//!   document instead, as a VectorCraft document does (below).
//! - A text file becomes area type, decoded and cleaned up with the Text Import Options (`text`,
//!   [`text`]).
//! - An RTF file becomes area type with its character and paragraph formatting and its list numbers
//!   and bullets, its footnotes, endnotes, headers and footers after its text ([`rtf`]).
//! - A Word document (`.docx`) becomes area type with the character and paragraph formatting its
//!   styles and direct formatting give ([`docx`]), its pictures as inline graphics in the text
//!   ([`pictures`]).
//! - A Word 97-2003 document (`.doc`) becomes area type the same way, its main text and then its
//!   text boxes', footnotes', endnotes', headers' and footers' text read from its compound file, with
//!   its inline pictures and a warning for each kind of content left out ([`doc`]).
//! - A VectorCraft document placed from a file with Link (the default) becomes a placed document:
//!   one locked object showing the artboard `page`, linked to the file and read again when it
//!   changes ([`document`]); without Link, an editable copy of its art.
//! - A file an importer plug-in whose manifest sets `place` reads (the one `importer` names, else
//!   the first by id that lists the extension of a file no built-in format reads) becomes one group
//!   of the objects it returned, embedded ([`fileio::importer`]).
//!
//! The art lands centred on `at`, fitted into `rect`, or (Replace) where the replaced object was,
//! with its transform; Template puts it on a new template layer. The images, symbols, patterns,
//! swatches and graph designs it uses join the document ([`adopt`]). `file.place.queue` loads the
//! place cursor (the `place` tool) with several files, which emits one `file.place` per click or drag.

#[cfg(test)]
mod adopt_tests;
pub(crate) mod dcs;
pub(crate) mod document;
#[cfg(test)]
mod live_art_tests;
mod pictures;
mod text_options;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use craft_geom::{Affine, Homography, Point, Rect, Size, Vec2};
use serde_json::{Value, json};
use vectorcraft_color::BlendMode;
use vectorcraft_color::cms::{self, Cms};
use vectorcraft_doc::source::Source as FileSource;
use vectorcraft_doc::source_icc::InkSource;
use vectorcraft_doc::{Document, ImageBlob, ImageObject, Knockout, LinkInfo, Node, NodeId, NodeKind, PageBox, SliceOptions, SymbolBoxes};
pub(crate) use vectorcraft_engine_art::placed;
pub(crate) use vectorcraft_flatten::placed::{adopt, symbols};
use vectorcraft_flatten::placed::{clip_paints, clip_path, limit_placed};
pub(super) use vectorcraft_flatten::placed::{copies, holds_art, settle_random};
use vectorcraft_import::psdsource::PsdSource;
use vectorcraft_pdf::CropTo;
use vectorcraft_render::effects::ClipRoom;
use vectorcraft_text_import::{doc, docx, rtf, text};

use super::clipboard::{layer_has_look, layer_looks};
use super::fileio::dxfimport::KeptXrefs;
pub(crate) use super::fileio::ppi::pt_per_px;
use super::fileio::{self, Format, LoadOptions, RasterImage, Read, Reader, Reading};
use super::library::layers::{FLOWS_BETWEEN_LAYERS, join_layers};
use super::{
    CommandSpec, Result, Session, always, bad, bool_or, check_numbers, check_switches, cmd, finite_numbers, has_doc, object_param, str_param,
    switch_or,
};
use crate::{EngineError, Interaction};

const PLACE: &str = "file.place";
const QUEUE: &str = "file.place.queue";
const OPEN: &str = "document.open";
/// The error of a file read apart from the session while another document is active, or after the
/// document it was read for closed ([`Session::place_read`], [`Session::place_queue_read`]).
const NOT_ACTIVE: &str = "the document it was prepared for is no longer active";
/// The most files one `file.place.queue` loads.
const MAX_QUEUE: usize = 100;
/// The error of a `layerComp` that `file.place` can't apply.
pub(super) const LAYER_COMP_ONLY: &str = "layerComp applies to a PSD file placed with layers: true";
/// The longest thumbnail side `thumbnail` may ask for (px).
const MAX_THUMBNAIL: f64 = 512.0;
/// A text file's natural box (`file.place.info`, the place cursor): a letter page less 1 in margins.
const TEXT_FRAME: Rect = Rect::new(0.0, 0.0, 468.0, 648.0);
/// An encrypted PDF's box in the place cursor, which reads it without its password: a letter page.
const LOCKED_PAGE: Rect = Rect::new(0.0, 0.0, 612.0, 792.0);

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "file.place",
            "Place…",
            ["File"],
            Some("Cmd+Shift+P"),
            "{path | name | dataBase64 (a file's path, or its name with its bytes), link?: true (a raster image keeps its file's path; a VectorCraft document at path becomes one locked placed document showing artboard `page`, linked to the file and read again when it changes (links.update; saving it in this app updates it at once), drawn as vectors in every output; so does a PDF/.ai page at path, showing its `crop` box, unless password or textAs: \"outlines\" is given, and an EPS file, a PostScript file or a PostScript .ai at path, showing the art false gives; false: an editable copy of its art, as from dataBase64; other files are embedded), text?: {characterSet?: \"unicode\" (UTF-8, or UTF-16 with a byte-order mark, or without one by dataset.import's rule: an even length, at least half of its two-byte units holding a NUL byte, the byte order that reads a line break, valid UTF-16 with no NUL character; other bytes as the platform's 8-bit set) | \"ansi\" (the platform's 8-bit set) | \"shiftJis\" | \"gb2312\" (read as GBK) | \"chineseBig5\" | \"cyrillic\" (windows-1251, x-mac-cyrillic on mac) | \"gb18030\" | \"greek\" (windows-1253) | \"turkish\" (windows-1254) | \"baltic\" (windows-1257) | \"centralEuropean\" (windows-1250) (the WHATWG Encoding Standard's decoders: a byte-order mark is read as ordinary bytes, a malformed sequence as U+FFFD), platform?: \"windows\" (ANSI is Windows-1252) | \"mac\" (ANSI is Mac Roman), removeLineReturns?: false (each block of lines becomes one paragraph; blank lines end paragraphs), removeParagraphReturns?: false (drop blank lines), replaceSpaces?: n (runs of n ≥ 2 spaces become a tab)} (a .txt file, placed as area type filling rect, the replaced object's bounds, or else the artboard less a 36 pt margin), template?: false (onto a new locked template layer below the current layer), parent?: id (a shown, unlocked layer or group: the art goes on top of its contents; default: where new art goes; refused: a Shaper or Live Paint group, a compound shape, an Image Trace object, a dimension, a flare, an Objects on Path group and a plug-in's generated art, a group inside one or inside a graph, an image that would go first in a group named Image Trace, and parent with replace or template; art that is or holds an Intertwine group, a Repeat, a graph or a Live Paint group is refused where it would go into an Intertwine group, with replace too), replace?: false (swap the one selected object, keeping its stacking place and transform; an image changed by Perspective Distort or Free Distort keeps its corners, which a raster image or a DCS file's image fills, with its file's clipping path drawn through them, and other files but text are refused; no at/rect; refused while an object of a symbol instance's art is selected), at?: [x, y] center (default: the first artboard's center. Placement rejects transformed geometry beyond the destination document's coordinate limit on either axis (±4,000,000 pt on a standard canvas or ±1,000,000,000 pt on an infinite canvas), including geometry retained outside a crop frame and geometry placed on a template layer, before changing the document), rect?: [x, y, width, height] fit inside; aspect kept (wins over at), page?: 1 (PDF/.ai page, or a native document's artboard), crop?: \"crop\" (clipped to that page or artboard, default; an SVG, only when given: framed and clipped by its viewBox, else by its art's bounds) | \"bounding\" (the bounds of the art that shows, with its strokes and effects, as an export measures them: hidden objects and guides left out, and, except for an SVG, DXF, DWG or HP-GL file, what the own fills, strokes and effects of a top-level layer that does not clip add) | \"art\" | \"trim\" | \"bleed\" | \"media\" (a PDF page's boxes), password? (an encrypted PDF), textAs?: \"text\" | \"outlines\" (what a PDF page's text becomes. Horizontal lines whose ActualText cannot reproduce the painted glyphs in the kept font come in as outlines with a warning, and so do lines whose see-through glyphs overlap and show through each other in the file; where only see-through strokes overlap, over opaque fills with ActualText or over fills that come in as type apart from them, they stay type with a warning that they can look different (with ActualText, that they are over all its fills), but with ActualText and more than eight stroke opacities on a line it can still come in as outlines. With outlines, type of a .ai file saved without PDF compatibility, other than a PostScript one, that would look different as outlines stays type, with a warning), textAsDefault?: \"text\" | \"outlines\" (without textAs: what the text of a PDF placed embedded becomes, unless the PDF carries an editor's copy of its art or a VectorCraft document; it does not embed a linked page; the app sends its pdfTextAs preference), textAsDefaultForAi?: false (true applies textAsDefault to an embedded .ai PDF page when editing artwork was not restored), layers?: false (a PSD or PSB file: true embeds its layers as one group named after the file, read as document.open reads them: an image for each layer (a path for a solid color shape that stores no pixels) and a group for each layer group, with the layer's name, visibility, opacity, blend mode and opacity mask, at the place its merged image would take and clipped to the canvas when layers, hidden ones included, reach past it; never linked: link is then false unless given, and link: true is refused; a file without layers is embedded as its merged image, and so are one whose layers are all left out and one whose layers can't be read, with a warning; in Last Document State, supported printing spot channels use the merged image even when layers are requested), hiddenLayers?: false (with layers: true, the hidden layers come in hidden instead of being left out; refused without it), layerComp?: a layer comp's id or name (with layers: true, the layers come in as that comp of the file records them, as document.open reads it; refused without it, for a file that isn't a PSD file and for a comp the file doesn't list), importSlices?: bool (a PSD or PSB file: its slices become user slices, moved and scaled with the placed art, in the same undo step; default true when the file is embedded, false when it is linked, and true with link is refused; slices the file generated automatically are left out), legacyNameEncoding?: the code page of the names in the editing data of a .ai or an EPS (as document.open takes it), dxf?: {…the DXF options of document.open} (a .dxf drawing: fit fills the artboard under at, else the first; fitted or uncentred art lands with its drawing's artboard on that artboard, else it is centred on at), showImportOptions?: true (in the app, a text file without text, a DXF drawing without dxf, a PSD or PSB file embedded without layers (with two layers or more, or with slices) and a PDF with several pages or a password and no page ask for those options first, and an encrypted PDF given page and no password asks for its password; false places them with the options last confirmed, a PDF on page 1 (or page), and asks only an encrypted PDF's password), importer?: \"plugin.<id>\" (an importer plug-in whose manifest sets place, see document.formats: it reads the file, which must have an extension it lists, also one a built-in format reads; without importer, a file no built-in format reads, by its content or its extension, is read by the first such importer by id that lists its extension; it is given the file, at most 128 MiB, with _context.mode \"place\", and its visible layers' objects (all objects without layers), guides left out, are placed as one group named after the file, from the bottom layer upward in each layer's listed order (returned object order without layers), embedded whatever link says), params?: {…} (the importer's own parameters, see plugin.info)} → {ids, name, format, linked, width, height, warnings, image?: the id of the image of a DCS file or PSD/PSB file placed in a clip group, which the Links commands take, slices?: [the ids of the user slices a PSD file brought in]}. A PSD or PSB file that names a clipping path places in a clip group of that path (even-odd), as does its merged image in document.open. Raster images come in at 100% of their physical size (the file's ppi, else 72); SVG, DXF, HP-GL (.plt, .hpgl, .hgl, .hpg; each page in its own place in rows; placed at its size, the pages that would pass the destination canvas's coordinate limit where the group goes (centered on at, else the first artboard's center, or where replace puts it) are left out from the first such page on, with a warning; with rect, every page), PDF/.ai, EMF/WMF and PICT (.pct, .pic, .pict; clipped to the picture's frame; a PICT with blending modes has Isolate Blending on, with a transfer-color warning in CMYK documents), EPS (clipped to its bounding box; as document.open reads it), a .ai saved without PDF compatibility (from its editing data, as document.open reads it: the art of the layers that show on artboard `page`, clipped to that artboard unless crop is \"bounding\") and native documents as one group, with the images, symbols, patterns, swatches and brushes they use and the graph designs their graphs name (a top-level layer that clips or has an opacity, blend mode, knockout, fill, stroke, effect or opacity mask of its own becomes a group with it, inside that group; other layers give their objects); in a document in CMYK mode the RGB colors of such a group become CMYK through its color settings, as edit.paste brings them (a linked placed document or page keeps its file's colors). A DCS file (an EPS file with one program per printing plate, DCS 1.0 or 2.0) is placed only from its path with link (else an error, as are document.open and links.embed): one linked image of its plates mixed into CMYK, clipped by the clipping path its composite is drawn through, its spot plates added as spot swatches in the process equivalents the file gives (a swatch of the same name is kept, with a warning); print separations and Separations Preview show each plate on its own ink, and plate files of their own are read from its folder. One undo step; selects what it placed (unless on a template layer); never touches the clipboard. The reported geometric size of placed SVG art uses its visible group members. A clip containing only hidden art adds no size unless its clipping path paints or a containing group's own fill or stroke above 0% opacity paints the frame. A clip holding shown art adds its whole clipping frame, so the size can be larger than the visible art; hidden members stay editable and an explicit crop uses its frame. A PNG, JPEG, GIF or WebP image whose pixels can't be read (a file cut short) is an error, and nothing is placed. An embedded RGB or CMYK image whose file embeds a profile other than the document's follows edit.colorSettings' policy for its colors: off (and preserveNumbers for CMYK) keeps its color numbers and leaves the profile out, convert converts its pixels into the document's profile with the intent and bpc, and preserveEmbedded keeps it as its file has it; one that can't be changed (an unusable profile) is left as it is, with a warning. The opaque layers of a CMYK PSD or PSB file placed with layers follow it too, unless they are merged, and so do the layers of an RGB one and the solid color shapes of both that come in as paths (a path has no profile: under preserveEmbedded, RGB numbers become the color that the file's profile gives them, and ink amounts stay). The other layers of a CMYK file and a CMYK PSD, PSB or TIFF image with transparency are read as RGB without their profile, an AVIF file and a gray or CMYK JPEG 2000 file are converted to sRGB through their own when they are read, and the policies leave them all as they are. An RGB JPEG 2000 or HEIC file keeps its RGB profile and follows them. A linked image follows the policies too, and its link keeps how its colors are made for each read of the file. Under convert, a linked RGB image, and a linked CMYK one in an RGB document, keep their file's pixels, shown through the profile the file embeds, until links.embed converts them; a warning says that embedding can change the colors. The numbers of an RGB file without a profile are read in the document's RGB profile, linked or embedded, except those of a gray image and of a file that names its color space without one, which keeps its colors: a PNG with an sRGB or cICP chunk, or with the gamma and chromaticities of sRGB and no profile, a BMP whose header names sRGB or calibrated RGB, a JPEG, TIFF or WebP whose EXIF ColorSpace is 1 (sRGB), and a .pcraft document whose image is read from a PNG that names sRGB",
            has_doc,
            place
        ),
        cmd!(
            query "file.place.info",
            "Placed File Info",
            [],
            None,
            "{path | name | dataBase64 (a file's path, or its name with its bytes), page?, crop?, password?, thumbnail?: px, link?: bool, text?: {…}, dxf?: {…}, importer?, params?: {…}, layers?, hiddenLayers?, layerComp?, importSlices? (all as file.place)} what file.place would place, without placing it → {name, format, width, height (pt at 100%), pixelWidth?, pixelHeight?, ppi?: [x, y], colorMode?: RGB|Grayscale|CMYK (raster images; opaque CMYK PSD/PSB merged images keep 8- or 16-bit inks within VectorCraft's native CMYK limit of 536,870,912 pixels (134,217,728 on the web) and allocation allowance; other CMYK composites use the RGB decoder's allocation limit), plates?: [ink names] (a DCS file), slices?: the user slices a PSD or PSB file would bring in, warnings, thumbnailBase64?: PNG of at most `thumbnail` (≤ 512) px on its longer side}",
            always,
            info
        ),
        cmd!(
            query "image.info",
            "Image Info",
            [],
            None,
            "{id?} an image object (default: the one selected) → {id, name, linked, link (the linked file's path; null when embedded, or when automation read roots are in force and the file is outside them), colorMode: RGB|Grayscale|CMYK, pixelWidth, pixelHeight, ppi: [x, y] at its placed size, width, height}",
            has_doc,
            image_info
        ),
        cmd!(
            query "file.place.queue",
            "Load Place Cursor",
            [],
            None,
            "{paths?: [path…], files?: [{name, dataBase64}…], link?, template?, page?, crop?, text?, dxf?, layers?, hiddenLayers?, importSlices?, thumbnail?: px} load the place cursor (the `place` tool) with up to 100 files (as file.place reads them): a click places the current file at 100% with its top-left corner there, except an HP-GL plot is centered where its queued box would be, with pages left out from the first that would pass the canvas edge and a warning; a drag places it at the dragged size (aspect kept), ←/→ and ↑/↓ cycle the files, Esc discards the current one; each placement is a file.place, and the previous tool returns after the last; headless, a click's placement notes (warnings from file.place), if any, appear as one {\"status\": \"message\"} entry in the pointer_gesture reply's requests; an encrypted PDF, .ai or .ait file stays in the cursor at 612 × 792 pt (VectorCraft's own size) with needsPassword: true and no thumbnail, and a click on it in the app asks for its password (headless, its file.place fails for want of the password) → {count, files: [{name, format, width, height, thumbnailBase64?, warnings? (what the thumbnail lacks), needsPassword?}], skipped: [{name, error}]}",
            has_doc,
            queue
        ),
    ]
}

// ---------- reading the file ----------

/// A file's art at its natural size, before it joins a document.
enum Art {
    /// An image, with the clipping path its file names, in its pixel space (a PSD or PSB file's,
    /// [`fileio::psdread::clipping_path`]).
    Image(RasterImage, Option<craft_geom::PathData>),
    /// A text file's, an RTF file's or a Word document's text, placed as area type filling the
    /// natural box.
    Text(text::Story),
    /// A VectorCraft document, a PDF/.ai page or an EPS file placed linked: the file read, the
    /// link, and whether the art's bounds (not the artboard or page) are shown.
    Document(Box<document::Source>, LinkInfo, bool),
    /// A DCS file: one linked image of its plates, clipped by its clipping path ([`dcs`]).
    Dcs(Box<dcs::DcsArt>),
    Vector {
        /// The loaded document: the source of the art's resources.
        src: Box<Document>,
        nodes: Vec<Node>,
        /// Crop: the page or artboard the art is clipped to.
        clip: Option<Rect>,
    },
}

impl Art {
    /// Settles the vector nodes' random effects and returns whether a blend's random keys stayed live.
    fn settle_random(&mut self) -> bool {
        match self {
            Self::Vector { nodes, .. } => settle_random(nodes),
            _ => false,
        }
    }
}

struct Loaded {
    /// The file name (the placed object's name).
    name: String,
    format: &'static Format,
    art: Art,
    /// The art's natural box (what `at` centres and `rect` fits).
    natural: Rect,
    warnings: Vec<String>,
    /// The link to a raster image's file or a placed document's (for Link), when read from a path.
    link: Option<LinkInfo>,
    /// The artboard a DXF drawing fitted to an artboard, or not centred, was laid out on: it lands
    /// on the target artboard the same way.
    board: Option<LaidOut>,
}

/// The artboard a DXF or DWG drawing was laid out on.
struct LaidOut {
    rect: Rect,
    /// The paths the drawing names its linked images by ([`super::links::image_paths`]), from its folder.
    images: Vec<(NodeId, String)>,
    /// The color settings each linked image's inks go through when they become RGB.
    inks: BTreeMap<String, InkSource>,
    /// The paths of the linked images left unread past the size limit they share.
    left: BTreeSet<String>,
}

/// A PSD or PSB file's slices, embedded with `importSlices`: their rectangles over the natural box
/// of its art, and their options.
type Slices = Vec<(Rect, SliceOptions)>;

/// The most bytes [`head_is_dcs`] reads from the start of a file.
pub const DCS_HEAD_BYTES: usize = dcs::HEAD_BYTES;

/// Does `head`, the start of a file `size` bytes long (at most [`DCS_HEAD_BYTES`] of it, or all of
/// it), name DCS plates? `file.place` places such a file as a linked image, never as a placed
/// document. `None` when `head` can't tell.
pub fn head_is_dcs(head: &[u8], size: u64) -> Option<bool> {
    dcs::head_is_dcs(head, size)
}

/// [`load_sliced`] without the slices.
fn load(p: &Value, cmd: &str, board: Option<Rect>, link_pdf: bool, limit: f64) -> Result<Loaded> {
    load_into(p, cmd, board, link_pdf, None, &mut PsdPlaceInfo::default(), (None, limit, None))
}

#[derive(Default)]
struct PsdPlaceInfo {
    slices: Slices,
    /// Whether the art is the layers of a file whose RGB numbers have no profile
    /// ([`fileio::psdread::untagged_rgb`]).
    untagged_rgb: bool,
    uses_cmyk_context: bool,
    /// The colors of the solid color shapes among the layers, by the ids of the objects to place.
    shapes: fileio::PsdShapeColors,
}

/// [`load_into`], with the slices of a PSD or PSB file that `importSlices` brings in.
fn load_sliced(
    p: &Value,
    cmd: &str,
    board: Option<Rect>,
    link_pdf: bool,
    given: Option<Given<'_>>,
    limit: f64,
    xrefs: Option<&KeptXrefs>,
) -> Result<(Loaded, PsdPlaceInfo)> {
    let mut psd = PsdPlaceInfo::default();
    let l = load_into(p, cmd, board, link_pdf, given, &mut psd, (None, limit, xrefs))?;
    Ok((l, psd))
}

/// The note for art read again for where it is placed, when files of it that were read before are gone or
/// can't be read by then.
pub const KEPT_FILES: &str = "files of the placed art couldn't be read again, so it shows them as they were first read";

/// Gives the art of `loaded`, a drawing read from `path`, the linked images that `first`, the same file read
/// before, shows and `loaded` has only placeholders of, or another file of the same name in the place of one
/// that is gone. Removes their missing-image notes and their names from the warning of files left unread, and
/// warns if `through` would give their inks other colors → whether it gives any images back.
fn keep_images(loaded: &mut Loaded, first: Loaded, through: &Cms, path: Option<&str>) -> bool {
    let (Some(board), Some(first_board)) = (&loaded.board, &first.board) else { return false };
    let (Art::Vector { src, nodes, .. }, Art::Vector { src: mut was, nodes: shown, .. }) = (&mut loaded.art, first.art) else { return false };
    let paths: HashMap<NodeId, &str> = board.images.iter().map(|(id, path)| (*id, path.as_str())).collect();
    let mut named: HashMap<&str, Vec<NodeId>> = HashMap::new();
    for (id, path) in &first_board.images {
        named.entry(path.as_str()).or_default().push(*id);
    }
    src.layers = std::mem::take(nodes).into_iter().map(Arc::new).collect();
    was.layers = shown.into_iter().map(Arc::new).collect();
    let mut links = super::links::unread(src);
    // An image left unread past the size limit has no missing-image note of its own.
    let mut unread = BTreeSet::new();
    src.visit_images(|n, im| unread.extend(im.link.as_ref().filter(|link| board.left.contains(&link.path)).map(|_| n.id.0)));
    let missing_notes = |rows: &[Value]| {
        let is_unread = |row: &Value| row["ids"].as_array().into_iter().flatten().filter_map(Value::as_u64).any(|id| unread.contains(&id));
        let missing: Vec<Value> = rows.iter().filter(|row| !is_unread(row)).cloned().collect();
        fileio::dxfimport::missing_image_notes(&missing)
    };
    let notes = missing_notes(&links.missing);
    let source = |id: NodeId| paths.get(&id).and_then(|path| named.get(path)).into_iter().flatten().copied();
    let restored = super::links::give_back(src, &was, source, &mut links, true, path);
    if !restored.is_empty() {
        super::links::name_still_left(src, &board.left, &mut loaded.warnings);
    }
    let layers = std::mem::take(&mut src.layers);
    let natural = (!restored.is_empty()).then(|| restored_image_bounds(src, &layers));
    *nodes = layers.into_iter().map(Arc::unwrap_or_clone).collect();
    let Some((natural, approximated)) = natural else { return false };
    // A restored image can have a clipping path, which its placeholder is drawn without.
    if let Some(natural) = natural {
        loaded.natural = natural;
    }
    if approximated && !loaded.warnings.iter().any(|w| w == OPENED_CLIP_BOUNDS) {
        loaded.warnings.push(OPENED_CLIP_BOUNDS.into());
    }
    // Two files of one name in different folders have the same note: one is dropped for each file given back.
    let mut dropped: HashMap<String, usize> = HashMap::new();
    for note in notes {
        *dropped.entry(note).or_default() += 1;
    }
    for left in missing_notes(&links.missing) {
        dropped.entry(left).and_modify(|n| *n = n.saturating_sub(1));
    }
    loaded.warnings.retain(|w| match dropped.get_mut(w) {
        Some(n) if *n > 0 => {
            *n -= 1;
            false
        }
        _ => true,
    });
    if restored.iter().any(|path| first_board.inks.get(path).is_some_and(|ink| ink.changed(through)))
        && !loaded.warnings.iter().any(|w| w == fileio::OLD_INK_COLORS)
    {
        loaded.warnings.push(fileio::OLD_INK_COLORS.to_owned());
    }
    true
}

/// The initial transform for [`vectorcraft_cad::hpgl::import_to_place`] moves the plot from the
/// origin to `at` or to the center of `board` (the first artboard). The first read keeps every
/// page with `rect`, which scales the plot to fit, or with Replace. `apply` reads the plot again
/// with the transform of the object it replaces, or when the artboard moves before ordinary
/// placement.
fn hpgl_placed(p: &Value, board: Option<Rect>, cmd: &str) -> Result<Option<Affine>> {
    let replace = switch_or(p, "replace", false, cmd)?;
    if rect_param(p)?.is_some() || replace {
        return Ok(None);
    }
    let c = at_param(p)?.or_else(|| board.map(|b| b.center())).unwrap_or_default();
    Ok(Some(Affine::translate(c.to_vec2())))
}

/// Convert an HP-GL cursor click's native-size rectangle to placement at its center.
/// Drags, other formats and malformed rectangles keep their parameters.
pub fn hpgl_cursor_click_at_full_size(p: &mut Value) {
    if p.get(vectorcraft_tools::place::CLICK) != Some(&Value::Bool(true)) {
        return;
    }
    let hpgl = match p.get(vectorcraft_tools::place::FORMAT) {
        Some(format) => format == "hpgl",
        None => p
            .get("path")
            .or_else(|| p.get("name"))
            .and_then(Value::as_str)
            .and_then(|name| fileio::readable_format(&fileio::extension(name)))
            .is_some_and(|f| f.id == "hpgl"),
    };
    if !hpgl {
        return;
    }
    let Some([x, y, w, h]) = p.get("rect").and_then(finite_numbers) else { return };
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    if w <= 0.0 || h <= 0.0 || !cx.is_finite() || !cy.is_finite() {
        return;
    }
    if let Some(params) = p.as_object_mut() {
        params.remove("rect");
        params.insert("at".into(), json!([cx, cy]));
    }
}

/// The kinds of files whose text File › Place sets as type and File › Open opens as a document.
#[derive(Clone, Copy)]
enum TextFile {
    Text,
    Rtf,
    Docx,
    Doc,
}

impl TextFile {
    /// The kind of the file `file` named `name`; `None` when it is none of these.
    fn of(name: &str, file: FileSource<'_>) -> Result<Option<Self>> {
        // An Affinity file is recognised by its signature, whatever its name says.
        if fileio::TEXT_EXTS.contains(&fileio::extension(name).as_str()) && !vectorcraft_affinity::is_affinity(file.head()) {
            return Ok(Some(Self::Text));
        }
        // An RTF file is recognized by its content, whatever its name says (a .txt file is plain text).
        if rtf::is_rtf(file)? {
            return Ok(Some(Self::Rtf));
        }
        // A Word document is recognized by its name or by its package's `word/document.xml`.
        if docx::is_docx(name, file)? {
            return Ok(Some(Self::Docx));
        }
        // A Word 97-2003 document is recognized by its name or by its compound file's WordDocument
        // stream.
        Ok(doc::is_doc(name, file)?.then_some(Self::Doc))
    }

    fn format(self) -> &'static Format {
        match self {
            Self::Text => &fileio::TEXT_FILE,
            Self::Rtf => &fileio::RTF_FILE,
            Self::Docx => &fileio::DOCX_FILE,
            Self::Doc => &fileio::DOC_FILE,
        }
    }

    /// The story of `file` and what was left out of it or changed; a text file is decoded as `options`
    /// say (errors of command `cmd`).
    fn story(self, file: FileSource<'_>, options: text::TextOptions, cmd: &str) -> Result<(text::Story, Vec<String>)> {
        match self {
            Self::Text => Ok((text::Story::plain(text::import(file, options, cmd)?), vec![])),
            Self::Rtf => rtf::import(rtf::bytes(file, cmd)?, cmd),
            Self::Docx => docx::import(file, pictures::READERS, cmd),
            Self::Doc => doc::import(file, pictures::READERS, cmd),
        }
    }

    /// The `text` options of `p` for command `cmd`, which only a text file has.
    fn options(self, p: &Value, cmd: &str) -> Result<text::TextOptions> {
        if matches!(self, Self::Text) { text_options::parse(p, cmd) } else { Ok(text::TextOptions::default()) }
    }
}

/// Whether File › Open reads the file `name` holding `bytes` as a text, RTF or Word document: its
/// extension is one of [`fileio::TEXT_DOCUMENT_EXTS`], and it does not start with a PDF header
/// (`%PDF-`, a digit, `.`, and a digit) or an Affinity signature (such a file opens as that format,
/// whatever its name says).
pub fn opens_as_text(name: &str, bytes: &[u8]) -> bool {
    let pdf = bytes.starts_with(b"%PDF-")
        && bytes.get(5).is_some_and(u8::is_ascii_digit)
        && bytes.get(6) == Some(&b'.')
        && bytes.get(7).is_some_and(u8::is_ascii_digit);
    fileio::TEXT_DOCUMENT_EXTS.contains(&fileio::extension(name).as_str()) && !pdf && !vectorcraft_affinity::is_affinity(bytes)
}

/// Whether the file `name`, which starts with `head`, can be left on disk for the readers of text, RTF
/// and Word files: File › Open reads it as text ([`opens_as_text`]), and it is a text file or starts as
/// an RTF or Word file does. Another file with the name of one may have options to ask for or a size
/// limit of its own.
pub(super) fn text_in_parts(name: &str, head: &[u8]) -> bool {
    opens_as_text(name, head)
        && (fileio::TEXT_EXTS.contains(&fileio::extension(name).as_str())
            || rtf::may_be_rtf(head)
            || fileio::zip::is_zip(head)
            || doc::is_compound_file(head))
}

/// The size of the document File › Open makes of a text, RTF or Word file: a letter page.
const TEXT_DOCUMENT: (f64, f64) = (612.0, 792.0);

/// File › Open of the text, RTF or Word file `file` named `name` (`document.open`, whose params `p`
/// give a text file's `text` options and `opts` the other ones), with its format, whose reader reads
/// it. `None` when the file's extension is not one of [`fileio::TEXT_DOCUMENT_EXTS`], when it starts
/// with a PDF or Affinity signature ([`opens_as_text`]), or when its content is none of these files.
pub(crate) fn text_document(name: &str, file: FileSource<'_>, p: &Value, opts: &LoadOptions) -> Result<Option<(Read, &'static Format)>> {
    if !opens_as_text(name, file.head()) {
        return Ok(None);
    }
    let Some(kind) = TextFile::of(name, file)? else { return Ok(None) };
    let format = kind.format();
    let Reader::Source(read) = format.reader else { return Err(bad(OPEN, format!("the {} format has no reader", format.label))) };
    let options = LoadOptions { text: kind.options(p, OPEN)?, ..opts.clone() };
    // What the readers of raster images set, which a text file has nothing of.
    let (icc_left_out, stores_rgb, layers_unread) = Default::default();
    let reading = Reading {
        name,
        options: &options,
        // The caller notes the inks of a Word file's pictures.
        through: None,
        icc_left_out: &icc_left_out,
        stores_rgb: &stores_rgb,
        layers_unread: &layers_unread,
    };
    Ok(Some((read(file, &reading)?, format)))
}

/// Reads a text file as a document of its text ([`read_text_file`]).
pub(super) fn read_txt(file: FileSource<'_>, reading: &Reading<'_>) -> Result<Read> {
    read_text_file(TextFile::Text, file, reading)
}

/// Reads an RTF file as a document of its text ([`read_text_file`]).
pub(super) fn read_rtf(file: FileSource<'_>, reading: &Reading<'_>) -> Result<Read> {
    read_text_file(TextFile::Rtf, file, reading)
}

/// Reads a Word document as a document of its text ([`read_text_file`]).
pub(super) fn read_docx(file: FileSource<'_>, reading: &Reading<'_>) -> Result<Read> {
    read_text_file(TextFile::Docx, file, reading)
}

/// Reads a Word 97-2003 document as a document of its text ([`read_text_file`]).
pub(super) fn read_doc(file: FileSource<'_>, reading: &Reading<'_>) -> Result<Read> {
    read_text_file(TextFile::Doc, file, reading)
}

/// `file` as a new letter-size document whose first layer holds the file's text as area type, in a
/// frame 36 pt inside the artboard, as File › Place sets it.
fn read_text_file(kind: TextFile, file: FileSource<'_>, reading: &Reading<'_>) -> Result<Read> {
    let name = fileio::file_name(reading.name);
    let (story, mut warnings) = kind.story(file, reading.options.text, OPEN)?;
    // The RTF reader places what it reads of a file cut short; File › Open refuses it as damaged.
    if matches!(kind, TextFile::Rtf) && !rtf::is_complete(rtf::bytes(file, OPEN)?) {
        return Err(bad(OPEN, format!("`{name}` is damaged: it ends inside an RTF group")));
    }
    if story.plain_text().trim().is_empty() {
        return Err(bad(OPEN, format!("`{name}` has no text to open")));
    }
    let mut doc = Document::new(TEXT_DOCUMENT.0, TEXT_DOCUMENT.1);
    let frame = text_frame(doc.artboards.first().map(|a| a.rect));
    let (node, random_blend_refused) = story_node(&mut doc, story, frame)?;
    vectorcraft_flatten::placed::note_random_blend_refused(&mut warnings, random_blend_refused);
    let node = placed(node, Affine::translate(frame.origin().to_vec2()));
    let layer = doc.layers.first().map(|l| l.id);
    doc.insert(layer, usize::MAX, node)?;
    doc.title = name;
    Ok(Read::of(doc, warnings))
}

/// Place a PSD's selected layers or its merged raster, carrying spot plates and slices.
fn load_psd_art(
    name: String,
    format: &'static Format,
    src: PlacedFile<'_>,
    p: &Value,
    cmd: &str,
    opts: &fileio::LoadOptions,
    psd: &mut PsdPlaceInfo,
) -> Result<Loaded> {
    let file = PsdSource::from(src.file);
    let loaded = psd_art(name, format, (src, &file), p, cmd, opts, psd);
    // What was read before the file couldn't be read any further is incomplete.
    file.check()?;
    loaded
}

/// [`load_psd_art`] of `src`, whose sections `file` reads. The caller ends with [`PsdSource::check`].
fn psd_art(
    name: String,
    format: &'static Format,
    (src, file): (PlacedFile<'_>, &PsdSource<'_>),
    p: &Value,
    cmd: &str,
    opts: &fileio::LoadOptions,
    psd: &mut PsdPlaceInfo,
) -> Result<Loaded> {
    // A PSD or PSB file placed with `layers`: its layers as objects, never linked. One without
    // layers, or whose layers can't be read, is embedded as its merged image.
    let (mut embed, mut unread) = (false, vec![]);
    let mut merged_psd = None;
    let mut spots_left_out = false;
    let mut slices_from = None;
    let layers = switch_or(p, "layers", false, cmd)?;
    if switch_or(p, "hiddenLayers", false, cmd)? && !layers {
        return Err(bad(cmd, "hiddenLayers applies to a PSD file placed with layers: true"));
    }
    if opts.layer_comp.is_some() && !layers {
        return Err(bad(cmd, LAYER_COMP_ONLY));
    }
    // Slices come in with an embedded file (default on); a linked file shows its flat image.
    let linked = !layers && src.path.is_some() && bool_or(p, "link", true);
    let slices = switch_or(p, "importSlices", !linked, cmd)?;
    if slices && linked {
        return Err(bad(cmd, "importSlices: a linked PSD file is placed as its flat image; give link: false to embed it with its slices"));
    }
    if slices {
        slices_from = Some(file);
    }
    if layers {
        // Layers are embedded: a link shows the file's flat image.
        if switch_or(p, "link", false, cmd)? {
            return Err(bad(cmd, "layers: a linked PSD file is placed as its flat image; leave link out or give link: false"));
        }
        embed = true;
        let comp =
            fileio::psd_chosen_comp(file, opts.layer_comp.as_ref()).map_err(|e| fileio::psd_comp_cancelled(&e).unwrap_or_else(|| bad(cmd, e)))?;
        let spots = if comp.is_some() { Ok(None) } else { fileio::psd_spot_image(file, &cms::active()) };
        match spots {
            Ok(Some(mut img)) => {
                let (sx, sy) = pt_per_px(img.ppi);
                let natural = Rect::new(0.0, 0.0, img.width as f64 * sx, img.height as f64 * sy);
                let mut warnings = img.note.take().into_iter().collect::<Vec<_>>();
                if fileio::psd_info(file).is_ok_and(|info| info.layers > 0) {
                    warnings.push(fileio::PSD_KEEP_SPOTS.into());
                }
                psd.slices = psd_slices(slices_from, natural, &mut warnings)?;
                let clip = img.clip.clone().map(|(p, _)| p);
                return Ok(Loaded { name, format, art: Art::Image(img, clip), natural, warnings, link: None, board: None });
            }
            Ok(None) => {}
            Err(error) => {
                vectorcraft_doc::cancel::check()?;
                file.check()?;
                spots_left_out = true;
                unread.push(error.note());
                if matches!(error, fileio::SpotError::Damaged(_)) {
                    let has_layers = fileio::psd_info(file).is_ok_and(|info| info.layers > 0);
                    merged_psd = Some(if has_layers { fileio::psd_composite_before_layers(file) } else { fileio::psd_composite(file) });
                    vectorcraft_doc::cancel::check()?;
                    file.check()?;
                    if has_layers && matches!(&merged_psd, Some(Ok(_))) {
                        unread.push(fileio::PSD_MERGED_AFTER_SPOT_DAMAGE.into());
                    }
                }
            }
        }
        if !matches!(&merged_psd, Some(Ok(_))) {
            let read = fileio::psd_layers(file, opts.hidden_layers, comp.as_ref());
            // A canceled read, or a file that can't be read any further, isn't layers that can't be read.
            vectorcraft_doc::cancel::check()?;
            file.check()?;
            match read {
                Ok(Some(fileio::PsdLayers { doc, mut warnings, mut shapes })) => match psd_groups(doc, &mut shapes) {
                    Some((art, natural)) => {
                        psd.shapes = shapes;
                        psd.untagged_rgb = fileio::psdread::untagged_rgb(file);
                        if let Some(Err(e)) = merged_psd {
                            unread.push(format!("the merged image can't be read ({e}): the file was placed as its layers"));
                        }
                        warnings.append(&mut unread);
                        if fileio::psdread::merged_cut_short(file)? {
                            warnings.push(fileio::psdread::MERGED_CUT_SHORT.into());
                        }
                        if comp.is_some() {
                            warnings.extend(fileio::psd_comp_spot_note(file));
                        }
                        psd.slices = psd_slices(slices_from, natural, &mut warnings)?;
                        return Ok(Loaded { name, format, art, natural, warnings, link: None, board: None });
                    }
                    None if comp.is_some() => {
                        return Err(bad(cmd, "the layer comp shows no layer with art: give hiddenLayers: true to place its layers hidden"));
                    }
                    // No layer has art: the merged image, embedded.
                    None => unread.extend(warnings),
                },
                Ok(None) if comp.is_some() => return Err(bad(cmd, "no layers for the layer comp")),
                Err(e) if comp.is_some() => return Err(bad(cmd, format!("the layers can't be read ({e}), so the layer comp can't be applied"))),
                // No layers: the merged image, embedded.
                Ok(None) => {}
                Err(e) => {
                    unread.push(format!("{} ({e}): the file was placed as its merged image", fileio::PSD_LAYERS_UNREAD));
                }
            }
        }
    }
    // Editable layers already track converted inks and can be decoded again by PlaceRead.
    // A merged CMYK image needs the same context check as a separated image.
    psd.uses_cmyk_context = fileio::psd_uses_cmyk_context(file);
    let mut img = match merged_psd {
        Some(Ok(img)) => img,
        // `unread` has the note about the spot channels already.
        _ if spots_left_out => fileio::psd_composite(file)?,
        _ => fileio::psd_image(file)?,
    };
    fileio::note_untagged(&mut img, format.id, src.file, Some(fileio::psdread::untagged_rgb(file)))?;
    let (sx, sy) = pt_per_px(img.ppi);
    let natural = Rect::new(0.0, 0.0, img.width as f64 * sx, img.height as f64 * sy);
    let link = if embed { None } else { image_link(src, p, cmd)? };
    if let Some(note) = img.note.as_ref().filter(|note| !unread.contains(note)) {
        unread.push(note.clone());
    }
    let mut warnings: Vec<String> = unread.into_iter().chain(fileio::size_note(&img.blob.bytes)).collect();
    psd.slices = psd_slices(slices_from, natural, &mut warnings)?;
    let clip = img.clip.clone().map(|(path, _)| path);
    Ok(Loaded { name, format, art: Art::Image(img, clip), natural, warnings, link, board: None })
}

/// Where [`load_into`] is told that vector art goes: the transform of an HP-GL plot when `apply` knows it, the
/// document's coordinate limit, and the external references kept of a drawing.
type PlacedAt<'a> = (Option<Affine>, f64, Option<&'a KeptXrefs>);

/// The file `p` names, read into placeable art; a DXF drawing's Fit to Artboard fills `board`
/// (unless the params name their own box). A PDF/.ai page or an EPS file read from a path is placed
/// linked with Link when `link_pdf` (false for the queries, which read it embedded). A PSD or PSB
/// file's slices go to `slices`. A file an importer plug-in places (the one `importer` names, or one
/// no built-in format reads) is read by it ([`plugin_art`]). `given`: the file `p`'s `path` names, read
/// or opened already. `placed`: the transform an HP-GL plot takes once its center is at the origin, when
/// `apply` knows it, else [`hpgl_placed`]'s. `xrefs` keeps the external references of a drawing laid
/// out on `board`, which is read again when that changes.
fn load_into(
    p: &Value,
    cmd: &str,
    board: Option<Rect>,
    link_pdf: bool,
    given: Option<Given<'_>>,
    psd: &mut PsdPlaceInfo,
    layout: PlacedAt<'_>,
) -> Result<Loaded> {
    let opened = if given.is_none() { fileio::importer::place_in_parts(p, cmd, link_pdf)? } else { None };
    let (file, bytes) = match given {
        Some(Given::File(file)) => (Some(file), None),
        Some(Given::Bytes(bytes)) => (None, Some(bytes)),
        None => (opened.as_ref(), None),
    };
    let Some(file) = file else {
        let src = fileio::importer::place_source(p, cmd, bytes)?;
        let src = PlacedFile { name: src.name, path: src.path, file: FileSource::Shared(&src.bytes) };
        return load_file(p, cmd, board, link_pdf, src, psd, layout);
    };
    let path = str_param(p, "path").ok_or_else(|| bad(cmd, "give path"))?;
    // The roots in force now still apply to a file opened earlier.
    #[cfg(not(target_arch = "wasm32"))]
    fileio::may_read(path)?;
    let src = PlacedFile { name: path, path: Some(path), file: FileSource::File(file) };
    let loaded = load_file(p, cmd, board, link_pdf, src, psd, layout);
    // A file that changed while it was read is the error, whatever was made of it.
    src.file.finish()?;
    loaded
}

/// Reads the vector art of `of` that `file.place`'s params `p` place, as [`load_into`] is told where: an HP-GL
/// plot for the place it goes to, any other file by [`read_vector`].
fn read_placed_vector(
    p: &Value,
    of: &VectorFile<'_>,
    dxf: vectorcraft_cad::ImportOptions,
    board: Option<Rect>,
    (placed, limit, xrefs): PlacedAt<'_>,
    cmd: &str,
) -> Result<VectorRead> {
    if of.format.id != "hpgl" {
        let anchored = fileio::importer::is_drawing(of.format.id) && (dxf.fit || !dxf.center);
        return read_vector(of, dxf, anchored, xrefs, cmd);
    }
    // Every page of a plot in its own place. With `rect`, which scales the placed group to fit,
    // or with Replace, every page; else the pages whose art stays on the canvas where `apply`
    // places it.
    let placed = match placed {
        Some(m) => Some(m),
        None => hpgl_placed(p, board, cmd)?,
    };
    let read = vectorcraft_cad::hpgl::import_to_place_with_limit(of.file, placed, limit);
    // A file that changed meanwhile can look like something else.
    of.file.finish()?;
    let i = read.map_err(|e| match e {
        vectorcraft_cad::hpgl::ReadError::Source(e) => e.into(),
        vectorcraft_cad::hpgl::ReadError::Plot(why) => bad(cmd, why),
    })?;
    Ok(VectorRead { doc: i.document, warnings: i.warnings, format: of.format, images: None, inks: BTreeMap::new(), left: BTreeSet::new() })
}

/// The options that `file.place`'s params `p` give the reader of a file. A drawing is fitted to the
/// artboard `board` unless they say to what.
fn place_options(p: &Value, cmd: &str, board: Option<Rect>) -> Result<fileio::LoadOptions> {
    let mut opts = fileio::LoadOptions::from_params(cmd, p)?;
    if let Some(b) = board
        && p.get("dxf").and_then(|d| d.get("fitTo")).is_none()
    {
        opts.dxf.fit_to = (b.width(), b.height());
    }
    Ok(opts)
}

/// The file that the `path` of `file.place`'s params names, before it is decoded.
#[derive(Clone, Copy)]
enum Given<'a> {
    /// Its bytes ([`PlaceJob::with_bytes`]).
    Bytes(&'a Arc<Vec<u8>>),
    /// The file on disk, for its reader to take parts of it ([`PlaceJob::with_file`]).
    File(&'a fileio::OpenFile),
}

/// The file that `file.place`'s params name, in memory or on disk.
#[derive(Clone, Copy)]
pub(super) struct PlacedFile<'a> {
    /// Its path, or the name it was given with its data.
    pub name: &'a str,
    /// Where it is, when it was read from a file.
    pub path: Option<&'a str>,
    /// The file's contents are in memory or on disk.
    pub file: FileSource<'a>,
}

/// The file that a [`PlaceJob`] places, kept for reading it again.
enum KeptFile {
    /// All its bytes.
    Bytes(Arc<Vec<u8>>),
    /// The open file, left on disk.
    OnDisk(Arc<fileio::OpenFile>),
}

impl KeptFile {
    /// The file that the `path` of `file.place`'s params `p` names: left on disk when its reader takes parts of
    /// it ([`fileio::importer::place_in_parts`]), else read. `None` without a `path`.
    fn at_path(p: &Value) -> Result<Option<Self>> {
        match fileio::importer::place_in_parts(p, PLACE, true)? {
            Some(file) => Ok(Some(Self::OnDisk(Arc::new(file)))),
            None => Ok(fileio::importer::place_bytes(p, PLACE)?.map(Self::Bytes)),
        }
    }

    /// The same file for a later read, which goes on when it is gone from its path by then.
    fn detached(self) -> Self {
        match self {
            Self::OnDisk(file) => Self::OnDisk(Arc::new(file.again_without_path())),
            bytes => bytes,
        }
    }

    fn given(&self) -> Given<'_> {
        match self {
            Self::Bytes(bytes) => Given::Bytes(bytes),
            Self::OnDisk(file) => Given::File(file),
        }
    }
}

/// The `page` of `file.place`'s params `p` (1 without one).
fn page_param(p: &Value, cmd: &str) -> Result<usize> {
    let Some(v) = p.get("page") else { return Ok(1) };
    let page = v.as_u64().filter(|n| (1..=100_000).contains(n)).ok_or_else(|| bad(cmd, "page must be a whole number from 1"))?;
    Ok(page as usize)
}

/// Fails when `crop` is one of the boxes that only PDF pages have.
fn check_crop(crop: CropTo, cmd: &str) -> Result<()> {
    if matches!(crop, CropTo::Crop | CropTo::Bounding) {
        return Ok(());
    }
    Err(bad(cmd, format!("crop `{}`: only PDF pages have art, trim, bleed and media boxes; use \"crop\" or \"bounding\"", crop.id())))
}

/// The art `a` of the VectorCraft document or the PDF page `name`, placed without a link.
fn editable_copy(name: String, format: &'static Format, mut a: document::DocumentArt) -> Loaded {
    let warnings = a.take_warnings();
    let art = Art::Vector { src: Box::new(a.doc), nodes: a.nodes, clip: a.clip };
    Loaded { name, format, art, natural: a.frame, warnings, link: None, board: None }
}

/// Whether the file `name`, which starts with `head`, is placed by `file.place`'s params `p` as a linked
/// document, which holds the whole file: a VectorCraft document and, when `link_pdf`, a PDF or `.ai` page
/// or an EPS file. A page asked for with a password or with its text as outlines (`opts`) is embedded.
fn stays_linked(name: &str, head: &[u8], p: &Value, opts: &LoadOptions, link_pdf: bool) -> bool {
    let embedded = || opts.password.is_some() || opts.text_as != vectorcraft_pdf::TextAs::Text;
    bool_or(p, "link", true)
        && (document::is_native(name, head) || (link_pdf && (document::is_postscript(head) || (document::is_pdf(name, head) && !embedded()))))
}

/// [`stays_linked`] with the options that `p` gives command `cmd`. `false` when they are wrong, which
/// placing the file reports.
pub(super) fn placed_as_link(name: &str, head: &[u8], p: &Value, cmd: &str, link_pdf: bool) -> bool {
    LoadOptions::from_params(cmd, p).is_ok_and(|opts| stays_linked(name, head, p, &opts, link_pdf))
}

/// [`load_into`] of `src`. Each format is read by the reader that File › Open uses
/// ([`fileio::recognized`]), which takes the parts it needs of a file on disk.
fn load_file(
    p: &Value,
    cmd: &str,
    board: Option<Rect>,
    link_pdf: bool,
    src: PlacedFile<'_>,
    psd: &mut PsdPlaceInfo,
    layout: PlacedAt<'_>,
) -> Result<Loaded> {
    let name = fileio::file_name(src.name);
    let head = src.file.head();
    // Only the built-in PSD reader applies a layer comp.
    let comp_given = p.get("layerComp").is_some_and(|v| !v.is_null());
    if comp_given && (opens_as_text(src.name, head) || !fileio::detect(src.name, head).is_some_and(|f| matches!(f.id, "psd" | "psb"))) {
        return Err(bad(cmd, LAYER_COMP_ONLY));
    }
    if let Some(plugin) = fileio::importer::named_for_place(src.name, p, cmd)? {
        if comp_given {
            return Err(bad(cmd, LAYER_COMP_ONLY));
        }
        return plugin_art(name, src, &plugin, p, cmd);
    }
    if let Some(kind) = TextFile::of(src.name, src.file)? {
        return text_art(name, kind, src.file, p, cmd);
    }
    // The first bytes of a file on disk can tell that only an importer reads it.
    if let FileSource::File(file) = src.file
        && let Some(plugin) = fileio::importer::for_place_in_parts(src.name, file.head(), file.len())
    {
        return plugin_art(name, src, &plugin, p, cmd);
    }
    let (format, file) = fileio::recognized(src.name, src.file)?;
    let src = PlacedFile { file, ..src };
    if !fileio::importer::built_in(format, file.head())
        && let Some(plugin) = fileio::importer::for_place(src.name)
    {
        return plugin_art(name, src, &plugin, p, cmd);
    }
    let Some(format) = format else {
        return Err(bad(cmd, format!("can't place `{name}`: not a format VectorCraft reads (see document.formats)")));
    };
    let page = page_param(p, cmd)?;
    let opts = place_options(p, cmd, board)?;
    // PostScript .ai files are read like EPS.
    let pdf = matches!(format.id, "pdf" | "ai" | "ait") && !vectorcraft_pdf::is_postscript(file.head());
    if !pdf {
        check_crop(opts.crop, cmd)?;
    }
    let crop = opts.crop != CropTo::Bounding;
    // A DCS file stays linked to its file, which its plates print from; its parameters are checked
    // as an EPS file's are.
    if dcs::file_is_dcs(file)? {
        return dcs_art(name, format, src, p, cmd);
    }
    if let Some(path) = src.path.filter(|_| stays_linked(src.name, file.head(), p, &opts, link_pdf)) {
        let page_box = if pdf { document::page_box(opts.crop) } else { PageBox::Crop };
        return linked_document(name, format, (src, path), page as u32, (!crop, page_box), cmd);
    }
    match format.id {
        "vectorcraft" | "template" => native_copy(name, format, src, page as u32, !crop, cmd),
        "psd" | "psb" => load_psd_art(name, format, src, p, cmd, &opts, psd),
        _ if format.raster => image_art(name, format, src, p, cmd, &opts),
        _ if pdf => pdf_page(name, format, src, page, opts, cmd),
        _ => {
            let of = VectorFile { name: src.name, path: src.path, file, format };
            let read = read_placed_vector(p, &of, opts.dxf, board, layout, cmd)?;
            place_vector(p, cmd, name, read, page, crop)
        }
    }
}

/// The text of `file`, a file of the kind `kind`, as [`load_file`] places it.
fn text_art(name: String, kind: TextFile, file: FileSource<'_>, p: &Value, cmd: &str) -> Result<Loaded> {
    let (story, warnings) = kind.story(file, kind.options(p, cmd)?, cmd)?;
    if story.plain_text().trim().is_empty() {
        return Err(bad(cmd, format!("`{name}` has no text to place")));
    }
    Ok(Loaded { name, format: kind.format(), art: Art::Text(story), natural: TEXT_FRAME, warnings, link: None, board: None })
}

/// The plates of the DCS file `src`, linked. The whole file is read.
fn dcs_art(name: String, format: &'static Format, src: PlacedFile<'_>, p: &Value, cmd: &str) -> Result<Loaded> {
    let path = src.path.filter(|_| bool_or(p, "link", true)).map(fileio::absolute_path).ok_or_else(|| bad(cmd, dcs::LINK_ONLY))?;
    let bytes = document::held(&name, src.file, cmd)?.bytes();
    let a = dcs::read(bytes, Some(&path)).map_err(|e| if matches!(e, EngineError::Cancelled) { e } else { bad(cmd, format!("{name}: {e}")) })?;
    let link = super::links::link_info(&path, bytes);
    let (natural, warnings) = (a.page, a.warnings.clone());
    Ok(Loaded { name, format, art: Art::Dcs(Box::new(a)), natural, warnings, link: Some(link), board: None })
}

/// Artboard or page `page` of the document `src` at `path`, linked: its box `page_box`, or its art's bounds
/// when `bounding`. The placed document holds the whole file.
fn linked_document(
    name: String,
    format: &'static Format,
    (src, path): (PlacedFile<'_>, &str),
    page: u32,
    (bounding, page_box): (bool, PageBox),
    cmd: &str,
) -> Result<Loaded> {
    let file = document::held(&name, src.file, cmd)?;
    let s = document::source(src.name, file, Some(path), page, bounding, page_box, cmd)?;
    let link = LinkInfo { page: Some(page), ..super::links::link_info(path, file.bytes()) };
    let (natural, warnings) = (s.frame, s.warnings.clone());
    Ok(Loaded { name, format, art: Art::Document(Box::new(s), link.clone(), bounding), natural, warnings, link: Some(link), board: None })
}

/// Artboard `page` of the VectorCraft document `src` as an editable copy.
fn native_copy(name: String, format: &'static Format, src: PlacedFile<'_>, page: u32, bounding: bool, cmd: &str) -> Result<Loaded> {
    let a = match src.file {
        FileSource::File(_) => document::native_art(src.name, src.file, page, bounding, cmd)?,
        memory => document::document_art(src.name, fileio::FileBytes::whole(memory)?, src.path, page, bounding, PageBox::Crop, cmd)?,
    };
    Ok(editable_copy(name, format, a))
}

/// Returns the image's link information and hashes the file only when Place keeps the link.
fn image_link(src: PlacedFile<'_>, p: &Value, cmd: &str) -> Result<Option<LinkInfo>> {
    let kept = cmd == PLACE && bool_or(p, "link", true);
    src.path.map(|path| super::links::link_info_of(path, src.file, kept)).transpose()
}

/// The image of the raster image file `src`, which is no PSD or PSB file.
fn image_art(name: String, format: &'static Format, src: PlacedFile<'_>, p: &Value, cmd: &str, opts: &LoadOptions) -> Result<Loaded> {
    let mut img = fileio::image_to_place(src.name, format, src.file, opts)?;
    // The document holds the file's own buffer: a given one with much spare room is cut to size.
    if let FileSource::Shared(bytes) = src.file
        && Arc::ptr_eq(&img.blob.bytes, bytes)
    {
        img.blob.bytes = fileio::FileBytes::Shared(bytes).to_shared();
    }
    let (sx, sy) = pt_per_px(img.ppi);
    let natural = Rect::new(0.0, 0.0, img.width as f64 * sx, img.height as f64 * sy);
    let link = image_link(src, p, cmd)?;
    let warnings = img.note.iter().cloned().chain(fileio::size_note(&img.blob.bytes)).collect();
    let clip = img.clip.clone().map(|(path, _)| path);
    Ok(Loaded { name, format, art: Art::Image(img, clip), natural, warnings, link, board: None })
}

/// The bytes that page `page` (1-based) of the PDF, `.ai` or `.ait` file `name` (`file`) is read from: the
/// parts that the page needs of a file on disk, kept in `excerpt`, or all of the file, also when an earlier
/// read left it in memory.
fn page_bytes<'b>(
    name: &str,
    format: &Format,
    file: FileSource<'b>,
    page: usize,
    opts: &LoadOptions,
    excerpt: &'b mut Option<Arc<Vec<u8>>>,
    cmd: &str,
) -> Result<fileio::FileBytes<'b>> {
    if matches!(file, FileSource::File(file) if file.is_held_whole()) {
        return fileio::FileBytes::whole(file);
    }
    if let Some(parts) = fileio::page_to_place(name, format, file, page, opts, excerpt)? {
        return fileio::FileBytes::whole(parts);
    }
    document::held(&fileio::file_name(name), file, cmd)
}

/// The bytes of the file on disk `file` named `name` that File › Place reads its page `page` (zero-based)
/// from, for [`pdf_preview_document`]. A file whose parts can't be told apart is read whole once, and
/// `file` holds it from then on.
pub fn pdf_page_bytes(name: &str, file: &fileio::OpenFile, page: usize, opts: &LoadOptions) -> Result<Arc<Vec<u8>>> {
    let format = fileio::detect(name, file.head())
        .filter(|_| document::is_pdf(name, file.head()))
        .ok_or_else(|| bad(PLACE, format!("`{}` is not a PDF", fileio::file_name(name))))?;
    let page = page.checked_add(1).ok_or_else(|| bad(PLACE, "page must be a whole number from 1"))?;
    let source = FileSource::File(file);
    let mut excerpt = None;
    let read = page_bytes(name, format, source, page, opts, &mut excerpt, PLACE);
    // A file that changed while it was read is the error, whatever the reader made of it.
    source.finish()?;
    read.map(|bytes| match bytes {
        fileio::FileBytes::Shared(bytes) => Arc::clone(bytes),
        fileio::FileBytes::Borrowed(bytes) => Arc::new(bytes.to_vec()),
    })
}

/// Page `page` of the PDF, `.ai` or `.ait` file `src`, embedded.
fn pdf_page(name: String, format: &'static Format, src: PlacedFile<'_>, page: usize, opts: LoadOptions, cmd: &str) -> Result<Loaded> {
    let mut excerpt = None;
    let file = page_bytes(src.name, format, src.file, page, &opts, &mut excerpt, cmd)?;
    let bounding = opts.crop == CropTo::Bounding;
    let a = pdf_art(src.name, (file, None, PdfArtUse::Editable), Some(super::links::LinkBase::file(src.path)), page, opts, bounding, cmd)?;
    Ok(editable_copy(name, format, a))
}

/// A file placed as vector art.
struct VectorFile<'a> {
    name: &'a str,
    /// Where it is, when it was read from a file.
    path: Option<&'a str>,
    file: FileSource<'a>,
    format: &'static Format,
}

/// What was read of a [`VectorFile`].
struct VectorRead {
    doc: Document,
    warnings: Vec<String>,
    format: &'static Format,
    /// For a drawing that lands where the artboard it was laid out on does, the images of [`LaidOut`].
    images: Option<Vec<(NodeId, String)>>,
    inks: BTreeMap<String, InkSource>,
    left: BTreeSet<String>,
}

/// Reads the vector art of `of` for command `cmd`. Of the open options, only those of a DXF or DWG drawing
/// (`dxf`) apply: the color mode stays the file's. `anchored`: a drawing that lands where the artboard it is
/// laid out on does, whose external references `xrefs` keeps.
fn read_vector(of: &VectorFile<'_>, dxf: vectorcraft_cad::ImportOptions, anchored: bool, xrefs: Option<&KeptXrefs>, cmd: &str) -> Result<VectorRead> {
    let &VectorFile { name, path, file, format } = of;
    // Its path finds the files it links to (a DXF drawing's external references, an SVG's images).
    let xrefs = xrefs.filter(|_| anchored);
    let o = fileio::LoadOptions { dxf, path: path.map(str::to_string), xrefs: xrefs.cloned(), ..Default::default() };
    let mut l = fileio::load_source_with(name, file, &o)?;
    if xrefs.is_some_and(KeptXrefs::take_used) {
        l.warnings.push(KEPT_FILES.to_owned());
    }
    // An Affinity file whose native document couldn't be read is only its preview: it
    // must never silently stand in for the art.
    if l.preview_only {
        let name = fileio::file_name(name);
        return Err(bad(
            cmd,
            format!(
                "{name}: only this Affinity file's embedded preview could be read; use File › Open to see it with its warning, or export SVG or PDF from Affinity before placing"
            ),
        ));
    }
    // One spelling for the paths that name the same file from the drawing's folder.
    let full = |image: String| fileio::document_path(&image, path).unwrap_or(image);
    let images = anchored.then(|| super::links::image_paths(&l.doc).into_iter().map(|(id, image)| (id, full(image))).collect());
    // Linked images show their files, found from its folder.
    let links = super::links::resolve(&mut l.doc, super::links::LinkBase::file(path), false, false);
    vectorcraft_doc::cancel::check()?;
    l.clear_resolved_link_warnings();
    l.warnings.extend(links.warnings);
    if matches!(format.id, "dxf" | "dwg" | "freehand") {
        l.warnings.extend(fileio::dxfimport::missing_image_notes(&links.missing));
        super::links::anchor_missing_relative(&mut l.doc, super::links::LinkBase::file(path));
    }
    Ok(VectorRead { doc: l.doc, warnings: l.warnings, format: l.format, images, inks: links.inks, left: links.left })
}

/// The objects of `read` that placing the file `name` puts on the canvas: with `crop`, those of `page`
/// within its artboard.
fn place_vector(p: &Value, cmd: &str, name: String, read: VectorRead, page: usize, crop: bool) -> Result<Loaded> {
    let VectorRead { mut doc, mut warnings, format, images, inks, left } = read;
    let drawing = fileio::importer::is_drawing(format.id);
    doc.drop_edit_modes();
    // Native editing data stores the page fill as metadata, rather than a layer object.
    if !matches!(format.id, "svg" | "svgz" | "dxf" | "hpgl")
        && !fileio::reads_as_dwg(format.id)
        && let Some(filled) = doc.with_artboard_fills([page - 1])
    {
        doc = filled;
    }
    let board = doc.artboards.first().zip(images).map(|(a, images)| LaidOut { rect: a.rect, images, inks, left });
    if matches!(format.id, "svg" | "svgz") {
        group_styled_layers(&mut doc, true, &mut warnings);
    }
    let layers = std::mem::take(&mut doc.layers);
    let drawn = doc.without_template_sublayers();
    let symbols = drawn.symbol_boxes();
    let (nodes, clip, bounds) = if matches!(format.id, "svg" | "svgz" | "dxf" | "hpgl") || fileio::reads_as_dwg(format.id) {
        // An SVG with `crop: "crop"` asked for is framed and clipped by its viewBox (its artboard),
        // as a PDF by its page: art drawn on a shared canvas keeps its place and scale (#788). By
        // default, as Illustrator places one, it is its art's bounds.
        let framed = matches!(format.id, "svg" | "svgz") && crop && p.get("crop").is_some();
        let frame = doc.artboards.first().map(|a| a.rect).filter(|_| framed);
        let mut nodes: Vec<Node> = layers.iter().flat_map(|l| layer_objects(l, false)).collect();
        if drawing {
            // With merged layers, the objects of a drawing hold the states of its layers. Hidden
            // layers are left out, and the objects of locked ones arrive unlocked, as without it.
            nodes.retain(|n| n.visible);
            nodes.iter_mut().for_each(|n| n.locked = false);
        }
        let bounds = if frame.is_none() { placed_bounds(&symbols, &nodes, matches!(format.id, "svg" | "svgz")) } else { None };
        (nodes, frame, bounds)
    } else {
        let board = doc.artboards.get(page - 1).map(|a| a.rect).ok_or_else(|| no_page(cmd, page, &name, doc.artboards.len()))?;
        // An EPS file's art is whatever lies on the artboard.
        let (nodes, bounds, approximated) = on_artboard(&symbols, &layers, board, crop);
        if approximated {
            warnings.push(OPENED_CLIP_BOUNDS.into());
        }
        (nodes, crop.then_some(board), bounds)
    };
    let natural = clip.or(bounds).filter(|r| r.width() > 0.0 || r.height() > 0.0).ok_or_else(|| no_art(cmd, &format!("`{name}`"), &warnings))?;
    let (nodes, flows_between_layers) = join_layers(&doc, &layers, nodes);
    if flows_between_layers {
        warnings.push(FLOWS_BETWEEN_LAYERS.to_owned());
    }
    // The placed objects get new ids.
    warnings.extend(super::typecmd::hidden_text_warning(&doc, &nodes, false));
    Ok(Loaded { name, format, art: Art::Vector { src: Box::new(doc), nodes, clip }, natural, warnings, link: None, board })
}

/// The box placed `nodes` are centered by: the bounds of what they draw ([`shown_bounds`]), for the
/// art of an SVG file (`svg`) without the clips that show no art ([`svg_measurement_art`]).
fn placed_bounds(symbols: &SymbolBoxes, nodes: &[Node], svg: bool) -> Option<Rect> {
    if !svg {
        return shown_bounds(symbols, nodes);
    }
    nodes.iter().fold(None, |bounds, node| {
        let measured = svg_measurement_art(node, false).and_then(|art| exported_bounds(symbols, Arc::new(art.into_owned())));
        craft_geom::union_opt(bounds, measured)
    })
}

/// The bounds that `file.place` uses to center an imported DXF or DWG drawing.
pub fn drawing_place_bounds(doc: &Document) -> Option<Rect> {
    let drawn = doc.without_template_sublayers();
    let symbols = drawn.symbol_boxes();
    let nodes: Vec<Node> = doc.layers.iter().flat_map(|l| layer_objects(l, false)).collect();
    shown_bounds(&symbols, &nodes)
}

/// Returns the art used to measure an SVG for placement. A clip that shows no art stays in the
/// measurement if an enclosing group or layer paints its frame. The function copies only
/// containers whose measured children change.
fn svg_measurement_art(node: &Node, painted: bool) -> Option<Cow<'_, Node>> {
    if !node.visible {
        return Some(Cow::Borrowed(node));
    }
    let children = match &node.kind {
        NodeKind::Group { clip: false, children } | NodeKind::Layer { clip: false, children, .. } => children,
        NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. } => {
            return (painted || node.shows_art()).then_some(Cow::Borrowed(node));
        }
        _ => return Some(Cow::Borrowed(node)),
    };
    let painted = painted || node.appearance.paints_members();
    let mut measured: Option<Vec<Arc<Node>>> = None;
    for (index, child) in children.iter().enumerate() {
        match svg_measurement_art(child, painted) {
            Some(Cow::Borrowed(_)) => {
                if let Some(kept) = &mut measured {
                    kept.push(child.clone());
                }
            }
            Some(Cow::Owned(art)) => measured.get_or_insert_with(|| children[..index].to_vec()).push(Arc::new(art)),
            None => {
                measured.get_or_insert_with(|| children[..index].to_vec());
            }
        }
    }
    Some(match measured {
        Some(measured) => {
            let mut art = node.clone();
            *art.children_mut()? = measured;
            Cow::Owned(art)
        }
        None => Cow::Borrowed(node),
    })
}

/// The file `src` (named `name`), read by importer plug-in `plugin` with `p`'s
/// `params`, as art to place: its objects in paint order, guides left out, in a group whose natural
/// box is the bounds of what they draw. The placed group is embedded and its image links are kept.
fn plugin_art(name: String, src: PlacedFile<'_>, plugin: &vectorcraft_plugins::Plugin, p: &Value, cmd: &str) -> Result<Loaded> {
    let (format, mut doc, mut warnings) = fileio::importer::read_for_place(src, plugin, p, cmd)?;
    let layers = std::mem::take(&mut doc.layers);
    let nodes: Vec<Node> = layers.iter().flat_map(|l| layer_objects(l, false)).collect();
    let (nodes, flows_between_layers) = join_layers(&doc, &layers, nodes);
    if flows_between_layers {
        warnings.push(FLOWS_BETWEEN_LAYERS.to_owned());
    }
    let natural = shown_bounds(&doc.without_template_sublayers().symbol_boxes(), &nodes)
        .filter(|r| r.width() > 0.0 || r.height() > 0.0)
        .ok_or_else(|| bad(cmd, format!("`{name}` has no art to place")))?;
    Ok(Loaded { name, format, art: Art::Vector { src: Box::new(doc), nodes, clip: None }, natural, warnings, link: None, board: None })
}

/// The art of the open document `st` as one group named `name`, for [`add_group`]: the art of every
/// artboard and beside them, with the artboards' background colors behind it. Hidden and template
/// layers and guides are left out, as File › Place leaves them out, and so are those inside groups
/// ([`without_left_out`]). A layer with a look of its own becomes a group with that look
/// ([`layer_objects`]). The error for a document without art gives `warnings`, those of the read of
/// its file.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn document_group(st: &crate::DocState, name: &str, warnings: &[String], cmd: &str) -> Result<DocumentGroup> {
    let mut doc = (*st.doc).clone();
    super::links::anchor_missing_relative(&mut doc, super::links::LinkBase::of(st));
    doc.drop_edit_modes();
    if let Some(filled) = doc.with_artboard_fills(0..doc.artboards.len()) {
        doc = filled;
    }
    // Type is measured in the document's own composite fonts, whichever document is in front.
    let fonts = doc.composite_fonts.clone();
    let _fonts = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&fonts);
    let layers = std::mem::take(&mut doc.layers);
    let mut nodes: Vec<Node> = layers.iter().flat_map(|l| layer_objects(l, true)).filter(|n| !n.is_guide()).collect();
    for node in &mut nodes {
        if let Some(kept) = without_left_out(node, false) {
            *node = kept;
        }
    }
    let (nodes, flows_between_layers) = join_layers(&doc, &layers, nodes);
    let svg = matches!(fileio::extension(name).as_str(), "svg" | "svgz");
    let natural = placed_bounds(&doc.without_template_sublayers().symbol_boxes(), &nodes, svg)
        .filter(|r| r.width() > 0.0 || r.height() > 0.0)
        .ok_or_else(|| no_art(cmd, &format!("`{name}`"), warnings))?;
    Ok(DocumentGroup { name: name.to_string(), src: Box::new(doc), nodes, natural, flows_between_layers })
}

/// An open document's art, ready to join another document ([`document_group`]).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct DocumentGroup {
    name: String,
    /// The document, its layers taken: the source of the art's resources.
    src: Box<Document>,
    nodes: Vec<Node>,
    natural: Rect,
    /// Whether its type can flow around a wrap object that was on another layer ([`join_layers`]).
    flows_between_layers: bool,
}

/// Add `group` to the active document at the top of the layer new art goes to, centered on the first
/// artboard as File › Place centers art without `at`, as an undo step named `label`. The group and
/// the objects `placed_before` are selected. Returns the group's id and the warnings of placing it: type
/// that can flow around an object of another layer, and a blend whose random keys stayed live.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn add_group(s: &mut Session, label: &str, group: DocumentGroup, placed_before: &[NodeId], cmd: &str) -> Result<(NodeId, Vec<String>)> {
    let DocumentGroup { name, mut src, mut nodes, natural, flows_between_layers } = group;
    let st = s.doc()?;
    let parent = st.target_parent()?;
    let center = st.doc.artboards.first().map(|a| a.rect.center()).unwrap_or_default();
    let m = Affine::translate(center - natural.center());
    let _limit = vectorcraft_doc::canvas::CoordLimit::set(st.doc.coord_limit());
    let random_blend_refused = settle_random(&mut nodes);
    if !crate::sanity::rect_in_range(m.transform_rect_bbox(retained_bounds(&src, &nodes, natural))) {
        return Err(bad(cmd, "placed art lies outside the canvas"));
    }
    symbols::fit(&mut src, &mut nodes, m, cmd)?;
    let (id, random_blend_refused) = s.edit(label, |d, sel| {
        let (group, definition_blend_refused) = vector_group(d, *src, nodes, None, name, cmd)?;
        let node = placed(group, m);
        let id = d.insert(parent, usize::MAX, node)?;
        sel.set(placed_before.iter().copied().filter(|id| d.node(*id).is_some()).chain([id]));
        Ok((id, random_blend_refused || definition_blend_refused))
    })?;
    let mut warnings: Vec<String> = flows_between_layers.then(|| FLOWS_BETWEEN_LAYERS.to_owned()).into_iter().collect();
    vectorcraft_flatten::placed::note_random_blend_refused(&mut warnings, random_blend_refused);
    Ok((id, warnings))
}

/// `natural` grown to the geometric bounds of every object in `nodes`, art of `src`, and in their
/// opacity masks.
fn retained_bounds(src: &Document, nodes: &[Node], natural: Rect) -> Rect {
    let symbols = src.symbol_boxes();
    nodes.iter().fold(natural, |retained, node| with_bounds_of(&symbols, node, retained))
}

/// `retained` grown to the geometric bounds of `node`, of every object in it and in their opacity
/// masks.
fn with_bounds_of(symbols: &SymbolBoxes, node: &Node, mut retained: Rect) -> Rect {
    vectorcraft_doc::swatches::walk_with_masks(node, &mut |node| {
        if let Some(bounds) = node.geometric_bounds_with(symbols) {
            retained = retained.union(bounds);
        }
    });
    retained
}

/// The [`retained_bounds`] of `nodes`, art of `src` that `m` places clipped to `clip`. When they reach
/// past the canvas, the objects of a group that lie beside the clip and past the canvas are taken out of
/// it ([`take_out_far`]), with a warning.
fn fitted_bounds(src: &Document, nodes: &mut [Node], clip: Option<Rect>, natural: Rect, m: Affine, warnings: &mut Vec<String>) -> Rect {
    let fits = |bounds: Rect| crate::sanity::rect_in_range(m.transform_rect_bbox(bounds));
    let retained = retained_bounds(src, nodes, natural);
    let Some(board) = clip.filter(|_| !fits(retained)) else { return retained };
    let drawn = src.without_template_sublayers();
    let placed: Vec<Arc<Node>> = nodes.iter().cloned().map(Arc::new).collect();
    let past = vectorcraft_render::effects::clip_copies_pass_limit(&drawn, &placed);
    let measure = PlacementMeasure::new(&drawn, &placed, past);
    let symbols = measure.symbols().unwrap_or_else(|| drawn.symbol_boxes());
    let stored = src.symbol_boxes();
    let on_board = |n: &Arc<Node>| lies_on(&symbols, &measure.art(n, false), board);
    let within = |n: &Node| fits(with_bounds_of(&stored, n, natural));
    let groups = nodes.iter_mut().filter(|n| matches!(n.kind, NodeKind::Group { clip: false, .. }));
    match groups.map(|group| take_out_far(group, &on_board, &within)).sum::<usize>() {
        0 => return retained,
        1 => warnings.push("1 object beside the artboard was left out: it would lie outside the canvas".into()),
        n => warnings.push(format!("{n} objects beside the artboard were left out: they would lie outside the canvas")),
    }
    retained_bounds(src, nodes, natural)
}

/// Takes the objects that are neither `on_board` nor `within` the canvas out of `group`, and out of the
/// groups and sublayers in it that are on the board, do not clip and have no look that depends on all
/// their objects ([`paints_as_one`]) → how many. What an object draws, its effects included, decides
/// whether it is on the board, so any group in `group` that draws nothing there is taken out whole, as
/// one object. When none of the objects of `group` is on the board, it keeps them all, and so does a
/// live group, such as a graph or a Live Paint group, whose objects are the parts of one object.
fn take_out_far(group: &mut Node, on_board: &impl Fn(&Arc<Node>) -> bool, within: &impl Fn(&Node) -> bool) -> usize {
    if super::flatten::is_live_group(group) {
        return 0;
    }
    let Some(children) = group.children_mut() else { return 0 };
    let shown: Vec<bool> = children.iter().map(on_board).collect();
    if !shown.contains(&true) {
        return 0;
    }
    let held = children.len();
    let mut shown = shown.into_iter();
    let mut inside = 0;
    children.retain_mut(|child| {
        let shown = shown.next() == Some(true);
        if within(child) {
            return true;
        }
        let plain = matches!(child.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. }) && !paints_as_one(child);
        if shown && plain {
            inside += take_out_far(Arc::make_mut(child), on_board, within);
        }
        shown
    });
    held - children.len() + inside
}

/// Whether the fills, strokes or effects of `n` itself, a group or layer, draw: they can fit the bounds of
/// all its objects, and an effect can draw an object elsewhere than it lies.
fn paints_as_one(n: &Node) -> bool {
    n.appearance.paints_members() || n.appearance.effects.iter().any(|e| e.visible)
}

/// A PSD or PSB file's layers, read as `document.open` reads them into `doc`, as art to place: an
/// image or a path for each layer and a group for each layer group, bottom first, with the layer's name,
/// visibility, opacity, blend mode and opacity mask. The art's natural box is the file's canvas,
/// where the merged image would lie, and the art is clipped to the canvas when layers reach past it.
/// None when no layer brought any art in. The colors of the file's `shapes` follow the paths.
fn psd_groups(mut doc: Document, shapes: &mut fileio::PsdShapeColors) -> Option<(Art, Rect)> {
    let canvas = doc.artboards.first()?.rect;
    let nodes = psd_objects(&std::mem::take(&mut doc.layers), shapes);
    // Hidden layers count too: showing one later must not draw past the canvas.
    let symbols = doc.symbol_boxes();
    let reached = nodes.iter().fold(None, |acc, n| craft_geom::union_opt(acc, reach(&symbols, n)))?;
    let past = reached.union(canvas) != canvas;
    Some((Art::Vector { src: Box::new(doc), nodes, clip: past.then_some(canvas) }, canvas))
}

/// The slices of the PSD or PSB file `file` (none without it) laid over `canvas`, the natural box
/// of its art; their warnings go to `warnings`. Returns an error if the read is canceled.
fn psd_slices(file: Option<&PsdSource<'_>>, canvas: Rect, warnings: &mut Vec<String>) -> Result<Slices> {
    let Some(file) = file else { return Ok(vec![]) };
    let (slices, notes) = fileio::psd_slices(file, canvas)?;
    warnings.extend(notes);
    Ok(slices)
}

/// The bounds of `n` and every object inside it, hidden ones included.
fn reach(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    match n.children() {
        Some(kids) => kids.iter().fold(None, |acc, k| craft_geom::union_opt(acc, reach(symbols, k))),
        None => n.geometric_bounds_with(symbols),
    }
}

/// The layers a PSD import made as objects: a layer of sublayers as a group of them, and a layer
/// holding one image or path as that object, each with the layer's id, name, visibility, opacity,
/// blend mode, isolation and opacity mask. The colors in `shapes` go to the ids of the objects.
fn psd_objects(layers: &[Arc<Node>], shapes: &mut fileio::PsdShapeColors) -> Vec<Node> {
    layers
        .iter()
        .map(|l| {
            let mut n = (**l).clone();
            let NodeKind::Layer { children, .. } = &l.kind else { return n };
            n.kind = match &children[..] {
                [c] if matches!(c.kind, NodeKind::Image(_) | NodeKind::Path { .. }) => {
                    n.appearance = c.appearance.clone();
                    if let Some(color) = shapes.fills.remove(&c.id) {
                        shapes.fills.insert(l.id, color);
                    }
                    c.kind.clone()
                }
                _ => NodeKind::Group { children: psd_objects(children, shapes).into_iter().map(Arc::new).collect(), clip: false },
            };
            n
        })
        .collect()
}

/// What [`pdf_art`] reads a page for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PdfArtUse {
    /// Objects of the document, whose type can be edited.
    Editable,
    /// A page that is only drawn.
    Preview,
    /// Pages that are only drawn, of a file whose editing attachment was already checked.
    LinkedPages,
}

/// Page `page` (1-based) of the PDF/.ai/.ait file `src` (`file`) as art to place: clipped to the box `opts.crop` names, or (`bounding`) the bounds of its
/// art; read with `opts.password`. Only the page placed is read. A .ai saved without PDF
/// compatibility is read from its editing data, as it opens, and placed as an EPS is: the art on
/// artboard `page`, its linked images found from its folder. So is page 1 of a .ai or PDF whose
/// PDF part can't be read. A shared `file` is read without a copy of it. `opened`, when given, is
/// the PDF `file` already read ([`fileio::FileBytes::open_pdf`] with `opts`' password): its pages are
/// read without reading the file again. Editable copies recover type sizes from the editing data.
/// When `base` is absent, output recovery verifies and resolves the editing data's stored links.
fn pdf_art(
    src: &str,
    (file, opened, usage): (fileio::FileBytes<'_>, Option<&vectorcraft_pdf::Opened>, PdfArtUse),
    base: Option<super::links::LinkBase<'_>>,
    page: usize,
    opts: fileio::LoadOptions,
    bounding: bool,
    cmd: &str,
) -> Result<document::DocumentArt> {
    let name = fileio::file_name(src);
    let index = page.checked_sub(1).ok_or_else(|| bad(cmd, "page must be a whole number from 1"))?;
    let mut o = fileio::LoadOptions { crop: if bounding { CropTo::Crop } else { opts.crop }, ..opts };
    let bytes = file.bytes();
    // Reuse the parsed PDF for the page, the editing attachment check, and text size recovery.
    vectorcraft_doc::cancel::check()?;
    let parsed = opened.is_none().then(|| file.open_pdf(o.password.as_deref()).ok()).flatten();
    let opened = opened.or(parsed.as_ref());
    if usage == PdfArtUse::Editable
        && o.text_as_default.is_some_and(|t| t != o.text_as)
        && let Some(opened) = opened
        && let Some(format) = fileio::detect(src, bytes)
    {
        o.text_as = o.text_as_for(format.id, fileio::carries_copy(opened));
    }
    let page_document = |i: usize| {
        vectorcraft_doc::cancel::quiet(|| match (opened, file) {
            (Some(opened), _) => fileio::opened_page_document(bytes, opened, i, &o),
            (None, fileio::FileBytes::Shared(shared)) => fileio::shared_page_document(shared, i, &o),
            (None, fileio::FileBytes::Borrowed(bytes)) => fileio::page_document(bytes, i, &o),
        })
    };
    let mut read = page_document(index);
    // A read Cancel cut short tries no other reading of the file.
    vectorcraft_doc::cancel::check()?;
    // Such a file can have more artboards than placeholder pages.
    if page > 1
        && read.is_err()
        && let Err(e) = page_document(0)
        && fileio::is_placeholder(&e)
    {
        read = Err(e);
    }
    vectorcraft_doc::cancel::check()?;
    let editing = opened.filter(|_| usage != PdfArtUse::LinkedPages);
    let read = vectorcraft_doc::cancel::quiet(|| fileio::page_or_editing_data(src, file, editing, &o, index, read));
    vectorcraft_doc::cancel::check()?;
    let (mut doc, mut warnings, alone) = read.map_err(|e| if matches!(e, EngineError::Cancelled) { e } else { bad(cmd, format!("{name}: {e}")) })?;
    // A PDF-compatible AI page can carry an editor's copy but still be imported from the page.
    // Honor the opt-in after deciding whether the placement restored editing artwork.
    let fallback_text = o.text_as_for("ai", false);
    if !alone
        && o.text_as_default_for_ai
        && fallback_text != o.text_as
        && fileio::detect(src, bytes).is_some_and(|format| format.id == "ai")
        && let Some(opened) = opened
    {
        let fallback = fileio::LoadOptions { text_as: fallback_text, ..o.clone() };
        let (page_doc, page_warnings) = fileio::opened_page_document(bytes, opened, index, &fallback)?;
        doc = page_doc;
        warnings = page_warnings;
    }
    let recovered_type_sizes = if !alone
        && usage == PdfArtUse::Editable
        && let Some(opened) = opened
    {
        let options = LoadOptions { pages: Some(page.to_string()), ..o };
        fileio::recover_type_sizes(opened, &options, &mut doc)?.is_some()
    } else {
        false
    };
    // Linked images show their files, found from its folder. Its placed documents can place this
    // file again: one already being read further up, or past the most nested reads, keeps its links
    // as stored, as a VectorCraft document's do.
    if alone
        && let Some(base) = base
        && let Some(_resolving) = document::resolving(bytes)
    {
        let links = super::links::resolve(&mut doc, base, false, false);
        fileio::clear_resolved_preview_notices(&doc, &mut warnings);
        warnings.extend(links.warnings);
    }
    // A nested read Cancel cut short leaves a link unresolved; such art isn't returned to be cached.
    vectorcraft_doc::cancel::check()?;
    doc.drop_edit_modes();
    // Restored artwork keeps its fill in artboard metadata; only this page's fill is placed.
    if alone && let Some(filled) = doc.with_artboard_fills([index]) {
        doc = filled;
    }
    let layers = std::mem::take(&mut doc.layers);
    let drawn = doc.without_template_sublayers();
    let symbols = drawn.symbol_boxes();
    // The page placed is a PDF import's only one, with one layer; the editing data's art is
    // whatever lies on the artboard.
    let index = if alone { index } else { 0 };
    let board = doc.artboards.get(index).map(|a| a.rect).ok_or_else(|| no_page(cmd, page, &name, doc.artboards.len()))?;
    let pages = if alone { &layers[..] } else { layers.get(index..=index).unwrap_or_default() };
    let (nodes, bounds, approximated) = on_artboard(&symbols, pages, board, !bounding);
    if approximated {
        warnings.push(OPENED_CLIP_BOUNDS.into());
    }
    let (nodes, flows_between_layers) = join_layers(&doc, pages, nodes);
    // The ids are those in the file, not in the document that it is placed in.
    warnings.extend(super::typecmd::hidden_text_warning(&doc, &nodes, false));
    let clip = (!bounding).then_some(board);
    let frame = clip.or(bounds);
    let frame = frame.filter(|r| r.width() > 0.0 || r.height() > 0.0).ok_or_else(|| bad(cmd, format!("`{name}` has no art to place")))?;
    let source_layers = if alone && base.is_none() { layers } else { vec![] };
    Ok(document::DocumentArt { doc, nodes, clip, frame, warnings, editing_data: alone, recovered_type_sizes, source_layers, flows_between_layers })
}

/// A thumbnail document of the requested zero-based page, with the same artwork and frame as File Place.
/// A `file` the caller shares is read without a copy of it.
/// If a page in the file can't be read, this returns the error File Place gives when it reads that page.
pub fn pdf_preview_document<'a>(
    name: &str,
    file: impl Into<fileio::FileBytes<'a>>,
    path: Option<&str>,
    page: usize,
    opts: &fileio::LoadOptions,
) -> Result<Document> {
    const C: &str = "file.place";
    let page_number = page.checked_add(1).ok_or_else(|| bad(C, "page must be a whole number from 1"))?;
    let art = pdf_art(
        name,
        (file.into(), None, PdfArtUse::Preview),
        Some(super::links::LinkBase::file(path)),
        page_number,
        opts.clone(),
        opts.crop == CropTo::Bounding,
        C,
    )?;
    let mut doc = art.doc;
    let board = doc.artboards.get(if art.editing_data { page } else { 0 });
    let mut board = board.ok_or_else(|| bad(C, "the document has no artboards"))?.clone();
    board.rect = art.frame;
    doc.artboards = vec![board];
    let layer = doc.add_layer(None);
    doc.children_mut(Some(layer))?.extend(art.nodes.into_iter().map(Arc::new));
    // The frame is measured without these sublayers.
    Ok(match doc.without_template_sublayers() {
        Cow::Owned(drawn) => drawn,
        Cow::Borrowed(_) => doc,
    })
}

/// The bounds of what `nodes` draw, with type measured by its layout box
/// ([`vectorcraft_render::encode::drawn_layout_bounds`]): hidden objects, guides and template layers
/// left out, symbol instances measured by their art in `symbols`, the boxes of a document without
/// template sublayers ([`Document::without_template_sublayers`]).
pub(crate) fn shown_bounds(symbols: &SymbolBoxes, nodes: &[Node]) -> Option<Rect> {
    nodes.iter().fold(None, |acc, n| craft_geom::union_opt(acc, exported_bounds(symbols, Arc::new(n.clone()))))
}

/// The drawn bounds of `n` without the template sublayers that an appearance in it would read.
fn exported_bounds(symbols: &SymbolBoxes, n: Arc<Node>) -> Option<Rect> {
    let mut drawn = [n];
    Document::empty_template_sublayers(&mut drawn);
    let [n] = drawn;
    vectorcraft_render::encode::drawn_layout_bounds(symbols, &n)
}

/// Whether `n` lies on `board`: its drawn bounds ([`exported_bounds`]) do, or, for an object that draws
/// nothing, its visual bounds.
fn lies_on(symbols: &SymbolBoxes, n: &Arc<Node>, board: Rect) -> bool {
    let b = exported_bounds(symbols, Arc::clone(n)).or_else(|| n.visual_bounds_with(symbols));
    b.is_some_and(|b| b.intersect(board).area() > 0.0 || board.contains(b.origin()))
}

/// Opens groups and layers in `n` whose clipping paths make copies so they show all their members.
/// Keeps each path as an ordinary member in place ([`opened_clip`]), or keeps clipping by its region while
/// `room` holds the copies where an effect places the art by its box. `painted`: whether a layer around `n`
/// paints its shape. Returns whether any changed.
fn open_copied_clips(n: &mut Arc<Node>, painted: bool, room: &ClipRoom) -> bool {
    vectorcraft_render::effects::open_copied_clips(n, painted, room, &|painted, clip| opened_clip(painted, clip))
}

/// Clipping path `clip` to measure as an ordinary member once it is open: without its copies, unless it paints
/// or a group or layer that holds it paints its shape (`painted`). The placed art draws those copies.
fn opened_clip(painted: bool, clip: &Node) -> Node {
    use vectorcraft_render::effects::{clip_without_copies, drawn_clip};
    drawn_clip(painted, clip).unwrap_or_else(|| clip_without_copies(clip))
}

/// The warning for a frame measured with clipping paths open ([`on_artboard`]).
const OPENED_CLIP_BOUNDS: &str = "Placement bounds were approximated with clipping paths open because their copies exceeded the object limit";

/// A document that a placement is measured in, before and after its copying clips are open.
struct OpenedClips {
    before: Document,
    opened: Document,
    /// What the regions of clipping paths in the objects placed can still be made of.
    room: ClipRoom,
}

impl OpenedClips {
    /// Opens copying clips in the symbols and placed files used to measure placement.
    fn new(doc: &Document, layers: &[Arc<Node>]) -> Self {
        let mut doc = doc.clone();
        doc.layers = layers.to_vec();
        let before = doc.with_placed_art().into_owned();
        let room = ClipRoom::new(vectorcraft_doc::live::max_generated());
        let opened = vectorcraft_render::effects::layers_with_open_clips(&before, layers, &room, &|painted, clip| opened_clip(painted, clip));
        Self { before, opened, room }
    }
}

/// Opens copying clips in the art and resources used to measure a placement.
struct PlacementMeasure {
    clips: Option<OpenedClips>,
}

impl PlacementMeasure {
    fn new(doc: &Document, layers: &[Arc<Node>], past: bool) -> Self {
        Self { clips: past.then(|| OpenedClips::new(doc, layers)) }
    }

    /// The boxes of the symbols with copying clips open. `None` when the clips stay as they are.
    fn symbols(&self) -> Option<SymbolBoxes<'_>> {
        self.clips.as_ref().map(|clips| clips.opened.symbol_boxes())
    }

    /// The bounds of what `n` draws, with `n` added to `framed` when it draws something. `painted` as in
    /// [`open_copied_clips`].
    fn frame(&self, symbols: &SymbolBoxes, n: Arc<Node>, painted: bool, framed: &mut Vec<Arc<Node>>) -> Option<Rect> {
        let bounds = exported_bounds(symbols, self.art(&n, painted))?;
        framed.push(n);
        Some(bounds)
    }

    /// Whether the bounds of the `framed` objects were measured with a clip open.
    fn approximates(&self, framed: Vec<Arc<Node>>) -> bool {
        self.clips.as_ref().is_some_and(|clips| vectorcraft_render::encode::shows_copied_clip(&clips.before, framed))
    }

    fn art(&self, n: &Arc<Node>, painted: bool) -> Arc<Node> {
        let Some(clips) = &self.clips else { return n.clone() };
        let mut art = n.clone();
        open_copied_clips(&mut art, painted, &clips.room);
        art
    }
}

/// Measures the placement frame after restoring its linked images. The last value is as in [`on_artboard`].
fn restored_image_bounds(doc: &Document, layers: &[Arc<Node>]) -> (Option<Rect>, bool) {
    let drawn = doc.without_template_sublayers();
    let past = vectorcraft_render::effects::clip_copies_pass_limit(&drawn, layers);
    let measure = PlacementMeasure::new(&drawn, layers, past);
    let symbols = measure.symbols().unwrap_or_else(|| drawn.symbol_boxes());
    let mut framed = vec![];
    let bounds = layers.iter().fold(None, |acc, n| craft_geom::union_opt(acc, measure.frame(&symbols, n.clone(), false, &mut framed)));
    let bounds = bounds.filter(|r| r.width() > 0.0 || r.height() > 0.0);
    (bounds, bounds.is_some() && measure.approximates(framed))
}

/// The placeable art of `layers` that lies on `board` ([`lies_on`]), as [`layer_objects`] gives it, and
/// without `cropped` the bounds of what its objects draw. A clipping layer stays whole. With `cropped`,
/// for art clipped to `board`, so does a layer whose own fills, strokes or effects draw: they can fit
/// the bounds of all its objects and draw on `board` from beside it ([`fitted_bounds`] takes out what
/// reaches past the canvas). The bounds leave out what those fills, strokes and effects of a layer that
/// doesn't clip add: the size of a linked file placed at its art's bounds is stored, and other bounds
/// would scale its art. When the copies in the clipping paths do not fit in the limit on generated objects,
/// objects are measured with those paths open ([`open_copied_clips`]); the last value is whether an
/// object that the bounds hold shows such a path.
fn on_artboard(symbols: &SymbolBoxes, layers: &[Arc<Node>], board: Rect, cropped: bool) -> (Vec<Node>, Option<Rect>, bool) {
    let past = vectorcraft_render::effects::clip_copies_pass_limit(symbols.document(), layers);
    on_artboard_with_clip_limit(symbols, layers, board, cropped, past)
}

/// Measures placeable art with copying clips open when `past` is true.
fn on_artboard_with_clip_limit(
    symbols: &SymbolBoxes,
    layers: &[Arc<Node>],
    board: Rect,
    cropped: bool,
    past: bool,
) -> (Vec<Node>, Option<Rect>, bool) {
    let measure = PlacementMeasure::new(symbols.document(), layers, past);
    let opened_symbols = measure.symbols();
    let symbols = opened_symbols.as_ref().unwrap_or(symbols);
    let on_board = |n: &Arc<Node>, painted: bool| lies_on(symbols, &measure.art(n, painted), board);
    let (mut art, mut bounds, mut framed) = (vec![], None, vec![]);
    for layer in layers.iter().filter(|l| placeable(l)) {
        let clips = matches!(layer.kind, NodeKind::Layer { clip: true, .. });
        // The copies of a clipping path whose shape the layer paints draw, though nothing else paints them.
        let painted = layer.appearance.items.iter().any(vectorcraft_render::effects::draws);
        let nodes = if clips || (cropped && paints_as_one(layer)) {
            if !on_board(layer, false) {
                continue;
            }
            layer_objects(layer, false)
        } else {
            let mut kept = Node::clone(layer);
            if let Some(children) = kept.children_mut() {
                children.retain(|c| on_board(c, painted));
            }
            layer_objects(&Arc::new(kept), false)
        };
        if !cropped {
            let drawn = if !clips && layer_looks(layer) {
                let objects = nodes.iter().flat_map(|group| group.children().into_iter().flatten());
                objects.fold(None, |acc, n| craft_geom::union_opt(acc, measure.frame(symbols, n.clone(), painted, &mut framed)))
            } else {
                nodes.iter().fold(None, |acc, n| craft_geom::union_opt(acc, measure.frame(symbols, Arc::new(n.clone()), false, &mut framed)))
            };
            bounds = craft_geom::union_opt(bounds, drawn);
        }
        art.extend(nodes);
    }
    (art, bounds, measure.approximates(framed))
}

/// The placeable art of the top-level layer `layer`, without guides ([`art_with_guides`]): its
/// objects, or one group of them when it clips or has a look of its own ([`layer_looks`]), which
/// the objects alone would lose. The group keeps the paths made into guides when the look needs them
/// ([`needs_guides`]). It is unlocked, as the objects of other layers arrive. A layer without art
/// gives no group, unless it clips.
fn layer_objects(layer: &Arc<Node>, path_guides: bool) -> Vec<Node> {
    if !placeable(layer) {
        return vec![];
    }
    if !layer_looks(layer) {
        return art_with_guides(layer.children().into_iter().flatten(), path_guides);
    }
    let mut art = art_with_guides(std::iter::once(layer), path_guides || needs_guides(layer));
    art.retain_mut(|group| {
        group.locked = false;
        group.clips() || group.children().is_some_and(|children| !children.is_empty())
    });
    art
}

/// The warning of [`group_styled_layers`] for the template sublayers pasting leaves out.
pub(crate) const OMITTED_TEMPLATE_SUBLAYERS_WARNING: &str = "the template sublayers of layers with a look of their own were left out";

/// Puts the art of each layer of `doc` with a look of its own in one group with that look, for the
/// readers that leave the layers out: the objects alone would lose it. Pasting groups every layer
/// that [`layer_has_look`], hidden ones too, and the group is visible. `placed`: for Place, which
/// leaves hidden layers out and puts the art in one more group. It groups the knockout layers here
/// and the others in [`layer_objects`]. The group is unlocked, as the objects of other layers arrive.
/// That of a clipping layer clips in its place, and hidden sublayers become hidden groups. Ruler
/// guides, template sublayers, and sublayers emptied by omitting templates are left out. Place
/// leaves out the paths made into guides too. These paths paste as those of other layers do, and
/// a layer that holds nothing else makes no group. A warning tells of the template sublayers
/// pasting leaves out. What the added levels nest too deep in the group is merged, and symbol
/// instances and pattern paints they draw too deep are left out, as importers do, with a warning. A
/// group that loses all its art this way is left out too, and only its guides are kept.
pub(crate) fn group_styled_layers(doc: &mut Document, placed: bool, warnings: &mut Vec<String>) {
    /// Turns layer `n` into a group and converts its sublayers, omitting templates and sublayers
    /// emptied by their omission. Keeps paths made into guides when `path_guides` is set and
    /// always keeps clipping paths. Returns whether it omits a template sublayer.
    fn into_group(n: &mut Node, path_guides: bool) -> bool {
        let NodeKind::Layer { children, clip, .. } = &mut n.kind else { return false };
        let mut children = std::mem::take(children);
        // The clipping path of a clipping layer stays, whatever it is.
        let path = if *clip { vectorcraft_doc::clipping_path_in(&children) } else { None };
        let (mut at, mut templates) = (0, false);
        children.retain_mut(|c| {
            let clipping_path = Some(at) == path;
            at += 1;
            if !clipping_path {
                if c.is_template() {
                    templates = true;
                    return false;
                }
                if c.is_guide() && !path_guides {
                    return false;
                }
            }
            if c.is_layer() && into_group(Arc::make_mut(c), path_guides) {
                templates = true;
                return clipping_path || c.children().is_some_and(|children| !children.is_empty());
            }
            true
        });
        n.kind = NodeKind::Group { children, clip: *clip };
        templates
    }
    // The index of each layer that makes a group, and the groups.
    let (mut layers, mut groups) = (vec![], vec![]);
    let mut templates = false;
    for i in 0..doc.layers.len() {
        let layer = &doc.layers[i];
        let grouped = if placed { layer.knockout == Knockout::On && placeable(layer) } else { layer_has_look(layer) };
        if !grouped {
            continue;
        }
        let mut group = (**layer).clone();
        group.id = doc.alloc_id();
        (group.visible, group.locked) = (true, false);
        group.strip_ruler_guides();
        let left_out = into_group(&mut group, !placed) && !placed;
        templates |= left_out;
        // A layer without art makes no group: its guides paste as those of other layers do.
        if group.children().is_none_or(|children| children.iter().all(|c| c.is_guide())) {
            if left_out
                && let Some(converted) = group.children_mut()
                && let Some(children) = Arc::make_mut(&mut doc.layers[i]).children_mut()
            {
                *children = std::mem::take(converted);
            }
            continue;
        }
        layers.push(i);
        groups.push(Arc::new(group));
    }
    if templates {
        warnings.push(OMITTED_TEMPLATE_SUBLAYERS_WARNING.into());
    }
    let held: Vec<bool> = groups.iter().map(|group| holds_objects(group, false)).collect();
    // A layer is 1 deep, what it holds 2. None of the groups is as deep as an object can be, so each
    // is still there.
    doc.limit_art_noting(&mut groups, 2 + usize::from(placed), warnings);
    for ((i, group), held) in layers.into_iter().zip(groups).zip(held) {
        // A group that lost all its art is left out: its guides come in loose.
        let emptied = held && !holds_objects(&group, false);
        // The group has the layer's look now: kept on the layer too, it would apply twice.
        let layer = Arc::make_mut(&mut doc.layers[i]);
        layer.set_clips(false);
        (layer.opacity, layer.blend, layer.isolate) = (1.0, BlendMode::Normal, false);
        (layer.knockout, layer.knockout_shape) = (Knockout::Neutral, false);
        layer.appearance = Default::default();
        if let Some(extras) = layer.extras_if_any() {
            extras.mask = None;
        }
        if let Some(children) = layer.children_mut() {
            *children = if emptied {
                let mut guides = vec![];
                take_guides(&group, true, &mut guides);
                guides
            } else {
                vec![group]
            };
        }
    }
}

/// Adds the guides in `n`, at any depth and without clipping paths, to `out`, hidden when they or a
/// group around them are. `visible`: whether what holds `n` shows.
fn take_guides(n: &Arc<Node>, visible: bool, out: &mut Vec<Arc<Node>>) {
    let visible = visible && n.visible;
    if let Some(held) = n.children() {
        let path = n.clipping_path_index();
        for (_, c) in held.iter().enumerate().filter(|(i, _)| Some(*i) != path) {
            take_guides(c, visible, out);
        }
    } else if n.is_guide() {
        let mut guide = Arc::clone(n);
        if guide.visible != visible {
            Arc::make_mut(&mut guide).visible = visible;
        }
        out.push(guide);
    }
}

/// Does `n` hold an object besides guides and clipping paths that paint nothing, hidden or not?
/// A compound path with members counts as an object because it paints their contours even if they are guides.
/// A clipping path counts if it paints or if a container paints its clipping region with fills or strokes.
/// `painted` is true if a container around `n` paints its members.
fn holds_objects(n: &Node, painted: bool) -> bool {
    if let NodeKind::Compound { children, .. } = &n.kind {
        return !children.is_empty();
    }
    let painted = painted || n.appearance.paints_members();
    let Some(held) = n.children() else { return !n.is_guide() };
    let path = n.clipping_path_index();
    held.iter().enumerate().any(|(i, c)| if Some(i) == path { painted || clip_paints(c) } else { holds_objects(c, painted) })
}

/// A visible, non-template layer.
fn placeable(l: &Node) -> bool {
    l.visible && !matches!(l.kind, NodeKind::Layer { template: true, .. })
}

/// The placeable art among `nodes`: guides left out, except the paths made into guides when
/// `path_guides` is set, and visible layers as groups (clip groups for clipping layers).
fn art_with_guides<'a>(nodes: impl Iterator<Item = &'a Arc<Node>>, path_guides: bool) -> Vec<Node> {
    nodes
        .filter_map(|c| match &c.kind {
            _ if c.is_ruler_guide() || (c.is_guide() && !path_guides) => None,
            NodeKind::Layer { children, clip, .. } => placeable(c).then(|| {
                let mut g = (**c).clone();
                let children = art_with_guides(children.iter(), path_guides).into_iter().map(Arc::new).collect();
                g.kind = NodeKind::Group { children, clip: *clip };
                g
            }),
            _ => Some((**c).clone()),
        })
        .collect()
}

/// Whether a guide in the container `n` can change how its art draws: its effects and unplaced
/// gradients fit the bounds of all its members, and an Objects on Path group can follow the guide.
fn needs_guides(n: &Node) -> bool {
    !n.appearance.effects.is_empty()
        || n.appearance.items.iter().any(|item| !item.effects().is_empty())
        || n.appearance.has_unplaced_gradient()
        || n.extras().objects_on_path.is_some()
}

/// `n` without the guides and the hidden and template layers in it, or `None` when it has none. It
/// looks in groups, layers and Intertwine groups and in the art of their opacity masks. These stay
/// as they are: the clipping path of a clipping group or layer, the original shapes of a Shaper
/// group, a compound path, which draws all its paths, guides or not, and the guides in a container
/// that needs them ([`needs_guides`]) or, with `keep_guides`, in every container of `n`.
#[cfg(not(target_arch = "wasm32"))]
fn without_left_out(n: &Node, keep_guides: bool) -> Option<Node> {
    let keep_guides = keep_guides || needs_guides(n);
    let mut kept: Option<Vec<Arc<Node>>> = None;
    let children = match &n.kind {
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } | NodeKind::Intertwine { children } => &children[..],
        _ => &[][..],
    };
    let stays = n.clipping_path_index().or_else(|| n.extras().shaper.is_some().then_some(0));
    for (index, child) in children.iter().enumerate() {
        let looked_at = Some(index) != stays;
        if looked_at && ((child.is_guide() && !keep_guides) || (child.is_layer() && !placeable(child))) {
            kept.get_or_insert_with(|| children[..index].to_vec());
        } else if let Some(new) = looked_at.then(|| without_left_out(child, keep_guides)).flatten() {
            kept.get_or_insert_with(|| children[..index].to_vec()).push(Arc::new(new));
        } else if let Some(kept) = &mut kept {
            kept.push(child.clone());
        }
    }
    let art = n.extras().mask.as_deref().and_then(|mask| without_left_out(&mask.art, false));
    if kept.is_none() && art.is_none() {
        return None;
    }
    let mut n = n.clone();
    if let (Some(kept), Some(children)) = (kept, n.children_mut()) {
        *children = kept;
    }
    if let Some(art) = art
        && let Some(mask) = n.extras_if_any().and_then(|extras| extras.mask.as_mut())
    {
        mask.art = Arc::new(art);
    }
    Some(n)
}

/// The art as one object of `d` (its resources added), at its natural size and position, and whether a
/// blend's random keys stayed live in a copied definition or in a picture of a story. The caller settles
/// the vector nodes' random effects before building. Fits vector symbols to the placement when given.
fn build(d: &mut Document, l: Loaded, link: Option<LinkInfo>, placement: Option<Affine>) -> Result<(Node, bool)> {
    let mut picture_blend_refused = false;
    let mut node = match l.art {
        Art::Image(img, clip) => {
            let (sx, sy) = pt_per_px(img.ppi);
            dcs::add_spot_swatches(d, &img.swatch_plates());
            super::links::store_image(d, &img.key, img.blob, link.is_some());
            let im = ImageObject {
                key: img.key,
                width: img.width,
                height: img.height,
                xf: Affine::scale_non_uniform(sx, sy),
                link,
                placement: Default::default(),
                pixels: None,
            };
            let mut image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
            fileio::set_shown_profile(&mut image, img.embedded_profile == Some(true));
            fileio::file_clipped(d, image, clip)
        }
        Art::Dcs(a) => {
            let a = *a;
            super::links::store_image(d, &a.img.key, a.img.blob, link.is_some());
            dcs::add_spot_swatches(d, &a.spots);
            let im =
                ImageObject { key: a.img.key, width: a.img.width, height: a.img.height, xf: a.xf, link, placement: Default::default(), pixels: None };
            let image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
            match a.clip {
                Some(c) => {
                    let children = vec![Arc::new(d.reid(&c)), Arc::new(image)];
                    Node::new(d.alloc_id(), NodeKind::Group { children, clip: true })
                }
                None => image,
            }
        }
        Art::Text(t) => {
            let (story, refused) = story_node(d, t, l.natural)?;
            picture_blend_refused = refused;
            story
        }
        Art::Document(s, link, bounding) => document::node(d, &s, link, bounding),
        Art::Vector { mut src, mut nodes, clip } => {
            if let Some(m) = placement {
                symbols::fit(&mut src, &mut nodes, m, PLACE)?;
            }
            let (mut node, definition_blend_refused) = vector_group(d, *src, nodes, clip, l.name, PLACE)?;
            // The transfer modes of a QuickDraw picture mix its own drawings, not the art it is placed over.
            node.isolate = l.format.id == "pict" && blends(&node);
            return Ok((node, definition_blend_refused));
        }
    };
    // Clipping paths go on top of the art they clip, as in an opened document.
    node.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
    node.name = Some(l.name);
    Ok((node, picture_blend_refused))
}

/// Whether `node` or an object in it has a blending mode other than Normal.
fn blends(node: &Node) -> bool {
    let mut any = false;
    node.walk(&mut |n| any |= n.blend != BlendMode::Normal);
    any
}

/// `nodes`, art of `src`, as one group of `d` named `name` (its resources added), clipped to `clip`
/// when given. The caller settles the nodes' random effects before grouping. Its threaded frames are threads of `d`
/// ([`copies`]). Also returns whether a blend's random keys stayed live in a copied definition.
fn vector_group(d: &mut Document, mut src: Document, mut nodes: Vec<Node>, clip: Option<Rect>, name: String, cmd: &str) -> Result<(Node, bool)> {
    super::colormgmt::place_colors(d, &mut src, &mut nodes);
    let (_, definition_blend_refused) = adopt::adopt(d, &src, &mut nodes, cmd)?;
    let (mut children, threads) = copies(d, &src, &nodes, &src.text_threads);
    d.text_threads.extend(threads);
    if let Some(r) = clip {
        children.insert(0, Arc::new(clip_path(d.alloc_id(), r)));
    }
    let mut node = Node::new(d.alloc_id(), NodeKind::Group { children, clip: clip.is_some() });
    // Clipping paths go on top of the art they clip, as in an opened document.
    node.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
    node.name = Some(name);
    Ok((node, definition_blend_refused))
}

/// `story` as area type of `d` filling `frame`, its pictures' symbols added to `d`, and whether a blend's
/// random keys stayed live in a picture. An error, with `d` as it was, when a long story needs more memory
/// than is free.
fn story_node(d: &mut Document, mut story: text::Story, frame: Rect) -> Result<(Node, bool)> {
    story.check_memory()?;
    let random_blend_refused = pictures::place(std::mem::take(&mut story.pictures), d, &mut story.runs, &story.paras, frame)?;
    let node = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text::area_text(story, frame, &d.setup))));
    Ok((node, random_blend_refused))
}

// ---------- file.place ----------

/// `[x, y, width, height]` with a positive size.
fn rect_param(p: &Value) -> Result<Option<Rect>> {
    let Some(v) = p.get("rect") else { return Ok(None) };
    // All four or nothing: a malformed entry dropped would shift the others ([0, "bad", 10, 40, 50]).
    match finite_numbers(v) {
        Some([x, y, w, h]) if w > 0.0 && h > 0.0 => Ok(Some(Rect::new(x, y, x + w, y + h))),
        _ => Err(bad(PLACE, "rect must be [x, y, width, height] with a positive width and height")),
    }
}

/// `at`, the `[x, y]` the art is centred on (absent or null: none); anything else fails rather than
/// placing the art as if no point were given.
fn at_param(p: &Value) -> Result<Option<Point>> {
    p.get("at")
        .filter(|v| !v.is_null())
        .map(|v| finite_numbers(v).map(|[x, y]| Point::new(x, y)).ok_or_else(|| bad(PLACE, "at must be [x, y]")))
        .transpose()
}

/// The transform that puts new art with the natural box `natural` where `old` is: an image's scale
/// and rotation relative to its 100% size (its resolution's) and its centre are kept (with
/// `image_xf`), also for an image alone in a clip group when the new art is a raster or DCS image, clipped by
/// its file's clipping path or not (`new_image`). A placed document's scale and rotation relative
/// to its 100% box and its box's center are kept the same way (with `image_xf`), whatever the new
/// art is. Other objects keep their centre.
fn replace_xf(d: &Document, old: &Node, natural: Rect, image_xf: bool, new_image: bool) -> Affine {
    let image = replace_measured(d, old, new_image);
    if image_xf && let NodeKind::Image(im) = &image.kind {
        let (sx, sy) = pt_per_px(d.images.get(&im.key).and_then(|b| fileio::ppi::resolution(&b.bytes)));
        let full = Affine::scale_non_uniform(sx, sy);
        let centre = full * Point::new(im.width as f64 / 2.0, im.height as f64 / 2.0);
        if Homography::affine_is_invertible(im.xf) {
            return im.xf * full.inverse() * Affine::translate(centre - natural.center());
        }
    }
    if image_xf
        && let NodeKind::PlacedDocument(placed) = &image.kind
        && placed.width.is_finite()
        && placed.height.is_finite()
        && placed.width > 0.0
        && placed.height > 0.0
        && Homography::affine_is_invertible(placed.xf)
    {
        return placed.xf * Affine::translate(placed.natural().center() - natural.center());
    }
    let c = old.geometric_bounds_with(&d.symbol_boxes()).map_or(natural.center(), |b| b.center());
    Affine::translate(c - natural.center())
}

/// The object [`replace_xf`] measures when Replace swaps `old`: an image alone in a clip group (as
/// a PSD or PSB file's clipping path places it, [`fileio::file_clipped`]) when the new art is a
/// raster or DCS image (`new_image`), except a DCS file's plates; else `old` itself.
fn replace_measured<'a>(d: &Document, old: &'a Node, new_image: bool) -> &'a Node {
    match &old.kind {
        NodeKind::Group { children, clip: true } if new_image => match super::links::lone_clip(children) {
            Some((_, _, image)) => match &image.kind {
                NodeKind::Image(im) if d.images.get(&im.key).is_none_or(|b| !b.is_separated() || b.is_psd_separated()) => image,
                _ => old,
            },
            None => old,
        },
        _ => old,
    }
}

/// What Replace does when the image it measures, `old`, is distorted and the art placed is a
/// raster image or a DCS file's image (`art`): the transform that puts the new pixels on `old`'s
/// transform scaled to their size, as Update Links scales it, the corners the new image takes, and
/// the map from the art's natural box to the page through those corners, which a PSD file's slices
/// follow. `None` for other art, for an image with no pixels, and for corners the new pixels can't
/// fill ([`Node::set_image_corners`]).
fn distorted_replace(old: &Node, art: &Art) -> Option<(Affine, [Point; 4], Homography)> {
    let NodeKind::Image(im) = &old.kind else { return None };
    let q = old.image_quad()?;
    let (pixels, width, height) = match art {
        Art::Image(img, _) => {
            let (sx, sy) = pt_per_px(img.ppi);
            (Affine::scale_non_uniform(sx, sy), img.width, img.height)
        }
        Art::Dcs(a) => (a.xf, a.img.width, a.img.height),
        _ => return None,
    };
    if width == 0 || height == 0 || !Homography::affine_is_invertible(pixels) {
        return None;
    }
    let xf = im.xf * Affine::scale_non_uniform(f64::from(im.width) / f64::from(width), f64::from(im.height) / f64::from(height));
    let new = ImageObject { key: String::new(), width, height, xf, link: None, placement: Default::default(), pixels: None };
    let mut probe = Node::new(old.id, NodeKind::Image(Box::new(new)));
    probe.set_image_corners(q).ok()?;
    let page = probe.image_map()?.checked_then_after(&Homography::from_affine(pixels.inverse()))?;
    Some((xf * pixels.inverse(), q, page))
}

/// Placed raster `node` (an image, or an image in a clip group of its file's clipping path, as
/// [`build`] makes them) with the image's corners at `q`: the pixels fill them, and the clipping
/// path is drawn through them as the pixels are. `None` when the corners can't hold the image.
fn with_corners(mut node: Node, q: [Point; 4]) -> Option<Node> {
    match &mut node.kind {
        NodeKind::Image(_) => node.set_image_corners(q).ok()?,
        NodeKind::Group { children, clip: true } => {
            let clip = vectorcraft_doc::clipping_path_in(children)?;
            let [a, b] = &mut children[..] else { return None };
            let (path, image) = if clip == 0 { (a, b) } else { (b, a) };
            let image = Arc::make_mut(image);
            let NodeKind::Image(im) = &image.kind else { return None };
            if !Homography::affine_is_invertible(im.xf) {
                return None;
            }
            // The clipping path in the image's pixels, which its transform placed on the page.
            let to_pixels = im.xf.inverse();
            image.set_image_corners(q).ok()?;
            let map = image.image_map()?;
            let NodeKind::Path { path: p, .. } = &mut Arc::make_mut(path).kind else { return None };
            p.transform(to_pixels);
            *p = super::links::warped(p, &map)?;
        }
        _ => return None,
    }
    Some(node)
}

/// `rect` fitted with `natural`'s aspect, centred.
fn fit(natural: Rect, r: Rect) -> Affine {
    let ratio = |a: f64, b: f64| (b > 1e-9).then_some(a / b);
    let k = [ratio(r.width(), natural.width()), ratio(r.height(), natural.height())].into_iter().flatten().reduce(f64::min).unwrap_or(1.0);
    Affine::translate(r.center().to_vec2()) * Affine::scale(k) * Affine::translate(-natural.center().to_vec2())
}

/// What `file.place` takes from the session before it reads the file: the document it places into,
/// the params, the object Replace swaps and the artboard under `at`, which a DXF drawing is laid
/// out on ([`Session::prepare_place`]). [`PlaceJob::read`] reads and decodes the file without the
/// session, on any thread.
pub struct PlaceJob {
    /// The document it was prepared in (`DocState::uid`).
    doc: u64,
    /// The destination document's color context, for decoding off the session thread.
    cms: Arc<cms::Cms>,
    params: Value,
    old: Option<NodeId>,
    /// The object Replace swaps as it was when Place started.
    replaced: Option<Node>,
    /// With `parent`, what its id depended on when Place started.
    parent_state: Option<ParentState>,
    target: Option<Rect>,
    /// The destination coordinate limit when the file is read.
    limit: f64,
    /// Color Settings' policies for the image it embeds in the document, with the document's color
    /// settings, which inks that can't be kept become RGB in.
    policies: fileio::ImagePolicies,
    /// The file `path` names, read or opened already: the one [`PlaceJob::with_bytes`] or
    /// [`PlaceJob::with_file`] was given, kept until it is placed, or the one [`PlaceJob::read`] read,
    /// which it keeps only when inks of an image became RGB and for an HP-GL plot, whose pages are chosen
    /// again where it is placed. When a file on disk has changed by the time it is decoded again, the art
    /// keeps the colors it has.
    file: Option<KeptFile>,
    /// Whether [`Self::read`] takes the file at `path`.
    reads_path: bool,
    /// The file [`PlaceJob::read`] read of a drawing that placing it can read again
    /// ([`Self::read_again`]), for when the one at `path` can't be read then. That of a plot is in `file`.
    first: Option<KeptFile>,
    /// The external references of such a drawing.
    xrefs: KeptXrefs,
    /// The file's stamp from just before `bytes` were read ([`PlaceJob::read_when`]); `None` when it
    /// isn't known.
    stamp: Option<crate::SourceStamp>,
}

/// A file [`PlaceJob::read`] read, which [`Session::place_read`] places.
pub struct PlaceRead {
    job: PlaceJob,
    loaded: Loaded,
    slices: Slices,
    psd_uses_cmyk_context: bool,
    /// Whether the layers' RGB numbers have no profile ([`PsdPlaceInfo::untagged_rgb`]).
    psd_untagged_rgb: bool,
    /// The colors of the solid color shapes among a PSD or PSB file's layers ([`PsdPlaceInfo::shapes`]).
    shapes: fileio::PsdShapeColors,
    /// The art as the file has it, when Color Settings' policies changed its colors.
    before: Option<BeforePolicies>,
    /// How many of the first `loaded.warnings` the reader gave, before those of the policies.
    reader_warnings: usize,
    /// The colors inks of the art have. `None` when none became RGB, and for a linked placed document.
    inks: Option<fileio::InkColors>,
}

/// The images of a read file before Color Settings' policies changed them ([`PlaceRead::before`]).
enum BeforePolicies {
    Image(RasterImage),
    /// The document and the objects of a PSD or PSB file's layers.
    Layers(Box<Document>, Vec<Node>),
}

impl PlaceJob {
    /// The name of the file it places ("photo.tif").
    pub fn name(&self) -> String {
        str_param(&self.params, "path").or_else(|| str_param(&self.params, "name")).map(fileio::file_name).unwrap_or_else(|| "Untitled".into())
    }

    /// The job placing `bytes` as the file its `path` names, which [`PlaceJob::read`] then does not
    /// read again: the placed object's link and the journaled params keep the path. Without a
    /// `path` the bytes are not used. An image that keeps its file's bytes and a linked placed
    /// document hold `bytes` itself, unless a buffer of the same file is held already or `bytes` has
    /// much spare room at its end ([`fileio::FileBytes::to_shared`]).
    pub fn with_bytes(mut self, bytes: Arc<Vec<u8>>) -> Self {
        self.file = Some(KeptFile::Bytes(bytes));
        self
    }

    /// [`Self::with_bytes`] for a file left on disk, `file`, of which its reader takes the parts it needs. An
    /// error of the read when the file changes before it is placed.
    pub fn with_file(mut self, file: Arc<fileio::OpenFile>) -> Self {
        self.file = Some(KeptFile::OnDisk(file));
        self
    }

    /// The job with `stamp` ([`crate::SourceFile::stamp_of`]), taken just before the bytes
    /// [`PlaceJob::with_bytes`] was given were read: a link to a file replaced since then doesn't take
    /// the new file's modification time, so the file counts as changed. Without a stamp the link keeps
    /// no time.
    pub fn read_when(mut self, stamp: Option<crate::SourceStamp>) -> Self {
        self.stamp = stamp;
        self
    }

    /// Read and decode the file, as `file.place` does, without the session. The pixels of a PNG,
    /// JPEG, GIF or WebP file are decoded here to check that they can be read (an error when they
    /// can't), a linked image's preview is made from that decode, and the decoded pixels are kept in
    /// the renderers' image store for the first frame that draws them
    /// ([`super::links::readable_and_kept`]). An embedded image's colors follow Color Settings'
    /// policies ([`fileio::ImagePolicies`]).
    pub fn read(mut self) -> Result<PlaceRead> {
        crate::cancel::check()?;
        let given = self.file.is_some();
        if !given {
            self.stamp = str_param(&self.params, "path").and_then(fileio::source_stamp);
            self.file = KeptFile::at_path(&self.params)?;
            self.reads_path = self.file.is_some();
        }
        let (loaded, psd, inks) = self.decode()?;
        self.file = self.file.take().map(KeptFile::detached);
        if !given && inks.is_none() && loaded.format.id != "hpgl" {
            self.first = self.file.take().filter(|_| loaded.board.is_some());
        }
        let reader_warnings = loaded.warnings.len();
        let PsdPlaceInfo { slices, uses_cmyk_context: psd_uses_cmyk_context, untagged_rgb: psd_untagged_rgb, shapes } = psd;
        PlaceRead { job: self, loaded, slices, psd_uses_cmyk_context, psd_untagged_rgb, shapes, before: None, reader_warnings, inks }.taken(false)
    }

    /// The file's art and slices, with the document's color settings for the inks that become RGB, and
    /// the colors those have. A linked placed document gives none: its art is kept apart from the color
    /// settings, and reading the file again gives the same art.
    fn decode(&self) -> Result<(Loaded, PsdPlaceInfo, Option<fileio::InkColors>)> {
        let given = self.file.as_ref().map(KeptFile::given);
        let read = || load_sliced(&self.params, PLACE, self.target, true, given, self.limit, Some(&self.xrefs));
        let (read, inks) = fileio::with_ink_colors(self.policies.color_settings(), read);
        let (mut loaded, psd) = read?;
        if let Some(link) = &mut loaded.link {
            super::links::keep_time_read(link, self.stamp);
        }
        if let Art::Document(_, link, _) = &mut loaded.art {
            super::links::keep_time_read(link, self.stamp);
        }
        let inks = inks.filter(|_| !matches!(loaded.art, Art::Document(..)));
        Ok((loaded, psd, inks))
    }

    /// Whether `file` passes the named HP-GL format check or the DXF or DWG drawing info check.
    fn can_be_read(file: &KeptFile, format: &str) -> bool {
        let source = match file {
            KeptFile::Bytes(bytes) => FileSource::Shared(bytes),
            KeptFile::OnDisk(file) => FileSource::File(file),
        };
        let reads = if format == "hpgl" {
            vectorcraft_cad::hpgl::file_is_hpgl(source, true).unwrap_or(false)
        } else {
            vectorcraft_cad::info_of(source).is_ok()
        };
        reads && source.finish().is_ok()
    }

    /// The file `first` was read from, read again: a DXF or DWG drawing laid out on `target`, or an HP-GL
    /// plot for the transform `placed`, for the document's coordinate `limit`. Of the files that can't be
    /// read this time (the file itself, the drawings of external references and the linked images), what
    /// was read of them first is used, with a note ([`KEPT_FILES`]). An error when the work is canceled,
    /// when the file can be read but its art can't be placed, and when what was kept of it can't either.
    fn read_again(&self, first: Loaded, doc: &Document, target: Option<Rect>, placed: Option<Affine>, limit: f64) -> Result<Loaded> {
        crate::cancel::check()?;
        let given = self.file.as_ref().filter(|_| !self.reads_path);
        let fresh = if given.is_none() { KeptFile::at_path(&self.params) } else { Ok(None) };
        if given.is_some() {
            self.xrefs.use_first_drawing();
        }
        let through = super::colormgmt::doc_cms(doc);
        let read = |file: Option<&KeptFile>| {
            let read = cms::with_active(Arc::clone(&through), || {
                let given = file.map(KeptFile::given);
                load_into(&self.params, PLACE, target, true, given, &mut PsdPlaceInfo::default(), (placed, limit, Some(&self.xrefs)))
            });
            crate::cancel::check()?;
            read
        };
        let (file, again) = match fresh {
            Ok(ref fresh) => {
                let file = given.or(fresh.as_ref());
                (file, read(file))
            }
            Err(e) => (None, Err(e)),
        };
        crate::cancel::check()?;
        let first_file = self.first.as_ref().or(self.file.as_ref().filter(|_| self.reads_path));
        let (mut loaded, mut kept) = match (again, first_file) {
            (Err(e), Some(first_file)) if !matches!(e, EngineError::Cancelled) => {
                let readable = file.is_some_and(|file| Self::can_be_read(file, first.format.id));
                crate::cancel::check()?;
                if readable {
                    return Err(e);
                }
                self.xrefs.use_first_drawing();
                (read(Some(first_file))?, true)
            }
            (again, _) => (again?, false),
        };
        kept |= keep_images(&mut loaded, first, &through, str_param(&self.params, "path"));
        if kept && !loaded.warnings.iter().any(|w| w == KEPT_FILES) {
            loaded.warnings.push(KEPT_FILES.to_owned());
        }
        Ok(loaded)
    }
}

/// Whether the art of a file is its image, or the images of a PSD or PSB file's layers, which Color
/// Settings' policies apply to.
fn holds_images(loaded: &Loaded) -> bool {
    match loaded.art {
        Art::Image(..) => true,
        Art::Vector { .. } => matches!(loaded.format.id, "psd" | "psb"),
        _ => false,
    }
}

/// Whether a second read of the file at `path` loses artwork, replaces a missing linked file, or changes the
/// number of text pictures.
fn lost_images(first: &Art, second: &Art, path: Option<&str>) -> bool {
    match (first, second) {
        (Art::Vector { src: first, nodes: shown, .. }, Art::Vector { src: second, nodes: reread, .. }) => {
            let document = |src: &Document, nodes: &[Node]| {
                let mut doc = src.clone();
                doc.layers = nodes.iter().cloned().map(Arc::new).collect();
                doc
            };
            fileio::lost_images(&document(first, shown), &document(second, reread), path)
        }
        (Art::Text(first), Art::Text(second)) => first.pictures.shown.len() != second.pictures.shown.len(),
        _ => false,
    }
}

impl PlaceRead {
    /// This read of a file that holds `bytes` from now on: what decoding it again reads (tests).
    #[cfg(test)]
    pub(crate) fn with_file_now(mut self, bytes: Vec<u8>) -> Self {
        self.job.file = Some(KeptFile::Bytes(fileio::share_file(bytes)));
        self
    }

    /// Whether the art comes into a document as `policies` take it, so that
    /// [`Self::with_policies`] has nothing to change.
    pub fn follows(&self, policies: &fileio::ImagePolicies) -> bool {
        let now = policies.color_settings();
        let before = self.job.policies.color_settings();
        let linked = self.loaded.link.is_some() && bool_or(&self.job.params, "link", true);
        let preview_follows = match &self.loaded.art {
            Art::Image(img, _) if linked && img.blob.is_cmyk() => {
                if img.embedded_profile == Some(true) {
                    before.settings().bpc == now.settings().bpc
                } else {
                    before.shows_inks_as(now)
                }
            }
            _ => true,
        };
        // The image of a file without a profile takes the document's, and the link to an RGB file names it.
        let takes_profile = match (&self.before, &self.loaded.art) {
            (Some(BeforePolicies::Image(img)), _) | (_, Art::Image(img, _)) => img.untagged || (linked && !img.blob.is_cmyk()),
            _ => false,
        };
        // A shape has its color in the document's RGB space under every policy.
        let takes_space = takes_profile || self.psd_untagged_rgb || !self.shapes.fills.is_empty();
        self.inks.as_ref().is_none_or(|inks| inks.follows(now))
            && !(holds_images(&self.loaded) && self.job.policies.differ_from(policies))
            && preview_follows
            && (!takes_space || self.job.policies.same_rgb_space(policies))
    }

    /// Decode the file again when its inks would become other colors in the color settings of the job's
    /// policies. When it can't be decoded again, such as for lack of memory, or comes without an image it
    /// had, or a different file replaces a linked file that is gone, its art keeps the colors it has, with a note
    /// ([`fileio::InkColors::kept`]) → whether it was decoded again. An error when the work is canceled.
    fn decode_again(&mut self) -> Result<bool> {
        let Some(inks) = self.inks.clone() else { return Ok(false) };
        let now = self.job.policies.color_settings().clone();
        if inks.changed(&now) && !inks.follows(&now) {
            let again = self.job.decode();
            crate::cancel::check()?;
            // A file whose layers can't be read this time gives its merged image, which doesn't replace
            // them, and neither does art that lost images.
            if let Ok((loaded, psd, inks)) = again
                && std::mem::discriminant(&loaded.art) == std::mem::discriminant(&self.loaded.art)
                && !lost_images(&self.loaded.art, &loaded.art, str_param(&self.job.params, "path"))
            {
                // The link is the one to the file as it was when its bytes were read.
                let link = self.loaded.link.take();
                self.reader_warnings = loaded.warnings.len();
                self.loaded = Loaded { link, ..loaded };
                self.psd_uses_cmyk_context = psd.uses_cmyk_context;
                self.psd_untagged_rgb = psd.untagged_rgb;
                (self.slices, self.shapes, self.inks) = (psd.slices, psd.shapes, inks);
                return Ok(true);
            }
        }
        let inks = inks.kept(&now);
        self.loaded.warnings.extend(inks.note());
        self.inks = Some(inks);
        Ok(false)
    }

    /// The art as `policies` take it into a document, made from what was read of the file, on any
    /// thread. The file is decoded again when its inks became RGB in color settings that give them
    /// other colors ([`Self::decode_again`]).
    pub fn with_policies(mut self, policies: fileio::ImagePolicies) -> Result<Self> {
        match (self.before.take(), &mut self.loaded.art) {
            (Some(BeforePolicies::Image(was)), Art::Image(img, _)) => *img = was,
            (Some(BeforePolicies::Layers(was, layers)), Art::Vector { src, nodes, .. }) => (*src, *nodes) = (was, layers),
            _ => {}
        }
        self.loaded.warnings.truncate(self.reader_warnings);
        self.job.policies = policies;
        let decoded_again = self.decode_again()?;
        self.taken(!decoded_again)
    }

    /// The art, still as the file has it, taken in by the job's policies and checked to be readable.
    /// With `checked`, it was found readable before, and a linked CMYK image only gets its preview.
    fn taken(mut self, checked: bool) -> Result<Self> {
        let policies = &self.job.policies;
        let linked = self.loaded.link.is_some() && bool_or(&self.job.params, "link", true);
        match &mut self.loaded.art {
            Art::Image(img, _) => {
                let note = if linked {
                    let shown = policies.choose_linked_profile(img).filter(|note| fileio::keep_policy_note(note, &self.loaded.warnings));
                    let note = shown.or_else(|| policies.linked_note(&img.blob));
                    let pixels = policies.link_pixels(img);
                    let (made, kept) = fileio::linked_colors(img.clone(), &pixels)?;
                    if made.key != img.key {
                        self.before = Some(BeforePolicies::Image(std::mem::replace(img, made)));
                    }
                    if let Some(link) = &mut self.loaded.link {
                        link.pixels = pixels;
                    }
                    note.or_else(|| kept.filter(|note| fileio::keep_policy_note(note, &self.loaded.warnings)))
                } else {
                    let (made, note) = policies.embedded(img.clone())?;
                    if made.key != img.key {
                        self.before = Some(BeforePolicies::Image(std::mem::replace(img, made)));
                    } else {
                        img.embedded_profile = made.embedded_profile;
                    }
                    note.filter(|note| fileio::keep_policy_note(note, &self.loaded.warnings))
                };
                self.loaded.warnings.extend(note);
                let mut blob = img.blob.clone();
                if linked {
                    blob = super::links::ShownInks::taken_in(policies).preview(blob);
                }
                let linked_cmyk = linked && blob.is_cmyk();
                img.blob = if linked_cmyk && checked && blob.proxy.is_none() {
                    fileio::preview_with_clip(blob)
                } else {
                    // The inks decoded for its preview were the check.
                    let previewed = linked_cmyk && blob.proxy.is_some();
                    let unread = !previewed && super::links::kept_unread(&blob.bytes);
                    super::links::readable_and_kept(blob, unread, linked)?
                };
            }
            Art::Dcs(a) => a.img.blob = super::links::readable(a.img.blob.clone(), false, true)?,
            Art::Vector { src, nodes, .. } if matches!(self.loaded.format.id, "psd" | "psb") => {
                let mut notes = layers_with_policies(policies, src, nodes, &self.shapes, self.psd_untagged_rgb, &mut self.before)?;
                notes.retain(|note| fileio::keep_policy_note(note, &self.loaded.warnings));
                self.loaded.warnings.extend(notes);
            }
            _ => {}
        }
        Ok(self)
    }
}

/// Take the layer images of a PSD or PSB file's art, `nodes` with the pixels `src` holds, as
/// `policies` take an embedded image, and the paths of its solid color `shapes` as they take those →
/// what the policies warn of, each reason once. With `untagged_rgb`, the layers' RGB numbers have no
/// profile and are read in the document's RGB space, and the images of opacity masks stay as they are.
/// `before` takes the art as it was when it changes.
fn layers_with_policies(
    policies: &fileio::ImagePolicies,
    src: &mut Box<Document>,
    nodes: &mut [Node],
    shapes: &fileio::PsdShapeColors,
    untagged_rgb: bool,
    before: &mut Option<BeforePolicies>,
) -> Result<Vec<String>> {
    let shapes = policies.shapes_of(shapes, untagged_rgb)?;
    let (made, mut notes) = policies.images_of(&*nodes, &src.images, untagged_rgb)?;
    let mut recolors = false;
    for n in &*nodes {
        n.walk(&mut |n| recolors |= shapes.recolors(n));
    }
    if recolors || !made.is_empty() {
        *before = Some(BeforePolicies::Layers(src.clone(), nodes.to_vec()));
        let changed = |n: &Node| shapes.recolors(n) || matches!(&n.kind, NodeKind::Image(im) if made.contains_key(&im.key));
        let mut show_made = |n: &mut Node| {
            shapes.recolor(n);
            if let NodeKind::Image(im) = &mut n.kind
                && let Some(img) = made.get(&im.key)
            {
                im.key.clone_from(&img.key);
            }
        };
        for n in &mut *nodes {
            if untagged_rgb {
                show_made(n);
                for child in n.children_mut().into_iter().flatten() {
                    fileio::edit_outside_masks(child, &changed, &show_made);
                }
            } else {
                adopt::each_mut(n, &mut show_made);
            }
        }
        fileio::retain_layer_images(&*nodes, &mut src.images, &made);
        src.images.extend(made.into_values().map(|img| (img.key, img.blob)));
    }
    notes.extend(shapes.note.filter(|note| !notes.contains(note)));
    notes.extend(policies.show_profiles(nodes, &src.images));
    Ok(notes)
}

impl Session {
    /// `file.place`'s checks (with no document open, the error `file.place` gives) of `params`
    /// against the active document as it is now → what reads the file ([`PlaceJob::read`]; on the
    /// desktop File › Place does this off the UI thread). Replace swaps the object selected now;
    /// the art is placed against the artboard under `at` as it is when [`Session::place_read`]
    /// places it.
    pub fn prepare_place(&self, params: &Value) -> Result<PlaceJob> {
        self.check_place_files(PLACE, params)?;
        has_doc(self).map_err(|why| EngineError::Disabled(PLACE.into(), why))?;
        prepare(self, params)
    }

    /// Checks the types of the files that `params` give the place command `id`. A saved step that is played can hold a
    /// key the command no longer reads, which passes as it does when the command runs.
    fn check_place_files(&self, id: &str, params: &Value) -> Result<()> {
        let spec = super::find_command(id).ok_or_else(|| super::params::unknown_command(id))?;
        if self.replaying() {
            super::params::check_saved_file_values(id, spec.params, params)
        } else {
            super::params::check_file_values(id, spec.params, params)
        }
    }

    /// Run `file.place` with the params of `read` as a command (checked and journaled as any
    /// other) that places the file `read` holds instead of reading it again → `file.place`'s
    /// reply. The document Place started in must be the active one, and the object Replace swaps
    /// must still be in it as it was when Place started; when the selection changed meanwhile,
    /// `select.set` selects that object again first, so a replay of the journal replaces the same
    /// object. With `parent`, an undo, a redo, File › Revert, the cancel of the preview that made the
    /// parent and leaving the symbol editing it belongs to are errors: the id can name another layer
    /// or group since.
    pub fn place_read(&mut self, read: PlaceRead) -> Result<Value> {
        if self.doc()?.uid != read.job.doc {
            return Err(bad(PLACE, NOT_ACTIVE));
        }
        let st = self.doc()?;
        if read.job.parent_state.as_ref().is_some_and(|p| !p.holds(st)) {
            return Err(bad(PLACE, "parent: the id may name another layer or group since the file was being read; place the file again"));
        }
        if let Some(old) = read.job.old {
            // Keep the asynchronous target check against the drawing currently on show.
            if self.doc()?.doc.node(old) != read.job.replaced.as_ref() {
                return Err(bad(PLACE, "replace: the object to replace was changed or deleted"));
            }
        }
        // Inks that became RGB are decoded again in the document's current settings ([`PlaceRead::with_policies`]).
        let uses_psd = (read.psd_uses_cmyk_context && read.inks.is_none())
            || match &read.loaded.art {
                Art::Image(img, _) => matches!(read.loaded.format.id, "psd" | "psb") && img.blob.is_psd_separated(),
                Art::Vector { src, .. } => src.images.values().any(ImageBlob::is_psd_separated),
                Art::Document(src, ..) => src.spot_psd_settings.is_some(),
                _ => false,
            };
        if uses_psd {
            let current = super::colormgmt::doc_cms(&self.doc()?.doc);
            if current.settings() != read.job.cms.settings() || current.resolved_profile_ids() != read.job.cms.resolved_profile_ids() {
                // A second read could place a different file or another version of a linked PSD.
                return Err(bad(PLACE, "the document's color settings changed while reading PSD artwork; place the file again"));
            }
        }
        let params = read.job.params.clone();
        // Provisional reselection and placement are one outside command. Deferring their
        // notifications must not make an asynchronous handoff part of an unrelated tool drag.
        if self.depth == 0 && !self.previewing && !self.in_tool_actions {
            self.command_with_settled_warnings(|s| s.outside_interaction(PLACE, &params, |s| s.place_read_handoff(read, &params)))
        } else {
            self.place_read_handoff(read, &params)
        }
    }

    fn place_read_handoff(&mut self, read: PlaceRead, params: &Value) -> Result<Value> {
        let mut rollback = None;
        let mut reselect = None;
        if let Some(old) = read.job.old {
            let st = self.doc()?;
            if st.selection.objects != [old] || st.selection.symbol_part.is_some() {
                // Adoption may now fail. Its provisional selection must not escape that error.
                rollback = Some((
                    self.active,
                    st.clone(),
                    self.paint.clone(),
                    self.fill_active,
                    self.pending_paint.clone(),
                    self.active_appearance_item.clone(),
                    self.batch_paint_docs.clone(),
                    self.journal.len(),
                    self.journal.held(),
                ));
                self.journal.hold(Some(self.journal.first_kept()));
                reselect = Some(old);
            }
        }
        let outer_tool_actions = self.in_tool_actions;
        if reselect.is_some() {
            self.in_tool_actions = true;
        }
        let result = (|| {
            if let Some(old) = reselect {
                self.execute("select.set", &json!({ "ids": [old.0] }))?;
            }
            self.place_hand_off = Some(read);
            self.execute(PLACE, params)
        })();
        self.place_hand_off = None;
        if let Some((active, before, paint, fill_active, pending, appearance, paint_docs, journal, held)) = rollback {
            if result.is_err() {
                if let Some(st) = self.docs.iter_mut().find(|st| st.uid == before.uid) {
                    let revision = st.revision.max(before.revision);
                    *st = before;
                    st.revision = revision + 1;
                }
                self.active = active;
                self.paint = paint;
                self.fill_active = fill_active;
                self.pending_paint = pending;
                self.active_appearance_item = appearance;
                self.batch_paint_docs = paint_docs;
                self.journal.truncate(journal);
                for group in self.docs.iter_mut().filter_map(|st| st.undo_group.as_mut()) {
                    group.journal.retain(|&(n, _)| n < journal);
                    group.steps.retain(|&(n, _)| n < journal);
                    group.history_moves.retain(|m| m.entry < journal);
                }
                self.clear_deferred_overlay_cache();
                self.decoded_images.empty();
                self.sync_front_profiles();
                super::compositefonts::sync(self);
            }
            self.journal.hold(held);
        }
        if reselect.is_some() {
            self.in_tool_actions = outer_tool_actions;
            self.after_command(result.is_ok().then_some(PLACE));
        }
        result
    }
}

/// The error of command `cmd` for `what`, a file or a part of one, that has no art to place, with the
/// read's `warnings`: what the read left out can be why.
fn no_art(cmd: &str, what: &str, warnings: &[String]) -> EngineError {
    let none = format!("{what} has no art to place");
    bad(cmd, if warnings.is_empty() { none } else { format!("{none}: {}", warnings.join("; ")) })
}

/// The error of command `cmd` for `page`, which the file `name` with `n` pages does not have.
fn no_page(cmd: &str, page: usize, name: &str, n: usize) -> EngineError {
    if n == 1 { bad(cmd, format!("page {page}: `{name}` has {n} page")) } else { bad(cmd, format!("page {page}: `{name}` has {n} pages")) }
}

fn place(s: &mut Session, p: &Value) -> Result<Value> {
    let read = match s.place_hand_off.take() {
        Some(read) => {
            // The document's profiles or Color Settings' policies may differ from those Place started
            // with; a replay of the journal finds the ones in force now.
            let policies = fileio::ImagePolicies::of(&s.doc()?.doc);
            if read.follows(&policies) { read } else { read.with_policies(policies)? }
        }
        None => prepare(s, p)?.read()?,
    };
    let image = match read.loaded.art {
        Art::Image(..) => read.loaded.link.is_some(),
        Art::Dcs(_) => true,
        _ => false,
    };
    if s.image_only.get().is_some() && !image {
        s.image_only.set(Some(false));
        return Err(bad(PLACE, "the file is not an image"));
    }
    if s.vector_only.get().is_some() {
        let Art::Vector { nodes, .. } = &read.loaded.art else {
            s.vector_only.set(Some(false));
            return Err(bad(PLACE, "the file is not vector art"));
        };
        // A page's or artboard's art is measured by its frame, so an empty one is read without an error.
        if !nodes.iter().any(Node::shows_art) {
            return Err(no_art(PLACE, &format!("the first page or artboard of `{}`", read.loaded.name), &read.loaded.warnings));
        }
    }
    apply(s, read)
}

fn prepare(s: &Session, p: &Value) -> Result<PlaceJob> {
    let replace = switch_or(p, "replace", false, PLACE)?;
    let template = switch_or(p, "template", false, PLACE)?;
    check_switches(p, &["link"], PLACE)?;
    let at = at_param(p)?;
    let rect = rect_param(p)?;
    if replace && (template || at.is_some() || rect.is_some()) {
        return Err(bad(PLACE, "replace keeps the replaced object's place and transform: drop template, at and rect"));
    }
    let parent = super::create::art_parent(s, p, PLACE)?;
    if parent.is_some() && (replace || template) {
        return Err(bad(PLACE, "replace and template choose where the art goes: drop parent"));
    }
    let corners = [at, rect.map(|r| r.origin()), rect.map(|r| Point::new(r.x1, r.y1))];
    // The document's own limit: the app prepares a place before it runs the command.
    let limit = s.active().map_or(crate::MAX_COORD, |st| st.doc.coord_limit());
    if corners.iter().flatten().any(|c| !(c.x.abs() <= limit && c.y.abs() <= limit)) {
        return Err(bad(PLACE, "at/rect lie outside the canvas"));
    }
    // An object selected in a symbol instance's art can't be swapped, and its instance stays.
    if replace {
        super::edit::refuse_symbol_part(s)?;
    }
    let st = s.doc()?;
    let old = match (replace, &st.selection.objects[..]) {
        (false, _) => None,
        (true, [id]) => Some(*id),
        (true, _) => return Err(bad(PLACE, "replace: select the one object to replace")),
    };
    let replaced = old.and_then(|id| st.doc.node(id)).cloned();
    let policies = fileio::ImagePolicies::of(&st.doc);
    Ok(PlaceJob {
        doc: st.uid,
        cms: super::colormgmt::doc_cms(&st.doc),
        params: s.prefs.with_pdf_font_choice(p),
        old,
        replaced,
        parent_state: parent.map(|parent| ParentState::new(st, parent)),
        target: board_at(&st.doc, at),
        limit,
        policies,
        file: None,
        reads_path: false,
        first: None,
        xrefs: KeptXrefs::default(),
        stamp: None,
    })
}

/// What a document was like when Place started with a `parent`, to tell whether the parent's id can
/// name another layer or group since.
struct ParentState {
    /// How often File › Revert (`DocState::reverts`), and an undo, a redo or a canceled undo group
    /// (`DocState::history_restores`), had taken the document back.
    restores: [u64; 2],
    /// For a parent that only a preview has made, how often previews had been taken back
    /// (`Interaction::taken_back`), and the count its interaction shares once it is kept
    /// (`Interaction::kept_rollbacks`): after that the parent keeps its id through later previews, as
    /// every other parent does.
    preview: Option<(u64, Arc<AtomicU64>)>,
    /// For a parent in the layer that shows the symbol being edited, that layer and the serial of
    /// the step that entered symbol editing: leaving it with no change takes the step back.
    editing: Option<(NodeId, Option<u64>)>,
    /// The parent, and how often leaving symbol editing had taken the entering step back
    /// (`DocState::symbol_entries_taken_back`). A later entry that joined the step of an earlier edit has
    /// no serial of its own, and the layer it makes can have the parent's id.
    entries: (NodeId, usize),
}

impl ParentState {
    fn new(st: &crate::DocState, parent: NodeId) -> Self {
        let layer = st.doc.symbol_edit.as_ref().map(|e| e.layer).filter(|l| st.doc.ancestry(parent).unwrap_or_default().contains(l));
        let previewed = st.interaction.as_ref().filter(|it| it.doc.node(parent).is_none());
        Self {
            entries: (parent, st.symbol_entries_taken_back.len()),
            restores: [st.reverts, st.history_restores],
            preview: previewed.map(|it| (it.taken_back(st.rollbacks), it.kept_rollbacks.clone())),
            editing: layer.map(|l| (l, st.history.symbol_edit_return.entry)),
        }
    }

    /// Whether the parent's id names no other layer or group in `st`.
    fn holds(&self, st: &crate::DocState) -> bool {
        // The serial goes once the entering step is out of the history's reach, and then leaving
        // takes no step back.
        let (shown, entry) = (st.doc.symbol_edit.as_ref().map(|e| e.layer), st.history.symbol_edit_return.entry);
        self.restores == [st.reverts, st.history_restores]
            && self.preview.as_ref().is_none_or(|(n, kept)| {
                let open = st.interaction.as_ref().filter(|it| Arc::ptr_eq(&it.kept_rollbacks, kept));
                let now = match (open, kept.load(Ordering::Relaxed)) {
                    (Some(it), _) => it.taken_back(st.rollbacks),
                    (None, Interaction::NOT_KEPT) => st.rollbacks,
                    (None, kept) => kept,
                };
                *n == now
            })
            && self.editing.is_none_or(|(layer, was)| shown == Some(layer) && (entry.is_none() || entry == was))
            && st.symbol_entries_taken_back.iter().skip(self.entries.1).all(|freed| !freed.contains(&self.entries.0.0))
    }
}

/// `node`, the art of a file, placed by `m` for `parent` of `d`, where it becomes the clipping path when
/// `clips`. `vector` is the format of a file whose objects it has. Those of a document that Link can place
/// look as the placed document would, with a warning for strokes that can't.
fn placed_in(
    d: &mut Document,
    node: Node,
    m: Affine,
    (parent, clips): (Option<NodeId>, bool),
    vector: Option<&str>,
    warnings: &mut Vec<String>,
) -> Result<Node> {
    if !matches!(vector, Some("vectorcraft" | "template" | "pdf" | "ai" | "ait" | "eps" | "ps")) {
        return Ok(placed(node, m));
    }
    let (made, inks) = vectorcraft_flatten::gradient_inks::noting_inks(|| vectorcraft_flatten::placed::place_new_art(d, (parent, clips), node, m));
    let (node, strokes_kept) = made?;
    vectorcraft_flatten::placed::note_strokes_kept(warnings, strokes_kept);
    inks.add_to(warnings);
    Ok(node)
}

/// Place the file `read` holds in the active document.
fn apply(s: &mut Session, read: PlaceRead) -> Result<Value> {
    let PlaceRead { job, mut loaded, slices: read_slices, .. } = read;
    let (p, old, read_for, read_limit) = (&job.params, job.old, job.target, job.limit);
    let template = bool_or(p, "template", false);
    let at = at_param(p)?;
    let rect = rect_param(p)?;
    let st = s.doc()?;
    let old_node = match old {
        Some(id) => Some(st.doc.node(id).ok_or_else(|| bad(PLACE, "replace: the object to replace was changed or deleted"))?),
        None => None,
    };
    // The artboard under `at` as it is now, as a replay of the journal finds it: a DXF drawing laid
    // out on the artboard it was read for is read again when that artboard changed meanwhile, from
    // the same bytes when the job was given them. What can't be read this time stays as it was read.
    let target = board_at(&st.doc, at);
    let limit = st.doc.coord_limit();
    if loaded.board.is_some() && target != read_for {
        loaded = job.read_again(loaded, &st.doc, target, None, limit)?;
    }
    // An HP-GL plot at its size keeps the pages that stay on the canvas where it is placed: it is
    // read again when Replace places it elsewhere (maybe scaled or turned with the image it
    // replaces) or the first artboard moved since it was read. Both transforms are taken with the
    // art's center at the origin, so they don't depend on which pages were kept.
    if loaded.format.id == "hpgl" && rect.is_none() {
        let centred = Affine::translate(loaded.natural.center().to_vec2());
        let placed = match old_node {
            Some(o) => replace_xf(&st.doc, o, loaded.natural, true, false) * centred,
            None => Affine::translate(at.or_else(|| st.doc.artboards.first().map(|a| a.rect.center())).unwrap_or_default().to_vec2()),
        };
        if read_limit != limit || hpgl_placed(p, read_for, PLACE)?.is_none_or(|m| m.as_coeffs() != placed.as_coeffs()) {
            loaded = job.read_again(loaded, &st.doc, target, Some(placed), limit)?;
        }
    }
    // Type reflows rather than scales: its frame takes the size it is placed at.
    let is_text = matches!(loaded.art, Art::Text(_));
    if is_text {
        let size = match (old_node.and_then(|o| o.geometric_bounds_with(&st.doc.symbol_boxes())), rect) {
            (Some(b), _) => b.size(),
            (None, Some(r)) => r.size(),
            (None, None) => text_frame(target).size(),
        };
        loaded.natural = Rect::from_origin_size(Point::ORIGIN, size);
    }
    let natural = loaded.natural;
    // Replace keeps the transform of the image it measures (`replace_measured`). When that image
    // is distorted, a raster placed in its place takes its corners ([`distorted_replace`]); other
    // art is refused. Type, and any other object it measures, is placed by the bounds of what it
    // replaces, so a distorted image there is not refused.
    let mut distorted = None;
    let new_image = matches!(loaded.art, Art::Image(..) | Art::Dcs(..));
    if let Some(o) = old_node
        && !is_text
    {
        let image = replace_measured(&st.doc, o, new_image);
        if image.is_distorted_image() {
            let fit = distorted_replace(image, &loaded.art).ok_or_else(|| super::xform::distorted_image_error(PLACE, image.id))?;
            distorted = Some((image.id, fit));
        }
    }
    let m = match (old_node, rect) {
        (Some(_), _) if let Some((_, (m, ..))) = distorted => m,
        (Some(o), _) => replace_xf(&st.doc, o, natural, !is_text, new_image),
        (None, Some(r)) => fit(natural, r),
        // Its artboard's bottom-left corner on the target's.
        (None, None) if let (Some(src), Some(to)) = (&loaded.board, target) => Affine::translate((to.x0 - src.rect.x0, to.y1 - src.rect.y1)),
        (None, None) => Affine::translate(place_center(&st.doc, at) - natural.center()),
    };
    let random_blend_refused = loaded.art.settle_random();
    let mut retained = natural;
    match &mut loaded.art {
        Art::Vector { src, nodes, clip } => retained = fitted_bounds(src, nodes, *clip, natural, m, &mut loaded.warnings),
        Art::Image(image, _) => {
            let (sx, sy) = pt_per_px(image.ppi);
            retained = retained.union(Rect::new(0.0, 0.0, f64::from(image.width) * sx, f64::from(image.height) * sy));
        }
        Art::Dcs(art) => {
            let pixels = Rect::new(0.0, 0.0, f64::from(art.img.width), f64::from(art.img.height));
            retained = retained.union(art.xf.transform_rect_bbox(pixels));
            if let Some(clip) = &art.clip {
                clip.walk(&mut |node| {
                    if let Some(bounds) = node.geometric_bounds() {
                        retained = retained.union(bounds);
                    }
                });
            }
        }
        Art::Text(_) | Art::Document(..) => {}
    }
    if !crate::sanity::rect_in_range(m.transform_rect_bbox(retained)) {
        return Err(bad(PLACE, "placed art lies outside the canvas"));
    }
    let named = super::create::art_parent(s, p, PLACE)?;
    let parent = named.or_else(|| st.insertion_parent());
    let below = st.current_layer().or_else(|| parent.and_then(|p| st.doc.layer_of(p)));
    let link = loaded.link.take().filter(|_| bool_or(p, "link", true));
    let linked = link.is_some();
    let (name, format, mut warnings) = (loaded.name.clone(), loaded.format.id, std::mem::take(&mut loaded.warnings));
    let file_clipped = matches!(&loaded.art, Art::Dcs(a) if a.clip.is_some()) || matches!(&loaded.art, Art::Image(_, Some(_)));
    if let Art::Dcs(a) = &loaded.art {
        warnings.extend(dcs::swatch_notes(&st.doc, &a.spots));
    }
    if let Art::Image(img, _) = &loaded.art {
        warnings.extend(dcs::swatch_notes(&st.doc, &img.swatch_plates()));
    }
    // A PSD file's slices move and scale with its art, through a distorted image's corners when
    // it takes them; one that would leave the canvas is left out.
    let read_count = read_slices.len();
    let slices: Slices = read_slices
        .into_iter()
        .filter_map(|(r, o)| {
            let placed = match distorted {
                Some((_, (_, _, page))) => page.map_rect_bbox(r)?,
                None => {
                    let corners = [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x0, r.y1), Point::new(r.x1, r.y1)].map(|c| m * c);
                    corners.iter().skip(1).fold(Rect::from_points(corners[0], corners[0]), |acc, c| acc.union_pt(*c))
                }
            };
            super::slices::slice_rect_ok(placed).then_some((placed, o))
        })
        .collect();
    match read_count - slices.len() {
        0 => {}
        1 => warnings.push("1 slice would lie outside the canvas and was left out".into()),
        n => warnings.push(format!("{n} slices would lie outside the canvas and were left out")),
    }
    let measure_svg_art = matches!(format, "svg" | "svgz") && matches!(&loaded.art, Art::Vector { clip: None, .. });
    let vector = matches!(loaded.art, Art::Vector { .. });
    let (id, size, slice_ids) = s.edit("Place", |d, sel| {
        // Read before the replaced object goes: whether it is the clipping path of its clip.
        let clipped_by = old.filter(|old| d.parent_of(*old).and_then(|p| d.node(p)).and_then(Node::clipping_path).is_some_and(|c| c.id == *old));
        // The replaced object goes first, so the names that it gives for missing resources are free.
        let replaced = match old {
            Some(old) => {
                let (par, idx, _) = d.position(old).ok_or(EngineError::NoNode(old))?;
                d.remove(old)?;
                Some((par, idx))
            }
            None => None,
        };
        let (node, definition_blend_refused) = build(d, loaded, link, Some(m))?;
        vectorcraft_flatten::placed::note_random_blend_refused(&mut warnings, random_blend_refused || definition_blend_refused);
        let (into, index) = match replaced {
            Some(at) => at,
            None if template => (Some(template_layer(d, below, &name)?), usize::MAX),
            None => (parent, usize::MAX),
        };
        let mut node = placed_in(d, node, m, (into, clipped_by.is_some()), vector.then_some(format), &mut warnings)?;
        if let Some((old_image, (_, q, _))) = distorted {
            node = with_corners(node, q).ok_or_else(|| super::xform::distorted_image_error(PLACE, old_image))?;
        }
        if let Some(what) = super::intertwine::refused_in(d, into, &node) {
            return Err(bad(PLACE, format!("{what} can't be intertwined")));
        }
        if vector {
            let depth = into.and_then(|p| d.ancestry(p)).map_or(1, |up| up.len() + 1);
            limit_placed(d, &mut node, depth, &mut warnings)?;
        }
        if format == "pict" && node.isolate && d.color_mode == vectorcraft_doc::ColorMode::Cmyk {
            warnings.push("PICT transfer modes can change colors in a CMYK document".into());
        }
        let symbols = d.symbol_boxes();
        let size = if measure_svg_art {
            svg_measurement_art(&node, false).and_then(|art| art.transform_bounds_in(&symbols, Affine::IDENTITY, false))
        } else {
            node.geometric_bounds_with(&symbols)
        }
        .unwrap_or_default();
        // Art placed for a clipping path clips in its place.
        if let Some(path) = clipped_by {
            node.set_clipping_path(true);
            d.clipping_replacements.push((path, node.id));
        }
        let id = d.insert(into, index, node)?;
        super::links::note_new_links(d, id);
        // `parent` is no tracing before the art goes in (`art_parent`); an image first in an
        // ordinary group named as one makes it one.
        if named.and_then(|g| d.node(g)).is_some_and(super::is_trace_group) {
            return Err(bad(PLACE, "Only Image Trace can make a tracing: rename the group or put other art in it first"));
        }
        let slice_ids: Vec<u64> = slices.into_iter().map(|(r, o)| super::slices::add_slice(d, r, o).0).collect();
        // Template art is locked: nothing to select.
        if template {
            sel.clear()
        } else {
            sel.set([id])
        }
        Ok((id, size, slice_ids))
    })?;
    let mut out = json!({ "ids": [id.0], "name": name, "format": format, "linked": linked, "width": size.width(), "height": size.height(), "warnings": warnings });
    if !slice_ids.is_empty() {
        out["slices"] = json!(slice_ids);
    }
    // A DCS, PSD or PSB file clipped by its clipping path: its image, which the Links commands
    // take.
    if file_clipped {
        let image = s.doc()?.doc.node(id).and_then(|n| match &n.kind {
            NodeKind::Group { children, clip: true } => vectorcraft_doc::split_clipping_path(children)
                .and_then(|(_, mut clipped)| clipped.next())
                .filter(|c| matches!(c.kind, NodeKind::Image(_)))
                .map(|c| c.id),
            _ => None,
        });
        if let Some(image) = image {
            out["image"] = json!(image.0);
        }
    }
    Ok(out)
}

/// The artboard under `at` (its edges included, [`Document::artboard_holding`]), else the first.
fn board_at(d: &Document, at: Option<Point>) -> Option<Rect> {
    at.and_then(|c| d.artboard_holding(c, false)).and_then(|i| d.artboards.get(i)).or(d.artboards.first()).map(|a| a.rect)
}

/// The point where the center of unanchored art goes.
fn place_center(d: &Document, at: Option<Point>) -> Point {
    at.or_else(|| d.artboards.first().map(|a| a.rect.center())).unwrap_or_default()
}

/// The destination artboard's size and where centered art goes relative to its top-left corner.
pub fn target_board(d: &Document, params: &Value) -> Option<(Size, Vec2)> {
    let at = at_param(params).ok().flatten();
    let board = board_at(d, at)?;
    Some((board.size(), place_center(d, at) - board.origin()))
}

/// Placed type's frame without `rect` or Replace: the artboard `board` (the one under `at`, else the
/// first, [`board_at`]) less a 36 pt margin.
fn text_frame(board: Option<Rect>) -> Rect {
    let board = board.unwrap_or(TEXT_FRAME);
    Rect::from_center_size(board.center(), ((board.width() - 72.0).max(72.0), (board.height() - 72.0).max(72.0)))
}

/// A new locked template layer named after the file, right below the layer `below` (else at the
/// bottom).
fn template_layer(d: &mut Document, below: Option<NodeId>, name: &str) -> Result<NodeId> {
    let id = d.add_layer(Some(&format!("Template {name}")));
    let at = below.and_then(|b| d.layers.iter().position(|l| l.id == b)).unwrap_or(0);
    d.move_node(id, None, at)?;
    if let Some(n) = d.node_mut(id) {
        n.locked = true;
        if let NodeKind::Layer { template, .. } = &mut n.kind {
            *template = true;
        }
    }
    Ok(id)
}

// ---------- file.place.queue ----------

/// The files `file.place.queue` names, as `file.place` params.
fn queued_files(p: &Value) -> Result<Vec<Value>> {
    let list = |k: &str| p.get(k).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let mut out = vec![];
    for v in list("paths") {
        let path = v.as_str().ok_or_else(|| bad(QUEUE, "paths must be strings"))?;
        out.push(json!({ "path": path }));
    }
    for f in list("files") {
        let (Some(name), Some(data)) = (str_param(f, "name"), str_param(f, "dataBase64")) else {
            return Err(bad(QUEUE, "files must be {name, dataBase64}"));
        };
        out.push(json!({ "name": name, "dataBase64": data }));
    }
    match out.len() {
        0 => Err(bad(QUEUE, "give paths or files")),
        n if n > MAX_QUEUE => Err(bad(QUEUE, format!("at most {MAX_QUEUE} files"))),
        _ => Ok(out),
    }
}

/// The files `file.place.queue` loads the place cursor with, before they are read
/// ([`Session::prepare_place_queue`]). [`QueueJob::read`] reads them without the session, on any
/// thread.
pub struct QueueJob {
    /// The document it was prepared in (`DocState::uid`).
    doc: u64,
    params: Value,
    files: Vec<Value>,
    limit: f64,
}

/// The files [`QueueJob::read`] read, which [`Session::place_queue_read`] loads the place cursor
/// with.
pub struct QueueRead {
    /// The document the files were read for (`DocState::uid`).
    doc: u64,
    limit: f64,
    params: Value,
    entries: Vec<Value>,
    files: Vec<Value>,
    skipped: Vec<Value>,
}

impl QueueJob {
    /// The names of the files it loads ("a.tif", "b.psd").
    pub fn names(&self) -> Vec<String> {
        self.files.iter().filter_map(|q| str_param(q, "path").or(str_param(q, "name"))).map(fileio::file_name).collect()
    }

    /// Read every file for its size and thumbnail, as `file.place.queue` does, without the session.
    pub fn read(self) -> Result<QueueRead> {
        read_queue(self.doc, self.params, self.files, self.limit)
    }
}

/// Read each of `queued`, the files of `file.place.queue` with params `p` for the document `doc`,
/// for its size and thumbnail.
fn read_queue(doc: u64, p: Value, queued: Vec<Value>, limit: f64) -> Result<QueueRead> {
    let thumbnail = p.get("thumbnail").and_then(Value::as_f64);
    let (mut entries, mut files, mut skipped) = (vec![], vec![], vec![]);
    for mut q in queued {
        crate::cancel::check()?;
        for k in ["link", "template", "page", "crop", "text", "dxf", "layers", "hiddenLayers", "importSlices", "importer", "params"] {
            if let Some(v) = p.get(k) {
                q[k] = v.clone();
            }
        }
        // Read for its size and thumbnail: each click places it with file.place, so a file whose
        // pixels file.place can't read is skipped. With a thumbnail, the decoded pixels are kept
        // so that drawing it does not decode the file again.
        let checked = load(&q, QUEUE, None, false, limit).and_then(|mut l| {
            let linked = l.link.is_some() && bool_or(&q, "link", true);
            match &mut l.art {
                Art::Image(img, _) => {
                    let unread = super::links::kept_unread(&img.blob.bytes);
                    let check = if thumbnail.is_some() { super::links::readable_and_kept } else { super::links::readable };
                    img.blob = check(img.blob.clone(), unread, linked)?;
                }
                Art::Dcs(a) => a.img.blob = super::links::readable(a.img.blob.clone(), false, true)?,
                _ => {}
            }
            Ok(l)
        });
        match checked {
            Ok(l) => {
                let (w, h) = (l.natural.width(), l.natural.height());
                let mut f = json!({ "name": l.name, "format": l.format.id, "width": w, "height": h });
                entries.push(json!({ "params": q, "name": l.name, "width": w, "height": h, "format": l.format.id }));
                if let Some(px) = thumbnail {
                    let mut warnings = vec![];
                    f["thumbnailBase64"] = json!(thumbnail_png(l, px, &mut warnings)?);
                    if !warnings.is_empty() {
                        f["warnings"] = json!(warnings);
                    }
                }
                files.push(f);
            }
            Err(EngineError::Cancelled) => return Err(EngineError::Cancelled),
            Err(e) => {
                crate::cancel::check()?;
                let name = str_param(&q, "path").or(str_param(&q, "name")).map(fileio::file_name).unwrap_or_default();
                // An encrypted PDF stays, at a size of its own, so that a click in the app can ask
                // for its password.
                if let Some(format) = locked_pdf(&q, &e) {
                    let (w, h) = (LOCKED_PAGE.width(), LOCKED_PAGE.height());
                    files.push(json!({ "name": name, "format": format, "width": w, "height": h, "needsPassword": true }));
                    entries.push(json!({ "params": q, "name": name, "width": w, "height": h, "format": format }));
                    continue;
                }
                skipped.push(json!({ "name": name, "error": e.to_string() }));
            }
        }
    }
    crate::cancel::check()?;
    Ok(QueueRead { doc, limit, params: p, entries, files, skipped })
}

/// The format id of the file `q` names when it is a PDF, `.ai` or `.ait` file (a path with one of
/// those extensions, as the app's password dialog reads it) that opens only with a password, and
/// reading it failed with `e` for want of that password (not for a bad option).
fn locked_pdf(q: &Value, e: &EngineError) -> Option<&'static str> {
    if !e.to_string().contains(&vectorcraft_pdf::PdfError::NeedsPassword.to_string()) {
        return None;
    }
    let src = fileio::source(q, QUEUE).ok()?;
    if src.path.is_some() && !matches!(fileio::extension(src.name).as_str(), "pdf" | "ai" | "ait") {
        return None;
    }
    let format = fileio::detect(src.name, &src.bytes)?;
    let locked = matches!(vectorcraft_pdf::open_pdf(&src.bytes, None).map(|_| ()), Err(vectorcraft_pdf::PdfError::NeedsPassword));
    (matches!(format.id, "pdf" | "ai" | "ait") && locked).then_some(format.id)
}

impl Session {
    /// `file.place.queue`'s checks (with no document open, the error `file.place.queue` gives) of
    /// `params` → what reads the files ([`QueueJob::read`]; on the
    /// desktop the Place dialog's OK with several files does this off the UI thread).
    pub fn prepare_place_queue(&self, params: &Value) -> Result<QueueJob> {
        self.check_place_files(QUEUE, params)?;
        has_doc(self).map_err(|why| EngineError::Disabled(QUEUE.into(), why))?;
        check_switches(params, &["link", "template", "layers", "hiddenLayers", "importSlices"], QUEUE)?;
        check_numbers(params, &["thumbnail"], QUEUE)?;
        // A layer comp is one file's: each file comes in as it stores its layers.
        if params.get("layerComp").is_some_and(|v| !v.is_null()) {
            return Err(bad(QUEUE, "layerComp names one file's layer comp: give it to file.place"));
        }
        let files = queued_files(params)?;
        Ok(QueueJob { doc: self.doc()?.uid, params: params.clone(), files, limit: self.doc()?.doc.coord_limit() })
    }

    /// Run `file.place.queue` with the params of `read` as a command that loads the place cursor
    /// with the files `read` holds instead of reading them again → `file.place.queue`'s reply. The
    /// document the files were read for must be the active one.
    pub fn place_queue_read(&mut self, read: QueueRead) -> Result<Value> {
        let active = self.doc()?;
        if active.uid != read.doc {
            return Err(bad(QUEUE, NOT_ACTIVE));
        }
        if active.doc.coord_limit() != read.limit {
            return Err(bad(QUEUE, "the destination canvas changed; prepare the place queue again"));
        }
        let params = read.params.clone();
        self.queue_hand_off = Some(read);
        let r = self.execute(QUEUE, &params);
        self.queue_hand_off = None;
        r
    }
}

fn queue(s: &mut Session, p: &Value) -> Result<Value> {
    let read = match s.queue_hand_off.take() {
        Some(read) => read,
        None => s.prepare_place_queue(p)?.read()?,
    };
    crate::cancel::check()?;
    let QueueRead { entries, files, skipped, .. } = read;
    if entries.is_empty() {
        let why = skipped.first().and_then(|e| e["error"].as_str()).unwrap_or("nothing to place");
        return Err(bad(QUEUE, why));
    }
    // Reloading the cursor keeps the tool to return to.
    let prev = Some(s.tool_id()).filter(|t| *t != "place");
    let view = s.last_view;
    s.select_tool("place", view)?;
    s.set_tool_option("queue", &json!({ "entries": entries, "prev": prev }));
    Ok(json!({ "count": files.len(), "files": files, "skipped": skipped }))
}

// ---------- queries ----------

/// The colour mode an image file stores its pixels in. A PNG, JPEG, TIFF, PSD, GIF or BMP file's
/// header says it and a WebP file is always RGB, so their pixels are not decoded; the Control bar
/// and the Properties panel ask `image.info` again after every change, each step of a drag
/// included. A file in another format is decoded.
pub(crate) fn color_mode(bytes: &[u8]) -> &'static str {
    use craft_image_codecs::{ChannelLayout as L, RasterColorType as T};
    match craft_image_codecs::inspect_raster(bytes) {
        Ok(Some(i)) => match i.color_type {
            T::Bitmap | T::Gray | T::GrayAlpha => "Grayscale",
            T::Cmyk | T::CmykAlpha => "CMYK",
            _ => "RGB",
        },
        _ if craft_image_codecs::detect(bytes) == Some(craft_image_codecs::Format::WebP) => "RGB",
        _ => match vectorcraft_doc::decode::decode_stored(bytes, &Default::default()).ok().map(|img| img.layout()) {
            Some(L::Gray | L::GrayA) => "Grayscale",
            Some(L::Cmyk | L::CmykA) => "CMYK",
            _ => "RGB",
        },
    }
}

/// The note for the plates of a file whose names can't be read for want of memory.
pub(crate) const NO_PLATE_NAMES: &str = "the file's plates aren't listed: there isn't enough memory to read them";

/// The names of the plates of `blob`, none with [`NO_PLATE_NAMES`] added to `warnings` when there
/// isn't enough memory to read them.
pub(crate) fn plate_names(blob: &vectorcraft_doc::ImageBlob, warnings: &mut Vec<String>) -> Vec<String> {
    match blob.try_separated() {
        Ok(plates) => plates.map(|s| s.plates.iter().map(|p| p.name.clone()).collect()).unwrap_or_default(),
        Err(_) => {
            warnings.push(NO_PLATE_NAMES.into());
            vec![]
        }
    }
}

/// `l` rendered as a PNG at most `px` (≤ [`MAX_THUMBNAIL`]) pixels on its longer side, base64, with
/// pure CMYK black as the canvas shows it; an image that can't be decoded is missing from it, with the
/// note added to `warnings`.
fn thumbnail_png(mut l: Loaded, px: f64, warnings: &mut Vec<String>) -> Result<String> {
    let natural = l.natural;
    let mut d = Document::new(natural.width().max(1.0), natural.height().max(1.0));
    let layer = d.layers.first().map(|l| l.id);
    let random_blend_refused = l.art.settle_random();
    let (node, definition_blend_refused) = build(&mut d, l, None, None)?;
    d.insert(layer, 0, node)?;
    let k = px.clamp(1.0, MAX_THUMBNAIL) / natural.width().max(natural.height()).max(1e-9);
    let failed = vectorcraft_render::decode_failures();
    let opts = vectorcraft_render::RenderOptions::for_region_preview(false);
    let png = vectorcraft_render::Renderer::for_pictures().render_region_with(&d, natural, k, &opts).to_png().map_err(EngineError::Other)?;
    vectorcraft_flatten::placed::note_random_blend_refused(warnings, random_blend_refused || definition_blend_refused);
    warnings.extend(super::rasterfx::undecoded_warning(failed).map(String::from));
    Ok(vectorcraft_format::base64_encode(&png))
}

fn info(s: &mut Session, p: &Value) -> Result<Value> {
    read_info_with_limit(p, s.active().map_or(crate::MAX_COORD, |st| st.doc.coord_limit()))
}

/// `file.place.info` with `p`, without a destination document (the standard canvas limit).
pub fn read_info(p: &Value) -> Result<Value> {
    read_info_with_limit(p, crate::MAX_COORD)
}

/// `file.place.info` for the destination canvas, without borrowing the session (the desktop
/// Place dialog reads its files' lines this way off the UI thread).
pub fn read_info_with_limit(p: &Value, limit: f64) -> Result<Value> {
    check_switches(p, &["link"], "file.place.info")?;
    check_numbers(p, &["thumbnail"], "file.place.info")?;
    // A PDF/.ai page linked or not has the same size and art.
    let (mut l, psd) = load_sliced(p, "file.place.info", None, false, None, limit, None)?;
    let slices = psd.slices;
    let natural = l.natural;
    let mut warnings = std::mem::take(&mut l.warnings);
    let mut out = json!({
        "name": l.name,
        "format": l.format.id,
        "width": natural.width(),
        "height": natural.height(),
    });
    if matches!(l.format.id, "psd" | "psb") {
        out["slices"] = json!(slices.len());
    }
    if let Art::Image(img, _) = &l.art {
        let (x, y) = img.ppi.unwrap_or((72.0, 72.0));
        out["pixelWidth"] = json!(img.width);
        out["pixelHeight"] = json!(img.height);
        out["ppi"] = json!([x, y]);
        out["colorMode"] = json!(color_mode(&img.blob.bytes));
    }
    if let Art::Dcs(a) = &l.art {
        let (x, y) = a.img.ppi.unwrap_or((72.0, 72.0));
        out["pixelWidth"] = json!(a.img.width);
        out["pixelHeight"] = json!(a.img.height);
        out["ppi"] = json!([x, y]);
        out["colorMode"] = json!("CMYK");
        out["plates"] = json!(plate_names(&a.img.blob, &mut warnings));
    }
    if let Some(px) = p.get("thumbnail").and_then(Value::as_f64) {
        out["thumbnailBase64"] = json!(thumbnail_png(l, px, &mut warnings)?);
    }
    out["warnings"] = json!(warnings);
    Ok(out)
}

/// Resolution at a placed image's transform: 72 points per inch over each pixel axis.
pub(super) fn effective_ppi(xf: Affine) -> [f64; 2] {
    let [a, b, c, d, ..] = xf.as_coeffs();
    let ppi = |x: f64, y: f64| Some(x.hypot(y)).filter(|l| *l > 1e-12).map_or(0.0, |l| 72.0 / l);
    [ppi(a, b), ppi(c, d)]
}

pub(crate) fn image_info(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "image.info";
    let st = s.doc()?;
    let id = match (object_param(p, "id", C)?, &st.selection.objects[..]) {
        (Some(id), _) => id,
        (None, [id]) => *id,
        _ => return Err(bad(C, "select one image or pass id")),
    };
    // An image in opacity-mask art, a definition's art or a stored brush's art is found by its id
    // too (`links.list`).
    let doc = super::links::with_brush_art(&st.doc);
    let n = doc.stored_node(id).map(|(n, _)| &**n).ok_or(EngineError::NoNode(id))?;
    let NodeKind::Image(im) = &n.kind else { return Err(bad(C, format!("object {} is not an image", id.0))) };
    // Effective resolution at the middle of a distorted image.
    let xf = vectorcraft_doc::image_quad::nearest_affine(n).unwrap_or(im.xf);
    let size = n.geometric_bounds().unwrap_or_default();
    // A linked file outside the read roots of the caller asking now is left unnamed, as in Link Info.
    let doc_path = super::links::LinkBase::of(st).doc;
    Ok(json!({
        "id": id.0,
        "name": n.display_name(),
        "linked": im.link.is_some(),
        "link": im.link.as_ref().map(|l| &l.path).filter(|path| super::links::path_shown(path, doc_path)),
        "colorMode": st.doc.images.get(&im.key).map_or("RGB", |b| color_mode(&b.bytes)),
        "pixelWidth": im.width,
        "pixelHeight": im.height,
        "ppi": effective_ppi(xf),
        "width": size.width(),
        "height": size.height(),
    }))
}

#[cfg(test)]
mod tests {
    use craft_geom::shapes;
    use vectorcraft_color::Paint;
    use vectorcraft_doc::Appearance;

    use super::*;

    /// Placement uses open copying clips for the artboard query and the frame when copies exceed the limit.
    #[test]
    fn placement_opens_copying_clips_for_bounds_past_the_limit() {
        let mut doc = Document::new(200.0, 100.0);
        let paint = Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0);
        let mut clip = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        clip.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: json!({"moveH": 25, "copies": 2}),
            visible: true,
        });
        let extent = Rect::new(0.0, 0.0, 100.0, 10.0);
        let member = Node::path(doc.alloc_id(), shapes::rectangle(extent), paint.clone());
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(clip), Arc::new(member)]);
        group.set_clips(true);
        let outside = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(120.0, 0.0, 130.0, 10.0)), paint);
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, group.clone()).unwrap();
        doc.insert(Some(layer), 1, outside).unwrap();

        let symbols = doc.symbol_boxes();
        let board = Rect::new(50.0, 0.0, 60.0, 10.0);
        let placed = |cropped| on_artboard_with_clip_limit(&symbols, &doc.layers, board, cropped, true);
        assert_eq!(placed(false), (vec![group.clone()], Some(extent), true));
        assert_eq!(placed(true), (vec![group], None, false));
    }

    /// Opening a marked clipping path keeps its fill, the copies that the fill paints and its place among the
    /// members. An artboard that only a copy meets takes the group.
    #[test]
    fn placement_keeps_the_only_fill_on_the_board_when_opening_a_clip() {
        let mut doc = Document::new(200.0, 100.0);
        let extent = Rect::new(20.0, 0.0, 30.0, 10.0);
        let fill = Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0);
        let mut clip = Node::path(doc.alloc_id(), shapes::rectangle(extent), fill);
        clip.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: json!({"moveH": 25, "copies": 2}),
            visible: true,
        });
        clip.set_clipping_path(true);
        let hidden = |id, x| {
            let mut n = Node::path(id, shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default());
            n.visible = false;
            n
        };
        let before = hidden(doc.alloc_id(), 60.0);
        let after = hidden(doc.alloc_id(), 80.0);
        let order = [before.id, clip.id, after.id];
        let copying = clip.appearance.effects.clone();
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(before), Arc::new(clip), Arc::new(after)]);
        group.set_clips(true);
        doc.insert(Some(doc.layers[0].id), 0, group.clone()).unwrap();

        // The copies lie at 45 and 70 pt, where the other artboards are.
        for board in [extent, Rect::new(45.0, 0.0, 55.0, 10.0), Rect::new(72.0, 0.0, 78.0, 10.0)] {
            let placed = |cropped| on_artboard_with_clip_limit(&doc.symbol_boxes(), &doc.layers, board, cropped, true);
            let (art, bounds, opened) = placed(false);
            assert_eq!((art, opened), (vec![group.clone()], true), "{board:?}");
            let bounds = bounds.unwrap();
            assert!((bounds.x0 - 20.0).abs() < 1e-6 && (bounds.x1 - 80.0).abs() < 1e-6, "{bounds:?}");
            assert_eq!(placed(true), (vec![group.clone()], None, false), "{board:?}");
        }
        let mut measured = Arc::new(group);
        assert!(open_copied_clips(&mut measured, false, &ClipRoom::new(100)));
        assert!(!measured.clips());
        let members = measured.children().unwrap();
        assert_eq!(members.iter().map(|n| n.id).collect::<Vec<_>>(), order);
        assert!(!members[1].is_clipping_path());
        assert_eq!(members[1].appearance.effects, copying);
    }

    /// The copies of a clipping path without paint count when its group, or one around that, paints its shape,
    /// and only then.
    #[test]
    fn placement_keeps_the_copies_of_a_clip_that_its_group_paints() {
        let fill = Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0);
        let mut clip = Node::path(NodeId(1), shapes::rectangle(Rect::new(20.0, 0.0, 30.0, 10.0)), Appearance::default());
        let copies = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 25, "copies": 2}), visible: true };
        clip.appearance.effects.push(copies.clone());
        let plain = Appearance::default();
        for (look, around, kept) in [(&fill, &plain, vec![copies.clone()]), (&plain, &fill, vec![copies]), (&plain, &plain, vec![])] {
            let mut group = Node::group(NodeId(2), vec![Arc::new(clip.clone())]);
            group.appearance = look.clone().into();
            group.set_clips(true);
            let mut outer = Node::group(NodeId(3), vec![Arc::new(group)]);
            outer.appearance = around.clone().into();
            let mut outer = Arc::new(outer);
            assert!(open_copied_clips(&mut outer, false, &ClipRoom::new(100)));
            let group = &outer.children().unwrap()[0];
            assert_eq!(group.children().unwrap()[0].appearance.effects, kept);
        }
    }

    /// An artboard that only a copy of a clipping path reaches keeps the clip group when its layer paints the
    /// shape of that path, and not otherwise.
    #[test]
    fn placement_keeps_a_clip_group_whose_copies_its_layer_paints_on_the_artboard() {
        let fill = Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0);
        let mut doc = Document::new(200.0, 100.0);
        let mut clip = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(20.0, 0.0, 30.0, 10.0)), Appearance::default());
        let copies = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 25, "copies": 2}), visible: true };
        clip.appearance.effects.push(copies);
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(clip)]);
        group.set_clips(true);
        let id = group.id;
        doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
        // The second copy lies at 70 pt.
        let board = Rect::new(72.0, 0.0, 78.0, 10.0);
        for (look, kept) in [(fill, vec![id]), (Appearance::default(), vec![])] {
            Arc::make_mut(&mut doc.layers[0]).appearance = look.into();
            let (art, ..) = on_artboard_with_clip_limit(&doc.symbol_boxes(), &doc.layers, board, false, true);
            let mut groups = vec![];
            art.iter().for_each(|n| n.walk(&mut |n| groups.extend(n.clips().then_some(n.id))));
            assert_eq!(groups, kept);
        }
    }

    /// The frame counts as approximate only when an object in it shows a clip that was opened: not one in a
    /// hidden layer or a hidden object, nor a Repeat source that no placement draws or in a Repeat without
    /// placements.
    #[test]
    fn placement_bounds_are_approximate_only_when_an_opened_clip_is_shown() {
        let mut doc = Document::new(200.0, 100.0);
        let extent = Rect::new(0.0, 0.0, 100.0, 10.0);
        let fill = Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0);
        let square = |id| Node::path(id, shapes::rectangle(extent), fill.clone());
        // Without paint, so that no copies are measured.
        let mut clip = Node::path(doc.alloc_id(), shapes::rectangle(extent), Appearance::default());
        for _ in 0..4 {
            clip.appearance.effects.push(vectorcraft_doc::Effect {
                id: "distort.transform".into(),
                params: json!({"moveH": 25, "copies": 100}),
                visible: true,
            });
        }
        let mut clipped = Node::group(doc.alloc_id(), vec![Arc::new(clip), Arc::new(square(doc.alloc_id()))]);
        clipped.set_clips(true);
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Clipped".into(), art: Arc::new(clipped.clone()) });
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Clipped".into(), xf: Affine::IDENTITY });
        let mut text = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "", Default::default());
        text.runs = vec![vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Clipped"), Default::default())];
        let inline = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
        let (layer, plain) = (doc.layers[0].id, square(doc.alloc_id()));
        doc.insert(Some(layer), 0, plain).unwrap();

        let file = vectorcraft_doc::PlacedDocument {
            link: LinkInfo::new("clipped.vectorcraft"),
            key: "placed-with-opened-clip".into(),
            bounding: false,
            page_box: Default::default(),
            width: 100.0,
            height: 100.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let blob = ImageBlob::new("application/json", vec![48]);
        let art = Node::group(NodeId(0), vec![Arc::new(clipped.clone())]);
        vectorcraft_doc::placed_document::prime(&file, blob.bytes.clone(), (Document::new(100.0, 100.0), art, Rect::new(0.0, 0.0, 100.0, 100.0)));
        doc.images.insert(file.key.clone(), blob);
        let file = Node::new(doc.alloc_id(), NodeKind::PlacedDocument(Box::new(file)));

        // A Template Repeat that draws one of its two sources.
        let mut repeat = |plain: &str, copied: &str| {
            let named = |n: Node, name: &str| Arc::new(Node { name: Some(name.into()), ..n });
            let sources = vec![named(square(doc.alloc_id()), plain), named(clipped.clone(), copied)];
            let mut r = vectorcraft_doc::RepeatSpec::repeater(sources, Arc::new(square(doc.alloc_id())));
            let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut r.kind else { panic!("expected a Repeater") };
            grid.geometry = vectorcraft_doc::repeater::RepeaterGeometry::Template;
            let area = vectorcraft_doc::repeater_template::TemplateArea { name: "Shown".into(), bounds: extent };
            grid.template = vectorcraft_doc::repeater_template::RepeaterTemplate::new(vec![area]).map(Box::new);
            Node::new(doc.alloc_id(), NodeKind::Repeat(r))
        };
        let (plain_shown, copied_shown) = (repeat("Shown", "Unused"), repeat("Unused", "Shown"));

        // A Repeater with an empty boundary places nothing.
        let empty = Node::path(doc.alloc_id(), craft_geom::PathData::default(), Appearance::default());
        let unplaced = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(clipped.clone())], Arc::new(empty));
        assert_eq!(unplaced.instances(Some(&doc)), 0);
        let unplaced = Node::new(doc.alloc_id(), NodeKind::Repeat(unplaced));

        // The steps of a blend can show a hidden member of a key.
        let member = Node { visible: false, ..clipped.clone() };
        let key = Node::group(doc.alloc_id(), vec![Arc::new(square(doc.alloc_id())), Arc::new(member)]);
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
        let children = vec![Arc::new(key), Arc::new(square(doc.alloc_id()))];
        let blended = Node::new(doc.alloc_id(), NodeKind::Blend { children, spec: Box::new(spec) });

        let shown = [(clipped, true), (instance, true), (inline, true), (file, true), (copied_shown, true), (blended, true)];
        for (shown, copied) in shown.into_iter().chain([(plain_shown, false), (unplaced, false)]) {
            let within = Node::group(doc.alloc_id(), vec![Arc::new(square(doc.alloc_id())), Arc::new(shown)]);
            for (layer_visible, visible) in [(true, true), (true, false), (false, true)] {
                let mut within = within.clone();
                Arc::make_mut(&mut within.children_mut().unwrap()[1]).visible = visible;
                let mut layer = Node::clone(&doc.layers[0]);
                layer.id = doc.alloc_id();
                layer.visible = layer_visible;
                *layer.children_mut().unwrap() = vec![Arc::new(within)];
                let layers = [doc.layers[0].clone(), Arc::new(layer)];

                assert!(vectorcraft_render::effects::clip_copies_pass_limit(&doc, &layers));
                let (_, bounds, placed) = on_artboard(&doc.symbol_boxes(), &layers, extent, false);
                let (restored, restored_opened) = restored_image_bounds(&doc, &layers);
                let shows = layer_visible && visible;
                let expected = shows && copied;
                assert_eq!((placed, restored_opened), (expected, expected), "copied: {copied}, layer: {layer_visible}, object: {visible}");
                if !shows {
                    assert_eq!((bounds, restored), (Some(extent), Some(extent)));
                }
            }
        }
    }

    /// In a clip group whose marked clipping path lies above its members, a hidden object or a guide
    /// below the path is not taken for the path, nor the path for art.
    #[test]
    fn a_marked_clipping_path_above_its_members_is_not_art() {
        let path = |id: u64| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        let group = |member: Node| {
            let mut clip = path(2);
            clip.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
            clip.set_clipping_path(true);
            Arc::new(Node::new(NodeId(3), NodeKind::Group { children: vec![Arc::new(member), Arc::new(clip)], clip: true }))
        };
        let (mut hidden, mut guide) = (path(1), path(1));
        hidden.visible = false;
        if let NodeKind::Path { guide, .. } = &mut guide.kind {
            *guide = true;
        }
        assert!(!holds_art(&group(hidden), false) && holds_art(&group(path(1)), false));
        assert!(!holds_objects(&group(guide.clone()), false) && holds_objects(&group(path(1)), false));
        let mut guides = vec![];
        take_guides(&group(guide), true, &mut guides);
        assert_eq!(guides.iter().map(|n| n.id).collect::<Vec<_>>(), [NodeId(1)]);
    }
}
