//! `document.open`: every readable format into a new document.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use craft_geom::Affine;
use serde_json::{Value, json};
use vectorcraft_color::cms::Cms;
use vectorcraft_doc::source_icc::{InkSource, watch_inks, watch_inks_and_previews};
use vectorcraft_doc::text::MAX_FILE_FONTS;
use vectorcraft_doc::{CharStyle, Document, FileFont, FileFontFace, FileFonts, ImageBlob, ImageObject, Node, NodeId, NodeKind, TextObject, TextRun};
use vectorcraft_render::effects::pixel::LoadedTexture;
use vectorcraft_text::{FontDb, FontFace, FontWait, cased_chars, shaped_texts};

use super::super::fileinfo::imported_title;
use super::super::{Result, Session, bad, bool_or, clipboard, parse_range, str_param};
use super::imagepolicy::{ImageAnswer, ImageProfile};
use super::pdfimport::LoadOptions;
use super::{Format, ImagePolicies, SAVE_FORMATS, absolute_path, file_stamp, format, jxlread, psdread, read_file};
use crate::cmd::dimension;
use crate::cmd::links::Resolved;
use crate::{EngineError, Prefs};

/// A file read into a document, with its format and non-fatal import notes.
pub struct Loaded {
    pub(crate) visual_mismatch: bool,
    pub doc: Document,
    pub format: &'static Format,
    pub warnings: Vec<String>,
    /// The document is the native one the file carries (SVG or PDF saved with Preserve Editing).
    pub restored: bool,
    /// An older native file (the former `.drawcraft` name or format version): saving it again
    /// rewrites it in today's format.
    pub converted: bool,
    /// Only a stand-in picture of the file (an Affinity document whose native data couldn't be
    /// read): Open shows it with its warning; Place, templates and libraries refuse it.
    pub preview_only: bool,
    /// An EPS or PostScript `.ai` whose program couldn't be read: the document shows the preview
    /// the file carries. It opens and places all the same, with its warning.
    pub eps_preview: bool,
    /// A PDF, or a `.ai` or `.ait` that holds a PDF, read through the editor's own copy of its art
    /// that it carries (its layers), not from its PDF part alone.
    pub editing_data: bool,
    /// A PDF, `.ai` or `.ait` that carries the editor's own copy of its art or a VectorCraft
    /// document ([`super::carries_copy`]), whether it was read or not: its text follows `textAs`
    /// only, not `textAsDefault`.
    pub editor_copy: bool,
    /// What a PDF's text became: `textAs`, or `textAsDefault` where it applies
    /// ([`LoadOptions::text_as_for`]); other formats keep `textAs` as given. It is the choice the
    /// file was read with, which Revert reads it with again: a restored document keeps its type.
    pub text_as: vectorcraft_pdf::TextAs,
    /// Whether the native source declared a PDF; other formats carry no native save preference.
    pub native_pdf_compatible: Option<bool>,
    /// The native source carries a preview.
    pub native_has_preview: bool,
    /// The SVG root declares a physical size beside its native editing data.
    pub svg_physical_size: bool,
    /// A native EPS was explicitly saved with an editing copy for other applications.
    pub(crate) native_editable_eps: bool,
    /// [`RasterImage::icc_left_out`] of the image a raster image file opened as.
    pub(crate) icc_left_out: bool,
    /// What a raster image file says about its image's profile, which the profile question is about.
    pub(crate) image_profile: Option<ImageProfile>,
    /// The color settings that turned inks of a raster image file, or of a drawing's bitmaps, into RGB
    /// as it was decoded, which happens to an image whose inks can't be kept, such as one with
    /// transparency. A drawing's are noted only when it opens as a document of its own.
    pub(crate) inks: Option<InkSource>,
    /// A PSD or PSB file read as its merged image because its layers couldn't be read.
    pub(crate) layers_unread: bool,
    /// The placeholders SVG import made for linked images it didn't read, whose warnings
    /// [`Self::clear_resolved_link_warnings`] drops once their files are read.
    pub(crate) svg_placeholders: Vec<vectorcraft_svg::LinkPlaceholder>,
}

impl Loaded {
    /// The file with the grid of Preferences › Guides & Grid, unless it is a native document (also
    /// one that an SVG, PDF, `.ai` or EPS file carries, `restored`), which keeps the grid it was
    /// saved with.
    pub(crate) fn with_grid_prefs(mut self, prefs: &Prefs) -> Self {
        if !self.restored && !matches!(self.format.id, "vectorcraft" | "template") {
            self.doc.grid = prefs.grid();
        }
        self
    }

    /// The file in the units of Preferences › Units › General when it records none of its own: a
    /// PDF, an EPS or `.ai` without ruler units, a raster image, a metafile, an Affinity file or
    /// what an importer plug-in reads, as the reference app opens such files (#5820). A native
    /// document (also one that an SVG, PDF, `.ai` or EPS file carries, `restored`), an SVG (the
    /// units of its root's size, pixels when it gives none), a DXF or DWG drawing (also a DWG
    /// template; the unit it was read in) and a `.ai` or EPS with ruler units keep theirs. Only the
    /// units the document shows change, not its art.
    pub(crate) fn with_unit_prefs(mut self, prefs: &Prefs) -> Self {
        let records_units = self.restored
            || self.doc.units_from_file
            || matches!(self.format.id, "vectorcraft" | "template" | "svg" | "svgz" | "dxf")
            || super::reads_as_dwg(self.format.id);
        if !records_units {
            self.doc.units = crate::units::pref_unit(&prefs.units_general);
        }
        self
    }
}

/// An image ready to embed. CMYK images use JPEG or TIFF; other images use browser-readable formats.
#[derive(Clone)]
pub struct RasterImage {
    /// Content key for `Document::images` (identical files share one blob).
    pub key: String,
    pub blob: ImageBlob,
    pub width: u32,
    pub height: u32,
    /// The resolution the file declares (see [`super::ppi::resolution`]).
    pub ppi: Option<(f64, f64)>,
    /// The clipping path its file draws it through, in the image's pixel space, with its fill rule:
    /// a DCS file's (nonzero, [`crate::cmd::place::dcs`]), or a PSD or PSB file's (even-odd,
    /// [`psdread::clipping_path`]).
    pub clip: Option<(craft_geom::PathData, craft_geom::FillRule)>,
    /// What the image leaves out of its file, for Open, Place and the Links commands to warn of: a
    /// `.pcraft` document read as its reduced preview ([`super::pcraftread`]), or the ink plates of
    /// a Multichannel PSD or PSB file ([`psdread::MULTICHANNEL_NOTE`]).
    pub note: Option<String>,
    /// An image of RGB or CMYK samples whose file embeds an ICC profile that `blob`, written again
    /// from those samples, doesn't carry: it is damaged, or a profile of other colors
    /// ([`samples_png`], [`cmyk_written_again`]). `blob` has no profile then.
    pub icc_left_out: bool,
    /// What the object that shows the image gets as [`vectorcraft_doc::NodeExtras::embedded_profile`],
    /// as Color Settings' CMYK policy has it ([`ImagePolicies::choose_shown_profile`]). `None` when
    /// no policy was applied: an object that shows another image already keeps what it has.
    pub embedded_profile: Option<bool>,
}

/// The error of a `layerComp` that `document.open` can't apply.
const LAYER_COMP_ONLY: &str = "layerComp applies to a PSD or PSB file opened with its layers";

pub(super) fn err(e: impl std::fmt::Display) -> EngineError {
    EngineError::Other(e.to_string())
}

/// The last component of a path or file name.
pub fn file_name(name: &str) -> String {
    std::path::Path::new(name).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| name.to_string())
}

/// The readable format of a file: from its content (magic bytes) when that tells, else from the
/// extension of `name`.
pub fn detect(name: &str, bytes: &[u8]) -> Option<&'static Format> {
    detect_with(name, bytes, vectorcraft_freehand::has_drawing_structure)
}

/// While reading a prefix, a PICT frame cannot rule out a FreeHand drawing
/// whose dictionary or record list is still arriving.
pub(super) fn detect_prefix(name: &str, bytes: &[u8]) -> Option<&'static Format> {
    detect_with(name, bytes, vectorcraft_freehand::may_be_drawing)
}

fn detect_with(name: &str, bytes: &[u8], drawing: fn(&[u8]) -> bool) -> Option<&'static Format> {
    let by_name = super::formats::recognized_format(&super::extension(name));
    if vectorcraft_affinity::is_affinity(bytes) {
        return format("affinity");
    }
    if super::pcraftread::is_pcraft(bytes) {
        return format("pcraft");
    }
    if super::cdr::is_cdr(bytes) {
        // A template keeps its meaning from the extension.
        return by_name.filter(|f| f.id == "cdt").or_else(|| format("cdr"));
    }
    if super::cdr::is_cmx(bytes) {
        return format("cmx");
    }
    if vectorcraft_format::sniff(bytes) {
        // A template keeps its meaning from the extension, like .ait.
        return by_name.filter(|f| f.id == "template").or_else(|| format("vectorcraft"));
    }
    if vectorcraft_svg::is_svgz(bytes) {
        return format("svgz");
    }
    if vectorcraft_pdf::is_postscript(bytes) {
        // PostScript (.eps, .ps, and .ai saved without PDF compatibility) by any name; .ai, .ait
        // and .ps keep their meaning (a template, a PostScript file), read as PostScript all the
        // same.
        return by_name.filter(|f| matches!(f.id, "ai" | "ait" | "ps")).or_else(|| format("eps"));
    }
    if bytes.starts_with(b"%PDF") {
        // .ai and .ait files are PDF inside; the extension keeps the template meaning.
        return by_name.filter(|f| matches!(f.id, "ai" | "ait")).or_else(|| format("pdf"));
    }
    if vectorcraft_cad::is_dxf(bytes) {
        return format("dxf");
    }
    if vectorcraft_cad::is_dwg(bytes) {
        // A template keeps its meaning from the extension.
        return by_name.filter(|f| f.id == "dwt").or_else(|| format("dwg"));
    }
    if let Some(kind) = vectorcraft_metafile::sniff(bytes) {
        return format(kind.id());
    }
    if vectorcraft_metafile::is_cgm(bytes) {
        return format("cgm");
    }
    if psdread::is_psd(bytes) {
        return format(if psdread::is_psb(bytes) { "psb" } else { "psd" });
    }
    if super::pxrread::is_pxr(bytes) {
        return format("pxr");
    }
    if jxlread::is_jxl(bytes) {
        return format("jxl");
    }
    if super::jp2read::is_jpeg2000(bytes) {
        return format("jpeg2000");
    }
    if super::heifread::is_heif(bytes) {
        return format("heif");
    }
    if super::avifread::is_avif(bytes) {
        return format("avif");
    }
    if let Some(f) = craft_image_codecs::detect(bytes).and_then(image_format) {
        return Some(f);
    }
    // PICT application data can contain any signature. A FreeHand Data record
    // can itself hold a picture, so check the surrounding container first.
    if vectorcraft_metafile::is_pict(bytes) && !drawing(bytes) {
        return format("pict");
    }
    if clipboard::looks_like_svg(&String::from_utf8_lossy(&bytes[..bytes.len().min(4096)])) {
        return format("svg");
    }
    if vectorcraft_freehand::is_freehand(bytes) {
        return format("freehand");
    }
    // HP-GL has no signature: a file that starts with plotter instructions, named as one or with an
    // extension no other format (text, the formats VectorCraft names as unsupported, and the files
    // File › Open takes in other ways included) reads.
    let ext = super::extension(name);
    let other = by_name.is_some_and(|f| f.id != "hpgl")
        || super::TEXT_EXTS.contains(&ext.as_str())
        || super::unsupported(&ext).is_some()
        || super::opens_as_other(&ext);
    if !other && vectorcraft_cad::hpgl::is_hpgl(bytes) {
        return format("hpgl");
    }
    by_name
}

/// The readable raster format behind a craft-image-codecs format.
fn image_format(f: craft_image_codecs::Format) -> Option<&'static Format> {
    f.extensions().iter().find_map(|e| format(e)).filter(|f| f.read && f.raster)
}

/// The image's size and the bytes a pixel of it takes decoded, from its header
/// ([`vectorcraft_doc::decode::decoded_layout`]), for bytes in a format craft-image-codecs tells.
pub(super) fn header_layout(bytes: &[u8]) -> Option<(craft_image_codecs::Format, u32, u32, u64)> {
    let format = craft_image_codecs::detect(bytes)?;
    let (w, h, per_pixel) = vectorcraft_doc::decode::decoded_layout(bytes, format)?;
    Some((format, w, h, per_pixel))
}

/// Why a file carrying editing data (an SVG or PDF saved with Preserve Editing) opened as plain
/// artwork: it was changed in another app after it was saved.
pub const EDITING_STALE: &str = "this file was changed in another app after it was saved with its editing data: it opened as plain artwork";
/// Why a file carrying editing data opened as plain artwork: the data can't be read.
pub const EDITING_DAMAGED: &str = "this file's editing data can't be read: it opened as plain artwork";

/// Preserve Editing, for every format that carries the native document: that document when the
/// file around it is unchanged (`editing`: whether it is, and how to get the document's bytes) and
/// it reads, else `import()`'s document with a first warning saying why the editing data wasn't
/// used → (document, warnings, restored).
fn restore_or_import(
    editing: Option<(bool, impl FnOnce() -> Option<Vec<u8>>)>,
    import: impl FnOnce() -> Result<(Document, Vec<String>)>,
) -> Result<(Document, Vec<String>, bool)> {
    let mut fallback = None;
    if let Some((intact, bytes)) = editing {
        let native = if intact { bytes() } else { None };
        match native.and_then(|b| decode_native_file(&b).ok()) {
            Some((mut doc, _, mut warnings)) => {
                warnings.extend(vectorcraft_text::FontDb::global().bind_document_file_fonts(&mut doc));
                return Ok((doc, warnings, true));
            }
            None => fallback = Some(if intact { EDITING_DAMAGED } else { EDITING_STALE }),
        }
    }
    let read = import();
    vectorcraft_doc::cancel::check()?;
    let (doc, mut warnings) = read?;
    if let Some(why) = fallback {
        warnings.insert(0, why.to_string());
    }
    Ok((doc, warnings, false))
}

/// Decode a native file and install its colour profiles, preserving profile and depth warnings.
/// The caller must assemble any external resources and bind file fonts before layout.
pub(crate) fn decode_native_file(bytes: &[u8]) -> Result<(Document, vectorcraft_format::FileInfo, Vec<String>)> {
    let mut f = vectorcraft_format::load_file(bytes).map_err(err)?;
    let mut warnings = super::native::install_profiles(&mut f.doc, f.profiles);
    warnings.extend(f.depth_notes);
    Ok((f.doc, f.info, warnings))
}

/// Read a file of any readable format (`name`: its file name or path, for the extension and title;
/// a path's folder is where an SVG's relative image links are found).
pub fn load(name: &str, bytes: &[u8]) -> Result<Loaded> {
    load_with(name, bytes, &LoadOptions::default())
}

/// [`load`] for the document a library load command reads with its params `p`: their `path` finds
/// the files it links to (an SVG's images, a DXF or DWG drawing's external references). An image an
/// SVG links to is read up to [`crate::cmd::place::document::MAX_FILE`] bytes; a larger one is a
/// placeholder with a note.
pub(crate) fn load_library_document(name: &str, bytes: &[u8], p: &Value) -> Result<Loaded> {
    let opts = LoadOptions { path: p["path"].as_str().map(str::to_string), ..Default::default() };
    super::with_read_limit(crate::cmd::place::document::MAX_FILE, || load_with(name, bytes, &opts))
}

/// What reading a file's PDF part told of the CMYK profile its colours carry, which holds for the
/// document read from the editing data too.
struct PdfCmyk {
    profile: Option<String>,
    owners: vectorcraft_color::cms::ProfileOwners,
    /// Why the profile couldn't be taken.
    notes: Vec<String>,
}

impl PdfCmyk {
    fn of(doc: &Document, warnings: &[String]) -> Self {
        let notes = warnings.iter().filter(|w| vectorcraft_pdf::is_cmyk_profile_note(w)).cloned().collect();
        Self { profile: doc.color_profiles.cmyk.clone(), owners: doc.profile_owners.clone(), notes }
    }

    /// Give `doc`, unless it has a CMYK profile of its own, the profile, and `warnings` the notes.
    fn give(self, doc: &mut Document, warnings: &mut Vec<String>) {
        if doc.color_profiles.cmyk.is_some() {
            return;
        }
        (doc.color_profiles.cmyk, doc.profile_owners) = (self.profile, self.owners);
        for note in self.notes {
            if !warnings.contains(&note) {
                warnings.push(note);
            }
        }
    }
}

/// A PDF-compatible `.ai`, or a PDF saved with the editing data, read through the editor's own copy
/// of its art, which it carries: its layers and hidden objects as they were, and the art outside
/// its artboard (its PDF part has only what is on the artboards), as an EPS of the editor is read.
/// Anything else as it was. `unit`: the size in points of a unit of the PDF part's user space (its
/// first page's `UserUnit`) → (document, warnings, whether its layers were read). `layers`: the
/// editor's copy ([`editing_copy`]), as far as it was decoded and read.
fn through_editing_data(
    layers: Option<vectorcraft_eps::AiLayers>,
    opts: &LoadOptions,
    doc: Document,
    warnings: Vec<String>,
    unit: f64,
) -> Result<(Document, Vec<String>, bool, bool)> {
    let Some(layers) = layers else { return Ok((doc, warnings, false, false)) };
    let layers = if opts.explicit_crop_box { layers.with_pdf_crop_box() } else { layers };
    let outlined = opts.text_as == vectorcraft_pdf::TextAs::Outlines;
    let cmyk = PdfCmyk::of(&doc, &warnings);
    let (mut doc, mut warnings, read, visual_mismatch) =
        vectorcraft_eps::layered_ai_with_mismatch(layers, doc, warnings, outlined, opts.trust_editing_data, unit, opts.legacy_names)
            .map_err(|_| EngineError::Cancelled)?;
    // The layers weren't read (or couldn't be): the notes of reading the PDF part still hold.
    if !read {
        return Ok((doc, warnings, false, visual_mismatch));
    }
    cmyk.give(&mut doc, &mut warnings);
    // The layers' text objects hold type and the stroked paths around it, which can include stroked
    // glyphs the PDF part kept as outlines: without any such glyph in the document, the warnings on
    // outlines are dropped.
    if !vectorcraft_pdf::holds_outlines(&doc) {
        warnings.retain(|w| !vectorcraft_pdf::is_outlines_note(w));
    }
    // The layers hold the art that the PDF part leaves out or, in a PDF, that the import clipped
    // to the page.
    warnings.retain(|w| w != vectorcraft_pdf::OFF_ARTBOARD_NOTE && w != vectorcraft_pdf::PAST_PAGE_NOTE);
    Ok((doc, warnings, true, false))
}

/// A `.ai` saved without PDF compatibility (its PDF part is a placeholder page), `opened`, from the
/// editor's own copy of its art alone: `None` when the file has none (or the pages picked don't
/// name every page, or layers or the editing data are off), an error when it can't be read.
fn from_editing_data_alone(
    opened: &vectorcraft_pdf::Opened,
    opts: &LoadOptions,
    layers: Option<&vectorcraft_eps::AiLayers>,
) -> Option<Result<(Document, Vec<String>)>> {
    if !every_page(opened.page_count(), opts) || !opts.layers || !opts.editing_data {
        return None;
    }
    // A placeholder page's fonts aren't the art's.
    let decoded;
    let data = match layers {
        Some(layers) => layers.data(),
        None => {
            decoded = vectorcraft_eps::AiLayers::read_data(opened)?;
            &decoded
        }
    };
    Some(editing_copy_alone(data, opts, Default::default(), None))
}

/// [`from_editing_data_alone`] of `decoded`, the editor's copy already read and decoded, or why it
/// can't be decoded, with `widths`, the widths the file's PDF part gives the characters of its
/// fonts, which tell installed copies of a font apart, and any PDF fonts to use when fitting text.
/// A canceled read is [`EngineError::Cancelled`], not editing data that can't be read.
pub(super) fn editing_copy_alone(
    decoded: &std::result::Result<Vec<u8>, String>,
    opts: &LoadOptions,
    widths: vectorcraft_pdf::PageWidths,
    fonts: Option<&vectorcraft_eps::PageFonts>,
) -> Result<(Document, Vec<String>)> {
    let read =
        decoded.as_ref().map_err(Clone::clone).and_then(|data| vectorcraft_eps::ai_alone_decoded_with_fonts(data, opts.legacy_names, widths, fonts));
    vectorcraft_doc::cancel::check()?;
    read.map_err(|why| err(format!("this file was saved without PDF compatibility, and its editing data can't be read ({why})")))
}

/// Does a file opened with `opts` read the editor's own copy of its art: no pages picked, and
/// layers and the editing data on?
fn reads_editing_copy(opts: &LoadOptions) -> bool {
    opts.pages.is_none() && opts.layers && opts.editing_data
}

/// May a file opened with `opts` open from the editor's own copy of its art without its PDF part
/// being imported ([`vectorcraft_eps::ai_layers_alone`]): it reads the editor's copy, on the pages'
/// trim boxes by default, with its type as text?
fn reads_layers_alone(opts: &LoadOptions) -> bool {
    reads_editing_copy(opts)
        && !opts.explicit_crop_box
        && opts.crop == vectorcraft_pdf::CropTo::Crop
        && opts.text_as != vectorcraft_pdf::TextAs::Outlines
}

/// The editor's own copy of its art that `opened` carries, decoded ([`vectorcraft_eps::AiLayers::read_data`]), when `opts`
/// read it ([`reads_editing_copy`]).
fn editing_copy(opened: &vectorcraft_pdf::Opened, opts: &LoadOptions) -> Option<std::result::Result<Vec<u8>, String>> {
    reads_editing_copy(opts).then(|| vectorcraft_eps::AiLayers::read_data(opened)).flatten()
}

/// Refit the editing copy only when the PDF part supplied a subset its type can use.
pub(super) fn refit_ai_layers(
    doc: &Document,
    page: &Document,
    reread: impl FnOnce(&vectorcraft_eps::PageFonts) -> Option<(Document, Vec<String>)>,
) -> Option<(Document, Vec<String>)> {
    let fonts = vectorcraft_eps::PageFonts::of(page);
    if fonts.can_bind_to(doc) { reread(&fonts) } else { None }
}

/// A `.ai`, or a PDF saved with the editing data, whose PDF part can't be read (`e`, the import's
/// error) from the editor's own copy of its art alone, as a file saved without PDF compatibility
/// is read, its first note saying why. Else `e`: as it is when pages are picked, layers or the
/// editing data are off, or the file has no editing data, and followed by why when the file has
/// editing data that can't be read. Its type is outlines when `opts` asks.
pub(super) fn without_pdf_part(bytes: &[u8], opts: &LoadOptions, e: EngineError) -> Result<(Document, Vec<String>)> {
    vectorcraft_doc::cancel::check()?;
    if opts.pages.is_some() || !opts.layers || !opts.editing_data || matches!(e, EngineError::Cancelled) {
        return Err(e);
    }
    let read = vectorcraft_pdf::read_illustrator_data_without_pdf_part_with(bytes, opts.password.as_deref(), |private| {
        vectorcraft_eps::decode_ai_private(private)
    })
    .and_then(|private| {
        private.map(|p| p.data.and_then(|data| vectorcraft_eps::ai_alone_on_page_decoded(&data, p.trim, p.user_unit, opts.legacy_names))).transpose()
    });
    vectorcraft_doc::cancel::check()?;
    match read {
        Ok(Some((doc, warnings))) => {
            let notes =
                std::iter::once(format!("the PDF part couldn't be read ({e}): the file opened from its editing data")).chain(warnings).collect();
            Ok(outlined_if_asked(doc, notes, opts))
        }
        Ok(None) => Err(e),
        Err(why) => Err(err(format!("{e}; its editing data couldn't be read either ({why})"))),
    }
}

/// Is `w` a note on the PDF part as a page, which says nothing was skipped: that the art off the
/// artboards is in the editing data alone, or that art past the page was clipped to it?
fn is_page_note(w: &str) -> bool {
    w == vectorcraft_pdf::OFF_ARTBOARD_NOTE || w == vectorcraft_pdf::PAST_PAGE_NOTE
}

/// The document read from the editing data alone with its type as outlines when `opts` asks for
/// them (`textAs: outlines`): the page that would have them has none to give. Threaded type first
/// flows through its frames (the editing data gives a story in its first frame), and the outlined
/// frames leave their threads. Each outline group keeps its type's transparency, opacity mask and
/// effects. The type of opacity masks and of the definitions of symbols, graph designs, patterns and
/// brushes becomes outlines too. Type in a live clipping object that makes too many objects stays
/// type, with a warning, and so does type that would look different as outlines, such as the type of a
/// Repeat or a Blend.
pub(super) fn outlined_if_asked(mut doc: Document, warnings: Vec<String>, opts: &LoadOptions) -> (Document, Vec<String>) {
    if opts.text_as != vectorcraft_pdf::TextAs::Outlines {
        return (doc, warnings);
    }
    if !doc.text_threads.is_empty() {
        crate::cmd::threads::reflow(&Document::new(1.0, 1.0), &mut doc);
    }
    type_outlined(doc, warnings)
}

/// `doc` with its type as outlines, each frame of threaded type with the text it holds.
fn type_outlined(mut doc: Document, mut warnings: Vec<String>) -> (Document, Vec<String>) {
    let threaded = crate::cmd::threads::frames(&doc);
    let mut outliner = super::outlines::TypeOutliner::default();
    outliner.document(&mut doc);
    warnings.extend(outliner.warnings());
    crate::cmd::threads::leave_threads(&mut doc, &threaded);
    (doc, warnings)
}

/// Does `doc` hold no art: only layers, with nothing in them but ruler guides?
fn draws_nothing(doc: &Document) -> bool {
    let mut art = false;
    doc.walk(|n| art |= !n.is_layer() && !n.is_ruler_guide());
    !art
}

/// Is `e` the error of a file whose pages are only a placeholder
/// ([`vectorcraft_pdf::PdfError::PlaceholderOnly`])?
pub(crate) fn is_placeholder(e: &EngineError) -> bool {
    e.to_string() == vectorcraft_pdf::PdfError::PlaceholderOnly.to_string()
}

/// Do `opts` read every page of a PDF of `count` pages: no `pages`, or a range that names each one?
fn every_page(count: usize, opts: &LoadOptions) -> bool {
    let Some(range) = &opts.pages else { return true };
    parse_range(range, count).is_ok_and(|p| p.len() == count)
}

/// The intact native attachment of an editing-only AI envelope. Normal PDF exports with Preserve
/// Editing do not set a PDF compatibility preference in their attachments.
pub(super) fn editing_only_attachment(opened: &vectorcraft_pdf::Opened) -> Option<vectorcraft_pdf::Editing> {
    opened.editing().filter(|e| e.intact && vectorcraft_format::pdf_compatibility_preference(&e.data) == Some(false))
}

/// Imports use the first carried subset that covers the thread's text in a missing family and
/// style. Native files use a covering subset when every active binding for that family and style
/// names its key. A native frame whose text changes uses substitutes for missing families and
/// styles without a measuring subset. A frame whose text stays the same keeps its other active bindings.
/// A restored editing copy keeps its saved text and recomputes the frame properties that depend on
/// the rest of the thread.
pub(super) fn initialize_file_threads(doc: &mut Document, restored: bool, imported: bool) {
    if doc.text_threads.is_empty() {
        return;
    }
    let fonts = doc.composite_fonts.clone();
    let _fonts = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&fonts);
    if restored {
        crate::cmd::threads::keep_frame_sizes(doc);
        crate::cmd::threads::share_optical_margin(doc);
        crate::cmd::threads::share_orientation(doc);
        // A continued paragraph starts without the first-line indent or list marker.
        crate::cmd::threads::mark_continued(doc);
    } else {
        let source = if imported { ThreadSource::Import } else { ThreadSource::Native };
        reflow_in_file_fonts(&Document::new(1.0, 1.0), doc, source, |_, _, _| true);
    }
}

/// Which bindings of a thread's frames name the subsets its story is measured in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ThreadSource {
    /// Type read from another format: any subset that covers the story.
    Import,
    /// A native document: the active bindings, when they agree.
    Native,
    /// A document after an edit: the active bindings, when they agree and every frame with type in
    /// the family and style has one. Type set in a substitute, as edited text is, stays in it.
    Edit,
}

/// Reflow the threads of `doc` that changed since `before` ([`crate::cmd::threads::reflow`]),
/// using the native binding rules in [`initialize_file_threads`]. A frame whose text changes draws
/// in the measuring subsets and substitutes used to fit it. A frame that keeps its text keeps
/// its active bindings, including partial subsets. Unchanged threads keep their frames.
pub(crate) fn reflow_threads_keeping_file_fonts(before: &Document, doc: &mut Document) {
    // Reflow's rule for a changed thread, read before any frame is prepared.
    reflow_in_file_fonts(before, doc, ThreadSource::Native, |doc, thread, lost| lost || crate::cmd::threads::frames_changed(before, doc, thread));
}

/// Reflow the threads of `doc` that an edit of `before` changed, as every edit and live preview
/// ends. A story drawn in the fonts its file carries is measured in them and stays in them while its
/// text is the file's, also the text of a frame the edit deleted. Once the text of a frame is edited
/// or cleared, the thread's type in the fonts of that frame flows in the fonts it names or their
/// substitutes, and each frame whose text changes draws it in those; a frame that comes out with the
/// text it had keeps its fonts, and so does type in the other fonts the file carries. A story
/// restyled in characters its fonts lack flows in the substitute too ([`settle_measuring_fonts`]).
/// Each frame whose text object is unchanged by reflow keeps its shared node. A document whose
/// changed threads hold no such fonts takes [`crate::cmd::threads::reflow`] alone.
pub(crate) fn reflow_edited_threads(before: &Document, doc: &mut Document) {
    if !changed_threads_name_file_fonts(before, doc) {
        crate::cmd::threads::reflow(before, doc);
        return;
    }
    // Copied without the images, which the flow leaves as they are.
    let images = std::mem::take(&mut doc.images);
    let mut edited = doc.clone();
    doc.images = images;
    reflow_in_file_fonts(before, doc, ThreadSource::Edit, |doc, thread, lost| lost || crate::cmd::threads::frames_changed(before, doc, thread));

    // Write each frame that the flow changed into `edited`, whose other nodes stay shared. The threads
    // as `edited` lists them also hold a frame that the flow left alone in its thread.
    let threads = std::mem::take(&mut edited.text_threads);
    let mut changed = threads != doc.text_threads;
    let mut seen = HashSet::new();
    for &id in threads.iter().flatten().filter(|id| seen.insert(**id)) {
        let (Some(flowed), Some(was)) = (crate::cmd::threads::text_of(doc, id), crate::cmd::threads::text_of(&edited, id)) else { continue };
        if std::ptr::eq(flowed, was) || flowed == was {
            continue;
        }
        if let Some(NodeKind::Text(t)) = edited.node_mut(id).map(|n| &mut n.kind) {
            **t = flowed.clone();
            changed = true;
        }
    }
    if changed {
        // `doc` has the threads as the flow left them, and takes the layers with its frames. Reflow
        // changes text in place, so the node lookup paths still address the same IDs.
        doc.layers = edited.layers;
    } else {
        edited.text_threads = threads;
        edited.images = std::mem::take(&mut doc.images);
        *doc = edited;
    }
}

/// Does a thread of `doc` that [`crate::cmd::threads::reflow`] flows again since `before` have a
/// frame with fonts its file carried ([`FileFonts`])? Looks up each frame, without reading its text.
fn changed_threads_name_file_fonts(before: &Document, doc: &Document) -> bool {
    let names_fonts = |thread: &[NodeId]| {
        let mut parts = thread.iter().filter_map(|id| crate::cmd::threads::story_part(before, doc, *id));
        parts.any(|t| t.file_fonts.is_some())
    };
    if !doc.text_threads.iter().any(|thread| names_fonts(thread)) {
        return false;
    }
    let mut seen = HashSet::new();
    doc.text_threads.iter().any(|thread| {
        // Reflow drops a frame listed again.
        let kept = thread.iter().filter(|id| seen.insert(**id)).count();
        (kept != thread.len() || crate::cmd::threads::frames_changed(before, doc, thread)) && names_fonts(thread)
    })
}

/// Reflow the threads of `doc` that `flows` picks ([`carry_file_fonts_through_threads`]), each story
/// measured in the subsets chosen for it, and bind those to the frames they set type in. A frame
/// draws in at most [`MAX_FILE_FONTS`] of them: when one needs more, the threads flow again with at
/// most that many chosen for its thread, whose type in the rest is measured and drawn in the
/// substitute.
fn reflow_in_file_fonts(before: &Document, doc: &mut Document, source: ThreadSource, flows: impl Fn(&Document, &[NodeId], bool) -> bool) {
    let mut seen = HashSet::new();
    let many = doc.text_threads.iter().any(|thread| {
        let kept: Vec<_> = thread.iter().copied().filter(|id| seen.insert(*id)).collect();
        let lost = kept.len() != thread.len();
        if !flows(doc, &kept, lost) {
            return false;
        }
        let saved = kept.iter().filter_map(|id| crate::cmd::threads::story_part(before, doc, *id)?.file_fonts.as_deref());
        saved.flat_map(|s| s.fonts.iter().take(MAX_FILE_FONTS)).map(|f| (&f.family, &f.style)).collect::<HashSet<_>>().len() > MAX_FILE_FONTS
    });
    let original = many.then(|| doc.clone());
    let flow = |doc: &mut Document, full: &HashSet<NodeId>| {
        let (mut carried, named) = carry_file_fonts_through_threads(before, doc, source, full, &flows);
        crate::cmd::threads::reflow(named.as_ref().unwrap_or(before), doc);
        settle_measuring_fonts(doc, &mut carried);
        carried
    };
    let mut carried = flow(doc, &HashSet::new());
    if let Some(original) = original {
        let needs_more = |id: &NodeId| crate::cmd::threads::text_of(doc, *id).is_some_and(|t| measuring_fonts(t) > MAX_FILE_FONTS);
        let full: HashSet<_> = carried.iter().flat_map(|(frames, _)| frames).map(|f| f.id).filter(needs_more).collect();
        if !full.is_empty() {
            *doc = original;
            carried = flow(doc, &full);
        }
    }
    rebind_threaded_file_fonts(doc, carried, source);
}

/// Settle the measuring subsets of the threads `carried` for the type their frames hold after
/// reflow, and flow a thread again when they change. A paragraph that two frames share takes one
/// style as its thread flows: a run whose font that changes names no face, and one that it sets in
/// capitals needs other characters. Such runs name the subset of their family and style. A subset
/// that lacks a character of the type now set in it is given up for its thread, which takes the
/// substitute.
fn settle_measuring_fonts(doc: &mut Document, carried: &mut [ThreadFonts]) {
    // `doc` before the first thread is renamed. No frame is in two threads.
    let mut settled = None;
    for (frames, fonts) in carried {
        let texts: Vec<_> = frames.iter().filter_map(|f| crate::cmd::threads::text_of(doc, f.id)).collect();
        let mut unnamed = texts.iter().flat_map(|t| &t.runs).filter(|r| !r.text.is_empty() && r.style.file_font_id.is_none());
        let mut renamed = unnamed.any(|r| shared_face(fonts, &r.style).is_some());
        let chars = subset_chars_by_font(&texts);
        for f in fonts.iter_mut().filter(|f| f.measure.is_some()) {
            let name = (f.reference.family.as_str(), f.reference.style.as_str());
            if chars.get(&name).is_some_and(|chars| chars.iter().any(|&ch| !f.face.covers(ch))) {
                f.measure = None;
                renamed = true;
            }
        }
        if !renamed {
            continue;
        }
        settled.get_or_insert_with(|| doc.clone());
        for frame in frames.iter() {
            let Some(NodeKind::Text(t)) = doc.node_mut(frame.id).map(|n| &mut n.kind) else { continue };
            name_story_fonts(&mut t.runs, fonts);
            // A frame left alone is in no thread for the next reflow to join its runs.
            vectorcraft_text::edit::normalize(&mut t.runs);
        }
    }
    if let Some(settled) = settled {
        crate::cmd::threads::reflow(&settled, doc);
    }
}

/// Does a nonempty run, including an inline graphic, use this family and style?
fn uses_face(t: &TextObject, font: &FileFont) -> bool {
    t.runs.iter().any(|r| !r.text.is_empty() && r.style.font_family == font.family && r.style.font_style == font.style)
}

/// How many families and styles `t` sets type of in a measuring subset.
fn measuring_fonts(t: &TextObject) -> usize {
    let measured = t.runs.iter().filter(|r| !r.text.is_empty() && r.style.file_font_id.is_some());
    measured.map(|r| (&r.style.font_family, &r.style.font_style)).collect::<HashSet<_>>().len()
}

/// A font a file carries for type of a thread: the frames' reference to it, its face, whether the
/// family and style are installed, and the face ID if this subset is chosen for measurement.
pub(crate) struct ThreadFont {
    reference: FileFont,
    face: Arc<FontFace>,
    available: bool,
    measure: Option<u32>,
}

impl ThreadFont {
    /// Is type in character style `style` set in this font's family and style?
    fn matches(&self, style: &CharStyle) -> bool {
        self.reference.family == style.font_family && self.reference.style == style.font_style
    }

    /// Does the face cover the glyphs `t` needs in this font's family and style?
    fn covers(&self, t: &TextObject) -> bool {
        file_font_covers(&self.reference, &self.face, t)
    }
}

/// The characters a subset needs to cover: for All Caps and Small Caps type, the capitals it is drawn in.
/// Layout can take missing whitespace from a fallback face.
fn subset_chars<'a>(text: &'a str, st: &'a CharStyle) -> impl Iterator<Item = char> + 'a {
    cased_chars(text, st).filter(|ch| !ch.is_whitespace())
}

/// The characters a subset needs to cover ([`subset_chars`]) for the type of `texts` in each family
/// and style.
fn subset_chars_by_font<'a>(texts: &[&'a TextObject]) -> HashMap<(&'a str, &'a str), HashSet<char>> {
    let mut chars = HashMap::<_, HashSet<_>>::new();
    for &t in texts {
        for (st, text) in shaped_texts(&t.runs) {
            chars.entry((st.font_family.as_str(), st.font_style.as_str())).or_default().extend(subset_chars(&text, st));
        }
    }
    chars
}

/// Does `t` set type in `font`'s family and style, and does `face` cover the glyphs it needs?
fn file_font_covers(font: &FileFont, face: &FontFace, t: &TextObject) -> bool {
    let set_in = |st: &CharStyle| st.font_family == font.family && st.font_style == font.style;
    t.runs.iter().any(|r| !r.text.is_empty() && set_in(&r.style))
        && shaped_texts(&t.runs).iter().filter(|(st, _)| set_in(st)).all(|(st, text)| subset_chars(text, st).all(|ch| face.covers(ch)))
}

/// A thread frame with its text and active saved fonts before reflow, and all of a
/// frame with active saved fonts that the edit left alone.
struct ThreadFrame {
    id: NodeId,
    original_text: Option<String>,
    untouched: Option<TextObject>,
    active: Vec<FileFont>,
}

/// A thread's frames and the fonts its type is drawn in that the file carries.
type ThreadFonts = (Vec<ThreadFrame>, Vec<ThreadFont>);

/// The fonts `doc` carries that the type `texts` of a thread's frames is drawn in, each reference once,
/// in the frames' order. Two references can name the same face by different keys.
fn thread_file_fonts(doc: &Document, texts: &[&TextObject]) -> Vec<ThreadFont> {
    let db = FontDb::global();
    let mut seen = HashSet::new();
    let mut fonts = vec![];
    for &t in texts {
        for reference in t.file_fonts_in_use() {
            let Some(face) = doc.images.get(&reference.key).and_then(|blob| db.keep_file_font(blob)) else { continue };
            if seen.insert((&reference.family, &reference.style, &reference.key)) {
                let available = db.overrides_file_font(&reference.family, &reference.style);
                fonts.push(ThreadFont { reference: reference.clone(), face, available, measure: None });
            }
        }
    }
    fonts
}

/// Choose the first subset in frame order that covers all the characters of the thread's type
/// `texts` in each missing family and style. Except on import, the active saved bindings of the
/// frames with type in that family and style must agree; when they have none, those of the other
/// frames must. After an edit, each frame with such type must have one, and none is chosen for type
/// of `edited`, the frames whose text it changed as they were ([`edited_frames`]). At most `most`
/// are chosen.
fn choose_thread_measuring_fonts(texts: &[&TextObject], edited: &[&TextObject], fonts: &mut [ThreadFont], source: ThreadSource, most: usize) {
    let imported = source == ThreadSource::Import;
    let mut chars = subset_chars_by_font(texts);
    // The saved keys of frames with type in the family and style, then those of the other frames. A
    // stored None means frames named different keys for this family and style.
    let mut saved_keys = [HashMap::new(), HashMap::new()];
    // The families and styles an edited document sets type of in no saved binding. The metrics of the
    // face also place an inline graphic.
    let mut unbound = HashSet::new();
    for r in edited.iter().flat_map(|t| &t.runs).filter(|r| !r.text.is_empty()) {
        unbound.insert((r.style.font_family.as_str(), r.style.font_style.as_str()));
    }
    for &t in texts {
        let active: &[FileFont] = if imported { &[] } else { t.file_fonts_in_use() };
        for font in active {
            let key = Some(font.key.as_str());
            let agreed = saved_keys[usize::from(!uses_face(t, font))].entry((font.family.as_str(), font.style.as_str())).or_insert(key);
            if *agreed != key {
                *agreed = None;
            }
        }
        for r in &t.runs {
            let name = (r.style.font_family.as_str(), r.style.font_style.as_str());
            chars.entry(name).or_default();
            if source == ThreadSource::Edit && !r.text.is_empty() && !active.iter().any(|f| (f.family.as_str(), f.style.as_str()) == name) {
                unbound.insert(name);
            }
        }
    }
    let mut chosen = HashSet::new();
    for f in fonts.iter_mut().filter(|f| !f.available) {
        if chosen.len() >= most {
            break;
        }
        let name = (f.reference.family.as_str(), f.reference.style.as_str());
        if !chosen.contains(&name)
            && !unbound.contains(&name)
            && (imported || saved_keys.iter().find_map(|keys| keys.get(&name)).copied().flatten() == Some(f.reference.key.as_str()))
            && chars.get(&name).is_some_and(|chars| chars.iter().all(|&ch| f.face.covers(ch)))
        {
            chosen.insert(name);
            f.measure = Some(f.face.id());
        }
    }
}

/// The frames of `thread` whose text an edit changed or cleared, as `before` has them. None when the
/// story reads as it did: a command that puts the text a story has back pours it through the frames
/// from the first one.
fn edited_frames<'a>(before: &'a Document, doc: &Document, thread: &[NodeId]) -> Vec<&'a TextObject> {
    let mut edited = vec![];
    for id in thread {
        let (Some(old), Some(new)) = (crate::cmd::threads::text_of(before, *id), crate::cmd::threads::text_of(doc, *id)) else { continue };
        if !std::ptr::eq(old, new) && old.plain_text() != new.plain_text() {
            edited.push(old);
        }
    }
    if edited.is_empty() {
        return edited;
    }
    let was: String = thread.iter().filter_map(|id| crate::cmd::threads::text_of(before, *id)).map(TextObject::plain_text).collect();
    let is: String = thread.iter().filter_map(|id| crate::cmd::threads::story_part(before, doc, *id)).map(TextObject::plain_text).collect();
    if was == is { vec![] } else { edited }
}

/// While the story flows, name each chosen subset on the runs it measures. Clear all frame
/// bindings on import, and only the bindings for chosen families and styles on native reopen.
/// Record the native frames ([`ThreadFrame`]) so reflow can preserve active bindings.
/// Only threads for which `flows` returns `true` are prepared; it gets the thread's frames
/// listed there first and whether reflow drops a frame listed again. At most
/// [`MAX_FILE_FONTS`] subsets are chosen for a thread with a frame in `full`. The second value is a
/// copy of `before` with the chosen subsets named on deleted frames' runs, when a prepared thread
/// includes a deleted frame.
fn carry_file_fonts_through_threads(
    before: &Document,
    doc: &mut Document,
    source: ThreadSource,
    full: &HashSet<NodeId>,
    flows: impl Fn(&Document, &[NodeId], bool) -> bool,
) -> (Vec<ThreadFonts>, Option<Document>) {
    let imported = source == ThreadSource::Import;
    let mut out = vec![];
    let mut named = None;
    // Use reflow's first occurrence rule and frame filter for both measurement and rebinding.
    let mut seen = HashSet::new();
    for mut thread in doc.text_threads.clone() {
        let listed = thread.len();
        thread.retain(|id| seen.insert(*id));
        if !flows(doc, &thread, thread.len() != listed) {
            continue;
        }
        let texts: Vec<_> = thread.iter().filter_map(|id| crate::cmd::threads::story_part(before, doc, *id)).collect();
        let mut fonts = thread_file_fonts(doc, &texts);
        if fonts.is_empty() {
            continue;
        }
        let most = if thread.iter().any(|id| full.contains(id)) { MAX_FILE_FONTS } else { usize::MAX };
        let edited = if source == ThreadSource::Edit { edited_frames(before, doc, &thread) } else { vec![] };
        choose_thread_measuring_fonts(&texts, &edited, &mut fonts, source, most);
        if !imported {
            fonts.retain(|f| f.measure.is_some());
            if fonts.is_empty() {
                continue;
            }
        }
        name_deleted_frames(before, doc, &thread, &fonts, &mut named);
        let frames: Vec<_> = thread
            .into_iter()
            .filter_map(|id| {
                let t = crate::cmd::threads::text_of(doc, id)?;
                let active = if imported { vec![] } else { t.file_fonts_in_use().to_vec() };
                let untouched = crate::cmd::threads::text_of(before, id).is_some_and(|old| std::ptr::eq(old, t));
                let untouched = (untouched && !active.is_empty()).then(|| t.clone());
                Some(ThreadFrame { id, original_text: (!imported).then(|| t.plain_text()), untouched, active })
            })
            .collect();
        for frame in &frames {
            let Some(NodeKind::Text(t)) = doc.node_mut(frame.id).map(|n| &mut n.kind) else { continue };
            if imported {
                t.file_fonts = None;
            } else {
                drop_bindings_named_as(t, &fonts);
            }
            name_story_fonts(&mut t.runs, &fonts);
        }
        out.push((frames, fonts));
    }
    (out, named)
}

/// Name the measuring subsets on deleted frames' runs in a copy of `before` that shares untouched
/// frames with `before`.
fn name_deleted_frames(before: &Document, doc: &Document, thread: &[NodeId], fonts: &[ThreadFont], named: &mut Option<Document>) {
    for id in thread.iter().filter(|id| crate::cmd::threads::deleted_frame(before, doc, **id).is_some()) {
        let copy = named.get_or_insert_with(|| before.clone());
        let Some(NodeKind::Text(t)) = copy.node_mut(*id).map(|n| &mut n.kind) else { continue };
        name_story_fonts(&mut t.runs, fonts);
    }
}

/// After flow, clear the runs' temporary face IDs and bind the chosen subsets for the text each
/// frame now holds. Imports also bind fallbacks for installed faces. A native frame whose text is
/// unchanged keeps its other active references, also those to fonts it sets no type in; the fonts of
/// its runs come first within [`MAX_FILE_FONTS`]. Without a chosen subset, the remaining saved
/// bindings of a frame whose text changes keep their old hash. A frame that neither the edit nor the
/// flow changed ([`same_flowed_frame`]) is put back whole when a subset it is bound to was given up,
/// and after an edit also when its measuring faces are still bound.
fn rebind_threaded_file_fonts(doc: &mut Document, carried: Vec<ThreadFonts>, source: ThreadSource) {
    if carried.is_empty() {
        return;
    }
    let images = std::mem::take(&mut doc.images);
    for (frames, fonts) in carried {
        for frame in frames {
            let Some(NodeKind::Text(t)) = doc.node_mut(frame.id).map(|n| &mut n.kind) else { continue };
            if let Some(saved) = frame.untouched
                && ((source == ThreadSource::Edit && has_measuring_faces(&saved, &fonts, &frame.active))
                    || fonts.iter().any(|f| f.measure.is_none() && frame.active.iter().any(|font| font.key == f.reference.key)))
                && same_flowed_frame(&saved, t)
            {
                **t = saved;
                continue;
            }
            rebind_frame(t, &fonts, frame.original_text.as_deref(), &frame.active, &images, source);
        }
    }
    doc.images = images;
}

/// Is each measuring font of `fonts` that `active` names still bound to the frame `saved`?
fn has_measuring_faces(saved: &TextObject, fonts: &[ThreadFont], active: &[FileFont]) -> bool {
    fonts
        .iter()
        .filter(|f| f.measure.is_some() && active.iter().any(|font| font.key == f.reference.key))
        .all(|f| saved.file_fonts.as_deref().and_then(|file_fonts| file_fonts.face(&f.reference.key)).is_some_and(|face| face.id() == f.face.id()))
}

/// Compare frames apart from font bindings, run splits and cached measurements.
fn same_flowed_frame(saved: &TextObject, flowed: &TextObject) -> bool {
    let mut saved = saved.clone();
    let mut flowed = flowed.clone();
    saved.file_fonts.clone_from(&flowed.file_fonts);
    saved.cached_bounds = flowed.cached_bounds;
    saved.cached_baselines.clone_from(&flowed.cached_baselines);
    saved.cached_ink = flowed.cached_ink;
    saved.cached_fit = flowed.cached_fit;
    for t in [&mut saved, &mut flowed] {
        for r in &mut t.runs {
            r.style.file_font_id = None;
        }
        vectorcraft_text::edit::normalize(&mut t.runs);
    }
    saved == flowed
}

/// [`rebind_threaded_file_fonts`] for the frame `t`, whose thread is measured in `fonts`.
fn rebind_frame(
    t: &mut TextObject,
    fonts: &[ThreadFont],
    original_text: Option<&str>,
    active: &[FileFont],
    images: &BTreeMap<String, ImageBlob>,
    source: ThreadSource,
) {
    let db = FontDb::global();
    for r in &mut t.runs {
        r.style.file_font_id = None;
    }
    let mut kept = file_fonts_for_frame(t, fonts);
    if !kept.is_empty() || !active.is_empty() {
        let text = t.plain_text();
        let unchanged = original_text == Some(text.as_str());
        if unchanged {
            // Put back the unused references that [`drop_bindings_named_as`] removed.
            let unused = active
                .iter()
                .filter(|font| !uses_face(t, font) && fonts.iter().any(|f| f.reference.family == font.family && f.reference.style == font.style));
            kept.extend(unused.cloned());
        }
        if !kept.is_empty() {
            let saved = if unchanged { t.file_fonts.take() } else { None };
            if let Some(saved) = &saved {
                kept.extend(saved.fonts.iter().filter(|font| active.iter().any(|f| f.key == font.key)).cloned());
            }
            if unchanged {
                kept.sort_by_key(|font| !uses_face(t, font));
                kept.truncate(MAX_FILE_FONTS);
                if kept.len() == active.len() && kept.iter().all(|font| active.contains(font)) {
                    kept.sort_by_key(|font| active.iter().position(|f| f == font));
                }
            }
            let mut file_fonts = FileFonts::new(kept, &text);
            if source == ThreadSource::Edit {
                // Bind the thread's faces without changing the font database generation, so
                // other layouts stay valid while a frame is dragged.
                let faces = faces_in_use(t, &file_fonts.fonts, fonts, saved.as_deref());
                file_fonts.bind(faces);
            }
            t.file_fonts = Some(Box::new(file_fonts));
            db.bind_file_fonts(t, |key| images.get(key));
        }
    }
    // Bounds, baselines, ink and fit are all measured again in the faces now bound.
    let (lay, ink) = vectorcraft_text::layout_and_ink(db, t);
    t.cached_bounds = Some(lay.bounds);
    t.cached_baselines = lay.baselines();
    t.cached_ink = Some((lay.bounds, ink));
    t.cache_fit(lay.fit_scale);
}

/// The faces of `kept`, the fonts of frame `t`, as [`FontDb::bind_file_fonts`] binds them: from its
/// thread's `fonts`, or as `saved` had them bound.
fn faces_in_use(t: &TextObject, kept: &[FileFont], fonts: &[ThreadFont], saved: Option<&FileFonts>) -> Vec<(String, Arc<dyn FileFontFace>)> {
    let mut faces: Vec<(String, Arc<dyn FileFontFace>)> = vec![];
    let mut seen = HashSet::new();
    for font in kept {
        let named = t.runs.iter().any(|r| r.style.font_family == font.family && r.style.font_style == font.style);
        if !named || !seen.insert(font.key.as_str()) {
            continue;
        }
        if let Some(f) = fonts.iter().find(|f| f.reference.key == font.key) {
            faces.push((font.key.clone(), f.face.clone()));
        } else if let Some(face) = saved.and_then(|s| s.face(&font.key)) {
            faces.push((font.key.clone(), face));
        }
    }
    faces
}

/// The frames that `fit` makes of a story whose frames hold `texts` after an edit, and the fonts `doc`
/// carries that measure it, as in [`reflow_edited_threads`]: none when the story is set in the fonts
/// it names or substitutes. `fit` names the fonts it gets on the story's runs ([`name_story_fonts`])
/// and lists the frames that change. When one needs more than [`MAX_FILE_FONTS`], it fits the story
/// again in at most that many.
pub(crate) fn fit_in_edited_fonts(
    doc: &Document,
    texts: &[&TextObject],
    fit: impl Fn(&[ThreadFont]) -> Vec<(NodeId, TextObject)>,
) -> (Vec<(NodeId, TextObject)>, Vec<ThreadFont>) {
    let chosen = |most| {
        let mut fonts = thread_file_fonts(doc, texts);
        if !fonts.is_empty() {
            choose_thread_measuring_fonts(texts, &[], &mut fonts, ThreadSource::Edit, most);
            fonts.retain(|f| f.measure.is_some());
        }
        fonts
    };
    let mut fonts = chosen(usize::MAX);
    let mut fitted = fit(&fonts);
    if fitted.iter().any(|(_, t)| measuring_fonts(t) > MAX_FILE_FONTS) {
        fonts = chosen(MAX_FILE_FONTS);
        fitted = fit(&fonts);
    }
    (fitted, fonts)
}

/// Name on `runs`, a story measured in `fonts` ([`fit_in_edited_fonts`]), the face of each, until
/// [`fitted_in_story_fonts`] binds the frame that takes them.
pub(crate) fn name_story_fonts(runs: &mut [TextRun], fonts: &[ThreadFont]) {
    for r in runs {
        r.style.file_font_id = shared_face(fonts, &r.style);
    }
}

/// `next`, what `frame` becomes in a story whose runs [`name_story_fonts`] named, bound to `fonts`
/// from `doc`. `None` when that is `frame` itself.
pub(crate) fn fitted_in_story_fonts(doc: &Document, frame: &TextObject, mut next: TextObject, fonts: &[ThreadFont]) -> Option<TextObject> {
    drop_bindings_named_as(&mut next, fonts);
    rebind_frame(&mut next, fonts, Some(&frame.plain_text()), frame.file_fonts_in_use(), &doc.images, ThreadSource::Edit);
    (next != *frame).then_some(next)
}

/// Take the references to the families and styles of `fonts` out of the fonts `t` is bound to.
fn drop_bindings_named_as(t: &mut TextObject, fonts: &[ThreadFont]) {
    let Some(saved) = &mut t.file_fonts else { return };
    saved.fonts.retain(|font| !fonts.iter().any(|f| f.reference.family == font.family && f.reference.style == font.style));
    if saved.fonts.is_empty() {
        t.file_fonts = None;
    }
}

/// Bind a missing family and style's measuring subset only in frames that set type in it.
/// For installed faces, keep the first subset covering the frame's type as a fallback.
fn file_fonts_for_frame(t: &TextObject, fonts: &[ThreadFont]) -> Vec<FileFont> {
    let mut fallbacks = HashSet::new();
    fonts
        .iter()
        .filter(|f| f.measure.is_some() && t.runs.iter().any(|r| !r.text.is_empty() && f.matches(&r.style)))
        .chain(fonts.iter().filter(|f| {
            let name = (&f.reference.family, &f.reference.style);
            f.available && !fallbacks.contains(&name) && f.covers(t) && fallbacks.insert(name)
        }))
        .map(|f| f.reference.clone())
        .collect()
}

/// The VectorCraft document `doc` that a file carries, read with `notes`, as the source of the art to
/// place: its type measured, and as outlines of the text each frame shows when `opts` asks for them.
fn restored_for_place(mut doc: Document, mut notes: Vec<String>, opts: &LoadOptions) -> (Document, Vec<String>) {
    let fonts = doc.composite_fonts.clone();
    let _fonts = FontDb::global().lend_document_composite_fonts(&fonts);
    for note in Session::refresh_text_bounds(&mut doc) {
        if !notes.contains(&note) {
            notes.push(note);
        }
    }
    if opts.text_as != vectorcraft_pdf::TextAs::Outlines {
        return (doc, notes);
    }
    let flowed = reflow_threads_out_of_room(&mut doc);
    let (mut doc, notes) = type_outlined(doc, notes);
    bind_type_left_in_flow(&mut doc, &flowed);
    (doc, notes)
}

/// Reflow the threads of `doc` in which a frame before the last has no room for all of its text, in
/// the fonts the document keeps for them, so that the frames after it show the rest. The other
/// threads keep the text and the fonts of each frame. Returns the threads that flowed. Their runs name
/// their faces ([`name_thread_faces`]) until they are outlines or [`bind_type_left_in_flow`] binds
/// the frames.
pub(super) fn reflow_threads_out_of_room(doc: &mut Document) -> Vec<FlowedThread> {
    let db = FontDb::global();
    // A frame listed again is laid out once.
    let mut seen = HashSet::new();
    let threads = std::mem::take(&mut doc.text_threads);
    let (full, fitting): (Vec<_>, Vec<_>) = threads.into_iter().partition(|thread| {
        let frames: Vec<_> = thread.iter().filter(|id| seen.insert(**id)).filter_map(|id| crate::cmd::threads::text_of(doc, *id)).collect();
        frames.split_last().is_some_and(|(_, before)| before.iter().any(|t| vectorcraft_text::layout(db, t).overflow))
    });
    // Reflow takes the first place of a frame listed again.
    let mut seen = HashSet::new();
    let mut flowed = vec![];
    for thread in &full {
        let frames: Vec<_> = thread.iter().copied().filter(|id| seen.insert(*id)).collect();
        let fonts = name_thread_faces(doc, &frames);
        flowed.push((frames, fonts));
    }
    doc.text_threads = full;
    if !doc.text_threads.is_empty() {
        let none = Document::new(1.0, 1.0);
        crate::cmd::threads::reflow(&none, doc);
        if name_restyled_faces(doc, &flowed) {
            // Fitted in the substitute, the text of those runs flows again in the faces they name.
            crate::cmd::threads::reflow(&none, doc);
        }
    }
    doc.text_threads.extend(fitting);
    flowed
}

/// Name the shared face of its thread on each run of `flowed` that names none: a paragraph that two
/// frames share takes one style as the thread flows, and a run whose font that changes loses its
/// face. Whether any run got one.
fn name_restyled_faces(doc: &mut Document, flowed: &[FlowedThread]) -> bool {
    let mut any = false;
    for (frames, fonts) in flowed {
        for id in frames {
            let Some(NodeKind::Text(t)) = doc.node_mut(*id).map(|n| &mut n.kind) else { continue };
            for r in t.runs.iter_mut().filter(|r| r.style.file_font_id.is_none()) {
                r.style.file_font_id = shared_face(fonts, &r.style);
                any |= r.style.file_font_id.is_some();
            }
        }
    }
    any
}

/// The face chosen for all the type of a thread in the family and style of `style`, among the
/// thread's `fonts`.
fn shared_face(fonts: &[ThreadFont], style: &CharStyle) -> Option<u32> {
    fonts.iter().find(|f| f.measure.is_some() && f.matches(style)).and_then(|f| f.measure)
}

/// The frames of a thread and the fonts its type is drawn in that the file carries.
pub(super) type FlowedThread = (Vec<NodeId>, Vec<ThreadFont>);

/// Name on each run of `thread` the face the document keeps for it, so that text which moves to
/// another frame stays in its face: the subset that covers the thread's type in a family and style
/// ([`choose_thread_measuring_fonts`]), else the subset that draws the run's frame. Returns the
/// thread's fonts. The frames' bindings, made for the text they held, are cleared.
fn name_thread_faces(doc: &mut Document, thread: &[NodeId]) -> Vec<ThreadFont> {
    let db = FontDb::global();
    let texts: Vec<_> = thread.iter().filter_map(|id| crate::cmd::threads::text_of(doc, *id)).collect();
    let mut fonts = thread_file_fonts(doc, &texts);
    choose_thread_measuring_fonts(&texts, &[], &mut fonts, ThreadSource::Native, usize::MAX);
    for id in thread {
        let Some(NodeKind::Text(t)) = doc.node_mut(*id).map(|n| &mut n.kind) else { continue };
        let own = db.file_faces(t);
        for (i, r) in t.runs.iter_mut().enumerate() {
            r.style.file_font_id = shared_face(&fonts, &r.style).or_else(|| own.get(i)?.as_ref().map(|face| face.id()));
        }
        t.file_fonts = None;
    }
    fonts
}

/// Bind the frames of `flowed` that are still type to the fonts their runs name, and clear those
/// names, which are not saved. A frame takes one subset for a family and style: the one that all of
/// its type there names, else the first that covers that type, also for an installed font. Without
/// either it draws in the substitute.
pub(super) fn bind_type_left_in_flow(doc: &mut Document, flowed: &[FlowedThread]) {
    let db = FontDb::global();
    let images = std::mem::take(&mut doc.images);
    for (frames, fonts) in flowed {
        for id in frames {
            let Some(NodeKind::Text(t)) = doc.node_mut(*id).map(|n| &mut n.kind) else { continue };
            let mut bound = HashSet::new();
            let named_by_all = |f: &ThreadFont| {
                let mut runs = t.runs.iter().filter(|r| !r.text.is_empty() && f.matches(&r.style)).peekable();
                runs.peek().is_some() && runs.all(|r| r.style.file_font_id == Some(f.face.id()))
            };
            let kept: Vec<_> = fonts
                .iter()
                .filter(|f| named_by_all(f))
                .chain(fonts.iter().filter(|f| f.covers(t)))
                .filter(|f| bound.insert((&f.reference.family, &f.reference.style)))
                .map(|f| f.reference.clone())
                .collect();
            for r in &mut t.runs {
                r.style.file_font_id = None;
            }
            if !kept.is_empty() {
                t.file_fonts = Some(Box::new(FileFonts::new(kept, &t.plain_text())));
                db.bind_file_fonts(t, |key| images.get(key));
            }
            crate::cmd::typecmd::refresh_bounds(t);
        }
    }
    doc.images = images;
}

/// Page `page_index` (0-based) read from a PDF or `.ai` (`read`, as [`super::page_document`] reads
/// it) → (document, notes, false); for a `.ai` saved without PDF compatibility (its page only a
/// placeholder), the file `name` read as `document.open` reads it with `opts`' password, legacy name
/// encoding and `textAs`, from its editing copy alone → (document, notes, true). VectorCraft records
/// that option in the native attachment; its PDF pages can still draw backgrounds or marks. Either
/// way the type of a VectorCraft document the file carries follows `textAs` too. `textAsDefault`
/// never applies here. So too, read with `opts` but every page, for the first page of a `.ai` or PDF
/// whose PDF part can't be read and whose editing copy reads; the error of any other page stays.
pub(crate) fn page_or_editing_data(
    name: &str,
    bytes: &[u8],
    opened: Option<&vectorcraft_pdf::Opened>,
    opts: &LoadOptions,
    page_index: usize,
    read: Result<(Document, Vec<String>)>,
) -> Result<(Document, Vec<String>, bool)> {
    vectorcraft_doc::cancel::check()?;
    match read {
        Ok((doc, notes)) => {
            if let Some(editing) = opened.and_then(editing_only_attachment) {
                let (mut doc, _, mut notes) = decode_native_file(&editing.data)?;
                notes.extend(vectorcraft_text::FontDb::global().bind_document_file_fonts(&mut doc));
                initialize_file_threads(&mut doc, true, true);
                let (doc, notes) = restored_for_place(doc, notes, opts);
                Ok((doc, notes, true))
            } else {
                Ok((doc, notes, false))
            }
        }
        Err(EngineError::Cancelled) => Err(EngineError::Cancelled),
        Err(e) if is_placeholder(&e) => {
            let whole = LoadOptions { password: opts.password.clone(), legacy_names: opts.legacy_names, text_as: opts.text_as, ..Default::default() };
            let l = load_with(name, bytes, &whole)?;
            // Opening restores a VectorCraft document with its type; art taken from it follows `textAs`.
            let (doc, notes) = if l.restored { restored_for_place(l.doc, l.warnings, opts) } else { (l.doc, l.warnings) };
            Ok((doc, notes, true))
        }
        Err(e) if page_index == 0 => match load_with(name, bytes, &LoadOptions { pages: None, ..opts.clone() }) {
            Ok(l) if l.editing_data => Ok((l.doc, l.warnings, true)),
            Err(EngineError::Cancelled) => Err(EngineError::Cancelled),
            _ => Err(e),
        },
        Err(e) => Err(e),
    }
}

/// The composite fonts in use while a file is read: none, until the guard is dropped. A file names
/// installed fonts and its own composite fonts (lent while its type is measured), not those of the
/// front document, which can have an installed font's name.
pub(super) fn own_fonts_only() -> vectorcraft_text::LentCompositeFonts<'static> {
    FontDb::global().lend_document_composite_fonts(&[])
}

/// Wait for the installed fonts when opening native document `d` settles something by them that
/// laying its type out again would not: the text each frame of a thread holds, which fonts the file
/// carries draw, and the note about composite fonts named like installed ones.
pub(crate) fn wait_for_native_type_fonts(d: &Document) {
    let mut carried = false;
    vectorcraft_text::for_each_text(d, |t| carried |= t.file_fonts.is_some());
    if carried || !d.text_threads.is_empty() || !d.composite_fonts.is_empty() {
        FontDb::global().wait_for_installed();
    }
}

#[cfg(test)]
std::thread_local! {
    /// How many times this thread decoded the image or the layers of a file, or a drawing it opens
    /// ([`noting_inks`]).
    pub(crate) static DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// What to run once this thread has decoded a file again, before its answer is applied again
    /// ([`ReadFile::decode_again`]).
    pub(crate) static AFTER_DECODE_AGAIN: std::cell::Cell<Option<fn()>> = const { std::cell::Cell::new(None) };
}

/// Runs `decode`, which reads the image or the layers of a file, or a drawing, with `through` as the
/// color settings for the inks it turns into RGB, and notes them in `inks` when it does.
fn noting_inks<R>(inks: &mut Option<InkSource>, through: &std::sync::Arc<vectorcraft_color::cms::Cms>, decode: impl FnOnce() -> R) -> R {
    #[cfg(test)]
    DECODES.with(|n| n.set(n.get() + 1));
    let (r, noted) = watch_inks(|| vectorcraft_color::cms::with_active(std::sync::Arc::clone(through), decode));
    *inks = noted;
    r
}

/// Runs `import`, which reads a drawing, as [`noting_inks`] does when the drawing opens as a document
/// of its own, through the color settings `through`. The inks of one read into another document
/// (`None`) go through that document's settings, the active ones.
fn importing_drawing<R>(
    inks: &mut Option<InkSource>,
    through: Option<&std::sync::Arc<vectorcraft_color::cms::Cms>>,
    import: impl FnOnce() -> R,
) -> R {
    match through {
        Some(through) => noting_inks(inks, through, import),
        None => import(),
    }
}

/// [`load`] with `document.open` options (the PDF pages, box and password; the DXF and SVG options).
pub fn load_with(name: &str, bytes: &[u8], opts: &LoadOptions) -> Result<Loaded> {
    load_through(name, bytes, opts, None)
}

/// [`load_with`] for a file that opens as a document of its own: the inks it can't keep go through the
/// working color settings, whatever profiles the document in front is assigned.
fn load_to_open(name: &str, bytes: &[u8], opts: &LoadOptions) -> Result<Loaded> {
    load_through(name, bytes, opts, Some(&vectorcraft_color::cms::working()))
}

/// [`load_with`], the inks of a raster image file or of a drawing's bitmaps turned into RGB with the
/// color settings `through` where they can't be kept. Without them, a raster image file's go through
/// the working settings and a drawing's through the active ones.
fn load_through(name: &str, bytes: &[u8], opts: &LoadOptions, through: Option<&std::sync::Arc<vectorcraft_color::cms::Cms>>) -> Result<Loaded> {
    let raster_inks = through.map_or_else(vectorcraft_color::cms::working, std::sync::Arc::clone);
    // The fonts the file is read in, read first: importers measure type as they read it, and a
    // change of the fonts after this measures the document again ([`crate::Session::poll_fonts`]).
    let fonts_generation = crate::cmd::fonts::generation();
    let _fonts = own_fonts_only();
    let mut format = detect(name, bytes).ok_or_else(|| match super::unsupported(&super::extension(name)) {
        Some(u) => err(format!("can't open `{}`: {}", file_name(name), u.hint)),
        None => err(format!("can't open `{name}`: not a format VectorCraft reads (see document.formats)")),
    })?;
    // What the other readers make of a file's type depends on the installed fonts (names, spacing,
    // notes), so their lookups wait for the first scan. A file without type makes none.
    let _wait = (!matches!(format.id, "vectorcraft" | "template" | "freehand")).then(|| FontWait::current().waiting().enter());
    let title = file_name(name);
    if opts.layer_comp.is_some() && !(matches!(format.id, "psd" | "psb") && opts.layers) {
        return Err(bad("document.open", LAYER_COMP_ONLY));
    }
    // The File Info a PDF, `.ai` or `.ait` gives.
    let mut file_info = None;
    let mut converted = false;
    let mut preview_only = false;
    let mut eps_preview = false;
    let mut icc_left_out = false;
    let mut editing_data = false;
    let mut visual_mismatch = false;
    let mut editor_copy = false;
    let mut text_as = opts.text_as;
    let mut native_pdf_compatible = None;
    let mut native_has_preview = false;
    let mut svg_physical_size = false;
    let mut svg_placeholders = vec![];
    let mut inks = None;
    let mut layers_unread = false;
    let (mut doc, mut warnings, restored) = match format.id {
        // EPS, .ps and PostScript .ai: the document our EPS files carry, else the PostScript read.
        _ if matches!(format.id, "eps" | "ps") || vectorcraft_pdf::is_postscript(bytes) => {
            // A DCS file's plates print from its file: it is only placed linked.
            if crate::cmd::place::dcs::is_dcs(bytes) {
                return Err(err(format!("can't open `{}`: {}", file_name(name), crate::cmd::place::dcs::LINK_ONLY)));
            }
            let editing = vectorcraft_eps::has_native(bytes).then_some((true, || vectorcraft_eps::native(bytes)));
            // A `.ai` keeps the artboard its header gives; an EPS comes in on its page.
            let import = if matches!(format.id, "ai" | "ait") { vectorcraft_eps::import_ai } else { vectorcraft_eps::import_names };
            restore_or_import(editing, || {
                let r = import(bytes, opts.editing_data, opts.trust_editing_data, opts.legacy_names)
                    .map_err(|e| err(format!("can't open `{}`: {e}", file_name(name))))?;
                eps_preview = r.preview;
                Ok((r.document, r.warnings))
            })?
        }
        "vectorcraft" | "template" => {
            let (mut d, info, mut warnings) = decode_native_file(bytes)?;
            wait_for_native_type_fonts(&d);
            warnings.extend(vectorcraft_text::FontDb::global().bind_document_file_fonts(&mut d));
            native_pdf_compatible = Some(info.pdf_compatible);
            native_has_preview = info.has_preview;
            converted = info.is_old() || super::extension(name) == vectorcraft_format::LEGACY_EXTENSION;
            (d, warnings, false)
        }
        "svg" | "svgz" => {
            let text = vectorcraft_svg::text_of(bytes).map_err(err)?;
            let editing = vectorcraft_svg::editing(&text);
            let size_in_points = editing.as_ref().is_some_and(|e| e.size_in_points);
            let editing = editing.map(|e| {
                svg_physical_size = e.physical_size;
                (e.intact, move || vectorcraft_format::base64_decode(&e.data))
            });
            // Relative links are found in the SVG's folder (when it has a path, or `name` is one).
            let file = opts.path.as_deref().map(absolute_path);
            let folder = std::path::Path::new(file.as_deref().unwrap_or(name))
                .parent()
                .map(|f| f.to_string_lossy())
                .filter(|f| !f.is_empty())
                .map(|f| absolute_path(&f));
            let (mut doc, warnings, restored) = restore_or_import(editing, || {
                let read = open_svg(&text, folder.as_deref(), opts.svg_sizing)?;
                svg_placeholders = read.placeholders;
                Ok((read.document, read.warnings))
            })?;
            // A point-sized root also establishes provenance for older embedded documents.
            // Responsive roots have no size, so retain the provenance the document carries.
            doc.svg_size_in_points |= size_in_points;
            (doc, warnings, restored)
        }
        "pdf" | "ai" | "ait" => {
            // The file is read and checked once, for the document it carries, its pages, the
            // editor's copy and its File Info.
            vectorcraft_doc::cancel::check()?;
            let opened = vectorcraft_pdf::open_pdf(bytes, opts.password.as_deref());
            vectorcraft_doc::cancel::check()?;
            editor_copy = opened.as_ref().is_ok_and(super::carries_copy);
            let recovery_opts = opts;
            // Without `textAs`, `textAsDefault` decides the text of a PDF that carries neither an
            // editor's copy of its art nor a VectorCraft document ([`LoadOptions::text_as_for`]).
            let with_default;
            let opts = match opts.text_as_for(format.id, editor_copy) {
                t if t != opts.text_as => {
                    with_default = LoadOptions { text_as: t, ..opts.clone() };
                    &with_default
                }
                _ => opts,
            };
            text_as = opts.text_as;
            // Restore the preserved document when opening all pages at their original size.
            let restore_native = opts.pages.is_none() && opts.native && !opts.explicit_crop_box;
            let native = restore_native.then(|| opened.as_ref().ok().and_then(|o| o.editing())).flatten();
            let fallback_to_pages =
                format.id == "pdf" && restore_native && (native.is_some() || opened.as_ref().is_ok_and(vectorcraft_pdf::Opened::has_editing_file));
            let editing = native
                .map(|e| (e.intact, Some(e.data)))
                .or_else(|| fallback_to_pages.then_some((true, None)))
                .map(|(intact, data)| (intact, move || data));
            let imported_placeholder = std::cell::Cell::new(None);
            let imported = || {
                let result = match &opened {
                    Ok(o) => super::pdfimport::import(bytes, o, opts, format.id != "pdf"),
                    Err(e) => Err(err(e)),
                };
                imported_placeholder.set(Some(result.as_ref().is_err_and(is_placeholder)));
                result
            };
            // The widths the PDF part gives the characters of its fonts, which tell installed
            // copies of a font apart: read once, when the editing copy is.
            let page_widths = std::cell::OnceCell::new();
            let widths = || page_widths.get_or_init(|| opened.as_ref().map(vectorcraft_pdf::Opened::page_widths).unwrap_or_default()).clone();
            let mut read = restore_or_import(editing, || {
                // If native restoration failed, its companion editing copy describes the
                // same saved artwork. Use the PDF page content for this fallback.
                let fallback;
                let (opts, recovery_opts) = if fallback_to_pages {
                    fallback = LoadOptions { editing_data: false, ..opts.clone() };
                    (&fallback, &fallback)
                } else {
                    (opts, recovery_opts)
                };
                // Read the layers alone when the editing copy supplies all the art. Import the
                // PDF part if its resources name an embedded font the type needs. If the layers
                // alone are incomplete, keep what was read for reading them with the PDF part.
                let mut layers = None;
                if let Some((o, private)) = opened.as_ref().ok().filter(|_| reads_layers_alone(opts)).and_then(|o| Some((o, editing_copy(o, opts)?)))
                {
                    let pages = o.trim_pages();
                    vectorcraft_doc::cancel::check()?;
                    let read = vectorcraft_eps::ai_layers_alone_decoded(private, &pages.sizes, pages.user_unit, opts.legacy_names, widths());
                    vectorcraft_doc::cancel::check()?;
                    match read {
                        Ok((mut doc, mut warnings)) => {
                            // When the PDF resources name a matching embedded font, import the
                            // PDF part to gather the fonts its type actually uses.
                            if opts.embedded_fonts
                                && vectorcraft_eps::PageFonts::wanted_by(&doc, widths().embedded())
                                && let Ok(r) = imported()
                                && let Some(refitted) = refit_ai_layers(&doc, &r.document, |fonts| {
                                    vectorcraft_eps::ai_layers_alone_decoded_with_fonts(
                                        editing_copy(o, opts)?,
                                        &pages.sizes,
                                        pages.user_unit,
                                        opts.legacy_names,
                                        widths(),
                                        Some(fonts),
                                    )
                                    .ok()
                                })
                            {
                                (doc, warnings) = refitted;
                            }
                            doc.setup.bleed = pages.bleed;
                            // The CMYK profile the PDF part's colours carry is the editing data's too.
                            if doc.color_profiles.cmyk.is_none() {
                                o.adopt_cmyk_profile(&mut doc, &mut warnings);
                            }
                            vectorcraft_doc::cancel::check()?;
                            editing_data = true;
                            return Ok((doc, warnings));
                        }
                        Err(read) => layers = Some(read),
                    }
                }
                match imported() {
                    Ok(r) => {
                        vectorcraft_doc::cancel::check()?;
                        // The editor's copy, read once the import is done with the pages, unless
                        // its layers were read before it.
                        let private = layers.is_none().then(|| opened.as_ref().ok().and_then(|o| editing_copy(o, opts))).flatten();
                        // Pages of text alone: the editing copy alone where it reads, as for a file
                        // saved without its PDF part (#1387: else the page, which is the art). So too
                        // pages that draw nothing at all: there is no page art to check the layers
                        // against, and the empty page would lose all of it.
                        // A page is empty only when nothing on it was skipped (an image that can't be
                        // decoded draws nothing either): its notes are at most the page's own.
                        let empty = draws_nothing(&r.document) && r.warnings.iter().all(|w| is_page_note(w));
                        let copy_alone = || {
                            let private = private.as_ref().or_else(|| layers.as_ref().map(vectorcraft_eps::AiLayers::data))?;
                            let fonts = vectorcraft_eps::PageFonts::of(&r.document);
                            Some(editing_copy_alone(private, opts, widths(), Some(&fonts)))
                        };
                        let alone = (!opts.explicit_crop_box && (r.only_text || empty))
                            .then(copy_alone)
                            .flatten()
                            .and_then(|read| read.ok())
                            .map(|(doc, warnings)| outlined_if_asked(doc, warnings, opts));
                        vectorcraft_doc::cancel::check()?;
                        let (doc, warnings, read, mismatch) = match alone {
                            Some((mut doc, mut warnings)) => {
                                PdfCmyk::of(&r.document, &r.warnings).give(&mut doc, &mut warnings);
                                (doc, warnings, true, false)
                            }
                            None => {
                                let layers = layers
                                    .or_else(|| private.map(|p| vectorcraft_eps::AiLayers::decoded(p).with_page_widths(widths())))
                                    .map(|layers| {
                                        let sizes = opened.as_ref().ok().map(vectorcraft_pdf::Opened::unrotated_trim_sizes);
                                        layers.with_bounding_source(r.bounding_source).with_pdf_trim(r.graphic_style_trim_transform, sizes)
                                    });
                                through_editing_data(layers, opts, r.document, r.warnings, r.user_unit)?
                            }
                        };
                        visual_mismatch = mismatch;
                        editing_data = read;
                        Ok((doc, warnings))
                    }
                    // Saved without its PDF part: the editing copy is all the file has (`pages` that
                    // name every page read it as the whole file).
                    Err(e) if is_placeholder(&e) => {
                        vectorcraft_doc::cancel::check()?;
                        opened
                            .as_ref()
                            .ok()
                            .and_then(|o| from_editing_data_alone(o, opts, layers.as_ref()))
                            .unwrap_or(Err(e))
                            .map(|(doc, warnings)| outlined_if_asked(doc, warnings, opts))
                            .inspect(|_| editing_data = true)
                    }
                    // A PDF part that can't be read (a stream the import refuses): the editing copy
                    // alone where it reads, else the error.
                    Err(e) => {
                        drop(layers);
                        without_pdf_part(bytes, recovery_opts, e).inspect(|_| {
                            editing_data = true;
                            editor_copy = true;
                            text_as = recovery_opts.text_as;
                        })
                    }
                }
            })?;
            // An AI file may advertise editing data that was not restored. Apply the opt-in
            // PDF default only after that restoration attempt, using the actual PDF glyphs.
            let fallback_text = recovery_opts.text_as_for(format.id, false);
            if format.id == "ai"
                && editor_copy
                && !editing_data
                && !read.2
                && fallback_text != text_as
                && let Ok(o) = &opened
            {
                let fallback = LoadOptions { text_as: fallback_text, ..recovery_opts.clone() };
                let imported = super::pdfimport::import(bytes, o, &fallback, true)?;
                read.0 = imported.document;
                read.1.retain(|warning| !vectorcraft_text::UnavailableFonts::is_note(warning));
                for warning in imported.warnings {
                    if !read.1.contains(&warning) {
                        read.1.push(warning);
                    }
                }
                text_as = fallback_text;
            }
            // The type read from the editing copy names its own fonts, which can differ from those the
            // PDF part's import noted.
            if editing_data {
                read.0.limit_depth_noting(&mut read.1);
                read.1.retain(|w| !vectorcraft_text::UnavailableFonts::is_note(w));
                read.1.extend(vectorcraft_text::FontDb::global().unavailable_fonts(&read.0).notes());
                // A placeholder page's fonts aren't the art's. A page that states where its art is isn't
                // one; for other pages, reuse the import's answer or import when there is a note to give.
                let placeholder = || {
                    !opened.as_ref().is_ok_and(vectorcraft_pdf::Opened::states_art)
                        && imported_placeholder.get().unwrap_or_else(|| imported().is_err_and(|e| is_placeholder(&e)))
                };
                read.1.extend(vectorcraft_eps::page_widths_note(&read.0, &widths()).filter(|_| !placeholder()));
                vectorcraft_doc::cancel::check()?;
            }
            // The File Info of a file read from its pages or its editing copy.
            if !read.2 {
                file_info = opened.as_ref().ok().map(|o| o.file_info());
            }
            // A restored document opens on the artboard that the editing copy beside it names as
            // active, as a file read from that copy does (the restored document never holds one).
            if read.2
                && let Ok(o) = &opened
                // Reading only the active artboard never warrants the large layer-import allowance.
                && let Some(Ok(data)) = o.read_illustrator_data(|private| vectorcraft_eps::decode_ai_private(private))
            {
                read.0.opened_artboard = vectorcraft_eps::ai_opened_artboard_decoded(&data, &read.0);
            }
            read
        }
        // A DWG drawing (or template) is read as the DXF craft-dwg converts it to. External
        // references are found from the drawing's folder (when it has a path).
        "dxf" | "dwg" | "dwt" => {
            let (doc, warnings) = super::dxfimport::import(bytes, &opts.dxf, opts.path.as_deref())?;
            (doc, warnings, false)
        }
        "emf" | "wmf" => {
            let (doc, warnings) = super::metafile::import(bytes)?;
            (doc, warnings, false)
        }
        "pict" => {
            let (doc, warnings) = super::metafile::import_pict(bytes)?;
            (doc, warnings, false)
        }
        "cgm" => {
            let (doc, warnings) = super::metafile::import_cgm(bytes)?;
            (doc, warnings, false)
        }
        "hpgl" => {
            let i = vectorcraft_cad::hpgl::import(bytes).map_err(err)?;
            (i.document, i.warnings, false)
        }
        "affinity" => {
            let i = importing_drawing(&mut inks, through, || super::affinity::import(&title, bytes))?;
            preview_only = i.preview_only;
            (i.doc, i.warnings, false)
        }
        "cdr" | "cdt" => {
            let (doc, warnings) = importing_drawing(&mut inks, through, || super::cdr::import(bytes))?;
            (doc, warnings, false)
        }
        "cmx" => {
            let (doc, warnings) = super::cdr::import_cmx(bytes)?;
            (doc, warnings, false)
        }
        "psd" | "psb" if opts.layers => {
            let (doc, warnings, unread) = noting_inks(&mut inks, &raster_inks, || layered_doc(&title, bytes, opts))?;
            layers_unread = unread;
            (doc, warnings, false)
        }
        // A `.pcraft` document opens as its full-size image, its layers combined, or its preview
        // with a note that says so.
        "pcraft" => {
            let mut img = raster_image(bytes)?;
            img.blob = crate::cmd::links::readable_and_kept(img.blob, true, false)?;
            let note = img.note.take();
            icc_left_out = img.icc_left_out;
            (image_doc(&title, img)?, note.into_iter().collect(), false)
        }
        "freehand" => {
            // Only decoding can settle a collision with a plausible but unreadable
            // FreeHand stream. Keep the original error if neither reader succeeds.
            let (doc, warnings) = match importing_drawing(&mut inks, through, || super::freehand::import(bytes)) {
                Ok(drawing) => drawing,
                Err(error) => {
                    if bytes.len() <= super::freehand_input_limit()
                        && vectorcraft_metafile::is_pict(bytes)
                        && let Some(pict) = super::format("pict")
                        && let Ok(picture) = FontWait::current().waiting().run(|| super::metafile::import_pict(bytes))
                    {
                        format = pict;
                        // Any settings noted were for the drawing that couldn't be read.
                        inks = None;
                        picture
                    } else {
                        return Err(error);
                    }
                }
            };
            (doc, warnings, false)
        }
        _ if format.raster => {
            let mut img = noting_inks(&mut inks, &raster_inks, || raster_image(bytes))?;
            let note = img.note.take();
            icc_left_out = img.icc_left_out;
            (image_doc(&title, img)?, note.into_iter().collect(), false)
        }
        _ => return Err(err(format!("{} files can't be opened yet", format.label))),
    };
    // A PSD or PSB file's slices become user slices over its canvas (`importSlices`, default on),
    // whether its layers or its merged image came in.
    if matches!(format.id, "psd" | "psb")
        && opts.import_slices
        && let Some(canvas) = doc.artboards.first().map(|a| a.rect)
    {
        let (slices, notes) = super::psd_slices(bytes, canvas);
        for (rect, options) in slices {
            crate::cmd::slices::add_slice(&mut doc, rect, options);
        }
        warnings.extend(notes);
    }
    // A PDF, `.ai` or `.ait` read from its pages or its editing copy, not restored from the document
    // it carries, opens with the File Info it gives (a PostScript `.ai` gives none).
    if matches!(format.id, "pdf" | "ai" | "ait")
        && !restored
        && let Some(info) = file_info
    {
        super::super::fileinfo::read_pdf(&mut doc.metadata, info);
    }
    doc.type_measured.set(fonts_generation);
    initialize_file_threads(&mut doc, restored, !matches!(format.id, "vectorcraft" | "template"));
    if let Some(mode) = opts.color_mode.filter(|m| *m != doc.color_mode) {
        super::super::colormgmt::set_color_mode(&mut doc, mode, true, None, opts.grays);
    }
    // The title the file gives itself (an SVG's `<title>`, a PDF's, `.ai`'s or `.ait`'s XMP `dc:title`
    // or Info `Title`, which the readers put in File Info) is separate from the document's name.
    // Restored File Info is preserved exactly; newly imported SVG candidates and a restored
    // document's legacy name fallback are cleaned as imported text. The name stays the file's (#3626).
    if !restored && matches!(format.id, "svg" | "svgz") {
        doc.metadata.title = doc.metadata.title.as_deref().and_then(imported_title);
    }
    let held = restored.then_some(doc.title.as_str()).filter(|t| *t != title);
    doc.metadata.title = doc.metadata.title.or_else(|| held.and_then(imported_title));
    // Imports are named after the file; a native document keeps its own title (the tab shows the
    // file name once it has a path).
    if !matches!(format.id, "vectorcraft" | "template") || doc.title.is_empty() {
        doc.title = title;
    }
    warnings.extend(doc.images.values().filter_map(|b| size_note(&b.bytes)));
    // Generated art that can't be drawn again keeps its art; opening runs no plug-in.
    warnings.extend(crate::cmd::plugin_generated::open_notes(&doc));
    warnings.extend(crate::cmd::compositefonts::installed_names_note(&doc));
    let native_editable_eps = format.id == "eps" && restored && vectorcraft_eps::has_editable_eps_data(bytes);
    let image_profile = if format.raster { ImageProfile::of(&doc, format.id, bytes) } else { None };
    Ok(Loaded {
        visual_mismatch,
        doc,
        format,
        warnings,
        restored,
        converted,
        preview_only,
        eps_preview,
        editing_data,
        editor_copy,
        text_as,
        native_pdf_compatible,
        native_has_preview,
        svg_physical_size,
        native_editable_eps,
        icc_left_out,
        image_profile,
        inks,
        layers_unread,
        svg_placeholders,
    })
}

/// Import SVG text, reading the files its images link to (relative links from `folder`, the SVG's
/// own): rasters stay linked, SVG files become art, missing ones placeholders (see
/// [`vectorcraft_svg::ImportOptions`]).
pub(crate) fn import_svg(text: &str, folder: Option<&str>) -> Result<(Document, Vec<String>)> {
    import_svg_finding(text, folder, &std::collections::HashSet::new(), vectorcraft_svg::ImportSizing::Legacy)
        .map(|read| (read.document, read.warnings))
}

/// [`import_svg`] for a document opened from an SVG: with the variable data the file carries (SVG
/// Options › Include Variable Data), read as [`crate::cmd::variablecmds::svg_library`] says. Variable
/// data that can't be read is left out with a warning; the art opens either way.
fn open_svg(text: &str, folder: Option<&str>, sizing: vectorcraft_svg::ImportSizing) -> Result<vectorcraft_svg::Imported> {
    let library = crate::cmd::variablecmds::svg_library(text);
    let ids = library.as_ref().and_then(|library| library.as_ref().ok()).map(|library| library.elements()).unwrap_or_default();
    let mut read = import_svg_finding(text, folder, &ids, sizing)?;
    match library {
        Some(Ok(library)) => read.warnings.extend(crate::cmd::variablecmds::give_svg_library(&mut read.document, library, &read.found)),
        Some(Err(error)) => read.warnings.push(format!("the file's variable data wasn't read: {error}")),
        None => {}
    }
    Ok(read)
}

/// [`import_svg`], also returning the object made of each element whose id `ids` lists and the
/// placeholders of the linked images SVG import didn't read.
fn import_svg_finding(
    text: &str,
    folder: Option<&str>,
    ids: &std::collections::HashSet<String>,
    sizing: vectorcraft_svg::ImportSizing,
) -> Result<vectorcraft_svg::Imported> {
    let _fonts = own_fonts_only();
    // The importer reads on a thread of its own (for its stack): what may be read, and how much of
    // it, is what may be read here.
    let scope = crate::file_access::ScopeHandle::capture();
    let limit = super::access::read_limit();
    // Paths are checked as stored in a document inside `folder` (only the folder is used).
    let document = folder.map(|f| std::path::Path::new(f).join("-").to_string_lossy().into_owned());
    let read = |path: &str| {
        scope.clone().run(|| {
            let path = &super::document_path(path, document.as_deref()).ok()?;
            // Only files (not folders or devices) are read.
            let (size, _) = file_stamp(path)?;
            let bytes = match limit {
                Some(max) => super::with_read_limit(max, || read_file(path)),
                None => read_file(path),
            };
            match bytes {
                Ok(bytes) => {
                    let link = crate::cmd::links::link_info(path, &bytes);
                    Some((bytes, link))
                }
                // No bytes and the size: the file is there and is past the limit.
                Err(e) if e.to_string() == super::READ_TOO_LARGE => {
                    Some((vec![], vectorcraft_doc::LinkInfo { size: Some(size), ..vectorcraft_doc::LinkInfo::new(path) }))
                }
                Err(_) => None,
            }
        })
    };
    vectorcraft_svg::import_noting_placeholders(text, &vectorcraft_svg::ImportOptions { folder, read: Some(&read) }, ids, sizing).map_err(err)
}

/// Open a file's bytes as the new active document (what `document.open` does) →
/// `{index, title, format, warnings, restored, missingLinks, modifiedLinks, updatedLinks}`. The
/// document keeps `path` (and its format, for Save) when Save can write that format back: not a
/// template, a partly read PDF, or a `.ai` file whose native document didn't come back. The
/// document's linked files are looked for from `path` ([`crate::cmd::links::resolve`]).
pub fn open_bytes(s: &mut Session, name: &str, bytes: &[u8], path: Option<String>) -> Result<Value> {
    open_bytes_with(s, name, bytes, path, &Value::Null)
}

/// [`open_bytes`] with the `document.open` options in `p` ([`LoadOptions::from_params`]).
pub fn open_bytes_with(s: &mut Session, name: &str, bytes: &[u8], path: Option<String>, p: &Value) -> Result<Value> {
    let update_links = s.prefs.update_links == "automatically";
    let p = s.prefs.with_open_import_choices(p);
    open_read(s, read_for_open(name, bytes, path, &p, update_links, s.prefs.low_res_proxy_eps)?)
}

/// A file read for `document.open` or `file.newFromTemplate` but not opened yet ([`read_for_open`],
/// [`read_for_template`], [`open_read`]).
pub struct ReadFile {
    loaded: Loaded,
    /// It opens as a new untitled document ([`read_for_template`]).
    as_template: bool,
    editable_alternative: Option<EditingSnapshot>,
    opts: LoadOptions,
    /// Where the file was read from.
    path: Option<String>,
    /// What became of its linked files.
    links: Resolved,
    /// Whether the color management policies changed the document or its images
    /// ([`ReadFile::finish_read`]).
    policy_changed: bool,
    /// The answer to the document's profile question (`profileChoice`, or the app's prompt).
    choice: Option<crate::cmd::colormgmt::ProfileChoice>,
    /// What opening still has to do while the app asks about the profile ([`ReadFile::question`]):
    /// the policies, the color mode, the linked files and the type are left for
    /// [`ReadFile::answer`] or [`open_read`].
    rest: Option<Rest>,
    /// The answer that was used and the question it answered (`document.open`'s `profileChoice`
    /// reply).
    answered: Option<Value>,
    /// The profile question as it was last asked ([`ReadFile::ask`]): an answer is taken only while
    /// the question is still the same.
    asked: Option<AskedQuestion>,
    /// What is left to do after the answer ([`ReadFile::finish_read`]), before the type.
    left: Option<Left>,
    /// Whether the type is left to do once the linked files are read: stays set when the search for
    /// the document's fonts is canceled.
    type_left: bool,
    /// The loaded fonts and search notes, held until the document opens.
    document_fonts: Option<crate::cmd::documentfonts::Loaded>,
    /// The images of a raster image file as they were before the policies took them in. Boxed, as are
    /// `tagged` and `decoded`: each holds a document, and an app keeps the read file in its own state.
    taken: Option<Box<TakenImages>>,
    /// A document tagged with a profile as it was before the policies, unless an answer decided.
    tagged: Option<Box<TaggedDocument>>,
    /// A raster image file as it was before the policies, unless it has an answer.
    decoded: Option<Box<DecodedImages>>,
    /// The question the answer in `answered` was given to, which it stays the answer to when the
    /// file is decoded again.
    decided: Option<crate::cmd::colormgmt::ProfileQuestion>,
    /// The raster image file or the drawing, when decoding it turned inks into RGB.
    source: Option<InkFile>,
    /// The document before its linked files were read, when reading them turned inks into RGB. Boxed,
    /// as `taken` is.
    linked: Option<Box<LinkedInks>>,
    /// The document before its dimensions were redrawn in its color mode, when some were. Boxed, as
    /// `taken` is.
    redrawn: Option<Box<RedrawnDimensions>>,
}

/// A document whose dimensions were redrawn in its color mode as it was read, to redraw them again when
/// the color settings the document opens with changed before it opens
/// ([`ReadFile::redraw_dimensions_again`]).
struct RedrawnDimensions {
    /// The color settings their colors were converted through.
    through: std::sync::Arc<Cms>,
    /// The document before they were redrawn and its type was laid out.
    doc: Document,
}

impl RedrawnDimensions {
    /// The current color settings if they would change the redrawn dimensions.
    fn changed_context(&self) -> Option<std::sync::Arc<Cms>> {
        let now = crate::cmd::colormgmt::doc_cms(&self.doc);
        (!converts_as(&now, &self.through)).then_some(now)
    }
}

/// Whether `now` converts colors between the color modes as `then` does: through the same profiles,
/// loaded from the same files, with the same intent and black point compensation.
fn converts_as(now: &Cms, then: &Cms) -> bool {
    use vectorcraft_color::cms::ProfileKind;
    let (new, old) = (now.settings(), then.settings());
    (&new.rgb, &new.cmyk, new.intent, new.bpc) == (&old.rgb, &old.cmyk, old.intent, old.bpc)
        && [ProfileKind::Rgb, ProfileKind::Cmyk].into_iter().all(|kind| now.same_source_profile(then, kind))
}

/// A document of a file, other than a raster image file, that shows linked files whose inks became RGB,
/// in their pixels or their preview, as they were read, to read them again when the color settings the
/// document opens with changed before it opens ([`ReadFile::read_links_again`]).
struct LinkedInks {
    /// The color settings the inks last went through.
    inks: InkSource,
    /// The document before its linked files were read, its warnings and its SVG placeholders.
    doc: Document,
    warnings: Vec<String>,
    svg_placeholders: Vec<vectorcraft_svg::LinkPlaceholder>,
    /// What was left to do.
    left: Left,
}

impl LinkedInks {
    /// Would the inks of the linked files become other colors in the color settings `doc` opens with now?
    fn changed(&self, doc: &Document) -> bool {
        self.inks.changed(&crate::cmd::colormgmt::doc_cms(doc))
    }
}

/// A raster image file, or a drawing, whose inks became RGB as it was decoded, to decode it again when
/// the color settings they go through changed before it opens ([`ReadFile::decode_again`]).
struct InkFile {
    name: String,
    /// `None` when there wasn't the memory to keep them: the file then opens in the colors it was
    /// decoded in.
    bytes: Option<Vec<u8>>,
    /// What was left to do once it was decoded.
    rest: Rest,
    /// The color settings the inks last went through.
    inks: InkSource,
}

impl InkFile {
    /// The file `name` (`bytes`) that `loaded` was decoded from. `None` when no inks became RGB.
    fn of(name: &str, bytes: &[u8], loaded: &Loaded, rest: Rest) -> Option<Self> {
        let inks = loaded.inks.clone()?;
        Some(Self { name: name.to_owned(), bytes: kept_bytes(bytes), rest, inks })
    }
}

/// What a [`ReadFile`] with its answer applied held before it was decoded again, to put back when the
/// answer can't be applied any more ([`ReadFile::decode_again`]).
struct Applied {
    loaded: Loaded,
    links: Resolved,
    policy_changed: bool,
    left: Option<Left>,
    type_left: bool,
    document_fonts: Option<crate::cmd::documentfonts::Loaded>,
    taken: Option<Box<TakenImages>>,
    tagged: Option<Box<TaggedDocument>>,
    decoded: Option<Box<DecodedImages>>,
    linked: Option<Box<LinkedInks>>,
}

/// Runs `decode`, which reads an image, with `through` as the color settings for the inks it turns into
/// RGB → its result, and the colors those inks have, `None` when it turned none.
pub(crate) fn with_ink_colors<R>(through: &std::sync::Arc<Cms>, decode: impl FnOnce() -> R) -> (R, Option<InkColors>) {
    let mut inks = None;
    let r = noting_inks(&mut inks, through, decode);
    // Inks that went through other settings would go through those again each time.
    (r, inks.filter(|inks| !inks.changed(through)).map(|source| InkColors { source, kept_for: None }))
}

/// The colors the inks of an image have that became RGB as it was decoded, to decode it again for a
/// document with other color settings.
#[derive(Clone)]
pub(crate) struct InkColors {
    /// The color settings the inks went through.
    source: InkSource,
    /// The color settings the image couldn't be decoded again for, while it is taken in with those.
    kept_for: Option<std::sync::Arc<Cms>>,
}

impl InkColors {
    /// Whether the inks would become other colors in the color settings `now`.
    pub(crate) fn changed(&self, now: &Cms) -> bool {
        self.source.changed(now)
    }

    /// Whether the image is as a document with the color settings `now` takes it: its inks have their
    /// colors in them, or it couldn't be decoded again for them. The CMYK profile counts, not only its
    /// name: a profile file loaded again can hold another profile under the same name.
    pub(crate) fn follows(&self, now: &Cms) -> bool {
        use vectorcraft_color::cms::ProfileKind;
        let same = |kept_for: &Cms| kept_for.same_source_profile(now, ProfileKind::Cmyk) && kept_for.settings().bpc == now.settings().bpc;
        self.kept_for.as_ref().map_or_else(|| !self.changed(now), |kept_for| same(kept_for))
    }

    /// The same colors, for an image that comes with them into a document with the color settings `now`.
    pub(crate) fn kept(self, now: &std::sync::Arc<Cms>) -> Self {
        let kept_for = self.changed(now).then(|| std::sync::Arc::clone(now));
        Self { source: self.source, kept_for }
    }

    /// The note for an image that couldn't be decoded again ([`OLD_INK_COLORS`]).
    pub(crate) fn note(&self) -> Option<String> {
        self.kept_for.as_ref().map(|_| OLD_INK_COLORS.to_owned())
    }
}

/// A copy of a file's `bytes`, to decode it again. `None` when there isn't the memory for it.
pub(crate) fn kept_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut kept = Vec::new();
    kept.try_reserve_exact(bytes.len()).ok()?;
    kept.extend_from_slice(bytes);
    Some(kept)
}

/// The color settings that turn the inks of `doc`, read from a raster image file or a drawing, into RGB
/// where they can't be kept: with the CMYK profile an answer assigned the document, as its other inks
/// show through it, else the working ones. Also whether that profile, if any, is the one they hold:
/// the working ones stand in for a profile that is no longer loaded.
fn ink_settings(doc: &Document) -> (std::sync::Arc<vectorcraft_color::cms::Cms>, bool) {
    let Some(cmyk) = crate::cmd::colormgmt::doc_profiles(doc).1 else { return (vectorcraft_color::cms::working(), true) };
    let through = vectorcraft_color::cms::for_document(None, Some(&cmyk));
    let assigned = through.settings().cmyk == cmyk;
    (through, assigned)
}

/// A profile question as it was asked ([`ReadFile::ask`]).
struct AskedQuestion {
    question: crate::cmd::colormgmt::ProfileQuestion,
    /// The working spaces it was asked with: a profile loaded over one of them keeps its name.
    working: std::sync::Arc<vectorcraft_color::cms::Cms>,
}

/// A document tagged with an RGB or CMYK profile as it was read, to apply Color Settings' policies
/// to it again when they changed before it opens ([`ReadFile::apply_policies_again`]).
struct TaggedDocument {
    /// The working spaces the policies were applied with.
    working: std::sync::Arc<vectorcraft_color::cms::Cms>,
    /// The policies, with the document's own profiles.
    policies: ImagePolicies,
    /// The document before they were applied, its warnings and what was left to do.
    doc: Document,
    warnings: Vec<String>,
    rest: Rest,
}

impl TaggedDocument {
    /// `doc` before the policies of `working`. `None` when it has no profile, which they leave alone.
    fn of(doc: &Document, warnings: &[String], rest: Rest, working: std::sync::Arc<vectorcraft_color::cms::Cms>) -> Option<Box<Self>> {
        if crate::cmd::colormgmt::doc_profiles(doc) == (None, None) {
            return None;
        }
        let policies = ImagePolicies::of_settings(doc, working.settings());
        Some(Box::new(Self { working, policies, doc: doc.clone(), warnings: warnings.to_vec(), rest }))
    }

    /// Can the policies in force now do otherwise with the document's profiles?
    fn changed(&self) -> bool {
        let working = vectorcraft_color::cms::working();
        let now = ImagePolicies::of_settings(&self.doc, working.settings());
        if now.keep_all() && self.policies.keep_all() {
            return false;
        }
        now.differ_from(&self.policies) || !converts_as(&working, &self.working)
    }
}

/// A raster image file's document as it was read, to take its images in again when Color Settings
/// changed before it opens ([`ReadFile::take_images_again`]).
struct TakenImages {
    /// The policies its images were last taken in with.
    policies: ImagePolicies,
    /// The document before they were taken in.
    doc: Document,
    /// What was last said of its images: of the profiles they show through, and by the policies.
    notes: Vec<String>,
    /// [`ReadFile::policy_changed`] before they were taken in.
    policy_changed: bool,
}

/// A raster image file's document as it was decoded, before the policies and the color mode, its
/// warnings and what was left to do ([`ReadFile::wait_with_images`]).
struct DecodedImages {
    doc: Document,
    warnings: Vec<String>,
    rest: Rest,
}

impl TakenImages {
    /// The policies the working settings `working` have for the images, with the answer to the
    /// profile question they were taken in with, when they take them in otherwise than they were
    /// last taken in.
    fn changed(&self, working: &vectorcraft_color::cms::ColorSettings) -> Option<ImagePolicies> {
        Some(ImagePolicies::of_settings(&self.doc, working).answered(self.policies.answer())).filter(|now| now.differ_from(&self.policies))
    }
}

/// Reads the linked files of `doc` with the color settings the document opens with
/// ([`crate::cmd::links::resolve_in_own_colors`]) → what became of them, and the settings noted when inks
/// of a file became RGB, in its pixels or its preview, as it was read.
fn resolve_links(doc: &mut Document, base: crate::cmd::links::LinkBase, update: bool, low_res_proxy_eps: bool) -> (Resolved, Option<InkSource>) {
    // A linked file's type is measured where it is placed, once: in the installed fonts.
    let _wait = FontWait::current().waiting().enter();
    watch_inks_and_previews(|| crate::cmd::links::resolve_in_own_colors(doc, base, update, low_res_proxy_eps))
}

/// The part of [`read_for_open`] left once the profile answer is applied: the colors of a raster
/// image and the linked files. The type follows ([`ReadFile::finish_type`]).
struct Left {
    update_links: bool,
    low_res_proxy_eps: bool,
    /// Color Settings' policies for the images of a raster image file ([`image_policies`]).
    images: Option<ImagePolicies>,
    /// What [`show_embedded_cmyk_profiles`] said of those images.
    shown_notes: Vec<String>,
}

/// The captured input for a second read if the user chooses editable layers.
struct EditingSnapshot {
    name: String,
    bytes: Vec<u8>,
}

/// The part of [`read_for_open`] a file waiting for a profile answer has left to do.
#[derive(Clone, Copy)]
struct Rest {
    update_links: bool,
    low_res_proxy_eps: bool,
    /// The color mode `colorMode` asks for, converted after the policies.
    color_mode: Option<vectorcraft_doc::ColorMode>,
}

/// Import reads linked previews and placeholders before resolving their files. Keep each notice of
/// `warnings` only while some linked artwork of `doc` still shows that kind of preview, after the
/// files have been read.
pub(crate) fn clear_resolved_preview_notices(doc: &Document, warnings: &mut Vec<String>) {
    use vectorcraft_eps::{LINKED_PLACEHOLDERS, LINKED_PREVIEWS};
    if !warnings.iter().any(|w| matches!(w.as_str(), LINKED_PLACEHOLDERS | LINKED_PREVIEWS)) {
        return;
    }
    let (shows_placeholder, shows_preview) = crate::cmd::links::linked_import_previews(doc);
    warnings.retain(|w| match w.as_str() {
        LINKED_PLACEHOLDERS => shows_placeholder,
        LINKED_PREVIEWS => shows_preview,
        _ => true,
    });
}

impl Loaded {
    /// Drops the warnings of linked images whose files [`crate::cmd::links::resolve`] has read
    /// since the import: the notices of [`clear_resolved_preview_notices`], and the warning of each
    /// SVG placeholder no linked image shows any more.
    pub(crate) fn clear_resolved_link_warnings(&mut self) {
        clear_resolved_preview_notices(&self.doc, &mut self.warnings);
        if self.svg_placeholders.is_empty() {
            return;
        }
        let shown = crate::cmd::links::previewed_images(&self.doc);
        // Two files of one name in different folders have the same warning: as many are dropped as
        // files were read.
        let mut read: HashMap<String, usize> = HashMap::new();
        for p in self.svg_placeholders.extract_if(.., |p| !shown.contains(&p.key)) {
            *read.entry(p.warning).or_default() += 1;
        }
        self.warnings.retain(|w| match read.get_mut(w) {
            Some(left) if *left > 0 => {
                *left -= 1;
                false
            }
            _ => true,
        });
    }

    /// Takes the import notes to report for a document read as a library, those of what the import
    /// left out first ([`is_loss_of`]), each group in the order the import gave them.
    pub(crate) fn take_library_notes(&mut self) -> Vec<String> {
        let mut notes = std::mem::take(&mut self.warnings);
        notes.sort_by_key(|n| !is_loss_of(self.format.id, n));
        notes
    }
}

/// The policies of the working settings `working` for the images of `loaded`, a raster image file,
/// through the profiles its document has now. `None` for a file of another kind.
fn image_policies(loaded: &Loaded, working: &vectorcraft_color::cms::ColorSettings) -> Option<ImagePolicies> {
    loaded.format.raster.then(|| ImagePolicies::of_settings(&loaded.doc, working))
}

#[cfg(test)]
impl ReadFile {
    /// The document as it was read, before it opens.
    pub(crate) fn document(&self) -> &Document {
        &self.loaded.doc
    }

    /// Put `bytes` in place of those kept to decode the file again.
    pub(crate) fn keep_bytes(&mut self, bytes: Option<Vec<u8>>) {
        if let Some(source) = &mut self.source {
            source.bytes = bytes;
        }
    }
}

/// The first half of [`open_bytes_with`], which needs no session (an app may do it on another
/// thread): read and decode the file, read its linked files and lay out its type → what
/// [`open_read`] opens. Type in the file's composite fonts is measured again once the document
/// opens and its composite fonts are registered. The linked files are looked for from `path`, where the file was read from,
/// and modified ones are read again when `update_links` (Preferences › File Handling › Update
/// Links set to Automatically; see [`crate::cmd::links::resolve`]). A file an importer plug-in
/// reads (`importer` in `p`, or an extension only an importer lists) is read by it
/// ([`super::importer`]).
pub fn read_for_open(name: &str, bytes: &[u8], path: Option<String>, p: &Value, update_links: bool, low_res_proxy_eps: bool) -> Result<ReadFile> {
    read_for_open_asking(name, bytes, path, p, update_links, low_res_proxy_eps, false)
}

/// A text, RTF or Word file as a new document of its text, decoded with the `text` options of
/// `document.open`'s params `p` ([`crate::cmd::place::text_document`]); any other file as
/// [`load_to_open`] reads it with `opts`.
fn text_or_load(name: &str, bytes: &[u8], p: &Value, opts: &LoadOptions) -> Result<Loaded> {
    let text = FontWait::current().waiting().run(|| crate::cmd::place::text_document(name, bytes, p));
    let Some((doc, format, warnings)) = text? else { return load_to_open(name, bytes, opts) };
    Ok(Loaded {
        visual_mismatch: false,
        doc,
        format,
        warnings,
        restored: false,
        converted: false,
        preview_only: false,
        eps_preview: false,
        editing_data: false,
        editor_copy: false,
        text_as: opts.text_as,
        native_pdf_compatible: None,
        native_has_preview: false,
        svg_physical_size: false,
        native_editable_eps: false,
        icc_left_out: false,
        image_profile: None,
        inks: None,
        layers_unread: false,
        svg_placeholders: vec![],
    })
}

/// [`read_for_open`]; with `ask` (the desktop app's File › Open), a document whose profile
/// question ([`ReadFile::question`]) Edit › Color Settings asks, and that `p` gives no
/// `profileChoice` for, stops after it is decoded: the app asks, and [`ReadFile::answer`] (or
/// [`open_read`], with the policy's choice) does the rest.
pub fn read_for_open_asking(
    name: &str,
    bytes: &[u8],
    path: Option<String>,
    p: &Value,
    update_links: bool,
    low_res_proxy_eps: bool,
    ask: bool,
) -> Result<ReadFile> {
    let opts = LoadOptions { path: path.clone(), ..LoadOptions::from_params("document.open", p)? };
    let choice = crate::cmd::colormgmt::ProfileChoice::param(p, "document.open")?;
    // Linked pages, an importer plug-in and a text file don't read a PSD file's layers.
    let psd = || detect(name, bytes).is_some_and(|f| matches!(f.id, "psd" | "psb")) && !crate::cmd::place::opens_as_text(name, bytes);
    if opts.layer_comp.is_some() && (opts.link_pages || !psd()) {
        return Err(bad("document.open", LAYER_COMP_ONLY));
    }
    // The color mode `p` asks for converts the colors after the policies did, through the profiles
    // the document keeps.
    let color_mode = opts.color_mode;
    let waiting = || FontWait::current().waiting();
    let loaded = if opts.link_pages {
        waiting().run(|| linked_pages(name, bytes, path.as_deref(), &opts))?
    } else {
        match super::importer::pick(name, bytes, p)? {
            Some(_) if opts.layer_comp.is_some() => return Err(bad("document.open", LAYER_COMP_ONLY)),
            Some(plugin) => waiting().run(|| super::importer::load(name, bytes, path.as_deref(), &plugin, p))?,
            None => text_or_load(name, bytes, p, &LoadOptions { color_mode: None, ..opts.clone() })?,
        }
    };
    let editable_alternative = if ask
        && std::path::Path::new(name).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("ai"))
        && loaded.visual_mismatch
        && p.get("editingData").is_none_or(Value::is_null)
    {
        Some(EditingSnapshot { name: name.to_owned(), bytes: bytes.to_vec() })
    } else {
        None
    };
    let rest = Rest { update_links, low_res_proxy_eps, color_mode };
    let source = InkFile::of(name, bytes, &loaded, rest);
    let mut file = ReadFile {
        loaded,
        as_template: false,
        editable_alternative,
        opts,
        path,
        links: Resolved::default(),
        policy_changed: false,
        choice,
        rest: Some(rest),
        answered: None,
        asked: None,
        left: None,
        type_left: false,
        document_fonts: None,
        taken: None,
        tagged: None,
        decoded: None,
        decided: None,
        source,
        linked: None,
        redrawn: None,
    };
    if file.has_editable_alternative() || (ask && file.choice.is_none() && file.ask().is_some()) {
        return Ok(file);
    }
    file.finish_read()?;
    Ok(file)
}

/// The preferences [`read_for_template`] reads a file with.
#[derive(Clone, Copy, Debug, Default)]
pub struct TemplatePrefs {
    /// File Handling's SVG sizing is Standard.
    standard_svg_sizing: bool,
    /// File Handling's Update Links is Automatically.
    update_links: bool,
    low_res_proxy_eps: bool,
    /// Type's "Load fonts from the document's Fonts folder".
    load_document_fonts: bool,
}

impl TemplatePrefs {
    /// Those of `prefs`.
    pub fn of(prefs: &Prefs) -> Self {
        Self {
            standard_svg_sizing: prefs.svg_import_standard_sizing,
            update_links: prefs.update_links == "automatically",
            low_res_proxy_eps: prefs.low_res_proxy_eps,
            load_document_fonts: prefs.load_document_fonts,
        }
    }
}

/// The first half of [`open_template`], which needs no session (an app may do it on another thread):
/// read and decode the file named `name` (at `path`, if it is one), apply Color Settings' policies,
/// read its linked files, load the fonts next to it and lay out its type, as `prefs` say → what
/// [`open_read`] opens as a new untitled document.
pub fn read_for_template(name: &str, bytes: &[u8], path: Option<&str>, prefs: &TemplatePrefs) -> Result<ReadFile> {
    let TemplatePrefs { standard_svg_sizing, update_links, low_res_proxy_eps, load_document_fonts } = *prefs;
    let svg_sizing = if standard_svg_sizing { vectorcraft_svg::ImportSizing::Standard } else { vectorcraft_svg::ImportSizing::Legacy };
    let opts = LoadOptions { svg_sizing, load_document_fonts, ..Default::default() };
    let loaded = load_to_open(name, bytes, &opts)?;
    if loaded.preview_only {
        return Err(err(
            "only this Affinity file's embedded preview could be read: use File › Open to see it with its warning, or export SVG or PDF from Affinity first",
        ));
    }
    let rest = Rest { update_links, low_res_proxy_eps, color_mode: None };
    let source = InkFile::of(name, bytes, &loaded, rest);
    let mut file = ReadFile {
        loaded,
        as_template: true,
        editable_alternative: None,
        opts,
        path: path.map(str::to_string),
        links: Resolved::default(),
        policy_changed: false,
        choice: None,
        rest: Some(rest),
        answered: None,
        asked: None,
        left: None,
        type_left: false,
        document_fonts: None,
        taken: None,
        tagged: None,
        decoded: None,
        decided: None,
        source,
        linked: None,
        redrawn: None,
    };
    file.finish_read()?;
    Ok(file)
}

impl ReadFile {
    /// Does the file open as a new untitled document ([`read_for_template`])?
    pub fn is_template(&self) -> bool {
        self.as_template
    }

    /// Whether this open can offer editable layers alongside its PDF fallback.
    pub fn has_editable_alternative(&self) -> bool {
        self.editable_alternative.is_some()
    }

    /// Select the source before asking about its color profile or finishing the read. A confirmed
    /// editable import reads the captured bytes under the caller's open scope.
    pub fn choose_editable_layers(&mut self, editable: bool) -> Result<()> {
        if let Some(snapshot) = self.editable_alternative.take()
            && editable
        {
            let opts = LoadOptions { trust_editing_data: true, color_mode: None, ..self.opts.clone() };
            let alternative = load_with(&snapshot.name, &snapshot.bytes, &opts)?;
            if !alternative.editing_data {
                return Err(err("couldn't open the file from its editable layers"));
            }
            self.loaded = alternative;
        }
        Ok(())
    }

    /// The file's name, for a prompt.
    pub fn name(&self) -> String {
        self.path.as_deref().map(file_name).unwrap_or_else(|| self.loaded.doc.title.clone())
    }

    /// The profile question Edit › Color Settings asks about this file before it opens (its Ask
    /// When Opening box of that kind is on), while the file waits for the answer
    /// ([`read_for_open_asking`]); none once it is answered or read through.
    pub fn question(&self) -> Option<crate::cmd::colormgmt::ProfileQuestion> {
        self.question_with(&vectorcraft_color::cms::working())
    }

    /// [`Self::question`] with the working settings `working`.
    fn question_with(&self, working: &vectorcraft_color::cms::Cms) -> Option<crate::cmd::colormgmt::ProfileQuestion> {
        self.rest.as_ref()?;
        if self.choice.is_some() {
            return None;
        }
        self.profile_question(working).filter(|q| q.asked(working.settings()))
    }

    /// The profile question of this file under the working settings `working`, whether or not they
    /// ask it: about its image's profile for a raster image file that holds an image, about the
    /// document's own for every other file.
    fn profile_question(&self, working: &vectorcraft_color::cms::Cms) -> Option<crate::cmd::colormgmt::ProfileQuestion> {
        match &self.loaded.image_profile {
            Some(image) => image.question(working),
            None => crate::cmd::colormgmt::ProfileQuestion::of(&self.loaded.doc, working.settings()),
        }
    }

    /// [`Self::question`], kept as the question asked: [`Self::answer`] takes an answer only while
    /// the question is still the same. The app calls it when it shows the question. A document read
    /// through without a question is asked about too, as it was decoded, once Color Settings changed
    /// so that they ask one and its policies can do otherwise with the document, and a raster image
    /// file once they ask one. A template asks none.
    pub fn ask(&mut self) -> Option<crate::cmd::colormgmt::ProfileQuestion> {
        let asks = |tagged: &TaggedDocument| {
            let st = vectorcraft_color::cms::working_settings();
            crate::cmd::colormgmt::ProfileQuestion::of(&tagged.doc, &st).is_some_and(|q| q.asked(&st))
        };
        if !self.as_template && self.choice.is_none() {
            if self.tagged.as_deref().is_some_and(asks) {
                self.apply_policies_again();
            }
            self.wait_with_images();
        }
        let working = vectorcraft_color::cms::working();
        let question = self.question_with(&working);
        self.asked = question.clone().map(|question| AskedQuestion { question, working });
        question
    }

    /// Did Color Settings change since the file's profile question was last asked ([`Self::ask`]) so
    /// that the question, its model, the profile it is about or the working space of that model
    /// differ? Another profile loaded under the working space's name counts. False once the file is
    /// answered, and before a question was asked.
    pub fn question_changed(&self) -> bool {
        use vectorcraft_color::cms::ProfileKind;
        let Some(asked) = self.asked.as_ref().filter(|_| self.rest.is_some()) else { return false };
        let working = vectorcraft_color::cms::working();
        let now = self.profile_question(&working);
        let key = |q: &crate::cmd::colormgmt::ProfileQuestion| (q.issue, q.model, q.profile.clone(), q.working.clone());
        let kind = match asked.question.model {
            vectorcraft_doc::ColorMode::Rgb => ProfileKind::Rgb,
            vectorcraft_doc::ColorMode::Cmyk => ProfileKind::Cmyk,
        };
        now.as_ref().map(key) != Some(key(&asked.question)) || !working.same_source_profile(&asked.working, kind)
    }

    /// Answer the profile question with `choice` and apply it: the policies (the answer in place of
    /// the one of the question's model, for this file only) and the color mode. The colors of a
    /// raster image file, the linked files and the type are left for [`Self::finish_read`] or
    /// [`open_read`]. An error leaves the file waiting: a profile to assign that is not one of that
    /// model, or a question that changed since it was asked ([`Self::question_changed`]).
    pub fn answer(&mut self, choice: crate::cmd::colormgmt::ProfileChoice) -> Result<()> {
        if self.question_changed() {
            return Err(bad("document.open", "the profile question changed since it was asked: answer the question it asks now"));
        }
        let before = self.choice.replace(choice);
        let r = self.apply_answer();
        if r.is_err() {
            self.choice = before;
        }
        r
    }

    /// Is part of the read still to do ([`Self::finish_read`]): the policies and the color mode of a
    /// file that stopped for its profile question, or the raster images' colors, the linked files and
    /// the type of an answered one? Once Color Settings changed so that they take in the images of a
    /// raster image file, or treat the profiles a document is tagged with, otherwise than they did,
    /// that is left to do again. A document whose profile question was answered stays as chosen. A
    /// raster image file or a drawing whose inks became RGB as it was decoded is left to decode again
    /// once the color settings they go through changed, and so are linked files whose inks did and
    /// dimensions redrawn in the document's color mode.
    pub fn read_left(&self) -> bool {
        self.rest.is_some()
            || self.left.is_some()
            || self.type_left
            || self.inks_changed().is_some()
            || self.linked.as_deref().is_some_and(|linked| linked.changed(&self.loaded.doc))
            || self.redrawn.as_ref().is_some_and(|before| before.changed_context().is_some())
            || self.tagged.as_deref().is_some_and(TaggedDocument::changed)
            || self.taken.as_ref().is_some_and(|taken| taken.changed(&vectorcraft_color::cms::working_settings()).is_some())
    }

    /// The rest of [`read_for_open_asking`], once: the color management policies with the profile
    /// answer (or as the policy says without one), the color mode `colorMode` asks for, the colors
    /// of a raster image file, the linked files and the type. When all that is done, only what Color
    /// Settings changed since is done again: the images of a raster image file from its pixels, or
    /// from the file when the color settings its inks went through changed, as for a drawing's, or
    /// all of it for a document tagged with a profile, from the document as it was decoded, or the
    /// linked files when the color settings their inks went through changed, or the dimensions redrawn
    /// in the document's color mode when those their colors went through did. The app runs it off the
    /// UI thread while [`Self::read_left`] says so.
    pub fn finish_read(&mut self) -> Result<()> {
        self.apply_policies_again();
        self.decode_again()?;
        self.apply_answer()?;
        // An answer that assigns the document a CMYK profile changes what its inks go through.
        self.decode_again()?;
        self.read_links_again();
        self.finish_left()?;
        self.take_images_again()?;
        if self.type_left {
            self.finish_type()?;
        } else {
            self.redraw_dimensions_again()?;
        }
        vectorcraft_doc::cancel::check()?;
        Ok(())
    }

    /// The color settings the inks of a raster image file or a drawing go through now, when it was
    /// decoded through others that give them other colors, and whether they hold the profile an answer
    /// assigned ([`ink_settings`]).
    fn inks_changed(&self) -> Option<(std::sync::Arc<vectorcraft_color::cms::Cms>, bool)> {
        let source = self.source.as_ref()?;
        let (through, assigned) = ink_settings(&self.loaded.doc);
        source.inks.changed(&through).then_some((through, assigned))
    }

    /// Decode a raster image file or a drawing again when the color settings its inks went through
    /// changed, and leave the rest to do as after the first time. Policies and an answer that were
    /// applied to it ([`Self::apply_answer`]) are applied again, the answer to the question it was given
    /// to. A cancel, an error, leaves the file as it was. When the file can't be decoded again, such as
    /// for lack of memory, or the profile its answer assigned is no longer loaded, before the decoding or
    /// after it, the file keeps the colors it was decoded in, with a note ([`OLD_INK_COLORS`]). So does
    /// a file whose layers were read and now can't be, only its merged image: it keeps its layers.
    fn decode_again(&mut self) -> Result<()> {
        let (Some((through, assigned)), Some(source)) = (self.inks_changed(), self.source.as_ref()) else { return Ok(()) };
        let opts = LoadOptions { color_mode: None, ..self.opts.clone() };
        let bytes = source.bytes.as_ref().filter(|_| assigned);
        let loaded = bytes
            .and_then(|bytes| load_through(&source.name, bytes, &opts, Some(&through)).ok())
            .filter(|again| self.loaded.layers_unread || !again.layers_unread);
        let rest = source.rest;
        #[cfg(test)]
        if let Some(run) = AFTER_DECODE_AGAIN.take() {
            run();
        }
        vectorcraft_doc::cancel::check()?;
        let Some(loaded) = loaded else {
            self.keep_ink_colors();
            return Ok(());
        };
        let inks = loaded.inks.clone();
        let applied = self.rest.replace(rest).is_none();
        let before = Applied {
            loaded: std::mem::replace(&mut self.loaded, loaded),
            links: std::mem::take(&mut self.links),
            policy_changed: std::mem::take(&mut self.policy_changed),
            left: self.left.take(),
            type_left: std::mem::take(&mut self.type_left),
            document_fonts: self.document_fonts.take(),
            taken: self.taken.take(),
            tagged: self.tagged.take(),
            decoded: self.decoded.take(),
            linked: self.linked.take(),
        };
        if applied && self.apply_answer().is_err() {
            self.put_back(before);
            vectorcraft_doc::cancel::check()?;
            self.keep_ink_colors();
            return Ok(());
        }
        self.source = self.source.take().zip(inks).map(|(source, inks)| InkFile { inks, ..source });
        Ok(())
    }

    /// Put the file back as it was `before` it was decoded again, with its answer applied.
    fn put_back(&mut self, before: Applied) {
        let Applied { loaded, links, policy_changed, left, type_left, document_fonts, taken, tagged, decoded, linked } = before;
        self.rest = None;
        (self.loaded, self.links, self.policy_changed) = (loaded, links, policy_changed);
        (self.left, self.type_left, self.document_fonts) = (left, type_left, document_fonts);
        (self.taken, self.tagged, self.decoded, self.linked) = (taken, tagged, decoded, linked);
    }

    /// Leave a raster image file or a drawing in the colors it was decoded in, with a note, and don't
    /// decode it again.
    fn keep_ink_colors(&mut self) {
        self.source = None;
        self.loaded.warnings.push(OLD_INK_COLORS.to_owned());
        if let Some(decoded) = &mut self.decoded {
            decoded.warnings.push(OLD_INK_COLORS.to_owned());
        }
        if let Some(linked) = &mut self.linked {
            linked.warnings.push(OLD_INK_COLORS.to_owned());
        }
    }

    /// Put a document back as it was before its linked files were read, for [`Self::finish_left`] to
    /// read them, when the color settings that turned inks of theirs into RGB changed since.
    fn read_links_again(&mut self) {
        if let Some(linked) = self.linked.take_if(|linked| linked.changed(&self.loaded.doc)) {
            let LinkedInks { doc, warnings, svg_placeholders, left, .. } = *linked;
            (self.loaded.doc, self.loaded.warnings, self.loaded.svg_placeholders) = (doc, warnings, svg_placeholders);
            self.left = Some(left);
        }
    }

    /// Redraw dimensions through changed color settings, using the fonts already loaded.
    fn redraw_dimensions_again(&mut self) -> Result<()> {
        let Some(before) = &self.redrawn else { return Ok(()) };
        let Some(through) = before.changed_context() else { return Ok(()) };
        vectorcraft_doc::cancel::check()?;
        let mut doc = before.doc.clone();
        crate::cmd::compositefonts::filter_loaded(&mut doc);
        let _composites = FontDb::global().lend_document_composite_fonts(&doc.composite_fonts);
        let stale = dimension::off_mode(&doc);
        let redrawn = (!stale.is_empty()).then(|| Box::new(RedrawnDimensions { through: through.clone(), doc: doc.clone() }));
        let fonts_loaded = self.document_fonts.as_ref().is_some_and(|(held, _, _)| held.is_some());
        if !dimension::conform_through(&mut doc, stale, through) {
            vectorcraft_doc::cancel::check()?;
            self.redrawn = None;
            return Ok(());
        }
        let notes = Session::refresh_text_bounds_after_font_load(&mut doc, fonts_loaded);
        vectorcraft_doc::cancel::check()?;
        self.loaded.doc = doc;
        self.redrawn = redrawn;
        add_type_notes(&mut self.loaded.warnings, notes);
        Ok(())
    }

    /// Find the document's fonts, redraw legacy dimensions, and measure type after reading links.
    fn finish_type(&mut self) -> Result<()> {
        let doc = &self.loaded.doc;
        let stale = dimension::off_mode(doc);
        // The settings noted are the ones used, also when they change while fonts load.
        let redrawn = (!stale.is_empty()).then(|| Box::new(RedrawnDimensions { through: crate::cmd::colormgmt::doc_cms(doc), doc: doc.clone() }));
        let mut changed = false;
        self.document_fonts = finish_type(&mut self.loaded, self.path.as_deref(), self.opts.load_document_fonts, |doc| {
            if let Some(before) = &redrawn {
                changed = dimension::conform_through(doc, stale, before.through.clone());
            }
        })?;
        self.redrawn = redrawn.filter(|_| changed);
        self.type_left = false;
        Ok(())
    }

    /// Take in the images of a raster image file by Color Settings' policies and read the linked
    /// files of a file whose profile answer is applied ([`Self::answer`]), once. A file still waiting
    /// for its answer is left as it is, and so is one whose work is canceled, which is an error.
    fn finish_left(&mut self) -> Result<()> {
        let Some(left) = self.left.take() else { return Ok(()) };
        let base = crate::cmd::links::LinkBase::file(self.path.as_deref());
        let mut doc = self.loaded.doc.clone();
        let taken = left.images.as_ref().map_or(Ok((vec![], false)), |policies| policies.open(&mut doc, self.loaded.icc_left_out));
        let (notes, changed) = match taken {
            Ok(taken) => taken,
            Err(e) => {
                self.left = Some(left);
                return Err(e);
            }
        };
        let (links, inks) = vectorcraft_doc::cancel::quiet(|| resolve_links(&mut doc, base, left.update_links, left.low_res_proxy_eps));
        if let Err(e) = vectorcraft_doc::cancel::check() {
            self.left = Some(left);
            return Err(e.into());
        }
        let read = std::mem::replace(&mut self.loaded.doc, doc);
        self.linked = inks.filter(|_| left.images.is_none()).map(|inks| {
            Box::new(LinkedInks {
                inks,
                doc: read.clone(),
                warnings: self.loaded.warnings.clone(),
                svg_placeholders: self.loaded.svg_placeholders.clone(),
                left: Left { update_links: left.update_links, low_res_proxy_eps: left.low_res_proxy_eps, images: None, shown_notes: vec![] },
            })
        });
        self.links = links;
        self.loaded.warnings.extend(notes.iter().cloned());
        let notes = [left.shown_notes, notes].concat();
        self.taken = left.images.map(|policies| Box::new(TakenImages { policies, doc: read, notes, policy_changed: self.policy_changed }));
        self.policy_changed |= changed;
        self.loaded.clear_resolved_link_warnings();
        if matches!(self.loaded.format.id, "dxf" | "dwg") {
            self.loaded.warnings.extend(super::dxfimport::missing_image_notes(&self.links.missing));
        }
        self.type_left = true;
        Ok(())
    }

    /// Take in the images of a raster image file from the pixels it was read with once more, when
    /// Color Settings changed since they were last taken in so that they come in otherwise. When the
    /// work is canceled, an error, the file stays as it is.
    fn take_images_again(&mut self) -> Result<()> {
        let Some(taken) = &mut self.taken else { return Ok(()) };
        let working = vectorcraft_color::cms::working_settings();
        let Some(now) = taken.changed(&working) else { return Ok(()) };
        let mut doc = taken.doc.clone();
        // The kept document shows its images as the CMYK policy it was read with says.
        doc.edit_nodes_where(|n| n.extras().embedded_profile, |n| n.extras_mut().embedded_profile = false);
        let mut notes = show_embedded_cmyk_profiles(&now, &mut doc);
        let (images, changed) = now.open(&mut doc, self.loaded.icc_left_out)?;
        notes.extend(images);
        self.loaded.doc = doc;
        self.loaded.warnings.retain(|w| !taken.notes.contains(w) && !notes.contains(w));
        self.loaded.warnings.extend(notes.iter().cloned());
        self.policy_changed = taken.policy_changed || changed;
        (taken.policies, taken.notes) = (now, notes);
        // The kept document's type is not laid out.
        self.type_left = true;
        Ok(())
    }

    /// Put a document tagged with a profile back as it was decoded, for [`Self::apply_answer`] to do
    /// the rest, when Color Settings changed since so that its policies can do otherwise with it.
    fn apply_policies_again(&mut self) {
        if let Some(tagged) = self.tagged.take_if(|tagged| tagged.changed()) {
            let TaggedDocument { doc, warnings, rest, .. } = *tagged;
            (self.loaded.doc, self.loaded.warnings, self.rest) = (doc, warnings, Some(rest));
        }
    }

    /// Put a raster image file back as it was decoded, waiting for its profile answer, when Color
    /// Settings changed since so that they ask about its image.
    fn wait_with_images(&mut self) {
        let working = vectorcraft_color::cms::working();
        let asks = self.profile_question(&working).is_some_and(|q| q.asked(working.settings()));
        if let Some(decoded) = self.decoded.take_if(|_| asks) {
            let DecodedImages { doc, warnings, rest } = *decoded;
            (self.loaded.doc, self.loaded.warnings, self.rest) = (doc, warnings, Some(rest));
            self.taken = None;
        }
    }

    /// The policies with the profile answer and the color mode `colorMode` asks for, once; the
    /// colors of a raster image file, the linked files and the type are left for
    /// [`Self::finish_read`].
    fn apply_answer(&mut self) -> Result<()> {
        let Some(rest) = self.rest else { return Ok(()) };
        // One snapshot of the working settings serves the reply and the policies, those of the
        // images included, and tells later whether they changed.
        let context = vectorcraft_color::cms::working();
        let working = context.settings().clone();
        // The question the answer was given to, for the reply's `profileChoice`.
        let question = self.decided.clone().or_else(|| self.profile_question(&context));
        let answered = match (&self.choice, &question) {
            (Some(c), Some(q)) if c.issue() == q.issue => Some(json!({ "issue": q.issue.id(), "model": q.to_json()["model"], "choice": c.id() })),
            _ => None,
        };
        let tagged = if answered.is_none() { TaggedDocument::of(&self.loaded.doc, &self.loaded.warnings, rest, context) } else { None };
        // A template asks nothing.
        let decoded = (self.loaded.format.raster && self.choice.is_none() && !self.as_template)
            .then(|| Box::new(DecodedImages { doc: self.loaded.doc.clone(), warnings: self.loaded.warnings.clone(), rest }));
        // A failure leaves the file waiting, unchanged.
        let (notes, changed) =
            crate::cmd::colormgmt::apply_open_policies_choosing(&mut self.loaded.doc, question.as_ref(), self.choice.as_ref(), &working)?;
        self.rest = None;
        self.linked = None;
        self.decoded = decoded;
        self.decided = question.clone().filter(|_| answered.is_some());
        self.answered = answered;
        self.loaded.warnings.extend(notes);
        self.policy_changed = changed;
        // The images of a raster image file, with the answer in the place of the policy it is about, for
        // the mode the document opens in, which it is converted to below.
        let mode = rest.color_mode.unwrap_or(self.loaded.doc.color_mode);
        let answer = ImageAnswer::of(question.as_ref(), self.choice.as_ref());
        let images = image_policies(&self.loaded, &working).map(|policies| policies.opening_in(mode).answered(answer));
        let shown_notes = images.as_ref().map(|images| show_embedded_cmyk_profiles(images, &mut self.loaded.doc)).unwrap_or_default();
        self.loaded.warnings.extend(shown_notes.iter().cloned());
        if let Some(mode) = rest.color_mode.filter(|m| *m != self.loaded.doc.color_mode) {
            let doc = &mut self.loaded.doc;
            let grays = self.opts.grays;
            vectorcraft_color::cms::with_active(super::super::colormgmt::doc_cms(doc), || {
                super::super::colormgmt::set_color_mode(doc, mode, true, None, grays);
            });
        }
        // A raster image file has its images taken in again instead ([`TakenImages`]).
        self.tagged = tagged.filter(|_| images.is_none());
        self.left = Some(Left { update_links: rest.update_links, low_res_proxy_eps: rest.low_res_proxy_eps, images, shown_notes });
        Ok(())
    }
}

/// The note for images whose inks became RGB and that couldn't be decoded again for the color settings of
/// their document: those of a raster image file or a drawing that opens, or a placed, embedded or
/// pasted one.
pub const OLD_INK_COLORS: &str =
    "the inks of the file's images couldn't be converted again for the document's color settings, so they keep the colors they were read with";

/// The note for the answer to use the CMYK profile of a file that opens as a CMYK document.
const KEPT_NOT_SHOWN: &str = "the CMYK profile the image embeds was kept, and its inks show through the working CMYK profile";

/// When `d`, read from a raster image file, opens as an RGB document and its images keep their CMYK
/// profiles by `policies` (File › Open and File › New from Template): its CMYK images set to show
/// their inks through the CMYK profile their file embeds
/// ([`vectorcraft_doc::NodeExtras::embedded_profile`]); their inks and profile stay as the file
/// has them, and the document is not assigned the profile. An image whose embedded profile can't
/// convert keeps showing its inks through the working CMYK profile, or the one the document is
/// assigned, with a note saying so → the notes, each once. Under other policies the images are left as
/// they are, and so are those of a document that opens in CMYK mode, which shows every image's inks
/// through its own profile, with a note when the answer to the file's question keeps their profile.
fn show_embedded_cmyk_profiles(policies: &ImagePolicies, d: &mut Document) -> Vec<String> {
    if !policies.own_profiles() {
        let chosen = policies.keeps_cmyk_profiles() && policies.chosen(true);
        let kept = chosen && d.images.values().any(|blob| blob.cmyk_icc_profile().is_some());
        return if kept { vec![KEPT_NOT_SHOWN.to_owned()] } else { Vec::new() };
    }
    let other = if d.color_profiles.cmyk.is_some() { super::imagepolicy::DOCUMENT_PROFILE } else { "working CMYK profile" };
    let (keys, notes) = super::imagepolicy::shown_through_own_profile(other, &d.images);
    if !keys.is_empty() {
        d.edit_nodes_where(|n| matches!(&n.kind, NodeKind::Image(im) if keys.contains(&im.key)), |n| n.extras_mut().embedded_profile = true);
    }
    notes
}

/// The PDF `name` (`bytes`, read from `path`) opened with `linkPages`: its pages as placed documents
/// linked to them ([`super::pdfimport::linked_pages`]), named after the file.
fn linked_pages(name: &str, bytes: &[u8], path: Option<&str>, opts: &LoadOptions) -> Result<Loaded> {
    let (mut doc, warnings) = super::pdfimport::linked_pages(name, bytes, path, opts)?;
    doc.title = file_name(name);
    let format = detect(name, bytes).ok_or_else(|| err(format!("can't open `{}`: not a PDF", file_name(name))))?;
    Ok(Loaded {
        visual_mismatch: false,
        doc,
        format,
        warnings,
        restored: false,
        converted: false,
        preview_only: false,
        eps_preview: false,
        editing_data: false,
        editor_copy: false,
        text_as: opts.text_as,
        native_pdf_compatible: None,
        native_has_preview: false,
        svg_physical_size: false,
        native_editable_eps: false,
        icc_left_out: false,
        image_profile: None,
        inks: None,
        layers_unread: false,
        svg_placeholders: vec![],
    })
}

/// The second half of [`open_bytes_with`] and [`open_template`]: open a file [`read_for_open`] or
/// [`read_for_template`] read as the new active document → `document.open`'s result. New art starts
/// with a template's default look.
/// A file still waiting for its profile answer ([`ReadFile::question`]) opens as its policy says.
/// The images of a raster image file, and a document tagged with a profile, follow the Color Settings
/// in force now: the policies are applied here when [`ReadFile::read_left`] says that this is still to
/// do.
pub fn open_read(s: &mut Session, mut file: ReadFile) -> Result<Value> {
    file.finish_read()?;
    let answered = file.answered.take();
    let mut r = open_loaded(s, file.loaded, file.links, file.path, &file.opts, file.as_template, file.policy_changed)?;
    attach_document_fonts(s, &mut r, file.document_fonts)?;
    if let Some(a) = answered {
        r["profileChoice"] = a;
    }
    if file.as_template {
        crate::cmd::newart::reset(s);
    }
    Ok(r)
}

/// Load fonts next to the file when enabled and measure its type in the available fonts, leaving out
/// the composite fonts it can't use. `redraw_dimensions` redraws those that aren't in the document's
/// color mode first, so that a read on a thread of its own waits there for the installed fonts and
/// adding the document finds none left. A cancellation during the font search leaves the dimensions,
/// the type and the warnings of `loaded` unchanged.
fn finish_type(
    loaded: &mut Loaded,
    path: Option<&str>,
    use_fonts: bool,
    redraw_dimensions: impl FnOnce(&mut Document),
) -> Result<Option<crate::cmd::documentfonts::Loaded>> {
    let db = FontDb::global();
    // The composite fonts the document opens with, not those of the document still in front, which can
    // be named like this one's fonts.
    crate::cmd::compositefonts::filter_loaded(&mut loaded.doc);
    let _composites = db.lend_document_composite_fonts(&loaded.doc.composite_fonts);
    let fonts = use_fonts.then(|| crate::cmd::documentfonts::load(&loaded.doc, path)).flatten();
    vectorcraft_doc::cancel::check()?;
    let fonts_loaded = fonts.as_ref().is_some_and(|(held, _, _)| held.is_some());
    if fonts_loaded {
        db.refresh_unavailable_notes(&mut loaded.warnings, &loaded.doc);
    }
    redraw_dimensions(&mut loaded.doc);
    let notes = Session::refresh_text_bounds_after_font_load(&mut loaded.doc, fonts_loaded);
    add_type_notes(&mut loaded.warnings, notes);
    Ok(fonts)
}

/// Add new notes from measuring type.
fn add_type_notes(warnings: &mut Vec<String>, notes: Vec<String>) {
    for note in notes {
        if !warnings.contains(&note) {
            warnings.push(note);
        }
    }
}

/// Keep the fonts with the opened document and report the search in the reply.
fn attach_document_fonts(s: &mut Session, reply: &mut Value, fonts: Option<crate::cmd::documentfonts::Loaded>) -> Result<()> {
    if let Some((held, looked, notes)) = fonts {
        if let Some(warnings) = reply["warnings"].as_array_mut() {
            warnings.extend(notes.into_iter().map(Value::String));
        }
        let st = s.doc_mut()?;
        st.looked_for_document_fonts = looked;
        st.document_fonts = held;
        if st.document_fonts.is_some() {
            reply["documentFonts"] = json!(crate::cmd::documentfonts::rows(st.document_fonts.as_ref()));
        }
    }
    Ok(())
}

/// File → New from Template: any readable file (at `path`, if it is one: its links are looked for
/// from there) as a new untitled document. New art starts with that document's default look, as in
/// a document File › New makes. SVG sizing follows the File Handling preference.
pub fn open_template(s: &mut Session, name: &str, bytes: &[u8], path: Option<&str>) -> Result<Value> {
    let file = read_for_template(name, bytes, path, &TemplatePrefs::of(&s.prefs))?;
    open_read(s, file)
}

/// The native document `bytes`, which something other than a file holds (a library), as a new
/// active document called `title`, without a file of its own and without unsaved changes →
/// [`open_bytes`]'s result.
pub(crate) fn open_stored(s: &mut Session, title: &str, bytes: &[u8]) -> Result<Value> {
    let opts = LoadOptions::default();
    let mut loaded = load_with("Stored.vectorcraft", bytes, &opts)?;
    if loaded.format.id != "vectorcraft" {
        return Err(err("not a VectorCraft document"));
    }
    loaded.doc.template = false;
    loaded.doc.title = title.to_string();
    loaded.doc.metadata.title = None;
    let base = crate::cmd::links::LinkBase::file(None);
    let (links, _) = resolve_links(&mut loaded.doc, base, s.prefs.update_links == "automatically", s.prefs.low_res_proxy_eps);
    vectorcraft_doc::cancel::check()?;
    loaded.clear_resolved_link_warnings();
    finish_type(&mut loaded, None, false, dimension::conform)?;
    open_loaded(s, loaded, links, None, &opts, false, false)
}

/// Make a loaded file the new active document; `links` is what became of its linked files, `opts`
/// are the options it was read with, and `policy_changed` says whether the color management
/// policies changed it (it then opens with unsaved changes).
fn open_loaded(
    s: &mut Session,
    loaded: Loaded,
    links: Resolved,
    path: Option<String>,
    opts: &LoadOptions,
    as_template: bool,
    policy_changed: bool,
) -> Result<Value> {
    let Loaded {
        mut doc,
        format,
        mut warnings,
        restored,
        converted,
        preview_only,
        native_pdf_compatible,
        native_has_preview,
        svg_physical_size,
        native_editable_eps,
        editing_data,
        editor_copy,
        text_as,
        ..
    } = loaded.with_grid_prefs(&s.prefs).with_unit_prefs(&s.prefs);
    let losses: Vec<String> = warnings.iter().filter(|w| is_loss_of(format.id, w)).cloned().collect();
    let source_path = path.clone().filter(|_| !losses.is_empty());
    // A template (saved by Save as Template, or an .ait, .vctemplate, .cdt or .dwt file) opens as a
    // new untitled document.
    let template = as_template || doc.template || matches!(format.id, "ait" | "template" | "cdt" | "dwt");
    if template {
        doc.template = false;
        doc.title = s.next_untitled();
        doc.metadata.title = None;
    }
    // A .ai (or .ait) another app wrote carries no open Layers rows we read: all of them start
    // closed, its top-level layers as its groups (#1475). Ours carry their own.
    if matches!(format.id, "ai" | "ait") && !restored && doc.layers_open.is_none() {
        doc.layers_open = Some(vec![]);
    }
    // Save writes the file back only in a format it writes, only a whole PDF (see
    // [`LoadOptions::is_partial`]), and a .ai file only when it carried the native document (Save
    // writes .ai that way).
    let partial = format.id == "pdf" && opts.is_partial();
    let lossy_ai = format.id == "ai" && !restored;
    let read_from = path.clone();
    let path = path.filter(|_| !template && !partial && !lossy_ai && SAVE_FORMATS.contains(&format.id));
    let saves_back = path.is_some();
    let converted = saves_back && converted && s.prefs.append_converted;
    let index = s.add_document(doc, path);
    let st = s.doc_mut()?;
    if policy_changed {
        st.mark_unsaved();
    }
    if let Some(pdf) = native_pdf_compatible {
        st.save_options.insert("pdfCompatible".into(), json!(pdf));
    }
    if native_has_preview {
        st.save_options.insert("preview".into(), json!(true));
    }
    if matches!(format.id, "svg" | "svgz") {
        st.svg_open_sizing = opts.svg_sizing;
        st.svg_open_restored = restored;
        st.svg_open_physical = restored && svg_physical_size;
    }
    if saves_back {
        st.format = format.id;
        if native_editable_eps {
            st.save_options.insert("editableEps".into(), json!(true));
        }
        if matches!(format.id, "svg" | "svgz") {
            if restored {
                // An SVG reopened as the full document keeps Preserve Editing (#3867).
                st.save_options.insert("preserveEditing".into(), json!(true));
                if svg_physical_size {
                    st.save_options.insert("units".into(), json!("pt"));
                }
            } else if opts.svg_sizing == vectorcraft_svg::ImportSizing::Standard {
                // Give the Save Options dialog a physical size even if the last export used Responsive.
                st.save_options.insert("responsive".into(), json!(false));
                if st.doc.units.svg_unit().is_none() {
                    st.save_options.insert("units".into(), json!("pt"));
                }
            }
        }
    }
    st.converted = converted;
    st.imported_from = source_path;
    st.import_losses = losses;
    st.links_from = read_from;
    st.opened_text_as = text_as;
    st.preview_only = preview_only;
    // Pages opened as links show the file's own text, and a PDF part that can't be read may leave
    // the editor's copy alone.
    st.opened_from_pdf_content = format.id == "pdf" && !restored && !editing_data && !editor_copy && !opts.link_pages;
    let opened = &s.documents()[index];
    let (title, file_info_title, uid) = (opened.title(), opened.doc.info_title().to_string(), opened.uid);
    s.note_plugin_event(vectorcraft_plugins::Event::DocumentOpened, uid);
    warnings.extend(links.warnings.iter().cloned());
    Ok(super::merge(
        json!({ "index": index, "title": title, "fileInfoTitle": file_info_title, "format": format.id, "warnings": warnings, "restored": restored }),
        links.to_json(),
    ))
}

/// A file named by a command's params: `{path}` (read from disk) or `{name, dataBase64}`.
pub(crate) struct Source<'a> {
    /// The path, or the given name (default "Untitled"): for the extension and the title.
    pub name: &'a str,
    pub bytes: Vec<u8>,
    pub path: Option<&'a str>,
}

/// The file `p` names for command `cmd` (see [`Source`]).
pub(crate) fn source<'a>(p: &'a Value, cmd: &str) -> Result<Source<'a>> {
    match (str_param(p, "path"), str_param(p, "dataBase64")) {
        (Some(path), _) => Ok(Source { name: path, bytes: read_file(path)?, path: Some(path) }),
        (None, Some(b64)) => {
            let bytes = vectorcraft_format::base64_decode(b64).ok_or_else(|| bad(cmd, "bad base64"))?;
            Ok(Source { name: str_param(p, "name").unwrap_or("Untitled"), bytes, path: None })
        }
        _ => Err(bad(cmd, "give path, or name and dataBase64")),
    }
}

pub(super) fn open(s: &mut Session, p: &Value) -> Result<Value> {
    // A file only an importer plug-in reads is read up to the importer's input limit.
    let src = match str_param(p, "path") {
        Some(path) => Source { name: path, bytes: super::importer::read_path(path, p)?, path: Some(path) },
        None => {
            super::importer::check_data(p)?;
            source(p, "document.open")?
        }
    };
    let given = |keys: &[&str]| keys.iter().any(|k| p.get(*k).is_some_and(|v| !v.is_null()));
    let (options, aliases) = (given(&["page", "cropTo"]), given(&["pages", "crop"]));
    let cad_options = given(&["dxf"]);
    if crate::file_access::in_script_command() && (options || aliases || cad_options) {
        // PDF and CAD open options are for the built-in readers. `linkPages` uses the
        // built-in reader before any importer.
        let link_pages = p.get("linkPages").and_then(Value::as_bool) == Some(true);
        let built_in = link_pages || super::importer::pick(src.name, &src.bytes, p)?.is_none();
        let format = detect(src.name, &src.bytes).map(|f| f.id);
        let pdf = built_in && (!options || (matches!(format, Some("pdf" | "ai" | "ait")) && !vectorcraft_pdf::is_postscript(&src.bytes)));
        if (options || aliases) && !pdf {
            return Err(bad("document.open", "PDF open options require a PDF file"));
        }
        if cad_options && (!built_in || !matches!(format, Some("dxf" | "dwg" | "dwt"))) {
            return Err(bad("document.open", "AutoCAD open options require a DXF or DWG file"));
        }
    }
    // A relative path is the file in the working directory: its folder is where relative links
    // are found (a bare file name has no folder of its own).
    let path = src.path.map(super::absolute_path);
    open_bytes_with(s, path.as_deref().unwrap_or(src.name), &src.bytes, path.clone(), p)
}

pub(super) fn new_from_template(s: &mut Session, p: &Value) -> Result<Value> {
    let src = match str_param(p, "path") {
        Some(path) => Source { name: path, bytes: super::read_document_file(path)?, path: Some(path) },
        None => {
            if let Some(data) = str_param(p, "dataBase64") {
                super::check_document_data(str_param(p, "name").unwrap_or("Untitled"), data, super::freehand_input_limit())?;
            }
            source(p, "file.newFromTemplate")?
        }
    };
    let path = src.path.map(super::absolute_path);
    open_template(s, path.as_deref().unwrap_or(src.name), &src.bytes, path.as_deref())
}

/// The most memory decoding one image may take: a 60 in print sheet at 300 ppi (18000 × 6600 px)
/// is ~475 MB as RGBA, past the decoder's 512 MB default once it is converted. The web app keeps
/// that default: wasm32 has 4 GB to address and aborts when an allocation fails.
pub(crate) use vectorcraft_doc::MAX_RASTER_ALLOC;

/// What to say of encoded image `bytes` that need more than [`MAX_RASTER_ALLOC`] to decode,
/// counted as RGBA (4 bytes a pixel) or as the decoder gives them when that is more (its header
/// says so; the pixels aren't read): Open, Place and the Links panel say it ([`size_note`], #1479).
/// `None` for images within the allowance, and for bytes that aren't an image.
pub(crate) fn too_large_note(bytes: &[u8]) -> Option<String> {
    if let Some((w, h)) = vectorcraft_doc::cmyk::oversized_tiff(bytes) {
        return Some(format!("an image of {w} × {h} pixels is too large to draw"));
    }
    let (format, w, h, per_pixel) = header_layout(bytes)?;
    // The allowance also counts the pixels as RGBA: an image of fewer than 4 bytes a pixel (gray,
    // gray with alpha, RGB) takes more than the decoder counts (#1717).
    let rgba_over = u64::from(w) * u64::from(h) > MAX_RASTER_ALLOC / 4;
    let samples_over = (u64::from(w) * u64::from(h)).saturating_mul(per_pixel) > MAX_RASTER_ALLOC;
    // The renderer can stream a non-interlaced PNG a row at a time when those buffers fit. Its
    // full decoded byte count can exceed the allowance even though drawing it at native size is
    // safe; use the renderer's decision for that case instead of warning from total_bytes alone.
    let png_streams_at_size = samples_over && format == craft_image_codecs::Format::Png && vectorcraft_render::reduced_size(bytes) == Some((w, h));
    (rgba_over || (samples_over && !png_streams_at_size)).then(|| format!("an image of {w} × {h} pixels is too large to draw"))
}

/// What Open, Place and the Links panel say of encoded image `bytes` that [`too_large_note`] is
/// said of: that the image is shown at reduced size when the renderer decodes it smaller
/// ([`vectorcraft_render::reduced_size`]), nothing when the renderer reads it at its own size a
/// row at a time, otherwise that note. Returns `None` when [`too_large_note`] returns `None`.
pub(crate) fn size_note(bytes: &[u8]) -> Option<String> {
    let note = too_large_note(bytes)?;
    let Some(drawn) = vectorcraft_render::reduced_size(bytes) else { return Some(note) };
    let (w, h) = vectorcraft_doc::header_size(bytes)?;
    (drawn != (w, h)).then(|| format!("an image of {w} × {h} pixels is shown at reduced size"))
}

/// Whether `bytes` start as a file in a format [`raster_image`] reads, whether or not the rest of
/// it can be decoded.
pub(crate) fn is_raster_image(bytes: &[u8]) -> bool {
    super::pcraftread::is_pcraft(bytes)
        || psdread::is_psd(bytes)
        || jxlread::is_jxl(bytes)
        || super::jp2read::is_jpeg2000(bytes)
        || super::heifread::is_heif(bytes)
        || super::avifread::is_avif(bytes)
        || super::pxrread::is_pxr(bytes)
        || craft_image_codecs::detect(bytes).is_some()
        || super::tgaread::is_targa(bytes)
        || super::pcxread::is_pcx(bytes)
}

/// Decode an image's header (and, for formats stored as PNG, its pixels). CMYK TIFFs are kept as
/// they are, with their ink amounts ([`ImageBlob::cmyk`]), except that ones storing one plane per
/// ink are written again with their inks together ([`vectorcraft_doc::cmyk::stored_cmyk_tiff`]);
/// CMYK TIFFs with an alpha channel, which the decoder can't read, become RGBA through the CMYK
/// profile they embed or, without a usable one, the active color settings' CMYK, whichever of their
/// extra channels is the alpha ([`vectorcraft_doc::cmyk::extra_samples_tiff_srgb`]). Opaque CMYK
/// PSD/PSB merged images retain 8- or 16-bit inks and their CMYK ICC profile as TIFF, within the
/// native CMYK pixel and allocation limits; other CMYK composites use the RGBA decoder's allocation
/// limit and convert as those TIFFs do. 8- and 16-bit gray and RGB ones keep the gray or RGB ICC
/// profile their file embeds, 32-bit RGB ones can carry one made from it, and 32-bit gray ones carry
/// none ([`psdread::decode_tagged`]).
/// 1-bit TIFFs compressed with CCITT Group 3, which the decoder can't read either, become RGBA
/// too ([`vectorcraft_doc::cmyk::group3_tiff_rgba`]).
/// Grayscale TIFFs with an alpha channel or other extra channels, which the decoder can't read
/// either, become RGBA too, whether they store their channels together or one plane per channel.
/// A PCX file is recognized by its header ([`super::pcxread::is_pcx`]) and read by
/// [`super::pcxread::decode`], which refuses an image past [`MAX_RASTER_ALLOC`] before decoding.
/// A Pixar picture file is recognized by its magic number ([`super::pxrread::is_pxr`]) and read by
/// [`super::pxrread::decode`], which does the same.
/// A HEIC or HEIF file is recognized by its `ftyp` brands ([`super::heifread::is_heif`]) and read
/// by [`super::heifread::decode`], which does the same. Its RGB samples, and those of a JPEG 2000
/// file ([`super::jp2read::decode`]), keep their numbers and the RGB ICC profile they are in.
/// An AVIF file is recognized by its `ftyp` brands ([`super::avifread::is_avif`]) and read by
/// [`super::avifread::decode`], which does the same; its EXIF resolution sizes it.
/// A Targa file, which starts with no signature, is recognized by its header
/// ([`super::tgaread::is_targa`]) and becomes RGBA with the transparency it stores
/// ([`super::tgaread::fix_alpha`]). An image stored as PNG whose decoded samples, or whose pixels
/// as RGBA, need more than [`MAX_RASTER_ALLOC`] is refused as too large to draw.
/// A TIFF with more strips or tiles than the decoder can count
/// ([`vectorcraft_doc::cmyk::oversized_tiff`]) is refused as too large to draw. JPEG XL images are
/// read with [`jxlread`] and stored as PNG, with the ICC profile their colors are left in.
/// A PNG, JPEG, GIF, WebP or TIFF whose orientation ([`vectorcraft_doc::cmyk::exif_orientation`]) turns or flips it is
/// stored as it is shown, with its resolution's axes swapped when it turns a quarter; a CMYK JPEG
/// or TIFF keeps its inks at the 8 or 16 bits the file has, or at 16 bits when its samples are
/// deeper, and keeps its CMYK ICC profile as a CMYK TIFF
/// ([`vectorcraft_doc::cmyk::turned_cmyk`]). An image the decoder reads and that is stored as
/// PNG keeps its gray or RGB samples at 8 or 16 bits, and the gray or RGB ICC profile they are in;
/// other samples become 8-bit RGBA. A PSD/PSB composite's stored image keeps its imported
/// clipping path ([`image_clip`]), and a PNG or TIFF that keeps such a path (as Unembed writes
/// it) is read with that path. An opaque RGB TIFF can recover transparency from a single
/// Photoshop layer when that layer reproduces its stored composite over white.
/// A `.pcraft` document is read by [`super::pcraftread::image`].
pub fn raster_image(bytes: &[u8]) -> Result<RasterImage> {
    read_raster(bytes, None)
}

/// [`raster_image`] of `file`. A PNG, JPEG, GIF or WebP image that keeps its own bytes shares
/// `file` instead of copying it.
pub(super) fn raster_image_shared(file: &std::sync::Arc<Vec<u8>>) -> Result<RasterImage> {
    read_raster(file, Some(file))
}

/// [`raster_image`] of `bytes`, which `shared` holds when the image may keep them without a copy.
fn read_raster(bytes: &[u8], shared: Option<&std::sync::Arc<Vec<u8>>>) -> Result<RasterImage> {
    if super::pcraftread::is_pcraft(bytes) {
        return super::pcraftread::image(bytes);
    }
    let ppi = super::ppi::resolution(bytes);
    if let Some((w, h)) = vectorcraft_doc::cmyk::oversized_tiff(bytes) {
        return Err(err(format!("an image of {w} × {h} pixels is too large to draw")));
    }
    if psdread::is_psd(bytes) {
        if let Some(mut native) = psdread::decode_cmyk(bytes, MAX_RASTER_ALLOC).map_err(err)? {
            native.meta.dpi = ppi.map(|(x, y)| (x as f32, y as f32));
            let clip = psdread::clipping_path(bytes).and_then(|path| {
                let json = serde_json::to_string(&path).ok().filter(|j| j.len() <= MAX_PNG_CLIP)?;
                native.meta.text.push(("Description".into(), format!("{CLIP_KEYWORD}\n{json}")));
                Some((path, craft_geom::FillRule::EvenOdd))
            });
            let data =
                craft_image_codecs::encode(&native, craft_image_codecs::Format::Tiff, &craft_image_codecs::EncodeOptions::default()).map_err(err)?;
            let mut img = stored(data, "image/tiff", native.dimensions(), ppi)?;
            img.clip = clip;
            return Ok(img);
        }
        let (img, icc) = psdread::decode_tagged(bytes, MAX_RASTER_ALLOC).map_err(err)?;
        let mut img = samples_png(img, icc, ppi)?;
        img.note = psdread::is_multichannel(bytes).then(|| psdread::MULTICHANNEL_NOTE.into());
        return Ok(png_with_clip(img, psdread::clipping_path(bytes)));
    }
    if jxlread::is_jxl(bytes) {
        let (img, icc, orientation) = jxlread::decode(bytes, MAX_RASTER_ALLOC).map_err(err)?;
        return as_png(img, icc, jxlread::oriented_resolution(ppi, orientation));
    }
    if super::jp2read::is_jpeg2000(bytes) {
        let (img, icc) = super::jp2read::decode(bytes, MAX_RASTER_ALLOC).map_err(err)?;
        return samples_png(img.into(), icc, ppi);
    }
    if super::heifread::is_heif(bytes) {
        // The EXIF resolution describes the stored pixels; a quarter turn swaps its axes.
        let ppi = ppi.map(|(x, y)| if super::heifread::quarter_turned(bytes) { (y, x) } else { (x, y) });
        let (img, icc) = super::heifread::decode(bytes, MAX_RASTER_ALLOC).map_err(err)?;
        return samples_png(img.into(), icc, ppi);
    }
    if super::avifread::is_avif(bytes) {
        // The resolution is read from the EXIF item the decoder finds, with the container's turn.
        let (img, avif_ppi) = super::avifread::decode(bytes, MAX_RASTER_ALLOC).map_err(err)?;
        return as_png(img, None, avif_ppi);
    }
    if super::pxrread::is_pxr(bytes) {
        return as_png(super::pxrread::decode(bytes, MAX_RASTER_ALLOC).map_err(err)?, None, ppi);
    }
    let mut detected = craft_image_codecs::detect(bytes);
    if detected.is_none() && super::tgaread::is_targa(bytes) {
        detected = Some(craft_image_codecs::Format::Tga);
    }
    if (detected.is_none() || detected == Some(craft_image_codecs::Format::Pcx)) && super::pcxread::is_pcx(bytes) {
        return as_png(super::pcxread::decode(bytes, MAX_RASTER_ALLOC).map_err(err)?, None, ppi);
    }
    let kind = detected.ok_or_else(|| err("not an image VectorCraft reads (see document.formats)"))?;
    let f = image_format(kind).ok_or_else(|| err(format!("{kind:?} images can't be opened (see document.formats)")))?;
    // A photo whose EXIF orientation turns or flips it (a camera held upright) is stored as it is
    // seen, so it places the way it was taken (#4284); the others keep their own bytes.
    let orientation = matches!(f.id, "png" | "jpg" | "gif" | "webp" | "tiff").then(|| vectorcraft_doc::cmyk::exif_orientation(bytes)).flatten();
    let turned = orientation.is_some();
    // The resolution describes the stored pixels; a quarter turn swaps its axes.
    let quarter = orientation.is_some_and(|o| o.to_exif() >= 5);
    let shown_ppi = ppi.map(|(x, y)| if quarter { (y, x) } else { (x, y) });
    if let Some(orientation) = orientation.filter(|_| matches!(f.id, "jpg" | "tiff"))
        && let Some((tiff, size)) = vectorcraft_doc::cmyk::turned_cmyk(bytes, orientation, shown_ppi).map_err(err)?
    {
        return Ok(cmyk_written_again(stored(tiff, "image/tiff", size, shown_ppi)?, bytes));
    }
    let kept = match f.id {
        _ if turned => None,
        "png" | "jpg" | "gif" | "webp" => Some(shared.cloned().unwrap_or_else(|| bytes.to_vec().into())),
        "tiff" => vectorcraft_doc::cmyk::stored_cmyk_tiff(bytes, ppi).map_err(err)?.map(Into::into),
        _ => None,
    };
    if let Some(kept) = kept {
        let size = vectorcraft_doc::header_size(bytes).ok_or_else(|| err("the image's size can't be read"))?;
        let img = stored(kept, f.mime, size, ppi)?;
        // A TIFF kept here is a CMYK one.
        return Ok(if f.id == "tiff" { cmyk_written_again(img, bytes) } else { img });
    }
    let extra_samples = || vectorcraft_doc::cmyk::extra_samples_tiff_srgb(bytes);
    // The ICC profile of the samples the image decoder reads; the other readers give sRGB pixels.
    let mut icc = None;
    let mut img = match (f.id == "tiff").then(extra_samples).transpose().map_err(err)?.flatten() {
        Some(img) => image::DynamicImage::ImageRgba8(img),
        None => match (f.id == "tiff").then(|| vectorcraft_doc::cmyk::group3_tiff_rgba(bytes)).flatten() {
            Some(read) => image::DynamicImage::ImageRgba8(read.map_err(err)?),
            None => {
                // The allowance counts the decoded samples and the RGBA pixels they become (#1717).
                // A Targa file's size is read from its header, which no signature points a probe at.
                let tga = || (kind == craft_image_codecs::Format::Tga).then(|| super::tgaread::size(bytes)).flatten().map(|(w, h)| (w, h, 4));
                let (w, h, per_pixel) =
                    vectorcraft_doc::decode::decoded_layout(bytes, kind).or_else(tga).ok_or_else(|| err("the image's size can't be read"))?;
                let pixels = u64::from(w) * u64::from(h);
                if pixels.saturating_mul(per_pixel) > MAX_RASTER_ALLOC || pixels * 4 > MAX_RASTER_ALLOC {
                    return Err(err(format!("an image of {w} × {h} pixels is too large to draw")));
                }
                let (img, profile) = if f.id == "tiff" {
                    let ((img, profile), photoshop) =
                        vectorcraft_doc::decode::decode_tiff_with_photoshop_layers(bytes, MAX_RASTER_ALLOC).map_err(err)?;
                    let restored = match (&img, photoshop.as_ref()) {
                        (image::DynamicImage::ImageRgb8(flat), Some(photoshop)) => {
                            psdread::tiff_layer_transparency(flat, &photoshop.layers, photoshop.image_resources.as_deref(), MAX_RASTER_ALLOC)
                        }
                        _ => None,
                    };
                    (restored.map_or(img, image::DynamicImage::ImageRgba8), profile)
                } else {
                    vectorcraft_doc::decode::decode_image(kind, bytes, MAX_RASTER_ALLOC).map_err(err)?
                };
                // A profile the decoder can't read leaves the image without one. A TIFF's profile is
                // read by the TIFF reader, as before, which reads the first page of a file that is not
                // a BigTIFF. That of a BigTIFF, or of a later page, shown when the first is a reduced
                // copy, is the decoder's.
                let first_page = || craft_image_codecs::tiff_info(bytes).is_ok_and(|info| !info.big_tiff && info.default_page() == Some(0));
                icc = if f.id == "tiff" && first_page() { vectorcraft_doc::cmyk::tiff_icc_profile(bytes) } else { profile };
                img
            }
        },
    };
    img.apply_orientation(orientation.unwrap_or(image::metadata::Orientation::NoTransforms));
    if f.id == "tga" {
        let mut img = img.into_rgba8();
        super::tgaread::fix_alpha(bytes, &mut img);
        return as_png(img, None, shown_ppi);
    }
    use image::DynamicImage as D;
    let img = match img {
        D::ImageLuma8(_) | D::ImageLumaA8(_) | D::ImageRgb8(_) | D::ImageRgba8(_) => img,
        D::ImageLuma16(_) | D::ImageLumaA16(_) | D::ImageRgb16(_) | D::ImageRgba16(_) => img,
        other => D::ImageRgba8(other.into_rgba8()),
    };
    samples_png(img, icc, shown_ppi)
}

/// [`as_png`] of `img`, leaving out an ICC profile `icc` its PNG can't carry ([`png_takes_icc`],
/// [`RasterImage::icc_left_out`]).
pub(crate) fn samples_png(img: image::DynamicImage, icc: Option<Vec<u8>>, ppi: Option<(f64, f64)>) -> Result<RasterImage> {
    let icc = icc.filter(|icc| !icc.is_empty());
    let icc_left_out = img.color().has_color() && icc.as_ref().is_some_and(|icc| !png_takes_icc(&img, icc));
    let icc = icc.filter(|icc| png_takes_icc(&img, icc));
    Ok(RasterImage { icc_left_out, ..as_png(img, icc, ppi)? })
}

/// `img`, made from CMYK JPEG or TIFF `file`, noting whether it leaves out the ICC profile the file
/// embeds ([`RasterImage::icc_left_out`]).
fn cmyk_written_again(img: RasterImage, file: &[u8]) -> RasterImage {
    let embedded = || {
        let jpeg = file.starts_with(&[0xFF, 0xD8]);
        if jpeg { craft_image_codecs::jpeg_inks::jpeg_icc_profile(file) } else { vectorcraft_doc::cmyk::tiff_icc_profile(file) }
    };
    let icc_left_out = img.blob.icc_of_cmyk_image().is_none() && embedded().is_some_and(|icc| !icc.is_empty());
    RasterImage { icc_left_out, ..img }
}

/// Can a PNG of `img`'s samples carry ICC profile `icc`? Its color space must be the samples':
/// `GRAY` for gray samples, `RGB ` for RGB ones.
fn png_takes_icc(img: &image::DynamicImage, icc: &[u8]) -> bool {
    let want = if img.color().has_color() { *b"RGB " } else { *b"GRAY" };
    vectorcraft_doc::cmyk::icc_color_space(icc) == Some(want)
}

/// `img` stored as a PNG that keeps the file's resolution and carries `icc`, the ICC profile its
/// colors are in. `img` has samples a PNG holds: 8 or 16 bits of gray or RGB, with or without alpha.
pub(super) fn as_png(img: impl Into<image::DynamicImage>, icc: Option<Vec<u8>>, ppi: Option<(f64, f64)>) -> Result<RasterImage> {
    use image::ImageEncoder as _;
    let img: image::DynamicImage = img.into();
    let size = (img.width(), img.height());
    let mut png = Vec::new();
    let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
    if let Some(icc) = icc {
        encoder.set_icc_profile(icc).map_err(err)?;
    }
    img.write_with_encoder(encoder).map_err(err)?;
    let png = match ppi {
        Some(r) => super::ppi::with_png_resolution(&png, r),
        None => png,
    };
    stored(png, "image/png", size, ppi)
}

/// Decoded pixels `img` stored as a PNG, without a resolution or an ICC profile. An image whose
/// pixels as RGBA need more than [`MAX_RASTER_ALLOC`] is refused as too large to draw.
pub(crate) fn pixels_png(img: &image::DynamicImage) -> Result<RasterImage> {
    let (w, h) = (img.width(), img.height());
    if u64::from(w) * u64::from(h) * 4 > MAX_RASTER_ALLOC {
        return Err(err(format!("an image of {w} × {h} pixels is too large to draw")));
    }
    let mut png = Vec::new();
    img.write_with_encoder(image::codecs::png::PngEncoder::new(&mut png)).map_err(err)?;
    stored(png, "image/png", (w, h), None)
}

/// Effect › Distort › Glass › Load Texture…: encoded image `bytes`, in any format [`raster_image`]
/// reads, as the `textureImage` Glass stores ([`LoadedTexture::to_stored`]). The pixels are decoded
/// within [`MAX_RASTER_ALLOC`], counted as RGBA, as the renderer decodes them (#1717). A texture has
/// no profile: gray and RGB samples are converted to sRGB from the one the image embeds, and a CMYK
/// image is converted with the active color settings.
pub fn texture_image(bytes: &[u8]) -> Result<String> {
    if let Some(note) = too_large_note(bytes) {
        return Err(err(note));
    }
    let RasterImage { blob, width, height, .. } = raster_image(bytes)?;
    // The allowance counts the pixels as RGBA: a gray image takes four times its file's samples (#1717).
    if u64::from(width) * u64::from(height) * 4 > MAX_RASTER_ALLOC {
        return Err(err(format!("an image of {width} × {height} pixels is too large to draw")));
    }
    let texture = match blob.try_cmyk().map_err(err)? {
        Some(inks) => {
            let cms = vectorcraft_color::cms::active();
            let rgba: Vec<u8> = (inks.data.as_chunks::<4>().0.iter())
                .flat_map(|c| {
                    let rgb = cms.cmyk_to_srgb(c.map(|v| f32::from(v) / 255.0), false);
                    let [r, g, b] = rgb.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
                    [r, g, b, 255]
                })
                .collect();
            LoadedTexture::from_rgba(inks.width, inks.height, &rgba)
        }
        None => {
            let kind = craft_image_codecs::detect(&blob.bytes).ok_or_else(|| err("the image can't be read as a texture"))?;
            let (img, icc) = vectorcraft_doc::decode::decode_image(kind, &blob.bytes, MAX_RASTER_ALLOC).map_err(err)?;
            let img = vectorcraft_doc::source_icc::in_srgb(img, icc.as_deref()).into_rgba8();
            LoadedTexture::from_rgba(img.width(), img.height(), img.as_raw())
        }
    };
    texture.and_then(|t| t.to_stored()).ok_or_else(|| err("the image can't be read as a texture"))
}

/// An image's encoded `bytes`, `width` × `height` pixels, ready to embed, with the clipping path a
/// PNG or TIFF made from a PSD or PSB file keeps ([`image_clip`]).
pub(super) fn stored(
    bytes: impl Into<std::sync::Arc<Vec<u8>>>,
    mime: &'static str,
    (width, height): (u32, u32),
    ppi: Option<(f64, f64)>,
) -> Result<RasterImage> {
    if width == 0 || height == 0 {
        return Err(err("the image is empty"));
    }
    let blob = ImageBlob { bytes: bytes.into(), ..ImageBlob::new(mime, Vec::new()) };
    let clip = image_clip(&blob).map(|path| (path, craft_geom::FillRule::EvenOdd));
    Ok(RasterImage { key: blob.content_key(), blob, width, height, ppi, clip, note: None, icc_left_out: false, embedded_profile: None })
}

/// The keyword of the PNG text chunk holding the clipping path of the file a PNG was made from
/// ([`png_with_clip`]).
pub(super) const CLIP_KEYWORD: &str = "VectorCraft clip";

/// Longest clipping path a PNG keeps (bytes of its JSON).
pub(super) const MAX_PNG_CLIP: usize = 16 << 20;

/// `img`, a PNG made from a PSD or PSB file, with `clip`, the clipping path that file names in the
/// image's pixel space (even-odd): the image keeps it, and its PNG keeps it in a text chunk, so the
/// Links commands know a clip group of that path as the file's ([`png_clip`]). A path whose JSON is
/// longer than [`MAX_PNG_CLIP`] is left out, and the image comes in unclipped.
pub(super) fn png_with_clip(mut img: RasterImage, clip: Option<craft_geom::PathData>) -> RasterImage {
    let Some(clip) = clip else { return img };
    let Some(json) = serde_json::to_string(&clip).ok().filter(|j| j.len() <= MAX_PNG_CLIP) else { return img };
    let png = vectorcraft_render::encode::png::with_text(img.blob.bytes.to_vec(), &[(CLIP_KEYWORD, json.into())]);
    img.blob = ImageBlob::new("image/png", png);
    img.key = img.blob.content_key();
    img.clip = Some((clip, craft_geom::FillRule::EvenOdd));
    img
}

/// The clipping path a PNG made from a PSD or PSB file keeps ([`png_with_clip`]), in its pixel
/// space; `None` for other images, and for a text chunk longer than [`MAX_PNG_CLIP`] or a path
/// past [`craft_geom::path::MAX_READ_ANCHORS`]. Reads only the chunks before the image data.
pub(crate) fn png_clip(png: &[u8]) -> Option<craft_geom::PathData> {
    png_text_clip(png, CLIP_KEYWORD)
}

/// The keyword of the PNG text chunk in which a linked DCS image's preview keeps the clipping path
/// of its file ([`preview_with_clip`]), drawn under the nonzero rule. Place and Open do not read it.
const DCS_CLIP_KEYWORD: &str = "VectorCraft DCS clip";

/// The clipping path a linked DCS image's preview keeps ([`preview_with_clip`]), in the file's
/// pixel space, while `blob` is that preview; `None` for other images, and past the limits
/// [`png_clip`] reads within.
pub(crate) fn preview_dcs_clip(blob: &ImageBlob) -> Option<craft_geom::PathData> {
    (blob.is_proxy() && blob.mime == "image/png").then(|| png_text_clip(&blob.bytes, DCS_CLIP_KEYWORD)).flatten()
}

/// The clipping path in PNG `png`'s text chunk of `keyword`, as [`png_clip`] reads it.
fn png_text_clip(png: &[u8], keyword: &str) -> Option<craft_geom::PathData> {
    let json = png_text(png, keyword).filter(|json| json.len() <= MAX_PNG_CLIP)?;
    craft_geom::path::with_anchor_budget(craft_geom::path::MAX_READ_ANCHORS, || serde_json::from_slice(json).ok())
}

fn png_text<'a>(png: &'a [u8], keyword: &str) -> Option<&'a [u8]> {
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let keyword = [keyword.as_bytes(), &[0]].concat();
    super::ppi::png_chunks(png)
        .take_while(|(ty, _)| *ty != b"IDAT")
        .find_map(|(ty, data)| data.strip_prefix(keyword.as_slice()).filter(|_| ty == b"tEXt"))
}

/// The sidecar timestamps recorded in a DCS preview, in TIFF plate-file order. They allow a later
/// copy to be checked against the original image key even when the filesystem timestamps differ.
const DCS_STAMPS_KEYWORD: &str = "VectorCraft DCS plate timestamps";
const DCS_KEY_KEYWORD: &str = "VectorCraft DCS image key";

/// Distinguish a legacy preview from one with unreadable plate identity metadata.
pub(crate) fn has_dcs_identity(png: &[u8]) -> bool {
    png_text(png, DCS_KEY_KEYWORD).is_some() || png_text(png, DCS_STAMPS_KEYWORD).is_some()
}

/// A pasted DCS image's full TIFF key after plate renames, independent of its resource name.
pub(crate) fn preview_dcs_key(png: &[u8]) -> Option<&str> {
    let key = std::str::from_utf8(png_text(png, DCS_KEY_KEYWORD)?).ok()?;
    (key.len() == 19 && key.strip_prefix("img")?.bytes().all(|b| b.is_ascii_hexdigit())).then_some(key)
}

pub(crate) fn preview_with_dcs_key(mut blob: ImageBlob) -> ImageBlob {
    if let Some(proxy) = &blob.proxy {
        let key = blob.content_key();
        if preview_dcs_key(proxy) != Some(key.as_str()) {
            let mut entries = vec![(DCS_KEY_KEYWORD, key.into())];
            entries.extend(dcs_stamp_text(&blob));
            blob.proxy = Some(std::sync::Arc::new(vectorcraft_render::encode::png::with_text(proxy.to_vec(), &entries)));
        }
    }
    blob
}

fn dcs_stamp_text(blob: &ImageBlob) -> Option<(&'static str, std::borrow::Cow<'static, str>)> {
    let stamps: Vec<_> = blob.plate_files().into_iter().map(|f| f.modified).collect();
    if stamps.is_empty() {
        return None;
    }
    Some((DCS_STAMPS_KEYWORD, serde_json::to_string(&stamps).ok()?.into()))
}

pub(crate) fn preview_dcs_stamps(png: &[u8]) -> Option<Vec<u64>> {
    let text = png_text(png, DCS_STAMPS_KEYWORD).filter(|text| text.len() <= 8192)?;
    serde_json::from_slice(text).ok()
}

/// The imported clipping-path marker in a stored PNG or CMYK TIFF, within the path budget.
pub(crate) fn image_clip(blob: &ImageBlob) -> Option<craft_geom::PathData> {
    if blob.mime == "image/png" {
        return png_clip(&blob.bytes);
    }
    if blob.mime != "image/tiff" {
        return None;
    }
    use tiff::tags::{Tag, Type, ValueBuffer};
    let mut d = tiff::decoder::Decoder::new(std::io::Cursor::new(blob.bytes.as_slice())).ok()?;
    let mut ifd = d.image_ifd();
    let entry = ifd.find_entry(Tag::ImageDescription)?;
    if entry.field_type() != Type::ASCII || entry.count() > (MAX_PNG_CLIP + CLIP_KEYWORD.len() + 2) as u64 {
        return None;
    }
    let mut buf = ValueBuffer::empty(Type::ASCII);
    ifd.find_tag_buf(Tag::ImageDescription, &mut buf).ok()??;
    let json = buf.as_bytes().strip_prefix(CLIP_KEYWORD.as_bytes())?.strip_prefix(b"\n")?;
    let json = json.strip_suffix(b"\0").unwrap_or(json);
    if json.len() > MAX_PNG_CLIP {
        return None;
    }
    craft_geom::path::with_anchor_budget(craft_geom::path::MAX_READ_ANCHORS, || serde_json::from_slice(json).ok())
}

/// Record the file clipping path and plate timestamps when creating a preview.
pub(crate) fn preview_with_clip(blob: ImageBlob) -> ImageBlob {
    preview_with_metadata(blob, false)
}

/// Keep a preview's file clipping path and, for multi-file DCS, the TIFF's plate timestamps.
/// A save without linked files retains only the preview. A retained preview still belongs to
/// its original resource key, even if the reopened TIFF's plate timestamps have changed.
pub(crate) fn preview_with_metadata(mut blob: ImageBlob, kept_preview: bool) -> ImageBlob {
    let Some(proxy) = blob.proxy.as_ref().filter(|p| !std::sync::Arc::ptr_eq(p, &blob.bytes)) else { return blob };
    let mut entries = vec![];
    if let Some((keyword, clip)) = blob.separated_clip().map(|c| (DCS_CLIP_KEYWORD, c)).or_else(|| image_clip(&blob).map(|c| (CLIP_KEYWORD, c)))
        && png_text_clip(proxy, keyword).is_none()
        && let Some(json) = serde_json::to_string(&clip).ok().filter(|j| j.len() <= MAX_PNG_CLIP)
    {
        entries.push((keyword, json.into()));
    }
    if !kept_preview && png_text(proxy, DCS_STAMPS_KEYWORD).is_none() && preview_dcs_key(proxy).is_none_or(|key| key == blob.content_key()) {
        entries.extend(dcs_stamp_text(&blob));
    }
    if !entries.is_empty() {
        blob.proxy = Some(std::sync::Arc::new(vectorcraft_render::encode::png::with_text(proxy.to_vec(), &entries)));
    }
    blob
}

/// An image as a document of its physical size at the resolution it declares (as Place sizes it;
/// 72 ppi, 1 px = 1 pt, when it declares none), the image named after the file.
pub(super) fn raster_doc(name: &str, bytes: &[u8]) -> Result<Document> {
    image_doc(name, raster_image(bytes)?)
}

/// [`raster_doc`], with what the image leaves out of its file ([`RasterImage::note`]).
fn noted_raster_doc(name: &str, bytes: &[u8]) -> Result<(Document, Option<String>)> {
    let mut img = raster_image(bytes)?;
    let note = img.note.take();
    Ok((image_doc(name, img)?, note))
}

/// The layers of the PSD or PSB file `bytes` as layers (`layers` on in `opts`), or its merged image
/// when it has none or they can't be read, the warnings, and whether the layers couldn't be read
/// ([`Loaded::layers_unread`]). A `layerComp` the file doesn't list is an error.
fn layered_doc(name: &str, bytes: &[u8], opts: &LoadOptions) -> Result<(Document, Vec<String>, bool)> {
    let comp = super::psdcomps::chosen(bytes, opts.layer_comp.as_ref()).map_err(|e| bad("document.open", e))?;
    let layers = super::psdlayers::import_active(bytes, opts.hidden_layers, comp.as_ref());
    // A canceled read isn't layers that can't be read.
    vectorcraft_doc::cancel::check()?;
    match layers {
        Ok(Some((doc, warnings))) => Ok((doc, warnings, false)),
        Ok(None) => {
            let (doc, note) = noted_raster_doc(name, bytes)?;
            Ok((doc, note.into_iter().collect(), false))
        }
        // The merged image shows the layers as the file stores them, not as the comp does.
        Err(e) if comp.is_some() => Err(bad("document.open", format!("the layers can't be read ({e}), so the layer comp can't be applied"))),
        Err(e) => Ok((raster_doc(name, bytes)?, vec![format!("the layers can't be read ({e}): the file opened as its merged image")], true)),
    }
}

/// [`raster_doc`] of an image already read.
fn image_doc(name: &str, img: RasterImage) -> Result<Document> {
    let RasterImage { key, blob, width, height, ppi, clip, .. } = img;
    let (sx, sy) = crate::cmd::place::pt_per_px(ppi);
    let mut d = Document::new(width as f64 * sx, height as f64 * sy);
    let layer = d.layers[0].id;
    let id = d.alloc_id();
    let xf = Affine::scale_non_uniform(sx, sy);
    let n = Node::new(
        id,
        NodeKind::Image(Box::new(ImageObject { key: key.clone(), width, height, xf, link: None, placement: Default::default(), pixels: None })),
    );
    let mut n = file_clipped(&mut d, n, clip.map(|(path, _)| path));
    n.name = Some(name.to_string());
    d.images.insert(key, blob);
    d.insert(Some(layer), 0, n).map_err(err)?;
    Ok(d)
}

/// Image `image` of `d` clipped by `clip`, the clipping path its file names in the image's pixel
/// space (a PSD or PSB file's, [`psdread::clipping_path`]): a clip group of that path (even-odd,
/// with no paint) and the image. Without one the image stays as it is.
pub(crate) fn file_clipped(d: &mut Document, image: Node, clip: Option<craft_geom::PathData>) -> Node {
    let (Some(mut path), NodeKind::Image(im)) = (clip, &image.kind) else { return image };
    path.transform(im.xf);
    let none = vectorcraft_color::Paint::None;
    let mut clip = Node::path(d.alloc_id(), path, vectorcraft_doc::Appearance::basic(none.clone(), none, 0.0));
    if let NodeKind::Path { clipping, rule, .. } = &mut clip.kind {
        *clipping = true;
        *rule = craft_geom::FillRule::EvenOdd;
    }
    Node::new(d.alloc_id(), NodeKind::Group { children: vec![std::sync::Arc::new(clip), std::sync::Arc::new(image)], clip: true })
}

/// Does this import note say that the file has something the document doesn't?
fn is_loss(note: &str) -> bool {
    note == vectorcraft_pdf::OFF_ARTBOARD_NOTE || note == psdread::MULTICHANNEL_NOTE || vectorcraft_eps::is_loss(note)
}

/// [`is_loss`] for a note of a file of format `format`. EPS now has an ordinary Save path: its
/// preview, partial-program and damaged-editing fallbacks must ask before overwriting the richer
/// source they could not fully read. Every warning of a `.cdr` drawing or a `.cmx` file names
/// content the import left out or changed.
fn is_loss_of(format: &str, note: &str) -> bool {
    is_loss(note)
        || matches!(format, "cdr" | "cdt" | "cmx")
        || (format == "eps"
            && (matches!(note, EDITING_DAMAGED | EDITING_STALE)
                || note.starts_with("this file's PostScript couldn't be read")
                || note.starts_with("the file was read up to an error")))
}

/// Writing the file `target` for document `st`: not over the file `st` was read from when reading
/// it left something out (hidden text, art or layers), unless `p` has `acknowledgeLoss: true`.
/// Another name keeps the original file, with all it has.
pub(crate) fn check_not_lossy_overwrite(st: &crate::DocState, target: &str, p: &Value, cmd: &str) -> Result<()> {
    let Some(losses) = overwrite_losses(st, target, p) else { return Ok(()) };
    Err(lossy_overwrite(target, losses, cmd))
}

/// The refusal to write `target`, the file the document was read from, when reading it left out `losses`.
fn lossy_overwrite(target: &str, losses: &[String], cmd: &str) -> EngineError {
    let what = losses_summary(losses);
    bad(
        cmd,
        format!(
            "{target} is the file this document was read from, and reading it left things out ({what}): writing over it would lose them for good. Write another file instead, or pass acknowledgeLoss: true to replace it anyway"
        ),
    )
}

/// The file the document was read from and what reading it left out, when a write to that file
/// needs `acknowledgeLoss` and `p` does not have it ([`overwrite_losses`]).
pub fn lossy_source(st: &crate::DocState, p: &Value) -> Option<(String, Vec<String>)> {
    let source = st.imported_from.as_deref().filter(|_| !st.import_losses.is_empty())?;
    (!bool_or(p, "acknowledgeLoss", false)).then(|| (source.to_string(), st.import_losses.clone()))
}

/// What writing the file `target` would lose for good, for a [`lossy_source`] taken earlier: its
/// losses when `target` is its file. Checks a write after the document may have closed.
pub fn source_overwrite_losses<'a>(source: &'a (String, Vec<String>), target: &str) -> Option<&'a [String]> {
    same_file(&source.0, target).then_some(source.1.as_slice())
}

/// None of the files `targets` (every file a save writes, before any is written) is the
/// `source` file that reading left `losses` out of ([`lossy_source`]).
pub(crate) fn check_files_not_lossy_overwrite<'a>(
    source: &(String, Vec<String>),
    targets: impl IntoIterator<Item = &'a str>,
    cmd: &str,
) -> Result<()> {
    match targets.into_iter().find(|t| same_file(&source.0, t)) {
        Some(target) => Err(lossy_overwrite(target, &source.1, cmd)),
        None => Ok(()),
    }
}

/// What writing the file `target` for document `st` would lose for good: the notes of what reading
/// it left out when `target` is the file `st` was read from, unless `p` has `acknowledgeLoss: true`.
/// The UI asks before such a write and repeats it with `acknowledgeLoss` ([`check_not_lossy_overwrite`]).
pub fn overwrite_losses<'a>(st: &'a crate::DocState, target: &str, p: &Value) -> Option<&'a [String]> {
    let source = st.imported_from.as_deref().filter(|_| !st.import_losses.is_empty())?;
    (!bool_or(p, "acknowledgeLoss", false) && same_file(source, target)).then_some(st.import_losses.as_slice())
}

/// Up to three of `losses`, quoted, and how many more.
pub fn losses_summary(losses: &[String]) -> String {
    let mut what = losses.iter().take(3).map(|n| format!("“{n}”")).collect::<Vec<_>>().join("; ");
    if losses.len() > 3 {
        what.push_str(&format!("; {} more", losses.len() - 3));
    }
    what
}

/// The real path of the file at `path` when it is there. An export makes the folders its files go
/// in, so a `..` after a folder that is not there yet leads back out of it: that folder and its `..`
/// are left out.
fn real_file(path: &std::path::Path) -> Option<std::path::PathBuf> {
    use std::path::Component;

    if let Ok(real) = std::fs::canonicalize(path) {
        return Some(real);
    }
    if !path.components().any(|c| c == Component::ParentDir) {
        return None;
    }
    let mut at = std::path::PathBuf::new();
    // How many of the last names of `at` are not there.
    let mut missing = 0_usize;
    for component in path.components() {
        if component == Component::ParentDir && missing > 0 {
            at.pop();
            missing -= 1;
            continue;
        }
        at.push(component);
        let gone = || std::fs::symlink_metadata(&at).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        if missing > 0 || gone() {
            missing += 1;
        }
    }
    std::fs::canonicalize(at).ok()
}

/// Do `a` and `b` name one file (spelled differently, or through a symbolic or hard link)?
pub(crate) fn same_file(a: &str, b: &str) -> bool {
    match (real_file(a.as_ref()), real_file(b.as_ref())) {
        (Some(a), Some(b)) => a == b || same_identity(&a, &b),
        _ => a == b,
    }
}

/// Some files that are there, resolved once so that many others can be compared with them as
/// [`same_file`] does.
#[derive(Default)]
pub(crate) struct KnownFiles {
    paths: std::collections::HashSet<std::path::PathBuf>,
    /// The [`file_id`] of each.
    ids: std::collections::HashSet<(u64, u64)>,
}

impl KnownFiles {
    pub(crate) fn new<'a>(files: impl IntoIterator<Item = &'a str>) -> Self {
        let paths: std::collections::HashSet<_> = files.into_iter().filter_map(|f| real_file(f.as_ref())).collect();
        let ids = paths.iter().filter_map(|p| file_id(p)).collect();
        Self { paths, ids }
    }

    /// Adds the file `file`, when it is there.
    pub(crate) fn add(&mut self, file: &str) {
        if let Some(path) = real_file(file.as_ref()) {
            self.ids.extend(file_id(&path));
            self.paths.insert(path);
        }
    }

    /// Whether the file `path`, when it is there, is one of them, or of the files that have
    /// replaced them since at the same paths.
    pub(crate) fn contains(&self, path: &std::path::Path) -> bool {
        let Some(path) = real_file(path) else { return false };
        if self.paths.contains(&path) {
            return true;
        }
        let Some((id, names)) = file_identity(&path) else { return false };
        // Only a file with several names can be one of them by another name.
        self.ids.contains(&id) || (names > 1 && self.paths.iter().any(|p| file_id(p) == Some(id)))
    }
}

/// What the names of the file at `path` (hard links) have in common: its device and inode on Unix,
/// its volume serial number and file index on Windows, where it is opened for them with no read or
/// write access. None where the system gives none.
fn file_id(path: &std::path::Path) -> Option<(u64, u64)> {
    file_identity(path).map(|(id, _)| id)
}

/// The [`file_id`] of the file at `path` and how many names it has.
fn file_identity(path: &std::path::Path) -> Option<((u64, u64), u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).ok().map(|m| ((m.dev(), m.ino()), m.nlink()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        let file = std::fs::OpenOptions::new().access_mode(0).open(path).ok()?;
        let info = winapi_util::file::information(&file).ok()?;
        Some(((info.volume_serial_number(), info.file_index()), info.number_of_links()))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        None
    }
}

/// Are the existing files `a` and `b` one file under two names (hard links)?
fn same_identity(a: &std::path::Path, b: &std::path::Path) -> bool {
    matches!((file_id(a), file_id(b)), (Some(a), Some(b)) if a == b)
}

#[cfg(test)]
mod document_font_tests {
    use super::*;
    use vectorcraft_testkit::pdf::{PdfPage, pdf_with};

    #[test]
    fn a_canceled_font_search_is_retried_without_reading_the_links_again() {
        use vectorcraft_doc::cancel::{CancelToken, scope};

        let dir = vectorcraft_testkit::TempDir::new("beside-canceled-search");
        std::fs::create_dir(dir.join("Fonts")).unwrap();
        let family = "Beside Canceled Sans";
        let text = format!(r#"<text x="10" y="130" font-family="{family}">Type</text>"#);
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300">{text}</svg>"#);
        let path = dir.join("art.svg").to_string_lossy().into_owned();
        let mut file = read_for_open("art.svg", svg.as_bytes(), Some(path), &json!({"loadDocumentFonts": true}), true, false).unwrap();
        assert!(!file.read_left());
        // The state the linked files leave when the cancellation comes during the font search.
        file.document_fonts = None;
        file.type_left = true;
        let font = vectorcraft_text::test_fonts::named_copy(true, (family, "Regular", "Version 1.000", "BesideCanceledSans-Regular")).unwrap();
        std::fs::write(dir.join("Fonts").join("Canceled.ttf"), font).unwrap();

        let token = CancelToken::new();
        token.cancel();
        assert!(matches!(scope(&token, None, || file.finish_read()), Err(crate::EngineError::Cancelled)));
        assert!(file.read_left() && file.left.is_none(), "only the type is left");
        assert!(file.document_fonts.is_none());
        file.finish_read().unwrap();
        assert!(!file.read_left());
        assert!(file.document_fonts.as_ref().is_some_and(|(held, _, _)| held.is_some()), "the fonts were looked for again");
    }

    /// Once the fonts next to a file load, the note on its missing fonts still names one that only the
    /// document in front has, as a composite font.
    #[test]
    fn a_composite_font_of_the_document_in_front_is_still_missing_in_the_file_read() {
        use vectorcraft_text::MISSING_FONTS_NOTE;

        let dir = vectorcraft_testkit::TempDir::new("beside-composite-note");
        std::fs::create_dir(dir.join("Fonts")).unwrap();
        let (beside, composite) = ("Beside Noted Sans", "Beside Noted Composite");
        let font = vectorcraft_text::test_fonts::named_copy(true, (beside, "Regular", "Version 1.000", "BesideNotedSans-Regular")).unwrap();
        std::fs::write(dir.join("Fonts").join("Noted.ttf"), font).unwrap();
        let mut front = Session::new();
        front.execute("file.new", &json!({})).unwrap();
        let fonts = json!([{"name": composite, "parts": {"kanji": {"font": "Source Sans 3"}}}]);
        front.execute("type.compositeFonts.set", &json!({"fonts": fonts})).unwrap();
        assert!(FontDb::global().composite_font(composite).is_some(), "CONTROL: the composite font is in use");

        let text = |y, family| format!(r#"<text x="10" y="{y}" font-family="{family}">Type</text>"#);
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300">{}{}</svg>"#, text(50, beside), text(90, composite));
        let path = dir.join("art.svg").to_string_lossy().into_owned();
        let mut file = read_for_open("art.svg", svg.as_bytes(), Some(path), &json!({"loadDocumentFonts": false}), true, false).unwrap();
        // An importer's note, from before the fonts next to the file load.
        file.loaded.warnings = vec![format!("{MISSING_FONTS_NOTE}: {beside}, {composite}")];
        file.opts.load_document_fonts = true;
        file.type_left = true;
        file.finish_read().unwrap();
        assert!(file.document_fonts.as_ref().is_some_and(|(held, _, _)| held.is_some()), "the font next to the file loaded");
        assert_eq!(file.loaded.warnings, [format!("{MISSING_FONTS_NOTE}: {composite}")]);
    }

    /// The settings a read notes for its redrawn dimensions are the ones their colors go through, also
    /// when Color Settings hold others by the time they are redrawn.
    #[test]
    fn dimensions_are_redrawn_through_the_color_settings_noted_for_them() {
        use vectorcraft_color::cms;
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 500, "colorMode": "rgb"})).unwrap();
        let red = json!({"lineColor": [255, 0, 0]});
        let made = s.execute("dimension.create", &json!({"a": [100, 100], "b": [172, 100], "options": red})).unwrap();
        let dim = NodeId(made["id"].as_u64().unwrap());
        let mut doc = (*s.doc().unwrap().doc).clone();
        doc.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        let mut loaded = load_to_open("dimension.vectorcraft", &vectorcraft_format::save(&doc, false), &LoadOptions::default()).unwrap();

        let inks = |cms: &Cms| cms.convert(&vectorcraft_color::Color::rgb8(255, 0, 0), cms::Model::Cmyk, cms.settings().intent);
        let noted = std::sync::Arc::new(Cms::new(&cms::ColorSettings { cmyk: cms::FOGRA51_CMYK.into(), ..Default::default() }).unwrap());
        let now = crate::cmd::colormgmt::doc_cms(&loaded.doc);
        assert_ne!(inks(&noted), inks(&now));
        let stale = dimension::off_mode(&loaded.doc);
        finish_type(&mut loaded, None, false, |doc| {
            assert!(dimension::conform_through(doc, stale, noted.clone()));
        })
        .unwrap();
        let mut drawn = vec![];
        loaded.doc.node(dim).unwrap().walk(&mut |n| drawn.extend(n.appearance.stroke_paint().color()));
        assert!(drawn.contains(&inks(&noted)) && !drawn.contains(&inks(&now)), "{drawn:?}");
    }

    #[test]
    fn an_undrawable_dimension_keeps_its_art_and_does_not_retry() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"colorMode": "rgb"})).unwrap();
        let made = s.execute("dimension.create", &json!({"a": [100, 100], "b": [172, 100], "options": {"lineColor": [255, 0, 0]}})).unwrap();
        let id = NodeId(made["id"].as_u64().unwrap());
        let bytes = vectorcraft_format::save(&s.doc().unwrap().doc, false);
        let mut file = read_for_open("dimension.vectorcraft", &bytes, None, &json!({"loadDocumentFonts": false}), false, false).unwrap();
        let doc = &mut file.loaded.doc;
        doc.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        let node = doc.node_mut(id).unwrap();
        {
            let mut extras = node.extras_mut();
            let recipe = extras.dimension.as_deref_mut().unwrap();
            recipe.b = recipe.a;
        }
        let art = serde_json::to_value(node.children().unwrap()).unwrap();
        assert!(dimension::off_mode(doc).iter().any(|(stale, _)| *stale == id));

        file.type_left = true;
        file.finish_read().unwrap();
        assert_eq!(serde_json::to_value(file.document().node(id).unwrap().children().unwrap()).unwrap(), art);
        // Simulate a settings change without changing the working settings of other tests.
        if let Some(before) = &mut file.redrawn {
            let mut settings = before.through.settings().clone();
            settings.bpc = !settings.bpc;
            before.through = std::sync::Arc::new(Cms::new(&settings).unwrap());
        }
        assert!(!file.read_left());
        assert!(file.redrawn.is_none());
    }

    #[test]
    fn redrawing_dimensions_keeps_the_loaded_fonts_on_retry() {
        use vectorcraft_doc::cancel::{CancelToken, scope};

        let dir = vectorcraft_testkit::TempDir::new("beside-dimension-redraw");
        let folder = dir.join("Fonts");
        std::fs::create_dir(&folder).unwrap();
        let family = "Beside Redrawn Dimension";
        let font = vectorcraft_text::test_fonts::named_copy(true, (family, "Regular", "Version 1.000", "BesideRedrawnDimension-Regular")).unwrap();
        std::fs::write(folder.join("Redrawn.ttf"), font).unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"colorMode": "rgb"})).unwrap();
        s.execute("dimension.create", &json!({"a": [100, 100], "b": [172, 100], "options": {"lineColor": [255, 0, 0]}})).unwrap();
        let made = s.execute("text.create", &json!({"x": 20, "y": 40, "text": "mmmmmmm"})).unwrap();
        let id = NodeId(made["id"].as_u64().unwrap());
        let mut doc = (*s.doc().unwrap().doc).clone();
        doc.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not type") };
        t.runs[0].style.font_family = family.into();
        let bytes = vectorcraft_format::save(&doc, false);
        let path = dir.join("art.vectorcraft").to_string_lossy().into_owned();
        let read =
            |use_fonts| read_for_open("art.vectorcraft", &bytes, Some(path.clone()), &json!({"loadDocumentFonts": use_fonts}), false, false).unwrap();
        let bounds = |doc: &Document| {
            let NodeKind::Text(t) = &doc.node(id).unwrap().kind else { panic!("not type") };
            t.cached_bounds
        };
        let fallback = bounds(read(false).document());
        let mut file = read(true);
        let measured = bounds(file.document());
        assert!(measured.is_some());
        assert_ne!(fallback, measured);
        let held = std::sync::Arc::downgrade(file.document_fonts.as_ref().unwrap().0.as_ref().unwrap());
        std::fs::remove_file(folder.join("Redrawn.ttf")).unwrap();
        std::fs::remove_dir(folder).unwrap();

        let redrawn = file.redrawn.as_mut().unwrap();
        assert_ne!(bounds(&redrawn.doc), measured);
        // Give the saved snapshot different settings without changing the process-wide settings.
        let mut settings = redrawn.through.settings().clone();
        settings.bpc = !settings.bpc;
        redrawn.through = std::sync::Arc::new(Cms::new(&settings).unwrap());
        assert!(file.read_left());

        let token = CancelToken::new();
        token.cancel();
        assert!(matches!(scope(&token, None, || file.finish_read()), Err(crate::EngineError::Cancelled)));
        assert!(file.read_left());
        assert_eq!(bounds(file.document()), measured);
        file.finish_read().unwrap();

        assert!(!file.read_left());
        assert!(crate::cmd::dimension::off_mode(file.document()).is_empty());
        assert_eq!(bounds(file.document()), measured);
        let current = file.document_fonts.as_ref().unwrap().0.as_ref().unwrap();
        assert!(std::sync::Weak::ptr_eq(&held, &std::sync::Arc::downgrade(current)));
    }

    #[test]
    fn reading_a_pdf_remeasures_cached_type_when_document_fonts_load() {
        let dir = vectorcraft_testkit::TempDir::new("beside-pdf-measurement");
        let folder = dir.join("Fonts");
        std::fs::create_dir(&folder).unwrap();
        let family = "Beside Measured Pdf";
        let name = "Beside-Measured-Pdf-Regular";
        let font = vectorcraft_text::test_fonts::named_copy(true, (family, "Regular", "Version 1.000", name)).unwrap();
        std::fs::write(folder.join("Measured.ttf"), font).unwrap();
        let page = PdfPage {
            resources: format!(
                "/Font << /F << /Type /Font /Subtype /TrueType /BaseFont /{name} /Encoding /WinAnsiEncoding \
                 /FirstChar 109 /LastChar 109 /Widths [500] >> >>"
            ),
            ..PdfPage::new(300.0, 200.0, "BT /F 24 Tf 20 50 Td (mmmmmmm) Tj ET")
        };
        let bytes = pdf_with(&[page], &[], None);
        let path = dir.join("measurement.pdf").to_string_lossy().into_owned();
        let read = |use_fonts| {
            read_for_open("measurement.pdf", &bytes, Some(path.clone()), &json!({"textAs": "text", "loadDocumentFonts": use_fonts}), false, false)
                .unwrap()
        };
        let before = read(false);
        let after = read(true);
        assert!(after.document_fonts.as_ref().is_some_and(|(held, _, _)| held.is_some()));
        let first_text = |d: &Document| {
            let mut text = None;
            d.walk(|n| {
                if let NodeKind::Text(t) = &n.kind
                    && text.is_none()
                {
                    text = Some((**t).clone());
                }
            });
            text.unwrap()
        };
        let before = first_text(before.document());
        let after = first_text(after.document());
        let mut measured = before.clone();
        crate::cmd::typecmd::refresh_bounds_for_first_frame(&mut measured);
        assert!(before.cached_bounds.is_some());
        assert_ne!(before.cached_bounds, measured.cached_bounds, "the font changes the bounds");
        assert_eq!(after.cached_bounds, measured.cached_bounds);
    }
}
