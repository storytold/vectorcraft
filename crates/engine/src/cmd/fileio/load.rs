//! `document.open`: every readable format into a new document.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use psdread::{PSD_SPOTS_LEFT_OUT, SpotError};
use serde_json::{Value, json};
use vectorcraft_color::cms::Cms;
use vectorcraft_doc::source::{SourceError, need_memory};
use vectorcraft_doc::source_icc::{InkSource, watch_inks, watch_inks_and_previews};
use vectorcraft_doc::text::MAX_FILE_FONTS;
use vectorcraft_doc::{CharStyle, Document, FileFont, FileFontFace, FileFonts, ImageBlob, LinkInfo, NodeId, NodeKind, TextObject, TextRun};
pub use vectorcraft_engine_base::file_name;
pub(crate) use vectorcraft_import::load::psd_image;
pub(crate) use vectorcraft_import::load::{
    CLIP_KEYWORD, MAX_PNG_CLIP, MAX_RASTER_ALLOC, as_png, err, file_clipped, has_dcs_identity, image_clip, is_raster_image, pixels_png,
    png_with_clip, preview_dcs_clip, preview_dcs_key, preview_dcs_stamps, preview_had_spot_plates, preview_with_clip, preview_with_metadata,
    samples_png, size_note, stored,
};
use vectorcraft_import::load::{PSD_CLIP_LEFT_OUT, image_doc};
pub use vectorcraft_import::load::{RasterImage, raster_image, texture_image};
pub(crate) use vectorcraft_import::load::{psd_comp_spot_note, psd_composite, psd_composite_before_layers, psd_spot_image};
use vectorcraft_import::load::{raster_image_from, raster_image_shared};
use vectorcraft_import::psdsource::PsdSource;
pub(crate) const PSD_KEEP_SPOTS: &str = "PSD layers were merged to keep the spot channels";
pub(crate) const PSD_MERGED_AFTER_SPOT_DAMAGE: &str = "the PSD was read as its merged image because its spot data is damaged";
pub(crate) const PSD_LAYERS_UNREAD: &str = "the layers can't be read";
#[cfg(test)]
pub(crate) use vectorcraft_import::test_access::load::too_large_note;
use vectorcraft_text::{FontDb, FontFace, FontWait, GlyphNeeds};

use super::super::fileinfo::imported_title;
use super::super::{Result, Session, bad, bool_or, clipboard, parse_range, str_param};
use super::imagepolicy::{ImageAnswer, ImageProfile, keep_policy_note, note_untagged};
use super::losses::{LossySource, document_losses};
use super::pdfimport::LoadOptions;
use super::psdlayers::ShapeColors;
use super::reader::{self, FileInput, Reader, Reading, Source as FileSource};
use super::{Format, ImagePolicies, SAVE_FORMATS, file_stamp, format, jxlread, psdread, read_file, source_stamp};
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
    /// The colors of a PSD or PSB file's solid color shapes, which the color policies act on.
    pub(crate) shapes: ShapeColors,
    /// The color settings that turned inks of a raster image file, or of the images of a drawing or a
    /// Word file, into RGB as it was decoded, which happens to an image whose inks can't be kept, such as
    /// one with transparency, and to the inks of a PDF's soft mask that become grays. Those of a drawing,
    /// a Word file or a PDF are noted only when it opens as a document of its own.
    pub(crate) inks: Option<InkSource>,
    /// A PSD or PSB file read as its merged image because its layers couldn't be read.
    pub(crate) layers_unread: bool,
    /// The placeholders SVG import made for linked images it didn't read, whose warnings
    /// [`Self::clear_resolved_link_warnings`] drops once their files are read.
    pub(crate) svg_placeholders: Vec<vectorcraft_svg::LinkPlaceholder>,
}

impl Loaded {
    /// Whether the file is a template (saved by Save as Template, or an .ait, .vctemplate, .cdt or
    /// .dwt file), which opens as a new untitled document.
    fn is_template(&self) -> bool {
        self.doc.template || matches!(self.format.id, "ait" | "template" | "cdt" | "dwt")
    }

    /// Does the document opened from the file with `opts` have it as its own file, which Save writes back? Only in a format
    /// that Save writes, only a whole PDF ([`LoadOptions::is_partial`]), a .ai file only when it carried the native document
    /// (Save writes .ai that way), and no template.
    fn saves_back(&self, opts: &LoadOptions) -> bool {
        let partial = self.format.id == "pdf" && opts.is_partial();
        let lossy_ai = self.format.id == "ai" && !self.restored;
        !self.is_template() && !partial && !lossy_ai && SAVE_FORMATS.contains(&self.format.id)
    }

    /// Were the layers of the file read this time, a PSD's own or those of a PDF's or `.ai`'s editing copy, when they
    /// were in `first`, an earlier read of it?
    pub(super) fn has_layers_of(&self, first: &Loaded) -> bool {
        (first.layers_unread || !self.layers_unread) && (self.editing_data || !first.editing_data)
    }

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

/// The error of a `layerComp` that `document.open` can't apply.
const LAYER_COMP_ONLY: &str = "layerComp applies to a PSD or PSB file opened with its layers";

/// The readable format of a file: from its content (magic bytes) when that tells, else from the
/// extension of `name`.
pub fn detect(name: &str, bytes: &[u8]) -> Option<&'static Format> {
    detect_with(name, bytes, vectorcraft_freehand::has_drawing_structure)
}

/// Whether the start `head` of the file `name` shows a format ([`detect`]) that this build reads itself.
/// A DWG drawing in a build without its decoder is left to an importer plug-in.
pub fn detects_readable(name: &str, head: &[u8]) -> bool {
    detect(name, head).is_some_and(super::formats::reads)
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
        return cdr_format(name);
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
    // HP-GL has no signature: a file that starts with plotter instructions.
    if may_hold_plot(name) && vectorcraft_cad::hpgl::is_hpgl(bytes) {
        return format("hpgl");
    }
    by_name
}

/// Whether the file `name` is an HP-GL plot when it starts with plotter instructions: it is named as one or
/// has an extension that no other format reads. Text, the formats VectorCraft names as unsupported and the
/// files File › Open takes in other ways are other formats too.
fn may_hold_plot(name: &str) -> bool {
    let ext = super::extension(name);
    super::formats::recognized_format(&ext).is_none_or(|f| f.id == "hpgl")
        && !super::TEXT_EXTS.contains(&ext.as_str())
        && super::unsupported(&ext).is_none()
        && !super::opens_as_other(&ext)
}

/// The readable raster format behind a craft-image-codecs format.
fn image_format(f: craft_image_codecs::Format) -> Option<&'static Format> {
    f.extensions().iter().find_map(|e| format(e)).filter(|f| f.read && f.raster)
}

/// Why a file carrying editing data (an SVG or PDF saved with Preserve Editing) opened as plain
/// artwork: it was changed in another app after it was saved.
pub const EDITING_STALE: &str = "this file was changed in another app after it was saved with its editing data: it opened as plain artwork";
/// Why a file carrying editing data opened as plain artwork: the data can't be read.
pub const EDITING_DAMAGED: &str = "this file's editing data can't be read: it opened as plain artwork";
/// The start of the warning that an SVG's variable data was left out; what is wrong with it follows.
const VARIABLE_DATA_UNREAD: &str = "the file's variable data wasn't read";

/// Preserve Editing, for every format that carries the native document: that document when the
/// file around it is unchanged (`editing`: whether it is, and how to get the document's bytes) and
/// it reads, else `import()`'s document with a first warning saying why the editing data wasn't
/// used → (document, warnings, restored).
pub(super) fn restore_or_import(
    editing: Option<(bool, impl FnOnce() -> Option<Vec<u8>>)>,
    import: impl FnOnce() -> Result<(Document, Vec<String>)>,
) -> Result<(Document, Vec<String>, bool)> {
    let mut fallback = None;
    if let Some((intact, bytes)) = editing {
        let native = if intact { bytes() } else { None };
        match native.and_then(|b| restore(&b)) {
            Some((doc, warnings)) => return Ok((doc, warnings, true)),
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

/// The native document that a file of another format carries, from its `bytes`, with its warnings. `None`
/// when it doesn't read.
pub(super) fn restore(bytes: &[u8]) -> Option<(Document, Vec<String>)> {
    let (mut doc, _, mut warnings) = decode_native_file(bytes).ok()?;
    warnings.extend(vectorcraft_text::FontDb::global().bind_document_file_fonts(&mut doc));
    Some((doc, warnings))
}

/// Decode a native file and install its colour profiles, preserving profile and depth warnings.
/// The caller must assemble any external resources and bind file fonts before layout.
pub(crate) fn decode_native_file(bytes: &[u8]) -> Result<(Document, vectorcraft_format::FileInfo, Vec<String>)> {
    decode_native(FileSource::Borrowed(bytes))
}

/// [`decode_native_file`] of `file`, in memory or on disk.
pub(super) fn decode_native(file: FileSource<'_>) -> Result<(Document, vectorcraft_format::FileInfo, Vec<String>)> {
    // This also checks that the file did not change, before its profiles are installed.
    let mut f = vectorcraft_format::load_file_from(file).map_err(|e| match e {
        vectorcraft_format::FormatError::Source(e) => e.into(),
        e => err(e),
    })?;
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
/// placeholder with a note. The errors are those of command `cmd`, but for a cancel, which stays one.
pub(crate) fn load_library_document(name: &str, file: FileSource<'_>, p: &Value, cmd: &str) -> Result<Loaded> {
    let opts = LoadOptions { path: p["path"].as_str().map(str::to_string), ..Default::default() };
    super::with_read_limit(crate::cmd::place::document::MAX_FILE, || load_source_with(name, file, &opts)).map_err(|e| match e {
        EngineError::Cancelled => e,
        e => bad(cmd, e.to_string()),
    })
}

/// [`load`] of a file in memory or on disk.
pub(crate) fn load_source(name: &str, file: FileSource<'_>) -> Result<Loaded> {
    load_source_with(name, file, &LoadOptions::default())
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

    /// Give `doc` the profile and `warnings` the notes. A `doc` with a CMYK profile of its own, the
    /// one its editing data holds, keeps it, and the notes, which say its colours have none, go.
    fn give(self, doc: &mut Document, warnings: &mut Vec<String>) {
        if doc.color_profiles.cmyk.is_some() {
            warnings.retain(|w| !vectorcraft_pdf::is_cmyk_profile_note(w));
            return;
        }
        // Beside the owner of the RGB profile the editing data may hold, while `self.owners` still
        // keeps the CMYK profile available.
        doc.profile_owners.extend(super::super::colormgmt::carried_owners([self.profile.as_deref()]));
        doc.color_profiles.cmyk = self.profile;
        drop(self.owners);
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
    // to the page, in the order the editor had.
    warnings.retain(|w| !is_page_note(w) && !vectorcraft_pdf::is_layer_order_note(w));
    Ok((doc, warnings, true, false))
}

/// `layers`, the editor's copy of the art of a `.ai`, with what the import of its PDF part `pdf` tells of the
/// pages: their units, where the first one's trim box came in (`trim`), whether it is at another place in one
/// of the others (`apart`) and which of them drew each object.
fn beside_pages(
    layers: vectorcraft_eps::AiLayers,
    pdf: Option<&vectorcraft_pdf::Opened>,
    (trim, apart): (Option<craft_geom::Affine>, bool),
    art_pages: vectorcraft_pdf::ArtPages,
) -> vectorcraft_eps::AiLayers {
    layers
        .with_page_units(pdf.map_or_else(Vec::new, |o| o.user_units(None)))
        .with_pdf_trim(trim, pdf.map(vectorcraft_pdf::Opened::unrotated_trim_sizes))
        .with_trims_apart(apart)
        .with_art_pages(art_pages)
}

/// Import the PDF part `opened` of a `.ai` again, with its type as `opts` have it, after the file opened from
/// that part with the notes `warnings`. The new document takes the same things from the editor's copy of the
/// art as the first one did. `widths`: as [`editing_copy_alone`] takes them. Returns the document and the
/// notes of both imports.
fn pdf_part_again(
    bytes: &[u8],
    opened: &vectorcraft_pdf::Opened,
    opts: &LoadOptions,
    original_len: Option<u64>,
    mut warnings: Vec<String>,
    widths: impl FnOnce() -> vectorcraft_pdf::PageWidths,
) -> Result<(Document, Vec<String>)> {
    let mut imported = super::pdfimport::import(bytes, opened, opts, true, original_len)?;
    warnings.retain(|warning| !vectorcraft_text::UnavailableFonts::is_note(warning));
    for warning in imported.warnings {
        if !warnings.contains(&warning) {
            warnings.push(warning);
        }
    }
    // Picked pages take only the sizes of their type from the editor's copy.
    if opts.pages.is_some() {
        recover_type_sizes(opened, opts, &mut imported.document)?;
    }
    let layers = editing_copy(opened, opts).map(|copy| {
        let layers = vectorcraft_eps::AiLayers::decoded(copy).with_page_widths(widths());
        beside_pages(layers, Some(opened), (imported.graphic_style_trim_transform, imported.trims_apart), imported.art_pages)
    });
    let (mut doc, mut warnings) = vectorcraft_eps::ai_pdf_part_again(layers, imported.document, warnings, imported.user_unit, opts.legacy_names)
        .map_err(|_| EngineError::Cancelled)?;
    imported.links.add_to(&mut doc, &mut warnings);
    Ok((doc, warnings))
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
    Some(editing_copy_alone(data, opts, Default::default(), None, true))
}

/// [`from_editing_data_alone`] of `decoded`, the editor's copy already read and decoded, or why it
/// can't be decoded, with `widths`, the widths the file's PDF part gives the characters of its
/// fonts, which tell installed copies of a font apart, and any PDF fonts to use when fitting text.
/// With `leave_out`, for a file with no page art, objects that can't be read are left out with a note;
/// else they are an error. A canceled read is [`EngineError::Cancelled`], not editing data that can't
/// be read.
pub(super) fn editing_copy_alone(
    decoded: &std::result::Result<Vec<u8>, String>,
    opts: &LoadOptions,
    widths: vectorcraft_pdf::PageWidths,
    fonts: Option<&vectorcraft_eps::PageFonts>,
    leave_out: bool,
) -> Result<(Document, Vec<String>)> {
    let read = decoded
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|data| vectorcraft_eps::ai_alone_decoded_with_fonts(data, opts.legacy_names, widths, fonts, leave_out));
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

/// Gives the type of `doc`, read from pages of `opened`, the font sizes and character scales that the
/// editor's own copy of its art sets it in ([`vectorcraft_eps::recover_ai_page_sizes`]), when `opts` read
/// layers and the editing data. → the copy, decoded, when `doc` holds type and the copy can be read.
pub(crate) fn recover_type_sizes(opened: &vectorcraft_pdf::Opened, opts: &LoadOptions, doc: &mut Document) -> Result<Option<Vec<u8>>> {
    let pages = opts.pages.as_deref().map(|range| parse_range(range, opened.page_count())).transpose().map_err(|e| err(format!("pages: {e}")))?;
    if !opts.layers || !opts.editing_data || !vectorcraft_eps::holds_sized_type(doc) {
        return Ok(None);
    }
    let data = vectorcraft_eps::AiLayers::read_data(opened).and_then(std::result::Result::ok);
    if let Some(data) = &data {
        vectorcraft_eps::recover_ai_page_sizes(doc, data, &opened.user_units(pages.as_deref()));
    }
    vectorcraft_doc::cancel::check()?;
    Ok(data)
}

/// The artboard that `doc`, restored from the document that `opened` carries, opens on: the one
/// `named` by the carried document's description ([`vectorcraft_pdf::Editing::active_artboard`]). The
/// editing copy beside it is unpacked only for a file without that note, written before there was
/// one, whose document has artboards to choose from.
fn restored_artboard(doc: &Document, named: Option<usize>, opened: &vectorcraft_pdf::Opened) -> Option<u32> {
    if let Some(i) = named {
        return vectorcraft_eps::ai_named_artboard(i, doc);
    }
    if doc.artboards.len() < 2 {
        return None;
    }
    // Reading only the active artboard never warrants the large layer-import allowance.
    let data = opened.read_illustrator_data(|private| vectorcraft_eps::decode_ai_private(private))?.ok()?;
    vectorcraft_eps::ai_opened_artboard_decoded(&data, doc)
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
pub(super) fn without_pdf_part(file: FileBytes<'_>, opts: &LoadOptions, e: EngineError) -> Result<(Document, Vec<String>)> {
    vectorcraft_doc::cancel::check()?;
    if opts.pages.is_some() || !opts.layers || !opts.editing_data || matches!(e, EngineError::Cancelled) {
        return Err(e);
    }
    let password = opts.password.as_deref();
    let decode = |private: &mut dyn std::io::Read| vectorcraft_eps::decode_ai_private(private);
    let read = match file {
        FileBytes::Borrowed(bytes) => vectorcraft_pdf::read_illustrator_data_without_pdf_part_with(bytes, password, decode),
        FileBytes::Shared(bytes) => vectorcraft_pdf::read_shared_illustrator_data_without_pdf_part_with(bytes, password, decode),
    }
    .and_then(|private| {
        private.map(|p| p.data.and_then(|data| vectorcraft_eps::ai_alone_on_page_decoded(&data, p.trim, p.user_unit, opts.legacy_names))).transpose()
    });
    vectorcraft_doc::cancel::check()?;
    match read {
        Ok(Some((doc, warnings))) => {
            let notes = std::iter::once(unread_pdf_part(&e)).chain(warnings).collect();
            Ok(outlined_if_asked(doc, notes, opts))
        }
        Ok(None) => Err(e),
        Err(why) => Err(err(format!("{e}; its editing data couldn't be read either ({why})"))),
    }
}

/// Checks that `document.open` with `opts` opens `bytes`, a PDF or `.ai` that failed to open as a PDF with
/// `e`, from its editing data ([`without_pdf_part`]). The error is the one `document.open` gives.
pub fn check_opens_without_pdf_part(bytes: &Arc<Vec<u8>>, opts: &LoadOptions, e: vectorcraft_pdf::PdfError) -> Result<()> {
    without_pdf_part(FileBytes::Shared(bytes), opts, err(e)).map(|_| ())
}

/// Checks that `document.open` with `opts` opens the file `name` of `bytes`, read as `opened`, when its
/// pages may be only the placeholder of a `.ai` saved without PDF compatibility
/// ([`vectorcraft_pdf::Opened::may_be_placeholder`]). The whole file is then read as `document.open` reads
/// it, and the error is the one it gives.
pub fn check_opens_placeholder(name: &str, bytes: &Arc<Vec<u8>>, opened: &vectorcraft_pdf::Opened, opts: &LoadOptions) -> Result<()> {
    let count = opened.page_count();
    let picked = opts.pages.as_deref().map(|range| parse_range(range, count)).transpose().map_err(|e| err(format!("pages: {e}")))?;
    if !opened.may_be_placeholder(picked.as_deref()) {
        return Ok(());
    }
    load_shared_with(name, bytes, opts).map(|_| ())
}

/// The note on a file opened from its editing data because its PDF part can't be read (`e`).
fn unread_pdf_part(e: &EngineError) -> String {
    format!("the PDF part couldn't be read ({e}): the file opened from its editing data")
}

/// `doc`, read from the layers of the editor's copy alone, with what the PDF part `opened` says of
/// them: the `bleed` of its pages, and the CMYK profile its colours carry, which is the editing
/// data's too.
fn with_page_setup(doc: &mut Document, warnings: &mut Vec<String>, opened: &vectorcraft_pdf::Opened, bleed: [f64; 4]) {
    doc.setup.bleed = bleed;
    if doc.color_profiles.cmyk.is_none() {
        opened.adopt_cmyk_profile(doc, warnings);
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
/// A story in an installed font flows in that font, and a frame whose text changes keeps a copy of the
/// font that the file carries for the thread when the copy draws all of the frame's type in it.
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
/// that does not draw all of the type now set in it ([`GlyphNeeds::drawn_by`]) is given up for its
/// thread, which takes the substitute.
fn settle_measuring_fonts(doc: &mut Document, carried: &mut [ThreadFonts]) {
    // `doc` before the first thread is renamed. No frame is in two threads.
    let mut settled = None;
    for (frames, fonts) in carried {
        let texts: Vec<_> = frames.iter().filter_map(|f| crate::cmd::threads::text_of(doc, f.id)).collect();
        let mut unnamed = texts.iter().flat_map(|t| &t.runs).filter(|r| !r.text.is_empty() && r.style.file_font_id.is_none());
        let mut renamed = unnamed.any(|r| shared_face(fonts, &r.style).is_some());
        let needs = glyph_needs_by_font(&texts, fonts);
        for f in fonts.iter_mut().filter(|f| f.measure.is_some()) {
            let name = (f.reference.family.as_str(), f.reference.style.as_str());
            if needs.get(&name).is_some_and(|needs| !needs.drawn_by(&f.face, name.0, name.1, &texts)) {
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

/// What a subset needs to draw the type of `texts` in the family and style of each of `fonts`.
fn glyph_needs_by_font<'a>(texts: &[&'a TextObject], fonts: &[ThreadFont]) -> HashMap<(&'a str, &'a str), GlyphNeeds> {
    let carried: HashSet<_> = fonts.iter().map(|f| (f.reference.family.as_str(), f.reference.style.as_str())).collect();
    let mut by_font = HashMap::<_, GlyphNeeds>::new();
    for &t in texts {
        for (st, needs) in GlyphNeeds::by_style(t, |st| carried.contains(&(st.font_family.as_str(), st.font_style.as_str()))) {
            by_font.entry((st.font_family.as_str(), st.font_style.as_str())).or_default().extend(needs);
        }
    }
    by_font
}

/// Does `t` set type in `font`'s family and style, and does `face` draw all of it?
fn file_font_covers(font: &FileFont, face: &FontFace, t: &TextObject) -> bool {
    let set_in = |st: &CharStyle| st.font_family == font.family && st.font_style == font.style;
    if !t.runs.iter().any(|r| !r.text.is_empty() && set_in(&r.style)) {
        return false;
    }
    let mut needs = GlyphNeeds::default();
    for (_, more) in GlyphNeeds::by_style(t, set_in) {
        needs.extend(more);
    }
    needs.drawn_by(face, &font.family, &font.style, &[t])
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

/// Choose the first subset in frame order that draws all of the thread's type `texts`, read as one
/// story ([`GlyphNeeds::drawn_by`]), in each missing family and style. Except on import, the active
/// saved bindings of the frames with type in that family and style must agree; when they have none,
/// those of the other frames must. After an edit, each frame with such type must have one, and none is
/// chosen for type of `edited`, the frames whose text it changed as they were ([`edited_frames`]). At
/// most `most` are chosen.
fn choose_thread_measuring_fonts(texts: &[&TextObject], edited: &[&TextObject], fonts: &mut [ThreadFont], source: ThreadSource, most: usize) {
    if fonts.iter().all(|f| f.available) {
        return;
    }
    let imported = source == ThreadSource::Import;
    // Letters and their marks can meet across frame boundaries.
    let mut story = TextObject::point(kurbo::Point::ORIGIN, "", CharStyle::default());
    story.runs = vectorcraft_text::thread::story(texts);
    story.set_paragraph_styles(vectorcraft_text::thread::story_paras(texts, &[]));
    story.vertical = texts.first().is_some_and(|t| t.vertical);
    let mut needs = glyph_needs_by_font(&[&story], fonts);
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
            needs.entry(name).or_default();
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
            && needs.get(&name).is_some_and(|needs| needs.drawn_by(&f.face, name.0, name.1, &[&story]))
        {
            chosen.insert(name);
            f.measure = Some(f.face.id());
        }
    }
}

/// Leave in `fonts` what a native thread's frames are bound to: the subsets chosen to measure it and,
/// after an edit, those of installed faces, which stay with the text as its fallbacks. A frame has one
/// hash for all its references, so beside a missing font that measures nothing the saved references
/// stay for the text they were made for.
fn retain_bound_fonts(fonts: &mut Vec<ThreadFont>, source: ThreadSource) {
    let fallbacks = source == ThreadSource::Edit && fonts.iter().all(|f| f.available || f.measure.is_some());
    fonts.retain(|f| f.measure.is_some() || (fallbacks && f.available));
}

/// The frames of `thread` whose text an edit changed or cleared, as `before` has them. A frame that
/// the edit bound to fonts for its new text ([`in_story_fonts`]) is left out. None when the story reads
/// as it did, also in fewer frames than its thread had: a command that puts the text a story has back
/// pours it through the frames from the first one.
fn edited_frames<'a>(before: &'a Document, doc: &Document, thread: &[NodeId]) -> Vec<&'a TextObject> {
    let mut edited = vec![];
    for id in thread {
        let (Some(old), Some(new)) = (crate::cmd::threads::text_of(before, *id), crate::cmd::threads::text_of(doc, *id)) else { continue };
        if std::ptr::eq(old, new) || old.plain_text() == new.plain_text() {
            continue;
        }
        let bound_again = !old.file_fonts_in_use().is_empty() && !new.file_fonts_in_use().is_empty();
        if !bound_again {
            edited.push(old);
        }
    }
    if edited.is_empty() {
        return edited;
    }
    let was = |frames: &[NodeId]| -> String {
        frames.iter().filter_map(|id| crate::cmd::threads::text_of(before, *id)).map(TextObject::plain_text).collect()
    };
    let is: String = thread.iter().filter_map(|id| crate::cmd::threads::story_part(before, doc, *id)).map(TextObject::plain_text).collect();
    // Released frames, and those after a break, are no longer in the thread that holds their story.
    let whole = || before.text_threads.iter().find(|t| t.iter().any(|id| thread.contains(id)));
    if was(thread) == is || whole().is_some_and(|t| was(t) == is) { vec![] } else { edited }
}

/// `next`, what the frame `was` of `doc` becomes when it takes the text of `texts`, frames of its
/// thread. Bound to the fonts `doc` carries that draw that text, chosen as in
/// [`reflow_edited_threads`].
pub(crate) fn in_story_fonts(doc: &Document, texts: &[&TextObject], was: &TextObject, next: TextObject) -> TextObject {
    let mut fonts = thread_file_fonts(doc, texts);
    choose_thread_measuring_fonts(texts, &[], &mut fonts, ThreadSource::Edit, MAX_FILE_FONTS);
    retain_bound_fonts(&mut fonts, ThreadSource::Edit);
    if fonts.is_empty() {
        return next;
    }
    fitted_in_story_fonts(doc, was, next, &fonts).unwrap_or_else(|| was.clone())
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
            retain_bound_fonts(&mut fonts, source);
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
/// frame now holds. Imports and edits also bind fallbacks for installed faces. A native frame whose
/// text is unchanged keeps its other active references, also those to fonts it sets no type in and
/// its own fallbacks; the fonts of its runs come first within [`MAX_FILE_FONTS`]. Without a chosen
/// subset, the remaining saved bindings of a frame whose text changes keep their old hash. A frame
/// that neither the edit nor the flow changed ([`same_flowed_frame`]) is put back whole when a subset
/// it is bound to was given up, and after an edit also when its measuring faces are still bound.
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
            let same_name = |a: &FileFont, b: &FileFont| a.family == b.family && a.style == b.style;
            let measured = |font: &FileFont| fonts.iter().any(|f| !f.available && same_name(&f.reference, font));
            // Its own fallback for an installed face is still in its bindings.
            kept.retain(|font| measured(font) || !active.iter().any(|own| same_name(own, font)));
            // Put back the unused references that [`drop_bindings_named_as`] removed.
            let unused = active.iter().filter(|font| !uses_face(t, font) && measured(font));
            kept.extend(unused.cloned());
        }
        if !kept.is_empty() {
            let saved = if unchanged { t.file_fonts.take() } else { None };
            if let Some(saved) = &saved {
                kept.extend(saved.fonts.iter().filter(|font| active.iter().any(|f| f.key == font.key)).cloned());
            }
            if unchanged {
                kept.sort_by_key(|font| !uses_face(t, font));
            }
            // The chosen subsets come before the fallbacks.
            kept.truncate(MAX_FILE_FONTS);
            if unchanged && kept.len() == active.len() && kept.iter().all(|font| active.contains(font)) {
                kept.sort_by_key(|font| active.iter().position(|f| f == font));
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
/// carries that measure it, as in [`reflow_edited_threads`], or that stand behind its installed fonts:
/// none when the story is set in the fonts it names or substitutes and the file carries no copy of
/// them. `fit` names the fonts it gets on the story's runs ([`name_story_fonts`]) and lists the frames
/// that change. When one needs more than [`MAX_FILE_FONTS`], it fits the story again in at most that
/// many.
pub(crate) fn fit_in_edited_fonts(
    doc: &Document,
    texts: &[&TextObject],
    fit: impl Fn(&[ThreadFont]) -> Vec<(NodeId, TextObject)>,
) -> (Vec<(NodeId, TextObject)>, Vec<ThreadFont>) {
    let chosen = |most| {
        let mut fonts = thread_file_fonts(doc, texts);
        if !fonts.is_empty() {
            choose_thread_measuring_fonts(texts, &[], &mut fonts, ThreadSource::Edit, most);
            retain_bound_fonts(&mut fonts, ThreadSource::Edit);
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

/// Take the references to the families and styles that `fonts` measures out of the fonts `t` is bound
/// to. Those to installed ones stay.
fn drop_bindings_named_as(t: &mut TextObject, fonts: &[ThreadFont]) {
    let Some(saved) = &mut t.file_fonts else { return };
    saved.fonts.retain(|font| !fonts.iter().any(|f| !f.available && f.reference.family == font.family && f.reference.style == font.style));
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
/// whose PDF part can't be read and whose editing copy reads; the error of any other page stays. A
/// shared `file` is read again without a copy of it.
pub(crate) fn page_or_editing_data(
    name: &str,
    file: FileBytes<'_>,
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
            let l = load_source_with(name, file.into(), &whole)?;
            // Opening restores a VectorCraft document with its type; art taken from it follows `textAs`.
            let (doc, notes) = if l.restored { restored_for_place(l.doc, l.warnings, opts) } else { (l.doc, l.warnings) };
            Ok((doc, notes, true))
        }
        Err(e) if page_index == 0 => match load_source_with(name, file.into(), &LoadOptions { pages: None, ..opts.clone() }) {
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
/// carries draw, and the note about composite fonts named like installed ones. An error when the work
/// around it is canceled while it waits.
pub(crate) fn wait_for_native_type_fonts(d: &Document) -> Result<()> {
    let mut carried = false;
    vectorcraft_text::for_each_text(d, |t| carried |= t.file_fonts.is_some());
    if carried || !d.text_threads.is_empty() || !d.composite_fonts.is_empty() {
        FontDb::global().wait_for_installed_or_cancel()?;
    }
    Ok(())
}

#[cfg(test)]
std::thread_local! {
    /// How many times this thread decoded the image or the layers of a file, or a drawing or a text file
    /// it opens ([`noting_inks`]).
    pub(crate) static DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many times this thread read the linked files of a document that opens ([`resolve_links`]).
    pub(crate) static LINK_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// What to run once this thread has decoded a file again, before its answer is applied again
    /// ([`ReadFile::decode_again`]).
    pub(crate) static AFTER_DECODE_AGAIN: std::cell::Cell<Option<fn()>> = const { std::cell::Cell::new(None) };
}

/// Runs `decode`, which reads the image or the layers of a file, a drawing or a text file, with `through`
/// as the color settings for the inks it turns into RGB, and notes them in `inks` when it does.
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
pub(super) fn importing_drawing<R>(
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
    load_source_with(name, FileSource::Borrowed(bytes), opts)
}

/// [`load_with`] of a file the caller shares, read without a copy of the whole file
/// ([`FileBytes::Shared`]).
pub(crate) fn load_shared_with(name: &str, bytes: &Arc<Vec<u8>>, opts: &LoadOptions) -> Result<Loaded> {
    load_source_with(name, FileSource::Shared(bytes), opts)
}

/// Reads a shared file using the result of its PDF parse.
pub(crate) fn load_shared_with_pdf(name: &str, bytes: &Arc<Vec<u8>>, opts: &LoadOptions, opened: &PdfRead) -> Result<Loaded> {
    load_through(name, FileSource::Shared(bytes), opts, None, Some(opened))
}

/// [`load_with`] of a file that is on disk or that the caller shares: read without a copy of the whole
/// file ([`FileBytes::Shared`]), and one on disk in parts when its format's reader takes them.
pub(crate) fn load_source_with(name: &str, file: FileSource<'_>, opts: &LoadOptions) -> Result<Loaded> {
    load_through(name, file, opts, None, None)
}

/// [`load_with`] for a file that opens as a document of its own: the inks it can't keep go through the
/// working color settings, whatever profiles the document in front is assigned.
fn load_to_open(name: &str, file: FileSource<'_>, opts: &LoadOptions) -> Result<Loaded> {
    load_through(name, file, opts, Some(&vectorcraft_color::cms::working()), None)
}

/// Whether `bytes`, a whole file, has spare room of more than an eighth of the file.
fn has_excess_capacity(bytes: &Vec<u8>) -> bool {
    bytes.capacity() - bytes.len() > bytes.len() / 8
}

/// The error of a file `name` that there isn't the memory to hold a copy of.
pub(super) fn no_memory_for(name: &str) -> EngineError {
    err(format!("can't open `{}`: there isn't enough memory for the file", file_name(name)))
}

/// The file `bytes`, to share with what reads it ([`read_shared_for_open`]). Spare room of more than
/// an eighth of the file at the end of its buffer is given back first: a document that keeps the
/// buffer would keep that too.
pub fn share_file(mut bytes: Vec<u8>) -> Arc<Vec<u8>> {
    if has_excess_capacity(&bytes) {
        bytes.shrink_to_fit();
    }
    Arc::new(bytes)
}

/// Gives back excess spare room in `bytes` by shrinking the buffer when held exclusively or
/// copying the bytes when shared. Either can move the whole file, so the UI does this on a job.
pub fn trimmed(bytes: Arc<Vec<u8>>) -> Arc<Vec<u8>> {
    match Arc::try_unwrap(bytes) {
        Ok(bytes) => share_file(bytes),
        Err(shared) => FileBytes::Shared(&shared).to_shared(),
    }
}

/// The bytes of a file being read. A PDF's reader, an image that keeps its file's bytes and a read
/// that may decode the file again each hold the whole file.
#[derive(Clone, Copy, Debug)]
pub enum FileBytes<'a> {
    /// Each of them holds a copy.
    Borrowed(&'a [u8]),
    /// Each of them holds this buffer.
    Shared(&'a Arc<Vec<u8>>),
}

impl<'a> From<&'a [u8]> for FileBytes<'a> {
    fn from(bytes: &'a [u8]) -> Self {
        Self::Borrowed(bytes)
    }
}

impl<'a, const N: usize> From<&'a [u8; N]> for FileBytes<'a> {
    fn from(bytes: &'a [u8; N]) -> Self {
        Self::Borrowed(bytes)
    }
}

impl<'a> From<&'a Vec<u8>> for FileBytes<'a> {
    fn from(bytes: &'a Vec<u8>) -> Self {
        Self::Borrowed(bytes)
    }
}

impl<'a> From<&'a Arc<Vec<u8>>> for FileBytes<'a> {
    fn from(bytes: &'a Arc<Vec<u8>>) -> Self {
        Self::Shared(bytes)
    }
}

impl<'a> From<FileBytes<'a>> for FileSource<'a> {
    fn from(file: FileBytes<'a>) -> Self {
        match file {
            FileBytes::Borrowed(bytes) => Self::Borrowed(bytes),
            FileBytes::Shared(bytes) => Self::Shared(bytes),
        }
    }
}

/// `file` to read as [`FileBytes::compacted`] gives it. A file on disk stays there.
fn compacted_source<'a: 'b, 'b>(name: &str, file: FileSource<'a>, compact: &'b mut Option<Arc<Vec<u8>>>) -> Result<FileSource<'b>> {
    match file {
        FileSource::File(_) => Ok(file),
        _ => Ok(FileBytes::at_hand(file).compacted(name, compact)?.into()),
    }
}

impl<'a> FileBytes<'a> {
    /// All of `file`, read now when it is on disk.
    pub(crate) fn whole(file: FileSource<'a>) -> Result<Self> {
        Ok(Self::at_hand(file.whole()?))
    }

    /// `file` when it is in memory, else its first bytes, which tell its format.
    fn at_hand(file: FileSource<'a>) -> Self {
        match file {
            FileSource::Shared(bytes) => Self::Shared(bytes),
            FileSource::Borrowed(_) | FileSource::File(_) => Self::Borrowed(file.head()),
        }
    }

    /// The file's bytes.
    pub fn bytes(self) -> &'a [u8] {
        match self {
            Self::Borrowed(bytes) => bytes,
            Self::Shared(bytes) => bytes.as_slice(),
        }
    }

    /// Whether keeping this file as a shared buffer allocates another copy.
    pub fn copies_to_shared(self) -> bool {
        match self {
            Self::Borrowed(_) => true,
            Self::Shared(bytes) => has_excess_capacity(bytes),
        }
    }

    /// Returns the file bytes to keep after this read. Reuses a shared buffer if its spare capacity
    /// is at most one eighth of the file size. Copies borrowed bytes and shared bytes with more
    /// spare capacity.
    pub fn to_shared(self) -> Arc<Vec<u8>> {
        if let Self::Shared(bytes) = self
            && !self.copies_to_shared()
        {
            Arc::clone(bytes)
        } else {
            Arc::new(self.bytes().to_vec())
        }
    }

    /// The file read as a PDF.
    pub fn open_pdf(self, password: Option<&str>) -> std::result::Result<vectorcraft_pdf::Opened, vectorcraft_pdf::PdfError> {
        match self {
            Self::Borrowed(bytes) => vectorcraft_pdf::open_pdf(bytes, password),
            Self::Shared(bytes) => vectorcraft_pdf::open_shared_pdf(bytes, password),
        }
    }

    /// The file read as a raster image, which tells whether its RGB numbers have a profile
    /// ([`RasterImage::untagged`]).
    pub(crate) fn raster_image(self) -> Result<RasterImage> {
        let bytes = self.bytes();
        if super::pcraftread::is_pcraft(bytes) {
            let (mut img, stores_rgb) = super::pcraftread::image_of(self.into())?;
            note_untagged(&mut img, "pcraft", self.into(), Some(stores_rgb))?;
            return Ok(img);
        }
        let mut img = match self {
            Self::Borrowed(bytes) => raster_image(bytes),
            Self::Shared(bytes) => raster_image_shared(bytes),
        }?;
        let format = detect("", bytes).map_or("", |format| format.id);
        let stores_rgb = match format {
            "tiff" => Some(super::tiffread::untagged_rgb(bytes)),
            "psd" | "psb" => Some(psdread::untagged_rgb(bytes)),
            // A Targa file has no signature. Its palette counts as RGB.
            "" if super::tgaread::is_targa(bytes) => Some(!super::tgaread::is_gray(bytes)),
            "" => Some(!super::freehand::is_gray(bytes)),
            _ => None,
        };
        note_untagged(&mut img, format, self.into(), stores_rgb)?;
        Ok(img)
    }

    /// The file to read so that what holds it doesn't hold much spare room: a shared buffer with more
    /// than [`Self::to_shared`] allows is copied into `compact`, once for the whole read. Any other
    /// file is given back as it is. An error when there isn't the memory for the copy.
    fn compacted<'b>(self, name: &str, compact: &'b mut Option<Arc<Vec<u8>>>) -> Result<FileBytes<'b>>
    where
        'a: 'b,
    {
        match self {
            Self::Shared(bytes) if has_excess_capacity(bytes) => {
                let copy = self.kept().ok_or_else(|| no_memory_for(name))?;
                Ok(FileBytes::Shared(compact.insert(copy)))
            }
            file => Ok(file),
        }
    }

    /// The file, for what holds all of it, as [`Self::to_shared`] gives it. `None` when there isn't the
    /// memory for a copy of it.
    pub(super) fn kept(self) -> Option<Arc<Vec<u8>>> {
        match self {
            Self::Shared(bytes) if !has_excess_capacity(bytes) => Some(Arc::clone(bytes)),
            file => kept_bytes(file.bytes()).map(Arc::new),
        }
    }
}

/// The reader of FreeHand drawings ([`super::Format::reader`]).
pub(super) fn read_freehand(file: FileSource<'_>, _: &Reading<'_>) -> Result<reader::Read> {
    let (doc, warnings) = super::freehand::import_source(file)?;
    Ok(reader::Read::of(doc, warnings))
}

/// What `read`, the reader of `format`, makes of `file`, with the format when it is another one. The
/// inks of a raster image file go through `raster_inks`, and those of a FreeHand, `.cdr` or `.cdt`
/// drawing through [`Reading::through`]. The readers of the other formats note the inks they turn into RGB.
fn read_source(
    format: &Format,
    read: reader::ReadSource,
    file: FileSource<'_>,
    reading: &Reading<'_>,
    raster_inks: &std::sync::Arc<Cms>,
) -> Result<SourceRead> {
    let mut noted = None;
    let through = match format.id {
        "freehand" | "cdr" | "cdt" => reading.through,
        _ if format.raster => Some(raster_inks),
        _ => return Ok((None, read_boxed(read, file, reading)?)),
    };
    match importing_drawing(&mut noted, through, || read_boxed(read, file, reading)) {
        Ok(mut read) => {
            read.inks = noted;
            Ok((None, read))
        }
        Err(error) if format.id != "freehand" || !blames_the_file(&error) => Err(error),
        // Any settings noted were for the drawing that couldn't be read.
        Err(error) => picture_in(file)?.map(|(pict, picture)| (Some(pict), Box::new(picture))).ok_or(error),
    }
}

/// What `read` makes of `file`, kept on the heap.
#[inline(never)]
fn read_boxed(read: reader::ReadSource, file: FileSource<'_>, reading: &Reading<'_>) -> Result<Box<reader::Read>> {
    read(file, reading).map(Box::new)
}

/// Whether `error` is about what the file holds, so that it may be a file of another format. A canceled
/// read and one that the memory ended don't tell.
pub(super) fn blames_the_file(error: &EngineError) -> bool {
    match error {
        EngineError::Cancelled => false,
        EngineError::Other(why) => *why != SourceError::Memory.to_string(),
        _ => true,
    }
}

/// The PICT picture that `file` is, with its format, for a file that looks like a FreeHand drawing and
/// can't be read as one. Only decoding can settle a collision with a plausible but unreadable stream.
/// Returns `Ok(None)` when no picture can be read or the PICT format is missing. Propagates
/// whole-file read errors and errors from decoding such as cancellation or insufficient memory.
pub(super) fn picture_in(file: FileSource<'_>) -> Result<Option<(&'static Format, reader::Read)>> {
    if !vectorcraft_metafile::is_pict(file.head()) {
        return Ok(None);
    }
    let Some(pict) = super::format("pict") else { return Ok(None) };
    // The picture is read whole, so a file on disk past the limit of one chunk needs free memory for that.
    // Where the free memory isn't known, the error of the drawing says what the limit is.
    if file.len() > vectorcraft_freehand::Limits::default().max_input as u64 && matches!(file, FileSource::File(_)) {
        if file.len() > super::freehand_input_limit() as u64 {
            return Ok(None);
        }
        need_memory(file.len())?;
    }
    let whole = file.whole()?;
    let read = FontWait::current().waiting().run(|| super::metafile::pict_in(whole.head()))?;
    Ok(read.map(|read| (pict, read)))
}

/// The format of the file `name` that [`load_through`] reads with `opts`, and the file as [`recognized`]
/// gives it. An error for a file VectorCraft doesn't read, one only a plug-in reads, and a layer comp
/// asked of a file that opens without its layers.
fn readable<'a>(name: &str, file: FileSource<'a>, opts: &LoadOptions) -> Result<(&'static Format, FileSource<'a>)> {
    let (format, file) = recognized(name, file)?;
    let format = format.filter(|f| !matches!(f.reader, Reader::Plugin | Reader::ExportOnly));
    let format = format.ok_or_else(|| match super::unsupported(&super::extension(name)) {
        Some(u) => err(format!("can't open `{}`: {}", file_name(name), u.hint)),
        None => err(format!("can't open `{name}`: not a format VectorCraft reads (see document.formats)")),
    })?;
    if opts.layer_comp.is_some() && !(matches!(format.id, "psd" | "psb") && opts.layers) {
        return Err(bad("document.open", LAYER_COMP_ONLY));
    }
    Ok((format, file))
}

/// The format of the file `name`, and the file as that format's reader takes it: in memory, unless the
/// reader takes the parts it needs of one on disk. `None` for a file VectorCraft doesn't read. File › Open
/// and File › Place both read a file as this gives it.
pub(crate) fn recognized<'a>(name: &str, file: FileSource<'a>) -> Result<(Option<&'static Format>, FileSource<'a>)> {
    if let FileSource::File(open) = file {
        let format = format_in_parts(name, open)?;
        if format.is_some() {
            return Ok((format, file));
        }
    }
    let file = file.whole()?;
    Ok((detect(name, file.head()), file))
}

/// The format of the file `name` on disk when its reader takes parts of it: from its first bytes when they
/// tell ([`read_in_parts`]), else from more of it ([`past_head`]).
pub(super) fn format_in_parts(name: &str, file: &reader::OpenFile) -> Result<Option<&'static Format>> {
    match read_in_parts(name, file.head()) {
        Some(format) => Ok(Some(format)),
        None => past_head(name, file),
    }
}

/// The format of the file `name` for one whose first bytes don't tell it, when its reader takes parts of
/// it: a `.cdr` drawing ([`cdr_past_head`]) or an HP-GL plot ([`plot_past_head`]). Returns an error for
/// cancellation, a changed file, or a plot check that runs out of memory. Returns `None` for other
/// formats and defers other read errors to the whole-file read.
pub(super) fn past_head(name: &str, file: &reader::OpenFile) -> Result<Option<&'static Format>> {
    let found = match cdr_past_head(name, file) {
        Ok(None) => plot_past_head(name, file),
        Err(SourceError::Memory) => return Ok(None),
        found => found,
    };
    match found {
        Ok(format) => Ok(format.filter(|format| format.reader.takes_parts())),
        Err(SourceError::Disk | SourceError::Io(_)) => Ok(None),
        Err(e @ (SourceError::Memory | SourceError::Cancelled | SourceError::Changed)) => Err(e.into()),
    }
}

/// The format of the `.cdr` drawing or `.cdt` template `name`, for one that its first bytes don't tell:
/// a zipped drawing, whose directory is at the end of the file, and one of version 1 or 2, whose header
/// gives offsets into the whole file. `None` for any other file.
fn cdr_past_head(name: &str, file: &reader::OpenFile) -> std::result::Result<Option<&'static Format>, SourceError> {
    if !file.head().starts_with(b"PK\x03\x04") && !file.head().starts_with(b"WL") {
        return Ok(None);
    }
    Ok(super::cdr::is_cdr_file(file)?.then(|| cdr_format(name)).flatten())
}

/// The HP-GL format for the plot `name` whose first bytes end before its format check does, such as one
/// with a long prolog of printer commands. `None` for any other file.
fn plot_past_head(name: &str, file: &reader::OpenFile) -> std::result::Result<Option<&'static Format>, SourceError> {
    let head = file.head();
    let is_other = |format: Option<&Format>| format.is_some_and(|format| format.id != "hpgl");
    // A shorter head is the whole file, which `read_in_parts` checks.
    if head.len() < vectorcraft_doc::source::HEAD
        || !may_hold_plot(name)
        || is_other(detect(name, head))
        || is_other(detect_prefix(name, head))
        || may_be_jpeg_ls(name, head)
    {
        return Ok(None);
    }
    let named = super::formats::recognized_format(&super::extension(name)).is_some();
    Ok(vectorcraft_cad::hpgl::file_is_hpgl(FileSource::File(file), named)?.then(|| format("hpgl")).flatten())
}

/// Reads a `.cdr` drawing or a `.cdt` template: of a file on disk, the parts that the drawing needs.
pub(super) fn read_cdr(file: FileSource<'_>, _: &Reading<'_>) -> Result<reader::Read> {
    let (doc, warnings) = super::cdr::import_from(file)?;
    Ok(reader::Read::of(doc, warnings))
}

/// Reads a `.cmx` file: of one on disk, the parts that its pages need.
pub(super) fn read_cmx(file: FileSource<'_>, _: &Reading<'_>) -> Result<reader::Read> {
    let (doc, warnings) = super::cdr::import_cmx_from(file)?;
    Ok(reader::Read::of(doc, warnings))
}

/// The format of the drawing `name`: a template keeps its meaning from the extension.
fn cdr_format(name: &str) -> Option<&'static Format> {
    super::formats::recognized_format(&super::extension(name)).filter(|f| f.id == "cdt").or_else(|| format("cdr"))
}

/// The format of the file `name`, which starts with `head`, when its reader takes parts of the file and
/// the bytes tell the format. A name alone doesn't: the signature of a zipped drawing is at its end.
/// It does for a Targa file, which has no signature, when the header is one of a Targa file.
/// A plot has no signature: its first instructions tell it, when `head` holds as many as are checked.
/// Nor does a QuickDraw picture, which can start after 512 bytes of any kind, in what can still be a zipped, a
/// `WL` (CDR versions 1 and 2) or a FreeHand drawing: those are told by offsets that can lie past `head`.
pub(super) fn read_in_parts(name: &str, head: &[u8]) -> Option<&'static Format> {
    let takes_parts = |format: &Format| reader_of(format, head).takes_parts();
    let named = detect(name, head).filter(|format| takes_parts(format) && !may_be_jpeg_ls(name, head))?;
    let drawing = || head.starts_with(b"PK\x03\x04") || head.starts_with(b"WL") || vectorcraft_freehand::may_wrap_drawing(head);
    if detect_prefix(name, head).is_none_or(|format| format.id != named.id) || (named.id == "pict" && drawing()) {
        return None;
    }
    let told = match named.id {
        // A shorter head is the whole file.
        "hpgl" if head.len() < vectorcraft_doc::source::HEAD => vectorcraft_cad::hpgl::is_named_hpgl(head),
        "hpgl" => vectorcraft_cad::hpgl::head_tells_hpgl(head),
        // Plot instructions only identify the HP-GL format.
        _ => match detect("", head).filter(|format| format.id != "hpgl") {
            Some(format) => takes_parts(format),
            None => named.id == "tga" && super::tgaread::is_targa(head),
        },
    };
    told.then_some(named)
}

/// The reader of a `format` file that starts with `head`: that of EPS files for PostScript, which a
/// `.ai` or `.ait` file can be too, else the one that the format names.
pub(super) fn reader_of(format: &Format, head: &[u8]) -> Reader {
    if vectorcraft_pdf::is_postscript(head) { Reader::Source(super::eps::read) } else { format.reader }
}

/// Whether the file `name`, which starts with `head`, could still turn out to be JPEG-LS, which only an
/// importer plug-in reads: `head` ends before the frame header that tells it from JPEG, and the name
/// is not a JPEG file's.
fn may_be_jpeg_ls(name: &str, head: &[u8]) -> bool {
    matches!(craft_image_codecs::detect_prefix(head), craft_image_codecs::Detection::NeedBytes(_))
        && super::formats::recognized_format(&super::extension(name)).is_none_or(|format| format.id != "jpg")
}

/// Reads the image of a raster image file ([`raster_image_from`]). The image of a PNG, JPEG, GIF or WebP
/// file keeps the file's own bytes unless its orientation turns it, so such a file is read whole, into one
/// buffer that the image shares.
pub(super) fn read_image(file: FileSource<'_>, _: &Reading<'_>) -> Result<RasterImage> {
    raster_image_from(file)
}

/// What the raster image file `file` of `format`, read into `doc` with the solid color `shapes`, says
/// about the profile of its colors; `None` for a file of another kind. `stores_rgb` is what its reader
/// says ([`Reading::stores_rgb`]). Fails when the file changed until this was read.
fn image_profile(
    doc: &Document,
    shapes: &ShapeColors,
    format: &Format,
    file: FileSource<'_>,
    stores_rgb: Option<bool>,
) -> Result<Option<ImageProfile>> {
    if !format.raster {
        return Ok(None);
    }
    let profile = ImageProfile::of(doc, shapes, format.id, file, stores_rgb)?;
    file.finish()?;
    Ok(profile)
}

/// The image of the raster image file `source`, read by the reader of `format`. A file on disk that
/// changed during the read is an error.
fn image_of(format: &Format, source: FileSource<'_>, reading: &Reading<'_>) -> Result<RasterImage> {
    let Reader::Image(read) = format.reader else { return FileBytes::at_hand(source).raster_image() };
    let image = read(source, reading);
    source.finish()?;
    image
}

/// Runs `read` with what a reader is told of the file `name` that File › Place reads with `options`. Its
/// inks go through the active color settings.
fn reading_to_place<T>(name: &str, options: &LoadOptions, read: impl FnOnce(&Reading<'_>) -> T) -> T {
    let (icc_left_out, stores_rgb, layers_unread) = Default::default();
    read(&Reading { name, options, through: None, icc_left_out: &icc_left_out, stores_rgb: &stores_rgb, layers_unread: &layers_unread })
}

/// The image of the raster image file `name` (`source`) for File › Place, read by the reader of `format`
/// that File › Open uses. It tells whether its RGB numbers have a profile ([`RasterImage::untagged`]).
pub(crate) fn image_to_place(name: &str, format: &Format, source: FileSource<'_>, options: &LoadOptions) -> Result<RasterImage> {
    reading_to_place(name, options, |reading| {
        let mut img = image_of(format, source, reading)?;
        note_untagged(&mut img, format.id, source, reading.stores_rgb.get())?;
        Ok(img)
    })
}

/// The parts of the file `name` (`source`) of `format` that File › Place of its page `page` (1-based) reads,
/// which File › Open of that page reads too ([`excerpt_of`]). `None` when it takes the whole file.
pub(crate) fn page_to_place<'b>(
    name: &str,
    format: &Format,
    source: FileSource<'_>,
    page: usize,
    options: &LoadOptions,
    excerpt: &'b mut Option<Arc<Vec<u8>>>,
) -> Result<Option<FileSource<'b>>> {
    let options = LoadOptions { pages: Some(page.to_string()), ..options.clone() };
    reading_to_place(name, &options, |reading| excerpt_of(format, source, reading, excerpt))
}

/// The parts that a [`Reader::Excerpt`] reader of `format` takes of `source`, a file on disk, kept in
/// `excerpt`. `None` when the reader takes the whole file, for any other reader and for a file in memory. A
/// reader error is returned directly.
fn excerpt_of<'b>(
    format: &Format,
    source: FileSource<'_>,
    reading: &Reading<'_>,
    excerpt: &'b mut Option<Arc<Vec<u8>>>,
) -> Result<Option<FileSource<'b>>> {
    let (Reader::Excerpt(take), FileSource::File(_)) = (reader_of(format, source.head()), source) else { return Ok(None) };
    let Some(bytes) = take(source, reading)? else { return Ok(None) };
    source.finish()?;
    Ok(Some(FileSource::Shared(excerpt.insert(Arc::new(bytes)))))
}

/// `source` for the reader of `format`: for a [`Reader::Excerpt`] reader, the parts of a file on disk that
/// it takes ([`excerpt_of`]), or the whole file when it takes no parts. Any other source is given back as it
/// is.
fn excerpted<'a: 'b, 'b>(
    format: &Format,
    source: FileSource<'a>,
    reading: &Reading<'_>,
    excerpt: &'b mut Option<Arc<Vec<u8>>>,
) -> Result<FileSource<'b>> {
    match excerpt_of(format, source, reading, excerpt)? {
        Some(parts) => Ok(parts),
        None if matches!(reader_of(format, source.head()), Reader::Excerpt(_)) => Ok(source.whole()?),
        None => Ok(source),
    }
}

/// An excerpt reader's error is returned without opening the whole-file buffer.
#[cfg(test)]
#[test]
fn excerpt_errors_are_returned_without_a_whole_file_read() {
    let dir = vectorcraft_testkit::TempDir::new("excerpt-error");
    let path = dir.join("art.pdf");
    std::fs::write(&path, b"%PDF-1.7").unwrap();
    let file = reader::OpenFile::open(&path).unwrap();
    let format = format("pdf").unwrap().with_reader(Reader::Excerpt(|_, _| Err(err("excerpt error"))));
    let (icc_left_out, stores_rgb, layers_unread) = Default::default();
    let reading = Reading {
        name: "art.pdf",
        options: &LoadOptions::default(),
        through: None,
        icc_left_out: &icc_left_out,
        stores_rgb: &stores_rgb,
        layers_unread: &layers_unread,
    };
    let mut excerpt = None;
    let result = excerpted(&format, FileSource::File(&file), &reading, &mut excerpt);
    assert_eq!(result.unwrap_err().to_string(), "excerpt error");
    assert!(!file.is_held_whole());
}

/// [`load_with`], the inks of a raster image file, of a drawing's images or of a PDF's art turned into
/// RGB with the color settings `through` where they can't be kept. Without them, a raster image file's
/// go through the working settings and those of the others through the active ones.
fn load_through(
    name: &str,
    source: FileSource<'_>,
    opts: &LoadOptions,
    through: Option<&std::sync::Arc<vectorcraft_color::cms::Cms>>,
    opened: Option<&PdfRead>,
) -> Result<Loaded> {
    let (format, source) = readable(name, source, opts)?;
    let [left_out, unread] = [false; 2].map(std::cell::Cell::new);
    let stores_rgb = std::cell::Cell::new(None);
    let reading = Reading { name, options: opts, through, icc_left_out: &left_out, stores_rgb: &stores_rgb, layers_unread: &unread };
    let mut excerpt = None;
    let original_len = source.len();
    let source = excerpted(format, source, &reading, &mut excerpt)?;
    let original_len = (source.len() != original_len).then_some(original_len);
    let raster_inks = through.map_or_else(vectorcraft_color::cms::working, std::sync::Arc::clone);
    // The fonts the file is read in, read first: importers measure type as they read it, and a
    // change of the fonts after this measures the document again ([`crate::Session::poll_fonts`]).
    let fonts_generation = crate::cmd::fonts::generation();
    let _fonts = own_fonts_only();
    // What the other readers make of a file's type depends on the installed fonts (names, spacing,
    // notes), so their lookups wait for the first scan. A file without type makes none.
    let _wait = (!matches!(format.id, "vectorcraft" | "template" | "freehand")).then(|| FontWait::current().waiting().enter());
    let read = match reader_of(format, source.head()) {
        Reader::Source(read) => {
            let result = read_source(format, read, source, &reading, &raster_inks);
            source.finish()?;
            Some(result?)
        }
        _ => None,
    };
    let pdf = PdfSource { original_len, opened };
    if read.is_some() || !matches!(format.id, "pdf" | "ai" | "ait") {
        return loaded(format, source, &reading, read, &raster_inks, fonts_generation, pdf);
    }
    loaded_noting_inks(format, source, &reading, &raster_inks, fonts_generation, pdf)
}

/// The result of parsing a file as PDF.
pub(crate) type PdfRead = std::result::Result<vectorcraft_pdf::Opened, vectorcraft_pdf::PdfError>;

/// The original length of an excerpted PDF and the parse result when available.
struct PdfSource<'a> {
    original_len: Option<u64>,
    opened: Option<&'a PdfRead>,
}

/// [`loaded`] for a PDF or `.ai` file, with the inks of its art noted ([`importing_drawing`]). It is apart
/// from [`load_through`], which waits while an EPS file reads the files placed in it: the documents
/// passed on here would take stack at each level.
#[inline(never)]
fn loaded_noting_inks(
    format: &'static Format,
    source: FileSource<'_>,
    reading: &Reading<'_>,
    raster_inks: &std::sync::Arc<Cms>,
    fonts_generation: u64,
    pdf: PdfSource<'_>,
) -> Result<Loaded> {
    let mut noted = None;
    let mut read = importing_drawing(&mut noted, reading.through, || loaded(format, source, reading, None, raster_inks, fonts_generation, pdf));
    if let Ok(loaded) = &mut read {
        loaded.inks = noted;
    }
    read
}

/// What a [`Reader::Source`] made of a file, with the file's format when it is another one.
type SourceRead = (Option<&'static Format>, Box<reader::Read>);

/// The file `source` of `format` that [`load_through`] reads: what its reader made of it (`read`), or
/// what is read here for the formats without a [`Reader::Source`]. An EPS file can draw placed EPS files
/// as it is read, each read in turn while the one around it waits: `read` is kept on the heap and this
/// is a function of its own, so that a level takes little stack.
#[inline(never)]
fn loaded(
    mut format: &'static Format,
    source: FileSource<'_>,
    reading: &Reading<'_>,
    read: Option<SourceRead>,
    raster_inks: &std::sync::Arc<Cms>,
    fonts_generation: u64,
    pdf: PdfSource<'_>,
) -> Result<Loaded> {
    let opts = reading.options;
    let file = FileBytes::at_hand(source);
    let bytes = file.bytes();
    let title = file_name(reading.name);
    // The File Info a PDF, `.ai` or `.ait` gives.
    let mut file_info = None;
    let mut converted = false;
    let mut preview_only = false;
    let mut eps_preview = false;
    let mut native_editable_eps = false;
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
    let mut shapes = ShapeColors::default();
    let (mut doc, mut warnings, restored) = match (format.id, read) {
        // The formats after this one are read from `bytes`: the whole file, or the parts of it that
        // [`excerpted`] took. [`Reader::Image`] reads raster images from the source.
        (_, Some((other, read))) => {
            (icc_left_out, layers_unread) = (reading.icc_left_out.get(), reading.layers_unread.get());
            let reader::Read { doc, warnings, native, restored, inks: noted, svg, eps, preview_only: only_preview, shapes: colors } = *read;
            format = other.unwrap_or(format);
            (inks, preview_only, shapes) = (noted, only_preview, colors);
            if let Some(native) = native {
                (native_pdf_compatible, native_has_preview, converted) = (Some(native.pdf_compatible), native.has_preview, native.old);
            }
            (svg_physical_size, svg_placeholders) = (svg.physical_size, svg.placeholders);
            if let Some(eps) = eps {
                (eps_preview, native_editable_eps) = (eps.preview, eps.editable && format.id == "eps");
            }
            (doc, warnings, restored)
        }
        ("pdf" | "ai" | "ait", None) => {
            // The file is read and checked once, for the document it carries, its pages, the
            // editor's copy and its File Info.
            vectorcraft_doc::cancel::check()?;
            let parsed;
            let opened = match pdf.opened {
                Some(opened) => opened,
                None => {
                    parsed = file.open_pdf(opts.password.as_deref());
                    &parsed
                }
            };
            let original_len = pdf.original_len;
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
            let named_artboard = native.as_ref().and_then(|e| e.active_artboard);
            let fallback_to_pages =
                format.id == "pdf" && restore_native && (native.is_some() || opened.as_ref().is_ok_and(vectorcraft_pdf::Opened::has_editing_file));
            let editing = native
                .map(|e| (e.intact, Some(e.data)))
                .or_else(|| fallback_to_pages.then_some((true, None)))
                .map(|(intact, data)| (intact, move || data));
            let imported_placeholder = std::cell::Cell::new(None);
            let imported = || {
                let result = match opened {
                    Ok(o) => super::pdfimport::import(bytes, o, opts, format.id != "pdf", original_len),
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
                            with_page_setup(&mut doc, &mut warnings, o, pages.bleed);
                            vectorcraft_doc::cancel::check()?;
                            editing_data = true;
                            return Ok((doc, warnings));
                        }
                        Err(read) => layers = Some(read),
                    }
                }
                let page = imported();
                // Layers that only waited on a PDF part that can't be imported open as they would
                // have without it. A placeholder is no loss to note.
                if let Err(e) = &page
                    && !matches!(e, EngineError::Cancelled)
                    && let Ok(o) = opened
                    && let Some((mut doc, mut warnings)) = layers.take().and_then(|l| l.open_alone(None))
                {
                    with_page_setup(&mut doc, &mut warnings, o, o.trim_pages().bleed);
                    if !is_placeholder(e) {
                        warnings.insert(0, unread_pdf_part(e));
                    }
                    vectorcraft_doc::cancel::check()?;
                    editing_data = true;
                    return Ok((doc, warnings));
                }
                match page {
                    Ok(mut r) => {
                        vectorcraft_doc::cancel::check()?;
                        let empty = draws_nothing(&r.document) && r.warnings.iter().all(|w| is_page_note(w));
                        // Layers that only waited on a page that has nothing for them (below) open as
                        // they would have without it, in the fonts it carries.
                        if (r.only_text || empty)
                            && let Ok(o) = opened
                            && let Some(mut read) = layers.take_if(|l| l.opens_alone()).and_then(|l| l.open_alone(None))
                        {
                            let pages = o.trim_pages();
                            if opts.embedded_fonts
                                && vectorcraft_eps::PageFonts::wanted_by(&read.0, widths().embedded())
                                && let Some(refitted) = refit_ai_layers(&read.0, &r.document, |fonts| {
                                    let copy = editing_copy(o, opts)?;
                                    vectorcraft_eps::ai_layers_alone_decoded_with_fonts(
                                        copy,
                                        &pages.sizes,
                                        pages.user_unit,
                                        opts.legacy_names,
                                        widths(),
                                        Some(fonts),
                                    )
                                    .or_else(|layers| layers.open_alone(Some(fonts)).ok_or(()))
                                    .ok()
                                })
                            {
                                read = refitted;
                            }
                            let (mut doc, mut warnings) = read;
                            with_page_setup(&mut doc, &mut warnings, o, pages.bleed);
                            vectorcraft_doc::cancel::check()?;
                            editing_data = true;
                            return Ok((doc, warnings));
                        }
                        // The editor's copy, read once the import is done with the pages, unless
                        // its layers were read before it.
                        let private = layers.is_none().then(|| opened.as_ref().ok().and_then(|o| editing_copy(o, opts))).flatten();
                        // Pages of text alone: the editing copy alone where it reads, as for a file
                        // saved without its PDF part (#1387: else the page, which is the art). So too
                        // pages that draw nothing at all: there is no page art to check the layers
                        // against, and the empty page would lose all of it.
                        // A page is empty only when nothing on it was skipped (an image that can't be
                        // decoded draws nothing either): its notes are at most the page's own. A link is no
                        // art, and the warning for those left out is in `r.links`.
                        let copy_alone = || {
                            let private = private.as_ref().or_else(|| layers.as_ref().map(vectorcraft_eps::AiLayers::data))?;
                            let fonts = vectorcraft_eps::PageFonts::of(&r.document);
                            // A page of text can hold what the copy has and this can't read.
                            Some(editing_copy_alone(private, opts, widths(), Some(&fonts), empty))
                        };
                        let alone = (!opts.explicit_crop_box && (r.only_text || empty))
                            .then(copy_alone)
                            .flatten()
                            .and_then(|read| read.ok())
                            .map(|(doc, warnings)| outlined_if_asked(doc, warnings, opts));
                        vectorcraft_doc::cancel::check()?;
                        let (mut doc, mut warnings, read, mismatch) = match alone {
                            Some((mut doc, mut warnings)) => {
                                PdfCmyk::of(&r.document, &r.warnings).give(&mut doc, &mut warnings);
                                (doc, warnings, true, false)
                            }
                            None => {
                                // Picked pages don't take the layers of the editor's copy, which
                                // still says what size their type is.
                                if opts.pages.is_some()
                                    && let Ok(o) = opened
                                {
                                    recover_type_sizes(o, opts, &mut r.document)?;
                                }
                                let layers = layers
                                    .or_else(|| private.map(|p| vectorcraft_eps::AiLayers::decoded(p).with_page_widths(widths())))
                                    .map(|layers| {
                                        beside_pages(layers, opened.as_ref().ok(), (r.graphic_style_trim_transform, r.trims_apart), r.art_pages)
                                            .with_bounding_source(r.bounding_source)
                                            .with_srgb_but(r.srgb_but, r.apart)
                                    });
                                through_editing_data(layers, opts, r.document, r.warnings, r.user_unit)?
                            }
                        };
                        visual_mismatch = mismatch;
                        editing_data = read;
                        // The objects of the editor's copy have their own links as URLs, also those that
                        // take type or art from the pages. Links left out of the pages are no loss to them.
                        if !read {
                            r.links.add_to(&mut doc, &mut warnings);
                        }
                        Ok((doc, warnings))
                    }
                    // Saved without its PDF part: the editing copy is all the file has (`pages` that
                    // name every page read it as the whole file). The notice's page still has the
                    // document's bleed and CMYK profile.
                    Err(e) if is_placeholder(&e) => {
                        vectorcraft_doc::cancel::check()?;
                        opened
                            .as_ref()
                            .ok()
                            .and_then(|o| Some((o, from_editing_data_alone(o, opts, layers.as_ref())?)))
                            .map_or(Err(e), |(o, read)| {
                                let (mut doc, mut warnings) = read?;
                                let bleed = if opts.explicit_crop_box { [0.0; 4] } else { o.trim_pages().bleed };
                                with_page_setup(&mut doc, &mut warnings, o, bleed);
                                vectorcraft_doc::cancel::check()?;
                                Ok(outlined_if_asked(doc, warnings, opts))
                            })
                            .inspect(|_| editing_data = true)
                    }
                    // A PDF part that can't be read (a stream the import refuses): the editing copy
                    // alone where it reads, else the error.
                    Err(e) => {
                        drop(layers);
                        without_pdf_part(file, recovery_opts, e).inspect(|_| {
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
                && let Ok(o) = opened
            {
                let fallback = LoadOptions { text_as: fallback_text, ..recovery_opts.clone() };
                (read.0, read.1) = pdf_part_again(bytes, o, &fallback, original_len, std::mem::take(&mut read.1), widths)?;
                vectorcraft_doc::cancel::check()?;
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
                && let Ok(o) = opened
            {
                read.0.opened_artboard = restored_artboard(&read.0, named_artboard, o);
            }
            read
        }
        _ if format.raster => {
            let mut img = noting_inks(&mut inks, raster_inks, || image_of(format, source, reading))?;
            if format.id == "pcraft" {
                img.blob = crate::cmd::links::readable_and_kept(img.blob, true, false)?;
            }
            let note = img.note.take();
            icc_left_out = img.icc_left_out;
            (image_doc(&title, img)?, note.into_iter().collect(), false)
        }
        _ => return Err(err(format!("{} files can't be opened yet", format.label))),
    };
    // A PDF, `.ai` or `.ait` read from its pages or its editing copy, not restored from the document
    // it carries, opens with the File Info it gives (a PostScript `.ai` gives none).
    if matches!(format.id, "pdf" | "ai" | "ait")
        && !restored
        && let Some(info) = file_info
    {
        super::super::fileinfo::read_pdf(&mut doc.metadata, info);
    }
    initialize_file_threads(&mut doc, restored, !matches!(format.id, "vectorcraft" | "template"));
    // Native files also carry saved Repeater boundaries, but do not set `restored`.
    if restored || matches!(format.id, "vectorcraft" | "template") {
        let (sampled, warning) = crate::session::sample_loaded_repeaters(doc)?;
        doc = sampled;
        warnings.extend(warning.map(String::from));
    }
    doc.type_measured.set(fonts_generation);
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
    warnings.extend(vectorcraft_tools::distort::perspective::PerspectiveGrid::unreadable(&doc));
    let image_profile = image_profile(&doc, &shapes, format, source, reading.stores_rgb.get())?;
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
        shapes,
        inks,
        layers_unread,
        svg_placeholders,
    })
}

/// Import SVG text, reading the files its images link to (relative links from `folder`, the SVG's
/// own): rasters stay linked, SVG files become art, missing ones placeholders (see
/// [`vectorcraft_svg::ImportOptions`]).
pub(crate) fn import_svg(text: &str, folder: Option<&str>) -> Result<(Document, Vec<String>)> {
    import_svg_finding(text, folder, None, &std::collections::HashSet::new(), vectorcraft_svg::ImportSizing::Legacy)
        .map(|read| (read.document, read.warnings))
}

/// [`import_svg`] for a document opened from an SVG, at `file` when it has a path: with the variable data
/// the file carries (SVG Options › Include Variable Data), read as [`crate::cmd::variablecmds::svg_library`]
/// says. Variable data that can't be read is left out with a warning; the art opens either way.
pub(super) fn open_svg(
    text: &str,
    folder: Option<&str>,
    file: Option<&str>,
    sizing: vectorcraft_svg::ImportSizing,
) -> Result<vectorcraft_svg::Imported> {
    let library = crate::cmd::variablecmds::svg_library(text);
    let ids = library.as_ref().and_then(|library| library.as_ref().ok()).map(|library| library.elements()).unwrap_or_default();
    let mut read = import_svg_finding(text, folder, file, &ids, sizing)?;
    match library {
        Some(Ok(library)) => read.warnings.extend(crate::cmd::variablecmds::give_svg_library(&mut read.document, library, &read.found)),
        Some(Err(error)) => read.warnings.push(format!("{VARIABLE_DATA_UNREAD}: {error}")),
        None => {}
    }
    Ok(read)
}

/// [`import_svg`] of the SVG at `file`, when it has a path, also returning the object made of each
/// element whose id `ids` lists and the placeholders of the linked images SVG import didn't read.
fn import_svg_finding(
    text: &str,
    folder: Option<&str>,
    file: Option<&str>,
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
    vectorcraft_svg::import_noting_placeholders(text, &vectorcraft_svg::ImportOptions { folder, file, read: Some(&read) }, ids, sizing).map_err(err)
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
    let file = read_with_prefs(s, name, FileSource::Borrowed(bytes), ReadFrom::now(path), p)?;
    open_read(s, file)
}

/// The first half of [`open_bytes_with`], and of `document.open` with a file it read or left on disk:
/// `input` read as [`read_for_open`] reads it, with the preferences of `s`.
fn read_with_prefs(s: &Session, name: &str, input: FileSource<'_>, from: ReadFrom, p: &Value) -> Result<ReadFile> {
    let update_links = s.prefs.update_links == "automatically";
    let p = s.prefs.with_open_import_choices(p);
    read_source_for_open(name, input, from, &p, update_links, s.prefs.low_res_proxy_eps, false)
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
    /// The version of that file that was read, when a save can write back to it.
    own_file: Option<super::OwnFile>,
    /// The file the document counts as open from when Save doesn't write back to it
    /// ([`crate::DocState::source_file`]).
    source_file: Option<crate::SourceFile>,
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
    /// The first read, kept until the linked files of the new decode are read ([`ReadFile::keep_first_read`]).
    first: Option<Box<FirstRead>>,
    /// The document with its linked files, while it is put back as it was before the policies and its linked
    /// files are still to be read again ([`ReadFile::apply_policies_again`]).
    before: Option<Box<BeforePolicies>>,
    /// The document before its dimensions were redrawn in its color mode, when some were. Boxed, as
    /// `taken` is.
    redrawn: Option<Box<RedrawnDimensions>>,
}

/// A file whose inks became RGB as it was before [`ReadFile::decode_again`] decoded it again: the fields of
/// [`ReadFile`] that this replaces, to put back when its answer can't be applied any more or an image it had
/// is missing ([`ReadFile::put_back`]).
struct FirstRead {
    loaded: Loaded,
    links: Resolved,
    policy_changed: bool,
    rest: Option<Rest>,
    left: Option<Left>,
    type_left: bool,
    document_fonts: Option<crate::cmd::documentfonts::Loaded>,
    taken: Option<Box<TakenImages>>,
    tagged: Option<Box<TaggedDocument>>,
    decoded: Option<Box<DecodedImages>>,
    linked: Option<Box<LinkedInks>>,
}

/// The ids of the objects that `rows` of [`Resolved`] list.
fn link_ids(rows: &[Value]) -> HashSet<u64> {
    rows.iter().filter_map(|row| row["ids"].as_array()).flatten().filter_map(Value::as_u64).collect()
}

/// A document tagged with a profile as it was, linked files included, when it was put back as it was before
/// the policies. A linked file that is gone when they are read again keeps what it shows here, even
/// when another file of the same name is found.
struct BeforePolicies {
    doc: Document,
    /// What became of its linked files.
    links: Resolved,
}

impl BeforePolicies {
    /// `doc`, the document read again with its linked files (`links`), shows those that are gone, or can't
    /// be read, as they were read before, and the modified ones it doesn't update. A substitute for a
    /// missing file is reported as missing before it can be installed. One that was missing
    /// before stays missing. The files left unread that a placed document kept so links to are named again,
    /// and so are the swatches that the spot plates of an image kept so do not replace.
    /// Adds the color settings of what it shows so to `inks` → the notes to give:
    /// [`KEPT_LINKS`] when files are gone, and [`OLD_INK_COLORS`] when the inks of an image would become
    /// other colors now.
    fn keep_links(&self, doc: &mut Document, links: &mut Resolved, inks: &mut Option<InkSource>) -> Vec<&'static str> {
        let missing_before = link_ids(&self.links.missing);
        let missing = link_ids(&links.missing);
        let source = |id: NodeId| (!missing_before.contains(&id.0)).then_some(id);
        // The previews of CMYK images are made again through the settings `doc` opens with.
        let (given, previews) = watch_inks_and_previews(|| crate::cmd::links::give_back(doc, &self.doc, source, links, false, None));
        let mut add = |source: InkSource| inks.get_or_insert_default().add(source);
        if let Some(previews) = previews {
            add(previews);
        }
        let through = crate::cmd::links::own_colors(doc);
        let mut old_inks = false;
        for path in given {
            // The files it links to that were left unread then still are.
            if let Some(left) = self.links.nested_left.get(&path) {
                links.warn_of_file(&path, left.clone());
            }
            if let Some(warnings) = self.links.swatch_warnings.get(&path) {
                links.warn_of_swatches(&path, warnings.clone());
            }
            let Some(source) = self.links.inks.get(&path).cloned() else { continue };
            if source.changed(&through) {
                old_inks = true;
            } else {
                add(source.clone());
            }
            links.inks.insert(path, source);
        }
        let still = link_ids(&links.missing);
        let kept: HashSet<u64> = missing.difference(&still).copied().collect();
        for row in self.links.updated.iter().filter(|row| !link_ids(std::slice::from_ref(*row)).is_disjoint(&kept)) {
            // The warnings about an updated file start with its name or its path.
            let named = |w: &str| ["name", "path"].iter().filter_map(|key| row[*key].as_str()).any(|name| w.starts_with(&format!("{name}: ")));
            for warning in self.links.warnings.iter().filter(|w| named(w)) {
                if !links.warnings.contains(warning) {
                    links.warnings.push(warning.clone());
                }
            }
            links.updated.push(row.clone());
        }
        let notes = [(!kept.is_empty()).then_some(KEPT_LINKS), old_inks.then_some(OLD_INK_COLORS)];
        notes.into_iter().flatten().collect()
    }
}

/// A linked spot PSD that is gone when the links of its document are read again shows what the first read
/// gave, with the spot swatch that the document lacked and the warning about the swatch that it had.
#[cfg(test)]
#[test]
fn a_restored_legacy_preview_keeps_its_spot_swatch_warning() {
    use super::tests_psdread::{spot_inks, wide_spot_psd, with_an_older_preview};
    use crate::cmd::links::{LinkBase, resolve, resolve_with_first_read};

    let dir = vectorcraft_testkit::TempDir::new("psd-kept-swatch-warning");
    let path = dir.join("spots.psd");
    let bytes = wide_spot_psd([127, 255]);
    std::fs::write(&path, &bytes).unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 40})).unwrap();
    s.execute("swatch.new", &json!({"name": "TestBlue", "color": "#ff00ff"})).unwrap();
    with_an_older_preview(path.to_str().unwrap(), &bytes, &mut s);
    let mut second = s.doc().unwrap().doc.as_ref().clone();
    let mut first = second.clone();
    let base = LinkBase::file(None);
    let links = resolve(&mut first, base, false, false);
    let warning = "the document's swatch `TestBlue` is kept: it is a process color, so the plate prints as process inks";
    let conflicts = |read: &Resolved| read.warnings.iter().filter(|note| note.as_str() == warning).count();
    assert_eq!((links.updated.len(), conflicts(&links)), (0, 1));

    std::fs::remove_file(path).unwrap();
    let mut after = resolve_with_first_read(&mut second, base, false, false, Some(&first));
    assert_eq!((after.missing.len(), conflicts(&after)), (1, 0));
    let before = BeforePolicies { doc: first, links };
    let notes = before.keep_links(&mut second, &mut after, &mut None);
    assert_eq!(notes, [KEPT_LINKS]);
    assert_eq!((after.missing.len(), conflicts(&after)), (0, 1));
    assert_eq!(spot_inks(&second), [Some(true), Some(false)]);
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
        self.inks.changed(&crate::cmd::links::own_colors(doc))
    }
}

/// A raster image file, a drawing or a Word file whose inks became RGB as it was decoded, or a PDF whose
/// pages open as links with previews of them, to decode it again when the color settings they go through
/// changed before it opens ([`ReadFile::decode_again`]).
struct InkFile {
    name: String,
    /// `None` when there wasn't the memory to keep it, or the system couldn't keep it open: the file
    /// then opens in the colors it was decoded in.
    file: Option<FileInput>,
    /// What was left to do once it was decoded.
    rest: Rest,
    /// The color settings the inks last went through.
    inks: InkSource,
    /// The stamp a file opened with `linkPages` had when it was read.
    stamp: Option<crate::SourceStamp>,
}

impl InkFile {
    /// The file `name`, read when it had `stamp`, whose pages the document `loaded` links to
    /// ([`linked_pages`]). It shares the bytes that the placed pages keep.
    fn of_pages(name: &str, loaded: &Loaded, rest: Rest, stamp: Option<crate::SourceStamp>) -> Option<Self> {
        let inks = loaded.inks.clone()?;
        let file = loaded.doc.images.values().next().map(|page| FileInput::Bytes(Arc::clone(&page.bytes)));
        Some(Self { name: name.to_owned(), file, rest, inks, stamp })
    }

    /// The file `name` (`file`) that `loaded` was decoded from. A file that was read in parts is left on
    /// disk when it is a raster image file or has more than [`super::MAX_HELD_DRAWING`] bytes, and any
    /// other file is kept in memory. One left on disk is known to have changed by its length, its times
    /// and which file it is, not by its contents. `None` when no inks became RGB.
    fn of(name: &str, file: FileSource<'_>, loaded: &Loaded, rest: Rest) -> Result<Option<Self>> {
        let Some(inks) = loaded.inks.clone() else { return Ok(None) };
        let stays_on_disk = loaded.format.raster || file.len() > super::MAX_HELD_DRAWING;
        let file = match file {
            FileSource::File(on_disk) if stays_on_disk && !on_disk.is_held_whole() => Some(FileInput::File(on_disk.again())),
            _ if !has_room_to_keep(file) => None,
            _ => match file.whole() {
                Ok(file) => FileBytes::at_hand(file).kept().map(FileInput::Bytes),
                Err(SourceError::Memory) => None,
                Err(e) => return Err(e.into()),
            },
        };
        Ok(Some(Self { name: name.to_owned(), file, rest, inks, stamp: None }))
    }
}

/// Whether all of `file` can be read into memory to be decoded again. One on disk past the limit of one chunk
/// of a FreeHand drawing, the largest file that is kept, needs free memory for that where it is known.
fn has_room_to_keep(file: FileSource<'_>) -> bool {
    let FileSource::File(on_disk) = file else { return true };
    on_disk.is_held_whole()
        || file.len() <= vectorcraft_freehand::Limits::default().max_input as u64
        || vectorcraft_doc::source::free_memory().is_none()
        || need_memory(file.len()).is_ok()
}

/// A large file on disk is kept for a second decoding only where there is the memory for all of it.
#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn a_large_file_is_kept_to_decode_again_only_in_free_memory() {
    use vectorcraft_doc::source::{OpenFile, SPARE_MEMORY, with_free};

    let dir = vectorcraft_testkit::TempDir::new("keep-large");
    let limit = vectorcraft_freehand::Limits::default().max_input as u64;
    let on_disk = |len: u64| {
        let path = dir.join(format!("{len}.fh11"));
        std::fs::File::create(&path).unwrap().set_len(len).unwrap();
        OpenFile::open(&path).unwrap()
    };
    let (small, large) = (on_disk(limit), on_disk(limit + 1));
    let kept = |file: &OpenFile, free| with_free(Some(free), None, || has_room_to_keep(FileSource::File(file)));
    let enough = SPARE_MEMORY + limit + 1;
    assert_eq!([kept(&large, enough - 1), kept(&large, enough), kept(&small, 0)], [false, true, true]);
}

/// Whether a second read of the file at `document` loses decoded artwork or substitutes a different file for a link
/// whose first path is gone.
pub(crate) fn lost_images(first: &Document, second: &Document, document: Option<&str>) -> bool {
    use crate::cmd::links::read_blob;
    use crate::cmd::place::dcs::{PlateComparison, compare_plate_files};

    /// The decoded content and link of each image or placed document.
    fn read(doc: &Document) -> Vec<(Option<&ImageBlob>, Option<&LinkInfo>)> {
        let mut art = Vec::new();
        doc.visit_stored(|node, _| match &node.kind {
            NodeKind::Image(image) => art.push((read_blob(doc, &image.key, false), image.link.as_ref())),
            NodeKind::PlacedDocument(placed) => art.push((read_blob(doc, &placed.key, true), Some(&placed.link))),
            _ => {}
        });
        art
    }
    let first = crate::cmd::links::with_brush_art(first);
    let second = crate::cmd::links::with_brush_art(second);
    let (first, second) = (read(&first), read(&second));
    first.len() != second.len()
        || first.into_iter().zip(second).any(|((read, first), (reread, second))| {
            read.is_some_and(|blob| {
                reread.is_none()
                    || first.is_some_and(|first| {
                        let path = second.map_or("", |link| link.path.as_str());
                        crate::cmd::links::replaced_missing_file(first, path, document, || {
                            first.hash.is_none()
                                || first.hash.as_ref() != second.and_then(|link| link.hash.as_ref())
                                || compare_plate_files(&blob.plate_files(), path, true) != PlateComparison::Unchanged
                        })
                    })
            })
        })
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

/// The color settings that turn the inks of `doc`, read from one of the files of [`InkFile`], into RGB
/// where they can't be kept: with the CMYK profile an answer assigned the document, as its other inks
/// show through it, else the working ones. Also whether that profile, if any, is the one they hold:
/// the working ones stand in for a profile that is no longer loaded.
fn ink_settings(doc: &Document) -> (std::sync::Arc<vectorcraft_color::cms::Cms>, bool) {
    let Some(cmyk) = crate::cmd::colormgmt::doc_profiles(doc).1 else { return (vectorcraft_color::cms::working(), true) };
    let through = vectorcraft_color::cms::for_document(None, Some(&cmyk));
    let assigned = through.settings().cmyk == cmyk;
    (through, assigned)
}

/// The color settings that the previews of the pages `doc` links to are drawn with: those of both
/// profiles it is assigned, else the working ones. Also whether they hold those profiles
/// ([`ink_settings`]).
fn page_settings(doc: &Document) -> (Arc<Cms>, bool) {
    let (rgb, cmyk) = crate::cmd::colormgmt::doc_profiles(doc);
    let through = crate::cmd::links::own_colors(doc);
    let holds = |assigned: Option<String>, held: &str| assigned.is_none_or(|name| name == held);
    let assigned = holds(rgb, &through.settings().rgb) && holds(cmyk, &through.settings().cmyk);
    (through, assigned)
}

/// Did `again`, linked pages read again, lose a preview that `before` has, such as for lack of memory?
fn lost_previews(before: &Document, again: &Document) -> bool {
    // For each page, in the order of the pages.
    let shown = |doc: &Document| {
        let mut shown = vec![];
        doc.walk(|n| {
            if let NodeKind::PlacedDocument(page) = &n.kind {
                shown.push(doc.images.get(&page.key).is_some_and(|blob| blob.proxy.is_some()));
            }
        });
        shown
    };
    let again = shown(again);
    shown(before).into_iter().enumerate().any(|(i, had)| had && again.get(i) != Some(&true))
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
    /// last taken in. The colors of the file's solid color `shapes` change with the working spaces
    /// under every policy.
    fn changed(&self, working: &vectorcraft_color::cms::ColorSettings, shapes: &ShapeColors) -> Option<ImagePolicies> {
        let now = ImagePolicies::of_settings(&self.doc, working).answered(self.policies.answer());
        let differ = if shapes.fills.is_empty() { now.differ_from(&self.policies) } else { !now.same_as(&self.policies) };
        differ.then_some(now)
    }
}

/// Reads the linked files of `doc` with the color settings the document opens with
/// ([`crate::cmd::links::resolve_with_first_read`]) → what became of them, and the settings noted when inks
/// of a file became RGB, in its pixels or its preview, as it was read. If `first` is given, substitutes
/// for its linked files are reported as missing.
fn resolve_links(
    doc: &mut Document,
    base: crate::cmd::links::LinkBase,
    update: bool,
    low_res_proxy_eps: bool,
    first: Option<&Document>,
) -> (Resolved, Option<InkSource>) {
    #[cfg(test)]
    LINK_READS.with(|n| n.set(n.get() + 1));
    // A linked file's type is measured where it is placed, once: in the installed fonts.
    let _wait = FontWait::current().waiting().enter();
    watch_inks_and_previews(|| crate::cmd::links::resolve_with_first_read(doc, base, update, low_res_proxy_eps, first))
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
    bytes: Arc<Vec<u8>>,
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
    use vectorcraft_eps::{LINKED_PAGE_PICTURES, LINKED_PLACEHOLDERS, LINKED_PREVIEWS};
    if !warnings.iter().any(|w| matches!(w.as_str(), LINKED_PAGE_PICTURES | LINKED_PLACEHOLDERS | LINKED_PREVIEWS)) {
        return;
    }
    let shows = crate::cmd::links::linked_import_previews(doc);
    warnings.retain(|w| match w.as_str() {
        LINKED_PLACEHOLDERS => shows.placeholder,
        LINKED_PREVIEWS => shows.preview,
        LINKED_PAGE_PICTURES => shows.page_picture,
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
        let mut unshown = BTreeSet::new();
        for p in self.svg_placeholders.extract_if(.., |p| !shown.contains(&p.key)) {
            *read.entry(p.warning).or_default() += 1;
            unshown.insert(p.key);
        }
        // The placeholder of an image whose file was read is no image of the document any more.
        self.doc.visit_images(|_, image| {
            unshown.remove(&image.key);
        });
        for key in &unshown {
            self.doc.images.remove(key);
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

/// Where the bytes of a file being opened were read from ([`read_stamped_for_open`]).
#[derive(Clone, Debug, Default)]
pub struct ReadFrom {
    pub path: Option<String>,
    /// The file's stamp ([`crate::SourceFile::stamp_of`]), taken just before its bytes were read: a file
    /// replaced since then, also before it was decoded, counts as changed, and so it does for pages
    /// opened linked to it. `None` when it isn't known.
    pub stamp: Option<crate::SourceStamp>,
}

impl ReadFrom {
    /// The file at `path`, whose bytes were read just now.
    fn now(path: Option<String>) -> Self {
        let stamp = path.as_deref().and_then(source_stamp);
        Self { path, stamp }
    }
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
            source.file = bytes.map(FileInput::from);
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
    read_file_for_open(name, FileBytes::Borrowed(bytes), path, p, update_links, low_res_proxy_eps, false)
}

/// [`read_for_open`], or with `ask` [`read_for_open_asking`], of a file the caller shares: a PDF's
/// reader, an image that keeps its file's bytes and a read that may decode the file again hold
/// `bytes` itself instead of a copy of the whole file each. When `bytes` has spare room of more than
/// an eighth of the file, they hold one copy cut to size; [`share_file`] gives a buffer that is
/// never copied.
pub fn read_shared_for_open(
    name: &str,
    bytes: &Arc<Vec<u8>>,
    path: Option<String>,
    p: &Value,
    update_links: bool,
    low_res_proxy_eps: bool,
    ask: bool,
) -> Result<ReadFile> {
    read_file_for_open(name, FileBytes::Shared(bytes), path, p, update_links, low_res_proxy_eps, ask)
}

/// [`read_stamped_for_open`] of a file that its caller read or left on disk ([`reader::opens_in_parts`]).
pub fn read_input_for_open(
    name: &str,
    input: FileInput,
    from: ReadFrom,
    p: &Value,
    update_links: bool,
    low_res_proxy_eps: bool,
    ask: bool,
) -> Result<ReadFile> {
    input.read(|input| read_source_for_open(name, input, from, p, update_links, low_res_proxy_eps, ask))
}

/// [`read_input_for_open`] of a file on disk that its caller keeps, to read it again with other params.
pub fn read_open_file_for_open(
    name: &str,
    file: &reader::OpenFile,
    from: ReadFrom,
    p: &Value,
    update_links: bool,
    low_res_proxy_eps: bool,
    ask: bool,
) -> Result<ReadFile> {
    read_source_for_open(name, FileSource::File(file), from, p, update_links, low_res_proxy_eps, ask)
}

/// A text, RTF or Word file as a new document of its text, decoded with the `text` options of
/// `document.open`'s params `p` ([`crate::cmd::place::text_document`]); any other file as
/// [`load_through`] reads it with `opts`. The inks of a Word file's pictures go through the color
/// settings `through` where they can't be kept, as those of other files do.
fn text_or_load(name: &str, file: FileSource<'_>, p: &Value, opts: &LoadOptions, through: &std::sync::Arc<Cms>) -> Result<Loaded> {
    use crate::cmd::place::{opens_as_text, text_document};
    let mut inks = None;
    let read = || FontWait::current().waiting().run(|| text_document(name, file, p, opts));
    let text = if opens_as_text(name, file.head()) {
        let read = noting_inks(&mut inks, through, read);
        if !matches!(read, Ok(None)) {
            file.finish()?;
        }
        read?
    } else {
        None
    };
    let Some((reader::Read { doc, warnings, .. }, format)) = text else { return load_through(name, file, opts, Some(through), None) };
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
        shapes: ShapeColors::default(),
        inks,
        layers_unread: false,
        svg_placeholders: vec![],
    })
}

/// The params of `document.open` that choose which part of a file comes in, or how it is read.
const IMPORT_OPTIONS: [&str; 19] = [
    "pages",
    "page",
    "cropTo",
    "crop",
    "password",
    "textAs",
    "layers",
    "hiddenLayers",
    "layerComp",
    "importSlices",
    "editingData",
    "legacyNameEncoding",
    "linkPages",
    "colorMode",
    "profileChoice",
    "dxf",
    "text",
    "importer",
    "params",
];

/// Whether the `document.open` params `p` give import options: which pages, layout or layers of the
/// file come in, how its text and colors are read, or what an importer plug-in is given. The same file opened
/// with others can be another document, so such a document doesn't stand for its file
/// ([`crate::DocState::source_file`]), nor does a request with them bring one to the front. The app
/// adds its preferences to `p` under other keys (`textAsDefault`, `svgSizing`). `null` and `{}` give
/// none.
pub fn gives_import_options(p: &Value) -> bool {
    gives_any(p, &IMPORT_OPTIONS)
}

/// Whether the `document.open` params `p` give an import option that isn't how a text file is read (`text`).
pub(super) fn gives_options_besides_text(p: &Value) -> bool {
    IMPORT_OPTIONS.iter().any(|key| *key != "text" && gives_any(p, &[key]))
}

/// Whether `p` has a value for one of `keys`: `null` and `{}` are none.
fn gives_any(p: &Value, keys: &[&str]) -> bool {
    keys.iter().any(|key| p.get(*key).is_some_and(|v| !v.is_null() && v.as_object().is_none_or(|o| !o.is_empty())))
}

/// Whether the `document.open` params `p` pick pages for a built-in reader to import. An importer
/// plug-in, and pages that open as links, take the whole file.
pub(super) fn picks_pages(p: &Value) -> bool {
    let as_links = p.get("linkPages").and_then(Value::as_bool) == Some(true);
    gives_any(p, &["pages", "page"]) && !gives_any(p, &["importer", "params"]) && !as_links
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
    read_file_for_open(name, FileBytes::Borrowed(bytes), path, p, update_links, low_res_proxy_eps, ask)
}

/// [`read_for_open_asking`] of `input`: a shared file is read as [`read_shared_for_open`] reads it.
pub fn read_file_for_open(
    name: &str,
    input: FileBytes<'_>,
    path: Option<String>,
    p: &Value,
    update_links: bool,
    low_res_proxy_eps: bool,
    ask: bool,
) -> Result<ReadFile> {
    read_stamped_for_open(name, input, ReadFrom::now(path), p, update_links, low_res_proxy_eps, ask)
}

/// [`read_file_for_open`] of a file read earlier, with its stamp from then.
pub fn read_stamped_for_open(
    name: &str,
    input: FileBytes<'_>,
    from: ReadFrom,
    p: &Value,
    update_links: bool,
    low_res_proxy_eps: bool,
    ask: bool,
) -> Result<ReadFile> {
    read_source_for_open(name, input.into(), from, p, update_links, low_res_proxy_eps, ask)
}

/// [`read_stamped_for_open`] of a file in memory or on disk. The error of a file that can't be read
/// names the copies that a save cut short left of it.
fn read_source_for_open(
    name: &str,
    input: FileSource<'_>,
    from: ReadFrom,
    p: &Value,
    update_links: bool,
    low_res_proxy_eps: bool,
    ask: bool,
) -> Result<ReadFile> {
    let path = from.path.clone();
    read_opened_source(name, input, from, p, update_links, low_res_proxy_eps, ask).map_err(|e| super::naming_kept_copies(path.as_deref(), e))
}

fn read_opened_source(
    name: &str,
    input: FileSource<'_>,
    from: ReadFrom,
    p: &Value,
    update_links: bool,
    low_res_proxy_eps: bool,
    ask: bool,
) -> Result<ReadFile> {
    let ReadFrom { path, stamp } = from;
    // All of a file in memory, and enough of one on disk to tell what reads it.
    let head = input.head();
    let opts = LoadOptions { path: path.clone(), ..LoadOptions::from_params("document.open", p)? };
    let choice = crate::cmd::colormgmt::ProfileChoice::param(p, "document.open")?;
    // Looked at before the file is decoded, which takes a while. A file of another size than what was
    // read has other contents by now, so the document doesn't stand for it.
    let now = path.as_deref().and_then(source_stamp);
    let replaced = now.is_some_and(|now| now.size != input.len());
    let before = path.as_ref().map_or(super::own_file::Before::NotTaken, |_| contents_for_own_file(name, stamp, input));
    // Linked pages, an importer plug-in and a text file don't read a PSD file's layers.
    let psd = || detect(name, head).is_some_and(|f| matches!(f.id, "psd" | "psb")) && !crate::cmd::place::opens_as_text(name, head);
    if opts.layer_comp.is_some() && (opts.link_pages || !psd()) {
        return Err(bad("document.open", LAYER_COMP_ONLY));
    }
    // The color mode `p` asks for converts the colors after the policies did, through the profiles
    // the document keeps.
    let color_mode = opts.color_mode;
    // Cut to size for the built-in readers. Linked pages check the file's size before they keep it
    // ([`FileBytes::kept`] cuts it to size), and a plug-in doesn't hold it.
    let mut compact = None;
    let given = input;
    let mut input = input;
    let waiting = || FontWait::current().waiting();
    let loaded = if opts.link_pages {
        let file = FileBytes::whole(input)?;
        waiting().run(|| linked_pages(name, file, path.as_deref(), &opts, &vectorcraft_color::cms::working(), stamp))?
    } else {
        match super::importer::pick(name, head, p)? {
            Some(_) if opts.layer_comp.is_some() => return Err(bad("document.open", LAYER_COMP_ONLY)),
            Some(plugin) => waiting().run(|| super::importer::load(name, input, path.as_deref(), &plugin, p))?,
            None => {
                let kept = LoadOptions { color_mode: None, ..opts.clone() };
                input = compacted_source(name, input, &mut compact)?;
                text_or_load(name, input, p, &kept, &vectorcraft_color::cms::working())?
            }
        }
    };
    let editable_alternative = if ask
        && std::path::Path::new(name).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("ai"))
        && loaded.visual_mismatch
        && p.get("editingData").is_none_or(Value::is_null)
    {
        FileBytes::whole(input)?.kept().map(|bytes| EditingSnapshot { name: name.to_owned(), bytes })
    } else {
        None
    };
    let rest = Rest { update_links, low_res_proxy_eps, color_mode };
    let source = if opts.link_pages { InkFile::of_pages(name, &loaded, rest, stamp) } else { InkFile::of(name, input, &loaded, rest)? };
    let source_file = path.clone().filter(|_| !replaced && !gives_import_options(p)).map(|path| crate::SourceFile {
        path,
        format: loaded.format.id.to_owned(),
        stamp,
    });
    let own_file = path.as_deref().and_then(|path| own_file_for_open(path, loaded.format.id, stamp, replaced, given, before));
    let mut file = ReadFile {
        loaded,
        as_template: false,
        editable_alternative,
        opts,
        path,
        own_file,
        source_file,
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
        first: None,
        before: None,
        redrawn: None,
    };
    if file.has_editable_alternative() || (ask && file.choice.is_none() && file.ask().is_some()) {
        return Ok(file);
    }
    file.finish_read()?;
    Ok(file)
}

/// [`super::OwnFile::before_decoding`] of the file `name` on disk, unless its first bytes show a format that
/// a document doesn't keep as its own file: of a large image the reader may take only a part.
fn contents_for_own_file(name: &str, stamp: Option<crate::SourceStamp>, input: FileSource<'_>) -> super::own_file::Before {
    let keeps = detect(name, input.head()).is_none_or(|format| SAVE_FORMATS.contains(&format.id));
    if keeps { super::OwnFile::before_decoding(stamp, input) } else { super::own_file::Before::NotTaken }
}

/// The version the document keeps when it opens with its own file, whose bytes are `input`. `before` comes from
/// [`contents_for_own_file`].
fn own_file_for_open(
    path: &str,
    format: &str,
    stamp: Option<crate::SourceStamp>,
    replaced: bool,
    input: FileSource<'_>,
    before: super::own_file::Before,
) -> Option<super::OwnFile> {
    if !SAVE_FORMATS.contains(&format) {
        return None;
    }
    if replaced { Some(super::OwnFile::changed_during_read(path)) } else { super::OwnFile::given(path, stamp, input, before) }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn opening_bytes_that_the_file_does_not_hold_keeps_the_file_changed() {
    let dir = vectorcraft_testkit::TempDir::new("own-file-open");
    let path = dir.join("art.svg").to_string_lossy().into_owned();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><rect width="20" height="10"/></svg>"#;
    let on_disk = format!("{svg}\n");
    std::fs::write(&path, &on_disk).unwrap();
    // An older version of the same size, read before the stamp was taken.
    let older = on_disk.replace("width=\"20\"", "width=\"30\"");
    assert_eq!(older.len(), on_disk.len());
    let stamp = source_stamp(&path);
    for (bytes, stamp, changed) in [
        (svg, None, true),
        (svg, stamp, true),
        (older.as_str(), None, true),
        (older.as_str(), stamp, true),
        (on_disk.as_str(), None, false),
        (on_disk.as_str(), stamp, false),
    ] {
        let from = ReadFrom { path: Some(path.clone()), stamp };
        let file = read_stamped_for_open("art.svg", FileBytes::Borrowed(bytes.as_bytes()), from, &json!({}), false, false, false).unwrap();
        let mut session = Session::new();
        open_read(&mut session, file).unwrap();
        let own = session.doc().unwrap().own_file().unwrap();
        assert_eq!(own.path(), path);
        assert_eq!(own.changed(), changed);
    }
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
    read_file_for_template(name, FileSource::Borrowed(bytes), path, prefs)
}

/// [`read_for_template`] of a file the caller shares, read without a copy of the whole file as
/// [`read_shared_for_open`] reads it.
pub fn read_shared_for_template(name: &str, bytes: &Arc<Vec<u8>>, path: Option<&str>, prefs: &TemplatePrefs) -> Result<ReadFile> {
    read_file_for_template(name, FileSource::Shared(bytes), path, prefs)
}

/// [`read_for_template`] of a file that its caller read or left on disk, as [`read_input_for_open`]
/// takes it.
pub fn read_input_for_template(name: &str, input: FileInput, path: Option<&str>, prefs: &TemplatePrefs) -> Result<ReadFile> {
    input.read(|input| read_file_for_template(name, input, path, prefs))
}

/// [`read_for_template`] of `input`.
fn read_file_for_template(name: &str, input: FileSource<'_>, path: Option<&str>, prefs: &TemplatePrefs) -> Result<ReadFile> {
    let TemplatePrefs { standard_svg_sizing, update_links, low_res_proxy_eps, load_document_fonts } = *prefs;
    let svg_sizing = if standard_svg_sizing { vectorcraft_svg::ImportSizing::Standard } else { vectorcraft_svg::ImportSizing::Legacy };
    let opts = LoadOptions { svg_sizing, load_document_fonts, path: path.map(str::to_string), ..Default::default() };
    let mut compact = None;
    let input = compacted_source(name, input, &mut compact)?;
    let loaded = load_to_open(name, input, &opts)?;
    if loaded.preview_only {
        return Err(err(
            "only this Affinity file's embedded preview could be read: use File › Open to see it with its warning, or export SVG or PDF from Affinity first",
        ));
    }
    let rest = Rest { update_links, low_res_proxy_eps, color_mode: None };
    let source = InkFile::of(name, input, &loaded, rest)?;
    let mut file = ReadFile {
        loaded,
        as_template: true,
        editable_alternative: None,
        opts,
        path: path.map(str::to_string),
        own_file: None,
        source_file: None,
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
        first: None,
        before: None,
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

    /// Does the document it opens as have the file it was read from as its own ([`crate::DocState::path`])?
    pub fn keeps_its_file(&self) -> bool {
        self.path.is_some() && !self.as_template && self.loaded.saves_back(&self.opts)
    }

    /// Whether this open can offer editable layers alongside its PDF fallback.
    pub fn has_editable_alternative(&self) -> bool {
        self.editable_alternative.is_some()
    }

    /// Select the source before asking about its color profile or finishing the read. A confirmed
    /// editable import reads the captured bytes under the caller's open scope. A later change of the color
    /// settings decodes the chosen layers again, not the PDF fallback ([`Self::decode_again`]).
    pub fn choose_editable_layers(&mut self, editable: bool) -> Result<()> {
        if let Some(snapshot) = self.editable_alternative.take()
            && editable
        {
            let opts = LoadOptions { trust_editing_data: true, color_mode: None, ..self.opts.clone() };
            let input = FileSource::Shared(&snapshot.bytes);
            let alternative = load_to_open(&snapshot.name, input, &opts)?;
            if !alternative.editing_data {
                return Err(err("couldn't open the file from its editable layers"));
            }
            self.source = match self.rest {
                Some(rest) => InkFile::of(&snapshot.name, input, &alternative, rest)?,
                None => None,
            };
            self.opts.trust_editing_data = true;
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
    /// file whose inks became RGB as it was decoded ([`InkFile`]) is left to decode again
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
            || self.taken.as_ref().is_some_and(|taken| taken.changed(&vectorcraft_color::cms::working_settings(), &self.loaded.shapes).is_some())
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
        self.read_links_again()?;
        self.finish_left()?;
        if self.keep_first_read() {
            self.apply_answer()?;
            self.finish_left()?;
        }
        self.take_images_again()?;
        if self.type_left {
            self.finish_type()?;
        } else {
            self.redraw_dimensions_again()?;
        }
        vectorcraft_doc::cancel::check()?;
        self.before = None;
        Ok(())
    }

    /// The color settings the inks of the file ([`InkFile`]) go through now, when it was
    /// decoded through others that give them other colors, and whether they hold the profile an answer
    /// assigned ([`ink_settings`]). The previews of linked pages follow the RGB profile and the rendering
    /// intent too ([`page_settings`]).
    fn inks_changed(&self) -> Option<(std::sync::Arc<vectorcraft_color::cms::Cms>, bool)> {
        let source = self.source.as_ref()?;
        if self.opts.link_pages {
            let (through, assigned) = page_settings(&self.loaded.doc);
            let alike = source.inks.settings().is_some_and(|was| crate::cmd::place::document::previews_alike(was, &through));
            return (!alike).then_some((through, assigned));
        }
        let (through, assigned) = ink_settings(&self.loaded.doc);
        source.inks.changed(&through).then_some((through, assigned))
    }

    /// Decode a file whose inks became RGB ([`InkFile`]) again when the color settings they went through
    /// changed, and leave the rest to do as after the first time. Policies and an answer that were
    /// applied to it ([`Self::apply_answer`]) are applied again, the answer to the question it was given
    /// to. A cancel, an error, leaves the file as it was. When the file can't be decoded again, such as
    /// for lack of memory, or the profile its answer assigned is no longer loaded, before the decoding or
    /// after it, the file keeps the colors it was decoded in, with a note ([`OLD_INK_COLORS`]). So does
    /// a file whose layers were read and now can't be, only its merged image or its PDF part: it keeps its layers. So do
    /// linked pages whose previews can't be drawn again.
    /// The file as it was first read is kept until the linked files are read ([`Self::keep_first_read`]).
    fn decode_again(&mut self) -> Result<()> {
        let (Some((through, assigned)), Some(source)) = (self.inks_changed(), self.source.as_ref()) else { return Ok(()) };
        let opts = LoadOptions { color_mode: None, ..self.opts.clone() };
        let file = source.file.as_ref().filter(|_| assigned);
        // A template is never read as text, and the `text` options are for plain text, which has no inks.
        let decode = |file: &FileInput| {
            let file = match file {
                FileInput::Bytes(bytes) => FileSource::Shared(bytes),
                FileInput::File(file) => FileSource::File(file),
            };
            if opts.link_pages {
                let read = || linked_pages(&source.name, FileBytes::whole(file)?, self.path.as_deref(), &opts, &through, source.stamp);
                FontWait::current().waiting().run(read)
            } else if self.as_template {
                load_through(&source.name, file, &opts, Some(&through), None)
            } else {
                text_or_load(&source.name, file, &Value::Null, &opts, &through)
            }
        };
        let loaded = file
            .and_then(|file| decode(file).ok())
            .filter(|again| again.has_layers_of(&self.loaded))
            .filter(|again| !(opts.link_pages && lost_previews(&self.loaded.doc, &again.doc)));
        let rest = source.rest;
        #[cfg(test)]
        if let Some(run) = AFTER_DECODE_AGAIN.take() {
            run();
        }
        vectorcraft_doc::cancel::check()?;
        let Some(loaded) = loaded else {
            self.keep_old_inks();
            return Ok(());
        };
        let inks = loaded.inks.clone();
        let before = FirstRead {
            loaded: std::mem::replace(&mut self.loaded, loaded),
            links: std::mem::take(&mut self.links),
            policy_changed: std::mem::take(&mut self.policy_changed),
            rest: self.rest.replace(rest),
            left: self.left.take(),
            type_left: std::mem::take(&mut self.type_left),
            document_fonts: self.document_fonts.take(),
            taken: self.taken.take(),
            tagged: self.tagged.take(),
            decoded: self.decoded.take(),
            linked: self.linked.take(),
        };
        if before.rest.is_none() && self.apply_answer().is_err() {
            self.put_back(before);
            vectorcraft_doc::cancel::check()?;
            self.keep_old_inks();
            return Ok(());
        }
        self.source = self.source.take().zip(inks).map(|(source, inks)| InkFile { inks, ..source });
        // The file as it was first read stays the one to keep when it is decoded a third time.
        self.first.get_or_insert_with(|| Box::new(before));
        Ok(())
    }

    /// Put the file back as it was `before` it was decoded again.
    fn put_back(&mut self, before: FirstRead) {
        let FirstRead { loaded, links, policy_changed, rest, left, type_left, document_fonts, taken, tagged, decoded, linked } = before;
        (self.loaded, self.links, self.policy_changed, self.rest, self.left) = (loaded, links, policy_changed, rest, left);
        (self.type_left, self.document_fonts) = (type_left, document_fonts);
        (self.taken, self.tagged, self.decoded, self.linked) = (taken, tagged, decoded, linked);
    }

    /// Don't decode the file again: note that its images keep the colors they were read with
    /// ([`OLD_INK_COLORS`]), also for each document the file can be put back to.
    fn keep_old_inks(&mut self) {
        self.source = None;
        let kept = [
            Some(&mut self.loaded.warnings),
            self.decoded.as_mut().map(|decoded| &mut decoded.warnings),
            self.tagged.as_mut().map(|tagged| &mut tagged.warnings),
            self.linked.as_mut().map(|linked| &mut linked.warnings),
        ];
        kept.into_iter().flatten().for_each(|warnings| warnings.push(OLD_INK_COLORS.to_owned()));
    }

    /// Once the linked files of a file that was decoded again are read: put it back as it was first read when
    /// it lost an image ([`lost_images`]), with a note ([`OLD_INK_COLORS`]) → whether it did. What
    /// was left to do then is left to do again.
    fn keep_first_read(&mut self) -> bool {
        let Some(first) = self.first.take().filter(|first| lost_images(&first.loaded.doc, &self.loaded.doc, self.path.as_deref())) else {
            return false;
        };
        self.put_back(*first);
        // Its linked files aren't read again, so the images they gave stay.
        self.linked = None;
        self.keep_old_inks();
        true
    }

    /// Read the linked files of a document again, from the document as it was before they were read, when
    /// the color settings that turned inks of theirs into RGB changed since. When a linked file is
    /// newly missing or replaced by a different file at another path, the document stays as it was, with a
    /// note ([`OLD_INK_COLORS`]). A cancel, an error, leaves it as it was and the files to read again.
    fn read_links_again(&mut self) -> Result<()> {
        let Some(linked) = self.linked.take_if(|linked| linked.changed(&self.loaded.doc)) else { return Ok(()) };
        let LinkedInks { inks, doc, warnings, svg_placeholders, left } = *linked;
        let (doc, warnings, svg_placeholders) = self.replace_document(doc, warnings, svg_placeholders);
        let links = std::mem::take(&mut self.links);
        let type_left = self.type_left;
        self.left = Some(left);
        let read = self.finish_left();
        if read.is_ok()
            && !lost_images(&doc, &self.loaded.doc, self.path.as_deref())
            && link_ids(&self.links.missing).is_subset(&link_ids(&links.missing))
        {
            return Ok(());
        }
        let (doc, warnings, svg_placeholders) = self.replace_document(doc, warnings, svg_placeholders);
        (self.links, self.type_left) = (links, type_left);
        match read {
            // Canceled: `finish_left` left the document as it was given.
            Err(_) => self.linked = self.left.take().map(|left| Box::new(LinkedInks { inks, doc, warnings, svg_placeholders, left })),
            Ok(()) => {
                self.linked = None;
                self.loaded.warnings.push(OLD_INK_COLORS.to_owned());
            }
        }
        read
    }

    /// Put `doc`, with its warnings and SVG placeholders, in the place of the document → what was there.
    fn replace_document(
        &mut self,
        doc: Document,
        warnings: Vec<String>,
        svg_placeholders: Vec<vectorcraft_svg::LinkPlaceholder>,
    ) -> (Document, Vec<String>, Vec<vectorcraft_svg::LinkPlaceholder>) {
        let loaded = &mut self.loaded;
        (
            std::mem::replace(&mut loaded.doc, doc),
            std::mem::replace(&mut loaded.warnings, warnings),
            std::mem::replace(&mut loaded.svg_placeholders, svg_placeholders),
        )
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
    /// for its answer is left as it is, and so is one whose work is canceled, which is an error. A linked
    /// file that is gone, or can't be read, since an earlier read keeps what it showed then
    /// ([`BeforePolicies::keep_links`]).
    fn finish_left(&mut self) -> Result<()> {
        let Some(left) = self.left.take() else { return Ok(()) };
        let base = crate::cmd::links::LinkBase::file(self.path.as_deref());
        let mut doc = self.loaded.doc.clone();
        let open = |policies: &ImagePolicies| policies.open(&mut doc, self.loaded.icc_left_out, &self.loaded.shapes, self.opts.grays);
        let taken = left.images.as_ref().map_or(Ok((vec![], false)), open);
        let (mut notes, changed) = match taken {
            Ok(taken) => taken,
            Err(e) => {
                self.left = Some(left);
                return Err(e);
            }
        };
        let first = self.before.as_deref().map(|before| &before.doc);
        let (mut links, mut inks) =
            vectorcraft_doc::cancel::quiet(|| resolve_links(&mut doc, base, left.update_links, left.low_res_proxy_eps, first));
        if let Err(e) = vectorcraft_doc::cancel::check() {
            self.left = Some(left);
            return Err(e.into());
        }
        let kept_notes = self.before.as_deref().map(|before| before.keep_links(&mut doc, &mut links, &mut inks)).unwrap_or_default();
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
        notes.retain(|note| keep_policy_note(note, &self.loaded.warnings));
        self.loaded.warnings.extend(notes.iter().cloned());
        let notes = [left.shown_notes, notes].concat();
        self.taken = left.images.map(|policies| Box::new(TakenImages { policies, doc: read, notes, policy_changed: self.policy_changed }));
        self.policy_changed |= changed;
        self.loaded.clear_resolved_link_warnings();
        if matches!(self.loaded.format.id, "dxf" | "dwg" | "freehand") {
            self.loaded.warnings.extend(super::dxfimport::missing_image_notes(&self.links.missing));
        }
        for note in kept_notes {
            if !self.loaded.warnings.iter().any(|w| w == note) {
                self.loaded.warnings.push(note.to_owned());
            }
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
        let Some(now) = taken.changed(&working, &self.loaded.shapes) else { return Ok(()) };
        let mut doc = taken.doc.clone();
        // The kept document shows its images as the CMYK policy it was read with says.
        doc.edit_nodes_where(|n| n.extras().embedded_profile, |n| n.extras_mut().embedded_profile = false);
        let mut notes = show_embedded_cmyk_profiles(&now, &mut doc);
        let (images, changed) = now.open(&mut doc, self.loaded.icc_left_out, &self.loaded.shapes, self.opts.grays)?;
        self.loaded.warnings.retain(|w| !taken.notes.contains(w));
        notes.extend(images);
        notes.retain(|note| keep_policy_note(note, &self.loaded.warnings));
        self.loaded.doc = doc;
        self.loaded.warnings.retain(|w| !notes.contains(w));
        self.loaded.warnings.extend(notes.iter().cloned());
        self.policy_changed = taken.policy_changed || changed;
        (taken.policies, taken.notes) = (now, notes);
        // The kept document's type is not laid out.
        self.type_left = true;
        Ok(())
    }

    /// Put a document tagged with a profile back as it was decoded, for [`Self::apply_answer`] to do
    /// the rest, when Color Settings changed since so that its policies can do otherwise with it. When its
    /// linked files were read, the document with their images is kept until they are read again
    /// ([`Self::finish_left`]).
    fn apply_policies_again(&mut self) {
        let Some(tagged) = self.tagged.take_if(|tagged| tagged.changed()) else { return };
        let TaggedDocument { doc, warnings, rest, .. } = *tagged;
        let was = std::mem::replace(&mut self.loaded.doc, doc);
        self.loaded.warnings = warnings;
        if self.rest.is_none() && self.left.is_none() {
            self.linked = None;
            let links = std::mem::take(&mut self.links);
            self.before = Some(Box::new(BeforePolicies { doc: was, links }));
        }
        self.rest = Some(rest);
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
        let mut shown_notes = images.as_ref().map(|images| show_embedded_cmyk_profiles(images, &mut self.loaded.doc)).unwrap_or_default();
        shown_notes.retain(|note| keep_policy_note(note, &self.loaded.warnings));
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
/// their document: those of a file that opens, or of a placed, embedded or pasted one.
pub const OLD_INK_COLORS: &str =
    "the inks of the file's images couldn't be converted again for the document's color settings, so they keep the colors they were read with";

/// The note for linked files that are gone, or can't be read, when a document reads them a second time
/// before it opens.
pub const KEPT_LINKS: &str = "linked files couldn't be read again, so the document shows them as they were first read";

/// The note for the answer to use the CMYK profile of a file that opens as a CMYK document.
const KEPT_NOT_SHOWN: &str = "the CMYK profile the image embeds was kept, and its inks show through the working CMYK profile";

/// When `d`, read from a raster image file, opens as an RGB document and its images keep their CMYK
/// profiles by `policies` (File › Open and File › New from Template): its CMYK images set to show
/// their inks through the CMYK profile their file embeds
/// ([`vectorcraft_doc::NodeExtras::embedded_profile`]); their inks and profile stay as the file
/// has them, and the document is not assigned the profile. An image whose embedded profile can't
/// convert keeps showing its inks through the working CMYK profile, or the one the document is
/// assigned, with a note saying so → the notes, each once. Under other policies the images are left as
/// they are ([`ImagePolicies::open`] sets those it could not convert), and so are those of a document
/// that opens in CMYK mode, which shows every image's inks through its own profile, with a note when
/// the answer to the file's question keeps their profile.
fn show_embedded_cmyk_profiles(policies: &ImagePolicies, d: &mut Document) -> Vec<String> {
    if !policies.own_profiles() {
        let chosen = policies.keeps_cmyk_profiles() && policies.chosen(true);
        let kept = chosen && d.images.values().any(|blob| blob.cmyk_icc_profile().is_some());
        return if kept { vec![KEPT_NOT_SHOWN.to_owned()] } else { Vec::new() };
    }
    super::imagepolicy::show_opened_through_own_profile(d, |_, _| true)
}

/// The PDF `name` (`bytes`, read from `path`) opened with `linkPages`: its pages as placed documents
/// linked to them ([`super::pdfimport::linked_pages`]), named after the file. The pages are read with
/// the color settings `through`, whatever profiles the document in front is assigned. A link keeps its
/// time only where the file still has the `stamp` it was read with.
fn linked_pages(
    name: &str,
    input: FileBytes<'_>,
    path: Option<&str>,
    opts: &LoadOptions,
    through: &Arc<Cms>,
    stamp: Option<crate::SourceStamp>,
) -> Result<Loaded> {
    use vectorcraft_color::cms;
    let (mut doc, warnings) = cms::with_active(Arc::clone(through), || super::pdfimport::linked_pages(name, input, path, opts))?;
    // Before the linked files are looked for, which reports or updates a changed one.
    crate::cmd::links::keep_page_times_read(&mut doc, stamp);
    doc.title = file_name(name);
    let format = detect(name, input.bytes()).ok_or_else(|| err(format!("can't open `{}`: not a PDF", file_name(name))))?;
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
        shapes: ShapeColors::default(),
        // The previews of the pages are drawn through these settings.
        inks: Some(InkSource::through(Arc::clone(through))),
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
    // Font choices that differ from Preferences give another document than File › Open does.
    let as_file_open = !file.as_template
        && !file.loaded.is_template()
        && file.opts.embedded_fonts == s.prefs.pdf_import_embedded_fonts
        && file.opts.load_document_fonts == s.prefs.load_document_fonts;
    // Import options leave no source file: the document may hold only a part of the file.
    let links_format = (file.as_template || file.source_file.is_some()).then_some(file.loaded.format.id);
    let source_file = file.source_file.take().filter(|_| as_file_open);
    let own_file = file.own_file.take();
    let mut r = open_loaded(s, file.loaded, file.links, file.path, &file.opts, file.as_template, file.policy_changed)?;
    let st = s.doc_mut()?;
    // A file that changed during the read already has a version that records the change.
    st.own_file.note_read(st.path.as_deref().and_then(|path| own_file.or_else(|| super::OwnFile::now(path))));
    st.links_format = links_format;
    // A document that Save writes back to its file has that file as its own.
    if st.path.is_none() {
        st.source_file = source_file;
    }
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
    let reads_lines = use_fonts && matches!(loaded.format.id, "cdr" | "cdt");
    let line_heights = if reads_lines { line_heights(&loaded.doc) } else { Default::default() };
    let fonts = use_fonts.then(|| crate::cmd::documentfonts::load(&loaded.doc, path)).flatten();
    vectorcraft_doc::cancel::check()?;
    let fonts_loaded = fonts.as_ref().is_some_and(|(held, _, _)| held.is_some());
    if fonts_loaded {
        db.refresh_unavailable_notes(&mut loaded.warnings, &loaded.doc);
        if loaded.format.id == "freehand" {
            seat_shapes(&mut loaded.doc);
        }
        fit_leading(&mut loaded.doc, line_heights);
    }
    redraw_dimensions(&mut loaded.doc);
    let mut notes = Session::refresh_text_bounds_after_font_load(&mut loaded.doc, fonts_loaded);
    // In the fonts the document opens with, and the frames as it ends up with them.
    notes.extend(crate::cmd::typecmd::hidden_text_warning(&loaded.doc, loaded.doc.layers.iter().map(|l| &**l), true));
    loaded.doc.text_shown.clear();
    add_type_notes(&mut loaded.warnings, notes);
    Ok(fonts)
}

/// Put the shapes in the lines of text of `doc`, a FreeHand drawing just read, back on the baseline
/// after its fonts were loaded.
fn seat_shapes(doc: &mut Document) {
    let trees = crate::session::text_trees_mut(doc);
    crate::session::each_text_in_trees(trees, &mut |text| text.runs.iter().any(|run| run.inline.is_some()), &mut |text| {
        text.runs.iter_mut().for_each(super::seat_shape);
    });
}

/// The family and style name of a font.
type FontName = (String, String);

/// The font of `run`, when the run has a leading of its own.
fn font_with_leading(run: &TextRun) -> Option<FontName> {
    run.style.leading.map(|_| (run.style.font_family.clone(), run.style.font_style.clone()))
}

/// The line heights, as fractions of the size, of the fonts of the type in `doc` with a leading of its
/// own, in the fonts available now. A `.cdr` drawing gives its leading in line heights.
fn line_heights(doc: &Document) -> HashMap<FontName, f64> {
    let mut heights = HashMap::new();
    for tree in crate::session::text_trees(doc) {
        // Picks nothing, so that every type object is looked at.
        crate::session::has_text_where(tree, &mut |text| {
            for run in &text.runs {
                if let Some(font) = font_with_leading(run) {
                    heights.entry(font).or_insert_with(|| super::cdr::line_height(&run.style));
                }
            }
            false
        });
    }
    heights
}

/// Fit the leading of the type in `doc` to its fonts after some were loaded: `before` holds the
/// line heights the leading was made with.
fn fit_leading(doc: &mut Document, before: HashMap<FontName, f64>) {
    let ratios: HashMap<FontName, f64> = before
        .into_iter()
        .filter_map(|(font, before)| {
            let style = CharStyle { font_family: font.0.clone(), font_style: font.1.clone(), ..CharStyle::default() };
            let ratio = super::cdr::line_height(&style) / before;
            (ratio != 1.0).then_some((font, ratio))
        })
        .collect();
    if ratios.is_empty() {
        return;
    }
    let ratio_of = |run: &TextRun| ratios.get(&font_with_leading(run)?).copied();
    let trees = crate::session::text_trees_mut(doc);
    crate::session::each_text_in_trees(trees, &mut |text| text.runs.iter().any(|run| ratio_of(run).is_some()), &mut |text| {
        for run in &mut text.runs {
            if let (Some(ratio), Some(leading)) = (ratio_of(run), &mut run.style.leading) {
                *leading *= ratio;
            }
        }
        text.keep_type_values_in_range();
    });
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
    let (links, _) = resolve_links(&mut loaded.doc, base, s.prefs.update_links == "automatically", s.prefs.low_res_proxy_eps, None);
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
    let template = as_template || loaded.is_template();
    let saves_back = path.is_some() && !as_template && loaded.saves_back(opts);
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
    // The linked files are whole: what is said of them is no loss of this file's content.
    warnings.extend(links.warnings.iter().cloned());
    // A template opens as a new untitled document.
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
    let read_from = path.clone();
    let path = path.filter(|_| saves_back);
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
    let image_id = format.raster.then(|| single_image_id(&opened.doc)).flatten();
    s.note_plugin_event(vectorcraft_plugins::Event::DocumentOpened, uid);
    let mut reply = super::merge(
        json!({ "index": index, "title": title, "fileInfoTitle": file_info_title, "format": format.id, "warnings": warnings, "restored": restored }),
        links.to_json(),
    );
    if let Some(id) = image_id {
        reply["imageId"] = json!(id.0);
    }
    Ok(reply)
}

/// The sole image object id of a document opened from a raster picture (including one wrapped in
/// its file's clipping group), so callers can pass it directly to `image.info`, `imageTrace.make`
/// and similar commands without selecting it or inspecting the document first.
fn single_image_id(doc: &Document) -> Option<NodeId> {
    let [layer] = doc.layers.as_slice() else { return None };
    let [top] = layer.children()?.as_slice() else { return None };
    match &top.kind {
        NodeKind::Image(_) => Some(top.id),
        NodeKind::Group { children, clip: true } => {
            let mut images = children.iter().filter(|n| matches!(n.kind, NodeKind::Image(_)));
            let img = images.next()?;
            images.next().is_none().then_some(img.id)
        }
        _ => None,
    }
}

/// A file named by a command's params: `{path}` (read from disk) or `{name, dataBase64}`.
pub(crate) struct Source<'a> {
    /// The path, or the given name (default "Untitled"): for the extension and the title.
    pub name: &'a str,
    pub bytes: Vec<u8>,
    pub path: Option<&'a str>,
}

/// The file `p` names for command `cmd` (see [`Source`]). A `path`, `name` or `dataBase64` that is
/// neither a string nor null is an error.
pub(crate) fn source<'a>(p: &'a Value, cmd: &str) -> Result<Source<'a>> {
    let text = |key: &str| super::super::text_or_null(p, key, cmd);
    let given_name = text("name")?;
    match (text("path")?, text("dataBase64")?) {
        (Some(path), _) => Ok(Source { name: path, bytes: read_file(path)?, path: Some(path) }),
        (None, Some(b64)) => {
            let bytes = vectorcraft_format::base64_decode(b64).ok_or_else(|| bad(cmd, "bad base64"))?;
            Ok(Source { name: given_name.unwrap_or("Untitled"), bytes, path: None })
        }
        _ => Err(bad(cmd, "give path, or name and dataBase64")),
    }
}

pub(super) fn open(s: &mut Session, p: &Value) -> Result<Value> {
    let given_path = str_param(p, "path");
    let stamp = given_path.and_then(source_stamp);
    // A file only an importer plug-in reads is read up to the importer's input limit.
    let (name, input) = match given_path {
        Some(path) => {
            let read = reader::input_to_open(path, p, || super::importer::read_path(path, p));
            (path, read.map_err(|e| super::naming_kept_copies(Some(path), e))?)
        }
        None => {
            super::importer::check_data(p)?;
            let src = source(p, "document.open")?;
            (src.name, src.bytes.into())
        }
    };
    let given = |keys: &[&str]| keys.iter().any(|k| p.get(*k).is_some_and(|v| !v.is_null()));
    let (options, aliases) = (given(&["page", "cropTo"]), given(&["pages", "crop"]));
    let cad_options = given(&["dxf"]);
    if crate::file_access::in_script_command() && (options || aliases || cad_options) {
        // PDF and CAD open options are for the built-in readers. `linkPages` uses the
        // built-in reader before any importer.
        let link_pages = p.get("linkPages").and_then(Value::as_bool) == Some(true);
        let head = input.head();
        let built_in = link_pages || super::importer::pick(name, head, p)?.is_none();
        let format = detect(name, head).map(|f| f.id);
        let pdf = built_in && (!options || (matches!(format, Some("pdf" | "ai" | "ait")) && !vectorcraft_pdf::is_postscript(head)));
        if (options || aliases) && !pdf {
            return Err(bad("document.open", "PDF open options require a PDF file"));
        }
        if cad_options && (!built_in || !matches!(format, Some("dxf" | "dwg" | "dwt"))) {
            return Err(bad("document.open", "AutoCAD open options require a DXF or DWG file"));
        }
    }
    // A relative path is the file in the working directory: its folder is where relative links
    // are found (a bare file name has no folder of its own).
    let path = given_path.map(super::absolute_path);
    let from = ReadFrom { path: path.clone(), stamp };
    let file = input.read(|input| read_with_prefs(s, path.as_deref().unwrap_or(name), input, from, p))?;
    open_read(s, file)
}

pub(super) fn new_from_template(s: &mut Session, p: &Value) -> Result<Value> {
    let given_path = str_param(p, "path");
    let (name, input) = match given_path {
        // A template opens without options, whatever `p` holds.
        Some(path) => (path, reader::input(path, &Value::Null, || super::read_document_file(path))?),
        None => {
            if let Some(data) = str_param(p, "dataBase64") {
                let name = crate::cmd::text_or_null(p, "name", "file.newFromTemplate")?.unwrap_or("Untitled");
                super::check_document_data(name, data, super::freehand_input_limit())?;
            }
            let src = source(p, "file.newFromTemplate")?;
            (src.name, src.bytes.into())
        }
    };
    let path = given_path.map(super::absolute_path);
    let file = read_input_for_template(path.as_deref().unwrap_or(name), input, path.as_deref(), &TemplatePrefs::of(&s.prefs))?;
    open_read(s, file)
}

/// Reads a PSD or PSB file: its layers ([`layered_doc`]) or its merged image, and its slices.
pub(super) fn read_psd(source: FileSource<'_>, reading: &Reading<'_>) -> Result<reader::Read> {
    let (file, title) = (PsdSource::from(source), file_name(reading.name));
    let read = if reading.options.layers {
        layered_doc(&title, &file, reading)
    } else {
        psd_image(&file).and_then(|mut img| {
            reading.icc_left_out.set(img.icc_left_out);
            let note = img.note.take();
            Ok(reader::Read::of(image_doc(&title, img)?, note.into_iter().collect()))
        })
    };
    // What was read before the file couldn't be read any further is incomplete.
    file.check()?;
    let mut read = read?;
    // The slices become user slices over the canvas (`importSlices`, default on), whether the layers
    // or the merged image came in.
    if reading.options.import_slices
        && let Some(canvas) = read.doc.artboards.first().map(|a| a.rect)
    {
        let (slices, notes) = super::psd_slices(&file, canvas)?;
        for (rect, options) in slices {
            crate::cmd::slices::add_slice(&mut read.doc, rect, options);
        }
        read.warnings.extend(notes);
    }
    reading.stores_rgb.set(Some(psdread::untagged_rgb(&file)));
    Ok(read)
}

/// The layers of a PSD or PSB file as layers (`layers` on in the options), or its merged image when it
/// has none or they can't be read ([`Reading::layers_unread`]), and the warnings. A `layerComp` the
/// file doesn't list is an error.
fn layered_doc(name: &str, file: &PsdSource<'_>, reading: &Reading<'_>) -> Result<reader::Read> {
    let opts = reading.options;
    let comp = super::psd_chosen_comp(file, opts.layer_comp.as_ref())
        .map_err(|e| super::psd_comp_cancelled(&e).unwrap_or_else(|| bad("document.open", e)))?;
    let mut notes = Vec::new();
    let mut merged_error = None;
    if comp.is_none() {
        let has_layers = || -> Result<bool> {
            let has_layers = super::psd_info(file).is_ok_and(|info| info.layers > 0);
            file.check()?;
            Ok(has_layers)
        };
        match psd_spot_image(file, &vectorcraft_color::cms::active()) {
            Ok(Some(mut img)) => {
                if has_layers()? {
                    notes.push(PSD_KEEP_SPOTS.into());
                }
                notes.extend(img.note.take());
                return Ok(reader::Read::of(image_doc(name, img)?, notes));
            }
            Ok(None) => {}
            Err(error) => {
                vectorcraft_doc::cancel::check()?;
                file.check()?;
                notes.push(error.note());
                if matches!(error, SpotError::Damaged(_)) {
                    let layered = has_layers()?;
                    let merged = if layered { psd_composite_before_layers(file) } else { psd_composite(file) };
                    vectorcraft_doc::cancel::check()?;
                    file.check()?;
                    match merged {
                        Ok(mut img) => {
                            if layered {
                                notes.push(PSD_MERGED_AFTER_SPOT_DAMAGE.into());
                            }
                            notes.extend(img.note.take());
                            return Ok(reader::Read::of(image_doc(name, img)?, notes));
                        }
                        Err(e) => merged_error = Some(e),
                    }
                }
            }
        }
    }
    let layers = super::psdlayers::import_active(file, opts.hidden_layers, comp.as_ref());
    // A canceled read, or a file that can't be read any further, isn't layers that can't be read.
    vectorcraft_doc::cancel::check()?;
    file.check()?;
    match layers {
        Ok(Some(super::psdlayers::Layers { doc, warnings, shapes })) => {
            if comp.is_some() {
                notes.extend(psd_comp_spot_note(file));
            }
            if let Some(e) = merged_error {
                notes.push(format!("the merged image can't be read ({e}): the file opened as its layers"));
            }
            notes.extend(warnings);
            if psdread::merged_cut_short(file)? {
                notes.push(psdread::MERGED_CUT_SHORT.into());
            }
            return Ok(reader::Read { shapes, ..reader::Read::of(doc, notes) });
        }
        // The merged image shows the layers as the file stores them, not as the comp does.
        Ok(None) if comp.is_some() => return Err(bad("document.open", "no layers for the layer comp")),
        Ok(None) => {}
        Err(e) if comp.is_some() => return Err(bad("document.open", format!("the layers can't be read ({e}), so the layer comp can't be applied"))),
        Err(e) => {
            reading.layers_unread.set(true);
            notes.push(format!("{PSD_LAYERS_UNREAD} ({e}): the file opened as its merged image"));
        }
    }
    let mut img = psd_composite(file)?;
    notes.extend(img.note.take());
    Ok(reader::Read::of(image_doc(name, img)?, notes))
}

fn is_loss(note: &str) -> bool {
    matches!(note, PSD_KEEP_SPOTS | PSD_MERGED_AFTER_SPOT_DAMAGE)
        || note.starts_with(PSD_LAYERS_UNREAD)
        || note.starts_with(PSD_SPOTS_LEFT_OUT)
        || note.starts_with(PSD_CLIP_LEFT_OUT)
        || note == psdread::PSD_UNKNOWN_CHANNELS
        || note == psdread::MULTICHANNEL_NOTE
        || vectorcraft_import::load::is_loss(note)
        || vectorcraft_pdf::is_loss(note)
        || vectorcraft_eps::is_loss(note)
        || vectorcraft_doc::lost::is_note(note)
}

/// [`is_loss`] for a note of a file of format `format`. EPS now has an ordinary Save path: its
/// preview, partial-program and damaged-editing fallbacks must ask before overwriting the richer
/// source they could not fully read, and so must those of a `.ai` file. Every warning of a `.cdr`
/// drawing or a `.cmx` file names content the import left out or changed. SVG, CAD and metafile
/// import tell which of their warnings do. Art of a PDF or `.ai` file nested too deep was merged or
/// left out.
pub(super) fn is_loss_of(format: &str, note: &str) -> bool {
    let program_cut = || {
        matches!(note, EDITING_DAMAGED | EDITING_STALE)
            || note.starts_with("this file's PostScript couldn't be read")
            || note.starts_with("the file was read up to an error")
    };
    let too_deep = || note == vectorcraft_doc::depth::merged_note() || note == vectorcraft_doc::depth::symbols_note();
    is_loss(note)
        || match format {
            "cdr" | "cdt" | "cmx" => true,
            "psd" | "psb" => super::psdlayers::is_loss(note),
            "pdf" => too_deep(),
            "ai" | "ait" => too_deep() || program_cut(),
            "eps" => program_cut(),
            "svg" | "svgz" => {
                matches!(note, EDITING_DAMAGED | EDITING_STALE) || note.starts_with(VARIABLE_DATA_UNREAD) || vectorcraft_svg::is_loss(note)
            }
            "dxf" | "dwg" | "hpgl" => vectorcraft_cad::is_loss(note),
            "emf" | "wmf" | "pict" => vectorcraft_metafile::is_loss(note),
            _ => false,
        }
}

/// Writing the file `target` for document `st`: not over a file `st` was read from when reading
/// it left something out (hidden text, art or layers), unless `p` has `acknowledgeLoss: true`.
/// Another name keeps the original file, with all it has.
pub(crate) fn check_not_lossy_overwrite(st: &crate::DocState, target: &str, p: &Value, cmd: &str) -> Result<()> {
    lossy_source(st, p).map_or(Ok(()), |source| check_losses_kept(&source, [target], cmd))
}

/// The refusal to write `target`, a file the document was read from, when reading it left out `losses`.
fn lossy_overwrite(target: &str, losses: &[String], cmd: &str) -> EngineError {
    match listed_losses(losses) {
        (what, 0) => bad(
            cmd,
            format!(
                "{target} is the file this document was read from, and reading it left things out ({what}): writing over it would lose them for good. Write another file instead, or pass acknowledgeLoss: true to replace it anyway"
            ),
        ),
        (what, n) => bad(
            cmd,
            format!(
                "{target} is the file this document was read from, and reading it left things out ({what}; {n} more): writing over it would lose them for good. Write another file instead, or pass acknowledgeLoss: true to replace it anyway"
            ),
        ),
    }
}

/// The document's own file ([`LossySource::check_drawing`]) and any source losses that still need
/// acknowledgment under `p` ([`overwrite_losses`]).
pub fn lossy_source(st: &crate::DocState, p: &Value) -> Option<LossySource> {
    // test-lint: allow ignored-type the command checked it with `check_acknowledge_loss`
    LossySource::of(st, p, bool_or(p, "acknowledgeLoss", false))
}

/// What writing the file `target` would lose for good, for a [`lossy_source`] taken earlier: the
/// losses of `target` when it is one of its files or lies in a folder that is one of them. Checks a
/// write after the document may have closed.
pub fn source_overwrite_losses<'a>(source: &'a LossySource, target: &str) -> Option<&'a [String]> {
    source.losses(target)
}

/// None of the files `targets` (every file an export writes, before any is written) is one of the
/// `source` files that reading left something out of ([`lossy_source`]), or replaces the document's
/// own file with another format ([`check_drawing_kept`]).
pub(crate) fn check_files_not_lossy_overwrite<'a>(source: &LossySource, targets: impl IntoIterator<Item = &'a str>, cmd: &str) -> Result<()> {
    targets.into_iter().try_for_each(|target| {
        check_losses_kept(source, [target], cmd)?;
        check_drawing_kept(source, [target], cmd)
    })
}

/// The part of [`check_files_not_lossy_overwrite`] about the files that reading left something out of.
pub(super) fn check_losses_kept<'a>(source: &LossySource, targets: impl IntoIterator<Item = &'a str>, cmd: &str) -> Result<()> {
    match targets.into_iter().find_map(|t| Some((t, source.losses(t)?))) {
        Some((target, losses)) => Err(lossy_overwrite(target, losses, cmd)),
        None => Ok(()),
    }
}

/// None of the files `targets` is a link to the document's own file under a name of another format
/// ([`LossySource::check_drawing`]). A target the file access in force does not let the command write
/// gets that refusal.
pub(super) fn check_drawing_kept<'a>(source: &LossySource, targets: impl IntoIterator<Item = &'a str>, cmd: &str) -> Result<()> {
    targets.into_iter().try_for_each(|target| {
        let Err(refusal) = source.check_drawing(target) else { return Ok(()) };
        #[cfg(not(target_arch = "wasm32"))]
        super::may_write(target)?;
        Err(bad(cmd, refusal))
    })
}

/// What writing the file `target` for document `st` would lose for good: the notes of what reading
/// it left out when `target` is a file `st` was read from, or lies in a folder it was read from,
/// unless `p` has `acknowledgeLoss: true` or a list with that file. The UI asks before such a write
/// and repeats it with `acknowledgeLoss` ([`check_not_lossy_overwrite`]).
pub fn overwrite_losses<'a>(st: &'a crate::DocState, target: &str, p: &Value) -> Option<&'a [String]> {
    if bool_or(p, "acknowledgeLoss", false) { None } else { document_losses(st, target, p) }
}

/// Up to three of `losses`, quoted, and how many more, as one English text.
pub fn losses_summary(losses: &[String]) -> String {
    match listed_losses(losses) {
        (what, 0) => what,
        (what, more) => format!("{what}; {more} more"),
    }
}

/// Up to three of `losses`, quoted, and how many more there are, for a message that has a wording for each case.
pub(crate) fn listed_losses(losses: &[String]) -> (String, usize) {
    const NAMED: usize = 3;
    let what = losses.iter().take(NAMED).map(|n| format!("“{n}”")).collect::<Vec<_>>().join("; ");
    (what, losses.len().saturating_sub(NAMED))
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

/// Do `a` and `b` name one file (spelled differently, or through a symbolic or hard link)? When one
/// of them does not lead to a file that is there, they do only if their text is the same.
pub fn same_file(a: &str, b: &str) -> bool {
    ResolvedFile::new(a).is(b)
}

/// A path resolved once so that several others can be compared with it as [`same_file`] does.
pub(super) struct ResolvedFile<'a> {
    path: &'a str,
    /// Its real path, when the file is there.
    real: Option<std::path::PathBuf>,
}

impl<'a> ResolvedFile<'a> {
    pub(super) fn new(path: &'a str) -> Self {
        Self { path, real: real_file(path.as_ref()) }
    }

    /// Its real path, when the file is there.
    pub(super) fn real(&self) -> Option<&std::path::Path> {
        self.real.as_deref()
    }

    /// Is `other` the same file?
    pub(super) fn is(&self, other: &str) -> bool {
        match (&self.real, real_file(other.as_ref())) {
            (Some(a), Some(b)) => *a == b || same_identity(a, &b),
            _ => self.path == other,
        }
    }

    /// Does it lie in the folder `folder`, or can it be another name (a hard link) of a file there? A
    /// UFO font is read from a folder.
    pub(super) fn is_inside(&self, folder: &str) -> bool {
        let Some((real, folder)) = self.real().zip(real_file(folder.as_ref())) else { return false };
        if real == folder {
            return false;
        }
        real.starts_with(&folder) || file_identity(real).is_some_and(|(id, names)| names > 1 && folder_has_file(&folder, id) != Some(false))
    }

    /// Is `other` still a canonical name for this file?
    pub(super) fn is_canonical(&self, other: &str) -> bool {
        let other = std::path::Path::new(other);
        self.real().is_some_and(|real| real_file(other).as_deref() == Some(other) && (real == other || same_identity(real, other)))
    }
}

/// A file as a save left it, so that a later comparison doesn't take another file that has come to
/// its path since for it.
#[derive(Clone, Debug)]
pub(super) struct WrittenFile {
    /// Its real path, or the path it was written to when that can't be found.
    path: String,
    id: Option<(u64, u64)>,
}

impl WrittenFile {
    /// The file just written to `path`.
    pub(super) fn new(path: &str) -> Self {
        let real = real_file(path.as_ref());
        let id = real.as_deref().and_then(file_id);
        let path = real.as_deref().and_then(std::path::Path::to_str).unwrap_or(path).to_string();
        Self { path, id }
    }

    /// Its path, unless another file is there now.
    pub(super) fn unreplaced(&self) -> Option<&str> {
        let now = self.id.and_then(|_| file_id(self.path.as_ref()));
        (now.is_none() || now == self.id).then_some(self.path.as_str())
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
    /// replaced them since at the same paths, or lies in a folder that is one of them, also by
    /// another name as far as the folder can be listed.
    pub(crate) fn contains(&self, path: &std::path::Path) -> bool {
        let Some(path) = real_file(path) else { return false };
        if path.ancestors().any(|at| self.paths.contains(at)) {
            return true;
        }
        let Some((id, names)) = file_identity(&path) else { return false };
        // Only a file with several names can be one of them by another name.
        self.ids.contains(&id) || (names > 1 && self.paths.iter().any(|p| file_id(p) == Some(id) || folder_has_file(p, id) == Some(true)))
    }
}

/// The most files and folders [`folder_has_file`] looks at.
const MAX_FOLDER_ENTRIES: usize = 200_000;

/// Whether a file in the folder `folder`, at any depth, has the [`file_id`] `id`. `None` when it was
/// not found and a folder can't be listed or a file can't be compared (as outside the read roots), or
/// there are more than [`MAX_FOLDER_ENTRIES`]. Links to folders are not followed. No for a file.
fn folder_has_file(folder: &std::path::Path, id: (u64, u64)) -> Option<bool> {
    if !folder.is_dir() {
        return Some(false);
    }
    let mut folders = vec![folder.to_path_buf()];
    let mut seen = 0_usize;
    let mut whole = true;
    let readable = |path: &std::path::Path| path.to_str().is_some_and(|path| crate::file_access::check_read(path).is_ok());
    while let Some(folder) = folders.pop() {
        let Some(entries) = readable(&folder).then(|| std::fs::read_dir(&folder).ok()).flatten() else {
            whole = false;
            continue;
        };
        for entry in entries {
            seen += 1;
            if seen > MAX_FOLDER_ENTRIES {
                return None;
            }
            let Some((path, kind)) = entry.ok().and_then(|entry| Some((entry.path(), entry.file_type().ok()?))) else {
                whole = false;
                continue;
            };
            if kind.is_file() {
                match readable(&path).then(|| file_id(&path)).flatten() {
                    Some(found) if found == id => return Some(true),
                    Some(_) => {}
                    None => whole = false,
                }
            } else if kind.is_dir() {
                folders.push(path);
            }
        }
    }
    whole.then_some(false)
}

/// What the names of the file at `path` (hard links) have in common: its device and inode on Unix,
/// its volume serial number and file index on Windows, where it is opened for them with no read or
/// write access. None where the system gives none.
fn file_id(path: &std::path::Path) -> Option<(u64, u64)> {
    file_identity(path).map(|(id, _)| id)
}

/// The [`file_id`] of the file at `path` and how many names it has.
pub(super) fn file_identity(path: &std::path::Path) -> Option<((u64, u64), u64)> {
    identity(path, true)
}

/// The identity of the entry at `path`, without following a symbolic link there.
pub(super) fn entry_identity(path: &std::path::Path) -> Option<(u64, u64)> {
    identity(path, false).map(|(id, _)| id)
}

fn identity(path: &std::path::Path, follow_links: bool) -> Option<((u64, u64), u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = if follow_links { std::fs::metadata(path) } else { std::fs::symlink_metadata(path) }.ok()?;
        Some(((meta.dev(), meta.ino()), meta.nlink()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        let mut options = std::fs::OpenOptions::new();
        options.access_mode(0);
        if !follow_links {
            options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
        }
        let file = options.open(path).ok()?;
        let info = winapi_util::file::information(&file).ok()?;
        Some(((info.volume_serial_number(), info.file_index()), info.number_of_links()))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, follow_links);
        None
    }
}

/// Are the existing files `a` and `b` one file under two names (hard links)?
fn same_identity(a: &std::path::Path, b: &std::path::Path) -> bool {
    matches!((file_id(a), file_id(b)), (Some(a), Some(b)) if a == b)
}

/// The names in the folder `folder` (with its last separator; empty for the working folder) that lead to the
/// file `file`, each after `folder`: hard links and symbolic links. Empty when no file is there or the folder
/// can't be listed. Automation may write to a folder that it may not read, so the names are only for the comparison
/// of the files that a command writes there: they do not go into a reply.
pub(super) fn links_in(folder: &str, file: &str) -> Vec<String> {
    let Some((id, names)) = file_identity(file.as_ref()) else { return Vec::new() };
    let Ok(entries) = std::fs::read_dir(if folder.is_empty() { "." } else { folder }) else { return Vec::new() };
    let leads_to_it = |entry: &std::fs::DirEntry| {
        // Only a file with several names has one here that is no symbolic link.
        entry.file_type().is_ok_and(|kind| kind.is_symlink() || names > 1 && kind.is_file()) && file_id(&entry.path()) == Some(id)
    };
    entries.flatten().filter(leads_to_it).filter_map(|entry| Some(format!("{folder}{}", entry.file_name().to_str()?))).collect()
}

#[cfg(test)]
mod document_font_tests {
    use super::*;
    use vectorcraft_testkit::pdf::{PdfPage, pdf_with};

    /// Art nested too deep that a PDF or `.ai` import merged or left out counts as a loss. A note on art
    /// that came in whole doesn't.
    #[test]
    fn art_merged_or_left_out_for_its_depth_is_a_loss_of_a_pdf() {
        use vectorcraft_doc::depth::{merged_note, symbols_note};
        for format in ["pdf", "ai", "ait"] {
            assert!(is_loss_of(format, &merged_note()), "{format}");
            assert!(is_loss_of(format, &symbols_note()), "{format}");
            assert!(!is_loss_of(format, vectorcraft_pdf::OUTLINED_TEXT_NOTE), "{format}");
        }
    }

    #[test]
    fn shapes_in_the_text_of_layers_and_patterns_go_back_on_the_baseline() {
        use vectorcraft_freehand::synth::{ShapeDamage, shapes_in_text};

        fn shifts(doc: &mut Document, by: f64) -> Vec<f64> {
            let mut found = vec![];
            for tree in crate::session::text_trees_mut(doc) {
                crate::session::each_text_where(tree, &mut |_| true, &mut |text| {
                    for art in text.runs.iter_mut().filter_map(|run| run.inline.as_mut()) {
                        art.baseline_shift += by;
                        found.push(art.baseline_shift);
                    }
                });
            }
            found
        }
        let (mut doc, _) = super::super::freehand::import(&shapes_in_text(9, false, ShapeDamage::None)).unwrap();
        doc.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![doc.layers[0].clone()]));
        let right = shifts(&mut doc, 0.0);
        assert_eq!(right.len(), 4, "two in the layer and two in the pattern");
        shifts(&mut doc, 3.0);
        seat_shapes(&mut doc);
        assert_eq!(shifts(&mut doc, 0.0), right);
    }

    #[test]
    fn a_canceled_font_search_is_retried_without_reading_the_links_again() {
        use vectorcraft_doc::cancel::{CancelToken, scope};

        if !crate::tests::in_own_process("cmd::fileio::load::document_font_tests::a_canceled_font_search_is_retried_without_reading_the_links_again")
        {
            return;
        }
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

        if !crate::tests::in_own_process(
            "cmd::fileio::load::document_font_tests::a_composite_font_of_the_document_in_front_is_still_missing_in_the_file_read",
        ) {
            return;
        }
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
        let saved = Arc::new(vectorcraft_format::save(&doc, false));
        let mut loaded = load_to_open("dimension.vectorcraft", FileSource::Shared(&saved), &LoadOptions::default()).unwrap();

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

        if !crate::tests::in_own_process("cmd::fileio::load::document_font_tests::redrawing_dimensions_keeps_the_loaded_fonts_on_retry") {
            return;
        }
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
        if !crate::tests::in_own_process("cmd::fileio::load::document_font_tests::reading_a_pdf_remeasures_cached_type_when_document_fonts_load") {
            return;
        }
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
