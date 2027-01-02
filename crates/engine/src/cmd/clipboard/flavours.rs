//! Clipboard flavours: what Copy offers other apps besides SVG (PNG, PDF and plain text) and what
//! Paste takes from them (bitmaps, plain text, PDF, EPS, legacy `.ai` paths, FreeHand data, Windows
//! metafiles, and copied CAD drawing and plot files).
//!
//! The UI owns the platform clipboard (`Services::system_clipboard` in the egui frontend): on Copy
//! it publishes [`Session::clipboard_flavours`]; before a Paste it turns what another app put on
//! the system clipboard into the internal clipboard with the `clipboard.import*` commands. These
//! commands only convert, so agents can drive them headless.

use std::sync::{Arc, Mutex};

use craft_geom::{Affine, Point, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::{
    Appearance, AppearanceItem, CanvasKind, Document, ImageBlob, ImageObject, LineCap, Node, NodeId, NodeKind, StrokeLayer, TextObject,
};

use crate::EngineError;

use super::super::place::{adopt::leave_planes, group_styled_layers, pt_per_px};
use super::super::{fileio, links};
use super::private::PRIVATE;
use super::{
    Clipboard, CommandSpec, ImportStamp, Result, Session, always, bad, cmd, has_doc, looks_like_svg, optional_point, recorded_number_or, str_param,
};
use super::{empty_import, nothing_left};

/// Plain text: a type-only copy's text, else the SVG markup (Include SVG Code).
pub const TEXT: &str = "text/plain";
/// SVG markup (Include SVG Code).
pub const SVG: &str = "image/svg+xml";
/// A PDF of the copied objects (On Copy: PDF).
pub const PDF: &str = "application/pdf";
/// A PNG of the copied objects (offered whatever the preferences, unless the art is too large).
pub const PNG: &str = "image/png";
/// Any bitmap (PNG, BMP…), in what Paste asks the system clipboard for.
pub const BITMAP: &str = "image/*";
/// An EMF (or WMF) picture: what Windows apps copy as vector art (the system clipboard reads it
/// where the platform offers it). Copy offers an EMF of the copied objects where the system
/// clipboard carries one ([`Session::clipboard_metafile`]).
pub const EMF: &str = "image/emf";
/// An EPS (or other PostScript) picture: what drawing and typesetting apps copy as vector art
/// beside, or instead of, a PDF (#1499).
pub const EPS: &str = "application/postscript";
/// A `.ai` or `.ait` file whose bytes are a PDF, copied in a file manager ([`file_flavour`]): Paste
/// reads it as `document.open` does, from its editing data. The type is VectorCraft's own: no
/// system clipboard carries it, and Paste asks for [`PDF`] to get it.
pub const AI: &str = "application/x-ai";
/// A DXF drawing file copied in a file manager ([`file_flavour`]): Paste reads it with
/// `clipboard.importCad`. No system clipboard carries it, and Paste takes it when it asks for any
/// vector art.
pub const DXF: &str = "image/vnd.dxf";
/// A DWG drawing file copied in a file manager, read as [`DXF`] is.
pub const DWG: &str = "image/vnd.dwg";
/// An HP-GL plot file (`.plt`, `.hpgl`…) copied in a file manager, read as [`DXF`] is.
pub const HPGL: &str = "application/vnd.hp-hpgl";
/// Paths as a complete legacy `.ai` file in its PostScript form: the `AICB` clipboard data, whose
/// Windows format name is `ADOBE AI3`
/// (<https://web.archive.org/web/20050126105313/https://partners.adobe.com/public/developer/en/illustrator/sdk/AI7FileFormat.pdf#page=120>).
/// The type is VectorCraft's own name for it.
pub const AICB: &str = "application/x-vectorcraft-legacy-paths";
/// FreeHand's own clipboard data under the Windows format name `FreeHand 11.0`. The type is
/// VectorCraft's own name for it, as those of the other versions are.
pub const FREEHAND_11: &str = "application/x-vectorcraft-freehand-11";
/// FreeHand's own clipboard data under the Windows format name `FreeHand MX`.
pub const FREEHAND_MX: &str = "application/x-vectorcraft-freehand-mx";
/// FreeHand's own clipboard data under the Windows format name `FreeHand 10.0`.
pub const FREEHAND_10: &str = "application/x-vectorcraft-freehand-10";
/// FreeHand's own clipboard data under the Windows format name `FreeHand 9.0`.
pub const FREEHAND_9: &str = "application/x-vectorcraft-freehand-9";
/// FreeHand's own clipboard data under the Windows format name `FreeHand 8.0`.
pub const FREEHAND_8: &str = "application/x-vectorcraft-freehand-8";
/// FreeHand's own clipboard data, newest version first.
pub const FREEHAND: [&str; 5] = [FREEHAND_11, FREEHAND_MX, FREEHAND_10, FREEHAND_9, FREEHAND_8];
/// The Craft apps' shared format for copied objects (craft-objects; craft-platform's
/// `CRAFT_OBJECTS`).
#[cfg(feature = "craft-objects")]
pub const OBJECTS: &str = "application/x-craft-objects-v1";
/// What Paste reads from the system clipboard when it doesn't hold this process's own copy (whose
/// snapshot Paste takes without a read), best first: a copy another VectorCraft process made
/// ([`PRIVATE`]), the Craft apps' objects ([`OBJECTS`]), then what other apps copy: FreeHand's own
/// data, then vector art before text, text before bitmaps (word processors offer a picture of
/// copied text too). Two or more rows of cells copied from a spreadsheet are the exception: Paste
/// takes their text ([`table_before_picture`]) in place of the PDF, EPS or EMF picture beside it,
/// unless FreeHand's own data is there too. [`types_after`] gives what Paste asks for when one of them can't be used.
#[cfg(feature = "craft-objects")]
pub const PASTE_ORDER: [&str; 14] =
    [PRIVATE, OBJECTS, FREEHAND_11, FREEHAND_MX, FREEHAND_10, FREEHAND_9, FREEHAND_8, SVG, PDF, EPS, EMF, AICB, TEXT, BITMAP];
/// What Paste reads from the system clipboard when it doesn't hold this process's own copy, best
/// first: a copy another VectorCraft process made ([`PRIVATE`]), then what other apps copy. Two or
/// more rows of cells copied from a spreadsheet are the exception: Paste takes their text
/// ([`table_before_picture`]) in place of the PDF, EPS or EMF picture beside it, unless FreeHand's
/// own data is there too.
#[cfg(not(feature = "craft-objects"))]
pub const PASTE_ORDER: [&str; 13] = [PRIVATE, FREEHAND_11, FREEHAND_MX, FREEHAND_10, FREEHAND_9, FREEHAND_8, SVG, PDF, EPS, EMF, AICB, TEXT, BITMAP];
/// How many of [`PASTE_ORDER`]'s types, from the first, are [`COPIES`].
const COPY_TYPES: usize = if cfg!(feature = "craft-objects") { 2 } else { 1 };
/// The types of [`PASTE_ORDER`] that paste as a decoded copy ([`Clipboard::from_private`], and
/// `objects::from_objects` with the `craft-objects` feature): one that doesn't decode gives way to
/// the types after it.
pub const COPIES: &[&str] = PASTE_ORDER.split_at(COPY_TYPES).0;
/// The types of [`PASTE_ORDER`] other apps copy.
pub const PUBLIC_ORDER: &[&str] = PASTE_ORDER.split_at(COPY_TYPES).1;
/// The types Paste asks for that a copied CAD drawing or plot file ([`DXF`], [`DWG`], [`HPGL`])
/// pastes as.
const VECTOR_ART: [&str; 4] = [SVG, PDF, EPS, EMF];

/// What Paste asks for next, best first, when the data of type `passed`, one of `order`, can't be
/// used: the types after it. After FreeHand's own data ([`FREEHAND`]) the paths of the same copy
/// ([`AICB`]) come ahead of its EPS; any other app's copy keeps the order of [`PASTE_ORDER`].
pub fn types_after(order: &[&'static str], passed: &str) -> Vec<&'static str> {
    let after = order.iter().position(|m| *m == passed).and_then(|i| order.get(i + 1..)).unwrap_or_default();
    let mut after = after.to_vec();
    if FREEHAND.contains(&passed)
        && let (Some(eps), Some(paths)) = (after.iter().position(|m| *m == EPS), after.iter().position(|m| *m == AICB))
        && eps < paths
    {
        after.remove(paths);
        after.insert(eps, AICB);
    }
    after
}

/// Does Paste take `text` in place of a PDF, EPS or EMF picture beside it: does
/// `clipboard.importText` paste it as a table of two or more rows? One row of cells, or a line with
/// a tab in it, leaves the picture. A line break at the end starts no row, nor does one in a cell in
/// double quotes.
pub fn table_before_picture(text: &str) -> bool {
    text.len() <= MAX_TEXT && text.contains('\t') && super::table::parse(&import_lines(text)).is_some_and(|rows| rows.len() >= 2)
}

/// `text` as `clipboard.importText` reads it: every line break a `\n`, trailing ones dropped.
fn import_lines(text: &str) -> String {
    let mut text = text.replace("\r\n", "\n").replace('\r', "\n");
    text.truncate(text.trim_end_matches('\n').len());
    text
}

/// Is `text` only an address (a web page's, an image's, a file's)? A browser's Copy Image puts the
/// image's address as text next to the picture: then the picture is what Paste takes (#597). An
/// address alone pastes as text, and nothing is fetched.
pub fn is_address(text: &str) -> bool {
    const SCHEMES: [&str; 6] = ["http://", "https://", "file://", "ftp://", "data:", "blob:"];
    let t = text.trim();
    !t.chars().any(char::is_whitespace) && SCHEMES.iter().any(|s| t.get(..s.len()).is_some_and(|h| h.eq_ignore_ascii_case(s)) && t.len() > s.len())
}

/// Is `text` only a reference to a picture: an address ([`is_address`]), or markup that shows
/// nothing but images (`<img …>`)? A browser's Copy Image puts one of them next to the picture
/// (some put the image's HTML there as text, #1089): then the picture is what Paste takes.
pub fn names_a_picture(text: &str) -> bool {
    is_address(text) || only_images(text)
}

/// Is `html` markup whose only content is `<img>` elements: no text outside its tags (whitespace
/// between them aside), and at least one image?
fn only_images(html: &str) -> bool {
    let mut images = 0;
    let mut rest = html.trim();
    while !rest.is_empty() {
        let Some(tag) = rest.strip_prefix('<') else { return false };
        let Some(end) = tag.find('>') else { return false };
        let name = tag.get(..end).unwrap_or_default().split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or_default();
        if name.eq_ignore_ascii_case("img") {
            images += 1;
        }
        rest = tag.get(end + 1..).unwrap_or_default().trim_start();
    }
    images > 0
}

/// How much of a copied file [`file_flavour`] needs to tell what it is.
pub const FILE_HEAD: usize = 4096;

/// What a file copied in a file manager pastes as, if one of `mimes` (`image/*`: any bitmap):
/// SVG, PDF, EPS, a Windows metafile or a bitmap (its own `image/…` type), told from its first
/// [`FILE_HEAD`] bytes and its name. A `.ai` or `.ait` file is [`AI`] when its bytes are a PDF (it
/// pastes when PDF is asked for) and EPS when they are PostScript. A DXF or DWG drawing or an
/// HP-GL plot file is [`DXF`], [`DWG`] or [`HPGL`], and pastes when any vector art (SVG, PDF, EPS
/// or EMF) is asked for. The file's bytes are that flavour's data.
pub fn file_flavour(name: &str, head: &[u8], mimes: &[&str]) -> Option<&'static str> {
    let f = fileio::detect(name, head)?;
    let (asked, mime): (&[&str], _) = match f.id {
        "svg" => (&[SVG], SVG),
        // `detect` names gzip data SVGZ (a compressed native file aside); `clipboard.importSvg`
        // reads SVGZ data.
        "svgz" if unpacks_to_svg(head) => (&[SVG], SVG),
        "pdf" => (&[PDF], PDF),
        "ps" => (&[EPS], EPS),
        "eps" => (&[EPS], EPS),
        "ai" | "ait" if head.starts_with(b"%PDF") => (&[PDF], AI),
        "ai" | "ait" if vectorcraft_pdf::is_postscript(head) => (&[EPS], EPS),
        "emf" | "wmf" => (&[EMF], EMF),
        // A file with a drawing's or a plot file's name may hold something else (`.plt` is also a
        // chart program's script): it pastes only when its bytes are a drawing or a plot.
        "dxf" if vectorcraft_cad::is_dxf(head) => (&VECTOR_ART, DXF),
        "dwg" if vectorcraft_cad::is_dwg(head) => (&VECTOR_ART, DWG),
        "hpgl" if vectorcraft_cad::hpgl::is_named_hpgl(head) => (&VECTOR_ART, HPGL),
        _ if f.raster => (&[BITMAP], f.mime),
        _ => return None,
    };
    mimes.iter().any(|m| asked.contains(m)).then_some(mime)
}

/// Does gzip data `head` (a file's first bytes, often a stream cut short) unpack to SVG markup?
/// The first [`FILE_HEAD`] bytes it unpacks to are read as UTF-16 after a UTF-16 byte order mark,
/// else as UTF-8, and checked with [`looks_like_svg`].
fn unpacks_to_svg(head: &[u8]) -> bool {
    use std::io::Read as _;
    let mut raw = Vec::with_capacity(FILE_HEAD);
    // A stream cut short ends in an error after the bytes that unpacked: judge those.
    let _ = flate2::read::GzDecoder::new(head).take(FILE_HEAD as u64).read_to_end(&mut raw);
    let utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16| -> String {
        char::decode_utf16(rest.as_chunks::<2>().0.iter().map(|u| unit(*u))).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
    };
    let text = match raw.as_slice() {
        [0xfe, 0xff, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xff, 0xfe, rest @ ..] => utf16(rest, u16::from_le_bytes),
        _ => String::from_utf8_lossy(&raw).into_owned(),
    };
    looks_like_svg(&text)
}

/// One representation of the clipboard's contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flavour {
    pub mime: &'static str,
    pub data: Vec<u8>,
}

/// One of [`Clipboard::flavour_types`] as [`Clipboard::flavour_data`] makes it.
#[derive(Clone, Debug, Default)]
pub struct MadeFlavour {
    /// Its bytes; `None` when it can't be made (art too large to render).
    pub data: Option<Vec<u8>>,
    /// Its encoder's warnings.
    pub notes: Vec<String>,
    /// An EMF that shows the art differently, such as transparent fills written opaque
    /// ([`vectorcraft_metafile::Output::changes_look`]); `false` for the other types.
    pub changes_look: bool,
}

/// Moves the EMF of a Copy's `flavours`, each of type `mime`, to right after the PNG, for an EMF
/// that changes how the art looks: an app that pastes the first format it knows then gets the
/// picture that shows the art as it is. Nothing moves unless both are there with the EMF first.
pub fn put_metafile_after_picture<T>(flavours: &mut [T], mime: impl Fn(&T) -> &str) {
    let at = |wanted: &str| flavours.iter().position(|f| mime(f) == wanted);
    if let (Some(emf), Some(png)) = (at(EMF), at(PNG))
        && let Some(between) = flavours.get_mut(emf..=png)
        && !between.is_empty()
    {
        between.rotate_left(1);
    }
}

/// Longest side (px) of the PNG Copy offers: larger art is scaled down to fit.
const COPY_PNG_SIDE: f64 = 4096.0;
/// The smallest scale (pixels a point) the PNG encoder renders at.
const MIN_COPY_PNG_SCALE: f64 = 0.01;
/// What Copy says when the art is too large for its PNG.
const TOO_LARGE_FOR_PNG: &str = "The art is too large to copy as a picture: other apps get no PNG of it";
/// What Copy says when the formats would hold an opacity mask that the objects, or those in the art of the
/// patterns and symbols they use, share too many times ([`Clipboard::mask_note`]).
const TOO_MANY_MASK_COPIES: &str =
    "The objects, or the patterns and symbols they use, share an opacity mask that is too large to copy for each object: other apps get no art";
/// The note of a picture cut to the objects' visual bounds ([`Clipboard::cropped`]).
const CUT_TO_VISUAL_BOUNDS: &str =
    "The copied art reaches past the largest canvas: its picture is cut to the objects' visual bounds, and any art outside them is left out";
/// Most bytes of text `clipboard.importText` takes.
const MAX_TEXT: usize = 1 << 20;
/// Most bytes of images the SVG markup may embed and still go out as plain text. A paste reads the
/// clipboard's text first (eframe reads it on every paste key; on Linux and macOS it is the one
/// format the app writes, and checking that the clipboard still holds our copy reads it again), so
/// a placed photo in it made each paste move megabytes of base64 through the system clipboard on
/// the UI thread, and on a GNOME desktop the app stopped responding (#2213). A copy with more image
/// data than this offers its SVG under its own type and its PNG, not as text.
const COPY_TEXT_IMAGE_BYTES: usize = 1 << 20;

/// Bytes of the images SVG markup `svg`, as the SVG writer makes it, embeds as base64. Only the `data:`
/// URIs of images count: a quotation mark in a label is written as `&quot;`, so its text can't look like
/// one.
fn embedded_image_bytes(svg: &str) -> usize {
    let mut bytes = 0;
    for image in svg.split('<').filter(|tag| tag.starts_with("image ") || tag.starts_with("feImage ")) {
        let Some((attributes, _)) = image.split_once('>') else { continue };
        // The writer escapes quotes inside attribute values.
        let mut parts = attributes.split('"');
        while let (Some(name), Some(value)) = (parts.next(), parts.next()) {
            if !(name.ends_with(" href=") || name.ends_with(" xlink:href=")) {
                continue;
            }
            if let Some((_, data)) = value.strip_prefix("data:image/").and_then(|uri| uri.split_once(";base64,")) {
                // Each `=` at the end stands for a byte that is not there.
                let padding = data.len() - data.trim_end_matches('=').len();
                // A filter keeps the percent escapes in its URLs: each is one character.
                let chars = data.len().saturating_sub(2 * data.matches('%').count());
                bytes += (chars / 4 * 3).saturating_sub(padding);
            }
        }
    }
    bytes
}

/// Does SVG markup `svg` go out as plain text too?
fn goes_as_text(svg: &str) -> bool {
    embedded_image_bytes(svg) <= COPY_TEXT_IMAGE_BYTES
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "clipboard.exportPng",
            "Clipboard as PNG",
            [],
            None,
            "{scale?: 1 (pixels per point, up to 64)} → {dataBase64, width, height (px), warnings} the copied objects cropped to what they draw (brush art and effects included; to their visual bounds when that reaches past the largest canvas), transparent around them (dataBase64 null when the clipboard is empty); warnings as for document.export (an image that couldn't be decoded, type in the fallback font or that doesn't fit its frame). An error when edit.paste refuses the objects for the opacity mask they share",
            always,
            export_png
        ),
        cmd!(
            query "clipboard.exportPdf",
            "Clipboard as PDF",
            [],
            None,
            "{} → {dataBase64, warnings} a one-page PDF of the copied objects, the page the size of what they draw (brush art and effects included; their visual bounds when that reaches past the largest canvas) (dataBase64 null when the clipboard is empty); warnings as for document.export. An error when edit.paste refuses the objects for the opacity mask they share",
            always,
            export_pdf
        ),
        cmd!(
            query "clipboard.exportText",
            "Clipboard as Text",
            [],
            None,
            "{} → {text} the copied type objects' text, one object per line (null unless every copied object is type, or a group of type)",
            always,
            export_text
        ),
        cmd!(
            query "clipboard.flavours",
            "Clipboard Formats",
            [],
            None,
            "{} → {flavours: [mime…]} what Copy offers other apps for the current clipboard, best first, by the Clipboard Handling preferences: image/svg+xml (copyAsSvg), application/pdf (copyAsPdf), application/x-vectorcraft-legacy-paths (Windows app, simple opaque paths and groups only), image/emf (where the system clipboard carries enhanced metafiles: the Windows app; after image/png when the metafile can't show the art as it looks, such as transparent fills, blending modes and opacity masks), image/png (whatever the preferences, for art of at most 409,600 pt a side; PDF, EMF and PNG only for objects with an area), text/plain (a type-only copy's text, else the SVG markup with copyAsSvg when the images it embeds total at most 1 MiB); under read roots, SVG and its markup as text are left out when clipboard.exportSvg would refuse; only a type-only copy's text when edit.paste refuses the objects for the opacity mask they share; the app publishes them on Copy and Cut",
            always,
            flavours
        ),
        cmd!(
            query "clipboard.importImage",
            "Load Image into Clipboard",
            [],
            None,
            "{dataBase64 (PNG, JPEG, GIF, WebP, TIFF, BMP, Targa, PSD, PSB, PCX, Pixar, JPEG 2000, HEIC/HEIF, AVIF (in native builds), JPEG XL or .pcraft bytes), mime?: the type the system clipboard gave (an image/… type; the format is read from the bytes), center?: [x, y]} replace the clipboard with the image, embedded at 100% of its physical size (its resolution, else 72 ppi), centered on `center` (default: the first artboard) → {count, width, height (pt), pixelWidth, pixelHeight, warnings?}; then run edit.paste. Color Settings' policies apply to its pixels, as file.place applies them to an embedded image, for the document it is pasted into. A PNG, JPEG, GIF or WebP image whose pixels can't be read (a file cut short) is an error",
            has_doc,
            import_image
        ),
        cmd!(
            query "clipboard.importText",
            "Load Text into Clipboard",
            [],
            None,
            "{text, center?: [x, y], table?: true} replace the clipboard with point text of `text` (one paragraph per line; trailing line breaks dropped) in the default type style, centred on `center` (default: the first artboard) → {count}; then run edit.paste. Cells copied from a spreadsheet (tab-separated, at least two columns, every row with the same number of cells, cells in double quotes may hold tabs and line breaks; at most 1000 rows, 256 columns and 20,000 cells) become a group \"Table\": point type for each cell that holds text, in columns as wide as their widest cell and rows as tall as their tallest, over a group \"Gridlines\" of 0.5 pt black lines around every cell → {count, rows, columns}; table: false pastes them as plain text",
            has_doc,
            import_text
        ),
        cmd!(
            query "clipboard.importPdf",
            "Load PDF into Clipboard",
            [],
            None,
            "{dataBase64, page?: 1, password? (an encrypted PDF), editingData?: false (true: the data is a .ai or .ait file, read as document.open reads it; when document.open would use its editing data, every object of that data comes in, each layer's objects in stacking order, those of a layer that clips or has an opacity, effect or other look of its own as one group with it, and a hidden layer's objects hidden; else page `page`), center?: [x, y]} replace the clipboard with the objects of one PDF page, or of a .ai file's editing data (with the images, patterns and swatches they use; a .ai saved without PDF compatibility: every object of its editing data, as document.open reads it, with or without editingData), centred on `center` (default: the first artboard) → {count, warnings}; then run edit.paste",
            has_doc,
            import_pdf
        ),
        cmd!(
            query "clipboard.importEmf",
            "Load Metafile into Clipboard",
            [],
            None,
            "{dataBase64 (EMF or WMF bytes), center?: [x, y]} replace the clipboard with the picture's objects (paths, clipping groups, images, point type; the images and patterns they use), centred on `center` (default: the first artboard) → {count, warnings}; records VectorCraft doesn't read are skipped with one warning; a picture cut short by a reader limit, images and pattern brushes that can't be read, clips that can't be applied and raster operations that can't be played each add a warning; then run edit.paste",
            has_doc,
            import_emf
        ),
        cmd!(
            query "clipboard.importEps",
            "Load EPS into Clipboard",
            [],
            None,
            "{dataBase64 (EPS or other PostScript bytes, or the paths of a legacy .ai program), center?: [x, y]} replace the clipboard with the picture's objects as document.open reads an EPS (editable paths, type and images, with the images, patterns and swatches they use; the objects of a layer that clips or has an opacity, effect or other look of its own as one group with it; a hidden layer's objects hidden; without paths of one point that paint nothing), centred on `center` (default: the first artboard) → {count, warnings, preview: true when the PostScript couldn't be read and the objects are the file's preview}; then run edit.paste",
            has_doc,
            import_eps
        ),
        cmd!(
            query "clipboard.importFreeHand",
            "Load FreeHand Data into Clipboard",
            [],
            None,
            "{dataBase64 (FreeHand clipboard data or a FreeHand drawing), center?: [x, y]} replace the clipboard with the drawing's objects as document.open reads a FreeHand file (versions 8 to 11; others are refused), centred on `center` (default: the first artboard) → {count, warnings}; then run edit.paste",
            has_doc,
            import_freehand
        ),
        cmd!(
            query "clipboard.importCad",
            "Load CAD Drawing into Clipboard",
            [],
            None,
            "{dataBase64 (a DXF or DWG drawing, or an HP-GL plot file), format: dxf|dwg|hpgl (what the data is; data of another format is refused), center?: [x, y]} replace the clipboard with the drawing's objects as document.open reads the file (DXF and DWG: the Model layout at 1:1 in its own unit), centred on `center` (default: the first artboard) → {count, warnings}; then run edit.paste. The app runs it for a .dxf, .dwg or HP-GL file copied in a file manager",
            has_doc,
            import_cad
        ),
    ]
}

/// Is every object type (or a group of type only)?
fn type_only(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Text(_) => true,
        NodeKind::Group { children, .. } => !children.is_empty() && children.iter().all(|c| type_only(c)),
        _ => false,
    }
}

/// A PNG of the copied objects: (bytes, width, height in pixels, the encoder's warnings).
pub type Png = (Vec<u8>, u32, u32, Vec<String>);

/// The copied objects as SVG: (the markup, the encoder's warnings).
pub type Svg = (String, Vec<String>);

fn has_area(b: &Rect) -> bool {
    b.width() > 0.0 && b.height() > 0.0
}

/// The scale (pixels a point) of the PNG Copy offers of art `b` large: at most [`COPY_PNG_SIDE`]
/// pixels a side, and `None` when even [`MIN_COPY_PNG_SCALE`], the encoder's smallest, can't bring
/// it that small (rather than a PNG of up to a gigabyte of pixels).
fn png_scale(b: Rect) -> Option<f64> {
    Some((COPY_PNG_SIDE / b.width().max(b.height())).min(1.0)).filter(|s| *s >= MIN_COPY_PNG_SCALE)
}

/// A PNG of `doc`, whose one artboard is `b` and whose links are looked for from `base`, at `scale`
/// pixels per point.
fn png_of(doc: &Document, base: links::LinkBase<'_>, b: Rect, scale: f64) -> Result<Png> {
    const C: &str = "clipboard.exportPng";
    vectorcraft_render::raster_size(b, scale.max(MIN_COPY_PNG_SCALE)).map_err(|e| bad(C, e))?;
    let options = json!({ "scale": scale, "background": "transparent" });
    let (png, warnings) = fileio::encode_with_warnings_and_base(doc, "png", &options, base)?;
    let (w, h) = fileio::png_dimensions(&png);
    Ok((png, w, h, warnings))
}

impl Clipboard {
    /// The copied type objects' text, one object per line (`None` unless it holds type only).
    pub fn text(&self) -> Option<String> {
        let nodes = &self.nodes;
        if nodes.is_empty() || !nodes.iter().all(type_only) {
            return None;
        }
        let mut lines = vec![];
        for n in nodes {
            n.walk(&mut |c| {
                if let NodeKind::Text(t) = &c.kind {
                    lines.push(t.plain_text());
                }
            });
        }
        Some(lines.join("\n"))
    }

    /// [`Self::text`] as plain text goes to other apps: a forced line break (U+2028), which many of
    /// them don't show as one, is a line feed.
    pub fn plain_text(&self) -> Option<String> {
        self.text().map(|text| text.replace('\u{2028}', "\n"))
    }

    /// The bytes of [`Self::text`], counted without making the text.
    pub(crate) fn text_len(&self) -> Option<usize> {
        let nodes = &self.nodes;
        if nodes.is_empty() || !nodes.iter().all(type_only) {
            return None;
        }
        // Each object after the first adds a line break.
        let (mut bytes, mut objects) = (0, 0);
        for n in nodes {
            n.walk(&mut |c| {
                if let NodeKind::Text(t) = &c.kind {
                    bytes += t.runs.iter().map(|r| r.text.len()).sum::<usize>();
                    objects += 1;
                }
            });
        }
        Some(bytes + objects - 1)
    }

    /// The objects as a document whose one artboard is the box of their pictures: what they draw,
    /// brush art and effects included ([`fileio::svg_art_page_bounds`]). Objects that draw nothing,
    /// and art that reaches past the largest canvas, get their visual bounds ([`Self::bounds`], which
    /// also place a paste), with the note [`CUT_TO_VISUAL_BOUNDS`] when those leave out art. `None`
    /// when there are no objects or their visual bounds have no area. An error when the document would
    /// copy the opacity masks the objects share into too many objects ([`Self::check_document_masks`]).
    fn cropped(&self) -> Result<Option<(Document, Rect, Vec<String>)>> {
        self.check_document_masks()?;
        let Some(visual) = self.bounds().filter(has_area) else { return Ok(None) };
        let doc = self.shown_document();
        // The visual bounds, with room for rounding.
        let whole = visual.inflate(0.01, 0.01);
        let (b, notes) = match fileio::svg_art_page_bounds(&doc, false).filter(has_area) {
            Some(drawn) if CanvasKind::Infinite.contains_rect(drawn) => (drawn, vec![]),
            Some(drawn) if whole.union(drawn) != whole => (visual, vec![CUT_TO_VISUAL_BOUNDS.to_string()]),
            _ => (visual, vec![]),
        };
        Ok(Some((fileio::with_single_artboard(doc, b, "Clipboard"), b, notes)))
    }

    /// A PNG of the objects at `scale` pixels per point → (bytes, width, height, the warnings
    /// [`fileio::encode_with_warnings_and_base`] gives); `None` when there are none.
    pub fn png(&self, scale: f64) -> Result<Option<Png>> {
        self.as_copied(|| {
            let Some((doc, b, mut notes)) = self.cropped()? else { return Ok(None) };
            let (png, w, h, warnings) = png_of(&doc, self.copy_scope.links.base(), b, scale)?;
            notes.extend(warnings);
            Ok(Some((png, w, h, notes)))
        })
    }

    /// A PNG of the objects over `b` at `scale` pixels per point, as [`Self::png`], its colors
    /// converted through the active color spaces: those of the payload when it is a fallback in one.
    #[cfg(feature = "craft-objects")]
    pub(super) fn png_over(&self, b: Rect, scale: f64) -> Result<Png> {
        self.with_copy_scope(|| png_of(&fileio::with_single_artboard(self.shown_document(), b, "Clipboard"), self.copy_scope.links.base(), b, scale))
    }

    /// The PNG Copy offers, at [`png_scale`], with the encoder's warnings. Brush art and effects can
    /// make the picture too large for one: then no bytes, and the note that says so.
    fn copy_png(&self) -> (Option<Vec<u8>>, Vec<String>) {
        self.as_copied(|| {
            let Ok(Some((doc, b, mut notes))) = self.cropped() else { return (None, vec![]) };
            let Some(scale) = png_scale(b) else { return (None, vec![TOO_LARGE_FOR_PNG.to_string()]) };
            match png_of(&doc, self.copy_scope.links.base(), b, scale) {
                Ok((png, _, _, warnings)) => {
                    notes.extend(warnings);
                    (Some(png), notes)
                }
                Err(e) => {
                    log::warn!("clipboard PNG: {e}");
                    (None, vec![])
                }
            }
        })
    }

    /// A one-page PDF of the objects (without the native document inside) → (bytes, the encoder's
    /// warnings); `None` when there are none.
    pub fn pdf(&self) -> Result<Option<(Vec<u8>, Vec<String>)>> {
        self.encoded("pdf", &json!({ "preserveEditing": false }))
    }

    /// The objects over the box of their pictures ([`Self::cropped`]) as a `format` file with options
    /// `p` → (bytes, the notes); `None` when there are none.
    fn encoded(&self, format: &str, p: &Value) -> Result<Option<(Vec<u8>, Vec<String>)>> {
        self.as_copied(|| {
            let Some((doc, _, mut notes)) = self.cropped()? else { return Ok(None) };
            let base = self.copy_scope.links.base();
            let (bytes, warnings) = fileio::encode_with_warnings_and_base(&doc, format, p, base)?;
            notes.extend(warnings);
            Ok(Some((bytes, notes)))
        })
    }

    /// An enhanced metafile (EMF) of the objects, its frame the box of what they draw, with the
    /// encoder's warnings; `None` when there are none.
    pub fn emf(&self) -> Result<Option<vectorcraft_metafile::Output>> {
        self.as_copied(|| {
            let Some((doc, _, mut warnings)) = self.cropped()? else { return Ok(None) };
            let base = self.copy_scope.links.base();
            let made = fileio::encode_all_with_base(&doc, "emf", &json!({}), base)?;
            warnings.extend(made.notes());
            let changes_look = made.metafile_changes_look;
            Ok(made.files.into_iter().next().map(|(_, bytes)| vectorcraft_metafile::Output { bytes, warnings, changes_look }))
        })
    }

    fn has_legacy_paths(&self) -> bool {
        self.artboards.is_empty() && vectorcraft_eps::can_copy_legacy_paths(&self.nodes, &self.swatches)
    }

    /// Path coordinates are already points. Give even a horizontal or vertical
    /// unpainted path a non-empty artboard without changing its scale.
    fn legacy_paths(&self) -> Option<Vec<u8>> {
        if !self.has_legacy_paths() || self.check_document_masks().is_err() {
            return None;
        }
        let mut b = self.bounds()?;
        b.x1 = b.x1.max(b.x0 + 1.0);
        b.y1 = b.y1.max(b.y0 + 1.0);
        // Use the exact swatches checked above. A new document's default swatch
        // with the same name must not hide a copied spot ink.
        let mut doc = fileio::with_single_artboard(self.own_document(), b, "Clipboard");
        doc.spot_use_lab = self.source_settings.spot_use_lab;
        let made = self.as_copied(|| vectorcraft_eps::export_legacy_ai(&doc, &Default::default()));
        made.inspect_err(|e| log::warn!("clipboard paths: {e}")).ok()?.into_clipboard_paths()
    }

    /// Bytes of the encoded images the objects show (what their SVG embeds as base64).
    fn image_bytes(&self) -> usize {
        self.images.values().fold(0usize, |sum, b| sum.saturating_add(b.bytes.len()))
    }

    /// The MIME types of [`Self::flavours`], without making them, the text last. The EMF is before
    /// the PNG; once it is made, [`put_metafile_after_picture`] moves it when it changes how the art
    /// looks. The app asks for the types on the UI thread, so the art is measured by its visual
    /// bounds, without its brush art and effects: a PNG that those make too large is listed here and
    /// left out when it is made ([`Self::flavour_data`]). Objects that share too large an opacity mask
    /// ([`Self::check_document_masks`]) offer only the text of type.
    pub fn flavour_types(&self, svg: bool, pdf: bool, emf: bool) -> Vec<&'static str> {
        if !self.has_art() {
            return vec![];
        }
        let type_only = self.nodes.iter().all(type_only);
        if self.check_document_masks().is_err() {
            return if type_only { vec![TEXT] } else { vec![] };
        }
        let text = (svg && self.image_bytes() <= COPY_TEXT_IMAGE_BYTES) || type_only;
        // Art without an area (a lone guide-like line) has no page or picture.
        let bounds = self.bounds();
        let area = bounds.is_some_and(|b| b.width() > 0.0 && b.height() > 0.0);
        let paths = emf && bounds.is_some() && self.has_legacy_paths();
        [(SVG, svg), (PDF, pdf && area), (AICB, paths), (EMF, emf && area), (PNG, area && self.png_scale().is_some()), (TEXT, text)]
            .into_iter()
            .filter_map(|(m, on)| on.then_some(m))
            .collect()
    }

    /// [`png_scale`] of the objects by their visual bounds.
    fn png_scale(&self) -> Option<f64> {
        self.bounds().map_or(Some(1.0), png_scale)
    }

    /// What Copy offers other apps, best first, with Include SVG Code (`svg`), On Copy: PDF (`pdf`)
    /// and the Windows formats (legacy paths and enhanced metafile, `emf`) as given (see
    /// `clipboard.flavours`). A [`Flavour`] that can't be made (art too large to render) is left
    /// out; the PNG is scaled down to at most [`COPY_PNG_SIDE`] pixels a side, and left out when
    /// even [`MIN_COPY_PNG_SCALE`] can't bring it that small.
    pub fn flavours(&self, svg: bool, pdf: bool, emf: bool) -> Vec<Flavour> {
        self.flavours_with_warnings(svg, pdf, emf).0
    }

    /// [`Self::flavours`], with the warnings of the SVG, PDF, EMF and PNG encoders, each once (an
    /// image that couldn't be decoded, type in the fallback font).
    pub fn flavours_with_warnings(&self, svg: bool, pdf: bool, emf: bool) -> (Vec<Flavour>, Vec<String>) {
        let types = self.flavour_types(svg, pdf, emf);
        let svg = types.contains(&SVG).then(|| self.copy_svg()).flatten();
        let mut out = vec![];
        let mut warnings: Vec<String> = self.copy_note().into_iter().collect();
        let mut changes_look = false;
        for mime in types {
            let made = self.flavour_data(mime, || svg.clone());
            changes_look |= made.changes_look;
            for w in made.notes {
                if !warnings.contains(&w) {
                    warnings.push(w);
                }
            }
            out.extend(made.data.map(|data| Flavour { mime, data }));
        }
        if changes_look {
            put_metafile_after_picture(&mut out, |f| f.mime);
        }
        (out, warnings)
    }

    /// What a Copy of these objects notes before any flavour is made: [`Self::mask_note`], or that the
    /// art is too large for its PNG, by its visual bounds.
    pub fn copy_note(&self) -> Option<String> {
        self.mask_note().or_else(|| (!self.is_empty() && self.png_scale().is_none()).then(|| TOO_LARGE_FOR_PNG.to_string()))
    }

    /// The note of a Copy that makes no formats of its art, because each would copy the opacity masks
    /// the objects share into too many objects ([`Self::check_document_masks`]). `None` for other copies.
    pub fn mask_note(&self) -> Option<String> {
        self.check_document_masks().is_err().then(|| TOO_MANY_MASK_COPIES.to_string())
    }

    /// One of [`Self::flavour_types`], made; without data when it can't be made (art too large to
    /// render, which the PNG's notes say). `svg` makes the SVG markup ([`Self::copy_svg`]), which the
    /// SVG and, for art other than type, the text are. Markup with more than [`COPY_TEXT_IMAGE_BYTES`]
    /// of images makes no text: [`Self::flavour_types`] counts the images the clipboard holds, and the
    /// markup also holds those of the effects drawn as pixels, and linked files read again.
    pub fn flavour_data(&self, mime: &str, svg: impl FnOnce() -> Option<Svg>) -> MadeFlavour {
        let split = |made: Option<(Vec<u8>, Vec<String>)>| {
            made.map_or_else(MadeFlavour::default, |(bytes, notes)| MadeFlavour { data: Some(bytes), notes, changes_look: false })
        };
        let text = |made: Option<Svg>| split(made.map(|(text, notes)| (text.into_bytes(), notes)));
        match mime {
            TEXT => text(self.plain_text().map(|text| (text, vec![])).or_else(|| svg().filter(|(svg, _)| goes_as_text(svg)))),
            SVG => text(svg()),
            AICB => MadeFlavour { data: self.legacy_paths(), ..MadeFlavour::default() },
            PDF => split(self.pdf().inspect_err(|e| log::warn!("clipboard PDF: {e}")).ok().flatten()),
            EMF => self.emf().inspect_err(|e| log::warn!("clipboard EMF: {e}")).ok().flatten().map_or_else(MadeFlavour::default, |emf| MadeFlavour {
                data: Some(emf.bytes),
                notes: emf.warnings,
                changes_look: emf.changes_look,
            }),
            _ => {
                let (data, notes) = self.copy_png();
                MadeFlavour { data, notes, changes_look: false }
            }
        }
    }
}

impl Session {
    /// The copied type objects' text, one object per line (`None` unless the clipboard holds type
    /// only).
    pub fn clipboard_text(&self) -> Option<String> {
        self.clipboard.text()
    }

    /// A PNG of the copied objects at `scale` pixels per point → (bytes, width, height, the
    /// encoder's warnings); `None` when the clipboard is empty.
    pub fn clipboard_png(&self, scale: f64) -> Result<Option<Png>> {
        self.clipboard.png(scale)
    }

    /// A one-page PDF of the copied objects (without the native document inside) → (bytes, the
    /// encoder's warnings); `None` when the clipboard is empty.
    pub fn clipboard_pdf(&self) -> Result<Option<(Vec<u8>, Vec<String>)>> {
        self.clipboard.pdf()
    }

    /// The MIME types of [`Self::clipboard_flavours`], in its order. Only the EMF is made, when one
    /// is offered beside a PNG, as its place depends on whether it shows the art as it looks, and the
    /// SVG markup, when it is offered as text, as its images can be too large for that.
    pub fn clipboard_flavour_types(&self) -> Vec<&'static str> {
        let mut types = self.clipboard.flavour_types(self.clipboard_svg_offered(), self.prefs.copy_as_pdf, self.clipboard_metafile);
        if types.contains(&EMF) && types.contains(&PNG) && self.clipboard.flavour_data(EMF, || None).changes_look {
            put_metafile_after_picture(&mut types, |mime| mime);
        }
        if types.contains(&TEXT) && self.clipboard.text().is_none() && self.clipboard.svg().is_some_and(|svg| !goes_as_text(&svg)) {
            types.retain(|mime| *mime != TEXT);
        }
        types
    }

    /// What Copy offers other apps, best first (see `clipboard.flavours`): [`Clipboard::flavours`]
    /// by the Clipboard Handling preferences and [`Self::clipboard_metafile`], without the SVG (and
    /// the SVG markup as text) that [`Self::clipboard_svg_refused`] withholds from the caller asking
    /// now.
    pub fn clipboard_flavours(&self) -> Vec<Flavour> {
        self.clipboard.flavours(self.clipboard_svg_offered(), self.prefs.copy_as_pdf, self.clipboard_metafile)
    }

    /// Does Copy offer the SVG: Include SVG Code is on and the SVG is not withheld from the caller
    /// asking now.
    fn clipboard_svg_offered(&self) -> bool {
        self.prefs.copy_as_svg && !self.clipboard_svg_refused()
    }

    /// After a Copy or Cut has filled the clipboard: counts it in [`Session::copies`] when it put
    /// something there, and marks the clipboard as holding a copy ([`Session::clipboard_copied`]).
    pub(crate) fn note_copy(&mut self) {
        let filled = !self.clipboard.is_empty();
        if filled {
            self.copies = self.copies.wrapping_add(1);
        }
        self.clipboard_copied = filled;
    }

    /// Replace the clipboard with `clip` as it is: a copy pasted from the system clipboard (this
    /// process's own, another VectorCraft process's or another Craft app's), which pastes as a
    /// copy made here does.
    pub fn adopt_copy(&mut self, clip: Clipboard) {
        self.clipboard = clip;
        self.clipboard_copied = false;
    }

    /// Replace the clipboard with `clip`, centred on `p`'s `center` (default: the first
    /// artboard's centre), under a new [`Clipboard::import`] → the number of objects. Pattern tiles
    /// and unlinked opacity masks move with the objects, here and when they are pasted. A `center`
    /// that is not a point is an error of `cmd`, and the clipboard stays as it is.
    pub(super) fn load_clipboard(&mut self, mut clip: Clipboard, p: &Value, cmd: &str) -> Result<usize> {
        clip.foreign = true;
        let center = match optional_point(p, "center", cmd)? {
            Some(c) => c,
            None => self.doc()?.doc.artboards.first().map(|a| a.rect.center()).unwrap_or_default(),
        };
        if let Some(b) = clip.bounds() {
            let xf = Affine::translate(center - b.center());
            let mut masks = vectorcraft_doc::TransformedMasks::default();
            for n in &mut clip.nodes {
                vectorcraft_doc::pattern::place_art_with(n, xf, vectorcraft_doc::Scaling { patterns: true, ..Default::default() }, &mut masks);
            }
        }
        let count = clip.nodes.len();
        clip.import = ImportStamp::next();
        self.clipboard = clip;
        self.clipboard_copied = false;
        Ok(count)
    }
}

/// The bytes of `p`'s `dataBase64`.
fn data_param(p: &Value, cmd: &str) -> Result<Vec<u8>> {
    let b64 = str_param(p, "dataBase64").ok_or_else(|| bad(cmd, "give dataBase64"))?;
    vectorcraft_format::base64_decode(b64).ok_or_else(|| bad(cmd, "bad base64"))
}

fn export_png(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "clipboard.exportPng";
    let scale = recorded_number_or(p, "scale", 1.0, C)?;
    if !(scale > 0.0 && scale <= 64.0) {
        return Err(bad(C, "scale must be a number above 0, at most 64"));
    }
    Ok(match s.clipboard_png(scale)? {
        Some((png, w, h, warnings)) => {
            json!({ "dataBase64": vectorcraft_format::base64_encode(&png), "width": w, "height": h, "warnings": warnings })
        }
        None => json!({ "dataBase64": null }),
    })
}

fn export_pdf(s: &mut Session, _: &Value) -> Result<Value> {
    Ok(match s.clipboard_pdf()? {
        Some((pdf, warnings)) => json!({ "dataBase64": vectorcraft_format::base64_encode(&pdf), "warnings": warnings }),
        None => json!({ "dataBase64": null }),
    })
}

fn export_text(s: &mut Session, _: &Value) -> Result<Value> {
    Ok(json!({ "text": s.clipboard_text() }))
}

fn flavours(s: &mut Session, _: &Value) -> Result<Value> {
    Ok(json!({ "flavours": s.clipboard_flavour_types() }))
}

/// A bitmap read as `clipboard.importImage` reads its `dataBase64` ([`read_image`]), for
/// [`Session::import_image_read`]. With the file's own image when it was read from bytes, which may
/// embed a color profile.
pub struct ImageRead(fileio::RasterImage, Option<Arc<ImportedImage>>);

impl ImageRead {
    /// The file's own image, when it was read from bytes.
    pub fn imported(&self) -> Option<&Arc<ImportedImage>> {
        self.1.as_ref()
    }

    /// Has `bytes` in place of those kept to decode the bitmap again.
    #[cfg(test)]
    pub(crate) fn keep_bytes(&mut self, bytes: Option<Vec<u8>>) {
        if let Some(imported) = self.1.as_mut().and_then(Arc::get_mut) {
            imported.bytes = bytes;
        }
    }
}

/// A bitmap another app copied, as its file has it, and the images made of it: a paste into a
/// document with other color settings makes the image again ([`Clipboard::with_policies_of`]).
pub struct ImportedImage {
    image: fileio::RasterImage,
    /// The bitmap's bytes, when inks became RGB as `image` was decoded, to decode it again in other
    /// color settings. `None` for other bitmaps, and when there wasn't the memory to keep them.
    bytes: Option<Vec<u8>>,
    /// The image `clipboard.importImage` put on the clipboard.
    read: Arc<TakenImage>,
    /// The image made last for a paste into a document with other color settings.
    latest: Mutex<Option<Arc<TakenImage>>>,
}

/// The image of a bitmap as Color Settings' policies take it into a document.
struct TakenImage {
    policies: fileio::ImagePolicies,
    key: String,
    blob: ImageBlob,
    /// The image object shows a CMYK image's inks through the profile the image embeds
    /// ([`fileio::RasterImage::embedded_profile`]).
    own_profile: bool,
    /// What the image leaves out or the policies warn of.
    warnings: Vec<String>,
    /// The colors inks of the image have. `None` when none became RGB.
    inks: Option<fileio::InkColors>,
}

impl TakenImage {
    /// Whether the image comes into a document as `policies` take it.
    fn follows(&self, policies: &fileio::ImagePolicies) -> bool {
        !self.policies.differ_from(policies) && self.inks.as_ref().is_none_or(|inks| inks.follows(policies.color_settings()))
    }
}

/// What makes the image of a paste ahead of it ([`ImportedImage::work`]).
pub type ImageWork = Box<dyn FnOnce() -> Result<()> + Send>;

impl ImportedImage {
    /// What makes the image a paste into `d` brings, to run on any thread ahead of that paste, which
    /// then finds it made. `None` when it is made already, and when it is the file's own.
    pub fn work(self: &Arc<Self>, d: &Document) -> Option<ImageWork> {
        let policies = fileio::ImagePolicies::of(d);
        if self.made(&policies).is_some() || !(self.inks_changed(&policies) || policies.rewrites(&self.image.blob)) {
            return None;
        }
        let imported = self.clone();
        Some(Box::new(move || imported.taken(policies).map(drop)))
    }

    /// The image as `policies` take it, when it is made already.
    fn made(&self, policies: &fileio::ImagePolicies) -> Option<Arc<TakenImage>> {
        let latest = self.latest.lock().unwrap_or_else(|e| e.into_inner()).clone();
        [Some(&self.read), latest.as_ref()].into_iter().flatten().find(|t| t.follows(policies)).cloned()
    }

    /// Whether inks that became RGB as the bitmap was first decoded would become other colors in the
    /// color settings of `policies`.
    fn inks_changed(&self, policies: &fileio::ImagePolicies) -> bool {
        self.read.inks.as_ref().is_some_and(|inks| inks.changed(policies.color_settings()))
    }

    /// The bitmap as its file has it, decoded again when its inks become other colors in the color
    /// settings of `policies`, with the colors of its inks. When it can't be decoded again, such as for
    /// lack of memory, it keeps the colors it was read with ([`fileio::InkColors::kept`]). An error when
    /// the work is canceled.
    fn decoded(&self, policies: &fileio::ImagePolicies) -> Result<(fileio::RasterImage, Option<fileio::InkColors>)> {
        let now = policies.color_settings();
        if self.inks_changed(policies)
            && let Some(bytes) = &self.bytes
        {
            let (again, inks) = fileio::with_ink_colors(now, || fileio::raster_image(bytes));
            crate::cancel::check()?;
            if let Ok(image) = again {
                return Ok((image, inks));
            }
        }
        Ok((self.image.clone(), self.read.inks.clone().map(|inks| inks.kept(now))))
    }

    /// The image as `policies` take it. The pixels of one made here are kept for the first frame that
    /// draws them ([`links::keep_pixels`]). An error when the work is canceled.
    fn taken(&self, policies: fileio::ImagePolicies) -> Result<Arc<TakenImage>> {
        if let Some(made) = self.made(&policies) {
            return Ok(made);
        }
        let (image, inks) = self.decoded(&policies)?;
        let old_colors = inks.as_ref().and_then(fileio::InkColors::note);
        let (img, note) = policies.embedded(image)?;
        if img.key != self.image.key {
            links::keep_pixels(&img.blob);
        }
        let note = note.filter(|note| fileio::keep_policy_note(note, img.note.as_slice()));
        let warnings = img.note.into_iter().chain(old_colors).chain(note).collect();
        let own_profile = img.embedded_profile == Some(true);
        let taken = Arc::new(TakenImage { policies, key: img.key, blob: img.blob, own_profile, warnings, inks });
        *self.latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(taken.clone());
        Ok(taken)
    }
}

impl PartialEq for ImportedImage {
    /// The key names the image's bytes.
    fn eq(&self, other: &Self) -> bool {
        self.image.key == other.image.key
    }
}

impl std::fmt::Debug for ImportedImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImportedImage").field("image", &self.image.key).finish()
    }
}

/// Read `bytes` as `clipboard.importImage` reads its `dataBase64`, on any thread: the formats it
/// stores as PNG are decoded and encoded here, and Color Settings' policies apply through the color
/// settings of the document in front ([`fileio::ImagePolicies`]).
pub fn read_image(bytes: &[u8]) -> Result<ImageRead> {
    let policies = fileio::ImagePolicies::with(vectorcraft_color::cms::active());
    let (image, inks) = fileio::with_ink_colors(policies.color_settings(), || fileio::raster_image(bytes));
    let image = image.map_err(|e| match e {
        EngineError::Cancelled => e,
        e => bad("clipboard.importImage", e.to_string()),
    })?;
    let kept = inks.as_ref().and_then(|_| fileio::kept_bytes(bytes));
    let (mut img, note) = policies.embedded(image.clone())?;
    img.blob = links::readable_and_kept(img.blob, links::kept_unread(bytes), false).map_err(|e| bad("clipboard.importImage", e.to_string()))?;
    let note = note.filter(|note| fileio::keep_policy_note(note, image.note.as_slice()));
    let warnings = image.note.clone().into_iter().chain(note).collect();
    let own_profile = img.embedded_profile == Some(true);
    let read = Arc::new(TakenImage { policies, key: img.key.clone(), blob: img.blob.clone(), own_profile, warnings, inks });
    Ok(ImageRead(img, Some(Arc::new(ImportedImage { image, bytes: kept, read, latest: Mutex::default() }))))
}

impl Clipboard {
    /// The clipboard as a paste into `d` brings it, `None` when that is as it is: a bitmap another
    /// app copied ([`Self::imported`]) follows Color Settings' policies for `d`'s color settings.
    /// With what the image leaves out or could not be changed to.
    pub(crate) fn with_policies_of(&self, d: &Document) -> Result<(Option<Self>, Vec<String>)> {
        let Some(imported) = &self.imported else { return Ok((None, vec![])) };
        let taken = imported.taken(fileio::ImagePolicies::of(d))?;
        let warnings = taken.warnings.clone();
        let shown = |n: &Node| !matches!(n.kind, NodeKind::Image(_)) || n.extras().embedded_profile == taken.own_profile;
        if self.images.contains_key(&taken.key) && self.nodes.iter().all(shown) {
            return Ok((None, warnings));
        }
        let mut clip = self.clone();
        for n in &mut clip.nodes {
            if let NodeKind::Image(im) = &mut n.kind {
                im.key.clone_from(&taken.key);
                fileio::set_shown_profile(n, taken.own_profile);
            }
        }
        clip.images = [(taken.key.clone(), taken.blob.clone())].into();
        Ok((Some(clip), warnings))
    }
}

/// [`read_image`] for a bitmap another app put on the clipboard as decoded pixels, on any thread:
/// the pixels are encoded once as the PNG the document keeps, and kept as the decoded image the
/// renderers share, so neither this read nor the first frame that draws the image decodes them.
/// When the renderers' store refuses the pixels (over its budget, or no room beside the images
/// being drawn), they are dropped, and the renderers decode the PNG as they decode any other image,
/// under the same memory limits. An error when the image is empty or too large to draw.
pub fn read_pixels(img: image::RgbaImage) -> Result<ImageRead> {
    let img = image::DynamicImage::ImageRgba8(img);
    let read = fileio::pixels_png(&img).map_err(|e| bad("clipboard.importImage", e.to_string()))?;
    // Refused pixels are not held anywhere else, so the store's budget stays the only one.
    let _kept = vectorcraft_render::keep_decoded_image(&read.blob, img);
    Ok(ImageRead(read, None))
}

impl Session {
    /// `clipboard.importImage` with `p` (its `mime` and `center`) for an image [`read_image`] read
    /// (off the UI thread in the desktop app), which it loads instead of reading `dataBase64`.
    pub fn import_image_read(&mut self, read: ImageRead, p: &Value) -> Result<Value> {
        self.image_hand_off = Some(read);
        let r = self.execute("clipboard.importImage", p);
        self.image_hand_off = None;
        r
    }
}

fn import_image(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "clipboard.importImage";
    if let Some(m) = crate::cmd::recorded_text(p, "mime", C)?.filter(|m| !m.starts_with("image/") || *m == SVG) {
        return Err(bad(C, format!("`{m}` isn't a bitmap: use clipboard.importSvg, importPdf or importText")));
    }
    let ImageRead(img, imported) = match s.image_hand_off.take() {
        Some(read) => read,
        None => read_image(&data_param(p, C)?)?,
    };
    let (sx, sy) = pt_per_px(img.ppi);
    let (w, h) = (img.width, img.height);
    let image = ImageObject {
        key: img.key.clone(),
        width: w,
        height: h,
        xf: Affine::scale_non_uniform(sx, sy),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut node = Node::new(NodeId(1), NodeKind::Image(Box::new(image)));
    fileio::set_shown_profile(&mut node, img.embedded_profile == Some(true));
    let mut clip = Clipboard { nodes: vec![node], ..Default::default() };
    clip.images.insert(img.key, img.blob);
    let warnings = imported.as_ref().map(|i| i.read.warnings.clone()).unwrap_or_default();
    clip.imported = imported;
    let count = s.load_clipboard(clip, p, C)?;
    let mut out = json!({ "count": count, "width": w as f64 * sx, "height": h as f64 * sy, "pixelWidth": w, "pixelHeight": h });
    if !warnings.is_empty() {
        out["warnings"] = json!(warnings);
    }
    Ok(out)
}

fn import_text(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "clipboard.importText";
    let raw = str_param(p, "text").ok_or_else(|| bad(C, "give text"))?;
    if raw.len() > MAX_TEXT {
        return Err(bad(C, format!("the text is over {} MB", MAX_TEXT >> 20)));
    }
    let text = import_lines(raw);
    let text = text.as_str();
    if text.trim().is_empty() {
        return Err(bad(C, "the text is empty"));
    }
    let style = super::super::create::new_type_style(s, &Value::Null, C)?;
    let system_layout = s.doc()?.doc.setup.system_layout;
    let fonts = super::super::fonts::generation();
    let layout = |t: &mut TextObject| {
        t.system_layout = system_layout;
        crate::cmd::typecmd::refresh_bounds(t);
    };
    let table = match p.get("table").filter(|v| !v.is_null()) {
        None => true,
        Some(v) => v.as_bool().ok_or_else(|| bad(C, "table must be true or false"))?,
    };
    // Cells copied from a spreadsheet paste as a table of type over gridlines.
    if let Some(rows) = table.then(|| super::table::parse(text)).flatten() {
        let n = super::table::table(&rows, &style, layout);
        let clip = new_type_clip(s, n, fonts)?;
        let count = s.load_clipboard(clip, p, C)?;
        return Ok(json!({ "count": count, "rows": rows.len(), "columns": rows.first().map_or(0, Vec::len) }));
    }
    let mut t = TextObject::point(Point::ZERO, text, style);
    layout(&mut t);
    let n = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
    let clip = new_type_clip(s, n, fonts)?;
    let count = s.load_clipboard(clip, p, C)?;
    Ok(json!({ "count": count }))
}

/// `node`, new type measured in the fonts of count `fonts`, with the composite fonts of the
/// document in front that it is set in: it is measured in them again when the fonts change.
fn new_type_clip(s: &Session, node: Node, fonts: u64) -> Result<Clipboard> {
    let Clipboard { nodes, composite_fonts, .. } = Clipboard::gather(&s.doc()?.doc, vec![node]);
    let clip = Clipboard { nodes, composite_fonts, ..Default::default() };
    clip.type_measured.set(fonts);
    Ok(clip)
}

/// The objects of vector art another app copied, read by [`read_art`], for
/// [`Session::import_art_read`].
pub struct ArtRead {
    /// The command that loads them.
    cmd: &'static str,
    clip: Clipboard,
    warnings: Vec<String>,
    preview: bool,
}

impl ArtRead {
    /// Whether the art couldn't be read and the objects are the preview its EPS carries.
    pub fn is_preview(&self) -> bool {
        self.preview
    }

    /// Whether the objects are pictures only, clipped ones included, with no path or type to edit.
    pub fn is_picture(&self) -> bool {
        let (mut image, mut art) = (false, false);
        for node in &self.clip.nodes {
            node.walk(&mut |n| match &n.kind {
                NodeKind::Image(_) => image = true,
                NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Path { clipping: true, .. } => {}
                _ => art = true,
            });
        }
        image && !art
    }

    /// What the read noted.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Leaves the read's notes out of what the pastes of the art report, for a caller that shows
    /// them another way.
    pub fn keep_notes_out_of_pastes(&mut self) {
        self.clip.read_warnings.clear();
    }
}

/// Reads the bytes of one form of copied art.
type ArtReader = fn(&[u8]) -> Result<ArtRead>;

/// The command that loads art of type `mime` that Paste reads off its bytes ([`read_art`]):
/// FreeHand's own data ([`FREEHAND`]), [`EPS`], [`AICB`] or [`EMF`]. `None` for any other type.
pub fn art_command(mime: &str) -> Option<&'static str> {
    match mime {
        EPS | AICB => Some(IMPORT_EPS),
        EMF => Some(IMPORT_EMF),
        mime if FREEHAND.contains(&mime) => Some(IMPORT_FREEHAND),
        _ => None,
    }
}

/// Read `bytes`, copied art of type `mime`, as its command ([`art_command`]) reads its
/// `dataBase64`, on any thread. An error when it holds no objects or can't be read, with the text
/// the command gives. A reader that panics is the error the command gives for it
/// ([`EngineError::Internal`]).
pub fn read_art(mime: &str, bytes: &[u8]) -> Result<ArtRead> {
    let (cmd, read): (_, ArtReader) = match art_command(mime) {
        Some(IMPORT_EPS) => (IMPORT_EPS, read_eps),
        Some(IMPORT_EMF) => (IMPORT_EMF, read_emf),
        Some(IMPORT_FREEHAND) => (IMPORT_FREEHAND, read_freehand),
        _ => return Err(EngineError::Other(format!("`{mime}` isn't a type of art to read"))),
    };
    guarded(cmd, || read(bytes))
}

/// What `read` gives for command `cmd`, a panic of it as an error.
fn guarded(cmd: &str, read: impl FnOnce() -> Result<ArtRead>) -> Result<ArtRead> {
    crate::guard::catch_panic(read).unwrap_or_else(|msg| Err(EngineError::Internal { cmd: cmd.to_string(), msg }))
}

const IMPORT_EMF: &str = "clipboard.importEmf";
const IMPORT_EPS: &str = "clipboard.importEps";
const IMPORT_FREEHAND: &str = "clipboard.importFreeHand";

impl Session {
    /// The command of `read` with `p` (its `center`) for art [`read_art`] read (off the UI thread
    /// in the desktop app), which it loads instead of reading `dataBase64`.
    pub fn import_art_read(&mut self, read: ArtRead, p: &Value) -> Result<Value> {
        let cmd = read.cmd;
        self.art_hand_off = Some(read);
        let r = self.execute(cmd, p);
        self.art_hand_off = None;
        r
    }
}

/// Run `cmd`, which loads art: what [`Session::import_art_read`] handed over, else what `read`
/// makes of `p`'s `dataBase64`.
fn import_art(s: &mut Session, p: &Value, cmd: &str, read: ArtReader) -> Result<Value> {
    let art = match s.art_hand_off.take() {
        Some(art) => art,
        None => read(&data_param(p, cmd)?)?,
    };
    let count = s.load_clipboard(art.clip, p, cmd)?;
    let mut reply = json!({ "count": count, "warnings": art.warnings });
    if art.preview {
        reply["preview"] = json!(true);
    }
    Ok(reply)
}

/// The objects of the art `bytes`, read as the file `name` is opened, for command `cmd`.
fn read_picture(cmd: &'static str, name: &str, bytes: &[u8]) -> Result<ArtRead> {
    let fonts = super::super::fonts::generation();
    art_of(cmd, load_picture(cmd, name, bytes)?, fonts)
}

/// `bytes` read as the file `name` is opened, for command `cmd`. Its type is read in the installed
/// fonts: only the objects are pasted, without the names of fonts still to be looked up
/// ([`Document::unresolved_fonts`]).
fn load_picture(cmd: &str, name: &str, bytes: &[u8]) -> Result<fileio::Loaded> {
    let _fonts = vectorcraft_text::FontWait::current().waiting().enter();
    fileio::load(name, bytes).map_err(|e| match e {
        EngineError::Cancelled => e,
        e => bad(cmd, e.to_string()),
    })
}

/// The objects of the picture `loaded`, read when the fonts had count `fonts`, for command `cmd`.
fn art_of(cmd: &'static str, mut loaded: fileio::Loaded, fonts: u64) -> Result<ArtRead> {
    let clip = objects_of(&mut loaded, cmd, fonts)?;
    Ok(ArtRead { cmd, clip, warnings: loaded.warnings, preview: loaded.eps_preview })
}

/// Removes the paths of one anchor that paint nothing ([`shows_a_point`]) from `nodes`, and the
/// groups and layers that leaves with nothing to show: legacy `.ai` programs mark the center of
/// an ellipse with a filled one. Guides, clipping paths, the members of compound paths and those of
/// a group or layer with an appearance of its own, which can paint them, stay.
fn drop_center_marks(nodes: &mut Vec<Arc<Node>>) {
    nodes.retain_mut(|node| match &node.kind {
        NodeKind::Path { path, clipping: false, guide: false, .. } => {
            path.anchor_count() != 1 || shows_a_point(path.subpaths.iter().any(|s| s.closed), &node.appearance)
        }
        NodeKind::Group { .. } | NodeKind::Layer { .. } if node.appearance.items.is_empty() && node.appearance.effects.is_empty() => {
            let clip_at = node.clipping_path_index();
            let Some(children) = Arc::make_mut(node).children_mut().filter(|c| !c.is_empty()) else { return true };
            // The clipping path of a clip group stays, whatever it is, below or on top of the art left.
            let clipping = clip_at.map(|at| children.remove(at));
            let clipped = !children.is_empty();
            drop_center_marks(children);
            let emptied = clipped && children.is_empty();
            let clip_shows = clipping.as_ref().is_some_and(|c| !matches!(c.kind, NodeKind::Path { .. }) || c.appearance.paints_members());
            let at = if clip_at == Some(0) { 0 } else { children.len() };
            children.splice(at..at, clipping);
            !emptied || clip_shows
        }
        _ => true,
    });
}

/// Whether a path of one anchor, `closed` or open, can show with this appearance: the round or
/// projecting cap of a stroke draws a closed one as a dot, and an effect can paint either.
fn shows_a_point(closed: bool, appearance: &Appearance) -> bool {
    let dot = |s: &StrokeLayer| s.width > 0.0 && s.opacity > 0.0 && s.cap != LineCap::Butt;
    closed && appearance.painted_strokes().any(dot)
        || appearance.effects.iter().chain(appearance.items.iter().flat_map(AppearanceItem::effects)).any(|e| e.visible)
}

fn read_emf(bytes: &[u8]) -> Result<ArtRead> {
    if vectorcraft_metafile::sniff(bytes).is_none() {
        return Err(bad(IMPORT_EMF, "the data isn't an EMF or WMF picture"));
    }
    read_picture(IMPORT_EMF, "Clipboard.emf", bytes)
}

fn read_eps(bytes: &[u8]) -> Result<ArtRead> {
    // Programs whose header is only `%!` are read too, as they are when a `.ps` or `.eps` file opens.
    if !bytes.starts_with(b"%!") && !vectorcraft_pdf::is_postscript(bytes) {
        return Err(bad(IMPORT_EPS, "the data isn't an EPS or PostScript picture"));
    }
    let fonts = super::super::fonts::generation();
    let mut loaded = load_picture(IMPORT_EPS, "Clipboard.eps", bytes)?;
    // An EPS that carries VectorCraft's own document has no such marks: each point in it was drawn.
    if !loaded.restored {
        drop_center_marks(&mut loaded.doc.layers);
    }
    art_of(IMPORT_EPS, loaded, fonts)
}

fn read_freehand(bytes: &[u8]) -> Result<ArtRead> {
    // The format's name on the clipboard says which app wrote the data, not what form it has.
    if !vectorcraft_freehand::is_freehand(bytes) {
        return Err(bad(IMPORT_FREEHAND, "the data isn't a FreeHand drawing"));
    }
    let fonts = super::super::fonts::generation();
    let mut loaded = load_picture(IMPORT_FREEHAND, "Clipboard.fh11", bytes)?;
    // The clipboard has no folder to look for the files of linked images in.
    let mut linked = std::collections::BTreeSet::new();
    loaded.doc.visit_images(|_, image| linked.extend(image.link.as_ref().map(|link| link.name().to_string())));
    loaded
        .warnings
        .extend(linked.iter().map(|name| format!("linked image '{name}' shows a placeholder: relink it in the Links panel to show its file")));
    art_of(IMPORT_FREEHAND, loaded, fonts)
}

fn import_emf(s: &mut Session, p: &Value) -> Result<Value> {
    import_art(s, p, IMPORT_EMF, read_emf)
}

fn import_eps(s: &mut Session, p: &Value) -> Result<Value> {
    import_art(s, p, IMPORT_EPS, read_eps)
}

fn import_freehand(s: &mut Session, p: &Value) -> Result<Value> {
    import_art(s, p, IMPORT_FREEHAND, read_freehand)
}

fn import_cad(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "clipboard.importCad";
    let (is_it, name, not_it): (fn(&[u8]) -> bool, _, _) = match p.get("format").and_then(Value::as_str) {
        Some("dxf") => (vectorcraft_cad::is_dxf, "Clipboard.dxf", "the data isn't a DXF drawing"),
        Some("dwg") => (vectorcraft_cad::is_dwg, "Clipboard.dwg", "the data isn't a DWG drawing"),
        Some("hpgl") => (vectorcraft_cad::hpgl::is_named_hpgl, "Clipboard.plt", "the data isn't an HP-GL plot file"),
        _ => return Err(bad(C, "format must be dxf, dwg or hpgl")),
    };
    let bytes = data_param(p, C)?;
    // Data of another format is refused, not read as the format its name gives.
    if !is_it(&bytes) {
        return Err(bad(C, not_it));
    }
    let fonts = super::super::fonts::generation();
    let loaded = fileio::load(name, &bytes).map_err(|e| bad(C, e.to_string()))?;
    import_loaded(s, p, C, loaded, fonts)
}

/// Replace the clipboard with every object of `loaded` ([`objects_of`]), read when the fonts had
/// count `fonts`, for command `cmd`.
fn import_loaded(s: &mut Session, p: &Value, cmd: &str, mut loaded: fileio::Loaded, fonts: u64) -> Result<Value> {
    let clip = objects_of(&mut loaded, cmd, fonts)?;
    let count = s.load_clipboard(clip, p, cmd)?;
    Ok(json!({ "count": count, "warnings": loaded.warnings }))
}

/// Hides the objects directly in each hidden layer of `doc`, for the clipboard, which leaves the layers
/// out.
pub(super) fn hide_objects_of_hidden_layers(doc: &mut Document) {
    for layer in doc.layers.iter_mut().filter(|l| !l.visible) {
        for object in Arc::make_mut(layer).children_mut().into_iter().flatten() {
            Arc::make_mut(object).visible = false;
        }
    }
}

/// Every object of `loaded`, a file read as `document.open` reads it (command `cmd`) when the fonts
/// had count `fonts`. The layers and the perspective grid are left out: the objects of a layer with
/// a look of its own come in one group with that look ([`group_styled_layers`]), those of a hidden
/// layer hidden, and those on a plane of the grid on none.
fn objects_of(loaded: &mut fileio::Loaded, cmd: &str, fonts: u64) -> Result<Clipboard> {
    loaded.doc.drop_edit_modes();
    group_styled_layers(&mut loaded.doc, false, &mut loaded.warnings);
    for note in Clipboard::measure_read(&mut loaded.doc, fonts) {
        if !loaded.warnings.contains(&note) {
            loaded.warnings.push(note);
        }
    }
    hide_objects_of_hidden_layers(&mut loaded.doc);
    // The objects get new ids when they are pasted.
    loaded.warnings.extend(crate::cmd::typecmd::hidden_text_warning(&loaded.doc, loaded.doc.layers.iter().map(|l| &**l), false));
    let mut clip = Clipboard::from_document(&loaded.doc);
    leave_planes(&mut clip.nodes);
    if empty_import(&clip, &loaded.warnings) {
        if let Some(error) = nothing_left(cmd, &loaded.warnings) {
            return Err(error);
        }
        return Err(bad(cmd, "the picture has no objects"));
    }
    clip.read_warnings.clone_from(&loaded.warnings);
    Ok(clip)
}

fn import_pdf(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "clipboard.importPdf";
    // Each read below shares the file rather than copying it.
    let bytes = Arc::new(data_param(p, C)?);
    let page = match p.get("page") {
        None | Some(Value::Null) => 1,
        Some(v) => v.as_u64().filter(|n| (1..=100_000).contains(n)).ok_or_else(|| bad(C, "page must be a whole number from 1"))? as usize,
    };
    let editing = match p.get("editingData").filter(|v| !v.is_null()) {
        None => false,
        Some(v) => v.as_bool().ok_or_else(|| bad(C, "editingData must be true or false"))?,
    };
    let password = crate::cmd::recorded_text(p, "password", C)?.map(str::to_string);
    let opts = fileio::LoadOptions { password, ..Default::default() };
    let fonts = super::super::fonts::generation();
    vectorcraft_doc::cancel::check()?;
    let opened = vectorcraft_pdf::open_shared_pdf(&bytes, opts.password.as_deref());
    vectorcraft_doc::cancel::check()?;
    let load_editing = || fileio::load_shared_with_pdf("Clipboard.ai", &bytes, &opts, &opened);
    // A copied .ai file pastes every object of its editing data, as document.open reads the file.
    // When document.open would not use that copy, the file pastes its page, as a PDF does.
    if editing {
        match vectorcraft_doc::cancel::quiet(load_editing) {
            Ok(loaded) if loaded.editing_data || loaded.restored => return import_loaded(s, p, C, loaded, fonts),
            Err(EngineError::Cancelled) => return Err(EngineError::Cancelled),
            _ => {}
        }
    }
    let import_error = |e| match e {
        EngineError::Cancelled => e,
        _ => bad(C, e.to_string()),
    };
    let pdf = opened.as_ref().map_err(|e| match e {
        vectorcraft_pdf::PdfError::Cancelled => EngineError::Cancelled,
        _ => bad(C, e.to_string()),
    })?;
    let (mut doc, warnings) = match fileio::opened_page_document(&bytes, pdf, page - 1, &opts) {
        // For a .ai saved without PDF compatibility, the clipboard takes every object of its
        // editing data, as document.open reads it.
        Err(e) if fileio::is_placeholder(&e) => {
            let loaded = load_editing().map_err(import_error)?;
            return import_loaded(s, p, C, loaded, fonts);
        }
        read => read.map_err(import_error)?,
    };
    if editing {
        let picked = fileio::LoadOptions { pages: Some(page.to_string()), ..opts };
        fileio::recover_type_sizes(pdf, &picked, &mut doc).map_err(import_error)?;
    }
    doc.type_measured.set(fonts);
    doc.drop_edit_modes();
    let mut clip = Clipboard::from_document(&doc);
    if empty_import(&clip, &warnings) {
        return Err(nothing_left(C, &warnings).unwrap_or_else(|| bad(C, format!("page {page} of the PDF has no objects"))));
    }
    clip.read_warnings.clone_from(&warnings);
    let count = s.load_clipboard(clip, p, C)?;
    Ok(json!({ "count": count, "warnings": warnings }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The images of SVG markup count at their size as files, without base64 padding. The text of a
    /// label counts for nothing.
    #[test]
    fn embedded_images_count_at_their_size() {
        let image = |n| format!(r#"<image href="data:image/png;base64,{}"/>"#, vectorcraft_format::base64_encode(&vec![0; n]));
        let images = [1, 2, 3, 100].map(image).concat();
        assert_eq!(embedded_image_bytes(&images), 106);
        let label = vectorcraft_svg::xml_escape(r#"x="data:image/png;base64,AAAAAAAA""#);
        assert_eq!(embedded_image_bytes(&format!("<text>{label}</text>")), 0);
    }

    #[test]
    fn embedded_bytes_counts_only_image_payloads() {
        let svg = concat!(
            r#"<text>&lt;image href=&quot;data:image/png;base64,AAAA&quot;/&gt;</text>"#,
            r#"<image id=" href=&quot;data:image/png;base64,AAAA&quot;" href="https://example.com/image.png"/>"#,
            r#"<a xlink:href="data:image/png;base64,AAAA"/>"#,
            r#"<image href="data:image/png;base64,AAAA"/>"#,
            r#"<image xlink:href="data:image/png;base64,AAA="/>"#,
        );
        assert_eq!(embedded_image_bytes(svg), 5);

        // The images in SVG filters count too.
        let svg = r#"<filter id="f"><feImage result="a" xlink:href="data:image/png;base64,AAAA"/><feFlood/></filter><image href="data:image/png;base64,AAA="/>"#;
        assert_eq!(embedded_image_bytes(svg), 5);
        let svg = r#"<feImage xlink:href="data:image/png;base64,AA%2BA%2FAAA"/>"#;
        assert_eq!(embedded_image_bytes(svg), 6, "a percent escape is one character");

        let svg = format!(r#"<image xlink:href="data:image/png;base64,{}AA=="/>"#, "AAAA".repeat(COPY_TEXT_IMAGE_BYTES / 3));
        assert_eq!(embedded_image_bytes(&svg), COPY_TEXT_IMAGE_BYTES);
    }

    /// A reader that panics is its command's internal error, so a paste goes on to other formats.
    #[test]
    fn a_reader_that_panics_is_an_error() {
        let read = guarded(IMPORT_FREEHAND, || panic!("a reader's bug"));
        assert!(matches!(read, Err(EngineError::Internal { cmd, msg }) if cmd == IMPORT_FREEHAND && msg == "a reader's bug"));
        assert!(matches!(guarded(IMPORT_EPS, || Err(EngineError::Cancelled)), Err(EngineError::Cancelled)));
    }

    /// A sublayer is what it holds: a picture alone in one is a picture, and a path beside it is art.
    #[test]
    fn a_picture_in_a_sublayer_is_a_picture() {
        let read = |children| {
            let mut sublayer = Node::layer(NodeId(1), "Scan", vectorcraft_doc::LayerColor::Preset(0));
            sublayer.children_mut().unwrap().extend(children);
            ArtRead { cmd: IMPORT_EPS, clip: Clipboard { nodes: vec![sublayer], ..Clipboard::default() }, warnings: vec![], preview: false }
        };
        let image = || {
            let image = ImageObject {
                key: "scan".into(),
                width: 4,
                height: 2,
                xf: Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            Arc::new(Node::new(NodeId(2), NodeKind::Image(Box::new(image))))
        };
        let path = Arc::new(Node::path(NodeId(3), craft_geom::PathData::default(), Appearance::default()));
        assert!(read(vec![image()]).is_picture());
        assert!(!read(vec![image(), path]).is_picture());
        assert!(!read(vec![]).is_picture());
    }

    /// Only points that can't show are dropped: the round cap of a closed path, an effect, or an
    /// appearance of its group can paint one, and a clip group's first object is its clipping path.
    #[test]
    fn only_points_that_paint_nothing_are_dropped() {
        use craft_geom::{Anchor, PathData, SubPath};
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::Effect;

        let black = || Paint::solid(Color::BLACK);
        let point = |id, closed, appearance| -> Arc<Node> {
            let at = SubPath::new(vec![Anchor::corner(Point::new(5.0, 5.0))], closed);
            Node::path(NodeId(id), PathData::single(at), appearance).into()
        };
        let filled = || Appearance::basic(black(), Paint::None, 1.0);
        let stroked = |cap| {
            let mut a = Appearance::basic(Paint::None, black(), 8.0);
            a.stroke_mut().unwrap().cap = cap;
            a
        };
        let shadowed = |visible| {
            let mut a = filled();
            a.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({}), visible });
            a
        };
        let clip_group =
            |id, clip: Arc<Node>, art| -> Arc<Node> { Node::new(NodeId(id), NodeKind::Group { children: vec![clip, art], clip: true }).into() };
        let mut stroked_group = Node::group(NodeId(20), vec![point(21, false, filled())]);
        stroked_group.appearance = stroked(LineCap::Round).into();
        let mut nodes = vec![
            // Dropped: nothing draws them.
            point(1, true, filled()),
            point(2, false, shadowed(false)),
            point(3, false, stroked(LineCap::Round)),
            point(4, true, stroked(LineCap::Butt)),
            Node::group(NodeId(5), vec![point(6, false, filled())]).into(),
            clip_group(7, point(8, true, Appearance::default()), point(9, false, filled())),
            // Kept.
            point(10, true, stroked(LineCap::Round)),
            point(11, false, shadowed(true)),
            stroked_group.into(),
            clip_group(30, point(31, true, Appearance::default()), point(32, true, stroked(LineCap::Round))),
        ];
        drop_center_marks(&mut nodes);
        let mut left = vec![];
        for node in &nodes {
            node.walk(&mut |n| left.push(n.id.0));
        }
        assert_eq!(left, [10, 11, 20, 21, 30, 31, 32]);
    }
}
