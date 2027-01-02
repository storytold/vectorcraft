//! Label printing: `labelPrint.preview` draws an artboard or the selection as the dots of a label
//! ([`vectorcraft_label_print`]), and `labelPrint.dryRun` gives the job that prints it as text and
//! bytes. Neither changes the document or talks to a printer. [`made`] and [`program`] give the
//! Print Label dialog the picture it shows and the job that prints that picture.

use serde_json::{Value, json};
use vectorcraft_doc::Document;
use vectorcraft_label_print::{self as label, Bitmap, Gray, Job, Language, Options, Size, Stock, Turn};
use vectorcraft_render::encode::quantize::{Dither, PaletteOptions, Reduction, quantize};

use super::fileio::{OutputCrops, check_images_in, encode_with_warnings_and_base, selected_artwork};
use super::links::LinkBase;
use super::panelcmds::artboard_at;
use super::{CommandSpec, Result, Session, bad, cmd, given, has_doc, index_opt, number_or, switch_or, text_param};

const PREVIEW: &str = "labelPrint.preview";
const DRY_RUN: &str = "labelPrint.dryRun";

/// The warning when TSPL labels may be separate and their length is not given.
pub const NO_LENGTH: &str = "Enter the label's length when the labels are separate: the printer is told that each label is as long as the picture.";
/// The most dots across that many ESC/POS printers take.
const RECEIPT_DOTS: u32 = 1024;
/// The warning when an ESC/POS label is wider than [`RECEIPT_DOTS`].
pub const WIDE_RECEIPT: &str = "Many receipt printers take at most 1,024 dots across.";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "labelPrint.preview",
            "Preview Label",
            [],
            None,
            "{language?: \"tspl\"|\"zpl\"|\"escpos\" (default tspl: the language the printer reads), dpi?: 100–1200 (default 203; 203, 300 and 600 stand for print heads of 8, 12 and 24 dots per mm), width?: 3–2000 mm across the roll (default 50), length?: 3–2000 mm along the roll (default: as long as the picture), selection?: bool (the selected objects instead of an artboard), artboard?: index (default: the active artboard), size?: \"fit\"|\"actual\" (default fit: as large as the label takes; art that does not fit at its actual size is an error), turn?: 0|90|180|270 degrees clockwise (default 0), dither?: \"none\"|\"diffusion\"|\"pattern\" (default diffusion; none prints what is darker than threshold), threshold?: 1–255 (default 128; with dither none), copies?: 1–1000 (default 1), darkness?: 0–30 (for tspl at most 15; for zpl it also sets the printer's relative darkness to 0; default: as the printer is set; escpos has none), stock?: \"gap\"|\"continuous\" (default: as the printer is set; escpos has none), gap?: 0.5–25 mm between labels (default 2; tspl with stock gap), image?: bool (give the dots as a PNG in dataBase64)} the dots that the label prints → {language, width, length (dots), black (dots that print), warnings, dataBase64?}",
            has_doc,
            preview
        ),
        cmd!(
            query "labelPrint.dryRun",
            "Dry Run Label",
            [],
            None,
            "{…the keys of labelPrint.preview but image, data?: bool (give the job's bytes in dataBase64)} the job that Print Label would send, as text, one command per line with the data of a picture as its size; nothing is sent → {language, transcript, bytes, width, length (dots), warnings, dataBase64?}; an error when the label is blank",
            has_doc,
            dry_run
        ),
    ]
}

/// A label made from the document.
pub struct Made {
    /// The dots it prints.
    pub label: Bitmap,
    options: Options,
    /// What the drawing left out or changed.
    pub warnings: Vec<String>,
}

/// The label that `p` (the keys of labelPrint.preview) asks for.
pub fn made(s: &Session, p: &Value) -> Result<Made> {
    made_for(s, p, PREVIEW)
}

/// The job that prints `made` as many times as `p` asks for (`copies`): what the Print Label dialog's
/// Send sends. Not a command, so automation can preview a label but not send one to a printer.
pub fn program(made: &Made, p: &Value) -> Result<Job> {
    let copies = options(p, DRY_RUN)?.copies;
    label::job(&made.label, &Options { copies, ..made.options.clone() }).map_err(|e| bad(DRY_RUN, e.to_string()))
}

/// What labelPrint.dryRun returns for `made` and its `job`, but for the job's bytes.
pub fn described(made: &Made, job: &Job) -> Value {
    json!({
        "language": made.options.language.id(),
        "transcript": job.transcript(),
        "bytes": job.bytes().len(),
        "width": made.label.width(),
        "length": made.label.length(),
        "warnings": made.warnings,
    })
}

fn preview(s: &mut Session, p: &Value) -> Result<Value> {
    let image = switch_or(p, "image", false, PREVIEW)?;
    let Made { label, options, mut warnings } = made(s, p)?;
    if label.black() == 0 {
        warnings.push(label::Error::Blank.to_string());
    }
    let mut out = json!({
        "language": options.language.id(),
        "width": label.width(),
        "length": label.length(),
        "black": label.black(),
        "warnings": warnings,
    });
    if image {
        out["dataBase64"] = json!(vectorcraft_format::base64_encode(&png(&label)?));
    }
    Ok(out)
}

fn dry_run(s: &mut Session, p: &Value) -> Result<Value> {
    if given(p, "image").is_some() {
        return Err(bad(DRY_RUN, "`image` is for labelPrint.preview: this command gives the job, with `data` its bytes too"));
    }
    let data = switch_or(p, "data", false, DRY_RUN)?;
    let made = made_for(s, p, DRY_RUN)?;
    let job = program(&made, p)?;
    let mut out = described(&made, &job);
    if data {
        out["dataBase64"] = json!(vectorcraft_format::base64_encode(job.bytes()));
    }
    Ok(out)
}

/// The dots of `label` as a PNG, a pixel a dot.
fn png(label: &Bitmap) -> Result<Vec<u8>> {
    let dots = image::GrayImage::from_fn(label.width(), label.length(), |x, y| image::Luma([if label.dot(x, y) { 0 } else { 255 }]));
    let mut out = std::io::Cursor::new(Vec::new());
    dots.write_to(&mut out, image::ImageFormat::Png).map_err(|e| bad(PREVIEW, e.to_string()))?;
    Ok(out.into_inner())
}

/// How the grays of the art become dots.
#[derive(Clone, Copy)]
enum Tone {
    /// What is darker than the threshold prints.
    Threshold(u8),
    Dither(Dither),
}

/// The value of `key` among `all`, by its id.
fn choice<T: Copy>(p: &Value, key: &str, all: &[(&str, T)], cmd: &str) -> Result<Option<T>> {
    let Some(id) = text_param(p, key, cmd)? else { return Ok(None) };
    all.iter().find(|(known, _)| *known == id).map(|(_, v)| Some(*v)).ok_or_else(|| {
        let ids: Vec<String> = all.iter().map(|(known, _)| format!("{known:?}")).collect();
        bad(cmd, format!("`{key}` must be one of {}, not {id:?}", ids.join(", ")))
    })
}

fn tone(p: &Value, cmd: &str) -> Result<Tone> {
    let dithers = [("none", Dither::None), ("diffusion", Dither::Diffusion), ("pattern", Dither::Pattern)];
    let dither = choice(p, "dither", &dithers, cmd)?.unwrap_or(Dither::Diffusion);
    let threshold = match index_opt(p, "threshold", cmd)? {
        None => label::DEFAULT_THRESHOLD,
        Some(n) => u8::try_from(n)
            .ok()
            .filter(|n| label::THRESHOLD.contains(n))
            .ok_or_else(|| bad(cmd, format!("`threshold` must be from {} to {}", label::THRESHOLD.start(), label::THRESHOLD.end())))?,
    };
    Ok(if dither == Dither::None { Tone::Threshold(threshold) } else { Tone::Dither(dither) })
}

/// The label options `p` gives, its omitted values at their defaults.
fn options(p: &Value, cmd: &str) -> Result<Options> {
    let d = Options::default();
    let degrees = number_or(p, "turn", 0.0, cmd)?;
    let whole = |key: &str| -> Result<Option<u32>> { Ok(index_opt(p, key, cmd)?.map(|n| u32::try_from(n).unwrap_or(u32::MAX))) };
    Ok(Options {
        language: choice(p, "language", &Language::ALL.map(|l| (l.id(), l)), cmd)?.unwrap_or(d.language),
        dpi: number_or(p, "dpi", d.dpi, cmd)?,
        width_mm: number_or(p, "width", d.width_mm, cmd)?,
        length_mm: given(p, "length").map(|_| number_or(p, "length", 0.0, cmd)).transpose()?,
        size: choice(p, "size", &[("fit", Size::Fit), ("actual", Size::Actual)], cmd)?.unwrap_or(d.size),
        turn: Turn::from_degrees(degrees).ok_or_else(|| bad(cmd, "`turn` must be 0, 90, 180 or 270"))?,
        copies: whole("copies")?.unwrap_or(d.copies),
        darkness: whole("darkness")?.map(|n| u8::try_from(n).unwrap_or(u8::MAX)),
        stock: choice(p, "stock", &Stock::ALL.map(|v| (v.id(), v)), cmd)?,
        gap_mm: number_or(p, "gap", d.gap_mm, cmd)?,
    })
}

/// The art to print, as a document with one artboard, and that artboard's size: an artboard, or the
/// selection in the size of what prints of it, also art of a symbol or an opacity mask that is being
/// edited. Only the layers that print are in it.
fn art(s: &Session, p: &Value, cmd: &str) -> Result<(Document, craft_geom::Rect)> {
    let st = s.doc()?;
    let mut doc = (*st.doc).clone();
    vectorcraft_pdf::keep_layers(&mut doc.layers, vectorcraft_pdf::PrintLayers::VisiblePrintable);
    if switch_or(p, "selection", false, cmd)? {
        if given(p, "artboard").is_some() {
            return Err(bad(cmd, "give `selection` or `artboard`, not both"));
        }
        let mut ids = selected_artwork(s)?;
        let selected = !ids.is_empty();
        ids.retain(|id| doc.node(*id).is_some());
        if selected && ids.is_empty() {
            return Err(bad(cmd, "the selected art is on layers that do not print"));
        }
        let isolated = OutputCrops::of(&doc, &ids, LinkBase::of(st)).isolated(&ids, "Selection");
        let (mut doc, area) = isolated.ok_or_else(|| bad(cmd, "select something to print"))?;
        // Output leaves out the layer on which a symbol or an opacity mask is edited. Here it holds
        // the selected art, so it prints as any other layer does.
        doc.mask_edit = None;
        doc.symbol_edit = None;
        return Ok((doc, area));
    }
    let index = artboard_at(&st.doc, p, "artboard", cmd)?.unwrap_or_else(|| super::cutjob::active_artboard(st));
    let board = st.doc.artboards.get(index).ok_or_else(|| bad(cmd, "the document has no artboard"))?;
    doc.artboards = vec![board.clone()];
    Ok((doc, board.rect))
}

fn made_for(s: &Session, p: &Value, cmd: &str) -> Result<Made> {
    let (options, tone) = (options(p, cmd)?, tone(p, cmd)?);
    // The label shows the linked files as they were read to measure the selection.
    let _output = vectorcraft_doc::placed_document::OutputReads::begin();
    let (doc, area) = art(s, p, cmd)?;
    let layout = options.layout(area.width(), area.height()).map_err(|e| bad(cmd, e.to_string()))?;
    let base = LinkBase::of(s.doc()?);
    let drawn = json!({ "ppi": layout.scale * 72.0, "background": "white", "artboard": 0 });
    check_images_in(cmd, "png", &doc, base, &drawn)?;
    let (png, mut warnings) = encode_with_warnings_and_base(&doc, "png", &drawn, base)?;
    if options.language == Language::Tspl && options.stock != Some(Stock::Continuous) && options.length_mm.is_none() {
        warnings.push(NO_LENGTH.to_string());
    }
    if options.language == Language::EscPos && layout.width > RECEIPT_DOTS {
        warnings.push(WIDE_RECEIPT.to_string());
    }
    let pixels = image::load_from_memory_with_format(&png, image::ImageFormat::Png).map_err(|e| bad(cmd, e.to_string()))?.into_luma8();
    let gray = dots(pixels, tone).ok_or_else(|| bad(cmd, "the label could not be drawn"))?;
    let threshold = match tone {
        Tone::Threshold(t) => t,
        Tone::Dither(_) => label::DEFAULT_THRESHOLD,
    };
    Ok(Made { label: label::picture(&gray, &layout, options.turn, threshold), options, warnings })
}

/// `pixels` as the label takes them: with a dither, each is black or white.
fn dots(pixels: image::GrayImage, tone: Tone) -> Option<Gray> {
    let (width, height) = pixels.dimensions();
    let Tone::Dither(dither) = tone else { return Gray::new(width, height, pixels.into_raw()) };
    let rgba: Vec<u8> = pixels.as_raw().iter().flat_map(|&v| [v, v, v, 255]).collect();
    let palette = PaletteOptions { reduction: Reduction::BlackWhite, dither, transparency: false, ..PaletteOptions::default() };
    let made = quantize(&rgba, width, height, &palette);
    // A color that no pixel has is not in the palette, so a pixel's shade is read from its entry.
    let shade = |index: &u8| made.palette.get(usize::from(*index)).map_or(255, |[r, ..]| *r);
    Gray::new(width, height, made.indices.iter().map(shade).collect())
}
