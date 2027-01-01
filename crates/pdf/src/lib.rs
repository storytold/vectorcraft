//! VectorCraft PDF export and import.
//!
//! - [`export`] writes one PDF page per artboard with `krilla`: vector paths (fills, strokes with
//!   caps/joins/miter/dashes, inside/outside alignment as clips, non-zero/even-odd; arrowheads,
//!   width profiles, fitted or dotted dashes as the canvas's filled outlines and brushed strokes
//!   as their brush art), opacity and blend modes (transparency groups),
//!   clip groups, linear/radial gradients (shadings), pattern fills and strokes as their tiles and
//!   freeform and Perceptual gradients, gradients mixed around the hue wheel and dithered gradient fills as images at the raster
//!   effects resolution (clipped to what they paint), embedded images (resampled and
//!   compressed as the Compression settings say) and text as outlined glyph paths, or as real
//!   text in embedded subset fonts (Advanced). Colours are converted, tagged with ICC profiles and
//!   given an output intent as the Output settings say. Hidden objects,
//!   guides and template layers are skipped, and so are non-printing layers unless asked for.
//!   Layers and sublayers can be PDF layers (optional content groups with their visibility, print
//!   state and lock), and overprinting fills and strokes overprint (Advanced).
//!   Each page is its artboard (the trim box) grown by the bleed (the bleed box) and by the
//!   printer's marks around it (the media box), drawn in Registration. [`PdfSettings`] is the Save PDF
//!   dialog's model (standard, compatibility, General, Compression, Marks and Bleeds, Output,
//!   Advanced, Security); options the writer doesn't apply yet come back as warnings. With Preserve
//!   Editing the native document rides along as an embedded file ([`editing()`]), and the first
//!   page can carry a `.ai` file's editing copy of the art ([`PrivateData`]). Each page can
//!   carry a thumbnail ([`Thumbnail`], drawn by the caller), and Fast Web View writes a linearised
//!   file (still linearised when encrypted). A PDF 1.3 file ([`PdfSettings::pdf13`]) must be flat:
//!   the app flattens the document first, and the writer refuses transparency that is left.
//! - [`import`] reads PDF (and PDF-compatible `.ai`) pages with `hayro-interpret` into a
//!   [`Document`]: one artboard per page, and a layer per page or per optional content group
//!   (with its visibility, print state and lock; art that is off comes in as a hidden layer),
//!   paths with fill/stroke, clip groups, transparency groups (with isolation and knockout), soft
//!   masks → opacity masks, axial/radial shadings → gradients (stop opacity and unextended ends
//!   kept), mesh shadings → gradient meshes, tiling patterns → pattern swatches, images (JPEG
//!   passthrough, others re-encoded as PNG) and text as point type (or glyph outlines, see
//!   [`TextAs`]). Colours keep their model: CMYK, Gray, and spot
//!   inks (Separation, DeviceN) as spot swatches at a tint; a file painted mostly in CMYK opens as a
//!   CMYK document. [`ImportOptions`] pick the pages, the box each
//!   artboard gets ([`CropTo`]) and the password; [`info`] lists the pages and their boxes.
//!   The native document a PDF carries comes back too ([`ImportReport::native`], [`editing()`]),
//!   and [`file_info()`] reads its File Info (the information dictionary and the XMP packet).
//! - Presets: named settings, the built-in ones generated in code ([`builtin_presets`]).
//! - [`print()`] lays a document out on paper as File → Print does ([`PrintSettings`]) and writes
//!   the job as a print-ready PDF: composite or one page per ink.
//! - Security: the open and permissions passwords encrypt the written file with the standard
//!   security handler, the algorithm following the compatibility ([`Encryption`]); either password
//!   opens an encrypted file.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod art_pages;
pub use art_pages::ArtPages;
mod device_n;
mod editing;
mod encrypt;
mod excerpt;
mod export;
mod file_info;
mod forms;
mod gray_images;
mod images;
mod import;
mod import_color;
pub use import_color::RgbNumbers;
mod import_fonts;
mod import_forms;
mod import_image;
mod import_lines;
mod import_mask;
mod import_profile;
pub use import_profile::{IccDigest, is_cmyk_profile_note, tag_icc};
mod import_reach;
mod import_scan;
mod import_shading;
mod import_syllables;
mod import_text;
mod import_transfer;
mod lab_spot;
mod linearize;
mod marks;
mod output;
mod page_widths;
mod pages;
mod patch;
mod pdfx;
mod piece_info;
mod post;
mod print;
mod rgb_spot;
mod settings;
mod streams;
mod surface;
mod syntax;
mod tags;
mod unpainted;

pub use editing::{EDITING_FILE, Editing, LEGACY_EDITING_FILE, editing, editing_with};
pub use excerpt::{excerpt, page_count};
pub use export::{CMYK_DOCUMENT, check_page_sizes, export, export_with_report, page_areas, page_art_areas, writes_hidden_layers};
pub use file_info::{FileInfo, MAX_TEMPLATE_BYTES, file_info, metadata_template, read_template};
pub use import::{
    CONFLICTING_GLYPHS_NOTE, INVISIBLE_TEXT_NOTE, LinkAreas, MIXED_INKS_NOTE, OFF_ARTBOARD_NOTE, OUTLINED_TEXT_NOTE, OVERLAPPING_GLYPHS_NOTE,
    PAGE_AGAIN_STEP, PAGE_EDGE_TOLERANCE, PAGE_STEP, PAST_PAGE_NOTE, RESHAPED_TEXT_NOTE, STOP_INKS_NOTE, UNMATCHED_GLYPHS_NOTE,
    UNNAMED_CHARACTERS_NOTE, holds_outlines, import, import_opened, import_with_report, is_glyph_line_outlines, is_glyph_outlines, is_inks_note,
    is_layer_order_note, is_loss, is_outlines_note, page_step, pages_read_again,
};
#[cfg(any(test, feature = "read-count"))]
pub use import::{form_content_of, function_evaluations_of, imports_of};
#[cfg(any(test, feature = "read-count"))]
pub use import_scan::form_content_limit;
#[cfg(any(test, feature = "read-count"))]
pub use import_shading::function_evaluation_limit;
pub use import_shading::radial_area;
pub use import_text::style_split;
pub use marks::{leaves_out_bleed, page_bleed, printer_marks};
pub use output::{ActiveProfiles, CmykImages, converts_profiled_images, keeps_process_numbers, keeps_spot_plates, separates_images_as_shown};
pub use page_widths::{FontWidths, PageWidths};
pub use pages::{
    IllustratorData, Opened, PageInfo, PdfInfo, TrimPages, has_illustrator_data, illustrator_data, illustrator_data_without_pdf_part, info,
    is_postscript, open_pdf, open_shared_pdf, read_illustrator_data_without_pdf_part, read_illustrator_data_without_pdf_part_with,
    read_shared_illustrator_data_without_pdf_part_with,
};
#[cfg(any(test, feature = "read-count"))]
pub use pages::{read_mark, reads_of, reads_of_since};
pub use piece_info::{PRIVATE_CHUNK, PrivateData};
pub use post::{THUMBNAIL_SIZE, Thumbnail};
pub use print::*;
pub use settings::*;
pub use tags::check_tagged;

use std::sync::Arc;

use vectorcraft_doc::Document;

/// The application's name, which the built-in presets and their descriptions carry.
pub const APP: &str = "VectorCraft";

/// Export options: the Save PDF settings plus what one export run decides (pages, title, date).
#[derive(Clone, Debug, Default)]
pub struct PdfOptions {
    pub settings: PdfSettings,
    /// 0-based artboard indices to export, in page order; `None` = all artboards.
    pub artboards: Option<Vec<usize>>,
    /// Document title for the metadata; `None` = the document's title.
    pub title: Option<String>,
    /// Ask PDF viewers to display the document title instead of the file name.
    pub display_doc_title: bool,
    /// Tag the file: a structure tree with a paragraph (`/P`) for each type object that draws
    /// content in reading order, an element (`/Link`) for each link annotation, with the type it is
    /// over in it, and everything else marked as an artifact. Refused in PDF 1.3 files
    /// ([`check_tagged`]). The writer reads this and not [`PdfSettings::tagged`].
    pub tagged: bool,
    /// Creation date as Unix seconds (UTC); `None` = now (native) / omitted (wasm). PDF/A needs a date.
    pub created: Option<i64>,
    /// Modification date as Unix seconds (UTC); `None` = the creation date.
    pub modified: Option<i64>,
    /// The native document (`.vectorcraft` bytes) Preserve Editing embeds, shared with the writer.
    pub native: Option<Arc<Vec<u8>>>,
    /// The editing copy of the art for every page's `PieceInfo`, as a `.ai` file carries it.
    pub private_data: Option<PrivateData>,
    /// The pages drawn small, in page order: what Embed Page Thumbnails embeds (the writer
    /// doesn't draw; [`page_areas`] says what each page shows).
    pub thumbnails: Vec<Thumbnail>,
    /// The document whose linked objects the pages' link annotations cover; `None` = the exported
    /// one. For an exported document whose flattened art takes the place of the linked objects.
    pub links_from: Option<vectorcraft_doc::Document>,
}

impl PdfOptions {
    /// Default options with uncompressed content streams (readable operators, for tests and
    /// debugging).
    pub fn uncompressed() -> Self {
        let compression = CompressionSettings { compress_text: false, ..Default::default() };
        Self { settings: PdfSettings { compression, ..Default::default() }, ..Default::default() }
    }
}

/// Import options.
#[derive(Clone, Debug)]
pub struct ImportOptions {
    /// The length in bytes of the file that the input bytes are an excerpt of.
    pub original_len: Option<u64>,
    /// Import at most this many pages (of those picked); `None` = all of them.
    pub max_pages: Option<usize>,
    /// Horizontal gap in points between the artboards created for consecutive pages (on trim
    /// boxes, plus the document's bleed on both sides).
    pub artboard_gap: f64,
    /// 0-based pages to import, in this order; `None` = every page.
    pub pages: Option<Vec<usize>>,
    /// The page box each artboard gets.
    pub crop: CropTo,
    /// The (user) password of an encrypted PDF.
    pub password: Option<String>,
    /// What text becomes.
    pub text_as: TextAs,
    /// Optional content groups become layers (else each page is one layer, without the art
    /// that is off).
    pub layers: bool,
    /// The file is an editor's own document (`.ai`): RGB in its `ICCBased` spaces keeps its numbers
    /// (see `Colors::uncalibrated_rgb`). Off for PDFs, whose profiles stand.
    pub uncalibrated_rgb: bool,
    /// The art goes into a document that may have an RGB profile: [`ImportReport::srgb_but`] looks for
    /// the one of the file's `ICCBased` RGB spaces. It does for a page with editing data too.
    pub placed: bool,
    /// Type in a font the file embeds and this machine lacks is drawn in glyphs built from the
    /// file's own, kept with the document (default); off, it is set in the fallback font, with the
    /// missing-font warning, as before.
    pub embedded_fonts: bool,
    /// A stroke that the file draws wider in one direction than in another, as no stroke of one
    /// weight is, becomes a filled path of its outline (default); off, it is a stroke of its mean
    /// weight, so the bounds of the art are those of its paths.
    pub line_outlines: bool,
    /// The weights and dashes of the strokes of paths are kept within the ranges a document takes
    /// ([`vectorcraft_doc::StrokeLayer::keep_in_range`]) (default); off, they are as the file sets
    /// them, for a caller that scales the art and then keeps them in range itself
    /// ([`vectorcraft_doc::Node::keep_strokes_in_range`]). A dash phase too large for the reader's
    /// numbers gives a solid stroke either way.
    pub strokes_in_range: bool,
    /// The document has the default swatches, and a spot ink with the name of one gets a numbered
    /// name (default); off, it has only the file's swatches, so its inks keep the names they have in
    /// the file, for a caller that names them among the swatches of a document of its own.
    pub default_swatches: bool,
    /// The web and mail links of the pages come into the document (default): one that closely fits an object as the
    /// URL of that object, any other one as the URL of a rectangle without paint. Off, they are only in
    /// [`ImportReport::links`], with the warning for links that were left out, for a caller that may not keep the
    /// art of the pages.
    pub links: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            original_len: None,
            max_pages: None,
            artboard_gap: 36.0,
            pages: None,
            crop: CropTo::default(),
            password: None,
            text_as: TextAs::default(),
            layers: true,
            uncalibrated_rgb: false,
            placed: false,
            embedded_fonts: true,
            line_outlines: true,
            strokes_in_range: true,
            default_swatches: true,
            links: true,
        }
    }
}

settings::choice! {
    /// What imported text becomes.
    TextAs {
        /// Point type, one object per line run, in the file's fonts (by name).
        Text = "text", "Text";
        /// Paths of the glyphs' outlines (looks the same without the fonts).
        Outlines = "outlines", "Outlines";
    } default Text
}

settings::choice! {
    /// The page box an imported or placed page is cropped to: its artboard (or placed frame).
    CropTo {
        /// The bounds of the page's art.
        Bounding = "bounding", "Bounding Box";
        Art = "art", "Art";
        /// The visible page area (what viewers show).
        Crop = "crop", "Crop";
        /// The finished page: an import takes the bleed box round it as the document's bleed.
        Trim = "trim", "Trim";
        Bleed = "bleed", "Bleed";
        /// The whole sheet.
        Media = "media", "Media";
    } default Crop
}

/// Result of an import with non-fatal warnings (unsupported features, skipped content).
#[derive(Clone, Debug)]
pub struct ImportReport {
    pub document: Document,
    pub warnings: Vec<String>,
    /// The native document the PDF carries (written with Preserve Editing), if any.
    pub native: Option<Editing>,
    /// Every page shows only text, over an editor's private data: that data, where it reads,
    /// is the file's art (a file saved without its PDF part shows a notice there instead).
    pub only_text: bool,
    /// The original frame of a single page with Illustrator editing data before bounding crop.
    pub bounding_source: Option<kurbo::Rect>,
    /// The first imported page's unrotated trim frame in points, mapped into the document.
    /// Absent when the imported pages use different rotations or scales for their art.
    pub graphic_style_trim_transform: Option<kurbo::Affine>,
    /// Whether the trim box is at another place in one of the imported pages than in the first.
    pub trims_apart: bool,
    /// The size in points of a unit of the first page read's user space: the `UserUnit` the PDF
    /// reader applies to that page (1 for a page without one). The page came in at its size in
    /// points, its numbers times this.
    pub user_unit: f64,
    /// Some of the art's RGB colors came in converted to sRGB numbers, as those in a calibrated RGB
    /// space do: all but the ones these numbers have as they are ([`RgbNumbers::of`]). An ICC profile
    /// marked as sRGB reads as DeviceRGB, whose numbers are the file's. `None`: none came in
    /// converted.
    pub srgb_but: Option<RgbNumbers>,
    /// The document for [`Self::srgb_but`], when different colors of the file have the same numbers in
    /// `document`: in this one they are told apart, by less than any output shows. `None`: `document`
    /// has none, or its colors weren't asked for ([`ImportOptions::placed`]).
    pub apart: Option<Box<vectorcraft_doc::Document>>,
    /// The page that drew each object of `document`.
    pub art_pages: ArtPages,
    /// The links of the pages that `document` does not have: none unless [`ImportOptions::links`] is off. When some
    /// were left out, [`LinkAreas::add_to`] gives the warning for it, which `warnings` does not have.
    pub links: LinkAreas,
}

/// Result of an export with non-fatal warnings (features approximated or dropped).
#[derive(Clone, Debug)]
pub struct ExportReport {
    pub bytes: Vec<u8>,
    /// What the file leaves out of the document or writes differently.
    pub warnings: Vec<String>,
    /// Notes on the options: one the export didn't apply or applied another way.
    pub setting_notes: Vec<String>,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum PdfError {
    #[error("the document has no artboards")]
    NoArtboards,
    #[error("artboard {0} does not exist")]
    BadArtboard(usize),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("PDF writer error: {0}")]
    Write(String),
    /// The caller asked for the export to stop ([`vectorcraft_doc::cancel`]).
    #[error("cancelled")]
    Cancelled,
    /// Separations that print an image whose own plates ([`vectorcraft_doc::separated`]) or CMYK ink
    /// amounts there isn't enough memory for.
    #[error("there isn't enough memory for the ink plates of an image")]
    NoPlateMemory,
    #[error("cannot read PDF: {0}")]
    Parse(String),
    #[error("the PDF has no pages")]
    NoPages,
    #[error("invalid PDF setting: {0}")]
    BadSetting(String),
    #[error("the PDF is password-protected: give its password")]
    NeedsPassword,
    #[error("the PDF password is wrong")]
    WrongPassword,
    #[error("page {0} does not exist (the PDF has {1})")]
    BadPage(usize, usize),
    #[error(
        "this is a PostScript file (an .ai saved in an older format or without PDF compatibility, or an EPS file), not a PDF: File › Open and File › Place read it as EPS"
    )]
    PostScript,
    #[error(
        "the file holds only a placeholder page, not its art (it was saved without PDF compatibility): save it again with PDF compatibility on, or as PDF or SVG"
    )]
    PlaceholderOnly,
}

impl From<craft::pdf::write::WriteError> for PdfError {
    fn from(error: craft::pdf::write::WriteError) -> Self {
        Self::Write(error.to_string())
    }
}

impl From<SettingsError> for PdfError {
    fn from(e: SettingsError) -> Self {
        Self::BadSetting(e.message)
    }
}

#[cfg(test)]
use tests::{import_fidelity as tests_import_fidelity, live_text as tests_live_text, stroke as tests_stroke};
#[cfg(test)]
mod tests;
