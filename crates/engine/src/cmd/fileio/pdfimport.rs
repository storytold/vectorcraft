//! Opening and placing PDF (and PDF-compatible `.ai`/`.ait`) files: the options `document.open`
//! and `file.place` read ([`LoadOptions`]), the pages they import and `document.pdfInfo` (pages,
//! boxes, a thumbnail; one page for a PostScript file) for the Import PDF dialog.

use std::sync::Arc;

use craft_geom::{Affine, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::{Artboard, ColorMode, Document, LayerColor, LinkInfo, Node, NodeKind};
use vectorcraft_pdf::{Choice, CropTo, ImportOptions, PdfError, TextAs};

use super::super::colormgmt::Grays;
use super::super::place::document;
use super::super::place::fitting::ArtPlacement;
use super::super::{Result, Session, bad, number_in, parse_range, text_param};
use super::load::FileBytes;
use super::reader::{Reading, Source};
use super::{err, source};
use crate::EngineError;

/// The parts of a PDF, `.ai` or `.ait` file that a read of the pages its options pick needs
/// ([`vectorcraft_pdf::excerpt`]). `None`, for the whole file, when they pick none.
pub(super) fn excerpt(file: Source<'_>, reading: &Reading<'_>) -> Result<Option<Vec<u8>>> {
    let Some(range) = &reading.options.pages else { return Ok(None) };
    // The read of the whole file reports a range that is wrong.
    Ok(vectorcraft_pdf::excerpt(file, |count| parse_range(range, count).ok())?)
}

/// The `document.open` options besides the file. The PDF ones (pages, box, password, text,
/// layers) and the DXF and SVG options are ignored by other formats.
#[derive(Clone, Debug, PartialEq)]
pub struct LoadOptions {
    /// 1-based pages to import, such as `"2-3, 5"`; `None` = every page.
    pub pages: Option<String>,
    /// The box each page's artboard (or placed frame) gets.
    pub crop: CropTo,
    /// Whether the options explicitly request the crop box.
    pub explicit_crop_box: bool,
    /// The password of an encrypted PDF.
    pub password: Option<String>,
    /// The colour mode the document opens in, its colours converted as Document Color Mode does
    /// (default: the file's; a PDF painted mostly in CMYK opens in CMYK).
    pub color_mode: Option<ColorMode>,
    /// How that conversion separates RGB greys (`grays`).
    pub grays: Grays,
    /// What a PDF's text becomes.
    pub text_as: TextAs,
    /// What a PDF's text becomes when the params give no `textAs` (`textAsDefault`): it applies to a
    /// PDF the reader opens that carries neither an editor's copy of its art nor a VectorCraft
    /// document and whose pages don't open as links ([`Self::text_as_for`]).
    pub text_as_default: Option<TextAs>,
    /// Also apply the default to PDF pages imported from an .ai file.
    pub text_as_default_for_ai: bool,
    /// A PDF's optional content groups become layers (else one layer per page, without the art
    /// that is off), and a PSD or PSB file's layers become layers (else its merged image opens).
    pub layers: bool,
    /// A PSD or PSB file's hidden layers come in, hidden (`hiddenLayers`; else they are left out).
    pub hidden_layers: bool,
    /// The layer comp a PSD or PSB file's layers come in as (`layerComp`, its id or name; else as
    /// the file stores them).
    pub layer_comp: Option<super::PsdCompChoice>,
    /// A PSD or PSB file's slices become user slices (`importSlices`; else they are left out).
    pub import_slices: bool,
    /// How a DXF drawing comes in (the `dxf` param, see [`super::dxfimport`]).
    pub dxf: vectorcraft_cad::ImportOptions,
    /// How a text file is decoded (the `text` param). [`Self::from_params`] leaves it at its default:
    /// the param is checked only for a text file.
    pub text: vectorcraft_text_import::text::TextOptions,
    /// Sizing of SVG art read through the standard SVG parser.
    pub svg_sizing: vectorcraft_svg::ImportSizing,
    /// An Illustrator EPS or `.ai` that carries the editing copy of its art opens from it (its
    /// layers, hidden objects and the art outside its artboards); else only what its page or PDF
    /// part prints comes in.
    pub editing_data: bool,
    /// A `.ai` opens from its editing copy even where that draws differently from its PDF part
    /// (which can be older than it), with a warning, instead of from the PDF part.
    pub trust_editing_data: bool,
    /// A PDF's type in a font it embeds and this machine lacks is drawn in the file's own glyphs
    /// (default; the `embeddedFonts` param, and Preferences › File Handling › Use fonts embedded in
    /// imported PDFs for opens and places that give none).
    pub embedded_fonts: bool,
    /// The encoding names in a `.ai` or EPS's editing data are read in when they aren't UTF-8
    /// (`legacyNameEncoding`).
    pub legacy_names: vectorcraft_eps::NameEncoding,
    /// A PDF or `.ai` saved with Preserve Editing opens from the VectorCraft document it carries;
    /// off, it opens as another app would open it, from the editing copy of its art or its pages.
    pub native: bool,
    /// Each page of a PDF opens as a placed document linked to that page of its file, on an
    /// artboard of its own, instead of as editable art (`linkPages`; see [`linked_pages`]).
    pub link_pages: bool,
    /// The fonts the file's type uses that aren't installed are loaded from the Fonts folder next to
    /// the file (`loadDocumentFonts`; see [`crate::cmd::documentfonts`]). Only opening a file reads
    /// it.
    pub load_document_fonts: bool,
    /// The path of the file being read, when available. DXF and DWG use its folder to find external
    /// references. SVG uses the path to recognize links to its own file.
    pub path: Option<String>,
    /// Keeps the external references that a DXF or DWG drawing's read finds, for a later read with the
    /// same value.
    pub xrefs: Option<super::dxfimport::KeptXrefs>,
    /// Where the art goes, for a file that is read to be placed.
    pub placement: Option<ArtPlacement>,
}

impl Default for LoadOptions {
    fn default() -> Self {
        Self {
            pages: None,
            crop: CropTo::default(),
            explicit_crop_box: false,
            password: None,
            color_mode: None,
            grays: Grays::default(),
            text_as: TextAs::default(),
            text_as_default: None,
            text_as_default_for_ai: false,
            layers: true,
            hidden_layers: false,
            layer_comp: None,
            import_slices: true,
            dxf: Default::default(),
            text: Default::default(),
            svg_sizing: Default::default(),
            editing_data: true,
            trust_editing_data: false,
            legacy_names: vectorcraft_eps::NameEncoding::default(),
            embedded_fonts: true,
            native: true,
            link_pages: false,
            load_document_fonts: false,
            path: None,
            xrefs: None,
            placement: None,
        }
    }
}

impl LoadOptions {
    /// From command params: `pages` (`"2-3, 5"`, a page number or `"all"`), `page` (one page, when
    /// `pages` isn't given), `cropTo` (or `crop`), `password`, `colorMode` (`rgb` | `cmyk`) with `grays`,
    /// `textAs` (`text` | `outlines`), `textAsDefault` (`text` | `outlines`; set aside when `textAs`
    /// is given), `layers` (true | false), `hiddenLayers` (true | false), `layerComp` (a layer comp's
    /// id, or its name), `importSlices` (true | false), `editingData` (true | false | `always`), `embeddedFonts` (true | false),
    /// `legacyNameEncoding` (one of [`vectorcraft_eps::NameEncoding::LABELS`]), `linkPages` (true |
    /// false), `loadDocumentFonts` (true | false), `dxf` (the DXF import options) and `svgSizing` (`legacy` | `standard`).
    pub fn from_params(cmd: &str, p: &Value) -> Result<Self> {
        let pages = match p.get("pages").filter(|v| !v.is_null()).or_else(|| p.get("page").filter(|v| !v.is_null())) {
            None => None,
            Some(Value::String(s)) if s.trim().eq_ignore_ascii_case("all") => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Number(n)) => Some(n.to_string()),
            Some(v) => return Err(bad(cmd, format!("pages must be a range such as \"2-3\" or a page number, not {v}"))),
        };
        let (crop_to, crop_alias) = (text_param(p, "cropTo", cmd)?, text_param(p, "crop", cmd)?);
        let crop = choice(cmd, "cropTo", crop_to.or(crop_alias))?;
        let password = text_param(p, "password", cmd)?.filter(|s| !s.is_empty()).map(str::to_string);
        let color_mode = match text_param(p, "colorMode", cmd)?.map(str::to_ascii_lowercase).as_deref() {
            None => None,
            Some("rgb") => Some(ColorMode::Rgb),
            Some("cmyk") => Some(ColorMode::Cmyk),
            Some(m) => return Err(bad(cmd, format!("colorMode must be rgb or cmyk, not `{m}`"))),
        };
        let grays = Grays::param(cmd, p)?;
        let given_text_as = text_param(p, "textAs", cmd)?;
        let text_as = choice(cmd, "textAs", given_text_as)?;
        // Checked even when `textAs` sets it aside.
        let text_as_default = match text_param(p, "textAsDefault", cmd)? {
            Some(id) => {
                let t: TextAs = choice(cmd, "textAsDefault", Some(id))?;
                given_text_as.is_none().then_some(t)
            }
            None => None,
        };
        let text_as_default_for_ai = match p.get("textAsDefaultForAi").filter(|v| !v.is_null()) {
            None => false,
            Some(v) => v.as_bool().ok_or_else(|| bad(cmd, "textAsDefaultForAi must be true or false"))?,
        };
        let layers = match p.get("layers").filter(|v| !v.is_null()) {
            None => true,
            Some(v) => v.as_bool().ok_or_else(|| bad(cmd, "layers must be true or false"))?,
        };
        let hidden_layers = match p.get("hiddenLayers").filter(|v| !v.is_null()) {
            None => false,
            Some(v) => v.as_bool().ok_or_else(|| bad(cmd, "hiddenLayers must be true or false"))?,
        };
        let layer_comp = match p.get("layerComp").filter(|v| !v.is_null()) {
            None => None,
            Some(Value::String(s)) if !s.is_empty() => Some(super::PsdCompChoice::Name(s.clone())),
            Some(v) => Some(super::PsdCompChoice::Id(
                v.as_i64().ok_or_else(|| bad(cmd, "layerComp must be a layer comp's id (a whole number) or its name"))?,
            )),
        };
        let import_slices = match p.get("importSlices").filter(|v| !v.is_null()) {
            None => true,
            Some(v) => v.as_bool().ok_or_else(|| bad(cmd, "importSlices must be true or false"))?,
        };
        let (editing_data, trust_editing_data) = match p.get("editingData").filter(|v| !v.is_null()) {
            None => (true, false),
            Some(Value::String(s)) if s.eq_ignore_ascii_case("always") => (true, true),
            Some(v) => (v.as_bool().ok_or_else(|| bad(cmd, "editingData must be true, false or \"always\""))?, false),
        };
        let legacy_names = match p.get("legacyNameEncoding").filter(|v| !v.is_null()) {
            None => vectorcraft_eps::NameEncoding::default(),
            Some(v) => v
                .as_str()
                .and_then(vectorcraft_eps::NameEncoding::from_label)
                .ok_or_else(|| bad(cmd, format!("legacyNameEncoding must be one of {}", vectorcraft_eps::NameEncoding::LABELS.join(", "))))?,
        };
        let link_pages = match p.get("linkPages").filter(|v| !v.is_null()) {
            None => false,
            Some(v) => v.as_bool().ok_or_else(|| bad(cmd, "linkPages must be true or false"))?,
        };
        let load_document_fonts = match p.get("loadDocumentFonts").filter(|v| !v.is_null()) {
            None => false,
            Some(v) => v.as_bool().ok_or_else(|| bad(cmd, "loadDocumentFonts must be true or false"))?,
        };
        let dxf = super::dxfimport::options(cmd, p.get("dxf"))?;
        use vectorcraft_svg::ImportSizing;
        let svg_sizing = match text_param(p, "svgSizing", cmd)?.map(str::to_ascii_lowercase).as_deref() {
            None | Some("legacy") => ImportSizing::Legacy,
            Some("standard") => ImportSizing::Standard,
            Some(_) => return Err(bad(cmd, "svgSizing must be legacy or standard")),
        };
        let embedded_fonts = match p.get("embeddedFonts").filter(|v| !v.is_null()) {
            None => true,
            Some(v) => v.as_bool().ok_or_else(|| bad(cmd, "embeddedFonts must be true or false"))?,
        };
        Ok(Self {
            pages,
            crop,
            explicit_crop_box: crop == CropTo::Crop && crop_to.or(crop_alias).is_some(),
            password,
            color_mode,
            grays,
            text_as,
            text_as_default,
            text_as_default_for_ai,
            layers,
            hidden_layers,
            layer_comp,
            import_slices,
            dxf,
            text: Default::default(),
            svg_sizing,
            editing_data,
            trust_editing_data,
            embedded_fonts,
            legacy_names,
            // The command's opt-out also skips the embedded VectorCraft document.
            native: editing_data,
            link_pages,
            load_document_fonts,
            path: None,
            xrefs: None,
            placement: None,
        })
    }

    /// Brings `doc`, read with these options from a file that is not native, within a canvas: for a file to
    /// be placed, one that can hold its art where it goes. → the warnings for what was removed or reset.
    pub(super) fn bring_within_a_canvas(&self, doc: &mut Document) -> Vec<String> {
        match self.placement {
            Some(placement) => doc.bring_within_a_canvas_to_place(|doc| placement.extent(doc)),
            None => doc.bring_within_a_canvas(),
        }
    }

    /// What the text of a file of format `format` (a [`super::Format`] id) becomes: `textAs`, or,
    /// when the params gave none, `textAsDefault` for a PDF that carries neither an editor's copy of
    /// its art nor a VectorCraft document (`editor_copy`: Outlines would open it from its PDF content
    /// instead) and whose pages don't open as links (a linked page shows the file's own text). A `.ai`
    /// file can opt into the default for imported PDF pages; a `.ait` file reads `textAs` only.
    pub fn text_as_for(&self, format: &str, editor_copy: bool) -> TextAs {
        match self.text_as_default {
            Some(t) if (format == "pdf" || (format == "ai" && self.text_as_default_for_ai)) && !editor_copy && !self.link_pages => t,
            _ => self.text_as,
        }
    }

    /// Does the document read only part of the file, or read it differently (a page range, another
    /// box, a password, without its hidden layers, without the VectorCraft document it carries, its
    /// pages linked)? Writing it back would lose the rest, so Save doesn't (it asks for a name).
    pub fn is_partial(&self) -> bool {
        self.pages.is_some()
            || self.crop != CropTo::default()
            || self.explicit_crop_box
            || self.password.is_some()
            || !self.layers
            || !self.native
            || self.link_pages
    }

    /// The PDF import options: `pages` resolved against the file's page count. A PDF or PDF-compatible
    /// `.ai` with Illustrator private data opens on its trim boxes by default, with the bleed
    /// around them. A PDF with the VectorCraft attachment and PDF-form editing data uses
    /// its crop box, as does an explicit crop-box request.
    fn import_options(&self, opened: &vectorcraft_pdf::Opened, editor_document: bool) -> Result<ImportOptions> {
        let pages = match &self.pages {
            None => None,
            Some(range) => Some(parse_range(range, opened.page_count()).map_err(|e| err(format!("pages: {e}")))?),
        };
        Ok(ImportOptions {
            pages,
            crop: self.page_crop(opened, editor_document),
            password: self.password.clone(),
            text_as: self.text_as,
            layers: self.layers,
            uncalibrated_rgb: editor_document,
            embedded_fonts: self.embedded_fonts,
            // For the reader of the file, which may take the editor's copy of the art.
            links: false,
            ..Default::default()
        })
    }

    /// The page box used for these import options. `editor_document` identifies a PDF-compatible
    /// AI document. The Import PDF dialog uses the default options to pick its initial box.
    pub fn page_crop(&self, opened: &vectorcraft_pdf::Opened, editor_document: bool) -> CropTo {
        if !self.explicit_crop_box
            && self.crop == CropTo::Crop
            && opened.has_illustrator_data()
            && (editor_document || !opened.has_editing_file() || opened.has_ai_private_data())
        {
            CropTo::Trim
        } else {
            self.crop
        }
    }
}

/// Does the PDF `opened` carry an editor's copy of its art or a VectorCraft document? Its text then
/// follows `textAs` only, not `textAsDefault` ([`LoadOptions::text_as_for`]).
pub fn carries_copy(opened: &vectorcraft_pdf::Opened) -> bool {
    opened.has_illustrator_data() || opened.has_editing_file()
}

/// The option of `T` named `id` (any case), for param `key`; not given: the default.
fn choice<T: Choice + Default>(cmd: &str, key: &str, id: Option<&str>) -> Result<T> {
    let Some(id) = id else { return Ok(T::default()) };
    T::ALL
        .iter()
        .zip(T::IDS)
        .find(|(_, i)| i.eq_ignore_ascii_case(id))
        .map(|(t, _)| *t)
        .ok_or_else(|| bad(cmd, format!("{key} must be one of {}", T::IDS.join(", "))))
}

/// Import the pages `o` pick of `opened`, the PDF `bytes` already read
/// ([`vectorcraft_pdf::open_pdf`]) → the document, import notes and what else the import tells. The
/// links of the pages, and the warning for those left out, are only in
/// [`vectorcraft_pdf::ImportReport::links`]. `editor_document`: a `.ai` file.
pub(super) fn import(
    bytes: &[u8],
    opened: &vectorcraft_pdf::Opened,
    o: &LoadOptions,
    editor_document: bool,
    original_len: Option<u64>,
) -> Result<vectorcraft_pdf::ImportReport> {
    let mut options = o.import_options(opened, editor_document)?;
    options.original_len = original_len;
    vectorcraft_pdf::import_opened(bytes, opened, &options).map_err(import_error)
}

/// An import error as an engine error: a cancelled import is [`EngineError::Cancelled`], so the
/// callers that fall back to another reading of the file stop instead.
fn import_error(e: PdfError) -> EngineError {
    match e {
        PdfError::Cancelled => EngineError::Cancelled,
        e => err(e),
    }
}

/// Page `page` (0-based) of a PDF as a document of one artboard (its `o.crop` box) and one
/// layer of what it shows, with the same text choice as Open, and the import notes.
pub fn page_document(bytes: &[u8], page: usize, o: &LoadOptions) -> Result<(Document, Vec<String>)> {
    let _fonts = super::load::own_fonts_only();
    vectorcraft_pdf::import_with_report(bytes, &page_options(page, o)).map(|read| on_a_canvas(read, o)).map_err(import_error)
}

/// The document of a page imported with the options `o`, within a canvas, and its notes.
fn on_a_canvas(read: vectorcraft_pdf::ImportReport, o: &LoadOptions) -> (Document, Vec<String>) {
    let (mut document, mut warnings) = (read.document, read.warnings);
    warnings.extend(o.bring_within_a_canvas(&mut document));
    (document, warnings)
}

/// [`page_document`] of a file the caller shares, read without a copy of the whole file.
pub fn shared_page_document(bytes: &Arc<Vec<u8>>, page: usize, o: &LoadOptions) -> Result<(Document, Vec<String>)> {
    vectorcraft_doc::cancel::check()?;
    let opened = vectorcraft_pdf::open_shared_pdf(bytes, o.password.as_deref());
    vectorcraft_doc::cancel::check()?;
    let opened = opened.map_err(import_error)?;
    opened_page_document(bytes, &opened, page, o)
}

/// [`page_document`] of `opened`, the PDF `bytes` already read.
pub(crate) fn opened_page_document(bytes: &[u8], opened: &vectorcraft_pdf::Opened, page: usize, o: &LoadOptions) -> Result<(Document, Vec<String>)> {
    let _fonts = super::load::own_fonts_only();
    vectorcraft_pdf::import_opened(bytes, opened, &page_options(page, o)).map(|read| on_a_canvas(read, o)).map_err(import_error)
}

/// The import options of [`page_document`].
fn page_options(page: usize, o: &LoadOptions) -> ImportOptions {
    ImportOptions {
        pages: Some(vec![page]),
        crop: o.crop,
        password: o.password.clone(),
        text_as: o.text_as,
        layers: false,
        embedded_fonts: o.embedded_fonts,
        ..Default::default()
    }
}

/// Whether `document.open`'s `linkPages` takes the file `name` (`file`): a PDF or a
/// PDF-compatible `.ai` or `.ait` of at most [`document::MAX_FILE`] bytes. Its path, a password
/// and `textAs` are checked apart ([`linked_pages`]).
pub fn pages_can_link(name: &str, file: Source<'_>) -> bool {
    file.len() <= document::MAX_FILE as u64 && document::is_pdf(name, file.head())
}

/// Whether each of the `pages` (0-based; `None`: every page) of the PDF `bytes`, read as `opened`, holds
/// art of its own: `document.open`'s `linkPages` refuses the notice that a `.ai` or `.ait` saved without PDF
/// compatibility shows instead ([`linked_pages`]). A page that may be that notice is imported to tell.
pub fn pages_hold_art(bytes: &[u8], opened: &vectorcraft_pdf::Opened, pages: Option<&[usize]>) -> bool {
    let holds_art = |page: usize| page_holds_art(bytes, opened, page);
    super::load::editing_only_attachment(opened).is_none()
        && match pages {
            Some(pages) => pages.iter().copied().all(holds_art),
            None => (0..opened.page_count()).all(holds_art),
        }
}

/// Whether a page of the PDF `bytes`, read as `opened`, holds art of its own ([`pages_hold_art`]).
pub fn any_page_holds_art(bytes: &[u8], opened: &vectorcraft_pdf::Opened) -> bool {
    // The boxes of every page are looked at before any page is imported.
    super::load::editing_only_attachment(opened).is_none()
        && (!opened.may_be_placeholder(None) || (0..opened.page_count()).any(|page| page_holds_art(bytes, opened, page)))
}

/// Whether page `page` (0-based) shows art, as far as its boxes tell or else its import.
fn page_holds_art(bytes: &[u8], opened: &vectorcraft_pdf::Opened, page: usize) -> bool {
    !opened.may_be_placeholder(Some(&[page])) || opened_page_document(bytes, opened, page, &LoadOptions::default()).is_ok()
}

/// `document.open` with `linkPages`: the pages `o` picks of the PDF (or PDF-compatible `.ai` or
/// `.ait`) `name`, read from `path`, as a document holding one placed document per page, linked to
/// that page of the file as File › Place with Link places one ([`document::source`]). Each page
/// gets an artboard of its `o.crop` box (its art's bounds for `bounding`, a blank page's crop box;
/// a PDF-compatible `.ai` that names no box gets its trim box, as it opens), in a row from the
/// left with the gap a PDF's artboards open with, and a layer named after the page. On its trim box,
/// a page shows its bleed box round the artboard, and the document's bleed is the pages' bleed (the
/// widest on each side); the artboards are then the gap apart plus the bleed on both sides. The document opens
/// in CMYK when most of the pages read in CMYK; the caller puts it in the mode `o.color_mode` names
/// ([`super::load::ReadFile::finish_read`]). Refused without a path, for any other file, with a
/// password (a linked page is read again without one), with `textAs: outlines` (a linked page shows
/// the file's own type) and for a file over [`document::MAX_FILE`] → the document and the notes of
/// reading its pages.
pub(super) fn linked_pages(name: &str, input: FileBytes<'_>, path: Option<&str>, o: &LoadOptions) -> Result<(Document, Vec<String>)> {
    const C: &str = "document.open";
    let bytes = input.bytes();
    let file = super::file_name(name);
    if !document::is_pdf(name, bytes) {
        return Err(bad(C, format!("linkPages: `{file}` isn't a PDF or a PDF-compatible .ai file")));
    }
    let path = path.ok_or_else(|| bad(C, "linkPages needs the file's path: linked pages are read from it"))?;
    if o.password.is_some() {
        return Err(bad(C, "linkPages can't open a file with a password: linked pages are read again without it"));
    }
    if o.text_as != TextAs::Text {
        return Err(bad(C, "linkPages can't be used with textAs: outlines: linked pages show the file's own type"));
    }
    if bytes.len() > document::MAX_FILE {
        return Err(bad(C, format!("linkPages: `{file}` is over {} MB", document::MAX_FILE >> 20)));
    }
    // The file is read once: every page is read from it, and every page's object keeps the same one
    // copy of it.
    vectorcraft_doc::cancel::check()?;
    let shared = input.kept().ok_or_else(|| super::load::no_memory_for(name))?;
    let opened = vectorcraft_pdf::open_shared_pdf(&shared, None);
    vectorcraft_doc::cancel::check()?;
    let opened = opened.map_err(import_error)?;
    if super::load::editing_only_attachment(&opened).is_some() {
        return Err(bad(C, format!("linkPages: `{file}` isn't a PDF or a PDF-compatible .ai file")));
    }
    let count = opened.page_count();
    let picked = match &o.pages {
        None => (0..count).collect(),
        Some(range) => parse_range(range, count).map_err(|e| err(format!("pages: {e}")))?,
    };
    let bounding = o.crop == CropTo::Bounding;
    // A PDF-compatible `.ai` that names no box opens on its trim boxes ([`LoadOptions::import_options`]);
    // an explicit crop-box request keeps its crop boxes.
    let crop = o.page_crop(&opened, matches!(super::extension(name).as_str(), "ai" | "ait"));
    let mut doc = Document::new(1.0, 1.0);
    let board = doc.artboards.first().cloned().ok_or_else(|| err("a new document has no artboard"))?;
    doc.artboards.clear();
    doc.layers.clear();
    let link = crate::cmd::links::link_info(path, bytes);
    let gap = ImportOptions::default().artboard_gap;
    // The file is hashed once for all its pages.
    let hash = link.hash.clone().unwrap_or_else(|| vectorcraft_doc::links::hash_bytes(bytes));
    let (mut warnings, mut cmyk_pages) = (Vec::<String>::new(), 0);
    // Each page as read, with its bleed (top, bottom, left, right). The pages are laid out once
    // the document's bleed is known.
    let mut read_pages = Vec::with_capacity(picked.len());
    for (done, &index) in picked.iter().enumerate() {
        // Cancel stops between pages, and each page is a step, as when the pages open as art.
        vectorcraft_pdf::page_step(done, picked.len()).map_err(import_error)?;
        let page = index as u32 + 1;
        let file_once = document::SharedFile { bytes: &shared, hash: &hash, opened: &opened };
        // On its trim box, a page shows its bleed box, the artboard on the trim box inside it, so
        // the art in the bleed shows and prints as bleed.
        let bleed = if crop == CropTo::Trim { opened.page_bleed(index) } else { None };
        let page_box = if bleed.is_some() { vectorcraft_doc::PageBox::Bleed } else { document::page_box(crop) };
        let read = |bounding| document::shared_source(name, file_once, Some(path), page, bounding, page_box, C);
        // A blank page has no art's bounds: it keeps its crop box, as opening it as art does.
        let read_page = vectorcraft_doc::cancel::quiet(|| match read(bounding) {
            Err(e) if bounding && e.to_string().contains("has no art to place") => read(false).map(|s| (s, false)),
            s => s.map(|s| (s, bounding)),
        });
        // A page read that Cancel cut short fails as cancelled, whatever error the read gave.
        vectorcraft_doc::cancel::check()?;
        let (mut s, bounding) = read_page?;
        // A page that is only a placeholder (a `.ai` saved without PDF compatibility) shows the
        // file's editing data, not a page of the file.
        if s.editing_data {
            return Err(bad(C, format!("linkPages: `{file}` isn't a PDF or a PDF-compatible .ai file")));
        }
        cmyk_pages += usize::from(s.color_mode == ColorMode::Cmyk);
        // The document's bleed is the widest of the pages' on each side.
        let sides = bleed.unwrap_or_default();
        for (side, b) in doc.setup.bleed.iter_mut().zip(sides) {
            *side = side.max(b.min(vectorcraft_doc::setup::MAX_BLEED));
        }
        for w in std::mem::take(&mut s.warnings) {
            if !warnings.contains(&w) {
                warnings.push(w);
            }
        }
        read_pages.push((page, s, bounding, sides));
    }
    vectorcraft_pdf::page_step(picked.len(), picked.len()).map_err(import_error)?;
    // Each artboard is the gap from the one before plus the bleed on both sides of it: the
    // document's bleed, which export adds round every artboard, or a page's own bleed box where it
    // reaches farther. Neither page then shows or exports the other's art.
    let [_, _, doc_left, doc_right] = doc.setup.bleed;
    let mut x = 0.0;
    for (i, (page, s, bounding, [top, bottom, left, right])) in read_pages.into_iter().enumerate() {
        if i > 0 {
            x += doc_left.max(left);
        }
        let mut node = document::node(&mut doc, &s, LinkInfo { page: Some(page), ..link.clone() }, bounding);
        if let NodeKind::PlacedDocument(p) = &mut node.kind {
            p.xf = Affine::translate((x - left, -top));
        }
        node.name = Some(file.clone());
        let mut layer = Node::layer(doc.alloc_id(), &format!("Page {page}"), LayerColor::Preset((i % 27) as u8));
        if let NodeKind::Layer { children, .. } = &mut layer.kind {
            children.push(Arc::new(node));
        }
        doc.layers.push(Arc::new(layer));
        let rect = Rect::new(x, 0.0, x + s.frame.width() - left - right, s.frame.height() - top - bottom);
        doc.artboards.push(Artboard { id: i as u32 + 1, name: format!("Artboard {}", i + 1), rect, ..board.clone() });
        x = rect.x1 + doc_right.max(right) + gap;
    }
    doc.recenter_canvas();
    // Pages painted mostly in CMYK read as CMYK documents, as opening them as art does: the
    // document opens in CMYK (with the CMYK default swatches) when most of its pages do.
    if cmyk_pages * 2 > picked.len() {
        doc.color_mode = ColorMode::Cmyk;
        let (swatches, groups) = vectorcraft_color::default_swatches(ColorMode::Cmyk.model());
        (doc.swatches, doc.swatch_groups) = (swatches.into(), groups.into());
    }
    warnings.extend(doc.bring_within_a_canvas());
    Ok((doc, warnings))
}

const INFO: &str = "document.pdfInfo";

/// `document.pdfInfo`.
pub(super) fn pdf_info(_: &mut Session, p: &Value) -> Result<Value> {
    let bytes = Arc::new(source(p, INFO)?.bytes);
    let o = LoadOptions::from_params(INFO, p)?;
    let size = number_in(p, "thumbnailSize", 160.0, (16.0, 1024.0), INFO)?;
    // Programs whose header is only `%!` are PostScript too, as `clipboard.importEps` reads them.
    if bytes.starts_with(b"%!") || vectorcraft_pdf::is_postscript(&bytes) {
        return postscript_info(&bytes, p, size);
    }
    // The file is read once, for its pages and the thumbnail.
    let opened = match vectorcraft_pdf::open_shared_pdf(&bytes, o.password.as_deref()) {
        Ok(opened) => opened,
        Err(e @ (PdfError::NeedsPassword | PdfError::WrongPassword)) => {
            return Ok(json!({"pages": 0, "needsPassword": true, "wrongPassword": e == PdfError::WrongPassword, "pageInfo": []}));
        }
        Err(e) => return Err(err(e)),
    };
    let info = opened.info();
    let r4 = |r: craft_geom::Rect| json!([r.x0, r.y0, r.x1, r.y1]);
    let pages: Vec<Value> = info
        .pages
        .iter()
        .map(|pg| {
            let boxes: serde_json::Map<String, Value> = pg.boxes.iter().map(|(c, r)| (c.id().to_string(), r4(*r))).collect();
            json!({"width": pg.width, "height": pg.height, "rotation": pg.rotation, "boxes": boxes})
        })
        .collect();
    let mut out = json!({"pages": pages.len(), "needsPassword": false, "pageInfo": pages});
    if let Some(page) = thumbnail_page(p, info.pages.len(), "PDF")? {
        let (doc, _) = opened_page_document(&bytes, &opened, page, &o)?;
        out["thumbnail"] = json!(thumbnail(&doc, size)?);
    }
    Ok(out)
}

/// The page (0-based) `document.pdfInfo`'s `thumbnail` names, from 1 to `count`; `None` when it is
/// absent or null. Any other value (0, a negative or fractional number, a string) is an error that
/// names the pages the `what` has.
fn thumbnail_page(p: &Value, count: usize, what: &str) -> Result<Option<usize>> {
    let Some(v) = p.get("thumbnail").filter(|v| !v.is_null()) else { return Ok(None) };
    let page = v.as_u64().and_then(|n| usize::try_from(n).ok()).and_then(|n| n.checked_sub(1)).filter(|i| *i < count);
    page.map(Some).ok_or_else(|| bad(INFO, format!("thumbnail: no page {v} (the {what} has {count})")))
}

/// `document.pdfInfo` of a PostScript file (an EPS, a `.ps` file, a `.ai` in PostScript form): one
/// page, the page [`vectorcraft_eps::page`] reads, with no PDF boxes. Its thumbnail is the file as
/// the EPS reader reads it without any editing data it carries: what the page prints, or the
/// file's preview when its PostScript can't be read, `size` px on its longer side. Pure CMYK black
/// shows as it does on the canvas.
fn postscript_info(bytes: &[u8], p: &Value, size: f64) -> Result<Value> {
    let page = vectorcraft_eps::page(bytes).map_err(err)?;
    let info = json!({"width": page.width(), "height": page.height(), "rotation": 0, "boxes": {}});
    let mut out = json!({"pages": 1, "needsPassword": false, "pageInfo": [info]});
    if thumbnail_page(p, 1, "file")?.is_some() {
        let _fonts = super::load::own_fonts_only();
        let doc = vectorcraft_eps::import_with(bytes, false).map_err(err)?.document;
        out["thumbnail"] = json!(thumbnail(&doc, size)?);
    }
    Ok(out)
}

/// A PNG of `doc`'s first artboard, `size` px on its longer side, base64, with pure CMYK black as the
/// canvas shows it.
fn thumbnail(doc: &Document, size: f64) -> Result<String> {
    let r = doc.artboards.first().map(|a| a.rect).ok_or_else(|| err("the page has no area"))?;
    let scale = size / r.width().max(r.height()).max(1.0);
    let png = super::encode(doc, "png", &json!({"scale": scale, "richBlack": vectorcraft_render::rich_black_on_screen()}))?;
    Ok(vectorcraft_format::base64_encode(&png))
}
