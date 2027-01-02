//! The table of `cargo xtask reader-growth`: for each reader, files made of repeated parts, and the
//! most memory the reader may hold for each byte of the file.
//!
//! To check another reader or another kind of file, write its builder in `files.rs` (pictures, fonts
//! and materials in `pictures.rs`, `.doc` files in `word.rs`, presets in `presets.rs`) and add a row
//! here. A case that fails is fixed first and added after.

use serde_json::{Value, json};
use vectorcraft_doc::Document;
use vectorcraft_engine::{Session, cmd, cmd::fileio, dwg};
use vectorcraft_text::FontDb;

use crate::{files, pictures, presets, word};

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
    /// File › Open's reader, given the file under this name, then the decoder that drawing the
    /// document runs: the document keeps the picture as the file has it.
    Pixels(&'static str),
    /// The reader of font files, in a database that holds only the bundled fonts.
    Font,
    /// Graph Data's reader of a text file.
    GraphData,
}

/// What a read gave, kept until the measuring is over.
pub enum Output {
    Document(Box<Document>),
    Result(Box<Session>, Value),
    /// The bytes of a picture's pixels.
    Pixels(Vec<u8>),
    /// How many font faces were added, and the database that holds them.
    Faces(usize, Box<FontDb>),
}

impl Output {
    /// How much was read: the bytes of the saved document and of the command's result, the bytes of
    /// the pixels, or the number of font faces. The document is saved without indentation, which a
    /// saved file has only up to a number of objects.
    pub fn size(&self) -> usize {
        let saved = |d: &Document| vectorcraft_format::save(d, false).len();
        match self {
            Self::Document(d) => saved(d),
            Self::Result(s, v) => v.to_string().len() + s.doc().map_or(0, |d| saved(&d.doc)),
            Self::Pixels(p) => p.len(),
            Self::Faces(added, _) => *added,
        }
    }
}

impl Reader {
    /// Everything a read of `bytes` needs, made ahead of it: only the call of what this gives is
    /// measured.
    pub fn prepare(self, bytes: Vec<u8>) -> Box<dyn FnOnce() -> Result<Output, String>> {
        match self {
            Self::Open(name) => Box::new(move || Ok(Output::Document(Box::new(opened(name, &bytes)?)))),
            Self::Pixels(name) => Box::new(move || {
                let doc = opened(name, &bytes)?;
                let picture = doc.images.values().next().ok_or("the document has no picture")?;
                let (_, _, pixels) = picture.rgba().ok_or("the picture's pixels weren't decoded")?;
                Ok(Output::Pixels(pixels))
            }),
            Self::Font => {
                let fonts = Box::new(FontDb::with_font_dirs(vec![]));
                // The number of its faces follows the tag and the version of a collection.
                let faces = u32::from_be_bytes(bytes[8..12].try_into().unwrap()) as usize;
                Box::new(move || match fonts.add_font(bytes) {
                    added if added == faces => Ok(Output::Faces(added, fonts)),
                    added => Err(format!("{added} of {faces} faces were added")),
                })
            }
            Self::GraphData => {
                let s = Box::new(Session::new());
                Box::new(move || {
                    let grid = cmd::graph_grid_from_text(&cmd::graph_data_text(&bytes));
                    Ok(Output::Result(s, cmd::graph_data_from_grid(&grid)))
                })
            }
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

/// The document that File › Open reads from `bytes` under `name`, or why the parts a case repeats
/// weren't read.
fn opened(name: &str, bytes: &[u8]) -> Result<Document, String> {
    let l = fileio::load(name, bytes).map_err(|e| e.to_string())?;
    if stands_in(&l, bytes) {
        return Err(format!("{name} opened from another part of the file: {}", l.warnings.join("; ")));
    }
    // The readers that keep a part of a file say in a warning that the rest is missing.
    let missing = ["limit", "truncated", "ends early", "left out"];
    if let Some(cut) = l.warnings.iter().find(|w| missing.iter().any(|said| w.contains(said))) {
        return Err(format!("{name} opened in part: {cut}"));
    }
    Ok(l.doc)
}

/// Checks whether the file opened from another part of the file. This includes previews such as
/// the reduced `.pcraft` preview, PDF pages in `.ai` files, and merged images in PSD files.
fn stands_in(l: &fileio::Loaded, bytes: &[u8]) -> bool {
    // A legacy `.ai` file is a PostScript program, with no editing data beside it. The PSD fixture has
    // a layer named "Layer 0" even when it has only one part.
    l.preview_only
        || l.eps_preview
        || (l.format.id == "ai" && !l.editing_data && !bytes.starts_with(b"%!"))
        || (l.format.id == "pcraft" && l.warnings.iter().any(|w| w.contains(" preview of this ") && w.contains(" pixel .pcraft document was read:")))
        || (l.format.id == "psd" && !l.doc.layers.iter().any(|layer| layer.name.as_deref() == Some("Layer 0")))
        || l.warnings.iter().any(|w| w.contains("opened as its merged image") || w.contains("layers weren't read"))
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

const fn pixels(name: &'static str, as_file: &'static str, file: File, parts: (usize, usize), memory: usize) -> Case {
    Case { name, reader: Reader::Pixels(as_file), file, start: parts.0, most: parts.1, memory, limit: None }
}

const fn run(name: &'static str, command: (&'static str, &'static str), file: File, parts: (usize, usize), memory: usize) -> Case {
    Case { name, reader: Reader::Command(command.0, command.1), file, start: parts.0, most: parts.1, memory, limit: None }
}

const PLACE: &str = "file.place";
const SWATCHES: &str = "swatch.library.load";
const MATERIAL: &str = "material.import";
pub const SVG_FILTERS: Reader = Reader::Command("svgFilter.import", "{}");

/// The words of the errors at the readers' own limits.
const SVG_LIMIT: &str = "the SVG expands to more than";
const CDR_LIMIT: &str = "past the chunk count limit";
const AFFINITY_LIMIT: &str = "too many layers";
const RTF_LIMIT: &str = "too many paragraphs or formatting changes";
/// What more than one chunk of a file asks for, which the tests don't say is free.
const MEMORY_LIMIT: &str = "there isn't enough memory";
const ASE_LIMIT: &str = "colors and groups";

/// Many small parts.
const SMALL: (usize, usize) = (500, 512_000);
/// Shapes of a metafile, of which 200,000 are read.
const SHAPES: (usize, usize) = (500, 128_000);
/// Parts that are long themselves: stacks of nested parts, layers, styles.
const LONG: (usize, usize) = (50, 51_200);
/// The points of one line, which are quick to read. An EMF record of more than 2,000,000 is left out.
const POINTS: (usize, usize) = (480, 1_966_080);
/// Paragraphs or runs of a `.doc` file. The reader takes 100,000 per 4 MiB chunk, and each test file fits in one chunk.
const WORD_PARTS: (usize, usize) = (375, 96_000);
/// Rows of a picture. The formats number at most 65,535.
const ROWS: (usize, usize) = (60, 61_440);
/// Rows of a picture that the document stores as PNG. From 32 MiB of samples on, another writer makes
/// that PNG in more time and fewer bytes, so all the pictures stay below that. Those of
/// `LARGE_ROWS` are all above it.
const STORED_ROWS: (usize, usize) = (30, 30_720);
/// Rows of [`pictures::tga_wide_rows`], whose smallest file has 32.8 MiB of samples.
const LARGE_ROWS: (usize, usize) = (1400, 5600);
/// Presets, of which the readers of most kinds take 1,000 from a file.
const PRESETS: (usize, usize) = (250, 1000);
/// Rows of a picture whose format has fewer of them, or whose decoder takes longer for each.
const FEWER_ROWS: (usize, usize) = (60, 15_360);

/// The cases this build can make and read.
pub fn available() -> impl Iterator<Item = &'static Case> {
    CASES.iter().filter(|c| match c.reader {
        Reader::Open(name) if name.ends_with(".dwg") => dwg::DECODES,
        Reader::Open(name) if name.ends_with(".heic") => cfg!(feature = "heif"),
        Reader::Open(name) if name.ends_with(".avif") => cfg!(feature = "avif"),
        _ => true,
    })
}

static CASES: &[Case] = &[
    open("vectorcraft: paths", "a.vectorcraft", files::native_rects, SMALL, 40),
    open("vectorcraft: layers", "a.vectorcraft", files::native_layers, LONG, 40),
    open("vectorcraft: nested groups", "a.vectorcraft", files::native_nested_groups, (8, 8192), 40),
    open("vectorcraft: swatches", "a.vectorcraft", files::native_swatches, SMALL, 40),
    open("svg: paths", "a.svg", files::svg_paths, SMALL, 250),
    open("svg: one long path", "a.svg", files::svg_long_path, POINTS, 250),
    open("svg: nested groups", "a.svg", files::svg_nested_groups, (8, 8192), 250),
    open("svg: one shape used many times", "a.svg", files::svg_uses, SMALL, 250).refused(SVG_LIMIT),
    open("svg: gradients", "a.svg", files::svg_gradients, SMALL, 250),
    open("svg: patterns", "a.svg", files::svg_patterns, SMALL, 250).refused(SVG_LIMIT),
    open("svg: text spans", "a.svg", files::svg_text_spans, SMALL, 250),
    open("svg: HTML labels", "a.svg", files::svg_html_labels, SMALL, 250),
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
    open("legacy ai: paths", "a.ai", files::legacy_ai_paths, SMALL, 350),
    open("legacy ai: layers", "a.ai", files::legacy_ai_layers, LONG, 350),
    open("legacy ai: paths of a program that runs", "a.ai", files::legacy_ai_run, SMALL, 350),
    open("legacy ai: paths this app wrote", "a.ai", files::legacy_ai_written, SMALL, 350),
    open("eps: paths", "a.eps", files::eps_paths, SMALL, 350),
    open("eps: one long path", "a.eps", files::eps_long_path, SMALL, 350),
    open("eps: one procedure called many times", "a.eps", files::eps_calls, SMALL, 350),
    open("eps: names", "a.eps", files::eps_names, SMALL, 350),
    open("emf: rectangles", "a.emf", files::emf_rects, SHAPES, 200),
    open("emf: brushes", "a.emf", files::emf_brushes, SHAPES, 200),
    open("emf: one long line", "a.emf", files::emf_long_line, POINTS, 200),
    open("emf+: rectangles", "a.emf", files::emf_plus_rects, SHAPES, 200),
    open("wmf: rectangles", "a.wmf", files::wmf_rects, SHAPES, 350),
    open("wmf: brushes", "a.wmf", files::wmf_brushes, SHAPES, 350),
    open("pict: rectangles", "a.pict", files::pict_rects, SHAPES, 250),
    open("cgm: lines", "a.cgm", files::cgm_lines, SMALL, 450),
    open("cdr: rectangles", "a.cdr", files::cdr_rects, SMALL, 60).refused(CDR_LIMIT),
    open("cdr: nested groups", "a.cdr", files::cdr_nested_groups, LONG, 60).refused(CDR_LIMIT),
    open("cmx: squares", "a.cmx", files::cmx_squares, SMALL, 80),
    // The file is compressed, and its parts are alike.
    open("freehand: paths", "a.fh10", files::freehand_paths, (200, 12_800), 200),
    open("freehand: one path named many times", "a.fh10", files::freehand_shared_path, (200, 12_800), 600_000),
    // A block of text holds 65,535 letters.
    open("freehand: long text", "a.fh8", files::freehand_long_text, (200, 12_800), 200),
    open("affinity: rectangles", "a.afdesign", files::affinity_rects, SMALL, 60).refused(AFFINITY_LIMIT),
    // A text's first 1,048,576 characters are read.
    open("affinity: long text", "a.afdesign", files::affinity_long_text, (50, 204_800), 60),
    open("dxf: lines", "a.dxf", files::dxf_lines, SMALL, 150),
    open("dxf: one long polyline", "a.dxf", files::dxf_long_polyline, SMALL, 150),
    open("dxf: layers", "a.dxf", files::dxf_layers, SMALL, 150),
    open("dxf: one block inserted many times", "a.dxf", files::dxf_inserts, SMALL, 150),
    open("dxf: text", "a.dxf", files::dxf_text, SMALL, 150),
    open("dwg: lines", "a.dwg", files::dwg_lines, SMALL, 300),
    open("dwg: one block inserted many times", "a.dwg", files::dwg_inserts, SMALL, 300),
    open("hpgl: lines", "a.plt", files::hpgl_lines, SMALL, 300),
    open("hpgl: one long line", "a.plt", files::hpgl_long_line, SMALL, 300),
    open("psd: layers", "a.psd", files::psd_layers, (10, 10_240), 40),
    // A document keeps a PNG, JPEG, GIF or WebP picture as it is, so opening one reads only what comes
    // before its pixels. The other formats are decoded to open them.
    pixels("png: rows", "a.png", pictures::png_rows, ROWS, 20),
    open("png: text chunks", "a.png", pictures::png_text_chunks, SMALL, 20),
    pixels("jpeg: rows", "a.jpg", pictures::jpeg_rows, ROWS, 40),
    open("jpeg: comments", "a.jpg", pictures::jpeg_comments, POINTS, 20),
    open("tiff: rows", "a.tif", pictures::tiff_rows, STORED_ROWS, 20),
    open("bmp: rows", "a.bmp", pictures::bmp_rows, STORED_ROWS, 20),
    pixels("gif: rows", "a.gif", pictures::gif_rows, ROWS, 40),
    pixels("webp: rows", "a.webp", pictures::webp_rows, FEWER_ROWS, 20),
    open("tga: rows", "a.tga", pictures::tga_rows, STORED_ROWS, 20),
    // The file is run-length encoded.
    open("tga: rows of a large picture", "a.tga", pictures::tga_wide_rows, LARGE_ROWS, 400),
    open("pcx: rows", "a.pcx", pictures::pcx_rows, STORED_ROWS, 20),
    open("pxr: rows", "a.pxr", pictures::pxr_rows, STORED_ROWS, 20),
    open("jpeg xl: rows", "a.jxl", pictures::jxl_rows, FEWER_ROWS, 40),
    // The files of these are far smaller than their pixels: a tile takes from 100 to 1,000 bytes. The
    // sizes stay below 32 MiB of samples, as those of `STORED_ROWS` do.
    open("jpeg 2000: tiles", "a.j2k", pictures::jp2_tiles, (7, 448), 200),
    open("heif: tiles", "a.heic", pictures::heif_tiles, (3, 192), 3000),
    open("avif: tiles", "a.avif", pictures::avif_tiles, (3, 192), 3000),
    open("pcraft: tiles", "a.pcraft", pictures::pcraft_tiles, (7, 112), 40_000),
    // At most 256 faces of a collection are read.
    Case { name: "font: faces", reader: Reader::Font, file: pictures::font_faces, start: 4, most: 256, memory: 20, limit: None },
    run("txt: paragraphs", (PLACE, r#"{"name": "a.txt"}"#), files::plain_text, SMALL, 60).refused(MEMORY_LIMIT),
    run("rtf: paragraphs", (PLACE, r#"{"name": "a.rtf"}"#), files::rtf_paragraphs, SMALL, 200).refused(RTF_LIMIT),
    run("rtf: runs", (PLACE, r#"{"name": "a.rtf"}"#), files::rtf_runs, SMALL, 400).refused(RTF_LIMIT),
    run("docx: paragraphs", (PLACE, r#"{"name": "a.docx"}"#), files::docx_paragraphs, SMALL, 60).refused(MEMORY_LIMIT),
    run("docx: runs", (PLACE, r#"{"name": "a.docx"}"#), files::docx_runs, SMALL, 60).refused(MEMORY_LIMIT),
    // The reader keeps the first 4096 styles and still parses the rest, which the larger files measure.
    run("docx: styles", (PLACE, r#"{"name": "a.docx"}"#), files::docx_styles, LONG, 60).refused("parts of the file were left out"),
    run("doc: paragraphs", (PLACE, r#"{"name": "a.doc"}"#), word::paragraphs, WORD_PARTS, 60),
    run("doc: runs", (PLACE, r#"{"name": "a.doc"}"#), word::runs, WORD_PARTS, 250),
    // A document grows with the maps of a material, and not with the nodes beside it.
    run("glb: picture rows and nodes", (MATERIAL, r#"{"name": "a.glb"}"#), pictures::glb_material, ROWS, 60),
    run("materialx: picture rows and nodes", (MATERIAL, r#"{"name": "a.zip"}"#), pictures::materialx_material, ROWS, 60),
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
    run("flattener presets: presets", ("flattener.presets.import", "{}"), presets::flattener, SMALL, 60),
    run("flattener presets: presets of one name", ("flattener.presets.import", "{}"), presets::flattener_of_one_name, SMALL, 60),
    run("print presets: presets", ("print.presets.import", "{}"), presets::print, PRESETS, 60),
    run("pdf presets: presets", ("pdf.preset.import", "{}"), presets::pdf, PRESETS, 60),
    run("perspective presets: presets", ("perspective.presets.import", "{}"), presets::perspective, PRESETS, 60),
    run("screen export presets: presets", ("document.exportPresets.import", "{}"), presets::screen_export, PRESETS, 60),
    run("trace presets: presets", ("imageTrace.presets.import", "{}"), presets::trace, PRESETS, 60),
    // A document holds 256 of these fonts and of these sets.
    run("composite fonts: fonts", ("type.compositeFonts.import", "{}"), presets::composite_fonts, (64, 256), 60),
    run("mojikumi sets: sets", ("type.mojikumiSets.import", "{}"), presets::mojikumi_sets, (64, 256), 60),
    run("data sets: rows", ("dataset.import", "{}"), files::data_set_rows, (250, 1000), 60),
    run("variable library: data sets", ("variable.loadLibrary", "{}"), files::variable_library, (250, 1000), 60),
    // A graph holds 10,000 rows.
    Case { name: "graph data: rows", reader: Reader::GraphData, file: files::graph_rows, start: 625, most: 10_000, memory: 60, limit: None },
    run("dictionary: words", ("text.spelling.importDictionary", r#"{"preview": true}"#), files::dictionary_words, (500, 8000), 60),
];
