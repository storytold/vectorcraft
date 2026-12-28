//! The table of `cargo xtask reader-growth`: for each reader, files made of repeated parts, and the
//! most memory the reader may hold for each byte of the file.
//!
//! To check another reader or another kind of file, write its builder in `files.rs` and add a row
//! here. A case that fails is fixed first and added after.

use serde_json::{Value, json};
use vectorcraft_doc::Document;
use vectorcraft_engine::{Session, cmd::fileio, dwg};

use crate::files;

/// One kind of file of one reader.
pub struct Case {
    /// The reader, then what the file repeats.
    pub name: &'static str,
    pub reader: Reader,
    /// Builds the file with this many parts.
    pub file: fn(usize) -> Vec<u8>,
    /// The parts of the smallest file.
    pub start: usize,
    /// The most parts of a file: the reader's own limit, or a file that is large for the format.
    pub most: usize,
    /// The most bytes the reader may hold at once for each byte of the file.
    pub memory: usize,
    /// Words of the error the reader refuses a file of up to `most` parts with, at a limit of its
    /// own. Any other refusal fails the case.
    pub limit: Option<&'static str>,
}

impl Case {
    /// The case, whose larger files are refused with an error that holds `words`.
    const fn refused(self, words: &'static str) -> Self {
        Self { limit: Some(words), ..self }
    }
}

/// What reads the file.
#[derive(Clone, Copy)]
pub enum Reader {
    /// File › Open's reader, given the file under this name.
    Open(&'static str),
    /// A command run in a session with one document: its name, and its parameters as JSON, to which
    /// the file's bytes are added as `dataBase64`.
    Command(&'static str, &'static str),
}

/// What a read gave, kept until the measuring is over.
pub enum Output {
    Document(Box<Document>),
    Result(Box<Session>, Value),
}

impl Output {
    /// How much was read: the bytes of the saved document and of the command's result. The document
    /// is saved without indentation, which a saved file has only up to a number of objects.
    pub fn size(&self) -> usize {
        let saved = |d: &Document| vectorcraft_format::save(d, false).len();
        match self {
            Self::Document(d) => saved(d),
            Self::Result(s, v) => v.to_string().len() + s.doc().map_or(0, |d| saved(&d.doc)),
        }
    }
}

impl Reader {
    /// Everything a read of `bytes` needs, made ahead of it: only the call of what this gives is
    /// measured.
    pub fn prepare(self, bytes: Vec<u8>) -> Box<dyn FnOnce() -> Result<Output, String>> {
        match self {
            Self::Open(name) => Box::new(move || match fileio::load(name, &bytes) {
                Ok(l) if stands_in(&l) => Err(format!("{name} opened from another part of the file: {}", l.warnings.join("; "))),
                Ok(l) => Ok(Output::Document(Box::new(l.doc))),
                Err(e) => Err(e.to_string()),
            }),
            Self::Command(command, params) => {
                let mut s = Box::new(Session::new());
                s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
                let mut params: Value = serde_json::from_str(params).unwrap();
                params["dataBase64"] = vectorcraft_format::base64_encode(&bytes).into();
                Box::new(move || match s.execute(command, &params) {
                    Ok(v) if left_out(&v) => Err(format!("{command} left parts of the file out")),
                    Ok(v) => Ok(Output::Result(s, v)),
                    Err(e) => Err(e.to_string()),
                })
            }
        }
    }
}

/// Whether the file opened as what it carries beside the parts a case repeats: a preview, the PDF
/// page of a `.ai` instead of its editing data, or the merged image of a PSD file instead of its
/// layers.
fn stands_in(l: &fileio::Loaded) -> bool {
    // The PSD fixture has a layer named "Layer 0" even when it has only one part.
    l.preview_only
        || l.eps_preview
        || (l.format.id == "ai" && !l.editing_data)
        || (l.format.id == "psd" && !l.doc.layers.iter().any(|layer| layer.name.as_deref() == Some("Layer 0")))
        || l.warnings.iter().any(|w| w.contains("opened as its merged image"))
}

/// Whether a command's `result` says that it read only some of the file: a count of parts `skipped`,
/// or a list `truncated` at a limit.
fn left_out(result: &Value) -> bool {
    result["skipped"].as_u64().is_some_and(|n| n > 0) || result["truncated"] == true
}

type File = fn(usize) -> Vec<u8>;

const fn open(name: &'static str, as_file: &'static str, file: File, parts: (usize, usize), memory: usize) -> Case {
    Case { name, reader: Reader::Open(as_file), file, start: parts.0, most: parts.1, memory, limit: None }
}

const fn run(name: &'static str, command: (&'static str, &'static str), file: File, parts: (usize, usize), memory: usize) -> Case {
    Case { name, reader: Reader::Command(command.0, command.1), file, start: parts.0, most: parts.1, memory, limit: None }
}

const PLACE: &str = "file.place";
const SWATCHES: &str = "swatch.library.load";
pub const SVG_FILTERS: Reader = Reader::Command("svgFilter.import", "{}");

/// The words of the errors at the readers' own limits.
const SVG_LIMIT: &str = "the SVG expands to more than";
const CDR_LIMIT: &str = "past the chunk count limit";
const AFFINITY_LIMIT: &str = "too many layers";
const TXT_LIMIT: &str = "the text file is too large";
const RTF_LIMIT: &str = "too many paragraphs or formatting changes";
const DOCX_LIMIT: &str = "too much text or formatting";
const ASE_LIMIT: &str = "colors and groups";

/// Many small parts.
const SMALL: (usize, usize) = (500, 512_000);
/// Parts that are long themselves: stacks of nested parts, layers, styles.
const LONG: (usize, usize) = (50, 51_200);
/// Rows of a picture.
const ROWS: (usize, usize) = (64, 16_384);

/// The cases this build can make and read.
pub fn available() -> impl Iterator<Item = &'static Case> {
    CASES.iter().filter(|c| dwg::DECODES || !matches!(c.reader, Reader::Open(name) if name.ends_with(".dwg")))
}

static CASES: &[Case] = &[
    open("vectorcraft: paths", "a.vectorcraft", files::native_rects, SMALL, 40),
    open("vectorcraft: layers", "a.vectorcraft", files::native_layers, (50, 12_800), 40),
    open("vectorcraft: nested groups", "a.vectorcraft", files::native_nested_groups, (8, 8192), 40),
    open("vectorcraft: swatches", "a.vectorcraft", files::native_swatches, SMALL, 40),
    open("svg: paths", "a.svg", files::svg_paths, SMALL, 250),
    open("svg: one long path", "a.svg", files::svg_long_path, SMALL, 250),
    open("svg: nested groups", "a.svg", files::svg_nested_groups, (8, 8192), 250),
    open("svg: one shape used many times", "a.svg", files::svg_uses, SMALL, 250).refused(SVG_LIMIT),
    open("svg: gradients", "a.svg", files::svg_gradients, SMALL, 250),
    open("svg: patterns", "a.svg", files::svg_patterns, SMALL, 250).refused(SVG_LIMIT),
    open("svg: text spans", "a.svg", files::svg_text_spans, SMALL, 250),
    open("svg: long names", "a.svg", files::svg_long_names, SMALL, 250).refused(SVG_LIMIT),
    open("svg: style rules", "a.svg", files::svg_style_rules, SMALL, 250),
    open("svg: one long style value", "a.svg", files::svg_long_style, SMALL, 250),
    open("svgz: paths", "a.svgz", files::svgz_paths, SMALL, 700),
    open("pdf: paths", "a.pdf", files::pdf_paths, SMALL, 200),
    open("pdf: one long path", "a.pdf", files::pdf_long_path, SMALL, 200),
    open("pdf: one form drawn many times", "a.pdf", files::pdf_forms, SMALL, 200),
    open("pdf: forms", "a.pdf", files::pdf_many_forms, SMALL, 200),
    open("pdf: text", "a.pdf", files::pdf_text, SMALL, 200),
    open("pdf: nested clips", "a.pdf", files::pdf_nested_clips, LONG, 200),
    open("pdf: pages", "a.pdf", files::pdf_pages, LONG, 200),
    open("ai: paths", "a.ai", files::ai_paths, SMALL, 250),
    open("ai: one long path", "a.ai", files::ai_long_path, SMALL, 250),
    open("ai: layers", "a.ai", files::ai_layers, LONG, 250),
    open("ai: nested groups", "a.ai", files::ai_nested_groups, LONG, 250),
    open("eps: paths", "a.eps", files::eps_paths, SMALL, 350),
    open("eps: one long path", "a.eps", files::eps_long_path, SMALL, 350),
    open("eps: one procedure called many times", "a.eps", files::eps_calls, SMALL, 350),
    open("eps: names", "a.eps", files::eps_names, SMALL, 350),
    open("emf: rectangles", "a.emf", files::emf_rects, SMALL, 200),
    open("emf: brushes", "a.emf", files::emf_brushes, SMALL, 200),
    open("emf: one long line", "a.emf", files::emf_long_line, SMALL, 200),
    open("wmf: rectangles", "a.wmf", files::wmf_rects, SMALL, 350),
    open("wmf: brushes", "a.wmf", files::wmf_brushes, SMALL, 350),
    open("pict: rectangles", "a.pict", files::pict_rects, SMALL, 250),
    open("cgm: lines", "a.cgm", files::cgm_lines, SMALL, 450),
    open("cdr: rectangles", "a.cdr", files::cdr_rects, SMALL, 60).refused(CDR_LIMIT),
    open("cdr: nested groups", "a.cdr", files::cdr_nested_groups, LONG, 60).refused(CDR_LIMIT),
    open("cmx: squares", "a.cmx", files::cmx_squares, SMALL, 80),
    // The file is compressed, and its parts are alike.
    open("freehand: paths", "a.fh10", files::freehand_paths, (200, 12_800), 200),
    open("freehand: one path named many times", "a.fh10", files::freehand_shared_path, (200, 12_800), 150_000),
    open("freehand: long text", "a.fh8", files::freehand_long_text, (200, 12_800), 40),
    open("affinity: rectangles", "a.afdesign", files::affinity_rects, SMALL, 60).refused(AFFINITY_LIMIT),
    open("affinity: long text", "a.afdesign", files::affinity_long_text, SMALL, 60),
    open("dxf: lines", "a.dxf", files::dxf_lines, SMALL, 150),
    open("dxf: one long polyline", "a.dxf", files::dxf_long_polyline, SMALL, 150),
    open("dxf: layers", "a.dxf", files::dxf_layers, SMALL, 150),
    open("dxf: one block inserted many times", "a.dxf", files::dxf_inserts, SMALL, 150),
    open("dxf: text", "a.dxf", files::dxf_text, SMALL, 150),
    open("dwg: lines", "a.dwg", files::dwg_lines, SMALL, 300),
    open("dwg: one block inserted many times", "a.dwg", files::dwg_inserts, SMALL, 300),
    open("hpgl: lines", "a.plt", files::hpgl_lines, SMALL, 300),
    open("hpgl: one long line", "a.plt", files::hpgl_long_line, SMALL, 300),
    open("psd: layers", "a.psd", files::psd_layers, (10, 640), 40),
    // A document keeps a PNG, JPEG, GIF or WebP picture as it is, so those cases read only what comes
    // before its pixels. TIFF and BMP pixels are decoded.
    open("png: rows", "a.png", files::png_rows, ROWS, 20),
    open("png: text chunks", "a.png", files::png_text_chunks, SMALL, 20),
    open("jpeg: rows", "a.jpg", files::jpeg_rows, ROWS, 20),
    open("jpeg: comments", "a.jpg", files::jpeg_comments, SMALL, 20),
    open("tiff: rows", "a.tif", files::tiff_rows, ROWS, 20),
    open("bmp: rows", "a.bmp", files::bmp_rows, ROWS, 20),
    open("gif: rows", "a.gif", files::gif_rows, ROWS, 20),
    open("webp: rows", "a.webp", files::webp_rows, ROWS, 20),
    run("txt: paragraphs", (PLACE, r#"{"name": "a.txt"}"#), files::plain_text, SMALL, 60).refused(TXT_LIMIT),
    run("rtf: paragraphs", (PLACE, r#"{"name": "a.rtf"}"#), files::rtf_paragraphs, SMALL, 200).refused(RTF_LIMIT),
    run("rtf: runs", (PLACE, r#"{"name": "a.rtf"}"#), files::rtf_runs, SMALL, 400).refused(RTF_LIMIT),
    run("docx: paragraphs", (PLACE, r#"{"name": "a.docx"}"#), files::docx_paragraphs, SMALL, 60).refused(DOCX_LIMIT),
    run("docx: runs", (PLACE, r#"{"name": "a.docx"}"#), files::docx_runs, SMALL, 60).refused(DOCX_LIMIT),
    // The reader keeps the first 4096 styles and still parses the rest, which the larger files measure.
    run("docx: styles", (PLACE, r#"{"name": "a.docx"}"#), files::docx_styles, LONG, 60),
    run("ase: colors", (SWATCHES, r#"{"name": "a.ase"}"#), files::ase_colors, SMALL, 60).refused(ASE_LIMIT),
    run("ase: groups", (SWATCHES, r#"{"name": "a.ase"}"#), files::ase_groups, SMALL, 60).refused(ASE_LIMIT),
    run("gpl: colors", (SWATCHES, r#"{"name": "a.gpl"}"#), files::gpl_colors, SMALL, 60),
    run("acb: colors", (SWATCHES, r#"{"name": "a.acb"}"#), files::acb_colors, (500, 32_000), 60),
    run("brush library: brushes", ("brush.loadLibrary", r#"{"name": "a.vectorcraft"}"#), files::native_brushes, SMALL, 120),
    run("graphic style library: styles", ("graphicStyle.loadLibrary", r#"{"name": "a.vectorcraft"}"#), files::native_styles, SMALL, 60),
    // A document holds 64 filters.
    Case { name: "svg filters: filters", reader: SVG_FILTERS, file: files::svg_filters, start: 16, most: 64, memory: 60, limit: None },
    run("shortcut set: entries", ("shortcutSet.read", "{}"), files::shortcut_entries, (300, 19_200), 120),
    run("action set: steps", ("actionSet.read", "{}"), files::action_steps, (500, 32_000), 60),
    run("data sets: rows", ("dataset.import", "{}"), files::data_set_rows, (250, 1000), 60),
    run("variable library: data sets", ("variable.loadLibrary", "{}"), files::variable_library, (250, 1000), 60),
    run("dictionary: words", ("text.spelling.importDictionary", r#"{"preview": true}"#), files::dictionary_words, (500, 8000), 60),
];
